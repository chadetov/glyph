//! G395 (G373b), record 254: `int` keeps its identity in the checker.
//!
//! `int` is a type of its own (`Primitive::Int`), assignable to and from
//! `number` in every value position (D31). These tests pin the identity and
//! the rules record 254 attaches to it, one release step at a time.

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
    found.expect("a type at the needle")
}

const INT: Ty = Ty::Prim(Primitive::Int);
const NUMBER: Ty = Ty::Prim(Primitive::Number);

/// A written `int` lowers to `int`, not to `number`.
#[test]
fn a_declared_int_is_an_int() {
    let src = "module m\nfn keep(x: int) -> int {\n  return x\n}\npub fn f(a: int) -> int {\n  return keep(a)\n}\n";
    assert_eq!(ty_at(src, "keep(a)"), INT);
}

/// D31: an `int` and a `number` stand for each other in every value position,
/// in both directions (record 254, row 12; arrays, row 13).
#[test]
fn int_and_number_are_assignable_both_ways_in_value_positions() {
    let src = "module m\n\
               fn take_i(x: int) -> int {\n  return x\n}\n\
               fn take_n(x: number) -> number {\n  return x\n}\n\
               pub fn f(a: int, n: number, xs: Array<int>, ys: Array<number>) -> int {\n\
               \x20 let i: int = n\n\
               \x20 let m: number = a\n\
               \x20 let k = take_i(n) + take_n(a)\n\
               \x20 let p: Array<number> = xs\n\
               \x20 let q: Array<int> = ys\n\
               \x20 return n\n\
               }\n";
    // Accepted, with no error. A `number` the checker cannot show is whole,
    // standing where an `int` is declared, is the warning E0279 (G947), and
    // so is an `Array<number>` where an `Array<int>` is (0.1.307).
    let at: Vec<(&str, usize)> = diags(src).iter().map(|(c, l, _)| (*c, *l)).collect();
    assert_eq!(at, vec![("E0279", 9), ("E0279", 11), ("E0279", 13), ("E0279", 14)]);
}

/// Record 254, row 8d: among a type parameter's candidates an `int` and a
/// `number` join to a `number`, in either order; only `int`s bind `int`.
#[test]
fn int_and_number_candidates_join_to_number_in_either_order() {
    let src = "module m\n\
               fn pair<T>(a: T, b: T) -> T {\n  return a\n}\n\
               pub fn f(a: int, n: number) -> number {\n\
               \x20 let x = pair(n, a)\n\
               \x20 let y = pair(a, n)\n\
               \x20 let z = pair(a, a)\n\
               \x20 let w = pair([a], [n])\n\
               \x20 return x\n\
               }\n";
    assert_eq!(ty_at(src, "pair(n, a)"), NUMBER);
    assert_eq!(ty_at(src, "pair(a, n)"), NUMBER);
    assert_eq!(ty_at(src, "pair(a, a)"), INT);
    let Ty::App { args, .. } = ty_at(src, "pair([a], [n])") else {
        panic!("an array");
    };
    assert_eq!(args, vec![NUMBER]);
}

/// A `match` whose arms give an `int` and a `number` is a `number`.
#[test]
fn an_int_arm_and_a_number_arm_join_to_number() {
    let src = "module m\n\
               pub fn f(a: int, n: number, b: bool) -> number {\n\
               \x20 let x = match b {\n    true => a,\n    false => n,\n  }\n\
               \x20 return x\n\
               }\n";
    let (tm, errs) = check(src);
    assert!(errs.iter().all(|e| matches!(e.code(), "E0107" | "E0112")), "{errs:?}");
    let start = src.find("match b").unwrap() as u32;
    let ty: Vec<Ty> = tm.iter().filter(|(s, _)| s.start == start).map(|(_, t)| t.clone()).collect();
    assert_eq!(ty, vec![NUMBER]);
}

/// Every diagnostic prints `int` where the type is `int` (record 254, row 15).
#[test]
fn diagnostics_print_int() {
    let src = "module m\n\
               pub fn f(a: int, r: Record<int, int>, b: bigint) -> Record<number, string> {\n\
               \x20 let s: string = a\n\
               \x20 let c = b + a\n\
               \x20 return r\n\
               }\n";
    let d = diags(src);
    assert!(d.iter().any(|(c, l, m)| *c == "E0204" && *l == 3 && m.contains("found `int`")), "{d:?}");
    assert!(d.iter().any(|(c, l, m)| *c == "E0258" && *l == 4 && m.contains("a `bigint` and an `int`")), "{d:?}");
    assert!(d.iter().any(|(c, l, m)| *c == "E0204" && *l == 5 && m.contains("found `Record<int, int>`")), "{d:?}");
}

/// The `expected` and `found` of a type-mismatch headline.
fn sides(message: &str) -> Option<(String, String)> {
    let rest = message.split("expected `").nth(1)?;
    let (expected, rest) = rest.split_once("`, found `")?;
    let found = rest.strip_suffix('`').unwrap_or(rest.split('`').next()?);
    Some((expected.to_string(), found.to_string()))
}

