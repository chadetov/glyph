//! G395 (G373b), record 254: `int` keeps its identity in the checker.
//!
//! `int` is a type of its own (`Primitive::Int`), assignable to and from
//! `number` in every value position (D31). These tests pin the identity and
//! the rules record 254 attaches to it, one release step at a time.

use glyph_resolver::{build_prelude, collect_module_symbols, resolve_module};
use glyph_typechecker::{assign_types, Primitive, Ty, TypeError, TypeMap};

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

/// The type the checker gives the text `needle` on its first occurrence.
fn ty_at(src: &str, needle: &str) -> Ty {
    let (tm, _) = check(src);
    let start = src.find(needle).expect("needle in source") as u32;
    let end = start + needle.len() as u32;
    let found = tm
        .iter()
        .find(|(span, _)| span.start == start && span.end == end)
        .map(|(_, ty)| ty.clone());
    found.expect("a type at the needle")
}

const INT: Ty = Ty::Prim(Primitive::Int);
const NUMBER: Ty = Ty::Prim(Primitive::Number);

/// A written `int` lowers to `int`, not to `number`.
#[test]
fn a_declared_int_is_an_int() {
    let src = "module m\nfn keep(x: int) -> int {\n  return x\n}\npub fn f(a: int) -> int {\n  return keep(a)\n}\n";
    assert_eq!(ty_at(src, "keep(a)"), INT);
}

/// D31: an `int` and a `number` stand for each other in every value position,
/// in both directions (record 254, row 12; arrays, row 13).
#[test]
fn int_and_number_are_assignable_both_ways_in_value_positions() {
    let src = "module m\n\
               fn take_i(x: int) -> int {\n  return x\n}\n\
               fn take_n(x: number) -> number {\n  return x\n}\n\
               pub fn f(a: int, n: number, xs: Array<int>, ys: Array<number>) -> int {\n\
               \x20 let i: int = n\n\
               \x20 let m: number = a\n\
               \x20 let k = take_i(n) + take_n(a)\n\
               \x20 let p: Array<number> = xs\n\
               \x20 let q: Array<int> = ys\n\
               \x20 return n\n\
               }\n";
    assert_eq!(diags(src), vec![]);
}

/// Record 254, row 8d: among a type parameter's candidates an `int` and a
/// `number` join to a `number`, in either order; only `int`s bind `int`.
#[test]
fn int_and_number_candidates_join_to_number_in_either_order() {
    let src = "module m\n\
               fn pair<T>(a: T, b: T) -> T {\n  return a\n}\n\
               pub fn f(a: int, n: number) -> number {\n\
               \x20 let x = pair(n, a)\n\
               \x20 let y = pair(a, n)\n\
               \x20 let z = pair(a, a)\n\
               \x20 let w = pair([a], [n])\n\
               \x20 return x\n\
               }\n";
    assert_eq!(ty_at(src, "pair(n, a)"), NUMBER);
    assert_eq!(ty_at(src, "pair(a, n)"), NUMBER);
    assert_eq!(ty_at(src, "pair(a, a)"), INT);
    let Ty::App { args, .. } = ty_at(src, "pair([a], [n])") else {
        panic!("an array");
    };
    assert_eq!(args, vec![NUMBER]);
}

/// A `match` whose arms give an `int` and a `number` is a `number`.
#[test]
fn an_int_arm_and_a_number_arm_join_to_number() {
    let src = "module m\n\
               pub fn f(a: int, n: number, b: bool) -> number {\n\
               \x20 let x = match b {\n    true => a,\n    false => n,\n  }\n\
               \x20 return x\n\
               }\n";
    let (tm, errs) = check(src);
    assert!(errs.iter().all(|e| matches!(e.code(), "E0107" | "E0112")), "{errs:?}");
    let start = src.find("match b").unwrap() as u32;
    let ty: Vec<Ty> = tm.iter().filter(|(s, _)| s.start == start).map(|(_, t)| t.clone()).collect();
    assert_eq!(ty, vec![NUMBER]);
}

/// Every diagnostic prints `int` where the type is `int` (record 254, row 15).
#[test]
fn diagnostics_print_int() {
    let src = "module m\n\
               pub fn f(a: int, r: Record<int, int>, b: bigint) -> Record<number, string> {\n\
               \x20 let s: string = a\n\
               \x20 let c = b + a\n\
               \x20 return r\n\
               }\n";
    let d = diags(src);
    assert!(d.iter().any(|(c, l, m)| *c == "E0204" && *l == 3 && m.contains("found `int`")), "{d:?}");
    assert!(d.iter().any(|(c, l, m)| *c == "E0258" && *l == 4 && m.contains("a `bigint` and an `int`")), "{d:?}");
    assert!(d.iter().any(|(c, l, m)| *c == "E0204" && *l == 5 && m.contains("found `Record<int, int>`")), "{d:?}");
}

/// The `expected` and `found` of a type-mismatch headline.
fn sides(message: &str) -> Option<(String, String)> {
    let rest = message.split("expected `").nth(1)?;
    let (expected, rest) = rest.split_once("`, found `")?;
    let found = rest.strip_suffix('`').unwrap_or(rest.split('`').next()?);
    Some((expected.to_string(), found.to_string()))
}

