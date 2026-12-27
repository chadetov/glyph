//! G887: a variant-constructor operand of `==` or `!=` takes the other
//! operand's decided type as its result context (G721, G881).
//!
//! `parse_plan("pro") == Ok("pro")` with `type Plan = "basic" | "pro"` was
//! E0270: the `"pro"` inside `Ok(..)` widened to `string` before the
//! comparison, so the operand read as `Result<string, never>`. `tsc` types
//! the call against the other operand and accepts the `===`. The literal now
//! keeps its literal type where the context admits it, on either side and at
//! any depth. A literal outside the context's set and a kind mismatch stay
//! refused, and two constructor operands give each other nothing.
//!
//! An object- or array-literal operand takes the same context, and keeps
//! its written literals by D30 (an operand is not a binding):
//! `at("BAD") == { code: "BAD", field: nullable.of("f") }` is accepted, and
//! `{ code: "ZZ", .. }` against a `Code` field is E0270, a comparison value
//! equality (D42) never makes true. `tsc` widens that literal and accepts it.

use glyph_resolver::{build_prelude, collect_module_symbols, resolve_module};
use glyph_typechecker::{assign_types, TypeError, TypeMap};

fn check(src: &str) -> (TypeMap, Vec<TypeError>) {
    let m = glyph_parser::parse(src).expect("parse failed");
    let syms = collect_module_symbols(&m).unwrap();
    let prelude = build_prelude();
    let (resolved, _errs) = resolve_module(&m, syms, &prelude);
    assign_types(&m, &resolved, &prelude)
}

/// Each error as `(code, message)`, unused-name warnings left out.
fn diags(src: &str) -> Vec<(&'static str, String)> {
    check(src)
        .1
        .into_iter()
        .filter(|e| !matches!(e.code(), "E0107" | "E0112"))
        .map(|e| (e.code(), e.to_string()))
        .collect()
}

const DECLS: &str = "module m\n\nimport std/nullable\n\n\
type Plan = \"basic\" | \"pro\"\n\
type Pair = { left: Plan, right: Plan }\n\
type Box<T> = Full(T) | Nothing\n\
type Shown = Text(Plan) | Blank\n\
type Body = { code: Plan, field: Nullable<string> }\n\
type Other = { code: Plan, field: Nullable<string> }\n\n\
fn at(c: Plan) -> Body {\n  return { code: c, field: nullable.of(\"f\") }\n}\n\n\
fn parse_plan(s: string) -> Result<Plan, string> {\n  return Err(s)\n}\n\n\
fn pair() -> Result<string, Pair> {\n  return Err({ left: \"basic\", right: \"pro\" })\n}\n\n\
fn nested() -> Option<Result<Plan, string>> {\n  return None\n}\n\n";

fn verdict(cmp: &str) -> Vec<(&'static str, String)> {
    diags(&format!("{DECLS}pub fn f(b: Box<Plan>, t: Shown, xs: Array<Plan>, o: Other) -> bool {{\n  return {cmp}\n}}\n"))
}

#[test]
fn a_literal_the_other_operand_admits_is_kept() {
    for cmp in [
        "parse_plan(\"pro\") == Ok(\"pro\")",
        "Ok(\"pro\") == parse_plan(\"pro\")",
        "parse_plan(\"pro\") != Ok(\"basic\")",
        "pair() == Err({ left: \"basic\", right: \"pro\" })",
        "Err({ left: \"basic\", right: \"pro\" }) == pair()",
        "nested() == Some(Ok(\"pro\"))",
        "Some(Ok(\"pro\")) == nested()",
        "b == Full(\"pro\")",
        "Full(\"basic\") != b",
        "t == Text(\"pro\")",
    ] {
        let d = verdict(cmp);
        assert!(d.is_empty(), "`{cmp}`: {d:?}");
    }
}

#[test]
fn a_literal_outside_the_set_or_another_kind_stays_refused() {
    for cmp in [
        "parse_plan(\"pro\") == Ok(\"zz\")",
        "Ok(\"zz\") == parse_plan(\"pro\")",
        "parse_plan(\"pro\") == Ok(1)",
        "Ok(1) == parse_plan(\"pro\")",
        "pair() == Err({ left: \"basic\", right: \"zz\" })",
        "nested() == Some(Ok(\"zz\"))",
        "b == Full(\"zz\")",
    ] {
        let d = verdict(cmp);
        let codes: Vec<&str> = d.iter().map(|x| x.0).collect();
        assert_eq!(codes, vec!["E0270"], "`{cmp}`: {d:?}");
    }
    // A constructor that is not generic judges its payload itself (E0211).
    let d = verdict("Text(\"zz\") == t");
    assert_eq!(d.iter().map(|x| x.0).collect::<Vec<_>>(), vec!["E0211"], "{d:?}");
    let d = verdict("parse_plan(\"pro\") == Ok(\"zz\")");
    assert!(d[0].1.contains("`Ok(\"zz\")` is a `Result<\"zz\", never>`"), "{d:?}");
}

/// Two constructor operands give each other no context: each is typed on
/// its own, its literals widened, as `tsc` types two such calls.
#[test]
fn two_constructor_operands_give_each_other_nothing() {
    for cmp in ["Ok(\"a\") == Ok(\"b\")", "Some(1) != Some(2)", "Full(\"pro\") == Full(\"zz\")"] {
        let d = verdict(cmp);
        assert!(d.is_empty(), "`{cmp}`: {d:?}");
    }
}

/// The context is read only by `==` and `!=`.
#[test]
fn other_operators_are_unchanged() {
    let d = verdict("parse_plan(\"pro\") == Ok(\"pro\") && b == Full(\"basic\")");
    assert!(d.is_empty(), "{d:?}");
}

#[test]
fn a_literal_operand_takes_the_other_operand_as_context() {
    for cmp in [
        "at(\"basic\") == { code: \"basic\", field: nullable.of(\"f\") }",
        "{ code: \"basic\", field: nullable.of(\"f\") } != at(\"basic\")",
        "at(\"basic\") == { code: \"pro\", field: nullable.none() }",
        "xs == [\"pro\"]",
        "[\"basic\", \"pro\"] == xs",
    ] {
        let d = verdict(cmp);
        assert!(d.is_empty(), "`{cmp}`: {d:?}");
    }
}

/// Class (b): a literal outside the other operand's set is E0270, which
/// `tsc` does not give; a kind mismatch and two declarations (D49) are
/// refused as before.
#[test]
fn a_literal_operand_outside_the_set_or_of_another_kind_is_refused() {
    for cmp in [
        "at(\"basic\") == { code: \"ZZ\", field: nullable.of(\"f\") }",
        "{ code: \"ZZ\", field: nullable.of(\"f\") } == at(\"basic\")",
        "at(\"basic\") == { code: \"basic\", field: 1 }",
        "{ code: \"basic\", field: 1 } == at(\"basic\")",
        "xs == [\"zz\"]",
        "[\"zz\"] != xs",
        "at(\"basic\") == o",
    ] {
        let d = verdict(cmp);
        let codes: Vec<&str> = d.iter().map(|x| x.0).collect();
        assert_eq!(codes, vec!["E0270"], "`{cmp}`: {d:?}");
    }
}

/// Two literal operands give each other nothing.
#[test]
fn two_literal_operands_give_each_other_nothing() {
    for cmp in ["[\"a\"] == [\"b\"]", "{ code: \"a\", } == { code: \"b\", }"] {
        let d = verdict(cmp);
        assert!(d.is_empty(), "`{cmp}`: {d:?}");
    }
}
