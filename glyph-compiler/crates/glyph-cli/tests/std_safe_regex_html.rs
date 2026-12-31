//! Patterns and pages that are safe by default (G409, G410, G920).
//!
//! A `std/regex` pattern is constant: a run-time one is E0239 and a constant
//! one that does not compile is E0276. A pattern decided at run time goes
//! through `regex.from_trusted`, which answers `Err` for one that does not
//! compile, and its `Regex` through the `*_with` functions. `replace_all`
//! inserts its replacement as written, however it is called, and
//! `replace_all_template` expands a constant template (G921). `http.html` serves an
//! `html.Html`, which `html.text` escapes, `html.raw` takes only by a trust,
//! `html.markup` takes only as a constant, and `html.join` concatenates; a
//! `string` there is refused by Glyph and by `tsc`, and an `Html` has no text
//! form in `${}`.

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
@example regex.replace_all("o", "foo", "[$&]") == "f[$&][$&]"
@example regex.replace_all_template("(o)", "foo", "[$1|$&|$$]") == "f[o|o|$][o|o|$]"
pub fn put(text: string, replacement: string) -> string {
  return regex.replace_all("o", text, replacement)
}

@example put_through("foo", "[$&]") == "f[$&][$&]"
pub fn put_through(text: string, replacement: string) -> string {
  let f = regex.replace_all
  return f("o", text, replacement)
}

@example tag("foo", "<$&>") == "f<o><o>"
pub fn tag(text: string, template: regex.Template) -> string {
  return match regex.from_trusted(taint.trust_unchecked("o")) {
    Ok(r) => regex.replace_all_template_with(r, text, template),
    Err(e) => e.message,
  }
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
    html.markup("<p>Hello, "),
    html.text(name),
    html.markup(CLOSE),
  ])
  return http.html(200, body).raw
}

const CLOSE: string = "</p>"

@example card("<b>") == "<div class=\"card\">&lt;b&gt;</div>"
pub fn card(name: string) -> string {
  let open = "<div class=${CLASS}>"
  return http.html(200, html.join([wrap(open), html.text(name), wrap("</div>")])).raw
}

const CLASS: string = "\"card\""

pub fn wrap(piece: html.Markup) -> html.Html {
  return html.markup(piece)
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
    assert!(out.contains("14 example(s)"), "all fourteen examples ran:\n{out}");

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

const MARKUP_REFUSED: &str = r#"module main

import std/html
import std/io

pub fn greet(name: string) -> html.Html {
  return html.markup("<p>Hello, ${name}</p>")
}

pub fn passed(m: string) -> html.Html {
  return html.markup(m)
}

pub fn held(name: string) -> html.Html {
  let piece: html.Markup = "<b>${name}</b>"
  return html.markup(piece)
}

pub fn changed(name: string) -> html.Html {
  let piece = "<p>"
  mut piece = name
  io.println(piece)
  return html.markup(piece)
}
"#;

/// G920: `html.markup` takes markup only when its text is a constant under
/// D52's rule. Each run-time piece is E0239, naming `html.text` and
/// `html.raw` as the ways out; `tsc` accepts all four, since the runtime
/// declares the parameter `string`.
#[test]
fn markup_built_from_a_run_time_value_is_e0239() {
    let dir = project("markup_refused", MARKUP_REFUSED);
    let (code, out) = glyph(&dir, &["check", "--no-tsc", "--no-test", "src"]);
    assert_eq!(code, Some(1), "{out}");
    assert_eq!(out.matches("[E0239]").count(), 4, "four E0239:\n{out}");
    assert!(
        out.contains("`html.markup` inserts this argument into a page as markup, and this one is built from `name` at run time, so a `<` in it is read as markup"),
        "{out}"
    );
    assert!(out.contains("this one is `m`, a value known only at run time"), "{out}");
    assert!(out.contains("`piece` is declared `html.Markup`, which is inserted into a page as markup"), "{out}");
    assert!(out.contains("`piece` is reassigned with `mut`"), "{out}");
    assert!(out.contains("Text decided at run time goes through `html.text`"), "{out}");
}

const TEMPLATE_REFUSED: &str = r#"module main

import std/regex

pub fn fill(text: string, user: string) -> string {
  return regex.replace_all_template("o", text, user)
}

pub fn held(text: string, user: string) -> string {
  let t: regex.Template = "[${user}]"
  return regex.replace_all_template("o", text, t)
}

pub fn escaped(text: string, user: string) -> string {
  return regex.replace_all_template("o", text, regex.escape(user))
}
"#;

/// G921: `replace_all_template` reads its template only when the text is a
/// constant under D52's rule. A run-time one is E0239, whose help names
/// `regex.replace_all`; `regex.escape(s)` is a pattern, not a template, so it
/// is refused there too. `tsc` accepts all three.
#[test]
fn a_template_built_from_a_run_time_value_is_e0239() {
    let dir = project("template_refused", TEMPLATE_REFUSED);
    let (code, out) = glyph(&dir, &["check", "--no-tsc", "--no-test", "src"]);
    assert_eq!(code, Some(1), "{out}");
    assert_eq!(out.matches("[E0239]").count(), 3, "three E0239:\n{out}");
    assert!(
        out.contains("`regex.replace_all_template` reads this argument as a replacement template, and this one is `user`, a value known only at run time, so a `$&` in it is read as the match"),
        "{out}"
    );
    assert!(out.contains("`t` is declared `regex.Template`, which is read as a replacement template"), "{out}");
    assert!(out.contains("A replacement decided at run time goes through `regex.replace_all`"), "{out}");
}
