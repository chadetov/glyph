//! E0204 on an index expression's key (G511, D79): the key of `c[k]`, read
//! or written, is compared with the key type of `c`.
//!
//! ```text
//! type Mode = "read" | "write"
//! mut m["exec"] = 2      // m: Record<Mode, number>
//! //    ^ E0204: expected `Mode`, found `"exec"`; `m`'s keys are `Mode`
//! let x = u["exec"]      // u: Record<Mode, unknown>, which E0224 allows
//! //      ^ E0204, the same
//! mut v["a"] = "x"       // v: Array<string>
//! //    ^ E0204: expected `number`, found `string`; an array is indexed by a number
//! ```
//!
//! What a key is held to, by container:
//!
//! * `Array<E>`: `number` (and `int`, which is one). A string literal that
//!   names one of the array's own members (`v["length"]`) is accepted, as
//!   `tsc` accepts it: `keyof E[]` holds the member names. A string literal
//!   that is a numeric name (`v["0"]`, `v["NaN"]`) is not judged, since `tsc`
//!   reads it as the numeric property. A numeric name is TypeScript's test,
//!   `String(Number(s)) === s`: `"1.5"`, `"-1"`, `"1e+21"` and `"Infinity"`
//!   are numeric names, and `"01"`, `"1e3"`, `"1.0"` and `"-0"` are not, so
//!   those are refused as `tsc` refuses them (TS7015).
//! * `Record<K, V>` with `K` a `string`: any string, and a number, which
//!   `keyof` of a string index signature holds too.
//! * `Record<K, V>` with `K` a `number`: a number. A string literal that is
//!   a numeric name (`r["1"]`, `r["Infinity"]`) is not judged, by the same
//!   test and for the same reason; `r["01"]` is refused.
//! * `Record<K, V>` with `K` a string-literal union: a key the union holds.
//!
//! Not judged: a container the checker does not read as one of these, a key
//! type that is none of these (a type parameter, an interop type), and a key
//! whose own type the checker does not know. Every refusal here is one `tsc`
//! makes (TS7053, TS7015, TS2538), at a write and at a read alike: a read is
//! emitted as `c[__glyph_key(c, k)]`, which `tsc` judges as the direct
//! `c[k]` (G576).

use glyph_ast::{Expr, Span};

use super::{ty_is_decidable, Assigner, KeyDomain};
use crate::builtin_members::{BuiltinMethod, BuiltinReceiver};
use crate::mutation::{bind_first, MemberClass};
use crate::pending::expr_source;
use crate::ty::{ty_display, Primitive, Ty};
use crate::{MethodReadSpelling, StringKeyReceiver, TypeError};

/// What the key of one index expression is held to.
enum IndexKey {
    /// An `Array<E>`: a position.
    Array,
    /// A `Record<K, V>` map, with `K` as declared (for the message) and its
    /// key domain (for the decision), read as the `Record` relation reads it.
    Map { declared: Ty, domain: KeyDomain },
}

