//! G850: an argument that gives a type parameter no candidate does not stop
//! G721's widening.
//!
//! `tsc` widens a fresh literal candidate only while `topLevel` holds, and it
//! clears `topLevel` in `inferFromTypes` only when it adds a candidate from a
//! position below the top of the slot. An `any` given for a function type adds
//! none: `inferFromTypes` finds no call signature on `any`, so nothing is
//! inferred from it. With `fn g<T>(p0: fn() -> T, p1: T) -> Array<T>`,
//! `g(loose(), "a")` binds `string[]` in `tsc` 6.0.3, and Glyph now binds
//! `Array<string>` where it bound `Array<"a">`.
//!
//! The six calls below are the ones `tsc` 6.0.3 was asked about, each binding
//! pinned with an exact-identity type.

use glyph_resolver::{build_prelude, collect_module_symbols, resolve_module};
use glyph_typechecker::{assign_types, display_ty, TypeError, TypeMap};

fn check(src: &str) -> (TypeMap, Vec<TypeError>) {
    let m = glyph_parser::parse(src).expect("parse failed");
    let syms = collect_module_symbols(&m).unwrap();
    let prelude = build_prelude();
    let (resolved, _errs) = resolve_module(&m, syms, &prelude);
    assign_types(&m, &resolved, &prelude)
}

/// Each error as `(code, line)`, unused-name warnings left out.
fn codes(src: &str) -> Vec<(&'static str, usize)> {
    check(src)
        .1
        .into_iter()
        .filter(|e| !matches!(e.code(), "E0107" | "E0112"))
        .map(|e| (e.code(), src[..e.span().start as usize].matches('\n').count() + 1))
        .collect()
}

/// The type the checker records for the first occurrence of `needle`.
fn ty_at(src: &str, needle: &str) -> String {
    let (tm, _) = check(src);
    let start = src.find(needle).unwrap_or_else(|| panic!("needle `{needle}` in source")) as u32;
    let end = start + needle.len() as u32;
    let found = tm
        .iter()
        .find(|(span, _)| span.start == start && span.end == end)
        .map(|(_, ty)| display_ty(ty));
    found.unwrap_or_else(|| "?".to_string())
}

const HEAD: &str = "module main\n\n\
type Loose = extern_ts(\"any\")\n\n\
fn loose() -> Loose {\n  return extern_ts(\"1\")\n}\n\n\
fn g<T>(p0: fn() -> T, p1: T) -> Array<T> {\n  return extern_ts(\"undefined as any\")\n}\n\n\
fn k<T>(p0: Array<T>, p1: T) -> Array<T> {\n  return extern_ts(\"undefined as any\")\n}\n\n";

fn program(body: &str) -> String {
    format!("{HEAD}{body}")
}

#[test]
fn the_hand_program_of_g850_is_accepted() {
    // A false E0204 on 0.1.264: the binding kept `"a"`, so `["b"]` was refused.
    let src = program("pub fn site() -> void {\n  let xs = g(loose(), \"a\")\n  mut xs = [\"b\"]\n}\n");
    assert_eq!(codes(&src), vec![]);
}

#[test]
fn an_any_call_in_a_function_slot_gives_no_candidate() {
    // `g(loose(), "a")`: `tsc` binds `string[]`.
    let src = program("pub fn site() -> int {\n  let xs = g(loose(), \"a\")\n  return xs.length\n}\n");
    assert_eq!(ty_at(&src, "g(loose(), \"a\")"), "Array<string>");
}

#[test]
fn an_any_value_in_a_function_slot_gives_no_candidate() {
    // `g(u as any, "a")`: `tsc` binds `string[]`. Glyph spells the `any`
    // value as a parameter of an `extern_ts("any")` type.
    let src = program("pub fn site(v: Loose) -> int {\n  let xs = g(v, \"a\")\n  return xs.length\n}\n");
    assert_eq!(ty_at(&src, "g(v, \"a\")"), "Array<string>");
}

#[test]
fn a_lambda_returning_a_literal_still_binds_string() {
    // `g(() => "b", "a")`: `tsc` binds `string[]` (G845).
    let src = program("pub fn site() -> int {\n  let xs = g(fn() { \"b\" }, \"a\")\n  return xs.length\n}\n");
    assert_eq!(ty_at(&src, "g(fn() { \"b\" }, \"a\")"), "Array<string>");
}

#[test]
fn a_literal_that_is_not_fresh_is_kept() {
    // `g(loose(), "a" as const)`: `tsc` binds `"a"[]`, since the candidate is
    // not fresh. Glyph's literal that is not fresh is an annotated one.
    let src = program("pub fn site() -> int {\n  let a: \"a\" = \"a\"\n  let xs = g(loose(), a)\n  return xs.length\n}\n");
    assert_eq!(ty_at(&src, "g(loose(), a)"), "Array<\"a\">");
}

#[test]
fn an_any_in_an_array_slot_is_left_undecided() {
    // `k(loose(), "a")`: `tsc` 6.0.3 binds `string[]` (an exact-identity type
    // refuses `any[]`). Glyph leaves it undecided under G676, which is
    // allowed; a decided answer would have to be `tsc`'s.
    let src = program("pub fn site() -> int {\n  let xs = k(loose(), \"a\")\n  return xs.length\n}\n");
    let ty = ty_at(&src, "k(loose(), \"a\")");
    assert!(ty == "Array<?>" || ty == "?" || ty == "Array<string>", "{ty}");
    assert_eq!(codes(&src), vec![]);
}

#[test]
fn an_array_candidate_below_the_top_keeps_the_literal_joined() {
    // `k(["b"], "a")`: `tsc` binds `string[]`.
    let src = program("pub fn site() -> int {\n  let xs = k([\"b\"], \"a\")\n  return xs.length\n}\n");
    assert_eq!(ty_at(&src, "k([\"b\"], \"a\")"), "Array<string>");
}
