//! E0275: a `match` arm that can never run, because every value it matches
//! lands on an arm above it (D9). The usefulness matrix that proves coverage
//! (G891) answers it, at every depth. It is a warning, and it names the arm,
//! and the one earlier arm that takes all of its values when one does.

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

#[test]
fn a_whole_payload_arm_hides_a_later_one_for_the_same_variant() {
    assert_eq!(
        warned("Option<number>", "    Some(m) => 0,\n    Some(_) => 1,\n    None => 2,\n"),
        ["the arm `Some(_)` can never run: `Some(m)` above it matches every value it would"]
    );
}

#[test]
fn a_literal_after_the_whole_payload_is_named() {
    assert_eq!(
        warned("Option<Mode>", "    Some(\"w\") => 0,\n    Some(m) => 1,\n    Some(\"x\") => 2,\n    None => 3,\n"),
        ["the arm `Some(\"x\")` can never run: `Some(m)` above it matches every value it would"]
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
fn a_repeated_literal_and_a_repeated_variant_are_named() {
    assert_eq!(
        warned("number", "    1 => 0,\n    1 => 1,\n    else => 2,\n"),
        ["the arm `1` can never run: `1` above it matches every value it would"]
    );
    assert_eq!(
        warned("Shape", "    Empty => 0,\n    Circle(r) => 1,\n    Empty => 2,\n    Square(q) => 3,\n"),
        ["the arm `Empty` can never run: `Empty` above it matches every value it would"]
    );
}

#[test]
fn record_fields_and_array_lengths_are_read() {
    assert_eq!(
        warned(
            "Box",
            "    { k: Circle(_), s: _ } => 0,\n    { k: Circle(1), s: \"a\" } => 1,\n    else => 2,\n"
        ),
        ["the arm `{ k: Circle(1), s: \"a\" }` can never run: `{ k: Circle(_), s: _ }` above it matches every value it would"]
    );
    assert_eq!(
        warned("Array<Mode>", "    [] => 0,\n    [a, ...rest] => 1,\n    [\"r\"] => 2,\n"),
        ["the arm `[\"r\"]` can never run: `[a, ...rest]` above it matches every value it would"]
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
