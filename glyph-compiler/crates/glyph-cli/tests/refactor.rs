//! `glyph refactor` applies the patch `glyph_refactor` computes, to every
//! file or to none, on a copy of a fixture under `tests/exact-or-absent`:
//! `refactor-sites`, `implementation-sites` for `add_member` and
//! `signature-sites` for `change_signature`.
//!
//! After a rename the tree checks as it did before and the emitted code
//! differs only in the renamed identifier. After a new variant, a required
//! member or an added parameter the tree reports one E0273 per written
//! `todo`, and filling them leaves it clean. After a removed parameter it
//! checks as before.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

fn fixture() -> PathBuf {
    fixture_of("refactor-sites")
}

fn fixture_of(name: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("glyph_refactor_cli_{}_{}", std::process::id(), n));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/exact-or-absent").join(name);
    std::fs::copy(from.join("package.json"), dir.join("package.json")).unwrap();
    for f in std::fs::read_dir(from.join("src")).unwrap() {
        let f = f.unwrap().path();
        std::fs::copy(&f, dir.join("src").join(f.file_name().unwrap())).unwrap();
    }
    dir
}

fn glyph(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_glyph")).current_dir(dir).args(args).output().expect("run glyph")
}

fn json(out: &std::process::Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("not JSON ({e}): {}", String::from_utf8_lossy(&out.stdout)))
}

fn sources(dir: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for f in std::fs::read_dir(dir.join("src")).unwrap() {
        let f = f.unwrap().path();
        out.insert(f.file_name().unwrap().to_string_lossy().to_string(), std::fs::read_to_string(&f).unwrap());
    }
    out
}

/// Every emitted file under `out`, by path.
fn emitted(dir: &Path, out: &str) -> BTreeMap<String, String> {
    let built = glyph(dir, &["build", "--no-tsc", "--no-test", "--out", out, "."]);
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let mut files = BTreeMap::new();
    let mut stack = vec![dir.join(out)];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let rel = p.strip_prefix(dir.join(out)).unwrap().to_string_lossy().to_string();
                files.insert(rel, std::fs::read_to_string(&p).unwrap_or_default());
            }
        }
    }
    files
}

