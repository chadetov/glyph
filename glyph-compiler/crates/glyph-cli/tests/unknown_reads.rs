//! A member read, an index or a call on a value whose type is `unknown` is
//! E0265 (G381, D65).
//!
//! `tsc` refuses each of them (TS18046, TS2571), so before this only a full
//! `check` saw them, and the editor, MCP and the applyEdit gate, which run
//! without `tsc`, did not. Only the declared `unknown` is judged: the written
//! word, a second name of it, a slot or field declared `unknown`, and
//! `json.parse(text)`'s unchecked `Ok`. A value the checker has no type for
//! (an `extern_ts` or `typeof` type, a lambda parameter nothing typed, a join
//! with an undecided member) is not `unknown`, and is never refused here.

mod support;

use serde_json::Value;
use std::path::Path;
use std::process::Command;

fn unique_tmp(prefix: &str) -> support::Scratch {
    let dir = support::Scratch::new(&format!("glyph_unknown_reads_{prefix}"));
    std::fs::create_dir_all(dir.join("src")).expect("create temp dir");
    dir
}

fn project(prefix: &str, src: &str) -> support::Scratch {
    let dir = unique_tmp(prefix);
    std::fs::write(dir.join("src").join("main.glyph"), src).expect("write module");
    dir
}

/// `check --json` on the project, `tsc` included unless `no_tsc`.
fn check(dir: &Path, no_tsc: bool) -> Value {
    let mut args = vec!["check", "--no-test", "--json"];
    if no_tsc {
        args.push("--no-tsc");
    }
    args.push("src");
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .args(&args)
        .output()
        .expect("run glyph check");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    serde_json::from_str(&text).unwrap_or_else(|e| {
        panic!("check did not print JSON ({e}):\n{text}\n{}", String::from_utf8_lossy(&out.stderr))
    })
}

