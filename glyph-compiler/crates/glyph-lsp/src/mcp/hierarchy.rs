//! `glyph_implementations` and `glyph_calls`: what implements a type, and who
//! calls whom.
//!
//! Glyph has no interfaces to implement and no classes to extend. The role an
//! interface plays is filled two ways, and both are relations the checker
//! already decides:
//!
//! - **A record of functions** (`type PaymentProcessor = { charge: fn(..) ->
//!   .., cancel: fn(..) -> .. }`). An implementation is a record literal the
//!   checker held to the type at a slot: an annotated `let` or `const`, a
//!   `return` (the literal a factory builds), an argument, a field or an
//!   element of a written literal, an attribute, a `mut`. Any chain of second
//!   names counts (D46). An implementation of a member (`cancel`) is the value
//!   supplied for that field at each implementation.
//! - **A named function type** (`type Handler = fn(Request) -> Response`). An
//!   implementation is a lambda, or the name of a function declaration, the
//!   checker compared at a slot declared with the type.
//!
//! "Held to the type" is read off `TypeMap::value_slots`, which the checker
//! writes where it compares a value against a declared name, so a site is
//! listed exactly when that comparison ran. Everything else is named under
//! `not_counted`: values that fit the type's shape and were never held to it,
//! values that come from npm or `extern_ts`, fields a spread supplies, values
//! passed along rather than constructed, and tests.
//!
//! The call hierarchy is three edge kinds over the same project:
//!
//! - `direct`: the callee is the function's own name (the `CALLS` relation
//!   `glyph_references` and `glyph_impact` read).
//! - `value`: the callee is a binding whose value is decided: a `const`, or a
//!   `let` no `mut` reassigns, initialized with the function's name.
//! - `through_field`: `p.cancel(..)`, a call through a field of a record of
//!   functions. Its far ends are every implementation of that member, so it
//!   is a "may call" edge and never folded into `direct`.
//!
//! Both answers come from one core here, called by the MCP tools and by the
//! LSP's `textDocument/implementation` and call-hierarchy requests, so an
//! editor and an agent cannot be told two things.

use super::*;

use glyph_ast::{Block, Decl, Expr, JsxAttr, JsxChild, JsxElement, LetBinding, MutKind, ObjectField, Stmt};
use glyph_resolver::ResolvedRef;
use glyph_typechecker::{split_type_app, DeclaredName, FnSlotKind};
use crate::analysis::global_dependencies_in;

// ============================================================================
// The project, as either surface sees it
// ============================================================================

/// One member file of a project.
#[derive(Clone)]
pub(crate) struct Member {
    pub path: PathBuf,
    pub module: String,
    pub file: SourceFile,
}

/// A project to answer from: its database and its member files, in path order.
pub(crate) struct View<'a> {
    pub db: &'a dyn Db,
    pub members: Vec<Member>,
}

/// A source range in one file.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Site {
    pub path: PathBuf,
    pub start: u32,
    pub end: u32,
}

/// One file read once: its parse, resolution and source.
struct FileData {
    path: PathBuf,
    module: String,
    file: SourceFile,
    parsed: glyph_db::ParsedModule,
    resolved: glyph_db::Resolved,
    text: String,
}

impl FileData {
    fn module_ast(&self) -> Option<&glyph_ast::Module> {
        self.parsed.module()
    }
    fn resolved_module(&self) -> Option<&ResolvedModule> {
        self.resolved.resolved()
    }
    fn site(&self, start: u32, end: u32) -> Site {
        Site {
            path: self.path.clone(),
            start,
            end,
        }
    }
}

/// Every member read, plus the ones that could not be.
struct Files {
    read: Vec<FileData>,
    unindexed: Vec<(PathBuf, &'static str)>,
}

fn read_files(view: &View<'_>) -> Files {
    let mut read = Vec::new();
    let mut unindexed = Vec::new();
    for m in &view.members {
        let parsed = glyph_db::parse_module(view.db, m.file);
        let resolved = glyph_db::resolve(view.db, m.file);
        if parsed.module().is_none() {
            unindexed.push((m.path.clone(), "the file does not parse, so nothing in it was read"));
            continue;
        }
        if resolved.resolved().is_none() {
            unindexed.push((m.path.clone(), "the file does not resolve, so nothing in it was read"));
            continue;
        }
        read.push(FileData {
            path: m.path.clone(),
            module: m.module.clone(),
            file: m.file,
            parsed,
            resolved,
            text: m.file.source_text(view.db).clone(),
        });
    }
    Files { read, unindexed }
}

// ============================================================================
// Walking the tree
// ============================================================================

/// Every expression in `module`, nested ones and those inside JSX included.
fn each_expr<'a>(module: &'a glyph_ast::Module, f: &mut dyn FnMut(&'a Expr)) {
    for decl in &module.items {
        match decl {
            Decl::Fn(fd) => block_exprs(&fd.body, f),
            Decl::Component(c) => block_exprs(&c.body, f),
            Decl::Const(c) => expr_exprs(&c.value, f),
            Decl::Type(t) => {
                if let Some(pred) = &t.refinement {
                    expr_exprs(pred, f);
                }
            }
            Decl::Interface(_) | Decl::Import(_) => {}
        }
    }
}

fn block_exprs<'a>(block: &'a Block, f: &mut dyn FnMut(&'a Expr)) {
    for stmt in &block.stmts {
        glyph_ast::visit::stmt_exprs(stmt, &mut |e| expr_exprs(e, f));
        glyph_ast::visit::stmt_blocks(stmt, &mut |b| block_exprs(b, f));
    }
}

fn expr_exprs<'a>(e: &'a Expr, f: &mut dyn FnMut(&'a Expr)) {
    f(e);
    glyph_ast::visit::child_exprs(e, &mut |c| expr_exprs(c, f));
    glyph_ast::visit::child_blocks(e, &mut |b| block_exprs(b, f));
    if let Expr::Jsx(el) = e {
        jsx_exprs(el, f);
    }
}

fn jsx_exprs<'a>(el: &'a JsxElement, f: &mut dyn FnMut(&'a Expr)) {
    for attr in &el.attrs {
        match attr {
            JsxAttr::Expr { value, .. } | JsxAttr::Spread { value, .. } => expr_exprs(value, f),
            JsxAttr::String { .. } | JsxAttr::Positional { .. } | JsxAttr::Pattern { .. } => {}
        }
    }
    for child in &el.children {
        match child {
            JsxChild::Element(inner) => jsx_exprs(inner, f),
            JsxChild::Expr(value) => expr_exprs(value, f),
            JsxChild::Text { .. } => {}
        }
    }
}

/// Every statement in `module`, nested blocks included.
fn each_stmt<'a>(module: &'a glyph_ast::Module, f: &mut dyn FnMut(&'a Stmt)) {
    let mut blocks: Vec<&'a Block> = Vec::new();
    for decl in &module.items {
        match decl {
            Decl::Fn(fd) => blocks.push(&fd.body),
            Decl::Component(c) => blocks.push(&c.body),
            _ => {}
        }
    }
    each_expr(module, &mut |e| glyph_ast::visit::child_blocks(e, &mut |b| blocks.push(b)));
    let mut seen: BTreeSet<(u32, u32)> = BTreeSet::new();
    let mut stack = blocks;
    while let Some(b) = stack.pop() {
        if !seen.insert((b.span.start, b.span.end)) {
            continue;
        }
        for stmt in &b.stmts {
            f(stmt);
            glyph_ast::visit::stmt_blocks(stmt, &mut |inner| stack.push(inner));
        }
    }
}

/// Every expression of `module` keyed by its span. Several expressions can
/// share a span (a parenthesized one); the outermost walked first wins, which
/// is the one a slot compares.
fn exprs_by_span(module: &glyph_ast::Module) -> BTreeMap<(u32, u32), &Expr> {
    let mut out = BTreeMap::new();
    each_expr(module, &mut |e| {
        let s = e.span();
        out.entry((s.start, s.end)).or_insert(e);
    });
    out
}

/// The span of every call's callee expression, whole: `p.cancel` in
/// `p.cancel(id)`, `g` in `g(1)`.
fn callee_spans(module: &glyph_ast::Module) -> BTreeSet<(u32, u32)> {
    let mut out = BTreeSet::new();
    each_expr(module, &mut |e| {
        if let Expr::Call { callee, .. } = e {
            let s = callee.span();
            out.insert((s.start, s.end));
        }
    });
    out
}

/// The declaration `module` declares under `name`.
fn decl_named<'m>(module: &'m glyph_ast::Module, name: &str) -> Option<&'m Decl> {
    module
        .items
        .iter()
        .find(|d| d.name().is_some_and(|n| n.as_ref() == name))
}

fn is_callable(decl: &Decl) -> bool {
    matches!(decl, Decl::Fn(_) | Decl::Component(_))
}

/// The global identity the name at `e` resolves to, when `e` is a bare name or
/// a namespace-qualified one (`ns.f`).
fn global_of(file: &FileData, e: &Expr) -> Option<(String, String)> {
    let at = match e {
        Expr::Ident { span, .. } => span.start,
        Expr::Member { object, field, span, optional: false } if matches!(**object, Expr::Ident { .. }) => {
            span.end.checked_sub(field.as_ref().len() as u32)?
        }
        _ => return None,
    };
    match symbol_target_at(file.module_ast()?, file.resolved_module()?, at as usize, &file.text, &file.module)? {
        SymbolTarget::Global { module, name } => Some((module, name)),
        SymbolTarget::Local => None,
    }
}

fn entity(module: &str, name: &str) -> String {
    format!("{module}::{name}")
}

// ============================================================================
// Implementations
// ============================================================================

/// What a type is, for the purpose of being implemented.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TargetKind {
    /// A record: its field names.
    Record { fields: Vec<String> },
    /// A function type.
    FnType,
}