/// Programs whose refusals once printed one type on both sides of the
/// headline: a `Record` refused for its key with the found key widened (G750),
/// and `int` printed as `number` (record 254). Grown by each step that adds a
/// refusal of this shape.
const SAME_SIDE_PROGRAMS: &[&str] = &[
    // G750: `keyed("a")` is a `Record<"a", number>`.
    "module m\nimport std/record\n\
     fn keyed<K: string>(k: K) -> Record<K, number> {\n  let r: Record<K, number> = {}\n  return record.set(r, k, 1)\n}\n\
     pub fn f() -> number {\n  let r: Record<string, number> = keyed(\"a\")\n  let q = keyed(\"a\")\n  let w: Record<string, number> = q\n  return 1\n}\n",
    "module m\npub fn f(a: int, r: Record<int, int>) -> Record<number, string> {\n  let b = a\n  return r\n}\n",
    // Record 254, rows 11a to 11c: the two key domains, whose refusal would
    // read "expected `Record<number, number>`, found `Record<number, number>`"
    // with `int` erased.
    RK_NI,
    RK_IN,
    KEYED3,
];

const RK_NI: &str = "module m\npub fn f(r: Record<number, int>) -> Record<int, int> {\n  return r\n}\n";
const RK_IN: &str = "module m\n\
                     fn take(r: Record<number, int>) -> int {\n  return 1\n}\n\
                     pub fn f(r: Record<int, int>) -> Record<number, int> {\n\
                     \x20 let wide: Record<number, int> = r\n\
                     \x20 mut wide[1.5] = 7\n\
                     \x20 let n = take(r)\n\
                     \x20 return r\n\
                     }\n";
const KEYED3: &str = "module m\n\
                      fn keyed<K: number>(k: K) -> Record<K, number> {\n  return extern_ts(\"{}\")\n}\n\
                      pub fn wide(a: int) -> Record<number, number> {\n\
                      \x20 let ok: Record<int, number> = keyed(3)\n\
                      \x20 let ok2: Record<int, number> = keyed(a)\n\
                      \x20 let typed: Record<number, number> = keyed<number>(3)\n\
                      \x20 let w: Record<number, number> = keyed(3)\n\
                      \x20 return w\n\
                      }\n";

/// No E0204 or E0211 headline names the same type as expected and found.
#[test]
fn no_mismatch_headline_prints_one_type_twice() {
    for src in SAME_SIDE_PROGRAMS {
        let d = diags(src);
        let mismatches: Vec<_> = d.iter().filter(|(c, _, _)| matches!(*c, "E0204" | "E0211")).collect();
        assert!(!mismatches.is_empty(), "{src}\n{d:?}");
        for (_, line, m) in mismatches {
            let (e, f) = sides(m).unwrap_or_else(|| panic!("no sides in {m}"));
            assert_ne!(e, f, "line {line}: {m}\n{src}");
        }
    }
}

/// G750: the found side keeps its literal key.
#[test]
fn a_record_refused_for_its_key_shows_the_key_it_has() {
    let d = diags(SAME_SIDE_PROGRAMS[0]);
    assert!(
        d.iter().any(|(c, _, m)| *c == "E0204" && m.contains("found `Record<\"a\", number>`")),
        "{d:?}"
    );
}

/// Record 254, rows 6b, 8a and 9a: a literal in D13's integer form is an
/// `int`, `-3` included; one with a fraction or an exponent is a `number`.
#[test]
fn an_integer_form_literal_is_an_int() {
    let src = "module m\n\
               fn keep_n(x: number) -> number {\n  return x\n}\n\
               pub fn f() -> number {\n\
               \x20 return keep_n(3) + keep_n(-3) + keep_n(1_000) + keep_n(3.0) + keep_n(1e3) + keep_n(-0.5)\n\
               }\n";
    assert_eq!(ty_at(src, "keep_n(3)").clone(), NUMBER);
    let start = src.find("keep_n(3)").unwrap() + 7;
    assert_eq!(ty_at(src, &src[start..start + 1]), INT);
    assert_eq!(ty_at(src, "-3"), INT);
    assert_eq!(ty_at(src, "1_000"), INT);
    assert_eq!(ty_at(src, "3.0"), NUMBER);
    assert_eq!(ty_at(src, "1e3"), NUMBER);
    assert_eq!(ty_at(src, "-0.5"), NUMBER);
}

/// Record 254, rows 8a and 8b: the literal widens to `number` where a written
/// string widens to `string` (an unannotated `let`, a generic binding read
/// into one, a lambda's inferred return), and is kept by a `const`.
#[test]
fn an_int_literal_widens_where_a_string_literal_does() {
    let src = "module m\n\
               fn id<T>(x: T) -> T {\n  return x\n}\n\
               fn ap<T>(f: fn() -> T) -> T {\n  return f()\n}\n\
               const N = 3\n\
               pub fn f() -> string {\n\
               \x20 let i = 0\n\
               \x20 mut i = 0.5\n\
               \x20 let a: string = i\n\
               \x20 let b: string = id(-3)\n\
               \x20 let j = id(3)\n\
               \x20 let c: string = j\n\
               \x20 let k = ap(fn() { 3 })\n\
               \x20 let d: string = k\n\
               \x20 let e: string = N\n\
               \x20 let n = N\n\
               \x20 let g: string = n\n\
               \x20 return a\n\
               }\n";
    let d = diags(src);
    let at = |line: usize| d.iter().find(|(_, l, _)| *l == line).map(|(c, _, m)| (*c, m.clone()));
    assert!(d.iter().all(|(_, l, _)| *l != 11), "mut i = 0.5 is accepted: {d:?}");
    for (line, found) in [(12, "number"), (13, "int"), (15, "number"), (17, "number"), (18, "int"), (20, "number")] {
        let (code, m) = at(line).unwrap_or_else(|| panic!("nothing at line {line}: {d:?}"));
        assert_eq!(code, "E0204", "{m}");
        assert!(m.ends_with(&format!("found `{found}`")), "line {line}: {m}");
    }
}

