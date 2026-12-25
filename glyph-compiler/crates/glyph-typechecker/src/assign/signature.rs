//! The two questions signature search asks of the checker (record 196,
//! section 11): is a candidate's signature the query's, and does a call of the
//! candidate with arguments of the query's parameter types type-check.
//!
//! Neither is a second relation. The first reads both types through the
//! expansion the relation itself reads a type through (D46, G315) and compares
//! what is left. The second is the call rules: the arity floor and ceiling,
//! the call-site binder for the callee's type parameters
//! (`collect_type_param_bindings`), and `assign_incompatible` with
//! `accepting_rule` on each argument and on the result, the same split
//! `assignability` reports. A pairing the relation stays silent on is
//! `NoRule` here as it is there.

use std::sync::Arc;

use glyph_ast::{Ident, Module};
use glyph_resolver::{Prelude, ResolvedModule};

use super::{
    alias_body_applied, builtin_method_ty, builtin_rest_ty, collect_type_param_bindings, imported_decl_chain_end,
    Candidates, ReceiverRead,
    split_type_app, stdlib_param_key, substitute_type_params, sql_query, Assignability, Assigner, DeclTyResolver,
    FileFieldUses, FileMatchCoverage, Sinks, TypeError, TypeMap,
};
use crate::builtin_members::{BuiltinMethod, BuiltinReceiver, MethodSig};
use crate::ty::{FnParam, ParamOwner, Primitive, RecordField, Ty, UnionVariant};

/// One pairing of a call: the type handed over, the type it goes into, and
/// what the relation says about the two.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairFit {
    pub found: Ty,
    pub expected: Ty,
    pub answer: Assignability,
}

/// How a call of a function fares with arguments of given types, under the
/// checker's own call rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallFit {
    /// One per argument, in order: the argument's type against the
    /// parameter's, with the callee's type parameters instantiated.
    pub args: Vec<PairFit>,
    /// The call's result against the type it is declared to go into.
    pub ret: PairFit,
    /// Each type parameter the call instantiates, in the callee's order, with
    /// the type the binder bound it to, or `None` when nothing bound it.
    pub instantiation: Vec<(Ident, Option<Ty>)>,
    /// Each bound the call checks (G264, D72): the type a type parameter was
    /// bound to against the bound its declaration writes, with every
    /// parameter the call binds put in. A parameter with no bound, one the
    /// checker does not read, and one nothing bound are not here, as a call
    /// does not judge them either.
    pub bounds: Vec<(Ident, PairFit)>,
}

/// Does a call of `callee` with arguments of the types `args` type-check, and
/// is its result accepted where `declared_return` is declared.
///
/// `None` when `callee` is not a function type, or when the call's argument
/// count is outside the callee's arity (below its required parameters or
/// above all of them), which the checker refuses at the call (E0213).
///
/// `stdlib` names the stdlib function `callee` is the signature of, when it
/// is one, so a type parameter its row binds without an argument
/// (`json.parse`'s `T`) is bound the way a call of it binds it.
///
/// A type parameter nothing binds is `Unknown` where an argument is judged,
/// as it is at a real call, so a pairing that mentions one comes back
/// `NoRule` rather than compared against a type the call never chose.
#[allow(clippy::too_many_arguments)]
pub fn call_fit(
    module: &Module,
    resolved: &ResolvedModule,
    prelude: &Prelude,
    decl_ty_resolver: &dyn DeclTyResolver,
    callee: &Ty,
    stdlib: Option<(&str, &str)>,
    args: &[Ty],
    declared_return: &Ty,
) -> Option<CallFit> {
    let Ty::Fn {
        params,
        return_ty,
        type_params,
        ..
    } = callee
    else {
        return None;
    };
    let required = params.iter().filter(|p| !p.optional).count();
    if args.len() < required || args.len() > params.len() {
        return None;
    }
    let mut tm = TypeMap::new();
    let mut errors: Vec<TypeError> = Vec::new();
    let mut coverage = FileMatchCoverage::default();
    let mut field_uses = FileFieldUses::default();
    let assigner = Assigner::new(
        module,
        resolved,
        prelude,
        decl_ty_resolver,
        Sinks {
            tm: &mut tm,
            errors: &mut errors,
            coverage: &mut coverage,
            field_uses: &mut field_uses,
        },
        sql_query::SqlFacts::default(),
    );
    let keys = assigner.call_param_keys(callee, type_params.as_deref());
    let mut cands = Candidates::default();
    let reads = assigner.binder_reads();
    for (p, a) in params.iter().zip(args) {
        collect_type_param_bindings(&p.ty, a, &mut cands, &keys, &reads, false, None);
    }
    // The call's own choice (D92, record 248): the candidates' common
    // supertype, the contravariant fallback, and a parameter an undecided
    // candidate reached left open, so it is never claimed as `unknown`.
    let (mut subst, _) = cands.resolve(&reads);
    drop(reads);
    if let Some((key, field)) = stdlib {
        for (name, unwritten) in crate::stdlib::explicit_type_params(key, field) {
            let k = stdlib_param_key(&keys, key, field, name);
            subst.entry(k).or_insert(unwritten.ty());
        }
    }
    let instantiation = keys
        .iter()
        .map(|k| (k.1.clone(), subst.get(k).cloned().filter(|t| !t.is_unknown())))
        .collect();
    let mut at = subst.clone();
    for k in &keys {
        at.entry(k.clone()).or_insert(Ty::Unknown);
    }
    let pair = |found: &Ty, expected: &Ty| PairFit {
        found: found.clone(),
        expected: expected.clone(),
        answer: pair_answer(&assigner, found, expected),
    };
    let args = params
        .iter()
        .zip(args)
        .map(|(p, a)| pair(a, &substitute_type_params(&p.ty, &at)))
        .collect();
    let ret = pair(&substitute_type_params(return_ty, &at), declared_return);
    // The bounds, checked the way `check_call_bounds` checks them at a call:
    // a binding the call could not type is not judged.
    let bounds = keys
        .iter()
        .filter_map(|k| {
            let bound_to = subst.get(k).filter(|t| !t.is_unknown())?;
            let (_, applied) = assigner.instantiated_bound(k, &subst)?;
            Some((k.1.clone(), pair(bound_to, &applied)))
        })
        .collect();
    Some(CallFit {
        args,
        ret,
        instantiation,
        bounds,
    })
}

