//! Writing build output without touching files whose content did not change.
//!
//! A dev server watches the output directory, not the `.glyph` sources. Vite
//! reloads the page for every `.ts` it sees change that has no hot-update
//! boundary, and restarts its TypeScript handling (with a full reload) when a
//! `tsconfig.json` changes. `glyph build` used to rewrite every output file on
//! every build, the runtime and the tsconfig included, so one edit in one
//! module read to Vite as a change to all of them (G444, D87).
//!
//! Every write into a build's output directory goes through here: the bytes
//! already on disk are compared first, and an identical file is left alone, so
//! its mtime does not move. That holds for a one-shot build as much as under
//! `--watch`: a rebuild of an unchanged program touches nothing.

use std::path::Path;

/// Write `contents` to `path` unless the file already holds exactly those
/// bytes. Returns whether the file was written.
///
/// A file that cannot be read (absent, a directory, unreadable) is written,
/// so any error surfaces from the write as it did before.
pub fn write_if_changed(path: &Path, contents: impl AsRef<[u8]>) -> std::io::Result<bool> {
    let contents = contents.as_ref();
    if let Ok(meta) = std::fs::metadata(path) {
        // A length mismatch answers without reading the file.
        if meta.is_file() && meta.len() == contents.len() as u64 {
            if let Ok(existing) = std::fs::read(path) {
                if existing == contents {
                    return Ok(false);
                }
            }
        }
    }
    std::fs::write(path, contents)?;
    Ok(true)
}

/// Copy `from` to `to` unless `to` already holds the same bytes. Returns
/// whether `to` was written.
pub fn copy_if_changed(from: &Path, to: &Path) -> std::io::Result<bool> {
    let contents = std::fs::read(from)?;
    write_if_changed(to, contents)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("glyph_outfile_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    #[test]
    fn identical_bytes_are_not_rewritten_and_different_bytes_are() {
        let dir = tmp("same");
        let f = dir.join("a.ts");
        assert!(write_if_changed(&f, "one").expect("first write"));
        assert!(!write_if_changed(&f, "one").expect("same bytes"));
        // Same length, different bytes: the length check alone must not skip it.
        assert!(write_if_changed(&f, "two").expect("changed bytes"));
        assert_eq!(std::fs::read_to_string(&f).expect("read"), "two");
        assert!(write_if_changed(&f, "three").expect("longer"));
        assert_eq!(std::fs::read_to_string(&f).expect("read"), "three");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_copy_onto_identical_content_is_skipped() {
        let dir = tmp("copy");
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::fs::write(&a, "x").expect("seed");
        assert!(copy_if_changed(&a, &b).expect("first copy"));
        assert!(!copy_if_changed(&a, &b).expect("second copy"));
        std::fs::write(&a, "y").expect("edit");
        assert!(copy_if_changed(&a, &b).expect("third copy"));
        assert_eq!(std::fs::read_to_string(&b).expect("read"), "y");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
