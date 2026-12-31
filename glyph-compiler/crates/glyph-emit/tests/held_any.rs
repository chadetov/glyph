//! The emitter writes `any` in one place only. When a `?` is hoisted, an
//! operand written before it is held in a `const` so its effects keep their
//! order, and a copy stays in place in a branch that never runs, so `tsc`
//! types it from its place: `const __t0 = ...; f((0 ? ... : __t0 as never),
//! ...)`. A lambda parameter written without a type has no place in the held
//! copy, so there it is annotated `any`. The copy in place keeps its checked
//! types.
//!
//! The first test emits the conformance corpus and the shapes that need the
//! annotation (a generic call, a `match` arm, an array element, a record
//! field, nesting) and requires that every `any` sits inside a held `const`
//! whose name is read by a dead-branch twin. The second emits the same shapes
//! with each lambda used wrongly and requires `tsc --strict` to refuse every
//! one of them on the copy in place, so the annotation hides no error. A
//! third checks that a `match` with no effect is left in place, unheld.

use std::path::{Path, PathBuf};
use std::process::Command;

const PRELUDE: &str = r#"module main

import std/result { Result, Ok, Err }

type Fns = { f: fn(int) -> int, n: int }

fn same<T>(x: T) -> T {
  return x
}

fn apply(f: fn(int) -> int, n: int) -> int {
  return f(n)
}

fn run_all(fs: Array<fn(int) -> int>, n: int) -> int {
  return fs[0](n)
}

fn flag(n: int) -> bool {
  return n > 0
}

fn g() -> Result<int, string> {
  return Ok(3)
}

"#;

/// The shapes, with `BODY` standing for each lambda's body. `x` is an `int`
/// in every one of them.
const SHAPES: &[&str] = &[
    "pub fn generic_call() -> Result<int, string> {\n  return Ok(apply(same(fn(x) { BODY }), g()?))\n}\n",
    "pub fn record_field() -> Result<int, string> {\n  let r: Fns = { f: same(fn(x) { BODY }), n: g()? }\n  return Ok(r.f(r.n))\n}\n",
    "pub fn array_element() -> Result<int, string> {\n  return Ok(run_all([same(fn(x) { BODY })], g()?))\n}\n",
    "pub fn match_arm(n: int) -> Result<int, string> {\n  return Ok(apply(match flag(n) {\n    true => fn(x) { BODY },\n    false => fn(x) { x },\n  }, g()?))\n}\n",
    "pub fn nested() -> Result<int, string> {\n  return Ok(apply(same(same(fn(x) { apply(fn(y) { y + 1 }, BODY) })), g()?))\n}\n",
];

fn module(body: &str) -> String {
    let mut src = String::from(PRELUDE);
    for s in SHAPES {
        src.push_str(&s.replace("BODY", body));
        src.push('\n');
    }
    src
}

/// Emit `src`, whether or not the checker accepts it: the second test feeds
/// the emitter programs only `tsc` is meant to refuse.
fn emit(src: &str) -> String {
    let m = glyph_parser::parse(src).expect("parse");
    let syms = glyph_resolver::collect_module_symbols(&m).expect("collect symbols");
    let prelude = glyph_resolver::build_prelude();
    let (resolved, _) = glyph_resolver::resolve_module(&m, syms, &prelude);
    let (tm, _) = glyph_typechecker::assign_types(&m, &resolved, &prelude);
    glyph_emit::emit_module(&m, &resolved, &tm, &prelude, glyph_emit::EmitContext::single())
        .unwrap_or_else(|e| panic!("emit: {e:?}"))
}

fn checker_errors(src: &str) -> usize {
    let m = glyph_parser::parse(src).expect("parse");
    let syms = glyph_resolver::collect_module_symbols(&m).expect("collect symbols");
    let prelude = glyph_resolver::build_prelude();
    let (resolved, re) = glyph_resolver::resolve_module(&m, syms, &prelude);
    let (_, te) = glyph_typechecker::assign_types(&m, &resolved, &prelude);
    re.len()
        + te.iter()
            .filter(|e| e.severity() == glyph_typechecker::Severity::Error)
            .count()
}