/// Record 254, row 8d: `pair(a, 3)` is an `int`; with a `number` it is a
/// `number` in either order.
#[test]
fn a_literal_joins_with_int_and_number_candidates() {
    let src = "module m\n\
               fn pair<T>(a: T, b: T) -> T {\n  return a\n}\n\
               pub fn f(a: int, n: number) -> number {\n\
               \x20 let s: string = pair(a, 3)\n\
               \x20 let z = pair(3, n)\n\
               \x20 return z\n\
               }\n";
    assert_eq!(ty_at(src, "pair(a, 3)"), INT);
    assert_eq!(ty_at(src, "pair(3, n)"), NUMBER);
}


/// Record 254, rows 11a and 11b (D30, D31): as a `Record` key, `int` and
/// `number` are two domains, in both directions and at every position; the
/// value stays covariant (row 11d), and an index key is a value position.
#[test]
fn int_and_number_are_two_key_domains() {
    let d = diags(RK_NI);
    assert_eq!(d.len(), 1, "{d:?}");
    assert_eq!(d[0].0, "E0204");
    assert!(d[0].2.contains("expected `Record<int, int>`, found `Record<number, int>`"), "{d:?}");

    let d = diags(RK_IN);
    let at: Vec<(&str, usize)> = d.iter().map(|(c, l, _)| (*c, *l)).collect();
    assert_eq!(at, vec![("E0204", 6), ("E0211", 8), ("E0204", 9)], "{d:?}");

    let accepted = "module m\n\
                    pub fn f(r: Record<string, number>, n: number, m: Record<int, int>) -> Record<string, int> {\n\
                    \x20 mut m[n] = 8\n\
                    \x20 return r\n\
                    }\n";
    // The `number` key is accepted; it is the warning E0279 (G947).
    let codes: Vec<&str> = diags(accepted).iter().map(|(c, _, _)| *c).collect();
    assert_eq!(codes, vec!["E0279"]);
}

/// The note names both keys, and the help says what to write.
#[test]
fn the_key_refusal_says_what_to_write() {
    let (_, errs) = check(RK_NI);
    let e = &errs[0];
    assert!(e.note().unwrap_or_default().contains("`number` and `int` are different key types"), "{e:?}");
    assert_eq!(e.help().unwrap(), "Check it with `is Record<int, int>` or `json.parse<Record<int, int>>`.");

    let (_, errs) = check(KEYED3);
    let errs: Vec<_> = errs.iter().filter(|e| !matches!(e.code(), "E0107" | "E0112")).collect();
    assert_eq!(errs.len(), 1, "{errs:?}");
    assert_eq!(
        errs[0].help().unwrap(),
        "Keep the key `int`: declare this position `Record<int, number>`, or write the type argument: `keyed<number>(3)`."
    );
}

/// G752 (D31 as amended): a numeric literal whose value is not whole, where
/// the type is `int`, declared or recorded, is refused, E0211 at an argument
/// and E0204 elsewhere. Decided by the value: `3.0`, `1e3`, `1e21` and
/// `1_000` pass.
#[test]
fn a_non_whole_literal_where_int_is_the_type_is_refused() {
    let src = "module m\n\
               type Count = int\n\
               type Box = { n: int, }\n\
               const C: int = 2.5\n\
               fn take(i: int) -> int {\n  return i\n}\n\
               fn one() -> int {\n  return 1\n}\n\
               pub fn f(r: Record<int, int>) -> int {\n\
               \x20 let a: int = 1.5\n\
               \x20 let b = take(-0.5)\n\
               \x20 let c: Count = 1e-3\n\
               \x20 let xs: Array<int> = [1, 1.5]\n\
               \x20 let bx: Box = { n: 0.25, }\n\
               \x20 let x = one()\n\
               \x20 mut x = 0.5\n\
               \x20 mut r[1.5] = 7\n\
               \x20 let ok: int = 3.0\n\
               \x20 let ok2: int = 1e3\n\
               \x20 let ok3: int = 1e21\n\
               \x20 let ok4: int = 1_000\n\
               \x20 let i = 0\n\
               \x20 mut i = 0.5\n\
               \x20 let n: number = 1.5\n\
               \x20 return 1.5\n\
               }\n";
    let (_, errs) = check(src);
    let errs: Vec<_> = errs.iter().filter(|e| !matches!(e.code(), "E0107" | "E0112")).collect();
    let line = |e: &TypeError| src[..e.span().start as usize].matches('\n').count() + 1;
    let at: Vec<(&str, usize)> = errs.iter().map(|e| (e.code(), line(e))).collect();
    assert_eq!(
        at,
        vec![
            ("E0204", 4),
            ("E0204", 12),
            ("E0211", 13),
            ("E0204", 14),
            ("E0204", 15),
            ("E0204", 16),
            ("E0204", 18),
            ("E0204", 19),
            ("E0204", 27),
        ],
        "{errs:?}"
    );
    for e in &errs {
        let note = e.note().unwrap_or_default();
        assert!(note.ends_with("is not a whole number, and an `int` holds only whole numbers (D31)"), "{note}");
        assert_eq!(e.help().unwrap(), "Declare the position `number`, or write a whole number.");
    }
    assert!(errs[2].note().unwrap().starts_with("`-0.5`"), "{:?}", errs[2]);
}

