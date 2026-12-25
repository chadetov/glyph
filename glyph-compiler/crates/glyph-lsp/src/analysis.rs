//! Pure analysis used by the language server: run the compiler front end over
//! one document and collect diagnostics, plus a byte-offset → line/character
//! index for mapping spans to LSP positions.
//!
//! There are two ways in. `analyze`/`analyze_full` run the front end over a
//! bare `&str`, for a caller that has no database (the `applyEdit` gate, which
//! asks about text no buffer holds yet). `analysis_in` reads the same stages
//! out of the incremental model, which is what the language server's position
//! queries do.
//!
//! The diagnostics the server publishes do not come from here. They are
//! `glyph check`'s list for the file, assembled by
//! `diagnostic::project_file_diagnostics`, the function the `glyph_diagnostics`
//! tool calls, so the editor also shows the emitter's refusals (G295).
//!
//! This module holds no `tower-lsp` types, so it is unit-testable without an LSP
//! runtime. The server (`lib.rs`) converts `GlyphDiagnostic` to the protocol
//! type using `LineIndex`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use glyph_ast::{
    Block, Decl, Expr, ImportKind, InterfaceMember, JsxAttr, JsxChild, JsxElement, Module, Param,
    Span, TypeExpr,
};
use glyph_db::{Db, ParsedModule, Resolved, SourceFile, Types};
use glyph_resolver::{
    build_prelude, collect_module_symbols, resolve_module, ModuleGraph, Prelude,
    QualifiedTypeRef, ResolvedModule, ResolvedRef, StdlibStubs, SymbolId, SymbolKind,
};
#[cfg(test)]
use glyph_resolver::{module_lints, verify_imports};
use glyph_typechecker::{
    assign_types, display_ty, imported_decl_chain_end, DeclTyResolver, Lowerer, RecordField, Ty,
    TypeMap, UnionVariant as TyUnionVariant,
};
#[cfg(test)]
use glyph_typechecker::DiagnosticDecl;

/// One diagnostic in source-byte coordinates, independent of the LSP protocol.
#[cfg(test)]
pub struct GlyphDiagnostic {
    /// Byte offsets into the source `[start, end)`.
    pub start: u32,
    pub end: u32,
    /// The human-readable message (the error's `Display`), with its `help`
    /// appended on a second line when present (the Elm-quality bar).
    pub message: String,
    /// The stable diagnostic code (e.g. `E0204`).
    pub code: String,
    /// The bare name of the top-level declaration this diagnostic belongs to,
    /// when one is known: the name the checker put on the error if it had the
    /// declaration in hand (`TypeError::decl_name`), otherwise the declaration
    /// whose span contains the diagnostic (see `enclosing_decl_name`). `None`
    /// for a diagnostic with no declaration to name: a parse failure (no AST
    /// exists yet), or a span on the `module` line or an import. Carried
    /// unqualified: the module half is counted from a root only the caller
    /// knows.
    ///
    /// Unread since 0.1.121, when `glyph_diagnostics` moved onto the project
    /// database and the `crate::diagnostic::Diagnostic` the CLI serializes.
    /// Since 0.1.131 the published diagnostics are that type too, and this one
    /// is read only by the `glyph/applyEdit` gate, which puts a code, a range
    /// and a message on the wire. Kept because it is the same
    /// fact `entity` carries on the other surface and the protocol has a
    /// `data` field to put it in; the attribute is what says nothing reads it
    /// yet.
    #[allow(dead_code)]
    pub decl_name: Option<String>,
    /// The union this diagnostic is about, when it is about one: the
    /// exhaustiveness errors, which name a union and a set of its variants in
    /// their message and nowhere else, so an agent repairing the match had to
    /// regex the sentence to make its next query (G195).
    ///
    /// Carried unqualified for the same reason `decl_name` is: a union
    /// declared in this file has no module half here, because the module half
    /// is counted from a root only the caller knows. The caller supplies it to
    /// `DiagnosticDecl::declaration`, which assembles the `module::name`
    /// form.
    ///
    /// Unread, for the reason on `decl_name`: `tool_diagnostics` was the
    /// reader these were added for, and it answers from
    /// `crate::diagnostic::Diagnostic` since 0.1.121 rather than from this
    /// type.
    #[allow(dead_code)]
    pub union: Option<DiagnosticDecl>,
    /// The variants the match leaves unmentioned, in declaration order and
    /// unquoted. `None`, never an empty list, on a diagnostic that reports no
    /// such set.
    #[allow(dead_code)]
    pub missing_variants: Option<Vec<String>>,
}

/// Run the compiler front end (parse → resolve → typecheck) over `text` and
/// collect every diagnostic. Import verification uses the stdlib stub graph, so
/// `std/*` import mistakes are caught; sibling/external imports are permissively
/// skipped (a single open file has no project graph). A parse failure short-
/// circuits — downstream phases cannot run without an AST.
///
/// This is the text path: it runs the whole front end on every call, which is
/// what a caller holding a bare `&str` and no database has to do. Only tests
/// call it since 0.1.132, when `glyph/applyEdit`, its last caller, moved to
/// the project's list (G306). It stops
/// after the checker, so it does not see the emitter's refusals (E0302 to
/// E0305); the language server publishes `project_file_diagnostics` instead.
#[cfg(test)]
pub fn analyze(text: &str) -> Vec<GlyphDiagnostic> {
    let module = match glyph_parser::parse(text) {
        Ok(m) => m,
        Err(e) => return vec![parse_diag(&e)],
    };

    let symbols = match collect_module_symbols(&module) {
        Ok(s) => s,
        Err(errors) => {
            // Symbol collection failed (e.g. a duplicate declaration or a D15
            // barrel file); report those and stop — later phases need the table.
            return errors.iter().map(|e| resolve_diag(e, &module)).collect();
        }
    };

    let stdlib = StdlibStubs::new();
    let prelude = build_prelude();
    let (resolved, resolve_errors) = resolve_module(&module, symbols, &prelude);
    let (_types, type_errors) = assign_types(&module, &resolved, &prelude);
    diagnostics_of(
        &module,
        &resolved,
        &resolve_errors,
        &type_errors,
        &stdlib,
    )
}

/// Assemble the diagnostic list for a file whose front end has already run.
///
/// The order is the order the editor shows: import verification, then
/// resolution, then types, and the warning-tier lints only when nothing else
/// fired.
#[cfg(test)]
fn diagnostics_of(
    module: &Module,
    resolved: &ResolvedModule,
    resolve_errors: &[glyph_resolver::ResolveError],
    type_errors: &[glyph_typechecker::TypeError],
    stdlib: &StdlibStubs,
) -> Vec<GlyphDiagnostic> {
    let mut out = Vec::new();
    for e in verify_imports(module, stdlib) {
        out.push(resolve_diag(&e, module));
    }
    for e in resolve_errors {
        out.push(resolve_diag(e, module));
    }
    for e in type_errors {
        out.push(type_diag(e, module));
    }

    // The warning-tier lints (unused import E0106, unused let E0107, unreachable
    // E0108) — the same ones `glyph build` surfaces — so the editor shows them
    // too, and the unused-import quick-fix has something to act on. They run only
    // on an otherwise error-free module, so they never mask a real error.
    if out.is_empty() {
        for e in module_lints(module, resolved) {
            out.push(resolve_diag(&e, module));
        }
    }
    out
}

/// A parse failure as a diagnostic. No `decl_name`: a file that failed to parse
/// has no AST to look an enclosing declaration up in.
#[cfg(test)]
fn parse_diag(e: &glyph_parser::ParseError) -> GlyphDiagnostic {
    GlyphDiagnostic {
        start: e.span().start,
        end: e.span().end,
        message: with_help(format!("{e}"), e.help().as_deref()),
        code: e.code().to_string(),
        decl_name: None,
        union: None,
        missing_variants: None,
    }
}

/// A type error as a diagnostic.
#[cfg(test)]
fn type_diag(e: &glyph_typechecker::TypeError, module: &Module) -> GlyphDiagnostic {
    GlyphDiagnostic {
        start: e.span().start,
        end: e.span().end,
        message: with_help(format!("{e}"), e.help().as_deref()),
        code: e.code().to_string(),
        // An error the checker raised while holding a declaration names it
        // itself; an annotation's span sits before the keyword the
        // declaration's span starts at, so the walk cannot find it.
        decl_name: e
            .decl_name()
            .map(str::to_string)
            .or_else(|| enclosing_decl_name(module, e.span().start)),
        // The other entity the error concerns. An exhaustiveness error names a
        // union and a set of its variants; every other error names neither, and
        // answers nothing rather than guessing.
        union: e.union().cloned(),
        missing_variants: e.missing_variants().map(<[String]>::to_vec),
    }
}

/// A fully analyzed document: the parse, the resolution and the type side
/// tables. Hover and go-to-definition query these by source offset.
///
/// The three fields are the compiler's own result wrappers, each one an `Arc`
/// over what a stage produced, so an `Analysis` is three refcount bumps
/// whether it came from the database or from a bare string. Neither table
/// borrows the AST — spans are plain byte offsets.
///
/// **Invariant**: an `Analysis` exists only for a document that parsed *and*
/// resolved. Both constructors return `None` otherwise, which is what the
/// `expect`s in the accessors below rest on.
pub struct Analysis {
    parsed: ParsedModule,
    resolved: Resolved,
    types: Types,
    /// The prelude the resolution above was produced against. Held because
    /// hover lowers a written annotation, and a `Lowerer` needs the same
    /// prelude the resolver used: a `ResolvedRef::Prelude` id indexes into it.
    prelude: Arc<Prelude>,
}

/// Why the accessors below cannot fail. See the invariant on [`Analysis`].
const ANALYSIS_INVARIANT: &str = "an Analysis is only built for a document that parsed and resolved";

/// Parse, resolve, and typecheck `text`, returning the analysis for
/// position-based queries. `None` if the document does not parse or its
/// symbols do not collect.
///
/// The text path, for a caller with no database. The language server calls
/// [`analysis_in`].
pub fn analyze_full(text: &str) -> Option<Analysis> {
    let module = glyph_parser::parse(text).ok()?;
    let symbols = collect_module_symbols(&module).ok()?;
    let prelude = Arc::new(build_prelude());
    let (resolved, resolve_errors) = resolve_module(&module, symbols, &prelude);
    let (types, type_errors) = assign_types(&module, &resolved, &prelude);
    Some(Analysis {
        parsed: ParsedModule::ok(module),
        resolved: Resolved::new(resolved, resolve_errors),
        types: Types::new(types, type_errors),
        prelude,
    })
}

/// The same analysis as [`analyze_full`], read out of the incremental model:
/// each stage is a salsa query keyed on `file`, so a second query over an
/// unchanged buffer costs a memo read rather than a second front end.
pub fn analysis_in(db: &dyn Db, file: SourceFile) -> Option<Analysis> {
    let parsed = glyph_db::parse_module(db, file);
    parsed.module()?;
    let resolved = glyph_db::resolve(db, file);
    resolved.resolved()?;
    let types = glyph_db::type_map(db, file);
    Some(Analysis {
        parsed,
        resolved,
        types,
        prelude: Arc::new(db.prelude().clone()),
    })
}

/// The hover text at `offset` in `file`, read inside the project `db` holds.
///
/// One implementation, two surfaces. `glyph query hover` and the editor's
/// `textDocument/hover` used to reach the front end by different routes, and a
/// position that answered from the command line answered `null` in an editor
/// (G235). They call this instead, so the string is the same string or neither
/// has one, which is what G219 asks of a pair of surfaces over one compiler.
///
/// What the project buys is the reading a single file cannot do: an imported
/// function at its call site, a field read off an imported record, the binding
/// in an `import m { N }` list. Those go through the cross-module queries the
/// checker itself runs, so the answer is the declaring module's own lowered
/// declaration. A database with no project registered answers exactly what the
/// single-file path always answered.
///
/// `None` for a file that does not parse or resolve, and for a position that
/// names nothing.
pub fn hover_in(db: &dyn Db, file: SourceFile, offset: usize) -> Option<String> {
    let parsed = glyph_db::parse_module(db, file);
    let resolved = glyph_db::resolve(db, file);
    let (module, resolution) = (parsed.module()?, resolved.resolved()?);
    let decls = glyph_db::SalsaDeclTy::new(db, file);
    let types = glyph_db::type_map(db, file);
    hover_at_with_imports(
        module,
        resolution,
        db.prelude(),
        types.type_map(),
        &decls,
        file.source_text(db),
        offset,
    )
}

/// What kind of thing a completion item names — maps to an editor icon.
pub enum CompletionTag {
    Keyword,
    Function,
    Type,
    Variant,
    Value,
}

pub struct Completion {
    pub label: String,
    pub tag: CompletionTag,
}

/// The kind of a document-outline / workspace symbol — maps to an editor icon.
#[derive(Clone, Copy)]
pub enum OutlineKind {
    Function,
    Type,
    Constant,
    Variant,
}

/// One node in the document outline. `span` is the declaration's byte range
/// (used for both the symbol range and its selection range).
pub struct OutlineSymbol {
    pub name: String,
    pub kind: OutlineKind,
    pub span: (u32, u32),
    pub children: Vec<OutlineSymbol>,
}

/// Where a go-to-definition target lives.
pub enum Definition {
    /// In the current file, at byte range `[start, end)`.
    Here(u32, u32),
    /// In another module — the server resolves `module_path` to a file and
    /// finds the declaration named `name`.
    InModule { module_path: String, name: String },
}

/// Find a top-level declaration (or union variant) named `name` in an outline,
/// returning its byte span. Used to locate a cross-module definition target.
pub fn find_symbol_span(outline: &[OutlineSymbol], name: &str) -> Option<(u32, u32)> {
    for sym in outline {
        if sym.name == name {
            return Some(sym.span);
        }
        if let Some(span) = find_symbol_span(&sym.children, name) {
            return Some(span);
        }
    }
    None
}

/// The symbol under the cursor, classified for cross-file operations.
#[derive(Debug, PartialEq, Eq)]
pub enum SymbolTarget {
    /// A file-private binding (a `let`, parameter, `match`/`for`/lambda binding).
    /// It cannot be referenced from another file.
    Local,
    /// A module-level symbol identified globally by `(module path, name)` — where
    /// it is declared, so every file's references agree on one identity.
    Global { module: String, name: String },
}

/// Validate a proposed rename target name: a legal Glyph identifier that is not a
/// reserved keyword. Shared by the local and workspace rename paths.
pub fn validate_rename_name(new_name: &str) -> Result<(), RenameError> {
    if !is_valid_ident(new_name) {
        return Err(RenameError::InvalidIdentifier);
    }
    if KEYWORDS.contains(&new_name) {
        return Err(RenameError::ReservedKeyword);
    }
    Ok(())
}

/// Join module-path segments into the `a/b` form used in imports and file paths.
fn join_segments(segments: &[glyph_ast::Ident]) -> String {
    segments
        .iter()
        .map(|s| s.as_ref())
        .collect::<Vec<_>>()
        .join("/")
}

/// Every namespace-qualified read of `(sym_module, name)` in this file, as the
/// span of the *name* half of each `ns.name` path.
///
/// The resolver already collects these: `qualified_type_refs` holds every
/// `ns.name` reached through `import ns` or `import ns as n`, in value and in
/// type position, and it is the list the export check runs on, which is what
/// makes `import render` + `render.secret` report the same E0105 the named
/// spelling reports. Reading references off the same list is what keeps the two
/// spellings from drifting apart again (G186).
///
/// The span recorded is the whole path, and what comes back is the last
/// segment. Both producers end the path span at the end of its final
/// identifier (`Expr::Member` is built as `object.start..field_span.end`, and a
/// `TypeExpr::Path` walks `end` forward to its last segment), so the name sits
/// at the tail and is read there rather than searched for: searching would
/// point `label.label` at the namespace. The narrow span is also what workspace
/// rename writes over, and a site reported as the whole `render.label` would
/// take the namespace with it.
fn qualified_occurrences_in(
    resolved: &ResolvedModule,
    sym_module: &str,
    name: &str,
    text: &str,
) -> Vec<(u32, u32)> {
    resolved
        .qualified_type_refs
        .iter()
        .filter(|q| q.name.as_ref() == name && join_segments(&q.module.segments) == sym_module)
        .filter_map(|q| qualified_name_span(q, text))
        .collect()
}

/// The span of the name half of one recorded `ns.name` path. See
/// `qualified_occurrences_in` for why it is read off the tail of the path span
/// rather than searched for.
fn qualified_name_span(q: &QualifiedTypeRef, text: &str) -> Option<(u32, u32)> {
    let end = q.span.end as usize;
    let start = end.checked_sub(q.name.as_ref().len())?;
    if start < q.span.start as usize || text.get(start..end)? != q.name.as_ref() {
        return None;
    }
    let leads_a_longer_word = text[..start].chars().next_back().is_some_and(is_ident_char);
    (!leads_a_longer_word).then_some((start as u32, end as u32))
}

/// The recorded `ns.name` whose name half covers `offset`, or `None`.
///
/// The one reading of "the cursor is on a namespace member" that definition,
/// hover and the symbol target all share, so they cannot disagree about which
/// positions are members.
fn qualified_ref_at<'a>(
    resolved: &'a ResolvedModule,
    text: &str,
    offset: usize,
) -> Option<&'a QualifiedTypeRef> {
    resolved
        .qualified_type_refs
        .iter()
        .find(|q| covers(qualified_name_span(q, text), offset))
}

/// Who declares the name one segment of a constructor pattern reads.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SegmentOwner {
    /// Another module, as an `import` spells its path.
    Module(String),
    /// The module the pattern is written in.
    Here,
}

/// One segment of a constructor pattern that names a module-level symbol: a
/// variant (`Done` in `q.Done(d)`), or the union a variant is read out of
/// (`St` in `St.Done(d)` and `q.St.Open`). A namespace segment (`q`) names a
/// module, not a symbol in it, and is not one.
#[derive(Debug, Clone)]
struct PatternSegment {
    /// The name as the owning module declares it.
    name: String,
    owner: SegmentOwner,
    /// The segment's own token, or `None` when the text of the path did not
    /// scan. Such a site is reported as not indexed and never dropped.
    span: Option<(u32, u32)>,
    /// The whole pattern, arguments included.
    path_span: (u32, u32),
}

