//! The overlay: what the server analyses, and what it analyses it inside.
//!
//! Two rules, and everything here is one of them.
//!
//! **The text.** The editor's buffer for a file it has open, the file on disk
//! for everything else. `didOpen` and `didChange` write the buffer, `didClose`
//! drops it and disk becomes the truth again, and every read goes through
//! [`overlay_text`] so no query can pick the other one by accident.
//!
//! **The project.** A file is analysed inside the project its imports are
//! counted from (D41), not on its own. That is what lets the editor answer
//! about a name another module declares: the type of an imported function at
//! its call site, the type of a field read off an imported record, the
//! signature behind a binding in an `import m { N }` list. Until 0.1.124 the
//! server registered the buffers an editor opened and nothing else, so every
//! one of those positions answered `null` in an editor while `glyph query
//! hover` answered from the command line (G235). The tool being ahead of the
//! editor is the wrong way round for a pair of surfaces that are meant to give
//! one answer (G219).
//!
//! Underneath both is the compiler's own incremental model: one [`CompilerDb`]
//! per project the session has touched, each holding a `SourceFile` input per
//! file it has read and a registered project file list. Writing text into an
//! input is the only write on the request path, and salsa decides from there
//! what has to run again.
//!
//! ## What a keystroke costs
//!
//! A keystroke writes one input. It does not walk the tree, it does not re-read
//! a file it did not change, and it does not re-register the project: the entry
//! list is pushed only when the set of files actually changes, because
//! `ProjectFiles::entries` is read directly by the cross-module queries and
//! rewriting it would invalidate every one of them. Editing a function body
//! re-runs that file's `module_exports`, which produces the same set of names,
//! so salsa backdates it and no sibling module is re-analysed.
//!
//! The disk half is refreshed on the events that can mean a file changed
//! behind the editor's back and on no others: a `didOpen`, a `didSave`, a
//! watched-file notification, and the workspace-wide queries, which walk the
//! tree anyway. See [`Workspace::rescan`].
//!
//! What the project costs, measured against the server that analysed each
//! buffer on its own, by `benchmarks/lsp-latency/measure.py`: between one and
//! four percent on the keystroke across the 535, 1,652 and 2,205-line sweep,
//! and the same on a workspace-wide references. The table and the caveats are
//! in `benchmarks/lsp-latency/README.md` under "The project measurement".
//!
//! What the incremental model itself cost, measured the same way when it
//! landed, against the server that re-ran the front end on every request.
//! Medians of 100 samples over the 2,205-line
//! `examples/apps/minilang/main.glyph`:
//!
//! | | before | after |
//! |---|---|---|
//! | keystroke to squiggle | 15.96 ms | 13.78 ms |
//! | editor burst | 64.38 ms | 16.97 ms |
//! | repeated workspace references | 13.96 ms | 1.44 ms |
//!
//! The burst is a keystroke and then hover, definition and document symbols
//! over the new text; without the overlay all four ran the front end again on
//! text it had just analysed. The references row is over `examples/apps/csvql`,
//! eleven files, asked a second time with nothing changed in between. What
//! makes that reuse total rather than partial is that the second request
//! executes no query at all, which the
//! `a_second_request_over_an_unchanged_buffer_executes_nothing` test below
//! holds it to against a salsa event log.
//!
//! The keystroke was the number at risk, and it is the reason this module was
//! written once and held. Filling the model ran a per-declaration layer that
//! cloned a sliced `ResolvedModule` for every declaration, which cost 17.9 ms
//! on this file and pushed the keystroke to 33.4 ms, worse than the server that
//! re-analysed everything. That fill now costs 0.70 ms and the keystroke lands
//! below where it started.
//!
//! One thing did not improve. The keystroke's growth with file size steepens
//! from n^1.49 to n^1.64 over the 535, 1,652 and 2,205-line sweep, because the
//! small file gains proportionally more than the large one. Every size measured
//! is faster than before, so this is where to look first if a file well past
//! the sweep ever feels slow.
//!
//! ## What this is not
//!
//! It is not the MCP server's database. That one is keyed on disk truth and
//! answers an agent; this one is keyed on buffer truth and answers an editor.
//! They are peers over one compiler model, and neither is built on the other:
//! a `SourceFile` holds one text, and an unsaved keystroke is not a question a
//! disk-backed store can answer. What they do share is the reading itself
//! (`analysis::hover_in`), so the two surfaces cannot give one position two
//! answers.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glyph_db::{CompilerDb, SourceFile};
use glyph_resolver::{build_prelude, ModuleGraph, StdlibStubs};
use tower_lsp::lsp_types::Url;

use crate::analysis::{analysis_in, hover_in, module_outline, Analysis};
use crate::diagnostic::{project_file_diagnostics_staged, project_tables, Diagnostic, Stages, StagesRan};
use crate::project_config::{load_project_config, ProjectConfig};
use crate::{collect_glyph_files, module_path_of};

/// How many project databases stay live at once, least-recently-used evicted.
///
/// A database retains roughly 35x the source it analysed and `glyph-db` evicts
/// nothing on its own, so an unbounded map is a leak in a server that runs for
/// as long as the editor does. Four is what the MCP server holds, and for the
/// same reason: a monorepo user moving between two or three marked apps must
/// not pay a re-index on every switch.
const MAX_LIVE_PROJECTS: usize = 4;

/// The text the overlay says `uri` holds: the editor's buffer when it has the
/// file open, the bytes on disk otherwise. `None` when the editor does not have
/// it open and it cannot be read (it was deleted, or the URI does not name a
/// file at all).
fn overlay_text(uri: &Url, open: &HashMap<Url, String>) -> Option<String> {
    if let Some(text) = open.get(uri) {
        return Some(text.clone());
    }
    std::fs::read_to_string(uri.to_file_path().ok()?).ok()
}

/// One file inside a project database.
struct Handle {
    file: SourceFile,
    /// The module path this file answers an `import` under, counted from the
    /// project root, or `None` for a file that is not under it.
    ///
    /// A non-member is readable — the workspace-wide queries range over files
    /// outside any one project, and a document the editor opened from
    /// somewhere else still gets its own diagnostics — but it never reaches
    /// the registered entry list. A file that is not a member of the project
    /// must not answer another module's `import`, which is exactly what
    /// putting it in the list would make it do.
    module_path: Option<String>,
}

