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