/// How a built-in method fares as a signature-search candidate (G561), with
/// the query's first parameter as its receiver and the rest as its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MethodFit {
    /// The query has no first parameter to be the receiver, the method's row
    /// is untyped, or the argument count is outside the method's arity
    /// (E0213 at a call): the method is not a candidate for this query.
    NotCallable,
    /// The checker's member-read receiver resolution reads the query's first
    /// parameter to the end and it is not this method's receiver: a member
    /// read on it would not find the method.
    ReceiverRefused,
    /// The resolution could not read the query's first parameter to the end
    /// (a declaration it cannot see), so whether it is the receiver is not
    /// decided.
    ReceiverUndecided,
    /// The receiver is accepted, and `call` is the method call's arguments
    /// and result under the checker's call rules.
    Fit {
        /// Whether the method, receiver first, is the query's type: the
        /// receiver is the query's first parameter exactly, and every other
        /// parameter, the arity and the return agree (D46). Never true on an
        /// `Array` method, which is generic in the element.
        exact: bool,
        /// The array's element the receiver binds `T` to, on an `Array`
        /// method; `None` on any other receiver.
        elem: Option<Ty>,
        /// What was compared, receiver first: the receiver type, then the
        /// row's parameters with `T` bound, then its return.
        read_as: Ty,
        call: Box<CallFit>,
    },
}

/// The receiver type a method of `receiver` is declared on, as Glyph spells
/// it; an `Array` method's receiver is `Array<elem>`.
fn receiver_ty(assigner: &Assigner<'_>, receiver: BuiltinReceiver, elem: &Ty) -> Ty {
    match receiver {
        BuiltinReceiver::Array => assigner.array_ty(elem.clone()),
        BuiltinReceiver::String => Ty::Prim(Primitive::String),
        BuiltinReceiver::Number => Ty::Prim(Primitive::Number),
        BuiltinReceiver::BigInt => Ty::Prim(Primitive::BigInt),
        BuiltinReceiver::Bool => Ty::Prim(Primitive::Bool),
    }
}

/// `callee` with `receiver` put in front of its parameters.
fn prepend_receiver(callee: &Ty, receiver: Ty) -> Option<Ty> {
    let Ty::Fn {
        params,
        return_ty,
        is_async,
        ..
    } = callee
    else {
        return None;
    };
    let mut all = vec![FnParam {
        name: None,
        owned: false,
        ty: receiver,
        optional: false,
    }];
    all.extend(params.iter().cloned());
    Some(Ty::Fn {
        params: all,
        return_ty: return_ty.clone(),
        is_async: *is_async,
        type_params: None,
    })
}

