//! A minimal Model Context Protocol (MCP) server exposing Glyph's language
//! analysis to a coding agent as tools. It speaks JSON-RPC 2.0 over stdio with
//! newline-delimited messages (the MCP stdio transport), and reuses the pure
//! `crate::analysis` queries (hover, go-to-definition, workspace references,
//! symbol search, diagnostics) so the agent surface is a thin adapter over the
//! same semantics the editor path uses, not a second implementation. Two
//! tools have no editor counterpart: `glyph_variants` and `glyph_impact`, both
//! answering from project-wide relations the checker writes as it types each
//! file rather than from a position in a buffer.
//!
//! Unlike the language server, this one keeps a salsa database per project
//! (see `Server`), so a repeated whole-project query costs a directory walk
//! instead of re-parsing every file. The two servers share the analysis
//! *functions* but not the database, because they disagree about what is
//! authoritative: the editor's truth is the unsaved buffer it sent in
//! `didChange`, this server's is what is on disk, and a `SourceFile` holds one
//! text. Handing disk to the language server would overwrite a dirty buffer
//! with stale bytes.
//!
//! Positions are LSP-style: 0-based `line` and a 0-based UTF-16 `character`.
//! Paths in tool arguments are relative to the project root (or absolute); paths
//! in results are reported relative to the root when possible.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};

use glyph_db::{
    project_match_coverage, CompilerDb, CoverageTypeRef, Db, DeclIndex, EventSink,
    ProjectCoverageSite, SalsaDeclTy, SourceFile,
};
use glyph_resolver::{
    build_prelude, collect_module_symbols, resolve_module, DeclKey, ModuleGraph, Prelude,
    ResolvedModule, StdlibStubs, SymbolId, SymbolKind,
};
use glyph_typechecker::{
    display_ty, imported_decl_chain_end, imported_interface_chain_end, prelude_container, declared_record_fields, Assignability,
    CoverageSiteRef, CoverageState, CoverageTypeName, DeclTyResolver, FieldAccess, FieldOwner,
    FieldSite, FnParam, Lowerer, Primitive, RecordField, Ty, TypeMap,
};

use crate::analysis::{
    analyze_full, call_argument_spans, enclosing_decl_name, extern_ts_escape,
    global_relations_in, jsx_component_tags, module_outline, outline_of, relations_at,
    symbol_target_at, visit_component_elements, Definition, JsxTag, LineIndex, OutlineSymbol,
    RelatedSpan, Relation, SymbolTarget,
};
use crate::{collect_glyph_files, module_path_of};

mod signatures;

/// The MCP protocol revision this server implements.
const PROTOCOL_VERSION: &str = "2024-11-05";

/// How many project databases stay live at once, least-recently-used evicted.
///
/// A database retains roughly 35x the source it analyzed (39.5 MB of memo for
/// 1.1 MB of `.glyph` on the examples tree) and `glyph-db` evicts nothing on
/// its own, so an unbounded map is a leak in a server that runs for as long as
/// the agent session does.
const MAX_LIVE_DATABASES: usize = 4;

/// One file the database knows about: its salsa input and the module path that
/// names it inside its project.
struct ProjectFile {
    module_path: String,
    file: SourceFile,
}

/// One project's incremental database, plus the disk state it was built from.
///
/// Keyed by *project* root rather than by the server's root because module
/// paths are counted per project (D41): merging two projects into one
/// `ProjectFiles` would merge their module namespaces, so a sibling `lib` in
/// one project would answer an `import lib` in the other.
struct Project {
    root: PathBuf,
    db: CompilerDb,
    /// The project's members: absolute path → the database's handle, for every
    /// `.glyph` file the directory walk reaches. The walk is what defines
    /// membership, and this set is what every query answers from.
    files: BTreeMap<PathBuf, ProjectFile>,
    /// The file the current call asked about, when the walk does not reach it.
    ///
    /// A `.glyph` file under a dot directory, `target/`, or `node_modules/` is
    /// not a member of the project. Answering a question asked *about* one of
    /// them from its own contents is fine, since the caller named it; making it
    /// a member is not. It used to be force-inserted into `files`, where it
    /// stayed for the life of the database, so a later question about a
    /// *different* file answered differently for having been asked — and
    /// answered differently again once the LRU evicted the database and the
    /// walk rebuilt it without the intruder. This slot holds one file, is
    /// rewritten by every refresh, and never reaches `files` or `entries`.
    outsider: Option<(PathBuf, ProjectFile)>,
    /// The entry list last pushed to the database, so `set_project` fires only
    /// when the set actually changed (see `refresh`).
    entries: Vec<(String, SourceFile)>,
    /// The scratch input `glyph_assignable` writes a probe module into, made
    /// once and rewritten per call.
    ///
    /// Deliberately outside `files` and outside `entries`: it holds a copy of
    /// some member's text with two type aliases appended, and a second file
    /// claiming that module path would answer another module's `import`. It
    /// is an input rather than an out-of-band parse so that the resolver, the
    /// lowerer and the `DeclTyResolver` behind it are the ones the checker
    /// runs with, and so the probe's own declaration indices are the ones its
    /// resolver hands out.
    probe: Option<SourceFile>,
    /// The `glyph` key governing this root (D74), re-read on every refresh,
    /// so an edit to `package.json` is in the next answer without a restart.
    config: crate::project_config::ProjectConfig,
}

impl Project {
    fn new(root: PathBuf, sink: Option<&EventSink>) -> Self {
        let db = match sink {
            Some(sink) => CompilerDb::with_event_sink(
                build_prelude(),
                Arc::new(StdlibStubs::new()),
                Arc::clone(sink),
            ),
            None => CompilerDb::with_default_stdlib(),
        };
        Self {
            root,
            db,
            files: BTreeMap::new(),
            outsider: None,
            entries: Vec::new(),
            probe: None,
            config: crate::project_config::ProjectConfig::default(),
        }
    }

    /// Put `text` into the probe input and hand back its handle. The input is
    /// created once per database and rewritten afterwards, so a repeated call
    /// with the same text writes nothing and re-executes no query.
    fn write_probe(&mut self, text: String) -> SourceFile {
        match self.probe {
            Some(file) => {
                self.db.set_file_text(file, text);
                file
            }
            None => {
                let file = SourceFile::new(&self.db, PROBE_VIRTUAL_PATH.to_string(), text);
                self.probe = Some(file);
                file
            }
        }
    }

    /// Bring the database back in line with what is on disk, then hand back a
    /// read-only view of it.
    ///
    /// Every `.glyph` file under the project root is re-read and compared, on
    /// every call. There is no watcher and no mtime heuristic: the walk costs
    /// about 4 ms warm and the reads about 5 ms against a query that used to
    /// cost 169 ms, and the walk is also what notices a file that did not exist
    /// when the server started.
    ///
    /// The candidate set is the walk, plus the members the database already
    /// holds so a file that has been deleted is noticed and dropped. `target`
    /// is not in it: when the walk does not reach `target` it is loaded into
    /// `outsider` instead, for this call only.
    ///
    /// **The comparison is the whole point.** salsa 0.28 does not backdate an
    /// input write: writing byte-identical text still opens a new revision and
    /// forces every dependent query to re-execute. A refresh that wrote
    /// unconditionally would miss on every call forever while looking exactly
    /// like a cache, and would be slower than the code it replaced, because it
    /// would pay the reads on top of the full analysis. `CompilerDb::set_file_text`
    /// holds that comparison now. The same applies to `set_project`, which is
    /// written only when the entry set changes.
    fn refresh(&mut self, target: &Path) {
        self.config = crate::project_config::load_project_config(&self.root);
        // The installed `@types/react` decides whether React's hooks are typed
        // (G257, D82). Re-read on every refresh, like the files: an `npm
        // install` between two questions changes the answer, and an unchanged
        // version writes nothing.
        self.db.set_react_types_from(&self.root);
        let mut walked = Vec::new();
        collect_glyph_files(&self.root, &mut walked);
        let mut candidates: BTreeSet<PathBuf> = walked.into_iter().collect();
        // Members the database already holds are re-read too, so a file the
        // walk no longer reaches is re-checked rather than left frozen.
        candidates.extend(self.files.keys().cloned());

        let mut next: BTreeMap<PathBuf, ProjectFile> = BTreeMap::new();
        for path in candidates {
            let Some(module_path) = module_path_of(&self.root, &path) else {
                continue;
            };
            // An unreadable path is a deleted (or never-present) file: leaving
            // it out of `next` is what drops it from the entry list.
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let existing = self.files.remove(&path);
            next.insert(path, load(&mut self.db, existing, module_path, text));
        }
        self.files = next;
        self.load_outsider(target);

        let entries: Vec<(String, SourceFile)> = self
            .files
            .values()
            .map(|f| (f.module_path.clone(), f.file))
            .collect();
        if entries != self.entries {
            self.db.set_project(entries.clone());
            self.entries = entries;
        }
    }

    /// Load `target` into the `outsider` slot when the walk does not reach it,
    /// so the question asked about it can be answered from its own contents.
    ///
    /// The slot is rewritten on every refresh, so a non-member file is readable
    /// exactly while it is the file being asked about. It is deliberately kept
    /// out of `entries`: a non-member must not answer another module's
    /// `import`, any more than it should turn up in another file's references.
    fn load_outsider(&mut self, target: &Path) {
        if self.files.contains_key(target) {
            // A member. The slot must not hold a second handle on the same
            // path, or every occurrence in it would be reported twice.
            self.outsider = None;
            return;
        }
        let Some(module_path) = module_path_of(&self.root, target) else {
            self.outsider = None;
            return;
        };
        let Ok(text) = std::fs::read_to_string(target) else {
            self.outsider = None;
            return;
        };
        // Reuse the handle when the same file is asked about again, so a repeat
        // call still writes nothing and executes no queries.
        let existing = match self.outsider.take() {
            Some((p, pf)) if p == target => Some(pf),
            _ => None,
        };
        let file = load(&mut self.db, existing, module_path, text);
        self.outsider = Some((target.to_path_buf(), file));
    }

    /// The handle for the file this call is about: a member, or the outsider
    /// slot the refresh just loaded it into. `None` only for a path the
    /// refresh could not read at all.
    fn queried(&self, target: &Path) -> Option<&ProjectFile> {
        self.files.get(target).or_else(|| {
            self.outsider
                .as_ref()
                .filter(|(p, _)| p == target)
                .map(|(_, f)| f)
        })
    }

    /// Every file this call may read, in path order: the project's members,
    /// plus the queried file when the walk does not reach it.
    fn searched(&self) -> Vec<(&Path, &ProjectFile)> {
        let mut files: Vec<(&Path, &ProjectFile)> = self
            .files
            .iter()
            .map(|(p, f)| (p.as_path(), f))
            .collect();
        if let Some((p, f)) = &self.outsider {
            files.push((p.as_path(), f));
            files.sort_by(|a, b| a.0.cmp(b.0));
        }
        files
    }
}

/// Put `text` into the database under `module_path`, reusing `existing`'s salsa
/// input when the file already had one.
///
/// `set_file_text` is what makes a write of unchanged bytes free; the reason it
/// has to be is on that method.
fn load(
    db: &mut CompilerDb,
    existing: Option<ProjectFile>,
    module_path: String,
    text: String,
) -> ProjectFile {
    match existing {
        Some(existing) => {
            db.set_file_text(existing.file, text);
            existing
        }
        None => {
            let file = SourceFile::new(&*db, module_path.clone(), text);
            ProjectFile { module_path, file }
        }
    }
}

/// The MCP server's state across calls: the root it was started on and the
/// live project databases, most-recently-used first.
pub struct Server {
    root: PathBuf,
    projects: Vec<Project>,
    /// Set only by tests, which use it to prove a repeat call executed no
    /// queries. `None` in the shipped server, where salsa installs no callback.
    sink: Option<EventSink>,
}

/// The server root, canonicalized once so every later comparison has both sides
/// in the same spelling.
///
/// `read_file` canonicalizes the path it is handed, and a project root is found
/// by walking up from that path, so a root left in its original spelling
/// compares against something it can never match. On macOS this is not an edge
/// case: a temporary directory under `/var` canonicalizes to `/private/var`, so
/// every membership test fails and every file becomes a non-member.
///
/// Falls back to the given path when it cannot be resolved, because a root that
/// does not exist yet is the caller's problem to report, not this function's to
/// panic on.
fn canonical_root(root: PathBuf) -> PathBuf {
    std::fs::canonicalize(&root).unwrap_or(root)
}

impl Server {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root: canonical_root(root),
            projects: Vec::new(),
            sink: None,
        }
    }

    /// A server whose databases report every salsa event to `sink`.
    #[cfg(test)]
    fn with_event_sink(root: PathBuf, sink: EventSink) -> Self {
        Self {
            root: canonical_root(root),
            projects: Vec::new(),
            sink: Some(sink),
        }
    }

    /// The database for the project rooted at `project_root`, refreshed from
    /// disk and moved to the front of the LRU. `target` is the file the caller
    /// is asking about; it is guaranteed to be in the returned database when it
    /// is readable and under the project root.
    fn project(&mut self, project_root: &Path, target: &Path) -> &Project {
        self.project_mut(project_root, target)
    }

    /// The same database, borrowed mutably. Only `glyph_assignable` needs it:
    /// it writes a probe module into the database as an input.
    fn project_mut(&mut self, project_root: &Path, target: &Path) -> &mut Project {
        match self.projects.iter().position(|p| p.root == project_root) {
            Some(i) => {
                let project = self.projects.remove(i);
                self.projects.insert(0, project);
            }
            None => {
                let project = Project::new(project_root.to_path_buf(), self.sink.as_ref());
                self.projects.insert(0, project);
                self.projects.truncate(MAX_LIVE_DATABASES);
            }
        }
        let project = &mut self.projects[0];
        project.refresh(target);
        project
    }
}

/// Run the MCP server over stdio until stdin closes. `root` is the project root
/// used for workspace queries (references, symbols) and to resolve relative file
/// paths in tool arguments.
pub fn run_stdio(root: PathBuf) {
    let mut server = Server::new(root);
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();
    // The stdio transport frames each JSON-RPC message as one line.
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Some(resp) = handle(&req, &mut server) {
            // `to_string` escapes any newline inside a string, so the message is
            // a single line as the transport requires.
            let s = serde_json::to_string(&resp).unwrap_or_default();
            if writeln!(out, "{s}").is_err() || out.flush().is_err() {
                break;
            }
        }
    }
}

/// Answer one tool call against a fresh server rooted at `root`, with no
/// transport in the way.
///
/// `glyph query` is the only caller. It exists so an agent with no MCP client
/// reaches the same `call_tool` an MCP client reaches, rather than a second
/// implementation of each question that would answer differently the first
/// time one of them was extended. `Ok` is the tool's JSON; `Err` is the
/// refusal an MCP client would receive as `isError`.
pub fn call_tool_once(root: PathBuf, tool: &str, arguments: Value) -> Result<String, String> {
    let mut server = Server::new(root);
    call_tool(&json!({ "name": tool, "arguments": arguments }), &mut server)
}

/// Dispatch one JSON-RPC message. Returns the response for a request, or `None`
/// for a notification (no `id`) or a message we do not answer.
fn handle(req: &Value, server: &mut Server) -> Option<Value> {
    let method = req.get("method")?.as_str()?;
    let id = req.get("id").cloned();
    match method {
        "initialize" => Some(ok(id?, initialize_result())),
        "tools/list" => Some(ok(id?, json!({ "tools": tool_specs() }))),
        "tools/call" => {
            let id = id?;
            let params = req.get("params").cloned().unwrap_or(Value::Null);
            let (text, is_error) = match call_tool(&params, server) {
                Ok(t) => (t, false),
                Err(e) => (e, true),
            };
            Some(ok(
                id,
                json!({ "content": [text_content(&text)], "isError": is_error }),
            ))
        }
        // `notifications/initialized` and any other notification: no response.
        _ => id.map(|id| err(id, -32601, "method not found")),
    }
}

/// What the client is told about this server before it calls anything.
///
/// The `instructions` string is the only channel that reaches an agent without
/// it choosing to read something first: clients put it in the model's context
/// at connect time. That matters more than it sounds. `glyph --update` has been
/// in the bootstrap since it shipped, and the next agent that needed to update
/// Glyph still reached for npm, because nothing put the command in front of it
/// at the moment it was deciding. Documentation that has to be found does not
/// carry; this does.
///
/// Keep it short. It is spent from every conversation's budget whether or not
/// the agent uses a tool.
pub fn instructions() -> &'static str {
    concat!(
        "Glyph is a statically typed language that compiles to TypeScript. ",
        "This server answers from the compiler's own analysis, so prefer it ",
        "over grep for any semantic question: grep finds text that matches, ",
        "the compiler resolved every name to emit the program.\n\n",
        "Before changing a declaration, call `glyph_impact` with the entity's ",
        "`module::name` and the change you are about to make. It answers per ",
        "site, and `ABSORBS` is the verdict to read first: the site keeps ",
        "compiling and stops being right, so nothing else will tell you. ",
        "`glyph_variants` with `proposed_variant` is the same question ",
        "narrowed to one union's match sites.\n\n",
        "Run `glyph llms` for the language reference, and `glyph llms --json` ",
        "for the same knowledge as data: every diagnostic code with a wrong ",
        "program that draws it, the prelude and stdlib signatures, the ",
        "language decisions, and each tool here in full. Both work offline. ",
        "Read one before writing Glyph rather than inferring the syntax from ",
        "the TypeScript it resembles.\n\n",
        "To update: `glyph --update` moves this installed compiler to the ",
        "newest release. `glyph upgrade` is the different one, moving a ",
        "project's pinned version in package.json."
    )
}

fn initialize_result() -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": "glyph-mcp", "version": env!("CARGO_PKG_VERSION") },
        "instructions": instructions(),
    })
}


// ============================================================================
// The manual
// ============================================================================
//
// Every tool's full field-by-field text, verbatim. It used to be the tool's
// `description`, which a client pays for in every session whether it calls the
// tool or not: eleven descriptions came to 31,446 bytes and a `tools/list`
// reply to 45,509, before a single question was asked. The descriptions carry
// the contract now and point here for the rest, and nothing was deleted to do
// it: what follows is the text that was in them.

const DIAGNOSTICS_MANUAL: &str = "Every diagnostic the compiler reports for one file, checked inside its project. The answer is `{ path, module, project_root, member, diagnostics, unindexed, not_run }`, and each entry of `diagnostics` is the structured diagnostic `glyph check --json` prints, field for field, from the same type: `code`, `severity` (`error` or `warning`), `message`, `help`, `note`, `file` (the module half of the file's identity, the same spelling `entity` is counted from), `range` (1-based `line` and `col`, with the byte `offset`), `stage` (`parse`, `collect`, `import`, `resolve`, `typecheck`, `lint`, `emit`, `config`), and `entity`, the `module::name` declaration the diagnostic sits in or null when there is none. An exhaustiveness error also carries `union` and `missing_variants`, which address the union rather than describing it: `union.name` is what `glyph_variants` takes and `union.declaration` is what `glyph_impact` takes, so the repair continues without a regex over the message. The file is checked in its project, so a non-exhaustive match over an imported union, a wrong field on an imported record, and an unknown export are all answered the way the compiler answers them; a reading of the file on its own reports none of the three, and reports the import of a variant the missing arms would have named as unused. Coverage is stated on the answer. `member` is false for a file the project walk does not reach (a dot directory, `target/`, `node_modules/`), which is still checked from its own contents against the project's modules, with `member_detail` saying so. `unindexed` names the project files that could not be read, one by one, because a sibling that does not parse declares nothing this file's check can see. `not_run` names the three checks `glyph check` makes and this does not: `tsc`, which reads emitted TypeScript on disk; `E0104`, an import naming no module, where telling a mistyped sibling from an installed package needs the build's view of `node_modules`; and `E0400`, a failing `@example` or `@doc @run`, which is decided by emitting the project and running the example rather than by reading it. A banned import (E0115) is reported against the bans in the project's `package.json`, which is re-read on every call. A malformed `glyph` key in that manifest (E0116) is in every file's answer, with `file` naming the manifest from the project root (`../package.json` under `src/`), `module` and `entity` null, and `stage` `config`. A file that does not parse answers with its parse error alone, since every stage after it needs an AST. A path that is not a readable `.glyph` file is an error rather than an empty answer.";

const HOVER_MANUAL: &str = "The type at a position in a Glyph file, read inside the file's project. It answers an expression, a declaration's own name, a parameter, a written annotation, a tagged-union variant (as the syntax that constructs it) and a local binding at its definition site. A name declared in another module answers too, from that module's own lowered declaration rather than from the import binding: the binding inside `import m { N }`, an imported function where it is called (named or through a namespace), an imported variant used as a value, an imported annotated `const`, and a field read off an imported record. `null` where the compiler holds no type for the position: a keyword, a literal, whitespace, an unannotated `const` whose initializer the checker cannot type (an npm value, an `extern_ts` result), and a namespace import binding, which names a module rather than a declaration.";

const DEFINITION_MANUAL: &str = "Where the name at a position is defined (a file path and range), following imports across modules, with the `module::name` `entity` it names so the answer chains into the other tools. One declaration has one answer whichever way it is imported: `Button` under `import ui { Button }`, the member half of `ui.Button` under `import ui` or `import ui as u` (in value position, in type position as `ui.Props`, and in both tags of a `<ui.Button>` element) all answer the declaration in `ui`. The namespace itself (`ui` in `ui.Button`) answers the `import` that binds it, with `entity` null and `entity_absent` saying why. A stdlib name keeps its `entity` and answers `path` and `range` null, with `path_absent` and `range_absent` saying the stdlib has no `.glyph` source. A name an npm package or a Node builtin declares is refused, since its declaration is TypeScript. `null` where the position is on no name, and on a name no module declares (an unbound name, or `ui.Nope`).";

const REFERENCES_MANUAL: &str = "Every edge into a symbol across the whole project, split by relation. Address the symbol by position (`line` and `character`, what an editor has under its cursor) or by `name` (a declaration in that file, which still means the same symbol after the lines above it move). Sending both checks one against the other, and a call whose position and name are different symbols is an error rather than a guess. A local binding is file-scoped and can only be addressed by position. The answer is `{ entity, provenance, relations }`, and `relations` holds one entry per relation asked for. Relation names come from one closed vocabulary shared by every tool here, and this tool answers three of them for a symbol address. `CALLS`: the site applies the symbol to an argument list, so it stops compiling when the parameters, the arity, or a variant payload change. The callee has to be the name itself, under whichever spelling the import gives it: `ui.fmt(1)` under `import ui` or `u.fmt(1)` under `import ui as u` is a call of `ui::fmt`, the same site `fmt(1)` is under `import ui { fmt }`. `io.println()` calls a member of `io` and not `io`, and a call through a local alias calls the alias; applying a tagged-union variant (`Ok(3)`) is a call, since the site breaks the same way when the payload changes. `REFERENCES`: every other occurrence, which is the declaration's own name, an import binding, a type annotation naming the symbol, a value read, the symbol passed as an argument rather than applied to one, a match pattern naming a variant, and a JSX element naming a component. Together the two lists are every occurrence, so asking for one loses no site. Both cover the tests the example gate runs as well as the program: a name used in an `@example` or in a `@doc` fence tagged `glyph @run` is an occurrence, read off the file as the gate compiles it, and its edge's `from` is the declaration the annotation is written above. Every `CALLS` and `REFERENCES` edge carries `context`: `example` or `doc_run` for an edge in a test, null for one in the program. A test whose text the analysis could not read is named under the relation's `not_indexed`, one by one. `GENERATED_FROM`: the declaration was written by a `glyph gen` run, and the edge names the source artifact it was written from. It is read out of the generation record the generator writes into the file's header, one line per declaration that run wrote, so a declaration somebody added below the generated ones gets no edge and a variant of a generated union gets one. The edge carries `generator` (`openapi`, `dts` or `zod`), `source` (the artifact, resolved against the project root), `source_hash` (its content at generation time), `source_hash_now`, and `source_state`: `UNCHANGED` when the artifact still holds those bytes, `CHANGED` when it does not, and null with `source_state_absent` when it could not be read, which is a third answer rather than a difference. `source_state` is a fact about that one artifact's bytes: it does not say a fresh run would write this file, and for `dts` and `zod`, which follow references out of the entry file, it does not cover the files they followed into. Its `to` is null with `to_absent`, because the far end is an artifact rather than a declaration and has no `module::name` identity. Its `provenance` is `ASSERTED`: the record is the generator's own claim and nothing in the compiler re-derives it, which is why the hash is there. Coverage for this relation is its own and not the sweep's, since the record lives in the file that declares the entity: `unindexed` names that file when it was generated and its record cannot be read (written before records existed, or a format version this build does not know), and `not_indexed` names the classes a record cannot be keyed by, of which a local binding is one. An empty list under this relation means the declaring file was read and nothing records the declaration as generated. Each edge carries `relation`, `from` (the declaration it sits in, as `module::name`, or null with `from_absent` when it is at module level), `to`, `provenance`, and where it is, so an entry read on its own still says what it is about. `provenance` says whether the far end is a fact or a claim, and the three values mean one thing each. `PROVED`: the symbol is declared by a `.glyph` module this project holds, or by a stdlib module the compiler carries and checks the export list of. `ASSERTED`: no Glyph module declares it and a TypeScript declaration does, either a `declare module` in a `.d.ts` this project carries or an installed package of that name, so `tsc` checks the far end and Glyph's resolver never read it; `provenance_detail` names the evidence. `UNDETERMINED`: neither, and the detail says what was checked. Each relation also carries `unindexed`, the files the sweep could not read, named one by one rather than counted: a project file that does not parse holds occurrences this answer cannot see, and leaving it out would make a partial list look like a complete one. Coverage is stated per relation and never per answer. Every node an answer names carries `origin`, which says what the thing is rather than how the edge into it was checked. `glyph`: declared in Glyph source the compiler read, a `.glyph` module of this project or the stdlib surface the compiler carries. `extern`: a Glyph declaration of this project whose definition is an `extern_ts` escape, so it is keyed and addressable and there is raw TypeScript behind the name that no Glyph pass reads. `opaque-ts`: no Glyph module declares it and a `.d.ts` this project carries or an installed package asserts it. A node that is none of the three carries `origin` null with `origin_absent` saying what was checked, rather than being rounded to the nearest of them. `origin_detail` names the file or the escape it was read from. It is never part of the identity: `payments::PaymentResult` is spelled that way whether it came out of Glyph source or out of a generated boundary, so an answer can be joined to another answer by the key alone. Read it beside `provenance`, which is a different fact: an `extern_ts` type alias is `PROVED`, because the resolver did read the declaration, and `extern`, because there is no shape behind it.";

const VARIANTS_MANUAL: &str = "Every match site in the project over one tagged union, and which variants each site's arms name. Use it before adding or removing a variant: it is the list of places that have to change. The answer names its relation, `MATCH_SITES`, on the envelope and on every site it keyed, so an entry lifted out of the reply still says what put it there; a site under `unkeyed` carries `relation` null and `relation_absent` instead, because this project never joined it to the type and an edge it never made must not be claimed. Each site carries the declaration it sits in (as `module::name`), the scrutinee as written in the source, its line, and the arm ordinals with the variant each one names, so you can go to it after the lines around it have moved. `state` says what the compiler concluded, and the four states are not equally safe. `exhaustive`: every variant is named and no arm was skipped, so adding a variant breaks this site and the compiler will point you at it. `has_catch_all`: one of the arms absorbs everything the earlier arms did not name, so adding a variant leaves this site compiling and silently routes the new variant to the catch-all, which is more dangerous than a site that fails to compile because nothing tells you it is now wrong. `declined`: the checker either read an arm it does not model or found variants no arm names, and `missing` lists those. `scrutinee_unresolved`: the scrutinee's type never resolved, so nothing about the site is checked today. A site that reaches this type through a payload rather than as its own scrutinee (`Ok(Some(n))` reaching `Option` inside a match on `Result`) is filed under the type it matches on, so it is listed under `nested` instead, with the depth on each arm and the type it does match on. Those sites break the same way when a variant is added, so read both lists. A union with no declaration in this project (a prelude or stdlib one) is reported under its name with no declaration to go to, and a site whose type this project cannot key is listed under `unkeyed` rather than left out of the answer. The `type` block carries the union's own `variants` in declaration order, or an explicit `null` with `variants_unavailable` saying why they could not be read. A name that turns out not to be a tagged union at all, a record for instance, is refused rather than answered with an empty site list, because an empty list means a union nothing matches on. Send `proposed_variant` to ask what your edit does rather than what is there. Each site then carries a `consequence`: `WILL_FAIL`, the site stops compiling once the variant exists and the compiler points at it; `ABSORBS`, the site keeps compiling and an arm silently takes the new variant, which is the one nothing will tell you about; `UNDETERMINED`, the compiler concluded nothing about this site, either an arm it read nothing from or a scrutinee whose type never resolved, so it cannot say; `NOT_INDEXED`, a site under `unkeyed`, which this project never joined to the type. A proposed name the union already has is refused, since that is not the change it looks like. `summary` is the arithmetic over that list, so two callers reading one answer reach the same figures: `sites` and `files` are the totals, `consequences` (or `states`, without `proposed_variant`) is the breakdown, and `lines` renders them as the sentences a reader wants, counts aligned. Every total states what it could not count, in `not_counted` and in `lines` both, and `not_counted` is present and empty rather than absent when a total covers everything: sites that reach the type through a payload (`nested`), sites this project could not key to it (`unkeyed`), sites filed under a module the project's file list no longer holds, and files the sweep never read, whose site count is `null` because it is unknown rather than zero. A count reads as authoritative in a way a list does not, so a total that silently left any of those out would be a partial list with a figure in front of it. `unindexed` names those files one by one, since a project file that does not parse or does not resolve holds match sites this answer cannot see. Every node an answer names carries `origin`, which says what the thing is rather than how the edge into it was checked. `glyph`: declared in Glyph source the compiler read, a `.glyph` module of this project or the stdlib surface the compiler carries. `extern`: a Glyph declaration of this project whose definition is an `extern_ts` escape, so it is keyed and addressable and there is raw TypeScript behind the name that no Glyph pass reads. `opaque-ts`: no Glyph module declares it and a `.d.ts` this project carries or an installed package asserts it. A node that is none of the three carries `origin` null with `origin_absent` saying what was checked, rather than being rounded to the nearest of them. `origin_detail` names the file or the escape it was read from. It is never part of the identity: `payments::PaymentResult` is spelled that way whether it came out of Glyph source or out of a generated boundary, so an answer can be joined to another answer by the key alone. Read it beside `provenance`, which is a different fact: an `extern_ts` type alias is `PROVED`, because the resolver did read the declaration, and `extern`, because there is no shape behind it. A union whose node is `opaque-ts` or `extern` has no variant list here, so a site over it is `scrutinee_unresolved` and never `exhaustive`: whether its arms are the whole union is not a question this project can answer.";

const IMPACT_MANUAL: &str = "What breaks if you make one named change to one declaration. Address the entity by its `module::name` identity, the same one a diagnostic and `glyph_references` report, or `module::Record.field` for a record field. `change` is required, because a verdict is a fact about an edit: with no edit named there is nothing for `WILL_FAIL`, `ABSORBS` or `SAFE` to be true of and every entry would come back a bare reference. The kinds are closed: `add_variant` and `remove_variant` (each with `change.variant`), `rename`, `change_arity`, `change_signature_type`, `remove`, `change_behavior`. `rename` takes no new name, since every site naming the old one stops resolving whatever you rename it to. Each kind but `change_behavior` travels along one carrier relation and no other, and the carrier is exact at hop 1 and empty at hop 2: Glyph never infers a declaration's type from its body, so a callee's type cannot reach a caller's signature and a change to X can only invalidate expressions that name X. Adding or removing a variant carries along `MATCH_SITES` over the union (and, when a name goes away, `CALLS` and `REFERENCES` over the variant); renaming or removing a declaration and changing its arity or a signature type carry along `CALLS` and `REFERENCES`; renaming or removing a field carries along `FIELD_ACCESS`. `CALLS` and `REFERENCES` cover the tests the example gate runs as well as the program: a name used in an `@example` (the property form included) or in a `@doc` fence tagged `glyph @run` is a site, read off the file as the gate compiles it, with each test appended as a function. Such an entry's `entity` is the declaration the annotation is written above, its position is where the name is written in the annotation, and its `context` is `example` or `doc_run`; every other entry's `context` is null. A site in the entity's own `@example` is a use of the name and not the declaration's own name, so it is a site rather than `excluded`. Under `rename` and `remove` such a site is `WILL_FAIL` with the code the gate's build raises there once the rest of the project compiles: `E0103` for a bare name and `E0105` for a namespace-qualified one, which `glyph check` prints as they are and files under `E0403` (\"examples did not compile\") in `--json`. Under `change_arity` and `change_signature_type` a call in a test is decided as any call is, per argument against the checker's own types for the test. A test whose text the analysis could not read (an `@example` that does not parse, which the gate reports as malformed) is named under the search's `not_indexed`, one by one. A field access or a `match` inside a test is not in `FIELD_ACCESS` or `MATCH_SITES`, which are written by the checker pass over the program, and those searches name that class. The answer is `{ entity, entity_kind, change, depth_requested, depth_answered, searches, impact }`. `impact` is one entry per site, each with `entity` (the declaration it sits in, so an entry lifted out of the reply still says what it is about), `context` on a `CALLS` or `REFERENCES` entry, `relation`, `verdict`, `because` (the reason that verdict and no other), `diagnostic` (the code the compiler raises, or null with `diagnostic_absent` when more than one is possible or none is), and `searches`, the searches that produced it. The verdicts are closed and each means one thing. `WILL_FAIL`: the compiler has enough to prove this site stops compiling. `ABSORBS`: it can prove the change is absorbed here silently, which is the dangerous one, because the site keeps compiling and stops being right. `SAFE`: it can prove this site is still correct. `UNDETERMINED`: it indexed the relationship, looked at this site, and cannot establish the consequence. `NOT_INDEXED`: it does not index the semantic class the question needs, so no site of this shape can be decided at all. The last two are different claims and must not be read as two shades of the same one: the first says looking harder at this site is what is missing, the second says the question was never askable. `change_signature_type` means a parameter's declared type is replaced by one the argument at a site does not satisfy, and a call site is decided per argument against the checker's own comparison rules, the pairing being the argument's type against the parameter as declared today. The change names no replacement type, so every `WILL_FAIL` under it is a statement about the argument: the checker compares an argument of that type against the classes of parameter its `because` names, and a replacement outside those classes is the `UNDETERMINED` cell of the same table, not a caught one. `WILL_FAIL` with E0211 where the checker compares the pairing: a primitive against a primitive, a declared type against a declared type (compared by the declaration each name resolves to, across a module boundary as well: G226), a tagged union or record against a `string`, `number`, `bigint` or `bool`, whether declared in the calling module (the rule G201 added) or read through another module's exports (G215), a `string`, `number`, `bigint` or `bool` against a tagged union or a record with at least one field, declared in the calling module or imported (the reverse of both), a prelude container (`Option`, `Result`, `Array`, `Record`, `Nullable`) against a `string`, `number`, `bigint` or `bool`, reading the container and never its arguments (G216), and a `string`, `number`, `bigint` or `bool` against `Option`, `Result`, `Array` or `Record`; a `string`, `number`, `bigint` or `bool` against `Nullable<T>` is decided one level in, against `T`, since `Nullable<T>` emits as `T | null` and a bare `T` is one of the two. Five pairings are decided by running the relation rather than by a sentence written here, because their rules recurse and no sentence about two kinds is true of them: a prelude container against a prelude container, a structural record against a structural record, a structural record against a declared record (local, imported, generic or a second name for one, compared field by field through the whole relation, and refused when the record's fields are all optional and the value shares none of them, which is TypeScript's TS2559), a string-literal union on either side, and a `string`, `number`, `bool` or `Array` against an interface this module declares, or that interface against one of them (compared through the value's apparent members as TypeScript's library declares them, G502, and refused the other way round because an interface's value is an object, G460), and an application of an interface the module declares on either side (`Cmp<number>`), whose members are the interface's with each type parameter replaced by its argument (G461). Running it, the relation either reads the pairing or does not, and reading it is `WILL_FAIL` whichever way it came out, since an accepted pairing is a pairing a replacement can be refused at. Only a pairing it declines is `UNDETERMINED`. `glyph_assignable` is the same call and reports the acceptance as `COMPATIBLE`, which is what it is called when the question is about two types rather than about an edit. `UNDETERMINED` where the checker has no rule for the pairing, and `because` names which: an argument whose type the checker does not hold, a primitive against the zero-field record `type T = { }` wherever it is declared (excluded because TypeScript lets a `string` satisfy the empty object type), a primitive against a declared type whose body is neither a union nor a record (an alias, an `extern_ts` or `typeof` body), an imported declaration whose chain of names ends at an `extern_ts` or `typeof` body or at an interface (one that ends at a primitive, a string-literal union, a union or a record, generic or not, is read through to that end and decided, G548), a generic application against a bare declared name, a prelude container against a `void` parameter or a `void` argument against a prelude container (the container rule is stated over `string`, `number`, `bigint` and `bool` only, as every shape rule in the checker is), or an imported declaration against a parameter that is neither a primitive nor a declared name (an application of a prelude type, say). A site is the weakest of its arguments, and a call entry carries `arguments`, one per argument paired with a parameter, each with its own verdict and reason. A function read as a value rather than applied is `NOT_INDEXED`, under this kind and under `change_arity` alike. The checker does compare a function value against the type its use context expects (by kind, arity, each parameter and the return, G491), but impact does not decide those sites: it would have to follow the value to the slot it lands in, which this relation does not hold. A JSX element is decided as the call it lowers to, `__glyph_el(Button, { label: \"go\" })`: one argument, the props record the element builds from its written attributes (`key` aside, which is React's own and passed outside the props object) and its children, which are its `children` field, against the component's one parameter, through the cell a call argument gets, so an element and the call written with that record answer alike. Its entry carries that argument under `arguments` and each written attribute under `attributes`, paired with the field of the props record the checker compares it against and decided by the relation on that pairing. An element that spreads an object into its props is `UNDETERMINED`, since the checker does not ask which props a spread supplies. Under `change_arity` an element of a component that takes one props record is `ABSORBS` when it passes anything (a prop, a spread, a child) and `SAFE` when it passes nothing: the edit that keeps the declaration legal removes the parameter, the checker compares an element of a parameterless component against nothing and `tsc` accepts it, and a second parameter is E0214 at the declaration. An element of a component with no parameter is `NOT_INDEXED`, since the record the edit adds is not named and E0211 at the element turns on its required fields, and so is an element of a `fn`, which no parameter bound applies to. The `import` line that names the declaration is `SAFE` under both kinds: an import resolves the name against the module's exports, which hold a declaration's name when it is `pub` and nothing else of it, and both edits keep the name and the `pub`. The `CALLS` search names the one class the relation does not hold, a return-type change reaching the typed position a call's result flows into. **Coverage is stated per search and never per answer.** One search is one relation run once from one subject, identified as `RELATION:subject`, and it carries its own `guarantee` (what it is exact about), `unindexed` (project files it could not read, named one by one, since a file that does not parse holds sites this answer cannot see), `not_indexed` (classes of site the relation does not hold at all) and `excluded` (the declaration's own name, which is where the edit is made rather than a site it breaks). An entry's guarantee is the conjunction along the searches it names, which is why there is no single coverage sentence over the whole list: two relations read different tables and fail to reach different things. `relations` optionally narrows the answer to some of the carrier's relations; a name outside the closed vocabulary is an error, and so is a relation this change does not carry along. `depth` counts hops and defaults to 1 (under `change_behavior`, to the whole caller closure). Under every other kind a request for 2 or more is answered rather than refused: the answer is the exact hop-1 answer plus `next_query`, naming the question that would be exact, because what a second hop is about is a different edit (the repair one of these sites gets) and that edit does not exist until somebody makes it. Every node an answer names carries `origin`, which says what the thing is rather than how the edge into it was checked. `glyph`: declared in Glyph source the compiler read, a `.glyph` module of this project or the stdlib surface the compiler carries. `extern`: a Glyph declaration of this project whose definition is an `extern_ts` escape, so it is keyed and addressable and there is raw TypeScript behind the name that no Glyph pass reads. `opaque-ts`: no Glyph module declares it and a `.d.ts` this project carries or an installed package asserts it. A node that is none of the three carries `origin` null with `origin_absent` saying what was checked, rather than being rounded to the nearest of them. `origin_detail` names the file or the escape it was read from. It is never part of the identity: `payments::PaymentResult` is spelled that way whether it came out of Glyph source or out of a generated boundary, so an answer can be joined to another answer by the key alone. Read it beside `provenance`, which is a different fact: an `extern_ts` type alias is `PROVED`, because the resolver did read the declaration, and `extern`, because there is no shape behind it.\n\n`change_behavior` is the one kind whose carrier is not empty at hop 2. It is the edit that keeps a function's or a component's signature and changes what it does, so nothing stops compiling, and the effect flows through every transitive caller: a type never flows out of a body, and behaviour always does. It applies to a `fn` or a `component`; any other entity is refused, naming the kinds it does take. The walk is breadth first from the entity over its callers, along `CALLS`, along JSX elements (a component runs when its element renders) and along `REFERENCES` value reads (the function passed as a value), with each declaration walked once so recursion ends. A `const` reached is walked too, since every reader of it reads what its initializer computed; a type is not, since `typeof f` runs nothing. With no `depth` the walk runs to the closure. A site's `hop` is the number of edges in the path its `via` names, one more than the hop of its `via`, so `depth` N keeps exactly the sites at hop N or less; `depth_requested` is null or the number asked for, `depth_answered` is the largest hop present, and `complete` is false only when the depth cut off callers still unwalked. There is no `next_query`. Each `impact` entry is one site, with the fields above plus `hop` (1 for a direct caller) and `via` (the declaration one hop nearer the entity, the one the site names). The verdict is the weakest along the path: `ABSORBS` for a site reached by calls and elements alone, since it keeps compiling and may stop being right, and `UNDETERMINED` for a site whose path crosses a value read anywhere, since whether a function passed as a value is ever called depends on what receives it, and this index does not follow it. The walk continues past such a site, labelled, because a caller left out reads as a caller that does not exist. An `import` line is `SAFE`: it binds the name and runs nothing. `diagnostic` is null, with `diagnostic_absent` saying a change that keeps the signature raises nothing at a call. A site in a test is not a caller, and goes to `examples` instead: one entry per `@example` or `@doc` `glyph @run` fence and declaration of the answered closure it names, the declarations at the depth cut included, whatever hop the test's own call would sit at, with `owner`, `text` (verbatim), `path`, `line`, `range`, `context`, `chain` (the declarations from the one it names down to the entity) and `reach`, `CALLED` when the chain is calls the compiler resolved and `UNDETERMINED` when it crosses a value read. A chain is a static path, so `CALLED` says the example reaches the entity by resolved calls, not that the branch you change runs. The entity's own examples are listed with the chain holding the entity alone. An entry is a (test, declaration) pair: a test naming two declarations of the closure gives two entries, which share `path` and `range`, and a declaration named twice in one test stays one entry. The number of entries is not the number of tests; the tests are the distinct `path` and `range` pairs. `uncovered` lists every declaration of the answered closure (every hop the answer keeps), the entity aside, that no listed chain passes through: the callers whose new behaviour nothing exercises. `searches` holds one `CALLS` and one `REFERENCES` search per declaration walked past; a declaration at the depth cut has its tests read but its searches left out, since the callers they found are not in the answer. Each names under `not_indexed` the callers no edge reaches: a call through a function-typed record field, a function-typed parameter or an interface method, npm or TypeScript code calling back into Glyph, and `main` called by the runtime. `relations` is not taken under this kind, since narrowing the walk to one relation would drop every caller past it.";

const SYMBOL_MANUAL: &str = "Everything the compiler holds about one symbol, in one call: what it is, how it is written, and what a `match` over it must do. Address it by its `module::name` identity, the same one a diagnostic, `glyph_references` and `glyph_impact` report, or by a position (`path`, `line`, `character`). Ask this before writing a call, a record literal or a `match` over a type you did not declare; it is the answer grep cannot give, because the compiler resolved the name to emit the program.\n\nThe answer is one object. `kind` is the vocabulary the rest of it is read by: `record`, `union`, `string-literal-union`, `alias`, `function-type`, `extern-ts`, `typeof`, `function`, `component`, `const`, `interface`, `variant`. An `interface` is never reported as a `type`, because its members are a different fact from a record's fields. `entity`, `module` and `name` are the identity; `pub` is whether the symbol is exported from its module; `generics` are the type parameters it takes, in order; `path` and `range` are where it is declared; `origin` is what kind of declaration the compiler read, exactly as the other tools define it.\n\n`type` is the whole symbol lowered and rendered by the compiler. `fields` carries a record's fields with their types and whether each is optional. `variants` carries a tagged union's variants, each with its `payload` and the `construct` string that writes one (`Paid({ transaction_id: string })`, `Pending`), so a caller never has to guess the constructor's shape. `literals` carries a string-literal union's values. `parameters` and `returns` carry a callable's signature, each parameter with its ordinal, name, type, `owned` and `optional`. `members` carries an interface's members, each marked `method` or `property`. `owner` names the union a variant belongs to. `construct` is the syntax that builds a value: a variant has one, a record does not (a record is a bare object literal typed by its annotation, and the reason says so). `exhaustive_match` is whether a `match` whose scrutinee has this type must name every case. `examples` are the `@example` expressions written above the declaration, verbatim: each one is compiled and run by `glyph check`, so it is a use of this symbol known to work.\n\nEvery fact is a pair. A key is always present, and beside it `<key>_absent` says why it is null: `fields` is null on a union, `variants` is null on a record, and each says which. Absent is never omission and never a guess. `exhaustive_match` has three answers rather than two: `true` and `false` are what the exhaustiveness check does, and `null` is where the answer belongs to a declaration this one only names (an alias, an `extern_ts` body), where `false` would be a caller dropping an arm believing nothing stops it.\n\nWhat it refuses. A name the module does not declare is refused rather than answered with an empty shape. An import binding is refused, with the instruction to ask under the module that declares it. `module::Record.field` is refused: a field is read out of `fields`, and `glyph_references` and `glyph_impact` are the two that take the field form. A position on a file-private binding is refused, because it has no identity; `glyph_hover` answers there instead.";

const SYMBOLS_MANUAL: &str = "Search the project's top-level declarations (and tagged-union variants) by name substring; an empty query lists them all.";

const SIGNATURES_MANUAL: &str = "Find the functions that already do what you are about to write, by their type rather than their name. `type` is a Glyph function type written as an annotation would be (`fn(string) -> string`, `async fn(Order) -> Result<Receipt, string>`), read in the scope of the file at `path` when one is sent and with only the prelude in scope when not, so a type this project declares needs `path`. A name declared as a function type is read through: with `type Fx = fn(string) -> string`, `Fx` gets the answer `fn(string) -> string` gets, with `query.asked` the name and `query.read_as` the function type it stands for, read with the expansion the checker reads a second name with (D46). A generic one needs its type arguments written (`Gx<string>`). A query that does not parse, is not a function type, names a type that stands for something other than a function type (the refusal says what), names an `extern_ts` or `typeof` type, or names something that does not resolve is refused with the reason, and so is a project type asked without `path`. Searched: every top-level `fn` of the project, `pub` or not; every `const` declared with a function type; every stdlib export whose signature has a type in every position; and the methods of `string`, `Array`, `number`, `bool` and `bigint` whose row has a type in every position, counted in `searched.methods`. A method is named `receiver#name` (`string#trim`, `Array#join`), never `string.trim`, which is how the separate function `std/string::trim` is written under `import std/string`. It is matched receiver first: the query's first parameter is the receiver, decided by the checker's own member-read receiver resolution (a string-literal union or a refinement of `string` is a `string` receiver, an `int` a `number` one), and the rest are the method call's arguments, decided by the rules a method call is checked with. An `Array` method is generic in its element, so it is never `EXACT`, and `instantiation` shows the `T` the receiver binds. Excluded, each class with its count and names in `excluded`: methods that change their receiver (E0240), methods that can answer nothing (E0242), deprecated methods (E0244), and methods newer than the `es2022` library the build targets, which `tsc` refuses (TS2550). Not searched, each with a count in `not_searched`: stdlib functions with no signature (what the search misses, named), stdlib types and constants (never candidates, listed so the exports add up), stdlib exports with a partial signature, built-in methods with no single typed signature and built-in methods with an untyped position (both named), npm and node values (counted as the modules imported), local lambdas, components, constants whose function type is inferred rather than written, and files that do not parse, named. A method is in exactly one of `searched.methods`, `excluded` and `not_searched`. There is no score: a score is an inferred relationship presented as fact. Each match is in one of three closed tiers. `EXACT`: the candidate's type is the query's after second names are expanded (D46), with the same arity and the same `async`; a generic candidate is never `EXACT`, since the query cannot write a type variable. `ASSIGNABLE`: a call of the candidate with arguments of the query's parameter types type-checks under the checker's own call rules, its type parameters bound the way a call binds them and shown in `instantiation` (`{\"T\": \"number\"}`), and its result is accepted where the query's return is declared. A candidate taking fewer parameters than the query does not match, which is intended: a helper that ignores its input is not the one being looked for. An async candidate fits only an async query, and a synchronous one only a synchronous query; `excluded` counts and names the candidates that would fit but for that (`fits except for async`), so an empty answer to a synchronous query does not hide an async helper. `UNDETERMINED`: no pairing of that call is refused and at least one is one the checker has no rule for, named in `because`. A bound a candidate writes on a type parameter is checked against the type the call binds it to, as a call checks it (G264), and is a pairing of its own, `the bound of `T``. A candidate any pairing of which the checker refuses is not listed. Order: tier, then project, then stdlib, then built-in methods, then `pub` before private, then the entity. `limit` defaults to 50; `totals` counts every match per tier and `truncated` says whether `matches` was cut. Each match carries `entity`, `tier`, `because`, `kind` (`function`, `const` or `method`), `pub` (null for a method, with `pub_absent`), `signature` (the declaration as written, so `int` and a second name the author chose are kept), `read_as` (the checker's reading, which is what was compared), `location` (null for the stdlib and for a method), `origin` (`opaque-ts` for a method, which TypeScript's library declares), `examples` verbatim as `glyph_symbol` reports them, `instantiation`, `pairings` (each argument and the result, with the relation's answer on it), and, with `path`, `importable_from_scope`: a private helper in another module cannot be imported, and that is said rather than left out, because it is the one an agent is about to write a second copy of. A method needs no import. A method match also carries `receiver` and `call`, the written call (`a0.trim()`, `a0.includes(a1)`), which leaves out an optional parameter the query does not pass; its `signature` is the row's, receiver first, with `?` on an optional parameter and `...` on a rest one.";

const ASSIGNABLE_MANUAL: &str = "Can a value of one type go where another is declared. Asks the checker's own assignability relation, the one it runs at a `let`, a `const`, a `return` and a call argument, and reports nothing it did not decide. Use it before you widen a parameter, reach for a cast, or assume a boundary type flows into a scalar: `Nullable<int>` into `int` is refused and TypeScript cannot catch it, because the emitted `number | null` narrows.\\n\\n`path` is a `.glyph` file, and it names the scope both types are read in as well as the project they are counted in. `from` and `to` are each either a `module::name` addressing a type declaration, the same identity `glyph_symbol` and `glyph_impact` use, or a Glyph type expression written exactly as it would appear in an annotation in that file: `string`, `int`, `Nullable<int>`, `Option<Order>`, `Array<string>`, `{ id: string }`, `fn(number) -> bool`, `orders.Order` through a namespace import. Both are resolved by the compiler's own parser, resolver and lowerer in that file's scope, so a second name (D46), an imported declaration and a prelude container all mean here what they mean there. A spelling that is not a type expression, a `module::name` this project does not hold or that names something other than a type, and a name the file's scope does not reach are each refused with the reason rather than answered.\\n\\nThe answer is `{ path, module, from, to, verdict, because, diagnostics, resolved_in }`, with `from` and `to` each carrying `asked`, `form` (`spelling` or `entity`), `read_as` (the type the compiler resolved it to, which is where you see `int` come back as `number`) and `entity`. The verdicts are closed and each means one thing. `WILL_FAIL`: a rule of the relation refuses the pairing, so every site that writes it is a diagnostic, and `diagnostics` names the code per site, E0204 at an annotated `let` or `const` and at a `return`, E0211 at a call argument. `COMPATIBLE`: a rule read the pairing and accepted it. `UNDETERMINED`: no rule covers the pairing, so Glyph reports nothing here and only `tsc` on a full `glyph build` would see a mismatch; `because` names what is missing.\\n\\n`COMPATIBLE` is never the absence of a refusal. The relation refuses only what it can prove wrong, so a silent pass is not an acceptance, and this claims one only where a rule is total over the pairing: it would have refused had the two sides differed in the way it reads. Two function types are compared by kind, by arity, by each parameter contravariantly and by the return, and come back `COMPATIBLE` only when every one of those is accepted. A generic function value is first instantiated against the declared type's parameters, and one whose type parameters those do not bind comes back `UNDETERMINED`, as does a function returning `void` where one returning a value is declared, since the relation skips a `void` return. A `COMPATIBLE` answer is Glyph accepting, not a proof that `tsc` will.";

const DEPENDENCIES_MANUAL: &str = "What one declaration depends on: every declaration its own source names, split by relation. The mirror of `glyph_references`, which asks the same tables from the other end, so the two agree edge for edge over one declaration's extent. Address the declaration by its `module::name` identity. `CALLS` is every name it applies to an argument list; `REFERENCES` is every name it reads without applying (an annotation naming a type, a value read, a variant in a pattern, a name passed as an argument, an import binding used); `FIELD_ACCESS` is every member access the checker joined to the record that declares the field, whose `to` is `module::Record.field`. The two name relations are read out of the resolver's own table and never out of a scan of the text, so an import edge is here because the resolver bound the name; the field relation is read out of the checker's field-use table, so a site is there because a field set resolved. A name the resolver bound to a local binding or to a prelude built-in is not an edge, because neither has a `module::name` to put at the far end. `MATCH_SITES` is refused with the surface that answers it, `glyph_variants`. The answer is `{ entity, entity_kind, origin, depth_requested, depth_answered, relations }`, and each relation carries its own `edges`, its own `guarantee`, and the files it could not read under `unindexed`; `FIELD_ACCESS` carries `unkeyed` besides, for a member access the checker reached and could not join to any record. Every edge names both ends (`from`, `to`), the relation it stands in, its `provenance` (whether the compiler proved the far end or a TypeScript declaration asserted it), the far end's `origin`, and where in the declaration it sits. A name used in the declaration's own `@example`s or `@doc` `glyph @run` fences is an edge too, read off the file as the example gate compiles it, and `CALLS` and `REFERENCES` edges carry `context`: `example` or `doc_run` for one in a test, null for one in the source. A field access in a test is not in `FIELD_ACCESS`, which names that class under `not_indexed`. Exact at hop 1: every edge is inside the declaration's own extent or its own tests. `depth` of 2 or more is answered rather than refused, with `next_query` naming the one-call-per-root question that would be exact, because composing hops here would merge several declarations' edges into one list where nothing says whose edge is whose.";

const EXPORTS_MANUAL: &str = "What one module makes visible to an importer. The set of names is the compiler's own export query, the one the import verifier reads, so a name is here exactly when another module may `import` it: a `pub` declaration, or a variant a `pub` tagged union hoists. An `import` is not re-exported (D15), so a name this module imports is not in the list. Each entry is the `glyph_symbols` entry shape: `name`, the `module::name` identity every other tool is keyed by, `module`, `kind` in `glyph_symbol`'s vocabulary, `pub`, `location`, and a one-line `signature` (null with `signature_absent` where the compiler lowered no type, which an unannotated `const` whose initializer the checker cannot type is). `glyph_symbol` on the identity is the rest of the description. A module this project does not hold is refused rather than answered with an empty list, since an empty list says the module exports nothing. A module the compiler could not parse or resolve answers `exports` null with `exports_absent` saying which, and names the file under `unindexed`.";

/// The closed relation vocabulary, in the long form the schemas used to carry
/// in four copies.
const RELATIONS_MANUAL: &str = "The vocabulary is closed and holds five names, each spelled the same way in a request, in a reply, and in a coverage statement. `CALLS`: the site applies the entity to an argument list. `REFERENCES`: the site names the entity without applying it. `MATCH_SITES`: a `match` whose scrutinee is the entity, answered by `glyph_variants`. `FIELD_ACCESS`: a read or a write of a record field, answered by `glyph_references` when `name` is a `Record.field` address. `GENERATED_FROM`: a declaration a `glyph gen` run wrote and the source artifact it was written from, answered by `glyph_references` when `name` is a symbol. A name outside the set is an error rather than an ignored key, and so is a name in the set that this answer does not hold: an empty list would read as `no such edges exist`.";

/// The full text for every tool, read by `glyph llms --json`.
///
/// Keyed by tool name, so a caller that read a `tools/list` entry and wants the
/// rest joins the two on the name it already has.
pub fn tool_manual() -> Value {
    json!({
        "relations": RELATIONS_MANUAL,
        "tools": {
            "glyph_diagnostics": { "answer": DIAGNOSTICS_MANUAL },
            "glyph_hover": { "answer": HOVER_MANUAL },
            "glyph_definition": { "answer": DEFINITION_MANUAL },
            "glyph_references": { "answer": REFERENCES_MANUAL, "arguments": { "name": "Name of a top-level declaration, a tagged-union variant, or an imported binding in that file. Addresses the symbol itself, so the answer stays about the same symbol when declarations above it are added or removed. A local binding has no name; address one by position. A record field is addressed as `Record.field` (`User.email`), with the record named the way the file at `path` names it: a bare field name is not an address, since two records in one module can each declare a field of that name. The field form answers `{ entity, relation, sites, unkeyed, unindexed, not_indexed }` rather than the relation split, because it reads a different relation, `FIELD_ACCESS`, named on the answer and on every site it keyed: `sites` are the field's own declaration and every member access the checker resolved onto that record, each with `access` (`declaration`, `read`, `write`, `redact`) and a range covering the field's name alone, so a rename can write from it; `unkeyed` holds sites that spell the field on an object whose type never resolved to a field set, which the compiler never joined to any record and which are named rather than dropped, each with `relation` null and `relation_absent` saying so, since a site in no relation must not carry one; `unindexed` names the project files the sweep could not read, one by one, since a file that does not parse holds field sites this answer cannot see; and `not_indexed` names the classes of site the relation does not hold at all, of which a record literal constructing the record is one." } },
            "glyph_variants": { "answer": VARIANTS_MANUAL },
            "glyph_impact": { "answer": IMPACT_MANUAL },
            "glyph_symbol": { "answer": SYMBOL_MANUAL },
            "glyph_symbols": { "answer": SYMBOLS_MANUAL },
            "glyph_assignable": { "answer": ASSIGNABLE_MANUAL },
            "glyph_signatures": { "answer": SIGNATURES_MANUAL },
            "glyph_dependencies": { "answer": DEPENDENCIES_MANUAL },
            "glyph_exports": { "answer": EXPORTS_MANUAL },
        }
    })
}

/// The tool catalogue the MCP server serves, and `glyph llms --json` publishes.
pub fn tool_specs() -> Value {
    let file = json!({ "type": "string", "description": "Path to a .glyph file, relative to the project root or absolute." });
    let line = json!({ "type": "integer", "description": "0-based line number." });
    let assignable_from = json!({ "type": "string", "description": "The value's type. A type, either as `module::name` addressing a type declaration of this project or as a Glyph type expression written as it would appear in an annotation in the file at `path` (`string`, `int`, `Nullable<int>`, `Option<Order>`, `Array<string>`, `{ id: string }`, `fn(number) -> bool`). One line." });
    let assignable_to = json!({ "type": "string", "description": "The declared type the value would go into. A type, either as `module::name` addressing a type declaration of this project or as a Glyph type expression written as it would appear in an annotation in the file at `path` (`string`, `int`, `Nullable<int>`, `Option<Order>`, `Array<string>`, `{ id: string }`, `fn(number) -> bool`). One line." });
    let character = json!({ "type": "integer", "description": "0-based character offset (UTF-16 code units)." });
    let signature_type = json!({ "type": "string", "description": "A Glyph function type, written as an annotation would be: `fn(string) -> string`, `fn(Array<number>) -> number`, `async fn(Order) -> Result<Receipt, string>`, or the name of a `type` declared as one. Names resolve in the scope of the file at `path`." });
    let signature_path = json!({ "type": "string", "description": "Optional. The file whose scope the query is written in, as you would write the annotation there. Needed for a type this project declares, and what `importable_from_scope` is answered for." });
    let signature_limit = json!({ "type": "integer", "description": "Optional, default 50. The most matches to list; `totals` counts all of them." });
    let name = json!({ "type": "string", "description": "Name of a top-level declaration, a tagged-union variant, or an imported binding in that file. Addresses the symbol itself, so the answer stays about the same symbol when declarations above it are added or removed. A local binding has no name; address one by position. A record field is addressed as `Record.field` (`User.email`), with the record named the way the file at `path` names it: a bare field name is not an address, since two records in one module can each declare a field of that name. The field form reads a different relation, `FIELD_ACCESS`, and answers a different shape." });
    let type_name = json!({ "type": "string", "description": "Name of a tagged union, as the file at `path` names it: one it declares, one it imports, or a prelude or stdlib union (`Result`, `Option`, `fs.ErrorKind`). The module the name resolves to is what picks out one declaration when several modules declare the same name." });
    // One vocabulary, spelled the same way in a request, in a reply and in a
    // coverage statement, and shared by every tool here that names a relation.
    // Which of them a call can ask for depends on the surface and on the
    // address: a symbol reads `CALLS` and `REFERENCES`, a `Record.field`
    // address reads `FIELD_ACCESS`, and `glyph_variants` reads `MATCH_SITES`.
    // Built from the vocabulary rather than written out, so the spellings have
    // one source. A schema that listed them itself would be a second set again,
    // silently, the first time one of them changed.
    let vocabulary_enum: Vec<&str> = Relation::all().map(|r| r.wire()).to_vec();
    const VOCABULARY: &str = "The vocabulary is closed and holds five names, spelled the same way in a request, in a reply and in a coverage statement: `CALLS`, `REFERENCES`, `MATCH_SITES`, `FIELD_ACCESS`, `GENERATED_FROM`. A name outside the set is an error rather than an ignored key, and so is a name in the set that this answer does not hold: an empty list would read as `no such edges exist`. The `relations` entry of `glyph llms --json`'s `tools` section says what each one is.";
    let relation = json!({
        "type": ["string", "array"],
        "items": { "type": "string", "enum": vocabulary_enum },
        "description": format!("Optional. Which relations to answer, as a name or an array of names. This tool answers `CALLS`, `REFERENCES` and `GENERATED_FROM` for a symbol address, and `FIELD_ACCESS` for a `Record.field` one. Leave it out to get every relation the address form holds. {VOCABULARY}")
    });
    let impact_relations = json!({
        "type": ["string", "array"],
        "items": { "type": "string", "enum": vocabulary_enum },
        "description": format!("Optional. Narrows the answer to some of the relations this change carries along, as a name or an array of names. Leave it out for every one of them. A relation the change does not carry along is an error rather than an empty list, since an empty list would say the relationship does not hold. {VOCABULARY}")
    });
    let match_relation = json!({
        "type": ["string", "array"],
        "items": { "type": "string", "enum": vocabulary_enum },
        "description": format!("Optional. This tool answers one relation, `MATCH_SITES`, and naming it here is the same word the answer comes back under. Leave it out for the same result. {VOCABULARY}")
    });
    let entity = json!({ "type": "string", "description": "The `module::name` identity of the declaration you are about to change (`payments::PaymentResult`), with the module written the way an `import` spells it (`db/catalog::Row`). A record field is `module::Record.field` (`model::User.email`). This is the identity a diagnostic and `glyph_references` already report, so an answer can be chained into this call without re-deriving anything. A position is deliberately not an address here: the question is about a declaration rather than about a cursor, and a line number moves under any edit above it." });
    let change = json!({
        "type": "object",
        "properties": {
            "kind": { "type": "string", "enum": CHANGE_KINDS.to_vec(), "description": "The edit. `add_variant` and `remove_variant` take `variant` beside them; the rest take `kind` alone. `change_behavior` is a change that keeps the signature of a `fn` or `component` and alters what it does." },
            "variant": { "type": "string", "description": "The variant being added or removed. Required by `add_variant` and `remove_variant`, and taken by no other kind." }
        },
        "required": ["kind"],
        "description": "The edit this answer is about. Required: a verdict is a fact about an edit, and with none named every entry would be a reference rather than a consequence. A field the kind does not take is an error rather than an ignored key, because an argument read and dropped answers a question the caller did not ask."
    });
    let depth = json!({ "type": "integer", "description": "Optional, counting hops from the entity, default 1. Every carrier here but `change_behavior`'s is exact at hop 1 and empty at hop 2, so 2 or more is answered rather than refused: the hop-1 answer comes back with `next_query` naming the question that would be exact. Under `change_behavior` it bounds the caller walk, which otherwise runs to the closure, and `complete` says whether it cut anything off." });
    let impact_path = json!({ "type": "string", "description": "Optional. A file in the project the entity belongs to, which is only needed when the server was started above more than one project, since a bare `module::name` names a different declaration in each. With one project under the root it is worked out from the root itself." });
    let proposed_variant = json!({ "type": "string", "description": "Optional. The name of a variant you are about to add to this union. Sending it makes the answer about that edit: every site carries a `consequence` beside its state, and a name the union already has is refused rather than answered." });
    let symbol_entity = json!({ "type": "string", "description": "The symbol's `module::name` identity (`orders::OrderStatus`), the same one a diagnostic, `glyph_references` and `glyph_impact` report. Send this or a position, never both. A record field (`module::Record.field`) is not an address here: ask for the record and read the field out of `fields`." });
    let symbol_path = json!({ "type": "string", "description": "With a position, the file the position is in. With `entity`, optional, and only needed when the server was started above more than one project, since a bare `module::name` names a different declaration in each." });
    let dependency_entity = json!({ "type": "string", "description": "The declaration whose own dependencies you are asking about, as `module::name` (`checkout::announce`), the same identity a diagnostic, `glyph_references` and `glyph_impact` report. A record field is not an address here: ask about the record." });
    let dependency_relations = json!({
        "type": ["string", "array"],
        "items": { "type": "string", "enum": vocabulary_enum },
        "description": format!("Optional. Which relations to answer, as a name or an array of names. This tool answers `CALLS`, `REFERENCES` and `FIELD_ACCESS` out of one declaration. Leave it out for all three. {VOCABULARY}")
    });
    let dependency_depth = json!({ "type": "integer", "description": "Optional, counting hops from the entity, default 1. Exact at hop 1, since every edge sits inside the declaration's own extent; 2 or more is answered rather than refused, with `next_query` naming the one-call-per-root question that would be exact." });
    let export_module = json!({ "type": "string", "description": "The module path as an `import` spells it (`orders`, `db/catalog`), which is the module half of every `module::name` identity this surface reports." });
    let export_path = json!({ "type": "string", "description": "Optional. A file in the project the module belongs to, which is only needed when the server was started above more than one project, since a bare module path names a different file in each." });
    json!([
        {
            "name": "glyph_diagnostics",
            "description": "Every diagnostic the compiler reports for one file, checked inside its project, so an error that depends on another module is reported here the way `glyph check` reports it. The answer is `{ path, module, project_root, member, diagnostics, unindexed, not_run }`, and each entry of `diagnostics` is the structured diagnostic `glyph check --json` prints, field for field, out of the same type. Coverage is stated on the answer: `unindexed` names the project files that could not be read, and `not_run` the three checks `glyph check` makes and this does not (`tsc`, `E0104`, and a failing `@example`). A path that is not a readable `.glyph` file is refused rather than answered with an empty list. The full field-by-field text is the `tools` section of `glyph llms --json`.",
            "inputSchema": { "type": "object", "properties": { "path": file }, "required": ["path"] }
        },
        {
            "name": "glyph_hover",
            "description": "The type at a position in a Glyph file, read inside the file's project: an expression, a declaration's own name, a parameter, a written annotation, a tagged-union variant (as the syntax that constructs it), a local binding, and a name declared in another module, answered from that module's own declaration rather than from the import binding. `null` where the compiler holds no type for the position, which a keyword, a literal, an unannotated `const` whose initializer the checker cannot type and a namespace import binding all are. The full field-by-field text is the `tools` section of `glyph llms --json`.",
            "inputSchema": { "type": "object", "properties": { "path": file, "line": line, "character": character }, "required": ["path", "line", "character"] }
        },
        {
            "name": "glyph_definition",
            "description": "Where the name at a position is defined (a file path and range), following imports across modules.",
            "inputSchema": { "type": "object", "properties": { "path": file, "line": line, "character": character }, "required": ["path", "line", "character"] }
        },
        {
            "name": "glyph_references",
            "description": "Every edge into a symbol across the whole project, split by relation. Address the symbol by position, or by `name`: a declaration in that file, which still means the same symbol after the lines above it move, or `module::Record.field` for a field. It answers `CALLS` and `REFERENCES` for a symbol address, `FIELD_ACCESS` for a field one, and `GENERATED_FROM`, the artifact a `glyph gen` run wrote the declaration from. Together `CALLS` and `REFERENCES` are every occurrence, so asking for one loses no site. Each edge carries `relation`, `from`, `to`, `provenance` (`PROVED` where a Glyph or stdlib declaration was read, `ASSERTED` where a TypeScript declaration claims it, `UNDETERMINED` where neither) and where it sits. Coverage is stated per relation and never per answer: `unindexed` names the files the sweep could not read, one by one, and `not_indexed` the classes the relation does not hold at all, of which a record literal constructing the record is one. The full field-by-field text is the `tools` section of `glyph llms --json`.",
            "inputSchema": { "type": "object", "properties": { "path": file, "line": line, "character": character, "name": name, "relation": relation }, "required": ["path"] }
        },
        {
            "name": "glyph_variants",
            "description": "Every `match` site in the project over one tagged union, and which variants each site's arms name. Call it before adding or removing a variant: it is the list of places that have to change. The relation is `MATCH_SITES`, named on the envelope and on every site. Each site carries the declaration it sits in, the scrutinee as written, its line, the arm ordinals with the variant each names, and a `state`: `exhaustive`, `has_catch_all` (the dangerous one: an arm is a catch-all, so the site keeps compiling and silently absorbs a new variant), `declined`, or `scrutinee_unresolved`. Send `proposed_variant` to ask what your edit does instead of what is there, and each site carries `WILL_FAIL`, `ABSORBS`, `UNDETERMINED` or `NOT_INDEXED`. A site that reaches the type through a payload is under `nested` and one this project cannot key to the type is under `unkeyed`, never dropped. A name that is not a tagged union is refused rather than answered with an empty list. The full field-by-field text is the `tools` section of `glyph llms --json`.",
            "inputSchema": { "type": "object", "properties": { "path": file, "name": type_name, "relation": match_relation, "proposed_variant": proposed_variant }, "required": ["path", "name"] }
        },
        {
            "name": "glyph_impact",
            "description": "What breaks if you make one named change to one declaration. Address the entity by its `module::name` identity, the same one a diagnostic and `glyph_references` report, or `module::Record.field` for a field. `change` is required, because a verdict is a fact about an edit: the kinds are `add_variant` and `remove_variant` (each with `change.variant`), `rename`, `change_arity`, `change_signature_type`, `remove` and `change_behavior`. Each kind but the last travels along one carrier relation and no other, exact at hop 1 and empty at hop 2. `change_behavior` keeps the signature and changes what a `fn` or `component` does, so it walks every transitive caller (calls, elements and value reads), with `hop` and `via` per site, and lists the `@example`s that reach the change and the callers none of them does. Each site carries a verdict, and the five are closed: `WILL_FAIL` (proved to stop compiling), `ABSORBS` (proved to be taken silently, which is the one nothing will tell you about), `SAFE` (proved still correct), `UNDETERMINED` (indexed, looked, could not decide) and `NOT_INDEXED` (the semantic class is not indexed, so no site of this shape can be decided). The last two are different claims. Beside each verdict are `because`, the reason that one and no other, and `diagnostic`, the code the compiler raises. Coverage is stated per search and never per answer. The full field-by-field text is the `tools` section of `glyph llms --json`.",
            "inputSchema": { "type": "object", "properties": { "entity": entity, "change": change, "relations": impact_relations, "depth": depth, "path": impact_path }, "required": ["entity", "change"] }
        },
        {
            "name": "glyph_symbol",
            "description": "Everything the compiler holds about one symbol, in one call: what it is, how it is written, and what a `match` over it must do. Address it by its `module::name` identity or by a position (`path`, `line`, `character`). Ask it before writing a call, a record literal or a `match` over a type you did not declare; it is the answer grep cannot give, because the compiler resolved the name to emit the program. `kind` is the vocabulary the rest is read by (`record`, `union`, `string-literal-union`, `alias`, `function-type`, `extern-ts`, `typeof`, `function`, `component`, `const`, `interface`, `variant`), and beside it come `fields`, `variants` with the `construct` string that writes each one, `literals`, `parameters` and `returns`, `members`, the lowered `type`, `exhaustive_match`, and the `@example` expressions verbatim. Every key is present, and a null one carries `<key>_absent` saying why, so absence is never omission and never a guess. An import binding, a `module::Record.field` address and a file-private binding are each refused, naming the tool that answers instead. The full field-by-field text is the `tools` section of `glyph llms --json`.",
            "inputSchema": { "type": "object", "properties": { "entity": symbol_entity, "path": symbol_path, "line": line, "character": character } }
        },
        {
            "name": "glyph_symbols",
            "description": "Search the project's top-level declarations (and tagged-union variants) by name substring; an empty query lists them all.",
            "inputSchema": { "type": "object", "properties": { "query": { "type": "string", "description": "Case-insensitive name substring; empty matches everything." } } }
        },
        {
            "name": "glyph_assignable",
            "description": "Can a value of one type go where another is declared, asked of the checker's own assignability relation, the one it runs at a `let`, a `const`, a `return` and a call argument. Use it before you widen a parameter or assume a boundary type flows into a scalar: `Nullable<int>` into `int` is refused here and TypeScript cannot catch it, because the emitted `number | null` narrows. `from` and `to` are each a `module::name` addressing a type declaration, or a Glyph type expression written as it would appear in an annotation in the file at `path`, and both are resolved by the compiler in that file's scope. The verdicts are closed: `WILL_FAIL`, with the code each site would raise; `COMPATIBLE`, only where a rule is total over the pairing; `UNDETERMINED`, where no rule covers it, with `because` naming what is missing. `COMPATIBLE` is Glyph accepting, never a proof that `tsc` will: a generic function value whose type parameters the declared type does not bind comes back `UNDETERMINED`. The full field-by-field text is the `tools` section of `glyph llms --json`.",
            "inputSchema": { "type": "object", "properties": { "path": file, "from": assignable_from, "to": assignable_to }, "required": ["path", "from", "to"] }
        },
        {
            "name": "glyph_signatures",
            "description": "Find the functions that already do what you are about to write, by type rather than by name: every project `fn`, function-typed `const`, fully typed stdlib export and typed built-in method (`string#trim`, matched receiver first, never one newer than the `es2022` library the build targets) that fits a Glyph function type. Three closed tiers and no score: `EXACT` (the same type), `ASSIGNABLE` (a call with arguments of the query's parameter types type-checks under the checker's call rules and its result fits the query's return) and `UNDETERMINED` (nothing refused, something undecided, named in `because`). With `path`, each match says whether it is `importable_from_scope`. `not_searched` counts what is not compared. `glyph llms --json` carries the full manual.",
            "inputSchema": { "type": "object", "properties": { "type": signature_type, "path": signature_path, "limit": signature_limit }, "required": ["type"] }
        },
        {
            "name": "glyph_dependencies",
            "description": "What one declaration depends on: every declaration its own source names, split by relation. The mirror of `glyph_references`, which asks the same tables from the other end, so the two agree edge for edge over one declaration's extent. Address it by its `module::name` identity. It answers `CALLS`, `REFERENCES` and `FIELD_ACCESS`; `MATCH_SITES` is refused, naming `glyph_variants`. The name relations are read out of the resolver's own table rather than a scan of the text, and the field relation out of the checker's field-use table. A name bound to a local binding or to a prelude built-in is not an edge, because neither has a `module::name` to put at the far end. Exact at hop 1, since every edge sits inside the declaration's own extent; a deeper `depth` is answered with `next_query` rather than refused. The full field-by-field text is the `tools` section of `glyph llms --json`.",
            "inputSchema": { "type": "object", "properties": { "entity": dependency_entity, "relation": dependency_relations, "depth": dependency_depth, "path": impact_path }, "required": ["entity"] }
        },
        {
            "name": "glyph_exports",
            "description": "What one module makes visible to an importer. The set of names is the compiler's own export query, the one the import verifier reads, so a name is here exactly when another module may `import` it: a `pub` declaration, or a variant a `pub` tagged union hoists. An `import` is not re-exported (D15), so a name this module imports is not in the list. Each entry is a `glyph_symbols` entry: `name`, the `module::name` identity, `module`, `kind`, `pub`, `location`, and a one-line `signature`, null with `signature_absent` where the compiler lowered no type. A module this project does not hold is refused rather than answered with an empty list. The full field-by-field text is the `tools` section of `glyph llms --json`.",
            "inputSchema": { "type": "object", "properties": { "module": export_module, "path": export_path }, "required": ["module"] }
        }
    ])
}

/// Run a `tools/call`. `Ok` is the tool's textual result (JSON we serialize for
/// the agent to parse); `Err` is a human-readable failure that becomes an
/// `isError` result rather than a protocol error.
fn call_tool(params: &Value, server: &mut Server) -> Result<String, String> {
    let name = params
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or("missing tool `name`")?;
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let root = server.root.clone();
    match name {
        // `glyph_diagnostics` is a project question wearing a file's clothes:
        // whether a match over an imported union is exhaustive is decided by
        // the module that declares it, so the tool reads the same database
        // `glyph_impact` and `glyph_variants` do. It cost a directory walk and
        // bought the cross-module half of the compiler's answer, which the
        // single-file front end could not see at all (G219).
        //
        // Hover joined it in 0.1.122, for the same reason and at the same
        // price: every name declared in another module answered null without
        // it (G227). Definition stays off it, because it already follows an
        // import by reading the declaring file directly.
        "glyph_diagnostics" => tool_diagnostics(&args, server),
        "glyph_hover" => tool_hover(&args, server),
        "glyph_definition" => tool_definition(&args, &root),
        "glyph_references" => tool_references(&args, server),
        "glyph_variants" => tool_variants(&args, server),
        "glyph_impact" => tool_impact(&args, server),
        "glyph_symbol" => tool_symbol(&args, server),
        "glyph_symbols" => tool_symbols(&args, server),
        "glyph_assignable" => tool_assignable(&args, server),
        "glyph_signatures" => signatures::tool_signatures(&args, server),
        "glyph_dependencies" => tool_dependencies(&args, server),
        "glyph_exports" => tool_exports(&args, server),
        other => Err(format!("unknown tool: {other}")),
    }
}

/// Every diagnostic the compiler reports for one file, checked inside its
/// project.
///
/// The answer's `diagnostics` are `glyph check --json`'s own `Diagnostic`
/// values, serialized from the same Rust type
/// (`crate::diagnostic::project_file_diagnostics`), so the two surfaces cannot
/// carry different fields for one error. Before 0.1.121 this ran the
/// single-file front end on the text alone: a non-exhaustive match over an
/// imported union came back clean, and the unused-import lint fired on the
/// variants the missing arms would have named (G219).
///
/// Coverage is stated on the answer rather than assumed. `member` says whether
/// the project walk reaches the file; `unindexed` names the project files that
/// could not be read, one by one, because a sibling that does not parse
/// exports nothing this file's check can see; and `not_run` names the three
/// checks `glyph check` makes and this does not.
fn tool_diagnostics(args: &Value, server: &mut Server) -> Result<String, String> {
    let root = server.root.clone();
    let (path, _) = read_file(args, &root)?;
    let project_root = crate::module_root_for(&path, &root);
    let project = server.project(&project_root, &path);
    let db = &project.db;

    // A file the walk does not reach is still checked, from its own contents
    // against the project's modules: the caller named it, and "diagnostics for
    // this file" is answerable for it. What it is not is a member, and the
    // answer says so rather than letting a `target/` copy pass for the source.
    let member = project.files.contains_key(&path);
    let Some(entry) = project.queried(&path) else {
        return Err(format!(
            "{} could not be read as a module of the project at {}",
            display_path(&root, &path),
            display_path(&root, &project_root),
        ));
    };
    // The same rule every other identity here is counted by: the file's path
    // under its own project root, never under the server's (G180).
    let module_path = module_key(&path, &root);
    let file = entry.file;

    // The project scan every module's emission needs, over the same file set
    // `glyph build` scans, through the builder every emitting surface shares.
    let searched = project.searched();
    let entries: Vec<(&str, glyph_db::SourceFile)> = searched
        .iter()
        .map(|(_, f)| (f.module_path.as_str(), f.file))
        .collect();
    let tables = crate::diagnostic::project_tables(db, &entries);
    let parsed_all: Vec<glyph_db::ParsedModule> = searched
        .iter()
        .map(|(_, f)| glyph_db::parse_module(db, f.file))
        .collect();

    let mut diagnostics = crate::diagnostic::project_file_diagnostics(
        db,
        file,
        &module_path,
        &tables,
        &project.config.policy,
    );
    // A malformed `glyph` key (E0116) fails `glyph check` on every file of the
    // project, so it is in every file's answer, at the manifest.
    diagnostics.extend(project.config.diagnostics(&project_root));

    // What the project could not be read from. The queried file is not in this
    // list: its own parse failure is the first diagnostic above, which is a
    // stronger statement than "unreadable".
    let mut unindexed: Vec<Value> = Vec::new();
    for ((fpath, entry), parsed) in searched.iter().zip(parsed_all.iter()) {
        if *fpath == path {
            continue;
        }
        let why = if parsed.module().is_none() {
            "the file does not parse, so nothing it declares is visible to this file's check"
        } else if glyph_db::resolve(db, entry.file).resolved().is_none() {
            "the file does not resolve, so nothing it declares is visible to this file's check"
        } else {
            continue;
        };
        unindexed.push(json!({ "path": display_path(&root, fpath), "why": why }));
    }

    let answer = json!({
        "path": display_path(&root, &path),
        "module": module_path,
        "project_root": project_root_label(&root, &project_root),
        "member": member,
        "member_detail": if member {
            Value::Null
        } else {
            json!(format!(
                "the project walk does not reach {}, so it is checked from its own \
                 contents against the project's modules and no module can import it",
                display_path(&root, &path),
            ))
        },
        "diagnostics": diagnostics,
        "unindexed": unindexed,
        "not_run": [
            {
                "what": "tsc",
                "why": "the TypeScript back-end checks emitted files on disk, and this \
                        reads a project without writing one. Run `glyph check` for that half."
            },
            {
                "what": "E0104, a local import naming no module",
                "why": "telling a mistyped sibling import from an installed npm package \
                        needs the build's view of `node_modules` and `package.json`, which \
                        this server does not read."
            },
            {
                "what": "E0400, a failing `@example` or `@doc @run`",
                "why": "an example is a claim about what the code does at run time (D23, \
                        D26), so `glyph check` decides it by emitting the project and \
                        running the example, and this reads a project without writing or \
                        running one. A project whose examples fail exits 1 under `glyph \
                        check` with every file here reported clean."
            }
        ],
    });
    Ok(to_json(&answer))
}

/// The type at a position, read inside the file's project.
///
/// The project is what makes a name declared in another module answerable.
/// Before 0.1.122 this ran the single-file front end on the text alone, and
/// every such name came back null (G227): the field read on an imported record
/// because the checker's own member-access rule needs the declaring module's
/// field set to reach it, and the import binding, the imported callee and the
/// imported variant because the reading that answers them is the cross-module
/// query the checker runs. The walk costs what `glyph_diagnostics` pays for the
/// same reason, and it buys four of the audit's positions.
///
/// A file the project cannot read at all answers null, which is what a position
/// in a file with no tree has always answered.
///
/// The reading itself is `analysis::hover_in`, which the language server's
/// `textDocument/hover` also calls: one implementation, so the two surfaces
/// cannot answer differently about one position (G219, G235).
fn tool_hover(args: &Value, server: &mut Server) -> Result<String, String> {
    let root = server.root.clone();
    let (path, text) = read_file(args, &root)?;
    let (line, character) = position(args)?;
    let offset = LineIndex::new(&text).offset(&text, line, character);
    let project_root = crate::module_root_for(&path, &root);
    let project = server.project(&project_root, &path);
    let Some(entry) = project.queried(&path) else {
        return Ok("null".to_string());
    };
    Ok(to_json(&crate::analysis::hover_in(
        &project.db,
        entry.file,
        offset,
    )))
}

fn tool_definition(args: &Value, root: &Path) -> Result<String, String> {
    let (path, text) = read_file(args, root)?;
    let (line, character) = position(args)?;
    let Some(a) = analyze_full(&text) else {
        return Ok("null".to_string());
    };
    let offset = LineIndex::new(&text).offset(&text, line, character);
    // The identity of what the position names, minted the same way
    // `glyph_references` mints one, so a definition answer chains straight into
    // `glyph_impact` instead of being re-derived from the file it landed in.
    let this_module = module_key(&path, root);
    let (entity, entity_absent) = match a.symbol_target(offset, &text, &this_module) {
        Some(SymbolTarget::Global { module, name }) => {
            (json!(format!("{module}::{name}")), Value::Null)
        }
        Some(SymbolTarget::Local) => (
            Value::Null,
            json!(
                "the definition is a file-private binding: a `let`, a parameter, a `match` \
                 binding or a lambda parameter. It has no `module::name` identity, because \
                 nothing outside this file can name it."
            ),
        ),
        None => (
            Value::Null,
            json!(
                "the position is not on a name the resolver bound to a module-level symbol, \
                 so this location carries no identity to key a further query by."
            ),
        ),
    };
    let mut value = match a.definition(offset, &text) {
        None => Value::Null,
        Some(Definition::Here(start, _)) => {
            let index = LineIndex::new(&text);
            location_value(FileCtx { path: &path, root, text: &text }, &index, start, start)
        }
        Some(Definition::InModule { module_path, name }) => {
            match declared_in_module(&path, root, &module_path, &name)? {
                Declared::At(location) => location,
                // The name has an identity and no span to point at: the
                // location is absent with its reason, the way `glyph_symbol`
                // reports the same declaration, and the entity stays.
                Declared::Stdlib => json!({
                    "path": Value::Null,
                    "path_absent": STDLIB_NO_SOURCE,
                    "range": Value::Null,
                    "range_absent": STDLIB_NO_SOURCE,
                }),
                // The module declares no such name, so the position is on a
                // name nothing declares, and it answers what an unbound name
                // answers. Both spellings reach this arm: `import ui { Nope }`
                // and `ui.Nope` are one unresolved name (E0105 either way).
                Declared::Nowhere => Value::Null,
            }
        }
    };
    if value.is_object() {
        value["entity"] = entity;
        value["entity_absent"] = entity_absent;
        if value.get("path_absent").is_none() {
            value["path_absent"] = Value::Null;
            value["range_absent"] = Value::Null;
        }
    }
    Ok(to_json(&value))
}

/// Where `module_path::name` is declared, for a definition answer.
enum Declared {
    /// In a `.glyph` file of this project, at this location.
    At(Value),
    /// In a stdlib module the compiler carries, which has no `.glyph` source.
    Stdlib,
    /// Nowhere: the module exists and declares no such name.
    Nowhere,
}

/// Find the declaration `module_path::name` that a use in `path` names.
///
/// One function for every import spelling: a use through `import ui
/// { Button }` and a read of `ui.Button` through `import ui` both arrive as
/// `Definition::InModule { "ui", "Button" }`, so the answer cannot depend on
/// how the consumer wrote its import (G249). Before 0.1.126 the namespace
/// spelling never got here and answered `null`, while the named spelling of a
/// stdlib name was refused as an unreadable `src/std/io.glyph`.
///
/// A module that is neither the stdlib nor a file of this project (an npm
/// package, a Node builtin) is refused: its declarations are TypeScript, and
/// this tool points into Glyph source.
fn declared_in_module(
    path: &Path,
    root: &Path,
    module_path: &str,
    name: &str,
) -> Result<Declared, String> {
    if let Some(exports) = StdlibStubs::new().exports_of(&module_path_from_key(module_path)) {
        return Ok(if exports.contains(name) {
            Declared::Stdlib
        } else {
            Declared::Nowhere
        });
    }
    // The import path is counted from the *importing* file's project root
    // (D41), which is the marked ancestor when there is one and the file's own
    // directory otherwise (see `module_root_for`).
    let file = crate::module_root_for(path, root)
        .join(module_path)
        .with_extension("glyph");
    let ftext = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!(
                "no file of this project is module `{module_path}`, so `{module_path}::{name}` \
                 is declared outside its Glyph source (an npm package or a Node builtin, whose \
                 declarations are TypeScript) and there is no `.glyph` location to go to"
            ));
        }
        Err(e) => return Err(format!("cannot read {}: {e}", file.display())),
    };
    Ok(match crate::analysis::find_symbol_span(&outline_of(&ftext), name) {
        Some((start, end)) => {
            let index = LineIndex::new(&ftext);
            Declared::At(location_value(
                FileCtx { path: &file, root, text: &ftext },
                &index,
                start,
                end,
            ))
        }
        None => Declared::Nowhere,
    })
}

/// The global identity of the top-level name `name` in this module, or `None`
/// when the module has no such name.
///
/// This is the by-name half of `symbol_target_at`, and it answers by the same
/// rule: an imported name reports the module that *declares* it, anything else
/// reports the file's own module. `module::name` is the identity every
/// cross-file query here is already keyed by, for the reason `Ty::Imported`
/// gives: a foreign module's symbol ids index an unrelated symbol in the
/// consumer's table.
///
/// The name alone is enough, with no kind beside it, because Glyph's module
/// namespace is flat and single. `fn Foo` beside `type Foo`, or a hoisted
/// variant beside a function of that name, is already rejected as a duplicate
/// declaration, so `module::name` picks out one symbol. `resolved.symbols` is
/// that namespace, which is why a hoisted union variant and an import binding
/// are both nameable and a `let` is not.
///
/// A namespace or aliased import names a module rather than a symbol, so there
/// is no identity to return for one.
fn named_target(resolved: &ResolvedModule, name: &str, this_module: &str) -> Option<SymbolTarget> {
    let sym = resolved.symbols.table.get(resolved.symbols.lookup(name)?)?;
    match &sym.kind {
        SymbolKind::ImportNamed { path, original } => Some(SymbolTarget::Global {
            module: path
                .segments
                .iter()
                .map(|s| s.as_ref())
                .collect::<Vec<&str>>()
                .join("/"),
            name: original.to_string(),
        }),
        SymbolKind::ImportNamespace { .. }
        | SymbolKind::ImportAlias { .. }
        | SymbolKind::Prelude { .. } => None,
        _ => Some(SymbolTarget::Global {
            module: this_module.to_string(),
            name: sym.name.to_string(),
        }),
    }
}

/// The error for a `name` the module does not declare.
///
/// It lists what the module does declare, because a caller reaching this is
/// holding a name that has since been renamed or moved, and the current list is
/// the useful next step. This is the answer a renamed symbol has to produce:
/// resolving to whatever is nearby instead is the bug a name exists to fix.
fn not_declared(name: &str, this_module: &str, resolved: &ResolvedModule) -> String {
    /// How many names the error lists before it stops. A module with a hundred
    /// declarations should not spend the caller's context on all of them.
    const LISTED: usize = 20;

    // Only names this tool could actually answer about. `by_name` also holds
    // namespace imports, aliased imports and prelude entries, and `named_target`
    // returns nothing for those because they name a module rather than a symbol
    // with an identity. Listing them made the message deny a name and then
    // advertise it: asking for `a` in a module that does `import a` answered
    // "declares no top-level name `a`. It declares: a, also", which sends the
    // caller back to the name that just failed. The list is only useful if
    // everything in it is a name that would work.
    let mut declared: Vec<&str> = resolved
        .symbols
        .by_name
        .keys()
        .filter(|n| named_target(resolved, n.as_ref(), this_module).is_some())
        .map(|n| n.as_ref())
        .collect();
    // `by_name` is a hash map, and one question must get one answer every time
    // it is asked.
    declared.sort_unstable();
    let listed = match declared.len() {
        0 => "nothing".to_string(),
        n if n <= LISTED => declared.join(", "),
        n => format!("{}, and {} more", declared[..LISTED].join(", "), n - LISTED),
    };
    format!("module `{this_module}` declares no top-level name `{name}`. It declares: {listed}")
}

/// The symbol one call is asking about, from whichever address it gave.
///
/// A call that gives both has to have them agree. They disagree exactly when
/// the coordinate has gone stale, which is what a name is there to catch, so
/// the answer is an error naming both sides. Preferring one would hand back a
/// well-formed answer about the caller's other address and leave them nothing
/// to notice, which is the whole failure.
fn resolve_address(
    address: &Address,
    module: &glyph_ast::Module,
    resolved: &ResolvedModule,
    index: &LineIndex,
    text: &str,
    this_module: &str,
) -> Result<Option<SymbolTarget>, String> {
    let at = |line: u32, character: u32| {
        let offset = index.offset(text, line, character);
        symbol_target_at(module, resolved, offset, text, this_module)
    };
    match address {
        Address::Position { line, character } => Ok(at(*line, *character)),
        Address::Name(name) => match named_target(resolved, name, this_module) {
            Some(target) => Ok(Some(target)),
            None => Err(not_declared(name, this_module, resolved)),
        },
        Address::Both {
            line,
            character,
            name,
        } => {
            let by_position = at(*line, *character);
            let by_name = named_target(resolved, name, this_module);
            if by_position == by_name {
                return Ok(by_name);
            }
            let found = |target: &Option<SymbolTarget>| match target {
                None => None,
                Some(SymbolTarget::Local) => Some("a local binding".to_string()),
                Some(SymbolTarget::Global { module, name }) => {
                    Some(format!("`{name}` from module `{module}`"))
                }
            };
            let here = found(&by_position).unwrap_or_else(|| "no name".to_string());
            let there = found(&by_name)
                .unwrap_or_else(|| format!("not a top-level name in module `{this_module}`"));
            Err(format!(
                "the two addresses disagree: line {line}, character {character} is on {here}, \
                 but `name` \"{name}\" is {there}. Send one address, not two that point at \
                 different symbols."
            ))
        }
    }
}

/// The answer when the file cannot be analysed far enough to resolve an
/// address.
///
/// A position addresses nothing when there is no tree to point into, so an
/// empty answer is honest and is what this tool has always given. A name is a
/// different claim: the caller named a symbol, and `[]` would read as "that
/// symbol has no references" when the truth is that we could not look.
fn unresolvable(
    address: &Address,
    this_module: &str,
    why: &str,
    wanted: &[Relation],
) -> Result<String, String> {
    match address.name() {
        None => Ok(relations_answer(
            None,
            Some(&format!("{why}, so the position addresses no symbol")),
            &Provenance::Undetermined(format!(
                "{why}, so there is no far end to have proved or asserted"
            )),
            None,
            wanted,
            BTreeMap::new(),
            &[],
            &[],
            // The file the address is in did not parse or did not resolve, so
            // the address never became a subject. There is nothing for a
            // generation record to be about, and the class says so rather than
            // an empty list saying nothing generated a symbol nobody named.
            &GeneratedFrom::not_indexed(GENERATED_FROM_NEEDS_AN_ENTITY),
        )),
        Some(name) => Err(format!(
            "cannot look up `{name}` in module `{this_module}`: {why}. \
             Run glyph_diagnostics on the file."
        )),
    }
}


/// The one reason an edge has no `from`: the occurrence sits at module level,
/// outside every declaration. An `import` binding is the case that happens in
/// practice; the `module` header is the other position that can hold one.
const MODULE_LEVEL: &str = "the occurrence is at module level, inside no declaration";

/// The relations `glyph_references` answers for a symbol address.
///
/// `CALLS` and `REFERENCES` partition every occurrence of the symbol.
/// `GENERATED_FROM` is a different question about the same node, read from a
/// different place: not where the symbol is used, but whether a `glyph gen` run
/// wrote the declaration and from what. It is answered by default because
/// leaving it out would make "every relation the address form holds" untrue,
/// and because the caller who needs it most is the one who does not yet know
/// the declaration is generated.
const SYMBOL_RELATIONS: &[Relation] =
    &[Relation::Calls, Relation::References, Relation::GeneratedFrom];

/// The relation `glyph_references` answers for a `Record.field` address. A
/// field is a different entity read from a different relation, so the address
/// form decides which one the call is about.
const FIELD_RELATIONS: &[Relation] = &[Relation::FieldAccess];

/// The relation `glyph_variants` answers.
const MATCH_RELATIONS: &[Relation] = &[Relation::MatchSites];

/// Where one relation is answered, or `None` when nothing answers it yet.
///
/// The vocabulary is one set and the surfaces are several, so a caller can name
/// a relation this call does not answer without having misspelled anything.
/// That is a different refusal from a word outside the set, and merging the two
/// would send a caller hunting for a typo it did not make.
///
/// The address form is part of the answer, not just the tool: `glyph_references`
/// reads the occurrence scan for a symbol and the field-use relation for a
/// `Record.field`, so naming the tool alone would tell a caller holding a field
/// address to call the tool it just called.
fn answered_by(relation: Relation) -> Option<&'static str> {
    match relation {
        Relation::Calls | Relation::References => {
            Some("`glyph_references` with a symbol address")
        }
        Relation::FieldAccess => Some("`glyph_references` with a `Record.field` address"),
        Relation::MatchSites => Some("`glyph_variants`"),
        Relation::GeneratedFrom => Some("`glyph_references` with a symbol address"),
    }
}

/// Which relations one call asked for, in answer order.
///
/// `answers` is what this surface can answer for the address it was given.
/// Absent means all of them, which is what a caller from before the argument
/// existed was asking for, so an old call keeps every location it had and gains
/// the label on each one.
///
/// Three refusals, and they are three different facts. A word outside the set
/// is not a relation. A relation another surface answers names that surface. A
/// relation nothing computes yet says so. All three are refusals rather than
/// empty lists, because absence of an edge means absence of a relation: a
/// silently dropped request would come back shaped exactly like "no such edges
/// exist".
fn read_relations(args: &Value, answers: &[Relation]) -> Result<Vec<Relation>, String> {
    read_relations_under(args, "relation", answers)
}

/// The same, under a named key, so a surface taking several relations at once
/// can spell the argument `relations` without a second reader beside this one.
/// Two readers is how two vocabularies start.
fn read_relations_under(
    args: &Value,
    key: &str,
    answers: &[Relation],
) -> Result<Vec<Relation>, String> {
    let answerable = || {
        answers
            .iter()
            .map(|r| r.wire())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let asked: Vec<String> = match args.get(key) {
        None | Some(Value::Null) => return Ok(answers.to_vec()),
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(items)) => {
            if items.is_empty() {
                return Err(format!(
                    "`{key}` is an empty array, which asks for nothing. Leave it out to \
                     ask for every relation this answers ({}).",
                    answerable()
                ));
            }
            let mut out = Vec::new();
            for item in items {
                match item.as_str() {
                    Some(s) => out.push(s.to_string()),
                    None => {
                        return Err(format!(
                            "`{key}` takes a relation name or an array of them; the array \
                             holds `{item}`."
                        ))
                    }
                }
            }
            out
        }
        Some(other) => {
            return Err(format!(
                "`{key}` takes a relation name or an array of them, got `{other}`."
            ))
        }
    };
    let mut wanted = Vec::new();
    for wire in &asked {
        let Some(relation) = Relation::from_wire(wire) else {
            return Err(format!(
                "`{wire}` is not a relation. The vocabulary is closed and holds {}.",
                Relation::vocabulary()
            ));
        };
        if !answers.contains(&relation) {
            return Err(match answered_by(relation) {
                Some(where_) => format!(
                    "`{wire}` is a relation and this answer does not hold it: {where_} \
                     answers it. This one answers {}.",
                    answerable()
                ),
                None => format!(
                    "`{wire}` is a relation and no surface answers it yet, so there is \
                     nothing to return for it. An empty list here would say the \
                     relationship does not hold, which nothing in the compiler \
                     establishes. This answer holds {}.",
                    answerable()
                ),
            });
        }
        wanted.push(relation);
    }
    // Answer order is the vocabulary's, not the request's, so one question gets
    // one answer however the caller happened to list it.
    Ok(Relation::all()
        .into_iter()
        .filter(|r| wanted.contains(r))
        .collect())
}

/// What stands behind the far end of an edge, and so whether the edge is
/// something the compiler established or something a TypeScript declaration
/// claimed.
///
/// The two are different facts wearing the same shape. An edge into a `.glyph`
/// declaration this project holds was checked by Glyph's own resolver against a
/// declaration it parsed. An edge into a name a `.d.ts` declares was checked by
/// `tsc` against a file no Glyph pass ever read, so the far end exists because
/// a declaration says it does. Merged into one list they are indistinguishable,
/// and a caller acting on the list cannot tell which half a rename is safe in.
///
/// The third member is not a hedge. It is the case where neither holds, and the
/// honest answer is to say what was checked instead of rounding to the nearer
/// of the two.
///
/// `Asserted` is the general word for a claim the compiler did not derive, and
/// it has two instances. A `.d.ts` says a declaration exists and `tsc` is what
/// checks it. A generation record says a `glyph gen` run wrote a declaration
/// from an artifact, and a content hash is what checks it. Neither is something
/// the compiler established, and reporting either as `Proved` would say it was.
enum Provenance {
    Proved(String),
    Asserted(String),
    Undetermined(String),
}

impl Provenance {
    fn wire(&self) -> &'static str {
        match self {
            Provenance::Proved(_) => "PROVED",
            Provenance::Asserted(_) => "ASSERTED",
            Provenance::Undetermined(_) => "UNDETERMINED",
        }
    }

    fn detail(&self) -> &str {
        match self {
            Provenance::Proved(d) | Provenance::Asserted(d) | Provenance::Undetermined(d) => d,
        }
    }
}

/// Whether the far end of an edge into `sym_module::name` was proved by the
/// compiler, asserted by a declaration file, or is neither.
///
/// The tests run in order of what they can establish. A `.glyph` member of this
/// project is the strongest: the module is a file on disk that the walk reached
/// and the pipeline parsed and resolved. The compiler's own stdlib surface is
/// next, and it is checked against the export list rather than assumed, so a
/// stdlib module asked for a name it does not export is reported as
/// undetermined rather than proved. Only then does a declaration file decide,
/// and the answer names the evidence.
fn symbol_provenance(
    project: &Project,
    root: &Path,
    sym_module: &str,
    name: &str,
) -> Provenance {
    if let Some((fpath, entry)) = project
        .searched()
        .into_iter()
        .find(|(_, f)| f.module_path == sym_module)
    {
        let where_ = display_path(root, fpath);
        // Holding a file under that module path is not the same as having read
        // the declaration, and the difference is the whole of this answer. A
        // file that does not parse was never keyed, and a file that parses and
        // declares no such name resolves this import to nothing, so `PROVED`
        // in either case claims the compiler examined a declaration it never
        // reached. The stdlib branch below has always drawn the second
        // distinction; this one drew neither.
        let db = &project.db;
        if glyph_db::parse_module(db, entry.file).module().is_none() {
            return Provenance::Undetermined(format!(
                "`{sym_module}` is {where_}, a file this project holds, and it does not parse, \
                 so nothing in it was keyed and there is no declaration at the far end to \
                 have proved"
            ));
        }
        let symbols = glyph_db::module_symbols(db, entry.file);
        let Some(table) = symbols.symbols() else {
            return Provenance::Undetermined(format!(
                "`{sym_module}` is {where_}, a file this project holds, and it does not \
                 resolve, so no name in it was keyed and there is no declaration at the far \
                 end to have proved"
            ));
        };
        return if table.by_name.contains_key(name) {
            Provenance::Proved(format!(
                "`{sym_module}` is {where_}, a Glyph module this project holds; the compiler \
                 parsed and resolved the declaration this edge points at"
            ))
        } else {
            Provenance::Undetermined(format!(
                "`{sym_module}` is {where_}, a Glyph module this project holds, and it \
                 declares no `{name}`, so this import does not resolve and there is no \
                 declaration at the far end to have proved or asserted"
            ))
        };
    }
    // The stdlib's surface is the compiler's own, which is why it is not a
    // declaration-file claim: the resolver holds the export list and the
    // emitter writes the implementation.
    let stdlib = StdlibStubs::new();
    if let Some(exports) = stdlib.exports_of(&module_path_from_key(sym_module)) {
        return if exports.contains(name) {
            Provenance::Proved(format!(
                "`{sym_module}` is a stdlib module the compiler carries, and it exports `{name}`"
            ))
        } else {
            Provenance::Undetermined(format!(
                "`{sym_module}` is a stdlib module the compiler carries and it does not export \
                 `{name}`, so this import does not resolve and there is no declaration at the \
                 far end to have proved or asserted"
            ))
        };
    }
    match asserting_declaration(&project.root, sym_module) {
        Some(evidence) => Provenance::Asserted(format!(
            "no Glyph module in this project is named `{sym_module}`; {evidence} declares it, so \
             `{name}` exists because a TypeScript declaration says so and `tsc` is what checks \
             it. Glyph's resolver never read the declaration"
        )),
        None => Provenance::Undetermined(format!(
            "`{sym_module}` is not a Glyph module this project holds, not a stdlib module the \
             compiler carries, and nothing under {} declares it: no `declare module` in a \
             `.d.ts` and no installed package of that name. What `{name}` is cannot be \
             established from this project",
            display_path(root, &project.root)
        )),
    }
}

/// What a node is, as an attribute of the node and never as part of its key.
///
/// A relation carries `Provenance`, which says whether the compiler proved the
/// far end of an edge or a declaration file claimed it. This says what the node
/// at that end actually is, and the two come apart in the case that matters
/// most. `type Row = extern_ts("z.infer<typeof s>")` is a Glyph declaration
/// this project holds: the resolver read it, so every edge into it is `PROVED`
/// and that is the truth. It is also a declaration with a raw TypeScript string
/// behind the name, which nothing in Glyph reads. A caller who has only the
/// provenance sees `PROVED` and concludes the compiler examined the thing.
///
/// **The origin is never part of the key.** `payments::PaymentResult` is that
/// declaration whether it came out of Glyph source or out of a generated
/// boundary, and an identity that encoded the difference would hand one
/// declaration two names the moment a project imported an npm package. That is
/// the failure 0.1.108 spent a release removing for the module half, and
/// repeating it one level down would undo it.
///
/// The fourth state is absence rather than a fourth origin. A name nothing in
/// the project declares is not `opaque-ts`, because saying so would name a
/// declaration file that does not exist, and it is not `glyph` either. It
/// carries no origin and says what was checked, the same way `Provenance`
/// refuses to round an unresolvable import to the nearer of its two facts.
enum Origin {
    /// Declared in Glyph source the compiler read: a `.glyph` module of this
    /// project, or the stdlib surface the compiler carries and emits.
    Glyph(String),
    /// A Glyph declaration of this project whose definition is an `extern_ts`
    /// escape. Keyed, addressable, and shapeless: `tsc` checks what is inside
    /// the string and Glyph's own checker does not.
    Extern(String),
    /// No Glyph module declares it. A `.d.ts` this project carries, or an
    /// installed package of that name, asserts it, and the compiler cannot see
    /// past the assertion.
    OpaqueTs(String),
}

impl Origin {
    fn wire(&self) -> &'static str {
        match self {
            Origin::Glyph(_) => "glyph",
            Origin::Extern(_) => "extern",
            Origin::OpaqueTs(_) => "opaque-ts",
        }
    }

    fn detail(&self) -> &str {
        match self {
            Origin::Glyph(d) | Origin::Extern(d) | Origin::OpaqueTs(d) => d,
        }
    }

    /// The pair an answer carries: the origin, and why it is absent when it is.
    ///
    /// Both keys are always present. A missing `origin` and an `origin` of
    /// `null` read the same to a program that checks for the key, and one of
    /// them means "this surface does not stamp origins" while the other means
    /// "this node has none", which are opposite claims.
    fn pair(this: Option<&Origin>) -> (Value, Value) {
        match this {
            Some(o) => (json!(o.wire()), Value::Null),
            None => (Value::Null, json!(ORIGIN_ABSENT)),
        }
    }
}

/// What an absent origin means, said once so every surface says it the same
/// way.
const ORIGIN_ABSENT: &str =
    "no Glyph module of this project declares it, the compiler's stdlib does not carry it, and \
     no TypeScript declaration under the project asserts it. It is not `opaque-ts`, because \
     that would name a declaration file that does not exist";

/// What `sym_module::name` is, as a node.
///
/// The order is the order of what can be established, and it is deliberately
/// the same order `symbol_provenance` walks so that the two answers are about
/// the same lookup. A `.glyph` member of this project decides first, and the
/// declaration inside it is read rather than assumed: a module this project
/// holds can still declare the name as an `extern_ts` escape, which is a
/// different node from an ordinary one and the whole reason this attribute is
/// not `Provenance` spelled again.
///
/// A file that is a member and does not parse yields no origin. The name was
/// never read, and stamping `glyph` on it would claim the compiler examined a
/// declaration it never reached.
fn symbol_origin(
    project: &Project,
    root: &Path,
    sym_module: &str,
    name: &str,
) -> Option<Origin> {
    if let Some((fpath, entry)) = project
        .searched()
        .into_iter()
        .find(|(_, f)| f.module_path == sym_module)
    {
        let where_ = display_path(root, fpath);
        let parsed = glyph_db::parse_module(&project.db, entry.file);
        // A member that does not parse yields no origin. The declaration was
        // never read, and `glyph` would claim the compiler examined something
        // it never reached.
        let module = parsed.module()?;
        return Some(match extern_ts_escape(module, name) {
            Some(escape) => Origin::Extern(format!(
                "`{sym_module}::{name}` is declared in {where_}, a Glyph module this project \
                 holds, and {}",
                escape.describe()
            )),
            None => Origin::Glyph(format!(
                "`{sym_module}::{name}` is declared in {where_}, a Glyph module this project \
                 holds, and the compiler parsed and resolved that declaration"
            )),
        });
    }
    let stdlib = StdlibStubs::new();
    if let Some(exports) = stdlib.exports_of(&module_path_from_key(sym_module)) {
        return exports.contains(name).then(|| {
            Origin::Glyph(format!(
                "`{sym_module}` is a stdlib module the compiler carries rather than a file of \
                 this project, and it exports `{name}`: the resolver holds the surface and the \
                 emitter writes the implementation"
            ))
        });
    }
    asserting_declaration(&project.root, sym_module).map(|evidence| {
        Origin::OpaqueTs(format!(
            "no Glyph module of this project is named `{sym_module}`; {evidence} asserts it, so \
             `{name}` is a shape a TypeScript declaration claims and nothing in Glyph read"
        ))
    })
}

/// `sym_module` as a `ModulePath`, for asking the stdlib surface about it.
///
/// The span is a placeholder: `exports_of` keys on the segments alone, and this
/// path is a lookup key rather than something any diagnostic points at.
fn module_path_from_key(sym_module: &str) -> glyph_ast::ModulePath {
    glyph_ast::ModulePath {
        segments: sym_module
            .split('/')
            .map(|s| std::sync::Arc::from(s) as glyph_ast::Ident)
            .collect(),
        span: glyph_lexer::Span::new(0, 0),
    }
}

/// The TypeScript declaration that claims module `name`, named so an answer can
/// point at its evidence, or `None` when nothing under the project does.
///
/// Two forms count, and they are the two ways a Glyph import reaches something
/// no Glyph file declares: an ambient `declare module "name"` in a `.d.ts` the
/// project carries (the `.types` directory), and an installed package of that
/// name. `node_modules` is looked for from the project root upward, the way
/// node's own resolution walks, and stops at a `.git` so a stray install in a
/// home directory cannot answer for a project.
///
/// This runs only when the symbol's module is neither a `.glyph` member nor a
/// stdlib module, so the common question never pays for the walk.
fn asserting_declaration(project_root: &Path, name: &str) -> Option<String> {
    let mut declaration_files = Vec::new();
    collect_dts_files(project_root, 0, &mut declaration_files);
    for file in &declaration_files {
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        if declares_module(&text, name) {
            return Some(display_path(project_root, file));
        }
    }
    let mut dir = project_root.to_path_buf();
    loop {
        let installed = dir.join("node_modules").join(name);
        if installed.is_dir() {
            return Some(format!("the installed package `{name}`"));
        }
        if dir.join(".git").exists() {
            break;
        }
        let Some(parent) = dir.parent() else { break };
        dir = parent.to_path_buf();
    }
    None
}

/// Every `*.d.ts` under `dir`, skipping the directories that are not the
/// project's own source: an installed dependency answers through
/// `node_modules` rather than through its files, and build output is a copy of
/// something already read.
///
/// Dot directories are descended into, unlike the `.glyph` walk, because
/// `.types` is where a project keeps the declarations it wrote by hand.
fn collect_dts_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    /// Deep enough for a project's own `.types` tree, shallow enough that a
    /// symlink loop cannot spend a call.
    const MAX_DEPTH: usize = 8;
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if name == "node_modules" || name == "target" || name == ".git" {
                continue;
            }
            collect_dts_files(&path, depth + 1, out);
        } else if name.ends_with(".d.ts") {
            out.push(path);
        }
    }
}

/// Whether `text` carries an ambient `declare module "name"` block.
fn declares_module(text: &str, name: &str) -> bool {
    const KEYWORD: &str = "declare module";
    let mut rest = text;
    while let Some(at) = rest.find(KEYWORD) {
        rest = &rest[at + KEYWORD.len()..];
        let body = rest.trim_start();
        let Some(quote) = body.chars().next() else {
            return false;
        };
        if quote != '"' && quote != '\'' {
            continue;
        }
        let after = &body[1..];
        let Some(close) = after.find(quote) else {
            return false;
        };
        if &after[..close] == name {
            return true;
        }
        rest = &after[close + 1..];
    }
    false
}

/// The record `glyph gen` writes into every file it generates, and the reader
/// that turns it back into `GENERATED_FROM` edges.
///
/// **Why the format lives on the reader's side.** `glyph-cli` writes it and
/// this crate reads it, and a format with two implementations is two formats
/// the first time one of them changes. `glyph-cli` already depends on this
/// crate, so one copy can be shared without a new crate or a new dependency
/// edge; the same reasoning put `enclosing_decl_name` here (G180).
///
/// **Why the record sits inside the generated file.** The question it exists to
/// answer is asked by whoever is about to edit a generated declaration, and the
/// header is the part of the file they are already looking at. A side manifest
/// can be deleted, can be left behind when the file is copied, and is not read
/// by anyone who did not already suspect the file was generated. `glyph regen`
/// has recovered its command from this header since it shipped, which is the
/// same channel working.
///
/// **The format is line-oriented, versioned, and sorted by entity id** (R7).
/// The record is committed and diffed along with the Glyph it annotates, so a
/// serialization that reordered between runs would recreate exactly the churn
/// the formatter exists to prevent. One entity per line means a spec that gains
/// a type adds one line.
///
/// ```text
/// // glyph-graph 1
/// // @generated-from source openapi fnv1a:1e83ba9c4e0f6a11 petstore.yaml
/// // @generated-from entity petstore::Order
/// // @generated-from entity petstore::Pet
/// ```
///
/// The hash comes before the path because a path is the one field that can
/// hold a space, so it is the one that has to be last.
pub mod generated {
    /// The format version. A file carrying a version this build does not know
    /// is [`RecordRead::Unreadable`] rather than parsed as far as it goes: a
    /// best-effort read of a newer format would report a subset of the entities
    /// as the whole set, and an entity missing from that subset reads as "this
    /// declaration was not generated", which is the one thing the record exists
    /// to get right.
    pub const VERSION: u32 = 1;

    const OPENER: &str = "// glyph-graph ";
    const PREFIX: &str = "// @generated-from ";

    /// The needle that says a file came out of `glyph gen`, independent of
    /// whether it carries a record. `glyph regen` recovers the whole command
    /// from it, and the reader uses it to tell a hand-written file (no record
    /// because nothing generated it) from one generated before records existed
    /// (no record because this build cannot see the edge that is there).
    const GEN_COMMAND: &str = "`glyph gen ";

    /// One generation record, as written and as read back.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Record {
        /// `openapi`, `dts` or `zod`: which generator wrote the file. It says
        /// what the hash covers, which differs between them.
        pub target: String,
        /// The source artifact, spelled the way the `gen` invocation spelled
        /// it, so it resolves against the directory `gen` was run from. That is
        /// the project root by the same convention `glyph regen` already
        /// depends on.
        pub source: String,
        /// [`content_hash`] of the artifact's bytes at generation time.
        pub source_hash: String,
        /// Every top-level declaration the run wrote, as `module::name`, sorted
        /// and deduplicated.
        pub entities: Vec<String>,
    }

    /// What reading a file's record found. The three arms are three different
    /// facts and collapsing any two of them loses the distinction the record is
    /// for.
    pub enum RecordRead {
        /// No record, and nothing says the file came out of `glyph gen`. No
        /// declaration in it was generated, as far as anything here records.
        None,
        /// A record this build can read.
        Record(Record),
        /// The file was generated and its record cannot be read. Carries why.
        /// This is absence of the answer, not absence of the relation.
        Unreadable(String),
    }

    /// FNV-1a/64, rendered as `fnv1a:` and sixteen hex digits.
    ///
    /// A content identifier rather than a cryptographic hash: it answers "are
    /// these the same bytes", it is not collision-proof against someone
    /// choosing the bytes, and nothing here treats it as a signature. The
    /// algorithm is fixed and version-independent (unlike
    /// `std::hash::DefaultHasher`, whose output is explicitly unstable across
    /// Rust releases), so a hash written into a committed file stays readable
    /// forever, and the same bytes hash the same way on every platform. The
    /// canonical view uses the same function for the same reason.
    pub fn content_hash(bytes: &[u8]) -> String {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in bytes {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        format!("fnv1a:{hash:016x}")
    }

    impl Record {
        /// The record as the block of comment lines that goes into the file.
        ///
        /// Sorting and deduplication happen here rather than at every call
        /// site, so byte-identity across runs is a property of the format
        /// rather than of whoever assembled the list.
        pub fn render(&self) -> String {
            let mut entities: Vec<&str> = self.entities.iter().map(String::as_str).collect();
            entities.sort_unstable();
            entities.dedup();
            let mut out = format!("{OPENER}{VERSION}\n");
            out.push_str(&format!(
                "{PREFIX}source {} {} {}\n",
                self.target, self.source_hash, self.source
            ));
            for entity in entities {
                out.push_str(&format!("{PREFIX}entity {entity}\n"));
            }
            out
        }

        /// Whether this record names `entity` as one of the declarations the
        /// run wrote.
        pub fn wrote(&self, entity: &str) -> bool {
            self.entities.iter().any(|e| e == entity)
        }
    }

    /// Read the record out of a generated file's text.
    pub fn read(text: &str) -> RecordRead {
        let mut version: Option<&str> = None;
        let mut source: Option<(String, String, String)> = None;
        let mut entities: Vec<String> = Vec::new();
        for line in text.lines() {
            let line = line.trim_end();
            if let Some(rest) = line.strip_prefix(OPENER) {
                version = Some(rest.trim());
                continue;
            }
            let Some(rest) = line.strip_prefix(PREFIX) else {
                continue;
            };
            if let Some(rest) = rest.strip_prefix("source ") {
                // `target hash path`, and the path is the rest of the line
                // because it is the field that can hold a space.
                let mut parts = rest.splitn(3, ' ');
                match (parts.next(), parts.next(), parts.next()) {
                    (Some(target), Some(hash), Some(path)) if !path.is_empty() => {
                        source = Some((target.to_string(), hash.to_string(), path.to_string()));
                    }
                    _ => {
                        return RecordRead::Unreadable(format!(
                            "its record carries a source line this build cannot read (`{line}`), \
                             so the artifact it was generated from is not established"
                        ))
                    }
                }
            } else if let Some(entity) = rest.strip_prefix("entity ") {
                entities.push(entity.trim().to_string());
            }
        }
        let Some(version) = version else {
            return match regen_command(text) {
                Some(command) => RecordRead::Unreadable(format!(
                    "it carries a `glyph gen` header (`{command}`) and no generation record, so it \
                     was written before records existed; which declarations that run wrote, and \
                     from what content, is not recorded anywhere in it"
                )),
                None => RecordRead::None,
            };
        };
        if version != VERSION.to_string() {
            return RecordRead::Unreadable(format!(
                "its generation record is format version `{version}` and this build reads version \
                 {VERSION}; reading it as far as this build understands would report part of the \
                 entity list as all of it"
            ));
        }
        let Some((target, source_hash, source)) = source else {
            return RecordRead::Unreadable(
                "its generation record opens a block and names no source artifact, so there is \
                 nothing at the far end of the edge to name"
                    .to_string(),
            );
        };
        entities.sort_unstable();
        entities.dedup();
        RecordRead::Record(Record { target, source, source_hash, entities })
    }

    /// Pull the backtick-quoted `glyph gen ...` command out of a generated
    /// file's header, without the backticks.
    ///
    /// `glyph regen` re-runs what this returns, and the reader above uses its
    /// presence to tell "nothing generated this" from "this was generated and
    /// the record is unreadable".
    pub fn regen_command(text: &str) -> Option<String> {
        let start = text.find(GEN_COMMAND)? + 1; // step past the opening backtick
        let rest = &text[start..];
        let end = rest.find('`')?;
        Some(rest[..end].to_string())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_record_round_trips_through_its_own_rendering() {
            let record = Record {
                target: "openapi".to_string(),
                source: "spec/petstore.yaml".to_string(),
                source_hash: content_hash(b"openapi: 3.0.0\n"),
                entities: vec!["petstore::Pet".to_string(), "petstore::Order".to_string()],
            };
            let text = format!("module petstore\n\n{}\ntype Order = {{}}\n", record.render());
            match read(&text) {
                RecordRead::Record(back) => {
                    assert_eq!(back.target, "openapi");
                    assert_eq!(back.source, "spec/petstore.yaml");
                    assert_eq!(back.source_hash, record.source_hash);
                    // Sorted on the way out, so the reader gets one order.
                    assert_eq!(back.entities, ["petstore::Order", "petstore::Pet"]);
                }
                _ => panic!("a rendered record did not read back:\n{text}"),
            }
        }

        /// A path with a space in it survives, because the path is the rest of
        /// the line rather than a whitespace-delimited field.
        #[test]
        fn a_source_path_holding_a_space_reads_back_whole() {
            let record = Record {
                target: "dts".to_string(),
                source: "my types/api.d.ts".to_string(),
                source_hash: content_hash(b"x"),
                entities: vec!["api::Row".to_string()],
            };
            match read(&record.render()) {
                RecordRead::Record(back) => assert_eq!(back.source, "my types/api.d.ts"),
                _ => panic!("a path with a space did not read back"),
            }
        }

        #[test]
        fn a_hand_written_file_carries_no_record_and_no_generator() {
            assert!(matches!(
                read("module m\n\n// Written by a person.\npub fn f() -> number {\n  return 1\n}\n"),
                RecordRead::None
            ));
        }

        /// The case the three-way split exists for. A file generated before
        /// records existed is not a hand-written file, and reporting it as one
        /// would say no declaration in it was generated.
        #[test]
        fn a_file_generated_before_records_existed_is_unreadable_rather_than_absent() {
            let text = "module api\n\n// Generated from spec.yaml. Regenerate with \
                        `glyph gen openapi spec.yaml --out src`.\n\ntype Row = {}\n";
            match read(text) {
                RecordRead::Unreadable(why) => {
                    assert!(why.contains("glyph gen openapi spec.yaml --out src"), "{why}");
                    assert!(why.contains("before records existed"), "{why}");
                }
                _ => panic!("a legacy generated file read as hand-written"),
            }
        }

        /// A version this build does not know is refused whole. Reading the
        /// entity lines it happens to understand would report a subset as the
        /// complete list.
        #[test]
        fn an_unknown_format_version_is_refused_rather_than_partly_read() {
            let text = "module api\n\n// glyph-graph 2\n// @generated-from source openapi \
                        fnv1a:0000000000000000 spec.yaml\n// @generated-from entity api::Row\n";
            match read(text) {
                RecordRead::Unreadable(why) => assert!(why.contains("version"), "{why}"),
                _ => panic!("a future format version was read as if this build knew it"),
            }
        }

        #[test]
        fn the_hash_is_fixed_and_moves_only_with_the_bytes() {
            assert_eq!(content_hash(b""), "fnv1a:cbf29ce484222325");
            assert_eq!(content_hash(b"a"), content_hash(b"a"));
            assert_ne!(content_hash(b"a"), content_hash(b"b"));
        }
    }
}

/// The `GENERATED_FROM` entry of one `glyph_references` answer: its edges, and
/// its own coverage.
///
/// Coverage is stated per relation and this relation reads something different
/// from the other two, so it cannot share theirs. `CALLS` and `REFERENCES` come
/// out of a sweep over every file in the project, and a file that does not
/// parse holds occurrences they could not see. A generation record lives in the
/// file that declares the entity and nowhere else, so an unreadable file
/// elsewhere in the project hides no edge from this answer, and naming it here
/// would report a gap that does not exist.
struct GeneratedFrom {
    edges: Vec<Value>,
    /// The declaring file, when it is generated and its record cannot be read.
    unindexed: Vec<Value>,
    /// Classes of subject a generation record cannot name at all.
    not_indexed: Vec<String>,
}

impl GeneratedFrom {
    /// No edge, and nothing was in the way of finding one. Either the
    /// declaring file carries no generation record, or it carries one that does
    /// not name this entity, or no file of this project declares it at all: in
    /// each case nothing here records the entity as generated, which is what an
    /// empty list says.
    fn none() -> GeneratedFrom {
        GeneratedFrom { edges: Vec::new(), unindexed: Vec::new(), not_indexed: Vec::new() }
    }

    /// The file was generated and its record could not be read, so whether this
    /// entity came out of that run is not established. Named rather than
    /// answered `[]`, which would say nothing generated it.
    fn unreadable(path: String, why: String) -> GeneratedFrom {
        GeneratedFrom {
            edges: Vec::new(),
            unindexed: vec![json!({ "path": path, "why": why })],
            not_indexed: Vec::new(),
        }
    }

    /// The subject is of a kind no generation record names.
    fn not_indexed(class: &str) -> GeneratedFrom {
        GeneratedFrom {
            edges: Vec::new(),
            unindexed: Vec::new(),
            not_indexed: vec![class.to_string()],
        }
    }

    fn value(&self) -> Value {
        json!({
            "edges": self.edges,
            "unindexed": self.unindexed,
            "not_indexed": self.not_indexed,
        })
    }
}

/// A generation record is keyed by `module::name`, so a subject with no such
/// identity is a class it cannot name rather than one it names and finds
/// nothing for.
const GENERATED_FROM_NEEDS_AN_ENTITY: &str =
    "a subject with no `module::name` identity. A generation record names the declarations one \
     `glyph gen` run wrote, keyed the way every other answer here keys them, so a local binding \
     or a position on no name is not something it can hold an entry for. Ask about the \
     declaration around it, which is what the run would overwrite.";

/// What the far end of a `GENERATED_FROM` edge is, said the same way every
/// time it is said.
const GENERATED_FROM_FAR_END: &str =
    "a `GENERATED_FROM` edge points at a source artifact rather than at a Glyph declaration, so \
     its far end has no `module::name` identity. `source` names the artifact and `source_hash` is \
     the content it was generated from";

/// The directory a generation record's paths resolve against.
///
/// `gen` records the source path as the invocation spelled it, so it resolves
/// against the directory `gen` was run from, and `glyph regen` has depended on
/// that being the project root since it shipped: the directory holding the
/// `package.json` that marks the project (D41). The database's root is the
/// *module* root inside it, `src/` by default, so the two are different
/// directories and resolving against the module root looks for the spec one
/// level too deep.
///
/// A project with no manifest marker has no such directory, and the module root
/// is what is left. Either way the answer names the path it read, so a caller
/// can see where it looked.
fn record_root(module_root: &Path, server_root: &Path) -> PathBuf {
    let mut dir = Some(module_root);
    while let Some(d) = dir {
        if crate::marked_project_src(d).is_some() {
            return d.to_path_buf();
        }
        if d == server_root || d.join(".git").exists() {
            break;
        }
        dir = d.parent();
    }
    module_root.to_path_buf()
}

/// Whether the artifact a generated file names still holds the bytes it was
/// generated from.
///
/// Two states and an absence, and the absence is not rounded to `CHANGED`: an
/// artifact that is not there was not compared, and reporting that as a
/// difference would manufacture a fact about content nobody read.
fn source_state(root: &Path, from: &Path, record: &generated::Record) -> (Value, Value, String) {
    let path = from.join(&record.source);
    let where_ = display_path(root, &path);
    match std::fs::read(&path) {
        Ok(bytes) => {
            let now = generated::content_hash(&bytes);
            let detail = format!(
                "`{where_}` was read and hashed, and it {} the content recorded at generation. \
                 That is a fact about that artifact's bytes and about nothing else: it does not \
                 say a fresh `glyph gen` run would write this file, and for a generator that \
                 follows references out of its entry file it does not cover the files it \
                 followed into",
                if now == record.source_hash { "is" } else { "is not" }
            );
            let state = if now == record.source_hash { "UNCHANGED" } else { "CHANGED" };
            (json!(state), json!(now), detail)
        }
        Err(e) => (
            Value::Null,
            Value::Null,
            format!(
                "the record names `{}` and `{where_}` could not be read ({e}), so its content \
                 was never compared with the recorded hash. Whether the artifact still holds the \
                 bytes this file was generated from is not established here",
                record.source
            ),
        ),
    }
}

/// The `GENERATED_FROM` edges of one symbol, read out of the file that declares
/// it.
///
/// The record is the generator's own claim, written into the file it wrote, so
/// the edge is `ASSERTED`: nothing in the compiler re-derives it, and the hash
/// beside it is what a caller checks it against. Calling it `PROVED` would say
/// the compiler established that this artifact produced this declaration, which
/// it cannot: it read a line of a comment.
fn generated_from(
    project: &Project,
    root: &Path,
    sym_module: &str,
    name: &str,
    entity: &str,
    origin: Option<&Origin>,
) -> GeneratedFrom {
    let Some((fpath, entry)) = project
        .searched()
        .into_iter()
        .find(|(_, f)| f.module_path == sym_module)
    else {
        // No file of this project declares it, so this project holds no
        // generation record that could name it. The record for a generated
        // declaration is written into the file that declares it and nowhere
        // else, which is what makes the empty answer exact rather than a gap.
        return GeneratedFrom::none();
    };
    let text = entry.file.source_text(&project.db);
    let where_ = display_path(root, fpath);
    // Read off the text rather than off a parse: the record is a block of
    // comment lines, so a file too broken to parse still says what generated
    // it, and answering `[]` for one would be the wrong absence.
    let record = match generated::read(text) {
        generated::RecordRead::None => return GeneratedFrom::none(),
        generated::RecordRead::Unreadable(why) => {
            let why = format!("{where_} was generated, and {why}");
            return GeneratedFrom::unreadable(where_, why);
        }
        generated::RecordRead::Record(record) => record,
    };
    if !record.wrote(entity) {
        // The file is generated and this run did not write this declaration.
        // Somebody added it by hand below the generated ones, and saying it was
        // generated would be as wrong as saying the generated ones were not.
        return GeneratedFrom::none();
    }

    let (state, now, detail) = source_state(root, &record_root(&project.root, root), &record);
    let index = LineIndex::new(text);
    let span = crate::analysis::find_symbol_span(&outline_of(text), name)
        .map(|(start, end)| narrow_to_name(text, start, end, name));
    let (from_origin, from_origin_absent) = Origin::pair(origin);
    let mut edge = serde_json::Map::new();
    edge.insert("relation".into(), json!(Relation::GeneratedFrom.wire()));
    edge.insert("from".into(), json!(entity));
    edge.insert("from_absent".into(), Value::Null);
    edge.insert("from_origin".into(), from_origin);
    edge.insert("from_origin_absent".into(), from_origin_absent);
    edge.insert("to".into(), Value::Null);
    edge.insert("to_absent".into(), json!(GENERATED_FROM_FAR_END));
    edge.insert("to_origin".into(), Value::Null);
    edge.insert("to_origin_absent".into(), Value::Null);
    // The record is the generator's claim about its own output, so this edge is
    // asserted in the same sense a `.d.ts` declaration is: read, not derived.
    let provenance = Provenance::Asserted(format!(
        "`glyph gen {}` wrote {where_} and recorded `{entity}` as one of the declarations it \
         wrote. Nothing in the compiler re-derives that edge; the recorded hash is what a caller \
         checks the claim against",
        record.target
    ));
    edge.insert("provenance".into(), json!(provenance.wire()));
    edge.insert("provenance_detail".into(), json!(provenance.detail()));
    edge.insert("generator".into(), json!(record.target));
    edge.insert("source".into(), json!(record.source));
    edge.insert("source_hash".into(), json!(record.source_hash));
    edge.insert("source_hash_now".into(), now);
    edge.insert("source_state".into(), state.clone());
    edge.insert(
        "source_state_absent".into(),
        if state.is_null() { json!(detail.clone()) } else { Value::Null },
    );
    edge.insert("source_state_detail".into(), json!(detail));
    edge.insert("path".into(), json!(where_));
    match span {
        Some((start, end)) => {
            edge.insert("range".into(), range_json(&index, text, start, end));
            edge.insert("range_absent".into(), Value::Null);
        }
        None => {
            edge.insert("range".into(), Value::Null);
            edge.insert(
                "range_absent".into(),
                json!(format!(
                    "the record names `{entity}` and {where_} does not parse, so the \
                     declaration's own span was never read"
                )),
            );
        }
    }
    GeneratedFrom { edges: vec![Value::Object(edge)], unindexed: Vec::new(), not_indexed: Vec::new() }
}

/// One edge, complete enough to be read on its own.
///
/// `relation` and the two ends are on the entry rather than only in the
/// envelope, because an entry lifted out of its reply has to still say what it
/// is about. The moment two relations appear in one answer, entries from each
/// are the same shape and position is all that tells them apart.
#[allow(clippy::too_many_arguments)]
fn edge_value(
    file: FileCtx<'_>,
    index: &LineIndex,
    span: &RelatedSpan,
    from: Option<String>,
    from_origin: Option<&Origin>,
    to: Option<&str>,
    to_origin: Option<&Origin>,
    provenance: &Provenance,
) -> Value {
    // An edge names two nodes, so an edge read on its own says what each of
    // them is. The near end is stamped even though it is a declaration of this
    // project every time it is not null, because "it is always `glyph` here" is
    // a thing this code would be asserting rather than computing, and a module
    // that declares the name as an `extern_ts` escape is a counterexample the
    // day somebody writes one.
    let (from_origin, from_origin_absent) = match &from {
        Some(_) => Origin::pair(from_origin),
        // No near-end node exists at all, which `from_absent` already says.
        // Repeating the absence reason here would spell one fact two ways.
        None => (Value::Null, Value::Null),
    };
    let (to_origin, to_origin_absent) = match to {
        Some(_) => Origin::pair(to_origin),
        None => (Value::Null, Value::Null),
    };
    let mut value = json!({
        "relation": span.relation.wire(),
        "from": from,
        "from_absent": from.is_none().then_some(MODULE_LEVEL),
        "from_origin": from_origin,
        "from_origin_absent": from_origin_absent,
        "to": to,
        "to_origin": to_origin,
        "to_origin_absent": to_origin_absent,
        "provenance": provenance.wire(),
        "path": display_path(file.root, file.path),
        "range": range_json(index, file.text, span.start, span.end),
    });
    // G506: an occurrence is either in the program or in a test the example
    // gate runs, and an entry says which. Only the two occurrence relations
    // can sit in a test; a field access or a match site in one is a class
    // those relations name as not indexed.
    if matches!(span.relation, Relation::Calls | Relation::References) {
        if let Some(out) = value.as_object_mut() {
            out.insert("context".to_string(), Value::Null);
        }
    }
    value
}

/// Stamp the test an occurrence sits in on its edge, `"example"` or
/// `"doc_run"`; an occurrence in the program keeps `null`.
fn set_context(value: &mut Value, test: Option<&glyph_db::TestRegion>) {
    if let (Some(out), Some(region)) = (value.as_object_mut(), test) {
        out.insert("context".to_string(), json!(region.context.wire()));
    }
}

/// The answer one `glyph_references` call returns.
///
/// The envelope exists because coverage binds per relation. A flat list of
/// locations cannot say what it could not index, so a project with one
/// unreadable file used to return a list shaped exactly like a complete one.
/// Each relation states its own edges and its own gaps, and a relation the
/// caller did not ask for is absent rather than empty.
#[allow(clippy::too_many_arguments)]
fn relations_answer(
    entity: Option<&str>,
    entity_absent: Option<&str>,
    provenance: &Provenance,
    origin: Option<&Origin>,
    wanted: &[Relation],
    mut edges: BTreeMap<Relation, Vec<Value>>,
    unindexed: &[Value],
    not_indexed: &[String],
    generated: &GeneratedFrom,
) -> String {
    let mut relations = serde_json::Map::new();
    for relation in wanted {
        // `GENERATED_FROM` states its own coverage, because it reads the
        // declaring file's record rather than the project-wide sweep the other
        // two read. Handing it the sweep's list would name files that hold no
        // edge it could have found.
        let entry = if *relation == Relation::GeneratedFrom {
            generated.value()
        } else {
            json!({
                "edges": edges.remove(relation).unwrap_or_default(),
                "unindexed": unindexed,
                "not_indexed": not_indexed,
            })
        };
        relations.insert(relation.wire().to_string(), entry);
    }
    let (origin_wire, origin_absent) = match entity {
        Some(_) => Origin::pair(origin),
        // There is no node to have an origin. `entity_absent` says why, and a
        // second sentence saying it again would read as a second fact.
        None => (Value::Null, Value::Null),
    };
    to_json(&json!({
        "entity": entity,
        "entity_absent": entity_absent,
        "provenance": provenance.wire(),
        "provenance_detail": provenance.detail(),
        "origin": origin_wire,
        "origin_absent": origin_absent,
        "origin_detail": origin.map(Origin::detail),
        "relations": Value::Object(relations),
    }))
}

/// Group classified spans into the per-relation lists an answer carries.
fn group_by_relation(edges: Vec<(Relation, Value)>) -> BTreeMap<Relation, Vec<Value>> {
    let mut out: BTreeMap<Relation, Vec<Value>> = BTreeMap::new();
    for (relation, value) in edges {
        out.entry(relation).or_default().push(value);
    }
    out
}

/// Every reference to one symbol, across the file's own project.
///
/// The symbol is addressed by a position or by name (see `Address`). Either way
/// the first thing that happens is that the address becomes a
/// `SymbolTarget::Global { module, name }` identity, and nothing downstream
/// sees the address again: the position argument was already only a way to name
/// a symbol, which is why a name can stand in its place without changing
/// anything else here.
///
/// This is the one tool on the incremental database, and it takes the database
/// only when it has to. The address is resolved from the queried file alone
/// first; a local binding, or a position that names nothing, is answered right
/// there. Only a module-level symbol reaches the project.
///
/// The sweep used to run first, so a question whose answer never left the file
/// still walked and re-read every file in the project: 11 ms on a 175-file tree
/// and 77 ms on a 340-file one, all of it discarded. That cost scales with the
/// project where the single-file answer does not.
///
/// On the project path it reads `parse_module` and `resolve` and never touches
/// `type_map`: the occurrence scan reads the resolution table only, so computing
/// types for the whole project was 47 ms of work whose 68,425 entries were
/// dropped unread.
fn tool_references(args: &Value, server: &mut Server) -> Result<String, String> {
    let root = server.root.clone();
    let (path, text) = read_file(args, &root)?;
    let address = read_address(args)?;
    // A record field is addressed through its record, so the address resolves
    // in two steps and the answer is a different relation: FIELD_ACCESS, the
    // relation the member-access check writes, rather than the occurrence scan.
    // Read before the relations, because the address form is what decides which
    // relations this call can answer at all.
    let field = address.name().map(FieldAddress::parse).transpose()?.flatten();
    let wanted = read_relations(
        args,
        if field.is_some() {
            FIELD_RELATIONS
        } else {
            SYMBOL_RELATIONS
        },
    )?;
    // Module paths, and so the search for other files naming this symbol, are
    // scoped to the file's own project (D41): another project's `import lib`
    // names its own `lib`, not this one. That is also why each project gets its
    // own database rather than one database over the server's root.
    let project_root = crate::module_root_for(&path, &root);
    let this_module =
        module_path_of(&project_root, &path).ok_or("the file is not under the project root")?;
    let index = LineIndex::new(&text);

    // Deliberately not `analyze_full`: that also assigns types, and every query
    // below reads the resolution table only. This is the same front end the
    // database runs (`parse_module` → `module_symbols` → `resolve`), on one
    // file, and it costs a fraction of a millisecond.
    let Ok(module) = glyph_parser::parse(&text) else {
        return unresolvable(&address, &this_module, "the file does not parse", &wanted);
    };
    let Ok(symbols) = collect_module_symbols(&module) else {
        return unresolvable(&address, &this_module, "the file does not resolve", &wanted);
    };
    let (resolved, _errs) = resolve_module(&module, symbols, &build_prelude());

    // Only a dotted name reaches here, and a dotted name is never a top-level
    // declaration.
    if let Some(field) = field {
        let record = named_target(&resolved, &field.record, &this_module).ok_or_else(|| {
            format!(
                "`{}` names no record in module `{this_module}`, so there is no \
                 `{}` to address. {}",
                field.record,
                field.field,
                not_declared(&field.record, &this_module, &resolved)
            )
        })?;
        return field_references(&field, record, server, &path, &project_root);
    }

    let target = resolve_address(&address, &module, &resolved, &index, &text, &this_module)?;
    let (sym_module, name) = match target {
        Some(SymbolTarget::Global { module, name }) => (module, name),
        // A local binding cannot be named from another file, so the project has
        // nothing to add and is never built.
        //
        // Only a position reaches this arm: `named_target` reads the module's
        // top-level table, and a `let` has no entry there, so a name never
        // resolves to a local.
        Some(SymbolTarget::Local) => {
            // A local has no `module::name` identity, so the answer names no
            // entity. That is a fact about locals rather than a lookup that
            // failed, and `entity_absent` is what keeps the two apart.
            let absent = "a local binding has no `module::name` identity; it is file-scoped and \
                          addressable only by position";
            let provenance = Provenance::Proved(
                "the binding is a `let`, parameter, or pattern binding in this file, which the \
                 compiler resolved against its own tree"
                    .to_string(),
            );
            let Some((line, character)) = address.position() else {
                return Ok(relations_answer(
                    None,
                    Some(absent),
                    &provenance,
                    None,
                    &wanted,
                    BTreeMap::new(),
                    &[],
                    &[],
                    &GeneratedFrom::not_indexed(GENERATED_FROM_NEEDS_AN_ENTITY),
                ));
            };
            let offset = index.offset(&text, line, character);
            let file = FileCtx { path: &path, root: &root, text: &text };
            // The near end is classified out of this file's own parse, which is
            // all a local ever needs: every occurrence of a file-scoped binding
            // sits in a declaration of the file that was named.
            let here = |decl: &str| {
                Some(match extern_ts_escape(&module, decl) {
                    Some(escape) => Origin::Extern(format!(
                        "`{this_module}::{decl}` is declared in {}, and {}",
                        display_path(&root, &path),
                        escape.describe()
                    )),
                    None => Origin::Glyph(format!(
                        "`{this_module}::{decl}` is declared in {}, a Glyph file the compiler \
                         parsed and resolved",
                        display_path(&root, &path)
                    )),
                })
            };
            let edges: Vec<(Relation, Value)> = relations_at(&module, &resolved, offset, &text, true)
                .into_iter()
                .map(|span| {
                    let decl = enclosing_decl_name(&module, span.start);
                    let origin = decl.as_deref().and_then(here);
                    let from = decl.map(|d| format!("{this_module}::{d}"));
                    (
                        span.relation,
                        edge_value(
                            file,
                            &index,
                            &span,
                            from,
                            origin.as_ref(),
                            None,
                            None,
                            &provenance,
                        ),
                    )
                })
                .collect();
            // One file, and it parsed, or this arm was never reached: there is
            // nothing the answer could have failed to index.
            return Ok(relations_answer(
                None,
                Some(absent),
                &provenance,
                None,
                &wanted,
                group_by_relation(edges),
                &[],
                // The binding itself is not something a generation record can
                // name. The declaration around it is, and it may well be
                // generated, which is why this is a named class and not `[]`.
                &[],
                &GeneratedFrom::not_indexed(GENERATED_FROM_NEEDS_AN_ENTITY),
            ));
        }
        // The position is on no resolvable name at all. There is no subject, so
        // there are no edges, and `entity_absent` says which of the two an
        // empty answer is: not "this symbol is unused".
        None => {
            let (line, character) = address.position().unwrap_or((0, 0));
            return Ok(relations_answer(
                None,
                Some(&format!(
                    "line {line}, character {character} is on no resolvable name, so there is no \
                     symbol to report relations for"
                )),
                &Provenance::Undetermined(
                    "the address names no symbol, so there is no far end".to_string(),
                ),
                None,
                &wanted,
                BTreeMap::new(),
                &[],
                &[],
                &GeneratedFrom::not_indexed(GENERATED_FROM_NEEDS_AN_ENTITY),
            ));
        }
    };

    let project = server.project(&project_root, &path);
    let entity = format!("{sym_module}::{name}");
    let provenance = symbol_provenance(project, &root, &sym_module, &name);
    let origin = symbol_origin(project, &root, &sym_module, &name);
    // R5. Read off the file that declares the symbol, and off nothing else: a
    // generation record is written into the file the run wrote, so this is a
    // one-file question sitting beside a project-wide one.
    let generated = generated_from(
        project,
        &root,
        &sym_module,
        &name,
        &entity,
        origin.as_ref(),
    );
    let db = &project.db;
    let mut edges: Vec<(Relation, Value)> = Vec::new();
    // What the sweep could not read, named rather than skipped. A file that
    // does not parse holds occurrences this answer cannot see, and dropping it
    // silently is what makes a partial list look like a complete one.
    let mut unindexed: Vec<Value> = Vec::new();
    // Tests the example gate runs that the sweep could not read, named one by
    // one (G506).
    let mut not_indexed: Vec<String> = Vec::new();
    for (fpath, entry) in project.searched() {
        let ftext = entry.file.source_text(db);
        let fparsed = glyph_db::parse_module(db, entry.file);
        let fresolved = glyph_db::resolve(db, entry.file);
        if fparsed.module().is_none() || fresolved.resolved().is_none() {
            unindexed.push(json!({
                "path": display_path(&root, fpath),
                "why": match fparsed.module() {
                    None => "the file does not parse, so no occurrence in it was read",
                    Some(_) => "the file does not resolve, so no occurrence in it was read",
                },
            }));
            continue;
        }
        // The file as the example gate compiles it, so a name used in an
        // `@example` or a `@doc` `glyph @run` fence is an occurrence here as
        // it is to the gate (G506). With no test in the file it is the file.
        let gate = glyph_db::test_view(db, entry.file);
        for test in gate.unread() {
            not_indexed.push(unread_test(&root, fpath, &entry.module_path, test));
        }
        let vtext = gate.text(ftext);
        let (Some(fmodule), Some(fresolved)) =
            (gate.parsed().module(), gate.resolved().resolved())
        else {
            continue;
        };
        let spans = global_relations_in(
            fmodule,
            fresolved,
            &entry.module_path,
            &sym_module,
            &name,
            vtext,
            true,
        );
        if spans.is_empty() {
            continue;
        }
        let index = LineIndex::new(ftext);
        let file = FileCtx { path: fpath, root: &root, text: ftext };
        for span in spans {
            let test = gate.region_of(span.start, span.end);
            let span = match test {
                Some(region) => match region.map(span.start, span.end) {
                    Some((start, end)) => RelatedSpan {
                        start,
                        end,
                        relation: span.relation,
                    },
                    None => continue,
                },
                None => span,
            };
            let decl = match test {
                Some(region) => Some(region.decl.clone()),
                None => enclosing_decl_name(fmodule, span.start),
            };
            // The near end sits in this file, so its origin is read off the
            // parse already in hand rather than looked up again.
            let from_origin = decl.as_deref().map(|d| match extern_ts_escape(fmodule, d) {
                Some(escape) => Origin::Extern(format!(
                    "`{}::{d}` is declared in {}, and {}",
                    entry.module_path,
                    display_path(&root, fpath),
                    escape.describe()
                )),
                None => Origin::Glyph(format!(
                    "`{}::{d}` is declared in {}, a Glyph module this project holds, and the \
                     compiler parsed and resolved that declaration",
                    entry.module_path,
                    display_path(&root, fpath)
                )),
            });
            let from = decl.map(|d| format!("{}::{d}", entry.module_path));
            let mut value = edge_value(
                file,
                &index,
                &span,
                from,
                from_origin.as_ref(),
                Some(&entity),
                origin.as_ref(),
                &provenance,
            );
            set_context(&mut value, test);
            edges.push((span.relation, value));
        }
    }
    // Both relations are read off the same parse and the same resolution table,
    // so a file that defeated one defeated the other. Stating it under each is
    // not duplication for its own sake: coverage is a property of a relation,
    // and a relation that later reads something else needs somewhere to say so.
    Ok(relations_answer(
        Some(&entity),
        None,
        &provenance,
        origin.as_ref(),
        &wanted,
        group_by_relation(edges),
        &unindexed,
        &not_indexed,
        &generated,
    ))
}

/// A record field, addressed as the record and then the field.
///
/// `User.email`, resolved in the module namespace of the file the call names,
/// the same rule `glyph_variants` uses for a type. A field is not a top-level
/// declaration, so a bare `email` is not an address: two records in one module
/// can each declare a field of that name, and answering about whichever one
/// came first would merge two entities under one spelling.
struct FieldAddress {
    /// The record as the querying file names it: one it declares or one it
    /// imports.
    record: String,
    field: String,
}

impl FieldAddress {
    /// Read a `Type.field` name. `Ok(None)` for a plain name, which is a
    /// declaration and goes down the occurrence path.
    ///
    /// Exactly one dot, and anything else is a malformed address rather than a
    /// name to try resolving. No declaration, variant or import binding this
    /// tool ever accepted has a dot in it, so a dotted name is always an
    /// attempt at a field, and falling through with one would answer "module
    /// `m` declares no top-level name `types.User.email`", which is true and
    /// tells the caller nothing about the form that would have worked.
    ///
    /// A namespaced record (`import types`, then `types.User`) is the two-dot
    /// case and is refused. The namespace names a module rather than a symbol,
    /// so `named_target` has no identity to return for it, which is the same
    /// limit `glyph_variants` has; the message says where to ask instead.
    fn parse(name: &str) -> Result<Option<FieldAddress>, String> {
        let Some((record, field)) = name.split_once('.') else {
            return Ok(None);
        };
        if record.is_empty() || field.is_empty() || field.contains('.') {
            return Err(format!(
                "`{name}` is not an address. A record field is `Record.field` \
                 (`User.email`), with the record named the way the file you are \
                 asking from names it. A record reached through a namespace \
                 import (`import types`, then `types.User`) cannot be addressed \
                 this way, because the namespace names a module and not a \
                 symbol: ask from the module that declares the record, or from \
                 one that imports it by name."
            ));
        }
        Ok(Some(FieldAddress {
            record: record.to_string(),
            field: field.to_string(),
        }))
    }
}

/// A `match` in a test the example gate runs, for the same reason as
/// [`TEST_FIELD_NOT_INDEXED`]: the match-coverage relation is written by the
/// checker pass over the program.
const TEST_MATCH_NOT_INDEXED: &str = "a `match` inside an `@example` or a `@doc` `glyph \
     @run` fence. The example gate compiles those, and the match-coverage relation is written \
     by the checker pass over the program, which does not type them (G547).";

/// A field access in a test the example gate runs. The analysis reads the
/// names in an `@example` and a `@doc` `glyph @run` fence off the file as the
/// gate compiles it (G506), and the field-use relation is still read off the
/// file's own checker pass, which never sees a test.
const TEST_FIELD_NOT_INDEXED: &str = "a field access inside an `@example` or a `@doc` \
     `glyph @run` fence. The example gate compiles those, and the field-use relation is \
     written by the checker pass over the program, which does not type them, so a renamed \
     field breaks the test and the gate is what reports it (G547).";

/// The classes of site this relation does not hold, named rather than left to
/// be discovered.
///
/// Absence in an impact answer means absence of a relation, so a class the
/// compiler never computes has to be said out loud. Both of these are places
/// where Glyph's own checker draws no conclusion and `tsc` catches the mistake
/// on the emitted TypeScript, which is exactly why a caller cannot infer them
/// from the sites that are here.
const FIELD_NOT_INDEXED: &[&str] = &[
    TEST_FIELD_NOT_INDEXED,
    "a record literal that constructs this record. An object literal gets no \
     expected type from the checker, so no key in one is ever joined to a field \
     of a declaration; renaming the field breaks the literal, and `tsc` is what \
     reports it.",
    "an object pattern that destructures this record (`Loaded({ email })`). The \
     pattern binder resolves fields against a structural payload record only, so \
     a named record reached through one has no field resolved.",
];

/// Every site naming one record field, across the file's own project.
///
/// The relation is the one the member-access check writes while it types each
/// file: a site is here because the checker resolved the object's field set and
/// found this field on it. Nothing here re-walks the members, and nothing here
/// infers a site from a spelling.
///
/// Three lists, and the split is the whole point. `sites` are proven: the
/// compiler joined each one to this declaration. `unkeyed` are sites that spell
/// the field on an object whose type never resolved to a field set, so the
/// compiler never decided which record they name and one of them may well be
/// over this one. `not_indexed` names the classes of site the relation does not
/// model at all.
fn field_references(
    address: &FieldAddress,
    target: SymbolTarget,
    server: &mut Server,
    path: &Path,
    project_root: &Path,
) -> Result<String, String> {
    let SymbolTarget::Global { module, name } = target else {
        return Err(format!(
            "`{}` is a local binding, and a local has no fields to address: a \
             record field belongs to a type declaration.",
            address.record
        ));
    };
    let root = server.root.clone();
    let project = server.project(project_root, path);
    // A file the walk skips is not a member, so the relation holds none of its
    // sites, and an answer keyed from its namespace would be missing every one
    // of them. The same rule `glyph_variants` applies.
    if !project.files.contains_key(path) {
        return Err(format!(
            "{} is not a member of the project at {}, so the field-use relation \
             holds none of its sites and an answer keyed from it would be missing \
             them. Ask about a file the project walk reaches.",
            display_path(&root, path),
            display_path(&root, project_root),
        ));
    }
    let entity = format!("{module}::{name}.{}", address.field);
    let found = field_sites(project, &root, &module, &name, &address.field);

    // The declaration is a site of its own, so its absence says the record does
    // not declare this field. Answering `[]` there would read as "nothing uses
    // it", which is a different and much more expensive claim.
    if !found.declared {
        return Err(field_not_declared(server, path, project_root, &module, &name, address));
    }

    // The answer names one relation and every coverage statement under it is
    // that relation's own. `sites` are its edges; `unkeyed`, `unindexed` and
    // `not_indexed` are what it could not reach, stated beside the edges rather
    // than above the answer.
    Ok(to_json(&json!({
        "entity": entity,
        "relation": Relation::FieldAccess.wire(),
        "sites": found.sites,
        "unkeyed": found.unkeyed,
        "unindexed": found.unindexed,
        "not_indexed": FIELD_NOT_INDEXED,
    })))
}

/// One sweep of the field-use relation, before either surface renders it.
///
/// Held apart from `field_references` because `glyph_impact` reads the same
/// relation to a different shape, and a second sweep beside this one is how two
/// answers about one field start to disagree.
struct FieldSearch {
    /// Sites the compiler joined to this declaration.
    sites: Vec<Value>,
    /// Sites that spell the field on an object whose type never resolved to a
    /// field set. The compiler never decided which record they name, and one of
    /// them may well be over this one.
    unkeyed: Vec<Value>,
    /// Files the sweep could not read, named one by one.
    unindexed: Vec<Value>,
    /// Whether the record declares the field at all.
    declared: bool,
}

/// Every site naming one record field, across one project.
///
/// The relation is the one the member-access check writes while it types each
/// file: a site is here because the checker resolved the object's field set and
/// found this field on it. Nothing here re-walks the members, and nothing here
/// infers a site from a spelling.
fn field_sites(
    project: &Project,
    root: &Path,
    module: &str,
    name: &str,
    field: &str,
) -> FieldSearch {
    let owner = FieldOwner::Declared {
        module: module.to_string(),
        name: name.to_string(),
    };
    let db = &project.db;
    let mut sites: Vec<Value> = Vec::new();
    let mut unkeyed: Vec<Value> = Vec::new();
    // What the sweep could not read, named rather than skipped. The relation
    // holds nothing for a file that does not parse or does not resolve, so its
    // field sites are invisible here, and dropping it silently is what makes a
    // partial list look like a complete one. Coverage is stated per relation.
    let mut unindexed: Vec<Value> = Vec::new();
    let mut declared = false;
    for (fpath, entry) in project.searched() {
        let parsed = glyph_db::parse_module(db, entry.file);
        if parsed.module().is_none() {
            unindexed.push(json!({
                "path": display_path(root, fpath),
                "why": "the file does not parse, so no field site in it was read",
            }));
            continue;
        }
        if glyph_db::resolve(db, entry.file).resolved().is_none() {
            unindexed.push(json!({
                "path": display_path(root, fpath),
                "why": "the file does not resolve, so no field site in it was read",
            }));
            continue;
        }
        let uses = glyph_db::field_uses(db, entry.file);
        // Built on the first matching site rather than per file. Most files in
        // a project name no site of any one field, and a line index over every
        // one of them is work whose answer is thrown away.
        let mut rendered: Option<(LineIndex, Vec<OutlineSymbol>)> = None;
        let ftext = entry.file.source_text(db);
        let file = FileCtx { path: fpath, root, text: ftext };
        for site in uses.sites() {
            if site.field() != field {
                continue;
            }
            let unresolved = match site.owner() {
                FieldOwner::Declared { .. } if site.owner() != &owner => continue,
                FieldOwner::Declared { .. } => None,
                // A field set with no declaration behind it is a different
                // record, decided: an inline annotation or a stdlib type is
                // never this declaration.
                FieldOwner::Undeclared { .. } => continue,
                FieldOwner::Unresolved { display } => Some(display.clone()),
            };
            if site.access() == FieldAccess::Declaration && unresolved.is_none() {
                declared = true;
            }
            let (index, outline) = rendered.get_or_insert_with(|| {
                (
                    LineIndex::new(ftext),
                    parsed.module().map(module_outline).unwrap_or_default(),
                )
            });
            let value = field_site_value(
                file,
                index,
                outline,
                &entry.module_path,
                site,
                unresolved.as_deref(),
            );
            match unresolved {
                None => sites.push(value),
                Some(_) => unkeyed.push(value),
            }
        }
    }
    FieldSearch { sites, unkeyed, unindexed, declared }
}

/// One field site as the answer carries it: where it is, which declaration it
/// sits in, and what it does with the field.
///
/// The range is narrowed to the field's own name inside the site's span,
/// because this relation is what a rename writes its edits from and a span
/// covering `u.email` would rewrite the object along with the field. The
/// narrowing is a search for the spelling inside the span the checker recorded,
/// so it is a relocation hint rather than a key; a span it cannot narrow is
/// reported whole rather than dropped.
fn field_site_value(
    file: FileCtx<'_>,
    index: &LineIndex,
    outline: &[OutlineSymbol],
    module: &str,
    site: &FieldSite,
    unresolved: Option<&str>,
) -> Value {
    let span = site.span();
    let (start, end) = narrow_to_name(file.text, span.start, span.end, site.field());
    // The declaration a site sits in. For a read or a write that is whichever
    // top-level declaration contains it; for the field's own declaration and
    // for a `@redact` name it is the record, and the record is what the
    // relation already keyed the site to.
    //
    // The record has to be named rather than looked up, because a `@redact`
    // annotation sits *before* the `type` keyword the declaration's span starts
    // at, so the containment search finds nothing and the site came back with
    // no declaration at all.
    let declaration = match (site.access(), site.owner()) {
        (FieldAccess::Declaration | FieldAccess::Redact, FieldOwner::Declared { module, name }) => {
            Some(format!("{module}::{name}"))
        }
        _ => outline
            .iter()
            .find(|s| s.span.0 <= span.start && span.start < s.span.1)
            .map(|s| format!("{module}::{}", s.name)),
    };
    let mut out = serde_json::Map::new();
    // The relation is on the entry and not only on the envelope, so an entry
    // lifted out of the answer still says what put it there. A site the
    // compiler never joined to a record stands in no relation, and naming one
    // on it would claim the edge `unkeyed` exists to say does not hold.
    out.insert(
        "relation".to_string(),
        match unresolved {
            None => json!(Relation::FieldAccess.wire()),
            Some(_) => Value::Null,
        },
    );
    out.insert("path".to_string(), json!(display_path(file.root, file.path)));
    out.insert(
        "range".to_string(),
        range_json(index, file.text, start, end),
    );
    out.insert(
        "declaration".to_string(),
        match declaration {
            Some(d) => json!(d),
            None => Value::Null,
        },
    );
    out.insert("access".to_string(), json!(site.access().as_str()));
    match unresolved {
        None => {
            out.insert("indexed".to_string(), json!(true));
        }
        Some(display) => {
            out.insert("indexed".to_string(), json!(false));
            out.insert(
                "relation_absent".to_string(),
                json!(format!(
                    "no {} edge holds for this site: the compiler never joined it \
                     to a record.",
                    Relation::FieldAccess.wire()
                )),
            );
            out.insert(
                "not_indexed".to_string(),
                json!(format!(
                    "the object's type is `{display}`, which never resolved to a \
                     field set, so the compiler never joined this site to a record. \
                     It may be over this one."
                )),
            );
        }
    }
    Value::Object(out)
}

/// The last occurrence of `name` inside `[start, end)`, or the whole span when
/// it holds no such text.
fn narrow_to_name(text: &str, start: u32, end: u32, name: &str) -> (u32, u32) {
    let Some(slice) = text.get(start as usize..end as usize) else {
        return (start, end);
    };
    match slice.rfind(name) {
        Some(at) => {
            let s = start + at as u32;
            (s, s + name.len() as u32)
        }
        None => (start, end),
    }
}

/// The error for a field the record does not declare.
///
/// It lists the record's own fields, for the same reason `not_declared` lists a
/// module's names: a caller reaching this holds a field name that has been
/// renamed or moved, and the current list is the useful next step. A record the
/// answer cannot read the fields of says that instead of listing nothing.
fn field_not_declared(
    server: &mut Server,
    path: &Path,
    project_root: &Path,
    module: &str,
    name: &str,
    address: &FieldAddress,
) -> String {
    let project = server.project(project_root, path);
    let db = &project.db;
    let owner = FieldOwner::Declared {
        module: module.to_string(),
        name: name.to_string(),
    };
    let mut fields: Vec<String> = Vec::new();
    for (_, entry) in project.searched() {
        for site in glyph_db::field_uses(db, entry.file).sites() {
            if site.access() == FieldAccess::Declaration && site.owner() == &owner {
                fields.push(site.field().to_string());
            }
        }
    }
    match fields.is_empty() {
        true => format!(
            "`{module}::{name}` declares no fields this project can read, so it has \
             no field `{}` to address. A `type` whose body is not written as a \
             record inline (an alias, a union, a generic application) declares no \
             field of its own; a field reached through one belongs to the record \
             the declaration names.",
            address.field
        ),
        false => format!(
            "`{module}::{name}` has no field `{}`. It declares: {}.",
            address.field,
            fields.join(", ")
        ),
    }
}

/// Every match site in the project over one type, and which variants each
/// site's arms name.
///
/// The answer is descriptors, never ids. A site's identity inside the relation
/// is a cursor in one computation: it is not published, not compared across
/// revisions, and an answer carrying one would hand back a handle that the
/// next edit silently repoints. What crosses the boundary is what an agent
/// relocates the site from, which is the declaration it sits in, the scrutinee
/// as written, and the line.
///
/// The type is addressed by `name`, resolved in the module namespace of the
/// file the call names. That is the same rule `glyph_references` uses, and it
/// is the half that makes the answer about one declaration: eleven unrelated
/// declarations in the dogfood corpus are named `Command`, and the module the
/// name resolves to is what tells them apart. A name that resolves to nothing
/// is matched against the relation's own type ends, which is how a prelude or
/// stdlib union is asked for, and two matches is an error rather than a pick.
fn tool_variants(args: &Value, server: &mut Server) -> Result<String, String> {
    let root = server.root.clone();
    let (path, text) = read_file(args, &root)?;
    let name = type_name_arg(args)?;
    // One relation, selectable by the same name it comes back under. A
    // vocabulary that can only be read is half a vocabulary, and a caller that
    // names `CALLS` here is told which surface answers it rather than handed
    // match sites.
    read_relations(args, MATCH_RELATIONS)?;
    // The name of a variant that does not exist yet. With it, the call is a
    // question about a change rather than about what is there.
    let proposed = proposed_variant_arg(args)?;
    let project_root = crate::module_root_for(&path, &root);
    let this_module =
        module_path_of(&project_root, &path).ok_or("the file is not under the project root")?;

    // The same single-file front end `tool_references` runs, for the same
    // reason: the address is resolved from the queried file, and only the
    // relation itself needs the project.
    let Ok(module) = glyph_parser::parse(&text) else {
        return Err(unreadable(&name, &this_module, "the file does not parse"));
    };
    let Ok(symbols) = collect_module_symbols(&module) else {
        return Err(unreadable(&name, &this_module, "the file does not resolve"));
    };
    // Held rather than passed inline: it is also what says whether a name the
    // module does not declare is nonetheless a name the file can use.
    let prelude = build_prelude();
    let (resolved, _errs) = resolve_module(&module, symbols, &prelude);
    refuse_non_type(&module, &resolved, &name)?;
    let target = named_target(&resolved, &name, &this_module);

    let project = server.project(&project_root, &path);
    let db = &project.db;
    // A file the walk skips is not a member, so the relation holds none of its
    // sites. Answering from its namespace would report a complete set that is
    // missing every site in the file the caller named.
    if !project.files.contains_key(&path) {
        return Err(format!(
            "{} is not a member of the project at {}, so the match-coverage relation \
             holds none of its sites and an answer keyed from it would be missing them. \
             Ask about a file the project walk reaches.",
            display_path(&root, &path),
            display_path(&root, &project_root),
        ));
    }
    let cov = project_match_coverage(db, db.project_files_input());
    let decls = cov.decls();

    let want = wanted_type(decls, target, &name);
    let mut matched: Vec<&CoverageTypeRef> = cov
        .types()
        .filter(|end| end_matches(decls, end, &want))
        .collect();
    if matched.len() > 1 {
        let listed: Vec<String> = matched.iter().map(|e| render_type_end(decls, e)).collect();
        return Err(format!(
            "`{name}` names more than one type this project matches on: {}. A display name \
             is not an address. Ask from a file that declares or imports the one you mean, \
             so the module it resolves to decides which.",
            listed.join(", ")
        ));
    }
    let end = match matched.pop() {
        Some(end) => end.clone(),
        None => derive_type_end(decls, &want, &this_module, &resolved, &prelude)?,
    };

    // What the union itself declares. A caller asking about a change needs it
    // twice over: to see what it is changing, and because a proposed name the
    // union already has is not the edit it looks like.
    let shape = union_shape(db, decls, &project.files, &end);
    if let UnionShape::NotAUnion(what) = &shape {
        return Err(format!(
            "`{name}` is {what}, not a tagged union. `{}` has no variants, so no \
             match site is ever filed over it and there is nothing here to add a \
             variant to. That is a different answer from an empty site list, which \
             says a union exists and nothing matches on it.",
            render_type_end(decls, &end),
        ));
    }
    if let Some(proposed) = &proposed {
        match &shape {
            UnionShape::Variants(existing) if existing.iter().any(|v| v.name == *proposed) => {
                return Err(format!(
                    "`{proposed}` is already a variant of `{}`, whose variants are {}. \
                     Adding a name the union already has is not the change this answers \
                     about.",
                    render_type_end(decls, &end),
                    existing
                        .iter()
                        .map(|v| v.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                ));
            }
            UnionShape::Unread(why) => {
                return Err(format!(
                    "cannot answer for a `proposed_variant` of `{name}`: {why}. Without \
                     the current variant list there is no way to tell whether \
                     `{proposed}` already exists, and a consequence stated for an edit \
                     that turns out not to be one would be a guess. Ask again without \
                     `proposed_variant` for the sites and what each does today."
                ));
            }
            _ => {}
        }
    }

    let by_module: BTreeMap<&str, (&Path, SourceFile)> = project
        .files
        .iter()
        .map(|(p, f)| (f.module_path.as_str(), (p.as_path(), f.file)))
        .collect();
    let mut render = SiteRender {
        db,
        root: &root,
        decls,
        by_module,
        files: BTreeMap::new(),
    };

    let sites: Vec<Value> = cov
        .sites_over(&end)
        .map(|site| {
            let mut value = render.value(site);
            if proposed.is_some() {
                value["consequence"] = json!(consequence(&site.site));
            }
            value
        })
        .collect();
    // Sites that name a variant of this type through a payload rather than as
    // their own scrutinee. `match r { Ok(Some(n)) => ... }` over a
    // `Result<Option<T>, E>` names `Some` of `Option` a level down, and the
    // relation files that site under `Result`, so the list above cannot hold
    // it. It is still a site that has to change when `Option` gains a
    // variant, which is the question this tool is asked, so it is named here
    // rather than left out. A union that appears both as a scrutinee and
    // inside its own payload is in both lists, because it is both.
    let nested: Vec<Value> = cov
        .sites()
        .iter()
        .filter_map(|site| {
            let mut value = render.nested_value(site, &end, &name)?;
            if proposed.is_some() {
                value["consequence"] = json!(nested_consequence(&site.site));
            }
            Some(value)
        })
        .collect();
    // Sites over a same-named type this project could not key. They are not
    // the answer and they are not absent from it either: absence in this
    // relation means no relation exists, and one of these may well be over the
    // type that was asked about, with the module string that would have joined
    // them naming nothing this project has.
    let unkeyed: Vec<Value> = cov
        .sites()
        .iter()
        .filter(|site| site.scrutinee_type != end && unkeyed_namesake(&site.scrutinee_type, &name))
        .map(|site| {
            let mut value = render.value(site);
            value["type"] = type_end_value(decls, &site.scrutinee_type);
            // The relation never joined this site to the type being asked
            // about, so there is no consequence to state for it, and no edge
            // either. Naming it is the point: leaving it out would say no such
            // site exists, and stamping the relation on it would claim the edge
            // this list exists to say does not hold.
            value["relation"] = Value::Null;
            value["relation_absent"] = json!(format!(
                "no {} edge holds for this site: this project never joined it to \
                 `{}`.",
                Relation::MatchSites.wire(),
                render_type_end(decls, &end),
            ));
            if proposed.is_some() {
                value["consequence"] = json!("NOT_INDEXED");
            }
            value
        })
        .collect();

    // What the sweep could not read, named rather than skipped. The coverage
    // relation holds nothing for a file that does not parse or does not
    // resolve, so whatever that file matches on is invisible here. Stating it
    // matters more once a total exists than it did beside a bare list: a
    // number that counted the readable files and said nothing about the rest
    // is a partial list with an authoritative figure in front of it.
    let mut unindexed: Vec<Value> = Vec::new();
    for (fpath, entry) in project.searched() {
        let why = if glyph_db::parse_module(db, entry.file).module().is_none() {
            "the file does not parse, so no match site in it was read"
        } else if glyph_db::resolve(db, entry.file).resolved().is_none() {
            "the file does not resolve, so no match site in it was read"
        } else {
            continue;
        };
        unindexed.push(json!({ "path": display_path(&root, fpath), "why": why }));
    }

    let summary = variant_summary(
        &sites,
        &nested,
        &unkeyed,
        &unindexed,
        proposed.as_deref(),
        &render_type_end(decls, &end),
    );

    // One relation, named where the caller can read it, with every coverage
    // statement under it belonging to that relation: `sites` and `nested` are
    // its edges, `unkeyed` and `unindexed` are what it could not reach.
    let mut answer = json!({
        "type": type_block(decls, &end, &shape, type_origin(project, &root, &end).as_ref()),
        "relation": Relation::MatchSites.wire(),
        "summary": summary,
        "sites": sites,
        "unindexed": unindexed,
    });
    if let Some(proposed) = &proposed {
        answer["proposed_variant"] = json!(proposed);
    }
    if !nested.is_empty() {
        answer["nested"] = json!(nested);
    }
    if !unkeyed.is_empty() {
        answer["unkeyed"] = json!(unkeyed);
    }
    Ok(to_json(&answer))
}

/// The optional `proposed_variant` argument: the name a caller is about to add
/// to the union, which turns the lookup into a question about a change.
///
/// A malformed one is a malformed call, for the same reason `name` is checked:
/// a consequence reported for `Pendign` reads exactly like one reported for
/// the variant that was meant.
fn proposed_variant_arg(args: &Value) -> Result<Option<String>, String> {
    match args.get("proposed_variant") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if is_variant_name(s) => Ok(Some(s.clone())),
        Some(Value::String(s)) => Err(format!(
            "`proposed_variant` is `{s}`, which cannot be written as a variant name. \
             A variant is an identifier, so this is a malformed request rather than a \
             variant that does not exist yet."
        )),
        Some(other) => Err(format!(
            "`proposed_variant` must be a string, got `{other}`"
        )),
    }
}

/// Whether a string could be written as a variant name in a union declaration.
fn is_variant_name(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_')
}

/// One variant of a tagged union, as an answer reports it.
struct VariantShape {
    name: String,
    /// The payload the variant carries, lowered and rendered by the compiler.
    /// `None` for a variant declared without one, and for one whose payload
    /// this answer could not lower, which `payload_unread` tells apart.
    payload: Option<String>,
    /// Why a declared payload is not reported. `None` when there is nothing
    /// to report or nothing went unread.
    payload_unread: Option<String>,
    /// The syntax that constructs this variant, which is the string
    /// `display_ty` prints for it inside its own union. `None` only when the
    /// payload went unread, since the construction includes it.
    construct: Option<String>,
}

impl VariantShape {
    /// Read one variant through `lowerer`, or without one when the declaring
    /// module did not resolve.
    fn read(v: &glyph_ast::UnionVariant, lowerer: Option<&Lowerer<'_>>, why_unread: &str) -> Self {
        let name = v.name.to_string();
        match (&v.payload, lowerer) {
            (None, _) => VariantShape {
                construct: Some(name.clone()),
                name,
                payload: None,
                payload_unread: None,
            },
            (Some(payload), Some(lowerer)) => {
                let ty = crate::analysis::variant_ty(&v.name, Some(payload), lowerer);
                let rendered = match &ty {
                    Ty::Union { variants } => variants
                        .first()
                        .and_then(|v| v.payload.as_ref())
                        .map(display_ty),
                    _ => None,
                };
                VariantShape {
                    name,
                    payload: rendered,
                    payload_unread: None,
                    construct: Some(display_ty(&ty)),
                }
            }
            // The declaration has a payload and this answer cannot lower it.
            // Naming the variant without it would spell "no payload" and "not
            // read" the same way, and the construction syntax is exactly the
            // half that is missing.
            (Some(_), None) => VariantShape {
                name,
                payload: None,
                payload_unread: Some(why_unread.to_string()),
                construct: None,
            },
        }
    }

    /// One variant of a union the compiler carries, rendered by the same
    /// `display_ty` a declared variant goes through.
    fn builtin(v: &glyph_typechecker::BuiltinVariant) -> Self {
        let name = v.name.to_string();
        let ty = Ty::Union {
            variants: vec![glyph_typechecker::UnionVariant {
                name: glyph_ast::Ident::from(v.name),
                payload: v.payload.clone(),
            }],
        };
        VariantShape {
            payload: v.payload.as_ref().map(display_ty),
            payload_unread: None,
            construct: Some(display_ty(&ty)),
            name,
        }
    }

    fn value(&self) -> Value {
        json!({
            "name": self.name,
            "payload": self.payload,
            "payload_absent": match (&self.payload, &self.payload_unread) {
                (Some(_), _) => Value::Null,
                (None, Some(why)) => json!(why),
                (None, None) => json!(format!("`{}` is declared with no payload.", self.name)),
            },
            "construct": self.construct,
            "construct_absent": match &self.construct {
                Some(_) => Value::Null,
                None => json!(self.payload_unread.clone().unwrap_or_default()),
            },
        })
    }
}

/// What the declaration behind a type end turns out to be.
enum UnionShape {
    /// A tagged union, and these are its variants in declaration order.
    Variants(Vec<VariantShape>),
    /// A declaration that is not a tagged union, so the match-coverage
    /// relation does not reach it and the question does not apply. The string
    /// names what it is instead.
    NotAUnion(&'static str),
    /// A type end whose variants this answer cannot read, and why.
    Unread(String),
}

/// The variants of the type one call is about, read from the declaration.
///
/// Read from the declaration rather than gathered from the relation. The
/// relation holds the variants sites name, and a variant no site has ever
/// named is exactly the one somebody is most likely to be adding beside. The
/// declaring file is already parsed by the time this runs, so the parse is a
/// memo hit.
fn union_shape(
    db: &CompilerDb,
    decls: &DeclIndex,
    files: &BTreeMap<PathBuf, ProjectFile>,
    end: &CoverageTypeRef,
) -> UnionShape {
    let (module, name) = match end {
        CoverageTypeRef::Decl(key) => match decls.module_path(key.module()) {
            Some(module) => (module, key.name()),
            // Only reachable for a key from another interner, which this
            // index cannot produce; see `render_key`.
            None => {
                return UnionShape::Unread(
                    "the declaration's module is not one this project keys".to_string(),
                )
            }
        },
        // A union the compiler carries. Its variants come from the same table
        // the checker counts exhaustiveness against, so this answer and the
        // E0200 beside it cannot disagree (G231).
        CoverageTypeRef::Builtin {
            module,
            declared,
            name,
        } => {
            return match glyph_typechecker::builtin_union(module, declared) {
                Some(union) => UnionShape::Variants(
                    union.variants.iter().map(VariantShape::builtin).collect(),
                ),
                // Only reachable if the key and the table disagree, which is a
                // compiler bug rather than something about this project.
                None => UnionShape::Unread(format!(
                    "`{name}` is keyed as `{module}::{declared}` and the compiler holds no \
                     variant table under that identity"
                )),
            }
        }
        CoverageTypeRef::Unkeyed { module, name } => {
            return UnionShape::Unread(format!(
                "no file of this project declares `{name}` under module `{module}`"
            ))
        }
    };
    let Some(file) = files.values().find(|f| f.module_path == module) else {
        return UnionShape::Unread(format!(
            "module `{module}` is not a file this project holds"
        ));
    };
    let parsed = glyph_db::parse_module(db, file.file);
    let Some(parsed) = parsed.module() else {
        return UnionShape::Unread(format!("module `{module}` does not parse"));
    };
    let decl = parsed.items.iter().find_map(|d| match d {
        glyph_ast::Decl::Type(t) if t.name.as_ref() == name => Some(t),
        _ => None,
    });
    let Some(decl) = decl else {
        return UnionShape::Unread(format!("module `{module}` declares no type `{name}`"));
    };
    match &decl.body {
        glyph_ast::TypeExpr::Union { variants, .. } => {
            // The payload is lowered by the same `Lowerer` the `decl_ty` query
            // is built on, so what the answer prints for a variant is the
            // compiler's rendering of the declaration rather than a second
            // reading of the source. The names survive a module whose symbols
            // do not collect; the payloads say so rather than going quiet.
            let resolved = glyph_db::resolve(db, file.file);
            let lowerer = resolved
                .resolved()
                .map(|rm| Lowerer::new(rm, db.prelude()));
            let why = format!(
                "module `{module}` does not resolve, so the payload of this variant was \
                 never lowered and the syntax that constructs it is not known here"
            );
            UnionShape::Variants(
                variants
                    .iter()
                    .map(|v| VariantShape::read(v, lowerer.as_ref(), &why))
                    .collect(),
            )
        }
        glyph_ast::TypeExpr::Record { .. } => UnionShape::NotAUnion("a record"),
        glyph_ast::TypeExpr::Fn { .. } => UnionShape::NotAUnion("a function type"),
        // Its members are values rather than named constructors, and the
        // exhaustiveness checkers count tags, so no match site is ever filed
        // over one of these either.
        glyph_ast::TypeExpr::StringLiteralUnion { .. } => {
            UnionShape::NotAUnion("a union of string literals")
        }
        // An alias, a generic application, `extern_ts`, or `typeof`. Whatever
        // variants the type has belong to the declaration this one names, and
        // chasing that here would be a second resolution running beside the
        // one the checker already did.
        _ => UnionShape::Unread(format!(
            "`{name}` is declared as another type rather than as a variant list, so its \
             variants belong to whatever that names"
        )),
    }
}

/// The type end as an answer names it, with the union's own variants.
///
/// `variants` is a list, or an explicit `null` beside the reason it could not
/// be read. Leaving the field out for a type whose declaration this answer
/// cannot reach would spell "has no variants" and "not read" the same way,
/// which is the confusion an empty site list used to carry.
fn type_block(
    decls: &DeclIndex,
    end: &CoverageTypeRef,
    shape: &UnionShape,
    origin: Option<&Origin>,
) -> Value {
    let mut out = type_end_value(decls, end);
    let (wire, absent) = Origin::pair(origin);
    out["origin"] = wire;
    out["origin_absent"] = absent;
    out["origin_detail"] = json!(origin.map(Origin::detail));
    match shape {
        UnionShape::Variants(variants) => {
            out["variants"] = Value::Array(variants.iter().map(VariantShape::value).collect())
        }
        UnionShape::Unread(why) => {
            out["variants"] = Value::Null;
            out["variants_unavailable"] = json!(why);
        }
        // Refused before this runs.
        UnionShape::NotAUnion(_) => {}
    }
    out
}

/// What one site does once the proposed variant exists, read off the site's
/// own edges rather than off its summary state.
///
/// One function behind both surfaces. `glyph_variants` and `glyph_impact` ask
/// the same question about the same site, and two answers to one question is
/// the failure this release line exists to remove.
fn consequence(d: &CoverageSiteRef) -> &'static str {
    add_variant_verdict(d).0.wire()
}

/// The same question for a site that reaches the type through a payload.
fn nested_consequence(d: &CoverageSiteRef) -> &'static str {
    nested_add_variant_verdict(d).0.wire()
}

/// The buckets a change answer splits its sites into, each with the prose one
/// line of the summary reads as: `(bucket, one site, several sites)`.
///
/// The count and the sentence live in one table because they are one fact. A
/// renderer kept beside the bucket list is a renderer that eventually reports
/// a count under the wrong sentence.
const CONSEQUENCE_BUCKETS: &[(&str, &str, &str)] = &[
    (
        "WILL_FAIL",
        "will fail compilation",
        "will fail compilation",
    ),
    (
        "ABSORBS",
        "contains a catch-all and will silently absorb it",
        "contain a catch-all and will silently absorb it",
    ),
    (
        "UNDETERMINED",
        "the compiler cannot decide either way",
        "the compiler cannot decide either way",
    ),
];

/// The same, for the lookup form, where a site has a state rather than a
/// consequence because no change was proposed to have one about.
const STATE_BUCKETS: &[(&str, &str, &str)] = &[
    ("exhaustive", "names every variant", "name every variant"),
    (
        "has_catch_all",
        "contains a catch-all",
        "contain a catch-all",
    ),
    (
        "declined",
        "the checker declined: an arm it does not model, or a variant no arm names",
        "the checker declined: an arm it does not model, or a variant no arm names",
    ),
    (
        "scrutinee_unresolved",
        "has a scrutinee whose type never resolved",
        "have a scrutinee whose type never resolved",
    ),
];

/// The arithmetic a caller would otherwise do over the site list, and, beside
/// it, everything that arithmetic does not cover.
///
/// The counts are read back off the rendered sites rather than recomputed from
/// the relation. That is what makes the summary checkable: it is arithmetic
/// over exactly the objects this answer carries, so it cannot come to a
/// different figure than a reader counting the list by hand.
///
/// **Every total states what it could not count.** A number reads as
/// authoritative in a way a list does not, so a total that quietly dropped the
/// sites this project could not key, the sites that reach the type through a
/// payload, or a file the sweep never opened would be a partial list wearing a
/// figure that says it is complete. `not_counted` is therefore always present,
/// explicitly empty when nothing was left out: an absent field spells "nothing
/// was excluded" and "exclusions were never worked out" the same way, which is
/// the ambiguity an empty site list used to carry.
///
/// The exclusions are in the same object as the totals and in `lines` as well,
/// because a caller who prints the three lines and acts on them must not have
/// to go looking for the caveat.
fn variant_summary(
    sites: &[Value],
    nested: &[Value],
    unkeyed: &[Value],
    unindexed: &[Value],
    proposed: Option<&str>,
    type_name: &str,
) -> Value {
    // Which question the breakdown is over. With a proposed variant the sites
    // carry what an edit does to them, without one they carry what they are
    // today, and the two are different columns rather than two names for one.
    let (field, buckets, group) = match proposed {
        Some(_) => ("consequence", CONSEQUENCE_BUCKETS, "consequences"),
        None => ("state", STATE_BUCKETS, "states"),
    };

    // `(count, the rest of the line)`. The count leads every line so they read
    // as a column once padded.
    let mut rows: Vec<(usize, String)> = Vec::new();
    let files: BTreeSet<&str> = sites
        .iter()
        .filter_map(|s| s.get("path").and_then(Value::as_str))
        .collect();
    rows.push((
        sites.len(),
        format!(
            "match {} across {} {}",
            plural(sites.len(), "site", "sites"),
            files.len(),
            plural(files.len(), "file", "files"),
        ),
    ));

    let mut counts = serde_json::Map::new();
    let mut bucketed = 0usize;
    for (bucket, one, many) in buckets {
        let n = sites
            .iter()
            .filter(|s| s.get(field).and_then(Value::as_str) == Some(*bucket))
            .count();
        bucketed += n;
        // Every bucket is stated, zero included, because a bucket the answer
        // omits and a bucket that came back empty are not the same claim. Only
        // a bucket with sites in it gets a line, since "0 will fail
        // compilation" is noise in prose and a fact in the object.
        counts.insert(bucket.to_string(), json!(n));
        if n > 0 {
            rows.push((n, plural(n, one, many).to_string()));
        }
    }

    let mut not_counted: Vec<Value> = Vec::new();

    // A site the breakdown has no bucket for. Unreachable as the tables stand,
    // and recorded rather than assumed away: this is the one arithmetic error
    // the summary could make on its own, and it would make the buckets read as
    // a partition of the total when they were short of it.
    if bucketed < sites.len() {
        let n = sites.len() - bucketed;
        not_counted.push(json!({
            "what": "unbucketed",
            "sites": n,
            "why": format!(
                "these sites carry a `{field}` this summary has no bucket for, so the \
                 breakdown is short of the site total by that many."
            ),
        }));
        rows.push((
            n,
            format!(
                "counted {} fall in no bucket above",
                plural(n, "site", "sites")
            ),
        ));
    }

    // Counted in the site total, absent from the file total: the relation
    // files these under a module the project's file list no longer holds, so
    // there is no path to attribute them to.
    let unlocated = sites
        .iter()
        .filter(|s| s.get("path").map(Value::is_null).unwrap_or(true))
        .count();
    if unlocated > 0 {
        not_counted.push(json!({
            "what": "unlocated",
            "sites": unlocated,
            "why": "the relation files these sites under a module the project's file list \
                    no longer holds, so they are in the site total and the file total \
                    cannot include them.",
        }));
        rows.push((
            unlocated,
            format!(
                "counted {} {} in no file this project's list holds, so the file count leaves {} out",
                plural(unlocated, "site", "sites"),
                plural(unlocated, "sits", "sit"),
                plural(unlocated, "it", "them"),
            ),
        ));
    }

    if !nested.is_empty() {
        not_counted.push(json!({
            "what": "nested",
            "sites": nested.len(),
            "why": format!(
                "these sites match on another type and name a variant of `{type_name}` \
                 through a payload, so they are counted on their own under `nested` \
                 rather than folded into a total over this type's own scrutinees. They \
                 break the same way when a variant is added, so read both."
            ),
        }));
        rows.push((
            nested.len(),
            format!(
                "further {} {} `{type_name}` through a payload, counted separately under `nested`",
                plural(nested.len(), "site", "sites"),
                plural(nested.len(), "reaches", "reach"),
            ),
        ));
    }

    if !unkeyed.is_empty() {
        not_counted.push(json!({
            "what": "unkeyed",
            "sites": unkeyed.len(),
            "why": format!(
                "this project never joined these sites to `{type_name}`: each matches on a \
                 same-named type whose module names nothing this project holds. One of them \
                 may well be over the type that was asked about, so folding them into the \
                 total would claim an edge that was never made and dropping them from it \
                 without a word would make the total read as complete."
            ),
        }));
        rows.push((
            unkeyed.len(),
            format!(
                "further {} this project could not key to `{type_name}`, in no count above, listed under `unkeyed`",
                plural(unkeyed.len(), "site", "sites"),
            ),
        ));
    }

    if !unindexed.is_empty() {
        not_counted.push(json!({
            "what": "unindexed",
            // Not zero. How many sites an unread file holds is not a number
            // this answer has, and writing one would be the manufactured
            // figure the whole rule is about.
            "sites": Value::Null,
            "files": unindexed.len(),
            "why": "the coverage sweep read no site in these files, so how many they hold \
                    is unknown and no count above includes them. They are named one by one \
                    under `unindexed`.",
        }));
        rows.push((
            unindexed.len(),
            format!(
                "project {} {} never read, so any match site in {} is in no count above",
                plural(unindexed.len(), "file", "files"),
                plural(unindexed.len(), "was", "were"),
                plural(unindexed.len(), "it", "them"),
            ),
        ));
    }

    let width = rows
        .iter()
        .map(|(n, _)| n.to_string().len())
        .max()
        .unwrap_or(1);
    let lines: Vec<String> = rows
        .iter()
        .map(|(n, text)| format!("{n:>width$} {text}"))
        .collect();

    let mut out = serde_json::Map::new();
    out.insert("sites".to_string(), json!(sites.len()));
    out.insert("files".to_string(), json!(files.len()));
    out.insert(group.to_string(), Value::Object(counts));
    out.insert("not_counted".to_string(), json!(not_counted));
    out.insert("lines".to_string(), json!(lines));
    Value::Object(out)
}

/// One of two words, by count.
///
/// Written as a pair rather than as a suffix because half the pairs here are
/// not plural-by-`s`: `was`/`were`, `sits`/`sit`, `it`/`them`.
fn plural<'a>(n: usize, one: &'a str, many: &'a str) -> &'a str {
    if n == 1 {
        one
    } else {
        many
    }
}

/// The required `name` argument: the type one call is asking about.
///
/// A malformed one is a malformed call, for the reason `read_address` gives:
/// answering something adjacent to what was asked is how a typo becomes a
/// confident answer about a different type.
fn type_name_arg(args: &Value) -> Result<String, String> {
    match args.get("name") {
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(s.clone()),
        Some(Value::String(_)) => Err("`name` is empty".to_string()),
        None | Some(Value::Null) => {
            Err("missing `name`: the type to report match sites over".to_string())
        }
        Some(other) => Err(format!("`name` must be a string, got `{other}`")),
    }
}

/// The error for a file that cannot be analysed far enough to resolve a name.
///
/// An empty list is not available here the way it is for a stale position:
/// the caller named a type, and `[]` would read as "nothing matches on it"
/// when the truth is that we could not look.
fn unreadable(name: &str, this_module: &str, why: &str) -> String {
    format!(
        "cannot look up `{name}` in module `{this_module}`: {why}. \
         Run glyph_diagnostics on the file."
    )
}

/// Refuse a `name` the queried file says is not a type.
///
/// Every top-level declaration has a key, a function's included, so asking
/// about `run` would find no site over it and answer `sites: []`. That reads
/// as "nothing matches on this type", which is a wrong answer rather than a
/// missing one. The kind is in the file's own table, so the call fails saying
/// what the name actually is.
///
/// A variant is the case worth a real message: `Up` is not `Command`, and the
/// union it belongs to is one hop away in the same file.
fn refuse_non_type(
    module: &glyph_ast::Module,
    resolved: &ResolvedModule,
    name: &str,
) -> Result<(), String> {
    let Some(id) = resolved.symbols.lookup(name) else {
        return Ok(());
    };
    let Some(sym) = resolved.symbols.table.get(id) else {
        return Ok(());
    };
    let what = match &sym.kind {
        // A type, an imported binding (whose kind lives in the module that
        // declares it, not here), or a prelude name such as `Result`.
        SymbolKind::Type { .. } | SymbolKind::ImportNamed { .. } | SymbolKind::Prelude { .. } => {
            return Ok(())
        }
        SymbolKind::Function { .. } => "a function",
        SymbolKind::Const { .. } => "a constant",
        SymbolKind::Component { .. } => "a component",
        SymbolKind::ImportNamespace { .. }
        | SymbolKind::ImportAlias { .. }
        | SymbolKind::ImportDefault { .. } => "an imported module binding",
        SymbolKind::Variant { decl_idx } => {
            let union = match module.items.get(*decl_idx as usize) {
                Some(glyph_ast::Decl::Type(t)) => Some(t.name.to_string()),
                _ => None,
            };
            return Err(match union {
                Some(union) => format!(
                    "`{name}` is a variant of `{union}`, not a type. Ask about `{union}`: \
                     this tool reports the sites that match on a union, and `{name}` is one \
                     of that union's arms."
                ),
                None => format!("`{name}` is a union variant, not a type."),
            });
        }
    };
    Err(format!(
        "`{name}` is {what}, not a type. glyph_variants reports the match sites over a \
         tagged union, so it needs the union's name."
    ))
}

/// Which type end one call is asking about.
enum WantedType {
    /// The name resolved to a module this project keys, so only a declaration
    /// under that exact module can be it.
    Declared { module: String, name: String },
    /// The name resolved to a module this project does not have, which is what
    /// `import std/result { Result }` looks like from the consumer's side. No
    /// declaration of this project is under that module, so only a named
    /// non-declaration answers.
    Foreign { module: String, name: String },
    /// The file's namespace does not hold the name: a prelude union with no
    /// import (`Result`), the dotted spelling of a stdlib one
    /// (`fs.ErrorKind`), or a name that is simply not there. Matched on the
    /// name alone, and two matches is an error rather than a pick.
    Bare { name: String },
}

/// Turn the address into the type end to look for.
fn wanted_type(decls: &DeclIndex, target: Option<SymbolTarget>, name: &str) -> WantedType {
    match target {
        Some(SymbolTarget::Global { module, name }) => match decls.module_id(&module) {
            Some(_) => WantedType::Declared { module, name },
            None => WantedType::Foreign { module, name },
        },
        // `named_target` never answers `Local`: a `let` has no entry in the
        // module's top-level table. `None` is a prelude entry, a namespace
        // import, or a name the module does not hold.
        Some(SymbolTarget::Local) | None => WantedType::Bare {
            name: name.to_string(),
        },
    }
}

/// Whether one of the relation's type ends is the one being asked about.
fn end_matches(decls: &DeclIndex, end: &CoverageTypeRef, want: &WantedType) -> bool {
    match want {
        WantedType::Declared { module, name } => match end {
            CoverageTypeRef::Decl(key) => {
                key.name() == name && decls.module_path(key.module()) == Some(module.as_str())
            }
            // The project keys the module and not this name under it, which is
            // what an import of a name its module does not declare looks like.
            CoverageTypeRef::Unkeyed { module: m, name: n } => m == module && n == name,
            // A builtin is keyed under a stdlib module, and a stdlib module
            // is never one this project's declaration index holds.
            CoverageTypeRef::Builtin { .. } => false,
        },
        WantedType::Foreign { module, name } => match end {
            // The project has no such module, so it holds no key under one.
            CoverageTypeRef::Decl(_) => false,
            CoverageTypeRef::Unkeyed { module: m, name: n } => m == module && n == name,
            // `import std/result { Result }`: the address the consumer wrote is
            // the identity the builtin is keyed under, so this compares both
            // halves rather than the bare name. A `Result` imported from some
            // other module is a different declaration and no longer matches.
            CoverageTypeRef::Builtin {
                module: m,
                declared: d,
                ..
            } => m == module && d == name,
        },
        WantedType::Bare { name } => match end {
            CoverageTypeRef::Decl(key) => key.name() == name,
            CoverageTypeRef::Unkeyed { name: n, .. }
            | CoverageTypeRef::Builtin { name: n, .. } => n == name,
        },
    }
}

/// The type end for a call the relation holds no site for.
///
/// No site is a real answer for a declaration nothing matches on yet, and it
/// still has to say which type it is about, so the end is derived from the
/// address rather than found among the sites.
fn derive_type_end(
    decls: &DeclIndex,
    want: &WantedType,
    this_module: &str,
    resolved: &ResolvedModule,
    prelude: &Prelude,
) -> Result<CoverageTypeRef, String> {
    match want {
        WantedType::Declared { module, name } => Ok(match decls.key_of(module, name) {
            Some(key) => CoverageTypeRef::Decl(key),
            None => CoverageTypeRef::Unkeyed {
                module: module.clone(),
                name: name.clone(),
            },
        }),
        WantedType::Foreign { module, name } => Ok(CoverageTypeRef::Unkeyed {
            module: module.clone(),
            name: name.clone(),
        }),
        // The prelude and not the module's table: a module's `by_name` holds
        // only what the file itself declares and imports, so `Option` is
        // absent from it in a file that uses `Option` throughout. Asking the
        // wrong table here reported a name every Glyph file can use as a name
        // the module does not have.
        WantedType::Bare { name } => match prelude.lookup(name) {
            // A prelude name with no site: `Option` in a project that only
            // ever reaches it through a payload. It is keyed by the stdlib
            // module that declares it (G231), and the honest answer is that
            // nothing matches on it directly, which is not the same as not
            // existing.
            Some(_) => match builtin_end_for_prelude_name(name) {
                Some(end) => Ok(end),
                // A prelude variant (`Ok`), or a prelude name no stdlib
                // module declares (`Array`, `Record`, `Schema`,
                // `Component`, `Issue`, a primitive). Neither is a union
                // with a variant table, and saying so is a different answer
                // from an empty site list, which would claim a union exists
                // and nothing matches on it.
                None => Err(refuse_prelude_non_union(name)),
            },
            // Neither a prelude name, nor one the file declares or imports,
            // nor a type any site in the project matches on. An empty answer
            // would read as "this type has no match site", so the call fails
            // the way a renamed symbol does.
            None => Err(not_declared(name, this_module, resolved)),
        },
    }
}

/// The type end for a prelude name, when the name is one a stdlib module
/// declares.
///
/// `None` for the residue the prelude carries and no stdlib module declares
/// (`Array`, `Record`, `Schema`, `Component`, `Issue`, `par`, `print`,
/// `assert`, `infer_output`, the primitives). There is no module to key those
/// under, and one invented for them would name a module the compiler does not
/// have.
fn builtin_end_for_prelude_name(name: &str) -> Option<CoverageTypeRef> {
    let module = glyph_resolver::prelude_declaring_module(name)?;
    // The union itself and not the union a variant belongs to. `Ok` is a
    // variant, and this tool reports the sites that match on a union, so it is
    // refused by name the way a project's own variant is.
    let union = glyph_typechecker::builtin_union(module, name)?;
    Some(CoverageTypeRef::Builtin {
        module: union.module.to_string(),
        declared: union.name.to_string(),
        name: union.display.to_string(),
    })
}

/// The refusal for a prelude name that is not a union of its own.
///
/// `Ok` is a variant of `std/result::Result`, the same way a project variant is
/// a variant of the union that declares it, and this tool reports the sites
/// that match on a union. `refuse_non_type` says exactly that for a variant the
/// file declares; a prelude variant reaches this instead, because the symbol
/// table calls it a prelude entry rather than a variant.
fn refuse_prelude_non_union(name: &str) -> String {
    if let Some(module) = glyph_resolver::prelude_declaring_module(name) {
        if let Some(union) = glyph_typechecker::builtin_union_of_variant(module, name) {
            return format!(
                "`{name}` is a variant of `{}`, not a type. Ask about `{}`: this tool reports \
                 the sites that match on a union, and `{name}` is one of that union's arms.",
                union.display, union.display,
            );
        }
    }
    format!(
        "`{name}` is a prelude name the compiler carries and no stdlib module declares, so it \
         has no `module::name` identity and no variant table. The prelude names that do have \
         one are re-exports of a stdlib module: `Result`, `Ok` and `Err` from `std/result`, \
         `Option`, `Some` and `None` from `std/option`, `Nullable` from `std/nullable`."
    )
}

/// Whether a type end is one this project could not key, under the name being
/// asked about.
fn unkeyed_namesake(end: &CoverageTypeRef, name: &str) -> bool {
    matches!(end, CoverageTypeRef::Unkeyed { name: n, .. } if n == name)
}

/// The same question `unkeyed_namesake` answers, one level down: whether a
/// coverage edge's own union (still the checker's raw `CoverageTypeName`,
/// unminted) is a namesake of the type being asked about that this project's
/// `DeclIndex` cannot key.
///
/// `edge_is` alone is not enough here. It compares a `Declared` union against
/// `end` by asking whether `decls` maps the *union's* module string to the
/// *same declaration key* `end` names, and a G172 module-line/path mismatch
/// means it never does: the union's module is the file's own `module` line,
/// `end` (when derived, rather than found among the relation's own type ends)
/// is keyed from the path-derived module `decls` actually holds the
/// declaration under, and those two strings disagree by construction. Without
/// this, a payload mention or gap that reaches such a type is `edge_is`-false
/// against every candidate `end` and is dropped from `nested` entirely, the
/// same silent omission `unkeyed_namesake` exists to prevent for a direct
/// site. Matched by name alone, same as `unkeyed_namesake`: an edge this
/// project cannot key has no module key left to compare by.
fn edge_is_unkeyed_namesake(decls: &DeclIndex, union: &CoverageTypeName, name: &str) -> bool {
    match union {
        CoverageTypeName::Declared { module, name: n } => {
            n == name && decls.key_of(module, name).is_none()
        }
        CoverageTypeName::Builtin { .. } => false,
    }
}

/// The type end as an answer names it.
///
/// Three shapes because the relation has three, and a consumer acts on the
/// difference: only the first has a declaration to go to.
fn type_end_value(decls: &DeclIndex, end: &CoverageTypeRef) -> Value {
    match end {
        CoverageTypeRef::Decl(key) => json!({
            "kind": "declaration",
            "module": decls.module_path(key.module()),
            "name": key.name(),
            "declaration": render_key(decls, key),
        }),
        // A union the compiler carries, keyed by the stdlib module that
        // declares it (G231). `kind` stays `builtin` because it still answers
        // the question an agent asks next, which is whether this project can
        // add a variant to it.
        CoverageTypeRef::Builtin {
            module,
            declared,
            name,
        } => json!({
            "kind": "builtin",
            "module": module,
            "name": name,
            "declaration": format!("{module}::{declared}"),
        }),
        CoverageTypeRef::Unkeyed { module, name } => json!({
            "kind": "unkeyed",
            "module": module,
            "name": name,
            "declaration": Value::Null,
        }),
    }
}

/// What the type an answer is about is, as a node.
///
/// The three ends the relation carries do not map onto the three origins one
/// for one, which is the point of asking rather than reading the end's `kind`.
/// A `Decl` end is a declaration this project keys, and it is `extern` rather
/// than `glyph` when what it keys is an `extern_ts` escape. An `Unkeyed` end is
/// a module string the project could not key, which is `opaque-ts` when a
/// declaration file asserts that module and no origin at all when nothing
/// does. A `Builtin` end is the compiler's own: `Option` and `Result` have a
/// variant table the resolver carries, so the compiler can see inside them.
fn type_origin(project: &Project, root: &Path, end: &CoverageTypeRef) -> Option<Origin> {
    match end {
        CoverageTypeRef::Decl(_) | CoverageTypeRef::Unkeyed { .. } => {
            let (module, name) = match end {
                CoverageTypeRef::Decl(key) => {
                    let cov = project_match_coverage(&project.db, project.db.project_files_input());
                    let decls = cov.decls();
                    // A key whose module the index cannot name is a key minted
                    // by a different index, which names the wrong module rather
                    // than nothing. There is no node to classify, so there is
                    // no origin.
                    (decls.module_path(key.module())?.to_string(), key.name().to_string())
                }
                CoverageTypeRef::Unkeyed { module, name } => (module.clone(), name.clone()),
                CoverageTypeRef::Builtin { .. } => unreachable!(),
            };
            symbol_origin(project, root, &module, &name)
        }
        CoverageTypeRef::Builtin {
            module,
            declared,
            name,
        } => Some(Origin::Glyph(format!(
            "`{name}` is declared by `{module}`, a stdlib module the compiler carries rather \
             than a file of this project: the resolver registers `{declared}` as one of its \
             exports, the compiler holds its variant table, and the emitter writes the \
             import for it"
        ))),
    }
}

/// A type end as one line of prose.
fn render_type_end(decls: &DeclIndex, end: &CoverageTypeRef) -> String {
    match end {
        CoverageTypeRef::Decl(key) => render_key(decls, key),
        CoverageTypeRef::Builtin {
            module, declared, ..
        } => format!("{module}::{declared}"),
        CoverageTypeRef::Unkeyed { module, name } => format!("{module}::{name}"),
    }
}

/// A declaration key as `module::name`, which is the identity the rest of the
/// graph names a declaration by.
///
/// Rendered through the index that minted the key and never through another
/// one. A `ModuleId` is an interner index: an in-range id from a different
/// interner names the wrong module rather than answering nothing.
fn render_key(decls: &DeclIndex, key: &DeclKey) -> String {
    match decls.module_path(key.module()) {
        Some(module) => format!("{module}::{}", key.name()),
        // Only reachable for a key from another interner, which cannot happen
        // here: this index is the one the relation minted its keys from.
        None => key.name().to_string(),
    }
}

/// What the checker concluded about a site, as the answer spells it.
fn state_str(state: CoverageState) -> &'static str {
    match state {
        CoverageState::Exhaustive => "exhaustive",
        CoverageState::HasCatchAll => "has_catch_all",
        CoverageState::Declined => "declined",
        CoverageState::ScrutineeUnresolved => "scrutinee_unresolved",
    }
}

/// One project file, as rendering a site in it needs it.
struct FileRender {
    path: PathBuf,
    file: SourceFile,
    /// The file's top-level declarations with their spans, which is how a site
    /// finds the declaration it sits in.
    outline: Vec<OutlineSymbol>,
    index: LineIndex,
}

/// Where one site is, in the terms the answer carries it.
struct SiteWhere {
    path: PathBuf,
    line: u32,
    scrutinee: String,
    declaration: Option<DeclKey>,
}

/// Turns the relation's sites into answers.
///
/// The per-file work (parsing out an outline, indexing lines) is cached across
/// the sites of one call, because several sites in one file is the common
/// shape and the parse is a memo hit rather than a re-parse either way.
struct SiteRender<'a> {
    db: &'a CompilerDb,
    root: &'a Path,
    decls: &'a DeclIndex,
    /// The project's members by the module key the relation files sites under.
    by_module: BTreeMap<&'a str, (&'a Path, SourceFile)>,
    files: BTreeMap<String, FileRender>,
}

impl SiteRender<'_> {
    /// One site as the answer carries it.
    ///
    /// No site index appears anywhere in here. The index that routed the
    /// checkers' writes is a cursor inside one computation, it is never
    /// compared across revisions, and publishing one would be handing back an
    /// identity the next edit silently repoints.
    fn value(&mut self, site: &ProjectCoverageSite) -> Value {
        let d = &site.site;
        let mut out = self.descriptor(site);
        out.insert("arms".to_string(), arms_value(d));
        for (field, value) in [
            ("missing", missing_value(d)),
            ("declined", declined_value(d)),
            ("catch_all", catch_all_value(d)),
            ("payload_unions", payload_unions_value(d)),
        ] {
            if let Some(value) = value {
                out.insert(field.to_string(), value);
            }
        }
        Value::Object(out)
    }

    /// One site that names a variant of `end` through a payload, or `None`
    /// when it names none.
    ///
    /// The arms here carry their depth, because a depth is what makes them not
    /// this site's own accounting: the site was counted against its scrutinee's
    /// variant set, and these arms reach a level below that.
    fn nested_value(&mut self, site: &ProjectCoverageSite, end: &CoverageTypeRef, name: &str) -> Option<Value> {
        let decls = self.decls;
        let d = &site.site;
        // `edge_is` alone misses a mention or gap whose union is a G172
        // namesake of `end`: the union's module string is the file's own
        // `module` line, and when `end` was derived (rather than found among
        // the relation's own type ends) it is keyed from the path-derived
        // module `decls` actually holds the declaration under, so the two
        // never compare equal. `edge_is_unkeyed_namesake` is the same
        // name-only fallback `unkeyed_namesake` already uses for a direct
        // site, one level down, so the payload site is reported rather than
        // silently dropped.
        let arms: Vec<Value> = d
            .mentions
            .iter()
            .filter(|m| {
                m.depth > 0
                    && (edge_is(decls, &m.union, end)
                        || edge_is_unkeyed_namesake(decls, &m.union, name))
            })
            .map(|m| json!({ "arm": m.arm, "depth": m.depth, "variant": m.variant }))
            .collect();
        let missing: Vec<&String> = d
            .gaps
            .iter()
            .filter(|g| {
                g.depth > 0
                    && (edge_is(decls, &g.union, end)
                        || edge_is_unkeyed_namesake(decls, &g.union, name))
            })
            .flat_map(|g| g.missing.iter())
            .collect();
        if arms.is_empty() && missing.is_empty() {
            return None;
        }
        let scrutinee_type = type_end_value(decls, &site.scrutinee_type);
        let mut out = self.descriptor(site);
        // What the site itself matches on, which is not the type that was
        // asked about. Without it the entry reads as a site over this type.
        out.insert("type".to_string(), scrutinee_type);
        out.insert("arms".to_string(), json!(arms));
        if !missing.is_empty() {
            out.insert("missing".to_string(), json!(missing));
        }
        Some(Value::Object(out))
    }

    /// Where a site is and what the checker concluded about it: the half of
    /// the descriptor that is the same whichever list the site is in.
    fn descriptor(&mut self, site: &ProjectCoverageSite) -> serde_json::Map<String, Value> {
        let d = &site.site;
        let mut out = serde_json::Map::new();
        // On the entry as well as on the envelope, so an entry lifted out of
        // the answer still says which relation put it there. The unkeyed list
        // overwrites it, because a site the project never joined to the type
        // stands in no relation at all.
        out.insert(
            "relation".to_string(),
            json!(Relation::MatchSites.wire()),
        );
        out.insert("module".to_string(), json!(d.module));
        match self.locate(&d.module, d.scrutinee_span.start, d.scrutinee_span.end) {
            Some(w) => {
                out.insert(
                    "path".to_string(),
                    json!(display_path(self.root, &w.path)),
                );
                out.insert("line".to_string(), json!(w.line));
                out.insert("scrutinee".to_string(), json!(w.scrutinee));
                let decl = w.declaration.as_ref().map(|key| key.name().to_string());
                out.insert(
                    "declaration".to_string(),
                    match &w.declaration {
                        Some(key) => json!(render_key(self.decls, key)),
                        None => Value::Null,
                    },
                );
                let origin = decl
                    .as_deref()
                    .and_then(|decl| self.declaration_origin(&d.module, decl));
                let (wire, absent) = match &w.declaration {
                    Some(_) => Origin::pair(origin.as_ref()),
                    // No node, so nothing to have an origin. `declaration` is
                    // already null and says so.
                    None => (Value::Null, Value::Null),
                };
                out.insert("origin".to_string(), wire);
                out.insert("origin_absent".to_string(), absent);
            }
            // The relation files the site under a module the project's file
            // list no longer holds. Name it rather than drop it: the site is
            // real, and absence here means no relation exists.
            None => {
                for field in ["path", "line", "scrutinee", "declaration", "origin"] {
                    out.insert(field.to_string(), Value::Null);
                }
                out.insert("origin_absent".to_string(), Value::Null);
            }
        }
        out.insert("state".to_string(), json!(state_str(d.state)));
        out
    }

    /// What the declaration a site sits in is, as a node.
    ///
    /// A `match` expression sits inside a `fn` or a `component` of a `.glyph`
    /// member, so the answer is `glyph` every time as the language stands. It
    /// is read out of the parse rather than assumed, because an assumption
    /// nothing checks is how a claim survives past the day it stops being
    /// true, and this whole attribute exists to stop exactly that.
    fn declaration_origin(&mut self, module: &str, decl: &str) -> Option<Origin> {
        let db = self.db;
        let (path, file) = self.by_module.get(module).copied()?;
        let parsed = glyph_db::parse_module(db, file);
        let parsed = parsed.module()?;
        let where_ = display_path(self.root, path);
        Some(match extern_ts_escape(parsed, decl) {
            Some(escape) => Origin::Extern(format!(
                "`{module}::{decl}` is declared in {where_}, and {}",
                escape.describe()
            )),
            None => Origin::Glyph(format!(
                "`{module}::{decl}` is declared in {where_}, a Glyph module this project \
                 holds, and the compiler parsed and resolved that declaration"
            )),
        })
    }

    /// Where a site's scrutinee is, and which declaration it sits in.
    fn locate(&mut self, module: &str, start: u32, end: u32) -> Option<SiteWhere> {
        // Copied out before the cache borrow, which is a borrow of `self`.
        let db = self.db;
        let decls = self.decls;
        let f = self.cached(module)?;
        let text = f.file.source_text(db);
        let (line, _character) = f.index.position(text, start as usize);
        Some(SiteWhere {
            path: f.path.clone(),
            line,
            scrutinee: text
                .get(start as usize..end as usize)
                .unwrap_or_default()
                .to_string(),
            // The enclosing top-level declaration, keyed through the index the
            // relation's own keys came from so the two are comparable.
            declaration: f
                .outline
                .iter()
                .find(|s| s.span.0 <= start && start < s.span.1)
                .and_then(|s| decls.key_of(module, &s.name)),
        })
    }

    fn cached(&mut self, module: &str) -> Option<&FileRender> {
        if !self.files.contains_key(module) {
            let (path, file) = *self.by_module.get(module)?;
            // A memo hit: the relation already parsed every project file.
            let parsed = glyph_db::parse_module(self.db, file);
            let outline = parsed.module().map(module_outline).unwrap_or_default();
            let index = LineIndex::new(file.source_text(self.db));
            self.files.insert(
                module.to_string(),
                FileRender {
                    path: path.to_path_buf(),
                    file,
                    outline,
                    index,
                },
            );
        }
        self.files.get(module)
    }
}

/// The arms naming a variant of the site's own scrutinee type, with the
/// ordinal each one sits at.
///
/// Depth 0 only. A deeper mention (`Some` inside `Ok(Some(x))`) names a
/// variant of a payload union, which is a different declaration, and listing
/// it here would report a variant this type does not have.
fn arms_value(d: &CoverageSiteRef) -> Value {
    let arms: Vec<Value> = d
        .mentions
        .iter()
        .filter(|m| m.depth == 0)
        .map(|m| json!({ "arm": m.arm, "variant": m.variant }))
        .collect();
    json!(arms)
}

/// The variants of this type no arm names: the same list E0200 reports.
fn missing_value(d: &CoverageSiteRef) -> Option<Value> {
    let missing: Vec<&String> = d
        .gaps
        .iter()
        .filter(|g| g.depth == 0)
        .flat_map(|g| g.missing.iter())
        .collect();
    if missing.is_empty() {
        None
    } else {
        Some(json!(missing))
    }
}

/// The arms the checker read nothing from, so the list above is not a complete
/// accounting of what this site handles.
fn declined_value(d: &CoverageSiteRef) -> Option<Value> {
    let declined: Vec<Value> = d
        .declines
        .iter()
        .filter(|x| x.depth == 0)
        .map(|x| json!({ "arm": x.arm, "variant": x.variant }))
        .collect();
    if declined.is_empty() {
        None
    } else {
        Some(json!(declined))
    }
}

/// The arms that absorb every value the scrutinee can still take.
fn catch_all_value(d: &CoverageSiteRef) -> Option<Value> {
    let arms: Vec<u16> = d
        .catch_alls
        .iter()
        .filter(|c| c.depth == 0)
        .map(|c| c.arm)
        .collect();
    if arms.is_empty() {
        None
    } else {
        Some(json!(arms))
    }
}

/// Whether a union named inside a coverage edge is the type being asked about.
///
/// A comparison rather than a second minting of the key. `project_match_coverage`
/// mints one key per site from the interner its declaration index owns, and a
/// key minted anywhere else is an in-range index for some other module, so it
/// would answer about the wrong declaration rather than fail. This only ever
/// answers yes or no, and its declared case goes through that same index.
fn edge_is(decls: &DeclIndex, union: &CoverageTypeName, end: &CoverageTypeRef) -> bool {
    match (union, end) {
        (
            CoverageTypeName::Builtin {
                module: am,
                declared: ad,
                ..
            },
            CoverageTypeRef::Builtin {
                module: bm,
                declared: bd,
                ..
            },
        ) => am == bm && ad == bd,
        (CoverageTypeName::Declared { module, name }, CoverageTypeRef::Decl(key)) => {
            key.name() == name && decls.module_path(key.module()) == Some(module.as_str())
        }
        (
            CoverageTypeName::Declared { module: m, name: n },
            CoverageTypeRef::Unkeyed { module, name },
        ) => m == module && n == name,
        _ => false,
    }
}

/// The unions this site's arms reach into through a payload.
///
/// A site's state covers its payload recursions, so it can read short of
/// exhaustive with nothing missing at depth 0. Naming the unions underneath is
/// what makes that answer followable: each is a declaration of its own, and
/// asking this tool about one lists this site under `nested`.
fn payload_unions_value(d: &CoverageSiteRef) -> Option<Value> {
    let mut names: BTreeSet<&str> = BTreeSet::new();
    for m in d.mentions.iter().filter(|m| m.depth > 0) {
        names.insert(union_name(&m.union));
    }
    for g in d.gaps.iter().filter(|g| g.depth > 0) {
        names.insert(union_name(&g.union));
    }
    if names.is_empty() {
        None
    } else {
        Some(json!(names))
    }
}

fn union_name(union: &CoverageTypeName) -> &str {
    match union {
        CoverageTypeName::Declared { name, .. } | CoverageTypeName::Builtin { name, .. } => name,
    }
}

// ============================================================================
// glyph_impact: one entity, one named change, a verdict per site
// ============================================================================

/// What Glyph claims about one site under one named change.
///
/// Closed, and each member is a different statement about the boundary between
/// what the compiler knows and what it does not. That boundary is the thing
/// this answer is for: a caller can act on "I could not decide this" and on "I
/// never modelled this", and it cannot act on either if they arrive as one
/// word.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// The compiler has enough to prove this site stops compiling.
    WillFail,
    /// The compiler can prove the change is absorbed here, silently. The
    /// dangerous one: the site keeps compiling and stops being right.
    Absorbs,
    /// The compiler can prove this site is still correct under this change.
    Safe,
    /// It indexed the relationship, looked at this site, and cannot establish
    /// the consequence. **Reached and undecidable**, which is a fact about
    /// this site.
    Undetermined,
    /// It does not index the semantic class the question needs, so no site of
    /// this shape can ever be decided. **Never askable**, which is a fact
    /// about the model rather than about this site.
    NotIndexed,
    /// A rule of the checker's assignability relation read this pairing and
    /// accepted it. Produced by `glyph_assignable` and by nothing else: the
    /// other tools answer about an edit at a site, where the corresponding
    /// word is `SAFE`, and this one answers about two types.
    Compatible,
}

impl Verdict {
    fn wire(self) -> &'static str {
        match self {
            Verdict::WillFail => "WILL_FAIL",
            Verdict::Absorbs => "ABSORBS",
            Verdict::Safe => "SAFE",
            Verdict::Undetermined => "UNDETERMINED",
            Verdict::NotIndexed => "NOT_INDEXED",
            Verdict::Compatible => "COMPATIBLE",
        }
    }
}

/// The edit an impact answer is about.
///
/// **A consequence is a fact about an edit.** Without one named, no entry can
/// carry `WILL_FAIL`, `ABSORBS` or `SAFE`, because there is nothing for them
/// to be true of, and the answer collapses into the lookup `glyph_references`
/// already gives. So `change` is required and the kinds are closed from the
/// start: a kind nobody has worked out the carrier for is a question this
/// cannot answer, not a gap to fill in with a guess.
enum Change {
    AddVariant { variant: String },
    RemoveVariant { variant: String },
    Rename,
    /// The wire name is `change_arity`; the variant drops the prefix the enum
    /// already carries.
    Arity,
    /// The wire name is `change_signature_type`.
    SignatureType,
    Remove,
    /// The wire name is `change_behavior`: the signature stays and what the
    /// function computes changes. The one kind whose carrier is not empty at
    /// hop 2, since behaviour flows through calls where types do not.
    Behavior,
}

impl Change {
    fn kind(&self) -> &'static str {
        match self {
            Change::AddVariant { .. } => "add_variant",
            Change::RemoveVariant { .. } => "remove_variant",
            Change::Rename => "rename",
            Change::Arity => "change_arity",
            Change::SignatureType => "change_signature_type",
            Change::Remove => "remove",
            Change::Behavior => "change_behavior",
        }
    }

    /// The change as the answer echoes it, so an entry read beside it still
    /// says which edit it is a consequence of.
    fn value(&self) -> Value {
        let mut out = json!({ "kind": self.kind() });
        if let Change::AddVariant { variant } | Change::RemoveVariant { variant } = self {
            out["variant"] = json!(variant);
        }
        out
    }
}

/// The closed set, in the order the schema lists them.
const CHANGE_KINDS: &[&str] = &[
    "add_variant",
    "remove_variant",
    "rename",
    "change_arity",
    "change_signature_type",
    "remove",
    "change_behavior",
];

/// Read the `change` argument.
///
/// Every refusal here is a malformed request rather than a change that turned
/// out to have no consequences, and the two must not arrive looking alike. A
/// key the kind does not take is refused rather than ignored, for the reason
/// the whole tool exists: an argument read and dropped is an answer to a
/// question the caller did not ask.
fn read_change(args: &Value) -> Result<Change, String> {
    let kinds = CHANGE_KINDS.join(", ");
    let change = match args.get("change") {
        None | Some(Value::Null) => {
            return Err(format!(
                "`change` is required. A verdict is a fact about an edit, so without one \
                 named there is nothing for `WILL_FAIL`, `ABSORBS` or `SAFE` to be true \
                 of and every entry would come back a reference. The kinds are closed: \
                 {kinds}."
            ))
        }
        Some(Value::Object(map)) => map,
        Some(other) => {
            return Err(format!(
                "`change` is an object naming the edit, got `{other}`. It takes a `kind` \
                 from {kinds}, and `add_variant` and `remove_variant` take a `variant` \
                 beside it."
            ))
        }
    };
    let kind = match change.get("kind").and_then(|v| v.as_str()) {
        Some(kind) => kind,
        None => {
            return Err(format!(
                "`change.kind` is required and names the edit. The set is closed: {kinds}."
            ))
        }
    };
    if !CHANGE_KINDS.contains(&kind) {
        return Err(format!(
            "`{kind}` is not a change this answers about. The set is closed and holds \
             {kinds}. A kind outside it is a question whose carrier relation nobody has \
             worked out, so answering it would mean guessing which sites it reaches."
        ));
    }
    let takes_variant = matches!(kind, "add_variant" | "remove_variant");
    for key in change.keys() {
        let known = key == "kind" || (takes_variant && key == "variant");
        if !known {
            let takes = if takes_variant {
                "`kind` and `variant`"
            } else {
                "`kind` alone"
            };
            return Err(format!(
                "`change.{key}` is not a field `{kind}` takes; it takes {takes}. Reading \
                 it and dropping it would answer a different question from the one asked. \
                 A `rename` in particular takes no new name: every site naming the old one \
                 stops resolving whatever you rename it to, so the new spelling changes no \
                 verdict here."
            ));
        }
    }
    let variant = || -> Result<String, String> {
        match change.get("variant") {
            Some(Value::String(s)) if is_variant_name(s) => Ok(s.clone()),
            Some(Value::String(s)) => Err(format!(
                "`change.variant` is `{s}`, which cannot be written as a variant name. A \
                 variant is an identifier, so this is a malformed request rather than a \
                 variant that does not exist."
            )),
            None | Some(Value::Null) => Err(format!(
                "`{kind}` needs the variant it is about, as `change.variant`."
            )),
            Some(other) => Err(format!("`change.variant` must be a string, got `{other}`")),
        }
    };
    Ok(match kind {
        "add_variant" => Change::AddVariant { variant: variant()? },
        "remove_variant" => Change::RemoveVariant { variant: variant()? },
        "rename" => Change::Rename,
        "change_arity" => Change::Arity,
        "change_signature_type" => Change::SignatureType,
        "change_behavior" => Change::Behavior,
        _ => Change::Remove,
    })
}

/// How deep the caller asked to go.
///
/// One hop is the whole answer for every change kind here, and the reason is a
/// property of the language rather than of the graph: Glyph never infers a
/// declaration's type from its body, so a callee's type cannot reach a
/// caller's signature and a change to X can only invalidate expressions that
/// name X. A request past hop 1 is still a well-formed question, so it gets the
/// exact hop-1 answer and the question that would be exact, as a field.
///
/// `None` is a request that named no depth. Every kind but one reads it as 1;
/// `change_behavior` reads it as the whole caller closure, since its carrier
/// is the one that does not stop at hop 1.
fn read_depth(args: &Value) -> Result<Option<u32>, String> {
    match args.get("depth") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => match n.as_u64() {
            Some(d) if d >= 1 => Ok(Some(d.min(u32::MAX as u64) as u32)),
            _ => Err(format!(
                "`depth` counts hops from the entity and starts at 1, got `{n}`."
            )),
        },
        Some(other) => Err(format!("`depth` must be an integer, got `{other}`.")),
    }
}

/// What the entity is, which decides which changes it can carry and which
/// relations those changes travel along.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EntityKind {
    Function,
    Component,
    Type,
    Const,
    Variant,
    Field,
}

impl EntityKind {
    fn wire(self) -> &'static str {
        match self {
            EntityKind::Function => "function",
            EntityKind::Component => "component",
            EntityKind::Type => "type",
            EntityKind::Const => "const",
            EntityKind::Variant => "variant",
            EntityKind::Field => "field",
        }
    }
}

/// One entity, resolved against the project that declares it.
struct Subject {
    module: String,
    /// The declaration's own name: the record for a `Record.field` address,
    /// the variant for a variant.
    name: String,
    field: Option<String>,
    kind: EntityKind,
    /// The union a variant belongs to, for a variant address.
    owner: Option<String>,
    /// The span of the declaration the edit is made in, inside its own file.
    /// This is what tells the occurrence that **is** the edit from the ones it
    /// breaks.
    decl_span: (u32, u32),
}

impl Subject {
    /// The identity an answer names it by.
    fn entity(&self) -> String {
        match &self.field {
            Some(field) => format!("{}::{}.{field}", self.module, self.name),
            None => format!("{}::{}", self.module, self.name),
        }
    }
}

/// Read the `entity` argument into a module, a name, and a field.
///
/// `module::name`, the identity every other answer here publishes, and
/// `module::Record.field` for a field, the form `glyph_references` already
/// takes. A position is deliberately not an address: this tool is asked about
/// a declaration rather than about a cursor, and a line number moves under any
/// edit above it.
fn read_entity(args: &Value) -> Result<(String, String, Option<String>), String> {
    let raw = match args.get("entity") {
        Some(Value::String(s)) if !s.is_empty() => s.clone(),
        None | Some(Value::Null) => {
            return Err(
                "`entity` is required: the `module::name` identity of the declaration you \
                 are about to change (`payments::PaymentResult`), or `module::Record.field` \
                 for a record field (`model::User.email`)."
                    .to_string(),
            )
        }
        Some(other) => return Err(format!("`entity` must be a string, got `{other}`")),
    };
    let Some((module, rest)) = raw.rsplit_once("::") else {
        return Err(format!(
            "`{raw}` is not an entity identity. An entity is `module::name`, the same \
             identity `glyph_references` and a diagnostic report, with the module written \
             the way an `import` spells it (`db/catalog::Row`)."
        ));
    };
    if module.is_empty() || rest.is_empty() {
        return Err(format!(
            "`{raw}` is missing one half of an identity. An entity is `module::name`."
        ));
    }
    match rest.split_once('.') {
        None => Ok((module.to_string(), rest.to_string(), None)),
        Some((record, field)) if !record.is_empty() && !field.is_empty() && !field.contains('.') => {
            Ok((module.to_string(), record.to_string(), Some(field.to_string())))
        }
        Some(_) => Err(format!(
            "`{raw}` is not an entity identity. A record field is \
             `module::Record.field` (`model::User.email`), with exactly one dot."
        )),
    }
}

/// The project an entity is counted in, when the call named no file.
///
/// A `module::name` identity is counted from a resolution root (D41), and that
/// root is found by walking up from a file. This tool is addressed by identity
/// rather than by file, so the root is derived from the project's own members:
/// every `.glyph` file under the server root, put through the same rule every
/// other tool uses. One root is an answer. Several means the server was started
/// above more than one project, where a bare `module::name` names a different
/// declaration in each, and that is refused rather than resolved against
/// whichever came first.
fn impact_root(root: &Path) -> Result<PathBuf, String> {
    let mut files = Vec::new();
    collect_glyph_files(root, &mut files);
    let mut roots: BTreeSet<PathBuf> = BTreeSet::new();
    for file in &files {
        roots.insert(crate::module_root_for(file, root));
    }
    let mut roots: Vec<PathBuf> = roots.into_iter().collect();
    match roots.len() {
        1 => Ok(roots.pop().expect("length checked")),
        0 => Err(format!(
            "no `.glyph` file under {}, so there is no project to count a `module::name` \
             identity in.",
            root.display()
        )),
        _ => Err(format!(
            "{} holds more than one project ({}), and a bare `module::name` names a \
             different declaration in each of them. Send `path` naming a file in the one \
             you mean, or start the server on that project.",
            root.display(),
            roots
                .iter()
                .map(|r| display_path(root, r))
                .collect::<Vec<_>>()
                .join(", "),
        )),
    }
}

/// The refusal for a `module::name` that addresses a stdlib export rather than
/// a declaration of this project, or `None` when `module` is not a stdlib
/// module the compiler carries or does not export `name`.
///
/// `glyph_symbol` answers this identity (G231) and an `E0200` over the prelude
/// `Result` reports `cause: "std/result::Result"`, so an agent forwarding that
/// string reaches the two tools that take an entity and no file of the project
/// answers to `std/result`. Saying "no file of this project is module
/// `std/result`" is the sentence G231 made obsolete for `glyph_symbol`, and it
/// reads as a typo rather than as the real answer, which is that the edit is
/// not one this project can make.
///
/// `change` is the edit being asked about, and `None` for `glyph_dependencies`,
/// which asks no edit.
fn stdlib_entity_refusal(module: &str, name: &str, change: Option<&Change>) -> Option<String> {
    let stubs = StdlibStubs::new();
    let exports = stubs.exports_of(&module_path_from_key(module))?;
    if !exports.contains(name) {
        return None;
    }
    let entity = format!("{module}::{name}");
    let is_union = glyph_typechecker::builtin_union(module, name).is_some();
    let what = match is_union {
        true => format!(
            "`{entity}` is a tagged union the compiler declares and carries, not a \
             declaration of this project"
        ),
        false => format!(
            "`{entity}` is declared by the stdlib the compiler carries, whose implementation \
             is TypeScript staged into the build (`runtime/std/*.ts`) rather than a `.glyph` \
             file of this project"
        ),
    };
    let sentence = match change {
        Some(Change::AddVariant { .. } | Change::RemoveVariant { .. }) if is_union => format!(
            "{what}, so this project cannot change a union the compiler declares: the \
             variants are fixed by the compiler and adding or removing one is an edit to \
             the compiler, not to this project. `glyph_variants --name {name}` lists every \
             match site in this project over it, which is what would have to change if the \
             compiler's own variant list ever did."
        ),
        Some(Change::Rename | Change::Remove) if is_union => format!(
            "{what}, so this project cannot change a union the compiler declares: renaming \
             or removing it is an edit to the compiler. `glyph_references` on the name in a \
             file that uses it lists the sites here."
        ),
        Some(Change::Rename | Change::Remove) => format!(
            "{what}, so this project can neither rename nor remove it. \
             `glyph_references` on the name in a file that imports it lists the sites here."
        ),
        Some(Change::AddVariant { .. } | Change::RemoveVariant { .. }) => format!(
            "{what}, and it is not a tagged union either, so there is no variant to add or \
             remove. `glyph_symbol --entity {entity}` says what the compiler does model \
             for it."
        ),
        Some(Change::Arity | Change::SignatureType) if is_union => format!(
            "{what}, and a tagged union has no parameter list and no signature for either \
             change to be about. `glyph_symbol --entity {entity}` describes it and \
             `glyph_variants --name {name}` lists the match sites over it."
        ),
        Some(Change::Arity | Change::SignatureType) => format!(
            "{what}, so its signature is not one this project can change. The checker's \
             stdlib signature tables hold whatever type it types a call against, and \
             `glyph_symbol --entity {entity}` reports that signature or says the tables \
             hold none."
        ),
        Some(Change::Behavior) => format!(
            "{what}, so what it does is not something this project can change: its \
             implementation is not Glyph source of this project. `glyph_references` on the \
             name in a file that uses it lists the sites here."
        ),
        None => format!(
            "{what}, so it has no Glyph source whose own names could be read as \
             dependencies. `glyph_symbol --entity {entity}` describes what the compiler \
             models for it, and `glyph_exports --module {module}` lists the module's \
             surface."
        ),
    };
    Some(sentence)
}

/// Resolve `module::name` against the project, into the kind of thing it is
/// and where its declaration sits.
fn resolve_subject(
    project: &Project,
    module: &str,
    name: &str,
    field: Option<&str>,
) -> Result<Subject, String> {
    let db = &project.db;
    let Some(entry) = project.files.values().find(|f| f.module_path == module) else {
        let held: Vec<&str> = project
            .files
            .values()
            .map(|f| f.module_path.as_str())
            .collect();
        return Err(format!(
            "no file of this project is module `{module}`, so `{module}::{name}` names no \
             declaration here. The project holds {}.",
            if held.is_empty() {
                "no modules".to_string()
            } else {
                held.join(", ")
            }
        ));
    };
    let symbols = glyph_db::module_symbols(db, entry.file);
    let Some(table) = symbols.symbols() else {
        return Err(format!(
            "module `{module}` does not resolve, so nothing in it can be keyed and no \
             relation holds any of its sites."
        ));
    };
    let Some(sym) = table.by_name.get(name).and_then(|id| table.table.get(*id)) else {
        return Err(format!(
            "module `{module}` declares no top-level name `{name}`, so `{module}::{name}` \
             is not an entity of this project. An answer of no edges would say nothing \
             names it, which is a different and much stronger claim."
        ));
    };
    let (kind, decl_idx) = match &sym.kind {
        SymbolKind::Function { decl_idx } => (EntityKind::Function, *decl_idx),
        SymbolKind::Component { decl_idx } => (EntityKind::Component, *decl_idx),
        SymbolKind::Type { decl_idx } => (EntityKind::Type, *decl_idx),
        SymbolKind::Const { decl_idx } => (EntityKind::Const, *decl_idx),
        SymbolKind::Variant { decl_idx } => (EntityKind::Variant, *decl_idx),
        // An import binds another module's declaration locally; the entity is
        // the declaration, under the module that declares it.
        _ => {
            return Err(format!(
                "`{name}` in module `{module}` is an import binding rather than a \
                 declaration. An entity is where the thing is declared, so ask about it \
                 under the module that declares it."
            ))
        }
    };
    let owner = if kind == EntityKind::Variant {
        glyph_db::parse_module(db, entry.file)
            .module()
            .and_then(|m| m.items.get(decl_idx as usize).cloned())
            .and_then(|d| match d {
                glyph_ast::Decl::Type(t) => Some(t.name.to_string()),
                _ => None,
            })
    } else {
        None
    };
    let mut subject = Subject {
        module: module.to_string(),
        name: name.to_string(),
        field: None,
        kind,
        owner,
        decl_span: (sym.span.start, sym.span.end),
    };
    if let Some(field) = field {
        if kind != EntityKind::Type {
            return Err(format!(
                "`{module}::{name}` is a {}, and a field belongs to a type declaration.",
                kind.wire()
            ));
        }
        subject.field = Some(field.to_string());
        subject.kind = EntityKind::Field;
    }
    Ok(subject)
}

/// One search: one relation, run once, from one subject.
///
/// **Coverage binds here and nowhere above.** A single statement over a
/// heterogeneous edge list cannot be answered, because two relations read
/// different tables and fail to reach different things. So each search states
/// what it is exact about, the files it could not read, and the classes of
/// site it does not hold, and an entry names the searches it came out of. An
/// entry's guarantee is the conjunction along that chain.
struct SearchRun {
    relation: Relation,
    subject: String,
    guarantee: String,
    unindexed: Vec<Value>,
    not_indexed: Vec<String>,
    /// The occurrence that **is** the edit rather than a consequence of it:
    /// the declaration's own name. Named rather than dropped, because a site
    /// missing from a list means no such site exists.
    excluded: Vec<Value>,
}

impl SearchRun {
    fn id(&self) -> String {
        format!("{}:{}", self.relation.wire(), self.subject)
    }

    fn value(&self) -> Value {
        json!({
            "id": self.id(),
            "relation": self.relation.wire(),
            "subject": self.subject,
            "guarantee": self.guarantee,
            "unindexed": self.unindexed,
            "not_indexed": self.not_indexed,
            "excluded": self.excluded,
        })
    }
}

/// The searches one change runs, and the subject each one runs from.
///
/// **One change kind, one carrier, exact at hop 1 and empty at hop 2.** Seven
/// change kinds were probed through the compiler and every diagnostic landed at
/// a site that lexically names the changed entity; not one landed at depth 2,
/// including on a three-deep call chain. That is the language's doing rather
/// than the graph's: Glyph never infers a declaration's type from its body, so
/// a signature is a firewall and a change to X reaches exactly the expressions
/// naming X.
///
/// Widening this table is how the tool would turn into a graph database with a
/// compiler attached. A relation is here because the checker already computes
/// the consequence along it, not because an edge exists.
struct Plan {
    match_sites: Option<MatchPlan>,
    occurrences: Option<OccurrencePlan>,
    field: Option<FieldPlan>,
}

/// The union whose match sites carry the change, and the variant it is about.
struct MatchPlan {
    module: String,
    union: String,
    variant: String,
    /// Whether the edit takes the variant away (removed, or renamed, which
    /// takes the old spelling away the same way) rather than adds it.
    gone: bool,
}

/// The name whose occurrences carry the change, with the span of the
/// declaration the edit is made in.
struct OccurrencePlan {
    module: String,
    name: String,
    decl_span: (u32, u32),
    /// What the entity is. Read by the `change_arity` cell for a JSX element,
    /// since the bound on a component's parameters (E0214) is a rule about
    /// `component` declarations and not about a `fn` rendered as one.
    kind: EntityKind,
}

/// The field whose accesses carry the change.
struct FieldPlan {
    module: String,
    record: String,
    field: String,
}

impl Plan {
    /// The relations this plan runs, in the vocabulary's order.
    fn relations(&self) -> Vec<Relation> {
        let mut out = Vec::new();
        if self.occurrences.is_some() {
            out.push(Relation::Calls);
            out.push(Relation::References);
        }
        if self.match_sites.is_some() {
            out.push(Relation::MatchSites);
        }
        if self.field.is_some() {
            out.push(Relation::FieldAccess);
        }
        Relation::all()
            .into_iter()
            .filter(|r| out.contains(r))
            .collect()
    }
}

/// The union's own variants, read from its declaration.
///
/// One reader, because whether the union holds the variant decides both which
/// searches run and whether the request is a change at all, and two readers is
/// how one of them ends up answering about a union the other refused.
fn union_variants_of(project: &Project, module: &str, name: &str) -> Result<Vec<String>, String> {
    let db = &project.db;
    let cov = project_match_coverage(db, db.project_files_input());
    let decls = cov.decls();
    let Some(key) = decls.key_of(module, name) else {
        return Err(format!(
            "`{module}::{name}` is not a declaration this project keys, so the \
             match-coverage relation holds no site over it."
        ));
    };
    match union_shape(db, decls, &project.files, &CoverageTypeRef::Decl(key)) {
        UnionShape::Variants(variants) => Ok(variants.into_iter().map(|v| v.name).collect()),
        UnionShape::NotAUnion(what) => Err(format!(
            "`{module}::{name}` is {what}, not a tagged union, so no match site is ever \
             filed over it and there is no variant set to change. That is a different \
             answer from an empty site list, which says a union exists and nothing matches \
             on it."
        )),
        UnionShape::Unread(why) => Err(format!(
            "cannot state a consequence for a change to `{module}::{name}`: {why}. Without \
             the current variant list there is no way to tell whether the variant named is \
             already there, and a consequence stated for an edit that turns out not to be \
             one would be a guess."
        )),
    }
}

fn plan_for(project: &Project, change: &Change, subject: &Subject) -> Result<Plan, String> {
    let entity = subject.entity();
    let occurrences = |s: &Subject| OccurrencePlan {
        module: s.module.clone(),
        name: s.name.clone(),
        decl_span: s.decl_span,
        kind: s.kind,
    };
    match change {
        Change::AddVariant { variant } | Change::RemoveVariant { variant } => {
            if subject.kind != EntityKind::Type {
                return Err(format!(
                    "`{entity}` names a {}, and a variant is added to or removed from a \
                     tagged union. Address the union and name the variant in \
                     `change.variant`.",
                    subject.kind.wire()
                ));
            }
            let gone = matches!(change, Change::RemoveVariant { .. });
            let existing = union_variants_of(project, &subject.module, &subject.name)?;
            let holds = existing.iter().any(|v| v == variant);
            if gone && !holds {
                return Err(format!(
                    "`{variant}` is not a variant of `{entity}`, whose variants are {}. An \
                     edit that removes or renames a name the union does not have is not the \
                     change this answers about.",
                    existing.join(", ")
                ));
            }
            if !gone && holds {
                return Err(format!(
                    "`{variant}` is already a variant of `{entity}`, whose variants are {}. \
                     Adding a name the union already has is not the change this answers \
                     about.",
                    existing.join(", ")
                ));
            }
            let match_sites = Some(MatchPlan {
                module: subject.module.clone(),
                union: subject.name.clone(),
                variant: variant.clone(),
                gone,
            });
            // Removing a variant takes its name out of scope as well as out of
            // the union's variant set, so the sites spelling that name are a
            // second search from a second subject.
            let occ = if gone {
                let v = resolve_subject(project, &subject.module, variant, None)?;
                if v.kind != EntityKind::Variant {
                    return Err(format!(
                        "`{}::{variant}` is a {}, not a variant of `{entity}`.",
                        subject.module,
                        v.kind.wire()
                    ));
                }
                Some(occurrences(&v))
            } else {
                None
            };
            Ok(Plan { match_sites, occurrences: occ, field: None })
        }
        Change::Rename => match subject.kind {
            EntityKind::Field => Ok(Plan {
                match_sites: None,
                occurrences: None,
                field: Some(FieldPlan {
                    module: subject.module.clone(),
                    record: subject.name.clone(),
                    field: subject.field.clone().unwrap_or_default(),
                }),
            }),
            // Renaming a variant does two things at once. The old name stops
            // resolving at every site naming it, and the union gains a name no
            // arm mentions, so a site short of it is E0200 whether or not it
            // named the old one.
            EntityKind::Variant => {
                let owner = subject.owner.as_ref().ok_or_else(|| {
                    format!("`{entity}` is a variant of a union this project cannot read")
                })?;
                Ok(Plan {
                    match_sites: Some(MatchPlan {
                        module: subject.module.clone(),
                        union: owner.clone(),
                        variant: subject.name.clone(),
                        gone: true,
                    }),
                    occurrences: Some(occurrences(subject)),
                    field: None,
                })
            }
            _ => Ok(Plan {
                match_sites: None,
                occurrences: Some(occurrences(subject)),
                field: None,
            }),
        },
        Change::Remove => match subject.kind {
            EntityKind::Field => Ok(Plan {
                match_sites: None,
                occurrences: None,
                field: Some(FieldPlan {
                    module: subject.module.clone(),
                    record: subject.name.clone(),
                    field: subject.field.clone().unwrap_or_default(),
                }),
            }),
            EntityKind::Variant => Err(format!(
                "`{entity}` is a variant, and removing one is `remove_variant` on the union \
                 it belongs to: entity `{}::{}` with `change.variant` set to `{}`. The \
                 union's own match sites are part of that answer and are not part of this \
                 one.",
                subject.module,
                subject.owner.as_deref().unwrap_or("<union>"),
                subject.name,
            )),
            _ => Ok(Plan {
                match_sites: None,
                occurrences: Some(occurrences(subject)),
                field: None,
            }),
        },
        Change::Behavior => {
            if !matches!(subject.kind, EntityKind::Function | EntityKind::Component) {
                let kinds = match subject.kind {
                    EntityKind::Type
                        if union_variants_of(project, &subject.module, &subject.name).is_ok() =>
                    {
                        "`rename`, `remove`, `add_variant`, `remove_variant`".to_string()
                    }
                    EntityKind::Variant => format!(
                        "`rename`, and `remove_variant` on `{}::{}`",
                        subject.module,
                        subject.owner.as_deref().unwrap_or("<union>")
                    ),
                    _ => "`rename`, `remove`".to_string(),
                };
                return Err(format!(
                    "`change_behavior` is about what a function or component does; `{entity}` \
                     is a {}, whose change kinds are {kinds}",
                    subject.kind.wire()
                ));
            }
            Ok(Plan {
                match_sites: None,
                occurrences: Some(occurrences(subject)),
                field: None,
            })
        }
        Change::Arity | Change::SignatureType => {
            if !matches!(subject.kind, EntityKind::Function | EntityKind::Component) {
                return Err(format!(
                    "`{entity}` names a {}, and `{}` is a change to a signature, which a \
                     `fn` or a `component` has.",
                    subject.kind.wire(),
                    change.kind()
                ));
            }
            Ok(Plan {
                match_sites: None,
                occurrences: Some(occurrences(subject)),
                field: None,
            })
        }
    }
}

/// What one match site does once the proposed variant exists.
///
/// **Declines do not enter into it, and that is a correction.** The rule used
/// to answer `UNDETERMINED` for a site with an arm the checker read nothing
/// from, on the grounds that the unread arm might take the new variant. It
/// cannot. `check_patterns_exhaustive` neither inserts a declined arm into
/// `covered` nor lets it set `has_catch_all`, so a variant no arm mentions is
/// missing whatever else the site does, and E0200 fires. Run against the
/// compiler on all three declining shapes: a value-testing payload
/// (`Text({ text: "yes" })`), an `is` guard naming no variant, and a record
/// destructure over a union scrutinee. Every one of them reports E0200 for the
/// added variant.
///
/// So the site's own arms decide it, and only two things can be true: a
/// catch-all at depth 0 takes the new variant, or nothing does.
fn add_variant_verdict(d: &CoverageSiteRef) -> (Verdict, &'static str) {
    if d.state == CoverageState::ScrutineeUnresolved {
        return (
            Verdict::Undetermined,
            "the scrutinee's type never resolved, so this site was never counted against \
             a variant set and adding to that set concludes nothing here",
        );
    }
    if d.catch_alls.iter().any(|c| c.depth == 0) {
        return (
            Verdict::Absorbs,
            "an arm of this site absorbs every value the earlier arms did not name, so the \
             new variant reaches it and no diagnostic is raised",
        );
    }
    (
        Verdict::WillFail,
        "no arm of this site absorbs, so the new variant is named by no arm and the \
         exhaustiveness check reports it",
    )
}

/// The same question for a site reaching the union through a payload.
///
/// Stricter, and the strictness is the relation's limit rather than caution: a
/// coverage edge carries the depth it was written at and not the union it
/// belongs to, so a catch-all one level down may sit in the scope the new
/// variant lands in or in a sibling payload. A catch-all at depth 0 needs no
/// guess, since it takes every value the scrutinee can hold.
fn nested_add_variant_verdict(d: &CoverageSiteRef) -> (Verdict, &'static str) {
    if d.state == CoverageState::ScrutineeUnresolved {
        return (
            Verdict::Undetermined,
            "the scrutinee's type never resolved, so this site was never counted against \
             a variant set and adding to that set concludes nothing here",
        );
    }
    if d.catch_alls.iter().any(|c| c.depth == 0) {
        return (
            Verdict::Absorbs,
            "an arm of this site absorbs every value the scrutinee can hold, payloads \
             included, so the new variant reaches it and no diagnostic is raised",
        );
    }
    if !d.catch_alls.is_empty() || !d.declines.is_empty() {
        return (
            Verdict::Undetermined,
            "this site reaches the union through a payload and has an arm one level down \
             that the relation records by depth rather than by the union it belongs to, so \
             it may be the scope the new variant lands in or a sibling payload",
        );
    }
    (
        Verdict::WillFail,
        "every arm of the payload scope names a variant and none absorbs, so the new \
         variant is named by no arm and the exhaustiveness check reports it",
    )
}

/// What one match site does once a variant it may name is gone: removed
/// outright, or renamed, which takes the old spelling away the same way.
///
/// Run against the compiler before it was written. Removing `Blank` from a
/// union reports E0103 and E0220 at every arm naming it in the declaring
/// module, and E0105 at an importing module's `import` line; a catch-all site
/// that names no arm the edit touches reports nothing at all and keeps
/// meaning what it meant, which is the one place `SAFE` comes from here.
fn variant_gone_verdict(d: &CoverageSiteRef, variant: &str) -> (Verdict, String) {
    if d.state == CoverageState::ScrutineeUnresolved {
        return (
            Verdict::Undetermined,
            "the scrutinee's type never resolved, so nothing about this site is checked \
             today and nothing follows from the edit"
                .to_string(),
        );
    }
    if let Some(m) = d
        .mentions
        .iter()
        .find(|m| m.depth == 0 && m.variant == variant)
    {
        return (
            Verdict::WillFail,
            format!(
                "arm {} names `{variant}`, and the edit takes that name out of the union \
                 and out of scope, so the pattern no longer resolves",
                m.arm
            ),
        );
    }
    if let Some(x) = d
        .declines
        .iter()
        .find(|x| x.depth == 0 && x.variant.as_deref() == Some(variant))
    {
        return (
            Verdict::WillFail,
            format!(
                "arm {} names `{variant}` and tests its payload, and the edit takes that \
                 name away",
                x.arm
            ),
        );
    }
    if let Some(x) = d
        .declines
        .iter()
        .find(|x| x.depth == 0 && x.variant.is_none())
    {
        return (
            Verdict::Undetermined,
            format!(
                "arm {} is a shape the checker read nothing from, so the relation does not \
                 record whether it names `{variant}`",
                x.arm
            ),
        );
    }
    if d.gaps.iter().any(|g| g.depth == 0) {
        return (
            Verdict::Undetermined,
            "this site does not compile today, since the exhaustiveness check already \
             reports variants no arm names, so what the edit leaves behind is not a \
             consequence this can state"
                .to_string(),
        );
    }
    (
        Verdict::Safe,
        format!(
            "no arm of this site names `{variant}`, so nothing here spells a name the edit \
             removes, and the values it still dispatches on are unchanged"
        ),
    )
}

/// The same question one level down, where the relation records a catch-all by
/// depth rather than by the union it belongs to.
fn nested_variant_gone_verdict(d: &CoverageSiteRef, variant: &str) -> (Verdict, String) {
    if let Some(m) = d.mentions.iter().find(|m| m.depth > 0 && m.variant == variant) {
        return (
            Verdict::WillFail,
            format!(
                "arm {} names `{variant}` inside a payload, and the edit takes that name \
                 away",
                m.arm
            ),
        );
    }
    (
        Verdict::Undetermined,
        format!(
            "this site reaches the union through a payload and names no arm `{variant}` at \
             any depth the relation recorded, and the relation does not record which union \
             a deeper arm belongs to"
        ),
    )
}

/// The diagnostic a verdict names, or an explicit absence with the reason.
///
/// A single code is stated only where the carrier raises exactly one. Where
/// more than one is possible (a removed name is E0103 in its own module and
/// E0105 at an importing one) the field is null and says so, because naming
/// the likelier of two codes is a guess wearing a fact's shape.
fn diagnostic_fields(code: Option<&str>, absent: &str, out: &mut serde_json::Map<String, Value>) {
    match code {
        Some(code) => {
            out.insert("diagnostic".to_string(), json!(code));
            out.insert("diagnostic_absent".to_string(), Value::Null);
        }
        None => {
            out.insert("diagnostic".to_string(), Value::Null);
            out.insert("diagnostic_absent".to_string(), json!(absent));
        }
    }
}

/// One impact entry: the site, the verdict, and what the verdict rests on.
///
/// `entity` is on the entry and not only on the envelope, because an entry
/// lifted out of a reply with no memory of the question still has to say what
/// it is about. `searches` is the other half of that: the guarantee an entry
/// carries is the conjunction along the searches that produced it, so an entry
/// that named no search would be a claim with no coverage behind it.
fn impact_entry(
    mut out: serde_json::Map<String, Value>,
    relation: Relation,
    verdict: Verdict,
    because: &str,
    diagnostic: Option<&str>,
    diagnostic_absent: &str,
    search: &SearchRun,
) -> Value {
    out.insert("relation".to_string(), json!(relation.wire()));
    out.insert("verdict".to_string(), json!(verdict.wire()));
    out.insert("because".to_string(), json!(because));
    diagnostic_fields(diagnostic, diagnostic_absent, &mut out);
    out.insert("searches".to_string(), json!([search.id()]));
    Value::Object(out)
}

/// The `MATCH_SITES` search: every site the checker keyed to this union, with
/// what the edit does to each.
fn impact_match_sites(
    project: &Project,
    root: &Path,
    plan: &MatchPlan,
) -> Result<(SearchRun, Vec<Value>), String> {
    let db = &project.db;
    let cov = project_match_coverage(db, db.project_files_input());
    let decls = cov.decls();
    let Some(key) = decls.key_of(&plan.module, &plan.union) else {
        return Err(format!(
            "`{}::{}` is not a declaration this project keys, so the match-coverage \
             relation holds no site over it.",
            plan.module, plan.union
        ));
    };
    let end = CoverageTypeRef::Decl(key);
    // That the union holds (or does not hold) the variant is settled in
    // `plan_for`, before any search runs, because it decides which searches
    // run at all.
    let subject = format!("{}::{}", plan.module, plan.union);
    let mut search = SearchRun {
        relation: Relation::MatchSites,
        subject: subject.clone(),
        guarantee: if plan.gone {
            format!(
                "every `match` the checker keyed to `{subject}`, with the arms each one \
                 names, read against the variant this edit takes away. Exact where the \
                 scrutinee resolved: a site is here because the exhaustiveness check \
                 concluded about it while typing the file, not because a spelling matched."
            )
        } else {
            format!(
                "every `match` the checker keyed to `{subject}`, with the arms each one \
                 names. Exact where the scrutinee resolved: a site is here because the \
                 exhaustiveness check concluded about it while typing the file, not because \
                 a spelling matched. `ABSORBS` is a verdict here and not a gap."
            )
        },
        unindexed: Vec::new(),
        not_indexed: vec![TEST_MATCH_NOT_INDEXED.to_string()],
        excluded: Vec::new(),
    };
    // A match site is never the declaration it is about, so this search has no
    // edit site to hold out.
    for (fpath, entry) in project.searched() {
        let why = if glyph_db::parse_module(db, entry.file).module().is_none() {
            "the file does not parse, so no match site in it was read"
        } else if glyph_db::resolve(db, entry.file).resolved().is_none() {
            "the file does not resolve, so no match site in it was read"
        } else {
            continue;
        };
        search
            .unindexed
            .push(json!({ "path": display_path(root, fpath), "why": why }));
    }

    let by_module: BTreeMap<&str, (&Path, SourceFile)> = project
        .files
        .iter()
        .map(|(p, f)| (f.module_path.as_str(), (p.as_path(), f.file)))
        .collect();
    let mut render = SiteRender {
        db,
        root,
        decls,
        by_module,
        files: BTreeMap::new(),
    };

    let mut entries: Vec<Value> = Vec::new();
    for site in cov.sites_over(&end) {
        let (verdict, because) = if plan.gone {
            variant_gone_verdict(&site.site, &plan.variant)
        } else {
            let (v, why) = add_variant_verdict(&site.site);
            (v, why.to_string())
        };
        let (code, absent) = match (verdict, plan.gone) {
            (Verdict::WillFail, false) => (Some("E0200"), ""),
            (Verdict::WillFail, true) => (
                None,
                "a name the edit takes away stops resolving as E0103 and E0220 in the \
                 module that declares the union, and as E0105 at an importing module's \
                 `import` line, so which code lands here depends on where the site is",
            ),
            _ => (None, "no diagnostic is raised: nothing here stops compiling"),
        };
        entries.push(impact_entry(
            site_entry(&mut render, site, false, &end, &plan.union),
            Relation::MatchSites,
            verdict,
            &because,
            code,
            absent,
            &search,
        ));
    }
    // Sites that name a variant of this union through a payload rather than as
    // their own scrutinee. The relation files them under the type they match
    // on, so the list above cannot hold them, and they change for the same
    // reason, so they are named here rather than left out.
    for site in cov.sites() {
        if render.nested_value(site, &end, &plan.union).is_none() {
            continue;
        }
        let (verdict, because) = if plan.gone {
            nested_variant_gone_verdict(&site.site, &plan.variant)
        } else {
            let (v, why) = nested_add_variant_verdict(&site.site);
            (v, why.to_string())
        };
        let code = matches!((verdict, plan.gone), (Verdict::WillFail, false)).then_some("E0200");
        entries.push(impact_entry(
            site_entry(&mut render, site, true, &end, &plan.union),
            Relation::MatchSites,
            verdict,
            &because,
            code,
            "no single diagnostic follows: this site reaches the union through a payload, \
             and what the checker reports depends on the scope the arm sits in",
            &search,
        ));
    }
    // Sites over a same-named type this project could not key. They are not the
    // answer and they are not absent from it either: absence in this relation
    // means no relation exists, and one of these may well be over the union
    // that was asked about, with the module string that would have joined them
    // naming nothing this project holds.
    let mut unkeyed = 0usize;
    for site in cov.sites() {
        if site.scrutinee_type == end || !unkeyed_namesake(&site.scrutinee_type, &plan.union) {
            continue;
        }
        unkeyed += 1;
        let mut out = render.descriptor(site);
        out.insert("type".to_string(), type_end_value(decls, &site.scrutinee_type));
        // The relation never joined this site to the union being changed, so
        // there is no edge here and no consequence to state. Stamping the
        // relation on it would claim the edge this entry exists to deny.
        out.insert("relation".to_string(), Value::Null);
        out.insert(
            "relation_absent".to_string(),
            json!(format!(
                "no {} edge holds for this site: this project never joined it to `{subject}`.",
                Relation::MatchSites.wire()
            )),
        );
        let entity = out.remove("declaration").unwrap_or(Value::Null);
        out.insert("entity".to_string(), entity);
        out.insert("verdict".to_string(), json!(Verdict::NotIndexed.wire()));
        out.insert(
            "because".to_string(),
            json!(
                "this project never keyed the type this site matches on, so the \
                 match-coverage relation holds no edge between it and the union being \
                 changed and there is nothing to conclude from"
            ),
        );
        diagnostic_fields(
            None,
            "no diagnostic follows from an edge the compiler never made",
            &mut out,
        );
        out.insert("searches".to_string(), json!([search.id()]));
        entries.push(Value::Object(out));
    }
    if unkeyed > 0 {
        search.not_indexed.push(format!(
            "a `match` over a type named `{}` that this project could not key to a \
             declaration. Those sites are in the answer, each carrying no relation and a \
             verdict of {}.",
            plan.union,
            Verdict::NotIndexed.wire()
        ));
    }
    Ok((search, entries))
}

/// One match site as an impact entry carries it: the site descriptor with its
/// declaration promoted to `entity`, which is the identity the rest of the
/// answer is keyed by.
fn site_entry(
    render: &mut SiteRender<'_>,
    site: &ProjectCoverageSite,
    nested: bool,
    end: &CoverageTypeRef,
    name: &str,
) -> serde_json::Map<String, Value> {
    let value = if nested {
        render
            .nested_value(site, end, name)
            .unwrap_or_else(|| render.value(site))
    } else {
        render.value(site)
    };
    let mut out = match value {
        Value::Object(map) => map,
        _ => serde_json::Map::new(),
    };
    let entity = out.remove("declaration").unwrap_or(Value::Null);
    let absent = entity.is_null().then_some(
        "the site is at module level, inside no declaration, or the relation files it \
         under a module this project's file list no longer holds",
    );
    out.insert("entity".to_string(), entity);
    out.insert("entity_absent".to_string(), json!(absent));
    if nested {
        out.insert("via".to_string(), json!("payload"));
    }
    out
}

/// The `CALLS` and `REFERENCES` searches: every occurrence of the name across
/// the project, with what the edit does to each.
///
/// One sweep, two searches. The occurrence scan classifies each site as it
/// goes, so splitting the pair into two passes would read the same resolution
/// table twice to reach the same answer.
///
/// The two relations are not interchangeable under every change. A parameter
/// added to a `fn` is E0213 at a site that applies it and nothing at all at a
/// site that reads it as a value, because impact does not follow a function
/// value to the slot it lands in (the checker compares it there, G491); a
/// caller therefore gets `WILL_FAIL` for one and `NOT_INDEXED` for the other,
/// and the split is the answer rather than a formatting choice.
///
/// A parameter type change is the one kind decided below the site: each
/// argument a call pairs with a parameter is classified against the checker's
/// comparison rules (`signature_type_site`), and the site is the weakest of
/// its arguments. That needs the caller's type map and the callee's signature
/// as the caller sees it, both read only under that kind.
fn impact_occurrences(
    project: &Project,
    root: &Path,
    plan: &OccurrencePlan,
    change: &Change,
    wanted: &[Relation],
) -> (Vec<SearchRun>, Vec<Value>, Vec<SiteFact>) {
    let db = &project.db;
    let subject = format!("{}::{}", plan.module, plan.name);
    let mut searches: Vec<SearchRun> = Vec::new();
    for relation in [Relation::Calls, Relation::References] {
        if !wanted.contains(&relation) {
            continue;
        }
        let guarantee = match relation {
            Relation::Calls => format!(
                "every site that applies `{subject}` to an argument list, across the \
                 project, under every import spelling: `ui.f()` through a namespace or \
                 aliased import is the same call `f()` is through a named one. A call inside \
                 an `@example` or a `@doc` `glyph @run` fence is a site too, read off the \
                 file as the example gate compiles it, with `context` saying which. Exact: \
                 the callee has to be the name itself, so a call through a local alias \
                 applies the alias and is reported under {}.",
                Relation::References.wire()
            ),
            _ => format!(
                "every occurrence of `{subject}` that does not apply it: the declaration's \
                 own name, an import binding, a type annotation, a value read, the name \
                 passed as an argument, a `match` pattern naming a variant, a JSX element, \
                 in the program and in its `@example`s and `@doc` `glyph @run` fences. \
                 Together with {} this is every occurrence, so asking for one loses no site.",
                Relation::Calls.wire()
            ),
        };
        let mut search = SearchRun {
            relation,
            subject: subject.clone(),
            guarantee,
            unindexed: Vec::new(),
            not_indexed: Vec::new(),
            excluded: Vec::new(),
        };
        if matches!(change, Change::SignatureType) && relation == Relation::Calls {
            search.not_indexed.push(
                "a call's result flowing into a typed position. A return-type change \
                 breaks the `let` annotation, the `return`, or the argument the result \
                 lands in, and this relation is over the argument list a site applies the \
                 name to, so that site is not one it holds."
                    .to_string(),
            );
        }
        if matches!(change, Change::SignatureType) && relation == Relation::References {
            search.not_indexed.push(
                "whether a function value still fits the type its use context expects. \
                 The checker compares a function value's parameter types against an \
                 annotated `fn` type or a parameter's (G491), so a `fn(number) -> number` \
                 assigned to a `fn(string) -> number` is E0204 or E0211 where it lands, but \
                 this relation does not follow the value to that slot, so impact does not \
                 decide those sites."
                    .to_string(),
            );
        }
        if matches!(change, Change::Behavior) {
            search.not_indexed.extend(BEHAVIOR_NOT_INDEXED.iter().map(|s| s.to_string()));
        }
        if matches!(change, Change::Arity) && relation == Relation::References {
            search.not_indexed.push(
                "whether a function value still fits the type its use context expects. \
                 The checker compares a function value's arity against an annotated `fn` \
                 type or a parameter's (G491), so a two-parameter function assigned to a \
                 `fn(number) -> number` is E0204 or E0211 where it lands, but this relation \
                 does not follow the value to that slot, so impact does not decide those \
                 sites."
                    .to_string(),
            );
            search.not_indexed.push(
                "what an arity edit does to a JSX element of a component that declares no \
                 parameter, or of a `fn` rendered as a component. The first edit gives the \
                 component a props record, and whether an element draws E0211 then depends \
                 on which fields that record requires, which the change does not name; a \
                 `fn` is held to no bound on its parameters at all. Those elements are in the \
                 answer, each `NOT_INDEXED` with its reason."
                    .to_string(),
            );
        }
        searches.push(search);
    }

    let mut entries: Vec<Value> = Vec::new();
    let mut facts: Vec<SiteFact> = Vec::new();
    // The occurrence that **is** the edit rather than a consequence of it. The
    // declaration's own name is inside its own span and comes first there,
    // because a declaration's name precedes its body in every form the grammar
    // has, so the earliest occurrence inside that span is the name itself.
    let mut edit_site: Option<(u32, Value, Relation)> = None;
    for (fpath, entry) in project.searched() {
        let ftext = entry.file.source_text(db);
        let fparsed = glyph_db::parse_module(db, entry.file);
        let fresolved = glyph_db::resolve(db, entry.file);
        if fparsed.module().is_none() || fresolved.resolved().is_none() {
            let why = match fparsed.module() {
                None => "the file does not parse, so no occurrence in it was read",
                Some(_) => "the file does not resolve, so no occurrence in it was read",
            };
            for search in &mut searches {
                search
                    .unindexed
                    .push(json!({ "path": display_path(root, fpath), "why": why }));
            }
            continue;
        }
        // G506: the file as the example gate compiles it, with every
        // `@example` and `@doc` `glyph @run` fence appended. A site in one of
        // those is a site the edit breaks like any other, and the file's own
        // resolution table never sees it. With no test in the file the view
        // is the file itself.
        let gate = glyph_db::test_view(db, entry.file);
        for test in gate.unread() {
            for search in &mut searches {
                search.not_indexed.push(unread_test(root, fpath, &entry.module_path, test));
            }
        }
        let vtext = gate.text(ftext);
        let (Some(fmodule), Some(fresolved)) =
            (gate.parsed().module(), gate.resolved().resolved())
        else {
            continue;
        };
        let spans = global_relations_in(
            fmodule,
            fresolved,
            &entry.module_path,
            &plan.module,
            &plan.name,
            vtext,
            true,
        );
        if spans.is_empty() {
            continue;
        }
        // Read only under the one kind that decides below the site, since the
        // type map is the costly table (see `tool_references`) and nothing else
        // here needs it.
        let signature = matches!(change, Change::SignatureType)
            .then(|| SignatureView {
                calls: call_argument_spans(fmodule),
                types: glyph_db::test_view_types(db, entry.file),
            });
        // The two kinds that change a signature decide a JSX element from
        // what it writes and from the callee's parameters as this file sees
        // them, so both are read under either kind and under no other.
        let decides_elements = matches!(change, Change::SignatureType | Change::Arity);
        let params = if decides_elements {
            callee_params_as_seen_from(project, plan, entry)
        } else {
            None
        };
        let elements = if decides_elements {
            component_elements(fmodule)
        } else {
            BTreeMap::new()
        };
        let decls = SalsaDeclTy::new(db, entry.file);
        let scope = CellScope {
            module: fmodule,
            resolved: fresolved,
            decls: &decls,
            prelude: db.prelude(),
        };
        let index = LineIndex::new(ftext);
        // A component element is one site however many tags spell its name.
        // The closing tag is an occurrence (a rename rewrites it, and the
        // references relation lists it), and what an edit does to the
        // element is already said at the opening tag, so it is folded there
        // rather than counted a second time.
        let tags = jsx_component_tags(fmodule);
        for span in spans {
            let tag = tags.get(&(span.start, span.end)).copied();
            if tag == Some(JsxTag::Closing) {
                continue;
            }
            let mut out = serde_json::Map::new();
            // A site inside a test is reported where its author wrote it, and
            // its entity is the declaration the annotation is written above:
            // the function the gate synthesized for it is nobody's code.
            let test = gate.region_of(span.start, span.end);
            let at = match test {
                Some(region) => match region.map(span.start, span.end) {
                    Some(at) => at,
                    None => continue,
                },
                None => (span.start, span.end),
            };
            let decl = match test {
                Some(region) => Some(region.decl.clone()),
                None => enclosing_decl_name(fmodule, span.start),
            };
            // Read off the parse already in hand. The node this entry carries a
            // verdict about is the declaration the occurrence sits in, and a
            // verdict is only as readable as knowing what it is a verdict
            // about.
            let origin = decl.as_deref().map(|d| match extern_ts_escape(fmodule, d) {
                Some(escape) => Origin::Extern(format!(
                    "`{}::{d}` is declared in {}, and {}",
                    entry.module_path,
                    display_path(root, fpath),
                    escape.describe()
                )),
                None => Origin::Glyph(format!(
                    "`{}::{d}` is declared in {}, a Glyph module this project holds, and the \
                     compiler parsed and resolved that declaration",
                    entry.module_path,
                    display_path(root, fpath)
                )),
            });
            let from = decl.map(|d| format!("{}::{d}", entry.module_path));
            out.insert("entity".to_string(), json!(from));
            out.insert(
                "entity_absent".to_string(),
                json!(from.is_none().then_some(MODULE_LEVEL)),
            );
            let (wire, absent) = match &from {
                Some(_) => Origin::pair(origin.as_ref()),
                // Module level: there is no declaration node, which
                // `entity_absent` already says.
                None => (Value::Null, Value::Null),
            };
            out.insert("origin".to_string(), wire);
            out.insert("origin_absent".to_string(), absent);
            out.insert("path".to_string(), json!(display_path(root, fpath)));
            let (line, _) = index.position(ftext, at.0 as usize);
            out.insert("line".to_string(), json!(line));
            out.insert("range".to_string(), range_json(&index, ftext, at.0, at.1));
            out.insert(
                "context".to_string(),
                json!(test.map(|region| region.context.wire())),
            );
            // A site in the entity's own `@example` names the entity, but it
            // is a use of the name and not the name being edited.
            let is_edit_site = test.is_none()
                && entry.module_path == plan.module
                && span.start >= plan.decl_span.0
                && span.end <= plan.decl_span.1;
            if is_edit_site {
                let mut held = out.clone();
                held.insert(
                    "why".to_string(),
                    json!(
                        "this is the declaration's own name, which is where the edit is \
                         made rather than a site the edit breaks"
                    ),
                );
                match &edit_site {
                    Some((start, _, _)) if *start <= span.start => {}
                    _ => edit_site = Some((span.start, Value::Object(held), span.relation)),
                }
                continue;
            }
            let Some(search) = searches.iter().find(|s| s.relation == span.relation) else {
                continue;
            };
            let element = (tag == Some(JsxTag::Opening))
                .then(|| elements.get(&(span.start, span.end)))
                .flatten();
            let site = match (&signature, span.relation, element) {
                (Some(view), Relation::Calls, _) => {
                    let args = view
                        .calls
                        .get(&(span.start, span.end))
                        .map(Vec::as_slice)
                        .unwrap_or_default();
                    let site = signature_type_site(
                        args,
                        params.as_deref(),
                        view.types.type_map(),
                        &scope,
                        vtext,
                    );
                    out.insert("arguments".to_string(), json!(site.arguments));
                    site
                }
                // G251: an element is decided as the call it lowers to, one
                // argument (the props record it builds) against the
                // component's one parameter.
                (Some(view), _, Some(el)) => {
                    let site = element_signature_site(
                        el,
                        params.as_deref(),
                        view.types.type_map(),
                        &scope,
                        vtext,
                    );
                    out.insert("arguments".to_string(), json!(site.arguments));
                    out.insert("attributes".to_string(), json!(site.attributes));
                    site
                }
                (None, _, Some(el)) if matches!(change, Change::Arity) => {
                    element_arity_site(el, plan.kind, params.as_deref(), &scope)
                }
                _ => {
                    let read = ReadSite::of(fmodule, &tags, &span);
                    let (verdict, because, code, absent) =
                        occurrence_verdict(change, span.relation, read);
                    match test {
                        Some(region) if matches!(change, Change::Rename | Change::Remove) => {
                            test_site_gone(region, fresolved, &span, &entry.module_path)
                        }
                        _ => SiteVerdict {
                            verdict,
                            because: because.to_string(),
                            code,
                            absent,
                            arguments: Vec::new(),
                            attributes: Vec::new(),
                        },
                    }
                }
            };
            let line_text = ftext
                .get(..at.0 as usize)
                .and_then(|before| {
                    let from = before.rfind('\n').map_or(0, |n| n + 1);
                    let rest = &ftext[from..];
                    rest.lines().next()
                })
                .unwrap_or_default()
                .trim()
                .to_string();
            facts.push(SiteFact {
                read: (span.relation != Relation::Calls)
                    .then(|| ReadSite::of(fmodule, &tags, &span)),
                test: test.map(|region| {
                    let (start, end) = region.map(region.body.0, region.body.1).unwrap_or(at);
                    let text = vtext
                        .get(region.body.0 as usize..region.body.1 as usize)
                        .unwrap_or_default()
                        .to_string();
                    let (line, _) = index.position(ftext, start as usize);
                    TestSite {
                        owner: format!("{}::{}", entry.module_path, region.decl),
                        context: region.context.wire(),
                        nth: region.nth,
                        text,
                        path: display_path(root, fpath),
                        line,
                        range: range_json(&index, ftext, start, end),
                    }
                }),
                line_text,
            });
            entries.push(impact_entry(
                out,
                span.relation,
                site.verdict,
                &site.because,
                site.code,
                site.absent,
                search,
            ));
        }
    }
    if let Some((_, held, relation)) = edit_site {
        if let Some(search) = searches.iter_mut().find(|s| s.relation == relation) {
            search.excluded.push(held);
        }
    }
    (searches, entries, facts)
}

/// What the `change_behavior` walk needs from one site beyond its entry, one
/// per entry and in the same order.
struct SiteFact {
    /// What a non-applying occurrence is; `None` for a site that applies the
    /// name.
    read: Option<ReadSite>,
    /// The test the site sits in, or `None` for a site of the program.
    test: Option<TestSite>,
    /// The source line the site is on, trimmed, for a reason that quotes it.
    line_text: String,
}

/// One `@example` or `@doc` `glyph @run` fence, as the `examples` list of a
/// `change_behavior` answer names it.
struct TestSite {
    owner: String,
    context: &'static str,
    nth: usize,
    /// The test's own text, verbatim.
    text: String,
    path: String,
    line: u32,
    range: Value,
}

/// The classes of caller a `change_behavior` walk cannot reach, named on every
/// search it runs. Each one calls the function through something other than
/// its name, so no `CALLS` or `REFERENCES` edge leads to it: a caller reached
/// only that way is absent from the answer, and this is where it is accounted
/// for.
const BEHAVIOR_NOT_INDEXED: &[&str] = &[
    "a call through a function-typed record field, a function-typed parameter or an interface \
     method (dynamic dispatch). The value is read by name where it is stored or passed, which \
     is listed as `UNDETERMINED`; the call that later runs it names the field, the parameter \
     or the method, never the function, so the caller making it is not reached",
    "npm or TypeScript code calling back into Glyph (an express handler, a React callback). \
     No Glyph pass reads that code, so a caller on that side is not reached",
    "`main` being called by the runtime. Nothing in the project calls it, so the walk stops \
     there",
];

/// A test the example gate runs that the analysis could not read, as a
/// `not_indexed` line. Named one by one, because a site missing from the list
/// would otherwise read as no site at all (G506).
fn unread_test(root: &Path, fpath: &Path, module: &str, test: &glyph_db::UnreadTest) -> String {
    format!(
        "the {} number {} on `{module}::{}` in {}: {}",
        test.context.describe(),
        test.nth,
        test.decl,
        display_path(root, fpath),
        test.why
    )
}

/// What a rename or a removal does to a site inside a test (G506).
///
/// Measured rather than reasoned, on 0.1.178: the gate builds a copy of the
/// file with each test appended and stops on the copy's diagnostics, which
/// `glyph check` prints as they are and files under `E0403` in `--json`. A
/// bare name that no longer resolves is `E0103` there, in the declaring module
/// and in an importing one alike once its `import` line is repaired, for a
/// function, a `const` and a type argument. A namespace-qualified name
/// (`text.normalize(...)`) is `E0105`, from the import check on qualified
/// names. The gate runs only when the rest of the project compiles, which is
/// why the code is the one this site raises once every other site is repaired.
fn test_site_gone(
    region: &glyph_db::TestRegion,
    resolved: &glyph_resolver::ResolvedModule,
    span: &RelatedSpan,
    module: &str,
) -> SiteVerdict {
    let bare = resolved
        .resolutions
        .get(glyph_ast::Span::new(span.start, span.end))
        .is_some();
    let code = if bare { "E0103" } else { "E0105" };
    SiteVerdict {
        verdict: Verdict::WillFail,
        because: format!(
            "this site is in the {} on `{module}::{}`, which the example gate compiles as a \
             function appended to a copy of this file, and it spells a name the edit takes \
             away. The gate's build raises {code} here (`glyph check` fails with \"examples \
             did not compile\", filed under E0403 in `--json`) once the rest of the project \
             compiles, since the gate runs only then",
            region.context.describe(),
            region.decl
        ),
        code: Some(code),
        absent: "",
        arguments: Vec::new(),
        attributes: Vec::new(),
    }
}

/// What kind of site a non-applying occurrence is, which decides what is
/// true to say about it under an edit that keeps the name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReadSite {
    /// The name read as a value: `let b = width`, `apply(width)`.
    Value,
    /// A component element, `<Button>` or `<ui.Button>`. The checker compares
    /// its attributes against the props record rather than reading the name
    /// as a function value.
    Element,
    /// The binding token in `import m { Name }`, which brings the name into
    /// the module and uses it nowhere.
    ImportBinding,
}

impl ReadSite {
    /// The kind of the occurrence at `span` in `module`, given the file's
    /// component tags.
    fn of(
        module: &glyph_ast::Module,
        tags: &BTreeMap<(u32, u32), JsxTag>,
        span: &RelatedSpan,
    ) -> Self {
        if tags.contains_key(&(span.start, span.end)) {
            return ReadSite::Element;
        }
        let in_import = module.items.iter().any(|d| match d {
            glyph_ast::Decl::Import(im) => {
                im.span.start <= span.start && span.end <= im.span.end
            }
            _ => false,
        });
        if in_import {
            ReadSite::ImportBinding
        } else {
            ReadSite::Value
        }
    }
}

/// The element reason for an element whose attributes this file's element
/// table does not hold. `impact_occurrences` decides every element it finds
/// there under the two kinds that change a signature (`element_signature_site`,
/// `element_arity_site`), and the table is built by the same walk that files
/// the element's tags, so this is the answer for a site the walk and the
/// relation disagree about rather than one any program is expected to reach.
const ELEMENT_BECAUSE: &str = "this site is a JSX element, and the checker compares the \
     attributes it writes, and the required props it leaves out, against the component's \
     props record; impact could not read this element's attributes, so what the edit does \
     to it is not determined here";
const ELEMENT_ABSENT: &str = "the checker raises `E0211` at an element whose attribute does \
     not fit the props record or that leaves a required prop out, and `E0210` at an attribute \
     the record does not declare; whether this element draws one after the edit is not \
     computed";

/// The import-binding reason, for the two kinds that keep the name: an arity
/// edit and a parameter type edit (G250). Under a rename or a removal the
/// binding stops resolving, which `NAME_GONE` already says truthfully.
///
/// `SAFE` because every check that runs at an import line reads the import's
/// own spelling or the name, and none reads the declaration behind it. The
/// resolver audit behind that, check by check:
///
/// - `verify_imports` (E0105) looks each named import up in the module's
///   export set, and `module_exports` builds that set from names alone: a
///   symbol is in it when it is `pub` and a `fn`, `type`, `const`,
///   `component` or variant. The set holds no signature.
/// - `verify_local_imports` (E0104) resolves the module path.
/// - `collect_module_symbols` reads the path's shape (E0101) and interns the
///   local name the line binds, which is where a duplicate (E0100), a
///   reserved word (E0109) and a shadowed prelude name (E0110) are caught.
/// - The barrel-file rule (E0102) reads whether the module declares anything
///   besides imports.
/// - `module_lints` (E0106) reads whether this module references the name.
///
/// The typechecker walks past an `import` declaration and anchors nothing at
/// one. `tsc` checks an emitted `import { Button } from "./ui"` for the
/// export's existence and its value-or-type kind, and an edit to a function's
/// or a component's parameters changes neither. Measured by making each edit
/// on a real project (a parameter type changed, a parameter added, one
/// removed, on a `fn` and on a `component`) under `glyph check` with and
/// without `tsc`: the import line drew nothing in any of them.
const IMPORT_BECAUSE: &str = "this occurrence is the `import` that brings the name into the \
     module, and an import line is checked against the name alone: the resolver looks the \
     name up in the set of names the module exports, which holds a declaration's name when \
     it is `pub` and nothing else of it, and every other check at the line reads the \
     import's own spelling (its path, the local name it binds, whether this module uses it). \
     This edit keeps the name and its `pub`, so the line compiles after it as it does now. \
     The sites that use the binding are where the edit's effect lands, and they are listed \
     on their own";
const IMPORT_ABSENT: &str = "nothing is raised at this line: an `import` raises a diagnostic \
     about the declaration only when the name is gone or no longer `pub` (`E0105`), and this \
     edit does neither";

/// Why no code is named at a site under `change_behavior`.
const BEHAVIOR_ABSENT: &str = "a change that keeps the signature raises nothing at a call";

/// The import line under `change_behavior`: it names the function and runs
/// none of it.
const BEHAVIOR_IMPORT: &str = "this occurrence is the `import` that brings the name into the \
     module. An import binds the name and runs nothing, so no behaviour flows through it; the \
     sites that call the binding are listed on their own";

/// What one occurrence does under one change.
///
/// Every arm was run against the compiler rather than reasoned about. A name
/// that goes away is E0103 at each site that spells it; a parameter added to a
/// `fn` is E0213 where it is applied and nothing where it is read as a value.
/// A parameter type change at a site that applies the name is not decided
/// here: `impact_occurrences` dispatches that pair to `signature_type_site`,
/// which reads the arguments, so this function's `SignatureType` arm is only
/// ever reached for a site that reads the name.
///
/// `site` says what kind of non-applying occurrence this is. Under an edit
/// that keeps the name a value read stays undecided, since impact does not
/// follow a function value to the slot the checker compares it in; an import
/// binding is `SAFE`, since an import line reads the name and nothing else of
/// the declaration (G250); and a component element is decided before this
/// function is reached, from what it writes (G251), so the element arms here
/// answer only for an element the file's element table does not hold.
fn occurrence_verdict(
    change: &Change,
    relation: Relation,
    site: ReadSite,
) -> (Verdict, &'static str, Option<&'static str>, &'static str) {
    const NAME_GONE: &str = "this site spells a name the edit takes away, so it no longer \
                             resolves to anything";
    const CODES: &str = "a name the edit takes away stops resolving as E0103 in a module \
                         that names it directly and as E0105 at an importing module's \
                         `import` line, so which code lands here depends on where the site \
                         is";
    match change {
        Change::Rename | Change::Remove | Change::RemoveVariant { .. } => {
            (Verdict::WillFail, NAME_GONE, None, CODES)
        }
        // Not reachable: adding a variant introduces a name nothing can be
        // spelling yet, so no occurrence search is planned for it.
        Change::AddVariant { .. } => (
            Verdict::Undetermined,
            "a variant that does not exist yet has no occurrences to read",
            None,
            "no diagnostic follows from a name nothing spells",
        ),
        Change::Arity => match relation {
            Relation::Calls => (
                Verdict::WillFail,
                "this site applies the name to an argument list, and every parameter of a \
                 Glyph `fn` is required, so a list of a different length is counted against \
                 the new one",
                Some("E0213"),
                "",
            ),
            _ if site == ReadSite::Element => {
                (Verdict::NotIndexed, ELEMENT_BECAUSE, None, ELEMENT_ABSENT)
            }
            _ if site == ReadSite::ImportBinding => {
                (Verdict::Safe, IMPORT_BECAUSE, None, IMPORT_ABSENT)
            }
            _ => (
                Verdict::NotIndexed,
                "this site reads the name rather than applying it. The checker compares a \
                 function value's arity against the type its use context expects (G491), \
                 but impact does not decide this site: it does not follow the value to the \
                 slot it lands in",
                None,
                "E0204 or E0211 where the value lands if it no longer fits there; impact \
                 does not follow the value, so it cannot say which or whether",
            ),
        },
        // The walk in `impact_behavior` composes the verdict a site gets from
        // the path that reached it; this is the verdict of the one edge.
        Change::Behavior => match (relation, site) {
            (Relation::Calls, _) | (_, ReadSite::Element) => (
                Verdict::Absorbs,
                "this site calls the name, and a change that keeps the signature keeps it \
                 compiling while what it computes changes",
                None,
                BEHAVIOR_ABSENT,
            ),
            (_, ReadSite::ImportBinding) => (Verdict::Safe, BEHAVIOR_IMPORT, None, BEHAVIOR_ABSENT),
            _ => (
                Verdict::Undetermined,
                "this site reads the name as a value rather than calling it, and whether the \
                 value is called is not something this index follows",
                None,
                BEHAVIOR_ABSENT,
            ),
        },
        Change::SignatureType if site == ReadSite::Element => {
            (Verdict::NotIndexed, ELEMENT_BECAUSE, None, ELEMENT_ABSENT)
        }
        Change::SignatureType if site == ReadSite::ImportBinding => {
            (Verdict::Safe, IMPORT_BECAUSE, None, IMPORT_ABSENT)
        }
        Change::SignatureType => (
            Verdict::NotIndexed,
            "this site reads the name rather than applying it, so no argument is paired \
             with a parameter here. The checker compares a function value's parameter types \
             against the type its use context expects (G491), but impact does not decide \
             this site: it does not follow the value to the slot it lands in",
            None,
            "E0204 or E0211 where the value lands if it no longer fits there; impact does \
             not follow the value, so it cannot say which or whether",
        ),
    }
}

/// What one occurrence does under one change, with the reason composed rather
/// than fixed, for the kinds that decide below the site.
struct SiteVerdict {
    verdict: Verdict,
    because: String,
    code: Option<&'static str>,
    absent: &'static str,
    /// One entry per argument paired with a parameter, under
    /// `change_signature_type`; empty for every other kind. A JSX element's
    /// one entry is the props record it builds.
    arguments: Vec<Value>,
    /// A JSX element's written attributes under `change_signature_type`, one
    /// entry each, paired with the field of the props record the checker
    /// compares it against; empty for every other site.
    attributes: Vec<Value>,
}

/// The per-file reads `change_signature_type` needs and no other kind does.
struct SignatureView {
    /// Each callee identifier's span, with the spans of the arguments it is
    /// applied to.
    calls: BTreeMap<(u32, u32), Vec<glyph_ast::Span>>,
    /// The checker's type for every expression in the file.
    types: glyph_db::Types,
}

/// The callee's parameter list **as the calling module's checker sees it**,
/// which is the list the checker compared the call's arguments against.
///
/// The view depends on where the call is. In the declaring module the
/// signature lowers through `decl_ty`, and a type declared there is
/// `Ty::Named`. From any other module it lowers through `exported_fn`, which
/// renders the same type as `Ty::Imported`, and `Ty::Imported` is a type the
/// assignability relation declines to judge. Reading the signature from the
/// wrong side would put a call in a cell the checker never applies to it.
fn callee_params_as_seen_from(
    project: &Project,
    plan: &OccurrencePlan,
    caller: &ProjectFile,
) -> Option<Vec<FnParam>> {
    let db = &project.db;
    let name: glyph_ast::Ident = Arc::from(plan.name.as_str());
    let decl_ty = if caller.module_path == plan.module {
        glyph_db::decl_ty(db, caller.file, name)
    } else {
        let declaring = project
            .searched()
            .into_iter()
            .find(|(_, f)| f.module_path == plan.module)?
            .1
            .file;
        glyph_db::exported_fn(db, declaring, name)
    };
    match decl_ty.ty() {
        Ty::Fn { params, .. } => Some(params.clone()),
        _ => None,
    }
}

/// How the checker sees one argument at a call site, for the purpose of
/// comparing it against a parameter type. Each kind is a row of the table
/// `signature_type_cell` decides; a kind is distinct only where the checker's
/// rules treat it distinctly.
enum ArgKind {
    /// `string`, `number`, `bool` or `void`, with which one it is.
    ///
    /// Most cells do not read it: the change names no replacement, so the rule
    /// is about the two kinds and not about the two values. The pairing
    /// against a prelude container is the exception, because the rule deciding
    /// it (G216) is stated over `string`, `number` and `bool` and leaves
    /// `void` out, as every shape rule in the checker does.
    Primitive(Primitive),
    /// An application of one of the five prelude containers (`Option<T>`,
    /// `Result<T, E>`, `Array<T>`, `Record<K, V>`, `Nullable<T>`), with the
    /// container's name. None of the five has a scalar for a value whatever
    /// its arguments are, which is the whole of the rule that decides it
    /// (G216), so nothing here carries the arguments.
    PreludeContainer(&'static str),
    /// A `Ty::Named` whose declaration is in the calling module and whose body
    /// is a tagged union or a record: the shape the G201 rule reads.
    LocalUnionOrRecord,
    /// A generic application of one (`Tree<number>`). The G201 rule sees
    /// through the application; the by-name rule does not compare an
    /// application against a bare name.
    AppOfLocalUnionOrRecord,
    /// A `Ty::Named` the G201 rule does not read as a union or record: a body
    /// of another shape, or a name this module does not declare as a `type`.
    /// The string says which. An interface a sibling declares is this kind
    /// too, as `INTERFACE`: the checker reads its members across the module
    /// edge exactly as a local interface's (G541), so the table gives it the
    /// cells a local one gets and the verdict does not depend on which file
    /// declares it.
    NamedOther(&'static str),
    /// An application of an interface (`Cmp<number>`), this module's or a
    /// sibling's (G541). The checker reads it through its arguments (G461),
    /// so the cells for it ask the relation.
    AppOfInterface,
    /// `Ty::Imported`: a type declared in another module, with what the
    /// declaration at the end of its chain of second names is, read through
    /// the module's exports the way the checker reads it (G215, G226).
    Imported(NamedBody),
    /// A generic application over a `Ty::Imported` (`Tree<number>` with
    /// `Tree` imported). The G215 rule sees through the application; the
    /// by-declaration rule does not compare an application against a name.
    AppOfImported(NamedBody),
    /// `Ty::Unknown`, or no entry in the type map at all.
    Unknown,
    /// A structural record or a function value.
    Structural,
    /// A string-literal union (D30), however it is spelled: a `type Mode =
    /// "read" | "write"` of this module, one imported, an inline
    /// `"read" | "write"` annotation, and the one-literal type of a written
    /// string literal (G237). The checker compares these by literal set, so
    /// the cells for them ask the relation rather than restate a rule (G234).
    StringLiteralUnion,
    /// A pending value (D51): a call to an async callee that nothing awaits.
    /// The checker refuses it as an argument to every parameter (E0238), so
    /// the site fails as it stands, whatever the parameter becomes.
    Pending,
    /// `unknown` (D65): it stands only where `unknown` is declared, so the
    /// cell asks the relation, which refuses it against every type it
    /// decides (G325).
    Top,
    /// Everything else: a generic parameter, an application over a structural
    /// base or over a prelude type that is not one of the five containers,
    /// `never`.
    Other,
}

/// How the checker sees the parameter the argument is paired with.
enum ParamKind {
    Primitive(Primitive),
    /// `unknown`, the top type: the relation accepts every value there.
    Top,
    /// A declared type of the calling module (`Ty::Named`), with what its
    /// declaration body is, since the rule comparing a primitive against it
    /// is decided on the body. An interface a sibling declares is
    /// `Named(NamedBody::Other(INTERFACE))` too, for the reason
    /// `ArgKind::NamedOther` gives (G541).
    Named(NamedBody),
    /// A type declared in another module (`Ty::Imported`), with what the
    /// declaration at the end of its chain of second names is.
    Imported(NamedBody),
    /// A generic application over a `Ty::Imported`.
    AppOfImported(NamedBody),
    /// A generic application over a record this module declares
    /// (`Box<string>` with `type Box<T> = { value: T, }`). Its own kind for
    /// one cell: a structural record against it is compared field by field,
    /// as against the bare declaration. Every other argument kind meets it in
    /// the cell `Other` would have given.
    AppOfLocalRecord,
    /// An application of an interface (`Cmp<number>` with `interface
    /// Cmp<X>`), this module's or a sibling's (G541). Its own kind for one
    /// cell: the checker compares a value against the interface's members
    /// with each parameter replaced by its argument (G461), so the cell asks
    /// the relation.
    AppOfInterface,
    /// An application of one of the five prelude containers, with the
    /// container's name and its first type argument classified the same way.
    ///
    /// The name, because the rule deciding a primitive against a container
    /// turns on which container it is: four of the five refuse outright and
    /// `Nullable<T>` does not. The classified argument, because for
    /// `Nullable<T>` the checker asks the same question against `T` instead,
    /// so the cell for it is the cell one level in rather than a cell of its
    /// own. `inner` is `None` only for a container written with no argument at
    /// all, which no cell can decide.
    PreludeContainer {
        name: &'static str,
        inner: Option<Box<ParamKind>>,
        inner_ty: String,
    },
    /// A structural record or a function type written in the parameter's
    /// annotation. Kept apart from [`ParamKind::Other`] because the checker
    /// has a rule for two structural records, field by field with width
    /// subtyping, and the cell for it has to be reachable (G228). Which of
    /// the two shapes it is, and so whether that rule reads the pairing at
    /// all, is decided by the relation itself rather than by a second reading
    /// here: two function types are compared by kind, arity, parameters and
    /// return (G491), and the cell reports what the relation concluded.
    Structural,
    /// A string-literal union (D30) in the parameter's annotation, however it
    /// is spelled: a `type` of this module, one imported, or an inline
    /// `"read" | "write"`. Its own kind for the reason
    /// [`ArgKind::StringLiteralUnion`] is (G234).
    StringLiteralUnion,
    Other,
}

/// The declaration body behind a declared type, local (`Ty::Named`) or
/// imported (`Ty::Imported`), read the way the checker's
/// `declared_union_or_record_body` and `imported_union_or_record` read it:
/// the one distinction either draws against a primitive is whether the body
/// is a tagged union or a record, and the reverse direction draws one more,
/// whether that record has any field at all.
enum NamedBody {
    /// A tagged union, or a record with at least one field.
    UnionOrFieldedRecord,
    /// `type T = { }`. TypeScript lets a `string` satisfy the empty object
    /// type, so the checker deliberately compares a primitive against this
    /// body by nothing, while still comparing the body against a primitive.
    EmptyRecord,
    /// `type Mode = "read" | "write"` (D30). Its own kind since G234: the
    /// checker compares two of these by literal set, and a value of any other
    /// type against one by the question that type asks against `string`, so a
    /// body filed under `Other` said the checker had no rule where it has one.
    StringLiteralUnion,
    /// Any other body, or no `type` declaration this module can see. The
    /// string says which; `UNDECLARED` is the one the cells read back, since
    /// a name with no `type` declaration behind it is the one shape the
    /// checker's by-declaration rule across a module boundary declines.
    Other(&'static str),
}

/// The `NamedBody::Other` reason for a `Ty::Named` this module does not
/// declare as a `type`. A constant rather than a literal at its one write,
/// because one cell matches on it: the checker compares a local `type`
/// declaration against an imported union or record by declaration (G226),
/// and a name that is not a `type` declaration has none to compare.
const UNDECLARED: &str =
    "a name this module does not declare as a `type` (a prelude or stdlib name)";

/// The `NamedBody::Other` reason for an interface this module declares. Its
/// own constant because the cells read it back: a primitive or an array is
/// compared with an interface through its apparent members (G502), and an
/// interface's value against a primitive or an array (G460), so those
/// pairings ask the relation.
const INTERFACE: &str = "an interface";

/// What the module-local declaration behind `ty` is, for both classifiers, so
/// the argument side and the parameter side name a body the same way.
fn classify_named_body(
    ty: &Ty,
    module: &glyph_ast::Module,
    resolved: &ResolvedModule,
) -> NamedBody {
    use glyph_ast::TypeExpr;
    if is_local_interface(ty, module, resolved) {
        return NamedBody::Other(INTERFACE);
    }
    match local_type_body(ty, module, resolved) {
        Some(TypeExpr::Union { .. }) => NamedBody::UnionOrFieldedRecord,
        Some(TypeExpr::Record { fields, .. }) if fields.is_empty() => NamedBody::EmptyRecord,
        Some(TypeExpr::Record { .. }) => NamedBody::UnionOrFieldedRecord,
        Some(TypeExpr::Path { .. }) | Some(TypeExpr::Generic { .. }) => {
            NamedBody::Other("an alias for another type")
        }
        Some(TypeExpr::StringLiteralUnion { .. }) => NamedBody::StringLiteralUnion,
        Some(TypeExpr::Extern { .. }) => NamedBody::Other("an `extern_ts` body"),
        Some(TypeExpr::TypeOf { .. }) => NamedBody::Other("a `typeof` body"),
        Some(TypeExpr::Fn { .. }) => NamedBody::Other("a function type"),
        None => NamedBody::Other(UNDECLARED),
    }
}

/// What the declaration behind an imported name is, read the way the checker
/// reads it for the assignability relation: through the resolver the checker
/// ran with, along the sibling's own chain of second names to the end
/// (`imported_decl_chain_end`, the walk `imported_union_or_record` takes).
/// The body there is the export view's lowering, which is why the shapes are
/// named by `Ty` here and by `TypeExpr` in `classify_named_body`: a sibling's
/// `pub type Id = string` arrives as `Ty::Prim`, and its `extern_ts` or
/// `typeof` body as `Ty::Unknown`.
fn imported_body(decls: &dyn DeclTyResolver, module: &str, name: &str) -> NamedBody {
    let Some((_, _, decl)) = imported_decl_chain_end(decls, module, name) else {
        return NamedBody::Other(
            "a name its module does not export as a `type` (an interface, or a module this \
             project does not hold)",
        );
    };
    match &decl.body {
        Ty::Union { .. } => NamedBody::UnionOrFieldedRecord,
        Ty::Record { fields } if fields.is_empty() => NamedBody::EmptyRecord,
        Ty::Record { .. } => NamedBody::UnionOrFieldedRecord,
        Ty::Prim(_) => NamedBody::Other("an alias for a primitive"),
        Ty::StringLiteralUnion(_) => NamedBody::StringLiteralUnion,
        Ty::App { .. } => NamedBody::Other("an alias for a generic application"),
        Ty::Fn { .. } => NamedBody::Other("a function type"),
        Ty::Unknown => NamedBody::Other(
            "an `extern_ts` or `typeof` body, which its module's export view lowers to \
             `Unknown`",
        ),
        // No annotation lowers to a pending value (D51), so a declaration's
        // body is never one; it is named with the other shapes the rules here
        // do not read rather than left to a wildcard.
        Ty::Imported { .. }
        | Ty::Named { .. }
        | Ty::UnknownTop
        | Ty::Never
        | Ty::Param { .. }
        | Ty::LiteralJoin(_)
        | Ty::Pending(_) => NamedBody::Other("a body that is neither a tagged union nor a record"),
    }
}

/// The body of the module-local `type` declaration `ty` names, or `None` when
/// this file cannot see one. The same resolution the checker's
/// `local_type_decl` performs, which is the point: the answer here has to be
/// the checker's, not a guess at it.
fn local_type_body<'m>(
    ty: &Ty,
    module: &'m glyph_ast::Module,
    resolved: &ResolvedModule,
) -> Option<&'m glyph_ast::TypeExpr> {
    let Ty::Named { symbol, path } = ty else { return None };
    let sym = resolved.symbols.table.get(SymbolId(symbol.0))?;
    if path.len() != 1 || path.last().map(|n| n.as_ref()) != Some(sym.name.as_ref()) {
        return None;
    }
    let SymbolKind::Type { decl_idx } = sym.kind else { return None };
    let glyph_ast::Decl::Type(td) = module.items.get(decl_idx as usize)? else {
        return None;
    };
    Some(&td.body)
}

/// Whether `ty` names an interface this module declares, resolved the way
/// `local_type_body` resolves a `type`.
fn is_local_interface(ty: &Ty, module: &glyph_ast::Module, resolved: &ResolvedModule) -> bool {
    let Ty::Named { symbol, path } = ty else { return false };
    let Some(sym) = resolved.symbols.table.get(SymbolId(symbol.0)) else {
        return false;
    };
    if path.len() != 1 || path.last().map(|n| n.as_ref()) != Some(sym.name.as_ref()) {
        return false;
    }
    let SymbolKind::Type { decl_idx } = sym.kind else { return false };
    matches!(module.items.get(decl_idx as usize), Some(glyph_ast::Decl::Interface(_)))
}

/// The file-scope reads the `change_signature_type` table needs to classify a
/// type: the module and its resolution for a declared name, the project
/// resolver for an imported one, and the prelude for a container. One struct
/// rather than four parameters repeated at every hop, because every one of
/// them has to be the *calling* file's, and a call that passed three of the
/// four from one file and the fourth from another would answer about a scope
/// that does not exist.
struct CellScope<'a> {
    module: &'a glyph_ast::Module,
    resolved: &'a ResolvedModule,
    decls: &'a dyn DeclTyResolver,
    prelude: &'a Prelude,
}

fn classify_argument(ty: &Ty, scope: &CellScope<'_>) -> ArgKind {
    let CellScope {
        module,
        resolved,
        decls,
        prelude,
    } = scope;
    let decls: &dyn DeclTyResolver = *decls;
    // G315: the checker reads a transparent declaration as its body before
    // any rule reads a name, so the table classifies the body too.
    let expanded = glyph_typechecker::expand_transparent(module, resolved, prelude, decls, ty);
    let ty = &expanded;
    // Read before the `Ty::App` arm below: a prelude container's base is a
    // `Ty::Named` carrying a prelude symbol, so the arm that classifies an
    // application by its base would send it to `Other` and lose the one rule
    // that decides it.
    if let Some((name, _)) = prelude_container(prelude, ty) {
        return ArgKind::PreludeContainer(name);
    }
    match ty {
        Ty::Unknown => ArgKind::Unknown,
        Ty::Prim(p) => ArgKind::Primitive(*p),
        Ty::Imported { module: m, name } if imported_interface_chain_end(decls, m.as_str(), name).is_some() => {
            ArgKind::NamedOther(INTERFACE)
        }
        Ty::Imported { module: m, name } => {
            match imported_body(decls, m.as_str(), name) {
                NamedBody::StringLiteralUnion => ArgKind::StringLiteralUnion,
                body => ArgKind::Imported(body),
            }
        }
        // The G201 direction has no empty-record exclusion (`{}` is not a
        // `string` under tsc either), so both record shapes are one kind here.
        Ty::Named { .. } => match classify_named_body(ty, module, resolved) {
            NamedBody::UnionOrFieldedRecord | NamedBody::EmptyRecord => {
                ArgKind::LocalUnionOrRecord
            }
            NamedBody::StringLiteralUnion => ArgKind::StringLiteralUnion,
            NamedBody::Other(shape) => ArgKind::NamedOther(shape),
        },
        Ty::App { base, .. } => match base.as_ref() {
            Ty::Imported { module: m, name } if imported_interface_chain_end(decls, m.as_str(), name).is_some() => {
                ArgKind::AppOfInterface
            }
            Ty::Imported { module: m, name } => {
                ArgKind::AppOfImported(imported_body(decls, m.as_str(), name))
            }
            Ty::Named { .. } if is_local_interface(base, module, resolved) => {
                ArgKind::AppOfInterface
            }
            Ty::Named { .. } => match classify_named_body(base, module, resolved) {
                NamedBody::UnionOrFieldedRecord | NamedBody::EmptyRecord => {
                    ArgKind::AppOfLocalUnionOrRecord
                }
                // An application whose base is a string-literal union is not
                // a Glyph type; it reaches no rule of the relation either.
                NamedBody::StringLiteralUnion | NamedBody::Other(_) => ArgKind::Other,
            },
            _ => ArgKind::Other,
        },
        Ty::Record { .. } | Ty::Fn { .. } => ArgKind::Structural,
        // A join the binder formed (G648) is a string-literal set, as each
        // of its members is.
        Ty::StringLiteralUnion(_) | Ty::LiteralJoin(_) => ArgKind::StringLiteralUnion,
        Ty::Pending(_) => ArgKind::Pending,
        Ty::UnknownTop => ArgKind::Top,
        Ty::Never | Ty::Param { .. } | Ty::Union { .. } => ArgKind::Other,
    }
}

fn classify_parameter(ty: &Ty, scope: &CellScope<'_>) -> ParamKind {
    let CellScope {
        module,
        resolved,
        decls,
        prelude,
    } = scope;
    let decls: &dyn DeclTyResolver = *decls;
    // G315, as in `classify_argument`.
    let expanded = glyph_typechecker::expand_transparent(module, resolved, prelude, decls, ty);
    let ty = &expanded;
    // Before the `Ty::App` arm, for the reason `classify_argument` reads it
    // first.
    if let Some((name, args)) = prelude_container(prelude, ty) {
        let first = args.first();
        return ParamKind::PreludeContainer {
            name,
            inner: first.map(|t| Box::new(classify_parameter(t, scope))),
            inner_ty: first.map(display_ty).unwrap_or_default(),
        };
    }
    match ty {
        Ty::Prim(p) => ParamKind::Primitive(*p),
        Ty::UnknownTop => ParamKind::Top,
        Ty::StringLiteralUnion(_) => ParamKind::StringLiteralUnion,
        Ty::Named { .. } => match classify_named_body(ty, module, resolved) {
            NamedBody::StringLiteralUnion => ParamKind::StringLiteralUnion,
            body => ParamKind::Named(body),
        },
        Ty::Imported { module: m, name } if imported_interface_chain_end(decls, m.as_str(), name).is_some() => {
            ParamKind::Named(NamedBody::Other(INTERFACE))
        }
        Ty::Imported { module: m, name } => match imported_body(decls, m.as_str(), name) {
            NamedBody::StringLiteralUnion => ParamKind::StringLiteralUnion,
            body => ParamKind::Imported(body),
        },
        Ty::App { base, .. } => match base.as_ref() {
            Ty::Imported { module: m, name } if imported_interface_chain_end(decls, m.as_str(), name).is_some() => {
                ParamKind::AppOfInterface
            }
            Ty::Imported { module: m, name } => {
                ParamKind::AppOfImported(imported_body(decls, m.as_str(), name))
            }
            Ty::Named { .. } if is_local_interface(base, module, resolved) => {
                ParamKind::AppOfInterface
            }
            Ty::Named { .. } => match local_type_body(base, module, resolved) {
                Some(glyph_ast::TypeExpr::Record { .. }) => ParamKind::AppOfLocalRecord,
                _ => ParamKind::Other,
            },
            _ => ParamKind::Other,
        },
        Ty::Record { .. } | Ty::Fn { .. } => ParamKind::Structural,
        _ => ParamKind::Other,
    }
}

/// `string`, `number`, `bigint` or `bool`: the primitives the checker's shape rules
/// (a declared union or record, a structural record or function) are stated
/// against. `void` is left out of them, as it is in the checker.
fn is_concrete_scalar(p: Primitive) -> bool {
    matches!(p, Primitive::String | Primitive::Number | Primitive::Int | Primitive::BigInt | Primitive::Bool)
}

/// One cell of the `change_signature_type` table: what the checker does with
/// an argument of `arg` kind against a parameter of `param` kind, and why.
///
/// **Every cell was run against the checker before it was written.** The
/// change names no replacement type, so every verdict is a statement about
/// the argument: `WILL_FAIL` says the checker compares an argument of this
/// kind against the classes of parameter the reason names, so a replacement
/// in one of those classes that the argument does not satisfy is E0211 at
/// this site, and a replacement outside them is the `UNDETERMINED` cell of
/// this same table; `UNDETERMINED` says the checker has no rule for the
/// pairing as it stands, so a mismatch here is reported by nothing until
/// `tsc` reads the emitted TypeScript on a full `glyph build`, and the reason
/// names the missing rule. The rules, as the checker holds them in
/// `assign_incompatible` and `definitely_incompatible`:
///
/// - a primitive against a primitive is compared;
/// - two `Ty::Named` are compared by name;
/// - a declared union or record of the calling module against a concrete
///   scalar is compared, reading the declaration body (G201);
/// - a concrete scalar against a declared union, or a declared record with
///   at least one field, of the calling module is compared, reading the same
///   body (the reverse of G201); the zero-field record is excluded because
///   TypeScript lets a `string` satisfy `{}`;
/// - a prelude container (`Option`, `Result`, `Array`, `Record`, `Nullable`)
///   against a concrete scalar is compared, reading the container and never
///   its arguments, since none of the five has a scalar for a value however it
///   is filled in (G216);
/// - a concrete scalar against `Option`, `Result`, `Array` or `Record` is
///   compared the same way. Against `Nullable<T>` it is not: `Nullable<T>`
///   emits as `T | null` and a bare `T` is one of the two, so the checker asks
///   the same question one level in, against `T`, and the cell here is that
///   cell;
/// - a structural record or function against a concrete scalar is compared;
/// - an imported declaration is decided like a local one, through the
///   declaration at the end of its chain of second names as its module
///   exports it (`imported_incompatible`): an imported union or record, or
///   an application of one, against a concrete scalar (G215); a concrete
///   scalar against an imported union or fielded record, the zero-field
///   record excluded as locally; and a declaration against a declaration
///   across the boundary, compared by the address each chain ends at
///   (G226). An imported declaration whose exported body is not a union or
///   a record (a primitive alias, a string-literal union, an `extern_ts` or
///   `typeof` body, a generic application, an interface) is compared by
///   nothing, and a generic application against a bare name stays
///   undetermined as it does for two local names;
/// - `Ty::Unknown` and a generic parameter are declined on either side.
///
/// Three pairings are decided by asking the relation itself rather than by
/// restating a rule here (G228): a prelude container against a prelude
/// container, which the checker compares by arity, by base and by argument,
/// and a structural record against a structural record or against a declared
/// one, which it compares field by field through the whole relation with
/// width subtyping and TypeScript's weak-type rule. An application of an
/// interface this module declares, on either side, is asked the same way: the
/// checker compares a value against the interface's members with each type
/// parameter replaced by its argument (G461), member by member through the
/// whole relation. The rules recurse, so their answer
/// for one pairing is not a property of the two kinds and cannot be written as
/// a sentence about them. `decide` runs
/// [`glyph_typechecker::assignability`] on the two types the site actually
/// holds, which is the same call `glyph_assignable` makes, so the two tools
/// cannot answer differently about one pairing.
///
/// One function, one match, so when the checker gains a rule the cell that
/// changes is one arm here.
fn signature_type_cell(
    arg: &ArgKind,
    param: &ParamKind,
    arg_ty: &str,
    param_ty: &str,
    decide: &dyn Fn() -> Assignability,
) -> (Verdict, String) {
    use ArgKind as A;
    use ParamKind as P;
    let will_fail = |why: String| (Verdict::WillFail, int_article(why));
    let undetermined = |why: String| (Verdict::Undetermined, int_article(why));
    match (arg, param) {
        (A::Unknown, _) => undetermined(
            "the checker holds no type for this argument, so it is compared against \
             nothing, and only `tsc` on a full `glyph build` would see a mismatch here"
                .to_string(),
        ),
        // D51. The argument is refused before any parameter is consulted, so
        // no replacement makes the site compile and none makes it worse.
        (A::Pending, _) => will_fail(format!(
            "the argument is {arg_ty}: a call to an async function that is not awaited, and \
             the checker refuses a pending value as an argument to any parameter (E0238), so \
             this site fails as it stands, whatever `{param_ty}` is replaced with; `await` \
             the call"
        )),
        // G325, D65. An `unknown` argument stands only where `unknown` is
        // declared. Where it is declared the site compiles, and every
        // replacement the relation decides refuses it; anywhere else the
        // relation answers for the pairing as it stands, so the cell asks it
        // rather than restating which types it decides.
        (A::Top, P::Top) => will_fail(
            "`unknown` is assignable only to `unknown` (D65): the argument stands where              `unknown` is declared as the parameter stands, and a replacement the checker              reads (a primitive, a record, a tagged union, a container, a type parameter)              is E0211 here"
                .to_string(),
        ),
        (A::Top, _) => decided_cell(
            decide(),
            &format!(
                "`unknown` is assignable only to `unknown` (D65), so an `unknown` argument                  is compared against every declared type the checker reads. `{arg_ty}`                  against `{param_ty}` is that comparison"
            ),
            "The parameter is a type the checker does not read (an `extern_ts` or `typeof`              type, a package type, `Schema<T>` or `infer_output<S>`)",
            arg_ty,
            param_ty,
        ),
        // G234, the third pairing decided by asking the relation. A
        // string-literal union is compared by literal set in both directions
        // and, against anything else, by the question that type asks against
        // `string`; the rule reaches through a name, an import and a
        // `Nullable`, and the `string` half turns on where in a type the
        // pairing sits. None of that is a property of the two kinds, so the
        // cell runs the comparison the same way the container and structural
        // cells do rather than restating it, and `glyph_assignable` on the two
        // types answers from the same call.
        (A::StringLiteralUnion, _) | (_, P::StringLiteralUnion) => decided_cell(
            decide(),
            &format!(
                "a string-literal union (D30) is one side of this pairing, and the checker \
                 compares those by literal set: a value's set fits a declared set when \
                 every literal in it is one the declaration accepts, and a value of some \
                 other type is compared by the question that type asks against `string`. \
                 `{arg_ty}` against `{param_ty}` is that comparison"
            ),
            "The pairing is one the literal-set rule reads on neither side, and no other \
             rule of the relation reads it either",
            arg_ty,
            param_ty,
        ),
        // G461. An application of an interface is read through its
        // arguments: its members are the interface's with each parameter
        // replaced, and the checker compares a value against them member by
        // member through the whole relation, as it compares one against a
        // non-generic interface. The comparison recurses, so the cell asks it.
        (A::AppOfInterface, _) | (_, P::AppOfInterface) => decided_cell(
            decide(),
            &format!(
                "one side applies an interface, and the checker reads \
                 an application through its arguments (G461): its members are the \
                 interface's with each type parameter replaced by the argument, compared \
                 member by member through the whole relation. `{arg_ty}` against \
                 `{param_ty}` is that comparison"
            ),
            "The comparison refuses nothing here, and the relation never claims an \
             acceptance where an interface is declared, since it refuses nothing either for \
             a value whose members it cannot read",
            arg_ty,
            param_ty,
        ),
        // G268. `unknown` accepts every value, so the site compiles as it
        // stands, and what a replacement does is decided by the argument's
        // own rules. A primitive's are total over every class a replacement
        // can be in that the checker reads (a primitive, a tagged union, a
        // fielded record of this module), which is the cell beside this one.
        (A::Primitive(p), P::Top) if is_concrete_scalar(*p) => will_fail(format!(
            "`unknown` accepts a `{arg_ty}` as the parameter stands, and the checker compares \
             a primitive argument against a primitive parameter, and against a tagged union \
             or a record with at least one field declared in this module, so a replacement \
             primitive a `{arg_ty}` does not satisfy, or a replacement union or fielded \
             record of this module, is E0211 here"
        )),
        (_, P::Top) => undetermined(format!(
            "`unknown` accepts a `{arg_ty}` as the parameter stands, and whether the checker \
             compares one against a replacement depends on what the replacement is, which \
             this change does not name; this table decides that for a `string`, `number` or \
             `bool` argument only"
        )),
        (A::Primitive(_), P::Primitive(_)) => will_fail(format!(
            "the checker compares a primitive argument against a primitive parameter, and \
             against a tagged union or a record with at least one field declared in this \
             module, so a replacement primitive a `{arg_ty}` does not satisfy, or a \
             replacement union or fielded record of this module, is E0211 here"
        )),
        (A::Primitive(_), P::Named(NamedBody::UnionOrFieldedRecord)) => will_fail(format!(
            "`{param_ty}` is a tagged union or a record with at least one field declared in \
             this module, and the checker reads that declaration (the reverse of G201): a \
             `{arg_ty}` is never one, and it is compared the same way against a primitive, \
             so a replacement primitive a `{arg_ty}` does not satisfy, or a replacement \
             union or fielded record of this module, is E0211 here"
        )),
        (A::Primitive(_), P::Named(NamedBody::EmptyRecord)) => undetermined(format!(
            "`{param_ty}` is declared as a record with no fields, and the checker \
             deliberately compares a primitive against `type T = {{ }}` by nothing, since \
             TypeScript lets a `string` satisfy the empty object type; a `{arg_ty}` against \
             a replacement of that shape is reported by nothing here and only `tsc` on a \
             full `glyph build` would see a mismatch"
        )),
        // G502 and G460. A primitive or an array against an interface is
        // compared through the value's apparent members, and an interface's
        // value against a primitive or an array is refused because it is an
        // object. The member rule recurses through the relation, so the cell
        // asks it, as the container and structural cells do.
        (A::Primitive(p), P::Named(NamedBody::Other(INTERFACE))) if is_concrete_scalar(*p) => {
            interface_cell(decide(), arg_ty, param_ty)
        }
        (A::PreludeContainer("Array"), P::Named(NamedBody::Other(INTERFACE))) => {
            interface_cell(decide(), arg_ty, param_ty)
        }
        (A::NamedOther(INTERFACE), P::Primitive(p)) if is_concrete_scalar(*p) => {
            interface_cell(decide(), arg_ty, param_ty)
        }
        (A::NamedOther(INTERFACE), P::PreludeContainer { name: "Array", .. }) => {
            interface_cell(decide(), arg_ty, param_ty)
        }
        (A::Primitive(_), P::Named(NamedBody::Other(shape))) => undetermined(format!(
            "`{param_ty}` is declared as {shape}, and the rule comparing a primitive against \
             a declared type reads a tagged union or a record body, so a `{arg_ty}` against \
             it is compared by nothing here and only `tsc` on a full `glyph build` would see \
             a mismatch"
        )),
        (A::LocalUnionOrRecord | A::AppOfLocalUnionOrRecord, P::Primitive(p))
            if is_concrete_scalar(*p) =>
        {
            will_fail(format!(
                "`{arg_ty}` is a tagged union or record declared in this module, and the \
                 checker reads that declaration (G201): its value is never a `string`, a \
                 `number`, a `bigint` or a `bool`, so a replacement `string`, `number`, `bigint` or `bool` is \
                 E0211 here"
            ))
        }
        (A::LocalUnionOrRecord | A::AppOfLocalUnionOrRecord, P::Primitive(_)) => {
            undetermined(format!(
                "the rule deciding a declared union or record against a primitive (G201) \
                 leaves `void` out, so `{arg_ty}` against a `void` parameter is compared by \
                 nothing"
            ))
        }
        (A::LocalUnionOrRecord | A::NamedOther(_), P::Named(_)) => will_fail(format!(
            "`{arg_ty}` and `{param_ty}` are both declared types this module names, and the \
             checker compares them by name, so a replacement type declared in this module \
             under another name is E0211 here"
        )),
        (A::AppOfLocalUnionOrRecord, P::Named(_)) => undetermined(format!(
            "the checker compares a generic application `{arg_ty}` against a bare declared \
             name `{param_ty}` by nothing, so a replacement is reported by nothing here"
        )),
        (A::NamedOther(shape), P::Primitive(_)) => undetermined(format!(
            "`{arg_ty}` is declared as {shape}, and the one rule deciding a declared type \
             against a primitive (G201) reads a tagged union or a record body, so a \
             replacement primitive is compared against nothing here"
        )),
        // A primitive against an imported declaration: the reverse direction,
        // read through the module's exports (G215).
        (
            A::Primitive(_),
            P::Imported(NamedBody::UnionOrFieldedRecord)
            | P::AppOfImported(NamedBody::UnionOrFieldedRecord),
        ) => will_fail(format!(
            "`{param_ty}` is a tagged union or a record with at least one field declared in \
             another module, and the checker reads that declaration through the module's \
             exports (G215, the reverse direction): a `{arg_ty}` is never one, and it is \
             compared the same way against a primitive, so a replacement primitive a \
             `{arg_ty}` does not satisfy, or a replacement union or fielded record declared \
             here or imported, is E0211 here"
        )),
        (A::Primitive(_), P::Imported(NamedBody::EmptyRecord) | P::AppOfImported(NamedBody::EmptyRecord)) => {
            undetermined(format!(
                "`{param_ty}` is declared in another module as a record with no fields, and \
                 the checker deliberately compares a primitive against `type T = {{ }}` by \
                 nothing wherever it is declared, since TypeScript lets a `string` satisfy \
                 the empty object type; a `{arg_ty}` against a replacement of that shape is \
                 reported by nothing here and only `tsc` on a full `glyph build` would see a \
                 mismatch"
            ))
        }
        (A::Primitive(_), P::Imported(NamedBody::Other(shape)) | P::AppOfImported(NamedBody::Other(shape))) => {
            undetermined(format!(
                "`{param_ty}` is declared in another module as {shape}, and the rule comparing \
                 a primitive against an imported declaration (G215) reads a tagged union or a \
                 record at the end of the declaration's chain of names, so a `{arg_ty}` \
                 against it is compared by nothing here and only `tsc` on a full `glyph \
                 build` would see a mismatch"
            ))
        }
        // A local declaration against an imported one: compared by
        // declaration (G226), which needs a `type` declaration on the local
        // side and a union or record at the end of the imported chain.
        (A::NamedOther(shape @ (UNDECLARED | INTERFACE)), P::Imported(_) | P::AppOfImported(_)) => undetermined(format!(
            "`{arg_ty}` is {shape}, and the checker compares a local name against an \
             imported declaration only when the name is a `type` this module declares \
             (G226), so a replacement is compared against nothing here"
        )),
        (
            A::LocalUnionOrRecord | A::NamedOther(_),
            P::Imported(NamedBody::UnionOrFieldedRecord | NamedBody::EmptyRecord),
        ) => will_fail(format!(
            "`{arg_ty}` is a type this module declares and `{param_ty}` is a tagged union or \
             record declared in another module; the checker compares the two by the \
             declaration each resolves to (G226), so a replacement union or record declared \
             under another name, here or in another module, is E0211 here"
        )),
        (A::LocalUnionOrRecord | A::NamedOther(_), P::Imported(NamedBody::Other(shape))) => {
            undetermined(format!(
                "the parameter's type `{param_ty}` is declared in another module as {shape}, \
                 and the checker compares a declaration of this module against an imported \
                 one only when the imported declaration is a tagged union or a record at the \
                 end of its chain of names (G226), so a replacement is compared against \
                 nothing here"
            ))
        }
        (
            A::LocalUnionOrRecord | A::NamedOther(_) | A::AppOfLocalUnionOrRecord,
            P::AppOfImported(_),
        )
        | (A::AppOfLocalUnionOrRecord, P::Imported(_)) => undetermined(format!(
            "the checker compares a generic application against a bare declared name by \
             nothing, for `{arg_ty}` against `{param_ty}` as for two local names, so a \
             replacement is reported by nothing here"
        )),
        // An imported declaration as the argument (G215, G226).
        (
            A::Imported(NamedBody::UnionOrFieldedRecord | NamedBody::EmptyRecord)
            | A::AppOfImported(NamedBody::UnionOrFieldedRecord | NamedBody::EmptyRecord),
            P::Primitive(p),
        ) if is_concrete_scalar(*p) => will_fail(format!(
            "`{arg_ty}` is a tagged union or record declared in another module, and the \
             checker reads that declaration through the module's exports, following its \
             chain of second names to the end (G215): its value is never a `string`, a \
             `number`, a `bigint` or a `bool`, so a replacement `string`, `number`, `bigint` or `bool` is E0211 \
             here"
        )),
        (
            A::Imported(NamedBody::UnionOrFieldedRecord | NamedBody::EmptyRecord)
            | A::AppOfImported(NamedBody::UnionOrFieldedRecord | NamedBody::EmptyRecord),
            P::Primitive(_),
        ) => undetermined(format!(
            "the rule deciding an imported union or record against a primitive (G215) \
             leaves `void` out, as the local rule does, so `{arg_ty}` against a `void` \
             parameter is compared by nothing"
        )),
        (A::Imported(NamedBody::Other(shape)) | A::AppOfImported(NamedBody::Other(shape)), _) => {
            undetermined(format!(
                "`{arg_ty}` is declared in another module as {shape}, and the checker \
                 compares an imported declaration only when the declaration at the end of \
                 its chain of names is a tagged union or a record (G215, G226), so a \
                 replacement is compared against nothing here and only `tsc` on a full \
                 `glyph build` would see a mismatch"
            ))
        }
        (A::Imported(_), P::Named(_)) => will_fail(format!(
            "`{arg_ty}` is a tagged union or record declared in another module and \
             `{param_ty}` is a type this module declares; the checker compares the two by \
             the declaration each resolves to (G226), so a replacement type declared in this \
             module, or a union or record imported from elsewhere, is E0211 here"
        )),
        (A::Imported(_), P::Imported(NamedBody::UnionOrFieldedRecord | NamedBody::EmptyRecord)) => {
            will_fail(format!(
                "`{arg_ty}` and `{param_ty}` are declarations read through their modules' \
                 exports, and the checker compares them by the module and name each chain of \
                 second names ends at (G226), so a replacement union or record declared under \
                 another name, here or in another module, is E0211 here"
            ))
        }
        (A::Imported(_), P::Imported(NamedBody::Other(shape))) => undetermined(format!(
            "the parameter's type `{param_ty}` is declared in another module as {shape}, and \
             the checker compares two imported declarations only when both are a tagged \
             union or a record at the end of their chains of names (G226), so a replacement \
             is compared against nothing here"
        )),
        (A::Imported(_), P::AppOfImported(_)) | (A::AppOfImported(_), P::Named(_) | P::Imported(_) | P::AppOfImported(_)) => {
            undetermined(format!(
                "the checker compares a generic application against a bare declared name by \
                 nothing, for `{arg_ty}` against `{param_ty}` as for two local names, so a \
                 replacement is reported by nothing here"
            ))
        }
        (
            A::Imported(_) | A::AppOfImported(_),
            P::Other | P::AppOfLocalRecord | P::Structural | P::PreludeContainer { .. },
        ) => undetermined(format!(
            "the parameter's type `{param_ty}` is neither a primitive nor a declared name (an \
             application of a prelude type, a structural record or a function type), and the \
             checker compares an imported declaration only against a primitive or a declared \
             union or record (G215, G226), so a replacement is compared against nothing here"
        )),
        // G216, forward. The container is read, its arguments are not.
        (A::PreludeContainer(container), P::Primitive(p)) if is_concrete_scalar(*p) => {
            will_fail(format!(
                "`{arg_ty}` applies the prelude `{container}`, and the checker reads the \
                 container rather than its arguments (G216): an `Option` or a `Result` \
                 emits as a tagged object, an `Array` as a JavaScript array, a `Record` as \
                 a plain object and a `Nullable<T>` as `T | null`, so none of them is a \
                 `string`, a `number`, a `bigint` or a `bool` however it is filled in, and a \
                 replacement `string`, `number`, `bigint` or `bool` is E0211 here"
            ))
        }
        (A::PreludeContainer(_), P::Primitive(_)) => undetermined(format!(
            "the rule deciding a prelude container against a primitive (G216) is stated \
             over `string`, `number` and `bool` and leaves `void` out, as every shape rule \
             in the checker does, so `{arg_ty}` against a `void` parameter is compared by \
             nothing"
        )),
        // G216, backward. `Nullable<T>` is the one of the five the checker does
        // not decide against the container, because a bare `T` is one half of
        // what `T | null` emits to. The question is asked again against `T`, so
        // this cell is the cell one level in.
        (
            A::Primitive(p),
            P::PreludeContainer {
                name: "Nullable",
                inner: Some(inner),
                inner_ty,
            },
        ) if is_concrete_scalar(*p) => {
            // `decide` travels unchanged and is never called from here: the
            // two arms that read it need a container or a structural argument,
            // and this arm's guard is a primitive one.
            let (verdict, inner_why) =
                signature_type_cell(arg, inner, arg_ty, inner_ty, decide);
            (
                verdict,
                format!(
                    "`{param_ty}` applies the prelude `Nullable`, which emits as `T | null` \
                     (D45), so the checker does not decide a primitive against the \
                     container: a bare `T` is one of the two values it holds. It asks the \
                     same question one level in, against `{inner_ty}` (G216), and the \
                     verdict here is that pairing's: {inner_why}"
                ),
            )
        }
        (A::Primitive(p), P::PreludeContainer { name, .. }) if is_concrete_scalar(*p) => {
            will_fail(format!(
                "`{param_ty}` applies the prelude `{name}`, whose emitted value is a tagged \
                 object, a JavaScript array or a plain object rather than a scalar, and the \
                 checker reads the container rather than its arguments (G216): a \
                 `{arg_ty}` is never one, so a replacement `Option`, `Result`, `Array` or \
                 `Record` application is E0211 here"
            ))
        }
        (A::Primitive(_), P::PreludeContainer { .. }) => undetermined(format!(
            "the rule deciding a primitive against a prelude container (G216) is stated \
             over `string`, `number` and `bool` and leaves `void` out, so a `{arg_ty}` \
             argument against `{param_ty}` is compared by nothing"
        )),
        (A::Structural, P::Primitive(p)) if is_concrete_scalar(*p) => will_fail(format!(
            "`{arg_ty}` is a record or function value, which is never a `string`, a `number` \
             or a `bool`, and the checker compares the two shapes, so a replacement \
             `string`, `number`, `bigint` or `bool` is E0211 here"
        )),
        // G228, the two pairings the checker reads and this table used to say
        // it had no rule for. Both rules recurse, so neither answer is a
        // property of the two kinds, and the cell asks the relation.
        (A::PreludeContainer(_), P::PreludeContainer { .. }) => decided_cell(
            decide(),
            &format!(
                "`{arg_ty}` and `{param_ty}` both apply a prelude container, and the checker \
                 compares two generic applications by arity, by base and by argument"
            ),
            "One of the pairings inside the two applications is a shape no rule of the \
             relation reads, so the comparison neither accepts nor refuses it",
            arg_ty,
            param_ty,
        ),
        // A structural record against a declared one, local, imported,
        // generic or a second name for one. The checker compares it field by
        // field through the whole relation, with TypeScript's weak-type rule,
        // against the field set the declaration holds, and the relation's
        // accepting face is that same comparison, so the cell asks it rather
        // than restating it, as the two structural cells below do.
        (
            A::Structural,
            P::Named(_) | P::Imported(_) | P::AppOfImported(_) | P::AppOfLocalRecord,
        ) => decided_cell(
            decide(),
            &format!(
                "`{arg_ty}` is written structurally and `{param_ty}` is a declared type, and \
                 the checker compares a structural record against the fields the declared \
                 record holds, field by field through the whole relation with width \
                 subtyping, and refuses one that shares no field with a record whose \
                 fields are all optional"
            ),
            "The declared type has no field set the comparison reads (a tagged union, an \
             interface, an `extern_ts` body), or a field pairing inside it is one no rule \
             reads, so the comparison neither accepts nor refuses it",
            arg_ty,
            param_ty,
        ),
        (A::Structural, P::Structural) => decided_cell(
            decide(),
            &format!(
                "`{arg_ty}` and `{param_ty}` are both written structurally, and the checker \
                 compares two structural records field by field with width subtyping, \
                 reading `optional` on each side, and two function types by kind, by \
                 arity, by each parameter contravariantly and by the return (G491)"
            ),
            "The comparison neither accepts nor refuses this pairing. For two function \
             types that is a generic function value whose type parameters the declared \
             type does not bind, or a `void` return where a value is declared, which it \
             skips",
            arg_ty,
            param_ty,
        ),
        _ => undetermined(format!(
            "the checker has no rule comparing a `{arg_ty}` argument against a `{param_ty}` \
             parameter, so a replacement is compared against nothing here that Glyph \
             reports"
        )),
    }
}

/// The `change_signature_type` cell for one value type against one declared
/// type: a call argument against its parameter, and a JSX attribute against
/// the props field the checker reads it against. Both go through here, so one
/// pairing has one verdict at an argument and at an attribute (G268); they
/// used to be decided by two different functions, and `number` against
/// `unknown` was `UNDETERMINED` at `take(5)` and `WILL_FAIL` at `<Box x={n} />`.
///
/// `found` is `None` when the checker holds no type for the value.
fn pairing_cell(found: Option<&Ty>, expected: &Ty, scope: &CellScope<'_>) -> (Verdict, String) {
    let _spelling = glyph_typechecker::IssueSpelling::for_module(scope.resolved);
    let kind = match found {
        Some(ty) => classify_argument(ty, scope),
        None => ArgKind::Unknown,
    };
    let found_ty = found.map(display_ty).unwrap_or_else(|| "?".to_string());
    // The relation is asked lazily: it builds a lowerer and a scratch type
    // map per call, and only some cells of the table read it.
    let decide = || match found {
        Some(ty) => glyph_typechecker::assignability(
            scope.module,
            scope.resolved,
            scope.prelude,
            scope.decls,
            ty,
            expected,
        ),
        None => Assignability::NoRule,
    };
    signature_type_cell(
        &kind,
        &classify_parameter(expected, scope),
        &found_ty,
        &display_ty(expected),
        &decide,
    )
}

/// The cell for a primitive or an array against an interface, or an
/// interface against a primitive or an array (G502, G460), decided by running
/// the relation.
fn interface_cell(answer: Assignability, arg_ty: &str, param_ty: &str) -> (Verdict, String) {
    decided_cell(
        answer,
        &format!(
            "one side is an interface and the other a primitive or an array, and the checker \
             compares a primitive or an array with an interface through the value's apparent \
             members, read from TypeScript's library (G502), and refuses an interface's value \
             where a primitive or an array is declared, since it is an object (G460). \
             `{arg_ty}` against `{param_ty}` is that comparison"
        ),
        "A member the interface declares is one the library table gives the value no type \
         for, so the comparison neither accepts nor refuses it",
        arg_ty,
        param_ty,
    )
}

/// One cell decided by the checker's own assignability relation rather than by
/// a sentence written here (G228).
///
/// `rule` names the comparison the relation ran, and it is stated the same way
/// in all three answers, because what changes between them is what the
/// comparison concluded and not which comparison it was.
///
/// The two verdicts, and why an accepted pairing is `WILL_FAIL` rather than
/// `SAFE`.
///
/// `change_signature_type` names no replacement type. So an argument the
/// relation reads in full is an argument the compiler will catch when the
/// parameter's type is replaced by one the argument does not satisfy, whether
/// the relation accepts the pairing standing today or refuses it, and that is
/// what `WILL_FAIL` means under this change everywhere else in the table. An
/// accepted pairing is not a proof that the site survives the edit: in a
/// project that compiles, every pairing is accepted, so `SAFE` here would be
/// true of every argument of every call and prove nothing about the change.
/// It read as one, which is the cost the 0.1.123 review measured: an agent
/// planning `string` to `number` got `SAFE` for `f("x")` and `WILL_FAIL` for
/// `f(s)` under one edit on one function, and would repair only the second.
///
/// The verdicts the table states as a sentence about two kinds and the
/// verdicts it reads off the relation are therefore the same two words for the
/// same two facts: the relation reads this pairing, or it does not.
/// `glyph_assignable` keeps `COMPATIBLE` for the acceptance, because it is
/// asked about two types with no site and no edit in the question, and the two
/// tools still run one call and cannot disagree about what the relation
/// concluded.
fn decided_cell(
    answer: Assignability,
    rule: &str,
    no_rule: &'static str,
    arg_ty: &str,
    param_ty: &str,
) -> (Verdict, String) {
    let (verdict, why) = decided_cell_text(answer, rule, no_rule, arg_ty, param_ty);
    (verdict, int_article(why))
}

/// The sentences here write "a `{ty}`"; an `int` (record 254) takes "an".
/// Only the word "a" is rewritten, never the tail of a longer word.
fn int_article(why: String) -> String {
    const FROM: &str = "a `int`";
    let mut out = String::with_capacity(why.len() + 4);
    let mut rest = why.as_str();
    while let Some(i) = rest.find(FROM) {
        let word_start = out
            .chars()
            .chain(rest[..i].chars())
            .last()
            .is_none_or(|c| !c.is_alphanumeric() && c != '_');
        out.push_str(&rest[..i]);
        out.push_str(if word_start { "an `int`" } else { FROM });
        rest = &rest[i + FROM.len()..];
    }
    out.push_str(rest);
    out
}

fn decided_cell_text(
    answer: Assignability,
    rule: &str,
    no_rule: &'static str,
    arg_ty: &str,
    param_ty: &str,
) -> (Verdict, String) {
    match answer {
        Assignability::Incompatible => (
            Verdict::WillFail,
            format!(
                "{rule}. That comparison refuses a `{arg_ty}` value where a `{param_ty}` is \
                 declared, so this site is E0211 as it stands and under every replacement \
                 the same comparison refuses. `glyph_assignable` on the two types answers \
                 WILL_FAIL from this call"
            ),
        ),
        Assignability::Compatible { .. } => (
            Verdict::WillFail,
            format!(
                "{rule}. That comparison accepts a `{arg_ty}` value where a `{param_ty}` is \
                 declared, and the rule is total over this shape, so a replacement it does \
                 not accept is E0211 here. `glyph_assignable` on the two types answers \
                 COMPATIBLE from this call, which is what the acceptance is called when the \
                 question is about two types rather than about an edit"
            ),
        ),
        Assignability::NoRule => (
            Verdict::Undetermined,
            format!(
                "{rule}. {no_rule}, so a `{arg_ty}` against `{param_ty}` is reported by \
                 nothing here and only `tsc` on a full `glyph build` would see a mismatch. \
                 `glyph_assignable` on the two types answers UNDETERMINED from this call"
            ),
        ),
    }
}

/// What one call site does under `change_signature_type`: each argument the
/// call pairs with a parameter is one cell of `signature_type_cell`, and the
/// site is the weakest of them. `WILL_FAIL` only when every pairing is one the
/// checker compares, because the change names no parameter, so a site with one
/// uncompared pairing may be the site the change slips past.
fn signature_type_site(
    args: &[glyph_ast::Span],
    params: Option<&[FnParam]>,
    types: &TypeMap,
    scope: &CellScope<'_>,
    text: &str,
) -> SiteVerdict {
    let _spelling = glyph_typechecker::IssueSpelling::for_module(scope.resolved);
    const ABSENT: &str = "Glyph raises none for the pairing named in `because`; `tsc` on the \
                          emitted TypeScript is what would report it, on a full `glyph build`";
    let undetermined = |because: String, arguments: Vec<Value>| SiteVerdict {
        verdict: Verdict::Undetermined,
        because,
        code: None,
        absent: ABSENT,
        arguments,
        attributes: Vec::new(),
    };
    let Some(params) = params else {
        return undetermined(
            "the callee's signature did not lower to a function type, so no parameter is \
             paired with an argument at this site"
                .to_string(),
            Vec::new(),
        );
    };
    if args.is_empty() || params.is_empty() {
        return undetermined(
            "the call pairs no argument with a parameter, so no parameter type is compared \
             at this site; a return-type change reaching what the call's result flows into \
             is a class this relation does not hold"
                .to_string(),
            Vec::new(),
        );
    }
    let mut arguments = Vec::new();
    let mut reasons = Vec::new();
    let mut all_compared = true;
    for (ordinal, (span, param)) in args.iter().zip(params.iter()).enumerate() {
        let source = text
            .get(span.start as usize..span.end as usize)
            .unwrap_or_default();
        let ty = types.get(*span);
        let arg_ty = display_ty(ty);
        let param_ty = display_ty(&param.ty);
        let (verdict, rule) =
            pairing_cell(types.has_entry(*span).then_some(ty), &param.ty, scope);
        let param_name = param.name.as_deref().unwrap_or("_");
        let because = format!(
            "argument {} (`{source}`, `{arg_ty}`) against parameter `{param_name}: {param_ty}`: \
             {rule}",
            ordinal + 1
        );
        // One meaning across the table: an argument whose pairing the relation
        // reads in full is `WILL_FAIL`, whether the cell states the rule or
        // runs it, and an argument with no rule is `UNDETERMINED`.
        all_compared &= matches!(verdict, Verdict::WillFail);
        arguments.push(json!({
            "ordinal": ordinal + 1,
            "source": source,
            "type": arg_ty,
            "parameter": param_name,
            "parameter_type": param_ty,
            "verdict": verdict.wire(),
            "because": because,
        }));
        reasons.push(because);
    }
    if args.len() != params.len() {
        reasons.push(format!(
            "the call passes {} arguments to {} parameters, which is E0213 already, and the \
             pairs above are read by position",
            args.len(),
            params.len()
        ));
    }
    let because = reasons.join("; ");
    if all_compared {
        SiteVerdict {
            verdict: Verdict::WillFail,
            because: format!(
                "every argument at this site is paired with a parameter the relation reads \
                 in full, so a replacement parameter type any of those pairings does not \
                 accept is E0211 here. The pairings: {because}"
            ),
            code: Some("E0211"),
            absent: "",
            arguments,
            attributes: Vec::new(),
        }
    } else {
        undetermined(because, arguments)
    }
}

/// One component element as impact reads it: what it writes into the props
/// object its `__glyph_el` call receives (D86), children included.
#[derive(Clone)]
struct ElementProps {
    /// Every attribute but `key`, which is React's own (it lives on
    /// `Attributes`, not on the props type) and which the checker never
    /// compares against the props record.
    attrs: Vec<ElementAttr>,
    /// Whether the element spreads an object into its props.
    spread: bool,
    /// Whether it has a child the emitter passes on: an element, an
    /// expression, or text other than the whitespace it drops (a run of
    /// spaces with a line break in it, see `glyph_ast::jsx_text_value`).
    children: bool,
    /// The source from the first attribute to the last, when it writes any.
    written: Option<(u32, u32)>,
}

#[derive(Clone)]
struct ElementAttr {
    name: String,
    value: ElementAttrValue,
    span: glyph_ast::Span,
}

#[derive(Clone)]
enum ElementAttrValue {
    /// `label="go"`: the one-literal union `"go"`, which is the type the
    /// checker gives the attribute (G237, G240).
    Literal(String),
    /// `label={expr}`, typed by the expression's entry in the type map.
    Expr(glyph_ast::Span),
    /// Children written between the tags whose type the checker does not
    /// hold: an element, or two or more children, which the emitter writes
    /// as one array (D86).
    Unheld,
}

/// Every component element of `module`, filed under each name segment of its
/// opening tag, which is where the occurrence relation records it: the whole
/// name for `<Button>`, `Button` for `<ui.Button>` and `<u.Button>`.
fn component_elements(module: &glyph_ast::Module) -> BTreeMap<(u32, u32), ElementProps> {
    use glyph_ast::{JsxAttr, JsxChild};
    let mut out = BTreeMap::new();
    visit_component_elements(module, &mut |el| {
        let mut attrs = Vec::new();
        let mut spread = false;
        let mut written: Option<(u32, u32)> = None;
        for attr in &el.attrs {
            let span = match attr {
                JsxAttr::String { span, .. }
                | JsxAttr::Expr { span, .. }
                | JsxAttr::Positional { span, .. }
                | JsxAttr::Pattern { span, .. }
                | JsxAttr::Spread { span, .. } => *span,
            };
            written = Some(match written {
                Some((start, _)) => (start, span.end),
                None => (span.start, span.end),
            });
            match attr {
                JsxAttr::String { name, .. } | JsxAttr::Expr { name, .. }
                    if name.as_ref() == "key" => {}
                JsxAttr::String { name, value, span } => attrs.push(ElementAttr {
                    name: name.to_string(),
                    value: ElementAttrValue::Literal(value.clone()),
                    span: *span,
                }),
                JsxAttr::Expr { name, value, span } => attrs.push(ElementAttr {
                    name: name.to_string(),
                    value: ElementAttrValue::Expr(value.span()),
                    span: *span,
                }),
                JsxAttr::Spread { .. } => spread = true,
                JsxAttr::Positional { .. } | JsxAttr::Pattern { .. } => {}
            }
        }
        let children = el.children.iter().any(|c| match c {
            JsxChild::Text { content, .. } => {
                let blank = content.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r'));
                !(blank && content.contains(['\n', '\r']))
            }
            JsxChild::Element(_) | JsxChild::Expr(_) => true,
        });
        // Children written between the tags are the props object's `children`
        // field (D86), typed as the checker types them: a lone `{expr}` by its
        // entry, lone text as the literal it spells, anything else unheld.
        let kids: Vec<&JsxChild> = el
            .children
            .iter()
            .filter(|c| match c {
                JsxChild::Text { content, .. } => !glyph_ast::jsx_text_value(content).is_empty(),
                JsxChild::Element(e) => e.kind() != glyph_ast::JsxKind::Else,
                JsxChild::Expr(_) => true,
            })
            .collect();
        let child_span = |c: &JsxChild| match c {
            JsxChild::Text { span, .. } => *span,
            JsxChild::Element(e) => e.span,
            JsxChild::Expr(e) => e.span(),
        };
        if let (Some(first), Some(last)) = (kids.first(), kids.last()) {
            let value = match kids.as_slice() {
                [JsxChild::Expr(e)] => ElementAttrValue::Expr(e.span()),
                [JsxChild::Text { content, .. }] => {
                    ElementAttrValue::Literal(glyph_ast::jsx_text_value(content).to_string())
                }
                _ => ElementAttrValue::Unheld,
            };
            attrs.push(ElementAttr {
                name: "children".to_string(),
                value,
                span: child_span(first).join(child_span(last)),
            });
        }
        let props = ElementProps {
            attrs,
            spread,
            children,
            written,
        };
        for segment in &el.name_segments {
            out.insert((segment.start, segment.end), props.clone());
        }
    });
    out
}

/// The type the checker gives one written attribute: the one-literal union a
/// `name="literal"` spells, and the type map's entry for a `name={expr}`.
/// `None` for an expression with no entry, which the cells read as a type the
/// checker does not hold.
fn element_attr_ty(attr: &ElementAttr, types: &TypeMap) -> Option<Ty> {
    match &attr.value {
        ElementAttrValue::Literal(value) => Some(Ty::StringLiteralUnion(vec![value.clone()])),
        ElementAttrValue::Expr(span) => types.has_entry(*span).then(|| types.get(*span).clone()),
        ElementAttrValue::Unheld => None,
    }
}

/// What one JSX element does under `change_signature_type` (G251).
///
/// `<Button label="go" />` lowers to `__glyph_el(Button, { label: "go" })`
/// (D86), so the element is a call passing one argument, the props record
/// it builds, and it is decided as that call is: the record against the
/// component's one parameter through `signature_type_cell`, the same cell a
/// call argument written `{ label: "go" }` gets, under the same meaning of
/// each verdict. So the element and the call it lowers to answer alike by
/// construction, and a change to a cell changes both.
///
/// The record is what the checker reads at the element (G240): each written
/// attribute, `key` left out, typed as the checker types it. Its fields are
/// required, since a written attribute is present. The entry carries that one
/// argument under `arguments`, and under `attributes` one entry per written
/// attribute, paired with the field of the props record the checker compares
/// it against and decided by the relation on that one pairing, which is the
/// question the record comparison asks field by field.
///
/// A spread is not decided: the checker compares the written attributes next
/// to one and leaves the required-prop check out, since a spread may supply
/// anything, and a call argument written `{ ...p }` has no type in the map
/// either, so both are `UNDETERMINED`.
fn element_signature_site(
    el: &ElementProps,
    params: Option<&[FnParam]>,
    types: &TypeMap,
    scope: &CellScope<'_>,
    text: &str,
) -> SiteVerdict {
    let _spelling = glyph_typechecker::IssueSpelling::for_module(scope.resolved);
    const ABSENT: &str = "Glyph raises none for the pairing named in `because`; `tsc` on the \
                          emitted TypeScript is what would report it, on a full `glyph build`";
    const CODES: &str = "the checker raises `E0211` at an element whose attribute does not fit \
                         a replacement props record or that leaves one of its required props \
                         out, and `E0210` at an attribute the replacement does not declare, so \
                         which code lands here depends on the replacement";
    let undetermined = |because: String, arguments: Vec<Value>, attributes: Vec<Value>| {
        SiteVerdict {
            verdict: Verdict::Undetermined,
            because,
            code: None,
            absent: ABSENT,
            arguments,
            attributes,
        }
    };
    let source = el
        .written
        .and_then(|(start, end)| text.get(start as usize..end as usize))
        .unwrap_or_default();
    let Some(params) = params else {
        return undetermined(
            "the component's signature did not lower to a function type, so the props record \
             this element builds is paired with no parameter here"
                .to_string(),
            Vec::new(),
            Vec::new(),
        );
    };
    let param = match params {
        [param] => param,
        [] => {
            return undetermined(
                "the component declares no parameter, so the props record this element builds \
                 is paired with nothing, as a call that passes no argument pairs nothing, and \
                 no parameter type is compared at this site"
                    .to_string(),
                Vec::new(),
                Vec::new(),
            )
        }
        more => {
            return undetermined(
                format!(
                    "the component declares {} parameters, which is E0214 at its declaration, \
                     and the checker compares an element only against a component that takes \
                     one props record, so this element is compared against nothing",
                    more.len()
                ),
                Vec::new(),
                Vec::new(),
            )
        }
    };
    let param_name = param.name.as_deref().unwrap_or("_");
    let param_ty = display_ty(&param.ty);
    let relation = |found: &Ty, expected: &Ty| {
        glyph_typechecker::assignability(
            scope.module,
            scope.resolved,
            scope.prelude,
            scope.decls,
            found,
            expected,
        )
    };

    // One entry per written attribute, against the field the checker reads
    // it against.
    let fields = declared_record_fields(
        scope.module,
        scope.resolved,
        scope.prelude,
        scope.decls,
        &param.ty,
    );
    let mut attributes = Vec::new();
    for attr in &el.attrs {
        let name = attr.name.as_str();
        let attr_source = text
            .get(attr.span.start as usize..attr.span.end as usize)
            .unwrap_or_default();
        let ty = element_attr_ty(attr, types);
        let attr_ty = ty.as_ref().map(display_ty).unwrap_or_else(|| "?".to_string());
        let field = fields
            .as_ref()
            .and_then(|fs| fs.iter().find(|f| f.name.as_ref() == name));
        let (verdict, because) = match (&fields, field, &ty) {
            (None, _, _) => (
                Verdict::Undetermined,
                format!(
                    "`{param_ty}` is not a record the checker reads, so it compares this \
                     attribute against no field"
                ),
            ),
            (Some(_), None, _) => (
                Verdict::WillFail,
                format!(
                    "the props record `{param_ty}` declares no `{name}`, so this attribute is \
                     E0210 as it stands"
                ),
            ),
            (Some(_), Some(_), None) => (
                Verdict::Undetermined,
                "the checker holds no type for this attribute's value, so it is compared \
                 against nothing"
                    .to_string(),
            ),
            (Some(_), Some(field), Some(ty)) => {
                let field_ty = display_ty(&field.ty);
                let (verdict, rule) = pairing_cell(Some(ty), &field.ty, scope);
                (
                    verdict,
                    format!(
                        "the checker compares attribute `{name}` against the field \
                         `{name}: {field_ty}` of the props record through the relation a call \
                         argument is compared by (G240), and this is the cell a call argument \
                         of the same type against a parameter of that type gets: {rule}"
                    ),
                )
            }
        };
        attributes.push(json!({
            "name": name,
            "source": attr_source,
            "type": attr_ty,
            "field_type": field.map(|f| display_ty(&f.ty)),
            "verdict": verdict.wire(),
            "because": format!("attribute `{name}` (`{attr_source}`, `{attr_ty}`): {because}"),
        }));
    }

    let argument = |verdict: Verdict, arg_ty: &str, because: &str| {
        json!({
            "ordinal": 1,
            "source": source,
            "type": arg_ty,
            "parameter": param_name,
            "parameter_type": param_ty,
            "verdict": verdict.wire(),
            "because": because,
        })
    };
    if el.spread {
        let because = format!(
            "the props record this element builds against parameter `{param_name}: \
             {param_ty}`: the element spreads an object into its props, and the checker does \
             not ask which props a spread supplies (it compares each written attribute and \
             leaves the required-prop check out next to a spread), so the record has no type \
             here, as a call argument written `{{ ...p }}` has none in the type map, and it is \
             compared against nothing. The written attributes are listed one by one"
        );
        return undetermined(
            because.clone(),
            vec![argument(Verdict::Undetermined, "?", &because)],
            attributes,
        );
    }

    let record = Ty::Record {
        fields: el
            .attrs
            .iter()
            .map(|attr| RecordField {
                name: Arc::from(attr.name.as_str()),
                ty: element_attr_ty(attr, types).unwrap_or(Ty::Unknown),
                optional: false,
            })
            .collect(),
    };
    let arg_ty = display_ty(&record);
    let decide = || relation(&record, &param.ty);
    let (verdict, rule) = signature_type_cell(
        &classify_argument(&record, scope),
        &classify_parameter(&param.ty, scope),
        &arg_ty,
        &param_ty,
        &decide,
    );
    let pairing = format!(
        "the props record this element builds (`{arg_ty}`) against parameter \
         `{param_name}: {param_ty}`: {rule}"
    );
    let arguments = vec![argument(verdict, &arg_ty, &pairing)];
    if verdict == Verdict::WillFail {
        SiteVerdict {
            verdict,
            because: format!(
                "this JSX element lowers to a call passing one argument, the props record it \
                 builds, and the relation reads that argument against the component's \
                 parameter in full, so a replacement props record the comparison does not \
                 accept is a diagnostic at this element. A replacement that is not a record \
                 is E0229 at the declaration instead and compares nothing here. The pairing: \
                 {pairing}"
            ),
            code: None,
            absent: CODES,
            arguments,
            attributes,
        }
    } else {
        undetermined(pairing, arguments, attributes)
    }
}

/// What one JSX element does under `change_arity` (G251).
///
/// A component takes one props record or none, and a second parameter is
/// E0214 at its declaration, so each arity has one edit that keeps the
/// declaration legal. Measured against the checker and `tsc --strict` on all
/// three import spellings, with identical results:
///
/// - **1 to 0.** The element draws nothing: the checker compares an element
///   of a component with no parameter against nothing, and `tsc` accepts any
///   attribute on one. Whatever the element passes (a prop, a spread, a child
///   React hands over as `children`) reaches nothing the component can read,
///   so an element that passes something is `ABSORBS` and one that passes
///   nothing is `SAFE`.
/// - **1 to 2.** E0214 at the declaration; the element draws nothing.
/// - **0 to 1.** Decided by the record the edit adds, which the change does
///   not name: E0211 at the element for a required prop it leaves out,
///   nothing when every field is optional, E0229 at the declaration for a
///   parameter that is not a record. `NOT_INDEXED`.
/// - **0 to 2.** E0214 at the declaration.
///
/// A `fn` rendered as an element is held to no such bound (E0214 is a rule
/// about `component` declarations), the checker compares an element only
/// against a callee with exactly one parameter, and `tsc` accepts a
/// two-parameter function as a component, so its elements stay `NOT_INDEXED`.
fn element_arity_site(
    el: &ElementProps,
    kind: EntityKind,
    params: Option<&[FnParam]>,
    scope: &CellScope<'_>,
) -> SiteVerdict {
    const QUIET: &str = "nothing is raised at this element: the checker compares an element of \
                         a component with no parameter against nothing and `tsc` accepts one, \
                         and a second parameter is E0214 at the declaration rather than here";
    let site = |verdict: Verdict, because: String, absent: &'static str| SiteVerdict {
        verdict,
        because,
        code: None,
        absent,
        arguments: Vec::new(),
        attributes: Vec::new(),
    };
    if kind != EntityKind::Component {
        return site(
            Verdict::NotIndexed,
            "this JSX element renders a `fn` rather than a `component`, and an arity edit to a \
             `fn` meets no bound at an element: the checker compares an element only against \
             a callee with exactly one parameter, E0214 is a rule about `component` \
             declarations, and `tsc` accepts a two-parameter function as a component, since \
             React passes it a second argument of its own. What the edit does to this element \
             is not a class impact models"
                .to_string(),
            "Glyph raises none at an element of a `fn` that does not take exactly one \
             parameter, and `tsc` accepts one that takes two",
        );
    }
    let Some(params) = params else {
        return site(
            Verdict::NotIndexed,
            "the component's signature did not lower to a function type, so its parameter \
             count is not read here and the edit's direction is not known"
                .to_string(),
            "no diagnostic is computed for an element of a component whose signature did not \
             lower",
        );
    };
    let param = match params {
        [param] => param,
        [] => {
            return site(
                Verdict::NotIndexed,
                "this JSX element renders a component that declares no parameter, so the arity \
                 edit that keeps its declaration legal gives it one props record, and what that does to this \
                 element depends on fields the change does not name: an element that leaves a \
                 required prop of the new record out is E0211 at its name, one whose record's \
                 fields are all optional compiles, a parameter that is not a record is E0229 \
                 at the declaration, and a second parameter is E0214 there"
                    .to_string(),
                "which code lands, if any, depends on the props record the edit adds: E0211 \
                 here for a required prop this element leaves out, E0229 or E0214 at the \
                 declaration",
            )
        }
        more => {
            return site(
                Verdict::NotIndexed,
                format!(
                    "this JSX element renders a component that declares {} parameters, which \
                     is E0214 at its declaration already, and the checker compares the element \
                     against nothing until the component takes one props record",
                    more.len()
                ),
                "E0214 is raised at the declaration, and nothing at this element",
            )
        }
    };
    // Written children are listed once, below, though impact also reads them
    // as the props object's `children` field.
    let mut passed: Vec<String> = el
        .attrs
        .iter()
        .filter(|a| !(el.children && a.name == "children"))
        .map(|a| format!("`{}`", a.name))
        .collect();
    if el.spread {
        passed.push("a spread".to_string());
    }
    if el.children {
        let declares_children = declared_record_fields(
            scope.module,
            scope.resolved,
            scope.prelude,
            scope.decls,
            &param.ty,
        )
        .is_some_and(|fields| fields.iter().any(|f| f.name.as_ref() == "children"));
        passed.push(if declares_children {
            "its children, which the props record declares as `children`".to_string()
        } else {
            "its children, which React hands to the component as `children`".to_string()
        });
    }
    const LEGAL: &str = "this JSX element renders a component that takes one props record, so \
                         the arity edit that keeps its declaration legal removes it (a second parameter is E0214 at the \
                         declaration, and this element draws nothing then either)";
    if passed.is_empty() {
        return site(
            Verdict::Safe,
            format!(
                "{LEGAL}. This element passes nothing, no prop, spread or child, so with no \
                 parameter it compiles and renders as it does now: the checker compares an \
                 element of a component with no parameter against nothing, and `tsc` accepts \
                 it"
            ),
            QUIET,
        );
    }
    site(
        Verdict::Absorbs,
        format!(
            "{LEGAL}. With no parameter the checker compares an element against nothing and \
             `tsc` accepts any attribute on it, so this element keeps compiling while what it \
             passes ({}) reaches nothing the component can read",
            passed.join(", ")
        ),
        QUIET,
    )
}

/// Put the range's own line beside it, so every entry of one answer is located
/// the same way whichever relation produced it. A reader that has to find the
/// line in a different place per relation is reading two answers.
fn with_line(out: &mut serde_json::Map<String, Value>) {
    let line = out
        .get("range")
        .and_then(|r| r.get("start"))
        .and_then(|s| s.get("line"))
        .cloned()
        .unwrap_or(Value::Null);
    out.insert("line".to_string(), line);
}

/// The `FIELD_ACCESS` search: every read or write of the field the checker
/// resolved onto this record.
fn impact_field(
    project: &Project,
    root: &Path,
    plan: &FieldPlan,
) -> Result<(SearchRun, Vec<Value>), String> {
    let found = field_sites(project, root, &plan.module, &plan.record, &plan.field);
    if !found.declared {
        return Err(format!(
            "`{}::{}` declares no field `{}`, so there is no entity to change. An answer of \
             no sites would read as `nothing uses it`, which is a different and much \
             stronger claim.",
            plan.module, plan.record, plan.field
        ));
    }
    let subject = format!("{}::{}.{}", plan.module, plan.record, plan.field);
    let mut search = SearchRun {
        relation: Relation::FieldAccess,
        subject: subject.clone(),
        guarantee: format!(
            "every member access the checker resolved onto `{}::{}` and found `{}` on. \
             Exact for member accesses: a site is here because a field set resolved, not \
             because a spelling matched.",
            plan.module, plan.record, plan.field
        ),
        unindexed: found.unindexed,
        not_indexed: FIELD_NOT_INDEXED.iter().map(|s| s.to_string()).collect(),
        excluded: Vec::new(),
    };
    let mut entries: Vec<Value> = Vec::new();
    for site in found.sites {
        let Value::Object(mut out) = site else { continue };
        let entity = out.remove("declaration").unwrap_or(Value::Null);
        let declaration = out.get("access").and_then(|a| a.as_str()) == Some("declaration");
        out.insert("entity".to_string(), entity);
        with_line(&mut out);
        if declaration {
            out.insert(
                "why".to_string(),
                json!(
                    "this is the field's own declaration, which is where the edit is made \
                     rather than a site the edit breaks"
                ),
            );
            search.excluded.push(Value::Object(out));
            continue;
        }
        entries.push(impact_entry(
            out,
            Relation::FieldAccess,
            Verdict::WillFail,
            "the checker resolved this access onto the record that declares the field, so \
             the edit leaves it naming a field the type no longer has",
            Some("E0210"),
            "",
            &search,
        ));
    }
    for site in found.unkeyed {
        let Value::Object(mut out) = site else { continue };
        let entity = out.remove("declaration").unwrap_or(Value::Null);
        out.insert("entity".to_string(), entity);
        with_line(&mut out);
        out.insert("relation".to_string(), Value::Null);
        out.insert(
            "relation_absent".to_string(),
            json!(format!(
                "no {} edge holds for this site: the object it names never resolved to a \
                 field set, so the compiler never joined it to `{subject}` or to any other \
                 record.",
                Relation::FieldAccess.wire()
            )),
        );
        out.insert("verdict".to_string(), json!(Verdict::NotIndexed.wire()));
        out.insert(
            "because".to_string(),
            json!(
                "this site spells the field on an object whose type never resolved, so the \
                 relation holds no edge between it and this declaration and there is nothing \
                 to conclude from. It may well be over this record."
            ),
        );
        diagnostic_fields(
            None,
            "no diagnostic follows from an edge the compiler never made",
            &mut out,
        );
        out.insert("searches".to_string(), json!([search.id()]));
        entries.push(Value::Object(out));
    }
    Ok((search, entries))
}

/// What breaks if I make this change to this entity.
///
/// One entity in, one named change beside it, and a verdict per site out of a
/// closed set. The answer is rooted: every entry is a site that names the
/// entity, and the guarantee it carries is the conjunction of the searches
/// that produced it.
///
/// **`A -> B -> C` gets no answer here, and that is a decision rather than a
/// missing feature.** Whether a caller of a function that stopped compiling
/// needs changing depends on how that function is repaired, and the repair
/// does not exist until somebody makes it. Widening the first answer to cover
/// it would report a consequence of an edit nobody has made as
/// compiler-proven, which is the one thing this surface must never do.
fn tool_impact(args: &Value, server: &mut Server) -> Result<String, String> {
    let root = server.root.clone();
    let change = read_change(args)?;
    let (module, name, field) = read_entity(args)?;
    let depth = read_depth(args)?;

    // Addressed by identity, with a file accepted as a way of naming which
    // project to count that identity in.
    let (project_root, target) = match args.get("path") {
        None | Some(Value::Null) => {
            let found = impact_root(&root)?;
            (found.clone(), found)
        }
        Some(_) => {
            let (path, _) = read_file(args, &root)?;
            (crate::module_root_for(&path, &root), path)
        }
    };
    let project = server.project(&project_root, &target);
    // A stdlib identity is one `glyph_symbol` answers and a diagnostic hands
    // over, so it arrives here; what it gets is the reason the edit cannot be
    // made rather than the project's module list.
    if let Some(why) = stdlib_entity_refusal(&module, &name, Some(&change)) {
        return Err(why);
    }
    let subject = resolve_subject(project, &module, &name, field.as_deref())?;
    let plan = plan_for(project, &change, &subject)?;
    let wanted = read_relations_under(args, "relations", &plan.relations())?;
    let subject_origin = symbol_origin(project, &root, &module, &name);
    let (origin_wire, origin_absent) = Origin::pair(subject_origin.as_ref());

    if matches!(change, Change::Behavior) {
        if wanted.len() != plan.relations().len() {
            return Err(
                "`change_behavior` walks `CALLS` and `REFERENCES` together and takes no \
                 `relations`: a caller reached through a value read is reached through \
                 `REFERENCES`, and narrowing the walk to one relation would drop every \
                 caller past it while the answer still looked whole."
                    .to_string(),
            );
        }
        let walk = impact_behavior(project, &root, &subject, depth);
        let answer = json!({
            "entity": subject.entity(),
            "entity_kind": subject.kind.wire(),
            "origin": origin_wire,
            "origin_absent": origin_absent,
            "origin_detail": subject_origin.as_ref().map(Origin::detail),
            "change": change.value(),
            "depth_requested": depth,
            "depth_answered": walk.depth_answered,
            "complete": walk.complete,
            "searches": walk.searches,
            "impact": walk.impact,
            "examples": walk.examples,
            "uncovered": walk.uncovered,
        });
        return Ok(to_json(&answer));
    }
    let depth = depth.unwrap_or(1);

    let mut searches: Vec<Value> = Vec::new();
    let mut impact: Vec<Value> = Vec::new();
    if let Some(occurrences) = &plan.occurrences {
        let (runs, entries, _) =
            impact_occurrences(project, &root, occurrences, &change, &wanted);
        searches.extend(runs.iter().map(SearchRun::value));
        impact.extend(entries);
    }
    if let Some(match_sites) = &plan.match_sites {
        if wanted.contains(&Relation::MatchSites) {
            let (run, entries) = impact_match_sites(project, &root, match_sites)?;
            searches.push(run.value());
            impact.extend(entries);
        }
    }
    if let Some(field) = &plan.field {
        if wanted.contains(&Relation::FieldAccess) {
            let (run, entries) = impact_field(project, &root, field)?;
            searches.push(run.value());
            impact.extend(entries);
        }
    }

    // The subject is a declaration this project holds, or `resolve_subject`
    // refused above. It is still classified rather than stamped, because a
    // module this project holds can declare the name as an `extern_ts` escape,
    // and a verdict list about a declaration with no readable shape is exactly
    // what a caller needs told.
    let mut answer = json!({
        "entity": subject.entity(),
        "entity_kind": subject.kind.wire(),
        "origin": origin_wire,
        "origin_absent": origin_absent,
        "origin_detail": subject_origin.as_ref().map(Origin::detail),
        "change": change.value(),
        "depth_requested": depth,
        "depth_answered": 1u32,
        "searches": searches,
        "impact": impact,
    });
    if depth > 1 {
        answer["next_query"] = next_query(&answer, &change);
    }
    Ok(to_json(&answer))
}

/// What a `change_behavior` walk found.
struct BehaviorWalk {
    searches: Vec<Value>,
    impact: Vec<Value>,
    examples: Vec<Value>,
    uncovered: Vec<String>,
    depth_answered: u32,
    complete: bool,
}

/// One caller edge the walk crossed: `caller` names `via` at a site, and
/// `applied` is whether the site calls it (a call or a JSX element) rather
/// than reading it as a value.
struct BehaviorEdge {
    caller: String,
    via: String,
    applied: bool,
}

/// The occurrence plan a node of the caller closure is walked from, or `None`
/// for a node behaviour does not flow out of.
///
/// A `fn`, a `component` and a `const` are walked: calling the first two runs
/// the changed code, and a `const` holds what its initializer computed, which
/// every reader of it reads. A type is not: a `typeof f` names the function
/// and runs none of it.
fn behavior_node(project: &Project, entity: &str) -> Option<OccurrencePlan> {
    let (module, name) = entity.rsplit_once("::")?;
    let s = resolve_subject(project, module, name, None).ok()?;
    matches!(
        s.kind,
        EntityKind::Function | EntityKind::Component | EntityKind::Const
    )
    .then(|| OccurrencePlan {
        module: s.module.clone(),
        name: s.name.clone(),
        decl_span: s.decl_span,
        kind: s.kind,
    })
}

/// `change_behavior`: every caller the changed code reaches, breadth first.
///
/// **The one kind whose carrier is not empty at hop 2.** Every other kind
/// stops at hop 1 because a type never flows out of a body. Behaviour does:
/// a function that calls `f` computes something different when `f` does, and
/// so does every function calling that one. Nothing stops compiling, so the
/// verdicts are `ABSORBS`, for a site reached by calls the compiler resolved
/// all the way down, and `UNDETERMINED`, for a site whose path crosses a value
/// read: a function passed as a value may or may not be called by whatever
/// receives it, and this index does not follow it. The walk continues past
/// such a site, labelled, because a caller left out reads as a caller that
/// does not exist.
///
/// Each node is walked once (the visited set is what makes recursion end), so
/// a site's `hop` is one more than the hop of the node it names, which is the
/// node's distance from `f`. A node reached by calls along any path is
/// `ABSORBS` there, whichever path found it first, since that path is a fact.
fn impact_behavior(
    project: &Project,
    root: &Path,
    subject: &Subject,
    depth: Option<u32>,
) -> BehaviorWalk {
    let start = subject.entity();
    let both = [Relation::Calls, Relation::References];
    let mut hops: BTreeMap<String, u32> = BTreeMap::new();
    let mut order: Vec<String> = vec![start.clone()];
    let mut parent: BTreeMap<String, String> = BTreeMap::new();
    hops.insert(start.clone(), 0);
    let mut queue: VecDeque<(String, OccurrencePlan, u32)> = VecDeque::new();
    queue.push_back((
        start.clone(),
        OccurrencePlan {
            module: subject.module.clone(),
            name: subject.name.clone(),
            decl_span: subject.decl_span,
            kind: subject.kind,
        },
        0,
    ));
    let mut searches: Vec<Value> = Vec::new();
    let mut sites: Vec<(Value, SiteFact, u32, String)> = Vec::new();
    let mut tests: Vec<(TestSite, String, bool)> = Vec::new();
    let mut edges: Vec<BehaviorEdge> = Vec::new();
    let mut complete = true;
    while let Some((node, plan, hop)) = queue.pop_front() {
        let (runs, entries, facts) =
            impact_occurrences(project, root, &plan, &Change::Behavior, &both);
        if depth.is_some_and(|d| hop >= d) {
            // The node is in the answer, as the caller of the site that
            // reached it; what calls it is past the depth asked for. Its
            // tests are not: an example naming a declaration of the answered
            // closure exercises that declaration whatever hop the example's
            // own call would sit at, and leaving it out would put the
            // declaration under `uncovered`, which says nothing exercises it.
            // The search is not listed, since the callers it found are not;
            // a test it could not read is named by every search the walk
            // lists, the entity's own among them.
            for fact in facts {
                let applied = matches!(fact.read, None | Some(ReadSite::Element));
                match fact.test {
                    Some(test) => tests.push((test, node.clone(), applied)),
                    None if fact.read != Some(ReadSite::ImportBinding) => complete = false,
                    None => {}
                }
            }
            continue;
        }
        searches.extend(runs.iter().map(SearchRun::value));
        for (entry, fact) in entries.into_iter().zip(facts) {
            let applied = matches!(fact.read, None | Some(ReadSite::Element));
            if let Some(test) = fact.test {
                tests.push((test, node.clone(), applied));
                continue;
            }
            if fact.read != Some(ReadSite::ImportBinding) {
                if let Some(caller) = entry["entity"].as_str() {
                    if !hops.contains_key(caller) {
                        hops.insert(caller.to_string(), hop + 1);
                        parent.insert(caller.to_string(), node.clone());
                        order.push(caller.to_string());
                        if let Some(next) = behavior_node(project, caller) {
                            queue.push_back((caller.to_string(), next, hop + 1));
                        }
                    }
                    edges.push(BehaviorEdge {
                        caller: caller.to_string(),
                        via: node.clone(),
                        applied,
                    });
                }
            }
            sites.push((entry, fact, hop + 1, node.clone()));
        }
    }

    // The nodes reached by calls alone, each with the node it calls on the
    // way down. Read in discovery order, so the chain an answer prints is the
    // shortest such path.
    let mut called: BTreeMap<String, Option<String>> = BTreeMap::new();
    called.insert(start.clone(), None);
    let mut frontier = VecDeque::from([start.clone()]);
    while let Some(node) = frontier.pop_front() {
        for e in edges.iter().filter(|e| e.applied && e.via == node) {
            if !called.contains_key(&e.caller) {
                called.insert(e.caller.clone(), Some(node.clone()));
                frontier.push_back(e.caller.clone());
            }
        }
    }
    let chain = |from: &str| -> Vec<String> {
        let mut out = vec![from.to_string()];
        let mut at = from.to_string();
        let step = |n: &str| -> Option<String> {
            match called.get(n) {
                Some(p) => p.clone(),
                None => parent.get(n).cloned(),
            }
        };
        while let Some(next) = step(&at) {
            if out.contains(&next) {
                break;
            }
            out.push(next.clone());
            at = next;
        }
        out
    };

    let mut impact = Vec::new();
    let mut depth_answered = 0u32;
    for (entry, fact, hop, via) in sites {
        let Value::Object(mut out) = entry else {
            continue;
        };
        depth_answered = depth_answered.max(hop);
        let caller = out
            .get("entity")
            .and_then(Value::as_str)
            .unwrap_or("this site")
            .to_string();
        let (verdict, because) = match fact.read {
            Some(ReadSite::ImportBinding) => (Verdict::Safe, BEHAVIOR_IMPORT.to_string()),
            Some(ReadSite::Value) => (
                Verdict::Undetermined,
                format!(
                    "`{}` passes `{via}` as a value rather than calling it; whether `{caller}` \
                     calls it depends on what is done with that value, which this index does \
                     not follow",
                    fact.line_text
                ),
            ),
            read => {
                let verb = match read {
                    Some(ReadSite::Element) => "renders",
                    _ => "calls",
                };
                if via == start {
                    (
                        Verdict::Absorbs,
                        format!(
                            "this site {verb} `{start}` directly; a change that keeps the \
                             signature keeps it compiling, and what it computes changes with \
                             `{start}`"
                        ),
                    )
                } else if called.contains_key(&via) {
                    (
                        Verdict::Absorbs,
                        format!(
                            "this site {verb} `{via}`, which reaches `{start}` by calls the \
                             compiler resolved ({}); a change to `{start}` that keeps the \
                             signature keeps this site compiling, and what it computes can \
                             change with it",
                            chain(&via).join(" -> ")
                        ),
                    )
                } else {
                    (
                        Verdict::Undetermined,
                        format!(
                            "this site {verb} `{via}`, which reaches `{start}` only through a \
                             value read ({}); whether that value is called is not something \
                             this index follows, so whether this site runs the changed code \
                             is not determined",
                            chain(&via).join(" -> ")
                        ),
                    )
                }
            }
        };
        out.insert("verdict".to_string(), json!(verdict.wire()));
        out.insert("because".to_string(), json!(because));
        out.insert("hop".to_string(), json!(hop));
        out.insert("via".to_string(), json!(via));
        impact.push(Value::Object(out));
    }

    let mut examples = Vec::new();
    let mut seen: BTreeSet<(String, &'static str, usize, String)> = BTreeSet::new();
    let mut covered: BTreeSet<String> = BTreeSet::new();
    for (test, reached, applied) in tests {
        if !seen.insert((test.owner.clone(), test.context, test.nth, reached.clone())) {
            continue;
        }
        let path = chain(&reached);
        let reach = if applied && called.contains_key(&reached) {
            "CALLED"
        } else {
            "UNDETERMINED"
        };
        covered.extend(path.iter().cloned());
        examples.push(json!({
            "owner": test.owner,
            "text": test.text,
            "path": test.path,
            "line": test.line,
            "range": test.range,
            "context": test.context,
            "chain": path,
            "reach": reach,
        }));
    }
    let uncovered = order
        .into_iter()
        .filter(|n| *n != start && !covered.contains(n))
        .collect();
    BehaviorWalk {
        searches,
        impact,
        examples,
        uncovered,
        depth_answered,
        complete,
    }
}

/// The question a hop past the first would have to ask to be exact.
///
/// A request for depth 2 is answered rather than refused. An error is louder
/// and a field is composable, and the consumer here is a program deciding what
/// to ask next rather than a person reading a message. What it gets is the
/// exact hop-1 answer plus the shape of the next question, because the next
/// question is a different question about a different root: it does not exist
/// until somebody decides how to repair one of these sites, and what breaks
/// after that depends on the repair rather than on the edge that led here.
fn next_query(answer: &Value, change: &Change) -> Value {
    let mut roots: Vec<&str> = answer["impact"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter(|e| e["verdict"] == Verdict::WillFail.wire())
                .filter_map(|e| e["entity"].as_str())
                .collect()
        })
        .unwrap_or_default();
    roots.sort_unstable();
    roots.dedup();
    json!({
        "why": format!(
            "the carrier for `{}` is exact at hop 1 and empty at hop 2. Glyph never infers \
             a declaration's type from its body, so a callee's type cannot reach a caller's \
             signature and a change to this entity can only invalidate expressions that \
             name it. What a second hop would be about is a different edit: the repair one \
             of these sites gets, which does not exist yet.",
            change.kind()
        ),
        "tool": "glyph_impact",
        "arguments_template": {
            "entity": "<the site you repaired, as module::name>",
            "change": "<the change your repair makes to that declaration's own signature, \
                       or none if the repair leaves it unchanged, in which case nothing \
                       downstream of it moves>",
            "depth": 1
        },
        "roots": roots,
    })
}

// ---------------------------------------------------------------------------
// glyph_dependencies
// ---------------------------------------------------------------------------

/// The relations one declaration's outgoing edges stand in.
///
/// `CALLS` and `REFERENCES` partition the names the declaration writes, the
/// same way they partition the sites that name a symbol in `glyph_references`.
/// `FIELD_ACCESS` is a different relation read from a different table: not a
/// name the resolver bound, but a member access the checker joined to the
/// record that declares the field.
///
/// `MATCH_SITES` is not here. A `match` inside this declaration is an edge of
/// that relation and `glyph_variants` is the surface that answers it, which is
/// what `answered_by` tells a caller who asks for it. `GENERATED_FROM` is not
/// an outgoing edge at all: it says the declaration was written by a `glyph
/// gen` run, which is a fact about the declaration rather than about something
/// it depends on, and `glyph_references` carries it.
const DEPENDENCY_RELATIONS: &[Relation] = &[
    Relation::Calls,
    Relation::References,
    Relation::FieldAccess,
];

/// What one declaration depends on: every declaration it names, split by
/// relation.
///
/// The mirror of `glyph_references`, and it reads the same tables from the
/// other end. `glyph_references` asks which sites in the project name one
/// symbol; this asks which symbols one declaration's own source names. Both
/// read the resolver's table and the checker's field-use relation, so a name
/// is an edge here because the resolver bound it and a field is an edge
/// because the checker resolved the access onto a record, never because a
/// spelling matched.
///
/// **Exact at hop 1.** Every edge sits inside the declaration's own extent, so
/// the answer is a fact about this declaration's source and nothing else. A
/// request for more hops is answered rather than refused, with `next_query`
/// naming the call that would be exact: a second hop is a different question
/// about a different root, and composing the two here would merge several
/// declarations' edges into one list where nothing says whose edge is whose.
fn tool_dependencies(args: &Value, server: &mut Server) -> Result<String, String> {
    let root = server.root.clone();
    let (module, name, field) = read_entity(args)?;
    if let Some(field) = field {
        return Err(format!(
            "`{module}::{name}.{field}` addresses a record field, and a field is not a \
             declaration with dependencies of its own. Ask about `{module}::{name}` and \
             read the field's type out of the record."
        ));
    }
    let depth = read_depth(args)?.unwrap_or(1);
    let wanted = read_relations(args, DEPENDENCY_RELATIONS)?;
    let (project_root, target) = match args.get("path") {
        None | Some(Value::Null) => {
            let found = impact_root(&root)?;
            (found.clone(), found)
        }
        Some(_) => {
            let (path, _) = read_file(args, &root)?;
            (crate::module_root_for(&path, &root), path)
        }
    };
    let project = server.project(&project_root, &target);
    if let Some(why) = stdlib_entity_refusal(&module, &name, None) {
        return Err(why);
    }
    let subject = resolve_subject(project, &module, &name, None)?;
    let entity = format!("{module}::{name}");

    // `resolve_subject` read this module's symbol table, so the file is a
    // member of the project and it parsed.
    let (fpath, entry) = project
        .searched()
        .into_iter()
        .find(|(_, f)| f.module_path == module)
        .ok_or_else(|| format!("module `{module}` is not a file of this project"))?;
    let db = &project.db;
    let text = entry.file.source_text(db);
    let parsed = glyph_db::parse_module(db, entry.file);
    let resolved = glyph_db::resolve(db, entry.file);
    let origin = symbol_origin(project, &root, &module, &name);
    let (Some(module_ast), Some(resolved_module)) = (parsed.module(), resolved.resolved()) else {
        // The names this declaration writes were never bound, so there is no
        // edge to report and no list that could stand for one.
        return Ok(dependencies_answer(
            &entity,
            &subject,
            origin.as_ref(),
            &wanted,
            BTreeMap::new(),
            Vec::new(),
            &[json!({
                "path": display_path(&root, fpath),
                "why": "the file does not resolve, so no name in this declaration was bound \
                        to a symbol and no edge out of it was read",
            })],
            &[],
            depth,
        ));
    };

    let variant = (subject.kind == EntityKind::Variant).then_some(name.as_str());
    let Some(decl) = declaration_of(module_ast, &name, variant.is_some()) else {
        return Err(format!(
            "module `{module}` resolves `{name}` to no declaration this walk can read."
        ));
    };
    let within = crate::analysis::declaration_extent(decl, variant);

    let index = LineIndex::new(text);
    let file = FileCtx { path: fpath, root: &root, text };
    let mut nodes: BTreeMap<(String, String), (Provenance, Option<Origin>)> = BTreeMap::new();
    let mut edges: Vec<(Relation, Value)> = Vec::new();
    for dep in crate::analysis::global_dependencies_in(
        module_ast,
        resolved_module,
        &module,
        within,
        text,
    ) {
        let key = (dep.module.clone(), dep.name.clone());
        let node = nodes.entry(key).or_insert_with(|| {
            (
                symbol_provenance(project, &root, &dep.module, &dep.name),
                symbol_origin(project, &root, &dep.module, &dep.name),
            )
        });
        let to = format!("{}::{}", dep.module, dep.name);
        let mut value = edge_value(
            file,
            &index,
            &dep.span,
            Some(entity.clone()),
            origin.as_ref(),
            Some(&to),
            node.1.as_ref(),
            &node.0,
        );
        if let Some(out) = value.as_object_mut() {
            with_line(out);
        }
        edges.push((dep.span.relation, value));
    }

    // G506: the names this declaration's own tests use. An `@example` and a
    // `@doc` `glyph @run` fence are compiled by the example gate and by
    // nothing else, so they are read off the file as the gate compiles it,
    // each test's text being the extent its edges are taken from. A variant
    // carries no annotations of its own, and its union's tests are the
    // union's edges.
    let gate = glyph_db::test_view(db, entry.file);
    let mut not_indexed: Vec<String> = Vec::new();
    if variant.is_none() {
        for test in gate.unread().iter().filter(|t| t.decl == name) {
            not_indexed.push(unread_test(&root, fpath, &module, test));
        }
    }
    if let (Some(gmodule), Some(gresolved), None) = (
        gate.parsed().module(),
        gate.resolved().resolved(),
        variant,
    ) {
        let gtext = gate.text(text);
        for region in gate.regions().iter().filter(|r| r.decl == name) {
            for dep in crate::analysis::global_dependencies_in(
                gmodule, gresolved, &module, region.body, gtext,
            ) {
                let Some((start, end)) = region.map(dep.span.start, dep.span.end) else {
                    continue;
                };
                let span = RelatedSpan {
                    start,
                    end,
                    relation: dep.span.relation,
                };
                let key = (dep.module.clone(), dep.name.clone());
                let node = nodes.entry(key).or_insert_with(|| {
                    (
                        symbol_provenance(project, &root, &dep.module, &dep.name),
                        symbol_origin(project, &root, &dep.module, &dep.name),
                    )
                });
                let to = format!("{}::{}", dep.module, dep.name);
                let mut value = edge_value(
                    file,
                    &index,
                    &span,
                    Some(entity.clone()),
                    origin.as_ref(),
                    Some(&to),
                    node.1.as_ref(),
                    &node.0,
                );
                set_context(&mut value, Some(region));
                if let Some(out) = value.as_object_mut() {
                    with_line(out);
                }
                edges.push((span.relation, value));
            }
        }
    }

    // The field half, read from the checker's own field-use relation rather
    // than from the resolver's table: a member access is an edge because a
    // field set resolved and the field was found on it.
    let mut unkeyed: Vec<Value> = Vec::new();
    if wanted.contains(&Relation::FieldAccess) {
        for site in glyph_db::field_uses(db, entry.file).sites() {
            let span = site.span();
            if span.start < within.0 || span.end > within.1 {
                continue;
            }
            if site.access() == FieldAccess::Declaration {
                continue;
            }
            let related = RelatedSpan {
                start: span.start,
                end: span.end,
                relation: Relation::FieldAccess,
            };
            match site.owner() {
                FieldOwner::Declared {
                    module: owner_module,
                    name: owner_name,
                } => {
                    let key = (owner_module.clone(), owner_name.clone());
                    let node = nodes.entry(key).or_insert_with(|| {
                        (
                            symbol_provenance(project, &root, owner_module, owner_name),
                            symbol_origin(project, &root, owner_module, owner_name),
                        )
                    });
                    let to = format!("{owner_module}::{owner_name}.{}", site.field());
                    let mut value = edge_value(
                        file,
                        &index,
                        &related,
                        Some(entity.clone()),
                        origin.as_ref(),
                        Some(&to),
                        node.1.as_ref(),
                        &node.0,
                    );
                    if let Some(out) = value.as_object_mut() {
                        with_line(out);
                    }
                    edges.push((Relation::FieldAccess, value));
                }
                // A field set with no declaration behind it (an inline
                // annotation, a stdlib type) and an object whose type never
                // resolved are both sites this declaration reaches and neither
                // is an edge into a declaration. Named rather than dropped,
                // because dropping them makes a partial list look complete.
                FieldOwner::Undeclared { display } => unkeyed.push(json!({
                    "field": site.field(),
                    "path": display_path(&root, fpath),
                    "range": range_json(&index, text, span.start, span.end),
                    "why": format!(
                        "the checker resolved this access onto `{display}`, a field set with \
                         no declaration behind it, so there is no `module::name` at the far \
                         end of an edge"
                    ),
                })),
                FieldOwner::Unresolved { display } => unkeyed.push(json!({
                    "field": site.field(),
                    "path": display_path(&root, fpath),
                    "range": range_json(&index, text, span.start, span.end),
                    "why": format!(
                        "the object's type never resolved (`{display}`), so the compiler \
                         joined this access to no record and there is nothing at the far end \
                         to name"
                    ),
                })),
            }
        }
    }

    Ok(dependencies_answer(
        &entity,
        &subject,
        origin.as_ref(),
        &wanted,
        group_by_relation(edges),
        unkeyed,
        &[],
        &not_indexed,
        depth,
    ))
}

/// The declaration `name` binds in `module_ast`, or the tagged union that
/// hoists it when `name` is a variant.
fn declaration_of<'m>(
    module_ast: &'m glyph_ast::Module,
    name: &str,
    is_variant: bool,
) -> Option<&'m glyph_ast::Decl> {
    if is_variant {
        return module_ast.items.iter().find(|d| match d {
            glyph_ast::Decl::Type(t) => match &t.body {
                glyph_ast::TypeExpr::Union { variants, .. } => {
                    variants.iter().any(|v| v.name.as_ref() == name)
                }
                _ => false,
            },
            _ => false,
        });
    }
    module_ast
        .items
        .iter()
        .find(|d| d.name().map(|n| n.as_ref()) == Some(name))
}

/// The declaration half of an edge's far end: `module::Record.field` names a
/// field, and the address a further query takes is the record that declares
/// it, since a field is not a declaration with dependencies of its own.
fn declaration_address(to: &str) -> String {
    match to.rsplit_once("::") {
        Some((module, rest)) => match rest.split_once('.') {
            Some((record, _)) => format!("{module}::{record}"),
            None => to.to_string(),
        },
        None => to.to_string(),
    }
}

/// The answer one `glyph_dependencies` call returns.
///
/// The envelope is `glyph_references`' envelope with the ends swapped: one
/// node, its origin, and a per-relation entry carrying that relation's edges
/// and its own coverage. Coverage binds per relation here for the same reason
/// it does there, and `FIELD_ACCESS` carries `unkeyed` besides, because a
/// member access the checker could not join to a record is a site this
/// declaration reaches with nothing at the far end.
#[allow(clippy::too_many_arguments)]
fn dependencies_answer(
    entity: &str,
    subject: &Subject,
    origin: Option<&Origin>,
    wanted: &[Relation],
    mut edges: BTreeMap<Relation, Vec<Value>>,
    unkeyed: Vec<Value>,
    unindexed: &[Value],
    not_indexed: &[String],
    depth: u32,
) -> String {
    let mut relations = serde_json::Map::new();
    for relation in wanted {
        let mut entry = json!({
            "edges": edges.remove(relation).unwrap_or_default(),
            "unindexed": unindexed,
            "not_indexed": match relation {
                Relation::FieldAccess => vec![TEST_FIELD_NOT_INDEXED.to_string()],
                _ => not_indexed.to_vec(),
            },
            "guarantee": match relation {
                Relation::Calls => "every name inside this declaration, or inside its own \
                                    `@example`s and `@doc` `glyph @run` fences, that it \
                                    applies to an argument list; an edge in a test carries \
                                    `context` (`example` or `doc_run`). Exact: a name is here \
                                    because the resolver bound it, and the callee has to be \
                                    the name itself, written bare or as a namespace member \
                                    (`ui.f()` is a call of `ui::f`), so a call through a local \
                                    alias applies something else and is under REFERENCES.",
                Relation::References => "every name inside this declaration, or inside its \
                                         own `@example`s and `@doc` `glyph @run` fences, that \
                                         it reads without applying: an annotation, a value \
                                         read, a variant in a pattern, a name passed as an \
                                         argument. Exact: a name is here because the resolver \
                                         bound it to a module-level symbol. A local binding \
                                         and a prelude built-in have no `module::name`, so \
                                         neither is an edge.",
                _ => "every member access inside this declaration that the checker joined to \
                      the record declaring the field. Exact for member accesses: a site is \
                      here because a field set resolved, not because a spelling matched.",
            },
        });
        if *relation == Relation::FieldAccess {
            entry["unkeyed"] = json!(unkeyed);
        }
        relations.insert(relation.wire().to_string(), entry);
    }
    let (origin_wire, origin_absent) = Origin::pair(origin);
    let mut answer = json!({
        "entity": entity,
        "entity_kind": subject.kind.wire(),
        "origin": origin_wire,
        "origin_absent": origin_absent,
        "origin_detail": origin.map(Origin::detail),
        "depth_requested": depth,
        "depth_answered": 1u32,
        "relations": Value::Object(relations),
    });
    if depth > 1 {
        let mut roots: Vec<String> = answer["relations"]
            .as_object()
            .map(|by_relation| {
                by_relation
                    .values()
                    .flat_map(|r| r["edges"].as_array().cloned().unwrap_or_default())
                    .filter_map(|e| e["to"].as_str().map(declaration_address))
                    .collect::<Vec<String>>()
            })
            .unwrap_or_default();
        roots.sort_unstable();
        roots.dedup();
        answer["next_query"] = json!({
            "why": format!(
                "this answer is exact at hop 1: every edge sits inside the extent of \
                 `{entity}` and is one the resolver bound or the checker resolved. A second \
                 hop is a different question about a different root, and answering it here \
                 would merge several declarations' edges into one list where nothing says \
                 whose edge is whose. Ask one call per root. A root this project does not \
                 declare, the compiler's own stdlib among them, is refused with that reason \
                 rather than answered."
            ),
            "tool": "glyph_dependencies",
            "arguments_template": { "entity": "<one of the roots below>", "depth": 1 },
            "roots": roots,
        });
    }
    to_json(&answer)
}

// ---------------------------------------------------------------------------
// glyph_exports
// ---------------------------------------------------------------------------

/// What one module makes visible to an importer.
///
/// The set of names is `glyph_db::module_exports`, the query the import
/// verifier itself reads, rather than a second reading of `pub` here. That is
/// the whole point of the tool: a name is in this list because the compiler
/// would let another module import it, and the two answers cannot drift.
///
/// Each entry is the `glyph_symbols` entry shape, so an answer composes with
/// the rest of the surface without a second vocabulary: the `module::name`
/// identity every other tool is keyed by, the kind in `glyph_symbol`'s
/// vocabulary, and a one-line signature. `glyph_symbol` on the identity is the
/// rest of the description.
///
/// A module this project does not hold is refused, because an empty list would
/// say the module exports nothing. A module the compiler could not read is
/// answered with `exports` null and the reason, for the same reason.
fn tool_exports(args: &Value, server: &mut Server) -> Result<String, String> {
    let root = server.root.clone();
    let module = match args.get("module") {
        Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
        None | Some(Value::Null) => {
            return Err(
                "`module` is required: the module path as an `import` spells it (`orders`, \
                 `db/catalog`), which is the module half of every `module::name` identity \
                 this surface reports."
                    .to_string(),
            )
        }
        Some(other) => return Err(format!("`module` must be a string, got `{other}`")),
    };
    let (project_root, target) = match args.get("path") {
        None | Some(Value::Null) => {
            let found = impact_root(&root)?;
            (found.clone(), found)
        }
        Some(_) => {
            let (path, _) = read_file(args, &root)?;
            (crate::module_root_for(&path, &root), path)
        }
    };
    let project = server.project(&project_root, &target);
    let Some((fpath, entry)) = project
        .files
        .iter()
        .find(|(_, f)| f.module_path == module)
        .map(|(p, f)| (p.as_path(), f))
    else {
        // A stdlib module has an export surface the resolver holds, and it is
        // the surface every `import std/...` is checked against (G231).
        if let Some(answer) = stdlib_exports(&root, &project_root, &module) {
            return answer;
        }
        let held: Vec<&str> = project
            .files
            .values()
            .map(|f| f.module_path.as_str())
            .collect();
        return Err(format!(
            "no file of this project is module `{module}`, so there is no export surface to \
             report. An empty list would say the module exports nothing, which is a \
             different claim. The project holds {}.",
            if held.is_empty() {
                "no modules".to_string()
            } else {
                held.join(", ")
            }
        ));
    };
    let db = &project.db;
    let shown = display_path(&root, fpath);
    let answer = |exports: Option<Value>, absent: String, unindexed: Value| {
        let mut out = serde_json::Map::new();
        out.insert("module".to_string(), json!(module));
        fact(&mut out, "path", Some(json!(shown)), String::new());
        out.insert(
            "project_root".to_string(),
            json!(project_root_label(&root, &project_root)),
        );
        fact(&mut out, "exports", exports, absent);
        out.insert("unindexed".to_string(), unindexed);
        out.insert(
            "guarantee".to_string(),
            json!(
                "every name `glyph_db::module_exports` reports for this file, which is the \
                 set the import verifier reads: a `pub` declaration, or a variant a `pub` \
                 tagged union hoists. An `import` is not re-exported (D15), so a name this \
                 module imports is not here."
            ),
        );
        Ok(to_json(&Value::Object(out)))
    };

    let parsed = glyph_db::parse_module(db, entry.file);
    let Some(module_ast) = parsed.module() else {
        return answer(
            None,
            format!("{shown} does not parse, so its export surface was never computed."),
            json!([{
                "path": shown,
                "why": "the file does not parse, so no declaration in it was read",
            }]),
        );
    };
    if glyph_db::module_symbols(db, entry.file).symbols().is_none() {
        return answer(
            None,
            format!(
                "{shown} parses and does not resolve, so no symbol table was built and its \
                 export surface was never computed."
            ),
            json!([{
                "path": shown,
                "why": "the file does not resolve, so no declaration in it was keyed",
            }]),
        );
    }

    let exported = glyph_db::module_exports(db, entry.file);
    let names = &exported.exports().names;
    let text = entry.file.source_text(db);
    let index = LineIndex::new(text);
    let file = FileCtx { path: fpath, root: &root, text };
    let mut out: Vec<Value> = Vec::new();
    for decl in &module_ast.items {
        let Some(name) = decl.name() else { continue };
        if names.contains(name.as_ref()) {
            let what = DeclaredAs::Decl(decl);
            push_symbol(
                &mut out,
                "",
                file,
                &index,
                SymbolEntry {
                    project,
                    file: entry.file,
                    module: &module,
                    name: name.as_ref(),
                    what: &what,
                    container: None,
                },
            );
        }
        let glyph_ast::Decl::Type(t) = decl else {
            continue;
        };
        let glyph_ast::TypeExpr::Union { variants, .. } = &t.body else {
            continue;
        };
        for variant in variants {
            if !names.contains(variant.name.as_ref()) {
                continue;
            }
            let what = DeclaredAs::Variant { owner: t, variant };
            push_symbol(
                &mut out,
                "",
                file,
                &index,
                SymbolEntry {
                    project,
                    file: entry.file,
                    module: &module,
                    name: variant.name.as_ref(),
                    what: &what,
                    container: Some(name.as_ref()),
                },
            );
        }
    }
    answer(Some(json!(out)), String::new(), json!([]))
}

/// The export surface of a stdlib module, or `None` when `module` is not one.
///
/// The names come from the resolver's own stub table, which is the list
/// `import std/result { Result }` is verified against and the list E0105 prints
/// when a name is not on it. Each is reported under its `module::name`
/// identity, so an answer here chains into `glyph_symbol` the way a project
/// module's does.
fn stdlib_exports(
    root: &Path,
    project_root: &Path,
    module: &str,
) -> Option<Result<String, String>> {
    let stubs = StdlibStubs::new();
    let exports = stubs.exports_of(&module_path_from_key(module))?;
    // One prelude for the whole module's export list: `stdlib_signature` reads
    // it and nothing else about the program.
    let prelude = build_prelude();
    let described: Vec<Value> = exports
        .names
        .iter()
        .map(|name| {
            let mut entry = serde_json::Map::new();
            entry.insert(
                "entity".to_string(),
                json!(format!("{module}::{name}")),
            );
            entry.insert("module".to_string(), json!(module));
            entry.insert("name".to_string(), json!(name.as_ref()));
            let union = glyph_typechecker::builtin_union(module, name.as_ref());
            let owner = glyph_typechecker::builtin_union_of_variant(module, name.as_ref());
            let signature =
                glyph_typechecker::stdlib_signature(&prelude, module, name.as_ref());
            let kind = match (&union, &owner, &signature) {
                (Some(_), _, _) => Some("union"),
                (None, Some(_), _) => Some("variant"),
                (None, None, Some(Ty::Fn { .. })) => Some("function"),
                (None, None, Some(_)) => Some("value"),
                (None, None, None) => None,
            };
            fact(
                &mut entry,
                "kind",
                kind.map(|k| json!(k)),
                format!(
                    "`{module}` exports `{name}` and the compiler models neither a \
                     declaration nor a signature for it, so there is no kind here to \
                     report. `glyph_symbol` on `{module}::{name}` says the same thing at \
                     length."
                ),
            );
            // The signature the checker holds, so a caller that has the export
            // list does not need a second call per name to learn what to pass.
            fact(
                &mut entry,
                "signature",
                signature.as_ref().map(|ty| json!(display_ty(ty))),
                format!(
                    "the checker's stdlib signature tables hold no type for \
                     `{module}::{name}`, so a use of it is typed `unknown` here and \
                     checked by `tsc` alone"
                ),
            );
            Value::Object(entry)
        })
        .collect();

    let mut out = serde_json::Map::new();
    out.insert("module".to_string(), json!(module));
    fact(
        &mut out,
        "path",
        None,
        STDLIB_NO_SOURCE.to_string(),
    );
    out.insert(
        "project_root".to_string(),
        json!(project_root_label(root, project_root)),
    );
    fact(&mut out, "exports", Some(json!(described)), String::new());
    out.insert("unindexed".to_string(), json!([]));
    out.insert(
        "guarantee".to_string(),
        json!(
            "every name the resolver registers for this stdlib module, which is the set an \
             `import` of it is verified against and the set E0105 lists when a name is not \
             on it. The compiler carries the implementation as TypeScript, so `kind` and \
             `signature` are reported for the unions the checker declares and the functions \
             its stdlib signature tables type a call against, and an export in neither says \
             so in `kind_absent` and `signature_absent`. A `?` inside a signature is a \
             parameter the table leaves `unknown`."
        ),
    );
    Some(Ok(to_json(&Value::Object(out))))
}

// ---------------------------------------------------------------------------
// glyph_symbol
// ---------------------------------------------------------------------------

/// How one `glyph_symbol` call names the symbol it is about.
enum SymbolAddress {
    /// `module::name`, the identity a diagnostic, `glyph_references` and
    /// `glyph_impact` all report.
    Entity { module: String, name: String },
    /// `module::name.member`, which this tool does not take. Carried rather
    /// than refused here, because what to say about it depends on what
    /// `module::name` turns out to be, and reading that needs the project.
    Member {
        module: String,
        name: String,
        member: String,
    },
    /// A file and a position in it, what an editor has under its cursor.
    Position,
}

// ============================================================================
// glyph_assignable
// ============================================================================

/// The virtual path the probe input carries. Not a module path and not a file
/// on disk: nothing resolves an `import` to it, because it is never in the
/// project's entry list.
const PROBE_VIRTUAL_PATH: &str = "<glyph_assignable probe>";

/// The two aliases the probe declares. PascalCase because they are types, and
/// distinctive because a module that already declares one is refused rather
/// than answered about the wrong declaration.
const PROBE_FROM: &str = "GlyphAssignableProbeFrom";
const PROBE_TO: &str = "GlyphAssignableProbeTo";

/// One side of the question: what the caller wrote, how it was read, and the
/// `Ty` the compiler resolved it to in the anchor module's scope.
struct TypeSide {
    /// The argument verbatim.
    asked: String,
    /// `spelling` or `entity`.
    form: &'static str,
    /// What the probe module writes on the right of the alias. The same string
    /// as `asked` for a spelling; a namespace-qualified path for an entity
    /// addressed in another module.
    spelled: String,
    /// The `module::name` the entity form addressed, and what the compiler
    /// says that symbol is. `None` for a spelling.
    entity: Option<(String, String)>,
    ty: Ty,
}

impl TypeSide {
    fn value(&self) -> Value {
        let mut out = serde_json::Map::new();
        out.insert("asked".to_string(), json!(self.asked));
        out.insert("form".to_string(), json!(self.form));
        out.insert("read_as".to_string(), json!(display_ty(&self.ty)));
        fact(
            &mut out,
            "entity",
            self.entity
                .as_ref()
                .map(|(m, n)| json!(format!("{m}::{n}"))),
            "this side was asked as a type expression rather than as a \
             `module::name`, and a type expression addresses no one declaration"
                .to_string(),
        );
        Value::Object(out)
    }
}

/// The kinds `glyph_symbol` reports that are a type, so a `module::name`
/// naming a function, a const or a variant is refused rather than compared
/// against as if it were one.
const TYPE_KINDS: &[&str] = &[
    "record",
    "union",
    "string-literal-union",
    "alias",
    "function-type",
    "extern-ts",
    "typeof",
    "interface",
];

/// Read one `from` / `to` argument, and say which of the two forms it is.
///
/// Two spellings are accepted and everything else is refused with the reason.
/// A `module::name` addresses a declaration the way `glyph_symbol` and
/// `glyph_impact` address one. Anything else is read as a Glyph type
/// expression, exactly as it would be written in the file at `path`, and it is
/// parsed here before anything else looks at it so that a malformed spelling
/// comes back as a malformed spelling rather than as a resolution failure
/// somewhere downstream.
fn read_type_arg(args: &Value, key: &str) -> Result<(String, bool), String> {
    let raw = match args.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(other) => {
            return Err(format!(
                "`{key}` must be a string: either a `module::name` addressing a type \
                 declaration, or a Glyph type expression as it would be written in the \
                 file at `path` (`string`, `int`, `Nullable<int>`, `Option<Order>`, \
                 `Array<string>`, `{{ id: string }}`). Got {other}."
            ))
        }
        None => {
            return Err(format!(
                "`{key}` is required. Both sides of an assignability question have to be \
                 named: this answers whether a value of `from` can go where `to` is \
                 declared, and neither side has a default."
            ))
        }
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("`{key}` is empty, and an empty string names no type."));
    }
    if trimmed.contains('\n') || trimmed.contains('\r') {
        return Err(format!(
            "`{key}` spans more than one line. A type expression is read on one line here, \
             because it is written into a single `type` declaration to be resolved in the \
             scope of the file at `path`."
        ));
    }
    let entity = trimmed.contains("::");
    if !entity {
        // Parse it alone before the project is touched, so a syntax error is
        // reported as one instead of arriving as an unresolved name.
        let probe = format!("module probe\ntype {PROBE_FROM} = {trimmed}\n");
        if let Err(e) = glyph_parser::parse(&probe) {
            return Err(format!(
                "`{key}` (`{trimmed}`) is not a Glyph type expression: {e}. Write it as it \
                 would appear in an annotation (`string`, `int`, `Nullable<int>`, \
                 `Option<Order>`, `Array<string>`, `{{ id: string }}`, `fn(number) -> \
                 bool`), or address a declaration as `module::name`."
            ));
        }
    }
    Ok((trimmed.to_string(), entity))
}

/// Turn one argument into the text the probe module declares for it, checking
/// on the way that an entity form addresses a type this project holds.
///
/// The entity form is answered through `describe_symbol`, the same query
/// `glyph_symbol` answers from, so "no file of this project is module `x`" and
/// "module `x` declares no `y`" are one message here and there rather than two
/// that drift. A declaration in another module is written into the probe as a
/// namespace import plus a qualified path, which is a spelling the resolver
/// and the lowerer already read; a declaration in the anchor's own module is
/// written bare, because a module cannot import itself.
fn probe_side(
    project: &Project,
    root: &Path,
    anchor_module: &str,
    key: &str,
    asked: &str,
    is_entity: bool,
    imports: &mut Vec<String>,
) -> Result<(String, Option<(String, String)>), String> {
    if !is_entity {
        return Ok((asked.to_string(), None));
    }
    let (module, name) = asked
        .rsplit_once("::")
        .map(|(m, n)| (m.trim().to_string(), n.trim().to_string()))
        .ok_or_else(|| format!("`{key}` (`{asked}`) is not a `module::name` address."))?;
    if module.is_empty() || name.is_empty() {
        return Err(format!(
            "`{key}` (`{asked}`) has an empty half: a `module::name` address needs both."
        ));
    }
    let described = describe_symbol(project, root, &module, &name)?;
    let kind = described
        .get("kind")
        .and_then(|k| k.as_str())
        .unwrap_or_default();
    if !TYPE_KINDS.contains(&kind) {
        return Err(format!(
            "`{module}::{name}` is {}, not a type, so there is nothing here to put on \
             either side of an assignability question. `glyph_symbol` on it describes what \
             it is.",
            a_kind(kind)
        ));
    }
    if module == anchor_module {
        return Ok((name.clone(), Some((module, name))));
    }
    if described.get("pub") != Some(&json!(true)) {
        return Err(format!(
            "`{module}::{name}` is not `pub`, so no other module can name it, and the \
             file at `path` is in module `{anchor_module}`. Ask about it from a file of \
             `{module}`, or export it."
        ));
    }
    let alias = format!("glyph_assignable_ns{}", imports.len());
    imports.push(format!("import {module} as {alias}"));
    Ok((format!("{alias}.{name}"), Some((module, name))))
}

/// A module path as the project spells it, for looking a declaration up by
/// `module::name`.
fn module_segments(path: &glyph_ast::ModulePath) -> String {
    path.segments
        .iter()
        .map(|s| s.as_ref())
        .collect::<Vec<_>>()
        .join("/")
}

/// Why one side of an assignability question names no type, or `None` when it
/// names one.
///
/// The entity form checks this before the probe is written: a `module::name`
/// `glyph_symbol` reports as a function, a constant, a component or a variant
/// is refused with what it is. The spelling form reaches the same bindings
/// through the file's own scope, and it used to answer about them: on a file
/// importing `orders`, `lib` (a namespace import), `create` (an imported
/// function) and `Pending` (a variant) each came back `UNDETERMINED`, and the
/// namespace import came back carrying `read_as: "?"`, the checker's
/// not-yet-inferred placeholder, inside a verdict. A guarantee that changes
/// with which spelling reached the same binding is the thing this surface
/// exists to remove, so both forms refuse and the reason names what the
/// spelling turned out to be.
///
/// Two readings, and the second is the backstop. The head of a one-segment
/// path is looked up in the scope the probe resolved it in, which is what
/// names a namespace import as a module and an imported name as whatever its
/// declaring module declares. Anything else that lowered to `Ty::Unknown` is
/// refused too, because `Unknown` is the placeholder `render` filters out of a
/// hover answer for the same reason: it is not a type, and a verdict about it
/// is a verdict about nothing.
#[allow(clippy::too_many_arguments)]
fn spelling_names_no_type(
    project: &Project,
    root: &Path,
    resolved: &ResolvedModule,
    prelude: &Prelude,
    anchor_module: &str,
    key: &str,
    asked: &str,
    body: &glyph_ast::TypeExpr,
    ty: &Ty,
) -> Option<String> {
    let head = match body {
        glyph_ast::TypeExpr::Path { segments, span } if segments.len() == 1 => resolved
            .resolutions
            .get(*span)
            .map(|r| (segments[0].clone(), r)),
        _ => None,
    };
    if let Some((name, glyph_resolver::ResolvedRef::Module(id))) = head {
        let what = resolved.symbols.table.get(id).and_then(|sym| match &sym.kind {
            SymbolKind::Type { .. } => None,
            SymbolKind::Function { .. } => Some("a function".to_string()),
            SymbolKind::Const { .. } => Some("a constant".to_string()),
            SymbolKind::Component { .. } => Some("a component".to_string()),
            SymbolKind::Variant { .. } => Some("a variant".to_string()),
            // `import std/string` binds `string`, so the annotation `string`
            // in such a module resolves to the import rather than to the
            // prelude and is still the prelude type (G225). Only a binding
            // whose name is not a prelude type is a module here.
            SymbolKind::ImportNamespace { path } | SymbolKind::ImportAlias { path, .. } => prelude
                .lookup(name.as_ref())
                .is_none()
                .then(|| format!("a namespace import of module `{}`", module_segments(path))),
            SymbolKind::ImportDefault { path, .. } => prelude
                .lookup(name.as_ref())
                .is_none()
                .then(|| format!("the default export of `{}`", module_segments(path))),
            SymbolKind::ImportNamed { path, original } => {
                let module = module_segments(path);
                // What the declaring module declares, read the way the entity
                // form reads it, so `orders::create` and an imported `create`
                // are refused in the same words. A module no Glyph file of
                // this project holds (an npm package, a `.d.ts`) is not read
                // here and the question stands.
                let described = describe_symbol(project, root, &module, original).ok()?;
                let kind = described
                    .get("kind")
                    .and_then(|k| k.as_str())
                    .unwrap_or_default();
                (!TYPE_KINDS.contains(&kind))
                    .then(|| format!("{}, imported from `{module}`", a_kind(kind)))
            }
            SymbolKind::Prelude { .. } => None,
        });
        if let Some(what) = what {
            return Some(format!(
                "`{key}` (`{asked}`) resolves in module `{anchor_module}` to {what}, not to a \
                 type, so there is nothing here to put on either side of an assignability \
                 question. `glyph_symbol` on it describes what it is."
            ));
        }
    }
    if !matches!(ty, Ty::Unknown) {
        return None;
    }
    let what = match body {
        glyph_ast::TypeExpr::Extern { .. } => {
            "an `extern_ts` escape, whose body is TypeScript this checker does not read"
        }
        glyph_ast::TypeExpr::TypeOf { .. } => {
            "a `typeof` type, which Glyph leaves opaque for `tsc` to reduce"
        }
        _ => "a spelling the checker holds no type for",
    };
    Some(format!(
        "`{key}` (`{asked}`) is {what}, so there is no type here to compare. Answering would \
         report the checker's not-yet-inferred placeholder as if it were one."
    ))
}

/// Can a value of type `from` go where `to` is declared, asked of the
/// checker's own comparison and nothing else.
///
/// **How the two types are read.** Both are resolved in the scope of the file
/// at `path`, by writing that file's text plus two `type` aliases into a probe
/// module and running the real parser, resolver and lowerer over it. A second
/// resolution written here would be a second reading of what `Nullable<int>`,
/// `Option<Order>` or a namespace-qualified name means, and the two would
/// disagree the first time one of them was extended. The probe is a database
/// input the project never lists, so it resolves imports as the anchor file
/// does and answers nobody else's.
///
/// **What the verdict is.** `WILL_FAIL` is `assign_incompatible` refusing the
/// pairing: the same call the checker makes at a `let`, a `const`, a `return`
/// and a call argument. `COMPATIBLE` is a rule of that relation positively
/// accepting, never the absence of a refusal, which is why a pairing the
/// relation merely stayed silent about comes back `UNDETERMINED` with the
/// missing rule named. The split is `glyph_typechecker::assignability`, and
/// the list of rules total enough to accept from is there.
fn tool_assignable(args: &Value, server: &mut Server) -> Result<String, String> {
    let root = server.root.clone();
    let (path, _) = read_file(args, &root)?;
    let (from_asked, from_is_entity) = read_type_arg(args, "from")?;
    let (to_asked, to_is_entity) = read_type_arg(args, "to")?;
    let project_root = crate::module_root_for(&path, &root);
    let project = server.project_mut(&project_root, &path);

    let Some(anchor) = project.queried(&path) else {
        return Err(format!(
            "{} could not be read, so there is no scope to resolve these types in.",
            display_path(&root, &path)
        ));
    };
    let anchor_module = anchor.module_path.clone();
    let anchor_file = anchor.file;
    let base = {
        let parsed = glyph_db::parse_module(&project.db, anchor_file);
        let Some(module_ast) = parsed.module() else {
            return Err(format!(
                "{} does not parse, so no type spelling can be resolved in its scope. \
                 `glyph_diagnostics` on it reports why.",
                display_path(&root, &path)
            ));
        };
        for decl in &module_ast.items {
            if let glyph_ast::Decl::Type(t) = decl {
                if t.name.as_ref() == PROBE_FROM || t.name.as_ref() == PROBE_TO {
                    return Err(format!(
                        "{} already declares `{}`, which is the name this tool writes into \
                         a scratch copy of the module to resolve a type spelling. Rename \
                         it, or ask from another file of the same project.",
                        display_path(&root, &path),
                        t.name
                    ));
                }
            }
        }
        anchor_file.source_text(&project.db).clone()
    };

    let mut imports: Vec<String> = Vec::new();
    let from_spelled = probe_side(
        project,
        &root,
        &anchor_module,
        "from",
        &from_asked,
        from_is_entity,
        &mut imports,
    )?;
    let to_spelled = probe_side(
        project,
        &root,
        &anchor_module,
        "to",
        &to_asked,
        to_is_entity,
        &mut imports,
    )?;

    let mut appendix = String::from("\n");
    for line in &imports {
        appendix.push_str(line);
        appendix.push('\n');
    }
    appendix.push_str(&format!("type {PROBE_FROM} = {}\n", from_spelled.0));
    appendix.push_str(&format!("type {PROBE_TO} = {}\n", to_spelled.0));
    let cut = base.len() as u32;
    let probe = project.write_probe(format!("{base}{appendix}"));

    let db = &project.db;
    let parsed = glyph_db::parse_module(db, probe);
    let Some(probe_ast) = parsed.module() else {
        return Err(format!(
            "the two type spellings did not parse in the scope of {}: {}",
            display_path(&root, &path),
            parsed
                .error()
                .map(|e| e.to_string())
                .unwrap_or_else(|| "the module did not parse".to_string())
        ));
    };
    let resolved = glyph_db::resolve(db, probe);
    if let Some(err) = resolved.errors().iter().find(|e| e.span().start >= cut) {
        return Err(format!(
            "a name in these type spellings does not resolve in module `{anchor_module}`: \
             {err}. A type expression is read exactly as it would be written in the file \
             at `path`, so a declaration that file does not import has to be addressed as \
             `module::name`."
        ));
    }
    let Some(probe_resolved) = resolved.resolved() else {
        return Err(format!(
            "module `{anchor_module}` does not resolve, so nothing can be compared in its \
             scope. `glyph_diagnostics` on {} reports why.",
            display_path(&root, &path)
        ));
    };

    let _spelling = glyph_typechecker::IssueSpelling::for_module(probe_resolved);
    let decls = SalsaDeclTy::new(db, probe);
    let lowerer = Lowerer::new(probe_resolved, db.prelude());
    let body = |name: &str| {
        probe_ast.items.iter().find_map(|d| match d {
            glyph_ast::Decl::Type(t) if t.name.as_ref() == name => Some(&t.body),
            _ => None,
        })
    };
    let (Some(from_body), Some(to_body)) = (body(PROBE_FROM), body(PROBE_TO)) else {
        return Err(
            "the probe module lost one of its two type declarations, which is a bug in \
             this tool rather than a fact about the project"
                .to_string(),
        );
    };
    let from = TypeSide {
        asked: from_asked,
        form: if from_is_entity { "entity" } else { "spelling" },
        spelled: from_spelled.0,
        entity: from_spelled.1,
        ty: lowerer.lower(from_body),
    };
    let to = TypeSide {
        asked: to_asked,
        form: if to_is_entity { "entity" } else { "spelling" },
        spelled: to_spelled.0,
        entity: to_spelled.1,
        ty: lowerer.lower(to_body),
    };

    // Both sides name a type, or the question is refused rather than
    // answered. This is the spelling form's half of the check the entity form
    // makes before the probe is written.
    for (key, side, body) in [("from", &from, from_body), ("to", &to, to_body)] {
        if side.form != "spelling" {
            continue;
        }
        if let Some(reason) = spelling_names_no_type(
            project,
            &root,
            probe_resolved,
            db.prelude(),
            &anchor_module,
            key,
            &side.asked,
            body,
            &side.ty,
        ) {
            return Err(reason);
        }
    }

    let verdict = glyph_typechecker::assignability(
        probe_ast,
        probe_resolved,
        db.prelude(),
        &decls,
        &from.ty,
        &to.ty,
    );
    let from_ty = display_ty(&from.ty);
    let to_ty = display_ty(&to.ty);
    let (verdict, because, diagnostics) = match verdict {
        glyph_typechecker::Assignability::Incompatible => (
            Verdict::WillFail,
            format!(
                "the checker's own comparison refuses a `{from_ty}` value where a \
                 `{to_ty}` is declared, so every site that writes this pairing is a \
                 diagnostic"
            ),
            Some(json!([
                { "code": "E0204", "at": "an annotated `let` or `const`, and a `return`" },
                { "code": "E0211", "at": "a call argument" },
            ])),
        ),
        glyph_typechecker::Assignability::Compatible { rule } => (
            Verdict::Compatible,
            format!(
                "{rule}, so the checker accepts a `{from_ty}` value where a `{to_ty}` is \
                 declared. This reports the checker's own comparison, and it is a rule \
                 accepting rather than a rule staying silent{}",
                width_divergence(
                    &from.ty,
                    glyph_typechecker::declared_record_fields(
                        probe_ast,
                        probe_resolved,
                        db.prelude(),
                        &decls,
                        &to.ty,
                    )
                    .as_deref(),
                )
            ),
            None,
        ),
        glyph_typechecker::Assignability::NoRule => (
            Verdict::Undetermined,
            format!(
                "the checker has no rule comparing a `{from_ty}` value against a \
                 `{to_ty}` declaration, so a mismatch here is reported by nothing until \
                 `tsc` reads the emitted TypeScript on a full `glyph build`"
            ),
            None,
        ),
    };

    let because = int_article(because);
    let mut out = serde_json::Map::new();
    out.insert("path".to_string(), json!(display_path(&root, &path)));
    out.insert("module".to_string(), json!(anchor_module));
    out.insert("from".to_string(), from.value());
    out.insert("to".to_string(), to.value());
    out.insert("verdict".to_string(), json!(verdict.wire()));
    out.insert("because".to_string(), json!(because));
    fact(
        &mut out,
        "diagnostics",
        diagnostics,
        "the checker refuses nothing for this pairing, so no code is raised for it \
         anywhere"
            .to_string(),
    );
    out.insert("resolved_in".to_string(), json!(format!(
        "both types were resolved in the scope of module `{anchor_module}`, by declaring \
         `{}` and `{}` in a scratch copy of it",
        from.spelled, to.spelled
    )));
    Ok(to_json(&Value::Object(out)))
}

/// What an accepted record pairing means for a literal, named when the pairing
/// in hand carries fields the declared record does not have. The relation
/// compares two record types with width subtyping, so a value of the wider
/// type is accepted, as `tsc` accepts it. A key written in an object literal
/// where the record is declared is a different question, answered at the key:
/// E0210 (D57), which is TS2353 under `tsc`. Empty for every other pairing.
fn width_divergence(found: &Ty, declared: Option<&[RecordField]>) -> String {
    let (Ty::Record { fields }, Some(declared)) = (found, declared) else {
        return String::new();
    };
    let extra: Vec<String> = fields
        .iter()
        .filter(|f| !declared.iter().any(|d| d.name == f.name))
        .map(|f| format!("`{}`", f.name))
        .collect();
    if extra.is_empty() {
        return String::new();
    }
    format!(
        ". The value carries {} the declared record does not have. A value of that type \
         is accepted with them (width subtyping, as in `tsc`), but an object literal that \
         writes them where the record is declared is refused at each such key: E0210 \
         (D57), TS2353 under `tsc`",
        extra.join(", ")
    )
}

/// Read the address off the arguments.
///
/// A position wins when one is sent, because `path` alone is also how a call
/// addressed by identity says which project to count that identity in, exactly
/// as `glyph_impact` reads it.
fn read_symbol_address(args: &Value) -> Result<SymbolAddress, String> {
    let has_line = !matches!(args.get("line"), None | Some(Value::Null));
    let has_char = !matches!(args.get("character"), None | Some(Value::Null));
    let entity = args.get("entity");
    let has_entity = !matches!(entity, None | Some(Value::Null));

    if has_line || has_char {
        if has_entity {
            return Err(
                "send either `entity` or a position, not both. `path` beside `entity` names \
                 which project to count the identity in; `line` and `character` beside it are \
                 a second address, and two addresses can name two symbols."
                    .to_string(),
            );
        }
        if !(has_line && has_char) {
            return Err(
                "a position is `path`, `line` and `character` together. One half of a \
                 position addresses nothing."
                    .to_string(),
            );
        }
        return Ok(SymbolAddress::Position);
    }

    let (module, name, field) = read_entity(args)?;
    match field {
        Some(member) => Ok(SymbolAddress::Member {
            module,
            name,
            member,
        }),
        None => Ok(SymbolAddress::Entity { module, name }),
    }
}

/// Why `module::name.member` is not an address this tool takes, said from what
/// `module::name` turns out to be.
///
/// The refusal used to say "addresses a record field" for every dotted form
/// without reading the base, so `orders::OrderStatus.Paid` was called a record
/// field of a union and the caller was sent to `fields`, which is null on a
/// union with a `fields_absent` sentence saying the union declares none. A
/// refusal that states a false fact about the symbol and points at a null key
/// is the same error class as an answer that states a false fact.
fn member_is_not_an_address(
    project: &Project,
    root: &Path,
    module: &str,
    name: &str,
    member: &str,
) -> String {
    let head = format!(
        "`{module}::{name}.{member}` addresses a member of `{module}::{name}`, and this \
         tool describes a declaration."
    );
    let described = match describe_symbol(project, root, module, name) {
        Ok(d) => d,
        // The base does not resolve either, and that is the more useful thing
        // to say than anything about the member.
        Err(e) => return e,
    };
    let kind = described
        .get("kind")
        .and_then(|k| k.as_str())
        .unwrap_or_default();
    match kind {
        "record" => format!(
            "{head} Ask for `{module}::{name}` and read `{member}` out of `fields`, which \
             carries every field of the record with its type. `glyph_references` and \
             `glyph_impact` are the two that take the `Record.field` form."
        ),
        "union" => format!(
            "{head} `{module}::{name}` is a union, so `{member}` is a variant rather than a \
             field, and a variant is hoisted into module scope: ask for `{module}::{member}`, \
             which is the identity `glyph_references` and `glyph_impact` take for it too. \
             `glyph_symbol` on `{module}::{name}` lists every variant with its payload and \
             the syntax that constructs it."
        ),
        "interface" => format!(
            "{head} `{module}::{name}` is an interface, so `{member}` is a member rather \
             than a field: ask for `{module}::{name}` and read it out of `members`."
        ),
        other => format!(
            "{head} `{module}::{name}` is {}, which has no `{member}` to address. Only a \
             record takes the `Record.field` form, and `glyph_references` and `glyph_impact` \
             are the two tools that take it.",
            a_kind(other)
        ),
    }
}

/// What `module::name` turns out to be in the declaring module's AST.
enum DeclaredAs<'m> {
    /// A top-level declaration.
    Decl(&'m glyph_ast::Decl),
    /// A tagged-union variant, hoisted into module scope by the union that
    /// declares it.
    Variant {
        owner: &'m glyph_ast::TypeDecl,
        variant: &'m glyph_ast::UnionVariant,
    },
}

impl DeclaredAs<'_> {
    /// The span the answer reports as the symbol's range: the declaration's
    /// own extent, or the variant's.
    fn span(&self) -> glyph_ast::Span {
        match self {
            DeclaredAs::Decl(d) => d.span(),
            DeclaredAs::Variant { variant, .. } => variant.span,
        }
    }

    /// Whether the symbol is exported from its module. A variant is exported
    /// exactly when the union that hoists it is.
    fn is_public(&self) -> bool {
        match self {
            DeclaredAs::Decl(d) => d.is_public(),
            DeclaredAs::Variant { owner, .. } => owner.is_public,
        }
    }

    /// The annotations written above the declaration, which is where an
    /// `@example` is. A variant carries none of its own; the union's belong to
    /// the union.
    fn annotations(&self) -> &[glyph_ast::Annotation] {
        match self {
            DeclaredAs::Decl(d) => decl_annotations(d),
            DeclaredAs::Variant { .. } => &[],
        }
    }
}

/// The annotations of a declaration. A field read, one arm per `Decl`, so a
/// new declaration form has to decide rather than silently carry none.
fn decl_annotations(d: &glyph_ast::Decl) -> &[glyph_ast::Annotation] {
    match d {
        glyph_ast::Decl::Fn(x) => &x.annotations,
        glyph_ast::Decl::Type(x) => &x.annotations,
        glyph_ast::Decl::Const(x) => &x.annotations,
        glyph_ast::Decl::Component(x) => &x.annotations,
        glyph_ast::Decl::Interface(x) => &x.annotations,
        glyph_ast::Decl::Import(_) => &[],
    }
}

/// Find what `name` is declared as in `module`'s AST, resolved through the
/// module's own symbol table rather than by scanning for a spelling: that is
/// what makes a hoisted union variant answer with the union that declares it.
fn declared_as<'m>(
    module_ast: &'m glyph_ast::Module,
    symbols: &glyph_resolver::SymbolTable,
    by_name: &std::collections::HashMap<glyph_ast::Ident, SymbolId>,
    module: &str,
    name: &str,
) -> Result<DeclaredAs<'m>, String> {
    let Some(sym) = by_name.get(name).and_then(|id| symbols.get(*id)) else {
        return Err(format!(
            "module `{module}` declares no top-level name `{name}`, so `{module}::{name}` is \
             not a symbol of this project. Nothing is described here rather than an empty \
             description, which would read as a symbol with no shape."
        ));
    };
    let decl_idx = match &sym.kind {
        SymbolKind::Function { decl_idx }
        | SymbolKind::Component { decl_idx }
        | SymbolKind::Type { decl_idx }
        | SymbolKind::Const { decl_idx }
        | SymbolKind::Variant { decl_idx } => *decl_idx,
        // An import re-binds another module's declaration. The symbol is that
        // declaration, under the module that declares it, which is the same
        // rule `glyph_impact` applies.
        _ => {
            return Err(format!(
                "`{name}` in module `{module}` is an import binding rather than a \
                 declaration. A symbol is described where it is declared, so ask about it \
                 under the module that declares it."
            ))
        }
    };
    let Some(decl) = module_ast.items.get(decl_idx as usize) else {
        return Err(format!(
            "`{module}::{name}` resolves to a declaration index this module's AST does not \
             hold, so there is nothing to read."
        ));
    };
    if !matches!(sym.kind, SymbolKind::Variant { .. }) {
        return Ok(DeclaredAs::Decl(decl));
    }
    let glyph_ast::Decl::Type(owner) = decl else {
        return Err(format!(
            "`{module}::{name}` is recorded as a variant of a declaration that is not a \
             `type`, so its union cannot be read."
        ));
    };
    let glyph_ast::TypeExpr::Union { variants, .. } = &owner.body else {
        return Err(format!(
            "`{module}::{name}` is recorded as a variant of `{}`, whose body is not a \
             variant list, so the variant cannot be read from it.",
            owner.name
        ));
    };
    let Some(variant) = variants.iter().find(|v| v.name.as_ref() == name) else {
        return Err(format!(
            "`{}` declares no variant `{name}`, though the module's symbol table records \
             one.",
            owner.name
        ));
    };
    Ok(DeclaredAs::Variant { owner, variant })
}

/// What kind of symbol this is, in the vocabulary the answer reports.
///
/// A `type` is named by its body rather than by the keyword: a caller acts on
/// a record differently from a tagged union, and both are written `type`. An
/// `interface` is its own kind and never `type`, because its members are a
/// different fact from a record's fields.
fn symbol_kind_str(what: &DeclaredAs<'_>) -> &'static str {
    match what {
        DeclaredAs::Variant { .. } => "variant",
        DeclaredAs::Decl(glyph_ast::Decl::Fn(_)) => "function",
        DeclaredAs::Decl(glyph_ast::Decl::Component(_)) => "component",
        DeclaredAs::Decl(glyph_ast::Decl::Const(_)) => "const",
        DeclaredAs::Decl(glyph_ast::Decl::Interface(_)) => "interface",
        DeclaredAs::Decl(glyph_ast::Decl::Import(_)) => "import",
        DeclaredAs::Decl(glyph_ast::Decl::Type(t)) => match &t.body {
            glyph_ast::TypeExpr::Union { .. } => "union",
            glyph_ast::TypeExpr::Record { .. } => "record",
            glyph_ast::TypeExpr::StringLiteralUnion { .. } => "string-literal-union",
            glyph_ast::TypeExpr::Fn { .. } => "function-type",
            glyph_ast::TypeExpr::Extern { .. } => "extern-ts",
            glyph_ast::TypeExpr::TypeOf { .. } => "typeof",
            glyph_ast::TypeExpr::Path { .. } | glyph_ast::TypeExpr::Generic { .. } => "alias",
        },
    }
}

/// Whether a `match` whose scrutinee has this symbol's type must name every
/// case, as `(answer, reason it is absent)`.
///
/// Three answers, not two. `true` and `false` are what the exhaustiveness
/// check does; `null` is where the answer belongs to a declaration this one
/// only names, and stating `false` there would be the manufactured answer:
/// a match over an alias for a tagged union is checked, and a caller told
/// `false` would drop an arm believing nothing stops it.
fn exhaustive_match_pair(what: &DeclaredAs<'_>, ty: Option<&Ty>) -> (Value, Value) {
    let absent = |why: String| (Value::Null, json!(why));
    match what {
        DeclaredAs::Variant { owner, .. } => absent(format!(
            "a variant is a constructor of `{}`, not a type of its own. Ask about `{}` for \
             the rule that governs a `match` over it.",
            owner.name, owner.name
        )),
        DeclaredAs::Decl(glyph_ast::Decl::Type(t)) => match &t.body {
            glyph_ast::TypeExpr::Union { .. } | glyph_ast::TypeExpr::StringLiteralUnion { .. } => {
                (json!(true), Value::Null)
            }
            glyph_ast::TypeExpr::Record { .. } | glyph_ast::TypeExpr::Fn { .. } => {
                (json!(false), Value::Null)
            }
            glyph_ast::TypeExpr::Path { .. } | glyph_ast::TypeExpr::Generic { .. } => {
                absent(format!(
                    "`{}` is declared as another type rather than as a case list, so whether \
                     a `match` over it must be exhaustive belongs to whatever that names.",
                    t.name
                ))
            }
            glyph_ast::TypeExpr::Extern { .. } => absent(format!(
                "`{}` is an `extern_ts` escape. What is inside the string is checked by \
                 `tsc` and Glyph's own checker reads no cases in it.",
                t.name
            )),
            glyph_ast::TypeExpr::TypeOf { .. } => absent(format!(
                "`{}` is a `typeof` body, whose cases belong to the value it names.",
                t.name
            )),
        },
        // A value of any other declared type carries no case list, so the
        // exhaustiveness check requires no coverage over it. Read from the
        // lowered type rather than from the keyword, because a `const` can be
        // annotated with a union and `match CONST { ... }` is checked.
        DeclaredAs::Decl(_) => match ty {
            Some(Ty::Union { .. }) | Some(Ty::StringLiteralUnion(_)) => (json!(true), Value::Null),
            Some(Ty::Named { .. }) | Some(Ty::Imported { .. }) => absent(
                "this symbol's type is another declaration's name, so whether a `match` over \
                 it must be exhaustive belongs to that declaration."
                    .to_string(),
            ),
            Some(Ty::Unknown) | None => absent(
                "the compiler did not lower a type for this symbol, so it holds no case list \
                 to answer from."
                    .to_string(),
            ),
            Some(_) => (json!(false), Value::Null),
        },
    }
}

/// The symbol's own type, from the queries the checker runs.
///
/// A `fn`, a `component` and a `const` go through `glyph_db::decl_ty`, the
/// memoized query the checker itself reads a signature out of. `decl_ty`
/// answers `Unknown` for a `type` and an `interface` by design (their bodies
/// are not signatures), so those are lowered here by the same `Lowerer` that
/// query is built on, applied to the body instead of to the signature. An
/// unannotated `const` has no written type, and `decl_ty` answers the type its
/// initializer has (G433), the type every use of it is checked against.
fn declared_ty(project: &Project, file: SourceFile, what: &DeclaredAs<'_>, name: &str) -> Option<Ty> {
    let db = &project.db;
    let ident: glyph_ast::Ident = Arc::from(name);
    match what {
        DeclaredAs::Decl(decl @ (glyph_ast::Decl::Fn(_) | glyph_ast::Decl::Component(_))) => {
            match glyph_db::decl_ty(db, file, ident).ty() {
                Ty::Unknown => body_lowered(project, file, decl),
                ty => Some(ty.clone()),
            }
        }
        // An unannotated `const` is its initializer's type (G433), which
        // `decl_ty` answers. `Unknown` there is an undecidable initializer, and
        // `None` here states that absence.
        DeclaredAs::Decl(glyph_ast::Decl::Const(_)) => {
            match glyph_db::decl_ty(db, file, ident).ty() {
                Ty::Unknown => None,
                ty => Some(ty.clone()),
            }
        }
        DeclaredAs::Decl(decl) => body_lowered(project, file, decl),
        DeclaredAs::Variant { variant, .. } => {
            let resolved = glyph_db::resolve(db, file);
            let resolved_module = resolved.resolved()?;
            let lowerer = Lowerer::new(resolved_module, db.prelude());
            Some(crate::analysis::variant_ty(
                &variant.name,
                variant.payload.as_ref(),
                &lowerer,
            ))
        }
    }
}

/// The declaration's type lowered from its body, through the `Lowerer` the
/// `decl_ty` query is built on.
fn body_lowered(project: &Project, file: SourceFile, decl: &glyph_ast::Decl) -> Option<Ty> {
    let db = &project.db;
    let resolved = glyph_db::resolve(db, file);
    let resolved_module = resolved.resolved()?;
    let lowerer = Lowerer::new(resolved_module, db.prelude());
    let types = glyph_db::type_map(db, file);
    crate::analysis::declaration_ty(decl, &lowerer, types.type_map())
}

/// A key that is always present, carrying either the fact or the reason it is
/// not held. Both halves are written for every symbol, so a caller checking
/// for a key never has to tell "this surface does not report it" apart from
/// "this symbol has none".
fn fact(out: &mut serde_json::Map<String, Value>, key: &str, value: Option<Value>, absent: String) {
    match value {
        Some(v) => {
            out.insert(key.to_string(), v);
            out.insert(format!("{key}_absent"), Value::Null);
        }
        None => {
            out.insert(key.to_string(), Value::Null);
            out.insert(format!("{key}_absent"), json!(absent));
        }
    }
}

/// The record's fields, when the symbol is one.
fn fields_value(kind: &str, ty: Option<&Ty>) -> Option<Value> {
    if kind != "record" {
        return None;
    }
    let Some(Ty::Record { fields }) = ty else {
        return None;
    };
    Some(Value::Array(
        fields
            .iter()
            .map(|f| {
                json!({
                    "name": f.name.as_ref(),
                    "type": display_ty(&f.ty),
                    "optional": f.optional,
                })
            })
            .collect(),
    ))
}

/// The union's variants, each with its payload and the syntax that constructs
/// it.
///
/// `construct` is the string `display_ty` prints for that variant inside its
/// own union, so the syntax handed over is the compiler's rendering of the
/// declaration rather than a second spelling of it.
fn variants_value(ty: Option<&Ty>) -> Option<Value> {
    let Some(Ty::Union { variants }) = ty else {
        return None;
    };
    Some(Value::Array(
        variants.iter().map(variant_value).collect(),
    ))
}

fn variant_value(v: &glyph_typechecker::UnionVariant) -> Value {
    let mut out = serde_json::Map::new();
    out.insert("name".to_string(), json!(v.name.as_ref()));
    fact(
        &mut out,
        "payload",
        v.payload.as_ref().map(|p| json!(display_ty(p))),
        format!("`{}` is declared with no payload.", v.name),
    );
    out.insert(
        "construct".to_string(),
        json!(display_ty(&Ty::Union {
            variants: vec![v.clone()],
        })),
    );
    Value::Object(out)
}

/// The literal set of a string-literal union (D30). Its members are values
/// rather than named constructors, so they are reported as their own field
/// instead of under `variants`.
fn literals_value(ty: Option<&Ty>) -> Option<Value> {
    let Some(Ty::StringLiteralUnion(values)) = ty else {
        return None;
    };
    Some(json!(values))
}

/// A callable's parameters, in order, as the checker lowered them.
fn parameters_value(kind: &str, ty: Option<&Ty>) -> Option<Value> {
    if kind != "function" && kind != "component" && kind != "function-type" {
        return None;
    }
    let Some(Ty::Fn { params, .. }) = ty else {
        return None;
    };
    Some(Value::Array(
        params
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let mut out = serde_json::Map::new();
                out.insert("ordinal".to_string(), json!(i + 1));
                fact(
                    &mut out,
                    "name",
                    p.name.as_ref().map(|n| json!(n.as_ref())),
                    "this parameter is declared without a name. Glyph's own `fn` always \
                     names one; the standard library's surface does not always."
                        .to_string(),
                );
                // A parameter the compiler lowered no type for renders `?`
                // through `display_ty`, and a `?` is neither a type nor an
                // absence. 76 of the 100 stdlib signatures the checker models
                // carry one, because the tables model a function's arity and
                // its return and leave the parameters `unknown`.
                fact(
                    &mut out,
                    "type",
                    match &p.ty {
                        Ty::Unknown => None,
                        ty => Some(json!(display_ty(ty))),
                    },
                    "the compiler lowered no type for this parameter, so nothing here \
                     compares an argument at this position. A stdlib function's table \
                     models its arity and its return and leaves a parameter `unknown`; a \
                     Glyph declaration reaches the same state through an `extern_ts` or a \
                     `typeof` annotation. `tsc` on the emitted TypeScript is what reads it."
                        .to_string(),
                );
                out.insert("owned".to_string(), json!(p.owned));
                out.insert("optional".to_string(), json!(p.optional));
                Value::Object(out)
            })
            .collect(),
    ))
}

/// The type parameters a type mentions, in the order it mentions them and
/// without repeats.
///
/// Read off the `Ty` the checker holds rather than parsed back out of its
/// rendering, so `fn(Array<T>, fn(T) -> bool) -> Array<T>` reports `["T"]` and
/// a signature that names none reports an empty list that means it.
fn signature_generics(ty: &Ty) -> Vec<String> {
    fn walk(ty: &Ty, out: &mut Vec<String>) {
        match ty {
            Ty::Param { name, .. } => {
                let name = name.to_string();
                if !out.contains(&name) {
                    out.push(name);
                }
            }
            Ty::App { base, args } => {
                walk(base, out);
                for a in args {
                    walk(a, out);
                }
            }
            Ty::Fn {
                params, return_ty, ..
            } => {
                for p in params {
                    walk(&p.ty, out);
                }
                walk(return_ty, out);
            }
            Ty::Record { fields } => {
                for f in fields {
                    walk(&f.ty, out);
                }
            }
            Ty::Union { variants } => {
                for v in variants {
                    if let Some(p) = &v.payload {
                        walk(p, out);
                    }
                }
            }
            Ty::Pending(inner) => walk(inner, out),
            Ty::Unknown
            | Ty::Prim(_)
            | Ty::UnknownTop
            | Ty::Never
            | Ty::Named { .. }
            | Ty::StringLiteralUnion(_)
            | Ty::LiteralJoin(_)
            | Ty::Imported { .. } => {}
        }
    }
    let mut out = Vec::new();
    walk(ty, &mut out);
    out
}

/// An interface's members: each one's name, whether it is a method or a
/// property, and its type.
fn members_value(what: &DeclaredAs<'_>, ty: Option<&Ty>) -> Option<Value> {
    let DeclaredAs::Decl(glyph_ast::Decl::Interface(i)) = what else {
        return None;
    };
    // The lowered form is the record shape a value satisfying the interface
    // carries, in member order, so the two lists index together.
    let Some(Ty::Record { fields }) = ty else {
        return None;
    };
    Some(Value::Array(
        i.members
            .iter()
            .zip(fields.iter())
            .map(|(m, f)| {
                json!({
                    "name": f.name.as_ref(),
                    "kind": match m {
                        glyph_ast::InterfaceMember::Method { .. } => "method",
                        glyph_ast::InterfaceMember::Field(_) => "property",
                    },
                    "type": display_ty(&f.ty),
                    "optional": f.optional,
                })
            })
            .collect(),
    ))
}

/// The `@example` expressions written above the declaration, verbatim.
///
/// Verbatim because each one is a Glyph expression the compiler compiles and
/// runs as part of `glyph check`: it is a usage of this symbol that is known
/// to work, which is exactly what makes it worth handing over.
fn examples_value(what: &DeclaredAs<'_>) -> Option<Value> {
    let examples: Vec<Value> = what
        .annotations()
        .iter()
        .filter(|a| a.name.as_ref() == "example")
        .map(|a| json!(a.raw_args.trim()))
        .collect();
    (!examples.is_empty()).then_some(Value::Array(examples))
}

/// The generic parameters the declaration takes, in order.
fn generics_value(what: &DeclaredAs<'_>) -> Vec<String> {
    let names = |gs: &[glyph_ast::GenericParam]| gs.iter().map(|g| g.name.to_string()).collect();
    match what {
        DeclaredAs::Decl(glyph_ast::Decl::Fn(f)) => names(&f.generics),
        DeclaredAs::Decl(glyph_ast::Decl::Component(c)) => names(&c.generics),
        DeclaredAs::Decl(glyph_ast::Decl::Type(t)) => names(&t.generics),
        DeclaredAs::Decl(glyph_ast::Decl::Interface(i)) => names(&i.generics),
        DeclaredAs::Decl(_) | DeclaredAs::Variant { .. } => Vec::new(),
    }
}

/// Why a record has no `construct` string of its own.
const RECORD_CONSTRUCT: &str =
    "a record is not constructed by naming it. Write a bare object literal and let the \
     annotation carry the type (`let o: Order = { id: \"a\", total: 0, }`), with every field \
     of `fields` present and a trailing comma. There is no `Order { ... }` form.";

/// The whole description of one symbol.
fn describe_symbol(
    project: &Project,
    root: &Path,
    module: &str,
    name: &str,
) -> Result<Value, String> {
    let db = &project.db;
    let Some((fpath, entry)) = project
        .searched()
        .into_iter()
        .find(|(_, f)| f.module_path == module)
    else {
        // A stdlib module is not a file of this project and is still a module
        // the compiler holds: the resolver registers its exports, the emitter
        // writes its import, and `import std/result { Result }` resolves
        // through it. So `std/result::Result` is an identity to answer rather
        // than one to refuse (G231).
        if let Some(answer) = describe_stdlib_symbol(project, root, module, name) {
            return answer;
        }
        let held: Vec<&str> = project
            .files
            .values()
            .map(|f| f.module_path.as_str())
            .collect();
        return Err(format!(
            "no file of this project is module `{module}`, so `{module}::{name}` names no \
             declaration here. The project holds {}.",
            if held.is_empty() {
                "no modules".to_string()
            } else {
                held.join(", ")
            }
        ));
    };
    let file = entry.file;
    let parsed = glyph_db::parse_module(db, file);
    let Some(module_ast) = parsed.module() else {
        return Err(format!(
            "module `{module}` does not parse, so nothing in it has a shape to describe. \
             `glyph_diagnostics` on its file reports why."
        ));
    };
    let symbols = glyph_db::module_symbols(db, file);
    let Some(table) = symbols.symbols() else {
        return Err(format!(
            "module `{module}` does not resolve, so `{module}::{name}` is not keyed to a \
             declaration and nothing here can be read off it."
        ));
    };
    let what = declared_as(module_ast, &table.table, &table.by_name, module, name)?;
    let _spelling = glyph_typechecker::IssueSpelling::for_symbols(table);

    let ty = declared_ty(project, file, &what, name);
    let kind = symbol_kind_str(&what);
    let origin = symbol_origin(project, root, module, name);
    let (origin_wire, origin_absent) = Origin::pair(origin.as_ref());
    let (exhaustive, exhaustive_absent) = exhaustive_match_pair(&what, ty.as_ref());

    let text = file.source_text(db);
    let index = LineIndex::new(text);
    let span = what.span();

    let mut out = serde_json::Map::new();
    out.insert("entity".to_string(), json!(format!("{module}::{name}")));
    out.insert("module".to_string(), json!(module));
    out.insert("name".to_string(), json!(name));
    // `kind`, `path` and `range` are pairs for the reason every other fact is:
    // a symbol the compiler carries rather than a project file declares has no
    // source to point at, and an omitted key and an absent one read the same.
    fact(&mut out, "kind", Some(json!(kind)), String::new());
    out.insert("pub".to_string(), json!(what.is_public()));
    out.insert("generics".to_string(), json!(generics_value(&what)));
    fact(
        &mut out,
        "path",
        Some(json!(display_path(root, fpath))),
        String::new(),
    );
    fact(
        &mut out,
        "range",
        Some(range_json(&index, text, span.start, span.end)),
        String::new(),
    );
    out.insert("origin".to_string(), origin_wire);
    out.insert("origin_absent".to_string(), origin_absent);
    out.insert(
        "origin_detail".to_string(),
        json!(origin.as_ref().map(Origin::detail)),
    );

    fact(
        &mut out,
        "type",
        ty.as_ref()
            .filter(|t| !matches!(t, Ty::Unknown))
            .map(|t| json!(display_ty(t))),
        format!(
            "the compiler lowered no type for `{module}::{name}`. A declaration whose body \
             is an `extern_ts` escape or a `typeof` has none in Glyph's own type system: what \
             is inside is checked by `tsc`. An unannotated `const` whose initializer the \
             checker cannot type (an npm value, an `extern_ts` result) has none either, so no \
             check reads a type for it. Write the annotation to get one."
        ),
    );
    fact(
        &mut out,
        "fields",
        fields_value(kind, ty.as_ref()),
        format!("`{module}::{name}` is {} and declares no record fields.", a_kind(kind)),
    );
    fact(
        &mut out,
        "variants",
        variants_value(ty.as_ref()),
        format!(
            "`{module}::{name}` is {} and has no variant list. A variant is a named \
             constructor of a tagged union.",
            a_kind(kind)
        ),
    );
    fact(
        &mut out,
        "literals",
        literals_value(ty.as_ref()),
        format!(
            "`{module}::{name}` is {} rather than a union of string literals, so it has no \
             literal set.",
            a_kind(kind)
        ),
    );
    fact(
        &mut out,
        "parameters",
        parameters_value(kind, ty.as_ref()),
        format!("`{module}::{name}` is {} and takes no parameters.", a_kind(kind)),
    );
    fact(
        &mut out,
        "returns",
        match (kind, ty.as_ref()) {
            ("function" | "component" | "function-type", Some(Ty::Fn { return_ty, .. })) => {
                Some(json!(display_ty(return_ty)))
            }
            _ => None,
        },
        format!("`{module}::{name}` is {} and returns nothing to a caller.", a_kind(kind)),
    );
    fact(
        &mut out,
        "async",
        match (kind, ty.as_ref()) {
            ("function" | "component" | "function-type", Some(Ty::Fn { is_async, .. })) => {
                Some(json!(is_async))
            }
            _ => None,
        },
        format!("`{module}::{name}` is {} and is not called, so it is neither async nor not.", a_kind(kind)),
    );
    fact(
        &mut out,
        "members",
        members_value(&what, ty.as_ref()),
        format!(
            "`{module}::{name}` is {} rather than an interface, so it declares no members.",
            a_kind(kind)
        ),
    );
    fact(
        &mut out,
        "owner",
        match &what {
            DeclaredAs::Variant { owner, .. } => Some(json!(format!("{module}::{}", owner.name))),
            DeclaredAs::Decl(_) => None,
        },
        format!(
            "`{module}::{name}` is {} and is declared at a module's top level, so no other \
             declaration owns it.",
            a_kind(kind)
        ),
    );
    fact(
        &mut out,
        "construct",
        match (&what, ty.as_ref()) {
            (DeclaredAs::Variant { .. }, Some(t)) => Some(json!(display_ty(t))),
            _ => None,
        },
        match kind {
            "record" => RECORD_CONSTRUCT.to_string(),
            "union" => "a tagged union is constructed through one of its variants. \
                 `variants[].construct` carries the syntax of each."
                .to_string(),
            _ => format!(
                "`{module}::{name}` is {} and has no construction syntax of its own.",
                a_kind(kind)
            ),
        },
    );
    out.insert("exhaustive_match".to_string(), exhaustive);
    out.insert("exhaustive_match_absent".to_string(), exhaustive_absent);
    fact(
        &mut out,
        "examples",
        examples_value(&what),
        format!("no `@example` is written above `{module}::{name}`."),
    );
    Ok(Value::Object(out))
}

/// Why a symbol the compiler carries has no file and no span.
const STDLIB_NO_SOURCE: &str =
    "the stdlib is TypeScript the compiler carries and stages into the build \
     (`runtime/std/*.ts`), not Glyph source under this project, so there is no `.glyph` file \
     holding this declaration and no span in one to report";

/// The description of a symbol a stdlib module declares.
///
/// `None` when `module` is not a stdlib module the compiler carries, which is
/// what sends `describe_symbol` on to its own refusal.
///
/// Built from three tables the compiler already keeps: the resolver's export
/// surface, which decides whether `module::name` names anything at all; the
/// checker's builtin-union table, which is the same one exhaustiveness counts
/// against; and the checker's stdlib signature tables, read through
/// `glyph_typechecker::stdlib_signature`, which are the types it holds a use
/// of a stdlib export against. The third was missing until 0.1.123's review
/// caught the consequence: `std/array::filter` came back with no kind and a
/// sentence saying the checker does not read the stdlib, over a signature the
/// same binary publishes in `glyph llms --json` and enforces at a call site.
/// Nothing here is read off the TypeScript: what the compiler does not model is
/// absent with the reason, not guessed from a name.
fn describe_stdlib_symbol(
    project: &Project,
    root: &Path,
    module: &str,
    name: &str,
) -> Option<Result<Value, String>> {
    let stubs = StdlibStubs::new();
    let exports = stubs.exports_of(&module_path_from_key(module))?;
    if !exports.contains(name) {
        // `names` is a `BTreeSet`, so the list is already in a stable order.
        let listed: Vec<&str> = exports.names.iter().map(|s| s.as_ref()).collect();
        return Some(Err(format!(
            "`{module}` is a stdlib module the compiler carries and it exports no `{name}`, \
             so `{module}::{name}` names no declaration. It exports {}.",
            listed.join(", ")
        )));
    }

    let union = glyph_typechecker::builtin_union(module, name);
    let owner = glyph_typechecker::builtin_union_of_variant(module, name);
    let variant = owner
        .as_ref()
        .and_then(|u| u.variants.iter().find(|v| v.name == name).cloned());
    // The type the checker's own stdlib signature tables hold for this export,
    // which is the type it checks a use against. They read the prelude and
    // nothing else, so building one here is the whole cost.
    let signature = glyph_typechecker::stdlib_signature(&build_prelude(), module, name);
    let kind = match (&union, &variant, &signature) {
        (Some(_), _, _) => Some("union"),
        (None, Some(_), _) => Some("variant"),
        (None, None, Some(Ty::Fn { .. })) => Some("function"),
        (None, None, Some(_)) => Some("value"),
        (None, None, None) => None,
    };
    // Why the compiler holds no kind for this name. It is exported, it is not
    // one of the unions the checker models, and the checker's signature tables
    // hold no type for it either, so what it is lives in the TypeScript `tsc`
    // checks.
    let kind_absent = format!(
        "`{module}` exports `{name}` and the compiler models neither a declaration nor a \
         signature for it. It carries a declaration for the tagged unions it checks matches \
         against ({}), and its stdlib signature tables carry a signature for the stdlib \
         exports it types a use of; `{module}::{name}` is in neither, so its shape is in \
         the TypeScript the compiler stages for `tsc` and no Glyph pass reads it.",
        glyph_typechecker::builtin_unions()
            .iter()
            .map(|u| format!("`{}::{}`", u.module, u.name))
            .collect::<Vec<_>>()
            .join(", ")
    );

    let origin = symbol_origin(project, root, module, name);
    let (origin_wire, origin_absent) = Origin::pair(origin.as_ref());

    let mut out = serde_json::Map::new();
    out.insert("entity".to_string(), json!(format!("{module}::{name}")));
    out.insert("module".to_string(), json!(module));
    out.insert("name".to_string(), json!(name));
    fact(&mut out, "kind", kind.map(|k| json!(k)), kind_absent.clone());
    // Every name a stdlib module exports is reachable by an import of that
    // module, which is what `pub` says for a project declaration.
    out.insert("pub".to_string(), json!(true));
    out.insert(
        "generics".to_string(),
        json!(match (&union, &signature) {
            (Some(u), _) => u.generics.iter().map(|g| g.to_string()).collect(),
            // The type parameters a modeled signature names, in the order the
            // type mentions them. Read out of the table rather than left empty:
            // `filter` is `fn(Array<T>, fn(T) -> bool) -> Array<T>` and an empty
            // list would say it takes none.
            (None, Some(ty)) => signature_generics(ty),
            (None, None) => Vec::new(),
        }),
    );
    fact(&mut out, "path", None, STDLIB_NO_SOURCE.to_string());
    fact(&mut out, "range", None, STDLIB_NO_SOURCE.to_string());
    out.insert("origin".to_string(), origin_wire);
    out.insert("origin_absent".to_string(), origin_absent);
    out.insert(
        "origin_detail".to_string(),
        json!(origin.as_ref().map(Origin::detail)),
    );

    // The type of the declaration as a whole. The compiler holds one for a
    // union it models and for nothing else here, and the union's is written
    // the way a program writes it, with its generic parameters applied.
    let type_value = union
        .as_ref()
        .map(|u| {
            json!(if u.generics.is_empty() {
                u.display.to_string()
            } else {
                format!("{}<{}>", u.display, u.generics.join(", "))
            })
        })
        // A modeled export's type is the signature the checker holds, rendered
        // by the same `display_ty` a diagnostic prints and `glyph llms --json`
        // publishes, so the three cannot say different things about one export.
        .or_else(|| signature.as_ref().map(|ty| json!(display_ty(ty))));
    // The reason a fact is absent, in the two shapes this branch has: one for
    // a declaration the compiler models, which reads the way the project
    // branch's does, and one for a name it does not, which says so instead of
    // claiming the symbol is something it was never read to be.
    let because = |what: &str| match kind {
        Some(k) => format!("`{module}::{name}` is {} and {what}.", a_kind(k)),
        None => kind_absent.clone(),
    };

    fact(&mut out, "type", type_value, because("has no type the compiler lowered"));
    fact(&mut out, "fields", None, because("declares no record fields"));
    fact(
        &mut out,
        "variants",
        union.as_ref().map(|u| {
            Value::Array(
                u.variants
                    .iter()
                    .map(|v| VariantShape::builtin(v).value())
                    .collect(),
            )
        }),
        match &owner {
            Some(u) => format!(
                "`{module}::{name}` is a variant of `{}::{}` and has no variant list of its \
                 own.",
                u.module, u.name
            ),
            None => because("has no variant list"),
        },
    );
    fact(
        &mut out,
        "literals",
        None,
        because("is not a union of string literals, so it has no literal set"),
    );
    fact(
        &mut out,
        "parameters",
        parameters_value(kind.unwrap_or(""), signature.as_ref()),
        because("takes no parameters"),
    );
    fact(
        &mut out,
        "returns",
        match &signature {
            Some(Ty::Fn { return_ty, .. }) => Some(json!(display_ty(return_ty))),
            _ => None,
        },
        because("returns nothing to a caller"),
    );
    fact(
        &mut out,
        "async",
        match &signature {
            Some(Ty::Fn { is_async, .. }) => Some(json!(is_async)),
            _ => None,
        },
        because("is not called, so it is neither async nor not"),
    );
    fact(
        &mut out,
        "members",
        None,
        because("is not an interface, so it declares no members"),
    );
    fact(
        &mut out,
        "owner",
        owner
            .as_ref()
            .map(|u| json!(format!("{}::{}", u.module, u.name))),
        format!("`{module}::{name}` is not a variant, so no declaration owns it."),
    );
    fact(
        &mut out,
        "construct",
        variant.as_ref().map(|v| {
            json!(VariantShape::builtin(v)
                .construct
                .clone()
                .unwrap_or_else(|| v.name.to_string()))
        }),
        match &union {
            Some(_) => "a tagged union is constructed through one of its variants. \
                 `variants[].construct` carries the syntax of each."
                .to_string(),
            None => because("has no construction syntax of its own"),
        },
    );
    let (exhaustive, exhaustive_absent) = match (&union, &owner) {
        (Some(_), _) => (json!(true), Value::Null),
        (None, Some(u)) => (
            Value::Null,
            json!(format!(
                "a variant is a constructor of `{}::{}`, not a type of its own. Ask about \
                 `{}::{}` for the rule that governs a `match` over it.",
                u.module, u.name, u.module, u.name
            )),
        ),
        (None, None) => (
            Value::Null,
            json!(because("is not a tagged union, so no `match` over it is checked \
                           for exhaustiveness")),
        ),
    };
    out.insert("exhaustive_match".to_string(), exhaustive);
    out.insert("exhaustive_match_absent".to_string(), exhaustive_absent);
    fact(
        &mut out,
        "examples",
        None,
        format!(
            "`{module}::{name}` is carried by the compiler rather than written in Glyph \
             source, so there is no declaration for an `@example` to sit above."
        ),
    );
    Some(Ok(Value::Object(out)))
}

/// A kind with its article, for a sentence that says what a symbol is instead
/// of what it is not.
fn a_kind(kind: &str) -> String {
    match kind {
        "interface" => "an interface".to_string(),
        "alias" => "an alias".to_string(),
        "extern-ts" => "an `extern_ts` escape".to_string(),
        "import" => "an import".to_string(),
        other => format!("a {other}"),
    }
}

fn tool_symbol(args: &Value, server: &mut Server) -> Result<String, String> {
    let root = server.root.clone();
    match read_symbol_address(args)? {
        SymbolAddress::Entity { module, name } => {
            // Addressed by identity, with a file accepted as a way of naming
            // which project to count that identity in. The same rule
            // `glyph_impact` reads.
            let (project_root, target) = match args.get("path") {
                None | Some(Value::Null) => {
                    let found = impact_root(&root)?;
                    (found.clone(), found)
                }
                Some(_) => {
                    let (path, _) = read_file(args, &root)?;
                    (crate::module_root_for(&path, &root), path)
                }
            };
            let project = server.project(&project_root, &target);
            Ok(to_json(&describe_symbol(project, &root, &module, &name)?))
        }
        SymbolAddress::Member {
            module,
            name,
            member,
        } => {
            let (project_root, target) = match args.get("path") {
                None | Some(Value::Null) => {
                    let found = impact_root(&root)?;
                    (found.clone(), found)
                }
                Some(_) => {
                    let (path, _) = read_file(args, &root)?;
                    (crate::module_root_for(&path, &root), path)
                }
            };
            let project = server.project(&project_root, &target);
            Err(member_is_not_an_address(
                project, &root, &module, &name, &member,
            ))
        }
        SymbolAddress::Position => {
            let (path, text) = read_file(args, &root)?;
            let (line, character) = position(args)?;
            let offset = LineIndex::new(&text).offset(&text, line, character);
            let this_module = module_key(&path, &root);
            let Some(a) = analyze_full(&text) else {
                return Err(format!(
                    "{} does not parse, so no name at that position is resolved to a symbol. \
                     `glyph_diagnostics` on it reports why.",
                    display_path(&root, &path)
                ));
            };
            let target = a.symbol_target(offset, &text, &this_module);
            let (module, name) = match target {
                Some(SymbolTarget::Global { module, name }) => (module, name),
                Some(SymbolTarget::Local) => {
                    return Err(
                        "that position is on a file-private binding: a `let`, a parameter, a \
                         `match` binding or a lambda parameter. It has no `module::name` \
                         identity, so there is no symbol here to describe. `glyph_hover` at \
                         the same position answers with its type."
                            .to_string(),
                    )
                }
                None => {
                    // A prelude name is keyed by the stdlib module that
                    // declares it (G231), so `Result` here addresses
                    // `std/result::Result` rather than nothing. The residue
                    // the prelude carries and no stdlib module declares still
                    // addresses no declaration, and says which it is.
                    if let Some(prelude_name) = a.prelude_name_at(offset) {
                        return match glyph_resolver::prelude_declaring_module(prelude_name) {
                            Some(sym_module) => {
                                let project_root = crate::module_root_for(&path, &root);
                                let project = server.project(&project_root, &path);
                                Ok(to_json(&describe_symbol(
                                    project,
                                    &root,
                                    sym_module,
                                    prelude_name,
                                )?))
                            }
                            None => Err(format!(
                                "`{prelude_name}` is a prelude name the compiler carries and \
                                 no stdlib module declares, so it has no `module::name` \
                                 identity to describe. The prelude names that do have one \
                                 are re-exports of a stdlib module: `Result`, `Ok` and `Err` \
                                 from `std/result`, `Option`, `Some` and `None` from \
                                 `std/option`, `Nullable` from `std/nullable`."
                            )),
                        };
                    }
                    return Err(
                        "that position is not on a name the resolver bound. A keyword, a \
                         literal and whitespace each address no symbol of this project."
                            .to_string(),
                    );
                }
            };
            let project_root = crate::module_root_for(&path, &root);
            let project = server.project(&project_root, &path);
            Ok(to_json(&describe_symbol(project, &root, &module, &name)?))
        }
    }
}

/// Search the whole server root's top-level declarations.
///
/// This tool spans project boundaries by design: an agent asking "where is
/// `parse_row`" wants the answer from every project under the root, not just
/// the one holding some file it happened to name. Each project is answered
/// from its own database, because a module path is counted per project (D41)
/// and one walk over the lot would report two declarations under a single
/// `module::name`.
fn tool_symbols(args: &Value, server: &mut Server) -> Result<String, String> {
    let query = args
        .get("query")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();
    let root = server.root.clone();

    // Every project under the server root, each answered from its own
    // database. Module paths are counted per project (D41), so an entity
    // identity is only meaningful inside one, and merging two projects into a
    // single walk would report two declarations under one `module::name`.
    let mut files = Vec::new();
    collect_glyph_files(&root, &mut files);
    let roots: BTreeSet<PathBuf> = files
        .iter()
        .map(|f| crate::module_root_for(f, &root))
        .collect();

    let mut out: Vec<Value> = Vec::new();
    for project_root in roots {
        let project = server.project(&project_root, &project_root);
        for (fpath, entry) in project.searched() {
            project_file_symbols(project, &root, fpath, entry, &query, &mut out);
        }
    }
    Ok(to_json(&out))
}

/// Every top-level declaration of one file, and every variant a tagged union
/// in it hoists, as symbol entries.
fn project_file_symbols(
    project: &Project,
    root: &Path,
    fpath: &Path,
    entry: &ProjectFile,
    query: &str,
    out: &mut Vec<Value>,
) {
    let db = &project.db;
    let parsed = glyph_db::parse_module(db, entry.file);
    let Some(module_ast) = parsed.module() else {
        return;
    };
    let text = entry.file.source_text(db);
    let index = LineIndex::new(text);
    let file = FileCtx { path: fpath, root, text };
    let module = entry.module_path.as_str();
    let symbols = glyph_db::module_symbols(db, entry.file);
    let _spelling = symbols
        .symbols()
        .map(glyph_typechecker::IssueSpelling::for_symbols);

    for decl in &module_ast.items {
        let Some(name) = decl.name() else { continue };
        let what = DeclaredAs::Decl(decl);
        push_symbol(
            out,
            query,
            file,
            &index,
            SymbolEntry {
                project,
                file: entry.file,
                module,
                name: name.as_ref(),
                what: &what,
                container: None,
            },
        );
        let glyph_ast::Decl::Type(t) = decl else {
            continue;
        };
        let glyph_ast::TypeExpr::Union { variants, .. } = &t.body else {
            continue;
        };
        for variant in variants {
            let what = DeclaredAs::Variant { owner: t, variant };
            push_symbol(
                out,
                query,
                file,
                &index,
                SymbolEntry {
                    project,
                    file: entry.file,
                    module,
                    name: variant.name.as_ref(),
                    what: &what,
                    container: Some(name.as_ref()),
                },
            );
        }
    }
}

/// One candidate entry for the symbol list.
struct SymbolEntry<'a> {
    project: &'a Project,
    file: SourceFile,
    module: &'a str,
    name: &'a str,
    what: &'a DeclaredAs<'a>,
    container: Option<&'a str>,
}

/// Append one symbol to the list, when the query matches its name.
///
/// The entry carries what a caller needs to act without a second call: the
/// `module::name` identity every other tool is keyed by, whether the symbol is
/// exported, the kind in `glyph_symbol`'s vocabulary (so an `interface` is not
/// reported as a `type`), and the symbol's own type on one line. `glyph_symbol`
/// on the identity is the rest of the description.
fn push_symbol(
    out: &mut Vec<Value>,
    query: &str,
    file: FileCtx<'_>,
    index: &LineIndex,
    entry: SymbolEntry<'_>,
) {
    if !query.is_empty() && !entry.name.to_lowercase().contains(query) {
        return;
    }
    let span = entry.what.span();
    let ty = declared_ty(entry.project, entry.file, entry.what, entry.name);
    let mut value = json!({
        "name": entry.name,
        "entity": format!("{}::{}", entry.module, entry.name),
        "module": entry.module,
        "kind": symbol_kind_str(entry.what),
        "pub": entry.what.is_public(),
        "location": location_value(file, index, span.start, span.end),
    });
    let mut map = value.as_object_mut().expect("object literal").clone();
    fact(
        &mut map,
        "signature",
        ty.as_ref()
            .filter(|t| !matches!(t, Ty::Unknown))
            .map(|t| json!(display_ty(t))),
        format!(
            "the compiler lowered no type for `{}::{}`, so there is no signature to print. \
             `glyph_symbol` on it says why.",
            entry.module, entry.name
        ),
    );
    if let Some(c) = entry.container {
        map.insert("container".to_string(), json!(c));
    }
    value = Value::Object(map);
    out.push(value);
}

// ----- argument + result helpers -----

/// Resolve the `path` argument to a real, canonical `.glyph` file.
///
/// Both halves of this are load-bearing, and each one was a wrong answer before
/// it was here.
///
/// **Canonicalize**, because a path is an identity and one file must have one.
/// Symlinks are the clearest case: `collect_glyph_files` reads directory
/// entries without traversing links, so an aliased spelling is never a walk
/// member and the same physical file was reported twice, once under each name.
/// A `..` segment was worse than cosmetic: the project-root climb resolved
/// `p/sub/..` to a root distinct from `p`, building a second copy of a
/// project's memo and spending a second cache slot on it, while
/// `p/../outside.glyph` was captured by `p`'s marker because the prefix test
/// succeeds on an unnormalized path. Case-only spellings forked a project the
/// same way on a case-insensitive filesystem.
///
/// **Check the extension**, because the module path is derived by dropping it.
/// Without the check `a.txt` becomes module `a`, collides with the real `a.glyph`,
/// and a declaration gets reported in two files. A rename driven off that answer
/// would be handed a text file as a site to edit.
fn read_file(args: &Value, root: &Path) -> Result<(PathBuf, String), String> {
    let raw = args
        .get("path")
        .and_then(|v| v.as_str())
        .ok_or("missing `path`")?;
    let joined = {
        let p = Path::new(raw);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            root.join(p)
        }
    };
    // Canonicalize before anything reads the path, so every later comparison
    // (project root, walk membership, the emitted location) sees one spelling.
    // It also fails cleanly for a path that does not exist, which is the same
    // error the read would have produced.
    let path = std::fs::canonicalize(&joined)
        .map_err(|e| format!("cannot read {}: {e}", joined.display()))?;
    if path.extension().and_then(|e| e.to_str()) != Some("glyph") {
        return Err(format!("not a Glyph source file: {}", path.display()));
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok((path, text))
}

fn position(args: &Value) -> Result<(u32, u32), String> {
    let line = args
        .get("line")
        .and_then(|v| v.as_u64())
        .ok_or("missing `line`")? as u32;
    let character = args
        .get("character")
        .and_then(|v| v.as_u64())
        .ok_or("missing `character`")? as u32;
    Ok((line, character))
}

/// How one call addressed the thing it is asking about.
///
/// A position is what an editor has. It is the only way to point at an
/// expression or at a local binding, and it is the right question for a cursor.
/// A name is what an agent has, and it is the only address that survives an
/// edit elsewhere in the file: inserting one declaration above `charge` moves
/// every line below it, so a line and character recorded a few edits ago now
/// covers the neighbour, and the answer about the neighbour is well formed.
enum Address {
    Position {
        line: u32,
        character: u32,
    },
    Name(String),
    /// Both, which is a cross-check rather than a choice. See `resolve_address`.
    Both {
        line: u32,
        character: u32,
        name: String,
    },
}

impl Address {
    fn position(&self) -> Option<(u32, u32)> {
        match self {
            Address::Position { line, character } | Address::Both { line, character, .. } => {
                Some((*line, *character))
            }
            Address::Name(_) => None,
        }
    }

    fn name(&self) -> Option<&str> {
        match self {
            Address::Name(name) | Address::Both { name, .. } => Some(name),
            Address::Position { .. } => None,
        }
    }
}

/// Read the `line`, `character`, and `name` arguments as one address.
///
/// A malformed `name` is an error rather than an ignored key. Falling back to a
/// position the caller also sent would answer a different question from the one
/// they asked, and answer it confidently, which is the failure the name is here
/// to remove.
fn read_address(args: &Value) -> Result<Address, String> {
    let name = match args.get("name") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim().is_empty() => return Err("`name` is empty".to_string()),
        Some(Value::String(s)) => Some(s.clone()),
        Some(other) => return Err(format!("`name` must be a string, got `{other}`")),
    };
    let given = |key: &str| args.get(key).is_some_and(|v| !v.is_null());
    match (name, given("line") || given("character")) {
        (Some(name), false) => Ok(Address::Name(name)),
        (Some(name), true) => {
            let (line, character) = position(args)?;
            Ok(Address::Both {
                line,
                character,
                name,
            })
        }
        (None, true) => {
            let (line, character) = position(args)?;
            Ok(Address::Position { line, character })
        }
        (None, false) => {
            Err("no address: give either `line` and `character`, or `name`".to_string())
        }
    }
}

/// One file, as every location-producing helper here needs it: where it is,
/// what project it belongs to, and its text. The three always travel together
/// and were threaded separately through five call sites, which is what pushed
/// two of them past clippy's argument limit.
#[derive(Clone, Copy)]
struct FileCtx<'a> {
    path: &'a Path,
    root: &'a Path,
    text: &'a str,
}

fn location_value(
    file: FileCtx<'_>,
    index: &LineIndex,
    start: u32,
    end: u32,
) -> Value {
    json!({
        "path": display_path(file.root, file.path),
        "range": range_json(index, file.text, start, end),
    })
}

fn range_json(index: &LineIndex, text: &str, start: u32, end: u32) -> Value {
    let (sl, sc) = index.position(text, start as usize);
    let (el, ec) = index.position(text, end as usize);
    json!({
        "start": { "line": sl, "character": sc },
        "end": { "line": el, "character": ec },
    })
}

/// The module half of a declaration's `module::name` identity: the file's path
/// under its own project root (D41), extension dropped, `/`-separated.
///
/// Counted from the project and never from the server's root. The server root
/// is where the tool was started, so rooting an identity on it gives one
/// declaration a different name per session, and gave `glyph_diagnostics` a
/// different name from `glyph_variants` and `glyph check --json` for the same
/// declaration (G180). `module_root_for` is the shared rule, fallback and all.
fn module_key(file: &Path, workspace: &Path) -> String {
    let root = crate::module_root_for(file, workspace);
    module_path_of(&root, file).unwrap_or_else(|| {
        // Unreachable: `module_root_for` returns a marked root only when the
        // file lies under it, and the file's own parent otherwise.
        file.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    })
}

/// A project root reported to the agent, which is `display_path` except that a
/// root that *is* the server root renders as `.` rather than as the empty
/// string a strip of a path against itself leaves behind.
fn project_root_label(root: &Path, project_root: &Path) -> String {
    let shown = display_path(root, project_root);
    if shown.is_empty() {
        ".".to_string()
    } else {
        shown
    }
}

/// A file path reported to the agent: relative to `root` with `/` separators
/// when the file is under it, else the absolute path.
fn display_path(root: &Path, file: &Path) -> String {
    file.strip_prefix(root)
        .ok()
        .map(|r| {
            r.components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/")
        })
        .unwrap_or_else(|| file.to_string_lossy().into_owned())
}

fn to_json(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".to_string())
}

fn ok(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn err(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn text_content(text: &str) -> Value {
    json!({ "type": "text", "text": text })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// The `diagnostics` array of a `glyph_diagnostics` answer. The tool's
    /// reply is an envelope: the list plus what it could not read.
    fn reported(answer: &Value) -> &Vec<Value> {
        answer["diagnostics"]
            .as_array()
            .unwrap_or_else(|| panic!("no `diagnostics` array: {answer}"))
    }

    fn tmp_root() -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "glyph_mcp_{}_{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(root: &Path, name: &str, text: &str) {
        std::fs::write(root.join(name), text).unwrap();
    }

    /// Invoke a tool on `server` and return its raw text content plus the error
    /// flag. A tool error is prose, not JSON, so a test that asserts on the
    /// message has to read the text before anything tries to parse it.
    fn call_raw(server: &mut Server, name: &str, args: Value) -> (String, bool) {
        let req = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": name, "arguments": args }
        });
        let resp = handle(&req, server).expect("response");
        let result = &resp["result"];
        let is_error = result["isError"].as_bool().unwrap();
        let text = result["content"][0]["text"].as_str().unwrap().to_string();
        (text, is_error)
    }

    /// Invoke a tool on `server` and return the parsed JSON of its text content.
    fn call_on(server: &mut Server, name: &str, args: Value) -> (Value, bool) {
        let (text, is_error) = call_raw(server, name, args);
        (serde_json::from_str(&text).unwrap_or(Value::Null), is_error)
    }

    /// Invoke a tool on a fresh server rooted at `root`.
    fn call(root: &Path, name: &str, args: Value) -> (Value, bool) {
        call_on(&mut Server::new(root.to_path_buf()), name, args)
    }

    /// Every edge of an answer, whatever relation it stands in, back in
    /// document order.
    ///
    /// The answer is split by relation, and a test about *where* a symbol is
    /// used is not about which relation each site stands in. Flattening here
    /// keeps those tests asking their own question, and sorting restores the
    /// order the flat list had before relations existed.
    fn flat_edges(value: &Value) -> Vec<Value> {
        let relations = value["relations"]
            .as_object()
            .unwrap_or_else(|| panic!("no `relations` in {value}"));
        let mut out: Vec<Value> = relations
            .values()
            .flat_map(|r| r["edges"].as_array().cloned().unwrap_or_default())
            .collect();
        out.sort_by_key(|e| {
            (
                e["path"].as_str().unwrap_or_default().to_string(),
                e["range"]["start"]["line"].as_u64().unwrap_or_default(),
                e["range"]["start"]["character"].as_u64().unwrap_or_default(),
            )
        });
        out
    }

    /// The names of a `type` block's variants, in declaration order. A variant
    /// is an object carrying its payload and the syntax that constructs it, so
    /// a test about the variant *set* names the half it is about.
    fn variant_names(block: &Value) -> Vec<String> {
        block["variants"]
            .as_array()
            .unwrap_or_else(|| panic!("no variant list in {block}"))
            .iter()
            .map(|v| v["name"].as_str().unwrap().to_string())
            .collect()
    }

    /// The reference locations for a position, as `(path, start line)` pairs.
    fn refs_at(server: &mut Server, path: &str, line: u32, character: u32) -> Vec<(String, u64)> {
        let (value, is_error) = call_on(
            server,
            "glyph_references",
            json!({ "path": path, "line": line, "character": character }),
        );
        assert!(!is_error, "{value}");
        flat_edges(&value)
            .iter()
            .map(|l| {
                (
                    l["path"].as_str().unwrap().to_string(),
                    l["range"]["start"]["line"].as_u64().unwrap(),
                )
            })
            .collect()
    }

    /// The source text each reported reference covers, so a test can assert
    /// *which entity* an answer is about rather than which line it landed on.
    /// Inserting a declaration above one moves every line below it, so the line
    /// numbers are the one part of the answer that legitimately changes.
    fn ref_names(server: &mut Server, root: &Path, args: Value) -> Vec<String> {
        let (value, is_error) = call_on(server, "glyph_references", args);
        assert!(!is_error, "{value}");
        let root = std::fs::canonicalize(root).unwrap();
        flat_edges(&value)
            .iter()
            .map(|loc| {
                let file = root.join(loc["path"].as_str().unwrap());
                let text = std::fs::read_to_string(&file).unwrap();
                let index = LineIndex::new(&text);
                let at = |end: &str| {
                    let p = &loc["range"][end];
                    index.offset(
                        &text,
                        p["line"].as_u64().unwrap() as u32,
                        p["character"].as_u64().unwrap() as u32,
                    )
                };
                text[at("start")..at("end")].to_string()
            })
            .collect()
    }

    const DECL: &str = "module a\npub fn foo() -> number {\n  return 1\n}\n";
    const IMPORTER: &str =
        "module b\nimport a { foo }\npub fn use_it() -> number {\n  return foo()\n}\n";
    const NO_IMPORT: &str = "module b\npub fn use_it() -> number {\n  return 1\n}\n";
    /// The insertion demonstration: a module, the same module with one
    /// unrelated declaration inserted above `charge`, and a module importing
    /// it. `charge` sits at line 1, character 7 in the first and at line 4,
    /// character 7 in the second, which is the whole problem with recording a
    /// coordinate.
    const CHARGE: &str = "module a\npub fn charge(m: number) -> number {\n  return m\n}\n";
    const AUDIT_ABOVE_CHARGE: &str = "module a\npub fn audit() -> number {\n  return 0\n}\npub fn charge(m: number) -> number {\n  return m\n}\n";
    const CHARGE_IMPORTER: &str =
        "module b\nimport a { charge }\npub fn bill() -> number {\n  return charge(1)\n}\n";

    /// A third importer of `a`, used from a directory the walk skips.
    const OUTSIDE_IMPORTER: &str =
        "module c\nimport a { foo }\npub fn also() -> number {\n  return foo()\n}\n";

    #[test]
    fn initialize_and_tools_list() {
        let root = tmp_root();
        let mut server = Server::new(root);
        let init = handle(
            &json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {} }),
            &mut server,
        )
        .unwrap();
        assert_eq!(init["result"]["protocolVersion"], PROTOCOL_VERSION);
        assert_eq!(init["result"]["serverInfo"]["name"], "glyph-mcp");

        let list = handle(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            &mut server,
        )
        .unwrap();
        let names: Vec<&str> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        for want in [
            "glyph_diagnostics",
            "glyph_hover",
            "glyph_definition",
            "glyph_references",
            "glyph_symbols",
            "glyph_variants",
        ] {
            assert!(names.contains(&want), "missing {want} in {names:?}");
        }
    }

    #[test]
    fn a_notification_gets_no_response() {
        let mut server = Server::new(tmp_root());
        assert!(handle(
            &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            &mut server
        )
        .is_none());
    }

    #[test]
    fn diagnostics_tool_reports_codes() {
        let root = tmp_root();
        write(
            &root,
            "a.glyph",
            "module a\ntype U = { name: string }\nfn f(u: U) -> string {\n  return u.naem\n}\n",
        );
        let (value, is_error) = call(&root, "glyph_diagnostics", json!({ "path": "a.glyph" }));
        assert!(!is_error);
        let codes: Vec<&str> = reported(&value)
            .iter()
            .map(|d| d["code"].as_str().unwrap())
            .collect();
        assert!(codes.contains(&"E0210"), "{codes:?}");
    }

    /// D74: a banned import is E0115 here as under `glyph check`, a malformed
    /// `glyph` key is E0116 at the manifest in every file's answer, and an
    /// edit to `package.json` is in the next answer from the same server,
    /// with no restart.
    #[test]
    fn diagnostics_tool_reads_the_projects_bans_and_follows_an_edit_to_them() {
        let root = tmp_root();
        let src = root.join("src");
        std::fs::create_dir_all(&src).unwrap();
        let banned = r#"{"name":"p","glyph":{"src":"src","banned_imports":{"std/fs":{"use":"storage"}}}}"#;
        std::fs::write(root.join("package.json"), banned).unwrap();
        write(&src, "storage.glyph", "module storage\nimport std/fs\npub fn ok(p: string) -> bool {\n  return fs.exists(p)\n}\n");
        write(&src, "main.glyph", "module main\nimport std/fs\npub fn ok(p: string) -> bool {\n  return fs.exists(p)\n}\n");
        let mut server = Server::new(root.clone());
        let codes = |v: &Value| -> Vec<String> {
            reported(v).iter().map(|d| d["code"].as_str().unwrap().to_string()).collect()
        };

        let (value, is_error) = call_on(&mut server, "glyph_diagnostics", json!({ "path": "src/main.glyph" }));
        assert!(!is_error, "{value}");
        assert_eq!(codes(&value), vec!["E0115"], "{value}");
        assert_eq!(reported(&value)[0]["message"], "`std/fs` is banned in this project");
        let (value, _) = call_on(&mut server, "glyph_diagnostics", json!({ "path": "src/storage.glyph" }));
        assert!(codes(&value).is_empty(), "the replacement may import it: {value}");

        // The ban is lifted on disk: the same server answers without it.
        std::fs::write(root.join("package.json"), r#"{"name":"p","glyph":{"src":"src"}}"#).unwrap();
        let (value, _) = call_on(&mut server, "glyph_diagnostics", json!({ "path": "src/main.glyph" }));
        assert!(codes(&value).is_empty(), "{value}");

        // A typo in the key is E0116, at the manifest, in the file's answer.
        std::fs::write(root.join("package.json"), banned.replace("banned_imports", "banned_import")).unwrap();
        let (value, _) = call_on(&mut server, "glyph_diagnostics", json!({ "path": "src/main.glyph" }));
        assert_eq!(codes(&value), vec!["E0116"], "{value}");
        let d = &reported(&value)[0];
        assert_eq!(d["file"], "../package.json", "{value}");
        assert_eq!(d["stage"], "config", "{value}");
        assert!(d["module"].is_null(), "{value}");
    }

    /// Record 97 Q1: `glyph_diagnostics` reports a comment `glyph fmt`
    /// refuses as E0500, a warning on the comment with the fix as help, and
    /// nothing for the same file with the comment placed. E0500 is a warning,
    /// so it hides nothing after it: a type error and an emitter refusal in
    /// the same file are both still reported beside it.
    #[test]
    fn diagnostics_tool_reports_e0500_and_hides_nothing_behind_it() {
        let refused = "module a\n\npub fn first(xs: Array<number>) -> number {\n  return xs[\n    // the oldest\n    0\n  ]\n}\n";
        let placed = "module a\n\npub fn first(xs: Array<number>) -> number {\n  // the oldest\n  return xs[0]\n}\n";
        let typed = format!("{refused}\ntype U = {{ name: string }}\n\npub fn g(u: U) -> string {{\n  return u.naem\n}}\n");
        let emitted = format!(
            "{refused}\nfn h(b: string) -> Result<string, string> {{\n  return Ok(b)\n}}\n\n\
             pub fn k(n: number, b: string) -> Result<string, string> {{\n  \
             return Ok(match n {{\n    1 => h(b)?,\n    else => b,\n  }})\n}}\n"
        );
        let cases: [(&str, &[&str]); 4] = [
            (refused, &["E0500"]),
            (placed, &[]),
            (&typed, &["E0500", "E0210"]),
            (&emitted, &["E0500", "E0302"]),
        ];
        for (text, want) in cases {
            let root = tmp_root();
            write(&root, "a.glyph", text);
            let (value, is_error) = call(&root, "glyph_diagnostics", json!({ "path": "a.glyph" }));
            assert!(!is_error, "{value}");
            let items = reported(&value);
            let codes: Vec<&str> = items.iter().map(|d| d["code"].as_str().unwrap()).collect();
            assert_eq!(codes, want, "{text}\n{value}");
            if let Some(d) = items.first().filter(|d| d["code"] == "E0500") {
                assert_eq!(d["severity"], "warning", "{value}");
                assert_eq!(d["stage"], "format", "{value}");
                assert_eq!(d["message"], "comment inside an index expression has no canonical place");
                assert_eq!(d["help"], "move it above the statement");
                assert_eq!(d["range"]["start"]["line"], 5, "{value}");
            }
        }
    }

    /// An agent acting on a batch of `--json`-shaped diagnostics needs to get
    /// from an error straight into the declaration it lives in, without
    /// re-deriving "which function is this" from a line number — a line
    /// number shifts under every unrelated edit above the site, so a diff
    /// that touches nothing near the error can still stale a saved mapping.
    /// `glyph_diagnostics` names the entity the same way `glyph_variants`
    /// addresses a declaration site (`module::name`), so the two answers can
    /// be cross-referenced.
    #[test]
    fn diagnostics_tool_names_the_enclosing_declaration() {
        let root = tmp_root();
        write(
            &root,
            "a.glyph",
            "module a\ntype U = { name: string }\nfn f(u: U) -> string {\n  return u.naem\n}\n",
        );
        let (value, is_error) = call(&root, "glyph_diagnostics", json!({ "path": "a.glyph" }));
        assert!(!is_error);
        let items = reported(&value);
        // The E0210, then the lint tier, which runs past a type error (G313):
        // nothing in `a` is reachable, so E0112 follows.
        let codes: Vec<&str> = items.iter().filter_map(|d| d["code"].as_str()).collect();
        assert_eq!(codes, ["E0210", "E0112"], "{value}");
        assert_eq!(items[0]["entity"], "a::f", "{value}");
    }

    /// A diagnostic that has no enclosing declaration to name (here a parse
    /// failure, which has no AST to look one up in) must say so with an
    /// explicit null, not a guessed value. A file that does not parse also
    /// answers with that one diagnostic and no other, because every stage
    /// after the parse needs an AST.
    #[test]
    fn diagnostics_tool_names_no_entity_for_a_parse_failure() {
        let root = tmp_root();
        write(&root, "a.glyph", "module a\nfn f(\n");
        let (value, is_error) = call(&root, "glyph_diagnostics", json!({ "path": "a.glyph" }));
        assert!(!is_error);
        let items = reported(&value);
        assert_eq!(items.len(), 1, "{value}");
        assert_eq!(items[0]["stage"], "parse", "{value}");
        assert!(items[0]["entity"].is_null(), "{value}");
    }

    /// G219, the case the audit fell into. The union is declared in one
    /// module and matched in another, so nothing about the match is decidable
    /// from `main.glyph` alone. The single-file front end answered `[]` here,
    /// and worse: with the error invisible the advisory lint tier ran and
    /// reported the two variants the missing arms would have named as unused
    /// imports, with nothing saying why they were unused.
    ///
    /// The lint tier runs past a type error since 0.1.142 (G313, record 88),
    /// so those two warnings are back, now after the E0200 that explains
    /// them: the imports are unused until the missing arms are written.
    #[test]
    fn a_match_over_an_imported_union_is_reported() {
        let root = tmp_root();
        write(
            &root,
            "orders.glyph",
            "module orders
pub type OrderStatus =
  | Pending
  | Paid
  | Cancelled
",
        );
        write(
            &root,
            "main.glyph",
            "module main
import orders { OrderStatus, Pending, Paid, Cancelled }
             pub fn describe(s: OrderStatus) -> string {
  return match s {
    Pending => \"p\",
  }
}
",
        );
        let (value, is_error) = call(&root, "glyph_diagnostics", json!({ "path": "main.glyph" }));
        assert!(!is_error, "{value}");
        let items = reported(&value);
        let codes: Vec<(&str, &str)> = items
            .iter()
            .filter_map(|d| Some((d["code"].as_str()?, d["severity"].as_str()?)))
            .collect();
        assert_eq!(
            codes,
            [("E0200", "error"), ("E0106", "warning"), ("E0106", "warning")],
            "{value}"
        );
        let d = &items[0];
        assert_eq!(d["code"], "E0200", "{value}");
        assert_eq!(d["entity"], "main::describe", "{value}");
        // The union is addressed, not described: `union.name` is what
        // `glyph_variants` takes and `union.declaration` what `glyph_impact`
        // takes, so the repair continues without a regex over the sentence.
        assert_eq!(d["union"]["name"], "OrderStatus", "{value}");
        assert_eq!(d["union"]["declaration"], "orders::OrderStatus", "{value}");
        assert_eq!(d["missing_variants"], json!(["Paid", "Cancelled"]), "{value}");
    }

    /// The other half of G219: a field on a record the file imports. The
    /// checker needs the declaring module to know the field set, so the
    /// single-file reading reported nothing at all.
    #[test]
    fn a_field_on_an_imported_record_is_reported() {
        let root = tmp_root();
        write(
            &root,
            "orders.glyph",
            "module orders
pub type Order = {
  id: string,
  total: number,
}
",
        );
        write(
            &root,
            "main.glyph",
            "module main
import orders { Order }
             pub fn total_of(o: Order) -> number {
  return o.totl
}
",
        );
        let (value, is_error) = call(&root, "glyph_diagnostics", json!({ "path": "main.glyph" }));
        assert!(!is_error, "{value}");
        let items = reported(&value);
        assert_eq!(items.len(), 1, "{value}");
        assert_eq!(items[0]["code"], "E0210", "{value}");
        assert_eq!(items[0]["entity"], "main::total_of", "{value}");
    }

    /// The fields the answer carries are `glyph check --json`'s, by name and
    /// by meaning, because they are one Rust type. The four-field object this
    /// replaced dropped `severity`, `stage`, `file`, `union` and
    /// `missing_variants` and glued `help` onto the end of `message` after a
    /// newline, so an agent reading both surfaces had to parse one shape out
    /// of the other.
    #[test]
    fn a_diagnostic_carries_the_fields_the_cli_carries() {
        let root = tmp_root();
        write(
            &root,
            "a.glyph",
            "module a
type U = { name: string }
pub fn f(u: U) -> string {
  return u.naem
}
",
        );
        let (value, is_error) = call(&root, "glyph_diagnostics", json!({ "path": "a.glyph" }));
        assert!(!is_error, "{value}");
        let d = &reported(&value)[0];
        let keys: BTreeSet<&str> = d.as_object().unwrap().keys().map(String::as_str).collect();
        let want: BTreeSet<&str> = [
            "code",
            "severity",
            "message",
            "file",
            "module",
            "range",
            "stage",
            "entity",
            "union",
            "missing_variants",
            "missing_fields",
            "help",
            "expected",
            "actual",
            "cause",
            "alternatives",
            "alternatives_kind",
            "related",
            "explain",
        ]
        .into_iter()
        .collect();
        assert_eq!(keys, want, "{value}");
        assert_eq!(d["severity"], "error", "{value}");
        assert_eq!(d["stage"], "typecheck", "{value}");
        // `file` is a path and `module` is the key the other tools take (G220).
        assert_eq!(d["file"], "a.glyph", "{value}");
        assert_eq!(d["module"], "a", "{value}");
        // The record's own fields and its identity, which the checker held
        // when it refused the access.
        assert_eq!(d["alternatives"], json!(["name"]), "{value}");
        // And what kind of name they are, which a consumer cannot read off the
        // names themselves.
        assert_eq!(d["alternatives_kind"], "fields", "{value}");
        assert_eq!(d["cause"], "a::U", "{value}");
        // `help` is its own field. The message is the sentence the compiler
        // wrote and nothing else.
        assert_eq!(d["message"], "type `U` has no field `naem`; did you mean `name`?", "{value}");
        assert!(
            d["help"].as_str().unwrap().starts_with("Check the field name"),
            "{value}"
        );
        // A 1-based line and column with the byte offset beside it, which is
        // the CLI's range and not the editor's 0-based one.
        assert_eq!(d["range"]["start"]["line"], 4, "{value}");
        assert!(d["range"]["start"]["offset"].is_number(), "{value}");
    }

    /// A file that does not parse holds declarations nothing can see, so this
    /// file's check is answered against a project with a hole in it. The hole
    /// is named rather than left for the caller to notice: without `orders`,
    /// `OrderStatus` resolves to nothing and the non-exhaustive match reports
    /// nothing, which reads exactly like a clean file.
    #[test]
    fn a_sibling_that_does_not_parse_is_named() {
        let root = tmp_root();
        write(&root, "orders.glyph", "module orders
pub type OrderStatus =
  | \n");
        write(
            &root,
            "main.glyph",
            "module main
import orders { OrderStatus }
             pub fn describe(s: OrderStatus) -> string {
  return match s {
    Pending => \"p\",
  }
}
",
        );
        let (value, is_error) = call(&root, "glyph_diagnostics", json!({ "path": "main.glyph" }));
        assert!(!is_error, "{value}");
        let unindexed = value["unindexed"].as_array().unwrap();
        assert_eq!(unindexed.len(), 1, "{value}");
        assert_eq!(unindexed[0]["path"], "orders.glyph", "{value}");
        assert!(
            unindexed[0]["why"].as_str().unwrap().contains("does not parse"),
            "{value}"
        );
        // The file being asked about is never in this list: its own parse
        // error is a diagnostic, which says more than "unreadable".
        let (value, _) = call(&root, "glyph_diagnostics", json!({ "path": "orders.glyph" }));
        assert!(value["unindexed"].as_array().unwrap().is_empty(), "{value}");
        assert_eq!(reported(&value)[0]["stage"], "parse", "{value}");
    }

    /// A file the project walk does not reach is still checked, because the
    /// caller named it and its diagnostics are answerable from its own
    /// contents against the project's modules. What it is not is a member, and
    /// the answer says so rather than letting a copy under `node_modules`
    /// stand in for the source.
    #[test]
    fn a_file_the_walk_does_not_reach_is_checked_and_said_not_to_be_a_member() {
        let root = tmp_root();
        let src = root.join("src");
        std::fs::create_dir_all(src.join("node_modules")).unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"p","glyph":{"src":"src"}}"#,
        )
        .unwrap();
        write(&src, "a.glyph", "module a
pub fn f() -> number {
  return 1
}
");
        write(
            &src.join("node_modules"),
            "vendored.glyph",
            "module vendored
pub fn g() -> number {
  return \"x\"
}
",
        );

        let (value, is_error) = call(
            &root,
            "glyph_diagnostics",
            json!({ "path": "src/node_modules/vendored.glyph" }),
        );
        assert!(!is_error, "{value}");
        assert_eq!(value["member"], false, "{value}");
        assert!(!value["member_detail"].is_null(), "{value}");
        assert_eq!(reported(&value)[0]["code"], "E0204", "{value}");

        // A member says so, with nothing to explain.
        let (value, _) = call(&root, "glyph_diagnostics", json!({ "path": "src/a.glyph" }));
        assert_eq!(value["member"], true, "{value}");
        assert!(value["member_detail"].is_null(), "{value}");
    }

    /// The emitter refuses programs the checker accepts, and those refusals
    /// are errors of `glyph check`, so they are errors here. Two arms lowering
    /// to one `case` is the case that matters most: the emitted `switch` would
    /// run first-one-wins and the later arm would be dead code, which is how
    /// three miscompiles shipped green through `tsc`.
    #[test]
    fn an_emitter_refusal_is_reported_like_any_other_diagnostic() {
        let root = tmp_root();
        write(
            &root,
            "a.glyph",
            "module a
pub type U =
  | A
  | B
pub fn f(u: U) -> number {
  return match u {
    A => 1,
    A => 2,
    B => 3,
  }
}
",
        );
        let (value, is_error) = call(&root, "glyph_diagnostics", json!({ "path": "a.glyph" }));
        assert!(!is_error, "{value}");
        let d = &reported(&value)[0];
        assert_eq!(d["code"], "E0305", "{value}");
        assert_eq!(d["stage"], "emit", "{value}");
        assert_eq!(d["entity"], "a::f", "{value}");
    }

    /// What this tool does not run, named on every answer rather than left to
    /// be discovered by an agent that concluded a file was clean.
    #[test]
    fn the_answer_names_what_it_did_not_run() {
        let root = tmp_root();
        write(&root, "a.glyph", "module a
pub fn f() -> number {
  return 1
}
");
        let (value, is_error) = call(&root, "glyph_diagnostics", json!({ "path": "a.glyph" }));
        assert!(!is_error, "{value}");
        let not_run = value["not_run"].as_array().unwrap();
        let what: Vec<&str> = not_run.iter().map(|e| e["what"].as_str().unwrap()).collect();
        assert!(what.contains(&"tsc"), "{value}");
        assert!(what.iter().any(|w| w.contains("E0104")), "{value}");
        // A failing `@example` is the third: `glyph check` emits the project
        // and runs it, exits 1 on E0400, and this tool reports every file of
        // that project clean.
        assert!(what.iter().any(|w| w.contains("E0400")), "{value}");
        assert_eq!(not_run.len(), 3, "{value}");
    }

    /// The three `not_run` entries are the three checks `glyph check` makes
    /// and this does not, and a project whose only failure is an `@example` is
    /// the one that motivated the third: every file reads clean here while
    /// `glyph check` exits 1.
    #[test]
    fn a_failing_example_is_named_as_not_run() {
        let root = tmp_root();
        write(
            &root,
            "lib.glyph",
            "module lib\n@example double(2) == 5\npub fn double(n: int) -> int {\n  return n * 2\n}\n",
        );
        let (value, is_error) = call(&root, "glyph_diagnostics", json!({ "path": "lib.glyph" }));
        assert!(!is_error, "{value}");
        assert_eq!(value["diagnostics"].as_array().unwrap().len(), 0, "{value}");
        let entry = value["not_run"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["what"].as_str().unwrap().contains("E0400"))
            .unwrap_or_else(|| panic!("no E0400 entry: {value}"));
        assert!(
            entry["what"].as_str().unwrap().contains("@example"),
            "{value}"
        );
        assert!(!entry["why"].as_str().unwrap().is_empty(), "{value}");
    }

    /// A dotted address is refused from what its base turns out to be.
    ///
    /// The refusal called every dotted form a record field without reading the
    /// base, so `orders::OrderStatus.Paid` was told it addressed a record
    /// field of a union and sent to `fields`, which is null on a union with a
    /// sentence saying the union declares none. A refusal that states a false
    /// fact and points at a null key is the same error class as an answer that
    /// states a false fact.
    #[test]
    fn a_dotted_address_is_refused_from_what_its_base_is() {
        let root = tmp_root();
        write(
            &root,
            "orders.glyph",
            "module orders\n\
             \n\
             pub type OrderStatus =\n\
             \x20 | Pending\n\
             \x20 | Paid({ transaction_id: string })\n\
             \n\
             pub type Order = { id: string }\n\
             \n\
             pub interface Describable {\n\
             \x20 fn describe() -> string\n\
             }\n\
             \n\
             pub fn create(id: string) -> Order {\n\
             \x20 return { id: id }\n\
             }\n",
        );
        let mut server = Server::new(root.clone());
        let refusal = |server: &mut Server, entity: &str| {
            let (text, is_error) = call_raw(
                server,
                "glyph_symbol",
                json!({ "path": "orders.glyph", "entity": entity }),
            );
            assert!(is_error, "`{entity}` was answered: {text}");
            text
        };

        // A union: the member is a variant, and a variant has its own
        // `module::name`, which is what the other two tools take.
        let text = refusal(&mut server, "orders::OrderStatus.Paid");
        assert!(text.contains("is a union"), "{text}");
        assert!(text.contains("`orders::Paid`"), "{text}");
        assert!(!text.contains("addresses a record field"), "{text}");
        // The identity the refusal points at answers.
        let (value, is_error) = call_on(
            &mut server,
            "glyph_symbol",
            json!({ "path": "orders.glyph", "entity": "orders::Paid" }),
        );
        assert!(!is_error, "{value}");
        assert_eq!(value["kind"], json!("variant"), "{value}");

        // A record keeps the field wording, and the key it points at is real.
        let text = refusal(&mut server, "orders::Order.id");
        assert!(text.contains("`fields`"), "{text}");
        let (value, is_error) = call_on(
            &mut server,
            "glyph_symbol",
            json!({ "path": "orders.glyph", "entity": "orders::Order" }),
        );
        assert!(!is_error, "{value}");
        assert!(!value["fields"].is_null(), "{value}");

        // An interface points at `members`, and anything else says what it is.
        let text = refusal(&mut server, "orders::Describable.describe");
        assert!(text.contains("is an interface") && text.contains("`members`"), "{text}");
        let text = refusal(&mut server, "orders::create.id");
        assert!(text.contains("is a function"), "{text}");
        // A base that does not resolve is refused as that, not as a member.
        let text = refusal(&mut server, "orders::Nope.id");
        assert!(text.contains("Nope"), "{text}");
    }

    /// A spelling that reaches something other than a type is refused, the
    /// way the `module::name` form already refused one.
    ///
    /// The contract says a spelling naming something other than a type is
    /// refused with the reason. The entity form checked it and the spelling
    /// form did not, so `orders::Pending` was refused as a variant while
    /// `Pending`, the same declaration reached through the file's own scope,
    /// came back UNDETERMINED. A namespace import came back carrying
    /// `read_as: "?"`, the checker's not-yet-inferred placeholder, inside a
    /// verdict.
    #[test]
    fn a_spelling_that_is_not_a_type_is_refused() {
        let root = tmp_root();
        write(
            &root,
            "orders.glyph",
            "module orders\n\
             \n\
             pub type OrderStatus =\n\
             \x20 | Pending\n\
             \x20 | Paid\n\
             \n\
             pub type Order = { id: string }\n\
             \n\
             pub fn create(id: string) -> Order {\n\
             \x20 return { id: id }\n\
             }\n",
        );
        write(
            &root,
            "main.glyph",
            "module main\n\
             \n\
             import orders\n\
             import orders { Order, OrderStatus, Pending, create }\n\
             \n\
             pub fn go(o: Order, s: OrderStatus) -> string {\n\
             \x20 return o.id\n\
             }\n",
        );
        let mut server = Server::new(root.clone());
        let ask = |server: &mut Server, from: &str| {
            call_raw(
                server,
                "glyph_assignable",
                json!({ "path": "main.glyph", "from": from, "to": "string" }),
            )
        };

        // A namespace import binding. This one used to answer with `?`.
        let (text, is_error) = ask(&mut server, "orders");
        assert!(is_error, "a namespace import was answered: {text}");
        assert!(
            text.contains("namespace import of module `orders`") && text.contains("not to a type"),
            "{text}"
        );
        assert!(!text.contains('?'), "the refusal ships the placeholder: {text}");

        // An imported function, and an imported variant.
        let (text, is_error) = ask(&mut server, "create");
        assert!(is_error, "an imported function was answered: {text}");
        assert!(
            text.contains("a function, imported from `orders`"),
            "{text}"
        );
        let (text, is_error) = ask(&mut server, "Pending");
        assert!(is_error, "an imported variant was answered: {text}");
        assert!(text.contains("a variant, imported from `orders`"), "{text}");

        // A variant reached in its own module is refused in the same words as
        // the `module::name` form, because which spelling reached the
        // declaration is not allowed to decide whether the tool answers.
        let (text, is_error) = call_raw(
            &mut server,
            "glyph_assignable",
            json!({ "path": "orders.glyph", "from": "Pending", "to": "string" }),
        );
        assert!(is_error, "a local variant was answered: {text}");
        assert!(text.contains("a variant"), "{text}");

        // A type still answers, whichever way it was spelled.
        for from in ["Order", "OrderStatus", "orders::Order"] {
            let (value, is_error) = call_on(
                &mut server,
                "glyph_assignable",
                json!({ "path": "main.glyph", "from": from, "to": "string" }),
            );
            assert!(!is_error, "`{from}` was refused: {value}");
            assert_ne!(value["from"]["read_as"], json!("?"), "{value}");
        }
    }

    /// A spelling whose lowering is the placeholder is refused too, and the
    /// refusal says which spelling it was.
    ///
    /// `extern_ts` and `typeof` are types, and the checker holds no shape for
    /// either on purpose. That makes them a question with no answer rather
    /// than a pairing no rule covers, and `read_as: "?"` inside a verdict is
    /// the same placeholder leak the hover surface filters out. The
    /// `module::name` form is unaffected: an `extern_ts` declaration lowers to
    /// its own declared name, not to the placeholder.
    #[test]
    fn a_spelling_the_checker_holds_no_type_for_is_refused() {
        let root = tmp_root();
        write(
            &root,
            "a.glyph",
            "module a\n\
             \n\
             pub const RATE = 3\n\
             \n\
             pub type Raw = extern_ts(\"{ kind: string }\")\n",
        );
        let mut server = Server::new(root.clone());
        for (from, want) in [
            ("extern_ts(\"{ k: string }\")", "`extern_ts` escape"),
            ("typeof RATE", "`typeof` type"),
        ] {
            let (text, is_error) = call_raw(
                &mut server,
                "glyph_assignable",
                json!({ "path": "a.glyph", "from": from, "to": "string" }),
            );
            assert!(is_error, "`{from}` was answered: {text}");
            assert!(text.contains(want), "{text}");
        }
        // The declaration form of the same thing keeps answering.
        let (value, is_error) = call_on(
            &mut server,
            "glyph_assignable",
            json!({ "path": "a.glyph", "from": "a::Raw", "to": "string" }),
        );
        assert!(!is_error, "{value}");
        assert_eq!(value["from"]["read_as"], json!("Raw"), "{value}");
    }

    /// The three-module project the G218 audit probed, so a claim about it is
    /// a fixture rather than a number only its author can reproduce.
    ///
    /// The audit reported hover answering one of fourteen positions, the
    /// release note reports thirteen, and until this test the fourteen
    /// positions existed nowhere in the tree. They are here, each with the
    /// exact string hover answers or the null it does not, so the ratio moves
    /// only when the code does and a regression at any one of them fails the
    /// suite rather than the next audit.
    fn shop_project(root: &Path) {
        write(
            root,
            "orders.glyph",
            "module orders\n\
             \n\
             pub type OrderStatus =\n\
             \x20 | Pending\n\
             \x20 | Paid({ transaction_id: string })\n\
             \x20 | Cancelled\n\
             \n\
             pub type Order = {\n\
             \x20 id: string,\n\
             \x20 status: OrderStatus,\n\
             \x20 total: int,\n\
             }\n\
             \n\
             pub interface Describable {\n\
             \x20 fn describe() -> string\n\
             }\n\
             \n\
             pub type Receipt = {\n\
             \x20 order: Order,\n\
             \x20 note: string,\n\
             }\n\
             \n\
             @example create(\"a-1\").total == 0\n\
             pub fn create(id: string) -> Order {\n\
             \x20 let o: Order = {\n\
             \x20   id: id,\n\
             \x20   status: Pending,\n\
             \x20   total: 0,\n\
             \x20 }\n\
             \x20 return o\n\
             }\n\
             \n\
             pub fn label(s: OrderStatus) -> string {\n\
             \x20 match s {\n\
             \x20   Pending => \"pending\",\n\
             \x20   Paid({ transaction_id }) => transaction_id,\n\
             \x20   Cancelled => \"cancelled\",\n\
             \x20 }\n\
             }\n",
        );
        write(
            root,
            "checkout.glyph",
            "module checkout\n\
             \n\
             import orders { Order, create }\n\
             \n\
             pub fn open_order(id: string) -> Order {\n\
             \x20 return create(id)\n\
             }\n\
             \n\
             pub fn announce(id: string) -> string {\n\
             \x20 let o: Order = create(id)\n\
             \x20 return o.id\n\
             }\n",
        );
        write(
            root,
            "main.glyph",
            "module main\n\
             \n\
             import std/io\n\
             import checkout\n\
             \n\
             fn main(argv: Array<string>) -> number {\n\
             \x20 io.println(checkout.announce(\"a-1\"))\n\
             \x20 return 0\n\
             }\n",
        );
    }

    /// The 0-based line and UTF-16 character of `needle` in `root/name`, plus
    /// `offset` characters, which is how the audit's probe addressed each
    /// position.
    fn at(root: &Path, name: &str, needle: &str, offset: u32) -> (u64, u64) {
        let text = std::fs::read_to_string(root.join(name)).unwrap();
        let byte = text
            .find(needle)
            .unwrap_or_else(|| panic!("`{needle}` is not in {name}"));
        let line = text[..byte].matches('\n').count() as u64;
        let col = text[..byte].rfind('\n').map_or(byte, |nl| byte - nl - 1) as u64;
        (line, col + offset as u64)
    }

    #[test]
    fn hover_answers_fourteen_of_the_audits_fourteen_positions() {
        let root = tmp_root();
        shop_project(&root);
        // Label, file, the text the position is found from, and how far into
        // it, then the exact answer: a string, or `null` where hover has none.
        let probes: [(&str, &str, &str, u32, Value); 14] = [
            (
                "the union's declaration name",
                "orders.glyph",
                "OrderStatus",
                1,
                json!("Pending | Paid({ transaction_id: string }) | Cancelled"),
            ),
            (
                "the union's declaration name, four in",
                "orders.glyph",
                "OrderStatus",
                4,
                json!("Pending | Paid({ transaction_id: string }) | Cancelled"),
            ),
            (
                "the record's declaration name",
                "orders.glyph",
                "pub type Order = {",
                9,
                json!("{ id: string, status: OrderStatus, total: int }"),
            ),
            (
                "the record's declaration name, two in",
                "orders.glyph",
                "pub type Order = {",
                11,
                json!("{ id: string, status: OrderStatus, total: int }"),
            ),
            (
                "the function's declaration name",
                "orders.glyph",
                "pub fn create",
                8,
                json!("fn(string) -> Order"),
            ),
            (
                "the function's declaration name, five in",
                "orders.glyph",
                "pub fn create",
                11,
                json!("fn(string) -> Order"),
            ),
            (
                "a parameter's name",
                "orders.glyph",
                "create(id: string)",
                7,
                json!("string"),
            ),
            (
                "a written return annotation",
                "orders.glyph",
                "-> Order {",
                4,
                json!("Order"),
            ),
            (
                "a variant's name at its declaration",
                "orders.glyph",
                "| Paid(",
                3,
                json!("Paid({ transaction_id: string })"),
            ),
            (
                "a variant used as a value",
                "orders.glyph",
                "status: Pending",
                9,
                json!("Pending"),
            ),
            (
                "a local binding at its definition site",
                "checkout.glyph",
                "let o: Order",
                4,
                json!("Order"),
            ),
            (
                "the receiver of a member access",
                "checkout.glyph",
                "return o.id",
                7,
                json!("Order"),
            ),
            // G227, the position that answered nothing until 0.1.122. The
            // checker does type this access: it reads `Order`'s field set
            // through the declaring module's export view, and `let n: int =
            // o.id` draws E0204 `expected number, found string`. What was
            // missing was the project: the tool ran the single-file front end
            // on the text alone, where the imported record has no field set to
            // reach, so the member typed `Unknown` and hover had nothing.
            (
                "a field read from an imported record",
                "checkout.glyph",
                "return o.id",
                9,
                json!("string"),
            ),
            (
                "a returned local",
                "orders.glyph",
                "return o\n",
                7,
                json!("Order"),
            ),
        ];

        let mut server = Server::new(root.clone());
        let mut answered = 0;
        for (label, name, needle, offset, want) in probes {
            let (line, character) = at(&root, name, needle, offset);
            let (got, is_error) = call_on(
                &mut server,
                "glyph_hover",
                json!({ "path": name, "line": line, "character": character }),
            );
            assert!(!is_error, "{label}: {got}");
            assert_eq!(got, want, "{label} at {name}:{line}:{character}");
            if !got.is_null() {
                answered += 1;
            }
        }
        assert_eq!(answered, 14, "the ratio the release note cites has moved");

        // The rest of G227's positions, which the audit's fourteen do not
        // cover: the binding inside an `import m { N }` list, an imported
        // function where it is called, and the same function reached through a
        // namespace. Each answers with the declaring module's own lowered
        // declaration.
        for (label, name, needle, offset, want) in [
            (
                "the `Order` binding in the import list",
                "checkout.glyph",
                "import orders { Order",
                16,
                json!("{ id: string, status: OrderStatus, total: int }"),
            ),
            (
                "the `create` binding in the import list",
                "checkout.glyph",
                "import orders { Order, create",
                23,
                json!("fn(string) -> Order"),
            ),
            (
                "an imported function at a call",
                "checkout.glyph",
                "return create(id)",
                7,
                json!("fn(string) -> Order"),
            ),
            (
                "an imported function at a second call",
                "checkout.glyph",
                "= create(id)",
                2,
                json!("fn(string) -> Order"),
            ),
            (
                "an imported function through a namespace",
                "main.glyph",
                "checkout.announce",
                9,
                json!("fn(string) -> string"),
            ),
            // The one position of G227 that still answers nothing, and the
            // reason is not a gap. `checkout` here binds a module, not a
            // declaration, and a module has no type for hover to report.
            // `glyph_symbols` is the surface that says what a module holds.
            (
                "a namespace import binding",
                "main.glyph",
                "import checkout",
                7,
                Value::Null,
            ),
        ] {
            let (line, character) = at(&root, name, needle, offset);
            let (got, is_error) = call_on(
                &mut server,
                "glyph_hover",
                json!({ "path": name, "line": line, "character": character }),
            );
            assert!(!is_error, "{label}: {got}");
            assert_eq!(got, want, "{label} at {name}:{line}:{character}");
        }
    }

    /// An imported tagged-union variant hovers the way a local one does: as
    /// the syntax that constructs it, read from the declaring module's own
    /// lowered declaration rather than from the import binding's spelling. An
    /// imported annotated `const` answers its annotation, which is the
    /// declaration the checker holds its uses to.
    #[test]
    fn hover_answers_an_imported_variant_and_an_imported_const() {
        let root = tmp_root();
        write(
            &root,
            "orders.glyph",
            "module orders\n\
             \n\
             pub type OrderStatus =\n\
             \x20 | Pending\n\
             \x20 | Paid({ transaction_id: string })\n\
             \n\
             pub const LIMIT: int = 5\n",
        );
        write(
            &root,
            "main.glyph",
            "module main\n\
             \n\
             import orders { OrderStatus, Pending, Paid, LIMIT }\n\
             \n\
             pub fn go() -> number {\n\
             \x20 let st: OrderStatus = Pending\n\
             \x20 let p: OrderStatus = Paid({ transaction_id: \"t\" })\n\
             \x20 let n: int = LIMIT\n\
             \x20 return 0\n\
             }\n",
        );
        let mut server = Server::new(root.clone());
        for (label, needle, offset, want) in [
            ("a variant used as a value", "= Pending", 2, "Pending"),
            (
                "a variant applied to a payload",
                "Paid({ transaction_id: \"t\"",
                0,
                "Paid({ transaction_id: string })",
            ),
            ("an annotated const used", "= LIMIT", 2, "int"),
            ("the variant's import binding", "Pending, Paid", 0, "Pending"),
            ("the const's import binding", "LIMIT }", 0, "int"),
        ] {
            let (line, character) = at(&root, "main.glyph", needle, offset);
            let (got, is_error) = call_on(
                &mut server,
                "glyph_hover",
                json!({ "path": "main.glyph", "line": line, "character": character }),
            );
            assert!(!is_error, "{label}: {got}");
            assert_eq!(got, json!(want), "{label} at {line}:{character}");
        }
    }

    /// A record field's name is not an annotation, and hover does not answer
    /// the enclosing shape there.
    ///
    /// 0.1.121 briefly did: `type_expr_at` returns the narrowest `TypeExpr`
    /// covering an offset, a field name belongs to no `TypeExpr` of its own,
    /// and so the whole record covered it. That turned a null into a wrong
    /// answer on the release whose rule is that an answer is exact or absent.
    #[test]
    fn hover_at_a_name_inside_a_type_answers_that_name() {
        let root = tmp_root();
        write(
            &root,
            "a.glyph",
            "module a\n\
             \n\
             pub type Order = {\n\
             \x20 id: string,\n\
             \x20 total: int,\n\
             }\n\
             \n\
             pub type Status =\n\
             \x20 | Pending\n\
             \x20 | Paid({ transaction_id: string })\n",
        );
        let mut server = Server::new(root.clone());
        let hover = |server: &mut Server, needle: &str, offset: u32| {
            let (line, character) = at(&root, "a.glyph", needle, offset);
            let (got, is_error) = call_on(
                server,
                "glyph_hover",
                json!({ "path": "a.glyph", "line": line, "character": character }),
            );
            assert!(!is_error, "{got}");
            got
        };
        // A record field's name answers the field's own declared type.
        assert_eq!(hover(&mut server, "id: string", 0), json!("string"));
        assert_eq!(hover(&mut server, "total: int", 0), json!("int"));
        // A variant payload's field name answers that field, not the payload.
        assert_eq!(
            hover(&mut server, "transaction_id: string", 0),
            json!("string")
        );
        // A variant's name answers the variant, not the union.
        assert_eq!(hover(&mut server, "| Pending", 2), json!("Pending"));
        assert_eq!(
            hover(&mut server, "| Paid(", 2),
            json!("Paid({ transaction_id: string })")
        );
        // The written annotation beside the field name still answers, and so
        // does the declaration's own name.
        assert_eq!(hover(&mut server, "id: string", 4), json!("string"));
        assert_eq!(
            hover(&mut server, "pub type Order", 9),
            json!("{ id: string, total: int }")
        );
    }

    #[test]
    fn references_tool_spans_files() {
        let root = tmp_root();
        write(&root, "a.glyph", "module a\nfn foo() -> number {\n  return 1\n}\n");
        write(
            &root,
            "b.glyph",
            "module b\nimport a { foo }\nfn use_it() -> number {\n  return foo()\n}\n",
        );
        // Position of `foo` in the declaration in a.glyph (line 1, char 3).
        let (value, is_error) = call(
            &root,
            "glyph_references",
            json!({ "path": "a.glyph", "line": 1, "character": 3 }),
        );
        assert!(!is_error);
        let locs = flat_edges(&value);
        // Declaration in a, import binding + one use in b = 3 across two files.
        assert_eq!(locs.len(), 3, "{value}");
        let paths: Vec<&str> = locs.iter().map(|l| l["path"].as_str().unwrap()).collect();
        assert!(paths.contains(&"a.glyph") && paths.contains(&"b.glyph"), "{paths:?}");
    }

    /// The relations of one answer, as `(relation, from)` pairs in the order
    /// the answer lists them. `from` is the declaration the site sits in, and
    /// a site at module level (an `import` binding) has none.
    fn relation_pairs(value: &Value, relation: &str) -> Vec<(String, String)> {
        value["relations"][relation]["edges"]
            .as_array()
            .unwrap_or_else(|| panic!("no `{relation}` edges in {value}"))
            .iter()
            .map(|e| {
                (
                    e["relation"].as_str().unwrap_or("<missing>").to_string(),
                    match e["from"].as_str() {
                        Some(from) => from.to_string(),
                        None => "<module level>".to_string(),
                    },
                )
            })
            .collect()
    }

    /// `charge` is applied to an argument list once, and named three other
    /// times: its own declaration, the import binding, and the argument in
    /// `apply(charge)`. Only the first breaks when the signature changes, and
    /// one flat list of four says nothing about which.
    #[test]
    fn calls_are_a_separate_relation_from_references() {
        let root = tmp_root();
        write(
            &root,
            "a.glyph",
            "module a\npub fn charge(m: number) -> number {\n  return m\n}\n",
        );
        write(
            &root,
            "b.glyph",
            "module b\n\
             import a { charge }\n\
             fn apply(f: fn(number) -> number) -> number {\n  return f(1)\n}\n\
             pub fn bill() -> number {\n  return charge(1)\n}\n\
             pub fn handler() -> number {\n  return apply(charge)\n}\n",
        );
        let mut server = Server::new(root.clone());
        let (value, is_error) = call_on(
            &mut server,
            "glyph_references",
            json!({ "path": "a.glyph", "name": "charge" }),
        );
        assert!(!is_error, "{value}");

        assert_eq!(
            relation_pairs(&value, "CALLS"),
            vec![("CALLS".to_string(), "b::bill".to_string())],
            "{value}"
        );
        assert_eq!(
            relation_pairs(&value, "REFERENCES"),
            vec![
                ("REFERENCES".to_string(), "a::charge".to_string()),
                ("REFERENCES".to_string(), "<module level>".to_string()),
                ("REFERENCES".to_string(), "b::handler".to_string()),
            ],
            "{value}"
        );
    }

    /// A file the sweep could not read is named, not skipped.
    ///
    /// The answer used to `continue` past a file that does not parse, so a
    /// project with one broken module returned a list shaped exactly like a
    /// complete one. Coverage binds per relation, so each relation says what it
    /// could not index and names the file rather than counting it.
    #[test]
    fn a_file_the_sweep_cannot_read_is_named_under_every_relation() {
        let root = tmp_root();
        write(&root, "a.glyph", CHARGE);
        write(&root, "b.glyph", CHARGE_IMPORTER);
        write(&root, "broken.glyph", "module c\npub fn (\n");
        let mut server = Server::new(root.clone());
        let (value, is_error) = call_on(
            &mut server,
            "glyph_references",
            json!({ "path": "a.glyph", "name": "charge" }),
        );
        assert!(!is_error, "{value}");

        for relation in ["CALLS", "REFERENCES"] {
            let unindexed = value["relations"][relation]["unindexed"]
                .as_array()
                .unwrap_or_else(|| panic!("no `unindexed` on {relation}: {value}"));
            let named: Vec<&str> = unindexed
                .iter()
                .map(|u| u["path"].as_str().unwrap_or("<no path>"))
                .collect();
            assert_eq!(named, ["broken.glyph"], "{relation}: {value}");
            assert!(
                unindexed[0]["why"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("does not parse"),
                "{relation}: {value}"
            );
        }
        // The rest of the project still answered, so the gap is a gap and not a
        // failure: the call site in `b` is there, under CALLS.
        assert_eq!(
            relation_pairs(&value, "CALLS"),
            vec![("CALLS".to_string(), "b::bill".to_string())],
            "{value}"
        );
    }

    /// An edge the compiler proved and an edge a declaration file claimed are
    /// different facts, and the answer says which.
    ///
    /// `charge` is declared in a `.glyph` module this project holds, so the
    /// resolver checked the far end against a declaration it parsed. `log`
    /// comes from a module no Glyph file declares and a `.d.ts` does, so `tsc`
    /// checks it and Glyph's resolver never read it. `thing` comes from a
    /// module nothing declares at all, and that is neither: saying `ASSERTED`
    /// there would claim a declaration file that does not exist.
    #[test]
    fn provenance_separates_what_the_compiler_proved_from_what_a_dts_asserts() {
        let root = tmp_root();
        std::fs::write(root.join("package.json"), r#"{"name":"p","glyph":{}}"#).unwrap();
        std::fs::create_dir_all(root.join(".types")).unwrap();
        std::fs::write(
            root.join(".types").join("ext.d.ts"),
            "declare module \"tinylog\" { export function log(m: string): void; }\n",
        )
        .unwrap();
        write(&root, "a.glyph", CHARGE);
        write(
            &root,
            "b.glyph",
            "module b\n\
             import a { charge }\n\
             import tinylog { log }\n\
             import nowhere { thing }\n\
             import std/io { println }\n\
             pub fn bill() -> number {\n\
             \u{20} log(\"x\")\n\
             \u{20} println(\"y\")\n\
             \u{20} thing()\n\
             \u{20} return charge(1)\n\
             }\n",
        );
        let mut server = Server::new(root.clone());
        let ask = |server: &mut Server, name: &str| {
            let (value, is_error) = call_on(
                server,
                "glyph_references",
                json!({ "path": "b.glyph", "name": name }),
            );
            assert!(!is_error, "asked about `{name}`: {value}");
            value
        };

        let proved = ask(&mut server, "charge");
        assert_eq!(proved["provenance"], "PROVED", "{proved}");
        let stdlib = ask(&mut server, "println");
        assert_eq!(stdlib["provenance"], "PROVED", "{stdlib}");

        let asserted = ask(&mut server, "log");
        assert_eq!(asserted["provenance"], "ASSERTED", "{asserted}");
        assert!(
            asserted["provenance_detail"]
                .as_str()
                .unwrap_or_default()
                .contains(".types/ext.d.ts"),
            "the answer must name the declaration that asserts it: {asserted}"
        );

        let unknown = ask(&mut server, "thing");
        assert_eq!(unknown["provenance"], "UNDETERMINED", "{unknown}");

        // Every edge carries the value too, so an entry read on its own still
        // says whether it is a proof or a claim.
        for value in [&proved, &asserted, &unknown] {
            let want = value["provenance"].as_str().unwrap();
            for relation in ["CALLS", "REFERENCES"] {
                for edge in value["relations"][relation]["edges"].as_array().unwrap() {
                    assert_eq!(edge["provenance"], want, "{value}");
                }
            }
        }
    }

    /// What a node is, kept apart from how the edge into it was checked.
    ///
    /// The pair that makes the two different facts is `charge` against `Row`.
    /// Both are declared in a `.glyph` module this project holds, so the
    /// resolver read both declarations and every edge into either is `PROVED`.
    /// One of them is a function with a body the compiler type-checked; the
    /// other is `type Row = extern_ts("...")`, a name with raw TypeScript
    /// behind it that no Glyph pass reads. A caller with only the provenance
    /// cannot tell them apart, and the one it would guess wrong about is the
    /// one where guessing wrong costs something.
    ///
    /// The origin never reaches the key. `Row` is `wire::Row` from the file
    /// that declares it and from the file that imports it, both times, because
    /// an identity carrying the origin would hand one declaration two names as
    /// soon as a project imported a package.
    #[test]
    fn origin_says_what_a_node_is_and_stays_out_of_its_key() {
        let root = tmp_root();
        std::fs::write(root.join("package.json"), r#"{"name":"p","glyph":{}}"#).unwrap();
        std::fs::create_dir_all(root.join(".types")).unwrap();
        std::fs::write(
            root.join(".types").join("ext.d.ts"),
            "declare module \"tinylog\" { export function log(m: string): void; }\n",
        )
        .unwrap();
        write(&root, "a.glyph", CHARGE);
        write(
            &root,
            "wire.glyph",
            "module wire\npub type Row = extern_ts(\"z.infer<typeof row_schema>\")\n",
        );
        write(
            &root,
            "b.glyph",
            "module b\n\
             import a { charge }\n\
             import wire { Row }\n\
             import tinylog { log }\n\
             import nowhere { thing }\n\
             pub fn bill(r: Row) -> number {\n\
             \u{20} log(\"x\")\n\
             \u{20} thing()\n\
             \u{20} return charge(1)\n\
             }\n",
        );
        let mut server = Server::new(root.clone());
        let ask = |server: &mut Server, file: &str, name: &str| {
            let (value, is_error) = call_on(
                server,
                "glyph_references",
                json!({ "path": file, "name": name }),
            );
            assert!(!is_error, "asked about `{name}` in {file}: {value}");
            value
        };

        let glyph = ask(&mut server, "b.glyph", "charge");
        assert_eq!(glyph["provenance"], "PROVED", "{glyph}");
        assert_eq!(glyph["origin"], "glyph", "{glyph}");

        // Proved and shapeless at once, which is the whole reason this is not
        // provenance spelled a second time.
        let escape = ask(&mut server, "b.glyph", "Row");
        assert_eq!(escape["provenance"], "PROVED", "{escape}");
        assert_eq!(escape["origin"], "extern", "{escape}");
        assert!(
            escape["origin_detail"]
                .as_str()
                .unwrap_or_default()
                .contains("extern_ts"),
            "an extern node must say what made it one: {escape}"
        );

        let opaque = ask(&mut server, "b.glyph", "log");
        assert_eq!(opaque["provenance"], "ASSERTED", "{opaque}");
        assert_eq!(opaque["origin"], "opaque-ts", "{opaque}");
        assert!(
            opaque["origin_detail"]
                .as_str()
                .unwrap_or_default()
                .contains(".types/ext.d.ts"),
            "an opaque-ts node must name the declaration behind it: {opaque}"
        );

        // Neither, and said as that. Rounding it to `opaque-ts` would name a
        // declaration file that does not exist.
        let unknown = ask(&mut server, "b.glyph", "thing");
        assert!(unknown["origin"].is_null(), "{unknown}");
        assert!(
            !unknown["origin_absent"]
                .as_str()
                .unwrap_or_default()
                .is_empty(),
            "a node with no origin must say what was checked: {unknown}"
        );

        // One key, two spellings, and the origin on the node rather than in it.
        let declared = ask(&mut server, "wire.glyph", "Row");
        assert_eq!(declared["entity"], "wire::Row", "{declared}");
        assert_eq!(escape["entity"], "wire::Row", "{escape}");
        assert_eq!(declared["origin"], escape["origin"], "{declared}");

        // Both ends of every edge, so an entry lifted out of the reply still
        // says what each of the two nodes it names is. The near end is read off
        // the file it sits in rather than stamped `glyph`, which the
        // declaration's own-name edge is the proof of: `wire::Row` references
        // itself, and both ends of that edge are `extern`.
        for value in [&glyph, &escape, &opaque] {
            let want = value["origin"].as_str().unwrap();
            for relation in ["CALLS", "REFERENCES"] {
                for edge in value["relations"][relation]["edges"].as_array().unwrap() {
                    assert_eq!(edge["to_origin"], want, "{value}");
                    if edge["from"].is_null() {
                        continue;
                    }
                    let near = edge["from_origin"].as_str().unwrap_or_default();
                    assert!(["glyph", "extern"].contains(&near), "{value}");
                    if edge["from"] == edge["to"] {
                        assert_eq!(edge["from_origin"], edge["to_origin"], "{value}");
                    }
                }
            }
        }
    }

    /// The relation argument selects from a closed vocabulary. A relation the
    /// caller did not ask for is absent from the answer rather than empty, and
    /// a name outside the vocabulary is an error: answering `[]` to a
    /// misspelled relation would read as "no such edges exist".
    #[test]
    fn a_relation_outside_the_vocabulary_is_refused() {
        let root = tmp_root();
        write(&root, "a.glyph", CHARGE);
        write(&root, "b.glyph", CHARGE_IMPORTER);
        let mut server = Server::new(root.clone());

        let (only_calls, is_error) = call_on(
            &mut server,
            "glyph_references",
            json!({ "path": "a.glyph", "name": "charge", "relation": "CALLS" }),
        );
        assert!(!is_error, "{only_calls}");
        assert!(only_calls["relations"]["CALLS"].is_object(), "{only_calls}");
        assert!(
            only_calls["relations"]["REFERENCES"].is_null(),
            "a relation nobody asked for must be absent, not empty: {only_calls}"
        );

        let (message, is_error) = call_raw(
            &mut server,
            "glyph_references",
            json!({ "path": "a.glyph", "name": "charge", "relation": "MENTIONS" }),
        );
        assert!(is_error, "an unknown relation answered: {message}");
        assert!(
            message.contains("MENTIONS") && message.contains("CALLS"),
            "the error must name the vocabulary: {message}"
        );
    }

    /// One vocabulary, and every relation in it is spelled the same way
    /// wherever it appears.
    ///
    /// The tree held two sets that never overlapped (G193). `glyph_references`
    /// spelled `CALLS` and `REFERENCES` in a request, in a reply and in its
    /// coverage statements; `glyph_variants` named no relation anywhere, and
    /// its site kinds were the positional keys `sites`, `nested` and
    /// `unkeyed`, so position was what told them apart. Neither set could be
    /// selected from, because there was no set.
    #[test]
    fn the_relation_vocabulary_is_one_closed_set() {
        assert_eq!(
            Relation::all().map(|r| r.wire()).to_vec(),
            vec![
                "CALLS",
                "REFERENCES",
                "MATCH_SITES",
                "FIELD_ACCESS",
                "GENERATED_FROM",
            ],
        );
        for relation in Relation::all() {
            assert_eq!(Relation::from_wire(relation.wire()), Some(relation));
        }
        // A word the set does not hold is not a relation, whatever an earlier
        // design called it. `mentions` with a depth was measured at 29%
        // precision at the first hop and does not ship.
        for outside in ["MENTIONS", "calls", "DEPENDENTS", "DECLARED_IN"] {
            assert_eq!(Relation::from_wire(outside), None, "`{outside}` parsed");
        }
    }

    /// `glyph_variants` answers one relation and names it, in the envelope and
    /// on every site it keyed. An entry lifted out of the reply says which
    /// relation put it there rather than relying on the key it sat under.
    #[test]
    fn a_match_site_answer_names_its_relation() {
        let root = tmp_root();
        write(&root, "a.glyph", COMMAND_A);
        let mut server = Server::new(root.clone());
        let (answer, is_error) = call_on(
            &mut server,
            "glyph_variants",
            json!({ "path": "a.glyph", "name": "Command" }),
        );
        assert!(!is_error, "{answer}");
        assert_eq!(answer["relation"], "MATCH_SITES", "{answer}");
        let sites = answer["sites"].as_array().expect("sites");
        assert!(!sites.is_empty(), "{answer}");
        for site in sites {
            assert_eq!(site["relation"], "MATCH_SITES", "{answer}");
        }
    }

    /// A site the project never joined to the type stands in no relation, so
    /// it names none. `unkeyed` is a coverage statement rather than a list of
    /// edges, and stamping the relation onto an entry there would claim the
    /// edge the bucket exists to say does not hold.
    #[test]
    fn an_unkeyed_match_site_names_no_relation() {
        let root = tmp_root();
        write(
            &root,
            "models.glyph",
            &COMMAND_A.replace("module a", "module app/models"),
        );
        let mut server = Server::new(root.clone());
        let (answer, is_error) = call_on(
            &mut server,
            "glyph_variants",
            json!({ "path": "models.glyph", "name": "Command" }),
        );
        assert!(!is_error, "{answer}");
        let unkeyed = answer["unkeyed"].as_array().expect("unkeyed");
        assert_eq!(unkeyed.len(), 1, "{answer}");
        assert_eq!(unkeyed[0]["relation"], Value::Null, "{answer}");
        assert!(
            unkeyed[0]["relation_absent"].is_string(),
            "an unkeyed site has to say why it stands in no relation: {answer}"
        );
    }

    /// The field form of `glyph_references` reads a different relation from
    /// the occurrence scan, and says which one.
    #[test]
    fn a_field_answer_names_its_relation() {
        let root = field_project();
        let mut server = Server::new(root.clone());
        let value = field_answer(&mut server, "types.glyph", "User.email");
        assert_eq!(value["relation"], "FIELD_ACCESS", "{value}");
        let sites = value["sites"].as_array().expect("sites");
        assert!(!sites.is_empty(), "{value}");
        for site in sites {
            assert_eq!(site["relation"], "FIELD_ACCESS", "{value}");
        }
    }

    /// A name the vocabulary holds and this tool does not answer is a
    /// different refusal from a name that is not a relation at all. The first
    /// names the tool that does answer it; the second says the word is not in
    /// the set. Collapsing them sends a caller hunting for a typo it did not
    /// make.
    #[test]
    fn a_relation_this_tool_does_not_answer_names_the_one_that_does() {
        let root = tmp_root();
        write(&root, "a.glyph", CHARGE);
        write(&root, "b.glyph", CHARGE_IMPORTER);
        let mut server = Server::new(root.clone());

        let (message, is_error) = call_raw(
            &mut server,
            "glyph_references",
            json!({ "path": "a.glyph", "name": "charge", "relation": "MATCH_SITES" }),
        );
        assert!(
            is_error,
            "a relation this tool cannot answer was answered: {message}"
        );
        assert!(
            message.contains("MATCH_SITES") && message.contains("glyph_variants"),
            "the refusal must name the tool that answers it: {message}"
        );

        let (message, is_error) = call_raw(
            &mut server,
            "glyph_references",
            json!({ "path": "a.glyph", "name": "charge", "relation": "MENTIONS" }),
        );
        assert!(is_error, "{message}");
        assert!(
            !message.contains("glyph_variants"),
            "a word outside the vocabulary is not a relation some other tool \
             answers: {message}"
        );
    }

    /// `GENERATED_FROM` is answered by a symbol address, and a surface that
    /// does not answer it names the one that does.
    ///
    /// It used to be refused everywhere, on the grounds that nothing computed
    /// it and an empty list would say no derived artifact comes from this
    /// entity. Something computes it now, so the refusal that stays is the
    /// other one: `glyph_variants` reads match sites and holds no generation
    /// record, and it has to send the caller somewhere rather than answer.
    #[test]
    fn generated_from_is_answered_by_a_symbol_address() {
        let root = tmp_root();
        write(&root, "a.glyph", CHARGE);
        write(&root, "u.glyph", COMMAND_A);
        let mut server = Server::new(root.clone());
        let (answer, is_error) = call_on(
            &mut server,
            "glyph_references",
            json!({ "path": "a.glyph", "name": "charge", "relation": "GENERATED_FROM" }),
        );
        assert!(!is_error, "a relation with a surface behind it was refused: {answer}");
        assert!(
            answer["relations"]["GENERATED_FROM"]["edges"].is_array(),
            "the answer does not hold the relation it was asked for: {answer}"
        );

        let (message, is_error) = call_raw(
            &mut server,
            "glyph_variants",
            json!({ "path": "u.glyph", "name": "Command", "relation": "GENERATED_FROM" }),
        );
        assert!(is_error, "a tool that holds no generation record answered one: {message}");
        assert!(
            message.contains("GENERATED_FROM") && message.contains("glyph_references"),
            "the refusal must name the surface that answers it: {message}"
        );
    }

    /// One file the generator wrote, for the tests below. `spec` is the
    /// artifact, `entities` is what the run recorded writing.
    fn generated_file(root: &Path, module: &str, spec: &str, body: &str, entities: &[&str]) {
        let record = generated::Record {
            target: "openapi".to_string(),
            source: format!("{spec}.yaml"),
            source_hash: generated::content_hash(
                std::fs::read(root.join(format!("{spec}.yaml"))).unwrap_or_default().as_slice(),
            ),
            entities: entities.iter().map(|e| (*e).to_string()).collect(),
        };
        write(
            root,
            &format!("{module}.glyph"),
            &format!(
                "module {module}\n\n// Generated from {spec}.yaml. Regenerate with \
                 `glyph gen openapi {spec}.yaml --out .`.\n{}\n{body}",
                record.render()
            ),
        );
    }

    /// R5. A generated declaration says what wrote it, and whether that
    /// artifact still holds the bytes it was written from.
    ///
    /// Three answers, and the third is the one that has to stay separate. The
    /// artifact is unchanged, or it is changed, or it could not be read at all,
    /// and the last is absence rather than a difference: an artifact nobody
    /// read was not compared, and rounding that to `CHANGED` would manufacture
    /// a fact about content this build never saw.
    #[test]
    fn a_generated_declaration_names_its_source_and_whether_it_still_matches() {
        let root = tmp_root();
        std::fs::write(root.join("api.yaml"), "openapi: 3.0.0\n").unwrap();
        generated_file(&root, "api", "api", "pub type Row = { id: string }\n", &["api::Row"]);
        let mut server = Server::new(root.clone());

        let (answer, is_error) = call_on(
            &mut server,
            "glyph_references",
            json!({ "path": "api.glyph", "name": "Row" }),
        );
        assert!(!is_error, "{answer}");
        let edges = answer["relations"]["GENERATED_FROM"]["edges"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(edges.len(), 1, "{answer}");
        let edge = &edges[0];
        assert_eq!(edge["relation"], "GENERATED_FROM", "{edge}");
        assert_eq!(edge["from"], "api::Row", "{edge}");
        assert_eq!(edge["source"], "api.yaml", "{edge}");
        assert_eq!(edge["generator"], "openapi", "{edge}");
        assert_eq!(edge["source_state"], "UNCHANGED", "{edge}");
        assert_eq!(edge["source_hash"], edge["source_hash_now"], "{edge}");
        // The far end is an artifact, so there is no entity to key it by, and
        // the edge says which of the two an absent `to` is.
        assert!(edge["to"].is_null(), "{edge}");
        assert!(
            edge["to_absent"].as_str().unwrap_or_default().contains("source artifact"),
            "{edge}"
        );
        // A generator's own record is a claim, not something the compiler
        // re-derived. Calling it PROVED would say the compiler established that
        // this artifact produced this declaration, and it read a comment.
        assert_eq!(edge["provenance"], "ASSERTED", "{edge}");

        // The artifact changes and the answer changes with it.
        std::fs::write(root.join("api.yaml"), "openapi: 3.0.0\ninfo: {}\n").unwrap();
        let (answer, _) = call_on(
            &mut server,
            "glyph_references",
            json!({ "path": "api.glyph", "name": "Row", "relation": "GENERATED_FROM" }),
        );
        assert_eq!(
            answer["relations"]["GENERATED_FROM"]["edges"][0]["source_state"], "CHANGED",
            "{answer}"
        );

        // The artifact goes away and the state does not: an artifact nobody
        // read was not compared with anything.
        std::fs::remove_file(root.join("api.yaml")).unwrap();
        let (answer, _) = call_on(
            &mut server,
            "glyph_references",
            json!({ "path": "api.glyph", "name": "Row", "relation": "GENERATED_FROM" }),
        );
        let edge = &answer["relations"]["GENERATED_FROM"]["edges"][0];
        assert!(edge["source_state"].is_null(), "{edge}");
        assert!(edge["source_hash_now"].is_null(), "{edge}");
        assert!(
            edge["source_state_absent"].as_str().unwrap_or_default().contains("never compared"),
            "{edge}"
        );
        // The edge itself is still there. The record names the artifact whether
        // or not the artifact is on disk, and dropping the edge would say
        // nothing generated this declaration.
        assert_eq!(edge["source"], "api.yaml", "{edge}");
    }

    /// A declaration nothing generated gets an empty list, and that empty list
    /// is exact: the file was read and carries no record.
    #[test]
    fn a_hand_written_declaration_has_no_generated_from_edge() {
        let root = tmp_root();
        write(&root, "a.glyph", CHARGE);
        let mut server = Server::new(root.clone());
        let (answer, is_error) = call_on(
            &mut server,
            "glyph_references",
            json!({ "path": "a.glyph", "name": "charge" }),
        );
        assert!(!is_error, "{answer}");
        let entry = &answer["relations"]["GENERATED_FROM"];
        assert_eq!(entry["edges"].as_array().map(Vec::len), Some(0), "{answer}");
        assert_eq!(entry["unindexed"].as_array().map(Vec::len), Some(0), "{answer}");
        assert_eq!(entry["not_indexed"].as_array().map(Vec::len), Some(0), "{answer}");
    }

    /// A file `glyph gen` wrote before records existed is not a hand-written
    /// file, and answering `[]` for it would say no declaration in it was
    /// generated. It is named under the relation's own coverage instead.
    #[test]
    fn a_file_generated_before_records_existed_is_named_rather_than_emptied() {
        let root = tmp_root();
        write(
            &root,
            "old.glyph",
            "module old\n\n// Generated from old.yaml. Regenerate with \
             `glyph gen openapi old.yaml --out .`.\n\npub type Row = { id: string }\n",
        );
        let mut server = Server::new(root.clone());
        let (answer, is_error) = call_on(
            &mut server,
            "glyph_references",
            json!({ "path": "old.glyph", "name": "Row", "relation": "GENERATED_FROM" }),
        );
        assert!(!is_error, "{answer}");
        let entry = &answer["relations"]["GENERATED_FROM"];
        assert_eq!(entry["edges"].as_array().map(Vec::len), Some(0), "{answer}");
        let unindexed = entry["unindexed"].as_array().cloned().unwrap_or_default();
        assert_eq!(unindexed.len(), 1, "{answer}");
        assert_eq!(unindexed[0]["path"], "old.glyph", "{answer}");
        assert!(
            unindexed[0]["why"]
                .as_str()
                .unwrap_or_default()
                .contains("before records existed"),
            "{answer}"
        );
    }

    /// A declaration somebody added below the generated ones is not generated,
    /// and the record is what says so. The file is generated, the run wrote
    /// `Row`, and it did not write `Note`.
    #[test]
    fn a_declaration_the_record_does_not_name_gets_no_edge() {
        let root = tmp_root();
        std::fs::write(root.join("api.yaml"), "openapi: 3.0.0\n").unwrap();
        generated_file(
            &root,
            "api",
            "api",
            "pub type Row = { id: string }\n\npub type Note = { text: string }\n",
            &["api::Row"],
        );
        let mut server = Server::new(root.clone());
        let (answer, _) = call_on(
            &mut server,
            "glyph_references",
            json!({ "path": "api.glyph", "name": "Note", "relation": "GENERATED_FROM" }),
        );
        let entry = &answer["relations"]["GENERATED_FROM"];
        assert_eq!(entry["edges"].as_array().map(Vec::len), Some(0), "{answer}");
        assert_eq!(entry["unindexed"].as_array().map(Vec::len), Some(0), "{answer}");

        // And the declaration beside it, in the same file, still has its edge.
        let (answer, _) = call_on(
            &mut server,
            "glyph_references",
            json!({ "path": "api.glyph", "name": "Row", "relation": "GENERATED_FROM" }),
        );
        assert_eq!(
            answer["relations"]["GENERATED_FROM"]["edges"].as_array().map(Vec::len),
            Some(1),
            "{answer}"
        );
    }

    /// Coverage is per relation, and this relation's is not the sweep's.
    ///
    /// `CALLS` and `REFERENCES` read every file in the project, so one that
    /// does not parse hides occurrences from them. A generation record lives in
    /// the file that declares the entity, so the same unreadable file hides
    /// nothing from `GENERATED_FROM`, and naming it there would report a gap
    /// that does not exist.
    #[test]
    fn generated_from_states_its_own_coverage_rather_than_the_sweeps() {
        let root = tmp_root();
        std::fs::write(root.join("api.yaml"), "openapi: 3.0.0\n").unwrap();
        generated_file(&root, "api", "api", "pub type Row = { id: string }\n", &["api::Row"]);
        write(&root, "broken.glyph", "module c\npub fn (\n");
        let mut server = Server::new(root.clone());
        let (answer, is_error) = call_on(
            &mut server,
            "glyph_references",
            json!({ "path": "api.glyph", "name": "Row" }),
        );
        assert!(!is_error, "{answer}");
        for relation in ["CALLS", "REFERENCES"] {
            let named: Vec<&str> = answer["relations"][relation]["unindexed"]
                .as_array()
                .map(|u| u.iter().filter_map(|e| e["path"].as_str()).collect())
                .unwrap_or_default();
            assert_eq!(named, ["broken.glyph"], "{relation}: {answer}");
        }
        assert_eq!(
            answer["relations"]["GENERATED_FROM"]["unindexed"].as_array().map(Vec::len),
            Some(0),
            "an unreadable file elsewhere hides no generation record: {answer}"
        );
        assert_eq!(
            answer["relations"]["GENERATED_FROM"]["edges"].as_array().map(Vec::len),
            Some(1),
            "{answer}"
        );
    }

    /// A subject a generation record cannot be keyed by is named as that class,
    /// not answered with an empty list.
    ///
    /// A record names declarations, so a local binding is not something it can
    /// hold an entry for. `[]` would read as "nothing generated this", and the
    /// declaration around the binding may well be generated, which is exactly
    /// what the caller needs to know.
    #[test]
    fn a_local_binding_names_the_class_rather_than_claiming_nothing_generated_it() {
        let root = tmp_root();
        write(
            &root,
            "a.glyph",
            "module a\npub fn f() -> number {\n  let total = 1\n  return total\n}\n",
        );
        let mut server = Server::new(root.clone());
        let (answer, is_error) = call_on(
            &mut server,
            "glyph_references",
            json!({ "path": "a.glyph", "line": 2, "character": 6 }),
        );
        assert!(!is_error, "{answer}");
        assert!(answer["entity"].is_null(), "{answer}");
        let entry = &answer["relations"]["GENERATED_FROM"];
        assert_eq!(entry["edges"].as_array().map(Vec::len), Some(0), "{answer}");
        let classes = entry["not_indexed"].as_array().cloned().unwrap_or_default();
        assert_eq!(classes.len(), 1, "{answer}");
        assert!(
            classes[0].as_str().unwrap_or_default().contains("`module::name`"),
            "{answer}"
        );
    }

    /// The spelling that comes back in a reply is the spelling that goes out
    /// in a request. A vocabulary that can only be read is half a vocabulary.
    #[test]
    fn every_relation_is_selectable_where_it_is_answerable() {
        let root = tmp_root();
        write(&root, "a.glyph", COMMAND_A);
        let mut server = Server::new(root.clone());
        let (answer, is_error) = call_on(
            &mut server,
            "glyph_variants",
            json!({ "path": "a.glyph", "name": "Command", "relation": "MATCH_SITES" }),
        );
        assert!(!is_error, "{answer}");
        assert_eq!(answer["relation"], "MATCH_SITES", "{answer}");

        let (message, is_error) = call_raw(
            &mut server,
            "glyph_variants",
            json!({ "path": "a.glyph", "name": "Command", "relation": "CALLS" }),
        );
        assert!(is_error, "{message}");
        assert!(
            message.contains("CALLS") && message.contains("glyph_references"),
            "{message}"
        );

        let mut server = Server::new(field_project());
        let (answer, is_error) = call_on(
            &mut server,
            "glyph_references",
            json!({ "path": "types.glyph", "name": "User.email", "relation": "FIELD_ACCESS" }),
        );
        assert!(!is_error, "{answer}");
        assert_eq!(answer["relation"], "FIELD_ACCESS", "{answer}");

        let (message, is_error) = call_raw(
            &mut server,
            "glyph_references",
            json!({ "path": "types.glyph", "name": "User.email", "relation": "CALLS" }),
        );
        assert!(
            is_error,
            "a field address answered the occurrence relation: {message}"
        );
        assert!(message.contains("FIELD_ACCESS"), "{message}");
    }

    /// One symbol, one project, two spellings of the consumer's import. The
    /// answer names the same use site either way.
    ///
    /// A namespace-qualified read is a reference to the same symbol as a
    /// named-import read. When the qualified one was dropped the answer was
    /// not "no references", which would be wrong but visible. It was the
    /// declaration alone, shaped exactly like a complete answer for a symbol
    /// nobody calls, with the calling module absent from it entirely (G186).
    ///
    /// Three things are asserted, and dropping any of them lets the defect
    /// back in a different shape. Both spellings report the use. The covered
    /// text is the name and not the whole `render.label`, because this
    /// relation is what workspace rename writes its edits from. And the set is
    /// the same asked from the use as asked from the declaration.
    #[test]
    fn a_namespace_qualified_call_is_the_same_reference_as_a_named_one() {
        const RENDER: &str = "module render\npub fn label(s: string) -> string {\n  return s\n}\n";
        const NAMED: &str = "module policy\nimport render { label }\npub fn run(s: string) -> string {\n  return label(s)\n}\n";
        const QUALIFIED: &str = "module policy\nimport render\npub fn run(s: string) -> string {\n  return render.label(s)\n}\n";

        let build = |consumer: &str| {
            let root = tmp_root();
            write(&root, "render.glyph", RENDER);
            write(&root, "policy.glyph", consumer);
            root
        };
        // Every reported site as `(file, line, the source text it covers)`.
        let ask = |root: &Path, path: &str, line: u32, character: u32| -> Vec<(String, u64, String)> {
            let mut server = Server::new(root.to_path_buf());
            let args = json!({ "path": path, "line": line, "character": character });
            let sites = refs_at(&mut server, path, line, character);
            let names = ref_names(&mut server, root, args);
            assert_eq!(sites.len(), names.len());
            sites.into_iter().zip(names).map(|((p, l), n)| (p, l, n)).collect()
        };

        // `label` in its declaration: render.glyph line 1, character 7.
        let named = ask(&build(NAMED), "render.glyph", 1, 7);
        let qualified_root = build(QUALIFIED);
        let qualified = ask(&qualified_root, "render.glyph", 1, 7);

        // The use in the consumer, which is the half that must not depend on
        // the spelling: same file, same line, and the covered text is the name
        // rather than the qualified path.
        let use_site = ("policy.glyph".to_string(), 3, "label".to_string());
        assert!(named.contains(&use_site), "named spelling lost the call: {named:?}");
        assert!(
            qualified.contains(&use_site),
            "the namespace spelling dropped the call: {qualified:?}"
        );

        // Every file that names the symbol, either way.
        let files = |v: &[(String, u64, String)]| {
            let mut f: Vec<String> = v.iter().map(|(p, _, _)| p.clone()).collect();
            f.sort();
            f.dedup();
            f
        };
        assert_eq!(files(&named), files(&qualified), "{named:?} vs {qualified:?}");

        // The one difference the two answers are allowed. `import render { label }`
        // has a `label` token to point at; `import render` has none, and the
        // `render` token is a reference to the module, not to `label`.
        assert_eq!(named.len(), 3, "{named:?}");
        assert_eq!(qualified.len(), 2, "{qualified:?}");

        // The same set asked from the qualified use itself: `label` in
        // `render.label` at policy.glyph line 3, character 16. A cursor there
        // addressed nothing, so the tool answered `[]` for a symbol with at
        // least the reference under the cursor.
        let from_the_use = ask(&qualified_root, "policy.glyph", 3, 16);
        assert_eq!(from_the_use, qualified, "{from_the_use:?} vs {qualified:?}");
    }

    #[test]
    fn symbols_tool_searches_the_workspace() {
        let root = tmp_root();
        write(&root, "a.glyph", "module a\ntype Color = Red | Blue\nfn paint() -> number {\n  return 1\n}\n");
        let (value, is_error) = call(&root, "glyph_symbols", json!({ "query": "col" }));
        assert!(!is_error);
        let names: Vec<&str> = value
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"Color"), "{names:?}");
    }

    #[test]
    fn a_missing_file_is_a_tool_error_not_a_crash() {
        let root = tmp_root();
        let (_v, is_error) = call(&root, "glyph_diagnostics", json!({ "path": "nope.glyph" }));
        assert!(is_error);
    }
    // ---- the database-backed references path ----
    //
    // Three properties, and no one of them substitutes for another: the answer
    // must follow disk with no notification (`not stale`), a repeat must cost
    // nothing (`actually a cache`), and a file that did not exist when the
    // server started must be found.

    #[test]
    fn a_file_rewritten_behind_the_server_is_seen() {
        let root = tmp_root();
        write(&root, "a.glyph", DECL);
        write(&root, "b.glyph", IMPORTER);
        let mut server = Server::new(root.clone());

        // Declaration in a, import binding + one use in b.
        let before = refs_at(&mut server, "a.glyph", 1, 7);
        assert_eq!(before.len(), 3, "{before:?}");

        // Rewrite b on disk behind the server's back: no notification, no
        // restart, nothing told the server anything happened.
        write(&root, "b.glyph", NO_IMPORT);

        let after = refs_at(&mut server, "a.glyph", 1, 7);
        assert_eq!(after.len(), 1, "stale answer: {after:?}");
        assert_eq!(after[0].0, "a.glyph");
    }

    #[test]
    fn a_file_created_after_the_server_started_is_found() {
        let root = tmp_root();
        write(&root, "a.glyph", DECL);
        let mut server = Server::new(root.clone());
        assert_eq!(refs_at(&mut server, "a.glyph", 1, 7).len(), 1);

        // The directory walk, not a watcher, is what notices this.
        write(&root, "b.glyph", IMPORTER);

        let after = refs_at(&mut server, "a.glyph", 1, 7);
        assert_eq!(after.len(), 3, "{after:?}");
        assert!(after.iter().any(|(p, _)| p == "b.glyph"), "{after:?}");
    }

    #[test]
    fn a_deleted_file_leaves_the_database() {
        let root = tmp_root();
        write(&root, "a.glyph", DECL);
        write(&root, "b.glyph", IMPORTER);
        let mut server = Server::new(root.clone());
        assert_eq!(refs_at(&mut server, "a.glyph", 1, 7).len(), 3);

        std::fs::remove_file(root.join("b.glyph")).unwrap();

        let after = refs_at(&mut server, "a.glyph", 1, 7);
        assert_eq!(after.len(), 1, "{after:?}");
    }


    /// A server whose databases log the name of every query they execute, and
    /// the log. `WillExecute` is the only event that means work happened.
    ///
    /// salsa renders a `DatabaseKeyIndex` as its query name only while the
    /// database is attached, which it is inside the event callback.
    fn recording_server(root: &Path) -> (Server, Arc<std::sync::Mutex<Vec<String>>>) {
        let log: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = Arc::clone(&log);
        let sink: EventSink = Arc::new(move |event: &glyph_db::Event| {
            if let glyph_db::EventKind::WillExecute { database_key } = &event.kind {
                recorder.lock().unwrap().push(format!("{database_key:?}"));
            }
        });
        (Server::with_event_sink(root.to_path_buf(), sink), log)
    }

    /// A repeat call with nothing changed must execute **zero** salsa queries.
    ///
    /// This is the test that catches the trap the whole refresh is written
    /// around: salsa 0.28 does not backdate an input write, so a refresh that
    /// wrote every file's text unconditionally would re-execute `parse_module` for
    /// every file on every call — a cache with a permanent zero hit rate, and
    /// slower than no cache at all, while every other test here still passed.
    #[test]
    fn a_repeat_call_executes_no_queries() {
        let root = tmp_root();
        write(&root, "a.glyph", DECL);
        write(&root, "b.glyph", IMPORTER);

        let (mut server, log) = recording_server(&root);

        let first_answer = refs_at(&mut server, "a.glyph", 1, 7);
        let first: Vec<String> = std::mem::take(&mut log.lock().unwrap());
        assert_eq!(first_answer.len(), 3, "{first_answer:?}");
        assert_eq!(
            first.iter().filter(|k| k.starts_with("parse_module")).count(),
            2,
            "the cold call must parse both files: {first:?}"
        );

        let second_answer = refs_at(&mut server, "a.glyph", 1, 7);
        let second: Vec<String> = std::mem::take(&mut log.lock().unwrap());
        assert_eq!(second_answer, first_answer);
        assert_eq!(
            second.iter().filter(|k| k.starts_with("parse_module")).count(),
            0,
            "parse_module re-executed on an unchanged repeat call: {second:?}"
        );
        assert!(
            second.is_empty(),
            "an unchanged repeat call executed queries: {second:?}"
        );

        // And an edit still gets through: only the edited file re-parses.
        write(&root, "b.glyph", NO_IMPORT);
        let third_answer = refs_at(&mut server, "a.glyph", 1, 7);
        let third: Vec<String> = std::mem::take(&mut log.lock().unwrap());
        assert_eq!(third_answer.len(), 1, "{third_answer:?}");
        assert_eq!(
            third.iter().filter(|k| k.starts_with("parse_module")).count(),
            1,
            "only the edited file should re-parse: {third:?}"
        );
    }

    #[test]
    fn each_project_under_the_root_gets_its_own_database() {
        // Two sibling projects, each marked by a package.json "glyph" key, each
        // with its own `a` module. A reference query in one must not reach into
        // the other (D41).
        let root = tmp_root();
        for project in ["one", "two"] {
            let dir = root.join(project);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("package.json"), r#"{"name":"p","glyph":{}}"#).unwrap();
            write(&dir, "a.glyph", DECL);
            write(&dir, "b.glyph", IMPORTER);
        }
        let mut server = Server::new(root.clone());
        let one = refs_at(&mut server, "one/a.glyph", 1, 7);
        assert_eq!(one.len(), 3, "{one:?}");
        assert!(one.iter().all(|(p, _)| p.starts_with("one/")), "{one:?}");
        let two = refs_at(&mut server, "two/a.glyph", 1, 7);
        assert_eq!(two.len(), 3, "{two:?}");
        assert!(two.iter().all(|(p, _)| p.starts_with("two/")), "{two:?}");
        assert_eq!(server.projects.len(), 2);
    }

    #[test]
    fn only_four_databases_stay_live() {
        let root = tmp_root();
        for n in 0..6 {
            let dir = root.join(format!("p{n}"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("package.json"), r#"{"name":"p","glyph":{}}"#).unwrap();
            write(&dir, "a.glyph", DECL);
        }
        let mut server = Server::new(root.clone());
        for n in 0..6 {
            refs_at(&mut server, &format!("p{n}/a.glyph"), 1, 7);
        }
        assert_eq!(server.projects.len(), MAX_LIVE_DATABASES);
        // Most-recently-used first, so the last project queried is at the front
        // and the first two were evicted. The expectation is canonicalized
        // because the server canonicalizes its root: on macOS a temporary
        // directory under `/var` resolves to `/private/var`, and comparing the
        // two spellings tests the test rather than the code.
        assert_eq!(
            server.projects[0].root,
            std::fs::canonicalize(root.join("p5")).unwrap()
        );
    }

    /// The not-found message must not list a name it would refuse.
    ///
    /// `by_name` holds namespace imports, aliased imports and prelude entries
    /// beside real declarations, and none of those has an identity to return.
    /// Listing them made the error deny a name and then offer it back, which is
    /// a loop rather than a next step.
    #[test]
    fn the_not_found_list_only_holds_names_that_would_answer() {
        let root = tmp_root();
        std::fs::write(root.join("package.json"), r#"{"name":"p","glyph":{}}"#).unwrap();
        write(&root, "a.glyph", DECL);
        write(
            &root,
            "c.glyph",
            "module c\nimport a\nimport a as alias_a\npub fn also() -> number {\n  return 1\n}\n",
        );

        let mut server = Server::new(root.clone());
        let (text, is_error) = call_raw(
            &mut server,
            "glyph_references",
            json!({ "path": "c.glyph", "name": "a" }),
        );
        assert!(is_error, "a namespace import has no identity to return: {text}");

        let listed = text.split("It declares: ").nth(1).unwrap_or("").to_string();
        // The failing name and the alias both name modules, so neither may be
        // offered as a name that would have worked.
        for refused in ["a", "alias_a"] {
            assert!(
                !listed
                    .split(", ")
                    .any(|n| n.trim().trim_end_matches('.') == refused),
                "the list offers `{refused}`, which this tool refuses: {text}"
            );
        }
        assert!(
            listed.contains("also"),
            "a real declaration should still be listed: {text}"
        );
    }

    /// A `.glyph` file the directory walk skips is not part of the project.
    /// Asking about it answers from its own contents, because the caller asked
    /// about that file; what it must not do is change the answer to a question
    /// about a different file, then or later.
    ///
    /// The second half is the one that matters most. Before this was fixed the
    /// answer to an unchanged question moved from 3 to 5 and back to 3, and the
    /// move back was the LRU evicting the database. An answer that depends on
    /// what else was asked, and reverts when a cache forgets, is worse than a
    /// slow answer.
    #[test]
    fn asking_about_a_file_outside_the_walk_leaves_other_answers_alone() {
        let root = tmp_root();
        for n in 0..5 {
            let dir = root.join(format!("p{n}"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("package.json"), r#"{"name":"p","glyph":{}}"#).unwrap();
            write(&dir, "a.glyph", DECL);
            write(&dir, "b.glyph", IMPORTER);
        }
        // Under a dot directory, so `collect_glyph_files` never reaches it.
        let hidden = root.join("p0").join(".hidden");
        std::fs::create_dir_all(&hidden).unwrap();
        write(&hidden, "c.glyph", OUTSIDE_IMPORTER);

        let mut server = Server::new(root.clone());

        // Declaration in a, import binding + one use in b.
        let before = refs_at(&mut server, "p0/a.glyph", 1, 7);
        assert_eq!(before.len(), 3, "{before:?}");

        // The question asked *about* the skipped file still reads it: the three
        // above plus its own import binding and use.
        let outside = refs_at(&mut server, "p0/.hidden/c.glyph", 1, 11);
        assert_eq!(outside.len(), 5, "{outside:?}");

        // Nothing changed on disk, so the first question answers the same.
        let after = refs_at(&mut server, "p0/a.glyph", 1, 7);
        assert_eq!(
            after, before,
            "asking about p0/.hidden/c.glyph changed a different file's answer: {after:?}"
        );

        // And it still answers the same once the LRU has evicted p0's database
        // and rebuilt it from disk: eviction must not be what decides.
        for n in 1..5 {
            refs_at(&mut server, &format!("p{n}/a.glyph"), 1, 7);
        }
        let rebuilt = refs_at(&mut server, "p0/a.glyph", 1, 7);
        assert_eq!(
            rebuilt, before,
            "the answer moved when the cache evicted the database: {rebuilt:?}"
        );
    }

    /// A local binding is a single-file question. Answering it must not build
    /// the project: no directory walk, no re-reading every file, no database.
    ///
    /// The sweep used to run before the position was resolved, so a question
    /// whose answer never left the file still paid for the whole project, and
    /// paid more the bigger the project got. On a 340-file tree that was 77 ms
    /// of work thrown away.
    #[test]
    fn a_local_binding_is_answered_without_building_the_project() {
        let root = tmp_root();
        write(&root, "a.glyph", DECL);
        write(&root, "b.glyph", IMPORTER);
        write(
            &root,
            "c.glyph",
            "module c\nfn f() -> number {\n  let total = 1\n  return total\n}\n",
        );
        let mut server = Server::new(root.clone());

        // `total`, declared on line 2 and used on line 3.
        let local = refs_at(&mut server, "c.glyph", 2, 6);
        assert_eq!(local.len(), 2, "{local:?}");
        assert!(local.iter().all(|(p, _)| p == "c.glyph"), "{local:?}");
        assert!(
            server.projects.is_empty(),
            "a local binding walked the project"
        );

        // A position that names nothing is the same question, cheaper.
        let nothing = refs_at(&mut server, "c.glyph", 1, 0);
        assert!(nothing.is_empty(), "{nothing:?}");
        assert!(
            server.projects.is_empty(),
            "an unresolved position walked the project"
        );

        // A global symbol still does build it, and still answers across files.
        let global = refs_at(&mut server, "a.glyph", 1, 7);
        assert_eq!(global.len(), 3, "{global:?}");
        assert_eq!(server.projects.len(), 1);
    }

    /// The same holds for a file the walk does not reach: asking about it twice
    /// must not re-read it into a second salsa input.
    ///
    /// It lives in a slot that every refresh rewrites, and the cheap way to
    /// write that is to build a fresh `SourceFile` each time. That would
    /// re-parse the file on every call and leave the old input behind in a
    /// database that frees nothing.
    #[test]
    fn a_repeat_call_about_a_file_outside_the_walk_executes_no_queries() {
        let root = tmp_root();
        // Marked, so the skipped file's project is still this root: an
        // unmarked file's module half is counted from its own directory
        // (G180), which would put `.hidden/c.glyph` in a project of its own
        // and leave it nothing to be outside of.
        std::fs::write(root.join("package.json"), r#"{"name":"p","glyph":{}}"#).unwrap();
        write(&root, "a.glyph", DECL);
        let hidden = root.join(".hidden");
        std::fs::create_dir_all(&hidden).unwrap();
        write(&hidden, "c.glyph", OUTSIDE_IMPORTER);
        let (mut server, log) = recording_server(&root);

        // The declaration in a, plus the import binding and use in the file the
        // walk skips.
        let first = refs_at(&mut server, ".hidden/c.glyph", 1, 11);
        assert_eq!(first.len(), 3, "{first:?}");
        let cold: Vec<String> = std::mem::take(&mut log.lock().unwrap());
        assert_eq!(
            cold.iter().filter(|k| k.starts_with("parse_module")).count(),
            2,
            "the cold call must parse both files: {cold:?}"
        );

        let second = refs_at(&mut server, ".hidden/c.glyph", 1, 11);
        let events: Vec<String> = std::mem::take(&mut log.lock().unwrap());
        assert_eq!(second, first);
        assert!(
            events.is_empty(),
            "an unchanged repeat about a non-member executed queries: {events:?}"
        );
    }

    // ---- addressing an entity by name ----
    //
    // A position is what an editor has. An agent has a name, and a coordinate
    // it recorded a few edits ago is not the same address it was.

    /// The demonstration the `name` argument exists for.
    ///
    /// Against published 0.1.103 the position was the only address, so an agent
    /// that recorded line 1 and asked again after a declaration was inserted
    /// above got a well-formed answer about the inserted declaration instead.
    /// No error, nothing in the result to notice.
    #[test]
    fn a_name_survives_a_declaration_inserted_above_it() {
        let root = tmp_root();
        write(&root, "a.glyph", CHARGE);
        write(&root, "b.glyph", CHARGE_IMPORTER);
        let mut server = Server::new(root.clone());

        // The declaration in a, the import binding in b, and b's one call.
        let named = ref_names(&mut server, &root, json!({ "path": "a.glyph", "name": "charge" }));
        assert_eq!(named, ["charge", "charge", "charge"], "{named:?}");
        let positioned = ref_names(
            &mut server,
            &root,
            json!({ "path": "a.glyph", "line": 1, "character": 7 }),
        );
        assert_eq!(positioned, named, "the two addresses must start out equal");

        // One unrelated declaration inserted above. Nothing about `charge`
        // changed; every line below it moved.
        write(&root, "a.glyph", AUDIT_ABOVE_CHARGE);

        let named_again =
            ref_names(&mut server, &root, json!({ "path": "a.glyph", "name": "charge" }));
        assert_eq!(
            named_again,
            ["charge", "charge", "charge"],
            "the name stopped addressing `charge`: {named_again:?}"
        );

        // And the recorded coordinate now answers about the neighbour.
        let positioned_again = ref_names(
            &mut server,
            &root,
            json!({ "path": "a.glyph", "line": 1, "character": 7 }),
        );
        assert_eq!(positioned_again, ["audit"], "{positioned_again:?}");
    }

    /// The inverse, so the guarantee above is not vacuous: a name that no
    /// longer names anything must come back not-found rather than quietly
    /// resolving to whatever is nearby.
    #[test]
    fn a_renamed_entity_is_not_found_under_its_old_name() {
        let root = tmp_root();
        write(&root, "a.glyph", CHARGE);
        write(&root, "b.glyph", CHARGE_IMPORTER);
        let mut server = Server::new(root.clone());
        let before = ref_names(&mut server, &root, json!({ "path": "a.glyph", "name": "charge" }));
        assert_eq!(before, ["charge", "charge", "charge"], "{before:?}");

        // A real rename, both sides of the import, so the project stays valid.
        write(&root, "a.glyph", &CHARGE.replace("charge", "settle"));
        write(&root, "b.glyph", &CHARGE_IMPORTER.replace("charge", "settle"));

        let (message, is_error) = call_raw(
            &mut server,
            "glyph_references",
            json!({ "path": "a.glyph", "name": "charge" }),
        );
        assert!(is_error, "the old name still answered: {message}");
        assert!(message.contains("charge"), "{message}");
        assert!(
            message.contains("settle"),
            "the message should say what the module does declare: {message}"
        );

        // The new name answers, so the error above is a missing name and not a
        // broken lookup.
        let after = ref_names(&mut server, &root, json!({ "path": "a.glyph", "name": "settle" }));
        assert_eq!(after, ["settle", "settle", "settle"], "{after:?}");
    }

    /// Both addresses at once is a cross-check, not a preference: they agree
    /// and the call answers, or they disagree and the call fails naming both.
    ///
    /// This is also the guard that keeps the two lookups honest. The position
    /// path resolves through `symbol_target_at` and the name path through
    /// `named_target`, and the agreeing half of this test fails the moment the
    /// two identity rules drift apart.
    #[test]
    fn a_position_and_a_name_that_disagree_are_an_error() {
        let root = tmp_root();
        write(&root, "a.glyph", CHARGE);
        write(&root, "b.glyph", CHARGE_IMPORTER);
        let mut server = Server::new(root.clone());

        let both = ref_names(
            &mut server,
            &root,
            json!({ "path": "a.glyph", "line": 1, "character": 7, "name": "charge" }),
        );
        assert_eq!(both, ["charge", "charge", "charge"], "{both:?}");

        write(&root, "a.glyph", AUDIT_ABOVE_CHARGE);

        // The stale coordinate covers `audit` now. Answering either side would
        // be a guess, so the caller is told instead.
        let (message, is_error) = call_raw(
            &mut server,
            "glyph_references",
            json!({ "path": "a.glyph", "line": 1, "character": 7, "name": "charge" }),
        );
        assert!(is_error, "a disagreeing address answered: {message}");
        assert!(
            message.contains("audit") && message.contains("charge"),
            "the error must name both sides: {message}"
        );

        // The moved coordinate agrees with the name again.
        let moved = ref_names(
            &mut server,
            &root,
            json!({ "path": "a.glyph", "line": 4, "character": 7, "name": "charge" }),
        );
        assert_eq!(moved, ["charge", "charge", "charge"], "{moved:?}");
    }

    /// One of the two addresses is required, and a malformed `name` is a
    /// malformed call. Ignoring it and falling back to the position is how a
    /// typo becomes a confident answer about something else.
    #[test]
    fn a_call_needs_exactly_one_kind_of_address() {
        let root = tmp_root();
        write(&root, "a.glyph", CHARGE);
        write(&root, "b.glyph", CHARGE_IMPORTER);
        let mut server = Server::new(root.clone());

        let (message, is_error) =
            call_raw(&mut server, "glyph_references", json!({ "path": "a.glyph" }));
        assert!(is_error, "a call with no address answered: {message}");
        assert!(message.contains("name"), "{message}");

        // A position that would otherwise answer, alongside a `name` that is
        // not a string.
        let (message, is_error) = call_raw(
            &mut server,
            "glyph_references",
            json!({ "path": "a.glyph", "line": 1, "character": 7, "name": 7 }),
        );
        assert!(is_error, "a non-string `name` was ignored: {message}");
        assert!(message.contains("name"), "{message}");
    }

    /// A name is looked up in the module namespace of the file it is asked
    /// about, and that namespace includes imports, so naming `charge` from the
    /// importing module answers about the module that declares it. That is the
    /// identity the position form already reports for an import binding.
    #[test]
    fn a_name_asked_of_an_importing_module_resolves_to_the_declaring_one() {
        let root = tmp_root();
        write(&root, "a.glyph", CHARGE);
        write(&root, "b.glyph", CHARGE_IMPORTER);
        let mut server = Server::new(root.clone());

        let declaring = ref_names(&mut server, &root, json!({ "path": "a.glyph", "name": "charge" }));
        assert_eq!(declaring, ["charge", "charge", "charge"], "{declaring:?}");
        let importing = ref_names(&mut server, &root, json!({ "path": "b.glyph", "name": "charge" }));
        assert_eq!(importing, declaring, "{importing:?}");

        // `charge` in `import a { charge }`, the position form of the same
        // question.
        let at_binding = ref_names(
            &mut server,
            &root,
            json!({ "path": "b.glyph", "line": 1, "character": 11 }),
        );
        assert_eq!(at_binding, declaring, "{at_binding:?}");
    }

    /// The module namespace is flat, so a hoisted union variant is a top-level
    /// name like any other and can be addressed as one.
    #[test]
    fn a_union_variant_can_be_addressed_by_name() {
        let root = tmp_root();
        write(
            &root,
            "a.glyph",
            "module a\npub type Color = Red | Blue\npub fn pick() -> Color {\n  return Red\n}\n",
        );
        let mut server = Server::new(root.clone());
        let red = ref_names(&mut server, &root, json!({ "path": "a.glyph", "name": "Red" }));
        assert_eq!(red, ["Red", "Red"], "{red:?}");
    }

    /// A `let` has no name-address: it is not in the module's top-level table,
    /// so naming it is not-found rather than a match on something else. The
    /// position form still answers it, file-scoped, without building the
    /// project.
    #[test]
    fn a_local_binding_cannot_be_addressed_by_name() {
        let root = tmp_root();
        write(
            &root,
            "c.glyph",
            "module c\npub fn f() -> number {\n  let total = 1\n  return total\n}\n",
        );
        let mut server = Server::new(root.clone());

        let (message, is_error) = call_raw(
            &mut server,
            "glyph_references",
            json!({ "path": "c.glyph", "name": "total" }),
        );
        assert!(is_error, "a local answered a name address: {message}");
        assert!(message.contains("total"), "{message}");

        let local = ref_names(
            &mut server,
            &root,
            json!({ "path": "c.glyph", "line": 2, "character": 6 }),
        );
        assert_eq!(local, ["total", "total"], "{local:?}");
        assert!(
            server.projects.is_empty(),
            "a file-scoped question walked the project"
        );
    }

    /// The name form keeps what the position form established: a repeat call
    /// with nothing changed executes no salsa queries, and an edit still gets
    /// through.
    #[test]
    fn a_repeat_call_addressed_by_name_executes_no_queries() {
        let root = tmp_root();
        write(&root, "a.glyph", CHARGE);
        write(&root, "b.glyph", CHARGE_IMPORTER);
        let (mut server, log) = recording_server(&root);

        let first = ref_names(&mut server, &root, json!({ "path": "a.glyph", "name": "charge" }));
        assert_eq!(first, ["charge", "charge", "charge"], "{first:?}");
        let cold: Vec<String> = std::mem::take(&mut log.lock().unwrap());
        assert_eq!(
            cold.iter().filter(|k| k.starts_with("parse_module")).count(),
            2,
            "the cold call must parse both files: {cold:?}"
        );

        let second = ref_names(&mut server, &root, json!({ "path": "a.glyph", "name": "charge" }));
        let events: Vec<String> = std::mem::take(&mut log.lock().unwrap());
        assert_eq!(second, first);
        assert!(
            events.is_empty(),
            "an unchanged repeat addressed by name executed queries: {events:?}"
        );

        // A declaration inserted above is a real edit: the file re-parses, and
        // the answer is still about `charge`.
        write(&root, "a.glyph", AUDIT_ABOVE_CHARGE);
        let third = ref_names(&mut server, &root, json!({ "path": "a.glyph", "name": "charge" }));
        let after: Vec<String> = std::mem::take(&mut log.lock().unwrap());
        assert_eq!(third, ["charge", "charge", "charge"], "{third:?}");
        assert_eq!(
            after.iter().filter(|k| k.starts_with("parse_module")).count(),
            1,
            "only the edited file should re-parse: {after:?}"
        );
    }

    /// The schema says what each tool takes. `path` is the only required
    /// argument on `glyph_references`, where `name` sits beside the position;
    /// `glyph_variants` answers about a type and takes the name and nothing
    /// else. The two tools that answer about an expression or a reference
    /// occurrence rather than about an entity are deliberately position-only.
    #[test]
    fn a_name_addresses_an_entity_and_a_position_addresses_a_cursor() {
        let mut server = Server::new(tmp_root());
        let list = handle(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            &mut server,
        )
        .unwrap();
        let tools = list["result"]["tools"].as_array().unwrap().clone();
        let spec = |want: &str| {
            tools
                .iter()
                .find(|t| t["name"] == want)
                .unwrap_or_else(|| panic!("missing {want}"))
                .clone()
        };

        let refs = spec("glyph_references");
        assert!(
            refs["inputSchema"]["properties"]["name"].is_object(),
            "{refs}"
        );
        assert_eq!(refs["inputSchema"]["required"], json!(["path"]), "{refs}");

        // A type has no cursor: the relation is keyed by declaration, so the
        // only address is the name.
        let vars = spec("glyph_variants");
        assert!(
            vars["inputSchema"]["properties"]["name"].is_object(),
            "{vars}"
        );
        assert!(
            vars["inputSchema"]["properties"]["line"].is_null(),
            "glyph_variants grew a position argument: {vars}"
        );

        for name in ["glyph_hover", "glyph_definition"] {
            let tool = spec(name);
            assert_eq!(
                tool["inputSchema"]["required"],
                json!(["path", "line", "character"]),
                "{name} changed its required arguments"
            );
            assert!(
                tool["inputSchema"]["properties"]["name"].is_null(),
                "{name} grew a `name` argument"
            );
        }
    }

    // ---- addressing a record field ----

    /// A project whose `types` module declares two records that each have a
    /// `name` field, plus a union carrying one of them as a payload. Every
    /// field case this addressing has to survive is reachable from it.
    fn field_project() -> PathBuf {
        let root = tmp_root();
        write(
            &root,
            "types.glyph",
            "module types\n\
             pub type User = {\n  name: string,\n  email: string,\n}\n\
             pub type Company = {\n  name: string,\n}\n\
             pub type Load = Loaded(User) | Empty\n",
        );
        write(
            &root,
            "app.glyph",
            "module app\n\
             import types { User, Company, Load, Loaded, Empty }\n\
             pub fn greet(u: User) -> string {\n  return u.email\n}\n\
             pub fn label(u: User) -> string {\n  return u.name\n}\n\
             pub fn org(c: Company) -> string {\n  return c.name\n}\n\
             pub fn from_payload(l: Load) -> string {\n  return match l {\n\
             \u{20}   Loaded(u) => u.email,\n    Empty => \"none\",\n  }\n}\n",
        );
        root
    }

    /// Ask `glyph_references` about a field and return the parsed answer. The
    /// raw text is read first so a refusal shows its own words rather than the
    /// `null` a failed parse leaves behind.
    fn field_answer(server: &mut Server, path: &str, name: &str) -> Value {
        let (text, is_error) = call_raw(
            server,
            "glyph_references",
            json!({ "path": path, "name": name }),
        );
        assert!(!is_error, "asked about `{name}`: {text}");
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("not JSON ({e}): {text}"))
    }

    /// `email` on its own is not an address: the module declares no such
    /// top-level name, and two records in the same module could each declare a
    /// field of that name. The address is the record and the field.
    #[test]
    fn a_field_is_addressed_through_its_record() {
        let root = field_project();
        let mut server = Server::new(root.clone());
        let value = field_answer(&mut server, "types.glyph", "User.email");
        assert_eq!(value["entity"], json!("types::User.email"), "{value}");
        let sites: Vec<String> = value["sites"]
            .as_array()
            .expect("sites")
            .iter()
            .map(|s| format!("{} {}", s["declaration"], s["access"]))
            .collect();
        assert!(
            sites.iter().any(|s| s.contains("app::greet") && s.contains("read")),
            "the direct member access is missing: {sites:?}"
        );
        assert!(
            sites.iter().any(|s| s.contains("app::from_payload")),
            "the access through a payload binding is missing: {sites:?}"
        );
    }

    /// Two records in one module, each with a `name` field. They are two
    /// entities, and an answer about one must not carry the other's site.
    #[test]
    fn same_named_fields_on_two_records_are_two_entities() {
        let root = field_project();
        let mut server = Server::new(root.clone());
        let value = field_answer(&mut server, "types.glyph", "Company.name");
        assert_eq!(value["entity"], json!("types::Company.name"), "{value}");
        let decls: Vec<String> = value["sites"]
            .as_array()
            .expect("sites")
            .iter()
            .map(|s| s["declaration"].as_str().unwrap_or_default().to_string())
            .collect();
        assert!(
            decls.iter().any(|d| d == "app::org"),
            "the Company.name read is missing: {decls:?}"
        );
        // `app::label` reads `User.name`, the same spelling on the other
        // record, and `types::User` declares it. Both are sites of a `name`
        // field and neither is a site of this one, so a filter on the spelling
        // alone would carry them here.
        assert!(
            !decls.iter().any(|d| d == "app::label"),
            "the same-named field on the other record was merged in: {decls:?}"
        );
        assert!(
            !decls.iter().any(|d| d == "types::User"),
            "the other record's declaration of `name` was merged in: {decls:?}"
        );

        // And the other way round, so the answer is not simply narrow.
        let other = field_answer(&mut server, "types.glyph", "User.name");
        let decls: Vec<String> = other["sites"]
            .as_array()
            .expect("sites")
            .iter()
            .map(|s| s["declaration"].as_str().unwrap_or_default().to_string())
            .collect();
        assert!(
            decls.iter().any(|d| d == "app::label") && !decls.iter().any(|d| d == "app::org"),
            "`User.name` did not resolve to its own record's site: {decls:?}"
        );
    }

    /// The site kinds, as `(declaration, access)` pairs.
    fn field_kinds(value: &Value, key: &str) -> Vec<(String, String)> {
        value[key]
            .as_array()
            .unwrap_or_else(|| panic!("no `{key}` in {value}"))
            .iter()
            .map(|s| {
                (
                    s["declaration"].as_str().unwrap_or_default().to_string(),
                    s["access"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect()
    }

    /// The declaration is a site, and so is a write. A rename has to edit both,
    /// so an impact set that held only the reads would be missing the two edits
    /// the caller is most certain to need.
    #[test]
    fn a_field_answer_holds_the_declaration_the_reads_and_the_writes() {
        let root = tmp_root();
        write(
            &root,
            "types.glyph",
            "module types\n\
             pub type User = {\n  name: string,\n  email: string,\n}\n\
             pub type Account = {\n  owner: User,\n}\n",
        );
        write(
            &root,
            "app.glyph",
            "module app\n\
             import types { User, Account }\n\
             pub fn rename(u: User, from: User) -> string {\n\
             \u{20} mut u.email = from.email\n  return u.email\n}\n\
             pub fn adopt(a: Account, from: User) -> string {\n\
             \u{20} mut a.owner.email = from.email\n  return a.owner.email\n}\n",
        );
        let mut server = Server::new(root.clone());
        let value = field_answer(&mut server, "types.glyph", "User.email");
        let kinds = field_kinds(&value, "sites");
        assert!(
            kinds.contains(&("types::User".to_string(), "declaration".to_string())),
            "the declaration is not a site: {kinds:?}"
        );
        assert!(
            kinds.contains(&("app::rename".to_string(), "write".to_string())),
            "the assignment target is not reported as a write: {kinds:?}"
        );
        assert!(
            kinds.contains(&("app::rename".to_string(), "read".to_string())),
            "the read after the write is missing: {kinds:?}"
        );
        // `mut u.email = from.email` reads the same field on the right of the
        // same statement, and `mut a.owner.email = from.email` writes it
        // through a chain. Two writes and four reads across the two functions,
        // and the reads are the ones a coarser answer gets wrong.
        assert_eq!(
            kinds.iter().filter(|(_, a)| a == "write").count(),
            2,
            "the value side of an assignment was called a write: {kinds:?}"
        );
        assert_eq!(
            kinds.iter().filter(|(_, a)| a == "read").count(),
            4,
            "the reads are not all here: {kinds:?}"
        );

        // The other half of the chained lvalue. `a.owner` inside
        // `mut a.owner.email = ...` is read to reach the field being written,
        // and it is not itself written: what travels into the member arm is the
        // target's own span, so only the outermost member of the chain matches
        // it. A flag set for the statement would call this a write too.
        let owner = field_answer(&mut server, "types.glyph", "Account.owner");
        let kinds = field_kinds(&owner, "sites");
        assert!(
            !kinds.contains(&("app::adopt".to_string(), "write".to_string())),
            "an inner member of a chained lvalue was called a write: {kinds:?}"
        );
        assert_eq!(
            kinds.iter().filter(|(_, a)| a == "read").count(),
            2,
            "the two reads of `a.owner` are not both here: {kinds:?}"
        );
    }

    /// A project file the sweep cannot read is named in the field answer.
    ///
    /// The relation holds nothing for a file that does not parse, so its field
    /// sites are invisible here. Leaving it out would make a list of the files
    /// that did parse read as the whole project, which is the partial list
    /// shaped like a complete one.
    #[test]
    fn a_file_the_sweep_cannot_read_is_named_in_a_field_answer() {
        let root = tmp_root();
        write(
            &root,
            "types.glyph",
            "module types\npub type User = {\n  name: string,\n  email: string,\n}\n",
        );
        write(
            &root,
            "app.glyph",
            "module app\n\
             import types { User }\n\
             pub fn greet(u: User) -> string {\n  return u.email\n}\n",
        );
        write(&root, "broken.glyph", "module broken\npub fn oops( {\n");
        let mut server = Server::new(root.clone());
        let value = field_answer(&mut server, "types.glyph", "User.email");
        let unindexed = value["unindexed"]
            .as_array()
            .unwrap_or_else(|| panic!("no `unindexed` in {value}"));
        let named: Vec<&str> = unindexed
            .iter()
            .filter_map(|u| u["path"].as_str())
            .collect();
        assert_eq!(named, vec!["broken.glyph"], "{value}");
        assert!(
            unindexed[0]["why"].as_str().unwrap_or_default().contains("field site"),
            "the file is named with no reason for it: {}",
            unindexed[0]
        );
        // The readable file's site is still there, so the coverage statement is
        // an addition to the answer rather than a replacement for it.
        let kinds = field_kinds(&value, "sites");
        assert!(
            kinds.contains(&("app::greet".to_string(), "read".to_string())),
            "the readable file's site was lost: {kinds:?}"
        );
    }

    /// A record reached only through a namespace import cannot have its fields
    /// addressed, and the refusal says which spelling would work.
    ///
    /// Falling through to the declaration path answered "module `ns` declares
    /// no top-level name `types.User.email`", which is true and says nothing
    /// about the form. The limit itself is the one `named_target` has for a
    /// namespace: it names a module, not a symbol, so there is no identity to
    /// key a field to.
    #[test]
    fn a_namespaced_record_is_refused_with_the_spelling_that_works() {
        let root = tmp_root();
        write(
            &root,
            "types.glyph",
            "module types\npub type User = {\n  name: string,\n  email: string,\n}\n",
        );
        write(
            &root,
            "ns.glyph",
            "module ns\n\
             import types\n\
             pub fn greet(u: types.User) -> string {\n  return u.email\n}\n",
        );
        let mut server = Server::new(root.clone());
        let (text, is_error) = call_raw(
            &mut server,
            "glyph_references",
            json!({ "path": "ns.glyph", "name": "types.User.email" }),
        );
        assert!(is_error, "answered a namespaced field address: {text}");
        assert!(text.contains("`Record.field`"), "{text}");
        assert!(text.contains("namespace"), "{text}");

        // The read in that file is still a site of the field; the answer is
        // asked for from a module that can name the record.
        let value = field_answer(&mut server, "types.glyph", "User.email");
        let kinds = field_kinds(&value, "sites");
        assert!(
            kinds.contains(&("ns::greet".to_string(), "read".to_string())),
            "a read through a namespace-imported record is not a site: {kinds:?}"
        );
    }

    /// A `@redact fields: [...]` name is a site, keyed to the record it decorates.
    ///
    /// The annotation is validated against the same record body (E0219), so it
    /// is exact, and renaming the field means editing it or the redaction
    /// silently stops masking anything. Its span sits before the `type` keyword
    /// the declaration's span starts at, so the site's declaration comes from
    /// the record the relation keyed it to rather than from a containment
    /// search, which finds nothing there.
    #[test]
    fn a_redact_annotation_naming_the_field_is_a_site_on_the_record() {
        let root = tmp_root();
        write(
            &root,
            "types.glyph",
            "module types\n\
             @redact fields: [email]\n\
             pub type User = {\n  name: string,\n  email: string,\n}\n",
        );
        let mut server = Server::new(root.clone());
        let value = field_answer(&mut server, "types.glyph", "User.email");
        let kinds = field_kinds(&value, "sites");
        assert!(
            kinds.contains(&("types::User".to_string(), "redact".to_string())),
            "the redaction is not a site on the record: {kinds:?}"
        );
        // And the field's own declaration names the record too, not `null`.
        assert!(
            kinds.contains(&("types::User".to_string(), "declaration".to_string())),
            "the declaration site does not name its record: {kinds:?}"
        );
    }

    /// A range covers the field's name and nothing else, because this is what a
    /// rename writes its edits from: a span over `u.email` would rewrite the
    /// binding along with the field.
    #[test]
    fn a_field_site_covers_the_name_and_not_the_access() {
        let root = field_project();
        let mut server = Server::new(root.clone());
        let value = field_answer(&mut server, "types.glyph", "User.email");
        let root = std::fs::canonicalize(&root).unwrap();
        let covered: Vec<String> = value["sites"]
            .as_array()
            .unwrap()
            .iter()
            .map(|loc| {
                let text = std::fs::read_to_string(root.join(loc["path"].as_str().unwrap())).unwrap();
                let index = LineIndex::new(&text);
                let at = |end: &str| {
                    let p = &loc["range"][end];
                    index.offset(
                        &text,
                        p["line"].as_u64().unwrap() as u32,
                        p["character"].as_u64().unwrap() as u32,
                    )
                };
                text[at("start")..at("end")].to_string()
            })
            .collect();
        let wide: Vec<&String> = covered.iter().filter(|t| *t != "email").collect();
        assert!(wide.is_empty(), "a span wider than the name: {wide:?}");
    }

    /// A site the compiler could not join to any record is named, and it is not
    /// in `sites`.
    ///
    /// `extern_ts` is opaque to Glyph's checker, so `handle.email` resolves to
    /// no field set at all. The site may be over `User.email` and may not, and
    /// the answer has to say that rather than pick: promoting it would claim a
    /// proven edge, and dropping it would say the site does not exist.
    #[test]
    fn a_site_over_a_type_that_never_resolved_is_named_and_not_proven() {
        let root = tmp_root();
        write(
            &root,
            "types.glyph",
            "module types\npub type User = {\n  name: string,\n  email: string,\n}\n",
        );
        write(
            &root,
            "app.glyph",
            "module app\n\
             pub fn opaque() -> string {\n\
             \u{20} let handle = extern_ts(\"globalThis.user\")\n\
             \u{20} return handle.email\n}\n",
        );
        let mut server = Server::new(root.clone());
        let value = field_answer(&mut server, "types.glyph", "User.email");
        let proven = field_kinds(&value, "sites");
        assert!(
            !proven.iter().any(|(d, _)| d == "app::opaque"),
            "claimed a proven edge for a site it could not key: {proven:?}"
        );
        let unkeyed = field_kinds(&value, "unkeyed");
        assert!(
            unkeyed.iter().any(|(d, _)| d == "app::opaque"),
            "dropped the site instead of naming it: {unkeyed:?}"
        );
        let entry = &value["unkeyed"][0];
        assert_eq!(entry["indexed"], json!(false), "{entry}");
        assert!(
            entry["not_indexed"].as_str().unwrap_or_default().contains("never resolved"),
            "an unkeyed site with no reason for it: {entry}"
        );
    }

    /// The classes of site this relation does not hold are named in the answer.
    ///
    /// A record literal that constructs the record breaks when the field is
    /// renamed, and the checker gives an object literal no expected type, so no
    /// site is ever joined to a field of one. Leaving that unsaid would make a
    /// list of member accesses read as the whole impact set.
    #[test]
    fn a_field_answer_says_which_site_classes_it_does_not_hold() {
        let root = field_project();
        let mut server = Server::new(root.clone());
        let value = field_answer(&mut server, "types.glyph", "User.email");
        let classes: Vec<String> = value["not_indexed"]
            .as_array()
            .unwrap_or_else(|| panic!("no `not_indexed` in {value}"))
            .iter()
            .map(|c| c.as_str().unwrap_or_default().to_string())
            .collect();
        assert!(
            classes.iter().any(|c| c.contains("record literal")),
            "the construction class is unstated: {classes:?}"
        );
        assert!(
            classes.iter().any(|c| c.contains("object pattern")),
            "the destructure class is unstated: {classes:?}"
        );
    }

    /// A field the record does not declare is refused, with the record's own
    /// fields listed. An empty site list would read as a field nothing uses.
    #[test]
    fn a_field_the_record_does_not_declare_is_refused() {
        let root = field_project();
        let mut server = Server::new(root.clone());
        let (text, is_error) = call_raw(
            &mut server,
            "glyph_references",
            json!({ "path": "types.glyph", "name": "User.emial" }),
        );
        assert!(is_error, "answered about a field the record has not got: {text}");
        assert!(text.contains("has no field `emial`"), "{text}");
        assert!(text.contains("name, email"), "{text}");
    }

    /// A record reached through a cross-module alias keys to the record the
    /// chain ends at.
    ///
    /// `view::Row` is `store::Sheet`, which declares the field. Keying a read
    /// through `Row` under `view::Row.header` would put it in the impact set of
    /// a rename that cannot reach it, and leave it out of the one that can.
    #[test]
    fn a_field_reached_through_an_alias_keys_to_the_record_that_declares_it() {
        let root = tmp_root();
        write(
            &root,
            "store.glyph",
            "module store\npub type Sheet = {\n  header: string,\n}\n",
        );
        write(
            &root,
            "view.glyph",
            "module view\nimport store { Sheet }\npub type Row = Sheet\n",
        );
        write(
            &root,
            "app.glyph",
            "module app\n\
             import view { Row }\n\
             pub fn head(r: Row) -> string {\n  return r.header\n}\n",
        );
        let mut server = Server::new(root.clone());
        let value = field_answer(&mut server, "store.glyph", "Sheet.header");
        let kinds = field_kinds(&value, "sites");
        assert_eq!(value["entity"], json!("store::Sheet.header"), "{value}");
        assert!(
            kinds.contains(&("app::head".to_string(), "read".to_string())),
            "the read through the alias is not keyed to the declaring record: {kinds:?}"
        );

        // The alias itself declares no field, so it has none to address.
        let (text, is_error) = call_raw(
            &mut server,
            "glyph_references",
            json!({ "path": "view.glyph", "name": "Row.header" }),
        );
        assert!(is_error, "answered about a field an alias does not declare: {text}");
        assert!(text.contains("declares no fields"), "{text}");
    }

    /// The record can be addressed the way the querying file names it, so a
    /// consumer that imported it asks about the same entity as the module that
    /// declares it.
    #[test]
    fn an_imported_record_addresses_the_same_field() {
        let root = field_project();
        let mut server = Server::new(root.clone());
        let from_decl = field_answer(&mut server, "types.glyph", "User.email");
        let from_use = field_answer(&mut server, "app.glyph", "User.email");
        assert_eq!(from_decl["entity"], from_use["entity"], "{from_use}");
        assert_eq!(from_decl["sites"], from_use["sites"], "{from_use}");
    }

    // ---- glyph_variants: the match-coverage relation, one type at a time ----
    //
    // An agent about to add a variant to a union needs the sites that will
    // have to change, and it needs them as something it can go to after the
    // lines around them have moved. So the answer is descriptors: the
    // declaration each site sits in, the scrutinee as written, the line, and
    // the arms with the variant each one names.

    /// A union declared in `a` and matched there over every variant.
    const COMMAND_A: &str = "module a\npub type Command =\n  | Up\n  | Down\npub fn run(c: Command) -> number {\n  return match c {\n    Up => 1,\n    Down => 0,\n  }\n}\n";
    /// The same declaration matched in another module through an import, with
    /// an `else` arm. This is the site that keeps compiling when a variant is
    /// added, which is the state worth telling a caller about.
    const COMMAND_B: &str = "module b\nimport a { Command, Up }\npub fn label(c: Command) -> string {\n  return match c {\n    Up => \"up\",\n    else => \"other\",\n  }\n}\n";
    /// `COMMAND_A` with one unrelated declaration inserted above `run`, which
    /// moves the match down three lines and changes nothing else about it.
    const AUDIT_ABOVE_RUN: &str = "module a\npub type Command =\n  | Up\n  | Down\npub fn audit() -> number {\n  return 0\n}\npub fn run(c: Command) -> number {\n  return match c {\n    Up => 1,\n    Down => 0,\n  }\n}\n";
    /// A match on the prelude `Result`, which has a variant table and no
    /// declaration in any project module.
    const RESULT_MATCH: &str = "module a\npub fn f(r: Result<number, string>) -> number {\n  return match r {\n    Ok(n) => n,\n    Err(_e) => 0,\n  }\n}\n";

    /// Call `glyph_variants` and return the parsed answer. A tool error is
    /// prose rather than JSON, so the failure prints the text: parsing it
    /// first turns every unexpected error into the word `null`.
    fn variants(server: &mut Server, path: &str, name: &str) -> Value {
        let (text, is_error) = call_raw(
            server,
            "glyph_variants",
            json!({ "path": path, "name": name }),
        );
        assert!(!is_error, "{text}");
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    /// The core answer: every site over one declaration, each as a descriptor.
    #[test]
    fn the_variants_tool_lists_every_site_over_one_type() {
        let root = tmp_root();
        write(&root, "a.glyph", COMMAND_A);
        write(&root, "b.glyph", COMMAND_B);
        let mut server = Server::new(root.clone());

        let answer = variants(&mut server, "a.glyph", "Command");
        assert_eq!(answer["type"]["kind"], "declaration", "{answer}");
        assert_eq!(answer["type"]["declaration"], "a::Command", "{answer}");

        let sites = answer["sites"].as_array().unwrap();
        assert_eq!(sites.len(), 2, "{answer}");

        // Module-path order, so `a`'s site comes first.
        assert_eq!(sites[0]["declaration"], "a::run", "{answer}");
        assert_eq!(sites[0]["path"], "a.glyph", "{answer}");
        assert_eq!(sites[0]["scrutinee"], "c", "{answer}");
        assert_eq!(sites[0]["line"], 5, "{answer}");
        assert_eq!(sites[0]["state"], "exhaustive", "{answer}");
        assert_eq!(
            sites[0]["arms"],
            json!([{ "arm": 0, "variant": "Up" }, { "arm": 1, "variant": "Down" }]),
            "{answer}"
        );

        assert_eq!(sites[1]["declaration"], "b::label", "{answer}");
        assert_eq!(sites[1]["path"], "b.glyph", "{answer}");
        assert_eq!(sites[1]["state"], "has_catch_all", "{answer}");
        assert_eq!(sites[1]["arms"], json!([{ "arm": 0, "variant": "Up" }]), "{answer}");
        assert_eq!(sites[1]["catch_all"], json!([1]), "{answer}");

        // The relation is a project-wide query, so it goes through the
        // per-project database rather than re-reading the tree.
        assert_eq!(server.projects.len(), 1);
    }

    /// Adding a variant is the edit this tool exists for, and the two sites
    /// answer differently: the exhaustive one is now short a variant and the
    /// compiler says so, the catch-all one still compiles and swallows it.
    ///
    /// Also the no-stale-answers property: the union is rewritten on disk
    /// behind the server's back, with no notification and no restart.
    #[test]
    fn adding_a_variant_names_the_gap_and_leaves_the_catch_all_silent() {
        let root = tmp_root();
        write(&root, "a.glyph", COMMAND_A);
        write(&root, "b.glyph", COMMAND_B);
        let mut server = Server::new(root.clone());

        let before = variants(&mut server, "a.glyph", "Command");
        assert_eq!(before["sites"][0]["state"], "exhaustive", "{before}");

        write(&root, "a.glyph", &COMMAND_A.replace("  | Down\n", "  | Down\n  | Left\n"));

        let after = variants(&mut server, "a.glyph", "Command");
        let sites = after["sites"].as_array().unwrap();
        assert_eq!(sites.len(), 2, "{after}");
        assert_eq!(sites[0]["state"], "declined", "{after}");
        assert_eq!(sites[0]["missing"], json!(["Left"]), "{after}");
        // The dangerous one: nothing is missing here, because `else` absorbs
        // the variant that was just added.
        assert_eq!(sites[1]["state"], "has_catch_all", "{after}");
        assert!(sites[1]["missing"].is_null(), "{after}");
    }

    /// A prelude union is keyed by the stdlib module that declares it (G231),
    /// and its variants come from the same table the exhaustiveness check
    /// counts against, so the answer and the E0200 beside it are one answer.
    #[test]
    fn a_builtin_union_keys_under_its_stdlib_module_and_lists_its_variants() {
        let root = tmp_root();
        write(&root, "a.glyph", RESULT_MATCH);
        let mut server = Server::new(root.clone());

        let answer = variants(&mut server, "a.glyph", "Result");
        assert_eq!(answer["type"]["kind"], "builtin", "{answer}");
        assert_eq!(answer["type"]["name"], "Result", "{answer}");
        assert_eq!(answer["type"]["module"], "std/result", "{answer}");
        assert_eq!(
            answer["type"]["declaration"], "std/result::Result",
            "{answer}"
        );
        assert_eq!(
            answer["type"]["variants"],
            json!([
                { "name": "Ok", "payload": "T", "payload_absent": null, "construct": "Ok(T)", "construct_absent": null },
                { "name": "Err", "payload": "E", "payload_absent": null, "construct": "Err(E)", "construct_absent": null },
            ]),
            "{answer}"
        );
        assert!(answer["type"]["variants_unavailable"].is_null(), "{answer}");

        let sites = answer["sites"].as_array().unwrap();
        assert_eq!(sites.len(), 1, "{answer}");
        assert_eq!(sites[0]["declaration"], "a::f", "{answer}");
        assert_eq!(sites[0]["scrutinee"], "r", "{answer}");
        assert_eq!(
            sites[0]["arms"],
            json!([{ "arm": 0, "variant": "Ok" }, { "arm": 1, "variant": "Err" }]),
            "{answer}"
        );
    }

    /// A payload union's variants are not this type's variants.
    ///
    /// `Ok(Some(n))` names `Ok` of the scrutinee and `Some` of a different
    /// declaration one level down. Reporting both in `arms` would tell a
    /// caller that `Result` has a variant called `Some`. The unions
    /// underneath are named instead, because the state covers them: a site
    /// can read short of exhaustive with nothing missing at depth 0.
    #[test]
    fn a_payload_unions_variants_are_not_reported_as_this_types_arms() {
        let root = tmp_root();
        write(
            &root,
            "a.glyph",
            "module a\npub fn f(r: Result<Option<number>, string>) -> number {\n  return match r {\n    Ok(Some(n)) => n,\n    Ok(None) => 0,\n    Err(_e) => 1,\n  }\n}\n",
        );
        let mut server = Server::new(root.clone());

        let answer = variants(&mut server, "a.glyph", "Result");
        let sites = answer["sites"].as_array().unwrap();
        assert_eq!(sites.len(), 1, "{answer}");
        assert_eq!(
            sites[0]["arms"],
            json!([
                { "arm": 0, "variant": "Ok" },
                { "arm": 1, "variant": "Ok" },
                { "arm": 2, "variant": "Err" },
            ]),
            "{answer}"
        );
        assert_eq!(sites[0]["payload_unions"], json!(["Option"]), "{answer}");

        // And asking about the payload union finds the same site, which is
        // the half that matters: adding a variant to `Option` breaks this
        // match, and `sites_over` cannot reach it because the relation files
        // the site under `Result`. Named, not left out.
        let option = variants(&mut server, "a.glyph", "Option");
        assert_eq!(option["type"]["kind"], "builtin", "{option}");
        assert_eq!(option["sites"], json!([]), "{option}");
        let nested = option["nested"].as_array().unwrap();
        assert_eq!(nested.len(), 1, "{option}");
        assert_eq!(nested[0]["declaration"], "a::f", "{option}");
        assert_eq!(nested[0]["scrutinee"], "r", "{option}");
        // What the site itself matches on, so the entry cannot be misread as a
        // site over `Option`.
        assert_eq!(nested[0]["type"]["name"], "Result", "{option}");
        assert_eq!(
            nested[0]["arms"],
            json!([
                { "arm": 0, "depth": 1, "variant": "Some" },
                { "arm": 1, "depth": 1, "variant": "None" },
            ]),
            "{option}"
        );
    }

    /// The same story for two declarations of this project, and with a gap:
    /// `A(X)` names `X` of `Inner` one level down and leaves `Y` unmentioned,
    /// which is the E0200 the checker reports against `Inner` inside a site
    /// filed under `Outer`.
    #[test]
    fn a_payload_gap_is_reported_against_the_union_that_is_short_a_variant() {
        let root = tmp_root();
        write(
            &root,
            "a.glyph",
            "module a\npub type Inner =\n  | X\n  | Y\npub type Outer =\n  | A(Inner)\n  | B\npub fn f(o: Outer) -> number {\n  return match o {\n    A(X) => 1,\n    B => 2,\n  }\n}\n",
        );
        let mut server = Server::new(root.clone());

        let outer = variants(&mut server, "a.glyph", "Outer");
        let sites = outer["sites"].as_array().unwrap();
        assert_eq!(sites.len(), 1, "{outer}");
        assert_eq!(
            sites[0]["arms"],
            json!([{ "arm": 0, "variant": "A" }, { "arm": 1, "variant": "B" }]),
            "{outer}"
        );
        // The union underneath is named, so the state is followable.
        assert_eq!(sites[0]["payload_unions"], json!(["Inner"]), "{outer}");

        let inner = variants(&mut server, "a.glyph", "Inner");
        assert_eq!(inner["type"]["declaration"], "a::Inner", "{inner}");
        assert_eq!(inner["sites"], json!([]), "{inner}");
        let nested = inner["nested"].as_array().unwrap();
        assert_eq!(nested.len(), 1, "{inner}");
        assert_eq!(nested[0]["type"]["declaration"], "a::Outer", "{inner}");
        assert_eq!(
            nested[0]["arms"],
            json!([{ "arm": 0, "depth": 1, "variant": "X" }]),
            "{inner}"
        );
        assert_eq!(nested[0]["missing"], json!(["Y"]), "{inner}");
    }

    /// A site whose type end this project cannot key is named, not counted,
    /// and not dropped.
    ///
    /// The file's own `module` line disagrees with where the file sits, so the
    /// declaration the typechecker names is under a module the project has
    /// never heard of. Asked the sensible way, by the name the file declares,
    /// the tool reports the declaration it *can* key with no sites, and names
    /// the site it cannot join to it. Answering `[]` alone would assert that
    /// no match site is over this type, which is false.
    #[test]
    fn a_site_the_project_cannot_key_is_named_rather_than_absent() {
        let root = tmp_root();
        write(&root, "models.glyph", &COMMAND_A.replace("module a", "module app/models"));
        let mut server = Server::new(root.clone());

        let answer = variants(&mut server, "models.glyph", "Command");
        assert_eq!(answer["sites"], json!([]), "{answer}");

        let unkeyed = answer["unkeyed"].as_array().unwrap();
        assert_eq!(unkeyed.len(), 1, "{answer}");
        assert_eq!(unkeyed[0]["type"]["kind"], "unkeyed", "{answer}");
        assert_eq!(unkeyed[0]["type"]["module"], "app/models", "{answer}");
        assert!(unkeyed[0]["type"]["declaration"].is_null(), "{answer}");
        // The whole descriptor, not a count.
        assert_eq!(unkeyed[0]["declaration"], "models::run", "{answer}");
        assert_eq!(unkeyed[0]["scrutinee"], "c", "{answer}");
        assert_eq!(unkeyed[0]["line"], 5, "{answer}");
        assert_eq!(unkeyed[0]["state"], "exhaustive", "{answer}");
        assert_eq!(
            unkeyed[0]["arms"],
            json!([{ "arm": 0, "variant": "Up" }, { "arm": 1, "variant": "Down" }]),
            "{answer}"
        );
    }

    /// A site the project cannot key is still not absent when it reaches the
    /// mismatched type through a payload rather than as its own scrutinee.
    ///
    /// `a_site_the_project_cannot_key_is_named_rather_than_absent` covers the
    /// direct case; this is the same module-line/path mismatch (G172) with a
    /// payload site layered on top, which is exactly the shape
    /// `glyph_variants` silently dropped: neither a `sites` entry (the site's
    /// own scrutinee is `Result`, not `Command`), nor an `unkeyed` entry
    /// (`unkeyed` is keyed off the site's own scrutinee type, which is a
    /// `Builtin`, not an `Unkeyed` namesake), nor a `nested` entry (`edge_is`
    /// compares the mention's module string, taken from the file's own
    /// `module` line, against the declaration's *path-derived* module, and a
    /// mismatched file never has those agree). An agent asking "which sites
    /// change if I add a variant to `Command`" would miss this one, which is
    /// the one case where the compiler itself already flags the omission as
    /// E0200.
    #[test]
    fn a_payload_site_the_project_cannot_key_is_named_rather_than_absent() {
        let root = tmp_root();
        write(
            &root,
            "models.glyph",
            "module app/models\npub type Command =\n  | Up\n  | Down\npub fn run(c: Command) -> number {\n  return match c {\n    Up => 1,\n    Down => 0,\n  }\n}\npub fn from_result(r: Result<Command, string>) -> string {\n  return match r {\n    Ok(Up) => \"ok-up\",\n    Err(e) => e,\n  }\n}\n",
        );
        let mut server = Server::new(root.clone());

        let answer = variants(&mut server, "models.glyph", "Command");
        assert_eq!(answer["sites"], json!([]), "{answer}");

        // The direct site still reports under `unkeyed`, same as the sibling
        // test with no payload involved.
        let unkeyed = answer["unkeyed"].as_array().unwrap();
        assert_eq!(unkeyed.len(), 1, "{answer}");
        assert_eq!(unkeyed[0]["declaration"], "models::run", "{answer}");

        // The payload site must show up somewhere rather than vanish. It
        // reaches `Command` one level into `Result`, so `nested` is where the
        // clean-module sibling test (`a_payload_gap_is_reported_against_the_
        // union_that_is_short_a_variant`) puts the same shape of site.
        let nested = answer["nested"]
            .as_array()
            .unwrap_or_else(|| panic!("from_result must appear somewhere, not be absent: {answer}"));
        assert_eq!(nested.len(), 1, "{answer}");
        assert_eq!(nested[0]["declaration"], "models::from_result", "{answer}");
        assert_eq!(nested[0]["type"]["kind"], "builtin", "{answer}");
        assert_eq!(nested[0]["type"]["name"], "Result", "{answer}");
        assert_eq!(
            nested[0]["arms"],
            json!([{ "arm": 0, "depth": 1, "variant": "Up" }]),
            "{answer}"
        );
        // The genuine E0200 gap: `Down` never appears under the payload.
        assert_eq!(nested[0]["missing"], json!(["Down"]), "{answer}");
    }

    /// A display name is not an address. Asked from a file that names neither
    /// of two same-named declarations, the tool says so instead of picking.
    #[test]
    fn a_name_two_modules_declare_is_an_error_rather_than_a_pick() {
        let root = tmp_root();
        write(&root, "a.glyph", COMMAND_A);
        write(&root, "c.glyph", &COMMAND_A.replace("module a", "module c"));
        write(&root, "z.glyph", "module z\npub fn zed() -> number {\n  return 1\n}\n");
        let mut server = Server::new(root.clone());

        let (message, is_error) = call_raw(
            &mut server,
            "glyph_variants",
            json!({ "path": "z.glyph", "name": "Command" }),
        );
        assert!(is_error, "an ambiguous name answered: {message}");
        assert!(
            message.contains("a::Command") && message.contains("c::Command"),
            "the error must name both declarations: {message}"
        );

        // And from a file that does name one, the same question answers.
        let answer = variants(&mut server, "a.glyph", "Command");
        assert_eq!(answer["type"]["declaration"], "a::Command", "{answer}");
        assert_eq!(answer["sites"].as_array().unwrap().len(), 1, "{answer}");
    }

    /// The relation is keyed by declaration, and a function has a key too, so
    /// asking about one would answer `sites: []` and read as "nothing matches
    /// on this type". The kind is in the file's own table; the answer is an
    /// error that says what the name is.
    #[test]
    fn a_name_that_does_not_name_a_type_is_refused() {
        let root = tmp_root();
        write(&root, "a.glyph", COMMAND_A);
        let mut server = Server::new(root.clone());

        let (message, is_error) = call_raw(
            &mut server,
            "glyph_variants",
            json!({ "path": "a.glyph", "name": "run" }),
        );
        assert!(is_error, "a function answered: {message}");
        assert!(message.contains("run"), "{message}");

        // A variant is not its union, and the union is one hop away.
        let (message, is_error) = call_raw(
            &mut server,
            "glyph_variants",
            json!({ "path": "a.glyph", "name": "Up" }),
        );
        assert!(is_error, "a variant answered: {message}");
        assert!(
            message.contains("Up") && message.contains("Command"),
            "the error must point at the union: {message}"
        );
    }

    /// Zero sites is a real answer, and it still has to say which type it is
    /// about.
    #[test]
    fn a_type_nothing_matches_on_answers_no_sites() {
        let root = tmp_root();
        write(
            &root,
            "a.glyph",
            "module a\npub type Command =\n  | Up\n  | Down\npub fn run(c: Command) -> Command {\n  return c\n}\n",
        );
        let mut server = Server::new(root.clone());

        let answer = variants(&mut server, "a.glyph", "Command");
        assert_eq!(answer["type"]["declaration"], "a::Command", "{answer}");
        assert_eq!(answer["sites"], json!([]), "{answer}");
        assert!(answer["unkeyed"].is_null(), "{answer}");
    }

    /// A name the module does not hold is not-found, listing what it does
    /// hold. `[]` would read as "that type has no match site".
    #[test]
    fn a_name_nothing_declares_is_not_found() {
        let root = tmp_root();
        write(&root, "a.glyph", COMMAND_A);
        let mut server = Server::new(root.clone());

        let (message, is_error) = call_raw(
            &mut server,
            "glyph_variants",
            json!({ "path": "a.glyph", "name": "Kommand" }),
        );
        assert!(is_error, "a name nothing declares answered: {message}");
        assert!(message.contains("Kommand") && message.contains("Command"), "{message}");
    }

    /// Two properties in one: a repeat call with nothing changed executes no
    /// salsa query, and an edit still gets through. The second half is also
    /// what the descriptor is for: the match moves down three lines and the
    /// declaration it sits in is still `a::run`.
    #[test]
    fn a_repeat_variants_call_executes_no_queries() {
        let root = tmp_root();
        write(&root, "a.glyph", COMMAND_A);
        write(&root, "b.glyph", COMMAND_B);
        let (mut server, log) = recording_server(&root);

        let first = variants(&mut server, "a.glyph", "Command");
        let cold: Vec<String> = std::mem::take(&mut log.lock().unwrap());
        assert_eq!(first["sites"].as_array().unwrap().len(), 2, "{first}");
        assert!(
            cold.iter().any(|k| k.starts_with("project_match_coverage")),
            "the cold call must run the fold: {cold:?}"
        );

        let second = variants(&mut server, "a.glyph", "Command");
        let warm: Vec<String> = std::mem::take(&mut log.lock().unwrap());
        assert_eq!(second, first);
        assert!(
            warm.is_empty(),
            "an unchanged repeat call executed queries: {warm:?}"
        );

        write(&root, "a.glyph", AUDIT_ABOVE_RUN);
        let third = variants(&mut server, "a.glyph", "Command");
        let after: Vec<String> = std::mem::take(&mut log.lock().unwrap());
        assert_eq!(third["sites"][0]["declaration"], "a::run", "{third}");
        assert_eq!(third["sites"][0]["line"], 8, "{third}");
        assert_eq!(
            after.iter().filter(|k| k.starts_with("parse_module")).count(),
            1,
            "only the edited file should re-parse: {after:?}"
        );
    }

    /// Module paths are counted per project (D41), and each project's keys
    /// come from its own interner, so one project's answer must hold none of
    /// the other's sites.
    #[test]
    fn each_projects_variants_answer_holds_only_its_own_sites() {
        let root = tmp_root();
        for project in ["one", "two"] {
            let dir = root.join(project);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("package.json"), r#"{"name":"p","glyph":{}}"#).unwrap();
            write(&dir, "a.glyph", COMMAND_A);
            write(&dir, "b.glyph", COMMAND_B);
        }
        let mut server = Server::new(root.clone());

        let one = variants(&mut server, "one/a.glyph", "Command");
        let one_paths: Vec<&str> = one["sites"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["path"].as_str().unwrap())
            .collect();
        assert_eq!(one_paths, ["one/a.glyph", "one/b.glyph"], "{one}");

        let two = variants(&mut server, "two/a.glyph", "Command");
        let two_paths: Vec<&str> = two["sites"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["path"].as_str().unwrap())
            .collect();
        assert_eq!(two_paths, ["two/a.glyph", "two/b.glyph"], "{two}");
        assert_eq!(server.projects.len(), 2);
    }

    /// The description is what a consumer reads before it acts on a state, so
    /// it has to say what each state means, and in particular that a
    /// catch-all site keeps compiling and takes the new variant silently.
    #[test]
    fn the_variants_tool_says_what_its_states_mean() {
        let mut server = Server::new(tmp_root());
        let list = handle(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            &mut server,
        )
        .unwrap();
        let spec = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "glyph_variants")
            .expect("missing glyph_variants")
            .clone();

        assert_eq!(
            spec["inputSchema"]["required"],
            json!(["path", "name"]),
            "{spec}"
        );
        let described = spec["description"].as_str().unwrap();
        for state in [
            "exhaustive",
            "has_catch_all",
            "declined",
            "scrutinee_unresolved",
        ] {
            assert!(described.contains(state), "`{state}` is undescribed: {described}");
        }
        for phrase in ["catch-all", "silently", "compil"] {
            assert!(
                described.contains(phrase),
                "the description must say why a catch-all is the dangerous state: {described}"
            );
        }
        // The two lists that are not `sites` exist because an answer must not
        // report a site absent, so the description has to say what is in them.
        for phrase in ["nested", "unkeyed"] {
            assert!(
                described.contains(phrase),
                "the description must say what `{phrase}` holds: {described}"
            );
        }
    }

    // ---- glyph_variants as a change, not a lookup ----
    //
    // The lookup form answers what is there. An agent adding `Pending` to
    // `PaymentResult` is asking what its edit does, and three things the
    // compiler already knows only reach it once the proposed name is in the
    // request: whether that name already exists, which sites the new variant
    // reaches, and what each of them then does.

    /// A union with three variants where one site is short of the third, so
    /// the checker declines the site over a gap rather than over an arm.
    const COMMAND_SHORT: &str = "module a\npub type Command =\n  | Up\n  | Down\n  | Left\npub fn run(c: Command) -> number {\n  return match c {\n    Up => 1,\n    Down => 0,\n  }\n}\n";
    /// The same union with an `is` guard that names no variant of it. The
    /// checker reads nothing from that arm, so the site's mentions are not a
    /// complete accounting of what it handles.
    const COMMAND_IS_GUARD: &str = "module a\npub type Command =\n  | Up\n  | Down\npub fn run(c: Command) -> number {\n  return match c {\n    is string => 0,\n    Up => 1,\n    Down => 2,\n  }\n}\n";

    /// Call `glyph_variants` with a proposed variant. A tool error is prose,
    /// so an unexpected refusal prints its text rather than the word `null`.
    fn proposing(server: &mut Server, path: &str, name: &str, proposed: &str) -> Value {
        let (text, is_error) = call_raw(
            server,
            "glyph_variants",
            json!({ "path": path, "name": name, "proposed_variant": proposed }),
        );
        assert!(!is_error, "{text}");
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    /// The same call where the refusal is the answer under test.
    fn proposing_refused(server: &mut Server, path: &str, name: &str, proposed: &str) -> String {
        let (text, is_error) = call_raw(
            server,
            "glyph_variants",
            json!({ "path": path, "name": name, "proposed_variant": proposed }),
        );
        assert!(is_error, "the call answered instead of refusing: {text}");
        text
    }

    /// G187, G188: the answer states what happens to each site, rather than a
    /// state the caller has to map to a consequence out of knowledge it does
    /// not have.
    #[test]
    fn a_proposed_variant_answers_a_consequence_per_site() {
        let root = tmp_root();
        write(&root, "a.glyph", COMMAND_A);
        write(&root, "b.glyph", COMMAND_B);
        let mut server = Server::new(root.clone());

        let answer = proposing(&mut server, "a.glyph", "Command", "Left");
        assert_eq!(answer["proposed_variant"], "Left", "{answer}");

        let sites = answer["sites"].as_array().unwrap();
        assert_eq!(sites.len(), 2, "{answer}");
        assert_eq!(sites[0]["declaration"], "a::run", "{answer}");
        assert_eq!(sites[0]["consequence"], "WILL_FAIL", "{answer}");
        assert_eq!(sites[1]["declaration"], "b::label", "{answer}");
        assert_eq!(sites[1]["consequence"], "ABSORBS", "{answer}");

        // The state stays beside it. The consequence is the added half, not a
        // rename of what was already there.
        assert_eq!(sites[0]["state"], "exhaustive", "{answer}");
        assert_eq!(sites[1]["state"], "has_catch_all", "{answer}");
    }

    /// G188: the union's own variants, so a caller can render what it is
    /// changing without asking a second time.
    #[test]
    fn the_answer_lists_the_unions_own_variants() {
        let root = tmp_root();
        write(&root, "a.glyph", COMMAND_A);
        let mut server = Server::new(root.clone());

        let answer = variants(&mut server, "a.glyph", "Command");
        assert_eq!(variant_names(&answer["type"]), ["Up", "Down"], "{answer}");
        assert!(answer["type"]["variants_unavailable"].is_null(), "{answer}");
    }

    /// G187: the name reaches the tool now, so the collision is checkable.
    /// A name the union already has is not a change, and the lookup form
    /// could never have caught it.
    #[test]
    fn a_proposed_variant_that_already_exists_is_refused() {
        let root = tmp_root();
        write(&root, "a.glyph", COMMAND_A);
        let mut server = Server::new(root.clone());

        let message = proposing_refused(&mut server, "a.glyph", "Command", "Up");
        assert!(message.contains("Up"), "{message}");
        assert!(
            message.contains("Down"),
            "the existing variants must be named: {message}"
        );
        assert!(message.contains("a::Command"), "{message}");
    }

    /// The consequence comes off the site's own edges, not off its summary
    /// state. A site already short a variant is `declined`, and adding
    /// another one still leaves it failing to compile, which is a decided
    /// answer rather than an undetermined one.
    #[test]
    fn a_site_declined_over_a_gap_still_fails() {
        let root = tmp_root();
        write(&root, "a.glyph", COMMAND_SHORT);
        let mut server = Server::new(root.clone());

        let answer = proposing(&mut server, "a.glyph", "Command", "Right");
        let sites = answer["sites"].as_array().unwrap();
        assert_eq!(sites.len(), 1, "{answer}");
        assert_eq!(sites[0]["state"], "declined", "{answer}");
        assert_eq!(sites[0]["missing"], json!(["Left"]), "{answer}");
        assert_eq!(sites[0]["consequence"], "WILL_FAIL", "{answer}");
    }

    /// A site with an arm the checker read nothing from is decided, and it was
    /// answered `UNDETERMINED` until this was run against the compiler.
    ///
    /// The old rule said an unread arm may or may not take the new variant.
    /// It cannot. `check_patterns_exhaustive` neither inserts a declined arm
    /// into `covered` nor lets it set `has_catch_all`, so a variant no arm
    /// mentions is missing whatever else the site does. Adding `Left` to this
    /// exact fixture and running `glyph check --no-tsc` reports
    /// `[E0200] non-exhaustive match on `Command`: missing variants `Left``,
    /// and the same holds for the other two declining shapes: a value-testing
    /// payload (`Text({ text: "yes" })`) and a record destructure over a union
    /// scrutinee.
    ///
    /// `UNDETERMINED` is not the comfortable answer for anything awkward. A
    /// site that could be decided and comes back undetermined teaches a caller
    /// to read the word as "probably safe", which is the inversion of what it
    /// means.
    #[test]
    fn a_site_with_an_unread_arm_is_still_decided() {
        let root = tmp_root();
        write(&root, "a.glyph", COMMAND_IS_GUARD);
        let mut server = Server::new(root.clone());

        let answer = proposing(&mut server, "a.glyph", "Command", "Left");
        let sites = answer["sites"].as_array().unwrap();
        assert_eq!(sites.len(), 1, "{answer}");
        assert_eq!(sites[0]["state"], "declined", "{answer}");
        assert_eq!(sites[0]["declined"][0]["variant"], Value::Null, "{answer}");
        assert_eq!(sites[0]["consequence"], "WILL_FAIL", "{answer}");
    }

    /// The one thing a declined arm can still change, and the boundary the
    /// verdict rests on: a catch-all decides the site whatever else it holds.
    #[test]
    fn a_declined_arm_beside_a_catch_all_still_absorbs() {
        let root = tmp_root();
        write(
            &root,
            "a.glyph",
            "module a\npub type Command =\n  | Up\n  | Down\npub fn run(c: Command) -> number {\n  return match c {\n    is string => 0,\n    Up => 1,\n    else => 2,\n  }\n}\n",
        );
        let mut server = Server::new(root.clone());

        let answer = proposing(&mut server, "a.glyph", "Command", "Left");
        let sites = answer["sites"].as_array().unwrap();
        assert_eq!(sites.len(), 1, "{answer}");
        assert_eq!(sites[0]["consequence"], "ABSORBS", "{answer}");
    }

    /// A site the project cannot key is NOT_INDEXED. The compiler never
    /// joined it to this type, so it has no consequence to state, and
    /// leaving it out would say no such site exists.
    #[test]
    fn an_unkeyable_site_is_not_indexed() {
        let root = tmp_root();
        write(
            &root,
            "models.glyph",
            &COMMAND_A.replace("module a", "module app/models"),
        );
        let mut server = Server::new(root.clone());

        let answer = proposing(&mut server, "models.glyph", "Command", "Left");
        assert_eq!(answer["sites"], json!([]), "{answer}");
        let unkeyed = answer["unkeyed"].as_array().unwrap();
        assert_eq!(unkeyed.len(), 1, "{answer}");
        assert_eq!(unkeyed[0]["consequence"], "NOT_INDEXED", "{answer}");
    }

    /// A payload site breaks the same way a direct one does, so it carries
    /// the same consequence.
    #[test]
    fn a_nested_site_carries_a_consequence_too() {
        let root = tmp_root();
        write(
            &root,
            "a.glyph",
            "module a\npub type Inner =\n  | X\n  | Y\npub type Outer =\n  | A(Inner)\n  | B\npub fn f(o: Outer) -> number {\n  return match o {\n    A(X) => 1,\n    A(Y) => 3,\n    B => 2,\n  }\n}\n",
        );
        let mut server = Server::new(root.clone());

        let answer = proposing(&mut server, "a.glyph", "Inner", "Z");
        assert_eq!(variant_names(&answer["type"]), ["X", "Y"], "{answer}");
        let nested = answer["nested"].as_array().unwrap();
        assert_eq!(nested.len(), 1, "{answer}");
        assert_eq!(nested[0]["declaration"], "a::f", "{answer}");
        assert_eq!(nested[0]["consequence"], "WILL_FAIL", "{answer}");
    }

    // ---- the summary: the arithmetic, and what it could not count ----

    /// G198: the answer takes a position on its own totals.
    ///
    /// It used to hand back a list and stop, so the three lines a reader
    /// wants were arithmetic the caller did outside the compiler. Two callers
    /// could tally one reply differently and neither was wrong.
    ///
    /// The figures are checked against the list in the same answer, because
    /// that is the property: a summary that could disagree with the sites
    /// beside it is a second opinion rather than a total.
    #[test]
    fn the_answer_carries_the_arithmetic_over_its_own_site_list() {
        let root = tmp_root();
        write(&root, "a.glyph", COMMAND_A);
        write(&root, "b.glyph", COMMAND_B);
        let mut server = Server::new(root.clone());

        let answer = proposing(&mut server, "a.glyph", "Command", "Left");
        let summary = &answer["summary"];
        assert_eq!(summary["sites"], 2, "{answer}");
        assert_eq!(summary["files"], 2, "{answer}");
        assert_eq!(
            summary["consequences"],
            json!({ "WILL_FAIL": 1, "ABSORBS": 1, "UNDETERMINED": 0 }),
            "{answer}"
        );
        // Nothing was left out here, and the answer says that rather than
        // leaving the field off: an absent list spells "nothing was excluded"
        // and "exclusions were never worked out" the same way.
        assert_eq!(summary["not_counted"], json!([]), "{answer}");
        assert_eq!(
            summary["lines"],
            json!([
                "2 match sites across 2 files",
                "1 will fail compilation",
                "1 contains a catch-all and will silently absorb it",
            ]),
            "{answer}"
        );

        // Without a proposed variant there is no consequence to count, so the
        // breakdown is over what the sites are today.
        let lookup = variants(&mut server, "a.glyph", "Command");
        assert!(lookup["summary"]["consequences"].is_null(), "{lookup}");
        assert_eq!(
            lookup["summary"]["states"],
            json!({
                "exhaustive": 1,
                "has_catch_all": 1,
                "declined": 0,
                "scrutinee_unresolved": 0,
            }),
            "{lookup}"
        );
        assert_eq!(
            lookup["summary"]["lines"],
            json!([
                "2 match sites across 2 files",
                "1 names every variant",
                "1 contains a catch-all",
            ]),
            "{lookup}"
        );
    }

    /// The counts line up as a column, which is only visible once one of them
    /// is wider than the others.
    #[test]
    fn the_lines_pad_their_counts_to_one_width() {
        let root = tmp_root();
        write(&root, "a.glyph", COMMAND_A);
        // Ten more exhaustive sites, so the total is two digits and the
        // catch-all count is one.
        for i in 0..10 {
            write(
                &root,
                &format!("c{i}.glyph"),
                &format!("module c{i}\nimport a {{ Command, Up, Down }}\npub fn f(c: Command) -> number {{\n  return match c {{\n    Up => 1,\n    Down => 0,\n  }}\n}}\n"),
            );
        }
        write(&root, "b.glyph", COMMAND_B);
        let mut server = Server::new(root.clone());

        let answer = proposing(&mut server, "a.glyph", "Command", "Left");
        assert_eq!(
            answer["summary"]["lines"],
            json!([
                "12 match sites across 12 files",
                "11 will fail compilation",
                " 1 contains a catch-all and will silently absorb it",
            ]),
            "{answer}"
        );
    }

    /// A total states what it could not count, in the same object.
    ///
    /// `models.glyph` declares its module as `app/models` while sitting at the
    /// root, so nothing it declares can be keyed and its match site is filed
    /// under `unkeyed`. The site total is 0 and the answer has to say a site
    /// exists outside it: a number reads as authoritative in a way a list
    /// does not, so "0 match sites" alone is the partial-list-as-complete
    /// failure in its most persuasive form.
    #[test]
    fn a_total_names_the_sites_this_project_could_not_key() {
        let root = tmp_root();
        write(
            &root,
            "models.glyph",
            "module app/models\npub type Command =\n  | Up\n  | Down\npub fn label(c: Command) -> string {\n  return match c {\n    Up => \"u\",\n    Down => \"d\",\n  }\n}\n",
        );
        let mut server = Server::new(root.clone());

        let answer = proposing(&mut server, "models.glyph", "Command", "Left");
        let summary = &answer["summary"];
        assert_eq!(summary["sites"], 0, "{answer}");
        assert_eq!(answer["unkeyed"].as_array().unwrap().len(), 1, "{answer}");

        let excluded = summary["not_counted"].as_array().unwrap();
        assert_eq!(excluded.len(), 1, "{answer}");
        assert_eq!(excluded[0]["what"], "unkeyed", "{answer}");
        assert_eq!(excluded[0]["sites"], 1, "{answer}");

        // And in the rendered lines too. A caller who prints those and acts on
        // them must not have to go looking for the caveat.
        let lines = summary["lines"].as_array().unwrap();
        assert_eq!(lines.len(), 2, "{answer}");
        assert!(
            lines[1].as_str().unwrap().contains("could not key"),
            "the exclusion is in the object and not in the lines: {answer}"
        );
    }

    /// A file the sweep could not read holds match sites this answer never
    /// saw, so the count of files it did read is not a count of the project.
    /// The site count for such a file is `null` rather than 0, which is the
    /// distinction the whole rule turns on: unknown is not zero.
    #[test]
    fn a_total_names_the_files_it_never_read() {
        let root = tmp_root();
        write(&root, "a.glyph", COMMAND_A);
        write(&root, "broken.glyph", "module broken\npub fn (\n");
        let mut server = Server::new(root.clone());

        let answer = proposing(&mut server, "a.glyph", "Command", "Left");
        assert_eq!(
            answer["unindexed"],
            json!([{
                "path": "broken.glyph",
                "why": "the file does not parse, so no match site in it was read",
            }]),
            "{answer}"
        );

        let excluded = answer["summary"]["not_counted"].as_array().unwrap();
        assert_eq!(excluded.len(), 1, "{answer}");
        assert_eq!(excluded[0]["what"], "unindexed", "{answer}");
        assert_eq!(excluded[0]["files"], 1, "{answer}");
        assert!(excluded[0]["sites"].is_null(), "unknown is not zero: {answer}");
        assert!(
            answer["summary"]["lines"]
                .as_array()
                .unwrap()
                .iter()
                .any(|l| l.as_str().unwrap().contains("never read")),
            "{answer}"
        );
    }

    /// A payload site breaks when a variant is added and is not a site over
    /// this type's own scrutinees, so it is counted on its own rather than
    /// folded into the total. Both halves are said: the count exists, and the
    /// total says it is not in it.
    #[test]
    fn a_total_counts_payload_sites_separately_and_says_so() {
        let root = tmp_root();
        write(
            &root,
            "a.glyph",
            "module a\npub type Inner =\n  | X\n  | Y\npub type Outer =\n  | A(Inner)\n  | B\npub fn f(o: Outer) -> number {\n  return match o {\n    A(X) => 1,\n    A(Y) => 3,\n    B => 2,\n  }\n}\n",
        );
        let mut server = Server::new(root.clone());

        let answer = proposing(&mut server, "a.glyph", "Inner", "Z");
        let summary = &answer["summary"];
        assert_eq!(summary["sites"], 0, "{answer}");
        assert_eq!(answer["nested"].as_array().unwrap().len(), 1, "{answer}");

        let excluded = summary["not_counted"].as_array().unwrap();
        assert_eq!(excluded.len(), 1, "{answer}");
        assert_eq!(excluded[0]["what"], "nested", "{answer}");
        assert_eq!(excluded[0]["sites"], 1, "{answer}");
        assert!(
            summary["lines"]
                .as_array()
                .unwrap()
                .iter()
                .any(|l| l.as_str().unwrap().contains("through a payload")),
            "{answer}"
        );
    }

    /// Without a proposed variant nothing changes: no consequence is stated,
    /// because with no proposed change there is no consequence to state.
    #[test]
    fn the_lookup_form_states_no_consequence() {
        let root = tmp_root();
        write(&root, "a.glyph", COMMAND_A);
        write(&root, "b.glyph", COMMAND_B);
        let mut server = Server::new(root.clone());

        let answer = variants(&mut server, "a.glyph", "Command");
        assert!(answer["proposed_variant"].is_null(), "{answer}");
        for site in answer["sites"].as_array().unwrap() {
            assert!(site["consequence"].is_null(), "{answer}");
        }
    }

    /// A union imported from a module no file of this project holds has no
    /// variant list to read here, and the answer says so instead of leaving
    /// the field out. Asked as a change it refuses, because without the
    /// variants there is no way to tell whether the proposed name already
    /// exists.
    ///
    /// The subject used to be the prelude `Result`. G231 gave that one a
    /// declaration to read, so the case moved to an end the project genuinely
    /// cannot key.
    #[test]
    fn a_union_whose_variants_cannot_be_read_says_so_and_refuses_a_proposal() {
        let root = tmp_root();
        write(
            &root,
            "a.glyph",
            "module a\nimport vendor/status { Status }\n\n\
             pub fn f(s: Status) -> number {\n  return match s {\n    else => 0,\n  }\n}\n",
        );
        let mut server = Server::new(root.clone());

        let answer = variants(&mut server, "a.glyph", "Status");
        assert_eq!(answer["type"]["kind"], "unkeyed", "{answer}");
        assert!(answer["type"]["variants"].is_null(), "{answer}");
        assert!(
            answer["type"]["variants_unavailable"].is_string(),
            "an unreadable variant list must say why: {answer}"
        );

        let message = proposing_refused(&mut server, "a.glyph", "Status", "Pending");
        assert!(message.contains("Status"), "{message}");
        assert!(
            message.contains("proposed_variant"),
            "the refusal must point back at the lookup form: {message}"
        );
    }

    /// G190: a record has no variants, so the question does not apply to it.
    /// `{"sites": []}` is the answer for a union nothing matches on, and
    /// spelling both the same way makes an empty list unreadable.
    #[test]
    fn a_record_is_refused_rather_than_answered_with_no_sites() {
        let root = tmp_root();
        write(
            &root,
            "m.glyph",
            "module m\npub type User = {\n  name: string,\n  email: string,\n}\npub fn greet(u: User) -> string {\n  return u.name\n}\n",
        );
        write(
            &root,
            "u.glyph",
            "module u\npub type Command =\n  | Up\n  | Down\npub fn keep(c: Command) -> Command {\n  return c\n}\n",
        );
        let mut server = Server::new(root.clone());

        let (message, is_error) = call_raw(
            &mut server,
            "glyph_variants",
            json!({ "path": "m.glyph", "name": "User" }),
        );
        assert!(is_error, "a record answered with a site list: {message}");
        assert!(
            message.contains("User") && message.contains("record"),
            "{message}"
        );

        // The other side of the distinction: a union nothing matches on is a
        // real answer and still answers.
        let answer = variants(&mut server, "u.glyph", "Command");
        assert_eq!(answer["sites"], json!([]), "{answer}");
        assert_eq!(variant_names(&answer["type"]), ["Up", "Down"], "{answer}");
    }


    /// A payload site whose scope has a catch-all one level down is not the
    /// same question as a direct site with no catch-all at all.
    ///
    /// `A(rest)` absorbs whatever `A(X)` did not name, so adding `Z` to
    /// `Inner` may leave this site compiling. The relation records that
    /// catch-all with a depth and not with the union it belongs to, so it
    /// could equally sit in a sibling payload, and the answer says it does not
    /// know rather than picking. The site's own state is `exhaustive`, which
    /// is exactly what a rule reading the summary state would report
    /// `WILL_FAIL` from.
    #[test]
    fn a_payload_catch_all_leaves_a_nested_site_undetermined() {
        let root = tmp_root();
        write(
            &root,
            "a.glyph",
            "module a\npub type Inner =\n  | X\n  | Y\npub type Outer =\n  | A(Inner)\n  | B\npub fn f(o: Outer) -> number {\n  return match o {\n    A(X) => 1,\n    A(rest) => 3,\n    B => 2,\n  }\n}\n",
        );
        let mut server = Server::new(root.clone());

        let answer = proposing(&mut server, "a.glyph", "Inner", "Z");
        let nested = answer["nested"].as_array().unwrap();
        assert_eq!(nested.len(), 1, "{answer}");
        assert_eq!(nested[0]["state"], "exhaustive", "{answer}");
        assert_eq!(nested[0]["consequence"], "UNDETERMINED", "{answer}");
    }

    /// The description is the only thing a caller reads before it acts on a
    /// consequence, so every word the answer can carry has to be in it, and
    /// the optional argument has to be discoverable from the schema.
    #[test]
    fn the_variants_tool_says_what_a_proposed_variant_answers() {
        let mut server = Server::new(tmp_root());
        let list = handle(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            &mut server,
        )
        .unwrap();
        let spec = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "glyph_variants")
            .expect("missing glyph_variants")
            .clone();

        assert!(
            spec["inputSchema"]["properties"]["proposed_variant"].is_object(),
            "{spec}"
        );
        // Optional: the lookup form is still a whole question.
        assert_eq!(
            spec["inputSchema"]["required"],
            json!(["path", "name"]),
            "{spec}"
        );
        let described = spec["description"].as_str().unwrap();
        for word in ["WILL_FAIL", "ABSORBS", "UNDETERMINED", "NOT_INDEXED"] {
            assert!(described.contains(word), "`{word}` is undescribed: {described}");
        }
        assert!(described.contains("proposed_variant"), "{described}");
        // A total nobody knows the limits of is worse than no total, so the
        // text that sells the summary has to carry them. It is in the manual
        // now rather than in the description, and it still has to be somewhere.
        let manual = tool_manual()["tools"]["glyph_variants"]["answer"]
            .as_str()
            .expect("glyph_variants has a manual entry")
            .to_string();
        for word in ["summary", "not_counted", "unindexed"] {
            assert!(manual.contains(word), "`{word}` is undescribed: {manual}");
        }
    }

    /// `COMMAND_A` with one declaration that does not type-check, so a single
    /// file drives both surfaces at once: `glyph_variants` keys the match site
    /// in `run`, `glyph_diagnostics` keys the error in `handle`, and the two
    /// have to spell the module half the same way.
    const COMMAND_AND_BAD: &str = "module a\npub type Command =\n  | Up\n  | Down\npub fn run(c: Command) -> number {\n  return match c {\n    Up => 1,\n    Down => 0,\n  }\n}\npub fn handle(n: number) -> string {\n  return n\n}\n";

    /// G180: one declaration, one identity. The module half of a
    /// `module::name` identity is counted from the file's *project* root, in
    /// the layout `glyph init` writes: a `package.json` carrying
    /// `"glyph": {"src": "src"}` with the sources under `src/`.
    ///
    /// `glyph_diagnostics` used to count it from the server's own root, which
    /// is where the tool was invoked rather than anything about the
    /// declaration, so the same function was `src/a::handle` here and
    /// `a::handle` from `glyph check --json` and `glyph_variants`.
    #[test]
    fn a_declarations_module_half_is_counted_from_its_project_root() {
        let root = tmp_root();
        let src = root.join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"p","glyph":{"src":"src"}}"#,
        )
        .unwrap();
        write(&src, "a.glyph", COMMAND_AND_BAD);

        let mut server = Server::new(root.clone());
        let (diags, is_error) = call_on(
            &mut server,
            "glyph_diagnostics",
            json!({ "path": "src/a.glyph" }),
        );
        assert!(!is_error, "{diags}");
        assert_eq!(reported(&diags)[0]["entity"], "a::handle", "{diags}");

        let answer = variants(&mut server, "src/a.glyph", "Command");
        assert_eq!(answer["sites"][0]["declaration"], "a::run", "{answer}");
        // The file path stays relative to the server root; only the module
        // half of the identity is counted from the project.
        assert_eq!(answer["sites"][0]["path"], "src/a.glyph", "{answer}");
    }

    /// G180, the other half: with no project marker anywhere above it, a
    /// file's module half is counted from its own parent directory, which is
    /// the root `glyph check <file>` uses and the only one that does not move
    /// when the tool is invoked from somewhere else.
    #[test]
    fn an_unmarked_files_module_half_is_counted_from_its_own_directory() {
        let root = tmp_root();
        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        write(&sub, "a.glyph", COMMAND_AND_BAD);

        let mut server = Server::new(root.clone());
        let (diags, is_error) = call_on(
            &mut server,
            "glyph_diagnostics",
            json!({ "path": "sub/a.glyph" }),
        );
        assert!(!is_error, "{diags}");
        assert_eq!(reported(&diags)[0]["entity"], "a::handle", "{diags}");

        let answer = variants(&mut server, "sub/a.glyph", "Command");
        assert_eq!(answer["sites"][0]["declaration"], "a::run", "{answer}");
        assert_eq!(answer["sites"][0]["path"], "sub/a.glyph", "{answer}");
    }

    /// G184: absence has one spelling. A diagnostic with no enclosing
    /// declaration carries `"entity": null` rather than dropping the key, so a
    /// consumer reads the same field whichever surface produced it.
    #[test]
    fn a_diagnostic_with_no_enclosing_declaration_has_an_explicit_null_entity() {
        let root = tmp_root();
        write(&root, "broken.glyph", "module a\npub fn (\n");
        let (diags, is_error) = call(&root, "glyph_diagnostics", json!({ "path": "broken.glyph" }));
        assert!(!is_error, "{diags}");
        let entity = reported(&diags)[0]
            .get("entity")
            .unwrap_or_else(|| panic!("the `entity` key must be present: {diags}"));
        assert!(entity.is_null(), "{diags}");
    }

    // ------------------------------------------------------------------
    // glyph_impact
    // ------------------------------------------------------------------

    /// One union, four sites over it, and every verdict the match carrier can
    /// reach. Written to be read against the compiler: `sites.glyph` compiles
    /// as it stands, adding `Dash` reports E0200 at `exhaustive` and
    /// `declining` and nothing at `absorbing`, and removing `Blank` leaves
    /// `absorbing` alone.
    const IMPACT_CELLS: &str =
        "module cells\npub type Cell =\n  | Text({ text: string })\n  | Flag({ on: bool })\n  | Blank\n";
    const IMPACT_SITES: &str = "module sites\nimport cells { Cell, Text, Flag, Blank }\n\
        pub fn exhaustive(c: Cell) -> string {\n  return match c {\n    Text({ text }) => text,\n    Flag({ on }) => \"f\",\n    Blank => \"z\",\n  }\n}\n\
        pub fn absorbing(c: Cell) -> string {\n  return match c {\n    Text({ text }) => text,\n    else => \"other\",\n  }\n}\n";

    /// Call `glyph_impact` and parse. A tool error is prose, so an unexpected
    /// refusal prints its text rather than the word `null`.
    fn impact(server: &mut Server, args: Value) -> Value {
        let (text, is_error) = call_raw(server, "glyph_impact", args);
        assert!(!is_error, "{text}");
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    /// The same call where the refusal is the answer under test.
    fn impact_refused(server: &mut Server, args: Value) -> String {
        let (text, is_error) = call_raw(server, "glyph_impact", args);
        assert!(is_error, "the call answered instead of refusing: {text}");
        text
    }

    /// The impact list as `{entity: verdict}`, for an answer with one entry
    /// per declaration.
    fn verdicts(answer: &Value) -> BTreeMap<String, String> {
        answer["impact"]
            .as_array()
            .unwrap_or_else(|| panic!("no `impact` in {answer}"))
            .iter()
            .map(|e| {
                (
                    e["entity"].as_str().unwrap_or("<none>").to_string(),
                    e["verdict"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect()
    }

    fn impact_root_with(cells: &str, sites: &str) -> PathBuf {
        let root = tmp_root();
        std::fs::write(root.join("package.json"), "{\"name\":\"i\",\"glyph\":{}}").unwrap();
        write(&root, "cells.glyph", cells);
        write(&root, "sites.glyph", sites);
        root
    }

    /// The flagship shape: an entity, an edit, and a verdict per site.
    #[test]
    fn adding_a_variant_names_the_sites_that_fail_and_the_one_that_absorbs() {
        let root = impact_root_with(IMPACT_CELLS, IMPACT_SITES);
        let mut server = Server::new(root.clone());

        let answer = impact(
            &mut server,
            json!({ "entity": "cells::Cell", "change": { "kind": "add_variant", "variant": "Dash" } }),
        );
        assert_eq!(answer["entity"], "cells::Cell", "{answer}");
        assert_eq!(answer["entity_kind"], "type", "{answer}");
        assert_eq!(
            verdicts(&answer),
            BTreeMap::from([
                ("sites::exhaustive".to_string(), "WILL_FAIL".to_string()),
                ("sites::absorbing".to_string(), "ABSORBS".to_string()),
            ]),
            "{answer}"
        );
        // The relation is on every entry, not only on the envelope, so an
        // entry lifted out of the reply still says what put it there.
        for entry in answer["impact"].as_array().unwrap() {
            assert_eq!(entry["relation"], "MATCH_SITES", "{entry}");
            assert_eq!(entry["searches"], json!(["MATCH_SITES:cells::Cell"]), "{entry}");
            assert!(entry["because"].as_str().is_some_and(|w| !w.is_empty()), "{entry}");
        }
    }

    /// Coverage binds to a search and not to the answer. Two relations read
    /// different tables and fail to reach different things, so one sentence
    /// over a mixed edge list cannot be true of both halves.
    #[test]
    fn every_search_states_its_own_coverage() {
        let root = impact_root_with(IMPACT_CELLS, IMPACT_SITES);
        let mut server = Server::new(root.clone());

        let answer = impact(
            &mut server,
            json!({ "entity": "cells::Cell", "change": { "kind": "remove_variant", "variant": "Blank" } }),
        );
        let searches = answer["searches"].as_array().unwrap();
        let ids: Vec<&str> = searches.iter().filter_map(|s| s["id"].as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "CALLS:cells::Blank",
                "REFERENCES:cells::Blank",
                "MATCH_SITES:cells::Cell",
            ],
            "{answer}"
        );
        for search in searches {
            for field in ["guarantee", "unindexed", "not_indexed", "excluded"] {
                assert!(!search[field].is_null(), "`{field}` missing from {search}");
            }
        }
        // No coverage statement above the list: the answer states what it
        // reached per search and takes no position over the whole of it.
        for field in ["guarantee", "unindexed", "not_indexed", "coverage", "summary"] {
            assert!(answer.get(field).is_none(), "`{field}` is on the envelope: {answer}");
        }
    }

    /// The declaration's own name is where the edit is made, not a site the
    /// edit breaks. It is held out of the impact list and named in the search
    /// that would otherwise have carried it, because a site missing from a
    /// list means no such site exists.
    #[test]
    fn the_edit_site_is_excluded_and_named() {
        let root = impact_root_with(IMPACT_CELLS, IMPACT_SITES);
        let mut server = Server::new(root.clone());

        let answer = impact(
            &mut server,
            json!({ "entity": "sites::exhaustive", "change": { "kind": "rename" } }),
        );
        assert!(
            !verdicts(&answer).contains_key("sites::exhaustive"),
            "the declaration reports itself as broken by its own rename: {answer}"
        );
        let held: Vec<&Value> = answer["searches"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|s| s["excluded"].as_array().unwrap().iter())
            .collect();
        assert_eq!(held.len(), 1, "{answer}");
        assert!(
            held[0]["why"].as_str().unwrap_or_default().contains("where the edit is made"),
            "{}",
            held[0]
        );
    }

    /// `change_arity` splits the two occurrence relations, and the split is
    /// the answer. A site that applies the name is E0213; a site that reads it
    /// as a value is a class Glyph does not check at all.
    #[test]
    fn arity_is_proved_where_it_is_applied_and_unchecked_where_it_is_read() {
        let root = tmp_root();
        std::fs::write(root.join("package.json"), "{\"name\":\"i\",\"glyph\":{}}").unwrap();
        write(
            &root,
            "api.glyph",
            "module api\npub fn width(n: number) -> number {\n  return n * 2\n}\n\
             pub fn called() -> number {\n  return width(3)\n}\n\
             pub const sizer: fn(number) -> number = width\n",
        );
        let mut server = Server::new(root.clone());

        let answer = impact(
            &mut server,
            json!({ "entity": "api::width", "change": { "kind": "change_arity" } }),
        );
        assert_eq!(
            verdicts(&answer),
            BTreeMap::from([
                ("api::called".to_string(), "WILL_FAIL".to_string()),
                ("api::sizer".to_string(), "NOT_INDEXED".to_string()),
            ]),
            "{answer}"
        );
        let applied = answer["impact"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["entity"] == "api::called")
            .unwrap();
        assert_eq!(applied["diagnostic"], "E0213", "{applied}");
        // The class is named on the search as well as on the entry, so a
        // caller reading the coverage sees the hole without reading the list.
        let references = answer["searches"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["relation"] == "REFERENCES")
            .unwrap();
        assert!(
            !references["not_indexed"].as_array().unwrap().is_empty(),
            "{references}"
        );
    }

    /// G244: a component element is one impact site, whichever import
    /// spelling reached it and whether or not it has a closing tag, and its
    /// reason says what the checker does with an element.
    ///
    /// The closing tag is an occurrence of the name (the references relation
    /// lists it and a rename rewrites it) and not a second element, so it
    /// folds into the opening tag's site under every change kind. The reason
    /// a value read gives under `change_signature_type`, that impact does not
    /// follow a function value to its use context, is false for an
    /// element: the checker compares the element's attributes against the
    /// props record. The `Button` token in `import ui { Button }` is a third
    /// kind of site: it names the declaration without using it, and under an
    /// edit that keeps the name neither of the other two reasons is true of
    /// it. Under `change_arity` and `change_signature_type` the three reasons
    /// are three different strings. Since G250 and G251 the element and the
    /// binding are decided rather than declined: both elements write `label`
    /// against an inline props record, so each is `WILL_FAIL` under a type
    /// edit and `ABSORBS` under an arity edit, and the binding is `SAFE`.
    #[test]
    fn a_component_element_is_one_impact_site_with_its_own_reason() {
        let ui = "module ui\npub component Button(props: { label: string, }) {\n  \
                  return <button>{props.label}</button>\n}\n";
        let mains = [
            "module main\nimport ui { Button }\npub component App() {\n  \
             return <div><Button label=\"a\">one</Button><Button label=\"b\" /></div>\n}\n\
             pub fn f() {\n  let b = Button\n}\n",
            "module main\nimport ui\npub component App() {\n  \
             return <div><ui.Button label=\"a\">one</ui.Button><ui.Button label=\"b\" /></div>\n}\n\
             pub fn f() {\n  let b = ui.Button\n}\n",
            "module main\nimport ui as u\npub component App() {\n  \
             return <div><u.Button label=\"a\">one</u.Button><u.Button label=\"b\" /></div>\n}\n\
             pub fn f() {\n  let b = u.Button\n}\n",
        ];
        let mut per_spelling = Vec::new();
        for main in mains {
            let root = tmp_root();
            std::fs::write(root.join("package.json"), "{\"name\":\"i\",\"glyph\":{}}").unwrap();
            write(&root, "ui.glyph", ui);
            write(&root, "main.glyph", main);
            let mut server = Server::new(root.clone());
            let mut sites = Vec::new();
            for kind in ["rename", "remove", "change_arity", "change_signature_type"] {
                let answer = impact(
                    &mut server,
                    json!({ "entity": "ui::Button", "change": { "kind": kind } }),
                );
                let entries: Vec<&Value> = answer["impact"]
                    .as_array()
                    .unwrap_or_else(|| panic!("{answer}"))
                    .iter()
                    .filter(|e| e["entity"] != Value::Null)
                    .collect();
                let in_app: Vec<_> = entries.iter().filter(|e| e["entity"] == "main::App").collect();
                assert_eq!(in_app.len(), 2, "two elements are two sites under {kind}: {answer}");
                sites.push((kind, entries.len()));
                // The import binding is the one entry at module level, and
                // only the named spelling writes one.
                let binding: Vec<&Value> = answer["impact"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|e| e["entity"] == Value::Null)
                    .collect();
                assert_eq!(binding.len(), main.contains("{ Button }") as usize, "{answer}");
                if kind == "rename" || kind == "remove" {
                    // The name goes, and every site that spells it stops
                    // resolving, the binding included: one true reason.
                    for e in in_app.iter().copied().chain(binding.iter()) {
                        assert_eq!(e["verdict"], "WILL_FAIL", "{e}");
                    }
                    continue;
                }
                let element = in_app[0]["because"].as_str().unwrap_or_default();
                let value = entries
                    .iter()
                    .find(|e| e["entity"] == "main::f")
                    .unwrap_or_else(|| panic!("no value-read site: {answer}"))["because"]
                    .as_str()
                    .unwrap_or_default();
                assert!(element.contains("JSX element"), "{kind}: {element}");
                assert!(element.contains("props record"), "{kind}: {element}");
                assert!(!element.contains("function value"), "{kind}: {element}");
                assert!(value.contains("reads the name rather than applying it"), "{kind}: {value}");
                assert!(value.contains("function value"), "{kind}: {value}");
                assert_ne!(element, value, "{kind}");
                if let Some(b) = binding.first() {
                    let import = b["because"].as_str().unwrap_or_default();
                    assert!(import.contains("`import`"), "{kind}: {import}");
                    assert!(!import.contains("function value"), "{kind}: {import}");
                    assert!(!import.contains("JSX element"), "{kind}: {import}");
                    assert_ne!(import, value, "{kind}");
                    assert_ne!(import, element, "{kind}");
                    assert_eq!(b["verdict"], "SAFE", "{b}");
                }
                let want = if kind == "change_arity" { "ABSORBS" } else { "WILL_FAIL" };
                for e in &in_app {
                    assert_eq!(e["verdict"], want, "{kind}: {e}");
                }
            }
            per_spelling.push(sites);
        }
        assert_eq!(per_spelling[0], per_spelling[1], "named against namespace");
        assert_eq!(per_spelling[0], per_spelling[2], "named against alias");
    }

    /// A two-module React project for the element and import-binding
    /// cells: `ui` declares the components, `main` renders them through the
    /// import spelling `spelling` names.
    fn element_project(ui: &str, main_body: &str, spelling: &str, names: &str) -> PathBuf {
        let root = tmp_root();
        std::fs::write(root.join("package.json"), "{\"name\":\"i\",\"glyph\":{}}").unwrap();
        write(&root, "ui.glyph", ui);
        let (import, q) = match spelling {
            "named" => (format!("import ui {{ {names} }}"), ""),
            "namespace" => ("import ui".to_string(), "ui."),
            _ => ("import ui as u".to_string(), "u."),
        };
        let body = main_body.replace("Q.", q);
        write(&root, "main.glyph", &format!("module main\n{import}\n{body}"));
        root
    }

    /// The impact entries of one answer that sit at `line` (0-based) of
    /// `main.glyph`.
    fn entry_at(answer: &Value, line: u64) -> Value {
        answer["impact"]
            .as_array()
            .unwrap_or_else(|| panic!("no `impact` in {answer}"))
            .iter()
            .find(|e| e["path"] == "main.glyph" && e["line"] == line)
            .cloned()
            .unwrap_or_else(|| panic!("no site at line {line}: {answer}"))
    }

    /// The codes `glyph_diagnostics` reports on `file`, as `(line, code)`
    /// with the line 0-based, the way impact reports it.
    fn diagnostics_at(root: &Path, file: &str) -> Vec<(u64, String)> {
        let (value, is_error) = call(root, "glyph_diagnostics", json!({ "path": file }));
        assert!(!is_error, "{value}");
        reported(&value)
            .iter()
            .filter(|d| d["severity"] == "error")
            .map(|d| {
                (
                    d["range"]["start"]["line"].as_u64().unwrap() - 1,
                    d["code"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    }

    /// `text` with `from` replaced by `to`, refusing an edit that matched
    /// nothing, so a check made after it cannot pass on the unedited program.
    fn edited(text: &str, from: &str, to: &str) -> String {
        assert!(text.contains(from), "the edit matched nothing: {from}");
        text.replace(from, to)
    }

    const ELEMENT_UI: &str = "module ui\n\
        pub type Props = { label: string, }\n\
        pub component Inline(props: { label: string, hint?: string, }) {\n  return <b>{props.label}</b>\n}\n\
        pub component Named(props: Props) {\n  return <b>{props.label}</b>\n}\n\
        pub fn takes(props: { label: string, hint?: string, }) -> string {\n  return props.label\n}\n\
        pub fn takesn(props: Props) -> string {\n  return props.label\n}\n";

    /// G251: under `change_signature_type` an element is decided as the call
    /// it lowers to. `<Inline label="go" hint={s} />` is
    /// `__glyph_el(Inline, { label: "go", hint: s })`, one argument against
    /// one parameter, and its cell is the cell `takes({ label: "go", hint: s
    /// })` gets against the same parameter type: same verdict, same pairing,
    /// same reason for the record. Asserted against the call's own answer
    /// rather than a fixed verdict, for an inline props record and for a
    /// declared one, so the two cannot drift apart whichever way a cell
    /// changes. The element also carries each attribute against the field the
    /// checker compares it against.
    ///
    /// Then the verdict is held to the checker: with `label` retyped to
    /// `number`, the element draws E0211, which is what `WILL_FAIL` says a
    /// replacement the comparison refuses does.
    #[test]
    fn an_element_is_decided_as_the_call_it_lowers_to() {
        let main = "pub component App() {\n  let s: string = \"s\"\n  \
                    let a = takes({ label: \"go\", hint: s, })\n  \
                    let b = takesn({ label: \"go\", })\n  \
                    return <div>\n    <Inline label=\"go\" hint={s} />\n    \
                    <Named label=\"go\" />\n    <i>{a}{b}</i>\n  </div>\n}\n";
        let root = element_project(ELEMENT_UI, main, "named", "Inline, Named, takes, takesn");
        let mut server = Server::new(root.clone());
        for (component, call, element_line, call_line) in
            [("Inline", "takes", 7, 4), ("Named", "takesn", 8, 5)]
        {
            let sig = json!({ "kind": "change_signature_type" });
            let el = entry_at(
                &impact(&mut server, json!({ "entity": format!("ui::{component}"), "change": sig })),
                element_line,
            );
            let site = entry_at(
                &impact(&mut server, json!({ "entity": format!("ui::{call}"), "change": sig })),
                call_line,
            );
            assert_eq!(site["relation"], "CALLS", "{site}");
            assert_eq!(el["verdict"], site["verdict"], "{component}: {el}\n{site}");
            let (ea, ca) = (&el["arguments"][0], &site["arguments"][0]);
            assert_eq!(el["arguments"].as_array().unwrap().len(), 1, "{el}");
            for key in ["verdict", "type", "parameter", "parameter_type"] {
                assert_eq!(ea[key], ca[key], "{component} `{key}`: {ea}\n{ca}");
            }
            let rule = |v: &Value| {
                v["because"].as_str().unwrap().split_once("`: ").unwrap().1.to_string()
            };
            assert_eq!(rule(ea), rule(ca), "{component}");
            assert!(el["because"].as_str().unwrap().contains("JSX element")
                || el["verdict"] == "UNDETERMINED", "{el}");
        }

        let el = entry_at(
            &impact(
                &mut server,
                json!({ "entity": "ui::Inline", "change": { "kind": "change_signature_type" } }),
            ),
            7,
        );
        assert_eq!(el["verdict"], "WILL_FAIL", "{el}");
        assert_eq!(el["diagnostic"], Value::Null, "two codes are possible: {el}");
        assert!(el["diagnostic_absent"].as_str().unwrap().contains("E0210"), "{el}");
        let attrs: Vec<(String, String, String)> = el["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| {
                (
                    a["name"].as_str().unwrap().to_string(),
                    a["field_type"].as_str().unwrap_or("-").to_string(),
                    a["verdict"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        assert_eq!(
            attrs,
            vec![
                ("label".to_string(), "string".to_string(), "WILL_FAIL".to_string()),
                ("hint".to_string(), "string".to_string(), "WILL_FAIL".to_string()),
            ],
            "{el}"
        );

        // The checker, after the edit.
        write(&root, "ui.glyph", &edited(
            ELEMENT_UI,
            "Inline(props: { label: string,",
            "Inline(props: { label: number,",
        ));
        let after = diagnostics_at(&root, "main.glyph");
        assert!(after.contains(&(7, "E0211".to_string())), "{after:?}");
    }

    /// G268: one pairing, one verdict. A `number` against `unknown` is the
    /// same pairing as an argument to `take(x: unknown)` and as the attribute
    /// `x={n}` against `{ x: unknown }`, and it used to be `UNDETERMINED` at
    /// the first and `WILL_FAIL` at the second, because the attribute was
    /// decided by the relation and the argument by the cell table. Both go
    /// through `pairing_cell` now, and the attribute's reason carries the
    /// argument's.
    #[test]
    fn an_attribute_and_an_argument_give_one_pairing_one_verdict() {
        let ui = "module ui\n\
            pub component Box(props: { x: unknown, }) {\n  return <b>box</b>\n}\n\
            pub fn take(x: unknown) -> string {\n  return \"t\"\n}\n";
        let main = "pub component App() {\n  let n: number = 5\n  \
                    let a = take(n)\n  \
                    return <div>\n    <Box x={n} />\n    <i>{a}</i>\n  </div>\n}\n";
        let root = element_project(ui, main, "named", "Box, take");
        let mut server = Server::new(root);
        let sig = json!({ "kind": "change_signature_type" });
        let el = entry_at(&impact(&mut server, json!({ "entity": "ui::Box", "change": sig })), 6);
        let call = entry_at(&impact(&mut server, json!({ "entity": "ui::take", "change": sig })), 4);
        let attr = &el["attributes"][0];
        let arg = &call["arguments"][0];
        assert_eq!(attr["name"], "x", "{el}");
        assert_eq!(attr["verdict"], arg["verdict"], "{attr}\n{arg}");
        assert_eq!(arg["verdict"], "WILL_FAIL", "{arg}");
        let rule = arg["because"].as_str().unwrap().split_once("`: ").unwrap().1;
        assert!(attr["because"].as_str().unwrap().ends_with(rule), "{attr}\n{arg}");
        assert!(rule.contains("`unknown` accepts"), "{rule}");
    }

    /// G251: an element that spreads an object into its props is not
    /// decided, and neither is the call written with that record: the checker
    /// does not ask which props a spread supplies, and a `{ ...p }` argument
    /// has no type in the map. Held to the checker: with the props retyped,
    /// Glyph reports nothing at the element, which is what `UNDETERMINED`
    /// says (`tsc` is what refuses it, TS2769).
    #[test]
    fn an_element_with_a_spread_is_undetermined_as_its_call_is() {
        let main = "pub component App() {\n  let p = { label: \"x\", }\n  \
                    let a = takes({ ...p, })\n  \
                    return <div>\n    <Inline {...p} />\n    <i>{a}</i>\n  </div>\n}\n";
        let root = element_project(ELEMENT_UI, main, "named", "Inline, takes");
        let mut server = Server::new(root.clone());
        let sig = json!({ "kind": "change_signature_type" });
        let el = entry_at(&impact(&mut server, json!({ "entity": "ui::Inline", "change": sig })), 6);
        let site = entry_at(&impact(&mut server, json!({ "entity": "ui::takes", "change": sig })), 4);
        assert_eq!(el["verdict"], "UNDETERMINED", "{el}");
        assert_eq!(site["verdict"], "UNDETERMINED", "{site}");
        assert!(el["because"].as_str().unwrap().contains("spread"), "{el}");

        write(&root, "ui.glyph", &edited(
            ELEMENT_UI,
            "Inline(props: { label: string,",
            "Inline(props: { label: number,",
        ));
        let after = diagnostics_at(&root, "main.glyph");
        assert!(!after.iter().any(|(l, _)| *l == 6), "{after:?}");
    }

    /// G251 under `change_arity`. A component takes one props record or none
    /// and a second parameter is E0214 at its declaration, so each arity has
    /// one edit that keeps the declaration legal, and the cell says what the
    /// checker does after it:
    ///
    /// - an element of a one-parameter component that passes something (a
    ///   prop, a spread, a child) is `ABSORBS`, and one that passes nothing
    ///   (`key` is React's own) is `SAFE`: with the parameter gone the checker
    ///   compares the element against nothing;
    /// - an element of a parameterless component is `NOT_INDEXED`, since the
    ///   record the edit adds decides it: E0211 for a required prop the
    ///   element leaves out, nothing when every field is optional;
    /// - an element of a `fn` is `NOT_INDEXED`, since no bound applies.
    ///
    /// The verdicts are identical under the three import spellings, and each
    /// is held to the checker by making the edit.
    #[test]
    fn element_arity_follows_the_one_legal_edit() {
        let ui = "module ui\n\
            pub component Inline(props: { label: string, }) {\n  return <b>{props.label}</b>\n}\n\
            pub component Opt(props: { hint?: string, children?: string, }) {\n  return <b>o</b>\n}\n\
            pub component Plain() {\n  return <b>p</b>\n}\n\
            pub fn Card(props: { label: string, }) -> string {\n  return props.label\n}\n";
        let main = "pub component App() {\n  let p = { label: \"x\", }\n  let k: string = \"k\"\n  \
                    return <div>\n    <Q.Inline label=\"go\" />\n    <Q.Inline {...p} />\n    \
                    <Q.Opt />\n    <Q.Opt key={k} />\n    <Q.Opt>text</Q.Opt>\n    \
                    <Q.Plain />\n    <Q.Card label=\"c\" />\n  </div>\n}\n";
        let want: [(&str, u64, &str); 7] = [
            ("Inline", 6, "ABSORBS"),
            ("Inline", 7, "ABSORBS"),
            ("Opt", 8, "SAFE"),
            ("Opt", 9, "SAFE"),
            ("Opt", 10, "ABSORBS"),
            ("Plain", 11, "NOT_INDEXED"),
            ("Card", 12, "NOT_INDEXED"),
        ];
        let mut per_spelling = Vec::new();
        for spelling in ["named", "namespace", "aliased"] {
            let root = element_project(ui, main, spelling, "Inline, Opt, Plain, Card");
            let mut server = Server::new(root.clone());
            let mut got = Vec::new();
            for (component, line, verdict) in want {
                let e = entry_at(
                    &impact(
                        &mut server,
                        json!({ "entity": format!("ui::{component}"), "change": { "kind": "change_arity" } }),
                    ),
                    line,
                );
                assert_eq!(e["verdict"], verdict, "{spelling} {component} line {line}: {e}");
                assert_eq!(e["diagnostic"], Value::Null, "{e}");
                got.push((e["verdict"].clone(), e["because"].clone()));
            }
            per_spelling.push(got);

            // 1 to 0 on both one-parameter components: every element of
            // theirs keeps compiling.
            let both = edited(
                &edited(
                    ui,
                    "Inline(props: { label: string, }) {\n  return <b>{props.label}</b>",
                    "Inline() {\n  return <b>i</b>",
                ),
                "Opt(props: { hint?: string, children?: string, })",
                "Opt()",
            );
            write(&root, "ui.glyph", &both);
            assert_eq!(diagnostics_at(&root, "main.glyph"), vec![], "{spelling}: 1 to 0");
            // 0 to 1 on `Plain` turns on the record the edit adds.
            write(&root, "ui.glyph", &edited(ui, "Plain()", "Plain(props: { title: string, })"));
            assert_eq!(
                diagnostics_at(&root, "main.glyph"),
                vec![(11, "E0211".to_string())],
                "{spelling}: 0 to 1, a required prop"
            );
            write(&root, "ui.glyph", &edited(ui, "Plain()", "Plain(props: { title?: string, })"));
            assert_eq!(diagnostics_at(&root, "main.glyph"), vec![], "{spelling}: 0 to 1, optional");
            // 1 to 2 is E0214 at the declaration, and nothing at an element.
            write(
                &root,
                "ui.glyph",
                &edited(ui, "Opt(props: { hint?: string, children?: string, })", "Opt(props: { hint?: string, }, n: number)"),
            );
            assert_eq!(diagnostics_at(&root, "main.glyph"), vec![], "{spelling}: 1 to 2");
            assert!(
                diagnostics_at(&root, "ui.glyph").iter().any(|(_, c)| c == "E0214"),
                "{spelling}: 1 to 2 at the declaration"
            );
        }
        assert_eq!(per_spelling[0], per_spelling[1], "named against namespace");
        assert_eq!(per_spelling[0], per_spelling[2], "named against alias");
    }

    /// G250: the `import` line that names a declaration is `SAFE` under the
    /// two kinds that keep the name, for a `fn` and for a `component`, and
    /// still `WILL_FAIL` under the two that take the name away. Held to the
    /// checker by making each edit (a parameter retyped, one added, one
    /// removed) and reading the import line's diagnostics: there are none,
    /// whatever the edit breaks further down the file.
    #[test]
    fn an_import_binding_is_safe_under_an_edit_that_keeps_the_name() {
        let ui = "module ui\n\
            pub fn fmt(n: number) -> string {\n  return \"x\"\n}\n\
            pub component Button(props: { label: string, }) {\n  return <b>{props.label}</b>\n}\n";
        let main = "pub fn go() -> string {\n  return fmt(1)\n}\n\
                    pub component App() {\n  return <div><Button label=\"x\" /></div>\n}\n";
        let root = element_project(ui, main, "named", "fmt, Button");
        let mut server = Server::new(root.clone());
        for entity in ["ui::fmt", "ui::Button"] {
            for (kind, want) in [
                ("change_arity", "SAFE"),
                ("change_signature_type", "SAFE"),
                ("rename", "WILL_FAIL"),
                ("remove", "WILL_FAIL"),
            ] {
                let b = entry_at(
                    &impact(&mut server, json!({ "entity": entity, "change": { "kind": kind } })),
                    1,
                );
                assert_eq!(b["entity"], Value::Null, "{b}");
                assert_eq!(b["verdict"], want, "{entity} {kind}: {b}");
                if want == "SAFE" {
                    assert_eq!(b["diagnostic"], Value::Null, "{b}");
                    let why = b["because"].as_str().unwrap();
                    assert!(why.contains("checked against the name alone"), "{why}");
                    assert!(why.contains("`pub`"), "{why}");
                }
            }
        }
        // Each edit with the line (0-based) of `main.glyph` it breaks, if any,
        // so a check that found nothing at the import line is known to have
        // run on the edited program.
        for (from, to, breaks) in [
            ("fmt(n: number)", "fmt(n: string)", Some((3, "E0211"))),
            ("fmt(n: number)", "fmt(n: number, m: number)", Some((3, "E0213"))),
            ("fmt(n: number)", "fmt()", Some((3, "E0213"))),
            ("Button(props: { label: string, })", "Button(props: { label: number, })", Some((6, "E0211"))),
            ("Button(props: { label: string, })", "Button(props: { label: string, }, n: number)", None),
            (
                "Button(props: { label: string, }) {\n  return <b>{props.label}</b>",
                "Button() {\n  return <b>b</b>",
                None,
            ),
        ] {
            write(&root, "ui.glyph", &edited(ui, from, to));
            let after = diagnostics_at(&root, "main.glyph");
            assert!(!after.iter().any(|(l, _)| *l == 1), "{to}: {after:?}");
            match breaks {
                Some((line, code)) => {
                    assert!(after.contains(&(line, code.to_string())), "{to}: {after:?}")
                }
                None => assert_eq!(after, vec![], "{to}"),
            }
        }
    }

    /// A call is one site whichever way its import is spelled. `fmt(1)`
    /// under `import ui { fmt }`, `ui.fmt(1)` under `import ui` and
    /// `u.fmt(1)` under `import ui as u` all apply `ui::fmt`, and the checker
    /// treats them alike, so references, dependencies and impact must too:
    /// the same relation, verdict, diagnostic, reason and argument detail.
    /// The qualified spellings used to be REFERENCES and `NOT_INDEXED` with
    /// "this site reads the name rather than applying it". Held to the
    /// checker by adding a parameter: E0213 at the call under every spelling.
    #[test]
    fn a_qualified_call_is_the_same_site_as_a_bare_one() {
        let ui = "module ui\npub fn fmt(n: number) -> string {\n  return \"x\"\n}\n";
        let main = "pub fn go() -> string {\n  return Q.fmt(1)\n}\n";
        let mut per_spelling = Vec::new();
        for spelling in ["named", "namespace", "aliased"] {
            let root = element_project(ui, main, spelling, "fmt");
            let mut server = Server::new(root.clone());
            let mut got = Vec::new();
            for kind in ["change_arity", "change_signature_type"] {
                let e = entry_at(
                    &impact(&mut server, json!({ "entity": "ui::fmt", "change": { "kind": kind } })),
                    3,
                );
                assert_eq!(e["relation"], "CALLS", "{spelling} {kind}: {e}");
                assert_eq!(e["verdict"], "WILL_FAIL", "{spelling} {kind}: {e}");
                let code = if kind == "change_arity" { "E0213" } else { "E0211" };
                assert_eq!(e["diagnostic"], code, "{spelling} {kind}: {e}");
                got.push((e["because"].clone(), e["arguments"].clone()));
            }
            let (refs, _) = call_on(
                &mut server,
                "glyph_references",
                json!({ "path": "ui.glyph", "name": "fmt" }),
            );
            let calls: Vec<String> = refs["relations"]["CALLS"]["edges"]
                .as_array()
                .unwrap_or_else(|| panic!("{refs}"))
                .iter()
                .map(|e| e["from"].as_str().unwrap_or_default().to_string())
                .collect();
            assert_eq!(calls, vec!["main::go".to_string()], "{spelling}: {refs}");
            let (deps, _) =
                call_on(&mut server, "glyph_dependencies", json!({ "entity": "main::go" }));
            let to: Vec<String> = deps["relations"]["CALLS"]["edges"]
                .as_array()
                .unwrap_or_else(|| panic!("{deps}"))
                .iter()
                .map(|e| e["to"].as_str().unwrap_or_default().to_string())
                .collect();
            assert_eq!(to, vec!["ui::fmt".to_string()], "{spelling}: {deps}");
            per_spelling.push(got);

            write(&root, "ui.glyph", &edited(ui, "fmt(n: number)", "fmt(n: number, m: number)"));
            assert_eq!(
                diagnostics_at(&root, "main.glyph"),
                vec![(3, "E0213".to_string())],
                "{spelling}"
            );
        }
        assert_eq!(per_spelling[0], per_spelling[1], "named against namespace");
        assert_eq!(per_spelling[0], per_spelling[2], "named against alias");
    }

    /// The single-argument `change_signature_type` answer for one program:
    /// the one non-edit-site CALLS entry, so each cell of the table below is
    /// one program and one assertion.
    fn signature_call_entry(program: &str, entity: &str, caller: &str) -> Value {
        signature_call_entry_in(&[("api.glyph", program)], entity, caller)
    }

    /// `signature_call_entry` over a project of several modules, for the
    /// cells an imported declaration lands in.
    fn signature_call_entry_in(files: &[(&str, &str)], entity: &str, caller: &str) -> Value {
        let root = tmp_root();
        std::fs::write(root.join("package.json"), "{\"name\":\"i\",\"glyph\":{}}").unwrap();
        for (name, text) in files {
            write(&root, name, text);
        }
        let mut server = Server::new(root.clone());
        let answer = impact(
            &mut server,
            json!({ "entity": entity, "change": { "kind": "change_signature_type" } }),
        );
        answer["impact"]
            .as_array()
            .unwrap_or_else(|| panic!("no `impact` in {answer}"))
            .iter()
            .find(|e| e["entity"] == caller && e["relation"] == "CALLS")
            .cloned()
            .unwrap_or_else(|| panic!("no CALLS entry for `{caller}` in {answer}"))
    }

    /// Cells (G461): an application of an interface this module declares, on
    /// either side, is decided by running the relation, which reads the
    /// application through its arguments. Run against the checker: `want(o)`
    /// with `o: Ord` (no `cmp`) and `want(s)` with `s: Cmp<string>` are
    /// E0211, and `want(r)` with a record carrying `v: number` and
    /// `cmp: fn(number) -> number` compiles. The accepted pairing is
    /// UNDETERMINED, since no rule of the relation accepts a value where an
    /// interface is declared, and it is the same answer `glyph_assignable`
    /// gives; it no longer says the checker has no rule.
    #[test]
    fn signature_type_against_a_generic_interface_application_runs_the_relation() {
        let program = "module api\n\
             interface Cmp<X> {\n  fn cmp(o: X) -> number\n  v: X\n}\n\
             type Ord = { v: number, }\n\
             type Rec = { v: number, cmp: fn(number) -> number, }\n\
             pub fn want(c: Cmp<number>) -> number {\n  return c.v\n}\n\
             pub fn by_ord(o: Ord) -> number {\n  return want(o)\n}\n\
             pub fn by_app(s: Cmp<string>) -> number {\n  return want(s)\n}\n\
             pub fn by_rec(r: Rec) -> number {\n  return want(r)\n}\n";
        for (caller, verdict, code) in [
            ("api::by_ord", "WILL_FAIL", Some("E0211")),
            ("api::by_app", "WILL_FAIL", Some("E0211")),
            ("api::by_rec", "UNDETERMINED", None),
        ] {
            let entry = signature_call_entry(program, "api::want", caller);
            assert_eq!(entry["verdict"], verdict, "{caller}: {entry}");
            let because = entry["because"].as_str().unwrap_or_default();
            assert!(because.contains("G461") && !because.contains("no rule"), "{caller}: {entry}");
            assert_eq!(entry["diagnostic"].as_str(), code, "{caller}: {entry}");
        }
    }

    /// Cell (primitive argument, primitive parameter): compared. Run against
    /// the checker: `f("x")` with `f(n: number)` is E0211.
    #[test]
    fn signature_type_primitive_against_primitive_is_will_fail() {
        let entry = signature_call_entry(
            "module api\npub fn takes_string(s: string) -> string {\n  return s\n}\n\
             pub fn calls_it(s: string) -> string {\n  return takes_string(s)\n}\n",
            "api::takes_string",
            "api::calls_it",
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
        assert_eq!(entry["diagnostic"], "E0211", "{entry}");
        let because = entry["because"].as_str().unwrap_or_default();
        assert!(because.contains("`string`"), "the argument's type is unnamed: {entry}");
        assert!(because.contains("primitive"), "the rule is unnamed: {entry}");
        // A primitive argument is compared against two classes of replacement,
        // and the verdict names both rather than implying every one is caught.
        assert!(
            because.contains("replacement primitive") && because.contains("at least one field"),
            "the compared classes are unnamed: {entry}"
        );
        let args = entry["arguments"].as_array().unwrap_or_else(|| panic!("{entry}"));
        assert_eq!(args.len(), 1, "{entry}");
        assert_eq!(args[0]["type"], "string", "{entry}");
        assert_eq!(args[0]["parameter_type"], "string", "{entry}");
        assert_eq!(args[0]["verdict"], "WILL_FAIL", "{entry}");
    }

    /// Cell (local union argument, primitive parameter): the G201 rule. Run
    /// against the checker: `f(c)` with `c: Cell` and `f(s: string)` is E0211.
    #[test]
    fn signature_type_local_union_against_primitive_is_will_fail() {
        let entry = signature_call_entry(
            "module api\npub type Cell =\n  | A\n  | B\n\
             pub fn f(s: string) -> string {\n  return s\n}\n\
             pub fn g(c: Cell) -> string {\n  return f(c)\n}\n",
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
        assert_eq!(entry["diagnostic"], "E0211", "{entry}");
        let because = entry["because"].as_str().unwrap_or_default();
        assert!(because.contains("`Cell`"), "{entry}");
        assert!(because.contains("G201"), "the rule is unnamed: {entry}");
    }

    /// Cell (local record argument, primitive parameter): the same rule reads
    /// a record body too.
    #[test]
    fn signature_type_local_record_against_primitive_is_will_fail() {
        let entry = signature_call_entry(
            "module api\npub type Sheet = { rows: number }\n\
             pub fn f(s: string) -> string {\n  return s\n}\n\
             pub fn g(c: Sheet) -> string {\n  return f(c)\n}\n",
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
        assert_eq!(entry["diagnostic"], "E0211", "{entry}");
        assert!(entry["because"].as_str().unwrap_or_default().contains("`Sheet`"), "{entry}");
    }

    /// Cell (local declared argument, local declared parameter): compared by
    /// name. Run against the checker: `f(c)` with `c: Cell` and `f(o: Other)`
    /// is E0211.
    #[test]
    fn signature_type_local_named_against_local_named_is_will_fail() {
        let entry = signature_call_entry(
            "module api\npub type Cell =\n  | A\n  | B\npub type Other =\n  | C\n  | D\n\
             pub fn f(o: Other) -> Other {\n  return o\n}\n\
             pub fn g(c: Cell) -> Other {\n  return f(c)\n}\n",
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
        assert_eq!(entry["diagnostic"], "E0211", "{entry}");
        let because = entry["because"].as_str().unwrap_or_default();
        assert!(because.contains("`Cell`") && because.contains("`Other`"), "{entry}");
        assert!(because.contains("by name"), "the rule is unnamed: {entry}");
    }

    /// Cell (local alias argument, primitive parameter): `type Id = string`
    /// is read as the `string` it names (G315), so the pairing is a primitive
    /// against a primitive and the checker compares it. Run against the
    /// checker: `f(c)` with `c: Id`, `type Id = string` and `f(n: number)` is
    /// E0211 under `check --no-tsc`.
    #[test]
    fn signature_type_local_alias_against_primitive_is_will_fail() {
        let entry = signature_call_entry(
            "module api\npub type Id = string\n\
             pub fn f(n: number) -> number {\n  return n\n}\n\
             pub fn g(c: Id) -> number {\n  return f(c)\n}\n",
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
        assert_eq!(entry["diagnostic"], "E0211", "{entry}");
        let because = entry["because"].as_str().unwrap_or_default();
        assert!(because.contains("`Id`"), "{entry}");
        assert!(because.contains("primitive argument"), "the rule is unnamed: {entry}");
    }

    /// The sibling every imported-cell test imports from.
    const CELLS: (&str, &str) = (
        "cells.glyph",
        "module cells\npub type Cell =\n  | A\n  | B\npub type Other =\n  | C\n  | D\n\
         pub type Sheet = { rows: number }\npub type Blank = { }\npub type Id = string\n\
         pub type Raw = extern_ts(\"globalThis.RegExp\")\n\
         pub interface Named {\n  name: string\n}\n",
    );

    /// Cell (imported union argument, primitive parameter): the G215 rule,
    /// reading the declaration through the module's exports. Run against the
    /// checker: `f(c)` with `c: Cell` imported and `f(s: string)` is E0211
    /// under `check --no-tsc`.
    #[test]
    fn signature_type_imported_union_against_primitive_is_will_fail() {
        let entry = signature_call_entry_in(
            &[
                CELLS,
                (
                    "api.glyph",
                    "module api\nimport cells { Cell }\n\
                     pub fn f(s: string) -> string {\n  return s\n}\n\
                     pub fn g(c: Cell) -> string {\n  return f(c)\n}\n",
                ),
            ],
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
        assert_eq!(entry["diagnostic"], "E0211", "{entry}");
        let because = entry["because"].as_str().unwrap_or_default();
        assert!(because.contains("`Cell`") && because.contains("another module"), "{entry}");
        assert!(because.contains("G215"), "the rule is unnamed: {entry}");
    }

    /// Cell (imported record argument, primitive parameter): the same rule
    /// reads a record body. Run against the checker: E0211.
    #[test]
    fn signature_type_imported_record_against_primitive_is_will_fail() {
        let entry = signature_call_entry_in(
            &[
                CELLS,
                (
                    "api.glyph",
                    "module api\nimport cells { Sheet }\n\
                     pub fn f(s: string) -> string {\n  return s\n}\n\
                     pub fn g(c: Sheet) -> string {\n  return f(c)\n}\n",
                ),
            ],
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
        assert_eq!(entry["diagnostic"], "E0211", "{entry}");
        assert!(entry["because"].as_str().unwrap_or_default().contains("`Sheet`"), "{entry}");
    }

    /// Cell (imported alias of a primitive, primitive parameter): the chain
    /// ends at a `string`, which is read as the `string` (G315), so the
    /// checker compares a primitive against a primitive. Run against the
    /// checker: `f(c)` with `c: Id`, `pub type Id = string` in the sibling,
    /// and `f(n: number)` is E0211 under `check --no-tsc`.
    #[test]
    fn signature_type_imported_primitive_alias_against_primitive_is_will_fail() {
        let entry = signature_call_entry_in(
            &[
                CELLS,
                (
                    "api.glyph",
                    "module api\nimport cells { Id }\n\
                     pub fn f(n: number) -> number {\n  return n\n}\n\
                     pub fn g(c: Id) -> number {\n  return f(c)\n}\n",
                ),
            ],
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
        assert_eq!(entry["diagnostic"], "E0211", "{entry}");
        let because = entry["because"].as_str().unwrap_or_default();
        assert!(because.contains("`Id`"), "{entry}");
        assert!(because.contains("primitive argument"), "the rule is unnamed: {entry}");
    }

    /// Cell (imported `extern_ts` alias, primitive parameter): the export
    /// view lowers the body to `Unknown`, so there is no declaration to
    /// compare. Run against the checker: silent.
    #[test]
    fn signature_type_imported_extern_ts_alias_against_primitive_is_undetermined() {
        let entry = signature_call_entry_in(
            &[
                CELLS,
                (
                    "api.glyph",
                    "module api\nimport cells { Raw }\n\
                     pub fn f(n: number) -> number {\n  return n\n}\n\
                     pub fn g(c: Raw) -> number {\n  return f(c)\n}\n",
                ),
            ],
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "UNDETERMINED", "{entry}");
        assert!(entry["diagnostic"].is_null(), "{entry}");
        assert!(
            entry["because"].as_str().unwrap_or_default().contains("`extern_ts`"),
            "the shape the chain ends at is unnamed: {entry}"
        );
    }

    /// Cells (G502, G460): a primitive or an array against an interface this
    /// module declares, and that interface against a primitive or an array,
    /// are decided by running the relation, so each is WILL_FAIL whichever
    /// way the relation came out and none says the checker has no rule. Run
    /// against the checker: `named(s)` is E0211 and the other three compile.
    /// A method member is compared in full since G491, so `trims(s)` is
    /// decided too: the relation accepts a `string` where `Trims` is
    /// declared.
    #[test]
    fn signature_type_primitive_against_a_local_interface_runs_the_relation() {
        let program = "module api\n\
             interface HasName {\n  name: string\n}\n\
             interface HasLen {\n  length: number\n}\n\
             interface Trims {\n  fn trim() -> string\n}\n\
             pub fn named(h: HasName) -> number {\n  return 1\n}\n\
             pub fn sized(h: HasLen) -> number {\n  return h.length\n}\n\
             pub fn trims(t: Trims) -> number {\n  return 1\n}\n\
             pub fn text(s: string) -> number {\n  return 1\n}\n\
             pub fn by_name(s: string) -> number {\n  return named(s)\n}\n\
             pub fn by_len(xs: Array<number>) -> number {\n  return sized(xs)\n}\n\
             pub fn by_trim(s: string) -> number {\n  return trims(s)\n}\n\
             pub fn from_iface(h: HasLen) -> number {\n  return text(h)\n}\n";
        for (entity, caller, verdict, code) in [
            ("api::named", "api::by_name", "WILL_FAIL", Some("E0211")),
            ("api::sized", "api::by_len", "WILL_FAIL", None),
            ("api::text", "api::from_iface", "WILL_FAIL", Some("E0211")),
            ("api::trims", "api::by_trim", "WILL_FAIL", None),
        ] {
            let entry = signature_call_entry(program, entity, caller);
            assert_eq!(entry["verdict"], verdict, "{entity}: {entry}");
            let because = entry["because"].as_str().unwrap_or_default();
            if verdict == "WILL_FAIL" {
                assert!(because.contains("G502") && !because.contains("no rule"), "{entity}: {entry}");
            }
            if let Some(code) = code {
                assert!(because.contains(code), "{entity}: {entry}");
            }
        }
    }

    /// Cell (imported interface argument, primitive parameter): an interface
    /// a sibling declares has its members across the module edge (G541), so
    /// the cell is the one a local interface gets (G460): its value is an
    /// object, never a `number`. Run against the checker: `f(c)` with `c:
    /// Named` imported and `f(n: number)` is E0211 under `check --no-tsc`,
    /// as `api::from_iface` is with a local interface.
    #[test]
    fn signature_type_imported_interface_against_primitive_is_judged_as_a_local_one() {
        let entry = signature_call_entry_in(
            &[
                CELLS,
                (
                    "api.glyph",
                    "module api\nimport cells { Named }\n\
                     pub fn f(n: number) -> number {\n  return n\n}\n\
                     pub fn g(c: Named) -> number {\n  return f(c)\n}\n",
                ),
            ],
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
        let because = entry["because"].as_str().unwrap_or_default();
        assert!(because.contains("G502") && !because.contains("no rule"), "{entry}");
        assert!(because.contains("E0211"), "{entry}");
    }

    /// Cell (imported union argument, prelude application parameter): the
    /// checker compares an imported declaration only against a primitive or
    /// a declared union or record. Run against the checker: `f(c)` with
    /// `f(o: Option<string>)` is silent under `check --no-tsc`.
    #[test]
    fn signature_type_imported_union_against_a_prelude_application_is_undetermined() {
        let entry = signature_call_entry_in(
            &[
                CELLS,
                (
                    "api.glyph",
                    "module api\nimport cells { Cell }\n\
                     pub fn f(o: Option<string>) -> number {\n  return 1\n}\n\
                     pub fn g(c: Cell) -> number {\n  return f(c)\n}\n",
                ),
            ],
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "UNDETERMINED", "{entry}");
        assert!(entry["diagnostic"].is_null(), "{entry}");
        assert!(
            entry["because"].as_str().unwrap_or_default().contains("prelude"),
            "the parameter's shape is unnamed: {entry}"
        );
    }

    /// Cell (imported union argument, local declared parameter): compared by
    /// declaration across the boundary (G226). Run against the checker:
    /// `f(c)` with `c: Cell` imported and `f(o: Other)` declared here is E0211.
    #[test]
    fn signature_type_imported_union_against_local_named_is_will_fail() {
        let entry = signature_call_entry_in(
            &[
                CELLS,
                (
                    "api.glyph",
                    "module api\nimport cells { Cell }\npub type Local =\n  | C\n  | D\n\
                     pub fn f(o: Local) -> Local {\n  return o\n}\n\
                     pub fn g(c: Cell) -> Local {\n  return f(c)\n}\n",
                ),
            ],
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
        assert_eq!(entry["diagnostic"], "E0211", "{entry}");
        let because = entry["because"].as_str().unwrap_or_default();
        assert!(because.contains("`Cell`") && because.contains("`Local`"), "{entry}");
        assert!(because.contains("G226"), "the rule is unnamed: {entry}");
    }

    /// Cell (imported union argument, imported union parameter): two
    /// declarations compared by the address each chain ends at (G226). Run
    /// against the checker: `f(c)` with `c: Cell` and `f(o: Other)`, both
    /// imported, is E0211.
    #[test]
    fn signature_type_imported_union_against_another_imported_union_is_will_fail() {
        let entry = signature_call_entry_in(
            &[
                CELLS,
                (
                    "api.glyph",
                    "module api\nimport cells { Cell, Other }\n\
                     pub fn f(o: Other) -> Other {\n  return o\n}\n\
                     pub fn g(c: Cell) -> Other {\n  return f(c)\n}\n",
                ),
            ],
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
        assert_eq!(entry["diagnostic"], "E0211", "{entry}");
        let because = entry["because"].as_str().unwrap_or_default();
        assert!(because.contains("`Cell`") && because.contains("`Other`"), "{entry}");
        assert!(because.contains("G226"), "the rule is unnamed: {entry}");
    }

    /// Cell (primitive argument, imported union parameter): the reverse
    /// direction of G215. Run against the checker: `f("x")` with `f(c: Cell)`
    /// and `Cell` imported is E0211.
    #[test]
    fn signature_type_primitive_against_imported_union_is_will_fail() {
        let entry = signature_call_entry_in(
            &[
                CELLS,
                (
                    "api.glyph",
                    "module api\nimport cells { Cell }\n\
                     pub fn f(c: Cell) -> Cell {\n  return c\n}\n\
                     pub fn g(s: string) -> Cell {\n  return f(s)\n}\n",
                ),
            ],
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
        assert_eq!(entry["diagnostic"], "E0211", "{entry}");
        let because = entry["because"].as_str().unwrap_or_default();
        assert!(because.contains("`string`") && because.contains("`c: Cell`"), "{entry}");
        assert!(because.contains("G215"), "the rule is unnamed: {entry}");
        assert!(
            because.contains("replacement primitive") && because.contains("at least one field"),
            "the compared classes are unnamed: {entry}"
        );
    }

    /// Cell (primitive argument, imported empty record parameter): the
    /// exclusion holds across the boundary. Run against the checker: `f("x")`
    /// with `f(b: Blank)`, `pub type Blank = { }` imported, is silent.
    #[test]
    fn signature_type_primitive_against_imported_empty_record_is_undetermined() {
        let entry = signature_call_entry_in(
            &[
                CELLS,
                (
                    "api.glyph",
                    "module api\nimport cells { Blank }\n\
                     pub fn f(b: Blank) -> number {\n  return 1\n}\n\
                     pub fn g(s: string) -> number {\n  return f(s)\n}\n",
                ),
            ],
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "UNDETERMINED", "{entry}");
        assert!(entry["diagnostic"].is_null(), "{entry}");
        assert!(
            entry["because"].as_str().unwrap_or_default().contains("no fields"),
            "the exclusion is unnamed: {entry}"
        );
    }

    /// Cell (local declared argument, imported union parameter): compared by
    /// declaration across the boundary (G226). Run against the checker:
    /// `f(l)` with `l: Local` declared here and `f(c: Cell)` imported is
    /// E0211.
    #[test]
    fn signature_type_local_named_against_imported_union_is_will_fail() {
        let entry = signature_call_entry_in(
            &[
                CELLS,
                (
                    "api.glyph",
                    "module api\nimport cells { Cell }\npub type Local =\n  | C\n  | D\n\
                     pub fn f(c: Cell) -> Cell {\n  return c\n}\n\
                     pub fn g(l: Local) -> Cell {\n  return f(l)\n}\n",
                ),
            ],
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
        assert_eq!(entry["diagnostic"], "E0211", "{entry}");
        assert!(entry["because"].as_str().unwrap_or_default().contains("G226"), "{entry}");
    }

    /// Cell (primitive argument, local union parameter): the reverse of G201.
    /// The checker reads the parameter's declaration body and a `string` is
    /// never a tagged union. Run against the checker: `f("x")` with
    /// `f(c: Cell)` is E0211.
    #[test]
    fn signature_type_primitive_against_local_union_is_will_fail() {
        let entry = signature_call_entry(
            "module api\npub type Cell =\n  | A\n  | B\n\
             pub fn f(c: Cell) -> Cell {\n  return c\n}\n\
             pub fn g(s: string) -> Cell {\n  return f(s)\n}\n",
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
        assert_eq!(entry["diagnostic"], "E0211", "{entry}");
        let because = entry["because"].as_str().unwrap_or_default();
        assert!(because.contains("`string`") && because.contains("`c: Cell`"), "{entry}");
        assert!(because.contains("union"), "the shape the rule read is unnamed: {entry}");
        // The verdict names the classes a replacement is compared against, so
        // a reader does not take it as "every replacement is caught".
        assert!(
            because.contains("replacement primitive") && because.contains("at least one field"),
            "the compared classes are unnamed: {entry}"
        );
    }

    /// Cell (primitive argument, local record parameter with a field): the
    /// same rule reads a record body. Run against the checker: `f(3)` with
    /// `f(s: Sheet)` and `type Sheet = { rows: number }` is E0211.
    #[test]
    fn signature_type_primitive_against_local_record_with_a_field_is_will_fail() {
        let entry = signature_call_entry(
            "module api\npub type Sheet = { rows: number }\n\
             pub fn f(s: Sheet) -> number {\n  return s.rows\n}\n\
             pub fn g() -> number {\n  return f(3)\n}\n",
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
        assert_eq!(entry["diagnostic"], "E0211", "{entry}");
        let because = entry["because"].as_str().unwrap_or_default();
        assert!(because.contains("`int`") && because.contains("`s: Sheet`"), "{entry}");
        assert!(because.contains("record"), "the shape the rule read is unnamed: {entry}");
    }

    /// Cell (primitive argument, local record parameter with no fields): the
    /// checker's one exclusion in this direction. TypeScript lets a `string`
    /// satisfy `{}`, so the checker deliberately compares nothing here. Run
    /// against the checker: `f("x")` with `f(b: Blank)` and
    /// `type Blank = { }` reports nothing.
    #[test]
    fn signature_type_primitive_against_empty_record_is_undetermined() {
        let entry = signature_call_entry(
            "module api\npub type Blank = { }\n\
             pub fn f(b: Blank) -> number {\n  return 1\n}\n\
             pub fn g(s: string) -> number {\n  return f(s)\n}\n",
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "UNDETERMINED", "{entry}");
        assert!(entry["diagnostic"].is_null(), "{entry}");
        let because = entry["because"].as_str().unwrap_or_default();
        assert!(because.contains("`string`") && because.contains("`b: Blank`"), "{entry}");
        assert!(
            because.contains("no fields") && because.contains("TypeScript"),
            "the exclusion and its reason are unnamed: {entry}"
        );
    }

    /// Cell (primitive argument, local alias parameter): `type Id = string`
    /// is read as the `string` it names (G315), so the pairing is a primitive
    /// against a primitive and a replacement the argument does not satisfy is
    /// E0211. Run against the checker: `f(s)` with `s: string`, `f(i: Id)`
    /// and `type Id = string` is accepted, and with `type Id = number` it is
    /// E0211.
    #[test]
    fn signature_type_primitive_against_primitive_alias_is_will_fail() {
        let entry = signature_call_entry(
            "module api\npub type Id = string\n\
             pub fn f(i: Id) -> number {\n  return 1\n}\n\
             pub fn g(s: string) -> number {\n  return f(s)\n}\n",
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
        assert_eq!(entry["diagnostic"], "E0211", "{entry}");
        let because = entry["because"].as_str().unwrap_or_default();
        assert!(because.contains("`string`") && because.contains("`i: Id`"), "{entry}");
        assert!(because.contains("primitive parameter"), "the rule is unnamed: {entry}");
    }

    /// Cell (unknown argument, any parameter): a `const` whose initializer
    /// reads itself back has no type (G433 leaves an undecidable initializer
    /// `Ty::Unknown`), and the checker compares an unknown against nothing.
    #[test]
    fn signature_type_unknown_argument_is_undetermined() {
        let entry = signature_call_entry(
            "module api\nconst X = Y\nconst Y = X\n\
             pub fn f(s: string) -> string {\n  return s\n}\n\
             pub fn g() -> string {\n  return f(X)\n}\n",
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "UNDETERMINED", "{entry}");
        let because = entry["because"].as_str().unwrap_or_default();
        assert!(because.contains("`X`"), "{entry}");
        assert!(because.contains("no type"), "{entry}");
    }

    /// Cell (prelude container argument, concrete scalar parameter): G216.
    /// Run against the checker: `f(o)` with `o: Option<number>` and
    /// `f(s: string)` is E0211.
    #[test]
    fn signature_type_prelude_container_against_primitive_is_will_fail() {
        let entry = signature_call_entry(
            "module api\npub fn f(s: string) -> string {\n  return s\n}\n\
             pub fn g(o: Option<number>) -> string {\n  return f(o)\n}\n",
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
        assert_eq!(entry["diagnostic"], "E0211", "{entry}");
        let because = entry["because"].as_str().unwrap_or_default();
        assert!(because.contains("`Option<number>`"), "{entry}");
        assert!(because.contains("G216"), "the rule is unnamed: {entry}");
        assert!(
            because.contains("rather than its arguments"),
            "the reason reads the arguments it does not read: {entry}"
        );
    }

    /// The same pairing against `void`: the container rule is stated over
    /// `string`, `number` and `bool`, as every shape rule in the checker is.
    /// Run against the checker: `f(o)` with `o: Option<number>` and
    /// `f(v: void)` reports nothing.
    #[test]
    fn signature_type_prelude_container_against_void_is_undetermined() {
        let entry = signature_call_entry(
            "module api\npub fn f(v: void) -> string {\n  return \"x\"\n}\n\
             pub fn g(o: Option<number>) -> string {\n  return f(o)\n}\n",
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "UNDETERMINED", "{entry}");
        assert!(entry["diagnostic"].is_null(), "{entry}");
        let because = entry["because"].as_str().unwrap_or_default();
        assert!(because.contains("`void`") && because.contains("G216"), "{entry}");
    }

    /// Cell (primitive argument, prelude container parameter): the four
    /// containers the checker refuses outright. Run against the checker:
    /// `f("s")` with `f(o: Option<number>)` is E0211.
    #[test]
    fn signature_type_primitive_against_prelude_container_is_will_fail() {
        for (param, ty) in [
            ("Option<number>", "Option<number>"),
            ("Array<number>", "Array<number>"),
            ("Result<number, string>", "Result<number, string>"),
        ] {
            let entry = signature_call_entry(
                &format!(
                    "module api\npub fn f(o: {param}) -> string {{\n  return \"x\"\n}}\n\
                     pub fn g(s: string) -> string {{\n  return f(s)\n}}\n"
                ),
                "api::f",
                "api::g",
            );
            assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
            assert_eq!(entry["diagnostic"], "E0211", "{entry}");
            let because = entry["because"].as_str().unwrap_or_default();
            assert!(because.contains(ty), "{entry}");
            assert!(because.contains("G216"), "the rule is unnamed: {entry}");
        }
    }

    /// The same pairing against `Nullable<T>`, which the checker decides one
    /// level in: `Nullable<T>` emits as `T | null`, so a bare `T` is one of
    /// the two values it holds. Run against the checker: `f("s")` with
    /// `f(n: Nullable<int>)` is E0211, and `f(3)` reports nothing.
    #[test]
    fn signature_type_primitive_against_nullable_is_decided_one_level_in() {
        let refused = signature_call_entry(
            "module api\npub fn f(n: Nullable<int>) -> string {\n  return \"x\"\n}\n\
             pub fn g(s: string) -> string {\n  return f(s)\n}\n",
            "api::f",
            "api::g",
        );
        assert_eq!(refused["verdict"], "WILL_FAIL", "{refused}");
        assert_eq!(refused["diagnostic"], "E0211", "{refused}");
        let because = refused["because"].as_str().unwrap_or_default();
        assert!(
            because.contains("one level in") && because.contains("`int`"),
            "the reason does not say the comparison is against `T`: {refused}"
        );
        assert!(because.contains("T | null"), "{refused}");

        // The argument the inner pairing accepts is not a decided failure.
        let accepted = signature_call_entry(
            "module api\npub fn f(n: Nullable<int>) -> string {\n  return \"x\"\n}\n\
             pub fn g() -> string {\n  return f(3)\n}\n",
            "api::f",
            "api::g",
        );
        assert_eq!(accepted["verdict"], "WILL_FAIL", "{accepted}");
        // Both are WILL_FAIL because the change replaces the parameter type
        // and a `number` argument is compared against a replacement primitive
        // exactly as a `string` is; what differs is the reason, which reads
        // the inner pairing rather than the container.
        let because = accepted["because"].as_str().unwrap_or_default();
        assert!(because.contains("one level in"), "{accepted}");
    }

    /// A `void` argument against a prelude container: the rule leaves `void`
    /// out on this side too. Run against the checker: `f(v)` with `v: void`
    /// and `f(a: Array<string>)` reports nothing.
    #[test]
    fn signature_type_void_against_prelude_container_is_undetermined() {
        let entry = signature_call_entry(
            "module api\npub fn f(a: Array<string>) -> string {\n  return \"x\"\n}\n\
             pub fn g(v: void) -> string {\n  return f(v)\n}\n",
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "UNDETERMINED", "{entry}");
        assert!(entry["diagnostic"].is_null(), "{entry}");
        let because = entry["because"].as_str().unwrap_or_default();
        assert!(because.contains("G216") && because.contains("`void`"), "{entry}");
    }

    /// Cell (structural record argument, primitive parameter): a record or
    /// function value is never a concrete scalar, and the checker compares the
    /// shapes. Run against the checker: `f(r)` with `r: { a: number }` and
    /// `f(s: string)` is E0211.
    #[test]
    fn signature_type_structural_record_against_primitive_is_will_fail() {
        let entry = signature_call_entry(
            "module api\npub fn f(s: string) -> string {\n  return s\n}\n\
             pub fn g(r: { a: number }) -> string {\n  return f(r)\n}\n",
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
        assert_eq!(entry["diagnostic"], "E0211", "{entry}");
        assert!(entry["because"].as_str().unwrap_or_default().contains("record"), "{entry}");
    }

    // ----- G228: the two cells decided by the relation itself -----

    /// Cell (prelude container, prelude container), accepted. The checker
    /// compares two applications by arity, by base and by argument, and the
    /// table used to say it had no rule for the pairing. Run against the
    /// checker before the cell was written: the program compiles, and
    /// `glyph_assignable` answers COMPATIBLE for `Option<int>` into
    /// `Option<int>`.
    ///
    /// The verdict is `WILL_FAIL`, not `SAFE`. `change_signature_type` names
    /// no replacement type, so what the argument's verdict says is whether the
    /// relation reads this pairing, and an accepted pairing is read.
    #[test]
    fn signature_type_container_against_container_is_will_fail_when_accepted() {
        let entry = signature_call_entry(
            "module api\npub fn f(o: Option<int>) -> int {\n  return 1\n}\n\
             pub fn g(o: Option<int>) -> int {\n  return f(o)\n}\n",
            "api::f",
            "api::g",
        );
        let args = entry["arguments"].as_array().unwrap_or_else(|| panic!("{entry}"));
        assert_eq!(args[0]["verdict"], "WILL_FAIL", "{entry}");
        let because = args[0]["because"].as_str().unwrap_or_default();
        assert!(
            because.contains("by arity, by base and by argument"),
            "the rule is unnamed: {entry}"
        );
        assert!(
            because.contains("answers COMPATIBLE from this call"),
            "the other tool's word for the acceptance is unnamed: {entry}"
        );
        assert!(
            !because.contains("SAFE"),
            "the cell still offers a verdict this change cannot prove: {entry}"
        );
        assert!(
            !because.contains("no rule"),
            "the cell still claims the checker has no rule: {entry}"
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
        assert_eq!(entry["diagnostic"], "E0211", "{entry}");
    }

    /// The same cell, refused. `Option<int>` where a `Nullable<int>` is
    /// declared is E0211 under `glyph check --no-tsc`, which is what the
    /// verdict has to say.
    #[test]
    fn signature_type_container_against_container_is_will_fail_when_refused() {
        let entry = signature_call_entry(
            "module api\npub fn f(o: Nullable<int>) -> int {\n  return 1\n}\n\
             pub fn g(o: Option<int>) -> int {\n  return f(o)\n}\n",
            "api::f",
            "api::g",
        );
        let args = entry["arguments"].as_array().unwrap_or_else(|| panic!("{entry}"));
        assert_eq!(args[0]["verdict"], "WILL_FAIL", "{entry}");
        let because = args[0]["because"].as_str().unwrap_or_default();
        assert!(
            because.contains("by arity, by base and by argument"),
            "the rule is unnamed: {entry}"
        );
        assert!(because.contains("refuses"), "{entry}");
        assert_eq!(entry["diagnostic"], "E0211", "{entry}");
    }

    /// The same cell, undecided. The comparison recurses into the arguments,
    /// and a function returning `void` where one returning a value is
    /// declared is where it stops: the relation skips a `void` return (G662),
    /// so neither side of the pairing is established and the cell names what
    /// is missing.
    #[test]
    fn signature_type_container_against_container_is_undetermined_with_a_reason() {
        let entry = signature_call_entry(
            "module api\npub fn pick(n: int) -> int {\n  return n\n}\n\
             pub fn f(o: Option<fn(string) -> int>) -> int {\n  return 1\n}\n\
             pub fn g(o: Option<fn(string) -> void>) -> int {\n  return f(o)\n}\n",
            "api::f",
            "api::g",
        );
        let args = entry["arguments"].as_array().unwrap_or_else(|| panic!("{entry}"));
        assert_eq!(args[0]["verdict"], "UNDETERMINED", "{entry}");
        let because = args[0]["because"].as_str().unwrap_or_default();
        assert!(
            because.contains("by arity, by base and by argument"),
            "the rule is unnamed: {entry}"
        );
        assert!(
            because.contains("neither accepts nor refuses"),
            "the missing rule is unnamed: {entry}"
        );
        assert_eq!(entry["verdict"], "UNDETERMINED", "{entry}");
    }

    /// Cell (structural record, structural record), accepted. Width subtyping:
    /// the wider value satisfies the narrower declaration, and the table used
    /// to say the checker had no rule while `glyph_assignable` said
    /// COMPATIBLE.
    #[test]
    fn signature_type_structural_against_structural_is_will_fail_when_accepted() {
        let entry = signature_call_entry(
            "module api\npub fn f(r: { a: string }) -> string {\n  return r.a\n}\n\
             pub fn g(r: { a: string, b: int }) -> string {\n  return f(r)\n}\n",
            "api::f",
            "api::g",
        );
        let args = entry["arguments"].as_array().unwrap_or_else(|| panic!("{entry}"));
        assert_eq!(args[0]["verdict"], "WILL_FAIL", "{entry}");
        let because = args[0]["because"].as_str().unwrap_or_default();
        assert!(
            because.contains("field by field with width subtyping"),
            "the rule is unnamed: {entry}"
        );
        assert!(
            !because.contains("no rule"),
            "the cell still claims the checker has no rule: {entry}"
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
    }

    /// The same cell, refused. The narrowing direction is E0211 under
    /// `glyph check --no-tsc`, which is the half of this disagreement that was
    /// with a diagnostic the compiler raises rather than with another tool.
    #[test]
    fn signature_type_structural_against_structural_is_will_fail_when_refused() {
        let entry = signature_call_entry(
            "module api\npub fn f(r: { a: string, b: int }) -> string {\n  return r.a\n}\n\
             pub fn g(r: { a: string }) -> string {\n  return f(r)\n}\n",
            "api::f",
            "api::g",
        );
        let args = entry["arguments"].as_array().unwrap_or_else(|| panic!("{entry}"));
        assert_eq!(args[0]["verdict"], "WILL_FAIL", "{entry}");
        assert!(
            args[0]["because"]
                .as_str()
                .unwrap_or_default()
                .contains("field by field with width subtyping"),
            "the rule is unnamed: {entry}"
        );
        assert_eq!(entry["diagnostic"], "E0211", "{entry}");
    }

    /// The same cell, undecided. A field holding a function that returns
    /// `void` where one returning a value is declared is the shape the record
    /// rule recurses into and the relation declines.
    #[test]
    fn signature_type_structural_against_structural_is_undetermined_with_a_reason() {
        let entry = signature_call_entry(
            "module api\npub fn f(r: { a: fn(string) -> int }) -> int {\n  return 1\n}\n\
             pub fn g(r: { a: fn(string) -> void }) -> int {\n  return f(r)\n}\n",
            "api::f",
            "api::g",
        );
        let args = entry["arguments"].as_array().unwrap_or_else(|| panic!("{entry}"));
        assert_eq!(args[0]["verdict"], "UNDETERMINED", "{entry}");
        let because = args[0]["because"].as_str().unwrap_or_default();
        assert!(
            because.contains("field by field with width subtyping"),
            "the rule is unnamed: {entry}"
        );
        assert!(
            because.contains("a `void` return where a value is declared"),
            "the declined shape is unnamed: {entry}"
        );
    }

    /// The two tools answer one fact, so their verdicts on a pairing map onto
    /// each other: `WILL_FAIL` where `glyph_assignable` says either
    /// `COMPATIBLE` or `WILL_FAIL`, since both mean the relation read the
    /// pairing and `glyph_impact` is asked about a replacement rather than
    /// about the types in hand; `UNDETERMINED` on both. This is the
    /// disagreement G228 is about, asserted as an agreement rather than as two
    /// fixed strings.
    #[test]
    fn impact_and_assignable_agree_on_a_container_and_on_a_record() {
        let root = tmp_root();
        std::fs::write(root.join("package.json"), "{\"name\":\"i\",\"glyph\":{}}").unwrap();
        write(
            &root,
            "api.glyph",
            "module api\npub fn pick(n: int) -> int {\n  return n\n}\n\
             pub fn takes_c(o: Option<int>) -> int {\n  return 1\n}\n\
             pub fn calls_c(o: Option<int>) -> int {\n  return takes_c(o)\n}\n\
             pub fn takes_r(r: { a: string }) -> string {\n  return r.a\n}\n\
             pub fn calls_r(r: { a: string, b: int }) -> string {\n  return takes_r(r)\n}\n",
        );
        let mut server = Server::new(root.clone());
        for (entity, caller, from, to) in [
            ("api::takes_c", "api::calls_c", "Option<int>", "Option<int>"),
            (
                "api::takes_r",
                "api::calls_r",
                "{ a: string, b: int }",
                "{ a: string }",
            ),
        ] {
            let answer = impact(
                &mut server,
                json!({ "entity": entity, "change": { "kind": "change_signature_type" } }),
            );
            let entry = answer["impact"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["entity"] == caller && e["relation"] == "CALLS")
                .cloned()
                .unwrap_or_else(|| panic!("no CALLS entry for `{caller}` in {answer}"));
            let cell = entry["arguments"][0]["verdict"].as_str().unwrap_or_default().to_string();
            let (assignable, is_error) = call_on(
                &mut server,
                "glyph_assignable",
                json!({ "path": "api.glyph", "from": from, "to": to }),
            );
            assert!(!is_error, "{assignable}");
            let pairing = assignable["verdict"].as_str().unwrap_or_default();
            let expected = match pairing {
                "COMPATIBLE" | "WILL_FAIL" => "WILL_FAIL",
                other => other,
            };
            assert_eq!(
                cell, expected,
                "`glyph_impact` says {cell} and `glyph_assignable` says {pairing} about \
                 `{from}` into `{to}`"
            );
        }
    }

    /// A structural record against a declared record, local, a second name,
    /// imported, generic, all-optional, a nested imported field, and a tagged
    /// union. The cell asks the relation, and the relation's accepting face is
    /// the comparison its refusing arm makes, so the two tools answer every
    /// pairing alike: asserted in both directions against `glyph_assignable`'s
    /// own answer, an accepted pairing, a refused one and an undecided one.
    #[test]
    fn impact_and_assignable_agree_on_a_record_against_a_declared_record() {
        let root = tmp_root();
        std::fs::write(root.join("package.json"), "{\"name\":\"i\",\"glyph\":{}}").unwrap();
        write(
            &root,
            "lib.glyph",
            "module lib\npub type Remote = { label: string, }\npub type Order = { id: string, }\n",
        );
        write(
            &root,
            "api.glyph",
            "module api\nimport lib { Remote, Order }\n\
             pub type P = { label: string, }\npub type Q = P\n\
             pub type Box<T> = { value: T, }\npub type W = { hint?: string, }\n\
             pub type U = | Yes | No\npub type HO = { o: Order, }\n\
             pub fn tp(x: P) -> number { return 1 }\n\
             pub fn tq(x: Q) -> number { return 1 }\n\
             pub fn tr(x: Remote) -> number { return 1 }\n\
             pub fn tb(x: Box<string>) -> number { return 1 }\n\
             pub fn tw(x: W) -> number { return 1 }\n\
             pub fn tu(x: U) -> number { return 1 }\n\
             pub fn th(x: HO) -> number { return 1 }\n\
             pub fn cp(v: { label: string, }) -> number { return tp(v) }\n\
             pub fn cq(v: { label: string, }) -> number { return tq(v) }\n\
             pub fn cr(v: { label: string, }) -> number { return tr(v) }\n\
             pub fn cb(v: { value: string, }) -> number { return tb(v) }\n\
             pub fn cw(v: { x: number, }) -> number { return tw(v) }\n\
             pub fn cn(v: { label: number, }) -> number { return tp(v) }\n\
             pub fn cu(v: { label: string, }) -> number { return tu(v) }\n\
             pub fn ch(v: { o: Order, }) -> number { return th(v) }\n\
             pub fn cx(v: { label: string, extra: number, }) -> number { return tp(v) }\n",
        );
        let mut server = Server::new(root.clone());
        let cells = [
            // (entity, caller, from, to, the verdict both tools must reach)
            ("api::tp", "api::cp", "{ label: string }", "P", "WILL_FAIL"),
            ("api::tq", "api::cq", "{ label: string }", "Q", "WILL_FAIL"),
            ("api::tr", "api::cr", "{ label: string }", "Remote", "WILL_FAIL"),
            ("api::tb", "api::cb", "{ value: string }", "Box<string>", "WILL_FAIL"),
            ("api::tw", "api::cw", "{ x: number }", "W", "WILL_FAIL"),
            ("api::tp", "api::cn", "{ label: number }", "P", "WILL_FAIL"),
            ("api::tu", "api::cu", "{ label: string }", "U", "UNDETERMINED"),
            ("api::th", "api::ch", "{ o: Order }", "HO", "WILL_FAIL"),
            ("api::tp", "api::cx", "{ label: string, extra: number }", "P", "WILL_FAIL"),
        ];
        let mut answers = Vec::new();
        for (entity, caller, from, to, want) in cells {
            let answer = impact(
                &mut server,
                json!({ "entity": entity, "change": { "kind": "change_signature_type" } }),
            );
            let entry = answer["impact"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["entity"] == caller && e["relation"] == "CALLS")
                .cloned()
                .unwrap_or_else(|| panic!("no CALLS entry for `{caller}` in {answer}"));
            let cell = entry["arguments"][0]["verdict"].as_str().unwrap_or_default().to_string();
            assert_eq!(cell, want, "cell for `{from}` into `{to}`: {entry}");
            let because = entry["arguments"][0]["because"].as_str().unwrap_or_default();
            assert!(because.contains("field by field"), "the rule is unnamed: {entry}");
            assert!(!because.contains("has no rule comparing"), "{entry}");
            let (assignable, is_error) = call_on(
                &mut server,
                "glyph_assignable",
                json!({ "path": "api.glyph", "from": from, "to": to }),
            );
            assert!(!is_error, "{assignable}");
            let pairing = assignable["verdict"].as_str().unwrap_or_default().to_string();
            let expected = match pairing.as_str() {
                "COMPATIBLE" | "WILL_FAIL" => "WILL_FAIL",
                other => other,
            };
            assert_eq!(
                cell, expected,
                "`glyph_impact` says {cell} and `glyph_assignable` says {pairing} about \
                 `{from}` into `{to}`"
            );
            answers.push((to, pairing, assignable["because"].as_str().unwrap_or_default().to_string()));
        }
        // Both directions of the relation are represented, and the accepted
        // pairing that is the documented divergence says so.
        let verdicts: Vec<&str> = answers.iter().map(|(_, v, _)| v.as_str()).collect();
        assert!(verdicts.contains(&"COMPATIBLE"), "{verdicts:?}");
        assert!(verdicts.contains(&"WILL_FAIL"), "{verdicts:?}");
        assert!(verdicts.contains(&"UNDETERMINED"), "{verdicts:?}");
        for (to, verdict, because) in &answers {
            if verdict == "COMPATIBLE" {
                assert!(because.contains("checker's own comparison"), "{to}: {because}");
            }
        }
        let extra = &answers.last().unwrap().2;
        assert!(
            extra.contains("`extra`") && extra.contains("E0210") && extra.contains("TS2353"),
            "{extra}"
        );
        assert!(!answers[0].2.contains("TS2353"), "{}", answers[0].2);
    }

    /// The false `WILL_FAIL` the call cell gave since G228. `tx(v)` passes a
    /// structural record holding an imported `Order` where `{ o: Order }` is
    /// declared, and the cell said a replacement the comparison refuses is
    /// E0211 here. Under 0.1.125 the comparison did not refuse
    /// `{ o: Other }`: the record arm compared the field through a function
    /// that reads no declaration, so the edit drew nothing under
    /// `glyph check --no-tsc` and only `tsc` refused it (TS2345). The field is
    /// compared through the whole relation now, so the cell's claim holds:
    /// made on purpose here, the edit is E0211 at the call.
    #[test]
    fn a_record_cell_that_claims_will_fail_is_held_to_the_edit() {
        let root = tmp_root();
        std::fs::write(root.join("package.json"), "{\"name\":\"i\",\"glyph\":{}}").unwrap();
        let lib = "module lib\npub type Order = { id: string, }\npub type Other = { code: number, }\n\
                   pub fn mk() -> Order {\n  return { id: \"x\", }\n}\n";
        let main = "module main\nimport lib { Order, Other, mk }\n\
                    pub fn tx(x: { o: Order, }) -> number {\n  return 1\n}\n\
                    pub fn go() -> number {\n  let o: Order = mk()\n  let v = { o: o, }\n  \
                    return tx(v)\n}\n";
        write(&root, "lib.glyph", lib);
        write(&root, "main.glyph", main);
        let mut server = Server::new(root.clone());
        let e = entry_at(
            &impact(
                &mut server,
                json!({ "entity": "main::tx", "change": { "kind": "change_signature_type" } }),
            ),
            8,
        );
        assert_eq!(e["verdict"], "WILL_FAIL", "{e}");
        assert_eq!(e["diagnostic"], "E0211", "{e}");
        write(&root, "main.glyph", &edited(main, "tx(x: { o: Order, })", "tx(x: { o: Other, })"));
        assert_eq!(
            diagnostics_at(&root, "main.glyph"),
            vec![(8, "E0211".to_string())],
            "the cell claimed E0211 at the call under this edit"
        );
    }

    /// G234, the same agreement on a string-literal union. The impact table
    /// said the checker had no rule comparing a `Mode` argument against a
    /// `Mode` parameter while `glyph_assignable` said `COMPATIBLE` about the
    /// same pairing, which is two tools answering differently about one fact.
    /// Six cells asserted here in both verdict directions, each read off the
    /// relation rather than off a sentence in the table.
    #[test]
    fn impact_and_assignable_agree_on_a_string_literal_union() {
        let root = tmp_root();
        std::fs::write(root.join("package.json"), "{\"name\":\"i\",\"glyph\":{}}").unwrap();
        write(
            &root,
            "modes.glyph",
            "module modes\npub type Mode = \"read\" | \"write\"\npub type Wide = \"read\" | \"write\" | \"exec\"\n",
        );
        write(
            &root,
            "api.glyph",
            "module api\nimport modes { Mode, Wide }\n\
             pub type Local = \"read\" | \"write\"\n\
             pub fn takes_imported(m: Mode) -> string {\n  return m\n}\n\
             pub fn calls_same(m: Mode) -> string {\n  return takes_imported(m)\n}\n\
             pub fn calls_wide(w: Wide) -> string {\n  return takes_imported(w)\n}\n\
             pub fn takes_local(l: Local) -> string {\n  return l\n}\n\
             pub fn calls_local_ok(l: Local) -> string {\n  return takes_local(l)\n}\n\
             pub fn calls_local_number(n: int) -> string {\n  return takes_local(n)\n}\n\
             pub fn takes_string(s: string) -> string {\n  return s\n}\n\
             pub fn calls_string(l: Local) -> string {\n  return takes_string(l)\n}\n\
             pub fn calls_unknown(u: unknown) -> string {\n  return takes_local(u)\n}\n",
        );
        let mut server = Server::new(root.clone());
        let cells = [
            // (entity, caller, from, to, the verdict both tools must reach)
            ("api::takes_imported", "api::calls_same", "Mode", "Mode", "WILL_FAIL"),
            ("api::takes_imported", "api::calls_wide", "Wide", "Mode", "WILL_FAIL"),
            ("api::takes_local", "api::calls_local_ok", "Local", "Local", "WILL_FAIL"),
            ("api::takes_local", "api::calls_local_number", "int", "Local", "WILL_FAIL"),
            ("api::takes_string", "api::calls_string", "Local", "string", "WILL_FAIL"),
            // G325, D65: `unknown` is refused where a literal union is
            // declared, and the cell names that rule rather than the
            // literal-set one.
            ("api::takes_local", "api::calls_unknown", "unknown", "Local", "WILL_FAIL"),
        ];
        for (entity, caller, from, to, want) in cells {
            let answer = impact(
                &mut server,
                json!({ "entity": entity, "change": { "kind": "change_signature_type" } }),
            );
            let entry = answer["impact"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["entity"] == caller && e["relation"] == "CALLS")
                .cloned()
                .unwrap_or_else(|| panic!("no CALLS entry for `{caller}` in {answer}"));
            let cell = entry["arguments"][0]["verdict"].as_str().unwrap_or_default().to_string();
            assert_eq!(cell, want, "cell for `{from}` into `{to}`: {entry}");
            let because = entry["arguments"][0]["because"].as_str().unwrap_or_default();
            let rule = match from {
                "unknown" => "assignable only to `unknown` (D65)",
                _ => "literal set",
            };
            assert!(because.contains(rule), "the rule the cell ran is unnamed: {entry}");
            let (assignable, is_error) = call_on(
                &mut server,
                "glyph_assignable",
                json!({ "path": "api.glyph", "from": from, "to": to }),
            );
            assert!(!is_error, "{assignable}");
            let pairing = assignable["verdict"].as_str().unwrap_or_default();
            let expected = match pairing {
                "COMPATIBLE" | "WILL_FAIL" => "WILL_FAIL",
                other => other,
            };
            assert_eq!(
                cell, expected,
                "`glyph_impact` says {cell} and `glyph_assignable` says {pairing} about \
                 `{from}` into `{to}`"
            );
        }
    }

    /// A `WILL_FAIL` site says what the verdict means at a site, and every
    /// argument under it carries the same verdict, because one meaning runs
    /// across the whole table: an argument whose pairing the relation reads in
    /// full is `WILL_FAIL`, whether the cell states the rule or runs it.
    #[test]
    fn a_will_fail_site_gives_its_own_reason_rather_than_its_arguments() {
        let entry = signature_call_entry(
            "module api\npub fn f(xs: Array<number>) -> number {\n  return xs.length\n}\n\
             pub fn g() -> number {\n  let a: Array<number> = [1, 2]\n  return f(a)\n}\n",
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
        let args = entry["arguments"].as_array().unwrap_or_else(|| panic!("{entry}"));
        assert_eq!(args[0]["verdict"], "WILL_FAIL", "{entry}");
        let site = entry["because"].as_str().unwrap_or_else(|| panic!("{entry}"));
        let argument = args[0]["because"].as_str().unwrap_or_else(|| panic!("{entry}"));
        assert_ne!(site, argument, "the site's reason is not the argument's");
        assert!(
            site.starts_with("every argument at this site is paired"),
            "the site says what its own verdict means: {site}"
        );
        assert!(
            site.contains(argument),
            "each pairing's own reading is still there: {site}"
        );
    }

    /// `change_signature_type` names no target type, so no argument under it
    /// is `SAFE` and the word appears nowhere in the answer.
    ///
    /// The three call sites are the 0.1.123 review's: a written literal, a
    /// `string`-typed binding, and a second written literal, all against
    /// `f(s: string)`. All three break identically if `string` becomes
    /// `number`, and 0.1.123 reported the two literals `SAFE` and the binding
    /// `WILL_FAIL`, so an agent planning that edit would have repaired one
    /// site of three.
    #[test]
    fn no_argument_under_a_signature_type_change_is_safe() {
        let root = tmp_root();
        write(
            &root,
            "api.glyph",
            "module api\npub fn f(s: string) -> string {\n  return s\n}\n\
             pub fn a() -> string {\n  return f(\"x\")\n}\n\
             pub fn b(s: string) -> string {\n  return f(s)\n}\n\
             pub fn c() -> string {\n  return f(\"y\")\n}\n",
        );
        let (answer, is_error) = call(
            &root,
            "glyph_impact",
            json!({ "entity": "api::f", "change": { "kind": "change_signature_type" } }),
        );
        assert!(!is_error, "{answer}");
        let mut seen = 0;
        for entry in answer["impact"].as_array().unwrap_or_else(|| panic!("{answer}")) {
            let Some(args) = entry["arguments"].as_array() else {
                continue;
            };
            if args.is_empty() {
                continue;
            }
            seen += 1;
            assert_eq!(entry["verdict"], "WILL_FAIL", "{entry}");
            assert_eq!(args[0]["verdict"], "WILL_FAIL", "{entry}");
        }
        assert_eq!(seen, 3, "three call sites were expected: {answer}");
        assert!(
            !answer.to_string().contains("SAFE"),
            "a verdict this change cannot prove is still in the answer: {answer}"
        );
    }

    /// A site is the weakest of its arguments. One compared pairing (a string
    /// literal against `string`) beside one the checker has no rule for (a
    /// number literal against the empty record `Blank`, the exclusion) is
    /// UNDETERMINED, with both arguments read. Run against the checker: the
    /// program compiles.
    #[test]
    fn signature_type_site_is_the_weakest_of_its_arguments() {
        let entry = signature_call_entry(
            "module api\npub type Blank = { }\n\
             pub fn f(s: string, b: Blank) -> string {\n  return s\n}\n\
             pub fn g(t: string) -> string {\n  return f(t, 3)\n}\n",
            "api::f",
            "api::g",
        );
        assert_eq!(entry["verdict"], "UNDETERMINED", "{entry}");
        let args = entry["arguments"].as_array().unwrap_or_else(|| panic!("{entry}"));
        assert_eq!(args.len(), 2, "{entry}");
        assert_eq!(args[0]["verdict"], "WILL_FAIL", "{entry}");
        assert_eq!(args[1]["verdict"], "UNDETERMINED", "{entry}");
        for arg in args {
            assert!(arg["because"].as_str().is_some_and(|w| !w.is_empty()), "{arg}");
        }
    }

    /// A function read as a value is NOT_INDEXED under this change, as under
    /// `change_arity`: nothing compares a function value's parameter types
    /// against the type its use context expects. The CALLS search names the
    /// class it does not hold either: a return-type change reaching the typed
    /// position a call's result flows into.
    #[test]
    fn signature_type_value_read_is_not_indexed_and_the_return_class_is_named() {
        let root = tmp_root();
        std::fs::write(root.join("package.json"), "{\"name\":\"i\",\"glyph\":{}}").unwrap();
        write(
            &root,
            "api.glyph",
            "module api\npub fn width(n: number) -> number {\n  return n * 2\n}\n\
             pub fn called() -> number {\n  return width(3)\n}\n\
             pub const sizer: fn(number) -> number = width\n",
        );
        let mut server = Server::new(root.clone());
        let answer = impact(
            &mut server,
            json!({ "entity": "api::width", "change": { "kind": "change_signature_type" } }),
        );
        assert_eq!(
            verdicts(&answer),
            BTreeMap::from([
                ("api::called".to_string(), "WILL_FAIL".to_string()),
                ("api::sizer".to_string(), "NOT_INDEXED".to_string()),
            ]),
            "{answer}"
        );
        let searches = answer["searches"].as_array().unwrap();
        let calls = searches.iter().find(|s| s["relation"] == "CALLS").unwrap();
        assert!(
            calls["not_indexed"].to_string().contains("return"),
            "the return-type class is unnamed on the CALLS search: {calls}"
        );
        let references = searches.iter().find(|s| s["relation"] == "REFERENCES").unwrap();
        assert!(
            !references["not_indexed"].as_array().unwrap().is_empty(),
            "{references}"
        );
        // No search says the kind is unanswerable any more.
        for search in searches {
            assert!(
                !search["not_indexed"].to_string().contains("every one of them is reported"),
                "{search}"
            );
        }
    }

    /// A hop past the first is answered, not refused. The carrier is exact at
    /// hop 1 and empty at hop 2, so the answer is the hop-1 answer plus the
    /// question that would be exact, as a field a program can read.
    #[test]
    fn a_deeper_request_is_answered_with_the_next_question() {
        let root = impact_root_with(IMPACT_CELLS, IMPACT_SITES);
        let mut server = Server::new(root.clone());

        let args = json!({ "entity": "cells::Cell", "change": { "kind": "add_variant", "variant": "Dash" } });
        let one = impact(&mut server, args.clone());
        let mut deeper = args;
        deeper["depth"] = json!(2);
        let two = impact(&mut server, deeper);

        assert_eq!(two["impact"], one["impact"], "the deeper answer is a different answer");
        assert_eq!(two["depth_requested"], 2, "{two}");
        assert_eq!(two["depth_answered"], 1, "{two}");
        assert!(one.get("next_query").is_none(), "hop 1 names a next question: {one}");
        assert_eq!(two["next_query"]["tool"], "glyph_impact", "{two}");
        assert_eq!(two["next_query"]["roots"], json!(["sites::exhaustive"]), "{two}");
        assert!(
            two["next_query"]["why"].as_str().unwrap_or_default().contains("hop 2"),
            "{two}"
        );
    }

    /// No edit named, no verdict. Without one the answer would be a lookup
    /// wearing a new name, and the refusal says so rather than returning every
    /// site as a bare reference.
    #[test]
    fn a_consequence_needs_an_edit_and_the_kinds_are_closed() {
        let root = impact_root_with(IMPACT_CELLS, IMPACT_SITES);
        let mut server = Server::new(root.clone());

        let missing = impact_refused(&mut server, json!({ "entity": "cells::Cell" }));
        assert!(missing.contains("`change` is required"), "{missing}");
        for kind in [
            "add_variant",
            "remove_variant",
            "rename",
            "change_arity",
            "change_signature_type",
            "remove",
        ] {
            assert!(missing.contains(kind), "`{kind}` is unlisted: {missing}");
        }

        let unknown = impact_refused(
            &mut server,
            json!({ "entity": "cells::Cell", "change": { "kind": "reticulate" } }),
        );
        assert!(unknown.contains("closed"), "{unknown}");

        // A field the kind does not take is a malformed request, not an
        // ignored key: an argument read and dropped answers a different
        // question from the one asked.
        let extra = impact_refused(
            &mut server,
            json!({ "entity": "sites::exhaustive", "change": { "kind": "rename", "to": "renamed" } }),
        );
        assert!(extra.contains("`change.to`"), "{extra}");
    }

    /// The change has to fit the entity. A variant belongs to a union, and a
    /// signature belongs to something that has one.
    #[test]
    fn a_change_the_entity_cannot_carry_is_refused() {
        let root = impact_root_with(IMPACT_CELLS, IMPACT_SITES);
        let mut server = Server::new(root.clone());

        let not_a_union = impact_refused(
            &mut server,
            json!({ "entity": "sites::exhaustive", "change": { "kind": "add_variant", "variant": "Dash" } }),
        );
        assert!(not_a_union.contains("tagged union"), "{not_a_union}");

        let no_signature = impact_refused(
            &mut server,
            json!({ "entity": "cells::Cell", "change": { "kind": "change_arity" } }),
        );
        assert!(no_signature.contains("signature"), "{no_signature}");

        // A name the union already has is not the edit it looks like.
        let already = impact_refused(
            &mut server,
            json!({ "entity": "cells::Cell", "change": { "kind": "add_variant", "variant": "Blank" } }),
        );
        assert!(already.contains("already a variant"), "{already}");

        // And a name it does not have cannot be removed from it.
        let absent = impact_refused(
            &mut server,
            json!({ "entity": "cells::Cell", "change": { "kind": "remove_variant", "variant": "Dash" } }),
        );
        assert!(absent.contains("not a variant"), "{absent}");
    }

    /// An entity the project does not declare is refused rather than answered
    /// with an empty list, which would say nothing names it.
    #[test]
    fn an_entity_this_project_does_not_declare_is_refused() {
        let root = impact_root_with(IMPACT_CELLS, IMPACT_SITES);
        let mut server = Server::new(root.clone());

        let no_module = impact_refused(
            &mut server,
            json!({ "entity": "nowhere::Cell", "change": { "kind": "rename" } }),
        );
        assert!(no_module.contains("no file of this project"), "{no_module}");

        let no_name = impact_refused(
            &mut server,
            json!({ "entity": "cells::Missing", "change": { "kind": "rename" } }),
        );
        assert!(no_name.contains("declares no top-level name"), "{no_name}");

        let not_an_identity = impact_refused(
            &mut server,
            json!({ "entity": "Cell", "change": { "kind": "rename" } }),
        );
        assert!(not_an_identity.contains("module::name"), "{not_an_identity}");
    }

    /// `relations` narrows the answer to part of the carrier, and a relation
    /// the change does not carry along is an error rather than an empty list:
    /// an empty list would say the relationship does not hold.
    #[test]
    fn relations_narrows_the_carrier_and_refuses_what_it_does_not_hold() {
        let root = impact_root_with(IMPACT_CELLS, IMPACT_SITES);
        let mut server = Server::new(root.clone());

        let narrowed = impact(
            &mut server,
            json!({
                "entity": "cells::Cell",
                "change": { "kind": "remove_variant", "variant": "Blank" },
                "relations": ["MATCH_SITES"]
            }),
        );
        let ids: Vec<&str> = narrowed["searches"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|s| s["id"].as_str())
            .collect();
        assert_eq!(ids, vec!["MATCH_SITES:cells::Cell"], "{narrowed}");

        let refused = impact_refused(
            &mut server,
            json!({
                "entity": "cells::Cell",
                "change": { "kind": "add_variant", "variant": "Dash" },
                "relations": ["FIELD_ACCESS"]
            }),
        );
        assert!(refused.contains("FIELD_ACCESS"), "{refused}");

        let outside = impact_refused(
            &mut server,
            json!({
                "entity": "cells::Cell",
                "change": { "kind": "add_variant", "variant": "Dash" },
                "relations": ["MENTIONS"]
            }),
        );
        assert!(outside.contains("is not a relation"), "{outside}");
    }

    /// Removing a variant runs two searches from two subjects, and the same
    /// declaration can appear under both. The entry says which search put it
    /// there, so the two are not one claim counted twice.
    #[test]
    fn removing_a_variant_reads_the_union_and_the_name_apart() {
        let root = impact_root_with(IMPACT_CELLS, IMPACT_SITES);
        let mut server = Server::new(root.clone());

        let answer = impact(
            &mut server,
            json!({ "entity": "cells::Cell", "change": { "kind": "remove_variant", "variant": "Blank" } }),
        );
        let mut seen: Vec<(&str, &str, &str)> = answer["impact"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                (
                    e["entity"].as_str().unwrap_or("<module level>"),
                    e["relation"].as_str().unwrap_or("<none>"),
                    e["verdict"].as_str().unwrap_or_default(),
                )
            })
            .collect();
        seen.sort_unstable();
        assert_eq!(
            seen,
            vec![
                ("<module level>", "REFERENCES", "WILL_FAIL"),
                ("sites::absorbing", "MATCH_SITES", "SAFE"),
                ("sites::exhaustive", "MATCH_SITES", "WILL_FAIL"),
                ("sites::exhaustive", "REFERENCES", "WILL_FAIL"),
            ],
            "{answer}"
        );
        // Two codes are possible for a name that goes away, so none is
        // claimed: E0103 in a module that names it directly, E0105 at an
        // importing module's import line.
        let gone = answer["impact"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["relation"] == "REFERENCES")
            .unwrap();
        assert!(gone["diagnostic"].is_null(), "{gone}");
        assert!(
            gone["diagnostic_absent"].as_str().unwrap_or_default().contains("E0105"),
            "{gone}"
        );
    }

    /// The description is the only thing a caller reads before it acts on a
    /// verdict, so every word the answer can carry has to be in it.
    #[test]
    fn the_impact_tool_says_what_its_verdicts_mean() {
        let mut server = Server::new(tmp_root());
        let list = handle(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            &mut server,
        )
        .unwrap();
        let spec = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "glyph_impact")
            .expect("missing glyph_impact")
            .clone();
        assert_eq!(spec["inputSchema"]["required"], json!(["entity", "change"]), "{spec}");
        let described = spec["description"].as_str().unwrap();
        for word in [
            "WILL_FAIL",
            "ABSORBS",
            "SAFE",
            "UNDETERMINED",
            "NOT_INDEXED",
            "add_variant",
            "remove_variant",
            "rename",
            "change_arity",
            "change_signature_type",
            "remove",
        ] {
            assert!(described.contains(word), "`{word}` is undescribed: {described}");
        }
        // Coverage is per search, and the description has to say so, or a
        // caller looks for a total that deliberately is not there.
        assert!(described.contains("per search"), "{described}");
        // The per-cell rules, the deeper-depth answer and the codes each
        // verdict raises are the manual's half of the same contract. They are
        // too long to spend from every session's budget, and losing them is
        // not the alternative.
        let manual = tool_manual()["tools"]["glyph_impact"]["answer"]
            .as_str()
            .expect("glyph_impact has a manual entry")
            .to_string();
        for word in ["next_query", "E0211", "G201", "per search"] {
            assert!(manual.contains(word), "`{word}` is undescribed: {manual}");
        }
    }
    /// The new tool has to be in the field that reaches a model before it has
    /// listed anything. A tool nothing points at is a tool an agent finds
    /// after it has already edited.
    #[test]
    fn the_instructions_name_the_impact_tool() {
        let mut server = Server::new(tmp_root());
        let init = handle(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            &mut server,
        )
        .unwrap();
        let instructions = init["result"]["instructions"].as_str().unwrap_or_default();
        // The instructions point at the tool and name the verdict that nothing
        // else will tell you about. The whole verdict vocabulary is one hop
        // away, in the tool's own description, rather than spent from every
        // session whether or not a tool is called.
        for word in ["glyph_impact", "ABSORBS", "glyph llms"] {
            assert!(instructions.contains(word), "`{word}` is missing: {instructions}");
        }
        let described = tool_specs()
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "glyph_impact")
            .expect("missing glyph_impact")["description"]
            .as_str()
            .unwrap()
            .to_string();
        for word in ["WILL_FAIL", "ABSORBS", "SAFE", "UNDETERMINED", "NOT_INDEXED"] {
            assert!(described.contains(word), "`{word}` is missing: {described}");
        }
    }

    // -----------------------------------------------------------------------
    // glyph_symbol
    // -----------------------------------------------------------------------

    /// The three-module shape the agent-surface audit probed: a tagged union
    /// with one payload variant, a record, an interface, a function with an
    /// `@example`, and a consumer that imports across the boundary.
    const SHOP_ORDERS: &str = "module orders\n\
        \n\
        pub type OrderStatus =\n\
        \x20 | Pending\n\
        \x20 | Paid({ transaction_id: string })\n\
        \x20 | Cancelled\n\
        \n\
        pub type Order = {\n\
        \x20 id: string,\n\
        \x20 status: OrderStatus,\n\
        \x20 total: number,\n\
        }\n\
        \n\
        pub type Status = OrderStatus\n\
        \n\
        pub interface Describable {\n\
        \x20 fn describe() -> string\n\
        }\n\
        \n\
        @example create(\"a-1\").total == 0\n\
        pub fn create(id: string) -> Order {\n\
        \x20 let o: Order = {\n\
        \x20   id: id,\n\
        \x20   status: Pending,\n\
        \x20   total: 0,\n\
        \x20 }\n\
        \x20 return o\n\
        }\n\
        \n\
        fn label(s: OrderStatus) -> string {\n\
        \x20 match s {\n\
        \x20   Pending => \"pending\",\n\
        \x20   Paid({ transaction_id }) => transaction_id,\n\
        \x20   Cancelled => \"cancelled\",\n\
        \x20 }\n\
        }\n";

    const SHOP_CHECKOUT: &str = "module checkout\n\
        \n\
        import orders { Order, create }\n\
        \n\
        pub fn open_order(id: string) -> Order {\n\
        \x20 return create(id)\n\
        }\n";

    fn shop_root() -> PathBuf {
        let root = tmp_root();
        write(&root, "orders.glyph", SHOP_ORDERS);
        write(&root, "checkout.glyph", SHOP_CHECKOUT);
        root
    }

    fn symbol(root: &Path, entity: &str) -> Value {
        let (value, is_error) = call(root, "glyph_symbol", json!({ "entity": entity }));
        assert!(!is_error, "{entity}: {value}");
        value
    }

    /// The prelude's names are keyed by the stdlib module that declares them
    /// (G231), so `glyph_symbol` describes them with the variants the checker
    /// counts exhaustiveness against, and `path`/`range` carry the reason
    /// there is no file rather than being left out.
    #[test]
    fn a_prelude_declaration_is_described_under_its_stdlib_module() {
        let root = shop_root();
        let value = symbol(&root, "std/result::Result");
        assert_paired(&value);
        assert_eq!(value["kind"], "union", "{value}");
        assert_eq!(value["module"], "std/result", "{value}");
        assert_eq!(value["generics"], json!(["T", "E"]), "{value}");
        assert_eq!(value["type"], "Result<T, E>", "{value}");
        assert_eq!(value["exhaustive_match"], true, "{value}");
        assert_eq!(
            value["variants"],
            json!([
                { "name": "Ok", "payload": "T", "payload_absent": null, "construct": "Ok(T)", "construct_absent": null },
                { "name": "Err", "payload": "E", "payload_absent": null, "construct": "Err(E)", "construct_absent": null },
            ]),
            "{value}"
        );
        assert!(value["path"].is_null(), "{value}");
        assert!(
            value["path_absent"].as_str().is_some_and(|s| s.contains("TypeScript")),
            "the absent path says why there is no Glyph source: {value}"
        );

        // A variant of one keys under the same module and points at its owner.
        let ok = symbol(&root, "std/result::Ok");
        assert_eq!(ok["kind"], "variant", "{ok}");
        assert_eq!(ok["owner"], "std/result::Result", "{ok}");
        assert_eq!(ok["construct"], "Ok(T)", "{ok}");
        assert!(ok["exhaustive_match"].is_null(), "{ok}");

        // A stdlib union reached through a namespace prints with the dot and
        // keys without it.
        let kind = symbol(&root, "std/fs::ErrorKind");
        assert_eq!(kind["kind"], "union", "{kind}");
        assert_eq!(
            kind["variants"][5],
            json!({
                "name": "Other",
                "payload": "{ code: string }",
                "payload_absent": null,
                "construct": "Other({ code: string })",
                "construct_absent": null,
            }),
            "{kind}"
        );
    }

    /// The three tools that take an entity answer the same string.
    ///
    /// `glyph_symbol` answers `std/result::Result` and an `E0200` over the
    /// prelude `Result` hands that string over in `cause`, so it reaches
    /// `glyph_impact` and `glyph_dependencies`. They used to answer "no file of
    /// this project is module `std/result`", which is the sentence G231 made
    /// obsolete and which reads as a typo rather than as the real answer.
    #[test]
    fn a_stdlib_entity_is_refused_by_a_reason_that_names_the_stdlib() {
        let root = shop_root();
        let mut server = Server::new(root.clone());
        for change in [
            json!({ "kind": "add_variant", "variant": "Pending" }),
            json!({ "kind": "remove_variant", "variant": "Ok" }),
            json!({ "kind": "rename" }),
            json!({ "kind": "remove" }),
        ] {
            let (message, is_error) = call_raw(
                &mut server,
                "glyph_impact",
                json!({ "entity": "std/result::Result", "change": change }),
            );
            assert!(is_error, "{message}");
            assert!(
                message.contains("cannot change a union the compiler declares"),
                "{message}"
            );
            assert!(!message.contains("no file of this project"), "{message}");
        }

        // A stdlib function is not a union, and its refusal says what it is
        // instead of reaching for the union sentence.
        let (message, is_error) = call_raw(
            &mut server,
            "glyph_impact",
            json!({
                "entity": "std/array::filter",
                "change": { "kind": "change_signature_type" },
            }),
        );
        assert!(is_error, "{message}");
        assert!(message.contains("stdlib"), "{message}");
        assert!(message.contains("stdlib signature tables"), "{message}");
        assert!(!message.contains("no file of this project"), "{message}");

        let (message, is_error) = call_raw(
            &mut server,
            "glyph_dependencies",
            json!({ "entity": "std/result::Result" }),
        );
        assert!(is_error, "{message}");
        assert!(message.contains("no Glyph source"), "{message}");
        assert!(message.contains("glyph_exports --module std/result"), "{message}");
        assert!(!message.contains("no file of this project"), "{message}");
    }

    /// A stdlib export the checker holds a signature for answers with it.
    ///
    /// The 0.1.123 review found `glyph_symbol` telling an agent the checker
    /// models no declaration for `std/array::filter` while the same binary
    /// published `fn(Array<T>, fn(T) -> bool) -> Array<T>` for it in
    /// `glyph llms --json` and raised `E0211` on `array.filter(xs, 3)`. Both
    /// halves are asserted here: the export with a signature carries it, and
    /// the export with none says so without claiming the checker cannot read
    /// the stdlib.
    #[test]
    fn a_modeled_stdlib_export_carries_the_checkers_own_signature() {
        let root = shop_root();
        let value = symbol(&root, "std/array::filter");
        assert_paired(&value);
        assert_eq!(value["kind"], "function", "{value}");
        assert_eq!(
            value["type"], "fn(Array<T>, fn(T) -> bool) -> Array<T>",
            "{value}"
        );
        assert_eq!(value["returns"], "Array<T>", "{value}");
        assert_eq!(value["async"], false, "{value}");
        assert_eq!(value["generics"], json!(["T"]), "{value}");
        let params = value["parameters"].as_array().expect("parameters");
        assert_eq!(params.len(), 2, "{value}");
        assert_eq!(params[0]["type"], "Array<T>", "{value}");
        assert_eq!(params[1]["type"], "fn(T) -> bool", "{value}");

        // The same signature, out of the same table, on the module's export
        // list, so the two surfaces cannot say different things about it.
        let (exports, is_error) = call(
            &root,
            "glyph_exports",
            json!({ "module": "std/array" }),
        );
        assert!(!is_error, "{exports}");
        let filter = exports["exports"]
            .as_array()
            .expect("exports")
            .iter()
            .find(|e| e["name"] == "filter")
            .expect("std/array exports filter")
            .clone();
        assert_eq!(filter["kind"], "function", "{filter}");
        assert_eq!(
            filter["signature"], "fn(Array<T>, fn(T) -> bool) -> Array<T>",
            "{filter}"
        );
    }

    /// A parameter the table leaves `unknown` renders `?`, and a `?` is
    /// neither a type nor an absence. The parameter says which it is.
    ///
    /// `std/array::push` is the example because its second parameter is the
    /// one the table deliberately holds back: the TypeScript says `T`, and a
    /// second slot for a name the unifier has already bound would pin it to
    /// the first argument's element type.
    #[test]
    fn a_partly_modeled_stdlib_signature_says_which_parameter_is_unknown() {
        let root = shop_root();
        let value = symbol(&root, "std/array::push");
        assert_paired(&value);
        assert_eq!(value["kind"], "function", "{value}");
        assert_eq!(value["type"], "fn(Array<T>, ?) -> Array<T>", "{value}");
        assert_eq!(value["returns"], "Array<T>", "{value}");
        let params = value["parameters"].as_array().expect("parameters");
        assert_eq!(params.len(), 2, "{value}");
        assert_eq!(params[0]["type"], "Array<T>", "{value}");
        assert!(params[1]["type"].is_null(), "{value}");
        assert!(
            params[1]["type_absent"]
                .as_str()
                .is_some_and(|s| s.contains("lowered no type")),
            "a `?` parameter says why it is absent: {value}"
        );
    }

    /// An export the compiler models neither a declaration nor a signature for
    /// says that, and does not say the checker cannot read the stdlib.
    #[test]
    fn an_unmodeled_stdlib_export_says_what_is_missing_and_no_more() {
        let root = shop_root();
        let value = symbol(&root, "std/log::info");
        assert_paired(&value);
        assert!(value["kind"].is_null(), "{value}");
        assert!(value["type"].is_null(), "{value}");
        let why = value["kind_absent"].as_str().expect("a reason");
        assert!(
            why.contains("models neither a declaration nor a signature"),
            "{why}"
        );
        assert!(
            why.contains("stdlib signature tables"),
            "the reason names the tables that hold the signatures: {why}"
        );
        assert!(
            !why.contains("does not read"),
            "the reason must not say the checker does not read the stdlib: {why}"
        );
    }

    /// A stdlib module answers for what it exports and nothing else. The
    /// refusal lists the surface, which is the same set E0105 prints.
    #[test]
    fn a_name_a_stdlib_module_does_not_export_is_refused_with_its_surface() {
        let root = shop_root();
        let mut server = Server::new(root.clone());
        let (message, is_error) = call_raw(
            &mut server,
            "glyph_symbol",
            json!({ "entity": "std/result::nope" }),
        );
        assert!(is_error, "{message}");
        assert!(message.contains("std/result"), "{message}");
        assert!(message.contains("Err"), "the refusal lists the surface: {message}");
    }

    /// An export the checker models no declaration for is reported with a null
    /// kind and the reason, rather than a kind guessed from its spelling.
    #[test]
    fn a_stdlib_export_with_no_modelled_declaration_says_so() {
        let root = shop_root();
        let value = symbol(&root, "std/result::all");
        assert_paired(&value);
        assert!(value["kind"].is_null(), "{value}");
        assert!(
            value["kind_absent"].as_str().is_some_and(|s| s.contains("std/result")),
            "the absent kind names the module it asked: {value}"
        );
    }

    /// `glyph_exports` answers for a stdlib module from the resolver's own
    /// export set, under the identity each name is keyed by.
    #[test]
    fn a_stdlib_modules_export_surface_is_answered() {
        let root = shop_root();
        let (value, is_error) = call(&root, "glyph_exports", json!({ "module": "std/result" }));
        assert!(!is_error, "{value}");
        let names: Vec<&str> = value["exports"]
            .as_array()
            .expect("an export list")
            .iter()
            .map(|e| e["entity"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(
            names,
            vec![
                "std/result::Err",
                "std/result::Ok",
                "std/result::Result",
                "std/result::all",
            ],
            "{value}"
        );
        assert!(value["path"].is_null(), "{value}");
        assert!(value["path_absent"].is_string(), "{value}");
    }

    /// A position on a prelude name addresses the declaration the prelude
    /// re-exports. It used to address nothing.
    #[test]
    fn a_position_on_a_prelude_name_describes_its_stdlib_declaration() {
        let root = tmp_root();
        write(
            &root,
            "a.glyph",
            "module a\npub fn ok() -> Result<int, string> {\n  return Ok(1)\n}\n",
        );
        let mut server = Server::new(root.clone());
        let (value, is_error) = call_on(
            &mut server,
            "glyph_symbol",
            json!({ "path": "a.glyph", "line": 2, "character": 10 }),
        );
        assert!(!is_error, "{value}");
        assert_eq!(value["entity"], "std/result::Ok", "{value}");
        assert_eq!(value["owner"], "std/result::Result", "{value}");

        // The residue the prelude carries and no stdlib module declares still
        // addresses nothing, and the refusal says which names do.
        write(
            &root,
            "b.glyph",
            "module b\npub fn f(xs: Array<int>) -> int {\n  return 0\n}\n",
        );
        let (message, is_error) = call_raw(
            &mut server,
            "glyph_symbol",
            json!({ "path": "b.glyph", "line": 1, "character": 14 }),
        );
        assert!(is_error, "{message}");
        assert!(message.contains("Array"), "{message}");
        assert!(message.contains("std/result"), "the refusal names what does key: {message}");
    }

    /// Every fact in an answer is a pair. A caller checking for a key must
    /// never have to tell "this surface does not report it" apart from "this
    /// symbol has none", so a null value carries a reason and a real value
    /// carries an explicit null beside it.
    fn assert_paired(value: &Value) {
        let obj = value.as_object().unwrap_or_else(|| panic!("{value}"));
        for (key, v) in obj {
            let Some(reason) = obj.get(&format!("{key}_absent")) else {
                continue;
            };
            if v.is_null() {
                assert!(
                    reason.as_str().is_some_and(|s| !s.is_empty()),
                    "`{key}` is null and `{key}_absent` says nothing: {value}"
                );
            } else {
                assert!(
                    reason.is_null(),
                    "`{key}` is answered and `{key}_absent` also speaks: {value}"
                );
            }
        }
    }

    #[test]
    fn symbol_describes_a_record() {
        let root = shop_root();
        let value = symbol(&root, "orders::Order");
        assert_paired(&value);
        assert_eq!(value["kind"], "record", "{value}");
        assert_eq!(value["entity"], "orders::Order", "{value}");
        assert_eq!(value["module"], "orders", "{value}");
        assert_eq!(value["pub"], true, "{value}");
        assert_eq!(value["path"], "orders.glyph", "{value}");
        assert_eq!(
            value["type"], "{ id: string, status: OrderStatus, total: number }",
            "{value}"
        );
        let fields = value["fields"].as_array().unwrap();
        assert_eq!(fields.len(), 3, "{value}");
        assert_eq!(fields[0]["name"], "id", "{value}");
        assert_eq!(fields[0]["type"], "string", "{value}");
        assert_eq!(fields[0]["optional"], false, "{value}");
        assert_eq!(fields[1]["type"], "OrderStatus", "{value}");
        // A record has no variants and no construction syntax of its own, and
        // both say so rather than coming back empty.
        assert!(value["variants"].is_null(), "{value}");
        assert!(
            value["construct_absent"]
                .as_str()
                .unwrap()
                .contains("bare object literal"),
            "{value}"
        );
        assert_eq!(value["exhaustive_match"], false, "{value}");
    }

    /// The failure this closes: an agent handed the bare name `Paid` writes
    /// `Paid("tx_1")` and gets a diagnostic instead of a program.
    #[test]
    fn symbol_describes_a_union_with_construction_syntax() {
        let root = shop_root();
        let value = symbol(&root, "orders::OrderStatus");
        assert_paired(&value);
        assert_eq!(value["kind"], "union", "{value}");
        assert_eq!(
            value["type"], "Pending | Paid({ transaction_id: string }) | Cancelled",
            "{value}"
        );
        let variants = value["variants"].as_array().unwrap();
        assert_eq!(variants.len(), 3, "{value}");
        assert_eq!(variants[0]["name"], "Pending", "{value}");
        assert!(variants[0]["payload"].is_null(), "{value}");
        assert_eq!(variants[0]["construct"], "Pending", "{value}");
        assert_eq!(variants[1]["name"], "Paid", "{value}");
        assert_eq!(variants[1]["payload"], "{ transaction_id: string }", "{value}");
        assert_eq!(
            variants[1]["construct"], "Paid({ transaction_id: string })",
            "{value}"
        );
        assert_eq!(value["exhaustive_match"], true, "{value}");
        assert!(value["fields"].is_null(), "{value}");
    }

    /// D19: a component written without a return type returns the prelude
    /// `Component`, the type `-> Component` names, so `glyph_symbol` reports
    /// that rather than the `void` a plain unannotated `fn` keeps.
    #[test]
    fn symbol_reports_an_unannotated_component_as_returning_component() {
        let root = tmp_root();
        write(
            &root,
            "ui.glyph",
            "module ui\n\
             pub type Props = { label: string }\n\
             pub component Button(props: Props) {\n\
             \x20 return <button>{props.label}</button>\n\
             }\n\
             pub fn tick() {\n\
             \x20 print(\"x\")\n\
             }\n",
        );
        let value = symbol(&root, "ui::Button");
        assert_paired(&value);
        assert_eq!(value["kind"], "component", "{value}");
        assert_eq!(value["type"], "fn(Props) -> Component", "{value}");
        assert_eq!(value["returns"], "Component", "{value}");
        let tick = symbol(&root, "ui::tick");
        assert_eq!(tick["returns"], "void", "{tick}");
    }

    #[test]
    fn symbol_describes_a_function() {
        let root = shop_root();
        let value = symbol(&root, "orders::create");
        assert_paired(&value);
        assert_eq!(value["kind"], "function", "{value}");
        assert_eq!(value["type"], "fn(string) -> Order", "{value}");
        assert_eq!(value["returns"], "Order", "{value}");
        assert_eq!(value["async"], false, "{value}");
        let params = value["parameters"].as_array().unwrap();
        assert_eq!(params.len(), 1, "{value}");
        assert_eq!(params[0]["ordinal"], 1, "{value}");
        assert_eq!(params[0]["name"], "id", "{value}");
        assert_eq!(params[0]["type"], "string", "{value}");
        assert_eq!(params[0]["owned"], false, "{value}");
        // The `@example` is a use of this symbol `glyph check` compiles and
        // runs, which is what makes it worth handing over verbatim.
        assert_eq!(
            value["examples"],
            json!(["create(\"a-1\").total == 0"]),
            "{value}"
        );
    }

    /// An interface reported as `type` is indistinguishable from a record and
    /// its members are nowhere. Both halves are asserted.
    #[test]
    fn symbol_describes_an_interface() {
        let root = shop_root();
        let value = symbol(&root, "orders::Describable");
        assert_paired(&value);
        assert_eq!(value["kind"], "interface", "{value}");
        let members = value["members"].as_array().unwrap();
        assert_eq!(members.len(), 1, "{value}");
        assert_eq!(members[0]["name"], "describe", "{value}");
        assert_eq!(members[0]["kind"], "method", "{value}");
        assert_eq!(members[0]["type"], "fn() -> string", "{value}");
        assert!(value["fields"].is_null(), "{value}");
    }

    #[test]
    fn symbol_describes_a_variant_and_names_its_union() {
        let root = shop_root();
        let value = symbol(&root, "orders::Paid");
        assert_paired(&value);
        assert_eq!(value["kind"], "variant", "{value}");
        assert_eq!(value["owner"], "orders::OrderStatus", "{value}");
        assert_eq!(value["construct"], "Paid({ transaction_id: string })", "{value}");
        // A variant is a constructor, not a type, so the exhaustiveness rule
        // belongs to the union and this answer says which one to ask about.
        assert!(value["exhaustive_match"].is_null(), "{value}");
        assert!(
            value["exhaustive_match_absent"]
                .as_str()
                .unwrap()
                .contains("OrderStatus"),
            "{value}"
        );
    }

    /// A match over an alias for a tagged union **is** exhaustiveness-checked.
    /// Answering `false` here would be the manufactured answer in its most
    /// expensive form: a caller drops an arm believing nothing stops it.
    #[test]
    fn symbol_declines_the_exhaustiveness_rule_for_an_alias() {
        let root = shop_root();
        let value = symbol(&root, "orders::Status");
        assert_paired(&value);
        assert_eq!(value["kind"], "alias", "{value}");
        assert!(value["exhaustive_match"].is_null(), "{value}");
        assert!(
            value["exhaustive_match_absent"]
                .as_str()
                .unwrap()
                .contains("belongs to"),
            "{value}"
        );
    }

    #[test]
    fn symbol_answers_at_a_position() {
        let root = shop_root();
        let line = SHOP_ORDERS
            .lines()
            .position(|l| l.starts_with("pub fn create"))
            .unwrap() as u64;
        let (value, is_error) = call(
            &root,
            "glyph_symbol",
            json!({ "path": "orders.glyph", "line": line, "character": 8 }),
        );
        assert!(!is_error, "{value}");
        assert_eq!(value["entity"], "orders::create", "{value}");
        assert_eq!(value["kind"], "function", "{value}");
    }

    /// A position on an imported name describes the declaration, under the
    /// module that declares it, so the answer does not depend on which file
    /// the cursor was in.
    #[test]
    fn symbol_at_an_imported_name_answers_under_the_declaring_module() {
        let root = shop_root();
        let line = SHOP_CHECKOUT
            .lines()
            .position(|l| l.contains("return create(id)"))
            .unwrap() as u64;
        let (value, is_error) = call(
            &root,
            "glyph_symbol",
            json!({ "path": "checkout.glyph", "line": line, "character": 10 }),
        );
        assert!(!is_error, "{value}");
        assert_eq!(value["entity"], "orders::create", "{value}");
        assert_eq!(value["path"], "orders.glyph", "{value}");
    }

    /// A name the module does not declare is refused. An answer shaped like a
    /// symbol with no fields, no variants and no parameters reads as a symbol
    /// with no shape, which is a different and much stronger claim.
    #[test]
    fn symbol_refuses_a_name_the_module_does_not_declare() {
        let root = shop_root();
        let (text, is_error) = call_raw(
            &mut Server::new(root.clone()),
            "glyph_symbol",
            json!({ "entity": "orders::Nope" }),
        );
        assert!(is_error, "{text}");
        assert!(text.contains("declares no top-level name"), "{text}");
    }

    #[test]
    fn symbol_refuses_an_import_binding() {
        let root = shop_root();
        let (text, is_error) = call_raw(
            &mut Server::new(root.clone()),
            "glyph_symbol",
            json!({ "entity": "checkout::Order" }),
        );
        assert!(is_error, "{text}");
        assert!(text.contains("import binding"), "{text}");
    }

    #[test]
    fn symbol_refuses_the_field_form_and_says_where_a_field_is() {
        let root = shop_root();
        let (text, is_error) = call_raw(
            &mut Server::new(root.clone()),
            "glyph_symbol",
            json!({ "entity": "orders::Order.total" }),
        );
        assert!(is_error, "{text}");
        assert!(text.contains("`fields`"), "{text}");
    }

    #[test]
    fn symbol_refuses_a_position_on_a_local_binding() {
        let root = shop_root();
        let line = SHOP_ORDERS
            .lines()
            .position(|l| l.contains("let o: Order"))
            .unwrap() as u64;
        let (text, is_error) = call_raw(
            &mut Server::new(root.clone()),
            "glyph_symbol",
            json!({ "path": "orders.glyph", "line": line, "character": 6 }),
        );
        assert!(is_error, "{text}");
        assert!(text.contains("file-private binding"), "{text}");
    }

    #[test]
    fn symbol_refuses_two_addresses_at_once() {
        let root = shop_root();
        let (text, is_error) = call_raw(
            &mut Server::new(root.clone()),
            "glyph_symbol",
            json!({ "entity": "orders::create", "path": "orders.glyph", "line": 0, "character": 0 }),
        );
        assert!(is_error, "{text}");
        assert!(text.contains("not both"), "{text}");
    }

    /// An unannotated `const` has its initializer's type (G433), the type its
    /// uses are checked against, so `glyph_symbol` reports it. One whose
    /// initializer the checker cannot type reports none, with the reason.
    #[test]
    fn symbol_reports_an_unannotated_consts_type() {
        let root = tmp_root();
        write(
            &root,
            "k.glyph",
            "module k\npub const LIMIT: int = 10\npub const NAMED = \"x\"\n\
             pub const LOOP_A = LOOP_B\npub const LOOP_B = LOOP_A\n",
        );
        let annotated = symbol(&root, "k::LIMIT");
        assert_paired(&annotated);
        assert_eq!(annotated["kind"], "const", "{annotated}");
        assert_eq!(annotated["type"], "int", "{annotated}");

        let inferred = symbol(&root, "k::NAMED");
        assert_paired(&inferred);
        assert_eq!(inferred["type"], "\"x\"", "{inferred}");

        let undecided = symbol(&root, "k::LOOP_A");
        assert_paired(&undecided);
        assert!(undecided["type"].is_null(), "{undecided}");
        assert!(
            undecided["type_absent"]
                .as_str()
                .unwrap()
                .contains("cannot type"),
            "{undecided}"
        );
    }

    /// A `type` whose body is an `extern_ts` escape is keyed and addressable
    /// and has no shape in Glyph's own type system. Both are reported.
    #[test]
    fn symbol_describes_an_extern_ts_body_as_shapeless() {
        let root = tmp_root();
        write(
            &root,
            "k.glyph",
            "module k\npub type Raw = extern_ts(\"Record<string, unknown>\")\n",
        );
        let value = symbol(&root, "k::Raw");
        assert_paired(&value);
        assert_eq!(value["kind"], "extern-ts", "{value}");
        assert!(value["type"].is_null(), "{value}");
        assert!(value["exhaustive_match"].is_null(), "{value}");
    }

    #[test]
    fn symbol_describes_a_string_literal_union_by_its_values() {
        let root = tmp_root();
        write(&root, "k.glyph", "module k\npub type Tier = \"free\" | \"pro\"\n");
        let value = symbol(&root, "k::Tier");
        assert_paired(&value);
        assert_eq!(value["kind"], "string-literal-union", "{value}");
        assert_eq!(value["literals"], json!(["free", "pro"]), "{value}");
        // Its members are values rather than named constructors, so they are
        // not variants, and a `match` over it is still exhaustiveness-checked.
        assert!(value["variants"].is_null(), "{value}");
        assert_eq!(value["exhaustive_match"], true, "{value}");
    }

    // -----------------------------------------------------------------------
    // G221: glyph_dependencies and glyph_exports
    // -----------------------------------------------------------------------

    fn exports_of(root: &Path, module: &str) -> Value {
        let (value, is_error) = call(root, "glyph_exports", json!({ "module": module }));
        assert!(!is_error, "{module}: {value}");
        value
    }

    fn dependencies_of(root: &Path, entity: &str) -> Value {
        let (value, is_error) = call(root, "glyph_dependencies", json!({ "entity": entity }));
        assert!(!is_error, "{entity}: {value}");
        value
    }

    /// Every edge of a dependencies answer, whatever relation it stands in.
    fn dependency_edges(value: &Value) -> Vec<Value> {
        value["relations"]
            .as_object()
            .unwrap_or_else(|| panic!("no `relations` in {value}"))
            .values()
            .flat_map(|r| r["edges"].as_array().cloned().unwrap_or_default())
            .collect()
    }

    /// The export list is the compiler's own export set, not a second reading
    /// of `pub` here: `fn label` in the fixture is private and stays out,
    /// every `pub` declaration is in, and a `pub` union's variants are in
    /// because the module hoists them.
    #[test]
    fn exports_are_the_compilers_own_export_set() {
        let root = shop_root();
        let value = exports_of(&root, "orders");
        let entries = value["exports"].as_array().unwrap_or_else(|| panic!("{value}"));
        let names: Vec<&str> = entries
            .iter()
            .map(|e| e["name"].as_str().unwrap_or_default())
            .collect();
        for want in [
            "OrderStatus",
            "Pending",
            "Paid",
            "Cancelled",
            "Order",
            "Status",
            "Describable",
            "create",
        ] {
            assert!(names.contains(&want), "`{want}` is not exported: {names:?}");
        }
        assert!(
            !names.contains(&"label"),
            "a private declaration reached the export surface: {names:?}"
        );
        assert!(value["exports_absent"].is_null(), "{value}");
        assert_eq!(value["unindexed"], json!([]), "{value}");

        // Each entry is the `glyph_symbols` entry shape, so an answer composes
        // with the rest of the surface rather than carrying a second
        // vocabulary.
        let create = entries
            .iter()
            .find(|e| e["name"] == "create")
            .unwrap_or_else(|| panic!("{value}"));
        assert_eq!(create["entity"], "orders::create", "{create}");
        assert_eq!(create["module"], "orders", "{create}");
        assert_eq!(create["kind"], "function", "{create}");
        assert_eq!(create["pub"], true, "{create}");
        assert_eq!(create["signature"], "fn(string) -> Order", "{create}");
        assert!(create["location"]["path"].is_string(), "{create}");

        // A variant carries the union it is hoisted out of, the same key
        // `glyph_symbols` puts on one.
        let paid = entries
            .iter()
            .find(|e| e["name"] == "Paid")
            .unwrap_or_else(|| panic!("{value}"));
        assert_eq!(paid["kind"], "variant", "{paid}");
        assert_eq!(paid["container"], "OrderStatus", "{paid}");
    }

    /// A module the project does not hold is refused. An empty list would say
    /// the module exports nothing, which is the stronger claim this surface
    /// must never make by accident.
    #[test]
    fn exports_refuse_a_module_the_project_does_not_hold() {
        let root = shop_root();
        let (text, is_error) = call_raw(
            &mut Server::new(root),
            "glyph_exports",
            json!({ "module": "nowhere" }),
        );
        assert!(is_error, "answered instead of refusing: {text}");
        assert!(text.contains("no file of this project is module"), "{text}");
        assert!(text.contains("orders"), "the refusal lists no module it holds: {text}");
    }

    /// A module the compiler could not read answers `exports` null with the
    /// reason and names the file under `unindexed`, never `[]`.
    #[test]
    fn exports_of_an_unreadable_module_are_absent_with_a_reason() {
        let root = tmp_root();
        write(&root, "broken.glyph", "module broken\n\npub fn f() -> number {\n  return 1\n");
        let value = exports_of(&root, "broken");
        assert!(value["exports"].is_null(), "{value}");
        assert!(
            value["exports_absent"].as_str().unwrap_or_default().contains("does not parse"),
            "{value}"
        );
        let unindexed = value["unindexed"].as_array().unwrap_or_else(|| panic!("{value}"));
        assert_eq!(unindexed.len(), 1, "{value}");
        assert!(unindexed[0]["why"].as_str().unwrap_or_default().contains("parse"), "{value}");
    }

    /// One declaration's own edges, split by relation. The call is `CALLS`,
    /// the annotation naming the imported record is `REFERENCES`, and each
    /// edge names both ends with the far end's provenance and origin.
    #[test]
    fn dependencies_split_a_declarations_edges_by_relation() {
        let root = shop_root();
        let value = dependencies_of(&root, "checkout::open_order");
        assert_eq!(value["entity"], "checkout::open_order", "{value}");
        assert_eq!(value["entity_kind"], "function", "{value}");
        assert_eq!(value["depth_answered"], 1, "{value}");

        let calls = value["relations"]["CALLS"]["edges"].as_array().unwrap();
        assert_eq!(calls.len(), 1, "{value}");
        assert_eq!(calls[0]["to"], "orders::create", "{value}");
        assert_eq!(calls[0]["from"], "checkout::open_order", "{value}");
        assert_eq!(calls[0]["provenance"], "PROVED", "{value}");
        assert_eq!(calls[0]["to_origin"], "glyph", "{value}");
        assert!(calls[0]["line"].is_number(), "{value}");

        let refs = value["relations"]["REFERENCES"]["edges"].as_array().unwrap();
        let to: Vec<&str> = refs.iter().map(|e| e["to"].as_str().unwrap()).collect();
        assert_eq!(to, ["orders::Order"], "{value}");

        // Every relation states its own coverage, for the reason
        // `glyph_references` does: two relations read different tables.
        for relation in ["CALLS", "REFERENCES", "FIELD_ACCESS"] {
            assert!(
                value["relations"][relation]["guarantee"].is_string(),
                "{relation} states no guarantee: {value}"
            );
            assert!(
                value["relations"][relation]["unindexed"].is_array(),
                "{relation} states no coverage: {value}"
            );
        }
    }

    /// The field half is read out of the checker's own field-use relation, so
    /// a member access is an edge because a field set resolved. One the
    /// checker reached and could not join to a record is named under
    /// `unkeyed` rather than dropped or claimed.
    #[test]
    fn dependencies_carry_a_field_edge_and_name_what_they_could_not_key() {
        let root = tmp_root();
        write(
            &root,
            "model.glyph",
            "module model\n\npub type User = { email: string }\n",
        );
        write(
            &root,
            "app.glyph",
            "module app\n\
             \n\
             import model { User }\n\
             \n\
             pub fn show(u: User, other: unknown) -> string {\n\
             \x20 let m: string = other.mystery\n\
             \x20 return u.email\n\
             }\n",
        );
        let value = dependencies_of(&root, "app::show");
        let field = &value["relations"]["FIELD_ACCESS"];
        let edges = field["edges"].as_array().unwrap_or_else(|| panic!("{value}"));
        assert_eq!(edges.len(), 1, "{value}");
        assert_eq!(edges[0]["to"], "model::User.email", "{value}");
        assert_eq!(edges[0]["relation"], "FIELD_ACCESS", "{value}");
        let unkeyed = field["unkeyed"].as_array().unwrap_or_else(|| panic!("{value}"));
        assert_eq!(unkeyed.len(), 1, "{value}");
        assert_eq!(unkeyed[0]["field"], "mystery", "{value}");
        assert!(
            unkeyed[0]["why"].as_str().unwrap_or_default().contains("never resolved"),
            "{value}"
        );
    }

    /// A relation another surface answers is refused by name, and the refusal
    /// says which surface. An empty list would say the relationship does not
    /// hold.
    #[test]
    fn dependencies_refuse_a_relation_another_surface_answers() {
        let root = shop_root();
        let (text, is_error) = call_raw(
            &mut Server::new(root.clone()),
            "glyph_dependencies",
            json!({ "entity": "orders::create", "relation": "MATCH_SITES" }),
        );
        assert!(is_error, "answered instead of refusing: {text}");
        assert!(text.contains("glyph_variants"), "{text}");

        // A record field is not a declaration with dependencies of its own.
        let (text, is_error) = call_raw(
            &mut Server::new(root),
            "glyph_dependencies",
            json!({ "entity": "orders::Order.id" }),
        );
        assert!(is_error, "answered instead of refusing: {text}");
        assert!(text.contains("record field"), "{text}");
    }

    /// A request past hop 1 is answered, not refused: the exact hop-1 answer
    /// plus the one-call-per-root question that would be exact. A field edge's
    /// root is the record that declares it, since a field is not an address
    /// this tool takes.
    #[test]
    fn dependencies_answer_a_second_hop_with_the_next_question() {
        let root = shop_root();
        let (value, is_error) = call(
            &root,
            "glyph_dependencies",
            json!({ "entity": "checkout::open_order", "depth": 2 }),
        );
        assert!(!is_error, "{value}");
        assert_eq!(value["depth_requested"], 2, "{value}");
        assert_eq!(value["depth_answered"], 1, "{value}");
        let next = &value["next_query"];
        assert_eq!(next["tool"], "glyph_dependencies", "{value}");
        let roots: Vec<&str> = next["roots"]
            .as_array()
            .unwrap_or_else(|| panic!("{value}"))
            .iter()
            .map(|r| r.as_str().unwrap_or_default())
            .collect();
        assert_eq!(roots, ["orders::Order", "orders::create"], "{value}");
        assert!(!roots.iter().any(|r| r.contains('.')), "a field is offered as a root: {value}");
    }

    /// The two directions of one relation agree. Every name edge
    /// `glyph_dependencies` reports out of a declaration is an edge
    /// `glyph_references` reports into the same symbol, at the same place,
    /// with the ends swapped. Asserted as a property rather than as a fixed
    /// list, so a change to either walk that moved one and not the other
    /// fails here. A component element's closing tag is an edge on both
    /// sides; only `glyph_impact` folds it into its element and counts one
    /// site.
    #[test]
    fn dependencies_and_references_agree_over_one_declaration() {
        let root = shop_root();
        let mut server = Server::new(root.clone());
        let out = dependencies_of(&root, "checkout::open_order");
        let named: Vec<Value> = dependency_edges(&out)
            .into_iter()
            .filter(|e| e["relation"] != "FIELD_ACCESS")
            .collect();
        assert!(!named.is_empty(), "{out}");
        for edge in named {
            let to = edge["to"].as_str().unwrap_or_default();
            let (_, name) = to.rsplit_once("::").unwrap_or_else(|| panic!("{edge}"));
            let (into, is_error) = call_on(
                &mut server,
                "glyph_references",
                json!({ "path": "orders.glyph", "name": name }),
            );
            assert!(!is_error, "{into}");
            let back = flat_edges(&into);
            assert!(
                back.iter().any(|b| {
                    b["from"] == json!("checkout::open_order")
                        && b["to"] == json!(to)
                        && b["path"] == edge["path"]
                        && b["range"] == edge["range"]
                        && b["relation"] == edge["relation"]
                }),
                "`glyph_references` on `{to}` holds no edge from `checkout::open_order` at \
                 {}: {into}",
                edge["range"]
            );
        }
    }

    /// The server serves twelve tools, and the set is asserted by name. A
    /// count on its own would pass a release that swapped one tool for
    /// another.
    #[test]
    fn the_server_serves_twelve_named_tools() {
        let mut server = Server::new(tmp_root());
        let list = handle(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            &mut server,
        )
        .unwrap();
        let mut names: Vec<&str> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "glyph_assignable",
                "glyph_definition",
                "glyph_dependencies",
                "glyph_diagnostics",
                "glyph_exports",
                "glyph_hover",
                "glyph_impact",
                "glyph_references",
                "glyph_signatures",
                "glyph_symbol",
                "glyph_symbols",
                "glyph_variants",
            ]
        );
    }

    #[test]
    fn tools_list_serves_glyph_symbol() {
        let mut server = Server::new(tmp_root());
        let list = handle(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            &mut server,
        )
        .unwrap();
        let names: Vec<&str> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"glyph_symbol"), "{names:?}");
    }

    // -----------------------------------------------------------------------
    // the older answers, carrying what the compiler held
    // -----------------------------------------------------------------------

    #[test]
    fn variants_carry_the_payload_and_the_construction_syntax() {
        let root = shop_root();
        let (value, is_error) = call(
            &root,
            "glyph_variants",
            json!({ "path": "orders.glyph", "name": "OrderStatus" }),
        );
        assert!(!is_error, "{value}");
        let variants = value["type"]["variants"].as_array().unwrap();
        assert_eq!(variants.len(), 3, "{value}");
        assert_eq!(variants[1]["name"], "Paid", "{value}");
        assert_eq!(variants[1]["payload"], "{ transaction_id: string }", "{value}");
        assert_eq!(
            variants[1]["construct"], "Paid({ transaction_id: string })",
            "{value}"
        );
        assert!(variants[0]["payload"].is_null(), "{value}");
        assert!(
            variants[0]["payload_absent"]
                .as_str()
                .unwrap()
                .contains("no payload"),
            "{value}"
        );
    }

    /// A definition answer that carries no identity has to be re-keyed from
    /// the file it landed in before it can be asked about again.
    #[test]
    fn definition_carries_the_identity() {
        let root = shop_root();
        let line = SHOP_CHECKOUT
            .lines()
            .position(|l| l.contains("return create(id)"))
            .unwrap() as u64;
        let (value, is_error) = call(
            &root,
            "glyph_definition",
            json!({ "path": "checkout.glyph", "line": line, "character": 10 }),
        );
        assert!(!is_error, "{value}");
        assert_eq!(value["path"], "orders.glyph", "{value}");
        assert_eq!(value["entity"], "orders::create", "{value}");
        assert!(value["entity_absent"].is_null(), "{value}");
    }

    #[test]
    fn definition_says_why_a_local_binding_has_no_identity() {
        let root = shop_root();
        let line = SHOP_ORDERS
            .lines()
            .position(|l| l.contains("return o"))
            .unwrap() as u64;
        let (value, is_error) = call(
            &root,
            "glyph_definition",
            json!({ "path": "orders.glyph", "line": line, "character": 9 }),
        );
        assert!(!is_error, "{value}");
        assert!(value["entity"].is_null(), "{value}");
        assert!(
            value["entity_absent"]
                .as_str()
                .unwrap()
                .contains("file-private"),
            "{value}"
        );
    }

    // ---- one definition per declaration, whatever the import spelling ----

    const SPELLING_UI: &str = "module ui\n\npub type Props = { label: string, }\n\n\
        pub component Button(props: Props) {\n  return <button>{props.label}</button>\n}\n";

    /// The three ways `main` can bring in `ui`, each with the qualifier its
    /// uses are written with: none for the named import.
    const SPELLINGS: [(&str, &str); 3] = [
        ("import ui { Button, Props }", ""),
        ("import ui", "ui."),
        ("import ui as u", "u."),
    ];

    /// `main` naming `ui`'s declarations under one spelling, in type position,
    /// value position, and both tags of an element.
    fn spelling_main(import: &str, ns: &str) -> String {
        format!(
            "module main\n\n{import}\n\npub fn pick(p: {ns}Props) -> string {{\n  \
             let _b = {ns}Button\n  return p.label\n}}\n\npub component App() {{\n  \
             return <div>\n    <{ns}Button label=\"go\" />\n    \
             <{ns}Button label=\"again\">twice</{ns}Button>\n  </div>\n}}\n"
        )
    }

    /// Each site as (what it is, a substring of its line, the name, which
    /// occurrence of the name on that line).
    const MEMBER_SITES: [(&str, &str, &str, usize); 5] = [
        ("type position", "pub fn pick", "Props", 0),
        ("value position", "let _b =", "Button", 0),
        ("a self-closing element", "label=\"go\"", "Button", 0),
        ("an opening tag", "label=\"again\"", "Button", 0),
        ("a closing tag", "label=\"again\"", "Button", 1),
    ];

    /// The 0-based position of the `nth` `name` on the line holding `needle`.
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

    /// `tool` at every member site, one row per spelling, named first.
    fn answers_by_spelling(tool: &str) -> Vec<Vec<Value>> {
        SPELLINGS
            .iter()
            .map(|(import, ns)| {
                let root = tmp_root();
                write(&root, "ui.glyph", SPELLING_UI);
                let main = spelling_main(import, ns);
                write(&root, "main.glyph", &main);
                let mut server = Server::new(root);
                MEMBER_SITES
                    .iter()
                    .map(|(what, needle, name, nth)| {
                        let (line, character) = site_in(&main, needle, name, *nth);
                        let (v, is_error) = call_on(
                            &mut server,
                            tool,
                            json!({ "path": "main.glyph", "line": line, "character": character }),
                        );
                        assert!(!is_error, "{tool} at {what} under `{import}`: {v}");
                        v
                    })
                    .collect()
            })
            .collect()
    }

    /// G249: `glyph_definition` on `Button` in `ui.Button`, `<ui.Button>` and
    /// `</ui.Button>`, and on `Props` in `ui.Props`, answers what the same
    /// name answers under `import ui { Button, Props }`: the entity, the file
    /// and the range. It was `null` at the value and element positions, and in
    /// type position the `import ui` line with no entity.
    #[test]
    fn definition_of_a_namespace_member_is_the_named_imports_answer() {
        let answers = answers_by_spelling("glyph_definition");
        for ((what, _, name, _), v) in MEMBER_SITES.iter().zip(&answers[0]) {
            assert_eq!(v["entity"], json!(format!("ui::{name}")), "{what}: {v}");
            assert_eq!(v["path"], "ui.glyph", "{what}: {v}");
            assert!(v["range"].is_object(), "{what}: {v}");
            assert_paired(v);
        }
        for (row, (import, _)) in answers.iter().zip(SPELLINGS).skip(1) {
            for ((what, ..), (got, want)) in MEMBER_SITES.iter().zip(row.iter().zip(&answers[0])) {
                assert_eq!(got, want, "{what} under `{import}`");
            }
        }
    }

    /// Hover on the member segment answers what the named import's hover
    /// answers, at every site. 0.1.125 made the element position answer and
    /// nothing held it there.
    #[test]
    fn hover_on_a_namespace_member_is_the_named_imports_answer() {
        let answers = answers_by_spelling("glyph_hover");
        for ((what, ..), v) in MEMBER_SITES.iter().zip(&answers[0]) {
            assert!(v.as_str().is_some_and(|s| !s.is_empty()), "{what}: {v}");
        }
        for (row, (import, _)) in answers.iter().zip(SPELLINGS).skip(1) {
            for ((what, ..), (got, want)) in MEMBER_SITES.iter().zip(row.iter().zip(&answers[0])) {
                assert_eq!(got, want, "{what} under `{import}`");
            }
        }
    }

    /// A name `ui` does not declare answers what an unbound name answers,
    /// whichever way it is imported. Both are E0105 to the checker. The named
    /// spelling used to be refused as "`Nope` is not defined in module `ui`"
    /// while the namespace spelling answered `null`.
    #[test]
    fn definition_of_a_name_the_module_does_not_declare_is_null() {
        let root = tmp_root();
        write(&root, "ui.glyph", SPELLING_UI);
        let ns = "module ns\n\nimport ui\n\npub fn f() -> string {\n  let _a = ui.Nope\n  return \"x\"\n}\n";
        let named = "module named\n\nimport ui { Nope }\n\npub fn f() -> string {\n  let _a = Nope\n  return \"x\"\n}\n";
        write(&root, "ns.glyph", ns);
        write(&root, "named.glyph", named);
        for (file, text) in [("ns.glyph", ns), ("named.glyph", named)] {
            let (line, character) = site_in(text, "let _a", "Nope", 0);
            let (value, is_error) = call(
                &root,
                "glyph_definition",
                json!({ "path": file, "line": line, "character": character }),
            );
            assert!(!is_error, "{file}: {value}");
            assert!(value.is_null(), "{file}: {value}");
        }
    }

    /// A stdlib name has an identity and no `.glyph` file. The answer keeps
    /// the entity and states why the location is absent, in the words
    /// `glyph_symbol` uses for the same declaration, under all three
    /// spellings. The named spelling was refused as an unreadable
    /// `std/io.glyph`, and the namespace spellings answered `null`.
    #[test]
    fn definition_of_a_stdlib_name_keeps_the_entity_and_says_why_there_is_no_file() {
        let root = tmp_root();
        let files = [
            ("named.glyph", "module named\n\nimport std/io { println }\n\npub fn f() -> void {\n  let _p = println\n}\n", "println"),
            ("ns.glyph", "module ns\n\nimport std/io\n\npub fn f() -> void {\n  let _p = io.println\n}\n", "println"),
            ("aliased.glyph", "module aliased\n\nimport std/io as sio\n\npub fn f() -> void {\n  let _p = sio.println\n}\n", "println"),
        ];
        let mut answers = Vec::new();
        for (file, text, name) in files {
            write(&root, file, text);
            let (line, character) = site_in(text, "let _p", name, 0);
            let (value, is_error) = call(
                &root,
                "glyph_definition",
                json!({ "path": file, "line": line, "character": character }),
            );
            assert!(!is_error, "{file}: {value}");
            assert_eq!(value["entity"], "std/io::println", "{file}: {value}");
            assert!(value["path"].is_null() && value["range"].is_null(), "{file}: {value}");
            assert_eq!(value["path_absent"], STDLIB_NO_SOURCE, "{file}: {value}");
            assert_paired(&value);
            answers.push(value);
        }
        assert!(answers.windows(2).all(|w| w[0] == w[1]), "{answers:?}");
    }

    /// A name an npm package or a Node builtin declares is refused under
    /// either spelling: its declaration is TypeScript, and the refusal says so
    /// rather than naming a `.glyph` file that was never going to exist.
    #[test]
    fn definition_of_a_package_name_is_refused_under_either_spelling() {
        let root = tmp_root();
        let files = [
            ("named.glyph", "module named\n\nimport path { join }\n\npub fn f() -> void {\n  let _j = join\n}\n"),
            ("ns.glyph", "module ns\n\nimport path\n\npub fn f() -> void {\n  let _j = path.join\n}\n"),
        ];
        for (file, text) in files {
            write(&root, file, text);
            let (line, character) = site_in(text, "let _j", "join", 0);
            let (message, is_error) = call_raw(
                &mut Server::new(root.clone()),
                "glyph_definition",
                json!({ "path": file, "line": line, "character": character }),
            );
            assert!(is_error, "{file}: {message}");
            assert!(message.contains("no file of this project is module `path`"), "{file}: {message}");
        }
    }

    #[test]
    fn symbols_carry_identity_visibility_kind_and_signature() {
        let root = shop_root();
        let (value, is_error) = call(&root, "glyph_symbols", json!({ "query": "" }));
        assert!(!is_error, "{value}");
        let entries = value.as_array().unwrap();
        let by_entity = |e: &str| {
            entries
                .iter()
                .find(|s| s["entity"] == e)
                .unwrap_or_else(|| panic!("no `{e}` in {value}"))
                .clone()
        };

        let create = by_entity("orders::create");
        assert_eq!(create["kind"], "function", "{create}");
        assert_eq!(create["pub"], true, "{create}");
        assert_eq!(create["signature"], "fn(string) -> Order", "{create}");

        let label = by_entity("orders::label");
        assert_eq!(label["pub"], false, "{label}");

        // An interface is its own kind. Reported as `type` it is
        // indistinguishable from a record.
        let describable = by_entity("orders::Describable");
        assert_eq!(describable["kind"], "interface", "{describable}");
        assert_eq!(describable["signature"], "{ describe: fn() -> string }", "{describable}");

        let paid = by_entity("orders::Paid");
        assert_eq!(paid["kind"], "variant", "{paid}");
        assert_eq!(paid["container"], "OrderStatus", "{paid}");
        assert_eq!(paid["signature"], "Paid({ transaction_id: string })", "{paid}");
    }

    #[test]
    fn symbols_filters_by_name_substring() {
        let root = shop_root();
        let (value, is_error) = call(&root, "glyph_symbols", json!({ "query": "order" }));
        assert!(!is_error, "{value}");
        let names: Vec<&str> = value
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"Order"), "{names:?}");
        assert!(names.contains(&"OrderStatus"), "{names:?}");
        assert!(!names.contains(&"create"), "{names:?}");
    }


    // ---- glyph_assignable ----

    /// A project whose anchor module declares a union and imports a sibling's.
    fn assignable_root() -> PathBuf {
        let root = tmp_root();
        write(&root, "package.json", "{\"name\":\"a\",\"glyph\":{}}");
        write(
            &root,
            "lib.glyph",
            "module lib\npub type Shape =\n  | Circle\n  | Square\npub type Id = string\n",
        );
        write(
            &root,
            "main.glyph",
            "module main\ntype Order = { id: string }\nfn use_it(o: Order) -> string {\n  return o.id\n}\n",
        );
        root
    }

    fn assignable(root: &Path, from: &str, to: &str) -> Value {
        let (value, is_error) = call(
            root,
            "glyph_assignable",
            json!({ "path": "main.glyph", "from": from, "to": to }),
        );
        assert!(!is_error, "{from} -> {to}: {value}");
        value
    }

    fn assignable_refused(root: &Path, from: &str, to: &str) -> String {
        let (text, is_error) = call_raw(
            &mut Server::new(root.to_path_buf()),
            "glyph_assignable",
            json!({ "path": "main.glyph", "from": from, "to": to }),
        );
        assert!(is_error, "the call answered instead of refusing: {text}");
        text
    }

    /// The audit's own question. `Nullable<int>` into `int` is refused by the
    /// checker (G216) and `tsc` cannot catch it, because the emitted `number |
    /// null` narrows.
    #[test]
    fn assignable_refuses_a_nullable_where_the_scalar_is_declared() {
        let a = assignable(&assignable_root(), "Nullable<int>", "int");
        assert_eq!(a["verdict"], "WILL_FAIL", "{a}");
        // The types come back as the compiler read them, `int` by its name
        // (record 254).
        assert_eq!(a["from"]["read_as"], "Nullable<int>", "{a}");
        assert_eq!(a["to"]["read_as"], "int", "{a}");
        let codes: Vec<&str> = a["diagnostics"]
            .as_array()
            .unwrap_or_else(|| panic!("{a}"))
            .iter()
            .map(|d| d["code"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(codes, vec!["E0204", "E0211"], "{a}");
    }

    /// `COMPATIBLE` is a rule accepting, never the relation staying silent.
    /// A function returning `void` where one returning a value is declared
    /// is the shape of the difference: the relation skips a `void` return, so
    /// a pass there proves nothing and comes back `UNDETERMINED`. Two function
    /// types it reads in full are decided (G491).
    #[test]
    fn assignable_accepts_only_where_a_rule_looked() {
        let root = assignable_root();
        let same = assignable(&root, "string", "string");
        assert_eq!(same["verdict"], "COMPATIBLE", "{same}");
        assert!(
            same["because"]
                .as_str()
                .unwrap_or_default()
                .contains("two primitives are compared"),
            "the accepting rule is unnamed: {same}"
        );
        assert!(same["diagnostics"].is_null(), "{same}");
        assert!(!same["diagnostics_absent"].is_null(), "{same}");

        let fns = assignable(&root, "fn(string) -> void", "fn(string) -> bool");
        assert_eq!(fns["verdict"], "UNDETERMINED", "{fns}");
        let because = fns["because"].as_str().unwrap_or_default();
        assert!(because.contains("no rule"), "{fns}");
        assert!(because.contains("tsc"), "the fallback is unnamed: {fns}");
    }

    /// Both sides are resolved in the anchor file's own scope, so a name that
    /// file declares is the declaration it declares, and a prelude container
    /// over it is read the way the checker reads it.
    #[test]
    fn assignable_reads_both_sides_in_the_files_scope() {
        let root = assignable_root();
        let local = assignable(&root, "Order", "string");
        assert_eq!(local["verdict"], "WILL_FAIL", "{local}");
        let container = assignable(&root, "Option<Order>", "string");
        assert_eq!(container["verdict"], "WILL_FAIL", "{container}");
        assert_eq!(container["from"]["read_as"], "Option<Order>", "{container}");
    }

    /// The `module::name` form addresses a declaration this file does not
    /// import, and the answer carries the identity it was asked by.
    #[test]
    fn assignable_takes_an_identity_on_either_side() {
        let root = assignable_root();
        let a = assignable(&root, "lib::Shape", "string");
        assert_eq!(a["verdict"], "WILL_FAIL", "{a}");
        assert_eq!(a["from"]["form"], "entity", "{a}");
        assert_eq!(a["from"]["entity"], "lib::Shape", "{a}");
        // One declaration under one address is the same type.
        let same = assignable(&root, "lib::Shape", "lib::Shape");
        assert_eq!(same["verdict"], "COMPATIBLE", "{same}");
        // An imported alias for a primitive is the primitive (G315), so a
        // `number` where `pub type Id = string` is declared is refused.
        let alias = assignable(&root, "number", "lib::Id");
        assert_eq!(alias["verdict"], "WILL_FAIL", "{alias}");
        let same = assignable(&root, "string", "lib::Id");
        assert_eq!(same["verdict"], "COMPATIBLE", "{same}");
    }

    /// Every spelling this cannot read is refused with the reason, because an
    /// answer about a type nobody resolved is an answer about nothing.
    #[test]
    fn assignable_refuses_what_it_cannot_read() {
        let root = assignable_root();
        let cases = [
            ("Array<", "string", "not a Glyph type expression"),
            ("Nope", "string", "does not resolve"),
            ("lib::Missing", "string", "declares no top-level name"),
            ("nosuch::T", "string", "no file of this project is module"),
            ("lib::Shape", "main::use_it", "not a type"),
            ("string\nbool", "string", "more than one line"),
        ];
        for (from, to, needle) in cases {
            let text = assignable_refused(&root, from, to);
            assert!(
                text.contains(needle),
                "`{from}` -> `{to}` was refused without `{needle}`: {text}"
            );
        }
        // A missing side is a malformed request, not an undecided pairing.
        let (text, is_error) = call_raw(
            &mut Server::new(root.clone()),
            "glyph_assignable",
            json!({ "path": "main.glyph", "from": "string" }),
        );
        assert!(is_error, "{text}");
        assert!(text.contains("`to` is required"), "{text}");
    }

    /// The probe module is a scratch input and never a member of the project:
    /// the two names it declares must not turn up in a symbol search, and the
    /// file's diagnostics must be what they were before it was written.
    #[test]
    fn assignable_leaves_the_project_as_it_found_it() {
        let root = assignable_root();
        let mut server = Server::new(root.clone());
        let before = call_on(&mut server, "glyph_diagnostics", json!({ "path": "main.glyph" }));
        let (answer, is_error) = call_on(
            &mut server,
            "glyph_assignable",
            json!({ "path": "main.glyph", "from": "Nullable<int>", "to": "int" }),
        );
        assert!(!is_error, "{answer}");
        let after = call_on(&mut server, "glyph_diagnostics", json!({ "path": "main.glyph" }));
        assert_eq!(before, after, "the probe changed what the file reports");
        let (symbols, _) = call_on(&mut server, "glyph_symbols", json!({ "query": "" }));
        let names: Vec<&str> = symbols
            .as_array()
            .unwrap_or_else(|| panic!("{symbols}"))
            .iter()
            .map(|s| s["name"].as_str().unwrap_or_default())
            .collect();
        assert!(
            !names.iter().any(|n| n.starts_with("GlyphAssignableProbe")),
            "the probe's declarations are members of the project: {names:?}"
        );
    }

    /// Every fact on the answer is a pair, so "this surface does not report
    /// it" is never read as "this pairing has none".
    #[test]
    fn assignable_pairs_every_fact() {
        let a = assignable(&assignable_root(), "lib::Shape", "string");
        assert_paired(&a);
        assert_paired(&a["from"]);
        assert_paired(&a["to"]);
    }

    // ---------------------------------------------------------------------
    // G506: a site in an `@example` or a `@doc` `glyph @run` fence
    // ---------------------------------------------------------------------

    /// The project record 196 probed: `normalize` carries an `@example` that
    /// calls it, and `twice` calls it twice and carries its own.
    fn example_root() -> PathBuf {
        let root = tmp_root();
        std::fs::write(root.join("package.json"), "{\"name\":\"i\",\"glyph\":{}}").unwrap();
        write(
            &root,
            "main.glyph",
            "module main\n\n\
             @example normalize(\"  Hi \") == \"hi\"\n\
             pub fn normalize(s: string) -> string {\n  return s.trim().toLowerCase()\n}\n\n\
             @example twice(\"a\") == \"aa\"\n\
             pub fn twice(s: string) -> string {\n  return normalize(s) + normalize(s)\n}\n",
        );
        root
    }

    /// The entries of an impact answer under one relation that sit in a test.
    fn test_entries(answer: &Value) -> Vec<Value> {
        answer["impact"]
            .as_array()
            .unwrap_or_else(|| panic!("no `impact` in {answer}"))
            .iter()
            .filter(|e| !e["context"].is_null())
            .cloned()
            .collect()
    }

    /// Record 196's first probe. 0.1.178 listed the two calls in `twice` and
    /// missed the `@example` call at line 3, while the `CALLS` search claimed
    /// every site with `not_indexed: []`. The example call is a site now, with
    /// the code the gate's build raises there (measured: E0103, under the
    /// E0403 gate failure in `--json`), and it is not held out as the edit.
    #[test]
    fn a_rename_lists_the_call_in_an_example() {
        let root = example_root();
        let mut server = Server::new(root.clone());
        let answer = impact(
            &mut server,
            json!({ "entity": "main::normalize", "change": { "kind": "rename" } }),
        );
        let entries = answer["impact"].as_array().unwrap();
        assert_eq!(entries.len(), 3, "{answer}");
        for e in entries {
            assert!(e.as_object().unwrap().contains_key("context"), "{e}");
        }
        let tests = test_entries(&answer);
        assert_eq!(tests.len(), 1, "{answer}");
        let e = &tests[0];
        assert_eq!(e["context"], "example", "{e}");
        assert_eq!(e["entity"], "main::normalize", "{e}");
        assert_eq!(e["relation"], "CALLS", "{e}");
        assert_eq!(e["verdict"], "WILL_FAIL", "{e}");
        assert_eq!(e["diagnostic"], "E0103", "{e}");
        // Line 3 of the file, 0-based, on the name as written.
        assert_eq!(e["line"], 2, "{e}");
        assert_eq!(e["range"]["start"]["character"], 9, "{e}");
        assert_eq!(e["range"]["end"]["character"], 18, "{e}");
        let excluded: Vec<Value> = answer["searches"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|s| s["excluded"].as_array().cloned().unwrap_or_default())
            .collect();
        assert_eq!(excluded.len(), 1, "only the declaration's own name: {answer}");
        assert_eq!(excluded[0]["line"], 3, "{answer}");
        for s in answer["searches"].as_array().unwrap() {
            assert_eq!(s["not_indexed"], json!([]), "{s}");
        }
    }

    /// Record 196's third probe: under `change_signature_type` the example
    /// call is decided per argument, `"  Hi "` against `string`, from the
    /// checker's own types for the test.
    #[test]
    fn a_signature_change_decides_the_example_call_per_argument() {
        let root = example_root();
        let mut server = Server::new(root.clone());
        let answer = impact(
            &mut server,
            json!({ "entity": "main::normalize", "change": { "kind": "change_signature_type" } }),
        );
        let tests = test_entries(&answer);
        assert_eq!(tests.len(), 1, "{answer}");
        let e = &tests[0];
        assert_eq!(e["verdict"], "WILL_FAIL", "{e}");
        assert_eq!(e["diagnostic"], "E0211", "{e}");
        assert_eq!(e["arguments"][0]["source"], "\"  Hi \"", "{e}");
        // The literal's own type, as the checker types the same argument in
        // a call in the program.
        assert_eq!(e["arguments"][0]["type"], "\"  Hi \"", "{e}");
        assert_eq!(e["arguments"][0]["parameter_type"], "string", "{e}");
        let arity = impact(
            &mut server,
            json!({ "entity": "main::normalize", "change": { "kind": "change_arity" } }),
        );
        let tests = test_entries(&arity);
        assert_eq!(tests.len(), 1, "{arity}");
        assert_eq!(tests[0]["diagnostic"], "E0213", "{arity}");
    }

    /// Record 196's second probe, through `glyph_references`: the example
    /// call is a `CALLS` edge from the declaration the annotation is written
    /// above, and every other occurrence edge says it is in the program.
    #[test]
    fn references_carry_the_example_call_with_its_context() {
        let root = example_root();
        let (value, is_error) = call(
            &root,
            "glyph_references",
            json!({ "path": "main.glyph", "name": "normalize" }),
        );
        assert!(!is_error, "{value}");
        let calls = value["relations"]["CALLS"]["edges"].as_array().unwrap();
        assert_eq!(calls.len(), 3, "{value}");
        let in_test: Vec<&Value> = calls.iter().filter(|e| e["context"] == "example").collect();
        assert_eq!(in_test.len(), 1, "{value}");
        assert_eq!(in_test[0]["from"], "main::normalize", "{value}");
        assert_eq!(in_test[0]["range"]["start"]["line"], 2, "{value}");
        for e in calls.iter().filter(|e| e["context"] != "example") {
            assert!(e["context"].is_null(), "{e}");
        }
        for e in value["relations"]["REFERENCES"]["edges"].as_array().unwrap() {
            assert!(e["context"].is_null(), "{e}");
        }
        assert_eq!(value["relations"]["CALLS"]["not_indexed"], json!([]), "{value}");
    }

    /// A `@doc` fence tagged `glyph @run`, the property form of an
    /// `@example`, and an `@example` continued onto a second line are all
    /// tests the gate compiles, and each site is reported where its author
    /// wrote it.
    #[test]
    fn doc_run_property_and_continued_examples_are_sites() {
        let root = tmp_root();
        std::fs::write(root.join("package.json"), "{\"name\":\"i\",\"glyph\":{}}").unwrap();
        let text = "module text\n\n\
                    import std/result { Result, Ok }\n\
                    import std/test\n\
                    import std/stream\n\n\
                    @example test.property(fn(n) { normalize(\"a\") == \"a\" }, stream.ints())\n  \
                    == Ok(void)\n\
                    @example \"b\"\n  == normalize(\"B\")\n\
                    @doc \"\"\"\nTrims.\n\n```glyph @run\nlet a = normalize(\" X \")\n```\n\"\"\"\n\
                    pub fn normalize(s: string) -> string {\n  return s.trim().toLowerCase()\n}\n";
        write(&root, "text.glyph", text);
        let mut server = Server::new(root.clone());
        let answer = impact(
            &mut server,
            json!({ "entity": "text::normalize", "change": { "kind": "rename" } }),
        );
        let mut got: Vec<(String, u64, u64)> = test_entries(&answer)
            .iter()
            .map(|e| {
                (
                    e["context"].as_str().unwrap().to_string(),
                    e["line"].as_u64().unwrap(),
                    e["range"]["start"]["character"].as_u64().unwrap(),
                )
            })
            .collect();
        got.sort();
        assert_eq!(
            got,
            vec![
                ("doc_run".to_string(), 14, 8),
                ("example".to_string(), 6, 31),
                ("example".to_string(), 9, 5),
            ],
            "{answer}"
        );
        for e in test_entries(&answer) {
            let (line, start, end) = (
                e["range"]["start"]["line"].as_u64().unwrap() as usize,
                e["range"]["start"]["character"].as_u64().unwrap() as usize,
                e["range"]["end"]["character"].as_u64().unwrap() as usize,
            );
            assert_eq!(&text.lines().nth(line).unwrap()[start..end], "normalize", "{e}");
            assert_eq!(e["entity"], "text::normalize", "{e}");
        }
    }

    /// From another module: a bare name in an example is E0103 once its
    /// `import` line is repaired, a namespace-qualified one is E0105 (both
    /// measured on 0.1.178's gate), and an example that does not parse is
    /// named under `not_indexed` rather than left out.
    #[test]
    fn example_sites_in_an_importer_and_an_unreadable_example() {
        let root = example_root();
        write(
            &root,
            "named.glyph",
            "module named\n\nimport main { normalize }\n\n\
             @example normalize(\" B\") == \"b\"\n\
             pub fn other() -> number {\n  return 1\n}\n\n\
             @example 1 == == 1\n\
             pub fn broken() -> number {\n  return 2\n}\n",
        );
        write(
            &root,
            "spaced.glyph",
            "module spaced\n\nimport main\n\n\
             @example main.normalize(\" A\") == \"a\"\n\
             pub fn other() -> number {\n  return 1\n}\n",
        );
        let mut server = Server::new(root.clone());
        let answer = impact(
            &mut server,
            json!({ "entity": "main::normalize", "change": { "kind": "remove" } }),
        );
        let codes: BTreeMap<String, (u64, String)> = test_entries(&answer)
            .iter()
            .filter(|e| e["path"] != "main.glyph")
            .map(|e| {
                (
                    e["entity"].as_str().unwrap().to_string(),
                    (
                        e["line"].as_u64().unwrap(),
                        e["diagnostic"].as_str().unwrap().to_string(),
                    ),
                )
            })
            .collect();
        assert_eq!(
            codes,
            BTreeMap::from([
                ("named::other".to_string(), (4, "E0103".to_string())),
                ("spaced::other".to_string(), (4, "E0105".to_string())),
            ]),
            "{answer}"
        );
        for s in answer["searches"].as_array().unwrap() {
            let named = s["not_indexed"].to_string();
            assert!(named.contains("`named::broken`"), "{s}");
            assert!(named.contains("malformed"), "{s}");
        }
    }

    /// Record 196's exact-or-absent case: a declaration whose only caller is
    /// another declaration's `@example`. 0.1.178 answered an empty list for
    /// its removal, which reads as "nothing breaks".
    #[test]
    fn a_declaration_called_only_from_an_example_has_that_site() {
        let root = tmp_root();
        std::fs::write(root.join("package.json"), "{\"name\":\"i\",\"glyph\":{}}").unwrap();
        write(
            &root,
            "main.glyph",
            "module main\n\nfn fixture() -> string {\n  return \"x\"\n}\n\n\
             @example shout(fixture()) == \"X\"\n\
             pub fn shout(s: string) -> string {\n  return s.toUpperCase()\n}\n",
        );
        let mut server = Server::new(root.clone());
        let answer = impact(
            &mut server,
            json!({ "entity": "main::fixture", "change": { "kind": "remove" } }),
        );
        let entries = answer["impact"].as_array().unwrap();
        assert_eq!(entries.len(), 1, "{answer}");
        assert_eq!(entries[0]["entity"], "main::shout", "{answer}");
        assert_eq!(entries[0]["context"], "example", "{answer}");
        assert_eq!(entries[0]["relation"], "CALLS", "{answer}");
        assert_eq!(entries[0]["diagnostic"], "E0103", "{answer}");
    }

    /// `glyph_dependencies` reads the same view: `twice`'s own example calls
    /// `twice`, which is an edge in a test, beside its two program calls of
    /// `normalize`.
    #[test]
    fn dependencies_include_the_declarations_own_tests() {
        let root = example_root();
        let value = dependencies_of(&root, "main::twice");
        let calls = value["relations"]["CALLS"]["edges"].as_array().unwrap();
        let mut got: Vec<(String, Value)> = calls
            .iter()
            .map(|e| (e["to"].as_str().unwrap().to_string(), e["context"].clone()))
            .collect();
        got.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.to_string().cmp(&b.1.to_string())));
        assert_eq!(
            got,
            vec![
                ("main::normalize".to_string(), Value::Null),
                ("main::normalize".to_string(), Value::Null),
                ("main::twice".to_string(), json!("example")),
            ],
            "{value}"
        );
        let field = value["relations"]["FIELD_ACCESS"]["not_indexed"].to_string();
        assert!(field.contains("@example"), "{value}");
    }

    // ---------------------------------------------------------------------
    // change_behavior: the caller closure and the tests that reach it
    // ---------------------------------------------------------------------

    /// Record 196 section 10's fixture. `normalize`, `shout`, `greet` and
    /// `indirect` each carry an `@example`; `shout` calls `normalize`, `greet`
    /// calls `shout`, `indirect` passes `normalize` to `apply` as a value, and
    /// `main` calls `greet` and `indirect`. `Mode` is the type the entity
    /// refusal is probed with.
    const BEHAVIOR_MAIN: &str = "module main\n\n\
        @example normalize(\"  Hi \") == \"hi\"\n\
        pub fn normalize(s: string) -> string {\n  return s.trim().toLowerCase()\n}\n\n\
        @example shout(\"a\") == \"A!\"\n\
        pub fn shout(s: string) -> string {\n  return normalize(s).toUpperCase() + \"!\"\n}\n\n\
        @example greet(\"a\") == \"Hello A!\"\n\
        pub fn greet(s: string) -> string {\n  return \"Hello \" + shout(s)\n}\n\n\
        pub fn apply(f: fn(string) -> string, s: string) -> string {\n  return f(s)\n}\n\n\
        @example indirect(\" X\") == \"x\"\n\
        pub fn indirect(s: string) -> string {\n  return apply(normalize, s)\n}\n\n\
        pub type Mode =\n  | Loud\n  | Quiet\n\n\
        pub const LIMIT: number = 3\n\n\
        pub fn main() -> string {\n  return greet(\"x\") + indirect(\"y\")\n}\n";

    fn behavior_root(text: &str) -> PathBuf {
        let root = tmp_root();
        std::fs::write(root.join("package.json"), "{\"name\":\"i\",\"glyph\":{}}").unwrap();
        write(&root, "main.glyph", text);
        root
    }

    /// The impact list as `(entity, hop, via, verdict, relation)`, in order.
    fn behavior_sites(answer: &Value) -> Vec<(String, u64, String, String, String)> {
        answer["impact"]
            .as_array()
            .unwrap_or_else(|| panic!("no `impact` in {answer}"))
            .iter()
            .map(|e| {
                (
                    e["entity"].as_str().unwrap_or("<none>").to_string(),
                    e["hop"].as_u64().unwrap_or(0),
                    e["via"].as_str().unwrap_or_default().to_string(),
                    e["verdict"].as_str().unwrap_or_default().to_string(),
                    e["relation"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect()
    }

    fn site(e: &str, hop: u64, via: &str, v: &str, r: &str) -> (String, u64, String, String, String) {
        (e.to_string(), hop, via.to_string(), v.to_string(), r.to_string())
    }

    /// The walk over record 196's fixture: every caller, its hop, the node it
    /// was reached through, and the weakest verdict along its path. `main` is
    /// reached twice, through `indirect` at hop 2 (the value read on that path
    /// makes it `UNDETERMINED`) and through `greet` at hop 3 (calls all the
    /// way down, so `ABSORBS`).
    #[test]
    fn change_behavior_walks_the_caller_closure() {
        let root = behavior_root(BEHAVIOR_MAIN);
        let mut server = Server::new(root.clone());
        let answer = impact(
            &mut server,
            json!({ "entity": "main::normalize", "change": { "kind": "change_behavior" } }),
        );
        assert_eq!(
            behavior_sites(&answer),
            vec![
                site("main::shout", 1, "main::normalize", "ABSORBS", "CALLS"),
                site("main::indirect", 1, "main::normalize", "UNDETERMINED", "REFERENCES"),
                site("main::greet", 2, "main::shout", "ABSORBS", "CALLS"),
                site("main::main", 2, "main::indirect", "UNDETERMINED", "CALLS"),
                site("main::main", 3, "main::greet", "ABSORBS", "CALLS"),
            ],
            "{answer}"
        );
        for e in answer["impact"].as_array().unwrap() {
            assert!(e["diagnostic"].is_null(), "{e}");
            assert_eq!(
                e["diagnostic_absent"], "a change that keeps the signature raises nothing at a call",
                "{e}"
            );
            assert!(e["context"].is_null(), "{e}");
        }
        let indirect = &answer["impact"][1]["because"];
        assert!(
            indirect.as_str().unwrap().contains("apply(normalize, s)"),
            "the value read is quoted: {indirect}"
        );
        assert_eq!(answer["depth_requested"], Value::Null, "{answer}");
        assert_eq!(answer["depth_answered"], 3, "{answer}");
        assert_eq!(answer["complete"], true, "{answer}");
        assert!(answer.get("next_query").is_none(), "{answer}");

        let examples: Vec<(String, Value, String, String)> = answer["examples"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                (
                    e["owner"].as_str().unwrap().to_string(),
                    e["chain"].clone(),
                    e["reach"].as_str().unwrap().to_string(),
                    e["context"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        let ex = |o: &str, chain: Value, reach: &str| {
            (o.to_string(), chain, reach.to_string(), "example".to_string())
        };
        assert_eq!(
            examples,
            vec![
                ex("main::normalize", json!(["main::normalize"]), "CALLED"),
                ex("main::shout", json!(["main::shout", "main::normalize"]), "CALLED"),
                ex("main::indirect", json!(["main::indirect", "main::normalize"]), "UNDETERMINED"),
                ex(
                    "main::greet",
                    json!(["main::greet", "main::shout", "main::normalize"]),
                    "CALLED"
                ),
            ],
            "{answer}"
        );
        assert_eq!(answer["examples"][0]["text"], "normalize(\"  Hi \") == \"hi\"", "{answer}");
        assert_eq!(answer["examples"][0]["line"], 2, "{answer}");
        assert_eq!(answer["examples"][0]["path"], "main.glyph", "{answer}");
        assert_eq!(answer["uncovered"], json!(["main::main"]), "{answer}");

        // One search per relation per node walked, each naming the classes of
        // caller the walk cannot reach.
        let searches = answer["searches"].as_array().unwrap();
        let ids: Vec<&str> = searches.iter().map(|s| s["id"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            vec![
                "CALLS:main::normalize",
                "REFERENCES:main::normalize",
                "CALLS:main::shout",
                "REFERENCES:main::shout",
                "CALLS:main::indirect",
                "REFERENCES:main::indirect",
                "CALLS:main::greet",
                "REFERENCES:main::greet",
                "CALLS:main::main",
                "REFERENCES:main::main",
            ],
            "{answer}"
        );
        for s in searches {
            let classes = s["not_indexed"].to_string();
            for class in ["function-typed record field", "npm or TypeScript", "`main` being called"] {
                assert!(classes.contains(class), "{class} missing from {s}");
            }
        }
    }

    /// The examples as `(owner, chain, reach)`, in order.
    fn behavior_examples(answer: &Value) -> Vec<(String, Value, String)> {
        answer["examples"]
            .as_array()
            .unwrap_or_else(|| panic!("no `examples` in {answer}"))
            .iter()
            .map(|e| {
                (
                    e["owner"].as_str().unwrap_or("<none>").to_string(),
                    e["chain"].clone(),
                    e["reach"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect()
    }

    /// `--depth N` keeps the sites at hop N or less and says the answer is
    /// not the whole closure, and the examples of every declaration it keeps
    /// stay in the answer whatever hop their own call would sit at: an
    /// example of `shout` covers `shout` at depth 1, and leaving it out would
    /// list `shout` under `uncovered`, which says nothing exercises it.
    #[test]
    fn change_behavior_depth_cuts_and_says_so() {
        let root = behavior_root(BEHAVIOR_MAIN);
        let mut server = Server::new(root.clone());
        let ask = |server: &mut Server, depth: u32| {
            impact(
                server,
                json!({
                    "entity": "main::normalize",
                    "change": { "kind": "change_behavior" },
                    "depth": depth
                }),
            )
        };
        let ex = |o: &str, chain: Value, reach: &str| (o.to_string(), chain, reach.to_string());

        let answer = ask(&mut server, 1);
        assert_eq!(
            behavior_sites(&answer),
            vec![
                site("main::shout", 1, "main::normalize", "ABSORBS", "CALLS"),
                site("main::indirect", 1, "main::normalize", "UNDETERMINED", "REFERENCES"),
            ],
            "{answer}"
        );
        assert_eq!(answer["complete"], false, "{answer}");
        assert_eq!(answer["depth_requested"], 1, "{answer}");
        assert_eq!(answer["depth_answered"], 1, "{answer}");
        assert_eq!(
            behavior_examples(&answer),
            vec![
                ex("main::normalize", json!(["main::normalize"]), "CALLED"),
                ex("main::shout", json!(["main::shout", "main::normalize"]), "CALLED"),
                ex("main::indirect", json!(["main::indirect", "main::normalize"]), "UNDETERMINED"),
            ],
            "{answer}"
        );
        assert_eq!(answer["uncovered"], json!([]), "{answer}");
        // Only the declarations walked past have their searches listed: the
        // callers of `shout` and `indirect` are not in the answer, so neither
        // is a search claiming to hold them.
        let ids: Vec<&str> = answer["searches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["CALLS:main::normalize", "REFERENCES:main::normalize"], "{answer}");

        // Depth 2 keeps `main` through `indirect` (a two-edge path) and drops
        // it through `greet` (three edges); `greet` is covered by its own
        // example and `main` by none.
        let answer = ask(&mut server, 2);
        assert_eq!(
            behavior_sites(&answer),
            vec![
                site("main::shout", 1, "main::normalize", "ABSORBS", "CALLS"),
                site("main::indirect", 1, "main::normalize", "UNDETERMINED", "REFERENCES"),
                site("main::greet", 2, "main::shout", "ABSORBS", "CALLS"),
                site("main::main", 2, "main::indirect", "UNDETERMINED", "CALLS"),
            ],
            "{answer}"
        );
        assert_eq!(answer["complete"], false, "{answer}");
        assert_eq!(answer["depth_requested"], 2, "{answer}");
        assert_eq!(answer["depth_answered"], 2, "{answer}");
        assert_eq!(
            behavior_examples(&answer),
            vec![
                ex("main::normalize", json!(["main::normalize"]), "CALLED"),
                ex("main::shout", json!(["main::shout", "main::normalize"]), "CALLED"),
                ex("main::indirect", json!(["main::indirect", "main::normalize"]), "UNDETERMINED"),
                ex(
                    "main::greet",
                    json!(["main::greet", "main::shout", "main::normalize"]),
                    "CALLED"
                ),
            ],
            "{answer}"
        );
        assert_eq!(answer["uncovered"], json!(["main::main"]), "{answer}");

        // A depth that reaches the whole closure is complete.
        let deep = impact(
            &mut server,
            json!({
                "entity": "main::normalize",
                "change": { "kind": "change_behavior" },
                "depth": 3
            }),
        );
        assert_eq!(deep["complete"], true, "{deep}");
        assert_eq!(deep["impact"].as_array().unwrap().len(), 5, "{deep}");
    }

    /// Only a function or a component has a behaviour to change, and the
    /// refusal names the kinds the entity does take.
    #[test]
    fn change_behavior_refuses_what_is_not_a_function() {
        let root = behavior_root(BEHAVIOR_MAIN);
        let mut server = Server::new(root.clone());
        let ask = |server: &mut Server, entity: &str| {
            impact_refused(
                server,
                json!({ "entity": entity, "change": { "kind": "change_behavior" } }),
            )
        };
        assert_eq!(
            ask(&mut server, "main::Mode"),
            "`change_behavior` is about what a function or component does; `main::Mode` is \
             a type, whose change kinds are `rename`, `remove`, `add_variant`, `remove_variant`"
        );
        let c = ask(&mut server, "main::LIMIT");
        assert!(c.contains("is a const, whose change kinds are `rename`, `remove`"), "{c}");
        let v = ask(&mut server, "main::Loud");
        assert!(v.contains("`remove_variant` on `main::Mode`"), "{v}");
        let narrowed = impact_refused(
            &mut server,
            json!({
                "entity": "main::normalize",
                "change": { "kind": "change_behavior" },
                "relations": "CALLS"
            }),
        );
        assert!(narrowed.contains("takes no `relations`"), "{narrowed}");
    }

    /// Recursion ends: each node is walked once, and the site that closes the
    /// cycle is listed without walking its caller a second time.
    #[test]
    fn change_behavior_terminates_on_recursion() {
        let root = behavior_root(
            "module main\n\n\
             pub fn ping(n: number) -> number {\n  return pong(n)\n}\n\n\
             pub fn pong(n: number) -> number {\n  return ping(n)\n}\n",
        );
        let mut server = Server::new(root.clone());
        let answer = impact(
            &mut server,
            json!({ "entity": "main::ping", "change": { "kind": "change_behavior" } }),
        );
        assert_eq!(
            behavior_sites(&answer),
            vec![
                site("main::pong", 1, "main::ping", "ABSORBS", "CALLS"),
                site("main::ping", 2, "main::pong", "ABSORBS", "CALLS"),
            ],
            "{answer}"
        );
        assert_eq!(answer["uncovered"], json!(["main::pong"]), "{answer}");
    }

    /// Exact or absent: a caller that reaches the function only through a
    /// function-typed record field is not in the answer, and every search
    /// names that class under `not_indexed`. The place the function is stored
    /// is a value read, listed as `UNDETERMINED`.
    #[test]
    fn change_behavior_names_a_call_through_a_field_and_lists_no_caller() {
        let root = behavior_root(
            "module main\n\n\
             @example normalize(\"A\") == \"a\"\n\
             pub fn normalize(s: string) -> string {\n  return s.toLowerCase()\n}\n\n\
             pub type Handler = { run: fn(string) -> string, }\n\n\
             pub fn handler() -> Handler {\n  return { run: normalize, }\n}\n\n\
             pub fn via_field(h: Handler) -> string {\n  return h.run(\"Q\")\n}\n",
        );
        let mut server = Server::new(root.clone());
        let answer = impact(
            &mut server,
            json!({ "entity": "main::normalize", "change": { "kind": "change_behavior" } }),
        );
        assert_eq!(
            behavior_sites(&answer),
            vec![site("main::handler", 1, "main::normalize", "UNDETERMINED", "REFERENCES")],
            "{answer}"
        );
        assert!(!answer.to_string().contains("via_field"), "{answer}");
        let calls = answer["searches"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == "CALLS:main::normalize")
            .cloned()
            .unwrap();
        assert!(
            calls["not_indexed"].to_string().contains("function-typed record field"),
            "{calls}"
        );
    }

    /// A component is walked through its JSX elements, which call it when
    /// they render, and an element is `ABSORBS` like a call.
    #[test]
    fn change_behavior_walks_a_component_through_its_elements() {
        let root = behavior_root(
            "module main\n\n\
             pub component Badge(props: { label: string, }) {\n  return <span>{props.label}</span>\n}\n\n\
             pub component Card(props: { title: string, }) {\n  return <div><Badge label={props.title} /></div>\n}\n",
        );
        let mut server = Server::new(root.clone());
        let answer = impact(
            &mut server,
            json!({ "entity": "main::Badge", "change": { "kind": "change_behavior" } }),
        );
        assert_eq!(
            behavior_sites(&answer),
            vec![site("main::Card", 1, "main::Badge", "ABSORBS", "REFERENCES")],
            "{answer}"
        );
    }

    /// F9 of record 255: the article fix rewrites the word "a" only.
    #[test]
    fn int_article_rewrites_the_word_a_only() {
        assert_eq!(super::int_article("accepts a `int` value".to_string()), "accepts an `int` value");
        assert_eq!(super::int_article("a `int` first".to_string()), "an `int` first");
        assert_eq!(super::int_article("the data `int` field".to_string()), "the data `int` field");
        assert_eq!(super::int_article("a `int`, a `int`".to_string()), "an `int`, an `int`");
    }
}
