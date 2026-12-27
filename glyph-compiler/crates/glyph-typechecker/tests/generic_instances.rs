//! G883: two applications of one generic record or union are compared by the
//! declaration's body with each one's arguments put in, so a parameter in a
//! function's parameter position is compared the other way round, one in a
//! field or a return the value's way, and one in both positions both ways.
//! Each refusal here is one `tsc` 6.0.3 makes (TS2322, TS2345) on the
//! emitted TypeScript, and each acceptance one it makes too.

use glyph_resolver::{build_prelude, collect_module_symbols, resolve_module};
use glyph_typechecker::{assign_types, TypeError};

fn check(src: &str) -> Vec<TypeError> {
    let m = glyph_parser::parse(src).expect("parse failed");
    let syms = collect_module_symbols(&m).unwrap();
    let prelude = build_prelude();
    let (resolved, _errs) = resolve_module(&m, syms, &prelude);
    assign_types(&m, &resolved, &prelude).1
}

/// Each error as `(code, line)`, unused-name warnings left out. Lines are
/// 1-based.
fn diags(src: &str) -> Vec<(&'static str, usize)> {
    check(src)
        .into_iter()
        .filter(|e| !matches!(e.code(), "E0107" | "E0112"))
        .map(|e| (e.code(), src[..e.span().start as usize].matches('\n').count() + 1))
        .collect()
}

const PRE: &str = r#"module main

type Status = "a" | "b"

type B = { status: Status }

type K<T> = { key: fn(T) -> string }

type F<T> = { v: T }

type R<T> = { get: fn() -> T }

type I<T> = { f: fn(T) -> T }

type L<T> = { head: T, next: Nullable<L<T>> }

type RL<T> = { f: fn(T) -> void, next: Nullable<RL<T>> }

type P<T> = { n: number }

type U<T> = | Leaf(T) | Sink(fn(T) -> void) | Nil

type C<T> = { key: fn(T) -> string, schema: Schema<T> }

fn put<T>(c: C<T>, items: T) -> void {}

"#;

/// One function returning `value: from` as `to`, after the shared
/// declarations. The `return` is on the last line but one.
fn ret(from: &str, to: &str) -> String {
    format!("{PRE}pub fn f(value: {from}) -> {to} {{\n  return value\n}}\n")
}

fn refused(from: &str, to: &str) {
    let src = ret(from, to);
    let line = src.lines().count() - 1;
    assert_eq!(diags(&src), vec![("E0204", line)], "`{from}` returned as `{to}`");
}

fn accepted(from: &str, to: &str) {
    assert_eq!(diags(&ret(from, to)), vec![], "`{from}` returned as `{to}`");
}

#[test]
fn a_parameter_in_a_function_parameter_is_compared_the_other_way() {
    // The minimal program: TS2322.
    refused("K<B>", "K<{ status: string }>");
    refused("K<Status>", "K<string>");
    // `tsc` accepts the reverse: `B` stands where `{ status: string }` is
    // declared, and the parameter is compared from the declared side.
    accepted("K<{ status: string }>", "K<B>");
    accepted("K<string>", "K<Status>");
}

#[test]
fn a_parameter_in_a_field_or_a_return_is_compared_the_value_way() {
    accepted("F<B>", "F<{ status: string }>");
    refused("F<{ status: string }>", "F<B>");
    accepted("R<B>", "R<{ status: string }>");
    refused("R<string>", "R<Status>");
}

#[test]
fn a_parameter_in_both_positions_is_compared_both_ways() {
    refused("I<B>", "I<{ status: string }>");
    refused("I<{ status: string }>", "I<B>");
    accepted("I<B>", "I<B>");
    // A union's payloads read the same way: `Leaf` holds `T`, `Sink` takes
    // one.
    refused("U<B>", "U<{ status: string }>");
    refused("U<{ status: string }>", "U<B>");
    accepted("U<Status>", "U<Status>");
}

#[test]
fn a_parameter_the_body_never_reads_compares_nothing() {
    accepted("P<string>", "P<number>");
}

#[test]
fn two_declarations_are_still_refused_by_identity() {
    refused("F<string>", "R<string>");
}

#[test]
fn a_recursive_record_terminates_and_finds_a_mismatch_at_depth() {
    accepted("L<B>", "L<{ status: string }>");
    refused("L<{ status: string }>", "L<B>");
    // The parameter sits in a function's parameter one level down the cycle.
    refused("RL<B>", "RL<{ status: string }>");
    accepted("RL<{ status: string }>", "RL<B>");
}

#[test]
fn a_record_that_names_a_larger_application_of_itself_terminates() {
    let src = r#"module main

type E<T> = { v: T, next: Nullable<E<Array<T>>> }

pub fn f(value: E<string>) -> E<number> {
  return value
}

pub fn g(value: E<string>) -> E<string> {
  return value
}
"#;
    assert_eq!(diags(src), vec![("E0204", 6)]);
}

#[test]
fn a_call_that_binds_the_parameter_from_another_argument_is_refused() {
    // `T` is bound to `{ status: string }` from the second argument, as `tsc`
    // binds it, and `D` is then refused against `C<{ status: string }>`
    // (TS2345). With the type argument written, the same. With `"a"`, a
    // value `B` holds, the same too: the literal widens to `string` in the
    // binding, as it does under `tsc`.
    let src = format!(
        "{PRE}const D: C<B> = {{ key: fn(x: B) -> string {{ x.status }}, schema: B.schema, }}\n\n\
         pub fn plain() -> void {{\n  put(D, {{ status: \"b\", }})\n}}\n\n\
         pub fn written() -> void {{\n  put<{{ status: string }}>(D, {{ status: \"b\", }})\n}}\n\n\
         pub fn widened() -> void {{\n  put(D, {{ status: \"a\", }})\n}}\n"
    );
    let n = PRE.lines().count();
    assert_eq!(diags(&src), vec![("E0211", n + 4), ("E0211", n + 8), ("E0211", n + 12)], "{src}");
}
