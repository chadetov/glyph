//! `glyph init` — scaffold a runnable starter project.
//!
//! Writes a hello-world `src/main.glyph`, a `.types/` directory for ambient
//! declarations, a `package.json` carrying the `"glyph"` key (so `glyph publish`
//! works), a `.gitignore`, `AGENTS.md` and `.mcp.json` for coding agents, and
//! `.vscode/extensions.json` recommending the editor extension. Existing files
//! are never overwritten — they are reported as skipped — so `glyph init` is
//! safe to run in a non-empty directory.

use std::path::{Path, PathBuf};

/// What `scaffold` did.
pub struct InitReport {
    pub root: PathBuf,
    pub created: Vec<PathBuf>,
    pub skipped: Vec<PathBuf>,
    /// The entry file to run or build (`src/main.glyph`, or `src/lib.glyph` for a
    /// library), plus whether it is runnable (has a `main`).
    pub entry: PathBuf,
    pub runnable: bool,
    /// For `glyph agents`: the compiler version `.mcp.json` names, and where it
    /// came from, when it is not the project's own exact pin.
    pub mcp_note: Option<String>,
}

/// The starter shape `glyph init --template <T>` scaffolds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Template {
    /// A command-line program (`fn main` returning an exit code). The default.
    Cli,
    /// An HTTP server over `std/http`.
    Web,
    /// A library of `pub` functions with an `@example`, no `main`.
    Lib,
}

impl Template {
    pub fn parse(s: &str) -> Option<Template> {
        match s {
            "cli" => Some(Template::Cli),
            "web" => Some(Template::Web),
            "lib" => Some(Template::Lib),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub enum InitError {
    Io(String),
}

impl std::fmt::Display for InitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InitError::Io(m) => write!(f, "{m}"),
        }
    }
}

/// Toolchain versions pinned into a scaffolded project's `devDependencies`, so
/// `glyph run`/`build` (which shell out to `tsx`/`tsc`) resolve a consistent
/// TypeScript across a team. `typescript` tracks the major the compiler's own CI
/// type-checks against (the classic checker); `tsx` is the runner.
const SCAFFOLD_TYPESCRIPT: &str = "^6.0.0";
const SCAFFOLD_TSX: &str = "^4.19.0";

/// The compiler itself, pinned like any other build tool.
///
/// A scaffolded project used to record which TypeScript built it and not which
/// *Glyph* did, so the one tool that decides whether the source compiles at all
/// was whatever happened to be on each developer's PATH. Two people on the same
/// repository could get different results from the same commit and have nothing
/// to compare. Pinning it also means `npm install` is enough to build a checkout
/// (the `scripts` below resolve `glyph` from `node_modules/.bin`), so a
/// contributor needs no global install and CI needs no separate setup step.
///
/// Tracked against the compiler's own version so a scaffold never asks for a
/// release older than the binary that wrote it.
///
/// **Exact, not a caret.** A caret on a `0.x` version still floats the patch
/// (`^0.1.72` accepts every 0.1.x), and the stability policy says plainly that
/// 0.1.x releases may "reject code that previously compiled (that is usually the
/// point)". Those two together mean a scaffolded project's build can go red on
/// an `npm install` run for an unrelated reason, with no change to its source.
/// A caret advertises a semver compatibility this line does not offer, so the
/// pin is exact and moving it is `glyph upgrade`, a thing the developer does on
/// purpose.
const SCAFFOLD_GLYPH: &str = env!("CARGO_PKG_VERSION");

const MAIN_GLYPH: &str = "module main\n\
\n\
import std/io\n\
\n\
fn main(argv: Array<string>) -> number {\n\
\x20 io.println(\"hello from glyph\")\n\
\x20 return 0\n\
}\n";

