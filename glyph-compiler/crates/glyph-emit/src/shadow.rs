//! A binding that would be read in its own temporal dead zone gets a name of
//! its own in the emitted code (G927).
//!
//! Glyph's scopes are sequential: in `for k in [5] { let j = j + k }` the `j`
//! on the right is the outer one, because a `let` binds after its initializer.
//! JavaScript hoists a `let` to the top of its block, so the same code emitted
//! as written reads the inner `j` before it is initialized and throws a
//! `ReferenceError`. The same happens for a read earlier in the block, for a
//! lambda written earlier in the block that reads the outer name, and for
//! `for x in x`, whose loop head binds `x` before it evaluates the iterand.
//!
//! The emitter cannot change where JavaScript puts a binding, so it changes
//! the binding's name: the inner `let` (or the loop's binding) and every read
//! the resolver tied to it are written as `j$1`. A `$` never appears in a Glyph
//! identifier (the lexer refuses it, E0002), so the new name collides with
//! nothing the program declares. A binding with no such read keeps its name,
//! so a program that never shadows a name it reads emits what it emitted
//! before.

use indexmap::{IndexMap, IndexSet};

use glyph_ast::{
    ArrayElem, Block, Decl, Expr, JsxAttr, JsxChild, JsxElement, LetBinding, MatchArmBody, Module,
    ObjectField, Span, Stmt, TemplatePart, TypeExpr,
};
use glyph_resolver::{ResolvedModule, ResolvedRef};

/// `module` with every binding read in its temporal dead zone renamed, or
/// `None` when there is none, so the common case clones nothing.
pub(crate) fn rename_dead_zone_bindings(module: &Module, resolved: &ResolvedModule) -> Option<Module> {
    let mut found = Finder {
        module,
        resolved,
        defs: Vec::new(),
        typeof_heads: IndexSet::new(),
        jsx_names: IndexSet::new(),
    };
    for item in &module.items {
        match item {
            Decl::Fn(f) => found.block(&f.body),
            Decl::Component(c) => found.block(&c.body),
            Decl::Const(c) => found.expr(&c.value),
            Decl::Import(_) | Decl::Type(_) | Decl::Interface(_) => {}
        }
    }
    // A name read through `typeof` in a type, or written as a JSX tag, is
    // not an expression the rename reaches; such a binding keeps its name.
    let Finder {
        defs,
        typeof_heads,
        jsx_names,
        ..
    } = found;
    let mut defs: Vec<(u32, String)> = defs
        .into_iter()
        .filter(|(_, n)| !typeof_heads.contains(n) && !jsx_names.contains(n))
        .collect();
    if defs.is_empty() {
        return None;
    }
    defs.sort();
    defs.dedup();
    let mut counts: IndexMap<String, u32> = IndexMap::new();
    let renames: IndexMap<u32, String> = defs
        .into_iter()
        .map(|(def, name)| {
            let k = counts.entry(name.clone()).or_insert(0);
            *k += 1;
            (def, format!("{name}${k}"))
        })
        .collect();
    let mut out = module.clone();
    let apply = Apply { resolved, renames: &renames };
    for item in &mut out.items {
        match item {
            Decl::Fn(f) => apply.block(&mut f.body),
            Decl::Component(c) => apply.block(&mut c.body),
            Decl::Const(c) => apply.expr(&mut c.value),
            Decl::Import(_) | Decl::Type(_) | Decl::Interface(_) => {}
        }
    }
    Some(out)
}

/// Walks the module once, noting each binding a read reaches in its dead zone.
struct Finder<'a> {
    module: &'a Module,
    resolved: &'a ResolvedModule,
    /// Each binding to rename: its definition-site key, as `ResolvedRef::Local`
    /// holds it, and its name.
    defs: Vec<(u32, String)>,
    typeof_heads: IndexSet<String>,
    jsx_names: IndexSet<String>,
}

