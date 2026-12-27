//! Guards for the agent guide `glyph llms` prints.
//!
//! `glyph llms` prints the core guide (`docs/reference/agent-guide.md`, with
//! the topic names filled in), `--full` prints `AGENTS.md`,
//! and `--topic` prints one topic cut from it. The core guide exists because a
//! harness puts whatever `glyph llms` prints into the agent's context on every
//! turn, so its size is a limit and not a hope; the topics exist so nothing in
//! the full reference is lost by the cut.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

/// The most `glyph llms` may print. `scripts/check_llms_sync.py` holds the
/// same limit against the built binary.
const CORE_LIMIT: usize = 6_144;

fn repo_file(rel: &str) -> PathBuf {
    [env!("CARGO_MANIFEST_DIR"), "..", "..", "..", rel]
        .iter()
        .collect()
}

fn llms(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_glyph"))
        .arg("llms")
        .args(args)
        .output()
        .expect("run glyph llms")
}

fn stdout(out: &Output) -> String {
    String::from_utf8(out.stdout.clone()).expect("utf-8 output")
}

#[test]
fn the_default_is_the_core_guide_and_stays_under_the_limit() {
    let out = llms(&[]);
    assert!(out.status.success(), "glyph llms failed: {out:?}");
    let core = stdout(&out);
    assert!(
        core.len() <= CORE_LIMIT,
        "`glyph llms` prints {} bytes, over the {CORE_LIMIT}-byte limit. Move the \
         detail into a topic of AGENTS.md instead.",
        core.len()
    );
    let source = fs::read_to_string(repo_file("docs/reference/agent-guide.md")).expect("read guide");
    let title = source.lines().next().expect("the guide has a title");
    assert!(core.starts_with(title), "`glyph llms` does not open with the core guide's title");
    let marker = glyph_lsp::guide::TOPICS_MARKER;
    assert!(source.contains(marker), "the guide lost its `{marker}` line");
    assert!(!core.contains(marker), "`glyph llms` printed `{marker}` unfilled");
    // The workflow comes first, before any language detail.
    let workflow = core.find("## How to work").expect("the guide has its workflow section");
    let first_fence = core.find("```glyph").expect("the guide shows a program");
    assert!(workflow < first_fence, "the workflow must come before the language");
}

