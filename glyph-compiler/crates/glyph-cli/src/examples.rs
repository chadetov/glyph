//! Compile-time `@example` execution (D23).
//!
//! Each `@example expr == expr` above a declaration is a test: the build runs it
//! and fails if the two sides are not equal. Rather than interpret Glyph, the
//! runner reuses the real toolchain — it splices both sides of every example
//! into the module as synthesized functions, builds the (augmented) project to
//! TypeScript, and runs a generated harness through `tsx` that **deep-compares**
//! the two values (structural equality, so `Result`/record examples work). This
//! keeps a single source of semantics: the emitter.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use glyph_ast::{Decl, Expr};
use glyph_formatter::format_expr;
use indexmap::{IndexMap, IndexSet};

use crate::build::{build_project_copy, BuildError};

#[derive(Debug, thiserror::Error)]
pub enum ExampleError {
    #[error(transparent)]
    Build(#[from] BuildError),
    #[error("io error preparing example run at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// A failed equality or a thrown example.
pub const E_EXAMPLE_FAILED: &str = "E0400";
/// A ` ```glyph @run ``` ` block that threw.
pub const E_DOC_RUN_FAILED: &str = "E0401";
/// An `@example` whose argument is not a Glyph expression.
pub const E_EXAMPLE_MALFORMED: &str = "E0402";
/// The augmented project carrying the tests did not compile.
pub const E_EXAMPLES_NOT_COMPILED: &str = "E0403";
/// The gate could not run its tests: `tsx` is absent from `PATH`, or the
/// harness exited without reporting a result for every test it was given.
pub const E_EXAMPLES_NOT_RUN: &str = "E0404";

/// One failed test, with the declaration it belongs to kept as structure.
///
/// The runner has always known which declaration a failure is about:
/// `ExampleCase::decl` plus the module path is exactly the `module::name`
/// identity the rest of the compiler uses. It used to render that identity
/// into a sentence and hand the caller the sentence, so every machine-facing
/// consumer had to parse it back out of prose whose shape nothing guaranteed.
/// The identity travels as itself now; `message` is rendered from it, so the
/// human output is unchanged.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ExampleFailure {
    /// Stable code for what went wrong (`E04xx`).
    pub code: String,
    /// The `module::name` of the declaration this test sits on, in the same
    /// spelling a `--json` diagnostic's `entity` uses. `None` for a failure
    /// that belongs to no single declaration (the gate itself could not run).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entity: Option<String>,
    /// `"example"`, `"doc-run"`, or `"gate"`.
    pub kind: String,
    /// 1-based position among that declaration's own tests of this kind.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nth: Option<usize>,
    /// What went wrong, carrying no identity prefix of its own.
    pub detail: String,
    /// The one-line rendering the text path prints.
    pub message: String,
    /// On a `compile` failure inside a test, which kind of test it sits in:
    /// `"example"` or `"doc_run"`, the spelling the analysis tools use.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// On a `compile` failure, the diagnostic the build of the copy raised,
    /// carried back to the file the author wrote (G808).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostic: Option<ExampleDiagnostic>,
}

/// One diagnostic of the gate's build, with its position in the author's
/// file rather than in the copy the gate compiled (G808).
///
/// `range` has the shape a top-level diagnostic's has. It is never a
/// position in the copy: when the copy's span cannot be carried back, it is
/// `null` and `range_absent` says why.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ExampleDiagnostic {
    pub code: String,
    pub severity: String,
    pub message: String,
    pub help: Option<String>,
    pub file: String,
    pub module: Option<String>,
    pub range: Option<crate::diagnostic::Range>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range_absent: Option<String>,
}

impl ExampleFailure {
    /// A failure that belongs to no declaration: the gate itself could not run,
    /// or the augmented project did not compile.
    pub fn gate(code: &str, detail: String) -> Self {
        ExampleFailure {
            code: code.to_string(),
            entity: None,
            kind: "gate".to_string(),
            nth: None,
            message: detail.clone(),
            detail,
            context: None,
            diagnostic: None,
        }
    }

    fn malformed(module_path: &str, decl: &str, args: &str) -> Self {
        let entity = qualified(module_path, decl);
        let detail = format!("malformed @example `{args}`");
        ExampleFailure {
            code: E_EXAMPLE_MALFORMED.to_string(),
            message: format!("{entity}: {detail}"),
            entity: Some(entity),
            kind: "example".to_string(),
            nth: None,
            detail,
            context: None,
            diagnostic: None,
        }
    }

    /// A `FAIL` line the harness printed that no entry in the identity table
    /// claims. Only reachable if the generator and the parser below disagree,
    /// which is why the line is still reported rather than dropped.
    fn unattributed(detail: String) -> Self {
        ExampleFailure {
            code: E_EXAMPLE_FAILED.to_string(),
            entity: None,
            kind: "example".to_string(),
            nth: None,
            message: detail.clone(),
            detail,
            context: None,
            diagnostic: None,
        }
    }
}

/// Outcome of running a project's `@example`s.
#[derive(Debug, Default)]
pub struct ExampleReport {
    /// Total examples found across the project.
    pub total: usize,
    /// Every failure: a failed equality, a thrown example or `@run` block, or a
    /// malformed `@example` that did not parse.
    pub failures: Vec<ExampleFailure>,
    /// False when execution was skipped because `tsx` is not on PATH.
    pub ran: bool,
    /// Set when the augmented project failed to compile; carries its
    /// diagnostics. Usually means an `@example` references something invalid.
    pub build_failed: Option<Vec<String>>,
    /// The same diagnostics as `build_failed`, in the same order, each as a
    /// `compile` failure with the test it sits in and its position in the
    /// author's file (G808).
    pub compile: Vec<ExampleFailure>,
    /// Set when the harness ran but did not report on every test: it crashed
    /// while loading a module, exited early, or printed a tally that does not
    /// match what it was given. Carries what the harness said on the way out.
    ///
    /// A test is counted as passed only when the harness reached its tally line
    /// and accounted for it. Before this, a harness that died before running
    /// anything printed no `FAIL` line, and no `FAIL` line read as success: a
    /// module importing an npm package the copy could not resolve reported its
    /// failing `@example` as passed (G280).
    pub incomplete: Option<String>,
    /// The tests left out of `total` because their module cannot be loaded: it
    /// does not compile, or it imports one that does not. One entry per module
    /// holding such tests, in project order. Only for a program that reaches
    /// none of those modules (`run_examples_for_program`); everywhere else such
    /// a module fails the gate.
    pub unreachable: Vec<UnreachableTests>,
}

/// The tests of one module that the gate before `glyph run` did not run,
/// because the module cannot be loaded and the program does not use it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreachableTests {
    /// The module's file, relative to the project root, e.g. `broken.glyph`.
    pub file: String,
    /// How many `@example`s and `@doc @run` blocks were not run.
    pub count: usize,
    /// `None` when the module itself does not compile. Otherwise the file of a
    /// module it imports, directly or not, that does not.
    pub broken_import: Option<String>,
}

impl UnreachableTests {
    /// The line `glyph run` prints for these tests, e.g. "3 examples in
    /// `broken.glyph` were not run: the module does not compile".
    pub fn message(&self) -> String {
        let (noun, verb) = if self.count == 1 {
            ("example", "was")
        } else {
            ("examples", "were")
        };
        let why = match &self.broken_import {
            None => "the module does not compile".to_string(),
            Some(dep) => format!("it imports `{dep}`, which does not compile"),
        };
        format!("{} {noun} in `{}` {verb} not run: {why}", self.count, self.file)
    }
}

impl ExampleReport {
    pub fn ok(&self) -> bool {
        self.failures.is_empty() && self.build_failed.is_none() && self.incomplete.is_none()
    }
}

struct FileExamples {
    rel: PathBuf,
    module_path: String,
    /// Every `@example` in the file, in declaration order.
    cases: Vec<ExampleCase>,
    /// Every ` ```glyph @run ``` ` block in a `@doc` (D26), in declaration order.
    runs: Vec<DocRun>,
    /// Every `@example` whose argument did not parse.
    malformed: Vec<MalformedExample>,
}

