//! `glyph_signatures`: find a declaration by the type of what it does
//! (record 196, section 11).
//!
//! `glyph_symbols` searches by name, which finds a helper only when the agent
//! already guesses what it was called. This searches by signature: the query
//! is a Glyph function type, and the answer is every function the project and
//! the stdlib hold that fits it, in three closed tiers and with no score,
//! because a score is an inferred relationship presented as fact.
//!
//! - `EXACT`: the same type as the query after second names are expanded
//!   (D46), with the same arity and the same `async`. A generic candidate is
//!   never `EXACT`, since a query cannot write a type variable.
//! - `ASSIGNABLE`: a call of the candidate with arguments of the query's
//!   parameter types type-checks under the checker's own call rules, its type
//!   parameters bound by the call-site binder, and its result is accepted
//!   where the query's return is declared (`glyph_typechecker::call_fit`).
//! - `UNDETERMINED`: no pairing of that call is refused and at least one is
//!   one the relation does not decide, named in `because`.
//!
//! A candidate any pairing of which the relation refuses is not in the answer.
//!
//! The methods of the five built-in receivers are candidates too (G561),
//! named `string#trim`, receiver first: the query's first parameter is the
//! receiver, decided by the checker's member-read receiver resolution, and the
//! rest are the method call's arguments, decided by the call rules a method
//! call is checked with (`glyph_typechecker::method_fit`). Every method is a
//! candidate, excluded with its class, or counted as not searched.

use super::*;

use glyph_ast::{Block, Decl, Expr, JsxAttr, JsxChild, JsxElement, TypeExpr};
use glyph_typechecker::builtin_members::{BuiltinMethod, MethodSig, MethodTy};
use glyph_typechecker::{BuiltinReceiver, MethodFit, NamedQuery};

/// The alias the query is declared under in the scratch module it is resolved
/// in. Distinctive, so a module that already declares it is refused rather
/// than answered about the wrong type.
const PROBE_QUERY: &str = "GlyphSignaturesProbe";

/// The module key the query is rendered under when no `path` names a scope.
/// Nothing in a project is keyed by it, since a module key never contains `<`.
const NO_SCOPE_MODULE: &str = "<glyph_signatures probe>";

/// The default and the ceiling a caller can ask for are the same kind of
/// number; only the default is fixed here.
const DEFAULT_LIMIT: u64 = 50;

/// The three tiers, in the order the answer lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Tier {
    Exact,
    Assignable,
    Undetermined,
}

impl Tier {
    fn wire(self) -> &'static str {
        match self {
            Tier::Exact => "EXACT",
            Tier::Assignable => "ASSIGNABLE",
            Tier::Undetermined => "UNDETERMINED",
        }
    }
}

/// Where a candidate is declared.
enum Home<'a> {
    /// A `fn` or a `const` of this project, in the file that declares it.
    Project { file: SourceFile, decl: &'a Decl },
    /// A stdlib export the checker holds a complete signature for.
    Stdlib,
}

/// One function the search compares against the query.
struct Candidate<'a> {
    module: String,
    name: String,
    public: bool,
    ty: Ty,
    home: Home<'a>,
}

/// One candidate that fits, with the tier it fits in.
struct Found {
    tier: Tier,
    /// Project first, then the stdlib, then built-in methods.
    home_rank: u8,
    public: bool,
    entity: String,
    value: Value,
}

/// The five built-in receivers, in the order their methods are listed.
const RECEIVERS: [BuiltinReceiver; 5] = [
    BuiltinReceiver::String,
    BuiltinReceiver::Array,
    BuiltinReceiver::Number,
    BuiltinReceiver::Bool,
    BuiltinReceiver::BigInt,
];

/// The receiver as Glyph spells its type, which is the part of a method's
/// identity before `#`.
fn receiver_spelling(r: BuiltinReceiver) -> &'static str {
    match r {
        BuiltinReceiver::String => "string",
        BuiltinReceiver::Array => "Array",
        BuiltinReceiver::Number => "number",
        BuiltinReceiver::Bool => "bool",
        BuiltinReceiver::BigInt => "bigint",
    }
}

/// A built-in method's identity: `string#trim`. Never `string.trim`, which is
/// how `std/string::trim` is written under `import std/string`, a separate
/// function; `#` is valid in no Glyph name, so the two cannot collide.
fn method_entity(r: BuiltinReceiver, m: &BuiltinMethod) -> String {
    format!("{}#{}", receiver_spelling(r), m.name)
}

/// The classes a built-in method that is not a candidate falls in, in the
/// order they are tried: the first that applies wins (record 263, section 2).
const METHOD_EXCLUDED: [(&str, &str); 4] = [
    (
        "built-in methods that change their receiver",
        "such a call may stand only as the whole of a `mut` statement (E0240), so the method is \
         no function of these types",
    ),
    (
        "built-in methods that can answer nothing",
        "the call can return `undefined` or `null`, which Glyph has no type for, and E0242 \
         refuses it; the stdlib's `Option` spelling is the one to call",
    ),
    (
        "deprecated built-in methods",
        "TypeScript's library marks each `@deprecated` and E0244 refuses the call, so a search \
         must not recommend one",
    ),
    (
        "built-in methods newer than the target library",
        "the emitted tsconfig names `lib: [\"es2022\", \"dom\"]`, and `tsc` refuses each of these \
         there (TS2550), so no Glyph project can call one. Read off the pinned TypeScript by \
         `scripts/check_builtin_members.py`",
    ),
];

/// The classes of built-in methods counted as not searched.
const METHOD_NOT_SEARCHED: [(&str, &str); 2] = [
    (
        "built-in methods with no single typed signature",
        "TypeScript declares each with overloads, a `this` type or a type predicate, so the \
         checker holds no one signature to compare (G312)",
    ),
    (
        "built-in methods with an untyped position",
        "a parameter, the rest or the return is a callback, a union or the method's own type \
         parameter, which the checker's row holds as unknown, so a comparison would decide \
         nothing there",
    ),
];

/// Where a built-in method lands: excluded, not searched (each with the
/// index of its class), or a candidate.
enum MethodBucket {
    Excluded(usize),
    NotSearched(usize),
    Candidate,
}

