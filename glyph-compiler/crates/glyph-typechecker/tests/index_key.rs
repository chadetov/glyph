//! G511 (decision record 201, D79): the key of an index expression, read or
//! written, is compared with the container's key type. `K` on a
//! `Record<K, V>` map, `number` on an `Array<E>`. A wrong key is E0204 at
//! the key, with a note naming the key type.
//!
//! Every refusal below is one `tsc` makes: TS7053 or TS7015, and TS2538 for
//! a key that is no index type at all, at a write and at a read alike, since
//! a read is emitted as `c[__glyph_key(c, k)]` (G576). The accepted cases
//! are ones `tsc` accepts at the read and the write the emitter produces.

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

fn mismatch(expected: &str, found: &str) -> String {
    format!("type mismatch: expected `{expected}`, found `{found}`")
}

/// Record 201's probe `key.glyph`: the map write, the read E0224 lets
/// through because `V` is `unknown`, and the array write are E0204 each,
/// underlined at the key. The write of a key the union holds is accepted.
#[test]
fn record_201_probe() {
    let src = "module key\n\
               \n\
               type Mode = \"read\" | \"write\"\n\
               \n\
               pub fn a(m: Record<Mode, number>, u: Record<Mode, unknown>, v: Array<string>) -> number {\n\
               \x20 mut m[\"exec\"] = 2\n\
               \x20 mut m[\"read\"] = 2\n\
               \x20 let x = u[\"exec\"]\n\
               \x20 mut v[\"a\"] = \"x\"\n\
               \x20 return 0\n\
               }\n";
    assert_eq!(
        diags(src),
        vec![
            ("E0204", 6, mismatch("Mode", "\"exec\"")),
            ("E0204", 8, mismatch("Mode", "\"exec\"")),
            ("E0204", 9, mismatch("number", "string")),
        ]
    );
    let errs = errors_of(src);
    let keys: Vec<&TypeError> = errs.iter().filter(|e| e.code() == "E0204").collect();
    assert_eq!(keys[0].note().as_deref(), Some("`m`'s keys are `Mode`"));
    assert_eq!(keys[1].note().as_deref(), Some("`u`'s keys are `Mode`"));
    assert_eq!(keys[2].note().as_deref(), Some("an array is indexed by a number"));
    assert_eq!(keys[0].alternatives(), Some(vec!["read".to_string(), "write".to_string()]));
    // Underlined at the key, not the whole index expression.
    let at = src.find("\"exec\"").unwrap() as u32;
    assert_eq!(keys[0].span().start, at);
}

/// A key of the wrong type read from a map whose `V` is not `unknown` is two
/// mistakes, and both are reported: E0224 for the read that may be absent
/// and E0204 for the key the map cannot hold.
#[test]
fn a_wrong_key_on_a_guessed_read_is_reported_beside_e0224() {
    let src = "module k\ntype Mode = \"read\" | \"write\"\npub fn f(m: Record<Mode, number>) -> unknown {\n  return m[\"exec\"]\n}\n";
    let codes: Vec<&str> = diags(src).iter().map(|d| d.0).collect();
    assert_eq!(codes, ["E0204", "E0224"]);
}

/// A key held in a name is judged by its type: a `string` is not a `Mode`
/// (TS7053), and an array is not indexed by one (TS7015).
#[test]
fn a_key_held_in_a_name_is_judged_by_its_type() {
    let src = "module k\n\
               type Mode = \"read\" | \"write\"\n\
               pub fn f(m: Record<Mode, number>, v: Array<string>, s: string, b: bool) -> number {\n\
               \x20 mut m[s] = 1\n\
               \x20 mut v[s] = \"x\"\n\
               \x20 mut v[b] = \"x\"\n\
               \x20 return 0\n\
               }\n";
    assert_eq!(
        diags(src),
        vec![
            ("E0204", 4, mismatch("Mode", "string")),
            ("E0204", 5, mismatch("number", "string")),
            ("E0204", 6, mismatch("number", "bool")),
        ]
    );
}

/// A map keyed by `string` takes any string and a number, as `keyof` of a
/// string index signature holds both; a `bool` is no index type (TS2538).
#[test]
fn a_string_keyed_map_takes_strings_and_numbers() {
    let src = "module k\n\
               pub fn f(m: Record<string, number>, s: string, n: number, i: int, b: bool) -> number {\n\
               \x20 mut m[s] = 1\n\
               \x20 mut m[\"any\"] = 1\n\
               \x20 mut m[n] = 1\n\
               \x20 mut m[i] = 1\n\
               \x20 mut m[b] = 1\n\
               \x20 return 0\n\
               }\n";
    assert_eq!(diags(src), vec![("E0204", 7, mismatch("string | number", "bool"))]);
}

