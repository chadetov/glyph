//! A bare `glyph run` runs a scaffolded project's `@example` gate from the
//! project's own source root (G884).
//!
//! The gate took its root from the path `glyph run` was given. A bare
//! `glyph run`, and `glyph run --` under `npm start`, pass `.`, which is the
//! project folder and not a file under its `src`. The gate then copied the
//! whole folder into its temporary `src`, every module sat one folder too deep,
//! and `import a` was E0104 while `glyph run src` passed. The gate now builds
//! from the root the program is compiled from.
//!
//! Rows: the example in the imported module, and the example in `main`, each
//! run as `glyph run`, `glyph run --`, `glyph run src` and `npm start`.

mod support;

use std::path::Path;
use std::process::{Command, Output};

use glyph_cli::test_support::{js_toolchain_available, runs, tool_missing, tsc_available};

const MODULE_A: &str = "module a\n\n@example one() == 1\npub fn one() -> number {\n  return 1\n}\n";

const MAIN_PLAIN: &str = "module main\n\nimport std/io\nimport a\n\nfn main(argv: Array<string>) -> number {\n  io.println(\"one is ${a.one()}\")\n  return 0\n}\n";

const MODULE_A_PLAIN: &str = "module a\n\npub fn one() -> number {\n  return 1\n}\n";

const MAIN_WITH_EXAMPLE: &str = "module main\n\nimport std/io\nimport a\n\n@example two() == 2\npub fn two() -> number {\n  return a.one() + 1\n}\n\nfn main(argv: Array<string>) -> number {\n  io.println(\"one is ${a.one()}\")\n  return 0\n}\n";

/// A project made by `glyph init`, with `src/a.glyph` beside the entry.
fn scaffolded(name: &str, main: &str, module_a: &str) -> support::Scratch {
    let dir = support::Scratch::new(name);
    glyph_cli::init::scaffold(&dir).expect("scaffold");
    std::fs::write(dir.join("src/main.glyph"), main).expect("write main.glyph");
    std::fs::write(dir.join("src/a.glyph"), module_a).expect("write a.glyph");
    dir
}

fn glyph(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run glyph")
}

/// `npm start`, with the binary under test first on `PATH`. The scaffold's
/// start script is `glyph run --`, and no `npm install` has run, so `npm`
/// finds `glyph` on `PATH`.
fn npm_start(dir: &Path) -> Output {
    let bin = Path::new(env!("CARGO_BIN_EXE_glyph"))
        .parent()
        .expect("binary dir")
        .to_path_buf();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut paths = vec![bin];
    paths.extend(std::env::split_paths(&path));
    Command::new("npm")
        .current_dir(dir)
        .args(["start", "--silent"])
        .env("PATH", std::env::join_paths(paths).expect("join PATH"))
        .output()
        .expect("run npm start")
}

fn assert_runs(label: &str, out: &Output, examples: usize) {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success()
            && stdout.contains("one is 1")
            && stderr.contains(&format!("glyph run: {examples} example(s) passed.")),
        "{label} should pass {examples} example(s) and print `one is 1`, got {:?}:\n{stdout}\n{stderr}",
        out.status.code()
    );
    assert!(!stderr.contains("E0104"), "{label} reported E0104:\n{stderr}");
}

fn every_spelling_runs(dir: &Path, examples: usize) {
    assert_runs("bare `glyph run`", &glyph(dir, &["run"]), examples);
    assert_runs("`glyph run --`", &glyph(dir, &["run", "--"]), examples);
    assert_runs("`glyph run src`", &glyph(dir, &["run", "src"]), examples);
    if runs("npm") {
        assert_runs("`npm start`", &npm_start(dir), examples);
    } else {
        tool_missing("npm");
    }
}

#[test]
fn an_example_in_an_imported_module_runs_under_a_bare_glyph_run() {
    if !js_toolchain_available() || !tsc_available() {
        return;
    }
    let dir = scaffolded("glyph_run_examples_imported", MAIN_PLAIN, MODULE_A);
    every_spelling_runs(&dir, 1);
}

#[test]
fn an_example_in_main_that_reaches_a_sibling_runs_under_a_bare_glyph_run() {
    if !js_toolchain_available() || !tsc_available() {
        return;
    }
    let dir = scaffolded("glyph_run_examples_main", MAIN_WITH_EXAMPLE, MODULE_A_PLAIN);
    every_spelling_runs(&dir, 1);
}

/// A failing example still stops a bare `glyph run`: the gate runs, from the
/// right root, and it is not skipped to make the command pass.
#[test]
fn a_failing_example_still_stops_a_bare_glyph_run() {
    if !js_toolchain_available() || !tsc_available() {
        return;
    }
    let failing = MODULE_A.replace("one() == 1", "one() == 2");
    let dir = scaffolded("glyph_run_examples_failing", MAIN_PLAIN, &failing);
    let out = glyph(&dir, &["run"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.code() == Some(1)
            && stderr.contains("glyph run: example failed: a::one example #1")
            && !stdout.contains("one is 1")
            && !stderr.contains("E0104"),
        "a failing example should stop the run with its own message, got {:?}:\n{stdout}\n{stderr}",
        out.status.code()
    );
}
