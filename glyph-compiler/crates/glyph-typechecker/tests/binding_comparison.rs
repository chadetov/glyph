//! G728: once a call has bound its type parameters, every argument is held to
//! the slot that binding instantiates. A fresh object literal's keys are
//! judged against the instantiated slot (D57), where `tsc` 6.0.3 gives
//! TS2353. A bound is held to every value in a covariant position of its
//! parameter when the call cannot choose a binding, where `tsc` falls back
//! to the bound (TS2322, TS2741, TS2353). Each refusal here is one `tsc`
//! makes on the emitted TypeScript, and each acceptance one it makes too.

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

type Mode = "a" | "b"

type Loose = extern_ts("any")

fn mode_a() -> Mode {
  return "a"
}

fn loose() -> Loose {
  return extern_ts("1")
}

const M: Mode = mode_a()

const S: string = "s"

const N: number = 1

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

// ----- the second half: a bound held to every value -----

#[test]
fn an_element_outside_the_bound_is_refused_when_the_elements_have_no_binding() {
    let src = call("fn g<T: Mode>(a: Array<T>) -> T {\n  return a[0]\n}", "g([M, S])");
    assert_eq!(
        diags(&src),
        vec![("E0211", "argument type mismatch: expected `Mode`, found `string`".to_string())]
    );
    let lit = call("fn g<T: Mode>(a: Array<T>) -> T {\n  return a[0]\n}", "g([M, \"z\"])");
    assert_eq!(
        diags(&lit),
        vec![("E0211", "argument type mismatch: expected `Mode`, found `\"z\"`".to_string())]
    );
}

#[test]
fn a_record_element_missing_a_bound_field_is_refused_and_a_fresh_one_has_its_keys_judged() {
    let src = call(
        "fn g<T: Rec>(a: Array<T>) -> T {\n  return a[0]\n}",
        "g([{ name: \"a\", }, { name: \"b\", n: 1, extra: 2, }])",
    );
    assert_eq!(
        diags(&src),
        vec![
            ("E0211", "argument type mismatch: expected `Rec`, found `{ name: string }`".to_string()),
            ("E0210", "type `Rec` has no field `extra`".to_string()),
        ]
    );
}

/// With no bound nothing limits the binding, and with every element inside
/// the bound `tsc` binds one of them.
#[test]
fn elements_inside_the_bound_or_under_no_bound_are_accepted() {
    for (decl, c) in [
        ("fn g<T>(a: Array<T>) -> T {\n  return a[0]\n}", "g([S, N])"),
        ("fn g<T: Rec>(a: Array<T>) -> T {\n  return a[0]\n}", "g([R, { name: \"a\", n: 1, extra: 2, }])"),
        ("fn g<T: string>(a: Array<T>) -> T {\n  return a[0]\n}", "g([M, S])"),
    ] {
        let src = call(decl, c);
        assert_eq!(diags(&src), vec![], "{c}");
    }
}

/// An `any` among the candidates makes `tsc`'s binding `any`, which every
/// bound admits, so a value Glyph cannot read leaves the bound unjudged.
#[test]
fn an_unread_candidate_leaves_the_bound_unjudged() {
    let src = call("fn g<T: Mode>(a: Array<T>) -> T {\n  return a[0]\n}", "g([M, loose(), \"z\"])");
    assert_eq!(diags(&src), vec![]);
}

/// A callback's parameter is a contravariant candidate, which puts no limit
/// on the binding, so it is not held to the bound by this rule.
#[test]
fn a_contravariant_candidate_is_not_held_to_the_bound_here() {
    let src = call(
        "fn g<T: Mode>(a: Array<T>, f: fn(T) -> void) -> T {\n  return a[0]\n}",
        "g([M, S], fn(x: string) { })",
    );
    assert_eq!(
        diags(&src),
        vec![("E0211", "argument type mismatch: expected `Mode`, found `string`".to_string())]
    );
}

// ----- G902: a contravariant binding the bound refuses falls back to it -----

/// The callback's `string` is the only candidate. The bound refuses it, so
/// `tsc` binds the bound, and `fn(string) -> void` fits `fn(Mode) -> void`
/// because a parameter is compared the other way. The fallback reaches a
/// bound that names another parameter, and a record bound alike.
#[test]
fn a_contravariant_candidate_outside_the_bound_binds_the_bound() {
    for (decl, c) in [
        ("fn g<T: Mode>(a: fn(T) -> void) -> Option<T> {\n  return None\n}", "g(fn(x: string) { })"),
        (
            "fn g<T: Mode, U: T>(a: fn(T) -> void, b: fn(U) -> void) -> Option<U> {\n  return None\n}",
            "g(fn(x: string) { }, fn(y: string) { })",
        ),
        ("fn g<T: Rec>(a: fn(T) -> void) -> Option<T> {\n  return None\n}", "g(fn(x: { name: string }) { })"),
    ] {
        let src = call(decl, c);
        assert_eq!(diags(&src), vec![], "{c}");
    }
}

