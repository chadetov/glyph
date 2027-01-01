//! `path.within` and its error types are typed by Glyph's checker (G949,
//! record 436 section 3).
//!
//! `path.PathError` is shaped as `fs.FsError` is, and `path.PathErrorKind` is
//! a stdlib tagged union of its own, so a `match` over it is held to E0200 as
//! one over `fs.ErrorKind` is. It is a new type rather than new variants of
//! `fs.ErrorKind`, which programs match exhaustively.
//!
//! The options the `fs` writes take (G950) are typed here too, since the
//! reference pairs them with `within`.

mod support;

use serde_json::Value;
use std::path::Path;
use std::process::Command;

fn project(src: &str) -> support::Scratch {
    let dir = support::Scratch::new("glyph_path_within");
    std::fs::create_dir_all(dir.join("src")).expect("create temp dir");
    std::fs::write(dir.join("src").join("main.glyph"), src).expect("write module");
    dir
}

/// `check --no-tsc --json` on the project.
fn check(dir: &Path) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .args(["check", "--no-test", "--json", "--no-tsc", "src"])
        .output()
        .expect("run glyph check");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    serde_json::from_str(&text).unwrap_or_else(|e| {
        panic!("check did not print JSON ({e}):\n{text}\n{}", String::from_utf8_lossy(&out.stderr))
    })
}

/// Every diagnostic in `src` under `--no-tsc` other than an unused binding or
/// import,
/// as `(code, severity, message)`.
fn diagnostics(src: &str) -> Vec<(String, String, String)> {
    check(&project(src))["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d["code"] != "E0107" && d["code"] != "E0106")
        .map(|d| {
            (
                d["code"].as_str().unwrap_or("").to_string(),
                d["severity"].as_str().unwrap_or("").to_string(),
                d["message"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

fn program(body: &str) -> String {
    format!(
        "module main\n\
         \n\
         import std/io\n\
         import std/path\n\
         \n\
         fn f(name: string) -> string {{\n\
         {body}\n\
         }}\n\
         \n\
         fn main(argv: Array<string>) -> number {{\n\
         \x20 io.println(f(\"a\"))\n\
         \x20 return 0\n\
         }}\n"
    )
}

const ARMS: &str = "      path.PathErrorKind.Absolute => \"absolute\",\n\
                    \x20     path.PathErrorKind.Escapes => \"escapes\",\n\
                    \x20     path.PathErrorKind.LinkOutside => \"link\",\n\
                    \x20     path.PathErrorKind.Other({ code }) => code,\n";

#[test]
fn a_match_over_every_kind_is_accepted() {
    let body = format!(
        "  return match path.within(\"root\", name) {{\n\
         \x20   Ok(p) => p,\n\
         \x20   Err(e) => match e.kind {{\n{ARMS}    }},\n\
         \x20 }}"
    );
    assert_eq!(diagnostics(&program(&body)), Vec::new());
}

#[test]
fn a_match_missing_a_kind_is_e0200() {
    let arms = ARMS.replace("      path.PathErrorKind.LinkOutside => \"link\",\n", "");
    let body = format!(
        "  return match path.within(\"root\", name) {{\n\
         \x20   Ok(p) => p,\n\
         \x20   Err(e) => match e.kind {{\n{arms}    }},\n\
         \x20 }}"
    );
    let found = diagnostics(&program(&body));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].0, "E0200");
    assert!(found[0].2.contains("LinkOutside"), "{}", found[0].2);
}

#[test]
fn the_result_and_the_error_are_typed() {
    let found = diagnostics(&program("  let n: number = path.within(\"root\", name)\n  return name"));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].0, "E0204");
    let found = diagnostics(&program(
        "  return match path.within(\"root\", name) {\n    Ok(p) => p,\n    Err(e) => e.mesage,\n  }",
    ));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].0, "E0210");
    assert!(found[0].2.contains("path.PathError"), "{}", found[0].2);
}

/// G950: the options a write takes are typed, so a `create` outside its two
/// values is E0211, and the pairing the reference recommends is accepted.
#[test]
fn the_write_options_are_typed() {
    let body = "  return match path.within(\"root\", name) {\n\
                \x20   Ok(p) => match fs.write_text(p, \"x\", { create: \"exclusive\", follow_links: false, }) {\n\
                \x20     Ok(_) => \"saved\",\n\
                \x20     Err(e) => e.message,\n\
                \x20   },\n\
                \x20   Err(e) => e.message,\n\
                \x20 }";
    let src = program(body).replace("import std/path\n", "import std/fs\nimport std/path\n");
    assert_eq!(diagnostics(&src), Vec::new());
    let bad = program("  let r = fs.append_bytes(name, bytes.from_text(\"x\"), { create: \"sometimes\", })\n  return name")
        .replace("import std/path\n", "import std/bytes\nimport std/fs\nimport std/path\n");
    let found = diagnostics(&bad);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].0, "E0211");
    assert!(found[0].2.contains("\"always\" | \"exclusive\""), "{}", found[0].2);
}
