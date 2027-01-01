//! G723 and G382, record 259: every arithmetic, bitwise and shift operator's
//! result has a type. The rule is record 259's section 2.2; these tests pin
//! it one release step at a time, with section 2.3's widening of a result
//! whose operands are all written.

use glyph_resolver::{build_prelude, collect_module_symbols, resolve_module};
use glyph_typechecker::{assign_types, Primitive, Ty, TypeError, TypeMap};

fn check(src: &str) -> (TypeMap, Vec<TypeError>) {
    let m = glyph_parser::parse(src).expect("parse failed");
    let syms = collect_module_symbols(&m).unwrap();
    let prelude = build_prelude();
    let (resolved, _errs) = resolve_module(&m, syms, &prelude);
    assign_types(&m, &resolved, &prelude)
}

/// Each error as `(code, line, message)`, unused-name warnings left out.
/// Lines are 1-based.
fn diags(src: &str) -> Vec<(&'static str, usize, String)> {
    check(src)
        .1
        .into_iter()
        .filter(|e| !matches!(e.code(), "E0107" | "E0112"))
        .map(|e| {
            let line = src[..e.span().start as usize].matches('\n').count() + 1;
            (e.code(), line, e.to_string())
        })
        .collect()
}

/// The type the checker gives the text `needle` on its first occurrence.
fn ty_at(src: &str, needle: &str) -> Ty {
    let (tm, _) = check(src);
    let start = src.find(needle).expect("needle in source") as u32;
    let end = start + needle.len() as u32;
    let found = tm
        .iter()
        .find(|(span, _)| span.start == start && span.end == end)
        .map(|(_, ty)| ty.clone());
    found.unwrap_or(Ty::Unknown)
}

const STRING: Ty = Ty::Prim(Primitive::String);

fn codes(src: &str) -> Vec<&'static str> {
    diags(src).iter().map(|(c, _, _)| *c).collect()
}

/// Record 259, row 8: `+` with a string operand is a `string`, whatever the
/// other operand is, and never a literal: `"x" + "y"` is a `string`.
#[test]
fn plus_with_a_string_operand_is_a_string() {
    let src = "module m\ntype Mode = \"p\" | \"q\"\n\
               pub fn f(s: string, n: number, a: int, m: Mode, b: bool) -> number {\n\
               \x20 let s1 = s + n\n  let s2 = a + s\n  let s3 = m + m\n  let s4 = \"x\" + \"y\"\n  let s5 = s + b\n\
               \x20 return 1\n}\n";
    for needle in ["s + n", "a + s", "m + m", "\"x\" + \"y\"", "s + b"] {
        assert_eq!(ty_at(src, needle), STRING, "{needle}");
    }
}

/// Probe P8 (`strplus`): each `string` result is refused where a `number` or
/// a literal set is declared, as `tsc` refuses it (TS2322).
#[test]
fn a_string_plus_result_is_refused_where_a_number_or_literal_set_is_declared() {
    let src = "module main\n\ntype Mode = \"p\" | \"q\"\n\n\
               pub fn f(s: string, n: number, a: int, m: Mode) -> number {\n\
               \x20 let s2 = s + n\n  let k: number = s2\n  let mm = m + m\n  let x: Mode = mm\n\
               \x20 let lit = \"p\" + \"\"\n  let y: Mode = lit\n  return k\n}\n";
    let d = diags(src);
    assert_eq!(d.iter().map(|(c, l, _)| (*c, *l)).collect::<Vec<_>>(), vec![("E0204", 7), ("E0204", 9), ("E0204", 11)], "{d:?}");
    assert!(d.iter().all(|(_, _, m)| m.contains("found `string`")), "{d:?}");
}

/// Probe P9, the G382 catch case: `return input + 1` on a string, under
/// `-> number`.
#[test]
fn string_plus_number_returned_as_a_number_is_refused() {
    let src = "module main\n\nfn with_tax(input: string) -> number {\n  return input + 1\n}\n";
    let d = diags(src);
    assert_eq!(codes(src), vec!["E0204"], "{d:?}");
    assert!(d[0].2.contains("expected `number`, found `string`"), "{d:?}");
}

