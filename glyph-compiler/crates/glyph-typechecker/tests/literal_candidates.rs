//! G744: a fresh literal written inside an object or array literal widens in
//! the type a generic call infers from it, as `tsc` widens the chosen
//! candidate (`getWidenedType`).
//!
//! The literal stays where its contextual type admits literals: a declared
//! result context (G660, G721), through a `match` arm, a block arm, a nested
//! `match` and `??` included, and a type parameter whose bound admits a
//! primitive. A literal a name supplies is not fresh. An `int` keeps its own
//! kind; the integer rule of record 255 is a separate rule.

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
pub type Mode = \"x\" | \"y\"\n\
pub type Lab = { name: Mode, n: number, }\n\n\
fn g<T>(a: T) -> T {\n  return a\n}\n\n\
fn h<T: string>(a: Array<T>) -> Array<T> {\n  return a\n}\n\n";

fn program(body: &str) -> String {
    format!("{HEAD}{body}")
}

#[test]
fn the_hand_program_of_g744_is_accepted() {
    // A false E0204 on 0.1.249: the binding kept `"x"`, so `"y"` was refused.
    let src = program("pub fn f() -> number {\n  let r = g({ name: \"x\", n: 2, })\n  mut r = { name: \"y\", n: 3, }\n  return r.n\n}\n");
    assert_eq!(codes(&src), vec![]);
}

#[test]
fn an_object_literal_candidate_widens_its_strings() {
    let src = program("pub fn f() -> number {\n  let r = g({ name: \"x\", n: 2, })\n  return r.n\n}\n");
    assert_eq!(ty_at(&src, "g({ name: \"x\", n: 2, })"), "{ name: string, n: number }");
}

#[test]
fn an_array_literal_candidate_widens_its_strings() {
    let src = program("pub fn f() -> int {\n  let xs = g([\"x\"])\n  return xs.length\n}\n");
    assert_eq!(ty_at(&src, "g([\"x\"])"), "Array<string>");
}

#[test]
fn a_literal_a_name_supplies_is_not_fresh() {
    let src = program("pub fn f(m: Mode) -> Lab {\n  let l = g({ name: m, n: 2, })\n  return l\n}\n");
    assert_eq!(ty_at(&src, "g({ name: m, n: 2, })"), "{ name: Mode, n: number }");
    assert_eq!(codes(&src), vec![]);
}

#[test]
fn an_int_keeps_its_own_kind() {
    // Record 255's rule makes an integer written inside an array a `number`;
    // G744 adds nothing to it.
    let src = program("pub fn f() -> Array<int> {\n  let xs = g([1, 2])\n  return xs\n}\n");
    assert_eq!(ty_at(&src, "g([1, 2])"), "Array<number>");
}

#[test]
fn a_return_context_keeps_the_literals_in_every_position() {
    // `return`, an annotated `let`, a block arm, a nested `match`, `??` and
    // a lambda's tail each declare the type, and `tsc` accepts each.
    let body = "pub fn p1() -> Lab {\n  return g({ name: \"x\", n: 2, })\n}\n\n\
pub fn p2() -> Lab {\n  let l: Lab = g({ name: \"x\", n: 2, })\n  return l\n}\n\n\
pub fn p3(t: string) -> Lab {\n  return match t {\n    \"a\" => {\n      let k = 1\n      g({ name: \"x\", n: k, })\n    },\n    else => g({ name: \"y\", n: 2, }),\n  }\n}\n\n\
pub fn p4(t: string, u: string) -> Lab {\n  return match t {\n    \"a\" => match u {\n      \"b\" => g({ name: \"x\", n: 2, }),\n      else => g({ name: \"y\", n: 2, }),\n    },\n    else => g({ name: \"y\", n: 2, }),\n  }\n}\n\n\
pub fn p5(o: Nullable<Lab>) -> Lab {\n  return o ?? g({ name: \"x\", n: 2, })\n}\n\n\
pub fn p6() -> fn() -> Lab {\n  return fn() { g({ name: \"x\", n: 2, }) }\n}\n";
    assert_eq!(codes(&program(body)), vec![]);
}

