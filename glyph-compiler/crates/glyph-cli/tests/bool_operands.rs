//! `&&`, `||` and `!` take `bool` operands, and so does `<if>`'s `cond`
//! (G386, G442, D99).
//!
//! JavaScript reads `0`, `""` and `null` as false and every object as true,
//! so `requested || 3` turns a real `0` into `3`, `!s` is true for an empty
//! string, and `{props.n && <p/>}` renders `0`. `tsc` accepts all of them.
//! Glyph refuses each with E0264, judged where the operand's type is decided,
//! and a JSX child written as `{cond && <el/>}` is refused whatever `cond` is,
//! with a help naming `<if>`, the one spelling of conditional rendering.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn unique_tmp(prefix: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = format!("glyph_bool_operands_{prefix}_{}_{}", std::process::id(), n);
    let dir = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("create temp dir");
    dir
}

fn project(prefix: &str, src: &str) -> PathBuf {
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

/// A module with `fn work` over the given parameters, whose body is `stmt`.
fn program(params: &str, stmt: &str) -> String {
    format!(
        "module main\n\
         \n\
         type Count = int\n\
         type Pos = int where value >= 0\n\
         type Flag = bool\n\
         \n\
         pub fn work({params}) -> bool {{\n\
         \x20 let r = {stmt}\n\
         \x20 return r\n\
         }}\n"
    )
}

#[test]
fn an_or_on_a_number_is_refused_at_both_operands() {
    let found = refusals(
        "module main\n\
         \n\
         pub fn retries(requested: number) -> number {\n\
         \x20 return requested || 3\n\
         }\n",
    );
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found.iter().all(|f| f.0 == "E0264"), "{found:?}");
    let left = found.iter().find(|f| f.1.starts_with("`requested`")).expect("the left operand");
    assert!(left.1.contains("`||` takes `bool` operands"), "{left:?}");
    assert!(left.2.contains("`requested != 0`"), "{left:?}");
    assert!(left.2.contains("replaces a real `0`"), "{left:?}");
    let right = found.iter().find(|f| f.1.starts_with("`3`")).expect("the right operand");
    assert!(right.2.contains("`??`"), "{right:?}");
}

#[test]
fn a_not_on_a_string_is_refused_with_the_comparison() {
    let found = refusals(&program("s: string", "!s"));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "E0264");
    assert_eq!(found[0].1, "`s` is of type `string`, and `!` takes a `bool`");
    assert!(found[0].2.contains("`s == \"\"`"), "{found:?}");
}

#[test]
fn every_non_bool_operand_is_refused() {
    let cases = [
        ("n: number", "!n", "`n == 0`"),
        ("n: int", "n && true", "`n != 0`"),
        ("n: Count", "n || false", "`n != 0`"),
        ("n: Pos", "!n", "`n == 0`"),
        ("b: bigint", "!b", "`b == 0n`"),
        ("s: string", "s && true", "`s != \"\"`"),
        ("a: Nullable<string>", "!a", "`a ?? fallback`"),
        ("o: Option<number>", "o || false", "`match o {"),
        ("xs: Array<number>", "!xs", "`match`"),
        ("u: unknown", "!u", "`match`"),
    ];
    for (params, stmt, help) in cases {
        let found = refusals(&program(params, stmt));
        assert_eq!(found.len(), 1, "{params} / {stmt}: {found:?}");
        assert_eq!(found[0].0, "E0264", "{params} / {stmt}: {found:?}");
        assert!(found[0].2.contains(help), "{params} / {stmt}: {found:?}");
    }
}

/// A module declaring `Mode` and the generic `pair`, whose call
/// `pair(m, "c")` binds `T` to the join `Mode | "c"` (G648), with `fn work`
/// over `params` whose body is `stmt`.
fn literal_program(params: &str, stmt: &str) -> String {
    format!(
        "module main\n\
         \n\
         type Mode = \"a\" | \"b\"\n\
         type Blank = \"\" | \"x\"\n\
         \n\
         fn pair<T>(x: T, y: T) -> T {{\n\
         \x20 return x\n\
         }}\n\
         \n\
         pub fn work({params}) -> bool {{\n\
         \x20 let r = {stmt}\n\
         \x20 return r\n\
         }}\n"
    )
}

#[test]
fn a_literal_set_is_not_a_bool_and_has_no_empty_string_test() {
    // Every value of `Mode` is a non-empty string, so there is no `!= ""`
    // test the operand stood for; the help says the test always passes.
    let found = refusals(&literal_program("m: Mode, flag: bool", "m && flag"));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "E0264");
    assert_eq!(found[0].1, "`m` is of type `Mode`, and `&&` takes `bool` operands");
    assert!(found[0].2.contains("Every value of `Mode` is a string that is not empty"), "{found:?}");
    assert!(found[0].2.contains("`m == \"...\"`"), "{found:?}");
    assert!(!found[0].2.contains("!= \"\""), "{found:?}");
    let found = refusals(&literal_program("m: Mode", "!m"));
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].2.contains("`!` gives `false` whatever the value is"), "{found:?}");
    // A set holding `""` is tested as a string is.
    let found = refusals(&literal_program("b: Blank", "!b"));
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].2.contains("`b == \"\"`"), "{found:?}");
}

