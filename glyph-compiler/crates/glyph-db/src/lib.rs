//! Glyph incremental query database (I4).
//!
//! Wraps the per-file pipeline as salsa-tracked queries. The dependency DAG
//! is a fan-out from `parse_module`; downstream queries call it directly and
//! rely on salsa's memoization to share one parsed AST per `SourceFile`.
//!
//! ```text
//!                    SourceFile  [salsa::input]
//!                         │
//!                         ▼
//!                   parse_module
//!              ┌──────┬──────┬──────┐
//!              ▼      ▼      ▼      │
//!      module_symbols │  import_diagnostics
//!              │      │
//!              ▼      │
//!           resolve ◄─┘
//!              │
//!              ▼
//!          type_map
//! ```
//!
//! Per I4: per-file inputs, per-declaration intermediates. This slice ships
//! the per-file half; per-declaration tracked queries (lowered decl types,
//! resolved-ref subsets) land in week 2 day 6+. The cross-stage data flow
//! mirrors what the example tests already do by hand — but now it's
//! memoized: changing one file's text invalidates only that file's queries.
//!
//! ## Why wrapper newtypes, and what salsa asks of them
//!
//! salsa stores tracked-fn return values internally and needs two things
//! from a stored value:
//!
//! - `PartialEq`, which it calls itself (`Configuration::values_equal`) on
//!   the old and new answers after a query re-executes. An equal answer is
//!   backdated: the memo's `changed_at` stays where it was, so downstream
//!   queries skip. This is the invalidation protocol.
//! - `salsa::SalsaValue`, the marker asserting that a value produced in an
//!   older revision stays safe to retain and compare in a newer one.
//!
//! The wrapper newtypes here (`ParsedModule`, `Symbols`, `Diagnostics`,
//! `Resolved`, `Types`, plus the per-declaration slices) hold `Arc<…>` of
//! the real payload, which keeps `glyph-ast`, `glyph-resolver`, and
//! `glyph-typechecker` unaware of salsa: the derived `PartialEq` delegates
//! to `Arc`'s, which fast-paths on pointer equality, and the local
//! `impl_wrapper_salsa_value!` macro writes the one marker impl every
//! wrapper gets. Single macro definition = single source of truth.
//!
//! The `unsafe` on that impl is satisfied here because the wrappers own
//! their payload behind an `Arc` and never carry a `'db`-bound reference, so
//! nothing inside one can point at storage a later revision changed or
//! freed.
//!
//! Every tracked query below is pinned to `returns(clone)`. salsa returns
//! `&Output` by default as of 0.28; cloning an `Arc`-backed wrapper is a
//! refcount bump, and an owned answer is what a compiler that mutates its
//! own database (`SourceFile::set_text`) between queries can hold without a
//! borrow tied to the database.

#![forbid(unsafe_op_in_unsafe_fn)]

use std::sync::Arc;

pub use salsa::{Event, EventKind, Setter};

/// A sink for salsa's event stream, installed by
/// [`CompilerDb::with_event_sink`]. Called from inside salsa's own callback,
/// so the database is attached and a `DatabaseKeyIndex` in the event formats
/// as its query name.
pub type EventSink = Arc<dyn Fn(&salsa::Event) + Send + Sync>;

use std::collections::{BTreeMap, BTreeSet};
use indexmap::IndexMap;

use glyph_ast::{Decl, Ident, Module, ModulePath};
use glyph_parser::ParseError;
use glyph_resolver::{
    build_prelude, collect_module_symbols_with, path_key, resolve_module, verify_imports, DeclKey,
    ModuleExports, ModuleGraph, ModuleId, ModuleInterner, ModuleSymbols, Prelude, ResolveError,
    ResolvedModule, StdlibStubs, SymbolKind,
};
pub use glyph_typechecker::react_model::ReactTypes;
use glyph_typechecker::{
    assign_types_with_relations, unannotated_const_ty, DeclBounds, CoverageSite, CoverageSiteRef, CoverageTypeName, DeclTyResolver,
    FieldSite, FileFieldUses,
    FileMatchCoverage, ImportedInterfaceDecl, ImportedTypeDecl, Lowerer, Ty, TypeError, TypeMap,
};

// ============================================================================
// SalsaValue marker impls for wrapper newtypes
// ============================================================================

/// Implements `salsa::SalsaValue` for an `Arc`-wrapped newtype whose
/// `PartialEq` is derived. Centralizes the unsafe-impl protocol so the
/// wrapper types can't drift apart by copy-paste error. See the module
/// docstring for the safety rationale.
///
/// Equality is not part of this impl: `SalsaValue` is a bodyless marker, and
/// salsa compares answers through the wrapper's own `PartialEq` when it
/// decides whether to backdate.
macro_rules! impl_wrapper_salsa_value {
    ($t:ty) => {
        // SAFETY: the wrapper owns its payload behind an `Arc` and holds no
        // `'db`-bound reference, so an instance produced in an older
        // revision stays safe to retain and to compare with `PartialEq` in a
        // newer one — the invariant at salsa::SalsaValue.
        unsafe impl salsa::SalsaValue for $t {}
    };
}

// ============================================================================
// Database trait + concrete db
// ============================================================================

/// The Glyph compiler's salsa database trait. Adds two pieces of "ambient"
/// state alongside the salsa runtime: the global prelude and the module
/// graph. Neither changes during the lifetime of a `CompilerDb`, so they're
/// not modeled as salsa inputs — tracked queries read them via these
/// accessors and the invalidation story is "rebuild the db if the prelude
/// or graph changes," which matches how `glyph build` will use it.
#[salsa::db]
pub trait Db: salsa::Database {
    fn prelude(&self) -> &Prelude;
    fn module_graph(&self) -> &dyn ModuleGraph;
    /// Lazy-init salsa input describing the project's files. Tracked
    /// queries (notably `import_diagnostics`) read this to compose
    /// cross-module verification atop the static `module_graph`.
    fn project_files_input(&self) -> ProjectFiles;
    /// Salsa input describing the packages installed beside the project that
    /// the checker reads facts from (G257: the `@types/react` version).
    fn package_env_input(&self) -> PackageEnv;
    /// Whether this database holds a copy of the project the compiler wrote
    /// functions into (the `@example` gate's), whose top-level `fn`s may then
    /// carry the compiler's `__` prefix (G643). Fixed for the life of the
    /// database, so no query result can go stale on it.
    fn admits_compiler_fns(&self) -> bool {
        false
    }
}

/// Concrete database. Holds the salsa storage, a prelude, the stdlib
/// module graph, and a lazily-created `ProjectFiles` salsa input. Multiple
/// `CompilerDb`s can coexist; they don't share state.
#[salsa::db]
#[derive(Clone)]
pub struct CompilerDb {
    storage: salsa::Storage<Self>,
    prelude: Arc<Prelude>,
    /// Static module graph for stdlib/third-party paths (Phase 5 package
    /// manifest territory). Project-local files resolve through the
    /// separate `project_files` salsa input.
    module_graph: Arc<dyn ModuleGraph + Send + Sync>,
    /// Salsa input listing the project's `.glyph` files and their module
    /// paths. **Invariant: always `Some` after `new()`.** The `Option`
    /// is a structural concession (Rust can't have a struct field whose
    /// constructor requires the partially-built struct), not a
    /// nullability claim. Eager init in `new()` means every clone of
    /// this db shares the same `ProjectFiles` ID — a lazy-init path
    /// would let two clones independently create distinct inputs and
    /// silently disagree on which `set_project` mutations to observe.
    project_files: Option<ProjectFiles>,
    /// Salsa input holding the installed-package facts the checker reads
    /// (`PackageEnv`). Always `Some` after `new()`, for the reason
    /// `project_files` is.
    package_env: Option<PackageEnv>,
    /// See `Db::admits_compiler_fns`. Set only through
    /// `CompilerDb::admitting_compiler_fns`, before any file is read.
    admits_compiler_fns: bool,
    /// Test-only event log shared by every clone of this db. The salsa
    /// callback installed in `new()` pushes every `EventKind` into the
    /// underlying `Arc<Mutex<Vec<EventKind>>>`, so tests can `drain_events()`
    /// to assert on cache hits, re-execution, and so on.
    #[cfg(test)]
    events: tests::EventLog,
}

impl CompilerDb {
    /// Build a database with the default prelude and the stdlib stubs as the
    /// module graph. Useful for tests; production callers should construct
    /// their own graph (Phase 5 package manifest).
    pub fn with_default_stdlib() -> Self {
        Self::new(build_prelude(), Arc::new(StdlibStubs::new()))
    }

    /// Build a database with the given prelude and graph.
    pub fn new(prelude: Prelude, module_graph: Arc<dyn ModuleGraph + Send + Sync>) -> Self {
        Self::build(prelude, module_graph, None)
    }

    /// Build a database that also reports every salsa event to `sink`.
    ///
    /// This is how a consumer outside this crate proves a query did or did not
    /// re-execute: `glyph-db`'s own `EventLog` is `cfg(test)`, so it does not
    /// exist in a dependency build, and there is otherwise no way to observe
    /// the runtime from the caller's tests.
    ///
    /// The sink runs **inside** salsa's callback, where the database is still
    /// attached, so `format!("{:?}", event.kind)` renders the real query name
    /// (`parse_module(Id(0))`). Formatting a `DatabaseKeyIndex` after the
    /// callback returns yields bare numeric ingredient ids instead.
    pub fn with_event_sink(
        prelude: Prelude,
        module_graph: Arc<dyn ModuleGraph + Send + Sync>,
        sink: EventSink,
    ) -> Self {
        Self::build(prelude, module_graph, Some(sink))
    }

    fn build(
        prelude: Prelude,
        module_graph: Arc<dyn ModuleGraph + Send + Sync>,
        sink: Option<EventSink>,
    ) -> Self {
        #[cfg(test)]
        let events = tests::EventLog::default();
        #[cfg(test)]
        let storage = {
            let events = events.clone();
            salsa::Storage::new(Some(Box::new(move |ev: salsa::Event| {
                if let Some(sink) = &sink {
                    sink(&ev);
                }
                events.record(ev.kind);
            })))
        };
        // Without a sink the production database installs no callback at all,
        // exactly as before: salsa then skips building the `Event` entirely.
        #[cfg(not(test))]
        let storage = match sink {
            Some(sink) => salsa::Storage::new(Some(Box::new(move |ev: salsa::Event| sink(&ev)))),
            None => salsa::Storage::default(),
        };
        // Two-step initialization: construct the db with `project_files:
        // None`, then create the `ProjectFiles` salsa input against the
        // live db, then assign. `ProjectFiles::new` requires `&dyn Db`,
        // so the field can't be populated in the struct literal.
        let mut db = Self {
            storage,
            prelude: Arc::new(prelude),
            module_graph,
            project_files: None,
            package_env: None,
            admits_compiler_fns: false,
            #[cfg(test)]
            events,
        };
        db.project_files = Some(ProjectFiles::new(&db, Vec::new()));
        db.package_env = Some(PackageEnv::new(&db, ReactTypes::Absent));
        db
    }

    /// Get the `PackageEnv` salsa input. The same ID for every clone.
    pub fn package_env_input(&self) -> PackageEnv {
        self.package_env
            .expect("package_env is set by `CompilerDb::new`; this should never fire")
    }

    /// Record the `@types/react` the project has installed (G257), and do
    /// nothing when that is already what the database holds, so a refresh
    /// that finds the same version invalidates nothing. Returns whether the
    /// database changed.
    pub fn set_react_types(&mut self, react: ReactTypes) -> bool {
        let env = self.package_env_input();
        if env.react_types(&*self) == &react {
            return false;
        }
        env.set_react_types(self).to(react);
        true
    }

    /// Read the installed `@types/react` from `root` and record it.
    pub fn set_react_types_from(&mut self, root: &std::path::Path) -> bool {
        self.set_react_types(installed_react_types(root))
    }

    /// This database, for a copy of the project the compiler wrote
    /// `__glyph_example_N` / `__glyph_run_N` functions into (the `@example`
    /// gate). A top-level `fn` may then begin with `__` (G643); nothing else
    /// changes.
    pub fn admitting_compiler_fns(mut self) -> Self {
        self.admits_compiler_fns = true;
        self
    }

    /// Get the `ProjectFiles` salsa input. Cheap: returns a `Copy` salsa
    /// ID. The same ID for every clone of this db (see the `project_files`
    /// field doc).
    pub fn project_files_input(&self) -> ProjectFiles {
        self.project_files
            .expect("project_files is set by `CompilerDb::new`; this should never fire")
    }

    /// Put `text` into `file`, and do nothing at all when that is already what
    /// the file holds. Returns whether the database changed.
    ///
    /// **The comparison is the point, and it belongs here rather than at a call
    /// site.** salsa 0.28 does not backdate an input write: a byte-identical
    /// `set_text` opens a new revision anyway, and the queries below the file
    /// re-execute to discover that nothing moved. The tools that write a file
    /// they did not change are ordinary ones: a formatter that made no edit, an
    /// editor saving an untouched buffer, a generator re-emitting last run's
    /// output. Each of them pays a re-parse for it.
    ///
    /// This is the only way in. The generated `set_text` is crate-private, so
    /// the comparison cannot be skipped by a caller who did not know to make
    /// it. It lived at one call site in the MCP server's file loader before,
    /// which meant every later writer had to rediscover the reason for it.
    pub fn set_file_text(&mut self, file: SourceFile, text: String) -> bool {
        if file.text(&*self) == &text {
            return false;
        }
        file.set_text(self).to(text);
        true
    }

    /// Replace the project's file set. Salsa-invalidates any tracked query
    /// that transitively depends on the file list — including
    /// `project_exports` and any `import_diagnostics` that consults it.
    /// One salsa revision per call.
    pub fn set_project(&mut self, entries: Vec<(String, SourceFile)>) {
        let pf = self.project_files_input();
        pf.set_entries(self).to(entries);
    }
}

#[salsa::db]
impl salsa::Database for CompilerDb {}

#[salsa::db]
impl Db for CompilerDb {
    fn prelude(&self) -> &Prelude {
        &self.prelude
    }

    fn module_graph(&self) -> &dyn ModuleGraph {
        &*self.module_graph
    }

    fn project_files_input(&self) -> ProjectFiles {
        CompilerDb::project_files_input(self)
    }

    fn package_env_input(&self) -> PackageEnv {
        CompilerDb::package_env_input(self)
    }

    fn admits_compiler_fns(&self) -> bool {
        self.admits_compiler_fns
    }
}

// ============================================================================
// Salsa input: PackageEnv
// ============================================================================

/// The facts about installed packages the checker reads. One today: the
/// version of `@types/react` the project resolves, which decides whether
/// React's hooks are typed by the checker's modeled table (G257, D82).
///
/// An input rather than a read from disk inside a query, so a query stays a
/// function of its inputs: the surfaces (`glyph build`, the editor, the MCP
/// server) read the version where they know the project root and set it here.
#[salsa::input]
pub struct PackageEnv {
    #[returns(ref)]
    pub react_types: ReactTypes,
}

/// The `@types/react` that `root` resolves, found the way Node and `tsc`
/// find a package: `node_modules/@types/react/package.json` in `root` or the
/// nearest directory above it that has one. `Absent` when none is found or
/// its `version` cannot be read.
pub fn installed_react_types(root: &std::path::Path) -> ReactTypes {
    let mut dir = Some(root);
    while let Some(d) = dir {
        let manifest = d.join("node_modules/@types/react/package.json");
        if let Ok(text) = std::fs::read_to_string(&manifest) {
            return match package_version(&text) {
                Some(version) => ReactTypes::Installed { version },
                None => ReactTypes::Absent,
            };
        }
        dir = d.parent();
    }
    ReactTypes::Absent
}

