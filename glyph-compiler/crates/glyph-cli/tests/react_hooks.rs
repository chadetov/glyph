//! React's hooks are typed from the checker's modeled table when the project
//! installs `@types/react` 18 (G257, D82) or 19 (G637).
//!
//! Each test writes a project with a `node_modules/@types/react/package.json`
//! naming a version, and runs `check --no-tsc` through the binary. The
//! declarations themselves are not needed: the checker reads the version and
//! nothing else, and `scripts/check_react_model.py` holds the table to the
//! real declarations.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn project(prefix: &str, react_types: Option<&str>, src: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("glyph_react_{prefix}_{}_{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("create temp dir");
    if let Some(version) = react_types {
        let types = dir.join("node_modules/@types/react");
        std::fs::create_dir_all(&types).expect("create types dir");
        std::fs::write(
            types.join("package.json"),
            format!("{{\n  \"name\": \"@types/react\",\n  \"version\": \"{version}\",\n  \"typesVersions\": {{ \"<=5.0\": {{ \"*\": [\"ts5.0/*\"] }} }}\n}}\n"),
        )
        .expect("write manifest");
    }
    std::fs::write(dir.join("src/main.glyph"), src).expect("write module");
    dir
}

fn glyph(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run glyph")
}

/// `check --no-tsc --json`: the exit code and every diagnostic but the
/// unused-name lint, as `(code, line, message)`; the JSON's line is
/// 1-based.
fn check(dir: &Path) -> (Option<i32>, Vec<(String, u64, String)>) {
    let out = glyph(dir, &["check", "--no-test", "--no-tsc", "--json", "src"]);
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
            )
        })
        .collect();
    (out.status.code(), diags)
}

const PROBE: &str = r#"module main

import react { useState, useReducer, useMemo, useCallback, useRef }

type Act = | Inc | Dec

fn reduce(s: number, a: Act) -> number {
  return match a {
    Inc => s + 1,
    Dec => s - 1,
  }
}

pub component Counter() {
  let [count, set_count] = useState(0)
  let n1: string = count
  let l = count.lenght
  set_count("a")
  let [st, dispatch] = useReducer(reduce, 0)
  let n2: string = st
  dispatch(5)
  let n3: string = useMemo(fn() -> number { return count + 1 }, [count])
  let n4: string = useRef(0).current
  let n5: string = useCallback(fn(x: number) -> number { return x + 1 }, [])(1)
  return <div>{n1}{l}{n2}{n3}{n4}{n5}</div>
}
"#;

/// The record's probe: the eight lines `tsc` refuses are eight errors, at
/// those lines, under `--no-tsc`.
#[test]
fn the_eight_lines_tsc_refuses_are_refused_without_tsc() {
    let dir = project("probe", Some("18.3.31"), PROBE);
    let (code, diags) = check(&dir);
    assert_eq!(code, Some(1), "{diags:?}");
    let at: Vec<(&str, u64)> = diags.iter().map(|(c, l, _)| (c.as_str(), *l)).collect();
    assert_eq!(
        at,
        vec![
            ("E0204", 16),
            ("E0210", 17),
            ("E0211", 18),
            ("E0204", 20),
            ("E0211", 21),
            ("E0204", 22),
            ("E0204", 23),
            ("E0204", 24),
        ],
        "{diags:?}"
    );
    let setter = &diags[2].2;
    assert!(setter.contains("expected `SetStateAction<number>`, found `string`"), "{setter}");
    assert!(setter.contains("a `string` is neither a `number` nor a `fn(number) -> number`"), "{setter}");
    assert!(diags[4].2.contains("expected `Act`, found `number`"), "{}", diags[4].2);
}

/// The record's probe under `@types/react` 19 (G637): the same eight lines,
/// the same codes and the same setter message. `tsc` refuses each of them
/// against 19.3.3's declarations as it does against 18's.
#[test]
fn the_eight_lines_are_refused_the_same_under_19() {
    let dir = project("probe19", Some("19.3.3"), PROBE);
    let (code, diags) = check(&dir);
    assert_eq!(code, Some(1), "{diags:?}");
    let at: Vec<(&str, u64)> = diags.iter().map(|(c, l, _)| (c.as_str(), *l)).collect();
    assert_eq!(
        at,
        vec![
            ("E0204", 16),
            ("E0210", 17),
            ("E0211", 18),
            ("E0204", 20),
            ("E0211", 21),
            ("E0204", 22),
            ("E0204", 23),
            ("E0204", 24),
        ],
        "{diags:?}"
    );
    let setter = &diags[2].2;
    assert!(setter.contains("expected `SetStateAction<number>`, found `string`"), "{setter}");
    assert!(setter.contains("a `string` is neither a `number` nor a `fn(number) -> number`"), "{setter}");
}

/// The same program is checked as before under a major the table does not
/// model, and with none installed: every hook is `tsc`'s alone.
#[test]
fn another_react_version_or_none_types_nothing() {
    for version in [Some("17.0.2"), Some("20.0.0"), None] {
        let dir = project("other", version, PROBE);
        let (code, diags) = check(&dir);
        assert_eq!(code, Some(0), "{version:?}: {diags:?}");
    }
}