#[test]
fn a_literal_set_with_and_without_the_empty_string_gets_its_own_help() {
    // Record 232's `lit` probe: the two kinds of literal set stay apart.
    let src = "module main\n\
               \n\
               type M = \"a\" | \"b\"\n\
               type E = \"\" | \"a\"\n\
               \n\
               pub fn work(m: M, e: E, flag: bool) -> bool {\n\
               \x20 let r = m && flag\n\
               \x20 let q = e && flag\n\
               \x20 return r\n\
               }\n";
    let found = refusals(src);
    assert_eq!(found.len(), 2, "{found:?}");
    let m = found.iter().find(|f| f.1.starts_with("`m`")).expect("the set without `\"\"`");
    assert_eq!(m.0, "E0264");
    assert!(
        m.2.starts_with("Every value of `M` is a string that is not empty, which JavaScript reads as true, so the test passes whatever the value is."),
        "{m:?}"
    );
    let e = found.iter().find(|f| f.1.starts_with("`e`")).expect("the set with `\"\"`");
    assert_eq!(e.0, "E0264");
    assert!(e.2.starts_with("Write the test out: `e != \"\"`."), "{e:?}");
}

#[test]
fn a_joined_literal_operand_is_refused_by_its_name() {
    // `pair(m, "c")` is a `Ty::LiteralJoin` holding `Mode` by name and the
    // loose literal: it is judged, and the diagnostic names the join.
    let found = refusals(&literal_program("m: Mode, flag: bool", "pair(m, \"c\") && flag"));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "E0264");
    assert_eq!(
        found[0].1,
        "`pair(m, \"c\")` is of type `Mode | \"c\"`, and `&&` takes `bool` operands"
    );
    assert!(found[0].2.contains("Every value of `Mode | \"c\"`"), "{found:?}");
    // Compared with `==`, the join is a test, and both checkers accept it.
    assert_accepted(
        "join_rewrite",
        &literal_program("m: Mode, flag: bool", "pair(m, \"c\") == \"c\" && flag"),
        false,
    );
}

#[test]
fn an_unbounded_type_parameter_is_not_a_bool() {
    let found = refusals(
        "module main\n\
         \n\
         pub fn work<T>(t: T) -> bool {\n\
         \x20 let r = !t\n\
         \x20 return r\n\
         }\n",
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].1, "`t` is of type `T`, and `!` takes a `bool`");
}

#[test]
fn bool_operands_pass_both_checkers() {
    assert_accepted("bools", &program("a: bool, b: Flag", "a && !b || b"), false);
    // A comparison, a call returning `bool` and a member of type `bool`.
    assert_accepted(
        "tests",
        &program(
            "n: number, s: string, xs: Array<number>, p: { ok: bool, }",
            "!(n == 0) && s != \"\" || xs.includes(3) && p.ok",
        ),
        false,
    );
    assert_accepted(
        "bounded",
        "module main\n\
         \n\
         pub fn work<T: bool>(t: T) -> bool {\n\
         \x20 let r = !t\n\
         \x20 return r\n\
         }\n",
        false,
    );
}

#[test]
fn the_rewrite_the_help_names_passes_both_checkers() {
    assert_accepted("rewrite_not", &program("s: string", "s == \"\""), false);
    assert_accepted("rewrite_or", &program("n: number", "n != 0 || false"), false);
    assert_accepted(
        "rewrite_nullable",
        &program("a: Nullable<string>", "(a ?? \"\") == \"\""),
        false,
    );
}

/// A component over `props` returning `body` inside a `<div>`.
fn component(props: &str, body: &str) -> String {
    format!(
        "module main\n\
         \n\
         pub component A(props: {{ {props} }}) {{\n\
         \x20 return <div>{body}</div>\n\
         }}\n"
    )
}

#[test]
fn a_jsx_and_with_a_number_is_refused_with_the_if_help() {
    let found = refusals(&component("n: number,", "{props.n && <p>x</p>}"));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "E0264");
    assert!(found[0].1.contains("`{props.n && ...}` renders conditionally with `&&`"), "{found:?}");
    assert!(found[0].2.contains("`<if cond={props.n != 0}>...</if>`"), "{found:?}");
    assert!(found[0].2.contains("render as `0`"), "{found:?}");
}

#[test]
fn a_jsx_and_with_a_bool_is_refused_with_the_if_help() {
    let found = refusals(&component("flag: bool,", "{props.flag && <p>x</p>}"));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "E0264");
    assert!(found[0].2.contains("`<if cond={props.flag}>...</if>`"), "{found:?}");
    assert_accepted(
        "if_rewrite",
        &component("flag: bool,", "<if cond={props.flag}><p>x</p></if>"),
        true,
    );
}

#[test]
fn an_if_cond_must_be_a_bool() {
    let found = refusals(&component("n: number,", "<if cond={props.n}><p>x</p></if>"));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "E0264");
    assert_eq!(found[0].1, "`<if>`'s `cond` is `props.n`, of type `number`, and it must be a `bool`");
    assert!(found[0].2.contains("`props.n != 0`"), "{found:?}");
    assert_accepted(
        "if_test",
        &component("n: number,", "<if cond={props.n != 0}><p>x</p></if>"),
        true,
    );
}

#[test]
fn an_and_inside_a_jsx_attribute_is_judged_as_an_operator() {
    // Only a `&&` standing as a child renders; in an attribute it is a value.
    assert_accepted(
        "attr",
        &component("a: bool, b: bool,", "<input disabled={props.a && props.b} />"),
        true,
    );
    let found = refusals(&component("n: number,", "<input disabled={props.n && true} />"));
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].1.contains("`&&` takes `bool` operands"), "{found:?}");
}
