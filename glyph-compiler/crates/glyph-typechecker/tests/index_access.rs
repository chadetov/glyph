//! G899: an index on a decided receiver, read or written, is judged by the
//! members the receiver has, and a record's field read by index has the
//! field's type.
//!
//! Every refusal below is one `tsc` makes: TS7053 on a record, an
//! interface, a tagged union and `Option`, TS7015 on a `string`, and TS2322
//! where a field read by index meets a declared type it does not fit.
//! `Option` and the tagged-union rows are G731's, which `tsc` accepts when
//! the key is the encoding's `tag` or `value`.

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

/// Each error as `(code, message)`, warnings about unused names left out.
fn diags(body: &str) -> Vec<(&'static str, String)> {
    let src = format!("{DECLS}{body}\n");
    errors_of(&src)
        .into_iter()
        .filter(|e| !matches!(e.code(), "E0107" | "E0112"))
        .map(|e| (e.code(), e.to_string()))
        .collect()
}

fn codes(body: &str) -> Vec<&'static str> {
    diags(body).into_iter().map(|(c, _)| c).collect()
}

const DECLS: &str = "module m\n\
                     type Rec = { name: string, n: number, opt?: string, }\n\
                     type Shape = Circle(number) | Empty\n\
                     interface Named { name: string, age: number, }\n\
                     type Key = \"name\" | \"n\"\n\
                     type Bad = \"name\" | \"zz\"\n";

/// The gap's probe: a field read by index has the field's type, so a
/// mismatch downstream is E0204, as `r.name` would be.
#[test]
fn g899_probe() {
    assert_eq!(codes("pub fn f(r: Rec) -> number { return r[\"name\"] }"), ["E0204"]);
    assert_eq!(codes("pub fn f(r: Rec) -> string { return r[\"name\"] }"), Vec::<&str>::new());
    assert_eq!(codes("pub fn f(r: Named) -> number { return r[\"age\"] }"), Vec::<&str>::new());
    assert_eq!(codes("pub fn f<T: Rec>(r: T) -> number { return r[\"name\"] }"), ["E0204"]);
}

/// A key typed `string` on a record, an interface or a bound is E0210 with
/// the string-index message, read and written.
#[test]
fn a_string_key_on_a_record_is_refused() {
    let want = "type `Rec` cannot be indexed by a `string`: a record has no string index; read a field, or use a `Record` map";
    assert_eq!(diags("pub fn f(r: Rec, k: string) -> void { let _v = r[k] }"), vec![("E0210", want.to_string())]);
    assert_eq!(codes("pub fn f(r: Rec, k: string) -> void { mut r[k] = 1 }"), ["E0210"]);
    assert_eq!(codes("pub fn f(r: Named, k: string) -> void { let _v = r[k] }"), ["E0210"]);
    assert_eq!(codes("pub fn f<T: Rec>(r: T, k: string) -> void { let _v = r[k] }"), ["E0210"]);
}

/// A key typed as a literal union must name fields; the first member that
/// does not is named. One whose members are all fields is accepted.
#[test]
fn a_literal_union_key_names_fields() {
    assert_eq!(
        diags("pub fn f(r: Rec, k: Bad) -> void { let _v = r[k] }"),
        vec![("E0210", "type `Rec` has no field `zz`".to_string())]
    );
    assert_eq!(codes("pub fn f(r: Rec, k: Key) -> void { let _v = r[k] }"), Vec::<&str>::new());
    assert_eq!(codes("pub fn f(r: Rec, k: Bad) -> void { mut r[k] = \"a\" }"), ["E0210"]);
}

/// A union key over fields of one type has that type, and one over fields
/// of different types is left undecided.
#[test]
fn a_union_key_has_the_join_of_its_fields() {
    let src = "type Two = { a: string, b: string, n: number, }\ntype AB = \"a\" | \"b\"\ntype AN = \"a\" | \"n\"\n";
    assert_eq!(codes(&format!("{src}pub fn f(r: Two, k: AB) -> number {{ return r[k] }}")), ["E0204"]);
    assert_eq!(codes(&format!("{src}pub fn f(r: Two, k: AB) -> string {{ return r[k] }}")), Vec::<&str>::new());
    assert_eq!(codes(&format!("{src}pub fn f(r: Two, k: AN) -> bool {{ return r[k] }}")), Vec::<&str>::new());
}

