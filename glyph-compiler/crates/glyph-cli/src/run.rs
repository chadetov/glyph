//! `glyph run` — build a single Glyph program and execute it.
//!
//! The program's directory is built into a fresh temporary directory (emitted
//! TypeScript + the bundled `std/*` runtime + a generated `tsconfig.json`), a
//! small entrypoint is generated, and `tsx` runs it. `tsx` is pointed at the
//! generated tsconfig (`--tsconfig`) so the `std/*` path aliases resolve, while
//! the process keeps the caller's working directory so the program's own
//! relative paths (a config file, say) resolve where the user invoked it.
//!
//! The program's `main(argv) -> number` entry is called with the trailing CLI
//! arguments; its return value becomes the process exit code. A program that
//! returns `void` (or nothing) leaves the code where it stands, so a code
//! recorded with `std/process.set_exit_code` during the run survives; with
//! nothing recorded that is 0. The code is assigned rather than forced,
//! so a program that started a server or scheduled a timer keeps running until
//! that work is done instead of being killed the moment `main` returns; see
//! `entrypoint_source`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicU64;

use serde::{Deserialize, Serialize};

use crate::build::{build_project_inner, BuildError, BuildReport};

/// Name of the diagnostics sidecar written into the run cache directory.
///
/// A build's diagnostics are cached next to the output they came from, so a
/// warm-cache run reports exactly what the cold run reported. Without it the
/// second `glyph run` of unchanged source would print nothing, and a warning
/// that appears once and then stops is read as a warning that went away.
const DIAGNOSTICS_CACHE: &str = ".glyph-diagnostics.json";

/// Per-process counter making each run's staging directory unique even across
/// threads (the pid alone repeats — the concurrent-run test shares one process).
static STAGING_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Written into a run-cache directory once its build is complete.
const BUILD_MARKER: &str = ".glyph-build-ok";

/// The directory inside a run-cache directory that holds the entry files. A
/// dot-directory, so the tsconfig's `**/*.ts` never hands one to `tsc`.
const ENTRY_DIR: &str = ".glyph-run";