/// Every error in `src`, checked without `tsc`, as `(code, message, help)`.
fn refusals(src: &str) -> Vec<(String, String, String)> {
    check(&project("r", src), true)["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d["severity"] == "error")
        .map(|d| {
            (
                d["code"].as_str().unwrap_or("").to_string(),
                d["message"].as_str().unwrap_or("").to_string(),
                d["help"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

/// `src` has no error, under the full check (`tsc` included) unless
/// `no_tsc`.
fn assert_accepted(label: &str, src: &str, no_tsc: bool) {
    let v = check(&project(label, src), no_tsc);
    let errors: Vec<&Value> = v["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d["severity"] == "error")
        .collect();
    assert!(errors.is_empty(), "{label}: expected no errors:\n{src}\n{v:#}");
}

/// A module declaring `Blob`, `Box`, `Loose` and `loose()`, then `body`.
fn module(body: &str) -> String {
    format!(
        "module main\n\
         \n\
         import std/array\n\
         import std/json\n\
         import std/nullable\n\
         \n\
         type Blob = unknown\n\
         type Box = {{ inner: unknown, }}\n\
         type Loose = extern_ts(\"any\")\n\
         \n\
         pub fn loose() -> Loose {{\n\
         \x20 return extern_ts(\"({{ length: 3 }})\")\n\
         }}\n\
         \n\
         {body}"
    )
}

#[test]
fn a_member_read_on_parsed_json_is_refused_with_the_check_named() {
    let found = refusals(&module(
        "pub fn go(text: string) -> string {\n\
         \x20 return match json.parse(text) {\n\
         \x20   Ok(data) => data.usr.name,\n\
         \x20   Err(_) => \"\",\n\
         \x20 }\n\
         }\n",
    ));
    // One refusal for the chain: the node after it reads nothing.
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "E0265");
    assert_eq!(found[0].1, "`data` is `unknown`, so `.usr` cannot be read off it");
    assert!(found[0].2.contains("`json.parse<T>(text)`"), "{found:?}");
    assert!(found[0].2.contains("`is` pattern"), "{found:?}");
}

#[test]
fn every_declared_unknown_is_refused_at_its_read() {
    let cases = [
        ("v: unknown", "v.name", "`v` is `unknown`, so `.name` cannot be read off it"),
        ("v: unknown", "v[0]", "`v` is `unknown`, so it cannot be indexed"),
        ("v: unknown", "v()", "`v` is `unknown`, so it cannot be called"),
        ("v: unknown", "v.toString()", "`v` is `unknown`, so `.toString` cannot be read off it"),
        ("b: Blob", "b.size", "`b` is `Blob`, which is `unknown`, so `.size` cannot be read off it"),
        ("xs: Array<unknown>", "xs[0].name", "`xs[0]` is `unknown`, so `.name` cannot be read off it"),
        ("rs: Record<string, unknown>", "rs.k.inner", "`rs.k` is `unknown`, so `.inner` cannot be read off it"),
        ("b: Box", "b.inner.x", "`b.inner` is `unknown`, so `.x` cannot be read off it"),
        ("n: Nullable<unknown>", "n?.field ?? 1", "`n` is `unknown`, so `?.field` cannot be read off it"),
        // An array's own `concat` keeps the receiver's `T` whatever it is
        // given (record 234): `tsc` types `u.concat(x)` as `unknown[]`.
        ("xs: Array<unknown>", "xs.concat(loose())[0].length", "`xs.concat(loose())[0]` is `unknown`, so `.length` cannot be read off it"),
        // A decided default leaves the `??` the `unknown` it was (TS2571).
        ("n: Nullable<unknown>", "(n ?? \"x\").length", "`n ?? \"x\"`"),
    ];
    for (params, expr, message) in cases {
        let found = refusals(&module(&format!(
            "pub fn go({params}) -> unknown {{\n\
             \x20 return {expr}\n\
             }}\n"
        )));
        assert_eq!(found.len(), 1, "{params} / {expr}: {found:?}");
        assert_eq!(found[0].0, "E0265", "{params} / {expr}: {found:?}");
        if message.starts_with("`n ?? ") {
            assert!(found[0].1.ends_with("so `.length` cannot be read off it"), "{found:?}");
        } else {
            assert_eq!(found[0].1, message, "{params} / {expr}");
        }
    }
}

#[test]
fn a_lambda_parameter_a_slot_types_unknown_is_refused() {
    let found = refusals(&module(
        "fn each(f: fn(unknown) -> string) -> string {\n\
         \x20 return f(1)\n\
         }\n\
         \n\
         pub fn go() -> string {\n\
         \x20 return each(fn(x) { x.name })\n\
         }\n",
    ));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].1, "`x` is `unknown`, so `.name` cannot be read off it");
}

/// A parameter bounded by `unknown` is D58's, not D65's: the read is E0210
/// on `T` (G504), as `tsc` says TS2339 on `T`, and never E0265.
#[test]
fn a_parameter_bounded_by_unknown_is_the_rule_for_parameters() {
    let found = refusals(&module("pub fn go<T: unknown>(x: T) -> unknown { return x.name }\n"));
    let codes: Vec<&str> = found.iter().map(|f| f.0.as_str()).collect();
    assert_eq!(codes, ["E0210"], "{found:?}");
    assert_eq!(found[0].1, "type `T` has no field `name`");
}

/// An undecided value given for a whole callback slot gives no candidate,
/// as `tsc` infers nothing from `any` into a function type (record 249), so
/// `ap2(u, loose())` binds `unknown` from `u` and the read off it is E0265,
/// where `tsc` says TS18046.
#[test]
fn an_undecided_whole_callback_leaves_the_other_candidate_to_bind() {
    let found = refusals(&module(
        "fn ap2<T>(a: T, f: fn() -> T) -> T { return f() }\n\
         pub fn go(u: unknown) -> unknown {\n\
         \x20 let p = ap2(u, loose())\n\
         \x20 return p.length\n\
         }\n",
    ));
    let codes: Vec<&str> = found.iter().map(|f| f.0.as_str()).collect();
    assert_eq!(codes, ["E0265"], "{found:?}");
}

/// None of these is the declared `unknown`, so none is judged here; a full
/// `check` still runs `tsc` over each.
#[test]
fn a_value_the_checker_has_no_type_for_is_not_judged() {
    let cases = [
        // An `extern_ts` and a `typeof` type, `unknown` underneath or not.
        "type Raw = extern_ts(\"unknown\")\n\
         pub fn go(r: Raw) -> unknown { return r.length }\n",
        "const seed: unknown = 3\n\
         type Seed = typeof seed\n\
         pub fn go(s: Seed) -> unknown { return s.length }\n",
        "pub fn go() -> unknown { return loose().length }\n",
        // A lambda parameter no position typed.
        "pub fn go() -> bool {\n\
         \x20 let f = fn(x) { x.name }\n\
         \x20 let g = fn(y) { y[0] }\n\
         \x20 let h = fn(z) { z() }\n\
         \x20 return true\n\
         }\n",
        // A binding with an undecided candidate stays undecided (G675).
        "fn pick<T>(a: T, b: T) -> T { return b }\n\
         pub fn go(u: unknown) -> unknown {\n\
         \x20 let p = pick(u, loose())\n\
         \x20 let q = pick(loose(), u)\n\
         \x20 return p.length\n\
         }\n",
        // A `?` in a nested slot leaves the parameters it mentions undecided
        // (G676, record 233): `Array<T>` and `Option<T>`, in a user
        // function and in `array.concat`. The `?` is an `extern_ts("any[]")`,
        // which `tsc` reads as a candidate there; an `extern_ts("any")`
        // gives none since G864 (`an_any_in_a_nested_slot_is_refused_as_tsc_refuses_it`).
        "type LooseArr = extern_ts(\"any[]\")\n\
         fn la() -> LooseArr { return extern_ts(\"[]\") }\n\
         fn cat<T>(a: Array<T>, b: Array<T>) -> Array<T> { return b }\n\
         pub fn go(u: Array<unknown>) -> unknown {\n\
         \x20 let all = cat(u, la())\n\
         \x20 return all[0].length\n\
         }\n",
        "type LooseArr = extern_ts(\"any[]\")\n\
         fn la() -> LooseArr { return extern_ts(\"[]\") }\n\
         pub fn go(u: Array<unknown>) -> unknown {\n\
         \x20 let all = array.concat(u, la())\n\
         \x20 return all[0].length\n\
         }\n",
        "type LooseArr = extern_ts(\"any[]\")\n\
         fn la() -> LooseArr { return extern_ts(\"[]\") }\n\
         fn opt<T>(a: T, b: Option<T>) -> T { return a }\n\
         pub fn go(u: unknown) -> unknown {\n\
         \x20 let p = opt(u, la())\n\
         \x20 return p.length\n\
         }\n",
        // Joins with an undecided member: an array literal, `match` arms,
        // and a `??` default (record 220).
        "pub fn go(u: unknown) -> unknown {\n\
         \x20 let xs = [u, loose()]\n\
         \x20 let ys = [loose(), u]\n\
         \x20 let a = xs[0].length\n\
         \x20 return ys[0].length\n\
         }\n",
        "pub fn go(u: unknown, flag: bool) -> unknown {\n\
         \x20 let v = match flag {\n\
         \x20   true => u,\n\
         \x20   false => loose(),\n\
         \x20 }\n\
         \x20 return v.length\n\
         }\n",
        "pub fn go(n: Nullable<unknown>) -> unknown {\n\
         \x20 let v = n ?? loose()\n\
         \x20 return v.length\n\
         }\n",
        // `Some` and `Ok` around an undecided value.
        "pub fn go() -> number {\n\
         \x20 let a = match Some(loose()) {\n\
         \x20   Some(v) => v.length,\n\
         \x20   None => 0,\n\
         \x20 }\n\
         \x20 let r: Result<Loose, string> = Ok(loose())\n\
         \x20 let b = match r {\n\
         \x20   Ok(v) => v.length,\n\
         \x20   Err(_) => 0,\n\
         \x20 }\n\
         \x20 return a\n\
         }\n",
    ];
    for (i, body) in cases.iter().enumerate() {
        let found = refusals(&module(body));
        assert!(found.is_empty(), "case {i}: expected no error:\n{body}\n{found:?}");
    }
}

#[test]
fn a_checked_or_passed_unknown_passes_both_checkers() {
    assert_accepted(
        "checked",
        &module(
            "type User = { name: string, }\n\
             \n\
             fn take(x: unknown) -> string {\n\
             \x20 return \"taken\"\n\
             }\n\
             \n\
             pub fn go(v: unknown, text: string) -> string {\n\
             \x20 let same = v == \"x\"\n\
             \x20 let t = take(v)\n\
             \x20 let n = match v {\n\
             \x20   is User => v.name,\n\
             \x20   else => string.from(v),\n\
             \x20 }\n\
             \x20 let p = match json.parse<User>(text) {\n\
             \x20   Ok(u) => u.name,\n\
             \x20   Err(_) => \"\",\n\
             \x20 }\n\
             \x20 return \"${same} ${t} ${n} ${p}\"\n\
             }\n",
        )
        .replace("import std/json\n", "import std/json\nimport std/string\n"),
        false,
    );
}

/// D99 judges an `unknown` operand of `&&` (E0264); a member read off one
/// is E0265 alone, since the read's node is left untyped.
#[test]
fn an_unknown_operand_is_d99s_and_a_read_off_one_is_e0265s() {
    let found = refusals(&module(
        "pub fn go(u: unknown, flag: bool) -> bool {\n\
         \x20 let a = u && flag\n\
         \x20 let b = u.on && flag\n\
         \x20 return a && b\n\
         }\n",
    ));
    let codes: Vec<&str> = found.iter().map(|f| f.0.as_str()).collect();
    assert_eq!(codes.iter().filter(|c| **c == "E0264").count(), 1, "{found:?}");
    assert_eq!(codes.iter().filter(|c| **c == "E0265").count(), 1, "{found:?}");
    assert_eq!(found.len(), 2, "{found:?}");
}

/// G839's side effects (record 319, section 2). G675's `ap(u, fn(x: Loose)
/// { .. })` and G745's C9c, `g(fn(x: Loose) { }, m, m)` under `T: Mode`,
/// were refused under `--no-tsc` only because the binder read `Loose` as
/// `tsc`'s `any`. Since G839 a choice that rests on a body the checker does
/// not read is undecided, so `--no-tsc` accepts each, and full `check` still
/// refuses each through `tsc`. G676's `apa(u, fn(xs: Loose) { .. })` left
/// this list with G864: the `any` gives no candidate in `Array<T>`, so `T`
/// binds `unknown` and the `let` is E0204, where `tsc` gives TS2322.
#[test]
fn an_opaque_callback_candidate_is_undecided_and_tsc_still_refuses() {
    let cases = [
        (
            "ap",
            "fn ap<T>(a: T, f: fn(T) -> void) -> T {\n  return a\n}\n\n\
             pub fn go(u: unknown) -> string {\n  let s: string = ap(u, fn(x: Loose) {\n    return void\n  })\n  return s\n}\n",
        ),
        (
            "c9c",
            "type Mode = \"a\" | \"b\"\n\n\
             fn g<T: Mode>(p0: fn(T) -> void, p1: T, p2: T) -> T {\n  return p1\n}\n\n\
             pub fn go(m: Mode) -> number {\n  let k: number = g(fn(x: Loose) { }, m, m)\n  return k\n}\n",
        ),
    ];
    for (label, body) in cases {
        let src = module(body);
        assert_accepted(label, &src, true);
        let full = check(&project(label, &src), false);
        let codes: Vec<&str> = full["diagnostics"]
            .as_array()
            .expect("diagnostics")
            .iter()
            .filter(|d| d["severity"] == "error")
            .filter_map(|d| d["code"].as_str())
            .collect();
        assert!(
            !codes.is_empty() && codes.iter().all(|c| c.starts_with("TS")),
            "{label}: expected only tsc's refusal under the full check:\n{src}\n{full:#}"
        );
    }
}

/// G864 (record 352). An `extern_ts("any")` below the top of a slot gives
/// no candidate, as `tsc`'s `inferFromTypes` infers nothing from an `any`
/// into `Array<T>`, `Option<T>` or the parameter of a callback's
/// `Array<T>`. The other arguments bind `T` to `unknown`, and each read or
/// `let` below is refused under `--no-tsc` where `tsc` refuses it (TS18046,
/// TS2322).
#[test]
fn an_any_in_a_nested_slot_is_refused_as_tsc_refuses_it() {
    let cases = [
        ("cat", "fn cat<T>(a: Array<T>, b: Array<T>) -> Array<T> { return b }\n\
                 pub fn go(u: Array<unknown>) -> unknown {\n\
                 \x20 let all = cat(u, loose())\n\
                 \x20 return all[0].length\n\
                 }\n", "E0265"),
        ("concat", "pub fn go(u: Array<unknown>) -> unknown {\n\
                    \x20 let all = array.concat(u, loose())\n\
                    \x20 return all[0].length\n\
                    }\n", "E0265"),
        ("opt", "fn opt<T>(a: T, b: Option<T>) -> T { return a }\n\
                 pub fn go(u: unknown) -> unknown {\n\
                 \x20 let p = opt(u, loose())\n\
                 \x20 return p.length\n\
                 }\n", "E0265"),
        ("apa", "fn apa<T>(a: T, f: fn(Array<T>) -> void) -> T {\n  return a\n}\n\n\
                 pub fn go(u: unknown) -> string {\n  let s: string = apa(u, fn(xs: Loose) {\n    return void\n  })\n  return s\n}\n", "E0204"),
    ];
    for (label, body, code) in cases {
        let found = refusals(&module(body));
        let codes: Vec<&str> = found.iter().map(|f| f.0.as_str()).collect();
        assert_eq!(codes, vec![code], "{label}:\n{body}\n{found:?}");
    }
}

/// G732. A `match` arm whose pattern reads the value by its shape, a variant
/// head or an array pattern, is E0265 over the declared `unknown`, at the top
/// and nested, with one diagnostic per match at the first such arm. `tsc`
/// refuses the emitted `.tag`, `.value` and `.length` reads (TS18046).
#[test]
fn an_arm_that_reads_an_unknown_by_its_shape_is_refused_once_per_match() {
    let shape = "type Shape = Circle(number) | Empty\n\
                 type W = { f: unknown, }\n\
                 type Hold = H(unknown) | Z\n\
                 const U: unknown = 1\n";
    let cases = [
        ("U", "", "Circle(k) => 0, Empty => 1,", "`U` is `unknown`, so the arm `Circle` and 1 more cannot test it"),
        ("U", "", "Circle(k) => 0, else => 1,", "`U` is `unknown`, so the arm `Circle` cannot test it"),
        ("U", "", "Shape.Circle(k) => 0, else => 1,", "`U` is `unknown`, so the arm `Shape.Circle` cannot test it"),
        ("U", "", "Empty => 0, else => 1,", "`U` is `unknown`, so the arm `Empty` cannot test it"),
        ("U", "", "Some(k) => 0, None => 1,", "`U` is `unknown`, so the arm `Some` and 1 more cannot test it"),
        ("U", "", "Ok(k) => 0, Err(e) => 1,", "`U` is `unknown`, so the arm `Ok` and 1 more cannot test it"),
        ("U", "", "[] => 0, else => 1,", "`U` is `unknown`, so the arm `[..]` cannot test it"),
        ("U", "", "[a, ...rest] => 0, else => 1,", "`U` is `unknown`, so the arm `[..]` cannot test it"),
        ("u", "u: unknown", "Circle(k) => 0, else => 1,", "`u` is `unknown`, so the arm `Circle` cannot test it"),
        ("b", "b: Blob", "Circle(k) => 0, else => 1,", "`b` is `Blob`, which is `unknown`, so the arm `Circle` cannot test it"),
        ("u", "u: Nullable<unknown>", "Circle(k) => 0, else => 1,", "`u` is `Nullable<unknown>`, which is `unknown`, so the arm `Circle` cannot test it"),
        ("w.f", "w: W", "Circle(k) => 0, else => 1,", "`w.f` is `unknown`, so the arm `Circle` cannot test it"),
        ("xs[0]", "xs: Array<unknown>", "Empty => 0, else => 1,", "`xs[0]` is `unknown`, so the arm `Empty` cannot test it"),
        ("o", "o: Option<unknown>", "Some(Circle(k)) => 0, else => 1,", "the payload of `Some` is `unknown`, so the pattern `Circle` cannot test it"),
        ("h", "h: Hold", "H(Circle(k)) => 0, else => 1,", "the payload of `H` is `unknown`, so the pattern `Circle` cannot test it"),
        ("h", "h: Hold", "H([]) => 0, else => 1,", "the payload of `H` is `unknown`, so the pattern `[..]` cannot test it"),
        ("w", "w: W", "{ f: Circle(k) } => 0, else => 1,", "the field `f` is `unknown`, so the pattern `Circle` cannot test it"),
        ("r", "r: Result<unknown, string>", "Ok(Empty) => 0, else => 1,", "the payload of `Ok` is `unknown`, so the pattern `Empty` cannot test it"),
        // An object pattern destructures the value, and was E0204 before.
        ("U", "", "{ name, n } => 0, else => 1,", "`U` is `unknown`, so the arm `{..}` cannot destructure it"),
        ("u", "u: Nullable<unknown>", "{ name: \"a\", n } => 0, else => 1,", "`u` is `Nullable<unknown>`, which is `unknown`, so the arm `{..}` cannot destructure it"),
        ("o", "o: Option<unknown>", "Some({ name, n }) => 0, else => 1,", "the payload of `Some` is `unknown`, so the pattern `{..}` cannot destructure it"),
        ("w", "w: W", "{ f: { name, n } } => 0, else => 1,", "the field `f` is `unknown`, so the pattern `{..}` cannot destructure it"),
        ("U", "", "Circle(k) => 0, { name, n } => 1, else => 2,", "`U` is `unknown`, so the arm `Circle` and 1 more cannot test it"),
    ];
    for (scrutinee, params, arms, message) in cases {
        let src = module(&format!(
            "{shape}pub fn go({params}) -> number {{\n\
             \x20 return match {scrutinee} {{ {arms} }}\n\
             }}\n"
        ));
        let found = refusals(&src);
        assert_eq!(found.len(), 1, "{params} / {arms}: {found:?}");
        assert_eq!(found[0].0, "E0265", "{params} / {arms}: {found:?}");
        assert_eq!(found[0].1, message, "{params} / {arms}");
    }
    // Two matches over one `unknown` are two mistakes, one diagnostic each.
    let two = refusals(&module(&format!(
        "{shape}pub fn go() -> number {{\n\
         \x20 let a = match U {{ Circle(k) => 0, else => 1, }}\n\
         \x20 let b = match U {{ Empty => 0, else => 1, }}\n\
         \x20 return a + b\n\
         }}\n"
    )));
    let codes: Vec<&str> = two.iter().map(|f| f.0.as_str()).collect();
    assert_eq!(codes, ["E0265", "E0265"], "{two:?}");
}

/// What `tsc` accepts over an `unknown` stays accepted: a literal arm (an
/// `unknown` may equal `"a"`), an `is` arm (the way out D65 names), a binding
/// and `else`, at the top and nested. A variant arm over a decided union and
/// one over a value the checker has no type for are untouched.
#[test]
fn an_arm_that_reads_nothing_off_an_unknown_is_accepted() {
    let shape = "type Shape = Circle(number) | Empty\n\
                 type W = { f: unknown, }\n\
                 type User = { name: string, }\n\
                 const U: unknown = 1\n";
    let cases = [
        ("U", "", "\"a\" => 0, else => 1,"),
        ("U", "", "1 => 0, else => 1,"),
        ("U", "", "true => 0, else => 1,"),
        ("U", "", "is User => 0, else => 1,"),
        ("U", "", "is string => 0, else => 1,"),
        ("U", "", "x => 0,"),
        ("o", "o: Option<unknown>", "Some(\"a\") => 0, else => 1,"),
        ("w", "w: W", "{ f: \"a\" } => 0, else => 1,"),
        ("s", "s: Shape", "Circle(k) => 0, Empty => 1,"),
        // A `Nullable` is matched through `nullable.to_option` (G911).
        ("nullable.to_option(n)", "n: Nullable<Shape>", "Some(Circle(k)) => 0, Some(Empty) => 1, None => 2,"),
        ("l", "l: Loose", "Circle(k) => 0, Empty => 1,"),
    ];
    for (scrutinee, params, arms) in cases {
        let src = module(&format!(
            "{shape}pub fn go({params}) -> number {{\n\
             \x20 return match {scrutinee} {{ {arms} }}\n\
             }}\n"
        ));
        assert_accepted(arms, &src, true);
    }
}