impl Finder<'_> {
    fn block(&mut self, b: &Block) {
        // The names this block's own `let`s bind. A read of one of them
        // anywhere in the block, nested blocks and lambdas included, that the
        // resolver tied to a binding from outside the block is in that `let`'s
        // dead zone once JavaScript hoists it.
        let lets: Vec<(u32, &str)> = b
            .stmts
            .iter()
            .filter_map(|s| match s {
                Stmt::Let(l) => match &l.binding {
                    LetBinding::Name(n) => Some((l.span.start, n.as_ref())),
                    LetBinding::Pattern(_) => None,
                },
                _ => None,
            })
            .collect();
        if !lets.is_empty() {
            let names: IndexSet<&str> = lets.iter().map(|(_, n)| *n).collect();
            let mut outer_reads: IndexSet<String> = IndexSet::new();
            for s in &b.stmts {
                stmt_idents(s, &mut |name, span| {
                    if names.contains(name) && self.reaches_outside(span, b.span) {
                        outer_reads.insert(name.to_string());
                    }
                });
            }
            for (def, n) in &lets {
                if outer_reads.contains(*n) {
                    self.defs.push((*def, n.to_string()));
                }
            }
        }
        for s in &b.stmts {
            self.stmt(s);
        }
    }

    /// Whether the read at `span` resolves to something declared outside
    /// `block`: a local from an enclosing scope, a module name or a prelude
    /// name.
    fn reaches_outside(&self, span: Span, block: Span) -> bool {
        match self.resolved.resolutions.get(span) {
            Some(ResolvedRef::Local(d)) => d < block.start || d >= block.end,
            Some(ResolvedRef::Module(_) | ResolvedRef::Prelude(_)) => true,
            None => false,
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Let(l) => {
                if let Some(t) = &l.ty {
                    self.ty(t);
                }
                self.expr(&l.value);
            }
            Stmt::Mut(m) => match &m.kind {
                glyph_ast::MutKind::Assign { target, value } => {
                    self.expr(target);
                    self.expr(value);
                }
                glyph_ast::MutKind::MethodCall { call } => self.expr(call),
            },
            Stmt::Return(r) => {
                if let Some(v) = &r.value {
                    self.expr(v);
                }
            }
            Stmt::For(f) => {
                // A `for...of` head binds before it evaluates the iterand, so
                // an iterand that names the binding reads it in its dead
                // zone. A counting loop over a direct `array.range` evaluates
                // its bounds first and binds in the body, so it has none.
                let counting = f.bindings.len() == 1 && crate::direct_range_call(self.module, &f.iter).is_some();
                for b in f.bindings.iter().filter(|_| !counting) {
                    let mut hit = false;
                    expr_idents(&f.iter, &mut |name, _| hit = hit || name == b.name.as_ref());
                    if hit {
                        self.defs.push((b.span.start, b.name.to_string()));
                    }
                }
                self.expr(&f.iter);
                self.block(&f.body);
            }
            Stmt::Loop(l) => self.block(&l.body),
            Stmt::Defer(d) => self.expr(&d.expr),
            Stmt::Expr(e) => self.expr(e),
            Stmt::Break(_) | Stmt::Continue(_) => {}
        }
    }

    fn expr(&mut self, e: &Expr) {
        match e {
            Expr::Call { type_args, .. } | Expr::New { type_args, .. } => {
                for t in type_args {
                    self.ty(t);
                }
            }
            Expr::Lambda { params, return_ty, .. } => {
                for p in params {
                    if let Some(t) = &p.ty {
                        self.ty(t);
                    }
                }
                if let Some(t) = return_ty {
                    self.ty(t);
                }
            }
            Expr::Jsx(el) => self.jsx(el),
            _ => {}
        }
        glyph_ast::visit::child_exprs(e, &mut |c| self.expr(c));
        glyph_ast::visit::child_blocks(e, &mut |b| self.block(b));
    }

    fn jsx(&mut self, el: &JsxElement) {
        self.jsx_names.insert(el.name.to_string());
        for a in &el.attrs {
            match a {
                JsxAttr::Expr { value, .. } | JsxAttr::Spread { value, .. } => self.expr(value),
                _ => {}
            }
        }
        for c in &el.children {
            match c {
                JsxChild::Element(inner) => self.jsx(inner),
                JsxChild::Expr(v) => self.expr(v),
                JsxChild::Text { .. } => {}
            }
        }
    }

    fn ty(&mut self, t: &TypeExpr) {
        match t {
            TypeExpr::TypeOf { path, .. } => {
                if let Some(head) = path.first() {
                    self.typeof_heads.insert(head.to_string());
                }
            }
            TypeExpr::Generic { base, args, .. } => {
                self.ty(base);
                for a in args {
                    self.ty(a);
                }
            }
            TypeExpr::Fn { params, return_ty, .. } => {
                for p in params {
                    self.ty(&p.ty);
                }
                if let Some(r) = return_ty {
                    self.ty(r);
                }
            }
            TypeExpr::Record { fields, .. } => {
                for f in fields {
                    self.ty(&f.ty);
                }
            }
            TypeExpr::Union { variants, .. } => {
                for v in variants {
                    if let Some(p) = &v.payload {
                        self.ty(p);
                    }
                }
            }
            TypeExpr::Path { .. } | TypeExpr::Extern { .. } | TypeExpr::StringLiteralUnion { .. } => {}
        }
    }
}

/// Calls `f` on every name read in `s`, nested blocks, lambdas and JSX
/// included.
fn stmt_idents(s: &Stmt, f: &mut dyn FnMut(&str, Span)) {
    glyph_ast::visit::stmt_exprs(s, &mut |e| expr_idents(e, f));
    glyph_ast::visit::stmt_blocks(s, &mut |b| {
        for s in &b.stmts {
            stmt_idents(s, f);
        }
    });
}