/// `remove_dir_all` that tolerates the concurrent-run race: a missing directory
/// is success (someone already removed it), and a transient failure while
/// another process is writing into the same path (`DirectoryNotEmpty`, and the
/// Windows sharing-violation equivalent) is retried briefly before giving up.
pub(crate) fn remove_dir_all_retry(path: &Path) -> std::io::Result<()> {
    use std::io::ErrorKind;
    for attempt in 0..12 {
        match std::fs::remove_dir_all(path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(_) if attempt < 11 => {
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// True when the command line put `--` after `run` before any path, so what
/// follows is the program's argument list and no path was named.
///
/// clap fills the optional `PATH` positional from the first value after `--`,
/// so `glyph run -- good.json` used to read `good.json` as the program to run
/// and refuse it as not a `.glyph` file (G282). `--` is where glyph stops
/// reading its own arguments, the same as `cargo run -- args`; a path written
/// after it is an argument like any other. The caller moves the value clap put
/// in `PATH` to the front of the program's arguments and runs the current
/// project.
///
/// `argv` is the whole command line, binary first. Only the tokens between the
/// `run` subcommand and the first value decide: every flag `run` takes is a
/// switch, so the first token that is `--` or does not start with `-` is either
/// the separator or the path. The global `--explain` takes a value, which is
/// skipped so a code spelled `run` is not mistaken for the subcommand.
pub fn args_follow_separator(argv: &[std::ffi::OsString]) -> bool {
    let mut tokens = argv.iter().skip(1).map(|t| t.to_string_lossy());
    loop {
        match tokens.next().as_deref() {
            None => return false,
            Some("run") => break,
            Some("--explain") => {
                tokens.next();
            }
            Some(_) => {}
        }
    }
    for t in tokens {
        if t == "--" {
            return true;
        }
        if t == "-" || !t.starts_with('-') {
            return false;
        }
    }
    false
}

#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error("run target does not exist: {0}")]
    FileMissing(std::path::PathBuf),
    #[error("run target is not a `.glyph` file: {0}")]
    NotGlyph(std::path::PathBuf),
    #[error(
        "no `main.glyph` in `{}`: `glyph run <dir>` runs that directory's `main.glyph`, and \
         there is none. Name a `.glyph` file instead, or add `main.glyph`.",
        .dir.display()
    )]
    NoMainGlyph { dir: std::path::PathBuf },
    #[error(transparent)]
    Build(#[from] BuildError),
    #[error("io error preparing the run directory: {0}")]
    Io(#[from] std::io::Error),
}

/// The result of attempting to run a program.
#[derive(Debug)]
pub enum RunOutcome {
    /// The program ran; carries its process exit code.
    Ran(i32),
    /// The build did not produce the target module (it or a dependency was
    /// rejected). The report's diagnostics explain why; nothing ran.
    BuildFailed(BuildReport),
    /// Type-checking the emitted output with `tsc` reported errors; carries the
    /// `tsc` output. Nothing ran — the type errors are surfaced instead of
    /// becoming runtime crashes.
    TypeCheckFailed(String),
    /// `tsx` was not found on `PATH`.
    TsxNotFound,
    /// `tsc` was not found on `PATH` while the type check was requested (the
    /// default). Rather than run unchecked, refuse: the guarantee we advertise
    /// must not silently evaporate. The user can opt out explicitly with
    /// `--no-check`.
    TscMissing,
    /// The target module has no `fn main`, so there is nothing to run (it's a
    /// library). Carries the module's top-level function names as a hint.
    /// Reported as `E0310` and exits non-zero, instead of letting the generated
    /// entrypoint call an undefined `main` and throw a raw Node `TypeError`.
    NoMain {
        exports: Vec<String>,
        /// The module that was actually looked at, so the diagnostic names
        /// `.../main.glyph` even when the user named its directory.
        module: PathBuf,
    },
}

/// The diagnostics a build produced, rendered and structured.
///
/// Doubles as the on-disk shape of the run cache's diagnostics sidecar, so the
/// cached form and the in-memory form cannot drift apart. `structured` is the
/// same `Diagnostic` the `--json` output uses.
#[derive(Debug, Default, Serialize, Deserialize)]
struct BuildDiagnostics {
    diagnostics: Vec<String>,
    structured: Vec<crate::diagnostic::Diagnostic>,
    error_count: usize,
    /// Whether the rendered strings carry ANSI color. Cached diagnostics are
    /// reusable only by a run that renders the same way, so a redirected run
    /// never replays escape codes captured by an earlier terminal run.
    with_color: bool,
}

impl BuildDiagnostics {
    fn of(report: &BuildReport, with_color: bool) -> Self {
        BuildDiagnostics {
            diagnostics: report.diagnostics.clone(),
            structured: report.structured.clone(),
            error_count: report.error_count,
            with_color,
        }
    }

    fn into_result(self, outcome: RunOutcome) -> RunResult {
        RunResult {
            outcome,
            diagnostics: self.diagnostics,
            structured: self.structured,
            error_count: self.error_count,
        }
    }
}

/// Read the diagnostics sidecar written beside a cached build. `None` when it is
/// missing, unparseable, or rendered for a different color setting; that makes
/// the whole cache entry invalid. Rebuilding costs a second, and reporting a
/// clean tree we never checked costs the user their trust in the command.
fn read_cached_diagnostics(path: &Path, with_color: bool) -> Option<BuildDiagnostics> {
    let cached: BuildDiagnostics = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    (cached.with_color == with_color).then_some(cached)
}

/// What a run produced: the outcome, plus every diagnostic the build computed.
///
/// The diagnostics ride along with every outcome, a successful `Ran` included,
/// so `glyph run` reports what `glyph build` reports on the same tree.
/// Rendering is the caller's job; `run_file` never prints.
#[derive(Debug)]
pub struct RunResult {
    pub outcome: RunOutcome,
    /// One entry per diagnostic (errors and warnings), pre-rendered.
    pub diagnostics: Vec<String>,
    /// The same diagnostics in structured form, in the same order.
    pub structured: Vec<crate::diagnostic::Diagnostic>,
    /// How many of `diagnostics` are error-severity (the rest are warnings).
    pub error_count: usize,
}

/// The `.glyph` file `glyph run <path>` runs: the path itself, or the
/// `main.glyph` a directory names.
pub fn run_target(file: &Path) -> Result<PathBuf, RunError> {
    if !file.exists() {
        return Err(RunError::FileMissing(file.to_path_buf()));
    }
    // A directory runs its `main.glyph`, matching `glyph build <dir>`: the two
    // commands a multi-module app needs are spelled the same way.
    let target: PathBuf = if file.is_dir() {
        // A *project* directory runs the `main.glyph` at its resolution root
        // (D41): `glyph run app` finds `app/src/main.glyph` when `app` carries a
        // marker. A directory with no marker runs its own `main.glyph`, and one
        // that has none runs `src/main.glyph`, the root `glyph build` and `glyph
        // check` take for it. That is what `glyph init` leaves in a folder whose
        // `package.json` was already there.
        let own = file.join("main.glyph");
        let main = match crate::config::project_src(file) {
            Some(src) if src.join("main.glyph").is_file() => src.join("main.glyph"),
            None if !own.is_file() && file.join("src/main.glyph").is_file() => {
                file.join("src/main.glyph")
            }
            _ => own,
        };
        if !main.is_file() {
            return Err(RunError::NoMainGlyph {
                dir: file.to_path_buf(),
            });
        }
        main
    } else {
        file.to_path_buf()
    };
    if target.extension().and_then(|e| e.to_str()) != Some("glyph") {
        return Err(RunError::NotGlyph(target));
    }
    Ok(target)
}

/// The project resolution root of the program `glyph run <path>` runs (D41),
/// and the module path of its entry.
///
/// The `@example` gate builds its copy from this root, so it has to be the root
/// `run_file` compiles from. Placing the path itself goes wrong for a bare
/// `glyph run`: `.` is the project folder, not a file under its `src`, so the
/// gate copied the whole folder one level too deep and no import resolved.
/// `None` when there is no program to run; `run_file` reports why.
pub fn run_project_entry(file: &Path) -> Option<(PathBuf, String)> {
    let placed = crate::config::project_for_file(&run_target(file).ok()?);
    let entry = crate::build::derive_module_path(&placed.src, &placed.file);
    Some((placed.src, entry))
}

/// The directory in `temp` that holds this user's cached runs.
///
/// `/tmp` is shared on Linux. One cache for everyone belonged to whoever ran
/// first, and the next user could not write to it. It would also run whatever
/// somebody else had put there. So the name carries the user id, and a
/// directory of that name is used only when it is a real one, owned by this
/// user and closed to everybody else. When somebody else got to the name first,
/// this run builds in a new directory of its own and is not cached.
#[cfg(unix)]
fn cache_root(temp: &Path) -> std::io::Result<PathBuf> {
    use std::io::ErrorKind::AlreadyExists;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};

    let uid = rustix::process::geteuid().as_raw();
    let mut private = std::fs::DirBuilder::new();
    private.mode(0o700);

    // `TMPDIR` may name a directory that is not there yet.
    std::fs::create_dir_all(temp)?;
    let shared = temp.join(format!("glyph-run-cache-{uid}"));
    match private.create(&shared) {
        Err(e) if e.kind() != AlreadyExists => return Err(e),
        _ => {}
    }
    // Not through a link: the check has to be about the directory itself.
    let meta = std::fs::symlink_metadata(&shared)?;
    if meta.is_dir() && meta.uid() == uid {
        if meta.mode() & 0o077 != 0 {
            std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o700))?;
        }
        return Ok(shared);
    }
    // `create` fails on a name that is taken, so what it makes is ours.
    loop {
        let n = STAGING_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let own = temp.join(format!("glyph-run-cache-{uid}-{}-{n}", std::process::id()));
        match private.create(&own) {
            Ok(()) => return Ok(own),
            Err(e) if e.kind() == AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
}

/// The temporary directory is each user's own here.
#[cfg(not(unix))]
fn cache_root(temp: &Path) -> std::io::Result<PathBuf> {
    Ok(temp.join("glyph-run-cache"))
}

/// Build `file`'s directory and run the program's `main` with `args`.
///
/// The build covers the whole directory containing `file` (so sibling modules
/// and a `.types/` directory resolve); the program runs only if `file`'s own
/// module emitted cleanly. Sibling modules that failed to compile are not a
/// hard error here — they simply are not available to import at run time. Their
/// diagnostics are still reported: every diagnostic from the whole tree comes
/// back on `RunResult`, on the successful path as well as the failing ones, so
/// declining to block the run never means declining to tell the user.
///
/// When `check` is set (the default), the emitted output is type-checked with
/// `tsc` before running: type errors are reported and nothing runs, so they
/// surface as diagnostics rather than runtime crashes. If `tsc` is not on
/// `PATH` a warning is printed and the program runs anyway.
pub fn run_file(
    file: &Path,
    args: &[String],
    with_color: bool,
    check: bool,
) -> Result<RunResult, RunError> {
    let target = run_target(file)?;
    let file: &Path = target.as_path();

    // `src` is the program's *project* resolution root: the nearest enclosing
    // directory carrying a `package.json` with a `"glyph"` key, else the file's
    // own directory (D41, P6). Climbing is what makes a nested entry file
    // runnable — `glyph run app/src/queries/report.glyph` resolves `catalog` the
    // same way `glyph build app` does, and it does so whether the path was typed
    // relative or absolute (`project_for_file` compares canonicalized paths).
    let placed = crate::config::project_for_file(file);
    let src: &Path = placed.src.as_path();
    let file: &Path = placed.file.as_path();
    let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("main");

    // The target's module path within its project names its emitted `.ts`; for a
    // file sitting directly at the root this is still just the stem.
    let target_rel = format!("{}.ts", crate::build::derive_module_path(src, file));

    // Cache the build so a repeated `glyph run` of an unchanged program skips
    // both the rebuild and the `tsc` type-check (the dominant per-invocation
    // cost). The cache directory is keyed by a fingerprint of the sources plus
    // the compiler binary, so any source or compiler change rebuilds. Without a
    // fingerprint (e.g. an unreadable source tree) fall back to a fresh
    // pid-scoped dir, the previous always-rebuild behavior.
    //
    // The key also carries where the sources live. The cached maps name the
    // `.glyph` files by path (G613), so two copies of one program in different
    // directories must not share a cache: the second would print the first
    // one's paths in its stack traces.
    let fingerprint = crate::build::source_fingerprint(src)
        .ok()
        .map(|fp| located_fingerprint(&fp, src));
    let cache = cache_root(&std::env::temp_dir())?;
    let out = match &fingerprint {
        Some(fp) => cache.join(fp),
        // Unique per call: the process id and a counter, so two runs in one
        // process never build into one directory.
        None => cache.join(format!(
            "glyph-run-{stem}-{}-{}",
            std::process::id(),
            STAGING_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        )),
    };
    let tsc_marker = out.join(".glyph-tsc-ok");
    // Cache validity is signalled by a marker written only after a build runs to
    // completion — not by the target `.ts` merely existing, so a build that
    // errored after writing the target (or a partially-deleted dir) is not
    // mistaken for a hit.
    let build_marker = out.join(BUILD_MARKER);
    // A cached build is usable only if its diagnostics came back with it: the
    // cache hit is what makes the report unavailable, so the report is cached
    // too. A hit whose sidecar is missing or unreadable counts as a miss.
    let cached_diags = if fingerprint.is_some() && build_marker.exists() {
        read_cached_diagnostics(&out.join(DIAGNOSTICS_CACHE), with_color)
    } else {
        None
    };
    let build_cached = cached_diags.is_some();

    // We type-check unless a cached build already passed `tsc` (its marker
    // exists) and every file `tsc` read then is as it was: the types of an
    // installed package can change while the program's own files do not. When we
    // will type-check, the emitter's source maps are needed to
    // remap any `tsc` error onto Glyph source — so build fresh even over a cache
    // hit if that hit has no passing-tsc marker (a prior build whose tsc failed),
    // rather than pass raw `.ts` errors through with no map.
    let will_typecheck = check && !(build_cached && type_check_still_holds(&tsc_marker));
    let do_build = !build_cached || will_typecheck;

    let mut module_maps: Vec<crate::tscmap::ModuleMap> = Vec::new();
    let mut diags = cached_diags.unwrap_or_default();
    if do_build {
        // Build into a private staging dir, then move it onto the shared,
        // fingerprint-keyed `out` path. Two concurrent `glyph run`s of the same
        // program otherwise race on cleaning and writing the one shared dir
        // (`DirectoryNotEmpty`); with per-invocation staging each build is
        // isolated and the only shared step is an atomic-ish rename.
        let n = STAGING_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let parent = out.parent().unwrap_or_else(|| Path::new("."));
        let staging = parent.join(format!(".glyph-staging-{}-{}", std::process::id(), n));
        let _ = remove_dir_all_retry(&staging);

        let report = build_project_inner(src, &staging, with_color)?;
        diags = BuildDiagnostics::of(&report, with_color);
        if !report.emitted.iter().any(|e| e == &target_rel) {
            let _ = remove_dir_all_retry(&staging);
            return Ok(diags.into_result(RunOutcome::BuildFailed(report)));
        }
        module_maps = report.module_maps;
        inline_cached_maps(&staging, &report.emitted)?;

        // Cache the diagnostics beside the output they describe. Written into
        // staging so it moves into place with the rest of the build; a dir that
        // never finished moving cannot claim a clean tree.
        if let Ok(json) = serde_json::to_string(&diags) {
            let _ = crate::outfile::write_file(staging.join(DIAGNOSTICS_CACHE), json);
        }

        // The build marker goes in with the rest of the build, so an `out` that
        // carries it is complete from the moment it appears.
        crate::outfile::write_file(staging.join(BUILD_MARKER), b"")?;

        // Move staging into place. If `out` is already there and complete
        // (another run of the identical fingerprint built it, same content),
        // drop staging and use theirs. Removing it instead deleted the entry
        // file that run had just written, between its write and `tsx` reading
        // it, so a cold cache could fail a concurrent run with a missing
        // module (G811). An `out` without its marker or its diagnostics is
        // incomplete, and only that is removed and replaced.
        if std::fs::rename(&staging, &out).is_err() {
            let complete = build_marker.exists() && out.join(DIAGNOSTICS_CACHE).exists();
            if !complete {
                remove_dir_all_retry(&out)?;
                if std::fs::rename(&staging, &out).is_ok() {
                    // The fresh output has not been type-checked yet.
                    let _ = std::fs::remove_file(&tsc_marker);
                }
            }
            let _ = remove_dir_all_retry(&staging);
        }
    }

    // Type-check before running so type errors surface as diagnostics rather
    // than runtime crashes. A missing `tsc` is a warning, not a hard stop —
    // `tsx` can still run the program.
    if will_typecheck {
        use crate::runtime::TscOutcome;
        let mut inputs = Vec::new();
        let outcome = crate::runtime::check_with_tsc(&out, Some(&mut inputs))?;
        match outcome {
            TscOutcome::Passed => {
                let stamps: Vec<_> = inputs.into_iter().map(|f| (stamp(&f), f)).collect();
                if let Ok(json) = serde_json::to_string(&stamps) {
                    let _ = crate::outfile::write_file(&tsc_marker, json);
                }
            }
            TscOutcome::Failed(msg) => {
                // The build sits in a temp directory, under a fingerprint or
                // the process id, so no path under it reaches the output (G914).
                let remapped = crate::tscmap::relativize_build_paths(
                    &crate::tscmap::remap_tsc_output(&msg, &module_maps, with_color),
                    &out,
                );
                return Ok(diags.into_result(RunOutcome::TypeCheckFailed(remapped)));
            }
            TscOutcome::NotFound => {
                // The type check was requested (the default) but tsc is absent.
                // Refuse rather than run unchecked, so the guarantee never
                // silently evaporates. `--no-check` is the explicit opt-out.
                return Ok(diags.into_result(RunOutcome::TscMissing));
            }
        }
    }

    // A library module (no `fn main`) has nothing to run. Detect it here —
    // before generating the entrypoint that imports `{ main }` — so it reports
    // as a friendly diagnostic rather than a raw Node `TypeError` from calling
    // an undefined `main`. Fires on both the fresh and cached-build paths.
    // If the source doesn't parse, the build above already surfaced that.
    if let Ok(module) = glyph_parser::parse(&std::fs::read_to_string(file)?) {
        let has_main = module
            .items
            .iter()
            .any(|d| matches!(d, glyph_ast::Decl::Fn(f) if f.name.as_ref() == "main"));
        if !has_main {
            let exports = module
                .items
                .iter()
                .filter_map(|d| match d {
                    glyph_ast::Decl::Fn(f) => Some(f.name.to_string()),
                    _ => None,
                })
                .collect();
            return Ok(diags.into_result(RunOutcome::NoMain {
                exports,
                module: file.to_path_buf(),
            }));
        }
    }

    // The entrypoint is written into the shared, fingerprint-keyed `out`, which
    // a concurrent run of the same program may be swapping its own staging into
    // at this instant. That run removes `out` before its rename, so a write
    // landing in between fails with `NotFound` through no fault of this one:
    // the directory it is writing to was correct when it was chosen. Recreate
    // and retry rather than reporting a race as an IO error, which is how this
    // surfaced in CI as `concurrent run raced: Err(Io(...NotFound...))`.
    //
    // Each target has its own entry file (G811). `out` is keyed on the whole
    // source tree, so two entries of one project share it, and a single
    // `__glyph_run.ts` let a concurrent run of another entry overwrite the
    // import between this write and `tsx` reading it.
    //
    // The entry files live in `out/.glyph-run/`. `tsc` type-checks `out`
    // through the tsconfig's `**/*.ts`, which skips a dot-directory, and a
    // run that only type-checks keeps a complete `out` with the entry files
    // earlier runs left there. In `out` itself `tsc` read them and failed
    // (TS5097, TS2554); no entry file may reach `tsc`.
    let entry_dir = out.join(ENTRY_DIR);
    let entry = entry_dir.join(entry_file_name(&target_rel));
    write_entry(&entry_dir, &entry, &entrypoint_source(&target_rel))?;

    // Run from the caller's cwd (program-relative paths resolve there), but
    // point `tsx` at the generated tsconfig so `std/*` resolves.
    //
    // `--enable-source-maps` makes Node print each frame of the program at the
    // `.glyph` position its map chain leads to (G613). Frames from the
    // entrypoint shim and the runtime have no `.glyph` behind them and print
    // as they are; nothing here edits stack text.
    let tsconfig = out.join("tsconfig.json");
    let mut command = Command::new("tsx");
    command
        .arg("--enable-source-maps")
        .arg("--tsconfig")
        .arg(&tsconfig)
        .arg(&entry)
        .args(args);
    match status_passing_signals(command) {
        Ok(status) => Ok(diags.into_result(RunOutcome::Ran(status.code().unwrap_or(1)))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(diags.into_result(RunOutcome::TsxNotFound))
        }
        Err(e) => Err(RunError::Io(e)),
    }
}

/// Run `command` to its end, passing on a signal that asks this process to
/// stop.
///
/// A supervisor stops the process it started, which is `glyph`. Dying of the
/// signal left the program running and holding its port, with nobody waiting
/// for it. Passed on, the signal stops the program, and the run then ends as
/// any other does: with the program's exit code and the diagnostics after it.
///
/// Ctrl-C needs no passing on. The terminal sends it to the whole foreground
/// group, so the program has its own already, and a second one makes many
/// programs drop what they were finishing.
///
/// `tsx` passes SIGTERM and SIGINT on to the program but dies of SIGHUP by
/// itself, so a hangup is passed on as SIGTERM.
#[cfg(unix)]
fn status_passing_signals(command: Command) -> std::io::Result<std::process::ExitStatus> {
    use rustix::process::{kill_process, Pid, Signal};
    use tokio::signal::unix::{signal, SignalKind};

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        // Listened for before the program starts, so none is missed.
        let mut terminate = signal(SignalKind::terminate())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        let mut hangup = if hangup_would_stop_us() {
            Some(signal(SignalKind::hangup())?)
        } else {
            None
        };
        let mut child = tokio::process::Command::from(command).spawn()?;
        loop {
            let passed_on = tokio::select! {
                status = child.wait() => return status,
                _ = terminate.recv() => Some(Signal::TERM),
                _ = interrupt.recv() => (!in_terminal_foreground()).then_some(Signal::INT),
                _ = async {
                    match &mut hangup {
                        Some(hangup) => hangup.recv().await,
                        None => std::future::pending().await,
                    }
                } => Some(Signal::TERM),
            };
            let pid = child.id().and_then(|id| Pid::from_raw(id as i32));
            if let (Some(signal), Some(pid)) = (passed_on, pid) {
                // It can only fail when the program has just ended, and then
                // the next turn of the loop sees that.
                let _ = kill_process(pid, signal);
            }
        }
    })
}

