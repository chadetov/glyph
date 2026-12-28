//! Coverage of nested patterns (G891).
//!
//! A match the checker accepts covers every value at every depth: literals
//! and booleans under a payload, variant heads in a payload, record fields,
//! array lengths and elements, and their combinations. A gap below the top
//! draws the code the top level uses for the same kind of gap, and the
//! message names the path to it and a value no arm takes.

use glyph_resolver::{build_prelude, collect_module_symbols, resolve_module};
use glyph_typechecker::{assign_types, Severity, TypeError};

const PRELUDE: &str = "module m\n\n\
    type Mode = \"r\" | \"w\" | \"x\"\n\
    type Shape = Circle(number) | Square(number) | Empty\n\
    type Reason = Blank | Long(int) | Bad(string)\n\
    type Box = { k: Shape, s: string }\n\
    type Rec = { code: string, n: int }\n\
    type Flag = { on: bool, n: int }\n\n";

fn errors(ty: &str, arms: &str) -> Vec<TypeError> {
    let src = format!("{PRELUDE}pub fn f(v: {ty}) -> int {{\n  return match v {{\n{arms}  }}\n}}\n");
    let m = glyph_parser::parse(&src).expect("parses");
    let syms = collect_module_symbols(&m).expect("collects");
    let prelude = build_prelude();
    let (resolved, re) = resolve_module(&m, syms, &prelude);
    assert!(re.is_empty(), "resolve errors: {re:?}\n{src}");
    let (_tm, te) = assign_types(&m, &resolved, &prelude);
    te.into_iter().filter(|e| e.severity() == Severity::Error).collect()
}

/// The one error a match draws, as `(code, message)`.
fn refused(ty: &str, arms: &str) -> (&'static str, String) {
    let errs = errors(ty, arms);
    assert_eq!(errs.len(), 1, "expected one error over `{ty}`: {errs:?}");
    (errs[0].code(), errs[0].to_string())
}

fn accepted(ty: &str, arms: &str) {
    let errs = errors(ty, arms);
    assert!(errs.is_empty(), "expected no error over `{ty}`: {errs:?}");
}

#[test]
fn a_literal_under_a_payload_needs_a_catch_all() {
    let (code, msg) = refused("Option<string>", "    Some(\"a\") => 0,\n    None => 1,\n");
    assert_eq!(code, "E0218");
    assert_eq!(
        msg,
        "non-exhaustive match on `Option<string>`: the payload of `Some`: no arm takes the other strings; `Some(\"b\")` is not matched"
    );
    accepted("Option<string>", "    Some(\"a\") => 0,\n    Some(_) => 1,\n    None => 2,\n");
    accepted("Option<string>", "    Some(\"a\") => 0,\n    else => 1,\n");
}

#[test]
fn a_number_under_a_payload_names_a_number_no_arm_takes() {
    let (code, msg) = refused("Option<int>", "    Some(0) => 0,\n    Some(1) => 1,\n    None => 2,\n");
    assert_eq!(code, "E0218");
    assert!(msg.ends_with("no arm takes the other numbers; `Some(2)` is not matched"), "{msg}");
}

#[test]
fn a_bool_under_a_payload_needs_both_values() {
    let (code, msg) = refused("Result<bool, string>", "    Ok(true) => 0,\n    Err(_) => 1,\n");
    assert_eq!(code, "E0209");
    assert_eq!(
        msg,
        "non-exhaustive match on `bool`: `false` not covered in the payload of `Ok`; `Ok(false)` is not matched"
    );
    accepted("Result<bool, string>", "    Ok(true) => 0,\n    Ok(false) => 1,\n    Err(_) => 2,\n");
}

#[test]
fn a_variant_head_in_a_payload_needs_the_other_variants() {
    let (code, msg) = refused("Result<int, Reason>", "    Ok(v) => v,\n    Err(Long(n)) => n,\n");
    assert_eq!(code, "E0200");
    assert_eq!(
        msg,
        "non-exhaustive match on `Reason`: missing variants `Blank`, `Bad` in the payload of `Err`; `Err(Blank)` is not matched"
    );
    let errs = errors("Result<int, Reason>", "    Ok(v) => v,\n    Err(Long(n)) => n,\n");
    assert_eq!(
        errs[0].missing_variants(),
        Some(["Blank".to_string(), "Bad".to_string()].as_slice())
    );
    accepted(
        "Result<int, Reason>",
        "    Ok(v) => v,\n    Err(Blank) => 0,\n    Err(Long(n)) => n,\n    Err(Bad(_)) => 1,\n",
    );
}

#[test]
fn a_literal_union_under_a_payload_needs_every_value() {
    let (code, msg) = refused("Option<Mode>", "    Some(\"r\") => 0,\n    Some(\"w\") => 1,\n    None => 2,\n");
    assert_eq!(code, "E0200");
    assert!(msg.ends_with("missing variants \"x\" in the payload of `Some`; `Some(\"x\")` is not matched"), "{msg}");
    accepted(
        "Option<Mode>",
        "    Some(\"r\") => 0,\n    Some(\"w\") => 1,\n    Some(\"x\") => 2,\n    None => 3,\n",
    );
}

