//! The rules of hooks (G596, D84): React matches the hooks a component calls
//! by the order it calls them in, so a hook is called the same number of
//! times, in the same order, on every render.
//!
//! `tsc` does not check this and neither does React's own type
//! declarations; React throws, or silently hands one hook another's state,
//! when the order changes between renders. This is a Glyph-only rule.
//!
//! **What is a hook.** A call is a hook call when its callee is one of
//! React's hooks (a row of the modeled table, `react_model::HOOK_ROWS`, or
//! one of the hooks it names and leaves to `tsc`,
//! `react_model::UNMODELED_HOOKS`), or a Glyph function that is itself a
//! hook. A Glyph `fn` is a hook when its body calls a hook anywhere, read as
//! a fixpoint over the calls each function makes (the CALLS relation: the
//! callee is the function's own name under any import spelling, so a call
//! through a local alias is not one). Names decide nothing: Glyph spells
//! functions in `snake_case`, and a `use` prefix would be a spelling-
//! dependent guess. A `component` is never a hook; JSX renders it.
//!
//! **The rule (E0262).** In the body of a `component` or a hook, a hook call
//! runs once per render only when it is not inside a `match` arm, a `for`, a
//! `loop`, a lambda, a `defer`, or the children of `<if>`, `<else>`,
//! `<case>` or `<for>`, and when no statement before it in that body can
//! return early (one holding a `return` under a `match` arm, a `for` or a
//! `loop`, or a `?`). Any other hook call is E0262 at the call.
//!
//! Record 208 named a third case, a hook called from a function that is
//! neither a component nor a hook. Under the fixpoint that function is a
//! hook, so the case cannot be told apart from a hook nothing calls yet (a
//! library's `pub fn`), and it is not judged.

use std::collections::{BTreeMap, BTreeSet};

use glyph_ast::{
    visit, Block, Decl, Expr, JsxAttr, JsxChild, JsxElement, JsxKind, MatchArmBody, Module, PostfixOp,
    Span, Stmt,
};
use glyph_resolver::{ResolvedModule, ResolvedRef, SymbolKind};

use crate::TypeError;

/// What a call's callee names, for the hook relation.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Callee {
    /// One of React's hooks, by its React name.
    React(String),
    /// A `fn` this module declares.
    Local(String),
    /// A function a project sibling exports, by its module key and name.
    Imported { module: String, name: String },
}

/// The hook functions a module declares: each `fn` that calls a hook, with
/// the name of one hook it calls (React's, or another Glyph hook), so a
/// diagnostic can say why the function is a hook.
pub type Hooks = BTreeMap<String, String>;

/// Whether `name` is one of React's hooks.
pub fn is_react_hook(name: &str) -> bool {
    crate::react_model::hook_row(name).is_some() || crate::react_model::UNMODELED_HOOKS.contains(&name)
}

fn module_key(path: &glyph_ast::ModulePath) -> String {
    path.segments.iter().map(|s| s.as_ref()).collect::<Vec<_>>().join("/")
}

/// The callee a call names, under either import spelling, decided by
/// resolution, so a local that shadows a name is not mistaken for it.
fn callee(resolved: &ResolvedModule, module: &Module, e: &Expr) -> Option<Callee> {
    let (span, field) = match e {
        Expr::Member { object, field, optional: false, .. } => match object.as_ref() {
            Expr::Ident { span, .. } => (*span, Some(field.to_string())),
            _ => return None,
        },
        Expr::Ident { span, .. } => (*span, None),
        _ => return None,
    };
    let ResolvedRef::Module(id) = resolved.resolutions.get(span)? else {
        return None;
    };
    let sym = resolved.symbols.table.get(id)?;
    let (path, name) = match (&sym.kind, field) {
        (SymbolKind::Function { decl_idx }, None) => {
            let Some(Decl::Fn(f)) = module.items.get(*decl_idx as usize) else {
                return None;
            };
            return Some(Callee::Local(f.name.to_string()));
        }
        (SymbolKind::ImportNamespace { path } | SymbolKind::ImportAlias { path, .. }, Some(f)) => (path, f),
        (SymbolKind::ImportNamed { path, original }, None) => (path, original.to_string()),
        _ => return None,
    };
    let key = module_key(path);
    if key == crate::react_model::REACT {
        return is_react_hook(&name).then_some(Callee::React(name));
    }
    if key.starts_with("std/") {
        return None;
    }
    Some(Callee::Imported { module: key, name })
}

