//! The members of a `random.Rng` are typed by Glyph's checker (G942, G944,
//! G966, record 436 section 2).
//!
//! Before 0.1.309 a generator was an opaque stdlib type: its members were not
//! modeled, so `rng.int(0.5, 3)`, a misspelled member and `pick`'s `Option`
//! used as a plain value all passed `glyph check --no-tsc`. Each member is now
//! a method with the runtime's signature, `int`'s bounds are `int`s, and every
//! member is `Outside` under D5: a draw changes state that no field, index or
//! copy of the program's data reaches, so `mut` is neither required nor
//! refused before one.

mod support;

use serde_json::Value;
use std::path::Path;
use std::process::Command;

fn project(src: &str) -> support::Scratch {
    let dir = support::Scratch::new("glyph_rng_members");
    std::fs::create_dir_all(dir.join("src")).expect("create temp dir");
    std::fs::write(dir.join("src").join("main.glyph"), src).expect("write module");
    dir
}

/// `check --no-tsc --json` on the project.
fn check(dir: &Path) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .args(["check", "--no-test", "--json", "--no-tsc", "src"])
        .output()
        .expect("run glyph check");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    serde_json::from_str(&text).unwrap_or_else(|e| {
        panic!("check did not print JSON ({e}):\n{text}\n{}", String::from_utf8_lossy(&out.stderr))
    })
}

/// Every diagnostic in `src` under `--no-tsc` other than an unused binding or
/// import,
/// as `(code, severity, message)`.
fn diagnostics(src: &str) -> Vec<(String, String, String)> {
    check(&project(src))["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d["code"] != "E0107" && d["code"] != "E0106")
        .map(|d| {
            (
                d["code"].as_str().unwrap_or("").to_string(),
                d["severity"].as_str().unwrap_or("").to_string(),
                d["message"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

/// A module with a generator `rng` and `lo: number`, with `body` as `f`'s.
fn program(body: &str) -> String {
    format!(
        "module main\n\
         \n\
         import std/io\n\
         import std/random\n\
         \n\
         fn f(lo: number) -> number {{\n\
         \x20 let rng = random.seeded(1)\n\
         {body}\n\
         \x20 return 0\n\
         }}\n\
         \n\
         fn main(argv: Array<string>) -> number {{\n\
         \x20 return f(0.5)\n\
         }}\n"
    )
}

#[test]
fn a_well_typed_use_of_every_member_is_accepted() {
    let body = "  let x: number = rng.next()\n\
                \x20 let n: int = rng.int(0, 10)\n\
                \x20 let m: number = rng.int(-3, 3)\n\
                \x20 let b: bool = rng.bool()\n\
                \x20 let c: bool = rng.bool(0.25)\n\
                \x20 let p = rng.pick([\"a\", \"b\"])\n\
                \x20 let s: string = match p { Some(v) => v, None => \"none\", }\n\
                \x20 io.println(\"${x} ${n} ${m} ${b} ${c} ${s}\")";
    assert_eq!(diagnostics(&program(body)), Vec::new());
}

/// G942: `int`'s bounds are `int`s, so a fractional literal is refused as
/// D31 refuses one anywhere an `int` is declared, and a `number` the checker
/// cannot show is whole is the E0279 warning.
#[test]
fn int_bounds_are_ints() {
    let found = diagnostics(&program("  io.println(\"${rng.int(0.5, 3)}\")"));
    assert_eq!(
        found,
        vec![(
            "E0211".to_string(),
            "error".to_string(),
            "argument type mismatch: expected `int`, found `number`".to_string()
        )]
    );
    let found = diagnostics(&program("  io.println(\"${rng.int(lo, 3)}\")"));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!((found[0].0.as_str(), found[0].1.as_str()), ("E0279", "warning"));
}

/// G944: `pick` answers an `Option<T>` with `T` bound at the call, so its
/// result used as a `T` is refused by Glyph's own checker, as `tsc` refuses
/// it on a full build.
#[test]
fn pick_answers_an_option_of_the_element() {
    let found = diagnostics(&program("  let x: number = rng.pick([1, 2])\n  io.println(\"${x}\")"));
    assert_eq!(
        found,
        vec![(
            "E0204".to_string(),
            "error".to_string(),
            "type mismatch: expected `number`, found `Option<number>`".to_string()
        )]
    );
}

#[test]
fn a_member_the_generator_does_not_have_is_refused() {
    let found = diagnostics(&program("  let z = rng.float()\n  io.inspect(z)"));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].0, "E0210");
    assert_eq!(found[0].2, "type `random.Rng` has no field `float`");
}

/// Record 436 section 2: every member is `Outside`. A draw with or without
/// `mut` is accepted, and its value can be read anywhere.
#[test]
fn every_member_is_judged_in_neither_direction() {
    for line in [
        "  rng.next()",
        "  mut rng.next()",
        "  mut rng.int(0, 3)",
        "  rng.bool()",
        "  mut rng.pick([1])",
        "  io.println(\"${rng.int(0, 3) + rng.int(0, 3)}\")",
    ] {
        let found = diagnostics(&program(line));
        assert!(found.is_empty(), "{line}: {found:#?}");
    }
}

/// G966: with both bounds written as integer literals an empty range is
/// E0280, where it would throw a `RangeError` at run time (G943).
#[test]
fn a_constant_empty_range_is_refused() {
    let cases = [
        (
            "rng.int(3, 3)",
            "`rng.int(3, 3)` has no whole number to draw: the range `[3, 3)` is empty",
            "`int` draws from `lo` up to but not including `hi`; write `int(3, 4)` for `3` alone",
        ),
        (
            "rng.int(5, 1)",
            "`rng.int(5, 1)` has no whole number to draw: the range `[5, 1)` is empty",
            "`int` draws from `lo` up to but not including `hi`, so `lo` comes first: write `int(1, 5)`",
        ),
        (
            "rng.int(-1, -4)",
            "`rng.int(-1, -4)` has no whole number to draw: the range `[-1, -4)` is empty",
            "`int` draws from `lo` up to but not including `hi`, so `lo` comes first: write `int(-4, -1)`",
        ),
    ];
    for (call, message, help) in cases {
        let src = program(&format!("  io.println(\"${{{call}}}\")"));
        let found = diagnostics(&src);
        assert_eq!(found.len(), 1, "{call}: {found:#?}");
        assert_eq!((found[0].0.as_str(), found[0].2.as_str()), ("E0280", message), "{call}");
        let dir = project(&src);
        let d = &check(&dir)["diagnostics"][0];
        assert_eq!(d["help"].as_str(), Some(help), "{call}");
    }
}

/// A range that holds a whole number, or one with a bound decided at run
/// time, is not E0280.
#[test]
fn a_range_that_is_not_known_empty_is_not_e0280() {
    for call in ["rng.int(3, 4)", "rng.int(-4, -1)", "rng.int(0, n)", "rng.int(n, 3)"] {
        let src = program(&format!("  let n: int = 3\n  io.println(\"${{{call}}}\")"));
        let found = diagnostics(&src);
        assert!(found.is_empty(), "{call}: {found:#?}");
    }
}
