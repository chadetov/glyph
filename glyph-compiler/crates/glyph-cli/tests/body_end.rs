//! A body that can end without the value its callable declares (G424, D4).
//!
//! A `fn` or lambda written with a return type other than `void`, and every
//! `component`, owes a value on every path through its body. One whose body
//! can run off its end is E0266, which `tsc` refuses as TS2355 (no `return`
//! at all), TS2366 (a `return` on some path) or TS2534 (`-> never`). Each
//! accepted shape below is run through the full check too, so a refusal
//! `tsc` does not make fails here rather than in someone's build.

mod support;

use serde_json::Value;
use std::process::Command;

fn unique_tmp(prefix: &str) -> support::Scratch {
    let dir = support::Scratch::new(&format!("glyph_body_end_{prefix}"));
    std::fs::create_dir_all(dir.join("src")).expect("create temp dir");
    dir
}

/// `check --json` on a project holding `files`, `tsc` included unless
/// `no_tsc`.
fn check(files: &[(&str, &str)], no_tsc: bool) -> Value {
    let dir = unique_tmp("c");
    for (name, src) in files {
        std::fs::write(dir.join("src").join(name), src).expect("write module");
    }
    let mut args = vec!["check", "--no-test", "--json"];
    if no_tsc {
        args.push("--no-tsc");
    }
    args.push("src");
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(&dir)
        .args(&args)
        .output()
        .expect("run glyph check");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let _ = std::fs::remove_dir_all(&dir);
    serde_json::from_str(&text).unwrap_or_else(|e| {
        panic!("check did not print JSON ({e}):\n{text}\n{}", String::from_utf8_lossy(&out.stderr))
    })
}

