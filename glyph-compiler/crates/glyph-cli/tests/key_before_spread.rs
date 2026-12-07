//! G645 (D94 as amended): a key written before a spread that always sets it
//! is E0263, read through the spread's type wherever that type is declared.
//!
//! Through 0.1.217, `{ a: 5, ...base }` with `base` a record carrying a
//! required `a` passed `check --no-tsc`, and only `tsc` refused the emitted
//! object (TS2783). The spread's type is read on the declaring side, so a
//! record from a sibling module gives one verdict under a named import and
//! under a namespace import.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn project(prefix: &str, modules: &[(&str, &str)]) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "glyph_key_before_spread_{prefix}_{}_{n}",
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

const LIB: &str = "module lib\n\npub type B = { a: number, b?: number, }\n";

fn main_with(import: &str, ty: &str, body: &str) -> String {
    format!(
        "module main\n\n{import}\n\n\
         pub fn f(base: {ty}) -> number {{\n{body}  return 1\n}}\n"
    )
}

/// The required field is refused before the spread under both import
/// spellings, with the same message naming `B`; the optional one and a key
/// after the spread pass under both.
#[test]
fn an_imported_record_is_read_under_both_import_spellings() {
    for (import, ty) in [("import lib { B }", "B"), ("import lib", "lib.B")] {
        let bad = project(
            "bad",
            &[
                ("lib.glyph", LIB),
                ("main.glyph", &main_with(import, ty, "  let o = { a: 5, ...base, }\n  let p = o\n")),
            ],
        );
        let (code, out) = check(&bad);
        assert_eq!(code, 1, "{import}: {out}");
        assert!(out.contains("[E0263]"), "{import}: {out}");
        assert!(
            out.contains("`a` is written before a spread that always sets it, so this key is overwritten"),
            "{import}: {out}"
        );
        assert_eq!(out.matches("[E0263]").count(), 1, "{import}: {out}");

        let ok = project(
            "ok",
            &[
                ("lib.glyph", LIB),
                (
                    "main.glyph",
                    &main_with(
                        import,
                        ty,
                        "  let o = { b: 5, ...base, }\n  let q = { ...base, a: 5, }\n  let p = [o, q]\n",
                    ),
                ),
            ],
        );
        let (code, out) = check(&ok);
        assert_eq!(code, 0, "{import}: {out}");
        assert!(!out.contains("E0263"), "{import}: {out}");
    }
}
