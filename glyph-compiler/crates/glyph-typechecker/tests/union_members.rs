//! G731, D18, D49: a tagged union has no members.
//!
//! A member written with `.` or `?.` on a tagged union, a read, a call or a
//! write, is E0210. The receiver is read through second names (D46), through
//! a `Nullable` after `?.` (D45) and through a type parameter's bound (D58).
//! An undecided receiver says nothing, and the refused node is `Unknown`, so
//! a chain gives one error. The prelude `Option` and `Result` keep their own
//! E0210 and E0236.

use glyph_resolver::{build_prelude, collect_module_symbols, resolve_module};
use glyph_typechecker::{assign_types, TypeError, TypeMap};

fn check(src: &str) -> (TypeMap, Vec<TypeError>) {
    let m = glyph_parser::parse(src).expect("parse failed");
    let syms = collect_module_symbols(&m).unwrap();
    let prelude = build_prelude();
    let (resolved, _errs) = resolve_module(&m, syms, &prelude);
    assign_types(&m, &resolved, &prelude)
}

/// Each error as `(code, message, help)`, unused-name warnings left out.
fn diags(src: &str) -> Vec<(&'static str, String, String)> {
    check(src)
        .1
        .into_iter()
        .filter(|e| !matches!(e.code(), "E0107" | "E0112"))
        .map(|e| (e.code(), e.to_string(), e.help().map(|h| h.to_string()).unwrap_or_default()))
        .collect()
}

const DECLS: &str = "module m\n\n\
type Shape = Circle(number) | Empty\n\
type Two = Sq(number) | Rc(number)\n\
type Color = Red | Green\n\
type P = A({ r: number }) | B({ r: number })\n\
type Q = QA({ r: number, s: string }) | QB({ r: string }) | QE\n\
type PR = PA({ r: number }) | PB({ r: string })\n\
type Mix = MA({ r: number }) | MB(number)\n\
type Opt = OA({ r?: number }) | OB({ r: number })\n\
type Tree<T> = Leaf({ v: T }) | Node({ v: T, kids: Array<Tree<T>> })\n\
type Box<T> = Full(T) | Nothing\n\
type Pt = { x: number }\n\
type Ev = Click(Pt) | Move(Pt)\n\
type Sp = SA(string) | SB(string)\n\
type Sh2 = Shape\n\n\
const SH: Shape = Circle(1)\n\
const TW: Two = Sq(1)\n\
const C: Color = Red\n\
const PP: P = A({ r: 1, })\n\
const QQ: Q = QE\n\
const PRV: PR = PA({ r: 1, })\n\
const MX: Mix = MB(1)\n\
const OP: Opt = OB({ r: 1, })\n\
const TR: Tree<number> = Leaf({ v: 1, })\n\
const BX: Box<number> = Full(1)\n\
const E: Ev = Click({ x: 1, })\n\
const SP: Sp = SA(\"a\")\n\
const S2: Sh2 = Empty\n\n";

fn with(body: &str) -> String {
    format!("{DECLS}{body}")
}