/// The calls the record lists as accepted are accepted.
#[test]
fn an_updater_a_setter_passed_on_and_a_ref_write_are_accepted() {
    let src = r#"module main

import react { useState, useReducer, useRef, useEffect, Dispatch, SetStateAction }

type Act = | Inc | Dec

fn reduce(s: number, a: Act) -> number {
  return match a {
    Inc => s + 1,
    Dec => s - 1,
  }
}

fn takes_num_setter(f: fn(number) -> void) -> void {
  f(1)
}

fn takes_act(f: fn(Act) -> void) -> void {
  f(Inc)
}

fn takes_dispatch(f: Dispatch<SetStateAction<number>>) -> void {
  f(2)
}

pub component Counter() {
  let [count, set_count] = useState(0)
  set_count(fn(c: number) -> number { return c + 1 })
  takes_num_setter(set_count)
  takes_dispatch(set_count)
  let [st, dispatch] = useReducer(reduce, 0)
  takes_act(dispatch)
  let r = useRef(0)
  mut r.current = 3
  let [name, set_name] = useState("")
  set_name("x")
  let [later, set_later] = useState(fn() -> number { return 4 })
  set_later(later + 1)
  useEffect(fn() -> void { set_count(count + 1) })
  useEffect(fn() -> void { set_count(count + 1) }, [count])
  return <div>{count}{st}{r.current}{name}</div>
}
"#;
    for version in ["18.3.31", "19.3.3"] {
        let dir = project("accepted", Some(version), src);
        let (code, diags) = check(&dir);
        assert_eq!((code, diags.clone()), (Some(0), Vec::new()), "{version}: {diags:?}");
    }
}

/// `useRef()` with no argument: 18 declares it (`useRef<T = undefined>()`),
/// so it is left to `tsc`; 19 does not, and `tsc` refuses it (TS2554,
/// "Expected 1 arguments, but got 0"), so it is refused here too (G637).
#[test]
fn use_ref_with_no_argument_follows_the_installed_major() {
    let src = r#"module main

import react { useRef }

pub component C() {
  let empty = useRef()
  return <div>{empty.current}</div>
}
"#;
    let (code, diags) = check(&project("ref0_18", Some("18.3.31"), src));
    assert_eq!((code, diags.clone()), (Some(0), Vec::new()), "{diags:?}");
    let (code, diags) = check(&project("ref0_19", Some("19.3.3"), src));
    assert_eq!(code, Some(1), "{diags:?}");
    assert_eq!(diags.iter().map(|d| (d.0.as_str(), d.1)).collect::<Vec<_>>(), vec![("E0213", 6)], "{diags:?}");
    assert!(diags[0].2.contains("expected 1, found 0"), "{}", diags[0].2);
}

/// Under 19 `useRef` returns a `RefObject<T>`, the record `{ current: T }`:
/// its `current` reads and is written as a `T`, and it passes where 19's
/// `RefObject<T>` or the `MutableRefObject<T>` 19 still declares is written.
#[test]
fn use_ref_under_19_is_a_ref_object() {
    let src = r#"module main

import react { useRef, RefObject, MutableRefObject }

fn takes(r: RefObject<number>) -> number {
  return r.current
}

fn takes_mutable(r: MutableRefObject<number>) -> number {
  return r.current
}

pub component C() {
  let r = useRef(0)
  mut r.current = 3
  let n = takes(r) + takes_mutable(r)
  mut r.current = "x"
  let s: string = r.current
  return <div>{n}{s}</div>
}
"#;
    let (code, diags) = check(&project("refobj19", Some("19.3.3"), src));
    assert_eq!(code, Some(1), "{diags:?}");
    assert_eq!(
        diags.iter().map(|d| (d.0.as_str(), d.1)).collect::<Vec<_>>(),
        vec![("E0204", 17), ("E0204", 18)],
        "{diags:?}"
    );
}

/// G687. `useRef<number>(nullable.none())` is React's `useRef<T>(initialValue:
/// T | null)` overload, which both majors declare and `tsc` accepts. It is
/// left to `tsc`; it was a false E0211 ("expected `number`, found
/// `Nullable<?>`") under 18. A written `Nullable` type argument is still
/// the modeled row, as the element-ref spelling needs.
#[test]
fn a_null_initial_under_a_plain_type_argument_is_left_to_tsc() {
    let src = r#"module main

import react { useRef }
import std/nullable

pub component C() {
  let r = useRef<number>(nullable.none())
  let s = useRef<Nullable<number>>(nullable.none())
  let t: Nullable<number> = s.current
  let u: string = s.current
  return <div>{t}{u}{r.current}</div>
}
"#;
    for version in ["18.3.31", "19.3.3"] {
        let (code, diags) = check(&project("refnull", Some(version), src));
        assert_eq!(code, Some(1), "{version}: {diags:?}");
        assert_eq!(
            diags.iter().map(|d| (d.0.as_str(), d.1)).collect::<Vec<_>>(),
            vec![("E0204", 10)],
            "{version}: {diags:?}"
        );
    }
}

/// G688. A reducer that is not generic binds `S` and `A` from its own
/// parameters, as React's types do, so an initial state that is one of the
/// reducer's literals is accepted and the state keeps the reducer's type.
/// Both majors' `tsc` accept `useReducer(flip, "light")`; the published
/// 0.1.224 refused it under 18 ("expected `fn(string, Act) -> string`"). An
/// initial state of another type is still refused (TS2345).
#[test]
fn a_reducer_binds_the_state_from_its_own_parameters() {
    let src = r#"module main

import react { useReducer, Dispatch }

type Act = | Inc | Dec
type Mode = "light" | "dark"

fn flip(m: Mode, a: Act) -> Mode {
  return match m {
    "light" => "dark",
    "dark" => "light",
  }
}

fn takes(d: Dispatch<Act>) -> void {
  d(Inc)
}

pub component C() {
  let [m, flip_it] = useReducer(flip, "light")
  let k: Mode = m
  takes(flip_it)
  let [bad, _d] = useReducer(flip, "dim")
  return <div>{k}{bad}</div>
}
"#;
    for version in ["18.3.31", "19.3.3"] {
        let (code, diags) = check(&project("reducer", Some(version), src));
        assert_eq!(code, Some(1), "{version}: {diags:?}");
        assert_eq!(
            diags.iter().map(|d| (d.0.as_str(), d.1)).collect::<Vec<_>>(),
            vec![("E0211", 23)],
            "{version}: {diags:?}"
        );
    }
}

