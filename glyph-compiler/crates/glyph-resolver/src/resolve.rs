//! Intra-module name resolution.
//!
//! Walks every expression and pattern in a `Module`, mapping each identifier
//! reference to either a local binding, a module-level symbol, an imported
//! symbol, or a prelude built-in. Produces a `ResolvedModule` that owns:
//! - the original `ModuleSymbols` (top-level symbol table)
//! - a `ResolutionMap` keyed by ident span → `ResolvedRef`
//!
//! Local scopes (function parameters, `let`s inside blocks, match-arm
//! bindings, for-loop bindings, lambda params) are managed via a stack of
//! `IndexMap<Ident, LocalId>` frames during the walk. Locals are not interned
//! into the symbol table — they're transient and don't need stable ids
//! beyond the walk itself.
//!
//! Cross-module resolution (imports → foreign module exports) is deferred to
//! week 2 day 3+. In this slice, an `ImportNamed` symbol resolves "in the
//! local module" (the importing module knows the name exists); the
//! typechecker doesn't yet check the target export.

use indexmap::{IndexMap, IndexSet};

use glyph_ast::{
    jsx_member_name, ArrayElem, Block, Decl, Expr, GenericParam, Ident, JsxAttr, JsxChild,
    JsxElement, JsxKind, LetBinding, MatchArmBody, Module, ModulePath, ObjectField, Param, Pattern,
    Span, Stmt,
    TemplatePart, TypeExpr,
};

use crate::collect::ModuleSymbols;
use crate::error::ResolveError;
use crate::prelude::Prelude;
use crate::symbol::{PreludeKind, SymbolId, SymbolKind};

/// What a name resolved to. Stored once per ident reference (keyed by the
/// reference span, not the definition span).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedRef {
    /// Module-level symbol — top-level decl, or import.
    Module(SymbolId),
    /// Prelude built-in.
    Prelude(SymbolId),
    /// A local binding introduced by the function body: param, `let`, `mut`,
    /// match binding, `for` binding, lambda param. The `u32` is the binding's
    /// definition-site span start — stable for the lifetime of the AST.
    Local(u32),
}

/// A type written as `ns.Name`, where `ns` is a namespace import
/// (`import catalog`) or an aliased one (`import catalog as c`). Collected
/// during the walk because this is the only pass that visits every type
/// annotation in a module; the export check itself needs a `ModuleGraph`, which
/// lives a stage later (`verify_qualified_type_refs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QualifiedTypeRef {
    /// The path of the module `ns` was imported from.
    pub module: ModulePath,
    /// The second segment: the name being read out of that module.
    pub name: Ident,
    /// The whole `ns.Name` path, for the diagnostic.
    pub span: Span,
    /// The path is a JSX closing tag (`</ui.Button>`), which spells its
    /// opening tag's name a second time. It is an occurrence of the name like
    /// any other, so references and rename see it, and the export check skips
    /// it: the opening tag already holds the element to the rule, and one
    /// unexported name is one diagnostic.
    pub closing_tag: bool,
}

/// A constructor pattern's path as written: `Done(d)`, `q.Done(d)`,
/// `q.St.Open`, `St.Done(d)`. Recorded for every `Pattern::Constructor` at any
/// depth, so a tool can name each segment of the path. The head keeps its
/// resolution keyed on `span`, and nothing the checker or the emitter reads
/// comes from this list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternPath {
    /// The segments in source order, one or more.
    pub segments: Vec<Ident>,
    /// The whole pattern, arguments included. It starts at the first segment.
    pub span: Span,
}

/// The output of `resolve_module`: the symbol table + a span-indexed
/// resolution map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedModule {
    pub symbols: ModuleSymbols,
    pub resolutions: ResolutionMap,
    /// Every `ns.Name` type annotation reached through a namespace import, in
    /// source order. Checked against the target module's export set by
    /// `verify_qualified_type_refs`, so `import catalog` + `catalog.Secret` on a
    /// non-`pub` type reports the same E0105 the named spelling reports.
    pub qualified_type_refs: Vec<QualifiedTypeRef>,
    /// Every constructor pattern's path, in source order (G809). Read by the
    /// references index, which reports each segment at its own token.
    pub pattern_paths: Vec<PatternPath>,
    /// Every bare type name that resolved to a namespace, alias or default
    /// import whose name spells a prelude type: `string` under `import
    /// std/string`. The checker reads such an annotation as the prelude type
    /// (G225), so it is not a use of the import, and the unused-import lint
    /// skips these spans (G825).
    pub prelude_type_spellings: Vec<Span>,
}

impl ResolvedModule {
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ResolutionMap {
    by_span: IndexMap<(u32, u32), ResolvedRef>,
}

impl ResolutionMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, span: Span, r: ResolvedRef) {
        self.by_span.insert((span.start, span.end), r);
    }

    pub fn get(&self, span: Span) -> Option<ResolvedRef> {
        self.by_span.get(&(span.start, span.end)).copied()
    }

    pub fn len(&self) -> usize {
        self.by_span.len()
    }

    /// Whether the map holds nothing. Paired with `len` so a caller can ask
    /// the question directly rather than comparing a count to zero.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Iterate over every recorded resolution. Used by tests and by the
    /// typechecker, which needs to know "what each name in scope actually
    /// pointed at."
    pub fn iter(&self) -> impl Iterator<Item = (Span, ResolvedRef)> + '_ {
        self.by_span
            .iter()
            .map(|((s, e), v)| (Span::new(*s, *e), *v))
    }
}

/// Resolve every identifier reference in `module`. Local bindings are scoped
/// per function body; top-level decls and imports use `symbols`; everything
/// else falls through to `prelude`.
///
/// Returns the resolved module plus any errors encountered. Errors do not
/// abort the walk — the resolver records `Unresolved` references and keeps
/// going, so a single pass reports every unresolved name at once.
pub fn resolve_module(
    module: &Module,
    symbols: ModuleSymbols,
    prelude: &Prelude,
) -> (ResolvedModule, Vec<ResolveError>) {
    let mut walker = Resolver {
        symbols: &symbols,
        prelude,
        scopes: Vec::new(),
        pending: Vec::new(),
        fn_depth: 0,
        resolutions: ResolutionMap::new(),
        errors: Vec::new(),
        qualified_type_refs: Vec::new(),
        pattern_paths: Vec::new(),
        prelude_type_spellings: Vec::new(),
        let_defs: IndexSet::new(),
        param_defs: IndexSet::new(),
        body_scopes: Vec::new(),
    };

    for item in &module.items {
        walker.walk_decl(item);
    }

    let Resolver {
        resolutions,
        errors,
        qualified_type_refs,
        pattern_paths,
        prelude_type_spellings,
        ..
    } = walker;
    (
        ResolvedModule {
            symbols,
            resolutions,
            qualified_type_refs,
            pattern_paths,
            prelude_type_spellings,
        },
        errors,
    )
}

// ============================================================================
// JSX classifier
// ============================================================================

/// Whether a bare ident used in constructor position (a `Pattern::Ident`
/// arm head) is constructor-shaped: PascalCase names (`Idle`, `Ok`, `None`)
/// denote a union variant and must resolve as a reference; lowercase or
/// underscore-led names (`x`, `_rest`) are fresh bindings. Same capitalization
/// rule the JSX classifier uses to tell a `<Component>` from an intrinsic tag.
fn is_constructor_shaped(name: &Ident) -> bool {
    name.as_ref()
        .chars()
        .next()
        .map(|c| c.is_ascii_uppercase())
        .unwrap_or(false)
}

fn find_expr_attr<'a>(attrs: &'a [JsxAttr], name: &str) -> Option<&'a Expr> {
    attrs.iter().find_map(|a| match a {
        JsxAttr::Expr { name: n, value, .. } if n.as_ref() == name => Some(value),
        _ => None,
    })
}