/// The shapes `tsc` refuses as well (TS2339): one E0210 each.
#[test]
fn a_member_tsc_refuses_on_a_union_is_e0210() {
    for (body, ty, field) in [
        ("pub fn f() -> void { let _x = SH.n }", "Shape", "n"),
        ("pub fn f() -> void { let _x = SH.value }", "Shape", "value"),
        ("pub fn f() -> void { let _x = QQ.r }", "Q", "r"),
        ("pub fn f() -> void { let _x = MX.r }", "Mix", "r"),
        ("pub fn f() -> void { let _x = TR.kids }", "Tree<number>", "kids"),
        ("pub fn f() -> void { let _x = S2.n }", "Sh2", "n"),
        ("pub fn f() -> void { let _x = SH.length }", "Shape", "length"),
        ("pub fn f() -> void { let _x = PP.s }", "P", "s"),
        ("pub fn f(s: Shape) -> void { let _x = s.n }", "Shape", "n"),
        ("pub fn f() -> void { let _x = BX.value }", "Box<number>", "value"),
        ("pub fn f() -> void { let _x = BX.n }", "Box<number>", "n"),
        ("pub fn f() -> void { let _x = E.x }", "Ev", "x"),
        ("pub fn f() -> void { let _x = SP.length }", "Sp", "length"),
        ("pub fn f() -> void { let _x = Circle(2).n }", "Shape", "n"),
        ("pub fn f() -> void { let _x = Empty.n }", "Shape", "n"),
        ("pub fn f() -> void { let xs: Array<Shape> = [SH]\n  let _x = xs[0].n }", "Shape", "n"),
    ] {
        let src = with(body);
        let d = diags(&src);
        assert_eq!(d.len(), 1, "`{body}`: {d:?}");
        assert_eq!(d[0].0, "E0210", "`{body}`: {d:?}");
        assert!(
            d[0].1.contains(&format!("type `{ty}` has no field `{field}`: a tagged union has no members")),
            "`{body}`: {d:?}"
        );
    }
}

/// `?.` through a `Nullable`, `?.` on a union that is never null, a bound,
/// a call, a write and a chain: one E0210 each.
#[test]
fn every_spelling_of_the_member_is_refused_once() {
    for body in [
        "pub fn f(ns: Nullable<Shape>) -> number { return ns?.n ?? 0 }",
        "pub fn f() -> void { let _x = SH?.n }",
        "pub fn f<T: Shape>(t: T) -> void { let _x = t.n }",
        "pub fn f() -> void { let _x = SH.n() }",
        "pub fn f() -> void { let _x = SH.n.m }",
        "pub fn f() -> void {\n  let w = SH\n  mut w.n = 2\n}",
        "pub fn f(o: Option<Shape>) -> number { return match o { Some(v) => v.n, None => 0, } }",
    ] {
        let src = with(body);
        let d = diags(&src);
        let codes: Vec<&str> = d.iter().map(|x| x.0).collect();
        assert_eq!(codes, vec!["E0210"], "`{body}`: {d:?}");
    }
}

/// The help writes the `match` in the program's own names, and says `tag`
/// and `value` are the encoding.
#[test]
fn the_help_names_match() {
    let d = diags(&with("pub fn f(s: Shape) -> void { let _x = s.n }"));
    assert_eq!(d[0].2, "Read the variant and its payload with `match s { Circle(c) => ..., Empty => ... }`, and use the payload's field inside the arm.");
    let d = diags(&with("pub fn f() -> void { let _x = SH.value }"));
    assert!(d[0].2.contains("`value` is part of how the emitted TypeScript encodes a tagged union"), "{d:?}");
    let d = diags(&with("pub fn f() -> void { let _x = SH.n() }"));
    assert!(d[0].1.contains("type `Shape` has no member `n`"), "{d:?}");
}

/// What a `match` reads, the prelude containers, `unknown`, an unbounded
/// parameter and records keep their own answers.
#[test]
fn what_is_not_a_union_member_keeps_its_answer() {
    let ok = with(
        "pub fn f(s: Shape, p: P) -> number {\n  let a = match s { Circle(k) => k, Empty => 0, }\n  let b = match p { A(q) => q.r, B(q) => q.r, }\n  return a + b\n}\n",
    );
    assert!(diags(&ok).is_empty(), "{:?}", diags(&ok));
    let opt = diags(&with("pub fn f(o: Option<Pt>) -> void { let _x = o.x }"));
    assert_eq!(opt.len(), 1, "{opt:?}");
    assert!(opt[0].1.contains("an `Option` has no members"), "{opt:?}");
    let res = diags(&with("pub fn f(r: Result<Pt, string>) -> void { let _x = r.map(fn(p: Pt) -> number { return p.x }) }"));
    assert!(res.is_empty(), "{res:?}");
    let unk = diags(&with("pub fn f(u: unknown) -> void { let _x = u.n }"));
    assert_eq!(unk.iter().map(|x| x.0).collect::<Vec<_>>(), vec!["E0265"], "{unk:?}");
    let rec = diags(&with("pub fn f(p: Pt) -> number { return p.x }"));
    assert!(rec.is_empty(), "{rec:?}");
}

