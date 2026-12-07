//! A comparison's result and `!`'s are `bool` (G678, D99).
//!
//! `==`, `!=`, `<`, `>`, `<=` and `>=` give a `bool`, and so does unary `!`,
//! whatever their operands are: JavaScript gives a boolean for each, and
//! `tsc` types each one `boolean`, `any` operands included. `&&` and `||`
//! give one of their operands, so the result is a `bool` only when both
//! operands are. It stays undecided when an operand is undecided (`tsc`
//! types `x && y` with `x: any` as the operand union) and when an operand is
//! refused by E0264, since `requested || 3` is a `number` at run time and a
//! second diagnostic would report the one mistake twice (record 148). `??`
//! is unchanged.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn unique_tmp(prefix: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = format!("glyph_comparison_results_{prefix}_{}_{}", std::process::id(), n);
    let dir = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("create temp dir");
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

/// Every error in `src`, as `(code, message)`, under the full check
/// (`tsc` included) unless `no_tsc`.
fn errors(src: &str, no_tsc: bool) -> Vec<(String, String)> {
    check(&project("r", src), no_tsc)["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d["severity"] == "error")
        .map(|d| {
            (
                d["code"].as_str().unwrap_or("").to_string(),
                d["message"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

/// A module whose `fn work` takes `params` and binds `let r = {value}`,
/// then runs `then`.
fn program(params: &str, value: &str, then: &str) -> String {
    format!(
        "module main\n\
         \n\
         type Flag = bool\n\
         type Loose = extern_ts(\"any\")\n\
         \n\
         pub fn work({params}) -> unknown {{\n\
         \x20 let r = {value}\n\
         \x20 {then}\n\
         }}\n"
    )
}

/// G431's own reproduction: `same` is a `bool`, so its member read is
/// judged against `boolean`'s members, as `tsc` judges it (TS2339).
#[test]
fn a_member_read_off_a_comparison_is_judged() {
    let found = errors(
        "module main\n\
         \n\
         pub fn go() -> string {\n\
         \x20 let same = 1 == 2\n\
         \x20 return same.to_string()\n\
         }\n",
        true,
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "E0210");
    assert!(found[0].1.contains("type `bool` has no field `to_string`"), "{found:?}");
    assert!(found[0].1.contains("did you mean `toString`"), "{found:?}");
}

/// Each comparison and `!` is a `bool` in a `number` slot: E0204, where
/// `tsc` gives TS2322. Undecided operands do not change that.
#[test]
fn every_comparison_and_not_is_a_bool() {
    let cases = [
        ("a: number, b: number", "a == b"),
        ("a: number, b: number", "a != b"),
        ("a: number, b: number", "a < b"),
        ("a: number, b: number", "a > b"),
        ("a: number, b: number", "a <= b"),
        ("a: number, b: number", "a >= b"),
        ("a: string, b: string", "a == b"),
        ("a: bool", "!a"),
        ("x: Loose", "x == 1"),
        ("x: Loose", "x < 1"),
        ("x: unknown", "x != 1"),
    ];
    for (params, value) in cases {
        let src = program(params, value, "let n: number = r\n  return n");
        let found = errors(&src, true);
        assert_eq!(found.len(), 1, "{params} / {value}: {found:?}");
        assert_eq!(found[0].0, "E0204", "{params} / {value}: {found:?}");
        assert!(found[0].1.contains("expected `number`, found `bool`"), "{params} / {value}: {found:?}");
    }
}

/// `let n: number = a == b` is refused by the full check too, by Glyph's
/// checker rather than left to `tsc`.
#[test]
fn a_comparison_in_a_number_slot_is_refused_before_tsc() {
    let found = errors(
        "module main\n\
         \n\
         pub fn f(a: number, b: number) -> number {\n\
         \x20 let n: number = a == b\n\
         \x20 return n\n\
         }\n",
        false,
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "E0204", "{found:?}");
}

/// A lambda whose tail is a comparison returns a `bool`, so it does not fit
/// a slot declaring `fn(number) -> number` (G503; `tsc` gives TS2345).
#[test]
fn a_lambda_returning_a_comparison_is_compared_with_the_slot() {
    let found = errors(
        "module main\n\
         \n\
         fn apply(f: fn(number) -> number) -> number {\n\
         \x20 return f(1)\n\
         }\n\
         \n\
         pub fn g() -> number {\n\
         \x20 return apply(fn(x) { x > 1 })\n\
         }\n",
        true,
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "E0211", "{found:?}");
    assert!(found[0].1.contains("found `fn(number) -> bool`"), "{found:?}");
}

/// A `match` on a comparison covers `true` and `false`, and with `false`
/// missing it is the `bool` exhaustiveness rule.
#[test]
fn a_match_on_a_comparison_is_a_match_on_a_bool() {
    let both = "module main\n\
                \n\
                pub fn f(a: number, b: number) -> string {\n\
                \x20 return match a > b {\n\
                \x20   true => \"more\",\n\
                \x20   false => \"not more\",\n\
                \x20 }\n\
                }\n";
    let found = errors(both, false);
    assert!(found.is_empty(), "{found:?}");
    let missing = both.replace("    false => \"not more\",\n", "");
    let found = errors(&missing, true);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "E0209", "{found:?}");
    assert!(found[0].1.contains("`false` not covered"), "{found:?}");
}

/// `&&` and `||` over two `bool`s are a `bool`, a second name for `bool`
/// included.
#[test]
fn a_logical_operator_over_bools_is_a_bool() {
    for (params, value) in [("a: bool, b: bool", "a && b"), ("a: Flag, b: bool", "a || b")] {
        let src = program(params, value, "let n: number = r\n  return n");
        let found = errors(&src, true);
        assert_eq!(found.len(), 1, "{params} / {value}: {found:?}");
        assert_eq!(found[0].0, "E0204", "{params} / {value}: {found:?}");
        assert!(found[0].1.contains("found `bool`"), "{params} / {value}: {found:?}");
    }
}

/// An operand refused by E0264 leaves the result undecided, so the one
/// mistake is reported once: no E0204 beside the E0264s.
#[test]
fn a_refused_operand_leaves_the_result_undecided() {
    let found = errors(
        "module main\n\
         \n\
         pub fn retries(requested: number) -> number {\n\
         \x20 return requested || 3\n\
         }\n",
        true,
    );
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found.iter().all(|f| f.0 == "E0264"), "{found:?}");
    for (params, value) in [("a: bool, n: number", "a && n"), ("a: bool, s: string", "s || a")] {
        let src = program(params, value, "let k: number = r\n  return k");
        let found = errors(&src, true);
        assert_eq!(found.len(), 1, "{params} / {value}: {found:?}");
        assert_eq!(found[0].0, "E0264", "{params} / {value}: {found:?}");
    }
}

/// An undecided operand leaves `&&` and `||` undecided, as `tsc` types
/// them by their operands, not as `boolean`.
#[test]
fn an_undecided_operand_leaves_the_result_undecided() {
    for value in ["x && flag", "flag || x"] {
        let src = program("x: Loose, flag: bool", value, "let n: number = r\n  return r.to_string()");
        let found = errors(&src, true);
        assert!(found.is_empty(), "{value}: {found:?}");
    }
}

/// Hover shows the comparison's type on the binding.
#[test]
fn hover_on_a_comparison_binding_shows_bool() {
    let dir = project(
        "hover",
        "module main\n\
         \n\
         pub fn f() -> bool {\n\
         \x20 let same = 1 == 2\n\
         \x20 return same\n\
         }\n",
    );
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(&dir)
        .args(["query", "hover", "--path", "src/main.glyph", "--line", "3", "--character", "6"])
        .output()
        .expect("run glyph query hover");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(text.trim(), "\"bool\"", "{text}");
}
