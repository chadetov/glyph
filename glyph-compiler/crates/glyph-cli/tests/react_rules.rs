//! Rules React holds a component to that its types alone do not state.
//!
//! E0261 (G594, D83): an effect returns nothing or a cleanup `fn() -> void`,
//! since React calls what an effect returns as its cleanup. `tsc` refuses the
//! other returns too (TS2345 against `EffectCallback`); Glyph refuses them
//! under `--no-tsc` and in the editor, reading the value an unannotated lambda
//! returns off its body, or off the return its signature carries (D98) when
//! the lambda is passed by name.
//!
//! E0262 (G596, D84): a hook runs exactly once per render, since React tells
//! hooks apart by the order they are called in. A Glyph-only rule; `tsc`
//! does not check it.
//!
//! Each test writes a project with a `node_modules/@types/react/package.json`
//! naming a version, and runs `check --no-tsc` through the binary.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn project(prefix: &str, react_types: Option<&str>, src: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("glyph_react_rules_{prefix}_{}_{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("create temp dir");
    if let Some(version) = react_types {
        let types = dir.join("node_modules/@types/react");
        std::fs::create_dir_all(&types).expect("create types dir");
        std::fs::write(
            types.join("package.json"),
            format!("{{\n  \"name\": \"@types/react\",\n  \"version\": \"{version}\"\n}}\n"),
        )
        .expect("write manifest");
    }
    std::fs::write(dir.join("src/main.glyph"), src).expect("write module");
    dir
}

/// One error: `(code, line, message, help)`.
type Diag = (String, u64, String, String);