#[cfg(not(unix))]
fn status_passing_signals(mut command: Command) -> std::io::Result<std::process::ExitStatus> {
    command.status()
}

/// Whether this process is in the group a terminal sends Ctrl-C to.
#[cfg(unix)]
fn in_terminal_foreground() -> bool {
    std::fs::File::open("/dev/tty")
        .ok()
        .and_then(|tty| rustix::termios::tcgetpgrp(tty).ok())
        == Some(rustix::process::getpgrp())
}

/// Whether a hangup ends this process. Under `nohup` it is ignored, and
/// listening for it would undo that. Only Linux can be asked; elsewhere the
/// answer is no, and a hangup does what it always did.
#[cfg(unix)]
fn hangup_would_stop_us() -> bool {
    const SIGHUP_BIT: u64 = 1;
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            let ignored = status.lines().find_map(|l| l.strip_prefix("SigIgn:"))?;
            u64::from_str_radix(ignored.trim(), 16).ok()
        })
        .is_some_and(|ignored| ignored & SIGHUP_BIT == 0)
}

/// The entry file for one target: `__glyph_run.{key}.ts`, where `key` is a
/// 16-hex hash of the target's emitted path. One target always gets the same
/// name and the same content; two targets never share one. The hash also keeps
/// any character of the module path out of the file name.
fn entry_file_name(target_rel: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    target_rel.hash(&mut hasher);
    format!("__glyph_run.{:016x}.ts", hasher.finish())
}