/// The type an implementations question is about.
#[derive(Clone, Debug)]
pub(crate) struct Target {
    /// The declaration as asked.
    pub asked: DeclaredName,
    /// The declaration its chain of second names ends at (D46): the one the
    /// identity is compared by.
    pub end: DeclaredName,
    pub kind: TargetKind,
}

/// Resolve `module::name` to the type an implementations question is about,
/// following second names to the declaration they end at.
pub(crate) fn resolve_target(view: &View<'_>, module: &str, name: &str) -> Result<Target, String> {
    let asked = DeclaredName {
        module: module.to_string(),
        name: name.to_string(),
    };
    let mut current = asked.clone();
    let mut seen: Vec<DeclaredName> = Vec::new();
    loop {
        let Some(member) = view.members.iter().find(|m| m.module == current.module) else {
            let modules: Vec<&str> = view.members.iter().map(|m| m.module.as_str()).collect();
            return Err(format!(
                "no module `{}` in this project, so `{}` names nothing to implement. The project's \
                 modules are: {}.",
                current.module,
                entity(&current.module, &current.name),
                modules.join(", ")
            ));
        };
        let exported = glyph_db::exported_type(view.db, member.file, Arc::from(current.name.as_str()));
        let Some(decl) = exported.decl() else {
            return Err(format!(
                "`{}` is not a `type` declaration. Implementations are answered for a record type \
                 (a record of functions) and for a named function type; for who calls a \
                 function, ask glyph_calls.",
                entity(&current.module, &current.name)
            ));
        };
        let (base, _) = split_type_app(&decl.body);
        let next = match base {
            Ty::Imported { module, name } if !decl.refined => Some(DeclaredName {
                module: module.as_str().to_string(),
                name: name.to_string(),
            }),
            _ => None,
        };
        match next {
            Some(n) if !seen.contains(&n) && n != current => {
                seen.push(current.clone());
                current = n;
            }
            _ => {
                let kind = match &decl.body {
                    Ty::Record { fields } => TargetKind::Record {
                        fields: fields.iter().map(|f| f.name.to_string()).collect(),
                    },
                    Ty::Fn { .. } => TargetKind::FnType,
                    _ => {
                        return Err(format!(
                            "`{}` is not a record or a function type, so nothing implements it. \
                             Implementations are answered for a record type (a record of \
                             functions) and for a named function type. A tagged union's `match` \
                             sites are glyph_variants' answer.",
                            entity(&asked.module, &asked.name)
                        ))
                    }
                };
                return Ok(Target {
                    asked,
                    end: current,
                    kind,
                });
            }
        }
    }
}

/// What the value at an implementation site is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ImplValue {
    /// A record literal. `spread` when it spreads another value in.
    Literal { spread: bool },
    /// A lambda.
    Lambda,
    /// The name of a function declaration, as `module::name`.
    Function(String),
}

/// What is supplied for one member at one implementation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Supplied {
    /// A function declaration, by name.
    Function { entity: String, site: Site },
    /// A lambda written in place.
    Lambda { site: Site },
    /// Some other expression: a call's result, a parameter, a field read.
    Expression { site: Site },
    /// The literal writes no key for the member and spreads another value
    /// in, so which value fills it is not attributed.
    Spread,
    /// The literal writes no key for the member (an optional field).
    Omitted,
}

/// One implementation site.
#[derive(Clone, Debug)]
pub(crate) struct Implementation {
    pub site: Site,
    pub slot: FnSlotKind,
    /// The declared name the slot wrote: the type itself, or a second name.
    pub written_as: DeclaredName,
    pub enclosing: Option<String>,
    /// For a literal returned from a function declaration: that function.
    pub factory: Option<String>,
    pub value: ImplValue,
    /// The member asked about, when one was.
    pub member: Option<Supplied>,
}

/// A value held to the type that is not a construction: a binding, a
/// parameter or a call's result passing an implementation along.
#[derive(Clone, Debug)]
pub(crate) struct Forwarded {
    pub site: Site,
    pub slot: FnSlotKind,
    pub enclosing: Option<String>,
}

/// The whole implementations answer.
pub(crate) struct Implementations {
    pub target: Target,
    pub member: Option<String>,
    pub implementations: Vec<Implementation>,
    pub forwarded: Vec<Forwarded>,
    /// Record literals never held to the type whose keys are exactly its
    /// fields.
    pub structural: Vec<Site>,
    pub unindexed: Vec<(PathBuf, &'static str)>,
}

/// Every implementation of `target` in the project, and of `member` at each.
pub(crate) fn implementations(view: &View<'_>, target: &Target, member: Option<&str>) -> Implementations {
    let files = read_files(view);
    implementations_in(view, &files, target, member)
}

fn implementations_in(
    view: &View<'_>,
    files: &Files,
    target: &Target,
    member: Option<&str>,
) -> Implementations {
    let mut out = Implementations {
        target: target.clone(),
        member: member.map(str::to_string),
        implementations: Vec::new(),
        forwarded: Vec::new(),
        structural: Vec::new(),
        unindexed: files.unindexed.clone(),
    };
    for file in &files.read {
        let Some(module) = file.module_ast() else { continue };
        let types = glyph_db::type_map(view.db, file.file);
        let tm = types.type_map();
        let exprs = exprs_by_span(module);
        let mut held: BTreeSet<(u32, u32)> = BTreeSet::new();
        let mut slots: Vec<((u32, u32), FnSlotKind, DeclaredName)> = Vec::new();
        for (span, entries) in tm.value_slots() {
            for slot in entries {
                if slot.declared.last() == Some(&target.end) {
                    slots.push((span, slot.kind, slot.declared[0].clone()));
                    break;
                }
            }
        }
        slots.sort_by_key(|(span, _, _)| *span);
        for (span, kind, written_as) in slots {
            let Some(value) = exprs.get(&span).copied() else { continue };
            held.insert(span);
            let enclosing = enclosing_decl_name(module, span.0).map(|d| entity(&file.module, &d));
            let site = file.site(span.0, span.1);
            let classified = match (&target.kind, value) {
                (TargetKind::Record { .. }, Expr::Object { fields, .. }) => Some(ImplValue::Literal {
                    spread: fields.iter().any(|f| matches!(f, ObjectField::Spread { .. })),
                }),
                (TargetKind::FnType, Expr::Lambda { .. }) => Some(ImplValue::Lambda),
                (TargetKind::FnType, Expr::Ident { .. } | Expr::Member { .. }) => global_of(file, value)
                    .filter(|(m, n)| names_callable(files, m, n))
                    .map(|(m, n)| ImplValue::Function(entity(&m, &n))),
                _ => None,
            };
            let Some(classified) = classified else {
                out.forwarded.push(Forwarded {
                    site,
                    slot: kind,
                    enclosing,
                });
                continue;
            };
            let factory = match kind {
                FnSlotKind::Return if !inside_lambda(module, span) => enclosing.clone(),
                _ => None,
            };
            let supplied = match (member, value) {
                (Some(m), Expr::Object { fields, .. }) => Some(supplied_for(file, files, fields, m)),
                _ => None,
            };
            out.implementations.push(Implementation {
                site,
                slot: kind,
                written_as,
                enclosing,
                factory,
                value: classified,
                member: supplied,
            });
        }
        if let TargetKind::Record { fields } = &target.kind {
            let want: BTreeSet<&str> = fields.iter().map(String::as_str).collect();
            each_expr(module, &mut |e| {
                let Expr::Object { fields: written, span } = e else { return };
                if held.contains(&(span.start, span.end)) {
                    return;
                }
                let mut keys: BTreeSet<&str> = BTreeSet::new();
                for f in written {
                    match f {
                        ObjectField::KeyValue { key, .. } => {
                            keys.insert(key.as_ref());
                        }
                        ObjectField::Spread { .. } => return,
                    }
                }
                if !keys.is_empty() && keys == want {
                    out.structural.push(file.site(span.start, span.end));
                }
            });
        }
    }
    out
}

/// Whether `module::name` is a function or component declaration this
/// project holds.
fn names_callable(files: &Files, module: &str, name: &str) -> bool {
    files
        .read
        .iter()
        .find(|f| f.module == module)
        .and_then(|f| f.module_ast())
        .and_then(|m| decl_named(m, name))
        .is_some_and(is_callable)
}

/// Whether `span` sits inside a lambda, so a `return` there is the lambda's
/// and not the enclosing declaration's.
fn inside_lambda(module: &glyph_ast::Module, span: (u32, u32)) -> bool {
    let mut inside = false;
    each_expr(module, &mut |e| {
        if let Expr::Lambda { span: l, .. } = e {
            if l.start <= span.0 && span.1 <= l.end && (l.start, l.end) != span {
                inside = true;
            }
        }
    });
    inside
}

/// What one literal supplies for `member`.
fn supplied_for(file: &FileData, files: &Files, fields: &[ObjectField], member: &str) -> Supplied {
    let mut spread = false;
    for f in fields {
        match f {
            ObjectField::KeyValue { key, value, .. } if key.as_ref() == member => {
                let s = value.span();
                let site = file.site(s.start, s.end);
                return match value {
                    Expr::Lambda { .. } => Supplied::Lambda { site },
                    Expr::Ident { .. } | Expr::Member { .. } => match global_of(file, value)
                        .filter(|(m, n)| names_callable(files, m, n))
                    {
                        Some((m, n)) => Supplied::Function {
                            entity: entity(&m, &n),
                            site,
                        },
                        None => Supplied::Expression { site },
                    },
                    _ => Supplied::Expression { site },
                };
            }
            ObjectField::Spread { .. } => spread = true,
            ObjectField::KeyValue { .. } => {}
        }
    }
    match spread {
        true => Supplied::Spread,
        false => Supplied::Omitted,
    }
}

// ============================================================================
// Calls
// ============================================================================

/// Which way a call hierarchy is walked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Direction {
    Incoming,
    Outgoing,
}

