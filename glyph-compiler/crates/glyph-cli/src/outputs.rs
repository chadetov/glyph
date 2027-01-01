//! Which files in an output directory a build wrote.
//!
//! A build removes the output of a module that is gone, because a stale `.ts`
//! is still type-checked and still importable (G17). It used to remove every
//! `.ts` it had not just written, so a hand-written file beside the generated
//! ones was deleted without a word.
//!
//! An emitted module is known by the source map beside it, which names it, its
//! `.glyph` source, and a hash of the text the build wrote. The mark sits in
//! the map rather than in one list of all modules because an edit of one module
//! must change that module's output and nothing else (D87). What has no map,
//! the copies of `extern/` files and the directories of nested projects, is
//! listed in a record in `.glyph-runtime/`.
//!
//! The rule everywhere below: when it is not certain that Glyph wrote a file,
//! the file stays. A stale file left behind can be deleted by hand; a deleted
//! file may be gone for good.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use glyph_formatter::fnv1a_64;
use indexmap::IndexSet;
use serde::{Deserialize, Serialize};

/// The record's place in an output directory, inside the directory that is
/// Glyph's own.
const RECORD: &str = ".glyph-runtime/outputs.json";

/// What a build put in one project's output directory that carries no mark of
/// its own. Paths are relative to it and `/`-separated.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct Record {
    /// Each file staged from `<src>/extern/`, with a hash of its bytes.
    #[serde(default)]
    staged: BTreeMap<String, String>,
    /// The output directories of the projects nested in this one (D41).
    #[serde(default)]
    projects: BTreeSet<String>,
}

/// The record in `out`, or `None` when there is none that can be read: an
/// output directory from before there were records, or a damaged file.
fn read_record(out: &Path) -> Option<Record> {
    let text = std::fs::read_to_string(out.join(RECORD)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Write the record whole, through a rename, so a build of the same directory
/// running beside this one never reads half of it. One that lists nothing is
/// written too: it says that no file under `extern/` is Glyph's.
fn write_record(out: &Path, record: &Record) -> std::io::Result<()> {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let path = out.join(RECORD);
    if read_record(out).as_ref() == Some(record) {
        return Ok(());
    }
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = out.join(format!("{RECORD}.{}-{n}.tmp", std::process::id()));
    crate::outfile::refuse_links_below(out, &tmp)?;
    std::fs::write(&tmp, format!("{}\n", serde_json::to_string_pretty(record)?))?;
    std::fs::rename(&tmp, &path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// The hash a map carries of its module's text, without the
/// `sourceMappingURL` comment the text ends in. Line endings do not count, so a
/// checkout that rewrites them does not read as an edit.
pub fn text_hash(ts: &str) -> String {
    format!("{:016x}", fnv1a_64(ts.replace("\r\n", "\n").as_bytes()))
}

fn file_hash(path: &Path) -> Option<String> {
    Some(format!("{:016x}", fnv1a_64(&std::fs::read(path).ok()?)))
}

/// `rel` under `out`, unless it would lead out of it. The record is a file
/// anyone can edit, so a path in it is not trusted.
fn inside(out: &Path, rel: &str) -> Option<PathBuf> {
    let rel = Path::new(rel);
    rel.components()
        .all(|c| matches!(c, Component::Normal(_)))
        .then(|| out.join(rel))
}

/// The sidecar map of the emitted `ts`.
fn map_of(ts: &Path) -> PathBuf {
    let mut map = ts.as_os_str().to_owned();
    map.push(".map");
    PathBuf::from(map)
}

/// `text` without the comment every emitted module ends with, naming its own
/// sidecar map, or `None` when it does not end with one.
fn without_map_comment<'a>(ts: &Path, text: &'a str) -> Option<&'a str> {
    let name = ts.file_name()?.to_string_lossy();
    let text = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))?;
    let text = text.strip_suffix(&format!("//# sourceMappingURL={name}.map"))?;
    text.strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
}

/// The sidecar map of `ts` when it is one the compiler wrote for it: a map of
/// this file, from one `.glyph` source.
fn module_map(ts: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(map_of(ts)).ok()?;
    let map: serde_json::Value = serde_json::from_str(&text).ok()?;
    let sources = map["sources"].as_array()?;
    let ours = map["file"].as_str() == Some(&*ts.file_name()?.to_string_lossy())
        && sources.len() == 1
        && sources[0].as_str().is_some_and(|s| s.ends_with(".glyph"));
    ours.then_some(map)
}

/// True when `ts` still holds what the build that wrote `map` left in it. A map
/// from before maps carried the hash cannot say, and file times cannot either:
/// a checkout or a copy resets them.
fn is_untouched(ts: &Path, map: &serde_json::Value) -> bool {
    let Ok(text) = std::fs::read_to_string(ts) else {
        return false;
    };
    let Some(body) = without_map_comment(ts, &text) else {
        return false;
    };
    map[crate::sourcemap::HASH_KEY].as_str() == Some(&*text_hash(body))
}

/// The first of `targets`, the `.ts` files a build is about to write, whose
/// place is taken by a file Glyph did not write.
///
/// This asks less than removal does: a generated file someone edited or
/// reformatted is still the generated file, and the build has always written
/// over it.
pub fn occupied_target(out: &Path, targets: &[String]) -> Option<PathBuf> {
    targets.iter().map(|rel| out.join(rel)).find(|path| {
        let Ok(text) = std::fs::read(path) else {
            return false;
        };
        let text = String::from_utf8_lossy(&text);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        !text.is_empty()
            && !text.contains(&format!("//# sourceMappingURL={name}.map"))
            && module_map(path).is_none()
    })
}