/// Write the entry file whole into `dir`: into a temporary file scoped to this
/// process and call, then renamed into place, so a concurrent run of the same
/// target never reads it half written. `dir` is created first, and again if a
/// concurrent run swapped `out` away underneath it.
fn write_entry(dir: &Path, entry: &Path, source: &str) -> Result<(), RunError> {
    let n = STAGING_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = entry.file_name().and_then(|n| n.to_str()).unwrap_or("__glyph_run.ts");
    let tmp = dir.join(format!(".{name}.{}-{n}.tmp", std::process::id()));
    let attempt = || -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        crate::outfile::write_file(&tmp, source)?;
        std::fs::rename(&tmp, entry)
    };
    if let Err(e) = attempt() {
        let _ = std::fs::remove_file(&tmp);
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(e.into());
        }
        if let Err(e) = attempt() {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
    }
    Ok(())
}

/// When a file last changed, and its size. `None` for a file that is gone.
///
/// On Unix this is the inode's change time, which nothing can set. A
/// modification time is no use here: npm gives every file it unpacks the same
/// one, so a new version of a package keeps the old version's times.
fn stamp(path: &Path) -> Option<(i64, i64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    let (secs, nanos) = {
        use std::os::unix::fs::MetadataExt;
        (meta.ctime(), meta.ctime_nsec())
    };
    #[cfg(not(unix))]
    let (secs, nanos) = {
        let at = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
        (at.as_secs() as i64, i64::from(at.subsec_nanos()))
    };
    Some((secs, nanos, meta.len()))
}

