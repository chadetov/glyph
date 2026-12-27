//! The two surfaces an agent actually uses, exercised the way an agent uses
//! them.
//!
//! The first is transport. Every other test of the MCP server calls its
//! dispatcher in process, which covers request and response shapes and stops
//! at the dispatcher. A client never does that. It starts `glyph mcp`, writes
//! one line to its stdin and reads one line back, so newline framing, the
//! handshake as an ordered exchange, what comes back from a line that is not
//! JSON, and whether the process starts at all are unexercised by an in-process
//! call. The `instructions` string is the sharpest case: it exists so a client
//! puts Glyph's guidance in a model's context at connect time, it only ever
//! mattered on the wire, and until this file it appeared in no assertion.
//!
//! The second is the repair loop:
//!
//! ```text
//! agent edits -> glyph check -> diagnostic -> query -> exact sites -> fix -> check -> green
//! ```
//!
//! What the loop test asserts is narrower than "the loop works" and harder to
//! fake: at each hop, that what the next call needed was a **field** in the
//! previous answer. A test that closes the loop while the harness supplies the
//! union's name from its own fixture proves that the fixture agrees with
//! itself. So the fixture lives in a private module that hands the test paths
//! and counts and nothing else, and every name it uses (the union, the module
//! it is declared in, the variant being added, the files to edit, the lines to
//! edit them at) is read out of a parsed answer. The names also carry a
//! per-run suffix, which makes a hard-coded one fail rather than pass quietly.

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

/// How long one answer is waited for. Generous because a debug-built binary
/// walking a project is slow, and because the alternative to a budget is a
/// hang that becomes the suite's hang instead of a failure.
const ANSWER_BUDGET: Duration = Duration::from_secs(120);

/// How long "nothing came back" is waited for before it counts as silence.
/// Short on purpose: it is only ever used after a later request has already
/// been answered, and stdio is ordered, so an answer to the earlier line would
/// have arrived first.
const SILENCE_BUDGET: Duration = Duration::from_millis(500);

/// Build a uniquely-named temp directory. Mirrors the helper in
/// `integration.rs`; the two are separate test binaries and cannot share it.
fn unique_tmp(prefix: &str) -> support::Scratch {
    let dir = support::Scratch::new(&format!("glyph_agent_loop_{prefix}"));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    // The server canonicalizes its root and reports site paths relative to the
    // canonical one, so the test joins them back onto the same spelling.
    dir
}

// ---------------------------------------------------------------------------
// `glyph mcp` as a process, spoken to over a pipe.
// ---------------------------------------------------------------------------

/// A running `glyph mcp`, with a pipe on each side.
struct McpProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    stderr: Arc<Mutex<String>>,
}

impl McpProcess {
    /// `glyph mcp --all-tools ROOT`: every tool listed and callable by name,
    /// which is what the tests of each tool's answer over the pipe ask of it.
    fn start(root: &Path) -> Self {
        Self::spawn(Command::new(env!("CARGO_BIN_EXE_glyph")).arg("mcp").arg("--all-tools").arg(root))
    }

    /// `glyph mcp ROOT` as `glyph init`'s `.mcp.json` starts it: the core six.
    fn start_default(root: &Path) -> Self {
        Self::spawn(Command::new(env!("CARGO_BIN_EXE_glyph")).arg("mcp").arg(root))
    }

    /// `glyph mcp` started in `cwd` with `args` after it, which is how an
    /// agent's client starts it: from wherever the client runs, often with
    /// no root at all (G863).
    fn start_in(cwd: &Path, args: &[&str]) -> Self {
        Self::spawn(
            Command::new(env!("CARGO_BIN_EXE_glyph"))
                .arg("mcp")
                .arg("--all-tools")
                .args(args)
                .current_dir(cwd),
        )
    }

    fn spawn(command: &mut Command) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn `glyph mcp`");
        let stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let mut stderr = child.stderr.take().expect("stderr is piped");

        // Both pipes are drained on their own threads. A child that fills a
        // pipe buffer blocks on the write, which looks exactly like a server
        // that stopped answering.
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let collected = Arc::new(Mutex::new(String::new()));
        let sink = Arc::clone(&collected);
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text);
            if let Ok(mut slot) = sink.lock() {
                *slot = text;
            }
        });

        McpProcess {
            child,
            stdin: Some(stdin),
            lines,
            stderr: collected,
        }
    }

    /// Whatever the server has written to stderr so far, for a panic message.
    fn stderr(&self) -> String {
        match self.stderr.lock() {
            Ok(text) => text.clone(),
            Err(_) => String::from("<stderr unavailable>"),
        }
    }

    /// One message, framed as the transport frames it: one line.
    fn send(&mut self, message: &Value) {
        let line = serde_json::to_string(message).expect("serialize a message");
        assert!(
            !line.contains('\n'),
            "a message has to fit on one line: {line}"
        );
        let pipe = self.stdin.as_mut().expect("stdin is still open");
        writeln!(pipe, "{line}").expect("write to `glyph mcp`");
        pipe.flush().expect("flush to `glyph mcp`");
    }

    /// A raw line, for the cases where the point is that it is not a message.
    fn send_raw(&mut self, line: &str) {
        let pipe = self.stdin.as_mut().expect("stdin is still open");
        writeln!(pipe, "{line}").expect("write to `glyph mcp`");
        pipe.flush().expect("flush to `glyph mcp`");
    }

    /// The next line the server writes, parsed.
    fn recv(&mut self) -> Value {
        match self.lines.recv_timeout(ANSWER_BUDGET) {
            Ok(line) => serde_json::from_str(&line).unwrap_or_else(|e| {
                panic!("`glyph mcp` wrote a line that is not JSON ({e}): {line}")
            }),
            Err(RecvTimeoutError::Timeout) => panic!(
                "`glyph mcp` wrote nothing within {ANSWER_BUDGET:?}. stderr: {}",
                self.stderr()
            ),
            Err(RecvTimeoutError::Disconnected) => panic!(
                "`glyph mcp` closed stdout without answering. stderr: {}",
                self.stderr()
            ),
        }
    }

    /// Assert the server writes nothing more.
    fn expect_silence(&mut self, about: &str) {
        match self.lines.recv_timeout(SILENCE_BUDGET) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(line) => panic!("{about}: expected no further line, got {line}"),
            Err(RecvTimeoutError::Disconnected) => {
                panic!("{about}: `glyph mcp` closed stdout. stderr: {}", self.stderr())
            }
        }
    }

    /// Send a request, read its answer. The id is checked against the request's
    /// own, which is what makes the exchange ordered rather than a bag of
    /// messages that happened to come back.
    fn request(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let answer = self.recv();
        assert_eq!(answer["jsonrpc"], json!("2.0"), "{answer}");
        assert_eq!(
            answer["id"],
            json!(id),
            "the answer to `{method}` has to carry the id it was asked under: {answer}"
        );
        answer
    }

    /// A notification: no id, and by the protocol no answer.
    fn notify(&mut self, method: &str) {
        self.send(&json!({ "jsonrpc": "2.0", "method": method }));
    }

    /// The exchange a client performs before it calls anything.
    fn handshake(&mut self, id: u64) -> Value {
        let answer = self.request(
            id,
            "initialize",
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "glyph-cli-test", "version": "0" },
            }),
        );
        self.notify("notifications/initialized");
        answer
    }

    /// `tools/call`, with the tool's own JSON parsed back out of the content
    /// block a client receives it in.
    fn call_tool(&mut self, id: u64, name: &str, arguments: Value) -> Value {
        let answer = self.request(
            id,
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        );
        let text = answer["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("`{name}` returned no text content: {answer}"))
            .to_string();
        assert_eq!(
            answer["result"]["isError"],
            json!(false),
            "`{name}` failed: {text}"
        );
        serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("`{name}` answered with non-JSON text ({e}): {text}"))
    }

    /// The same call, with the tool's text handed back unparsed. Used where
    /// the assertion is about the bytes rather than about the answer.
    fn call_tool_text(&mut self, id: u64, name: &str, arguments: Value) -> String {
        let answer = self.request(
            id,
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        );
        let text = answer["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("`{name}` returned no text content: {answer}"))
            .to_string();
        assert_eq!(
            answer["result"]["isError"],
            json!(false),
            "`{name}` failed: {text}"
        );
        text
    }

    /// The call's text and whether it was a refusal, for an assertion that
    /// covers both outcomes.
    fn call_tool_outcome(&mut self, id: u64, name: &str, arguments: Value) -> (bool, String) {
        let answer = self.request(
            id,
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        );
        let text = answer["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("`{name}` returned no text content: {answer}"))
            .to_string();
        (answer["result"]["isError"] == json!(true), text)
    }

    /// Close stdin and wait. `run_stdio` returns when stdin closes, so a
    /// process that exits here is one whose read loop was still running.
    fn finish(mut self) -> i32 {
        drop(self.stdin.take());
        let status = self.child.wait().expect("wait on `glyph mcp`");
        status.code().unwrap_or(-1)
    }
}

// ---------------------------------------------------------------------------
// G197: the process surface.
// ---------------------------------------------------------------------------

#[test]
fn the_initialize_handshake_is_an_ordered_exchange_over_stdio() {
    let root = unique_tmp("handshake");
    let mut mcp = McpProcess::start(&root);

    // Write, then read. The next line is not written until this answer is in
    // hand, so what comes back is this request's answer and not a later one.
    let init = mcp.request(
        1,
        "initialize",
        json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "glyph-cli-test", "version": "0" },
        }),
    );
    assert_eq!(init["result"]["protocolVersion"], json!("2024-11-05"), "{init}");
    assert_eq!(init["result"]["serverInfo"]["name"], json!("glyph-mcp"), "{init}");
    assert_eq!(
        init["result"]["capabilities"]["tools"]["listChanged"],
        json!(false),
        "{init}"
    );

    // A notification carries no id and gets no answer. Nothing here waits for
    // one: the next request's answer arriving with the next id is the proof,
    // because a spurious answer to the notification would be ahead of it in
    // the stream.
    mcp.notify("notifications/initialized");

    let list = mcp.request(2, "tools/list", json!({}));
    let tools = list["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("no tool list: {list}"));
    let names: BTreeSet<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(
        names.contains("glyph_variants") && names.contains("glyph_diagnostics"),
        "{names:?}"
    );

    mcp.expect_silence("after the handshake and one list");
    assert_eq!(mcp.finish(), 0, "`glyph mcp` exits 0 when stdin closes");
}

