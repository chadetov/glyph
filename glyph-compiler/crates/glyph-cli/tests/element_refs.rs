//! Element refs (decision record 208, R4; D85): `nullable.none` and
//! `nullable.of` build a `Nullable`, and `dom.HtmlElement<Tag>` names the
//! element an HTML tag makes, so a React element ref can be written:
//! `useRef<Nullable<dom.HtmlElement<"input">>>(nullable.none())`.
//!
//! Each test writes a project with `@types/react` 18 named in
//! `node_modules`, as `react_hooks.rs` does, and runs the binary. The emitted
//! TypeScript of each accepted program was checked by `tsc --strict` against
//! the todo app's React 18 types when this was written; the suite has no
//! TypeScript to ask.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn project(prefix: &str, src: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("glyph_refs_{prefix}_{}_{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("create temp dir");
    let types = dir.join("node_modules/@types/react");
    std::fs::create_dir_all(&types).expect("create types dir");
    std::fs::write(
        types.join("package.json"),
        "{\n  \"name\": \"@types/react\",\n  \"version\": \"18.3.31\"\n}\n",
    )
    .expect("write manifest");
    std::fs::write(dir.join("src/main.glyph"), src).expect("write module");
    dir
}

fn glyph(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run glyph")
}

/// `check --no-tsc --json`: the exit code and every error as `(code, line,
/// message)`; the JSON's line is 1-based.
fn check(dir: &Path) -> (Option<i32>, Vec<(String, u64, String)>) {
    let out = glyph(dir, &["check", "--no-test", "--no-tsc", "--json", "src"]);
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
            )
        })
        .collect();
    (out.status.code(), diags)
}

