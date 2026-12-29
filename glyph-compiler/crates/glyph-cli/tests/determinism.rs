//! The same program gives the same output on every run (G912).
//!
//! Seed 254's programs 1385, 2756, 3113 and 3228 each gave two different sets
//! of diagnostics from one binary, because the binder read a set of
//! parameters in the order a `HashSet` iterated, and Rust seeds that order
//! per process. Two guards follow from it.
//!
//! The first runs the binary five times, each in its own process, on the four
//! programs, on a fixed sample of the corpus (every catch and every
//! twentieth tracked `.glyph` file) and on every app under `examples/apps/`,
//! and requires byte-identical output and exit codes. `check --no-tsc
//! --no-test --json` gives the diagnostics; for the four programs and the
//! apps, `build --no-tsc --no-test` gives the emitted bytes as well. Each run
//! is a new process, so a per-process hash seed would show here.
//!
//! A third run, under full `check` with `tsc`, covers programs whose `tsc`
//! errors land in the runtime's internal files or name a module by its path
//! in the message. `check` builds into a temp directory named by its process
//! id, and those paths reached the JSON `file` field, the message and the
//! text output, so two runs of one program differed (G914). Each run must
//! give the same bytes, and none may hold the scratch directory's name.
//!
//! The second refuses `HashMap`, `HashSet` and `RandomState` in every
//! crate's sources. The crates use `IndexMap` and `IndexSet`, which iterate
//! in insertion order, or a `BTreeMap`, so no diagnostic, query answer or
//! emitted byte can depend on a hash seed. The language server's
//! `WorkspaceEdit` takes the map type `lsp-types` fixes, and is collected
//! into it from an `IndexMap` as the last step.

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const RUNS: usize = 5;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("repo root")
}

fn glyph() -> &'static str {
    env!("CARGO_BIN_EXE_glyph")
}

/// One run's observable result: exit code, stdout and stderr, with the
/// scratch directory's path written as `ROOT` so two copies compare.
fn run(args: &[&str], dir: &Path) -> String {
    let out = Command::new(glyph())
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run glyph");
    let text = format!(
        "exit={:?}\n--stdout--\n{}\n--stderr--\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    text.replace(&dir.to_string_lossy().into_owned(), "ROOT")
}

/// Every file under `dir`, keyed by its relative path, with its bytes.
fn tree(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let rel = p.strip_prefix(dir).expect("under dir").to_path_buf();
                out.insert(rel, fs::read(&p).expect("read emitted file"));
            }
        }
    }
    out
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("mkdir copy");
    for e in fs::read_dir(from).expect("read_dir").flatten() {
        let p = e.path();
        let name = e.file_name();
        if name == "node_modules" || name == "dist" || name == "out" {
            continue;
        }
        if p.is_dir() {
            copy_dir(&p, &to.join(&name));
        } else {
            fs::copy(&p, to.join(&name)).expect("copy file");
        }
    }
}

/// Checks `target` (a file or `.` inside `dir`) five times and, when
/// `build` is set, builds it five times, and returns a description of the
/// first difference.
fn differs(dir: &Path, target: &str, build: bool) -> Option<String> {
    let check = ["check", "--no-tsc", "--no-test", "--json", target];
    let first = run(&check, dir);
    for i in 1..RUNS {
        let again = run(&check, dir);
        if again != first {
            return Some(format!(
                "`check` run {i} differs from run 0:\n{first}\n---- run {i} ----\n{again}"
            ));
        }
    }
    if !build {
        return None;
    }
    let mut trees = Vec::new();
    for i in 0..RUNS {
        let out = dir.join(format!(".determinism-out-{i}"));
        let out_s = out.to_string_lossy().into_owned();
        let log = run(
            &["build", "--no-tsc", "--no-test", "--out", &out_s, target],
            dir,
        )
        .replace(&out_s, "OUT");
        trees.push((log, tree(&out)));
        let _ = fs::remove_dir_all(&out);
    }
    for (i, t) in trees.iter().enumerate().skip(1) {
        if t.0 != trees[0].0 {
            return Some(format!(
                "`build` run {i} prints differently:\n{}\n---- run {i} ----\n{}",
                trees[0].0, t.0
            ));
        }
        if t.1 != trees[0].1 {
            let changed: Vec<String> =
                t.1.keys()
                    .chain(trees[0].1.keys())
                    .filter(|k| t.1.get(*k) != trees[0].1.get(*k))
                    .map(|k| k.display().to_string())
                    .collect();
            return Some(format!(
                "`build` run {i} emits different bytes in {changed:?}"
            ));
        }
    }
    None
}