/// The top-level `"version"` string of a `package.json`. A manifest is a JSON
/// object whose `version` key is written at depth one, so the first such key
/// at depth one is the answer; a nested object's key is skipped.
fn package_version(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let (mut depth, mut i) = (0usize, 0usize);
    while i < bytes.len() {
        match bytes[i] {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.saturating_sub(1),
            b'"' => {
                let start = i + 1;
                let mut j = start;
                while j < bytes.len() && bytes[j] != b'"' {
                    if bytes[j] == b'\\' {
                        j += 1;
                    }
                    j += 1;
                }
                let key = text.get(start..j)?;
                i = j;
                if depth == 1 && key == "version" {
                    let rest = text.get(j + 1..)?.trim_start().strip_prefix(':')?.trim_start();
                    let value = rest.strip_prefix('"')?;
                    return Some(value[..value.find('"')?].to_string());
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

// ============================================================================
// Salsa input: SourceFile
// ============================================================================

/// One file's source text. Carrying a virtual path (instead of a real
/// filesystem path) keeps the test surface and the future-`glyph build`
/// surface the same: both pass strings.
///
/// `text` is crate-private, and that is about the setter half of the pair
/// salsa generates from it. Writing a file's text is the one operation in this
/// crate that must not be reachable without the comparison in
/// [`CompilerDb::set_file_text`], and salsa gives the getter and the setter one
/// visibility between them. Reading is unrestricted, through
/// [`SourceFile::source_text`].
#[salsa::input]
pub struct SourceFile {
    #[returns(ref)]
    pub virtual_path: String,
    #[returns(ref)]
    pub(crate) text: String,
}

impl SourceFile {
    /// The text the file currently holds.
    pub fn source_text(self, db: &dyn Db) -> &String {
        self.text(db)
    }
}

// ============================================================================
// Salsa input: ProjectFiles
// ============================================================================

/// Salsa input representing the project's set of `.glyph` files. Each
/// entry pairs a slash-joined module path (`"app/users"`) with the
/// corresponding `SourceFile`. Mutated via `CompilerDb::set_project`;
/// changes invalidate `project_exports` and any tracked query that
/// transitively reads it.
#[salsa::input]
pub struct ProjectFiles {
    #[returns(ref)]
    pub entries: Vec<(String, SourceFile)>,
}

// ============================================================================
// Stage 1 wrapper: ParsedModule
// ============================================================================

/// Outcome of parsing one file. Either an `Arc<Module>` (success) or a
/// stringified error message. `Arc` lets downstream stages share the AST
/// cheaply without cloning the whole tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedModule {
    inner: Arc<ParsedModuleInner>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedModuleInner {
    module: Result<Module, ParseError>,
}

impl ParsedModule {
    pub fn ok(module: Module) -> Self {
        Self {
            inner: Arc::new(ParsedModuleInner {
                module: Ok(module),
            }),
        }
    }

    pub fn err(error: ParseError) -> Self {
        Self {
            inner: Arc::new(ParsedModuleInner {
                module: Err(error),
            }),
        }
    }

    /// Returns the parsed module, or `None` if parsing failed.
    pub fn module(&self) -> Option<&Module> {
        self.inner.module.as_ref().ok()
    }

    /// Returns the structured parse error, if any. Carries the span and the
    /// thiserror-derived Display message; downstream consumers should render
    /// via `format!("{e}")` rather than `{e:?}`.
    pub fn error(&self) -> Option<&ParseError> {
        self.inner.module.as_ref().err()
    }
}

impl_wrapper_salsa_value!(ParsedModule);

// ============================================================================
// Stage 2 wrapper: Symbols
// ============================================================================

/// Outcome of `collect_module_symbols`: the top-level symbol table for the
/// file. Collection can fail (duplicate-name, relative-import); failure
/// reports the errors and a zero-symbol table for downstream stages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbols {
    inner: Arc<SymbolsInner>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SymbolsInner {
    symbols: Option<ModuleSymbols>,
    errors: Vec<ResolveError>,
}

impl Symbols {
    pub fn ok(symbols: ModuleSymbols) -> Self {
        Self {
            inner: Arc::new(SymbolsInner {
                symbols: Some(symbols),
                errors: Vec::new(),
            }),
        }
    }

    pub fn err(errors: Vec<ResolveError>) -> Self {
        Self {
            inner: Arc::new(SymbolsInner {
                symbols: None,
                errors,
            }),
        }
    }

    pub fn symbols(&self) -> Option<&ModuleSymbols> {
        self.inner.symbols.as_ref()
    }

    pub fn errors(&self) -> &[ResolveError] {
        &self.inner.errors
    }
}

impl_wrapper_salsa_value!(Symbols);

// ============================================================================
// Stage 3 wrapper: Diagnostics (cross-module verification)
// ============================================================================

/// Outcome of `verify_imports`: the set of `UnknownExportedName` errors for
/// the file's imports. Always succeeds (returns an empty list on no errors).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostics {
    inner: Arc<DiagnosticsInner>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DiagnosticsInner {
    errors: Vec<ResolveError>,
}

impl Diagnostics {
    pub fn new(errors: Vec<ResolveError>) -> Self {
        Self {
            inner: Arc::new(DiagnosticsInner { errors }),
        }
    }

    pub fn errors(&self) -> &[ResolveError] {
        &self.inner.errors
    }
}

impl_wrapper_salsa_value!(Diagnostics);

// ============================================================================
// Stage 4 wrapper: Resolved
// ============================================================================

/// Outcome of `resolve_module`: the resolved-name map plus any per-reference
/// resolution errors. The `ResolvedModule` and errors come together because
/// `resolve_module` returns them as a tuple.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    inner: Arc<ResolvedInner>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ResolvedInner {
    resolved: Option<ResolvedModule>,
    errors: Vec<ResolveError>,
}

impl Resolved {
    pub fn new(resolved: ResolvedModule, errors: Vec<ResolveError>) -> Self {
        Self {
            inner: Arc::new(ResolvedInner {
                resolved: Some(resolved),
                errors,
            }),
        }
    }

    pub fn skipped(reason_errors: Vec<ResolveError>) -> Self {
        Self {
            inner: Arc::new(ResolvedInner {
                resolved: None,
                errors: reason_errors,
            }),
        }
    }

    pub fn resolved(&self) -> Option<&ResolvedModule> {
        self.inner.resolved.as_ref()
    }

    pub fn errors(&self) -> &[ResolveError] {
        &self.inner.errors
    }
}

impl_wrapper_salsa_value!(Resolved);

// ============================================================================
// Stage 5 wrapper: Types
// ============================================================================

/// Outcome of `assign_types`: the span-keyed `TypeMap`. Empty when the
/// upstream stages failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Types {
    inner: Arc<TypesInner>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TypesInner {
    type_map: TypeMap,
    errors: Vec<TypeError>,
}

impl Types {
    pub fn new(type_map: TypeMap, errors: Vec<TypeError>) -> Self {
        Self {
            inner: Arc::new(TypesInner { type_map, errors }),
        }
    }

    pub fn empty() -> Self {
        Self::new(TypeMap::new(), Vec::new())
    }

    pub fn type_map(&self) -> &TypeMap {
        &self.inner.type_map
    }

    /// Typechecker diagnostics. Day 14 surfaces the first real entries
    /// (non-exhaustive match on tagged unions). Future weeks add
    /// bidirectional-check errors, `?` mismatches, `owned`
    /// single-consumption violations, and so on.
    pub fn errors(&self) -> &[TypeError] {
        &self.inner.errors
    }
}

impl_wrapper_salsa_value!(Types);

mod gate_view;
pub use gate_view::{
    doc_body_at, example_pieces, test_view, test_view_types, TestContext, TestRegion, TestView,
    UnreadTest,
};

// ============================================================================
// Stage 6 wrapper: DeclTy (per-declaration intermediate)
// ============================================================================

/// Lowered `Ty` for a single top-level declaration, keyed by the name the
/// module declares it under. Per-declaration granularity is what makes
/// "edit one fn body, don't recompute the others' types" cheap — when
/// `decl_ty(file, name)`'s body re-runs but produces a structurally-equal Ty,
/// the new answer compares equal, salsa backdates the memo, and downstream
/// queries that depend on `decl_ty(file, name)` stay cached.
///
/// `Fn` and `Component` lower to a `Ty::Fn`. Other declarations are
/// `Ty::Unknown` here — `type` and `const` decls have their type information
/// fed in through different channels (the resolver carries the `type` body;
/// `const`'s annotation is read directly in week 3's bidirectional checker).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclTy {
    inner: Arc<DeclTyInner>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DeclTyInner {
    ty: Ty,
}

impl DeclTy {
    pub fn new(ty: Ty) -> Self {
        Self {
            inner: Arc::new(DeclTyInner { ty }),
        }
    }

    /// Returns the lowered type. Cheap (one Arc deref).
    pub fn ty(&self) -> &Ty {
        &self.inner.ty
    }
}

impl_wrapper_salsa_value!(DeclTy);

/// The hook functions one module declares (G596, D84): each `fn` whose body
/// calls one of React's hooks or another hook, mapped to a hook it calls.
/// Answered by [`module_hooks`] and read across a module boundary through
/// `DeclTyResolver::imported_hook`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleHooks {
    inner: Arc<glyph_typechecker::hooks_rule::Hooks>,
}

impl ModuleHooks {
    pub fn new(hooks: glyph_typechecker::hooks_rule::Hooks) -> Self {
        Self { inner: Arc::new(hooks) }
    }

    /// The hook `name` calls, when `name` is a hook this module declares.
    pub fn get(&self, name: &str) -> Option<&String> {
        self.inner.get(name)
    }
}

impl_wrapper_salsa_value!(ModuleHooks);

/// The export view of one `type` declaration: the declaration lowered as
/// another module sees it, or `None` when the declaration at that index is not
/// a `type`. Wrapped the same way `DeclTy` is so salsa can compare answers and
/// backdate an unchanged one.
///
/// The payload is a `glyph_typechecker::ImportedTypeDecl` — one declaration
/// under two names, `Exported…` on the producing side and `Imported…` on the
/// consuming side. See `DeclTyResolver::imported_type_decl`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedTypeDecl {
    inner: Arc<Option<ImportedTypeDecl>>,
}

impl ExportedTypeDecl {
    pub fn new(decl: Option<ImportedTypeDecl>) -> Self {
        Self {
            inner: Arc::new(decl),
        }
    }

    /// The lowered declaration, or `None` for a non-`type` decl. Cheap (one
    /// Arc deref).
    pub fn decl(&self) -> Option<&ImportedTypeDecl> {
        self.inner.as_ref().as_ref()
    }
}

impl_wrapper_salsa_value!(ExportedTypeDecl);

// ============================================================================
// Stage 7 wrappers: DeclAst and ResolvedDecl (per-declaration input slices)
// ============================================================================

/// One top-level declaration named inside a `ParsedModule`.
///
/// The wrapper points at the declaration (for downstream consumers like the
/// Lowerer) and carries a **source-byte canonical**: the bytes the decl covers
/// in the source file. `PartialEq` compares only the canonical, not the decl,
/// so two `DeclAst`s are equal when their source text is identical — even if
/// absolute byte positions shifted because of edits to *other* decls. This
/// lifts day-8's equal-length restriction.
///
/// The trade-off: comment / whitespace edits *within* this decl change
/// the source bytes and invalidate the wrapper, even when the AST is
/// semantically identical. Acceptable in practice since comments rarely
/// change without surrounding code changing too; a future "strip spans
/// and compare structural AST" implementation could go finer.
///
/// **The declaration is pointed at rather than copied**, because there is one
/// of these per declaration and a file has as many as it has declarations.
/// Cloning the `Decl` made a fill deep-copy the whole module's AST once per
/// keystroke; holding [`ParsedModule`] (itself an `Arc`) and the index into
/// its `items` is a refcount bump instead. The index is a position and the
/// query key is a name deliberately: the key is what has to survive an
/// insertion above, and the index only has to agree with the AST stored
/// beside it, which it does because both are written in the same execution.
#[derive(Debug, Clone)]
pub struct DeclAst {
    inner: Arc<DeclAstInner>,
}

#[derive(Debug, Clone)]
struct DeclAstInner {
    /// The file's parsed AST and the position of this declaration in it, or
    /// `None` when the file did not parse or declares no such name.
    at: Option<(ParsedModule, usize)>,
    /// Source bytes covered by the decl's outer span. The fingerprint
    /// salsa reads through `PartialEq` when it decides whether to
    /// backdate; comparing two `DeclAst`s is just an Arc<str> content
    /// compare.
    canonical: Arc<str>,
}

impl PartialEq for DeclAstInner {
    fn eq(&self, other: &Self) -> bool {
        self.canonical == other.canonical
    }
}

impl Eq for DeclAstInner {}

impl PartialEq for DeclAst {
    fn eq(&self, other: &Self) -> bool {
        // Inner is Arc<...>; fast-path on Arc::ptr_eq, then fall through
        // to inner PartialEq (which compares only the canonical bytes).
        Arc::ptr_eq(&self.inner, &other.inner) || *self.inner == *other.inner
    }
}

impl Eq for DeclAst {}

impl DeclAst {
    /// Construct an empty `DeclAst` (no decl, no canonical). Used on
    /// upstream-failure paths (parse failed, no declaration of that name).
    pub fn empty() -> Self {
        Self {
            inner: Arc::new(DeclAstInner {
                at: None,
                canonical: Arc::from(""),
            }),
        }
    }

    /// Construct pointing at `items[idx]` of `parsed`, with the canonical
    /// source bytes that declaration covers.
    pub fn new(parsed: ParsedModule, idx: usize, source: &str, span: glyph_ast::Span) -> Self {
        let bytes = canonical_bytes(source, span);
        Self {
            inner: Arc::new(DeclAstInner {
                at: Some((parsed, idx)),
                canonical: bytes,
            }),
        }
    }

    /// `Some` if the file parsed and declares the name, else `None`.
    ///
    /// **Staleness contract**: under a backdated revision (when the
    /// decl's source bytes match cached but other parts of the file
    /// changed length), the returned `Decl` carries the spans of the
    /// REVISION WHERE IT WAS LAST RE-EXECUTED, not the current
    /// revision. Today's only consumer is `decl_ty` via the Lowerer,
    /// which also reads `resolved_decl` — both wrappers backdate
    /// together, so OLD `Decl` spans index correctly into OLD
    /// resolution-map keys. A future caller that pairs `decl_ast` with
    /// freshly-built current-revision data (e.g., a per-revision
    /// `TypeMap`) must NOT trust the carried spans to align with
    /// current source positions.
    pub fn decl(&self) -> Option<&Decl> {
        let (parsed, idx) = self.inner.at.as_ref()?;
        parsed.module()?.items.get(*idx)
    }
}

impl_wrapper_salsa_value!(DeclAst);

/// The resolver output, paired with one declaration's source-byte canonical.
///
/// The canonical is the whole of the `PartialEq`: two `ResolvedDecl`s are
/// equal when the declaration's source bytes match, independent of any
/// absolute-span shift in the carried `ResolvedModule`. `Symbol.span` values
/// inside the symbol table and absolute spans as keys in the resolution map
/// are invisible to salsa's change-detection, which is what lets a body edit
/// to one declaration leave every other declaration's memo standing.
///
/// **The module is shared with [`resolve`]'s memo rather than sliced per
/// declaration**, and dropping the slice changes no answer. The slice predates
/// the canonical: it existed so that a per-declaration value would compare
/// equal across an edit elsewhere in the file, and the canonical does that job
/// instead and does it better (it survives a length-changing edit, which the
/// slice did not). Once equality stopped reading the map, the slice was a copy
/// nothing looked at: [`Lowerer`] reaches the map only through
/// `resolutions.get(span)` at spans inside this declaration's own signature,
/// a span is unique within a file, and the sliced map and the whole map answer
/// those spans identically. It cost a full `ModuleSymbols` clone and a scan of
/// every resolution in the file, per declaration, on every fill.
///
/// Correctness rationale for the canonical, unchanged: when the source bytes
/// of the decl are unchanged, the symbolic resolutions for the decl's
/// signature are unchanged too (module structure is stable, `SymbolId`
/// allocation is source-order, prelude is fixed). The Lowerer still queries
/// the resolution map by absolute span, and those absolute spans match the AST
/// stored beside them in the lockstep-backdated [`DeclAst`].
#[derive(Debug, Clone)]
pub struct ResolvedDecl {
    inner: Arc<ResolvedDeclInner>,
}

#[derive(Debug, Clone)]
struct ResolvedDeclInner {
    /// The file's whole resolver output, or `None` when the file did not
    /// parse, declares no such name, or failed to resolve.
    resolved: Option<Resolved>,
    canonical: Arc<str>,
}

impl PartialEq for ResolvedDeclInner {
    fn eq(&self, other: &Self) -> bool {
        self.canonical == other.canonical
    }
}

impl Eq for ResolvedDeclInner {}

impl PartialEq for ResolvedDecl {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner) || *self.inner == *other.inner
    }
}

impl Eq for ResolvedDecl {}

impl ResolvedDecl {
    pub fn empty() -> Self {
        Self {
            inner: Arc::new(ResolvedDeclInner {
                resolved: None,
                canonical: Arc::from(""),
            }),
        }
    }

    pub fn new(resolved: Resolved, source: &str, span: glyph_ast::Span) -> Self {
        let bytes = canonical_bytes(source, span);
        Self {
            inner: Arc::new(ResolvedDeclInner {
                resolved: Some(resolved),
                canonical: bytes,
            }),
        }
    }

    /// `Some` if the file parsed and declares the name, else `None`.
    ///
    /// **Staleness contract** (same as `DeclAst::decl`): under a
    /// backdated revision, the carried `ResolvedModule`'s symbols and
    /// resolutions are keyed by the spans of the REVISION WHERE THIS
    /// WAS LAST RE-EXECUTED. Consumers pairing this with a freshly-
    /// built per-revision `Decl` (with current-revision spans) will
    /// see lookups miss. Today's consumer (`decl_ty`'s Lowerer) reads
    /// only this resolved-module and a `Decl` from the
    /// lockstep-backdated `DeclAst`, so the keys match.
    pub fn resolved(&self) -> Option<&ResolvedModule> {
        self.inner.resolved.as_ref()?.resolved()
    }
}

impl_wrapper_salsa_value!(ResolvedDecl);

/// Extract the source-byte slice for a span. Used as the canonical
/// fingerprint for `DeclAst` and `ResolvedDecl`. Falls back to an empty
/// string on malformed spans so PartialEq can't panic in release, but
/// `debug_assert!`s in test/debug builds — a malformed span here is a
/// parser bug, and silently producing an empty canonical would make
/// two mismatched malformed decls compare equal (salsa backdates and
/// serves a stale `Ty`).
fn canonical_bytes(source: &str, span: glyph_ast::Span) -> Arc<str> {
    let start = span.start as usize;
    let end = span.end as usize;
    let valid = end >= start
        && end <= source.len()
        && source.is_char_boundary(start)
        && source.is_char_boundary(end);
    debug_assert!(
        valid,
        "canonical_bytes: malformed span {span:?} for source of length {} — parser bug",
        source.len()
    );
    if !valid {
        return Arc::from("");
    }
    Arc::from(&source[start..end])
}

/// The outermost source span of a top-level declaration.
fn decl_outer_span(d: &Decl) -> glyph_ast::Span {
    match d {
        Decl::Import(i) => i.span,
        Decl::Fn(f) => f.span,
        Decl::Type(t) => t.span,
        Decl::Const(c) => c.span,
        Decl::Component(c) => c.span,
        Decl::Interface(i) => i.span,
    }
}

/// The name a top-level declaration is declared under, or `None` for an
/// `import`, which introduces a binding without declaring anything of its own.
fn decl_name(d: &Decl) -> Option<&Ident> {
    match d {
        Decl::Import(_) => None,
        Decl::Fn(f) => Some(&f.name),
        Decl::Type(t) => Some(&t.name),
        Decl::Const(c) => Some(&c.name),
        Decl::Component(c) => Some(&c.name),
        Decl::Interface(i) => Some(&i.name),
    }
}

/// The declaration `module` declares under `name`, or `None` when it declares
/// no such name.
///
/// First match wins, and the declaration's kind is not consulted. Glyph's
/// module namespace is flat and single, so a second declaration of a name is
/// already a duplicate-declaration error the resolver reports; answering about
/// the first is the same choice the symbol table makes, and leaving the kind
/// out is the same choice [`DeclKey`] makes for the same reason.
fn decl_by_name<'m>(module: &'m Module, name: &str) -> Option<&'m Decl> {
    decl_index_by_name(module, name).map(|i| &module.items[i])
}

/// The position in `module.items` of the declaration `module` declares under
/// `name`. Same answer as [`decl_by_name`], as an index, for the one caller
/// that stores the module beside it and reads the declaration back out later.
fn decl_index_by_name(module: &Module, name: &str) -> Option<usize> {
    module
        .items
        .iter()
        .position(|d| decl_name(d).is_some_and(|n| n.as_ref() == name))
}

// ============================================================================
// Stage 8 wrapper: Exports (per-file module exports)
// ============================================================================

/// The set of names a file exports — every top-level decl plus
/// tagged-union variants hoisted into module scope. Imports do NOT
/// re-export (D15: barrel files forbidden); names brought in via
/// `import M { N }` stay local to the importing module.
///
/// Salsa-backed via `module_exports(file)`. When fn 5's name doesn't
/// change across an edit (only its body shifts), the wrapper's
/// PartialEq returns true → salsa backdates the memo → consumers of
/// this file's exports (e.g., the ProjectGraph in another file's
/// `import_diagnostics`) skip re-execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exports {
    inner: Arc<ExportsInner>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExportsInner {
    exports: ModuleExports,
}

impl Exports {
    pub fn new(exports: ModuleExports) -> Self {
        Self {
            inner: Arc::new(ExportsInner { exports }),
        }
    }

    pub fn empty() -> Self {
        Self::new(ModuleExports::empty())
    }

    pub fn exports(&self) -> &ModuleExports {
        &self.inner.exports
    }
}

impl_wrapper_salsa_value!(Exports);

// ============================================================================
// Stage 9 wrapper: ProjectExports (salsa-tracked aggregate)
// ============================================================================

/// Salsa-tracked aggregation of every project file's `module_exports`,
/// keyed by module path. Returned by the `project_exports(db, project)`
/// query. Implements `ModuleGraph`, so `verify_imports` can consume it
/// directly inside another tracked query like `import_diagnostics`.
///
/// Day-10 wiring: `import_diagnostics(db, file)` reads
/// `project_exports(db, db.project_files_input())` and composes it with
/// the static stdlib graph. When fn `helper` is removed from `lib.glyph`,
/// salsa re-runs `module_exports(lib)`, which produces a different export
/// set, which invalidates `project_exports`, which invalidates
/// `import_diagnostics(app.glyph)` — `app.glyph`'s diagnostics
/// auto-fire `UnknownExportedName` without the caller doing anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectExports {
    inner: Arc<ProjectExportsInner>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProjectExportsInner {
    by_path: std::collections::BTreeMap<String, ModuleExports>,
}

impl ProjectExports {
    pub fn empty() -> Self {
        Self {
            inner: Arc::new(ProjectExportsInner {
                by_path: std::collections::BTreeMap::new(),
            }),
        }
    }

    pub fn new(by_path: std::collections::BTreeMap<String, ModuleExports>) -> Self {
        Self {
            inner: Arc::new(ProjectExportsInner { by_path }),
        }
    }

    /// Number of registered modules.
    pub fn len(&self) -> usize {
        self.inner.by_path.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.by_path.is_empty()
    }
}

impl ModuleGraph for ProjectExports {
    fn exports_of(&self, path: &ModulePath) -> Option<&ModuleExports> {
        self.inner.by_path.get(&path_key(path))
    }
}

impl_wrapper_salsa_value!(ProjectExports);

// ============================================================================
// Stage 11 wrapper: DeclIndex (project-wide declaration identities)
// ============================================================================

/// Every top-level declaration in the project, keyed by `(ModuleId, Ident)`.
///
/// This is the consumer the [`DeclKey`] convention was named for. The other
/// three places that reached the same shape independently (`Ty::Imported`,
/// `SymbolTarget::Global`, `ModuleExports`) keep their own spellings for now;
/// converting them is a follow-up worth judging on its own.
///
/// It is an *identity* index, not an export surface. [`module_exports`] filters
/// on `pub`, because it answers what another module may name; this answers what
/// exists, so a private helper is keyed too. Imports are not keyed here:
/// `import std/array { map }` binds `map` locally, and the declaration it names
/// is already keyed under `std/array`, so keying it again under the importer
/// would turn one declaration into two entities.
///
/// Modules are interned in module-path order, so the [`ModuleId`]s are a
/// function of the project's file set rather than of `ProjectFiles::entries`
/// order, since nothing promises a build lists its files the same way twice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclIndex {
    inner: Arc<DeclIndexInner>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DeclIndexInner {
    modules: ModuleInterner,
    by_module: BTreeMap<ModuleId, BTreeSet<Ident>>,
}

impl DeclIndex {
    fn new(modules: ModuleInterner, by_module: BTreeMap<ModuleId, BTreeSet<Ident>>) -> Self {
        Self {
            inner: Arc::new(DeclIndexInner { modules, by_module }),
        }
    }

    pub fn empty() -> Self {
        Self::new(ModuleInterner::new(), BTreeMap::new())
    }

    /// The id this project knows `module_key` (`"db/catalog"`) by, or `None`
    /// when no file in the project answers to that path.
    pub fn module_id(&self, module_key: &str) -> Option<ModuleId> {
        self.inner.modules.get(module_key)
    }

    /// The canonical module path an id names.
    pub fn module_path(&self, id: ModuleId) -> Option<&str> {
        self.inner.modules.path_of(id)
    }

    /// The key for `name` as declared in `module_key`, or `None` when that
    /// module declares no such name. Built from the stored `Ident`, so
    /// answering costs no allocation.
    pub fn key_of(&self, module_key: &str, name: &str) -> Option<DeclKey> {
        let module = self.module_id(module_key)?;
        let stored = self.inner.by_module.get(&module)?.get(name)?;
        Some(DeclKey::new(module, stored.clone()))
    }

    /// Whether `key` names a declaration this project has. A key that outlived
    /// the declaration it named (renamed, deleted, moved) answers `false`.
    pub fn contains(&self, key: &DeclKey) -> bool {
        self.inner
            .by_module
            .get(&key.module())
            .is_some_and(|names| names.contains(key.name()))
    }