/// Record 259, rows 9 and 10: a string beside a value with no text form is
/// still E0237 (D54), and the result is a `string`, which JavaScript gives;
/// beside an undecided value it is a `string` too.
#[test]
fn a_string_beside_anything_is_a_string() {
    let src = "module m\ntype Loose = extern_ts(\"any\")\nfn loose() -> Loose {\n  return extern_ts(\"1\")\n}\n\
               pub fn f(s: string, u: unknown, xs: Array<number>) -> number {\n\
               \x20 let a = s + u\n  let b = xs + s\n  let c = s + loose()\n  return 1\n}\n";
    assert_eq!(ty_at(src, "s + u"), STRING);
    assert_eq!(ty_at(src, "xs + s"), STRING);
    assert_eq!(ty_at(src, "s + loose()"), STRING);
    assert_eq!(codes(src), vec!["E0237", "E0237"]);
}

/// A string bound and a second name for a literal set are read through.
#[test]
fn a_string_bound_and_an_alias_are_strings() {
    let src = "module m\ntype Name = string\n\
               fn g<T: string>(a: T, b: Name) -> string {\n  let r = a + 1\n  let q = b + 2\n  return r + q\n}\n";
    assert_eq!(ty_at(src, "a + 1"), STRING);
    assert_eq!(ty_at(src, "b + 2"), STRING);
    assert_eq!(codes(src), Vec::<&str>::new());
}

/// A `bigint` and a string give a `string`, as in JavaScript (`1n + "a"` is
/// `"1a"`), and two bigints are still D38's `bigint`.
#[test]
fn a_bigint_beside_a_string_is_a_string() {
    let src = "module m\npub fn f(b: bigint, s: string) -> string {\n  let r = b + s\n  let q = b + b\n  return r\n}\n";
    assert_eq!(ty_at(src, "b + s"), STRING);
    assert_eq!(ty_at(src, "b + b"), Ty::Prim(Primitive::BigInt));
}

const NUMBER: Ty = Ty::Prim(Primitive::Number);

/// Record 259, rows 2, 5 and 12: `/` on two `int`s, any operator with a
/// `number` operand, and an operator with an operand that cannot be a
/// `bigint` give a `number`.
#[test]
fn number_results() {
    let src = "module m\ntype Loose = extern_ts(\"any\")\nfn loose() -> Loose {\n  return extern_ts(\"1\")\n}\n\
               pub fn f(a: int, b: int, x: number, s: string, t: bool, u: unknown) -> number {\n\
               \x20 let r1 = a / b\n  let r2 = x * 2\n  let r3 = a - x\n  let r4 = -x\n  let r5 = x | 0\n\
               \x20 let r6 = t * a\n  let r7 = u - a\n  let r8 = loose() * 2\n  let r9 = x + a\n  return 1\n}\n";
    for needle in ["a / b", "x * 2", "a - x", "-x", "x | 0", "t * a", "u - a", "loose() * 2", "x + a"] {
        assert_eq!(ty_at(src, needle), NUMBER, "{needle}");
    }
}

const INT: Ty = Ty::Prim(Primitive::Int);

/// Record 259, rows 1, 3, 6 and 19: two `int` operands give an `int` under
/// every operator but `/`, so does unary `-` and `~` on an `int`, and a
/// bound or an alias is read through to its base.
#[test]
fn int_results() {
    let src = "module m\ntype Cents = int\n\
               pub fn f(a: int, b: int, c: Cents) -> number {\n\
               \x20 let r1 = a + b\n  let r2 = a - b\n  let r3 = a * b\n  let r4 = a % b\n  let r5 = -a\n\
               \x20 let r6 = a | b\n  let r7 = ~a\n  let r8 = a << b\n  let r9 = c * c\n  return 1\n}\n\
               fn g<T: int>(p: T, q: T) -> number {\n  let r = p + q\n  return 1\n}\n";
    for needle in ["a + b", "a - b", "a * b", "a % b", "-a", "a | b", "~a", "a << b", "c * c", "p + q"] {
        assert_eq!(ty_at(src, needle), INT, "{needle}");
    }
}