/// A write to a ref's `current` is compared with the ref's type (G501).
#[test]
fn a_ref_write_of_another_type_is_refused() {
    let src = r#"module main

import react { useRef }

pub component C() {
  let r = useRef(0)
  mut r.current = "x"
  return <div>{r.current}</div>
}
"#;
    let dir = project("refwrite", Some("18.3.31"), src);
    let (code, diags) = check(&dir);
    assert_eq!(code, Some(1));
    assert_eq!(diags.iter().map(|d| (d.0.as_str(), d.1)).collect::<Vec<_>>(), vec![("E0204", 7)], "{diags:?}");
}

/// The namespace spelling reaches the same table: `react.useState` and a
/// written `react.Dispatch` are the named imports' types.
#[test]
fn the_namespace_spelling_is_typed_the_same() {
    let src = r#"module main

import react

fn takes(f: react.Dispatch<react.SetStateAction<number>>) -> void {
  f(1)
}

pub component C() {
  let [count, set_count] = react.useState(0)
  let n: string = count
  set_count("a")
  takes(set_count)
  return <div>{n}</div>
}
"#;
    let dir = project("namespace", Some("18.3.31"), src);
    let (code, diags) = check(&dir);
    assert_eq!(code, Some(1));
    assert_eq!(
        diags.iter().map(|d| (d.0.as_str(), d.1)).collect::<Vec<_>>(),
        vec![("E0204", 11), ("E0211", 12)],
        "{diags:?}"
    );
}

/// A written type argument wins, the lazy form binds the function's return,
/// and the forms the table leaves to `tsc` refuse nothing.
#[test]
fn written_type_arguments_lazy_state_and_undecided_forms() {
    let src = r#"module main

import react { useState, useReducer, useRef }
import std/option { Option, Some, None }

fn bump(s: number) -> number {
  return s + 1
}

pub component C() {
  let [o, set_o] = useState<Option<string>>(None)
  set_o(Some("a"))
  set_o(5)
  let [lazy, _] = useState(fn() -> number { return 1 })
  let a: string = lazy
  let [u, set_u] = useState()
  set_u(5)
  let [one, tick] = useReducer(bump, 0)
  tick()
  let empty = useRef()
  return <div>{u}{one}{a}</div>
}
"#;
    let dir = project("forms", Some("18.3.31"), src);
    let (_, diags) = check(&dir);
    assert_eq!(
        diags.iter().map(|d| (d.0.as_str(), d.1)).collect::<Vec<_>>(),
        vec![("E0211", 13), ("E0204", 15)],
        "{diags:?}"
    );
}

/// A pattern of another length is refused, as `tsc` refuses the emitted
/// `satisfies readonly [unknown, unknown, unknown]` (TS1360) and the third
/// element (TS2493). Record 223's `destr3`: the published 0.1.203 passed it
/// under `--no-tsc`.
#[test]
fn a_pattern_of_another_length_is_refused() {
    let src = r#"module main

import react { useState }

pub component C() {
  let [a, b, c] = useState(0)
  return <div>{a}</div>
}
"#;
    let dir = project("length", Some("18.3.31"), src);
    let (code, diags) = check(&dir);
    assert_eq!(code, Some(1));
    assert_eq!(diags.iter().map(|d| (d.0.as_str(), d.1)).collect::<Vec<_>>(), vec![("E0230", 6)], "{diags:?}");
    assert!(diags[0].2.contains("the pattern takes 3 elements, and the array has 2"), "{}", diags[0].2);
}

/// A hook pair used as a value is counted wherever it goes: passed through a
/// generic `id` it still destructures, and it passes where `Array<unknown>`,
/// an `extern_ts` tuple or `unknown` is declared. `tsc` accepts all of it.
/// Record 223's `asval`: the published 0.1.203 refused the destructuring with
/// a false E0230 ("this value is `?`").
#[test]
fn a_hook_pair_used_as_a_value_still_destructures() {
    let src = r#"module main

import react { useState, Dispatch, SetStateAction }

type Pair = extern_ts("[number, Dispatch<SetStateAction<number>>]")

fn id<T>(x: T) -> T {
  return x
}

fn all(xs: Array<unknown>) -> number {
  return xs.length
}

fn use_counter() -> Pair {
  return useState(0)
}

fn use_any() -> unknown {
  return useState(0)
}

pub component AsVal() {
  let p = useState(0)
  let q = id(p)
  let [a, b] = q
  b(a + 1)
  let n = all(p)
  let c = use_counter()
  let u = use_any()
  return <div>{n}{a}</div>
}
"#;
    let dir = project("asval", Some("18.3.31"), src);
    let (code, diags) = check(&dir);
    assert_eq!((code, diags.clone()), (Some(0), Vec::new()), "{diags:?}");
}

