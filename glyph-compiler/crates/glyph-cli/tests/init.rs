//! `glyph init` scaffolding: the starter is written, re-running never clobbers,
//! and the generated program compiles through the real pipeline.

mod support;

use glyph_cli::build::build_project_inner;
use glyph_cli::init::{scaffold, scaffold_template, Template};

/// A fresh, empty directory for one test, removed when the test ends.
fn unique_tmp() -> support::Scratch {
    support::Scratch::new("glyph_init")
}

#[test]
fn scaffold_writes_a_runnable_starter() {
    let dir = unique_tmp();
    let report = scaffold(&dir).expect("scaffold");
    assert_eq!(report.created.len(), 7, "expected seven files created");
    assert!(report.skipped.is_empty());

    for rel in [
        "src/main.glyph",
        "src/.types/README.md",
        "package.json",
        ".gitignore",
        "AGENTS.md",
        ".mcp.json",
        ".vscode/extensions.json",
    ] {
        assert!(dir.join(rel).exists(), "missing scaffolded file: {rel}");
    }

    // G284: the first thing a new user read about npm imports told them to
    // hand-write `.d.ts` files for every package. A typed package needs none.
    let types_readme = std::fs::read_to_string(dir.join("src/.types/README.md")).unwrap();
    assert!(
        types_readme.contains("Most imports need nothing here")
            && types_readme.contains("ships no types and has no `@types/...`"),
        "the .types README must say typed packages need nothing: {types_readme}"
    );

    let pkg = std::fs::read_to_string(dir.join("package.json")).unwrap();
    assert!(
        pkg.contains("\"glyph\""),
        "package.json lacks the glyph key"
    );
    assert!(pkg.contains(&format!(
        "\"name\": \"{}\"",
        dir.file_name().unwrap().to_string_lossy()
    )));
    // C5: the toolchain is pinned so `glyph run`/`build` resolve a consistent
    // TypeScript across a team. The scaffold must be valid JSON with both pins.
    let parsed: serde_json::Value = serde_json::from_str(&pkg).expect("package.json is valid JSON");
    let dev = &parsed["devDependencies"];
    assert!(dev["typescript"].is_string(), "pins typescript: {pkg}");
    assert!(dev["tsx"].is_string(), "pins tsx: {pkg}");
    // G282: npm appends `npm start -- in.json` to the script, so the script
    // ends in `--` for the argument to reach `main(argv)` rather than be read
    // as the program to run.
    assert_eq!(parsed["scripts"]["start"], "glyph run --", "{pkg}");

    // The generated program must compile through the real pipeline (no tsc needed
    // here; build_project_inner emits TypeScript and reports diagnostics).
    let out = unique_tmp();
    let build = build_project_inner(&dir.join("src"), &out, false).expect("build");
    assert!(
        !build.has_errors(),
        "scaffolded main.glyph did not compile: {:?}",
        build.diagnostics
    );
}

#[test]
fn each_template_scaffolds_and_compiles() {
    for (tmpl, entry, runnable) in [
        (Template::Cli, "src/main.glyph", true),
        (Template::Web, "src/main.glyph", true),
        (Template::Lib, "src/lib.glyph", false),
    ] {
        let dir = unique_tmp();
        let report = scaffold_template(&dir, tmpl).expect("scaffold");
        assert!(dir.join(entry).exists(), "{tmpl:?}: missing entry {entry}");
        assert_eq!(report.runnable, runnable, "{tmpl:?}: runnable flag");
        // Every template must compile through the real pipeline.
        let out = unique_tmp();
        let build = build_project_inner(&dir.join("src"), &out, false).expect("build");
        assert!(
            !build.has_errors(),
            "{tmpl:?} template did not compile: {:?}",
            build.diagnostics
        );
    }
}