impl Assigner<'_> {
    /// Compare the key of `object[index]` with `object`'s key type and report
    /// E0204 at the key when it is not one (G511, D79). Called for a read
    /// and for the target of a `mut`, once both parts are walked.
    pub(super) fn judge_index_key(&mut self, object: &Expr, index: &Expr) {
        let obj_ty = self.read_through_bound(self.tm.get(object.span()));
        let Some(domain) = self.index_key(&obj_ty) else {
            return;
        };
        let found = self.tm.get(index.span()).clone();
        if !ty_is_decidable(&found) || found.is_unknown() {
            return;
        }
        let found_canon = self.canonicalize_aliases(&found);
        // `also_number`: the key type `keyof` reads is `K | number`, which is
        // what the message names.
        let (expected, map, also_number) = match &domain {
            IndexKey::Array => {
                if self.names_array_member(&found_canon) || is_numeric_name_type(&found_canon) {
                    return;
                }
                (Ty::Prim(Primitive::Number), None, false)
            }
            IndexKey::Map { declared, domain } => {
                match domain {
                    // `keyof Record<string, V>` is `string | number`.
                    KeyDomain::String => {
                        if self.value_refusal(index, &found, &Ty::Prim(Primitive::Number)).is_none() {
                            return;
                        }
                    }
                    KeyDomain::Number | KeyDomain::Int => {
                        if is_numeric_name_type(&found_canon) {
                            return;
                        }
                    }
                    KeyDomain::Literals(_) => {}
                    // A refined key, a type parameter and a key the checker
                    // cannot read are not judged.
                    KeyDomain::Refined(_) | KeyDomain::Param(_) | KeyDomain::Undecided => return,
                }
                let also_number = matches!(domain, KeyDomain::String);
                (declared.clone(), Some(expr_source(object)), also_number)
            }
        };
        let Some(r) = self.value_refusal(index, &found, &expected) else {
            return;
        };
        let accepted = self.accepted_values(&expected);
        let mut expected_shown = ty_display(&self.named_params(&expected));
        if also_number {
            expected_shown.push_str(" | number");
        }
        self.errors.push(TypeError::IndexKeyMismatch {
            expected: expected_shown,
            found: r.found,
            accepted,
            map,
            non_whole: r.non_whole,
            span: index.span(),
        });
    }

    /// E0234 in its index spelling (G425, record 218): a string key that
    /// names a method, `xs["push"](4)`, `s["toUpperCase"]()` or
    /// `let f = xs["map"]`. Reported at the index expression, read or
    /// called, and the read is left untyped. `tsc` accepts every one. Since
    /// 0.1.200 emits a read as an element-access call, the called form runs
    /// as the method, so `xs["push"](4)` changed `xs` with no `mut` (D5);
    /// the one not called hands on a bare method that throws when it runs.
    ///
    /// The receivers are the built-in ones (an `Array<T>`, a `string`, a
    /// `number`, a `bigint`, a `bool`) and the stdlib state holders the checker models
    /// (`set.Set`, `store.Store`, `collections.Deque`). The key is judged by
    /// its type, so a name whose type is a string-literal union with a method
    /// among its members is the same read. A data property (`xs["length"]`),
    /// a numeric name (`v["0"]`) and a key of a `Record` map or a record
    /// name no method and are not this rule's. Returns whether it reported.
    pub(super) fn judge_indexed_method(&mut self, object: &Expr, index: &Expr, span: Span, obj_ty: &Ty) -> bool {
        let key = self.tm.get(index.span()).clone();
        if !ty_is_decidable(&key) || key.is_unknown() {
            return false;
        }
        let key = self.canonicalize_aliases(&key);
        let Some(values) = self.string_literal_union_values(&key) else {
            return false;
        };
        // Each method the key can name: its name, whether a call changes the
        // receiver, and the call's built-in row when it has one.
        let (builtin, elem, named): (Option<BuiltinReceiver>, Ty, Vec<IndexedMethod>) =
            match self.builtin_receiver_elem(obj_ty) {
                Some((receiver, elem)) => {
                    let named = values
                        .iter()
                        .filter_map(|v| receiver.method(v))
                        .map(|m| IndexedMethod { name: m.name, mutates: m.mutates, row: Some(m), holder: None })
                        .collect();
                    (Some(receiver), elem, named)
                }
                None => {
                    let named = values
                        .iter()
                        .filter_map(|v| match self.stdlib_member(object, v) {
                            Some(((module, ty, name, class), _)) if is_state_holder(module, ty) => Some(IndexedMethod {
                                name,
                                mutates: class == MemberClass::Mutating,
                                row: None,
                                holder: Some(ty),
                            }),
                            _ => None,
                        })
                        .collect();
                    (None, Ty::Unknown, named)
                }
            };
        let Some(first) = named.first() else {
            return false;
        };
        let called = self.call_callee == Some(span);
        let recv = expr_source(object);
        let args = match &self.index_callee_args {
            Some((at, args)) if *at == span && called => args.clone(),
            _ => "...".to_string(),
        };
        let single = named.len() == 1;
        // A method that changes its receiver is written back as a `mut`
        // statement only on a receiver E0240 accepts there, a place (a name,
        // a field, an index); anything else gets E0240's bind-first help, so
        // the help never writes a rewrite E0240 refuses (record 221).
        let stdlib = first.holder;
        let place = object.is_place();
        let rewrite = |m: &str, args: &str| -> String {
            match (first.mutates, place) {
                (true, true) => format!("Write `mut {recv}.{m}({args})`."),
                (true, false) => format!("{}.", capitalized(&bind_first(&recv, m, args, stdlib))),
                (false, _) => format!("Write `{recv}.{m}({args})`."),
            }
        };
        let (call, lambda, lead) = match first.row {
            // A non-mutating method read and not called: the help E0234's
            // dot spelling gives, which wraps the call in a lambda.
            Some(m) if single && !called && !first.mutates => {
                let (call, lambda) = self.method_call_help(object, m, &elem);
                (call, lambda, None)
            }
            _ if single => {
                let lead = rewrite(first.name, &args);
                (format!("{recv}.{}({args})", first.name), None, Some(lead))
            }
            _ => {
                let names = match named.as_slice() {
                    [a, b] => format!("`{}` or `{}`", a.name, b.name),
                    [a, b, ..] => format!("`{}`, `{}` or another method", a.name, b.name),
                    _ => format!("`{}`", first.name),
                };
                let one = match (first.mutates, place) {
                    (true, true) => format!("call the method by name with a dot, `mut {recv}.{}(...)`", first.name),
                    (true, false) => format!("{} for each method", bind_first(&recv, first.name, "...", stdlib)),
                    (false, _) => format!("call the method by name with a dot, `{recv}.{}(...)`", first.name),
                };
                let lead = format!(
                    "The key can name {names}, so no one call replaces it: {one}, and choose between the methods with a `match` on the key."
                );
                (format!("{recv}.{}(...)", first.name), None, Some(lead))
            }
        };
        // A type parameter is named as written, with the bound it is read
        // through beside it (record 221): `T` (an `Array<number>`), and
        // `Array<T>` for a parameter's array.
        let written = self.tm.get(object.span()).clone();
        let (type_name, bound) = match self.rigid_bound(&written) {
            Some(_) => (
                ty_display(&self.named_params(&written)),
                Some(ty_display(&self.named_params(obj_ty))),
            ),
            None => (ty_display(&self.named_params(obj_ty)), None),
        };
        self.errors.push(TypeError::UncalledBuiltinMethod {
            method: first.name.to_string(),
            type_name,
            bound,
            builtin,
            spelling: MethodReadSpelling::Index { called },
            mutates: first.mutates,
            lead,
            call,
            lambda,
            span,
        });
        true
    }

    /// G899, with G889's literal read: an index on a decided receiver,
    /// read or written, judged by the members the receiver has. The key is
    /// a written string literal, or typed as a string-literal union, or
    /// typed `string`; any other key, and an undecided one, is not judged.
    ///
    /// * A record or an interface, read as the dot form reads it: a key that
    ///   names a field has the field's type, and a union key the join of
    ///   its fields' types. A key that names no field is E0210 at the key,
    ///   naming the first such member. A `string` key is E0210: a record has
    ///   no string index. `tsc` refuses each (TS7053).
    /// * A `string`: `"length"` is a `number`, a method's name is G425's,
    ///   and a numeric name (`"0"`) is a position. Any other name is E0210
    ///   as the dot form gives it, and a `string` key is E0210 (TS7015).
    /// * A tagged union, and the prelude `Option` and `Result`: any key is
    ///   E0210, since a union has no members (G731). A name `Result`
    ///   declares (`map`) is not judged here.
    ///
    /// An `Array<E>` and a `Record<K, V>` map keep G511's key rule, with
    /// `"length"` on an array typed as a `number`. A field declared `f?:` is
    /// not typed on a read, since the read may be absent (D102).
    pub(super) fn judge_index_access(
        &mut self,
        object: &Expr,
        index: &Expr,
        obj_ty: &Ty,
        write: bool,
        span: Span,
    ) -> IndexAccess {
        // G899's open half: a receiver that may be null is refused as the
        // dot read over it is (D102, E0235), whatever the key; `tsc` gives
        // TS18047.
        if self.nullable_inner(obj_ty).is_some() {
            self.errors.push(TypeError::NullableRead {
                kind: crate::NullableReadKind::Index,
                field: format!("{}[{}]", expr_source(object), expr_source(index)),
                type_name: ty_display(obj_ty),
                span,
            });
            return IndexAccess::Refused;
        }
        let Some(key) = self.index_access_key(index) else {
            return IndexAccess::NotJudged;
        };
        let key_span = index.span();
        if self.resolves_to_map(obj_ty) {
            return IndexAccess::NotJudged;
        }
        if self.tagged_receiver(object, obj_ty).is_some() || self.union_receiver(obj_ty).is_some() {
            let tagged = self.tagged_receiver(object, obj_ty).is_some();
            let names = match key {
                AccessKey::Names(names) => names,
                AccessKey::Number => return IndexAccess::NotJudged,
                AccessKey::Text => {
                    self.errors.push(TypeError::StringKeyIndex {
                        type_name: ty_display(obj_ty),
                        receiver: StringKeyReceiver::Union,
                        span: key_span,
                    });
                    return IndexAccess::Refused;
                }
            };
            for name in &names {
                let field: glyph_ast::Ident = std::sync::Arc::from(name.as_str());
                let refused = match tagged {
                    true => self.refuse_member_on_tagged(object, obj_ty, &field, key_span),
                    false => self.refuse_member_on_union(object, obj_ty, &field, key_span),
                };
                if refused {
                    return IndexAccess::Refused;
                }
            }
            // G899's open half: a `Result`'s member named by the key, called,
            // has the type the dot call gives it (G810), so `o["map"](f)`
            // agrees with `o.map(f)`.
            if let [name] = names.as_slice() {
                let field: glyph_ast::Ident = std::sync::Arc::from(name.as_str());
                if let Some(ty) = self.result_method_ty(obj_ty, &field, span).filter(|_| !write) {
                    return IndexAccess::Typed { ty, absent: None };
                }
            }
            return IndexAccess::NotJudged;
        }
        if let Some(shape) = self.record_shape_of(obj_ty) {
            let names = match key {
                AccessKey::Names(names) => names,
                AccessKey::Text | AccessKey::Number => {
                    let receiver = match key {
                        AccessKey::Number => StringKeyReceiver::RecordByNumber,
                        _ => StringKeyReceiver::Record,
                    };
                    self.errors.push(TypeError::StringKeyIndex {
                        type_name: crate::ty::field_owner_display(obj_ty),
                        receiver,
                        span: key_span,
                    });
                    return IndexAccess::Refused;
                }
            };
            if let Some(missing) = names.iter().find(|n| !shape.fields.iter().any(|f| f.name.as_ref() == n.as_str())) {
                let record = self.field_owner_decl(&shape.owner);
                self.errors.push(TypeError::UnknownField {
                    field: missing.clone(),
                    type_name: crate::ty::field_owner_display(obj_ty),
                    second_name_for: self.second_name_target(obj_ty, &shape.owner),
                    fields: shape.fields.iter().map(|f| f.name.to_string()).collect(),
                    record,
                    builtin: None,
                    tagged: None,
                    param: None,
                    // A union key is a type, so a near miss names nothing
                    // the program can retype at the key.
                    suggestion: matches!(index, Expr::String { .. })
                        .then(|| super::nearest_name(missing, shape.fields.iter().map(|f| f.name.as_ref())))
                        .flatten(),
                    literal: None,
                    span: key_span,
                });
                return IndexAccess::Refused;
            }
            // A field declared `f?:` is read as the dot form reads it (D102):
            // the field's type, and a read that may be absent.
            let mut joined: Option<Ty> = None;
            let mut absent: Option<(String, Ty)> = None;
            for name in &names {
                let Some(f) = shape.fields.iter().find(|f| f.name.as_ref() == name.as_str()) else {
                    return IndexAccess::NotJudged;
                };
                if !ty_is_decidable(&f.ty) || f.ty.is_unknown() {
                    return IndexAccess::NotJudged;
                }
                if f.optional && absent.is_none() {
                    absent = Some((name.clone(), f.ty.clone()));
                }
                joined = Some(match joined {
                    None => f.ty.clone(),
                    Some(prev) => super::join_ty(&prev, &f.ty),
                });
            }
            return match joined {
                Some(ty) if !ty.is_unknown() => IndexAccess::Typed { ty, absent },
                _ => IndexAccess::NotJudged,
            };
        }
        match self.builtin_receiver_elem(obj_ty) {
            Some((BuiltinReceiver::Array, _)) => match key {
                // G511 judges every other key on an array.
                AccessKey::Names(names) if names.iter().all(|n| n == "length") => IndexAccess::Typed {
                    ty: Ty::Prim(Primitive::Number),
                    absent: None,
                },
                _ => IndexAccess::NotJudged,
            },
            Some((BuiltinReceiver::String, _)) => {
                let names = match key {
                    AccessKey::Names(names) => names,
                    // A position.
                    AccessKey::Number => return IndexAccess::NotJudged,
                    AccessKey::Text => {
                        self.errors.push(TypeError::StringKeyIndex {
                            type_name: ty_display(obj_ty),
                            receiver: StringKeyReceiver::Text,
                            span: key_span,
                        });
                        return IndexAccess::Refused;
                    }
                };
                let receiver = BuiltinReceiver::String;
                if let Some(missing) = names.iter().find(|n| !receiver.has(n) && !is_numeric_name(n)) {
                    let members = receiver.members().iter().copied();
                    self.errors.push(TypeError::UnknownField {
                        field: missing.clone(),
                        type_name: ty_display(obj_ty),
                        second_name_for: None,
                        fields: members.clone().map(str::to_string).collect(),
                        record: None,
                        builtin: Some(receiver),
                        tagged: None,
                        param: None,
                        suggestion: matches!(index, Expr::String { .. })
                            .then(|| super::nearest_name(missing, members))
                            .flatten(),
                        literal: None,
                        span: key_span,
                    });
                    return IndexAccess::Refused;
                }
                match !write && names.iter().all(|n| n == "length") {
                    true => IndexAccess::Typed {
                        ty: Ty::Prim(Primitive::Number),
                        absent: None,
                    },
                    false => IndexAccess::NotJudged,
                }
            }
            _ => IndexAccess::NotJudged,
        }
    }

    /// The places `r[k] = v` writes on a record or an interface (G899): the
    /// type of each field the key can name, with the field's name. A key
    /// that names one field writes that field; a union key of several
    /// writes whichever one it holds, so the value must fit every one of
    /// them, as `tsc` requires. `None` for every other receiver and key, and
    /// where a field the key names is missing or undecided.
    pub(super) fn index_field_places(&self, object: &Expr, index: &Expr, obj_ty: &Ty) -> Option<Vec<(Ty, String)>> {
        let AccessKey::Names(names) = self.index_access_key(index)? else {
            return None;
        };
        if self.nullable_inner(obj_ty).is_some()
            || self.resolves_to_map(obj_ty)
            || self.tagged_receiver(object, obj_ty).is_some()
            || self.union_receiver(obj_ty).is_some()
        {
            return None;
        }
        let shape = self.record_shape_of(obj_ty)?;
        names
            .iter()
            .map(|name| {
                let field = shape.fields.iter().find(|f| f.name.as_ref() == name.as_str())?;
                (ty_is_decidable(&field.ty) && !field.ty.is_unknown()).then(|| (field.ty.clone(), name.clone()))
            })
            .collect()
    }

    /// The key of an index as G899 reads it: the names a written string
    /// literal or a string-literal union key can be, a `string` key, or a
    /// `number` key (an `int` among them). `None` for any other key and for
    /// one whose type is not decided.
    fn index_access_key(&self, index: &Expr) -> Option<AccessKey> {
        if let Expr::String { value, .. } = index {
            return Some(AccessKey::Names(vec![value.clone()]));
        }
        let found = self.tm.get(index.span()).clone();
        if !ty_is_decidable(&found) || found.is_unknown() {
            return None;
        }
        let found = self.canonicalize_aliases(&found);
        if let Some(values) = self.string_literal_union_values(&found) {
            return (!values.is_empty()).then_some(AccessKey::Names(values));
        }
        match found {
            Ty::Prim(Primitive::String) => Some(AccessKey::Text),
            Ty::Prim(Primitive::Number | Primitive::Int) => Some(AccessKey::Number),
            _ => None,
        }
    }

    /// The key domain of a container type: an array, or a `Record` map whose
    /// key type is one this rule decides. `None` for anything else.
    fn index_key(&self, ty: &Ty) -> Option<IndexKey> {
        match self.builtin_receiver_elem(ty) {
            Some((BuiltinReceiver::Array, _)) => return Some(IndexKey::Array),
            Some(_) => return None,
            None => {}
        }
        let declared = map_key(&self.expand_transparent(ty))?.clone();
        let domain = self.key_domain(&declared);
        Some(IndexKey::Map { declared, domain })
    }

    /// Whether `ty` is a string literal (or a union of them) each of which
    /// names a member of an array, as `"length"` does.
    fn names_array_member(&self, ty: &Ty) -> bool {
        match self.string_literal_union_values(ty) {
            Some(values) => !values.is_empty() && values.iter().all(|v| BuiltinReceiver::Array.has(v)),
            None => false,
        }
    }
}