/// A string literal that is a numeric name (TypeScript's test,
/// `String(Number(s)) === s`) is not judged on an array or a number-keyed
/// map: `tsc` reads it as the numeric property. `"NaN"` and `"Infinity"`
/// are numeric names. A literal that only parses as a number (`"01"`,
/// `"1e3"`, `"-0"`) is not one, and `tsc` refuses it with TS7015 (record
/// 210, probes `g511b/` and `g511c/`, against `tsc` 6.0.3).
#[test]
fn a_numeric_name_is_the_numeric_property() {
    let src = "module k\n\
               pub fn f(v: Array<string>, rn: Record<number, string>) -> number {\n\
               \x20 mut v[\"Infinity\"] = \"x\"\n\
               \x20 mut v[\"NaN\"] = \"x\"\n\
               \x20 mut v[\"-Infinity\"] = \"x\"\n\
               \x20 mut v[\"1e+21\"] = \"x\"\n\
               \x20 mut v[\"-1\"] = \"x\"\n\
               \x20 mut v[\"1.5\"] = \"x\"\n\
               \x20 mut rn[\"Infinity\"] = \"x\"\n\
               \x20 mut rn[\"1\"] = \"x\"\n\
               \x20 mut v[\"01\"] = \"x\"\n\
               \x20 mut v[\"1e3\"] = \"x\"\n\
               \x20 mut v[\"-0\"] = \"x\"\n\
               \x20 mut v[\"1e21\"] = \"x\"\n\
               \x20 mut rn[\"01\"] = \"x\"\n\
               \x20 return 0\n\
               }\n";
    assert_eq!(
        diags(src),
        vec![
            ("E0204", 11, mismatch("number", "string")),
            ("E0204", 12, mismatch("number", "string")),
            ("E0204", 13, mismatch("number", "string")),
            ("E0204", 14, mismatch("number", "string")),
            ("E0204", 15, mismatch("number", "string")),
        ]
    );
}

/// The key type is read through aliases, of the map and of the key, and the
/// message names it as declared. A string literal that is a numeric name is
/// not judged on an array: `tsc` writes `ns["0"]` as the numeric property.
#[test]
fn the_key_type_is_read_through_aliases() {
    let src = "module k\n\
               type Mode = \"read\" | \"write\"\n\
               type Perms = Record<Mode, bool>\n\
               type Ix = number\n\
               type Names = Array<string>\n\
               pub fn f(p: Perms, ns: Names, i: Ix) -> number {\n\
               \x20 mut p[\"read\"] = true\n\
               \x20 mut p[\"exec\"] = true\n\
               \x20 mut ns[i] = \"x\"\n\
               \x20 mut ns[\"0\"] = \"x\"\n\
               \x20 mut ns[\"a\"] = \"x\"\n\
               \x20 return 0\n\
               }\n";
    assert_eq!(
        diags(src),
        vec![
            ("E0204", 8, mismatch("Mode", "\"exec\"")),
            ("E0204", 11, mismatch("number", "string")),
        ]
    );
}

/// Accepted: a number on an array, an array's own member by name (`keyof
/// E[]` holds it), a key the union holds held in a name, and a key whose
/// type the checker does not know.
#[test]
fn keys_tsc_accepts_are_accepted() {
    let src = "module k\n\
               type Mode = \"read\" | \"write\"\n\
               pub fn f(m: Record<Mode, number>, v: Array<string>, k: Mode, i: int, x: unknown) -> number {\n\
               \x20 mut m[k] = 1\n\
               \x20 mut v[i] = \"x\"\n\
               \x20 mut v[0] = \"x\"\n\
               \x20 let n = v[\"length\"]\n\
               \x20 return 0\n\
               }\n";
    assert_eq!(diags(src), vec![]);
}

/// A map keyed by a type parameter is not judged: the key domain is not
/// known until the call.
#[test]
fn a_map_keyed_by_a_type_parameter_is_not_judged() {
    let src = "module k\n\
               pub fn f<K: string>(m: Record<K, number>, k: K) -> number {\n\
               \x20 mut m[k] = 1\n\
               \x20 return 0\n\
               }\n";
    assert!(!diags(src).iter().any(|d| d.0 == "E0204"), "{:?}", diags(src));
}

/// The key of an index reached through a field is judged, on a write and on
/// the array index the write's target goes through. An element read by
/// index (`g[0]["exec"]`) is typed as its element by G439; until then its
/// map is undecided and its key is not judged.
#[test]
fn an_index_reached_through_a_field_is_judged() {
    let src = "module k\n\
               type Mode = \"read\" | \"write\"\n\
               type Cfg = { modes: Record<Mode, number>, names: Array<string> }\n\
               pub fn f(c: Cfg, g: Array<Record<Mode, number>>) -> number {\n\
               \x20 mut c.modes[\"exec\"] = 1\n\
               \x20 mut c.names[\"a\"] = \"x\"\n\
               \x20 mut g[\"a\"][\"read\"] = 1\n\
               \x20 return 0\n\
               }\n";
    assert_eq!(
        diags(src),
        vec![
            ("E0204", 5, mismatch("Mode", "\"exec\"")),
            ("E0204", 6, mismatch("number", "string")),
            ("E0204", 7, mismatch("number", "string")),
        ]
    );
    let errs = errors_of(src);
    assert_eq!(errs[0].note().as_deref(), Some("`c.modes`'s keys are `Mode`"));
}