fn method_bucket(m: &BuiltinMethod) -> MethodBucket {
    fn unknown(t: &MethodTy) -> bool {
        match t {
            MethodTy::Unknown => true,
            MethodTy::ArrayOf(inner) => unknown(inner),
            _ => false,
        }
    }
    if m.mutates {
        return MethodBucket::Excluded(0);
    }
    if m.absent {
        return MethodBucket::Excluded(1);
    }
    if m.deprecated.is_some() {
        return MethodBucket::Excluded(2);
    }
    if !m.in_target_lib {
        return MethodBucket::Excluded(3);
    }
    match &m.sig {
        MethodSig::Untyped(_) => MethodBucket::NotSearched(0),
        MethodSig::Typed { params, ret } if params.iter().any(|p| unknown(&p.ty)) || unknown(ret) => {
            MethodBucket::NotSearched(1)
        }
        MethodSig::Rest { params, rest, ret }
            if params.iter().any(|p| unknown(&p.ty)) || unknown(rest) || unknown(ret) =>
        {
            MethodBucket::NotSearched(1)
        }
        _ => MethodBucket::Candidate,
    }
}

/// A built-in method's signature as its row declares it, receiver first:
/// `fn(string, number?, number?) -> string`. An optional parameter carries
/// `?` and a rest parameter `...`; an `Array` method's element is `T`.
fn method_signature_text(r: BuiltinReceiver, m: &BuiltinMethod) -> String {
    fn ty(t: &MethodTy) -> String {
        match t {
            MethodTy::Unknown => "?".to_string(),
            MethodTy::Number => "number".to_string(),
            MethodTy::BigInt => "bigint".to_string(),
            MethodTy::String => "string".to_string(),
            MethodTy::Bool => "bool".to_string(),
            MethodTy::Void => "void".to_string(),
            MethodTy::Elem => "T".to_string(),
            MethodTy::ArrayOf(inner) => format!("Array<{}>", ty(inner)),
        }
    }
    let receiver = match r {
        BuiltinReceiver::Array => "Array<T>".to_string(),
        other => receiver_spelling(other).to_string(),
    };
    let mut parts = vec![receiver];
    let ret = match &m.sig {
        MethodSig::Typed { params, ret } => {
            parts.extend(params.iter().map(|p| format!("{}{}", ty(&p.ty), if p.optional { "?" } else { "" })));
            ty(ret)
        }
        MethodSig::Rest { params, rest, ret } => {
            parts.extend(params.iter().map(|p| format!("{}{}", ty(&p.ty), if p.optional { "?" } else { "" })));
            parts.push(format!("...{}", ty(rest)));
            ty(ret)
        }
        MethodSig::Untyped(_) => "?".to_string(),
    };
    format!("fn({}) -> {ret}", parts.join(", "))
}

/// The written call a method match stands for: `a0.trim()`, `a0.includes(a1)`,
/// with one argument per query parameter after the receiver, so an optional
/// parameter the query does not pass is left out.
fn method_call_text(m: &BuiltinMethod, query_params: usize) -> String {
    let args: Vec<String> = (1..query_params).map(|i| format!("a{i}")).collect();
    format!("a0.{}({})", m.name, args.join(", "))
}

/// Decide one built-in method against the query, or `None` when it does not
/// fit. The receiver is the query's first parameter; see `method_fit`.
#[allow(clippy::too_many_arguments)]
fn judge_method(
    probe_ast: &glyph_ast::Module,
    probe_resolved: &ResolvedModule,
    prelude: &Prelude,
    decls: &dyn DeclTyResolver,
    query: &Ty,
    receiver: BuiltinReceiver,
    m: &BuiltinMethod,
) -> Option<(Tier, String, Value, Option<Value>, Ty)> {
    let Ty::Fn { params: qparams, .. } = query else {
        return None;
    };
    let spelled = receiver_spelling(receiver);
    let first = qparams.first().map(|p| display_ty(&p.ty)).unwrap_or_default();
    match glyph_typechecker::method_fit(probe_ast, probe_resolved, prelude, decls, receiver, m, query) {
        MethodFit::NotCallable | MethodFit::ReceiverRefused => None,
        MethodFit::ReceiverUndecided => Some((
            Tier::Undetermined,
            format!(
                "the checker's member-read receiver resolution could not read `{first}` to the end, \
                 so whether a member read on it finds `{spelled}`'s `{}` is not decided",
                m.name
            ),
            json!([{
                "position": "receiver",
                "value": first,
                "declared": spelled,
                "answer": "UNDETERMINED",
                "rule": Value::Null,
            }]),
            None,
            query.clone(),
        )),
        MethodFit::Fit {
            exact,
            elem,
            read_as,
            call,
        } => {
            let all = || call.args.iter().chain(std::iter::once(&call.ret));
            if all().any(|p| p.answer == Assignability::Incompatible) {
                return None;
            }
            let instantiation = elem.map(|e| {
                json!({ "T": if e.is_unknown() { Value::Null } else { json!(display_ty(&e)) } })
            });
            if exact {
                return Some((
                    Tier::Exact,
                    format!(
                        "the method, receiver first, is the query's type: the query's first \
                         parameter is `{spelled}`, the receiver, and the method's parameters, \
                         arity and return are the rest of the query, after second names are \
                         expanded (D46)"
                    ),
                    Value::Null,
                    None,
                    read_as,
                ));
            }
            let mut pairings = vec![json!({
                "position": "receiver",
                "value": first,
                "declared": spelled,
                "answer": "COMPATIBLE",
                "rule": format!(
                    "the checker's member-read receiver resolution reads `{first}` as a `{spelled}` \
                     receiver (G288), so a member read on it finds the method"
                ),
            })];
            pairings.extend(
                call.args
                    .iter()
                    .enumerate()
                    .map(|(i, p)| pairing_value(&format!("argument {}", i + 2), p)),
            );
            pairings.push(pairing_value("result", &call.ret));
            let undecided: Vec<String> = call
                .args
                .iter()
                .enumerate()
                .filter(|(_, p)| p.answer == Assignability::NoRule)
                .map(|(i, p)| {
                    format!(
                        "argument {} (a `{}` where `{}` is declared)",
                        i + 2,
                        display_ty(&p.found),
                        display_ty(&p.expected)
                    )
                })
                .chain((call.ret.answer == Assignability::NoRule).then(|| {
                    format!(
                        "the result (a `{}` where `{}` is declared)",
                        display_ty(&call.ret.found),
                        display_ty(&call.ret.expected)
                    )
                }))
                .collect();
            if !undecided.is_empty() {
                return Some((
                    Tier::Undetermined,
                    format!(
                        "the receiver is accepted, no pairing of the method call is refused, and \
                         the checker has no rule deciding {}",
                        undecided.join(", ")
                    ),
                    Value::Array(pairings),
                    instantiation,
                    read_as,
                ));
            }
            Some((
                Tier::Assignable,
                format!(
                    "`a0.{}(...)` with `a0` of the query's first parameter type and the rest as \
                     arguments type-checks under the checker's method-call rules (G312), and its \
                     result is accepted where the query's return is declared",
                    m.name
                ),
                Value::Array(pairings),
                instantiation,
                read_as,
            ))
        }
    }
}