fn expr_idents(e: &Expr, f: &mut dyn FnMut(&str, Span)) {
    match e {
        Expr::Ident { name, span } => f(name.as_ref(), *span),
        Expr::Jsx(el) => jsx_idents(el, f),
        _ => {}
    }
    glyph_ast::visit::child_exprs(e, &mut |c| expr_idents(c, f));
    glyph_ast::visit::child_blocks(e, &mut |b| {
        for s in &b.stmts {
            stmt_idents(s, f);
        }
    });
}

fn jsx_idents(el: &JsxElement, f: &mut dyn FnMut(&str, Span)) {
    for a in &el.attrs {
        match a {
            JsxAttr::Expr { value, .. } | JsxAttr::Spread { value, .. } => expr_idents(value, f),
            _ => {}
        }
    }
    for c in &el.children {
        match c {
            JsxChild::Element(inner) => jsx_idents(inner, f),
            JsxChild::Expr(v) => expr_idents(v, f),
            JsxChild::Text { .. } => {}
        }
    }
}

/// Writes the new names into a copy of the module.
struct Apply<'a> {
    resolved: &'a ResolvedModule,
    renames: &'a IndexMap<u32, String>,
}

impl Apply<'_> {
    fn block(&self, b: &mut Block) {
        for s in &mut b.stmts {
            self.stmt(s);
        }
    }

    fn stmt(&self, s: &mut Stmt) {
        match s {
            Stmt::Let(l) => {
                self.expr(&mut l.value);
                if let (LetBinding::Name(n), Some(new)) = (&mut l.binding, self.renames.get(&l.span.start)) {
                    *n = new.as_str().into();
                }
            }
            Stmt::Mut(m) => match &mut m.kind {
                glyph_ast::MutKind::Assign { target, value } => {
                    self.expr(target);
                    self.expr(value);
                }
                glyph_ast::MutKind::MethodCall { call } => self.expr(call),
            },
            Stmt::Return(r) => {
                if let Some(v) = &mut r.value {
                    self.expr(v);
                }
            }
            Stmt::For(f) => {
                for b in &mut f.bindings {
                    if let Some(new) = self.renames.get(&b.span.start) {
                        b.name = new.as_str().into();
                    }
                }
                self.expr(&mut f.iter);
                self.block(&mut f.body);
            }
            Stmt::Loop(l) => self.block(&mut l.body),
            Stmt::Defer(d) => self.expr(&mut d.expr),
            Stmt::Expr(e) => self.expr(e),
            Stmt::Break(_) | Stmt::Continue(_) => {}
        }
    }

    fn expr(&self, e: &mut Expr) {
        match e {
            Expr::Number { .. }
            | Expr::String { .. }
            | Expr::Bool { .. }
            | Expr::Void { .. }
            | Expr::Extern { .. } => {}
            Expr::Ident { name, span } => {
                if let Some(ResolvedRef::Local(def)) = self.resolved.resolutions.get(*span) {
                    if let Some(new) = self.renames.get(&def) {
                        *name = new.as_str().into();
                    }
                }
            }
            Expr::TemplateString { parts, .. } => {
                for p in parts {
                    if let TemplatePart::Expr { value, .. } = p {
                        self.expr(value);
                    }
                }
            }
            Expr::Binary { left, right, .. } => {
                self.expr(left);
                self.expr(right);
            }
            Expr::Unary { operand, .. } | Expr::Postfix { operand, .. } => self.expr(operand),
            Expr::Call { callee, args, .. } | Expr::New { callee, args, .. } => {
                self.expr(callee);
                for a in args {
                    self.expr(a);
                }
            }
            Expr::Member { object, .. } => self.expr(object),
            Expr::Index { object, index, .. } => {
                self.expr(object);
                self.expr(index);
            }
            Expr::Await { expr, .. } => self.expr(expr),
            Expr::Array { elements, .. } => {
                for el in elements {
                    match el {
                        ArrayElem::Expr(v) | ArrayElem::Spread(v) => self.expr(v),
                    }
                }
            }
            Expr::Object { fields, .. } => {
                for field in fields {
                    match field {
                        ObjectField::KeyValue { value, .. } | ObjectField::Spread { value, .. } => {
                            self.expr(value)
                        }
                    }
                }
            }
            Expr::Match { scrutinee, arms, .. } => {
                self.expr(scrutinee);
                for arm in arms {
                    match &mut arm.body {
                        MatchArmBody::Expr(v) => self.expr(v),
                        MatchArmBody::Block(b) => self.block(b),
                    }
                }
            }
            Expr::Lambda { body, .. } => self.block(body),
            Expr::Jsx(el) => self.jsx(el),
        }
    }

    fn jsx(&self, el: &mut JsxElement) {
        for a in &mut el.attrs {
            match a {
                JsxAttr::Expr { value, .. } | JsxAttr::Spread { value, .. } => self.expr(value),
                _ => {}
            }
        }
        for c in &mut el.children {
            match c {
                JsxChild::Element(inner) => self.jsx(inner),
                JsxChild::Expr(v) => self.expr(v),
                JsxChild::Text { .. } => {}
            }
        }
    }
}
