//! A `match` arm that can never run, because every value it matches lands on
//! an arm above it (D9). The usefulness matrix that proves coverage (G891)
//! answers it, at every depth. An arm one earlier arm covers is E0305, an
//! error naming both arms; one only several earlier arms cover together is
//! E0275, a warning; one after a catch-all stays E0216.

use glyph_resolver::{build_prelude, collect_module_symbols, resolve_module};
use glyph_typechecker::{assign_types, Severity, TypeError};

const PRELUDE: &str = "module m\n\n\
    type Mode = \"r\" | \"w\" | \"x\"\n\
    type Shape = Circle(number) | Square(number) | Empty\n\
    type Box = { k: Shape, s: string }\n\
    type Opt = { label?: string, n: int }\n\n";

fn diagnostics(ty: &str, arms: &str) -> Vec<TypeError> {
    let src = format!("{PRELUDE}pub fn f(v: {ty}) -> int {{\n  return match v {{\n{arms}  }}\n}}\n");
    let m = glyph_parser::parse(&src).expect("parses");
    let syms = collect_module_symbols(&m).expect("collects");
    let prelude = build_prelude();
    let (resolved, re) = resolve_module(&m, syms, &prelude);
    assert!(re.is_empty(), "resolve errors: {re:?}\n{src}");
    let (_tm, te) = assign_types(&m, &resolved, &prelude);
    te
}

/// The E0275 messages a match draws, after checking it draws no error.
fn warned(ty: &str, arms: &str) -> Vec<String> {
    let all = diagnostics(ty, arms);
    let errors: Vec<&TypeError> = all.iter().filter(|e| e.severity() == Severity::Error).collect();
    assert!(errors.is_empty(), "expected no error over `{ty}`: {errors:?}");
    all.iter()
        .filter(|e| e.code() == "E0275")
        .map(|e| {
            assert_eq!(e.severity(), Severity::Warning, "{e:?}");
            e.to_string()
        })
        .collect()
}

/// The E0305 messages a match draws, after checking it draws no other error.
/// The line of the earlier arm is filled in from the source, as the
/// surfaces do.
fn refused(ty: &str, arms: &str) -> Vec<String> {
    let src = format!("{PRELUDE}pub fn f(v: {ty}) -> int {{\n  return match v {{\n{arms}  }}\n}}\n");
    let mut all = diagnostics(ty, arms);
    glyph_typechecker::locate_shadowing_arms(&mut all, &src);
    let others: Vec<&TypeError> =
        all.iter().filter(|e| e.severity() == Severity::Error && e.code() != "E0305").collect();
    assert!(others.is_empty(), "expected no other error over `{ty}`: {others:?}");
    assert!(all.iter().all(|e| e.code() != "E0275"), "a warning beside E0305: {all:?}");
    all.iter().filter(|e| e.code() == "E0305").map(|e| e.to_string()).collect()
}

#[test]
fn a_whole_payload_arm_refuses_a_later_one_for_the_same_variant() {
    assert_eq!(
        refused("Option<number>", "    Some(m) => 0,\n    Some(_) => 1,\n    None => 2,\n"),
        ["the arm `Some(_)` can never be reached: `Some(m)` on line 10 already matches every value it would"]
    );
}

#[test]
fn a_literal_after_the_whole_payload_is_refused() {
    assert_eq!(
        refused("Option<Mode>", "    Some(\"w\") => 0,\n    Some(m) => 1,\n    Some(\"x\") => 2,\n    None => 3,\n"),
        ["the arm `Some(\"x\")` can never be reached: `Some(m)` on line 11 already matches every value it would"]
    );
}

#[test]
fn arms_that_cover_a_payload_together_are_named_as_a_group() {
    assert_eq!(
        warned(
            "Option<Mode>",
            "    Some(\"r\") => 0,\n    Some(\"w\") => 1,\n    Some(\"x\") => 2,\n    Some(_) => 3,\n    None => 4,\n"
        ),
        ["the arm `Some(_)` can never run: the arms above it match every value it would"]
    );
}

