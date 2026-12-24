//! G755, record 259 section 4: a `match`'s arms and an array literal's
//! elements join records field by field at an inferred binding, each row
//! widened as it would be alone there, as `tsc` widens an object literal's
//! properties. Any other difference leaves the join undecided.

use glyph_resolver::{build_prelude, collect_module_symbols, resolve_module};
use glyph_typechecker::{assign_types, Ty, TypeError, TypeMap};

fn check(src: &str) -> (TypeMap, Vec<TypeError>) {
    let m = glyph_parser::parse(src).expect("parse failed");
    let syms = collect_module_symbols(&m).unwrap();
    let prelude = build_prelude();
    let (resolved, _errs) = resolve_module(&m, syms, &prelude);
    assign_types(&m, &resolved, &prelude)
}

/// Each error as `(code, line, message)`, unused-name warnings left out.
/// Lines are 1-based.
fn diags(src: &str) -> Vec<(&'static str, usize, String)> {
    check(src)
        .1
        .into_iter()
        .filter(|e| !matches!(e.code(), "E0107" | "E0112"))
        .map(|e| {
            let line = src[..e.span().start as usize].matches('\n').count() + 1;
            (e.code(), line, e.to_string())
        })
        .collect()
}

const PRE: &str = r#"module main

type Mode = "a" | "b"
type Other = "x" | "y"

fn one() -> int {
  return 1
}

fn id<T>(x: T) -> T {
  return x
}

fn mode() -> Mode {
  return "a"
}

fn other() -> Other {
  return "x"
}

const I: int = one()
const M: Mode = mode()
const O: Other = other()

"#;

fn with_body(body: &str) -> String {
    format!("{PRE}pub fn f(c: bool) -> number {{\n{body}  return 1\n}}\n")
}

fn codes(src: &str) -> Vec<&'static str> {
    diags(src).iter().map(|(c, _, _)| *c).collect()
}

/// The type the checker gives the last occurrence of `name`.
fn read_ty(src: &str, name: &str) -> String {
    let (tm, _) = check(src);
    let start = src.rfind(name).expect("name in source") as u32;
    let end = start + name.len() as u32;
    let found = tm
        .iter()
        .find(|(span, _)| span.start == start && span.end == end)
        .map(|(_, ty)| ty.clone());
    glyph_typechecker::display_ty(&found.unwrap_or(Ty::Unknown))
}

/// Record 259 section 4's hovers: records differing in a written string
/// field join to `string` there, at a `match` and in an array literal, at a
/// `let` and at a `const`, nested records included.
#[test]
fn rows_differing_in_a_written_string_join_to_string() {
    let cases = [
        ("let o = match c { true => { n: I, s: \"a\", }, false => { n: I, s: \"b\", } }", "o", "{ n: int, s: string }"),
        ("let ol = match c { true => { s: \"a\", }, false => { s: \"b\", } }", "ol", "{ s: string }"),
        ("let al = [{ s: \"a\", }, { s: \"b\", }]", "al", "Array<{ s: string }>"),
        ("let om = match c { true => { m: M, }, false => { m: \"b\", } }", "om", "{ m: string }"),
        ("let nest = match c { true => { r: { s: \"a\", }, }, false => { r: { s: \"b\", }, } }", "nest", "{ r: { s: string } }"),
        ("let arr2 = match c { true => [{ s: \"a\", }], false => [{ s: \"b\", }] }", "arr2", "Array<{ s: string }>"),
        ("let tag = match c { true => { kind: \"a\", n: I, }, false => { kind: \"b\", n: I, } }", "tag", "{ kind: string, n: int }"),
        ("let a1 = [{ n: 1, s: \"a\", }, { n: 2, s: \"b\", }]", "a1", "Array<{ n: number, s: string }>"),
    ];
    for (line, name, want) in cases {
        let src = with_body(&format!("  {line}\n  let _z = {name}\n"));
        assert_eq!(read_ty(&src, name), want, "{line}");
    }
    let at_const = format!("{PRE}const KM = match one() > 0 {{ true => {{ n: I, s: \"a\", }}, false => {{ n: I, s: \"b\", }} }}\n\npub fn f() -> number {{\n  let km = KM\n  return 1\n}}\n");
    assert_eq!(read_ty(&at_const, "KM"), "{ n: int, s: string }");
}

