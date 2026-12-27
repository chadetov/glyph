//! Second names are read through where the checker matches a type's
//! structure (G817, G773, D46).
//!
//! Two places used to match on structure and never look through an alias.
//! The call binder matched `Result<T, E>` against an argument typed `R2`, with
//! `type R2 = Result<Acc, string>`, and bound nothing. The function-value
//! slot check did not see `type Handler = fn(number) -> number`, or a
//! `Nullable<fn(...)>`, as a function type, so a function value there was
//! never compared and `impact` answered UNDETERMINED. Both now read the alias
//! as its body: local, imported, generic with its arguments put in, chained,
//! and a recursive alias not at all.
//!
//! Each test runs the compiler on a scratch project, and most compare the
//! alias spelling with the written one: the two must get one answer.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn unique_tmp(prefix: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = format!("glyph_alias_reads_{prefix}_{}_{}", std::process::id(), n);
    let dir = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("create temp dir");
    std::fs::write(
        dir.join("package.json"),
        "{ \"name\": \"p\", \"private\": true, \"type\": \"module\", \"glyph\": {} }\n",
    )
    .expect("write package.json");
    dir
}

/// A project holding each `(file, text)` under `src/`.
fn project(prefix: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = unique_tmp(prefix);
    for (name, text) in files {
        std::fs::write(dir.join("src").join(name), text).expect("write module");
    }
    dir
}

