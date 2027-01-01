//! `glyph refactor <kind> ...`: apply the patch `glyph_refactor` computes.
//!
//! The patch comes from the same `call_tool` an MCP client reaches, so the
//! command writes exactly what the tool showed. It writes every file or none:
//! a refusal, or a file whose content hash changed since the patch was
//! computed, writes nothing. After writing it runs `glyph_verify` on the
//! written files and prints what the tree reports. `--dry-run` prints the
//! patch and writes nothing.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::query::{refactor_arguments, RefactorArgs};

/// The request was read and not answered, as for `glyph query`.
const REFUSED: i32 = 2;
/// The patch was refused, or a file changed since it was computed.
const NOT_WRITTEN: i32 = 1;

pub fn run(root: Option<PathBuf>, args: &RefactorArgs, dry_run: bool) -> i32 {
    let root = root
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    let answer: Value = match glyph_lsp::call_mcp_tool(root.clone(), "glyph_refactor", refactor_arguments(args)) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("glyph refactor: the answer is not JSON: {e}");
                return REFUSED;
            }
        },
        Err(why) => {
            eprintln!("glyph refactor: {why}");
            return REFUSED;
        }
    };
    for line in answer["summary"]["lines"].as_array().into_iter().flatten() {
        println!("{}", line.as_str().unwrap_or_default());
    }
    if answer["summary"]["applies"] != json!(true) {
        for r in answer["refused"].as_array().into_iter().flatten() {
            eprintln!("refused: {}", r["reason"].as_str().unwrap_or_default());
            for s in r["sites"].as_array().into_iter().flatten() {
                eprintln!("  at {}", site_label(s));
            }
        }
        eprintln!("glyph refactor: nothing was written");
        return NOT_WRITTEN;
    }
    if dry_run {
        for p in answer["patch"].as_array().into_iter().flatten() {
            print!("{}", p["diff"].as_str().unwrap_or_default());
        }
        print_verify("verify (in memory)", &answer["verify"]);
        println!("--dry-run: nothing was written");
        return 0;
    }
    match write_all(&root, &answer) {
        Ok(paths) => {
            println!("wrote {} {}", paths.len(), if paths.len() == 1 { "file" } else { "files" });
            if !paths.is_empty() {
                match glyph_lsp::call_mcp_tool(root, "glyph_verify", json!({ "paths": paths })) {
                    Ok(text) => {
                        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                        print_verify("verify", &v);
                    }
                    Err(why) => eprintln!("glyph refactor: verify refused: {why}"),
                }
            }
            0
        }
        Err(why) => {
            eprintln!("glyph refactor: {why}; nothing was written");
            NOT_WRITTEN
        }
    }
}

fn site_label(s: &Value) -> String {
    let path = s["path"].as_str().unwrap_or("?");
    match s["range"]["start"]["line"].as_u64() {
        Some(l) => format!("{path}:{}", l + 1),
        None => path.to_string(),
    }
}

fn print_verify(label: &str, v: &Value) {
    if v.is_null() {
        return;
    }
    // A clean answer is the one-line shape: nothing to count or list.
    if v["clean"] == true {
        println!("{label}: 0 errors, 0 warnings");
        return;
    }
    let s = &v["summary"];
    println!(
        "{label}: {} {}, {} {}",
        s["errors"],
        if s["errors"] == 1 { "error" } else { "errors" },
        s["warnings"],
        if s["warnings"] == 1 { "warning" } else { "warnings" },
    );
    for f in v["files"].as_array().into_iter().flatten() {
        let path = f["path"].as_str().unwrap_or("?");
        for d in f["diagnostics"].as_array().into_iter().flatten() {
            println!(
                "  {path}:{}: [{}] {}",
                d["range"]["start"]["line"].as_u64().unwrap_or(0),
                d["code"].as_str().unwrap_or_default(),
                d["message"].as_str().unwrap_or_default()
            );
        }
    }
}

