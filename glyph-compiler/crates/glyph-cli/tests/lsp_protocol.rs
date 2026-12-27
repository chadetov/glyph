//! The language server answered over its own protocol.
//!
//! These tests speak LSP framing to `glyph lsp` the way an editor does:
//! `initialize` with the project as `rootUri`, `initialized`, `didOpen`, then
//! the request. Reaching the server through its wire is the point. The
//! analysis functions underneath are tested in `glyph-lsp`, and a fault in
//! what sits between them and the editor (the overlay, the cross-module
//! lookup, the position mapping) is invisible there.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

use serde_json::{json, Value};

/// A running `glyph lsp` and the messages it has sent.
struct Lsp {
    child: Child,
    stdin: ChildStdin,
    inbox: Receiver<Value>,
    next_id: u64,
    /// The server's answer to `initialize`.
    init: Value,
}

impl Lsp {
    /// Start a server and initialize it on `root`.
    fn start(root: &Path) -> Lsp {
        let mut child = Command::new(env!("CARGO_BIN_EXE_glyph"))
            .arg("lsp")
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn glyph lsp");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        let (tx, inbox) = channel();
        std::thread::spawn(move || {
            let mut r = BufReader::new(stdout);
            loop {
                let mut length = 0usize;
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.strip_prefix("Content-Length: ") {
                        length = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0u8; length];
                if r.read_exact(&mut body).is_err() {
                    return;
                }
                if let Ok(message) = serde_json::from_slice(&body) {
                    if tx.send(message).is_err() {
                        return;
                    }
                }
            }
        });
        let mut lsp = Lsp { child, stdin, inbox, next_id: 0, init: Value::Null };
        let root_uri = uri(root);
        lsp.init = lsp.request(
            "initialize",
            json!({ "processId": null, "rootUri": root_uri, "capabilities": {} }),
        );
        lsp.notify("initialized", json!({}));
        lsp
    }

    fn send(&mut self, message: &Value) {
        let body = message.to_string();
        write!(self.stdin, "Content-Length: {}\r\n\r\n{body}", body.len()).expect("write");
        self.stdin.flush().expect("flush");
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    /// Send a request and return its `result`, skipping the notifications
    /// (diagnostics, logs) the server sends in between.
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        loop {
            // A freshly built binary can sit in the macOS launch scan for a
            // minute before it reads anything, so the wait is generous.
            let message = self
                .inbox
                .recv_timeout(Duration::from_secs(180))
                .unwrap_or_else(|_| panic!("no answer to {method}"));
            if message.get("id") == Some(&json!(id)) && message.get("method").is_none() {
                assert!(message.get("error").is_none(), "{method}: {message}");
                return message["result"].clone();
            }
        }
    }

    fn open(&mut self, file: &Path) {
        let text = std::fs::read_to_string(file).expect("read the opened file");
        self.notify(
            "textDocument/didOpen",
            json!({ "textDocument": {
                "uri": uri(file), "languageId": "glyph", "version": 1, "text": text,
            } }),
        );
    }
}

/// One `publishDiagnostics`: the version it carried and the diagnostics.
type Publish = (Option<i64>, Vec<Value>);

/// How long the server has to stay silent before a test takes the last
/// publish as final. Several times the server's 300 ms emitter debounce, so a
/// pending emitter run has landed by then even on a loaded machine.
const QUIET: Duration = Duration::from_secs(3);

/// A `publishDiagnostics` for `want`, or `None` for any other message.
fn as_publish(message: &Value, want: &str) -> Option<Publish> {
    (message.get("method") == Some(&json!("textDocument/publishDiagnostics"))
        && message["params"]["uri"] == json!(want))
    .then(|| {
        (
            message["params"]["version"].as_i64(),
            message["params"]["diagnostics"].as_array().cloned().unwrap_or_default(),
        )
    })
}

impl Lsp {
    /// The next `publishDiagnostics` for `file`, skipping everything else the
    /// server sends.
    fn next_publish(&mut self, file: &Path) -> Publish {
        let want = uri(file);
        loop {
            let message = self
                .inbox
                .recv_timeout(Duration::from_secs(180))
                .unwrap_or_else(|_| panic!("no diagnostics published for {want}"));
            if let Some(p) = as_publish(&message, &want) {
                return p;
            }
        }
    }

    /// The diagnostics of the next publish for `file`.
    fn diagnostics_for(&mut self, file: &Path) -> Vec<Value> {
        self.next_publish(file).1
    }

    /// Every publish for `file` until the server has been silent for
    /// [`QUIET`], in arrival order. At least one is required.
    fn publishes_until_quiet(&mut self, file: &Path) -> Vec<Publish> {
        let want = uri(file);
        let mut out = vec![self.next_publish(file)];
        while let Ok(message) = self.inbox.recv_timeout(QUIET) {
            if let Some(p) = as_publish(&message, &want) {
                out.push(p);
            }
        }
        out
    }

    /// Replace `file`'s buffer with `text` at `version`, as a keystroke does.
    fn change(&mut self, file: &Path, version: i64, text: &str) {
        self.notify(
            "textDocument/didChange",
            json!({
                "textDocument": { "uri": uri(file), "version": version },
                "contentChanges": [{ "text": text }],
            }),
        );
    }

    fn save(&mut self, file: &Path) {
        self.notify("textDocument/didSave", json!({ "textDocument": { "uri": uri(file) } }));
    }
}

/// The codes in one publish's diagnostics.
fn codes_of(diagnostics: &[Value]) -> Vec<String> {
    diagnostics
        .iter()
        .map(|d| d["code"].as_str().unwrap_or_default().to_string())
        .collect()
}

impl Drop for Lsp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn uri(path: &Path) -> String {
    format!("file://{}", path.display())
}

/// A uniquely named, canonical temp directory. Canonical because the server
/// answers with the path it resolved, and `/tmp` is a symlink on macOS.
fn tmp_dir(prefix: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "glyph_lsp_protocol_{prefix}_{}_{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir.canonicalize().expect("canonical temp dir")
}

const UI: &str = "module ui\n\npub type Props = { label: string, }\n\n\
    pub component Button(props: Props) {\n  return <button>{props.label}</button>\n}\n";

/// The three ways `main` can bring in `ui`, each with the qualifier its uses
/// are written with: none for the named import.
const SPELLINGS: [(&str, &str); 3] = [
    ("import ui { Button, Props }", ""),
    ("import ui", "ui."),
    ("import ui as u", "u."),
];

fn main_under(import: &str, ns: &str) -> String {
    format!(
        "module main\n\n{import}\n\npub fn pick(p: {ns}Props) -> string {{\n  \
         let _b = {ns}Button\n  return p.label\n}}\n\npub component App() {{\n  \
         return <div>\n    <{ns}Button label=\"go\" />\n    \
         <{ns}Button label=\"again\">twice</{ns}Button>\n  </div>\n}}\n"
    )
}

/// Each site as (what it is, a substring of its line, the name, which
/// occurrence of the name on that line).
const SITES: [(&str, &str, &str, usize); 5] = [
    ("type position", "pub fn pick", "Props", 0),
    ("value position", "let _b =", "Button", 0),
    ("a self-closing element", "label=\"go\"", "Button", 0),
    ("an opening tag", "label=\"again\"", "Button", 0),
    ("a closing tag", "label=\"again\"", "Button", 1),
];

fn site_in(text: &str, needle: &str, name: &str, nth: usize) -> (usize, usize) {
    let (line, l) = text
        .lines()
        .enumerate()
        .find(|(_, l)| l.contains(needle))
        .unwrap_or_else(|| panic!("no line holds {needle}"));
    let (character, _) = l
        .match_indices(name)
        .nth(nth)
        .unwrap_or_else(|| panic!("no {name} #{nth} on {l}"));
    (line, character)
}

/// `(definition, hover)` at every site, one row per spelling, named first.
/// A definition is the target's file name and range, so three projects in
/// three directories can be compared.
fn answers_by_spelling() -> Vec<Vec<(Value, Value)>> {
    SPELLINGS
        .iter()
        .map(|(import, ns)| {
            let dir = tmp_dir("spelling");
            std::fs::write(dir.join("ui.glyph"), UI).expect("write ui");
            let main = main_under(import, ns);
            let main_path = dir.join("main.glyph");
            std::fs::write(&main_path, &main).expect("write main");
            let mut lsp = Lsp::start(&dir);
            lsp.open(&main_path);
            let row = SITES
                .iter()
                .map(|(_, needle, name, nth)| {
                    let (line, character) = site_in(&main, needle, name, *nth);
                    let at = json!({
                        "textDocument": { "uri": uri(&main_path) },
                        "position": { "line": line, "character": character },
                    });
                    let def = lsp.request("textDocument/definition", at.clone());
                    let def = match def.get("uri").and_then(Value::as_str) {
                        Some(u) => json!({
                            "file": u.rsplit('/').next(),
                            "range": def["range"],
                        }),
                        None => def,
                    };
                    let hover = lsp.request("textDocument/hover", at);
                    (def, hover["contents"]["value"].clone())
                })
                .collect();
            drop(lsp);
            let _ = std::fs::remove_dir_all(&dir);
            row
        })
        .collect()
}

/// G249, over the protocol. Go-to-definition on `Button` in `ui.Button`,
/// `<ui.Button>` and `</ui.Button>`, and on `Props` in `ui.Props`, lands on
/// the declaration in `ui.glyph`, at the range the named import's
/// definition lands on. Hover on the same segment answers what the named
/// import's hover answers. Before the fix the value and element positions
/// answered `null`, and the type position jumped to the `import` line.
#[test]
fn definition_and_hover_on_a_member_are_the_named_imports_answer() {
    let answers = answers_by_spelling();
    for ((what, ..), (def, hover)) in SITES.iter().zip(&answers[0]) {
        assert_eq!(def["file"], "ui.glyph", "{what}: {def}");
        assert!(def["range"].is_object(), "{what}: {def}");
        assert!(hover.as_str().is_some_and(|s| !s.is_empty()), "{what}: {hover}");
    }
    for (row, (import, _)) in answers.iter().zip(SPELLINGS).skip(1) {
        for ((what, ..), (got, want)) in SITES.iter().zip(row.iter().zip(&answers[0])) {
            assert_eq!(got, want, "{what} under `{import}`");
        }
    }
}

/// The union and three consumers for the rename round trip, one per import
/// spelling: `Done(d)` under a named import, `q.Done(d)` under an alias and
/// `st.Done(d)` under a namespace import.
const RENAME_FILES: [(&str, &str); 4] = [
    ("st.glyph", "module st\n\npub type St =\n  | Open\n  | Done({ n: int })\n"),
    (
        "b.glyph",
        "module b\n\nimport st { St, Open, Done }\n\npub fn label(s: St) -> int {\n  \
         return match s {\n    Open => 0,\n    Done(d) => d.n,\n  }\n}\n",
    ),
    (
        "c.glyph",
        "module c\n\nimport st as q\n\npub fn label(s: q.St) -> int {\n  \
         return match s {\n    q.Open => 0,\n    q.Done(d) => d.n,\n  }\n}\n",
    ),
    (
        "d.glyph",
        "module d\n\nimport st\n\npub fn label(s: st.St) -> int {\n  \
         return match s {\n    st.Open => 0,\n    st.Done(d) => d.n,\n  }\n}\n\n\
         pub fn make() -> st.St {\n  return st.Done({ n: 1 })\n}\n",
    ),
];

