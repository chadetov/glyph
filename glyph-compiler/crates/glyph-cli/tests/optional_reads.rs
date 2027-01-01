//! A read that may be absent (G393, D45, D102).
//!
//! A field declared `f?:` read with a plain dot, and every `?.` chain, holds
//! a value or JavaScript's `undefined`, and Glyph has no type for
//! `undefined`. Such a value stands only where its absence is handled on the
//! spot. `option.from_optional` is the one call that turns it into an
//! `Option`, and it takes nothing else (E0267).

mod support;

use serde_json::Value;
use std::path::Path;
use std::process::Command;

fn unique_tmp(prefix: &str) -> support::Scratch {
    let dir = support::Scratch::new(&format!("glyph_optional_reads_{prefix}"));
    std::fs::create_dir_all(dir.join("src")).expect("create temp dir");
    std::fs::write(dir.join("package.json"), r#"{ "name": "p", "private": true, "type": "module", "glyph": {} }"#)
        .expect("write manifest");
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

/// Every error in `src` without `tsc`, as `(code, line, col, message, help)`.
fn errors(src: &str) -> Vec<(String, u64, u64, String, String)> {
    check(&project("e", src), true)["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d["severity"] == "error")
        .map(|d| {
            (
                d["code"].as_str().unwrap_or("").to_string(),
                d["range"]["line"].as_u64().unwrap_or(0),
                d["range"]["col"].as_u64().unwrap_or(0),
                d["message"].as_str().unwrap_or("").to_string(),
                d["help"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

fn codes(src: &str) -> Vec<String> {
    errors(src).into_iter().map(|e| e.0).collect()
}

/// `glyph run` on the project's `main`, as its stdout lines.
fn run_lines(src: &str) -> Vec<String> {
    let dir = project("run", src);
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(&dir)
        .args(["run", "src/main.glyph"])
        .output()
        .expect("run glyph run");
    assert!(
        out.status.success(),
        "the program should run:\n{src}\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).lines().map(str::to_string).collect()
}

const SHOW: &str = "fn show(o: Option<string>) -> string {\n  return match o {\n    Some(v) => \"Some(${v})\",\n    None => \"None\",\n  }\n}\n";

/// G393a. `option.from_optional` turns `undefined` into `None` and every
/// other value into `Some`, tested with `=== undefined`, so `0`, `""` and
/// `false` are present. The argument here is a `?.` chain over a `Nullable`.
#[test]
fn from_optional_tests_undefined_and_nothing_else() {
    let src = format!(
        "module main\n\nimport std/nullable\nimport std/option\nimport std/string\n\n\
         type R = {{ n: number, s: string, b: bool, }}\n\n{SHOW}\n\
         fn num(o: Option<number>) -> string {{\n  return match o {{\n    Some(v) => \"Some(${{v}})\",\n    None => \"None\",\n  }}\n}}\n\n\
         fn flag(o: Option<bool>) -> string {{\n  return match o {{\n    Some(v) => \"Some(${{v}})\",\n    None => \"None\",\n  }}\n}}\n\n\
         fn row(r: Nullable<R>) -> string {{\n\
         \x20 let n = num(option.from_optional(r?.n))\n\
         \x20 let s = show(option.from_optional(r?.s))\n\
         \x20 let b = flag(option.from_optional(r?.b))\n\
         \x20 return \"${{n}} ${{s}} ${{b}}\"\n\
         }}\n\n\
         pub fn main() -> void {{\n\
         \x20 print(row(nullable.none()))\n\
         \x20 print(row(nullable.of({{ n: 0, s: \"\", b: false, }})))\n\
         }}\n"
    );
    assert_eq!(run_lines(&src), vec!["None None None", "Some(0) Some() Some(false)"]);
}

/// G393a. A value that is always present is E0267 with the help `Some(x)`,
/// and the call is typed as the help would type it, so nothing else is
/// reported.
#[test]
fn from_optional_refuses_a_value_that_is_always_present() {
    let src = "module main\n\nimport std/option\n\npub fn f() -> Option<string> {\n  return option.from_optional(\"x\")\n}\n";
    let errs = errors(src);
    assert_eq!(errs.len(), 1, "{errs:?}");
    assert_eq!(errs[0].0, "E0267", "{errs:?}");
    assert!(errs[0].4.contains("Some(\"x\")"), "{errs:?}");
}

/// G393a. `option.from_optional` accepts a `?.` chain over a `Nullable`,
/// which was E0235 everywhere but `??` and `==`, and types it `Option<T>`.
#[test]
fn from_optional_takes_a_nullable_chain() {
    let src = "module main\n\nimport std/option\n\ntype R = { name: string, }\n\n\
               pub fn f(n: Nullable<R>) -> Option<string> {\n  return option.from_optional(n?.name)\n}\n";
    assert!(codes(src).is_empty(), "{:?}", errors(src));
    let full = check(&project("full", src), false);
    let errs: Vec<&Value> = full["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["severity"] == "error")
        .collect();
    assert!(errs.is_empty(), "{full:#}");
}

/// Record 274a. The whole call of a `mut` statement discards its value, so a
/// `?.` chain there leaves nothing holding the absent case, whatever opened
/// it: over a `Nullable` (E0235 through 0.1.235) and over an optional field
/// (accepted already, D5). The same chain bound with `let` stays E0235.
#[test]
fn a_mut_statement_chain_is_a_place_and_a_let_of_it_is_not() {
    let nullable = "module main\n\ntype S = { opt: Nullable<Array<int>>, }\n\npub fn d(s: S) -> void {\n  mut s.opt?.push(1)\n}\n";
    assert!(codes(nullable).is_empty(), "{:?}", errors(nullable));
    let optional = "module main\n\ntype S = { opt?: Array<int>, }\n\npub fn d(s: S) -> void {\n  mut s.opt?.push(1)\n}\n";
    assert!(codes(optional).is_empty(), "{:?}", errors(optional));
    let bound = "module main\n\ntype S = { opt: Nullable<Array<int>>, }\n\npub fn d(s: S) -> number {\n  let n = s.opt?.push(1)\n  return 0\n}\n";
    assert_eq!(codes(bound), vec!["E0235"], "{:?}", errors(bound));
}


const TABLE_HEADER: &str = "module main\n\nimport std/option\nimport std/string\n\ntype Inner = { f: string, }\n\ntype R = { f?: string, o?: Inner, }\n\nfn take(s: string) -> string {\n  return s\n}\n\nfn any(v: unknown) -> bool {\n  return true\n}\n\n";

/// The body of the position-table row `place` reading `x`, with `param`
/// as the function's parameter.
fn table_body(place: &str, param: &str, x: &str) -> String {
    match place {
        "coalesce" => format!("pub fn p({param}) -> string {{\n  return {x} ?? \"\"\n}}\n"),
        "compare" => format!("pub fn p({param}) -> bool {{\n  return {x} == \"a\"\n}}\n"),
        "further-chain" => format!("pub fn p({param}) -> number {{\n  return {x}?.length ?? 0\n}}\n"),
        "from-optional" => format!("pub fn p({param}) -> Option<string> {{\n  return option.from_optional({x})\n}}\n"),
        "let" => format!("pub fn p({param}) -> number {{\n  let v = {x}\n  return 0\n}}\n"),
        "typed-argument" => format!("pub fn p({param}) -> string {{\n  return take({x})\n}}\n"),
        "unknown-argument" => format!("pub fn p({param}) -> bool {{\n  return any({x})\n}}\n"),
        "return" => format!("pub fn p({param}) -> string {{\n  return {x}\n}}\n"),
        "field-value" => format!("pub fn p({param}) -> Inner {{\n  return {{ f: {x}, }}\n}}\n"),
        "interpolation" => format!("pub fn p({param}) -> string {{\n  return \"<${{{x}}}>\"\n}}\n"),
        "operand" => format!("pub fn p({param}) -> string {{\n  return {x} + \"a\"\n}}\n"),
        "member-read" => format!("pub fn p({param}) -> number {{\n  return {x}.length\n}}\n"),
        "match-scrutinee" => format!("pub fn p({param}) -> number {{\n  return match {x} {{\n    \"a\" => 1,\n    else => 0,\n  }}\n}}\n"),
        other => panic!("no place {other}"),
    }
}

/// D102's position table (records 274 and 274a): three receivers, an
/// optional read `r.f`, a `?.` over a `Nullable` and a `?.` over an optional
/// read, against every place §1.1 names. Each row is `(receiver, place,
/// codes under --no-tsc, codes under full check, what tsc said on 0.1.235)`.
/// The last column was measured on the published 0.1.235 and is not asserted
/// here: it records which refusals go beyond `tsc`. A refusal stops before
/// `tsc`, so the full column repeats the first.
/// One row of the position table: receiver, place, codes under --no-tsc,
/// codes under full check, what `tsc` said on 0.1.235.
type PlaceRow = (&'static str, &'static str, &'static [&'static str], &'static [&'static str], &'static [&'static str]);

#[test]
fn every_place_a_read_that_may_be_absent_stands_in() {
    let receivers = [
        ("optional-read", "r: R", "r.f"),
        ("nullable-chain", "n: Nullable<Inner>", "n?.f"),
        ("chain-over-optional-read", "r: R", "r.o?.f"),
    ];
    let rows: &[PlaceRow] = &[
        ("optional-read", "coalesce", &[], &[], &[]),
        ("optional-read", "compare", &[], &[], &[]),
        ("optional-read", "further-chain", &[], &[], &[]),
        ("optional-read", "from-optional", &[], &[], &[]),
        ("optional-read", "let", &["E0235"], &["E0235"], &[]),
        ("optional-read", "typed-argument", &["E0235"], &["E0235"], &["TS2345"]),
        ("optional-read", "unknown-argument", &["E0235"], &["E0235"], &[]),
        ("optional-read", "return", &["E0235"], &["E0235"], &["TS2322"]),
        ("optional-read", "field-value", &["E0235"], &["E0235"], &["TS2322"]),
        ("optional-read", "interpolation", &["E0235"], &["E0235"], &[]),
        ("optional-read", "operand", &["E0235"], &["E0235"], &[]),
        ("optional-read", "member-read", &["E0235"], &["E0235"], &["TS18048"]),
        ("optional-read", "match-scrutinee", &["E0235"], &["E0235"], &[]),
        ("nullable-chain", "coalesce", &[], &[], &[]),
        ("nullable-chain", "compare", &[], &[], &[]),
        ("nullable-chain", "further-chain", &[], &[], &[]),
        ("nullable-chain", "from-optional", &[], &[], &[]),
        ("nullable-chain", "let", &["E0235"], &["E0235"], &[]),
        ("nullable-chain", "typed-argument", &["E0235"], &["E0235"], &[]),
        ("nullable-chain", "unknown-argument", &["E0235"], &["E0235"], &[]),
        ("nullable-chain", "return", &["E0235"], &["E0235"], &[]),
        ("nullable-chain", "field-value", &["E0235"], &["E0235"], &[]),
        ("nullable-chain", "interpolation", &["E0235"], &["E0235"], &[]),
        ("nullable-chain", "operand", &["E0235"], &["E0235"], &[]),
        ("nullable-chain", "member-read", &["E0235"], &["E0235"], &[]),
        ("nullable-chain", "match-scrutinee", &["E0235"], &["E0235"], &[]),
        ("chain-over-optional-read", "coalesce", &[], &[], &[]),
        ("chain-over-optional-read", "compare", &[], &[], &[]),
        ("chain-over-optional-read", "further-chain", &[], &[], &[]),
        ("chain-over-optional-read", "from-optional", &[], &[], &[]),
        ("chain-over-optional-read", "let", &["E0235"], &["E0235"], &[]),
        ("chain-over-optional-read", "typed-argument", &["E0235"], &["E0235"], &["TS2345"]),
        ("chain-over-optional-read", "unknown-argument", &["E0235"], &["E0235"], &[]),
        ("chain-over-optional-read", "return", &["E0235"], &["E0235"], &["TS2322"]),
        ("chain-over-optional-read", "field-value", &["E0235"], &["E0235"], &["TS2322"]),
        ("chain-over-optional-read", "interpolation", &["E0235"], &["E0235"], &[]),
        ("chain-over-optional-read", "operand", &["E0235"], &["E0235"], &[]),
        ("chain-over-optional-read", "member-read", &["E0235"], &["E0235"], &["TS2322"]),
        ("chain-over-optional-read", "match-scrutinee", &["E0235"], &["E0235"], &[]),
    ];
    for (receiver, place, no_tsc, full, _tsc_on_0_1_235) in rows {
        let (_, param, x) = receivers.iter().find(|(n, ..)| n == receiver).expect("receiver");
        let src = format!("{TABLE_HEADER}{}", table_body(place, param, x));
        let dir = project(&format!("{receiver}-{place}"), &src);
        let codes_of = |no_tsc: bool| -> Vec<String> {
            let mut c: Vec<String> = check(&dir, no_tsc)["diagnostics"]
                .as_array()
                .expect("diagnostics")
                .iter()
                .filter(|d| d["severity"] == "error")
                .map(|d| d["code"].as_str().unwrap_or("").to_string())
                .collect();
            c.sort();
            c.dedup();
            c
        };
        let want = |c: &[&str]| c.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(codes_of(true), want(no_tsc), "{receiver} at {place}, --no-tsc:\n{src}");
        assert_eq!(codes_of(false), want(full), "{receiver} at {place}, full check:\n{src}");
    }
}

/// The places record 274a adds to the table: the whole call of a `mut`
/// statement (accepted wherever D5 lets the chain stand), and object
/// patterns over an optional field: a binding, a binding beside a literal,
/// and a constructor sub-pattern are E0235, a literal alone is a comparison.
#[test]
fn mut_statements_and_object_patterns_over_an_optional_field() {
    let cases: &[(&str, &str, &[&str])] = &[
        ("mut-optional-read", "type R = { xs?: Array<int>, }\npub fn p(r: R) -> void {\n  mut r.xs?.push(1)\n}\n", &[]),
        ("mut-nullable", "pub fn p(n: Nullable<Array<int>>) -> void {\n  mut n?.push(1)\n}\n", &[]),
        ("mut-plain-dot-after-optional-read", "type In = { xs: Array<int>, }\ntype R = { o?: In, }\npub fn p(r: R) -> void {\n  mut r.o.xs.push(1)\n}\n", &["E0235"]),
        ("pattern-binding", "type U = { name: string, middle?: string, }\npub fn p(u: U) -> string {\n  return match u {\n    { middle: m, } => m,\n    else => \"\",\n  }\n}\n", &["E0235", "E0305"]),
        ("pattern-binding-beside-literal", "type U = { name: string, middle?: string, }\npub fn p(u: U) -> string {\n  return match u {\n    { name: \"a\", middle: m, } => m,\n    else => \"\",\n  }\n}\n", &["E0235"]),
        ("pattern-literal", "type U = { name: string, middle?: string, }\npub fn p(u: U) -> int {\n  return match u {\n    { middle: \"x\", } => 1,\n    else => 0,\n  }\n}\n", &[]),
        ("match-option-patterns-once", "type R = { f?: int, }\npub fn p(r: R) -> int {\n  return match r.f {\n    Some(n) => n,\n    None => 0,\n  }\n}\n", &["E0235"]),
        ("pattern-constructor", "type U = { o?: Option<int>, }\npub fn p(u: U) -> int {\n  return match u {\n    { o: Some(n), } => n,\n    else => 0,\n  }\n}\n", &["E0235"]),
    ];
    for (label, body, want) in cases {
        let src = format!("module main\n\n{body}");
        let mut got = codes(&src);
        got.sort();
        got.dedup();
        let want: Vec<String> = want.iter().map(|s| s.to_string()).collect();
        assert_eq!(got, want, "{label}:\n{src}\n{:?}", errors(&src));
    }
}

/// `option.from_optional` on an optional read: absent is `None`, and `0`,
/// `""` and `false` are `Some`, as on a `?.` chain.
#[test]
fn from_optional_on_an_optional_read_tests_undefined_only() {
    let src = format!(
        "module main\n\nimport std/option\n\ntype R = {{ n?: number, s?: string, b?: bool, }}\n\n{SHOW}\n\
         fn num(o: Option<number>) -> string {{\n  return match o {{\n    Some(v) => \"Some(${{v}})\",\n    None => \"None\",\n  }}\n}}\n\n\
         fn flag(o: Option<bool>) -> string {{\n  return match o {{\n    Some(v) => \"Some(${{v}})\",\n    None => \"None\",\n  }}\n}}\n\n\
         fn row(r: R) -> string {{\n\
         \x20 let n = num(option.from_optional(r.n))\n\
         \x20 let s = show(option.from_optional(r.s))\n\
         \x20 let b = flag(option.from_optional(r.b))\n\
         \x20 return \"${{n}} ${{s}} ${{b}}\"\n\
         }}\n\n\
         pub fn main() -> void {{\n\
         \x20 print(row({{}}))\n\
         \x20 print(row({{ n: 0, s: \"\", b: false, }}))\n\
         }}\n"
    );
    assert_eq!(run_lines(&src), vec!["None None None", "Some(0) Some() Some(false)"]);
}

/// `glyph fix` on a file, as its printed report.
fn fix(dir: &Path) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .args(["fix", "src"])
        .output()
        .expect("run glyph fix");
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

/// The one E0235 `glyph fix` repairs: a `match` on an optional read whose
/// arms are `Some` and `None`. It wraps the scrutinee in
/// `option.from_optional`, adds `import std/option`, and the module then
/// checks clean; a second run changes nothing. `--agent` names the same
/// rewrite as the one alternative. Where `option` is already bound, the fix
/// declines.
#[test]
fn glyph_fix_wraps_a_match_on_an_optional_read_once() {
    let src = "module main\n\ntype Rec = { f?: int, }\n\npub fn get(r: Rec) -> int {\n  return match r.f {\n    Some(n) => n,\n    None => 0,\n  }\n}\n";
    let dir = project("fix", src);
    let agent = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(&dir)
        .args(["check", "--no-tsc", "--agent", "src"])
        .output()
        .expect("run glyph check --agent");
    let v: Value = serde_json::from_slice(&agent.stdout).expect("agent JSON");
    let d = &v["diagnostics"][0];
    assert_eq!(d["code"], "E0235", "{v:#}");
    assert_eq!(d["alternatives"], serde_json::json!(["option.from_optional(r.f)"]), "{v:#}");
    assert_eq!(d["alternatives_kind"], "rewrite", "{v:#}");
    let out = fix(&dir);
    assert!(out.contains("applied E0235"), "{out}");
    let fixed = std::fs::read_to_string(dir.join("src/main.glyph")).unwrap();
    assert!(fixed.contains("import std/option\n"), "{fixed}");
    assert!(fixed.contains("match option.from_optional(r.f) {"), "{fixed}");
    assert!(check(&dir, true)["diagnostics"].as_array().unwrap().is_empty(), "{fixed}");
    let again = fix(&dir);
    assert!(!again.contains("applied E0235"), "{again}");
    assert_eq!(std::fs::read_to_string(dir.join("src/main.glyph")).unwrap(), fixed);

    let taken = "module main\n\ntype Rec = { f?: int, }\n\npub fn get(r: Rec, option: int) -> int {\n  return match r.f {\n    Some(n) => n,\n    None => option,\n  }\n}\n";
    let dir = project("fix-taken", taken);
    let out = fix(&dir);
    assert!(out.contains("declined E0235") && !out.contains("applied E0235"), "{out}");
    assert_eq!(std::fs::read_to_string(dir.join("src/main.glyph")).unwrap(), taken);
}

/// Every other E0235 carries no repair: `--agent` gives no alternatives and
/// `glyph fix` writes nothing.
#[test]
fn every_other_e0235_has_no_alternatives_and_no_fix() {
    let src = "module main\n\ntype U = { middle?: string, }\n\npub fn f(u: U) -> string {\n  let m = u.middle\n  return \"<${u.middle}>\"\n}\n";
    let dir = project("nofix", src);
    let agent = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(&dir)
        .args(["check", "--no-tsc", "--agent", "src"])
        .output()
        .expect("run glyph check --agent");
    let v: Value = serde_json::from_slice(&agent.stdout).expect("agent JSON");
    let e0235: Vec<&Value> = v["diagnostics"].as_array().unwrap().iter().filter(|d| d["code"] == "E0235").collect();
    assert_eq!(e0235.len(), 2, "{v:#}");
    for d in e0235 {
        assert!(d["alternatives"].is_null() && d["alternatives_kind"].is_null(), "{d:#}");
    }
    let out = fix(&dir);
    assert!(!out.contains("E0235"), "{out}");
    assert_eq!(std::fs::read_to_string(dir.join("src/main.glyph")).unwrap(), src);
}

/// Record 276, F1. Where the name the rewrite calls through is taken, by a
/// declaration (fixA) or by a parameter that shadows `import std/option`
/// (fixB), the repair is not determined: the help is the general one,
/// `--agent` names no alternative, and `glyph fix` declines and leaves the
/// file unchanged.
#[test]
fn glyph_fix_declines_where_option_is_taken() {
    let cases = [
        (
            "fixa",
            "module main\n\ntype Rec = { f?: int, }\n\nfn option(n: int) -> int {\n  return n\n}\n\npub fn get(r: Rec) -> int {\n  return match r.f {\n    Some(n) => option(n),\n    None => 0,\n  }\n}\n",
        ),
        (
            "fixb",
            "module main\n\nimport std/option\nimport std/option { Option }\n\ntype Rec = { f?: int, }\n\npub fn first(r: Rec) -> Option<int> {\n  return option.from_optional(r.f)\n}\n\npub fn get(r: Rec, option: int) -> int {\n  return match r.f {\n    Some(n) => n,\n    None => option,\n  }\n}\n",
        ),
    ];
    for (label, src) in cases {
        let errs = errors(src);
        assert_eq!(errs.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), vec!["E0235"], "{label}: {errs:?}");
        assert!(!errs[0].4.contains("glyph fix"), "{label}: the help promises a fix: {}", errs[0].4);
        let dir = project(label, src);
        let agent = Command::new(env!("CARGO_BIN_EXE_glyph"))
            .current_dir(&dir)
            .args(["check", "--no-tsc", "--agent", "src"])
            .output()
            .expect("run glyph check --agent");
        let v: Value = serde_json::from_slice(&agent.stdout).expect("agent JSON");
        let d = v["diagnostics"].as_array().unwrap().iter().find(|d| d["code"] == "E0235").expect("E0235").clone();
        assert!(d["alternatives"].is_null() && d["alternatives_kind"].is_null(), "{label}: {d:#}");
        let out = fix(&dir);
        assert!(out.contains("declined E0235") && !out.contains("applied E0235"), "{label}: {out}");
        assert_eq!(std::fs::read_to_string(dir.join("src/main.glyph")).unwrap(), src, "{label}");
    }
}

/// The React program record 276 rules on, with the field `kids?: {ty}` read
/// as a JSX child, a JSX attribute, a `let`, a `return` and an object-pattern
/// binding.
fn react_rows(imports: &str, ty: &str) -> String {
    format!(
        "module app\n\n{imports}\ntype P = {{ tag: string, kids?: {ty}, }}\n\n\
         pub component Child(props: P) {{\n  return <section>{{props.kids}}</section>\n}}\n\n\
         component Shell(props: {{ body: {ty}, }}) {{\n  return <div />\n}}\n\n\
         pub component Attr(props: P) {{\n  return <Shell body={{props.kids}} />\n}}\n\n\
         pub fn bound(p: P) -> {ty} {{\n  let k = p.kids\n  return k\n}}\n\n\
         pub fn returned(p: P) -> {ty} {{\n  return p.kids\n}}\n\n\
         pub fn pattern(p: P, d: {ty}) -> {ty} {{\n  return match p {{\n    {{ tag: \"a\", kids: k, }} => k,\n    else => d,\n  }}\n}}\n"
    )
}

/// A project like [`project`] whose manifest names `react` as a dependency,
/// so `import react` resolves to Glyph's React model.
fn react_project(prefix: &str, src: &str) -> support::Scratch {
    let dir = project(prefix, src);
    std::fs::write(
        dir.join("package.json"),
        r#"{ "name": "p", "private": true, "type": "module", "glyph": {}, "dependencies": { "react": "*" } }"#,
    )
    .expect("write manifest");
    std::fs::rename(dir.join("src/main.glyph"), dir.join("src/app.glyph")).expect("rename module");
    dir
}

/// The error codes of `check --no-tsc` on a [`react_project`].
fn react_codes(src: &str) -> Vec<String> {
    check(&react_project("react", src), true)["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d["severity"] == "error")
        .map(|d| d["code"].as_str().unwrap_or("").to_string())
        .collect()
}

/// Record 276, fork 1. A field declared `f?:` whose type is the prelude
/// `Component` or React's `ReactNode`, under any import spelling and through
/// a second name, is not a read that may be absent: both include
/// `undefined`, which React renders as nothing. Every row is clean under
/// `--no-tsc`, and hover is the bare type. `string` is the control: the same
/// five reads are E0235.
#[test]
fn component_and_react_node_fields_read_as_their_type() {
    for (label, imports, ty) in [
        ("component", "", "Component"),
        ("react-node", "import react { ReactNode }\n", "ReactNode"),
        ("react-node-namespace", "import react\n", "react.ReactNode"),
        ("react-node-second-name", "import react { ReactNode }\ntype Kids = ReactNode\n", "Kids"),
    ] {
        let src = react_rows(imports, ty);
        assert!(react_codes(&src).is_empty(), "{label}:\n{src}\n{:?}", react_codes(&src));
    }
    let control = react_rows("", "string");
    let got = react_codes(&control);
    assert_eq!(got, vec!["E0235"; 5], "{control}");

    let dir = react_project("react-hover", &react_rows("import react { ReactNode }\n", "ReactNode"));
    // The 0-based line of `{props.kids}` in the child component.
    let hover = |dir: &Path, file: &str| {
        let text = std::fs::read_to_string(dir.join(file)).unwrap();
        let line = text.lines().position(|l| l.contains("<section>")).unwrap().to_string();
        let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
            .current_dir(dir)
            .args(["query", "hover", "--path", file, "--line", &line, "--character", "27"])
            .output()
            .expect("run glyph query hover");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    assert_eq!(hover(&dir, "src/app.glyph"), "\"ReactNode\"");
    let dir = react_project("string-hover", &control);
    assert_eq!(hover(&dir, "src/app.glyph"), "\"string, or absent (D102)\"");
}

/// Record 276, F3. The prelude `Issue`'s `code` is a read that may be absent
/// under every spelling: through a second name, and in an object pattern
/// that binds it. A default in the code set and a comparison stay clean,
/// and a default outside it is E0204 (G397).
#[test]
fn issue_code_is_absent_under_every_spelling() {
    let cases: &[(&str, &str, &[&str])] = &[
        ("is2", "type I = Issue\n\npub fn f(i: I) -> string {\n  return i.code\n}\n", &["E0235"]),
        ("is3", "pub fn f(i: Issue) -> string {\n  return match i {\n    { message: \"x\", code: c, } => c,\n    else => \"\",\n  }\n}\n", &["E0235"]),
        ("default", "type I = Issue\n\npub fn f(i: I) -> string {\n  return i.code ?? \"type\"\n}\n", &[]),
        // G397: a default outside the code set is held to it (D103).
        ("default-outside", "type I = Issue\n\npub fn f(i: I) -> string {\n  return i.code ?? \"none\"\n}\n", &["E0204"]),
        ("compare", "pub fn f(i: Issue) -> bool {\n  return i.code == \"missing\"\n}\n", &[]),
        ("literal-pattern", "pub fn f(i: Issue) -> int {\n  return match i {\n    { code: \"missing\", } => 1,\n    else => 0,\n  }\n}\n", &[]),
    ];
    for (label, body, want) in cases {
        let src = format!("module main\n\n{body}");
        let want: Vec<String> = want.iter().map(|s| s.to_string()).collect();
        assert_eq!(codes(&src), want, "{label}:\n{src}\n{:?}", errors(&src));
    }
}
