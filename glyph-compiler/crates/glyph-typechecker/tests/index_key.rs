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

// ----- G425: a string key naming a built-in method is E0234 -----

/// Each E0234 as `(line, message, help)`.
fn method_reads(src: &str) -> Vec<(usize, String, String)> {
    errors_of(src)
        .into_iter()
        .filter(|e| e.code() == "E0234")
        .map(|e| {
            let line = src[..e.span().start as usize].matches('\n').count() + 1;
            (line, e.to_string(), e.help().map(|h| h.into_owned()).unwrap_or_default())
        })
        .collect()
}

/// The coordinator's 0.1.200 probe (G425): `xs["push"](4)` on a `let`
/// binding passed both modes and changed the array with no `mut`, because
/// 0.1.200 emits the read as an element-access call that keeps its
/// receiver, where `xs.push(4)` is E0240. It is E0234's read in its index
/// spelling, and the help writes the dot call under `mut`.
#[test]
fn an_array_method_called_by_index_is_e0234() {
    let src = "module main\n\
               pub fn main() -> number {\n\
               \x20 let xs: Array<number> = [1, 2, 3]\n\
               \x20 xs[\"push\"](4)\n\
               \x20 return xs.length\n\
               }\n";
    assert_eq!(
        method_reads(src),
        vec![(
            4,
            "method `push` of `Array<number>` is called by index".to_string(),
            "Write `mut xs.push(4)`. A string index reads a key, and a method is reached with a dot, so a method call has one spelling to search for, and a call that changes its receiver is a `mut` statement (D5); `tsc` accepts the index form.".to_string(),
        )]
    );
    // Reported once, as E0234, and not as E0240 or a key mismatch beside it.
    assert_eq!(diags(src).len(), 1, "{:?}", diags(src));
}

/// Record 216's probes: a string method called by index, an array method
/// read by index and handed on, a number method, a receiver reached through
/// an alias, and a key held in a name whose type is a string-literal union
/// with a method among its members. A method that changes nothing gets no
/// `mut` in its help.
#[test]
fn every_builtin_receiver_and_key_spelling_is_judged() {
    let src = "module k\n\
               type Nums = Array<number>\n\
               type M = \"push\" | \"length\"\n\
               pub fn f(s: string, xs: Array<number>, n: number, ys: Nums, k: M) -> number {\n\
               \x20 let t = s[\"toUpperCase\"]()\n\
               \x20 let g = xs[\"map\"]\n\
               \x20 let u = n[\"toFixed\"](2)\n\
               \x20 let zs = ys[\"slice\"](0)\n\
               \x20 let h = xs[k]\n\
               \x20 return 0\n\
               }\n";
    let found = method_reads(src);
    let heads: Vec<(usize, &str)> = found.iter().map(|(l, m, _)| (*l, m.as_str())).collect();
    assert_eq!(
        heads,
        vec![
            (5, "method `toUpperCase` of `string` is called by index"),
            (6, "method `map` of `Array<number>` is read by index without being called"),
            (7, "method `toFixed` of `number` is called by index"),
            (8, "method `slice` of `Nums` is called by index"),
            (9, "method `push` of `Array<number>` is read by index without being called"),
        ]
    );
    assert_eq!(
        found[0].2,
        "Write `s.toUpperCase()`. A string index reads a key, and a method is reached with a dot, so a method call has one spelling to search for; `tsc` accepts the index form."
    );
    assert!(found[1].2.starts_with("Read the method with a dot and call it where it is read, `xs.map(...)`."), "{}", found[1].2);
    assert!(found[2].2.starts_with("Write `n.toFixed(2)`."), "{}", found[2].2);
    assert!(found[3].2.starts_with("Write `ys.slice(0)`."), "{}", found[3].2);
    // A method that changes its receiver, read without a call, is written
    // back as the `mut` statement: a call in a value position is E0240.
    assert!(found[4].2.starts_with("Write `mut xs.push(...)`."), "{}", found[4].2);
}

/// Record 218's probe `c`: a key whose type can name two methods has no one
/// call to write back, so the help says to call the method by name and
/// choose with a `match`.
#[test]
fn a_key_that_can_name_two_methods_gets_the_by_name_help() {
    let src = "module k\n\
               type M = \"push\" | \"unshift\"\n\
               pub fn f(xs: Array<number>, m: M) -> number {\n\
               \x20 xs[m](4)\n\
               \x20 return 0\n\
               }\n";
    let found = method_reads(src);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].1, "method `push` of `Array<number>` is called by index");
    assert!(
        found[0].2.starts_with("The key can name `push` or `unshift`, so no one call replaces it: call the method by name with a dot, `mut xs.push(...)`, and choose between the methods with a `match` on the key."),
        "{}",
        found[0].2
    );
}