/// The token span of each segment of a constructor path that starts at
/// `start`, read off the source: an identifier, then `.` and an identifier for
/// each further segment, with whitespace and `//` comment runs allowed around
/// each dot. `None` when the text is anything else, so a caller can name the
/// site it could not read instead of guessing at a range.
fn scan_path_segments(text: &str, start: u32, segments: &[glyph_ast::Ident]) -> Option<Vec<(u32, u32)>> {
    let bytes = text.as_bytes();
    let skip_trivia = |mut i: usize| -> usize {
        loop {
            match bytes.get(i) {
                Some(b' ' | b'\t' | b'\r' | b'\n') => i += 1,
                Some(b'/') if bytes.get(i + 1) == Some(&b'/') => {
                    while bytes.get(i).is_some_and(|b| *b != b'\n') {
                        i += 1;
                    }
                }
                _ => return i,
            }
        }
    };
    let mut i = start as usize;
    if text[..i.min(text.len())].chars().next_back().is_some_and(is_ident_char) {
        return None;
    }
    let mut out = Vec::with_capacity(segments.len());
    for (k, seg) in segments.iter().enumerate() {
        if k > 0 {
            i = skip_trivia(i);
            if bytes.get(i) != Some(&b'.') {
                return None;
            }
            i = skip_trivia(i + 1);
        }
        let name = seg.as_ref();
        if text.get(i..i + name.len())? != name {
            return None;
        }
        let end = i + name.len();
        if text[end..].chars().next().is_some_and(is_ident_char) {
            return None;
        }
        out.push((i as u32, end as u32));
        i = end;
    }
    Some(out)
}

/// Every segment of every constructor pattern in this file that names a
/// module-level symbol, each at its own token (G809).
///
/// The identity of a segment follows the head of the path, which the resolver
/// bound:
/// - `Done(d)`: the head is the variant itself, as the resolution table has it;
/// - `q.Done(d)` and `q.St.Open`, with `q` a namespace or aliased import: every
///   later segment is read out of the module `q` was imported from;
/// - `St.Done(d)`, with `St` a named import or a local type: `St` is that
///   symbol, and `Done` is read out of the module that declares `St`.
///
/// A head bound to a local binding or a prelude name has no `module::name`
/// identity, so its path yields nothing; neither does a path longer than the
/// shapes above, which the checker refuses.
///
/// A stdlib module's variants are not module-level names: `fs.ErrorKind`
/// is exported and `NotFound` in `fs.ErrorKind.NotFound` is not. A segment
/// read out of a `std/` module is kept only when that module exports the
/// name, so no identity is minted that nothing declares.
fn pattern_segments(resolved: &ResolvedModule, text: &str) -> Vec<PatternSegment> {
    let mut out = Vec::new();
    let mut stdlib: Option<StdlibStubs> = None;
    let mut declared = |path: &glyph_ast::ModulePath, name: &str| -> bool {
        if path.segments.first().map(|s| s.as_ref()) != Some("std") {
            return true;
        }
        stdlib
            .get_or_insert_with(StdlibStubs::new)
            .exports_of(path)
            .is_some_and(|e| e.contains(name))
    };
    for p in &resolved.pattern_paths {
        let Some(ResolvedRef::Module(id)) = resolved.resolutions.get(p.span) else {
            continue;
        };
        let Some(sym) = resolved.symbols.table.get(id) else {
            continue;
        };
        let spans = scan_path_segments(text, p.span.start, &p.segments);
        let path_span = (p.span.start, p.span.end);
        let mut push = |k: usize, name: String, owner: SegmentOwner| {
            out.push(PatternSegment {
                name,
                owner,
                span: spans.as_ref().map(|v| v[k]),
                path_span,
            });
        };
        let segs = &p.segments;
        match &sym.kind {
            SymbolKind::ImportNamespace { path } | SymbolKind::ImportAlias { path, .. } => {
                let module = join_segments(&path.segments);
                if (2..=3).contains(&segs.len()) {
                    for (k, seg) in segs.iter().enumerate().skip(1) {
                        if declared(path, seg.as_ref()) {
                            push(k, seg.to_string(), SegmentOwner::Module(module.clone()));
                        }
                    }
                }
            }
            SymbolKind::Prelude { .. } => {}
            SymbolKind::ImportNamed { path, original } => {
                let owner = SegmentOwner::Module(join_segments(&path.segments));
                if segs.len() <= 2 {
                    push(0, original.to_string(), owner.clone());
                }
                if segs.len() == 2 && declared(path, segs[1].as_ref()) {
                    push(1, segs[1].to_string(), owner);
                }
            }
            _ => match segs.len() {
                1 => push(0, sym.name.to_string(), SegmentOwner::Here),
                2 => {
                    push(0, sym.name.to_string(), SegmentOwner::Here);
                    push(1, segs[1].to_string(), SegmentOwner::Here);
                }
                _ => {}
            },
        }
    }
    out
}

impl PatternSegment {
    /// The `(module, name)` identity of the segment, from inside `this_module`.
    fn global(&self, this_module: &str) -> (String, String) {
        let module = match &self.owner {
            SegmentOwner::Module(m) => m.clone(),
            SegmentOwner::Here => this_module.to_string(),
        };
        (module, self.name.clone())
    }
}

/// The constructor-pattern segment whose token covers `offset`, or `None`.
fn pattern_segment_at(resolved: &ResolvedModule, text: &str, offset: usize) -> Option<PatternSegment> {
    pattern_segments(resolved, text)
        .into_iter()
        .find(|seg| covers(seg.span, offset))
}

/// The constructor patterns in this file that name `(sym_module, name)` and
/// whose text did not scan, as the whole pattern's span. A references or
/// impact answer lists each as not indexed, and a rename refuses, because the
/// token to report or rewrite could not be located.
pub fn unscanned_pattern_sites(
    resolved: &ResolvedModule,
    this_module: &str,
    sym_module: &str,
    name: &str,
    text: &str,
) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = pattern_segments(resolved, text)
        .into_iter()
        .filter(|seg| seg.span.is_none())
        .filter(|seg| {
            let (m, n) = seg.global(this_module);
            m == sym_module && n == name
        })
        .map(|seg| seg.path_span)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Why a rename request was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum RenameError {
    /// The new name is not a legal Glyph identifier.
    InvalidIdentifier,
    /// The new name is a reserved keyword.
    ReservedKeyword,
    /// The cursor is not on a renameable binding.
    NoBinding,
    /// The cursor is on a module-level declaration; a safe rename needs the
    /// cross-file workspace index (not yet built), since the declaration may be
    /// referenced from other modules.
    ModuleLevelUnsupported,
    /// A constructor pattern names the symbol and its path text did not scan,
    /// so the token to rewrite could not be located (G809). Renaming the
    /// rest would leave that site naming the old name.
    UnreadPatternSite,
}

/// A top-level declaration's name and whole-declaration span `(start, end)`, or
/// `None` for an `import` (nothing to rename or reference by name).
fn top_decl_name_and_span(decl: &Decl) -> Option<(&str, (u32, u32))> {
    match decl {
        Decl::Fn(f) => Some((f.name.as_ref(), (f.span.start, f.span.end))),
        Decl::Component(c) => Some((c.name.as_ref(), (c.span.start, c.span.end))),
        Decl::Const(c) => Some((c.name.as_ref(), (c.span.start, c.span.end))),
        Decl::Type(t) => Some((t.name.as_ref(), (t.span.start, t.span.end))),
        Decl::Interface(i) => Some((i.name.as_ref(), (i.span.start, i.span.end))),
        Decl::Import(_) => None,
    }
}

/// The span of the first whole-word occurrence of `name` in `text[start..end]`,
/// as absolute byte offsets. "Whole word" means neither neighbour is an
/// identifier character, so searching a `fn foo` declaration for `foo` skips a
/// coincidental substring in the keyword or a longer identifier.
fn whole_word_span(text: &str, start: u32, end: u32, name: &str) -> Option<(u32, u32)> {
    let s = start as usize;
    let e = (end as usize).min(text.len());
    let hay = text.get(s..e)?;
    let bytes = hay.as_bytes();
    let mut from = 0;
    while let Some(rel) = hay.get(from..).and_then(|h| h.find(name)) {
        let at = from + rel;
        let after = at + name.len();
        let before_ok = at == 0 || !is_ident_char(bytes[at - 1] as char);
        let after_ok = after >= hay.len() || !is_ident_char(bytes[after] as char);
        if before_ok && after_ok {
            return Some(((s + at) as u32, (s + after) as u32));
        }
        from = at + 1;
    }
    None
}

/// The name span of a local binding whose def-site starts at `def_start`. The
/// resolver records a local's def-site as the binding statement start (the
/// `let`/`for` keyword, or a parameter), so the name is the first whole word
/// at/after it — the binding always names itself before any use.
fn local_name_span(text: &str, def_start: u32, name: &str) -> Option<(u32, u32)> {
    whole_word_span(text, def_start, text.len() as u32, name)
}

/// True when `c` may appear inside a Glyph identifier.
fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// True when `s` is a syntactically legal Glyph identifier (leading letter or
/// `_`, then letters/digits/`_`). Keyword-ness is checked separately.
fn is_valid_ident(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(is_ident_char)
}

/// Glyph keywords offered in completion.
const KEYWORDS: &[&str] = &[
    "module", "import", "fn", "type", "component", "const", "let", "mut", "match", "return",
    "loop", "for", "in", "break", "continue", "async", "await", "owned", "resource", "is",
    "else", "true", "false", "void",
];

// ---------------------------------------------------------------------------
// The shared query layer.
//
// Every position query below is a free function over the *pieces* of an
// analysis rather than a method on a bundle, because the two callers hold
// those pieces differently: the language server owns an `Analysis` built from
// the editor's in-memory buffer, while the MCP server reads them out of the
// salsa database (`glyph_db::parse_module`, `glyph_db::resolve`) and never
// materializes an `Analysis` at all. Splitting them also keeps the type map
// out of the signatures that do not need it — only `hover_at` reads it, which
// is what lets the MCP references path skip `assign_types` entirely.
//
// `Analysis` below is a convenience wrapper over exactly these functions.
// ---------------------------------------------------------------------------

/// The rendered type at `offset`, for hover.
///
/// Two readings, in that order. The checker's `TypeMap` answers wherever it
/// recorded an expression, which is what hover has always done. Everything
/// else a file is made of carries a type the compiler also computed and never
/// wrote into that table: a declaration's own name, a parameter, a written
/// annotation, a union variant, a binding's definition site. Those are read by
/// `declaration_hover_at` below.
///
/// The expression table goes first so that no position this already answered
/// changes its answer. `None` when neither reading reaches the offset, or when
/// the type there is the not-yet-inferred placeholder.
pub fn hover_at(
    module: &Module,
    resolved: &ResolvedModule,
    prelude: &Prelude,
    types: &TypeMap,
    text: &str,
    offset: usize,
) -> Option<String> {
    // The prelude `Issue` reads `schema.Issue` in a module with its own (G644).
    let _spelling = glyph_typechecker::IssueSpelling::for_module(resolved);
    expression_hover_at(types, offset)
        .or_else(|| declaration_hover_at(module, resolved, prelude, types, text, offset))
        .or_else(|| omitted_lambda_param_note(module, resolved, offset))
}

/// What hover says at a use of a lambda parameter written without an
/// annotation whose position supplies no type either (D55): no function type
/// is expected there, or the one expected leaves it open. Glyph's checker has
/// no type for it ("not typed here"), and an empty answer would read the same
/// as a failed query (record 134). One that takes a type from its position
/// hovers as that type, through the expression reading.
pub const OMITTED_LAMBDA_PARAM_NOTE: &str =
    "not typed here: the parameter has no annotation, and its position supplies no type";

/// [`OMITTED_LAMBDA_PARAM_NOTE`] when `offset` is on a use of a lambda
/// parameter whose annotation is omitted and the expression reading found no
/// type for it; `None` otherwise.
fn omitted_lambda_param_note(module: &Module, resolved: &ResolvedModule, offset: usize) -> Option<String> {
    let ResolvedRef::Local(def) = innermost_ref(resolved, offset)? else {
        return None;
    };
    let mut omitted = std::collections::HashSet::new();
    for decl in &module.items {
        match decl {
            Decl::Fn(f) => omitted_params_in_block(&f.body, &mut omitted),
            Decl::Component(c) => omitted_params_in_block(&c.body, &mut omitted),
            Decl::Const(c) => omitted_params_in_expr(&c.value, &mut omitted),
            Decl::Type(_) | Decl::Interface(_) | Decl::Import(_) => {}
        }
    }
    omitted
        .contains(&def)
        .then(|| OMITTED_LAMBDA_PARAM_NOTE.to_string())
}

/// The definition-site span starts of every lambda parameter in `b` written
/// without an annotation, at any depth.
fn omitted_params_in_block(b: &Block, out: &mut std::collections::HashSet<u32>) {
    for s in &b.stmts {
        glyph_ast::visit::stmt_exprs(s, &mut |e| omitted_params_in_expr(e, out));
        glyph_ast::visit::stmt_blocks(s, &mut |b| omitted_params_in_block(b, out));
    }
}

fn omitted_params_in_expr(e: &Expr, out: &mut std::collections::HashSet<u32>) {
    match e {
        Expr::Lambda { params, .. } => {
            out.extend(params.iter().filter(|p| p.ty.is_none()).map(|p| p.span.start));
        }
        Expr::Jsx(j) => {
            omitted_params_in_jsx(j, out);
            return;
        }
        _ => {}
    }
    glyph_ast::visit::child_exprs(e, &mut |x| omitted_params_in_expr(x, out));
    glyph_ast::visit::child_blocks(e, &mut |b| omitted_params_in_block(b, out));
}

fn omitted_params_in_jsx(j: &JsxElement, out: &mut std::collections::HashSet<u32>) {
    for a in &j.attrs {
        if let JsxAttr::Expr { value, .. } | JsxAttr::Spread { value, .. } = a {
            omitted_params_in_expr(value, out);
        }
    }
    for c in &j.children {
        match c {
            JsxChild::Element(el) => omitted_params_in_jsx(el, out),
            JsxChild::Expr(e) => omitted_params_in_expr(e, out),
            JsxChild::Text { .. } => {}
        }
    }
}

/// The rendered type of the innermost typed expression covering `offset`.
/// `None` when no typed expression is there or its type is the
/// not-yet-inferred placeholder.
fn expression_hover_at(types: &TypeMap, offset: usize) -> Option<String> {
    let mut best: Option<(u32, String)> = None;
    for (span, ty) in types.iter() {
        if (span.start as usize) <= offset && offset < (span.end as usize) {
            let width = span.end - span.start;
            if best.as_ref().is_none_or(|(w, _)| width < *w) {
                let rendered = display_ty(ty);
                // A read that may be absent (D102): a field declared `f?:`
                // read with a plain dot, or a `?.` chain. Its type is the
                // field's, and the value may be `undefined`, so hover never
                // shows the bare type.
                let rendered = match types.is_maybe_absent(span) && rendered != "?" {
                    true => format!("{rendered}, or absent (D102)"),
                    false => rendered,
                };
                best = Some((width, with_element_note(ty, rendered)));
            }
        }
    }
    best.map(|(_, rendered)| rendered).filter(|s| s != "?")
}

/// `rendered` with a line per `dom.HtmlElement<Tag>` inside `ty` naming the
/// interface the tag renders (G601, D85). A `ref` is judged by interface, and
/// the tag alone does not say which other tags share one.
fn with_element_note(ty: &Ty, rendered: String) -> String {
    let mut out = rendered;
    for (tags, interface) in glyph_typechecker::stdlib::html_element_interfaces(ty) {
        out.push_str(&format!("\n\n`dom.HtmlElement<{tags}>` is TypeScript's `{interface}`."));
    }
    out
}

/// The rendered type at a position the expression table does not cover.
///
/// Every branch answers from the compiler's own lowering (`Lowerer`, the one
/// the checker runs) or from the checker's own type for a use of the binding
/// under the cursor. Nothing here reads the source text for a type: a written
/// annotation is lowered, never echoed, so hover cannot report a shape the
/// checker disagrees with.
///
/// The order is narrowest-first. A written annotation is the most specific
/// thing an offset can be inside, then a declaration's own name, then a name
/// the resolver bound.
pub fn declaration_hover_at(
    module: &Module,
    resolved: &ResolvedModule,
    prelude: &Prelude,
    types: &TypeMap,
    text: &str,
    offset: usize,
) -> Option<String> {
    let lowerer = Lowerer::new(resolved, prelude);

    // 1. A name written inside a type expression that is not itself a type
    //    expression: a record field's name, or a tagged union variant's name.
    //    Before the annotation reading below, and the reason the two are read
    //    apart from it. Neither name carries a `TypeExpr` of its own, so the
    //    narrowest annotation covering a field's name is the whole record and
    //    the narrowest covering a variant's name is the whole union, and
    //    answering with either reports a shape that is not the type at the
    //    position. A field answers its own declared type; a variant answers
    //    the variant as it is written to construct one, which is the string
    //    `display_ty` already prints for it inside its union.
    if let Some(ty) = name_inside_type_expr_at(module, text, offset, &lowerer) {
        return render(ty);
    }

    // 2. Inside a written type annotation, anywhere one can be written.
    if let Some(te) = type_expr_at(module, offset) {
        return render(lowerer.lower(te));
    }

    // 3. A top-level declaration's own name.
    for decl in &module.items {
        if let Some((name, span)) = top_decl_name_and_span(decl) {
            if covers(whole_word_span(text, span.0, span.1, name), offset) {
                return declaration_ty(decl, &lowerer, types).and_then(render);
            }
        }
    }

    // 4. A parameter's name, in a `fn`, a `component`, or an interface method.
    //    Read here rather than through the resolution table because a
    //    parameter that the body never uses records no resolution at all.
    for params in every_param_list(module) {
        for p in params {
            if covers(whole_word_span(text, p.span.start, p.span.end, p.name.as_ref()), offset) {
                return render(lowerer.lower(&p.ty));
            }
        }
    }

    // 5. A local binding's definition site: a `let`, a `match` binding, a
    //    `for` binding, a lambda parameter. The type is the checker's own type
    //    for a use of that binding, so an inferred `let` answers with what the
    //    checker inferred rather than with a second inference.
    if let Some(def_start) = local_definition_at(resolved, text, offset) {
        if let Some(rendered) = local_binding_ty(resolved, types, def_start) {
            return Some(rendered);
        }
    }

    // 6. A name the resolver bound to a module-level symbol: a variant used in
    //    an expression, a call's callee, a constant. An imported name is left
    //    unanswered on purpose: its declaration is in another file, this
    //    reading holds one, and a shape guessed from the import binding would
    //    be a claim about a declaration nothing here read.
    match innermost_ref(resolved, offset)? {
        ResolvedRef::Module(id) => module_symbol_ty(module, resolved, id, &lowerer, types),
        ResolvedRef::Local(def_start) => local_binding_ty(resolved, types, def_start),
        ResolvedRef::Prelude(_) => None,
    }
}

/// [`hover_at`], plus the reading that answers a name declared in another
/// module.
///
/// The extra step needs a cross-module resolver, and a caller that has none
/// asks [`hover_at`] instead and gets exactly the answers it always gave. What
/// the resolver buys is the four positions G227 recorded: the binding in an
/// `import m { N }` list, an imported function where it is called (named or
/// through a namespace), an imported variant used as a value, and an imported
/// type's name. Each is read through the same cross-module queries the checker
/// runs (`imported_fn_decl`, `imported_const_decl`, `imported_union_of_variant`,
/// `imported_type_decl`), so the answer is the declaring module's own lowered
/// declaration and never a shape guessed from the import binding.
///
/// The order matters: the file's own readings go first, so no position this
/// already answered changes its answer.
pub fn hover_at_with_imports(
    module: &Module,
    resolved: &ResolvedModule,
    prelude: &Prelude,
    types: &TypeMap,
    decls: &dyn DeclTyResolver,
    text: &str,
    offset: usize,
) -> Option<String> {
    let _spelling = glyph_typechecker::IssueSpelling::for_module(resolved);
    hover_at(module, resolved, prelude, types, text, offset)
        .or_else(|| imported_hover_at(module, resolved, decls, text, offset))
}