/// The patched text of every file, from the answer's edits: the edits that
/// no other edit contains, applied in order. Each carries the text of every
/// edit inside it.
fn patched(root: &Path, answer: &Value) -> Result<Vec<(String, PathBuf, String)>, String> {
    let mut out = Vec::new();
    for f in answer["files"].as_array().into_iter().flatten() {
        let path = f["path"].as_str().ok_or("a file with no path")?.to_string();
        let abs = root.join(&path);
        let text = std::fs::read_to_string(&abs).map_err(|e| format!("cannot read {path}: {e}"))?;
        if glyph_lsp::content_hash(&text) != f["hash"].as_str().unwrap_or_default() {
            return Err(format!("{path} changed since the patch was computed"));
        }
        let offset = |p: &Value| -> usize {
            byte_offset(&text, p["line"].as_u64().unwrap_or(0) as usize, p["character"].as_u64().unwrap_or(0) as usize)
        };
        let mut edits: Vec<(usize, usize, String)> = answer["edits"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|e| e["path"].as_str() == Some(path.as_str()))
            .map(|e| (offset(&e["range"]["start"]), offset(&e["range"]["end"]), e["new"].as_str().unwrap_or_default().to_string()))
            .collect();
        // Outermost first, so an edit inside one already taken is dropped.
        edits.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        let mut taken: Vec<(usize, usize, String)> = Vec::new();
        for e in edits {
            match taken.last() {
                Some(t) if e.0 >= t.0 && e.1 <= t.1 => continue,
                Some(t) if e.0 < t.1 => return Err(format!("two edits in {path} overlap")),
                _ => taken.push(e),
            }
        }
        let mut new = String::new();
        let mut at = 0;
        for (s, e, t) in &taken {
            new.push_str(&text[at..*s]);
            new.push_str(t);
            at = *e;
        }
        new.push_str(&text[at..]);
        if glyph_lsp::content_hash(&new) != f["new_hash"].as_str().unwrap_or_default() {
            return Err(format!("the edits for {path} do not give the patched text the tool verified"));
        }
        out.push((path, abs, new));
    }
    Ok(out)
}

/// Write every file or none: each patched text goes to a sibling file first,
/// and the renames run only once all of them are written.
fn write_all(root: &Path, answer: &Value) -> Result<Vec<String>, String> {
    let files = patched(root, answer)?;
    let mut staged: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (path, abs, new) in &files {
        let tmp = abs.with_extension("glyph.refactor-tmp");
        if let Err(e) = crate::outfile::write_file(&tmp, new) {
            for (t, _) in &staged {
                let _ = std::fs::remove_file(t);
            }
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("cannot write {path}: {e}"));
        }
        staged.push((tmp, abs.clone()));
    }
    for (tmp, abs) in &staged {
        std::fs::rename(tmp, abs).map_err(|e| format!("cannot replace {}: {e}", abs.display()))?;
    }
    Ok(files.into_iter().map(|(p, _, _)| p).collect())
}

/// The byte offset of an LSP position: a 0-based line and a UTF-16
/// character count from the line's start.
fn byte_offset(text: &str, line: usize, character: usize) -> usize {
    let mut start = 0;
    for _ in 0..line {
        match text[start..].find('\n') {
            Some(n) => start += n + 1,
            None => return text.len(),
        }
    }
    let mut utf16 = 0;
    let mut byte = start;
    for ch in text[start..].chars() {
        if utf16 >= character || ch == '\n' {
            break;
        }
        utf16 += ch.len_utf16();
        byte += ch.len_utf8();
    }
    byte
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAY: &str = include_str!("../../../../tests/exact-or-absent/refactor-sites/src/pay.glyph");
    const VIEW: &str = include_str!("../../../../tests/exact-or-absent/refactor-sites/src/view.glyph");

    /// A file changed after the patch was computed is not overwritten, and
    /// neither is any other file of the patch.
    #[test]
    fn a_file_changed_since_the_patch_writes_nothing() {
        let dir = crate::test_support::scratch_path("glyph_refactor_hash");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("package.json"), "{ \"name\": \"fx\", \"private\": true, \"glyph\": { \"src\": \"src\" } }\n").unwrap();
        std::fs::write(dir.join("src/pay.glyph"), PAY).unwrap();
        std::fs::write(dir.join("src/view.glyph"), VIEW).unwrap();
        let args = RefactorArgs {
            kind: "rename".to_string(),
            entity: "pay::total_due".to_string(),
            new_name: Some("amount_owed".to_string()),
            variant: None,
            payload: None,
            field: None,
            ty: None,
            optional: false,
            add_param: None,
            at: None,
            remove_param: None,
            drop_effects: false,
            param_type: None,
            return_type: None,
            reorder: None,
            allow_wire_change: false,
            leave_absorbing: false,
            path: None,
        };
        let text = glyph_lsp::call_mcp_tool(dir.clone(), "glyph_refactor", refactor_arguments(&args)).unwrap();
        let answer: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(answer["summary"]["applies"], true, "{answer}");
        let edited = format!("{VIEW}\n// edited after the patch\n");
        std::fs::write(dir.join("src/view.glyph"), &edited).unwrap();
        let err = write_all(&dir, &answer).expect_err("a changed file is refused");
        assert!(err.contains("src/view.glyph changed since the patch was computed"), "{err}");
        assert_eq!(std::fs::read_to_string(dir.join("src/pay.glyph")).unwrap(), PAY);
        assert_eq!(std::fs::read_to_string(dir.join("src/view.glyph")).unwrap(), edited);
        // With the file as it was, every file is written.
        std::fs::write(dir.join("src/view.glyph"), VIEW).unwrap();
        let written = write_all(&dir, &answer).unwrap();
        assert_eq!(written.len(), 2);
        assert!(std::fs::read_to_string(dir.join("src/view.glyph")).unwrap().contains("return amount_owed(p)"));
    }
}
