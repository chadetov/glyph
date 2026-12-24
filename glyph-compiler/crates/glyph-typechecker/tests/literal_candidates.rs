//! G744: a fresh literal written inside an object or array literal widens in
//! the type a generic call infers from it, as `tsc` widens the chosen
//! candidate (`getWidenedType`).
//!
//! The literal stays where its contextual type admits literals: a declared
//! result context (G660, G721), through a `match` arm, a block arm, a nested
//! `match` and `??` included, and a type parameter whose bound admits a
//! primitive. A literal a name supplies is not fresh. An `int` keeps its own
//! kind; the integer rule of record 255 is a separate rule.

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
pub type Mode = \"x\" | \"y\"\n\
pub type Lab = { name: Mode, n: number, }\n\n\
fn g<T>(a: T) -> T {\n  return a\n}\n\n\
fn h<T: string>(a: Array<T>) -> Array<T> {\n  return a\n}\n\n";

fn program(body: &str) -> String {
    format!("{HEAD}{body}")
}

#[test]
fn the_hand_program_of_g744_is_accepted() {
    // A false E0204 on 0.1.249: the binding kept `"x"`, so `"y"` was refused.
    let src = program("pub fn f() -> number {\n  let r = g({ name: \"x\", n: 2, })\n  mut r = { name: \"y\", n: 3, }\n  return r.n\n}\n");
    assert_eq!(codes(&src), vec![]);
}

#[test]
fn an_object_literal_candidate_widens_its_strings() {
    let src = program("pub fn f() -> number {\n  let r = g({ name: \"x\", n: 2, })\n  return r.n\n}\n");
    assert_eq!(ty_at(&src, "g({ name: \"x\", n: 2, })"), "{ name: string, n: number }");
}

#[test]
fn an_array_literal_candidate_widens_its_strings() {
    let src = program("pub fn f() -> int {\n  let xs = g([\"x\"])\n  return xs.length\n}\n");
    assert_eq!(ty_at(&src, "g([\"x\"])"), "Array<string>");
}

#[test]
fn a_literal_a_name_supplies_is_not_fresh() {
    let src = program("pub fn f(m: Mode) -> Lab {\n  let l = g({ name: m, n: 2, })\n  return l\n}\n");
    assert_eq!(ty_at(&src, "g({ name: m, n: 2, })"), "{ name: Mode, n: number }");
    assert_eq!(codes(&src), vec![]);
}

#[test]
fn an_int_keeps_its_own_kind() {
    // Record 255's rule makes an integer written inside an array a `number`;
    // G744 adds nothing to it.
    let src = program("pub fn f() -> Array<int> {\n  let xs = g([1, 2])\n  return xs\n}\n");
    assert_eq!(ty_at(&src, "g([1, 2])"), "Array<number>");
}

#[test]
fn a_return_context_keeps_the_literals_in_every_position() {
    // `return`, an annotated `let`, a block arm, a nested `match`, `??` and
    // a lambda's tail each declare the type, and `tsc` accepts each.
    let body = "pub fn p1() -> Lab {\n  return g({ name: \"x\", n: 2, })\n}\n\n\
pub fn p2() -> Lab {\n  let l: Lab = g({ name: \"x\", n: 2, })\n  return l\n}\n\n\
pub fn p3(t: string) -> Lab {\n  return match t {\n    \"a\" => {\n      let k = 1\n      g({ name: \"x\", n: k, })\n    },\n    else => g({ name: \"y\", n: 2, }),\n  }\n}\n\n\
pub fn p4(t: string, u: string) -> Lab {\n  return match t {\n    \"a\" => match u {\n      \"b\" => g({ name: \"x\", n: 2, }),\n      else => g({ name: \"y\", n: 2, }),\n    },\n    else => g({ name: \"y\", n: 2, }),\n  }\n}\n\n\
pub fn p5(o: Nullable<Lab>) -> Lab {\n  return o ?? g({ name: \"x\", n: 2, })\n}\n\n\
pub fn p6() -> fn() -> Lab {\n  return fn() { g({ name: \"x\", n: 2, }) }\n}\n";
    assert_eq!(codes(&program(body)), vec![]);
}

#[test]
fn a_primitive_bound_keeps_the_literals() {
    let src = program("pub fn f() -> Array<\"a\"> {\n  let xs = h([\"a\"])\n  return xs\n}\n");
    assert_eq!(ty_at(&src, "h([\"a\"])"), "Array<\"a\">");
    assert_eq!(codes(&src), vec![]);
}

#[test]
fn a_widened_binding_meets_a_literal_declaration_as_tsc_does() {
    // The unannotated `let` gives the call no context, so the binding widens
    // and the later declaration refuses it (TS2322 in `tsc`).
    let src = program(
        "pub fn f() -> Lab {\n  let l = g({ name: \"x\", n: 2, })\n  return l\n}\n\n\
pub fn k() -> Array<Mode> {\n  let xs = g([\"x\"])\n  return xs\n}\n",
    );
    assert_eq!(codes(&src), vec![("E0204", 16), ("E0204", 21)]);
}