fn first_positional(attrs: &[JsxAttr]) -> Option<(&Ident, Span)> {
    attrs.iter().find_map(|a| match a {
        JsxAttr::Positional { name, span } => Some((name, *span)),
        _ => None,
    })
}

// ============================================================================
// Walker
// ============================================================================

struct Resolver<'a> {
    symbols: &'a ModuleSymbols,
    prelude: &'a Prelude,
    /// Stack of local scopes. Each scope maps name → defining-site span start.
    scopes: Vec<IndexMap<Ident, u32>>,
    /// Per-block `let` bindings that have been *seen* but not yet initialized:
    /// name → (defining-site span start, the function nesting depth of the block
    /// that declares it). A reference reaches one of these only from deeper
    /// inside a nested function, which is how `let a = fn() { b() }` before
    /// `let b` resolves while a direct `let a = b` stays an error (G92).
    pending: Vec<IndexMap<Ident, (u32, u32)>>,
    /// How many function bodies enclose the walker right now. A lambda body is
    /// depth+1 relative to the block that holds its `let`.
    fn_depth: u32,
    resolutions: ResolutionMap,
    errors: Vec<ResolveError>,
    qualified_type_refs: Vec<QualifiedTypeRef>,
    pattern_paths: Vec<PatternPath>,
    prelude_type_spellings: Vec<Span>,
    /// The definition-site key of every name a `let` binds, so a second
    /// `let` of a name is told apart from a `let` beside a match arm's
    /// pattern binding, which shares the arm's scope (G929).
    let_defs: IndexSet<u32>,
    /// The definition-site key of every parameter of a `fn`, a `component`
    /// or a lambda (G935).
    param_defs: IndexSet<u32>,
    /// For each callable being walked, innermost last, the index in `scopes`
    /// its body's top block takes: a `let` there that binds a parameter's
    /// name is E0100 (G935).
    body_scopes: Vec<usize>,
}