/// One project's incremental model: its database, the files it has read, and
/// the entry list last registered with it.
///
/// Keyed by *project* root rather than by the editor's workspace folder because
/// module paths are counted per project (D41). Merging two projects into one
/// database would merge their module namespaces, so a sibling `lib` in one
/// project would answer an `import lib` in the other.
struct ProjectDb {
    root: PathBuf,
    db: CompilerDb,
    /// Every file this database has read, member or not.
    handles: HashMap<Url, Handle>,
    /// The entry list last pushed to the database, so `set_project` fires only
    /// when the set actually changed. The cross-module queries read
    /// `ProjectFiles::entries` directly, so a write of an identical list
    /// invalidates every memoized imported declaration for nothing.
    entries: Vec<(String, SourceFile)>,
    /// The `glyph` key governing this root (D74), re-read on every scan, so
    /// an edit to `package.json` reaches the next list without a restart.
    config: ProjectConfig,
}

impl ProjectDb {
    fn new(root: PathBuf, stdlib: &Arc<StdlibStubs>, sink: Option<&glyph_db::EventSink>) -> Self {
        let graph: Arc<dyn ModuleGraph + Send + Sync> = stdlib.clone();
        let db = match sink {
            Some(sink) => {
                CompilerDb::with_event_sink(build_prelude(), graph, Arc::clone(sink))
            }
            None => CompilerDb::new(build_prelude(), graph),
        };
        // React's hooks are typed only against the `@types/react` the
        // project installs (G257, D82).
        let mut db = db;
        db.set_react_types_from(&root);
        ProjectDb {
            root,
            db,
            handles: HashMap::new(),
            entries: Vec::new(),
            config: ProjectConfig::default(),
        }
    }

    /// Bring `uri`'s input in line with the overlay and hand back its handle.
    ///
    /// Writing text that is byte-identical to what the input already holds is
    /// free (`set_file_text` compares first), so a request that changes nothing
    /// invalidates nothing. Does not touch the entry list; the callers that can
    /// change it say so themselves.
    fn write(&mut self, uri: &Url, open: &HashMap<Url, String>) -> Option<SourceFile> {
        let text = overlay_text(uri, open)?;
        if let Some(handle) = self.handles.get(uri) {
            let file = handle.file;
            self.db.set_file_text(file, text);
            return Some(file);
        }
        let path = uri.to_file_path().ok();
        let module_path = path
            .as_deref()
            .and_then(|p| module_path_of(&self.root, p));
        let name = path
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| uri.to_string());
        let file = SourceFile::new(&self.db, name, text);
        self.handles.insert(
            uri.clone(),
            Handle {
                file,
                module_path,
            },
        );
        Some(file)
    }

    /// `uri`'s handle, reading it into the database if this is the first time
    /// the project has been asked about it.
    ///
    /// A file that is neither open nor readable is dropped rather than left
    /// holding what it used to say, and dropping a member is a change to the
    /// project, so the entry list is re-pushed for it.
    fn file(&mut self, uri: &Url, open: &HashMap<Url, String>) -> Option<SourceFile> {
        let known = self.handles.contains_key(uri);
        match self.write(uri, open) {
            Some(file) => {
                if !known {
                    self.publish();
                }
                Some(file)
            }
            None => {
                if known {
                    self.handles.remove(uri);
                    self.publish();
                }
                None
            }
        }
    }

    /// Re-read every file the project has on disk, and notice files that
    /// appeared or went away.
    ///
    /// This is the expensive half and it is deliberately not on the request
    /// path: see [`Workspace::rescan`] for when it runs.
    fn scan(&mut self, open: &HashMap<Url, String>) {
        self.config = load_project_config(&self.root);
        let mut walked = Vec::new();
        collect_glyph_files(&self.root, &mut walked);
        let mut seen: HashSet<Url> = HashSet::new();
        for path in walked {
            let Ok(uri) = Url::from_file_path(&path) else {
                continue;
            };
            self.write(&uri, open);
            seen.insert(uri);
        }
        // A member the walk no longer reaches was deleted or moved, and the
        // project has to stop answering an `import` with it. A non-member is
        // left alone: the walk was never what put it here, so the walk not
        // finding it says nothing. Neither is an open buffer, which may be a
        // file that has never been saved.
        self.handles
            .retain(|uri, h| h.module_path.is_none() || seen.contains(uri) || open.contains_key(uri));
        // An unsaved new file under the root is a member no walk can see.
        for uri in open.keys() {
            if !seen.contains(uri) {
                self.write(uri, open);
            }
        }
        self.publish();
    }

    /// Register the members with the database, if the set has changed.
    ///
    /// One entry per module path, because a project file list holding a path
    /// twice is a module whose exports are whichever of the two the aggregation
    /// happened to read last. Two URIs can name one file (a symlinked
    /// directory, a client that sends a path the walk spells differently), and
    /// the URI the editor opened is the one that keeps the slot: it is the one
    /// carrying the buffer.
    fn publish(&mut self) {
        let mut by_uri: Vec<(&Url, &Handle)> = self.handles.iter().collect();
        by_uri.sort_by(|a, b| a.0.cmp(b.0));
        let mut by_module: std::collections::BTreeMap<String, SourceFile> =
            std::collections::BTreeMap::new();
        for (_, handle) in by_uri {
            if let Some(module_path) = &handle.module_path {
                by_module.entry(module_path.clone()).or_insert(handle.file);
            }
        }
        let entries: Vec<(String, SourceFile)> = by_module.into_iter().collect();
        if entries != self.entries {
            self.db.set_project(entries.clone());
            self.entries = entries;
        }
    }
}

/// The editor's buffers and the project models they feed.
///
/// Memory: each database keeps every memo it has computed, so the cost scales
/// with the source the server has actually analysed, at roughly 35x its size
/// (the figure the MCP server measured: 39.5 MB of memo for 1.1 MB of
/// `.glyph`). Nothing is evicted inside a database; whole projects are, at
/// [`MAX_LIVE_PROJECTS`].
pub(crate) struct Workspace {
    /// The stdlib stub graph, shared by every project database. Built once,
    /// because it is the same graph on every keystroke.
    stdlib: Arc<StdlibStubs>,
    /// The editor's buffers, by document URI. Authoritative over disk for as
    /// long as the editor says the file is open, in every project that holds
    /// the file.
    open: HashMap<Url, String>,
    /// The live project models, most-recently-used first.
    projects: Vec<ProjectDb>,
    /// Set only by tests, which use it to prove a repeat request executed no
    /// queries. `None` in the shipped server, where salsa installs no callback.
    sink: Option<glyph_db::EventSink>,
}