/// D31 as amended by record 255: an integer literal inside an object or array
/// literal is a `number` wherever its type is inferred. Each program is
/// accepted on 0.1.231 and by `tsc --strict`; with the literal kept as an
/// `int`, G752 and the key rule refused every one.
const LITERAL_IN_LITERAL: &[(&str, &str)] = &[
    (
        "a record literal a generic call takes",
        "module m\nfn id<T>(x: T) -> T {\n  return x\n}\n\
         pub fn f() -> number {\n  let r = id({ name: \"x\", n: 2, })\n  mut r.n = 0.5\n  return r.n\n}\n",
    ),
    (
        "the same through a const",
        "module m\nfn id<T>(x: T) -> T {\n  return x\n}\n\
         const C = id({ n: 2, })\n\
         pub fn f() -> number {\n  let c = C\n  mut c.n = 0.5\n  return c.n\n}\n",
    ),
    (
        "an array literal a std/array function takes",
        "module m\nimport std/array\n\
         pub fn f() -> number {\n  let e = array.reverse([1, 2])\n  mut e.push(1.5)\n  return 1\n}\n",
    ),
    (
        "a literal-bound call inside an array literal",
        "module m\nfn id<T>(x: T) -> T {\n  return x\n}\n\
         pub fn f() -> number {\n  let ys = [id(1), id(2)]\n  mut ys.push(1.5)\n  return 1\n}\n",
    ),
    (
        "a literal-bound call inside a record literal",
        "module m\nfn id<T>(x: T) -> T {\n  return x\n}\n\
         pub fn f() -> number {\n  let o = { n: id(2), }\n  mut o.n = 0.5\n  return o.n\n}\n",
    ),
    (
        "a field of a widened record as a generic key",
        "module m\nfn id<T>(x: T) -> T {\n  return x\n}\n\
         fn keyed<K: number>(k: K) -> Record<K, number> {\n  return extern_ts(\"{}\")\n}\n\
         pub fn f() -> Record<number, number> {\n  let o = id({ k: 2, })\n  let w: Record<number, number> = keyed(o.k)\n  return w\n}\n",
    ),
];

fn literal_in_literal_is_accepted(i: usize) {
    let (what, src) = LITERAL_IN_LITERAL[i];
    assert_eq!(diags(src), vec![], "{what}:\n{src}");
}

#[test]
fn an_int_literal_in_a_record_a_generic_takes_is_a_number() {
    literal_in_literal_is_accepted(0);
}

#[test]
fn an_int_literal_in_a_record_a_generic_takes_is_a_number_at_a_const() {
    literal_in_literal_is_accepted(1);
    let src = LITERAL_IN_LITERAL[1].1;
    let Ty::Record { fields } = ty_at(src, "id({ n: 2, })") else {
        panic!("a record");
    };
    assert_eq!(fields[0].ty, NUMBER);
}

#[test]
fn an_int_literal_in_an_array_a_std_array_function_takes_is_a_number() {
    literal_in_literal_is_accepted(2);
}

#[test]
fn a_literal_bound_call_in_an_array_literal_is_a_number_at_a_let() {
    literal_in_literal_is_accepted(3);
}

#[test]
fn a_literal_bound_call_in_a_record_literal_is_a_number_at_a_let() {
    literal_in_literal_is_accepted(4);
}

#[test]
fn a_widened_record_field_is_a_number_key() {
    literal_in_literal_is_accepted(5);
}

/// The two edges of record 255's ruling that stay refused: a declared `int`
/// inside a record literal keeps its type, and a bound that admits a
/// primitive keeps the literal, as `tsc` keeps it (G737).
#[test]
fn a_declared_int_and_a_primitive_bound_keep_int_inside_a_literal() {
    let declared = "module m\nfn one() -> int {\n  return 1\n}\n\
                    const I: int = one()\n\
                    pub fn f() -> number {\n  let o = { n: I, }\n  mut o.n = 0.5\n  return o.n\n}\n";
    let d = diags(declared);
    assert_eq!(d.iter().map(|(c, l, _)| (*c, *l)).collect::<Vec<_>>(), vec![("E0204", 8)], "{d:?}");

    let bound = "module m\nfn ka<K: number>(ks: Array<K>) -> Record<K, number> {\n  return extern_ts(\"{}\")\n}\n\
                 pub fn f() -> Record<number, number> {\n  let w: Record<number, number> = ka([1, 2])\n  return w\n}\n";
    let d = diags(bound);
    assert_eq!(d.len(), 1, "{d:?}");
    assert_eq!(d[0].0, "E0204");
    assert!(d[0].2.contains("found `Record<int, number>`"), "{d:?}");
}

/// D31 as amended by record 256: an integer literal inside an object or array
/// literal is a `number` at an unannotated `const` too, and through each arm
/// of a `match` the value ends in, at a `let` and a lambda's tail. Each is
/// accepted on 0.1.231 and by `tsc --strict`.
const AT_CONST_AND_MATCH: &[(&str, &str)] = &[
    (
        "a literal-bound call in a record literal at a const",
        "module m\nfn id<T>(x: T) -> T {\n  return x\n}\n\
         const K = { n: id(2), }\n\
         pub fn f() -> number {\n  let k = K\n  mut k.n = 0.5\n  return K.n\n}\n",
    ),
    (
        "literal-bound calls in an array literal at a const",
        "module m\nfn id<T>(x: T) -> T {\n  return x\n}\n\
         const L = [id(1), id(2)]\n\
         pub fn f() -> number {\n  let l = L\n  mut l.push(1.5)\n  return 1\n}\n",
    ),
    (
        "record literals in the arms of a match at a let",
        "module m\nfn id<T>(x: T) -> T {\n  return x\n}\n\
         pub fn f(c: bool) -> number {\n\
         \x20 let o = match c {\n    true => { n: id(2), },\n    false => { n: id(3), },\n  }\n\
         \x20 mut o.n = 0.5\n  return o.n\n}\n",
    ),
    (
        "array literals in the arms of a match a lambda returns",
        "module m\nfn id<T>(x: T) -> T {\n  return x\n}\n\
         pub fn f(c: bool) -> number {\n\
         \x20 let mk = fn(b: bool) {\n    match b {\n      true => [id(1)],\n      false => [id(2)],\n    }\n  }\n\
         \x20 let zs = mk(c)\n  mut zs.push(1.5)\n  return 1\n}\n",
    ),
];