#[test]
fn a_catch_all_after_every_variant_is_named() {
    assert_eq!(
        warned("Shape", "    Circle(_) => 0,\n    Square(_) => 1,\n    Empty => 2,\n    else => 3,\n"),
        ["the arm `else` can never run: the arms above it match every value it would"]
    );
}

#[test]
fn a_repeated_literal_and_a_repeated_variant_are_refused() {
    assert_eq!(
        refused("number", "    1 => 0,\n    1 => 1,\n    else => 2,\n"),
        ["the arm `1` can never be reached: `1` on line 10 already matches every value it would"]
    );
    assert_eq!(
        refused("Shape", "    Empty => 0,\n    Circle(r) => 1,\n    Empty => 2,\n    Square(q) => 3,\n"),
        ["the arm `Empty` can never be reached: `Empty` on line 10 already matches every value it would"]
    );
}

#[test]
fn record_fields_and_array_lengths_are_read() {
    assert_eq!(
        refused(
            "Box",
            "    { k: Circle(_), s: _ } => 0,\n    { k: Circle(1), s: \"a\" } => 1,\n    else => 2,\n"
        ),
        ["the arm `{ k: Circle(1), s: \"a\" }` can never be reached: `{ k: Circle(_), s: _ }` on line 10 already matches every value it would"]
    );
    assert_eq!(
        refused("Array<Mode>", "    [] => 0,\n    [a, ...rest] => 1,\n    [\"r\"] => 2,\n"),
        ["the arm `[\"r\"]` can never be reached: `[a, ...rest]` on line 11 already matches every value it would"]
    );
}

#[test]
fn an_arm_some_value_reaches_is_not_named() {
    assert!(warned("Option<Mode>", "    Some(\"r\") => 0,\n    Some(_) => 1,\n    None => 2,\n").is_empty());
    assert!(warned("Array<Mode>", "    [\"r\", ...rest] => 0,\n    [_, \"w\"] => 1,\n    else => 2,\n").is_empty());
    assert!(warned("Box", "    { k: Circle(1), s: _ } => 0,\n    { k: Circle(_), s: \"a\" } => 1,\n    else => 2,\n").is_empty());
}

#[test]
fn a_column_the_checker_does_not_judge_hides_a_dead_arm() {
    // `label` is optional, so its patterns are read as wildcards. The second
    // arm is dead, but saying so would rest on that reading.
    assert!(warned(
        "Opt",
        "    { label: \"a\", n: _ } => 0,\n    { label: \"a\", n: 1 } => 1,\n    else => 2,\n"
    )
    .is_empty());
}

#[test]
fn an_arm_after_a_catch_all_stays_e0216() {
    let all = diagnostics("Option<number>", "    x => 0,\n    Some(_) => 1,\n");
    let codes: Vec<&str> = all.iter().map(|e| e.code()).collect();
    assert_eq!(codes, ["E0216"], "{all:?}");
}

#[test]
fn an_arm_some_value_reaches_is_not_refused() {
    assert!(refused("Option<Mode>", "    Some(\"r\") => 0,\n    Some(_) => 1,\n    None => 2,\n").is_empty());
    assert!(refused("Box", "    { k: Circle(1), s: _ } => 0,\n    { k: Circle(_), s: \"a\" } => 1,\n    else => 2,\n").is_empty());
}

#[test]
fn an_arm_one_earlier_arm_covers_is_refused_beside_others() {
    // `Some("r")` and `Some(m)` both sit above the last `Some` arm, and
    // `Some(m)` covers it alone, so the arm is refused and named after it.
    assert_eq!(
        refused("Option<Mode>", "    Some(\"r\") => 0,\n    Some(m) => 1,\n    Some(_) => 2,\n    None => 3,\n"),
        ["the arm `Some(_)` can never be reached: `Some(m)` on line 11 already matches every value it would"]
    );
}