/// A node of the call graph.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Node {
    /// A function or component declaration, as `module::name`.
    Entity(String),
    /// A lambda supplied as the implementation of a member.
    Lambda(Site),
}

/// The three edge kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum EdgeKind {
    Direct,
    Value,
    ThroughField,
}

impl EdgeKind {
    pub(crate) fn wire(self) -> &'static str {
        match self {
            EdgeKind::Direct => "direct",
            EdgeKind::Value => "value",
            EdgeKind::ThroughField => "through_field",
        }
    }
}

/// One call edge. `site` is the call: the callee expression, whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Edge {
    pub depth: u32,
    pub kind: EdgeKind,
    /// The caller, or `None` for a call inside no declaration.
    pub from: Option<Node>,
    pub to: Node,
    /// `example` or `doc_run` for a call inside a test the example gate runs.
    pub context: Option<&'static str>,
    pub site: Site,
    /// For a `value` edge: where the binding reads the function's name.
    pub via: Option<Site>,
    /// For a `through_field` edge: the member called, as `module::Record.field`.
    pub field: Option<String>,
    /// The far end is already on the path from the asked function to here.
    pub cycle: bool,
}

/// The whole calls answer.
pub(crate) struct Calls {
    pub entity: String,
    pub direction: Direction,
    pub depth: u32,
    pub edges: Vec<Edge>,
    /// The nodes the depth limit left unexpanded although they have edges.
    pub cut: Vec<Node>,
    /// `through_field` far ends that are neither a function nor a lambda (a
    /// call's result, a parameter), and the sites that supplied them.
    pub unattributed: Vec<(String, Site)>,
    pub unindexed: Vec<(PathBuf, &'static str)>,
}

/// The function or component `module::name` this project declares, or why
/// not.
pub(crate) fn resolve_callable(view: &View<'_>, module: &str, name: &str) -> Result<(), String> {
    let Some(member) = view.members.iter().find(|m| m.module == module) else {
        let modules: Vec<&str> = view.members.iter().map(|m| m.module.as_str()).collect();
        return Err(format!(
            "no module `{module}` in this project. The project's modules are: {}.",
            modules.join(", ")
        ));
    };
    let parsed = glyph_db::parse_module(view.db, member.file);
    let Some(m) = parsed.module() else {
        return Err(format!("`{module}` does not parse, so its declarations cannot be read"));
    };
    match decl_named(m, name) {
        Some(d) if is_callable(d) => Ok(()),
        Some(_) => Err(format!(
            "`{module}::{name}` is not a function or a component, so nothing calls it. For the \
             sites that name it, ask glyph_references; for what implements a type, ask \
             glyph_implementations."
        )),
        None => Err(format!("module `{module}` declares no `{name}`")),
    }
}

/// The call hierarchy of `module::name`, `depth` levels deep.
pub(crate) fn calls(view: &View<'_>, module: &str, name: &str, direction: Direction, depth: u32) -> Calls {
    let files = read_files(view);
    let graph = Graph::new(view, &files);
    let root = Node::Entity(entity(module, name));
    let mut out = Calls {
        entity: entity(module, name),
        direction,
        depth,
        edges: Vec::new(),
        cut: Vec::new(),
        unattributed: Vec::new(),
        unindexed: files.unindexed.clone(),
    };
    // The first path that reached each node, for the cycle test.
    let mut parent: BTreeMap<Node, Option<Node>> = BTreeMap::new();
    parent.insert(root.clone(), None);
    let mut frontier = vec![root];
    for level in 1..=depth {
        let mut next: Vec<Node> = Vec::new();
        for node in &frontier {
            let ancestors = {
                let mut on_path: BTreeSet<Node> = BTreeSet::new();
                let mut at = Some(node.clone());
                while let Some(n) = at {
                    at = parent.get(&n).cloned().flatten();
                    on_path.insert(n);
                }
                on_path
            };
            let (edges, unattributed) = graph.level(node, direction);
            out.unattributed.extend(unattributed);
            for mut edge in edges {
                edge.depth = level;
                let far = match direction {
                    Direction::Incoming => edge.from.clone(),
                    Direction::Outgoing => Some(edge.to.clone()),
                };
                if let Some(far) = far {
                    edge.cycle = edge.context.is_none() && ancestors.contains(&far);
                    let expandable =
                        !edge.cycle && edge.context.is_none() && matches!(far, Node::Entity(_));
                    if expandable && !parent.contains_key(&far) {
                        parent.insert(far.clone(), Some(node.clone()));
                        next.push(far);
                    }
                }
                out.edges.push(edge);
            }
        }
        frontier = next;
    }
    for node in frontier {
        if !graph.level(&node, direction).0.is_empty() {
            out.cut.push(node);
        }
    }
    out.unattributed.sort();
    out.unattributed.dedup();
    out
}

/// The project indexed once for a calls question.
struct Graph<'f> {
    view_db: &'f dyn Db,
    files: &'f Files,
    /// Per member: its callee spans, keyed by path.
    callees: BTreeMap<PathBuf, BTreeSet<(u32, u32)>>,
    /// Every `through_field` call site: the record, the field, the call.
    field_calls: Vec<(DeclaredName, String, Site, Option<String>)>,
    /// Every member a function declaration is supplied for: the function,
    /// the record, the field.
    supplied: Vec<(String, DeclaredName, String)>,
    /// The implementations of each member, computed on first use.
    member_impls: std::cell::RefCell<BTreeMap<(DeclaredName, String), Vec<Supplied>>>,
}

impl<'f> Graph<'f> {
    fn new(view: &View<'f>, files: &'f Files) -> Self {
        let mut callees = BTreeMap::new();
        let mut field_calls = Vec::new();
        let mut supplied = Vec::new();
        for file in &files.read {
            let Some(module) = file.module_ast() else { continue };
            let spans = callee_spans(module);
            for site in glyph_db::field_uses(view.db, file.file).sites() {
                let FieldOwner::Declared { module: rm, name: rn } = site.owner() else { continue };
                if site.access() != FieldAccess::Read {
                    continue;
                }
                let s = site.span();
                if !spans.contains(&(s.start, s.end)) {
                    continue;
                }
                field_calls.push((
                    DeclaredName {
                        module: rm.clone(),
                        name: rn.clone(),
                    },
                    site.field().to_string(),
                    file.site(s.start, s.end),
                    enclosing_decl_name(module, s.start).map(|d| entity(&file.module, &d)),
                ));
            }
            let types = glyph_db::type_map(view.db, file.file);
            let exprs = exprs_by_span(module);
            for (span, entries) in types.type_map().value_slots() {
                let Some(Expr::Object { fields, .. }) = exprs.get(&span).copied() else { continue };
                let Some(record) = entries.first().and_then(|s| s.declared.last()) else { continue };
                for f in fields {
                    let ObjectField::KeyValue { key, value, .. } = f else { continue };
                    if let Some((m, n)) = global_of(file, value).filter(|(m, n)| names_callable(files, m, n)) {
                        supplied.push((entity(&m, &n), record.clone(), key.to_string()));
                    }
                }
            }
            callees.insert(file.path.clone(), spans);
        }
        supplied.sort();
        supplied.dedup();
        Graph {
            view_db: view.db,
            files,
            callees,
            field_calls,
            supplied,
            member_impls: std::cell::RefCell::new(BTreeMap::new()),
        }
    }