const WEB_GLYPH: &str = "module main\n\
\n\
import std/http { listen, text, Request, Response }\n\
import std/net\n\
import std/result { Result, Ok, Err }\n\
import std/io\n\
\n\
async fn main(argv: Array<string>) -> number {\n\
\x20 // `listen` resolves once the port is bound, so the line below is only\n\
\x20 // printed when it is true, and a port already in use is a value here\n\
\x20 // rather than a throw. \"127.0.0.1\" accepts only local connections;\n\
\x20 // use \"0.0.0.0\" to accept from the network.\n\
\x20 return match await listen(\"127.0.0.1\", 8080, fn(req: Request) -> Result<Response, string> {\n\
\x20\x20\x20 Ok(text(200, \"hello from glyph\"))\n\
\x20 }) {\n\
\x20\x20\x20 Ok(server) => {\n\
\x20\x20\x20\x20\x20 io.println(\"listening on http://localhost:${number.to_string(net.port(server))}\")\n\
\x20\x20\x20\x20\x20 0\n\
\x20\x20\x20 },\n\
\x20\x20\x20 Err(e) => {\n\
\x20\x20\x20\x20\x20 io.eprintln(\"cannot listen: ${e.message}\")\n\
\x20\x20\x20\x20\x20 1\n\
\x20\x20\x20 },\n\
\x20 }\n\
}\n";

const LIB_GLYPH: &str = "module lib\n\
\n\
// A library module: `pub` functions are importable by other modules. There is\n\
// no `main`, so this package is built (`glyph build`), not run. The `@example`\n\
// is checked at build time.\n\
\n\
@example greet(\"world\") == \"hello, world\"\n\
pub fn greet(name: string) -> string {\n\
\x20 return \"hello, ${name}\"\n\
}\n";

const TYPES_README: &str = "# Type declarations for packages that ship none\n\
\n\
Most imports need nothing here. An npm package that ships its own types (`zod`,\n\
`date-fns`) or has an `@types/...` package installed (`@types/react`) is typed\n\
from your `node_modules`: the build points `tsc` at it, and the package's own\n\
declarations check your calls. The common Node builtins are typed out of the box.\n\
\n\
This directory is for a package that ships no types and has no `@types/...`.\n\
Write a `declare module \"name\" { ... }` file for it here; anything matching\n\
`.types/**/*.d.ts` is auto-discovered when you build. For a worked example, see\n\
<https://github.com/chadetov/glyph/blob/main/docs/guide/external-imports.md>.\n\
\n\
Module declarations only. A `declare var`, `declare function` or `declare class`\n\
here is a global, and Glyph resolves names from modules, so the global satisfies\n\
`tsc` and stays invisible to Glyph: using it is `[E0103] unresolved name`. A host\n\
global the standard library does not wrap is a gap in the standard library, so\n\
file it and it gets a typed wrapper the way timers and WebSocket did.\n";

/// The file coding agents read on their own before touching a project.
///
/// It is deliberately short. Restating the language here would create a second
/// source of truth that goes stale against the compiler, so this says what the
/// project is and names the one command that prints the core guide.
const AGENTS_MD: &str = "# Working in this project\n\
\n\
This is a Glyph project. Glyph is a statically typed language that compiles to\n\
TypeScript, and it is stricter than TypeScript on purpose.\n\
\n\
## Read this first\n\
\n\
```sh\n\
glyph llms\n\
```\n\
\n\
That prints the core guide to stdout, offline: how to work, when to ask each\n\
compiler tool, the rules that trip people most, and the common errors. Read it\n\
before writing Glyph rather than inferring the syntax from the TypeScript it\n\
resembles, because the places it differs are the places a guess compiles into\n\
something you did not mean. `glyph llms --topic <name>` prints one section of\n\
the full reference, and `glyph llms --list-topics` lists them.\n\
\n\
## Ask the compiler instead of searching\n\
\n\
`glyph mcp` runs a Model Context Protocol server over stdio that answers from\n\
the compiler's own analysis: diagnostics, the type at a cursor, definition,\n\
references, symbols, and every match site over a tagged union. `.mcp.json` in\n\
this directory registers it, so an agent that reads that file gets the tools\n\
without any setup.\n\
\n\
Before adding a variant to a union, ask `glyph_variants` which sites handle it.\n\
The ones it calls `has_catch_all` keep compiling and route the new variant into\n\
`else`, so nothing tells you they are now wrong.\n\
\n\
Prefer those tools over grep when the question is semantic. Grep finds text that\n\
matches; the compiler resolved every name to emit the program, so its answer is\n\
complete rather than a list of things that looked right.\n\
\n\
## Commands\n\
\n\
```sh\n\
glyph check src          # typecheck, no output written\n\
glyph build src --out dist\n\
glyph run                # build and run the entry point\n\
glyph fmt src            # format\n\
glyph --explain E0200    # what a diagnostic code means\n\
glyph --update           # update the installed compiler (not npm)\n\
glyph upgrade            # move this project's pinned version\n\
```\n\
\n\
## The generated TypeScript is not the source\n\
\n\
`dist/` is output. Do not edit it and do not read it to work out what a program\n\
means. If a diagnostic sends you to generated TypeScript, that is worth\n\
reporting as a bug in the diagnostic.\n";