/// Whether the passing type check `marker` records would pass again: every file
/// `tsc` read is unchanged. A marker that is missing or unreadable says no.
///
/// A file that was not there to be read cannot be in the list. The package
/// manager's own record is in the cache key for that (`located_fingerprint`).
fn type_check_still_holds(marker: &Path) -> bool {
    type Stamped = (Option<(i64, i64, u64)>, PathBuf);
    std::fs::read_to_string(marker)
        .ok()
        .and_then(|text| serde_json::from_str::<Vec<Stamped>>(&text).ok())
        .is_some_and(|files| files.iter().all(|(then, file)| stamp(file) == *then))
}

/// What the build reads of the project beyond its sources: the manifest that
/// holds the `glyph` key, and which packages are installed, by the record the
/// package manager keeps in `node_modules`. `@types/node` is asked for by name
/// because the generated config and the bundled Node shim depend on it.
fn hash_packages(src: &Path, hasher: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    glyph_lsp::project_config::load_project_config(src).text.hash(hasher);
    let Some(node_modules) = crate::runtime::find_project_node_modules(src) else {
        return;
    };
    node_modules.hash(hasher);
    node_modules.join("@types/node/package.json").is_file().hash(hasher);
    // npm, Yarn 1, Yarn 2 and later, pnpm. Every folder above is asked, since a
    // workspace keeps its record at the root while a member has a `node_modules`
    // of its own. pnpm puts a new version beside the old one and moves a link,
    // so there the files `tsc` read before are still as they were.
    for dir in node_modules.ancestors().skip(1) {
        for record in [".package-lock.json", ".yarn-integrity", ".yarn-state.yml", ".pnpm/lock.yaml"] {
            std::fs::read(dir.join("node_modules").join(record)).ok().hash(hasher);
        }
    }
}