/// Programs whose refusals once printed one type on both sides of the
/// headline: a `Record` refused for its key with the found key widened (G750),
/// and `int` printed as `number` (record 254). Grown by each step that adds a
/// refusal of this shape.
const SAME_SIDE_PROGRAMS: &[&str] = &[
    // G750: `keyed("a")` is a `Record<"a", number>`.
    "module m\nimport std/record\n\
     fn keyed<K: string>(k: K) -> Record<K, number> {\n  let r: Record<K, number> = {}\n  return record.set(r, k, 1)\n}\n\
     pub fn f() -> number {\n  let r: Record<string, number> = keyed(\"a\")\n  let q = keyed(\"a\")\n  let w: Record<string, number> = q\n  return 1\n}\n",
    "module m\npub fn f(a: int, r: Record<int, int>) -> Record<number, string> {\n  let b = a\n  return r\n}\n",
];

/// No E0204 or E0211 headline names the same type as expected and found.
#[test]
fn no_mismatch_headline_prints_one_type_twice() {
    for src in SAME_SIDE_PROGRAMS {
        let d = diags(src);
        let mismatches: Vec<_> = d.iter().filter(|(c, _, _)| matches!(*c, "E0204" | "E0211")).collect();
        assert!(!mismatches.is_empty(), "{src}\n{d:?}");
        for (_, line, m) in mismatches {
            let (e, f) = sides(m).unwrap_or_else(|| panic!("no sides in {m}"));
            assert_ne!(e, f, "line {line}: {m}\n{src}");
        }
    }
}

/// G750: the found side keeps its literal key.
#[test]
fn a_record_refused_for_its_key_shows_the_key_it_has() {
    let d = diags(SAME_SIDE_PROGRAMS[0]);
    assert!(
        d.iter().any(|(c, _, m)| *c == "E0204" && m.contains("found `Record<\"a\", number>`")),
        "{d:?}"
    );
}

/// Record 254, rows 6b, 8a and 9a: a literal in D13's integer form is an
/// `int`, `-3` included; one with a fraction or an exponent is a `number`.
#[test]
fn an_integer_form_literal_is_an_int() {
    let src = "module m\n\
               fn keep_n(x: number) -> number {\n  return x\n}\n\
               pub fn f() -> number {\n\
               \x20 return keep_n(3) + keep_n(-3) + keep_n(1_000) + keep_n(3.0) + keep_n(1e3) + keep_n(-0.5)\n\
               }\n";
    assert_eq!(ty_at(src, "keep_n(3)").clone(), NUMBER);
    let start = src.find("keep_n(3)").unwrap() + 7;
    assert_eq!(ty_at(&src[..], &src[start..start + 1]), INT);
    assert_eq!(ty_at(src, "-3"), INT);
    assert_eq!(ty_at(src, "1_000"), INT);
    assert_eq!(ty_at(src, "3.0"), NUMBER);
    assert_eq!(ty_at(src, "1e3"), NUMBER);
    assert_eq!(ty_at(src, "-0.5"), NUMBER);
}

/// Record 254, rows 8a and 8b: the literal widens to `number` where a written
/// string widens to `string` (an unannotated `let`, a generic binding read
/// into one, a lambda's inferred return), and is kept by a `const`.
#[test]
fn an_int_literal_widens_where_a_string_literal_does() {
    let src = "module m\n\
               fn id<T>(x: T) -> T {\n  return x\n}\n\
               fn ap<T>(f: fn() -> T) -> T {\n  return f()\n}\n\
               const N = 3\n\
               pub fn f() -> string {\n\
               \x20 let i = 0\n\
               \x20 mut i = 0.5\n\
               \x20 let a: string = i\n\
               \x20 let b: string = id(-3)\n\
               \x20 let j = id(3)\n\
               \x20 let c: string = j\n\
               \x20 let k = ap(fn() { 3 })\n\
               \x20 let d: string = k\n\
               \x20 let e: string = N\n\
               \x20 let n = N\n\
               \x20 let g: string = n\n\
               \x20 return a\n\
               }\n";
    let d = diags(src);
    let at = |line: usize| d.iter().find(|(_, l, _)| *l == line).map(|(c, _, m)| (*c, m.clone()));
    assert!(d.iter().all(|(_, l, _)| *l != 11), "mut i = 0.5 is accepted: {d:?}");
    for (line, found) in [(12, "number"), (13, "int"), (15, "number"), (17, "number"), (18, "int"), (20, "number")] {
        let (code, m) = at(line).unwrap_or_else(|| panic!("nothing at line {line}: {d:?}"));
        assert_eq!(code, "E0204", "{m}");
        assert!(m.ends_with(&format!("found `{found}`")), "line {line}: {m}");
    }
}

/// Record 254, row 8d: `pair(a, 3)` is an `int`; with a `number` it is a
/// `number` in either order.
#[test]
fn a_literal_joins_with_int_and_number_candidates() {
    let src = "module m\n\
               fn pair<T>(a: T, b: T) -> T {\n  return a\n}\n\
               pub fn f(a: int, n: number) -> number {\n\
               \x20 let s: string = pair(a, 3)\n\
               \x20 let z = pair(3, n)\n\
               \x20 return z\n\
               }\n";
    assert_eq!(ty_at(src, "pair(a, 3)"), INT);
    assert_eq!(ty_at(src, "pair(3, n)"), NUMBER);
}
