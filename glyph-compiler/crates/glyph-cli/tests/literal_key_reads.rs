//! A read of a `Record<K, V>` map whose key is a literal set (G372, D77).
//!
//! E0224 refuses a map read whose key may be absent. A literal key is the
//! exception: the validator requires every member, keys are invariant (G373)
//! and a written value lacking a member is refused (G775), so a read whose
//! key is a member of `K` is typed `V`. A `string`, wider, numeric, refined
//! or parameter key stays E0224, and so does any key outside `K`.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn unique_tmp(prefix: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = format!("glyph_literal_key_reads_{prefix}_{}_{}", std::process::id(), n);
    let dir = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("create temp dir");
    std::fs::write(dir.join("package.json"), r#"{ "name": "p", "private": true, "type": "module", "glyph": {} }"#)
        .expect("write manifest");
    std::fs::write(dir.join("src").join("cur.glyph"), "module cur\n\npub type Currency = \"EUR\" | \"USD\"\n")
        .expect("write sibling");
    dir
}

/// The error codes of `check` on `src`, sorted, `tsc` included unless
/// `no_tsc`.
fn codes(dir: &Path, no_tsc: bool) -> Vec<String> {
    let mut args = vec!["check", "--no-test", "--json"];
    if no_tsc {
        args.push("--no-tsc");
    }
    args.push("src");
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .args(&args)
        .output()
        .expect("run glyph check");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let v: Value = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("no JSON ({e}):\n{text}\n{}", String::from_utf8_lossy(&out.stderr)));
    let mut c: Vec<String> = v["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d["severity"] == "error")
        .map(|d| d["code"].as_str().unwrap_or("").to_string())
        .collect();
    c.sort();
    c
}

/// G372's table: three key kinds against five read spellings. Each row is
/// `(label, declarations, read, codes under --no-tsc, codes under full
/// check)`. A full code starting `TS` is `tsc`'s; everything Glyph refuses
/// stops before `tsc`, so its full column repeats the first.
/// One row of the table: label, declarations, read, codes under --no-tsc,
/// codes under full check.
type KeyRow = (&'static str, &'static str, &'static str, &'static [&'static str], &'static [&'static str]);

#[test]
fn a_literal_key_read_is_typed_and_every_other_key_stays_refused() {
    let rows: &[KeyRow] = &[
        // A string-literal union key.
        ("union-literal-index", "type K = \"a\" | \"b\"\n", "fn f(m: Record<K, int>) -> int {\n  return m[\"a\"] + 1\n}\n", &[], &[]),
        ("union-typed-index", "type K = \"a\" | \"b\"\n", "fn f(m: Record<K, int>, k: K) -> int {\n  return m[k] + 1\n}\n", &[], &[]),
        ("union-narrower-index", "type K = \"a\" | \"b\" | \"c\"\ntype Ab = \"a\" | \"b\"\n", "fn f(m: Record<K, int>, k: Ab) -> int {\n  return m[k] + 1\n}\n", &[], &[]),
        ("union-wider-index", "type K = \"a\" | \"b\"\ntype W = \"a\" | \"b\" | \"x\"\n", "fn f(m: Record<K, int>, w: W) -> int {\n  return m[w]\n}\n", &["E0204", "E0224"], &["E0204", "E0224"]),
        ("union-dot", "type K = \"a\" | \"b\"\n", "fn f(m: Record<K, int>) -> int {\n  return m.b + 1\n}\n", &[], &[]),
        ("union-dot-outside", "type K = \"a\" | \"b\"\n", "fn f(m: Record<K, int>) -> int {\n  return m.z\n}\n", &["E0224"], &["E0224"]),
        ("union-imported", "import cur { Currency }\n", "fn f(m: Record<Currency, int>, c: Currency) -> int {\n  return m[c] + m.EUR\n}\n", &[], &[]),
        ("union-namespaced", "import cur\n", "fn f(m: Record<cur.Currency, int>, c: cur.Currency) -> int {\n  return m[c] + m[\"USD\"]\n}\n", &[], &[]),
        ("union-alias-chain", "import cur { Currency }\ntype C2 = Currency\ntype C3 = C2\n", "fn f(m: Record<C3, int>, c: C2) -> int {\n  return m[c]\n}\n", &[], &[]),
        ("single-literal", "", "fn f(m: Record<\"a\", int>) -> int {\n  return m[\"a\"] + m.a\n}\n", &[], &[]),
        // A `string` key.
        ("string-literal-index", "", "fn f(m: Record<string, int>) -> int {\n  return m[\"a\"]\n}\n", &["E0224"], &["E0224"]),
        ("string-typed-index", "", "fn f(m: Record<string, int>, k: string) -> int {\n  return m[k]\n}\n", &["E0224"], &["E0224"]),
        ("string-dot", "", "fn f(m: Record<string, int>) -> int {\n  return m.a\n}\n", &["E0224"], &["E0224"]),
        // Numeric, refined and parameter keys.
        ("int-index", "", "fn f(m: Record<int, string>) -> string {\n  return m[1]\n}\n", &["E0224"], &["E0224"]),
        ("refined-index", "type Slug = string where value.length > 0\n", "fn f(m: Record<Slug, int>, k: Slug) -> int {\n  return m[k]\n}\n", &["E0224"], &["E0224"]),
        ("param-index", "", "fn f<K: string>(m: Record<K, int>, k: K) -> int {\n  return m[k]\n}\n", &["E0224"], &["E0224"]),
    ];
    for (label, decls, read, no_tsc, full) in rows {
        let dir = unique_tmp(label);
        let src = format!("module main\n\n{decls}\npub {read}");
        std::fs::write(dir.join("src").join("main.glyph"), &src).expect("write module");
        let want = |c: &[&str]| c.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(codes(&dir, true), want(no_tsc), "{label} under --no-tsc:\n{src}");
        assert_eq!(codes(&dir, false), want(full), "{label} under full check:\n{src}");
    }
}

/// G372: the read is typed `V`, so it is held to the next use like any
/// other value. A `match` on an `Option` value read by a member key must
/// cover `None` (E0200), and a `FeeEngine` read where a `string` is declared
/// is E0204. A write through a literal key is unchanged.
#[test]
fn a_literal_key_read_is_held_to_its_value_type() {
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "option-value",
            "type C = \"EUR\" | \"USD\"\npub fn f(r: Record<C, Option<int>>) -> int {\n  return match r[\"EUR\"] {\n    Some(n) => n,\n  }\n}\n",
            &["E0200"],
        ),
        (
            "record-value",
            "type E = \"s\" | \"l\"\ntype Fee = { name: E, }\npub fn f(m: Record<E, Fee>, e: E) -> string {\n  let n: string = m[e]\n  return n\n}\n",
            &["E0204"],
        ),
        (
            "write",
            "type C = \"EUR\" | \"USD\"\npub fn f(r: Record<C, int>, e: C, v: int) -> void {\n  mut r[e] = v\n}\n",
            &[],
        ),
    ];
    for (label, body, want) in cases {
        let dir = unique_tmp(label);
        let src = format!("module main\n\n{body}");
        std::fs::write(dir.join("src").join("main.glyph"), &src).expect("write module");
        let want: Vec<String> = want.iter().map(|s| s.to_string()).collect();
        assert_eq!(codes(&dir, true), want, "{label}:\n{src}");
    }
}