#[test]
fn re_running_never_overwrites() {
    let dir = unique_tmp();
    scaffold(&dir).expect("first scaffold");
    std::fs::write(
        dir.join("src/main.glyph"),
        "module main\n// edited by the user\n",
    )
    .expect("edit main");

    let second = scaffold(&dir).expect("second scaffold");
    assert_eq!(second.created.len(), 0, "second run should create nothing");
    assert_eq!(
        second.skipped.len(),
        7,
        "second run should skip all seven files"
    );

    let main = std::fs::read_to_string(dir.join("src/main.glyph")).unwrap();
    assert!(
        main.contains("edited by the user"),
        "user edit was clobbered"
    );
    assert_eq!(glyph_cli::init::missing_from_manifest(&dir), None, "the scaffold's own lacks nothing");

    // In a folder that is an npm package already, the manifest is kept as it
    // is, `init` says what it lacks, and the command it then names finds the
    // entry it wrote.
    let dir = unique_tmp();
    let theirs = "{ \"name\": \"theirs\", \"devDependencies\": { \"typescript\": \"^5.0.0\" } }\n";
    std::fs::write(dir.join("package.json"), theirs).expect("write package.json");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(&dir)
        .arg("init")
        .output()
        .expect("run glyph init");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    assert_eq!(std::fs::read_to_string(dir.join("package.json")).unwrap(), theirs);
    for wanted in ["\"glyph\": { \"src\": \"src\" }", "@glyphlang/glyph@", "tsx@"] {
        assert!(said.contains(wanted), "missing `{wanted}`:\n{said}");
    }
    assert!(!said.contains("typescript@"), "typescript is there already:\n{said}");
    assert_eq!(
        glyph_cli::run::run_target(&dir).expect("the entry is found"),
        dir.join("src/main.glyph")
    );
}

/// A scaffolded project builds when you point `glyph build` at the project
/// directory, not only at its `src/`. `glyph init` writes the `"glyph"` key, so
/// the directory is a project root (D41) and the build roots at `src/`.
#[test]
fn a_scaffolded_project_builds_from_its_directory() {
    let dir = unique_tmp();
    scaffold(&dir).expect("scaffold");

    let found = glyph_cli::build::discover_projects(&dir).expect("discover");
    assert_eq!(found.projects.len(), 1);
    assert_eq!(found.projects[0].src, dir.join("src"));

    let out = unique_tmp();
    let tree = glyph_cli::build::build_tree(&dir, &out, false).expect("build");
    assert!(
        !tree.has_errors(),
        "the scaffold must build from its directory: {:?}",
        tree.diagnostics().collect::<Vec<_>>()
    );
    assert!(out.join("main.ts").is_file(), "emitted flat under --out");
}

/// The entry point a new user is handed has to work exactly as typed.
///
/// `npm install -g @glyphlang/glyph && glyph init my-app && cd my-app &&
/// glyph run` is the four-command flow on the README and in `glyph init`'s own
/// closing line. The last command used to be a clap usage error, because `run`
/// required a PATH while `check` already defaulted to the current directory, so
/// the front door failed on its final step and the fix was knowing that `.` was
/// allowed.
///
/// This asserts the resolution the default depends on: from inside a
/// scaffolded project, `.` finds that project and its `src/main.glyph`, which
/// is what `glyph run` with no argument now passes.
#[test]
fn a_scaffolded_project_runs_from_its_own_directory_with_no_path() {
    let dir = unique_tmp();
    scaffold(&dir).expect("scaffold");

    // The resolution a bare `glyph run` depends on: a *project* directory runs
    // the `main.glyph` at its resolution root (D41), not one it does not have
    // at its top level. The scaffold puts the entry in `src/`, so a directory
    // form that ignored the marker would look for `<dir>/main.glyph` and report
    // that the project has no entry point.
    let src = glyph_cli::config::project_src(&dir).expect("the scaffold is a project root");
    assert_eq!(
        src,
        dir.join("src"),
        "the marker's src/ is the resolution root"
    );
    assert!(
        src.join("main.glyph").is_file(),
        "and it holds the entry the scaffolder wrote"
    );

}

