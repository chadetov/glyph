//! `glyph query signatures` and `glyph_signatures`: find a declaration by the
//! type of what it does (record 196, section 11).
//!
//! Every case runs the real binary on a project written to a temp directory,
//! so the tiers, the order, the refusals and the `not_searched` counts are
//! what an agent gets, not what an in-process call would.
//!
//! A function value's parameters are compared (G491) and a bound is checked
//! where a call instantiates it (G264), so a callback of another type and a
//! binding outside its bound each drop a candidate rather than leave it
//! `UNDETERMINED`.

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

pub type Named = { name: string }

pub fn named<T: Named>(x: T) -> string {
  return x.name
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

/// Record 222, fix 1: an unresolved name carries the resolver's help, so a
/// query written with `Promise` is pointed at `async fn`, Glyph's spelling,
/// with and without a scope.
#[test]
fn a_promise_in_the_query_points_to_async_fn() {
    let root = project("promise");
    for path in [Some("src/main.glyph"), None] {
        let mut args = vec!["--type", "fn(string) -> Promise<string>"];
        if let Some(p) = path {
            args.extend(["--path", p]);
        }
        let (code, stdout, stderr) = query(&root, &args);
        assert_eq!(code, 2, "answered: {stdout}");
        assert!(stderr.contains("`Promise` does not resolve"), "{stderr}");
        assert!(stderr.contains("async fn"), "{path:?}: {stderr}");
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
        "stdlib functions with no signature",
        "stdlib types and constants with no signature",
        "stdlib exports with a partial signature",
        "built-in methods with no single typed signature",
        "built-in methods with an untyped position",
        "npm and node values",
        "components",
    ] {
        assert!(class(name)["count"].is_u64(), "{name}");
    }
    assert!(class("built-in methods with an untyped position")["count"].as_u64().unwrap() > 0);
    assert!(
        !ns.iter().any(|n| n["class"] == "methods of `string`, `Array` and `number`"),
        "methods are searched now (G561): {a}"
    );
}

/// G561: a built-in method is a candidate, receiver first, named
/// `receiver#name` so it never reads as the stdlib function `string.trim`
/// spells under `import std/string`.
#[test]
fn a_built_in_method_is_a_candidate_receiver_first() {
    let root = project("methods");
    let a = answer(
        &root,
        &["--type", "fn(string) -> string", "--path", "src/main.glyph", "--limit", "500"],
    );
    let ms = matches(&a);
    let trim = find(&ms, "string#trim").cloned().expect("string#trim fits");
    assert_eq!(trim["tier"], "EXACT", "{trim}");
    assert_eq!(trim["kind"], "method");
    assert_eq!(trim["receiver"], "string");
    assert_eq!(trim["call"], "a0.trim()");
    assert_eq!(trim["origin"], "opaque-ts");
    assert!(trim["origin_detail"].as_str().unwrap().contains("check_builtin_members.py"), "{trim}");
    assert!(trim["pub"].is_null() && trim["pub_absent"].is_string(), "{trim}");
    assert!(trim["location"].is_null() && trim["location_absent"].is_string(), "{trim}");
    assert!(trim["examples"].is_null() && trim["examples_absent"].is_string(), "{trim}");
    assert_eq!(trim["importable_from_scope"], true, "{trim}");
    // The stdlib twin is a separate entity, listed beside it.
    assert_eq!(find(&ms, "std/string::trim").unwrap()["tier"], "EXACT");
    assert!(find(&ms, "string.trim").is_none(), "{a}");

    // Optional parameters the query does not pass are left out of the call,
    // and a method with them is not EXACT.
    let slice = find(&ms, "string#slice").cloned().expect("string#slice fits");
    assert_eq!(slice["tier"], "ASSIGNABLE", "{slice}");
    assert_eq!(slice["call"], "a0.slice()");
    assert_eq!(slice["signature"], "fn(string, number?, number?) -> string");
    // Methods come after the project and the stdlib within a tier.
    let pos = |e: &str| ms.iter().position(|m| m["entity"] == e).unwrap();
    assert!(pos("std/string::trim") < pos("string#trim"), "{a}");

    // Excluded and not searched, each method once, adding up to the table.
    let excluded = a["excluded"].as_array().unwrap();
    let names_in = |c: &Value| -> Vec<String> {
        c["names"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_string()).collect()
    };
    let newer = excluded
        .iter()
        .find(|c| c["class"] == "built-in methods newer than the target library")
        .expect("the es2022 class");
    for name in ["string#toWellFormed", "string#isWellFormed", "Array#toSorted", "Array#with"] {
        assert!(names_in(newer).contains(&name.to_string()), "{name}: {newer}");
        assert!(find(&ms, name).is_none(), "{name} was listed");
    }
    let mut seen: Vec<String> = Vec::new();
    for c in excluded.iter().chain(a["not_searched"].as_array().unwrap()) {
        if c["class"].as_str().unwrap().contains("built-in methods") {
            assert_eq!(c["count"], names_in(c).len(), "{c}");
            seen.extend(names_in(c));
        }
    }
    let searched = a["searched"]["methods"].as_u64().unwrap() as usize;
    let table: usize = [
        glyph_typechecker::BuiltinReceiver::String,
        glyph_typechecker::BuiltinReceiver::Array,
        glyph_typechecker::BuiltinReceiver::Number,
        glyph_typechecker::BuiltinReceiver::Bool,
        glyph_typechecker::BuiltinReceiver::BigInt,
    ]
    .iter()
    .map(|r| r.methods().len())
    .sum();
    assert_eq!(searched + seen.len(), table, "{a}");
    let mut dedup = seen.clone();
    dedup.sort();
    dedup.dedup();
    assert_eq!(dedup.len(), seen.len(), "a method is named twice");
}

/// G561: an `Array` method is generic in its element, so it is at most
/// ASSIGNABLE, with the element the receiver binds; a refinement of `string`
/// is a `string` receiver; a record is no receiver at all.
#[test]
fn an_array_method_binds_its_element_and_a_record_is_no_receiver() {
    let root = project("method_receivers");
    std::fs::write(
        root.join("src/kinds.glyph"),
        "module kinds\n\npub type Mode = \"a\" | \"b\"\npub type Row = { id: string }\n",
    )
    .expect("write kinds");
    let a = answer(
        &root,
        &["--type", "fn(Array<string>, string) -> bool", "--path", "src/kinds.glyph", "--limit", "500"],
    );
    let includes = find(&matches(&a), "Array#includes").cloned().expect("Array#includes fits");
    assert_eq!(includes["tier"], "ASSIGNABLE", "{includes}");
    assert_eq!(includes["instantiation"], json!({ "T": "string" }), "{includes}");
    assert_eq!(includes["call"], "a0.includes(a1)");

    let a = answer(&root, &["--type", "fn(Mode) -> string", "--path", "src/kinds.glyph", "--limit", "500"]);
    let upper = find(&matches(&a), "string#toUpperCase").cloned().expect("listed for a literal union");
    assert_eq!(upper["tier"], "ASSIGNABLE", "{upper}");

    let a = answer(&root, &["--type", "fn(Row) -> string", "--path", "src/kinds.glyph", "--limit", "500"]);
    assert!(
        !matches(&a).iter().any(|m| m["kind"] == "method"),
        "a record is no built-in receiver: {a}"
    );

    // Asked async, a method that would fit is left out and counted.
    let a = answer(&root, &["--type", "async fn(string) -> string", "--limit", "500"]);
    assert!(!matches(&a).iter().any(|m| m["kind"] == "method"), "{a}");
    let names: Vec<&str> = a["excluded"][0]["names"].as_array().unwrap().iter().map(|n| n.as_str().unwrap()).collect();
    assert!(names.contains(&"string#trim"), "{names:?}");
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

/// G491: a function value's parameters are compared, so the argument
/// `fn(number) -> void` where `fn(string) -> void` is declared is refused and
/// `text::each` is not listed. The same callback type is `EXACT`.
#[test]
fn a_callback_parameter_of_another_type_is_not_listed() {
    let root = project("g491");
    let a = answer(&root, &["--type", "fn(fn(number) -> void) -> void", "--limit", "500"]);
    assert!(find(&matches(&a), "text::each").is_none(), "{a}");

    let a = answer(&root, &["--type", "fn(fn(string) -> void) -> void"]);
    let each = find(&matches(&a), "text::each").cloned().unwrap();
    assert_eq!(each["tier"], "EXACT", "{each}");
}

/// G264, D72: a bound is checked against the type the call binds, as a call
/// checks it. `label` with `T` bound to `Doc`, which has no `show`, is not
/// listed; `named` with `T` bound to `Named`, its own bound, is `ASSIGNABLE`
/// and says so on a pairing of its own. No answer cites G264 as unchecked.
#[test]
fn a_binding_outside_its_bound_is_not_listed() {
    let root = project("g264");
    let a = answer(&root, &["--type", "fn(Doc) -> string", "--path", "src/text.glyph"]);
    assert!(find(&matches(&a), "text::label").is_none(), "{a}");

    let a = answer(&root, &["--type", "fn(Named) -> string", "--path", "src/text.glyph"]);
    let named = find(&matches(&a), "text::named").cloned().expect("listed");
    assert_eq!(named["tier"], "ASSIGNABLE", "{named}");
    assert_eq!(named["instantiation"], json!({ "T": "Named" }), "{named}");
    let bound = named["pairings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["position"] == "the bound of `T`")
        .cloned()
        .expect("the bound is a pairing");
    assert_eq!(bound["answer"], "COMPATIBLE", "{bound}");
    assert_eq!(bound["declared"], "Named", "{bound}");
    assert!(!a.to_string().contains("G264"), "{a}");
}

const BINDS: &str = "module binds

pub type Mode = \"a\" | \"b\"

pub type Wide = \"a\" | \"b\" | \"c\"

pub type Other2 = \"x\" | \"y\"

pub type Loose = extern_ts(\"any\")

pub fn pair<T>(a: T, b: T) -> T {
  return a
}

pub fn ap<T>(a: T, f: fn(T) -> void) -> T {
  return a
}

pub fn take<T>(f: fn(T) -> void) -> Array<T> {
  return []
}

pub fn cat<T>(a: Array<T>, b: Array<T>) -> Array<T> {
  return b
}
";

fn binds_project(prefix: &str) -> PathBuf {
    let root = project(prefix);
    std::fs::write(root.join("src/binds.glyph"), BINDS).expect("write binds");
    root
}

fn listed(root: &Path, ty: &str, entity: &str) -> Option<Value> {
    let a = answer(root, &["--type", ty, "--path", "src/binds.glyph", "--limit", "1000"]);
    find(&matches(&a), entity).cloned()
}

/// Record 222's rows for G648, G659, G675 and G676: the search binds a candidate
/// through the checker's binder, so it lists what a call accepts. A named
/// union and a literal or a second union join and the instantiation names
/// them; a covering candidate replaces; a callback's parameter binds only a
/// parameter no argument bound; and an undecided candidate never makes a
/// claim with `T = unknown`.
#[test]
fn a_candidate_binds_as_the_call_binds_it() {
    let root = binds_project("binds");
    let tier_and_t = |ty: &str, entity: &str| {
        let m = listed(&root, ty, entity).unwrap_or_else(|| panic!("{entity} is listed for {ty}"));
        (m["tier"].as_str().unwrap().to_string(), m["instantiation"]["T"].clone())
    };
    let assignable = |t: &str| ("ASSIGNABLE".to_string(), json!(t));
    assert_eq!(tier_and_t("fn(Mode, string) -> string", "binds::pair"), assignable("string"));
    assert_eq!(tier_and_t("fn(Mode, Wide) -> Wide", "binds::pair"), assignable("Wide"));
    assert_eq!(tier_and_t("fn(Mode, Other2) -> string", "binds::pair"), assignable("Mode | Other2"));
    assert_eq!(tier_and_t("fn(Mode, \"c\") -> string", "binds::pair"), assignable("Mode | \"c\""));
    assert_eq!(tier_and_t("fn(Mode, fn(string) -> void) -> Mode", "binds::ap"), assignable("Mode"));
    assert_eq!(tier_and_t("fn(fn(string) -> void) -> Array<string>", "binds::take"), assignable("string"));
    let (tier, t) = tier_and_t("fn(unknown, Loose) -> unknown", "binds::pair");
    assert_eq!(tier, "UNDETERMINED");
    assert_eq!(t, Value::Null);
    // G676: one level down, the same. A `?` inside `Array<T>` leaves `T`
    // undecided.
    let (tier, t) = tier_and_t("fn(Array<unknown>, Loose) -> Array<unknown>", "binds::cat");
    assert_eq!(tier, "UNDETERMINED");
    assert_eq!(t, Value::Null);
    // G839: a callback taking `Loose` beside a covariant `unknown` leaves `T`
    // undecided too, since `tsc` keeps `unknown` only where it is assignable
    // to what `Loose` holds, a body the checker does not read.
    let (tier, t) = tier_and_t("fn(unknown, fn(Loose) -> void) -> unknown", "binds::ap");
    assert_eq!(tier, "UNDETERMINED");
    assert_eq!(t, Value::Null);
}

const ALIASES: &str = "module aliases

pub type Fx = fn(string) -> string

pub type Fy = Fx

pub type Gx<T> = fn(T) -> T

pub type Paper = { body: string, }

pub type Ext = extern_ts(\"(s: string) => string\")

const SEED: number = 1

pub type Seeded = typeof SEED

pub fn twice(n: int) -> int {
  return n * 2
}

pub fn loud(s: string) -> string {
  return s
}

pub const LOUD: Fx = loud

pub async fn fetch_upper(s: string) -> string {
  return s
}
";

fn alias_project(prefix: &str) -> PathBuf {
    let root = project(prefix);
    std::fs::write(root.join("src/aliases.glyph"), ALIASES).expect("write aliases");
    root
}

/// Record 210, section 4: a name declared as a function type is read through,
/// so `Fx` and `fn(string) -> string` get the same answer.
#[test]
fn a_function_type_alias_is_read_through() {
    let root = alias_project("alias_fn");
    let spelled = answer(&root, &["--type", "fn(string) -> string", "--path", "src/aliases.glyph", "--limit", "1000"]);
    for name in ["Fx", "Fy", "Gx<string>"] {
        let a = answer(&root, &["--type", name, "--path", "src/aliases.glyph", "--limit", "1000"]);
        assert_eq!(a["query"]["asked"], name, "{a}");
        assert_eq!(a["query"]["read_as"], "fn(string) -> string", "{name}: {a}");
        assert_eq!(a["totals"], spelled["totals"], "{name} answered differently from its expansion");
        assert_eq!(a["matches"], spelled["matches"], "{name} answered differently from its expansion");
    }
}

#[test]
fn an_alias_that_is_not_a_function_type_exits_two_naming_it() {
    let root = alias_project("alias_refusals");
    for (ty, want) in [
        ("Paper", "`Paper` stands for `{ body: string }`, not a function type"),
        ("Gx", "write its type arguments"),
        ("Ext", "`extern_ts` or `typeof`"),
        ("Seeded", "`extern_ts` or `typeof`"),
        ("string", "not a function type"),
    ] {
        let (code, stdout, stderr) = query(&root, &["--type", ty, "--path", "src/aliases.glyph"]);
        assert_eq!(code, 2, "`{ty}` was answered: {stdout}");
        assert!(stderr.contains(want), "`{ty}`: {stderr}");
    }
}

/// Record 210, section 4: `signature` is the declaration as written, so `int`
/// survives; `read_as` is the checker's reading.
#[test]
fn a_candidate_signature_is_the_declaration_as_written() {
    let root = alias_project("written");
    let a = answer(&root, &["--type", "fn(number) -> number", "--path", "src/aliases.glyph", "--limit", "1000"]);
    let twice = find(&matches(&a), "aliases::twice").cloned().expect("twice fits");
    assert_eq!(twice["signature"], "fn(int) -> int", "{twice}");
    assert_eq!(twice["read_as"], "fn(int) -> int", "{twice}");
    let a = answer(&root, &["--type", "fn(string) -> string", "--path", "src/aliases.glyph", "--limit", "1000"]);
    let loud = find(&matches(&a), "aliases::LOUD").cloned().expect("LOUD fits");
    assert_eq!(loud["signature"], "Fx", "{loud}");
    assert_eq!(loud["read_as"], "fn(string) -> string", "{loud}");
}

/// Record 210, section 4: an async candidate that would fit a synchronous
/// query but for `async` is counted and named under `excluded`.
#[test]
fn a_candidate_left_out_for_async_is_counted() {
    let root = alias_project("async_excluded");
    let a = answer(&root, &["--type", "fn(string) -> string", "--limit", "1000"]);
    let ms = matches(&a);
    assert!(find(&ms, "aliases::fetch_upper").is_none(), "{a}");
    let excluded = a["excluded"].as_array().expect("excluded").clone();
    let entry = excluded
        .iter()
        .find(|e| e["class"] == "fits except for async")
        .cloned()
        .expect("the async entry");
    let names: Vec<&str> = entry["names"].as_array().unwrap().iter().map(|n| n.as_str().unwrap()).collect();
    assert!(names.contains(&"aliases::fetch_upper"), "{entry}");
    assert!(names.contains(&"text::fetch_name"), "{entry}");
    assert_eq!(entry["count"], names.len(), "{entry}");

    // Asked async, the synchronous helpers are the ones left out.
    let a = answer(&root, &["--type", "async fn(string) -> string", "--limit", "1000"]);
    assert!(find(&matches(&a), "aliases::fetch_upper").is_some(), "{a}");
    let entry = a["excluded"][0].clone();
    let names: Vec<&str> = entry["names"].as_array().unwrap().iter().map(|n| n.as_str().unwrap()).collect();
    assert!(names.contains(&"text::normalize"), "{entry}");
}

/// Record 210, section 4: the stdlib exports with no signature are split into
/// the functions the search misses and the types and constants that are never
/// candidates.
#[test]
fn the_stdlib_with_no_signature_is_split_by_kind() {
    let root = project("split");
    let a = answer(&root, &["--type", "fn(string) -> string"]);
    let ns = a["not_searched"].as_array().expect("not_searched").clone();
    let class = |name: &str| ns.iter().find(|n| n["class"] == name).cloned().unwrap_or_else(|| panic!("no `{name}`: {a}"));
    let fns = class("stdlib functions with no signature");
    let other = class("stdlib types and constants with no signature");
    let names = |v: &Value| -> Vec<String> {
        v["names"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_string()).collect()
    };
    let (f, o) = (names(&fns), names(&other));
    assert_eq!(fns["count"], f.len());
    assert_eq!(other["count"], o.len());
    assert!(f.contains(&"std/crypto::sha256".to_string()), "{fns}");
    for not_a_function in ["std/schema::MAX_DEPTH", "std/decimal::zero", "std/option::None", "std/fs::ErrorKind"] {
        assert!(o.contains(&not_a_function.to_string()), "{not_a_function}: {other}");
        assert!(!f.contains(&not_a_function.to_string()), "{not_a_function} counted as a function");
    }
    assert!(!ns.iter().any(|n| n["class"] == "stdlib exports with no signature"), "{a}");
}

/// Record 216, section 1c: 0.1.198's `std/bigint` rows are candidates with
/// their full signatures, and neither is counted as a stdlib export the
/// search holds no signature for.
#[test]
fn the_bigint_conversions_are_candidates() {
    let root = project("bigint");
    let a = answer(&root, &["--type", "fn(number) -> Result<bigint, string>"]);
    let from = find(&matches(&a), "std/bigint::from_number").cloned().expect("listed");
    assert_eq!(from["tier"], "EXACT", "{from}");
    let a = answer(&root, &["--type", "fn(bigint) -> Result<number, string>"]);
    let to = find(&matches(&a), "std/bigint::to_number").cloned().expect("listed");
    assert_eq!(to["tier"], "EXACT", "{to}");
    for class in a["not_searched"].as_array().unwrap() {
        let names = class["names"].as_array().cloned().unwrap_or_default();
        assert!(!names.iter().any(|n| n.as_str().unwrap_or("").starts_with("std/bigint::")), "{class}");
    }
}
