//! Glyph CLI library surface.
//!
//! The binary in `main.rs` is a thin clap dispatch on top of these
//! functions. Tests link the library directly so they can call
//! `build_project` without spawning a subprocess.

#![forbid(unsafe_code)]

pub mod agent;
pub mod bench;
pub mod build;
pub mod check;
pub mod config;
pub mod diagnostic;
pub mod examples;
pub mod fix;
pub mod init;
pub mod explain;
pub mod llms;
pub mod outfile;
pub mod fmt;
pub mod gen;
pub mod publish;
pub mod query;
pub mod doctor;
pub mod regen;
pub mod registry;
pub mod selfupdate;
pub mod render;
pub mod run;
pub mod runtime;
pub mod sourcemap;
#[doc(hidden)]
pub mod test_support;
pub mod tscmap;
pub mod upgrade;

pub use build::{build_project, BuildError, BuildReport};
pub use check::{check_path, CheckError, CheckReport};
pub use examples::{count_examples, run_examples, ExampleError, ExampleReport};
pub use fmt::{format_path, FmtError, FmtReport};
pub use run::{run_file, RunError, RunOutcome, RunResult};

/// The agent bootstrap (the repo-root `AGENTS.md`, mirrored to `llms.txt`),
/// embedded into the binary so `glyph llms` prints it with no network or repo
/// checkout. `AGENTS.md` is the single source; this is the same bytes.
pub const LLMS_BOOTSTRAP: &str = include_str!("../../../../AGENTS.md");