/// Class (b): the members `tsc` reads off the emitted encoding (`tag`, a
/// `value` every variant has, a field every inline payload declares, an
/// `Object` member) are refused too. A tagged union has no members, so the
/// verdict does not change when an inline payload is given a name.
#[test]
fn a_member_tsc_reads_off_the_encoding_is_refused_too() {
    for body in [
        "pub fn f() -> void { let _x = SH.tag }",
        "pub fn f() -> void { let _x = C.tag }",
        "pub fn f() -> void { let _x = TW.value }",
        "pub fn f() -> void { let _x = SP.value }",
        "pub fn f() -> void { let _x = E.value }",
        "pub fn f() -> void { let _x = PP.r }",
        "pub fn f() -> void { let _x = PRV.r }",
        "pub fn f() -> void { let _x = OP.r }",
        "pub fn f() -> void { let _x = TR.v }",
        "pub fn f<T: P>(t: T) -> void { let _x = t.r }",
        "pub fn f() -> void {\n  let w = PP\n  mut w.r = 2\n}",
        "pub fn f() -> void { let _x = SH.toString() }",
        "pub fn f() -> bool { return SH.tag == \"Circle\" }",
    ] {
        let src = with(body);
        let d = diags(&src);
        let codes: Vec<&str> = d.iter().map(|x| x.0).collect();
        assert_eq!(codes, vec!["E0210"], "`{body}`: {d:?}");
    }
    let d = diags(&with("pub fn f() -> void { let _x = SH.tag }"));
    assert!(d[0].2.contains("`tag` is part of how the emitted TypeScript encodes a tagged union"), "{d:?}");
}

/// G876: a member read off a type's name is a read off its descriptor. A
/// string-literal union has none, so every member is E0228, and a record's
/// or a tagged union's holds `is`, `parse` and `schema` (and `redact` under
/// `@redact`), so any other member is E0228. `tsc` refuses both (TS2693,
/// TS2339).
#[test]
fn a_member_read_off_a_type_name_is_judged_against_its_descriptor() {
    let src = "module main\n\n\
               type Kind = \"created\" | \"deleted\"\n\
               type Rec = { name: string, }\n\
               @redact fields: [name]\n\
               type Pii = { name: string, }\n\
               type Sh = Circle(number) | Square\n\n\
               pub fn a() -> unknown {\n  return Kind.values\n}\n\
               pub fn b(u: unknown) -> bool {\n  return Kind.is(u)\n}\n\
               pub fn c() -> unknown {\n  return Rec.values\n}\n\
               pub fn d() -> unknown {\n  return Sh.Circle\n}\n\
               pub fn e(u: unknown) -> bool {\n  return Rec.is(u) && Sh.is(u)\n}\n\
               pub fn f() -> unknown {\n  return Rec.schema\n}\n\
               pub fn g(p: Pii) -> unknown {\n  return Pii.redact(p)\n}\n\
               pub fn h(r: Rec) -> unknown {\n  return Rec.redact(r)\n}\n";
    let (_, errs) = check(src);
    let lines: Vec<(&str, usize)> = errs
        .iter()
        .filter(|e| !matches!(e.code(), "E0107" | "E0112"))
        .map(|e| (e.code(), src[..e.span().start as usize].matches('\n').count() + 1))
        .collect();
    assert_eq!(lines, vec![("E0228", 10), ("E0228", 13), ("E0228", 16), ("E0228", 19), ("E0228", 31)], "{errs:?}");
}
