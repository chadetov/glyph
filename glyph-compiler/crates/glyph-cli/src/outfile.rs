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
//!
//! No write follows a symbolic link the tooling did not create (G961, G962,
//! G963). A link planted where a file or a folder of the output would go
//! could send the write anywhere the user can write, so the write is refused
//! with a message that names the link. The output directory itself may be a
//! link the user made; only what lies below it is checked.

use std::path::{Component, Path};

/// The error for a write refused because `path` is a symbolic link.
pub fn planted_link_error(path: &Path) -> std::io::Error {
    std::io::Error::other(format!(
        "{} is a symbolic link, and Glyph does not write through a link it did not create. Remove the link, or write to another directory.",
        path.display()
    ))
}

/// `std::fs::write`, refusing a symbolic link at `path` (G961): every file
/// the tooling writes outside a build's output goes through here.
pub fn write_file(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> std::io::Result<()> {
    refuse_link(path.as_ref())?;
    std::fs::write(path, contents)
}

/// Refuse when `path` itself is a symbolic link, a dangling one included.
pub fn refuse_link(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(planted_link_error(path)),
        _ => Ok(()),
    }
}

/// Refuse when `path`, or any folder between `root` and it, is a symbolic
/// link. `root` itself is not checked. A `path` outside `root` is checked
/// alone.
pub fn refuse_links_below(root: &Path, path: &Path) -> std::io::Result<()> {
    let Ok(rest) = path.strip_prefix(root) else {
        return refuse_link(path);
    };
    let mut at = root.to_path_buf();
    for part in rest.components() {
        if let Component::Normal(name) = part {
            at.push(name);
            refuse_link(&at)?;
        }
    }
    Ok(())
}

/// Create `dir` and the folders above it up to `root`, refusing a symbolic
/// link at any of them.
pub fn create_dirs_below(root: &Path, dir: &Path) -> std::io::Result<()> {
    refuse_links_below(root, dir)?;
    std::fs::create_dir_all(dir)
}

/// Write `contents` to `path` below `root`: the folders are created, and a
/// symbolic link at the file or at a folder between `root` and it is
/// refused.
pub fn write_below(root: &Path, path: &Path, contents: impl AsRef<[u8]>) -> std::io::Result<bool> {
    if let Some(parent) = path.parent() {
        create_dirs_below(root, parent)?;
    }
    write_if_changed(path, contents)
}

/// Write `contents` to `path` unless the file already holds exactly those
/// bytes. Returns whether the file was written.
///
/// A file that cannot be read (absent, a directory, unreadable) is written,
/// so any error surfaces from the write as it did before.
///
/// A symbolic link at `path` is refused when the write would happen (G961):
/// one whose target already holds these bytes is left as it is, since
/// nothing is written.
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
    refuse_link(path)?;
    std::fs::write(path, contents)?;
    Ok(true)
}

/// Copy `from` to `to` unless `to` already holds the same bytes. Returns
/// whether `to` was written.
///
/// `to` follows `write_if_changed`'s rule on a symbolic link.
pub fn copy_if_changed(from: &Path, to: &Path) -> std::io::Result<bool> {
    let contents = std::fs::read(from)?;
    write_if_changed(to, contents)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> std::path::PathBuf {
        let dir = crate::test_support::scratch_path(&format!("glyph_outfile_{tag}"));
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

    #[cfg(unix)]
    #[test]
    fn no_write_follows_a_planted_link() {
        // G961, G962: a link at the file, or at a folder below the root, is
        // refused and the place it points to is left alone; a root that is
        // itself a link is the user's and is written through.
        let dir = tmp("link");
        let outside = dir.join("outside");
        std::fs::create_dir_all(&outside).expect("mkdir");
        std::fs::write(outside.join("victim"), "victim").expect("seed");
        let out = dir.join("out");
        std::fs::create_dir_all(&out).expect("mkdir");
        std::os::unix::fs::symlink(outside.join("victim"), out.join("main.ts.map")).expect("link");
        let e = write_if_changed(&out.join("main.ts.map"), "map").expect_err("a link at the file");
        assert!(e.to_string().contains("is a symbolic link"), "{e}");
        std::os::unix::fs::symlink(&outside, out.join(".glyph-runtime")).expect("link");
        let e = write_below(&out, &out.join(".glyph-runtime/std/io.ts"), "x").expect_err("a link at a folder");
        assert!(e.to_string().contains(".glyph-runtime"), "{e}");
        std::os::unix::fs::symlink(outside.join("missing"), out.join("dangling")).expect("link");
        assert!(write_below(&out, &out.join("dangling"), "x").is_err(), "a dangling link");
        assert_eq!(std::fs::read_to_string(outside.join("victim")).expect("read"), "victim");
        assert_eq!(std::fs::read_dir(&outside).expect("ls").count(), 1);
        let linked_root = dir.join("root-link");
        std::os::unix::fs::symlink(&outside, &linked_root).expect("link");
        assert!(write_below(&linked_root, &linked_root.join("ok.ts"), "ok").expect("a linked root"));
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