/// A written key that is not a field is E0210 on a write as on a read, and
/// a write to a field is held to the field's type.
#[test]
fn a_write_is_judged() {
    assert_eq!(
        diags("pub fn f(r: Rec) -> void { mut r[\"zz\"] = 1 }"),
        vec![("E0210", "type `Rec` has no field `zz`; did you mean `n`?".to_string())]
    );
    assert_eq!(codes("pub fn f(r: Rec) -> void { mut r[\"name\"] = 1 }"), ["E0204"]);
    assert_eq!(codes("pub fn f(r: Rec) -> void { mut r[\"name\"] = \"a\" }"), Vec::<&str>::new());
    assert_eq!(codes("pub fn f(r: Named) -> void { mut r[\"age\"] = \"a\" }"), ["E0204"]);
}

/// A field declared `f?:` is not typed on a read, since the read may be
/// absent (D102).
#[test]
fn an_optional_field_read_is_left_undecided() {
    assert_eq!(codes("pub fn f(r: Rec) -> number { return r[\"opt\"] ?? 0 }"), Vec::<&str>::new());
}

/// A string: `"length"` is a `number`, a numeric name is a position, and any
/// other name is E0210 as the dot form gives it. A `string` key is E0210.
#[test]
fn a_string_receiver_is_judged() {
    assert_eq!(codes("pub fn f(s: string) -> number { return s[\"length\"] }"), Vec::<&str>::new());
    assert_eq!(codes("pub fn f(s: string) -> string { return s[\"length\"] }"), ["E0204"]);
    assert_eq!(codes("pub fn f(s: string) -> void { let _v = s[\"0\"] }"), Vec::<&str>::new());
    assert_eq!(codes("pub fn f(s: string) -> void { let _v = s[\"zz\"] }"), ["E0210"]);
    assert_eq!(
        diags("pub fn f(s: string, k: string) -> void { let _v = s[k] }"),
        vec![("E0210", "type `string` cannot be indexed by a `string`: a string is indexed by a number".to_string())]
    );
}

/// An array keeps G511's key rule, and `"length"` on it is a `number`,
/// where it used to be read as the element.
#[test]
fn an_array_length_is_a_number() {
    assert_eq!(codes("pub fn f(xs: Array<string>) -> number { return xs[\"length\"] }"), Vec::<&str>::new());
    assert_eq!(codes("pub fn f(xs: Array<string>) -> string { return xs[\"length\"] }"), ["E0204"]);
    assert_eq!(codes("pub fn f(xs: Array<string>) -> void { let _v = xs[\"zz\"] }"), ["E0204"]);
}

/// `Option`, `Result` and a tagged union have no members: a written key, a
/// union key and a `string` key are E0210, read and written.
#[test]
fn a_union_receiver_is_refused() {
    assert_eq!(codes("pub fn f(o: Option<number>) -> void { let _v = o[\"tag\"] }"), ["E0210"]);
    assert_eq!(codes("pub fn f(o: Result<number, string>) -> void { let _v = o[\"value\"] }"), ["E0210"]);
    assert_eq!(codes("pub fn f(o: Option<number>) -> void { mut o[\"tag\"] = \"x\" }"), ["E0210"]);
    assert_eq!(codes("pub fn f(s: Shape) -> void { mut s[\"tag\"] = \"x\" }"), ["E0210"]);
    assert_eq!(codes("pub fn f(s: Shape, k: Key) -> void { let _v = s[k] }"), ["E0210"]);
    assert_eq!(
        diags("pub fn f(s: Shape, k: string) -> void { let _v = s[k] }"),
        vec![("E0210", "type `Shape` cannot be indexed by a `string`: a tagged union has no members".to_string())]
    );
}

/// A map, an undecided receiver and an undecided or numeric key are not
/// judged.
#[test]
fn undecided_receivers_and_keys_are_left_alone() {
    assert!(!codes("pub fn f(m: Record<string, number>, k: string) -> void { mut m[k] = 1 }").contains(&"E0210"));
    assert_eq!(codes("pub fn f<T>(x: T, k: string) -> void { print(\"x\") }"), Vec::<&str>::new());
    assert_eq!(codes("pub fn f(r: Rec, i: number) -> void { let _v = r[i] }"), Vec::<&str>::new());
}