/// Does `q1.m(q2, ...)` type-check, where `q1, q2, ...` are the parameter
/// types of the function type `query`, and is its result accepted where the
/// query's return is declared (G561).
///
/// The receiver is decided by the checker's own member-read receiver
/// resolution (`builtin_receiver_read`, G288), the function a member read
/// uses to find a method, not by the relation: a member read reads the
/// apparent type. The call is the one the call arm checks a method call with
/// (G312): the row lowered to a function type with the receiver's element for
/// `T` (`builtin_method_ty`, or `builtin_rest_ty` for a rest row), then
/// `call_fit`, the arity floor and ceiling and the relation on each argument
/// and on the result. Nothing here is a copy of either.
#[allow(clippy::too_many_arguments)]
pub fn method_fit(
    module: &Module,
    resolved: &ResolvedModule,
    prelude: &Prelude,
    decl_ty_resolver: &dyn DeclTyResolver,
    receiver: BuiltinReceiver,
    method: &BuiltinMethod,
    query: &Ty,
) -> MethodFit {
    let Ty::Fn {
        params: qparams,
        return_ty: qret,
        ..
    } = query
    else {
        return MethodFit::NotCallable;
    };
    let Some((first, rest)) = qparams.split_first() else {
        return MethodFit::NotCallable;
    };
    if first.optional || matches!(method.sig, MethodSig::Untyped(_)) {
        return MethodFit::NotCallable;
    }
    let mut tm = TypeMap::new();
    let mut errors: Vec<TypeError> = Vec::new();
    let mut coverage = FileMatchCoverage::default();
    let mut field_uses = FileFieldUses::default();
    let assigner = Assigner::new(
        module,
        resolved,
        prelude,
        decl_ty_resolver,
        Sinks {
            tm: &mut tm,
            errors: &mut errors,
            coverage: &mut coverage,
            field_uses: &mut field_uses,
        },
        sql_query::SqlFacts::default(),
    );
    let elem = match assigner.builtin_receiver_read(&first.ty) {
        ReceiverRead::Receiver(r, elem) if r == receiver => elem,
        ReceiverRead::Receiver(..) | ReceiverRead::NotReceiver => return MethodFit::ReceiverRefused,
        ReceiverRead::Unread => return MethodFit::ReceiverUndecided,
    };
    let callee = match &method.sig {
        MethodSig::Typed { .. } => builtin_method_ty(&method.sig, &elem, |t| assigner.array_ty(t)),
        MethodSig::Rest { .. } => builtin_rest_ty(&method.sig, &elem, rest.len(), |t| assigner.array_ty(t)),
        MethodSig::Untyped(_) => return MethodFit::NotCallable,
    };
    let whole = prepend_receiver(&callee, receiver_ty(&assigner, receiver, &elem)).unwrap_or(Ty::Unknown);
    let exact = receiver != BuiltinReceiver::Array
        && matches!(method.sig, MethodSig::Typed { .. })
        && !mentions_unknown(query)
        && !mentions_unknown(&whole)
        && same_type(&expand_deep(&assigner, query), &expand_deep(&assigner, &whole));
    drop(assigner);
    let args: Vec<Ty> = rest.iter().map(|p| p.ty.clone()).collect();
    let Some(call) = call_fit(module, resolved, prelude, decl_ty_resolver, &callee, None, &args, qret) else {
        return MethodFit::NotCallable;
    };
    MethodFit::Fit {
        exact,
        elem: (receiver == BuiltinReceiver::Array).then_some(elem),
        read_as: whole,
        call: Box::new(call),
    }
}

/// The relation's three-way answer on one pairing, with one rule ahead of it:
/// a type is accepted where the same type is declared. The relation never
/// refuses that pairing, and for most shapes `accepting_rule` names it, but
/// not for every one (an imported interface, a function type), and a call
/// passing a value of exactly the declared type is not a question the
/// checker leaves open.
fn pair_answer(assigner: &Assigner<'_>, found: &Ty, expected: &Ty) -> Assignability {
    if !mentions_unknown(found) && same_type(&expand_deep(assigner, found), &expand_deep(assigner, expected)) {
        return Assignability::Compatible {
            rule: "the value's type and the declared type are the same type after second names \
                   are expanded (D46), and a type is accepted where it is itself declared",
        };
    }
    if assigner.assign_incompatible(found, expected) {
        return Assignability::Incompatible;
    }
    match assigner.accepting_rule(found, expected) {
        Some(rule) => Assignability::Compatible { rule },
        None => Assignability::NoRule,
    }
}

