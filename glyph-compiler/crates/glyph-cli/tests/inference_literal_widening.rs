//! G721: a written literal a generic call infers a type parameter from widens
//! the way `tsc` widens it while inferring (record 313b).
//!
//! Through 0.1.248, `fn wrap<T>(a: T) -> Array<T>` bound `T` to `"a"` for
//! `wrap("a")`, so `let xs = wrap("a")` then `mut xs = wrap("b")` was a false
//! E0204, and `const XS = wrap("a")` passed under `-> Array<"a">` where `tsc`
//! refuses it. The rule is `tsc`'s: the parameter does not stand at the top of
//! the return (`T` or `Nullable<T>`; an `async` return is a `Promise<T>`), its
//! base constraint admits no primitive, the type the call's position declares
//! does not keep the literal, and every slot naming it names it at the top.
//! The same top-level test decides where G658's `let` widening applies.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn project(source: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("glyph_g721_{}_{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("create temp project");
    std::fs::write(dir.join("src").join("main.glyph"), source).expect("write module");
    dir
}

fn check(dir: &Path) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .args(["check", "--no-tsc", "--no-test", "src"])
        .output()
        .expect("run glyph");
    (
        out.status.code().unwrap_or(-1),
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
    )
}

const HEAD: &str = r#"module main

type Mode = "a" | "b"

const S: string = "s"

fn wrap<T>(a: T) -> Array<T> {
  return [a]
}

async fn pick<T>(a: T, b: T) -> T {
  return a
}

fn sw<T: string>(a: T) -> Array<T> {
  return [a]
}

fn lam<T>(f: fn() -> T) -> Array<T> {
  return [f()]
}

fn ow<T>(a: T) -> Option<Array<T>> {
  return Some([a])
}

fn nl<T>(a: T) -> Nullable<T> {
  return a
}

fn jn<T>(a: T, b: T) -> T {
  return a
}

fn g4<T, U: T>(p0: T, p1: U) -> Array<U> {
  return [p1]
}

fn first_of<T, U: T>(p0: Array<T>, p1: U) -> T {
  return p0[0]
}

fn take(x: Array<"a">) -> void {
}
"#;

fn program(body: &str) -> String {
    format!("{HEAD}\n{body}\nfn main(argv: Array<string>) -> number {{\n  return 0\n}}\n")
}

fn accepts(body: &str) {
    let (code, out) = check(&project(&program(body)));
    assert_eq!(code, 0, "expected acceptance:\n{body}\n{out}");
}

fn refuses(body: &str, needle: &str) {
    let (code, out) = check(&project(&program(body)));
    assert_eq!(code, 1, "expected a refusal:\n{body}\n{out}");
    assert!(out.contains(needle), "expected `{needle}` in:\n{out}");
}

/// G721's own examples: the `mut` after a `let` over the call is accepted.
#[test]
fn a_literal_inside_the_return_widens_for_a_later_mut() {
    accepts("pub fn f() -> Array<string> {\n  let xs = wrap(\"a\")\n  mut xs = wrap(\"b\")\n  return xs\n}\n");
    accepts(
        "pub async fn f(m: Mode) -> string {\n  let j = await pick(m, \"c\")\n  mut j = \"d\"\n  return j\n}\n",
    );
}

/// Class (a): `tsc` widens the literal, so these are refused as it refuses them.
#[test]
fn a_widened_binding_is_refused_where_tsc_refuses_it() {
    refuses(
        "const XS = wrap(\"a\")\n\npub fn f() -> Array<\"a\"> {\n  return XS\n}\n",
        "expected `Array<\"a\">`, found `Array<string>`",
    );
    refuses(
        "pub async fn f(m: Mode) -> Mode {\n  let j = await pick(m, \"a\")\n  return j\n}\n",
        "expected `Mode`, found `string`",
    );
    refuses(
        "pub fn f() -> Array<\"c\"> {\n  return g4(S, \"c\")\n}\n",
        "expected `Array<\"c\">`, found `Array<string>`",
    );
}