fn at_const_and_match_is_accepted(i: usize) {
    let (what, src) = AT_CONST_AND_MATCH[i];
    assert_eq!(diags(src), vec![], "{what}:\n{src}");
}

#[test]
fn a_literal_bound_call_in_a_record_literal_is_a_number_at_a_const() {
    at_const_and_match_is_accepted(0);
    // The use of `K` reads the `const`'s type, `{ n: number }`.
    let src = AT_CONST_AND_MATCH[0].1;
    let (tm, _) = check(src);
    let start = src.rfind("K.n").unwrap() as u32;
    let found: Vec<Ty> = tm
        .iter()
        .filter(|(span, _)| span.start == start && span.end == start + 1)
        .map(|(_, ty)| ty.clone())
        .collect();
    let [Ty::Record { fields }] = found.as_slice() else {
        panic!("a record at `K`: {found:?}");
    };
    assert_eq!(fields[0].ty, NUMBER);
}

#[test]
fn literal_bound_calls_in_an_array_literal_are_numbers_at_a_const() {
    at_const_and_match_is_accepted(1);
}

#[test]
fn record_literals_in_match_arms_are_numbers_at_a_let() {
    at_const_and_match_is_accepted(2);
}

#[test]
fn array_literals_in_match_arms_are_numbers_at_a_lambda_tail() {
    at_const_and_match_is_accepted(3);
}

/// The controls of record 256: a declared `int` inside the literal keeps its
/// type at a `const` and through a `match` arm.
#[test]
fn a_declared_int_keeps_int_at_a_const_and_through_a_match() {
    let at_const = "module m\nfn one() -> int {\n  return 1\n}\n\
                    const I: int = one()\n\
                    const K = { n: I, }\n\
                    pub fn f() -> number {\n  let k = K\n  mut k.n = 0.5\n  return k.n\n}\n";
    let d = diags(at_const);
    assert_eq!(d.iter().map(|(c, l, _)| (*c, *l)).collect::<Vec<_>>(), vec![("E0204", 9)], "{d:?}");

    let through_match = "module m\nfn one() -> int {\n  return 1\n}\n\
                         const I: int = one()\n\
                         pub fn f(c: bool) -> number {\n\
                         \x20 let o = match c {\n    true => { n: I, },\n    false => { n: I, },\n  }\n\
                         \x20 mut o.n = 0.5\n  return o.n\n}\n";
    let d = diags(through_match);
    assert_eq!(d.iter().map(|(c, _, _)| *c).collect::<Vec<_>>(), vec!["E0204"], "{d:?}");
    assert!(d[0].2.contains("expected `int`, found `number`"), "{d:?}");
}


// Record 257: the widening of an integer literal inside a literal survives a
// join of elements or arms that differ in another way, reads a block arm
// through its tail, and reads a `match` nested inside a literal. Each program
// is accepted on 0.1.231 and by `tsc --strict`.

/// Record 257, probe `str2`.
#[test]
fn records_that_differ_in_a_string_field_widen_their_int_literals() {
    let src = "module main\n\nfn id<T>(x: T) -> T {\n  return x\n}\n\npub fn f() -> number {\n  let a = [{ n: id(1), s: \"a\", }, { n: id(2), s: \"b\", }]\n  mut a.push({ n: 0.5, s: \"c\", })\n  return 1\n}\n";
    assert_eq!(diags(src), vec![], "{src}");
}

/// Record 257, probe `str4`.
#[test]
fn records_that_differ_in_a_string_field_widen_their_int_literals_at_a_const() {
    let src = "module main\n\nfn id<T>(x: T) -> T {\n  return x\n}\n\nconst K = [{ n: id(1), s: \"a\", }, { n: id(2), s: \"b\", }]\n\npub fn f() -> number {\n  let k = K\n  mut k.push({ n: 0.5, s: \"c\", })\n  return 1\n}\n";
    assert_eq!(diags(src), vec![], "{src}");
}

/// Record 257, probe `mix4`.
#[test]
fn a_declared_int_beside_an_int_literal_joins_to_number_in_a_literal() {
    let src = "module main\n\nfn id<T>(x: T) -> T {\n  return x\n}\n\nfn one() -> int {\n  return 1\n}\n\nconst I: int = one()\n\npub fn f() -> number {\n  let a = [{ n: I, }, { n: 2, }]\n  mut a.push({ n: 0.5, })\n  let b = [I, 2]\n  mut b.push(0.5)\n  return 1\n}\n";
    assert_eq!(diags(src), vec![], "{src}");
}

