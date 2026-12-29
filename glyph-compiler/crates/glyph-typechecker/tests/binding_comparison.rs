//! G728: once a call has bound its type parameters, every argument is held to
//! the slot that binding instantiates. A fresh object literal's keys are
//! judged against the instantiated slot (D57), where `tsc` 6.0.3 gives
//! TS2353. Each refusal here is one `tsc` makes on the emitted TypeScript,
//! and each acceptance one it makes too.

use glyph_resolver::{build_prelude, collect_module_symbols, resolve_module};
use glyph_typechecker::{assign_types, TypeError};

fn check(src: &str) -> Vec<TypeError> {
    let m = glyph_parser::parse(src).expect("parse failed");
    let syms = collect_module_symbols(&m).unwrap();
    let prelude = build_prelude();
    let (resolved, _errs) = resolve_module(&m, syms, &prelude);
    assign_types(&m, &resolved, &prelude).1
}

/// Each error as `(code, message)`, unused-name warnings left out.
fn diags(src: &str) -> Vec<(&'static str, String)> {
    check(src)
        .into_iter()
        .filter(|e| !matches!(e.code(), "E0107" | "E0112"))
        .map(|e| (e.code(), e.to_string()))
        .collect()
}

const PRE: &str = r#"module main

type Rec = { name: string, n: number }

type Box<T> = { v: T }

const R: Rec = { name: "r", n: 1, }

"#;

/// One generic function `g` and one call of it, after the shared
/// declarations.
fn call(decl: &str, call: &str) -> String {
    format!("{PRE}{decl}\n\npub fn site() -> void {{\n  let x = {call}\n  let y = x\n  keep(y)\n}}\n\nfn keep(z: unknown) -> void {{\n}}\n")
}

fn extra_in_rec() -> Vec<(&'static str, String)> {
    vec![("E0210", "type `Rec` has no field `extra`".to_string())]
}

#[test]
fn a_literal_beside_the_argument_that_bound_t_is_judged_for_excess_keys() {
    let src = call(
        "fn g<T>(a: T, b: T) -> T {\n  return a\n}",
        "g(R, { name: \"a\", n: 1, extra: 2, })",
    );
    assert_eq!(diags(&src), extra_in_rec());
}

#[test]
fn a_literal_bound_first_is_judged_against_the_binding_the_call_settles() {
    let src = call(
        "fn g<T>(a: Array<T>, b: T) -> T {\n  return b\n}",
        "g([R], { name: \"a\", n: 1, extra: 2, })",
    );
    assert_eq!(diags(&src), extra_in_rec());
}

#[test]
fn an_array_element_and_a_record_field_are_judged_in_the_instantiated_slot() {
    let element = call(
        "fn g<T>(a: T, b: Array<T>) -> T {\n  return a\n}",
        "g(R, [{ name: \"a\", n: 1, extra: 2, }])",
    );
    assert_eq!(diags(&element), extra_in_rec());
    let field = call(
        "fn g<T>(a: T, b: Box<T>) -> T {\n  return a\n}",
        "g(R, { v: { name: \"a\", n: 1, extra: 2, }, })",
    );
    assert_eq!(diags(&field), extra_in_rec());
}

#[test]
fn a_bounded_parameter_bound_by_another_argument_is_judged_too() {
    let src = call(
        "fn g<T: Rec>(a: T, b: T) -> T {\n  return a\n}",
        "g(R, { name: \"a\", n: 1, extra: 2, })",
    );
    assert_eq!(diags(&src), extra_in_rec());
}

/// `tsc` binds `T` to the literal's own type there, so every key is declared.
#[test]
fn a_literal_that_binds_t_by_itself_keeps_its_keys() {
    for (decl, c) in [
        ("fn g<T: Rec>(a: T) -> T {\n  return a\n}", "g({ name: \"a\", n: 1, extra: 2, })"),
        ("fn g<T>(a: Array<T>) -> T {\n  return a[0]\n}", "g([{ name: \"a\", n: 1, extra: 2, }])"),
        ("fn g<T>(a: Box<T>) -> T {\n  return a.v\n}", "g({ v: { name: \"a\", n: 1, extra: 2, }, })"),
    ] {
        let src = call(decl, c);
        assert_eq!(diags(&src), vec![], "{c}");
    }
}

/// A value a call builds and a lambda's return are not fresh where `tsc`
/// compares them, and it accepts both.
#[test]
fn a_payload_and_a_lambda_return_are_not_judged_against_the_binding() {
    for (decl, c) in [
        ("fn g<T>(a: T, b: Option<T>) -> T {\n  return a\n}", "g(R, Some({ name: \"a\", n: 1, extra: 2, }))"),
        ("fn g<T>(a: T, b: fn() -> T) -> T {\n  return a\n}", "g(R, fn() { return { name: \"a\", n: 1, extra: 2, } })"),
    ] {
        let src = call(decl, c);
        assert_eq!(diags(&src), vec![], "{c}");
    }
}

/// `U: T` with the literal given to `U`: `U` binds the literal's own type,
/// which satisfies its bound, and `tsc` accepts it.
#[test]
fn a_parameter_bounded_by_another_binds_the_literal_itself() {
    let src = call(
        "fn g<T, U: T>(a: T, b: U) -> T {\n  return a\n}",
        "g(R, { name: \"a\", n: 1, extra: 2, })",
    );
    assert_eq!(diags(&src), vec![]);
}
