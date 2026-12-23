//! An `@example` or a `@doc` `@run` block may `await` (G803, D23, D51).
//!
//! The wrapper the gate generates for a test was always a sync `fn`, so
//! `@example (await twice(2)) == 4` was E0222. A test that awaits now gets an
//! `async` wrapper and the harness awaits every wrapper in order. A test with
//! no `await` keeps its sync wrapper, and an `await` inside a lambda belongs
//! to the lambda.
//!
//! Rows: {await and pass, await and fail, await and throw, no await (E0238)}
//! x {`@example`, `@doc @run`}, plus mixed async and sync examples on one
//! function and the lambda case.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use glyph_cli::test_support::{js_toolchain_available, tool_missing};

fn project(prefix: &str, src: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("glyph_async_ex_{prefix}_{}_{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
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
    let _ = std::fs::remove_dir_all(dir);
    (out.status.code(), text)
}

const TWICE: &str = "pub async fn twice(n: int) -> int {\n  return n * 2\n}\n";
const BOOM: &str =
    "pub async fn twice(n: int) -> int {\n  return extern_ts(\"(() => { throw new Error('kaboom') })()\")\n}\n";

fn with_example(example: &str, body: &str) -> String {
    format!("module main\n\n@example {example}\n{body}")
}

fn with_run(code: &str, body: &str) -> String {
    format!("module main\n\n@doc \"\"\"\n```glyph @run\n{code}\n```\n\"\"\"\n{body}")
}

#[test]
fn an_example_that_awaits_passes_fails_and_throws_as_a_sync_one_does() {
    if !js_toolchain_available() {
        tool_missing("tsx");
        return;
    }
    let (code, out) = check(&project("pass", &with_example("(await twice(2)) == 4", TWICE)));
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("1 example(s) passed"), "{out}");

    let (code, out) = check(&project("fail", &with_example("(await twice(2)) == 5", TWICE)));
    assert_eq!(code, Some(1), "{out}");
    assert!(
        out.contains("main::twice example #1: (await twice(2)) != (5)"),
        "{out}"
    );

    let (code, out) = check(&project("throw", &with_example("(await twice(2)) == 4", BOOM)));
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("main::twice example #1: threw Error: kaboom"), "{out}");
}

#[test]
fn a_doc_run_block_that_awaits_passes_fails_and_throws() {
    if !js_toolchain_available() {
        tool_missing("tsx");
        return;
    }
    let (code, out) = check(&project("run_pass", &with_run("let v = await twice(2)\nassert(v == 4)", TWICE)));
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("1 example(s) passed"), "{out}");

    let (code, out) = check(&project("run_fail", &with_run("let v = await twice(2)\nassert(v == 5)", TWICE)));
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("main::twice doc-run #1: Error: assertion failed"), "{out}");

    let (code, out) = check(&project("run_throw", &with_run("let v = await twice(2)\nassert(v == 4)", BOOM)));
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("main::twice doc-run #1: Error: kaboom"), "{out}");
}

/// Without the `await` the value is pending, which is E0238, in both kinds.
#[test]
fn a_test_that_does_not_await_an_async_call_is_e0238() {
    let (code, out) = check(&project("no_await", &with_example("twice(2) == 4", TWICE)));
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("[E0238]"), "{out}");

    let (code, out) = check(&project("run_no_await", &with_run("assert(twice(2) == 4)", TWICE)));
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("[E0238]"), "{out}");
}

/// Two async examples and one sync one on the same declarations: each is
/// reported by its own position, and the counts are exact.
#[test]
fn async_and_sync_examples_keep_their_order_and_counts() {
    if !js_toolchain_available() {
        tool_missing("tsx");
        return;
    }
    let src = "module main\n\n\
               @example (await twice(2)) == 4\n\
               @example twice_sync(3) == 6\n\
               @example (await twice(5)) == 11\n\
               pub async fn twice(n: int) -> int {\n  return n * 2\n}\n\n\
               pub fn twice_sync(n: int) -> int {\n  return n * 2\n}\n";
    let (code, out) = check(&project("mixed", src));
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("main::twice example #3: (await twice(5)) != (11)"), "{out}");
    assert!(out.contains("1 of 3 example(s) failed"), "{out}");
    assert!(!out.contains("example #1:") && !out.contains("example #2:"), "{out}");
}

/// An `await` inside a lambda makes the lambda async, not the example: the
/// lambda is a sync `fn`, so E0222 there is correct and stays.
#[test]
fn an_await_inside_a_lambda_does_not_make_the_example_async() {
    let src = "module main\n\n\
               @example apply(fn(n: int) -> int { return await twice(n) }) == 4\n\
               pub fn apply(f: fn(int) -> int) -> int {\n  return f(2)\n}\n\n\
               pub async fn twice(n: int) -> int {\n  return n * 2\n}\n";
    let (code, out) = check(&project("lambda", src));
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("[E0222]"), "{out}");
}