impl Resolver<'_> {
    fn push_scope(&mut self) {
        self.scopes.push(IndexMap::new());
        self.pending.push(IndexMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
        self.pending.pop();
    }

    /// A `let` this block declares further down. Visible only from inside a
    /// nested function body, where by the time it runs the binding exists.
    fn bind_pending(&mut self, name: Ident, def_span: Span) {
        let depth = self.fn_depth;
        if let Some(top) = self.pending.last_mut() {
            top.insert(name, (def_span.start, depth));
        }
    }

    /// A forward reference that is legal because it is written inside a function
    /// that cannot run before the binding is initialized. Returns the defining
    /// span start, matching `lookup_local`.
    fn lookup_pending(&self, name: &str) -> Option<u32> {
        for scope in self.pending.iter().rev() {
            if let Some(&(start, declared_at)) = scope.get(name) {
                return (self.fn_depth > declared_at).then_some(start);
            }
        }
        None
    }

    fn bind_local(&mut self, name: Ident, def_span: Span) {
        // A local binding (param, generic, `let`, `for`/match binding, lambda
        // param) also emits a TS binding identifier, so a TS reserved word is
        // illegal here too (D: stricter than TS). Report but still bind, so
        // downstream references resolve and don't pile on unresolved-name noise.
        if crate::reserved::is_reserved_ts_word(name.as_ref()) {
            self.errors.push(ResolveError::ReservedWordName {
                name: name.to_string(),
                span: def_span,
            });
        }
        // G643: a parameter, type parameter, `let`, `for` or pattern binding
        // that begins with `__` collides with the emitter's own locals
        // (`__issues`, `__v`, the depth parameter).
        if crate::reserved::is_compiler_reserved_name(name.as_ref()) {
            self.errors.push(ResolveError::CompilerReservedName {
                name: name.to_string(),
                span: def_span,
            });
        }
        if let Some(top) = self.scopes.last_mut() {
            top.insert(name, def_span.start);
        }
    }

    /// E0100 when a `let` in this block already binds `name` (G929), or
    /// binds the name of a match arm's pattern binding in the arm's block or
    /// of a parameter in its callable's top block (G935). The emitter writes
    /// each pair in one JavaScript scope, which `tsc` refuses (TS2451,
    /// TS2300). A loop binding binds in a scope of its own, and a `let` in an
    /// inner block shadows. `_` discards and binds nothing.
    fn refuse_second_let(&mut self, name: &Ident, span: Span) {
        if name.as_ref() == "_" {
            return;
        }
        let earlier = self.scopes.last().and_then(|top| top.get(name).copied());
        match earlier {
            Some(d) if self.let_defs.contains(&d) => {
                self.errors.push(ResolveError::DuplicateLet {
                    name: name.to_string(),
                    span,
                });
                return;
            }
            // The only other names a block's own scope holds are a match
            // arm's pattern bindings, which share the arm block's scope.
            Some(_) => {
                self.errors.push(ResolveError::LetRebindsBinding {
                    name: name.to_string(),
                    kind: "match arm's pattern",
                    span,
                });
                return;
            }
            None => {}
        }
        let top = self.scopes.len().wrapping_sub(1);
        if self.body_scopes.last() == Some(&top) && top > 0 {
            let param = self.scopes[top - 1].get(name).copied();
            if param.is_some_and(|d| self.param_defs.contains(&d)) {
                self.errors.push(ResolveError::LetRebindsBinding {
                    name: name.to_string(),
                    kind: "parameter",
                    span,
                });
            }
        }
    }

    fn lookup_local(&self, name: &str) -> Option<u32> {
        for scope in self.scopes.iter().rev() {
            if let Some(start) = scope.get(name).copied() {
                return Some(start);
            }
        }
        None
    }

    /// Whether `name`, as the object of a member read, would reach only a
    /// prelude type that shares its name with a standard-library module the
    /// module does not import: `string` in `string.from(1)` with no `import
    /// std/string`, or `bigint` with no `import std/bigint`. A type is no
    /// value, so `tsc` refuses the emitted read (TS2693), and the name is
    /// refused here as any name that does not resolve is, with the import as
    /// its help (G440).
    fn is_unimported_std_namespace(&self, name: &Ident) -> bool {
        if self.lookup_local(name).or_else(|| self.lookup_pending(name)).is_some()
            || self.symbols.lookup(name).is_some()
        {
            return false;
        }
        let Some(id) = self.prelude.lookup(name) else {
            return false;
        };
        matches!(
            self.prelude.table.get(id).map(|s| &s.kind),
            Some(SymbolKind::Prelude {
                kind: PreludeKind::String | PreludeKind::BigInt
            })
        )
    }

    /// Resolve a name *reference* at `ref_span`. Records the resolution into
    /// `resolutions` and emits an unresolved-name error if no match is found.
    fn resolve_name_ref(&mut self, name: &Ident, ref_span: Span) {
        self.resolve_name_ref_ctx(name, ref_span, false);
    }

    /// As `resolve_name_ref`, but when `mut_target` is set the emitted
    /// unresolved-name error records that this name is the whole left-hand side
    /// of a `mut x = e` reassignment, so the diagnostic can offer the
    /// let-vs-mut hint (D: `mut` reassigns an existing binding; it is not
    /// `let mut`).
    fn resolve_name_ref_ctx(&mut self, name: &Ident, ref_span: Span, mut_target: bool) {
        if let Some(start) = self.lookup_local(name).or_else(|| self.lookup_pending(name)) {
            self.resolutions
                .insert(ref_span, ResolvedRef::Local(start));
            return;
        }
        if let Some(id) = self.symbols.lookup(name) {
            self.resolutions.insert(ref_span, ResolvedRef::Module(id));
            return;
        }
        if let Some(id) = self.prelude.lookup(name) {
            self.resolutions.insert(ref_span, ResolvedRef::Prelude(id));
            return;
        }
        self.errors.push(ResolveError::UnresolvedName {
            name: name.to_string(),
            span: ref_span,
            mut_target,
        });
    }

    /// Bind a declaration's type parameters in the current scope, then resolve
    /// each one's bound (G263). A bound is a type annotation like any other:
    /// `<T: Nope>` with `Nope` declared nowhere is E0103, as `tsc` reports
    /// TS2304 for the `extends Nope` it emits. Every parameter is bound before
    /// any bound is walked, so `<T, U: Array<T>>` and `<U: Array<T>, T>` both
    /// see `T`, as they do in TypeScript.
    fn bind_generics(&mut self, generics: &[GenericParam]) {
        for g in generics {
            self.bind_local(g.name.clone(), g.span);
        }
        for g in generics {
            for b in &g.bounds {
                self.walk_type_expr(b);
            }
        }
        self.refuse_circular_bounds(generics);
    }

    /// E0114 (record 184): a chain of bounds that are each a bare sibling
    /// parameter and comes back to where it started (`<T: U, U: T>`,
    /// `<T: T>`). It resolves, but to nothing, and `tsc` refuses it (TS2313).
    /// Each cycle is reported once, at the parameter of it written first.
    /// Only bare parameters chain: `<T: Cmp<T>>` is an F-bound, legal here
    /// as in TypeScript.
    fn refuse_circular_bounds(&mut self, generics: &[GenericParam]) {
        let bare_sibling = |g: &GenericParam| -> Option<usize> {
            let [TypeExpr::Path { segments, .. }] = g.bounds.as_slice() else {
                return None;
            };
            let [name] = segments.as_slice() else {
                return None;
            };
            generics.iter().position(|o| o.name == *name)
        };
        let mut reported: Vec<usize> = Vec::new();
        for start in 0..generics.len() {
            if reported.contains(&start) {
                continue;
            }
            let mut chain = vec![start];
            let mut cur = start;
            while let Some(next) = bare_sibling(&generics[cur]) {
                if next == start {
                    reported.extend(chain.iter().copied());
                    let cycle = chain
                        .iter()
                        .map(|&i| {
                            let g = &generics[i];
                            let to = bare_sibling(g).map_or("", |n| generics[n].name.as_ref());
                            format!("{}: {to}", g.name)
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    self.errors.push(ResolveError::CircularBound {
                        cycle,
                        span: generics[start].span,
                    });
                    break;
                }
                if chain.contains(&next) {
                    break;
                }
                chain.push(next);
                cur = next;
            }
        }
    }

    /// Shared body for `fn` and `component` declarations (D4 + D19): push a
    /// scope, bind generics + params, walk the signature types and the body.
    fn walk_callable(
        &mut self,
        generics: &[GenericParam],
        params: &[Param],
        return_ty: Option<&TypeExpr>,
        body: &Block,
    ) {
        self.push_scope();
        // D7 generics are in scope for the whole signature and body.
        self.bind_generics(generics);
        for p in params {
            self.bind_local(p.name.clone(), p.span);
            self.param_defs.insert(p.span.start);
            self.walk_type_expr(&p.ty);
        }
        if let Some(rt) = return_ty {
            self.walk_type_expr(rt);
        }
        self.body_scopes.push(self.scopes.len());
        self.walk_block(body);
        self.body_scopes.pop();
        self.pop_scope();
    }

    // ----- decls -----

    fn walk_decl(&mut self, decl: &Decl) {
        match decl {
            Decl::Import(_) => {}
            Decl::Fn(f) => self.walk_callable(&f.generics, &f.params, f.return_ty.as_ref(), &f.body),
            Decl::Component(c) => {
                self.walk_callable(&c.generics, &c.params, c.return_ty.as_ref(), &c.body)
            }
            Decl::Type(t) => {
                // Type-decl generic params are in scope for the body of the
                // type declaration only. `type Schema<T> = { parse: fn(...) -> Result<T, ...> }`
                // needs `T` visible inside the body.
                self.push_scope();
                self.bind_generics(&t.generics);
                self.walk_type_expr(&t.body);
                // D39: a `where` refinement predicate is resolved with `value`
                // bound (the subject being validated); other names in it resolve
                // against module scope as usual.
                if let Some(pred) = &t.refinement {
                    self.push_scope();
                    self.bind_local(glyph_ast::Ident::from("value"), t.span);
                    self.walk_expr(pred);
                    self.pop_scope();
                }
                self.pop_scope();
            }
            Decl::Const(c) => {
                if let Some(ty) = &c.ty {
                    self.walk_type_expr(ty);
                }
                // `const` bodies are module-level expressions; no function
                // scope, but expression resolution still needs to traverse
                // them. Push an empty scope so `lookup_local` finds nothing.
                self.push_scope();
                self.walk_expr(&c.value);
                self.pop_scope();
            }
            Decl::Interface(i) => {
                // Generic params are in scope for the member signatures only.
                self.push_scope();
                self.bind_generics(&i.generics);
                for m in &i.members {
                    match m {
                        glyph_ast::InterfaceMember::Method {
                            params, return_ty, ..
                        } => {
                            for p in params {
                                self.walk_type_expr(&p.ty);
                            }
                            if let Some(rt) = return_ty {
                                self.walk_type_expr(rt);
                            }
                        }
                        glyph_ast::InterfaceMember::Field(f) => self.walk_type_expr(&f.ty),
                    }
                }
                self.pop_scope();
            }
        }
    }

    // ----- blocks / stmts -----

    fn walk_block(&mut self, block: &Block) {
        // Each block gets a nested scope so `let` bindings inside don't leak.
        self.push_scope();
        // Every `let` this block will declare is registered up front as pending,
        // so a lambda written before one of them can still name it (G92). The
        // binding only becomes ordinary once its initializer has been walked, so
        // a direct forward reference stays the error it was.
        for s in &block.stmts {
            if let Stmt::Let(l) = s {
                match &l.binding {
                    LetBinding::Name(name) => self.bind_pending(name.clone(), l.span),
                    // Each name a pattern binds is pending at its own span, the
                    // key it is bound under once the initializer is walked.
                    LetBinding::Pattern(p) => {
                        for (name, span) in p.bindings() {
                            self.bind_pending(name.clone(), span);
                        }
                    }
                }
            }
        }
        for s in &block.stmts {
            self.walk_stmt(s);
        }
        self.pop_scope();
    }

    fn walk_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Let(l) => {
                if let Some(ty) = &l.ty {
                    self.walk_type_expr(ty);
                }
                self.walk_expr(&l.value);
                // Binding is visible *after* the initializer (sequential let).
                match &l.binding {
                    LetBinding::Name(name) => {
                        if let Some(top) = self.pending.last_mut() {
                            top.shift_remove(name);
                        }
                        self.refuse_second_let(name, l.span);
                        self.bind_local(name.clone(), l.span);
                        self.let_defs.insert(l.span.start);
                    }
                    // D48: each name binds at its own span, the way a match
                    // arm's pattern binds. The parser has already refused every
                    // element that would resolve as a reference.
                    LetBinding::Pattern(p) => {
                        if let Some(top) = self.pending.last_mut() {
                            for (name, _) in p.bindings() {
                                top.shift_remove(name);
                            }
                        }
                        for (name, span) in p.bindings() {
                            self.refuse_second_let(name, span);
                            self.let_defs.insert(span.start);
                        }
                        self.walk_pattern(p);
                    }
                }
            }
            Stmt::Mut(m) => match &m.kind {
                glyph_ast::MutKind::Assign { target, value } => {
                    // The target is an lvalue expression (a name or a field/index
                    // chain); walking it resolves the base binding and any index
                    // subexpressions. When the target is a *bare name*, an
                    // unresolved reference is the classic `let mut` mistake —
                    // `mut x = e` reassigns an existing binding, so tag it so the
                    // diagnostic can point at the missing preceding `let`.
                    match target {
                        Expr::Ident { name, span } => {
                            self.resolve_name_ref_ctx(name, *span, true)
                        }
                        _ => self.walk_expr(target),
                    }
                    self.walk_expr(value);
                }
                glyph_ast::MutKind::MethodCall { call } => {
                    self.walk_expr(call);
                }
            },
            Stmt::Return(r) => {
                if let Some(v) = &r.value {
                    self.walk_expr(v);
                }
            }
            Stmt::For(f) => {
                self.walk_expr(&f.iter);
                self.push_scope();
                for b in &f.bindings {
                    // Each binding carries its own def-site span (G37), so a
                    // two-binding `for k, v in ...` gives `k` and `v` distinct
                    // local-binding keys instead of collapsing onto the
                    // statement's span.
                    self.bind_local(b.name.clone(), b.span);
                }
                self.walk_block(&f.body);
                self.pop_scope();
            }
            Stmt::Loop(l) => self.walk_block(&l.body),
            Stmt::Break(_) | Stmt::Continue(_) => {}
            Stmt::Defer(d) => self.walk_expr(&d.expr),
            Stmt::Expr(e) => self.walk_expr(e),
        }
    }

    // ----- expressions -----

    fn walk_expr(&mut self, expr: &Expr) {
        match expr {
            Expr::Number { .. }
            | Expr::String { .. }
            | Expr::Bool { .. }
            | Expr::Void { .. }
            // Raw TypeScript: no Glyph names inside to resolve.
            | Expr::Extern { .. } => {}
            Expr::TemplateString { parts, .. } => {
                for p in parts {
                    if let TemplatePart::Expr { value, .. } = p {
                        self.walk_expr(value);
                    }
                }
            }
            Expr::Ident { name, span } => self.resolve_name_ref(name, *span),
            Expr::Binary { left, right, .. } => {
                self.walk_expr(left);
                self.walk_expr(right);
            }
            Expr::Unary { operand, .. } => self.walk_expr(operand),
            Expr::Postfix { operand, .. } => self.walk_expr(operand),
            Expr::Call {
                callee,
                type_args,
                args,
                ..
            }
            | Expr::New {
                callee,
                type_args,
                args,
                ..
            } => {
                self.walk_expr(callee);
                for t in type_args {
                    self.walk_type_expr(t);
                }
                for a in args {
                    self.walk_expr(a);
                }
            }
            Expr::Member { object, field, span, .. } => {
                match object.as_ref() {
                    // `string.from(1)` with no `import std/string` reads a
                    // member of the module, which is not in scope (G440). A
                    // bare `string` used as a value is the checker's to name.
                    Expr::Ident { name, span: obj_span } if self.is_unimported_std_namespace(name) => {
                        self.errors.push(ResolveError::UnresolvedName {
                            name: name.to_string(),
                            span: *obj_span,
                            mut_target: false,
                        });
                    }
                    _ => self.walk_expr(object),
                }
                // `string.repeeat(...)`: a member read out of a namespace
                // import is the same question a named import already answers
                // with E0105, and it used to reach `tsc` as a TS2339 instead,
                // so one typo had two experiences depending on import style
                // (G27). Recorded here and checked against the module's exports
                // a stage later, exactly like a qualified *type* reference.
                // Keyed on the object resolving to a module, so a local binding
                // that happens to share a namespace's name is not touched.
                if let Expr::Ident { span: obj_span, .. } = object.as_ref() {
                    self.record_qualified_ref(*obj_span, field.clone(), *span);
                }
            }
            Expr::Index { object, index, .. } => {
                self.walk_expr(object);
                self.walk_expr(index);
            }
            Expr::Await { expr, .. } => self.walk_expr(expr),
            Expr::Array { elements, .. } => {
                for e in elements {
                    match e {
                        ArrayElem::Expr(e) | ArrayElem::Spread(e) => self.walk_expr(e),
                    }
                }
            }
            Expr::Object { fields, .. } => {
                for f in fields {
                    match f {
                        ObjectField::KeyValue { value, .. } => self.walk_expr(value),
                        ObjectField::Spread { value, .. } => self.walk_expr(value),
                    }
                }
            }
            Expr::Match { scrutinee, arms, .. } => {
                self.walk_expr(scrutinee);
                for arm in arms {
                    self.push_scope();
                    self.walk_pattern(&arm.pattern);
                    match &arm.body {
                        MatchArmBody::Expr(e) => self.walk_expr(e),
                        // Pattern bindings must be visible in the block body,
                        // so we walk stmts directly instead of `walk_block`
                        // (which would push a fresh scope and hide them).
                        MatchArmBody::Block(b) => {
                            for s in &b.stmts {
                                self.walk_stmt(s);
                            }
                        }
                    }
                    self.pop_scope();
                }
            }
            Expr::Lambda {
                params,
                return_ty,
                body,
                ..
            } => {
                self.push_scope();
                for p in params {
                    self.bind_local(p.name.clone(), p.span);
                    self.param_defs.insert(p.span.start);
                    if let Some(te) = &p.ty {
                        self.walk_type_expr(te);
                    }
                }
                if let Some(rt) = return_ty {
                    self.walk_type_expr(rt);
                }
                self.fn_depth += 1;
                self.body_scopes.push(self.scopes.len());
                self.walk_block(body);
                self.body_scopes.pop();
                self.fn_depth -= 1;
                self.pop_scope();
            }
            Expr::Jsx(j) => self.walk_jsx(j),
        }
    }

    /// Record the reference a component element makes, at the name it is
    /// written with, in every tag that writes it.
    ///
    /// A plain name (`<Button>`) is a use of the binding it spells. A dotted
    /// name (`<ui.Button>`, `<Ctx.Provider>`) resolves its base segment only:
    /// the rest is property access, not a separate binding, and a dotted name
    /// is a component whatever the case of its base, so an unbound base is an
    /// unresolved name. When the base is a namespace import, the member is
    /// recorded as a qualified reference exactly as the member expression
    /// `ui.Button` records it, so the export check, references, rename and
    /// the relations read `<ui.Button>` as the same use of `ui::Button` that
    /// `<Button>` is under `import ui { Button }` (G244).
    ///
    /// Each reference is keyed by the name's own span rather than the whole
    /// element's. A reference keyed by the element covered its attributes and
    /// children, so an occurrence reported for it was the whole element, and
    /// a rename wrote the new name over all of it. The closing tag spells the
    /// name again and is recorded again, from the opening tag's resolution
    /// rather than a second lookup, so an unbound name is one diagnostic.
    fn resolve_jsx_component(&mut self, j: &JsxElement) {
        let (base, member) = match jsx_member_name(&j.name) {
            Some((base, member)) => (Ident::from(base), member.split('.').next()),
            None => (j.name.clone(), None),
        };
        let mut tags = j.tag_name_segments();
        let Some(open) = tags.next() else { return };
        let open_base = open[0];
        self.resolve_name_ref(&base, open_base);
        let resolved = self.resolutions.get(open_base);
        let every_tag = std::iter::once((false, open)).chain(tags.map(|s| (true, s)));
        for (closing_tag, segments) in every_tag {
            if closing_tag {
                if let Some(r) = resolved {
                    self.resolutions.insert(segments[0], r);
                }
            }
            // `ns.Member` is the first two segments, whatever follows them:
            // `<ui.Button.Item>` reads `Button` out of `ui`, the way the
            // member expression `ui.Button.Item` does.
            if let (Some(member), Some(&member_span)) = (member, segments.get(1)) {
                let path = segments[0].join(member_span);
                self.record_qualified_ref_in(open_base, Ident::from(member), path, closing_tag);
            }
        }
    }

    fn walk_jsx(&mut self, j: &JsxElement) {
        let kind = j.kind();
        if kind == JsxKind::Component {
            self.resolve_jsx_component(j);
        }

        // Directive bindings introduce locals scoped to the element:
        // - `<for X in={iter} ...>` — first positional attr `X` is the loop
        //   variable. `in={...}` evaluates in the *outer* scope so the
        //   iterable can't accidentally see the binding.
        // - `<case Pattern>` — the pattern is a `match` arm's pattern (D6), and
        //   binds what the arm's would, visible to the element's children.
        if kind == JsxKind::For {
            if let Some(iter_expr) = find_expr_attr(&j.attrs, "in") {
                self.walk_expr(iter_expr);
            }
        }

        self.push_scope();

        if kind == JsxKind::For {
            if let Some((name, span)) = first_positional(&j.attrs) {
                self.bind_local(name.clone(), span);
            }
        }
        // `bind={x}` on a `<case>` is refused by the checker (E0231) with the
        // pattern that replaces it. The name is still bound here, as recovery
        // only, so the case body's uses of `x` do not each add an unbound-name
        // error under the one that says what to write.
        if kind == JsxKind::Case {
            if let Some(Expr::Ident { name, span }) = find_expr_attr(&j.attrs, "bind") {
                self.bind_local(name.clone(), *span);
            }
        }

        for attr in &j.attrs {
            match attr {
                JsxAttr::String { .. } => {}
                JsxAttr::Expr { name, value, .. } => {
                    // `in` is walked above, outside the loop's scope. A
                    // `<case>`'s `bind={x}` is bound above for recovery and
                    // refused by the checker (E0231).
                    let consumed = (kind == JsxKind::For && name.as_ref() == "in")
                        || (kind == JsxKind::Case && name.as_ref() == "bind");
                    if !consumed {
                        self.walk_expr(value);
                    }
                }
                JsxAttr::Pattern { pattern, .. } => self.walk_pattern(pattern),
                JsxAttr::Positional { name, span } => {
                    if kind == JsxKind::For {
                        // Already consumed as the loop binding.
                        continue;
                    }
                    self.resolve_name_ref(name, *span);
                }
                JsxAttr::Spread { value, .. } => self.walk_expr(value),
            }
        }

        for child in &j.children {
            match child {
                JsxChild::Element(e) => self.walk_jsx(e),
                JsxChild::Expr(e) => self.walk_expr(e),
                JsxChild::Text { .. } => {}
            }
        }

        self.pop_scope();
    }

    // ----- patterns -----

    fn walk_pattern(&mut self, p: &Pattern) {
        match p {
            Pattern::Wildcard { .. } | Pattern::Else { .. } | Pattern::Literal { .. } => {}
            Pattern::Ident { name, span } => {
                // A single-segment ident pattern is ambiguous by shape: a
                // lowercase name (`x`, `_rest`) is a fresh binding; an
                // uppercase name (`Idle`, `Ok`, `None`) is a no-payload
                // constructor of the scrutinee's union. Mirror the JSX
                // `<case Variant>` path: resolve a constructor-shaped name as
                // a reference so a misspelled or unknown variant (`Loded`)
                // raises E0103 instead of being silently bound as an
                // irrefutable catch-all (which masks non-exhaustiveness and
                // misroutes variants at runtime).
                if is_constructor_shaped(name) {
                    self.resolve_name_ref(name, *span);
                } else {
                    self.bind_local(name.clone(), *span);
                }
            }
            Pattern::Constructor { path, args, span } => {
                // Constructor path: resolve the first segment as a name
                // reference (the rest is dotted lookup, handled by the
                // typechecker). E.g. `Ok(x)` resolves `Ok`; `fs.ErrorKind.NotFound`
                // resolves `fs`.
                if let Some(first) = path.first() {
                    self.resolve_name_ref(first, *span);
                }
                self.pattern_paths.push(PatternPath {
                    segments: path.clone(),
                    span: *span,
                });
                for arg in args {
                    self.walk_pattern(arg);
                }
            }
            Pattern::Object { fields, .. } => {
                for f in fields {
                    // `{ name }` binds `name`; `{ name: alias }` binds `alias`.
                    // Both bind at the *field's* span, which is the span the
                    // typechecker keys the binding's type on. A field carrying
                    // a structured sub-pattern (`{ color: Black }`,
                    // `{ left: Node({ v }) }`) walks that pattern instead, so a
                    // PascalCase name there resolves as the variant reference it
                    // is rather than shadowing the constructor with a binding.
                    match f.bound_name() {
                        Some(name) => self.bind_local(name.clone(), f.span),
                        None => {
                            if let Some(sub) = &f.pattern {
                                self.walk_pattern(sub);
                            }
                        }
                    }
                }
            }
            Pattern::Array { elements, rest, .. } => {
                for el in elements {
                    self.walk_pattern(el);
                }
                if let Some(r) = rest {
                    self.walk_pattern(r);
                }
            }
            Pattern::IsType { ty, .. } => {
                self.walk_type_expr(ty);
            }
        }
    }

    // ----- type expressions -----

    fn walk_type_expr(&mut self, te: &TypeExpr) {
        match te {
            TypeExpr::Path { segments, span } => {
                if let Some(first) = segments.first() {
                    // Single-segment paths resolve against the local module
                    // and prelude. Multi-segment paths' first segment resolves
                    // similarly; subsequent segments are members handled by
                    // the typechecker.
                    self.resolve_name_ref(first, *span);
                }
                self.note_prelude_type_spelling(segments, *span);
                self.note_qualified_type_ref(segments, *span);
            }
            TypeExpr::Generic { base, args, .. } => {
                self.walk_type_expr(base);
                for a in args {
                    self.walk_type_expr(a);
                }
            }
            TypeExpr::Fn { params, return_ty, .. } => {
                for p in params {
                    self.walk_type_expr(&p.ty);
                }
                if let Some(rt) = return_ty {
                    self.walk_type_expr(rt);
                }
            }
            TypeExpr::Record { fields, .. } => {
                for f in fields {
                    self.walk_type_expr(&f.ty);
                }
            }
            TypeExpr::Union { variants, .. } => {
                for v in variants {
                    if let Some(p) = &v.payload {
                        self.walk_type_expr(p);
                    }
                }
            }
            // The escape hatch carries raw TypeScript; there are no Glyph names
            // inside it to resolve.
            TypeExpr::Extern { .. } => {}
            // String literals carry no names to resolve.
            TypeExpr::StringLiteralUnion { .. } => {}
            // `typeof value` references a real value binding: resolve its head so
            // a `typeof` over an undefined name is an error, and the type is tied
            // to a greppable value (subsequent `.member` segments are member
            // access, checked downstream, like a value member path).
            TypeExpr::TypeOf { path, span } => {
                if let Some(first) = path.first() {
                    self.resolve_name_ref(first, *span);
                }
            }
        }
    }

    /// Record a bare type name that resolved to a namespace, alias or default
    /// import and spells a prelude type (`string` under `import std/string`).
    /// The lowerer reads it as that prelude type (G225), so the unused-import
    /// lint must not count it as a use of the import (G825). The test is the
    /// lowerer's own: the binding's kind, and the prelude knowing the name.
    fn note_prelude_type_spelling(&mut self, segments: &[Ident], span: Span) {
        let [name] = segments else {
            return;
        };
        let Some(ResolvedRef::Module(id)) = self.resolutions.get(span) else {
            return;
        };
        let Some(sym) = self.symbols.table.get(id) else {
            return;
        };
        if matches!(
            sym.kind,
            SymbolKind::ImportNamespace { .. }
                | SymbolKind::ImportAlias { .. }
                | SymbolKind::ImportDefault { .. }
        ) && self.prelude.lookup(name).is_some()
        {
            self.prelude_type_spellings.push(span);
        }
    }

    /// Record a `ns.Name` type annotation whose head is a namespace import, so
    /// the export check a stage later can hold it to the same rule
    /// `import ns { Name }` is held to. Called from `walk_type_expr`, the one
    /// traversal that reaches every annotation in a module, which is why the
    /// two spellings cannot end up covering different sets of positions.
    fn note_qualified_type_ref(&mut self, segments: &[Ident], span: Span) {
        if segments.len() != 2 {
            return;
        }
        let Some(ResolvedRef::Module(id)) = self.resolutions.get(span) else {
            return;
        };
        let Some(sym) = self.symbols.table.get(id) else {
            return;
        };
        let (SymbolKind::ImportNamespace { path } | SymbolKind::ImportAlias { path, .. }) =
            &sym.kind
        else {
            return;
        };
        self.qualified_type_refs.push(QualifiedTypeRef {
            module: path.clone(),
            name: segments[1].clone(),
            span,
            closing_tag: false,
        });
    }

    /// The value-position twin of `note_qualified_type_ref`: a `ns.name` read
    /// where `ns` is a namespace import. Recorded against the same list, so one
    /// export check covers both spellings and they cannot drift apart.
    ///
    /// `obj_span` is the head identifier's span, which is what carries the
    /// resolution; `span` is the whole member expression, which is what the
    /// diagnostic should underline.
    fn record_qualified_ref(&mut self, obj_span: Span, field: Ident, span: Span) {
        self.record_qualified_ref_in(obj_span, field, span, false);
    }

    /// `record_qualified_ref`, saying whether `span` is a JSX closing tag.
    fn record_qualified_ref_in(
        &mut self,
        obj_span: Span,
        field: Ident,
        span: Span,
        closing_tag: bool,
    ) {
        let Some(ResolvedRef::Module(id)) = self.resolutions.get(obj_span) else {
            return;
        };
        let Some(sym) = self.symbols.table.get(id) else {
            return;
        };
        let (SymbolKind::ImportNamespace { path } | SymbolKind::ImportAlias { path, .. }) =
            &sym.kind
        else {
            return;
        };
        self.qualified_type_refs.push(QualifiedTypeRef {
            module: path.clone(),
            name: field,
            span,
            closing_tag,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::collect_module_symbols;
    use crate::prelude::build_prelude;
    use glyph_parser::parse;

    fn resolve(src: &str) -> (ResolvedModule, Vec<ResolveError>) {
        let m = parse(src).expect("parse failed");
        let syms = collect_module_symbols(&m).expect("collect failed");
        let prelude = build_prelude();
        resolve_module(&m, syms, &prelude)
    }

    /// G643 (D95): every local binding position refuses a name beginning
    /// with `__`, which the emitter's own locals (`__issues`, `__d`, `__v`)
    /// could collide with.
    #[test]
    fn a_local_binding_beginning_with_two_underscores_is_refused() {
        let cases = [
            ("fn f(__p: number) -> number { return __p }", "__p"),
            ("fn f<__T>(x: __T) -> __T { return x }", "__T"),
            ("fn f() -> number {\n  let __q = 1\n  return __q\n}", "__q"),
            ("fn f(xs: Array<number>) -> number {\n  for __x in xs {\n    print(__x)\n  }\n  return 0\n}", "__x"),
            ("fn f(o: Option<number>) -> number {\n  return match o {\n    Some(__n) => __n,\n    None => 0,\n  }\n}", "__n"),
            ("fn f() -> number {\n  let g = fn(__a: number) -> number { return __a }\n  return g(1)\n}", "__a"),
            ("type Box<__T> = { item: __T }", "__T"),
        ];
        for (decl, name) in cases {
            let (_, errs) = resolve(&format!("module x\n{decl}\n"));
            assert!(
                errs.iter().any(
                    |e| matches!(e, ResolveError::CompilerReservedName { name: n, .. } if n == name)
                ),
                "no E0110 for `{name}` in {decl:?}: {errs:?}"
            );
        }
    }

    /// G929: a second `let` of a name in one block is E0100. An inner
    /// block's `let` shadows, `let _` binds nothing, and a `let` beside a
    /// match arm's pattern binding is G935's open question, not this rule.
    #[test]
    fn a_second_let_in_one_block_is_refused() {
        let src = "module x\nfn f(n: number) -> number {\n  let _ = 1\n  let _ = 2\n  let x = 1\n  for k in [1] {\n    let x = k\n    mut x = x + 1\n  }\n  let [p, q] = [1, 2]\n  let p = 3\n  let g = fn() {\n    let y = 1\n    let y = 2\n    y\n  }\n  let r = match n {\n    v => {\n      let v = 2\n      v\n    },\n  }\n  let x = 4\n  return x + p + q + g() + r\n}\n";
        let (_, errs) = resolve(src);
        let names: Vec<&str> = errs
            .iter()
            .filter_map(|e| match e {
                ResolveError::DuplicateLet { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(names, ["p", "y", "x"], "errors were: {errs:?}");
    }

    #[test]
    fn a_let_of_a_parameter_or_arm_binding_is_refused() {
        // G935: a parameter binds in its callable's top block, and a match
        // arm's pattern binding in the arm's block. A `let` in an inner block
        // shadows either, and a loop binding binds in a scope of its own.
        let src = "module x\nfn f(a: number, b: number) -> number {\n  let a = 5\n  let g = fn(c: number) {\n    let c = 1\n    c\n  }\n  let inner = match b {\n    v => {\n      let v = 2\n      v\n    },\n  }\n  let outer = match b {\n    w => {\n      let k = fn() {\n        let w = 3\n        w\n      }\n      k()\n    },\n  }\n  for i in [1] {\n    let b = i\n    let i = 2\n  }\n  return a + g(1) + inner + outer\n}\n";
        let (_, errs) = resolve(src);
        let names: Vec<(&str, &str)> = errs
            .iter()
            .filter_map(|e| match e {
                ResolveError::LetRebindsBinding { name, kind, .. } => Some((name.as_str(), *kind)),
                _ => None,
            })
            .collect();
        assert_eq!(
            names,
            [("a", "parameter"), ("c", "parameter"), ("v", "match arm's pattern")],
            "errors were: {errs:?}"
        );
    }

    #[test]
    fn reserved_word_param_is_rejected() {
        // The fn name is fine; the parameter `class` is a TS reserved word that
        // would emit an illegal binding, so `bind_local` rejects it. (`new` is
        // now a Glyph keyword in its own right, rejected earlier at parse time.)
        let (_, errs) = resolve("module x\nfn f(class: number) -> number { return class }\n");
        assert!(
            errs.iter()
                .any(|e| matches!(e, ResolveError::ReservedWordName { name, .. } if name == "class")),
            "errors were: {errs:?}"
        );
    }

    #[test]
    fn reserved_word_let_binding_is_rejected() {
        let (_, errs) = resolve("module x\nfn f() -> number {\n  let class = 1\n  return class\n}\n");
        assert!(
            errs.iter().any(
                |e| matches!(e, ResolveError::ReservedWordName { name, .. } if name == "class")
            ),
            "errors were: {errs:?}"
        );
    }

    #[test]
    fn ordinary_local_bindings_are_not_flagged() {
        let (_, errs) = resolve("module x\nfn f(value: number) -> number {\n  let total = value\n  return total\n}\n");
        assert!(
            !errs
                .iter()
                .any(|e| matches!(e, ResolveError::ReservedWordName { .. })),
            "errors were: {errs:?}"
        );
    }

    #[test]
    fn fn_param_resolves_to_local() {
        let (rm, errs) = resolve("module x\nfn id(a: number) -> number { return a }\n");
        assert!(errs.is_empty(), "errors: {errs:?}");
        assert!(!rm.resolutions.is_empty(), "should have resolved `a` ref");
        // Find the resolved entry that's a Local.
        let any_local = rm
            .resolutions
            .iter()
            .any(|(_, r)| matches!(r, ResolvedRef::Local(_)));
        assert!(any_local);
    }

    #[test]
    fn module_decl_resolves_call_site() {
        let src = r#"module x
fn helper() -> number { return 1 }
fn main() -> number { return helper() }
"#;
        let (rm, errs) = resolve(src);
        assert!(errs.is_empty(), "errors: {errs:?}");
        let any_module = rm
            .resolutions
            .iter()
            .any(|(_, r)| matches!(r, ResolvedRef::Module(_)));
        assert!(any_module);
    }

    #[test]
    fn prelude_ok_resolves() {
        let src = r#"module x
fn one() -> number { return 1 }
fn main() { let _r = Ok(one()) }
"#;
        let (rm, errs) = resolve(src);
        assert!(errs.is_empty(), "errors: {errs:?}");
        let any_prelude = rm
            .resolutions
            .iter()
            .any(|(_, r)| matches!(r, ResolvedRef::Prelude(_)));
        assert!(any_prelude, "expected at least one prelude resolution");
    }

    #[test]
    fn unresolved_name_errors() {
        let (_, errs) = resolve("module x\nfn main() { return missing }\n");
        assert!(
            errs.iter()
                .any(|e| matches!(e, ResolveError::UnresolvedName { name, .. } if name == "missing")),
            "errs: {errs:?}"
        );
    }

    /// G440: `string` and `bigint` with a member read name the stdlib
    /// modules, which must be imported; without the import the name is
    /// unresolved, with the import as its help. As a type the name still
    /// resolves.
    #[test]
    fn an_unimported_std_namespace_is_unresolved() {
        for (src, name) in [
            ("module x\nimport std/io\nfn main() { io.println(string.from(1)) }\n", "string"),
            ("module x\nfn main() { let b = bigint.from_number(1) }\n", "bigint"),
        ] {
            let (_, errs) = resolve(src);
            let err = errs
                .iter()
                .find(|e| matches!(e, ResolveError::UnresolvedName { name: n, .. } if n == name))
                .unwrap_or_else(|| panic!("`{name}` is not refused in {src}: {errs:?}"));
            assert_eq!(err.code(), "E0103");
            let help = err.help().unwrap();
            assert!(help.contains(&format!("import std/{name}")), "{help}");
        }
        for src in [
            "module x\nimport std/io\nimport std/string\nfn main() { io.println(string.from(1)) }\n",
            "module x\nimport std/bigint\nfn main() { let b = bigint.from_number(1) }\n",
            "module x\nfn f(s: string, b: bigint) -> string { return s }\n",
            "module x\nfn main() { let n = number.parse(\"1\") }\n",
            // A bare `string` as a value is the checker's type-name-as-value
            // refusal, which names it more closely than E0103 would.
            "module x\nfn main() { let f = string }\n",
        ] {
            let (_, errs) = resolve(src);
            assert!(
                !errs.iter().any(|e| matches!(e, ResolveError::UnresolvedName { .. })),
                "{src}: {errs:?}"
            );
        }
    }

    #[test]
    fn mut_on_never_bound_name_flags_mut_target() {
        // `mut total = 0` as the first mention of `total` is the classic
        // `let mut` mistake: `mut` reassigns an existing binding, so the LHS
        // is unresolved. The error must carry `mut_target: true` so the CLI
        // can offer the let-vs-mut hint instead of the generic one.
        let src = r#"module main
fn sum() -> number {
  mut total = 0
  return total
}
"#;
        let (_, errs) = resolve(src);
        let mut_err = errs.iter().find(
            |e| matches!(e, ResolveError::UnresolvedName { name, .. } if name == "total"),
        );
        assert!(mut_err.is_some(), "expected an unresolved `total`: {errs:?}");
        assert!(
            matches!(
                mut_err.unwrap(),
                ResolveError::UnresolvedName { mut_target: true, .. }
            ),
            "mut-target flag not set: {errs:?}"
        );
        assert!(
            mut_err.unwrap().help().unwrap().contains("`let`"),
            "help should mention `let`: {:?}",
            mut_err.unwrap().help()
        );
    }

    #[test]
    fn match_arm_binding_visible_in_body() {
        let src = r#"module x
fn handle(r: number) -> number {
  return match r {
    Ok(v) => v,
    Err(_) => 0,
  }
}
"#;
        let (_, errs) = resolve(src);
        // `v` should resolve — it's bound by the Ok arm and used as the body.
        assert!(
            !errs.iter()
                .any(|e| matches!(e, ResolveError::UnresolvedName { name, .. } if name == "v")),
            "errs: {errs:?}"
        );
    }

    #[test]
    fn known_variant_arm_head_resolves_not_binds() {
        // A correctly-spelled no-payload variant (`Idle`, `Done`) in an arm
        // head resolves against the hoisted Variant symbols; no unresolved
        // error, and a lowercase catch-all binding still works.
        let src = r#"module x
type Status = | Idle | Done
fn label(s: Status) -> string {
  return match s {
    Idle => "idle",
    other => "other",
  }
}
"#;
        let (_, errs) = resolve(src);
        assert!(errs.is_empty(), "errs: {errs:?}");
    }

    #[test]
    fn typo_constructor_arm_head_is_unresolved() {
        // A PascalCase arm head that names no known variant (`Loded` vs
        // `Loaded`) is constructor-shaped, so it must resolve as a name
        // reference and fail with an unresolved-name error rather than being
        // silently bound as an irrefutable catch-all. Mirrors the JSX
        // `<case Variant>` path; keeps the value-match path from being
        // strictly weaker than the JSX one.
        let src = r#"module x
type Status = | Idle | Loaded | Done
fn label(s: Status) -> string {
  return match s {
    Idle => "idle",
    Loded => "loaded",
  }
}
"#;
        let (_, errs) = resolve(src);
        assert!(
            errs.iter()
                .any(|e| matches!(e, ResolveError::UnresolvedName { name, .. } if name == "Loded")),
            "expected unresolved `Loded`: {errs:?}"
        );
    }

    #[test]
    fn for_binding_visible_in_body() {
        let src = r#"module x
fn sum(xs: number) -> number {
  for item in xs {
    return item
  }
  return 0
}
"#;
        let (_, errs) = resolve(src);
        assert!(
            !errs.iter()
                .any(|e| matches!(e, ResolveError::UnresolvedName { name, .. } if name == "item")),
            "errs: {errs:?}"
        );
    }

    #[test]
    fn lambda_param_visible_in_body() {
        let src = r#"module x
fn make() -> number {
  let f = fn(y: number) -> number { return y + 1 }
  return 0
}
"#;
        let (_, errs) = resolve(src);
        assert!(
            !errs.iter()
                .any(|e| matches!(e, ResolveError::UnresolvedName { name, .. } if name == "y")),
            "errs: {errs:?}"
        );
    }

    #[test]
    fn type_decl_named_ref_resolves() {
        // Not `Issue`: that name is in `PRELUDE_GLOBALS`, so declaring it is
        // E0110 and collection fails before this test's subject is reached.
        let src = r#"module x
type Finding = { message: string }
type Bundle = { finding: Finding }
"#;
        let (_, errs) = resolve(src);
        assert!(errs.is_empty(), "errs: {errs:?}");
    }

    #[test]
    fn locally_bound_closures_can_call_each_other() {
        // G92. `let a = fn() { b() }` before `let b` was `unresolved name b`, so
        // two closures could not refer to each other and event-driven code (a
        // connect that schedules a reconnect that calls connect) had to be
        // lifted to top-level functions with the shared state threaded through.
        let (_, errs) = resolve(
            "module m\npub fn run() -> number {\n  let a = fn() -> number { return b() }\n  let b = fn() -> number { return 1 }\n  return a()\n}\n",
        );
        assert!(errs.is_empty(), "mutual closures resolve: {errs:?}");
    }

    #[test]
    fn a_direct_forward_reference_is_still_an_error() {
        // The binding is reachable only from inside a nested function, where it
        // cannot be read before it exists. Read straight out of the initializer
        // it stays the error it was, because that one really would hit the
        // temporal dead zone.
        let (_, errs) = resolve(
            "module m\npub fn run() -> number {\n  let a = b\n  let b = 1\n  return a\n}\n",
        );
        assert!(!errs.is_empty(), "direct forward reference still rejected");
    }

    #[test]
    fn an_undefined_name_inside_a_closure_is_still_an_error() {
        // Guard against the pending set swallowing genuine typos.
        let (_, errs) = resolve(
            "module m\npub fn run() -> number {\n  let a = fn() -> number { return zzz() }\n  return a()\n}\n",
        );
        assert!(!errs.is_empty(), "unknown name inside a closure still reported");
    }

    // ----- D48: destructuring `let` -----

    /// Each name a destructuring `let` binds resolves to its own def site, the
    /// name's span, after the initializer.
    #[test]
    fn each_name_in_a_let_pattern_binds_at_its_own_span() {
        let src = "module m\npub fn run() -> number {\n  let [a, [b, _], ...rest] = f()\n  return a + b + rest\n}\nfn f() -> number { return 1 }\n";
        let (resolved, errs) = resolve(src);
        assert!(errs.is_empty(), "errs: {errs:?}");
        let pattern_at = src.find("[a,").unwrap();
        let uses_at = src.find("return a").unwrap() + "return ".len();
        for (name, def_rel, use_rel) in [("a", 1, 0), ("b", 5, 4), ("rest", 15, 8)] {
            let def = pattern_at + def_rel;
            let use_at = uses_at + use_rel;
            assert_eq!(&src[def..def + name.len()], name);
            assert_eq!(&src[use_at..use_at + name.len()], name);
            let hit = resolved
                .resolutions
                .iter()
                .find(|(sp, _)| sp.start as usize == use_at)
                .map(|(_, r)| r);
            assert_eq!(hit, Some(ResolvedRef::Local(def as u32)), "{name}");
        }
    }

    /// The names are not visible inside the initializer (sequential `let`).
    #[test]
    fn a_let_pattern_name_is_not_visible_in_its_own_initializer() {
        let (_, errs) = resolve("module m\npub fn run() -> number {\n  let [a, b] = [b, 1]\n  return a\n}\n");
        assert!(
            errs.iter().any(|e| matches!(e, ResolveError::UnresolvedName { name, .. } if name == "b")),
            "errs: {errs:?}"
        );
    }

    /// G92 holds for a pattern's names: a closure written before the `let`
    /// can name one, and a direct forward read is still an error.
    #[test]
    fn a_closure_before_a_let_pattern_can_name_its_bindings() {
        let (_, errs) = resolve(
            "module m\npub fn run() -> number {\n  let get = fn() -> number { return second }\n  let [_, second] = [1, 2]\n  return get()\n}\n",
        );
        assert!(errs.is_empty(), "closure forward reference resolves: {errs:?}");
        let (_, errs) = resolve(
            "module m\npub fn run() -> number {\n  let x = second\n  let [_, second] = [1, 2]\n  return x\n}\n",
        );
        assert!(!errs.is_empty(), "a direct forward read of a pattern name is still rejected");
    }

    /// A reserved TypeScript word is refused as a pattern name, as it is as a
    /// `let` name.
    #[test]
    fn a_reserved_word_in_a_let_pattern_is_refused() {
        let (_, errs) = resolve("module m\npub fn run() -> number {\n  let [delete, b] = [1, 2]\n  return b\n}\n");
        assert!(
            errs.iter().any(|e| matches!(e, ResolveError::ReservedWordName { .. })),
            "errs: {errs:?}"
        );
    }

    fn unresolved_names(errs: &[ResolveError]) -> Vec<String> {
        errs.iter()
            .filter_map(|e| match e {
                ResolveError::UnresolvedName { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect()
    }

    /// G263. A bound is resolved like any other type annotation, on every
    /// declaration that takes type parameters: an undeclared one is E0103,
    /// as `tsc` reports TS2304 for the `extends` it is emitted as.
    #[test]
    fn an_undeclared_bound_is_an_unresolved_name() {
        let (_, errs) = resolve(
            "module x\n\
             fn f<T: Nope>(x: T) -> T { return x }\n\
             component Show<T: AlsoNope>(p: T) { return <p>hi</p> }\n\
             type Box<T: Missing> = { v: T, }\n\
             interface I<T: Gone> { get: fn() -> T }\n",
        );
        assert_eq!(unresolved_names(&errs), ["Nope", "AlsoNope", "Missing", "Gone"]);
    }

    /// Record 184, F1. A chain of bounds that are bare sibling parameters
    /// and loops back is E0114, once per cycle and named as written; an
    /// F-bound and a chain that ends in a type are not cycles.
    #[test]
    fn a_circular_bound_is_refused() {
        let (_, errs) = resolve(
            "module x\n\
             interface Cmp<X> { v: X }\n\
             fn x1<T: U, U: T>(x: T) -> T { return x }\n\
             fn x4<T: T>(x: T) -> T { return x }\n\
             fn x3<A: B, B: C, C: A>(x: A) -> A { return x }\n\
             fn x5<A: B, B: B>(x: A) -> A { return x }\n\
             fn ok1<T: Cmp<T>>(x: T) -> T { return x }\n\
             fn ok2<T: U, U: string>(x: T) -> T { return x }\n",
        );
        let cycles: Vec<&str> = errs
            .iter()
            .filter_map(|e| match e {
                ResolveError::CircularBound { cycle, .. } => Some(cycle.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(cycles, ["T: U, U: T", "T: T", "A: B, B: C, C: A", "B: B"], "errs: {errs:?}");
        assert!(errs.iter().all(|e| e.code() == "E0114"), "errs: {errs:?}");
    }

    /// G263. A declared bound resolves, a prelude one too, and a bound may
    /// name a sibling type parameter written before it or after it.
    #[test]
    fn a_declared_bound_resolves() {
        let (_, errs) = resolve(
            "module x\n\
             type Named = { name: string, }\n\
             fn f<T: Named>(x: T) -> T { return x }\n\
             fn g<T: string>(x: T) -> T { return x }\n\
             fn h<T, U: Array<T>>(x: U) -> U { return x }\n\
             fn k<U: Array<T>, T>(x: U) -> U { return x }\n",
        );
        assert!(errs.is_empty(), "errs: {errs:?}");
    }

    /// G809. Every constructor pattern records its path as written, at any
    /// depth, and the head keeps its resolution keyed on the whole pattern.
    #[test]
    fn every_constructor_pattern_records_its_path() {
        let src = "module x\n\
                   import st as q\n\
                   import st { St }\n\
                   type F = | Ld | Dn({ n: int, })\n\
                   fn f(s: q.St, o: Option<q.St>, r: { s: q.St, }) -> int {\n\
                   let a = match s { q.Done(d) => d.n, q.St.Open => 0, St.Done(e) => e.n, q . Done ( g ) => g.n, else => 1, }\n\
                   let b = match o { Some(q.Done(h)) => h.n, else => 0, }\n\
                   let c = match r { { s: q.Done(k) } => k.n, else => 0, }\n\
                   let z: F = Ld\n\
                   let w = match z { Dn(m) => m.n, Ld => 0, }\n\
                   return a + b + c + w\n\
                   }\n";
        let (r, _) = resolve(src);
        let shapes: Vec<(String, &str)> = r
            .pattern_paths
            .iter()
            .map(|p| {
                let segs: Vec<&str> = p.segments.iter().map(|s| s.as_ref()).collect();
                (segs.join("."), &src[p.span.start as usize..p.span.end as usize])
            })
            .collect();
        assert_eq!(
            shapes,
            [
                ("q.Done".to_string(), "q.Done(d)"),
                ("q.St.Open".to_string(), "q.St.Open"),
                ("St.Done".to_string(), "St.Done(e)"),
                ("q.Done".to_string(), "q . Done ( g )"),
                ("Some".to_string(), "Some(q.Done(h))"),
                ("q.Done".to_string(), "q.Done(h)"),
                ("q.Done".to_string(), "q.Done(k)"),
                ("Dn".to_string(), "Dn(m)"),
            ]
        );
        // The head's resolution stays on the whole pattern, which is what the
        // checker reads.
        for p in &r.pattern_paths {
            assert!(r.resolutions.get(p.span).is_some(), "{:?}", p.segments);
        }
        // A nullary bare name is an `Ident` pattern and records no path.
        assert!(r.pattern_paths.iter().all(|p| p.segments.len() > 1 || p.segments[0].as_ref() != "Ld"));
    }
}