/// Record 257, probe `mix2`.
#[test]
fn a_declared_int_arm_beside_an_int_literal_arm_joins_to_number() {
    let src = "module main\n\nfn id<T>(x: T) -> T {\n  return x\n}\n\nfn one() -> int {\n  return 1\n}\n\nconst I: int = one()\n\npub fn f(c: bool) -> number {\n  let o = match c { true => { n: I, }, false => { n: 2, } }\n  mut o.n = 0.5\n  return o.n\n}\n";
    assert_eq!(diags(src), vec![], "{src}");
}

/// Record 257, probe `blk3`.
#[test]
fn a_block_arm_is_read_through_its_tail() {
    let src = "module main\n\nfn id<T>(x: T) -> T {\n  return x\n}\n\nfn one() -> int {\n  return 1\n}\n\nconst I: int = one()\n\npub fn f(c: bool) -> number {\n  let o = match c {\n    true => {\n      let _z = 1\n      { n: id(2), }\n    },\n    false => { n: id(3), },\n  }\n  mut o.n = 0.5\n  return o.n\n}\n";
    assert_eq!(diags(src), vec![], "{src}");
}

/// Record 257, probe `objm a`.
#[test]
fn a_match_inside_a_record_literal_is_read_through_its_arms() {
    let src = "module main\n\nfn id<T>(x: T) -> T {\n  return x\n}\n\npub fn f(c: bool) -> number {\n  let o = { a: match c { true => [id(1)], false => [id(2)] }, }\n  mut o.a.push(1.5)\n  return 1\n}\n";
    assert_eq!(diags(src), vec![], "{src}");
}

/// Record 257, probe `objm b`.
#[test]
fn a_match_inside_an_array_literal_is_read_through_its_arms() {
    let src = "module main\n\nfn id<T>(x: T) -> T {\n  return x\n}\n\npub fn f(c: bool) -> number {\n  let p = [match c { true => id(1), false => id(2) }]\n  mut p.push(1.5)\n  return 1\n}\n";
    assert_eq!(diags(src), vec![], "{src}");
}

/// Record 257's control `ctl`: a declared `int` alone in every position
/// keeps its type, at a `const` and in `match` record and array arms.
#[test]
fn a_declared_int_alone_keeps_int_through_a_const_and_match_arms() {
    let src = "module main\n\nfn id<T>(x: T) -> T {\n  return x\n}\n\nfn one() -> int {\n  return 1\n}\n\nconst I: int = one()\nconst K = { n: I, }\n\npub fn f(c: bool) -> number {\n  let k = K\n  mut k.n = 0.5\n  let o = match c { true => { n: I, }, false => { n: I, } }\n  mut o.n = 0.5\n  let zs = match c { true => [I], false => [I] }\n  mut zs.push(1.5)\n  return k.n\n}\n";
    let codes: Vec<&str> = diags(src).iter().map(|(c, _, _)| *c).collect();
    assert_eq!(codes, vec!["E0204", "E0204", "E0211"]);
}

/// Record 259, F18 (record 258's `d1`): a declared `int` in every row of
/// records that differ in a string field keeps its type through the array
/// join, so a non-whole literal written into it is refused by D31's
/// exception 2, a Glyph-only rule (`tsc` accepts the write).
#[test]
fn a_declared_int_in_rows_that_differ_in_a_string_field_keeps_int() {
    let src = "module main\n\nfn one() -> int {\n  return 1\n}\n\nconst I: int = one()\n\npub fn f() -> number {\n  let a = [{ n: I, s: \"a\", }, { n: I, s: \"b\", }]\n  mut a.push({ n: 0.5, s: \"c\", })\n  return 1\n}\n";
    let d = diags(src);
    assert_eq!(d.iter().map(|(c, _, _)| *c).collect::<Vec<_>>(), vec!["E0211"], "{d:?}");
    assert!(d[0].2.contains("expected `int`, found `number`"), "{d:?}");
}

// Record 260, G757: at an unannotated `let` and a lambda's inferred return,
// a `match` is read through each arm it ends in, a block arm through its
// tail, and each arm is widened as it would be alone before the arms join.
// Each accepted program is refused on 0.1.232 and accepted by `tsc --strict`.

/// The type the checker gives the last occurrence of `name`, a read of the
/// binding.
fn binding_ty(src: &str, name: &str) -> Ty {
    let (tm, _) = check(src);
    let start = src.rfind(name).expect("name in source") as u32;
    let end = start + name.len() as u32;
    let found = tm
        .iter()
        .find(|(span, _)| span.start == start && span.end == end)
        .map(|(_, ty)| ty.clone());
    found.expect("a type at the read")
}

/// Record 260, probe `f2b`.
#[test]
fn a_declared_int_arm_beside_a_literal_arm_is_a_number_at_a_let() {
    let src = "module main\n\npub fn f(c: bool, i: int) -> number {\n  let jj = match c {\n    true => i,\n    false => 2,\n  }\n  mut jj = 0.5\n  return jj\n}\n";
    assert_eq!(diags(src), vec![], "{src}");
    assert_eq!(binding_ty(src, "jj"), NUMBER);
}

/// Record 260, probe `f2c`'s `k`.
#[test]
fn a_block_arm_ending_in_a_literal_widens_at_a_let() {
    let src = "module main\n\npub fn f(c: bool) -> number {\n  let k = match c {\n    true => {\n      print(\"x\")\n      3\n    },\n    false => 4,\n  }\n  mut k = 0.5\n  return k\n}\n";
    assert_eq!(diags(src), vec![], "{src}");
}