/// The line ranges (0-based, inclusive) of each held `const __tN = ...;` in
/// `ts`, with its name. A held copy starts at `const __tN = ` and ends on the
/// first later line at the same indentation that ends the statement; lines
/// between are a lambda body, indented further.
fn held_consts(ts: &str) -> Vec<(String, usize, usize)> {
    let lines: Vec<&str> = ts.lines().collect();
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim_start();
        let Some(rest) = t.strip_prefix("const __t") else {
            continue;
        };
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() || !rest[digits.len()..].starts_with(" = ") {
            continue;
        }
        let indent = l.len() - t.len();
        let mut end = i;
        if !l.trim_end().ends_with(';') {
            end = (i + 1..lines.len())
                .find(|&j| {
                    let lj = lines[j];
                    let tj = lj.trim_start();
                    lj.len() - tj.len() == indent && lj.trim_end().ends_with(';')
                })
                .expect("a held const ends");
        }
        out.push((format!("__t{digits}"), i, end));
    }
    out
}

/// `line` with the contents of its string literals blanked, so a string
/// `"any"` is not read as the type.
fn without_strings(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for c in line.chars() {
        match quote {
            Some(q) => {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == q {
                    quote = None;
                    out.push(c);
                }
            }
            None => {
                if matches!(c, '"' | '\'' | '`') {
                    quote = Some(c);
                }
                out.push(c);
            }
        }
    }
    out
}

/// The lines of `ts` with an `any` outside a held copy that has a dead-branch
/// twin.
fn stray_any(ts: &str) -> Vec<String> {
    let held = held_consts(ts);
    let mut stray = Vec::new();
    for (i, line) in ts.lines().enumerate() {
        let l = &without_strings(line);
        let has_any = l
            .match_indices("any")
            .any(|(at, _)| {
                let before = l[..at].chars().next_back();
                let after = l[at + 3..].chars().next();
                !before.is_some_and(|c| c.is_alphanumeric() || c == '_')
                    && !after.is_some_and(|c| c.is_alphanumeric() || c == '_')
            });
        if !has_any || l.trim_start().starts_with("//") {
            continue;
        }
        let ok = held.iter().any(|(name, start, end)| {
            (*start..=*end).contains(&i) && ts.contains(&format!(": {name} as never"))
        });
        if !ok {
            stray.push(format!("{}: {line}", i + 1));
        }
    }
    stray
}

#[test]
fn any_appears_only_in_a_held_copy_with_a_dead_branch_twin() {
    let src = module("x + 1");
    assert_eq!(checker_errors(&src), 0, "the shapes must be accepted");
    let ts = emit(&src);
    let held_any = held_consts(&ts)
        .iter()
        .filter(|(_, s, e)| ts.lines().skip(*s).take(e - s + 1).any(|l| l.contains(": any")))
        .count();
    assert!(held_any >= SHAPES.len(), "only {held_any} held copies annotate a lambda in:\n{ts}");
    let stray = stray_any(&ts);
    assert!(stray.is_empty(), "`any` outside a held copy:\n{}\n\n{ts}", stray.join("\n"));

    let dir: PathBuf = [env!("CARGO_MANIFEST_DIR"), "tests", "conformance"].iter().collect();
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("glyph"))
        .collect();
    files.sort();
    for f in &files {
        let ts = emit(&std::fs::read_to_string(f).unwrap());
        let stray = stray_any(&ts);
        assert!(stray.is_empty(), "{}: `any` outside a held copy:\n{}", f.display(), stray.join("\n"));
    }
}

fn in_ci() -> bool {
    match std::env::var("CI") {
        Ok(v) => {
            let v = v.trim();
            !(v.is_empty() || v == "0" || v.eq_ignore_ascii_case("false"))
        }
        Err(_) => false,
    }
}