/// Hover answers the hook result's types, and says why a hook is not typed.
#[test]
fn hover_answers_the_hook_results_and_names_untyped_hooks() {
    let src = r#"module main

import react { useState, useDebugValue }

pub component C() {
  let [count, set_count] = useState(0)
  return <div>{count}</div>
}
"#;
    let hover = |dir: &Path, line: u32, ch: u32| {
        let out = glyph(
            dir,
            &["query", "hover", "--path", "src/main.glyph", "--line", &line.to_string(), "--character", &ch.to_string()],
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let dir = project("hover", Some("18.3.31"), src);
    assert_eq!(hover(&dir, 5, 8), "\"number\"");
    assert_eq!(hover(&dir, 5, 16), "\"Dispatch<SetStateAction<number>>\"");
    assert!(hover(&dir, 2, 26).contains("`useDebugValue` is typed by `tsc` only"), "{}", hover(&dir, 2, 26));
    let old = project("hover17", Some("17.0.2"), src);
    assert_eq!(
        hover(&old, 5, 28),
        "\"`useState` is typed by `tsc` only: Glyph models `@types/react` 18 and 19 and this project has 17\""
    );
    let new = project("hover19", Some("19.3.3"), src);
    assert_eq!(hover(&new, 5, 8), "\"number\"");
    assert_eq!(hover(&new, 5, 16), "\"Dispatch<SetStateAction<number>>\"");
    assert!(
        hover(&new, 2, 26).ends_with("from `@types/react` 19\""),
        "{}",
        hover(&new, 2, 26)
    );
}

/// Hover on `useRef` names the ref object of the installed major.
#[test]
fn hover_on_use_ref_names_the_majors_ref_object() {
    let src = "module main\n\nimport react { useRef }\n\npub component C() {\n  let r = useRef(0)\n  return <div>{r.current}</div>\n}\n";
    let hover = |dir: &Path, line: u32, ch: u32| {
        let out = glyph(
            dir,
            &["query", "hover", "--path", "src/main.glyph", "--line", &line.to_string(), "--character", &ch.to_string()],
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let r18 = project("hoverref18", Some("18.3.31"), src);
    assert_eq!(hover(&r18, 2, 15), "\"fn(T) -> MutableRefObject<T>\"");
    assert_eq!(hover(&r18, 5, 6), "\"MutableRefObject<number>\"");
    let r19 = project("hoverref19", Some("19.3.3"), src);
    assert_eq!(hover(&r19, 2, 15), "\"fn(T) -> RefObject<T>\"");
    assert_eq!(hover(&r19, 5, 6), "\"RefObject<number>\"");
}

/// `(code, line)` for each error `check --no-tsc` reports on `src` under
/// `version`.
fn codes(prefix: &str, version: &str, src: &str) -> Vec<(String, u64)> {
    let (_, diags) = check(&project(prefix, Some(version), src));
    diags.into_iter().map(|(c, l, _)| (c, l)).collect()
}

fn at(rows: &[(&str, u64)]) -> Vec<(String, u64)> {
    rows.iter().map(|(c, l)| (c.to_string(), *l)).collect()
}

/// G591, record 223's `miss`, `red` and `mutidxs`: a hook result read or
/// written at a literal position is that element, so each line `tsc`
/// refuses (TS2322, TS2339, TS2345) is refused at the same line, under both
/// majors.
#[test]
fn an_index_of_a_hook_result_is_its_element() {
    let miss = r#"module main

import react { useState }

fn take(s: string) -> string {
  return s
}

pub component Miss() {
  let p = useState(0)
  let a: string = p[0]
  let b = p[0].lenght
  p[1]("x")
  let c = take(p[0])
  let d: string = p["1"]
  mut p[0] = "x"
  let n: string = useState(0)[0]
  return <div>{a}{b}{c}{d}{n}</div>
}
"#;
    let red = r#"module main

import react { useReducer }

type Act = Inc | Dec

fn step(s: number, a: Act) -> number {
  return match a {
    Inc => s + 1,
    Dec => s - 1,
  }
}

pub component Red() {
  let r = useReducer(step, 0)
  let s: string = r[0]
  r[1](3)
  return <div>{s}</div>
}
"#;
    for version in ["18.3.31", "19.3.3"] {
        assert_eq!(
            codes("pairmiss", version, miss),
            at(&[("E0204", 11), ("E0210", 12), ("E0211", 13), ("E0211", 14), ("E0204", 15), ("E0204", 16), ("E0204", 17)]),
            "{version}"
        );
        assert_eq!(codes("pairred", version, red), at(&[("E0204", 16), ("E0211", 17)]), "{version}");
    }
}

/// G591, record 223's `keys`: a position past the end, a fraction or a
/// negative position is E0260 (TS2493, TS2514); a key that is not a numeric
/// name is D79's E0204 (TS7015); a key that is a `number` variable stays
/// undecided, since `tsc` types the read as a union.
#[test]
fn a_position_past_the_end_of_a_hook_result_is_refused() {
    let src = r#"module main

import react { useState }

pub component Keys(props: { i: number }) {
  let p = useState(0)
  let a = p["2"]
  let b = p["01"]
  let c = p[1.5]
  let d = p[-1]
  let e: string = p[props.i]
  let f = p[2]
  mut p[2] = 1
  return <div>{a}{b}{c}{d}{e}{f}</div>
}
"#;
    for version in ["18.3.31", "19.3.3"] {
        let (_, diags) = check(&project("pairkeys", Some(version), src));
        assert_eq!(
            diags.iter().map(|(c, l, _)| (c.clone(), *l)).collect::<Vec<_>>(),
            at(&[("E0260", 7), ("E0204", 8), ("E0260", 9), ("E0260", 10), ("E0260", 12), ("E0260", 13)]),
            "{version}: {diags:?}"
        );
        assert_eq!(diags[3].2, "index `-1` is past the end of a hook result, which has 2 elements");
    }
}

/// G591: the reads `tsc` accepts pass, and a read at a literal position is
/// typed (`let k: number = p[0]`).
#[test]
fn the_reads_tsc_accepts_of_a_hook_result_pass() {
    let src = r#"module main

import react { useState }

pub component POk(props: { i: number }) {
  let p = useState(0)
  let a = p["0"]
  let n: number = p["length"]
  let m: number = p.length
  let x = p[props.i]
  let k: number = p[0]
  let s = p[1]
  s(3)
  p[1](4)
  mut p[0] = 5
  let z: number = useState(0)[0]
  return <div>{a}{n}{m}{k}{z}</div>
}
"#;
    for version in ["18.3.31", "19.3.3"] {
        assert_eq!(codes("pairok", version, src), Vec::new(), "{version}");
    }
}

/// G592, record 223's `mutpush` and `idxpush`: a hook result is an array
/// receiver to E0240, E0234 and E0242, as an `Array<T>` is. These are
/// Glyph's own rules (D5, D56); `tsc` accepts each call.
#[test]
fn a_hook_result_is_a_receiver_of_the_array_rules() {
    let src = r#"module main

import react { useState }

pub component Recv() {
  let p = useState(0)
  p.push(1)
  p["push"](1)
  p.sort()
  let a = p.at(0)
  let f = p.find(fn(x) { true })
  mut p.push(2)
  return <div>{p[0]}</div>
}
"#;
    for version in ["18.3.31", "19.3.3"] {
        let mut found = codes("pairrecv", version, src);
        found.sort_by_key(|(_, l)| *l);
        assert_eq!(
            found,
            at(&[("E0240", 7), ("E0234", 8), ("E0240", 9), ("E0242", 10), ("E0242", 11)]),
            "{version}"
        );
    }
}

const ROWS_MISS: &str = r#"module main

import react { useState, useRef, useTransition, useDeferredValue, useSyncExternalStore, useImperativeHandle, useId }

fn subscribe(on_change: fn() -> void) -> fn() -> void {
  return on_change
}

fn snapshot() -> number {
  return 5
}

pub component Rows() {
  let [count, set_count] = useState(0)
  let [pending, start] = useTransition()
  let a: string = pending
  let d: string = useDeferredValue(count)
  let s: string = useSyncExternalStore(subscribe, snapshot)
  let r = useRef(0)
  let v: number = useImperativeHandle(r, fn() -> number { return 1 }, [])
  let t: number = start(fn() { set_count(1) })
  let u = useSyncExternalStore(subscribe)
  let n: number = useId()
  return <div>{a}{d}{s}{v}{t}{u}{n}</div>
}
"#;

/// G636, record 216: the six hooks outside G257's table are rows of it under
/// both majors, so each line `tsc` refuses (TS2322 five times, TS2554, and
/// record 216's `let n: number = useId()`) is refused at that line.
#[test]
fn the_hooks_outside_the_first_table_are_typed_under_both_majors() {
    for version in ["18.3.31", "19.3.3"] {
        assert_eq!(
            codes("rowsmiss", version, ROWS_MISS),
            at(&[("E0204", 16), ("E0204", 17), ("E0204", 18), ("E0204", 20), ("E0204", 21), ("E0213", 22), ("E0204", 23)]),
            "{version}"
        );
    }
}

/// G636: the calls `tsc` accepts pass, written type arguments included.
#[test]
fn the_calls_tsc_accepts_of_the_new_rows_pass() {
    let src = r#"module main

import react { useState, useRef, useTransition, useDeferredValue, useSyncExternalStore, useImperativeHandle, useContext, createContext, Context, TransitionStartFunction }

const Theme = createContext("light")

fn subscribe(on_change: fn() -> void) -> fn() -> void {
  return on_change
}

fn snapshot() -> number {
  return 5
}

fn read_theme(c: Context<string>) -> string {
  return useContext(c)
}

fn run(start: TransitionStartFunction) -> void {
  start(fn() { })
}

fn take_start(f: fn(fn() -> void) -> void) -> void {
  f(fn() { })
}

pub component RowsOk() {
  let [count, set_count] = useState(0)
  let [pending, start] = useTransition()
  let b: bool = pending
  start(fn() { set_count(1) })
  run(start)
  take_start(start)
  let d: number = useDeferredValue(count)
  let e = useDeferredValue<string>("a")
  let snap: number = useSyncExternalStore(subscribe, snapshot)
  let snap2: number = useSyncExternalStore(subscribe, snapshot, snapshot)
  let snap3 = useSyncExternalStore(fn(cb: fn() -> void) -> fn() -> void { return cb }, fn() -> string { return "x" })
  let r = useRef(0)
  useImperativeHandle(r, fn() -> number { return 1 }, [count])
  useImperativeHandle<number, number>(r, fn() -> number { return 2 })
  let theme = useContext(Theme)
  let s: string = useContext(Theme)
  return <div>{b}{d}{e}{snap}{snap2}{snap3}{theme}{s}</div>
}
"#;
    for version in ["18.3.31", "19.3.3"] {
        assert_eq!(codes("rowsok", version, src), Vec::new(), "{version}");
    }
    let typed = "module main\n\nimport react { useContext, Context }\n\nfn read(c: Context<string>) -> number {\n  return useContext(c)\n}\n";
    for version in ["18.3.31", "19.3.3"] {
        assert_eq!(codes("ctx", version, typed), at(&[("E0204", 6)]), "{version}");
    }
}

/// G636: 19's `useDeferredValue` takes the value rendered first; 18's does
/// not (TS2554). Under 19 a transition may be `async`, and the start
/// function's argument is left to `tsc` under both majors.
#[test]
fn use_deferred_value_follows_the_major() {
    let src = r#"module main

import react { useState, useTransition, useDeferredValue }

pub component Rows19() {
  let [count, set_count] = useState(0)
  let [pending, start] = useTransition()
  start(async fn() { set_count(1) })
  let d: number = useDeferredValue(count, 0)
  return <div>{pending}{d}</div>
}
"#;
    assert_eq!(codes("defer18", "18.3.31", src), at(&[("E0213", 9)]));
    assert_eq!(codes("defer19", "19.3.3", src), Vec::new());
}

/// G591 on `useTransition`'s pair: each element is typed, a position past
/// the end is E0260, and the pair is an array receiver (G592).
#[test]
fn a_transition_pair_is_read_by_index_as_a_state_pair_is() {
    let src = r#"module main

import react { useTransition }

pub component TPair(props: { i: number }) {
  let t = useTransition()
  let a: string = t[0]
  let b = t[2]
  let c = t["01"]
  let ok: bool = t[0]
  let x = t[props.i]
  t[1](fn() { })
  t.push(1)
  t["push"](1)
  return <div>{a}{b}{c}{ok}</div>
}
"#;
    for version in ["18.3.31", "19.3.3"] {
        let mut found = codes("tpair", version, src);
        found.sort_by_key(|(_, l)| *l);
        assert_eq!(
            found,
            at(&[("E0204", 7), ("E0260", 8), ("E0204", 9), ("E0240", 13), ("E0234", 14)]),
            "{version}"
        );
    }
}

/// Hover answers each new hook's result, and each element of a pair read by
/// index (G636, G591).
#[test]
fn hover_answers_the_new_hooks_and_a_pairs_elements() {
    let src = r#"module main

import react { useState, useId, useTransition, useDeferredValue, useOptimistic }

pub component C() {
  let id = useId()
  let [pending, start] = useTransition()
  let d = useDeferredValue(3)
  let p = useState(0)
  let h = p[0]
  let t = useTransition()
  let k = t[1]
  return <div>{id}{pending}{d}{h}</div>
}
"#;
    let hover = |dir: &Path, line: u32, ch: u32| {
        let out = glyph(
            dir,
            &["query", "hover", "--path", "src/main.glyph", "--line", &line.to_string(), "--character", &ch.to_string()],
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    for version in ["18.3.31", "19.3.3"] {
        let dir = project("hovernew", Some(version), src);
        assert_eq!(hover(&dir, 5, 6), "\"string\"", "{version}");
        assert_eq!(hover(&dir, 6, 7), "\"bool\"", "{version}");
        assert_eq!(hover(&dir, 6, 18), "\"TransitionStartFunction\"", "{version}");
        assert_eq!(hover(&dir, 7, 6), "\"number\"", "{version}");
        assert_eq!(hover(&dir, 9, 6), "\"number\"", "{version}");
        assert_eq!(hover(&dir, 11, 13), "\"TransitionStartFunction\"", "{version}");
    }
    let dir = project("hoveropt", Some("19.3.3"), src);
    assert!(hover(&dir, 2, 70).contains("`useOptimistic` is typed by `tsc` only"), "{}", hover(&dir, 2, 70));
}

/// G741, record 243: under 18, `useRef<T>(initialValue: T | null)` returns
/// `RefObject<T>`, whose `current` is a `readonly T | null`. A write to it
/// is E0212, as `tsc` refuses it (TS2540); a read is a `Nullable<T>`. The
/// call itself is not refused (G687). Under 19 the overload returns a
/// mutable `RefObject<T | null>`, modeled as `RefObject<Nullable<T>>`
/// (G742): the write passes and the read is refused as under 18 (TS2322).
#[test]
fn a_write_to_18s_readonly_ref_object_is_refused() {
    let src = r#"module main

import react { useRef }
import std/nullable

pub component C() {
  let r = useRef<number>(nullable.none())
  mut r.current = nullable.of(5)
  let t: Nullable<number> = r.current
  let u: number = r.current
  return <div>{t}{u}</div>
}
"#;
    let (_, diags) = check(&project("ref18w", Some("18.3.31"), src));
    assert_eq!(
        diags.iter().map(|(c, l, _)| (c.as_str(), *l)).collect::<Vec<_>>(),
        vec![("E0212", 8), ("E0204", 10)],
        "{diags:?}"
    );
    assert_eq!(
        diags[0].2,
        "`r.current` cannot be written: `r` is a `RefObject<number>`, which `@types/react` 18 declares with a `readonly current`"
    );
    assert_eq!(codes("ref19w", "19.3.3", src), at(&[("E0204", 10)]));
}

/// G741 with D85: 18's `RefObject` of an element is a ref of that element,
/// so `<input ref={r}>` passes and the element rule judges the rest as it
/// judges a `MutableRefObject` (`<section>` writes an `HTMLElement`). Under
/// 19 the same call returns `RefObject<Nullable<T>>` (G742, record 244), and
/// D85 reaches it the same way; `tsc` accepts the `<section>` under both
/// majors, so that refusal is Glyph's own.
#[test]
fn an_element_ref_from_18s_null_overload_is_an_element_ref() {
    let src = r#"module main

import react { useRef }
import std/dom
import std/nullable

pub component Field() {
  let input = useRef<dom.HtmlElement<"input">>(nullable.none())
  return <div><input ref={input} /><section ref={input} /></div>
}
"#;
    assert_eq!(codes("ref18el", "18.3.31", src), at(&[("E0211", 9)]));
    assert_eq!(codes("ref19el", "19.3.3", src), at(&[("E0211", 9)]));
    let (_, diags) = check(&project("ref19elm", Some("19.3.3"), src));
    assert!(
        diags[0].2.contains("expected `RefObject<Nullable<dom.HtmlElement<\"section\">>>`, found `RefObject<Nullable<dom.HtmlElement<\"input\">>>`"),
        "{}",
        diags[0].2
    );
}

/// Write a second module beside `src/main.glyph`.
fn sibling(dir: &Path, name: &str, src: &str) {
    std::fs::write(dir.join(format!("src/{name}.glyph")), src).expect("write sibling");
}

fn hover_at(dir: &Path, path: &str, line: u32, ch: u32) -> String {
    let out = glyph(
        dir,
        &["query", "hover", "--path", path, "--line", &line.to_string(), "--character", &ch.to_string()],
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// G635, record 245's probes 1, 2, 4, 5 and 6: a context made by
/// `createContext` is a `Context<T>`, so each line `tsc` refuses is refused
/// at that line under both majors. An unannotated literal default binds its
/// widened type, as `tsc` infers it (`let m: "light" = useContext(Theme)` is
/// TS2322); a written type argument decides `T` (TS2345 at `"c"`); the
/// default is required (TS2554); and a provider's `value` is judged against
/// `T` as an attribute (TS2769).
#[test]
fn a_context_is_typed_from_create_context_under_both_majors() {
    let src = r#"module main

import react { createContext, useContext }

type Mode = "a" | "b"

const Theme = createContext("light")
const Picked = createContext<Mode>("c")
const Empty = createContext<string>()

pub component C() {
  let n: number = useContext(Theme)
  let m: "light" = useContext(Theme)
  let p: Mode = useContext(Picked)
  return <Theme.Provider value={5}><div>{n}{m}{p}</div></Theme.Provider>
}
"#;
    for version in ["18.3.31", "19.3.3"] {
        let (code, diags) = check(&project("ctxrefuse", Some(version), src));
        assert_eq!(code, Some(1), "{version}");
        assert_eq!(
            diags.iter().map(|(c, l, _)| (c.as_str(), *l)).collect::<Vec<_>>(),
            vec![("E0211", 8), ("E0213", 9), ("E0204", 12), ("E0204", 13), ("E0211", 15)],
            "{version}: {diags:?}"
        );
        assert!(diags[0].2.contains("expected `Mode`, found `\"c\"`"), "{}", diags[0].2);
        assert!(diags[2].2.contains("expected `number`, found `string`"), "{}", diags[2].2);
        assert!(diags[3].2.contains("expected `\"light\"`, found `string`"), "{}", diags[3].2);
        assert!(diags[4].2.contains("expected `string`, found `number`"), "{}", diags[4].2);
    }
}

/// G635: what `tsc` accepts passes, under both majors. A default that is not
/// a fresh literal keeps its type; a `Nullable` context takes
/// `nullable.none()` as its default and as a provider's value; a provider's
/// children are not judged; and `Consumer`, which is not modeled, is left
/// to `tsc` (record 245's probes 3, 7 and 9).
#[test]
fn the_context_forms_tsc_accepts_pass() {
    let src = r#"module main

import react { createContext, useContext, Context }
import std/nullable

type Mode = "a" | "b"
type User = { name: string, }

const Theme = createContext("light")
const Who = createContext<Nullable<User>>(nullable.none())
const Picked = createContext<Mode>("a")

fn make(m: Mode) -> Context<Mode> {
  return createContext(m)
}

pub component Inner() {
  let s: string = useContext(Theme)
  let u: Nullable<User> = useContext(Who)
  let p: Mode = useContext(Picked)
  return <div>{s}{p}</div>
}

pub component C() {
  return <Theme.Provider value="dark"><Who.Provider value={nullable.none()}><Picked.Provider value="b"><Inner /><Inner /></Picked.Provider></Who.Provider></Theme.Provider>
}

pub component Reads() {
  return <Theme.Consumer>{fn(v) { <span>{v}</span> }}</Theme.Consumer>
}
"#;
    for version in ["18.3.31", "19.3.3"] {
        assert_eq!(codes("ctxok", version, src), Vec::new(), "{version}");
    }
}

/// G635, D100: a provider element is judged as a component element whose
/// props are `ProviderProps<T>`, so a missing `value` is E0211 naming it,
/// and an attribute it does not declare is E0210. `tsc` refuses both
/// (TS2769).
#[test]
fn a_provider_element_is_judged_against_provider_props() {
    let src = r#"module main

import react { createContext }

const Theme = createContext("light")

pub component A() {
  return <Theme.Provider><div>x</div></Theme.Provider>
}

pub component B() {
  return <Theme.Provider value="x" extra="y"><div>x</div></Theme.Provider>
}
"#;
    for version in ["18.3.31", "19.3.3"] {
        let (_, diags) = check(&project("ctxprops", Some(version), src));
        assert_eq!(
            diags.iter().map(|(c, l, _)| (c.as_str(), *l)).collect::<Vec<_>>(),
            vec![("E0211", 8), ("E0210", 12)],
            "{version}: {diags:?}"
        );
        assert!(diags[0].2.contains("expected `ProviderProps<string>`"), "{}", diags[0].2);
        assert!(diags[0].2.contains("missing field `value`"), "{}", diags[0].2);
        assert!(diags[1].2.contains("type `ProviderProps<string>` has no field `extra`"), "{}", diags[1].2);
    }
}

/// G635, record 245's probe 8: under 19, whose `Context<T>` extends
/// `Provider<T>`, `<Theme value={..}>` is judged as `<Theme.Provider>` is.
/// Under 18 a context is not a component, and `tsc` refuses the element
/// (TS2769); Glyph has no code for an element that is not a component, so
/// it is left to `tsc` (G695).
#[test]
fn a_context_rendered_as_itself_follows_the_major() {
    let src = r#"module main

import react { createContext }

const Theme = createContext("light")

pub component C() {
  return <Theme value={5}><div>x</div></Theme>
}
"#;
    assert_eq!(codes("ctxself19", "19.3.3", src), at(&[("E0211", 8)]));
    assert_eq!(codes("ctxself18", "18.3.31", src), Vec::new());
}

/// G635, record 245's probes 10 and 11: hover answers `Context<string>` on
/// the declaration and on each use, and `string` on what `useContext`
/// reads, and a sibling's `pub const` context has the same type and is
/// judged the same under both import spellings, as `<theme.Theme.Provider>`
/// is.
#[test]
fn a_context_hovers_and_crosses_modules_under_both_spellings() {
    let theme = "module theme\n\nimport react { createContext }\n\npub const Theme = createContext(\"light\")\n";
    let named = r#"module main

import react { useContext }
import theme { Theme }

pub component C() {
  let n: number = useContext(Theme)
  let s = useContext(Theme)
  return <Theme.Provider value={5}><div>{n}{s}</div></Theme.Provider>
}
"#;
    let spaced = r#"module main

import react { useContext }
import theme

pub component C() {
  let n: number = useContext(theme.Theme)
  let s = useContext(theme.Theme)
  return <theme.Theme.Provider value={5}><div>{n}{s}</div></theme.Theme.Provider>
}
"#;
    for version in ["18.3.31", "19.3.3"] {
        for (name, src, at_theme) in [("ctxnamed", named, 21), ("ctxspaced", spaced, 27)] {
            let dir = project(name, Some(version), src);
            sibling(&dir, "theme", theme);
            assert_eq!(codes_in(&dir), at(&[("E0204", 7), ("E0211", 9)]), "{version} {name}");
            assert_eq!(hover_at(&dir, "src/theme.glyph", 4, 11), "\"Context<string>\"", "{version} {name}");
            assert_eq!(hover_at(&dir, "src/main.glyph", 7, at_theme + 1), "\"Context<string>\"", "{version} {name}");
            assert_eq!(hover_at(&dir, "src/main.glyph", 7, 6), "\"string\"", "{version} {name}");
        }
    }
}

fn codes_in(dir: &Path) -> Vec<(String, u64)> {
    let (_, diags) = check(dir);
    diags.into_iter().map(|(c, l, _)| (c, l)).collect()
}

/// D100: `createContext` is typed, and it is not a hook. A context is made
/// once, at module level, so calling `createContext` (or a function that
/// does) inside a `match` arm is not D84's E0262, while a custom hook, an
/// ordinary `fn` that calls one, still is (record 245's probes 13 and 14).
#[test]
fn create_context_is_not_a_hook_and_a_custom_hook_still_is() {
    let src = r#"module main

import react { createContext, useContext, useState, Context }

const Theme = createContext("light")

fn make() -> Context<string> {
  return createContext("x")
}

fn counter() -> number {
  let [c, set_c] = useState(0)
  return c
}

pub component C(props: { on: bool }) {
  let a = match props.on {
    true => make(),
    false => createContext("y"),
  }
  let b = match props.on {
    true => counter(),
    false => 0,
  }
  let v = match props.on {
    true => useContext(Theme),
    false => "dark",
  }
  return <div>{b}{v}</div>
}
"#;
    for version in ["18.3.31", "19.3.3"] {
        let (_, diags) = check(&project("ctxhook", Some(version), src));
        assert_eq!(
            diags.iter().map(|(c, l, _)| (c.as_str(), *l)).collect::<Vec<_>>(),
            vec![("E0262", 22), ("E0262", 26)],
            "{version}: {diags:?}"
        );
        assert!(diags[0].2.starts_with("`counter` calls the hook `useState`"), "{}", diags[0].2);
    }
}

/// D100, record 245's probe 12: a hook pair cannot be written as a return
/// type yet (G694), so a custom hook that hands back state and its setter
/// returns a record. Its setter is still the modeled `Dispatch`, and a
/// wrong value is refused where it is passed (TS2345).
#[test]
fn a_custom_hook_returns_its_pair_in_a_record() {
    let src = r#"module main

import react { useState, Dispatch, SetStateAction }

type Counter = { count: number, set_count: Dispatch<SetStateAction<number>>, }

fn counter() -> Counter {
  let [c, set_c] = useState(0)
  return { count: c, set_count: set_c, }
}

pub component C() {
  let r = counter()
  r.set_count("x")
  let n: number = r.count
  return <div>{n}</div>
}
"#;
    for version in ["18.3.31", "19.3.3"] {
        let (_, diags) = check(&project("ctxpair", Some(version), src));
        assert_eq!(
            diags.iter().map(|(c, l, _)| (c.as_str(), *l)).collect::<Vec<_>>(),
            vec![("E0211", 14)],
            "{version}: {diags:?}"
        );
        assert!(diags[0].2.contains("expected `SetStateAction<number>`, found `string`"), "{}", diags[0].2);
    }
}