/// One `@example`, with the declaration it sits above.
///
/// A failure has to say which declaration it is about, so the binding the AST
/// already carries is kept rather than flattened away. `nth` counts within that
/// one declaration, which is what keeps a label stable: an `@example` added to
/// a different declaration used to renumber every label after it.
struct ExampleCase {
    /// The declaration the annotation is attached to, e.g. `triple`.
    decl: String,
    /// 1-based position among that declaration's own `@example`s.
    nth: usize,
    /// The left side of the equality, rendered back to Glyph text.
    lhs: String,
    /// The right side. A non-equality `@example` asserts its expression is
    /// `true`, and carries `true` here.
    rhs: String,
    /// The expression awaits (D51), so its wrapper is an `async fn` (G803).
    /// An `await` inside a lambda belongs to the lambda and does not count.
    awaits: bool,
    /// The left side as the author wrote it, which is what the copy compiles,
    /// so a diagnostic in it can be carried back to the annotation (G808).
    left: Copied,
    /// The right side as written, or `None` for a non-equality example,
    /// whose right side is `true`.
    right: Option<Copied>,
    /// The annotation's span in the file.
    at: (u32, u32),
}

/// A piece of the author's text the gate copies into its wrapper verbatim.
struct Copied {
    text: String,
    /// `(offset in text, offset in the file, length)` per token, or `None`
    /// when the text could not be matched against the file, with the reason.
    pieces: Result<Vec<(u32, u32, u32)>, &'static str>,
}

/// One ` ```glyph @run ``` ` block, with the declaration whose `@doc` holds it.
struct DocRun {
    decl: String,
    /// 1-based position among that declaration's own `@run` blocks.
    nth: usize,
    /// The block's Glyph code.
    code: String,
    /// The block awaits outside any lambda, so its wrapper is an `async fn`
    /// (G803).
    awaits: bool,
    /// `(offset in code, offset in the file, length)` per line, or why there
    /// is none.
    pieces: Result<Vec<(u32, u32, u32)>, &'static str>,
    /// The fence's extent in the file, or the `@doc` annotation's when the
    /// fence has no position of its own.
    at: (u32, u32),
}

/// An `@example` whose argument did not parse, with the declaration it sits
/// above.
struct MalformedExample {
    decl: String,
    /// The annotation's raw argument text, verbatim.
    args: String,
}

/// A declaration's identity, the way the rest of the compiler names one:
/// `orders/pricing::total`. Glyph's module namespace is flat and single, so
/// `module::name` is unique across declaration kinds.
fn qualified(module_path: &str, decl: &str) -> String {
    format!("{module_path}::{decl}")
}

/// The identity of one test in the generated harness, in the order the harness
/// runs them.
///
/// The harness reports a failure by its index into this table rather than by
/// printing a label, so the identity crosses the process boundary as itself
/// and is never re-parsed out of the line `tsx` printed.
struct TestId {
    code: &'static str,
    /// `orders/pricing::total`.
    entity: String,
    /// `"example"` or `"doc-run"`.
    kind: &'static str,
    nth: usize,
}

impl TestId {
    /// How a failure names this test: `orders/pricing::total example #2`.
    fn label(&self) -> String {
        format!("{} {} #{}", self.entity, self.kind, self.nth)
    }

    fn failure(&self, detail: String) -> ExampleFailure {
        ExampleFailure {
            code: self.code.to_string(),
            entity: Some(self.entity.clone()),
            kind: self.kind.to_string(),
            nth: Some(self.nth),
            message: format!("{}: {detail}", self.label()),
            detail,
            context: None,
            diagnostic: None,
        }
    }
}

/// Walk the project and collect every file that carries a test, along with the
/// number of executable tests and of malformed `@example`s. Parsing only; it
/// neither copies the project nor builds anything.
fn collect_project(src: &Path) -> Result<(Vec<FileExamples>, usize, usize), ExampleError> {
    let mut files = Vec::new();
    collect_glyph_files(src, src, &mut files)?;
    files.sort();

    let mut per_file = Vec::new();
    let mut total = 0;
    let mut malformed_total = 0;
    for f in &files {
        let source = read(f)?;
        let Ok(module) = glyph_parser::parse(&source) else {
            // A file that does not parse is reported by the real build; skip it
            // here so the example runner does not double-report.
            continue;
        };
        let (cases, runs, malformed) = collect_tests(&module, &source);
        if cases.is_empty() && runs.is_empty() && malformed.is_empty() {
            continue;
        }
        total += cases.len() + runs.len();
        malformed_total += malformed.len();
        let rel = f.strip_prefix(src).unwrap_or(f).to_path_buf();
        let module_path = module_path_of(&rel);
        per_file.push(FileExamples {
            rel,
            module_path,
            cases,
            runs,
            malformed,
        });
    }
    Ok((per_file, total, malformed_total))
}

/// How many executable tests (`@example` equalities plus `@doc @run` blocks)
/// the project rooted at `src` carries. Used to report what `--no-test` skips
/// without paying for a run.
pub fn count_examples(src: &Path) -> Result<usize, ExampleError> {
    let (_, total, _) = collect_project(src)?;
    Ok(total)
}

/// Run every `@example` in the project rooted at `src`.
pub fn run_examples(src: &Path) -> Result<ExampleReport, ExampleError> {
    run_examples_from(src, None)
}

/// Run the `@example`s of the project rooted at `src` before running the
/// program whose entry is the module `entry`.
///
/// A module that does not compile does not stop a program that never imports
/// it, so it does not stop this gate either: its diagnostics are the run's to
/// report, and only the tests that need it are left out. An example that is
/// wrong in itself, in any module, still fails.
pub fn run_examples_for_program(src: &Path, entry: &str) -> Result<ExampleReport, ExampleError> {
    run_examples_from(src, Some(entry))
}