/// The run-cache key: the sources' fingerprint, the absolute source root, and
/// the project's manifest and installed packages.
fn located_fingerprint(fp: &str, src: &Path) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    fp.hash(&mut hasher);
    std::path::absolute(src)
        .unwrap_or_else(|_| src.to_path_buf())
        .hash(&mut hasher);
    hash_packages(src, &mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Inline each emitted module's sidecar map into its `.ts` in the run cache,
/// so `tsx` chains it and Node's frames reach the `.glyph` (G613). Only the
/// cache is touched: `glyph build` output keeps its sidecar comment. The
/// staging directory and the cache directory it is renamed to are siblings,
/// so a `sources` path computed in one resolves the same from the other.
fn inline_cached_maps(staging: &Path, emitted: &[String]) -> Result<(), RunError> {
    for rel in emitted {
        let ts_path = staging.join(rel);
        let map_path = staging.join(format!("{rel}.map"));
        let (Ok(ts), Ok(map)) = (
            std::fs::read_to_string(&ts_path),
            std::fs::read_to_string(&map_path),
        ) else {
            continue;
        };
        if let Some(inlined) = crate::sourcemap::inline_sidecar_map(&ts, &map) {
            crate::outfile::write_file(&ts_path, inlined)?;
        }
    }
    Ok(())
}

/// The generated entrypoint: install the prelude globals (side-effect import),
/// then call the program's `main` with the trailing argv and take its numeric
/// return as the exit code. A `main` that returns anything else leaves
/// `process.exitCode` untouched rather than writing 0 over it: a program that
/// recorded its verdict with `std/process.set_exit_code` has already set the
/// code, and overwriting it afterwards turned a reported failure into a
/// reported success. An async IIFE rather than top-level `await` so it
/// runs under either CommonJS or ESM resolution. Relative imports are resolved
/// against the entrypoint's own location, so the absolute path passed to `tsx`
/// works regardless of the caller's working directory.
///
/// The exit code is **assigned** (`process.exitCode`), not forced
/// (`process.exit`). The difference is the whole reason a server can be written
/// in Glyph: `process.exit` tears the process down the moment `main` returns,
/// while a listening socket, a timer, or any other pending handle is still
/// live, so `main` could start a server but never serve anything. Assigning the
/// code instead lets Node do what it normally does, which is exit once nothing
/// is left to wait for. A program that only computes and prints has nothing
/// pending and still exits immediately with the same code; a program that
/// started a listener stays up.
///
/// The `catch` arm still terminates: `main` throwing means the program failed
/// to start, and leaving a half-initialized process alive on a handle it opened
/// before it failed would hang instead of reporting the error. It waits for
/// stderr to drain first. `console.error` is asynchronous when stderr is a pipe
/// — which is every CI job and every agent capturing output — and calling
/// `process.exit` on the next line truncates the diagnostic it just wrote.
/// `process.exitCode` is set before the wait, so the exit code is right even if
/// the drain callback never runs.
///
/// `target_rel` is the module's emitted path relative to the output root
/// (`app/probe.ts` for `src/app/probe.glyph`), the same path `run_file` checks
/// against the build report. Importing the bare file stem instead sent a
/// module in a subdirectory to a file that does not exist (G800).
fn entrypoint_source(target_rel: &str) -> String {
    format!(
        "import \"../.glyph-runtime/glyph-bootstrap.ts\";\n\
         import {{ main }} from \"../{target_rel}\";\n\
         (async () => {{\n\
         \x20 try {{\n\
         \x20   const code = await main(process.argv.slice(2));\n\
         \x20   if (typeof code === \"number\") process.exitCode = code;\n\
         \x20 }} catch (e) {{\n\
         \x20   console.error(e);\n\
         \x20   process.exitCode = 1;\n\
         \x20   process.stderr.write(\"\", () => process.exit(1));\n\
         \x20 }}\n\
         }})();\n"
    )
}

#[cfg(test)]
mod entrypoint_tests {
    use super::entrypoint_source;

    /// The success path must *assign* the exit code, never force it.
    ///
    /// `process.exit` tears the process down as soon as `main` returns, while
    /// any pending handle is still live. A Glyph program that starts a TCP
    /// server therefore bound its port and died in the same tick: `glyph run`
    /// printed nothing and exited 0, and no client could ever connect. That is
    /// what made a multi-client server impossible to write, and it is invisible
    /// from the source, which looks correct and type-checks.
    ///
    /// Assigning `process.exitCode` leaves Node's own exit rule in place: leave
    /// when there is nothing left to wait for. A program that only computes
    /// still exits immediately with the same code.
    #[test]
    fn the_success_path_assigns_the_exit_code_rather_than_forcing_it() {
        let src = entrypoint_source("main.ts");
        assert!(
            src.contains("if (typeof code === \"number\") process.exitCode = code;"),
            "expected an assignment to process.exitCode, got:\n{src}"
        );
        assert!(
            !src.contains("process.exit(typeof code"),
            "the success path must not call process.exit, got:\n{src}"
        );
    }

    /// A void `main` must leave `process.exitCode` alone.
    ///
    /// The success path used to write `typeof code === "number" ? code : 0`
    /// unconditionally, so a program whose `main` returns `void` had its exit
    /// code forced back to 0 after the fact. `std/process.set_exit_code` is
    /// documented to record a verdict that the process then leaves with, and
    /// this wrote over it with no diagnostic: a CLI that rejected its input and
    /// recorded 1 reported success to its caller.
    #[test]
    fn a_non_numeric_main_result_leaves_the_recorded_exit_code_alone() {
        let src = entrypoint_source("main.ts");
        assert!(
            src.contains("if (typeof code === \"number\") process.exitCode = code;"),
            "the exit code must only be assigned when `main` returned one, got:\n{src}"
        );
        assert!(
            !src.contains("? code : 0"),
            "a non-numeric result must not force the exit code to 0, got:\n{src}"
        );
    }

    /// The failure path still terminates: a half-initialized process sitting on
    /// a handle it opened before it failed would hang instead of reporting the
    /// error. It sets the code first and terminates only once stderr has
    /// drained, so the diagnostic survives a piped stderr.
    #[test]
    fn the_failure_path_terminates_but_only_after_stderr_drains() {
        let src = entrypoint_source("main.ts");
        assert!(
            src.contains("process.exitCode = 1;"),
            "the exit code must be set before the wait, got:\n{src}"
        );
        assert!(
            src.contains("process.stderr.write(\"\", () => process.exit(1));"),
            "a throwing main must terminate after stderr drains, got:\n{src}"
        );
        assert!(
            !src.contains("console.error(e);\n   process.exit(1);"),
            "process.exit must not immediately follow the write, got:\n{src}"
        );
    }
}

#[cfg(test)]
mod separator_tests {
    use super::args_follow_separator;

    fn argv(line: &str) -> Vec<std::ffi::OsString> {
        line.split_whitespace().map(std::ffi::OsString::from).collect()
    }

    #[test]
    fn a_separator_before_any_path_means_the_rest_is_the_programs() {
        assert!(args_follow_separator(&argv("glyph run -- good.json")));
        assert!(args_follow_separator(&argv("glyph run --no-tsc -- good.json")));
        assert!(args_follow_separator(&argv("glyph run -- src good.json")));
    }

    #[test]
    fn a_path_before_the_separator_is_still_the_path() {
        assert!(!args_follow_separator(&argv("glyph run src -- --no-tsc")));
        assert!(!args_follow_separator(&argv("glyph run app.glyph x")));
        assert!(!args_follow_separator(&argv("glyph run good.json")));
        assert!(!args_follow_separator(&argv("glyph run")));
        assert!(!args_follow_separator(&argv("glyph check -- x")));
        assert!(!args_follow_separator(&argv("glyph --explain run")));
    }
}