/// The guide does not list the tools: each tool's schema says when to call
/// it, so a list here was read twice. It names the six the server lists by
/// default, gives `glyph_verify`'s exact call, and puts the project's own
/// validation after it.
#[test]
fn the_core_guide_names_the_default_tools_and_the_verify_call() {
    let core = stdout(&llms(&[]));
    assert!(!core.contains("## The tools"), "the guide lists the tools again");
    for name in glyph_lsp::CORE_TOOLS.iter().chain(std::iter::once(&glyph_lsp::QUERY_TOOL)) {
        assert!(core.contains(&format!("`{name}`")), "the core guide never names `{name}`");
    }
    for name in glyph_lsp::query_tools() {
        assert!(
            glyph_lsp::tool_when(name).is_some(),
            "`{name}` is reached by glyph_query and has no TOOL_WHEN sentence"
        );
    }
    let step = core.find("4. **After each edit, call `glyph_verify`").expect("step 4 names glyph_verify");
    let call = core.find(r#"`{"paths": ["src/orders.glyph"]}`"#).expect("the guide gives glyph_verify's exact call");
    let last = core.find("The project's own validation still comes last").expect("the project's validation comes last");
    assert!(step < call && call < last, "verify after each edit, then the project's validation");
}

#[test]
fn every_code_the_core_guide_names_is_in_the_catalogue() {
    let core = stdout(&llms(&[]));
    let bytes = core.as_bytes();
    let mut named = Vec::new();
    for (i, w) in bytes.windows(5).enumerate() {
        let before_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if w[0] == b'E' && w[1..].iter().all(u8::is_ascii_digit) && before_ok {
            named.push(core[i..i + 5].to_string());
        }
    }
    assert!(named.len() >= 10, "the core guide names {} codes; its error list is gone", named.len());
    for code in named {
        assert!(
            glyph_cli::explain::CODES.iter().any(|c| c.code == code),
            "the core guide names {code}, which is not in the catalogue"
        );
    }
}

#[test]
fn full_prints_the_whole_reference() {
    let out = llms(&["--full"]);
    assert!(out.status.success(), "glyph llms --full failed: {out:?}");
    let on_disk = fs::read_to_string(repo_file("AGENTS.md")).expect("read AGENTS.md");
    assert_eq!(stdout(&out), on_disk, "`glyph llms --full` is not AGENTS.md");
}

#[test]
fn the_leaf_topics_are_the_whole_reference_in_order() {
    let leaves: Vec<_> = glyph_lsp::guide::topics()
        .into_iter()
        .filter(|t| !t.is_group())
        .collect();
    let joined: String = leaves.iter().map(|t| t.text).collect();
    assert_eq!(joined, glyph_lsp::guide::FULL, "the leaf topics do not add up to AGENTS.md");
}

#[test]
fn every_topic_has_a_chosen_name_and_no_two_share_one() {
    let all = glyph_lsp::guide::topics();
    let mut seen = std::collections::HashSet::new();
    for t in &all {
        assert!(
            !t.derived,
            "the section `{}` has no topic name in `NAMES` (glyph-lsp/src/guide.rs); it is \
             reachable as `{}` until one is chosen",
            t.heading, t.name
        );
        assert!(!t.name.is_empty(), "a topic has an empty name: {}", t.heading);
        assert!(
            !glyph_lsp::guide::RESERVED.contains(&t.name.as_str()),
            "`{}` is reserved and cannot name a topic",
            t.name
        );
        for name in std::iter::once(&t.name).chain(t.aliases.iter()) {
            assert!(seen.insert(name.clone()), "two topics answer to `{name}`");
        }
    }
    // Every row of the table names a heading the reference still has, so a
    // renamed heading cannot leave a dead row behind.
    let headings: Vec<&str> = all.iter().map(|t| t.heading.as_str()).collect();
    for (heading, name) in glyph_lsp::guide::NAMES {
        assert!(
            headings.contains(heading),
            "NAMES gives `{name}` to `{heading}`, which AGENTS.md no longer has"
        );
    }
}

#[test]
fn topic_prints_one_section_and_an_alias_reaches_it() {
    let out = llms(&["--topic", "std/array"]);
    assert!(out.status.success(), "glyph llms --topic std/array failed: {out:?}");
    let text = stdout(&out);
    assert!(text.starts_with("### std/array\n"), "std/array topic:\n{text}");
    assert!(!text.contains("\n### std/string"), "std/array ran into the next topic");

    let dom = stdout(&llms(&["--topic", "std/dom"]));
    let storage = stdout(&llms(&["--topic", "std/storage"]));
    assert!(!dom.is_empty());
    assert_eq!(dom, storage, "`std/storage` is an alias of the `std/dom` topic");

    // A group is the whole section, every leaf of it in order.
    let syntax = stdout(&llms(&["--topic", "syntax"]));
    assert!(syntax.starts_with("## Syntax cheat-sheet\n"), "syntax group:\n{syntax}");
    for leaf in ["bindings", "match", "records"] {
        let t = stdout(&llms(&["--topic", leaf]));
        assert!(syntax.contains(t.trim_start_matches("## Syntax cheat-sheet\n\n")), "{leaf}");
    }
}

#[test]
fn an_unknown_topic_is_refused_with_the_list() {
    let out = llms(&["--topic", "no-such-topic"]);
    assert_eq!(out.status.code(), Some(2), "an unknown topic must exit 2: {out:?}");
    assert!(out.stdout.is_empty(), "nothing goes to stdout for an unknown topic");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("--list-topics") && err.contains("std/array"), "{err}");
}

#[test]
fn list_topics_names_every_topic_with_its_size() {
    let out = llms(&["--list-topics"]);
    assert!(out.status.success(), "glyph llms --list-topics failed: {out:?}");
    let listing = stdout(&out);
    for t in glyph_lsp::guide::topics() {
        let line = listing
            .lines()
            .find(|l| l.split_whitespace().next() == Some(t.name.as_str()))
            .unwrap_or_else(|| panic!("`{}` is not listed:\n{listing}", t.name));
        assert!(
            line.split_whitespace().nth(1) == Some(t.text.len().to_string().as_str()),
            "`{}` is listed without its size: {line}",
            t.name
        );
    }
}

#[test]
fn the_flags_do_not_combine() {
    for args in [
        &["--full", "--topic", "std/fs"][..],
        &["--full", "--json"][..],
        &["--list-topics", "--topic", "std/fs"][..],
    ] {
        let out = llms(args);
        assert!(!out.status.success(), "`glyph llms {}` should be refused", args.join(" "));
    }
}

/// The guide points at `--list-topics` rather than listing every topic, and
/// the pointer's claim holds: the listing names the `language` topic first,
/// the page the guide says to read before writing new code.
#[test]
fn the_guide_points_at_the_topic_list_and_language_comes_first() {
    let core = stdout(&llms(&[]));
    assert!(
        core.contains("`glyph llms --list-topics` lists them; the `language` topic comes first."),
        "the guide lost its pointer to the topic list"
    );
    assert!(!core.contains("`std/array`, `std/string`"), "the guide lists the topics again");
    assert!(core.contains("glyph llms --topic language"), "the guide no longer names the language topic");
    let listing = stdout(&llms(&["--list-topics"]));
    let first = listing.lines().next().and_then(|l| l.split_whitespace().next());
    assert_eq!(first, Some(glyph_lsp::guide::LANGUAGE_TOPIC), "{listing}");
    assert!(stdout(&llms(&["--topic", "language"])).starts_with("## The language on one page"));
}