#[test]
fn a_primitive_bound_keeps_the_literals() {
    let src = program("pub fn f() -> Array<\"a\"> {\n  let xs = h([\"a\"])\n  return xs\n}\n");
    assert_eq!(ty_at(&src, "h([\"a\"])"), "Array<\"a\">");
    assert_eq!(codes(&src), vec![]);
}

#[test]
fn a_widened_binding_meets_a_literal_declaration_as_tsc_does() {
    // The unannotated `let` gives the call no context, so the binding widens
    // and the later declaration refuses it (TS2322 in `tsc`).
    let src = program(
        "pub fn f() -> Lab {\n  let l = g({ name: \"x\", n: 2, })\n  return l\n}\n\n\
pub fn k() -> Array<Mode> {\n  let xs = g([\"x\"])\n  return xs\n}\n",
    );
    assert_eq!(codes(&src), vec![("E0204", 16), ("E0204", 21)]);
}

// G852: a call inside an array, a record or an `Option` the outer call takes
// reads the slot as the arguments before it have bound it, `tsc`'s outer
// return mapper. A fresh literal before it widens there only when every slot
// before it that names the parameter names it at the top (`topLevel`), and
// the call's own position comes first where it binds anything.

const HEAD852: &str = "module main\n\n\
pub type Mode = \"a\" | \"b\"\n\
pub type Other = \"x\" | \"y\"\n\
pub type All = \"a\" | \"b\" | \"c\" | \"d\" | \"x\" | \"y\"\n\n\
fn mode_a() -> Mode {\n  return \"a\"\n}\n\n\
fn other_x() -> Other {\n  return \"x\"\n}\n\n\
const M: Mode = mode_a()\n\
const O: Other = other_x()\n\n\
fn jn<T>(a: T, b: T) -> T {\n  return a\n}\n\n\
fn id<T>(a: T) -> T {\n  return a\n}\n\n\
fn some2<T>(a: T) -> Option<T> {\n  return Some(a)\n}\n\n\
fn g<T>(p0: T, p1: Array<T>) -> Array<T> {\n  return p1\n}\n\n\
fn g4<T>(p0: T, p1: T) -> Array<T> {\n  return [p0]\n}\n\n\
fn g9<T>(p0: Array<T>, p1: T, p2: Option<T>) -> Array<T> {\n  return p0\n}\n\n\
fn g5<T>(p0: Array<T>, p1: T, p2: Array<T>) -> Array<T> {\n  return p0\n}\n\n\
fn bx<T>(p0: T, p1: { v: T, }) -> Array<T> {\n  return [p0]\n}\n\n\
fn th<T>(p0: T, p1: fn() -> T, p2: Option<T>) -> T {\n  return p0\n}\n\n";

fn program852(body: &str) -> String {
    format!("{HEAD852}{body}")
}

#[test]
fn the_hand_program_of_g852_keeps_the_literal_read_inside_an_array() {
    // `tsc` binds `("c" | Mode | Other)[]` and accepts the declaration; 0.1.256
    // widened `jn`'s `"c"` and refused it with E0204.
    let src = program852("pub fn f() -> Array<All> {\n  let j = g(O, [jn(M, \"c\")])\n  let _k: Array<All> = j\n  return j\n}\n");
    assert_eq!(ty_at(&src, "g(O, [jn(M, \"c\")])"), "Array<Other | Mode | \"c\">");
    assert_eq!(codes(&src), vec![]);
}

#[test]
fn a_record_field_and_a_plain_generic_inside_an_array_read_the_slot_too() {
    let src = program852(
        "pub fn f() -> void {\n  let _a = g(O, [id(\"c\")])\n  let _b = bx(O, { v: jn(M, \"c\"), })\n}\n",
    );
    assert_eq!(ty_at(&src, "g(O, [id(\"c\")])"), "Array<Other | \"c\">");
    assert_eq!(ty_at(&src, "bx(O, { v: jn(M, \"c\"), })"), "Array<Other | Mode | \"c\">");
}