/// Record 259, rows 1 to 6 and 15: the C3 probes. `int` results are refused
/// at a `string`, a member a number does not have is E0210, and a `bigint`
/// beside an `int` result is E0258.
#[test]
fn int_results_meet_existing_rules() {
    let intadd = "module main\n\npub fn f(a: int, b: int) -> string {\n  let r = a + b\n  let s: string = r\n  return s\n}\n";
    let d = diags(intadd);
    assert_eq!(codes(intadd), vec!["E0204"], "{d:?}");
    assert!(d[0].2.contains("found `int`"), "{d:?}");
    let member = "module main\n\npub fn f(a: int, b: int) -> string {\n  let t = (a + b).toFixed(2)\n  let u = (a + b).foo\n  return t\n}\n";
    let d = diags(member);
    assert_eq!(d.iter().map(|(c, l, _)| (*c, *l)).collect::<Vec<_>>(), vec![("E0210", 5)], "{d:?}");
    let e258a = "module main\n\npub fn f(a: int, bi: bigint) -> bigint {\n  let r = bi * (a + 1)\n  return r\n}\n";
    assert_eq!(codes(e258a), vec!["E0258"]);
}

/// Record 259, section 3: the Glyph-only rules that reach through an `int`
/// result, each named by a decision: the key domain (D30, D31), exception 2
/// (D31) through a recorded `int`, D99 and D9.
#[test]
fn glyph_only_rules_reach_through_int_results() {
    let keyed = "fn keyed<K: number>(k: K) -> Record<K, number> {\n  return extern_ts(\"({}) as Record<K, number>\")\n}\n";
    let keyi1 = format!("module main\n\n{keyed}\npub fn f(i: int) -> number {{\n  let w: Record<number, number> = keyed(i + 1)\n  return 1\n}}\n");
    assert_eq!(codes(&keyi1), vec!["E0204"]);
    // A written operator is a `number` candidate (G762), so `keyed(1 + 2)`
    // binds `K` to `number` and is accepted, as `tsc` binds it; on 0.1.300
    // it bound `int` and was E0204.
    let keylit = format!("module main\n\n{keyed}\npub fn f() -> number {{\n  let w: Record<number, number> = keyed(1 + 2)\n  return 1\n}}\n");
    assert_eq!(codes(&keylit), Vec::<&str>::new());
    let keyok = format!("module main\n\n{keyed}\npub fn f(i: int, n: number) -> number {{\n  let w: Record<int, number> = keyed(i + 1)\n  let v: Record<number, number> = keyed(n + 1)\n  let u: Record<number, number> = keyed(i / 2)\n  let t: Record<number, number> = keyed(i + n)\n  return 1\n}}\n");
    assert_eq!(codes(&keyok), Vec::<&str>::new());
    let mutarith = "module main\n\npub fn f(a: int) -> number {\n  let r = a + 1\n  mut r = 0.5\n  let q = -a\n  mut q = 1.5\n  let ys = [a * 2]\n  mut ys.push(0.5)\n  return r + q\n}\n";
    assert_eq!(codes(mutarith), vec!["E0204", "E0204", "E0211"]);
    let lamint = "module main\n\nimport std/array\n\npub fn f(xs: Array<int>) -> number {\n  let ys = array.map(xs, fn(x) { x + 1 })\n  mut ys.push(0.5)\n  let zs = array.map(xs, fn(x) { x / 2 })\n  mut zs.push(0.5)\n  return 1\n}\n";
    assert_eq!(codes(lamint), vec!["E0211"]);
    let d99a = "module main\n\npub fn f(a: int, t: bool) -> number {\n  let b = (a + 1) && t\n  let c = !(a % 2)\n  return 1\n}\n";
    assert_eq!(codes(d99a), vec!["E0264", "E0264"]);
    let e218a = "module main\n\npub fn f(a: int) -> string {\n  return match a % 2 {\n    0 => \"even\",\n    1 => \"odd\",\n  }\n}\n";
    let d = diags(e218a);
    assert_eq!(codes(e218a), vec!["E0218"], "{d:?}");
    assert!(d[0].2.contains("`int`"), "{d:?}");
}

