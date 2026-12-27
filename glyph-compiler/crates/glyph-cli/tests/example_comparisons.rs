//! An `@example` equality is checked as the comparison it is (G886, D23,
//! D102).
//!
//! The gate used to compile `@example L == R` as `return { lhs: (L), rhs: (R)
//! }`, so each side stood in a field of an object literal, a position that
//! needs a value. A read that may be absent (a field declared `f?:`) stands as
//! an operand of `==`, and the same comparison in a function body was
//! accepted, while the example was E0235. The gate now compiles `(L) == (R)`
//! and asserts it is `true`: the program, the parenthesised form and the body
//! form agree, a real E0235 inside a side still fires, and two sides that
//! cannot hold the same value are E0270, as in a body.

mod support;

use std::path::Path;
use std::process::Command;

use glyph_cli::test_support::{js_toolchain_available, tool_missing};

fn project(prefix: &str, src: &str) -> support::Scratch {
    let dir = support::Scratch::new(&format!("glyph_example_cmp_{prefix}"));
    std::fs::create_dir_all(dir.join("src")).expect("create project");
    std::fs::write(
        dir.join("package.json"),
        "{\"name\":\"p\",\"private\":true,\"glyph\":{}}\n",
    )
    .expect("write package.json");
    std::fs::write(dir.join("src/main.glyph"), src).expect("write main.glyph");
    dir
}

/// `glyph check --no-tsc .`: exit code and combined output.
fn check(dir: &Path) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .args(["check", "--no-tsc", "."])
        .output()
        .expect("run glyph");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code(), text)
}

fn program(example: &str) -> String {
    format!(
        "module main\n\ntype B = {{ status?: string }}\n\n@example {example}\npub fn view(a: string) -> B {{\n  return {{ status: a }}\n}}\n\npub fn main() -> bool {{\n  let items = view(\"a\")\n  return items.status == \"a\"\n}}\n"
    )
}

#[test]
fn an_optional_read_compared_in_an_example_is_read_as_in_a_body() {
    if !js_toolchain_available() {
        tool_missing("tsx");
        return;
    }
    for example in [
        "view(\"a\").status == \"a\"",
        "(view(\"a\").status == \"a\") == true",
        "\"a\" == view(\"a\").status",
        "view(\"a\").status != \"b\"",
    ] {
        let (code, out) = check(&project("pass", &program(example)));
        assert_eq!(code, Some(0), "`@example {example}`:\n{out}");
        assert!(out.contains("1 example(s) passed"), "`@example {example}`:\n{out}");
        assert!(!out.contains("E0235"), "`@example {example}`:\n{out}");
    }
}

#[test]
fn a_false_comparison_of_an_optional_read_fails_the_example() {
    if !js_toolchain_available() {
        tool_missing("tsx");
        return;
    }
    let (code, out) = check(&project("fail", &program("view(\"a\").status == \"b\"")));
    assert_eq!(code, Some(1), "{out}");
    assert!(
        out.contains("example failed: main::view example #1: (view(\"a\").status) != (\"b\")"),
        "{out}"
    );
}

#[test]
fn an_optional_read_used_as_a_value_inside_an_example_is_still_e0235() {
    if !js_toolchain_available() {
        tool_missing("tsx");
        return;
    }
    let (code, out) = check(&project("value", &program("view(\"a\").status + \"x\" == \"ax\"")));
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("[E0235]"), "{out}");
    assert!(out.contains("it is an operand of an operator"), "{out}");
    assert!(out.contains("examples did not compile"), "{out}");
}

#[test]
fn an_example_whose_sides_cannot_be_equal_is_e0270_as_in_a_body() {
    if !js_toolchain_available() {
        tool_missing("tsx");
        return;
    }
    let (code, out) = check(&project("e0270", &program("view(\"a\").status == 1")));
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("[E0270]"), "{out}");
    assert!(out.contains("@example view(\"a\").status == 1"), "the diagnostic sits at the annotation:\n{out}");
}

#[test]
fn records_and_unions_in_an_example_still_compare_by_value() {
    if !js_toolchain_available() {
        tool_missing("tsx");
        return;
    }
    let src = "module main\n\ntype P = { x: number }\n\n@example pt(1) == { x: 1 }\n@example wrap(2) == Some(2)\n@example [pt(3)] == [{ x: 3 }]\npub fn pt(n: number) -> P {\n  return { x: n }\n}\n\npub fn wrap(n: number) -> Option<number> {\n  return Some(n)\n}\n";
    let (code, out) = check(&project("value_eq", src));
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("3 example(s) passed"), "{out}");
}