#[test]
fn a_fresh_literal_before_widens_only_when_every_slot_before_is_top_level() {
    // `"c"` alone at the top widens, so `jn`'s `"d"` is fresh and the element
    // widens. Beside `[M]` it stays fresh, `some2`'s parameter keeps it, and
    // the `"d"` is kept: `tsc` binds `("d" | Mode | "c")[]`.
    let src = program852(
        "pub fn f() -> void {\n  let _a = g(\"c\", [jn(M, \"d\")])\n  let _b = g9([M], \"c\", some2(jn(M, \"d\")))\n}\n",
    );
    assert_eq!(ty_at(&src, "g(\"c\", [jn(M, \"d\")])"), "Array<string>");
    assert_eq!(ty_at(&src, "g9([M], \"c\", some2(jn(M, \"d\")))"), "Array<Mode | \"c\" | \"d\">");
}

#[test]
fn every_candidate_at_the_top_is_unchanged() {
    let src = program852("pub fn f() -> void {\n  let _a = g4(O, jn(M, \"c\"))\n  let _b = g4(O, \"c\")\n}\n");
    assert_eq!(ty_at(&src, "g4(O, jn(M, \"c\"))"), "Array<Other | Mode | \"c\">");
    assert_eq!(ty_at(&src, "g4(O, \"c\")"), "Array<string>");
}

#[test]
fn the_position_binds_the_slot_ahead_of_the_arguments_before_it() {
    // Under `-> unknown` the `Option` slot reads `unknown`, so `Some("c")`
    // widens and only the lambda is refused, at the site `tsc` gives TS2345.
    let src = program852("pub fn f() -> unknown {\n  return th(\"a\", fn() { true }, Some(\"c\"))\n}\n");
    let line = HEAD852.matches('\n').count() + 2;
    assert_eq!(codes(&src), vec![("E0211", line)]);
}

#[test]
fn a_call_at_the_top_of_its_return_widens_a_fresh_literal_it_is_given() {
    // `[M]` stops `"c"` widening in `g5`, so `jn` is given `Mode | "c"` with
    // `"c"` still fresh. `jn`'s `T` stands at the top of its return, and
    // `tsc`'s fixed return inference widens it there, so `"d"` stays fresh
    // and the element widens: `string[]`.
    let src = program852("pub fn f() -> void {\n  let _a = g5([M], \"c\", [jn(M, \"d\")])\n}\n");
    assert_eq!(ty_at(&src, "g5([M], \"c\", [jn(M, \"d\")])"), "Array<string>");
}

// G904: a binding the result context gives that the parameter's bound refuses
// gives the bound in its place, as `tsc`'s return mapper reads each parameter
// through `getInferredType`. The field of a literal in a record slot then
// keeps its `"a"`, as it does without the outer call.

const HEAD904: &str = "module main\n\n\
pub type Mode = \"a\" | \"b\"\n\
pub type Box<T> = { v: T }\n\n\
fn g<T: Mode>(p1: Box<T>) -> Array<T> {\n  return []\n}\n\n\
fn takes(x: Array<string>) -> void {\n}\n\n\
fn takes_mode(x: Array<Mode>) -> void {\n}\n\n";

#[test]
fn an_outer_context_the_bound_refuses_keeps_a_field_literal() {
    let src = format!("{HEAD904}pub fn f() -> void {{\n  takes(g({{ v: \"a\", }}))\n  takes_mode(g({{ v: \"b\", }}))\n}}\n");
    assert_eq!(codes(&src), vec![]);
    assert_eq!(ty_at(&src, "g({ v: \"a\", })"), "Array<\"a\">");
}

#[test]
fn a_field_literal_outside_the_bound_is_still_refused() {
    // The bound reads `"c"` against `Mode` with or without the outer call,
    // where `tsc` gives TS2322.
    let src = format!("{HEAD904}pub fn f() -> void {{\n  takes(g({{ v: \"c\", }}))\n}}\n");
    let line = HEAD904.matches('\n').count() + 2;
    assert_eq!(codes(&src), vec![("E0211", line)]);
}