/// Every error, as `(code, message)`.
fn errors(files: &[(&str, &str)], no_tsc: bool) -> Vec<(String, String)> {
    check(files, no_tsc)["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d["severity"] == "error")
        .map(|d| {
            (
                d["code"].as_str().unwrap_or("").to_string(),
                d["message"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

fn main_only(src: &str) -> Vec<(&'static str, String)> {
    vec![("main.glyph", format!("module main\n\nimport std/process\n\n{src}"))]
}

fn refused(src: &str) -> Vec<String> {
    let files = main_only(src);
    let files: Vec<(&str, &str)> = files.iter().map(|(n, s)| (*n, s.as_str())).collect();
    errors(&files, true)
        .into_iter()
        .filter(|(c, _)| c == "E0266")
        .map(|(_, m)| m)
        .collect()
}

/// Accepted by Glyph's checker and by `tsc`.
fn assert_accepted(src: &str) {
    let files = main_only(src);
    let files: Vec<(&str, &str)> = files.iter().map(|(n, s)| (*n, s.as_str())).collect();
    for no_tsc in [true, false] {
        let found = errors(&files, no_tsc);
        assert!(found.is_empty(), "no_tsc={no_tsc}\n{src}\n{found:?}");
    }
}

/// Record 216's premise: both bodies passed `--no-tsc`, and `tsc` refused
/// both as TS2355.
#[test]
fn a_body_ending_in_mut_or_let_is_refused() {
    let found = refused("pub fn f(ys: Array<number>) -> number {\n  mut ys.push(4)\n}\n");
    assert_eq!(found, ["`f` is declared to return `number`, but its body can end without a value"]);
    let found = refused("pub fn f() -> number {\n  let _a = 1\n}\n");
    assert_eq!(found.len(), 1, "{found:?}");
}

/// Each shape that runs off the end, as `tsc` reads the code it lowers to.
#[test]
fn every_shape_that_runs_off_the_end_is_refused() {
    let cases = [
        // An empty body.
        "pub fn f() -> number {\n}\n",
        // A `for` may run no times (TS2366).
        "pub fn f(xs: Array<number>) -> number {\n  for x in xs {\n    return x\n  }\n}\n",
        // A `loop` a `break` leaves, through a `match` arm.
        "pub fn f() -> number {\n  loop {\n    match 1 > 0 {\n      true => {\n        break\n      },\n      false => {},\n    }\n  }\n}\n",
        // A `defer` hands back nothing.
        "pub fn f() -> number {\n  defer g()\n}\n\nfn g() {}\n",
        // A statement `match` one of whose arms falls through.
        "pub fn f(n: number) -> number {\n  match n > 0 {\n    true => {\n      return 1\n    },\n    false => {},\n  }\n  let _a = 1\n}\n",
        // A type parameter owes a value, as under `tsc`.
        "pub fn f<T>(x: T) -> T {\n  let _a = 1\n}\n",
        "pub fn f() -> unknown {\n  let _a = 1\n}\n",
        // Async: the declared `T` is owed.
        "pub async fn f() -> number {\n  let _a = 1\n}\n",
    ];
    for src in cases {
        assert_eq!(refused(src).len(), 1, "{src}");
    }
}

/// A lambda with a written return type is held to it (TS2355 on the
/// arrow), and a component to the element it returns (D19).
#[test]
fn a_lambda_and_a_component_are_held_to_their_return() {
    let found = refused(
        "pub fn f(xs: Array<number>) -> number {\n  let g = fn(x: number) -> number {\n    mut xs.push(x)\n  }\n  return g(1)\n}\n",
    );
    assert_eq!(found, ["this lambda is declared to return `number`, but its body can end without a value"]);
    let found = refused("pub component Card() {\n  let _a = 1\n}\n");
    assert_eq!(found, ["component `Card` returns its element, but its body can end without one"]);
}

/// `-> never` owes no value but must not reach its end (TS2534).
#[test]
fn a_never_body_that_reaches_its_end_is_refused() {
    let found = refused("pub fn f() -> never {\n  let _a = 1\n}\n");
    assert_eq!(found, ["`f` is declared `-> never`, but its body can reach its end"]);
    assert_accepted("pub fn f() -> never {\n  loop {\n    let _a = 1\n  }\n}\n");
    assert_accepted("pub fn f() -> never {\n  process.exit(1)\n}\n");
}

/// The shapes that end every path, each accepted by both checkers.
#[test]
fn a_body_that_ends_every_path_is_accepted() {
    let cases = [
        // An exhaustive `match` tail whose arms all return.
        "type Shape =\n  | Circle(number)\n  | Square(number)\n\npub fn area(s: Shape) -> number {\n  match s {\n    Circle(r) => {\n      return r * r\n    },\n    Square(w) => {\n      return w * w\n    },\n  }\n}\n",
        // `process.exit` is `-> never` (D47), as the tail and as a statement.
        "pub fn f(n: number) -> number {\n  process.exit(1)\n}\n",
        "pub fn f(n: number) -> number {\n  process.exit(1)\n  let _a = 1\n}\n",
        // A statement `match` whose arms all return ends the path.
        "pub fn f(n: number) -> number {\n  match n > 0 {\n    true => {\n      return 1\n    },\n    false => {\n      return 2\n    },\n  }\n  let _a = 1\n}\n",
        // A `loop` with no `break` never ends.
        "pub fn f() -> number {\n  loop {\n    let _a = 1\n  }\n}\n",
        // A `break` of a nested `for` does not leave the outer `loop`.
        "pub fn f(xs: Array<number>) -> number {\n  loop {\n    for x in xs {\n      break\n    }\n  }\n}\n",
        // Nested `match` inside a `for`, then a trailing `return`.
        "pub fn f(xs: Array<number>) -> number {\n  for x in xs {\n    match x > 1 {\n      true => {\n        return x\n      },\n      false => {\n        return 0\n      },\n    }\n  }\n  return -1\n}\n",
        // `void`, a second name for it, and no return type owe nothing.
        "pub fn f(ys: Array<number>) -> void {\n  mut ys.push(4)\n}\n",
        "type Nothing = void\n\npub fn f(ys: Array<number>) -> Nothing {\n  mut ys.push(4)\n}\n",
        "pub fn f(ys: Array<number>) {\n  mut ys.push(4)\n}\n",
        "pub fn f(ys: Array<number>) -> number {\n  let g = fn(x: number) -> void {\n    mut ys.push(x)\n  }\n  g(1)\n  return 1\n}\n",
    ];
    for src in cases {
        assert_accepted(src);
    }
}

/// A second name for `void` declared in a sibling module owes nothing
/// either: the declared return is read with its aliases followed.
#[test]
fn an_imported_second_name_for_void_owes_nothing() {
    let files = [
        ("main.glyph", "module main\n\nimport other { Nothing }\n\npub fn f(ys: Array<number>) -> Nothing {\n  mut ys.push(4)\n}\n"),
        ("other.glyph", "module other\n\npub type Nothing = void\n"),
    ];
    for no_tsc in [true, false] {
        let found = errors(&files, no_tsc);
        assert!(found.is_empty(), "no_tsc={no_tsc}: {found:?}");
    }
}

/// G681. `tsc` ends a path at a `never` call only when the callee's name was
/// declared with a written type. A `-> never` lambda bound by an
/// unannotated `let` emits as `const die = (): never => ...`, with none, so
/// `die()` does not end the path there (TS2355) and E0266 refuses it too;
/// through 0.1.300 Glyph read the call as ending the path. An annotated
/// `let`, a parameter and a `fn` declaration each carry a written type, and
/// a call through one still ends the path under both checkers.
#[test]
fn a_never_call_through_an_unannotated_let_does_not_end_the_path() {
    let found = refused("pub fn f() -> number {\n  let die = fn() -> never { process.exit(1) }\n  die()\n  let a = 1\n}\n");
    assert_eq!(found, ["`f` is declared to return `number`, but its body can end without a value"]);
    assert_accepted("pub fn f() -> number {\n  let die: fn() -> never = fn() -> never { process.exit(1) }\n  die()\n}\n");
    assert_accepted("pub fn f(die: fn() -> never) -> number {\n  die()\n}\n");
    assert_accepted("fn stop() -> never {\n  process.exit(2)\n}\n\npub fn f() -> number {\n  stop()\n}\n");
}
