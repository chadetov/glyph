//! A test annotation inside a `///` comment is a warning, E0405 (G885).
//!
//! `///` is reserved for doc comments (D14) and reads as a line comment, so
//! `/// @example one() == 2` above a function returning 1 ran nothing and
//! the build stayed green. The warning names the line; `glyph fix` drops the
//! `///`, after which the example runs and fails as the author expected.
//!
//! Rows: `/// @example` (warned, repaired), `/// @doc` with a `glyph @run`
//! block (warned, declined), and three that are not warned: a `////`
//! comment, a `/// @doc` with no `@run`, and `/// @example` text inside a
//! `@doc` string.

mod support;

use std::path::Path;
use std::process::{Command, Output};

use glyph_cli::test_support::js_toolchain_available;

fn project(prefix: &str, source: &str) -> support::Scratch {
    let dir = support::Scratch::new(&format!("glyph_commented_tests_{prefix}"));
    std::fs::create_dir_all(dir.join("src")).expect("create temp project");
    std::fs::write(dir.join("src/main.glyph"), source).expect("write fixture");
    dir
}

fn glyph(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run glyph")
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

const SLASHED: &str = "module main\n\n/// @example one() == 2\npub fn one() -> number {\n  return 1\n}\n";

const DOC_RUN: &str = "module main\n\n/// @doc Returns one.\n/// ```glyph @run\n/// assert(one() == 2)\n/// ```\npub fn one() -> number {\n  return 1\n}\n";

#[test]
fn an_example_in_a_triple_slash_comment_is_a_warning() {
    let dir = project("example", SLASHED);
    let out = glyph(&dir, &["check", "--no-tsc", "--no-test", "src"]);
    let all = text(&out);
    assert_eq!(out.status.code(), Some(0), "a warning does not fail the check:\n{all}");
    assert!(
        all.contains("[E0405] Warning: lint: `@example` inside a `///` comment is not run; write it as an `@example` line above the declaration"),
        "{all}"
    );
    assert!(all.contains("drop the `///`, so the line reads `@example one() == 2`"), "{all}");

    let json = glyph(&dir, &["check", "--no-tsc", "--no-test", "--json", "src"]);
    let json = String::from_utf8_lossy(&json.stdout);
    assert!(
        json.contains("\"code\":\"E0405\"") || json.contains("\"code\": \"E0405\""),
        "the structured form carries the code: {json}"
    );
}

#[test]
fn glyph_fix_drops_the_slashes_and_the_example_then_runs() {
    let dir = project("fix", SLASHED);
    let out = glyph(&dir, &["fix", "src"]);
    let all = text(&out);
    let fixed = std::fs::read_to_string(dir.join("src/main.glyph")).unwrap();
    assert_eq!(
        fixed,
        "module main\n\n@example one() == 2\npub fn one() -> number {\n  return 1\n}\n",
        "{all}"
    );
    assert!(all.contains("E0405"), "the fix names the code: {all}");
    let after = text(&glyph(&dir, &["check", "--no-tsc", "--no-test", "src"]));
    assert!(!after.contains("E0405"), "the warning is gone after the fix:\n{after}");
    if js_toolchain_available() {
        let out = glyph(&dir, &["check", "--no-tsc", "src"]);
        let all = text(&out);
        assert!(
            out.status.code() == Some(1) && all.contains("example failed: main::one example #1"),
            "the example now runs, and fails as written:\n{all}"
        );
    }
}

#[test]
fn a_doc_run_block_in_triple_slash_comments_is_warned_and_not_rewritten() {
    let dir = project("docrun", DOC_RUN);
    let out = glyph(&dir, &["check", "--no-tsc", "--no-test", "src"]);
    let all = text(&out);
    assert_eq!(out.status.code(), Some(0), "{all}");
    assert!(
        all.contains("[E0405] Warning: lint: `@doc` inside a `///` comment is not run; write it as a `@doc` line above the declaration"),
        "{all}"
    );
    let fixed = text(&glyph(&dir, &["fix", "src"]));
    assert_eq!(std::fs::read_to_string(dir.join("src/main.glyph")).unwrap(), DOC_RUN, "{fixed}");
    assert!(fixed.contains("E0405"), "the decline names the code: {fixed}");
}

#[test]
fn comments_that_hold_no_test_are_not_warned() {
    let cases = [
        ("quad", "module main\n\n//// @example one() == 2\npub fn one() -> number {\n  return 1\n}\n"),
        ("docnorun", "module main\n\n/// @doc Returns one.\n/// It never fails.\npub fn one() -> number {\n  return 1\n}\n"),
        ("prose", "module main\n\n/// Returns one; see @example below.\n@example one() == 1\npub fn one() -> number {\n  return 1\n}\n"),
        (
            "instring",
            "module main\n\n@doc \"\"\"\nNot a comment:\n/// @example one() == 2\n\"\"\"\npub fn one() -> number {\n  return 1\n}\n",
        ),
    ];
    for (name, source) in cases {
        let dir = project(name, source);
        let all = text(&glyph(&dir, &["check", "--no-tsc", "--no-test", "src"]));
        assert!(!all.contains("E0405"), "{name} drew E0405:\n{all}");
    }
}