/// `glyph mcp` with no flag lists the core six, and `glyph_query` reaches a
/// tool it does not list with the same bytes `--all-tools` answers directly.
#[test]
fn the_default_server_lists_the_core_six_and_reaches_the_rest_through_glyph_query() {
    let root = unique_tmp("core_listing");
    std::fs::write(root.join("broken.glyph"), "module broken\npub fn f() -> number {\n  return \"nope\"\n}\n")
        .expect("write the fixture");
    let mut core = McpProcess::start_default(&root);
    core.handshake(1);
    let list = core.request(2, "tools/list", json!({}));
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("no tool list: {list}"))
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(names, ["glyph_map", "glyph_plan", "glyph_refactor", "glyph_verify", "glyph_symbol", "glyph_query"]);
    let arguments = json!({ "path": "broken.glyph" });
    let through = core.call_tool_text(3, "glyph_query", json!({ "tool": "glyph_diagnostics", "arguments": arguments }));
    let (refused, text) = core.call_tool_outcome(4, "glyph_diagnostics", arguments.clone());
    assert!(refused && text.contains("glyph_query"), "{text}");
    assert_eq!(core.finish(), 0);

    let mut all = McpProcess::start(&root);
    all.handshake(1);
    let list = all.request(2, "tools/list", json!({}));
    assert_eq!(list["result"]["tools"].as_array().map(Vec::len), Some(18), "{list}");
    assert_eq!(all.call_tool_text(3, "glyph_diagnostics", arguments), through);
    assert_eq!(all.finish(), 0);
}

#[test]
fn initialize_carries_instructions_that_name_the_update_commands() {
    let root = unique_tmp("instructions");
    let mut mcp = McpProcess::start(&root);
    let init = mcp.handshake(1);

    // This field reaches a model's context at connect time without the model
    // choosing to read anything, which is the whole reason it exists. It is
    // also the field that is invisible to an in-process test of the
    // dispatcher's shape, so it is asserted here and only here.
    let instructions = init["result"]["instructions"]
        .as_str()
        .unwrap_or_else(|| panic!("initialize carries no `instructions` string: {init}"));
    // Short, since every session pays for it: the guide pointer, the update
    // commands, and the project root with the relative-path rule.
    assert!(
        instructions.len() <= 1_024,
        "`instructions` is {} bytes, over 1 KB: {instructions}",
        instructions.len()
    );
    for expected in [
        // The commands. `glyph --update` had been in the bootstrap for
        // releases and agents still reached for npm, because nothing put it in
        // front of them at the moment they were deciding.
        "glyph --update",
        "glyph upgrade",
        "glyph llms",
        "glyph://guide",
        "The project root is",
        "A relative path in a tool argument resolves against it",
    ] {
        assert!(
            instructions.contains(expected),
            "`instructions` never mentions `{expected}`: {instructions}"
        );
    }

    assert_eq!(mcp.finish(), 0);
}

#[test]
fn a_tools_call_over_stdio_answers_from_the_project_on_disk() {
    let root = unique_tmp("tools_call");
    let file = root.join("broken.glyph");
    // `pub`, so the reachability lint (E0112), which runs past a type error
    // since G313, has nothing to say and the list is the one error.
    std::fs::write(&file, "module broken\npub fn f() -> number {\n  return \"nope\"\n}\n")
        .expect("write the fixture");

    let mut mcp = McpProcess::start(&root);
    mcp.handshake(1);
    let answer = mcp.call_tool(2, "glyph_diagnostics", json!({ "path": file }));

    // The answer is an envelope: the diagnostics, plus what the check could
    // not read and what it did not run.
    let diagnostics = answer["diagnostics"]
        .as_array()
        .unwrap_or_else(|| panic!("`glyph_diagnostics` answered with no list: {answer}"));
    assert_eq!(diagnostics.len(), 1, "{answer}");
    assert_eq!(diagnostics[0]["code"], json!("E0204"), "{answer}");
    assert_eq!(diagnostics[0]["entity"], json!("broken::f"), "{answer}");

    mcp.expect_silence("after one tool call");
    assert_eq!(mcp.finish(), 0);
}

/// `glyph query verify` on the command line and `glyph_verify` over stdio answer
/// the same bytes, clean and broken, and the CLI's exit code follows whether
/// the answer is clean: one line when it is, `summary.clean` when not.
#[test]
fn glyph_verify_answers_the_same_on_the_command_line_and_over_mcp() {
    let root = unique_tmp("verify");
    let put = |name: &str, text: &str| std::fs::write(root.join(name), text).expect("write the fixture");
    put("prices.glyph", "module prices\n\npub fn total(a: number) -> number {\n  return a\n}\n");
    put(
        "cart.glyph",
        "module cart\n\nimport prices { total }\n\npub fn doubled(a: number) -> number {\n  let t: number = total(a)\n  return t * 2\n}\n",
    );
    let cli = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
            .args(["query", "verify"])
            .args(args)
            .current_dir(&root)
            .output()
            .expect("run `glyph query verify`");
        (out.status.code(), String::from_utf8_lossy(&out.stdout).trim_end().to_string())
    };

    let mut mcp = McpProcess::start(&root);
    mcp.handshake(1);
    let over_mcp = mcp.call_tool_text(2, "glyph_verify", json!({ "paths": ["prices.glyph"] }));
    let (code, on_cli) = cli(&["--path", "prices.glyph"]);
    assert_eq!(code, Some(0), "{on_cli}");
    assert_eq!(on_cli, over_mcp);
    assert_eq!(on_cli, r#"{"checked":2,"clean":true,"not_run":["tsc","E0104","examples"]}"#);

    // Change the export's type: the importer is refused, on both surfaces.
    put("prices.glyph", "module prices\n\npub fn total(a: number) -> string {\n  return \"${a}\"\n}\n");
    let over_mcp = mcp.call_tool_text(3, "glyph_verify", json!({ "paths": ["prices.glyph"] }));
    let (code, on_cli) = cli(&["--path", "prices.glyph"]);
    assert_eq!(code, Some(1), "{on_cli}");
    assert_eq!(on_cli, over_mcp);
    let answer: Value = serde_json::from_str(&on_cli).expect("JSON");
    assert_eq!(answer["summary"]["clean"], json!(false), "{answer}");
    assert_eq!(answer["files"][1]["path"], json!("cart.glyph"), "{answer}");

    // A refusal exits 2 with the reason on stderr.
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .args(["query", "verify", "--path", "notes.txt"])
        .current_dir(&root)
        .output()
        .expect("run `glyph query verify`");
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).starts_with("glyph query glyph_verify: "), "{out:?}");

    assert_eq!(mcp.finish(), 0);
}

#[test]
fn a_malformed_line_gets_no_answer_and_does_not_end_the_server() {
    let root = unique_tmp("malformed");
    let mut mcp = McpProcess::start(&root);
    mcp.handshake(1);

    mcp.send_raw("{ this is not json");
    mcp.send_raw("");
    mcp.send_raw("[]");

    // The transport is ordered and the server reads one line at a time, so an
    // answer to any of the three would be ahead of this one in the stream.
    // Getting id 2 first is what says they were answered with nothing.
    let list = mcp.request(2, "tools/list", json!({}));
    assert!(list["result"]["tools"].is_array(), "{list}");
    mcp.expect_silence("after three lines that are not requests");

    assert_eq!(
        mcp.finish(),
        0,
        "a line the server could not read must not end it"
    );
}

// ---------------------------------------------------------------------------
// G863: a relative path resolves against the root the server reports.
// ---------------------------------------------------------------------------

/// A workspace holding one project, `proj` (the implementation-sites fixture
/// and a union module), and an unrelated sibling directory, `sib`.
fn placement_workspace(prefix: &str) -> support::Scratch {
    let ws = unique_tmp(prefix);
    let src = ws.join("proj").join("src");
    std::fs::create_dir_all(&src).expect("create proj/src");
    std::fs::create_dir_all(ws.join("sib")).expect("create sib");
    std::fs::write(ws.join("proj/package.json"), "{ \"name\": \"p\", \"private\": true, \"glyph\": {} }\n")
        .expect("write package.json");
    std::fs::write(
        src.join("pay.glyph"),
        include_str!("../../../../tests/exact-or-absent/implementation-sites/src/pay.glyph"),
    )
    .expect("write pay.glyph");
    std::fs::write(
        src.join("shop.glyph"),
        include_str!("../../../../tests/exact-or-absent/implementation-sites/src/shop.glyph"),
    )
    .expect("write shop.glyph");
    std::fs::write(
        src.join("status.glyph"),
        "module status\n\npub type Status =\n  | Open\n  | Closed\n\npub fn label(s: Status) -> string {\n  return match s {\n    Open => \"o\",\n    Closed => \"c\",\n  }\n}\n",
    )
    .expect("write status.glyph");
    ws
}

/// One call of every tool that takes a path, each with a path relative to the
/// project root.
fn path_taking_calls() -> Vec<(&'static str, Value)> {
    vec![
        ("glyph_diagnostics", json!({ "path": "src/shop.glyph" })),
        ("glyph_hover", json!({ "path": "src/pay.glyph", "line": 11, "character": 8 })),
        ("glyph_definition", json!({ "path": "src/shop.glyph", "line": 15, "character": 2 })),
        ("glyph_references", json!({ "path": "src/pay.glyph", "name": "charge_card" })),
        ("glyph_variants", json!({ "path": "src/status.glyph", "name": "Status" })),
        ("glyph_impact", json!({ "entity": "pay::charge_card", "change": { "kind": "rename" }, "path": "src/pay.glyph" })),
        ("glyph_symbol", json!({ "entity": "pay::run", "path": "src/pay.glyph" })),
        ("glyph_symbol", json!({ "path": "src/pay.glyph", "line": 11, "character": 8 })),
        ("glyph_assignable", json!({ "path": "src/pay.glyph", "from": "number", "to": "string" })),
        ("glyph_signatures", json!({ "type": "fn(string) -> string", "path": "src/pay.glyph" })),
        ("glyph_dependencies", json!({ "entity": "shop::checkout", "path": "src/shop.glyph" })),
        ("glyph_exports", json!({ "module": "pay", "path": "src/pay.glyph" })),
        ("glyph_map", json!({ "path": "src/pay.glyph" })),
        ("glyph_verify", json!({ "paths": ["src/pay.glyph", "src/shop.glyph"] })),
        ("glyph_implementations", json!({ "entity": "pay::PaymentProcessor", "path": "src/pay.glyph" })),
        ("glyph_calls", json!({ "entity": "pay::run", "direction": "incoming", "path": "src/pay.glyph" })),
        ("glyph_plan", json!({ "entity": "status::Status", "change": "add_variant", "variant": "Pending", "path": "src/status.glyph" })),
        ("glyph_refactor", json!({ "kind": "add_variant", "entity": "status::Status", "variant": "Pending", "path": "src/status.glyph" })),
    ]
}