/// Registers the compiler's MCP server for any agent that reads `.mcp.json`,
/// at exactly `version`.
///
/// Through `npx`, because the scaffold pins the compiler in `devDependencies`
/// and `npm install` puts it in `node_modules`, not on `PATH`: a bare `glyph`
/// failed to start with `ENOENT`. The full package name, because `glyph` on npm
/// is another package.
///
/// The spec carries the project's exact pin. npx uses the project's install
/// when it is that version, and otherwise fetches that version, so the server
/// always answers as the compiler `glyph check` runs. An unversioned spec with
/// `-y` would fetch the latest release whenever no install is found, which is
/// any time the client starts the server outside the project or before
/// `npm install`, and the latest release may disagree with the pinned one.
/// `-y` answers the install prompt npx raises in that case; the client owns
/// stdin. `glyph upgrade` moves this pin with the one in `package.json`.
///
/// npx rather than `node_modules/.bin/glyph`: that path is relative to a
/// working directory the client chooses, and does not exist before
/// `npm install`.
pub fn mcp_json(version: &str) -> String {
    format!(
        "{{\n\
\x20 \"mcpServers\": {{\n\
\x20\x20\x20 \"glyph\": {{\n\
\x20\x20\x20\x20\x20 \"command\": \"npx\",\n\
\x20\x20\x20\x20\x20 \"args\": [\"-y\", \"{package}@{version}\", \"mcp\"]\n\
\x20\x20\x20 }}\n\
\x20 }}\n\
}}\n",
        package = crate::registry::PACKAGE
    )
}

/// True for one exact npm version (`0.1.302`, `0.2.0-rc.1`), false for a range
/// (`^0.1.302`, `~0.1`, `>=0.1.0`, `*`, `latest`) or anything else.
pub fn is_exact_version(v: &str) -> bool {
    let core_end = v.find(['-', '+']).unwrap_or(v.len());
    let (core, rest) = v.split_at(core_end);
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        && rest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.'))
}

/// Recommends the Glyph editor extension. VS Code reads this file when the
/// folder opens and offers to install what it lists; Cursor, Windsurf and
/// VSCodium read the same file. Without it a new user opens a `.glyph` file as
/// plain text and has to know the extension exists to find it.
const VSCODE_EXTENSIONS_JSON: &str = "{\n\
\x20 \"recommendations\": [\"chadetov.glyph-vscode\"]\n\
}\n";

const GITIGNORE: &str = "dist/\n\
node_modules/\n";

/// Scaffold a starter project into `dir` (created if absent). The npm package
/// name is derived from the directory name. `Template::Cli` is the default shape.
pub fn scaffold(dir: &Path) -> Result<InitReport, InitError> {
    scaffold_template(dir, Template::Cli)
}