/// Whether two signatures are the same type: each read through the expansion
/// of second names and transparent declarations the relation reads a type
/// through (D46, G315), at every level, and compared with parameter names,
/// the `owned` marker and record field order set aside. Two function types
/// are the same when they take the same number of parameters, each of the
/// same type and the same optionality, return the same type and agree on
/// `async`.
pub fn signatures_identical(
    module: &Module,
    resolved: &ResolvedModule,
    prelude: &Prelude,
    decl_ty_resolver: &dyn DeclTyResolver,
    a: &Ty,
    b: &Ty,
) -> bool {
    let mut tm = TypeMap::new();
    let mut errors: Vec<TypeError> = Vec::new();
    let mut coverage = FileMatchCoverage::default();
    let mut field_uses = FileFieldUses::default();
    let assigner = Assigner::new(
        module,
        resolved,
        prelude,
        decl_ty_resolver,
        Sinks {
            tm: &mut tm,
            errors: &mut errors,
            coverage: &mut coverage,
            field_uses: &mut field_uses,
        },
        sql_query::SqlFacts::default(),
    );
    !mentions_unknown(a)
        && !mentions_unknown(b)
        && same_type(&expand_deep(&assigner, a), &expand_deep(&assigner, b))
}

/// What a declared type name, written where a function type is asked for,
/// stands for (record 210, section 4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NamedQuery {
    /// Not a declared name: a primitive, a prelude or stdlib type, or a
    /// structural type. There is no declaration to read through.
    NotAName,
    /// The declaration stands for this function type, its arguments
    /// substituted and its top read through second names (D46, G315).
    Function(Ty),
    /// A generic declaration written without its type arguments, whose body
    /// says nothing about the parameters until they are written.
    Unapplied { generics: Vec<Ident> },
    /// A declaration whose body is an `extern_ts` or `typeof` type, so no
    /// Glyph type is behind the name.
    Opaque,
    /// The declaration stands for this type, which is not a function type.
    NotFunction(Ty),
}

/// Read a declared type name through to what it stands for, the way the
/// relation reads a second name: follow the chain of names to the
/// declaration, substitute the written type arguments into its body, and
/// expand the top with the relation's own expansion (D46, G315). A body that
/// is itself a declared name is read through again, so `type Fy = Fx` and a
/// generic `type G<T> = Fx<T>` answer what `Fx` answers.
///
/// `ty` is a type as the export view lowers it, so a declaration of the
/// module itself is a `Ty::Imported` naming that module.
pub fn read_named_query(
    module: &Module,
    resolved: &ResolvedModule,
    prelude: &Prelude,
    decl_ty_resolver: &dyn DeclTyResolver,
    ty: &Ty,
) -> NamedQuery {
    let mut tm = TypeMap::new();
    let mut errors: Vec<TypeError> = Vec::new();
    let mut coverage = FileMatchCoverage::default();
    let mut field_uses = FileFieldUses::default();
    let assigner = Assigner::new(
        module,
        resolved,
        prelude,
        decl_ty_resolver,
        Sinks {
            tm: &mut tm,
            errors: &mut errors,
            coverage: &mut coverage,
            field_uses: &mut field_uses,
        },
        sql_query::SqlFacts::default(),
    );
    let mut current = ty.clone();
    let mut seen: Vec<(String, String)> = Vec::new();
    loop {
        let (base, args) = split_type_app(&current);
        let base = assigner.resolve_alias_chain(base);
        let Ty::Imported { module, name } = &base else {
            return match seen.is_empty() {
                true => NamedQuery::NotAName,
                false => NamedQuery::NotFunction(current),
            };
        };
        let Some((decl_module, decl_name, decl)) =
            imported_decl_chain_end(decl_ty_resolver, module.as_str(), name.as_ref())
        else {
            return match seen.is_empty() {
                true => NamedQuery::NotAName,
                false => NamedQuery::NotFunction(current),
            };
        };
        let key = (decl_module.clone(), decl_name.clone());
        if seen.contains(&key) {
            return NamedQuery::NotFunction(current);
        }
        seen.push(key);
        if !decl.generics.is_empty() && args.is_empty() {
            return NamedQuery::Unapplied {
                generics: decl.generics.clone(),
            };
        }
        let owner = ParamOwner::imported_type(&decl_module, &decl_name);
        let Some(body) = alias_body_applied(&decl.body, &owner, &decl.generics, args) else {
            return NamedQuery::Unapplied {
                generics: decl.generics.clone(),
            };
        };
        let body = assigner.expand_transparent(&body);
        match &body {
            Ty::Fn { .. } => return NamedQuery::Function(body),
            Ty::Unknown => return NamedQuery::Opaque,
            _ => current = body,
        }
    }
}