fn diagnostics(dir: &Path) -> Vec<(String, String)> {
    let v = json(&glyph(dir, &["check", "--no-tsc", "--no-test", "--json", "."]));
    v["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["code"].as_str().unwrap().to_string(), d["message"].as_str().unwrap().to_string()))
        .collect()
}

#[test]
fn a_rename_checks_as_before_and_emits_only_the_new_identifier() {
    for (entity, old, new) in [("pay::LIMIT", "LIMIT", "CAP"), ("pay::Payment", "Payment", "Charge")] {
        let dir = fixture();
        let before = emitted(&dir, "out-before");
        let checked = diagnostics(&dir);
        let out = glyph(&dir, &["refactor", "rename", "--entity", entity, "--new-name", new]);
        assert!(out.status.success(), "{entity}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(String::from_utf8_lossy(&out.stdout).contains("verify: 0 errors"), "{}", String::from_utf8_lossy(&out.stdout));
        assert_eq!(diagnostics(&dir), checked, "{entity}");
        let after = emitted(&dir, "out-after");
        assert_eq!(before.keys().collect::<Vec<_>>(), after.keys().collect::<Vec<_>>(), "{entity}");
        for (path, text) in &before {
            // A source map records columns, which move by the length the
            // name changed by; it is the one file that differs beyond it.
            if path.ends_with(".map") {
                continue;
            }
            // The runtime the build copies in is the same bytes either way.
            let want = match path.starts_with(".glyph-runtime") {
                true => text.clone(),
                false => text.replace(old, new),
            };
            assert_eq!(&want, &after[path], "{entity}: {path} differs beyond the identifier");
        }
    }
}

#[test]
fn add_variant_leaves_one_todo_per_arm_and_filling_them_is_clean() {
    let dir = fixture();
    let out = glyph(&dir, &["refactor", "add_variant", "--entity", "pay::Payment", "--variant", "Refunded"]);
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    assert!(stdout.contains("5 `todo` arms to fill"), "{stdout}");
    assert_eq!(stdout.matches("[E0273]").count(), 5, "{stdout}");
    let codes: Vec<String> = diagnostics(&dir).into_iter().map(|(c, _)| c).collect();
    assert_eq!(codes, vec!["E0273"; 5], "{codes:?}");
    // A program holding a `todo` does not build.
    let built = glyph(&dir, &["build", "--no-tsc", "--no-test", "--out", "out", "."]);
    assert!(!built.status.success());
    let values = [("pay.glyph", vec!["\"refunded\"", "true", "0"]), ("report.glyph", vec!["4"]), ("view.glyph", vec!["\"<\""])];
    for (file, vs) in values {
        let p = dir.join("src").join(file);
        let mut text = std::fs::read_to_string(&p).unwrap();
        for v in vs {
            text = text.replacen("todo(\"write the Refunded arm\")", v, 1);
        }
        std::fs::write(&p, text).unwrap();
    }
    assert_eq!(diagnostics(&dir), vec![]);
    assert!(glyph(&dir, &["check", "--no-tsc", "."]).status.success());
}

#[test]
fn dry_run_and_a_refusal_write_nothing() {
    let dir = fixture();
    let before = sources(&dir);
    let out = glyph(&dir, &["refactor", "rename", "--entity", "pay::total_due", "--new-name", "amount_owed", "--dry-run"]);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(stdout.contains("--- a/src/view.glyph") && stdout.contains("--dry-run: nothing was written"), "{stdout}");
    assert_eq!(sources(&dir), before);
    let out = glyph(&dir, &["refactor", "rename", "--entity", "wire::Open", "--new-name", "Opened"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("refused: wire change"), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(sources(&dir), before);
}

/// The verify `glyph query refactor` reports in memory is the verify a real
/// write followed by `glyph query verify` reports.
#[test]
fn the_verify_in_memory_is_the_verify_after_writing() {
    for (name, args) in [
        ("refactor-sites", vec!["--kind", "rename", "--entity", "pay::Pending", "--new-name", "Waiting"]),
        ("refactor-sites", vec!["--kind", "add_variant", "--entity", "pay::Payment", "--variant", "Refunded", "--payload", "Receipt"]),
        ("implementation-sites", vec!["--kind", "add_member", "--entity", "pay::PaymentProcessor", "--field", "refund", "--type", "fn(string) -> bool"]),
        ("implementation-sites", vec!["--kind", "add_member", "--entity", "pay::PaymentProcessor", "--field", "refund", "--type", "bool", "--optional"]),
        ("signature-sites", vec!["--kind", "change_signature", "--entity", "calc::total", "--add-param", "factor:int", "--at", "2"]),
        ("signature-sites", vec!["--kind", "change_signature", "--entity", "calc::scale", "--remove-param", "2"]),
    ] {
        let dir = fixture_of(name);
        let mut q = vec!["query", "refactor"];
        q.extend(args.iter().copied());
        let answer = json(&glyph(&dir, &q));
        let mut apply = vec!["refactor", args[1]];
        apply.extend(args[2..].iter().copied());
        assert!(glyph(&dir, &apply).status.success());
        let paths: Vec<String> = answer["files"].as_array().unwrap().iter().map(|f| f["path"].as_str().unwrap().to_string()).collect();
        let mut v = vec!["query", "verify"];
        for p in &paths {
            v.push("--path");
            v.push(p);
        }
        let after = json(&glyph(&dir, &v));
        assert_eq!(answer["verify"], after, "{args:?}");
    }
}

/// Replace each `call` in `file`, in order, with the values given.
fn fill(dir: &Path, file: &str, call: &str, values: &[&str]) {
    let p = dir.join("src").join(file);
    let mut text = std::fs::read_to_string(&p).unwrap();
    for v in values {
        text = text.replacen(call, v, 1);
    }
    assert!(!text.contains(call), "{file} still holds {call}");
    std::fs::write(&p, text).unwrap();
}

#[test]
fn a_required_member_leaves_one_todo_per_literal_and_filling_them_is_clean() {
    let dir = fixture_of("implementation-sites");
    let out = glyph(&dir, &["refactor", "add_member", "--entity", "pay::PaymentProcessor", "--field", "refund", "--type", "fn(string) -> bool"]);
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    assert!(stdout.contains("5 `todo` fields to fill"), "{stdout}");
    let codes: Vec<String> = diagnostics(&dir).into_iter().map(|(c, _)| c).collect();
    assert_eq!(codes, vec!["E0273"; 5], "{codes:?}");
    let lambda = "fn(id: string) -> bool { true }";
    fill(&dir, "pay.glyph", "todo(\"supply refund\")", &[lambda; 4]);
    fill(&dir, "shop.glyph", "todo(\"supply refund\")", &[lambda]);
    assert_eq!(diagnostics(&dir), vec![]);
    assert!(glyph(&dir, &["check", "--no-tsc", "."]).status.success());
}

/// The `@example` call's `todo` is reported by the example gate once the
/// module's own errors are fixed, and the tree is clean once it is filled.
#[test]
fn an_added_parameter_leaves_one_todo_per_call_and_filling_them_is_clean() {
    let dir = fixture_of("signature-sites");
    let out = glyph(&dir, &["refactor", "change_signature", "--entity", "calc::total", "--add-param", "factor:int", "--at", "3"]);
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    assert!(stdout.contains("8 `todo` arguments to fill\n1 `todo` in `@example` code, reported by `glyph check` and not by `verify`"), "{stdout}");
    let codes: Vec<String> = diagnostics(&dir).into_iter().map(|(c, _)| c).collect();
    assert_eq!(codes, vec!["E0273"; 7], "{codes:?}");
    let call = "todo(\"pass factor\")";
    let calc = std::fs::read_to_string(dir.join("src/calc.glyph")).unwrap();
    let body = calc.replacen("@example total(2, 3, todo(\"pass factor\"))", "@example total(2, 3, EXAMPLE)", 1);
    std::fs::write(dir.join("src/calc.glyph"), body.replace(call, "0")).unwrap();
    fill(&dir, "app.glyph", call, &["0", "0"]);
    assert_eq!(diagnostics(&dir), vec![]);
    let calc = std::fs::read_to_string(dir.join("src/calc.glyph")).unwrap();
    std::fs::write(dir.join("src/calc.glyph"), calc.replace("EXAMPLE", call)).unwrap();
    let checked = glyph(&dir, &["check", "--no-tsc", "."]);
    let stderr = String::from_utf8_lossy(&checked.stderr).to_string() + &String::from_utf8_lossy(&checked.stdout);
    assert!(!checked.status.success());
    assert_eq!(stderr.matches("[E0273]").count(), 1, "{stderr}");
    fill(&dir, "calc.glyph", call, &["0"]);
    let checked = glyph(&dir, &["check", "--no-tsc", "."]);
    assert!(checked.status.success(), "{}", String::from_utf8_lossy(&checked.stderr));
}

#[test]
fn a_removed_parameter_checks_as_before() {
    let dir = fixture_of("signature-sites");
    let checked = diagnostics(&dir);
    let out = glyph(&dir, &["refactor", "change_signature", "--entity", "calc::scale", "--remove-param", "2"]);
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert_eq!(diagnostics(&dir), checked);
    assert!(glyph(&dir, &["check", "--no-tsc", "."]).status.success());
    let out = glyph(&dir, &["refactor", "change_signature", "--entity", "calc::total", "--return-type", "string"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("refused: not a mechanical edit"), "{}", String::from_utf8_lossy(&out.stderr));
}