/// Record 259, section 2.3: an operator whose operands are all written
/// widens wherever a written literal does, at a `let`, inside a literal,
/// through a generic binding read by a `let` (a bound that admits a
/// primitive included: the result is not a literal), and at a lambda's
/// tail. A `const` keeps the `int`, and exception 2 reads only a literal.
#[test]
fn written_results_widen_where_a_literal_does() {
    let mutfresh = "module main\n\nconst N = 3\n\npub fn f(a: int) -> number {\n  let r = 1 + 2\n  mut r = 0.5\n  let q = -(3)\n  mut q = 1.5\n  let ys = [1 * 2]\n  mut ys.push(0.5)\n  let k = N + 1\n  mut k = 0.5\n  let o = { n: 2 * 3, }\n  mut o.n = 0.5\n  let m = a / 2\n  mut m = 0.5\n  return r + q + k + m\n}\n";
    assert_eq!(diags(mutfresh), vec![], "{mutfresh}");
    let boundop = "module main\n\nfn g<T: number>(x: T) -> T {\n  return x\n}\n\npub fn f() -> number {\n  let j = g(1 + 2)\n  mut j = 0.5\n  let k: int = g(1 + 2)\n  return j + k\n}\n";
    // `g(1 + 2)` binds `T` to `number`, so the `int` annotation is the
    // warning E0279 (G947), not an error.
    assert_eq!(codes(boundop), vec!["E0279"], "{boundop}");
    let bound = "module main\n\nfn g<T: number>(x: T) -> T {\n  return x\n}\n\npub fn f() -> number {\n  let j = g(3)\n  mut j = 0.5\n  return j\n}\n";
    assert_eq!(codes(bound), vec!["E0204"]);
    let intdiv = "module main\n\npub fn f(a: int, b: int) -> int {\n  let x: int = a / b\n  let y: int = 3 / 2\n  let z: int = a * 0.5\n  return x + y + z\n}\n";
    // Accepted, each a warning: `/` and `* 0.5` give a `number` (G947).
    assert_eq!(codes(intdiv), vec!["E0279", "E0279", "E0279"], "{intdiv}");
    let at_const = "module main\n\nconst C = 60 * 60\n\npub fn f() -> string {\n  let s: string = C\n  return s\n}\n";
    let d = diags(at_const);
    assert!(d.len() == 1 && d[0].2.contains("found `int`"), "{d:?}");
    let generic = "module main\n\nfn g<T: number>(x: Array<T>) -> Array<T> {\n  return x\n}\n\nfn ap<T: number>(f: fn() -> T) -> T {\n  return f()\n}\n\nconst C = 60 * 60\n\npub fn f(c: bool) -> number {\n  let a = g([1 + 2])\n  mut a.push(0.5)\n  let b = ap(fn() { 1 + 2 })\n  mut b = 0.5\n  let k = ap(fn() { C })\n  let h = g([C])\n  mut h.push(0.5)\n  return b\n}\n";
    assert_eq!(diags(generic), vec![], "{generic}");
}

