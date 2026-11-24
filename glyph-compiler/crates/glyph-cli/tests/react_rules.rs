//! Rules React holds a component to that its types alone do not state.
//!
//! E0261 (G594, D83): an effect returns nothing or a cleanup `fn() -> void`,
//! since React calls what an effect returns as its cleanup. `tsc` refuses the
//! other returns too (TS2345 against `EffectCallback`), but only Glyph sees
//! the value an unannotated lambda returns, because its signature lowers that
//! return to `void` (G406).
//!
//! Each test writes a project with a `node_modules/@types/react/package.json`
//! naming a version, and runs `check --no-tsc` through the binary.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn project(prefix: &str, react_types: Option<&str>, src: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("glyph_react_rules_{prefix}_{}_{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("create temp dir");
    if let Some(version) = react_types {
        let types = dir.join("node_modules/@types/react");
        std::fs::create_dir_all(&types).expect("create types dir");
        std::fs::write(
            types.join("package.json"),
            format!("{{\n  \"name\": \"@types/react\",\n  \"version\": \"{version}\"\n}}\n"),
        )
        .expect("write manifest");
    }
    std::fs::write(dir.join("src/main.glyph"), src).expect("write module");
    dir
}

/// One error: `(code, line, message, help)`.
type Diag = (String, u64, String, String);