/// A scaffolded project records which Glyph built it.
///
/// It used to pin `typescript` and `tsx` and not the compiler, so the one tool
/// that decides whether the source compiles at all was whatever happened to be
/// on each developer's PATH. Two people on one repository could get different
/// results from the same commit with nothing to compare, and the project
/// appeared in no dependency graph, because nothing recorded that it depended
/// on Glyph.
///
/// The pin tracks the compiler's own version, so a scaffold never asks for a
/// release older than the binary that wrote it: the `scripts` a given binary
/// emits are always satisfied by the version it pins.
#[test]
fn a_scaffold_pins_the_compiler_that_wrote_it() {
    let dir = unique_tmp();
    scaffold(&dir).expect("scaffold");

    let manifest = std::fs::read_to_string(dir.join("package.json")).expect("read manifest");
    let expected = format!("\"@glyphlang/glyph\": \"{}\"", env!("CARGO_PKG_VERSION"));
    assert!(
        manifest.contains(&expected),
        "the scaffold must pin its own compiler version, got:\n{manifest}"
    );
    // Exact, not a caret. `^0.1.72` accepts every later 0.1.x, and this line
    // ships new diagnostics in patch releases by policy, so a caret lets an
    // unrelated `npm install` turn a green build red. Moving the pin is
    // `glyph upgrade`.
    assert!(
        !manifest.contains("\"@glyphlang/glyph\": \"^"),
        "the compiler pin must not float across the 0.1.x line, got:\n{manifest}"
    );
    assert!(
        manifest.contains("\"typescript\"") && manifest.contains("\"tsx\""),
        "and still pin the TypeScript toolchain, got:\n{manifest}"
    );

}

/// The scaffold writes the two files a coding agent reads without being asked.
///
/// An agent dropped into a Glyph project used to see a manifest and a source
/// file, be told nothing about the compiler's analysis server, and reach for
/// grep. These assert the discovery path exists and points somewhere real.
#[test]
fn the_scaffold_tells_an_agent_where_the_reference_is() {
    let dir = unique_tmp();
    scaffold(&dir).expect("scaffold");

    let agents = std::fs::read_to_string(dir.join("AGENTS.md")).expect("AGENTS.md");
    assert!(
        agents.contains("glyph llms"),
        "AGENTS.md must name the offline reference"
    );
    assert!(
        agents.contains("glyph mcp"),
        "AGENTS.md must name the analysis server"
    );

    let mcp = std::fs::read_to_string(dir.join(".mcp.json")).expect(".mcp.json");
    let parsed: serde_json::Value =
        serde_json::from_str(&mcp).expect(".mcp.json must be valid JSON");
    // The compiler is a devDependency here, so after `npm install` it is in
    // `node_modules` and not on `PATH`: a bare `glyph` does not start.
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("package.json")).expect("package.json"),
    )
    .expect("package.json must be valid JSON");
    let package = "@glyphlang/glyph";
    let pin = manifest["devDependencies"][package]
        .as_str()
        .unwrap_or_else(|| panic!("the compiler is pinned: {manifest}"));
    assert!(glyph_cli::init::is_exact_version(pin), "{pin}");
    // npx with an unversioned spec and `-y` fetches the latest release when it
    // finds no install, which can disagree with the pin `glyph check` uses.
    let server = &parsed["mcpServers"]["glyph"];
    assert_eq!(server["command"], "npx");
    assert_eq!(
        server["args"],
        serde_json::json!(["-y", format!("{package}@{pin}"), "mcp"])
    );
}

