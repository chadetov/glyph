//! G889: a string literal written as the key of a read, `r["zz"]`, on a
//! record whose fields do not include it is E0210, as `r.zz` is, and any
//! string literal on a tagged union is E0210, since a union has no members
//! (G731). Reported at the key.
//!
//! Every record refusal below is one `tsc` makes (TS7053). A key the record
//! declares, a `Record<K, V>` map and a key that is not a written literal are
//! left to the rules they had.

use glyph_resolver::{build_prelude, collect_module_symbols, resolve_module};
use glyph_typechecker::{assign_types, TypeError};

fn errors_of(src: &str) -> Vec<TypeError> {
    let m = glyph_parser::parse(src).expect("parse failed");
    let syms = collect_module_symbols(&m).unwrap();
    let prelude = build_prelude();
    let (resolved, _errs) = resolve_module(&m, syms, &prelude);
    let (_tm, errs) = assign_types(&m, &resolved, &prelude);
    errs
}

/// Each error as `(code, line, message)`, warnings about unused names left
/// out. Lines are 1-based.
fn diags(src: &str) -> Vec<(&'static str, usize, String)> {
    errors_of(src)
        .into_iter()
        .filter(|e| !matches!(e.code(), "E0107" | "E0112"))
        .map(|e| {
            let line = src[..e.span().start as usize].matches('\n').count() + 1;
            (e.code(), line, e.to_string())
        })
        .collect()
}

const DECLS: &str = "module m\n\
                     type Rec = { name: string, n: number, opt?: string }\n\
                     type Shape = Circle(number) | Empty\n\
                     interface Named { name: string }\n";

/// The gap's probe: `r["zz"]` on a `Rec` and `s["n"]` on a `Shape`, each
/// E0210 at the key, the record's naming its fields.
#[test]
fn g889_probe() {
    let src = format!(
        "{DECLS}pub fn f(r: Rec, s: Shape) -> void {{\n  let _a = r[\"zz\"]\n  let _b = s[\"n\"]\n}}\n"
    );
    assert_eq!(
        diags(&src),
        vec![
            ("E0210", 6, "type `Rec` has no field `zz`; did you mean `n`?".to_string()),
            ("E0210", 7, "type `Shape` has no field `n`: a tagged union has no members".to_string()),
        ]
    );
    let errs = errors_of(&src);
    let rec = errs.iter().find(|e| e.code() == "E0210").unwrap();
    assert_eq!(
        rec.alternatives(),
        Some(vec!["name".to_string(), "n".to_string(), "opt".to_string()])
    );
    assert_eq!(rec.span().start, src.find("\"zz\"").unwrap() as u32);
}

/// A key the record declares, optional or not, is accepted, through an
/// interface and through a type parameter's record bound as well. An
/// optional field read by index is held to D102 as `r.opt` is, so it is
/// given its default with `??`.
#[test]
fn a_declared_key_is_accepted() {
    let src = format!(
        "{DECLS}pub fn f<T: Rec>(r: Rec, i: Named, x: T) -> void {{\n  let _a = r[\"name\"]\n  let _b = r[\"opt\"] ?? \"\"\n  let _c = i[\"name\"]\n  let _d = x[\"n\"]\n}}\n"
    );
    assert_eq!(diags(&src), vec![]);
}

/// An interface and a bounded type parameter are judged as the dot form
/// judges them; `tsc` refuses each (TS7053).
#[test]
fn an_interface_and_a_bound_are_judged() {
    let src = format!(
        "{DECLS}pub fn f<T: Rec>(i: Named, x: T) -> void {{\n  let _a = i[\"zz\"]\n  let _b = x[\"zz\"]\n}}\n"
    );
    let got: Vec<(&str, usize)> = diags(&src).into_iter().map(|(c, l, _)| (c, l)).collect();
    assert_eq!(got, vec![("E0210", 6), ("E0210", 7)]);
}

/// A map keeps its own rule. A key that is not a written literal is
/// G899's (`tests/index_access.rs`).
#[test]
fn a_map_is_left_alone() {
    let src = format!(
        "{DECLS}pub fn f(m: Record<string, number>) -> void {{\n  let _a = record.get(m, \"zz\")\n}}\n"
    );
    assert!(diags(&src).iter().all(|(c, _, _)| *c != "E0210"), "{:?}", diags(&src));
}
