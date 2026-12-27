//! G344 (records 313, 317 and 328): a variant constructor is checked as the
//! function it lowers to, with exactly the signature the runtime or the
//! emitter declares for it. A variant with a payload is `fn<used>(payload)
//! -> U<..>`, where the union's parameters the payload does not mention are
//! `never`; a nullary variant is `U` with every parameter `never`. The
//! prelude's `Ok` is `fn<T>(T) -> Result<T, never>`, `Err` is `fn<E>(E) ->
//! Result<never, E>` and `None` is `Option<never>`, as
//! `runtime/std/result.ts` and `runtime/std/option.ts` declare them.

use glyph_resolver::{build_prelude, collect_module_symbols, resolve_module};
use glyph_typechecker::{assign_types, display_ty, TypeError, TypeMap};

fn check(src: &str) -> (TypeMap, Vec<TypeError>) {
    let m = glyph_parser::parse(src).expect("parse failed");
    let syms = collect_module_symbols(&m).unwrap();
    let prelude = build_prelude();
    let (resolved, _errs) = resolve_module(&m, syms, &prelude);
    assign_types(&m, &resolved, &prelude)
}

/// Each error as `(code, line, message)`, unused-name warnings left out.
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

fn codes(src: &str) -> Vec<&'static str> {
    diags(src).iter().map(|(c, _, _)| *c).collect()
}

/// The type the checker gives the exact text `needle` on its first
/// occurrence, displayed; `?` when it has no entry.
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

const DECLS: &str = "module main\n\n\
type Cell =\n  | Text(string)\n  | Num(number)\n  | Blank\n\n\
type Box<T> =\n  | Full(T)\n  | Empty\n\n\
type E2<A, B> =\n  | L(A)\n  | R(B)\n  | N\n  | Both({ a: A, b: B, })\n  | Fixed(string)\n\n\
type Instant = { ms: int, }\n\n\
type Mode = \"read\" | \"write\"\n\n";

fn site(params: &str, ret: &str, body: &[&str]) -> String {
    let lines: String = body.iter().map(|l| format!("  {l}\n")).collect();
    format!("{DECLS}pub fn site({params}) -> {ret} {{\n{lines}}}\n")
}

/// P1 to P3: a value a constructor builds carries its union's type.
#[test]
fn a_constructed_value_has_its_union_type() {
    let p1 = site("", "void", &["let c = Text(\"a\")", "let s: string = c"]);
    assert_eq!(ty_at(&p1, "Text(\"a\")"), "Cell");
    assert_eq!(codes(&p1), ["E0204"]);
    let p2 = site("", "void", &["let n = Blank", "let s: string = n"]);
    assert_eq!(codes(&p2), ["E0204"]);
    let p3 = site("", "void", &["let o = Some(1)", "let s: string = o"]);
    assert_eq!(ty_at(&p3, "Some(1)"), "Option<int>");
    assert_eq!(codes(&p3), ["E0204"]);
}

/// Record 328 §4: the positions a constructor does not bind are `never`, as
/// the runtime and the emitter declare them.
#[test]
fn an_unbound_position_is_never_as_the_runtime_declares() {
    let src = site(
        "",
        "void",
        &["let r = Ok(2)", "let e = Err(\"x\")", "let o = None", "let b = Empty", "let _u = [r, e]", "let _v = [o]", "let _w = [b]"],
    );
    assert_eq!(ty_at(&src, "Ok(2)"), "Result<int, never>");
    assert_eq!(ty_at(&src, "Err(\"x\")"), "Result<never, string>");
    assert_eq!(ty_at(&src, "None"), "Option<never>");
    let (tm, _) = check(&src);
    let at = (src.find("let b = Empty").unwrap() + "let b = ".len()) as u32;
    let empty = tm.iter().find(|(span, _)| span.start == at && span.end == at + 5).map(|(_, t)| display_ty(t));
    assert_eq!(empty.as_deref(), Some("Box<never>"));
    drop(tm);
    // `never` fits every instantiation (P5).
    let p5 = site("", "void", &["let r = Ok(2)", "let t: Result<int, string> = r", "let _u = t"]);
    assert_eq!(codes(&p5), Vec::<&str>::new());
}