/// `glyph agents` names the project's own exact pin, and this compiler's
/// version when the project pins a range or nothing.
#[test]
fn agent_files_start_the_server_at_the_projects_pinned_compiler() {
    use glyph_cli::init::scaffold_agent_files;

    let server_spec = |dir: &std::path::Path| -> String {
        let mcp = std::fs::read_to_string(dir.join(".mcp.json")).expect(".mcp.json");
        let parsed: serde_json::Value = serde_json::from_str(&mcp).expect("valid JSON");
        parsed["mcpServers"]["glyph"]["args"][1]
            .as_str()
            .expect("spec")
            .to_string()
    };
    let own = format!("@glyphlang/glyph@{}", env!("CARGO_PKG_VERSION"));

    let exact = unique_tmp();
    std::fs::create_dir_all(&exact).expect("mkdir");
    std::fs::write(
        exact.join("package.json"),
        "{ \"devDependencies\": { \"@glyphlang/glyph\": \"0.1.70\" } }\n",
    )
    .expect("write");
    let report = scaffold_agent_files(&exact, false).expect("agents");
    assert_eq!(server_spec(&exact), "@glyphlang/glyph@0.1.70");
    assert!(report.mcp_note.is_none());

    let range = unique_tmp();
    std::fs::create_dir_all(&range).expect("mkdir");
    std::fs::write(
        range.join("package.json"),
        "{ \"devDependencies\": { \"@glyphlang/glyph\": \"^0.1.70\" } }\n",
    )
    .expect("write");
    let report = scaffold_agent_files(&range, false).expect("agents");
    assert_eq!(server_spec(&range), own);
    assert!(report.mcp_note.expect("says why").contains("^0.1.70"));

    let unpinned = unique_tmp();
    std::fs::create_dir_all(&unpinned).expect("mkdir");
    let report = scaffold_agent_files(&unpinned, false).expect("agents");
    assert_eq!(server_spec(&unpinned), own);
    assert!(report.mcp_note.is_some());
}

/// `glyph upgrade` moves the MCP server's version with the pin, so the two
/// never name different compilers.
#[test]
fn upgrading_the_pin_moves_the_mcp_server_with_it() {
    let dir = unique_tmp();
    scaffold(&dir).expect("scaffold");
    let report = glyph_cli::upgrade::run(&dir, Some("0.1.1".to_string()), false, false)
        .unwrap_or_else(|e| panic!("upgrade: {e}"));
    assert!(report.mcp_updated.is_some());
    assert_eq!(
        std::fs::read_to_string(dir.join(".mcp.json")).expect(".mcp.json"),
        glyph_cli::init::mcp_json("0.1.1")
    );
}

/// Opening a scaffolded project in VS Code offers the Glyph extension.
///
/// Without a recommendation a new user opens `main.glyph` as plain text and has
/// to know the extension exists to go looking for it. VS Code, Cursor, Windsurf
/// and VSCodium all read `.vscode/extensions.json` and prompt to install what it
/// lists. The id has to be the published one or the prompt finds nothing.
#[test]
fn the_scaffold_recommends_the_editor_extension() {
    let dir = unique_tmp();
    scaffold(&dir).expect("scaffold");

    let raw = std::fs::read_to_string(dir.join(".vscode/extensions.json"))
        .expect(".vscode/extensions.json");
    let parsed: serde_json::Value =
        serde_json::from_str(&raw).expect("extensions.json must be valid JSON");
    assert_eq!(
        parsed["recommendations"],
        serde_json::json!(["chadetov.glyph-vscode"]),
        "{raw}"
    );

    // The recommendation only reaches a teammate if it is committed, so the
    // scaffold's own .gitignore must not hide it.
    let gitignore = std::fs::read_to_string(dir.join(".gitignore")).unwrap();
    assert!(
        !gitignore.lines().any(|l| l.contains(".vscode")),
        "the scaffold must not ignore .vscode/: {gitignore}"
    );

    // An existing recommendations file is the user's, and stays as it was.
    let edited = unique_tmp();
    std::fs::create_dir_all(edited.join(".vscode")).unwrap();
    std::fs::write(
        edited.join(".vscode/extensions.json"),
        "{ \"recommendations\": [\"other.ext\"] }\n",
    )
    .unwrap();
    let report = scaffold(&edited).expect("scaffold over an existing .vscode");
    assert!(report
        .skipped
        .contains(&edited.join(".vscode").join("extensions.json")));
    assert!(std::fs::read_to_string(edited.join(".vscode/extensions.json"))
        .unwrap()
        .contains("other.ext"));

}