/// The call's result names the bound, so a value outside it is refused
/// where the result is held, as `tsc` refuses it.
#[test]
fn the_result_of_a_fallen_back_call_holds_the_bound() {
    let src = format!(
        "{PRE}fn g<T: Mode>(a: fn(T) -> void) -> Option<T> {{\n  return None\n}}\n\npub fn site() -> Option<\"a\"> {{\n  return g(fn(x: string) {{ }})\n}}\n"
    );
    assert_eq!(
        diags(&src),
        vec![("E0204", "type mismatch: expected `Option<\"a\">`, found `Option<Mode>`".to_string())]
    );
}

/// A callback whose parameter takes nothing the bound holds is refused
/// against the slot instantiated at the bound (TS2345).
#[test]
fn a_contravariant_candidate_that_fits_nothing_at_the_bound_is_refused() {
    let src = call("fn g<T: Mode>(a: fn(T) -> void) -> Option<T> {\n  return None\n}", "g(fn(x: number) { })");
    assert_eq!(
        diags(&src),
        vec![(
            "E0211",
            "argument type mismatch: expected `fn(Mode) -> void`, found `fn(number) -> void`: parameter 1: the slot passes a `Mode`, which the function's `number` parameter does not take"
                .to_string()
        )]
    );
}

/// With a covariant candidate the callback's parameter does not take, the
/// contravariant one binds first; the bound refuses it, and the covariant
/// choice, which the bound takes, binds instead, as `tsc` picks its
/// fallback before the bound. The callback is refused against `fn("a") ->
/// void` (TS2345), and the result is `Array<"a">`.
#[test]
fn a_refused_contravariant_binding_falls_back_to_the_covariant_choice_first() {
    let src = format!(
        "{PRE}fn g<T: Mode>(p0: fn(T) -> void, p1: Box<T>) -> Array<T> {{\n  return []\n}}\n\npub fn site() -> Array<\"b\"> {{\n  return g(fn(x: bool) {{ }}, {{ v: \"a\", }})\n}}\n"
    );
    let codes: Vec<_> = diags(&src).into_iter().map(|(c, m)| (c, m.split(':').take(2).collect::<Vec<_>>().join(":"))).collect();
    assert_eq!(
        codes,
        vec![
            ("E0211", "argument type mismatch: expected `fn(\"a\") -> void`, found `fn(bool) -> void`".to_string()),
            ("E0204", "type mismatch: expected `Array<\"b\">`, found `Array<\"a\">`".to_string()),
        ]
    );
}

// ----- G905: the covariant preference reads a dependent bound -----

const HEAD905: &str = r#"module main

type Mode = "a" | "b"

type Other = "x" | "y"

fn g<T, U: T>(p0: fn(T) -> void, p1: T, p2: U) -> U {
  return p2
}

fn h<T, U: T>(p1: T, p2: U) -> U {
  return p2
}

"#;

/// `U`'s candidate `Mode` is not an `Other`, so `tsc` does not prefer the
/// covariant `Other` for `T`: the callback's `unknown` binds, and `U =
/// Mode` satisfies it.
#[test]
fn a_dependent_bound_that_refuses_the_covariant_choice_binds_the_contravariant_one() {
    let src = format!("{HEAD905}pub fn site(o: Other, m: Mode) -> Mode {{\n  return g(fn(x: unknown) {{ }}, o, m)\n}}\n");
    assert_eq!(diags(&src), vec![]);
}

/// Without a contravariant candidate there is nothing to fall back to, so
/// `T` binds `Other` and `m` is refused against it, as `tsc` refuses it
/// (TS2345).
#[test]
fn without_a_contravariant_candidate_the_covariant_choice_stands() {
    let src = format!("{HEAD905}pub fn site(o: Other, m: Mode) -> Mode {{\n  return h(o, m)\n}}\n");
    let found: Vec<_> = diags(&src).into_iter().map(|(c, m)| (c, m.split(':').take(2).collect::<Vec<_>>().join(":"))).collect();
    assert_eq!(found[0], ("E0211", "argument type mismatch: expected `Other`, found `Mode`".to_string()));
}

