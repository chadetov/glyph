//! Patterns and pages that are safe by default (G409, G410).
//!
//! A `std/regex` pattern is constant: a run-time one is E0239 and a constant
//! one that does not compile is E0276. A pattern decided at run time goes
//! through `regex.from_trusted`, which answers `Err` for one that does not
//! compile, and its `Regex` through the `*_with` functions. A replacement
//! built at run time is inserted as written. `http.html` serves an
//! `html.Html`, which `html.text` escapes, `html.raw` takes only by a trust,
//! and `html.join` concatenates; a `string` there is refused by Glyph and by
//! `tsc`, and an `Html` has no text form in `${}`.

mod support;

use glyph_cli::test_support::js_toolchain_available;
use std::path::Path;
use std::process::Command;

fn project(prefix: &str, src: &str) -> support::Scratch {
    let dir = support::Scratch::new(&format!("glyph_std_safe_regex_html_{prefix}"));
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

const RUNS: &str = r#"module main

import std/html
import std/http
import std/regex
import std/string
import std/taint

@example compiled("a.c") == "true"
@example compiled("x+") == "false"
@example string.contains(compiled("("), "Unterminated group") == true
pub fn compiled(pattern: string) -> string {
  return match regex.from_trusted(taint.trust_unchecked(pattern)) {
    Ok(r) => string.from(regex.matches_with(r, "abc")),
    Err(e) => e.message,
  }
}

@example put("foo", "$&") == "f$&$&"
@example put("foo", "$$") == "f$$$$"
@example regex.replace_all("o", "foo", "[$&]") == "f[o][o]"
pub fn put(text: string, replacement: string) -> string {
  return regex.replace_all("o", text, replacement)
}

@example put_with("foo", "$1") == "f$1$1"
@example put_with("foo", "<$&>") == "f<$&><$&>"
pub fn put_with(text: string, replacement: string) -> string {
  return match regex.from_trusted(taint.trust_unchecked("(o)")) {
    Ok(r) => regex.replace_all_with(r, text, replacement),
    Err(e) => e.message,
  }
}

@example page("<script>") == "<p>Hello, &lt;script&gt;</p>"
@example page("Tom & 'Jerry'") == "<p>Hello, Tom &amp; &#39;Jerry&#39;</p>"
pub fn page(name: string) -> string {
  let body = html.join([
    html.raw(taint.trust_unchecked("<p>Hello, ")),
    html.text(name),
    html.raw(taint.trust_unchecked("</p>")),
  ])
  return http.html(200, body).raw
}
"#;

/// Every example passes, and one written with the old answer fails: a
/// replacement built at run time no longer expands `$&`.
#[test]
fn trusted_patterns_literal_replacements_and_pages_run() {
    if !js_toolchain_available() {
        eprintln!("skipping the safe regex and html examples: node/tsx not available");
        return;
    }
    let dir = project("runs", RUNS);
    let (code, out) = glyph(&dir, &["check", "src"]);
    assert_eq!(code, Some(0), "the examples should pass:\n{out}");
    assert!(out.contains("10 example(s)"), "all ten examples ran:\n{out}");

    let wrong = RUNS.replace(
        "@example put(\"foo\", \"$&\") == \"f$&$&\"",
        "@example put(\"foo\", \"$&\") == \"foo\"",
    );
    assert_ne!(wrong, RUNS);
    let dir = project("runs_wrong", &wrong);
    let (code, out) = glyph(&dir, &["check", "src"]);
    assert_eq!(code, Some(1), "the expanded answer must fail:\n{out}");
    assert!(out.contains("example failed: main::put example #1"), "the failure names it:\n{out}");
}

const REFUSED: &str = r#"module main

import std/html
import std/http
import std/regex

pub fn search(term: string, line: string) -> bool {
  return regex.matches(term, line)
}

pub fn broken(line: string) -> bool {
  return regex.matches("[a-z]+(", line)
}

pub fn greet(name: string) -> http.Response {
  return http.html(200, "<p>Hello, ${name}</p>")
}

pub fn shown(name: string) -> string {
  let h = html.text(name)
  return "<div>${h}</div>"
}
"#;

/// The four refusals under `--no-tsc`. The runtime declares `http.html`'s
/// body an `Html` too, so `tsc` refuses the `string` as well (TS2345).
#[test]
fn run_time_patterns_invalid_ones_strings_as_pages_and_html_in_text_are_refused() {
    let dir = project("refused", REFUSED);
    let (code, out) = glyph(&dir, &["check", "--no-tsc", "--no-test", "src"]);
    assert_eq!(code, Some(1), "{out}");
    for c in ["[E0239]", "[E0276]", "[E0211]", "[E0237]"] {
        assert_eq!(out.matches(c).count(), 1, "one {c}:\n{out}");
    }
    assert!(out.contains("expected `html.Html`, found `string`"), "{out}");
    assert!(out.contains("unterminated group at position 6 of `[a-z]+(`"), "{out}");
}