/// The first of `shims`, the files a build is about to copy from `src`, whose
/// place in `out` is taken by a file Glyph did not write.
///
/// An output directory filled before copies were recorded may hold an older
/// copy of the same shim, and nothing tells it from a hand-written file. There
/// the copy is written over, as it always was.
pub fn occupied_copy(out: &Path, src: &Path, shims: &[String]) -> Option<PathBuf> {
    let record = match read_record(out) {
        Some(record) => record,
        None if out.join(".glyph-runtime").is_dir() => return None,
        None => Record::default(),
    };
    shims.iter().find_map(|rel| {
        let path = out.join(rel);
        let there = std::fs::read(&path).ok()?;
        let ours = record.staged.contains_key(rel)
            || std::fs::read(src.join(rel)).is_ok_and(|shim| shim == there);
        (!ours).then_some(path)
    })
}

/// Remove what an earlier build of `out` wrote and this one did not, record
/// what this one staged, and return one line for each stale module that was
/// left because it may have changed since Glyph wrote it.
///
/// `emitted` and `staged` are the files this build wrote for its modules and
/// copied from `extern/`; `nested` the output directories of the projects
/// inside this one.
pub fn settle(
    out: &Path,
    emitted: &[String],
    staged: &[String],
    nested: &[String],
) -> std::io::Result<Vec<String>> {
    let previous = read_record(out).unwrap_or_default();
    let mut record = Record {
        staged: staged
            .iter()
            .filter_map(|rel| Some((rel.clone(), file_hash(&out.join(rel))?)))
            .collect(),
        projects: nested.iter().cloned().collect(),
    };

    for (rel, hash) in &previous.staged {
        let Some(path) = inside(out, rel).filter(|_| !record.staged.contains_key(rel)) else {
            continue;
        };
        if file_hash(&path).as_ref() != Some(hash) {
            continue;
        }
        if std::fs::remove_file(&path).is_err() {
            // Still there and still Glyph's: the next build tries again.
            record.staged.insert(rel.clone(), hash.clone());
            continue;
        }
        remove_empty_parents(out, &path);
    }

    // Another project's output directory looks after itself, unless that
    // project is gone from the tree.
    let gone: IndexSet<PathBuf> = previous
        .projects
        .difference(&record.projects)
        .filter_map(|rel| inside(out, rel))
        .collect();
    let kept: IndexSet<&str> = emitted.iter().map(String::as_str).collect();
    let externs = out.join("extern");
    let mut found = Vec::new();
    walk_ts(
        out,
        out,
        &|dir| dir == externs || (dir.join(".glyph-runtime").is_dir() && !gone.contains(dir)),
        &mut found,
    );
    let mut left = Vec::new();
    for rel in found.iter().filter(|rel| !kept.contains(rel.as_str())) {
        let ts = out.join(rel);
        let Some(map) = module_map(&ts) else {
            continue;
        };
        if is_untouched(&ts, &map) {
            let _ = std::fs::remove_file(map_of(&ts));
            let _ = std::fs::remove_file(&ts);
        } else {
            left.push(format!(
                "left {0} in place: no module of this build writes it, but {1}. Delete it if it is \
                 not needed, or delete {0}.map to keep it.",
                ts.display(),
                if map[crate::sourcemap::HASH_KEY].is_string() {
                    "it changed after Glyph wrote it"
                } else {
                    "an older Glyph wrote it and it may have been edited since"
                }
            ));
        }
    }
    write_record(out, &record)?;
    Ok(left)
}

/// Remove the directories `path` leaves empty, up to `out`.
fn remove_empty_parents(out: &Path, path: &Path) {
    let mut dir = path.parent();
    while let Some(d) = dir.filter(|d| *d != out) {
        // Fails on a directory with anything in it, which is the wanted stop.
        if std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
}

/// True when `out` holds a `.ts` that `tsc` would pick up and this build did
/// not write.
pub fn holds_other_ts(out: &Path, written: &[String], nested: &[String]) -> bool {
    let kept: IndexSet<&str> = written.iter().map(String::as_str).collect();
    let nested: IndexSet<PathBuf> = nested.iter().map(|d| out.join(d)).collect();
    let mut found = Vec::new();
    walk_ts(out, out, &|dir| nested.contains(dir), &mut found);
    found.iter().any(|rel| !kept.contains(rel.as_str()))
}

/// Every `.ts` file under `dir` that is not a declaration file, relative to
/// `root`. Dot-directories and `node_modules` are skipped, as `tsc`'s own `**`
/// skips them, and so are symlinks and what `skip` names. A directory that
/// cannot be read holds nothing to report.
fn walk_ts(root: &Path, dir: &Path, skip: &dyn Fn(&Path) -> bool, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if !name.starts_with('.') && name != "node_modules" && !skip(&path) {
                walk_ts(root, &path, skip, out);
            }
        } else if kind.is_file() && name.ends_with(".ts") && !name.ends_with(".d.ts") {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            out.push(
                rel.to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/"),
            );
        }
    }
}
