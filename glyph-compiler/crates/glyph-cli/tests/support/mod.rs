//! A scratch directory for one integration test.
//!
//! The directory is named by a prefix, the process id, the time in
//! nanoseconds and a counter, so a process id the system reuses never lands
//! a test in a directory an earlier run left behind. Before this, a name of
//! process id and counter alone let a later run inherit an old directory,
//! and `glyph init`'s scaffold then skipped every file it found there. The
//! directory is emptied and created before use and removed when the test
//! ends, whether it passes or fails.
//!
//! Each test binary that needs one declares `mod support;`.

use std::ffi::OsStr;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// A directory under the system temp dir, removed when dropped. It reads as
/// a `Path` (`dir.join(..)`, `&dir` where a `&Path` is taken) and passes to
/// `Command::current_dir` and `Command::arg` as one.
#[derive(Debug)]
pub struct Scratch(PathBuf);

impl Scratch {
    /// A new, empty directory, created, with its path canonical: the
    /// language server and the MCP server answer with the path they
    /// resolved, and the temp dir is behind a symlink on macOS.
    pub fn new(prefix: &str) -> Scratch {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("{prefix}_{}_{nanos}_{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        Scratch(std::fs::canonicalize(&dir).expect("canonicalize scratch dir"))
    }
}

impl Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<OsStr> for Scratch {
    fn as_ref(&self) -> &OsStr {
        self.0.as_os_str()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
