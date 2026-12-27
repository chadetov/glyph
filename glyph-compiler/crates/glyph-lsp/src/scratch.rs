//! Scratch paths for this crate's unit tests.

/// A fresh path under the system temp dir for one test's files, named by
/// `prefix`, the process id, the time in nanoseconds and a counter.
///
/// A name of process id and counter alone let a later run, given the same
/// process id by the system, land in a directory an earlier run left behind
/// (G877). The time makes every name new, and anything already at the path
/// is removed first. The directory is not created: each caller creates the
/// layout it needs.
pub(crate) fn scratch_path(prefix: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("{prefix}_{}_{nanos}_{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}