/// What G899 decided about one index (`judge_index_access`).
pub(super) enum IndexAccess {
    /// Not this rule's receiver or key: the index is typed as before.
    NotJudged,
    /// Refused, with the error written: the read is left untyped.
    Refused,
    /// The key names a member: the read has this type, and a write is held
    /// to it. `absent` is the first field declared `f?:` the key can name,
    /// with its declared type: the read may be absent (D102).
    Typed { ty: Ty, absent: Option<(String, Ty)> },
}

/// The key of an index as G899 reads it.
enum AccessKey {
    /// A written literal, or a key typed as a string-literal union: every
    /// name it can be.
    Names(Vec<String>),
    /// A key typed `string`.
    Text,
    /// A key typed `number` or `int` (G899's open half).
    Number,
}

/// A method an index key names (G425).
struct IndexedMethod {
    name: &'static str,
    mutates: bool,
    /// The built-in method's row; `None` for a stdlib state holder's member.
    row: Option<&'static BuiltinMethod>,
    /// The state holder's type name (`"Set"`), for E0240's bind-first help.
    holder: Option<&'static str>,
}

/// `s` with its first letter in upper case, for a help sentence that
/// starts with another help's clause.
fn capitalized(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The stdlib state holders whose members an index key can name (record
/// 218): the three types whose writes E0240 holds to `mut`.
fn is_state_holder(module: &str, ty: &str) -> bool {
    matches!((module, ty), ("set", "Set") | ("store", "Store") | ("collections", "Deque"))
}

/// `K` of a `Record<K, V>` written directly, with no alias to see through.
fn map_key(ty: &Ty) -> Option<&Ty> {
    match ty {
        Ty::App { base, args }
            if args.len() == 2
                && matches!(base.as_ref(), Ty::Named { path, .. }
                    if path.last().map(|s| s.as_ref()) == Some("Record")) =>
        {
            args.first()
        }
        _ => None,
    }
}

/// Whether `ty` is a string-literal type whose every member is a numeric
/// name.
fn is_numeric_name_type(ty: &Ty) -> bool {
    match ty {
        Ty::StringLiteralUnion(values) => !values.is_empty() && values.iter().all(|v| is_numeric_name(v)),
        _ => false,
    }
}

/// TypeScript's numeric-literal-name test: `String(Number(s)) === s`. `tsc`
/// treats a property name that passes it as the numeric property, so `"0"`,
/// `"1.5"`, `"-1"`, `"1e+21"`, `"NaN"` and `"Infinity"` pass, and `"01"`,
/// `"1e3"`, `"1.0"`, `"+1"`, `"-0"` and `"1e21"` do not.
pub(super) fn is_numeric_name(s: &str) -> bool {
    if matches!(s, "NaN" | "Infinity" | "-Infinity") {
        return true;
    }
    // Every other canonical spelling is built from these characters, and
    // over them Rust's parse and JavaScript's `ToNumber` agree: both round
    // the decimal value to the nearest double.
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'e')) {
        return false;
    }
    match s.parse::<f64>() {
        Ok(n) if n.is_finite() => js_number_to_string(n) == s,
        _ => false,
    }
}