/// Spell each diagnostic's next query against the file's absolute path. The
/// editor has no working directory a relative path could be read from, and
/// an absolute one runs from anywhere.
fn attach_next_at(diagnostics: &mut [Diagnostic], uri: &Url) {
    let Ok(path) = uri.to_file_path() else { return };
    let shown = path.to_string_lossy();
    for d in diagnostics {
        d.attach_next(&shown);
    }
}

impl Workspace {
    pub(crate) fn new() -> Self {
        Workspace {
            stdlib: Arc::new(StdlibStubs::new()),
            open: HashMap::new(),
            projects: Vec::new(),
            sink: None,
        }
    }

    /// The same workspace, over databases that report every salsa event to
    /// `sink`. Tests use it to prove a second request over an unchanged buffer
    /// executes nothing; there is no other way to observe the runtime from
    /// outside `glyph-db`.
    #[cfg(test)]
    fn with_event_sink(sink: glyph_db::EventSink) -> Self {
        Workspace {
            stdlib: Arc::new(StdlibStubs::new()),
            open: HashMap::new(),
            projects: Vec::new(),
            sink: Some(sink),
        }
    }

    /// Record the editor's buffer for `uri`.
    ///
    /// The buffer goes into the overlay and into every live project that has
    /// already read this file, so an unsaved edit is what the file's own
    /// project sees *and* what a project that merely contains it sees. A
    /// project that has not read the file yet needs no write: it will read the
    /// buffer the first time it is asked.
    ///
    /// This and [`Workspace::close`] are the only writers of the overlay.
    pub(crate) fn set_buffer(&mut self, uri: &Url, text: String) {
        self.open.insert(uri.clone(), text.clone());
        for project in &mut self.projects {
            if let Some(handle) = project.handles.get(uri) {
                let file = handle.file;
                project.db.set_file_text(file, text.clone());
            }
        }
    }

    /// Forget the editor's buffer for `uri`: the file on disk is the truth
    /// again, in every project that holds it.
    pub(crate) fn close(&mut self, uri: &Url) {
        self.open.remove(uri);
        let open = &self.open;
        for project in &mut self.projects {
            if project.handles.contains_key(uri) {
                project.file(uri, open);
            }
        }
    }

    /// The open buffer's text, or `None` for a file the editor does not have
    /// open. The per-document requests answer only for open documents, which
    /// is what this returning `None` means at their call sites.
    pub(crate) fn buffer(&self, uri: &Url) -> Option<String> {
        self.open.get(uri).cloned()
    }

    /// Whether the editor has this document open.
    pub(crate) fn is_open(&self, uri: &Url) -> bool {
        self.open.contains_key(uri)
    }

    /// The live model for the project rooted at `root`, most-recently-used
    /// first. A root the session has not seen is indexed once, here, and the
    /// index is what every later request reads from.
    ///
    /// Returns the index rather than a borrow so a caller can hold the
    /// database and the overlay at the same time; they are separate fields and
    /// the borrow checker will allow it only if nothing goes through `&mut
    /// self` in between.
    fn project(&mut self, root: &Path) -> usize {
        match self.projects.iter().position(|p| p.root == root) {
            Some(i) => {
                let project = self.projects.remove(i);
                self.projects.insert(0, project);
            }
            None => {
                let mut project =
                    ProjectDb::new(root.to_path_buf(), &self.stdlib, self.sink.as_ref());
                project.scan(&self.open);
                self.projects.insert(0, project);
                self.projects.truncate(MAX_LIVE_PROJECTS);
            }
        }
        0
    }

    /// Re-read the project at `root` from disk.
    ///
    /// Called for the events that can mean a file changed behind the editor's
    /// back: a document being opened, a save. Never from a keystroke and never
    /// from a position request, because the walk and the reads are the one cost
    /// in this module that scales with the project rather than with the edit.
    ///
    /// A root this session has not seen is indexed rather than re-read, which
    /// is the same walk once instead of twice: the first `didOpen` in a project
    /// arrives here with nothing to refresh.
    pub(crate) fn rescan(&mut self, root: &Path) {
        let known = self.projects.iter().any(|p| p.root == root);
        let i = self.project(root);
        if known {
            let open = &self.open;
            self.projects[i].scan(open);
        }
    }

    /// Re-read every project this session has open.
    ///
    /// What a watched-file notification asks for. The path it names says which
    /// project the *file* belongs to, which is not the same question: a file
    /// can be a member of a project rooted above it as well, and a deleted one
    /// names a root that may never have been a project at all. Every live model
    /// is at most [`MAX_LIVE_PROJECTS`] walks, and the notification arrives when
    /// something outside the editor changed the tree, not while anyone types.
    pub(crate) fn rescan_live(&mut self) {
        for i in 0..self.projects.len() {
            let open = &self.open;
            self.projects[i].scan(open);
        }
    }

    /// The diagnostics for `uri` and the text they are in coordinates of, read
    /// inside the project at `root`.
    ///
    /// The list is `glyph check`'s for the file, assembled by the function the
    /// `glyph_diagnostics` tool calls (`project_file_diagnostics`), so the
    /// editor, the agent and the command line cannot report one file three
    /// ways. Until 0.1.131 the editor assembled its own list and stopped after
    /// the checker, so a file the emitter refuses (E0302 to E0305) showed
    /// clean in the editor while `glyph check` failed it (G295).
    ///
    /// `stages` says whether the emitter runs. The server publishes
    /// [`Stages::FrontEnd`] on every keystroke and [`Stages::All`] once typing
    /// pauses, because the emitter is the one stage whose cost on a large file
    /// is comparable to the whole front end's (see `EMIT_DEBOUNCE` in
    /// `lib.rs`).
    ///
    /// The project's tables are rebuilt on every call. The front-end queries
    /// under them are memo reads for every module the keystroke did not touch;
    /// the scan over the modules' ASTs is not memoized, and measured 0.2 ms on
    /// the 2,205-line `minilang/main.glyph`.
    pub(crate) fn diagnostics(
        &mut self,
        root: &Path,
        uri: &Url,
        stages: Stages,
    ) -> Option<(&str, Vec<Diagnostic>)> {
        self.diagnostics_staged(root, uri, stages)
            .map(|(text, list, _)| (text, list))
    }

