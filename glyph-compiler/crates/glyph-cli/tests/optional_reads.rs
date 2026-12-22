//! A read that may be absent (G393, D45, D102).
//!
//! A field declared `f?:` read with a plain dot, and every `?.` chain, holds
//! a value or JavaScript's `undefined`, and Glyph has no type for
//! `undefined`. Such a value stands only where its absence is handled on the
//! spot. `option.from_optional` is the one call that turns it into an
//! `Option`, and it takes nothing else (E0267).

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn unique_tmp(prefix: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = format!("glyph_optional_reads_{prefix}_{}_{}", std::process::id(), n);
    let dir = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("create temp dir");
    std::fs::write(dir.join("package.json"), r#"{ "name": "p", "private": true, "type": "module", "glyph": {} }"#)
        .expect("write manifest");
    dir
}

fn project(prefix: &str, src: &str) -> PathBuf {
    let dir = unique_tmp(prefix);
    std::fs::write(dir.join("src").join("main.glyph"), src).expect("write module");
    dir
}

/// `check --json` on the project, `tsc` included unless `no_tsc`.
fn check(dir: &Path, no_tsc: bool) -> Value {
    let mut args = vec!["check", "--no-test", "--json"];
    if no_tsc {
        args.push("--no-tsc");
    }
    args.push("src");
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .args(&args)
        .output()
        .expect("run glyph check");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    serde_json::from_str(&text).unwrap_or_else(|e| {
        panic!("check did not print JSON ({e}):\n{text}\n{}", String::from_utf8_lossy(&out.stderr))
    })
}

/// Every error in `src` without `tsc`, as `(code, line, col, message, help)`.
fn errors(src: &str) -> Vec<(String, u64, u64, String, String)> {
    check(&project("e", src), true)["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d["severity"] == "error")
        .map(|d| {
            (
                d["code"].as_str().unwrap_or("").to_string(),
                d["range"]["line"].as_u64().unwrap_or(0),
                d["range"]["col"].as_u64().unwrap_or(0),
                d["message"].as_str().unwrap_or("").to_string(),
                d["help"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

fn codes(src: &str) -> Vec<String> {
    errors(src).into_iter().map(|e| e.0).collect()
}

/// `glyph run` on the project's `main`, as its stdout lines.
fn run_lines(src: &str) -> Vec<String> {
    let dir = project("run", src);
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(&dir)
        .args(["run", "src/main.glyph"])
        .output()
        .expect("run glyph run");
    assert!(
        out.status.success(),
        "the program should run:\n{src}\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).lines().map(str::to_string).collect()
}

const SHOW: &str = "fn show(o: Option<string>) -> string {\n  return match o {\n    Some(v) => \"Some(${v})\",\n    None => \"None\",\n  }\n}\n";

/// G393a. `option.from_optional` turns `undefined` into `None` and every
/// other value into `Some`, tested with `=== undefined`, so `0`, `""` and
/// `false` are present. The argument here is a `?.` chain over a `Nullable`.
#[test]
fn from_optional_tests_undefined_and_nothing_else() {
    let src = format!(
        "module main\n\nimport std/nullable\nimport std/option\nimport std/string\n\n\
         type R = {{ n: number, s: string, b: bool, }}\n\n{SHOW}\n\
         fn num(o: Option<number>) -> string {{\n  return match o {{\n    Some(v) => \"Some(${{v}})\",\n    None => \"None\",\n  }}\n}}\n\n\
         fn flag(o: Option<bool>) -> string {{\n  return match o {{\n    Some(v) => \"Some(${{v}})\",\n    None => \"None\",\n  }}\n}}\n\n\
         fn row(r: Nullable<R>) -> string {{\n\
         \x20 let n = num(option.from_optional(r?.n))\n\
         \x20 let s = show(option.from_optional(r?.s))\n\
         \x20 let b = flag(option.from_optional(r?.b))\n\
         \x20 return \"${{n}} ${{s}} ${{b}}\"\n\
         }}\n\n\
         pub fn main() -> void {{\n\
         \x20 print(row(nullable.none()))\n\
         \x20 print(row(nullable.of({{ n: 0, s: \"\", b: false, }})))\n\
         }}\n"
    );
    assert_eq!(run_lines(&src), vec!["None None None", "Some(0) Some() Some(false)"]);
}

/// G393a. A value that is always present is E0267 with the help `Some(x)`,
/// and the call is typed as the help would type it, so nothing else is
/// reported.
#[test]
fn from_optional_refuses_a_value_that_is_always_present() {
    let src = "module main\n\nimport std/option\n\npub fn f() -> Option<string> {\n  return option.from_optional(\"x\")\n}\n";
    let errs = errors(src);
    assert_eq!(errs.len(), 1, "{errs:?}");
    assert_eq!(errs[0].0, "E0267", "{errs:?}");
    assert!(errs[0].4.contains("Some(\"x\")"), "{errs:?}");
}

/// G393a. `option.from_optional` accepts a `?.` chain over a `Nullable`,
/// which was E0235 everywhere but `??` and `==`, and types it `Option<T>`.
#[test]
fn from_optional_takes_a_nullable_chain() {
    let src = "module main\n\nimport std/option\n\ntype R = { name: string, }\n\n\
               pub fn f(n: Nullable<R>) -> Option<string> {\n  return option.from_optional(n?.name)\n}\n";
    assert!(codes(src).is_empty(), "{:?}", errors(src));
    let full = check(&project("full", src), false);
    let errs: Vec<&Value> = full["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["severity"] == "error")
        .collect();
    assert!(errs.is_empty(), "{full:#}");
}

/// Record 274a. The whole call of a `mut` statement discards its value, so a
/// `?.` chain there leaves nothing holding the absent case, whatever opened
/// it: over a `Nullable` (E0235 through 0.1.235) and over an optional field
/// (accepted already, D5). The same chain bound with `let` stays E0235.
#[test]
fn a_mut_statement_chain_is_a_place_and_a_let_of_it_is_not() {
    let nullable = "module main\n\ntype S = { opt: Nullable<Array<int>>, }\n\npub fn d(s: S) -> void {\n  mut s.opt?.push(1)\n}\n";
    assert!(codes(nullable).is_empty(), "{:?}", errors(nullable));
    let optional = "module main\n\ntype S = { opt?: Array<int>, }\n\npub fn d(s: S) -> void {\n  mut s.opt?.push(1)\n}\n";
    assert!(codes(optional).is_empty(), "{:?}", errors(optional));
    let bound = "module main\n\ntype S = { opt: Nullable<Array<int>>, }\n\npub fn d(s: S) -> number {\n  let n = s.opt?.push(1)\n  return 0\n}\n";
    assert_eq!(codes(bound), vec!["E0235"], "{:?}", errors(bound));
}