/// Every answer, by call, from a server started in `cwd` with `args`.
fn answers_from(cwd: &Path, args: &[&str]) -> (String, Vec<String>) {
    let mut mcp = McpProcess::start_in(cwd, args);
    let hello = mcp.handshake(1);
    let instructions = hello["result"]["instructions"].as_str().unwrap_or_default().to_string();
    let mut out = Vec::new();
    for (i, (tool, arguments)) in path_taking_calls().into_iter().enumerate() {
        let (refused, text) = mcp.call_tool_outcome(10 + i as u64, tool, arguments.clone());
        assert!(
            !refused,
            "`{tool}` {arguments} refused from {} {args:?}: {text}",
            cwd.display()
        );
        out.push(text);
    }
    assert_eq!(mcp.finish(), 0);
    (instructions, out)
}

#[test]
fn every_path_taking_tool_answers_the_same_from_the_parent_the_root_and_a_sibling() {
    let ws = placement_workspace("placement");
    let proj = ws.join("proj");
    // The tests before G863 always started the server in the project root,
    // which is the one directory where the two readings of "relative" agree.
    let (at_root, root_answers) = answers_from(&proj, &[]);
    let (at_parent, parent_answers) = answers_from(&ws, &[]);
    let (at_src, src_answers) = answers_from(&proj.join("src"), &[]);
    let (at_sibling, sibling_answers) = answers_from(&ws.join("sib"), &["--root", "../proj"]);
    let (_, positional_answers) = answers_from(&ws.join("sib"), &["../proj"]);
    let calls = path_taking_calls();
    for (i, (tool, _)) in calls.iter().enumerate() {
        assert_eq!(root_answers[i], parent_answers[i], "`{tool}` differs from the parent");
        assert_eq!(root_answers[i], src_answers[i], "`{tool}` differs from `src/`");
        assert_eq!(root_answers[i], sibling_answers[i], "`{tool}` differs from a sibling with --root");
        assert_eq!(root_answers[i], positional_answers[i], "`{tool}` differs from a sibling with ROOT");
    }
    // Each server names the root it placed, and why.
    let root = proj.display().to_string();
    for (from, text, why) in [
        ("the root", &at_root, "the directory this server started in, which holds a `package.json`"),
        ("the parent", &at_parent, "the one Glyph project"),
        ("src/", &at_src, "the nearest directory holding a `package.json`"),
        ("a sibling", &at_sibling, "the root this server was started with"),
    ] {
        assert!(
            text.contains(&format!("The project root is {root}: {why}")),
            "started from {from}, the instructions do not name the root: {text}"
        );
        assert!(text.contains("`glyph query ... --path` is relative to the shell's current directory"), "{text}");
    }
}

#[test]
fn a_server_that_cannot_place_a_relative_path_refuses_it_with_the_reason() {
    let ws = placement_workspace("unplaced");
    // A sibling with no root given: no marker at, above or below it.
    let mut mcp = McpProcess::start_in(&ws.join("sib"), &[]);
    mcp.handshake(1);
    let (refused, text) = mcp.call_tool_outcome(2, "glyph_verify", json!({ "paths": ["src/pay.glyph"] }));
    assert!(refused, "{text}");
    assert!(text.starts_with("cannot place `src/pay.glyph`"), "{text}");
    assert!(text.contains("No `package.json` with a `\"glyph\"` key is at, above or below it"), "{text}");
    assert!(text.contains("--root <project>"), "{text}");
    // An absolute path is placed by its own project.
    let abs = ws.join("proj/src/pay.glyph").display().to_string();
    let (refused, text) = mcp.call_tool_outcome(3, "glyph_verify", json!({ "paths": [abs] }));
    assert!(!refused, "{text}");
    assert_eq!(mcp.finish(), 0);

    // From the parent, the old spelling relative to where the server started
    // is refused, naming the root it resolves against.
    let mut mcp = McpProcess::start_in(&ws, &[]);
    mcp.handshake(1);
    let (refused, text) = mcp.call_tool_outcome(2, "glyph_diagnostics", json!({ "path": "proj/src/pay.glyph" }));
    assert!(refused, "{text}");
    assert!(
        text.contains(&format!("under {}, the project root", ws.join("proj").display())),
        "{text}"
    );
    assert_eq!(mcp.finish(), 0);

    // Two projects below: the starting directory stays the root, and a path
    // relative to it is placed.
    let other = ws.join("other");
    std::fs::create_dir_all(other.join("src")).unwrap();
    std::fs::write(other.join("package.json"), "{ \"glyph\": {} }\n").unwrap();
    std::fs::write(other.join("src/main.glyph"), "module main\n\npub fn one() -> int {\n  return 1\n}\n").unwrap();
    let mut mcp = McpProcess::start_in(&ws, &[]);
    let hello = mcp.handshake(1);
    let instructions = hello["result"]["instructions"].as_str().unwrap_or_default();
    assert!(instructions.contains("more than one Glyph project"), "{instructions}");
    let (refused, text) = mcp.call_tool_outcome(2, "glyph_verify", json!({ "paths": ["proj/src/pay.glyph"] }));
    assert!(!refused, "{text}");
    let (refused, text) = mcp.call_tool_outcome(3, "glyph_verify", json!({ "paths": ["src/pay.glyph"] }));
    assert!(refused, "{text}");
    assert!(text.contains("more than one Glyph project"), "{text}");
    assert_eq!(mcp.finish(), 0);
}

#[test]
fn glyph_query_paths_stay_relative_to_the_shell() {
    let ws = placement_workspace("query_cwd");
    // From the parent, the command line reads `proj/src/pay.glyph`, the path
    // from the shell's directory, as it always has.
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .args(["query", "verify", "--path", "proj/src/pay.glyph"])
        .current_dir(&ws)
        .output()
        .expect("run glyph query");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

// ---------------------------------------------------------------------------
// G196: the repair loop.
// ---------------------------------------------------------------------------

/// The project the loop runs over, and the only place its names exist.
///
/// Everything below is private on purpose. The tests are handed paths and
/// counts and nothing else: they cannot spell the union, the module it is
/// declared in, or the variant being added, because those strings are not in
/// scope. Every one of them a test uses has to have come out of an answer.
/// They also carry a per-run suffix, so a hard-coded one is wrong rather than
/// merely dishonest.
mod fixture {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    /// Names for one run of one test.
    struct Names {
        /// The tagged union.
        union: String,
        /// The variant the agent adds.
        variant: String,
        /// The module the union is declared in.
        home: String,
        /// The modules that match on it. The last one holds a catch-all.
        callers: Vec<String>,
    }

    fn names() -> Names {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let tag = format!("{}x{n}", std::process::id());
        Names {
            union: format!("Signal{tag}"),
            variant: format!("Quiesced{tag}"),
            home: format!("signal{tag}"),
            callers: vec![
                format!("render{tag}"),
                format!("ledger{tag}"),
                format!("audit{tag}"),
            ],
        }
    }

    pub struct Project {
        /// The project root. `glyph mcp` is started on it.
        pub root: super::support::Scratch,
        /// The directory `glyph check` runs over.
        pub src: PathBuf,
        /// The file the agent edits, and the only path a test starts with.
        pub edited: PathBuf,
        /// How many match sites the project has over the union.
        pub sites: usize,
        /// How many of them the compiler reports once the variant is added.
        /// The rest are why the query exists.
        pub diagnosed: usize,
        names: Names,
    }

    fn put(path: &Path, text: &str) {
        std::fs::write(path, text).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
    }

    /// A union, two modules that match on it exhaustively, and one that ends
    /// its match with a catch-all. The catch-all site keeps compiling when a
    /// variant is added, so no diagnostic will ever name it.
    pub fn write(root: super::support::Scratch) -> Project {
        let names = names();
        let src = root.join("src");
        std::fs::create_dir_all(&src).expect("create src");

        let edited = src.join(format!("{}.glyph", names.home));
        put(
            &edited,
            &format!(
                "module {home}\n\npub type {union} =\n  | Accepted\n  | Rejected\n",
                home = names.home,
                union = names.union,
            ),
        );

        let last = names.callers.len() - 1;
        for (i, caller) in names.callers.iter().enumerate() {
            let tail = if i == last {
                "    else => 9,\n".to_string()
            } else {
                format!("    {}.Rejected => 2,\n", names.home)
            };
            put(
                &src.join(format!("{caller}.glyph")),
                &format!(
                    "module {caller}\n\nimport {home}\n\npub fn probe(s: {home}.{union}) -> number {{\n  \
                     return match s {{\n    {home}.Accepted => 1,\n{tail}  }}\n}}\n",
                    home = names.home,
                    union = names.union,
                ),
            );
        }

        Project {
            root,
            src,
            edited,
            sites: names.callers.len(),
            diagnosed: last,
            names,
        }
    }

    /// The agent's edit: one more variant on the union. The declaration is the
    /// last thing in its file, so the new line goes on the end.
    pub fn add_the_variant(project: &Project) {
        let text = std::fs::read_to_string(&project.edited).expect("read the union's file");
        put(
            &project.edited,
            &format!("{text}  | {}\n", project.names.variant),
        );
    }
}

/// One string field of an answer, with the whole answer in the panic when it
/// is not there. Every value a loop test carries from one hop to the next goes
/// through this, so "it came out of the previous answer" is visible at the
/// call site rather than promised in a comment.
fn field<'a>(answer: &'a Value, path: &[&str]) -> &'a str {
    let mut cursor = answer;
    for key in path {
        cursor = &cursor[*key];
    }
    cursor
        .as_str()
        .unwrap_or_else(|| panic!("no string at `{}`: {answer}", path.join(".")))
}

/// `glyph check --json` over `src`, as an exit code and a parsed report.
///
/// `--no-tsc` keeps the check to the Glyph stages, which is what "the compiler
/// accepts this program" means here, and `--no-test` keeps it off node; the
/// fixture declares no examples, so it removes no check.
/// Each diagnostic with its `next` taken out, and the `next` values in order.
fn split_next(list: Vec<Value>) -> (Vec<Value>, Vec<Value>) {
    let mut nexts = Vec::new();
    let rest = list
        .into_iter()
        .map(|mut d| {
            let next = d.as_object_mut().and_then(|o| o.remove("next")).unwrap_or(Value::Null);
            nexts.push(next);
            d
        })
        .collect();
    (rest, nexts)
}