/// A position that declares the type keeps the literal, `tsc`'s return-type
/// inference, through `await` too.
#[test]
fn a_declared_position_keeps_the_literal() {
    accepts("pub fn f() -> Array<\"a\"> {\n  return wrap(\"a\")\n}\n");
    accepts("pub fn f() -> Array<\"a\"> {\n  let y: Array<\"a\"> = wrap(\"a\")\n  return y\n}\n");
    accepts("pub fn f() -> void {\n  take(wrap(\"a\"))\n}\n");
    accepts("pub fn f() -> Array<Array<\"a\">> {\n  return [wrap(\"a\")]\n}\n");
    accepts("pub async fn f(m: Mode) -> Mode {\n  return await pick(m, \"a\")\n}\n");
}

/// An `int` keeps Glyph's own kind, and a `bool` has no literal to widen.
#[test]
fn int_and_bool_keep_their_types() {
    accepts("pub fn f() -> Array<int> {\n  let xs = wrap(3)\n  return xs\n}\n");
    accepts("pub fn f() -> Array<bool> {\n  let xs = wrap(true)\n  mut xs = wrap(false)\n  return xs\n}\n");
}

/// A primitive constraint keeps the literal, and a literal union read
/// through a name is not fresh.
#[test]
fn a_primitive_bound_and_a_named_union_keep_their_literals() {
    accepts("pub fn f() -> Array<\"a\"> {\n  let xs = sw(\"a\")\n  return xs\n}\n");
    accepts("pub fn f(m: Mode) -> Array<Mode> {\n  let xs = wrap(m)\n  return xs\n}\n");
}

/// A nested return (`Option<Array<T>>`) widens like `Array<T>`.
#[test]
fn a_nested_generic_return_widens() {
    accepts(
        "pub fn f() -> Option<Array<string>> {\n  let o = ow(\"a\")\n  mut o = ow(\"b\")\n  return o\n}\n",
    );
    refuses(
        "pub fn f() -> Option<Array<\"a\">> {\n  let o = ow(\"a\")\n  return o\n}\n",
        "expected `Option<Array<\"a\">>`, found `Option<Array<string>>`",
    );
}

/// A lambda returning a literal into `fn() -> T` widens unless the position
/// declares the literal.
#[test]
fn a_lambda_returning_a_literal_widens() {
    refuses(
        "pub fn f() -> Array<\"a\"> {\n  let z = lam(fn() { \"a\" })\n  return z\n}\n",
        "expected `Array<\"a\">`, found `Array<string>`",
    );
    accepts("pub fn f() -> Array<\"a\"> {\n  return lam(fn() { \"a\" })\n}\n");
}

/// A widened binding its bound refuses binds the bound, as `tsc` falls back
/// to the constraint: `U` is `Mode | "c"` here and `"a"` fits it.
#[test]
fn a_bound_the_widened_binding_breaks_is_the_binding() {
    accepts("pub fn f(m: Mode) -> void {\n  let x = first_of([jn(m, \"c\")], \"a\")\n}\n");
}

/// `Nullable<T>` has `T` at its top, so the call keeps the literal and an
/// unannotated `let` widens it (G658's rule through the shared test).
#[test]
fn a_nullable_return_widens_at_an_unannotated_let() {
    accepts(
        "const M: Mode = \"a\"\n\npub fn f() -> Nullable<string> {\n  let j = nl(\"a\")\n  mut j = M\n  mut j = \"z\"\n  return j\n}\n",
    );
    accepts(
        "const K = nl(\"a\")\n\npub fn f() -> Nullable<\"a\"> {\n  let k = K\n  mut k = \"d\"\n  return K\n}\n",
    );
    refuses(
        "pub fn f() -> Nullable<\"a\"> {\n  let j = nl(\"a\")\n  return j\n}\n",
        "expected `Nullable<\"a\">`, found `Nullable<string>`",
    );
}

const OPS: &str = "type Op = \"eq\" | \"ne\"\n\ntype Holder = { ops: Array<Op>, }\n\nfn take_ops(xs: Array<Op>) -> number {\n  return 0\n}\n";