fn run_examples_from(src: &Path, entry: Option<&str>) -> Result<ExampleReport, ExampleError> {
    let (mut per_file, total, malformed_total) = collect_project(src)?;

    let mut report = ExampleReport {
        total,
        ran: true,
        ..Default::default()
    };
    for fe in &per_file {
        for m in &fe.malformed {
            report
                .failures
                .push(ExampleFailure::malformed(&fe.module_path, &m.decl, &m.args));
        }
    }
    let malformed_count = report.failures.len();
    if total == 0 {
        // Only malformed examples (or none at all); nothing to execute.
        report.ran = malformed_total == 0;
        return Ok(report);
    }

    // Augment a throwaway copy of the project and build it. The directory is
    // unique per call (pid + a monotonic counter) so concurrent runs — e.g.
    // parallel tests in one process — do not clobber each other.
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("glyph-examples-{}-{n}", std::process::id()));
    let tsrc = root.join("src");
    let tout = root.join("out");
    if root.exists() {
        remove_dir_all(&root)?;
    }
    // Remove it again on the way out, whichever way we leave. Every path below
    // can return early through `?`, so cleanup cannot sit at the end of the
    // function: it has to be a drop. Without this the copy survived the run,
    // and since the gate is on by default for `glyph check` and `glyph build`,
    // a project with one `@example` left a full copy of itself in the temp
    // directory on every invocation. Four thousand of them had accumulated on
    // one machine before anybody looked.
    let _cleanup = TempProject(root.clone());
    copy_dir(src, &tsrc)?;
    let mut written: Vec<WrittenFile> = Vec::new();
    for fe in &per_file {
        if fe.cases.is_empty() && fe.runs.is_empty() {
            continue;
        }
        let path = tsrc.join(&fe.rel);
        let source = read(&path)?;
        let mut text = source.clone();
        let mut tests = Vec::new();
        // These synthesized functions are imported by the external harness, so
        // they must be `pub` to export (0.1.16 module-private default).
        // A test that awaits gets an `async` wrapper (G803).
        //
        // Each side is the author's own text (G808), so a diagnostic the
        // build raises in it is carried back to the annotation. The copy's
        // prefix is the file byte for byte, so a span there needs no mapping.
        //
        // An equality is compiled as the comparison the author wrote,
        // `(L) == (R)`, so its sides are checked as the operands of `==` are
        // in a function body: a read that may be absent stands there (D102),
        // and two sides that cannot hold the same value are E0270. The
        // harness then asserts the comparison is `true`. `==` is value
        // equality (D42), so the result is the one the structural comparison
        // of the two sides gave.
        for (i, case) in fe.cases.iter().enumerate() {
            let prefix = if case.awaits { "async " } else { "" };
            let start = text.len() as u32;
            text.push_str(&format!(
                "\npub {prefix}fn __glyph_example_{i}() {{\n  return {{ lhs: ("
            ));
            let mut pieces = Ok(Vec::new());
            let l_at = text.len() as u32;
            text.push_str(&case.left.text);
            shift_into(&mut pieces, &case.left.pieces, l_at);
            if let Some(right) = &case.right {
                text.push_str(") == (");
                let r_at = text.len() as u32;
                text.push_str(&right.text);
                shift_into(&mut pieces, &right.pieces, r_at);
            }
            let body_end = text.len() as u32;
            text.push_str("), rhs: true }\n}\n");
            tests.push(WrittenTest::new(
                &case.decl,
                glyph_db::TestContext::Example,
                case.nth,
                (l_at, body_end),
                pieces,
                (start, text.len() as u32),
                case.at,
            ));
        }
        for (i, run) in fe.runs.iter().enumerate() {
            let prefix = if run.awaits { "async " } else { "" };
            let start = text.len() as u32;
            text.push_str(&format!("\npub {prefix}fn __glyph_run_{i}() -> void {{\n"));
            let at = text.len() as u32;
            text.push_str(&run.code);
            let body_end = text.len() as u32;
            text.push_str("\n}\n");
            let mut pieces = Ok(Vec::new());
            shift_into(&mut pieces, &run.pieces, at);
            tests.push(WrittenTest::new(
                &run.decl,
                glyph_db::TestContext::DocRun,
                run.nth,
                (at, body_end),
                pieces,
                (start, text.len() as u32),
                run.at,
            ));
        }
        write(&path, &text)?;
        written.push(WrittenFile {
            module_path: fe.module_path.clone(),
            source,
            tests,
        });
    }

    // The copy lives in the temp directory, so it is built resolving packages
    // from the real project: otherwise none of its npm imports load (G280).
    let build = build_project_copy(&tsrc, &tout, false, src)?;
    if build.has_errors() {
        let (rendered, compile) = carry_back(&build, &written);
        let imports = module_imports(src)?;
        let broken = entry.and_then(|entry| broken_neighbours(entry, &imports, &build, &compile));
        let Some(broken) = broken else {
            report.build_failed = Some(rendered);
            report.compile = compile;
            return Ok(report);
        };
        per_file.retain(|fe| {
            let reached = reached_from(&fe.module_path, &imports);
            let Some(first) = reached.iter().find(|m| broken.contains(*m)) else {
                return true;
            };
            let count = fe.cases.len() + fe.runs.len();
            if count > 0 {
                report.unreachable.push(UnreachableTests {
                    file: fe.rel.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/"),
                    count,
                    broken_import: (!broken.contains(&fe.module_path)).then(|| format!("{first}.glyph")),
                });
            }
            false
        });
        report.total = per_file.iter().map(|fe| fe.cases.len() + fe.runs.len()).sum();
        if report.total == 0 {
            return Ok(report);
        }
    }

    // Generate and run the harness. `ids` is how a `FAIL` line maps back to
    // the declaration it is about.
    let (harness, ids) = generate_harness(&per_file);
    write(&tout.join("__glyph_examples.ts"), &harness)?;
    let tsconfig = tout.join("tsconfig.json");
    let entry = tout.join("__glyph_examples.ts");
    match Command::new("tsx")
        .arg("--tsconfig")
        .arg(&tsconfig)
        .arg(&entry)
        .output()
    {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            for line in stdout.lines() {
                let Some(rest) = line.strip_prefix("FAIL ") else {
                    continue;
                };
                // `<index>\t<detail>`: the index is ours, minted alongside the
                // harness, so the identity is looked up rather than recovered
                // from the text. Splitting on the first tab only, because a
                // thrown error's own message may carry one.
                let attributed = match rest.split_once('\t') {
                    Some((index, detail)) => index
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| ids.get(i))
                        .map(|id| id.failure(detail.to_string())),
                    None => None,
                };
                report.failures.push(
                    attributed
                        .unwrap_or_else(|| ExampleFailure::unattributed(rest.to_string())),
                );
            }
            report.incomplete = harness_incomplete(
                &stdout,
                &String::from_utf8_lossy(&out.stderr),
                out.status,
                ids.len(),
                report.failures.len() - malformed_count,
            );
            Ok(report)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            report.ran = false;
            Ok(report)
        }
        Err(e) => Err(ExampleError::Io {
            path: entry,
            source: e,
        }),
    }
}

/// What each module under `src` imports, by module path. A module that does not
/// parse is left out; the build reports it.
fn module_imports(src: &Path) -> Result<IndexMap<String, Vec<String>>, ExampleError> {
    let mut files = Vec::new();
    collect_glyph_files(src, src, &mut files)?;
    let mut imports = IndexMap::new();
    for file in &files {
        let Ok(module) = glyph_parser::parse(&read(file)?) else {
            continue;
        };
        let paths = module
            .items
            .iter()
            .filter_map(|d| match d {
                Decl::Import(i) => Some(&i.path.segments),
                _ => None,
            })
            .map(|segments| segments.iter().map(|s| s.as_ref()).collect::<Vec<_>>().join("/"))
            .collect();
        imports.insert(module_path_of(file.strip_prefix(src).unwrap_or(file)), paths);
    }
    Ok(imports)
}

/// `entry` and every module it reaches through imports.
fn reached_from(entry: &str, imports: &IndexMap<String, Vec<String>>) -> IndexSet<String> {
    let mut reached = IndexSet::new();
    let mut next = vec![entry.to_string()];
    while let Some(module) = next.pop() {
        if let Some(paths) = imports.get(&module) {
            next.extend(paths.iter().filter(|p| !reached.contains(*p)).cloned());
        }
        reached.insert(module);
    }
    reached
}

/// The modules that failed the gate's build, when every error is in the code of
/// a module the program at `entry` does not reach. `None` when any is not: in
/// the program, in an example or `@run` block, or in no module at all.
fn broken_neighbours(
    entry: &str,
    imports: &IndexMap<String, Vec<String>>,
    build: &crate::build::BuildReport,
    compile: &[ExampleFailure],
) -> Option<IndexSet<String>> {
    let program = reached_from(entry, imports);
    build
        .structured
        .iter()
        .zip(compile)
        .filter(|(d, _)| d.severity == "error")
        .map(|(d, failure)| {
            let module = d.module.clone()?;
            (failure.context.is_none() && !program.contains(&module)).then_some(module)
        })
        .collect()
}

/// A file of the copy the gate appended tests to, with what it needs to carry
/// a diagnostic in the copy back to the file the author wrote (G808).
struct WrittenFile {
    module_path: String,
    /// The author's file, which is the copy's prefix byte for byte.
    source: String,
    tests: Vec<WrittenTest>,
}

/// One appended test.
struct WrittenTest {
    /// The test's own text in the copy and the pieces of it copied verbatim,
    /// read through the analysis database's own lookup.
    region: glyph_db::TestRegion,
    /// Why the test's text has no pieces to read, when it has none.
    unread: Option<&'static str>,
    /// The whole wrapper in the copy, scaffolding included.
    wrapper: (u32, u32),
    /// The annotation (or fence) in the file, where a span in the wrapper's
    /// scaffolding is reported.
    at: (u32, u32),
}