/// Whether two `next` values name one query: the same tool, the same phrase,
/// and the same arguments once each `path` is resolved against the directory
/// its surface spells paths from. `None` when a path does not resolve.
fn same_query(a: &Value, a_base: &Path, b: &Value, b_base: &Path) -> Option<bool> {
    if a.is_null() || b.is_null() {
        return Some(a.is_null() && b.is_null());
    }
    let resolve = |v: &Value, base: &Path| -> Option<Value> {
        let mut args = v["arguments"].clone();
        if let Some(path) = args.get("path").and_then(|p| p.as_str()) {
            let joined = base.join(path);
            let real = std::fs::canonicalize(joined).ok()?;
            args["path"] = Value::String(real.to_string_lossy().into_owned());
        }
        Some(args)
    };
    Some(
        a["tool"] == b["tool"]
            && a["lists"] == b["lists"]
            && resolve(a, a_base)? == resolve(b, b_base)?,
    )
}

fn check_json(src: &Path) -> (i32, Value) {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .arg("check")
        .arg(src)
        .arg("--no-tsc")
        .arg("--no-test")
        .arg("--json")
        .output()
        .expect("spawn `glyph check`");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let report = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("`glyph check --json` wrote non-JSON ({e}): {stdout}{stderr}"));
    (out.status.code().unwrap_or(-1), report)
}

/// Insert one arm for `variant` at every site in `sites`, and nowhere else.
///
/// The files and the lines are the answer's `path` and `line`; the arm is
/// spelled from the union's own module. This function is given no other way to
/// find a match site, which is the point: it edits what the query named.
/// Returns the files it touched.
fn repair(root: &Path, sites: &[Value], union_home: &str, variant: &str) -> BTreeSet<PathBuf> {
    let mut by_file: BTreeMap<PathBuf, Vec<usize>> = BTreeMap::new();
    for site in sites {
        let path = root.join(field(site, &["path"]));
        let line = site["line"]
            .as_u64()
            .unwrap_or_else(|| panic!("a site with no line: {site}")) as usize;
        by_file.entry(path).or_default().push(line);
    }
    for (path, lines) in &mut by_file {
        // Latest line first: an insertion moves every line below it.
        lines.sort_unstable();
        lines.reverse();
        let text = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let mut out: Vec<String> = text.lines().map(str::to_string).collect();
        for &line in lines.iter() {
            // A site's `line` is its scrutinee's, which is the line the match
            // opens on, so the new arm goes directly after it.
            out.insert(line + 1, format!("    {union_home}.{variant} => 0,"));
        }
        std::fs::write(path, format!("{}\n", out.join("\n")))
            .unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
    }
    by_file.into_keys().collect()
}

/// The union a batch of diagnostics is about, and the variant they say is
/// missing, read as fields and cross-checked across the batch so that taking
/// them off the first diagnostic is not a choice about which one to believe.
struct FromTheDiagnostics {
    name: String,
    home: String,
    declaration: String,
    variant: String,
    entities: BTreeSet<String>,
}

fn read_the_diagnostics(report: &Value, expected: usize) -> FromTheDiagnostics {
    let diagnostics = report["diagnostics"]
        .as_array()
        .unwrap_or_else(|| panic!("no diagnostics array: {report}"));
    assert_eq!(
        diagnostics.len(),
        expected,
        "the sites the compiler reports: {report}"
    );

    let first = &diagnostics[0];
    let read = FromTheDiagnostics {
        name: field(first, &["union", "name"]).to_string(),
        home: field(first, &["union", "module"]).to_string(),
        declaration: field(first, &["union", "declaration"]).to_string(),
        variant: first["missing_variants"][0]
            .as_str()
            .unwrap_or_else(|| panic!("no missing variant: {first}"))
            .to_string(),
        entities: diagnostics
            .iter()
            .map(|d| field(d, &["entity"]).to_string())
            .collect(),
    };

    for d in diagnostics {
        assert_eq!(d["code"], json!("E0200"), "{d}");
        assert_eq!(field(d, &["union", "name"]), read.name, "{d}");
        assert_eq!(field(d, &["union", "declaration"]), read.declaration, "{d}");
        assert_eq!(
            d["missing_variants"],
            json!([read.variant.as_str()]),
            "every diagnostic in the batch names the same one missing variant: {d}"
        );
    }
    assert_eq!(
        read.entities.len(),
        expected,
        "each diagnostic sits in a declaration of its own: {report}"
    );
    read
}

#[test]
fn the_repair_loop_closes_with_every_hop_fed_from_the_previous_answer() {
    let project = fixture::write(unique_tmp("repair_loop"));

    // The tree is green before the edit, so what follows is caused by it.
    let (code, clean) = check_json(&project.src);
    assert_eq!(code, 0, "the fixture starts green: {clean}");

    // Hop 1. The agent edits.
    fixture::add_the_variant(&project);

    // Hop 2. `glyph check` turns the edit into diagnostics.
    let (code, broken) = check_json(&project.src);
    assert_eq!(code, 1, "the edit has to break the build: {broken}");
    let told = read_the_diagnostics(&broken, project.diagnosed);

    // Hop 3. The query, addressed with the union's own name out of the
    // diagnostic. The path is the file the agent itself edited, which is the
    // one thing in this call the agent already had.
    let mut mcp = McpProcess::start(&project.root);
    mcp.handshake(1);
    let answer = mcp.call_tool(
        2,
        "glyph_variants",
        json!({ "path": project.edited, "name": told.name }),
    );

    // The two surfaces are about the same declaration, each saying so in a
    // field rather than in a sentence.
    assert_eq!(
        field(&answer, &["type", "declaration"]),
        told.declaration,
        "{answer}"
    );
    // A variant carries its payload and the syntax that constructs one, so the
    // repair the agent writes next is a form the compiler accepts rather than
    // a bare name it has to guess an argument list for.
    let missing = answer["type"]["variants"]
        .as_array()
        .unwrap_or_else(|| panic!("no variant list: {answer}"))
        .iter()
        .find(|v| v["name"] == json!(told.variant.as_str()));
    let missing = missing.unwrap_or_else(|| {
        panic!(
            "the union the query answered about has to hold the variant the \
             diagnostic says is missing: {answer}"
        )
    });
    assert_eq!(
        missing["construct"],
        json!(told.variant.as_str()),
        "a payload-free variant is constructed by its own name: {answer}"
    );

    // Hop 4. The sites. This is where the query earns its place: it names
    // every site, and the compiler named only the ones that stopped compiling.
    let sites = answer["sites"]
        .as_array()
        .unwrap_or_else(|| panic!("no sites: {answer}"))
        .clone();
    assert_eq!(sites.len(), project.sites, "{answer}");

    let by_query: BTreeSet<String> = sites
        .iter()
        .map(|s| field(s, &["declaration"]).to_string())
        .collect();
    assert!(
        by_query.is_superset(&told.entities),
        "every site the compiler reported has to be one the query names.\n\
         compiler: {:?}\nquery: {by_query:?}",
        told.entities
    );
    let only_the_query: Vec<&String> = by_query.difference(&told.entities).collect();
    assert_eq!(
        only_the_query.len(),
        project.sites - project.diagnosed,
        "the query has to name a site no diagnostic did: {by_query:?} against {:?}",
        told.entities
    );
    for extra in &only_the_query {
        let site = sites
            .iter()
            .find(|s| field(s, &["declaration"]) == extra.as_str())
            .expect("the site is in the list it came from");
        assert_eq!(
            site["state"],
            json!("has_catch_all"),
            "the site the compiler never mentions is the one whose catch-all \
             silently takes the new variant: {site}"
        );
    }

    // Hop 5. The fix, at the sites the query named and nowhere else.
    let touched = repair(&project.root, &sites, &told.home, &told.variant);
    let named: BTreeSet<PathBuf> = sites
        .iter()
        .map(|s| project.root.join(field(s, &["path"])))
        .collect();
    assert_eq!(touched, named, "the edit went where the answer pointed");

    // Hop 6. Green.
    let (code, fixed) = check_json(&project.src);
    assert_eq!(code, 0, "the loop has to close: {fixed}");
    assert_eq!(fixed["ok"], json!(true), "{fixed}");
    assert_eq!(fixed["errors"], json!(0), "{fixed}");

    assert_eq!(mcp.finish(), 0);
}

#[test]
fn repairing_only_what_the_compiler_reported_leaves_the_absorbing_site_behind() {
    let project = fixture::write(unique_tmp("repair_partial"));
    fixture::add_the_variant(&project);

    let (code, broken) = check_json(&project.src);
    assert_eq!(code, 1, "{broken}");
    let told = read_the_diagnostics(&broken, project.diagnosed);

    let mut mcp = McpProcess::start(&project.root);
    mcp.handshake(1);
    let answer = mcp.call_tool(
        2,
        "glyph_variants",
        json!({ "path": project.edited, "name": told.name }),
    );
    let sites = answer["sites"]
        .as_array()
        .unwrap_or_else(|| panic!("no sites: {answer}"))
        .clone();

    // An agent that fixes what it was told about, and nothing else. The subset
    // is picked by matching the query's `declaration` against the diagnostic's
    // `entity`: the same identity, spelled the same way on both surfaces.
    let reported: Vec<Value> = sites
        .iter()
        .filter(|s| told.entities.contains(field(s, &["declaration"])))
        .cloned()
        .collect();
    assert_eq!(reported.len(), project.diagnosed, "{answer}");
    repair(&project.root, &reported, &told.home, &told.variant);

    let (code, green) = check_json(&project.src);
    assert_eq!(
        code, 0,
        "fixing every diagnostic gives a green tree, which is the problem: {green}"
    );
    assert_eq!(green["errors"], json!(0), "{green}");

    // Green, and one site still has no arm for the new variant. Nothing in the
    // build says so; the query does.
    let after = mcp.call_tool(
        3,
        "glyph_variants",
        json!({ "path": project.edited, "name": told.name }),
    );
    let unhandled: Vec<&Value> = after["sites"]
        .as_array()
        .unwrap_or_else(|| panic!("no sites: {after}"))
        .iter()
        .filter(|s| {
            !s["arms"]
                .as_array()
                .map(|arms| arms.iter().any(|a| a["variant"] == json!(told.variant.as_str())))
                .unwrap_or(false)
        })
        .collect();
    assert_eq!(
        unhandled.len(),
        project.sites - project.diagnosed,
        "a green tree with a site that names no arm for the new variant: {after}"
    );
    for site in &unhandled {
        assert_eq!(site["state"], json!("has_catch_all"), "{site}");
    }

    assert_eq!(mcp.finish(), 0);
}