/// The common case is a project that already exists, where `glyph init` would
/// refuse to touch anything. `glyph agents` covers it.
#[test]
fn agent_files_can_be_added_to_a_project_that_already_exists() {
    use glyph_cli::init::scaffold_agent_files;

    let dir = unique_tmp();
    std::fs::create_dir_all(&dir).expect("mkdir");
    std::fs::write(dir.join("package.json"), "{\"name\":\"legacy\"}\n").expect("write");

    let first = scaffold_agent_files(&dir, false).expect("first run");
    assert_eq!(first.created.len(), 2, "both files are new");
    assert!(dir.join("AGENTS.md").exists());
    assert!(dir.join(".mcp.json").exists());

    // Re-running must not clobber an AGENTS.md the project has since edited.
    std::fs::write(dir.join("AGENTS.md"), "hand written\n").expect("edit");
    let second = scaffold_agent_files(&dir, false).expect("second run");
    assert_eq!(
        second.created.len(),
        0,
        "nothing is rewritten without --force"
    );
    assert_eq!(second.skipped.len(), 2);
    assert_eq!(
        std::fs::read_to_string(dir.join("AGENTS.md")).unwrap(),
        "hand written\n",
        "an edited AGENTS.md survives"
    );

    // --force is the escape hatch, and it does replace.
    let third = scaffold_agent_files(&dir, true).expect("forced run");
    assert_eq!(third.created.len(), 2);
    assert!(std::fs::read_to_string(dir.join("AGENTS.md"))
        .unwrap()
        .contains("glyph llms"));
}

/// `glyph lsp` must tolerate `--stdio`.
///
/// `vscode-languageclient` appends it whenever the transport is named as stdio,
/// and rejecting it exits 2 before a single LSP message is read. VS Code retries
/// five times and then stops, so the whole extension is dead with an error that
/// names an argument the user never typed. The extension no longer sends it, but
/// other clients do, and an LSP server that refuses the flag every client sends
/// is broken for them.
#[test]
fn the_language_server_tolerates_the_stdio_flag_clients_send() {
    use std::io::{BufRead, BufReader, Write};

    let exe = env!("CARGO_BIN_EXE_glyph");
    for args in [vec!["lsp", "--stdio"], vec!["lsp"]] {
        let mut child = std::process::Command::new(exe)
            .args(&args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn glyph lsp");

        let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}"#;
        {
            let stdin = child.stdin.as_mut().expect("stdin");
            write!(stdin, "Content-Length: {}\r\n\r\n{}", body.len(), body).expect("write");
            stdin.flush().expect("flush");
        }

        // Read the header, then the body, rather than killing the child and
        // hoping its output survived: a debug build is slow enough that a fixed
        // sleep raced and reported an empty stdout as a failure to answer.
        let stdout = child.stdout.take().expect("stdout");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut r = BufReader::new(stdout);
            let mut header = String::new();
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                if line == "\r\n" {
                    break;
                }
                header.push_str(&line);
            }
            let n: usize = header
                .lines()
                .find_map(|l| l.strip_prefix("Content-Length: "))
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(0);
            let mut buf = vec![0u8; n];
            use std::io::Read;
            let _ = r.read_exact(&mut buf);
            let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
        });

        let answer = rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap_or_default();
        let _ = child.kill();
        let mut stderr = String::new();
        if let Some(mut e) = child.stderr.take() {
            use std::io::Read;
            let _ = e.read_to_string(&mut stderr);
        }
        // Reap it. A killed child that is never waited on is a zombie, and
        // clippy fails the build over it.
        let _ = child.wait();

        assert!(
            !stderr.contains("unexpected argument"),
            "`glyph {}` rejected an argument its clients send: {stderr}",
            args.join(" ")
        );
        assert!(
            answer.contains("serverInfo"),
            "`glyph {}` did not answer initialize. body: {answer} stderr: {stderr}",
            args.join(" ")
        );
    }
}