    fn file(&self, module: &str) -> Option<&'f FileData> {
        self.files.read.iter().find(|f| f.module == module)
    }

    /// The values supplied for `record.field` at every implementation.
    fn member_values(&self, record: &DeclaredName, field: &str) -> Vec<Supplied> {
        let key = (record.clone(), field.to_string());
        if let Some(found) = self.member_impls.borrow().get(&key) {
            return found.clone();
        }
        let members: Vec<Member> = self
            .files
            .read
            .iter()
            .map(|f| Member {
                path: f.path.clone(),
                module: f.module.clone(),
                file: f.file,
            })
            .collect();
        let view = View {
            db: self.view_db,
            members,
        };
        let values = match resolve_target(&view, &record.module, &record.name) {
            Ok(target) => implementations_in(&view, self.files, &target, Some(field))
                .implementations
                .into_iter()
                .filter_map(|i| i.member)
                .collect(),
            Err(_) => Vec::new(),
        };
        self.member_impls.borrow_mut().insert(key, values.clone());
        values
    }

    /// The edges one level out of `node`, plus the `through_field` far ends
    /// no function or lambda fills.
    fn level(&self, node: &Node, direction: Direction) -> (Vec<Edge>, Vec<(String, Site)>) {
        let Node::Entity(e) = node else {
            return (Vec::new(), Vec::new());
        };
        let Some((module, name)) = e.rsplit_once("::") else {
            return (Vec::new(), Vec::new());
        };
        let mut edges = match direction {
            Direction::Incoming => self.incoming(module, name),
            Direction::Outgoing => return self.outgoing(module, name),
        };
        edges.sort_by(|a, b| (&a.site, a.kind).cmp(&(&b.site, b.kind)));
        (edges, Vec::new())
    }

    fn incoming(&self, module: &str, name: &str) -> Vec<Edge> {
        let target = Node::Entity(entity(module, name));
        let mut edges = Vec::new();
        self.direct_callers(module, name, &target, EdgeKind::Direct, None, &mut edges);
        // `value`: a binding decided to hold this function, then called.
        for file in &self.files.read {
            let (Some(m), Some(resolved)) = (file.module_ast(), file.resolved_module()) else { continue };
            for decl in &m.items {
                let Decl::Const(c) = decl else { continue };
                if global_of(file, &c.value).as_ref().map(|(a, b)| (a.as_str(), b.as_str())) != Some((module, name)) {
                    continue;
                }
                let s = c.value.span();
                let via = file.site(s.start, s.end);
                self.direct_callers(&file.module, c.name.as_ref(), &target, EdgeKind::Value, Some(via), &mut edges);
            }
            let bindings = decided_bindings(self.files, file, m, resolved);
            let callees = self.callees.get(&file.path).cloned().unwrap_or_default();
            for ((start, end), r) in resolved.resolutions.iter().map(|(s, r)| ((s.start, s.end), r)) {
                let ResolvedRef::Local(def) = r else { continue };
                let Some(binding) = bindings.get(&def) else { continue };
                if binding.function.0 != module || binding.function.1 != name || !callees.contains(&(start, end)) {
                    continue;
                }
                edges.push(Edge {
                    depth: 0,
                    kind: EdgeKind::Value,
                    from: enclosing_decl_name(m, start).map(|d| Node::Entity(entity(&file.module, &d))),
                    to: target.clone(),
                    context: None,
                    site: file.site(start, end),
                    via: Some(binding.via.clone()),
                    field: None,
                    cycle: false,
                });
            }
        }
        // `through_field`: every call of a member this function is supplied for.
        let here = entity(module, name);
        for (function, record, field) in &self.supplied {
            if *function != here {
                continue;
            }
            for (r, f, site, caller) in &self.field_calls {
                if r != record || f != field {
                    continue;
                }
                edges.push(Edge {
                    depth: 0,
                    kind: EdgeKind::ThroughField,
                    from: caller.clone().map(Node::Entity),
                    to: target.clone(),
                    context: None,
                    site: site.clone(),
                    via: None,
                    field: Some(format!("{}::{}.{}", record.module, record.name, field)),
                    cycle: false,
                });
            }
        }
        edges
    }

    /// Every site that calls `module::name` by its own name, tests included,
    /// as edges of `kind` into `target`.
    fn direct_callers(
        &self,
        module: &str,
        name: &str,
        target: &Node,
        kind: EdgeKind,
        via: Option<Site>,
        edges: &mut Vec<Edge>,
    ) {
        for file in &self.files.read {
            let gate = glyph_db::test_view(self.view_db, file.file);
            let vtext = gate.text(&file.text);
            let (Some(vm), Some(vr)) = (gate.parsed().module(), gate.resolved().resolved()) else { continue };
            for span in global_relations_in(vm, vr, &file.module, module, name, vtext, false) {
                if span.relation != Relation::Calls {
                    continue;
                }
                let test = gate.region_of(span.start, span.end);
                let (start, end) = match test {
                    Some(region) => match region.map(span.start, span.end) {
                        Some(mapped) => mapped,
                        None => continue,
                    },
                    None => (span.start, span.end),
                };
                let caller = match test {
                    Some(region) => Some(region.decl.clone()),
                    None => file.module_ast().and_then(|m| enclosing_decl_name(m, start)),
                };
                edges.push(Edge {
                    depth: 0,
                    kind,
                    from: caller.map(|d| Node::Entity(entity(&file.module, &d))),
                    to: target.clone(),
                    context: test.map(|r| r.context.wire()),
                    site: file.site(start, end),
                    via: via.clone(),
                    field: None,
                    cycle: false,
                });
            }
        }
    }

    fn outgoing(&self, module: &str, name: &str) -> (Vec<Edge>, Vec<(String, Site)>) {
        let from = Some(Node::Entity(entity(module, name)));
        let mut edges = Vec::new();
        let mut unattributed = Vec::new();
        let Some(file) = self.file(module) else {
            return (edges, unattributed);
        };
        let (Some(m), Some(resolved)) = (file.module_ast(), file.resolved_module()) else {
            return (edges, unattributed);
        };
        let Some(decl) = decl_named(m, name) else {
            return (edges, unattributed);
        };
        let extent = (decl.span().start, decl.span().end);
        let callees = self.callees.get(&file.path).cloned().unwrap_or_default();
        for dep in global_dependencies_in(m, resolved, &file.module, extent, &file.text) {
            if dep.span.relation != Relation::Calls {
                continue;
            }
            let Some(target_file) = self.file(&dep.module) else { continue };
            let Some(target_decl) = target_file.module_ast().and_then(|tm| decl_named(tm, &dep.name)) else {
                continue;
            };
            let site = file.site(dep.span.start, dep.span.end);
            match target_decl {
                d if is_callable(d) => edges.push(Edge {
                    depth: 0,
                    kind: EdgeKind::Direct,
                    from: from.clone(),
                    to: Node::Entity(entity(&dep.module, &dep.name)),
                    context: None,
                    site,
                    via: None,
                    field: None,
                    cycle: false,
                }),
                Decl::Const(c) => {
                    let Some((fm, fname)) =
                        global_of(target_file, &c.value).filter(|(a, b)| names_callable(self.files, a, b))
                    else {
                        continue;
                    };
                    let s = c.value.span();
                    edges.push(Edge {
                        depth: 0,
                        kind: EdgeKind::Value,
                        from: from.clone(),
                        to: Node::Entity(entity(&fm, &fname)),
                        context: None,
                        site,
                        via: Some(target_file.site(s.start, s.end)),
                        field: None,
                        cycle: false,
                    });
                }
                _ => {}
            }
        }
        let bindings = decided_bindings(self.files, file, m, resolved);
        for (span, r) in resolved.resolutions.iter() {
            let (start, end) = (span.start, span.end);
            if start < extent.0 || end > extent.1 || !callees.contains(&(start, end)) {
                continue;
            }
            let ResolvedRef::Local(def) = r else { continue };
            let Some(binding) = bindings.get(&def) else { continue };
            edges.push(Edge {
                depth: 0,
                kind: EdgeKind::Value,
                from: from.clone(),
                to: Node::Entity(entity(&binding.function.0, &binding.function.1)),
                context: None,
                site: file.site(start, end),
                via: Some(binding.via.clone()),
                field: None,
                cycle: false,
            });
        }
        for (record, field, site, _) in &self.field_calls {
            if site.path != file.path || site.start < extent.0 || site.end > extent.1 {
                continue;
            }
            let field_name = format!("{}::{}.{}", record.module, record.name, field);
            for value in self.member_values(record, field) {
                let to = match value {
                    Supplied::Function { entity, .. } => Node::Entity(entity),
                    Supplied::Lambda { site } => Node::Lambda(site),
                    Supplied::Expression { site } => {
                        unattributed.push((field_name.clone(), site));
                        continue;
                    }
                    Supplied::Spread | Supplied::Omitted => continue,
                };
                edges.push(Edge {
                    depth: 0,
                    kind: EdgeKind::ThroughField,
                    from: from.clone(),
                    to,
                    context: None,
                    site: site.clone(),
                    via: None,
                    field: Some(field_name.clone()),
                    cycle: false,
                });
            }
        }
        edges.sort_by(|a, b| (&a.site, a.kind, &a.to).cmp(&(&b.site, b.kind, &b.to)));
        edges.dedup();
        (edges, unattributed)
    }
}

/// A local `let` decided to hold a function: initialized with its name and
/// never reassigned.
struct Binding {
    function: (String, String),
    via: Site,
}

/// Every decided binding in `module`, keyed by the definition-site offset the
/// resolver keys a local by.
fn decided_bindings(
    files: &Files,
    file: &FileData,
    module: &glyph_ast::Module,
    resolved: &ResolvedModule,
) -> BTreeMap<u32, Binding> {
    let mut lets: Vec<(&glyph_ast::LetStmt, &glyph_ast::Ident)> = Vec::new();
    let mut reassigned: BTreeSet<u32> = BTreeSet::new();
    each_stmt(module, &mut |stmt| match stmt {
        Stmt::Let(l) => {
            if let LetBinding::Name(n) = &l.binding {
                lets.push((l, n));
            }
        }
        Stmt::Mut(m) => {
            if let MutKind::Assign { target: Expr::Ident { span, .. }, .. } = &m.kind {
                if let Some(ResolvedRef::Local(def)) = resolved.resolutions.get(*span) {
                    reassigned.insert(def);
                }
            }
        }
        _ => {}
    });
    let mut out = BTreeMap::new();
    for (l, name) in lets {
        let Some((fm, fname)) = global_of(file, &l.value) else { continue };
        let text_head = file.text.get(l.span.start as usize..l.value.span().start as usize).unwrap_or("");
        let Some(rel) = text_head.find(name.as_ref()) else { continue };
        let name_start = l.span.start + rel as u32;
        let keys = [l.span.start, name_start];
        if keys.iter().any(|k| reassigned.contains(k)) {
            continue;
        }
        let s = l.value.span();
        for k in keys {
            out.insert(
                k,
                Binding {
                    function: (fm.clone(), fname.clone()),
                    via: file.site(s.start, s.end),
                },
            );
        }
    }
    // A binding initialized with something that is not a function this
    // project declares is not a call edge into one.
    out.retain(|_, b| names_callable(files, &b.function.0, &b.function.1));
    out
}

// ============================================================================
// The MCP tools
// ============================================================================

/// The project an entity-addressed call is answered in, and its members.
fn entity_project<'s>(args: &Value, server: &'s mut Server) -> Result<(PathBuf, &'s Project), String> {
    let root = server.root.clone();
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
    Ok((root, server.project(&project_root, &target)))
}

/// The view an MCP call answers from: the project's members, in path order.
fn project_view(project: &Project) -> View<'_> {
    View {
        db: &project.db,
        members: project
            .searched()
            .into_iter()
            .map(|(p, f)| Member {
                path: p.to_path_buf(),
                module: f.module_path.clone(),
                file: f.file,
            })
            .collect(),
    }
}