/// Every call in `body`, nested lambdas and JSX included, with its callee.
fn calls_in(resolved: &ResolvedModule, module: &Module, body: &Block) -> Vec<Callee> {
    let mut out = Vec::new();
    walk_block_exprs(body, &mut |e| {
        if let Expr::Call { callee: c, .. } = e {
            if let Some(k) = callee(resolved, module, c) {
                out.push(k);
            }
        }
    });
    out
}

/// Call `f` on every expression in `b`, at any depth, through lambdas,
/// `match` arms, loops and JSX.
fn walk_block_exprs<'a>(b: &'a Block, f: &mut impl FnMut(&'a Expr)) {
    for s in &b.stmts {
        visit::stmt_exprs(s, &mut |e| walk_expr_deep(e, f));
        visit::stmt_blocks(s, &mut |b| walk_block_exprs(b, f));
    }
}

fn walk_expr_deep<'a>(e: &'a Expr, f: &mut impl FnMut(&'a Expr)) {
    f(e);
    visit::child_exprs(e, &mut |x| walk_expr_deep(x, f));
    visit::child_blocks(e, &mut |b| walk_block_exprs(b, f));
    if let Expr::Jsx(j) = e {
        walk_jsx_deep(j, f);
    }
}

fn walk_jsx_deep<'a>(j: &'a JsxElement, f: &mut impl FnMut(&'a Expr)) {
    for a in &j.attrs {
        if let Some(v) = jsx_attr_expr(a) {
            walk_expr_deep(v, f);
        }
    }
    for c in &j.children {
        match c {
            JsxChild::Element(el) => walk_jsx_deep(el, f),
            JsxChild::Expr(x) => walk_expr_deep(x, f),
            JsxChild::Text { .. } => {}
        }
    }
}

fn jsx_attr_expr(a: &JsxAttr) -> Option<&Expr> {
    match a {
        JsxAttr::Expr { value, .. } => Some(value),
        JsxAttr::Spread { value, .. } => Some(value),
        _ => None,
    }
}

/// The hook functions `module` declares, as a fixpoint over the calls each
/// `fn` makes. `imported` answers whether a project sibling's export is a
/// hook, with the hook it calls.
pub fn module_hooks(
    module: &Module,
    resolved: &ResolvedModule,
    imported: &dyn Fn(&str, &str) -> Option<String>,
) -> Hooks {
    let fns: Vec<(String, Vec<Callee>)> = module
        .items
        .iter()
        .filter_map(|d| match d {
            Decl::Fn(f) => Some((f.name.to_string(), calls_in(resolved, module, &f.body))),
            _ => None,
        })
        .collect();
    let mut hooks = Hooks::new();
    loop {
        let mut changed = false;
        for (name, calls) in &fns {
            if hooks.contains_key(name) {
                continue;
            }
            let witness = calls.iter().find_map(|c| match c {
                Callee::React(n) => Some(n.clone()),
                Callee::Local(n) => hooks.contains_key(n).then(|| n.clone()),
                Callee::Imported { module, name } => imported(module, name).map(|_| name.clone()),
            });
            if let Some(w) = witness {
                hooks.insert(name.clone(), w);
                changed = true;
            }
        }
        if !changed {
            return hooks;
        }
    }
}

/// Where a hook call sits, when it is not at the top of its body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Top,
    MatchArm,
    For,
    Loop,
    Lambda,
    Defer,
    JsxIf,
    JsxElse,
    JsxCase,
    JsxFor,
}

impl Place {
    /// Entering a construct of kind `inner`: a lambda is always the reason,
    /// since nothing in it runs during the render; otherwise the outermost
    /// construct is.
    fn enter(self, inner: Place) -> Place {
        match (self, inner) {
            (_, Place::Lambda) => Place::Lambda,
            (Place::Top, inner) => inner,
            (outer, _) => outer,
        }
    }
}

