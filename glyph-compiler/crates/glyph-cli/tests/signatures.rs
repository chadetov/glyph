//! `glyph query signatures` and `glyph_signatures`: find a declaration by the
//! type of what it does (record 196, section 11).
//!
//! Every case runs the real binary on a project written to a temp directory,
//! so the tiers, the order, the refusals and the `not_searched` counts are
//! what an agent gets, not what an in-process call would.
//!
//! Two tests are marked as tightening later. On this base the relation does
//! not compare a function value's parameters (G491) and does not check a bound
//! where a call instantiates it (G264), so those candidates are
//! `UNDETERMINED` here. When those releases land under this branch, each
//! assertion is expected to fail and be replaced by the decided answer the
//! comment beside it names.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{json, Value};

fn unique_tmp(prefix: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = format!("glyph_signatures_{prefix}_{}_{n}", std::process::id());
    let dir = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("create temp dir");
    std::fs::canonicalize(&dir).expect("canonicalize temp dir")
}

const TEXT: &str = "module text

import std/string

@example normalize(\"  Hi \") == \"hi\"
pub fn normalize(s: string) -> string {
  return string.lower(string.trim(s))
}

fn shout(s: string) -> string {
  return string.upper(s)
}

pub fn count(s: string) -> number {
  return string.len(s)
}

pub fn ignore() -> string {
  return \"\"
}

pub fn pair(a: string, b: string) -> string {
  return a
}

pub fn ident<T>(x: T) -> T {
  return x
}

pub const SLUG: fn(string) -> string = normalize

pub async fn fetch_name(s: string) -> string {
  return s
}

pub fn each(f: fn(string) -> void) -> void {
  f(\"a\")
}

pub type Doc = { body: string }

pub fn render(d: Doc) -> string {
  return d.body
}

pub interface Shown {
  fn show() -> string
}

pub fn label<T: Shown>(x: T) -> string {
  return x.show()
}
";

const MAIN: &str = "module main

import text

fn main(argv: Array<string>) -> number {
  print(text.normalize(\"x\"))
  return 0
}
";

fn project(prefix: &str) -> PathBuf {
    let root = unique_tmp(prefix);
    std::fs::write(
        root.join("package.json"),
        "{\"name\":\"sig\",\"private\":true,\"glyph\":{\"src\":\"src\"}}",
    )
    .expect("write the manifest");
    std::fs::write(root.join("src/text.glyph"), TEXT).expect("write text");
    std::fs::write(root.join("src/main.glyph"), MAIN).expect("write main");
    root
}

fn query(root: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .arg("query")
        .arg("--root")
        .arg(root)
        .arg("signatures")
        .args(args)
        .output()
        .expect("run `glyph query signatures`");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn answer(root: &Path, args: &[&str]) -> Value {
    let (code, stdout, stderr) = query(root, args);
    assert_eq!(code, 0, "stderr: {stderr}");
    serde_json::from_str(&stdout).expect("the verb prints JSON")
}

fn matches(a: &Value) -> Vec<Value> {
    a["matches"].as_array().expect("matches").clone()
}

fn find<'a>(ms: &'a [Value], entity: &str) -> Option<&'a Value> {
    ms.iter().find(|m| m["entity"] == entity)
}

#[test]
fn the_project_helpers_come_back_in_their_tiers_and_order() {
    let root = project("tiers");
    let a = answer(
        &root,
        &["--type", "fn(string) -> string", "--path", "src/main.glyph", "--limit", "500"],
    );
    assert_eq!(a["query"]["read_as"], "fn(string) -> string", "{a}");
    let ms = matches(&a);

    // EXACT first, the project before the stdlib, `pub` before private, then
    // by `module::name`.
    let order: Vec<&str> = ms
        .iter()
        .filter(|m| m["tier"] == "EXACT")
        .map(|m| m["entity"].as_str().unwrap())
        .take(3)
        .collect();
    assert_eq!(order, ["text::SLUG", "text::normalize", "text::shout"], "{a}");
    let stdlib_exact = ms
        .iter()
        .position(|m| m["entity"] == "std/string::trim")
        .expect("std/string::trim is EXACT");
    assert_eq!(ms[stdlib_exact]["tier"], "EXACT");
    assert!(stdlib_exact > 2, "a stdlib match came before the project's: {a}");

    // A generic candidate is never EXACT; the call binds `T` to `string`.
    let ident = find(&ms, "text::ident").expect("ident fits");
    assert_eq!(ident["tier"], "ASSIGNABLE", "{ident}");
    assert_eq!(ident["instantiation"], json!({ "T": "string" }), "{ident}");

    // Fewer parameters, more parameters, a different return, and an async
    // candidate for a synchronous query do not fit.
    for absent in ["text::ignore", "text::pair", "text::count", "text::fetch_name"] {
        assert!(find(&ms, absent).is_none(), "{absent} was listed: {a}");
    }

    // The fields `glyph_symbol` carries, verbatim.
    let normalize = find(&ms, "text::normalize").unwrap();
    assert_eq!(normalize["examples"], json!(["normalize(\"  Hi \") == \"hi\""]));
    assert_eq!(normalize["kind"], "function");
    assert_eq!(normalize["origin"], "glyph");
    assert_eq!(normalize["location"]["path"], "src/text.glyph");
    assert_eq!(find(&ms, "text::SLUG").unwrap()["kind"], "const");
    assert!(find(&ms, "std/string::trim").unwrap()["location"].is_null());

    // A private helper in another module is listed and said to be
    // unimportable from here, which is the duplication trap.
    let shout = find(&ms, "text::shout").unwrap();
    assert_eq!(shout["pub"], false);
    assert_eq!(shout["importable_from_scope"], false, "{shout}");
    let from_text = answer(&root, &["--type", "fn(string) -> string", "--path", "src/text.glyph"]);
    let shout = find(&matches(&from_text), "text::shout").cloned().unwrap();
    assert_eq!(shout["importable_from_scope"], true, "{shout}");

    // Without a path there is no scope to import into.
    let bare = answer(&root, &["--type", "fn(string) -> string"]);
    let n = find(&matches(&bare), "text::normalize").cloned().unwrap();
    assert!(n["importable_from_scope"].is_null(), "{n}");
    assert!(n["importable_from_scope_absent"].is_string(), "{n}");
}

#[test]
fn the_limit_cuts_the_list_and_not_the_totals() {
    let root = project("limit");
    let a = answer(&root, &["--type", "fn(string) -> string", "--limit", "2"]);
    assert_eq!(matches(&a).len(), 2, "{a}");
    assert_eq!(a["truncated"], true, "{a}");
    assert!(a["totals"]["EXACT"].as_u64().unwrap() > 2, "{a}");
    assert_eq!(a["limit"], 2);
    let all = answer(&root, &["--type", "fn(string) -> string", "--limit", "1000"]);
    assert_eq!(all["truncated"], false, "{all}");
    assert_eq!(all["totals"], a["totals"], "the totals moved with the limit");
}

#[test]
fn a_project_type_is_the_same_type_through_any_spelling() {
    let root = project("identity");
    for (ty, path) in [("fn(text.Doc) -> string", "src/main.glyph"), ("fn(Doc) -> string", "src/text.glyph")] {
        let a = answer(&root, &["--type", ty, "--path", path]);
        let render = find(&matches(&a), "text::render").cloned();
        assert_eq!(render.map(|r| r["tier"].clone()), Some(json!("EXACT")), "{ty}: {a}");
    }
}

#[test]
fn a_query_that_cannot_be_read_exits_two_with_the_reason() {
    let root = project("refusals");
    for (ty, path, want) in [
        ("string", Some("src/main.glyph"), "not a function type"),
        ("fn(string -> ", Some("src/main.glyph"), "is not a Glyph type expression"),
        ("fn(Nope) -> string", Some("src/main.glyph"), "`Nope` does not resolve"),
        ("fn(Doc) -> string", None, "a type this project declares (in `text`)"),
    ] {
        let mut args = vec!["--type", ty];
        if let Some(p) = path {
            args.extend(["--path", p]);
        }
        let (code, stdout, stderr) = query(&root, &args);
        assert_eq!(code, 2, "`{ty}` was answered: {stdout}");
        assert!(stdout.is_empty(), "{stdout}");
        assert!(stderr.contains(want), "`{ty}`: {stderr}");
    }
}

#[test]
fn what_is_not_searched_is_counted_and_a_broken_file_is_named() {
    let root = project("not_searched");
    std::fs::write(root.join("src/broken.glyph"), "module broken\n\nfn (\n").expect("write");
    std::fs::write(
        root.join("src/more.glyph"),
        "module more\n\nconst LOCAL = fn(s: string) -> string { return s }\n\n\
         fn twice(xs: Array<number>) -> Array<number> {\n  return array.map(xs, fn(x: number) -> number { return x * 2 })\n}\n",
    )
    .expect("write");
    let a = answer(&root, &["--type", "fn(string) -> string"]);
    let ns = a["not_searched"].as_array().expect("not_searched");
    let class = |name: &str| {
        ns.iter()
            .find(|n| n["class"] == name)
            .unwrap_or_else(|| panic!("no `{name}` entry: {a}"))
            .clone()
    };
    assert_eq!(class("files that do not parse")["names"], json!(["src/broken.glyph"]));
    assert_eq!(class("local lambdas")["count"], 2, "{a}");
    assert_eq!(
        class("constants whose function type is inferred, not declared")["names"],
        json!(["more::LOCAL"])
    );
    for name in [
        "stdlib exports with no signature",
        "stdlib exports with a partial signature",
        "methods of `string`, `Array` and `number`",
        "npm and node values",
        "components",
    ] {
        assert!(class(name)["count"].is_u64(), "{name}");
    }
    assert!(class("methods of `string`, `Array` and `number`")["count"].as_u64().unwrap() > 0);
}

#[test]
fn the_verb_answers_what_the_tool_answers() {
    let root = project("verb");
    let args = json!({ "type": "fn(string) -> string", "path": "src/main.glyph", "limit": 5 });
    let tool = glyph_lsp::call_mcp_tool(root.clone(), "glyph_signatures", args).expect("answered");
    let (code, stdout, stderr) =
        query(&root, &["--type", "fn(string) -> string", "--path", "src/main.glyph", "--limit", "5"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(stdout.trim_end_matches('\n'), tool);
}

/// Tightens after G491 (a function value's parameters are compared): the
/// argument `fn(number) -> void` where `fn(string) -> void` is declared is
/// refused then, and `text::each` drops out of the answer.
#[test]
fn a_callback_parameter_pairing_is_undetermined_until_g491() {
    let root = project("g491");
    let a = answer(&root, &["--type", "fn(fn(number) -> void) -> void", "--limit", "500"]);
    let each = find(&matches(&a), "text::each").cloned().expect("listed on this base");
    assert_eq!(each["tier"], "UNDETERMINED", "{each}");
    assert!(each["because"].as_str().unwrap().contains("fn(number) -> void"), "{each}");

    // The same callback type is EXACT already, since identical types need no
    // parameter comparison.
    let a = answer(&root, &["--type", "fn(fn(string) -> void) -> void"]);
    let each = find(&matches(&a), "text::each").cloned().unwrap();
    assert_eq!(each["tier"], "EXACT", "{each}");
}

/// Tightens after G264 (a bound is checked where it is instantiated):
/// `label` with `T` bound to `Doc`, which has no `show`, is refused then and
/// drops out of the answer.
#[test]
fn a_bounded_candidate_is_undetermined_until_g264() {
    let root = project("g264");
    let a = answer(&root, &["--type", "fn(Doc) -> string", "--path", "src/text.glyph"]);
    let label = find(&matches(&a), "text::label").cloned().expect("listed on this base");
    assert_eq!(label["tier"], "UNDETERMINED", "{label}");
    assert_eq!(label["instantiation"], json!({ "T": "Doc" }), "{label}");
    assert!(label["because"].as_str().unwrap().contains("G264"), "{label}");
}
