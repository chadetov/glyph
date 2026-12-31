//! `regex.escape`, `regex.replace_all` and `html.escape`: the helpers for
//! text a program did not write itself.
//!
//! The checker types each one from its row, and the runtime answers the
//! `@example`s, which run under `glyph check`. A pattern built with
//! `regex.escape` matches its text exactly, a replacement given to
//! `replace_all` is inserted as written where `replace_all_template` expands
//! `$&`, and `html.escape` writes the five characters HTML reads as markup as
//! entities. `replace_all_literal`, which 0.1.296 added and 0.1.300 made the
//! same as `replace_all`, is removed, and a call names `replace_all`.

mod support;

use glyph_cli::test_support::js_toolchain_available;
use std::path::Path;
use std::process::Command;

fn project(prefix: &str, src: &str) -> support::Scratch {
    let dir = support::Scratch::new(&format!("glyph_std_untrusted_text_{prefix}"));
    std::fs::create_dir_all(dir.join("src")).expect("create temp dir");
    std::fs::write(dir.join("src/main.glyph"), src).expect("write module");
    dir
}

fn glyph(dir: &Path, args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run glyph");
    (
        out.status.code(),
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
    )
}

const HELPERS: &str = r#"module main

import std/html
import std/regex

@example contains("1+1=2", "1+1") == true
@example contains("12", "1+1") == false
@example regex.escape("a.b*c") == "a\\.b\\*c"
@example regex.escape("(x)[y]{z}") == "\\(x\\)\\[y\\]\\{z\\}"
@example regex.escape("plain") == "plain"
pub fn contains(text: string, needle: string) -> bool {
  return regex.matches(regex.escape(needle), text)
}

@example regex.replace_all("o", "foo", "$&$&") == "f$&$&$&$&"
@example regex.replace_all_template("o", "foo", "[$&]") == "f[o][o]"
@example regex.replace_all("o", "foo", "$1") == "f$1$1"
pub fn price(text: string, amount: string) -> string {
  return regex.replace_all("PRICE", text, amount)
}

@example html.escape("<b>Tom & \"Jerry\"</b>") == "&lt;b&gt;Tom &amp; &quot;Jerry&quot;&lt;/b&gt;"
@example html.escape("it's") == "it&#39;s"
@example html.escape("plain") == "plain"
@example greeting("<script>") == "<p>Hello, &lt;script&gt;</p>"
pub fn greeting(name: string) -> string {
  return "<p>Hello, ${html.escape(name)}</p>"
}
"#;

/// Every example passes, and one written with the wrong answer fails,
/// naming it.
#[test]
fn the_helpers_examples_run_and_a_wrong_one_fails() {
    if !js_toolchain_available() {
        eprintln!("skipping the untrusted-text examples: node/tsx not available");
        return;
    }
    let dir = project("examples", HELPERS);
    let (code, out) = glyph(&dir, &["check", "src"]);
    assert_eq!(code, Some(0), "the examples should pass:\n{out}");
    assert!(out.contains("12 example(s)"), "all twelve examples ran:\n{out}");

    let wrong = HELPERS.replace(
        "@example greeting(\"<script>\") == \"<p>Hello, &lt;script&gt;</p>\"",
        "@example greeting(\"<script>\") == \"<p>Hello, <script></p>\"",
    );
    assert_ne!(wrong, HELPERS);
    let dir = project("examples_wrong", &wrong);
    let (code, out) = glyph(&dir, &["check", "src"]);
    assert_eq!(code, Some(1), "a wrong example must fail:\n{out}");
    assert!(out.contains("example failed: main::greeting example #4"), "the failure names it:\n{out}");
}

/// The rows are typed: each helper takes text, so a number is refused at
/// the argument; `html.escape` returns a `string` and `regex.escape` a
/// `regex.Pattern` (G409).
#[test]
fn the_helpers_are_typed() {
    let src = r#"module main

import std/html
import std/regex

pub fn f(n: number) -> number {
  let a: number = regex.escape("x")
  let b = html.escape(n)
  let c = regex.replace_all("x", "y", n)
  return a
}
"#;
    let dir = project("typed", src);
    let (code, out) = glyph(&dir, &["check", "--no-tsc", "--no-test", "src"]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("[E0204]") && out.contains("expected `number`, found `regex.Pattern`"), "{out}");
    assert_eq!(out.matches("[E0211]").count(), 2, "{out}");
}

/// `regex.replace_all_literal` and its `_with` twin are removed: since
/// 0.1.300 `replace_all` inserts its replacement as written, so the two were
/// one function under two names. A call through the namespace or a named
/// import is E0105, and the message names `regex.replace_all`.
#[test]
fn replace_all_literal_is_removed_and_names_replace_all() {
    let src = r#"module main

import std/regex

pub fn f(r: regex.Regex) -> string {
  let a = regex.replace_all_literal("o", "foo", "x")
  let b = regex.replace_all_literal_with(r, "foo", "x")
  return a + b
}
"#;
    let dir = project("removed", src);
    let (code, out) = glyph(&dir, &["check", "--no-tsc", "--no-test", "src"]);
    assert_eq!(code, Some(1), "{out}");
    assert!(
        out.contains(
            "[E0105] Error: import: `replace_all_literal` is not exported by `std/regex` (removed in 0.1.301: \
             `replace_all` now inserts the replacement as written, so write `regex.replace_all`)"
        ),
        "{out}"
    );
    assert!(out.contains("so write `regex.replace_all_with`)"), "{out}");
    let named = "module main\n\nimport std/regex { replace_all_literal }\n\npub fn f() -> string {\n  return replace_all_literal(\"o\", \"foo\", \"x\")\n}\n";
    let dir = project("removed_named", named);
    let (code, out) = glyph(&dir, &["check", "--no-tsc", "--no-test", "src"]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("so write `regex.replace_all`)"), "{out}");
}
