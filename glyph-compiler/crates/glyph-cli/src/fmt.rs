//! `glyph fmt` — format Glyph source in place, or check formatting (`--check`).
//!
//! A path may be a single `.glyph` file or a directory (walked recursively,
//! skipping dot-directories, `target/` and `node_modules/`, mirroring `glyph
//! build`). Each file
//! is parsed and reprinted in the one canonical layout; a file whose contents
//! already match is left untouched. A file that fails to parse is reported and
//! skipped — formatting never writes output derived from unparseable source.
//!
//! A file holding a comment the canonical layout has no place for is refused
//! and left unchanged (D14): the formatter never moves a comment, so it names
//! the line and the fix instead of writing a layout that would.
//!
//! In `--check` mode nothing is written: a file whose layout would change is
//! still recorded in `formatted` (read it as "would be formatted"), so the CLI
//! can exit non-zero for CI without touching the tree.

use std::path::{Path, PathBuf};

use glyph_formatter::{format_module, Refusal};

#[derive(Debug, thiserror::Error)]
pub enum FmtError {
    #[error("path does not exist: {0}")]
    Missing(PathBuf),
    #[error("io error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// Summary of a formatting run.
#[derive(Debug, Default)]
pub struct FmtReport {
    /// Files rewritten because their layout changed.
    pub formatted: Vec<PathBuf>,
    /// Files already in canonical form.
    pub unchanged: Vec<PathBuf>,
    /// Files skipped because they did not parse, with the rendered reason.
    pub failed: Vec<(PathBuf, String)>,
    /// Files left unchanged because a comment in them has no place in the
    /// canonical layout (D14), with the refusal naming the line and the fix.
    pub refused: Vec<(PathBuf, Refusal)>,
}

/// Format `path` (a file or directory tree) in place. With `check`, no file is
/// written; a file that would change is still recorded in `formatted`.
pub fn format_path(path: &Path, check: bool) -> Result<FmtReport, FmtError> {
    if !path.exists() {
        return Err(FmtError::Missing(path.to_path_buf()));
    }
    let mut files = Vec::new();
    if path.is_dir() {
        collect_glyph_files(path, &mut files)?;
    } else {
        files.push(path.to_path_buf());
    }
    files.sort();

    let mut report = FmtReport::default();
    for file in files {
        let src = std::fs::read_to_string(&file).map_err(|e| FmtError::Io {
            path: file.clone(),
            source: e,
        })?;
        // The comments are the ones the parse consumed: the parser keeps them
        // out of the AST, and only it knows which `//` is in JSX text.
        let (parsed, comments) = glyph_parser::parse_with_comments(&src);
        match parsed {
            Ok(module) => {
                let formatted = match format_module(&module, &comments, &src) {
                    Ok(formatted) => formatted,
                    Err(refusal) => {
                        report.refused.push((file, refusal));
                        continue;
                    }
                };
                if formatted == src {
                    report.unchanged.push(file);
                } else {
                    if !check {
                        crate::outfile::write_file(&file, formatted).map_err(|e| FmtError::Io {
                            path: file.clone(),
                            source: e,
                        })?;
                    }
                    report.formatted.push(file);
                }
            }
            // The same ariadne report `glyph check` prints for the same error,
            // rather than the error struct's `Debug`. `glyph fmt` on a file
            // nested past the parser's depth limit used to print
            // `NestingTooDeep { construct: "array literal", limit: 64, span:
            // Span { start: 87, end: 88 } }`, which is the compiler's internal
            // spelling of a condition it knows how to explain.
            Err(e) => {
                let rendered = crate::render::render_parse_error(
                    &file.display().to_string(),
                    &src,
                    &e,
                    false,
                );
                report.failed.push((file, rendered));
            }
        }
    }
    Ok(report)
}

/// Recursively collect `.glyph` files, skipping dot-directories, `target/` and
/// `node_modules/` (the same walk policy as `glyph build`).
fn collect_glyph_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), FmtError> {
    for entry in std::fs::read_dir(dir).map_err(|e| FmtError::Io {
        path: dir.to_path_buf(),
        source: e,
    })? {
        let entry = entry.map_err(|e| FmtError::Io {
            path: dir.to_path_buf(),
            source: e,
        })?;
        let path = entry.path();
        let meta = entry.metadata().map_err(|e| FmtError::Io {
            path: path.clone(),
            source: e,
        })?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with('.') || name == "target" || name == "node_modules" {
                continue;
            }
            collect_glyph_files(&path, out)?;
        } else if meta.is_file() && path.extension().and_then(|e| e.to_str()) == Some("glyph") {
            out.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file `fmt` will not touch says why in the spelling every other
    /// command says it in. It used to print the error struct's `Debug`:
    /// `NestingTooDeep { construct: "array literal", limit: 64, span: Span {
    /// start: 87, end: 88 } }`, on a condition `glyph check` explains with a
    /// code, a caret and a help.
    #[test]
    fn a_file_that_does_not_parse_is_reported_as_a_diagnostic() {
        let dir = crate::test_support::scratch_path("glyph_fmt_parse");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let deep = format!("module main\nconst x = {}{}\n", "[".repeat(70), "]".repeat(70));
        std::fs::write(dir.join("main.glyph"), deep).expect("write");

        let report = format_path(&dir, false).expect("run fmt");
        assert_eq!(report.failed.len(), 1, "the file does not parse");
        let reason = &report.failed[0].1;
        assert!(
            reason.contains("[E0011]") && reason.contains("nests deeper than"),
            "the code and the sentence, not the struct: {reason}"
        );
        assert!(
            !reason.contains("NestingTooDeep {"),
            "no `Debug` dump reaches a user: {reason}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file holding a comment the canonical layout has no place for is
    /// refused and left byte for byte as it was, with or without `--check`,
    /// and the refusal names the comment's line (D14).
    #[test]
    fn a_refused_file_is_reported_and_left_unchanged() {
        let dir = crate::test_support::scratch_path("glyph_fmt_refused");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let src = "module main\n\npub fn f(xs: Array<number>) -> number {\n  return xs[\n    // first\n    0\n  ].toFixed(1).length\n}\n";
        let file = dir.join("main.glyph");
        std::fs::write(&file, src).expect("write");
        for check in [true, false] {
            let report = format_path(&dir, check).expect("run fmt");
            assert!(report.formatted.is_empty() && report.unchanged.is_empty());
            assert_eq!(report.refused.len(), 1, "the file is refused");
            let (path, refusal) = &report.refused[0];
            assert_eq!(path, &file);
            assert_eq!((refusal.line, refusal.column), (5, 5));
            assert_eq!(std::fs::read_to_string(&file).expect("read"), src, "left unchanged");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