    /// Every declaration key, ordered by module and then by name.
    pub fn keys(&self) -> impl Iterator<Item = DeclKey> + '_ {
        self.inner
            .by_module
            .iter()
            .flat_map(|(module, names)| names.iter().map(move |n| DeclKey::new(*module, n.clone())))
    }

    /// How many declarations are keyed across the whole project.
    pub fn len(&self) -> usize {
        self.inner.by_module.values().map(BTreeSet::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl_wrapper_salsa_value!(DeclIndex);

// ============================================================================
// Stage 12 wrappers: the match-coverage relation
// ============================================================================

/// Both halves of one assigner pass over one file.
///
/// The pass already produced both. `assign_types_with_resolver` is a call to
/// `assign_types_with_coverage` that drops the coverage on the floor, so the
/// relation was being computed on every build and thrown away. This query
/// holds the one execution and [`type_map`] and [`match_coverage`] are
/// projections of it, which is why adding coverage costs no second walk.
///
/// Private, and it is the shared *execution* rather than an answer. Each
/// projection is what a consumer depends on and each backdates on its own, so
/// an edit that changes the type map without changing coverage leaves the
/// coverage consumers skipping, and the other way round. A consumer that
/// depended on the pair would wake for both.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TypedFile {
    types: Types,
    coverage: MatchCoverage,
    fields: FieldUses,
}

impl TypedFile {
    /// None of the three, for a file that does not parse: there is no module
    /// line to read and no expression to type.
    fn empty() -> Self {
        Self {
            types: Types::empty(),
            coverage: MatchCoverage::empty(),
            fields: FieldUses::empty(),
        }
    }
}

impl_wrapper_salsa_value!(TypedFile);

/// One file's match-coverage relation: every `match` over a scrutinee whose
/// type someone could add a variant to, and what the exhaustiveness checkers
/// concluded about it.
///
/// **The value is file-local and every identity in it is a string.** It has to
/// be. A `DeclKey` carries a `ModuleId`, those are issued by the project-level
/// interner, and interning runs in module-path order, so adding one file
/// renumbers the ids after it. A per-file query that reached the interner
/// would therefore depend on the project's file list, and adding any file
/// would re-execute every file's coverage *and change what it says* about
/// matches the new file has nothing to do with. The strings stay here and
/// [`project_match_coverage`] mints the keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchCoverage {
    inner: Arc<MatchCoverageInner>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MatchCoverageInner {
    module: String,
    coverage: FileMatchCoverage,
}

impl MatchCoverage {
    pub fn new(module: String, coverage: FileMatchCoverage) -> Self {
        Self {
            inner: Arc::new(MatchCoverageInner { module, coverage }),
        }
    }

    pub fn empty() -> Self {
        Self::new(String::new(), FileMatchCoverage::default())
    }

    /// The module key this file declares itself under, or the empty string
    /// when it declares no `module` line.
    ///
    /// Read from the file's own `module` line, which is where the typechecker
    /// reads it too when it names a locally declared union. The two halves of
    /// a local site therefore cannot disagree about which module the file is.
    /// Note that both the CLI and the language server key a file in the
    /// project by *where the file sits* instead, so this is not always the key
    /// the project knows the file by; a type end under a module the project
    /// does not have is named rather than keyed. See [`CoverageTypeRef`].
    pub fn module(&self) -> &str {
        &self.inner.module
    }

    /// Every site in the file, in source order, each carrying every edge the
    /// checkers wrote about it.
    pub fn sites(&self) -> &[CoverageSite] {
        self.inner.coverage.sites()
    }

    pub fn len(&self) -> usize {
        self.sites().len()
    }

    pub fn is_empty(&self) -> bool {
        self.sites().is_empty()
    }
}

impl_wrapper_salsa_value!(MatchCoverage);

/// One file's field-use relation: every site that names a record field, with
/// the record the checker joined it to.
///
/// **The value is file-local and every identity in it is a string**, for the
/// reason [`MatchCoverage`] gives: a per-file query that reached the
/// project-level module interner would depend on the project's file list, so
/// adding any file would re-execute and change every file's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldUses {
    inner: Arc<FieldUsesInner>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FieldUsesInner {
    module: String,
    uses: FileFieldUses,
}

impl FieldUses {
    pub fn new(module: String, uses: FileFieldUses) -> Self {
        Self {
            inner: Arc::new(FieldUsesInner { module, uses }),
        }
    }

    pub fn empty() -> Self {
        Self::new(String::new(), FileFieldUses::default())
    }

    /// The module key this file declares itself under, or the empty string when
    /// it declares no `module` line. The same string [`MatchCoverage::module`]
    /// reports, read the same way.
    pub fn module(&self) -> &str {
        &self.inner.module
    }

    /// Every site in the file, in source order.
    pub fn sites(&self) -> &[FieldSite] {
        self.inner.uses.sites()
    }

    pub fn len(&self) -> usize {
        self.sites().len()
    }

    pub fn is_empty(&self) -> bool {
        self.sites().is_empty()
    }
}

impl_wrapper_salsa_value!(FieldUses);

/// The type end of a match site, keyed where this project declares it.
///
/// Three cases because there are three, and collapsing any two of them would
/// mean answering about a declaration that is not there.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CoverageTypeRef {
    /// A declaration this project keys, under the identity everything else in
    /// the graph names it by.
    Decl(DeclKey),
    /// A prelude or stdlib union (`Result`, `Option`, `fs.ErrorKind`), keyed by
    /// the stdlib module that declares it (G231): `std/result::Result`,
    /// `std/fs::ErrorKind`.
    ///
    /// Not a `DeclKey`, because a `DeclKey` carries a `ModuleId` this project's
    /// interner issued and no project module declares these. The key is a pair
    /// of strings instead, and it is the same pair every other surface reports:
    /// the module the resolver registers the export under, and the name inside
    /// it. `declared` is that name; `name` is the spelling a program writes,
    /// which differ for a type reached through a namespace.
    Builtin {
        module: String,
        declared: String,
        name: String,
    },
    /// A type end this project's declaration index does not key: the module it
    /// is declared under is not a module of this project, or that module
    /// declares no such name.
    ///
    /// Named, not dropped. Absence in this relation means *no relation
    /// exists*, and a site whose type could not be keyed is a site that does
    /// exist, so reporting it absent would be a false answer rather than a
    /// missing one. A consumer reports these; it does not count them.
    Unkeyed { module: String, name: String },
}

/// One match site in a project: where it is, what the checker concluded, and
/// which type it is over.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProjectCoverageSite {
    /// The type the scrutinee resolved to.
    pub scrutinee_type: CoverageTypeRef,
    /// The site as an answer carries it. No site index: the index that routed
    /// the checkers' writes is a cursor inside one computation, and it is
    /// never published nor compared across revisions.
    pub site: CoverageSiteRef,
}

/// The project-wide match-coverage relation: every site in every registered
/// file, with its type end minted into a [`DeclKey`] where this project
/// declares the type.
///
/// The keys and the interner that issued them travel together. A `ModuleId`
/// is an index into one [`ModuleInterner`] and means nothing outside it: an
/// in-range id from a different interner names the wrong module rather than
/// answering nothing. So this carries the [`DeclIndex`] its keys were minted
/// from, and a consumer renders or looks up a key through
/// [`ProjectMatchCoverage::decls`] rather than pairing it with whichever index
/// it happens to hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectMatchCoverage {
    inner: Arc<ProjectMatchCoverageInner>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProjectMatchCoverageInner {
    decls: DeclIndex,
    sites: Vec<ProjectCoverageSite>,
    /// Positions in `sites`, grouped by type end. Private and internal: it is
    /// built from `sites` in the same function, two lines away, so indexing
    /// through it cannot miss.
    by_type: BTreeMap<CoverageTypeRef, Vec<usize>>,
}

impl ProjectMatchCoverage {
    fn new(decls: DeclIndex, sites: Vec<ProjectCoverageSite>) -> Self {
        let mut by_type: BTreeMap<CoverageTypeRef, Vec<usize>> = BTreeMap::new();
        for (i, site) in sites.iter().enumerate() {
            by_type
                .entry(site.scrutinee_type.clone())
                .or_default()
                .push(i);
        }
        Self {
            inner: Arc::new(ProjectMatchCoverageInner {
                decls,
                sites,
                by_type,
            }),
        }
    }

    pub fn empty() -> Self {
        Self::new(DeclIndex::empty(), Vec::new())
    }

    /// The declaration index the keys in this relation were minted from.
    pub fn decls(&self) -> &DeclIndex {
        &self.inner.decls
    }

    /// Every site, ordered by module path and then by source position.
    pub fn sites(&self) -> &[ProjectCoverageSite] {
        &self.inner.sites
    }

    /// Every site over one type, in the same order.
    pub fn sites_over(&self, ty: &CoverageTypeRef) -> impl Iterator<Item = &ProjectCoverageSite> {
        self.inner
            .by_type
            .get(ty)
            .into_iter()
            .flatten()
            .map(|i| &self.inner.sites[*i])
    }

    /// Every type end the relation holds, ordered.
    pub fn types(&self) -> impl Iterator<Item = &CoverageTypeRef> + '_ {
        self.inner.by_type.keys()
    }

    pub fn len(&self) -> usize {
        self.inner.sites.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.sites.is_empty()
    }
}

impl_wrapper_salsa_value!(ProjectMatchCoverage);

// ============================================================================
// ProjectGraph — a ModuleGraph backed by salsa-cached file exports
// ============================================================================

/// In-memory aggregation of multiple files' `module_exports` results.
/// Construct via `ProjectGraph::build(db, [(module_path_str, SourceFile), ...])`
/// — the build iterates and salsa-fetches each file's exports.
///
/// **Day-10 note**: this is the *non-tracked* aggregator, kept for
/// callers that need a `ModuleGraph` to hand to `verify_imports`
/// directly (e.g. unit tests). For automatic cross-file invalidation,
/// register the project on the db via `CompilerDb::set_project(...)`
/// and call `import_diagnostics(db, file)` — that path uses the
/// salsa-tracked `ProjectExports` and `project_exports` query, which
/// invalidate dependent files' diagnostics automatically when any
/// file's export set changes.
///
/// `ProjectGraph` itself is not salsa-tracked; rebuilding it costs
/// O(N) IndexMap inserts but the per-file `module_exports` work is
/// cached. Use when you need the `ModuleGraph` shape outside the salsa
/// query context.
#[derive(Debug, Default, Clone)]
pub struct ProjectGraph {
    by_path: IndexMap<String, ModuleExports>,
}

impl ProjectGraph {
    pub fn new() -> Self {
        Self::default()
    }

    /// Build a `ProjectGraph` from a set of `(module_path, SourceFile)`
    /// pairs. The `module_path` is the slash-joined path (`"std/array"`,
    /// `"app/users"`) that matches what `path_key` produces for an
    /// `import` statement's `ModulePath`.
    pub fn build<I, S>(db: &dyn Db, files: I) -> Self
    where
        I: IntoIterator<Item = (S, SourceFile)>,
        S: Into<String>,
    {
        let mut by_path: IndexMap<String, ModuleExports> = IndexMap::new();
        for (path, file) in files {
            let exports = module_exports(db, file);
            let key = path.into();
            let prev = by_path.insert(key.clone(), exports.exports().clone());
            debug_assert!(
                prev.is_none(),
                "ProjectGraph::build: duplicate module path `{key}` — earlier file's exports overwritten"
            );
        }
        Self { by_path }
    }

    /// Number of registered modules.
    pub fn len(&self) -> usize {
        self.by_path.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_path.is_empty()
    }
}

impl ModuleGraph for ProjectGraph {
    fn exports_of(&self, path: &ModulePath) -> Option<&ModuleExports> {
        self.by_path.get(&path_key(path))
    }
}

// ============================================================================
// Tracked queries
// ============================================================================

/// Parse the source file's text. Returns `ParsedModule::err(error)` on parse
/// failure; downstream queries gracefully degrade. The structured error
/// preserves the failing span — see `ParsedModule::error()`.
#[salsa::tracked(returns(clone))]
pub fn parse_module(db: &dyn Db, file: SourceFile) -> ParsedModule {
    match glyph_parser::parse(file.text(db)) {
        Ok(m) => ParsedModule::ok(m),
        Err(e) => ParsedModule::err(e),
    }
}

/// Whether `glyph fmt` refuses the file, and why: a comment where the
/// canonical layout has no place for one (D14), reported as `E0500`.
///
/// Its own query because `parse_module` reads no comments: the refusal is a
/// fact about where the comments are, so this parses with them and asks the
/// formatter. `None` when the file formats, and when it does not parse, which
/// `parse_module` reports.
#[salsa::tracked(returns(clone))]
pub fn format_refusal(db: &dyn Db, file: SourceFile) -> Option<glyph_formatter::Refusal> {
    let text = file.text(db);
    let (parsed, comments) = glyph_parser::parse_with_comments(text);
    let module = parsed.ok()?;
    glyph_formatter::format_module(&module, &comments, text).err()
}

/// Top-level symbol table for a file. Empty (`Symbols::err`) if parsing
/// failed or collection itself reported errors.
#[salsa::tracked(returns(clone))]
pub fn module_symbols(db: &dyn Db, file: SourceFile) -> Symbols {
    let parsed = parse_module(db, file);
    let Some(module) = parsed.module() else {
        return Symbols::err(Vec::new());
    };
    match collect_module_symbols_with(module, db.admits_compiler_fns()) {
        Ok(s) => Symbols::ok(s),
        Err(errs) => Symbols::err(errs),
    }
}

/// Per-file export surface. Returns every name a file makes visible to
/// importers — top-level decls (fn, type, const, component) plus
/// tagged-union variants hoisted into module scope. Imports are NOT
/// re-exported per D15.
///
/// Backs the `ProjectGraph` aggregation: editing a file's body re-runs
/// this query, but when the export set hasn't changed (most edits don't
/// add or remove top-level names) the two answers compare equal, salsa
/// backdates, and downstream consumers of this file's exports skip
/// re-validation.
#[salsa::tracked(returns(clone))]
pub fn module_exports(db: &dyn Db, file: SourceFile) -> Exports {
    let syms = module_symbols(db, file);
    let Some(table) = syms.symbols() else {
        return Exports::empty();
    };
    // **Include-list, not exclude-list**: when a new `SymbolKind` variant
    // lands (e.g. `Macro`, `TypeAlias`), this `matches!` will reject it by
    // default and the compiler exhaustiveness check will force a
    // decision rather than silently leaking the new kind into the
    // export surface. Imports stay locally-bound per D15 (no barrel files).
    let names: std::collections::BTreeSet<Ident> = table
        .by_name
        .iter()
        .filter(|(_, id)| {
            let sym = table
                .table
                .get(**id)
                .expect("by_name points at table entry");
            // 0.1.16: only `pub` declarations form the export surface. A private
            // name is invisible to `import M { N }` in another module, which then
            // reports `UnknownExportedName` at the import site.
            sym.is_public
                && matches!(
                    sym.kind,
                    SymbolKind::Function { .. }
                        | SymbolKind::Type { .. }
                        | SymbolKind::Const { .. }
                        | SymbolKind::Component { .. }
                        | SymbolKind::Variant { .. }
                )
        })
        .map(|(name, _)| name.clone())
        .collect();
    Exports::new(ModuleExports::from_names(names))
}

/// Aggregate every project file's `module_exports` into a single
/// salsa-tracked `ProjectExports` value. Re-runs whenever any registered
/// file's exports change OR when the project file list itself changes.
/// When the new aggregate is content-equal to the cached one (the common
/// case: a body edit that doesn't add or remove a top-level name), the
/// two answers compare equal, salsa backdates, and downstream consumers
/// (`import_diagnostics`) skip re-execution.
#[salsa::tracked(returns(clone))]
pub fn project_exports(db: &dyn Db, project: ProjectFiles) -> ProjectExports {
    let mut by_path = std::collections::BTreeMap::<String, ModuleExports>::new();
    for (path, file) in project.entries(db).iter() {
        let exports = module_exports(db, *file);
        let prev = by_path.insert(path.clone(), exports.exports().clone());
        debug_assert!(
            prev.is_none(),
            "project_exports: duplicate module path `{path}` in ProjectFiles \
             entries — earlier file's exports silently overwritten. Match \
             the safety contract of `ProjectGraph::build`."
        );
    }
    ProjectExports::new(by_path)
}

/// Project-wide declaration identities: one [`DeclKey`] per top-level
/// declaration in every registered file.
///
/// Re-runs when the project's file list changes or when any file's set of
/// top-level names does. A body-only edit produces a content-equal index, so
/// salsa backdates the memo and anything downstream of this query skips, which
/// is the protocol [`project_exports`] relies on.
///
/// A file that does not currently parse contributes no keys, but its module is
/// still interned: it is a module of this project whether or not it parses this
/// revision, and dropping it would renumber every id after it on each keystroke
/// inside a broken file.
#[salsa::tracked(returns(clone))]
pub fn project_decl_keys(db: &dyn Db, project: ProjectFiles) -> DeclIndex {
    let mut entries: Vec<(&str, SourceFile)> = project
        .entries(db)
        .iter()
        .map(|(path, file)| (path.as_str(), *file))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));

    let mut modules = ModuleInterner::new();
    let mut by_module: BTreeMap<ModuleId, BTreeSet<Ident>> = BTreeMap::new();

    for (path, file) in entries {
        let module = modules.intern_key(path);
        debug_assert!(
            !by_module.contains_key(&module),
            "project_decl_keys: duplicate module path `{path}` in ProjectFiles \
             entries: two files' declarations merged under one key. Match the \
             safety contract of `ProjectGraph::build`."
        );
        let names = by_module.entry(module).or_default();
        let syms = module_symbols(db, file);
        let Some(table) = syms.symbols() else {
            continue;
        };
        for (name, id) in table.by_name.iter() {
            let sym = table
                .table
                .get(*id)
                .expect("by_name points at table entry");
            // **Include-list, not exclude-list**, for the same reason
            // `module_exports` uses one: a new `SymbolKind` is rejected by
            // default and the exhaustiveness check forces a decision about
            // whether it names a declaration. Imports are excluded on purpose;
            // see the `DeclIndex` docs.
            if matches!(
                sym.kind,
                SymbolKind::Function { .. }
                    | SymbolKind::Type { .. }
                    | SymbolKind::Const { .. }
                    | SymbolKind::Component { .. }
                    | SymbolKind::Variant { .. }
            ) {
                names.insert(name.clone());
            }
        }
    }

    DeclIndex::new(modules, by_module)
}

/// The project-wide match-coverage relation: every file's sites, with each
/// site's type end minted into a [`DeclKey`] where this project declares the
/// type.
///
/// **The keys are minted here and nowhere below.** `ModuleId`s come from the
/// interner [`project_decl_keys`] owns, and reusing that one rather than
/// filling a second is not tidiness: two interners issue overlapping ids for
/// different modules, so a key from a second one would compare equal to an
/// unrelated declaration's and answer about the wrong thing. Every key in this
/// value and every key in [`project_decl_keys`] therefore mean the same
/// module, and the index that issued them ships with the answer.
///
/// A type end this project does not declare is named rather than dropped; see
/// [`CoverageTypeRef::Unkeyed`].
#[salsa::tracked(returns(clone))]
pub fn project_match_coverage(db: &dyn Db, project: ProjectFiles) -> ProjectMatchCoverage {
    let decls = project_decl_keys(db, project);
    let mut entries: Vec<(&str, SourceFile)> = project
        .entries(db)
        .iter()
        .map(|(path, file)| (path.as_str(), *file))
        .collect();
    // Module-path order, matching `project_decl_keys`, so the site list is a
    // function of the project's file set rather than of the order a build
    // happened to list its files in.
    entries.sort_by(|a, b| a.0.cmp(b.0));

    let mut sites = Vec::new();
    for (path, file) in entries {
        for site in match_coverage(db, file).sites() {
            sites.push(ProjectCoverageSite {
                scrutinee_type: mint_type_ref(&decls, site.scrutinee_type()),
                // The path the project knows the file by, which is what a
                // consumer holding this answer looks the file up under. It is
                // the file's own `module` line that keys the *type*, and the
                // two disagree when a file's header disagrees with where it
                // sits; that shows up as an unkeyed type end, not as a site
                // filed under a module it is not in.
                site: site.descriptor(path),
            });
        }
    }
    ProjectMatchCoverage::new(decls, sites)
}

/// Turn one file's string-shaped type end into a project identity.
///
/// A declared type becomes the [`DeclKey`] the rest of the graph names it by.
/// A builtin stays a name, because `Result` and `fs.ErrorKind` have a fixed
/// variant table and no declaration to point at. A declared type this project
/// does not key stays a name too: the site exists either way, and absence in
/// this relation is reserved for meaning that no relation exists.
fn mint_type_ref(decls: &DeclIndex, named: &CoverageTypeName) -> CoverageTypeRef {
    match named {
        CoverageTypeName::Builtin {
            module,
            declared,
            name,
        } => CoverageTypeRef::Builtin {
            module: module.clone(),
            declared: declared.clone(),
            name: name.clone(),
        },
        CoverageTypeName::Declared { module, name } => match decls.key_of(module, name) {
            Some(key) => CoverageTypeRef::Decl(key),
            None => CoverageTypeRef::Unkeyed {
                module: module.clone(),
                name: name.clone(),
            },
        },
    }
}

/// Cross-module verification: `import M { N }` checks, plus the same export
/// check on every `ns.Name` type annotation reached through a namespace import.
/// Composes the static stdlib `module_graph` with the salsa-tracked
/// `project_exports`, so editing a project file's exports auto-invalidates
/// the dependent file's diagnostics — no manual graph rebuild needed.
///
/// Both spellings run against one graph here so visibility cannot depend on how
/// a name was brought into scope.
#[salsa::tracked(returns(clone))]
pub fn import_diagnostics(db: &dyn Db, file: SourceFile) -> Diagnostics {
    let parsed = parse_module(db, file);
    let Some(module) = parsed.module() else {
        return Diagnostics::new(Vec::new());
    };
    let project = project_exports(db, db.project_files_input());
    let composite = glyph_resolver::CompositeGraph {
        first: db.module_graph(),
        second: &project,
    };
    let mut errs = verify_imports(module, &composite);
    if let Some(resolved) = resolve(db, file).resolved() {
        errs.extend(glyph_resolver::verify_qualified_type_refs(
            &resolved.qualified_type_refs,
            &composite,
        ));
    }
    Diagnostics::new(errs)
}

/// Intra-module name resolution. Returns a `Resolved::skipped(...)` placeholder
/// if upstream stages failed; otherwise the `ResolvedModule` plus any
/// resolution errors.
#[salsa::tracked(returns(clone))]
pub fn resolve(db: &dyn Db, file: SourceFile) -> Resolved {
    let parsed = parse_module(db, file);
    let Some(module) = parsed.module() else {
        return Resolved::skipped(Vec::new());
    };
    let symbols = module_symbols(db, file);
    let Some(syms) = symbols.symbols() else {
        return Resolved::skipped(symbols.errors().to_vec());
    };
    let (resolved, errors) = resolve_module(module, syms.clone(), db.prelude());
    Resolved::new(resolved, errors)
}

/// Assign a `Ty` to every expression node in the file. Empty `TypeMap` if
/// upstream stages failed.
///
/// A projection of [`typed_file`], which runs the pass and holds both halves
/// of what it produced. The query's shape and its answer are what they were:
/// `assign_types_with_resolver` is itself a call to `assign_types_with_coverage`
/// that discards the coverage, so the `TypeMap` and the errors here are the
/// same values by the same route.
///
/// Routes per-decl signature lowering through the salsa-tracked `decl_ty`
/// query via `SalsaDeclTy`. The Assigner's old in-call IndexMap cache is
/// gone; calls to `decl_ty_resolver.decl_ty(idx)` hit the cross-revision
/// memo on `crate::decl_ty(db, file, name)`. Editing any line in the file
/// still invalidates `parse_module` and `resolve`, so `decl_ty(file, name)`
/// re-executes for every name — but for untouched fns each re-execution
/// returns a structurally-equal `Ty`, the two answers compare equal,
/// and salsa backdates the revision so downstream consumers of those
/// `decl_ty` entries skip. The day-7 win is the cache-sharing across the
/// `type_map` ↔ `decl_ty` boundary, not sub-decl input granularity (that's
/// week 2 day 8+).
#[salsa::tracked(returns(clone))]
pub fn type_map(db: &dyn Db, file: SourceFile) -> Types {
    typed_file(db, file).types
}

