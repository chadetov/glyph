//! G764: a named function passed to a per-element built-in `Array<T>` method
//! is compared with the slot TypeScript declares, `(value: T, index: number,
//! array: T[]) => U`, parameter by parameter and by arity, as
//! `array.map(xs, f)` compares it. Each refusal here is one `tsc` makes on
//! the emitted TypeScript (TS2345, TS2769), and each acceptance one it makes
//! too.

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

const PRE: &str = "module main\n\n\
    fn width(n: number, m: string) -> number {\n  return n\n}\n\n\
    fn show(s: string) {\n  return\n}\n\n\
    fn four(a: number, b: number, c: Array<number>, d: number) -> bool {\n  return true\n}\n\n\
    fn named(s: string) -> bool {\n  return true\n}\n\n\
    fn double(n: number) -> number {\n  return n * 2\n}\n\n\
    fn at(n: number, i: number) -> number {\n  return n + i\n}\n\n\
    fn count(n: number) -> number {\n  return n\n}\n\n\
    fn id<T>(x: T) -> T {\n  return x\n}\n\n\
    fn none() -> number {\n  return 1\n}\n\n";

fn body(stmt: &str) -> String {
    format!("{PRE}pub fn probe(xs: Array<number>) -> number {{\n  {stmt}\n  return 0\n}}\n")
}

#[test]
fn a_named_callback_that_does_not_take_the_slot_is_refused() {
    for (stmt, why) in [
        ("let _a = xs.map(width)", "parameter 2: the slot passes a `number`"),
        ("xs.forEach(show)", "parameter 1: the slot passes a `number`"),
        ("let _c = xs.filter(four)", "the function takes 4 parameters and the slot passes 3"),
        ("let _d = xs.some(named)", "parameter 1"),
        ("let _e = xs.findIndex(named)", "parameter 1"),
    ] {
        let found = diags(&body(stmt));
        assert_eq!(found.len(), 1, "{stmt}: {found:?}");
        assert_eq!(found[0].0, "E0211", "{stmt}: {found:?}");
        assert!(found[0].1.contains(why), "{stmt}: {found:?}");
    }
}

#[test]
fn a_named_callback_that_takes_the_slot_is_accepted() {
    for stmt in [
        "let _a = xs.map(double)",
        "let _b = xs.map(at)",
        "let _c = xs.filter(count)",
        "let _d = xs.map(id)",
        "let _e = xs.map(none)",
        "let _g = xs.map(fn(x) { x + 1 })",
    ] {
        assert_eq!(diags(&body(stmt)), vec![], "{stmt}");
    }
}