/// Byte offset of an LSP `(line, character)` in `text`. The fixtures are ASCII.
fn offset_of(text: &str, position: &Value) -> usize {
    let line = position["line"].as_u64().expect("line") as usize;
    let character = position["character"].as_u64().expect("character") as usize;
    text.split_inclusive('\n').take(line).map(str::len).sum::<usize>() + character
}

/// `glyph query variants` over the union in `dir`, as each site's arms.
fn variant_arms(dir: &Path) -> Vec<(String, Vec<String>)> {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .args(["query", "variants", "--path", "st.glyph", "--name", "St"])
        .output()
        .expect("run glyph query variants");
    let answer: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|_| panic!("variants: {}", String::from_utf8_lossy(&out.stderr)));
    let mut sites: Vec<(String, Vec<String>)> = answer["sites"]
        .as_array()
        .expect("sites")
        .iter()
        .map(|s| {
            let arms = s["arms"]
                .as_array()
                .expect("arms")
                .iter()
                .map(|a| a["variant"].as_str().expect("variant").to_string())
                .collect();
            (s["path"].as_str().expect("path").to_string(), arms)
        })
        .collect();
    sites.sort();
    sites
}

/// G809, over the protocol. Renaming a variant rewrites the variant's name at
/// every arm that names it, under every import spelling, and nothing else.
/// On 0.1.238 the rename overwrote the whole `Done(d)` in `b`, deleting the
/// binding, and left the arms in `c` and `d` naming the old variant. After
/// applying the edits the project checks clean and `glyph_variants` sees the
/// same three sites with the new name.
#[test]
fn renaming_a_variant_rewrites_every_arm_at_the_name() {
    let names: Vec<&str> = RENAME_FILES.iter().map(|(n, _)| *n).collect();
    let (dir, mut lsp) = gate_project_open("rename_arms", &RENAME_FILES, &names);
    let before = variant_arms(&dir);
    assert_eq!(before.len(), 3, "{before:?}");
    let st = dir.join("st.glyph");
    let answer = lsp.request(
        "textDocument/rename",
        json!({
            "textDocument": { "uri": uri(&st) },
            "position": { "line": 4, "character": 5 },
            "newName": "Finished",
        }),
    );
    drop(lsp);
    let changes = answer["changes"].as_object().expect("a workspace edit");
    let mut per_file = 0;
    for (name, text) in RENAME_FILES {
        let path = dir.join(name);
        let Some(edits) = changes.get(&uri(&path)) else {
            panic!("no edit in {name}: {answer}");
        };
        let mut spans: Vec<(usize, usize)> = edits
            .as_array()
            .expect("edits")
            .iter()
            .map(|e| (offset_of(text, &e["range"]["start"]), offset_of(text, &e["range"]["end"])))
            .collect();
        spans.sort_unstable();
        for &(s, e) in &spans {
            assert_eq!(&text[s..e], "Done", "{name}: an edit covers more than the name");
        }
        let mut out = text.to_string();
        for &(s, e) in spans.iter().rev() {
            out.replace_range(s..e, "Finished");
        }
        assert!(!out.contains("Done"), "{name} still names the old variant:\n{out}");
        std::fs::write(&path, out).expect("apply the edits");
        per_file += 1;
    }
    assert_eq!(per_file, 4);
    let check = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(&dir)
        .args(["check", "--no-tsc", "."])
        .output()
        .expect("run glyph check");
    assert!(
        check.status.success(),
        "the renamed project does not check:\n{}{}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
    let after = variant_arms(&dir);
    let renamed: Vec<(String, Vec<String>)> = before
        .into_iter()
        .map(|(p, arms)| {
            let arms = arms.into_iter().map(|a| if a == "Done" { "Finished".to_string() } else { a }).collect();
            (p, arms)
        })
        .collect();
    assert_eq!(after, renamed);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `glyph check --json --no-tsc` over `dir`: each diagnostic in `main.glyph`
/// as its code, severity and zero-based start, which is what an editor shows.
fn check_codes(dir: &Path) -> Vec<(String, String, u64, u64)> {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .arg("check")
        .arg(dir)
        .arg("--no-tsc")
        .arg("--no-test")
        .arg("--json")
        .output()
        .expect("spawn `glyph check`");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let report: Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("`glyph check --json` wrote non-JSON ({e}): {stdout}"));
    report["diagnostics"]
        .as_array()
        .unwrap_or_else(|| panic!("no diagnostics: {report}"))
        .iter()
        .filter(|d| d["file"] == json!("main.glyph"))
        .map(|d| {
            (
                d["code"].as_str().unwrap_or_default().to_string(),
                d["severity"].as_str().unwrap_or_default().to_string(),
                d["range"]["start"]["line"].as_u64().unwrap_or(0) - 1,
                d["range"]["start"]["col"].as_u64().unwrap_or(0) - 1,
            )
        })
        .collect()
}

/// G295. The emitter's refusals reach the editor. E0302 to E0305 are errors
/// of `glyph check` that the checker does not make; the server used to stop
/// after the checker and publish nothing for them, so the editor showed a
/// file as clean that `glyph check` refused. Each fixture is opened over the
/// protocol, and what the server publishes for it is what `glyph check`
/// reports for it: code, severity and position. The imported-record case is
/// the one that needs the project's tables, because E0304 there is the
/// declaring module's verdict (G210).
#[test]
fn the_editor_publishes_the_emitters_errors() {
    const ORDERS_OPAQUE: &str = "module orders\npub type Handle = extern_ts(\"{ fd: number }\")\n\
        pub type Order = {\n  id: string,\n  handle: Handle,\n}\n";
    let cases: [(&str, &str, Option<&str>); 4] = [
        (
            "E0302",
            "module main\npub type Id =\n  | None\n  | Some(number)\n\n\
             fn f(b: string) -> Result<string, string> {\n  return Ok(b)\n}\n\n\
             fn shout(s: string) -> string {\n  return s\n}\n\n\
             pub fn pick(id: Id, b: string) -> Result<string, string> {\n  \
             return Ok(shout(match id {\n    None => f(b)?,\n    Some(n) => b,\n  }))\n}\n",
            None,
        ),
        (
            "E0303",
            "module main\npub type Id =\n  | None\n  | Some(number)\n\n\
             fn load(p: string) -> Result<Id, string> {\n  return Ok(None)\n}\n\n\
             pub fn pick(p: string) -> Result<string, string> {\n  \
             let x = match load(p)? {\n    None => \"n\",\n    Some(n) => \"s\",\n  }\n  \
             return Ok(x)\n}\n",
            None,
        ),
        (
            "E0305",
            "module main\npub type U =\n  | A\n  | B\n\n\
             pub fn f(u: U) -> number {\n  return match u {\n    A => 1,\n    A => 2,\n    B => 3,\n  }\n}\n",
            None,
        ),
        (
            "E0304",
            "module main\nimport orders { Order }\n\n\
             pub fn take(v: unknown) -> bool {\n  return match Order.parse(v) {\n    \
             Ok(_) => true,\n    Err(_) => false,\n  }\n}\n",
            Some(ORDERS_OPAQUE),
        ),
    ];
    for (code, main, orders) in cases {
        let dir = tmp_dir(&code.to_lowercase());
        let main_path = dir.join("main.glyph");
        std::fs::write(&main_path, main).expect("write main");
        if let Some(orders) = orders {
            std::fs::write(dir.join("orders.glyph"), orders).expect("write orders");
        }
        let from_cli = check_codes(&dir);
        assert!(
            from_cli.iter().any(|(c, ..)| c == code),
            "the fixture no longer draws {code} from `glyph check`: {from_cli:?}"
        );

        let as_cli = |published: &[Value]| -> Vec<(String, String, u64, u64)> {
            published
                .iter()
                .map(|d| {
                    let severity = match d["severity"].as_u64() {
                        Some(1) => "error",
                        Some(2) => "warning",
                        _ => "other",
                    };
                    (
                        d["code"].as_str().unwrap_or_default().to_string(),
                        severity.to_string(),
                        d["range"]["start"]["line"].as_u64().unwrap_or(0),
                        d["range"]["start"]["character"].as_u64().unwrap_or(0),
                    )
                })
                .collect()
        };

        // An open publishes the whole list at once: the first publish is it.
        let mut lsp = Lsp::start(&dir);
        lsp.open(&main_path);
        let published = lsp.diagnostics_for(&main_path);
        assert_eq!(
            as_cli(&published),
            from_cli,
            "{code}: on open, the editor and `glyph check` disagree about main.glyph: {published:?}"
        );

        // A keystroke publishes the front end at once, with the emitter's
        // last refusal carried forward through the edit, and the whole list
        // once typing pauses. A trailing newline moves no position, so the
        // carried refusal is where `glyph check` puts it.
        lsp.change(&main_path, 2, &format!("{main}\n"));
        let after = lsp.publishes_until_quiet(&main_path);
        let (first_version, first) = &after[0];
        assert_eq!(*first_version, Some(2), "{code}: {after:?}");
        assert_eq!(
            as_cli(first),
            from_cli,
            "{code}: the keystroke's first publish dropped or moved the emitter's refusal: {first:?}"
        );
        let (last_version, last) = after.last().expect("a publish");
        assert_eq!(*last_version, Some(2), "{code}: {after:?}");
        assert_eq!(
            as_cli(last),
            from_cli,
            "{code}: once typing pauses, the editor and `glyph check` disagree: {after:?}"
        );
        drop(lsp);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A clean module, the same module with a `?` in the arm of a `match` nested
/// in a call (E0302, which only the emitter reports), and a clean edit of it.
const CLEAN_PICK: &str = "module main\npub type Id =\n  | None\n  | Some(number)\n\n\
    fn f(b: string) -> Result<string, string> {\n  return Ok(b)\n}\n\n\
    fn shout(s: string) -> string {\n  return s\n}\n\n\
    pub fn pick(id: Id, b: string) -> Result<string, string> {\n  \
    let r = f(b)?\n  return Ok(shout(match id {\n    None => r,\n    Some(n) => b,\n  }))\n}\n";
const E0302_PICK: &str = "module main\npub type Id =\n  | None\n  | Some(number)\n\n\
    fn f(b: string) -> Result<string, string> {\n  return Ok(b)\n}\n\n\
    fn shout(s: string) -> string {\n  return s\n}\n\n\
    pub fn pick(id: Id, b: string) -> Result<string, string> {\n  \
    let r = f(b)?\n  return Ok(shout(match id {\n    None => f(b)?,\n    Some(n) => r,\n  }))\n}\n";
const FIXED_PICK: &str = "module main\npub type Id =\n  | None\n  | Some(number)\n\n\
    fn f(b: string) -> Result<string, string> {\n  return Ok(b)\n}\n\n\
    fn shout(s: string) -> string {\n  return s\n}\n\n\
    pub fn pick(id: Id, b: string) -> Result<string, string> {\n  \
    let r = f(b)?\n  return Ok(shout(match id {\n    None => r,\n    Some(n) => r,\n  }))\n}\n";

/// G295: rapid edits never leave a stale emitter diagnostic on the file.
///
/// An E0302 is typed and fixed again inside the debounce window. The emitter
/// run started for the broken text must not publish once the fix has: no
/// publish after the fix's first one carries E0302, and the last publish is
/// the fix's, with no E0302 in it.
#[test]
fn a_fixed_emitter_error_never_comes_back_from_a_stale_run() {
    let dir = tmp_dir("stale");
    let main_path = dir.join("main.glyph");
    std::fs::write(&main_path, CLEAN_PICK).expect("write main");
    // The broken text draws E0302 at all, or this proves nothing.
    let broken_dir = tmp_dir("stale_broken");
    std::fs::write(broken_dir.join("main.glyph"), E0302_PICK).expect("write broken");
    assert!(
        check_codes(&broken_dir).iter().any(|(c, ..)| c == "E0302"),
        "the broken text no longer draws E0302"
    );
    let _ = std::fs::remove_dir_all(&broken_dir);

    let mut lsp = Lsp::start(&dir);
    lsp.open(&main_path);
    assert!(lsp.diagnostics_for(&main_path).is_empty(), "the opened text is clean");

    lsp.change(&main_path, 2, E0302_PICK);
    lsp.change(&main_path, 3, FIXED_PICK);
    let after = lsp.publishes_until_quiet(&main_path);
    let fixed_at = after
        .iter()
        .position(|(v, _)| *v == Some(3))
        .unwrap_or_else(|| panic!("the fix was never published: {after:?}"));
    for (version, diagnostics) in &after[fixed_at..] {
        assert!(
            !codes_of(diagnostics).iter().any(|c| c == "E0302"),
            "a stale E0302 (version {version:?}) landed after the fix: {after:?}"
        );
    }
    let (last_version, last) = after.last().expect("a publish");
    assert_eq!(*last_version, Some(3), "{after:?}");
    assert!(last.is_empty(), "the fixed text is clean: {after:?}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// G295: a save publishes the emitter's refusals at once, without the
/// debounce. A keystroke introduces an E0302, the editor saves, and the next
/// keystroke fixes it straight away. The fix supersedes any debounced run for
/// the broken text, so the only publish that can carry the E0302 is the
/// save's own.
#[test]
fn a_save_publishes_the_emitters_errors_at_once() {
    let dir = tmp_dir("save");
    let main_path = dir.join("main.glyph");
    std::fs::write(&main_path, CLEAN_PICK).expect("write main");
    let mut lsp = Lsp::start(&dir);
    lsp.open(&main_path);
    assert!(lsp.diagnostics_for(&main_path).is_empty(), "the opened text is clean");

    lsp.change(&main_path, 2, E0302_PICK);
    std::fs::write(&main_path, E0302_PICK).expect("write what the editor saves");
    lsp.save(&main_path);
    lsp.change(&main_path, 3, FIXED_PICK);
    let after = lsp.publishes_until_quiet(&main_path);
    assert!(
        after
            .iter()
            .any(|(v, d)| *v == Some(2) && codes_of(d).iter().any(|c| c == "E0302")),
        "the save did not publish the emitter's refusal: {after:?}"
    );
    let (last_version, last) = after.last().expect("a publish");
    assert_eq!(*last_version, Some(3), "{after:?}");
    assert!(last.is_empty(), "the fixed text is clean: {after:?}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The start of the first diagnostic with `code` in one publish.
fn start_of(diagnostics: &[Value], code: &str) -> Option<(u64, u64)> {
    diagnostics.iter().find(|d| d["code"] == json!(code)).map(|d| {
        (
            d["range"]["start"]["line"].as_u64().unwrap_or(0),
            d["range"]["start"]["character"].as_u64().unwrap_or(0),
        )
    })
}

/// Review 78, item 8a. A keystroke's publish carries the emitter's last
/// refusals forward, mapped through the edit, so they neither vanish while a
/// person types nor stay at a position the text has moved away from.
///
/// A comment line is typed above an E0302: the keystroke's own publish, the
/// one before any emitter run, has the E0302 one line lower. Then the E0302
/// is fixed inside the debounce window. The fix's edit replaces the refused
/// expression, so the carried E0302 is dropped with it, and nothing after the
/// fix's first publish carries one.
#[test]
fn an_emitter_error_moves_with_a_line_typed_above_it() {
    let dir = tmp_dir("carry");
    let main_path = dir.join("main.glyph");
    std::fs::write(&main_path, E0302_PICK).expect("write main");
    let mut lsp = Lsp::start(&dir);
    lsp.open(&main_path);
    let opened = lsp.diagnostics_for(&main_path);
    let (line, character) =
        start_of(&opened, "E0302").unwrap_or_else(|| panic!("the open has no E0302: {opened:?}"));

    let above = "pub fn pick(";
    let typed = E0302_PICK.replacen(above, &format!("// a note\n{above}"), 1);
    lsp.change(&main_path, 2, &typed);
    let (version, first) = lsp.next_publish(&main_path);
    assert_eq!(version, Some(2));
    assert_eq!(
        start_of(&first, "E0302"),
        Some((line + 1, character)),
        "the keystroke's publish did not carry the E0302 one line down: {first:?}"
    );

    let fixed = FIXED_PICK.replacen(above, &format!("// a note\n{above}"), 1);
    lsp.change(&main_path, 3, &fixed);
    let after = lsp.publishes_until_quiet(&main_path);
    let fixed_at = after
        .iter()
        .position(|(v, _)| *v == Some(3))
        .unwrap_or_else(|| panic!("the fix was never published: {after:?}"));
    for (version, diagnostics) in &after[fixed_at..] {
        assert!(
            !codes_of(diagnostics).iter().any(|c| c == "E0302"),
            "a stale E0302 (version {version:?}) landed after the fix: {after:?}"
        );
    }
    let (last_version, last) = after.last().expect("a publish");
    assert_eq!(*last_version, Some(3), "{after:?}");
    assert!(last.is_empty(), "the fixed text is clean: {after:?}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `main` reads `Order.parse`, which is E0304 when `orders` gives `Order` an
/// opaque field and clean when every field is plain: the verdict is the
/// declaring module's (G210), so it changes with a file `main` does not hold.
const MAIN_PARSES_ORDER: &str = "module main\nimport orders { Order }\n\n\
    pub fn take(v: unknown) -> bool {\n  return match Order.parse(v) {\n    \
    Ok(_) => true,\n    Err(_) => false,\n  }\n}\n";
const ORDERS_PLAIN: &str = "module orders\npub type Order = {\n  id: string,\n}\n";
const ORDERS_OPAQUE: &str = "module orders\npub type Handle = extern_ts(\"{ fd: number }\")\n\
    pub type Order = {\n  id: string,\n  handle: Handle,\n}\n";

/// Review 78, item 8d. An unsaved edit in a sibling republishes an open file
/// whose diagnostics depend on it. `main` is open and clean; `orders` is
/// opened and edited, never saved, so that `main`'s `Order.parse` becomes
/// E0304; and `main`, untouched, is republished with it.
#[test]
fn a_sibling_edit_republishes_an_open_file_that_depends_on_it() {
    let dir = tmp_dir("sibling");
    let main_path = dir.join("main.glyph");
    let orders_path = dir.join("orders.glyph");
    std::fs::write(&main_path, MAIN_PARSES_ORDER).expect("write main");
    std::fs::write(&orders_path, ORDERS_PLAIN).expect("write orders");
    let mut lsp = Lsp::start(&dir);
    lsp.open(&main_path);
    assert!(lsp.diagnostics_for(&main_path).is_empty(), "main opens clean");
    lsp.open(&orders_path);
    lsp.change(&orders_path, 2, ORDERS_OPAQUE);
    let after = lsp.publishes_until_quiet(&main_path);
    let (_, last) = after.last().expect("a publish");
    assert_eq!(codes_of(last), ["E0304"], "main was not republished with E0304: {after:?}");

    // And back: the sibling's fix clears it.
    lsp.change(&orders_path, 3, ORDERS_PLAIN);
    let after = lsp.publishes_until_quiet(&main_path);
    assert!(after.last().expect("a publish").1.is_empty(), "{after:?}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review 78, item 8d, from disk: a sibling the editor does not have open
/// changes behind it (a branch switch, a generator), and the watched-file
/// notification republishes the open file that depends on it.
#[test]
fn a_sibling_changed_on_disk_republishes_an_open_file() {
    let dir = tmp_dir("sibling_disk");
    let main_path = dir.join("main.glyph");
    let orders_path = dir.join("orders.glyph");
    std::fs::write(&main_path, MAIN_PARSES_ORDER).expect("write main");
    std::fs::write(&orders_path, ORDERS_PLAIN).expect("write orders");
    let mut lsp = Lsp::start(&dir);
    lsp.open(&main_path);
    assert!(lsp.diagnostics_for(&main_path).is_empty(), "main opens clean");
    std::fs::write(&orders_path, ORDERS_OPAQUE).expect("rewrite orders");
    lsp.notify(
        "workspace/didChangeWatchedFiles",
        json!({ "changes": [{ "uri": uri(&orders_path), "type": 2 }] }),
    );
    let after = lsp.publishes_until_quiet(&main_path);
    let (_, last) = after.last().expect("a publish");
    assert_eq!(codes_of(last), ["E0304"], "main was not republished with E0304: {after:?}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

impl Lsp {
    /// `glyph/applyEdit` replacing `file`'s whole buffer, `old`, with `new`.
    fn apply_whole(&mut self, file: &Path, old: &str, new: &str) -> Value {
        let lines: Vec<&str> = old.split('\n').collect();
        let last = lines.len() - 1;
        self.request(
            "glyph/applyEdit",
            json!({
                "uri": uri(file),
                "edits": [{
                    "range": {
                        "start": { "line": 0, "character": 0 },
                        "end": { "line": last, "character": lines[last].len() },
                    },
                    "newText": new,
                }],
            }),
        )
    }
}

/// G306. `glyph/applyEdit` refuses what `glyph check` refuses: the gate
/// checks the candidate inside its project and through the emitter, with
/// the list the editor publishes, where it checked the text alone and
/// stopped after the checker. An emitter refusal (E0302), an import of a
/// name the sibling does not export (E0105) and a wrong argument count
/// against an imported function (E0213) were each accepted. A rejected edit
/// leaves the buffer as it was, so a clean edit after it is checked against
/// the original text.
#[test]
fn apply_edit_refuses_what_glyph_check_refuses() {
    let dir = tmp_dir("apply_edit");
    let main_path = dir.join("main.glyph");
    let lib = "module lib\n\npub fn hello() -> string {\n  return \"hi\"\n}\n";
    let uses = |call: &str, name: &str| {
        format!(
            "module main\nimport lib {{ {name} }}\n\npub fn run() -> string {{\n  return {call}\n}}\n\n{}",
            CLEAN_PICK.trim_start_matches("module main\n")
        )
    };
    let clean = uses("hello()", "hello");
    std::fs::write(&main_path, &clean).expect("write main");
    std::fs::write(dir.join("lib.glyph"), lib).expect("write lib");
    let e0302 = uses("hello()", "hello").replace("    None => r,\n    Some(n) => b,", "    None => f(b)?,\n    Some(n) => r,");
    let cases = [
        ("E0302", e0302),
        ("E0105", uses("goodbye()", "goodbye")),
        ("E0213", uses("hello(1)", "hello")),
    ];

    let mut lsp = Lsp::start(&dir);
    lsp.open(&main_path);
    for (code, candidate) in &cases {
        let broken = tmp_dir("apply_edit_cli");
        std::fs::write(broken.join("main.glyph"), candidate).expect("write candidate");
        std::fs::write(broken.join("lib.glyph"), lib).expect("write lib");
        assert!(
            check_codes(&broken).iter().any(|(c, ..)| c == code),
            "the candidate no longer draws {code} from `glyph check`"
        );
        let _ = std::fs::remove_dir_all(&broken);

        let answer = lsp.apply_whole(&main_path, &clean, candidate);
        assert_eq!(answer["ok"], json!(false), "{code}: the gate accepted it: {answer}");
        assert_eq!(answer["rejected"], json!("verification_failed"), "{code}: {answer}");
        let codes = codes_of(answer["diagnostics"].as_array().expect("diagnostics"));
        assert!(codes.iter().any(|c| c == code), "{code}: rejected for {codes:?}");
    }

    // A point edit at the end of `return hello()`, so a buffer still holding
    // a rejected candidate would answer with that candidate's text.
    let edited = clean.replace("hello()", "hello() + \"!\"");
    let line = clean.lines().position(|l| l == "  return hello()").expect("the call line");
    let answer = lsp.request(
        "glyph/applyEdit",
        json!({
            "uri": uri(&main_path),
            "edits": [{
                "range": {
                    "start": { "line": line, "character": 16 },
                    "end": { "line": line, "character": 16 },
                },
                "newText": " + \"!\"",
            }],
        }),
    );
    assert_eq!(answer["ok"], json!(true), "a clean edit was refused: {answer}");
    assert_eq!(answer["content"], json!(edited));
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The zero-based LSP position of byte `offset` in ASCII `text`.
fn position_of(text: &str, offset: usize) -> Value {
    let before = &text[..offset];
    let line = before.matches('\n').count();
    let character = offset - before.rfind('\n').map(|i| i + 1).unwrap_or(0);
    json!({ "line": line, "character": character })
}

/// A `TextEdit` replacing the first `old` in `text` with `new`.
fn replace_first(text: &str, old: &str, new: &str) -> Value {
    let start = text.find(old).unwrap_or_else(|| panic!("`{old}` is not in the text"));
    json!({
        "range": { "start": position_of(text, start), "end": position_of(text, start + old.len()) },
        "newText": new,
    })
}

impl Lsp {
    /// `glyph/applyEdit` with `edits` on `file`.
    fn apply(&mut self, file: &Path, edits: Value) -> Value {
        self.request("glyph/applyEdit", json!({ "uri": uri(file), "edits": edits }))
    }
}

/// The codes under `field` of an applyEdit answer.
fn answer_codes(answer: &Value, field: &str) -> Vec<String> {
    let list = answer[field]
        .as_array()
        .unwrap_or_else(|| panic!("no `{field}` list in {answer}"));
    codes_of(list)
}

/// A project of `files`, a server on it, and `open` opened.
fn gate_project(prefix: &str, files: &[(&str, &str)], open: &str) -> (PathBuf, PathBuf, Lsp) {
    let dir = tmp_dir(prefix);
    for (name, text) in files {
        std::fs::write(dir.join(name), text).expect("write a fixture");
    }
    let path = dir.join(open);
    let mut lsp = Lsp::start(&dir);
    lsp.open(&path);
    (dir, path, lsp)
}

/// Review 81, decision 2: the gate holds an edit to what it introduced. A
/// module that draws E0112 (nothing in it is reachable) used to refuse
/// every edit to it, a comment typo included, because the gate demanded an
/// empty list. The warning was there before the edit, so it is returned
/// under `preexisting` and does not refuse it.
#[test]
fn apply_edit_accepts_an_edit_to_a_module_that_draws_e0112() {
    let util = "module util\n\n// a helper nobody calls yet\nfn helper() -> number {\n  return 1\n}\n";
    let (dir, path, mut lsp) = gate_project("gate_e0112", &[("util.glyph", util)], "util.glyph");
    let answer = lsp.apply(&path, json!([replace_first(util, "nobody", "no one")]));
    assert_eq!(answer["ok"], json!(true), "refused: {answer}");
    assert_eq!(answer_codes(&answer, "diagnostics"), Vec::<String>::new(), "{answer}");
    assert!(answer_codes(&answer, "preexisting").contains(&"E0112".to_string()), "{answer}");
    assert_eq!(answer["content"], json!(util.replace("nobody", "no one")));
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The sibling the fixtures below import `hello` from.
const GATE_LIB: &str = "module lib\n\npub fn hello() -> string {\n  return \"hi\"\n}\n";

/// The warning tier counts: an edit that adds an unused binding is refused
/// with E0107, and the file had nothing before, so `preexisting` is empty.
#[test]
fn apply_edit_refuses_an_edit_that_adds_an_unused_let() {
    let main = "module main\nimport lib { hello }\n\npub fn run() -> string {\n  return hello()\n}\n";
    let (dir, path, mut lsp) = gate_project(
        "gate_e0107",
        &[("main.glyph", main), ("lib.glyph", GATE_LIB)],
        "main.glyph",
    );
    let answer = lsp.apply(&path, json!([replace_first(main, "  return", "  let x = 1\n  return")]));
    assert_eq!(answer["ok"], json!(false), "accepted: {answer}");
    assert_eq!(answer["rejected"], json!("verification_failed"));
    assert_eq!(answer_codes(&answer, "diagnostics"), ["E0107"], "{answer}");
    assert_eq!(answer_codes(&answer, "preexisting"), Vec::<String>::new(), "{answer}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two errors, one call each, both wrong argument counts against `hello`.
const TWO_ERRORS: &str = "module main\nimport lib { hello }\n\n\
    pub fn one() -> string {\n  return hello(1)\n}\n\n\
    pub fn two() -> string {\n  return hello(2)\n}\n";

/// Fixing one of two errors is accepted, and the other comes back under
/// `preexisting` at its new position. The old gate refused it, so an agent
/// had to repair a whole file in one edit.
#[test]
fn apply_edit_accepts_fixing_one_of_two_errors() {
    let (dir, path, mut lsp) = gate_project(
        "gate_one_of_two",
        &[("main.glyph", TWO_ERRORS), ("lib.glyph", GATE_LIB)],
        "main.glyph",
    );
    let answer = lsp.apply(&path, json!([replace_first(TWO_ERRORS, "hello(1)", "hello()")]));
    assert_eq!(answer["ok"], json!(true), "refused: {answer}");
    assert_eq!(answer_codes(&answer, "diagnostics"), Vec::<String>::new(), "{answer}");
    assert_eq!(answer_codes(&answer, "preexisting"), ["E0213"], "{answer}");
    let fixed = TWO_ERRORS.replacen("hello(1)", "hello()", 1);
    let at = fixed.find("hello(2)").expect("the second call");
    let range = &answer["preexisting"][0]["range"];
    assert_eq!(range["start"]["line"], position_of(&fixed, at)["line"], "{answer}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A whole-buffer replacement that changes one line is one edited line, not
/// an edited file: the error two functions away keeps its place and stays
/// `preexisting`, so the edit is accepted.
#[test]
fn apply_edit_reads_a_whole_buffer_replacement_as_the_lines_it_changed() {
    let (dir, path, mut lsp) = gate_project(
        "gate_whole_buffer",
        &[("main.glyph", TWO_ERRORS), ("lib.glyph", GATE_LIB)],
        "main.glyph",
    );
    let candidate = TWO_ERRORS.replacen("hello(1)", "hello()", 1);
    let answer = lsp.apply_whole(&path, TWO_ERRORS, &candidate);
    assert_eq!(answer["ok"], json!(true), "refused: {answer}");
    assert_eq!(answer_codes(&answer, "preexisting"), ["E0213"], "{answer}");
    assert_eq!(answer["content"], json!(candidate));
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A parse error hides every later stage. Fixing it exposes the type error
/// behind it, which nothing before could have shown, and the edit is
/// refused with that error: one rule, no exemption for hidden stages.
#[test]
fn apply_edit_refuses_a_parse_fix_that_exposes_a_type_error() {
    let broken = "module main\nimport lib { hello }\n\n\
        pub fn one() -> string {\n  return hello(\n}\n\n\
        pub fn two() -> string {\n  return hello(2)\n}\n";
    let (dir, path, mut lsp) = gate_project(
        "gate_parse_fix",
        &[("main.glyph", broken), ("lib.glyph", GATE_LIB)],
        "main.glyph",
    );
    let answer = lsp.apply(&path, json!([replace_first(broken, "hello(\n", "hello()\n")]));
    assert_eq!(answer["ok"], json!(false), "accepted: {answer}");
    assert_eq!(answer_codes(&answer, "diagnostics"), ["E0213"], "{answer}");
    assert_eq!(answer_codes(&answer, "preexisting"), Vec::<String>::new(), "{answer}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Adding a variant to a union a `match` in the same file already misses
/// one of changes that E0200's message (it now misses two), so the
/// diagnostic is the edit's own and the edit is refused.
#[test]
fn apply_edit_refuses_a_variant_that_changes_an_e0200() {
    let main = "module main\n\npub type Color =\n  | Red\n  | Green\n\n\
        pub fn name(c: Color) -> string {\n  return match c {\n    Red => \"red\",\n  }\n}\n";
    let (dir, path, mut lsp) = gate_project("gate_e0200", &[("main.glyph", main)], "main.glyph");
    let answer = lsp.apply(&path, json!([replace_first(main, "  | Green\n", "  | Green\n  | Blue\n")]));
    assert_eq!(answer["ok"], json!(false), "accepted: {answer}");
    assert_eq!(answer_codes(&answer, "diagnostics"), ["E0200"], "{answer}");
    assert_eq!(answer_codes(&answer, "preexisting"), Vec::<String>::new(), "{answer}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review 82, item 3(b). E0200's range is the whole `match`, so an edit to
/// one of its arms falls inside it. The diagnostic encloses the edit rather
/// than sitting in the text the edit wrote: it keeps its start, its end
/// moves by the edit's delta, and an unchanged message makes it
/// `preexisting`, so the edit is accepted. The variant test above still
/// holds, because there the message changes.
#[test]
fn apply_edit_accepts_an_edit_inside_an_e0200_it_leaves_unchanged() {
    let main = "module main\n\npub type S =\n  | A\n  | B\n  | C\n\n\
        pub fn f(s: S) -> number {\n  return match s {\n    A => 1,\n    B => 2,\n  }\n}\n";
    let (dir, path, mut lsp) = gate_project("gate_enclosing", &[("main.glyph", main)], "main.glyph");
    let answer = lsp.apply(&path, json!([replace_first(main, "A => 1", "A => 10")]));
    assert_eq!(answer["ok"], json!(true), "refused: {answer}");
    assert_eq!(answer_codes(&answer, "diagnostics"), Vec::<String>::new(), "{answer}");
    assert_eq!(answer_codes(&answer, "preexisting"), ["E0200"], "{answer}");
    assert_eq!(answer["content"], json!(main.replace("A => 1", "A => 10")));
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The one message that embeds a source position is the lexer's (`lex
/// error: ... at offset N`). An edit above it moves the offset, and the
/// gate maps the number through the edit the way it maps the range, so the
/// lex error stays `preexisting` and the edit is accepted.
#[test]
fn apply_edit_maps_the_offset_inside_a_lex_error() {
    let main = "module main\n\n// note\npub fn run() -> string {\n  return \"open\n}\n";
    let (dir, path, mut lsp) = gate_project("gate_lex", &[("main.glyph", main)], "main.glyph");
    let answer = lsp.apply(&path, json!([replace_first(main, "// note", "// a longer note")]));
    assert_eq!(answer["ok"], json!(true), "refused: {answer}");
    assert_eq!(answer_codes(&answer, "preexisting"), ["E0001"], "{answer}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Several `TextEdit`s are several regions. A diagnostic between two of
/// them shifts by the first one's delta only and stays `preexisting`; a
/// diagnostic one of them touches is dropped, so the error the edit leaves
/// in text it wrote is the edit's own. A diagnostic that strictly encloses
/// one (`hello(2)` → `hello(3)` edits only the `2`) keeps its start and is
/// matched on its message (review 82, item 3(b)): the same wrong count is
/// the same error, so it stays `preexisting`.
#[test]
fn apply_edit_maps_through_each_text_edit() {
    let (dir, path, mut lsp) = gate_project(
        "gate_multi",
        &[("main.glyph", TWO_ERRORS), ("lib.glyph", GATE_LIB)],
        "main.glyph",
    );
    let fix_one = json!([
        replace_first(TWO_ERRORS, "pub fn one", "// first\npub fn one"),
        replace_first(TWO_ERRORS, "hello(1)", "hello()"),
    ]);
    let answer = lsp.apply(&path, fix_one);
    assert_eq!(answer["ok"], json!(true), "refused: {answer}");
    assert_eq!(answer_codes(&answer, "preexisting"), ["E0213"], "{answer}");

    let rewrite_inside_two = json!([
        replace_first(TWO_ERRORS, "hello(1)", "hello()"),
        replace_first(TWO_ERRORS, "hello(2)", "hello(3)"),
    ]);
    let answer = lsp.apply(&path, rewrite_inside_two);
    assert_eq!(answer["ok"], json!(true), "refused: {answer}");
    assert_eq!(answer_codes(&answer, "preexisting"), ["E0213"], "{answer}");

    let rewrite_two = json!([
        replace_first(TWO_ERRORS, "hello(1)", "hello()"),
        replace_first(TWO_ERRORS, "return hello(2)", "return (hello(2))"),
    ]);
    let answer = lsp.apply(&path, rewrite_two);
    assert_eq!(answer["ok"], json!(false), "accepted: {answer}");
    assert_eq!(answer_codes(&answer, "diagnostics"), ["E0213"], "{answer}");
    assert_eq!(answer_codes(&answer, "preexisting"), Vec::<String>::new(), "{answer}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

impl Lsp {
    /// `glyph/applyEdit` in the multi-document form: `changes` maps each file
    /// to its `TextEdit`s, the shape of LSP `WorkspaceEdit.changes`.
    fn apply_changes(&mut self, changes: &[(&Path, Value)]) -> Value {
        let map: serde_json::Map<String, Value> = changes
            .iter()
            .map(|(file, edits)| (uri(file), edits.clone()))
            .collect();
        self.request("glyph/applyEdit", json!({ "changes": map }))
    }
}

/// The `elsewhere` entry of an applyEdit answer for `file`, if it has one.
fn elsewhere_for<'a>(answer: &'a Value, file: &Path) -> Option<&'a Value> {
    answer["elsewhere"]
        .as_array()
        .unwrap_or_else(|| panic!("no `elsewhere` list in {answer}"))
        .iter()
        .find(|e| e["uri"] == json!(uri(file)))
}

/// The codes under `field` of `file`'s `elsewhere` entry, empty when the
/// answer lists nothing for it.
fn elsewhere_codes(answer: &Value, file: &Path, field: &str) -> Vec<String> {
    elsewhere_for(answer, file).map(|e| answer_codes(e, field)).unwrap_or_default()
}

/// A project of `files` with a server on it and every name in `open` opened.
fn gate_project_open(prefix: &str, files: &[(&str, &str)], open: &[&str]) -> (PathBuf, Lsp) {
    let dir = tmp_dir(prefix);
    for (name, text) in files {
        std::fs::write(dir.join(name), text).expect("write a fixture");
    }
    let mut lsp = Lsp::start(&dir);
    for name in open {
        lsp.open(&dir.join(name));
    }
    (dir, lsp)
}

/// The importer of [`GATE_LIB`]: one call to `hello`.
const GATE_MAIN: &str = "module main\nimport lib { hello }\n\npub fn run() -> string {\n  return hello()\n}\n";

/// G310, review 81 decision 1. The gate's scope is the project, because an
/// agent reads `ok: true` as "the project still checks" and stops there. An
/// edit to `lib` that breaks `main`, which imports it, was answered `ok: true`
/// with an empty list, and `glyph check` then failed `main`. Renaming the
/// `pub fn` (E0105 on the import) and changing its arity (E0213 at the call)
/// are each refused now, and the refusal names the error in `main`'s own
/// coordinates under `elsewhere`, with `lib`'s own list empty.
#[test]
fn apply_edit_refuses_an_edit_that_breaks_a_module_importing_it() {
    let (dir, path, mut lsp) = gate_project(
        "gate_importer",
        &[("lib.glyph", GATE_LIB), ("main.glyph", GATE_MAIN)],
        "lib.glyph",
    );
    let main_path = dir.join("main.glyph");
    // The line of `main` each error sits on: the import, then the call.
    for (code, edit, line) in [
        ("E0105", replace_first(GATE_LIB, "hello", "greet"), 1),
        ("E0213", replace_first(GATE_LIB, "hello()", "hello(n: number)"), 4),
    ] {
        let answer = lsp.apply(&path, json!([edit]));
        assert_eq!(answer["ok"], json!(false), "{code}: accepted: {answer}");
        assert_eq!(answer["rejected"], json!("verification_failed"), "{code}: {answer}");
        assert_eq!(answer_codes(&answer, "diagnostics"), Vec::<String>::new(), "{code}: {answer}");
        assert_eq!(elsewhere_codes(&answer, &main_path, "diagnostics"), [code], "{answer}");
        assert_eq!(elsewhere_codes(&answer, &main_path, "preexisting"), Vec::<String>::new());
        let first = &elsewhere_for(&answer, &main_path).expect("main")["diagnostics"][0];
        assert_eq!(first["range"]["start"]["line"], json!(line), "{code}: not in main's coordinates: {answer}");
    }
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The importer break does not stop at the importer. Under D46 a field read
/// belongs to the record that declares the field, so renaming `Doc.title` in
/// `a` breaks `c`, which imports only `b`, which names `a.Doc`. A gate that
/// checked the reverse-import closure of `a` one step deep would accept it.
#[test]
fn apply_edit_refuses_a_field_rename_that_breaks_a_module_two_imports_away() {
    let a = "module a\n\npub type Doc = { title: string, }\n";
    let b = "module b\nimport a\n\npub fn first(docs: Array<a.Doc>) -> a.Doc {\n  return docs[0]\n}\n";
    let c = "module c\nimport b\n\npub fn heading() -> string {\n  return b.first([]).title\n}\n";
    let (dir, path, mut lsp) = gate_project(
        "gate_d46_chain",
        &[("a.glyph", a), ("b.glyph", b), ("c.glyph", c)],
        "a.glyph",
    );
    let answer = lsp.apply(&path, json!([replace_first(a, "title", "name")]));
    assert_eq!(answer["ok"], json!(false), "accepted: {answer}");
    assert_eq!(elsewhere_codes(&answer, &dir.join("c.glyph"), "diagnostics"), ["E0210"], "{answer}");
    assert!(elsewhere_for(&answer, &dir.join("b.glyph")).is_none(), "{answer}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// E0112 runs along the import edge the other way: whether `util` draws it
/// depends on whether anything imports `util`. Deleting `import util` from
/// `main` leaves `util` unreachable, so the edit is refused with E0112 in
/// `util`, a file the edit never touched and that imports nothing.
#[test]
fn apply_edit_refuses_removing_the_last_import_of_a_module() {
    let util = "module util\nfn helper() -> number {\n  return 1\n}\n";
    let main = "module main\nimport util\n\npub fn run() -> number {\n  return 1\n}\n";
    let (dir, path, mut lsp) = gate_project(
        "gate_forward_e0112",
        &[("util.glyph", util), ("main.glyph", main)],
        "main.glyph",
    );
    let answer = lsp.apply(&path, json!([replace_first(main, "import util\n", "")]));
    assert_eq!(answer["ok"], json!(false), "accepted: {answer}");
    assert_eq!(elsewhere_codes(&answer, &dir.join("util.glyph"), "diagnostics"), ["E0112"], "{answer}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review 88, 4b. A diagnostic is the same diagnostic when its file, code,
/// severity, range and subject match, and the subject is the message with
/// its suggestion left out. `main` already imports a name `orders` does not
/// export, and E0105's message lists `orders`'s exports. Adding an export to
/// `orders` rewrites that list but not the defect, so the edit is accepted,
/// with the E0105 under `main`'s `preexisting` in its new wording.
#[test]
fn apply_edit_accepts_an_export_that_rewrites_another_files_e0105() {
    let orders = "module orders\n\npub fn create() -> number {\n  return 1\n}\n";
    let main = "module main\nimport orders { create, zzz }\n\npub fn run() -> number {\n  return create()\n}\n";
    let (dir, path, mut lsp) = gate_project(
        "gate_subject_e0105",
        &[("orders.glyph", orders), ("main.glyph", main)],
        "orders.glyph",
    );
    let main_path = dir.join("main.glyph");
    let added = "  return 1\n}\n\npub fn total() -> number {\n  return 2\n}\n";
    let answer = lsp.apply(&path, json!([replace_first(orders, "  return 1\n}\n", added)]));
    assert_eq!(answer["ok"], json!(true), "refused: {answer}");
    assert_eq!(elsewhere_codes(&answer, &main_path, "diagnostics"), Vec::<String>::new(), "{answer}");
    assert_eq!(elsewhere_codes(&answer, &main_path, "preexisting"), ["E0105"], "{answer}");
    let message = &elsewhere_for(&answer, &main_path).expect("main")["preexisting"][0]["message"];
    assert!(
        message.as_str().is_some_and(|m| m.contains("create, total")),
        "the preexisting E0105 is the list after the edit: {answer}"
    );
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review 88, 4b. `main`'s E0210 suggests the nearest field of `User`.
/// Adding a nearer field to `User` changes the suggestion from `name` to
/// `nme`, and the field `main` misspelled is still missing in the same
/// place, so the edit is accepted.
#[test]
fn apply_edit_accepts_a_field_that_rewrites_another_files_e0210_suggestion() {
    let a = "module a\n\npub type User = { name: string, age: number, }\n";
    let main = "module main\nimport a { User }\n\npub fn show(u: User) -> string {\n  return u.nmae\n}\n";
    let (dir, path, mut lsp) = gate_project(
        "gate_subject_e0210",
        &[("a.glyph", a), ("main.glyph", main)],
        "a.glyph",
    );
    let main_path = dir.join("main.glyph");
    let answer = lsp.apply(&path, json!([replace_first(a, "age: number,", "age: number, nme: string,")]));
    assert_eq!(answer["ok"], json!(true), "refused: {answer}");
    assert_eq!(elsewhere_codes(&answer, &main_path, "diagnostics"), Vec::<String>::new(), "{answer}");
    assert_eq!(elsewhere_codes(&answer, &main_path, "preexisting"), ["E0210"], "{answer}");
    let message = &elsewhere_for(&answer, &main_path).expect("main")["preexisting"][0]["message"];
    assert!(
        message.as_str().is_some_and(|m| m.contains("did you mean `nme`?")),
        "the preexisting E0210 carries the suggestion after the edit: {answer}"
    );
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review 88, 4b, with record 81. The list E0200 reports is the defect
/// itself, not a suggestion, so it stays in the subject: a variant added in
/// `a` makes `main`'s match miss two variants instead of one, and the edit
/// is refused with that E0200 under `main`.
#[test]
fn apply_edit_refuses_a_variant_that_grows_another_files_e0200() {
    let a = "module a\n\npub type Color =\n  | Red\n  | Green\n";
    let main = "module main\nimport a { Color, Red }\n\n\
        pub fn name(c: Color) -> string {\n  return match c {\n    Red => \"red\",\n  }\n}\n";
    let (dir, path, mut lsp) = gate_project(
        "gate_subject_e0200",
        &[("a.glyph", a), ("main.glyph", main)],
        "a.glyph",
    );
    let main_path = dir.join("main.glyph");
    let answer = lsp.apply(&path, json!([replace_first(a, "  | Green\n", "  | Green\n  | Blue\n")]));
    assert_eq!(answer["ok"], json!(false), "accepted: {answer}");
    assert_eq!(elsewhere_codes(&answer, &main_path, "diagnostics"), ["E0200"], "{answer}");
    assert_eq!(elsewhere_codes(&answer, &main_path, "preexisting"), Vec::<String>::new(), "{answer}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A rename across a module boundary cannot pass a project-scoped gate one
/// file at a time: renaming the declaration first breaks the caller, and
/// renaming the call first names something that does not exist. The
/// `changes` form checks both edits as one change and accepts it, with each
/// document's verified text under `contents` and each edited document listed
/// under `elsewhere`.
#[test]
fn apply_edit_accepts_a_cross_module_rename_only_as_one_change() {
    let (dir, mut lsp) = gate_project_open(
        "gate_atomic_rename",
        &[("lib.glyph", GATE_LIB), ("main.glyph", GATE_MAIN)],
        &["lib.glyph", "main.glyph"],
    );
    let (lib, main) = (dir.join("lib.glyph"), dir.join("main.glyph"));
    let lib_edit = json!([replace_first(GATE_LIB, "hello", "greet")]);
    let main_edits = json!([
        replace_first(GATE_MAIN, "{ hello }", "{ greet }"),
        replace_first(GATE_MAIN, "hello()", "greet()"),
    ]);

    let answer = lsp.apply(&lib, lib_edit.clone());
    assert_eq!(answer["ok"], json!(false), "lib alone was accepted: {answer}");
    let answer = lsp.apply(&main, main_edits.clone());
    assert_eq!(answer["ok"], json!(false), "main alone was accepted: {answer}");
    assert_eq!(answer_codes(&answer, "diagnostics"), ["E0105"], "{answer}");

    let answer = lsp.apply_changes(&[(&lib, lib_edit), (&main, main_edits)]);
    assert_eq!(answer["ok"], json!(true), "refused: {answer}");
    assert_eq!(answer["content"], Value::Null, "{answer}");
    assert_eq!(answer["contents"][uri(&lib)], json!(GATE_LIB.replace("hello", "greet")));
    assert_eq!(answer["contents"][uri(&main)], json!(GATE_MAIN.replace("hello", "greet")));
    assert_eq!(answer_codes(&answer, "diagnostics"), Vec::<String>::new(), "{answer}");
    let listed: Vec<String> = answer["elsewhere"]
        .as_array()
        .expect("elsewhere")
        .iter()
        .map(|e| e["uri"].as_str().unwrap_or_default().to_string())
        .collect();
    let mut want = vec![uri(&lib), uri(&main)];
    want.sort();
    assert_eq!(listed, want, "{answer}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The two request forms exclude each other. Giving both, or neither, is
/// `invalid_params` and changes nothing, rather than one form silently
/// winning or a JSON-RPC parse failure the agent cannot act on.
#[test]
fn apply_edit_takes_exactly_one_request_form() {
    let (dir, path, mut lsp) = gate_project(
        "gate_forms",
        &[("lib.glyph", GATE_LIB), ("main.glyph", GATE_MAIN)],
        "lib.glyph",
    );
    let edit = json!([replace_first(GATE_LIB, "\"hi\"", "\"hey\"")]);
    let both = json!({ "uri": uri(&path), "edits": edit, "changes": { uri(&path): edit } });
    for params in [both, json!({}), json!({ "uri": uri(&path) })] {
        let answer = lsp.request("glyph/applyEdit", params.clone());
        assert_eq!(answer["ok"], json!(false), "{params}: {answer}");
        assert_eq!(answer["rejected"], json!("invalid_params"), "{params}: {answer}");
    }
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every document a request edits must be open, because the gate checks the
/// buffer the editor holds. The refusal names the one that is not, so an
/// agent sending several knows which to open.
#[test]
fn apply_edit_names_the_document_that_is_not_open() {
    let (dir, path, mut lsp) = gate_project(
        "gate_not_open",
        &[("lib.glyph", GATE_LIB), ("main.glyph", GATE_MAIN)],
        "lib.glyph",
    );
    let main = dir.join("main.glyph");
    let answer = lsp.apply_changes(&[
        (&path, json!([replace_first(GATE_LIB, "hello", "greet")])),
        (&main, json!([replace_first(GATE_MAIN, "hello()", "greet()")])),
    ]);
    assert_eq!(answer["ok"], json!(false), "{answer}");
    assert_eq!(answer["rejected"], json!("document_not_open"), "{answer}");
    assert_eq!(answer["uri"], json!(uri(&main)), "{answer}");
    let answer = lsp.apply(&main, json!([replace_first(GATE_MAIN, "hello()", "greet()")]));
    assert_eq!(answer["rejected"], json!("document_not_open"), "{answer}");
    assert_eq!(answer["uri"], json!(uri(&main)), "{answer}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `glyph check --json --no-tsc` over `dir`: every diagnostic as its file,
/// code, severity and zero-based start, sorted.
fn check_project(dir: &Path) -> Vec<(String, String, String, u64, u64)> {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .arg("check")
        .arg(dir)
        .arg("--no-tsc")
        .arg("--no-test")
        .arg("--json")
        .output()
        .expect("spawn `glyph check`");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let report: Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("`glyph check --json` wrote non-JSON ({e}): {stdout}"));
    let mut all: Vec<_> = report["diagnostics"]
        .as_array()
        .unwrap_or_else(|| panic!("no diagnostics: {report}"))
        .iter()
        .map(|d| {
            (
                d["file"].as_str().unwrap_or_default().to_string(),
                d["code"].as_str().unwrap_or_default().to_string(),
                d["severity"].as_str().unwrap_or_default().to_string(),
                d["range"]["start"]["line"].as_u64().unwrap_or(0) - 1,
                d["range"]["start"]["col"].as_u64().unwrap_or(0) - 1,
            )
        })
        .collect();
    all.sort();
    all
}

/// The gate's project lists are `glyph check`'s. A `changes` request lists
/// every edited document and every file with a diagnostic under `elsewhere`,
/// so `diagnostics` and `preexisting` together, file by file, are what
/// `glyph check --no-tsc` reports for the candidate tree: an error the edit
/// introduced in an importer, a warning that was already there in a module
/// nothing imports, and one in the edited file itself. A gate whose lists
/// drifted from the command line would answer `ok` about a different program
/// than the one the agent then builds.
#[test]
fn apply_edit_reports_the_project_glyph_check_reports() {
    let util = "module util\nfn helper() -> number {\n  return 1\n}\n";
    let lib = "module lib\n\npub fn hello() -> string {\n  let unused = 1\n  return \"hi\"\n}\n";
    let files = [("lib.glyph", lib), ("main.glyph", GATE_MAIN), ("util.glyph", util)];
    let (dir, mut lsp) = gate_project_open("gate_parity", &files, &["lib.glyph"]);
    let edit = replace_first(lib, "hello", "greet");
    let answer = lsp.apply_changes(&[(&dir.join("lib.glyph"), json!([edit]))]);
    assert_eq!(answer["ok"], json!(false), "accepted: {answer}");

    let mut gate = Vec::new();
    for entry in answer["elsewhere"].as_array().expect("elsewhere") {
        let file = entry["uri"].as_str().expect("uri").rsplit('/').next().expect("name").to_string();
        for field in ["diagnostics", "preexisting"] {
            for d in entry[field].as_array().expect("a list") {
                let severity = if d["severity"] == json!(2) { "warning" } else { "error" };
                gate.push((
                    file.clone(),
                    d["code"].as_str().unwrap_or_default().to_string(),
                    severity.to_string(),
                    d["range"]["start"]["line"].as_u64().unwrap_or(0),
                    d["range"]["start"]["character"].as_u64().unwrap_or(0),
                ));
            }
        }
    }
    gate.sort();

    let tree = tmp_dir("gate_parity_cli");
    for (name, text) in files {
        let text = if name == "lib.glyph" { lib.replacen("hello", "greet", 1) } else { text.to_string() };
        std::fs::write(tree.join(name), text).expect("write the candidate tree");
    }
    let cli = check_project(&tree);
    let codes: Vec<&str> = cli.iter().map(|d| d.1.as_str()).collect();
    for code in ["E0105", "E0107", "E0112"] {
        assert!(codes.contains(&code), "the fixture no longer draws {code}: {cli:?}");
    }
    assert_eq!(gate, cli, "{answer}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&tree);
}

/// A `main` whose comment inside an index `glyph fmt` refuses (E0500, D14).
const REFUSED_MAIN: &str = "module main\n\npub fn first(xs: Array<number>) -> number {\n  return xs[\n    // the oldest\n    0\n  ]\n}\n";
/// The same program with the comment where the layout places it.
const PLACED_MAIN: &str = "module main\n\npub fn first(xs: Array<number>) -> number {\n  // the oldest\n  return xs[0]\n}\n";

/// Record 97 Q1: a file `glyph fmt` refuses draws E0500, a warning, from
/// `glyph check --json` and from the editor's published list alike, on the
/// comment's line, and `glyph check` still exits 0. The same program with
/// the comment above the statement draws nothing on either surface.
#[test]
fn a_refused_comment_is_e0500_in_check_and_in_the_editor() {
    for (text, refused) in [(REFUSED_MAIN, true), (PLACED_MAIN, false)] {
        let dir = tmp_dir("e0500");
        let main_path = dir.join("main.glyph");
        std::fs::write(&main_path, text).expect("write main");

        let codes = check_codes(&dir);
        let status = Command::new(env!("CARGO_BIN_EXE_glyph"))
            .arg("check")
            .arg(&dir)
            .arg("--no-tsc")
            .arg("--no-test")
            .status()
            .expect("spawn `glyph check`");
        assert!(status.success(), "`glyph check` failed on a warning: {codes:?}");

        let mut lsp = Lsp::start(&dir);
        lsp.open(&main_path);
        let published = lsp.diagnostics_for(&main_path);
        if refused {
            assert_eq!(codes, [("E0500".to_string(), "warning".to_string(), 4, 4)]);
            assert_eq!(codes_of(&published), ["E0500"], "{published:?}");
            assert_eq!(published[0]["severity"], json!(2), "a warning: {published:?}");
            assert_eq!(published[0]["range"]["start"], json!({ "line": 4, "character": 4 }));
        } else {
            assert!(codes.is_empty(), "{codes:?}");
            assert!(published.is_empty(), "{published:?}");
        }
        drop(lsp);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Record 97 Q1: `glyph/applyEdit` refuses an edit that introduces E0500,
/// the way it refuses any new warning, and accepts the same edit with the
/// comment where the layout places it.
#[test]
fn apply_edit_refuses_an_edit_that_introduces_e0500() {
    let dir = tmp_dir("apply_e0500");
    let main_path = dir.join("main.glyph");
    let clean = "module main\n\npub fn first(xs: Array<number>) -> number {\n  return xs[0]\n}\n";
    std::fs::write(&main_path, clean).expect("write main");
    let mut lsp = Lsp::start(&dir);
    lsp.open(&main_path);

    let answer = lsp.apply_whole(&main_path, clean, REFUSED_MAIN);
    assert_eq!(answer["ok"], json!(false), "the gate accepted it: {answer}");
    let codes = codes_of(answer["diagnostics"].as_array().expect("diagnostics"));
    assert_eq!(codes, ["E0500"], "{answer}");

    let answer = lsp.apply_whole(&main_path, clean, PLACED_MAIN);
    assert_eq!(answer["ok"], json!(true), "a placed comment was refused: {answer}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file with an E0200 (`f` misses `C`) and a clean function `g`, the
/// G313 fixture.
const G313_E0200: &str = "module main\n\npub type S =\n  | A\n  | B\n  | C\n\n\
    pub fn f(s: S) -> number {\n  return match s {\n    A => 1,\n    B => 2,\n  }\n}\n\n\
    pub fn g() -> number {\n  return 1\n}\n";

/// The `stages` list of an applyEdit answer or verdict.
fn stages_of(v: &Value) -> Vec<String> {
    v["stages"]
        .as_array()
        .unwrap_or_else(|| panic!("no `stages` list in {v}"))
        .iter()
        .map(|s| s.as_str().unwrap_or_default().to_string())
        .collect()
}

/// G313 (record 88): the lint tier runs on a file whose only errors are type
/// errors, so an edit that adds an unused binding to it is refused with
/// E0107, as it is on a clean file. It used to be answered `ok: true`,
/// because the list stopped after the checker on both sides, and the E0107
/// then refused the edit that fixed the E0200. The emitter still does not
/// run on a file with an error, and `stages` says so.
#[test]
fn apply_edit_refuses_an_unused_let_in_a_file_with_a_type_error() {
    let (dir, path, mut lsp) = gate_project("g313_lints", &[("main.glyph", G313_E0200)], "main.glyph");
    let answer = lsp.apply(
        &path,
        json!([replace_first(G313_E0200, "  return 1\n", "  let x = 1\n  return 1\n")]),
    );
    assert_eq!(answer["ok"], json!(false), "accepted: {answer}");
    assert_eq!(answer_codes(&answer, "diagnostics"), ["E0107"], "{answer}");
    assert_eq!(answer_codes(&answer, "preexisting"), ["E0200"], "{answer}");
    assert_eq!(stages_of(&answer), ["front", "lints"], "the emitter does not run: {answer}");

    // Fixing the E0200 is accepted and nothing was hidden behind it.
    let answer = lsp.apply(&path, json!([replace_first(G313_E0200, "    B => 2,\n", "    B => 2,\n    C => 3,\n")]));
    assert_eq!(answer["ok"], json!(true), "refused: {answer}");
    assert_eq!(answer_codes(&answer, "preexisting"), Vec::<String>::new(), "{answer}");
    assert_eq!(stages_of(&answer), ["front", "lints", "emit"], "{answer}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `stages` names what ran on the candidate: everything on a clean file,
/// only the front end on a file that does not parse, and the same field on
/// every `elsewhere` verdict of the `changes` form.
#[test]
fn apply_edit_reports_the_stages_that_ran_on_the_candidate() {
    let clean = "module main\n\npub fn g() -> number {\n  return 1\n}\n";
    let (dir, path, mut lsp) = gate_project("g313_stages", &[("main.glyph", clean)], "main.glyph");
    let answer = lsp.apply(&path, json!([replace_first(clean, "return 1", "return 2")]));
    assert_eq!(answer["ok"], json!(true), "refused: {answer}");
    assert_eq!(stages_of(&answer), ["front", "lints", "emit"], "{answer}");

    let answer = lsp.apply(&path, json!([replace_first(clean, "return 1", "return (")]));
    assert_eq!(answer["ok"], json!(false), "accepted: {answer}");
    assert_eq!(stages_of(&answer), ["front"], "{answer}");

    let answer = lsp.apply_changes(&[(&path, json!([replace_first(clean, "return 1", "return 3")]))]);
    assert_eq!(answer["ok"], json!(true), "refused: {answer}");
    let verdict = elsewhere_for(&answer, &path).expect("the edited document's verdict");
    assert_eq!(stages_of(verdict), ["front", "lints", "emit"], "{answer}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// G313: `glyph check` and the editor report the lint tier on a file with a
/// type error, and the same list: the E0200 first, then the E0107 warning.
#[test]
fn check_and_the_editor_lint_a_file_with_a_type_error() {
    let text = G313_E0200.replace("  return 1\n", "  let x = 1\n  return 1\n");
    let (dir, path, mut lsp) = gate_project("g313_check", &[("main.glyph", &text)], "main.glyph");
    let cli: Vec<(String, String)> = check_codes(&dir).into_iter().map(|(c, s, ..)| (c, s)).collect();
    assert_eq!(
        cli,
        [("E0200".to_string(), "error".to_string()), ("E0107".to_string(), "warning".to_string())],
        "glyph check"
    );
    let published = lsp.publishes_until_quiet(&path);
    let (_, last) = published.last().expect("a publish");
    assert_eq!(codes_of(last), ["E0200", "E0107"], "the editor: {published:?}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `stages` when a file belongs to two projects (record 104). `inner/` is a
/// marked project nested in the outer one, so `inner/use.glyph` is read by
/// both. In the outer project its `import lib { hello }` names the outer
/// `lib.glyph`, which has no `hello` (E0105, a front-end error); in the inner
/// project it is clean. A stage counts only when it ran in every project
/// that read the file, so the verdict says `["front"]`. Each project's list
/// is still judged, so an unused `let` the edit adds is refused with the
/// inner project's E0107 although `lints` is not in the list.
#[test]
fn stages_of_a_file_in_two_projects_are_the_ones_that_ran_in_both() {
    let dir = tmp_dir("g313_two_projects");
    std::fs::create_dir_all(dir.join("inner")).expect("mkdir inner");
    let top = "module top\n\npub fn t() -> number {\n  return 1\n}\n";
    let use_ = "module use\nimport lib { hello }\n\npub fn run() -> string {\n  return hello()\n}\n";
    for (name, text) in [
        ("inner/package.json", "{\"name\":\"inner\",\"glyph\":{}}\n"),
        ("inner/lib.glyph", GATE_LIB),
        ("inner/use.glyph", use_),
        ("top.glyph", top),
        ("lib.glyph", "module lib\n\npub fn other() -> string {\n  return \"o\"\n}\n"),
    ] {
        std::fs::write(dir.join(name), text).expect("write a fixture");
    }
    let (top_path, use_path) = (dir.join("top.glyph"), dir.join("inner/use.glyph"));
    let mut lsp = Lsp::start(&dir);
    lsp.open(&use_path);
    lsp.open(&top_path);

    let answer = lsp.apply_changes(&[
        (&top_path, json!([replace_first(top, "return 1", "return 2")])),
        (&use_path, json!([replace_first(use_, "return hello()", "return hello() + \"!\"")])),
    ]);
    assert_eq!(answer["ok"], json!(true), "refused: {answer}");
    let verdict = elsewhere_for(&answer, &use_path).expect("the shared file's verdict");
    assert_eq!(stages_of(verdict), ["front"], "{answer}");
    assert_eq!(answer_codes(verdict, "preexisting"), ["E0105"], "{answer}");

    let answer = lsp.apply_changes(&[
        (&top_path, json!([replace_first(top, "return 1", "return 3")])),
        (&use_path, json!([replace_first(use_, "  return hello()", "  let q = 1\n  return hello()")])),
    ]);
    assert_eq!(answer["ok"], json!(false), "accepted: {answer}");
    let verdict = elsewhere_for(&answer, &use_path).expect("the shared file's verdict");
    assert_eq!(stages_of(verdict), ["front"], "{answer}");
    assert_eq!(answer_codes(verdict, "diagnostics"), ["E0107"], "{answer}");
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The exit code `glyph lsp` ends with after `exit`, with its stdin still
/// open, or `None` if it is still running 2 s later.
fn exit_with_stdin_open(shutdown_first: bool) -> Option<i32> {
    let dir = tmp_dir("exit");
    let mut lsp = Lsp::start(&dir);
    // Both messages carry no `params`, as the specification writes them.
    if shutdown_first {
        lsp.send(&json!({ "jsonrpc": "2.0", "id": 1000, "method": "shutdown" }));
        let answered = |m: &Value| m.get("id") == Some(&json!(1000));
        while !answered(&lsp.inbox.recv_timeout(Duration::from_secs(180)).expect("no answer to shutdown")) {}
    }
    lsp.send(&json!({ "jsonrpc": "2.0", "method": "exit" }));
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let code = loop {
        if let Some(status) = lsp.child.try_wait().expect("poll glyph lsp") {
            break status.code();
        }
        if std::time::Instant::now() >= deadline {
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    drop(lsp);
    let _ = std::fs::remove_dir_all(&dir);
    code
}

/// `exit` ends the server while the editor still holds its stdin open
/// (G795): code 0 after `shutdown`, 1 without one, as the specification
/// says. Before the fix the process lived until stdin closed.
#[test]
fn exit_ends_the_server_with_stdin_open() {
    assert_eq!(exit_with_stdin_open(true), Some(0), "after `shutdown`");
    assert_eq!(exit_with_stdin_open(false), Some(1), "without `shutdown`");
}

/// Initialize `glyph lsp` with `capabilities`, send `initialized`, wait for
/// the server to settle, then close stdin. Returns the exit code (or `None` if
/// it is still running 2 s after stdin closed), the methods of every
/// request the server sent, and the methods of those that reached the client
/// before the "glyph-lsp ready" log.
fn eof_after_initialized(capabilities: Value) -> (Option<i32>, Vec<String>, Vec<String>) {
    let dir = tmp_dir("eof");
    let mut child = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .arg("lsp")
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn glyph lsp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = child.stdout.take().expect("stdout");
    let (tx, inbox) = channel::<Value>();
    std::thread::spawn(move || {
        let mut raw = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = stdout.read(&mut buf).unwrap_or(0);
            if n == 0 {
                return;
            }
            raw.extend_from_slice(&buf[..n]);
            while let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                let header = String::from_utf8_lossy(&raw[..end]).to_string();
                let length: usize = header
                    .lines()
                    .find_map(|l| l.strip_prefix("Content-Length: "))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0);
                if raw.len() < end + 4 + length {
                    break;
                }
                let body: Vec<u8> = raw[end + 4..end + 4 + length].to_vec();
                raw.drain(..end + 4 + length);
                if let Ok(message) = serde_json::from_slice(&body) {
                    let _ = tx.send(message);
                }
            }
        }
    });
    let send = |stdin: &mut ChildStdin, message: Value| {
        let body = message.to_string();
        write!(stdin, "Content-Length: {}\r\n\r\n{body}", body.len()).expect("write");
        stdin.flush().expect("flush");
    };
    send(
        &mut stdin,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": { "processId": null, "rootUri": uri(&dir), "capabilities": capabilities } }),
    );
    let mut seen = Vec::new();
    loop {
        let message = inbox.recv_timeout(Duration::from_secs(180)).expect("no answer to initialize");
        if message.get("id") == Some(&json!(1)) && message.get("method").is_none() {
            break;
        }
    }
    send(&mut stdin, json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }));
    // `initialized` logs "glyph-lsp ready" when it is done; wait for it, so
    // any request it sends is already on the wire. The server is already up
    // (it answered `initialize`), so a few seconds is plenty. A server stuck
    // inside `initialized` never logs it, and the test goes on to EOF anyway.
    let ready_by = std::time::Instant::now() + Duration::from_secs(5);
    while let Ok(message) =
        inbox.recv_timeout(ready_by.saturating_duration_since(std::time::Instant::now()))
    {
        if let Some(method) = message.get("method").and_then(Value::as_str) {
            if message.get("id").is_some() {
                seen.push(method.to_string());
            }
            if method == "window/logMessage" && message["params"]["message"] == json!("glyph-lsp ready") {
                break;
            }
        }
    }
    let before_ready = seen.clone();
    drop(stdin);
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let code = loop {
        if let Some(status) = child.try_wait().expect("poll glyph lsp") {
            break status.code();
        }
        if std::time::Instant::now() >= deadline {
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    while let Ok(message) = inbox.try_recv() {
        if let (Some(method), Some(_)) = (message.get("method").and_then(Value::as_str), message.get("id")) {
            seen.push(method.to_string());
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
    (code, seen, before_ready)
}

/// A client that does not offer dynamic registration is never sent
/// `client/registerCapability`, and closing stdin right after `initialized`
/// ends the server (G797). Before the fix the server sent the request anyway,
/// awaited the reply, and never exited.
#[test]
fn eof_after_initialized_ends_a_server_whose_client_offered_no_registration() {
    let (code, requests, _) = eof_after_initialized(json!({}));
    assert_eq!(code, Some(1), "the server must exit (1, no shutdown) within 2 s of EOF");
    assert!(
        !requests.iter().any(|m| m == "client/registerCapability"),
        "no dynamic registration may be sent to a client that did not offer it: {requests:?}"
    );
}

/// A client that offers dynamic registration is asked for file watching, and
/// a reply that never comes does not hold the server open at EOF (G797).
#[test]
fn eof_after_initialized_ends_a_server_whose_registration_is_unanswered() {
    let (code, requests, _) = eof_after_initialized(json!({
        "workspace": { "didChangeWatchedFiles": { "dynamicRegistration": true } }
    }));
    assert!(
        requests.iter().any(|m| m == "client/registerCapability"),
        "a client that offers dynamic registration is asked for file watching: {requests:?}"
    );
    assert_eq!(code, Some(1), "the server must exit (1, no shutdown) within 2 s of EOF");
}

/// G865. The registration request reaches the client before "glyph-lsp
/// ready", so a client that stops reading at the log and closes stdin has
/// received it. The server writes the request and then logs ready; only the
/// reply is left to a task. Before the fix the request went out from a task
/// that could lose the race with the log and with the exit at EOF.
#[test]
fn a_client_that_closes_after_ready_has_received_the_registration() {
    let (code, _, before_ready) = eof_after_initialized(json!({
        "workspace": { "didChangeWatchedFiles": { "dynamicRegistration": true } }
    }));
    assert_eq!(
        before_ready,
        vec!["client/registerCapability".to_string()],
        "the request must precede the ready log"
    );
    assert_eq!(code, Some(1), "the server must exit (1, no shutdown) within 2 s of EOF");
}

// ---------------------------------------------------------------------------
// Implementations and the call hierarchy
// ---------------------------------------------------------------------------

/// The fixture `check_exact_or_absent.py` reads as `implementation-sites`.
fn implementation_fixture() -> PathBuf {
    let dir = tmp_dir("impl");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("package.json"), "{ \"name\": \"fx\", \"private\": true, \"glyph\": {} }\n").unwrap();
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/exact-or-absent/implementation-sites/src");
    for name in ["pay.glyph", "shop.glyph"] {
        std::fs::copy(corpus.join(name), dir.join("src").join(name)).unwrap();
    }
    dir
}

/// `(path relative to the root, start line, start character)` of an LSP
/// location or range.
fn lsp_at(root: &Path, uri_text: &str, range: &Value) -> (String, u64, u64) {
    let path = uri_text.strip_prefix("file://").unwrap_or(uri_text);
    let shown = Path::new(path).strip_prefix(root).unwrap().to_string_lossy().into_owned();
    (shown, range["start"]["line"].as_u64().unwrap(), range["start"]["character"].as_u64().unwrap())
}

fn mcp_at(v: &Value) -> (String, u64, u64) {
    (
        v["path"].as_str().unwrap().to_string(),
        v["range"]["start"]["line"].as_u64().unwrap(),
        v["range"]["start"]["character"].as_u64().unwrap(),
    )
}

fn tool(root: &Path, name: &str, args: Value) -> Value {
    let text = glyph_lsp::call_mcp_tool(root.to_path_buf(), name, args).expect("the tool answers");
    serde_json::from_str(&text).unwrap()
}

/// The server advertises both capabilities at `initialize`.
#[test]
fn the_server_advertises_implementations_and_the_call_hierarchy() {
    let root = implementation_fixture();
    let lsp = Lsp::start(&root);
    let caps = &lsp.init["capabilities"];
    assert_eq!(caps["implementationProvider"], json!(true), "{caps}");
    assert_eq!(caps["callHierarchyProvider"], json!(true), "{caps}");
}

/// `textDocument/implementation` and the call hierarchy answer what
/// `glyph_implementations` and `glyph_calls` answer.
#[test]
fn the_editor_answers_what_the_tools_answer() {
    let root = implementation_fixture();
    let pay = root.join("src/pay.glyph");
    let text = std::fs::read_to_string(&pay).unwrap();
    let mut lsp = Lsp::start(&root);
    lsp.open(&pay);
    let line_char = |needle: &str, skip: usize| -> Value {
        let at = text.find(needle).unwrap() + skip;
        let line = text[..at].matches('\n').count();
        let character = at - text[..at].rfind('\n').map(|i| i + 1).unwrap_or(0);
        json!({ "line": line, "character": character })
    };

    // On the type's name: every implementation.
    let got = lsp.request(
        "textDocument/implementation",
        json!({ "textDocument": { "uri": uri(&pay) }, "position": line_char("type PaymentProcessor", 5) }),
    );
    let mut editor: Vec<_> = got.as_array().unwrap().iter().map(|l| lsp_at(&root, l["uri"].as_str().unwrap(), &l["range"])).collect();
    let answer = tool(&root, "glyph_implementations", json!({ "entity": "pay::PaymentProcessor" }));
    let mut tools: Vec<_> = answer["implementations"].as_array().unwrap().iter().map(mcp_at).collect();
    editor.sort();
    tools.sort();
    assert_eq!(editor.len(), 5, "{got}");
    assert_eq!(editor, tools);

    // On a field of the record: what each implementation supplies for it.
    let got = lsp.request(
        "textDocument/implementation",
        json!({ "textDocument": { "uri": uri(&pay) }, "position": line_char("  cancel: fn(string) -> bool", 2) }),
    );
    let mut editor: Vec<_> = got.as_array().unwrap().iter().map(|l| lsp_at(&root, l["uri"].as_str().unwrap(), &l["range"])).collect();
    let answer = tool(&root, "glyph_implementations", json!({ "entity": "pay::PaymentProcessor", "member": "cancel" }));
    let mut tools: Vec<_> = answer["implementations"].as_array().unwrap().iter().map(|i| mcp_at(&i["member"])).collect();
    editor.sort();
    tools.sort();
    assert_eq!(editor, tools);

    // The call hierarchy, one level each way.
    for (needle, entity) in [("pub fn run", "pay::run"), ("pub fn refund", "pay::refund"), ("pub fn top", "pay::top")] {
        let items = lsp.request(
            "textDocument/prepareCallHierarchy",
            json!({ "textDocument": { "uri": uri(&pay) }, "position": line_char(needle, 7) }),
        );
        let item = items[0].clone();
        assert_eq!(item["data"]["entity"], entity, "{items}");
        for (method, direction, key) in [
            ("callHierarchy/incomingCalls", "incoming", "from"),
            ("callHierarchy/outgoingCalls", "outgoing", "to"),
        ] {
            let calls = lsp.request(method, json!({ "item": item }));
            let mut editor: Vec<(String, String, u64, u64)> = Vec::new();
            for call in calls.as_array().unwrap() {
                let far = call[key]["detail"].as_str().unwrap().to_string();
                let site_file = match direction {
                    "incoming" => call["from"]["uri"].as_str().unwrap().to_string(),
                    _ => uri(&pay),
                };
                for r in call["fromRanges"].as_array().unwrap() {
                    let (p, l, c) = lsp_at(&root, &site_file, r);
                    editor.push((far.clone(), p, l, c));
                }
            }
            let answer = tool(&root, "glyph_calls", json!({ "entity": entity, "direction": direction }));
            let mut tools: Vec<(String, String, u64, u64)> = answer["edges"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| {
                    let far = e[key].as_str().unwrap().to_string();
                    let far = if far.starts_with("lambda at") { "lambda".to_string() } else { far };
                    let (p, l, c) = mcp_at(e);
                    (far, p, l, c)
                })
                .collect();
            editor.sort();
            editor.dedup();
            tools.sort();
            tools.dedup();
            assert_eq!(editor, tools, "{entity} {direction}");
        }
    }
}