fn accepts_ops(body: &str) {
    accepts(&format!("{OPS}\n{body}"));
}

/// Every arm of a `match`, an expression arm or a block arm's tail, at any
/// depth, stands where the whole `match` does, as a conditional's branches
/// do in `tsc`: each arm keeps its literal under a declared return, an
/// annotated `let`, an argument slot and a `mut` target.
#[test]
fn a_match_arm_keeps_the_literal_its_position_declares() {
    accepts_ops("pub fn f(t: string) -> Array<Op> {\n  return match t {\n    \"=\" => wrap(\"eq\"),\n    else => wrap(\"ne\"),\n  }\n}\n");
    accepts_ops("pub fn f(t: string) -> Array<Op> {\n  let xs: Array<Op> = match t {\n    \"=\" => wrap(\"eq\"),\n    else => wrap(\"ne\"),\n  }\n  return xs\n}\n");
    accepts_ops("pub fn f(t: string) -> Array<Op> {\n  return match t {\n    \"=\" => {\n      wrap(\"eq\")\n    },\n    else => wrap(\"ne\"),\n  }\n}\n");
    accepts_ops("pub fn f(t: string, u: string) -> Array<Op> {\n  return match t {\n    \"=\" => match u {\n      \"a\" => wrap(\"eq\"),\n      else => {\n        wrap(\"ne\")\n      },\n    },\n    else => wrap(\"ne\"),\n  }\n}\n");
    accepts_ops("pub fn f(t: string) -> number {\n  return take_ops(match t {\n    \"=\" => wrap(\"eq\"),\n    else => wrap(\"ne\"),\n  })\n}\n");
    accepts_ops("pub fn f(t: string) -> Array<Op> {\n  let xs: Array<Op> = []\n  mut xs = match t {\n    \"=\" => wrap(\"eq\"),\n    else => wrap(\"ne\"),\n  }\n  return xs\n}\n");
}

/// A record or array written in an arm passes its field or element type on,
/// and a lambda's tail `match` reads the lambda's declared return.
#[test]
fn a_match_arm_passes_the_context_into_what_it_writes() {
    accepts_ops("pub fn f(t: string) -> Holder {\n  return match t {\n    \"=\" => { ops: wrap(\"eq\"), },\n    else => { ops: wrap(\"ne\"), },\n  }\n}\n");
    accepts_ops("pub fn f(t: string) -> Array<Array<Op>> {\n  return match t {\n    \"=\" => [wrap(\"eq\")],\n    else => [],\n  }\n}\n");
    accepts_ops("pub fn f(t: string) -> Array<Op> {\n  let g: fn() -> Array<Op> = fn() {\n    match t {\n      \"=\" => wrap(\"eq\"),\n      else => wrap(\"ne\"),\n    }\n  }\n  return g()\n}\n");
}

/// Both operands of `??` and a parenthesized call stand where the whole
/// value does.
#[test]
fn coalesce_and_parentheses_keep_the_literal() {
    accepts_ops("pub fn f(n: Nullable<Array<Op>>) -> Array<Op> {\n  return n ?? wrap(\"eq\")\n}\n");
    accepts_ops("pub fn f() -> Array<Op> {\n  return (wrap(\"eq\"))\n}\n");
}

/// A component attribute stands where the prop's type is declared.
#[test]
fn a_component_attribute_keeps_the_literal() {
    accepts_ops("component List(props: { ops: Array<Op>, }) {\n  return <span>{props.ops.length}</span>\n}\n\npub component Page(props: { t: string, }) {\n  return <List ops={wrap(\"eq\")} />\n}\n");
}

/// An unannotated `let` over a `match` has no declared type, so its arms widen.
#[test]
fn a_match_under_an_unannotated_let_widens() {
    accepts_ops("pub fn f(t: string) -> Array<string> {\n  let xs = match t {\n    \"=\" => wrap(\"eq\"),\n    else => wrap(\"ne\"),\n  }\n  mut xs = wrap(\"zz\")\n  return xs\n}\n");
}