impl WrittenTest {
    fn new(
        decl: &str,
        context: glyph_db::TestContext,
        nth: usize,
        body: (u32, u32),
        pieces: Result<Vec<(u32, u32, u32)>, &'static str>,
        wrapper: (u32, u32),
        at: (u32, u32),
    ) -> Self {
        let (pieces, unread) = match pieces {
            Ok(p) => (p, None),
            Err(why) => (Vec::new(), Some(why)),
        };
        WrittenTest {
            region: glyph_db::TestRegion::new(decl.to_string(), context, nth, body, pieces),
            unread,
            wrapper,
            at,
        }
    }
}

/// Append `from`'s pieces, shifted to start at `at` in the copy, to `into`.
/// A side with no pieces leaves the whole test without them, with its reason.
fn shift_into(
    into: &mut Result<Vec<(u32, u32, u32)>, &'static str>,
    from: &Result<Vec<(u32, u32, u32)>, &'static str>,
    at: u32,
) {
    match (into.as_mut(), from) {
        (Ok(all), Ok(more)) => all.extend(more.iter().map(|(c, f, n)| (at + c, *f, *n))),
        (Ok(_), Err(why)) => *into = Err(*why),
        (Err(_), _) => {}
    }
}

/// Every diagnostic of the gate's build, rendered against the author's file
/// and as a `compile` failure with the test it sits in (G808).
///
/// A span in the copy's prefix is already a span of the file. A span inside
/// an appended test goes back through the test's pieces to the exact text it
/// covers; one in the wrapper the gate wrote around that text goes to the
/// whole annotation or fence. No span in the copy is ever reported as it is.
fn carry_back(
    build: &crate::build::BuildReport,
    written: &[WrittenFile],
) -> (Vec<String>, Vec<ExampleFailure>) {
    let mut rendered = Vec::with_capacity(build.diagnostics.len());
    let mut compile = Vec::with_capacity(build.diagnostics.len());
    for (i, text) in build.diagnostics.iter().enumerate() {
        let Some(d) = build.structured.get(i) else {
            rendered.push(text.clone());
            compile.push(ExampleFailure::gate(E_EXAMPLES_NOT_COMPILED, text.clone()));
            continue;
        };
        let file = d
            .module
            .as_deref()
            .and_then(|m| written.iter().find(|w| w.module_path == m));
        let (start, end) = (d.range.start.offset, d.range.end.offset);
        let in_test = file.and_then(|w| {
            (end as usize > w.source.len())
                .then(|| {
                    w.tests
                        .iter()
                        .find(|t| t.wrapper.0 <= start && end <= t.wrapper.1)
                })
                .flatten()
                .map(|t| (w, t))
        });
        let mut diagnostic = ExampleDiagnostic {
            code: d.code.clone(),
            severity: d.severity.clone(),
            message: d.message.clone(),
            help: d.help.clone(),
            file: d.file.clone(),
            module: d.module.clone(),
            range: Some(d.range.clone()),
            range_absent: None,
        };
        let Some((w, t)) = in_test else {
            // The author's own code, or a file the gate did not touch: the
            // copy holds it unchanged, so the span and the rendering stand.
            rendered.push(text.clone());
            compile.push(compile_failure(text.clone(), None, diagnostic));
            continue;
        };
        let (span, range) = match (t.region.map(start, end), t.unread) {
            (Some(exact), _) => (exact, true),
            (None, None) => (t.at, true),
            (None, Some(why)) => {
                diagnostic.range_absent = Some(why.to_string());
                (t.at, false)
            }
        };
        diagnostic.range = range.then(|| crate::diagnostic::Range {
            start: crate::diagnostic::pos_of(&w.source, span.0),
            end: crate::diagnostic::pos_of(&w.source, span.1),
        });
        let again = crate::render::render_structured(&w.module_path, &w.source, span, d, false);
        rendered.push(again.clone());
        compile.push(compile_failure(again, Some((w, t)), diagnostic));
    }
    (rendered, compile)
}

fn compile_failure(
    detail: String,
    test: Option<(&WrittenFile, &WrittenTest)>,
    diagnostic: ExampleDiagnostic,
) -> ExampleFailure {
    ExampleFailure {
        code: E_EXAMPLES_NOT_COMPILED.to_string(),
        entity: test.map(|(w, t)| qualified(&w.module_path, &t.region.decl)),
        kind: "compile".to_string(),
        nth: test.map(|(_, t)| t.region.nth),
        message: detail.clone(),
        detail,
        context: test.map(|(_, t)| t.region.context.wire().to_string()),
        diagnostic: Some(diagnostic),
    }
}

/// The prefix of the harness's closing tally line, `__GLYPH_EXAMPLES__ <total>
/// <failed>`.
const TALLY: &str = "__GLYPH_EXAMPLES__ ";

/// Why a finished harness run cannot be trusted, or `None` when it reported on
/// every test it was given.
///
/// The harness is trusted only when it printed its tally, the tally counts
/// exactly the `expected` tests generated for it, its failure count matches the
/// `FAIL` lines it printed, and its exit status agrees. Anything else means
/// some test was never run or never reported, and an unreported test must not
/// be read as a passing one.
fn harness_incomplete(
    stdout: &str,
    stderr: &str,
    status: std::process::ExitStatus,
    expected: usize,
    fail_lines: usize,
) -> Option<String> {
    harness_untrusted(
        &HarnessRun { tally: TALLY, noun: "test" },
        stdout,
        stderr,
        status,
        expected,
        fail_lines,
    )
}

/// What a generated harness is called in a verdict, and the prefix of the
/// closing tally line it prints as `<prefix><total> <failed>`.
pub(crate) struct HarnessRun<'a> {
    pub tally: &'a str,
    /// `test` for the example runner, `benchmark` for `glyph bench`.
    pub noun: &'a str,
}

/// The rule [`harness_incomplete`] applies, shared with `glyph bench` (G287):
/// a harness is trusted only when its tally accounts for every item it was
/// given and its exit status agrees.
pub(crate) fn harness_untrusted(
    run: &HarnessRun<'_>,
    stdout: &str,
    stderr: &str,
    status: std::process::ExitStatus,
    expected: usize,
    fail_lines: usize,
) -> Option<String> {
    let HarnessRun { tally: prefix, noun } = *run;
    let tally = stdout
        .lines()
        .rev()
        .find_map(|l| l.strip_prefix(prefix))
        .and_then(|rest| {
            let mut parts = rest.split_whitespace();
            let total = parts.next()?.parse::<usize>().ok()?;
            let failed = parts.next()?.parse::<usize>().ok()?;
            Some((total, failed))
        });
    let exit = match status.code() {
        Some(c) => format!("exit code {c}"),
        None => "a signal".to_string(),
    };
    let problem = match tally {
        None => format!(
            "the {noun} harness stopped before reporting any result ({exit}), \
             so none of the {expected} {noun}(s) ran to a verdict"
        ),
        Some((total, _)) if total != expected => format!(
            "the {noun} harness reported {total} {noun}(s) but was given {expected} ({exit})"
        ),
        Some((_, failed)) if failed != fail_lines => format!(
            "the {noun} harness counted {failed} failure(s) but reported {fail_lines} ({exit})"
        ),
        Some((_, failed)) if (failed == 0) != status.success() => {
            format!("the {noun} harness reported {failed} failure(s) but ended with {exit}")
        }
        Some(_) => return None,
    };
    let said = stderr.trim();
    if said.is_empty() {
        Some(problem)
    } else {
        // Node opens an uncaught error with the source line it was thrown
        // from and closes it with a stack trace; the cause (`Error: Cannot find
        // module 'x'`) sits between. Start there when there is one, and keep a
        // few lines of what follows.
        let lines: Vec<&str> = said.lines().collect();
        let names_error = |l: &&str| {
            l.split_once(':')
                .is_some_and(|(head, _)| head.trim().ends_with("Error"))
        };
        let from = lines.iter().position(names_error).unwrap_or(0);
        let head: Vec<&str> = lines[from..].iter().take(8).copied().collect();
        Some(format!("{problem}:\n{}", head.join("\n")))
    }
}

