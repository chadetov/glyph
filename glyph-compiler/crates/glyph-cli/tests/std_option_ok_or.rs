//! `option.ok_or(o, err)`, the `Option` to `Result` bridge (G873, part a).
//!
//! The checker types the call `Result<T, E>` from the option and the error,
//! and the runtime answers `Ok(value)` for a `Some` and `Err(err)` for a
//! `None`. Both are run here: the `@example`s execute under `glyph check`, so
//! the runtime is the one that answers them.

mod support;

use glyph_cli::test_support::js_toolchain_available;
use std::path::Path;
use std::process::Command;

fn project(prefix: &str, src: &str) -> support::Scratch {
    let dir = support::Scratch::new(&format!("glyph_std_option_ok_or_{prefix}"));
    std::fs::create_dir_all(dir.join("src")).expect("create temp dir");
    std::fs::write(dir.join("src/main.glyph"), src).expect("write module");
    dir
}

fn glyph(dir: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run glyph");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

const OK_OR: &str = r#"module main

import std/option

type Config = {
  port: Option<int>,
}

@example port({ port: Some(8080), }) == Ok(8080)
@example port({ port: None, }) == Err("port is missing")
@example option.ok_or(Some("a"), 0) == Ok("a")
@example option.ok_or(None, 404) == Err(404)
pub fn port(c: Config) -> Result<int, string> {
  let p = option.ok_or(c.port, "port is missing")?
  return Ok(p)
}
"#;

/// The examples pass, and one written with the wrong answer fails, naming it.
#[test]
fn ok_or_examples_run_and_a_wrong_one_fails() {
    if !js_toolchain_available() {
        eprintln!("skipping option.ok_or examples: node/tsx not available");
        return;
    }
    let dir = project("examples", OK_OR);
    let (code, stdout, stderr) = glyph(&dir, &["check", "src"]);
    assert_eq!(code, Some(0), "the examples should pass:\n{stdout}\n{stderr}");
    assert!(
        format!("{stdout}{stderr}").contains("4 example(s)"),
        "all four examples ran:\n{stdout}\n{stderr}"
    );

    let wrong = OK_OR.replace(
        "@example port({ port: None, }) == Err(\"port is missing\")",
        "@example port({ port: None, }) == Ok(0)",
    );
    assert_ne!(wrong, OK_OR);
    let dir = project("examples_wrong", &wrong);
    let (code, stdout, stderr) = glyph(&dir, &["check", "src"]);
    assert_eq!(code, Some(1), "a wrong example must fail:\n{stdout}\n{stderr}");
    assert!(
        format!("{stdout}{stderr}").contains("example failed: main::port example #2"),
        "the failure is the failing example:\n{stdout}\n{stderr}"
    );
}