/// `check --no-tsc --json` over `src`: the exit code and every error, as
/// `(code, line, message, help)`; the JSON's line is 1-based.
fn check(dir: &Path) -> (Option<i32>, Vec<Diag>) {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .args(["check", "--no-test", "--no-tsc", "--json", "src"])
        .output()
        .expect("run glyph");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let v: Value = serde_json::from_str(&text).unwrap_or_else(|e| {
        panic!("check did not print JSON ({e}):\n{text}\n{}", String::from_utf8_lossy(&out.stderr))
    });
    let diags = v["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d["severity"] == "error")
        .map(|d| {
            (
                d["code"].as_str().unwrap_or("").to_string(),
                d["range"]["start"]["line"].as_u64().unwrap_or(0),
                d["message"].as_str().unwrap_or("").to_string(),
                d["help"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    (out.status.code(), diags)
}

/// One component around `body`, with every import the probes use.
fn component(body: &str) -> String {
    format!(
        "module main\n\nimport react {{ useEffect, useLayoutEffect, useInsertionEffect }}\nimport std/storage\nimport std/io\n\n\
         pub component Page() {{\n{body}\n  return <div>hi</div>\n}}\n"
    )
}

fn codes_at(src: &str) -> Vec<(String, u64)> {
    let dir = project("effect", Some("18.3.31"), src);
    check(&dir).1.into_iter().map(|(c, l, _, _)| (c, l)).collect()
}

/// The record's probe table (record 208, R2), one effect per line: the
/// value an unannotated effect's tail returns is judged, and `-> void`, a
/// `void` tail and a cleanup pass.
#[test]
fn the_probe_table() {
    let probes: &[(&str, bool)] = &[
        ("  useEffect(fn() { storage.set(\"k\", \"v\") }, [])", true),
        ("  useEffect(fn() -> void { storage.set(\"k\", \"v\") }, [])", false),
        ("  useEffect(fn() { io.println(\"x\") }, [])", false),
        ("  useEffect(fn() { return fn() -> void { storage.remove(\"k\") } }, [])", false),
        ("  useEffect(fn() { 5 }, [])", true),
    ];
    for (line, refused) in probes {
        let found = codes_at(&component(line));
        let want: Vec<(String, u64)> = match refused {
            true => vec![("E0261".to_string(), 8)],
            false => Vec::new(),
        };
        assert_eq!(found, want, "{line}");
    }
}

/// G661: an async lambda's return is now read off its body, and an async
/// effect is still D40's refusal alone (D83 does not judge it), whether it
/// returns nothing or a value.
#[test]
fn an_async_effect_stays_one_d40_refusal() {
    for line in [
        "  useEffect(async fn() { io.println(\"x\") }, [])",
        "  useEffect(async fn() { 5 }, [])",
    ] {
        assert_eq!(codes_at(&component(line)), vec![("E0211".to_string(), 8)], "{line}");
    }
}

/// The message names the tail and why it matters, and the help names both
/// repairs.
#[test]
fn the_message_names_the_returned_tail() {
    let dir = project("msg", Some("18.3.31"), &component("  useEffect(fn() { storage.set(\"k\", \"v\") }, [])"));
    let (code, diags) = check(&dir);
    assert_eq!(code, Some(1));
    let (c, _, message, help) = &diags[0];
    assert_eq!(c, "E0261");
    assert_eq!(
        message,
        "`storage.set(\"k\", \"v\")` is the effect's last expression, so the lambda returns it, and React calls what an effect returns as its cleanup"
    );
    assert_eq!(help, "annotate the lambda `-> void`, or return a cleanup `fn() -> void { … }`");
}

/// Every refusal here is one `tsc` makes against `EffectCallback` (checked
/// with TypeScript 5.6 on `@types/react` 18.3): a `return`ed value, an arm
/// of a returned `match`, a cleanup that returns a value, a cleanup that
/// takes a parameter, an effect passed by name that returns a value, and the
/// other two effect hooks under both import spellings.
#[test]
fn every_form_of_a_returned_value_is_judged() {
    let src = "module main\n\nimport react { useEffect, useLayoutEffect, useInsertionEffect }\nimport react\nimport std/storage\nimport std/io\n\n\
fn named_five() -> number {\n  return 5\n}\n\n\
pub component Page(props: { on: bool, }) {\n\
  useEffect(fn() { return 5 }, [])\n\
  useEffect(fn() { match props.on { true => 1, false => 2, } }, [])\n\
  useLayoutEffect(fn() { return fn() { storage.set(\"k\", \"v\") } }, [])\n\
  useEffect(fn() { return fn(x: number) -> void { io.println(\"x\") } }, [])\n\
  useEffect(named_five, [])\n\
  useInsertionEffect(fn() { storage.set(\"k\", \"v\") }, [])\n\
  react.useEffect(fn() { storage.set(\"k\", \"v\") }, [])\n\
  return <div>hi</div>\n}\n";
    let found = codes_at(src);
    let lines: Vec<u64> = found.iter().map(|(_, l)| *l).collect();
    assert!(found.iter().all(|(c, _)| c == "E0261"), "{found:?}");
    assert_eq!(lines, vec![13, 14, 14, 15, 16, 17, 18, 19], "{found:?}");
}

/// G595, D98. A lambda bound by `let` and passed by name is judged by the
/// return its signature carries, which is what its body returns: a `Result`
/// tail is E0261 at the name, the TS2345 `tsc` reports there, and a lambda
/// whose tail is a `void` call, or that is written `-> void`, passes.
#[test]
fn a_lambda_bound_by_let_and_passed_by_name_is_judged() {
    let body = "  let effect = fn() { storage.set(\"k\", \"v\") }\n  useEffect(effect, [])\n  \
                let quiet = fn() { io.println(\"x\") }\n  useEffect(quiet, [])\n  \
                let typed = fn() -> void { storage.set(\"k\", \"v\") }\n  useEffect(typed, [])";
    let dir = project("byname", Some("18.3.31"), &component(body));
    let (code, diags) = check(&dir);
    assert_eq!(code, Some(1), "{diags:?}");
    let found: Vec<(&str, u64)> = diags.iter().map(|(c, l, _, _)| (c.as_str(), *l)).collect();
    assert_eq!(found, vec![("E0261", 9)], "{diags:?}");
    assert_eq!(
        diags[0].2,
        "`effect` returns `Result<void, storage.StorageError>`, and React calls what an effect returns as its cleanup"
    );
}

/// G660, record 229. A declared type at `useMemo`'s result reaches its `T`
/// before the factory's literal widens, as `tsc`'s return-type inference
/// does: `let m: Mode = useMemo(fn() { "light" }, [])` is accepted, where it
/// was E0204 "found `string`". A literal outside the set is still refused,
/// naming it (TS2322 `"dim"`), and an unannotated `let` still widens.
#[test]
fn a_declared_type_reaches_the_literal_a_memo_factory_returns() {
    let src = "module main\n\nimport react { useMemo }\n\ntype Mode = \"light\" | \"dark\"\n\n\
               pub component Page(props: { dark: bool, }) {\n  \
               let m: Mode = useMemo(fn() { \"light\" }, [])\n  \
               let n: Mode = useMemo(fn() { match props.dark {\n    true => \"dark\",\n    false => \"light\",\n  } }, [props.dark])\n  \
               let w: Mode = useMemo(fn() { \"dim\" }, [])\n  \
               let u = useMemo(fn() { \"light\" }, [])\n  \
               let u2: Mode = u\n  \
               return <div>{m}{n}{w}{u2}</div>\n}\n";
    let dir = project("memo", Some("18.3.31"), src);
    let (code, diags) = check(&dir);
    assert_eq!(code, Some(1), "{diags:?}");
    let found: Vec<(&str, u64, &str)> = diags.iter().map(|(c, l, m, _)| (c.as_str(), *l, m.as_str())).collect();
    assert_eq!(
        found,
        vec![
            ("E0204", 13, "type mismatch: expected `Mode`, found `\"dim\"`"),
            ("E0204", 15, "type mismatch: expected `Mode`, found `string`"),
        ],
        "{diags:?}"
    );
}

/// What `tsc` accepts passes: a cleanup that returns nothing, a `match`
/// whose arms produce nothing, a cleanup through a declared function type,
/// a named effect returning `void`, and an `async` effect, which D40 refuses
/// on its own (one mistake, one diagnostic).
#[test]
fn nothing_and_cleanups_pass() {
    let src = "module main\n\nimport react { useEffect }\nimport std/io\n\n\
type Cleanup = fn() -> void\n\n\
fn make_cleanup() -> Cleanup {\n  return fn() -> void { io.println(\"bye\") }\n}\n\n\
fn named_void() {\n  io.println(\"x\")\n}\n\n\
pub component Page(props: { on: bool, }) {\n\
  useEffect(fn() { return fn() { io.println(\"bye\") } }, [])\n\
  useEffect(fn() { match props.on { true => { io.println(\"a\") }, false => { io.println(\"b\") }, } }, [])\n\
  useEffect(fn() { make_cleanup() }, [])\n\
  useEffect(named_void, [])\n\
  useEffect(fn() { let x = 1 }, [])\n\
  return <div>hi</div>\n}\n";
    let found: Vec<(String, u64)> = codes_at(src);
    assert!(found.is_empty(), "{found:?}");
}

/// Under `@types/react` 19 the rule is the same: 19's `EffectCallback` is
/// 18's, and `tsc` refuses the same effect against it (TS2345, G637).
#[test]
fn the_effect_is_judged_under_19() {
    let dir = project("effect19", Some("19.3.3"), &component("  useEffect(fn() { storage.set(\"k\", \"v\") }, [])"));
    let (code, diags) = check(&dir);
    assert_eq!(code, Some(1));
    assert_eq!(diags.iter().map(|d| (d.0.as_str(), d.1)).collect::<Vec<_>>(), vec![("E0261", 8)], "{diags:?}");
}

/// The rule reads React's own declarations, so under a major the table does
/// not model, or none, nothing is judged and `tsc` keeps it.
#[test]
fn another_react_version_or_none_is_not_judged() {
    for version in [Some("17.0.2"), None] {
        let dir = project("other", version, &component("  useEffect(fn() { storage.set(\"k\", \"v\") }, [])"));
        let (code, diags) = check(&dir);
        assert_eq!((code, diags.len()), (Some(0), 0), "{version:?}: {diags:?}");
    }
}

// ----- E0262, the rules of hooks (G596, D84) -----

/// A component's module around `body`, with `use_counter`, a Glyph hook
/// that calls `useState`, declared beside it.
fn with_hook(body: &str) -> String {
    format!(
        "module main\n\nimport react {{ useState, useEffect }}\nimport std/io\n\n\
         fn use_counter() -> number {{\n  let [n, _set] = useState(0)\n  return n\n}}\n\n\
         pub component Page(props: {{ on: bool, items: Array<string>, }}) {{\n{body}\n  return <div>hi</div>\n}}\n"
    )
}

fn hook_codes(src: &str, types: Option<&str>) -> Vec<(String, u64)> {
    let dir = project("hooks", types, src);
    check(&dir).1.into_iter().map(|(c, l, _, _)| (c, l)).collect()
}

/// The record's probe table (record 208, R3). Line 12 is the first line of
/// the body.
#[test]
fn the_rules_of_hooks_probe_table() {
    let probes: &[(&str, Vec<u64>)] = &[
        ("  match props.on {\n    true => { let [a, _b] = useState(0) },\n    false => {},\n  }", vec![13]),
        ("  for item in props.items {\n    let [a, _b] = useState(item)\n  }", vec![13]),
        ("  match props.on {\n    true => { return <p/> },\n    false => {},\n  }\n  let [a, _b] = useState(0)", vec![16]),
        ("  let n = use_counter()", vec![]),
        ("  match props.on {\n    true => { let n = use_counter() },\n    false => {},\n  }", vec![13]),
    ];
    for (body, lines) in probes {
        let found = hook_codes(&with_hook(body), Some("18.3.31"));
        let want: Vec<(String, u64)> = lines.iter().map(|l| ("E0262".to_string(), *l)).collect();
        assert_eq!(found, want, "{body}");
    }
}

/// The message says where the call sits and why order matters; a Glyph hook
/// names the hook it calls.
#[test]
fn the_message_names_the_place_and_the_hook() {
    let dir = project(
        "hookmsg",
        Some("18.3.31"),
        &with_hook("  match props.on {\n    true => { let [a, _b] = useState(0) },\n    false => { let n = use_counter() },\n  }"),
    );
    let (code, diags) = check(&dir);
    assert_eq!(code, Some(1));
    assert_eq!(
        diags[0].2,
        "`useState` is called inside a `match` arm, so it runs on some renders and not others; React matches hook calls by their order"
    );
    assert_eq!(diags[0].3, "call it at the top of `Page` and use its value inside the arm");
    assert_eq!(
        diags[1].2,
        "`use_counter` calls the hook `useState` and is called inside a `match` arm, so it runs on some renders and not others; React matches hook calls by their order"
    );
}

/// The other places a hook call does not run once per render: a `loop`, a
/// lambda, a `defer`, the children of `<if>` and `<for>`, and after a `?`.
/// A hook's own body is held to the same rule, and being a hook is read
/// through any number of Glyph functions.
#[test]
fn every_place_that_skips_or_repeats_a_call_is_refused() {
    let src = "module main\n\nimport react { useState, useRef }\nimport std/io\n\n\
fn use_counter() -> number {\n  let [n, _set] = useState(0)\n  return n\n}\n\n\
fn use_twice() -> number {\n  return use_counter()\n}\n\n\
fn use_checked(r: Result<number, string>) -> Result<number, string> {\n  let v = r?\n  let n = use_counter()\n  return Ok(v + n)\n}\n\n\
pub component Page(props: { on: bool, items: Array<string>, }) {\n\
  loop {\n    let r = useRef(0)\n    break\n  }\n\
  let f = fn() { let r = useRef(0) }\n\
  let x = <div>\n    <if cond={props.on}>{use_twice()}</if>\n    <for item in={props.items} key={item}>{use_counter()}</for>\n  </div>\n\
  return <div>{x}</div>\n}\n";
    let found = hook_codes(src, Some("18.3.31"));
    let lines: Vec<u64> = found.iter().map(|(_, l)| *l).collect();
    assert!(found.iter().all(|(c, _)| c == "E0262"), "{found:?}");
    assert_eq!(lines, vec![17, 23, 26, 28, 29], "{found:?}");
}

/// Calls at the top of a component or a hook pass, in any statement shape;
/// a `match` with no `return`, a lambda's own `return` and a hook called
/// after a `for` that cannot leave the body are no reason to refuse.
#[test]
fn calls_at_the_top_pass() {
    let src = "module main\n\nimport react { useState, useEffect, useMemo }\nimport std/io\n\n\
fn use_counter() -> number {\n  let [n, _set] = useState(0)\n  return n\n}\n\n\
pub component Page(props: { on: bool, items: Array<string>, }) {\n\
  let [a, set_a] = useState(0)\n\
  let label = match props.on {\n    true => \"on\",\n    false => \"off\",\n  }\n\
  for item in props.items {\n    io.println(item)\n  }\n\
  let pick = fn(n: number) -> number {\n    return n + 1\n  }\n\
  useEffect(fn() -> void { io.println(label) }, [label])\n\
  let doubled = useMemo(fn() -> number { return a * 2 }, [a])\n\
  let n = use_counter()\n\
  return <button on_click={fn() { set_a(pick(a)) }}>{label}{doubled}{n}</button>\n}\n";
    let found = hook_codes(src, Some("18.3.31"));
    assert!(found.is_empty(), "{found:?}");
}

/// Glyph names decide nothing: a function named `use_x` that calls no hook
/// is not one, and a hook with any name is.
#[test]
fn names_decide_nothing() {
    let src = "module main\n\nimport react { useState }\n\n\
fn use_label(on: bool) -> string {\n  return match on {\n    true => \"on\",\n    false => \"off\",\n  }\n}\n\n\
fn counter() -> number {\n  let [n, _set] = useState(0)\n  return n\n}\n\n\
pub component Page(props: { on: bool, }) {\n\
  let s = match props.on {\n    true => use_label(true),\n    false => \"x\",\n  }\n\
  let n = match props.on {\n    true => counter(),\n    false => 0,\n  }\n\
  return <div>{s}{n}</div>\n}\n";
    let found = hook_codes(src, Some("18.3.31"));
    assert_eq!(found, vec![("E0262".to_string(), 23)], "{found:?}");
}

/// A hook call read by index is still a hook call (record 223): `useState(0)[0]`
/// inside a `match` arm, or after a statement that can return early, is
/// E0262 at the call, and the index read itself draws nothing.
#[test]
fn an_indexed_hook_call_is_still_a_call() {
    let probes: &[(&str, Vec<u64>)] = &[
        ("  match props.on {\n    true => { let v = useState(0)[0] },\n    false => {},\n  }", vec![13]),
        ("  match props.on {\n    true => { return <p/> },\n    false => {},\n  }\n  let v = useState(0)[0]", vec![16]),
        ("  let v = useState(0)[0]", vec![]),
    ];
    for (body, lines) in probes {
        let found = hook_codes(&with_hook(body), Some("18.3.31"));
        let want: Vec<(String, u64)> = lines.iter().map(|l| ("E0262".to_string(), *l)).collect();
        assert_eq!(found, want, "{body}");
    }
}

/// The rule is React's at run time, not a type: it holds whichever
/// `@types/react` is installed, or none.
#[test]
fn the_rule_holds_without_types() {
    for types in [None, Some("19.0.1")] {
        let found = hook_codes(&with_hook("  for item in props.items {\n    let [a, _b] = useState(item)\n  }"), types);
        assert_eq!(found, vec![("E0262".to_string(), 13)], "{types:?}");
    }
}

/// A hook a sibling module declares is a hook under a named import and
/// through the namespace alike, and a sibling's function that calls none is
/// not one.
#[test]
fn a_siblings_hook_is_a_hook_under_either_spelling() {
    let main = "module main\n\nimport hooks { counter, plain }\nimport hooks as h\n\n\
pub component Page(props: { on: bool, }) {\n\
  let a = counter()\n\
  let x = match props.on {\n    true => counter(),\n    false => h.counter(),\n  }\n\
  let y = match props.on {\n    true => plain(),\n    false => h.plain(),\n  }\n\
  return <div>{a}{x}{y}</div>\n}\n";
    let dir = project("sibling", Some("18.3.31"), main);
    std::fs::write(
        dir.join("src/hooks.glyph"),
        "module hooks\n\nimport react { useState }\n\n\
pub fn counter() -> number {\n  let [n, _set] = useState(0)\n  return n\n}\n\n\
pub fn plain() -> number {\n  return 1\n}\n",
    )
    .expect("write sibling");
    let found: Vec<(String, u64)> = check(&dir).1.into_iter().map(|(c, l, _, _)| (c, l)).collect();
    assert_eq!(found, vec![("E0262".to_string(), 9), ("E0262".to_string(), 10)], "{found:?}");
}

/// G689, record 243: React 19's `useActionState`, `useOptimistic` and
/// `useEffectEvent` are hooks to D84, whichever major is installed. `use` is
/// not: React documents that it may be called inside a condition, so a
/// `match` arm calling it is accepted.
#[test]
fn react_19s_hooks_are_hooks_and_use_is_not() {
    let src = r#"module main

import react { useState, useOptimistic, useActionState, useEffectEvent, use, createContext }

const Theme = createContext("light")

fn act(s: number) -> number {
  return s + 1
}

pub component H(props: { on: bool }) {
  let a = match props.on {
    true => useOptimistic(1),
    false => useState(2),
  }
  let b = match props.on {
    true => useActionState(act, 0),
    false => 0,
  }
  let c = match props.on {
    true => useEffectEvent(fn() { }),
    false => fn() { },
  }
  let v = match props.on {
    true => use(Theme),
    false => "dark",
  }
  return <div>{v}</div>
}
"#;
    for types in [Some("19.3.3"), Some("18.3.31"), None] {
        assert_eq!(
            hook_codes(src, types),
            vec![
                ("E0262".to_string(), 13),
                ("E0262".to_string(), 14),
                ("E0262".to_string(), 17),
                ("E0262".to_string(), 21),
            ],
            "{types:?}"
        );
    }
}