/// Everything an agent needs to ask `glyph_impact` about a parameter type
/// change, and nothing it could use to fake the answer. The three callers are
/// three different kinds of site: one passes a string literal, one passes a
/// value of a type declared in another module whose chain of names ends at a
/// primitive, and one reads the function as a value without applying it.
///
/// The middle one used to pass an imported *union*, which was the checker's
/// gap the cell reported (G201 read only a declaration of the calling
/// module). G215 closed it, so an imported union against a `string` is E0211
/// with no edit at all and this fixture would not start green. What is left
/// undetermined is the shape the imported rule declines: a declaration whose
/// chain of second names ends at a primitive rather than at a union or a
/// record. `an_imported_union_call_site_is_where_e0211_lands` covers the
/// pairing that moved.
mod signature_fixture {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    pub struct Project {
        pub root: super::support::Scratch,
        pub src: PathBuf,
        /// The file declaring the function, and the one the agent edits.
        pub edited: PathBuf,
        /// The `module::name` of the function.
        pub entity: String,
        /// The caller passing a primitive.
        pub literal_caller: String,
        /// The caller passing a value of an imported alias of a primitive,
        /// which is the imported shape the checker still compares by nothing.
        pub imported_caller: String,
        /// The module reading the function as a value.
        pub value_reader: String,
    }

    fn put(path: &Path, text: &str) {
        std::fs::write(path, text).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
    }

    pub fn write(root: super::support::Scratch) -> Project {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let tag = format!("{}s{n}", std::process::id());
        let home = format!("lib{tag}");
        let cells = format!("cells{tag}");
        let (literal, imported, reader) =
            (format!("lit{tag}"), format!("imp{tag}"), format!("rd{tag}"));
        let src = root.join("src");
        std::fs::create_dir_all(&src).expect("create src");
        put(
            &root.join("package.json"),
            "{ \"name\": \"signature\", \"glyph\": { \"src\": \"src\" } }",
        );
        let edited = src.join(format!("{home}.glyph"));
        // The body does not read the parameter, so the edit under test (the
        // parameter's type) breaks nothing inside the declaration itself.
        put(
            &edited,
            &format!("module {home}\n\npub fn label(s: string) -> number {{\n  return 1\n}}\n"),
        );
        put(
            &src.join(format!("{cells}.glyph")),
            // An `extern_ts` body: the checker has no declaration to compare
            // it by. A primitive alias would not do since G315, which reads
            // `pub type Cell = string` as the `string` and compares it.
            &format!("module {cells}\n\npub type Cell = extern_ts(\"string\")\n"),
        );
        put(
            &src.join(format!("{literal}.glyph")),
            &format!(
                "module {literal}\n\nimport {home} {{ label }}\n\n\
                 pub fn probe() -> number {{\n  return label(\"x\")\n}}\n"
            ),
        );
        put(
            &src.join(format!("{imported}.glyph")),
            &format!(
                "module {imported}\n\nimport {home} {{ label }}\nimport {cells} {{ Cell }}\n\n\
                 pub fn probe(c: Cell) -> number {{\n  return label(c)\n}}\n"
            ),
        );
        put(
            &src.join(format!("{reader}.glyph")),
            &format!(
                "module {reader}\n\nimport {home} {{ label }}\n\n\
                 pub const sizer: fn(string) -> number = label\n"
            ),
        );
        Project {
            root,
            src,
            edited,
            entity: format!("{home}::label"),
            literal_caller: format!("{literal}::probe"),
            imported_caller: format!("{imported}::probe"),
            value_reader: format!("{reader}::sizer"),
        }
    }

    /// The agent's edit: the parameter's type, and only that.
    pub fn change_the_parameter_type(project: &Project) {
        let text = std::fs::read_to_string(&project.edited).expect("read the function's file");
        assert!(text.contains("(s: string)"), "{text}");
        put(&project.edited, &text.replace("(s: string)", "(s: number)"));
    }
}

/// An agent about to change a parameter's type asks what breaks, over the real
/// protocol, and gets a different verdict for each kind of site, each with the
/// reason. Then it makes the edit and the compiler confirms the verdicts: the
/// site called WILL_FAIL is the one E0211 lands on, the site called
/// UNDETERMINED is the one the compiler says nothing about, and the value read
/// is decided at the slot the checker compared it in (G531): its `const`
/// annotation, where the edit is E0204.
#[test]
fn a_signature_type_change_gets_one_verdict_per_kind_of_site() {
    let project = signature_fixture::write(unique_tmp("signature_type"));
    let (code, clean) = check_json(&project.src);
    assert_eq!(code, 0, "the fixture starts green: {clean}");

    let mut mcp = McpProcess::start(&project.root);
    mcp.handshake(1);
    let answer = mcp.call_tool(
        2,
        "glyph_impact",
        json!({ "entity": project.entity, "change": { "kind": "change_signature_type" } }),
    );
    assert_eq!(field(&answer, &["entity"]), project.entity, "{answer}");

    let by_entity: BTreeMap<String, &Value> = answer["impact"]
        .as_array()
        .unwrap_or_else(|| panic!("no `impact` in {answer}"))
        .iter()
        .filter_map(|e| e["entity"].as_str().map(|n| (n.to_string(), e)))
        .collect();
    let verdict_of = |name: &str| -> &Value {
        by_entity
            .get(name)
            .unwrap_or_else(|| panic!("no entry for `{name}` in {answer}"))
    };
    let literal = verdict_of(&project.literal_caller);
    let imported = verdict_of(&project.imported_caller);
    let reader = verdict_of(&project.value_reader);

    assert_eq!(literal["verdict"], json!("WILL_FAIL"), "{literal}");
    assert_eq!(literal["diagnostic"], json!("E0211"), "{literal}");
    assert_eq!(imported["verdict"], json!("UNDETERMINED"), "{imported}");
    assert_eq!(reader["verdict"], json!("WILL_FAIL"), "{reader}");
    assert_eq!(reader["diagnostic"], json!("E0204"), "{reader}");
    assert_eq!(reader["slot"]["kind"], json!("const_annotation"), "{reader}");
    assert_eq!(reader["parameters"][0]["verdict"], json!("WILL_FAIL"), "{reader}");
    let position = field(&reader["parameters"][0], &["because"]);
    assert!(position.contains("E0204") && !position.contains("E0211"), "{position}");
    for entry in [literal, imported, reader] {
        assert!(
            field(entry, &["because"]).len() > 20,
            "a verdict with no reason: {entry}"
        );
    }
    // The undetermined site says which shape the chain of names ends at,
    // since that is the whole reason the checker compares it by nothing.
    assert!(
        field(imported, &["because"]).contains("`extern_ts`"),
        "the shape the imported chain ends at is unnamed: {imported}"
    );
    // The three are different claims, and the answer says which is which in
    // a field, not in prose an agent would have to parse: the two decided
    // sites differ in the code the checker raises at each.
    let seen: BTreeSet<(&str, &str)> = [literal, imported, reader]
        .iter()
        .map(|e| (e["verdict"].as_str().unwrap_or(""), e["diagnostic"].as_str().unwrap_or("")))
        .collect();
    assert_eq!(seen.len(), 3, "{answer}");

    // The edit, then the compiler's own word on it.
    signature_fixture::change_the_parameter_type(&project);
    let (code, broken) = check_json(&project.src);
    assert_eq!(code, 1, "the edit has to break the build: {broken}");
    let diagnostics = broken["diagnostics"]
        .as_array()
        .unwrap_or_else(|| panic!("no diagnostics: {broken}"));
    let reported: BTreeSet<(String, String)> = diagnostics
        .iter()
        .filter_map(|d| {
            Some((
                d["entity"].as_str()?.to_string(),
                d["code"].as_str()?.to_string(),
            ))
        })
        .collect();
    assert!(
        reported.contains(&(project.literal_caller.clone(), "E0211".to_string())),
        "the WILL_FAIL site has to be where E0211 lands: {broken}"
    );
    assert!(
        !reported.iter().any(|(e, _)| e == &project.imported_caller),
        "UNDETERMINED means the compiler says nothing here, and it said something: {broken}"
    );
    // The value read's WILL_FAIL is the checker's: it compares the value with
    // the type its `const` declares (G491), and the edited `label` no longer
    // fits it.
    assert!(
        reported.contains(&(project.value_reader.clone(), "E0204".to_string())),
        "the value read is compared with its declared function type (G491): {broken}"
    );

    assert_eq!(mcp.finish(), 0);
}

/// One module with a union, an empty record, and a caller of each. The two
/// callers pass the same string literal; what differs is what the checker
/// compares it against.
mod declared_signature_fixture {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    pub struct Project {
        pub root: super::support::Scratch,
        pub src: PathBuf,
        /// The one file, which the agent edits.
        pub edited: PathBuf,
        /// `module::tag`, whose `string` parameter is replaced by the union.
        pub tag: String,
        /// `module::fill`, whose parameter is the empty record.
        pub fill: String,
        /// The caller passing a `string` to `tag`.
        pub tag_caller: String,
        /// The caller passing a `string` to `fill`.
        pub fill_caller: String,
    }

    fn put(path: &Path, text: &str) {
        std::fs::write(path, text).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
    }

    pub fn write(root: super::support::Scratch) -> Project {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let shop = format!("shop{}d{n}", std::process::id());
        let src = root.join("src");
        std::fs::create_dir_all(&src).expect("create src");
        put(
            &root.join("package.json"),
            "{ \"name\": \"declared\", \"glyph\": { \"src\": \"src\" } }",
        );
        let edited = src.join(format!("{shop}.glyph"));
        // Neither body reads its parameter, so the edit under test breaks
        // nothing inside the declaration it is made in.
        put(
            &edited,
            &format!(
                "module {shop}\n\n\
                 pub type Kind =\n  | Retail\n  | Wholesale\n\n\
                 pub type Blank = {{ }}\n\n\
                 pub fn tag(s: string) -> number {{\n  return 1\n}}\n\n\
                 pub fn fill(b: Blank) -> number {{\n  return 1\n}}\n\n\
                 pub fn tagged(s: string) -> number {{\n  return tag(s)\n}}\n\n\
                 pub fn filled(s: string) -> number {{\n  return fill(s)\n}}\n"
            ),
        );
        Project {
            root,
            src,
            edited,
            tag: format!("{shop}::tag"),
            fill: format!("{shop}::fill"),
            tag_caller: format!("{shop}::tagged"),
            fill_caller: format!("{shop}::filled"),
        }
    }

    /// The agent's edit: `tag`'s parameter becomes the module's own union.
    pub fn replace_the_parameter_with_the_union(project: &Project) {
        let text = std::fs::read_to_string(&project.edited).expect("read the module");
        assert!(text.contains("tag(s: string)"), "{text}");
        put(&project.edited, &text.replace("tag(s: string)", "tag(s: Kind)"));
    }
}

