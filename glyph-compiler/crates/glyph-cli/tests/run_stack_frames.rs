//! `glyph run` prints a thrown error's frames at their `.glyph` positions
//! (G613).
//!
//! The run cache holds the emitted `.ts`, and Node used to print every frame
//! there: `at boom (/var/folders/.../glyph-run-cache/<hash>/main.ts:6:44)`.
//! Nothing in that line points at the file a user edits. The cache's maps are
//! now inlined so `tsx` chains them, and Node runs with
//! `--enable-source-maps`, so a frame from the program names `src/main.glyph`
//! at the line the call is written on.
//!
//! The projects live under `CARGO_TARGET_TMPDIR`, not `temp_dir()`. The run
//! cache is under `temp_dir()`, which on a Mac is `/var/folders/...`, a
//! symlink into `/private`. A project under the same prefix shares that
//! symlink with the cache and hid a `sources` path counted from the
//! unresolved spelling; Node resolves from the real directory and printed
//! `/private/private/...`, a file that does not exist.

use std::path::{Path, PathBuf};
use std::process::Command;

use glyph_cli::test_support::{js_toolchain_available, tool_missing};

const BOOM: &str = "module main

import std/io

fn boom(n: number) -> number {
  return extern_ts(\"(() => { throw new Error('boom') })()\")
}

fn main(argv: Array<string>) -> number {
  io.println(\"start\")
  let x = boom(1)
  return 0
}
";

fn fresh_project(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("glyph_run_frames_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("create project");
    std::fs::write(
        dir.join("package.json"),
        "{\"name\":\"boom\",\"private\":true,\"glyph\":{\"src\":\"src\"}}\n",
    )
    .expect("write package.json");
    std::fs::write(dir.join("src/main.glyph"), BOOM).expect("write main.glyph");
    dir
}

/// The path and line of the first frame printed for `func`.
fn frame<'a>(stderr: &'a str, func: &str) -> Option<(&'a str, u32)> {
    let line = stderr
        .lines()
        .find(|l| l.trim_start().starts_with(&format!("at {func} (")))?;
    let inner = line.split_once('(')?.1.strip_suffix(')')?;
    // `<path>:<line>:<col>`
    let mut parts = inner.rsplitn(3, ':');
    let _col = parts.next()?;
    let line_no = parts.next()?.parse().ok()?;
    Some((parts.next()?, line_no))
}

/// Every user frame (`at f (<path>:<line>:<col>)`) whose path is not the
/// entrypoint shim, the runtime under `node:`, or the `tsx` loader names a
/// file that exists. A phantom path is the failure this guards.
fn assert_user_frames_exist(stderr: &str) {
    for line in stderr.lines().map(str::trim_start).filter(|l| l.starts_with("at ")) {
        let Some(inner) = line.split_once('(').and_then(|(_, r)| r.strip_suffix(')')) else {
            continue;
        };
        let mut parts = inner.rsplitn(3, ':');
        let (Some(_), Some(_), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let path = path.strip_prefix("file://").unwrap_or(path);
        if path.starts_with("node:") || path.contains("__glyph_run.ts") || path.contains("/tsx/") {
            continue;
        }
        assert!(
            Path::new(path).exists(),
            "a frame names a path that does not exist: `{line}`\n{stderr}"
        );
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

#[test]
fn a_thrown_error_prints_its_frames_at_the_glyph_source() {
    if !js_toolchain_available() {
        tool_missing("tsx");
        return;
    }
    let dir = fresh_project("boom");
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(&dir)
        .args(["run", "--no-tsc", "--no-test", "src/main.glyph"])
        .output()
        .expect("run glyph");
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(!out.status.success(), "the program throws:\n{stderr}");
    assert!(
        stderr.contains("Error: boom"),
        "the error is printed:\n{stderr}"
    );

    let main_glyph = dir.join("src/main.glyph");
    for (func, want_line) in [("boom", 6), ("main", 11)] {
        let (path, line) = frame(&stderr, func)
            .unwrap_or_else(|| panic!("no `at {func} (...)` frame in:\n{stderr}"));
        assert!(
            path.ends_with("src/main.glyph"),
            "`{func}` should print at src/main.glyph, got `{path}`:\n{stderr}"
        );
        assert!(
            same_file(Path::new(path), &main_glyph),
            "`{func}`'s frame should name the project's own file, got `{path}`:\n{stderr}"
        );
        assert!(
            Path::new(path).is_absolute() && Path::new(path).exists(),
            "`{func}`'s frame should be the absolute path of an existing file, got `{path}`:\n{stderr}"
        );
        assert_eq!(line, want_line, "`{func}` frame line:\n{stderr}");
    }
    assert_user_frames_exist(&stderr);
    // Only the entrypoint shim, which has no `.glyph` behind it, may still
    // print at the run cache; no frame names an emitted module's `.ts`.
    for line in stderr.lines().filter(|l| l.contains("glyph-run-cache")) {
        assert!(
            line.contains("__glyph_run.ts"),
            "a frame other than the entrypoint shim names the run cache: `{line}`\n{stderr}"
        );
    }
    assert!(
        !stderr.contains("main.ts:"),
        "a frame names the emitted `.ts`:\n{stderr}"
    );

    // A second run is a cache hit and must print the same frames.
    let again = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(&dir)
        .args(["run", "--no-tsc", "--no-test", "src/main.glyph"])
        .output()
        .expect("run glyph again");
    let stderr2 = String::from_utf8_lossy(&again.stderr).to_string();
    assert_user_frames_exist(&stderr2);
    assert_eq!(
        frame(&stderr2, "boom"),
        frame(&stderr, "boom"),
        "cached run:\n{stderr2}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two copies of one program in different directories each print their own
/// path. The cached maps name the `.glyph` file by path, so a cache shared by
/// content alone would send the second copy's frames to the first.
#[test]
fn two_copies_of_one_program_print_their_own_paths() {
    if !js_toolchain_available() {
        tool_missing("tsx");
        return;
    }
    let a = fresh_project("copy_a");
    let b = fresh_project("copy_b");
    for dir in [&a, &b] {
        let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
            .current_dir(dir)
            .args(["run", "--no-tsc", "--no-test", "src/main.glyph"])
            .output()
            .expect("run glyph");
        let stderr = String::from_utf8_lossy(&out.stderr).to_string();
        let (path, _) = frame(&stderr, "boom").unwrap_or_else(|| panic!("no frame:\n{stderr}"));
        assert!(
            same_file(Path::new(path), &dir.join("src/main.glyph")),
            "frame names `{path}`, not this copy's file:\n{stderr}"
        );
        assert_user_frames_exist(&stderr);
    }
    let _ = std::fs::remove_dir_all(&a);
    let _ = std::fs::remove_dir_all(&b);
}