/// Record 260, section 2.7, the C3 additions.
#[test]
fn written_results_through_match_arms_and_consts() {
    let ok = "module main\n\nconst N = 3\nconst K = 3\n\npub fn f(c: bool, a: int) -> number {\n  let j = match c { true => 1 + 2, false => 3, }\n  mut j = 0.5\n  let k = match c {\n    true => {\n      let _z = 1\n      N * 2\n    },\n    false => 4,\n  }\n  mut k = 0.5\n  let m = match c { true => a + 1, false => 0, }\n  mut m = 0.5\n  let o = { n: K + 1, }\n  mut o.n = 0.5\n  let p = { n: K, }\n  mut p.n = 0.5\n  return j\n}\n";
    assert_eq!(diags(ok), vec![], "{ok}");
    let refused = "module main\n\nfn one() -> int {\n  return 1\n}\n\nconst I: int = one()\nconst K2 = I\n\npub fn f(c: bool, a: int) -> number {\n  let j = match c { true => a + 1, false => a, }\n  mut j = 0.5\n  let zs = [K2 + 1]\n  mut zs.push(0.5)\n  return 1\n}\n";
    let d = diags(refused);
    assert_eq!(d.iter().map(|(c, l, _)| (*c, *l)).collect::<Vec<_>>(), vec![("E0204", 12), ("E0211", 14)], "{d:?}");
}

/// Record 259, rows 11 and 13: where every operand may be a `bigint`, or
/// `+` meets an operand that is neither a number nor a string, the result
/// stays undecided, as `tsc` types `x + 1` with `x: any` as `any`.
#[test]
fn undecided_results() {
    let src = "module m\ntype Loose = extern_ts(\"any\")\nfn loose() -> Loose {\n  return extern_ts(\"1\")\n}\n\
               pub fn f(t: bool, u: unknown, a: int) -> number {\n\
               \x20 let l = loose()\n  let r1 = l * l\n  let r2 = -u\n  let r3 = t + t\n  let r4 = u + a\n  let r5 = l + a\n  return 1\n}\n\
               fn g<T>(v: T) -> number {\n  let r = v + 1\n  let q = -v\n  return 1\n}\n";
    for needle in ["l * l", "-u", "t + t", "u + a", "l + a", "v + 1", "-v"] {
        assert_eq!(ty_at(src, needle), Ty::Unknown, "{needle}");
    }
}

/// Probes P1 (`arith`) and P3 (`lam`): a `number` result is refused where a
/// `string` is declared, at a binding and through a lambda's tail.
#[test]
fn a_number_result_is_refused_where_a_string_is_declared() {
    let arith = "module main\n\npub fn f(x: number) -> string {\n  let n = x * 2\n  let s: string = n\n  let m = x + 1\n  let t: string = m\n  return s + t\n}\n";
    let d = diags(arith);
    assert_eq!(d.iter().map(|(c, l, _)| (*c, *l)).collect::<Vec<_>>(), vec![("E0204", 5), ("E0204", 7)], "{d:?}");
    assert!(d.iter().all(|(_, _, m)| m.contains("expected `string`, found `number`")), "{d:?}");
    let lam = "module main\n\nimport std/array\n\npub fn f(xs: Array<number>) -> Array<string> {\n  let ys: Array<string> = array.map(xs, fn(x) { x * 2 })\n  return ys\n}\n";
    let d = diags(lam);
    assert_eq!(d.len(), 1, "{d:?}");
    assert!(d[0].2.contains("string") && d[0].2.contains("number"), "{d:?}");
}

/// Probe P10 (`undec`): `loose() + 1` stays undecided and `loose() * 2` is a
/// `number`, since `2` cannot be a `bigint`.
#[test]
fn an_undecided_operand_beside_a_number() {
    let src = "module main\n\ntype Loose = extern_ts(\"any\")\n\nfn loose() -> Loose {\n  return extern_ts(\"1\")\n}\n\n\
               pub fn f() -> string {\n  let r = loose() + 1\n  let s: string = r\n  let q = loose() * 2\n  let t: string = q\n  return s + t\n}\n";
    let d = diags(src);
    assert_eq!(d.iter().map(|(c, l, _)| (*c, *l)).collect::<Vec<_>>(), vec![("E0204", 13)], "{d:?}");
}