/// The file's match-coverage relation: every `match` over a scrutinee whose
/// type someone could add a variant to, and what the exhaustiveness checkers
/// concluded about each one.
///
/// **This query re-executes on any edit to the file**, because it depends on
/// `parse_module` and `resolve` like everything else does, and a keystroke
/// invalidates both. Separating it from [`type_map`] does not change that and
/// was never going to. What it buys is on the other side: coverage is a much
/// smaller and much flatter thing than a span-keyed `TypeMap`, so an edit that
/// changes no coverage produces an equal value, salsa backdates it, and the
/// consumers of *coverage* skip. Hung off `Types` instead, every one of them
/// would wake for a byte inserted anywhere in the file, because every span
/// after it moved.
///
/// A projection of [`typed_file`], so the relation costs no second walk.
#[salsa::tracked(returns(clone))]
pub fn match_coverage(db: &dyn Db, file: SourceFile) -> MatchCoverage {
    typed_file(db, file).coverage
}

/// The file's field-use relation: every site that names a record field, and the
/// record the member-access check joined it to.
///
/// A projection of [`typed_file`], so the relation costs no second walk, and a
/// separate query for the same reason coverage is one: field uses are a small
/// flat thing beside a span-keyed `TypeMap`, so an edit that moves every span
/// and changes no field use produces an equal value, salsa backdates it, and
/// this query's consumers skip.
#[salsa::tracked(returns(clone))]
pub fn field_uses(db: &dyn Db, file: SourceFile) -> FieldUses {
    typed_file(db, file).fields
}

/// Run the assigner once and keep all three projections of what it produced.
/// See [`TypedFile`].
#[salsa::tracked(returns(clone))]
fn typed_file(db: &dyn Db, file: SourceFile) -> TypedFile {
    let parsed = parse_module(db, file);
    let Some(module) = parsed.module() else {
        return TypedFile::empty();
    };
    // Read before the resolve, so a file that parses and fails to resolve
    // still reports the module it declares itself as rather than none.
    let module_key = own_module_key(module);
    let resolved = resolve(db, file);
    let Some(resolved_module) = resolved.resolved() else {
        return TypedFile {
            types: Types::empty(),
            coverage: MatchCoverage::new(module_key.clone(), FileMatchCoverage::default()),
            fields: FieldUses::new(module_key, FileFieldUses::default()),
        };
    };
    let decl_ty_resolver = SalsaDeclTy { db, file };
    let (tm, mut ty_errs, coverage, fields) = assign_types_with_relations(
        module,
        resolved_module,
        db.prelude(),
        &decl_ty_resolver,
    );
    glyph_typechecker::locate_shadowing_arms(&mut ty_errs, file.text(db));
    TypedFile {
        types: Types::new(tm, ty_errs),
        coverage: MatchCoverage::new(module_key.clone(), coverage),
        fields: FieldUses::new(module_key, fields),
    }
}

/// The module key a file declares itself under, or the empty string when it
/// declares no `module` line.
///
/// Read the way the typechecker reads it when it names a locally declared
/// union, so the module in a local site's type end and the module the file
/// reports itself as are one answer rather than two that have to be kept in
/// step.
fn own_module_key(module: &Module) -> String {
    module
        .module_path
        .as_ref()
        .map(path_key)
        .unwrap_or_default()
}

/// `DeclTyResolver` impl that fetches per-decl types from the salsa-tracked
/// `decl_ty(db, file, name)` query. Lives at the `glyph-db` ↔ `glyph-typechecker`
/// boundary so the typechecker stays unaware of salsa.
///
/// Public so the build driver can hand the emitter the same resolver the
/// checker ran with: the emitter reads an imported union's variants and
/// payloads through `DeclTyResolver` rather than through a registry of its
/// own, and one resolver for both passes is what makes the two read the same
/// declaration (G214).
pub struct SalsaDeclTy<'a> {
    db: &'a dyn Db,
    file: SourceFile,
}

impl<'a> SalsaDeclTy<'a> {
    /// The resolver for the module `file`, over the project `db` holds.
    pub fn new(db: &'a dyn Db, file: SourceFile) -> Self {
        Self { db, file }
    }
}

impl DeclTyResolver for SalsaDeclTy<'_> {
    fn react_types(&self) -> ReactTypes {
        self.db.package_env_input().react_types(self.db).clone()
    }

    /// The typechecker addresses a declaration by its position in `items`,
    /// because that is what a `SymbolKind` carries. The translation to the
    /// name the query is keyed by happens here, at the boundary, which is why
    /// the memo survives an edit that moved the position and the typechecker
    /// needed no change to get that.
    fn decl_ty(&self, decl_idx: u32) -> Ty {
        let parsed = parse_module(self.db, self.file);
        let Some(module) = parsed.module() else {
            return Ty::Unknown;
        };
        let Some(name) = module.items.get(decl_idx as usize).and_then(decl_name) else {
            return Ty::Unknown;
        };
        decl_ty(self.db, self.file, Ident::clone(name)).ty().clone()
    }

    fn imported_union_of_variant(
        &self,
        module_path: &str,
        variant_name: &str,
    ) -> Option<(String, Vec<glyph_ast::Ident>)> {
        // Find the project sibling module at `module_path`, parse it, and return
        // the tagged union that declares `variant_name`. Salsa memoizes both the
        // project file list and each module's parse, so this is a cheap lookup on
        // a warm build.
        let project = self.db.project_files_input();
        let file = project
            .entries(self.db)
            .iter()
            .find(|(p, _)| p == module_path)
            .map(|(_, f)| *f)?;
        let parsed = parse_module(self.db, file);
        let module = parsed.module()?;
        for item in &module.items {
            if let glyph_ast::Decl::Type(td) = item {
                if let glyph_ast::TypeExpr::Union { variants, .. } = &td.body {
                    if variants.iter().any(|v| v.name.as_ref() == variant_name) {
                        return Some((
                            td.name.to_string(),
                            variants.iter().map(|v| v.name.clone()).collect(),
                        ));
                    }
                }
            }
        }
        None
    }

    fn imported_type_decl(
        &self,
        module_path: &str,
        type_name: &str,
    ) -> Option<ImportedTypeDecl> {
        // Same lookup as the two per-shape queries above — find the project
        // sibling — but the answer is produced by the tracked
        // `exported_type(db, file, name)` query, keyed on the source
        // declaration rather than on the consumer, so one lowering serves every
        // consumer and every import spelling. The query is keyed by the same
        // name the consumer asked for, so there is nothing to look up first:
        // a name this module does not declare as a `type` answers `None`.
        //
        // `Decl::Interface` is not answered here: an interface is not a `type`
        // declaration, and its member set crosses the edge through
        // `imported_interface` below (G541).
        let project = self.db.project_files_input();
        let file = project
            .entries(self.db)
            .iter()
            .find(|(p, _)| p == module_path)
            .map(|(_, f)| *f)?;
        exported_type(self.db, file, Ident::from(type_name))
            .decl()
            .cloned()
    }

    fn imported_hook(&self, module_path: &str, name: &str) -> Option<String> {
        let project = self.db.project_files_input();
        let file = project
            .entries(self.db)
            .iter()
            .find(|(p, _)| p == module_path)
            .map(|(_, f)| *f)?;
        module_hooks(self.db, file).get(name).cloned()
    }

    fn module_exports_name(&self, module_path: &str, name: &str) -> Option<bool> {
        let project = self.db.project_files_input();
        let file = project
            .entries(self.db)
            .iter()
            .find(|(p, _)| p == module_path)
            .map(|(_, f)| *f)?;
        Some(module_exports(self.db, file).exports().contains(name))
    }

    fn imported_fn_decl(&self, module_path: &str, fn_name: &str) -> Option<Ty> {
        // Same lookup shape as `imported_type_decl` just above — find the
        // project sibling — but the callable counterpart (G133): the answer is
        // produced by the tracked `exported_fn(db, file, name)` query, keyed on
        // the source declaration rather than on the consumer, so one lowering
        // serves every consumer and every legal import spelling (named import,
        // namespace, alias) the same way a type's does.
        let project = self.db.project_files_input();
        let file = project
            .entries(self.db)
            .iter()
            .find(|(p, _)| p == module_path)
            .map(|(_, f)| *f)?;
        let ty = exported_fn(self.db, file, Ident::from(fn_name)).ty().clone();
        // `Ty::Unknown` is `exported_fn`'s sentinel for all three misses: the
        // module declares no such name, it declares one that is not a callable,
        // or it declares a callable whose signature lowered to nothing
        // decidable. The caller's `.or_else` fallback is the right behavior for
        // each, so surface them as a miss rather than as a `Ty::Fn` with no
        // real signature.
        if matches!(ty, Ty::Unknown) {
            None
        } else {
            Some(ty)
        }
    }

    fn imported_const_annotated(&self, module_path: &str, const_name: &str) -> Option<bool> {
        // Read off the one declaration through the per-declaration
        // `decl_ast` slice, as `imported_fn_generics` reads its generics.
        let project = self.db.project_files_input();
        let file = project
            .entries(self.db)
            .iter()
            .find(|(p, _)| p == module_path)
            .map(|(_, f)| *f)?;
        let ast = decl_ast(self.db, file, Ident::from(const_name));
        match ast.decl()? {
            Decl::Const(c) => Some(c.ty.is_some()),
            _ => None,
        }
    }

    fn imported_const_written(&self, module_path: &str, const_name: &str, depth: u8) -> Option<glyph_typechecker::Written> {
        // G758: read off the sibling's own declaration and resolution, so a
        // `const` that holds another module's `const` is followed there.
        if depth > 16 {
            return None;
        }
        let project = self.db.project_files_input();
        let file = project
            .entries(self.db)
            .iter()
            .find(|(p, _)| p == module_path)
            .map(|(_, f)| *f)?;
        let parsed = parse_module(self.db, file);
        let module = parsed.module()?;
        let Decl::Const(c) = decl_by_name(module, const_name)? else {
            return None;
        };
        if c.ty.is_some() {
            return None;
        }
        let resolved = resolve(self.db, file);
        let resolved_module = resolved.resolved()?;
        let imported = |path: &str, name: &str, d: u8| self.imported_const_written(path, name, d);
        glyph_typechecker::const_value_written(&c.value, module, resolved_module, &imported, depth)
    }

    fn imported_const_decl(&self, module_path: &str, const_name: &str) -> Option<Ty> {
        // The const counterpart of `imported_fn_decl` (G205): the same project
        // sibling lookup, answered by the tracked `exported_const(db, file,
        // name)` query. `Ty::Unknown` is that query's sentinel for a name the
        // module does not declare, one that is not a `const`, and an
        // unannotated `const` whose initializer is undecidable (G433); every
        // one of those is a miss for the caller's `.or_else` chain, not a
        // type.
        let project = self.db.project_files_input();
        let file = project
            .entries(self.db)
            .iter()
            .find(|(p, _)| p == module_path)
            .map(|(_, f)| *f)?;
        let ty = exported_const(self.db, file, Ident::from(const_name)).ty().clone();
        if matches!(ty, Ty::Unknown) {
            None
        } else {
            Some(ty)
        }
    }

    fn imported_fn_generics(&self, module_path: &str, fn_name: &str) -> Option<Vec<Ident>> {
        // The order `exported_fn`'s signature does not carry (G292), read off
        // the same declaration through the per-declaration `decl_ast` slice,
        // so editing another declaration in the sibling leaves this answer's
        // memo untouched.
        let project = self.db.project_files_input();
        let file = project
            .entries(self.db)
            .iter()
            .find(|(p, _)| p == module_path)
            .map(|(_, f)| *f)?;
        let ast = decl_ast(self.db, file, Ident::from(fn_name));
        let generics = match ast.decl()? {
            Decl::Fn(fd) => &fd.generics,
            Decl::Component(cd) => &cd.generics,
            _ => return None,
        };
        Some(generics.iter().map(|g| g.name.clone()).collect())
    }

    fn imported_bounds(
        &self,
        module_path: &str,
        name: &str,
    ) -> Option<DeclBounds> {
        // Lowered on the export view, as `exported_fn` lowers the signature
        // these bounds belong to, so a bound naming a sibling type reaches
        // the consumer as `Ty::Imported` and a bound naming the
        // declaration's own parameter (`T: Cmp<T>`) carries the owner the
        // consumer's copy of the signature carries.
        let project = self.db.project_files_input();
        let file = project
            .entries(self.db)
            .iter()
            .find(|(p, _)| p == module_path)
            .map(|(_, f)| *f)?;
        let parsed = parse_module(self.db, file);
        let decl = decl_by_name(parsed.module()?, name)?;
        let resolved = resolve(self.db, file);
        let resolved_module = resolved.resolved()?;
        let lowerer = Lowerer::for_export(resolved_module, self.db.prelude(), module_path);
        lowerer.lower_exported_bounds(decl)
    }

    fn imported_interface(
        &self,
        module_path: &str,
        name: &str,
    ) -> Option<ImportedInterfaceDecl> {
        // `imported_bounds`'s sibling (G541, record 211): the same project
        // sibling lookup and the same export-view lowering, keyed on the
        // declaring module and the declaration's own name, so the named
        // import and the namespace spelling read one member set.
        let project = self.db.project_files_input();
        let file = project
            .entries(self.db)
            .iter()
            .find(|(p, _)| p == module_path)
            .map(|(_, f)| *f)?;
        let parsed = parse_module(self.db, file);
        let decl = decl_by_name(parsed.module()?, name)?;
        let resolved = resolve(self.db, file);
        let resolved_module = resolved.resolved()?;
        let lowerer = Lowerer::for_export(resolved_module, self.db.prelude(), module_path);
        lowerer.lower_exported_interface(decl)
    }
}

/// Extract the declaration `file` declares under `name` from the parsed
/// module. The salsa memo gets backdated whenever the decl's source
/// bytes are unchanged across a file edit — even when absolute byte
/// positions shifted because of edits to other decls.
///
/// Keyed by the name rather than by the position in `items`, so a
/// declaration inserted above this one leaves the question unchanged. A
/// position key made that edit unanswerable from the memo: the same
/// declaration became a key nobody had ever asked. The module half of the
/// identity is `file` itself; see the note on [`decl_ty`].
#[salsa::tracked(returns(clone))]
pub fn decl_ast(db: &dyn Db, file: SourceFile, name: Ident) -> DeclAst {
    let parsed = parse_module(db, file);
    let Some(module) = parsed.module() else {
        return DeclAst::empty();
    };
    let Some(idx) = decl_index_by_name(module, &name) else {
        return DeclAst::empty();
    };
    let span = decl_outer_span(&module.items[idx]);
    let source = file.text(db);
    DeclAst::new(parsed.clone(), idx, source, span)
}

/// Per-declaration slice of the resolver output. Contains a
/// `ResolvedModule` whose `resolutions` map is restricted to spans
/// inside the named declaration's signature (param types + return
/// type). The wrapper's PartialEq compares the decl's source bytes only
/// (same canonical as `DeclAst`); so when one fn's body changes length,
/// another's `ResolvedDecl` is still considered equal — the carried
/// `ResolvedModule` has different absolute spans but the bytes that
/// produced it are unchanged.
#[salsa::tracked(returns(clone))]
pub fn resolved_decl(db: &dyn Db, file: SourceFile, name: Ident) -> ResolvedDecl {
    let parsed = parse_module(db, file);
    let Some(module) = parsed.module() else {
        return ResolvedDecl::empty();
    };
    let Some(decl) = decl_by_name(module, &name) else {
        return ResolvedDecl::empty();
    };
    let resolved = resolve(db, file);
    if resolved.resolved().is_none() {
        return ResolvedDecl::empty();
    }
    let span = decl_outer_span(decl);
    let source = file.text(db);
    ResolvedDecl::new(resolved, source, span)
}

/// Lower the type of the declaration `file` declares under `name`.
///
/// True per-decl input granularity: depends only on
/// `decl_ast(file, name)` and `resolved_decl(file, name)`, not on
/// the whole-file `parse_module`/`resolve` outputs. Editing one fn's body
/// makes `decl_ast` and `resolved_decl` change for that fn, but for every
/// other name both per-decl slices stay content-equal — salsa backdates
/// them, and `decl_ty(file, other)` skips re-execution entirely (zero
/// `WillExecute` in salsa's event log).
///
/// **Why the name and not the position.** The two halves of a declaration's
/// identity are the module it is declared in and the name it is declared
/// under, which is what [`DeclKey`] carries. Here the module half is `file`,
/// the salsa input, rather than a [`ModuleId`]: a `ModuleId` is issued by the
/// project-level interner in [`project_decl_keys`], so minting one reads
/// `ProjectFiles`, and the ids renumber when the project gains a file. Keying
/// a per-file query on one would make every per-declaration memo depend on the
/// project's file list and go cold whenever a file is added. [`MatchCoverage`]
/// documents the same hazard for the same reason. `SourceFile` names the same
/// module and is stable across both.
///
/// An unknown name or a non-callable decl returns `DeclTy::new(Ty::Unknown)`.
///
/// **An unannotated `const` (G433)** is the type its initializer has, which
/// takes an expression walk over the initializer rather than a lowering, so
/// that one case reads the whole file's parse and resolution
/// (`glyph_typechecker::unannotated_const_ty`), with this resolver answering
/// the names the initializer reads. A `const` whose initializer reaches back
/// to itself, in this file or through a sibling, is a query cycle; it answers
/// `Unknown` ([`decl_ty_cycle`]) rather than panicking.
#[salsa::tracked(returns(clone), cycle_result = decl_ty_cycle)]
pub fn decl_ty(db: &dyn Db, file: SourceFile, name: Ident) -> DeclTy {
    let ast = decl_ast(db, file, Ident::clone(&name));
    let Some(decl) = ast.decl() else {
        return DeclTy::new(Ty::Unknown);
    };
    if let Decl::Const(c) = decl {
        if c.ty.is_none() {
            return DeclTy::new(unannotated_const_in(db, file, &name));
        }
    }
    let rd = resolved_decl(db, file, name);
    let Some(resolved_module) = rd.resolved() else {
        return DeclTy::new(Ty::Unknown);
    };
    let lowerer = Lowerer::new(resolved_module, db.prelude());
    DeclTy::new(lowerer.lower_decl_signature(decl))
}

/// The answer `decl_ty` gives inside a query cycle: `Unknown`, which no check
/// reads. Only an unannotated `const` can reach one, through an initializer
/// that reads itself back.
fn decl_ty_cycle(_db: &dyn Db, _id: salsa::Id, _file: SourceFile, _name: Ident) -> DeclTy {
    DeclTy::new(Ty::Unknown)
}

/// The answer `exported_const` gives inside a query cycle: `Unknown`, as
/// `decl_ty_cycle` answers for the same loop entered on the other side.
fn exported_const_cycle(_db: &dyn Db, _id: salsa::Id, _file: SourceFile, _name: Ident) -> DeclTy {
    DeclTy::new(Ty::Unknown)
}

/// The hook functions `file` declares, as a fixpoint over the calls each of
/// its functions makes, reading a project sibling's hooks through this same
/// query (G596, D84). Keyed on the declaring file, so a named import and a
/// namespace import of a hook read one answer.
///
/// Two modules that import each other's hooks are a query cycle; the cycle
/// answers no hooks ([`module_hooks_cycle`]), which judges fewer calls and
/// never refuses one wrongly.
#[salsa::tracked(returns(clone), cycle_result = module_hooks_cycle)]
pub fn module_hooks(db: &dyn Db, file: SourceFile) -> ModuleHooks {
    let parsed = parse_module(db, file);
    let Some(module) = parsed.module() else {
        return ModuleHooks::new(Default::default());
    };
    let resolved = resolve(db, file);
    let Some(resolved_module) = resolved.resolved() else {
        return ModuleHooks::new(Default::default());
    };
    let resolver = SalsaDeclTy { db, file };
    ModuleHooks::new(glyph_typechecker::hooks_rule::module_hooks(module, resolved_module, &|m, n| {
        resolver.imported_hook(m, n)
    }))
}

fn module_hooks_cycle(_db: &dyn Db, _id: salsa::Id, _file: SourceFile) -> ModuleHooks {
    ModuleHooks::new(Default::default())
}

/// The type of the unannotated `const` `file` declares under `name`, in that
/// file's own symbol table (G433). `Unknown` when the file does not parse or
/// resolve, or the initializer is undecidable.
fn unannotated_const_in(db: &dyn Db, file: SourceFile, name: &Ident) -> Ty {
    let parsed = parse_module(db, file);
    let Some(module) = parsed.module() else {
        return Ty::Unknown;
    };
    let Some(idx) = decl_index_by_name(module, name) else {
        return Ty::Unknown;
    };
    let resolved = resolve(db, file);
    let Some(resolved_module) = resolved.resolved() else {
        return Ty::Unknown;
    };
    unannotated_const_ty(
        module,
        resolved_module,
        db.prelude(),
        &SalsaDeclTy { db, file },
        idx as u32,
    )
}