/// The TypeScript `build --no-tsc` emits for `src/main.glyph`.
fn emitted(dir: &Path) -> String {
    let out = glyph(dir, &["build", "--no-tsc", "--no-test", "src", "--out", "out"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    std::fs::read_to_string(dir.join("out/main.ts")).expect("read emitted module")
}

const REF: &str = r#"module main

import react { useRef }
import std/dom
import std/nullable

pub component Field() {
  let input = useRef<Nullable<dom.HtmlElement<"input">>>(nullable.none())
  let label = match nullable.to_option(input.current) {
    Some(el) => "mounted",
    None => "not mounted",
  }
  return <input ref={input} placeholder={label} />
}
"#;

/// The record's spelling is accepted, `.current` reads as the `Nullable` of
/// the element, and it emits as React's own examples write an element ref.
#[test]
fn the_element_ref_spelling_is_accepted_and_emits_reacts_form() {
    let dir = project("spelling", REF);
    let (code, diags) = check(&dir);
    assert_eq!((code, diags.len()), (Some(0), 0), "{diags:?}");
    let ts = emitted(&dir);
    assert!(ts.contains(r#"useRef<HTMLElementTagNameMap["input"] | null>(null)"#), "{ts}");
    assert!(ts.contains(r#"React.createElement("input", { ref: input"#), "{ts}");
}

/// The named-import spellings reach the same types and the same emit.
#[test]
fn the_named_imports_are_the_same_types() {
    let src = r#"module main

import react { useRef }
import std/dom { HtmlElement }
import std/nullable { none, of }

pub component Field() {
  let input = useRef<Nullable<HtmlElement<"input" | "textarea">>>(none())
  let n: Nullable<number> = of(3)
  return <input ref={input} />
}
"#;
    let dir = project("named", src);
    let (code, diags) = check(&dir);
    assert_eq!((code, diags.len()), (Some(0), 0), "{diags:?}");
    let ts = emitted(&dir);
    assert!(
        ts.contains(r#"useRef<HTMLElementTagNameMap["input" | "textarea"] | null>(null)"#),
        "{ts}"
    );
    assert!(ts.contains("let n: number | null = of(3)"), "{ts}");
}

/// `none` and `of` are typed: `of(3)` is a `Nullable<number>`, which no
/// `Nullable<string>` accepts, and a written type argument binds `none`'s
/// `T` and stays on the emitted value.
#[test]
fn none_and_of_are_typed() {
    let src = r#"module main

import std/nullable

fn f() -> number {
  let a: Nullable<string> = nullable.of(3)
  let b: number = nullable.none<string>()
  let c: Nullable<string> = nullable.none()
  let d: Nullable<string> = nullable.of("x")
  return 0
}
"#;
    let dir = project("typed", src);
    let (code, diags) = check(&dir);
    assert_eq!(code, Some(1), "{diags:?}");
    let at: Vec<(&str, u64)> = diags.iter().map(|(c, l, _)| (c.as_str(), *l)).collect();
    assert_eq!(at, vec![("E0204", 6), ("E0204", 7)], "{diags:?}");
    assert!(diags[0].2.contains("expected `Nullable<string>`, found `Nullable<number>`"), "{}", diags[0].2);
    assert!(diags[1].2.contains("found `Nullable<string>`"), "{}", diags[1].2);

    let ok = "module main\n\nimport std/nullable\n\nfn f() -> Nullable<string> {\n  return nullable.none<string>()\n}\n";
    let dir = project("typed_emit", ok);
    let ts = emitted(&dir);
    assert!(ts.contains("return (null as string | null);"), "{ts}");
}

/// Glyph reads none of an element's members, so it decides no pair of two
/// element types: `tsc` compares the host interfaces structurally, and
/// `HTMLInputElement` is assignable to `HTMLDivElement`. Every pair is
/// left to `tsc`, and so is a member read.
#[test]
fn element_types_are_never_refused_against_each_other() {
    let src = r#"module main

import std/dom

fn d(el: dom.HtmlElement<"div">) -> number { return 1 }
fn e(el: dom.Element) -> number { return 1 }
fn i(el: dom.HtmlElement<"input">) -> number { return 1 }

fn f(x: dom.HtmlElement<"input">, y: dom.Element) -> string {
  let n = d(x) + e(x) + i(y)
  return x.value
}
"#;
    let dir = project("pairs", src);
    let (code, diags) = check(&dir);
    assert_eq!((code, diags.len()), (Some(0), 0), "{diags:?}");
}

/// A tag outside `HTMLElementTagNameMap` names no element Glyph claims: the
/// type is undecided and `tsc` refuses it (`HTMLElementTagNameMap["inptu"]`
/// has no such key), so nothing the checker cannot see is refused here.
#[test]
fn a_tag_outside_the_map_is_left_to_tsc() {
    let src = r#"module main

import std/dom

fn f(x: dom.HtmlElement<"inptu">) -> number {
  let n: number = x
  return 0
}
"#;
    let dir = project("badtag", src);
    let (code, diags) = check(&dir);
    assert_eq!((code, diags.len()), (Some(0), 0), "{diags:?}");
    let ts = emitted(&dir);
    assert!(ts.contains(r#"x: HTMLElementTagNameMap["inptu"]"#), "{ts}");
}

/// Record 208's R4 table names these two as E0211, with `tsc` refusing them.
/// `tsc` does not refuse them on the program Glyph emits:
/// `React.createElement("div", { ref: input })` resolves against React's
/// last `createElement` overload, which takes any props for a string tag.
/// So a refusal here would be Glyph's own, which the record does not name,
/// and this release does not make it (reported as a fork). The test holds
/// the behaviour until that is decided.
#[test]
fn a_ref_attribute_is_not_judged_yet() {
    let src = r#"module main

import react { useRef }
import std/dom
import std/nullable

pub component Page() {
  let input = useRef<Nullable<dom.HtmlElement<"input">>>(nullable.none())
  return <div>
    <div ref={input} />
    <input ref={useRef(0)} />
  </div>
}
"#;
    let dir = project("unjudged", src);
    let (code, diags) = check(&dir);
    assert_eq!((code, diags.len()), (Some(0), 0), "{diags:?}");
}