/// A union with two parameters: each constructor names only the parameters
/// its payload mentions, `type_mentions` as the emitter reads it.
#[test]
fn a_two_parameter_union_matches_the_emitted_declarations() {
    let src = site(
        "",
        "void",
        &[
            "let l = L(1)",
            "let r = R(\"a\")",
            "let n = N",
            "let f = Fixed(\"s\")",
            "let k: E2<int, string> = l",
            "let k2: E2<int, string> = n",
            "let _u = [k, k2, r, f]",
        ],
    );
    assert_eq!(ty_at(&src, "L(1)"), "E2<int, never>");
    assert_eq!(ty_at(&src, "R(\"a\")"), "E2<never, string>");
    assert_eq!(ty_at(&src, "Fixed(\"s\")"), "E2<never, never>");
    let (tm, _) = check(&src);
    let at = src.find("L(1)").unwrap() as u32;
    let callee = tm.iter().find(|(span, _)| span.start == at && span.end == at + 1).map(|(_, t)| display_ty(t));
    assert_eq!(callee.as_deref(), Some("fn(A) -> E2<A, never>"));
    drop(tm);
    assert_eq!(codes(&src), Vec::<&str>::new());
}

/// `tsc` refuses a value of another instantiation where `never` was bound,
/// and so does Glyph now (class (a)).
#[test]
fn a_later_value_of_another_instantiation_is_refused() {
    for body in [
        ["let r = Ok(2)", "mut r = Err(\"x\")"],
        ["let e = Empty", "mut e = Full(1)"],
        ["let o = None", "mut o = Some(1)"],
    ] {
        let src = site("", "void", &[body[0], body[1], "let _u = 1"]);
        assert_eq!(codes(&src), ["E0204"], "{src}");
    }
}

/// `never` disappears in a join (record 328 §4): `match c { true =>
/// Err(m), false => Ok(1) }` is a `Result<int, string>`.
#[test]
fn a_join_of_constructors_drops_never() {
    let src = site(
        "c: bool, s: string",
        "void",
        &["let a = match c {", "  true => Err(s),", "  false => Ok(1),", "}", "let _u = a"],
    );
    assert_eq!(ty_at(&src, "match c {\n    true => Err(s),\n    false => Ok(1),\n  }"), "Result<int, string>");
}

/// P6 and P7 (G830): a written payload is compared at the argument, once.
#[test]
fn a_written_payload_is_one_e0211_at_the_argument() {
    let p6 = site("", "void", &["let p = Text(5)", "let q = Text(true)"]);
    assert_eq!(codes(&p6), ["E0211", "E0211"]);
    let p7 = site("", "Cell", &["return Text(5)"]);
    assert_eq!(codes(&p7), ["E0211"]);
    let annotated = site("", "void", &["let x: Cell = Text(5)", "let _u = x"]);
    assert_eq!(codes(&annotated), ["E0211"]);
}

/// P8: a payload typed by the union's parameter binds it, and the declared
/// type then compares the whole value, as TS2322 does.
#[test]
fn a_bound_payload_is_compared_with_the_declared_union() {
    let let_form = site("i: Instant", "void", &["let x: Box<int> = Full(i)", "let _u = x"]);
    let d = diags(&let_form);
    assert_eq!(d.len(), 1, "{d:?}");
    assert!(d[0].2.contains("expected `Box<int>`, found `Box<Instant>`"), "{d:?}");
    let ret = site("i: Instant", "Box<int>", &["return Full(i)"]);
    assert_eq!(codes(&ret), ["E0204"]);
}

/// Records 317 §2 and 328 §5: the container is refused at its declaration,
/// printed as bound, with the payload named in D4's style.
#[test]
fn a_refused_container_names_its_binding_and_payload() {
    let opt = site("", "void", &["let o: Option<Mode> = Some(\"nope\")", "let _u = o"]);
    let d = diags(&opt);
    assert_eq!(d.len(), 1, "{d:?}");
    assert!(
        d[0].2.contains("expected `Option<Mode>`, found `Option<\"nope\">`: the payload: expected `Mode`, found `\"nope\"`"),
        "{d:?}"
    );
    let res = site("", "void", &["let r: Result<Mode, string> = Ok(\"nope\")", "let _u = r"]);
    assert!(diags(&res)[0].2.contains("found `Result<\"nope\", never>`"), "{:?}", diags(&res));
    let rec = site("", "void", &["let f: Option<{ a: int, }> = Some({ a: \"x\", })", "let _u = f"]);
    let d = diags(&rec);
    assert!(
        d[0].2.contains("expected `Option<{ a: int }>`, found `Option<{ a: string }>`: the payload: field `a`: expected `int`, found `string`"),
        "{d:?}"
    );
    assert!(!d[0].2.contains("record"), "{d:?}");
}