/// Scaffold the given starter `template` into `dir`.
pub fn scaffold_template(dir: &Path, template: Template) -> Result<InitReport, InitError> {
    crate::outfile::create_dirs_below(dir, &dir.join("src").join(".types"))
        .map_err(|e| InitError::Io(format!("cannot create {}: {e}", dir.display())))?;
    crate::outfile::create_dirs_below(dir, &dir.join(".vscode"))
        .map_err(|e| InitError::Io(format!("cannot create {}: {e}", dir.display())))?;

    // The entry file, its content, and whether the package is run or built.
    let (entry_name, entry_content, runnable) = match template {
        Template::Cli => ("main.glyph", MAIN_GLYPH, true),
        Template::Web => ("main.glyph", WEB_GLYPH, true),
        Template::Lib => ("lib.glyph", LIB_GLYPH, false),
    };
    // `glyph run --`, not `glyph run`: npm appends `npm start -- in.json` as
    // `glyph run in.json`, which names `in.json` as the program to run. With
    // the separator in the script, npm's arguments land after it and reach
    // the program's `main(argv)` (G282).
    let start_script = if runnable {
        {
            let _ = entry_name;
            "glyph run --".to_string()
        }
    } else {
        "glyph build src --out dist".to_string()
    };

    let name = project_name(dir);
    let package_json = format!(
        "{{\n\
\x20 \"name\": \"{name}\",\n\
\x20 \"version\": \"0.1.0\",\n\
\x20 \"private\": true,\n\
\x20 \"scripts\": {{\n\
\x20\x20\x20 \"start\": \"{start_script}\",\n\
\x20\x20\x20 \"build\": \"glyph build src --out dist\"\n\
\x20 }},\n\
\x20 \"glyph\": {{\n\
\x20\x20\x20 \"src\": \"src\"\n\
\x20 }},\n\
\x20 \"devDependencies\": {{\n\
\x20\x20\x20 \"@glyphlang/glyph\": \"{SCAFFOLD_GLYPH}\",\n\
\x20\x20\x20 \"typescript\": \"{SCAFFOLD_TYPESCRIPT}\",\n\
\x20\x20\x20 \"tsx\": \"{SCAFFOLD_TSX}\"\n\
\x20 }}\n\
}}\n"
    );

    let entry = dir.join("src").join(entry_name);
    let mcp = mcp_json(SCAFFOLD_GLYPH);
    let files: [(PathBuf, &str); 7] = [
        (entry.clone(), entry_content),
        (
            dir.join("src").join(".types").join("README.md"),
            TYPES_README,
        ),
        (dir.join("package.json"), package_json.as_str()),
        (dir.join(".gitignore"), GITIGNORE),
        // An agent dropped into a Glyph project used to see a manifest and a
        // source file, be told nothing about a compiler-backed analysis server,
        // and reach for grep. These two files are what agents already read
        // without being asked.
        (dir.join("AGENTS.md"), AGENTS_MD),
        (dir.join(".mcp.json"), mcp.as_str()),
        (
            dir.join(".vscode").join("extensions.json"),
            VSCODE_EXTENSIONS_JSON,
        ),
    ];

    let mut created = Vec::new();
    let mut skipped = Vec::new();
    for (path, contents) in files {
        // A symbolic link at a scaffold path, or at a folder between the
        // project and it, is never written through (G963). A dangling one
        // reads as absent to `exists`, and is refused here.
        if path.exists() {
            skipped.push(path);
            continue;
        }
        crate::outfile::refuse_links_below(dir, &path).map_err(|e| InitError::Io(e.to_string()))?;
        std::fs::write(&path, contents)
            .map_err(|e| InitError::Io(format!("cannot write {}: {e}", path.display())))?;
        created.push(path);
    }

    Ok(InitReport {
        root: dir.to_path_buf(),
        created,
        skipped,
        entry,
        runnable,
        mcp_note: None,
    })
}