/// Where `U`'s candidate fits the covariant choice, it is preferred as
/// before: `T` binds `Mode`, and the result `"a"` is refused against
/// `Other` (TS2322).
#[test]
fn a_dependent_bound_that_takes_the_covariant_choice_keeps_it() {
    let src = format!("{HEAD905}pub fn site(m: Mode) -> Other {{\n  return g(fn(x: unknown) {{ }}, m, \"a\")\n}}\n");
    let found: Vec<_> = diags(&src).into_iter().map(|(c, _)| c).collect();
    assert_eq!(found, vec!["E0204"]);
}

// ----- G908: a bounded parameter nothing binds takes its bound -----

const HEAD908: &str = r#"module main

type Rec = { name: string, n: number }

type Shape = Circle(number) | Empty

const SEED: string = "q"

type Seed = typeof SEED

const SD: Seed = SEED

fn g1<T, U: T>(p0: T, p1: fn(U) -> void) -> U {
  return extern_ts("p0")
}

fn g2<T: Rec>(p0: fn(T) -> void) -> T {
  return extern_ts("1")
}

fn g3<T>(p0: fn(T) -> void) -> T {
  return extern_ts("1")
}

fn g4<T: unknown, U: T>(p0: fn(T) -> void, p1: U) -> T {
  return extern_ts("1")
}

fn g5<T, U: T>(p0: fn(T) -> void, p1: U) -> U {
  return p1
}

fn g6<T, U: T>(p0: T, p1: U) -> U {
  return p1
}

"#;

fn site908(ret: &str, call: &str) -> String {
    format!("{HEAD908}pub fn site() -> {ret} {{\n  return {call}\n}}\n")
}

fn codes_and_heads(src: &str) -> Vec<(&'static str, String)> {
    diags(src)
        .into_iter()
        .map(|(c, m)| (c, m.split(':').take(2).collect::<Vec<_>>().join(":")))
        .collect()
}

/// An omitted lambda parameter gives `U` no candidate (D55), so `U` binds
/// its bound instantiated with `T`'s `bool`, as `tsc`'s `getInferredType`
/// does with no candidates, and the return is refused (TS2322).
#[test]
fn a_bounded_parameter_nothing_binds_takes_the_instantiated_bound() {
    let src = site908("number", "g1(true, fn(x) { })");
    assert_eq!(codes_and_heads(&src), vec![("E0204", "type mismatch: expected `number`, found `bool`".to_string())]);
}

/// A bound written as a type binds the same way.
#[test]
fn a_bound_written_as_a_type_is_the_binding_when_nothing_binds() {
    let src = site908("string", "g2(fn(x) { })");
    assert_eq!(codes_and_heads(&src), vec![("E0204", "type mismatch: expected `string`, found `Rec`".to_string())]);
}

/// With no bound the parameter stays undecided (G816), and nothing is
/// judged.
#[test]
fn an_unbounded_parameter_nothing_binds_stays_undecided() {
    assert_eq!(diags(&site908("number", "g3(fn(x) { })")), vec![]);
}

/// `T` binds the result context's `Shape`, which its bound takes; `U`,
/// left undecided while `T` was open, is resolved again: its widened
/// `string` falls back to `Shape`, and `"c"` is refused there, as `tsc`
/// refuses it (TS2345).
#[test]
fn a_parameter_bounded_by_a_decided_one_is_resolved_again() {
    let src = site908("Shape", "g4(fn(x) { }, \"c\")");
    assert_eq!(
        codes_and_heads(&src),
        vec![("E0211", "argument type mismatch: expected `Shape`, found `string`".to_string())]
    );
}

/// G909: `T` is open and has no bound, which `tsc` reads as `unknown`, so
/// `U` binds from its own candidate and the return is refused (TS2322).
#[test]
fn a_parameter_bounded_by_an_open_unbounded_one_binds_its_own_candidates() {
    let src = site908("number", "g5(fn(x) { }, [\"a\", \"c\"])");
    assert_eq!(
        codes_and_heads(&src),
        vec![("E0204", "type mismatch: expected `number`, found `Array<string>`".to_string())]
    );
}

/// `T` is open because its argument is a `typeof` type the checker does not
/// read, so `U` stays undecided (G724), and nothing is judged.
#[test]
fn a_parameter_bounded_by_an_opaque_one_stays_undecided() {
    assert_eq!(diags(&site908("string", "g6(SD, 1)")), vec![]);
}