/// The rendered type of a name at `offset` whose declaration is in another
/// module.
///
/// `None` when the position is on no imported name, and when it is on one the
/// declaring module does not export as a `fn`, a `const`, a variant or a
/// `type`. A namespace binding (`import checkout`) is one of those: it names a
/// module rather than a declaration, and a module has no type.
fn imported_hover_at(
    module: &Module,
    resolved: &ResolvedModule,
    decls: &dyn DeclTyResolver,
    text: &str,
    offset: usize,
) -> Option<String> {
    let (from, name) = imported_name_at(module, resolved, text, offset)?;
    if from == glyph_typechecker::react_model::REACT {
        return react_hover(decls, &name);
    }
    imported_decl_ty(decls, &from, &name).and_then(render)
}

/// What hover says on a hook `react` exports (G257, D82): the modeled
/// signature when the checker types it, and otherwise why it does not, so a
/// hook `tsc` alone checks is not mistaken for one the checker read.
fn react_hover(decls: &dyn DeclTyResolver, name: &str) -> Option<String> {
    use glyph_typechecker::react_model::{typed_row, untyped_note};
    let react = decls.react_types();
    if let Some(note) = untyped_note(&react, name) {
        return Some(note);
    }
    typed_row(name, react.modeled_major()?).map(|row| row.glyph.to_string())
}

/// The `(module, name)` an imported name at `offset` addresses in the module
/// that declares it.
///
/// Three readings, and each is the resolver's own record rather than a scan of
/// the text for a spelling. A use of a named import is in the resolution
/// table, pointing at the `ImportNamed` symbol that carries the path and the
/// original name. A namespace-qualified `ns.Name` is not in that table (the
/// entry sits on `ns`), and is recorded separately as a qualified reference.
/// The binding token inside `import m { N }` is neither, because it is where
/// the name is bound rather than a use of it, so it is located inside the
/// import declaration's own span, which is how [`global_occurrences_in`]
/// already finds it.
fn imported_name_at(
    module: &Module,
    resolved: &ResolvedModule,
    text: &str,
    offset: usize,
) -> Option<(String, String)> {
    if let Some(ResolvedRef::Module(id)) = innermost_ref(resolved, offset) {
        if let Some(sym) = resolved.symbols.table.get(id) {
            if let SymbolKind::ImportNamed { path, original } = &sym.kind {
                return Some((join_segments(&path.segments), original.to_string()));
            }
        }
    }
    if let Some(q) = qualified_ref_at(resolved, text, offset) {
        return Some((join_segments(&q.module.segments), q.name.to_string()));
    }
    for decl in &module.items {
        let Decl::Import(im) = decl else { continue };
        let ImportKind::Named(names) = &im.kind else {
            continue;
        };
        for bound in names {
            if covers(
                whole_word_span(text, im.span.start, im.span.end, bound.as_ref()),
                offset,
            ) {
                return Some((join_segments(&im.path.segments), bound.to_string()));
            }
        }
    }
    None
}

/// The lowered declaration `module::name` names, read through the declaring
/// module's export view.
///
/// The four queries are asked in the order a flat module namespace makes them
/// exclusive: one name is a `fn`, a `const`, a hoisted variant or a `type`, and
/// a module declaring the same name twice is already a duplicate-declaration
/// error. A variant answers as a one-variant union, which is the string
/// `display_ty` prints for it in its own module, so an imported variant and a
/// local one hover the same way.
fn imported_decl_ty(decls: &dyn DeclTyResolver, module: &str, name: &str) -> Option<Ty> {
    if let Some(ty) = decls.imported_fn_decl(module, name) {
        return Some(ty);
    }
    if let Some(ty) = decls.imported_const_decl(module, name) {
        return Some(ty);
    }
    if let Some((owner, _)) = decls.imported_union_of_variant(module, name) {
        let decl = decls.imported_type_decl(module, &owner)?;
        let Ty::Union { variants } = &decl.body else {
            return None;
        };
        let v = variants.iter().find(|v| v.name.as_ref() == name)?;
        return Some(Ty::Union {
            variants: vec![v.clone()],
        });
    }
    // The chain of second names is followed to the declaration it ends at, so
    // `pub type Rows = Sheet` in the declaring module hovers as `Sheet`'s body
    // rather than as a second name nothing reads.
    imported_decl_chain_end(decls, module, name).map(|(_, _, decl)| decl.body)
}

/// Whether a located name span covers `offset`.
fn covers(span: Option<(u32, u32)>, offset: usize) -> bool {
    matches!(span, Some((s, e)) if (s as usize) <= offset && offset < (e as usize))
}

/// A lowered type as hover prints it, or `None` when the lowering did not
/// reach one. `?` is the checker's not-yet-inferred placeholder and is not an
/// answer.
fn render(ty: Ty) -> Option<String> {
    let rendered = display_ty(&ty);
    (rendered != "?").then(|| with_element_note(&ty, rendered))
}

/// The declaration's own type, as its name hovers.
///
/// A `fn`, a `component` and an annotated `const` lower through
/// `lower_decl_signature`, the same query `glyph_db::decl_ty` runs. A `type`
/// is its body. An `interface` has no lowered form of its own, so its members
/// are assembled into the record shape a value satisfying it has, each member
/// lowered by the same `Lowerer`.
///
/// An unannotated `const` is the type its initializer has under `tsc`'s
/// `const` widening (G433), read off the file's `types` through
/// `const_binding_ty`, the rule the checker holds every use of the name to.
/// `None` when the initializer is undecidable, which no check reads either.
pub fn declaration_ty(decl: &Decl, lowerer: &Lowerer<'_>, types: &TypeMap) -> Option<Ty> {
    match decl {
        Decl::Fn(_) | Decl::Component(_) => Some(lowerer.lower_decl_signature(decl)),
        Decl::Const(c) => match &c.ty {
            Some(te) => Some(lowerer.lower(te)),
            None => Some(glyph_typechecker::const_binding_ty(
                &c.value,
                types.get(c.value.span()).clone(),
                types,
            ))
            .filter(|t| !t.is_unknown()),
        },
        Decl::Type(t) => Some(lowerer.lower(&t.body)),
        Decl::Interface(i) => Some(Ty::Record {
            fields: i.members.iter().map(|m| interface_field(m, lowerer)).collect(),
        }),
        Decl::Import(_) => None,
    }
}

/// One interface member as a record field: a method is a field of function
/// type, which is what a value satisfying the interface carries.
pub fn interface_field(member: &InterfaceMember, lowerer: &Lowerer<'_>) -> RecordField {
    match member {
        InterfaceMember::Method {
            name,
            params,
            return_ty,
            span,
        } => RecordField {
            name: name.clone(),
            ty: lowerer.lower(&TypeExpr::Fn {
                params: params
                    .iter()
                    .map(|p| glyph_ast::FnTypeParam {
                        name: Some(p.name.clone()),
                        ty: p.ty.clone(),
                        span: p.span,
                    })
                    .collect(),
                return_ty: return_ty.clone().map(Box::new),
                is_async: false,
                span: *span,
            }),
            optional: false,
        },
        InterfaceMember::Field(f) => RecordField {
            name: f.name.clone(),
            ty: lowerer.lower(&f.ty),
            optional: f.optional,
        },
    }
}

/// One variant as a one-variant union, so its rendering is the string
/// `display_ty` already prints for it rather than a second spelling of the
/// same syntax.
pub fn variant_ty(name: &glyph_ast::Ident, payload: Option<&TypeExpr>, lowerer: &Lowerer<'_>) -> Ty {
    Ty::Union {
        variants: vec![TyUnionVariant {
            name: name.clone(),
            payload: payload.map(|p| lowerer.lower(p)),
        }],
    }
}

/// The type of the module-level symbol `id`, for a name the resolver bound to
/// it. `None` for an import binding and for anything with no declaration in
/// this file.
fn module_symbol_ty(
    module: &Module,
    resolved: &ResolvedModule,
    id: SymbolId,
    lowerer: &Lowerer<'_>,
    types: &TypeMap,
) -> Option<String> {
    let sym = resolved.symbols.table.get(id)?;
    match &sym.kind {
        SymbolKind::Function { decl_idx }
        | SymbolKind::Component { decl_idx }
        | SymbolKind::Const { decl_idx }
        | SymbolKind::Type { decl_idx } => {
            let decl = module.items.get(*decl_idx as usize)?;
            declaration_ty(decl, lowerer, types).and_then(render)
        }
        SymbolKind::Variant { decl_idx } => {
            let Decl::Type(t) = module.items.get(*decl_idx as usize)? else {
                return None;
            };
            let TypeExpr::Union { variants, .. } = &t.body else {
                return None;
            };
            let v = variants.iter().find(|v| v.name == sym.name)?;
            render(variant_ty(&v.name, v.payload.as_ref(), lowerer))
        }
        _ => None,
    }
}

/// The definition-site start of the local binding whose *name* `offset` sits
/// on, or `None` when it sits on something else.
///
/// The resolution table is what makes this reachable: every use of a binding
/// records its definition's start, and `local_name_span` turns that start back
/// into the name's own span. A binding nothing uses records nothing and is not
/// found here, which is why parameters are read from the AST above.
fn local_definition_at(resolved: &ResolvedModule, text: &str, offset: usize) -> Option<u32> {
    for (span, r) in resolved.resolutions.iter() {
        let ResolvedRef::Local(def_start) = r else {
            continue;
        };
        let name = text.get(span.start as usize..span.end as usize)?;
        if covers(local_name_span(text, def_start, name), offset) {
            return Some(def_start);
        }
    }
    None
}

/// The checker's type for the binding defined at `def_start`, read off any use
/// of it. Uses are expressions, so this is the checker's own answer rather
/// than a second inference over the initializer.
fn local_binding_ty(resolved: &ResolvedModule, types: &TypeMap, def_start: u32) -> Option<String> {
    for (span, r) in resolved.resolutions.iter() {
        if r != ResolvedRef::Local(def_start) {
            continue;
        }
        if let Some(ty) = exact_ty(types, span) {
            if let Some(rendered) = render(ty) {
                return Some(rendered);
            }
        }
    }
    None
}

/// The type recorded for exactly `span`, if one was.
fn exact_ty(types: &TypeMap, span: Span) -> Option<Ty> {
    types
        .iter()
        .find(|(sp, _)| sp.start == span.start && sp.end == span.end)
        .map(|(_, ty)| ty.clone())
}

/// The innermost written type annotation covering `offset`, anywhere in the
/// module one can be written.
/// The type at `offset` when `offset` is on a name written inside a type
/// expression rather than on a type expression itself.
///
/// Two such names exist in Glyph's syntax and neither has a `TypeExpr` of its
/// own: a record type's field name, and a tagged union's variant name. Both
/// sit inside their enclosing shape's span, so `type_expr_at` returns that
/// enclosing shape for either, and hover answered `{ id: string, total: number
/// }` at the `id` of `pub type Order = { id: string, total: number }`. That is
/// not the type at the position, and it is the one thing this surface must not
/// do. A field answers the type it declares; a variant answers the variant.
///
/// The walk covers every annotation a module writes, not only a `type`
/// declaration's body, because a record or a union written inside a parameter,
/// a return type or a `let` annotation has the same two names in it.
fn name_inside_type_expr_at(
    module: &Module,
    text: &str,
    offset: usize,
    lowerer: &Lowerer<'_>,
) -> Option<Ty> {
    for te in every_type_expr(module) {
        if let Some(ty) = name_inside_one_type_expr(te, text, offset, lowerer) {
            return Some(ty);
        }
    }
    None
}

/// Descend `te` looking for the field or variant name `offset` sits on.
fn name_inside_one_type_expr(
    te: &TypeExpr,
    text: &str,
    offset: usize,
    lowerer: &Lowerer<'_>,
) -> Option<Ty> {
    let span = te.span();
    if (span.start as usize) > offset || offset >= (span.end as usize) {
        return None;
    }
    match te {
        TypeExpr::Record { fields, .. } => {
            for f in fields {
                if covers(
                    whole_word_span(text, f.span.start, f.span.end, f.name.as_ref()),
                    offset,
                ) {
                    return Some(lowerer.lower(&f.ty));
                }
                if let Some(ty) = name_inside_one_type_expr(&f.ty, text, offset, lowerer) {
                    return Some(ty);
                }
            }
            None
        }
        TypeExpr::Union { variants, .. } => {
            for v in variants {
                if covers(
                    whole_word_span(text, v.span.start, v.span.end, v.name.as_ref()),
                    offset,
                ) {
                    return Some(variant_ty(&v.name, v.payload.as_ref(), lowerer));
                }
                if let Some(p) = &v.payload {
                    if let Some(ty) = name_inside_one_type_expr(p, text, offset, lowerer) {
                        return Some(ty);
                    }
                }
            }
            None
        }
        TypeExpr::Generic { base, args, .. } => {
            name_inside_one_type_expr(base, text, offset, lowerer).or_else(|| {
                args.iter()
                    .find_map(|a| name_inside_one_type_expr(a, text, offset, lowerer))
            })
        }
        TypeExpr::Fn {
            params, return_ty, ..
        } => params
            .iter()
            .find_map(|p| name_inside_one_type_expr(&p.ty, text, offset, lowerer))
            .or_else(|| {
                return_ty
                    .as_deref()
                    .and_then(|rt| name_inside_one_type_expr(rt, text, offset, lowerer))
            }),
        TypeExpr::Path { .. }
        | TypeExpr::Extern { .. }
        | TypeExpr::StringLiteralUnion { .. }
        | TypeExpr::TypeOf { .. } => None,
    }
}

fn type_expr_at(module: &Module, offset: usize) -> Option<&TypeExpr> {
    let mut best: Option<&TypeExpr> = None;
    for te in every_type_expr(module) {
        narrow_type_expr(te, offset, &mut best);
    }
    best
}

/// Descend `te`, keeping the narrowest node that covers `offset`.
fn narrow_type_expr<'a>(te: &'a TypeExpr, offset: usize, best: &mut Option<&'a TypeExpr>) {
    let span = te.span();
    if (span.start as usize) > offset || offset >= (span.end as usize) {
        return;
    }
    let width = span.end - span.start;
    if best.is_none_or(|b| width < b.span().end - b.span().start) {
        *best = Some(te);
    }
    match te {
        TypeExpr::Generic { base, args, .. } => {
            narrow_type_expr(base, offset, best);
            for a in args {
                narrow_type_expr(a, offset, best);
            }
        }
        TypeExpr::Fn {
            params, return_ty, ..
        } => {
            for p in params {
                narrow_type_expr(&p.ty, offset, best);
            }
            if let Some(rt) = return_ty {
                narrow_type_expr(rt, offset, best);
            }
        }
        TypeExpr::Record { fields, .. } => {
            for f in fields {
                narrow_type_expr(&f.ty, offset, best);
            }
        }
        TypeExpr::Union { variants, .. } => {
            for v in variants {
                if let Some(p) = &v.payload {
                    narrow_type_expr(p, offset, best);
                }
            }
        }
        TypeExpr::Path { .. }
        | TypeExpr::Extern { .. }
        | TypeExpr::StringLiteralUnion { .. }
        | TypeExpr::TypeOf { .. } => {}
    }
}

/// Every type annotation written at a declaration's surface: parameters,
/// return types, generic bounds, a `const`'s annotation, a `type`'s body and
/// an interface's members. Annotations inside a body (`let x: T`) are reached
/// through the block walk below.
fn every_type_expr(module: &Module) -> Vec<&TypeExpr> {
    let mut out = Vec::new();
    for decl in &module.items {
        match decl {
            Decl::Fn(f) => {
                for g in &f.generics {
                    out.extend(g.bounds.iter());
                }
                out.extend(f.params.iter().map(|p| &p.ty));
                out.extend(f.return_ty.iter());
                block_type_exprs(&f.body, &mut out);
            }
            Decl::Component(c) => {
                for g in &c.generics {
                    out.extend(g.bounds.iter());
                }
                out.extend(c.params.iter().map(|p| &p.ty));
                out.extend(c.return_ty.iter());
                block_type_exprs(&c.body, &mut out);
            }
            Decl::Const(c) => out.extend(c.ty.iter()),
            Decl::Type(t) => {
                for g in &t.generics {
                    out.extend(g.bounds.iter());
                }
                out.push(&t.body);
            }
            Decl::Interface(i) => {
                for g in &i.generics {
                    out.extend(g.bounds.iter());
                }
                for m in &i.members {
                    match m {
                        InterfaceMember::Method {
                            params, return_ty, ..
                        } => {
                            out.extend(params.iter().map(|p| &p.ty));
                            out.extend(return_ty.iter());
                        }
                        InterfaceMember::Field(f) => out.push(&f.ty),
                    }
                }
            }
            Decl::Import(_) => {}
        }
    }
    out
}

/// The `let` annotations written inside a block, including the blocks nested
/// in a `for` or a `loop`.
fn block_type_exprs<'a>(block: &'a Block, out: &mut Vec<&'a TypeExpr>) {
    for stmt in &block.stmts {
        match stmt {
            glyph_ast::Stmt::Let(l) => out.extend(l.ty.iter()),
            glyph_ast::Stmt::For(f) => block_type_exprs(&f.body, out),
            glyph_ast::Stmt::Loop(l) => block_type_exprs(&l.body, out),
            _ => {}
        }
    }
}