/// G752 under a constructor: a payload typed by the union's parameter is
/// still judged against the declared payload.
#[test]
fn a_non_whole_payload_under_a_declared_int_is_refused() {
    let src = site("", "void", &["let d: Option<int> = Some(2.5)", "let _u = d"]);
    assert_eq!(codes(&src), ["E0204"]);
}

/// P9 and P10: a nullary variant joins an array of its union, and a nested
/// constructor is typed through both.
#[test]
fn nullary_and_nested_constructors_are_typed() {
    let p9 = site("", "void", &["let e = Empty", "let xs = [Full(1), e]", "let _u = xs"]);
    assert_eq!(ty_at(&p9, "[Full(1), e]"), "Array<Box<int>>");
    let p10 = site("c: Cell", "void", &["let v = Some(Text(\"a\"))", "let _u = [v]", "let _w = c"]);
    assert_eq!(ty_at(&p10, "Some(Text(\"a\"))"), "Option<Cell>");
}

/// Record 329: a refused container names the payload's field, in D4's
/// nested style, whether the payload's declared record is structural or
/// declared by name, and a missing field is named as one. The record is
/// written by its fields at the top level too.
#[test]
fn a_refused_container_names_the_payload_field() {
    let rec = "module main\n\ntype Rec = { name: string, n: int, }\n\n";
    let at = |body: &str| format!("{rec}pub fn site(s: string) -> void {{\n  {body}\n  let _u = 1\n}}\n");
    let m2 = diags(&at("let o: Option<Rec> = Some({ name: s, n: \"x\", })"));
    assert_eq!(m2.len(), 1, "{m2:?}");
    assert!(
        m2[0].2.ends_with(
            "expected `Option<Rec>`, found `Option<{ name: string, n: string }>`: the payload: field `n`: expected `int`, found `string`"
        ),
        "{m2:?}"
    );
    let m3 = diags(&at("let o: Option<Rec> = Some({ name: s, })"));
    assert_eq!(m3.len(), 1, "{m3:?}");
    assert!(
        m3[0].2.ends_with("expected `Option<Rec>`, found `Option<{ name: string }>`: the payload: missing field `n`"),
        "{m3:?}"
    );
    let top = diags(&at("let x: Rec = { name: s, }"));
    assert_eq!(top.len(), 1, "{top:?}");
    assert!(top[0].2.ends_with("expected `Rec`, found `{ name: string }`: missing field `n`"), "{top:?}");
}

/// G881: a constructor call in a generic slot reads the slot even where one
/// of the callee's parameters stays unbound. `tsc` 6.0.3 instantiates the
/// slot `Result<T, Body>` through its outer return mapper, with the unbound
/// `T` as `unknown`, so `Err`'s `E` maps to `Body` and the record's literal
/// field keeps its literal type (checked with an exact-identity type and the
/// instrumented checker). A literal outside the union is still refused, as
/// `tsc`'s TS2345 refuses it, and a constructor with no context widens.
#[test]
fn a_constructor_in_a_partly_bound_generic_slot_reads_the_slot() {
    let head = "module main\n\ntype Code = \"NOT_FOUND\" | \"INTERNAL\"\n\ntype Body = { code: Code }\n\n\
fn answer<T>(r: Result<T, Body>) -> bool {\n  return extern_ts(\"true\")\n}\n\n\
fn ident<T>(r: Result<T, Body>) -> Result<T, Body> {\n  return r\n}\n\n";
    let at = |body: &str| format!("{head}pub fn site() -> void {{\n  {body}\n}}\n");
    let ok = at("let _b = answer(Err({ code: \"NOT_FOUND\" }))");
    assert_eq!(codes(&ok), Vec::<&str>::new());
    assert_eq!(ty_at(&ok, "Err({ code: \"NOT_FOUND\" })"), "Result<never, { code: \"NOT_FOUND\" }>");
    let id = at("let _r = ident(Err({ code: \"NOT_FOUND\" }))");
    assert_eq!(codes(&id), Vec::<&str>::new());
    assert_eq!(ty_at(&id, "ident(Err({ code: \"NOT_FOUND\" }))"), "Result<never, Body>");
    let gone = at("let _b = answer(Err({ code: \"GONE\" }))");
    assert_eq!(codes(&gone), ["E0211"]);
    let bare = at("let _e = Err({ code: \"NOT_FOUND\" })");
    assert_eq!(ty_at(&bare, "Err({ code: \"NOT_FOUND\" })"), "Result<never, { code: string }>");
}