    /// [`Workspace::diagnostics`], and which stages ran on the file.
    pub(crate) fn diagnostics_staged(
        &mut self,
        root: &Path,
        uri: &Url,
        stages: Stages,
    ) -> Option<(&str, Vec<Diagnostic>, StagesRan)> {
        let i = self.project(root);
        let open = &self.open;
        let project = &mut self.projects[i];
        let file = project.file(uri, open)?;
        // A member's module path is what its siblings import it by. A file
        // outside the root has none, and is checked under its own stem the way
        // the `glyph_diagnostics` tool checks one (`module_key`).
        let module_path = project
            .handles
            .get(uri)
            .and_then(|h| h.module_path.clone())
            .unwrap_or_else(|| {
                uri.to_file_path()
                    .ok()
                    .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
                    .unwrap_or_default()
            });
        let mut entries: Vec<(&str, SourceFile)> = project
            .entries
            .iter()
            .map(|(m, f)| (m.as_str(), *f))
            .collect();
        // A non-member is in the scan too, as the tool puts it there: its own
        // declarations are what its own emission reads.
        if !entries.iter().any(|(_, f)| *f == file) {
            entries.push((module_path.as_str(), file));
        }
        let tables = project_tables(&project.db, &entries);
        let (mut diagnostics, ran) =
            project_file_diagnostics_staged(
                &project.db,
                file,
                &module_path,
                &tables,
                &project.config.policy,
                stages,
            );
        attach_next_at(&mut diagnostics, uri);
        Some((file.source_text(&project.db).as_str(), diagnostics, ran))
    }