/// Lower the declaration `file` declares under `name` as **another module sees
/// it**.
///
/// The lowering has to happen on the source side: `Lowerer::lower` resolves a
/// path through `resolved.resolutions.get(span)`, and this declaration's spans
/// belong to *this* file, so a consuming module's `Lowerer` cannot do it. The
/// export view renders a module-local `type` name as `Ty::Imported`, which is
/// also what makes the answer independent of the consumer: it is memoized once
/// per source declaration and shared by every consumer and every import
/// spelling.
///
/// A type this module itself imported from a third module lowers to a
/// `Ty::Imported` anchored on that third module, so the representation
/// composes across a chain of files.
///
/// This query answers `DeclTyResolver::imported_type_decl` — same declaration,
/// producing side.
#[salsa::tracked(returns(clone))]
pub fn exported_type(db: &dyn Db, file: SourceFile, name: Ident) -> ExportedTypeDecl {
    let parsed = parse_module(db, file);
    let Some(module) = parsed.module() else {
        return ExportedTypeDecl::new(None);
    };
    let Some(Decl::Type(td)) = decl_by_name(module, &name) else {
        return ExportedTypeDecl::new(None);
    };
    let resolved = resolve(db, file);
    let Some(resolved_module) = resolved.resolved() else {
        return ExportedTypeDecl::new(None);
    };
    // The registry path this file is known by, which is the key every
    // cross-module query uses. Reverse lookup over the project file list keeps
    // the `Ty::Imported` this produces spelled exactly like the query key a
    // consumer will ask with.
    let project = db.project_files_input();
    let Some(module_path) = project
        .entries(db)
        .iter()
        .find(|(_, f)| *f == file)
        .map(|(p, _)| p.clone())
    else {
        return ExportedTypeDecl::new(None);
    };
    let lowerer = Lowerer::for_export(resolved_module, db.prelude(), &module_path);
    ExportedTypeDecl::new(Some(lowerer.lower_exported_type(td)))
}

/// Lower the declaration `file` declares under `name` as **another module sees
/// it**, when that declaration is a `fn`/`component`. The callable
/// counterpart of `exported_type`: same three steps (find the project
/// sibling, resolve it, lower on the export view) and the same reason the
/// lowering has to happen on the source side — a return type or param type
/// naming a sibling `type` renders as `Ty::Imported` only when lowered
/// against the *declaring* module's own resolutions, not the consumer's.
///
/// Before this query, `glyph_db::exported_type` had no `fn` counterpart at
/// all: a call into another module typed as `Ty::Unknown` regardless of what
/// the callee actually returned, so an inferred `let` over a cross-module
/// call result carried no field set and a typo'd field fell through to a
/// degraded `tsc` diagnostic instead of Glyph's own `E0210` (G133).
///
/// Reuses `Ty::Unknown` as the "not found / not a callable" answer, the same
/// sentinel `decl_ty` uses for a same-module lookup, so a caller can `.or_else`
/// past a miss exactly the way it already does for the stdlib table.
///
/// This query answers `DeclTyResolver::imported_fn_decl`.
#[salsa::tracked(returns(clone))]
pub fn exported_fn(db: &dyn Db, file: SourceFile, name: Ident) -> DeclTy {
    let parsed = parse_module(db, file);
    let Some(module) = parsed.module() else {
        return DeclTy::new(Ty::Unknown);
    };
    let Some(decl @ (Decl::Fn(_) | Decl::Component(_))) = decl_by_name(module, &name) else {
        return DeclTy::new(Ty::Unknown);
    };
    let resolved = resolve(db, file);
    let Some(resolved_module) = resolved.resolved() else {
        return DeclTy::new(Ty::Unknown);
    };
    let project = db.project_files_input();
    let Some(module_path) = project
        .entries(db)
        .iter()
        .find(|(_, f)| *f == file)
        .map(|(p, _)| p.clone())
    else {
        return DeclTy::new(Ty::Unknown);
    };
    let lowerer = Lowerer::for_export(resolved_module, db.prelude(), &module_path);
    DeclTy::new(lowerer.lower_exported_fn_signature(decl))
}

