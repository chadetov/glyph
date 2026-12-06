//! G648 (D92): a named string-literal union and a literal bound to one type
//! parameter join as `tsc` joins them, with the union kept by name.
//!
//! Through 0.1.200, `pair(m, "c")` with `m: Mode` bound `T` to `Mode` and
//! then refused `"c"` against it (E0211), where `tsc` infers `Mode | "c"` and
//! accepts the call. The join is read through the declaration, so a `Mode`
//! declared in a sibling joins the same way under a named import and under a
//! namespace import, and a diagnostic that later compares the joined binding
//! names `Mode` under both spellings.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn project(prefix: &str, modules: &[(&str, &str)]) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "glyph_literal_join_{prefix}_{}_{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("create temp project");
    for (name, source) in modules {
        std::fs::write(dir.join("src").join(name), source).expect("write module");
    }
    dir
}

fn check(dir: &Path) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .args(["check", "--no-tsc", "--no-test", "src"])
        .output()
        .expect("run glyph");
    (
        out.status.code().unwrap_or(-1),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

const MODES: &str = "module modes\n\npub type Mode = \"a\" | \"b\"\n";

fn main_with(import: &str, ty: &str, body: &str) -> String {
    format!(
        "module main\n\n{import}\n\nfn pair<T>(a: T, b: T) -> T {{\n  return a\n}}\n\n\
         fn f(m: {ty}) -> string {{\n{body}}}\n\n\
         fn main(argv: Array<string>) -> number {{\n  return 0\n}}\n"
    )
}

/// Both import spellings accept the join and refuse it against `Mode`, with
/// the same message naming `Mode`.
#[test]
fn an_imported_named_union_joins_under_both_import_spellings() {
    for (import, ty) in [("import modes { Mode }", "Mode"), ("import modes", "modes.Mode")] {
        let ok = project(
            "ok",
            &[
                ("modes.glyph", MODES),
                ("main.glyph", &main_with(import, ty, "  return pair(m, \"c\")\n")),
            ],
        );
        let (code, out) = check(&ok);
        assert_eq!(code, 0, "{import}: {out}");

        let bad = project(
            "bad",
            &[
                ("modes.glyph", MODES),
                (
                    "main.glyph",
                    &main_with(import, ty, &format!("  let x: {ty} = pair(m, \"c\")\n  return x\n")),
                ),
            ],
        );
        let (code, out) = check(&bad);
        assert_eq!(code, 1, "{import}: {out}");
        assert!(
            out.contains("[E0204]") && out.contains("expected `Mode`, found `Mode | \"c\"`"),
            "{import}: {out}"
        );
        assert!(!out.contains("[E0211]"), "{import}: {out}");
    }
}