    /// The full list of every module of the project at `root`, each with its
    /// URI and, when the list is not empty, the text it is in coordinates of:
    /// what `glyph check --no-tsc` reports over the project, file by file.
    /// Each of `also` that is not a member (an open document outside the
    /// root) is added with its own list, the one [`Workspace::diagnostics`]
    /// gives it. Each entry carries the stages that ran on the file. Sorted
    /// by URI.
    ///
    /// The `glyph/applyEdit` gate reads this before and after swapping its
    /// candidates in, because a file's list depends on its siblings: an
    /// import names their exports, and E0112 is decided by whether anything
    /// in the project imports the module (G310). Every member is read rather
    /// than the files importing the edited one, because E0112 runs along the
    /// import edge the other way, so no closure over importers covers it.
    ///
    /// The tables are built once from the members alone, the set `glyph
    /// check` scans, so a non-member open buffer cannot make a member look
    /// imported.
    pub(crate) fn project_diagnostics(
        &mut self,
        root: &Path,
        also: &[Url],
    ) -> Vec<(Url, Vec<Diagnostic>, Option<String>, StagesRan)> {
        let i = self.project(root);
        let open = &self.open;
        let project = &mut self.projects[i];
        // Read an edited document the project has not seen yet, so it is a
        // member from the first list on rather than only after the swap.
        for uri in also {
            project.file(uri, open);
        }
        let uri_of: HashMap<SourceFile, &Url> =
            project.handles.iter().map(|(u, h)| (h.file, u)).collect();
        let members: Vec<(Url, SourceFile, String)> = project
            .entries
            .iter()
            .filter_map(|(module_path, file)| {
                Some(((*uri_of.get(file)?).clone(), *file, module_path.clone()))
            })
            .collect();
        let entries: Vec<(&str, SourceFile)> = project
            .entries
            .iter()
            .map(|(m, f)| (m.as_str(), *f))
            .collect();
        let tables = project_tables(&project.db, &entries);
        let mut out: Vec<(Url, Vec<Diagnostic>, Option<String>, StagesRan)> = members
            .iter()
            .map(|(uri, file, module_path)| {
                let (mut list, ran) = project_file_diagnostics_staged(
                    &project.db,
                    *file,
                    module_path,
                    &tables,
                    &project.config.policy,
                    Stages::All,
                );
                attach_next_at(&mut list, uri);
                let text = (!list.is_empty()).then(|| file.source_text(&project.db).clone());
                (uri.clone(), list, text, ran)
            })
            .collect();
        for uri in also {
            if out.iter().any(|(u, ..)| u == uri) {
                continue;
            }
            if let Some((text, list, ran)) = self.diagnostics_staged(root, uri, Stages::All) {
                let text = (!list.is_empty()).then(|| text.to_string());
                out.push((uri.clone(), list, text, ran));
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// The `E0116` list of every live project's manifest, keyed by the
    /// manifest's URI, with the manifest text the ranges are in. A project
    /// whose manifest is clean is in the list with no diagnostics, so a
    /// publish of it clears what an earlier one showed.
    pub(crate) fn config_diagnostics(&self) -> Vec<(Url, String, Vec<Diagnostic>)> {
        let mut out: Vec<(Url, String, Vec<Diagnostic>)> = Vec::new();
        for project in &self.projects {
            let Some(manifest) = &project.config.manifest else { continue };
            let Ok(uri) = Url::from_file_path(manifest) else { continue };
            if out.iter().any(|(u, ..)| *u == uri) {
                continue;
            }
            out.push((uri, project.config.text.clone(), project.config.diagnostics(&project.root)));
        }
        out
    }

    /// The analysis of `uri` and the text its spans index into. `None` when the
    /// document does not parse or its symbols do not collect.
    pub(crate) fn view(&mut self, root: &Path, uri: &Url) -> Option<(&str, Analysis)> {
        let i = self.project(root);
        let open = &self.open;
        let project = &mut self.projects[i];
        let file = project.file(uri, open)?;
        let analysis = analysis_in(&project.db, file)?;
        Some((file.source_text(&project.db).as_str(), analysis))
    }

    /// [`Workspace::view`], restricted to a document the editor has open.
    ///
    /// Every per-document request goes through this rather than through `view`,
    /// because answering a hover about a file nobody opened out of its bytes on
    /// disk is not what the request asked. The disk half of the overlay is for
    /// the workspace-wide queries, which do range over files the editor never
    /// opened.
    pub(crate) fn open_view(&mut self, root: &Path, uri: &Url) -> Option<(&str, Analysis)> {
        if !self.is_open(uri) {
            return None;
        }
        self.view(root, uri)
    }

    /// The hover text at `offset` in `uri`, read inside the project at `root`.
    ///
    /// Separate from [`Workspace::open_view`] because the reading needs the
    /// database itself and an [`Analysis`] does not carry one: the cross-module
    /// half of a hover is a set of salsa queries over the declaring module, not
    /// a lookup in this file's own tables. The function it calls is the one
    /// `glyph query hover` calls.
    pub(crate) fn hover(&mut self, root: &Path, uri: &Url, offset: usize) -> Option<String> {
        if !self.is_open(uri) {
            return None;
        }
        let i = self.project(root);
        let open = &self.open;
        let project = &mut self.projects[i];
        let file = project.file(uri, open)?;
        hover_in(&project.db, file, offset)
    }

    /// The document outline of `uri`, from the memoized parse.
    pub(crate) fn outline(
        &mut self,
        root: &Path,
        uri: &Url,
    ) -> Option<(&str, Vec<crate::analysis::OutlineSymbol>)> {
        let i = self.project(root);
        let open = &self.open;
        let project = &mut self.projects[i];
        let file = project.file(uri, open)?;
        let parsed = glyph_db::parse_module(&project.db, file);
        let outline = module_outline(parsed.module()?);
        Some((file.source_text(&project.db).as_str(), outline))
    }

    /// Run `f` over the project at `root` as the implementation and call
    /// hierarchy core reads it: its database and its member files, every open
    /// buffer written first so the answer is about what the editor shows.
    pub(crate) fn with_view<R>(
        &mut self,
        root: &Path,
        f: impl FnOnce(&crate::mcp::hierarchy::View<'_>) -> R,
    ) -> R {
        let i = self.project(root);
        let open = &self.open;
        let project = &mut self.projects[i];
        let uris: Vec<Url> = open.keys().cloned().collect();
        for uri in &uris {
            if project.handles.contains_key(uri) {
                project.write(uri, open);
            }
        }
        let mut members: Vec<crate::mcp::hierarchy::Member> = project
            .handles
            .iter()
            .filter_map(|(uri, h)| {
                Some(crate::mcp::hierarchy::Member {
                    path: uri.to_file_path().ok()?,
                    module: h.module_path.clone()?,
                    file: h.file,
                })
            })
            .collect();
        members.sort_by(|a, b| a.path.cmp(&b.path));
        let mut seen: HashSet<String> = HashSet::new();
        members.retain(|m| seen.insert(m.module.clone()));
        let view = crate::mcp::hierarchy::View {
            db: &project.db,
            members,
        };
        f(&view)
    }

    /// Every `.glyph` document in the workspace, in the order a walk of `root`
    /// finds them, followed by any open document the walk did not reach (a new
    /// file that has never been saved). The per-file input to a workspace-wide
    /// references or rename.
    ///
    /// Only the URIs: each one is read through the overlay when the caller asks
    /// for it, so a file the editor has open answers with the unsaved buffer
    /// and every other file answers with what is on disk.
    pub(crate) fn workspace_docs(&self, root: &Path) -> Vec<Url> {
        let mut files: Vec<PathBuf> = Vec::new();
        collect_glyph_files(root, &mut files);
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for path in files {
            let Ok(uri) = Url::from_file_path(&path) else {
                continue;
            };
            seen.insert(uri.clone());
            out.push(uri);
        }
        for uri in self.open.keys() {
            if !seen.contains(uri) {
                out.push(uri.clone());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A clean two-declaration module, and the same module with the annotation
    /// on `x` broken. The second is what a keystroke turns the first into.
    /// `f` is `pub` because a module that exports nothing draws E0112 from
    /// `glyph check`, and the editor publishes what `glyph check` reports.
    const CLEAN: &str = "module m\npub fn f() -> void {\n  let x: string = \"a\"\n  print(x)\n}\n";
    const BROKEN: &str = "module m\npub fn f() -> void {\n  let x: string = 42\n  print(x)\n}\n";

    fn tmp_dir(name: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir()
            .join(format!("glyph_overlay_{name}_{}_{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        // macOS resolves the system temp directory through a symlink, and a
        // project root that is not the spelling the file URIs carry makes
        // every membership test fail.
        std::fs::canonicalize(&dir).expect("canonical temp dir")
    }

    /// Write `text` to `dir/name.glyph` and return its URI.
    fn on_disk(dir: &Path, name: &str, text: &str) -> Url {
        let path = dir.join(format!("{name}.glyph"));
        std::fs::write(&path, text).expect("write");
        Url::from_file_path(&path).expect("uri")
    }

    /// The text the model holds for `uri`, which is what the overlay put
    /// there. `None` when the overlay has no text for it at all.
    fn model_text(ws: &mut Workspace, root: &Path, uri: &Url) -> Option<String> {
        let i = ws.project(root);
        let open = &ws.open;
        let project = &mut ws.projects[i];
        let file = project.file(uri, open)?;
        Some(file.source_text(&project.db).clone())
    }

    /// The diagnostic codes for `uri`, in order.
    fn codes(ws: &mut Workspace, root: &Path, uri: &Url) -> Vec<String> {
        ws.diagnostics(root, uri, Stages::All)
            .map(|(_, ds)| ds.into_iter().map(|d| d.code).collect())
            .unwrap_or_default()
    }

    /// The offset of the `n`th occurrence of `needle` in `text`, plus `skip`
    /// bytes, for pointing a hover at a name inside a line.
    fn at(text: &str, needle: &str, skip: usize) -> usize {
        text.find(needle).expect("needle in fixture") + skip
    }

    /// The editor's truth is the buffer it just sent, not the one before it.
    ///
    /// This is the failure the overlay exists to make impossible: a request
    /// that lands after a `didChange` must be answered from the text that
    /// change carried. A server that analysed a stale buffer would still pass
    /// every other test here, because every other test only ever writes once.
    #[test]
    fn a_request_after_a_change_sees_the_new_buffer() {
        let dir = tmp_dir("change");
        let uri = on_disk(&dir, "m", CLEAN);
        let mut ws = Workspace::new();

        ws.set_buffer(&uri, CLEAN.to_string());
        assert!(codes(&mut ws, &dir, &uri).is_empty(), "the clean buffer is clean");

        ws.set_buffer(&uri, BROKEN.to_string());
        let after = codes(&mut ws, &dir, &uri);
        assert!(!after.is_empty(), "the changed buffer must be re-analysed");
        let (text, _) = ws.view(&dir, &uri).expect("analysis");
        assert_eq!(text, BROKEN, "the analysis is of the text the editor sent");

        // And back: an undo is a change like any other.
        ws.set_buffer(&uri, CLEAN.to_string());
        assert!(codes(&mut ws, &dir, &uri).is_empty(), "the undo is re-analysed too");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file the editor never opened is read from disk.
    ///
    /// The workspace-wide queries range over files nobody has open, and this is
    /// where the overlay's other half lives.
    #[test]
    fn a_file_the_editor_never_opened_is_read_from_disk() {
        let dir = tmp_dir("disk");
        let uri = on_disk(&dir, "m", BROKEN);
        let mut ws = Workspace::new();

        assert!(!ws.is_open(&uri), "nobody opened it");
        assert_eq!(model_text(&mut ws, &dir, &uri).as_deref(), Some(BROKEN), "read from disk");
        assert!(
            !codes(&mut ws, &dir, &uri).is_empty(),
            "the bytes on disk are what gets analysed"
        );
        assert!(
            ws.open_view(&dir, &uri).is_none(),
            "a per-document request still answers only for an open document"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// While the editor holds a file open, its buffer outranks the bytes on
    /// disk; when it closes it, disk is the truth again.
    #[test]
    fn the_open_buffer_outranks_the_file_on_disk() {
        let dir = tmp_dir("both");
        let uri = on_disk(&dir, "m", BROKEN);
        let mut ws = Workspace::new();

        // Unsaved edits fix the file: the buffer is clean, disk is not.
        ws.set_buffer(&uri, CLEAN.to_string());
        assert_eq!(model_text(&mut ws, &dir, &uri).as_deref(), Some(CLEAN));
        assert!(codes(&mut ws, &dir, &uri).is_empty(), "the buffer is what counts");

        ws.close(&uri);
        assert_eq!(model_text(&mut ws, &dir, &uri).as_deref(), Some(BROKEN), "disk again");
        assert!(!codes(&mut ws, &dir, &uri).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file that is neither open nor readable answers nothing, rather than
    /// answering with what it used to say.
    #[test]
    fn a_deleted_file_stops_answering() {
        let dir = tmp_dir("gone");
        let uri = on_disk(&dir, "m", CLEAN);
        let mut ws = Workspace::new();
        assert_eq!(model_text(&mut ws, &dir, &uri).as_deref(), Some(CLEAN));

        std::fs::remove_file(uri.to_file_path().unwrap()).expect("delete");
        assert_eq!(model_text(&mut ws, &dir, &uri), None);
        assert!(ws.view(&dir, &uri).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The claim the release is about: a second request over an unchanged
    /// buffer runs no compiler work at all.
    ///
    /// `WillExecute` is the only salsa event that means a query body ran. The
    /// first analysis executes plenty; the second must execute none. Without
    /// this the overlay could be re-running everything and every other test
    /// here would still pass, which is exactly how a cache with a permanent
    /// zero hit rate ships.
    #[test]
    fn a_second_request_over_an_unchanged_buffer_executes_nothing() {
        let dir = tmp_dir("memo");
        let uri = on_disk(&dir, "m", CLEAN);
        let (log, sink) = event_log();
        let mut ws = Workspace::with_event_sink(sink);

        ws.set_buffer(&uri, CLEAN.to_string());
        let _ = ws.diagnostics(&dir, &uri, Stages::All);
        let first: Vec<String> = std::mem::take(&mut *log.lock().unwrap());
        assert!(
            first.iter().any(|q| q.contains("parse_module")),
            "the first analysis parses: {first:?}"
        );

        // Everything an editor fires after a keystroke, over the same buffer.
        let _ = ws.view(&dir, &uri);
        let _ = ws.outline(&dir, &uri);
        let _ = ws.diagnostics(&dir, &uri, Stages::All);
        let second: Vec<String> = std::mem::take(&mut *log.lock().unwrap());
        assert!(
            second.is_empty(),
            "a repeat request must execute no query, ran: {second:?}"
        );

        // A real edit does execute again, so the assertion above is a live
        // instrument rather than a claim about an inert database.
        ws.set_buffer(&uri, BROKEN.to_string());
        let _ = ws.diagnostics(&dir, &uri, Stages::All);
        let third: Vec<String> = std::mem::take(&mut *log.lock().unwrap());
        assert!(!third.is_empty(), "an edit re-executes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Writing the buffer the editor already sent changes nothing, so it
    /// invalidates nothing. `didChange` can arrive with identical text (an
    /// editor re-sending on save, a formatter that changed nothing), and a
    /// write of unchanged bytes opens a salsa revision that would re-execute
    /// every query in the file.
    #[test]
    fn re_sending_the_same_buffer_executes_nothing() {
        let dir = tmp_dir("same");
        let uri = on_disk(&dir, "m", CLEAN);
        let (log, sink) = event_log();
        let mut ws = Workspace::with_event_sink(sink);

        ws.set_buffer(&uri, CLEAN.to_string());
        let _ = ws.diagnostics(&dir, &uri, Stages::All);
        log.lock().unwrap().clear();

        ws.set_buffer(&uri, CLEAN.to_string());
        let _ = ws.diagnostics(&dir, &uri, Stages::All);
        let again: Vec<String> = std::mem::take(&mut *log.lock().unwrap());
        assert!(again.is_empty(), "identical text re-executed: {again:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The overlay's file list is the walk plus the buffers the walk missed.
    #[test]
    fn an_unsaved_document_is_still_a_workspace_document() {
        let dir = tmp_dir("docs");
        let saved = on_disk(&dir, "saved", CLEAN);
        let unsaved = Url::from_file_path(dir.join("unsaved.glyph")).expect("uri");
        let mut ws = Workspace::new();
        ws.set_buffer(&unsaved, CLEAN.to_string());

        let docs = ws.workspace_docs(&dir);
        assert!(docs.contains(&saved), "the file on disk: {docs:?}");
        assert!(docs.contains(&unsaved), "the buffer with no file: {docs:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The `applyEdit` gate and the published diagnostics must not drift apart
    /// on what the front end reports.
    ///
    /// `analyze` runs the front end over a bare string for the gate, which
    /// checks text no buffer holds; the published list is `glyph check`'s,
    /// read out of the project database. On a program the emitter does not
    /// refuse, the two report the same diagnostics, code for code and span
    /// for span, with the help on the message's second line in both.
    ///
    /// Each source is its own project of one file, which is what the text path
    /// analyses: a module with nothing to import from cannot differ from a
    /// module read alone.
    #[test]
    fn the_text_path_and_the_incremental_path_agree() {
        let sources: [&str; 6] = [
            CLEAN,
            BROKEN,
            // A parse failure.
            "module m\nfn f( -> void {\n}\n",
            // A duplicate declaration: symbol collection fails.
            "module m\nfn f() -> void {\n}\nfn f() -> void {\n}\n",
            // An unused import: the warning tier, which only runs when nothing
            // else fired.
            "module m\nimport std/io\nimport std/string\nfn main() -> void {\n  io.println(\"x\")\n}\n",
            // An unknown name: a resolution error.
            "module m\nfn f() -> void {\n  print(nope)\n}\n",
        ];
        for (i, src) in sources.iter().enumerate() {
            let dir = tmp_dir(&format!("agree{i}"));
            let mut ws = Workspace::new();
            let uri = on_disk(&dir, "s", src);
            ws.set_buffer(&uri, (*src).to_string());
            let (_, incremental) = ws.diagnostics(&dir, &uri, Stages::All).expect("diagnostics");
            let text_path = crate::analysis::analyze(src);
            let published: Vec<(String, u32, u32, String)> = incremental
                .iter()
                .map(|d| {
                    let message = match &d.help {
                        Some(help) => format!("{}\n{help}", d.message),
                        None => d.message.clone(),
                    };
                    (d.code.clone(), d.range.start.offset, d.range.end.offset, message)
                })
                .collect();
            let gated: Vec<(String, u32, u32, String)> = text_path
                .iter()
                .map(|d| (d.code.clone(), d.start, d.end, d.message.clone()))
                .collect();
            assert_eq!(
                published,
                gated,
                "source {i} disagrees between the two paths"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    // ------------------------------------------------------------------
    // The project half (G235)
    // ------------------------------------------------------------------

    /// The module every fixture below imports from.
    const ORDERS: &str = "module orders\n\n\
        pub type Order = {\n  id: string,\n  total: number,\n}\n\n\
        pub fn create(id: string) -> Order {\n  {\n    id: id,\n    total: 0,\n  }\n}\n";

    /// The module that imports it.
    const MAIN: &str = "module main\n\n\
        import orders { Order, create, }\n\n\
        fn describe(o: Order) -> string {\n  o.id\n}\n\n\
        pub fn use_it() -> string {\n  describe(create(\"a1\"))\n}\n";

    /// A two-module project on disk, with `main.glyph` open in the editor.
    fn two_modules(name: &str) -> (PathBuf, Url, Workspace) {
        let dir = tmp_dir(name);
        on_disk(&dir, "orders", ORDERS);
        let main = on_disk(&dir, "main", MAIN);
        let mut ws = Workspace::new();
        ws.set_buffer(&main, MAIN.to_string());
        (dir, main, ws)
    }

    /// G235: the editor answers at a name another module declares.
    ///
    /// Three positions, each one the gap recorded as `null` over the protocol
    /// while `glyph query hover` answered at the same byte: an imported
    /// function at its call site, a field read off an imported record, and the
    /// binding in the `import` list. The fourth is the control — a local
    /// parameter answered before this change and has to keep answering.
    #[test]
    fn hover_answers_a_name_another_module_declares() {
        let (dir, main, mut ws) = two_modules("crossmodule");

        let call = at(MAIN, "create(\"a1\")", 0);
        assert_eq!(
            ws.hover(&dir, &main, call).as_deref(),
            Some("fn(string) -> Order"),
            "an imported function at its call site"
        );

        let field = at(MAIN, "o.id", 2);
        assert_eq!(
            ws.hover(&dir, &main, field).as_deref(),
            Some("string"),
            "a field read off an imported record"
        );

        let binding = at(MAIN, "{ Order, create, }", 9);
        assert_eq!(
            ws.hover(&dir, &main, binding).as_deref(),
            Some("fn(string) -> Order"),
            "the binding in the import list"
        );

        let local = at(MAIN, "(o: Order)", 1);
        assert_eq!(
            ws.hover(&dir, &main, local).as_deref(),
            Some("Order"),
            "the local parameter that answered before"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A hover is about the buffer, so a file nobody opened has none.
    #[test]
    fn hover_answers_only_for_an_open_document() {
        let (dir, _main, mut ws) = two_modules("hoverclosed");
        let orders = Url::from_file_path(dir.join("orders.glyph")).expect("uri");
        assert!(
            ws.hover(&dir, &orders, at(ORDERS, "pub fn create", 7)).is_none(),
            "the editor does not have orders.glyph open"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An unsaved edit to the *declaring* module is what the *consuming*
    /// module is analysed against.
    ///
    /// This is the rule that makes the project view an overlay rather than a
    /// second reading of the disk: the editor's buffer wins everywhere, not
    /// just in the file the request is about. Changing `create`'s return type
    /// in a buffer nobody has saved has to change what hovering its call site
    /// in another file says.
    #[test]
    fn an_unsaved_edit_in_another_module_is_what_this_one_sees() {
        let (dir, main, mut ws) = two_modules("unsaved");
        let orders = Url::from_file_path(dir.join("orders.glyph")).expect("uri");
        let call = at(MAIN, "create(\"a1\")", 0);
        assert_eq!(
            ws.hover(&dir, &main, call).as_deref(),
            Some("fn(string) -> Order"),
            "the file on disk, before anyone edits it"
        );

        // The editor opens orders.glyph and retypes the signature, without
        // saving. Disk still says `-> Order`.
        let edited = ORDERS.replace("pub fn create(id: string) -> Order", "pub fn create(id: string, n: number) -> Order");
        ws.set_buffer(&orders, edited.clone());
        assert_eq!(
            ws.hover(&dir, &main, call).as_deref(),
            Some("fn(string, number) -> Order"),
            "the unsaved buffer outranks the bytes on disk across the module edge"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("orders.glyph")).unwrap(),
            ORDERS,
            "nothing was written to disk"
        );

        // Closing the file without saving puts disk back in charge.
        ws.close(&orders);
        assert_eq!(
            ws.hover(&dir, &main, call).as_deref(),
            Some("fn(string) -> Order"),
            "a closed buffer stops outranking disk"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The editor reports the error an unsaved cross-module edit introduces.
    ///
    /// The hover above is a reading; this is the compiler acting on the same
    /// knowledge. Calling `create` with one argument after a buffer gave it
    /// two is an error `glyph check` reports, and before the project view the
    /// editor reported nothing at all.
    #[test]
    fn a_cross_module_error_is_reported_from_the_buffer() {
        let (dir, main, mut ws) = two_modules("crosserror");
        let orders = Url::from_file_path(dir.join("orders.glyph")).expect("uri");
        assert!(codes(&mut ws, &dir, &main).is_empty(), "the project checks clean");

        let edited = ORDERS.replace("pub fn create(id: string) -> Order", "pub fn create(id: string, n: number) -> Order");
        ws.set_buffer(&orders, edited);
        assert!(
            !codes(&mut ws, &dir, &main).is_empty(),
            "the call in main.glyph now passes one argument to a function that takes two"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The codes of each file in a [`Workspace::project_diagnostics`] answer.
    fn project_codes(ws: &mut Workspace, root: &Path, also: &[Url]) -> Vec<(String, Vec<String>)> {
        ws.project_diagnostics(root, also)
            .into_iter()
            .map(|(uri, list, ..)| {
                let name = uri.path().rsplit('/').next().unwrap_or_default().to_string();
                (name, list.into_iter().map(|d| d.code).collect())
            })
            .collect()
    }

    /// G310: the `glyph/applyEdit` gate reads every module of the project, so
    /// what it reads has to cover a file nobody has open and follow a buffer
    /// swapped in and back. Swapping a candidate into one buffer moves the
    /// list of a sibling the editor never opened, and restoring the buffer
    /// moves it back, which is the before/after pair the gate compares.
    #[test]
    fn the_project_lists_follow_every_swapped_buffer() {
        let dir = tmp_dir("projectlists");
        let orders = on_disk(&dir, "orders", ORDERS);
        on_disk(&dir, "main", MAIN);
        let mut ws = Workspace::new();
        ws.set_buffer(&orders, ORDERS.to_string());
        let clean = vec![("main.glyph".to_string(), Vec::new()), ("orders.glyph".to_string(), Vec::new())];
        assert_eq!(project_codes(&mut ws, &dir, std::slice::from_ref(&orders)), clean, "every member, clean");

        let renamed = ORDERS.replace("pub fn create", "pub fn make");
        ws.set_buffer(&orders, renamed);
        assert_eq!(
            project_codes(&mut ws, &dir, std::slice::from_ref(&orders)),
            vec![("main.glyph".to_string(), vec!["E0105".to_string()]), ("orders.glyph".to_string(), Vec::new())],
            "the importer's list moved with the declaring module's buffer"
        );
        ws.set_buffer(&orders, ORDERS.to_string());
        assert_eq!(project_codes(&mut ws, &dir, &[orders]), clean, "and moved back");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A keystroke inside a function body re-analyses that file and nothing
    /// else.
    ///
    /// The project view is the thing that could have made every keystroke cost
    /// the whole project, so this is the measurement that holds it: after the
    /// project is warm, typing in `main.glyph` must not re-execute a single
    /// query keyed on `orders.glyph`. What makes it true is that a body edit
    /// leaves `module_exports` content-equal, so salsa backdates it and the
    /// registered entry list is never rewritten.
    #[test]
    fn a_keystroke_does_not_re_analyse_the_rest_of_the_project() {
        let dir = tmp_dir("keystroke");
        on_disk(&dir, "orders", ORDERS);
        let main = on_disk(&dir, "main", MAIN);
        let (log, sink) = event_log();
        let mut ws = Workspace::with_event_sink(sink);
        ws.set_buffer(&main, MAIN.to_string());

        // Warm: the first request analyses main and reads orders' exports.
        let _ = ws.diagnostics(&dir, &main, Stages::All);
        let _ = ws.hover(&dir, &main, at(MAIN, "create(\"a1\")", 0));
        let warm: Vec<String> = std::mem::take(&mut *log.lock().unwrap());
        assert!(
            warm.iter().any(|q| q.contains("exported_fn")),
            "the warm-up did read the other module's signature: {warm:?}"
        );

        // A keystroke inside `describe`'s body.
        let typed = MAIN.replace("  o.id\n", "  o.id\n  // x\n");
        ws.set_buffer(&main, typed);
        let _ = ws.diagnostics(&dir, &main, Stages::All);
        let after: Vec<String> = std::mem::take(&mut *log.lock().unwrap());
        assert!(!after.is_empty(), "the edited file is re-analysed");
        let re_run_elsewhere: Vec<&String> = after
            .iter()
            .filter(|q| q.contains("exported_fn") || q.contains("exported_type") || q.contains("project_exports"))
            .collect();
        assert!(
            re_run_elsewhere.is_empty(),
            "a keystroke re-ran cross-module work: {re_run_elsewhere:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file outside the project root is readable but is not a member of it.
    ///
    /// The MCP server learned this the expensive way: a non-member that
    /// reaches the registered entry list answers another module's `import`,
    /// and keeps doing it for the life of the database. The editor opens files
    /// from anywhere, so the same rule has to hold here.
    #[test]
    fn a_file_outside_the_root_is_readable_but_not_a_member() {
        let outer = tmp_dir("outsider");
        let root = outer.join("proj");
        std::fs::create_dir_all(&root).expect("create root");
        on_disk(&root, "orders", ORDERS);
        // A second `orders` module, outside the project.
        let stray = on_disk(&outer, "orders", "module orders\n\npub fn create(id: string) -> string {\n  id\n}\n");
        let main = on_disk(&root, "main", MAIN);

        let mut ws = Workspace::new();
        ws.set_buffer(&main, MAIN.to_string());
        ws.set_buffer(&stray, std::fs::read_to_string(stray.to_file_path().unwrap()).unwrap());

        assert_eq!(
            ws.hover(&root, &main, at(MAIN, "create(\"a1\")", 0)).as_deref(),
            Some("fn(string) -> Order"),
            "the project's own `orders`, not the stray one the editor also has open"
        );
        // And the stray file still answers about itself.
        assert!(
            ws.view(&root, &stray).is_some(),
            "a non-member is still readable"
        );
        let _ = std::fs::remove_dir_all(&outer);
    }

    /// A file added to the project after the session started is picked up by a
    /// rescan, and only by one.
    #[test]
    fn a_new_file_on_disk_arrives_with_the_rescan() {
        let dir = tmp_dir("rescan");
        let main = on_disk(&dir, "main", MAIN);
        let mut ws = Workspace::new();
        ws.set_buffer(&main, MAIN.to_string());

        // `orders` does not exist yet: the import resolves to nothing, so the
        // call site has no signature to report.
        let call = at(MAIN, "create(\"a1\")", 0);
        assert_eq!(ws.hover(&dir, &main, call), None, "nothing declares `create` yet");

        on_disk(&dir, "orders", ORDERS);
        assert_eq!(
            ws.hover(&dir, &main, call),
            None,
            "a position request does not walk the tree"
        );

        ws.rescan(&dir);
        assert_eq!(
            ws.hover(&dir, &main, call).as_deref(),
            Some("fn(string) -> Order"),
            "the rescan is what notices a file that did not exist before"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A recorder of the salsa queries that actually executed.
    fn event_log() -> (Arc<Mutex<Vec<String>>>, glyph_db::EventSink) {
        let log: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let recorder = Arc::clone(&log);
        let sink: glyph_db::EventSink = Arc::new(move |event: &glyph_db::Event| {
            if let glyph_db::EventKind::WillExecute { database_key } = &event.kind {
                recorder.lock().unwrap().push(format!("{database_key:?}"));
            }
        });
        (log, sink)
    }
}