/// For a module, collect its `@example`s, its `@doc` `@run` blocks, and any
/// `@example` whose argument failed to parse. Each one keeps the declaration it
/// was written above, and is numbered within that declaration.
fn collect_tests(
    module: &glyph_ast::Module,
    source: &str,
) -> (Vec<ExampleCase>, Vec<DocRun>, Vec<MalformedExample>) {
    let mut cases = Vec::new();
    let mut runs = Vec::new();
    let mut malformed = Vec::new();
    for decl in &module.items {
        let Some((name, annotations)) = decl_target(decl) else {
            continue;
        };
        let mut examples_here = 0;
        let mut runs_here = 0;
        for ann in annotations {
            match ann.name.as_ref() {
                "example" => {
                    // Position among this declaration's `@example`s, counted
                    // whether or not the argument parses, so one that does not
                    // does not shift the numbering of the rest.
                    examples_here += 1;
                    let parsed = glyph_parser::parse_expression(&ann.raw_args);
                    let awaits = parsed.as_ref().is_ok_and(expr_awaits);
                    let (lhs, rhs, right_at) = match parsed {
                        Ok(Expr::Binary {
                            op: glyph_ast::BinOp::Eq,
                            left,
                            right,
                            ..
                        }) => (format_expr(&left), format_expr(&right), Some(right.span().start)),
                        // A non-equality example asserts the expression is `true`.
                        Ok(other) => (format_expr(&other), "true".to_string(), None),
                        Err(_) => {
                            malformed.push(MalformedExample {
                                decl: name.to_string(),
                                args: ann.raw_args.clone(),
                            });
                            continue;
                        }
                    };
                    let (left, right) = copied_sides(source, ann, right_at, &lhs, &rhs);
                    cases.push(ExampleCase {
                        decl: name.to_string(),
                        nth: examples_here,
                        lhs,
                        rhs,
                        awaits,
                        left,
                        right,
                        at: (ann.span.start, ann.span.end),
                    });
                }
                "doc" => {
                    // The same reader the analysis database resolves these
                    // fences with, so a fence the gate runs is a fence
                    // `glyph_impact` indexes (G506).
                    let body_at = glyph_db::doc_body_at(source, ann);
                    for fence in glyph_ast::run_fences(glyph_ast::doc_body(&ann.raw_args)) {
                        runs_here += 1;
                        let awaits = run_awaits(&fence.code);
                        let (pieces, at) = match body_at {
                            Some(b) => {
                                let pieces: Vec<(u32, u32, u32)> = fence
                                    .lines
                                    .iter()
                                    .map(|(code, md, n)| (*code as u32, (b + md) as u32, *n as u32))
                                    .collect();
                                let at = match (pieces.first(), pieces.last()) {
                                    (Some(first), Some(last)) => (first.1, last.1 + last.2),
                                    _ => (ann.span.start, ann.span.end),
                                };
                                (Ok(pieces), at)
                            }
                            None => (
                                Err("the `@doc` argument is not one slice of the file, so a \
                                     position in the fence has no place in it to report"),
                                (ann.span.start, ann.span.end),
                            ),
                        };
                        runs.push(DocRun {
                            decl: name.to_string(),
                            nth: runs_here,
                            code: fence.code,
                            awaits,
                            pieces,
                            at,
                        });
                    }
                }
                _ => {}
            }
        }
    }
    (cases, runs, malformed)
}

/// The two sides of an `@example` as the author wrote them, each with where
/// its tokens sit in the file (G808).
///
/// The argument is split at the `==` the parser read as the top of the
/// expression: the last `==` token that ends before the right side starts,
/// since only opening brackets can stand between the two. Each side keeps its
/// own text, brackets and spacing included, so the copy compiles what the
/// author wrote and a span in it is carried back token for token through
/// `glyph_db::example_pieces`, the reader the analysis database uses for the
/// same annotation.
///
/// When the argument cannot be split as written, the reprinted sides are
/// copied instead, as the gate always did, and a position in them is not
/// carried back.
fn copied_sides(
    source: &str,
    ann: &glyph_ast::Annotation,
    right_at: Option<u32>,
    lhs: &str,
    rhs: &str,
) -> (Copied, Option<Copied>) {
    let raw = ann.raw_args.as_str();
    let reprinted = |text: &str| Copied {
        text: text.to_string(),
        pieces: Err("the argument could not be split at its `==` as written, so a position \
                     in it has no place in the file to report"),
    };
    let split = match right_at {
        None => Some((0..raw.len(), None)),
        Some(right_at) => glyph_lexer::tokenize(raw).ok().and_then(|tokens| {
            tokens
                .iter()
                .rfind(|t| t.token == glyph_lexer::Token::EqEq && t.span.end <= right_at)
                .map(|op| {
                    (
                        0..op.span.start as usize,
                        Some(op.span.end as usize..raw.len()),
                    )
                })
        }),
    };
    let Some((left, right)) = split else {
        return (reprinted(lhs), right_at.map(|_| reprinted(rhs)));
    };
    let pieces = glyph_db::example_pieces(source, ann);
    let side = |range: std::ops::Range<usize>| Copied {
        text: raw[range.clone()].to_string(),
        pieces: match &pieces {
            Some(all) => Ok(all
                .iter()
                .filter(|(at, _, n)| range.start as u32 <= *at && at + n <= range.end as u32)
                .map(|(at, file, n)| (at - range.start as u32, *file, *n))
                .collect()),
            None => Err("its argument could not be matched token for token against the text \
                         it was read from, so a position in it has no place in the file to \
                         report"),
        },
    };
    (side(left), right.map(side))
}

/// A declaration's name together with its annotations. `None` for an `import`,
/// which declares no name of its own and carries no annotations, so there is no
/// case where an annotation is found with no declaration to attribute it to.
fn decl_target(d: &Decl) -> Option<(&str, &[glyph_ast::Annotation])> {
    match d {
        Decl::Fn(x) => Some((x.name.as_ref(), &x.annotations)),
        Decl::Type(x) => Some((x.name.as_ref(), &x.annotations)),
        Decl::Const(x) => Some((x.name.as_ref(), &x.annotations)),
        Decl::Component(x) => Some((x.name.as_ref(), &x.annotations)),
        Decl::Interface(x) => Some((x.name.as_ref(), &x.annotations)),
        Decl::Import(_) => None,
    }
}

/// Whether `e` awaits outside any lambda (G803). A lambda is its own scope:
/// an `await` in its body makes the lambda async, not the example around it,
/// and E0222 there stays correct. A `match` arm written as a block is the
/// example's own scope and counts.
fn expr_awaits(e: &Expr) -> bool {
    if matches!(e, Expr::Await { .. }) {
        return true;
    }
    if matches!(e, Expr::Lambda { .. }) {
        return false;
    }
    let mut found = false;
    glyph_ast::visit::child_exprs(e, &mut |c| found = found || expr_awaits(c));
    glyph_ast::visit::child_blocks(e, &mut |b| found = found || block_awaits(b));
    found
}

fn block_awaits(b: &glyph_ast::Block) -> bool {
    b.stmts.iter().any(|s| {
        let mut found = false;
        glyph_ast::visit::stmt_exprs(s, &mut |e| found = found || expr_awaits(e));
        glyph_ast::visit::stmt_blocks(s, &mut |b| found = found || block_awaits(b));
        found
    })
}

/// Whether a `@doc` `@run` block awaits outside any lambda (G803). The block
/// is read as the body it becomes; one that does not parse is left sync, and
/// the build of the copy reports it as before.
fn run_awaits(code: &str) -> bool {
    let probe = format!("module __glyph_run_probe\n\nfn __glyph_run() -> void {{\n{code}\n}}\n");
    let Ok(module) = glyph_parser::parse(&probe) else {
        return false;
    };
    module.items.iter().any(|d| matches!(d, Decl::Fn(f) if block_awaits(&f.body)))
}