/// Record 259 section 4: the decided binding accepts the writes `tsc`
/// accepts (`j_ok1`, `j_ok4`, `j_ok5`, `j_ok6`), refuses the ones it refuses
/// (`j_bad1`, `j_bad4`), and a declared type still reaches each arm and
/// element (`ctx2`).
#[test]
fn the_joined_binding_is_judged_as_tsc_judges_it() {
    let ok = with_body("  let o = match c { true => { n: I, s: \"a\", }, false => { n: I, s: \"b\", } }\n  mut o.s = \"c\"\n  mut o.n = 2\n  let a = [{ s: \"a\", }, { s: \"b\", }]\n  mut a.push({ s: \"c\", })\n  let r = match c { true => { r: { s: \"a\", }, }, false => { r: { s: \"b\", }, } }\n  mut r.r.s = \"c\"\n  let b = [{ n: 1, s: \"a\", }, { n: 2, s: \"b\", }]\n  mut b.push({ n: 0.5, s: \"c\", })\n  let p: { s: Mode, } = match c { true => { s: \"a\", }, false => { s: \"b\", } }\n");
    assert_eq!(codes(&ok), Vec::<&str>::new(), "{ok}");
    let bad1 = with_body("  let o = match c { true => { n: I, s: \"a\", }, false => { n: I, s: \"b\", } }\n  mut o.s = 1\n");
    assert_eq!(codes(&bad1), vec!["E0204"]);
    let bad4 = with_body("  let a = [{ s: \"a\", }, { s: \"b\", }]\n  mut a.push({ s: 1, })\n");
    assert_eq!(codes(&bad4), vec!["E0211"]);
}

/// Record 259 section 5 (F18) and probe `d2b`: a declared `int` in a field
/// of `match` arms that differ in a string field keeps its type through the
/// join, so `0.5` written into it is refused (D31, exception 2).
#[test]
fn a_declared_int_field_keeps_int_through_a_match_join() {
    let src = with_body("  let o = match c { true => { n: I, s: \"a\", }, false => { n: I, s: \"b\", } }\n  mut o.n = 0.5\n");
    let d = diags(&src);
    assert_eq!(codes(&src), vec!["E0204"], "{d:?}");
    assert!(d[0].2.contains("expected `int`, found `number`"), "{d:?}");
}

/// Record 259 section 4, rule 4: two named unions, two literals a generic
/// call kept, and rows with different fields stay undecided, so nothing is
/// refused through them. Two records a generic call infers from written
/// object literals are no longer kept literals: since 0.1.250 the call widens
/// them (G744), so `g` joins to `{ s: string }`, the type `tsc` gives it.
#[test]
fn other_differences_stay_undecided() {
    let src = with_body("  let mo = match c { true => { m: M, }, false => { m: O, } }\n  mut mo.m = \"x\"\n  let oi = match c { true => { s: id(\"a\"), }, false => { s: id(\"b\"), } }\n  mut oi.s = \"c\"\n  let g = match c { true => id({ s: \"a\", }), false => id({ s: \"b\", }) }\n  mut g.s = \"c\"\n  let d = match c { true => { n: I, }, false => { n: I, t: 2, } }\n  mut d.n = 0.5\n  let _z = [mo, oi, g]\n");
    assert_eq!(codes(&src), Vec::<&str>::new(), "{src}");
    for name in ["mo", "oi"] {
        assert_eq!(read_ty(&src, name), "?", "{name}");
    }
    assert_eq!(read_ty(&src, "g"), "{ s: string }");
}

/// The key rule (D30, D31) reaches through a joined field, a Glyph-only
/// refusal record 259 section 4 names.
#[test]
fn the_key_rule_reaches_through_a_joined_field() {
    let src = format!("{PRE}fn ri() -> Record<int, number> {{\n  return extern_ts(\"({{}})\")\n}}\n\npub fn f(c: bool) -> number {{\n  let o = match c {{ true => {{ k: ri(), s: \"a\", }}, false => {{ k: ri(), s: \"b\", }} }}\n  let w: Record<number, number> = o.k\n  return 1\n}}\n");
    assert_eq!(codes(&src), vec!["E0204"]);
}