/// A `WILL_FAIL` under `change_signature_type` names the classes of
/// replacement the checker compares the argument against, and the checker has
/// to agree with each class it names. For a string literal the answer names a
/// replacement primitive and a replacement union or record declared in the
/// calling module with at least one field; the agent replaces `string` with
/// the module's union, and E0211 lands on the site the answer called
/// `WILL_FAIL`. The same literal against the empty record `type Blank = { }`
/// is `UNDETERMINED`, with the reason, and the compiler says nothing there
/// before or after.
///
/// The pairing itself (a primitive argument against a declared union
/// parameter) is asked over the protocol after the edit, on the site the
/// compiler has just diagnosed, since no green program holds that pairing.
#[test]
fn a_signature_type_change_to_a_declared_type_is_confirmed_by_the_checker() {
    let project = declared_signature_fixture::write(unique_tmp("declared_signature_type"));
    let (code, clean) = check_json(&project.src);
    assert_eq!(code, 0, "the fixture starts green: {clean}");

    let mut mcp = McpProcess::start(&project.root);
    mcp.handshake(1);
    let entry_for = |answer: &Value, caller: &str| -> Value {
        answer["impact"]
            .as_array()
            .unwrap_or_else(|| panic!("no `impact` in {answer}"))
            .iter()
            .find(|e| e["entity"] == caller && e["relation"] == "CALLS")
            .cloned()
            .unwrap_or_else(|| panic!("no CALLS entry for `{caller}` in {answer}"))
    };

    let tag = mcp.call_tool(
        2,
        "glyph_impact",
        json!({ "entity": project.tag, "change": { "kind": "change_signature_type" } }),
    );
    let tagged = entry_for(&tag, &project.tag_caller);
    assert_eq!(tagged["verdict"], json!("WILL_FAIL"), "{tagged}");
    assert_eq!(tagged["diagnostic"], json!("E0211"), "{tagged}");
    let because = field(&tagged, &["because"]);
    assert!(
        because.contains("replacement primitive") && because.contains("at least one field"),
        "the classes the argument is compared against are unnamed: {tagged}"
    );

    let fill = mcp.call_tool(
        3,
        "glyph_impact",
        json!({ "entity": project.fill, "change": { "kind": "change_signature_type" } }),
    );
    let filled = entry_for(&fill, &project.fill_caller);
    assert_eq!(filled["verdict"], json!("UNDETERMINED"), "{filled}");
    assert!(filled["diagnostic"].is_null(), "{filled}");
    assert!(
        field(&filled, &["because"]).contains("no fields"),
        "the exclusion is unnamed: {filled}"
    );

    // The edit, in the class the verdict named, then the compiler's own word.
    declared_signature_fixture::replace_the_parameter_with_the_union(&project);
    let (code, broken) = check_json(&project.src);
    assert_eq!(code, 1, "the edit has to break the build: {broken}");
    let reported: BTreeSet<(String, String)> = broken["diagnostics"]
        .as_array()
        .unwrap_or_else(|| panic!("no diagnostics: {broken}"))
        .iter()
        .filter_map(|d| {
            Some((
                d["entity"].as_str()?.to_string(),
                d["code"].as_str()?.to_string(),
            ))
        })
        .collect();
    assert!(
        reported.contains(&(project.tag_caller.clone(), "E0211".to_string())),
        "the WILL_FAIL site has to be where E0211 lands: {broken}"
    );
    assert!(
        !reported.iter().any(|(e, _)| e == &project.fill_caller),
        "UNDETERMINED means the compiler says nothing here, and it said something: {broken}"
    );

    // The site is now a primitive argument against a declared union parameter,
    // and the answer for that pairing is the diagnostic the compiler just gave.
    let after = mcp.call_tool(
        4,
        "glyph_impact",
        json!({ "entity": project.tag, "change": { "kind": "change_signature_type" } }),
    );
    let tagged = entry_for(&after, &project.tag_caller);
    assert_eq!(tagged["verdict"], json!("WILL_FAIL"), "{tagged}");
    assert_eq!(tagged["diagnostic"], json!("E0211"), "{tagged}");
    assert!(
        field(&tagged, &["because"]).contains("union"),
        "the shape the checker read is unnamed: {tagged}"
    );

    assert_eq!(mcp.finish(), 0);
}

/// A union declared in one module, a function taking it in a second, and a
/// caller in a third: the call site the imported-declaration rule decides.
mod imported_signature_fixture {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    pub struct Project {
        pub root: super::support::Scratch,
        pub src: PathBuf,
        /// The module declaring the function, and the one the agent edits.
        pub edited: PathBuf,
        /// `module::label`, whose parameter is an imported union.
        pub entity: String,
        /// The caller passing a value of that same imported union.
        pub caller: String,
    }

    fn put(path: &Path, text: &str) {
        std::fs::write(path, text).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
    }

    pub fn write(root: super::support::Scratch) -> Project {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let tag = format!("{}i{n}", std::process::id());
        let (cells, home, caller) =
            (format!("c{tag}"), format!("l{tag}"), format!("p{tag}"));
        let src = root.join("src");
        std::fs::create_dir_all(&src).expect("create src");
        put(
            &root.join("package.json"),
            "{ \"name\": \"imported\", \"glyph\": { \"src\": \"src\" } }",
        );
        // Two unions, so the edit under test replaces the parameter's type
        // with another declaration of the same module rather than removing
        // the type the caller passes.
        put(
            &src.join(format!("{cells}.glyph")),
            &format!(
                "module {cells}\n\npub type Cell =\n  | Text\n  | Blank\n\n\
                 pub type Other =\n  | Red\n  | Green\n"
            ),
        );
        let edited = src.join(format!("{home}.glyph"));
        // The body does not read the parameter, so the edit breaks nothing
        // inside the declaration it is made in.
        put(
            &edited,
            &format!(
                "module {home}\n\nimport {cells} {{ Cell }}\n\n\
                 pub fn label(c: Cell) -> number {{\n  return 1\n}}\n"
            ),
        );
        put(
            &src.join(format!("{caller}.glyph")),
            &format!(
                "module {caller}\n\nimport {home} {{ label }}\nimport {cells} {{ Cell }}\n\n\
                 pub fn probe(c: Cell) -> number {{\n  return label(c)\n}}\n"
            ),
        );
        Project {
            root,
            src,
            edited,
            entity: format!("{home}::label"),
            caller: format!("{caller}::probe"),
        }
    }

    /// The agent's edit: the parameter takes the other union of the same
    /// module, which is a different declaration from the one the caller passes.
    pub fn replace_the_parameter_with_the_other_union(project: &Project) {
        let text = std::fs::read_to_string(&project.edited).expect("read the module");
        assert!(text.contains("{ Cell }") && text.contains("(c: Cell)"), "{text}");
        put(
            &project.edited,
            &text.replace("{ Cell }", "{ Other }").replace("(c: Cell)", "(c: Other)"),
        );
    }
}

/// A call site passing a value of an imported union is `WILL_FAIL`, and the
/// compiler's own diagnostic is what says so.
///
/// This is the cell G215 moved. The rule deciding a declared type against
/// another read only a declaration of the calling module, so every
/// cross-module site came back `UNDETERMINED` and an agent was told to look at
/// `tsc`. The checker reads the declaration through the module's exports now,
/// following its chain of second names to the end, so the answer here is a
/// verdict; the test makes the edit in the class the verdict names and E0211
/// lands on exactly the site that was called `WILL_FAIL`.
#[test]
fn an_imported_union_call_site_is_where_e0211_lands() {
    let project = imported_signature_fixture::write(unique_tmp("imported_signature_type"));
    let (code, clean) = check_json(&project.src);
    assert_eq!(code, 0, "the fixture starts green: {clean}");

    let mut mcp = McpProcess::start(&project.root);
    mcp.handshake(1);
    let answer = mcp.call_tool(
        2,
        "glyph_impact",
        json!({ "entity": project.entity, "change": { "kind": "change_signature_type" } }),
    );
    let entry = answer["impact"]
        .as_array()
        .unwrap_or_else(|| panic!("no `impact` in {answer}"))
        .iter()
        .find(|e| e["entity"] == project.caller.as_str() && e["relation"] == "CALLS")
        .cloned()
        .unwrap_or_else(|| panic!("no CALLS entry for `{}` in {answer}", project.caller));
    assert_eq!(entry["verdict"], json!("WILL_FAIL"), "{entry}");
    assert_eq!(entry["diagnostic"], json!("E0211"), "{entry}");
    let because = field(&entry, &["because"]);
    assert!(
        because.contains("another module") && because.contains("G226"),
        "the cross-module rule the verdict rests on is unnamed: {entry}"
    );

    // The edit, in the class the verdict named, then the compiler's own word.
    imported_signature_fixture::replace_the_parameter_with_the_other_union(&project);
    let (code, broken) = check_json(&project.src);
    assert_eq!(code, 1, "the edit has to break the build: {broken}");
    let reported: BTreeSet<(String, String)> = broken["diagnostics"]
        .as_array()
        .unwrap_or_else(|| panic!("no diagnostics: {broken}"))
        .iter()
        .filter_map(|d| {
            Some((
                d["entity"].as_str()?.to_string(),
                d["code"].as_str()?.to_string(),
            ))
        })
        .collect();
    assert!(
        reported.contains(&(project.caller.clone(), "E0211".to_string())),
        "the WILL_FAIL site has to be where E0211 lands: {broken}"
    );

    assert_eq!(mcp.finish(), 0);
}

// ---------------------------------------------------------------------------
// G219: the two surfaces are one shape.
// ---------------------------------------------------------------------------