/// What the `package.json` already in `dir` lacks of what a scaffolded one has,
/// as text for the user, or `None` when it lacks nothing. `scaffold` never
/// edits an existing manifest, so without this the project looks complete.
pub fn missing_from_manifest(dir: &Path) -> Option<String> {
    let path = dir.join("package.json");
    let manifest = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
    let Some(manifest) = manifest else {
        return Some(format!("{} could not be read as JSON", path.display()));
    };
    let mut missing = Vec::new();
    if manifest.get("glyph").is_none() {
        missing.push("add `\"glyph\": { \"src\": \"src\" }` to it to mark the project".to_string());
    }
    let has = |package: &str| {
        ["dependencies", "devDependencies"]
            .iter()
            .any(|key| manifest[key].get(package).is_some())
    };
    let packages: Vec<String> = [
        ("@glyphlang/glyph", SCAFFOLD_GLYPH),
        ("typescript", SCAFFOLD_TYPESCRIPT),
        ("tsx", SCAFFOLD_TSX),
    ]
    .iter()
    .filter(|(package, _)| !has(package))
    .map(|(package, version)| format!("\"{package}@{version}\""))
    .collect();
    if !packages.is_empty() {
        missing.push(format!(
            "run `npm install --save-dev --save-exact {}` for the toolchain",
            packages.join(" ")
        ));
    }
    (!missing.is_empty()).then(|| format!("{} was kept; {}", path.display(), missing.join(", and ")))
}

/// A filesystem-safe npm package name derived from the directory name.
fn project_name(dir: &Path) -> String {
    let raw = dir
        .canonicalize()
        .ok()
        .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))
        .or_else(|| dir.file_name().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_default();
    let sanitized: String = raw
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = sanitized.trim_matches('-');
    if trimmed.is_empty() {
        "glyph-app".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Write just the two agent-facing files into an existing project.
///
/// The scaffold covers a new project, but the common case is someone who ran
/// `npm install @glyphlang/glyph` in a directory that already has code. Without
/// this they would have to know these files exist and hand-write them.
///
/// `.mcp.json` names the version `package.json` beside it pins, when that is one
/// exact version, so the server agrees with the project's `glyph check`. When
/// the pin is a range or absent, it names this compiler's own version: a range
/// names no single compiler, and `@glyphlang/glyph` with no version would fetch
/// whatever is latest.
pub fn scaffold_agent_files(dir: &Path, force: bool) -> Result<InitReport, InitError> {
    let pin = std::fs::read_to_string(dir.join("package.json"))
        .ok()
        .and_then(|m| crate::upgrade::find_pin(&m).map(|(v, _)| v));
    let (version, mcp_note) = match pin {
        Some(v) if is_exact_version(&v) => (v, None),
        Some(range) => (
            SCAFFOLD_GLYPH.to_string(),
            Some(format!(
                "package.json asks for `{}` `{range}`, which is a range, so .mcp.json \
                 names this compiler's version, {SCAFFOLD_GLYPH}. Pin an exact version \
                 (`glyph upgrade --to <version>`) and rerun with --force to match it",
                crate::registry::PACKAGE
            )),
        ),
        None => (
            SCAFFOLD_GLYPH.to_string(),
            Some(format!(
                "package.json does not pin `{}`, so .mcp.json names this compiler's \
                 version, {SCAFFOLD_GLYPH}",
                crate::registry::PACKAGE
            )),
        ),
    };
    let mcp = mcp_json(&version);
    let files: [(PathBuf, &str); 2] = [
        (dir.join("AGENTS.md"), AGENTS_MD),
        (dir.join(".mcp.json"), mcp.as_str()),
    ];

    let mut created = Vec::new();
    let mut skipped = Vec::new();
    for (path, contents) in files {
        if path.exists() && !force {
            skipped.push(path);
            continue;
        }
        crate::outfile::refuse_links_below(dir, &path).map_err(|e| InitError::Io(e.to_string()))?;
        std::fs::write(&path, contents)
            .map_err(|e| InitError::Io(format!("cannot write {}: {e}", path.display())))?;
        created.push(path);
    }

    Ok(InitReport {
        root: dir.to_path_buf(),
        created,
        skipped,
        entry: dir.join("AGENTS.md"),
        runnable: false,
        mcp_note,
    })
}