/// Lower the annotation of the `const` `file` declares under `name` as
/// **another module sees it**. The value counterpart of `exported_fn`: the
/// same three steps, and the same reason the lowering happens on the source
/// side, since `pub const ORIGIN: Sheet` names a `Sheet` that only the
/// declaring module's resolutions can place, and it has to reach the consumer
/// as `Ty::Imported { module, name }` rather than a foreign `SymbolId`.
///
/// Before this query an imported const had no type at all (G205). `exported_fn`
/// gave a cross-module call its signature and nothing read a const's
/// annotation across the boundary, so `ORIGIN.rowz` was silent under both
/// import spellings while the same read in the declaring module was E0210.
///
/// A `const` with no annotation reaches the consumer with the type its
/// initializer has in its own module (G433), the answer `decl_ty` gives
/// there, rendered on the export view by `ExportLowerer::export_inferred`. One
/// answer per source declaration, so the named and the namespace spelling of
/// the import read the same type.
///
/// `Ty::Unknown` is the sentinel for every miss: no such name, a name that is
/// not a `const`, and an unannotated `const` whose initializer is undecidable.
///
/// Two siblings whose unannotated consts read each other (`pub const X =
/// b.Y` beside `pub const Y = a.X`) are a query cycle through this query and
/// `decl_ty`, which can be entered at either; both answer `Unknown` there
/// ([`exported_const_cycle`], [`decl_ty_cycle`]) rather than panicking.
///
/// This query answers `DeclTyResolver::imported_const_decl`.
#[salsa::tracked(returns(clone), cycle_result = exported_const_cycle)]
pub fn exported_const(db: &dyn Db, file: SourceFile, name: Ident) -> DeclTy {
    let parsed = parse_module(db, file);
    let Some(module) = parsed.module() else {
        return DeclTy::new(Ty::Unknown);
    };
    let Some(Decl::Const(c)) = decl_by_name(module, &name) else {
        return DeclTy::new(Ty::Unknown);
    };
    let resolved = resolve(db, file);
    let Some(resolved_module) = resolved.resolved() else {
        return DeclTy::new(Ty::Unknown);
    };
    let project = db.project_files_input();
    let Some(module_path) = project
        .entries(db)
        .iter()
        .find(|(_, f)| *f == file)
        .map(|(p, _)| p.clone())
    else {
        return DeclTy::new(Ty::Unknown);
    };
    let lowerer = Lowerer::for_export(resolved_module, db.prelude(), &module_path);
    if c.ty.is_none() {
        let local = decl_ty(db, file, name).ty().clone();
        return DeclTy::new(lowerer.export_inferred(&local));
    }
    DeclTy::new(lowerer.lower_exported_const(c))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use glyph_ast::{Decl, Expr, Span, Stmt};
    use glyph_typechecker::{Primitive, Ty};
    use std::sync::Mutex;

    /// Test-only log of salsa event kinds. Cloning the wrapper shares the
    /// underlying Vec so the callback inside `CompilerDb::new` can write
    /// while the test reads.
    #[derive(Default, Clone)]
    pub struct EventLog {
        inner: Arc<Mutex<Vec<salsa::EventKind>>>,
    }

    impl EventLog {
        pub fn record(&self, kind: salsa::EventKind) {
            self.inner.lock().unwrap().push(kind);
        }

        pub fn drain(&self) -> Vec<salsa::EventKind> {
            std::mem::take(&mut *self.inner.lock().unwrap())
        }
    }

    impl CompilerDb {
        /// Drain and return all salsa events recorded since the last drain.
        /// Test-only.
        pub fn drain_events(&self) -> Vec<salsa::EventKind> {
            self.events.drain()
        }
    }

    fn new_file(db: &CompilerDb, name: &str, text: &str) -> SourceFile {
        SourceFile::new(db, name.to_string(), text.to_string())
    }

    /// The key a per-declaration query is asked with: the name the module
    /// declares the thing under.
    fn name(n: &str) -> Ident {
        Ident::from(n)
    }

    /// Count all `WillExecute` events in a salsa event log. salsa's
    /// `DatabaseKeyIndex` Debug renders as numeric ingredient/value ids
    /// (`IngredientIndex(N), Id(M)`), so we don't try to filter by query
    /// name — the test instead drains events between phases and asserts a
    /// zero-execution second phase.
    fn count_will_execute(events: &[salsa::EventKind]) -> usize {
        events
            .iter()
            .filter(|e| matches!(e, salsa::EventKind::WillExecute { .. }))
            .count()
    }

    /// Count `DidValidateMemoizedValue` events. Salsa fires this when a
    /// query's memo is checked across a revision and found to be still
    /// valid — i.e., the body did NOT re-execute. Used by day-8 tests to
    /// confirm decl_ty was a memo hit even when its (cheaper) sibling
    /// slicing queries fired WillExecute to re-validate themselves.
    fn count_validated_memos(events: &[salsa::EventKind]) -> usize {
        events
            .iter()
            .filter(|e| matches!(e, salsa::EventKind::DidValidateMemoizedValue { .. }))
            .count()
    }

    #[test]
    fn parse_query_returns_module_for_valid_source() {
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(&db, "ok.glyph", "module x\npub fn main() {}\n");
        let parsed = parse_module(&db, file);
        assert!(parsed.module().is_some());
        assert!(parsed.error().is_none());
    }

    #[test]
    fn parse_query_returns_error_for_invalid_source() {
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(&db, "bad.glyph", "module x\npub fn main(\n");
        let parsed = parse_module(&db, file);
        assert!(parsed.module().is_none());
        assert!(parsed.error().is_some());
    }

    #[test]
    fn module_symbols_query_finds_top_level_fn() {
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(&db, "ok.glyph", "module x\npub fn helper() {}\n");
        let syms = module_symbols(&db, file);
        let table = syms.symbols().expect("collect should succeed");
        assert!(table.lookup("helper").is_some());
    }

    #[test]
    fn import_diagnostics_flag_unknown_export() {
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "bad.glyph",
            "module x\nimport std/result { Result, Bogus }\n",
        );
        let diags = import_diagnostics(&db, file);
        assert_eq!(diags.errors().len(), 1, "errors: {:?}", diags.errors());
        assert!(matches!(
            &diags.errors()[0],
            ResolveError::UnknownExportedName { name, module, .. }
                if name == "Bogus" && module == "std/result"
        ));
    }

    #[test]
    fn import_diagnostics_empty_when_all_imports_resolve() {
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "ok.glyph",
            "module x\nimport std/result { Result, Ok, Err }\nimport std/array\n",
        );
        let diags = import_diagnostics(&db, file);
        assert!(diags.errors().is_empty(), "got: {:?}", diags.errors());
    }

    #[test]
    fn resolve_query_handles_basic_module() {
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "ok.glyph",
            "module x\npub fn id(a: number) -> number { return a }\n",
        );
        let r = resolve(&db, file);
        assert!(r.resolved().is_some());
        assert!(r.errors().is_empty(), "errors: {:?}", r.errors());
    }

    #[test]
    fn type_map_query_assigns_concrete_type_to_literal() {
        let db = CompilerDb::with_default_stdlib();
        let src = "module x\npub fn main() { let x = 42 }\n";
        let file = new_file(&db, "ok.glyph", src);
        let types = type_map(&db, file);
        assert!(!types.type_map().is_empty());
        // Find the `42` literal's span by walking the parsed AST and assert
        // its type entry is Ty::Prim(Int) — not just "has an entry". A
        // literal in integer form is an `int` (record 254).
        let parsed = parse_module(&db, file);
        let module = parsed.module().expect("parse should succeed");
        let span = literal_42_span(module).expect("AST should contain `42` literal");
        assert!(
            matches!(types.type_map().get(span), Ty::Prim(Primitive::Int)),
            "got {:?}",
            types.type_map().get(span)
        );
    }

    /// Locate the span of the `42` literal in `fn main() { let x = 42 }`.
    fn literal_42_span(m: &glyph_ast::Module) -> Option<Span> {
        let Decl::Fn(f) = &m.items[0] else { return None };
        let Stmt::Let(l) = &f.body.stmts[0] else { return None };
        match &l.value {
            Expr::Number { span, .. } => Some(*span),
            _ => None,
        }
    }

    #[test]
    fn downstream_queries_short_circuit_on_parse_error() {
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(&db, "bad.glyph", "module x\npub fn main(\n");
        let parsed = parse_module(&db, file);
        let syms = module_symbols(&db, file);
        let r = resolve(&db, file);
        let tm = type_map(&db, file);
        // The structured error survives — consumers can render via Display.
        assert!(parsed.error().is_some());
        assert!(syms.symbols().is_none());
        assert!(r.resolved().is_none());
        assert!(tm.type_map().is_empty());
    }

    #[test]
    fn changing_text_invalidates_downstream() {
        let mut db = CompilerDb::with_default_stdlib();
        let file = new_file(&db, "a.glyph", "module x\npub fn main() {}\n");
        // Snapshot pre-change values from every stage of the pipeline.
        let items_before = parse_module(&db, file).module().unwrap().items.len();
        let symbols_before = module_symbols(&db, file)
            .symbols()
            .map(|s| s.table.len())
            .unwrap();
        let typed_entries_before = type_map(&db, file).type_map().len();
        // Mutate the input.
        file.set_text(&mut db).to(
            "module x\npub fn main() {}\npub fn helper(x: number) -> number { return x }\n".to_string(),
        );
        // Each downstream stage observes the new AST — not just parse.
        let items_after = parse_module(&db, file).module().unwrap().items.len();
        let symbols_after = module_symbols(&db, file)
            .symbols()
            .map(|s| s.table.len())
            .unwrap();
        let typed_entries_after = type_map(&db, file).type_map().len();
        assert_eq!(items_before, 1);
        assert_eq!(items_after, 2);
        assert!(
            symbols_after > symbols_before,
            "{symbols_before} → {symbols_after}"
        );
        assert!(
            typed_entries_after > typed_entries_before,
            "{typed_entries_before} → {typed_entries_after}"
        );
    }

    #[test]
    fn unchanged_text_returns_same_result() {
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(&db, "a.glyph", "module x\npub fn main() {}\n");
        let first = parse_module(&db, file);
        let second = parse_module(&db, file);
        // Salsa memoizes on unchanged input: the second call returns a clone
        // of the cached `ParsedModule`, whose `inner: Arc<_>` is pointer-equal
        // to the first. If salsa had re-executed `parse_module`, the body
        // would have called `Arc::new(...)` and produced a fresh allocation
        // with a different address — `ptr_eq` would fail.
        assert!(Arc::ptr_eq(&first.inner, &second.inner));
    }

    #[test]
    fn other_file_results_survive_unrelated_text_change() {
        // I4's central promise: mutating file A's text does not invalidate
        // file B's queries.
        let mut db = CompilerDb::with_default_stdlib();
        let a = new_file(&db, "a.glyph", "module a\npub fn main() {}\n");
        let b = new_file(&db, "b.glyph", "module b\npub fn helper() {}\n");
        let b_first = parse_module(&db, b);
        // Touch file A.
        a.set_text(&mut db).to(
            "module a\npub fn main() {}\npub fn extra() {}\n".to_string(),
        );
        let b_second = parse_module(&db, b);
        // File B's parsed AST should still be the same Arc — salsa didn't
        // recompute it just because file A changed.
        assert!(Arc::ptr_eq(&b_first.inner, &b_second.inner));
    }

    #[test]
    fn decl_ty_returns_lowered_fn_signature() {
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "ok.glyph",
            "module x\npub fn add(a: number, b: number) -> number { return a + b }\n",
        );
        let d = decl_ty(&db, file, name("add"));
        match d.ty() {
            Ty::Fn {
                params, return_ty, ..
            } => {
                assert_eq!(params.len(), 2);
                assert!(matches!(params[0].ty, Ty::Prim(Primitive::Number)));
                assert!(matches!(params[1].ty, Ty::Prim(Primitive::Number)));
                assert!(matches!(&**return_ty, Ty::Prim(Primitive::Number)));
            }
            other => panic!("expected Ty::Fn, got {other:?}"),
        }
    }

    #[test]
    fn each_declaration_query_answers_about_the_name_it_was_asked() {
        // `DeclAst` points into the shared AST by index rather than carrying
        // its own copy of the declaration, so "which declaration" is now a
        // number stored beside the module instead of the value itself. An
        // off-by-one there is invisible to every test that asks about a
        // one-declaration file or that counts events without reading a type,
        // and it would hand the Lowerer the wrong signature for every
        // declaration but the first.
        //
        // Three declarations with three distinguishable signatures, asked for
        // by name in an order that is not source order.
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "three.glyph",
            "module x\n\
             pub fn first(a: number) -> number { return a }\n\
             pub fn second(a: string) -> string { return a }\n\
             pub fn third(a: bool) -> bool { return a }\n",
        );

        for (n, prim) in [
            ("third", Primitive::Bool),
            ("first", Primitive::Number),
            ("second", Primitive::String),
        ] {
            let ast = decl_ast(&db, file, name(n));
            let decl = ast.decl().unwrap_or_else(|| panic!("no decl for `{n}`"));
            assert_eq!(
                decl_name(decl).map(|i| i.to_string()),
                Some(n.to_string()),
                "decl_ast({n}) pointed at a different declaration"
            );
            match decl_ty(&db, file, name(n)).ty() {
                Ty::Fn { params, .. } => assert!(
                    matches!(&params[0].ty, Ty::Prim(p) if *p == prim),
                    "decl_ty({n}) lowered another declaration's parameter: {:?}",
                    params[0].ty
                ),
                other => panic!("expected Ty::Fn for `{n}`, got {other:?}"),
            }
        }
    }

    #[test]
    fn the_per_declaration_memos_share_one_copy_of_the_file() {
        // Everything the per-declaration layer copies, it copies once per
        // declaration, so a file pays for it as many times as it has
        // declarations. `resolved_decl` used to clone the whole symbol table
        // and scan every resolution in the file for each one, which is what
        // made filling the layer cost more than the assignment it wraps.
        //
        // Both wrappers now hold the upstream query's own output. This pins
        // that as a property rather than as a comment: across every
        // declaration in a file, the memos point at ONE `ParsedModule` and ONE
        // `Resolved`, not one per declaration. A regression that reintroduces
        // a per-declaration copy shows up here as a count equal to the number
        // of declarations.
        use indexmap::IndexSet;
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "x.glyph",
            "module x\n\
             pub fn a(n: number) -> number { return n }\n\
             pub fn b(n: number) -> number { return n }\n\
             pub fn c(n: number) -> number { return n }\n",
        );

        let mut asts: IndexSet<usize> = IndexSet::new();
        let mut resolveds: IndexSet<usize> = IndexSet::new();
        for n in ["a", "b", "c"] {
            let ast = decl_ast(&db, file, name(n));
            let (parsed, _) = ast.inner.at.as_ref().expect("parsed");
            asts.insert(Arc::as_ptr(&parsed.inner) as usize);

            let rd = resolved_decl(&db, file, name(n));
            let resolved = rd.inner.resolved.as_ref().expect("resolved");
            resolveds.insert(Arc::as_ptr(&resolved.inner) as usize);
        }
        assert_eq!(
            asts.len(),
            1,
            "three declarations pinned {} parsed modules; the AST is being copied per declaration",
            asts.len()
        );
        assert_eq!(
            resolveds.len(),
            1,
            "three declarations pinned {} resolver outputs; the resolve is being copied per declaration",
            resolveds.len()
        );
    }

    #[test]
    fn decl_ty_unknown_for_non_callable_decl() {
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "ok.glyph",
            "module x\npub type User = { name: string }\n",
        );
        // Type decls don't produce a Fn-shaped DeclTy in this query.
        let d = decl_ty(&db, file, name("User"));
        assert!(matches!(d.ty(), Ty::Unknown));
    }

    #[test]
    fn decl_ty_unknown_for_a_name_the_module_does_not_declare() {
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(&db, "ok.glyph", "module x\npub fn one() {}\n");
        let d = decl_ty(&db, file, name("nope"));
        assert!(matches!(d.ty(), Ty::Unknown));
    }

    #[test]
    fn decl_ty_memoizes_per_decl_name_within_a_revision() {
        // First-phase calls fill the cache; the second-phase repeat calls
        // must execute zero queries — salsa returns the memoized DeclTy for
        // each (file, name) key without re-running any body.
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "two.glyph",
            "module x\npub fn add(a: number, b: number) -> number { return a + b }\npub fn ident(x: string) -> string { return x }\n",
        );
        // Discard any events produced by `SourceFile::new` itself so the
        // phase-1 count reflects only the decl_ty fetches.
        db.drain_events();
        // Phase 1: prime the cache.
        let _ = decl_ty(&db, file, name("add"));
        let _ = decl_ty(&db, file, name("ident"));
        let primed = db.drain_events();
        // The two decl_ty calls drag in parse_module, module_symbols, resolve,
        // plus decl_ty(0) and decl_ty(1) themselves — at least 4 WillExecute
        // events. `>= 4` lets the assertion absorb harmless additions (like
        // a future intermediate query) without going so loose that a
        // regression that silently skipped decl_ty would still pass.
        assert!(
            count_will_execute(&primed) >= 4,
            "phase-1 should run parse_module + module_symbols + resolve + decl_ty(0) + decl_ty(1); events: {primed:?}"
        );
        // Phase 2: repeat calls in the same revision. Should be cache hits.
        let _ = decl_ty(&db, file, name("add"));
        let _ = decl_ty(&db, file, name("ident"));
        let _ = decl_ty(&db, file, name("add"));
        let repeats = db.drain_events();
        assert_eq!(
            count_will_execute(&repeats),
            0,
            "repeat calls should hit the per-decl memo; events: {repeats:?}"
        );
    }

    #[test]
    fn editing_one_fn_body_keeps_other_fn_decl_ty_content_equal() {
        // Day-6 acceptance: changing the body of fn #0 must produce a
        // *content-equal* DeclTy for fn #1 across the edit, so downstream
        // consumers that depend on decl_ty(file, "ident") can be backdated by
        // salsa and skip re-execution. Salsa's backdating compares the
        // old and new answers with `PartialEq` — when our wrapper's
        // PartialEq returns true, downstream queries observe "no change."
        //
        // Note: salsa does NOT preserve memo Arc identity across re-execution
        // (see `function/backdate.rs`); it preserves the `changed_at`
        // revision instead. So Arc::ptr_eq does NOT hold here. The honest
        // verification is content equality plus the per-decl memo test
        // above, which exercises the same plumbing.
        let mut db = CompilerDb::with_default_stdlib();
        let src_before = r#"module x
fn add(a: number, b: number) -> number { return a + b }
fn ident(x: string) -> string { return x }
"#;
        let file = new_file(&db, "two.glyph", src_before);
        let add_before = decl_ty(&db, file, name("add"));
        let ident_before = decl_ty(&db, file, name("ident"));
        let src_after = r#"module x
fn add(a: number, b: number) -> number { return b + a }
fn ident(x: string) -> string { return x }
"#;
        file.set_text(&mut db).to(src_after.to_string());
        let add_after = decl_ty(&db, file, name("add"));
        let ident_after = decl_ty(&db, file, name("ident"));
        assert_eq!(add_before.ty(), add_after.ty());
        assert_eq!(ident_before.ty(), ident_after.ty());
    }

    #[test]
    fn changing_fn_signature_changes_its_decl_ty_content() {
        let mut db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "one.glyph",
            "module x\npub fn id(a: number) -> number { return a }\n",
        );
        let before = decl_ty(&db, file, name("id"));
        // Change `a: number` to `a: string`.
        file.set_text(&mut db).to(
            "module x\npub fn id(a: string) -> number { return a }\n".to_string(),
        );
        let after = decl_ty(&db, file, name("id"));
        assert_ne!(before.ty(), after.ty(), "signature change should change DeclTy");
        match after.ty() {
            Ty::Fn {
                params, return_ty, ..
            } => {
                assert_eq!(params.len(), 1);
                assert!(matches!(params[0].ty, Ty::Prim(Primitive::String)));
                assert!(matches!(&**return_ty, Ty::Prim(Primitive::Number)));
            }
            other => panic!("expected Ty::Fn, got {other:?}"),
        }
    }

    #[test]
    fn decl_ty_for_component_returns_fn_shape() {
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "comp.glyph",
            "module x\npub component Btn(props: { label: string }) -> Component { return <button></button> }\n",
        );
        let d = decl_ty(&db, file, name("Btn"));
        match d.ty() {
            Ty::Fn { params, .. } => {
                assert_eq!(params.len(), 1);
                assert!(
                    matches!(&params[0].ty, Ty::Record { fields } if fields.len() == 1 && fields[0].name.as_ref() == "label" && matches!(fields[0].ty, Ty::Prim(Primitive::String))),
                    "{:?}",
                    params[0].ty
                );
            }
            other => panic!("expected Ty::Fn, got {other:?}"),
        }
    }

    /// G433: an unannotated `const` is its initializer's type, and one whose
    /// initializer reads itself back is a query cycle that answers `Unknown`
    /// instead of panicking.
    #[test]
    fn decl_ty_of_an_unannotated_const_is_its_initializers_type() {
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "ok.glyph",
            "module x\npub const PI = 3.14\nconst A = B\nconst B = A\n",
        );
        let d = decl_ty(&db, file, name("PI"));
        assert_eq!(d.ty(), &Ty::Prim(glyph_typechecker::Primitive::Number));
        assert_eq!(decl_ty(&db, file, name("A")).ty(), &Ty::Unknown);
    }

    #[test]
    fn type_map_consumes_decl_ty_so_body_edit_does_not_relower_other_fns() {
        // Day-7 acceptance: `type_map` now routes per-decl Ty lookups
        // through the salsa-tracked `decl_ty` query. After editing one fn's
        // body, re-running `type_map` causes `decl_ty(file, name)` to re-execute
        // for every k (since parse_module/resolve are per-file inputs) — but
        // for k whose signature is unchanged, the new Ty is content-equal,
        // the old and new answers compare equal, and salsa backdates the
        // revision counter. A later direct call to `decl_ty(file, name)` then
        // returns from the memo without re-running.
        //
        // Fixture: `use_helper` references `helper`, so type_map's walk
        // invokes `SalsaDeclTy::decl_ty(helper_idx)`. `helper` is not
        // referenced from anywhere, so `SalsaDeclTy::decl_ty(use_helper_idx)`
        // is NOT invoked by type_map — `decl_ty(file, "use_helper")` enters the memo
        // only when called directly.
        let mut db = CompilerDb::with_default_stdlib();
        // Edit `helper`'s body `a + 1` → `1 + a`. Same length, same set of
        // expression spans — every TypeMap key is preserved across the edit
        // and every Ty value (`Int` for both `a` and `1`, `Unknown` for
        // the binary op) is unchanged. `use_helper`'s body is untouched.
        let src_before = r#"module x
fn helper(a: int) -> number { return a + 1 }
fn use_helper(x: number) -> number { return helper(x) }
"#;
        let file = new_file(&db, "calls.glyph", src_before);
        let before = type_map(&db, file);
        let src_after = r#"module x
fn helper(a: int) -> number { return 1 + a }
fn use_helper(x: number) -> number { return helper(x) }
"#;
        file.set_text(&mut db).to(src_after.to_string());
        // Drain events so the next assertion measures only post-edit work.
        db.drain_events();
        let after = type_map(&db, file);
        let post_edit_events = db.drain_events();
        // Full content equality — not just `len()`. `TypeMap: PartialEq + Eq`
        // (added in day 5) makes this a strict check. A bug that returned
        // wrong `Ty` values for any span would be caught here.
        assert_eq!(
            before.type_map(),
            after.type_map(),
            "type_map should be content-equal across a body-only edit",
        );
        // The post-edit type_map run executes parse_module, module_symbols,
        // resolve, decl_ty(0) [helper], decl_ty(1) is NOT visited by
        // type_map's walk because helper is unreferenced... wait — in this
        // fixture helper IS referenced by use_helper, so decl_ty(helper)
        // does fire during type_map's walk. So phase-1 count is roughly
        // parse + symbols + resolve + decl_ty(helper) + type_map = 5.
        // What we care about: it shouldn't be much more. A loose `<= 8`
        // upper bound lets future cheap intermediate queries land without
        // breaking the test, while still flagging a regression that re-ran
        // every decl in a large file.
        let post_edit_count = count_will_execute(&post_edit_events);
        assert!(
            post_edit_count <= 8,
            "post-edit type_map should re-execute a bounded set of queries; got {post_edit_count}, events: {post_edit_events:?}"
        );
        // After the post-edit run, calling decl_ty for the referenced helper
        // hits the memo (the resolver inside type_map already warmed it
        // AND salsa's backdating preserved its revision). Zero WillExecute.
        let _ = decl_ty(&db, file, name("helper"));
        let helper_events = db.drain_events();
        assert_eq!(
            count_will_execute(&helper_events),
            0,
            "decl_ty(helper) should be a memo hit after the post-edit type_map; events: {helper_events:?}"
        );
        // No-op repeat type_map call also fires zero WillExecute — the full
        // chain (parse_module → resolve → decl_ty → type_map) is cached.
        let _ = type_map(&db, file);
        let repeat_events = db.drain_events();
        assert_eq!(
            count_will_execute(&repeat_events),
            0,
            "repeat type_map call should hit the memo end-to-end; events: {repeat_events:?}"
        );
    }

    #[test]
    fn type_map_warms_salsa_decl_ty_for_referenced_decls_and_only_those() {
        // Structural check that type_map's resolver routes through the
        // salsa-tracked `decl_ty` query — and only invokes it for decls that
        // are actually referenced from an expression. The asymmetric
        // invariant matters: it pins type_map's behavior at the per-ref
        // granularity. If a future refactor made type_map eager-warm every
        // decl, the unreferenced `main` would also be cached — a different
        // (potentially less correct) regime.
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "calls.glyph",
            "module x\npub fn helper() -> number { return 1 }\npub fn main() -> number { return helper() }\n",
        );
        // Pin the (idx, name) mapping the rest of the test relies on. If a
        // future contributor reorders the fixture, this assertion fails
        // loudly instead of silently inverting the test's meaning.
        let parsed = parse_module(&db, file);
        let module = parsed.module().expect("parse should succeed");
        assert!(
            matches!(&module.items[0], glyph_ast::Decl::Fn(f) if f.name.as_ref() == "helper"),
            "fixture invariant: the first declaration must be `helper`"
        );
        assert!(
            matches!(&module.items[1], glyph_ast::Decl::Fn(f) if f.name.as_ref() == "main"),
            "fixture invariant: the second declaration must be `main`"
        );

        let _ = type_map(&db, file);
        db.drain_events();
        // `helper` is referenced by `main` → its decl_ty memo should be warm.
        let _ = decl_ty(&db, file, name("helper"));
        let helper_events = db.drain_events();
        assert_eq!(
            count_will_execute(&helper_events),
            0,
            "decl_ty(helper) should be a memo hit (referenced by main); events: {helper_events:?}"
        );
        // `main` is the entry point itself; nothing else references it →
        // its decl_ty memo should NOT have been warmed by type_map.
        let _ = decl_ty(&db, file, name("main"));
        let main_events = db.drain_events();
        assert!(
            count_will_execute(&main_events) >= 1,
            "decl_ty(main) should fire WillExecute (unreferenced — not warmed); events: {main_events:?}"
        );
    }

    use glyph_resolver::{verify_imports as verify_imports_fn, CompositeGraph};

    #[test]
    fn module_exports_lists_top_level_decls_only() {
        // Top-level fn, type, const, and component all become exports.
        // Imports do NOT (D15: no re-export).
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "lib.glyph",
            "module lib\nimport std/array\npub fn helper() -> number { return 1 }\npub type User = { name: string }\npub const PI = 3.14\n",
        );
        let exports = module_exports(&db, file);
        let names = &exports.exports().names;
        assert!(names.contains("helper" as &str), "expected `helper`");
        assert!(names.contains("User" as &str), "expected `User`");
        assert!(names.contains("PI" as &str), "expected `PI`");
        // `array` was introduced by `import std/array` — it's a local
        // binding in `lib`, not an export FROM `lib`.
        assert!(!names.contains("array" as &str), "imports should not re-export");
    }

    #[test]
    fn module_exports_excludes_private_decls() {
        // 0.1.16: only `pub` names form the export surface. A private helper is
        // invisible to another module's `import M { N }`.
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "lib.glyph",
            "module lib\npub fn api() -> number { return 1 }\nfn secret() -> number { return 2 }\n",
        );
        let exports = module_exports(&db, file);
        let names = &exports.exports().names;
        assert!(names.contains("api" as &str), "pub is exported");
        assert!(!names.contains("secret" as &str), "private is not exported");
    }

    #[test]
    fn module_exports_includes_union_variants() {
        // Tagged-union variants are hoisted into module scope as Variant
        // symbols (see glyph-resolver/collect.rs); they're part of the
        // module's exported surface.
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "lib.glyph",
            "module lib\npub type FeedError = | NotFound | Timeout\n",
        );
        let exports = module_exports(&db, file);
        let names = &exports.exports().names;
        assert!(names.contains("FeedError" as &str));
        assert!(names.contains("NotFound" as &str));
        assert!(names.contains("Timeout" as &str));
    }

    #[test]
    fn project_graph_serves_cross_module_named_imports() {
        let db = CompilerDb::with_default_stdlib();
        let lib = new_file(
            &db,
            "lib.glyph",
            "module lib\npub fn helper() -> number { return 1 }\npub fn other() -> number { return 2 }\n",
        );
        let app = new_file(&db, "app.glyph", "module app\nimport lib { helper }\n");
        let project = ProjectGraph::build(&db, [("lib", lib)]);
        let stdlib = StdlibStubs::new();
        let composite = CompositeGraph {
            first: &stdlib,
            second: &project,
        };
        let parsed = parse_module(&db, app);
        let errs = verify_imports_fn(parsed.module().expect("parse"), &composite);
        assert!(
            errs.is_empty(),
            "import lib {{ helper }} should resolve via the project graph; got: {errs:?}"
        );
    }

    #[test]
    fn project_graph_flags_unknown_export() {
        let db = CompilerDb::with_default_stdlib();
        let lib = new_file(
            &db,
            "lib.glyph",
            "module lib\npub fn helper() -> number { return 1 }\n",
        );
        let app = new_file(&db, "app.glyph", "module app\nimport lib { bogus }\n");
        let project = ProjectGraph::build(&db, [("lib", lib)]);
        let stdlib = StdlibStubs::new();
        let composite = CompositeGraph {
            first: &stdlib,
            second: &project,
        };
        let parsed = parse_module(&db, app);
        let errs = verify_imports_fn(parsed.module().expect("parse"), &composite);
        assert_eq!(errs.len(), 1, "errs: {errs:?}");
        assert!(matches!(
            &errs[0],
            ResolveError::UnknownExportedName { name, module, .. }
                if name == "bogus" && module == "lib"
        ));
    }

    #[test]
    fn module_exports_memoizes_across_body_edits_that_dont_change_decl_names() {
        // The export *set* doesn't change when a fn body is edited (only
        // the names matter). After set_text, salsa walks the dep chain:
        //   - parse_module re-executes (text changed, output differs)
        //   - module_symbols re-executes (parse_module changed) but its
        //     SymbolTable is content-equal across the edit → backdated
        //   - module_exports sees its sole dep is backdated, validates
        //     WITHOUT re-executing its own body → DidValidateMemoizedValue
        //
        // The two assertions below pin this fire pattern: at most 2
        // WillExecute events (parse_module + module_symbols, NOT
        // module_exports), and at least 1 DidValidateMemoizedValue
        // (module_exports served from cache).
        let mut db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "lib.glyph",
            "module lib\npub fn helper(a: number) -> number { return a + 1 }\n",
        );
        let _ = module_exports(&db, file);
        // Body-only edit, same length so spans stay stable.
        file.set_text(&mut db).to(
            "module lib\npub fn helper(a: number) -> number { return 1 + a }\n".to_string(),
        );
        db.drain_events();
        let _ = module_exports(&db, file);
        let events = db.drain_events();
        let we = count_will_execute(&events);
        let valid = count_validated_memos(&events);
        // `we <= 2` excludes module_exports from the re-executed set; a
        // regression where module_exports re-runs its body would yield
        // we=3 (parse_module + module_symbols + module_exports).
        assert!(
            we <= 2,
            "module_exports should not re-execute (only parse_module + module_symbols may); got we={we}, events: {events:?}"
        );
        // `valid >= 1` confirms a memo hit fired. Jointly with `we <= 2`,
        // this proves module_exports is the validated query (not just
        // module_symbols transiently). Do not drop either assertion.
        assert!(
            valid >= 1,
            "module_exports should be a memo hit; got valid={valid}, events: {events:?}"
        );
    }

    #[test]
    fn import_diagnostics_resolves_against_project_via_db_input() {
        // The salsa-wired path: register `lib` on the db, then call
        // import_diagnostics on `app` — no manual CompositeGraph/verify
        // call needed. `helper` is exported by lib; the import resolves.
        let mut db = CompilerDb::with_default_stdlib();
        let lib = new_file(
            &db,
            "lib.glyph",
            "module lib\npub fn helper() -> number { return 1 }\n",
        );
        let app = new_file(&db, "app.glyph", "module app\nimport lib { helper }\n");
        db.set_project(vec![("lib".to_string(), lib)]);
        let diags = import_diagnostics(&db, app);
        assert!(diags.errors().is_empty(), "errors: {:?}", diags.errors());
    }

    #[test]
    fn import_diagnostics_flags_unknown_project_export_via_db_input() {
        let mut db = CompilerDb::with_default_stdlib();
        let lib = new_file(
            &db,
            "lib.glyph",
            "module lib\npub fn helper() -> number { return 1 }\n",
        );
        let app = new_file(
            &db,
            "app.glyph",
            "module app\nimport lib { helper, bogus }\n",
        );
        db.set_project(vec![("lib".to_string(), lib)]);
        let diags = import_diagnostics(&db, app);
        assert!(diags.errors().iter().find(|e| matches!(
                e,
                ResolveError::UnknownExportedName { name, .. } if name == "bogus"
            )).is_some(), "expected UnknownExportedName(bogus); got: {:?}", diags.errors());
    }

    #[test]
    fn the_namespace_spelling_of_a_non_pub_type_is_the_same_e0105() {
        // `import lib { Secret }` on a non-`pub` type has always been E0105.
        // `import lib` plus `lib.Secret` used to report nothing, and once an
        // imported type had an identity that silence also handed out the private
        // type's field set. Visibility must not depend on the spelling.
        let mut db = CompilerDb::with_default_stdlib();
        let lib = new_file(
            &db,
            "lib.glyph",
            "module lib\ntype Secret = { hidden: string }\npub type Open = { shown: string }\n",
        );
        let app = new_file(
            &db,
            "app.glyph",
            "module app\nimport lib\npub fn f(s: lib.Secret) -> string { return s.hidden }\n",
        );
        db.set_project(vec![("lib".to_string(), lib)]);
        let diags = import_diagnostics(&db, app);
        assert!(
            diags.errors().iter().any(|e| matches!(
                e,
                ResolveError::UnknownExportedName { name, module, .. }
                    if name == "Secret" && module == "lib"
            )),
            "expected UnknownExportedName(Secret); got: {:?}",
            diags.errors()
        );
    }

    #[test]
    fn a_component_element_through_a_namespace_is_held_to_the_export_rule() {
        // G244. `import lib { Secret }` is E0105, and so is the member
        // expression `lib.Secret`; the element `<lib.Secret>` reported nothing
        // and left the unexported component to `tsc`. A closing tag spells the
        // name again and is not a second diagnostic, and an exported
        // component stays clean through the namespace and through an alias.
        let mut db = CompilerDb::with_default_stdlib();
        let lib = new_file(
            &db,
            "lib.glyph",
            "module lib\n\
             component Secret(props: { label: string, }) {\n  return <b>{props.label}</b>\n}\n\
             pub component Open(props: { label: string, }) {\n  return <b>{props.label}</b>\n}\n",
        );
        let app = new_file(
            &db,
            "app.glyph",
            "module app\nimport lib\nimport lib as l\n\
             pub component A() {\n  return <div><lib.Secret label=\"x\">hi</lib.Secret>\
             <lib.Open label=\"y\" /><l.Open label=\"z\">hi</l.Open></div>\n}\n",
        );
        db.set_project(vec![("lib".to_string(), lib)]);
        let diags = import_diagnostics(&db, app);
        let names: Vec<&str> = diags
            .errors()
            .iter()
            .filter_map(|e| match e {
                ResolveError::UnknownExportedName { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(names, vec!["Secret"], "errors: {:?}", diags.errors());
    }

    #[test]
    fn the_namespace_spelling_of_a_pub_type_stays_clean() {
        // The other half of the pair: the check must not fire on an exported
        // sibling type, through either the plain namespace or the alias, and must
        // stay permissive on a stdlib namespace type.
        let mut db = CompilerDb::with_default_stdlib();
        let lib = new_file(
            &db,
            "lib.glyph",
            "module lib\npub type Open = { shown: string }\n",
        );
        let app = new_file(
            &db,
            "app.glyph",
            "module app\nimport lib\nimport lib as l\nimport std/http\n\
             pub fn f(a: lib.Open, b: l.Open, r: http.Response) -> string { return a.shown }\n",
        );
        db.set_project(vec![("lib".to_string(), lib)]);
        let diags = import_diagnostics(&db, app);
        assert!(diags.errors().is_empty(), "errors: {:?}", diags.errors());
    }

    #[test]
    fn removing_a_lib_export_auto_invalidates_dependent_app_diagnostics() {
        // Day-10 acceptance: edit lib.glyph to remove `helper`, then
        // app.glyph's import_diagnostics auto-fires UnknownExportedName
        // without the caller doing anything (no graph rebuild, no
        // explicit invalidation). Salsa walks the chain
        // app.import_diagnostics → project_exports → module_exports(lib);
        // when module_exports(lib) changes, project_exports updates, and
        // app's diagnostics re-execute against the new export set.
        let mut db = CompilerDb::with_default_stdlib();
        let lib = new_file(
            &db,
            "lib.glyph",
            "module lib\npub fn helper() -> number { return 1 }\n",
        );
        let app = new_file(&db, "app.glyph", "module app\nimport lib { helper }\n");
        db.set_project(vec![("lib".to_string(), lib)]);
        let before = import_diagnostics(&db, app);
        assert!(before.errors().is_empty(), "before: {:?}", before.errors());

        // Remove `helper` from lib (replace with a differently-named fn).
        lib.set_text(&mut db).to(
            "module lib\npub fn other() -> number { return 1 }\n".to_string(),
        );
        let after = import_diagnostics(&db, app);
        assert!(
            after.errors().iter().any(|e| matches!(
                e,
                ResolveError::UnknownExportedName { name, .. } if name == "helper"
            )),
            "expected UnknownExportedName(helper) after removal; got: {:?}",
            after.errors()
        );
    }

    #[test]
    fn body_only_edit_to_lib_does_not_invalidate_app_diagnostics() {
        // When only a body changes in lib, lib's exports don't change,
        // so module_exports(lib) backdates, so project_exports backdates,
        // so app's import_diagnostics is a memo hit. Verifies the
        // per-stage backdating actually fires across the file boundary.
        //
        // The chain salsa re-validates on this edit: parse_module(lib),
        // module_symbols(lib), module_exports(lib), project_exports —
        // four re-executions where the upstream value differs but the
        // downstream output is content-equal, so each backdates. Then
        // import_diagnostics(app)'s dep is fresh, so import_diagnostics
        // itself gets DidValidateMemoizedValue without re-executing.
        let mut db = CompilerDb::with_default_stdlib();
        let lib = new_file(
            &db,
            "lib.glyph",
            "module lib\npub fn helper(a: number) -> number { return a + 1 }\n",
        );
        let app = new_file(&db, "app.glyph", "module app\nimport lib { helper }\n");
        db.set_project(vec![("lib".to_string(), lib)]);
        let _ = import_diagnostics(&db, app);
        // Same-length body swap, exports unchanged.
        lib.set_text(&mut db).to(
            "module lib\npub fn helper(a: number) -> number { return 1 + a }\n".to_string(),
        );
        db.drain_events();
        let _ = import_diagnostics(&db, app);
        let events = db.drain_events();
        let we = count_will_execute(&events);
        let valid = count_validated_memos(&events);
        // **Jointly load-bearing**: `we <= 4` excludes
        // `import_diagnostics(app)` from the re-executed set (a
        // regression where it re-ran would push the count to ≥5).
        // `valid >= 1` confirms a memo hit fired — combined with the
        // bound, it must be import_diagnostics(app)'s memo hit. Without
        // the `we` bound, `valid >= 1` alone is satisfied by
        // module_exports/project_exports' backdating without import_
        // diagnostics actually being a hit.
        assert!(
            we <= 4,
            "post-edit chain should fire at most parse_module(lib) + \
             module_symbols(lib) + module_exports(lib) + project_exports \
             — NOT import_diagnostics(app); got we={we}, events: {events:?}"
        );
        assert!(
            valid >= 1,
            "expected ≥1 DidValidateMemoizedValue (import_diagnostics(app) \
             served from cache when lib's exports stable); events: {events:?}"
        );
    }

    #[test]
    fn length_changing_body_edit_skips_decl_ty_for_other_fns() {
        // Day-12 acceptance: the source-byte canonical for `DeclAst` and
        // `ResolvedDecl` makes their PartialEq immune to absolute-span
        // shifts. So a length-changing edit to fn 0's body (which shifts
        // every later decl's spans) no longer invalidates decl_ty for
        // those later decls — their canonical bytes are unchanged.
        //
        // Day 8's `editing_one_fn_body_skips_decl_ty_for_other_fns` used
        // an equal-length swap; this test exercises the genuinely
        // length-changing case that day-8's wrapper could not handle.
        let mut db = CompilerDb::with_default_stdlib();
        let src_before = r#"module x
fn helper(a: number) -> number { return a }
fn other(x: number) -> number { return x }
"#;
        let file = new_file(&db, "two.glyph", src_before);
        // Prime both decl_ty memos.
        let _ = decl_ty(&db, file, name("helper"));
        let _ = decl_ty(&db, file, name("other"));
        db.drain_events();
        // Length-changing edit: `return a` → `return a + 1 + 2 + 3`.
        // The original was 8 chars in the body content; the new one is
        // 20 chars. `other`'s bytes shift later in the file accordingly.
        let src_after = r#"module x
fn helper(a: number) -> number { return a + 1 + 2 + 3 }
fn other(x: number) -> number { return x }
"#;
        file.set_text(&mut db).to(src_after.to_string());
        db.drain_events();
        // decl_ty for `other` should still be served from
        // memo despite the absolute-span shift. The source bytes
        // covered by `other`'s outer span are byte-identical to before;
        // the canonical comparison detects that.
        let _ = decl_ty(&db, file, name("other"));
        let events = db.drain_events();
        let we = count_will_execute(&events);
        let valid = count_validated_memos(&events);
        // **Exact count rather than upper bound.** The chain
        // re-validates exactly five queries: parse_module, module_symbols,
        // resolve, decl_ast(other_idx), resolved_decl(other_idx). Each
        // runs to compute a new value; salsa's `PartialEq` check then
        // compares that value against the cached canonical. The day-12 win:
        // decl_ast and resolved_decl produce content-equal canonicals
        // (source bytes unchanged for the untouched decl), so backdating
        // fires and decl_ty's deps are considered fresh — decl_ty's body
        // does NOT re-execute.
        //
        // Why exact rather than `we <= 5`: a future tracked query inserted
        // into the chain would push the count to 6 and a one-sided bound
        // would still pass (or, in a regression where decl_ty also runs,
        // count to 6 and would pass for the wrong reason). Pinning the
        // count to 5 forces a deliberate retabulation when the chain
        // changes — and confirms decl_ty (the 6th potential query in this
        // walk) stayed out of the re-executed set.
        assert_eq!(
            we, 5,
            "expected exactly 5 WillExecute (parse + symbols + resolve + decl_ast + resolved_decl, NOT decl_ty); events: {events:?}"
        );
        assert!(
            valid >= 1,
            "expected ≥1 DidValidateMemoizedValue (decl_ty served from memo across length-changing edit); got valid={valid}, events: {events:?}"
        );
    }

    #[test]
    fn writing_a_file_the_text_it_already_holds_costs_nothing() {
        // salsa 0.28 does not backdate an input write. A byte-identical write
        // opens a new revision anyway, and every query downstream of the file
        // re-executes to discover that nothing moved. The tools that do this
        // are ordinary ones: a formatter that made no edit, an editor saving
        // an untouched buffer, a generator re-emitting the output it emitted
        // last time.
        let (mut db, log) = recording_db();
        let src = "module x\npub fn charge(a: number) -> number { return a + 1 }\n";
        let file = new_file(&db, "x.glyph", src);
        db.set_project(vec![("x".to_string(), file)]);
        let before = type_map(&db, file);
        let _ = ran(&log);

        let changed = db.set_file_text(file, src.to_string());
        let after = type_map(&db, file);
        let events = ran(&log);

        assert!(!changed, "a byte-identical write reported a change");
        assert_eq!(before.type_map(), after.type_map());
        assert!(
            events.is_empty(),
            "a write of the text the file already held re-executed queries: {events:?}"
        );
    }

    #[test]
    fn writing_a_file_text_it_does_not_hold_still_lands() {
        // The other half, and the reason the guard is a comparison rather than
        // a skip: an actual edit has to reach the database.
        let (mut db, log) = recording_db();
        let before_src = "module x\npub fn charge(a: number) -> number { return a + 1 }\n";
        let after_src = "module x\npub fn charge(a: string) -> string { return a }\n";
        let file = new_file(&db, "x.glyph", before_src);
        db.set_project(vec![("x".to_string(), file)]);
        let before = decl_ty(&db, file, name("charge"));
        let _ = ran(&log);

        let changed = db.set_file_text(file, after_src.to_string());
        let after = decl_ty(&db, file, name("charge"));
        let events = ran(&log);

        assert!(changed, "a real edit reported no change");
        assert_ne!(
            before.ty(),
            after.ty(),
            "the signature changed and the lowered type did not"
        );
        assert!(
            events.iter().any(|k| k.starts_with("decl_ty")),
            "a real edit did not re-lower the declaration it changed: {events:?}"
        );
    }

    #[test]
    fn inserting_a_declaration_above_leaves_the_others_type_memoized() {
        // The identity half of the incremental story. A body edit already
        // spares the untouched declarations (the two tests above): their
        // source bytes do not change, and `DeclAst`/`ResolvedDecl` compare
        // bytes rather than positions, so the memo survives. An *insertion*
        // above them was the case that still cost a re-lowering, and it is the
        // edit an agent makes most often: adding a declaration to a file.
        //
        // Under a position key the untouched declaration has to be asked for
        // under a different key after the insert, so the answer cannot be
        // memoized under any circumstances: nobody ever asked that key. Keyed
        // by name it is the same question, and the memo answers it.
        let (mut db, log) = recording_db();
        let charge = "pub fn charge(a: number) -> number { let x = a + 1 return x }\n";
        let before = format!("module x\n{charge}");
        let after =
            format!("module x\npub fn audit(n: number) -> number {{ return n }}\n{charge}");
        let file = new_file(&db, "x.glyph", &before);
        let before_ty = decl_ty(&db, file, name("charge"));
        let _ = ran(&log);

        file.set_text(&mut db).to(after);
        let after_ty = decl_ty(&db, file, name("charge"));
        let events = ran(&log);

        assert_eq!(
            before_ty, after_ty,
            "the declaration's own bytes did not change, so neither did its type"
        );
        assert!(
            !events.iter().any(|k| k.starts_with("decl_ty")),
            "a declaration inserted above re-lowered an untouched declaration: {events:?}"
        );
    }

    #[test]
    fn editing_one_fn_body_skips_decl_ty_for_other_fns() {
        // Day-8 acceptance: with per-decl input slicing in place
        // (decl_ast + resolved_decl), editing fn 0's body must NOT cause
        // decl_ty for `use_helper` to re-execute. The previous regime had
        // decl_ty re-running for every declaration on every edit and relying
        // on output-level backdating to spare downstream consumers. The win
        // moved upstream: decl_ty for an unedited declaration doesn't run.
        //
        // Fixture is an equal-length body edit so neither decl's spans
        // shift across the change. Without that the DeclAst Eq (which
        // includes span values) would invalidate the unedited decl too.
        let mut db = CompilerDb::with_default_stdlib();
        let src_before = r#"module x
fn helper(a: number) -> number { return a + 1 }
fn use_helper(x: number) -> number { return helper(x) }
"#;
        let file = new_file(&db, "two.glyph", src_before);
        // Prime decl_ty for both decls.
        let _ = decl_ty(&db, file, name("helper"));
        let _ = decl_ty(&db, file, name("use_helper"));
        db.drain_events();
        // Same-length body edit to `helper` only — `use_helper`'s body and
        // signature are untouched and at the same byte positions.
        let src_after = r#"module x
fn helper(a: number) -> number { return 1 + a }
fn use_helper(x: number) -> number { return helper(x) }
"#;
        file.set_text(&mut db).to(src_after.to_string());
        // decl_ty for the EDITED fn should fire (its decl_ast changed).
        let _ = decl_ty(&db, file, name("helper"));
        let edited_events = db.drain_events();
        assert!(
            count_will_execute(&edited_events) >= 1,
            "decl_ty(helper) should re-execute after its body changed; events: {edited_events:?}"
        );
        // decl_ty for the UNEDITED fn — the day-8 win. Salsa walks the
        // dep graph to verify freshness: decl_ast and resolved_decl for
        // `use_helper` re-execute as part of validation (they
        // cheaply return content-equal values), but that decl_ty's
        // own body does NOT re-run — salsa serves it as a memo hit. The
        // tell is a `DidValidateMemoizedValue` event, not a `WillExecute`,
        // for decl_ty's ingredient.
        //
        // What this catches: a regression where decl_ty was wired back to
        // depend on parse_module/resolve directly would see decl_ty itself
        // re-execute (WillExecute on ingredient 5), and no
        // DidValidateMemoizedValue would fire for it.
        let _ = decl_ty(&db, file, name("use_helper"));
        let unedited_events = db.drain_events();
        let we = count_will_execute(&unedited_events);
        let valid = count_validated_memos(&unedited_events);
        // The two assertions below are **jointly load-bearing**. The
        // documented regression — re-coupling decl_ty to parse_module/
        // resolve directly — yields we=1 (decl_ty alone re-executing)
        // and valid=0. The `we <= 2` bound admits we=1, so it does NOT
        // catch the regression on its own; `valid >= 1` is what rejects
        // it. Do not drop either assertion thinking the other suffices.
        //
        // The two re-validations counted under `we` are decl_ast and
        // resolved_decl for `use_helper` — both cheap (clone-a-Decl and
        // filter-spans, respectively). Day-8's promise is that decl_ty's
        // body is NOT among the re-executed queries.
        assert!(
            we <= 2,
            "expected ≤2 WillExecute (decl_ast + resolved_decl validation); got {we} events: {unedited_events:?}"
        );
        assert!(
            valid >= 1,
            "expected ≥1 DidValidateMemoizedValue (decl_ty served from memo); got {valid} events: {unedited_events:?}"
        );
    }

    // ----------------------------------------------------------------------
    // DeclKey / ModuleId: declaration identity that survives an insertion
    // ----------------------------------------------------------------------

    fn decl_index_of(db: &CompilerDb) -> DeclIndex {
        project_decl_keys(db, db.project_files_input())
    }

    fn symbol_id_of(db: &CompilerDb, file: SourceFile, name: &str) -> glyph_resolver::SymbolId {
        module_symbols(db, file)
            .symbols()
            .expect("symbols collected")
            .lookup(name)
            .unwrap_or_else(|| panic!("no top-level `{name}`"))
    }

    #[test]
    fn a_decl_key_survives_a_declaration_inserted_above_it() {
        // The measured case. `SymbolId` is a dense index into the module's
        // table, so a declaration inserted above `charge` renumbers it; the
        // whole reason the graph needs a second key is that its edges must not
        // move when that happens.
        let mut db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "pay.glyph",
            "module pay\npub fn charge(amount: number) -> number { return amount }\n",
        );
        db.set_project(vec![("pay".to_string(), file)]);

        let before_id = symbol_id_of(&db, file, "charge");
        let before_key = decl_index_of(&db)
            .key_of("pay", "charge")
            .expect("`charge` is keyed");

        file.set_text(&mut db).to(
            "module pay\npub fn audit() {}\npub fn charge(amount: number) -> number { return amount }\n"
                .to_string(),
        );

        let after_id = symbol_id_of(&db, file, "charge");
        let after_key = decl_index_of(&db)
            .key_of("pay", "charge")
            .expect("`charge` is still keyed");

        assert_ne!(
            before_id, after_id,
            "the symbol index has to move, or this test proves nothing"
        );
        assert_eq!(
            before_key, after_key,
            "the decl key must name the same declaration across the insertion"
        );
    }

    #[test]
    fn a_decl_key_ignores_the_declaration_kind() {
        // `kind` is deliberately not in the key. Turning `const Limit` into
        // `fn Limit()` edits one declaration; it does not replace it with a
        // different entity, and the graph's edges into it must survive.
        let mut db = CompilerDb::with_default_stdlib();
        let file = new_file(&db, "pay.glyph", "module pay\npub const Limit = 5\n");
        db.set_project(vec![("pay".to_string(), file)]);
        let as_const = decl_index_of(&db)
            .key_of("pay", "Limit")
            .expect("`Limit` is keyed as a const");

        file.set_text(&mut db)
            .to("module pay\npub fn Limit() -> number { return 5 }\n".to_string());
        let as_fn = decl_index_of(&db)
            .key_of("pay", "Limit")
            .expect("`Limit` is keyed as a fn");

        assert_eq!(as_const, as_fn);
    }

    #[test]
    fn a_module_id_does_not_depend_on_project_entry_order() {
        // `ProjectFiles::entries` is a Vec, and nothing promises a build lists
        // files in a fixed order. The index interns in module-path order so the
        // ids are a function of the file set alone.
        let mut db = CompilerDb::with_default_stdlib();
        let a = new_file(&db, "a.glyph", "module pay/charges\npub fn charge() {}\n");
        let b = new_file(&db, "b.glyph", "module pay/refunds\npub fn refund() {}\n");

        db.set_project(vec![
            ("pay/charges".to_string(), a),
            ("pay/refunds".to_string(), b),
        ]);
        let forward = decl_index_of(&db);
        let charge = forward.key_of("pay/charges", "charge").expect("charge");
        let refund = forward.key_of("pay/refunds", "refund").expect("refund");
        assert_ne!(charge.module(), refund.module());

        db.set_project(vec![
            ("pay/refunds".to_string(), b),
            ("pay/charges".to_string(), a),
        ]);
        let reversed = decl_index_of(&db);
        assert_eq!(Some(charge), reversed.key_of("pay/charges", "charge"));
        assert_eq!(Some(refund), reversed.key_of("pay/refunds", "refund"));
        assert_eq!(forward, reversed, "the index is a function of the file set");
    }

    #[test]
    fn a_private_declaration_is_keyed_even_though_it_is_not_exported() {
        // Identity is not visibility. `module_exports` filters on `pub` because
        // an export surface answers what another module may name; the index
        // answers what exists, and a private helper exists.
        let mut db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "lib.glyph",
            "module lib\npub fn api() -> number { return 1 }\nfn secret() -> number { return 2 }\n",
        );
        db.set_project(vec![("lib".to_string(), file)]);
        let idx = decl_index_of(&db);
        assert!(idx.key_of("lib", "api").is_some());
        assert!(
            idx.key_of("lib", "secret").is_some(),
            "a private declaration is still a declaration"
        );
        assert!(!module_exports(&db, file).exports().contains("secret"));
    }

    #[test]
    fn an_imported_name_is_not_keyed_to_the_importing_module() {
        // `import std/array { map }` binds `map` locally. The declaration it
        // names belongs to `std/array` and is keyed there; keying it here too
        // would make one declaration two entities.
        let mut db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "app.glyph",
            "module app\nimport std/array { map }\npub fn go() {}\n",
        );
        db.set_project(vec![("app".to_string(), file)]);
        let idx = decl_index_of(&db);
        assert!(idx.key_of("app", "go").is_some());
        assert_eq!(idx.key_of("app", "map"), None);
    }

    #[test]
    fn a_union_variant_is_keyed_alongside_its_type() {
        // Variants are hoisted into module scope, so they are nameable
        // declarations and the graph has to be able to point at one.
        let mut db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "lib.glyph",
            "module lib\npub type FeedError = | NotFound | Timeout\n",
        );
        db.set_project(vec![("lib".to_string(), file)]);
        let idx = decl_index_of(&db);
        assert!(idx.key_of("lib", "FeedError").is_some());
        assert!(idx.key_of("lib", "NotFound").is_some());
        assert!(idx.key_of("lib", "Timeout").is_some());
    }

    #[test]
    fn a_body_only_edit_leaves_the_index_content_equal() {
        // Which is what lets salsa backdate the memo: an edit that adds no
        // top-level name does not invalidate anything downstream of the index.
        let mut db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "pay.glyph",
            "module pay\npub fn charge(a: number) -> number { return a }\n",
        );
        db.set_project(vec![("pay".to_string(), file)]);
        let before = decl_index_of(&db);

        file.set_text(&mut db)
            .to("module pay\npub fn charge(a: number) -> number { return a + 0 }\n".to_string());
        let after = decl_index_of(&db);

        assert_eq!(before, after);
    }

    #[test]
    fn an_unparsable_file_contributes_no_keys_and_does_not_poison_the_rest() {
        let mut db = CompilerDb::with_default_stdlib();
        let good = new_file(&db, "good.glyph", "module good\npub fn ok() {}\n");
        let bad = new_file(&db, "bad.glyph", "module bad\npub fn broken(\n");
        db.set_project(vec![
            ("good".to_string(), good),
            ("bad".to_string(), bad),
        ]);
        let idx = decl_index_of(&db);
        assert!(idx.key_of("good", "ok").is_some());
        assert_eq!(idx.key_of("bad", "broken"), None);
        // The module itself is still interned: it is a module in the project
        // whether or not it currently parses.
        assert!(idx.module_id("bad").is_some());
    }

    // ----------------------------------------------------------------------
    // Match coverage: the exhaustiveness relation, per file and folded
    // ----------------------------------------------------------------------

    use glyph_typechecker::CoverageState;

    /// A module-local union and one match over it that names every variant.
    const LOCAL_UNION: &str = r#"module app
