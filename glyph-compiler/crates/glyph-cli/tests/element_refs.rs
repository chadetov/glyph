//! Element refs (decision record 208, R4; D85): `nullable.none` and
//! `nullable.of` build a `Nullable`, and `dom.HtmlElement<Tag>` names the
//! element an HTML tag makes, so a React element ref can be written:
//! `useRef<Nullable<dom.HtmlElement<"input">>>(nullable.none())`. A `ref` on
//! an intrinsic element is judged by the interface the tag renders (G601).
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
    project_on(prefix, "18.3.31", src)
}

/// A project whose `@types/react` is `version`.
fn project_on(prefix: &str, version: &str, src: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("glyph_refs_{prefix}_{}_{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("create temp dir");
    let types = dir.join("node_modules/@types/react");
    std::fs::create_dir_all(&types).expect("create types dir");
    std::fs::write(
        types.join("package.json"),
        format!("{{\n  \"name\": \"@types/react\",\n  \"version\": \"{version}\"\n}}\n"),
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
    assert!(ts.contains(r#"__glyph_el("input", { ref: input"#), "{ts}");
}

/// Under `@types/react` 19 (G637) the same spelling is accepted and emits the
/// same TypeScript, which 19's `useRef<T>(initialValue: T): RefObject<T>`
/// accepts as the `<input>`'s ref, and a ref of the wrong content is refused
/// at the attribute, naming 19's `RefObject` (`tsc`: TS2769). The Glyph-only
/// half of D85 holds under 19 as well: an `<input>` ref on a `<section>`,
/// which 19's `tsc` accepts, is refused.
#[test]
fn the_element_ref_rule_holds_under_19() {
    let dir = project_on("spelling19", "19.3.3", REF);
    let (code, diags) = check(&dir);
    assert_eq!((code, diags.len()), (Some(0), 0), "{diags:?}");
    let ts = emitted(&dir);
    assert!(ts.contains(r#"useRef<HTMLElementTagNameMap["input"] | null>(null)"#), "{ts}");
    let bad = "module main\n\nimport react { useRef }\n\npub component F() {\n  let n = useRef(0)\n  return <span ref={n} />\n}\n";
    let (code, diags) = check(&project_on("wrong19", "19.3.3", bad));
    assert_eq!(code, Some(1), "{diags:?}");
    assert_eq!(diags.iter().map(|d| (d.0.as_str(), d.1)).collect::<Vec<_>>(), vec![("E0211", 7)], "{diags:?}");
    assert!(
        diags[0].2.contains("expected `RefObject<Nullable<dom.HtmlElement<\"span\">>>`, found `RefObject<number>`"),
        "{}",
        diags[0].2
    );
    let wider = REF.replace("<input ref={input} placeholder={label} />", "<section ref={input} title={label} />");
    let (code, diags) = check(&project_on("wider19", "19.3.3", &wider));
    assert_eq!(code, Some(1), "{diags:?}");
    assert_eq!(diags.iter().map(|d| d.0.as_str()).collect::<Vec<_>>(), vec!["E0211"], "{diags:?}");
    assert!(diags[0].2.contains("`<section>` writes an `HTMLElement`"), "{}", diags[0].2);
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
    // Since G821 the refusal compares `of`'s argument with the declared
    // `Nullable`'s argument and names the value.
    assert!(diags[0].2.contains("expected `string`, found `int`"), "{}", diags[0].2);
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

/// The `ref` rule (G601, D85): a ref on `<tag>` holds an element of the
/// interface `HTMLElementTagNameMap` maps `<tag>` to. Record 208's two
/// probes are refused at the attribute, each with the reason naming what the
/// element writes and what the ref holds.
#[test]
fn a_ref_of_another_element_or_of_no_element_is_refused() {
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
    let dir = project("judged", src);
    let (code, diags) = check(&dir);
    assert_eq!(code, Some(1), "{diags:?}");
    let at: Vec<(&str, u64)> = diags.iter().map(|(c, l, _)| (c.as_str(), *l)).collect();
    assert_eq!(at, vec![("E0211", 10), ("E0211", 11)], "{diags:?}");
    assert!(
        diags[0].2.contains("`<div>` writes an `HTMLDivElement`; this ref holds an `HTMLInputElement`"),
        "{}",
        diags[0].2
    );
    assert!(
        diags[1].2.contains("`<input>` writes an `HTMLInputElement` or `null`; this ref holds a `number`"),
        "{}",
        diags[1].2
    );
}

/// `check --no-tsc` on a component that declares `decl` and returns
/// `element`, which sits on line 9.
fn ref_probe(prefix: &str, decl: &str, element: &str) -> (Option<i32>, Vec<(String, u64, String)>) {
    let src = format!(
        "module main\n\nimport react {{ useRef }}\nimport std/dom\nimport std/nullable\n\npub component A() {{\n{decl}\n  return {element}\n}}\n"
    );
    check(&project(prefix, &src))
}

const INPUT_REF: &str = r#"  let inputRef = useRef<Nullable<dom.HtmlElement<"input">>>(nullable.none())"#;
const SECTION_REF: &str = r#"  let sectionRef = useRef<Nullable<dom.HtmlElement<"section">>>(nullable.none())"#;

/// An input ref on a tag that renders a plain `HTMLElement` or an element
/// with no members of its own. `tsc` accepts all three on React's own types
/// (it compares the ref's `T` against the element through a covariant
/// `readonly current`), and React then writes a `<section>` into a ref read
/// as an `HTMLInputElement`. The refusal is Glyph's own.
#[test]
fn an_input_ref_on_a_wider_element_is_refused() {
    for (prefix, element, interface) in [
        ("section", "<section ref={inputRef} />", "`<section>` writes an `HTMLElement`"),
        ("span", "<span ref={inputRef} />", "`<span>` writes an `HTMLSpanElement`"),
        ("div", "<div ref={inputRef} />", "`<div>` writes an `HTMLDivElement`"),
    ] {
        let (code, diags) = ref_probe(prefix, INPUT_REF, element);
        assert_eq!(code, Some(1), "{element}: {diags:?}");
        assert_eq!(diags.len(), 1, "{element}: {diags:?}");
        assert_eq!((diags[0].0.as_str(), diags[0].1), ("E0211", 9), "{element}: {diags:?}");
        let want = format!("{interface}; this ref holds an `HTMLInputElement`");
        assert!(diags[0].2.contains(&want), "{element}: {}", diags[0].2);
    }
}

/// Interface identity, not tag identity: `<header>` and `<section>` both
/// render an `HTMLElement`, `<h1>` and `<h2>` both an `HTMLHeadingElement`,
/// so each ref holds what React writes into it.
#[test]
fn a_ref_of_a_tag_with_the_same_interface_is_accepted() {
    let h2 = r#"  let h2Ref = useRef<Nullable<dom.HtmlElement<"h2">>>(nullable.none())"#;
    for (prefix, decl, element) in [
        ("header", SECTION_REF, "<header ref={sectionRef} />"),
        ("h1", h2, "<h1 ref={h2Ref} />"),
        ("input", INPUT_REF, "<input ref={inputRef} />"),
    ] {
        let (code, diags) = ref_probe(prefix, decl, element);
        assert_eq!((code, diags.len()), (Some(0), 0), "{element}: {diags:?}");
    }
}

/// The one sound program the rule refuses: a `<span>` writes an
/// `HTMLSpanElement`, which a ref read as `HTMLElement` can hold. Naming both
/// tags says where the ref is attached and is accepted on both.
#[test]
fn a_narrower_element_in_a_wider_ref_names_both_tags() {
    let (code, diags) = ref_probe("spansec", SECTION_REF, "<span ref={sectionRef} />");
    assert_eq!(code, Some(1), "{diags:?}");
    assert!(
        diags[0].2.contains("`<span>` writes an `HTMLSpanElement`; this ref holds an `HTMLElement`"),
        "{}",
        diags[0].2
    );
    let both = r#"  let sectionRef = useRef<Nullable<dom.HtmlElement<"span" | "section">>>(nullable.none())"#;
    let (code, diags) =
        ref_probe("spansec2", both, "<div><span ref={sectionRef} /><section ref={sectionRef} /></div>");
    assert_eq!((code, diags.len()), (Some(0), 0), "{diags:?}");
}

/// The ref's content is checked whatever the element: a `number` ref, a
/// string ref and an anchor ref on an input are each E0211, which `tsc`
/// also refuses (TS2769), since `__glyph_el` types intrinsic props through
/// `JSX.IntrinsicElements`.
#[test]
fn a_ref_of_the_wrong_content_is_refused() {
    for (prefix, decl, element, reason) in [
        ("num", "", "<input ref={useRef(0)} />", "this ref holds a `number`"),
        ("string", "", r#"<input ref="field" />"#, "takes a ref object or a callback that holds an `HTMLInputElement`"),
        ("anchor", INPUT_REF, "<a ref={inputRef} />", "`<a>` writes an `HTMLAnchorElement`; this ref holds an `HTMLInputElement`"),
    ] {
        let (code, diags) = ref_probe(prefix, decl, element);
        assert_eq!(code, Some(1), "{element}: {diags:?}");
        let ours: Vec<_> = diags.iter().filter(|d| d.0 == "E0211").collect();
        assert_eq!(ours.len(), 1, "{element}: {diags:?}");
        assert!(ours[0].2.contains(reason), "{element}: {}", ours[0].2);
    }
}

/// A callback ref whose parameter is written without an annotation takes
/// `Nullable<dom.HtmlElement<"input">>` from the attribute (D55), so the body
/// type-checks against the element and nothing is refused. A callback for
/// another element is refused like a ref object.
#[test]
fn a_callback_ref_is_typed_from_the_element() {
    let (code, diags) = ref_probe("callback", "", "<input ref={fn(el) { let x = nullable.to_option(el) }} />");
    assert_eq!((code, diags.len()), (Some(0), 0), "{diags:?}");
    let (code, diags) = ref_probe(
        "callback_other",
        "",
        r#"<section ref={fn(el: Nullable<dom.HtmlElement<"input">>) { let x = nullable.to_option(el) }} />"#,
    );
    assert_eq!(code, Some(1), "{diags:?}");
    assert!(diags[0].2.contains("expected `fn(Nullable<dom.HtmlElement<\"section\">>) -> void`"), "{}", diags[0].2);
}

/// A `ref` on a component element is not judged: React 18 needs
/// `forwardRef` for it, which is on the "React: not yet" page.
#[test]
fn a_ref_on_a_component_is_not_judged() {
    let src = r#"module main

import react { useRef }

component Inner() {
  return <div />
}

pub component A() {
  return <Inner ref={useRef(0)} />
}
"#;
    let dir = project("component", src);
    let (_, diags) = check(&dir);
    assert!(diags.iter().all(|d| !d.2.contains("writes an")), "{diags:?}");
}

/// Hover on a ref names the interface the element type is, which is what
/// the rule compares.
#[test]
fn hover_names_the_element_interface() {
    let dir = project("hover", REF);
    let out = glyph(&dir, &["query", "hover", "--path", "src/main.glyph", "--line", "7", "--character", "6"]);
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(text.contains("is TypeScript's `HTMLInputElement`"), "{text}");
}

/// A `Nullable` ref (record 213): React attaches nothing for `null`, and
/// `tsc` accepts a `MutableRefObject<...> | null`, a callback `| null` and a
/// bare `null` as an intrinsic `ref`. The ref inside is judged by the same
/// interface rule.
const NULLABLE_REFS: &str = r#"module main

import react { useRef, MutableRefObject }
import std/dom
import std/nullable

type InRef = MutableRefObject<Nullable<dom.HtmlElement<"input">>>
type InCallback = fn(el: Nullable<dom.HtmlElement<"input">>) -> void

component Field(props: { r: Nullable<InRef>, cb: Nullable<InCallback> }) {
  return <div>
    ELEMENT
  </div>
}

pub component App() {
  let input = useRef<Nullable<dom.HtmlElement<"input">>>(nullable.none())
  return <Field r={nullable.of(input)} cb={nullable.none()} />
}
"#;

fn nullable_probe(prefix: &str, element: &str) -> (Option<i32>, Vec<(String, u64, String)>) {
    check(&project(prefix, &NULLABLE_REFS.replace("ELEMENT", element)))
}

#[test]
fn a_nullable_ref_of_the_element_is_accepted() {
    let (code, diags) = nullable_probe("nullable_ref", "<input ref={props.r} />");
    assert_eq!((code, diags.len()), (Some(0), 0), "{diags:?}");
}

#[test]
fn a_nullable_callback_ref_of_the_element_is_accepted() {
    let (code, diags) = nullable_probe("nullable_cb", "<input ref={props.cb} />");
    assert_eq!((code, diags.len()), (Some(0), 0), "{diags:?}");
}

#[test]
fn a_none_ref_is_accepted() {
    let (code, diags) = nullable_probe("nullable_none", "<input ref={nullable.none()} />");
    assert_eq!((code, diags.len()), (Some(0), 0), "{diags:?}");
}

/// The `null` case is fine, so the refusal is about the ref inside: the
/// message names the inner element and the expected type keeps the
/// `Nullable`.
#[test]
fn a_nullable_input_ref_on_a_section_is_refused() {
    let (code, diags) = nullable_probe("nullable_section", "<section ref={props.r} />");
    assert_eq!(code, Some(1), "{diags:?}");
    assert_eq!(diags.len(), 1, "{diags:?}");
    assert_eq!((diags[0].0.as_str(), diags[0].1), ("E0211", 12), "{diags:?}");
    let msg = &diags[0].2;
    assert!(msg.contains("expected `Nullable<MutableRefObject<Nullable<dom.HtmlElement<\"section\">>>>`"), "{msg}");
    assert!(msg.contains("`<section>` writes an `HTMLElement`; this ref holds an `HTMLInputElement`"), "{msg}");
}

#[test]
fn a_nullable_of_a_number_ref_is_refused() {
    let (code, diags) =
        ref_probe("nullable_number", "  let wrong = nullable.of(useRef(0))", "<input ref={wrong} />");
    assert_eq!(code, Some(1), "{diags:?}");
    assert_eq!(diags.len(), 1, "{diags:?}");
    assert_eq!(diags[0].0, "E0211", "{diags:?}");
    assert!(diags[0].2.contains("this ref holds a `number`"), "{}", diags[0].2);
}

/// The help for a `Nullable` value says the `null` case is fine and names
/// the inner ref as what does not fit.
#[test]
fn the_help_for_a_nullable_ref_names_the_inner_ref() {
    let dir = project("nullable_help", &NULLABLE_REFS.replace("ELEMENT", "<section ref={props.r} />"));
    let out = glyph(&dir, &["check", "--no-test", "--no-tsc", "src"]);
    let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("its `null` case is fine"), "{text}");
    assert!(text.contains("The `InRef` inside it is what does not fit"), "{text}");
}