#[test]
fn a_field_pattern_needs_the_fields_other_values() {
    let (code, msg) = refused("Option<Rec>", "    Some({ code: \"x\", n }) => n,\n    None => 0,\n");
    assert_eq!(code, "E0218");
    assert_eq!(
        msg,
        "non-exhaustive match on `Option<Rec>`: field `code` of the payload of `Some`: no arm takes the other strings; `Some({ code: \"a\", ... })` is not matched"
    );
    accepted("Option<Rec>", "    Some({ code: \"x\", n }) => n,\n    Some({ code, n }) => 0,\n    None => 1,\n");
}

#[test]
fn field_patterns_are_covered_field_by_field() {
    // Each arm tests a field, and together they take every record.
    accepted(
        "Option<Box>",
        "    Some({ k: Circle(_), s }) => 0,\n    Some({ k: Square(_), s }) => 1,\n    Some({ k: Empty, s: \"a\" }) => 2,\n    Some({ k: Empty, s }) => 3,\n    None => 4,\n",
    );
    accepted("Flag", "    { on: true, n } => n,\n    { on: false, n: _ } => 0,\n");
    let (code, msg) = refused(
        "Option<Box>",
        "    Some({ k: Circle(_), s }) => 0,\n    Some({ k: Empty, s: \"a\" }) => 1,\n    None => 2,\n",
    );
    assert_eq!(code, "E0200");
    assert!(
        msg.ends_with("missing variants `Square` in field `k` of the payload of `Some`; `Some({ k: Square(_), ... })` is not matched"),
        "{msg}"
    );
    let (code, msg) = refused("Flag", "    { on: true, n } => n,\n");
    assert_eq!(code, "E0209");
    assert!(msg.ends_with("`false` not covered in field `on`; `{ on: false, ... }` is not matched"), "{msg}");
}

#[test]
fn an_array_under_a_payload_needs_every_length() {
    let (code, msg) = refused("Option<Array<int>>", "    Some([]) => 0,\n    None => 1,\n");
    assert_eq!(code, "E0208");
    assert_eq!(
        msg,
        "non-exhaustive array match: arrays of length 1 or longer not covered in the payload of `Some`; `Some([_, ...])` is not matched"
    );
}

#[test]
fn array_elements_are_covered_with_the_lengths() {
    accepted(
        "Array<Shape>",
        "    [] => 0,\n    [Circle(_), ...rest] => 1,\n    [Square(_), ...rest] => 2,\n    [Empty, ...rest] => 3,\n",
    );
    let (code, msg) = refused("Array<Shape>", "    [] => 0,\n    [Circle(_), ...rest] => 1,\n");
    assert_eq!(code, "E0200");
    assert!(
        msg.ends_with("missing variants `Square`, `Empty` in element 0; `[Square(_)]` is not matched"),
        "{msg}"
    );
    // A length no arm takes stays the top-level E0208.
    let (code, msg) = refused("Array<Shape>", "    [Circle(_)] => 0,\n    [_, _, ...rest] => 1,\n");
    assert_eq!(code, "E0208");
    assert_eq!(msg, "non-exhaustive array match: the empty array not covered");
}

#[test]
fn a_gap_two_levels_down_names_the_whole_path() {
    let (code, msg) = refused(
        "Option<Option<int>>",
        "    Some(Some(1)) => 0,\n    Some(None) => 1,\n    None => 2,\n",
    );
    assert_eq!(code, "E0218");
    assert!(
        msg.ends_with("the payload of `Some` of the payload of `Some`: no arm takes the other numbers; `Some(Some(0))` is not matched"),
        "{msg}"
    );
    accepted(
        "Option<Option<int>>",
        "    Some(Some(1)) => 0,\n    Some(Some(n)) => n,\n    Some(None) => 1,\n    None => 2,\n",
    );
}

#[test]
fn a_catch_all_at_any_depth_closes_the_cases_below_it() {
    accepted("Option<Box>", "    Some({ k: Circle(1), s: \"a\" }) => 0,\n    Some(_) => 1,\n    None => 2,\n");
    accepted("Result<Shape, string>", "    Ok(Circle(1)) => 0,\n    Err(\"a\") => 1,\n    else => 2,\n");
    accepted("Option<Option<Mode>>", "    Some(Some(\"r\")) => 0,\n    Some(inner) => 1,\n    None => 2,\n");
}

#[test]
fn a_top_level_gap_keeps_its_own_message() {
    let (code, msg) = refused("Option<string>", "    Some(\"a\") => 0,\n");
    assert_eq!(code, "E0200");
    assert_eq!(msg, "non-exhaustive match on `Option`: missing variants `None`");
}