/// Record 260, probe `v8`.
#[test]
fn a_block_arm_ending_in_a_declared_int_beside_a_literal_is_a_number() {
    let src = "module main\n\npub fn f(c: bool, i: int) -> number {\n  let j = match c {\n    true => {\n      print(\"x\")\n      i\n    },\n    false => 4,\n  }\n  mut j = 0.5\n  return j\n}\n";
    assert_eq!(diags(src), vec![], "{src}");
}

/// Record 260, probes `lamc` and `lamb`: the same at a lambda's tail.
#[test]
fn match_arms_widen_at_a_lambda_tail() {
    let lamc = "module main\n\nimport std/array\n\npub fn f(xs: Array<number>) -> number {\n  let ys = array.map(xs, fn(x) {\n    match x > 0 {\n      true => {\n        print(\"x\")\n        1\n      },\n      false => 2,\n    }\n  })\n  mut ys.push(0.5)\n  return ys[0]\n}\n";
    assert_eq!(diags(lamc), vec![], "{lamc}");
    let lamb = "module main\n\nimport std/array\n\npub fn f(xs: Array<number>, i: int) -> number {\n  let ys = array.map(xs, fn(x) {\n    match x > 0 {\n      true => i,\n      false => 2,\n    }\n  })\n  mut ys.push(0.5)\n  return ys[0]\n}\n";
    assert_eq!(diags(lamb), vec![], "{lamb}");
}

/// Record 260, probe `sblk`: a block arm does not stop a `match` of string
/// literals widening to `string`.
#[test]
fn a_block_arm_ending_in_a_string_literal_widens_at_a_let() {
    let src = "module main\n\npub fn f(c: bool) -> string {\n  let qq = match c {\n    true => {\n      print(\"x\")\n      \"a\"\n    },\n    false => \"b\",\n  }\n  mut qq = \"c\"\n  return qq\n}\n";
    assert_eq!(diags(src), vec![], "{src}");
    assert_eq!(binding_ty(src, "qq"), Ty::Prim(Primitive::String));
}

/// Record 260's controls: a declared `int` in every arm keeps it, a generic
/// call keeps D92's binding, and a `const` keeps its arms.
#[test]
fn g757_controls_keep_int() {
    let v1 = "module main\n\nfn pair<T>(a: T, b: T) -> T {\n  return a\n}\n\npub fn f(i: int) -> number {\n  let j = pair(i, 2)\n  mut j = 0.5\n  return j\n}\n";
    let d = diags(v1);
    assert_eq!(d.iter().map(|(c, _, _)| *c).collect::<Vec<_>>(), vec!["E0204"], "{d:?}");
    let same = "module main\n\npub fn f(c: bool, i: int) -> number {\n  let j = match c {\n    true => i,\n    false => i,\n  }\n  mut j = 0.5\n  return j\n}\n";
    let d = diags(same);
    assert_eq!(d.iter().map(|(c, _, _)| *c).collect::<Vec<_>>(), vec!["E0204"], "{d:?}");
    let block = "module main\n\npub fn f(c: bool, i: int) -> number {\n  let j = match c {\n    true => {\n      print(\"x\")\n      i\n    },\n    false => i,\n  }\n  mut j = 0.5\n  return j\n}\n";
    let d = diags(block);
    assert_eq!(d.iter().map(|(c, _, _)| *c).collect::<Vec<_>>(), vec!["E0204"], "{d:?}");
    let cst = "module main\n\nconst F = true\nconst I: int = 4\nconst CA = match F {\n  true => 1,\n  false => 2,\n}\nconst CB = match F {\n  true => I,\n  false => 2,\n}\n\npub fn f() -> number {\n  return CA + CB\n}\n";
    assert_eq!(binding_ty(cst, "CA"), INT);
    assert_eq!(binding_ty(cst, "CB"), INT);
}

/// Record 260: the widened `string` of a block-arm `match` is judged as the
/// block-free form is, so a literal-only `match` on it with no `else` is
/// E0218 (D9).
#[test]
fn a_widened_block_arm_match_is_judged_like_the_block_free_form() {
    let src = "module main\n\npub fn f(c: bool) -> number {\n  let q = match c {\n    true => {\n      print(\"x\")\n      \"a\"\n    },\n    false => \"b\",\n  }\n  return match q {\n    \"a\" => 1,\n    \"b\" => 2,\n  }\n}\n";
    let d = diags(src);
    assert_eq!(d.iter().map(|(c, _, _)| *c).collect::<Vec<_>>(), vec!["E0218"], "{d:?}");
}

// Record 260, G758: an unannotated `const` holding a written value is
// written wherever it is read. Each accepted program is refused on 0.1.232
// and accepted by `tsc --strict`. The import spellings are pinned in
// `glyph-cli/tests/integration.rs`.

/// Record 260, probes `f2a`, `v5` and `v6`.
#[test]
fn a_written_const_widens_inside_a_literal_and_as_a_match_arm() {
    let src = "module main\n\nconst K = 3\nconst J = K\nconst M = -2\n\npub fn f(c: bool) -> number {\n  let o = { n: K, }\n  mut o.n = 0.5\n  let ys = [K]\n  mut ys.push(0.5)\n  let j = match c {\n    true => K,\n    false => 2,\n  }\n  mut j = 0.5\n  let zs = [J, M]\n  mut zs.push(0.5)\n  return o.n\n}\n";
    assert_eq!(diags(src), vec![], "{src}");
}