/// One project per case, each drawing a diagnostic from a different stage, and
/// for each one the two agent-facing surfaces are asked the same question.
///
/// This is the gate on the type being shared rather than merely similar. The
/// `glyph_diagnostics` answer used to be assembled inside the MCP server from
/// four of the eleven fields, with `help` glued onto `message`, and it ran the
/// single-file front end, so a diagnostic that needed the declaring module was
/// absent from it entirely. Both are the kind of drift a test that only asked
/// "did it report E0200" would let back in, so this compares the serialized
/// JSON: same keys, same values, same order, per diagnostic.
///
/// The comparison is confined to the queried file, because `glyph check`
/// reports the whole project and the tool answers about one module.
#[test]
fn one_diagnostic_has_one_shape_on_both_surfaces() {
    struct Case {
        /// The subdirectory, which is also the project root for its files.
        dir: &'static str,
        /// What the case is here to draw, asserted so a fixture that stops
        /// producing it fails instead of comparing two empty lists.
        code: &'static str,
        main: &'static str,
        orders: Option<&'static str>,
    }

    const ORDERS_UNION: &str =
        "module orders\npub type OrderStatus =\n  | Pending\n  | Paid\n  | Cancelled\n";
    const ORDERS_RECORD: &str = "module orders\npub type Order = {\n  id: string,\n  total: number,\n}\n";
    const ORDERS_OPAQUE: &str = "module orders\npub type Handle = extern_ts(\"{ fd: number }\")\n\
                                 pub type Order = {\n  id: string,\n  handle: Handle,\n}\n";

    let cases = [
        // typecheck, across a module boundary, with `union` and
        // `missing_variants` on the diagnostic.
        Case {
            dir: "exhaustive",
            code: "E0200",
            main: "module main\nimport orders { OrderStatus, Pending, Paid, Cancelled }\n\n\
                   pub fn describe(s: OrderStatus) -> string {\n  return match s {\n    Pending => \"p\",\n  }\n}\n",
            orders: Some(ORDERS_UNION),
        },
        // typecheck, across a module boundary, about no union.
        Case {
            dir: "field",
            code: "E0210",
            main: "module main\nimport orders { Order }\n\n\
                   pub fn total_of(o: Order) -> number {\n  return o.totl\n}\n",
            orders: Some(ORDERS_RECORD),
        },
        // import, which is a different stage tag from the resolve one.
        Case {
            dir: "export",
            code: "E0105",
            main: "module main\nimport orders { Nope }\n\n\
                   pub fn f() -> number {\n  return 1\n}\n",
            orders: Some(ORDERS_RECORD),
        },
        // The advisory tier: a warning, which the tool has to carry with the
        // severity the CLI gives it rather than as an error.
        Case {
            dir: "lint",
            code: "E0106",
            main: "module main\nimport orders { Order }\n\n\
                   pub fn f() -> number {\n  return 1\n}\n",
            orders: Some(ORDERS_RECORD),
        },
        // emit: a refusal the checker does not make.
        Case {
            dir: "emit",
            code: "E0305",
            main: "module main\npub type U =\n  | A\n  | B\n\n\
                   pub fn f(u: U) -> number {\n  return match u {\n    A => 1,\n    A => 2,\n    B => 3,\n  }\n}\n",
            orders: None,
        },
        // emit, across a module boundary: the record's verdict is its own
        // module's, so the refusal reaches the importer on both surfaces
        // (G210), through a named import and through a namespace alike.
        Case {
            dir: "emit_imported",
            code: "E0304",
            main: "module main\nimport orders { Order }\n\n\
                   pub fn take(v: unknown) -> bool {\n  return match Order.parse(v) {\n    Ok(_) => true,\n    Err(_) => false,\n  }\n}\n",
            orders: Some(ORDERS_OPAQUE),
        },
        Case {
            dir: "emit_namespace",
            code: "E0304",
            main: "module main\nimport orders\n\n\
                   pub fn take(v: unknown) -> bool {\n  return match orders.Order.parse(v) {\n    Ok(_) => true,\n    Err(_) => false,\n  }\n}\n",
            orders: Some(ORDERS_OPAQUE),
        },
        // parse: no AST, so no entity, and nothing after it runs.
        Case {
            dir: "parse",
            code: "E0002",
            main: "module main\npub fn f(\n",
            orders: None,
        },
    ];

    let root = unique_tmp("one_shape");
    for case in &cases {
        let src = root.join(case.dir);
        std::fs::create_dir_all(&src).expect("create case dir");
        std::fs::write(src.join("main.glyph"), case.main).expect("write main.glyph");
        if let Some(orders) = case.orders {
            std::fs::write(src.join("orders.glyph"), orders).expect("write orders.glyph");
        }
    }

    let mut mcp = McpProcess::start(&root);
    mcp.handshake(0);

    for (i, case) in cases.iter().enumerate() {
        let src = root.join(case.dir);
        let (_, report) = check_json(&src);
        // `glyph check` answers for the whole project; the tool answers for
        // one module. `file` is the module's path under the root both surfaces
        // count identities from, which both spell the same way because both
        // derive it from the module half they already agree on (G180, G220).
        let from_cli: Vec<Value> = report["diagnostics"]
            .as_array()
            .unwrap_or_else(|| panic!("no diagnostics from `glyph check`: {report}"))
            .iter()
            .filter(|d| d["file"] == json!("main.glyph"))
            .cloned()
            .collect();

        let answer = mcp.call_tool(
            (i + 1) as u64,
            "glyph_diagnostics",
            json!({ "path": format!("{}/main.glyph", case.dir) }),
        );
        let from_tool = answer["diagnostics"]
            .as_array()
            .unwrap_or_else(|| panic!("no `diagnostics` in the tool's answer: {answer}"))
            .clone();

        let codes: Vec<&str> = from_cli.iter().filter_map(|d| d["code"].as_str()).collect();
        assert!(
            codes.contains(&case.code),
            "the `{}` fixture no longer draws {}: {report}",
            case.dir,
            case.code,
        );
        // `next` names files, and each surface spells a path its own way: the
        // CLI as it was given the project, the tool relative to its root. So
        // it is taken out of the comparison below and compared on its own,
        // with every `path` argument resolved to the file it names.
        let (from_cli, cli_next) = split_next(from_cli);
        let (from_tool, tool_next) = split_next(from_tool);
        assert_eq!(cli_next.len(), tool_next.len(), "`{}`: the two lists differ in length", case.dir);
        for (c, t) in cli_next.iter().zip(&tool_next) {
            assert_eq!(
                same_query(c, &src, t, &root),
                Some(true),
                "`{}`: the two surfaces name different next queries:\n{c}\n{t}",
                case.dir,
            );
        }
        if matches!(case.code, "E0200" | "E0210" | "E0105") {
            assert!(
                cli_next.iter().any(|n| !n.is_null()),
                "`{}`: {} names no next query: {report}",
                case.dir,
                case.code,
            );
        }
        assert_eq!(
            Value::Array(from_cli),
            Value::Array(from_tool),
            "`{}`: `glyph check --json` and `glyph_diagnostics` disagree about the \
             diagnostics of one file",
            case.dir,
        );

        // And on the root those `file` strings are spelled under. Each surface
        // names it in its own spelling, the tool's relative to the server root
        // and the CLI's relative to where it was invoked, so they are compared
        // as directories. A `file` with no root beside it is a relative path
        // with nothing to join it to, which is what `check --json` used to
        // hand an agent.
        let cli_root = report["project_root"]
            .as_str()
            .unwrap_or_else(|| panic!("`glyph check --json` carries no `project_root`: {report}"));
        let tool_root = answer["project_root"]
            .as_str()
            .unwrap_or_else(|| panic!("`glyph_diagnostics` carries no `project_root`: {answer}"));
        let canon = |p: PathBuf| p.canonicalize().unwrap_or(p);
        assert_eq!(
            canon(PathBuf::from(cli_root)),
            canon(root.join(tool_root)),
            "`{}`: the two surfaces name different roots for one file ({cli_root} against \
             {tool_root})",
            case.dir,
        );
        assert!(
            canon(PathBuf::from(cli_root)).join("main.glyph").exists(),
            "`{}`: `project_root` joined to `file` has to open",
            case.dir,
        );
    }

    assert_eq!(mcp.finish(), 0);
}

// ---------------------------------------------------------------------------
// G221: the same compiler from the command line.
// ---------------------------------------------------------------------------