pub type Command =
  | Up
  | Down
pub fn run(c: Command) -> number {
  return match c {
    Up => 1,
    Down => 0,
  }
}
"#;

    /// A second declaration after the match, so an edit to it moves no span
    /// the relation records. The edit lengthens the body, which is what makes
    /// the span-keyed `TypeMap` come out different while the coverage does
    /// not.
    const OTHER_FN_BEFORE: &str = "pub fn other(x: number) -> number { return x + 1 }\n";
    const OTHER_FN_AFTER: &str = "pub fn other(x: number) -> number { return x + 1 + 2 + 3 }\n";

    /// A database that logs the *name* of every query it executes, and the log.
    ///
    /// salsa renders a `DatabaseKeyIndex` as its query name only while the
    /// database is attached, which it is inside the event callback. Counting
    /// events says how much ran; this says which query ran, which is what a
    /// claim about one query skipping needs.
    fn recording_db() -> (CompilerDb, Arc<Mutex<Vec<String>>>) {
        let log: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let recorder = Arc::clone(&log);
        let sink: EventSink = Arc::new(move |event: &Event| {
            if let EventKind::WillExecute { database_key } = &event.kind {
                recorder.lock().unwrap().push(format!("{database_key:?}"));
            }
        });
        (
            CompilerDb::with_event_sink(build_prelude(), Arc::new(StdlibStubs::new()), sink),
            log,
        )
    }

    /// Drain the recorded query names.
    fn ran(log: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
        std::mem::take(&mut log.lock().unwrap())
    }

    fn only_site(cov: &ProjectMatchCoverage) -> &ProjectCoverageSite {
        assert_eq!(cov.sites().len(), 1, "sites: {:?}", cov.sites());
        &cov.sites()[0]
    }

    /// The variants a site's arms name, in the order the arms name them.
    fn variants_named(site: &ProjectCoverageSite) -> Vec<String> {
        site.site
            .mentions
            .iter()
            .map(|m| m.variant.clone())
            .collect()
    }

    #[test]
    fn a_local_unions_match_site_is_keyed_to_the_declaration_it_is_over() {
        let mut db = CompilerDb::with_default_stdlib();
        let file = new_file(&db, "app.glyph", LOCAL_UNION);
        db.set_project(vec![("app".to_string(), file)]);

        let cov = project_match_coverage(&db, db.project_files_input());
        let key = cov
            .decls()
            .key_of("app", "Command")
            .expect("`Command` is keyed");
        let site = only_site(&cov);

        assert_eq!(site.scrutinee_type, CoverageTypeRef::Decl(key.clone()));
        assert_eq!(site.site.module, "app");
        assert_eq!(site.site.state, CoverageState::Exhaustive);
        assert_eq!(variants_named(site), vec!["Up".to_string(), "Down".to_string()]);
        assert_eq!(cov.sites_over(&CoverageTypeRef::Decl(key)).count(), 1);

        // A mentioned variant is keyable from what the answer already carries.
        // Variants are hoisted into module scope and the declaration index
        // keys them, so a consumer gets from an arm to the declaration it
        // names through the same interner the site's key came from, rather
        // than filling a second one whose ids would mean something else.
        for variant in variants_named(site) {
            assert!(
                cov.decls().key_of("app", &variant).is_some(),
                "`{variant}` is not keyed"
            );
        }
    }

    #[test]
    fn the_per_file_value_carries_the_module_key_the_file_declares() {
        // File-local, and a string rather than an id. An id would come from a
        // project-wide interner, and interning is in module-path order, so
        // adding any file would renumber the ids and change every file's
        // answer to a question the new file has nothing to do with.
        let db = CompilerDb::with_default_stdlib();
        let file = new_file(&db, "app.glyph", LOCAL_UNION);

        let cov = match_coverage(&db, file);
        assert_eq!(cov.module(), "app");
        assert_eq!(cov.sites().len(), 1, "sites: {:?}", cov.sites());
        assert_eq!(cov.sites()[0].state(), CoverageState::Exhaustive);
        assert_eq!(
            cov.sites()[0].scrutinee_type(),
            &CoverageTypeName::Declared {
                module: "app".to_string(),
                name: "Command".to_string(),
            }
        );
    }

    #[test]
    fn adding_a_file_to_the_project_leaves_another_files_coverage_untouched() {
        // The reason the keys are minted in the fold. A per-file query that
        // reached a project-wide interner would depend on the file list, so
        // adding an unrelated file would re-execute every file's coverage and
        // change what it says.
        let (mut db, log) = recording_db();
        let app = new_file(&db, "app.glyph", LOCAL_UNION);
        db.set_project(vec![("app".to_string(), app)]);
        let before = match_coverage(&db, app);
        let _ = ran(&log);

        let other = new_file(
            &db,
            "other.glyph",
            "module other\npub fn go() -> number { return 1 }\n",
        );
        db.set_project(vec![
            ("app".to_string(), app),
            ("other".to_string(), other),
        ]);
        let after = match_coverage(&db, app);
        let events = ran(&log);

        assert_eq!(before, after);
        assert!(
            !events.iter().any(|k| k.starts_with("match_coverage")),
            "a file added elsewhere re-executed this file's coverage: {events:?}"
        );
    }

    #[test]
    fn a_repeat_project_coverage_call_executes_no_queries() {
        let (mut db, log) = recording_db();
        let file = new_file(&db, "app.glyph", LOCAL_UNION);
        db.set_project(vec![("app".to_string(), file)]);

        let first = project_match_coverage(&db, db.project_files_input());
        let cold = ran(&log);
        assert!(
            cold.iter().any(|k| k.starts_with("match_coverage")),
            "the cold call must run the per-file query: {cold:?}"
        );
        assert!(
            cold.iter().any(|k| k.starts_with("project_match_coverage")),
            "the cold call must run the fold: {cold:?}"
        );

        let second = project_match_coverage(&db, db.project_files_input());
        let warm = ran(&log);
        assert_eq!(first, second);
        assert!(
            warm.is_empty(),
            "an unchanged repeat call executed queries: {warm:?}"
        );
    }

    #[test]
    fn an_edit_that_changes_no_coverage_lets_the_fold_skip() {
        // The whole argument for a separate query, in one edit. A later
        // declaration's body grows, which shifts nothing the relation records
        // but does change the span-keyed `TypeMap`. The per-file coverage
        // query re-executes, because it depends on parse and resolve like
        // everything else and separating it never changed that. Its value
        // comes out equal, salsa backdates it, and the consumer above it does
        // not run. Hung off `Types`, that consumer would have woken here.
        let (mut db, log) = recording_db();
        let file = new_file(&db, "app.glyph", &format!("{LOCAL_UNION}{OTHER_FN_BEFORE}"));
        db.set_project(vec![("app".to_string(), file)]);
        let before_types = type_map(&db, file);
        let before = project_match_coverage(&db, db.project_files_input());
        let _ = ran(&log);

        file.set_text(&mut db)
            .to(format!("{LOCAL_UNION}{OTHER_FN_AFTER}"));
        let after = project_match_coverage(&db, db.project_files_input());
        let events = ran(&log);

        assert_eq!(
            before, after,
            "an edit that changed no coverage changed the value"
        );
        assert!(
            events.iter().any(|k| k.starts_with("match_coverage")),
            "the per-file query re-executes on any edit; this test is about what happens above it: {events:?}"
        );
        assert!(
            !events.iter().any(|k| k.starts_with("project_match_coverage")),
            "the fold must skip when coverage did not change: {events:?}"
        );
        // And the contrast that makes the skip worth having: the same edit did
        // move the type map, so a coverage set riding on it would have been
        // invalidated by a keystroke that changed no coverage.
        let after_types = type_map(&db, file);
        assert_ne!(
            before_types.type_map(),
            after_types.type_map(),
            "the fixture no longer changes the type map, so it no longer tests the contrast"
        );
    }

    #[test]
    fn adding_a_variant_changes_the_relation_and_names_the_gap() {
        let mut db = CompilerDb::with_default_stdlib();
        let file = new_file(&db, "app.glyph", LOCAL_UNION);
        db.set_project(vec![("app".to_string(), file)]);
        let before = project_match_coverage(&db, db.project_files_input());
        assert_eq!(only_site(&before).site.state, CoverageState::Exhaustive);

        file.set_text(&mut db)
            .to(LOCAL_UNION.replace("  | Down\n", "  | Down\n  | Left\n"));
        let after = project_match_coverage(&db, db.project_files_input());

        assert_ne!(before, after, "adding a variant left the relation unchanged");
        let site = only_site(&after);
        assert_eq!(site.site.state, CoverageState::Declined);
        assert_eq!(site.site.gaps.len(), 1, "gaps: {:?}", site.site.gaps);
        assert_eq!(site.site.gaps[0].missing, vec!["Left".to_string()]);
        // The same declaration throughout: adding a variant is not a rename.
        assert_eq!(
            site.scrutinee_type,
            only_site(&before).scrutinee_type,
            "the type end moved when the declaration did not"
        );
    }

    #[test]
    fn a_same_named_type_in_two_modules_gets_two_keys_and_two_site_sets() {
        // The corpus holds eleven unrelated declarations named `Command`. A
        // relation keyed by the display name files all eleven under one key
        // and answers about the wrong one.
        let mut db = CompilerDb::with_default_stdlib();
        let a = new_file(&db, "a.glyph", LOCAL_UNION.replace("module app", "module a").as_str());
        let b = new_file(
            &db,
            "b.glyph",
            &LOCAL_UNION
                .replace("module app", "module b")
                .replace("Up", "Left")
                .replace("Down", "Right"),
        );
        db.set_project(vec![("a".to_string(), a), ("b".to_string(), b)]);

        let cov = project_match_coverage(&db, db.project_files_input());
        let a_key = cov.decls().key_of("a", "Command").expect("a's `Command`");
        let b_key = cov.decls().key_of("b", "Command").expect("b's `Command`");
        assert_ne!(a_key, b_key, "one key for two declarations");
        assert_eq!(cov.sites().len(), 2, "sites: {:?}", cov.sites());

        let a_sites: Vec<_> = cov.sites_over(&CoverageTypeRef::Decl(a_key)).collect();
        assert_eq!(a_sites.len(), 1, "a's sites: {a_sites:?}");
        assert_eq!(a_sites[0].site.module, "a");
        assert_eq!(
            variants_named(a_sites[0]),
            vec!["Up".to_string(), "Down".to_string()]
        );

        let b_sites: Vec<_> = cov.sites_over(&CoverageTypeRef::Decl(b_key)).collect();
        assert_eq!(b_sites.len(), 1, "b's sites: {b_sites:?}");
        assert_eq!(b_sites[0].site.module, "b");
        assert_eq!(
            variants_named(b_sites[0]),
            vec!["Left".to_string(), "Right".to_string()]
        );
    }

    #[test]
    fn two_projects_with_a_same_named_type_each_answer_about_their_own_files() {
        // Two `ProjectFiles` inputs in one database, each with a module named
        // `shared` declaring a `Command`. Each fold answers about its own file
        // set. The two projects' keys are *not* comparable with each other:
        // each is an index into the interner its own fold minted it from,
        // which is why the answer carries that interner rather than leaving a
        // consumer to pair a key with whichever one it has to hand.
        let db = CompilerDb::with_default_stdlib();
        let one = new_file(&db, "one.glyph", &LOCAL_UNION.replace("module app", "module shared"));
        let two = new_file(
            &db,
            "two.glyph",
            &LOCAL_UNION
                .replace("module app", "module shared")
                .replace("Up", "Left")
                .replace("Down", "Right"),
        );
        let p1 = ProjectFiles::new(&db, vec![("shared".to_string(), one)]);
        let p2 = ProjectFiles::new(&db, vec![("shared".to_string(), two)]);

        let c1 = project_match_coverage(&db, p1);
        let c2 = project_match_coverage(&db, p2);

        let k1 = c1.decls().key_of("shared", "Command").expect("p1's `Command`");
        let k2 = c2.decls().key_of("shared", "Command").expect("p2's `Command`");

        let s1: Vec<_> = c1.sites_over(&CoverageTypeRef::Decl(k1)).collect();
        let s2: Vec<_> = c2.sites_over(&CoverageTypeRef::Decl(k2)).collect();
        assert_eq!(s1.len(), 1, "p1's sites: {s1:?}");
        assert_eq!(s2.len(), 1, "p2's sites: {s2:?}");
        assert_eq!(variants_named(s1[0]), vec!["Up".to_string(), "Down".to_string()]);
        assert_eq!(
            variants_named(s2[0]),
            vec!["Left".to_string(), "Right".to_string()]
        );
        assert_ne!(c1, c2, "two projects collapsed into one answer");
    }

    /// G205. `exported_const` reads a `pub const`'s annotation on the export
    /// view, so a consumer sees `Sheet` as `Ty::Imported` keyed on the
    /// declaring module. A const with no annotation has its initializer's
    /// type (G433), on the same view: `COPY = ORIGIN` reaches the consumer as
    /// the imported `Sheet`, never as a `Ty::Named` carrying this module's
    /// symbol id. The misses share the `Ty::Unknown` sentinel: a name declared
    /// as something other than a const, and a name the module does not
    /// declare.
    #[test]
    fn exported_const_reads_an_annotation_across_the_module_boundary() {
        let mut db = CompilerDb::with_default_stdlib();
        let lib = new_file(
            &db,
            "lib.glyph",
            "module lib\n\
             pub type Sheet = { rows: number, cols: number, }\n\
             pub const ORIGIN: Sheet = { rows: 0, cols: 0, }\n\
             pub const LOOSE = { rows: 0, cols: 0, }\n\
             pub const COPY = ORIGIN\n\
             pub fn make() -> Sheet {\n  return ORIGIN\n}\n",
        );
        db.project_files = Some(ProjectFiles::new(&db, vec![("lib".to_string(), lib)]));

        let origin = exported_const(&db, lib, name("ORIGIN")).ty().clone();
        assert_eq!(
            origin,
            Ty::Imported {
                module: "lib".into(),
                name: Ident::from("Sheet"),
            },
            "the annotation, on the export view"
        );
        assert_eq!(
            exported_const(&db, lib, name("LOOSE")).ty().clone(),
            Ty::Record {
                fields: ["rows", "cols"]
                    .into_iter()
                    .map(|n| glyph_typechecker::RecordField {
                        name: Ident::from(n),
                        ty: Ty::Prim(glyph_typechecker::Primitive::Number),
                        optional: false,
                    })
                    .collect(),
            },
            "an unannotated const has its initializer's type"
        );
        assert_eq!(
            exported_const(&db, lib, name("COPY")).ty().clone(),
            origin,
            "a type this module names crosses as the imported declaration"
        );
        assert_eq!(
            exported_const(&db, lib, name("make")).ty().clone(),
            Ty::Unknown,
            "a fn is not a const"
        );
        assert_eq!(
            exported_const(&db, lib, name("MISSING")).ty().clone(),
            Ty::Unknown,
            "an undeclared name"
        );
    }

    /// G512, D66. A `let` reading a sibling's unannotated `const` holds a
    /// `string`, as `tsc` widens it, through a named import and a namespace
    /// alike, so a later `mut` of another string is legal; an annotated
    /// sibling `const` keeps its union, and writing outside it is E0204.
    #[test]
    fn a_let_over_an_imported_unannotated_const_holds_a_string() {
        let mut db = CompilerDb::with_default_stdlib();
        let lib = new_file(
            &db,
            "lib.glyph",
            "module lib\n\
             pub type Mode = \"read\" | \"write\"\n\
             pub const DIR = \"out\"\n\
             pub const MODE: Mode = \"read\"\n",
        );
        let main = new_file(
            &db,
            "main.glyph",
            "module main\n\
             import lib { DIR, MODE }\n\
             import lib as l\n\
             pub fn f() -> number {\n\
             \x20 let a = DIR\n\
             \x20 mut a = \"elsewhere\"\n\
             \x20 let b = l.DIR\n\
             \x20 mut b = \"elsewhere\"\n\
             \x20 let m = MODE\n\
             \x20 mut m = \"exec\"\n\
             \x20 return 0\n\
             }\n",
        );
        db.project_files = Some(ProjectFiles::new(
            &db,
            vec![("lib".to_string(), lib), ("main".to_string(), main)],
        ));
        let mismatches: Vec<(String, String)> = type_map(&db, main)
            .errors()
            .iter()
            .filter_map(|e| match e {
                TypeError::TypeMismatch { expected, found, .. } => Some((expected.clone(), found.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(mismatches.len(), 1, "{mismatches:?}");
        assert_eq!(mismatches[0].1, "\"exec\"", "{mismatches:?}");
    }

    #[test]
    fn a_prelude_union_is_keyed_by_the_stdlib_module_that_declares_it() {
        // `Result` is declared by `std/result`: the resolver registers it
        // there, the emitter writes that import for a program that never wrote
        // one, and `import std/result { Result }` resolves to it. So the site
        // keys under that identity rather than under a bare name (G231). It is
        // still not a `DeclKey`, because no module of this project declares it.
        let mut db = CompilerDb::with_default_stdlib();
        let file = new_file(
            &db,
            "app.glyph",
            r#"module app
pub fn f(r: Result<number, string>) -> number {
  return match r {
    Ok(n) => n,
    Err(_e) => 0,
  }
}
"#,
        );
        db.set_project(vec![("app".to_string(), file)]);

        let cov = project_match_coverage(&db, db.project_files_input());
        let site = only_site(&cov);
        assert_eq!(
            site.scrutinee_type,
            CoverageTypeRef::Builtin {
                module: "std/result".to_string(),
                declared: "Result".to_string(),
                name: "Result".to_string(),
            }
        );
        assert_eq!(site.site.state, CoverageState::Exhaustive);
        assert_eq!(variants_named(site), vec!["Ok".to_string(), "Err".to_string()]);
    }

    #[test]
    fn a_site_whose_type_the_project_does_not_key_is_named_not_dropped() {
        // Both the CLI and the language server derive a file's module path
        // from where the file sits, so a file whose own `module` line says
        // something else declares its types under a key the project has never
        // heard of. The site is real and the relation cannot key it; reporting
        // it absent would assert no relation exists, which is the one thing
        // absence is not allowed to mean here.
        let mut db = CompilerDb::with_default_stdlib();
        let file = new_file(&db, "models.glyph", &LOCAL_UNION.replace("module app", "module app/models"));
        db.set_project(vec![("models".to_string(), file)]);

        let cov = project_match_coverage(&db, db.project_files_input());
        let site = only_site(&cov);
        assert_eq!(
            site.scrutinee_type,
            CoverageTypeRef::Unkeyed {
                module: "app/models".to_string(),
                name: "Command".to_string(),
            }
        );
        // Still a whole site: the state and the arms are what the checker
        // concluded, and only the type end is missing.
        assert_eq!(site.site.state, CoverageState::Exhaustive);
        assert_eq!(variants_named(site), vec!["Up".to_string(), "Down".to_string()]);
    }

    // ========================================================================
    // TIMING INSTRUMENT, committed on purpose and `#[ignore]`d so CI never runs it.
    // It exists because re-measuring a keystroke once took an excavation (0.1.115).
    // ========================================================================

    fn minilang_source() -> String {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../examples/apps/minilang/main.glyph");
        std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {p:?}: {e}"))
    }

    /// Insert `n` spaces at the end of a line roughly in the middle of the
    /// file, inside a function body. Shifts every span after it.
    fn keystroke(text: &str, n: usize) -> String {
        let lines: Vec<&str> = text.lines().collect();
        // find an indented, non-empty line near the middle
        let mid = lines.len() / 2;
        let idx = lines
            .iter()
            .enumerate()
            .skip(mid)
            .find(|(_, l)| l.starts_with("  ") && !l.trim().is_empty())
            .map(|(i, _)| i)
            .unwrap_or(mid);
        let mut out = String::with_capacity(text.len() + n + 8);
        for (i, l) in lines.iter().enumerate() {
            out.push_str(l);
            if i == idx {
                for _ in 0..n {
                    out.push(' ');
                }
            }
            out.push('\n');
        }
        out
    }

    #[test]
    #[ignore]
    fn timing_instrument_minilang() {
        use std::time::Instant;
        let text = minilang_source();
        let mut db = CompilerDb::with_default_stdlib();
        let file = new_file(&db, "main.glyph", &text);

        // --- raw pipeline, no database ---
        let module = glyph_parser::parse(&text).expect("parses");
        let n_decls = module.items.len();
        let t = Instant::now();
        let syms = glyph_resolver::collect_module_symbols(&module).expect("symbols");
        let resolved = glyph_resolver::resolve_module(&module, syms.clone(), db.prelude());
        let raw_resolve = t.elapsed();
        let rm = resolved.0;
        let n_res = rm.resolutions.len();
        let n_syms = rm.symbols.table.len();

        let mut raw_assign = std::time::Duration::ZERO;
        for _ in 0..10 {
            let m2 = glyph_parser::parse(&text).expect("parses");
            let s2 = glyph_resolver::collect_module_symbols(&m2).expect("symbols");
            let r2 = glyph_resolver::resolve_module(&m2, s2, db.prelude()).0;
            let t = Instant::now();
            let out = glyph_typechecker::assign_types(&m2, &r2, db.prelude());
            raw_assign += t.elapsed();
            std::hint::black_box(&out);
        }
        let raw_assign = raw_assign / 10;

        let mut raw_parse = std::time::Duration::ZERO;
        for _ in 0..10 {
            let t = Instant::now();
            let m = glyph_parser::parse(&text).expect("parses");
            raw_parse += t.elapsed();
            std::hint::black_box(&m);
        }
        let raw_parse = raw_parse / 10;

        // --- warm the database ---
        let _ = type_map(&db, file);
        db.drain_events();

        // --- keystrokes ---
        const N: usize = 15;
        let mut total = std::time::Duration::ZERO;
        let mut per = Vec::new();
        for i in 1..=N {
            let edited = keystroke(&text, i);
            db.set_file_text(file, edited);
            let t = Instant::now();
            let tm = type_map(&db, file);
            let d = t.elapsed();
            std::hint::black_box(&tm);
            db.drain_events();
            per.push(d);
            total += d;
        }
        per.sort();
        let median = per[N / 2];

        // --- the same keystrokes, but only through parse + resolve ---
        let mut db2 = CompilerDb::with_default_stdlib();
        let file2 = new_file(&db2, "main.glyph", &text);
        let _ = resolve(&db2, file2);
        db2.drain_events();
        let mut per2 = Vec::new();
        for i in 1..=N {
            let edited = keystroke(&text, i);
            db2.set_file_text(file2, edited);
            let t = Instant::now();
            let r = resolve(&db2, file2);
            let d = t.elapsed();
            std::hint::black_box(&r);
            db2.drain_events();
            per2.push(d);
        }
        per2.sort();

        // --- attribution: per-declaration layer ---
        let mut db3 = CompilerDb::with_default_stdlib();
        let file3 = new_file(&db3, "main.glyph", &text);
        let names: Vec<Ident> = {
            let m = parse_module(&db3, file3);
            m.module().unwrap().items.iter().filter_map(decl_name).cloned().collect()
        };
        let _ = type_map(&db3, file3);
        db3.drain_events();
        let (mut t_parse, mut t_declast, mut t_resolve, mut t_rdecl, mut t_declty, mut t_rest) =
            (std::time::Duration::ZERO, std::time::Duration::ZERO, std::time::Duration::ZERO,
             std::time::Duration::ZERO, std::time::Duration::ZERO, std::time::Duration::ZERO);
        for i in 1..=N {
            let edited = keystroke(&text, i);
            db3.set_file_text(file3, edited);
            let t = Instant::now();
            std::hint::black_box(parse_module(&db3, file3));
            t_parse += t.elapsed();
            let t = Instant::now();
            for n in &names { std::hint::black_box(decl_ast(&db3, file3, Ident::clone(n))); }
            t_declast += t.elapsed();
            let t = Instant::now();
            std::hint::black_box(resolve(&db3, file3));
            t_resolve += t.elapsed();
            let t = Instant::now();
            for n in &names { std::hint::black_box(resolved_decl(&db3, file3, Ident::clone(n))); }
            t_rdecl += t.elapsed();
            let t = Instant::now();
            for n in &names { std::hint::black_box(decl_ty(&db3, file3, Ident::clone(n))); }
            t_declty += t.elapsed();
            let t = Instant::now();
            std::hint::black_box(type_map(&db3, file3));
            t_rest += t.elapsed();
            db3.drain_events();
        }
        let k = N as u32;

        eprintln!("=== minilang: {} lines, {n_decls} decls, {n_res} resolutions, {n_syms} symbols ===", text.lines().count());
        eprintln!("raw parse                 {:>8.2?}", raw_parse);
        eprintln!("raw resolve (1 sample)    {:>8.2?}", raw_resolve);
        eprintln!("raw assign_types          {:>8.2?}", raw_assign);
        eprintln!("db resolve   / keystroke  {:>8.2?} (median of {N})", per2[N / 2]);
        eprintln!("db type_map  / keystroke  {:>8.2?} (median of {N})", median);
        eprintln!("  mean {:>8.2?}  min {:>8.2?}  max {:>8.2?}", total / N as u32, per[0], per[N - 1]);
        eprintln!("--- attribution, per keystroke, in dependency order ---");
        eprintln!("  parse_module            {:>8.2?}", t_parse / k);
        eprintln!("  decl_ast   x{n_decls:<3}       {:>8.2?}", t_declast / k);
        eprintln!("  resolve                 {:>8.2?}", t_resolve / k);
        eprintln!("  resolved_decl x{n_decls:<3}    {:>8.2?}", t_rdecl / k);
        eprintln!("  decl_ty    x{n_decls:<3}       {:>8.2?}", t_declty / k);
        eprintln!("  type_map (remainder)    {:>8.2?}", t_rest / k);

    }

}