/// JavaScript's `Number::toString(n)` for a finite `n` (ECMA-262
/// Number::toString, radix 10). Rust's `Display` lays the same digits out
/// differently (`1e21` prints as `1000000000000000000000`), so the layout
/// is rebuilt here from the shortest round-trip digits.
fn js_number_to_string(n: f64) -> String {
    if n == 0.0 {
        return "0".to_string();
    }
    if n < 0.0 {
        return format!("-{}", js_number_to_string(-n));
    }
    // `{:e}` gives the shortest digits that round-trip, as `d.ddde<exp>`.
    let sci = format!("{n:e}");
    let (mantissa, exp) = sci.split_once('e').expect("`{:e}` always writes an exponent");
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let exp: i64 = exp.parse().expect("`{:e}` writes an integer exponent");
    let k = digits.len() as i64;
    let point = exp + 1;
    if k <= point && point <= 21 {
        format!("{digits}{}", "0".repeat((point - k) as usize))
    } else if 0 < point && point <= 21 {
        let (int, frac) = digits.split_at(point as usize);
        format!("{int}.{frac}")
    } else if -6 < point && point <= 0 {
        format!("0.{}{digits}", "0".repeat((-point) as usize))
    } else {
        let sign = if point - 1 < 0 { '-' } else { '+' };
        let e = (point - 1).abs();
        match digits.split_at(1) {
            (first, "") => format!("{first}e{sign}{e}"),
            (first, rest) => format!("{first}.{rest}e{sign}{e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{is_numeric_name, js_number_to_string};

    /// Every key record 210 ran through `tsc` 6.0.3 as `v[s] = x` on a
    /// `string[]`, with `tsc`'s verdict: accepted, or refused with TS7015.
    /// A new row goes in only after `tsc` has been run on it.
    #[test]
    fn numeric_names_match_tsc() {
        let table: &[(&str, bool)] = &[
            ("0", true),
            ("-1", true),
            ("1.5", true),
            ("0.1", true),
            ("Infinity", true),
            ("NaN", true),
            ("-Infinity", true),
            ("1e+21", true),
            ("01", false),
            ("1e3", false),
            ("1.0", false),
            ("+1", false),
            ("-0", false),
            ("1.", false),
            ("1e21", false),
        ];
        for (s, tsc_accepts) in table {
            assert_eq!(is_numeric_name(s), *tsc_accepts, "{s:?}");
        }
    }

    #[test]
    fn number_to_string_follows_javascript() {
        for (n, js) in [
            (0.0, "0"),
            (-0.0, "0"),
            (1.0, "1"),
            (1.5, "1.5"),
            (-1.0, "-1"),
            (100.0, "100"),
            (1e20, "100000000000000000000"),
            (1e21, "1e+21"),
            (1.5e21, "1.5e+21"),
            (123.456, "123.456"),
            (0.000001, "0.000001"),
            (0.0000001, "1e-7"),
            (1.25e-7, "1.25e-7"),
            (f64::MAX, "1.7976931348623157e+308"),
            (5e-324, "5e-324"),
        ] {
            assert_eq!(js_number_to_string(n), js, "{n:?}");
        }
    }
}