#[test]
fn the_four_seed_254_programs_give_one_output() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/determinism-fixtures");
    let mut cases: Vec<PathBuf> = fs::read_dir(&fixtures)
        .expect("fixtures")
        .flatten()
        .map(|e| e.path())
        .collect();
    cases.sort();
    assert_eq!(cases.len(), 4, "{cases:?}");
    let mut failures = Vec::new();
    for case in &cases {
        let scratch = support::Scratch::new("glyph_determinism");
        copy_dir(case, &scratch);
        if let Some(why) = differs(&scratch, "main.glyph", true) {
            failures.push(format!("{}: {why}", case.display()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn a_sample_of_the_corpus_gives_one_output() {
    let root = repo_root();
    let mut sample: Vec<PathBuf> = Vec::new();
    let mut catches: Vec<PathBuf> = fs::read_dir(root.join("catches"))
        .expect("catches")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    catches.sort();
    sample.extend(catches);
    let listed = Command::new("git")
        .args(["ls-files", "*.glyph"])
        .current_dir(&root)
        .output()
        .expect("git ls-files");
    let files: Vec<String> = String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter(|l| !l.starts_with("catches/") && !l.starts_with("examples/apps/"))
        .map(str::to_string)
        .collect();
    assert!(
        files.len() > 100,
        "git ls-files found {} files",
        files.len()
    );
    sample.extend(files.iter().step_by(20).map(|f| root.join(f)));

    let mut failures = Vec::new();
    for unit in &sample {
        let scratch = support::Scratch::new("glyph_determinism");
        let target = match unit.is_dir() {
            true => {
                copy_dir(unit, &scratch);
                ".".to_string()
            }
            false => {
                let name = unit
                    .file_name()
                    .expect("file name")
                    .to_string_lossy()
                    .into_owned();
                fs::copy(unit, scratch.join(&name)).expect("copy unit");
                name
            }
        };
        if let Some(why) = differs(&scratch, &target, false) {
            failures.push(format!("{}: {why}", unit.display()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn every_app_gives_one_output() {
    let apps = repo_root().join("examples/apps");
    let mut dirs: Vec<PathBuf> = fs::read_dir(&apps)
        .expect("apps")
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && fs::read_dir(p).is_ok_and(|mut r| {
                    r.any(|e| e.is_ok_and(|e| e.path().extension().is_some_and(|x| x == "glyph")))
                })
        })
        .collect();
    dirs.sort();
    assert!(dirs.len() >= 30, "found {} apps", dirs.len());
    let mut failures = Vec::new();
    for app in &dirs {
        let scratch = support::Scratch::new("glyph_determinism");
        copy_dir(app, &scratch);
        if let Some(why) = differs(&scratch, ".", true) {
            failures.push(format!("{}: {why}", app.display()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// Runs full `check` (with `tsc`) on `target` five times, in text and in
/// JSON, and returns the first difference between runs, or the first output
/// that names the scratch directory `check` built in.
fn differs_with_tsc(dir: &Path, target: &str) -> Option<String> {
    for args in [
        vec!["check", "--no-test", target],
        vec!["check", "--no-test", "--json", target],
    ] {
        let first = run(&args, dir);
        if first.contains("glyph-check-scratch") {
            return Some(format!("`{}` names the scratch directory:\n{first}", args.join(" ")));
        }
        for i in 1..RUNS {
            let again = run(&args, dir);
            if again != first {
                return Some(format!(
                    "`{}` run {i} differs from run 0:\n{first}\n---- run {i} ----\n{again}",
                    args.join(" ")
                ));
            }
        }
    }
    None
}

/// G914: `tsc` errors in the runtime's internal files and a module path in a
/// message are written under `<glyph-runtime>` and relative to the project,
/// the same on every run. `generic_component.glyph` with no `react` installed
/// gives TS2307 in `internal/react.ts`; a default import from a module with
/// no default export gives TS1192 naming the module by its path.
#[test]
fn tsc_errors_in_the_runtime_or_naming_a_module_give_one_output() {
    if !glyph_cli::test_support::tsc_available() {
        eprintln!("skipping the G914 runs: tsc not available");
        return;
    }
    let mut failures = Vec::new();

    let scratch = support::Scratch::new("glyph_determinism");
    fs::copy(
        repo_root().join("examples/corpus/generic_component.glyph"),
        scratch.join("generic_component.glyph"),
    )
    .expect("copy the corpus file");
    let text = run(&["check", "--no-test", "--json", "generic_component.glyph"], &scratch);
    assert!(
        text.contains("\"file\": \"<glyph-runtime>/internal/react.ts\""),
        "TS2307 is written under the runtime's stable name:\n{text}"
    );
    if let Some(why) = differs_with_tsc(&scratch, "generic_component.glyph") {
        failures.push(format!("generic_component: {why}"));
    }

    let scratch = support::Scratch::new("glyph_determinism");
    fs::write(
        scratch.join("package.json"),
        "{ \"name\": \"p\", \"private\": true, \"type\": \"module\", \"glyph\": {} }\n",
    )
    .expect("write package.json");
    fs::create_dir_all(scratch.join("src")).expect("mkdir src");
    fs::write(
        scratch.join("src/main.glyph"),
        "module main\n\nimport ui { default as f }\n\npub fn go() -> number {\n  f(1)\n  return 0\n}\n",
    )
    .expect("write main");
    fs::write(
        scratch.join("src/ui.glyph"),
        "module ui\n\npub fn fmt(n: number) -> string {\n  return \"x\"\n}\n",
    )
    .expect("write ui");
    let text = run(&["check", "--no-test", "--json", "."], &scratch);
    assert!(
        text.contains("Module '\\\"ui\\\"' has no default export."),
        "TS1192 names the module relative to the project:\n{text}"
    );
    if let Some(why) = differs_with_tsc(&scratch, ".") {
        failures.push(format!("default import: {why}"));
    }

    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn the_compiler_sources_use_no_hash_map_or_hash_set() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut names: Vec<PathBuf> = fs::read_dir(&crates)
        .expect("crates")
        .flatten()
        .map(|e| e.path())
        .collect();
    names.sort();
    assert!(names.len() >= 10, "{names:?}");
    let mut found = Vec::new();
    for c in &names {
        let mut stack = vec![c.join("src")];
        while let Some(d) = stack.pop() {
            let Ok(entries) = fs::read_dir(&d) else {
                continue;
            };
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                if p.extension().is_none_or(|x| x != "rs") {
                    continue;
                }
                let text = fs::read_to_string(&p).expect("read source");
                for (n, line) in text.lines().enumerate() {
                    let code = line.split("//").next().unwrap_or("");
                    let hit = ["HashMap", "HashSet", "RandomState"].iter().any(|w| {
                        code.match_indices(w).any(|(i, _)| {
                            let before = code[..i].chars().next_back();
                            let after = code[i + w.len()..].chars().next();
                            before.is_none_or(|b| !b.is_alphanumeric() && b != '_')
                                && after.is_none_or(|a| !a.is_alphanumeric() && a != '_')
                        })
                    });
                    let rel = p
                        .strip_prefix(&crates)
                        .expect("under crates")
                        .display()
                        .to_string();
                    if hit {
                        found.push(format!("{rel}:{}: {}", n + 1, line.trim()));
                    }
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "use IndexMap or IndexSet (insertion order) or a BTreeMap, so output does not depend on a \
         per-process hash seed (G912):\n{}",
        found.join("\n")
    );
}