/// Renders sites as `{ path, range }`, reading each file's text once.
struct Render<'v> {
    view: &'v View<'v>,
    root: PathBuf,
    texts: std::cell::RefCell<BTreeMap<PathBuf, (String, Arc<LineIndex>)>>,
}

impl<'v> Render<'v> {
    fn new(view: &'v View<'v>, root: PathBuf) -> Self {
        Render {
            view,
            root,
            texts: std::cell::RefCell::new(BTreeMap::new()),
        }
    }

    fn text(&self, path: &Path) -> (String, Arc<LineIndex>) {
        if let Some(found) = self.texts.borrow().get(path) {
            return found.clone();
        }
        let text = self
            .view
            .members
            .iter()
            .find(|m| m.path == path)
            .map(|m| m.file.source_text(self.view.db).clone())
            .unwrap_or_default();
        let index = Arc::new(LineIndex::new(&text));
        self.texts
            .borrow_mut()
            .insert(path.to_path_buf(), (text.clone(), Arc::clone(&index)));
        (text, index)
    }

    fn site(&self, site: &Site) -> Value {
        let (text, index) = self.text(&site.path);
        json!({
            "path": display_path(&self.root, &site.path),
            "range": range_json(&index, &text, site.start, site.end),
        })
    }

    fn sites(&self, sites: &[Site]) -> Vec<Value> {
        sites.iter().map(|s| self.site(s)).collect()
    }

    /// `lambda at pay.glyph:12:5`, 1-based, for a lambda that is a node.
    fn node(&self, node: &Node) -> String {
        match node {
            Node::Entity(e) => e.clone(),
            Node::Lambda(site) => {
                let (text, index) = self.text(&site.path);
                let (line, col) = index.position(&text, site.start as usize);
                format!("lambda at {}:{}:{}", display_path(&self.root, &site.path), line + 1, col + 1)
            }
        }
    }
}

fn declared_wire(d: &DeclaredName) -> String {
    entity(&d.module, &d.name)
}

const NOT_COUNTED_STRUCTURAL_RECORD: &str = "a record literal whose keys are the type's fields and that the checker never held to the type. Nothing related it to the type, so listing it would be a guess; each one is named under `sites`.";
const NOT_COUNTED_STRUCTURAL_FN: &str = "a function whose signature fits the type and that is never used where the type is declared. Nothing related it to the type, so listing it would be a guess.";
const NOT_COUNTED_FORWARDED: &str = "a value held to the type that constructs nothing: a binding, a parameter, a constant's name or a call's result, passing along an implementation built elsewhere. The construction is listed at its own site; each value is named under `sites`.";
const NOT_COUNTED_SPREAD: &str = "a member a spread supplies. A literal that spreads another value in is listed, with `spread: true`, and where it writes no key for the member asked about, that member's value is not attributed.";
const NOT_COUNTED_BOUNDARY: &str = "a value from an npm package or an `extern_ts` escape. The checker reads no Glyph declaration there, so it never holds such a value to the type.";
const NOT_COUNTED_TESTS: &str = "a value inside an `@example` or a `@doc` `glyph @run` fence. The example gate types those; this relation is read from the checker's pass over the program.";

/// `glyph_implementations`.
pub(super) fn tool_implementations(args: &Value, server: &mut Server) -> Result<String, String> {
    let (module, name, field) = read_entity(args)?;
    let member = match (args.get("member"), field) {
        (Some(Value::String(m)), None) if !m.is_empty() => Some(m.clone()),
        (Some(Value::String(m)), Some(f)) if *m != f => {
            return Err(format!(
                "`entity` names the member `{f}` and `member` names `{m}`. Send one of them."
            ))
        }
        (None | Some(Value::Null), f) => f,
        (Some(Value::String(m)), Some(_)) => Some(m.clone()),
        (Some(other), _) => return Err(format!("`member` must be a field name, got `{other}`")),
    };
    if let Some(why) = stdlib_entity_refusal(&module, &name, None) {
        return Err(why);
    }
    let (root, project) = entity_project(args, server)?;
    let view = project_view(project);
    let target = resolve_target(&view, &module, &name)?;
    if let Some(m) = &member {
        match &target.kind {
            TargetKind::FnType => {
                return Err(format!(
                    "`{}` is a function type and has no members. Leave `member` out to list the \
                     functions and lambdas that implement it.",
                    declared_wire(&target.asked)
                ))
            }
            TargetKind::Record { fields } if !fields.contains(m) => {
                return Err(format!(
                    "`{}` declares no field `{m}`. Its fields are: {}.",
                    declared_wire(&target.asked),
                    fields.join(", ")
                ))
            }
            TargetKind::Record { .. } => {}
        }
    }
    let answer = implementations(&view, &target, member.as_deref());
    Ok(to_json(&implementations_value(&view, root, &answer)))
}

fn implementations_value(view: &View<'_>, root: PathBuf, answer: &Implementations) -> Value {
    let render = Render::new(view, root);
    let record = matches!(answer.target.kind, TargetKind::Record { .. });
    let implementations: Vec<Value> = answer
        .implementations
        .iter()
        .map(|i| {
            let mut v = render.site(&i.site);
            let (value, function, spread) = match &i.value {
                ImplValue::Literal { spread } => ("literal", None, Some(*spread)),
                ImplValue::Lambda => ("lambda", None, None),
                ImplValue::Function(e) => ("function", Some(e.clone()), None),
            };
            v["slot"] = json!(i.slot.wire());
            v["written_as"] = json!(declared_wire(&i.written_as));
            v["enclosing"] = json!(i.enclosing);
            v["factory"] = json!(i.factory);
            v["value"] = json!(value);
            v["function"] = json!(function);
            if let Some(spread) = spread {
                v["spread"] = json!(spread);
            }
            if let Some(supplied) = &i.member {
                v["member"] = supplied_value(&render, supplied);
            }
            v
        })
        .collect();
    let mut not_counted = vec![json!({
        "class": "structural",
        "why": if record { NOT_COUNTED_STRUCTURAL_RECORD } else { NOT_COUNTED_STRUCTURAL_FN },
        "sites": render.sites(&answer.structural),
    })];
    not_counted.push(json!({
        "class": "forwarded",
        "why": NOT_COUNTED_FORWARDED,
        "sites": answer.forwarded.iter().map(|f| {
            let mut v = render.site(&f.site);
            v["slot"] = json!(f.slot.wire());
            v["enclosing"] = json!(f.enclosing);
            v
        }).collect::<Vec<_>>(),
    }));
    if record {
        let spread: Vec<Site> = answer
            .implementations
            .iter()
            .filter(|i| match &i.member {
                Some(s) => *s == Supplied::Spread,
                None => matches!(i.value, ImplValue::Literal { spread: true }),
            })
            .map(|i| i.site.clone())
            .collect();
        not_counted.push(json!({ "class": "spread", "why": NOT_COUNTED_SPREAD, "sites": render.sites(&spread) }));
    }
    not_counted.push(json!({ "class": "boundary", "why": NOT_COUNTED_BOUNDARY }));
    not_counted.push(json!({ "class": "tests", "why": NOT_COUNTED_TESTS }));
    json!({
        "entity": declared_wire(&answer.target.asked),
        "declaration": declared_wire(&answer.target.end),
        "kind": if record { "record" } else { "function_type" },
        "member": answer.member,
        "guarantee": "Exact: a site is listed exactly when the checker held the value there to this type, through any second name (D46), in a module this project holds.",
        "implementations": implementations,
        "not_counted": not_counted,
        "unindexed": answer.unindexed.iter().map(|(p, why)| json!({
            "path": display_path(&render.root, p),
            "why": why,
        })).collect::<Vec<_>>(),
    })
}

fn supplied_value(render: &Render<'_>, supplied: &Supplied) -> Value {
    let (kind, function, site) = match supplied {
        Supplied::Function { entity, site } => ("function", Some(entity.clone()), Some(site)),
        Supplied::Lambda { site } => ("lambda", None, Some(site)),
        Supplied::Expression { site } => ("expression", None, Some(site)),
        Supplied::Spread => ("spread", None, None),
        Supplied::Omitted => ("omitted", None, None),
    };
    let mut v = json!({ "supplied": kind, "function": function });
    match site {
        Some(s) => {
            let at = render.site(s);
            v["path"] = at["path"].clone();
            v["range"] = at["range"].clone();
        }
        None => {
            v["path"] = Value::Null;
            v["range"] = Value::Null;
        }
    }
    v
}

const CALLS_NOT_COUNTED: &[(&str, &str)] = &[
    ("parameter", "a call through a parameter or a binding whose value is not decided, such as `h(s)` with `h: Handler`. glyph_implementations on the parameter's type lists what may be passed."),
    ("boundary", "a call into the stdlib or an npm package, and whatever an `extern_ts` body calls. Their far ends are not this project's declarations."),
    ("constructor", "applying a tagged-union variant (`Ok(3)`), which builds a value and calls no function."),
    ("lambda", "a lambda's own calls, which are listed as calls of the declaration that contains it. A lambda reached through a field is a leaf."),
];