struct Checker<'a> {
    module: &'a Module,
    resolved: &'a ResolvedModule,
    hooks: &'a Hooks,
    imported: &'a dyn Fn(&str, &str) -> Option<String>,
    /// The `component` or hook whose body is being walked, for the help.
    owner: String,
    errors: Vec<TypeError>,
    seen: BTreeSet<(u32, u32)>,
}

/// E0262 over every `component` and hook body in `module`.
pub fn check_rules_of_hooks(
    module: &Module,
    resolved: &ResolvedModule,
    imported: &dyn Fn(&str, &str) -> Option<String>,
) -> Vec<TypeError> {
    let hooks = module_hooks(module, resolved, imported);
    let mut c = Checker {
        module,
        resolved,
        hooks: &hooks,
        imported,
        owner: String::new(),
        errors: Vec::new(),
        seen: BTreeSet::new(),
    };
    for d in &module.items {
        let (name, body) = match d {
            Decl::Component(cd) => (cd.name.to_string(), &cd.body),
            Decl::Fn(f) if hooks.contains_key(f.name.as_ref()) => (f.name.to_string(), &f.body),
            _ => continue,
        };
        c.owner = name;
        c.body(body);
    }
    c.errors
}

impl Checker<'_> {
    /// A component's or a hook's own body: each statement at the top, until
    /// one that can return early, after which every hook call is refused.
    fn body(&mut self, b: &Block) {
        let mut early = false;
        for s in &b.stmts {
            let place = Place::Top;
            self.stmt(s, place, early);
            if !early && can_return_early(s) {
                early = true;
            }
        }
    }

    fn block(&mut self, b: &Block, place: Place, early: bool) {
        for s in &b.stmts {
            self.stmt(s, place, early);
        }
    }

    fn stmt(&mut self, s: &Stmt, place: Place, early: bool) {
        match s {
            Stmt::For(f) => {
                self.expr(&f.iter, place, early);
                self.block(&f.body, place.enter(Place::For), early);
            }
            Stmt::Loop(l) => self.block(&l.body, place.enter(Place::Loop), early),
            Stmt::Defer(d) => self.expr(&d.expr, place.enter(Place::Defer), early),
            _ => visit::stmt_exprs(s, &mut |e| self.expr(e, place, early)),
        }
    }

    fn expr(&mut self, e: &Expr, place: Place, early: bool) {
        if let Expr::Call { callee: c, span, .. } = e {
            self.judge_call(c, *span, place, early);
        }
        match e {
            Expr::Match { scrutinee, arms, .. } => {
                self.expr(scrutinee, place, early);
                let inner = place.enter(Place::MatchArm);
                for arm in arms {
                    match &arm.body {
                        MatchArmBody::Expr(v) => self.expr(v, inner, early),
                        MatchArmBody::Block(b) => self.block(b, inner, early),
                    }
                }
            }
            Expr::Lambda { body, .. } => self.block(body, place.enter(Place::Lambda), early),
            Expr::Jsx(j) => self.jsx(j, place, early),
            _ => visit::child_exprs(e, &mut |x| self.expr(x, place, early)),
        }
    }

    fn jsx(&mut self, j: &JsxElement, place: Place, early: bool) {
        for a in &j.attrs {
            if let Some(v) = jsx_attr_expr(a) {
                self.expr(v, place, early);
            }
        }
        let inner = match JsxKind::classify(j.name.as_ref()) {
            JsxKind::If => place.enter(Place::JsxIf),
            JsxKind::Else => place.enter(Place::JsxElse),
            JsxKind::Case => place.enter(Place::JsxCase),
            JsxKind::For => place.enter(Place::JsxFor),
            _ => place,
        };
        for c in &j.children {
            match c {
                JsxChild::Element(el) => self.jsx(el, inner, early),
                JsxChild::Expr(x) => self.expr(x, inner, early),
                JsxChild::Text { .. } => {}
            }
        }
    }

    fn judge_call(&mut self, c: &Expr, span: Span, place: Place, early: bool) {
        if place == Place::Top && !early {
            return;
        }
        let Some(k) = callee(self.resolved, self.module, c) else {
            return;
        };
        let (name, via) = match &k {
            Callee::React(n) => (n.clone(), None),
            Callee::Local(n) => match self.hooks.get(n) {
                Some(w) => (n.clone(), Some(w.clone())),
                None => return,
            },
            Callee::Imported { module, name } => match (self.imported)(module, name) {
                Some(w) => (name.clone(), Some(w)),
                None => return,
            },
        };
        if !self.seen.insert((span.start, span.end)) {
            return;
        }
        let subject = match &via {
            None => format!("`{name}` is called"),
            Some(w) => format!("`{name}` calls the hook `{w}` and is called"),
        };
        let owner = &self.owner;
        let (message, help) = match (place, early) {
            (Place::Top, _) => (
                format!("{subject} after a statement that can return early, so it runs on some renders and not others; React matches hook calls by their order"),
                format!("call it in `{owner}` before the statement that can return"),
            ),
            (Place::MatchArm, _) => (
                format!("{subject} inside a `match` arm, so it runs on some renders and not others; React matches hook calls by their order"),
                format!("call it at the top of `{owner}` and use its value inside the arm"),
            ),
            (Place::JsxIf | Place::JsxElse | Place::JsxCase, _) => {
                let tag = match place {
                    Place::JsxIf => "<if>",
                    Place::JsxElse => "<else>",
                    _ => "<case>",
                };
                (
                    format!("{subject} inside `{tag}`, so it runs on some renders and not others; React matches hook calls by their order"),
                    format!("call it at the top of `{owner}` and use its value inside `{tag}`"),
                )
            }
            (Place::For | Place::Loop | Place::JsxFor, _) => {
                let what = match place {
                    Place::For => "a `for` loop",
                    Place::Loop => "a `loop`",
                    _ => "`<for>`",
                };
                (
                    format!("{subject} inside {what}, so it runs once per pass and the number of passes can change between renders; React matches hook calls by their order"),
                    format!("call it once at the top of `{owner}`, or move the loop's body into a component of its own that calls it"),
                )
            }
            (Place::Lambda, _) => (
                format!("{subject} inside a lambda, so it runs when the lambda is called rather than once per render; React matches hook calls by their order"),
                format!("call it at the top of `{owner}` and use its value inside the lambda"),
            ),
            (Place::Defer, _) => (
                format!("{subject} inside a `defer`, so it runs after the body instead of in its place; React matches hook calls by their order"),
                format!("call it at the top of `{owner}`"),
            ),
        };
        self.errors.push(TypeError::HookCallOrder { message, help, span });
    }
}

