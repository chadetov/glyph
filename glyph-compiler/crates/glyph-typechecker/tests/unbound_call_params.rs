//! G816: a call that leaves a callee type parameter unbound returns it
//! undecided.
//!
//! A parameter that appears only in the callee's return, with no type
//! argument written, is bound by nothing at the call. The result holds `?`
//! there, as `tsc` infers `unknown`, instead of the callee's own parameter,
//! which belongs to a declaration that is not in scope at the call. Every
//! call's result is held to that invariant, here by a sweep over each
//! program's type map and in the checker by a debug assertion.

use glyph_ast::Decl;
use glyph_resolver::{build_prelude, collect_module_symbols, resolve_module};
use glyph_typechecker::{assign_types, Primitive, Ty, TypeError, TypeMap};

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

/// The type parameter names `ty` holds that no generic function type inside
/// `ty` declares for itself.
fn free_param_names(ty: &Ty, bound: &mut Vec<String>, out: &mut Vec<String>) {
    match ty {
        Ty::Param { name, .. } if !bound.iter().any(|b| b == name.as_ref()) => {
            out.push(name.to_string());
        }
        Ty::App { base, args } => {
            free_param_names(base, bound, out);
            for a in args {
                free_param_names(a, bound, out);
            }
        }
        Ty::Record { fields } => {
            for f in fields {
                free_param_names(&f.ty, bound, out);
            }
        }
        Ty::Fn {
            params,
            return_ty,
            type_params,
            ..
        } => {
            let depth = bound.len();
            bound.extend(type_params.iter().flatten().map(|n| n.to_string()));
            for p in params {
                free_param_names(&p.ty, bound, out);
            }
            free_param_names(return_ty, bound, out);
            bound.truncate(depth);
        }
        Ty::Union { variants } => {
            for v in variants {
                if let Some(p) = &v.payload {
                    free_param_names(p, bound, out);
                }
            }
        }
        Ty::Pending(inner) => free_param_names(inner, bound, out),
        _ => {}
    }
}

/// The global invariant, checked over every typed expression of `src`: a
/// type parameter a value holds belongs to the function whose body holds the
/// value. The programs below give each callee's parameters names no caller
/// declares, so a parameter that leaked out of a call is caught by name.
fn assert_no_foreign_params(src: &str) {
    let m = glyph_parser::parse(src).expect("parse failed");
    let scopes: Vec<(u32, u32, Vec<String>)> = m
        .items
        .iter()
        .filter_map(|d| match d {
            Decl::Fn(f) => Some((f.span.start, f.span.end, f.generics.iter().map(|g| g.name.to_string()).collect())),
            _ => None,
        })
        .collect();
    let (tm, _) = check(src);
    for (span, ty) in tm.iter() {
        let mut free = Vec::new();
        free_param_names(ty, &mut Vec::new(), &mut free);
        let in_scope: Vec<String> = scopes
            .iter()
            .filter(|(s, e, _)| *s <= span.start && span.end <= *e)
            .flat_map(|(_, _, g)| g.clone())
            .collect();
        for name in free {
            assert!(
                in_scope.contains(&name),
                "`{}` holds the parameter `{name}`, not in scope there: {ty:?}",
                &src[span.start as usize..span.end as usize]
            );
        }
    }
}

const WRAP: &str = "fn wrap<A, B>(a: A) -> B {\n  return extern_ts(\"a\")\n}\n";

const TRIE: &str = "pub type Trie<V> = { keys: Array<string>, vals: Array<V> }\n\n\
fn empty<V>() -> Trie<V> {\n  return { keys: [], vals: [] }\n}\n\n\
fn insert<V>(t: Trie<V>, k: string, v: V) -> Trie<V> {\n  return t\n}\n\n";

/// G816's probe: `wrap(1)` binds `A` and nothing binds `B`, so the result
/// is undecided and interpolating it is not E0237 "a `B` may be a record".
#[test]
fn a_parameter_only_in_the_return_is_undecided() {
    let src = format!("module m\n{WRAP}pub fn f() -> string {{\n  let y = wrap(1)\n  return \"${{y}}\"\n}}\n");
    assert_eq!(ty_at(&src, "wrap(1)"), Ty::Unknown);
    assert_eq!(codes(&src), vec![]);
    assert_no_foreign_params(&src);
}

/// The result keeps its own type and only the unbound part is undecided:
/// `empty()` is a `Trie<?>`, which `insert` then takes.
#[test]
fn the_result_keeps_its_type_and_only_the_parameter_is_undecided() {
    let src = format!(
        "module m\n{TRIE}pub fn f() -> int {{\n  let t = empty()\n  let u = insert(t, \"k\", 1)\n  return u.keys.length\n}}\n"
    );
    match ty_at(&src, "empty()") {
        Ty::App { args, .. } => assert_eq!(args, vec![Ty::Unknown]),
        other => panic!("expected `Trie<?>`, got {other:?}"),
    }
    assert_eq!(codes(&src), vec![]);
    assert_no_foreign_params(&src);
}

/// Adversarial 1: a parameter bound only through a callback's return stays
/// bound, by a lambda and by a generic function value (G814's path).
#[test]
fn a_parameter_bound_through_a_callback_return_stays_bound() {
    let src = "module m\n\
               fn ident<A>(x: A) -> A {\n  return x\n}\n\
               fn app<A, B>(x: A, f: fn(v: A) -> B) -> B {\n  return f(x)\n}\n\
               pub fn f() -> string {\n  let s = app(3, fn(v: int) -> string { return \"x\" })\n  let n = app(3, ident)\n  let bad: int = app(3, fn(v: int) -> string { return \"x\" })\n  return s\n}\n";
    assert_eq!(ty_at(src, "app(3, fn(v: int) -> string { return \"x\" })"), Ty::Prim(Primitive::String));
    assert_eq!(ty_at(src, "app(3, ident)"), Ty::Prim(Primitive::Int));
    assert_eq!(codes(src), vec![("E0204", 11)]);
    assert_no_foreign_params(src);
}