/// Read `type`, and refuse anything that is not one line of Glyph that parses
/// as a function type.
fn read_query(args: &Value) -> Result<(String, TypeExpr), String> {
    let raw = match args.get("type") {
        Some(Value::String(s)) => s.clone(),
        Some(other) => {
            return Err(format!(
                "`type` must be a string holding a Glyph function type, written as it would \
                 be in an annotation (`fn(string) -> string`). Got {other}."
            ))
        }
        None => {
            return Err(
                "`type` is required: the function type to search for, written as it would be \
                 in an annotation (`fn(string) -> string`, `async fn(Order) -> Result<Receipt, \
                 string>`)."
                    .to_string(),
            )
        }
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("`type` is empty, and an empty string names no type.".to_string());
    }
    if trimmed.contains('\n') || trimmed.contains('\r') {
        return Err(
            "`type` spans more than one line. It is read on one line, because it is written \
             into a single `type` declaration to be resolved."
                .to_string(),
        );
    }
    let probe = format!("type {PROBE_QUERY} = {trimmed}\n");
    let parsed = glyph_parser::parse(&probe).map_err(|e| {
        format!(
            "`{trimmed}` is not a Glyph type expression: {e}. Write a function type as it \
             would appear in an annotation: `fn(string) -> string`, `fn(Array<number>) -> \
             number`, `async fn(string) -> Result<string, string>`."
        )
    })?;
    let body = parsed.items.iter().find_map(|d| match d {
        Decl::Type(t) if t.name.as_ref() == PROBE_QUERY => Some(t.body.clone()),
        _ => None,
    });
    match body {
        // A function type, or a name that may stand for one: a name is read
        // through once it resolves (record 210, section 4).
        Some(body @ (TypeExpr::Fn { .. } | TypeExpr::Path { .. } | TypeExpr::Generic { .. })) => {
            Ok((trimmed.to_string(), body))
        }
        _ => Err(not_a_function_type(trimmed)),
    }
}

/// The refusal for a query that is a type but not a function type.
fn not_a_function_type(asked: &str) -> String {
    format!(
        "`{asked}` is a type, but not a function type, and this searches for functions by what \
         they take and return. Write it as `fn(<parameter types>) -> <return type>`, or name a \
         `type` declared as one. `glyph_symbols` searches declarations by name."
    )
}

/// Read `limit`: a positive integer, 50 when it is left out.
fn read_limit(args: &Value) -> Result<usize, String> {
    match args.get("limit") {
        None | Some(Value::Null) => Ok(DEFAULT_LIMIT as usize),
        Some(v) => match v.as_u64() {
            Some(n) if n >= 1 => Ok(n as usize),
            _ => Err(format!(
                "`limit` is the most matches to list, a positive integer. Got {v}. The totals \
                 per tier are reported whatever it is."
            )),
        },
    }
}

/// The type names a written type mentions, each as written.
fn written_names(te: &TypeExpr, out: &mut Vec<String>) {
    match te {
        TypeExpr::Path { segments, .. } => {
            out.push(
                segments
                    .iter()
                    .map(|s| s.as_ref())
                    .collect::<Vec<_>>()
                    .join("."),
            );
        }
        TypeExpr::Generic { base, args, .. } => {
            written_names(base, out);
            for a in args {
                written_names(a, out);
            }
        }
        TypeExpr::Fn {
            params, return_ty, ..
        } => {
            for p in params {
                written_names(&p.ty, out);
            }
            if let Some(r) = return_ty {
                written_names(r, out);
            }
        }
        TypeExpr::Record { fields, .. } => {
            for f in fields {
                written_names(&f.ty, out);
            }
        }
        TypeExpr::Union { .. }
        | TypeExpr::StringLiteralUnion { .. }
        | TypeExpr::Extern { .. }
        | TypeExpr::TypeOf { .. } => {}
    }
}

/// Whether any module of `project` declares a type named `name` at its top
/// level, and which modules do.
fn project_types_named(project: &Project, name: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (_, entry) in project.searched() {
        let parsed = glyph_db::parse_module(&project.db, entry.file);
        let Some(module) = parsed.module() else { continue };
        let declares = module.items.iter().any(|d| match d {
            Decl::Type(t) => t.name.as_ref() == name,
            Decl::Interface(i) => i.name.as_ref() == name,
            _ => false,
        });
        if declares {
            out.push(entry.module_path.clone());
        }
    }
    out
}

/// Every lambda written anywhere in `module`.
fn lambda_count(module: &glyph_ast::Module) -> usize {
    fn block(b: &Block, n: &mut usize) {
        for stmt in &b.stmts {
            glyph_ast::visit::stmt_exprs(stmt, &mut |e| expr(e, n));
            glyph_ast::visit::stmt_blocks(stmt, &mut |b| block(b, n));
        }
    }
    fn expr(e: &Expr, n: &mut usize) {
        if matches!(e, Expr::Lambda { .. }) {
            *n += 1;
        }
        glyph_ast::visit::child_exprs(e, &mut |c| expr(c, n));
        glyph_ast::visit::child_blocks(e, &mut |b| block(b, n));
        // `child_exprs` does not descend into a JSX element.
        if let Expr::Jsx(el) = e {
            element(el, n);
        }
    }
    fn element(el: &JsxElement, n: &mut usize) {
        for attr in &el.attrs {
            match attr {
                JsxAttr::Expr { value, .. } | JsxAttr::Spread { value, .. } => expr(value, n),
                JsxAttr::String { .. } | JsxAttr::Positional { .. } | JsxAttr::Pattern { .. } => {}
            }
        }
        for child in &el.children {
            match child {
                JsxChild::Element(inner) => element(inner, n),
                JsxChild::Expr(value) => expr(value, n),
                JsxChild::Text { .. } => {}
            }
        }
    }
    let mut n = 0;
    for decl in &module.items {
        match decl {
            Decl::Fn(f) => block(&f.body, &mut n),
            Decl::Component(c) => block(&c.body, &mut n),
            Decl::Const(c) => expr(&c.value, &mut n),
            Decl::Type(t) => {
                if let Some(pred) = &t.refinement {
                    expr(pred, &mut n);
                }
            }
            Decl::Interface(_) | Decl::Import(_) => {}
        }
    }
    n
}

/// The function type a `const` is declared with, when its annotation is one,
/// directly or through a non-generic `type` that names one.
fn declared_fn_type(decls: &dyn DeclTyResolver, ty: &Ty) -> Option<Ty> {
    match ty {
        Ty::Fn { .. } => Some(ty.clone()),
        Ty::Imported { module, name } => {
            let decl = decls.imported_type_decl(module.as_str(), name.as_ref())?;
            (decl.generics.is_empty() && matches!(decl.body, Ty::Fn { .. })).then_some(decl.body)
        }
        _ => None,
    }
}