/// Run `glyph query ...` and hand back its exit code, stdout and stderr.
fn glyph_query(root: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .arg("query")
        .arg("--root")
        .arg(root)
        .args(args)
        .output()
        .expect("run `glyph query`");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// A `glyph query` verb answers the bytes its MCP tool answers.
///
/// The point of the verb is that an agent with no MCP client has the same
/// compiler, and "the same" is only worth anything if it is checked against
/// the tool rather than against a fixture. So both surfaces are asked the same
/// question in the same project and the answers are compared as text: a verb
/// that reformatted, reordered or summarized would pass a parsed comparison
/// and fail this one.
#[test]
fn a_query_verb_answers_what_its_mcp_tool_answers() {
    let root = unique_tmp("query_verb");
    std::fs::write(
        root.join("package.json"),
        "{\"name\":\"q\",\"private\":true,\"glyph\":{}}",
    )
    .expect("write the manifest");
    std::fs::write(
        root.join("orders.glyph"),
        "module orders\n\npub type Order = { id: string }\n\n\
         pub fn label(o: Order) -> string {\n  return o.id\n}\n",
    )
    .expect("write the fixture");

    let mut mcp = McpProcess::start(&root);
    mcp.handshake(1);
    let symbol = mcp.call_tool_text(2, "glyph_symbol", json!({ "entity": "orders::Order" }));
    let assignable = mcp.call_tool_text(
        3,
        "glyph_assignable",
        json!({ "path": "orders.glyph", "from": "Nullable<int>", "to": "int" }),
    );
    assert_eq!(mcp.finish(), 0);

    let (code, stdout, stderr) =
        glyph_query(&root, &["symbol", "--entity", "orders::Order"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(
        stdout.trim_end_matches('\n'),
        symbol,
        "`glyph query symbol` and `glyph_symbol` answered differently"
    );

    let (code, stdout, stderr) = glyph_query(
        &root,
        &[
            "assignable",
            "--path",
            "orders.glyph",
            "--from",
            "Nullable<int>",
            "--to",
            "int",
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(
        stdout.trim_end_matches('\n'),
        assignable,
        "`glyph query assignable` and `glyph_assignable` answered differently"
    );
    let answer: Value = serde_json::from_str(&stdout).expect("the verb prints JSON");
    assert_eq!(answer["verdict"], json!("WILL_FAIL"), "{answer}");
}

/// The two verbs 0.1.122 added answer what their tools answer, byte for byte.
///
/// Held apart from the case above only because each verb's arguments differ;
/// the property is the same one, and it is the whole reason the verbs exist.
#[test]
fn the_dependency_and_export_verbs_answer_what_their_tools_answer() {
    let root = unique_tmp("query_verb_g221");
    std::fs::write(
        root.join("package.json"),
        "{\"name\":\"q\",\"private\":true,\"glyph\":{}}",
    )
    .expect("write the manifest");
    std::fs::write(
        root.join("orders.glyph"),
        "module orders\n\npub type Order = { id: string }\n\n\
         pub fn create(id: string) -> Order {\n  return { id: id }\n}\n",
    )
    .expect("write orders");
    std::fs::write(
        root.join("checkout.glyph"),
        "module checkout\n\nimport orders { Order, create }\n\n\
         pub fn open_order(id: string) -> Order {\n  return create(id)\n}\n",
    )
    .expect("write checkout");

    let mut mcp = McpProcess::start(&root);
    mcp.handshake(1);
    let dependencies = mcp.call_tool_text(
        2,
        "glyph_dependencies",
        json!({ "entity": "checkout::open_order" }),
    );
    let exports = mcp.call_tool_text(3, "glyph_exports", json!({ "module": "orders" }));
    assert_eq!(mcp.finish(), 0);

    let (code, stdout, stderr) =
        glyph_query(&root, &["dependencies", "--entity", "checkout::open_order"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(
        stdout.trim_end_matches('\n'),
        dependencies,
        "`glyph query dependencies` and `glyph_dependencies` answered differently"
    );
    let answer: Value = serde_json::from_str(&stdout).expect("the verb prints JSON");
    assert_eq!(
        answer["relations"]["CALLS"]["edges"][0]["to"],
        json!("orders::create"),
        "{answer}"
    );

    let (code, stdout, stderr) = glyph_query(&root, &["exports", "--module", "orders"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(
        stdout.trim_end_matches('\n'),
        exports,
        "`glyph query exports` and `glyph_exports` answered differently"
    );
    let answer: Value = serde_json::from_str(&stdout).expect("the verb prints JSON");
    let names: Vec<&str> = answer["exports"]
        .as_array()
        .unwrap_or_else(|| panic!("{answer}"))
        .iter()
        .map(|e| e["name"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(names, ["Order", "create"], "{answer}");

    // A module the project does not hold is a refusal on stderr with an exit
    // code, not an empty list on stdout.
    let (code, stdout, stderr) = glyph_query(&root, &["exports", "--module", "nowhere"]);
    assert_eq!(code, 2, "stdout: {stdout}");
    assert!(stdout.is_empty(), "a refusal wrote to stdout: {stdout}");
    assert!(stderr.contains("no file of this project is module"), "{stderr}");
}

/// A `glyph_assignable` spelling naming something that is not a type exits 2
/// with the reason, the way the `module::name` form already did.
///
/// The two forms disagreed: `orders::Pending` was refused as a variant while
/// `Pending`, the same declaration reached through the importing file's own
/// scope, was answered UNDETERMINED. A guarantee that depends on which
/// spelling reached the declaration is not a guarantee, and the namespace-import
/// case shipped the checker's not-yet-inferred placeholder inside the verdict.
#[test]
fn an_assignable_spelling_that_is_not_a_type_exits_two() {
    let root = unique_tmp("assignable_non_type");
    std::fs::write(
        root.join("orders.glyph"),
        "module orders\n\npub type Status =\n  | Pending\n  | Paid\n\n\
         pub type Order = { id: string }\n\n\
         pub fn create(id: string) -> Order {\n  return { id: id }\n}\n",
    )
    .expect("write orders");
    std::fs::write(
        root.join("main.glyph"),
        "module main\n\nimport orders\nimport orders { Order, Status, Pending, create }\n\n\
         pub fn go(o: Order, s: Status) -> string {\n  return o.id\n}\n",
    )
    .expect("write main");

    for (from, want) in [
        ("orders", "namespace import of module `orders`"),
        ("create", "a function, imported from `orders`"),
        ("Pending", "a variant, imported from `orders`"),
    ] {
        let (code, stdout, stderr) = glyph_query(
            &root,
            &["assignable", "--path", "main.glyph", "--from", from, "--to", "string"],
        );
        assert_eq!(code, 2, "`{from}` was answered: {stdout}{stderr}");
        assert!(stdout.is_empty(), "a refusal wrote to stdout: {stdout}");
        assert!(stderr.contains(want), "`{from}`: {stderr}");
        assert!(stderr.contains("not to a type"), "`{from}`: {stderr}");
    }

    // A type still answers through the same verb.
    let (code, stdout, stderr) = glyph_query(
        &root,
        &["assignable", "--path", "main.glyph", "--from", "Order", "--to", "string"],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let answer: Value = serde_json::from_str(&stdout).expect("the verb prints JSON");
    assert_ne!(answer["from"]["read_as"], json!("?"), "{answer}");
}

/// A tool refusal is an exit code and a reason on stderr, not a JSON body a
/// caller has to inspect to find out the question was not answered.
#[test]
fn a_refused_query_exits_two_with_the_reason_on_stderr() {
    let root = unique_tmp("query_refusal");
    std::fs::write(
        root.join("orders.glyph"),
        "module orders\n\npub type Order = { id: string }\n",
    )
    .expect("write the fixture");

    let (code, stdout, stderr) = glyph_query(&root, &["symbol", "--entity", "orders::Nope"]);
    assert_eq!(code, 2, "stdout: {stdout} stderr: {stderr}");
    assert!(stdout.is_empty(), "a refusal wrote to stdout: {stdout}");
    assert!(
        stderr.contains("declares no top-level name"),
        "the refusal carries no reason: {stderr}"
    );
}

/// Record 196 section 10 from the command line: `--change change_behavior`
/// exits 0 with the caller walk, `--depth 1` says the answer is cut, and a
/// type entity exits 2 with the kinds it takes on stderr.
#[test]
fn change_behavior_from_the_command_line() {
    let root = unique_tmp("change_behavior");
    std::fs::write(
        root.join("package.json"),
        "{\"name\":\"q\",\"private\":true,\"glyph\":{}}",
    )
    .expect("write the manifest");
    std::fs::write(
        root.join("main.glyph"),
        "module main\n\n\
         @example normalize(\"  Hi \") == \"hi\"\n\
         pub fn normalize(s: string) -> string {\n  return s.trim().toLowerCase()\n}\n\n\
         pub fn shout(s: string) -> string {\n  return normalize(s).toUpperCase()\n}\n\n\
         pub fn greet(s: string) -> string {\n  return \"Hello \" + shout(s)\n}\n\n\
         pub type Mode =\n  | Loud\n  | Quiet\n",
    )
    .expect("write the fixture");

    let (code, stdout, stderr) = glyph_query(
        &root,
        &["impact", "--entity", "main::normalize", "--change", "change_behavior"],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let answer: Value = serde_json::from_str(&stdout).expect("JSON on stdout");
    let hops: Vec<(String, u64)> = answer["impact"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["entity"].as_str().unwrap().to_string(), e["hop"].as_u64().unwrap()))
        .collect();
    assert_eq!(
        hops,
        vec![("main::shout".to_string(), 1), ("main::greet".to_string(), 2)],
        "{answer}"
    );
    assert_eq!(answer["complete"], true, "{answer}");
    assert_eq!(answer["uncovered"], json!(["main::shout", "main::greet"]), "{answer}");

    let (code, stdout, stderr) = glyph_query(
        &root,
        &[
            "impact",
            "--entity",
            "main::normalize",
            "--change",
            "change_behavior",
            "--depth",
            "1",
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let cut: Value = serde_json::from_str(&stdout).expect("JSON on stdout");
    assert_eq!(cut["complete"], false, "{cut}");
    assert_eq!(cut["impact"].as_array().unwrap().len(), 1, "{cut}");

    let (code, _, stderr) = glyph_query(
        &root,
        &["impact", "--entity", "main::Mode", "--change", "change_behavior"],
    );
    assert_eq!(code, 2, "stderr: {stderr}");
    assert!(
        stderr.contains(
            "`change_behavior` is about what a function or component does; `main::Mode` is a \
             type, whose change kinds are `rename`, `remove`, `add_variant`, `remove_variant`"
        ),
        "{stderr}"
    );
}

/// Every `next:` line `glyph check` prints is a command that runs as written
/// from the directory the check ran in, and its `--json` twin is the same
/// command. Five codes are drawn: E0105, E0103, E0210, E0211 and E0200, and a
/// `let` annotation's E0204, which names none.
#[test]
fn every_next_line_runs_as_written() {
    let root = unique_tmp("next_lines");
    let app = root.join("app");
    std::fs::create_dir_all(&app).expect("create app");
    std::fs::write(
        app.join("shapes.glyph"),
        "module shapes\n\npub type Shape =\n  | Circle(number)\n  | Square(number)\n\n\
         pub fn area(s: Shape) -> number {\n  return match s {\n    Circle(r) => r * r,\n  }\n}\n",
    )
    .expect("write shapes");
    std::fs::write(
        app.join("main.glyph"),
        "module main\n\nimport shapes { Shape, area, Circle }\nimport shapes { nope }\n\n\
         type User = {\n  name: string,\n}\n\n\
         fn show(u: User) -> string {\n  return u.nmae\n}\n\n\
         pub fn main() -> number {\n  let a = area(5)\n  let b: string = area(Circle(1))\n  let c = missing(1)\n  return 0\n}\n",
    )
    .expect("write main");
    let check = |json: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_glyph"));
        cmd.current_dir(&root).args(["check", "app", "--no-tsc", "--no-test"]);
        if json {
            cmd.arg("--json");
        }
        let out = cmd.output().expect("spawn `glyph check`");
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    };
    let text = check(false);
    let lines: Vec<String> = text
        .lines()
        .filter_map(|l| l.split("next: `").nth(1))
        .filter_map(|rest| rest.split('`').next())
        .map(str::to_string)
        .collect();
    assert_eq!(lines.len(), 5, "five diagnostics name a next query:\n{text}");
    for (verb, line) in ["exports", "symbols", "symbol", "impact", "variants"].iter().zip(&lines) {
        assert!(line.starts_with(&format!("glyph query {verb} ")), "{line}");
    }
    for line in &lines {
        let words: Vec<&str> = line.split(' ').skip(1).collect();
        let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
            .current_dir(&root)
            .args(&words)
            .output()
            .expect("spawn the next query");
        assert!(
            out.status.success(),
            "`{line}` did not run: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let report: Value = serde_json::from_str(&check(true)).expect("--json is JSON");
    let from_json: Vec<String> = report["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter_map(|d| d["next"]["command"].as_str().map(str::to_string))
        .collect();
    assert_eq!(from_json, lines, "the terminal and `--json` name different queries");
}

/// The guide over MCP is the guide `glyph llms` prints: `glyph://guide` is
/// the core guide byte for byte, and a topic URI is `glyph llms --topic` for
/// the same topic, both read from the running binaries.
#[test]
fn the_guide_resource_is_what_glyph_llms_prints() {
    let llms = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
            .arg("llms")
            .args(args)
            .output()
            .expect("spawn `glyph llms`");
        assert!(out.status.success(), "glyph llms {args:?} failed");
        String::from_utf8(out.stdout).expect("utf-8")
    };
    let root = unique_tmp("guide_resource");
    let mut mcp = McpProcess::start(&root);
    mcp.handshake(0);
    for (id, uri, args) in [(1, "glyph://guide", vec![]), (2, "glyph://guide/match", vec!["--topic", "match"])] {
        let answer = mcp.request(id, "resources/read", json!({ "uri": uri }));
        let text = answer["result"]["contents"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("`{uri}` answered no text: {answer}"));
        assert_eq!(text, llms(&args), "`{uri}` and `glyph llms {args:?}` differ");
    }
}