/// `glyph_calls`.
pub(super) fn tool_calls(args: &Value, server: &mut Server) -> Result<String, String> {
    let (module, name, field) = read_entity(args)?;
    if field.is_some() {
        return Err(
            "`entity` names a record field. glyph_calls takes a function's `module::name`; for \
             the calls through a field, ask glyph_calls on a function that implements it, or \
             glyph_references on the field."
                .to_string(),
        );
    }
    let direction = match args.get("direction").and_then(|d| d.as_str()) {
        Some("incoming") => Direction::Incoming,
        Some("outgoing") => Direction::Outgoing,
        _ => {
            return Err(
                "`direction` is required: `incoming` for who calls the function, `outgoing` for \
                 what it calls."
                    .to_string(),
            )
        }
    };
    let depth = match args.get("depth") {
        None | Some(Value::Null) => 1,
        Some(v) => match v.as_u64() {
            Some(n @ 1..=3) => n as u32,
            _ => return Err(format!("`depth` is 1, 2 or 3, got `{v}`")),
        },
    };
    if let Some(why) = stdlib_entity_refusal(&module, &name, None) {
        return Err(why);
    }
    let (root, project) = entity_project(args, server)?;
    let view = project_view(project);
    resolve_callable(&view, &module, &name)?;
    let answer = calls(&view, &module, &name, direction, depth);
    Ok(to_json(&calls_value(&view, root, &answer)))
}

fn calls_value(view: &View<'_>, root: PathBuf, answer: &Calls) -> Value {
    let render = Render::new(view, root);
    let edges: Vec<Value> = answer
        .edges
        .iter()
        .map(|e| {
            let mut v = render.site(&e.site);
            v["depth"] = json!(e.depth);
            v["kind"] = json!(e.kind.wire());
            v["may_call"] = json!(e.kind == EdgeKind::ThroughField);
            v["from"] = json!(e.from.as_ref().map(|n| render.node(n)));
            if e.from.is_none() {
                v["from_absent"] = json!(MODULE_LEVEL);
            }
            v["to"] = json!(render.node(&e.to));
            v["context"] = json!(e.context);
            v["cycle"] = json!(e.cycle);
            if let Some(via) = &e.via {
                v["via"] = render.site(via);
            }
            if let Some(field) = &e.field {
                v["field"] = json!(field);
            }
            v
        })
        .collect();
    let mut not_counted: Vec<Value> = CALLS_NOT_COUNTED
        .iter()
        .map(|(class, why)| json!({ "class": class, "why": why }))
        .collect();
    not_counted.push(json!({
        "class": "unattributed",
        "why": "a `through_field` far end that is neither a function declaration nor a lambda: a call's result or a parameter supplied for the member. Each one is named under `sites`.",
        "sites": answer.unattributed.iter().map(|(field, s)| {
            let mut v = render.site(s);
            v["field"] = json!(field);
            v
        }).collect::<Vec<_>>(),
    }));
    json!({
        "entity": answer.entity,
        "direction": match answer.direction { Direction::Incoming => "incoming", Direction::Outgoing => "outgoing" },
        "guarantee": "`direct` edges are the CALLS relation glyph_references and glyph_impact read; `value` edges go through a `const`, or a `let` no `mut` reassigns, initialized with the function's name; `through_field` edges go through a field of a record of functions to every implementation glyph_implementations lists for it, and say `may_call`.",
        "edges": edges,
        "budget": {
            "depth": answer.depth,
            "cut": !answer.cut.is_empty(),
            "unexpanded": answer.cut.iter().map(|n| render.node(n)).collect::<Vec<_>>(),
        },
        "not_counted": not_counted,
        "unindexed": answer.unindexed.iter().map(|(p, why)| json!({
            "path": display_path(&render.root, p),
            "why": why,
        })).collect::<Vec<_>>(),
    })
}

// ============================================================================
// The LSP side: the same answers, at a position
// ============================================================================

/// The member file at `path`, with its parse and resolution.
fn file_at(view: &View<'_>, path: &Path) -> Option<FileData> {
    let m = view.members.iter().find(|m| m.path == path)?;
    let parsed = glyph_db::parse_module(view.db, m.file);
    let resolved = glyph_db::resolve(view.db, m.file);
    parsed.module()?;
    resolved.resolved()?;
    Some(FileData {
        path: m.path.clone(),
        module: m.module.clone(),
        file: m.file,
        parsed,
        resolved,
        text: m.file.source_text(view.db).clone(),
    })
}

/// The source text of a member, for turning a site into a range.
pub(crate) fn text_of(view: &View<'_>, path: &Path) -> Option<String> {
    view.members
        .iter()
        .find(|m| m.path == path)
        .map(|m| m.file.source_text(view.db).clone())
}

/// What `textDocument/implementation` answers at `offset` in `path`: on a
/// type's name, its implementations; on a field name inside a record type's
/// declaration, the value each implementation supplies for that field.
/// `None` where the position names no record or function type.
pub(crate) fn implementation_sites_at(view: &View<'_>, path: &Path, offset: usize) -> Option<Vec<Site>> {
    let file = file_at(view, path)?;
    let module = file.module_ast()?;
    let mut asked: Option<(String, String, Option<String>)> = None;
    for decl in &module.items {
        let Decl::Type(td) = decl else { continue };
        let glyph_ast::TypeExpr::Record { fields, .. } = &td.body else { continue };
        for f in fields {
            let name_end = f.span.start as usize + f.name.len();
            if (f.span.start as usize) <= offset && offset <= name_end {
                asked = Some((file.module.clone(), td.name.to_string(), Some(f.name.to_string())));
            }
        }
    }
    let (m, n, member) = match asked {
        Some(a) => a,
        None => match symbol_target_at(module, file.resolved_module()?, offset, &file.text, &file.module)? {
            SymbolTarget::Global { module, name } => (module, name, None),
            SymbolTarget::Local => return None,
        },
    };
    let target = resolve_target(view, &m, &n).ok()?;
    let answer = implementations(view, &target, member.as_deref());
    let sites = match member {
        None => answer.implementations.into_iter().map(|i| i.site).collect(),
        Some(_) => answer
            .implementations
            .into_iter()
            .filter_map(|i| match i.member? {
                Supplied::Function { site, .. } | Supplied::Lambda { site } | Supplied::Expression { site } => {
                    Some(site)
                }
                Supplied::Spread | Supplied::Omitted => None,
            })
            .collect(),
    };
    Some(sites)
}

/// The function or component whose name is at `offset` in `path`, as
/// `module::name`.
pub(crate) fn callable_at(view: &View<'_>, path: &Path, offset: usize) -> Option<String> {
    let file = file_at(view, path)?;
    let module = file.module_ast()?;
    let SymbolTarget::Global { module: m, name: n } =
        symbol_target_at(module, file.resolved_module()?, offset, &file.text, &file.module)?
    else {
        return None;
    };
    resolve_callable(view, &m, &n).ok()?;
    Some(entity(&m, &n))
}

/// A call hierarchy item: a node, where it is, and the span of its name.
pub(crate) struct Item {
    pub name: String,
    pub path: PathBuf,
    pub range: (u32, u32),
    pub selection: (u32, u32),
}

/// The item for `node`.
pub(crate) fn item_for(view: &View<'_>, node: &Node) -> Option<Item> {
    match node {
        Node::Lambda(site) => Some(Item {
            name: "fn".to_string(),
            path: site.path.clone(),
            range: (site.start, site.end),
            selection: (site.start, site.start + 2),
        }),
        Node::Entity(e) => {
            let (m, n) = e.rsplit_once("::")?;
            let member = view.members.iter().find(|x| x.module == m)?;
            let parsed = glyph_db::parse_module(view.db, member.file);
            let decl = decl_named(parsed.module()?, n)?;
            let text = member.file.source_text(view.db);
            let span = decl.span();
            let head = text.get(span.start as usize..span.end as usize)?;
            let at = find_word(head, n).map(|i| span.start + i as u32).unwrap_or(span.start);
            Some(Item {
                name: n.to_string(),
                path: member.path.clone(),
                range: (span.start, span.end),
                selection: (at, at + n.len() as u32),
            })
        }
    }
}

/// The first whole-word occurrence of `word` in `text`.
fn find_word(text: &str, word: &str) -> Option<usize> {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut from = 0;
    while let Some(i) = text[from..].find(word) {
        let at = from + i;
        let before = text[..at].chars().next_back().is_none_or(|c| !ident(c));
        let after = text[at + word.len()..].chars().next().is_none_or(|c| !ident(c));
        if before && after {
            return Some(at);
        }
        from = at + word.len();
    }
    None
}