/// Record 260, probe `k2`: a `const` holding a declared `int` keeps it inside
/// a literal (D31, exception 2), and its `let` reading stays lenient.
#[test]
fn a_const_holding_a_declared_int_keeps_it_inside_a_literal() {
    let src = "module main\n\nfn one() -> int {\n  return 1\n}\n\nconst I: int = one()\nconst K2 = I\n\npub fn f() -> number {\n  let k = K2\n  mut k = 0.5\n  let ys = [K2]\n  mut ys.push(0.5)\n  return k\n}\n";
    let d = diags(src);
    assert_eq!(d.iter().map(|(c, l, _)| (*c, *l)).collect::<Vec<_>>(), vec![("E0211", 14)], "{d:?}");
}

/// Record 434 section 4: `math.max`, `math.min` and `math.abs` are `fn<N:
/// number>`. Two `int`s give an `int`, so the result stands where an `int`
/// is declared with no E0279; a call mixing `int` and `number` binds `N` to
/// `number`, whose result is warned there as any `number` is.
#[test]
fn math_max_min_abs_keep_an_int() {
    let src = "module m\nimport std/math\n\
               pub fn f(a: int, b: int, x: number) -> int {\n\
               \x20 let hi: int = math.max(a, b)\n\
               \x20 let lo: int = math.min(a, 3)\n\
               \x20 let d: int = math.abs(a - b)\n\
               \x20 let m: int = math.max(a, x)\n\
               \x20 return hi + lo + d + m\n\
               }\n";
    assert_eq!(ty_at(src, "math.max(a, b)"), INT);
    assert_eq!(ty_at(src, "math.min(a, 3)"), INT);
    assert_eq!(ty_at(src, "math.abs(a - b)"), INT);
    assert_eq!(ty_at(src, "math.max(a, x)"), NUMBER);
    let at: Vec<(&str, usize)> = diags(src).iter().map(|(c, l, _)| (*c, *l)).collect();
    assert_eq!(at, vec![("E0279", 7)]);
}

/// The bound is held without `tsc`: `math.max("a", "b")` binds `N` to
/// `string`, which is not a `number`, so the call is E0211 at the argument
/// with the bound's note.
#[test]
fn math_max_refuses_an_argument_outside_its_bound() {
    let src = "module m\nimport std/math\n\
               pub fn f() -> number {\n\
               \x20 return math.max(\"a\", \"b\")\n\
               }\n";
    let errs = check(src).1;
    let codes: Vec<&str> = errs.iter().map(|e| e.code()).collect();
    assert_eq!(codes, vec!["E0211"], "{errs:?}");
    let note = errs[0].note().unwrap_or_default();
    assert!(note.contains("does not satisfy its bound `number`"), "{note}");
}

/// G947's remaining positions (0.1.307): a `number` inside a value where a
/// declared `Option`, `Result` or `Array` holds an `int`, judged at the
/// payload where it is written and by type elsewhere; the constructor
/// imported from `std/result` or read through its namespace is the same
/// constructor. A whole payload is not warned.
#[test]
fn a_number_inside_a_declared_int_container_is_warned() {
    let src = "module m\nimport std/result { Ok }\nimport std/option\n\
               pub fn a(n: number) -> Result<int, string> {\n  return Ok(n)\n}\n\
               pub fn b(n: number) -> Option<int> {\n  return option.Some(n)\n}\n\
               pub fn c(n: number) -> Result<int, string> {\n  let r = Ok(n)\n  return r\n}\n\
               pub fn d(n: int) -> Result<int, string> {\n  return Ok(n * 2 + 1)\n}\n\
               pub fn e(n: number) -> Option<Result<int, string>> {\n  return option.Some(match n > 0 {\n    true => Ok(n),\n    false => Ok(0),\n  })\n}\n";
    let d = diags(src);
    let at: Vec<(&str, usize)> = d.iter().map(|(c, l, _)| (*c, *l)).collect();
    assert_eq!(at, vec![("E0279", 5), ("E0279", 8), ("E0279", 12), ("E0279", 19)], "{d:?}");
    assert!(d[2].2.contains("inside a value where `Result<int, string>` declares an `int`"), "{d:?}");
}

/// A function whose parameter is `int`, given where its callers pass a
/// `number`, is E0279; given where they pass an `int`, it is not.
#[test]
fn a_function_taking_int_where_number_is_passed_is_warned() {
    let src = "module m\nimport std/array\n\
               pub fn f(ns: Array<number>, ints: Array<int>) -> Array<int> {\n\
               \x20 let a = array.map(ints, fn(x: int) -> int { x })\n\
               \x20 return array.map(ns, fn(x: int) -> int { x })\n\
               }\n";
    let d = diags(src);
    let at: Vec<(&str, usize)> = d.iter().map(|(c, l, _)| (*c, *l)).collect();
    assert_eq!(at, vec![("E0279", 5)], "{d:?}");
    assert!(d[0].2.contains("a function whose parameter is `int`"), "{d:?}");
}

/// `process.set_exit_code` takes an `int` (record 434 section 1): a
/// `number` is E0279 there, and a whole literal is not.
#[test]
fn set_exit_code_takes_an_int() {
    let src = "module m\nimport std/process\n\
               pub fn f(n: number) -> void {\n\
               \x20 process.set_exit_code(2)\n\
               \x20 process.set_exit_code(n)\n\
               }\n";
    let at: Vec<(&str, usize)> = diags(src).iter().map(|(c, l, _)| (*c, *l)).collect();
    assert_eq!(at, vec![("E0279", 5)]);
}