/// The TypeScript harness: import each module's example functions, deep-compare
/// the two sides, and exit non-zero on any mismatch.
fn generate_harness(per_file: &[FileExamples]) -> (String, Vec<TestId>) {
    let mut out = String::new();
    let mut ids: Vec<TestId> = Vec::new();
    out.push_str("import \"./.glyph-runtime/glyph-bootstrap.ts\";\n");
    let with_tests: Vec<&FileExamples> = per_file
        .iter()
        .filter(|f| !f.cases.is_empty() || !f.runs.is_empty())
        .collect();
    for (k, fe) in with_tests.iter().enumerate() {
        out.push_str(&format!("import * as m{k} from \"./{}.ts\";\n", fe.module_path));
    }
    out.push_str(DEEP_EQUAL);
    // One async IIFE around the tests, so an async example's wrapper can be
    // awaited (G803). Awaiting a value that is not a promise gives the value,
    // so a sync wrapper behaves as before, and the tests still run one after
    // another in declaration order.
    out.push_str("(async () => {\nlet failed = 0;\nlet total = 0;\n");
    for (k, fe) in with_tests.iter().enumerate() {
        for (i, case) in fe.cases.iter().enumerate() {
            let t = ids.len();
            ids.push(TestId {
                code: E_EXAMPLE_FAILED,
                entity: qualified(&fe.module_path, &case.decl),
                kind: "example",
                nth: case.nth,
            });
            let detail = js_string(&format!(
                "({}) != ({})",
                one_line(&case.lhs),
                one_line(&case.rhs)
            ));
            out.push_str(&format!(
                "total++;\ntry {{\n  const __e = await m{k}.__glyph_example_{i}();\n  \
                 if (!deepEqual(__e.lhs, __e.rhs)) {{ console.log(\"FAIL {t}\\t\" + {detail}); failed++; }}\n\
                 }} catch (err) {{ console.log(\"FAIL {t}\\tthrew \" + String(err)); failed++; }}\n"
            ));
        }
        for (i, run) in fe.runs.iter().enumerate() {
            let t = ids.len();
            ids.push(TestId {
                code: E_DOC_RUN_FAILED,
                entity: qualified(&fe.module_path, &run.decl),
                kind: "doc-run",
                nth: run.nth,
            });
            out.push_str(&format!(
                "total++;\ntry {{\n  await m{k}.__glyph_run_{i}();\n\
                 }} catch (err) {{ console.log(\"FAIL {t}\\t\" + String(err)); failed++; }}\n"
            ));
        }
    }
    out.push_str(
        "console.log(\"__GLYPH_EXAMPLES__ \" + total + \" \" + failed);\nprocess.exit(failed ? 1 : 0);\n})();\n",
    );
    (out, ids)
}

/// A structural-equality helper used by the harness.
const DEEP_EQUAL: &str = r#"
function deepEqual(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false;
  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
    return a.every((x, i) => deepEqual(x, b[i]));
  }
  const ao = a as Record<string, unknown>;
  const bo = b as Record<string, unknown>;
  // Ignore function-valued properties: a value's methods (e.g. Result's
  // map/map_err) are behavior, not data, and differ by instance.
  const ak = Object.keys(ao).filter((k) => typeof ao[k] !== "function");
  const bk = Object.keys(bo).filter((k) => typeof bo[k] !== "function");
  if (ak.length !== bk.length) return false;
  return ak.every((k) => Object.prototype.hasOwnProperty.call(bo, k) && deepEqual(ao[k], bo[k]));
}
"#;

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn js_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn module_path_of(rel: &Path) -> String {
    rel.with_extension("")
        .to_string_lossy()
        .replace(std::path::MAIN_SEPARATOR, "/")
}

// ----- small fs helpers -----

fn read(path: &Path) -> Result<String, ExampleError> {
    std::fs::read_to_string(path).map_err(|e| ExampleError::Io {
        path: path.to_path_buf(),
        source: e,
    })
}

fn write(path: &Path, contents: &str) -> Result<(), ExampleError> {
    std::fs::write(path, contents).map_err(|e| ExampleError::Io {
        path: path.to_path_buf(),
        source: e,
    })
}

/// Removes the throwaway project copy when the run leaves, successfully or not.
///
/// A failure to clean up is deliberately silent: the run's own result is what
/// the caller asked for, and losing it to report a temp-directory problem would
/// trade a real answer for a janitorial one.
struct TempProject(std::path::PathBuf);

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn remove_dir_all(path: &Path) -> Result<(), ExampleError> {
    std::fs::remove_dir_all(path).map_err(|e| ExampleError::Io {
        path: path.to_path_buf(),
        source: e,
    })
}