/// `ty` with `expand_transparent` applied at its top and at every type inside
/// it.
fn expand_deep(assigner: &Assigner<'_>, ty: &Ty) -> Ty {
    let top = assigner.expand_transparent(ty);
    match &top {
        Ty::App { base, args } => Ty::App {
            base: Arc::new(expand_deep(assigner, base)),
            args: args.iter().map(|a| expand_deep(assigner, a)).collect(),
        },
        Ty::Record { fields } => Ty::Record {
            fields: fields
                .iter()
                .map(|f| RecordField {
                    name: f.name.clone(),
                    ty: expand_deep(assigner, &f.ty),
                    optional: f.optional,
                })
                .collect(),
        },
        Ty::Fn {
            params,
            return_ty,
            is_async,
            type_params,
        } => Ty::Fn {
            params: params
                .iter()
                .map(|p| FnParam {
                    name: p.name.clone(),
                    owned: p.owned,
                    ty: expand_deep(assigner, &p.ty),
                    optional: p.optional,
                })
                .collect(),
            return_ty: Arc::new(expand_deep(assigner, return_ty)),
            is_async: *is_async,
            type_params: type_params.clone(),
        },
        Ty::Union { variants } => Ty::Union {
            variants: variants
                .iter()
                .map(|v| UnionVariant {
                    name: v.name.clone(),
                    payload: v.payload.as_ref().map(|p| expand_deep(assigner, p)),
                })
                .collect(),
        },
        Ty::Pending(inner) => Ty::Pending(Arc::new(expand_deep(assigner, inner))),
        _ => top,
    }
}

/// Structural identity on expanded types, with what does not change the type
/// set aside: a parameter's name and `owned` marker, the order record fields
/// are written in, and a function type's own type-parameter list (a generic
/// signature is never the same as a query, which cannot write one, and that
/// is decided by the caller before it asks).
fn same_type(a: &Ty, b: &Ty) -> bool {
    match (a, b) {
        (Ty::App { base: ab, args: aa }, Ty::App { base: bb, args: ba }) => {
            same_type(ab, bb) && aa.len() == ba.len() && aa.iter().zip(ba).all(|(x, y)| same_type(x, y))
        }
        (Ty::Record { fields: af }, Ty::Record { fields: bf }) => {
            af.len() == bf.len()
                && af.iter().all(|f| {
                    bf.iter()
                        .find(|g| g.name == f.name)
                        .is_some_and(|g| g.optional == f.optional && same_type(&f.ty, &g.ty))
                })
        }
        (
            Ty::Fn {
                params: ap,
                return_ty: ar,
                is_async: aasync,
                ..
            },
            Ty::Fn {
                params: bp,
                return_ty: br,
                is_async: basync,
                ..
            },
        ) => {
            aasync == basync
                && ap.len() == bp.len()
                && ap
                    .iter()
                    .zip(bp)
                    .all(|(x, y)| x.optional == y.optional && same_type(&x.ty, &y.ty))
                && same_type(ar, br)
        }
        (Ty::Union { variants: av }, Ty::Union { variants: bv }) => {
            av.len() == bv.len()
                && av.iter().zip(bv).all(|(x, y)| {
                    x.name == y.name
                        && match (&x.payload, &y.payload) {
                            (Some(p), Some(q)) => same_type(p, q),
                            (None, None) => true,
                            _ => false,
                        }
                })
        }
        (Ty::StringLiteralUnion(x), Ty::StringLiteralUnion(y)) => {
            let mut x = x.clone();
            let mut y = y.clone();
            x.sort();
            y.sort();
            x == y
        }
        (Ty::Pending(x), Ty::Pending(y)) => same_type(x, y),
        (Ty::Unknown, _) | (_, Ty::Unknown) => false,
        _ => a == b,
    }
}

/// Whether `ty` holds the checker's not-yet-inferred placeholder anywhere.
/// Such a type is never the same as another, since the placeholder says
/// nothing about what it stands for.
fn mentions_unknown(ty: &Ty) -> bool {
    match ty {
        Ty::Unknown => true,
        Ty::App { base, args } => mentions_unknown(base) || args.iter().any(mentions_unknown),
        Ty::Record { fields } => fields.iter().any(|f| mentions_unknown(&f.ty)),
        Ty::Fn {
            params, return_ty, ..
        } => params.iter().any(|p| mentions_unknown(&p.ty)) || mentions_unknown(return_ty),
        Ty::Union { variants } => variants
            .iter()
            .any(|v| v.payload.as_ref().is_some_and(mentions_unknown)),
        Ty::Pending(inner) => mentions_unknown(inner),
        _ => false,
    }
}