fn single(prefix: &str, src: &str) -> PathBuf {
    project(prefix, &[("main.glyph", src)])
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
        panic!(
            "check did not print JSON ({e}):\n{text}\n{}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

/// Every error as `(file, 1-based line, code, message)`, in order.
fn errors(v: &Value) -> Vec<(String, u64, String, String)> {
    v["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d["severity"] == "error")
        .map(|d| {
            (
                d["file"].as_str().unwrap_or("").to_string(),
                d["range"]["start"]["line"].as_u64().unwrap_or(0),
                d["code"].as_str().unwrap_or("").to_string(),
                d["message"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

/// The `(line, code)` of every error from Glyph's checker, `tsc`'s left out.
fn glyph_codes(v: &Value) -> Vec<(u64, String)> {
    errors(v)
        .into_iter()
        .filter(|(_, _, code, _)| code.starts_with('E'))
        .map(|(_, line, code, _)| (line, code))
        .collect()
}

fn codes_at(src: &str, no_tsc: bool) -> Vec<(u64, String)> {
    glyph_codes(&check(&single("codes", src), no_tsc))
}

fn query(dir: &Path, args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .arg("query")
        .args(args)
        .output()
        .expect("run glyph query");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("query did not print JSON ({e}):\n{text}"))
}

fn lines(xs: &[(u64, &str)]) -> Vec<(u64, String)> {
    xs.iter().map(|(l, c)| (*l, c.to_string())).collect()
}

/// G817's stored probe, both forms: `first(r, …)` with `r: R2` binds `T =
/// Acc` and `E = string` as the written `Result<Acc, string>` does, so the
/// two forms agree and the false E0211 ("expected `Result<record, ?>`, found
/// `R2`") is gone.
const G817: &str = r#"module main

import std/io

pub type Acc = { id: string, n: int }

pub type R2 = Result<Acc, string>

fn first<T, E>(r: Result<T, E>, d: T) -> T {
  return match r {
    Ok(v) => v,
    Err(e) => d,
  }
}

pub fn b(r: R2) -> int {
  let v = first(r, { id: "d", n: 0, })
  return v.n
}

fn main(argv: Array<string>) -> number {
  let r: R2 = Ok({ id: "x", n: 2, })
  io.println("${b(r)}")
  return 0
}
"#;

#[test]
fn g817_the_alias_and_the_written_form_agree() {
    let expanded = G817.replace("pub fn b(r: R2)", "pub fn b(r: Result<Acc, string>)");
    for (label, src) in [("alias", G817.to_string()), ("expanded", expanded)] {
        let dir = single(label, &src);
        let v = check(&dir, true);
        assert!(errors(&v).is_empty(), "{label}: {v:#}");
        let full = check(&dir, false);
        assert!(full["ok"] == true && full["tsc"] == "passed", "{label}: {full:#}");
    }
    // The binding is decided under the alias, so its fields are checked. It
    // is the literal's structure `{ id: string, n: number }`, as `tsc` binds
    // it: the literal is read last (G840), `Acc` differs from it only in
    // `int` against `number`, and the strict fold holds the `number` (G867,
    // record 352; D31).
    let typed = G817.replace("  return v.n\n}\n\nfn main", "  let z: string = v.n\n  return v.n\n}\n\nfn main");
    let got = errors(&check(&single("typed", &typed), true));
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!((got[0].1, got[0].2.as_str()), (18, "E0204"), "{got:?}");
    assert!(got[0].3.contains("expected `string`, found `number`"), "{got:?}");
}

/// A generic alias (`Res<Acc>`) binds the parameter its body puts in: `E =
/// string`, never the literal `"x"` (0.1.242 said "expected `Result<Acc,
/// "x">`, found `Res<Acc>`").
#[test]
fn a_generic_alias_binds_through_its_body() {
    let src = r#"module main

pub type Acc = { id: string, n: int }

pub type Res<T> = Result<T, string>

fn err_of<T, E>(r: Result<T, E>, d: E) -> E {
  return match r {
    Ok(v) => d,
    Err(e) => e,
  }
}

pub fn b(r: Res<Acc>) -> string {
  let e = err_of(r, "x")
  return e
}
"#;
    assert_eq!(codes_at(src, true), vec![]);
    let typed = src.replace("  return e\n", "  let z: int = e\n  return e\n");
    let got = errors(&check(&single("res", &typed), true));
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].3.contains("expected `int`, found `string`"), "{got:?}");
}

/// G819's reproduction: `let m: Maker = make` with `make(x: int)` and `type
/// Maker = fn(string) -> string` is E0204, as the written annotation is, in
/// both modes.
const MAKER: &str = r#"module main

pub type Maker = fn(string) -> string

pub fn make(x: int) -> string {
  return "${x}"
}

pub fn bound() -> string {
  let m: Maker = make
  return m("a")
}

pub fn inline() -> string {
  let m: fn(string) -> string = make
  return m("a")
}
"#;

#[test]
fn g819_a_function_value_under_an_alias_is_compared() {
    for no_tsc in [true, false] {
        let got = codes_at(MAKER, no_tsc);
        assert_eq!(got, lines(&[(10, "E0204"), (15, "E0204")]), "no_tsc={no_tsc}");
    }
    let v = check(&single("maker", MAKER), true);
    let e = errors(&v);
    assert!(e[0].3.contains("parameter 1"), "{e:?}");
    assert_eq!(e[0].3.split(": parameter").nth(1), e[1].3.split(": parameter").nth(1), "{e:?}");
}

/// G773's stored probe: the alias, `Nullable<fn(...)>` written out,
/// `Nullable<Handler>` and an argument to a `Handler` parameter are each
/// compared, under `--no-tsc` and in full.
#[test]
fn g773_every_spelling_of_the_slot_is_compared() {
    let src = r#"module main

type Handler = fn(number) -> number

fn width(n: number, m: number) -> number {
  return n + m
}

fn take(h: Handler) -> number {
  return h(1)
}

pub fn aliased() -> number {
  let h: Handler = width
  let n: Nullable<fn(number) -> number> = width
  let k: Nullable<Handler> = width
  return take(width) + h(1)
}
"#;
    let want = lines(&[(14, "E0204"), (15, "E0204"), (16, "E0204"), (17, "E0211")]);
    assert_eq!(codes_at(src, true), want);
    assert_eq!(codes_at(src, false), want);
    for (_, _, _, message) in errors(&check(&single("g773", src), true)) {
        assert!(message.contains("the function takes 2 parameters and the slot passes 1"), "{message}");
    }
}

/// `impact --change change_signature_type` on G819's `make` answers the alias
/// binding as it answers the written one: WILL_FAIL, each with its slot.
#[test]
fn impact_answers_an_alias_slot_as_the_written_one() {
    let dir = single("impact", MAKER);
    let a = query(
        &dir,
        &["impact", "--entity", "main::make", "--change", "change_signature_type", "--path", "src/main.glyph"],
    );
    let entries = a["impact"].as_array().expect("impact entries");
    let of = |entity: &str| {
        let e = entries
            .iter()
            .find(|e| e["entity"] == entity)
            .unwrap_or_else(|| panic!("no entry for {entity}: {a:#}"));
        (
            e["verdict"].as_str().unwrap_or("").to_string(),
            e["diagnostic"].as_str().unwrap_or("").to_string(),
            e["slot"]["kind"].as_str().unwrap_or("").to_string(),
            e["slot"]["type"].as_str().unwrap_or("").to_string(),
        )
    };
    let bound = of("main::bound");
    assert_eq!(
        bound,
        (
            "WILL_FAIL".to_string(),
            "E0204".to_string(),
            "let_annotation".to_string(),
            "fn(string) -> string".to_string()
        )
    );
    assert_eq!(bound, of("main::inline"));
}

/// An `async` function into a function-type alias whose return is `void` is
/// refused by D40's kind rule in both modes, as the written type is; `tsc`
/// accepts it.
#[test]
fn an_async_function_into_a_void_alias_is_refused() {
    let src = r#"module main

pub type Cb = fn() -> void

async fn later() -> void {
  return
}

pub fn wire() -> void {
  let c: Cb = later
  c()
}

pub fn written() -> void {
  let c: fn() -> void = later
  c()
}
"#;
    for no_tsc in [true, false] {
        assert_eq!(codes_at(src, no_tsc), lines(&[(10, "E0204"), (15, "E0204")]), "no_tsc={no_tsc}");
    }
    let e = errors(&check(&single("cb", src), true));
    assert!(e[0].3.contains("the function is `async` and the slot is not"), "{e:?}");
}

/// `glyph query assignable` gives one answer for an alias and its body, in
/// both directions, against every partner.
#[test]
fn assignable_answers_an_alias_as_its_body() {
    let dir = project(
        "assignable",
        &[
            (
                "api.glyph",
                "module api\n\npub type Acc = { id: string, n: int }\n\npub type R2 = Result<Acc, string>\n\n\
                 pub type Handler = fn(number) -> number\n",
            ),
            (
                "main.glyph",
                "module main\n\nimport api { Acc, R2, Handler }\n\ntype Res<T> = Result<T, string>\n\n\
                 type Chain = R2\n\ntype Cb<T> = fn(T) -> T\n\ntype MaybeH = Nullable<Handler>\n\n\
                 pub fn f(a: Acc) -> int {\n  return a.n\n}\n",
            ),
        ],
    );
    let pairs = [
        ("R2", "Result<Acc, string>"),
        ("Res<Acc>", "Result<Acc, string>"),
        ("Chain", "Result<Acc, string>"),
        ("Handler", "fn(number) -> number"),
        ("Cb<number>", "fn(number) -> number"),
        ("MaybeH", "Nullable<fn(number) -> number>"),
    ];
    let partners = [
        "Result<Acc, string>",
        "Result<Acc, int>",
        "Acc",
        "string",
        "fn(number) -> number",
        "fn(number, number) -> number",
        "fn(string) -> number",
        "fn(number) -> string",
        "async fn(number) -> number",
        "Nullable<fn(number) -> number>",
    ];
    let verdict = |from: &str, to: &str| {
        let v = query(&dir, &["assignable", "--path", "src/main.glyph", "--from", from, "--to", to]);
        v["verdict"].as_str().unwrap_or_else(|| panic!("no verdict for {from} -> {to}: {v:#}")).to_string()
    };
    let mut decided = 0;
    for (alias, body) in pairs {
        for partner in partners {
            let forward = (verdict(alias, partner), verdict(body, partner));
            assert_eq!(forward.0, forward.1, "`{alias}` and `{body}` into `{partner}`");
            let back = (verdict(partner, alias), verdict(partner, body));
            assert_eq!(back.0, back.1, "`{partner}` into `{alias}` and `{body}`");
            decided += [&forward.0, &back.0].iter().filter(|v| v.as_str() != "UNDETERMINED").count();
        }
    }
    assert!(decided > 0, "every pairing was undetermined");
    assert_eq!(verdict("fn(number, number) -> number", "Handler"), "WILL_FAIL");
    assert_eq!(verdict("Handler", "fn(number) -> number"), "COMPATIBLE");
}

/// Adversarial 1: a recursive alias passed to a generic call ends and binds
/// nothing it cannot finish.
#[test]
fn a_recursive_alias_ends_and_binds_nothing() {
    let src = r#"module main

type F = Array<F>

type G = Option<G>

type H = fn(H) -> number

fn head<T>(xs: Array<T>) -> int {
  return xs.length
}

fn some_of<T>(o: Option<T>) -> int {
  return 1
}

fn call_it<T>(f: fn(T) -> number) -> int {
  return 1
}

pub fn f(x: F, g: G, h: H) -> int {
  let a = head(x)
  let b = some_of(g)
  let c = call_it(h)
  return a + b + c
}
"#;
    assert_eq!(codes_at(src, true), vec![]);
}

/// Adversarial 2: a generic second name of a generic record, and one that
/// fixes one of two arguments, bind through their bodies.
#[test]
fn a_generic_second_name_binds_through_a_partial_application() {
    let src = r#"module main

pub type Page<T> = { items: Array<T>, total: int }

pub type Pair<A, B> = { a: A, b: B }

type P<T> = Page<T>

type PS<T> = Pair<T, string>

fn items<T>(p: Page<T>) -> Array<T> {
  return p.items
}

fn second<A, B>(p: Pair<A, B>) -> B {
  return p.b
}

pub fn f(p: P<string>, q: PS<int>) -> int {
  let xs: Array<int> = items(p)
  let y: int = second(q)
  return 1
}
"#;
    let got = errors(&check(&single("partial", src), true));
    assert_eq!(got.iter().map(|e| (e.1, e.2.as_str())).collect::<Vec<_>>(), vec![(20, "E0204"), (21, "E0204")]);
    assert!(got[0].3.contains("expected `Array<int>`, found `Array<string>`"), "{got:?}");
    assert!(got[1].3.contains("expected `int`, found `string`"), "{got:?}");
}

/// Adversarial 3: a chain of three second names across two modules, under a
/// named and a namespace import, binds as the written type does.
#[test]
fn a_chain_across_modules_binds_under_either_import() {
    let lib = "module lib\n\npub type Acc = { id: string, n: int }\n\npub type R1 = Result<Acc, string>\n\n\
               pub type R2 = R1\n\npub type Handler = fn(number) -> number\n\npub type H2 = Handler\n";
    let main = r#"module main

import lib
import lib { R2, H2 }

type Named = R2

type Spaced = lib.R2

type HN = H2

fn first<T, E>(r: Result<T, E>, d: T) -> T {
  return match r {
    Ok(v) => v,
    Err(e) => d,
  }
}

fn width(n: number, m: number) -> number {
  return n + m
}

pub fn named(r: Named) -> int {
  let v = first(r, { id: "d", n: 0, })
  let z: string = v.n
  return 1
}

pub fn spaced(r: Spaced) -> int {
  let v = first(r, { id: "d", n: 0, })
  let z: string = v.n
  return 1
}

pub fn slots() -> int {
  let a: HN = width
  let b: lib.H2 = width
  return 1
}
"#;
    let got = errors(&check(&project("chain", &[("lib.glyph", lib), ("main.glyph", main)]), true));
    let at: Vec<(u64, &str)> = got.iter().map(|e| (e.1, e.2.as_str())).collect();
    assert_eq!(at, vec![(25, "E0204"), (31, "E0204"), (36, "E0204"), (37, "E0204")], "{got:?}");
    // `{ id: string, n: number }`, the literal's structure, as `tsc` binds
    // it (G867, record 352).
    assert!(got[0].3.contains("expected `string`, found `number`"), "{got:?}");
    assert_eq!(got[0].3, got[1].3);
    assert!(got[2].3.contains("the function takes 2 parameters"), "{got:?}");
}

/// Adversarial 4: an alias of `Nullable<Handler>`, at a return and a
/// `const`, and a `Handler` element of an array literal.
#[test]
fn an_alias_of_a_nullable_handler_is_compared() {
    let src = r#"module main

type Handler = fn(number) -> number

type MH = Nullable<Handler>

fn width(n: number, m: number) -> number {
  return n + m
}

fn give() -> MH {
  return width
}

pub const K: MH = width

pub fn f() -> number {
  let xs: Array<Handler> = [width]
  return 1
}
"#;
    assert_eq!(codes_at(src, true), lines(&[(12, "E0204"), (15, "E0204"), (18, "E0204")]));
}

/// Adversarials 5 and 6: a function-type alias as a record field and as an
/// interface member, with a mismatched value, at a `let` and an argument.
/// The record whose field is written out draws the same refusal.
#[test]
fn an_alias_in_a_field_or_a_member_is_compared() {
    let src = r#"module main

type Handler = fn(number) -> number

type Box = { cb: Handler }

type InlineBox = { cb: fn(number) -> number }

pub interface HasCb {
  cb: Handler
}

fn width(n: number, m: number) -> number {
  return n + m
}

fn take(b: Box) -> number {
  return 1
}

pub fn f() -> number {
  let a: Box = { cb: width, }
  let b: InlineBox = { cb: width, }
  let c: HasCb = { cb: width, }
  return take({ cb: width, })
}
"#;
    assert_eq!(
        codes_at(src, true),
        lines(&[(22, "E0204"), (23, "E0204"), (24, "E0204"), (25, "E0211")])
    );
}

/// Adversarial 7: a generic function value into a function-type alias slot is
/// instantiated against the alias's body (G491).
#[test]
fn a_generic_function_value_is_instantiated_through_an_alias() {
    let src = r#"module main

type Handler = fn(number) -> number

type S = fn(string) -> number

fn ident<T>(x: T) -> T {
  return x
}

pub fn f() -> number {
  let h: Handler = ident
  let s: S = ident
  let t: fn(string) -> number = ident
  return h(1)
}
"#;
    assert_eq!(codes_at(src, true), lines(&[(13, "E0204"), (14, "E0204")]));
}

/// Adversarial 8: a JSX attribute typed by a function-type alias is
/// compared as the written type is.
#[test]
fn a_jsx_attribute_typed_by_an_alias_is_compared() {
    let src = r#"module main

type Handler = fn(number) -> number

fn width(n: number, m: number) -> number {
  return n + m
}

pub component Picker(props: { on_pick: Handler }) {
  return <span>{props.on_pick(1)}</span>
}

pub component InlinePicker(props: { on_pick: fn(number) -> number }) {
  return <span>{props.on_pick(1)}</span>
}

pub component Page() {
  return <div>
    <Picker on_pick={width} />
    <InlinePicker on_pick={width} />
  </div>
}
"#;
    assert_eq!(codes_at(src, true), lines(&[(19, "E0211"), (20, "E0211")]));
}

/// Adversarials 9 to 11: a `Record` second name through `record.get`, an
/// `Option` second name under `option.map` and `option.unwrap_or` (G804), and
/// a `Result` second name with `.map_err` and `?` (G810). Each alias line
/// draws what its written line draws.
#[test]
fn stdlib_calls_read_container_aliases_as_their_bodies() {
    let src = r#"module main

import std/option
import std/record

pub type Acc = { id: string, n: int }

pub type E1 = { m: string }

pub type E2 = { k: string }

type Bag = Record<string, number>

type MaybeN = Option<int>

type R2 = Result<Acc, E1>

fn to_e2(e: E1) -> E2 {
  return { k: e.m }
}

pub fn maps(b: Bag, c: Record<string, number>) -> int {
  let x: string = record.get(b, "k")
  let y: string = record.get(c, "k")
  return 1
}

pub fn options(m: MaybeN, n: Option<int>) -> int {
  let a = option.unwrap_or(m, "x")
  let b = option.unwrap_or(n, "x")
  let c: string = option.map(m, fn(v: int) -> int { return v })
  let d: string = option.map(n, fn(v: int) -> int { return v })
  return 1
}

pub fn results(r: R2, s: Result<Acc, E1>) -> Result<int, E2> {
  let a = r.map_err(to_e2)?
  let b = s.map_err(to_e2)?
  let z: int = a.id
  let w: int = b.id
  return Ok(z + w)
}
"#;
    let got = errors(&check(&single("stdlib", src), true));
    let at: Vec<(u64, &str)> = got.iter().map(|e| (e.1, e.2.as_str())).collect();
    assert_eq!(
        at,
        vec![
            (23, "E0204"),
            (24, "E0204"),
            (29, "E0211"),
            (30, "E0211"),
            (31, "E0204"),
            (32, "E0204"),
            (39, "E0204"),
            (40, "E0204")
        ],
        "{got:?}"
    );
    for pair in got.chunks(2) {
        assert_eq!(pair[0].3, pair[1].3, "the alias line and the written line differ");
    }
}

/// Adversarial 12: second names of a union and a record have no structure to
/// read through. A generic call binds them as written, so the result keeps
/// the name (D46, D49).
#[test]
fn a_second_name_of_a_union_or_record_keeps_its_name() {
    let src = r#"module main

pub type Status = Active | Closed

pub type User = { id: string }

type Standing = Status

type UserRecord = User

fn id<T>(x: T) -> T {
  return x
}

pub fn f(s: Standing, u: UserRecord) -> int {
  let a: int = id(s)
  let b: int = id(u)
  return 1
}
"#;
    let got = errors(&check(&single("names", src), true));
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(got[0].3.contains("found `Standing`"), "{got:?}");
    assert!(got[1].3.contains("found `UserRecord`"), "{got:?}");
}