/// Whether a function type names a type parameter anywhere, which is what
/// makes a candidate generic whether or not its declaration lists one (a
/// stdlib row carries none).
fn is_generic(ty: &Ty) -> bool {
    fn walk(ty: &Ty) -> bool {
        match ty {
            Ty::Param { .. } => true,
            Ty::App { base, args } => walk(base) || args.iter().any(walk),
            Ty::Record { fields } => fields.iter().any(|f| walk(&f.ty)),
            Ty::Fn {
                params, return_ty, ..
            } => params.iter().any(|p| walk(&p.ty)) || walk(return_ty),
            Ty::Union { variants } => variants.iter().any(|v| v.payload.as_ref().is_some_and(walk)),
            Ty::Pending(inner) => walk(inner),
            _ => false,
        }
    }
    match ty {
        Ty::Fn { type_params, .. } if type_params.as_ref().is_some_and(|l| !l.is_empty()) => true,
        _ => walk(ty),
    }
}

/// A project candidate's signature as its declaration writes it, so a type
/// name the author chose (`int`, a second name) is kept where the checker's
/// reading would replace it (record 210, section 4). A `fn` renders as a
/// function type over its written parameter and return types; a `const` is
/// its written annotation. Whitespace runs collapse to one space, so a record
/// written over several lines reads on one. `None` when a span does not fit
/// the text, which leaves the caller with the checker's reading.
fn written_signature(decl: &Decl, text: &str) -> Option<String> {
    let src = |te: &TypeExpr| {
        let span = te.span();
        text.get(span.start as usize..span.end as usize)
            .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
    };
    match decl {
        Decl::Fn(f) => {
            let params = f.params.iter().map(|p| src(&p.ty)).collect::<Option<Vec<_>>>()?;
            let ret = match &f.return_ty {
                Some(r) => src(r)?,
                None => "void".to_string(),
            };
            let prefix = if f.is_async { "async " } else { "" };
            Some(format!("{prefix}fn({}) -> {ret}", params.join(", ")))
        }
        Decl::Const(c) => src(c.ty.as_ref()?),
        _ => None,
    }
}

/// `ty`, a function type, marked async or not.
fn with_async(ty: &Ty, is_async: bool) -> Ty {
    match ty {
        Ty::Fn {
            params,
            return_ty,
            type_params,
            ..
        } => Ty::Fn {
            params: params.clone(),
            return_ty: return_ty.clone(),
            is_async,
            type_params: type_params.clone(),
        },
        other => other.clone(),
    }
}

/// One pairing of the call, for the answer.
fn pairing_value(position: &str, fit: &glyph_typechecker::PairFit) -> Value {
    let (answer, rule) = match &fit.answer {
        Assignability::Compatible { rule } => ("COMPATIBLE", Some(*rule)),
        Assignability::Incompatible => ("WILL_FAIL", None),
        Assignability::NoRule => ("UNDETERMINED", None),
    };
    json!({
        "position": position,
        "value": display_ty(&fit.found),
        "declared": display_ty(&fit.expected),
        "answer": answer,
        "rule": rule,
    })
}

/// Decide one candidate against the query, or `None` when it does not fit.
fn judge(
    probe_ast: &glyph_ast::Module,
    probe_resolved: &ResolvedModule,
    prelude: &Prelude,
    decls: &dyn DeclTyResolver,
    query: &Ty,
    candidate: &Candidate<'_>,
) -> Option<(Tier, String, Value, Option<Value>)> {
    let (
        Ty::Fn {
            params: qparams,
            return_ty: qret,
            is_async: qasync,
            ..
        },
        Ty::Fn {
            is_async: casync, ..
        },
    ) = (query, &candidate.ty)
    else {
        return None;
    };
    // A call of an async function is a pending value (D51), which nothing but
    // a wait accepts, so an async candidate fits an async query and a
    // synchronous one fits a synchronous query, and never across.
    if qasync != casync {
        return None;
    }
    let generic = is_generic(&candidate.ty);
    if !generic
        && glyph_typechecker::signatures_identical(
            probe_ast,
            probe_resolved,
            prelude,
            decls,
            query,
            &candidate.ty,
        )
    {
        return Some((
            Tier::Exact,
            "the candidate's signature is the query's: the same parameter types in the same \
             order, the same return type and the same `async`, after second names are \
             expanded (D46)"
                .to_string(),
            Value::Null,
            None,
        ));
    }
    let stdlib = match candidate.home {
        Home::Stdlib => Some((candidate.module.as_str(), candidate.name.as_str())),
        Home::Project { .. } => None,
    };
    let args: Vec<Ty> = qparams.iter().map(|p| p.ty.clone()).collect();
    let fit = glyph_typechecker::call_fit(
        probe_ast,
        probe_resolved,
        prelude,
        decls,
        &candidate.ty,
        stdlib,
        &args,
        qret,
    )?;
    let mut pairings: Vec<Value> = fit
        .args
        .iter()
        .enumerate()
        .map(|(i, p)| pairing_value(&format!("argument {}", i + 1), p))
        .collect();
    pairings.push(pairing_value("result", &fit.ret));
    for (param, bound) in &fit.bounds {
        pairings.push(pairing_value(&format!("the bound of `{param}`"), bound));
    }
    let all = || {
        fit.args
            .iter()
            .chain(std::iter::once(&fit.ret))
            .chain(fit.bounds.iter().map(|(_, b)| b))
    };
    if all().any(|p| p.answer == Assignability::Incompatible) {
        return None;
    }
    let instantiation = generic.then(|| {
        let mut m = serde_json::Map::new();
        for (name, ty) in &fit.instantiation {
            m.insert(name.to_string(), ty.as_ref().map(|t| json!(display_ty(t))).unwrap_or(Value::Null));
        }
        Value::Object(m)
    });
    let undecided: Vec<String> = fit
        .args
        .iter()
        .enumerate()
        .filter(|(_, p)| p.answer == Assignability::NoRule)
        .map(|(i, p)| {
            format!(
                "argument {} (a `{}` where `{}` is declared)",
                i + 1,
                display_ty(&p.found),
                display_ty(&p.expected)
            )
        })
        .chain((fit.ret.answer == Assignability::NoRule).then(|| {
            format!(
                "the result (a `{}` where `{}` is declared)",
                display_ty(&fit.ret.found),
                display_ty(&fit.ret.expected)
            )
        }))
        .chain(fit.bounds.iter().filter(|(_, b)| b.answer == Assignability::NoRule).map(|(param, b)| {
            format!(
                "the bound of `{param}` (`{}` bound where `{}` is its bound)",
                display_ty(&b.found),
                display_ty(&b.expected)
            )
        }))
        .collect();
    let unbound: Vec<String> = fit
        .instantiation
        .iter()
        .filter(|(_, t)| t.is_none())
        .map(|(n, _)| format!("`{n}`"))
        .collect();
    if !undecided.is_empty() {
        let mut because = format!(
            "no pairing of a call with the query's parameter types is refused, and the \
             checker has no rule deciding {}",
            undecided.join(", ")
        );
        if !unbound.is_empty() {
            because.push_str(&format!(
                ". The call binds no type for {}, so a position naming it is compared with \
                 nothing",
                unbound.join(", ")
            ));
        }
        return Some((Tier::Undetermined, because, Value::Array(pairings), instantiation));
    }
    Some((
        Tier::Assignable,
        "a call of the candidate with arguments of the query's parameter types type-checks \
         under the checker's own call rules, and its result is accepted where the query's \
         return is declared"
            .to_string(),
        Value::Array(pairings),
        instantiation,
    ))
}