/// Whether running `s` can leave its body: a `return` under a `match` arm, a
/// `for` or a `loop`, or a `?`, anywhere but inside a lambda (whose
/// `return` is its own).
fn can_return_early(s: &Stmt) -> bool {
    /// A statement inside a `match` arm or a loop, where a `return` leaves
    /// the body on some passes and not others.
    fn nested(s: &Stmt) -> bool {
        matches!(s, Stmt::Return(_)) || top(s)
    }
    /// A statement, judged by the arms, loops and `?`s it holds.
    fn top(s: &Stmt) -> bool {
        let mut found = false;
        visit::stmt_exprs(s, &mut |e| found |= expr(e));
        visit::stmt_blocks(s, &mut |b| found |= b.stmts.iter().any(nested));
        found
    }
    fn expr(e: &Expr) -> bool {
        match e {
            Expr::Lambda { .. } => false,
            Expr::Postfix { op: PostfixOp::Try, .. } => true,
            Expr::Match { scrutinee, arms, .. } => {
                expr(scrutinee)
                    || arms.iter().any(|a| match &a.body {
                        MatchArmBody::Expr(v) => expr(v),
                        MatchArmBody::Block(b) => b.stmts.iter().any(nested),
                    })
            }
            _ => {
                let mut found = false;
                visit::child_exprs(e, &mut |x| found |= expr(x));
                found
            }
        }
    }
    top(s)
}