/// One level of calls into or out of `entity`, grouped by the node at the
/// other end, as `callHierarchy/incomingCalls` and `outgoingCalls` answer.
/// The same edges `glyph_calls` answers at depth 1.
pub(crate) fn call_level(view: &View<'_>, entity: &str, direction: Direction) -> Vec<(Node, Vec<Site>)> {
    let Some((m, n)) = entity.rsplit_once("::") else { return Vec::new() };
    let answer = calls(view, m, n, direction, 1);
    let mut grouped: BTreeMap<Node, Vec<Site>> = BTreeMap::new();
    for edge in answer.edges {
        let far = match direction {
            Direction::Incoming => edge.from,
            Direction::Outgoing => Some(edge.to),
        };
        let Some(far) = far else { continue };
        let sites = grouped.entry(far).or_default();
        if !sites.contains(&edge.site) {
            sites.push(edge.site);
        }
    }
    grouped.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// The fixture `check_exact_or_absent.py` reads as `implementation-sites`.
    const PAY: &str = include_str!("../../../../../tests/exact-or-absent/implementation-sites/src/pay.glyph");
    const SHOP: &str = include_str!("../../../../../tests/exact-or-absent/implementation-sites/src/shop.glyph");

    fn fixture() -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "glyph_hierarchy_{}_{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("package.json"), "{ \"name\": \"fx\", \"private\": true, \"glyph\": {} }\n").unwrap();
        std::fs::write(dir.join("src/pay.glyph"), PAY).unwrap();
        std::fs::write(dir.join("src/shop.glyph"), SHOP).unwrap();
        dir
    }

    fn ask(server: &mut Server, tool: &str, args: Value) -> Value {
        let text = call_tool(&json!({ "name": tool, "arguments": args }), server)
            .unwrap_or_else(|e| panic!("{tool} refused: {e}"));
        serde_json::from_str(&text).unwrap()
    }

    fn refused(server: &mut Server, tool: &str, args: Value) -> String {
        call_tool(&json!({ "name": tool, "arguments": args }), server).expect_err("expected a refusal")
    }

    /// 1-based line of a range's start, with the path.
    fn at(v: &Value) -> (String, u64) {
        (
            v["path"].as_str().unwrap().to_string(),
            v["range"]["start"]["line"].as_u64().unwrap() + 1,
        )
    }

    fn line_of(text: &str, needle: &str) -> u64 {
        text.lines()
            .position(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("no line holds `{needle}`")) as u64
            + 1
    }

    #[test]
    fn a_record_of_functions_is_implemented_where_the_checker_held_a_literal_to_it() {
        let root = fixture();
        let mut server = Server::new(root.clone());
        let a = ask(&mut server, "glyph_implementations", json!({ "entity": "pay::PaymentProcessor" }));
        assert_eq!(a["kind"], "record");
        let got: Vec<(String, u64, String, String, Value)> = a["implementations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| {
                let (p, l) = at(i);
                (p, l, i["slot"].as_str().unwrap().to_string(), i["written_as"].as_str().unwrap().to_string(), i["factory"].clone())
            })
            .collect();
        let want = vec![
            ("src/pay.glyph".to_string(), line_of(PAY, "  return {"), "return".to_string(), "pay::PaymentProcessor".to_string(), json!("pay::make_cash")),
            ("src/pay.glyph".to_string(), line_of(PAY, "let card: PaymentProcessor"), "let_annotation".to_string(), "pay::PaymentProcessor".to_string(), Value::Null),
            ("src/pay.glyph".to_string(), line_of(PAY, "let _alias: Processor"), "let_annotation".to_string(), "pay::Processor".to_string(), Value::Null),
            ("src/pay.glyph".to_string(), line_of(PAY, "let _passed = run({"), "argument".to_string(), "pay::PaymentProcessor".to_string(), Value::Null),
            ("src/shop.glyph".to_string(), line_of(SHOP, "pub const GIFT"), "const_annotation".to_string(), "pay::PaymentProcessor".to_string(), Value::Null),
        ];
        assert_eq!(got, want, "{a}");
        // The literal that only fits the shape is not listed, and is named.
        let structural = &a["not_counted"][0];
        assert_eq!(structural["class"], "structural");
        let sites: Vec<(String, u64)> = structural["sites"].as_array().unwrap().iter().map(at).collect();
        assert_eq!(sites, vec![("src/pay.glyph".to_string(), line_of(PAY, "let _loose = {"))]);
        // The values passed along are named, not listed.
        let forwarded: Vec<(String, u64)> = a["not_counted"][1]["sites"].as_array().unwrap().iter().map(at).collect();
        assert_eq!(
            forwarded,
            vec![
                ("src/pay.glyph".to_string(), line_of(PAY, "refund(card, \"id\")")),
                ("src/pay.glyph".to_string(), line_of(PAY, "  run(card, amount)")),
                ("src/shop.glyph".to_string(), line_of(SHOP, "run(GIFT, amount)")),
            ]
        );
        // A second name is the declaration it names.
        let b = ask(&mut server, "glyph_implementations", json!({ "entity": "pay::Processor" }));
        assert_eq!(b["declaration"], "pay::PaymentProcessor");
        assert_eq!(b["implementations"], a["implementations"]);
    }

    #[test]
    fn a_member_answers_the_value_each_implementation_supplies() {
        let root = fixture();
        let mut server = Server::new(root.clone());
        let a = ask(&mut server, "glyph_implementations", json!({ "entity": "pay::PaymentProcessor", "member": "cancel" }));
        let got: Vec<(u64, String, Value)> = a["implementations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| (at(&i["member"]).1, i["member"]["supplied"].as_str().unwrap().to_string(), i["member"]["function"].clone()))
            .collect();
        assert_eq!(
            got,
            vec![
                (line_of(PAY, "cancel: cancel_never,"), "function".to_string(), json!("pay::cancel_never")),
                (line_of(PAY, "    cancel: cancel_card,"), "function".to_string(), json!("pay::cancel_card")),
                (line_of(PAY, "cancel: fn(id: string) -> bool { false }"), "lambda".to_string(), Value::Null),
                (line_of(PAY, "let _passed = run({") + 2, "function".to_string(), json!("pay::cancel_never")),
                (line_of(SHOP, "cancel: cancel_card,"), "function".to_string(), json!("pay::cancel_card")),
            ],
            "{a}"
        );
        // The field form of the entity is the same question.
        let b = ask(&mut server, "glyph_implementations", json!({ "entity": "pay::PaymentProcessor.cancel" }));
        assert_eq!(a["implementations"], b["implementations"]);
        assert!(refused(&mut server, "glyph_implementations", json!({ "entity": "pay::PaymentProcessor", "member": "refund" })).contains("no field `refund`"));
        assert!(refused(&mut server, "glyph_implementations", json!({ "entity": "pay::Handler", "member": "x" })).contains("has no members"));
        assert!(refused(&mut server, "glyph_implementations", json!({ "entity": "pay::run" })).contains("not a `type` declaration"));
    }

    #[test]
    fn a_function_type_is_implemented_by_what_is_supplied_where_it_is_declared() {
        let root = fixture();
        let mut server = Server::new(root.clone());
        let a = ask(&mut server, "glyph_implementations", json!({ "entity": "pay::Handler" }));
        assert_eq!(a["kind"], "function_type");
        let got: Vec<(String, u64, String, Value)> = a["implementations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| {
                let (p, l) = at(i);
                (p, l, i["value"].as_str().unwrap().to_string(), i["function"].clone())
            })
            .collect();
        assert_eq!(
            got,
            vec![
                ("src/pay.glyph".to_string(), line_of(PAY, "let _h: Handler = shout"), "function".to_string(), json!("pay::shout")),
                ("src/pay.glyph".to_string(), line_of(PAY, "serve(fn(s: string)"), "lambda".to_string(), Value::Null),
                ("src/shop.glyph".to_string(), line_of(SHOP, "pub const UPPER"), "lambda".to_string(), Value::Null),
            ]
        );
    }

    fn edges(a: &Value) -> Vec<(u64, String, String, String, u64, bool)> {
        a["edges"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                (
                    e["depth"].as_u64().unwrap(),
                    e["kind"].as_str().unwrap().to_string(),
                    e["from"].as_str().unwrap_or("-").to_string(),
                    e["to"].as_str().unwrap().to_string(),
                    at(e).1,
                    e["cycle"].as_bool().unwrap(),
                )
            })
            .collect()
    }

    fn calls_of(server: &mut Server, entity: &str, direction: &str, depth: u64) -> Value {
        ask(server, "glyph_calls", json!({ "entity": entity, "direction": direction, "depth": depth }))
    }

    #[test]
    fn incoming_and_outgoing_calls_at_each_depth() {
        let root = fixture();
        let mut server = Server::new(root.clone());
        let e = |d: u64, k: &str, f: &str, t: &str, l: u64, c: bool| (d, k.to_string(), f.to_string(), t.to_string(), l, c);

        let one = calls_of(&mut server, "pay::run", "incoming", 1);
        assert_eq!(
            edges(&one),
            vec![
                e(1, "direct", "pay::top", "pay::run", line_of(PAY, "let _passed = run({"), false),
                e(1, "direct", "pay::top", "pay::run", line_of(PAY, "  run(card, amount)"), false),
                e(1, "direct", "shop::checkout", "pay::run", line_of(SHOP, "run(GIFT, amount)"), false),
            ]
        );
        assert_eq!(one["budget"]["cut"], true, "top and checkout have callers of their own: {one}");

        let two = calls_of(&mut server, "pay::run", "incoming", 2);
        let deeper: Vec<_> = edges(&two).into_iter().filter(|x| x.0 == 2).collect();
        assert_eq!(deeper, vec![e(2, "direct", "pay::top", "pay::top", line_of(PAY, "@example top(1)"), false)]);
        assert_eq!(two["edges"][3]["context"], "example");
        assert_eq!(two["budget"]["cut"], false);

        let three = calls_of(&mut server, "pay::cancel_card", "incoming", 3);
        assert_eq!(
            edges(&three),
            vec![
                e(1, "through_field", "pay::refund", "pay::cancel_card", line_of(PAY, "p.cancel(id)"), false),
                e(2, "direct", "pay::top", "pay::refund", line_of(PAY, "refund(card, \"id\")"), false),
                e(3, "direct", "pay::top", "pay::top", line_of(PAY, "@example top(1)"), false),
            ]
        );
        assert_eq!(three["edges"][0]["may_call"], true);
        assert_eq!(three["edges"][0]["field"], "pay::PaymentProcessor.cancel");

        let out = calls_of(&mut server, "shop::checkout", "outgoing", 1);
        assert_eq!(
            edges(&out),
            vec![
                e(1, "value", "shop::checkout", "pay::shout", line_of(SHOP, "SHOUTER(\"y\")"), false),
                e(1, "direct", "shop::checkout", "pay::run", line_of(SHOP, "run(GIFT, amount)"), false),
            ]
        );
        let value_in = calls_of(&mut server, "pay::shout", "incoming", 1);
        let kinds: Vec<(String, String, u64)> = edges(&value_in).into_iter().map(|x| (x.1, x.2, x.4)).collect();
        assert_eq!(
            kinds,
            vec![
                ("value".to_string(), "pay::top".to_string(), line_of(PAY, "pick(\"a\")")),
                ("value".to_string(), "shop::checkout".to_string(), line_of(SHOP, "SHOUTER(\"y\")")),
            ]
        );
        assert!(refused(&mut server, "glyph_calls", json!({ "entity": "pay::run", "direction": "up" })).contains("`direction`"));
        assert!(refused(&mut server, "glyph_calls", json!({ "entity": "pay::run", "direction": "incoming", "depth": 4 })).contains("1, 2 or 3"));
        assert!(refused(&mut server, "glyph_calls", json!({ "entity": "pay::Handler", "direction": "incoming" })).contains("not a function"));
    }

    #[test]
    fn recursion_is_marked_as_a_cycle_and_not_followed() {
        let root = fixture();
        let mut server = Server::new(root.clone());
        let e = |d: u64, k: &str, f: &str, t: &str, l: u64, c: bool| (d, k.to_string(), f.to_string(), t.to_string(), l, c);
        let a = calls_of(&mut server, "pay::countdown", "outgoing", 3);
        assert_eq!(edges(&a), vec![e(1, "direct", "pay::countdown", "pay::countdown", line_of(PAY, "countdown(n - 1)"), true)]);
        assert_eq!(a["budget"]["cut"], false);
        let b = calls_of(&mut server, "pay::countdown", "incoming", 1);
        assert_eq!(edges(&b)[0], e(1, "direct", "pay::countdown", "pay::countdown", line_of(PAY, "countdown(n - 1)"), true));
    }

    /// An outgoing call through a field reaches every implementation of the
    /// member, the same set `glyph_implementations` answers for it.
    #[test]
    fn a_call_through_a_field_reaches_every_implementation() {
        let root = fixture();
        let mut server = Server::new(root.clone());
        for (caller, member) in [("pay::run", "charge"), ("pay::refund", "cancel")] {
            let a = calls_of(&mut server, caller, "outgoing", 1);
            let mut reached: Vec<String> = a["edges"]
                .as_array()
                .unwrap()
                .iter()
                .inspect(|e| assert_eq!(e["kind"], "through_field", "{e}"))
                .map(|e| e["to"].as_str().unwrap().to_string())
                .collect();
            reached.sort();
            let i = ask(&mut server, "glyph_implementations", json!({ "entity": "pay::PaymentProcessor", "member": member }));
            let mut want: Vec<String> = i["implementations"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| match x["member"]["supplied"].as_str().unwrap() {
                    "function" => x["member"]["function"].as_str().unwrap().to_string(),
                    _ => format!(
                        "lambda at {}:{}:{}",
                        x["member"]["path"].as_str().unwrap(),
                        x["member"]["range"]["start"]["line"].as_u64().unwrap() + 1,
                        x["member"]["range"]["start"]["character"].as_u64().unwrap() + 1
                    ),
                })
                .collect();
            want.sort();
            want.dedup();
            assert_eq!(reached, want, "{caller}");
            assert!(reached.len() >= 3, "{reached:?}");
        }
    }

    /// The `direct` incoming edges at depth 1 are `glyph_impact`'s CALLS
    /// sites for the same entity, and every incoming call site is in
    /// `glyph_references`: a direct call among its CALLS edges, the read a
    /// `value` binding makes among its REFERENCES edges, and a call through
    /// a field among the field's sites.
    #[test]
    fn calls_agree_with_impact_and_references() {
        let root = fixture();
        let mut server = Server::new(root.clone());
        let key = |v: &Value| (v["path"].as_str().unwrap().to_string(), v["range"].clone());
        for entity in ["pay::run", "pay::countdown", "pay::refund", "pay::top", "pay::shout", "pay::cancel_card"] {
            let (module, name) = entity.split_once("::").unwrap();
            let file = format!("src/{module}.glyph");
            let calls = calls_of(&mut server, entity, "incoming", 1);
            let mut direct: Vec<_> = calls["edges"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["kind"] == "direct")
                .map(|e| (key(e), e["from"].clone()))
                .collect();
            let impact = ask(&mut server, "glyph_impact", json!({ "entity": entity, "change": { "kind": "rename" } }));
            let mut sites: Vec<_> = impact["impact"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["relation"] == "CALLS")
                .map(|e| (key(e), e["entity"].clone()))
                .collect();
            direct.sort_by_key(|x| x.0 .1.to_string() + &x.0 .0);
            sites.sort_by_key(|x| x.0 .1.to_string() + &x.0 .0);
            assert_eq!(direct, sites, "{entity}: glyph_calls direct edges against glyph_impact CALLS");

            let refs = ask(&mut server, "glyph_references", json!({ "path": file, "name": name }));
            let calls_rel: Vec<_> = refs["relations"]["CALLS"]["edges"].as_array().unwrap().iter().map(key).collect();
            let refs_rel: Vec<_> = refs["relations"]["REFERENCES"]["edges"].as_array().unwrap().iter().map(key).collect();
            for edge in calls["edges"].as_array().unwrap() {
                match edge["kind"].as_str().unwrap() {
                    "direct" => assert!(calls_rel.contains(&key(edge)), "{entity}: {edge} is not a CALLS edge"),
                    "value" => assert!(refs_rel.contains(&key(&edge["via"])), "{entity}: {edge}'s read is not a REFERENCES edge"),
                    _ => {
                        let field = edge["field"].as_str().unwrap();
                        let (record_module, rest) = field.split_once("::").unwrap();
                        let f = ask(&mut server, "glyph_references", json!({ "path": format!("src/{record_module}.glyph"), "name": rest }));
                        let inside = f["sites"].as_array().unwrap().iter().any(|s| {
                            s["path"] == edge["path"]
                                && s["range"]["start"]["line"] == edge["range"]["start"]["line"]
                                && s["range"]["end"] == edge["range"]["end"]
                        });
                        assert!(inside, "{entity}: {edge} is not a site of {field}");
                    }
                }
            }
        }
    }

    /// The catalogue: sixteen tools, and a `tools/list` reply within its
    /// budget, since every session pays for it before asking anything.
    #[test]
    fn tools_list_holds_sixteen_tools_within_its_byte_budget() {
        let tools = tool_specs();
        assert_eq!(tools.as_array().unwrap().len(), 16);
        let reply = ok(json!(1), json!({ "tools": tools })).to_string();
        assert!(reply.len() <= 30_000, "tools/list is {} bytes, over the 30,000 budget", reply.len());
    }

    /// A dependent's warning that cites a touched file is reported by
    /// `glyph_verify`; one that does not is left out.
    #[test]
    fn verify_reports_a_dependents_warning_that_cites_the_touched_file() {
        let root = fixture();
        std::fs::write(
            root.join("src/shop.glyph"),
            SHOP.replace("import pay {", "import pay { charge_card,")
                .replace("let _loud = SHOUTER(\"y\")", "let _loud = SHOUTER(\"y\")\n  let unused = 1"),
        )
        .unwrap();
        let mut server = Server::new(root.clone());
        let a = ask(&mut server, "glyph_verify", json!({ "paths": ["src/pay.glyph"] }));
        let dependent = a["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["role"] == "dependent")
            .unwrap_or_else(|| panic!("no dependent entry: {a}"));
        let codes: Vec<&str> = dependent["diagnostics"].as_array().unwrap().iter().map(|d| d["code"].as_str().unwrap()).collect();
        assert_eq!(codes, vec!["E0106"], "{a}");
        assert_eq!(a["summary"]["warnings"], 1);
    }

    /// The editor's answers come from the same core over the editor's own
    /// project model, and match the tools'.
    #[test]
    fn the_editor_and_the_tools_answer_the_same() {
        let root = fixture();
        let mut server = Server::new(root.clone());
        // The editor counts modules from the marked project's `src/`.
        let src = root.join("src");
        let mut ws = crate::overlay::Workspace::new();
        ws.rescan(&src);
        let pay = root.join("src/pay.glyph");
        let offset = PAY.find("PaymentProcessor").unwrap();
        let editor: Vec<(String, u32)> = ws.with_view(&src, |view| {
            implementation_sites_at(view, &pay, offset)
                .unwrap()
                .into_iter()
                .map(|s| (display_path(&root, &s.path), s.start))
                .collect()
        });
        let tool = ask(&mut server, "glyph_implementations", json!({ "entity": "pay::PaymentProcessor" }));
        assert_eq!(editor.len(), tool["implementations"].as_array().unwrap().len());
        for ((path, _), t) in editor.iter().zip(tool["implementations"].as_array().unwrap()) {
            assert_eq!(path, t["path"].as_str().unwrap());
        }
        for (entity, direction) in [("pay::run", Direction::Incoming), ("pay::top", Direction::Outgoing), ("pay::refund", Direction::Outgoing)] {
            let editor: BTreeSet<(String, u32, u32)> = ws.with_view(&src, |view| {
                call_level(view, entity, direction)
                    .into_iter()
                    .flat_map(|(_, sites)| sites)
                    .map(|s| (display_path(&root, &s.path), s.start, s.end))
                    .collect()
            });
            let wire = match direction {
                Direction::Incoming => "incoming",
                Direction::Outgoing => "outgoing",
            };
            let a = calls_of(&mut server, entity, wire, 1);
            let tool: BTreeSet<(String, u32, u32)> = ws.with_view(&src, |view| {
                a["edges"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|e| !e["from"].is_null())
                    .map(|e| {
                        let path = root.join(e["path"].as_str().unwrap());
                        let text = text_of(view, &path).unwrap();
                        let index = LineIndex::new(&text);
                        let r = &e["range"];
                        let s = index.offset(&text, r["start"]["line"].as_u64().unwrap() as u32, r["start"]["character"].as_u64().unwrap() as u32);
                        let t = index.offset(&text, r["end"]["line"].as_u64().unwrap() as u32, r["end"]["character"].as_u64().unwrap() as u32);
                        (e["path"].as_str().unwrap().to_string(), s as u32, t as u32)
                    })
                    .collect()
            });
            assert_eq!(editor, tool, "{entity}");
        }
    }
}