/// Find the functions whose signature fits a function type.
pub(super) fn tool_signatures(args: &Value, server: &mut Server) -> Result<String, String> {
    let root = server.root.clone();
    let (asked, query_expr) = read_query(args)?;
    let limit = read_limit(args)?;
    let scoped = !matches!(args.get("path"), None | Some(Value::Null));

    let (project, anchor_module, base) = if scoped {
        let (path, _) = read_file(args, &root)?;
        let project_root = crate::module_root_for(&path, &root);
        let project = server.project_mut(&project_root, &path);
        let Some(anchor) = project.queried(&path) else {
            return Err(format!(
                "{} could not be read, so there is no scope to resolve the query in.",
                display_path(&root, &path)
            ));
        };
        let anchor_module = anchor.module_path.clone();
        let anchor_file = anchor.file;
        let parsed = glyph_db::parse_module(&project.db, anchor_file);
        let Some(module_ast) = parsed.module() else {
            return Err(format!(
                "{} does not parse, so no type can be resolved in its scope. \
                 `glyph_diagnostics` on it reports why.",
                display_path(&root, &path)
            ));
        };
        if module_ast.items.iter().any(|d| d.name().is_some_and(|n| n.as_ref() == PROBE_QUERY)) {
            return Err(format!(
                "{} already declares `{PROBE_QUERY}`, which is the name this tool writes into a \
                 scratch copy of the module to resolve the query. Rename it, or ask from \
                 another file of the same project.",
                display_path(&root, &path)
            ));
        }
        let base = anchor_file.source_text(&project.db).clone();
        (project, Some(anchor_module), base)
    } else {
        let project_root = impact_root(&root)?;
        let project = server.project_mut(&project_root, &project_root);
        (project, None, String::new())
    };

    let cut = base.len() as u32;
    let probe = project.write_probe(format!("{base}\ntype {PROBE_QUERY} = {asked}\n"));
    let db = &project.db;
    let parsed = glyph_db::parse_module(db, probe);
    let Some(probe_ast) = parsed.module() else {
        return Err(format!(
            "`{asked}` did not parse in the scope it was asked in: {}",
            parsed
                .error()
                .map(|e| e.to_string())
                .unwrap_or_else(|| "the module did not parse".to_string())
        ));
    };
    let resolved = glyph_db::resolve(db, probe);
    let probe_text = probe.source_text(db).clone();
    if let Some(err) = resolved.errors().iter().find(|e| e.span().start >= cut) {
        let span = err.span();
        let name = probe_text
            .get(span.start as usize..span.end as usize)
            .unwrap_or_default()
            .to_string();
        if anchor_module.is_none() {
            let mut names = Vec::new();
            written_names(&query_expr, &mut names);
            let head = names
                .iter()
                .find(|n| name.contains(n.as_str()))
                .cloned()
                .unwrap_or(name.clone());
            let declared_in = project_types_named(project, &head);
            if !declared_in.is_empty() {
                return Err(format!(
                    "`{head}` is a type this project declares (in {}), and a project type is \
                     resolved in the scope of a file. Send `path` naming the file whose scope \
                     the query is written in, as you would write the annotation there.",
                    declared_in
                        .iter()
                        .map(|m| format!("`{m}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        }
        // The resolver's help is the part an agent acts on (record 222): for
        // `Promise` it names `async fn`, which is how Glyph spells it.
        let help = err.help().map(|h| format!(" {h}")).unwrap_or_default();
        return Err(format!(
            "`{name}` does not resolve {}: {err}. The query is read exactly as an annotation \
             is written there.{help}",
            match &anchor_module {
                Some(m) => format!("in module `{m}`"),
                None => "with no `path`, where only prelude types are in scope".to_string(),
            }
        ));
    }
    let Some(probe_resolved) = resolved.resolved() else {
        return Err(format!(
            "the scope the query was asked in does not resolve, so `{asked}` cannot be read in \
             it. `glyph_diagnostics` on that file reports why."
        ));
    };
    let decls = SalsaDeclTy::new(db, probe);
    let prelude = db.prelude();
    let Some(body) = probe_ast.items.iter().find_map(|d| match d {
        Decl::Type(t) if t.name.as_ref() == PROBE_QUERY => Some(&t.body),
        _ => None,
    }) else {
        return Err(
            "the probe module lost the query's declaration, which is a bug in this tool rather \
             than a fact about the project"
                .to_string(),
        );
    };
    let render_module = anchor_module.clone().unwrap_or_else(|| NO_SCOPE_MODULE.to_string());
    let lowered = Lowerer::new(probe_resolved, prelude).lower(body);
    let mut query = Lowerer::for_export(probe_resolved, prelude, &render_module).export_inferred(&lowered);
    if !matches!(query, Ty::Fn { .. }) {
        // A name is read through to what it stands for, with the expansion
        // the relation reads a second name with (record 210, section 4), so
        // `Fx` and the function type it names get the same answer.
        query = match glyph_typechecker::read_named_query(probe_ast, probe_resolved, prelude, &decls, &query) {
            NamedQuery::Function(ty) => ty,
            NamedQuery::NotAName => return Err(not_a_function_type(&asked)),
            NamedQuery::Unapplied { generics } => {
                return Err(format!(
                    "`{asked}` is generic, and its body says nothing until its type arguments are \
                     written: write its type arguments, as an annotation would (`{asked}<{}>`).",
                    generics.iter().map(|g| g.to_string()).collect::<Vec<_>>().join(", ")
                ))
            }
            NamedQuery::Opaque => {
                return Err(format!(
                    "`{asked}` stands for an `extern_ts` or `typeof` type, so there is no Glyph \
                     type behind it to compare a signature with. Write the function type itself."
                ))
            }
            NamedQuery::NotFunction(ty) => {
                return Err(format!(
                    "`{asked}` stands for `{}`, not a function type, and this searches for \
                     functions by what they take and return. `glyph_symbols` searches \
                     declarations by name.",
                    display_ty(&ty)
                ))
            }
        };
    }
    if display_ty(&query).contains('?') {
        return Err(format!(
            "`{asked}` holds a position the checker has no type for (an `extern_ts` escape, a \
             `typeof`, or a name that is not a type), and a signature with an unknown position \
             cannot be compared with anything."
        ));
    }

    // The candidates, and what is not searched.
    let mut candidates: Vec<Candidate<'_>> = Vec::new();
    let mut unparsed: Vec<String> = Vec::new();
    let mut no_signature: Vec<String> = Vec::new();
    let mut components = 0usize;
    let mut inferred_consts: Vec<String> = Vec::new();
    let mut lambdas = 0usize;
    let mut foreign: BTreeSet<String> = BTreeSet::new();
    let searched = project.searched();
    let project_modules: BTreeSet<&str> = searched.iter().map(|(_, e)| e.module_path.as_str()).collect();
    let mut searched_fns = 0usize;
    let mut searched_consts = 0usize;
    let parsed_files: Vec<(&Path, &ProjectFile, glyph_db::ParsedModule)> = searched
        .iter()
        .map(|(p, e)| (*p, *e, glyph_db::parse_module(db, e.file)))
        .collect();
    for (fpath, entry, parsed) in &parsed_files {
        let Some(module) = parsed.module() else {
            unparsed.push(display_path(&root, fpath));
            continue;
        };
        lambdas += lambda_count(module);
        for decl in &module.items {
            match decl {
                Decl::Fn(f) => {
                    let ty = glyph_db::exported_fn(db, entry.file, f.name.clone()).ty().clone();
                    let entity = format!("{}::{}", entry.module_path, f.name);
                    if !matches!(ty, Ty::Fn { .. }) {
                        no_signature.push(entity);
                        continue;
                    }
                    searched_fns += 1;
                    candidates.push(Candidate {
                        module: entry.module_path.clone(),
                        name: f.name.to_string(),
                        public: f.is_public || f.name.as_ref() == "main",
                        ty,
                        home: Home::Project { file: entry.file, decl },
                    });
                }
                Decl::Const(c) => {
                    let ty = glyph_db::exported_const(db, entry.file, c.name.clone()).ty().clone();
                    let entity = format!("{}::{}", entry.module_path, c.name);
                    if c.ty.is_none() {
                        if matches!(ty, Ty::Fn { .. }) {
                            inferred_consts.push(entity);
                        }
                        continue;
                    }
                    let Some(fn_ty) = declared_fn_type(&decls, &ty) else {
                        continue;
                    };
                    searched_consts += 1;
                    candidates.push(Candidate {
                        module: entry.module_path.clone(),
                        name: c.name.to_string(),
                        public: c.is_public,
                        ty: fn_ty,
                        home: Home::Project { file: entry.file, decl },
                    });
                }
                Decl::Component(_) => components += 1,
                Decl::Import(i) => {
                    let path = module_segments(&i.path);
                    if !path.starts_with("std/") && !project_modules.contains(path.as_str()) {
                        foreign.insert(path);
                    }
                }
                Decl::Type(_) | Decl::Interface(_) => {}
            }
        }
    }
    let stubs = StdlibStubs::new();
    let (mut stdlib_complete, mut stdlib_partial) = (0usize, 0usize);
    let mut unsigned_fns: Vec<String> = Vec::new();
    let mut unsigned_other: Vec<String> = Vec::new();
    for (path, exports) in stubs.iter() {
        for name in exports.names.iter() {
            match glyph_typechecker::stdlib_signature(prelude, path, name) {
                Some(ty @ Ty::Fn { .. }) if !display_ty(&ty).contains('?') => {
                    stdlib_complete += 1;
                    candidates.push(Candidate {
                        module: path.to_string(),
                        name: name.to_string(),
                        public: true,
                        ty,
                        home: Home::Stdlib,
                    });
                }
                Some(ty @ Ty::Fn { .. }) if display_ty(&ty).contains('?') => stdlib_partial += 1,
                // A value the tables type that is not a function: no call of
                // it fits a function type, so there is nothing to search.
                Some(_) => {}
                // No signature: a function the search misses, or a type or a
                // constant, which is never a candidate. Told apart by the
                // resolver's type-only and constants tables and the checker's
                // builtin unions, each kept in step with the runtime by a gate.
                None => {
                    let entity = format!("{path}::{name}");
                    let not_a_function = glyph_resolver::is_stdlib_type_only(path, name)
                        || glyph_resolver::is_stdlib_constant(path, name)
                        || glyph_typechecker::builtin_union(path, name).is_some();
                    match not_a_function {
                        true => unsigned_other.push(entity),
                        false => unsigned_fns.push(entity),
                    }
                }
            }
        }
    }

    // The stub table is keyed by a hash map, so its order is not stable from
    // one process to the next; the names are listed sorted.
    unsigned_fns.sort();
    unsigned_other.sort();

    // Judge each candidate.
    let mut found: Vec<Found> = Vec::new();
    let mut async_only: Vec<String> = Vec::new();
    let query_async = matches!(query, Ty::Fn { is_async: true, .. });
    for candidate in &candidates {
        // An async candidate fits only an async query and a synchronous one
        // only a synchronous query (D51). One that would fit but for that is
        // counted, so an empty answer does not read as "nothing does this".
        if let Ty::Fn { is_async, .. } = &candidate.ty {
            if *is_async != query_async {
                let flipped = Candidate {
                    module: candidate.module.clone(),
                    name: candidate.name.clone(),
                    public: candidate.public,
                    ty: with_async(&candidate.ty, query_async),
                    home: match &candidate.home {
                        Home::Project { file, decl } => Home::Project { file: *file, decl },
                        Home::Stdlib => Home::Stdlib,
                    },
                };
                if judge(probe_ast, probe_resolved, prelude, &decls, &query, &flipped).is_some() {
                    async_only.push(format!("{}::{}", candidate.module, candidate.name));
                }
                continue;
            }
        }
        let Some((tier, because, pairings, instantiation)) =
            judge(probe_ast, probe_resolved, prelude, &decls, &query, candidate)
        else {
            continue;
        };
        let entity = format!("{}::{}", candidate.module, candidate.name);
        let described = match candidate.home {
            Home::Project { .. } => describe_symbol(project, &root, &candidate.module, &candidate.name).ok(),
            Home::Stdlib => describe_stdlib_symbol(project, &root, &candidate.module, &candidate.name)
                .and_then(|r| r.ok()),
        };
        let described = described.unwrap_or(Value::Null);
        let get = |k: &str| described.get(k).cloned().unwrap_or(Value::Null);
        let mut out = serde_json::Map::new();
        out.insert("entity".to_string(), json!(entity));
        out.insert("tier".to_string(), json!(tier.wire()));
        out.insert("because".to_string(), json!(because));
        out.insert(
            "kind".to_string(),
            json!(match candidate.home {
                Home::Project { decl: Decl::Const(_), .. } => "const",
                _ => "function",
            }),
        );
        out.insert("pub".to_string(), json!(candidate.public));
        let read_as = display_ty(&candidate.ty);
        let written = match &candidate.home {
            Home::Project { file, decl } => written_signature(decl, file.source_text(db)),
            Home::Stdlib => None,
        };
        out.insert("signature".to_string(), json!(written.unwrap_or_else(|| read_as.clone())));
        out.insert("read_as".to_string(), json!(read_as));
        let location = match (&candidate.home, get("path"), get("range")) {
            (Home::Project { .. }, Value::String(p), range @ Value::Object(_)) => {
                Some(json!({ "path": p, "range": range }))
            }
            _ => None,
        };
        fact(
            &mut out,
            "location",
            location,
            super::STDLIB_NO_SOURCE.to_string(),
        );
        out.insert("origin".to_string(), get("origin"));
        out.insert("origin_absent".to_string(), get("origin_absent"));
        out.insert("origin_detail".to_string(), get("origin_detail"));
        let examples = get("examples");
        fact(
            &mut out,
            "examples",
            (!examples.is_null()).then_some(examples),
            match get("examples_absent") {
                Value::String(s) => s,
                _ => format!("no `@example` is written above `{entity}`."),
            },
        );
        match instantiation {
            Some(inst) => {
                out.insert("instantiation".to_string(), inst);
                out.insert("instantiation_absent".to_string(), Value::Null);
            }
            None => {
                out.insert("instantiation".to_string(), Value::Null);
                out.insert(
                    "instantiation_absent".to_string(),
                    json!("the candidate takes no type parameter, so a call instantiates nothing"),
                );
            }
        }
        if tier == Tier::Exact {
            out.insert("pairings".to_string(), Value::Null);
            out.insert(
                "pairings_absent".to_string(),
                json!("an EXACT candidate is the query's own type, so no pairing is compared"),
            );
        } else {
            out.insert("pairings".to_string(), pairings);
            out.insert("pairings_absent".to_string(), Value::Null);
        }
        let importable = anchor_module.as_ref().map(|anchor| match candidate.home {
            Home::Stdlib => (
                true,
                format!("`{}` is a stdlib module, and any module may import it", candidate.module),
            ),
            Home::Project { .. } if &candidate.module == anchor => (
                true,
                format!("`{entity}` is declared in module `{anchor}` itself"),
            ),
            Home::Project { .. } if candidate.public => (
                true,
                format!("`{entity}` is `pub`, so module `{anchor}` can import it"),
            ),
            Home::Project { .. } => (
                false,
                format!(
                    "`{entity}` is private to module `{}`, so module `{anchor}` cannot import \
                     it. It already does what the query asks: making it `pub` reuses it, and \
                     writing a second one in `{anchor}` duplicates it",
                    candidate.module
                ),
            ),
        });
        match importable {
            Some((yes, why)) => {
                out.insert("importable_from_scope".to_string(), json!(yes));
                out.insert("importable_from_scope_because".to_string(), json!(why));
                out.insert("importable_from_scope_absent".to_string(), Value::Null);
            }
            None => {
                out.insert("importable_from_scope".to_string(), Value::Null);
                out.insert("importable_from_scope_because".to_string(), Value::Null);
                out.insert(
                    "importable_from_scope_absent".to_string(),
                    json!("no `path` was sent, so there is no scope to import into"),
                );
            }
        }
        found.push(Found {
            tier,
            home_rank: match candidate.home {
                Home::Project { .. } => 0,
                Home::Stdlib => 1,
            },
            public: candidate.public,
            entity,
            value: Value::Object(out),
        });
    }

    // The built-in methods (G561): each is a candidate, excluded with its
    // class, or counted as not searched, and the three add up to the table.
    let mut method_excluded: [Vec<String>; 4] = Default::default();
    let mut method_not_searched: [Vec<String>; 2] = Default::default();
    let mut searched_methods = 0usize;
    let sync_query = with_async(&query, false);
    for receiver in RECEIVERS {
        for m in receiver.methods() {
            let entity = method_entity(receiver, m);
            match method_bucket(m) {
                MethodBucket::Excluded(i) => {
                    method_excluded[i].push(entity);
                    continue;
                }
                MethodBucket::NotSearched(i) => {
                    method_not_searched[i].push(entity);
                    continue;
                }
                MethodBucket::Candidate => searched_methods += 1,
            }
            // A built-in method is synchronous: it fits an async query only
            // as one that would fit but for `async` (D51).
            if query_async {
                if judge_method(probe_ast, probe_resolved, prelude, &decls, &sync_query, receiver, m).is_some() {
                    async_only.push(entity);
                }
                continue;
            }
            let Some((tier, because, pairings, instantiation, read_as)) =
                judge_method(probe_ast, probe_resolved, prelude, &decls, &query, receiver, m)
            else {
                continue;
            };
            let qcount = match &query {
                Ty::Fn { params, .. } => params.len(),
                _ => 0,
            };
            let mut out = serde_json::Map::new();
            out.insert("entity".to_string(), json!(entity));
            out.insert("tier".to_string(), json!(tier.wire()));
            out.insert("because".to_string(), json!(because));
            out.insert("kind".to_string(), json!("method"));
            out.insert("receiver".to_string(), json!(receiver_spelling(receiver)));
            out.insert("call".to_string(), json!(method_call_text(m, qcount)));
            out.insert("pub".to_string(), Value::Null);
            out.insert(
                "pub_absent".to_string(),
                json!("a built-in method has no visibility: every value of its receiver type has it"),
            );
            out.insert("signature".to_string(), json!(method_signature_text(receiver, m)));
            out.insert("read_as".to_string(), json!(display_ty(&read_as)));
            fact(
                &mut out,
                "location",
                None,
                "a built-in method is declared by TypeScript's library, not by Glyph source or the \
                 stdlib the compiler carries, so there is no file and no span to report"
                    .to_string(),
            );
            out.insert("origin".to_string(), json!("opaque-ts"));
            out.insert("origin_absent".to_string(), Value::Null);
            out.insert(
                "origin_detail".to_string(),
                json!(
                    "TypeScript's library (`lib: [\"esnext\", \"dom\"]`, the pinned version in \
                     `.github/ci-tools`) declares the method, and `scripts/check_builtin_members.py` \
                     generates the checker's row from it; no Glyph module declares it"
                ),
            );
            fact(
                &mut out,
                "examples",
                None,
                format!("`{entity}` is declared by TypeScript's library, where no `@example` is written"),
            );
            match instantiation {
                Some(inst) => {
                    out.insert("instantiation".to_string(), inst);
                    out.insert("instantiation_absent".to_string(), Value::Null);
                }
                None => {
                    out.insert("instantiation".to_string(), Value::Null);
                    out.insert(
                        "instantiation_absent".to_string(),
                        json!("the method's receiver is not generic, so a call instantiates nothing"),
                    );
                }
            }
            if tier == Tier::Exact {
                out.insert("pairings".to_string(), Value::Null);
                out.insert(
                    "pairings_absent".to_string(),
                    json!("an EXACT candidate is the query's own type, so no pairing is compared"),
                );
            } else {
                out.insert("pairings".to_string(), pairings);
                out.insert("pairings_absent".to_string(), Value::Null);
            }
            match &anchor_module {
                Some(_) => {
                    out.insert("importable_from_scope".to_string(), json!(true));
                    out.insert(
                        "importable_from_scope_because".to_string(),
                        json!("a method needs no import: it is read off the receiver"),
                    );
                    out.insert("importable_from_scope_absent".to_string(), Value::Null);
                }
                None => {
                    out.insert("importable_from_scope".to_string(), Value::Null);
                    out.insert("importable_from_scope_because".to_string(), Value::Null);
                    out.insert(
                        "importable_from_scope_absent".to_string(),
                        json!("no `path` was sent, so there is no scope to import into"),
                    );
                }
            }
            found.push(Found {
                tier,
                home_rank: 2,
                public: true,
                entity,
                value: Value::Object(out),
            });
        }
    }

    async_only.sort();
    found.sort_by(|a, b| {
        (a.tier, a.home_rank, !a.public, &a.entity).cmp(&(b.tier, b.home_rank, !b.public, &b.entity))
    });
    let count = |t: Tier| found.iter().filter(|f| f.tier == t).count();
    let totals = json!({
        "EXACT": count(Tier::Exact),
        "ASSIGNABLE": count(Tier::Assignable),
        "UNDETERMINED": count(Tier::Undetermined),
    });
    let truncated = found.len() > limit;
    let matches: Vec<Value> = found.into_iter().take(limit).map(|f| f.value).collect();

    let not_searched = vec![
        json!({
            "class": "stdlib functions with no signature",
            "count": unsigned_fns.len(),
            "names": unsigned_fns,
            "why": "the checker's stdlib tables hold no type for these functions, so there is \
                    nothing to compare a query with. These are what the search misses in the \
                    stdlib",
        }),
        json!({
            "class": "stdlib types and constants with no signature",
            "count": unsigned_other.len(),
            "names": unsigned_other,
            "why": "a type or a constant is not a function, so it is never a candidate. Listed \
                    so the stdlib exports add up",
        }),
        json!({
            "class": "stdlib exports with a partial signature",
            "count": stdlib_partial,
            "why": "the signature holds a `?`, a position the table has no type for, so a \
                    comparison would decide nothing there",
        }),
        json!({
            "class": "npm and node values",
            "count": foreign.len(),
            "unit": "modules this project imports that are neither one of its files nor the stdlib",
            "names": foreign.iter().collect::<Vec<_>>(),
            "why": "their types are TypeScript no Glyph pass reads, so there is no signature \
                    here to compare",
        }),
        json!({
            "class": "local lambdas",
            "count": lambdas,
            "why": "a lambda has no name to reuse and lives inside the body that writes it",
        }),
        json!({
            "class": "components",
            "count": components,
            "why": "a component is rendered as an element, not called with arguments",
        }),
        json!({
            "class": "constants whose function type is inferred, not declared",
            "count": inferred_consts.len(),
            "names": inferred_consts,
            "why": "only a `const` declared with a function type is searched; write the \
                    annotation to include one",
        }),
        json!({
            "class": "functions with no signature the checker holds",
            "count": no_signature.len(),
            "names": no_signature,
            "why": "the declaration's module did not resolve, so its signature was not lowered",
        }),
        json!({
            "class": "files that do not parse",
            "count": unparsed.len(),
            "names": unparsed,
            "why": "a file that does not parse declares nothing this can read; `glyph_diagnostics` \
                    on it reports why",
        }),
    ];

    let mut not_searched = not_searched;
    for (i, (class, why)) in METHOD_NOT_SEARCHED.iter().enumerate() {
        not_searched.insert(
            3 + i,
            json!({
                "class": class,
                "count": method_not_searched[i].len(),
                "names": method_not_searched[i],
                "why": why,
            }),
        );
    }
    let mut excluded = vec![json!({
        "class": "fits except for async",
        "count": async_only.len(),
        "names": async_only,
        "why": if query_async {
            "each would fit the query if the query were synchronous. A call of a synchronous \
             function is a value, not a pending one, so it is not what an async signature \
             describes (D51)"
        } else {
            "each would fit the query if the query were async. A call of an async function \
             is a pending value that only a wait accepts (D51), so it does not fit a \
             synchronous signature; ask with `async fn(...)` to list them"
        },
    })];
    for (i, (class, why)) in METHOD_EXCLUDED.iter().enumerate() {
        excluded.push(json!({
            "class": class,
            "count": method_excluded[i].len(),
            "names": method_excluded[i],
            "why": why,
        }));
    }

    let mut out = serde_json::Map::new();
    out.insert(
        "query".to_string(),
        json!({ "asked": asked, "read_as": display_ty(&query) }),
    );
    match &anchor_module {
        Some(m) => {
            out.insert("module".to_string(), json!(m));
            out.insert("module_absent".to_string(), Value::Null);
        }
        None => {
            out.insert("module".to_string(), Value::Null);
            out.insert(
                "module_absent".to_string(),
                json!("no `path` was sent, so the query was read with the prelude in scope and nothing else"),
            );
        }
    }
    out.insert("totals".to_string(), totals);
    out.insert("limit".to_string(), json!(limit));
    out.insert("truncated".to_string(), json!(truncated));
    out.insert("matches".to_string(), Value::Array(matches));
    out.insert(
        "searched".to_string(),
        json!({
            "project_functions": searched_fns,
            "project_consts": searched_consts,
            "stdlib_functions": stdlib_complete,
            "methods": searched_methods,
        }),
    );
    out.insert("not_searched".to_string(), Value::Array(not_searched));
    out.insert("excluded".to_string(), Value::Array(excluded));
    Ok(to_json(&Value::Object(out)))
}