#[test]
fn a_field_literal_widened_under_a_record_bound_binds_the_bound() {
    // The context's `"c"` is refused by `Rec`, so the field reads `Rec` and
    // its `"a"` widens to `string`, which `Rec` refuses too. `T` binds `Rec`,
    // as the same literal at the top would, and as `tsc` falls back to the
    // constraint (TS2345 on `"c"`, TS2322 on the declaration).
    let src = "module main\n\n\
pub type Rec = { name: string, n: number }\n\
pub type Box<T> = { v: T }\n\n\
fn g<T: Rec>(p0: T, p1: Box<T>) -> Array<T> {\n  return []\n}\n\n\
pub fn f() -> void {\n  let _a: Array<\"c\"> = g(\"c\", { v: \"a\", })\n}\n";
    assert_eq!(ty_at(src, "g(\"c\", { v: \"a\", })"), "Array<Rec>");
}

// G904's general form: any literal G744 widens counts as a widened binding,
// as `tsc`'s `getInferredType` reads it, with or without a result context
// the bound refuses. `{ name: "x", n: 2, }` gives `T` the widened `{ name:
// string, n: number }` and `xs` gives `Array<string>`; `Rec` refuses the
// choice, so `T` binds `Rec`, as `tsc` falls back to the constraint.

#[test]
fn a_widened_field_literal_binds_the_bound_without_a_refused_context() {
    let src = "module main\n\n\
pub type Rec = { name: string, n: number }\n\n\
fn g<T: Rec>(p0: T, p1: T) -> T {\n  return p0\n}\n\n\
fn takes(x: Rec) -> void {\n}\n\n\
pub fn f(xs: Array<string>) -> void {\n  takes(g({ name: \"x\", n: 2, }, xs))\n}\n";
    assert_eq!(ty_at(src, "g({ name: \"x\", n: 2, }, xs)"), "Rec");
}

// G906: a lambda's return widens where it is written only when it is one
// literal, as `tsc` widens a unit return type. A literal union arriving
// through the return is not fresh, so `T` keeps it, and the top-level
// candidate is not widened either, since the lambda's slot holds `T` below
// its top.

const HEAD906: &str = "module main\n\n\
type Mode = \"a\" | \"b\"\n\n\
fn jn<T>(a: T, b: T) -> T {\n  return a\n}\n\n\
fn g<T>(p0: T, p1: fn() -> T) -> Array<T> {\n  return [p0]\n}\n\n";

#[test]
fn a_literal_union_returned_by_a_lambda_is_not_widened() {
    let src = format!("{HEAD906}pub fn f(m: Mode) -> void {{\n  let j = g(jn(m, \"c\"), fn() {{ jn(m, \"c\") }})\n  mut j = [\"d\"]\n}}\n");
    assert_eq!(ty_at(&src, "g(jn(m, \"c\"), fn() { jn(m, \"c\") })"), "Array<Mode | \"c\">");
    assert_eq!(codes(&src), vec![("E0204", 15)]);
}

#[test]
fn one_literal_returned_by_a_lambda_still_widens() {
    let src = format!("{HEAD906}pub fn f(m: Mode) -> void {{\n  let j = g(jn(m, \"c\"), fn() {{ \"c\" }})\n  mut j = [\"d\"]\n}}\n");
    assert_eq!(codes(&src), vec![]);
}

// G907: a result context does not keep a literal written inside an array
// under a parameter whose bound is another parameter the context leaves
// open. `tsc`'s return mapper falls back to that parameter, and keeps the
// literal only when its own bound admits a primitive.

#[test]
fn a_bound_left_open_by_the_result_context_widens_an_array_literal() {
    let src = "module main\n\n\
fn g<T, U: T>(p0: Array<T>, p1: Array<U>) -> U {\n  return p1[0]\n}\n\n\
fn g2<T: string, U: T>(p0: Array<T>, p1: Array<U>) -> U {\n  return p1[0]\n}\n\n\
fn g3<U>(p1: Array<U>) -> U {\n  return p1[0]\n}\n\n\
fn takes(x: \"c\") -> void {\n}\n\n\
pub fn site(u: unknown, s: string) -> void {\n  takes(g([u], [\"c\"]))\n  takes(g2([s], [\"c\"]))\n  takes(g3([\"c\"]))\n}\n";
    assert_eq!(codes(src), vec![("E0211", 19)]);
}
