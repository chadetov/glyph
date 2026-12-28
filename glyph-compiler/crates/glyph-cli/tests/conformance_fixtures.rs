//! Every conformance fixture is a valid program.
//!
//! `glyph-emit/tests/conformance/*.glyph` pins the TypeScript the compiler
//! emits for each language feature, and its snapshot test runs the emitter
//! even when the checker refuses the file. A fixture the checker refuses pins
//! the lowering of a program no user can build, and its snapshot passes
//! anyway. So each fixture is checked here on its own, in a fresh project,
//! with `glyph check --no-tsc` in a bare directory, and any refusal fails whatever its snapshot
//! says.

mod support;

use std::path::PathBuf;
use std::process::Command;

fn conformance_dir() -> PathBuf {
    [env!("CARGO_MANIFEST_DIR"), "..", "glyph-emit", "tests", "conformance"].iter().collect()
}

#[test]
fn every_conformance_fixture_passes_glyph_check() {
    let mut files: Vec<PathBuf> = std::fs::read_dir(conformance_dir())
        .expect("read the conformance directory")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("glyph"))
        .collect();
    files.sort();
    assert!(files.len() >= 10, "found {} conformance fixtures", files.len());
    let mut refused = Vec::new();
    for f in &files {
        let name = f.file_name().unwrap().to_str().unwrap().to_string();
        let dir = support::Scratch::new(&format!("glyph_conformance_{}", name.trim_end_matches(".glyph")));
        // No `package.json`: two fixtures import an npm package on purpose
        // (`react`, `kafkajs`), and a bare directory leaves a package import
        // to `tsc`, which `--no-tsc` does not run.
        std::fs::create_dir_all(&*dir).expect("create temp dir");
        std::fs::copy(f, dir.join(&name)).expect("copy fixture");
        let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
            .current_dir(&*dir)
            .args(["check", "--no-tsc", "."])
            .output()
            .expect("run glyph check");
        if !out.status.success() {
            refused.push(format!(
                "{name}:\n{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ));
        }
    }
    assert!(refused.is_empty(), "conformance fixtures glyph check refuses:\n\n{}", refused.join("\n"));
}