/// Same boundary rule as the build walk: a nested Glyph project (D41) is not
/// part of the enclosing project's compilation, so its `@example`s are not run
/// from here either (they would not resolve against this root).
fn collect_glyph_files(
    dir: &Path,
    project_root: &Path,
    out: &mut Vec<PathBuf>,
) -> Result<(), ExampleError> {
    for entry in std::fs::read_dir(dir).map_err(|e| ExampleError::Io {
        path: dir.to_path_buf(),
        source: e,
    })? {
        let entry = entry.map_err(|e| ExampleError::Io {
            path: dir.to_path_buf(),
            source: e,
        })?;
        let path = entry.path();
        let meta = entry.metadata().map_err(|e| ExampleError::Io {
            path: path.clone(),
            source: e,
        })?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with('.') || name == "target" || name == "node_modules" {
                continue;
            }
            if path != project_root && crate::config::is_project_root(&path) {
                continue;
            }
            collect_glyph_files(&path, project_root, out)?;
        } else if meta.is_file() && path.extension().and_then(|e| e.to_str()) == Some("glyph") {
            out.push(path);
        }
    }
    Ok(())
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), ExampleError> {
    std::fs::create_dir_all(to).map_err(|e| ExampleError::Io {
        path: to.to_path_buf(),
        source: e,
    })?;
    for entry in std::fs::read_dir(from).map_err(|e| ExampleError::Io {
        path: from.to_path_buf(),
        source: e,
    })? {
        let entry = entry.map_err(|e| ExampleError::Io {
            path: from.to_path_buf(),
            source: e,
        })?;
        let dest = to.join(entry.file_name());
        let ft = entry.file_type().map_err(|e| ExampleError::Io {
            path: entry.path(),
            source: e,
        })?;
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            copy_dir(&entry.path(), &dest)?;
        } else {
            std::fs::copy(entry.path(), &dest).map_err(|e| ExampleError::Io {
                path: entry.path(),
                source: e,
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two functions, one `@example` each. `triple`'s is deliberately wrong:
    /// nothing here executes it, the tests read the label the harness would
    /// print when it fails.
    const ONE_EACH: &str = "\
@example double(2) == 4
fn double(n: number) -> number { return n * 2 }

@example triple(2) == 7
fn triple(n: number) -> number { return n * 3 }
";

    /// The same file with one more `@example` added to `double`.
    const TWO_ON_DOUBLE: &str = "\
@example double(2) == 4
@example double(3) == 6
fn double(n: number) -> number { return n * 2 }

@example triple(2) == 7
fn triple(n: number) -> number { return n * 3 }
";

    fn file_examples(module_path: &str, source: &str) -> FileExamples {
        let module = glyph_parser::parse(source).expect("the test source parses");
        let (cases, runs, malformed) = collect_tests(&module, source);
        FileExamples {
            rel: PathBuf::from(format!("{module_path}.glyph")),
            module_path: module_path.to_string(),
            cases,
            runs,
            malformed,
        }
    }

    /// Every `FAIL` line the generated harness can print, as `(label, the
    /// static part of the detail)`. The label is *not* read out of the harness
    /// any more: the harness prints an index, and the label comes from the
    /// identity table minted beside it, which is exactly the path
    /// `run_examples` takes. Assumes no test expression contains `);`.
    fn fail_lines(source: &str) -> Vec<(String, String)> {
        let (harness, ids) = generate_harness(&[file_examples("main", source)]);
        let mut out = Vec::new();
        for seg in harness.split("console.log(\"FAIL ").skip(1) {
            let call = &seg[..seg.find(");").expect("a complete console.log call")];
            // The opening quote was consumed by the split, so the first piece
            // of a `"` split is still inside the literal, and every second
            // piece after it is another literal.
            let mut pieces = call.split('"');
            let head = pieces.next().expect("the FAIL literal continues");
            let (idx, first) = head
                .split_once("\\t")
                .expect("the index is tab-separated from the detail");
            let id = &ids[idx.parse::<usize>().expect("a numeric test index")];
            let mut detail = first.to_string();
            for (i, piece) in pieces.enumerate() {
                if i % 2 == 1 {
                    detail.push_str(piece);
                }
            }
            out.push((id.label(), detail));
        }
        out
    }

    /// The label of the one `FAIL` line whose message mentions `needle`.
    fn label_of(source: &str, needle: &str) -> String {
        let lines = fail_lines(source);
        match lines.iter().find(|(_, msg)| msg.contains(needle)) {
            Some((label, _)) => label.clone(),
            None => panic!("no FAIL line mentions `{needle}`: {lines:?}"),
        }
    }

    #[test]
    fn an_example_failure_names_the_declaration_it_is_about() {
        let mut labels: Vec<String> = fail_lines(ONE_EACH).into_iter().map(|(l, _)| l).collect();
        labels.dedup();
        let expected = ["main::double example #1", "main::triple example #1"];
        assert_eq!(labels, expected);
    }

    /// The identity a failure carries is structure, not a sentence to parse.
    /// `--json` consumers read `entity`/`nth`/`code` off the failure; the
    /// prose `message` is rendered from those, not the other way round.
    #[test]
    fn a_failure_carries_the_declaration_as_structure() {
        let (_harness, ids) = generate_harness(&[file_examples("orders/pricing", ONE_EACH)]);
        let f = ids[1].failure("(triple(2)) != (7)".to_string());
        assert_eq!(f.entity.as_deref(), Some("orders/pricing::triple"));
        assert_eq!(f.nth, Some(1));
        assert_eq!(f.kind, "example");
        assert_eq!(f.code, E_EXAMPLE_FAILED);
        assert_eq!(f.detail, "(triple(2)) != (7)");
        assert_eq!(
            f.message,
            "orders/pricing::triple example #1: (triple(2)) != (7)"
        );
    }

    #[test]
    fn an_example_added_to_another_declaration_does_not_relabel_this_one() {
        let before = label_of(ONE_EACH, "triple(2)");
        let after = label_of(TWO_ON_DOUBLE, "triple(2)");
        assert_eq!(
            after, before,
            "an @example added to `double` renumbered `triple`'s label"
        );
        assert_eq!(before, "main::triple example #1");
    }

    /// An exit status with code `c`. Unix-only: the standard library builds one
    /// from a raw wait status there and nowhere portable.
    #[cfg(unix)]
    fn exited(c: i32) -> std::process::ExitStatus {
        use std::os::unix::process::ExitStatusExt;
        std::process::ExitStatus::from_raw(c << 8)
    }

    #[cfg(unix)]
    #[test]
    fn a_harness_that_reports_every_test_is_trusted() {
        assert_eq!(harness_incomplete("__GLYPH_EXAMPLES__ 2 0\n", "", exited(0), 2, 0), None);
        let out = "FAIL 1\tx\n__GLYPH_EXAMPLES__ 2 1\n";
        assert_eq!(harness_incomplete(out, "", exited(1), 2, 1), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_harness_with_no_tally_ran_nothing_to_a_verdict() {
        let why = harness_incomplete("", "Error: Cannot find module 'tinypad'\n", exited(1), 3, 0)
            .expect("no tally is never a pass");
        assert!(why.contains("none of the 3 test(s)"), "{why}");
        assert!(why.contains("Cannot find module 'tinypad'"), "{why}");
        // A clean exit without the tally (a module calling `process.exit(0)`
        // at load) is the same: nothing was reported.
        assert!(harness_incomplete("", "", exited(0), 1, 0).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn a_tally_that_disagrees_with_the_run_is_not_trusted() {
        // Fewer tests than were generated.
        assert!(harness_incomplete("__GLYPH_EXAMPLES__ 1 0\n", "", exited(0), 2, 0).is_some());
        // A failure counted but not reported as a `FAIL` line.
        assert!(harness_incomplete("__GLYPH_EXAMPLES__ 2 1\n", "", exited(1), 2, 0).is_some());
        // No failures, but the process says otherwise.
        assert!(harness_incomplete("__GLYPH_EXAMPLES__ 2 0\n", "", exited(3), 2, 0).is_some());
    }

    /// G803: only a test that awaits outside a lambda gets an async wrapper,
    /// so every other wrapper is written as before.
    #[test]
    fn only_a_test_that_awaits_is_async() {
        let src = "\
@example double(2) == 4
@example (await later(2)) == 4
@example apply(fn(n: number) -> number { return await later(n) }) == 4
@example match (await later(1)) { 2 => true, else => false, }
@doc \"\"\"
```glyph @run
assert(double(1) == 2)
```

```glyph @run
let v = await later(1)
assert(v == 2)
```
\"\"\"
fn double(n: number) -> number { return n * 2 }
";
        let fe = file_examples("main", src);
        let awaits: Vec<bool> = fe.cases.iter().map(|c| c.awaits).collect();
        assert_eq!(awaits, [false, true, false, true]);
        let runs: Vec<bool> = fe.runs.iter().map(|r| r.awaits).collect();
        assert_eq!(runs, [false, true]);
    }

    /// The harness awaits each wrapper inside one async function, so the
    /// tests run in order and the tally line is printed last.
    #[test]
    fn the_harness_awaits_each_test_in_order() {
        let (harness, _) = generate_harness(&[file_examples("main", ONE_EACH)]);
        assert!(harness.contains("(async () => {\nlet failed = 0;"), "{harness}");
        assert!(harness.contains("const __e = await m0.__glyph_example_0();"), "{harness}");
        assert!(harness.contains("const __e = await m0.__glyph_example_1();"), "{harness}");
        assert!(harness.ends_with("process.exit(failed ? 1 : 0);\n})();\n"), "{harness}");
    }

    // ----- G808: a diagnostic of the gate's build, at the annotation -----

    /// Run the gate over a one-project tree written from `(path, text)` pairs
    /// and return what it reported.
    fn gate(name: &str, files: &[(&str, &str)]) -> ExampleReport {
        let root = crate::test_support::scratch_path(&format!("glyph-g808-{name}"));
        let _ = std::fs::remove_dir_all(&root);
        let src = root.join("src");
        for (path, text) in files {
            let p = src.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, text).unwrap();
        }
        std::fs::write(root.join("package.json"), "{\"name\":\"p\",\"private\":true,\"glyph\":{}}")
            .unwrap();
        let report = run_examples(&src).expect("the gate runs");
        let _ = std::fs::remove_dir_all(&root);
        report
    }

    /// Every compile failure the gate reported, as `(code, line, col, text the
    /// range covers, context, entity, nth)`, after checking the invariant every
    /// one of them has to hold: no generated name and no line past the end of
    /// its file, in the rendering or the structure.
    /// `(code, line, col, text the range covers, context, entity, nth)`.
    type Site = (String, u32, u32, Option<String>, Option<String>, Option<String>, Option<usize>);

    fn compile_sites(report: &ExampleReport, files: &[(&str, &str)]) -> Vec<Site> {
        let rendered = report.build_failed.as_ref().expect("the examples did not compile");
        assert_eq!(rendered.len(), report.compile.len());
        let mut out = Vec::new();
        for (text, f) in rendered.iter().zip(&report.compile) {
            assert_eq!(&f.detail, text);
            assert_eq!(f.kind, "compile");
            assert_eq!(f.code, E_EXAMPLES_NOT_COMPILED);
            for s in [text.as_str(), f.diagnostic.as_ref().unwrap().help.as_deref().unwrap_or("")] {
                assert!(!s.contains("__glyph_example_"), "{s}");
                assert!(!s.contains("__glyph_run_"), "{s}");
            }
            let d = f.diagnostic.as_ref().expect("a compile failure carries its diagnostic");
            let source = files
                .iter()
                .find(|(p, _)| p.trim_end_matches(".glyph") == d.module.as_deref().unwrap())
                .map(|(_, t)| *t)
                .unwrap();
            let lines = source.lines().count() as u32;
            match &d.range {
                Some(r) => {
                    assert!(r.end.line <= lines, "line {} of {lines}: {text}", r.end.line);
                    assert!(d.range_absent.is_none());
                    let covered = source[r.start.offset as usize..r.end.offset as usize].to_string();
                    let header = format!("{}:{}:{} ]", d.module.as_deref().unwrap(), r.start.line, r.start.col);
                    assert!(text.contains(&header), "rendered at the range: {header}\n{text}");
                    out.push((d.code.clone(), r.start.line, r.start.col, Some(covered), f.context.clone(), f.entity.clone(), f.nth));
                }
                None => {
                    assert!(d.range_absent.is_some());
                    out.push((d.code.clone(), 0, 0, None, f.context.clone(), f.entity.clone(), f.nth));
                }
            }
        }
        out
    }

    fn site(code: &str, line: u32, col: u32, covered: &str, context: &str, entity: &str, nth: usize) -> Site {
        (code.to_string(), line, col, Some(covered.to_string()), Some(context.to_string()), Some(entity.to_string()), Some(nth))
    }

    /// The stored probe for G808, promoted: an unresolved name in an example
    /// and an un-awaited async call, each at the annotation, with the help
    /// naming the example rather than its wrapper.
    #[test]
    fn an_example_diagnostic_is_reported_at_the_annotation() {
        let files = [(
            "main.glyph",
            "module main\n\n@example nope(2) == 4\npub fn twice(n: int) -> int {\n  return n * 2\n}\n\n\
             @example later(2) == 4\npub async fn later(n: int) -> int {\n  return n * 2\n}\n",
        )];
        let report = gate("probe", &files);
        assert_eq!(
            compile_sites(&report, &files),
            [
                site("E0103", 3, 10, "nope", "example", "main::twice", 1),
                site("E0238", 8, 10, "later(2)", "example", "main::later", 1),
            ]
        );
        let help = report.compile[1].diagnostic.as_ref().unwrap().help.clone().unwrap();
        assert_eq!(
            help,
            "Write `await later(2)` in the example; an example that awaits runs as an async \
             function (D23)."
        );
    }

    /// A continued annotation: the name on its second line is reported there,
    /// and so is one after a note at the end of the first line.
    #[test]
    fn a_continued_example_is_reported_on_the_line_it_continues_to() {
        for first in ["@example twice(2)", "@example twice(2) // the input"] {
            let text = format!(
                "module main\n\n{first}\n  == nope(4)\npub fn twice(n: int) -> int {{\n  return n * 2\n}}\n"
            );
            let files = [("main.glyph", text.as_str())];
            let report = gate("continued", &files);
            assert_eq!(
                compile_sites(&report, &files),
                [site("E0103", 4, 6, "nope", "example", "main::twice", 1)]
            );
        }
    }

    /// A `@doc` fence: the second of two fences fails, on its own line.
    #[test]
    fn a_fence_diagnostic_is_reported_in_the_fence() {
        let text = "module main\n\n@doc \"\"\"\nDoubles.\n\n```glyph @run\nassert(twice(2) == 4)\n```\n\n\
                    ```glyph @run\nlet x = twice(1)\nassert(nope(x) == 2)\n```\n\"\"\"\n\
                    pub fn twice(n: int) -> int {\n  return n * 2\n}\n";
        let files = [("main.glyph", text)];
        let report = gate("fence", &files);
        assert_eq!(
            compile_sites(&report, &files),
            [site("E0103", 12, 8, "nope", "doc_run", "main::twice", 2)]
        );
    }

    /// The probe from record 286: a line-start `[` in a fence is E0269 on the
    /// fence's own line.
    #[test]
    fn a_line_start_bracket_in_a_fence_is_reported_in_the_fence() {
        let text = "module main\n\n@doc \"\"\"\nDoubles.\n\n```glyph @run\nlet xs = [1, 2]\n[0]\n\
                    assert(twice(2) == 4)\n```\n\"\"\"\npub fn twice(n: int) -> int {\n  return n * 2\n}\n";
        let files = [("main.glyph", text)];
        let report = gate("bracket", &files);
        assert_eq!(
            compile_sites(&report, &files),
            [site("E0269", 8, 1, "[0]", "doc_run", "main::twice", 1)]
        );
    }

    /// Nested modules, a CRLF file, an unresolved namespace member, a string
    /// holding `==`, and the second of two examples.
    #[test]
    fn example_diagnostics_land_on_the_text_the_author_wrote() {
        let nested = [
            ("a/b.glyph", "module a/b\n\n@example nope(2) == 4\npub fn twice(n: int) -> int {\n  return n * 2\n}\n"),
            ("main.glyph", "module main\n\nimport a/b\n\npub fn f() -> int {\n  return b.twice(1)\n}\n"),
        ];
        assert_eq!(
            compile_sites(&gate("nested", &nested), &nested),
            [site("E0103", 3, 10, "nope", "example", "a/b::twice", 1)]
        );
        let crlf = [("main.glyph", "module main\r\n\r\n@example nope(2) == 4\r\npub fn twice(n: int) -> int {\r\n  return n * 2\r\n}\r\n")];
        assert_eq!(
            compile_sites(&gate("crlf", &crlf), &crlf),
            [site("E0103", 3, 10, "nope", "example", "main::twice", 1)]
        );
        let member = [("main.glyph", "module main\n\nimport std/array\n\n@example array.nope([1]) == 1\npub fn one() -> int {\n  return 1\n}\n")];
        let sites = compile_sites(&gate("member", &member), &member);
        assert_eq!(sites.len(), 1);
        assert_eq!((sites[0].0.as_str(), sites[0].1, sites[0].2), ("E0105", 5, 10));
        let strings = [("main.glyph", "module main\n\n@example label(\"a == b\") == nope\npub fn label(s: string) -> string {\n  return s\n}\n")];
        assert_eq!(
            compile_sites(&gate("string", &strings), &strings),
            [site("E0103", 3, 29, "nope", "example", "main::label", 1)]
        );
        let two = [("main.glyph", "module main\n\n@example twice(2) == 4\n@example twice(3) == nope\npub fn twice(n: int) -> int {\n  return n * 2\n}\n")];
        assert_eq!(
            compile_sites(&gate("two", &two), &two),
            [site("E0103", 4, 22, "nope", "example", "main::twice", 2)]
        );
    }

    /// A span that starts in one side of an example and ends in the other
    /// covers the scaffolding the gate wrote between them, and is carried back
    /// to the author's text from the first side to the second, `==` included.
    /// A span wholly in the scaffolding goes to the whole annotation.
    #[test]
    fn a_span_across_the_two_sides_is_carried_back_whole() {
        let source = "module main\n\n@example twice(2) == 4\npub fn twice(n: int) -> int {\n  return n * 2\n}\n";
        let fe = file_examples("main", source);
        let case = &fe.cases[0];
        assert_eq!(case.left.text, "twice(2) ");
        assert_eq!(case.right.as_ref().unwrap().text, " 4");
        let base = source.len() as u32;
        let l_at = base + 10;
        let r_at = l_at + case.left.text.len() as u32 + 6;
        let mut pieces = Ok(Vec::new());
        shift_into(&mut pieces, &case.left.pieces, l_at);
        shift_into(&mut pieces, &case.right.as_ref().unwrap().pieces, r_at);
        let end = r_at + 2;
        let t = WrittenTest::new("twice", glyph_db::TestContext::Example, 1, (l_at, end), pieces, (base, end + 5), case.at);
        let (s, e) = t.region.map(l_at, end).expect("both ends are in copied text");
        assert_eq!(&source[s as usize..e as usize], "twice(2) == 4");
        assert_eq!(t.region.map(l_at + 9, r_at - 1), None, "the scaffolding between the sides is not copied text");
        assert_eq!(&source[case.at.0 as usize..case.at.1 as usize], "@example twice(2) == 4");
    }
}