/// Adversarial 2: a written type argument binds the parameter, so the result
/// is decided and judged.
#[test]
fn a_written_type_argument_stays_bound() {
    let src = format!(
        "module m\n{WRAP}{TRIE}pub fn f() -> string {{\n  let t = empty<int>()\n  let w = wrap<int, string>(1)\n  let bad: string = wrap<int, int>(1)\n  let v = insert(t, \"k\", \"s\")\n  return w\n}}\n"
    );
    match ty_at(&src, "empty<int>()") {
        Ty::App { args, .. } => assert_eq!(args, vec![Ty::Prim(Primitive::Int)]),
        other => panic!("expected `Trie<int>`, got {other:?}"),
    }
    assert_eq!(ty_at(&src, "wrap<int, string>(1)"), Ty::Prim(Primitive::String));
    let got = codes(&src);
    assert_eq!(got.iter().map(|(c, _)| *c).collect::<Vec<_>>(), ["E0204", "E0211"], "{got:?}");
    assert_no_foreign_params(&src);
}

/// Adversarial 3: an annotated `let` compares the result with the
/// annotation. `Trie<?>` fits `Trie<int>`, and is still not a `string`.
#[test]
fn an_annotated_let_is_compared_against_the_annotation() {
    let src = format!(
        "module m\n{TRIE}pub fn f() -> int {{\n  let t: Trie<int> = empty()\n  let u = insert(t, \"k\", \"s\")\n  let s: string = empty()\n  return 1\n}}\n"
    );
    let got = codes(&src);
    assert_eq!(got.iter().map(|(c, _)| *c).collect::<Vec<_>>(), ["E0211", "E0204"], "{got:?}");
    assert_no_foreign_params(&src);
}

/// The invariant inside a generic body: the body's own `T` is in scope and
/// stays in the result, while the callee's unbound `B` does not.
#[test]
fn a_generic_body_keeps_its_own_parameter_and_drops_the_callee_one() {
    let src = format!(
        "module m\n{WRAP}{TRIE}pub fn g<T>(x: T) -> Trie<T> {{\n  let y = wrap(x)\n  let t = insert(empty(), \"k\", x)\n  return t\n}}\n"
    );
    assert_eq!(ty_at(&src, "wrap(x)"), Ty::Unknown);
    assert_eq!(codes(&src), vec![]);
    assert_no_foreign_params(&src);
}

/// G735 (record 311a): the union a `match` recovers from its arms for an
/// undecided scrutinee is not written as the scrutinee's type, and the arms
/// are still counted against it. G735's ambient hand program and `wrap(1)`
/// each pass with both arms and draw E0200 with `Empty` dropped; the call
/// itself stays undecided. Seed 236 program 3760 left this list with G344
/// (0.1.255): `Circle(2)` is a `Shape`, so `T` binds it through the field
/// and the record given for `U: T` is E0211 at its argument, where `tsc`
/// refuses it (TS2353). Seed 236 program 4718 left this
/// list with G724: its `Box<U>` field gives `U` the candidate `bool`, which
/// the bound `U: T` refuses against `T`'s binding `string`, so it is E0211 at
/// that argument, where `tsc` refuses it (TS2322).
#[test]
fn arms_are_counted_against_the_recovered_union_without_typing_the_call() {
    let head = "module m\n\
        type Shape = Circle(number) | Empty\n\
        type Box<T> = { v: T }\n\
        type LooseArr = extern_ts(\"any[]\")\n\
        const S: string = \"s\"\n\
        fn loose_arr() -> LooseArr {\n  return extern_ts(\"[]\")\n}\n";
    let calls = [
        ("fn g<T>(p0: T) -> T {\n  return p0\n}\n", "g(loose_arr())"),
        (WRAP, "wrap(1)"),
    ];
    for (decl, call) in calls {
        let whole = format!(
            "{head}{decl}pub fn site() -> number {{\n  let r = match {call} {{\n    Circle(k) => 0,\n    Empty => 1,\n  }}\n  return r\n}}\n"
        );
        assert_eq!(codes(&whole), vec![], "{whole}");
        assert_eq!(ty_at(&whole, call), Ty::Unknown, "{whole}");
        let missing = format!(
            "{head}{decl}pub fn site() -> number {{\n  let r = match {call} {{\n    Circle(k) => 0,\n  }}\n  return r\n}}\n"
        );
        let got = codes(&missing);
        assert_eq!(got.iter().map(|(c, _)| *c).collect::<Vec<_>>(), ["E0200"], "{missing}\n{got:?}");
    }
    let p4718 = format!(
        "{head}fn g<T: unknown, U: T>(p0: Nullable<T>, p1: Box<U>) -> U {{\n  return extern_ts(\"undefined as any\")\n}}\n\
         pub fn site() -> number {{\n  let r = match g(S, {{ v: true, }}) {{\n    Circle(k) => 0,\n    Empty => 1,\n  }}\n  return r\n}}\n"
    );
    let got = codes(&p4718);
    assert_eq!(got.iter().map(|(c, _)| *c).collect::<Vec<_>>(), ["E0211"], "{p4718}\n{got:?}");
}
