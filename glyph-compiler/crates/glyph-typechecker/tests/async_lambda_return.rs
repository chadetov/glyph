//! G661 and G733: what an async lambda with no written return type returns.
//!
//! The lambda's type is `async fn(params) -> R`, where R is built from the
//! values D98 reads for a sync lambda (the tail and every `return` outside a
//! nested lambda), each settled as a `return` in an `async fn` settles (D51):
//! a pending `T` counts as `T`. Nothing returned is `void`. Before this the
//! lambda was `async fn() -> void` whatever it returned, so a value awaited
//! from it was `void` and a declared function type never compared its return.
//!
//! Each `tsc` verdict cited below was checked with `tsc` 6.0.3 on the same
//! program written in TypeScript, the bindings with an exact-identity type.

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

/// Each error's message, unused-name warnings left out.
fn messages(src: &str) -> Vec<String> {
    check(src)
        .1
        .into_iter()
        .filter(|e| !matches!(e.code(), "E0107" | "E0112"))
        .map(|e| e.to_string())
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
type Mode = \"a\" | \"b\"\n\n\
async fn three() -> number {\n  return 3\n}\n\n\
fn ap<T>(p0: async fn() -> T) -> T {\n  return extern_ts(\"undefined as any\")\n}\n\n\
fn g<T>(p0: async fn() -> T, p1: T) -> T {\n  return p1\n}\n\n\
fn u<T, U: T>(p0: async fn() -> T, p1: U) -> T {\n  return p1\n}\n\n\
fn bm<T: Mode>(p0: async fn() -> T) -> T {\n  return extern_ts(\"undefined as any\")\n}\n\n\
fn bs<T: string>(p0: async fn() -> T) -> T {\n  return extern_ts(\"undefined as any\")\n}\n\n\
fn h<T>(p0: fn() -> T, p1: T) -> T {\n  return p1\n}\n\n";

fn program(body: &str) -> String {
    format!("{HEAD}{body}")
}

#[test]
fn the_probe_of_g661_is_refused_naming_the_return() {
    // Full `check` refused this through `tsc` alone (TS2322, "Type '() =>
    // Promise<number>' is not assignable to type '() => Promise<string>'").
    let src = program("pub fn site() -> void {\n  let _h: async fn() -> string = async fn() { 5 }\n}\n");
    assert_eq!(codes(&src), vec![("E0204", 34)]);
    let m = messages(&src);
    assert!(m[0].contains("the function returns an `int`, where the slot declares `string`"), "{m:?}");
}

#[test]
fn a_value_awaited_from_an_async_lambda_is_what_it_returns() {
    // A false E0204 on 0.1.268: `r` was `void`, so `return r` under `->
    // number` was refused. `tsc` types `k` as `() => Promise<number>`.
    let src = program(
        "pub async fn site() -> number {\n  let h = async fn() { 5 }\n  let k = async fn() {\n    let x = await h()\n    x + 1\n  }\n  let r = await k()\n  return r\n}\n",
    );
    assert_eq!(codes(&src), vec![]);
    assert_eq!(ty_at(&src, "async fn() { 5 }"), "async fn() -> number");
    assert_eq!(ty_at(&src, "await k()"), "number");
}

#[test]
fn an_async_lambda_that_returns_nothing_returns_void() {
    // `async () => { }` is `() => Promise<void>` in `tsc`.
    let src = program("pub async fn site() -> void {\n  let e = async fn() { }\n  await e()\n}\n");
    assert_eq!(ty_at(&src, "async fn() { }"), "async fn() -> void");
}

#[test]
fn a_returned_pending_value_settles_to_what_it_produces() {
    // `async () => Promise.resolve(3)` is `() => Promise<number>`: a
    // returned promise is awaited, as `return three()` is in an `async fn`.
    let src = program(
        "pub async fn site() -> number {\n  let p = async fn() { three() }\n  let q = async fn() { return three() }\n  let a = await p()\n  let b = await q()\n  return a + b\n}\n",
    );
    assert_eq!(codes(&src), vec![]);
    assert_eq!(ty_at(&src, "async fn() { three() }"), "async fn() -> number");
    assert_eq!(ty_at(&src, "async fn() { return three() }"), "async fn() -> number");
}

#[test]
fn an_async_slot_binds_the_settled_return() {
    // `g(async () => { return 5; }, ...)` binds `number`; on 0.1.268 the
    // lambda bound `void` and `1` was refused against it.
    let src = program("pub fn site() -> number {\n  let v = g(async fn() { 5 }, 1)\n  return v\n}\n");
    assert_eq!(codes(&src), vec![]);
    let src = program("pub fn site() -> number {\n  return ap(async fn() { three() })\n}\n");
    assert_eq!(codes(&src), vec![]);
}

#[test]
fn a_returned_literal_widens_unless_a_bound_or_declared_return_keeps_it() {
    // `u(async () => "a", m)` binds `string` (G845's rule for a sync
    // lambda), and `U: T` applies to it.
    let src = program("pub fn site(m: Mode) -> string {\n  return u(async fn() { \"a\" }, m)\n}\n");
    assert_eq!(codes(&src), vec![]);
    assert_eq!(ty_at(&src, "u(async fn() { \"a\" }, m)"), "string");
    // A bound that admits a primitive keeps it: `bm` binds `"a"`, `bs` too.
    let src = program("pub fn site() -> void {\n  let a: \"a\" = bm(async fn() { \"a\" })\n  let b: \"a\" = bs(async fn() { \"a\" })\n}\n");
    assert_eq!(codes(&src), vec![]);
    // A declared function type keeps it, and refuses a literal outside it:
    // `tsc` gives TS2322 "Type '\"c\"' is not assignable to type 'Mode'".
    let src = program("pub fn site() -> void {\n  let _h: async fn() -> Mode = async fn() { \"a\" }\n  let _k: async fn() -> Mode = async fn() { \"c\" }\n}\n");
    assert_eq!(codes(&src), vec![("E0204", 35)]);
    // The call's declared result does not keep it, as `tsc` 6.0.3 refuses
    // `const z: Mode = ap(async () => "a")` with `string`, where the sync
    // form binds `"a"`.
    let src = program("pub fn site() -> void {\n  let _z: Mode = ap(async fn() { \"a\" })\n}\n");
    assert_eq!(codes(&src), vec![("E0204", 34)]);
}

#[test]
fn a_bound_naming_another_parameter_applies_to_the_settled_return() {
    // `u(async () => 5, "x")`: `T` is `number`, and `"x"` does not satisfy
    // `U extends T` (TS2345).
    let src = program("pub fn site() -> number {\n  return u(async fn() { 5 }, \"x\")\n}\n");
    assert_eq!(codes(&src), vec![("E0211", 34)]);
}

#[test]
fn an_async_lambda_refused_in_a_sync_slot_gives_no_candidate() {
    // G733: D40's E0211 at the lambda is the one diagnostic. On 0.1.268 the
    // lambda bound `T` as `void` and `1` drew a second E0211 against it.
    let src = program("pub fn site() -> number {\n  return h(async fn() { \"s\" }, 1)\n}\n");
    assert_eq!(codes(&src), vec![("E0211", 34)]);
    let m = messages(&src);
    assert!(m[0].contains("the function is `async` and the slot is not"), "{m:?}");
}

#[test]
fn an_async_lambda_refused_in_a_sync_slot_is_judged_with_no_other_candidate() {
    // With nothing else binding `T`, the slot is still read as returning a
    // value, so D40 still refuses the lambda.
    let src = "module main\n\n\
        fn only<T>(p0: fn() -> T) -> T {\n  return p0()\n}\n\n\
        pub async fn site() -> void {\n  let _x = only(async fn() { 5 })\n}\n";
    assert_eq!(codes(src), vec![("E0211", 8)]);
}

#[test]
fn a_parameter_a_lambda_fixes_is_read_as_its_bound_for_the_kind_rule() {
    // `tsc` fixes `T` to `Rec` when it types `x`, and refuses the async
    // lambda against `() => Rec` (TS2345). D40 refuses it the same way.
    let src = "module main\n\n\
        type Rec = { id: string }\n\n\
        fn g<T: Rec>(p0: fn(T) -> void, p1: fn() -> T) -> T {\n  return p1()\n}\n\n\
        pub async fn site() -> void {\n  let _a = g(fn(x) { }, async fn() { 5 })\n}\n";
    assert_eq!(codes(src), vec![("E0211", 10)]);
    let m = messages(src);
    assert!(m[0].contains("expected `fn() -> Rec`"), "{m:?}");
}

#[test]
fn a_return_an_undecided_argument_leaves_open_is_still_not_judged() {
    // An `any` parameter leaves `T` undecided once the lambda's return and
    // `xs` disagree, so the slot's return is one D40 cannot read, as on
    // 0.1.268. `tsc` accepts the program.
    let src = "module main\n\n\
        type Loose = extern_ts(\"any\")\n\n\
        type Shape = Circle(number) | Empty\n\n\
        fn g<T>(p0: fn() -> T, p1: T, p2: fn(T) -> void) -> T {\n  return p1\n}\n\n\
        pub async fn site(xs: Array<string>) -> void {\n  let _r = g(async fn() { Circle(2) }, xs, fn(x: Loose) { })\n}\n";
    assert_eq!(codes(src), vec![]);
}

#[test]
fn the_value_the_kind_rule_reads_does_not_reach_the_result() {
    // D40 judges the refused lambda against `fn(number) -> number`, reading
    // `U` from the lambda for that judgement only. The call's result does
    // not take it: `U` is the refused lambda's alone, so the result is left
    // undecided, never `Array<number>`.
    let src = "module main\n\n\
        fn m<T, U>(xs: Array<T>, f: fn(T) -> U) -> Array<U> {\n  return extern_ts(\"[]\")\n}\n\n\
        pub async fn site(xs: Array<number>) -> void {\n  let _r = m(xs, async fn(x: number) { 5 })\n}\n";
    assert_eq!(codes(src), vec![("E0211", 8)]);
    let m = messages(src);
    assert!(m[0].contains("expected `fn(number) -> number`"), "{m:?}");
    let got = ty_at(src, "m(xs, async fn(x: number) { 5 })");
    assert!(got == "?" || got.contains('?') || got == "unknown", "{got}");
    // The other arguments bind `T` here (`1`), and the kind rule judges the
    // lambda against `fn() -> int`. The result is the part record 148 erases
    // for a refused argument, so it is undecided; it is never the `string`
    // the lambda returns.
    let src = program("pub fn site() -> number {\n  return h(async fn() { \"s\" }, 1)\n}\n");
    let m = messages(&src);
    assert!(m[0].contains("expected `fn() -> int`"), "{m:?}");
    let got = ty_at(&src, "h(async fn() { \"s\" }, 1)");
    assert_eq!(got, "?");
}

#[test]
fn a_value_settling_into_an_async_void_slot_is_refused() {
    // G878. `tsc` skips a `void` return only for a sync function: `const v:
    // () => Promise<void> = async () => { return 5; }` is TS2322, "Type
    // 'number' is not assignable to type 'void'". A sync lambda keeps the
    // skip, and an async one that returns nothing passes.
    let src = program("pub async fn site() -> void {\n  let v: async fn() -> void = async fn() { 5 }\n  await v()\n}\n");
    assert_eq!(codes(&src), vec![("E0204", 34)]);
    let m = messages(&src);
    assert!(m[0].contains("the slot declares `void`"), "{m:?}");
    let src = program(
        "fn run(f: async fn() -> void) -> void {\n  return\n}\n\npub fn site() -> void {\n  run(async fn() { three() })\n  run(async fn() { })\n}\n",
    );
    assert_eq!(codes(&src).iter().map(|c| c.0).collect::<Vec<_>>(), ["E0211"]);
    let src = program("pub fn site() -> void {\n  let s: fn() -> void = fn() { 5 }\n  s()\n}\n");
    assert_eq!(codes(&src), vec![]);
}

#[test]
fn an_async_lambdas_returned_record_is_held_to_the_excess_key_rule() {
    // G879. D57 is Glyph's own rule (`tsc` 6.0.3 accepts both forms), and it
    // reads an async lambda's returned record as a sync lambda's: the record
    // is the value the lambda settles with.
    let src = "module main\n\ntype Rec = { a: number }\n\n\
fn run(f: async fn() -> Rec) -> void {\n  return\n}\n\n\
pub async fn site() -> number {\n  let f: fn() -> Rec = fn() { { a: 1, extra: 2, } }\n  let g: async fn() -> Rec = async fn() { { a: 1, extra: 2, } }\n  run(async fn() { return { a: 1, more: 3, } })\n  let r = await g()\n  return f().a + r.a\n}\n";
    assert_eq!(codes(src), vec![("E0210", 10), ("E0210", 11), ("E0210", 12)]);
    let ok = "module main\n\ntype Rec = { a: number }\n\n\
pub async fn site() -> number {\n  let g: async fn() -> Rec = async fn() { { a: 1, } }\n  let r = await g()\n  return r.a\n}\n";
    assert_eq!(codes(ok), vec![]);
}

#[test]
fn a_sync_lambda_in_an_async_slot_gives_no_candidate() {
    // G880, G733's other direction. `tsc` 6.0.3 infers nothing from a
    // `number` into `Promise<T>`, binds `T` to `"s"` and gives one TS2345 at
    // the lambda, against `() => Promise<"s">`. D40's E0211 is that one
    // refusal; `"s"` is no longer refused against the lambda's `number`.
    let src = program("pub fn site() -> string {\n  return g(fn() { 5 }, \"s\")\n}\n");
    let m = messages(&src);
    assert_eq!(codes(&src).iter().map(|c| c.0).collect::<Vec<_>>(), ["E0211"], "{m:?}");
    assert!(m[0].contains("expected `async fn() -> \"s\"`, found `fn() -> number`"), "{m:?}");
}
