//! `glyph run <dir>` runs the `@example` gate over the project it then runs.
//!
//! The gate used to place the program in its project from the path as typed,
//! and a directory was placed from its parent. In a scaffold `glyph run` (which
//! is `glyph run .`, and so `npm start`) rooted the gate beside `src/`, built
//! `src/util.glyph` as the module `src/util`, and refused `import util` with
//! E0104. From outside, `glyph run app` rooted it at the caller's directory,
//! where a nested project is skipped, so a failing example did not stop the
//! run. `glyph run src` and `glyph run src/main.glyph` were right, and are rows
//! here so they stay so.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use glyph_cli::test_support::{js_toolchain_available, tool_missing};

const MAIN: &str = "module main\n\nimport std/io\nimport util\n\nfn main(argv: Array<string>) -> number {\n  io.println(\"double ${util.double(4)}\")\n  return 0\n}\n";

/// `<base>/app`, with its sources under `src` (`"src"`, marked as `glyph init`
/// marks it) or beside each other (`""`, no manifest).
fn project(base: &Path, src: &str, example: &str) -> PathBuf {
    let app = base.join("app");
    let _ = std::fs::remove_dir_all(base);
    std::fs::create_dir_all(app.join(src)).expect("create project");
    if !src.is_empty() {
        std::fs::write(
            app.join("package.json"),
            "{\"name\":\"app\",\"private\":true,\"glyph\":{\"src\":\"src\"}}\n",
        )
        .expect("write package.json");
    }
    std::fs::write(app.join(src).join("main.glyph"), MAIN).expect("write main.glyph");
    std::fs::write(
        app.join(src).join("util.glyph"),
        format!("module util\n\n@example {example}\npub fn double(n: number) -> number {{\n  return n * 2\n}}\n"),
    )
    .expect("write util.glyph");
    app
}

fn run(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(cwd)
        .args(["run", "--no-tsc"])
        .args(args)
        .output()
        .expect("run glyph")
}

#[test]
fn every_path_to_a_program_runs_its_own_projects_examples() {
    if !js_toolchain_available() {
        tool_missing("tsx");
        return;
    }
    let base = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("glyph_run_example_root_{}", std::process::id()));

    // (source directory, run from the project rather than beside it, arguments)
    let rows: [(&str, bool, &[&str]); 8] = [
        ("src", true, &[]),
        ("src", true, &["--"]),
        ("src", true, &["."]),
        ("src", true, &["src"]),
        ("src", true, &["src/main.glyph"]),
        ("src", false, &["app"]),
        ("", true, &[]),
        ("", false, &["app"]),
    ];
    for (src, inside, args) in rows {
        for (example, passes) in [("double(2) == 4", true), ("double(2) == 5", false)] {
            let app = project(&base, src, example);
            let out = run(if inside { &app } else { &base }, args);
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let row = format!(
                "src {src:?}, inside {inside}, `glyph run {}`, `@example {example}`: {:?}\n{stdout}\n{stderr}",
                args.join(" "),
                out.status.code()
            );
            assert_eq!(out.status.code(), Some(if passes { 0 } else { 1 }), "{row}");
            assert_eq!(stdout.contains("double 8"), passes, "{row}");
            assert_eq!(stderr.contains("1 example(s) passed"), passes, "{row}");
            assert_eq!(stderr.contains("example failed: util::double"), !passes, "{row}");
        }
    }
    let _ = std::fs::remove_dir_all(&base);
}