/// Record 218: a stdlib state holder's members are methods too. An
/// index-spelled `add` on a `set.Set` is E0234 with the `mut` statement,
/// and a reader gets the plain call.
#[test]
fn a_set_member_by_index_is_e0234() {
    let src = "module k\n\
               import std/set\n\
               pub fn f() -> number {\n\
               \x20 let seen = set.create<string>()\n\
               \x20 seen[\"add\"](\"a\")\n\
               \x20 let n = seen[\"size\"]()\n\
               \x20 return n\n\
               }\n";
    let found = method_reads(src);
    let pairs: Vec<(usize, &str)> = found.iter().map(|(l, m, _)| (*l, m.as_str())).collect();
    assert_eq!(
        pairs,
        vec![
            (5, "method `add` of `set.Set<string>` is called by index"),
            (6, "method `size` of `set.Set<string>` is called by index"),
        ]
    );
    assert!(found[0].2.starts_with("Write `mut seen.add(\"a\")`."), "{}", found[0].2);
    assert!(found[1].2.starts_with("Write `seen.size()`."), "{}", found[1].2);
}

/// A record field holding a function is a key of a record, not a built-in
/// method, and is not this rule's (record 218).
#[test]
fn a_function_field_called_by_index_is_not_e0234() {
    let src = "module k\n\
               type R = { f: fn(number) -> number }\n\
               pub fn g(r: R) -> number {\n\
               \x20 return r[\"f\"](1)\n\
               }\n";
    assert!(method_reads(src).is_empty(), "{:?}", diags(src));
}

/// Not this rule's: a data property (`length`), a numeric name, a key of a
/// `Record` map that spells a method's name (a key, not a method), a write
/// of one, and the dot calls themselves.
#[test]
fn a_key_that_names_no_method_is_not_e0234() {
    let src = "module k\n\
               pub fn f(xs: Array<number>, v: Array<string>, s: string, rs: Record<string, unknown>, rn: Record<string, number>) -> number {\n\
               \x20 let n = xs[\"length\"]\n\
               \x20 let m = s[\"length\"]\n\
               \x20 let x = v[\"0\"]\n\
               \x20 let r = rs[\"push\"]\n\
               \x20 mut rn[\"push\"] = 2\n\
               \x20 mut xs.push(1)\n\
               \x20 let up = s.toUpperCase()\n\
               \x20 return 0\n\
               }\n";
    assert_eq!(diags(src), vec![]);
    // A read of a `Record<string, number>` is E0224's guess, as before, and
    // not a method read.
    let guessed = "module k\npub fn f(rs: Record<string, number>) -> number {\n  return rs[\"push\"]\n}\n";
    let codes: Vec<&str> = diags(guessed).iter().map(|d| d.0).collect();
    assert_eq!(codes, vec!["E0224"]);
}

/// Record 218 names `bool` among the receivers. Its methods are generated
/// rows like the others, so `b["toString"]()` is E0234 with the dot call.
#[test]
fn a_bool_method_by_index_is_e0234() {
    let src = "module k\n\
               pub fn f(b: bool) -> string {\n\
               \x20 return b[\"toString\"]()\n\
               }\n";
    let found = method_reads(src);
    assert_eq!(found.len(), 1, "{:?}", diags(src));
    assert_eq!(found[0].1, "method `toString` of `bool` is called by index");
    assert!(found[0].2.starts_with("Write `b.toString()`."), "{}", found[0].2);
}

/// Record 221, fix 2: a type parameter's array is printed with the
/// parameter named, `Array<T>`, and a receiver typed by a bounded parameter
/// is named with the bound it is read through.
#[test]
fn a_type_parameter_receiver_is_printed_by_name() {
    let src = "module k\n\
               pub fn g<T: Array<number>>(xs: T) -> number {\n\
               \x20 xs[\"push\"](1)\n\
               \x20 return 0\n\
               }\n\
               pub fn h<T>(xs: Array<T>, v: T) -> number {\n\
               \x20 xs[\"push\"](v)\n\
               \x20 return 0\n\
               }\n";
    let found: Vec<(usize, String)> = method_reads(src).into_iter().map(|(l, m, _)| (l, m)).collect();
    assert_eq!(
        found,
        vec![
            (3, "method `push` of `T` (an `Array<number>`) is called by index".to_string()),
            (7, "method `push` of `Array<T>` is called by index".to_string()),
        ]
    );
}

/// Record 221, fix 1: on a receiver that is not a place, a mutating
/// method's help is E0240's bind-first help, never a `mut` statement E0240
/// refuses. A place keeps the `mut` statement.
#[test]
fn a_receiver_that_is_not_a_place_gets_the_bind_first_help() {
    let src = "module k\n\
               type B = { xs: Array<number> }\n\
               fn mk() -> Array<number> {\n\
               \x20 return [1]\n\
               }\n\
               pub fn f(b: B) -> number {\n\
               \x20 b.xs[\"push\"](1)\n\
               \x20 mk()[\"push\"](2)\n\
               \x20 mk()[\"slice\"](0)\n\
               \x20 return 0\n\
               }\n";
    let helps: Vec<String> = method_reads(src).into_iter().map(|(_, _, h)| h).collect();
    assert!(helps[0].starts_with("Write `mut b.xs.push(1)`."), "{}", helps[0]);
    assert!(
        helps[1].starts_with("Bind the array with `let` first, `let ys = mk()`, then write `mut ys.push(2)`."),
        "{}",
        helps[1]
    );
    // A method that changes nothing is called on the value as it is.
    assert!(helps[2].starts_with("Write `mk().slice(0)`."), "{}", helps[2]);
}