fn tool_available(tool: &str) -> bool {
    let ok = Command::new(tool)
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !ok {
        assert!(
            !in_ci(),
            "`{tool}` is not available and CI is set: this test would have skipped and been reported as passed"
        );
        eprintln!("skipping: `{tool}` is not available (this is a failure when CI is set)");
    }
    ok
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let p = e.path();
        let dest = to.join(e.file_name());
        if p.is_dir() {
            copy_dir(&p, &dest);
        } else {
            std::fs::copy(&p, &dest).unwrap();
        }
    }
}

const TSCONFIG: &str = r#"{
  "compilerOptions": {
    "strict": true,
    "noEmit": true,
    "target": "es2022",
    "lib": ["es2022", "dom"],
    "module": "esnext",
    "moduleResolution": "bundler",
    "skipLibCheck": true,
    "types": [],
    "paths": { "std/*": ["./.glyph-runtime/std/*"] }
  },
  "include": ["main.ts", ".glyph-runtime/**/*.d.ts"]
}
"#;

/// `tsc --strict` over `ts`: whether it passed, and its output.
fn tsc(ts: &str, tag: &str) -> (bool, String) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("glyph-held-any-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let runtime: PathBuf = [env!("CARGO_MANIFEST_DIR"), "..", "..", "runtime"].iter().collect();
    copy_dir(&runtime, &dir.join(".glyph-runtime"));
    std::fs::write(dir.join("main.ts"), ts).unwrap();
    std::fs::write(dir.join("tsconfig.json"), TSCONFIG).unwrap();
    let out = Command::new("tsc")
        .arg("-p")
        .arg(dir.join("tsconfig.json"))
        .output()
        .expect("run tsc");
    let _ = std::fs::remove_dir_all(&dir);
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned())
}

#[test]
fn a_lambda_used_wrongly_in_a_held_operand_is_still_refused() {
    if !tool_available("tsc") {
        return;
    }
    let (ok, out) = tsc(&emit(&module("x + 1")), "right");
    assert!(ok, "the shapes used rightly fail tsc --strict:\n{out}");

    // `x` is an `int`, which has no `length`. The held copy types `x` as
    // `any` and lets it through; the copy in place must not.
    let ts = emit(&module("x.length"));
    let (ok, out) = tsc(&ts, "wrong");
    assert!(!ok, "tsc accepted a lambda that reads `length` on an int:\n{ts}");
    let held = held_consts(&ts);
    let mut refused_lines = Vec::new();
    for l in out.lines().filter(|l| l.contains("error TS2339")) {
        // `main.ts(LINE,COL): error TS2339: ...`
        let line: usize = l
            .split_once('(')
            .and_then(|(_, r)| r.split_once(','))
            .and_then(|(n, _)| n.parse().ok())
            .unwrap_or_else(|| panic!("a tsc position in {l}"));
        assert!(
            !held.iter().any(|(_, s, e)| (*s..=*e).contains(&(line - 1))),
            "tsc refused the held copy, which types `x` as `any`: {l}"
        );
        refused_lines.push(line);
    }
    // One refusal per shape, each on the copy in place.
    assert_eq!(
        refused_lines.len(),
        SHAPES.len(),
        "expected one TS2339 per shape, got:\n{out}\n{ts}"
    );
}

/// A `match` whose scrutinee and arms have no effect is not held: it stays in
/// place and keeps its types, with no copy and no `any`.
#[test]
fn a_match_with_no_effect_is_not_held() {
    let src = format!(
        "{PRELUDE}pub fn pick(b: bool) -> Result<int, string> {{\n  return Ok(apply(match b {{\n    true => fn(x) {{ x + 1 }},\n    false => fn(x) {{ x }},\n  }}, g()?))\n}}\n"
    );
    assert_eq!(checker_errors(&src), 0);
    let ts = emit(&src);
    let body = &ts[ts.find("function pick").expect("pick is emitted")..];
    assert!(!body.contains("const __t"), "the match is held:\n{body}");
    assert!(!body.contains("any"), "`any` in:\n{body}");
}