/// G760, record 261 (probes `bitnot`, `bitnot2`): `~` over a written operand
/// is a written operator, so it widens wherever a written literal does;
/// only `-` over a literal is a literal.
#[test]
fn bitwise_not_over_a_written_operand_is_written() {
    let bitnot = "module main\n\npub fn f() -> number {\n  let b = ~3\n  mut b = 0.5\n  let o = { n: ~3, }\n  mut o.n = 0.5\n  let r = 1 + ~3\n  mut r = 0.5\n  let ys = [~3]\n  mut ys.push(0.5)\n  return b + o.n + r\n}\n";
    assert_eq!(diags(bitnot), vec![], "{bitnot}");
    let bitnot2 = "module main\n\npub fn f(c: bool) -> number {\n  let a = ~(-3)\n  mut a = 0.5\n  let b = -(~3)\n  mut b = 0.5\n  let d = match c { true => ~3, false => 4, }\n  mut d = 0.5\n  let e = (~3) * 2\n  mut e = 0.5\n  return a + b + d + e\n}\n";
    assert_eq!(diags(bitnot2), vec![], "{bitnot2}");
}

/// G760's controls: `~a` on a declared `int` keeps the `int`, a `const`
/// keeps `~3` an `int`, and `-3` is still a literal a primitive bound keeps.
#[test]
fn bitwise_not_controls() {
    let declared = "module main\n\npub fn f(a: int) -> number {\n  let q = ~a\n  mut q = 0.5\n  return q\n}\n";
    assert_eq!(codes(declared), vec!["E0204"]);
    let at_const = "module main\n\nconst X = ~3\n\npub fn f() -> string {\n  let s: string = X\n  return s\n}\n";
    let d = diags(at_const);
    assert!(d.len() == 1 && d[0].2.contains("found `int`"), "{d:?}");
    let literal = "module main\n\nfn g<T: number>(x: T) -> T {\n  return x\n}\n\npub fn f() -> number {\n  let j = g(-3)\n  mut j = 0.5\n  return j\n}\n";
    assert_eq!(codes(literal), vec!["E0204"]);
}

/// G761, record 261 (probe `gbound2`): under a bound that admits a
/// primitive, a `match` element of an array literal is read through its
/// arms, and an arm written with an operator widens, as `tsc` gives an
/// operator's result no literal type. A `match` of literals keeps them, as
/// `tsc` keeps `1 | 3`.
#[test]
fn a_match_element_under_a_primitive_bound_widens_its_operator_arms() {
    let head = "module main\n\nfn g<T: number>(xs: Array<T>) -> T {\n  return xs[0]\n}\n\n";
    let ok = format!("{head}pub fn f(c: bool) -> number {{\n  let j = g([match c {{ true => 1 + 2, false => 3, }}])\n  mut j = 0.5\n  let m = g([match c {{ true => 2 * 3, false => 4 * 5, }}])\n  mut m = 0.5\n  let e = g([match c {{ true => 1 + 2, false => 3 + 4, }}, 5])\n  mut e = 0.5\n  return j + m + e\n}}\n");
    assert_eq!(diags(&ok), vec![], "{ok}");
    let kept = format!("{head}pub fn f(c: bool) -> number {{\n  let d = g([match c {{ true => 1, false => 3, }}])\n  mut d = 0.5\n  return d\n}}\n");
    assert_eq!(codes(&kept), vec!["E0204"]);
}

/// Record 261, section 4 (P19 `fold`): the accumulator is bound from the
/// written seed `0`, which widens, so `acc + x` is `number` and so is `t`;
/// no declared `int` reaches it.
#[test]
fn a_fold_seeded_with_a_literal_is_a_number() {
    let src = "module main\n\nimport std/array\n\npub fn f(xs: Array<int>) -> number {\n  let t = array.fold(xs, 0, fn(acc, x) { acc + x })\n  mut t = 0.5\n  return t\n}\n";
    assert_eq!(diags(src), vec![], "{src}");
    let (tm, _) = check(src);
    let start = src.rfind("t\n}").expect("the return") as u32;
    let found = tm.iter().find(|(span, _)| span.start == start && span.end == start + 1).map(|(_, t)| t.clone());
    assert_eq!(found, Some(NUMBER));
}

