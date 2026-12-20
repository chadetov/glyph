//! G723 and G382, record 259: every arithmetic, bitwise and shift operator's
//! result has a type. The rule is record 259's section 2.2; these tests pin
//! it one release step at a time, with section 2.3's widening of a result
//! whose operands are all written.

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
    found.unwrap_or(Ty::Unknown)
}

const STRING: Ty = Ty::Prim(Primitive::String);

fn codes(src: &str) -> Vec<&'static str> {
    diags(src).iter().map(|(c, _, _)| *c).collect()
}

/// Record 259, row 8: `+` with a string operand is a `string`, whatever the
/// other operand is, and never a literal: `"x" + "y"` is a `string`.
#[test]
fn plus_with_a_string_operand_is_a_string() {
    let src = "module m\ntype Mode = \"p\" | \"q\"\n\
               pub fn f(s: string, n: number, a: int, m: Mode, b: bool) -> number {\n\
               \x20 let s1 = s + n\n  let s2 = a + s\n  let s3 = m + m\n  let s4 = \"x\" + \"y\"\n  let s5 = s + b\n\
               \x20 return 1\n}\n";
    for needle in ["s + n", "a + s", "m + m", "\"x\" + \"y\"", "s + b"] {
        assert_eq!(ty_at(src, needle), STRING, "{needle}");
    }
}

/// Probe P8 (`strplus`): each `string` result is refused where a `number` or
/// a literal set is declared, as `tsc` refuses it (TS2322).
#[test]
fn a_string_plus_result_is_refused_where_a_number_or_literal_set_is_declared() {
    let src = "module main\n\ntype Mode = \"p\" | \"q\"\n\n\
               pub fn f(s: string, n: number, a: int, m: Mode) -> number {\n\
               \x20 let s2 = s + n\n  let k: number = s2\n  let mm = m + m\n  let x: Mode = mm\n\
               \x20 let lit = \"p\" + \"\"\n  let y: Mode = lit\n  return k\n}\n";
    let d = diags(src);
    assert_eq!(d.iter().map(|(c, l, _)| (*c, *l)).collect::<Vec<_>>(), vec![("E0204", 7), ("E0204", 9), ("E0204", 11)], "{d:?}");
    assert!(d.iter().all(|(_, _, m)| m.contains("found `string`")), "{d:?}");
}

/// Probe P9, the G382 catch case: `return input + 1` on a string, under
/// `-> number`.
#[test]
fn string_plus_number_returned_as_a_number_is_refused() {
    let src = "module main\n\nfn with_tax(input: string) -> number {\n  return input + 1\n}\n";
    let d = diags(src);
    assert_eq!(codes(src), vec!["E0204"], "{d:?}");
    assert!(d[0].2.contains("expected `number`, found `string`"), "{d:?}");
}

/// Record 259, rows 9 and 10: a string beside a value with no text form is
/// still E0237 (D54), and the result is a `string`, which JavaScript gives;
/// beside an undecided value it is a `string` too.
#[test]
fn a_string_beside_anything_is_a_string() {
    let src = "module m\ntype Loose = extern_ts(\"any\")\nfn loose() -> Loose {\n  return extern_ts(\"1\")\n}\n\
               pub fn f(s: string, u: unknown, xs: Array<number>) -> number {\n\
               \x20 let a = s + u\n  let b = xs + s\n  let c = s + loose()\n  return 1\n}\n";
    assert_eq!(ty_at(src, "s + u"), STRING);
    assert_eq!(ty_at(src, "xs + s"), STRING);
    assert_eq!(ty_at(src, "s + loose()"), STRING);
    assert_eq!(codes(src), vec!["E0237", "E0237"]);
}

/// A string bound and a second name for a literal set are read through.
#[test]
fn a_string_bound_and_an_alias_are_strings() {
    let src = "module m\ntype Name = string\n\
               fn g<T: string>(a: T, b: Name) -> string {\n  let r = a + 1\n  let q = b + 2\n  return r + q\n}\n";
    assert_eq!(ty_at(src, "a + 1"), STRING);
    assert_eq!(ty_at(src, "b + 2"), STRING);
    assert_eq!(codes(src), Vec::<&str>::new());
}

/// A `bigint` and a string give a `string`, as in JavaScript (`1n + "a"` is
/// `"1a"`), and two bigints are still D38's `bigint`.
#[test]
fn a_bigint_beside_a_string_is_a_string() {
    let src = "module m\npub fn f(b: bigint, s: string) -> string {\n  let r = b + s\n  let q = b + b\n  return r\n}\n";
    assert_eq!(ty_at(src, "b + s"), STRING);
    assert_eq!(ty_at(src, "b + b"), Ty::Prim(Primitive::BigInt));
}