/// `check --no-tsc --json` over `src`: the exit code and every error, as
/// `(code, line, message, help)`; the JSON's line is 1-based.
fn check(dir: &Path) -> (Option<i32>, Vec<Diag>) {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .args(["check", "--no-test", "--no-tsc", "--json", "src"])
        .output()
        .expect("run glyph");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let v: Value = serde_json::from_str(&text).unwrap_or_else(|e| {
        panic!("check did not print JSON ({e}):\n{text}\n{}", String::from_utf8_lossy(&out.stderr))
    });
    let diags = v["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d["severity"] == "error")
        .map(|d| {
            (
                d["code"].as_str().unwrap_or("").to_string(),
                d["range"]["start"]["line"].as_u64().unwrap_or(0),
                d["message"].as_str().unwrap_or("").to_string(),
                d["help"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    (out.status.code(), diags)
}

/// One component around `body`, with every import the probes use.
fn component(body: &str) -> String {
    format!(
        "module main\n\nimport react {{ useEffect, useLayoutEffect, useInsertionEffect }}\nimport std/storage\nimport std/io\n\n\
         pub component Page() {{\n{body}\n  return <div>hi</div>\n}}\n"
    )
}

fn codes_at(src: &str) -> Vec<(String, u64)> {
    let dir = project("effect", Some("18.3.31"), src);
    check(&dir).1.into_iter().map(|(c, l, _, _)| (c, l)).collect()
}

/// The record's probe table (record 208, R2), one effect per line: the
/// value an unannotated effect's tail returns is judged, and `-> void`, a
/// `void` tail and a cleanup pass.
#[test]
fn the_probe_table() {
    let probes: &[(&str, bool)] = &[
        ("  useEffect(fn() { storage.set(\"k\", \"v\") }, [])", true),
        ("  useEffect(fn() -> void { storage.set(\"k\", \"v\") }, [])", false),
        ("  useEffect(fn() { io.println(\"x\") }, [])", false),
        ("  useEffect(fn() { return fn() -> void { storage.remove(\"k\") } }, [])", false),
        ("  useEffect(fn() { 5 }, [])", true),
    ];
    for (line, refused) in probes {
        let found = codes_at(&component(line));
        let want: Vec<(String, u64)> = match refused {
            true => vec![("E0261".to_string(), 8)],
            false => Vec::new(),
        };
        assert_eq!(found, want, "{line}");
    }
}

/// The message names the tail and why it matters, and the help names both
/// repairs.
#[test]
fn the_message_names_the_returned_tail() {
    let dir = project("msg", Some("18.3.31"), &component("  useEffect(fn() { storage.set(\"k\", \"v\") }, [])"));
    let (code, diags) = check(&dir);
    assert_eq!(code, Some(1));
    let (c, _, message, help) = &diags[0];
    assert_eq!(c, "E0261");
    assert_eq!(
        message,
        "`storage.set(\"k\", \"v\")` is the effect's last expression, so the lambda returns it, and React calls what an effect returns as its cleanup"
    );
    assert_eq!(help, "annotate the lambda `-> void`, or return a cleanup `fn() -> void { … }`");
}

/// Every refusal here is one `tsc` makes against `EffectCallback` (checked
/// with TypeScript 5.6 on `@types/react` 18.3): a `return`ed value, an arm
/// of a returned `match`, a cleanup that returns a value, a cleanup that
/// takes a parameter, an effect passed by name that returns a value, and the
/// other two effect hooks under both import spellings.
#[test]
fn every_form_of_a_returned_value_is_judged() {
    let src = "module main\n\nimport react { useEffect, useLayoutEffect, useInsertionEffect }\nimport react\nimport std/storage\nimport std/io\n\n\
fn named_five() -> number {\n  return 5\n}\n\n\
pub component Page(props: { on: bool, }) {\n\
  useEffect(fn() { return 5 }, [])\n\
  useEffect(fn() { match props.on { true => 1, false => 2, } }, [])\n\
  useLayoutEffect(fn() { return fn() { storage.set(\"k\", \"v\") } }, [])\n\
  useEffect(fn() { return fn(x: number) -> void { io.println(\"x\") } }, [])\n\
  useEffect(named_five, [])\n\
  useInsertionEffect(fn() { storage.set(\"k\", \"v\") }, [])\n\
  react.useEffect(fn() { storage.set(\"k\", \"v\") }, [])\n\
  return <div>hi</div>\n}\n";
    let found = codes_at(src);
    let lines: Vec<u64> = found.iter().map(|(_, l)| *l).collect();
    assert!(found.iter().all(|(c, _)| c == "E0261"), "{found:?}");
    assert_eq!(lines, vec![13, 14, 14, 15, 16, 17, 18, 19], "{found:?}");
}

/// What `tsc` accepts passes: a cleanup that returns nothing, a `match`
/// whose arms produce nothing, a cleanup through a declared function type,
/// a named effect returning `void`, and an `async` effect, which D40 refuses
/// on its own (one mistake, one diagnostic).
#[test]
fn nothing_and_cleanups_pass() {
    let src = "module main\n\nimport react { useEffect }\nimport std/io\n\n\
type Cleanup = fn() -> void\n\n\
fn make_cleanup() -> Cleanup {\n  return fn() -> void { io.println(\"bye\") }\n}\n\n\
fn named_void() {\n  io.println(\"x\")\n}\n\n\
pub component Page(props: { on: bool, }) {\n\
  useEffect(fn() { return fn() { io.println(\"bye\") } }, [])\n\
  useEffect(fn() { match props.on { true => { io.println(\"a\") }, false => { io.println(\"b\") }, } }, [])\n\
  useEffect(fn() { make_cleanup() }, [])\n\
  useEffect(named_void, [])\n\
  useEffect(fn() { let x = 1 }, [])\n\
  return <div>hi</div>\n}\n";
    let found: Vec<(String, u64)> = codes_at(src);
    assert!(found.is_empty(), "{found:?}");
}

/// The rule reads React's own declarations, so under any other
/// `@types/react` major, or none, nothing is judged and `tsc` keeps it.
#[test]
fn another_react_version_or_none_is_not_judged() {
    for version in [Some("19.0.1"), None] {
        let dir = project("other", version, &component("  useEffect(fn() { storage.set(\"k\", \"v\") }, [])"));
        let (code, diags) = check(&dir);
        assert_eq!((code, diags.len()), (Some(0), 0), "{version:?}: {diags:?}");
    }
}