/// Every parameter list a declaration writes: `fn`, `component`, and each
/// method of an `interface`.
fn every_param_list(module: &Module) -> Vec<&[Param]> {
    let mut out: Vec<&[Param]> = Vec::new();
    for decl in &module.items {
        match decl {
            Decl::Fn(f) => out.push(&f.params),
            Decl::Component(c) => out.push(&c.params),
            Decl::Interface(i) => {
                for m in &i.members {
                    if let InterfaceMember::Method { params, .. } = m {
                        out.push(params);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Where the name reference covering `offset` is defined, for go-to-definition:
/// within this file (`Here`), or in another module (an imported name —
/// `InModule`, which the server resolves to a file). A prelude built-in or no
/// reference yields `None`.
///
/// The name half of a namespace-qualified `ns.Name` is read first, off the
/// qualified references the resolver records, because the resolution table
/// cannot answer it. In value position and in a JSX tag the table's entry sits
/// on `ns`, so the cursor on `Button` in `ui.Button` covered nothing and the
/// answer was `None`. In type position the entry spans the whole `ui.Props`
/// path and names the namespace import, so the cursor on `Props` jumped to the
/// `import ui` line. Under `import ui { Button }` the same name answers the
/// declaration in `ui`, and one declaration has one definition whichever way
/// the import is spelled (G249). The member answers `InModule` with the name
/// it reads, which is what the named import's `ImportNamed` symbol answers, so
/// a member the module does not declare (`ui.Nope`) falls out where an
/// unresolved named import does: the declaring file has no such name.
///
/// Takes the resolution table and the text, which `qualified_name_span` reads
/// the name half of a path out of; it never needs the AST.
pub fn definition_at(resolved: &ResolvedModule, text: &str, offset: usize) -> Option<Definition> {
    if let Some(q) = qualified_ref_at(resolved, text, offset) {
        return Some(Definition::InModule {
            module_path: join_segments(&q.module.segments),
            name: q.name.to_string(),
        });
    }
    // A segment of a constructor pattern goes to the declaration it names,
    // the same one `symbol_target_at` gives it an identity for (G809).
    if let Some(seg) = pattern_segment_at(resolved, text, offset) {
        return match seg.owner {
            SegmentOwner::Module(module_path) => Some(Definition::InModule {
                module_path,
                name: seg.name,
            }),
            SegmentOwner::Here => {
                let id = resolved.symbols.lookup(&seg.name)?;
                let start = resolved.symbols.table.get(id)?.span.start;
                Some(Definition::Here(start, start))
            }
        };
    }
    match innermost_ref(resolved, offset)? {
        ResolvedRef::Local(def_start) => Some(Definition::Here(def_start, def_start)),
        ResolvedRef::Module(id) => {
            let sym = resolved.symbols.table.get(id)?;
            match &sym.kind {
                // An imported name: jump to its declaration in the target
                // module's file (resolved by the server over the workspace).
                SymbolKind::ImportNamed { path, original } => Some(Definition::InModule {
                    module_path: path
                        .segments
                        .iter()
                        .map(|s| s.as_ref())
                        .collect::<Vec<_>>()
                        .join("/"),
                    name: original.to_string(),
                }),
                // A module-level declaration in this file.
                _ => Some(Definition::Here(sym.span.start, sym.span.start)),
            }
        }
        ResolvedRef::Prelude(_) => None,
    }
}

/// The innermost resolution covering `offset`, or `None` when the position is
/// not on a resolved name. "Innermost" is the narrowest span, so a name inside
/// a larger resolved expression wins.
fn innermost_ref(resolved: &ResolvedModule, offset: usize) -> Option<ResolvedRef> {
    innermost_ref_span(resolved, offset).map(|(_, r)| r)
}

/// As `innermost_ref`, but also reporting the covering span.
fn innermost_ref_span(resolved: &ResolvedModule, offset: usize) -> Option<((u32, u32), ResolvedRef)> {
    let mut best: Option<(u32, (u32, u32), ResolvedRef)> = None;
    for (span, r) in resolved.resolutions.iter() {
        if (span.start as usize) <= offset && offset < (span.end as usize) {
            let width = span.end - span.start;
            if best.as_ref().is_none_or(|(w, _, _)| width < *w) {
                best = Some((width, (span.start, span.end), r));
            }
        }
    }
    best.map(|(_, span, r)| (span, r))
}

/// The canonical definition offset identifying the binding a `ResolvedRef`
/// points at — a local's def-site, or a module symbol's declaration start — so
/// two references to the same binding share one identity. `None` for a prelude
/// built-in (nothing in this document defines it).
fn ref_identity(resolved: &ResolvedModule, r: ResolvedRef) -> Option<u32> {
    match r {
        ResolvedRef::Local(def_start) => Some(def_start),
        ResolvedRef::Module(id) => Some(resolved.symbols.table.get(id)?.span.start),
        ResolvedRef::Prelude(_) => None,
    }
}

/// The binding at `offset` as `(identity, name, is_local)`, whether the cursor
/// sits on a *reference* or on the *definition's* name. `None` for a prelude
/// built-in, whitespace, or a position with no resolvable name. `is_local`
/// distinguishes a function-body binding (safe to rename in isolation) from a
/// module-level declaration (whose renames would need the workspace index).
fn binding_at(
    module: &Module,
    resolved: &ResolvedModule,
    offset: usize,
    text: &str,
) -> Option<(u32, String, bool)> {
    // 1. A reference position: the innermost resolution covering `offset`.
    if let Some(((s, e), r)) = innermost_ref_span(resolved, offset) {
        let id = ref_identity(resolved, r)?;
        let name = text.get(s as usize..e as usize)?.to_string();
        let is_local = matches!(r, ResolvedRef::Local(_));
        return Some((id, name, is_local));
    }
    // 2. A definition position: a top-level declaration's name.
    for decl in &module.items {
        if let Some((name, span)) = top_decl_name_and_span(decl) {
            if let Some((ns, ne)) = whole_word_span(text, span.0, span.1, name) {
                if (ns as usize) <= offset && offset < (ne as usize) {
                    return Some((span.0, name.to_string(), false));
                }
            }
        }
    }
    // 3. A definition position: a local binding's name. A local's def-site
    //    start (`Local(def_start)`) points at the binding statement (the
    //    `let`/`for` keyword or the parameter), not the name, so find the
    //    name as the first whole word at/after that start. Each reference
    //    supplies the name.
    for (span, r) in resolved.resolutions.iter() {
        if let ResolvedRef::Local(def_start) = r {
            let Some(name) = text.get(span.start as usize..span.end as usize) else {
                continue;
            };
            if let Some((ns, ne)) = local_name_span(text, def_start, name) {
                if (ns as usize) <= offset && offset < (ne as usize) {
                    return Some((def_start, name.to_string(), true));
                }
            }
        }
    }
    None
}

/// Every occurrence span `[start, end)` of the binding identified by
/// `identity`/`name`/`is_local`, sorted and de-duplicated. Reference sites come
/// from the resolution table; the declaration's own name span is added when
/// `include_decl`.
fn occurrences_of(
    module: &Module,
    resolved: &ResolvedModule,
    identity: u32,
    name: &str,
    is_local: bool,
    text: &str,
    include_decl: bool,
) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for (span, r) in resolved.resolutions.iter() {
        if ref_identity(resolved, r) == Some(identity) {
            out.push((span.start, span.end));
        }
    }
    if include_decl {
        let decl_span = if is_local {
            // `identity` is the binding statement's start; the name is the
            // first whole word at/after it.
            local_name_span(text, identity, name)
        } else {
            // The module symbol's name sits inside its declaration; find it
            // by whole word so `fn`/`type`/`const` keywords are skipped.
            module
                .items
                .iter()
                .find_map(|d| top_decl_name_and_span(d).filter(|(_, s)| s.0 == identity))
                .and_then(|(n, s)| whole_word_span(text, s.0, s.1, n))
                .or(Some((identity, identity + name.len() as u32)))
        };
        if let Some(span) = decl_span {
            out.push(span);
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Every reference to the name at `offset`, as byte spans `[start, end)`. The
/// declaration site is included when `include_decl`. File-scoped: it sees one
/// document, so a symbol used from another module is under-reported — the
/// workspace-wide answer is `symbol_target_at` plus `global_occurrences_in`
/// over every file. Empty when `offset` is not on a name.
pub fn references_at(
    module: &Module,
    resolved: &ResolvedModule,
    offset: usize,
    text: &str,
    include_decl: bool,
) -> Vec<(u32, u32)> {
    match binding_at(module, resolved, offset, text) {
        Some((identity, name, is_local)) => {
            occurrences_of(module, resolved, identity, &name, is_local, text, include_decl)
        }
        None => Vec::new(),
    }
}

/// The edit spans for renaming the binding at `offset` to `new_name`: every
/// occurrence (declaration included) to overwrite with `new_name`. Restricted
/// to **local bindings** — a `let`, parameter, `match`/`for`/lambda binding —
/// which cannot be referenced from another file, so a file-local rename is
/// complete. A module-level declaration is refused (`ModuleLevelUnsupported`)
/// until the workspace index can find its cross-file references. The new name
/// is validated as a legal, non-keyword identifier.
pub fn rename_edits_at(
    module: &Module,
    resolved: &ResolvedModule,
    offset: usize,
    text: &str,
    new_name: &str,
) -> Result<Vec<(u32, u32)>, RenameError> {
    validate_rename_name(new_name)?;
    let (identity, name, is_local) =
        binding_at(module, resolved, offset, text).ok_or(RenameError::NoBinding)?;
    if !is_local {
        return Err(RenameError::ModuleLevelUnsupported);
    }
    Ok(occurrences_of(module, resolved, identity, &name, is_local, text, true))
}

/// The global identity `(module_path, name)` of a module-level symbol id, or
/// `None` for a namespace import, alias, or prelude built-in. An imported name
/// reports the module it came from; any other module symbol reports
/// `this_module` (the file it is declared in).
fn module_global_of(
    resolved: &ResolvedModule,
    id: SymbolId,
    this_module: &str,
) -> Option<(String, String)> {
    let sym = resolved.symbols.table.get(id)?;
    match &sym.kind {
        SymbolKind::ImportNamed { path, original } => {
            Some((join_segments(&path.segments), original.to_string()))
        }
        SymbolKind::ImportNamespace { .. }
        | SymbolKind::ImportAlias { .. }
        | SymbolKind::Prelude { .. } => None,
        _ => Some((this_module.to_string(), sym.name.to_string())),
    }
}

/// Resolve the symbol at `offset` for cross-file operations, given the file's
/// own module path `this_module`. `Local` is file-private and never crosses
/// files; `Global { module, name }` is a module-level symbol keyed by where it
/// is declared (its own module for a same-file declaration, the import's module
/// for an imported name). `None` when `offset` is not on a resolvable name.
pub fn symbol_target_at(
    module: &Module,
    resolved: &ResolvedModule,
    offset: usize,
    text: &str,
    this_module: &str,
) -> Option<SymbolTarget> {
    // 0. The name half of a namespace-qualified `ns.name`.
    //
    // The resolution table cannot reach it. In value position and in a JSX tag
    // the entry recorded for the path sits on `ns`, so without this the cursor
    // on `label` in `render.label` addressed nothing, and `glyph_references`
    // answered `[]` for a symbol with at least the reference under the cursor.
    // In type position the entry spans the whole `ui.Props` path and names the
    // namespace import, which has no identity, so this has to be asked before
    // step 1 or the cursor on `Props` answered `None` there (G249). The set of
    // references has to be the same whichever site of it the caller points at,
    // for the same reason it has to be the same whichever way the import is
    // spelled.
    if let Some(q) = qualified_ref_at(resolved, text, offset) {
        return Some(SymbolTarget::Global {
            module: join_segments(&q.module.segments),
            name: q.name.to_string(),
        });
    }
    // 0b. A segment of a constructor pattern (G809). The resolution table
    // holds one entry for the path, keyed on the whole pattern and naming its
    // head, so the cursor on `Done` in `St.Done(d)` would otherwise address
    // `St`, and on `Done` in `q.Done(d)` nothing at all.
    if let Some(seg) = pattern_segment_at(resolved, text, offset) {
        let (module, name) = seg.global(this_module);
        return Some(SymbolTarget::Global { module, name });
    }
    // 1. A reference position.
    if let Some(r) = innermost_ref(resolved, offset) {
        return match r {
            ResolvedRef::Local(_) => Some(SymbolTarget::Local),
            ResolvedRef::Module(id) => module_global_of(resolved, id, this_module)
                .map(|(module, name)| SymbolTarget::Global { module, name }),
            ResolvedRef::Prelude(_) => None,
        };
    }
    // 2. A top-level declaration name.
    for decl in &module.items {
        if let Some((name, span)) = top_decl_name_and_span(decl) {
            if let Some((ns, ne)) = whole_word_span(text, span.0, span.1, name) {
                if (ns as usize) <= offset && offset < (ne as usize) {
                    return Some(SymbolTarget::Global {
                        module: this_module.to_string(),
                        name: name.to_string(),
                    });
                }
            }
        }
    }
    // 2b. A tagged-union variant name (a module-scope constructor).
    for top in module_outline(module) {
        for child in &top.children {
            if let Some((ns, ne)) = whole_word_span(text, child.span.0, child.span.1, &child.name) {
                if (ns as usize) <= offset && offset < (ne as usize) {
                    return Some(SymbolTarget::Global {
                        module: this_module.to_string(),
                        name: child.name.clone(),
                    });
                }
            }
        }
    }
    // 3. An `import M { name }` binding.
    for decl in &module.items {
        if let Decl::Import(im) = decl {
            if let ImportKind::Named(names) = &im.kind {
                let module = join_segments(&im.path.segments);
                for n in names {
                    if let Some((ns, ne)) =
                        whole_word_span(text, im.span.start, im.span.end, n.as_ref())
                    {
                        if (ns as usize) <= offset && offset < (ne as usize) {
                            return Some(SymbolTarget::Global {
                                module,
                                name: n.to_string(),
                            });
                        }
                    }
                }
            }
        }
    }
    // 4. A local binding name.
    for (span, r) in resolved.resolutions.iter() {
        if let ResolvedRef::Local(def_start) = r {
            let Some(name) = text.get(span.start as usize..span.end as usize) else {
                continue;
            };
            if let Some((ns, ne)) = local_name_span(text, def_start, name) {
                if (ns as usize) <= offset && offset < (ne as usize) {
                    return Some(SymbolTarget::Local);
                }
            }
        }
    }
    None
}

/// Every occurrence of the globally-identified symbol `(sym_module, name)` in
/// THIS file, whose own module path is `this_module`. This is the per-file half
/// of a workspace-wide references/rename: the server runs it over every file.
///
/// Reference sites come from two places, and it takes both to cover the ways a
/// consumer can spell its import. A name brought in by `import sym_module
/// { name }` resolves to a symbol and is in the resolution table. A
/// namespace-qualified `ns.name` is not: the table holds one entry for that
/// expression, on `ns`, and it points at the module. Those come from
/// `qualified_occurrences_in`.
///
/// The declaration or import-binding site is added when `include_decl`: the
/// declaration itself in the defining module, or the `import sym_module
/// { name }` token in an importing module. A namespace import has no such
/// token: `import render` writes `render`, and reporting it as a reference to
/// `label` would claim a site whose text is a different name, and would hand
/// rename the module to rewrite. So the two spellings agree on every use and
/// differ by the one token that exists in only one of them.
pub fn global_occurrences_in(
    module: &Module,
    resolved: &ResolvedModule,
    this_module: &str,
    sym_module: &str,
    name: &str,
    text: &str,
    include_decl: bool,
) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    // A constructor pattern's resolution is keyed on the whole pattern, which
    // would report `Done(d)` where the name is `Done` and hand rename the
    // binding to overwrite. Its segments are read off `pattern_segments`
    // instead, each at its own token.
    let pattern_spans: BTreeSet<(u32, u32)> = resolved
        .pattern_paths
        .iter()
        .map(|p| (p.span.start, p.span.end))
        .collect();
    for (span, r) in resolved.resolutions.iter() {
        if pattern_spans.contains(&(span.start, span.end)) {
            continue;
        }
        if let ResolvedRef::Module(id) = r {
            if module_global_of(resolved, id, this_module)
                .as_ref()
                .map(|(m, n)| (m.as_str(), n.as_str()))
                == Some((sym_module, name))
            {
                out.push((span.start, span.end));
            }
        }
    }
    // A namespace-qualified read is a reference to the same symbol a named
    // import reads, so it belongs in the same answer. The resolution table
    // alone cannot see it: `render.label` records one resolution, for `render`,
    // and it points at the module.
    out.extend(qualified_occurrences_in(resolved, sym_module, name, text));
    // Every arm that names the symbol, whichever way the path is spelled
    // (G809). A segment whose text did not scan has no token to report; it is
    // listed by `unscanned_pattern_sites` instead.
    for seg in pattern_segments(resolved, text) {
        let (m, n) = seg.global(this_module);
        if m == sym_module && n == name {
            if let Some(span) = seg.span {
                out.push(span);
            }
        }
    }
    if include_decl {
        if this_module == sym_module {
            // The declaration in the defining module: a top-level decl name,
            // or a tagged-union variant name.
            for decl in &module.items {
                if let Some((n, span)) = top_decl_name_and_span(decl) {
                    if n == name {
                        if let Some(ws) = whole_word_span(text, span.0, span.1, n) {
                            out.push(ws);
                        }
                    }
                }
            }
            for top in module_outline(module) {
                for child in &top.children {
                    if child.name == name {
                        if let Some(ws) = whole_word_span(text, child.span.0, child.span.1, name) {
                            out.push(ws);
                        }
                    }
                }
            }
        } else {
            // The `import sym_module { name }` binding token in an importer.
            for decl in &module.items {
                if let Decl::Import(im) = decl {
                    if join_segments(&im.path.segments) == sym_module {
                        if let ImportKind::Named(names) = &im.kind {
                            if names.iter().any(|nm| nm.as_ref() == name) {
                                if let Some(ws) =
                                    whole_word_span(text, im.span.start, im.span.end, name)
                                {
                                    out.push(ws);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

// ============================================================================
// Relations
// ============================================================================

/// A relationship the compiler computed between one entity and one site.
///
/// **One set, one spelling.** Every surface that names a relation names it from
/// here, and the name is identical in a request, in a reply, and in a coverage
/// statement. Before this existed the tree held two sets that never overlapped:
/// `glyph_references` spelled `CALLS` and `REFERENCES` on the wire, and
/// `glyph_variants` named no relation at all, carrying its site kinds as the
/// positional keys `sites`, `nested` and `unkeyed` so that position was the
/// only thing telling them apart. Two sets that never meet cannot be selected
/// from and cannot be named in a reply (G193).
///
/// The set is closed. A member is here because the checker already computes
/// it, and a name outside it is a question no surface can answer rather than a
/// relation nobody has got round to.
///
/// Membership is not the same as being answerable today. A relation the tree
/// holds a name for and no surface computes is refused when it is asked for,
/// because an empty edge list for it would say the relationship does not hold.
/// Which surface answers which relation is the MCP layer's own knowledge and
/// lives there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Relation {
    /// The occurrence is the callee name of a call or a `new`: the site applies
    /// the symbol to an argument list. This is the set that stops compiling
    /// when the symbol's parameters, arity, or variant payload change.
    ///
    /// The callee has to be the name itself, spelled either way an import lets
    /// it be spelled: `fmt()` under `import ui { fmt }`, and `ui.fmt()` under
    /// `import ui` or `u.fmt()` under `import ui as u`, which apply `ui::fmt`
    /// exactly as the first does. Elsewhere the named symbol is read and
    /// something else is applied: `io.println()` applies a member of `io`
    /// rather than `io`, `let g = foo` then `g()` applies `g`, and `fs[k]()`
    /// applies whatever the index yields. None of those is a call *of* the
    /// symbol read, and that site is reported under [`Relation::References`].
    Calls,
    /// The site names the entity without applying it: the declaration's own
    /// name, an `import` binding, a type annotation naming the symbol, a value
    /// read, the symbol passed as an argument rather than applied to one, a
    /// `match` pattern naming a variant, a JSX element naming a component.
    ///
    /// [`Relation::Calls`] and this one partition the occurrences of a symbol,
    /// so the two lists together are the flat occurrence list
    /// [`global_occurrences_in`] returns and asking for one loses no site.
    References,
    /// A `match` whose scrutinee is the entity, and which variants each of its
    /// arms names. This is the relation the match-coverage check writes while
    /// it types each file, and it is what a variant being added or removed
    /// travels along.
    MatchSites,
    /// A read or a write of a record field, keyed to the record the checker
    /// resolved the access against. Written by the member-access check as it
    /// types each file, which is why a site is here because a field set
    /// resolved rather than because a spelling matched.
    FieldAccess,
    /// A declaration a `glyph gen` run wrote, and the source artifact it was
    /// written from. Read out of the generation record the generator writes
    /// into the file's header rather than computed from the program, which is
    /// why every edge here is `ASSERTED`: it is the generator's claim, and the
    /// content hash beside it is what a caller checks the claim against.
    GeneratedFrom,
}

impl Relation {
    /// The name this relation is called on the wire. The set is closed, so the
    /// spellings exist here and nowhere else: a surface that wants to name a
    /// relation asks for it rather than writing the word out.
    pub fn wire(self) -> &'static str {
        match self {
            Relation::Calls => "CALLS",
            Relation::References => "REFERENCES",
            Relation::MatchSites => "MATCH_SITES",
            Relation::FieldAccess => "FIELD_ACCESS",
            Relation::GeneratedFrom => "GENERATED_FROM",
        }
    }

    /// Every relation, in the order an answer lists them.
    pub fn all() -> [Relation; 5] {
        [
            Relation::Calls,
            Relation::References,
            Relation::MatchSites,
            Relation::FieldAccess,
            Relation::GeneratedFrom,
        ]
    }

    /// The relation `wire` spells, or `None` when it names none of them. A
    /// caller that asks for a relation outside the vocabulary has to be told
    /// so: silently widening the request to everything would answer a
    /// different question, and silently narrowing it to nothing would return an
    /// empty list that reads as "no such edges exist".
    pub fn from_wire(wire: &str) -> Option<Relation> {
        Relation::all().into_iter().find(|r| r.wire() == wire)
    }

    /// The vocabulary as one comma-separated list, for a message that has to
    /// state what the closed set holds.
    pub fn vocabulary() -> String {
        Relation::all().map(|r| r.wire()).join(", ")
    }
}

/// One occurrence of a symbol, `[start, end)`, and the relation it stands in.
pub struct RelatedSpan {
    pub start: u32,
    pub end: u32,
    pub relation: Relation,
}

/// Every span in `module` that names the callee of a call or a `new`.
///
/// The span recorded is the callee identifier's own span, which is the span the
/// resolver keys a name reference by (`Expr::Ident { span }`), so an entry here
/// can be compared against an occurrence span directly rather than by
/// containment.
///
/// A bare name counts, and so does the member name of a callee written
/// `ns.name` (`ui.fmt` in `ui.fmt(1)`), recorded at the member's own span,
/// which is the span a namespace-qualified occurrence is keyed by
/// (`qualified_name_span`). A namespace or aliased import is a spelling of the
/// same call a named import writes, so it is the same site. The
/// namespace itself is not a callee: `io.println()` applies `println`, not
/// `io`. An indexed callee (`handlers[k]()`) and a call through a local alias
/// each apply something other than the named symbol. A member of anything
/// but a bare name (`a.b.c()`) is not recorded: nothing qualifies a module
/// symbol that way, so no occurrence could sit at it. A JSX element naming a component
/// (`<UserSearch />`, `<ui.UserSearch />`) is not a call expression, so it is
/// not in this set either: it is a [`Relation::References`] site at the name,
/// under every import spelling.
///
/// Applying a tagged-union variant (`Ok(3)`) *is* in it. The site applies the
/// constructor to an argument list and stops compiling when the payload
/// changes, which is the property this relation is for; that the emitter writes
/// an object literal rather than a function call is a representation detail.
pub fn callee_name_spans(module: &Module) -> BTreeSet<(u32, u32)> {
    call_argument_spans(module).into_keys().collect()
}

/// The same set of callees, each with the spans of the arguments it is applied
/// to, in source order.
///
/// The argument spans are the expressions' own spans, which is what the type
/// map is keyed by, so a caller can read the checker's type for each argument
/// of a call without walking the tree again. A call with no arguments is
/// present with an empty list, since applying a name to nothing is still
/// applying it.
pub fn call_argument_spans(module: &Module) -> BTreeMap<(u32, u32), Vec<Span>> {
    let mut out = BTreeMap::new();
    for decl in &module.items {
        match decl {
            Decl::Fn(f) => block_callees(&f.body, &mut out),
            Decl::Component(c) => block_callees(&c.body, &mut out),
            Decl::Const(c) => expr_callees(&c.value, &mut out),
            // A `where` refinement is an expression, and can hold a call (D39).
            Decl::Type(t) => {
                if let Some(pred) = &t.refinement {
                    expr_callees(pred, &mut out);
                }
            }
            // Neither holds an expression: an interface is member signatures, an
            // import is a module path and a name list.
            Decl::Interface(_) | Decl::Import(_) => {}
        }
    }
    out
}

type Callees = BTreeMap<(u32, u32), Vec<Span>>;

fn block_callees(block: &Block, out: &mut Callees) {
    for stmt in &block.stmts {
        glyph_ast::visit::stmt_exprs(stmt, &mut |e| expr_callees(e, out));
        glyph_ast::visit::stmt_blocks(stmt, &mut |b| block_callees(b, out));
    }
}

fn expr_callees(e: &Expr, out: &mut Callees) {
    if let Expr::Call { callee, args, .. } | Expr::New { callee, args, .. } = e {
        let named = match &**callee {
            Expr::Ident { span, .. } => Some((span.start, span.end)),
            Expr::Member {
                object,
                field,
                span,
                ..
            } if matches!(**object, Expr::Ident { .. }) => {
                let len = field.as_ref().len() as u32;
                (span.end >= span.start + len).then(|| (span.end - len, span.end))
            }
            _ => None,
        };
        if let Some(at) = named {
            out.insert(at, args.iter().map(|a| a.span()).collect());
        }
    }
    glyph_ast::visit::child_exprs(e, &mut |c| expr_callees(c, out));
    glyph_ast::visit::child_blocks(e, &mut |b| block_callees(b, out));
    // `child_exprs` does not descend into a JSX element, so the expressions
    // inside one are reached here or not at all.
    if let Expr::Jsx(el) = e {
        jsx_callees(el, out);
    }
}

fn jsx_callees(el: &JsxElement, out: &mut Callees) {
    for attr in &el.attrs {
        match attr {
            JsxAttr::Expr { value, .. } | JsxAttr::Spread { value, .. } => expr_callees(value, out),
            JsxAttr::String { .. } | JsxAttr::Positional { .. } | JsxAttr::Pattern { .. } => {}
        }
    }
    for child in &el.children {
        match child {
            JsxChild::Element(inner) => jsx_callees(inner, out),
            JsxChild::Expr(value) => expr_callees(value, out),
            JsxChild::Text { .. } => {}
        }
    }
}

/// Which tag of a component element an occurrence sits in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsxTag {
    /// `<Button ...>`: the site that stands for the element.
    Opening,
    /// `</Button>`: the same name spelled again. An occurrence of the name,
    /// which a rename has to rewrite, and not a second site of the element.
    Closing,
}

/// Every name segment of every component element's tags in `module`, with the
/// tag it is in.
///
/// An occurrence of a component in an element is one of these segments: the
/// whole name for `<Button>`, the member `Button` for `<ui.Button>` (the tail
/// of the qualified reference the resolver records there). So a surface that
/// reports *sites* rather than occurrences looks an occurrence up here to fold
/// a closing tag into its element, and to tell an element apart from a value
/// read of the same name.
pub fn jsx_component_tags(module: &Module) -> BTreeMap<(u32, u32), JsxTag> {
    let mut out = BTreeMap::new();
    visit_component_elements(module, &mut |el: &JsxElement| {
        for (tag, segments) in [
            (JsxTag::Opening, &el.name_segments),
            (JsxTag::Closing, &el.close_name_segments),
        ] {
            for s in segments {
                out.insert((s.start, s.end), tag);
            }
        }
    });
    out
}

/// Every component element in `module`, nested ones included, in source
/// order. The walk `jsx_component_tags` keys its tags by, so a surface that
/// reads an element's attributes finds the element at the name segment that
/// table files it under.
pub fn visit_component_elements(module: &Module, f: &mut dyn FnMut(&JsxElement)) {
    let mut note = |el: &JsxElement| {
        if el.kind() == glyph_ast::JsxKind::Component {
            f(el);
        }
    };
    for decl in &module.items {
        match decl {
            Decl::Fn(fd) => block_jsx(&fd.body, &mut note),
            Decl::Component(c) => block_jsx(&c.body, &mut note),
            Decl::Const(c) => expr_jsx(&c.value, &mut note),
            Decl::Type(t) => {
                if let Some(pred) = &t.refinement {
                    expr_jsx(pred, &mut note);
                }
            }
            Decl::Interface(_) | Decl::Import(_) => {}
        }
    }
}

fn block_jsx(block: &Block, f: &mut dyn FnMut(&JsxElement)) {
    for stmt in &block.stmts {
        glyph_ast::visit::stmt_exprs(stmt, &mut |e| expr_jsx(e, f));
        glyph_ast::visit::stmt_blocks(stmt, &mut |b| block_jsx(b, f));
    }
}

fn expr_jsx(e: &Expr, f: &mut dyn FnMut(&JsxElement)) {
    glyph_ast::visit::child_exprs(e, &mut |c| expr_jsx(c, f));
    glyph_ast::visit::child_blocks(e, &mut |b| block_jsx(b, f));
    // `child_exprs` does not descend into a JSX element (see `expr_callees`).
    if let Expr::Jsx(el) = e {
        element_jsx(el, f);
    }
}

fn element_jsx(el: &JsxElement, f: &mut dyn FnMut(&JsxElement)) {
    f(el);
    for attr in &el.attrs {
        match attr {
            JsxAttr::Expr { value, .. } | JsxAttr::Spread { value, .. } => expr_jsx(value, f),
            JsxAttr::String { .. } | JsxAttr::Positional { .. } | JsxAttr::Pattern { .. } => {}
        }
    }
    for child in &el.children {
        match child {
            JsxChild::Element(inner) => element_jsx(inner, f),
            JsxChild::Expr(value) => expr_jsx(value, f),
            JsxChild::Text { .. } => {}
        }
    }
}

fn relation_of(callees: &BTreeSet<(u32, u32)>, start: u32, end: u32) -> Relation {
    if callees.contains(&(start, end)) {
        Relation::Calls
    } else {
        Relation::References
    }
}

/// [`global_occurrences_in`] with each occurrence's relation beside it.
///
/// The classification is a set membership against this file's own callee spans,
/// so it costs one walk of the file and answers from the same parse the
/// occurrences came from. There is no third outcome: an occurrence is in the
/// callee set or it is not, and both answers are facts about a tree the
/// compiler built.
pub fn global_relations_in(
    module: &Module,
    resolved: &ResolvedModule,
    this_module: &str,
    sym_module: &str,
    name: &str,
    text: &str,
    include_decl: bool,
) -> Vec<RelatedSpan> {
    let callees = callee_name_spans(module);
    global_occurrences_in(
        module,
        resolved,
        this_module,
        sym_module,
        name,
        text,
        include_decl,
    )
    .into_iter()
    .map(|(start, end)| RelatedSpan {
        start,
        end,
        relation: relation_of(&callees, start, end),
    })
    .collect()
}

/// One outgoing edge of a declaration: where the name sits, which relation it
/// stands in, and the global identity it names.
pub struct DependencySpan {
    pub span: RelatedSpan,
    /// The module that declares the name, as an `import` spells it.
    pub module: String,
    /// The name as that module declares it, which for an aliased import is the
    /// original rather than the local binding.
    pub name: String,
}

/// Every globally-identified symbol the source range `within` of this file
/// names, with the relation each occurrence stands in.
///
/// The inverse of [`global_occurrences_in`], and it reads the same two places
/// for the same reason. A name brought in by `import m { N }` and a name this
/// module declares are both in the resolution table, and
/// [`module_global_of`] turns either into the identity of the module that
/// declares it. A namespace-qualified `ns.N` is not in that table, because the
/// one entry recorded for the expression sits on `ns` and points at the
/// module, so those are read off `qualified_type_refs`. Nothing here scans the
/// text for a spelling: an occurrence is here because the resolver bound it.
///
/// A name the resolver bound to a local binding or to a prelude built-in is
/// not an edge. Neither has a `module::name` identity, so reporting one would
/// invent an address rather than report a dependency.
///
/// `within` is the declaration's own extent, so an edge is in this list
/// because it sits inside the declaration being asked about. A recursive call
/// names the declaration itself and is reported: it is a use of the name like
/// any other, and dropping it would make the list disagree with
/// [`global_occurrences_in`] over the same span.
///
/// The same holds for a component element's closing tag (`</ui.Button>`):
/// this list and the references relation each hold both tags as two
/// occurrences, while impact folds the closing tag into its element and counts
/// one site, which is why an element's edge count here and its site count in
/// `glyph_impact` differ.
pub fn global_dependencies_in(
    module: &Module,
    resolved: &ResolvedModule,
    this_module: &str,
    within: (u32, u32),
    text: &str,
) -> Vec<DependencySpan> {
    let callees = callee_name_spans(module);
    let inside = |start: u32, end: u32| within.0 <= start && end <= within.1;
    let mut out: Vec<DependencySpan> = Vec::new();
    // Constructor patterns are read segment by segment below, as
    // `global_occurrences_in` reads them (G809).
    let pattern_spans: BTreeSet<(u32, u32)> = resolved
        .pattern_paths
        .iter()
        .map(|p| (p.span.start, p.span.end))
        .collect();
    for (span, r) in resolved.resolutions.iter() {
        if !inside(span.start, span.end) || pattern_spans.contains(&(span.start, span.end)) {
            continue;
        }
        let ResolvedRef::Module(id) = r else { continue };
        let Some((m, n)) = module_global_of(resolved, id, this_module) else {
            continue;
        };
        out.push(DependencySpan {
            span: RelatedSpan {
                start: span.start,
                end: span.end,
                relation: relation_of(&callees, span.start, span.end),
            },
            module: m,
            name: n,
        });
    }
    for q in &resolved.qualified_type_refs {
        let Some((start, end)) = qualified_name_span(q, text) else {
            continue;
        };
        if !inside(start, end) {
            continue;
        }
        out.push(DependencySpan {
            span: RelatedSpan {
                start,
                end,
                relation: relation_of(&callees, start, end),
            },
            module: join_segments(&q.module.segments),
            name: q.name.to_string(),
        });
    }
    for seg in pattern_segments(resolved, text) {
        let Some((start, end)) = seg.span else {
            continue;
        };
        if !inside(start, end) {
            continue;
        }
        let (module, name) = seg.global(this_module);
        out.push(DependencySpan {
            span: RelatedSpan {
                start,
                end,
                relation: relation_of(&callees, start, end),
            },
            module,
            name,
        });
    }
    out.sort_by_key(|d| (d.span.start, d.span.end));
    out.dedup_by(|a, b| {
        a.span.start == b.span.start
            && a.span.end == b.span.end
            && a.module == b.module
            && a.name == b.name
    });
    out
}

/// The extent of one top-level declaration, and of one variant inside a
/// tagged-union declaration, as the range a dependency walk reads.
///
/// A variant is its own entity, so its dependencies are the names its payload
/// writes rather than the whole union's. `UnionVariant` carries its own span,
/// which is what makes that range exact rather than a guess at where the
/// variant ends.
pub fn declaration_extent(decl: &Decl, variant: Option<&str>) -> (u32, u32) {
    if let (Some(variant), Decl::Type(t)) = (variant, decl) {
        if let TypeExpr::Union { variants, .. } = &t.body {
            if let Some(v) = variants.iter().find(|v| v.name.as_ref() == variant) {
                return (v.span.start, v.span.end);
            }
        }
    }
    let span = decl.span();
    (span.start, span.end)
}

/// [`references_at`] with each occurrence's relation beside it.
pub fn relations_at(
    module: &Module,
    resolved: &ResolvedModule,
    offset: usize,
    text: &str,
    include_decl: bool,
) -> Vec<RelatedSpan> {
    let callees = callee_name_spans(module);
    references_at(module, resolved, offset, text, include_decl)
        .into_iter()
        .map(|(start, end)| RelatedSpan {
            start,
            end,
            relation: relation_of(&callees, start, end),
        })
        .collect()
}

impl Analysis {
    /// The parsed module. See the invariant on [`Analysis`].
    fn module(&self) -> &Module {
        self.parsed.module().expect(ANALYSIS_INVARIANT)
    }

    /// The resolution table. See the invariant on [`Analysis`].
    fn resolution(&self) -> &ResolvedModule {
        self.resolved.resolved().expect(ANALYSIS_INVARIANT)
    }

    /// The span-keyed type table.
    fn type_map(&self) -> &TypeMap {
        self.types.type_map()
    }

    /// See [`hover_at`]: the single-file reading, without the cross-module
    /// half. Only the tests below call it. Both servers go through
    /// [`hover_in`], which runs this reading first and then the one that needs
    /// the project, so a position this answers answers the same there.
    #[cfg(test)]
    pub fn hover(&self, text: &str, offset: usize) -> Option<String> {
        hover_at(
            self.module(),
            self.resolution(),
            &self.prelude,
            self.type_map(),
            text,
            offset,
        )
    }

    /// Inlay type hints: for each `let` with no written type annotation, the
    /// inferred type of its initializer, positioned just after the binding name
    /// (`let x‹: number› = 1`). Returns `(byte offset, label)` pairs. Only
    /// concrete inferences are shown; an un-inferred (`?`) or `unknown` type is
    /// skipped rather than shown as noise.
    pub fn inlay_type_hints(&self, text: &str) -> Vec<(usize, String)> {
        let _spelling = glyph_typechecker::IssueSpelling::for_module(self.resolution());
        let mut out = Vec::new();
        for decl in &self.module().items {
            let body = match decl {
                glyph_ast::Decl::Fn(f) => Some(&f.body),
                glyph_ast::Decl::Component(c) => Some(&c.body),
                _ => None,
            };
            if let Some(b) = body {
                self.block_inlay_hints(b, text, &mut out);
            }
        }
        out
    }

    fn block_inlay_hints(&self, block: &glyph_ast::Block, text: &str, out: &mut Vec<(usize, String)>) {
        for stmt in &block.stmts {
            match stmt {
                glyph_ast::Stmt::Let(l) if l.ty.is_none() => match &l.binding {
                    glyph_ast::LetBinding::Name(name) => {
                        // The type the binding has, after every widening
                        // rule (`let xs = [1, 2]` is `Array<number>`, `let s =
                        // "a"` is `string`), the one each read of the name is
                        // checked against; the initializer's own type when
                        // the checker recorded none.
                        let ty = match self.type_map().let_binding(l.span) {
                            Some(t) => hint_text(t),
                            None => self.type_of_exact(l.value.span()),
                        };
                        if let Some(ty) = ty {
                            if let Some(pos) = let_name_end(text, l, name) {
                                out.push((pos, format!(": {ty}")));
                            }
                        }
                    }
                    // D48: one hint per name, after the name, with the type the
                    // checker gave that element. A name whose element only
                    // `tsc` can see (an npm tuple) has none and shows none.
                    glyph_ast::LetBinding::Pattern(p) => {
                        for (_, span) in p.bindings() {
                            if let Some(ty) = self.type_of_exact(span) {
                                out.push((span.end as usize, format!(": {ty}")));
                            }
                        }
                    }
                },
                glyph_ast::Stmt::For(f) => self.block_inlay_hints(&f.body, text, out),
                glyph_ast::Stmt::Loop(l) => self.block_inlay_hints(&l.body, text, out),
                _ => {}
            }
        }
    }

    /// The rendered type recorded exactly for `span` (the initializer), skipping
    /// the not-yet-inferred `?` placeholder and the uninformative `unknown`.
    fn type_of_exact(&self, span: glyph_ast::Span) -> Option<String> {
        for (sp, ty) in self.type_map().iter() {
            if sp.start == span.start && sp.end == span.end {
                if let Some(d) = hint_text(ty) {
                    return Some(d);
                }
            }
        }
        None
    }

    /// See [`definition_at`].
    pub fn definition(&self, offset: usize, text: &str) -> Option<Definition> {
        definition_at(self.resolution(), text, offset)
    }

    /// See [`references_at`].
    pub fn references(&self, offset: usize, text: &str, include_decl: bool) -> Vec<(u32, u32)> {
        references_at(self.module(), self.resolution(), offset, text, include_decl)
    }

    /// See [`rename_edits_at`].
    pub fn rename_edits(
        &self,
        offset: usize,
        text: &str,
        new_name: &str,
    ) -> Result<Vec<(u32, u32)>, RenameError> {
        rename_edits_at(self.module(), self.resolution(), offset, text, new_name)
    }

    /// The prelude name bound at `offset`, when the position is on one.
    ///
    /// Separate from [`symbol_target_at`], which answers `None` for a prelude
    /// reference and is read by rename and by go-to-definition. Only the
    /// surfaces that key a prelude name to the stdlib module declaring it
    /// (G231) ask this, and the id is read through the prelude this analysis
    /// resolved against rather than a freshly built one.
    pub fn prelude_name_at(&self, offset: usize) -> Option<&str> {
        match innermost_ref(self.resolution(), offset)? {
            ResolvedRef::Prelude(id) => {
                Some(self.prelude.table.get(id)?.name.as_ref())
            }
            ResolvedRef::Module(_) | ResolvedRef::Local(_) => None,
        }
    }

    /// See [`symbol_target_at`].
    pub fn symbol_target(
        &self,
        offset: usize,
        text: &str,
        this_module: &str,
    ) -> Option<SymbolTarget> {
        symbol_target_at(self.module(), self.resolution(), offset, text, this_module)
    }

    /// See [`unscanned_pattern_sites`].
    pub fn unscanned_pattern_sites(
        &self,
        this_module: &str,
        sym_module: &str,
        name: &str,
        text: &str,
    ) -> Vec<(u32, u32)> {
        unscanned_pattern_sites(self.resolution(), this_module, sym_module, name, text)
    }

    /// See [`global_occurrences_in`].
    pub fn global_occurrences(
        &self,
        this_module: &str,
        sym_module: &str,
        name: &str,
        text: &str,
        include_decl: bool,
    ) -> Vec<(u32, u32)> {
        global_occurrences_in(
            self.module(),
            self.resolution(),
            this_module,
            sym_module,
            name,
            text,
            include_decl,
        )
    }

    /// The document outline: this module's top-level declarations, with a tagged
    /// union's variant constructors nested as children. Used for the editor
    /// outline, breadcrumbs, and the symbol picker.
    pub fn document_symbols(&self) -> Vec<OutlineSymbol> {
        module_outline(self.module())
    }

    /// Completion candidates: Glyph keywords, this module's top-level
    /// declarations (and a union's variant constructors), and the prelude names.
    /// A flat list the editor filters by the typed prefix; member completion
    /// (after `.`) is a later increment.
    pub fn completions(&self) -> Vec<Completion> {
        let mut out = base_completions();

        for decl in &self.module().items {
            match decl {
                Decl::Fn(f) => out.push(Completion {
                    label: f.name.to_string(),
                    tag: CompletionTag::Function,
                }),
                Decl::Component(c) => out.push(Completion {
                    label: c.name.to_string(),
                    tag: CompletionTag::Function,
                }),
                Decl::Const(c) => out.push(Completion {
                    label: c.name.to_string(),
                    tag: CompletionTag::Value,
                }),
                Decl::Type(t) => {
                    out.push(Completion {
                        label: t.name.to_string(),
                        tag: CompletionTag::Type,
                    });
                    // A tagged union's variants are constructors in value scope.
                    if let TypeExpr::Union { variants, .. } = &t.body {
                        for v in variants {
                            out.push(Completion {
                                label: v.name.to_string(),
                                tag: CompletionTag::Variant,
                            });
                        }
                    }
                }
                Decl::Interface(i) => out.push(Completion {
                    label: i.name.to_string(),
                    tag: CompletionTag::Type,
                }),
                Decl::Import(_) => {}
            }
        }

        out
    }
}

/// A type as an inlay hint shows it, or `None` for one not worth showing.
/// A pending value (D51) is labeled in words without the backticks its hover
/// and diagnostics quote it with, so the hint does not read as a misquoted
/// type. An un-inferred (`?`) or `unknown` type is skipped.
fn hint_text(ty: &Ty) -> Option<String> {
    let d = match ty {
        Ty::Pending(inner) => format!("pending {}", display_ty(inner)),
        other => display_ty(other),
    };
    (d != "?" && d != "unknown" && !d.is_empty()).then_some(d)
}

/// The byte offset just after a `let` binding's name, where an inlay type hint
/// sits. Locates the name in the source between `let` and the initializer.
fn let_name_end(text: &str, l: &glyph_ast::LetStmt, name: &glyph_ast::Ident) -> Option<usize> {
    let start = l.span.start as usize;
    let vs = l.value.span().start as usize;
    let head = text.get(start..vs)?;
    let name = name.as_ref();
    let rel = head.rfind(name)?;
    Some(start + rel + name.len())
}

/// The top-level outline of a parsed module (used for both per-file document
/// symbols and the workspace symbol index). A tagged union's variants nest as
/// children.
pub fn module_outline(module: &glyph_ast::Module) -> Vec<OutlineSymbol> {
    let mut out = Vec::new();
    for decl in &module.items {
        let sym = match decl {
            Decl::Fn(f) => OutlineSymbol {
                name: f.name.to_string(),
                kind: OutlineKind::Function,
                span: (f.span.start, f.span.end),
                children: Vec::new(),
            },
            Decl::Component(c) => OutlineSymbol {
                name: c.name.to_string(),
                kind: OutlineKind::Function,
                span: (c.span.start, c.span.end),
                children: Vec::new(),
            },
            Decl::Const(c) => OutlineSymbol {
                name: c.name.to_string(),
                kind: OutlineKind::Constant,
                span: (c.span.start, c.span.end),
                children: Vec::new(),
            },
            Decl::Type(t) => {
                let children = match &t.body {
                    TypeExpr::Union { variants, .. } => variants
                        .iter()
                        .map(|v| OutlineSymbol {
                            name: v.name.to_string(),
                            kind: OutlineKind::Variant,
                            span: (v.span.start, v.span.end),
                            children: Vec::new(),
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                OutlineSymbol {
                    name: t.name.to_string(),
                    kind: OutlineKind::Type,
                    span: (t.span.start, t.span.end),
                    children,
                }
            }
            Decl::Interface(i) => OutlineSymbol {
                name: i.name.to_string(),
                kind: OutlineKind::Type,
                span: (i.span.start, i.span.end),
                children: Vec::new(),
            },
            Decl::Import(_) => continue,
        };
        out.push(sym);
    }
    out
}

/// Parse `text` and return its top-level outline, or an empty list if it does
/// not parse. Parse-only (no resolve/typecheck) — fast enough to run over every
/// file for the workspace symbol index.
pub fn outline_of(text: &str) -> Vec<OutlineSymbol> {
    glyph_parser::parse(text)
        .map(|m| module_outline(&m))
        .unwrap_or_default()
}

/// Keyword and prelude completions, independent of any document. The server
/// falls back to these when the open file does not parse — exactly when
/// completion is most useful (mid-edit).
pub fn base_completions() -> Vec<Completion> {
    let mut out: Vec<Completion> = KEYWORDS
        .iter()
        .map(|k| Completion {
            label: (*k).to_string(),
            tag: CompletionTag::Keyword,
        })
        .collect();

    // Prelude names (`Result`, `Ok`, `Option`, `string`, `print`, …). Tag by a
    // light case heuristic: the prelude tagged-union constructors are variants,
    // other uppercase-initial names are types, the rest values.
    for name in build_prelude().by_name.keys() {
        let s = name.as_ref();
        let tag = if matches!(s, "Ok" | "Err" | "Some" | "None") {
            CompletionTag::Variant
        } else if s.chars().next().is_some_and(|c| c.is_uppercase()) {
            CompletionTag::Type
        } else {
            CompletionTag::Value
        };
        out.push(Completion {
            label: s.to_string(),
            tag,
        });
    }
    out
}

#[cfg(test)]
fn resolve_diag(e: &glyph_resolver::ResolveError, module: &Module) -> GlyphDiagnostic {
    GlyphDiagnostic {
        start: e.span().start,
        end: e.span().end,
        message: with_help(format!("{e}"), e.help().as_deref()),
        code: e.code().to_string(),
        decl_name: enclosing_decl_name(module, e.span().start),
        // A resolve error is about a name, not about a union's variant set.
        union: None,
        missing_variants: None,
    }
}

#[cfg(test)]
fn with_help(message: String, help: Option<&str>) -> String {
    match help {
        Some(h) => format!("{message}\n{h}"),
        None => message,
    }
}

/// The bare name of the top-level declaration whose span contains `offset`,
/// or `None` when no top-level declaration contains it (an offset on the
/// `module` line itself, or inside an import, which re-binds another
/// module's name rather than declaring one of its own).
///
/// This is the only copy of the attribution rule. `glyph check --json` walks
/// the same AST for the same answer (`glyph-cli`'s `diagnostic::entity_id`),
/// and when the walk lived in two places the two surfaces drifted (G180). The
/// name comes back bare: the module half is the caller's, because each caller
/// counts it from a root only it knows.
/// Whether the top-level declaration named `name` in `module` is an `extern_ts`
/// escape, and which position it is written in.
///
/// The question is not what the declaration is called or where it lives. It is
/// whether the compiler holds a shape for it. `type Row =
/// extern_ts("z.infer<typeof s>")` is a declaration this project owns, keyed
/// under its own module and resolved like any other, and behind the name there
/// is a raw TypeScript string that no Glyph pass reads: `tsc` checks every use
/// of it and Glyph's own checker sees `unknown` with no descriptor. The same
/// holds for the expression form, `const handle =
/// extern_ts("globalThis.user")`, which is the identical escape in the other
/// position.
///
/// `None` means the declaration is ordinary, or that `module` declares no
/// top-level `name` at all. The caller distinguishes those two, because it is
/// the one that knows whether the name was supposed to be there.
pub fn extern_ts_escape(module: &Module, name: &str) -> Option<ExternEscape> {
    module.items.iter().find_map(|item| {
        if item.name().map(|n| n.as_ref() != name).unwrap_or(true) {
            return None;
        }
        match item {
            Decl::Type(t) => matches!(t.body, TypeExpr::Extern { .. }).then_some(ExternEscape::Type),
            Decl::Const(c) => {
                matches!(c.value, Expr::Extern { .. }).then_some(ExternEscape::Value)
            }
            _ => None,
        }
    })
}

/// Which position an `extern_ts` escape is written in. Both are the same hole
/// in the same place; they read differently in an answer, so the answer says
/// which one it found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternEscape {
    /// `type X = extern_ts("<raw TypeScript type>")`, emitted verbatim as the
    /// TypeScript type and opaque to Glyph's checker.
    Type,
    /// `const x = extern_ts("<raw TypeScript expression>")`, typed `unknown` at
    /// the Glyph seam.
    Value,
}

impl ExternEscape {
    /// How the escape reads in an answer, as a noun phrase a sentence can
    /// carry.
    pub fn describe(self) -> &'static str {
        match self {
            ExternEscape::Type => "its definition is an `extern_ts` type escape, so the raw \
                                   TypeScript inside it is what `tsc` checks and Glyph's own \
                                   checker holds no shape for it",
            ExternEscape::Value => "its value is an `extern_ts` expression escape, typed \
                                    `unknown` at the Glyph seam, so the raw TypeScript inside \
                                    it is what `tsc` checks",
        }
    }
}

pub fn enclosing_decl_name(module: &Module, offset: u32) -> Option<String> {
    module.items.iter().find_map(|item| {
        let span = item.span();
        if span.start <= offset && offset < span.end {
            item.name().map(|name| name.to_string())
        } else {
            None
        }
    })
}

/// Maps byte offsets to LSP line/character positions. `character` is counted in
/// UTF-16 code units, as the LSP spec requires by default.
pub struct LineIndex {
    /// Byte offset of the start of each line (line 0 starts at 0).
    line_starts: Vec<usize>,
}

impl LineIndex {
    pub fn new(text: &str) -> Self {
        let mut line_starts = vec![0usize];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(i + 1);
            }
        }
        LineIndex { line_starts }
    }

    /// `(line, character)` for a byte `offset` into `text`, both zero-based;
    /// `character` is a UTF-16 code-unit count from the line start.
    pub fn position(&self, text: &str, offset: usize) -> (u32, u32) {
        let line = match self.line_starts.binary_search(&offset) {
            Ok(l) => l,
            Err(l) => l.saturating_sub(1),
        };
        let line_start = self.line_starts[line];
        let character = text
            .get(line_start..offset.min(text.len()))
            .map_or(0, |s| s.encode_utf16().count());
        (line as u32, character as u32)
    }

    /// The byte offset of LSP position `(line, character)` in `text`, where
    /// `character` is a UTF-16 code-unit count. The inverse of `position`, used
    /// to map a hover/definition request to a source offset.
    pub fn offset(&self, text: &str, line: u32, character: u32) -> usize {
        let line = line as usize;
        let Some(&line_start) = self.line_starts.get(line) else {
            return text.len();
        };
        let mut utf16 = 0u32;
        let mut byte = line_start;
        for ch in text[line_start..].chars() {
            if utf16 >= character || ch == '\n' {
                break;
            }
            utf16 += ch.len_utf16() as u32;
            byte += ch.len_utf8();
        }
        byte
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_program_has_no_diagnostics() {
        let diags = analyze("module x\nfn f() -> number {\n  return 1\n}\n");
        assert!(diags.is_empty(), "{:?}", diags.iter().map(|d| &d.message).collect::<Vec<_>>());
    }

    #[test]
    fn parse_error_is_reported_with_code() {
        // `let mut` is not valid Glyph; the parser reports it.
        let diags = analyze("module x\nfn f() -> number {\n  let mut x = 1\n  return x\n}\n");
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code, "E0002");
    }

    #[test]
    fn type_error_is_reported() {
        // A field typo is caught by the typechecker (E0210).
        let diags = analyze("module x\ntype U = { name: string }\nfn f(u: U) -> string {\n  return u.naem\n}\n");
        assert!(diags.iter().any(|d| d.code == "E0210"), "{:?}", diags.iter().map(|d| &d.code).collect::<Vec<_>>());
    }

    /// G256 in the editor: an import of a `std/` module that does not exist
    /// is E0104 here as it is under `glyph check`, and a real one is not.
    #[test]
    fn an_import_of_a_missing_std_module_is_e0104() {
        let diags = analyze("module x\nimport std/zzznope { thing }\npub fn f() -> void {\n  thing()\n}\n");
        assert!(diags.iter().any(|d| d.code == "E0104"), "{:?}", diags.iter().map(|d| &d.code).collect::<Vec<_>>());
        let diags = analyze("module x\nimport std/dom\npub fn f() -> string {\n  return dom.title()\n}\n");
        assert!(diags.is_empty(), "{:?}", diags.iter().map(|d| &d.message).collect::<Vec<_>>());
    }

    #[test]
    fn line_index_maps_offsets() {
        let text = "ab\ncde\nf";
        let idx = LineIndex::new(text);
        assert_eq!(idx.position(text, 0), (0, 0));
        assert_eq!(idx.position(text, 1), (0, 1));
        assert_eq!(idx.position(text, 3), (1, 0)); // start of line 1 ("cde")
        assert_eq!(idx.position(text, 5), (1, 2));
        assert_eq!(idx.position(text, 7), (2, 0)); // "f"
    }

    /// G435: hover, definition and diagnostics inside a `${}` land on the
    /// text they name, after an earlier interpolation, an escape, `\${`,
    /// non-ASCII text and a line break, and their UTF-16 positions agree.
    #[test]
    fn positions_inside_an_interpolation_land_on_their_text() {
        let text = "module x\n\
            type B = { nick: string, }\n\
            fn f(b: B, count: number) -> string {\n  \
            return \"\u{e9}\u{1F600} \\\" \\${x} ${b.nick}\nnext ${count} ${b.nik}\"\n}\n";
        let a = analyze_full(text).expect("parses");
        let count = text.rfind("count}").unwrap();
        assert_eq!(a.hover(text, count), Some("number".to_string()));
        // One byte earlier is the `{`, which belongs to the string.
        assert_eq!(a.hover(text, count - 1), Some("string".to_string()));
        assert_eq!(a.hover(text, count + 4), Some("number".to_string()));
        assert_eq!(a.hover(text, count + 5), Some("string".to_string()));
        let decl = text.find("count:").unwrap() as u32;
        match a.definition(count, text) {
            Some(Definition::Here(s, _)) => assert_eq!(s, decl),
            _ => panic!("no definition in this file for `count`"),
        }
        let diags = analyze(text);
        let typo = diags.iter().find(|d| d.code == "E0210").expect("the E0210");
        assert_eq!(&text[typo.start as usize..typo.end as usize], "b.nik");
        let idx = LineIndex::new(text);
        let (line, character) = idx.position(text, typo.start as usize);
        assert_eq!((line, character), (4, 16));
        assert_eq!(idx.offset(text, line, character), typo.start as usize);
        let nick = text.find("b.nick}").unwrap();
        let (line, character) = idx.position(text, nick);
        assert_eq!((line, character), (3, 25), "the emoji counts two UTF-16 units");
        assert_eq!(idx.offset(text, line, character), nick);
    }

    #[test]
    fn hover_shows_expression_type() {
        let text = "module x\nfn f() -> number {\n  let n = 41\n  return n\n}\n";
        let a = analyze_full(text).expect("parses");
        let off = text.find("41").unwrap();
        assert_eq!(a.hover(text, off), Some("int".to_string()));
    }

    /// G644 (D95): in a module with its own `Issue`, hover names the prelude
    /// one `schema.Issue`, and in a module without one it stays `Issue`.
    #[test]
    fn hover_names_the_prelude_issue_schema_issue_beside_a_local_one() {
        let text = "module x\nimport std/json\nimport std/schema\npub type Issue = { id: string }\n\
            pub fn f(t: string) -> number {\n  let r = json.parse<Array<Issue>>(t)\n  return match r {\n    Ok(xs) => xs.length,\n    Err(es) => es.length,\n  }\n}\n";
        let a = analyze_full(text).expect("parses");
        let at = text.find("let r").unwrap() + "let ".len();
        assert_eq!(
            a.hover(text, at),
            Some("Result<Array<Issue>, Array<schema.Issue>>".to_string())
        );

        let text = "module x\nimport std/json\npub type User = { id: string }\n\
            pub fn f(t: string) -> number {\n  let r = json.parse<Array<User>>(t)\n  return match r {\n    Ok(xs) => xs.length,\n    Err(es) => es.length,\n  }\n}\n";
        let a = analyze_full(text).expect("parses");
        let at = text.find("let r").unwrap() + "let ".len();
        assert_eq!(a.hover(text, at), Some("Result<Array<User>, Array<Issue>>".to_string()));
    }

    /// D51: an un-awaited call to an async function hovers as the pending
    /// value it is, and the same call under `await` as the value it produces.
    /// A binding of the pending call answers the same at its name.
    #[test]
    fn hover_shows_a_pending_value_and_what_await_makes_of_it() {
        let text = "module x\n\
            async fn load() -> number {\n  return 1\n}\n\
            async fn f() -> number {\n  let p = load()\n  let n = await load()\n  let m = await p\n  return n + m\n}\n";
        let a = analyze_full(text).expect("parses");
        let pending_call = text.find("load()\n  let n").unwrap() + "load".len();
        assert_eq!(a.hover(text, pending_call), Some("a pending `number`".to_string()));
        let awaited = text.find("await load()").unwrap();
        assert_eq!(a.hover(text, awaited), Some("number".to_string()));
        let binding = text.find("let p").unwrap() + "let ".len();
        assert_eq!(a.hover(text, binding), Some("a pending `number`".to_string()));
    }

    /// Record 130 and D55: an omitted lambda annotation takes the type its
    /// position supplies, so `p` passed where `fn(number) -> U` is expected
    /// hovers `number`. With no type from its position it is "not typed
    /// here", and hover says so in a note rather than answering nothing,
    /// which an agent could not tell from a failed query (record 134). A
    /// written `unknown` is the declared `unknown` whatever the position
    /// expects. Before D55 the first `p` hovered the note too.
    #[test]
    fn hover_tells_an_omitted_lambda_annotation_from_a_written_unknown() {
        let text = "module x\nimport std/array\npub fn f(xs: Array<number>) -> Array<number> {\n  let a = array.map(xs, fn(p) -> number { return p })\n  let g = fn(r) -> number { return r }\n  return array.map(a, fn(q: unknown) -> number { return g(q) })\n}\n";
        let a = analyze_full(text).expect("parses");
        let contextual = text.find("return p").unwrap() + 7;
        assert_eq!(a.hover(text, contextual), Some("number".to_string()));
        let omitted = text.find("return r").unwrap() + 7;
        assert_eq!(a.hover(text, omitted), Some(OMITTED_LAMBDA_PARAM_NOTE.to_string()));
        let written = text.find("g(q)").unwrap() + 2;
        assert_eq!(a.hover(text, written), Some("unknown".to_string()));
    }

    /// Record 143, item 3: a parameter typed by a built-in method's callback
    /// slot hovers the receiver's element type, as one passed to the
    /// function spelling does.
    #[test]
    fn hover_shows_the_type_a_method_callback_gives_its_parameter() {
        let text = "module x\nimport std/array\ntype User = { name: string, }\npub fn f(us: Array<User>) -> number {\n  let a = us.map(fn(u) -> string { return u.name })\n  let b = array.map(us, fn(v) -> string { return v.name })\n  return a.length + array.len(b)\n}\n";
        let a = analyze_full(text).expect("parses");
        let method = text.find("return u.name").unwrap() + 7;
        assert_eq!(a.hover(text, method), Some("User".to_string()));
        let function = text.find("return v.name").unwrap() + 7;
        assert_eq!(a.hover(text, function), Some("User".to_string()));
    }

    /// Record 146: both bindings of a loop over a declared `unknown` are the
    /// declared `unknown`, index included, and hover says so. They were open
    /// before, so hover on `i` answered nothing while `tsc` read `any`.
    #[test]
    fn hover_shows_unknown_bindings_of_a_loop_over_unknown() {
        let text = "module x\npub fn walk(v: unknown) -> number {\n  let n = 0\n  for i, x in v {\n    let a = i\n    let b = x\n    mut n = n + 1\n  }\n  return n\n}\n";
        let a = analyze_full(text).expect("parses");
        let index = text.find("= i").unwrap() + 2;
        assert_eq!(a.hover(text, index), Some("unknown".to_string()));
        let item = text.find("= x").unwrap() + 2;
        assert_eq!(a.hover(text, item), Some("unknown".to_string()));
    }

    /// G774: inside an `is int` arm the scrutinee hovers `int`, the type
    /// the arm's check proves and the type `check` gives it there.
    #[test]
    fn hover_shows_int_inside_an_is_int_arm() {
        let text = "module x\npub fn f(raw: unknown) -> int {\n  return match raw {\n    is int => raw + 1,\n    else => 0,\n  }\n}\n";
        let a = analyze_full(text).expect("parses");
        let inside = text.find("raw + 1").unwrap();
        assert_eq!(a.hover(text, inside), Some("int".to_string()));
    }

    /// Record 134, B1: a name a closure reassigns is not narrowed, so hover
    /// inside the arm shows its declared type.
    #[test]
    fn hover_does_not_narrow_a_name_a_closure_reassigns() {
        let text = "module x\ntype User = { name: string, }\npub fn g(v0: unknown) -> string {\n  let v = v0\n  let set = fn() -> void { mut v = 5 }\n  return match v { is User => v.name, else => \"none\", }\n}\n";
        let a = analyze_full(text).expect("parses");
        let inside = text.find("v.name").unwrap();
        assert_eq!(a.hover(text, inside), Some("unknown".to_string()));
    }

    /// F3 (record 130): inside an `is T` arm the scrutinee has type `T`, the
    /// type the emitted check establishes; outside the arm it keeps its own.
    /// It used to hover `unknown` everywhere, inside the arm included.
    #[test]
    fn hover_narrows_a_scrutinee_inside_an_is_arm() {
        let text = "module x\npub fn b(v: unknown) -> number {\n  let w = v\n  return match v { is number => v + 1, else => 0, }\n}\n";
        let a = analyze_full(text).expect("parses");
        let inside = text.find("v + 1").unwrap();
        assert_eq!(a.hover(text, inside), Some("number".to_string()));
        let before = text.find("= v").unwrap() + 2;
        assert_eq!(a.hover(text, before), Some("unknown".to_string()));
        let scrutinee = text.find("match v").unwrap() + 6;
        assert_eq!(a.hover(text, scrutinee), Some("unknown".to_string()));
    }

    /// The file the agent-surface audit probed, cut down to the positions
    /// hover used to answer `null` at.
    const HOVER_SRC: &str = "module orders\n\
        \n\
        pub type OrderStatus =\n\
        \x20 | Pending\n\
        \x20 | Paid({ transaction_id: string })\n\
        \n\
        pub type Order = {\n\
        \x20 id: string,\n\
        \x20 status: OrderStatus,\n\
        }\n\
        \n\
        pub interface Describable {\n\
        \x20 fn describe() -> string\n\
        }\n\
        \n\
        pub fn create(id: string) -> Order {\n\
        \x20 let o: Order = {\n\
        \x20   id: id,\n\
        \x20   status: Pending,\n\
        \x20 }\n\
        \x20 return o\n\
        }\n";

    /// Hover `into` bytes past the start of the first occurrence of `needle`.
    fn hover_at_text(text: &str, needle: &str, into: usize) -> Option<String> {
        let a = analyze_full(text).expect("parses");
        let at = text.find(needle).expect("needle") + into;
        a.hover(text, at)
    }

    /// G735 (record 311a): a `match` whose scrutinee is an undecided call
    /// still lowers and is counted against the union its arms name, but that
    /// union is not the call's type, so hover on the call answers nothing.
    /// Seed 236 programs 3760 and 4718, G735's ambient hand program, and
    /// G816's `wrap(1)` inside a match.
    #[test]
    fn hover_on_an_undecided_scrutinee_does_not_answer_the_arms_union() {
        let head = "module m\n\
            type Shape = Circle(number) | Empty\n\
            type Box<T> = { v: T }\n\
            type LooseArr = extern_ts(\"any[]\")\n\
            const S: string = \"s\"\n\
            fn loose_arr() -> LooseArr {\n  return extern_ts(\"[]\")\n}\n";
        let arms = "{\n    Circle(k) => 0,\n    Empty => 1,\n  }\n  return 1\n}\n";
        let programs = [
            format!("{head}fn g<T, U: T>(p0: Box<T>, p1: U) -> T {{\n  return extern_ts(\"undefined as any\")\n}}\n\
                     pub fn site() -> number {{\n  let r = match g({{ v: Circle(2), }}, {{ name: \"x\", n: 2, }}) {arms}"),
            format!("{head}fn g<T: unknown, U: T>(p0: Nullable<T>, p1: Box<U>) -> U {{\n  return extern_ts(\"undefined as any\")\n}}\n\
                     pub fn site() -> number {{\n  let r = match g(S, {{ v: true, }}) {arms}"),
            format!("{head}fn g<T>(p0: T) -> T {{\n  return p0\n}}\n\
                     pub fn site() -> number {{\n  let r = match g(loose_arr()) {arms}"),
            format!("{head}fn g<A, B>(a: A) -> B {{\n  return extern_ts(\"a as unknown as B\")\n}}\n\
                     pub fn site() -> number {{\n  let r = match g(1) {arms}"),
        ];
        for src in &programs {
            assert_eq!(hover_at_text(src, "match g(", 7), None, "{src}");
        }
    }

    #[test]
    fn hover_answers_at_a_declaration_name() {
        assert_eq!(
            hover_at_text(HOVER_SRC, "OrderStatus", 0),
            Some("Pending | Paid({ transaction_id: string })".to_string())
        );
        assert_eq!(
            hover_at_text(HOVER_SRC, "Order = {", 0),
            Some("{ id: string, status: OrderStatus }".to_string())
        );
        assert_eq!(
            hover_at_text(HOVER_SRC, "create", 0),
            Some("fn(string) -> Order".to_string())
        );
    }

    /// D19 gives a component an implied JSX-returning body, so one written
    /// without `-> Component` hovers as returning the prelude `Component`,
    /// exactly as the annotated spelling does. It used to hover as `-> void`,
    /// the reading a plain unannotated `fn` keeps.
    #[test]
    fn hover_on_an_unannotated_component_reads_component() {
        let src = "module ui\n\
            pub type Props = { label: string }\n\
            pub component Button(props: Props) {\n\
            \x20 return <button>{props.label}</button>\n\
            }\n\
            pub component Card(props: Props) -> Component {\n\
            \x20 return <div>{props.label}</div>\n\
            }\n\
            pub fn tick() {\n\
            \x20 print(\"x\")\n\
            }\n";
        assert_eq!(
            hover_at_text(src, "Button", 0),
            Some("fn(Props) -> Component".to_string())
        );
        assert_eq!(
            hover_at_text(src, "Card", 0),
            Some("fn(Props) -> Component".to_string())
        );
        assert_eq!(hover_at_text(src, "tick", 0), Some("fn() -> void".to_string()));
    }

    /// An interface has no lowered form of its own, so it hovers as the record
    /// shape a value satisfying it carries. `null` here was the whole reason
    /// an interface's members were reachable from nowhere.
    #[test]
    fn hover_answers_at_an_interface_name() {
        assert_eq!(
            hover_at_text(HOVER_SRC, "Describable", 0),
            Some("{ describe: fn() -> string }".to_string())
        );
    }

    #[test]
    fn hover_answers_at_a_parameter_and_a_written_annotation() {
        // The parameter's own name, which the checker's expression table does
        // not hold.
        assert_eq!(
            hover_at_text(HOVER_SRC, "create(id: string)", 7),
            Some("string".to_string())
        );
        // The return annotation.
        assert_eq!(
            hover_at_text(HOVER_SRC, "-> Order {", 3),
            Some("Order".to_string())
        );
    }

    /// A variant hovers as the syntax that constructs it, not as the union it
    /// sits in: `Paid` alone is what an agent writes, and writing it without
    /// the payload is the error this closes.
    #[test]
    fn hover_answers_at_a_variant_with_its_construction_syntax() {
        assert_eq!(
            hover_at_text(HOVER_SRC, "Paid(", 0),
            Some("Paid({ transaction_id: string })".to_string())
        );
        assert_eq!(
            hover_at_text(HOVER_SRC, "Pending", 0),
            Some("Pending".to_string())
        );
        // The same variant used in an expression is a value, and hovers as
        // that value's type: since 0.1.255 a constructor is typed as the
        // function it lowers to, and a nullary one as its union (G344).
        assert_eq!(
            hover_at_text(HOVER_SRC, "status: Pending", 8),
            Some("OrderStatus".to_string())
        );
    }

    #[test]
    fn hover_answers_at_a_local_bindings_definition() {
        assert_eq!(
            hover_at_text(HOVER_SRC, "let o: Order", 4),
            Some("Order".to_string())
        );
    }

    /// An unannotated `const` hovers as the type its uses are checked
    /// against (G433): a string literal standing as the whole value keeps its
    /// literal type, and a literal inside an array widens.
    #[test]
    fn hover_reads_an_unannotated_consts_type() {
        let text = "module k\npub const LIMIT: int = 10\npub const NAMED = \"x\"\npub const NAMES = [\"x\"]\n";
        assert_eq!(
            hover_at_text(text, "LIMIT", 0),
            Some("int".to_string())
        );
        assert_eq!(hover_at_text(text, "NAMED", 0), Some("\"x\"".to_string()));
        assert_eq!(
            hover_at_text(text, "NAMES", 0),
            Some("Array<string>".to_string())
        );
    }

    #[test]
    fn hover_stays_null_where_nothing_resolves() {
        let text = "module x\nfn f() -> number {\n  return 1\n}\n";
        let a = analyze_full(text).expect("parses");
        assert_eq!(a.hover(text, text.find("module").unwrap()), None);
    }

    #[test]
    fn goto_definition_resolves_a_module_call() {
        let text = "module x\nfn helper() -> number {\n  return 1\n}\nfn main() -> number {\n  return helper()\n}\n";
        let a = analyze_full(text).expect("parses");
        let call = text.rfind("helper").unwrap(); // the call site
        match a.definition(call, text).expect("resolves") {
            Definition::Here(start, _) => {
                assert!(start < call as u32, "def at {start} should precede call at {call}");
            }
            Definition::InModule { .. } => panic!("a same-file call should resolve Here"),
        }
    }

    /// One consumer of `ui` under `import ui as u`, naming its declarations in
    /// value position, type position, and both tags of an element.
    const ALIASED_MEMBERS: &str = "module main\n\nimport ui as u\n\n\
        pub fn pick(p: u.Props) -> string {\n  let _b = u.Button\n  return p.label\n}\n\n\
        pub component App() {\n  return <u.Button label=\"x\">t</u.Button>\n}\n";

    /// G249: the member half of `ns.Name` is a use of `Name` declared in `ns`,
    /// which is what `import ui { Name }` makes the bare name. Before the fix
    /// the value and element positions answered `None`, and the type position
    /// answered the `import` line, because the resolution table's entry for a
    /// qualified type spans the whole path and names the namespace.
    #[test]
    fn goto_definition_reads_a_namespace_member_out_of_its_module() {
        let text = ALIASED_MEMBERS;
        let a = analyze_full(text).expect("parses");
        for (needle, skip, want) in [
            ("u.Props", 2, "Props"),
            ("u.Button\n", 2, "Button"),
            ("<u.Button", 3, "Button"),
            ("</u.Button", 4, "Button"),
        ] {
            let at = text.find(needle).unwrap() + skip;
            match a.definition(at, text) {
                Some(Definition::InModule { module_path, name }) => {
                    assert_eq!((module_path.as_str(), name.as_str()), ("ui", want), "at {needle}");
                }
                Some(Definition::Here(s, _)) => panic!("{needle}: answered this file at {s}"),
                None => panic!("{needle}: answered nothing"),
            }
        }
    }

    /// The base segment is the namespace binding, not a member: it answers the
    /// import that binds it, and the member lookup above must not reach it.
    #[test]
    fn goto_definition_on_the_namespace_answers_its_import() {
        let text = ALIASED_MEMBERS;
        let a = analyze_full(text).expect("parses");
        let import = text.find("import ui as u").unwrap() as u32;
        for needle in ["u.Props", "u.Button\n", "<u.Button"] {
            let at = text.find(needle).unwrap() + usize::from(needle.starts_with('<'));
            assert!(
                matches!(a.definition(at, text), Some(Definition::Here(s, _)) if s == import),
                "{needle}: the base segment did not answer its import"
            );
        }
    }

    /// The identity half of the same fix: a member in type position is keyed
    /// by the declaration it names. It was `None`, so `glyph_definition` had
    /// no entity there and `glyph_references` by position answered no edges.
    #[test]
    fn a_namespace_member_in_type_position_is_keyed_by_its_declaration() {
        let text = ALIASED_MEMBERS;
        let a = analyze_full(text).expect("parses");
        for (needle, want) in [("u.Props", "Props"), ("u.Button\n", "Button")] {
            let at = text.find(needle).unwrap() + 2;
            assert_eq!(
                a.symbol_target(at, text, "main"),
                Some(SymbolTarget::Global {
                    module: "ui".to_string(),
                    name: want.to_string(),
                }),
                "at {needle}"
            );
        }
    }

    #[test]
    fn completions_include_keywords_decls_and_prelude() {
        let a = analyze_full(
            "module x\ntype Color = Red | Blue\nfn paint() -> number {\n  return 1\n}\n",
        )
        .expect("parses");
        let labels: Vec<String> = a.completions().into_iter().map(|c| c.label).collect();
        for want in ["fn", "paint", "Color", "Red", "Result", "Ok"] {
            assert!(labels.iter().any(|l| l == want), "missing {want} in {labels:?}");
        }
    }

    #[test]
    fn document_symbols_list_decls_and_nested_variants() {
        let a = analyze_full(
            "module x\ntype Color = Red | Blue\nfn paint() -> number {\n  return 1\n}\nconst N = 5\n",
        )
        .expect("parses");
        let syms = a.document_symbols();
        let names: Vec<&str> = syms.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"Color") && names.contains(&"paint") && names.contains(&"N"), "{names:?}");
        let color = syms.iter().find(|s| s.name == "Color").unwrap();
        let kids: Vec<&str> = color.children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(kids, ["Red", "Blue"]);
    }

    #[test]
    fn base_completions_have_keywords_and_prelude() {
        let labels: Vec<String> = base_completions().into_iter().map(|c| c.label).collect();
        assert!(labels.iter().any(|l| l == "match"));
        assert!(labels.iter().any(|l| l == "Option"));
    }

    #[test]
    fn offset_is_inverse_of_position() {
        let text = "ab\ncde\nf";
        let idx = LineIndex::new(text);
        assert_eq!(idx.offset(text, 0, 0), 0);
        assert_eq!(idx.offset(text, 1, 2), 5); // 'e' in "cde"
        // round-trip
        let (l, c) = idx.position(text, 5);
        assert_eq!(idx.offset(text, l, c), 5);
    }

    fn spans_text<'a>(text: &'a str, spans: &[(u32, u32)]) -> Vec<&'a str> {
        spans
            .iter()
            .map(|(s, e)| &text[*s as usize..*e as usize])
            .collect()
    }

    #[test]
    fn references_finds_a_local_from_its_uses_and_declaration() {
        let text =
            "module x\nfn f() -> number {\n  let count = 1\n  return count + count\n}\n";
        let a = analyze_full(text).expect("parses");
        // From a use site: declaration + both uses.
        let use1 = text.rfind("count").unwrap();
        let refs = a.references(use1, text, true);
        assert_eq!(refs.len(), 3, "{:?}", spans_text(text, &refs));
        assert!(spans_text(text, &refs).iter().all(|s| *s == "count"));
        // Without the declaration: only the two uses.
        assert_eq!(a.references(use1, text, false).len(), 2);
    }

    #[test]
    fn references_works_from_the_definition_name() {
        let text =
            "module x\nfn f() -> number {\n  let count = 1\n  return count + count\n}\n";
        let a = analyze_full(text).expect("parses");
        let def = text.find("count").unwrap(); // the `let count` binding site
        assert_eq!(a.references(def, text, true).len(), 3);
    }

    #[test]
    fn references_finds_a_module_function_uses_and_declaration() {
        let text = "module x\nfn helper() -> number {\n  return 1\n}\nfn main() -> number {\n  return helper() + helper()\n}\n";
        let a = analyze_full(text).expect("parses");
        let def = text.find("helper").unwrap(); // declaration name
        let refs = a.references(def, text, true);
        assert_eq!(refs.len(), 3, "decl + two calls: {:?}", spans_text(text, &refs));
        assert!(spans_text(text, &refs).iter().all(|s| *s == "helper"));
    }

    #[test]
    fn rename_a_local_edits_every_occurrence() {
        let text = "module x\nfn f() -> number {\n  let count = 1\n  return count + count\n}\n";
        let a = analyze_full(text).expect("parses");
        let def = text.find("count").unwrap();
        let edits = a.rename_edits(def, text, "total").expect("renameable");
        assert_eq!(edits.len(), 3);
        assert!(spans_text(text, &edits).iter().all(|s| *s == "count"));
    }

    #[test]
    fn rename_refuses_module_level_declarations() {
        let text = "module x\nfn helper() -> number {\n  return 1\n}\n";
        let a = analyze_full(text).expect("parses");
        let def = text.find("helper").unwrap();
        assert_eq!(
            a.rename_edits(def, text, "helper2"),
            Err(RenameError::ModuleLevelUnsupported)
        );
    }

    #[test]
    fn rename_rejects_keywords_and_bad_identifiers() {
        let text = "module x\nfn f() -> number {\n  let count = 1\n  return count\n}\n";
        let a = analyze_full(text).expect("parses");
        let def = text.find("count").unwrap();
        assert_eq!(
            a.rename_edits(def, text, "match"),
            Err(RenameError::ReservedKeyword)
        );
        assert_eq!(
            a.rename_edits(def, text, "2bad"),
            Err(RenameError::InvalidIdentifier)
        );
    }

    #[test]
    fn global_occurrences_in_the_defining_module() {
        let text = "module a\nfn foo() -> number {\n  return 1\n}\nfn bar() -> number {\n  return foo() + foo()\n}\n";
        let an = analyze_full(text).expect("parses");
        // Declaration + two calls, all named `foo`.
        let occ = an.global_occurrences("a", "a", "foo", text, true);
        assert_eq!(occ.len(), 3, "{:?}", spans_text(text, &occ));
        assert!(spans_text(text, &occ).iter().all(|s| *s == "foo"));
        // The declaration itself resolves to a global target.
        let def = text.find("foo").unwrap();
        assert_eq!(
            an.symbol_target(def, text, "a"),
            Some(SymbolTarget::Global {
                module: "a".to_string(),
                name: "foo".to_string()
            })
        );
    }

    #[test]
    fn global_occurrences_in_an_importing_module() {
        let text =
            "module b\nimport a { foo }\nfn use_it() -> number {\n  return foo() + foo()\n}\n";
        let an = analyze_full(text).expect("parses");
        // The import binding token + two uses = 3, keyed to a's `foo`.
        let occ = an.global_occurrences("b", "a", "foo", text, true);
        assert_eq!(occ.len(), 3, "{:?}", spans_text(text, &occ));
        assert!(spans_text(text, &occ).iter().all(|s| *s == "foo"));
        // A use resolves to the same global identity as the declaration in `a`.
        let use1 = text.rfind("foo").unwrap();
        assert_eq!(
            an.symbol_target(use1, text, "b"),
            Some(SymbolTarget::Global {
                module: "a".to_string(),
                name: "foo".to_string()
            })
        );
    }

    /// G809. Each segment of a constructor pattern is an occurrence at its own
    /// token, whichever way the path is spelled, and the whole pattern is not.
    #[test]
    fn every_segment_of_a_match_arm_is_an_occurrence_at_its_token() {
        let text = "module b\nimport st as q\nimport st { St }\n\
                    fn f(s: q.St) -> int {\n  return match s {\n    q.\n      // split\n      Done(d) => d.n,\n    \
                    St.Open => 0,\n  }\n}\n";
        let an = analyze_full(text).expect("parses");
        let done = an.global_occurrences("b", "st", "Done", text, true);
        assert_eq!(spans_text(text, &done), ["Done"], "{done:?}");
        let open = an.global_occurrences("b", "st", "Open", text, true);
        assert_eq!(spans_text(text, &open), ["Open"], "{open:?}");
        // `St` in `St.Open` is the union, at its own token, beside the import
        // token and the parameter annotation.
        let st = an.global_occurrences("b", "st", "St", text, true);
        assert_eq!(spans_text(text, &st), ["St", "St", "St"], "{st:?}");
        // The cursor on `Done` addresses the variant, not the namespace.
        assert_eq!(
            an.symbol_target(text.find("Done").unwrap(), text, "b"),
            Some(SymbolTarget::Global { module: "st".to_string(), name: "Done".to_string() })
        );
        assert!(an.unscanned_pattern_sites("b", "st", "Done", text).is_empty());
    }

    /// G809. A path whose text does not read as `segment.segment` fails closed:
    /// it is named as an unscanned site and never reported at a guessed range.
    #[test]
    fn a_pattern_path_that_does_not_scan_is_named_not_dropped() {
        let text = "module b\nimport st as q\nfn f(s: q.St) -> int {\n  \
                    return match s {\n    q.Done(d) => d.n,\n    else => 0,\n  }\n}\n";
        let an = analyze_full(text).expect("parses");
        // The same bytes with the variant's name changed under the parse.
        let skewed = text.replace("q.Done(d)", "q.Dxne(d)");
        assert!(an.global_occurrences("b", "st", "Done", &skewed, false).is_empty());
        let unscanned = an.unscanned_pattern_sites("b", "st", "Done", &skewed);
        assert_eq!(spans_text(&skewed, &unscanned), ["q.Dxne(d)"]);
    }

    #[test]
    fn workspace_rename_spans_defining_and_importing_modules() {
        // The composition the server performs: resolve the target in one module,
        // then collect occurrences from every module.
        let a_text = "module a\nfn foo() -> number {\n  return 1\n}\n";
        let b_text = "module b\nimport a { foo }\nfn use_it() -> number {\n  return foo()\n}\n";
        let a = analyze_full(a_text).expect("a parses");
        let b = analyze_full(b_text).expect("b parses");

        let def = a_text.find("foo").unwrap();
        let SymbolTarget::Global { module, name } =
            a.symbol_target(def, a_text, "a").expect("a global symbol")
        else {
            panic!("declaration should be a global symbol");
        };

        let in_a = a.global_occurrences("a", &module, &name, a_text, true);
        let in_b = b.global_occurrences("b", &module, &name, b_text, true);
        // a: the declaration only. b: the import binding + one use.
        assert_eq!(in_a.len(), 1, "{:?}", spans_text(a_text, &in_a));
        assert_eq!(in_b.len(), 2, "{:?}", spans_text(b_text, &in_b));
        assert!(spans_text(a_text, &in_a)
            .iter()
            .chain(spans_text(b_text, &in_b).iter())
            .all(|s| *s == "foo"));
    }

    /// The rename half of the same relation, under the other import spelling.
    ///
    /// The server builds a workspace edit out of exactly these spans. A
    /// qualified use it does not report is a rename that leaves the project
    /// uncompilable, and a qualified use reported as the whole `a.foo` is one
    /// that renames the namespace along with the name.
    ///
    /// Both positions are here because the resolver records them through two
    /// different walks: `a.Row` in an annotation and `a.foo` in an expression.
    #[test]
    fn workspace_rename_reaches_namespace_qualified_uses() {
        let a_text =
            "module a\npub type Row = { n: number, }\npub fn foo() -> number {\n  return 1\n}\n";
        let b_text =
            "module b\nimport a\nfn use_it(r: a.Row) -> number {\n  return a.foo() + r.n\n}\n";
        let a = analyze_full(a_text).expect("a parses");
        let b = analyze_full(b_text).expect("b parses");

        let in_b = b.global_occurrences("b", "a", "foo", b_text, true);
        assert_eq!(spans_text(b_text, &in_b), vec!["foo"], "the qualified call");
        let rows = b.global_occurrences("b", "a", "Row", b_text, true);
        assert_eq!(spans_text(b_text, &rows), vec!["Row"], "the qualified annotation");

        // The declaring module is unaffected by how anyone imports it.
        let in_a = a.global_occurrences("a", "a", "foo", a_text, true);
        assert_eq!(spans_text(a_text, &in_a), vec!["foo"]);

        // `import a` names a module, not `foo`, so it is not one of the sites.
        // Reporting it would put the namespace into a rename of the name.
        assert_eq!(in_b.len(), 1, "{:?}", spans_text(b_text, &in_b));

        // And the use addresses the declaration, so asking from either end of
        // the edge gives one answer.
        let at_call = b_text.find("a.foo").unwrap() + 2;
        assert_eq!(
            b.symbol_target(at_call, b_text, "b"),
            Some(SymbolTarget::Global {
                module: "a".to_string(),
                name: "foo".to_string()
            })
        );
    }

    /// `text` with every span in `spans` overwritten by `new`, which is the
    /// edit the server's workspace rename sends for one file.
    fn renamed(text: &str, spans: &[(u32, u32)], new: &str) -> String {
        let mut out = text.to_string();
        let mut spans = spans.to_vec();
        spans.sort_unstable();
        for (s, e) in spans.into_iter().rev() {
            out.replace_range(s as usize..e as usize, new);
        }
        out
    }

    /// G244: a component element is a use of the component under every
    /// import spelling, and a rename rewrites it under every one.
    ///
    /// The named spelling's element used to be keyed by the whole element, so
    /// its occurrence was `<Button label="go" />` entire and a rename wrote
    /// the new name over the attributes. The namespace spellings were not
    /// recorded at all, so a rename left `<ui.Button>` naming a component
    /// that no longer existed. A closing tag spells the name a second time and
    /// is rewritten with the opening one, or the element stops parsing.
    #[test]
    fn workspace_rename_rewrites_a_component_element_under_every_import_spelling() {
        let ui = "module ui\npub component Button(props: { label: string, }) {\n  return <button>{props.label}</button>\n}\n";
        let cases = [
            (
                "module main\nimport ui { Button }\npub component App() {\n  return <Button label=\"go\" />\n}\n",
                "module main\nimport ui { Action }\npub component App() {\n  return <Action label=\"go\" />\n}\n",
            ),
            (
                "module main\nimport ui { Button }\npub component App() {\n  return <Button label=\"go\">hi</Button>\n}\n",
                "module main\nimport ui { Action }\npub component App() {\n  return <Action label=\"go\">hi</Action>\n}\n",
            ),
            (
                "module main\nimport ui\npub component App() {\n  return <ui.Button label=\"go\" />\n}\n",
                "module main\nimport ui\npub component App() {\n  return <ui.Action label=\"go\" />\n}\n",
            ),
            (
                "module main\nimport ui\npub component App() {\n  return <ui.Button label=\"go\">hi</ui.Button>\n}\n",
                "module main\nimport ui\npub component App() {\n  return <ui.Action label=\"go\">hi</ui.Action>\n}\n",
            ),
            (
                "module main\nimport ui as u\npub component App() {\n  return <u.Button label=\"go\" />\n}\n",
                "module main\nimport ui as u\npub component App() {\n  return <u.Action label=\"go\" />\n}\n",
            ),
            (
                "module main\nimport ui as u\npub component App() {\n  return <div><u.Button label=\"go\">hi</u.Button></div>\n}\n",
                "module main\nimport ui as u\npub component App() {\n  return <div><u.Action label=\"go\">hi</u.Action></div>\n}\n",
            ),
        ];
        let defining = analyze_full(ui).expect("ui parses");
        let in_ui = defining.global_occurrences("ui", "ui", "Button", ui, true);
        assert_eq!(spans_text(ui, &in_ui), vec!["Button"]);

        for (before, after) in cases {
            let an = analyze_full(before).expect("main parses");
            let occ = an.global_occurrences("main", "ui", "Button", before, true);
            assert!(
                spans_text(before, &occ).iter().all(|s| *s == "Button"),
                "an occurrence wider than the name in {before:?}: {:?}",
                spans_text(before, &occ)
            );
            assert_eq!(renamed(before, &occ, "Action"), after, "renaming in {before:?}");

            // The rename can start from the element as well as from the
            // declaration, and both ends address the one declaration.
            for at in before.match_indices("Button").map(|(i, _)| i + 1) {
                assert_eq!(
                    an.symbol_target(at, before, "main"),
                    Some(SymbolTarget::Global {
                        module: "ui".to_string(),
                        name: "Button".to_string()
                    }),
                    "the target at byte {at} of {before:?}"
                );
            }
        }
    }

    #[test]
    fn global_occurrences_covers_union_variants() {
        let text = "module a\ntype Color = Red | Blue\nfn pick() -> Color {\n  return Red\n}\n";
        let an = analyze_full(text).expect("parses");
        // The variant definition in the union + one use.
        let occ = an.global_occurrences("a", "a", "Red", text, true);
        assert_eq!(occ.len(), 2, "{:?}", spans_text(text, &occ));
        assert!(spans_text(text, &occ).iter().all(|s| *s == "Red"));
    }

    #[test]
    fn line_index_counts_utf16() {
        // A non-BMP char (😀) is two UTF-16 code units.
        let text = "a😀b";
        let idx = LineIndex::new(text);
        // byte offset of 'b' is 1 (a) + 4 (😀) = 5; expect character 3 (1 + 2).
        assert_eq!(idx.position(text, 5), (0, 3));
    }

    /// G181: the annotation sits before the keyword the declaration's span
    /// starts at, so the containment walk finds nothing for it. The checker
    /// knew the declaration when it raised the error; the LSP diagnostic must
    /// carry that name rather than report the site as belonging to nothing.
    #[test]
    fn decl_name_names_the_declaration_an_annotation_decorates() {
        let text = "module x\n\n@puer\nfn f() -> number {\n  return 1\n}\n";
        let diags = analyze(text);
        let d = diags
            .iter()
            .find(|d| d.code == "E0221")
            .expect("E0221 emitted");
        assert_eq!(d.decl_name.as_deref(), Some("f"));
    }

    /// G195: the same fields `glyph check --json` carries, on the surface the
    /// editor and the MCP tools read. An agent that gets E0200 from
    /// `glyph_diagnostics` needs the union's name to ask `glyph_variants`
    /// which other sites match on it, and until now the only way to it was a
    /// regex over the message.
    #[test]
    fn a_non_exhaustive_match_carries_its_union_and_its_missing_variants() {
        let text = "module billing\n\n\
            type PaymentResult =\n  | Settled\n  | Failed\n  | Pending\n\n\
            fn settle(r: PaymentResult) -> string {\n\
            \x20 return match r {\n    Settled => \"s\",\n    Failed => \"f\",\n  }\n\
            }\n";
        let diags = analyze(text);
        let d = diags
            .iter()
            .find(|d| d.code == "E0200")
            .expect("E0200 emitted");
        assert_eq!(
            d.union,
            Some(DiagnosticDecl::Local {
                name: "PaymentResult".to_string()
            })
        );
        assert_eq!(
            d.missing_variants.as_deref(),
            Some(["Pending".to_string()].as_slice())
        );
        // The caller supplies the module half, exactly as it does for
        // `decl_name`, and the two then agree.
        assert_eq!(d.decl_name.as_deref(), Some("settle"));
        assert_eq!(
            d.union.as_ref().unwrap().declaration("app/billing"),
            Some("app/billing::PaymentResult".to_string())
        );
    }

    /// A prelude union is declared by the stdlib module the prelude re-exports
    /// it from, so it has an address: `std/result::Result` (G231). Reported,
    /// not invented: that module is what `import std/result { Result }`
    /// resolves through and what the emitter writes the import from.
    #[test]
    fn a_prelude_unions_gap_keys_under_its_stdlib_module() {
        let text = "module x\n\n\
            import std/result { Ok, Err }\n\n\
            fn f(r: Result<number, string>) -> number {\n\
            \x20 return match r {\n    Ok(n) => n,\n  }\n\
            }\n";
        let diags = analyze(text);
        let d = diags
            .iter()
            .find(|d| d.code == "E0200")
            .expect("E0200 emitted");
        let union = d.union.as_ref().expect("E0200 names a union");
        assert_eq!(union.name(), "Result");
        assert_eq!(union.module("x"), Some("std/result"));
        assert_eq!(
            union.declaration("x"),
            Some("std/result::Result".to_string())
        );
    }

    /// A diagnostic about no union answers nothing for either field. An
    /// invented attribution is worse than an absent one.
    #[test]
    fn a_diagnostic_about_no_union_carries_neither_field() {
        let text = "module x\n\ntype Account = { email: string }\n\n\
            fn f(a: Account) -> string {\n  return a.emial\n}\n";
        let diags = analyze(text);
        let d = diags
            .iter()
            .find(|d| d.code == "E0210")
            .expect("E0210 emitted");
        assert_eq!(d.union, None);
        assert_eq!(d.missing_variants, None);
    }
}
