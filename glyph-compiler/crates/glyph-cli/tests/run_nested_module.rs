//! `glyph run` runs a module that sits in a subdirectory of the source root
//! (G800).
//!
//! The generated entrypoint used to import `./{stem}.ts`, while a module at
//! `src/app/probe.glyph` is emitted at `app/probe.ts`. The build succeeded and
//! Node then failed with `Cannot find module './probe.ts'`. The entrypoint now
//! imports the module's emitted path, the one `run_file` already checks
//! against the build report.
//!
//! Rows: module depth {root, 1, 2} x {prints, throws}. The throwing rows check
//! that the frame still maps to the module's own `.glyph` file (G613). The
//! projects live under `CARGO_TARGET_TMPDIR` for the reason given in
//! `run_stack_frames.rs`.

use std::path::{Path, PathBuf};
use std::process::Command;

use glyph_cli::test_support::{js_toolchain_available, tool_missing};

fn fresh_project(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("glyph_run_nested_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("create project");
    std::fs::write(
        dir.join("package.json"),
        "{\"name\":\"nested\",\"private\":true,\"glyph\":{\"src\":\"src\"}}\n",
    )
    .expect("write package.json");
    // A root module the nested ones import, so a nested entry also reaches a
    // sibling at the root.
    std::fs::write(
        dir.join("src/util.glyph"),
        "module util\n\npub fn one() -> number {\n  return 1\n}\n",
    )
    .expect("write util.glyph");
    dir
}

fn write_module(dir: &Path, module: &str, body: &str) -> PathBuf {
    let rel = format!("src/{module}.glyph");
    let path = dir.join(&rel);
    std::fs::create_dir_all(path.parent().unwrap()).expect("create module dir");
    std::fs::write(&path, format!("module {module}\n\n{body}")).expect("write module");
    PathBuf::from(rel)
}

fn run(dir: &Path, rel: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .args(["run", "--no-tsc", "--no-test"])
        .arg(rel)
        .output()
        .expect("run glyph")
}

const PRINTS: &str = "import std/io\nimport util\n\nfn main(argv: Array<string>) -> number {\n  io.println(\"hi ${util.one()}\")\n  return 0\n}\n";

const THROWS: &str = "fn boom(n: number) -> number {\n  return extern_ts(\"(() => { throw new Error('boom') })()\")\n}\n\nfn main(argv: Array<string>) -> number {\n  let x = boom(1)\n  return 0\n}\n";

#[test]
fn a_module_at_any_depth_runs_its_own_main() {
    if !js_toolchain_available() {
        tool_missing("tsx");
        return;
    }
    for (name, module) in [("depth1", "app/probe"), ("depth2", "a/b/probe")] {
        let dir = fresh_project(name);
        let rel = write_module(&dir, module, PRINTS);
        let out = run(&dir, &rel);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && stdout.contains("hi 1"),
            "`glyph run {}` should print `hi 1` and exit 0, got {:?}:\n{stdout}\n{stderr}",
            rel.display(),
            out.status.code()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_root_module_still_runs() {
    if !js_toolchain_available() {
        tool_missing("tsx");
        return;
    }
    let dir = fresh_project("root");
    let rel = write_module(
        &dir,
        "probe",
        "import std/io\n\nfn main(argv: Array<string>) -> number {\n  io.println(\"root\")\n  return 0\n}\n",
    );
    let out = run(&dir, &rel);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("root"),
        "a root module runs:\n{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_nested_module_that_shares_a_root_stem_runs_its_own_main() {
    if !js_toolchain_available() {
        tool_missing("tsx");
        return;
    }
    let dir = fresh_project("collide");
    let root = write_module(
        &dir,
        "probe",
        "import std/io\n\nfn main(argv: Array<string>) -> number {\n  io.println(\"the root probe\")\n  return 0\n}\n",
    );
    let nested = write_module(
        &dir,
        "app/probe",
        "import std/io\n\nfn main(argv: Array<string>) -> number {\n  io.println(\"the nested probe\")\n  return 0\n}\n",
    );
    for (rel, want, not) in [
        (&root, "the root probe", "the nested probe"),
        (&nested, "the nested probe", "the root probe"),
        // Run again: the second run of each comes from the run cache.
        (&nested, "the nested probe", "the root probe"),
        (&root, "the root probe", "the nested probe"),
    ] {
        let out = run(&dir, rel);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains(want) && !stdout.contains(not),
            "`glyph run {}` should print `{want}`:\n{stdout}\n{}",
            rel.display(),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_throw_in_a_module_at_any_depth_maps_to_its_glyph_file() {
    if !js_toolchain_available() {
        tool_missing("tsx");
        return;
    }
    for (name, module) in [("throw0", "probe"), ("throw1", "app/probe"), ("throw2", "a/b/probe")] {
        let dir = fresh_project(name);
        let rel = write_module(&dir, module, THROWS);
        let out = run(&dir, &rel);
        let stderr = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(
            !out.status.success() && stderr.contains("Error: boom"),
            "the program throws:\n{stderr}"
        );
        let want = format!("src/{module}.glyph:");
        let frame = stderr
            .lines()
            .find(|l| l.trim_start().starts_with("at boom ("))
            .unwrap_or_else(|| panic!("no `at boom (...)` frame in:\n{stderr}"));
        assert!(
            frame.contains(&want),
            "the frame should name `{want}`, got `{frame}`:\n{stderr}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