/// G762 (D92 as ruled on 2026-12-31): an operator's result is never a fresh
/// literal candidate. Where every operand is written it is a `number`
/// candidate at a call, the whole argument or an arm of a `match` that is,
/// as `tsc` types `1 + 2` as `number`, so each of the gap's five programs
/// accepts a later `mut r = 0.5`, as `tsc` does. On 0.1.300 the first three
/// bound `int` and drew E0204 there.
#[test]
fn a_written_operator_is_a_number_candidate_at_a_call() {
    let head = "module main\n\n\
                fn one() -> int {\n  return 1\n}\n\n\
                fn h<T: number>(x: T) -> T {\n  return x\n}\n\n\
                fn pair<T: number>(a: T, b: T) -> T {\n  return a\n}\n\n\
                fn pairu<T>(a: T, b: T) -> T {\n  return a\n}\n\n\
                fn g<T: number>(xs: Array<T>) -> T {\n  return xs[0]\n}\n\n\
                const A: int = one()\n\n";
    for call in [
        "h(match c { true => 1 + 2, false => a, })",
        "pair(a, 1 + 2)",
        "pairu(a, 1 + 2)",
        "pairu(1 + 2, a)",
        "g([1 + 2, a])",
        "g([match c { true => 1 + 2, false => a, }])",
    ] {
        let src = format!("{head}pub fn f(c: bool) -> number {{\n  let a: int = A\n  let r = {call}\n  mut r = 0.5\n  return r\n}}\n");
        assert_eq!(diags(&src), vec![], "{call}");
        assert_eq!(ty_at(&src, call), NUMBER, "{call}");
    }
    // A literal that is written keeps its `int` under the bound, and an
    // operator over a declared `int` is an `int` (D31): each binds `int`.
    for call in ["pair(a, 3)", "h(3)", "pair(a, a + 1)", "h(match c { true => 3, false => a, })"] {
        let src = format!("{head}pub fn f(c: bool) -> number {{\n  let a: int = A\n  let r = {call}\n  mut r = 0.5\n  return r\n}}\n");
        assert_eq!(codes(&src), vec!["E0204"], "{call}");
    }
}

/// G756: an operand of an arithmetic, bitwise or shift operator whose type is
/// decided and is not a number is E0277, as `tsc` refuses it (TS2362,
/// TS2363, TS2365, TS18046, TS18047). `+` beside a string concatenates, and
/// an operand the checker does not type is not judged.
#[test]
fn an_operand_that_is_not_a_number_is_refused() {
    let head = "module main\n\ntype Rc = { n: number, }\ntype Id = int\n\n\
                pub fn g(s: string, t: bool, u: unknown, a: int, rc: Rc, o: Option<number>, xs: Array<number>, nl: Nullable<number>, n: number, b: bigint, i: Id) -> number {\n";
    for (line, operand) in [
        ("s - 1", "`s` is a `string`; `-` takes two numbers"),
        ("s * s", "`s` is a `string` and `s` is a `string`; `*` takes two numbers"),
        ("t + t", "`t` is a `bool` and `t` is a `bool`; `+` takes two numbers, or a string on one side"),
        ("a + t", "`t` is a `bool`"),
        ("rc + 1", "`rc` is a `Rc`"),
        ("o + 1", "`o` is an `Option<number>`"),
        ("xs | 1", "`xs` is an `Array<number>`"),
        ("u + 1", "`u` is `unknown`"),
        ("nl + 1", "`nl` is a `Nullable<number>`"),
    ] {
        let src = format!("{head}  let _x = {line}\n  return 0\n}}\n");
        let found = diags(&src);
        assert_eq!(found.len(), 1, "{line}: {found:?}");
        assert_eq!(found[0].0, "E0277", "{line}: {found:?}");
        assert!(found[0].2.contains(operand), "{line}: {found:?}");
    }
    for line in ["s + t", "n + a", "a * 2", "b * b", "i << 2", "-s", "s + rc.n"] {
        let src = format!("{head}  let _x = {line}\n  return 0\n}}\n");
        assert_eq!(diags(&src), vec![], "{line}");
    }
}
