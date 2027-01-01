//! Glyph emit — AST-to-TypeScript visitor (Phase 1 week 4).
//!
//! A dumb visitor, no IR, per the Q5 hybrid resolution. Emitted TS may be
//! ugly; humans read Glyph, agents read Glyph, and `tsc --strict` reads the
//! output. Every top-level declaration is `export`ed so the three D15 import
//! forms round-trip.
//!
//! ## This slice (first emission day)
//!
//! Implemented: modules + imports (D15), `fn` declarations (generics, params,
//! return types, async), `const`, simple `type` aliases, blocks and the
//! statement forms (`let`, `mut`, `return`, `for`, `loop`, `break`,
//! `continue`), the expression forms (literals, D22 template literals, ident,
//! binary/unary, call with type args, member/index, `await`, array/object
//! literals with spread, lambdas), and type annotations (primitives, generic
//! applications, function and record types).
//!
//! Tagged unions lower to a TS discriminated union on a `tag` field plus a
//! constructor per variant (a `const` for a no-payload variant, a function for
//! a payload variant; record payloads spread their fields). A generic union
//! carries its type parameters on the alias; each constructor is generic over
//! only the parameters its own payload mentions, and the rest are widened to
//! `never` in its return type (so `Left({ a: A })` of `Either<A, B>` emits
//! `Left<A>(...): Either<A, never>`, and a no-payload variant becomes a `const`
//! of `Either<never, never>`) — every constructor then fits every
//! instantiation. A
//! non-generic record type additionally emits a Q8 runtime descriptor — an
//! `export const X = { is(v): v is X { ... }, parse(v) { ... } }` whose `is`
//! predicate shallowly validates each field (primitives by `typeof`, others by
//! presence) so `is TypeName` checks hold at runtime, and whose `parse` reuses
//! that guard to validate an `unknown` into a `Result` (the inline `Ok`/`Err`
//! shape, so the descriptor needs no `std/result` import).
//!
//! A `match` over a tagged union lowers to a `switch` on the `tag`
//! discriminant, with constructor-pattern arms (`Ok(x)`, `NetworkError({ url })`)
//! binding the payload and `_`/`else` becoming `default`. A `match` over a
//! primitive with literal arms (`match n { 0 => .., else => .. }`) switches on
//! the scrutinee value directly. In statement position (`return match`, or a
//! bare `match` statement) the switch is emitted directly so `return` keeps its
//! function semantics; in value position (`let x = match`, nested) it is
//! wrapped in an immediately-invoked arrow.
//!
//! The `?` operator unwraps a `Result`: it binds the operand to a temporary,
//! returns it on `Err`, and reads the `Ok` payload. A `?` nested inside a
//! larger expression — mid-chain (`await x?.foo()`), an argument (`f(x?)`), a
//! template — is hoisted out to a preceding statement first (`hoist_tries`),
//! and the `?` node is replaced by a read of the temporary's `Ok` payload; a
//! whole-value `?` goes through the same path. What the expression would have
//! done before the `?` moves in front with it, held in temporaries, so effects
//! keep their source order. Held copies of `?` operands may annotate lambda
//! parameters as `any`; the in-place dead-branch copy carries the checked
//! types (`settle_in_place`). Glyph async is colorless, so
//! `await` on a method chain is placed on the head async call of the receiver
//! spine (`(await load(p)).map_err(f)`), not the whole chain.
//!
//! A block-body match arm (`Variant => { stmts }`) emits its statements into
//! the case; it is supported in statement position (where a block `return`
//! returns from the function) but rejected in value position (an IIFE arrow
//! would capture the return).
//!
//! A type-guard `match` (`is TypeName` arms) lowers to an `if`/`else if` chain:
//! `is string` → `typeof __m === "string"`, `is User` → `User.is(__m)` (the Q8
//! record descriptor), `is Record<...>`/`is Array<...>` → an object /
//! `Array.isArray` check with every value or element checked by its type's
//! check; a missing `else` throws.
//!
//! An array `match` (`[]`, `["add", ...rest]`, `[a, b]`) also lowers to an
//! `if`/`else if` chain: each arm is a length check (`=== n`, or `>= n` with a
//! `...rest`) joined with an equality check per literal element; identifier
//! elements bind by index and a `...rest` binds `slice(n)`. Source order is
//! match order; a missing `_`/`else` throws (the typechecker proves array
//! exhaustiveness, so the throw is unreachable for a well-typed match).
//!
//! A non-`void` function, lambda, or block implicitly returns its tail
//! expression (Glyph block value, like Rust): a bare tail expression becomes
//! `return expr`, a tail `match` returns each arm's value, a tail `E?` returns
//! its `Ok` payload. A `void`/unannotated function runs its tail for effect.
//!
//! A nested constructor pattern (`Err(NetworkError({ s }))`) is rewritten so
//! each outer variant with nested arms dispatches its payload through an inner
//! `match` (the `Err(..)` arms collapse to one `case "Err"` with an inner
//! switch); deeper nesting recurses through the same rewrite.
//!
//! A `component` (D19) emits as a React function component; JSX (D6) lowers
//! as TypeScript's `react-jsx` transform lowers it (D86): `__glyph_el(tag,
//! { ...props, children }, key)`, or `__glyph_els` for two or more written
//! children, typed wrappers over `react/jsx-runtime`. The directives lower
//! structurally: `<if>`/`<else>` → a ternary, `<for x in={xs}>` → `xs.map`,
//! `<match value={v}>` with `<case P>` children → the expression-position
//! `match` lowering, one arm per case with the case's pattern.
//!
//! Deferred, surfaced as `EmitError::Unsupported` rather than emitting invalid
//! TS: value-position block arms, object match patterns and nested
//! non-constructor patterns inside a constructor or array arm, and `is` checks
//! on union/generic/imported types.
//!
//! ## Reserved-word identifiers (handled upstream)
//!
//! Glyph's lexer permits TS reserved words (`class`, `default`, `new`, `eval`,
//! ...) as soft-keyword identifiers, and this emitter copies a binding /
//! parameter / import name (a tagged-union variant's constructor name, and a
//! record type's descriptor `const` name) verbatim, so such a name would reach
//! `tsc` in a binding position where it is illegal. (Object keys, record
//! fields, and member access are safe — only binding positions break.)
//! The resolver now rejects these at the source with `E0109`
//! (`glyph-resolver`'s `reserved` module, checked in `collect`'s `intern_vis`
//! and `resolve`'s `bind_local`), so no reserved word reaches emit — the
//! "stricter-than-TS" fix, not emit-time mangling (which would break
//! import-name matching across modules).
//!
//! One more gap in the same family, fixed once type context is threaded into
//! the emitter (or by a resolver rule):
//! - The lowering synthesizes `__`-prefixed temporaries (`__mN` for match
//!   scrutinees, `__rN` for `?` operands); a user identifier with one of those
//!   exact names would collide. A resolver rule reserving the `__` prefix is
//!   the proper fix.

#![forbid(unsafe_code)]

use glyph_ast::{
    visit, ArrayElem, BinOp, Block, ComponentDecl, Decl, Expr, FnTypeParam, GenericParam, Ident,
    ImportDecl, ImportKind, JsxAttr, JsxChild, JsxElement, JsxKind, LambdaParam, LetBinding, LiteralPattern,
    MatchArm,
    MatchArmBody,
    Module, MutKind, ObjectField, Param, Pattern, PostfixOp, RecordTypeField, Span, Stmt,
    TemplatePart, TypeExpr, UnaryOp, UnionVariant,
};
use glyph_resolver::{Prelude, PreludeKind, ResolvedModule, ResolvedRef, SymbolKind};

mod shadow;
use glyph_typechecker::pending::{await_wraps_whole_chain, spine_has_call};
use glyph_typechecker::ty::SymbolRef;
use glyph_typechecker::{
    alias_target, direct_type_decl, prelude_app, resolve_alias_chain, split_type_app,
    imported_string_literal_union_values, DeclTyResolver, IdentPattern, ImportedTypeDecl,
    Lowerer, PairShape, Primitive, Ty, TypeMap,
};
use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeSet;
use indexmap::{IndexMap, IndexSet};
use std::rc::Rc;
use std::sync::Arc;

/// Why a type has no runtime check, so E0304 names the fact it rests on.
/// The refusal is one rule (a boundary that reports success must have
/// checked what it claims); the reasons a type cannot be checked are
/// several, and a note that named one of them for all of them sent a reader
/// looking for a type parameter in a program that had none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoCheckCause {
    /// A type the compiler cannot see into: a type parameter, erased at run
    /// time, or an `extern_ts` or package type, which is TypeScript's.
    Opaque,
    /// An interface: it emits as a TypeScript `interface`, with no value
    /// behind it to check a document with.
    Interface,
    /// The prelude `Result`: nothing checks a value against its layout.
    Result,
    /// A generic tagged union: only a generic record carries a descriptor.
    GenericUnion,
    /// A name in the body of an alias another module exports, which the
    /// check would have to read somewhere other than that module's own
    /// exports. Boxed so an `EmitError` carrying it stays small.
    SiblingAlias(Box<SiblingAliasName>),
    /// A field of an applied generic record, judged in the module that
    /// declares the generic, with its type parameters checked by the
    /// arguments. The generic's descriptor would test that field for
    /// presence only. Boxed like [`NoCheckCause::SiblingAlias`].
    GenericField(Box<GenericFieldName>),
    /// A `Record<K, V>` whose key type `K` has no runtime check, so the
    /// check every key gets has nothing to run (G367). Boxed like
    /// [`NoCheckCause::SiblingAlias`].
    RecordKey(Box<RecordKeyName>),
    /// A field of a generic record is a `Record` keyed by one of the
    /// generic's type parameters, applied to an argument other than
    /// `string`. The descriptor checks that argument with the checker passed
    /// for it, which tests one key and cannot list a string-literal union's
    /// members, so it cannot check that every member is present (G367;
    /// lifting it is G374). Only ever the cause inside a
    /// [`NoCheckCause::GenericField`], which names the field.
    KeyParam,
}

/// The `Record` [`NoCheckCause::RecordKey`] is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordKeyName {
    /// The `Record` application, as written (`Record<H, int>`).
    pub record: String,
    /// Its key type, as written.
    pub key: String,
}

/// The field [`NoCheckCause::GenericField`] is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenericFieldName {
    /// The alias of another module whose body applies the generic, when
    /// that is where the application was reached; `None` for one written
    /// in this module or reached through a record's field.
    pub alias: Option<String>,
    /// The generic record whose field it is, and the module that declares it.
    pub generic: String,
    pub module: String,
    /// The field, and its type as the declaring module spells it.
    pub field: String,
    pub field_ty: String,
    /// Why the field's type has no check.
    pub cause: NoCheckCause,
    /// The variant whose payload holds the field, when the path to it ends
    /// in a tagged union's payload (G348).
    pub variant: Option<String>,
}

/// The name [`NoCheckCause::SiblingAlias`] is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiblingAliasName {
    /// The alias whose body holds the name.
    pub alias: String,
    /// The module that declares the alias.
    pub module: String,
    /// The name as the body spells it (`User`, `u.User`).
    pub name: String,
    pub reach: SiblingReach,
}

/// What the name in a sibling alias's body is, in the sibling's own scope,
/// when no check reaches it from there. A name the sibling imports from
/// another project module is followed into that module (G326), so it is
/// not one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiblingReach {
    /// The sibling imports it from outside the project: a `std/*` module or
    /// a package, whose types have no runtime check.
    Outside,
    /// The sibling declares it without `pub`.
    Private,
}

impl NoCheckCause {
    /// For a sibling alias: what its body names, and why no check reaches
    /// it, as two halves of one sentence.
    fn sibling_clause(&self) -> Option<(String, &'static str)> {
        let NoCheckCause::SiblingAlias(sibling) = self else {
            return None;
        };
        let SiblingAliasName { alias, module, name, reach } = sibling.as_ref();
        Some(match reach {
            SiblingReach::Outside => (
                format!("`{alias}`'s body names `{name}`, which `{module}` imports from outside the project"),
                "has no runtime check for a `std` or package type",
            ),
            SiblingReach::Private => (
                format!("`{alias}`'s body names `{name}`, which `{module}` declares without `pub`"),
                "reads a sibling alias only through the types its module exports",
            ),
        })
    }
}

impl NoCheckCause {
    /// For a `Record` whose key type has no check, what to say about it after
    /// a type spelled `ty` that is that `Record` or holds it: `whose key type
    /// `K` has no runtime check` for the `Record` itself, and `and its part
    /// `Record<K, V>` has key type `K`, which has no runtime check` for a
    /// type holding one (G367).
    fn record_key_tail(&self, ty: &str) -> Option<String> {
        let NoCheckCause::RecordKey(r) = self else {
            return None;
        };
        let RecordKeyName { record, key } = r.as_ref();
        Some(if record == ty {
            format!("whose key type `{key}` has no runtime check")
        } else {
            format!("and its part `{record}` has key type `{key}`, which has no runtime check")
        })
    }

    /// [`Self::record_key_tail`] as the whole reason after `cannot validate
    /// `ty`:`.
    fn record_key_reason(&self, ty: &str) -> Option<String> {
        let NoCheckCause::RecordKey(r) = self else {
            return None;
        };
        let RecordKeyName { record, key } = r.as_ref();
        Some(if record == ty {
            format!("its key type `{key}` has no runtime check")
        } else {
            format!("its part `{record}` has key type `{key}`, which has no runtime check")
        })
    }

    /// For a generic's field: the clause naming the alias, the generic, the
    /// field and why the field has no check.
    fn generic_field_clause(&self) -> Option<String> {
        let NoCheckCause::GenericField(g) = self else {
            return None;
        };
        let GenericFieldName { alias, generic, module: _, field, field_ty, cause, variant } = g.as_ref();
        let field = format!("`{field}`{}", of_variant(variant.as_deref()));
        let why = match cause {
            NoCheckCause::Interface => "which is an interface and has no descriptor".to_string(),
            NoCheckCause::Result => "which is a `Result` and has no runtime check".to_string(),
            NoCheckCause::GenericUnion => "which is a generic union and has no descriptor".to_string(),
            NoCheckCause::SiblingAlias(s) => match s.reach {
                SiblingReach::Private => format!(
                    "and `{}` is declared in `{}` without `pub`, where nothing outside `{}` can check it",
                    s.name, s.module, s.module
                ),
                SiblingReach::Outside => {
                    format!("and `{}` is a `std` or package type, which has no runtime check", s.name)
                }
            },
            NoCheckCause::RecordKey(_) => cause
                .record_key_tail(field_ty)
                .unwrap_or_else(|| "which has no runtime check".to_string()),
            NoCheckCause::KeyParam => {
                "and a key type given by a type parameter is not checked at run time".to_string()
            }
            NoCheckCause::Opaque | NoCheckCause::GenericField(_) => {
                "which has no runtime check".to_string()
            }
        };
        Some(match alias {
            Some(alias) => format!(
                "`{alias}`'s body applies `{generic}`, whose field {field} has type `{field_ty}`, {why}"
            ),
            None => format!("`{generic}`'s field {field} has type `{field_ty}`, {why}"),
        })
    }
}

/// The E0304 message for `json.parse<T>`.
fn json_parse_message(type_name: &str, cause: &NoCheckCause) -> String {
    if let Some(clause) = cause.generic_field_clause() {
        return format!("cannot validate `{type_name}`: {clause}");
    }
    if let Some(reason) = cause.record_key_reason(type_name) {
        return format!("cannot validate `{type_name}`: {reason}");
    }
    match cause.sibling_clause() {
        Some((names, limit)) => {
            format!("cannot validate `{type_name}`: {names}; `json.parse` {limit}")
        }
        None => format!(
            "cannot validate `{type_name}`: `json.parse<{type_name}>` has no runtime check to run for it"
        ),
    }
}

/// The E0304 message for a generic descriptor call whose type argument has
/// no check. An argument that applies a generic with a field of its own
/// that has none names that field, as `json.parse<T>` of the argument does.
fn type_argument_message(type_name: &str, arg: &str, cause: &NoCheckCause) -> String {
    // The key of the `Record` itself (`is Record<H, int>`), or of one the
    // argument holds.
    if let NoCheckCause::RecordKey(r) = cause {
        let RecordKeyName { record, key } = r.as_ref();
        return if record == type_name {
            format!("cannot validate `{type_name}`: its key type `{key}` has no runtime check")
        } else if record == arg {
            format!("cannot validate `{type_name}`: its type argument `{arg}` has key type `{key}`, which has no runtime check")
        } else {
            format!("cannot validate `{type_name}`: its type argument `{arg}` holds `{record}`, whose key type `{key}` has no runtime check")
        };
    }
    match cause.generic_field_clause() {
        Some(clause) => format!(
            "cannot validate `{type_name}`: its type argument `{arg}` has no runtime check: {clause}"
        ),
        None => format!("cannot validate `{type_name}`: its type argument `{arg}` has no runtime check"),
    }
}

/// The E0304 message for `parse`/`is`/`schema` on a record, or
/// `json.parse<T>` of one, with a field that has no check.
fn descriptor_use_message(
    type_name: &str,
    field: &str,
    variant: Option<&str>,
    field_ty: &str,
    cause: &NoCheckCause,
) -> String {
    let field = format!("`{field}`{}", of_variant(variant));
    if let Some(clause) = cause.generic_field_clause() {
        return format!(
            "cannot validate `{type_name}`: field {field} has type `{field_ty}`, and {clause}"
        );
    }
    if let Some(tail) = cause.record_key_tail(field_ty) {
        return format!("cannot validate `{type_name}`: field {field} has type `{field_ty}`, {tail}");
    }
    match cause.sibling_clause() {
        Some((names, limit)) => format!(
            "cannot validate `{type_name}`: field {field} has type `{field_ty}`, and {names}; a descriptor {limit}"
        ),
        None => format!(
            "cannot validate `{type_name}`: field {field} has type `{field_ty}`, which has no runtime check"
        ),
    }
}

/// The E0304 message for an `is` pattern naming a type parameter, bare or
/// as a part of the pattern's type (G362).
fn type_parameter_message(container: Option<&str>, param: &str, owner: &str) -> String {
    glyph_typechecker::type_parameter_pattern_message(container, param, owner)
}

/// Whether `ty` applies a generic named through a namespace (`w.Box<int>`).
fn is_namespaced_generic(ty: &TypeExpr) -> bool {
    matches!(ty, TypeExpr::Generic { base, .. }
        if matches!(base.as_ref(), TypeExpr::Path { segments, .. } if segments.len() > 1))
}

/// The words naming the variant a field is in, for a field of a tagged
/// union's payload, or nothing for a record's.
fn of_variant(variant: Option<&str>) -> String {
    variant.map_or_else(String::new, |v| format!(" of variant `{v}`"))
}

/// The fields a descriptor's `is` checks, with the variant each is in: a
/// record's own fields, or each variant's payload of a tagged union, whose
/// record payload is spread onto the value (its fields by name) and whose
/// other payload is stored under `value` (D49, see [`TAG`]). A variant
/// with no payload has nothing to check past its tag. Any other body
/// answers no fields.
fn walked_fields(body: &TypeExpr) -> Vec<(Option<&str>, &str, &TypeExpr)> {
    match body {
        TypeExpr::Record { fields, .. } => {
            fields.iter().map(|f| (None, f.name.as_ref(), &f.ty)).collect()
        }
        TypeExpr::Union { variants, .. } => variants
            .iter()
            .flat_map(|v| {
                let variant = Some(v.name.as_ref());
                match &v.payload {
                    Some(TypeExpr::Record { fields, .. }) => {
                        fields.iter().map(|f| (variant, f.name.as_ref(), &f.ty)).collect()
                    }
                    Some(ty) => vec![(variant, PAYLOAD, ty)],
                    None => Vec::new(),
                }
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The first field a record's walk finds with no runtime check, as a dotted
/// path through the records its check calls ([`Emitter::first_unverifiable_in`]).
struct Unchecked {
    path: String,
    field_ty: String,
    cause: NoCheckCause,
    variant: Option<String>,
}

// The E0304 notes, one sentence per cause, after a lead naming the claim
// being refused. Macros rather than consts so `concat!` can join them into
// the `&'static str` a note is.
macro_rules! json_parse_note_lead {
    () => {
        "`json.parse<T>` validates the document against `T` and returns `Ok` only when it matches, so `T` needs a runtime check. "
    };
}
macro_rules! descriptor_use_note_lead {
    () => {
        "`parse`/`is`/`schema` on a record, an `is` pattern naming one, and `json.parse<T>` of one, report every field checked, so each field's type needs a runtime check. "
    };
}
macro_rules! is_part_note_lead {
    () => {
        "An `is Array<X>` or `is Record<K, V>` pattern checks every element or value with `X`'s or `V`'s check, so the part type needs a runtime check. "
    };
}
macro_rules! interface_note {
    () => {
        "Here an interface has no descriptor: it emits as a TypeScript `interface`, with no value behind it to check a document with. A record with the same fields has one."
    };
}
macro_rules! result_note {
    () => {
        "Here `Result` has no runtime check: nothing checks a value against its `Ok`/`Err` layout. Parse the payload's type and build the `Result` from what comes back."
    };
}
macro_rules! generic_union_note {
    () => {
        "Here a generic union has no descriptor: only a generic record carries one. A union with no type parameters, or a record, can be checked."
    };
}
macro_rules! generic_field_note {
    () => {
        "Here a generic record is judged field by field in the module that declares it, with that module's own reading of its fields (a record it keeps private included), its type parameters checked by the type arguments, whether it is applied there or imported. Its descriptor would test a field whose own type has no runtime check for presence only, so the application is refused. Give the field a type with a check, or parse a type without it."
    };
}
macro_rules! record_key_note {
    () => {
        "Here a `Record<K, V>` checks every key against `K`, with the check a field of type `K` gets: a string-literal union's keys are exactly its members, every member present; a `where`-refined string's keys pass its predicate; an `int` or `number` key is the spelling of a number. A key type with no runtime check leaves nothing to test each key with. Key the map by `string`, or by a type with a check."
    };
}
macro_rules! key_param_note {
    () => {
        "Here a field of a generic record is a `Record` keyed by one of its type parameters. The descriptor checks a type argument with the checker passed for it, which tests one value and cannot list a string-literal union's members, so it cannot check that every member is present, as a `Record<K, V>` written out does. The generic applied to `string` there is checked; any other argument is refused. Write the `Record` out in a record of its own, or key it by `string`."
    };
}
macro_rules! sibling_alias_note {
    () => {
        "An alias imported from another module is read in the module that declares it: each name in its body is that module's, and a name it imports from another module of the project is followed there. A type that module keeps private cannot be reached from outside it, and a `std` or package type has no runtime check. Export the private type, or parse a type the project declares."
    };
}

/// What a refused D39 base resolved to (G377, record 120).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefinedBaseKind {
    /// A string-literal union of two or more members (D30).
    LiteralUnion,
    /// A single string literal, a one-member D30 union.
    SingleLiteral,
    /// A record type.
    Record,
    /// A D8 tagged union.
    TaggedUnion,
}

impl RefinedBaseKind {
    fn noun(self) -> &'static str {
        match self {
            RefinedBaseKind::LiteralUnion => "a string-literal union",
            RefinedBaseKind::SingleLiteral => "a single string literal",
            RefinedBaseKind::Record => "a record",
            RefinedBaseKind::TaggedUnion => "a tagged union",
        }
    }
}

/// The headline of a D39 base refusal: the declaration, its base as written
/// and what that base resolved to. An inline record or tagged union has no
/// name to quote, so it is called what it is.
fn refined_base_message(name: &str, base: Option<&str>, kind: RefinedBaseKind) -> String {
    let refines = match (base, kind) {
        (Some(b), k) => format!("`{b}`, {}", k.noun()),
        (None, RefinedBaseKind::Record) => "an inline record".to_string(),
        (None, _) => "an inline tagged union".to_string(),
    };
    let tail = match kind {
        RefinedBaseKind::Record => "; a check across a record's fields is a planned extension",
        _ => "",
    };
    format!(
        "`{name}` refines {refines}, and a `where` refines only `string`, `int`, `number`, `bool` and `bigint` (D39){tail}"
    )
}

/// The help of a D39 base refusal, computed from the declaration. For a
/// literal base it states the members the base resolves to, wherever they
/// are declared, and the predicate as written, and leaves the choice of
/// members to the author: no subset is computed and nothing is offered that
/// could be pasted as code (record 120).
fn refined_base_help(
    name: &str,
    base: Option<&str>,
    kind: RefinedBaseKind,
    members: &[String],
    predicate: &str,
) -> String {
    match kind {
        RefinedBaseKind::Record => {
            "Put the `where` on the field it constrains, as a refined primitive field type.".to_string()
        }
        RefinedBaseKind::TaggedUnion => {
            "Refine the payload's primitive type inside the variant, or validate after a `match`.".to_string()
        }
        RefinedBaseKind::LiteralUnion | RefinedBaseKind::SingleLiteral => {
            let set = members
                .iter()
                .map(|m| format!("\"{}\"", glyph_formatter::escape_string(m)))
                .collect::<Vec<_>>()
                .join(" | ");
            let base = base.unwrap_or(&set);
            let mut help = format!(
                "Declare `{name}` as the members of `{base}` it keeps, written as a union of their own. "
            );
            if base == set {
                help.push_str(&format!("`{name}` is meant to hold the ones that pass `{predicate}`."));
            } else {
                help.push_str(&format!(
                    "`{base}` is `{set}`, and `{name}` is meant to hold the ones that pass `{predicate}`. \
                     A union of some of `{base}`'s members stands wherever `{base}` is declared (D30 compares literal sets)."
                ));
            }
            help
        }
    }
}

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum EmitError {
    /// A construct whose emission lands in a later week-4 day. Carries the
    /// construct name (for the diagnostic) and the offending span.
    #[error("TS emission for {construct} is not implemented yet")]
    Unsupported { construct: &'static str, span: Span },
    /// An `<else>` (D6) that is not the immediate sibling of its `<if>`. This
    /// is an intentional adjacency rule, not a missing feature: the pairing is
    /// only recognized when the `<else>` directly follows its `<if>` (a sibling
    /// element between them breaks it).
    #[error("an `<else>` must immediately follow its `<if>`")]
    MisplacedElse { span: Span },
    /// A `?` inside an arm of a `match` that is nested in a larger expression.
    /// That match lowers to an immediately-invoked arrow, and `?` returns from
    /// the enclosing *function*, which an arrow cannot do. This is a positional
    /// rule, not a missing feature: the same arm compiles when the match is the
    /// whole value of a `let`/`mut`/`return` (which is a value-position match,
    /// and is exactly why this is not named for that position).
    #[error("`?` cannot propagate out of a `match` used inside a larger expression")]
    TryInNestedExpressionMatch { span: Span },
    /// A `?` in a position the emitter never hoists out of: the operand of a
    /// construct that is rendered through `expr` rather than through a
    /// statement's value (a `match` scrutinee, for instance). `?` expands to a
    /// preceding `const` plus an early `return`, so it can only appear where a
    /// statement can be inserted ahead of it. A positional rule, not a missing
    /// feature.
    #[error("`?` cannot be used in this position")]
    TryInUnhoistablePosition { span: Span },
    /// `T.parse`/`T.is`/`T.schema`, or `json.parse<T>`, on a record holding a
    /// field whose type has no runtime check. Declaring the record is fine;
    /// trusting one at a boundary is not.
    /// The descriptor used to emit a branch that could never fire, under a
    /// message naming the type it never checked, so `parse` reported success
    /// for a value it had not validated.
    #[error("{}", descriptor_use_message(type_name, field, variant.as_deref(), field_ty, cause))]
    UnverifiableDescriptorUse {
        type_name: String,
        field: String,
        field_ty: String,
        cause: NoCheckCause,
        /// The variant whose payload holds the field, when the walk ended in
        /// a tagged union's payload (G348).
        variant: Option<String>,
        span: Span,
    },
    /// `json.parse<T>(text)` where `T` itself has no runtime check: a type
    /// parameter, an `extern_ts` type, a package type, or a container of one.
    /// The same E0304 as a record holding such a field, reached without a
    /// record in between. The call used to lower to the casting `parse<T>`,
    /// which returns `Ok` on any document: a cast spelled as a type argument,
    /// where the type argument reads as the thing that was checked.
    #[error("{}", json_parse_message(type_name, cause))]
    UnverifiableJsonParse { type_name: String, cause: NoCheckCause, span: Span },
    /// A generic record's descriptor called with a type argument that has no
    /// runtime check: `Pair.parse<Shape>(v)`, where the `Pair<Shape>` check
    /// would have tested `a` for presence only and returned `Ok` on any value
    /// there. `json.parse<Pair<Shape>>` is refused through
    /// [`EmitError::UnverifiableJsonParse`] for the same reason.
    #[error("{}", type_argument_message(type_name, arg, cause))]
    UnverifiableTypeArgument { type_name: String, arg: String, cause: NoCheckCause, span: Span },
    /// A generic record's descriptor called with checkable type arguments,
    /// where one of the generic's own fields has no runtime check:
    /// `Page.parse<User>(v)` with `Page<T> = { items: Array<T>, h: H }` and
    /// `H` an `extern_ts` type. The descriptor tests `h` for presence only,
    /// and `parse` returned `Ok` with anything there (G347).
    /// `json.parse<Page<User>>` is refused through
    /// [`EmitError::UnverifiableJsonParse`] with the same cause.
    #[error("{}", json_parse_message(type_name, cause))]
    UnverifiableGenericUse { type_name: String, cause: NoCheckCause, span: Span },
    /// An `is Array<X>` or `is Record<K, V>` pattern whose element or value
    /// type has no runtime check: `match v { is Array<H> => … }` with `H` an
    /// `extern_ts` type. The pattern narrows the scrutinee to the container
    /// with its parts typed, so it checks each part with the part type's
    /// check, and with none to run the arm took any array (G357).
    /// `type_name` is the innermost container, `arg` its part type.
    #[error("{}", type_argument_message(type_name, arg, cause))]
    UnverifiablePatternPart { type_name: String, arg: String, cause: NoCheckCause, span: Span },
    /// A check whose type, or a part of it at any depth, is a type parameter
    /// of the enclosing `fn` or `component`: `match v { is T => … }`,
    /// `is Array<T>`, `json.parse<T>`, `Box.parse<T>(v)`, or `T.parse(v)`,
    /// `T.is(v)` and `T.schema` with the value `T` naming the parameter. A
    /// type parameter is erased at run time, so there is nothing to check.
    /// The name is read by scope, so a module-level type of the same name,
    /// which the parameter hides, is not what the check means; through
    /// 0.1.145 each lowered to that type's check while the checker typed the
    /// result as the parameter (G362).
    /// `container` is the innermost generic application holding the
    /// parameter, `None` when the pattern is the parameter itself.
    #[error("{}", type_parameter_message(container.as_deref(), param, owner))]
    UnverifiableTypeParameter { container: Option<String>, param: String, owner: String, span: Span },
    /// Two arms of one `match` lowered to the same `case` label. JavaScript
    /// accepts that switch and runs the first label for every value, so the
    /// later arm is dead code and the earlier one silently answers in its
    /// place. Every miscompile in the nested-variant class (G1, G130, G145)
    /// shipped through exactly this shape, green through `tsc --strict`, so the
    /// emitter refuses to write one rather than trusting each lowering to be
    /// right about it.
    #[error("this match arm can never run: an earlier arm already matches `{tag}`")]
    DuplicateMatchCase { tag: String, span: Span },
    /// A `where` refinement (D39) whose base resolves, by any spelling, to
    /// something other than a primitive: a string-literal union, a single
    /// literal, a record or a tagged union. A deliberate refusal, not a
    /// missing feature: a refined literal union would emit as its whole
    /// base for `tsc` while its run-time check refused some members (G377),
    /// and a record or union predicate has no primitive leaf to run on.
    #[error("{}", refined_base_message(name, base.as_deref(), *kind))]
    RefinedNonPrimitiveBase {
        /// The refined declaration's name.
        name: String,
        /// The base as the user spelled it (`Plan`, `t.Tier`, or the inline
        /// union's text); `None` for an inline record or tagged union.
        base: Option<String>,
        /// What the base resolved to.
        kind: RefinedBaseKind,
        /// For a literal kind, the members the base resolves to, in
        /// declaration order, from wherever the chain ends. Empty otherwise.
        members: Vec<String>,
        /// The predicate as written, printed by the formatter.
        predicate: String,
        span: Span,
    },
}

impl EmitError {
    pub fn span(&self) -> Span {
        match self {
            EmitError::Unsupported { span, .. } => *span,
            EmitError::MisplacedElse { span } => *span,
            EmitError::TryInNestedExpressionMatch { span } => *span,
            EmitError::TryInUnhoistablePosition { span } => *span,
            EmitError::UnverifiableDescriptorUse { span, .. } => *span,
            EmitError::UnverifiableJsonParse { span, .. } => *span,
            EmitError::UnverifiableTypeArgument { span, .. } => *span,
            EmitError::UnverifiableGenericUse { span, .. } => *span,
            EmitError::UnverifiablePatternPart { span, .. } => *span,
            EmitError::UnverifiableTypeParameter { span, .. } => *span,
            EmitError::DuplicateMatchCase { span, .. } => *span,
            EmitError::RefinedNonPrimitiveBase { span, .. } => *span,
        }
    }

    /// Stable diagnostic code (emit range `E03xx`; see `docs/error-codes.md`).
    /// The type this error found, when it names one.
    ///
    /// E0304 refuses a descriptor because one field's type has no runtime
    /// check; that type is the fact the reader needs, and it was in the
    /// emitter's hand when it refused. There is no `expected` to pair it with:
    /// the requirement is "a type with a runtime check", which is a rule and
    /// not a type (G220).
    pub fn actual(&self) -> Option<&str> {
        match self {
            EmitError::UnverifiableDescriptorUse { field_ty, .. } => Some(field_ty),
            EmitError::UnverifiableJsonParse { type_name, .. } => Some(type_name),
            EmitError::UnverifiableTypeArgument { arg, .. } => Some(arg),
            EmitError::UnverifiableGenericUse { type_name, .. } => Some(type_name),
            EmitError::UnverifiablePatternPart { arg, .. } => Some(arg),
            EmitError::UnverifiableTypeParameter { param, .. } => Some(param),
            _ => None,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            EmitError::Unsupported { .. } => "E0300",
            EmitError::MisplacedElse { .. } => "E0301",
            EmitError::TryInNestedExpressionMatch { .. } => "E0302",
            EmitError::TryInUnhoistablePosition { .. } => "E0303",
            EmitError::UnverifiableDescriptorUse { .. } => "E0304",
            EmitError::UnverifiableJsonParse { .. } => "E0304",
            EmitError::UnverifiableTypeArgument { .. } => "E0304",
            EmitError::UnverifiableGenericUse { .. } => "E0304",
            EmitError::UnverifiablePatternPart { .. } => "E0304",
            EmitError::UnverifiableTypeParameter { .. } => "E0304",
            EmitError::DuplicateMatchCase { .. } => "E0305",
            EmitError::RefinedNonPrimitiveBase { .. } => "E0300",
        }
    }

    /// A one-line, actionable fix.
    ///
    /// Computed for a D39 base refusal, which states the declaration's own
    /// names, members and predicate; a fixed sentence for every other error.
    pub fn help(&self) -> Option<Cow<'static, str>> {
        if let EmitError::RefinedNonPrimitiveBase { name, base, kind, members, predicate, .. } = self {
            return Some(Cow::Owned(refined_base_help(name, base.as_deref(), *kind, members, predicate)));
        }
        self.fixed_help().map(Cow::Borrowed)
    }

    fn fixed_help(&self) -> Option<&'static str> {
        match self {
            EmitError::RefinedNonPrimitiveBase { .. } => None,
            EmitError::Unsupported { .. } => {
                Some("Rewrite using a construct the v1 emitter supports; see the spec for the supported forms.")
            }
            EmitError::MisplacedElse { .. } => Some(
                "Move the `<else>` so it is the next sibling after its `<if>`; remove or relocate any element that sits between them.",
            ),
            EmitError::TryInNestedExpressionMatch { .. } => Some(
                "Bind the match first (`let x = match ... { ... }`) and use `?` there, or move the `?` out of the arm.",
            ),
            EmitError::TryInUnhoistablePosition { .. } => Some(
                "Bind the operand first (`let r = f(x)?`) and use `r` here.",
            ),
            EmitError::UnverifiableDescriptorUse { .. } => Some(
                "Split the wire type from the domain type: parse a record whose fields are all checkable, then build this one from it.",
            ),
            EmitError::UnverifiableJsonParse { .. } => Some(
                "Take a `Schema<T>` and read with `json.parse_with(text, schema)`, or read `json.parse(text)` with no type argument and check the `unknown` it returns.",
            ),
            EmitError::UnverifiableTypeArgument { .. } => Some(
                "Apply the generic record to a type with a runtime check (a record, a primitive, a container of one), or take a `Schema<T>` and read with `json.parse_with(text, schema)`.",
            ),
            EmitError::UnverifiableGenericUse { .. } => Some(
                "Split the wire type from the domain type: parse a record whose fields are all checkable, then build this one from it.",
            ),
            EmitError::UnverifiablePatternPart { .. } => Some(
                "Match a container of a type with a runtime check (a record, a primitive, a container of one), or match `is Array<unknown>` or `is Record<string, unknown>` and check each part where you read it.",
            ),
            EmitError::UnverifiableTypeParameter { .. } => Some(glyph_typechecker::TYPE_PARAMETER_PATTERN_HELP),
            EmitError::DuplicateMatchCase { .. } => Some(
                "Remove the later arm, or give the two arms different patterns (a nested variant, a literal, or an object pattern) so they test different values.",
            ),
        }
    }

    /// An optional background note explaining the rule behind the error.
    pub fn note(&self) -> Option<&'static str> {
        match self {
            EmitError::Unsupported { .. } => None,
            EmitError::RefinedNonPrimitiveBase { .. } => None,
            EmitError::MisplacedElse { .. } => Some(
                "`<else>` is paired with its `<if>` only when it is the immediately following sibling; a sibling element (such as a `<p>`) between them breaks the pairing. This is an intentional D6 restriction.",
            ),
            EmitError::TryInNestedExpressionMatch { .. } => Some(
                "A match nested in a larger expression lowers to an arrow, and `?` returns from the enclosing function, which an arrow cannot do. A match that is the whole value of a `let`/`mut`/`return` lowers to a statement `switch`, where `?` works.",
            ),
            EmitError::TryInUnhoistablePosition { .. } => Some(
                "`?` expands to a `const` binding plus an early `return` placed before the statement it appears in, so it is only legal where such a statement can be inserted. A `match` scrutinee is one of the positions that is emitted as a plain expression.",
            ),
            EmitError::DuplicateMatchCase { .. } => Some(
                "Two arms testing the same tag lower to two `case` labels in one `switch`, which JavaScript runs as first-one-wins. The compiler refuses to emit that rather than shipping a switch whose second label is unreachable.",
            ),
            EmitError::UnverifiableDescriptorUse { cause, .. } => Some(match cause {
                NoCheckCause::Opaque => "A record may hold a value the compiler cannot check (a socket, an `extern_ts` type, an `unknown`); holding one is ordinary. What is refused is `parse`/`is`/`schema` on it, an `is` pattern naming it, and `json.parse<T>` with it as `T`, because a boundary that reports success has to have checked what it claims. The check propagates: a field whose type is itself such a record, or an array or `Option` of one, is unverifiable for the same reason.",
                NoCheckCause::Interface => concat!(descriptor_use_note_lead!(), interface_note!()),
                NoCheckCause::Result => concat!(descriptor_use_note_lead!(), result_note!()),
                NoCheckCause::GenericUnion => concat!(descriptor_use_note_lead!(), generic_union_note!()),
                NoCheckCause::SiblingAlias(_) => concat!(descriptor_use_note_lead!(), sibling_alias_note!()),
                NoCheckCause::GenericField(g) if g.cause == NoCheckCause::KeyParam => concat!(descriptor_use_note_lead!(), key_param_note!()),
                NoCheckCause::GenericField(_) => concat!(descriptor_use_note_lead!(), generic_field_note!()),
                NoCheckCause::RecordKey(_) => concat!(descriptor_use_note_lead!(), record_key_note!()),
                NoCheckCause::KeyParam => concat!(descriptor_use_note_lead!(), key_param_note!()),
            }),
            EmitError::UnverifiableJsonParse { cause, .. } => Some(match cause {
                NoCheckCause::Opaque => "`json.parse<T>` validates the document against `T` and returns `Ok` only when it matches, so a `T` with no runtime check cannot be its type argument: a type parameter is erased at run time, and an `extern_ts` or package type is a TypeScript type the compiler cannot see into. A container of `unknown` (`Array<unknown>`, `Record<string, unknown>`) is checked by its shape and is not this error.",
                NoCheckCause::Interface => concat!(json_parse_note_lead!(), interface_note!()),
                NoCheckCause::Result => concat!(json_parse_note_lead!(), result_note!()),
                NoCheckCause::GenericUnion => concat!(json_parse_note_lead!(), generic_union_note!()),
                NoCheckCause::SiblingAlias(_) => concat!(json_parse_note_lead!(), sibling_alias_note!()),
                NoCheckCause::GenericField(g) if g.cause == NoCheckCause::KeyParam => concat!(json_parse_note_lead!(), key_param_note!()),
                NoCheckCause::GenericField(_) => concat!(json_parse_note_lead!(), generic_field_note!()),
                NoCheckCause::RecordKey(_) => concat!(json_parse_note_lead!(), record_key_note!()),
                NoCheckCause::KeyParam => concat!(json_parse_note_lead!(), key_param_note!()),
            }),
            EmitError::UnverifiableGenericUse { cause, .. } => Some(match cause {
                NoCheckCause::GenericField(g) if g.cause == NoCheckCause::KeyParam => concat!(descriptor_use_note_lead!(), key_param_note!()),
                NoCheckCause::GenericField(_) => concat!(descriptor_use_note_lead!(), generic_field_note!()),
                NoCheckCause::RecordKey(_) => concat!(descriptor_use_note_lead!(), record_key_note!()),
                NoCheckCause::KeyParam => concat!(descriptor_use_note_lead!(), key_param_note!()),
                NoCheckCause::Opaque => concat!(descriptor_use_note_lead!(), "Here the generic record's declaration cannot be read from this module."),
                NoCheckCause::Interface => concat!(descriptor_use_note_lead!(), interface_note!()),
                NoCheckCause::Result => concat!(descriptor_use_note_lead!(), result_note!()),
                NoCheckCause::GenericUnion => concat!(descriptor_use_note_lead!(), generic_union_note!()),
                NoCheckCause::SiblingAlias(_) => concat!(descriptor_use_note_lead!(), sibling_alias_note!()),
            }),
            EmitError::UnverifiablePatternPart { cause, .. } => Some(match cause {
                NoCheckCause::Opaque => "An `is Array<X>` or `is Record<K, V>` pattern narrows the value to the container with its parts typed, so it checks every element or value with `X`'s or `V`'s check. A part type with no runtime check (a type parameter, which is erased at run time, an `extern_ts` or package type) would leave the parts unchecked while the arm reads them as checked. A container of `unknown` is checked by its shape and is not this error.",
                NoCheckCause::Interface => concat!(is_part_note_lead!(), interface_note!()),
                NoCheckCause::Result => concat!(is_part_note_lead!(), result_note!()),
                NoCheckCause::GenericUnion => concat!(is_part_note_lead!(), generic_union_note!()),
                NoCheckCause::SiblingAlias(_) => concat!(is_part_note_lead!(), sibling_alias_note!()),
                NoCheckCause::GenericField(g) if g.cause == NoCheckCause::KeyParam => concat!(is_part_note_lead!(), key_param_note!()),
                NoCheckCause::GenericField(_) => concat!(is_part_note_lead!(), generic_field_note!()),
                NoCheckCause::RecordKey(_) => concat!(is_part_note_lead!(), record_key_note!()),
                NoCheckCause::KeyParam => concat!(is_part_note_lead!(), key_param_note!()),
            }),
            EmitError::UnverifiableTypeParameter { .. } => Some(glyph_typechecker::TYPE_PARAMETER_PATTERN_NOTE),
            EmitError::UnverifiableTypeArgument { cause, .. } => Some(match cause {
                NoCheckCause::Opaque => "A generic record checks each type argument wherever its parameter appears, so an argument with no runtime check (a type parameter, which is erased at run time, an `extern_ts` or package type) would leave those fields tested for presence only, and `parse` would return `Ok` on a value it did not check.",
                NoCheckCause::Interface => concat!(descriptor_use_note_lead!(), interface_note!()),
                NoCheckCause::Result => concat!(descriptor_use_note_lead!(), result_note!()),
                NoCheckCause::GenericUnion => concat!(descriptor_use_note_lead!(), generic_union_note!()),
                NoCheckCause::SiblingAlias(_) => concat!(descriptor_use_note_lead!(), sibling_alias_note!()),
                NoCheckCause::GenericField(g) if g.cause == NoCheckCause::KeyParam => concat!(descriptor_use_note_lead!(), key_param_note!()),
                NoCheckCause::GenericField(_) => concat!(descriptor_use_note_lead!(), generic_field_note!()),
                NoCheckCause::RecordKey(_) => concat!(descriptor_use_note_lead!(), record_key_note!()),
                NoCheckCause::KeyParam => concat!(descriptor_use_note_lead!(), key_param_note!()),
            }),
        }
    }
}


/// What a record descriptor can say about one field at runtime.
///
/// The distinction E0304 rests on. A type that *names* something the emitter
/// cannot see into (a host handle, an `extern_ts` type, a generic tagged union)
/// makes the descriptor claim a shape it never checked. `unknown` is not that
/// case: it claims nothing, every value satisfies it, so for a required field
/// presence is the entire check and there is nothing to lie about.
#[derive(Debug, Clone, PartialEq, Eq)]
enum FieldCheck {
    /// A real predicate over the value.
    Deep(String),
    /// The field is `unknown`: being there is all there is to check.
    PresenceOnly,
    /// Nothing can check it, and the declared type names something specific.
    /// The cause is what E0304 says about it.
    Unverifiable(NoCheckCause),
}

/// The access a `Record`'s key type is checked at: the parameter of the
/// `Object.keys(..).every` callback each key is tested in, which the record
/// descriptor's unknown-key check names the same way.
const KEY_ACCESS: &str = "__k";

/// The leaf of a `Record`'s key type that `field_check_in` reached at
/// [`KEY_ACCESS`], recorded with the check it wrote there (G367).
#[derive(Debug, Clone, PartialEq, Eq)]
enum KeyLeaf {
    /// `string`: every key is one.
    String,
    /// `int` or `number`: a key is the spelling of one.
    Number,
    /// A string-literal union, by its members.
    Members(Vec<String>),
    /// A descriptor's `is`, of the type `(module path, name)` names: a
    /// refined primitive, whose base decides how a key is read.
    Descriptor(Option<(String, String)>),
    /// A type parameter of the generic record whose field holds the
    /// `Record`, checked by the checker passed for it.
    Param(String),
}

/// What a `Record` check tests each key with, decided from the key type's
/// leaf ([`Emitter::record_key_check`]).
enum KeyDomain {
    /// `string`, a plain alias of it, or `unknown`: nothing to test.
    Any,
    /// A finite set of strings: every key a member, every member a key.
    Members { check: String, count: usize },
    /// Each key, as the string it is, passes `check`.
    Strings(String),
    /// Each key is the canonical spelling of a number, and that number
    /// passes the key type's check.
    Numbers,
}

/// A generic record's type argument, as far as a `Record` keyed by the
/// parameter it fills is concerned (G367).
#[derive(Debug, Clone, PartialEq, Eq)]
enum KeyArg {
    /// `string` or a plain alias of it: the `Record` it keys needs no key
    /// check, and the descriptor's is complete.
    String,
    /// A type parameter of the generic record being walked, filled by that
    /// generic's own argument when a use of it is judged.
    Param(String),
    /// Any other type.
    Other,
}

/// The discriminant field of an emitted tagged-union value. Single-sourced
/// here because the forthcoming `match` → `switch` and `?` lowering must read
/// the same field these constructors write.
///
/// ## ADT representation contract (read before writing match/`?` lowering)
///
/// A variant value is a flat object `{ tag: "Variant", ...payload }`:
/// - **No payload** → `{ tag: "Variant" }` (emitted as an exported `const`).
/// - **Record payload** `Variant({ a, b })` → `{ tag: "Variant", a, b }` — the
///   record fields are spread flat. A `Variant({ a })` object-pattern reads
///   `scrutinee.a`; a whole-payload bind `Variant(p)` must reconstruct the
///   record from those flat fields.
/// - **Non-record payload** `Variant(T)` → `{ tag: "Variant", value: <T> }`;
///   a `Variant(x)` bind reads `scrutinee.value`.
///
/// A payload field named `tag` would collide with the discriminant and is
/// rejected at emit (see `emit_union`).
const TAG: &str = "tag";

/// The field a non-record (single-value) payload is stored under, e.g. `Ok(x)`
/// → `{ tag: "Ok", value: x }`. The sibling of `TAG`; single-sourced because
/// the union constructors write it and `match` lowering reads it.
const PAYLOAD: &str = "value";

/// D24: the placeholder a `@redact`ed field is replaced with in the descriptor's
/// `redact(value)` masking copy.
const REDACTION_SENTINEL: &str = "[REDACTED]";

/// The error variant tag of the prelude `Result`. The `?` lowering tests it to
/// propagate failures; single-sourced alongside `TAG`/`PAYLOAD` since it is
/// part of the same `Result` wire-format contract.
const RESULT_ERR: &str = "Err";

/// The success variant tag of the prelude `Result`. A record descriptor's
/// `parse` builds an `Ok` of the validated value; single-sourced with
/// `RESULT_ERR` since both are the same `Result` wire-format contract.
const RESULT_OK: &str = "Ok";

/// The local name the `?` lowering binds the prelude `Err` constructor to, used
/// to re-wrap a propagated error (`return __glyph_err(__r.value)`). Re-wrapping
/// yields a `Result<never, E>`, which is assignable to any `Result<Y, E>` the
/// enclosing function returns — required because `Result` now carries
/// `T`-dependent combinator methods (`map`/`map_err`). Aliased so it never
/// collides with a user import of `Err`. A module that uses `?` gets a
/// generated `import { Err as __glyph_err } from "std/result"`.
const ERR_CTOR: &str = "__glyph_err";

/// The local name a descriptor's `parse` binds the prelude `Ok` constructor to.
/// A descriptor's `parse` returns a real `Result` (not a bare `{tag,value}`
/// object), so its success value has to be built by the prelude constructor that
/// attaches the `map`/`map_err` combinators. Aliased for the same reason
/// [`ERR_CTOR`] is: it must never collide with a user import of `Ok`.
const OK_CTOR: &str = "__glyph_ok";

/// The deepest a value may nest, in objects and arrays, for a generated check
/// to accept it (D50). The emitted code names the runtime's `MAX_DEPTH`,
/// never this number; the emitter reads it only to leave out a comparison
/// that cannot fail, and a test holds it equal to the runtime's.
const MAX_DEPTH: u32 = 1000;

/// The prefix of the local names a module binds the depth-limit helpers of
/// the internal runtime module `internal/depth` to (D50): `MAX_DEPTH` is `__glyph_MAX_DEPTH`, `too_deep` is
/// `__glyph_too_deep`. Aliased so no binding of the author's can capture them.
const DEPTH_ALIAS_PREFIX: &str = "__glyph_";

/// The parameter a descriptor's internal check (`__is`, `__parse`) takes the
/// depth of its value in (D50).
const DEPTH_PARAM: &str = "__d";

/// The parameter a synthesized checker (a generic descriptor's per-argument
/// `(v, depth) => boolean`) takes the depth of its value in.
const CHECKER_DEPTH_PARAM: &str = "__cd";

/// The parameter the per-part check of an array or `Record` walk takes its
/// depth in, when the walk goes through the runtime's `every_at` (D50).
const PART_DEPTH_PARAM: &str = "__pd";

/// The depth (D50) of a value a check is built for: `base + offset`, where
/// `base` is a depth parameter in scope (`__d`, `__cd`), or a literal
/// `offset` when `base` is empty (the root of an `is` pattern is `1`).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Depth {
    base: &'static str,
    offset: u32,
}

impl Depth {
    /// The root of a check: the value an `is` pattern or a `parse` is handed.
    fn root() -> Self {
        Depth { base: "", offset: 1 }
    }

    /// The depth held in the parameter `base`.
    fn param(base: &'static str) -> Self {
        Depth { base, offset: 0 }
    }

    /// One level deeper: a part of a container at this depth.
    fn deeper(&self) -> Self {
        Depth { base: self.base, offset: self.offset + 1 }
    }

    /// Whether this is the root, where a descriptor's public entry applies.
    fn is_root(&self) -> bool {
        self.base.is_empty() && self.offset == 1
    }

    /// The expression for this depth.
    fn render(&self) -> String {
        match (self.base, self.offset) {
            ("", n) => n.to_string(),
            (b, 0) => b.to_string(),
            (b, n) => format!("{b} + {n}"),
        }
    }
}

/// The local name the injected `std/result` import binds the prelude `Result`
/// *type* to, used to annotate a descriptor's `parse` return
/// (`__GlyphResult<User, Issue[]>`). Aliased like the constructors so a user
/// type named `Result` is never shadowed.
const RESULT_TY: &str = "__GlyphResult";

/// The local name a record descriptor binds the prelude `schema` factory to,
/// for its auto-generated `T.schema` member (`T.schema = __glyph_schema<T>(...)`).
/// Aliased so it never collides with a user binding; a module that emits any
/// record descriptor gets `import { schema as __glyph_schema } from "std/schema"`.
const SCHEMA_FACTORY: &str = "__glyph_schema";

/// The local name a module binds `std/json`'s `parse_with` to when it writes
/// the named-import `parse<T>(text)` (`import std/json { parse }`). That call
/// is rewritten to validate like `json.parse<T>`, and the rewrite needs
/// `parse_with`, which the author did not import. Aliased so no binding of
/// the author's (a local `parse_with`, say) can capture it.
const JSON_PARSE_WITH: &str = "__glyph_json_parse_with";

/// The element constructor JSX lowers to (D86), from the internal runtime
/// module `internal/react`: `react/jsx-runtime`'s `jsx`, typed so `tsc` checks
/// the props object against the element's tag.
const JSX_EL: &str = "__glyph_el";

/// The same for an element with two or more written children, through `jsxs`,
/// which marks the children array static so React does not ask it for keys.
const JSX_ELS: &str = "__glyph_els";

/// The prefix of the hidden namespace import through which a module reaches a
/// sibling's record descriptor that it never imported: the `User` in an
/// imported `pub type Rows = Array<User>`. The sibling's name is in the
/// sibling's scope, so it cannot be written bare here, where this module may
/// not import it or may declare a different record under it. See
/// [`sibling_namespace_alias`].
const SIBLING_NAMESPACE_PREFIX: &str = "__glyph_mod_";

/// The TS mapped-type alias `infer_output<S>` (D28) lowers to. A module that
/// renders any `infer_output` gets one injected alias that maps each field of a
/// record of parsers to that parser's output type. It matches a field
/// *structurally* — any `{ parse(input: unknown): Result<V, _> }` shape — so it
/// is independent of what the validator type is named (`Schema`, `Codec`, a
/// user's own), reading the `Ok` payload out of the parse result's wire form
/// (`{ tag: "Ok"; value: V }`). Self-contained: it references no in-scope type.
/// Aliased to never collide with a user type.
const INFER_OUTPUT_ALIAS: &str = "__GlyphInferOutput";

/// The JavaScript globals the emitter writes into its own output.
///
/// One list, defined in the resolver because the drift test that keeps it in
/// step with this file lives beside it. A module that declares one of these as
/// a top-level name used to be rejected (E0110), because `export function
/// Error(...)` shadows the `Error` the emitted `?` lowering and descriptor
/// throws depend on. A domain type is allowed to be called `Error`: a
/// spreadsheet cell really is `Number | Text | Empty | Error`. So instead of
/// taking the name away from the author, the module captures the global under a
/// private alias and the emitter's own references go through that. The author's
/// name emits verbatim, which is the half that matters for grep.
use glyph_resolver::JS_GLOBALS as EMITTER_GLOBALS;

/// `Error` -> `__glyph_Error`. Only ever used in a module that shadows it.
fn global_alias(name: &str) -> String {
    format!("__glyph_{name}")
}

/// The ambient prelude types the emitter writes on its own initiative and a
/// module may still declare (G644, D95): today `Issue`. One list, defined in
/// the resolver beside `JS_GLOBALS` because the drift test lives there.
use glyph_resolver::CAPTURED_PRELUDE;

/// `Issue` -> `__GlyphIssue`, the second name `runtime/glyph-prelude.d.ts`
/// declares for the prelude type. Only ever used in a module that binds its
/// own `Issue`. Nothing is written to capture it: the name is ambient, and the
/// `__` prefix is the compiler's (G643), so no module can bind it.
fn prelude_alias(name: &str) -> String {
    format!("__Glyph{name}")
}

/// The prelude tagged-union constructors (`std/result`, `std/option`). Their
/// discriminant tags are fixed by the runtime regardless of whether the
/// scrutinee's type resolved, so the `match` lowering treats them as variant
/// tags even when `union_variant_names` returns `None` (a prelude scrutinee
/// has no user `Decl::Type` to read variants from). This is what lets a bare
/// `None` arm lower to `case "None":` instead of a binding `default:`, and
/// what lets `degroup_nested_arms` group `Ok(None)` with `Ok(Some(x))`.
const PRELUDE_VARIANTS: [&str; 4] = ["Ok", "Err", "Some", "None"];

/// Whether `name` is a prelude tagged-union constructor (see `PRELUDE_VARIANTS`).
fn is_prelude_variant(name: &str) -> bool {
    PRELUDE_VARIANTS.contains(&name)
}

/// The relative module specifier from importer module `from` to imported module
/// `to`, both `/`-joined module paths (e.g. `sub/a`). The emitted `.ts` tree
/// mirrors the module paths, so the specifier is the path from the importer's
/// directory to the target file, extensionless (`bundler` resolution adds it).
/// `sub/a` importing `sub/b` -> `./b`; `sub/a` importing `top` -> `../top`;
/// `a` importing `sub/b` -> `./sub/b`.
fn relative_specifier(from: &str, to: &str) -> String {
    let from_segs: Vec<&str> = from.split('/').collect();
    // The importer's directory is its path minus the file component.
    let from_dir = &from_segs[..from_segs.len().saturating_sub(1)];
    let to_segs: Vec<&str> = to.split('/').collect();
    let to_dir_len = to_segs.len().saturating_sub(1);

    // Drop the shared leading directories.
    let mut i = 0;
    while i < from_dir.len() && i < to_dir_len && from_dir[i] == to_segs[i] {
        i += 1;
    }
    let ups = from_dir.len() - i;
    let mut out = String::new();
    if ups == 0 {
        out.push_str("./");
    } else {
        for _ in 0..ups {
            out.push_str("../");
        }
    }
    out.push_str(&to_segs[i..].join("/"));
    out
}

/// The hidden namespace binding for the project module `module`
/// ([`SIBLING_NAMESPACE_PREFIX`]). A character a JavaScript identifier cannot
/// hold is written as `$` and its code point in hex closed by another `$`,
/// and `$` cannot appear in a module path, so two paths never share a binding
/// (`a/b` is `__glyph_mod_a$2f$b`, `a_b` is `__glyph_mod_a_b`).
fn sibling_namespace_alias(module: &str) -> String {
    let mut alias = String::from(SIBLING_NAMESPACE_PREFIX);
    for c in module.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            alias.push(c);
        } else {
            alias.push_str(&format!("${:x}$", c as u32));
        }
    }
    alias
}

/// The relative specifier from a module at `module_path` to a file bundled
/// under `.glyph-runtime/` at the output root (`glyph-bootstrap`,
/// `std/result`, ...). A root module reaches it with `./`; a nested one
/// (`sub/a`) needs one `../` per enclosing directory. Extensionless, matching
/// `relative_specifier` (both `tsc`'s `bundler` resolution and external
/// bundlers add the extension).
///
/// Every runtime reference is relative for the same reason the bootstrap
/// import became relative: a host toolchain compiling the emitted files under
/// its own configuration (a Vite app importing a generated module, a host
/// project's `tsc`) resolves a relative path natively, where a bare `std/*`
/// specifier resolves only under the generated `tsconfig.json`'s `paths` map,
/// which the host never reads (G122).
fn runtime_specifier(module_path: &str, tail: &str) -> String {
    let dir_depth = module_path.split('/').count().saturating_sub(1);
    let mut spec = String::new();
    if dir_depth == 0 {
        spec.push_str("./");
    } else {
        for _ in 0..dir_depth {
            spec.push_str("../");
        }
    }
    spec.push_str(".glyph-runtime/");
    spec.push_str(tail);
    spec
}

/// The relative specifier from a module at `module_path` to the bundled runtime
/// bootstrap, which sits at the output root.
fn bootstrap_specifier(module_path: &str) -> String {
    runtime_specifier(module_path, "glyph-bootstrap")
}

/// How a lowered `match` arm yields control: `return` its value (the match is
/// in return position) or run it for effect and `break` (statement position).
#[derive(Clone, Copy)]
enum ArmTerm {
    Return,
    Break,
    /// A value-position `match` lowered as a statement `switch`: a value arm
    /// assigns the binding in `self.assign_target` (then breaks), while a block
    /// arm's `return` still returns from the function. Lets `let x = match { ...
    /// None => return Err(e) }` compile without an IIFE capturing the `return`.
    Assign,
}

/// Project context the emitter needs beyond the module it is emitting.
///
/// Two kinds of fact live here, and the split is the point. The semantic ones,
/// what a sibling module declares and in what shape, are read through `decls`,
/// the checker's own `DeclTyResolver`, so the emitter consumes them rather
/// than rediscovering them from a scan of its own (G214). The emission-owned
/// ones are the three tables: which modules are project siblings (a project
/// import must emit a relative specifier, `./x`, where `std/*` and an external
/// package stay bare), and which sibling types emit a runtime descriptor and
/// which do not. Whether a declaration emits a descriptor is a fact about
/// emission, not about the language, and the checker has no query for it.
///
/// The default (`EmitContext::single`) treats every import as non-project and
/// every sibling as declaring nothing, which is correct for a one-module
/// program.
#[derive(Clone, Copy)]
pub struct EmitContext<'a> {
    /// The importing module's own path (e.g. `sub/a`), used to compute the
    /// relative path to a sibling module.
    pub module_path: &'a str,
    /// Every project module path, so a project import is told apart from a
    /// `std/*` or external one.
    pub project_modules: &'a std::collections::BTreeSet<String>,
    /// `(module path, type name)` for every *non-generic* exported type across
    /// the project that emits a runtime descriptor (a record, a tagged union
    /// whose descriptor name is free, or a D39 refined primitive). Without it a
    /// field typed by an imported record or refined alias resolves to no
    /// descriptor and falls to the `!== undefined` presence floor, so the
    /// emitted boundary check is weaker than the type declares.
    /// Empty for a single-module build (no imported descriptors).
    pub plain_descriptors: &'a std::collections::BTreeSet<(String, String)>,
    /// `(module path, type name) -> body` for every *non-generic* exported type
    /// across the project that emits **no** runtime descriptor: a string-literal
    /// union (D30), an alias to a primitive (`type Count = int`), an alias to
    /// another such alias. A module-local alias resolves through the checker's
    /// chain (`alias_leaf`), so a field typed by a local `"text" | "int"` gets a
    /// membership check; the same type imported from a sibling resolved to
    /// nothing and fell to the `!== undefined` floor, which accepts any string.
    /// That is the D30 guarantee evaporating at a module boundary, the same hole
    /// G76 closed for `match` exhaustiveness.
    /// Empty for a single-module build (no imported aliases).
    pub descriptorless_aliases: &'a std::collections::BTreeMap<(String, String), TypeExpr>,
    /// The checker's view of every other module's declarations: the same
    /// `DeclTyResolver` the typechecker ran this module with, so a fact about
    /// a sibling (which variants an imported union has, which of them carry a
    /// record payload, which union sits under a payload variant, how many
    /// parameters an imported generic record takes) is read off the
    /// declaration the checker read, through the query it read it with, rather
    /// than re-derived from a scan of the sibling's AST. This is what tells a
    /// lowercase variant of an imported union (`Err(empty)`, `B(alpha)`) from
    /// a fresh binding across a module boundary (G147): the same variant list
    /// the checker required is the one the emitter dispatches on. The emitter
    /// consumes semantic facts; it does not rediscover them (G214).
    ///
    /// A surface with no project behind it passes [`NoDecls`], which answers
    /// the trait's defaults: no sibling declares anything, which is exactly
    /// the single-module case.
    pub decls: &'a dyn DeclTyResolver,
    /// What each project record's descriptor can be trusted to check, decided
    /// by the emitter of the module that declares it (see
    /// [`DescriptorWalks`]). This is what lets `Doc.parse` in one module be
    /// refused (E0304) when `Doc`'s descriptor, emitted in another, cannot
    /// check one of its fields.
    pub descriptor_walks: &'a DescriptorWalks,
    /// What each project module binds, under names its exports do not
    /// cover: a type it imports, one it keeps private, a generic type, an
    /// interface. Keyed by `(module path, name)`. A sibling alias's body is
    /// read in the sibling's scope, and this is how E0304 says what a name
    /// in that body is there, rather than looking it up in the importer's
    /// scope, where it can be a different type of the same name.
    pub sibling_names: &'a std::collections::BTreeMap<(String, String), SiblingName>,
}

/// What a project module binds a name to, for the names
/// [`EmitContext::sibling_names`] records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SiblingName {
    /// A named, namespace or aliased import, with the module it reads.
    Imported(SiblingImport),
    /// A `type` declared without `pub`.
    Private,
    /// An exported generic record.
    GenericRecord,
    /// An exported generic tagged union.
    GenericUnion,
    /// An interface, exported or not.
    Interface,
    /// A `const` declared with no annotation. Its emitted TypeScript `const`
    /// has `tsc`'s literal type for a scalar initializer, which Glyph's
    /// checker does not hold, so an `==` with it as an operand keeps the
    /// structural helper (G433, record 163).
    UnannotatedConst,
}

/// Where an import binding of a project module leads: the module path it
/// names, and for a named import the name it imports there (the binding's
/// own name, since a named import is never renamed). `None` for a namespace
/// or aliased import, whose binding stands for the whole module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiblingImport {
    pub module: String,
    pub original: Option<String>,
}

/// Where a module-local chain of second names (D46) ends when it leaves the
/// module: the sibling record `name` of the project module `module`, held in
/// this module by `value`: the import binding, or the namespace-qualified
/// path (`a.Doc`) the last local hop names it by.
struct ImportedSecondName {
    module: String,
    name: String,
    value: String,
}

/// One step of the walk E0304 makes over a record's fields, recorded by the
/// emitter of the module that declares the record.
#[derive(Debug, Clone, PartialEq, Eq)]
enum WalkStep {
    /// The field `field` has a type no runtime check exists for, spelled
    /// `field_ty` as the declaring module wrote it. The walk stops here: the
    /// descriptor already cannot be trusted.
    Unverifiable {
        field: String,
        field_ty: String,
        cause: NoCheckCause,
        /// The variant whose payload holds the field, when the walk is a
        /// tagged union's (G348).
        variant: Option<String>,
    },
    /// The field `field` is checked by calling the descriptor of the record
    /// `name` declared in the project module `module` (the record's own module
    /// included). The field's check is only as good as that descriptor, so
    /// its verdict is this record's verdict for the field.
    Delegates { field: String, module: String, name: String },
    /// The type is a second name (D46) for the record `name` declared in the
    /// project module `module`, which is another module than its own: its
    /// descriptor is that record's, so its verdict is that record's walk,
    /// with no field of its own in between.
    SecondNameFor { module: String, name: String },
    /// The field `field`, of type `field_ty`, is checked by calling the
    /// descriptor of the generic record `name` declared in the project module
    /// `module`. That descriptor checks the generic's own fields as well as
    /// the arguments, so the field's verdict is the generic's own walk
    /// ([`GenericWalk`]), followed when a use is judged (G350). `alias` is
    /// the alias of another module whose body applies the generic, when the
    /// application was reached through one (the sibling hop), and names it
    /// in the message. `key_args` is what each type argument is to a
    /// `Record` the generic keys by its parameter (G367).
    AppliesGeneric {
        field: String,
        field_ty: String,
        variant: Option<String>,
        module: String,
        name: String,
        alias: Option<String>,
        key_args: Vec<KeyArg>,
    },
}

/// The E0304 walk of a generic record, recorded by the emitter of the module
/// that declares it, with that module's own resolution: its type parameters,
/// each counted as checked (the descriptor checks it with the checker passed
/// for it), and one step per fact about its fields, in the order the walk
/// meets them. An importer reads this rather than the generic's declaration,
/// whose field types are names in the declaring module's scope, a private
/// record included (G350).
#[derive(Debug, Clone, PartialEq, Eq)]
struct GenericWalk {
    params: Vec<String>,
    steps: Vec<WalkStep>,
    /// The fields that hold a `Record` keyed by one of `params`, at any
    /// depth, as `(param, field, field type)`. Such a field is checked by
    /// the checker passed for the parameter, which cannot list a
    /// string-literal union's members, so a use whose argument for the
    /// parameter is not `string` is refused (G367).
    key_params: Vec<(String, String, String)>,
}

/// A generic record whose descriptor a check being built calls, recorded
/// while a judged check collects them ([`Emitter::generic_applications`]).
#[derive(Debug, Clone, PartialEq, Eq)]
struct GenericApplication {
    module: String,
    name: String,
    /// The alias of another module whose body applies it, when the
    /// application was written there (the sibling hop).
    alias: Option<String>,
    /// What each type argument is to a `Record` keyed by the parameter it
    /// fills ([`KeyArg`]).
    key_args: Vec<KeyArg>,
}

/// The E0304 facts of every record in a project: for each
/// `(module path, type name)`, the walk its own module's emitter made over
/// its fields.
///
/// Whether a descriptor checks what its type claims is decided where the
/// descriptor is emitted, by the same `field_check` that writes the check, and
/// with that module's own resolution. A module that imports the record cannot
/// decide it: the field types are names in the declaring module's scope. So
/// the declaring module's verdict is recorded here and read by every importer,
/// and a `Doc.parse` is judged the same whether `Doc` was declared in this
/// module, imported by name, or reached through a namespace (G210).
///
/// A walk records a delegation to another record rather than that record's
/// verdict, so it needs no module order: the chain is followed when a use is
/// judged, across as many modules as it crosses.
///
/// A generic record's walk is recorded the same way, in its own table, and
/// an application of one is recorded as a step to follow rather than judged
/// while the tables are built: the generic's module may not have recorded
/// its walk yet (G350).
#[derive(Debug, Default, Clone)]
pub struct DescriptorWalks {
    walks: std::collections::BTreeMap<(String, String), Vec<WalkStep>>,
    generics: std::collections::BTreeMap<(String, String), GenericWalk>,
}

/// The `DeclTyResolver` of a program with no siblings: every cross-module
/// query takes the trait's `None` default, and `decl_ty`, which the emitter
/// never asks, answers `Unknown`. This is the resolver a single-module surface
/// (the playground, the conformance and formatter harnesses) emits with, and
/// it makes "no project" a value rather than a special case in the emitter.
pub struct NoDecls;

impl DeclTyResolver for NoDecls {
    fn decl_ty(&self, _decl_idx: u32) -> Ty {
        Ty::Unknown
    }
}

impl<'a> EmitContext<'a> {
    /// Context for a standalone single-module program: no project siblings, so
    /// every import stays bare. `EMPTY` backs the borrow.
    ///
    /// **Only correct when the program really has no siblings**, which in
    /// practice means a test. Anything that emits TypeScript a person will run
    /// builds its context from [`ProjectTables`] and the checker's resolver,
    /// because the tables above are read for imports and an empty one silently
    /// answers "this project declares nothing" to every question about them.
    /// A surface that reached for this constructor instead emitted a weaker
    /// runtime check and a bare specifier for a sibling import, and looked
    /// correct doing it (G170).
    pub fn single() -> Self {
        EmitContext {
            module_path: "",
            project_modules: &EMPTY_MODULES,
            plain_descriptors: &EMPTY_DESCRIPTORS,
            descriptorless_aliases: &EMPTY_ALIASES,
            decls: &NoDecls,
            descriptor_walks: &EMPTY_WALKS,
            sibling_names: &EMPTY_SIBLING_NAMES,
        }
    }
}

static EMPTY_SIBLING_NAMES: std::sync::LazyLock<
    std::collections::BTreeMap<(String, String), SiblingName>,
> = std::sync::LazyLock::new(Default::default);

static EMPTY_WALKS: std::sync::LazyLock<DescriptorWalks> =
    std::sync::LazyLock::new(DescriptorWalks::default);

static EMPTY_DESCRIPTORS: std::sync::LazyLock<std::collections::BTreeSet<(String, String)>> =
    std::sync::LazyLock::new(std::collections::BTreeSet::new);

static EMPTY_ALIASES: std::sync::LazyLock<
    std::collections::BTreeMap<(String, String), TypeExpr>,
> = std::sync::LazyLock::new(Default::default);

static EMPTY_MODULES: std::sync::LazyLock<std::collections::BTreeSet<String>> =
    std::sync::LazyLock::new(std::collections::BTreeSet::new);

/// Every project-wide *emission* fact a per-module pass needs, computed once
/// from the parsed modules of a project.
///
/// Three of the four tables below back an [`EmitContext`]: the project's
/// module set, and which sibling types emit a runtime descriptor and which do
/// not. A module-local scan cannot answer them, and each exists because a
/// module-local scan was tried first and emitted TypeScript that was weaker
/// than the type declared (G124, G139). The fourth, `imported_module_paths`,
/// is the reachability fact behind G124's lint and comes off the same pass
/// over the same ASTs. What a sibling *declares*, its unions, their variants
/// and payloads, is not read here at all: that is the checker's fact and the
/// emitter reads it through `EmitContext::decls` (G214).
///
/// **This is the only implementation of that scan.** It lives here, beside
/// `EmitContext` and [`emits_plain_descriptor`], so a surface that emits
/// TypeScript builds its context the same way every other surface does rather
/// than growing a second copy that drifts. A caller supplies the modules it
/// has; what it does not have is absent from the tables, and absent means the
/// project does not declare it, never that the scan stopped early.
#[derive(Debug, Default, Clone)]
pub struct ProjectTables {
    project_modules: std::collections::BTreeSet<String>,
    plain_descriptors: std::collections::BTreeSet<(String, String)>,
    descriptorless_aliases: std::collections::BTreeMap<(String, String), TypeExpr>,
    imported_module_paths: std::collections::BTreeSet<String>,
    descriptor_walks: DescriptorWalks,
    sibling_names: std::collections::BTreeMap<(String, String), SiblingName>,
}

/// One module of a project, as [`ProjectTables::from_modules`] reads it.
pub struct ProjectModule<'m> {
    /// The module path (`sub/a`).
    pub module_path: &'m str,
    /// The parsed module, or `None` when the file did not parse.
    pub ast: Option<&'m Module>,
    /// The checker's results for the module, or `None` when it did not
    /// resolve. Required for the E0304 facts of the module's records, which
    /// are decided with the module's own resolution.
    pub checked: Option<CheckedModule<'m>>,
}

/// The checker's results for one module: what its emitter is built from.
#[derive(Clone, Copy)]
pub struct CheckedModule<'m> {
    pub resolved: &'m ResolvedModule,
    pub types: &'m TypeMap,
    /// The resolver the checker ran this module with.
    pub decls: &'m dyn DeclTyResolver,
}

impl ProjectTables {
    /// Scan every module of a project and collect the tables.
    ///
    /// Two passes. The first reads each AST: the module set, which sibling
    /// types emit a descriptor and which do not, and what is imported. The
    /// second builds each checked module's emitter over the first pass's
    /// tables and records the E0304 walk of every record and every generic
    /// record it declares ([`DescriptorWalks`]). The second pass needs the first:
    /// whether a field typed by an imported record delegates to a descriptor
    /// is read off the descriptor table.
    ///
    /// The checker's results are part of the input, not an optional extra,
    /// because a surface that leaves them out silently loses E0304 on every
    /// imported record, which is the hole G210 was. A module that did not
    /// resolve passes `checked: None`: it has its own errors, and its records
    /// carry no walk.
    ///
    /// A module whose AST is `None` did not parse. It still counts toward the
    /// project's module set, because whether a path names a module of this
    /// project is a fact about the file tree rather than about whether the file
    /// happens to compile today: drop it and a sibling's `import b` starts
    /// emitting a bare specifier and reporting an unresolved module, because
    /// `b.glyph` has a syntax error. It contributes to nothing else, since
    /// there are no declarations to read.
    pub fn from_modules<'m, I>(modules: I, prelude: &Prelude) -> Self
    where
        I: IntoIterator<Item = ProjectModule<'m>>,
    {
        let modules: Vec<ProjectModule<'m>> = modules.into_iter().collect();
        let mut t = ProjectTables::default();
        for m in &modules {
            t.project_modules.insert(m.module_path.to_string());
            if let Some(ast) = m.ast {
                t.scan(m.module_path, ast);
            }
        }
        t.add_second_name_descriptors(&modules, prelude);
        let mut walks = Vec::new();
        let mut generics = Vec::new();
        for m in &modules {
            let (Some(ast), Some(checked)) = (m.ast, m.checked) else {
                continue;
            };
            let ctx = t.emit_context(m.module_path, checked.decls);
            let e = Emitter::new(ast, checked.resolved, checked.types, prelude, ctx, false);
            walks.extend(e.descriptor_walks_of_module());
            generics.extend(e.generic_walks_of_module());
        }
        t.descriptor_walks.walks.extend(walks);
        t.descriptor_walks.generics.extend(generics);
        t
    }

    /// Move every exported second name (D46) whose chain ends at a declaration
    /// with a descriptor from the descriptorless table to the descriptor
    /// table: its module binds the value (`const B = A;`), so an importer
    /// checks a field typed `B` with `B.is` rather than reading the body `A`,
    /// which names a declaration in the declaring module's scope and resolves
    /// to nothing in the importer's (G296). Whether a chain ends at a
    /// descriptor is the emitter's own answer, with the checker's chain under
    /// it. A chain can cross several modules (`c` names `b`'s `Page`, which
    /// names `a`'s `Doc`), and a hop is a descriptor only once the module it
    /// points into has been answered, so the pass repeats until nothing is
    /// added. Each round adds at least one entry or stops, so it terminates.
    fn add_second_name_descriptors(&mut self, modules: &[ProjectModule<'_>], prelude: &Prelude) {
        loop {
            let mut found = Vec::new();
            for m in modules {
                let (Some(ast), Some(checked)) = (m.ast, m.checked) else {
                    continue;
                };
                let ctx = self.emit_context(m.module_path, checked.decls);
                let e = Emitter::new(ast, checked.resolved, checked.types, prelude, ctx, false);
                found.extend(
                    e.exported_second_names_with_descriptor()
                        .into_iter()
                        .filter(|k| !self.plain_descriptors.contains(k)),
                );
            }
            if found.is_empty() {
                return;
            }
            for key in found {
                self.descriptorless_aliases.remove(&key);
                self.plain_descriptors.insert(key);
            }
        }
    }

    /// Fold one module's declarations into the tables.
    fn scan(&mut self, module_path: &str, ast: &Module) {
        for item in &ast.items {
            match item {
                Decl::Import(imp) => {
                    // The textual fact "something in the project reaches for
                    // this path", regardless of whether the import resolves or
                    // the names exist: a module is reachable the moment
                    // something reaches for it (G124).
                    self.imported_module_paths
                        .insert(glyph_resolver::path_key(&imp.path));
                    let target = glyph_resolver::path_key(&imp.path);
                    let bound: Vec<(String, Option<String>)> = match &imp.kind {
                        ImportKind::Named(names) => {
                            names.iter().map(|n| (n.to_string(), Some(n.to_string()))).collect()
                        }
                        ImportKind::Namespace => imp
                            .path
                            .segments
                            .last()
                            .map(|s| (s.to_string(), None))
                            .into_iter()
                            .collect(),
                        ImportKind::Aliased(alias) => vec![(alias.to_string(), None)],
                        ImportKind::Default(_) => Vec::new(),
                    };
                    for (name, original) in bound {
                        self.sibling_names.insert(
                            (module_path.to_string(), name),
                            SiblingName::Imported(SiblingImport {
                                module: target.clone(),
                                original,
                            }),
                        );
                    }
                }
                Decl::Interface(i) => {
                    self.sibling_names.insert(
                        (module_path.to_string(), i.name.to_string()),
                        SiblingName::Interface,
                    );
                }
                Decl::Const(c) if c.ty.is_none() => {
                    self.sibling_names.insert(
                        (module_path.to_string(), c.name.to_string()),
                        SiblingName::UnannotatedConst,
                    );
                }
                Decl::Type(td) if !td.is_public => {
                    self.sibling_names.insert(
                        (module_path.to_string(), td.name.to_string()),
                        SiblingName::Private,
                    );
                }
                Decl::Type(td) if !td.generics.is_empty() => {
                    let kind = match td.body {
                        TypeExpr::Union { .. } => Some(SiblingName::GenericUnion),
                        TypeExpr::Record { .. } => Some(SiblingName::GenericRecord),
                        _ => None,
                    };
                    if let Some(kind) = kind {
                        self.sibling_names
                            .insert((module_path.to_string(), td.name.to_string()), kind);
                    }
                }
                // Only an exported, non-generic type is a descriptor question
                // for a sibling: a generic one threads checkers instead, and
                // a private one cannot be named from outside.
                Decl::Type(td) if td.is_public && td.generics.is_empty() => {
                    if emits_plain_descriptor(td) {
                        self.plain_descriptors
                            .insert((module_path.to_string(), td.name.to_string()));
                    } else {
                        self.descriptorless_aliases.insert(
                            (module_path.to_string(), td.name.to_string()),
                            td.body.clone(),
                        );
                    }
                }
                _ => {}
            }
        }
    }

    /// The context for emitting the module at `module_path`, reading the
    /// project's declarations through `decls`: the resolver the checker ran
    /// that module with, or [`NoDecls`] on a surface that holds one module.
    pub fn emit_context<'a>(
        &'a self,
        module_path: &'a str,
        decls: &'a dyn DeclTyResolver,
    ) -> EmitContext<'a> {
        EmitContext {
            module_path,
            project_modules: &self.project_modules,
            plain_descriptors: &self.plain_descriptors,
            descriptorless_aliases: &self.descriptorless_aliases,
            decls,
            descriptor_walks: &self.descriptor_walks,
            sibling_names: &self.sibling_names,
        }
    }

    /// Every module path scanned, which is the project's module set.
    pub fn project_modules(&self) -> &std::collections::BTreeSet<String> {
        &self.project_modules
    }

    /// Whether any scanned module names `module_path` in an `import`. Backs the
    /// G124 reachability lint, which is project-wide and so cannot live inside
    /// a module-local lint pass.
    pub fn is_imported_anywhere(&self, module_path: &str) -> bool {
        self.imported_module_paths.contains(module_path)
    }
}

/// Emit a whole module to a TypeScript source string. `resolved` and `types`
/// are the resolution and type-inference results for `module`; the emitter
/// consults them where lowering needs the scrutinee's type (e.g. to tell a
/// bare-identifier variant arm from a binding). `ctx` carries the project
/// module set so cross-module imports emit resolvable specifiers.
pub fn emit_module(
    module: &Module,
    resolved: &ResolvedModule,
    types: &TypeMap,
    prelude: &Prelude,
    ctx: EmitContext,
) -> Result<String, EmitError> {
    emit_module_with(module, resolved, types, prelude, ctx, false).map(|o| o.ts)
}

/// Which `EMITTER_GLOBALS` this module shadows with a top-level declaration.
///
/// Covers every name that reaches the emitted module's top level: a `fn`,
/// `type`, `const` or `component`, and a tagged union's variant constructors,
/// which are emitted as top-level `const`/`function` declarations of their own.
fn shadowed_globals_of(module: &Module) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut note = |name: &str| {
        if EMITTER_GLOBALS.contains(&name) {
            out.insert(name.to_string());
        }
    };
    for item in &module.items {
        match item {
            Decl::Fn(f) => note(f.name.as_ref()),
            Decl::Const(c) => note(c.name.as_ref()),
            Decl::Component(c) => note(c.name.as_ref()),
            Decl::Type(td) => {
                note(td.name.as_ref());
                if let TypeExpr::Union { variants, .. } = &td.body {
                    for v in variants {
                        note(v.name.as_ref());
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Which `CAPTURED_PRELUDE` types this module's top-level scope binds a name
/// of its own for, so the emitter's references to the prelude type must use
/// the `__Glyph` spelling.
///
/// Every binding that puts the name in scope where the emitter writes it
/// counts: a `fn`, `type`, `interface`, `const` or `component`, a tagged
/// union's variant, an import binding of any form (`import std/schema { Issue
/// }` names the prelude type itself, and capturing it is harmless), and a type
/// parameter of a top-level `type`, since a generic descriptor's `parse` is
/// written inside that parameter's scope. A module that binds none of them
/// emits exactly what it emitted before.
fn captured_prelude_of(module: &Module) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut note = |name: &str| {
        if CAPTURED_PRELUDE.contains(&name) {
            out.insert(name.to_string());
        }
    };
    for item in &module.items {
        match item {
            Decl::Fn(f) => note(f.name.as_ref()),
            Decl::Const(c) => note(c.name.as_ref()),
            Decl::Component(c) => note(c.name.as_ref()),
            Decl::Interface(i) => note(i.name.as_ref()),
            Decl::Type(td) => {
                note(td.name.as_ref());
                for g in &td.generics {
                    note(g.name.as_ref());
                }
                if let TypeExpr::Union { variants, .. } = &td.body {
                    for v in variants {
                        note(v.name.as_ref());
                    }
                }
            }
            Decl::Import(imp) => match &imp.kind {
                ImportKind::Namespace => {
                    if let Some(last) = imp.path.segments.last() {
                        note(last.as_ref());
                    }
                }
                ImportKind::Named(names) => {
                    for n in names {
                        note(n.as_ref());
                    }
                }
                ImportKind::Aliased(alias) => note(alias.as_ref()),
                ImportKind::Default(local) => note(local.as_ref()),
            },
        }
    }
    out
}

/// What a source-map range was emitted from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MappedKind {
    /// A whole top-level declaration.
    Decl,
    /// One statement, at any depth, including inside a lambda or a
    /// value-position `match`.
    Stmt,
    /// One expression, at any depth.
    Expr,
}

/// One entry of the source map: the byte range `start..end` of the emitted
/// TypeScript came from the Glyph `span`.
///
/// Ranges nest the way the syntax does (an argument's range sits inside its
/// call's, a call's inside its statement's), so a `.ts` position is attributed
/// to the innermost range that contains it, which is the smallest piece of
/// Glyph that produced the code `tsc` is complaining about (G285).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MappedRange {
    pub start: usize,
    pub end: usize,
    pub span: Span,
    pub kind: MappedKind,
}

/// The emitted TypeScript plus a source map back to Glyph spans, for
/// remapping `tsc` diagnostics onto the original `.glyph` source and for the
/// v3 `.ts.map` sidecar.
pub struct EmitOutput {
    pub ts: String,
    /// Every declaration, statement and expression the emitter rendered,
    /// sorted by `start`, and for an equal `start` the enclosing range first.
    pub source_map: Vec<MappedRange>,
}

/// Like [`emit_module`], but also returns the source map (see [`EmitOutput`]).
/// The TypeScript is byte-for-byte what [`emit_module`] returns.
pub fn emit_module_mapped(
    module: &Module,
    resolved: &ResolvedModule,
    types: &TypeMap,
    prelude: &Prelude,
    ctx: EmitContext,
) -> Result<EmitOutput, EmitError> {
    emit_module_with(module, resolved, types, prelude, ctx, true)
}

fn emit_module_with(
    module: &Module,
    resolved: &ResolvedModule,
    types: &TypeMap,
    prelude: &Prelude,
    ctx: EmitContext,
    mapped: bool,
) -> Result<EmitOutput, EmitError> {
    // A binding read in its own temporal dead zone is emitted under a name of
    // its own (G927); a module with none is emitted from the tree as parsed.
    let renamed = shadow::rename_dead_zone_bindings(module, resolved);
    let module = renamed.as_ref().unwrap_or(module);
    let mut e = Emitter::new(module, resolved, types, prelude, ctx, mapped);
    e.emit_module()?;
    Ok(match &e.marks {
        Some(marks) => {
            let (ts, source_map) = strip_marks(&e.out, &marks.borrow());
            EmitOutput { ts, source_map }
        }
        None => EmitOutput {
            ts: e.out,
            source_map: Vec::new(),
        },
    })
}

impl<'a> Emitter<'a> {
    /// A top-level emitter for `module`, with nothing written yet. `mapped`
    /// asks for source-map markers; without it none are written.
    fn new(
        module: &'a Module,
        resolved: &'a ResolvedModule,
        types: &'a TypeMap,
        prelude: &'a Prelude,
        ctx: EmitContext<'a>,
        mapped: bool,
    ) -> Self {
        let shadowed = Rc::new(shadowed_globals_of(module));
        let captured_prelude = Rc::new(captured_prelude_of(module));
        let lowerer = Lowerer::new(resolved, prelude);
        Emitter {
            out: String::new(),
            indent: 0,
            tmp_counter: 0,
            used_try: Rc::new(Cell::new(false)),
            used_schema: Rc::new(Cell::new(false)),
            used_result: Rc::new(Cell::new(false)),
            used_infer_output: Rc::new(Cell::new(false)),
            used_json_parse_with: Rc::new(Cell::new(false)),
            used_sibling_namespaces: Rc::new(RefCell::new(BTreeSet::new())),
            used_react: Rc::new(Cell::new(false)),
            used_jsx: Rc::new(Cell::new(false)),
            shadowed_globals: shadowed,
            captured_prelude,
            desc_param_guards: RefCell::new(Vec::new()),
            check_depth: RefCell::new(Depth::root()),
            depth_throws: Cell::new(false),
            used_depth_names: Rc::new(RefCell::new(BTreeSet::new())),
            assign_target: RefCell::new(None),
            return_cast: None,
            emit_export: "export ",
            loop_labels: Vec::new(),
            expression_assigned: Rc::new(OnceCell::new()),
            held_lambda_any: false,
            module,
            resolved,
            prelude,
            lowerer,
            types,
            synth_types: Rc::new(RefCell::new(IndexMap::new())),
            synth_bindings: Rc::new(RefCell::new(IndexSet::new())),
            delegations: RefCell::new(None),
            generic_applications: RefCell::new(None),
            expanding_sibling_aliases: RefCell::new(Vec::new()),
            following_sibling_imports: RefCell::new(Vec::new()),
            judging_generic_records: RefCell::new(Vec::new()),
            key_leaves: RefCell::new(None),
            key_param_uses: RefCell::new(None),
            marks: mapped.then(|| Rc::new(RefCell::new(Vec::new()))),
            ctx,
        }
    }
}

// ---------------------------------------------------------------------------
// Source-map markers (G285)
// ---------------------------------------------------------------------------
//
// The emitter builds most of its output by composing strings: `expr` returns
// a `String`, and a lambda body or a value-position `match` is rendered by a
// sub-emitter into its own buffer and spliced in. A byte offset taken while a
// piece is being built means nothing in the final file, which is why the map
// used to stop at top-level statements and a `tsc` error in one argument was
// reported against the whole `let`.
//
// So the offsets are not taken while building. Each mapped piece is wrapped in
// an open and a close marker carrying an index into a table of spans, the
// markers travel with the text through every `format!` and splice, and one
// pass over the finished module removes them and records where each piece
// landed. The markers are code points from Supplementary Private Use Area-B,
// which no emitted construct produces: the string and template escapers write
// any such character from a user's literal as a `\u{...}` escape, and raw
// `extern_ts` text gets the same treatment, so the only plane-16 characters in
// the buffer are the emitter's own.

/// The span and kind of each marker id, shared by an emitter and its
/// sub-emitters.
type MarkTable = Rc<RefCell<Vec<(Span, MappedKind)>>>;

/// Opens a mapped range; followed by two id digits.
const MARK_OPEN: char = '\u{10FFFA}';
/// Closes a mapped range; followed by the same two id digits.
const MARK_CLOSE: char = '\u{10FFFB}';
/// The first id digit code point. Digits are `MARK_DIGIT0 ..
/// MARK_DIGIT0 + MARK_RADIX`.
const MARK_DIGIT0: u32 = 0x10_0000;
const MARK_RADIX: u32 = 4096;
/// Two digits address this many ranges per module. A module past it keeps
/// the ranges it has and maps the rest to their enclosing range.
const MARK_CAPACITY: usize = (MARK_RADIX * MARK_RADIX) as usize;

/// Whether `c` is in the plane the markers are drawn from. Every such
/// character from user text is escaped before it reaches the buffer, so the
/// strip pass never mistakes one for a marker.
fn is_marker_plane(c: char) -> bool {
    (c as u32) >= MARK_DIGIT0
}

fn push_marker(out: &mut String, delim: char, id: u32) {
    out.push(delim);
    for d in [id / MARK_RADIX, id % MARK_RADIX] {
        out.push(char::from_u32(MARK_DIGIT0 + d).expect("plane-16 code point"));
    }
}

fn marker_digit(c: char) -> Option<u32> {
    let v = (c as u32).checked_sub(MARK_DIGIT0)?;
    (v < MARK_RADIX).then_some(v)
}

/// Text with every marker removed. For the places that put emitted code into
/// a message string rather than into the program (a refinement's rejection
/// text quotes its predicate), where the markers would otherwise be escaped
/// into the message as `\u{...}` noise.
fn unmarked(s: &str) -> String {
    strip_marks(s, &[]).0
}

/// Remove the markers from `marked` and return the clean text with the range
/// each marked piece occupies in it. `marks[id]` is the span and kind the
/// emitter recorded for marker `id`; a marker whose id is not in the table is
/// removed without recording anything, which is how [`unmarked`] works.
fn strip_marks(marked: &str, marks: &[(Span, MappedKind)]) -> (String, Vec<MappedRange>) {
    let mut out = String::with_capacity(marked.len());
    let mut ranges: Vec<MappedRange> = Vec::new();
    // Open markers waiting for their close: (id, offset in `out`).
    let mut open: Vec<(u32, usize)> = Vec::new();
    let mut it = marked.chars();
    while let Some(c) = it.next() {
        if c != MARK_OPEN && c != MARK_CLOSE {
            out.push(c);
            continue;
        }
        let rest = it.clone();
        let id = match (it.next().and_then(marker_digit), it.next().and_then(marker_digit)) {
            (Some(hi), Some(lo)) => hi * MARK_RADIX + lo,
            _ => {
                // Not a marker the emitter wrote. Unreachable while the
                // escapers hold, and kept as text rather than dropped if not.
                it = rest;
                out.push(c);
                continue;
            }
        };
        if c == MARK_OPEN {
            open.push((id, out.len()));
            continue;
        }
        // A close pairs with the innermost open of the same id. Markers are
        // written in pairs around a finished piece, so that is the top of the
        // stack; searching down is only defensive.
        if let Some(at) = open.iter().rposition(|(o, _)| *o == id) {
            let (_, start) = open[at];
            open.truncate(at);
            if let Some(&(span, kind)) = marks.get(id as usize) {
                ranges.push(MappedRange {
                    start,
                    end: out.len(),
                    span,
                    kind,
                });
            }
        }
    }
    ranges.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    (out, ranges)
}

/// What a type expression stands for, as far as a runtime check is decided:
/// the prelude's own types, which the emitter checks by their runtime shape,
/// and everything else, which is checked by name (a descriptor), by structure
/// (an inline record, a function), or not at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TypeShape {
    /// The prelude's `unknown`: every value satisfies it.
    UnknownTop,
    /// The prelude's `int`: a whole `number` (D31).
    Int,
    /// A primitive checked by `typeof`, carrying the JS `typeof` string.
    Typeof(&'static str),
    /// The prelude's `Array<T>`.
    Array,
    /// The prelude's `Nullable<T>` (D45).
    Nullable,
    /// The prelude's `Option<T>`.
    Option,
    /// The prelude's `Record<K, V>`.
    Record,
    /// Anything else: a declared or imported name, a type parameter, a user
    /// application (a user's own `Option<T>` included), a function type, an
    /// inline record, a literal union.
    Other,
}

/// Where a `TypeExpr` handed to a runtime-check builder was written, which
/// decides what its shape is read from and what scope its names are in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin<'s> {
    /// This module. Its names resolve in `self.resolved`, so the shape is the
    /// checker's: the resolution of a bare name, and of an application's
    /// base. A user's `type Option<T>` resolves to the module and is
    /// `Other`, so it receives its own descriptor's check and not the
    /// prelude's (G213).
    Local,
    /// A sibling module's exported body, out of `descriptorless_aliases`. Its
    /// spans index the sibling's file, so this module's resolutions must not
    /// be consulted for it, and its shape is read from the spelling, as every
    /// leaf was before. The export-lowered `Ty` cannot stand in: it maps
    /// `int` and `bigint` to `number`, and the integer check would be lost.
    /// A sibling that shadows a prelude name is the edge this leaves.
    ///
    /// Carries the sibling's module path, because a name in the body is a
    /// name in that module's scope: `pub type Rows = Array<User>` means the
    /// sibling's `User`, which this module may not import, or may declare a
    /// different record under.
    Sibling(&'s str),
}

/// A generic record being judged field by field: its `(module path, name)`
/// and its type parameters.
type JudgedGeneric = ((String, String), Vec<String>);

struct Emitter<'a> {
    out: String,
    indent: usize,
    /// Counter for synthesized scrutinee temporaries (`__m0`, `__m1`, ...), so
    /// two `match` statements in one function body don't redeclare the name.
    tmp_counter: usize,
    /// Set once any `?` is lowered (including inside a lambda or value-position
    /// match rendered by a sub-emitter), so the module gets the generated `Err`
    /// import the re-wrap needs. Shared across the main emitter and every
    /// sub-emitter via the `Rc<Cell>`.
    used_try: Rc<Cell<bool>>,
    /// Set once any record descriptor is emitted, so the module gets the
    /// generated `schema` factory import its `T.schema` member needs.
    used_schema: Rc<Cell<bool>>,
    /// Set once any descriptor's `parse` is emitted, so the module gets the
    /// `Ok`/`Err` constructors and the `Result` type its return needs. Merged
    /// with `used_try` into one `std/result` import line, since both bind
    /// `__glyph_err` and two declarations of it would collide.
    used_result: Rc<Cell<bool>>,
    /// Set once `infer_output<S>` (D28) is rendered anywhere, so the module gets
    /// the one injected mapped-type alias (`__GlyphInferOutput`) it lowers to.
    /// Shared across sub-emitters via the `Rc<Cell>` like the flags above.
    used_infer_output: Rc<Cell<bool>>,
    /// Set once a named-import `parse<T>(text)` from `std/json` is rewritten
    /// to validate, so the module gets the hidden `parse_with` import the
    /// rewrite calls ([`JSON_PARSE_WITH`]). Shared with sub-emitters.
    used_json_parse_with: Rc<Cell<bool>>,
    /// The project modules whose descriptors a runtime check reaches through
    /// a hidden namespace import ([`SIBLING_NAMESPACE_PREFIX`]), because an
    /// imported alias's body names a record of its own module. Shared with
    /// sub-emitters like the flags above.
    used_sibling_namespaces: Rc<RefCell<BTreeSet<String>>>,
    /// Set once the output names the `React` namespace: a fragment (whose tag
    /// is `React.Fragment`) or the prelude `Component` type (which lowers to
    /// `React.ReactNode`). The module then gets the namespace import.
    /// A `component` declaration sets it too, before its body is emitted.
    used_react: Rc<Cell<bool>>,
    /// Set once the output renders an element, so it calls `__glyph_el` or
    /// `__glyph_els` (D86). The module then imports them from the internal
    /// runtime module `internal/react`.
    used_jsx: Rc<Cell<bool>>,
    /// The `EMITTER_GLOBALS` this module shadows with a top-level declaration.
    /// Empty for almost every module, which is why the capture is conditional:
    /// a module that shadows nothing emits exactly what it emitted before.
    shadowed_globals: Rc<BTreeSet<String>>,
    /// The `CAPTURED_PRELUDE` types this module binds a name of its own for
    /// (G644). Empty for almost every module, whose output is then unchanged.
    captured_prelude: Rc<BTreeSet<String>>,
    /// Type-parameter guard bindings in scope while a *generic* record
    /// descriptor's field checks are generated: `(param name, guard var)` pairs
    /// such as `("T", "__is_T")`. A field typed `T` is validated by calling its
    /// threaded checker instead of a presence check. Empty for non-generic
    /// descriptors (the common case), so their emission is unchanged.
    desc_param_guards: RefCell<Vec<(String, String)>>,
    /// The depth (D50) of the value at the access whose check is being built:
    /// the root of an `is` pattern or `json.parse` document is depth 1, a
    /// descriptor's own value is its `__d` parameter, a checker's value its
    /// `__cd`. A container's parts are built one deeper.
    check_depth: RefCell<Depth>,
    /// Set when a check built since the last reset can throw the depth
    /// sentinel (it enters a container at a depth not known statically, or
    /// calls a descriptor's internal check or a threaded checker), so the
    /// public site holding it must catch the sentinel.
    depth_throws: Cell<bool>,
    /// The depth-limit names of `internal/depth` (D50) this module's output calls,
    /// imported under their `__glyph_` aliases. Shared with sub-emitters.
    used_depth_names: Rc<RefCell<BTreeSet<&'static str>>>,
    /// The binding a value-position `match` lowered as a statement `switch`
    /// assigns to (`ArmTerm::Assign`). Set only while such a `switch` is emitted
    /// (save/restore around it), so its value arms assign the binding and its
    /// `return` arms still return from the function.
    assign_target: RefCell<Option<String>>,
    /// The declared return type (rendered) the current function's `return`
    /// values must be cast to, set only when that type mentions `infer_output<S>`
    /// (D28) — a combinator asserting a dynamically-built value matches the
    /// shape-derived type. `None` otherwise (every honest generic return is
    /// cast-free), and reset for lambdas and value-position match IIFEs (their
    /// returns are not the enclosing function's return).
    return_cast: Option<String>,
    /// The export prefix for the declaration currently being emitted: `"export "`
    /// when the decl is `pub` (or is `fn main`, always exported), `""` otherwise
    /// (0.1.16 module-private-by-default). Set per top-level decl and read by
    /// every sub-emit (the type alias, its runtime descriptor, union variant
    /// constructors) so a private type's descriptor and constructors are private
    /// too.
    emit_export: &'static str,
    /// Stack of enclosing loops, innermost last. Each entry is the loop's TS
    /// label when it needs one (a `break`/`continue` buried in a `match` arm,
    /// which lowers to a `switch` that would otherwise capture the jump), or
    /// `None` when a plain unlabeled jump suffices. `break`/`continue`
    /// statements read the top entry. A sub-emitter starts empty: a `break`
    /// inside a lambda or value-position match cannot target an outer loop.
    loop_labels: Vec<Option<String>>,
    /// The locals `assigned_in_expression` answers from, walked for on its
    /// first question. Shared with sub-emitters.
    expression_assigned: Rc<OnceCell<IndexSet<u32>>>,
    /// Set while `settle_in_place` writes the held copy of an operand: a
    /// lambda parameter written without a type is annotated `any` there,
    /// because the held `const` has no place to type it. The copy left in
    /// place, in the branch that never runs, carries the checked types.
    /// Inherited by sub-emitters, so a nested lambda is annotated too.
    held_lambda_any: bool,
    module: &'a Module,
    resolved: &'a ResolvedModule,
    /// The prelude symbol table, used to resolve a `ResolvedRef::Prelude(id)`
    /// back to its name so the emitter can inject `import`s for the prelude
    /// tagged-union values/types a module references without an explicit import.
    prelude: &'a Prelude,
    /// The checker's `TypeExpr -> Ty` lowering over this module's resolutions
    /// and the project's declarations, built the way the checker builds its
    /// own. A type the emitter reads is then the type the checker read: the
    /// alias chain (`resolve_alias_chain`) and the declaration lookup
    /// (`direct_type_decl`) take a `Ty` this produces, so no walk of this
    /// module's items decides what a name stands for (G214).
    lowerer: Lowerer<'a>,
    types: &'a TypeMap,
    /// Types of synthesized scrutinee temporaries the `TypeMap` doesn't know
    /// about — keyed by temp name (`__p1`). `degroup_nested_arms` records the
    /// payload type of each grouping temp here so the inner `match` that
    /// dispatches it knows whether a variant's payload is a record (bind the
    /// whole object) or a single value (bind `.value`). Shared with
    /// sub-emitters so a value-position inner match still sees it.
    synth_types: Rc<RefCell<IndexMap<String, Ty>>>,
    /// The `(name, span)` of every pattern node this emitter invented: the
    /// `__pN` binding `degroup_nested_arms` writes as a grouping arm's payload
    /// argument. The checker never walked these, so its classification table
    /// has no entry for them, and none is needed: the emitter made each one
    /// as a binding, and that is the emitter's own fact to answer when the
    /// nested-constructor gate re-runs over the rewritten arms. Keyed by name
    /// and span together: the node carries its arm's whole span, which no
    /// pattern the author wrote can have. Shared with sub-emitters as
    /// `synth_types` is.
    synth_bindings: Rc<RefCell<IndexSet<(String, Span)>>>,
    /// While `field_check_delegations` runs, the `(module path, type name)` of
    /// every record descriptor the field check being built calls. `None`
    /// otherwise. Recorded by `field_check_in` at the point it writes the
    /// `T.is(..)` call, so the records E0304 follows are exactly the ones the
    /// emitted check trusts, never a second reading of the type.
    delegations: RefCell<Option<Vec<(String, String)>>>,
    /// While a judged check runs ([`Self::field_check_judged`]) or a walk is
    /// recorded ([`Self::field_check_collected`]), every generic record the
    /// check being built calls the descriptor of. `None` otherwise. Recorded
    /// where `field_check_in` writes the `G.is(..)` call, like `delegations`,
    /// so the generics judged are the ones the emitted check trusts, and the
    /// check itself is written as before: only the verdict reads this.
    generic_applications: RefCell<Option<Vec<GenericApplication>>>,
    /// The sibling aliases whose bodies `field_check_in` is expanding, so a
    /// recursive one (`pub type L = Array<L>`) ends as unverifiable rather
    /// than expanding forever.
    expanding_sibling_aliases: RefCell<Vec<(String, String)>>,
    /// The `(module, name)` hops from a sibling's import binding into the
    /// module it imports from, being followed while a sibling alias's body
    /// is read ([`Self::follow_sibling_import`]).
    following_sibling_imports: RefCell<Vec<(String, String)>>,
    /// The generic records being judged field by field, with their type
    /// parameters ([`Self::generic_record_unchecked_field`]).
    judging_generic_records: RefCell<Vec<JudgedGeneric>>,
    /// While [`Self::record_key_check`] builds the check of a `Record`'s key
    /// type, each leaf `field_check_in` reached at the key's access
    /// ([`KEY_ACCESS`]), with the check it wrote there. `None` otherwise. The
    /// key's domain is the leaf whose check is the whole check, so what is
    /// classified is what the field check resolved, never a second reading
    /// of the type (G367).
    key_leaves: RefCell<Option<Vec<(String, KeyLeaf)>>>,
    /// While a generic record's walk is recorded ([`Self::generic_walk`]),
    /// the type parameters of that generic a `Record` in the field being
    /// walked is keyed by. `None` otherwise.
    key_param_uses: RefCell<Option<Vec<String>>>,
    /// The span table the source-map markers index (see "Source-map markers"
    /// above `strip_marks`). Shared with every sub-emitter, so a statement in
    /// a lambda body gets a marker that survives the splice into the parent.
    /// `None` when the caller wants no map, which emits no markers at all.
    marks: Option<MarkTable>,
    /// Project context for resolving cross-module import specifiers.
    ctx: EmitContext<'a>,
}

/// What a two-binding `for` is iterating, as far as the type checker settled it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IterShape {
    /// The prelude `Array<T>`: pairs are `it.entries()`, index is a number.
    Array,
    /// A record or map-like object: pairs are `Object.entries(it)`, key is a string.
    Record,
    /// Not settled statically. Decided at run time rather than guessed, because
    /// guessing wrong changes what the program computes.
    Unknown,
    /// A declared `unknown`: decided at run time like `Unknown`, and the pair
    /// is handed to `tsc` as `[unknown, unknown]`, the type the checker gives
    /// both bindings, so `let s: string = i` is refused there too. The
    /// helper's own declaration says `any`, which would let it through
    /// (record 146).
    DeclaredUnknown,
}

/// The two bounds of a `for` that walks `array.range(..)` directly.
struct CountingRange {
    start: String,
    end: String,
}

impl<'a> Emitter<'a> {
    /// How this module must spell a JavaScript global the emitter writes.
    ///
    /// `Error` normally, `__glyph_Error` in a module that declares its own
    /// `Error`. Every emitter-internal reference goes through here, so adding a
    /// new global reference without adding it to `EMITTER_GLOBALS` is caught by
    /// the drift test rather than by a user whose type is named `Number`.
    fn g(&self, name: &str) -> String {
        if self.shadowed_globals.contains(name) {
            global_alias(name)
        } else {
            name.to_string()
        }
    }

    /// How this module must spell an ambient prelude type the emitter writes
    /// on its own initiative (G644).
    ///
    /// `Issue` normally, `__GlyphIssue` in a module that binds its own `Issue`,
    /// where a bare `Issue` would name the author's type. Every
    /// emitter-internal reference goes through here; the resolver's drift test
    /// fails on one written as literal text.
    fn p(&self, name: &str) -> String {
        if self.captured_prelude.contains(name) {
            prelude_alias(name)
        } else {
            name.to_string()
        }
    }

    /// A fresh sub-emitter at the given indent, inheriting the temporary
    /// counter so synthesized names don't repeat. Used to render a lambda body
    /// or a value-position `match` into its own string before splicing it in.
    fn sub(&self, indent: usize) -> Emitter<'a> {
        Emitter {
            out: String::new(),
            indent,
            tmp_counter: self.tmp_counter,
            used_try: Rc::clone(&self.used_try),
            used_schema: Rc::clone(&self.used_schema),
            used_result: Rc::clone(&self.used_result),
            used_infer_output: Rc::clone(&self.used_infer_output),
            used_json_parse_with: Rc::clone(&self.used_json_parse_with),
            used_sibling_namespaces: Rc::clone(&self.used_sibling_namespaces),
            used_react: Rc::clone(&self.used_react),
            used_jsx: Rc::clone(&self.used_jsx),
            shadowed_globals: Rc::clone(&self.shadowed_globals),
            captured_prelude: Rc::clone(&self.captured_prelude),
            // Descriptor field checks are generated on the main emitter, never a
            // sub-emitter (lambda/IIFE) body, so a sub starts with no guards.
            desc_param_guards: RefCell::new(Vec::new()),
            check_depth: RefCell::new(Depth::root()),
            depth_throws: Cell::new(false),
            used_depth_names: Rc::clone(&self.used_depth_names),
            assign_target: RefCell::new(None),
            // A sub-emitter (lambda body, value-position match IIFE) does not
            // inherit the function's return cast; its returns are not the
            // function's. `emit_fn_block` sets it from the lambda's own type.
            return_cast: None,
            // Inherit the enclosing decl's export prefix (a lambda body rendered
            // by a sub-emitter belongs to the same decl).
            emit_export: self.emit_export,
            // A sub-emitter is a fresh function scope: an inner `break`/
            // `continue` cannot reach a loop in the enclosing emitter.
            loop_labels: Vec::new(),
            expression_assigned: Rc::clone(&self.expression_assigned),
            held_lambda_any: self.held_lambda_any,
            module: self.module,
            resolved: self.resolved,
            prelude: self.prelude,
            lowerer: Lowerer::new(self.resolved, self.prelude),
            types: self.types,
            synth_types: Rc::clone(&self.synth_types),
            synth_bindings: Rc::clone(&self.synth_bindings),
            delegations: RefCell::new(None),
            generic_applications: RefCell::new(None),
            expanding_sibling_aliases: RefCell::new(Vec::new()),
            following_sibling_imports: RefCell::new(Vec::new()),
            judging_generic_records: RefCell::new(Vec::new()),
            key_leaves: RefCell::new(None),
            key_param_uses: RefCell::new(None),
            // The same table: a sub-emitter's markers travel inside its
            // output when it is spliced into the parent, and the final strip
            // pass places them in the finished file.
            marks: self.marks.clone(),
            ctx: self.ctx,
        }
    }

    fn pad(&mut self) {
        for _ in 0..self.indent {
            self.out.push_str("  ");
        }
    }

    /// Write an indented line plus a trailing newline.
    fn line(&mut self, s: &str) {
        self.pad();
        self.out.push_str(s);
        self.out.push('\n');
    }

    /// Emit `return <value>;`, appending the function's generic return cast
    /// (`as RetType`) when one is in effect (see `return_cast`).
    fn emit_return(&mut self, value: &str) {
        match self.return_cast.clone() {
            Some(c) => self.line(&format!("return {value} as {c};")),
            None => self.line(&format!("return {value};")),
        }
    }

    // ----- declarations -----

    fn emit_module(&mut self) -> Result<(), EmitError> {
        // Copy the `&Module` reference (references are `Copy`) so iterating it
        // doesn't borrow `self` across the `&mut self` emit calls.
        let module = self.module;
        // A `component` lowers to a React function component, so a module that
        // declares one imports the React namespace whatever its body writes.
        if module
            .items
            .iter()
            .any(|d| matches!(d, Decl::Component(_)))
        {
            self.used_react.set(true);
        }
        for (i, decl) in module.items.iter().enumerate() {
            if i > 0 {
                self.out.push('\n');
            }
            self.emit_decl(decl)?;
        }
        // Source-map offsets were recorded during body emission. The imports
        // below are prepended with `insert_str(0, ...)`, shifting the body; note
        // the body length now so the offsets can be corrected afterward.
        let body_len = self.out.len();
        // A fragment lowers to `React.Fragment` and the prelude `Component` to
        // `React.ReactNode`, both of which need the React namespace in scope.
        // The Glyph source imports named hooks from `react` but not React
        // itself, so the namespace import is added here, and an element's
        // constructors from the internal runtime module beneath it. They are
        // inserted first so they land last, directly above the module's own
        // declarations.
        if self.used_jsx.get() {
            let spec = runtime_specifier(self.ctx.module_path, "internal/react");
            self.out.insert_str(
                0,
                &format!("import {{ {JSX_EL}, {JSX_ELS} }} from \"{spec}\";\n\n"),
            );
        }
        if self.used_react.get() {
            self.out.insert_str(0, "import * as React from \"react\";\n\n");
        }
        // A module that referenced a prelude tagged-union value/type
        // (`Ok`/`Err`/`Result`, `Some`/`None`/`Option`) without an explicit
        // import still needs the runtime `import` in the emitted TS — the
        // prelude makes the name resolve, but `tsc`/`tsx` need the binding.
        // Inserted before the schema/try imports below so those end up first.
        let prelude_header = self.prelude_import_header();
        if !prelude_header.is_empty() {
            self.out.insert_str(0, &prelude_header);
        }
        // A module that emitted any record descriptor needs the `schema`
        // factory for its `T.schema` member; and a module that lowered any `?`
        // re-wraps the propagated error with the prelude `Err`. Prepend the
        // (aliased) imports now that emission has set the flags. `?`'s import is
        // inserted last so it ends up first.
        // The one mapped-type alias `infer_output<S>` (D28) lowers to. It matches
        // each field structurally by its `parse` signature and reads the `Ok`
        // payload out of the parse result's wire form, so it depends on no
        // in-scope type name. `tsc` reduces `__GlyphInferOutput<Shape>` at each
        // call site; unused when no `infer_output` was rendered.
        // A module that shadows a global the emitter depends on captures the
        // real one first, so the author keeps the name and the compiler keeps
        // the global. `globalThis` is what makes this work: by the time these
        // run, the module's own `Error` is hoisted and a bare `Error` would
        // already mean the user's.
        if !self.shadowed_globals.is_empty() {
            let mut captures = String::new();
            for name in self.shadowed_globals.iter() {
                let alias = global_alias(name);
                // `Array` and `Promise` are written in type position too, and a
                // `const` is not a type. Each gets a type alias as well.
                if name == "Array" || name == "Promise" {
                    captures.push_str(&format!(
                        "type {alias}<T> = globalThis.{name}<T>;\n"
                    ));
                }
                captures.push_str(&format!("const {alias} = globalThis.{name};\n"));
            }
            captures.push('\n');
            self.out.insert_str(0, &captures);
        }
        if self.used_infer_output.get() {
            self.out.insert_str(
                0,
                &format!(
                    "type {INFER_OUTPUT_ALIAS}<S> = {{ [K in keyof S]: S[K] extends {{ parse(input: unknown): infer R }} ? (Extract<R, {{ tag: \"Ok\" }}> extends {{ value: infer V }} ? V : never) : never }};\n\n"
                ),
            );
        }
        // Inserted in reverse so the imports read in module order.
        for module in self.used_sibling_namespaces.borrow().iter().rev() {
            let spec = relative_specifier(self.ctx.module_path, module);
            let alias = sibling_namespace_alias(module);
            self.out
                .insert_str(0, &format!("import * as {alias} from \"{spec}\";\n\n"));
        }
        if self.used_json_parse_with.get() {
            let spec = runtime_specifier(self.ctx.module_path, "std/json");
            self.out.insert_str(
                0,
                &format!("import {{ parse_with as {JSON_PARSE_WITH} }} from \"{spec}\";\n\n"),
            );
        }
        let depth_names = self.used_depth_names.borrow();
        if !depth_names.is_empty() {
            // The depth helpers come from the internal runtime module, which
            // no Glyph program can import (D50), so no Glyph code can throw
            // the sentinel they catch.
            let spec = runtime_specifier(self.ctx.module_path, "internal/depth");
            let names: Vec<String> = depth_names
                .iter()
                .map(|name| format!("{name} as {DEPTH_ALIAS_PREFIX}{name}"))
                .collect();
            self.out.insert_str(
                0,
                &format!("import {{ {} }} from \"{spec}\";\n\n", names.join(", ")),
            );
        }
        drop(depth_names);
        if self.used_schema.get() {
            let spec = runtime_specifier(self.ctx.module_path, "std/schema");
            self.out.insert_str(
                0,
                &format!("import {{ schema as {SCHEMA_FACTORY} }} from \"{spec}\";\n\n"),
            );
        }
        // One `std/result` import covers both consumers: `?` needs `Err` to
        // re-wrap a propagated failure, and a descriptor's `parse` needs
        // `Ok`/`Err` plus the `Result` type to return. They share `__glyph_err`,
        // so emitting two lines would redeclare it; build the alias list from
        // both flags and emit a single line. The aliases are what let this
        // coexist with `prelude_import_header`'s unaliased
        // `import { Ok, Err, Result } from "std/result"` — two imports of the
        // same specifier with distinct locals are legal TypeScript.
        if self.used_try.get() || self.used_result.get() {
            let mut names: Vec<String> = Vec::new();
            if self.used_result.get() {
                names.push(format!("{RESULT_OK} as {OK_CTOR}"));
            }
            names.push(format!("{RESULT_ERR} as {ERR_CTOR}"));
            if self.used_result.get() {
                names.push(format!("type Result as {RESULT_TY}"));
            }
            let spec = runtime_specifier(self.ctx.module_path, "std/result");
            self.out.insert_str(
                0,
                &format!("import {{ {} }} from \"{spec}\";\n\n", names.join(", ")),
            );
        }
        // Every emitted module pulls in the runtime bootstrap for its side
        // effects, so the ambient `number`/`par`/`print` globals exist at run
        // time no matter which module an external bundler (Vite, esbuild) treats
        // as the entry. `glyph run` also installs them via its generated
        // entrypoint; the ESM loader dedups by resolved URL and the installs are
        // idempotent, so the redundancy is harmless. Inserted last so it lands
        // first, ahead of every other import.
        let bootstrap = bootstrap_specifier(self.ctx.module_path);
        self.out.insert_str(0, &format!("import \"{bootstrap}\";\n\n"));
        // No offset bookkeeping is needed for the prepended header: the
        // source map is read off the markers after emission, against the
        // finished text.
        let _ = body_len;
        Ok(())
    }

    /// Build the `import` lines for prelude tagged-union names this module
    /// references without an explicit import. Explicitly imported names resolve
    /// to a module symbol (not `ResolvedRef::Prelude`), so they are naturally
    /// excluded and never double-imported. Names are grouped per runtime module
    /// and sorted for deterministic output; empty when nothing is needed.
    fn prelude_import_header(&self) -> String {
        let mut result: BTreeSet<&'static str> = BTreeSet::new();
        let mut option: BTreeSet<&'static str> = BTreeSet::new();
        for (_, r) in self.resolved.resolutions.iter() {
            let ResolvedRef::Prelude(id) = r else { continue };
            let Some(sym) = self.prelude.table.get(id) else {
                continue;
            };
            match sym.name.as_ref() {
                "Result" => {
                    result.insert("Result");
                }
                "Ok" => {
                    result.insert("Ok");
                }
                "Err" => {
                    result.insert("Err");
                }
                "Option" => {
                    option.insert("Option");
                }
                "Some" => {
                    option.insert("Some");
                }
                "None" => {
                    option.insert("None");
                }
                _ => {}
            }
        }
        let mut out = String::new();
        for (names, module) in [(&result, "std/result"), (&option, "std/option")] {
            if !names.is_empty() {
                // `Result` and `Option` are `export type` in the runtime, so
                // they carry the inline `type` modifier here for the same
                // reason a written-out named import does: without it the name
                // survives type stripping and fails to link (G114). The
                // constructors are real values and stay bare.
                let list = names
                    .iter()
                    .map(|n| {
                        if glyph_resolver::is_stdlib_type_only(module, n) {
                            format!("type {n}")
                        } else {
                            (*n).to_string()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let spec = runtime_specifier(self.ctx.module_path, module);
                out.push_str(&format!("import {{ {list} }} from \"{spec}\";\n"));
            }
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out
    }

    /// Allocate a marker id for `span`, or `None` when no map is wanted or
    /// the module has used every id.
    fn mark_id(&self, span: Span, kind: MappedKind) -> Option<u32> {
        let marks = self.marks.as_ref()?;
        let mut marks = marks.borrow_mut();
        if marks.len() >= MARK_CAPACITY {
            return None;
        }
        marks.push((span, kind));
        Some((marks.len() - 1) as u32)
    }

    /// Wrap a rendered piece in the markers for `span`.
    fn wrap_mark(&self, s: String, span: Span, kind: MappedKind) -> String {
        let Some(id) = self.mark_id(span, kind) else {
            return s;
        };
        let mut out = String::with_capacity(s.len() + 24);
        push_marker(&mut out, MARK_OPEN, id);
        out.push_str(&s);
        push_marker(&mut out, MARK_CLOSE, id);
        out
    }

    /// Run `f`, which appends to `self.out`, with everything it appends
    /// marked as coming from `span`. Each declaration and each statement,
    /// including the tail statement of a block (G211), is emitted through
    /// here; a tail that delegates back to `emit_stmt` nests one statement
    /// range inside an identical one, which the innermost-range lookup
    /// treats as the same answer.
    fn marked(
        &mut self,
        span: Span,
        kind: MappedKind,
        f: impl FnOnce(&mut Self) -> Result<(), EmitError>,
    ) -> Result<(), EmitError> {
        let id = self.mark_id(span, kind);
        if let Some(id) = id {
            push_marker(&mut self.out, MARK_OPEN, id);
        }
        let result = f(self);
        if let Some(id) = id {
            push_marker(&mut self.out, MARK_CLOSE, id);
        }
        result
    }

    fn emit_decl(&mut self, decl: &Decl) -> Result<(), EmitError> {
        self.marked(decl.span(), MappedKind::Decl, |e| e.emit_decl_unmarked(decl))
    }

    fn emit_decl_unmarked(&mut self, decl: &Decl) -> Result<(), EmitError> {
        // 0.1.16: module-private by default. A decl is `export`ed only when `pub`
        // (or it is `fn main`, the entrypoint the runner imports). The prefix is
        // read by every sub-emit for this decl (descriptor, constructors).
        self.emit_export = if decl.is_public() { "export " } else { "" };
        let ex = self.emit_export;
        match decl {
            Decl::Import(im) => self.emit_import(im),
            Decl::Fn(f) => {
                let generics = self.generics(&f.generics)?;
                let params = self.params(&f.params)?;
                // Glyph's `async fn -> T` awaits to `T`; TS annotates the
                // wrapper, so the emitted return type is `Promise<T>`.
                let ret = match &f.return_ty {
                    Some(te) if f.is_async => format!(": {}<{}>", self.g("Promise"), self.ty(te)?),
                    Some(te) => format!(": {}", self.ty(te)?),
                    None => String::new(),
                };
                let prefix = if f.is_async {
                    format!("{ex}async function")
                } else {
                    format!("{ex}function")
                };
                self.pad();
                self.out
                    .push_str(&format!("{prefix} {}{generics}({params}){ret} ", f.name));
                let cast = self.fn_return_cast(&f.return_ty)?;
                self.emit_fn_block(&f.body, returns_value(&f.return_ty), cast)?;
                self.out.push('\n');
                Ok(())
            }
            Decl::Const(c) => {
                let ty = match &c.ty {
                    Some(te) => format!(": {}", self.ty(te)?),
                    None => String::new(),
                };
                let value = self.expr(&c.value)?;
                self.line(&format!("{ex}const {}{ty} = {value};", c.name));
                Ok(())
            }
            Decl::Interface(i) => self.emit_interface(i),
            Decl::Type(t) => {
                // D39 admits a `where` on a primitive base only, and the shape
                // that decides is the one the base resolves to, not the one it
                // is spelled as (G207). `type Positive = Rec where value.x > 0`
                // refines a record whenever `Rec` is one, exactly as the inline
                // spelling does; it used to fall through to the refinement path
                // and emit a working descriptor while the inline spelling was
                // refused. D46 makes the alias and the record one type, so the
                // two spellings are not allowed to disagree.
                if let Some(refusal) = self.refused_refinement_base(t) {
                    return Err(refusal);
                }
                if let TypeExpr::Union { variants, .. } = &t.body {
                    self.emit_union(&t.name, &t.generics, variants)?;
                    self.emit_alias_values(t);
                    return Ok(());
                }
                let generics = self.generics(&t.generics)?;
                let body = self.ty(&t.body)?;
                self.line(&format!("{ex}type {}{generics} = {body};", t.name));
                // Q8: a record type also emits a runtime descriptor whose `is`
                // predicate makes `is TypeName` checks work at runtime (no type
                // erasure). A generic record emits a checker-threaded descriptor
                // (its `is`/`parse` take one checker per type parameter).
                if let TypeExpr::Record { fields, .. } = &t.body {
                    let redact = glyph_ast::redact_fields(&t.annotations).unwrap_or_default();
                    let open = glyph_ast::is_open_record(&t.annotations);
                    self.emit_record_descriptor(&t.name, &t.generics, fields, &redact, open)?;
                } else if let Some(pred) = &t.refinement {
                    // D39: a refined primitive type gets a runtime descriptor whose
                    // `is`/`parse` run the base leaf-check AND the predicate, so a
                    // value that fails the predicate is rejected at the boundary.
                    self.emit_refinement_descriptor(&t.name, &t.body, pred)?;
                }
                self.emit_alias_values(t);
                self.emit_imported_alias_value(t);
                Ok(())
            }
            Decl::Component(c) => self.emit_component(c),
        }
    }

    /// Emit a structural interface (0.1.16) as a TypeScript `interface`. A method
    /// member emits as a method signature (`name(p: T): R`), a field member as a
    /// property signature (`name: T` / `name?: T`). Purely type-level: no runtime
    /// descriptor (like a `.d.ts` type, it is checked by `tsc`, not validated).
    fn emit_interface(&mut self, i: &glyph_ast::InterfaceDecl) -> Result<(), EmitError> {
        let ex = self.emit_export;
        let generics = self.generics(&i.generics)?;
        if i.members.is_empty() {
            self.line(&format!("{ex}interface {}{generics} {{}}", i.name));
            return Ok(());
        }
        self.line(&format!("{ex}interface {}{generics} {{", i.name));
        self.indent += 1;
        for m in &i.members {
            match m {
                glyph_ast::InterfaceMember::Method {
                    name,
                    params,
                    return_ty,
                    ..
                } => {
                    let ps = self.params(params)?;
                    let ret = match return_ty {
                        Some(te) => format!(": {}", self.ty(te)?),
                        None => ": void".to_string(),
                    };
                    self.line(&format!("{name}({ps}){ret};"));
                }
                glyph_ast::InterfaceMember::Field(f) => {
                    let opt = if f.optional { "?" } else { "" };
                    let ty = self.ty(&f.ty)?;
                    self.line(&format!("{}{opt}: {ty};", f.name));
                }
            }
        }
        self.indent -= 1;
        self.line("}");
        Ok(())
    }

    /// Emit the Q8 runtime descriptor for a record type: an `is` type guard
    /// (each field checked by `field_value_check`, which recurses through
    /// primitives, named-type descriptors, `Array<E>`, `Option<E>`, `Record<K,V>`,
    /// and inline records), plus a `parse` entry point that validates an
    /// `unknown` and returns a `Result` (`Ok` of the value, or an `Err`
    /// describing the failure).
    ///
    /// `parse` returns the real prelude `Result`: it builds its value with the
    /// aliased `Ok`/`Err` constructors and annotates the return
    /// `__GlyphResult<T, Issue[]>`. An earlier version inlined the `tag`/`value`
    /// wire format instead, to avoid a `std/result` dependency, but a bare
    /// `{tag,value}` union is not assignable to `Result<T, E>` (which intersects
    /// the `map`/`map_err` combinators), so `return User.parse(v)` from a
    /// `Result`-returning function was a `tsc` error even though Glyph's own
    /// typechecker reports `parse` as a `Result`. The dependency is paid for the
    /// same way `?` and `T.schema` already pay for theirs: `emit_module` injects
    /// one aliased import when the flag is set. Cost: a `parse` now allocates
    /// the two combinator closures the constructors build, the same cost every
    /// other `Ok(...)` in Glyph already pays. `parse` reaches the sibling `is`
    /// guard through `this` rather than by the descriptor's name, so it stays
    /// correct even for a record whose name shadows the `parse` parameter (a
    /// type literally named `value`).
    ///
    /// A **generic** record type (`Paginated<T>`) emits the same descriptor with
    /// `is`/`parse` as generic methods that take one runtime checker per type
    /// parameter (`__is_T: (v) => boolean`). A field typed `T` is validated by
    /// calling that checker; the call site supplies it (`Paginated.parse<User>(v)`
    /// passes a checker built from `User`). A generic descriptor omits the
    /// `schema` member (a `Schema<Paginated<T>>` factory would need the checker
    /// threaded too — later work) and `redact`.
    ///
    /// **Soundness limitation**: the remaining shallow cases are the
    /// `field_value_check` fallbacks — a bare *unconstrained* type argument or an
    /// imported (`.d.ts`) type are only checked for presence (`!== undefined`),
    /// so their `value is X` narrowing is stronger than the runtime proof. An
    /// imported type gets a real descriptor once materialized with `glyph gen dts`.
    /// D39: emit the runtime descriptor for a refined primitive type
    /// (`type Amount = int where value >= 0`). The `is` guard runs the base
    /// leaf-check and the predicate; the base check narrows `value` first, so
    /// the predicate (which refers to the bound `value`) sees the base type. A
    /// value that fails the predicate is rejected by `.parse` at the boundary.
    ///
    /// The rejection names the constraint: `expected Password (string where
    /// value.length >= 8)`, with the base type and the predicate spelled the way
    /// the declaration spells them. That is the greppability half of D39 — the
    /// string that reaches an HTTP 422 body greps straight back to the
    /// `type Password = ...` line. The issue carries `code: "refinement"`.
    fn emit_refinement_descriptor(
        &mut self,
        name: &Ident,
        base: &TypeExpr,
        predicate: &Expr,
    ) -> Result<(), EmitError> {
        // The value is at the depth the caller hands `__is`/`__parse` (D50);
        // a base that is a container (`Array<int> where ...`) enters it there.
        self.depth_throws.set(false);
        let base_check =
            self.at_depth(Depth::param(DEPTH_PARAM), || self.field_value_check(base, "value"));
        let base_throws = self.depth_throws.replace(false);
        let pred = self.expr(predicate)?;
        // The predicate is quoted inside a message string, so it is quoted
        // without its source-map markers.
        let constraint = format!(
            "{} where {}",
            type_label(base),
            strip_outer_parens(&unmarked(&pred))
        );
        self.line(&format!("{}const {name} = {{", self.emit_export));
        self.indent += 1;
        self.emit_public_is(name.as_ref(), "", "", "", "");
        self.line(&format!(
            "__is(value: unknown, {DEPTH_PARAM}: number): value is {name} {{"
        ));
        self.indent += 1;
        self.line(&format!("return {base_check} && {pred};"));
        self.indent -= 1;
        self.line("},");
        self.used_result.set(true);
        self.emit_public_parse(name.as_ref(), "", "", &format!("{name}"), "", "");
        self.line(&format!(
            "__parse(value: unknown, {DEPTH_PARAM}: number): {RESULT_TY}<{name}, {issue}[]> {{",
            issue = self.p("Issue"),
        ));
        self.indent += 1;
        // A value of the wrong base type and a base-typed value that fails the
        // predicate are different failures, so they get different messages. The
        // base check runs first and reports the base type alone; only a value
        // that *is* a `string` can meaningfully be told it failed a `where`.
        //
        // A base that can be too deep is checked inside a `try` that catches
        // only the depth sentinel, so the base check still narrows `value`
        // for the predicate after it.
        if base_throws {
            self.line("try {");
            self.indent += 1;
        }
        self.line(&format!("if (!({base_check})) {{"));
        self.indent += 1;
        self.line(&format!(
            "return {ERR_CTOR}([{{ path: [], message: {}, code: \"type\" }}]);",
            escape_double_quoted(&format!("expected {name} ({})", type_label(base)))
        ));
        self.indent -= 1;
        self.line("}");
        self.line(&format!("return {pred}"));
        self.indent += 1;
        self.line(&format!("? {OK_CTOR}(value as {name})"));
        self.line(&format!(
            ": {ERR_CTOR}([{{ path: [], message: {}, code: \"refinement\" }}]);",
            escape_double_quoted(&format!("expected {name} ({constraint})"))
        ));
        self.indent -= 1;
        if base_throws {
            self.indent -= 1;
            self.line("} catch (__caught) {");
            self.indent += 1;
            // Rethrows anything but the depth sentinel.
            self.line(&format!("{}(__caught);", self.depth_name("depth_refused")));
            self.line(&format!(
                "return {ERR_CTOR}([{}([])]);",
                self.depth_name("depth_issue")
            ));
            self.indent -= 1;
            self.line("}");
        }
        self.indent -= 1;
        self.line("},");
        self.emit_schema_member(name.as_ref());
        self.indent -= 1;
        self.line("};");
        Ok(())
    }

    /// A descriptor's public `is` (D50): its internal `__is` at depth 1, with
    /// the depth sentinel answered `false` and anything else rethrown.
    /// `decl_generics` and `type_args` are rendered (`<T extends B>`, `<T>`);
    /// `checker_params` and `checker_args` are comma-prefixed.
    fn emit_public_is(
        &mut self,
        name: &str,
        decl_generics: &str,
        type_args: &str,
        checker_params: &str,
        checker_args: &str,
    ) {
        let v = Self::wrapper_param(name);
        self.line(&format!(
            "is{decl_generics}({v}: unknown{checker_params}): {v} is {name}{type_args} {{"
        ));
        self.indent += 1;
        self.line("try {");
        self.indent += 1;
        self.line(&format!("return {name}.__is{type_args}({v}, 1{checker_args});"));
        self.indent -= 1;
        self.line("} catch (__caught) {");
        self.indent += 1;
        self.line(&format!("return {}(__caught);", self.depth_name("depth_refused")));
        self.indent -= 1;
        self.line("}");
        self.indent -= 1;
        self.line("},");
    }

    /// A descriptor's public `parse`: its internal `__parse` at depth 1,
    /// which reports a value nested too deep as its one issue (D50).
    fn emit_public_parse(
        &mut self,
        name: &str,
        decl_generics: &str,
        type_args: &str,
        self_ty: &str,
        checker_params: &str,
        checker_args: &str,
    ) {
        let v = Self::wrapper_param(name);
        self.line(&format!(
            "parse{decl_generics}({v}: unknown{checker_params}): {RESULT_TY}<{self_ty}, {issue}[]> {{",
            issue = self.p("Issue"),
        ));
        self.indent += 1;
        self.line(&format!("return {name}.__parse{type_args}({v}, 1{checker_args});"));
        self.indent -= 1;
        self.line("},");
    }

    /// The parameter a descriptor's public `is` and `parse` take the value
    /// in. Both call the descriptor by name, so a type named `value` would be
    /// shadowed by the usual `value` parameter; it gets `__value` instead.
    fn wrapper_param(name: &str) -> &'static str {
        if name == "value" {
            "__value"
        } else {
            "value"
        }
    }

    /// Q8/Q40 `T.schema`: a `Schema<T>` built by the prelude factory (which
    /// carries the recursive `array()`) from the descriptor's internal
    /// checks, so an array of `T` counts its elements one level under it
    /// (D50). The checks reference the descriptor by name in lazy closures:
    /// `this` is not the descriptor object inside this object literal, but
    /// the closures only run once the `const` is initialized.
    fn emit_schema_member(&mut self, name: &str) {
        self.used_schema.set(true);
        self.line(&format!(
            "schema: {SCHEMA_FACTORY}<{name}>(\"{name}\", (v: unknown, d: number): v is {name} => {name}.__is(v, d), (v: unknown, d: number): {RESULT_TY}<{name}, {issue}[]> => {name}.__parse(v, d)),",
            issue = self.p("Issue"),
        ));
    }

    fn emit_record_descriptor(
        &mut self,
        name: &Ident,
        generics: &[GenericParam],
        fields: &[RecordTypeField],
        redact: &[String],
        open: bool,
    ) -> Result<(), EmitError> {
        let is_generic = !generics.is_empty();
        // `<T extends Bound>` for the method signatures; `<T>` for the predicate
        // type (`value is Name<T>`) and the internal `this.is<T>(...)` call.
        let decl_generics = self.generics(generics)?;
        let type_args = if is_generic {
            format!(
                "<{}>",
                generics
                    .iter()
                    .map(|g| g.name.as_ref())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        } else {
            String::new()
        };
        let self_ty = format!("{name}{type_args}");
        // One `__is_T: (v) => boolean` parameter per type parameter, after `value`.
        // Each checker is handed the depth of the value it checks (D50); a
        // host-written `(v) => boolean` ignores it and still fits the type.
        let checker_params: String = generics
            .iter()
            .map(|g| format!(", {}: (v: unknown, depth: number) => boolean", Self::guard_param_name(g.name.as_ref())))
            .collect();
        let checker_args: String = generics
            .iter()
            .map(|g| format!(", {}", Self::guard_param_name(g.name.as_ref())))
            .collect();
        let entry_params = format!("value: unknown, {DEPTH_PARAM}: number{checker_params}");
        // Bind the guards so `field_value_check` validates a `T`-typed field with
        // its threaded checker while the field checks are generated, then clear.
        *self.desc_param_guards.borrow_mut() = generics
            .iter()
            .map(|g| (g.name.to_string(), Self::guard_param_name(g.name.as_ref())))
            .collect();
        // The record is at `__d`; its fields are one level under it.
        let field_checks: Vec<String> = self.at_depth(Depth::param(DEPTH_PARAM).deeper(), || {
            fields.iter().map(|f| self.record_field_check(f)).collect()
        });
        self.desc_param_guards.borrow_mut().clear();
        // Strict-by-default: reject a value carrying keys the type doesn't
        // declare (mass-assignment / leaked-field protection). `@open` opts out.
        // `allowed_keys` is the disjunction that a known key satisfies (empty for
        // an empty record, where no key is allowed); `None` when `@open`.
        let allowed_keys: Option<String> = if open {
            None
        } else if fields.is_empty() {
            Some(String::new())
        } else {
            Some(
                fields
                    .iter()
                    .map(|f| format!("__k === \"{}\"", f.name))
                    .collect::<Vec<_>>()
                    .join(" || "),
            )
        };
        // `is` combines every field check and the strict-keys check with `&&`.
        let mut checks: Vec<String> = field_checks.clone();
        if let Some(allowed) = &allowed_keys {
            if allowed.is_empty() {
                checks.push(format!("{}.keys(value as object).length === 0", self.g("Object")));
            } else {
                checks.push(format!(
                    "{}.keys(value as object).every((__k: string) => {allowed})",
                    self.g("Object")
                ));
            }
        }
        // The record itself is a level (D50): once it is known to be an
        // object, a record at a depth past the limit is refused.
        if let Some(guard) = self.at_depth(Depth::param(DEPTH_PARAM), || self.depth_guard()) {
            checks.insert(0, guard);
        }
        self.line(&format!("{}const {name} = {{", self.emit_export));
        self.indent += 1;
        self.emit_public_is(name.as_ref(), &decl_generics, &type_args, &checker_params, &checker_args);
        self.line(&format!("__is{decl_generics}({entry_params}): value is {self_ty} {{"));
        self.indent += 1;
        // An array is an object to `typeof`, so it has to be excluded explicitly:
        // without this an `Array` satisfies every check of a record with no
        // required fields, and `Empty.is([])` (and `Empty.parse([])`) answered
        // true for a value that is not a record at all.
        self.line(
            &format!(
                "return typeof value === \"object\" && value !== null && !{}.isArray(value)",
                self.g("Array")
            ),
        );
        self.indent += 1;
        for (i, c) in checks.iter().enumerate() {
            let term = if i + 1 == checks.len() { ";" } else { "" };
            self.line(&format!("&& {c}{term}"));
        }
        self.indent -= 1;
        self.indent -= 1;
        self.line("},");
        // `parse` validates field by field and returns `Result<T, Issue[]>`: each
        // failing field contributes an `Issue` naming it (`path: [field]`), so a
        // boundary rejection reports which field is wrong rather than a single
        // "expected T" string. A non-object value fails outright, and an array is
        // called out by name (it reaches here as a `typeof "object"`). When no
        // issue is found the value is exactly a `T`, so the `Ok` payload is a
        // checked cast.
        //
        // The per-field test is ordered so the answer says *which rule* failed
        // rather than collapsing three of them into one string: an absent
        // required field reports `code: "missing"`, a present-but-wrong one
        // reports `code: "type"` and names the declared type, and a field whose
        // type has its own descriptor delegates to `T.parse` so the nested
        // issues arrive with the field name prepended to their `path` (and a
        // refinement's constraint message survives the trip). Leaf types,
        // unconstrained type parameters, and imported `.d.ts` types have no
        // descriptor to delegate to and keep the flat `field_value_check`.
        self.used_result.set(true);
        self.emit_public_parse(name.as_ref(), &decl_generics, &type_args, &self_ty, &checker_params, &checker_args);
        self.line(&format!(
            "__parse{decl_generics}({entry_params}): {RESULT_TY}<{self_ty}, {issue}[]> {{",
            issue = self.p("Issue"),
        ));
        self.indent += 1;
        self.line(&format!("if ({}.isArray(value)) {{", self.g("Array")));
        self.indent += 1;
        self.line(&format!(
            "return {ERR_CTOR}([{{ path: [], message: \"expected {name} (an object), got an array\", code: \"type\" }}]);"
        ));
        self.indent -= 1;
        self.line("}");
        self.line("if (typeof value !== \"object\" || value === null) {");
        self.indent += 1;
        self.line(&format!(
            "return {ERR_CTOR}([{{ path: [], message: \"expected {name} (an object)\", code: \"type\" }}]);"
        ));
        self.indent -= 1;
        self.line("}");
        // A record past the depth limit is refused as a whole, with nothing
        // beside it (D50).
        self.line(&format!("if ({DEPTH_PARAM} > {}) {{", self.depth_name("MAX_DEPTH")));
        self.indent += 1;
        self.line(&format!("return {ERR_CTOR}([{}([])]);", self.depth_name("depth_issue")));
        self.indent -= 1;
        self.line("}");
        self.line(&format!("const __issues: {}[] = [];", self.p("Issue")));
        // The type-parameter guards are needed again here: a field typed `T`
        // still validates through its threaded checker inside `parse`.
        *self.desc_param_guards.borrow_mut() = generics
            .iter()
            .map(|g| (g.name.to_string(), Self::guard_param_name(g.name.as_ref())))
            .collect();
        let outer_depth = self.check_depth.replace(Depth::param(DEPTH_PARAM).deeper());
        for (i, f) in fields.iter().enumerate() {
            self.emit_field_parse_check(i, f);
        }
        self.check_depth.replace(outer_depth);
        self.desc_param_guards.borrow_mut().clear();
        if let Some(allowed) = &allowed_keys {
            let cond = if allowed.is_empty() { "false" } else { allowed.as_str() };
            self.line(&format!("for (const __k of {}.keys(value as object)) {{", self.g("Object")));
            self.indent += 1;
            self.line(&format!(
                "if (!({cond})) __issues.push({{ path: [__k], message: \"unexpected field `\" + __k + \"`\", code: \"unexpected\" }});"
            ));
            self.indent -= 1;
            self.line("}");
        }
        self.line(&format!(
            "return __issues.length === 0 ? {OK_CTOR}(value as {self_ty}) : {ERR_CTOR}(__issues);"
        ));
        self.indent -= 1;
        self.line("},");
        // Q8/Q40 `T.schema`: a `Schema<T>` built from the `is` guard by the
        // prelude factory (the factory carries the recursive `array()`). The
        // guard references the descriptor by name in a lazy closure — `this` is
        // not the descriptor object inside this object literal, but the closure
        // only runs once the `const` is initialized. A generic descriptor omits
        // `schema` (the factory would need the per-parameter checker too).
        if !is_generic {
            self.emit_schema_member(name.as_ref());
        }
        // D24 `@redact`: a `redact(value)` that returns a serialization-safe copy
        // with the named PII fields replaced by a sentinel. Emitted only when the
        // type carries `@redact fields: [...]`. The return type is a plain object
        // (not `name`), since the masked fields no longer hold their declared
        // types — the copy is for logging/`json.stringify`, not continued typed
        // use. Additive: it never touches `is`/`parse`/`schema`.
        if !redact.is_empty() && !is_generic {
            let masks: String = redact
                .iter()
                .map(|f| format!("\"{f}\": \"{REDACTION_SENTINEL}\""))
                .collect::<Vec<_>>()
                .join(", ");
            self.line(&format!(
                "redact(value: {name}): Record<string, unknown> {{ return {{ ...value, {masks} }}; }},"
            ));
        }
        self.indent -= 1;
        self.line("};");
        Ok(())
    }

    /// One field's contribution to a record descriptor's `parse`, as statements
    /// pushing zero or one `Issue` (or several, when the field delegates).
    ///
    /// A required field is tested in order: absent first (`code: "missing"`),
    /// then wrong (`code: "type"`, naming the declared type). An optional field
    /// (`f?: T`) skips the absence test entirely, so absence stays legal exactly
    /// where the type says it is; a key that is there must hold a `T`, so a
    /// `null` (unless `T` is `Nullable`) or an `undefined` in it is a `type`
    /// issue (D45). When the field's type has its own emitted
    /// descriptor the check becomes `T.parse(...)` and its issues are spliced in
    /// with this field's name prepended to each `path`, which is what makes a
    /// nested rejection reportable as `["body", "password"]` and what carries a
    /// refinement's constraint message out to the caller.
    fn emit_field_parse_check(&mut self, index: usize, field: &RecordTypeField) {
        let fname = field.name.to_string();
        let access = format!("(value as Record<string, unknown>).{fname}");
        // An optional field (D45) is an absent key or a `T`. Present means an
        // own key, whatever it holds: a key holding `null` is refused unless
        // `T` itself takes null (`f?: Nullable<T>` is the spelling for that),
        // and a key holding `undefined` is refused always. `is` and every
        // other route use the same presence test, so they agree on each input.
        let present = self.field_present("value", &fname);
        let undefined_issue = format!(
            "__issues.push({{ path: [\"{fname}\"], message: {}, code: \"type\" }});",
            escape_double_quoted(&format!("field `{fname}` is undefined; omit the key"))
        );
        let null_message = escape_double_quoted(&self.null_issue_message(&fname, &field.ty));
        let missing_issue = format!(
            "__issues.push({{ path: [\"{fname}\"], message: {}, code: \"missing\" }});",
            escape_double_quoted(&format!("field `{fname}` is required"))
        );
        match self.field_descriptor_name(&field.ty) {
            Some(desc) => {
                let res = format!("__r{index}");
                let issue = format!("__i{index}");
                // The field's descriptor is handed the field's depth (D50); a
                // depth refusal from it is this record's only issue.
                let depth = self.depth().render();
                let depth_issue = self.depth_name("depth_issue");
                let splice = |this: &mut Self| {
                    this.line(&format!("for (const {issue} of {res}.value) {{"));
                    this.indent += 1;
                    this.line(&format!(
                        "if ({issue}.code === \"depth\") return {ERR_CTOR}([{depth_issue}([\"{fname}\", ...{issue}.path])]);"
                    ));
                    this.line(&format!(
                        "__issues.push({{ path: [\"{fname}\", ...{issue}.path], message: {issue}.message, code: {issue}.code }});"
                    ));
                    this.indent -= 1;
                    this.line("}");
                };
                let delegate = |this: &mut Self| {
                    this.line(&format!("const {res} = {desc}.__parse({access}, {depth});"));
                    this.line(&format!("if ({res}.tag === \"Err\") {{"));
                    this.indent += 1;
                    splice(this);
                    this.indent -= 1;
                    this.line("}");
                };
                if field.optional {
                    // A present key is checked by the field's descriptor. A
                    // `null` it refuses is reported as the optional-field rule,
                    // not as the descriptor's "expected an object".
                    self.line(&format!("if ({present}) {{"));
                    self.indent += 1;
                    self.line(&format!("if ({access} === undefined) {{"));
                    self.indent += 1;
                    self.line(&undefined_issue);
                    self.indent -= 1;
                    self.line("} else {");
                    self.indent += 1;
                    self.line(&format!("const {res} = {desc}.__parse({access}, {depth});"));
                    self.line(&format!("if ({res}.tag === \"Err\" && {access} === null) {{"));
                    self.indent += 1;
                    self.line(&format!(
                        "__issues.push({{ path: [\"{fname}\"], message: {null_message}, code: \"type\" }});"
                    ));
                    self.indent -= 1;
                    self.line(&format!("}} else if ({res}.tag === \"Err\") {{"));
                    self.indent += 1;
                    splice(self);
                    self.indent -= 1;
                    self.line("}");
                    self.indent -= 1;
                    self.line("}");
                    self.indent -= 1;
                    self.line("}");
                } else {
                    self.line(&format!("if ({access} === undefined) {{"));
                    self.indent += 1;
                    self.line(&missing_issue);
                    self.indent -= 1;
                    self.line("} else {");
                    self.indent += 1;
                    delegate(self);
                    self.indent -= 1;
                    self.line("}");
                }
            }
            None => {
                // `unknown` (and anything the emitter cannot see into) has no
                // predicate worth emitting: the old code wrote
                // `else if (!(x !== undefined))`, a branch that can never fire,
                // under a message naming a type it never checked. The
                // missing-key check is the whole check; E0304 refuses the cases
                // where that is not honest enough to call validation.
                let presence_only = matches!(
                    self.field_check(&field.ty, &access),
                    FieldCheck::PresenceOnly | FieldCheck::Unverifiable(_)
                );
                self.depth_throws.set(false);
                let check = self.field_value_check(&field.ty, &access);
                let throws = self.depth_throws.replace(false);
                let type_message =
                    escape_double_quoted(&format!("field `{fname}` must be {}", type_label(&field.ty)));
                // A present optional field that fails its check names the
                // optional-field rule when what it holds is `null`.
                let type_issue = if field.optional {
                    format!(
                        "__issues.push({{ path: [\"{fname}\"], message: {access} === null ? {null_message} : {type_message}, code: \"type\" }});"
                    )
                } else {
                    format!("__issues.push({{ path: [\"{fname}\"], message: {type_message}, code: \"type\" }});")
                };
                // An optional field's present-key prologue: the key is there,
                // so an `undefined` in it is refused before `T` is consulted.
                let open_present = |this: &mut Self| {
                    this.line(&format!("if ({present}) {{"));
                    this.indent += 1;
                    this.line(&format!("if ({access} === undefined) {{"));
                    this.indent += 1;
                    this.line(&undefined_issue);
                    this.indent -= 1;
                };
                if throws {
                    // The check can be refused for depth (D50): run it in a
                    // `try` that catches only the sentinel, and report the
                    // refusal at this field's path as the record's only issue.
                    let run = |this: &mut Self| {
                        this.line("try {");
                        this.indent += 1;
                        this.line(&format!("if (!({check})) {{"));
                        this.indent += 1;
                        this.line(&type_issue);
                        this.indent -= 1;
                        this.line("}");
                        this.indent -= 1;
                        this.line("} catch (__caught) {");
                        this.indent += 1;
                        // Rethrows anything but the depth sentinel.
                        this.line(&format!("{}(__caught);", this.depth_name("depth_refused")));
                        this.line(&format!(
                            "return {ERR_CTOR}([{}([\"{fname}\"])]);",
                            this.depth_name("depth_issue")
                        ));
                        this.indent -= 1;
                        this.line("}");
                    };
                    if field.optional {
                        open_present(self);
                        self.line("} else {");
                        self.indent += 1;
                        run(self);
                        self.indent -= 1;
                        self.line("}");
                        self.indent -= 1;
                        self.line("}");
                    } else {
                        self.line(&format!("if ({access} === undefined) {{"));
                        self.indent += 1;
                        self.line(&missing_issue);
                        self.indent -= 1;
                        self.line("} else {");
                        self.indent += 1;
                        run(self);
                        self.indent -= 1;
                        self.line("}");
                    }
                } else if field.optional {
                    // A present key holding `undefined` is refused; past that,
                    // a field with nothing to check is unconstrained.
                    open_present(self);
                    if presence_only {
                        self.line("}");
                    } else {
                        self.line(&format!("}} else if (!({check})) {{"));
                        self.indent += 1;
                        self.line(&type_issue);
                        self.indent -= 1;
                        self.line("}");
                    }
                    self.indent -= 1;
                    self.line("}");
                } else if presence_only {
                    self.line(&format!("if ({access} === undefined) {{"));
                    self.indent += 1;
                    self.line(&missing_issue);
                    self.indent -= 1;
                    self.line("}");
                } else {
                    self.line(&format!("if ({access} === undefined) {{"));
                    self.indent += 1;
                    self.line(&missing_issue);
                    self.indent -= 1;
                    self.line(&format!("}} else if (!({check})) {{"));
                    self.indent += 1;
                    self.line(&type_issue);
                    self.indent -= 1;
                    self.line("}");
                }
            }
        }
    }

    /// The descriptor a field of type `ty` can delegate its `parse` to, or `None`
    /// when there is none to delegate to. Mirrors the descriptor branches of
    /// [`Self::field_value_check`] exactly, including their order: a leaf type
    /// and a type parameter bound to a threaded checker never delegate, a local
    /// alias resolves through to whatever it names, and a two-segment path
    /// reaches another module's descriptor by the same binding the emitted type
    /// annotation uses.
    fn field_descriptor_name(&self, ty: &TypeExpr) -> Option<String> {
        if matches!(
            self.type_shape(ty, Origin::Local),
            TypeShape::Int | TypeShape::Typeof(_)
        ) {
            return None;
        }
        match ty {
            TypeExpr::Path { segments, .. } if segments.len() == 1 => {
                let name = segments[0].as_ref();
                if self.param_guard(name).is_some() {
                    return None;
                }
                if self.has_descriptor(name) {
                    return Some(name.to_string());
                }
                let leaf = self.alias_leaf(name)?;
                self.field_descriptor_name(&leaf)
            }
            TypeExpr::Path { segments, .. } if segments.len() == 2 => {
                let ns = segments[0].as_ref();
                let name = segments[1].as_ref();
                self.has_namespaced_descriptor(ns, name)
                    .then(|| format!("{ns}.{name}"))
            }
            _ => None,
        }
    }

    /// Whether `object[index]` reads a string at a number, as the checker typed
    /// both. That read goes through `__glyph_str_index` (G428).
    fn is_string_unit_read(&self, object: &Expr, index: &Expr) -> bool {
        self.key_ty_is_numeric(&self.scrutinee_ty(object), 0) == Some(false)
            && self.key_ty_is_numeric(&self.scrutinee_ty(index), 0) == Some(true)
    }

    /// The runtime helper a string method call is written through, so it
    /// reads by code point (G428): `s.charAt(i)`, `s.slice(a)` or
    /// `s.slice(a, b)`, and `s.substring(a)` or `s.substring(a, b)` (G919),
    /// on a receiver the checker typed as a string.
    fn string_code_point_method(
        &self,
        callee: &Expr,
        type_args: &[TypeExpr],
        args: &[Expr],
    ) -> Option<&'static str> {
        let Expr::Member { object, field, optional: false, .. } = callee else {
            return None;
        };
        if !type_args.is_empty()
            || self.key_ty_is_numeric(&self.scrutinee_ty(object), 0) != Some(false)
        {
            return None;
        }
        match (field.as_ref(), args.len()) {
            ("charAt", 1) => Some("__glyph_str_char_at"),
            ("slice", 1 | 2) => Some("__glyph_str_slice"),
            ("substring", 1 | 2) => Some("__glyph_str_substring"),
            _ => None,
        }
    }

    /// A read `c[k]`, with `obj` the already rendered container.
    ///
    /// It is written `c[__glyph_key(c, k)]`: the helper runs the G30 bounds
    /// check and hands the key back, so `tsc` sees the direct read and
    /// accepts exactly the keys `c[k]` accepts, with `c[k]`'s type (G576).
    /// A helper typed `<C, K extends keyof C>(c: C, k: K): C[K]` cannot: it
    /// refused `rs[1]` on a `Record<string, V>` and `v["0"]` on an array,
    /// which `tsc` accepts at the same write.
    ///
    /// The container is named twice, so it must be evaluated once. A plain
    /// name is read twice, both before the key runs, which is one value. Any
    /// other container is held first, `(__glyph$held = c)[__glyph_key(
    /// __glyph$held, k)]`; the holder is read back before `k` is evaluated, so
    /// a read nested in `k` that reuses it cannot disturb this one. The `$`
    /// keeps the holder out of the user's reach: the lexer refuses it in an
    /// identifier (E0002), so no Glyph binding can be the holder and have
    /// its value overwritten by a read (record 217). The key
    /// call is marked with the key's span, so a `tsc` error at the key lands
    /// on the key.
    fn index_read(&self, object: &Expr, obj: String, index: &Expr) -> Result<String, EmitError> {
        let key = self.expr(index)?;
        let (base, again) = match object {
            Expr::Ident { name, span } if !self.is_json_named_parse(name, *span) => {
                (obj, name.to_string())
            }
            _ => (
                format!("(__glyph$held = {obj})"),
                "__glyph$held".to_string(),
            ),
        };
        let check = self.wrap_mark(
            format!("__glyph_key({again}, {key})"),
            index.span(),
            MappedKind::Expr,
        );
        // The parentheses around a held container end an optional chain, so
        // `o.inner?.xs[0]` would read `[0]` of `undefined` (TS2532). When the
        // container's own chain has a `?.`, the read is `?.[...]`, which
        // goes on short-circuiting as the unheld chain does (G578).
        let link = match chain_has_optional(object) {
            true => "?.",
            false => "",
        };
        Ok(format!("{base}{link}[{check}]"))
    }

    /// An assignment target, rendered without the bounds check a read gets.
    ///
    /// `mut xs[i] = v` emits `xs[i] = v`, with no key check: writing past the
    /// end of an array is not the bug G30 is about. It grows the array rather
    /// than handing back a value that was never there.
    fn lvalue(&mut self, e: &Expr) -> Result<String, EmitError> {
        match e {
            Expr::Index { object, index, .. } => Ok(format!(
                "{}[{}]",
                self.expr(object)?,
                self.expr(index)?
            )),
            other => self.expr(other),
        }
    }

    fn emit_import(&mut self, im: &ImportDecl) -> Result<(), EmitError> {
        let path = im
            .path
            .segments
            .iter()
            .map(|s| s.as_ref())
            .collect::<Vec<_>>()
            .join("/");
        // A project (sibling) module must be imported by a relative specifier so
        // `tsc`/`tsx` resolve it against the emitted file tree. A `std/*` import
        // is relative too, pointing into the bundled `.glyph-runtime/std/` (see
        // `runtime_specifier`); only an external npm package stays bare, because
        // node_modules resolution is the one thing every host resolves the same
        // way. An `extern/*` import names a hand-written `.ts` file the build
        // stages into `<out>/extern/`; it emits a relative specifier like a
        // sibling so the same resolution finds it (this is the sanctioned way to
        // reach hand-written TypeScript without a relative import in Glyph
        // source).
        let module_path = path.clone();
        let spec = if self.ctx.project_modules.contains(&path) || path.starts_with("extern/") {
            relative_specifier(self.ctx.module_path, &path)
        } else if path.starts_with("std/") {
            runtime_specifier(self.ctx.module_path, &path)
        } else {
            path
        };
        let line = match &im.kind {
            ImportKind::Named(names) => {
                // A standard-library name the runtime declares with `export
                // type` has no runtime binding, so it must carry the inline
                // `type` modifier. `tsc` elides such a name from a value import
                // list, which is why the un-marked form type-checks; a type
                // *stripper* leaves it, and the import then fails to link
                // against a module that really has no such export (G114). The
                // inline modifier is the spelling a tool with no type
                // information can act on.
                //
                // A Glyph-declared type needs no marker: it emits a runtime
                // descriptor `const` under its own name, so the binding exists.
                let names = names
                    .iter()
                    .map(|n| {
                        if self.import_name_is_type_only(&module_path, n.as_ref()) {
                            format!("type {}", n.as_ref())
                        } else {
                            n.as_ref().to_string()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("import {{ {names} }} from \"{spec}\";")
            }
            ImportKind::Namespace => {
                let alias = im.path.segments.last().map(|s| s.as_ref()).unwrap_or("ns");
                format!("import * as {alias} from \"{spec}\";")
            }
            ImportKind::Aliased(alias) => {
                format!("import * as {alias} from \"{spec}\";")
            }
            // The form `tsc` demands for a CommonJS `export =` callable. Every
            // other kind emits a named or namespace import, which is TS2595
            // ("can only be imported by using a default import") or leaves the
            // binding uncallable.
            ImportKind::Default(local) => {
                format!("import {local} from \"{spec}\";")
            }
        };
        self.line(&line);
        Ok(())
    }

    /// Emit a tagged union as a TS discriminated union plus a constructor per
    /// variant. The discriminant is a `tag` string literal. A record payload's
    /// fields are spread alongside the tag; a no-payload variant becomes a
    /// `const`, a payload variant a constructor function. A generic union's
    /// alias and constructor functions carry its type parameters; a no-payload
    /// variant `const` is typed at `<never>` so it is assignable to every
    /// instantiation.
    fn emit_union(
        &mut self,
        name: &str,
        generics: &[GenericParam],
        variants: &[UnionVariant],
    ) -> Result<(), EmitError> {
        // A record-payload field named `tag` collides with the discriminant —
        // it would both duplicate the `tag` type member and let the spread
        // overwrite the tag at runtime. Reject it rather than emit broken TS.
        for v in variants {
            if let Some(TypeExpr::Record { fields, span }) = &v.payload {
                if fields.iter().any(|f| f.name.as_ref() == TAG) {
                    return Err(EmitError::Unsupported {
                        construct: "a union payload field named `tag` (reserved as the discriminant)",
                        span: *span,
                    });
                }
            }
        }
        let generics_str = self.generics(generics)?;
        self.line(&format!("{}type {name}{generics_str} =", self.emit_export));
        self.indent += 1;
        for (i, v) in variants.iter().enumerate() {
            let term = if i + 1 == variants.len() { ";" } else { "" };
            let members = self.variant_members(v)?;
            self.line(&format!("| {{ {members} }}{term}"));
        }
        self.indent -= 1;
        self.out.push('\n');
        for v in variants {
            self.emit_variant_constructor(name, generics, v)?;
        }
        // Q8: a non-generic tagged union also emits a runtime descriptor so
        // `is TypeName` and `TypeName.parse` work at runtime (no type erasure).
        // Skipped for a generic union (its type arguments live at the call
        // site) and when a variant shares the union's name (the descriptor
        // `const` would collide with that variant's constructor `const`).
        if generics.is_empty() && union_descriptor_name_free(name, variants) {
            self.emit_union_descriptor(name, variants);
        }
        Ok(())
    }

    /// Emit the Q8 runtime descriptor for a non-generic tagged union: an `is`
    /// type guard that checks `value` is an object whose `tag` names a variant
    /// AND whose payload matches that variant, a self-contained `parse` returning
    /// a `Result`, and a `T.schema` member. Mirrors `emit_record_descriptor`.
    ///
    /// The guard switches on the discriminant tag and validates the matched
    /// variant's payload: a record payload's fields are checked like a record's
    /// (recursively, via `record_field_check`), a single-value payload's `value`
    /// is checked against its type, and a no-payload variant passes on the tag
    /// alone.
    fn emit_union_descriptor(&mut self, name: &str, variants: &[UnionVariant]) {
        self.line(&format!("{}const {name} = {{", self.emit_export));
        self.indent += 1;
        self.emit_public_is(name, "", "", "", "");
        self.line(&format!(
            "__is(value: unknown, {DEPTH_PARAM}: number): value is {name} {{"
        ));
        self.indent += 1;
        self.line("if (typeof value !== \"object\" || value === null) {");
        self.indent += 1;
        self.line("return false;");
        self.indent -= 1;
        self.line("}");
        // The `{ tag, ... }` object is a level (D50), and its payload one
        // under it.
        self.line(&format!(
            "if ({DEPTH_PARAM} > {}) {}();",
            self.depth_name("MAX_DEPTH"),
            self.depth_name("too_deep")
        ));
        self.line(&format!(
            "switch ((value as {{ {TAG}?: unknown }}).{TAG}) {{"
        ));
        self.indent += 1;
        for v in variants {
            let check =
                self.at_depth(Depth::param(DEPTH_PARAM).deeper(), || self.union_variant_check(v));
            self.line(&format!("case \"{}\": return {check};", v.name));
        }
        self.line("default: return false;");
        self.indent -= 1;
        self.line("}");
        self.indent -= 1;
        self.line("},");
        // parse(): reuse the guard, wrap the narrowed value with the prelude
        // constructors so the return is a real `Result`, exactly like the record
        // one. A depth refusal is reported as such, not as `expected Shape`.
        self.used_result.set(true);
        self.emit_public_parse(name, "", "", name, "", "");
        let v = Self::wrapper_param(name);
        self.line(&format!(
            "__parse({v}: unknown, {DEPTH_PARAM}: number): {RESULT_TY}<{name}, {issue}[]> {{",
            issue = self.p("Issue"),
        ));
        self.indent += 1;
        self.line("try {");
        self.indent += 1;
        self.line(&format!("return {name}.__is({v}, {DEPTH_PARAM})"));
        self.indent += 1;
        self.line(&format!("? {OK_CTOR}({v})"));
        self.line(&format!(
            ": {ERR_CTOR}([{{ path: [], message: \"expected {name}\" }}]);"
        ));
        self.indent -= 2;
        self.line("} catch (__caught) {");
        self.indent += 1;
        // Rethrows anything but the depth sentinel.
        self.line(&format!("{}(__caught);", self.depth_name("depth_refused")));
        self.line(&format!(
            "return {ERR_CTOR}([{}([])]);",
            self.depth_name("depth_issue")
        ));
        self.indent -= 1;
        self.line("}");
        self.indent -= 1;
        self.line("},");
        self.emit_schema_member(name);
        self.indent -= 1;
        self.line("};");
    }

    /// The object-type members of a variant: the `tag` literal, plus a record
    /// payload's fields spread inline, or a non-record payload under `value`.
    fn variant_members(&self, v: &UnionVariant) -> Result<String, EmitError> {
        let mut s = format!("{TAG}: \"{}\"", v.name);
        match &v.payload {
            None => {}
            Some(TypeExpr::Record { fields, .. }) => {
                for f in fields {
                    let opt = if f.optional { "?" } else { "" };
                    s.push_str(&format!("; {}{opt}: {}", f.name, self.ty(&f.ty)?));
                }
            }
            Some(other) => s.push_str(&format!("; {PAYLOAD}: {}", self.ty(other)?)),
        }
        Ok(s)
    }

    fn emit_variant_constructor(
        &mut self,
        union: &str,
        generics: &[GenericParam],
        v: &UnionVariant,
    ) -> Result<(), EmitError> {
        let name = &v.name;
        // A constructor is generic only over the union parameters its payload
        // actually mentions; the rest are widened to `never` in the return
        // type. This keeps `Left({ a })` in `Either<A, B>` inferring
        // `Either<A, never>` (assignable to any `Either<A, B>`) instead of
        // leaving the unused `B` as `unknown`.
        let used: Vec<bool> = generics
            .iter()
            .map(|g| {
                v.payload
                    .as_ref()
                    .is_some_and(|p| type_mentions(p, g.name.as_ref()))
            })
            .collect();
        let ret = apply_generics(union, generics, &used);
        let ctor_generics = {
            let names: Vec<&str> = generics
                .iter()
                .zip(&used)
                .filter(|(_, &u)| u)
                .map(|(g, _)| g.name.as_ref())
                .collect();
            if names.is_empty() {
                String::new()
            } else {
                format!("<{}>", names.join(", "))
            }
        };
        let ex = self.emit_export;
        match &v.payload {
            None => self.line(&format!("{ex}const {name}: {ret} = {{ {TAG}: \"{name}\" }};")),
            // Spread the fields FIRST so the discriminant always wins, even if
            // the record (somehow) carried a colliding key.
            Some(payload @ TypeExpr::Record { .. }) => self.line(&format!(
                "{ex}function {name}{ctor_generics}(fields: {}): {ret} {{ return {{ ...fields, {TAG}: \"{name}\" }}; }}",
                self.ty(payload)?
            )),
            Some(other) => self.line(&format!(
                "{ex}function {name}{ctor_generics}({PAYLOAD}: {}): {ret} {{ return {{ {TAG}: \"{name}\", {PAYLOAD} }}; }}",
                self.ty(other)?
            )),
        }
        Ok(())
    }

    fn generics(&self, generics: &[GenericParam]) -> Result<String, EmitError> {
        if generics.is_empty() {
            return Ok(String::new());
        }
        let mut parts = Vec::with_capacity(generics.len());
        for g in generics {
            // A bound lowers to a TS `extends` clause (`<T: Bound>` -> `<T extends
            // Bound>`). v1 carries a single bound.
            match g.bounds.first() {
                Some(bound) => parts.push(format!("{} extends {}", g.name, self.ty(bound)?)),
                None => parts.push(g.name.to_string()),
            }
        }
        Ok(format!("<{}>", parts.join(", ")))
    }

    fn params(&self, params: &[Param]) -> Result<String, EmitError> {
        let mut out = Vec::with_capacity(params.len());
        for p in params {
            out.push(format!("{}: {}", p.name, self.ty(&p.ty)?));
        }
        Ok(out.join(", "))
    }

    /// Emit lambda parameters. A parameter written without an annotation is
    /// emitted without one, so TypeScript infers it from the lambda's
    /// call-site context, the higher-order function's signature. A written
    /// annotation is emitted as written, `unknown` included: the program
    /// declared that type, and `tsc` holds the body to it as Glyph does.
    fn lambda_params(&self, params: &[LambdaParam]) -> Result<String, EmitError> {
        let mut out = Vec::with_capacity(params.len());
        for p in params {
            match &p.ty {
                None if self.held_lambda_any => out.push(format!("{}: any", p.name)),
                None => out.push(p.name.to_string()),
                Some(te) => out.push(format!("{}: {}", p.name, self.ty(te)?)),
            }
        }
        Ok(out.join(", "))
    }

    // ----- statements -----

    fn emit_block(&mut self, block: &Block) -> Result<(), EmitError> {
        self.out.push_str("{\n");
        self.indent += 1;
        self.emit_void_stmts(&block.stmts)?;
        self.indent -= 1;
        self.pad();
        self.out.push('}');
        Ok(())
    }

    /// Emit a statement sequence for effect (void context), lowering `defer`.
    /// The first `defer` splits the sequence: statements before it emit plainly,
    /// then the rest are wrapped in `try { ... } finally { <deferred>; }` so the
    /// deferred expression runs on every exit path. Nested defers recurse, giving
    /// last-in-first-out cleanup order.
    fn emit_void_stmts(&mut self, stmts: &[Stmt]) -> Result<(), EmitError> {
        match stmts.iter().position(|s| matches!(s, Stmt::Defer(_))) {
            Some(i) => {
                for s in &stmts[..i] {
                    self.emit_stmt(s)?;
                }
                let Stmt::Defer(d) = &stmts[i] else { unreachable!() };
                self.line("try {");
                self.indent += 1;
                self.emit_void_stmts(&stmts[i + 1..])?;
                self.indent -= 1;
                self.line("} finally {");
                self.indent += 1;
                let v = self.emit_value(&d.expr)?;
                self.line(&format!("{v};"));
                self.indent -= 1;
                self.line("}");
                Ok(())
            }
            None => {
                for s in stmts {
                    self.emit_stmt(s)?;
                }
                Ok(())
            }
        }
    }

    /// Emit a function body, applying implicit tail returns when the function
    /// yields a value (a non-`void` return type). The body's final expression
    /// is the returned value (`return expr`); a `void` or unannotated function
    /// runs its tail for effect. A function body is never inside a `switch`, so
    /// no fall-through break is emitted.
    /// The rendered return type a function's `return` values are cast to, or
    /// `None`. A cast is emitted only when the function yields a value AND its
    /// declared return type mentions `infer_output<S>` (D28) — the one case a
    /// combinator dynamically assembles a value of a shape-derived type the
    /// body cannot otherwise prove. Every honest generic return (`T`,
    /// `Result<T, E>`, `Array<T>`, …) emits with NO cast and stays precisely
    /// checked by `tsc`; the pre-0.1.10 blanket "any generic return" cast is
    /// gone.
    fn fn_return_cast(
        &self,
        return_ty: &Option<TypeExpr>,
    ) -> Result<Option<String>, EmitError> {
        match return_ty {
            Some(te) if returns_value(return_ty) && type_mentions_infer_output(te) => {
                Ok(Some(self.ty(te)?))
            }
            _ => Ok(None),
        }
    }

    fn emit_fn_block(
        &mut self,
        block: &Block,
        returns_value: bool,
        return_cast: Option<String>,
    ) -> Result<(), EmitError> {
        let saved = std::mem::replace(&mut self.return_cast, return_cast);
        self.out.push_str("{\n");
        self.indent += 1;
        let term = if returns_value {
            ArmTerm::Return
        } else {
            ArmTerm::Break
        };
        self.emit_value_block_stmts(&block.stmts, term, false)?;
        self.indent -= 1;
        self.pad();
        self.out.push('}');
        self.return_cast = saved;
        Ok(())
    }

    fn emit_stmt(&mut self, stmt: &Stmt) -> Result<(), EmitError> {
        self.marked(stmt.span(), MappedKind::Stmt, |e| e.emit_stmt_unmarked(stmt))
    }

    fn emit_stmt_unmarked(&mut self, stmt: &Stmt) -> Result<(), EmitError> {
        match stmt {
            Stmt::Let(l) => {
                let name = match &l.binding {
                    LetBinding::Name(name) => name,
                    LetBinding::Pattern(p) => return self.emit_destructuring_let(p, &l.value),
                };
                // `let` (not `const`): a `mut` statement may reassign it later.
                let ty = match &l.ty {
                    Some(te) => format!(": {}", self.ty(te)?),
                    None => String::new(),
                };
                match &l.value {
                    // A `match` that is the WHOLE initializer never needs the value
                    // IIFE: declare the binding, then lower the match as a statement
                    // `switch` whose value arms assign it and whose block arms keep
                    // function-level `return`. Doing this unconditionally (rather
                    // than only when an arm is a block) is what makes an `await` arm
                    // legal (no synchronous arrow wrapping it, TS1308), keeps a
                    // self-referential accumulator out of circular inference
                    // (TS7024), and lets a block arm appear at all. The
                    // `default: throw` on an exhaustive switch keeps `tsc`'s
                    // definite-assignment happy.
                    Expr::Match { scrutinee, arms, .. } => {
                        // When an arm also binds `name` (a destructured field
                        // of the same name, or a `let` in a block arm), the
                        // arm's `const` would shadow the declaration this
                        // statement is assigning, emitting `const x = __m0.x;
                        // x = x;`. Route the assignment through a synthesized
                        // temporary in that case and copy it out afterward. The
                        // non-colliding case — every program that has ever
                        // compiled — emits byte-identical TS.
                        //
                        // `let _ = match ..` discards, as `let _ = expr` does
                        // below: the arms assign a temporary and nothing is
                        // declared under `_`, so two of them in one scope do
                        // not redeclare it (G928, TS2451).
                        let discard = name.as_ref() == "_";
                        let target = if discard || match_binds_name(arms, name.as_ref()) {
                            let t = self.fresh_temp("__a");
                            self.line(&format!("let {t}{ty};"));
                            Some(t)
                        } else {
                            self.line(&format!("let {name}{ty};"));
                            None
                        };
                        let assign = target.clone().unwrap_or_else(|| name.to_string());
                        let prev = self.assign_target.borrow_mut().replace(assign);
                        let res = self.emit_scoped_match(
                            scrutinee,
                            arms,
                            ArmTerm::Assign,
                            target.is_some() && !discard,
                        );
                        *self.assign_target.borrow_mut() = prev;
                        res?;
                        if let (Some(t), false) = (target, discard) {
                            self.line(&format!("let {name}{ty} = {t};"));
                        }
                    }
                    _ => {
                        // `emit_value` hoists any `?` in the initializer first, so
                        // both a whole-value `?` (`let x = E?`) and a mid-chain `?`
                        // (`let x = await f()?.g()`) propagate the `Err` and bind
                        // the `Ok` payload.
                        let value = self.emit_value(&l.value)?;
                        if name.as_ref() == "_" {
                            // `let _ = expr` discards. It is the spelling the
                            // unused-binding lint tells you to use, so a function
                            // that ignores two results writes it twice, and two
                            // `const _` in one scope is a `tsc` redeclaration
                            // error about a variable the author never meant to
                            // declare. Emitting the initializer as a statement
                            // keeps the effect, drops the binding, and cannot
                            // collide. A named `_foo` still binds.
                            self.line(&format!("{value};"));
                        } else {
                            self.line(&format!("let {name}{ty} = {value};"));
                        }
                    }
                }
            }
            Stmt::Mut(m) => match &m.kind {
                // `mut <lvalue> = match { ... }`: the mirror of the `let` case
                // above. The lvalue is rendered first (so `a.b` and `a[i]` work)
                // and becomes the assign target; no declaration is emitted, since
                // the binding already exists.
                MutKind::Assign {
                    target,
                    value: Expr::Match { scrutinee, arms, .. },
                } => {
                    let t = self.lvalue(target)?;
                    // Same shadowing guard as the `let` case: an arm binding
                    // that shares a name with the lvalue would make the arm's
                    // `const` the thing assigned.
                    let tmp = if lvalue_mentions_match_binding(arms, &t) {
                        let tmp = self.fresh_temp("__a");
                        self.line(&format!("let {tmp};"));
                        Some(tmp)
                    } else {
                        None
                    };
                    let assign = tmp.clone().unwrap_or_else(|| t.clone());
                    let prev = self.assign_target.borrow_mut().replace(assign);
                    let res =
                        self.emit_scoped_match(scrutinee, arms, ArmTerm::Assign, tmp.is_some());
                    *self.assign_target.borrow_mut() = prev;
                    res?;
                    if let Some(tmp) = tmp {
                        self.line(&format!("{t} = {tmp};"));
                    }
                }
                MutKind::Assign { target, value } => {
                    // `emit_value` hoists any `?` in the RHS (like `let`),
                    // emitting the unwrap before this assignment; the target
                    // is a plain lvalue and needs no hoisting. Its own operands
                    // are read before the RHS runs, so they are held first.
                    let t = if contains_hoistable_try(value) {
                        let target = self.settle_place(target.clone())?;
                        self.lvalue(&target)?
                    } else {
                        self.lvalue(target)?
                    };
                    let v = self.emit_value(value)?;
                    self.line(&format!("{t} = {v};"));
                }
                MutKind::MethodCall { call } => {
                    let v = self.emit_value(call)?;
                    self.line(&format!("{v};"));
                }
            },
            Stmt::Return(r) => match &r.value {
                // A `return match { ... }` lowers to a `switch` statement so
                // that `return` keeps its function-return semantics (an IIFE
                // would capture the return). Each arm returns its value.
                Some(Expr::Match { scrutinee, arms, .. }) => {
                    self.emit_match_dispatch(scrutinee, arms, ArmTerm::Return)?;
                }
                Some(v) => {
                    let v = self.emit_value(v)?;
                    self.emit_return(&v);
                }
                None => self.line("return;"),
            },
            Stmt::For(f) => {
                let iter = self.expr(&f.iter)?;
                let header = match f.bindings.as_slice() {
                    // `for x in xs` over an array/iterable: a `for...of`.
                    //
                    // Except over `array.range(n)`, which is the shape everyone
                    // reaches for to count. `range` *builds* an n-element array
                    // and the loop then walks it, so the idiom that reads like a
                    // counting loop allocates one array per execution. Measured
                    // over an 81-element scan, 200k rounds: `for c in cells` 40
                    // ms, `array.filter` with a closure 72 ms, and this form 168
                    // ms — the slowest of the three, and the one an outside
                    // team's benchmark recommended for a hot path (G117). It
                    // lowers to a counting `for` instead, which allocates
                    // nothing and is what a reader already assumes it is.
                    //
                    // The counter is a temporary, and the loop variable a
                    // `const` in the body. A bound that reads an outer `i` then
                    // reads that one and not the loop's own, and `mut i` is
                    // refused as it is in a `for...of`.
                    [v] => {
                        let v = &v.name;
                        match self.counting_range(&f.iter)? {
                            Some(bounds) => {
                                let at = self.fresh_temp("__i");
                                let end = self.fresh_temp("__end");
                                let header = format!(
                                    "for (let {at} = {}, {end} = {}; {at} < {end}; {at}++) ",
                                    bounds.start, bounds.end
                                );
                                return self.emit_loop(&header, Some((v, &at)), &f.body);
                            }
                            None => format!("for (const {v} of {iter}) "),
                        }
                    }
                    // `for k, v in it` over key/value pairs. An array's pairs are
                    // `it.entries()` — the index is a NUMBER. A record is a plain
                    // object, so its pairs are `Object.entries(it)` — the key is a
                    // STRING.
                    //
                    // The two differ, so a wrong guess is a wrong program, not a
                    // style choice. This used to default to the record form when
                    // the iterand's type was unknown, which made the index a
                    // string at run time in a build reporting no diagnostics and
                    // a clean `tsc --strict`: `index + 1` computed `"01"`. A
                    // value Glyph cannot see the type of takes that path, and
                    // the `Ok` payload of a generic record's `parse` is one.
                    //
                    // A known type still emits the direct form. An unknown one
                    // defers to the run time, which knows exactly what the value
                    // is when the compiler does not.
                    [k, v] => {
                        let (k, v) = (&k.name, &v.name);
                        let pairs = match self.iter_shape(&f.iter) {
                            IterShape::Array => format!("{iter}.entries()"),
                            IterShape::Record => format!("{}.entries({iter})", self.g("Object")),
                            // Written bare, like `__glyph_key` and
                            // `__glyph_eq`: a Glyph runtime global the bootstrap
                            // installs, not a JS one a module could shadow.
                            IterShape::Unknown => format!("__glyph_pairs({iter})"),
                            IterShape::DeclaredUnknown => {
                                format!("(__glyph_pairs({iter}) as Iterable<[unknown, unknown]>)")
                            }
                        };
                        format!("for (const [{k}, {v}] of {pairs}) ")
                    }
                    _ => {
                        return Err(EmitError::Unsupported {
                            construct: "a `for` loop with more than two bindings",
                            span: f.span,
                        })
                    }
                };
                self.emit_loop(&header, None, &f.body)?;
            }
            Stmt::Loop(l) => {
                self.emit_loop("while (true) ", None, &l.body)?;
            }
            // A user `break`/`continue` always targets the enclosing loop. When
            // that loop is labeled (the jump is buried in a `match`, i.e. a
            // `switch`, that would otherwise capture it), emit the labeled form.
            Stmt::Break(_) => self.line(&self.loop_jump("break")),
            Stmt::Continue(_) => self.line(&self.loop_jump("continue")),
            // A `defer` reached here has no following statements to guard (the
            // sequence emitters wrap the rest of a block in `try`/`finally` when
            // a defer precedes it); running it in place is the equivalent effect.
            Stmt::Defer(d) => {
                let v = self.emit_value(&d.expr)?;
                self.line(&format!("{v};"));
            }
            Stmt::Expr(Expr::Match { scrutinee, arms, .. }) => {
                // A statement-position `match` runs each arm for its effects
                // and `break`s out of the switch.
                self.emit_match_dispatch(scrutinee, arms, ArmTerm::Break)?;
            }
            Stmt::Expr(Expr::Postfix {
                op: PostfixOp::Try,
                operand,
                ..
            }) => {
                // A bare `E?` statement: propagate `Err`, discard the `Ok` value.
                self.emit_try_unwrap(operand)?;
            }
            Stmt::Expr(e) => {
                let s = self.emit_value(e)?;
                self.line(&format!("{s};"));
            }
        }
        Ok(())
    }

    /// Emit a loop (`while`/`for`) given its already-rendered header (ending in a
    /// space) and body. The loop is labeled iff its body contains a
    /// `break`/`continue` that a lowered `match` (a `switch`) would capture, so
    /// the labeled jump reaches the loop instead of breaking only the switch.
    /// The label (or `None`) is pushed for the body so `break`/`continue` read
    /// it, then popped.
    ///
    /// `binding` is a loop variable the body declares from a counter, as
    /// `(name, counter)`. A `let` of the same name in the body shadows it, so
    /// the body is then a block of its own inside that declaration.
    fn emit_loop(
        &mut self,
        header: &str,
        binding: Option<(&Ident, &str)>,
        body: &Block,
    ) -> Result<(), EmitError> {
        let label = if loop_body_needs_label(body) {
            Some(self.fresh_temp("__loop"))
        } else {
            None
        };
        self.pad();
        if let Some(l) = &label {
            self.out.push_str(&format!("{l}: "));
        }
        self.out.push_str(header);
        self.loop_labels.push(label);
        let r = match binding {
            None => self.emit_block(body),
            Some((name, counter)) => {
                self.out.push_str("{\n");
                self.indent += 1;
                self.line(&format!("const {name} = {counter};"));
                let shadowed = body
                    .stmts
                    .iter()
                    .any(|s| matches!(s, Stmt::Let(l) if let_binds_name(&l.binding, name)));
                let r = if shadowed {
                    self.pad();
                    let r = self.emit_block(body);
                    self.out.push('\n');
                    r
                } else {
                    self.emit_void_stmts(&body.stmts)
                };
                self.indent -= 1;
                self.pad();
                self.out.push('}');
                r
            }
        };
        self.loop_labels.pop();
        r?;
        self.out.push('\n');
        Ok(())
    }

    /// Render a `break`/`continue` statement for the innermost enclosing loop,
    /// labeled when that loop carries a label (see `emit_loop`).
    fn loop_jump(&self, kw: &str) -> String {
        match self.loop_labels.last() {
            Some(Some(label)) => format!("{kw} {label};"),
            _ => format!("{kw};"),
        }
    }

    /// Emit the inlined unwrap of a `?` operand: bind the operand `Result` to a
    /// fresh temporary, propagate an `Err` by returning it from the enclosing
    /// function, and return the temporary's name so the caller can read its
    /// `Ok` payload (`<tmp>.value`). The typechecker has already proven the
    /// operand is a `Result` and the function returns a compatible `Result`.
    fn emit_try_unwrap(&mut self, operand: &Expr) -> Result<String, EmitError> {
        self.emit_try_unwrap_in(operand, false)
    }

    /// `emit_try_unwrap`, saying whether the `?` sits where it is evaluated
    /// only on some paths (see `hoist_tries_at`).
    ///
    /// G805: a `match` operand with a block arm, or with a `?` in an arm,
    /// cannot be an arrow's body, since a `return` or a propagated `Err` there
    /// would leave the arrow and not the function. Where the `?` always runs,
    /// the match is lowered the way a `let` initializer is, into a fresh
    /// temporary each arm assigns, and the temporary is unwrapped. A block
    /// arm's `return` and an arm's `?` then leave the function. Any other
    /// `match` keeps its value arrow byte for byte, and under a condition the
    /// refusal stays.
    fn emit_try_unwrap_in(&mut self, operand: &Expr, conditional: bool) -> Result<String, EmitError> {
        let op = match operand {
            Expr::Match { scrutinee, arms, .. }
                if !conditional && match_needs_statement_lowering(arms) =>
            {
                let t = self.fresh_temp("__m");
                self.line(&format!("let {t};"));
                let prev = self.assign_target.borrow_mut().replace(t.clone());
                let res = self.emit_scoped_match(scrutinee, arms, ArmTerm::Assign, false);
                *self.assign_target.borrow_mut() = prev;
                res?;
                t
            }
            _ => self.expr(operand)?,
        };
        let r = self.fresh_temp("__r");
        self.line(&format!("const {r} = {op};"));
        // Propagate by re-wrapping the error (`Err(__r.value)`, a
        // `Result<never, E>`) rather than returning `__r` itself. The re-wrap is
        // assignable to any `Result<Y, E>` the enclosing function returns, which
        // `return __r` is not once `Result` carries `T`-dependent combinator
        // methods. `used_try` triggers the generated `Err` import.
        self.used_try.set(true);
        self.line(&format!(
            "if ({r}.{TAG} === \"{RESULT_ERR}\") {{ return {ERR_CTOR}({r}.{PAYLOAD}); }}"
        ));
        Ok(r)
    }

    /// D48: `let [a, b] = value` as a TypeScript array destructuring.
    ///
    /// Written `let`, so a `mut` can reassign a name, and with the initializer
    /// wrapped as `(value) satisfies readonly [unknown, ...]`. The clause is
    /// written for every initializer the checker lets through, a written array
    /// literal as well as a value only `tsc` can see:
    ///
    /// - for an npm value it is the proof of length the checker could not
    ///   give, refused by `tsc` (TS1360) for an array or a tuple of another
    ///   arity;
    /// - for a written literal it makes `tsc` read the literal as a tuple, so
    ///   each name takes its own element's type the way the checker gave it,
    ///   where `let [a, b] = [1, "x"]` alone would give both `string | number`.
    ///
    /// A `match` initializer is assigned into a temporary first, through the
    /// statement-level lowering a named `let` uses, and destructured after it.
    fn emit_destructuring_let(&mut self, pattern: &Pattern, value: &Expr) -> Result<(), EmitError> {
        let init = match value {
            Expr::Match { scrutinee, arms, .. } => {
                let t = self.fresh_temp("__a");
                self.line(&format!("let {t};"));
                let scoped = pattern
                    .bindings()
                    .iter()
                    .any(|(n, _)| match_binds_name(arms, n.as_ref()));
                let prev = self.assign_target.borrow_mut().replace(t.clone());
                let res = self.emit_scoped_match(scrutinee, arms, ArmTerm::Assign, scoped);
                *self.assign_target.borrow_mut() = prev;
                res?;
                t
            }
            // `emit_value` hoists a `?` first, so `let [a, b] = f()?` binds
            // from the `Ok` payload.
            _ => self.emit_value(value)?,
        };
        self.line(&format!(
            "let {} = ({init}) satisfies {};",
            destructure_target(pattern),
            destructure_shape(pattern)
        ));
        Ok(())
    }

    /// Emit an expression that is a statement's value (a `let`/`return`/tail
    /// value, or a bare expression statement). Any `?` nested inside it (a
    /// mid-chain `?`, a `?` in an argument, etc.) is first hoisted to preceding
    /// statements; the returned string is the value with each `?` replaced by
    /// its unwrapped `Ok` payload. A `?` that is the whole statement value is
    /// also handled here, so the statement emitter need not special-case it.
    fn emit_value(&mut self, e: &Expr) -> Result<String, EmitError> {
        if contains_hoistable_try(e) {
            // Place each `await` on the head async call of its spine BEFORE
            // hoisting, so a mid-chain `?` whose operand is that call hoists the
            // AWAITED result (`const __r = await load(p)`), not the pending
            // Promise. Without this the `Err` guard tests `Promise.tag` (always
            // false) and the chain reads `Promise.value` (a runtime crash).
            let placed = place_awaits(e);
            let lifted = self.hoist_tries(&placed)?;
            self.expr(&lifted)
        } else {
            self.expr(e)
        }
    }

    /// Hoist every `?` nested in `e` out to a preceding statement: for each, in
    /// evaluation order, emit its inlined unwrap (`emit_try_unwrap`) and replace
    /// the `?` with a read of the temporary's `Ok` payload (`__rN.value`).
    /// Returns the rewritten expression, which is free of `?` and so emits
    /// through `expr` directly.
    ///
    /// Does not descend into a lambda body or a nested `match`/JSX: a `?` there
    /// belongs to that construct's own statement context and is hoisted when it
    /// is emitted.
    ///
    /// `emit_value` runs `place_awaits` first, so when a `?` operand is an
    /// awaited call the `await` already sits on that call and the hoisted temp
    /// holds the awaited `Result` rather than a pending Promise.
    ///
    /// A statement in front of the expression runs before all of it, and
    /// evaluation is left to right, so what the expression would have done
    /// before the `?` moves in front with it: an earlier operand is held in a
    /// temporary (`settle`), and an operand that may be skipped is evaluated
    /// inside an `if` (`hoist_short_circuit`, `hoist_optional_chain`).
    fn hoist_tries(&mut self, e: &Expr) -> Result<Expr, EmitError> {
        self.hoist_tries_at(e, false)
    }

    /// `hoist_tries`, saying whether `e` is evaluated only on some paths: the
    /// right operand of `&&`, `||` or `??`, or an argument of a call through
    /// `?.`. A `match` with block arms before `?` is lowered to statements
    /// only where it always runs (`emit_try_unwrap_in`); under a condition it
    /// keeps the refusal it had.
    fn hoist_tries_at(&mut self, e: &Expr, conditional: bool) -> Result<Expr, EmitError> {
        Ok(match e {
            Expr::Postfix {
                op: PostfixOp::Try,
                operand,
                span,
            } => {
                let operand = self.hoist_tries_at(operand, conditional)?;
                let r = self.emit_try_unwrap_in(&operand, conditional)?;
                Expr::Member {
                    object: Box::new(Expr::Ident {
                        name: Arc::from(r.as_str()),
                        span: *span,
                    }),
                    field: Arc::from(PAYLOAD),
                    optional: false,
                    span: *span,
                }
            }
            Expr::Binary {
                op: BinOp::LogicalAnd | BinOp::LogicalOr | BinOp::NullishCoalesce,
                right,
                ..
            } if contains_hoistable_try(right) => self.hoist_short_circuit(e, conditional)?,
            _ if try_past_optional_link(e) => self.hoist_optional_chain(e, conditional)?,
            Expr::Binary {
                op,
                left,
                right,
                span,
            } => {
                let mut left = self.hoist_tries_at(left, conditional)?;
                if contains_hoistable_try(right) {
                    left = self.settle(left)?;
                }
                Expr::Binary {
                    op: *op,
                    left: Box::new(left),
                    right: Box::new(self.hoist_tries_at(right, conditional)?),
                    span: *span,
                }
            }
            Expr::Unary { op, operand, span } => Expr::Unary {
                op: *op,
                operand: Box::new(self.hoist_tries_at(operand, conditional)?),
                span: *span,
            },
            Expr::Call {
                callee,
                type_args,
                args,
                span,
            } => {
                let mut callee = self.hoist_tries_at(callee, conditional)?;
                if args.iter().any(contains_hoistable_try) {
                    callee = self.settle_place(callee)?;
                }
                let last = args.iter().rposition(contains_hoistable_try);
                let mut new_args = Vec::with_capacity(args.len());
                for (i, a) in args.iter().enumerate() {
                    let a = self.hoist_tries_at(a, conditional)?;
                    new_args.push(if Some(i) < last { self.settle_in_place(a)? } else { a });
                }
                Expr::Call {
                    callee: Box::new(callee),
                    type_args: type_args.clone(),
                    args: new_args,
                    span: *span,
                }
            }
            Expr::Member {
                object,
                field,
                optional,
                span,
            } => Expr::Member {
                object: Box::new(self.hoist_tries_at(object, conditional)?),
                field: field.clone(),
                optional: *optional,
                span: *span,
            },
            Expr::Index {
                object,
                index,
                span,
            } => {
                let mut object = self.hoist_tries_at(object, conditional)?;
                if contains_hoistable_try(index) {
                    object = self.settle(object)?;
                }
                Expr::Index {
                    object: Box::new(object),
                    index: Box::new(self.hoist_tries_at(index, conditional)?),
                    span: *span,
                }
            }
            Expr::Await { expr, span } => Expr::Await {
                expr: Box::new(self.hoist_tries_at(expr, conditional)?),
                span: *span,
            },
            Expr::Array { elements, span } => {
                let last = elements.iter().rposition(|el| match el {
                    ArrayElem::Expr(e) | ArrayElem::Spread(e) => contains_hoistable_try(e),
                });
                let mut els = Vec::with_capacity(elements.len());
                for (i, el) in elements.iter().enumerate() {
                    let el = match el {
                        ArrayElem::Expr(e) => ArrayElem::Expr(self.hoist_tries_at(e, conditional)?),
                        ArrayElem::Spread(e) => ArrayElem::Spread(self.hoist_tries_at(e, conditional)?),
                    };
                    els.push(if Some(i) < last { self.settle_elem(el)? } else { el });
                }
                Expr::Array {
                    elements: els,
                    span: *span,
                }
            }
            Expr::Object { fields, span } => {
                let last = fields.iter().rposition(|f| match f {
                    ObjectField::KeyValue { value, .. } | ObjectField::Spread { value, .. } => {
                        contains_hoistable_try(value)
                    }
                });
                let mut fs = Vec::with_capacity(fields.len());
                for (i, f) in fields.iter().enumerate() {
                    let f = match f {
                        ObjectField::KeyValue { key, key_span, value, span } => ObjectField::KeyValue {
                            key: key.clone(),
                            key_span: *key_span,
                            value: self.hoist_tries_at(value, conditional)?,
                            span: *span,
                        },
                        ObjectField::Spread { value, span } => ObjectField::Spread {
                            value: self.hoist_tries_at(value, conditional)?,
                            span: *span,
                        },
                    };
                    fs.push(if Some(i) < last { self.settle_field(f)? } else { f });
                }
                Expr::Object {
                    fields: fs,
                    span: *span,
                }
            }
            Expr::TemplateString { parts, span } => {
                let last = parts.iter().rposition(|p| match p {
                    TemplatePart::Expr { value, .. } => contains_hoistable_try(value),
                    TemplatePart::Text { .. } => false,
                });
                let mut ps = Vec::with_capacity(parts.len());
                for (i, p) in parts.iter().enumerate() {
                    let p = match p {
                        TemplatePart::Text { content, span } => TemplatePart::Text {
                            content: content.clone(),
                            span: *span,
                        },
                        TemplatePart::Expr { value, span } => TemplatePart::Expr {
                            value: self.hoist_tries_at(value, conditional)?,
                            span: *span,
                        },
                    };
                    ps.push(if Some(i) < last { self.settle_part(p)? } else { p });
                }
                Expr::TemplateString {
                    parts: ps,
                    span: *span,
                }
            }
            // Leaves, and the opaque lambda/match/JSX constructs, carry no
            // hoistable `?` of their own: clone unchanged.
            other => other.clone(),
        })
    }

    /// Lower `a && b`, `a || b` or `a ?? b` whose right side holds a `?`, so
    /// the right side runs only when the operator reaches it: the result is a
    /// temporary, and the right side, with its unwraps, sits inside an `if`.
    ///
    /// Over two `bool`s a skipped right side leaves the value the left one had
    /// to have. Over a side the checker cannot type the result is one of the
    /// two values, as in JavaScript, so the left one is held to give it back.
    fn hoist_short_circuit(&mut self, e: &Expr, conditional: bool) -> Result<Expr, EmitError> {
        let Expr::Binary { op, left, right, span } = e else {
            return Ok(e.clone());
        };
        let is_bool = |x: &Expr| matches!(self.types.get(x.span()), Ty::Prim(Primitive::Bool));
        let bools = is_bool(left) && is_bool(right);
        let left = self.hoist_tries_at(left, conditional)?;
        let t = self.fresh_temp("__t");
        // What the result is when the right side is skipped, and the test that
        // the right side runs.
        let (skipped, runs) = if *op != BinOp::NullishCoalesce && bools {
            let cond = self.expr(&left)?;
            let (value, runs) = match op {
                BinOp::LogicalAnd => ("false", cond),
                _ => ("true", format!("!{cond}")),
            };
            self.line(&format!("let {t} = {value};"));
            (None, runs)
        } else {
            let held = match self.settle(left)? {
                Expr::Ident { name, .. } => name.to_string(),
                other => self.hold(&other)?.0,
            };
            // A literal takes its type from the place it stands in, which for a
            // default is the left side. So can a call, where the result is a
            // value for certain: the annotation leaves null out.
            let from_place = match right.as_ref() {
                Expr::Array { .. } | Expr::Object { .. } => true,
                Expr::Call { callee, .. } if self.constructs_variant(callee) => true,
                _ => {
                    let ty = self.types.get(e.span());
                    !matches!(ty, Ty::Unknown | Ty::UnknownTop)
                        && prelude_app(self.prelude, ty, "Nullable").is_none()
                        && self.takes_type_from_place(right)
                }
            };
            let ty = if *op == BinOp::NullishCoalesce && from_place {
                format!(": typeof {held} & {{}}")
            } else {
                String::new()
            };
            self.line(&format!("let {t}{ty};"));
            let runs = match op {
                BinOp::LogicalAnd => held.clone(),
                BinOp::LogicalOr => format!("!{held}"),
                _ => format!("{held} === null || {held} === undefined"),
            };
            (Some(held), runs)
        };
        self.line(&format!("if ({runs}) {{"));
        self.indent += 1;
        let right = self.hoist_tries_at(right, true)?;
        let v = self.expr(&right)?;
        self.line(&format!("{t} = {v};"));
        self.indent -= 1;
        match skipped {
            Some(held) => self.line(&format!("}} else {{ {t} = {held}; }}")),
            None => self.line("}"),
        }
        Ok(Expr::Ident {
            name: Arc::from(t.as_str()),
            span: *span,
        })
    }

    /// Lower a `?.` chain with a `?` in an argument or index past the link
    /// (`a?.f(g()?)`), which runs only when the link's object is there. The
    /// object is held, the rest of the chain is evaluated inside an `if` that
    /// tests it, and an absent object leaves the result `undefined`.
    fn hoist_optional_chain(&mut self, e: &Expr, conditional: bool) -> Result<Expr, EmitError> {
        let Some(object) = optional_link_object(e) else {
            return Ok(e.clone());
        };
        let object = self.hoist_tries_at(object, conditional)?;
        let held = match self.settle(object)? {
            Expr::Ident { name, .. } => name.to_string(),
            other => self.hold(&other)?.0,
        };
        let t = self.fresh_temp("__t");
        self.line(&format!("let {t};"));
        self.line(&format!("if ({held} !== null && {held} !== undefined) {{"));
        self.indent += 1;
        let rest = self.hoist_tries_at(&with_link_object(e, &held), true)?;
        let v = self.expr(&rest)?;
        self.line(&format!("{t} = {v};"));
        self.indent -= 1;
        self.line("}");
        Ok(Expr::Ident {
            name: Arc::from(t.as_str()),
            span: e.span(),
        })
    }

    /// Bind `e`'s value to a fresh `const`: its name, and a read of it that
    /// keeps `e`'s span, so a type looked up for the read is `e`'s.
    fn hold(&mut self, e: &Expr) -> Result<(String, Expr), EmitError> {
        let v = self.expr(e)?;
        let t = self.fresh_temp("__t");
        self.line(&format!("const {t} = {v};"));
        let read = Expr::Ident {
            name: Arc::from(t.as_str()),
            span: e.span(),
        };
        Ok((t, read))
    }

    /// `e`, an operand evaluated before a `?` that is about to be hoisted, in
    /// a form that means the same after the hoisted statements have run: an
    /// operand they cannot affect is `e` itself, and any other is held.
    ///
    /// A record, an array, a template or a variant is held by its parts. It
    /// has no effect of its own, and in place it keeps the type its position
    /// gives its literals, which a `const` would widen.
    fn settle(&mut self, e: Expr) -> Result<Expr, EmitError> {
        if self.is_settled(&e) {
            return Ok(e);
        }
        Ok(match e {
            Expr::Array { elements, span } => {
                let mut els = Vec::with_capacity(elements.len());
                for el in elements {
                    els.push(self.settle_elem(el)?);
                }
                Expr::Array { elements: els, span }
            }
            Expr::Object { fields, span } => {
                let mut fs = Vec::with_capacity(fields.len());
                for f in fields {
                    fs.push(self.settle_field(f)?);
                }
                Expr::Object { fields: fs, span }
            }
            Expr::TemplateString { parts, span } => {
                let mut ps = Vec::with_capacity(parts.len());
                for p in parts {
                    ps.push(self.settle_part(p)?);
                }
                Expr::TemplateString { parts: ps, span }
            }
            Expr::Call {
                callee,
                type_args,
                args,
                span,
            } if self.constructs_variant(&callee) => {
                let mut new_args = Vec::with_capacity(args.len());
                for a in args {
                    new_args.push(self.settle_in_place(a)?);
                }
                Expr::Call {
                    callee,
                    type_args,
                    args: new_args,
                    span,
                }
            }
            Expr::Binary {
                op: op @ (BinOp::LogicalAnd | BinOp::LogicalOr | BinOp::NullishCoalesce),
                left,
                right,
                span,
            } if self.is_settled(&right) => Expr::Binary {
                op,
                left: Box::new(self.settle_in_place(*left)?),
                right,
                span,
            },
            Expr::Match {
                scrutinee,
                arms,
                span,
            } if arms_are_literals(&arms) => Expr::Match {
                scrutinee: Box::new(self.settle(*scrutinee)?),
                arms,
                span,
            },
            other => self.hold(&other)?.1,
        })
    }

    /// `settle` for an operand its place can type: an argument, an element or a
    /// field. A `const` would have to infer the type without that place, so
    /// `make()` for a `fn make<T>() -> Array<T>` would be an `Array<unknown>`
    /// and the `mode` of `xs.map(fn(x) { { mode: "fast" } })` a `string`.
    /// The expression therefore stays where it was, for `tsc` alone, in the
    /// branch of a conditional that never runs, and the other branch is the held
    /// value. The test is `0` and not `false`, because `tsc` drops what it has
    /// narrowed inside a branch it sees is dead.
    ///
    /// Held copies of `?` operands may annotate lambda parameters as `any`;
    /// the in-place dead-branch copy carries the checked types. A lambda
    /// parameter written without a type takes it from the place, which the
    /// held `const` does not have, so `id(fn(x) { x + 1 })` would fail there
    /// as an implicit `any`. The held copy runs and the dead copy is checked,
    /// so `tsc` still checks the lambda against the type its place gives it.
    /// This is the only place the emitter writes `any`.
    fn settle_in_place(&mut self, e: Expr) -> Result<Expr, EmitError> {
        if self.is_settled(&e) || !self.takes_type_from_place(&e) {
            return self.settle(e);
        }
        let v = self.expr(&e)?;
        let outer = std::mem::replace(&mut self.held_lambda_any, true);
        let held = self.expr(&e);
        self.held_lambda_any = outer;
        let held = held?;
        let t = self.fresh_temp("__t");
        self.line(&format!("const {t} = {held};"));
        Ok(Expr::Extern {
            raw: format!("{TYPED_IN_PLACE}{} : {t} as never", unmarked(&v)),
            span: e.span(),
        })
    }

    /// Whether the type `tsc` gives `e` can depend on where it stands: a call
    /// that may be generic, or a `match` or `??` over a value that is written
    /// out. A number or a `bool` is the same everywhere.
    fn takes_type_from_place(&self, e: &Expr) -> bool {
        if matches!(self.types.get(e.span()), Ty::Prim(p) if *p != Primitive::String) {
            return false;
        }
        match e {
            Expr::Call {
                callee, type_args, ..
            } => {
                let fixed = match self.types.get(callee.span()) {
                    Ty::Fn {
                        type_params: Some(params),
                        ..
                    } if params.is_empty() => true,
                    // A stdlib function or a built-in method, whose type
                    // parameters the checker does not list.
                    Ty::Fn { return_ty, .. } => is_made_of_primitives(return_ty),
                    _ => false,
                };
                type_args.is_empty() && !fixed && !self.constructs_variant(callee)
            }
            Expr::Await { expr, .. } => self.takes_type_from_place(expr),
            Expr::Match { arms, .. } => !arms_are_literals(arms),
            Expr::Binary {
                op: BinOp::NullishCoalesce,
                right,
                ..
            } => !self.is_settled(right),
            _ => false,
        }
    }

    /// `settle` for an array element. A spread reads the array's elements
    /// where it stands, so what is held is the copy.
    fn settle_elem(&mut self, el: ArrayElem) -> Result<ArrayElem, EmitError> {
        Ok(match el {
            ArrayElem::Expr(e) => ArrayElem::Expr(self.settle_in_place(e)?),
            ArrayElem::Spread(e) => {
                let span = e.span();
                let copy = Expr::Array {
                    elements: vec![ArrayElem::Spread(e)],
                    span,
                };
                ArrayElem::Spread(self.hold(&copy)?.1)
            }
        })
    }

    /// `settle` for a record field; a spread is copied as an array's is.
    fn settle_field(&mut self, f: ObjectField) -> Result<ObjectField, EmitError> {
        Ok(match f {
            ObjectField::KeyValue { key, key_span, value, span } => ObjectField::KeyValue {
                key,
                key_span,
                value: self.settle_in_place(value)?,
                span,
            },
            ObjectField::Spread { value, span } => {
                let copy = Expr::Object {
                    span: value.span(),
                    fields: vec![ObjectField::Spread { value, span }],
                };
                ObjectField::Spread {
                    value: self.hold(&copy)?.1,
                    span,
                }
            }
        })
    }

    /// `settle` for a template part.
    fn settle_part(&mut self, p: TemplatePart) -> Result<TemplatePart, EmitError> {
        Ok(match p {
            TemplatePart::Expr { value, span } => TemplatePart::Expr {
                value: self.settle(value)?,
                span,
            },
            text => text,
        })
    }

    /// `settle` for a callee or an assignment target: what it is reached
    /// through is held, and its last link stays, so a method keeps its
    /// receiver and an assignment its place.
    fn settle_place(&mut self, e: Expr) -> Result<Expr, EmitError> {
        Ok(match e {
            Expr::Member {
                object,
                field,
                optional,
                span,
            } if !self.is_settled(&object) => Expr::Member {
                object: Box::new(self.settle(*object)?),
                field,
                optional,
                span,
            },
            Expr::Index {
                object,
                index,
                span,
            } => Expr::Index {
                object: Box::new(self.settle(*object)?),
                index: Box::new(self.settle(*index)?),
                span,
            },
            e @ (Expr::Member { .. } | Expr::Ident { .. }) => e,
            other => self.settle(other)?,
        })
    }

    /// Whether evaluating `e` has no effect and gives the same value before
    /// and after any other expression runs. A field or element read is not
    /// that: a call in between can change what it reads.
    fn is_settled(&self, e: &Expr) -> bool {
        match e {
            Expr::Number { .. }
            | Expr::String { .. }
            | Expr::Bool { .. }
            | Expr::Void { .. }
            | Expr::Lambda { .. } => true,
            // A temporary of this emitter's own is never reassigned later, and
            // carries the span of the expression it holds.
            Expr::Ident { name, span } => {
                name.starts_with("__") || !self.assigned_in_expression(*span)
            }
            Expr::TemplateString { parts, .. } => parts.iter().all(|p| match p {
                TemplatePart::Expr { value, .. } => self.is_settled(value),
                TemplatePart::Text { .. } => true,
            }),
            Expr::Array { elements, .. } => elements
                .iter()
                .all(|el| matches!(el, ArrayElem::Expr(e) if self.is_settled(e))),
            Expr::Object { fields, .. } => fields.iter().all(
                |f| matches!(f, ObjectField::KeyValue { value, .. } if self.is_settled(value)),
            ),
            Expr::Unary { operand, .. } => self.is_settled(operand),
            Expr::Binary {
                op, left, right, ..
            } => {
                // `==` over anything but primitives compares what the two
                // sides hold.
                let by_value = matches!(op, BinOp::Eq | BinOp::NotEq)
                    && !(self.is_primitive_operand(left) && self.is_primitive_operand(right));
                !by_value && self.is_settled(left) && self.is_settled(right)
            }
            // The `Ok` payload of an unwrapped temporary, or a name reached
            // through a module or a type.
            Expr::Member { object, .. } => {
                matches!(object.as_ref(), Expr::Ident { name, .. } if name.starts_with("__r"))
                    || self.names_a_namespace(object)
            }
            Expr::Call { callee, args, .. } => {
                (self.constructs_variant(callee) && args.iter().all(|a| self.is_settled(a)))
                    || (args.is_empty() && self.makes_an_empty_value(callee))
            }
            // A `match` whose scrutinee and arms have no effect, such as one
            // choosing between two lambdas, needs no hold.
            Expr::Match { scrutinee, arms, .. } => {
                self.is_settled(scrutinee)
                    && arms
                        .iter()
                        .all(|a| matches!(&a.body, MatchArmBody::Expr(b) if self.is_settled(b)))
            }
            Expr::Extern { raw, .. } => raw.starts_with(TYPED_IN_PLACE),
            _ => false,
        }
    }

    /// Whether the name at `span` is a local that some `mut` inside an
    /// expression of this module reassigns: in a lambda, which a call can run,
    /// or in a block arm of a `match` that is an operand.
    fn assigned_in_expression(&self, span: Span) -> bool {
        let Some(ResolvedRef::Local(def)) = self.resolved.resolutions.get(span) else {
            return false;
        };
        self.expression_assigned
            .get_or_init(|| locals_assigned_in_expressions(self.module, self.resolved))
            .contains(&def)
    }

    /// Whether `e` names an imported module or a type, through which a member
    /// access reads a declaration and not a value's field.
    fn names_a_namespace(&self, e: &Expr) -> bool {
        let Expr::Ident { span, .. } = e else {
            return false;
        };
        match self.resolved.resolutions.get(*span) {
            Some(ResolvedRef::Prelude(_)) => true,
            Some(ResolvedRef::Module(id)) => self.resolved.symbols.table.get(id).is_some_and(|s| {
                matches!(
                    s.kind,
                    SymbolKind::ImportNamespace { .. }
                        | SymbolKind::ImportAlias { .. }
                        | SymbolKind::Type { .. }
                )
            }),
            _ => false,
        }
    }

    /// Whether a call of `callee` builds a tagged-union variant, which does
    /// nothing but hold its argument.
    fn constructs_variant(&self, callee: &Expr) -> bool {
        let (head, variant) = match callee {
            Expr::Ident { name, span } => (*span, name),
            Expr::Member { object, field, .. } => match object.as_ref() {
                Expr::Ident { span, .. } => (*span, field),
                _ => return false,
            },
            _ => return false,
        };
        let is_prelude = matches!(variant.as_ref(), "Ok" | "Err" | "Some");
        match self.resolved.resolutions.get(head) {
            Some(ResolvedRef::Prelude(_)) => is_prelude,
            Some(ResolvedRef::Module(id)) => match self.resolved.symbols.table.get(id).map(|s| &s.kind) {
                Some(SymbolKind::Variant { .. }) => true,
                Some(
                    SymbolKind::ImportNamespace { path }
                    | SymbolKind::ImportAlias { path, .. }
                    | SymbolKind::ImportNamed { path, .. },
                ) => {
                    let module = glyph_resolver::path_key(path);
                    (is_prelude && matches!(module.as_str(), "std/result" | "std/option"))
                        || self
                            .ctx
                            .decls
                            .imported_union_of_variant(&module, variant.as_ref())
                            .is_some()
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// Whether `callee`, called with no argument, is a stdlib function that
    /// makes an empty value. It has no effect, and its type argument comes
    /// from the place it stands in.
    fn makes_an_empty_value(&self, callee: &Expr) -> bool {
        [
            ("std/nullable", "none"),
            ("std/set", "create"),
            ("std/collections", "deque"),
        ]
        .iter()
        .any(|(module, name)| self.is_std_export_ref(callee, module, name))
    }

    /// A fresh synthesized temporary name (`__r0`, `__m1`, ...). Bumping the
    /// counter here keeps every call site from forgetting it.
    fn fresh_temp(&mut self, prefix: &str) -> String {
        let name = format!("{prefix}{}", self.tmp_counter);
        self.tmp_counter += 1;
        name
    }

    /// The variant names of the tagged union `ty` refers to, used to tell a
    /// bare-identifier arm (a no-payload variant) from a binding. Resolves a
    /// module-local `Ty::Named` to its `type X = | A | B` declaration; prelude
    /// unions and non-union (or unknown) types return None.
    ///
    /// This `Ty::Named` → `TypeDecl` → union chain is the third copy (after
    /// `assign.rs::resolve_named_union` and `owned.rs`); a public helper in
    /// `glyph-typechecker` that all three consume is a worthwhile cleanup.
    /// Whether `iter`'s inferred type is the prelude `Array` (`Array<T>` lowers
    /// to `App(Array, [T])`). Used to choose `it.entries()` (numeric index) over
    /// `Object.entries(it)` (string key) for a two-binding `for`. An unknown
    /// type (e.g. a value narrowed by an `is Array<..>` arm, before flow
    /// narrowing tracks it) answers false and falls back to the record form.
    /// The bounds of `array.range(n)` / `array.range_from(a, b)` when a
    /// single-binding `for` iterates one directly, so it can lower to a counting
    /// loop instead of walking a freshly-allocated array.
    ///
    /// Only a *direct* call qualifies. A range bound to a `let` first, or passed
    /// through anything, keeps the `for...of`: the value is a real array there
    /// and something else may hold it.
    ///
    /// Both bounds are emitted once, into the loop's own initializer, so a call
    /// in either position is evaluated exactly as often as `range` would have
    /// evaluated it. Emitting `i < f()` instead would call `f` every iteration.
    ///
    /// A bound is truncated as `range` truncates it, unless it is written so
    /// that it can only be whole. Its type does not say so: an `int` place
    /// accepts a `number` (D31).
    fn counting_range(&self, iter: &Expr) -> Result<Option<CountingRange>, EmitError> {
        match direct_range_call(self.module, iter) {
            Some(("range", [end])) => Ok(Some(CountingRange {
                start: "0".to_string(),
                end: self.range_bound(end)?,
            })),
            Some((_, [start, end])) => Ok(Some(CountingRange {
                start: self.range_bound(start)?,
                end: self.range_bound(end)?,
            })),
            _ => Ok(None),
        }
    }

    /// A bound of a counting loop, truncated unless it is plainly whole. A
    /// negative count needs no clamp: the loop does not start.
    fn range_bound(&self, e: &Expr) -> Result<String, EmitError> {
        let bound = self.expr(e)?;
        Ok(if self.is_plainly_whole(e) {
            bound
        } else {
            format!("{}.trunc({bound})", self.g("Math"))
        })
    }

    /// Whether `e` is a whole number by how it is written: a whole literal, a
    /// length, or a sum, difference or product of those.
    fn is_plainly_whole(&self, e: &Expr) -> bool {
        match e {
            Expr::Number { raw, .. } => raw.chars().all(|c| c.is_ascii_digit() || c == '_'),
            Expr::Unary {
                op: UnaryOp::Neg,
                operand,
                ..
            } => self.is_plainly_whole(operand),
            Expr::Binary {
                op: BinOp::Add | BinOp::Sub | BinOp::Mul,
                left,
                right,
                ..
            } => self.is_plainly_whole(left) && self.is_plainly_whole(right),
            Expr::Member { object, field, .. } if field.as_ref() == "length" => {
                let ty = self.types.get(object.span());
                matches!(ty, Ty::Prim(Primitive::String))
                    || prelude_app(self.prelude, ty, "Array").is_some()
            }
            Expr::Call { callee, .. } => {
                self.is_std_export_ref(callee, "std/array", "len")
                    || self.is_std_export_ref(callee, "std/string", "len")
            }
            _ => false,
        }
    }

    /// Whether an imported name has no runtime binding in its source module, so
    /// its import must carry the inline `type` modifier (G114).
    ///
    /// Two populations. The hand-written standard library declares names with
    /// `export type` and ships no value for them. And a Glyph type emits a
    /// runtime descriptor `const` under its own name **only when it has one**:
    /// a record, a tagged union, a refined primitive. A plain alias
    /// (`type Board = Array<Cell>`) emits `export type Board` alone, so
    /// importing it by name across modules has the same problem.
    ///
    /// Anything else — a function, a const, a variant constructor — is a value
    /// and must stay bare, because marking it `type` would elide the import and
    /// remove a binding the program needs.
    fn import_name_is_type_only(&self, module_path: &str, name: &str) -> bool {
        if glyph_resolver::is_stdlib_type_only(module_path, name) {
            return true;
        }
        let key = (module_path.to_string(), name.to_string());
        self.ctx.descriptorless_aliases.contains_key(&key)
    }

    /// What a two-binding `for`'s iterand is, as far as the checker can tell.
    ///
    /// The three answers are genuinely different, and collapsing `Unknown` into
    /// either of the others is how a loop index silently became a string. A
    /// record type answers `Record`; the prelude `Array` answers `Array`;
    /// anything the checker did not resolve answers `Unknown` and is settled at
    /// run time instead of guessed here.
    fn iter_shape(&self, iter: &Expr) -> IterShape {
        // The checker's reading through second names, local or imported, and
        // of a body it does not read, so the pairs and the bindings' types
        // come from one answer (G916).
        match self.types.pair_shape(iter.span()) {
            Some(PairShape::Array) => return IterShape::Array,
            Some(PairShape::Record) => return IterShape::Record,
            Some(PairShape::Opaque) => return IterShape::DeclaredUnknown,
            None => {}
        }
        let ty = self.types.get(iter.span());
        // The prelude's `Array`, by the checker's guard: the base has to carry
        // the prelude's own symbol, so a user's `Array<T>` is a record here.
        if prelude_app(self.prelude, ty, "Array").is_some() {
            return IterShape::Array;
        }
        match &ty {
            // A value the checker does not type is decided at run time the same
            // way, and its two bindings are the declared `unknown` the checker
            // gives them (G419). The helper's own declaration says `any`, which
            // let `let s: string = i` through `tsc` and crash at run time.
            Ty::Unknown => IterShape::DeclaredUnknown,
            // A declared `unknown` says nothing about the value's shape either:
            // it may hold an array, so the record form would bind a string
            // index (`i + 1` gave `"01"` inside an `is Array<unknown>` arm,
            // which does not narrow yet, G415). The run time decides, and the
            // bindings stay `unknown` for `tsc`.
            Ty::UnknownTop => IterShape::DeclaredUnknown,
            // A `Ty::Imported` crosses a module boundary with no shape attached,
            // so it is no more settled than `Unknown`.
            Ty::Imported { .. } => IterShape::Unknown,
            _ => IterShape::Record,
        }
    }

    fn union_variant_names(&self, ty: &Ty) -> Option<Vec<String>> {
        // A generic union applied to type arguments (`Box<string>`) is a
        // `Ty::App` over the union's `Ty::Named`; the base answers, so a match
        // on a generic union resolves its variants like a monomorphic one. The
        // base is then followed through second names (D46) by the checker's
        // own chain, so a match over `type Local = Shape` dispatches on the
        // variant set the checker requires of it (G224). Before the hop the
        // alias had no list here, and a lowercase variant under it lowered as
        // a binding that swallowed every value.
        let base = split_type_app(ty).0;
        let end = resolve_alias_chain(self.module, self.resolved, &self.lowerer, base);
        // A union declared in another module lowers to `Ty::Imported { module,
        // name }` rather than `Ty::Named` (this module's AST never sees the
        // declaration to walk). Its variant list is the checker's: the same
        // `imported_type_decl` query `required_variants` reads for the
        // exhaustiveness check, so the list the emitter dispatches on and the
        // list the checker required are one answer (G147, G214).
        if let Ty::Imported { module, name } = &end {
            return self.imported_union_variant_names(module.as_str(), name);
        }
        // `direct_type_decl` holds the prelude/module symbol-id collision
        // guard once: a prelude `Ty::Named` (a bare `Option`) cannot index an
        // unrelated module symbol through it.
        let td = direct_type_decl(self.module, self.resolved, &end)?;
        let TypeExpr::Union { variants, .. } = &td.body else {
            return None;
        };
        Some(variants.iter().map(|v| v.name.to_string()).collect())
    }

    /// The declaration the sibling module `module` declares under `name`, as
    /// the checker sees it: lowered on the declaring side, through the same
    /// `imported_type_decl` query the checker's exhaustiveness and payload
    /// rules read. `None` when no project module answers, which is also the
    /// answer on a surface with no project behind its context.
    fn imported_type_decl(&self, module: &str, name: &str) -> Option<ImportedTypeDecl> {
        self.ctx.decls.imported_type_decl(module, name)
    }

    /// The variant names of the union declared under `name` in the sibling
    /// module `module`, in declaration order, read the way the checker's
    /// `imported_union_variants` reads them: off the declaration as written,
    /// with no hop through a second name, so the emitter and the checker agree
    /// on which scrutinees have a variant list at all. `None` for a name the
    /// module does not declare as a union.
    fn imported_union_variant_names(&self, module: &str, name: &str) -> Option<Vec<String>> {
        let decl = self.imported_type_decl(module, name)?;
        let Ty::Union { variants } = &decl.body else {
            return None;
        };
        Some(variants.iter().map(|v| v.name.to_string()).collect())
    }

    /// The payload type of `variant` in the union `union` of the sibling
    /// module `module`, as the declaring module lowered it: an inline record
    /// payload is `Ty::Record`, a payload naming a type is `Ty::Imported`
    /// (or an application over one). The checker's `union_variant_payload`,
    /// without the generic substitution the emitter has no use for. `None`
    /// for a nullary variant, a variant the union does not declare, or a name
    /// that is not a union there.
    fn imported_variant_payload(&self, module: &str, union: &str, variant: &str) -> Option<Ty> {
        let decl = self.imported_type_decl(module, union)?;
        let Ty::Union { variants } = &decl.body else {
            return None;
        };
        variants
            .iter()
            .find(|v| v.name.as_ref() == variant)?
            .payload
            .clone()
    }

    /// Whether the variant `variant`, declared by some union of the sibling
    /// module `module`, carries a record payload. Keyed by module and variant
    /// rather than by union, on purpose: within one module a variant name
    /// identifies its union (two unions sharing one is E0100), and the type a
    /// scrutinee is declared with may reach that union through a second name
    /// the checker reads no variants through, so the union name a
    /// `Ty::Imported` carries is not what decides the payload's shape. The
    /// union is found through the trait's `imported_union_of_variant` and the
    /// payload through `imported_type_decl`, both the checker's queries.
    fn imported_variant_carries_record(&self, module: &str, variant: &str) -> bool {
        let Some((union, _)) = self.ctx.decls.imported_union_of_variant(module, variant) else {
            return false;
        };
        self.imported_variant_payload(module, &union, variant)
            .is_some_and(|p| matches!(p, Ty::Record { .. }))
    }

    /// Whether the variant named `variant` of the tagged union `ty` carries a
    /// record payload (spread flat into the scrutinee object as
    /// `{ tag, ...fields }`), as opposed to a single-value payload (stored under
    /// `value`) or no payload. A single-name binding `Variant(v)` must bind the
    /// whole scrutinee object for a record payload, but `scrutinee.value` for a
    /// single-value one. Prelude variants (`Ok`/`Err`/`Some`) are always
    /// single-value, so this returns false for them and for any type whose
    /// union declaration cannot be resolved (mirroring `union_variant_names`).
    fn variant_payload_is_record(&self, ty: &Ty, path: &[Ident]) -> bool {
        let variant = path.last().map(|v| v.as_ref()).unwrap_or("");
        // The same base and the same chain `union_variant_names` reads, so the
        // payload shape and the variant list come off one declaration.
        let base = split_type_app(ty).0;
        let end = resolve_alias_chain(self.module, self.resolved, &self.lowerer, base);
        // A stdlib union (`fs.ErrorKind`) is declared in no module. Its
        // variants are the compiler's own table, the one the checker binds a
        // payload from, and `Other({ code })` there is written inline, so it
        // is spread flat like a local union's inline record (G915).
        if let Ty::Named { symbol, path: tp } = &end {
            if symbol.0 == u32::MAX && tp.len() == 2 {
                if let Some(union) =
                    glyph_typechecker::builtin_union(&format!("std/{}", tp[0]), tp[1].as_ref())
                {
                    return union
                        .variants
                        .iter()
                        .find(|v| v.name == variant)
                        .is_some_and(|v| matches!(v.payload, Some(Ty::Record { .. })));
                }
            }
        }
        // The scrutinee is typed by an imported union, so its variant shapes
        // are read off the declaring module through the checker's resolver
        // rather than from this module's AST. Keying the lookup on the
        // scrutinee's *own* module makes the namespace spelling
        // (`err.BadLeadByte(v)`) resolve exactly as the named-import spelling
        // does, which the by-name fallback below cannot: that spelling never
        // binds the variant name in the consumer's symbol table.
        //
        // This is the deciding answer and so it comes first. The fallback below
        // asks only whether *some* symbol of this name is a record-payload
        // import, never what is being matched, so it gets `b.Hit(n)` wrong
        // whenever an unrelated `a.Hit` is also in scope.
        if let Ty::Imported { module, .. } = &end {
            return self.imported_variant_carries_record(module.as_str(), variant);
        }
        // The arm names the module itself: `q.Done(d)` under `import st as q`,
        // or `St.Done(d)` with `St` imported from `st`. A scrutinee the checker
        // did not pin to a `Ty::Imported` (a constructor call written in place,
        // `match q.Done({ n: 2 }) { ... }`) is then read off the module the
        // arm names, as `variants` and the rename reader read a qualified arm
        // (G812). It comes before the by-name fallback, which asks about any
        // symbol of this name and so gets `b.Hit(n)` wrong beside an `a.Hit`.
        if let Some(carries) = self.qualified_arm_carries_record(path) {
            return carries;
        }
        // Cross-module fallback for a scrutinee the checker did not pin to a
        // `Ty::Imported` (an inferred `let` bound to a cross-module call has no
        // type at all today). Resolve the variant to its source module via its
        // own `ImportNamed` symbol and consult the project registry.
        if self.imported_variant_is_record(variant) {
            return true;
        }
        let Some(td) = direct_type_decl(self.module, self.resolved, &end) else {
            return false;
        };
        let TypeExpr::Union { variants, .. } = &td.body else {
            return false;
        };
        variants
            .iter()
            .find(|v| v.name.as_ref() == variant)
            .is_some_and(|v| matches!(v.payload, Some(TypeExpr::Record { .. })))
    }

    /// For a constructor pattern written with a qualified path, whether its
    /// variant carries a record payload in the module the path's head names:
    /// a namespace or alias import of that module, or a type imported from
    /// it. `None` when the path is a bare name, the head names no imported
    /// module, or that module declares no union with this variant.
    fn qualified_arm_carries_record(&self, path: &[Ident]) -> Option<bool> {
        let [head, .., variant] = path else {
            return None;
        };
        let &sym_id = self.resolved.symbols.by_name.get(head.as_ref())?;
        let module = match &self.resolved.symbols.table.get(sym_id)?.kind {
            SymbolKind::ImportNamespace { path } | SymbolKind::ImportAlias { path, .. } => {
                glyph_resolver::path_key(path)
            }
            SymbolKind::ImportNamed { path, .. } => glyph_resolver::path_key(path),
            _ => return None,
        };
        self.ctx.decls.imported_union_of_variant(&module, variant.as_ref())?;
        Some(self.imported_variant_carries_record(&module, variant.as_ref()))
    }

    /// Whether `variant` is an imported record-payload variant, resolved via its
    /// own module's `ImportNamed` symbol and the declaring module's declaration.
    /// A same-module variant name shadows an import in `by_name`, so this only
    /// fires for a genuinely imported one.
    fn imported_variant_is_record(&self, variant: &str) -> bool {
        let Some(&sym_id) = self.resolved.symbols.by_name.get(variant) else {
            return false;
        };
        let Some(sym) = self.resolved.symbols.table.get(sym_id) else {
            return false;
        };
        let SymbolKind::ImportNamed { path, original } = &sym.kind else {
            return false;
        };
        self.imported_variant_carries_record(&glyph_resolver::path_key(path), original)
    }

    /// The type of an outer variant's payload, for a scrutinee whose payload is
    /// a type argument (`Result<T, E>`: `Err` -> `E`, `Ok`/`Some` -> `T`). Used
    /// by `degroup_nested_arms` to record the synthesized inner scrutinee's type
    /// so the inner match binds a record payload as the whole object, not
    /// `.value`. Returns `None` for a non-App type (a user union's variant
    /// payloads are not carried as type arguments — the rarer nested case).
    fn outer_variant_payload_ty(&self, scrutinee_ty: &Ty, outer: &str) -> Option<Ty> {
        let args = split_type_app(scrutinee_ty).1;
        match outer {
            "Ok" | "Some" => args.first().cloned(),
            "Err" => args.get(1).cloned(),
            _ => None,
        }
    }

    /// The type of a `match` scrutinee, consulting `synth_types` for synthesized
    /// temporaries the `TypeMap` doesn't know about, then the `TypeMap`, and
    /// for an undecided scrutinee the union its arms recovered (G735), which
    /// the arms are classified against and the `TypeMap` does not hold.
    fn scrutinee_ty(&self, expr: &Expr) -> Ty {
        if let Expr::Ident { name, .. } = expr {
            if let Some(ty) = self.synth_types.borrow().get(name.as_ref()) {
                return ty.clone();
            }
        }
        self.types.scrutinee_ty(expr.span()).clone()
    }

    /// The TypeScript type a read of `ty` must be re-asserted to, when
    /// TypeScript's assignment narrowing can pin it below the type Glyph gave
    /// it. `None` when it cannot, which is every other type.
    ///
    /// Glyph does not narrow a binding by what was last assigned to it: `let
    /// done = false` has type `bool` at every read, and `match done { true =>
    /// .., false => .. }` matches over both. TypeScript narrows, and its
    /// `boolean` is the union `true | false`, so the emitted `switch` gets a
    /// discriminant of type `false` and rejects the `true` arm with TS2678, an
    /// error naming a type the author never wrote, on a program Glyph itself
    /// found nothing wrong with. A D30 string-literal union is a union the same
    /// way, and a comparison against another member fails as TS2367 instead.
    /// An assignment inside a callback does not re-widen it either, which is
    /// what made the flag-set-in-a-`std/timers`-callback bridge uncompilable.
    ///
    /// The assertion re-states the type the checker already gave the value,
    /// so a literal outside the union still fails where it failed before
    /// (`m == "nope"` is still TS2367, and now names `Mode` rather than
    /// `"fast"`). It is not a no-op, though: `as` permits a downcast, so a
    /// value Glyph types as `bool` whose TypeScript type is `unknown` would
    /// now pass where the `switch` used to complain; a genuine model drift
    /// such as `string` against `bool` still errors, as TS2352 instead of
    /// TS2678. Asserting at the *write* instead (`"nope" as Mode`) is not an
    /// identity either, and would swallow the mismatch D30 leaves to `tsc`.
    fn narrowable_union_ts(&self, ty: &Ty) -> Option<String> {
        match ty {
            Ty::Prim(Primitive::Bool) => Some("boolean".to_string()),
            Ty::StringLiteralUnion(values) => Some(string_literal_union_ts(values)),
            // A union declared in another module carries its address, not its
            // literal set (G233), so the set is read from the declaration here.
            // The literals rather than the name: the name is in scope in the
            // emitted TypeScript under a named import and spelled
            // `modes.Mode` under a namespace one, and the assertion has to
            // read the same under both.
            Ty::Imported { module, name } => imported_string_literal_union_values(
                self.ctx.decls,
                module.as_str(),
                name.as_ref(),
            )
            .map(|values| string_literal_union_ts(&values)),
            // A named alias keeps its name (`mode as Mode`): the emitted cast
            // reads as the type the author declared, and the literal set stays
            // in one place.
            Ty::Named { path, .. } if self.named_alias_is_narrowable(ty) => {
                Some(path.iter().map(|s| s.as_ref()).collect::<Vec<_>>().join("."))
            }
            // A join the checker's binder formed (G648): each member as it is
            // re-stated on its own, so `Mode | "c"` reads as the set `tsc`
            // inferred. A member that cannot be re-stated leaves the value
            // as it was.
            Ty::LiteralJoin(members) => members
                .iter()
                .map(|m| self.narrowable_union_ts(m))
                .collect::<Option<Vec<_>>>()
                .map(|parts| parts.join(" | ")),
            _ => None,
        }
    }

    /// Whether a module-local `Ty::Named` aliases a type TypeScript treats as a
    /// union: `type Mode = "fast" | "slow"` (D30), or an alias of `bool`. Reads
    /// the declaration as written (one level, through `direct_type_decl`),
    /// which is what the pin compensates for: the narrowing TypeScript keeps
    /// is the one on the name the site was annotated with.
    fn named_alias_is_narrowable(&self, ty: &Ty) -> bool {
        let Some(td) = direct_type_decl(self.module, self.resolved, ty) else {
            return false;
        };
        match &td.body {
            TypeExpr::StringLiteralUnion { .. } => true,
            TypeExpr::Path { segments, .. } => {
                segments.len() == 1 && segments[0].as_ref() == "bool"
            }
            _ => false,
        }
    }

    /// One side of a `==`/`!=`, pinned back to its own type. Equality is the
    /// second place TypeScript's stale narrowing surfaces (TS2367, "no
    /// overlap"); see `narrowable_union_ts`. Like the `match` scrutinee, this
    /// is a read-site pin and does not consult the other operand: `done ==
    /// failed` between two `bool` bindings fails the same way `done == true`
    /// does, and there is no rule under which one should compile and the other
    /// should not. Nothing useful is suppressed, because TS2367 never fires
    /// between two operands TypeScript types as `boolean`. A literal operand is
    /// left alone: it has no narrowing to undo.
    fn compared_operand(&self, e: &Expr) -> Result<String, EmitError> {
        let rendered = self.expr(e)?;
        if matches!(e, Expr::Bool { .. } | Expr::String { .. }) {
            return Ok(rendered);
        }
        let ty = self.scrutinee_ty(e);
        Ok(match self.narrowable_union_ts(&ty) {
            Some(t) => format!("({rendered} as {t})"),
            None => rendered,
        })
    }

    /// Whether `e` reads an unannotated `const` by name: a module `const` of
    /// this module, a named import of one from a sibling, or `ns.NAME`
    /// through a namespace or aliased import. See the `==` emit for why.
    fn names_unannotated_const(&self, e: &Expr) -> bool {
        match e {
            Expr::Ident { span, .. } => {
                let Some(ResolvedRef::Module(id)) = self.resolved.resolutions.get(*span) else {
                    return false;
                };
                let Some(sym) = self.resolved.symbols.table.get(id) else {
                    return false;
                };
                match &sym.kind {
                    SymbolKind::Const { decl_idx } => matches!(
                        self.module.items.get(*decl_idx as usize),
                        Some(Decl::Const(c)) if c.ty.is_none()
                    ),
                    SymbolKind::ImportNamed { path, original } => {
                        self.ctx.sibling_names.get(&(
                            glyph_resolver::path_key(path),
                            original.to_string(),
                        )) == Some(&SiblingName::UnannotatedConst)
                    }
                    _ => false,
                }
            }
            Expr::Member {
                object,
                field,
                optional: false,
                ..
            } => {
                let Expr::Ident { name, .. } = object.as_ref() else {
                    return false;
                };
                match self.namespace_module_path(name.as_ref()) {
                    Some(module) => {
                        self.ctx.sibling_names.get(&(module, field.to_string()))
                            == Some(&SiblingName::UnannotatedConst)
                    }
                    None => false,
                }
            }
            _ => false,
        }
    }

    /// Whether an operand's type is a primitive, so `===` already means value
    /// equality for it.
    ///
    /// Deliberately conservative: anything the checker did not pin down
    /// (`Unknown`, `unknown`, a generic parameter, an imported or opaque type)
    /// is *not* treated as primitive, so it routes through the structural
    /// comparison. That helper's first line is `a === b`, so an operand that
    /// turns out to be a primitive at run time still costs one comparison and
    /// gives the same answer.
    fn is_primitive_operand(&self, e: &Expr) -> bool {
        let ty = self.scrutinee_ty(e);
        match &ty {
            // `int` and `bigint` are named types over a primitive, and a
            // string-literal union is a set of strings; all compare correctly
            // with `===`.
            Ty::Prim(_) | Ty::StringLiteralUnion(_) | Ty::LiteralJoin(_) => true,
            // A string-literal union declared in another module is the same
            // set of strings (G233); the declaration is what holds it.
            Ty::Imported { module, name } => imported_string_literal_union_values(
                self.ctx.decls,
                module.as_str(),
                name.as_ref(),
            )
            .is_some(),
            Ty::Named { path, .. } => {
                // `int` and `bigint` are named types over a primitive.
                if matches!(
                    path.last().map(|p| p.as_ref()),
                    Some("int") | Some("bigint")
                ) {
                    return true;
                }
                // A module-local alias for something primitive, most often a
                // string-literal union (`type Tier = "free" | "pro"`). Resolving
                // it keeps `t == "pro"` a plain `===` in the emitted TypeScript
                // rather than a helper call that would give the same answer more
                // slowly and read worse.
                self.local_alias_is_primitive(&ty)
            }
            _ => false,
        }
    }

    /// Whether a module-local `type X = ...` names a primitive or a
    /// string-literal union. One level of alias only, read through
    /// `direct_type_decl`: a chain is rare, and stopping keeps this a
    /// formatting nicety rather than a judgement.
    fn local_alias_is_primitive(&self, ty: &Ty) -> bool {
        let Some(td) = direct_type_decl(self.module, self.resolved, ty) else {
            return false;
        };
        match &td.body {
            TypeExpr::Path { segments, .. } => matches!(
                segments.last().map(|p| p.as_ref()),
                Some("string") | Some("number") | Some("bool") | Some("int") | Some("bigint")
            ),
            // A union of string literals and nothing else.
            TypeExpr::Union { variants, .. } => variants
                .iter()
                .all(|v| v.payload.is_none() && v.name.as_ref().starts_with('"')),
            TypeExpr::StringLiteralUnion { .. } => true,
            _ => false,
        }
    }

    /// Lower a `match` over a tagged union to a `switch` on the `tag`
    /// discriminant. Handles constructor-pattern arms (`Ok(x)`,
    /// `NetworkError({ url })`, dotted `fs.ErrorKind.NotFound`), bare no-payload
    /// variant arms (`Idle`, disambiguated from bindings via the scrutinee
    /// type), `_`/`else`, and binding catch-alls (a bare identifier the
    /// scrutinee type does not confirm as a variant — lowered to a `default:`
    /// that binds the scrutinee to the name). In a `tag` switch a `default`
    /// catches exactly the variants no `case` lists, so a binding arm remains
    /// runtime-correct even when the scrutinee type is unknown. Value (literal)
    /// matches are handled too; `is`/array patterns route to their own chains.
    /// Rewrite arms so each outer variant carrying nested constructor patterns
    /// dispatches its payload through an inner `match`. `Err(NetworkError({ s
    /// }))` and `Err(DecodeError({ u }))` become a single `Err(__pN) => match
    /// __pN { NetworkError({ s }) => .., DecodeError({ u }) => .. }`. Arms with
    /// no nested argument are preserved in place; a nested group takes the
    /// position of its first arm and collects later arms of the same outer
    /// variant. Order is otherwise preserved. Deeper nesting is handled when the
    /// synthesized inner `match` is itself emitted.
    /// Whether `arm` is a constructor arm whose single argument is itself a
    /// variant pattern, so the arm needs an inner dispatch on the payload's tag.
    ///
    /// The gate (`emit_match_dispatch`) and the rewrite (`degroup_nested_arms`)
    /// both ask through here, so they cannot part: an arg the gate accepts and
    /// the rewrite declines would be rewritten to itself and re-enter the gate
    /// forever.
    fn arm_has_nested_constructor(&self, arm: &MatchArm) -> Result<bool, EmitError> {
        let Pattern::Constructor { args, .. } = &arm.pattern else {
            return Ok(false);
        };
        let [arg] = args.as_slice() else {
            return Ok(false);
        };
        self.is_nested_variant_arg(arg)
    }

    /// Whether a constructor pattern's single argument is itself a variant
    /// pattern: a nested constructor (`Ok(Some(x))`), a literal (`Ok(true)`,
    /// degrouped into an inner value-match), or a bare no-payload variant
    /// (`Ok(None)`, `Err(Empty)`, `Err(blank)`), which parses as a
    /// `Pattern::Ident` rather than a `Pattern::Constructor`.
    ///
    /// The bare form is the checker's call. It classified this node against
    /// the payload union's own variant set when it checked the match
    /// (`record_pattern_tys`), which is how `Err(blank)` is a variant
    /// reference over a union that declares `blank` and a payload binding
    /// anywhere else; where the emitter read the name's shape instead, the
    /// two arms lowered to duplicate `case "Err":` labels and the first
    /// silently swallowed every error (G147, G214).
    fn is_nested_variant_arg(&self, p: &Pattern) -> Result<bool, EmitError> {
        match p {
            Pattern::Constructor { .. } | Pattern::Literal { .. } => Ok(true),
            Pattern::Ident { name, span } => self.ident_pattern_is_variant(name, *span),
            _ => Ok(false),
        }
    }

    /// What the checker decided a bare identifier in pattern position is: a
    /// variant reference (the arm tests the tag and binds nothing) or a
    /// binding (the arm matches every value and binds it). The answer is the
    /// one `is_variant_reference` gave when the checker walked the arm, read
    /// back by the node's span; the emitter holds no rule of its own, so a
    /// name's capitalization and a variant list of the emitter's reading can
    /// no longer make an arm mean something the checker did not count (G214).
    ///
    /// A node the checker never classified is refused, not guessed at. Every
    /// arm pattern of a checked module is walked, so this is reached only by a
    /// match the checker never saw, and a lowering decided from the spelling
    /// there would be exactly the second answer this exists to remove. The
    /// one node with no checker entry that is answered is the one the emitter
    /// itself invented (`synth_bindings`), a binding by construction.
    fn ident_pattern_is_variant(&self, name: &Ident, span: Span) -> Result<bool, EmitError> {
        if self
            .synth_bindings
            .borrow()
            .contains(&(name.to_string(), span))
        {
            return Ok(false);
        }
        match self.types.ident_pattern(span) {
            Some(IdentPattern::VariantReference) => Ok(true),
            Some(IdentPattern::Binding) => Ok(false),
            None => Err(EmitError::Unsupported {
                construct: "a match arm pattern the checker did not classify",
                span,
            }),
        }
    }

    /// Whether grouping `arms` by outer tag would run some value through an
    /// arm other than the first one in source order that matches it (D9).
    ///
    /// The rewrite puts every arm of one outer tag into that tag's group, in
    /// source order, and the group's inner `switch` cannot leave a `case` it
    /// has entered. That is faithful only when each group is a run of nested
    /// arms (`Some("a")`, `Ok(Circle(_))`) closed, at most, by one arm that
    /// takes the whole payload (`Some(_)`, `Some(x)`) as the group's last arm,
    /// and when, if the match has a catch-all, every group is closed that way.
    /// Otherwise:
    ///
    /// - a group with no arm for the whole payload, under a match with a
    ///   catch-all, threw for the values it missed instead of reaching the
    ///   catch-all (`Some("a") => 0, else => 1` given `Some("b")`);
    /// - an arm of the group after the one that takes the whole payload ran
    ///   ahead of it, because a JavaScript `switch` tries every `case` before
    ///   its `default`;
    /// - an arm that takes the payload ahead of the nested ones, or one with an
    ///   object payload pattern, opened a second `case` for the same tag.
    ///
    /// Each of those lowers to the if-chain instead (G890). With no catch-all
    /// and well-formed groups the checker has proved the match exhaustive, so
    /// each inner throw is unreachable.
    fn nested_group_falls_through(&self, arms: &[MatchArm]) -> Result<bool, EmitError> {
        let mut has_catch_all = false;
        for arm in arms {
            if self.takes_every_value(&arm.pattern)? {
                has_catch_all = true;
                break;
            }
        }
        // Every outer tag that has a nested arm, by its last path segment.
        let mut tags: Vec<&str> = Vec::new();
        for arm in arms {
            if !self.arm_has_nested_constructor(arm)? {
                continue;
            }
            if let Pattern::Constructor { path, .. } = &arm.pattern {
                let t = path.last().map(|s| s.as_ref()).unwrap_or("");
                if !tags.contains(&t) {
                    tags.push(t);
                }
            }
        }
        for t in tags {
            let mut spelling: Option<&[Ident]> = None;
            let same: Vec<&MatchArm> = arms
                .iter()
                .filter(|a| match &a.pattern {
                    Pattern::Constructor { path, .. } => {
                        path.last().map(|s| s.as_ref()) == Some(t)
                    }
                    _ => false,
                })
                .collect();
            let mut closed = false;
            for (i, arm) in same.iter().enumerate() {
                let Pattern::Constructor { path, args, .. } = &arm.pattern else {
                    unreachable!("filtered to constructor arms above")
                };
                // Two spellings of one tag (`Circle`, `Shape.Circle`) group
                // apart in the rewrite.
                match spelling {
                    Some(sp) if sp != path.as_slice() => return Ok(true),
                    _ => spelling = Some(path.as_slice()),
                }
                let last = i + 1 == same.len();
                match args.as_slice() {
                    [arg] if self.is_nested_variant_arg(arg)? => {}
                    [arg] if last && self.takes_every_value(arg)? => closed = true,
                    _ => return Ok(true),
                }
            }
            if has_catch_all && !closed {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether `p` matches every value at its position: `_`, `else`, or a bare
    /// name the checker classified as a binding.
    fn takes_every_value(&self, p: &Pattern) -> Result<bool, EmitError> {
        match p {
            Pattern::Wildcard { .. } | Pattern::Else { .. } => Ok(true),
            Pattern::Ident { name, span } => Ok(!self.ident_pattern_is_variant(name, *span)?),
            _ => Ok(false),
        }
    }

    fn degroup_nested_arms(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
    ) -> Result<Vec<MatchArm>, EmitError> {
        // Owned so no borrow of `self.types` is held across the `&mut self`
        // `fresh_temp` call below. Uses `scrutinee_ty` so a deeper-nested match
        // (whose scrutinee is itself a synthesized temp) resolves too.
        let scrutinee_ty = self.scrutinee_ty(scrutinee);
        // Outer variant tag -> index in `out` of its synthesized grouping arm.
        let mut group_at: Vec<(String, usize)> = Vec::new();
        let mut out: Vec<MatchArm> = Vec::new();
        for arm in arms {
            let Pattern::Constructor { path, args, .. } = &arm.pattern else {
                out.push(arm.clone());
                continue;
            };
            let [arg] = args.as_slice() else {
                out.push(arm.clone());
                continue;
            };
            let outer = path.last().map(|s| s.as_ref()).unwrap_or("");
            let tag = path
                .iter()
                .map(|s| s.as_ref())
                .collect::<Vec<_>>()
                .join(".");
            let already_grouped = group_at.iter().any(|(t, _)| *t == tag);
            // The single arg is a nested variant when it is a constructor
            // pattern, a literal (`Ok(true)`), or a bare no-payload variant
            // (`Ok(None)`, `Err(Empty)`, `Err(blank)`). The arms below must
            // accept exactly what `is_nested_variant_arg` accepts, which is why
            // the ident arm asks it directly: an arg the gate accepts and this
            // match falls through on would be rewritten to itself and re-enter
            // the gate forever. Once a variant is grouped, a later same-variant
            // arm whose arg is a wildcard or a plain binding is absorbed as the
            // inner match's catch-all, so a `Some(0) => .., Some(_) => ..` pair
            // stays exhaustive rather than emitting a second `case "Some":`
            // that shadows the value dispatch.
            let inner: Pattern = match arg {
                Pattern::Constructor { .. } | Pattern::Literal { .. } => arg.clone(),
                Pattern::Ident { name, span } if self.ident_pattern_is_variant(name, *span)? => {
                    // Rewrite the binding-shaped ident into an explicit nullary
                    // constructor so the inner switch dispatches on its tag
                    // rather than binding (and swallowing) the whole payload.
                    Pattern::Constructor {
                        path: vec![Arc::clone(name)],
                        args: vec![],
                        span: *span,
                    }
                }
                // A wildcard or plain binding is a genuine payload binding on its
                // own, but the catch-all of an already-open group when it follows
                // one for the same variant.
                Pattern::Wildcard { .. } | Pattern::Ident { .. } if already_grouped => arg.clone(),
                _ => {
                    out.push(arm.clone());
                    continue;
                }
            };
            let inner_arm = MatchArm {
                pattern: inner,
                body: arm.body.clone(),
                span: arm.span,
            };
            if let Some((_, idx)) = group_at.iter().find(|(t, _)| *t == tag) {
                if let MatchArmBody::Expr(Expr::Match { arms, .. }) = &mut out[*idx].body {
                    arms.push(inner_arm);
                }
            } else {
                let p = self.fresh_temp("__p");
                // The one pattern node this rewrite invents is the `__pN`
                // binding below. The checker never saw it, so it is entered
                // in `synth_bindings` as what it is, a binding, for the
                // nested-constructor gate that re-runs over these arms; the
                // `switch` itself binds it unconditionally as the
                // constructor's single payload argument. Every node the
                // inner `match` dispatches on is an original sub-pattern of
                // one of these arms, carried over with its own span (the
                // rewritten nullary form above is a `Constructor`, which no
                // site classifies), so each question the inner dispatch asks
                // lands on a span the checker walked as a payload sub-pattern
                // of the same arm and answered against the same payload
                // union. That is what makes reading the checker's table sound
                // at a match the checker never saw as such.
                // Record the grouping temp's type (the outer variant's payload)
                // so the synthesized inner `match` on it binds a record payload
                // as the whole object rather than a non-existent `.value`.
                if let Some(pty) = self.outer_variant_payload_ty(&scrutinee_ty, outer) {
                    self.synth_types.borrow_mut().insert(p.clone(), pty);
                }
                let bind = Arc::from(p.as_str());
                self.synth_bindings
                    .borrow_mut()
                    .insert((p.clone(), arm.span));
                let new_arm = MatchArm {
                    pattern: Pattern::Constructor {
                        path: path.clone(),
                        args: vec![Pattern::Ident {
                            name: Arc::clone(&bind),
                            span: arm.span,
                        }],
                        span: arm.span,
                    },
                    body: MatchArmBody::Expr(Expr::Match {
                        scrutinee: Box::new(Expr::Ident {
                            name: bind,
                            span: arm.span,
                        }),
                        arms: vec![inner_arm],
                        span: arm.span,
                    }),
                    span: arm.span,
                };
                group_at.push((tag, out.len()));
                out.push(new_arm);
            }
        }
        Ok(out)
    }

    /// Whether the pattern reaches into an object-pattern field with anything
    /// other than a plain binding: a variant tag (`{ color: Black }`), a nested
    /// constructor (`{ left: Node({ value: v }) }`), a nested destructure
    /// (`{ pos: { x, y } }`), a literal or an array pattern. A `switch` case
    /// cannot express any of them (the tests live below the discriminant and
    /// can fail after the case is entered), so one such arm routes the whole
    /// match through `emit_pattern_chain`.
    ///
    /// An array pattern below the top counts too: under a variant payload
    /// (`Some([])`, `Some([x, ...rest])`) or as an element of an array
    /// pattern (`[[], ...rest]`). Its length test lives below the tag, and
    /// both arms of `Some([]) => .., Some([x, ...rest]) => ..` share the tag,
    /// which only the chain can tell apart. Both shapes were E0300.
    fn has_structured_field(&self, p: &Pattern) -> Result<bool, EmitError> {
        match p {
            Pattern::Object { fields, .. } => {
                for f in fields {
                    let structured = match &f.pattern {
                        None => false,
                        // A wildcard field tests nothing and binds nothing, so
                        // it does not need the chain. Counting it here
                        // de-optimized a whole match from `switch` to if-chain
                        // for `{ text: _ }`, which was the entire emitted delta
                        // across all 19 apps.
                        Some(Pattern::Wildcard { .. }) => false,
                        Some(sub) => f.bound_name().is_none() || self.has_structured_field(sub)?,
                    };
                    if structured {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Pattern::Constructor { args, .. } => {
                for arg in args {
                    if matches!(arg, Pattern::Array { .. }) || self.has_structured_field(arg)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Pattern::Array { elements, rest, .. } => {
                for el in elements {
                    // A bare element the checker classified as a variant
                    // reference (`[Black]`) is a nullary-variant tag test, not
                    // a binding, the same reading an object field's
                    // `{ color: Black }` gets via `bound_name`. Without this
                    // arm the element looked untested and the whole match fell
                    // through to `emit_array_chain`, whose own condition/bind
                    // helpers bind every `Pattern::Ident` element (G138).
                    // A constructor element (`[Circle(_)]`) tests a tag, which
                    // the array chain's literal-only conditions cannot say.
                    let structured = match el {
                        Pattern::Ident { name, span } => self.ident_pattern_is_variant(name, *span)?,
                        Pattern::Constructor { .. } | Pattern::Array { .. } => true,
                        other => self.has_structured_field(other)?,
                    };
                    if structured {
                        return Ok(true);
                    }
                }
                match rest.as_deref() {
                    Some(r) => self.has_structured_field(r),
                    None => Ok(false),
                }
            }
            _ => Ok(false),
        }
    }

    /// `emit_match_dispatch`, optionally wrapped in a plain block so the arm
    /// bindings get a scope of their own.
    ///
    /// Needed when the statement around the match declares a name an arm also
    /// binds. The `switch` and `is`-chain lowerings already put their bindings
    /// inside a nested block, but the single-arm lowering (a `match` whose only
    /// arm is a binding) emits `const <name> = <scrutinee>;` at the statement's
    /// own level, where it collides with the declaration outright (TS2451). A
    /// `{ ... }` around the whole dispatch fixes every path at once and costs
    /// nothing: `break`, `continue` and `return` all pass through a plain block,
    /// and it is emitted only in the colliding case.
    fn emit_scoped_match(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        term: ArmTerm,
        scoped: bool,
    ) -> Result<(), EmitError> {
        if !scoped {
            return self.emit_match_dispatch(scrutinee, arms, term);
        }
        self.line("{");
        self.indent += 1;
        let res = self.emit_match_dispatch(scrutinee, arms, term);
        self.indent -= 1;
        self.line("}");
        res
    }

    fn emit_match_dispatch(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        term: ArmTerm,
    ) -> Result<(), EmitError> {
        // The checker refuses a `match` with no arms (E0218), but the
        // playground emits past a type error, and every lowering below reads
        // the first arm. Decline it here rather than index an empty slice
        // (G322).
        if arms.is_empty() {
            return Err(EmitError::Unsupported {
                construct: "a match with no arms",
                span: scrutinee.span(),
            });
        }

        // An `is TypeName` arm makes this a type-guard match, lowered to an
        // `if`/`else if` chain rather than a `switch`.
        if arms.iter().any(|a| matches!(a.pattern, Pattern::IsType { .. })) {
            return self.emit_is_chain(scrutinee, arms, term);
        }

        // An arm that reaches into an object pattern's field with a pattern of
        // its own cannot be a `switch` case: two arms can share the outer tag
        // (`Node({ color: Black, .. })` then `Node({ color: Red, .. })`) and the
        // later one has to run when the earlier one's field test fails, which a
        // `case` that has already been entered cannot do. Lower the whole match
        // to an exclusive if-chain instead.
        for arm in arms {
            if self.has_structured_field(&arm.pattern)? {
                return self.emit_pattern_chain(scrutinee, arms, term);
            }
        }

        // A top-level object pattern has no tag for a `case` either. One whose
        // fields only bind names (`{ x: x, y: y, }`) tests nothing, so its arm
        // always matches and binds `const x = m.x` per field (D44, G786). The
        // chain lowers that and the field-testing form alike.
        if arms.iter().any(|a| matches!(a.pattern, Pattern::Object { .. })) {
            return self.emit_pattern_chain(scrutinee, arms, term);
        }

        // An array pattern arm makes this an array match, lowered to a length-
        // and element-check `if`/`else if` chain (a primitive array has no tag
        // to switch on).
        //
        // The array chain closes on `_` or `else` only. A binding as the last
        // arm (`[] => 0, xs => 1`) takes the general chain, which binds it.
        if arms.iter().any(|a| matches!(a.pattern, Pattern::Array { .. })) {
            let mut binds_rest = false;
            for arm in arms {
                if let Pattern::Ident { name, span } = &arm.pattern {
                    binds_rest |= !self.ident_pattern_is_variant(name, *span)?;
                }
            }
            if binds_rest {
                return self.emit_pattern_chain(scrutinee, arms, term);
            }
            return self.emit_array_chain(scrutinee, arms, term);
        }

        // A nested constructor pattern (`Err(NetworkError({ status }))`) needs a
        // switch on the inner payload's tag. Rewrite each outer variant with
        // nested arms into one arm whose payload is dispatched by an inner
        // `match`, then re-emit: the inner match lowers through the tail-match
        // path, and deeper nesting recurses through this same rewrite.
        //
        // The rewrite keeps source order only for some arm lists (see
        // `nested_group_falls_through`). The rest lower to the if-chain, which
        // is source order by construction (D9). Without it, `Some("a") => 0,
        // else => 1` threw "non-exhaustive match" for `Some("b")` (G890).
        for arm in arms {
            if self.arm_has_nested_constructor(arm)? {
                if self.nested_group_falls_through(arms)? {
                    return self.emit_pattern_chain(scrutinee, arms, term);
                }
                let rewritten = self.degroup_nested_arms(scrutinee, arms)?;
                return self.emit_match_dispatch(scrutinee, &rewritten, term);
            }
        }

        // The checker's classification of every bare-identifier head, in arm
        // order (`false` for every other head shape): a variant reference
        // lowers to a `case` on the tag, a binding to a `default` that binds
        // the scrutinee. Read from the checker's table rather than decided
        // here, so the arm the checker counted as covering `blank` is the arm
        // that runs for it (G214).
        let mut head_is_variant: Vec<bool> = Vec::with_capacity(arms.len());
        for arm in arms {
            head_is_variant.push(match &arm.pattern {
                Pattern::Ident { name, span } => self.ident_pattern_is_variant(name, *span)?,
                _ => false,
            });
        }

        for arm in arms {
            match &arm.pattern {
                Pattern::Constructor { args, span, .. } => match args.as_slice() {
                    []
                    | [Pattern::Ident { .. }]
                    | [Pattern::Wildcard { .. }]
                    | [Pattern::Object { .. }] => {}
                    // What is left here is a nested pattern the rewrite above
                    // did not claim because the scrutinee's union was not
                    // resolvable. That is a real deferral and E0300 is the
                    // honest answer. An array pattern under a constructor
                    // takes the chain above.
                    //
                    // The multi-argument spelling used to arrive here too and
                    // be told the tuple form was not implemented yet, one line
                    // after E0010 told the same author it does not exist
                    // (G135). D8 gives a variant one payload, so the parser
                    // rejects it on the rule now and it cannot reach this arm.
                    _ => {
                        return Err(EmitError::Unsupported {
                            construct: "a payload sub-pattern of this shape in a match arm",
                            span: *span,
                        })
                    }
                },
                Pattern::Wildcard { .. } | Pattern::Else { .. } => {}
                // A bare identifier is either a no-payload variant (when the
                // scrutinee type confirms it) or a binding catch-all. Both
                // lower below; the catch-all count guards against two bindings.
                Pattern::Ident { .. } => {}
                // A literal pattern makes this a value match (a `switch` on the
                // scrutinee value rather than its `tag`).
                Pattern::Literal { .. } => {}
                // Both went to their chains above.
                Pattern::Object { span, .. } | Pattern::Array { span, .. } => {
                    return Err(EmitError::Unsupported {
                        construct: "an object/array match pattern",
                        span: *span,
                    })
                }
                Pattern::IsType { span, .. } => {
                    return Err(EmitError::Unsupported {
                        construct: "an `is` type pattern in a match",
                        span: *span,
                    })
                }
            }
        }

        // A bare identifier that is not a variant is a binding catch-all,
        // equivalent to `_`/`else` but binding the scrutinee to its name. It
        // counts as a catch-all in the guards below.
        let is_catch_all = |i: usize| match &arms[i].pattern {
            Pattern::Wildcard { .. } | Pattern::Else { .. } => true,
            Pattern::Ident { .. } => !head_is_variant[i],
            _ => false,
        };

        // Two catch-all arms would emit two `default:` clauses (invalid TS).
        // The typechecker does not yet reject the redundant arm, so guard here.
        if let Some(extra) = (0..arms.len()).filter(|&i| is_catch_all(i)).nth(1) {
            return Err(EmitError::Unsupported {
                construct: "a match with more than one catch-all arm",
                span: arms[extra].span,
            });
        }

        // A match with no discriminating arm (only a catch-all) has nothing to
        // switch over. Evaluate the scrutinee for any effect (parenthesized so
        // an object-literal scrutinee isn't parsed as a block), then run the
        // lone catch-all arm.
        let has_variant_arm = arms
            .iter()
            .enumerate()
            .any(|(i, a)| matches!(a.pattern, Pattern::Constructor { .. }) || head_is_variant[i]);
        // A literal arm switches on the scrutinee value directly; a variant arm
        // switches on its `tag`. The two should never mix (a primitive has no
        // tag, a union no literal values) — but the typechecker does not yet
        // reject the mix, so guard rather than emit a switch that discriminates
        // some arms by value and others by tag.
        let is_value_match = arms
            .iter()
            .any(|a| matches!(a.pattern, Pattern::Literal { .. }));
        if has_variant_arm && is_value_match {
            let span = arms
                .iter()
                .find_map(|a| match &a.pattern {
                    Pattern::Literal { span, .. } => Some(*span),
                    _ => None,
                })
                .unwrap_or(arms[0].span);
            return Err(EmitError::Unsupported {
                construct: "a match mixing literal and variant patterns",
                span,
            });
        }
        if !has_variant_arm && !is_value_match {
            let scrut = self.expr(scrutinee)?;
            // The lone arm gets a block of its own, as each `case` of a
            // `switch` does: its binding and every `let` of a block arm are
            // the arm's, so `let x` in the arm beside an outer `x`, or a
            // binding arm `i => i` beside an outer `i`, must not land in the
            // enclosing scope (G926, TS2451).
            self.line("{");
            self.indent += 1;
            // A lone binding arm (`x => ...`) binds the scrutinee to its name;
            // a lone `_`/`else` evaluates it for effect (parenthesized so an
            // object-literal scrutinee isn't parsed as a block).
            match &arms[0].pattern {
                Pattern::Ident { name, .. } => self.line(&format!("const {name} = {scrut};")),
                _ => self.line(&format!("({scrut});")),
            }
            // No switch here, so no `break`.
            let res = self.emit_arm_body(&arms[0].body, term, false);
            self.indent -= 1;
            self.line("}");
            res?;
            return Ok(());
        }

        let scrut = self.expr(scrutinee)?;
        // Pin a union-typed scrutinee back to its own type before the `switch`:
        // TypeScript would otherwise discriminate on whatever it last saw
        // assigned to it and reject every other arm. See `narrowable_union_ts`.
        let scrut_ty = self.scrutinee_ty(scrutinee);
        let scrut = match self.narrowable_union_ts(&scrut_ty) {
            Some(t) => format!("({scrut} as {t})"),
            None => scrut,
        };
        let m = self.fresh_temp("__m");
        self.line(&format!("const {m} = {scrut};"));
        let discriminant = if is_value_match {
            m.clone()
        } else {
            format!("{m}.{TAG}")
        };
        self.line(&format!("switch ({discriminant}) {{"));
        self.indent += 1;
        // Every `case` label written into this switch. A repeat is a switch
        // whose later label can never run, which JavaScript and `tsc --strict`
        // both accept in silence; see `EmitError::DuplicateMatchCase`.
        let mut case_labels: Vec<String> = Vec::new();
        for (i, arm) in arms.iter().enumerate() {
            match &arm.pattern {
                Pattern::Constructor { path, args, .. } => {
                    let variant = path.last().expect("constructor path is non-empty");
                    check_case_label(&mut case_labels, variant, arm.span)?;
                    let record_payload =
                        self.variant_payload_is_record(&self.scrutinee_ty(scrutinee), path);
                    self.line(&format!("case \"{variant}\": {{"));
                    self.indent += 1;
                    self.emit_arm_binds(&m, args, record_payload);
                    self.emit_arm_body(&arm.body, term, true)?;
                    self.indent -= 1;
                    self.line("}");
                }
                // A bare identifier is a no-payload variant when the checker
                // classified it as one (a `case "Name":` with no payload
                // binding), otherwise a binding catch-all: a `default:` that
                // binds the scrutinee to the name so the arm body can read it.
                Pattern::Ident { name, .. } => {
                    if head_is_variant[i] {
                        check_case_label(&mut case_labels, name, arm.span)?;
                        self.line(&format!("case \"{name}\": {{"));
                        self.indent += 1;
                        self.emit_arm_body(&arm.body, term, true)?;
                        self.indent -= 1;
                        self.line("}");
                    } else {
                        self.line("default: {");
                        self.indent += 1;
                        self.line(&format!("const {name} = {m};"));
                        self.emit_arm_body(&arm.body, term, true)?;
                        self.indent -= 1;
                        self.line("}");
                    }
                }
                // A value-match literal: `case <literal>:`.
                Pattern::Literal { value, .. } => {
                    let label = literal_label(value);
                    check_case_label(&mut case_labels, &label, arm.span)?;
                    self.line(&format!("case {label}: {{"));
                    self.indent += 1;
                    self.emit_arm_body(&arm.body, term, true)?;
                    self.indent -= 1;
                    self.line("}");
                }
                Pattern::Wildcard { .. } | Pattern::Else { .. } => {
                    self.line("default: {");
                    self.indent += 1;
                    self.emit_arm_body(&arm.body, term, true)?;
                    self.indent -= 1;
                    self.line("}");
                }
                _ => unreachable!("patterns were validated above"),
            }
        }
        // Without a catch-all arm, append an exhaustiveness assertion: it makes
        // every path return-or-throw (so a value-position arrow infers `T`, not
        // `T | undefined`, and `noImplicitReturns` is satisfied) regardless of
        // how precisely TS types the scrutinee. For a tagged union the
        // typechecker has proven exhaustiveness, so the throw is unreachable;
        // for a value match without an `else` it is the runtime fallback for an
        // unlisted value (value-match exhaustiveness is not yet checked).
        let has_catch_all = (0..arms.len()).any(is_catch_all);
        if !has_catch_all {
            let err = self.g("Error");
            self.line(&format!("default: throw new {err}(\"non-exhaustive match\");"));
        }
        self.indent -= 1;
        self.line("}");
        Ok(())
    }

    /// Lower a type-guard `match` (`is TypeName` arms) to an `if`/`else if`
    /// chain. Each `is T` becomes a runtime check: `typeof __m === "..."` for a
    /// primitive, `T.is(__m)` for a record type (the Q8 descriptor), an object
    /// check for `Record<...>`, `Array.isArray` for `Array<...>`, each with
    /// every value or element checked (G357). The chain is
    /// exclusive, so no `break` is needed; a missing `else` throws.
    fn emit_is_chain(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        term: ArmTerm,
    ) -> Result<(), EmitError> {
        // Two catch-all arms would silently drop the earlier one (the chain
        // keeps only the last `else`); reject, as the switch path does.
        if let Some(extra) = arms
            .iter()
            .filter(|a| matches!(a.pattern, Pattern::Wildcard { .. } | Pattern::Else { .. }))
            .nth(1)
        {
            return Err(EmitError::Unsupported {
                construct: "a match with more than one catch-all arm",
                span: extra.span,
            });
        }

        // When the scrutinee is a plain identifier, run the `is` checks on it
        // directly rather than binding a temporary: a `typeof x === "..."` /
        // `Array.isArray(x)` / `T.is(x)` check on the identifier narrows it for
        // TypeScript, so the arm bodies (which reference the identifier) see the
        // narrowed type. A non-identifier scrutinee is bound to a temporary to
        // evaluate it once; the arm bodies cannot name it, so narrowing it would
        // not help anyway.
        let m = match scrutinee {
            Expr::Ident { name, .. } => name.to_string(),
            _ => {
                let scrut = self.expr(scrutinee)?;
                let t = self.fresh_temp("__m");
                self.line(&format!("const {t} = {scrut};"));
                t
            }
        };

        let mut first = true;
        let mut else_arm: Option<&MatchArm> = None;
        for arm in arms {
            match &arm.pattern {
                Pattern::IsType { ty, span } => {
                    if let Some(err) = self.unverifiable_is_pattern(ty, *span) {
                        return Err(err);
                    }
                    let check = self.is_check(ty, &m).ok_or(EmitError::Unsupported {
                        construct: "an `is` check on an unsupported type",
                        span: *span,
                    })?;
                    let opener = if first {
                        format!("if ({check}) {{")
                    } else {
                        format!("}} else if ({check}) {{")
                    };
                    first = false;
                    self.line(&opener);
                    self.indent += 1;
                    // No `break`: the if-chain is already exclusive.
                    self.emit_arm_body(&arm.body, term, false)?;
                    self.indent -= 1;
                }
                Pattern::Wildcard { .. } | Pattern::Else { .. } => else_arm = Some(arm),
                _ => {
                    return Err(EmitError::Unsupported {
                        construct: "a match mixing `is` and other patterns",
                        span: arm.span,
                    })
                }
            }
        }

        self.line("} else {");
        self.indent += 1;
        match else_arm {
            Some(arm) => self.emit_arm_body(&arm.body, term, false)?,
            None => {
                let err = self.g("Error");
                self.line(&format!("throw new {err}(\"non-exhaustive match\");"))
            }
        }
        self.indent -= 1;
        self.line("}");
        Ok(())
    }

    /// Lower a `match` over an array scrutinee to an `if`/`else if` chain. Each
    /// `Pattern::Array` arm becomes a length check (`=== n` for a fixed-length
    /// pattern, `>= n` when a `...rest` element is present) plus an equality
    /// check for every literal element; identifier elements bind by index and a
    /// `...rest` binds `slice(n)`. The chain is exclusive — source order is
    /// match order — so no `break` is needed. A missing catch-all throws; the
    /// typechecker has proven array-length exhaustiveness, so for a well-typed
    /// match the throw is unreachable.
    fn emit_array_chain(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        term: ArmTerm,
    ) -> Result<(), EmitError> {
        // A second catch-all would drop the earlier one (the chain keeps only
        // the last `else`); reject, as the switch and `is`-chain paths do.
        if let Some(extra) = arms
            .iter()
            .filter(|a| matches!(a.pattern, Pattern::Wildcard { .. } | Pattern::Else { .. }))
            .nth(1)
        {
            return Err(EmitError::Unsupported {
                construct: "a match with more than one catch-all arm",
                span: extra.span,
            });
        }

        let scrut = self.expr(scrutinee)?;
        let m = self.fresh_temp("__m");
        self.line(&format!("const {m} = {scrut};"));

        let mut first = true;
        let mut else_arm: Option<&MatchArm> = None;
        for arm in arms {
            match &arm.pattern {
                Pattern::Array {
                    elements,
                    rest,
                    span,
                } => {
                    let cond = self.array_pattern_condition(&m, elements, rest, *span)?;
                    let opener = if first {
                        format!("if ({cond}) {{")
                    } else {
                        format!("}} else if ({cond}) {{")
                    };
                    first = false;
                    self.line(&opener);
                    self.indent += 1;
                    self.emit_array_binds(&m, elements, rest);
                    // No `break`: the if-chain is already exclusive.
                    self.emit_arm_body(&arm.body, term, false)?;
                    self.indent -= 1;
                }
                Pattern::Wildcard { .. } | Pattern::Else { .. } => else_arm = Some(arm),
                _ => {
                    return Err(EmitError::Unsupported {
                        construct: "a match mixing array and other patterns",
                        span: arm.span,
                    })
                }
            }
        }

        self.line("} else {");
        self.indent += 1;
        match else_arm {
            Some(arm) => self.emit_arm_body(&arm.body, term, false)?,
            None => {
                let err = self.g("Error");
                self.line(&format!("throw new {err}(\"non-exhaustive match\");"))
            }
        }
        self.indent -= 1;
        self.line("}");
        Ok(())
    }

    /// Build the boolean guard for one array pattern: a length check joined with
    /// an equality check per literal element. Identifier and wildcard elements
    /// contribute no check (they bind, see `emit_array_binds`). A nested element
    /// pattern or a non-identifier rest is not supported yet.
    fn array_pattern_condition(
        &self,
        m: &str,
        elements: &[Pattern],
        rest: &Option<Box<Pattern>>,
        span: Span,
    ) -> Result<String, EmitError> {
        if let Some(r) = rest {
            if !matches!(r.as_ref(), Pattern::Ident { .. } | Pattern::Wildcard { .. }) {
                return Err(EmitError::Unsupported {
                    construct: "a non-identifier rest pattern in an array match",
                    span,
                });
            }
        }
        let n = elements.len();
        let len_check = if rest.is_some() {
            format!("{m}.length >= {n}")
        } else {
            format!("{m}.length === {n}")
        };
        let mut checks = vec![len_check];
        for (i, el) in elements.iter().enumerate() {
            match el {
                Pattern::Literal { value, .. } => {
                    checks.push(format!("{m}[{i}] === {}", literal_label(value)));
                }
                Pattern::Ident { .. } | Pattern::Wildcard { .. } => {}
                _ => {
                    return Err(EmitError::Unsupported {
                        construct: "a nested pattern inside an array match pattern",
                        span,
                    })
                }
            }
        }
        Ok(checks.join(" && "))
    }

    /// Bind the identifier elements and `...rest` of an array pattern from the
    /// scrutinee temporary `m`. Literal and wildcard elements bind nothing; a
    /// wildcard rest binds nothing. Element validity was checked while building
    /// the condition.
    fn emit_array_binds(&mut self, m: &str, elements: &[Pattern], rest: &Option<Box<Pattern>>) {
        for (i, el) in elements.iter().enumerate() {
            if let Pattern::Ident { name, .. } = el {
                self.line(&format!("const {name} = {m}[{i}];"));
            }
        }
        if let Some(r) = rest {
            if let Pattern::Ident { name, .. } = r.as_ref() {
                self.line(&format!("const {name} = {m}.slice({});", elements.len()));
            }
        }
    }

    /// Lower a `match` whose arms destructure *into* an object pattern's fields
    /// to an `if`/`else if` chain.
    ///
    /// A `switch` on the discriminant cannot express this family: two arms can
    /// share an outer tag (`Node({ color: Black, .. })` and
    /// `Node({ color: Red, .. })`) and the second has to run when the first's
    /// field test fails. A `case` that has been entered cannot fall through to
    /// the next one, so the whole match lowers to an exclusive chain instead:
    /// each arm becomes one conjunction of field tests plus the `const` binds
    /// its sub-patterns name. Source order is match order (D9, first match
    /// wins), and a missing catch-all throws exactly as the other lowerings do.
    fn emit_pattern_chain(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        term: ArmTerm,
    ) -> Result<(), EmitError> {
        if let Some(extra) = arms
            .iter()
            .filter(|a| matches!(a.pattern, Pattern::Wildcard { .. } | Pattern::Else { .. }))
            .nth(1)
        {
            return Err(EmitError::Unsupported {
                construct: "a match with more than one catch-all arm",
                span: extra.span,
            });
        }

        let scrut_ty = self.scrutinee_ty(scrutinee);
        let scrut = self.expr(scrutinee)?;
        // The same pin the `switch` lowering applies: TypeScript would otherwise
        // discriminate the temporary on whatever it last saw assigned.
        let scrut = match self.narrowable_union_ts(&scrut_ty) {
            Some(t) => format!("({scrut} as {t})"),
            None => scrut,
        };
        let m = self.fresh_temp("__m");
        self.line(&format!("const {m} = {scrut};"));

        let mut first = true;
        let mut else_arm: Option<&MatchArm> = None;
        let mut earlier: Vec<Vec<String>> = Vec::new();
        for arm in arms {
            // A catch-all closes the chain: `_`, `else`, or a bare identifier
            // the checker classified as a binding. Anything else contributes
            // at least one test, a variant-reference head included: it tests
            // the tag, whatever its spelling.
            let is_catch_all = match &arm.pattern {
                Pattern::Wildcard { .. } | Pattern::Else { .. } => true,
                Pattern::Ident { name, span } => !self.ident_pattern_is_variant(name, *span)?,
                _ => false,
            };
            if is_catch_all {
                else_arm = Some(arm);
                continue;
            }
            let mut conds = Vec::new();
            self.pattern_conditions(&m, &arm.pattern, &scrut_ty, &mut conds, arm.span)?;
            // An arm whose tests include every test of an earlier arm can
            // never run: the earlier one takes each value it would (D9). It is
            // left out, since `tsc` narrows the temporary to `never` there and
            // refuses the dead test (TS2367), as in `Some(m) => .., Some("x")
            // => ..`.
            if earlier.iter().any(|e: &Vec<String>| e.iter().all(|c| conds.contains(c))) {
                continue;
            }
            earlier.push(conds.clone());
            let cond = if conds.is_empty() {
                "true".to_string()
            } else {
                conds.join(" && ")
            };
            let opener = if first {
                format!("if ({cond}) {{")
            } else {
                format!("}} else if ({cond}) {{")
            };
            first = false;
            self.line(&opener);
            self.indent += 1;
            self.emit_pattern_binds(&m, &arm.pattern, &scrut_ty, arm.span)?;
            // No `break`: the chain is already exclusive.
            self.emit_arm_body(&arm.body, term, false)?;
            self.indent -= 1;
        }

        if first {
            // Every arm was a catch-all, so there is no chain to close. The
            // `switch` path handles that case before reaching here; guard anyway
            // rather than emit a dangling `} else {`.
            return Err(EmitError::Unsupported {
                construct: "a match whose only arms are catch-alls",
                span: arms.first().map(|a| a.span).unwrap_or(scrutinee.span()),
            });
        }
        self.line("} else {");
        self.indent += 1;
        match else_arm {
            Some(arm) => {
                if let Pattern::Ident { name, .. } = &arm.pattern {
                    self.line(&format!("const {name} = {m};"));
                }
                self.emit_arm_body(&arm.body, term, false)?
            }
            // A guard: the checker accepts no match that leaves a value
            // without an arm (G891), so this throw is not reached.
            None => {
                let err = self.g("Error");
                self.line(&format!("throw new {err}(\"non-exhaustive match\");"))
            }
        }
        self.indent -= 1;
        self.line("}");
        Ok(())
    }

    /// Append the runtime tests `pat` imposes on the value at `access`.
    ///
    /// `ty` is the type of that value. It is load-bearing for one decision: a
    /// variant declared with a record payload has that payload spread flat into
    /// the tag object while every other payload sits under `value`, so a nested
    /// pattern reached through a payload has to know which. Both halves of that
    /// answer come from where they already lived — `variant_payload_is_record`
    /// for flat-versus-boxed, which resolves across modules through the
    /// project's record-variant registry, and the checker's own per-node types
    /// for descending. When neither can answer, the arm is refused rather than
    /// guessed at.
    fn pattern_conditions(
        &self,
        access: &str,
        pat: &Pattern,
        ty: &Ty,
        out: &mut Vec<String>,
        span: Span,
    ) -> Result<(), EmitError> {
        match pat {
            Pattern::Wildcard { .. } | Pattern::Else { .. } => Ok(()),
            Pattern::Ident { name, span: at } => {
                // A nullary variant reference tests the tag; a binding tests
                // nothing. Which one this is was decided when the checker
                // walked the arm against the value's own variant set.
                if self.ident_pattern_is_variant(name, *at)? {
                    out.push(format!("{access}.{TAG} === \"{name}\""));
                }
                Ok(())
            }
            Pattern::Literal { value, .. } => {
                out.push(format!("{access} === {}", literal_label(value)));
                Ok(())
            }
            Pattern::Constructor { path, args, .. } => {
                let variant = path.last().expect("constructor path is non-empty");
                out.push(format!("{access}.{TAG} === \"{variant}\""));
                let [sub] = args.as_slice() else { return Ok(()) };
                let Some(child) = self.payload_access(access, path, sub, ty, span)? else {
                    return Ok(());
                };
                self.pattern_conditions(&child, sub, &self.pattern_ty(sub), out, span)
            }
            Pattern::Object { fields, .. } => {
                for f in fields {
                    let Some(sub) = &f.pattern else { continue };
                    if f.bound_name().is_some() {
                        continue;
                    }
                    let child = format!("{access}.{}", f.key);
                    self.pattern_conditions(&child, sub, &self.pattern_ty(sub), out, span)?;
                }
                Ok(())
            }
            Pattern::Array { elements, rest, .. } => {
                let n = elements.len();
                out.push(if rest.is_some() {
                    format!("{access}.length >= {n}")
                } else {
                    format!("{access}.length === {n}")
                });
                for (i, el) in elements.iter().enumerate() {
                    let child = format!("{access}[{i}]");
                    self.pattern_conditions(&child, el, &self.pattern_ty(el), out, span)?;
                }
                Ok(())
            }
            Pattern::IsType { .. } => Err(EmitError::Unsupported {
                construct: "an `is` type pattern beside a nested field pattern",
                span,
            }),
        }
    }

    /// The type of the value a pattern node is matched against, as the checker
    /// recorded it (`record_pattern_tys`). `Ty::Unknown` where it could not
    /// resolve one, which `payload_shape` reads as "decide from the variant
    /// name or refuse". A variant head over `tsc`'s `any` is read against the
    /// union the checker recovered from that head, as a scrutinee of that
    /// type is (G896).
    fn pattern_ty(&self, pat: &Pattern) -> Ty {
        self.types.scrutinee_ty(pat.span()).clone()
    }

    /// Where a constructor pattern's payload sub-pattern reads from: the tag
    /// object itself when the payload is a record spread flat into it, and
    /// `.value` otherwise. `None` when a wildcard asks nothing of a payload
    /// whose storage this module cannot decide.
    fn payload_access(
        &self,
        access: &str,
        path: &[Ident],
        sub: &Pattern,
        ty: &Ty,
        span: Span,
    ) -> Result<Option<String>, EmitError> {
        match self.payload_shape(ty, path) {
            PayloadShape::Flat => Ok(Some(access.to_string())),
            PayloadShape::Boxed => Ok(Some(format!("{access}.{PAYLOAD}"))),
            // Every sub-pattern but a wildcard needs to know whether the payload
            // was spread flat or stored under `value`, and guessing there is a
            // silently wrong arm rather than a compile error.
            PayloadShape::Unknown if matches!(sub, Pattern::Wildcard { .. }) => Ok(None),
            PayloadShape::Unknown => Err(EmitError::Unsupported {
                construct: "a nested pattern on a payload whose storage cannot be decided here",
                span,
            }),
        }
    }

    /// How `variant`'s payload is stored, given the type of the value being
    /// matched. `variant_payload_is_record` is the deciding answer and comes
    /// first: it is the same one `emit_arm_binds` asks, and it resolves an
    /// imported union through the declaring module's declaration rather than
    /// through this module's AST.
    ///
    /// The remaining work is proving *boxed* positively rather than reading it
    /// off a `false`. Three things prove it: a prelude variant (`Ok`/`Err`/
    /// `Some` have no declaration to resolve and always box), a union this
    /// module declares that lists the variant, and a resolved `Ty::Imported`:
    /// the declaring module's declaration names every record-payload variant
    /// it has, so a miss there is an answer and not an absence. Anything else
    /// is `Unknown`.
    fn payload_shape(&self, ty: &Ty, path: &[Ident]) -> PayloadShape {
        let variant = path.last().expect("constructor path is non-empty");
        // Unwrap the application the way `variant_payload_is_record` and
        // `union_variant_names` both do. Without this an imported *generic*
        // union is `Ty::App { base: Ty::Imported }`, falls past every arm, and
        // gets refused as undecidable even though the checker resolved it
        // completely. Local generic and imported non-generic both worked; only
        // the combination did not.
        let ty = split_type_app(ty).0;
        if self.variant_payload_is_record(ty, path) {
            return PayloadShape::Flat;
        }
        if is_prelude_variant(variant) {
            return PayloadShape::Boxed;
        }
        if self
            .union_variant_names(ty)
            .is_some_and(|names| names.iter().any(|n| n == variant.as_ref()))
        {
            return PayloadShape::Boxed;
        }
        if matches!(ty, Ty::Imported { .. }) {
            return PayloadShape::Boxed;
        }
        PayloadShape::Unknown
    }

    /// Emit the `const` binds `pat` introduces, reading from `access`.
    fn emit_pattern_binds(
        &mut self,
        access: &str,
        pat: &Pattern,
        ty: &Ty,
        span: Span,
    ) -> Result<(), EmitError> {
        match pat {
            // A variant-reference head binds nothing and falls through.
            Pattern::Ident { name, span: at } if !self.ident_pattern_is_variant(name, *at)? => {
                self.line(&format!("const {name} = {access};"));
            }
            Pattern::Constructor { path, args, .. } => {
                let [sub] = args.as_slice() else { return Ok(()) };
                // A single name against a record payload binds the whole tag
                // object (its fields are spread flat), matching `emit_arm_binds`;
                // `payload_access` is the one place that decides which.
                if let Some(child) = self.payload_access(access, path, sub, ty, span)? {
                    let child_ty = self.pattern_ty(sub);
                    self.emit_pattern_binds(&child, sub, &child_ty, span)?;
                }
            }
            Pattern::Object { fields, .. } => {
                for f in fields {
                    let child = format!("{access}.{}", f.key);
                    match f.bound_name() {
                        Some(name) => self.line(&format!("const {name} = {child};")),
                        None => {
                            let Some(sub) = &f.pattern else { continue };
                            let child_ty = self.pattern_ty(sub);
                            self.emit_pattern_binds(&child, sub, &child_ty, span)?;
                        }
                    }
                }
            }
            Pattern::Array { elements, rest, .. } => {
                for (i, el) in elements.iter().enumerate() {
                    let child = format!("{access}[{i}]");
                    let child_ty = self.pattern_ty(el);
                    self.emit_pattern_binds(&child, el, &child_ty, span)?;
                }
                if let Some(Pattern::Ident { name, .. }) = rest.as_deref() {
                    self.line(&format!("const {name} = {access}.slice({});", elements.len()));
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The runtime check for an `is T` pattern against the temporary `m`, or
    /// None for a type the emitter cannot check yet (a union, a generic, an
    /// imported or non-record named type).
    fn is_check(&self, ty: &TypeExpr, m: &str) -> Option<String> {
        // The pattern's type is written in this module, so its shape is the
        // checker's reading of it, not its spelling (G213).
        let shape = self.type_shape(ty, Origin::Local);
        match ty {
            TypeExpr::Path { segments, .. } if segments.len() == 1 => {
                if let TypeShape::Typeof(jt) = shape {
                    Some(format!("typeof {m} === \"{jt}\""))
                } else if shape == TypeShape::Int {
                    // D31's whole-number check, the one an `int` field gets
                    // (G774). The `typeof` half narrows `m` to `number`.
                    Some(format!(
                        "(typeof {m} === \"number\" && {}.isInteger({m}))",
                        self.g("Number")
                    ))
                } else if self.has_descriptor(segments[0].as_ref()) {
                    Some(self.descriptor_check_call(segments[0].as_ref(), "", m, ""))
                } else if self.second_name_ends_at_is_leaf(segments[0].as_ref(), &mut IndexSet::new()) {
                    // A second name of `int`, a primitive or a string-literal
                    // union runs the check a field of it gets (G774), reached
                    // by the same walk, so the two cannot disagree.
                    match self.field_check(ty, m) {
                        FieldCheck::Deep(c) => Some(c),
                        FieldCheck::PresenceOnly | FieldCheck::Unverifiable(_) => None,
                    }
                } else {
                    None
                }
            }
            TypeExpr::Generic { base, args, .. } => match base.as_ref() {
                TypeExpr::Path { segments, .. } => match (shape, segments.last().map(|s| s.as_ref())) {
                    // `is Record<K, V>` and `is Array<X>` check every value or
                    // element with its type's check (G357).
                    (TypeShape::Record | TypeShape::Array, _) => self.is_container_check(ty, m),
                    // `is Paginated<User>` on a generic descriptor: call its `is`
                    // with the type arguments (to narrow) and a synthesized checker
                    // per argument. The descriptor may be module-local or imported
                    // from another project module; `generic_descriptor_arity`
                    // resolves both (local-first, then the arity registry), so a
                    // cross-module `is` narrows the same way `parse` does rather
                    // than hard-erroring. A user's own `Record<K, V>` or
                    // `Array<T>` lands here, since its shape is `Other`.
                    // Only a bare name: `generic_descriptor_arity` resolves it
                    // in this module's scope, so `is w.Box<int>` would run a
                    // local `Box`'s check under `w.Box`'s name. A namespaced
                    // generic has no lowering yet (G356) and is E0300.
                    (_, Some(gname))
                        if segments.len() == 1 && self.generic_descriptor_arity(gname) > 0 =>
                    {
                        // A type argument with no check of its own would get
                        // the presence floor, and `is Pair<Shape>` narrowed
                        // `{ a: 5 }`; such a pattern is refused instead.
                        if args
                            .iter()
                            .any(|a| matches!(self.field_check(a, "__cv"), FieldCheck::Unverifiable(_)))
                        {
                            return None;
                        }
                        let mut targ_strs = Vec::with_capacity(args.len());
                        for a in args {
                            targ_strs.push(self.ty(a).ok()?);
                        }
                        let checkers = args
                            .iter()
                            .map(|a| self.checker_lambda(a))
                            .collect::<Vec<_>>()
                            .join(", ");
                        Some(self.descriptor_check_call(
                            gname,
                            &format!("<{}>", targ_strs.join(", ")),
                            m,
                            &format!(", {checkers}"),
                        ))
                    }
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        }
    }

    /// True when the bare name `name`, which has no descriptor, is a second
    /// name (D46) whose chain ends at a leaf an `is` arm checks: `int`, a
    /// primitive `typeof` checks, or a string-literal union (G774). The chain
    /// is followed by the walk a field of `name` takes: [`Self::alias_leaf`]
    /// for a local alias, then [`Self::resolve_imported_alias_leaf`] for one
    /// imported by name. A chain ending anywhere else (`unknown`, `Option`,
    /// `Nullable`, a container, a record with no descriptor, a package type)
    /// answers false, so its `is` arm stays refused and gets no presence
    /// floor.
    fn second_name_ends_at_is_leaf(&self, name: &str, seen: &mut IndexSet<String>) -> bool {
        if !seen.insert(name.to_string()) {
            return false;
        }
        if let Some(leaf) = self.alias_leaf(name) {
            return match self.is_leaf_answer(&leaf, Origin::Local) {
                Some(answer) => answer,
                None => {
                    let TypeExpr::Path { segments, .. } = &leaf else { return false };
                    let next = segments[0].as_ref();
                    !self.has_descriptor(next) && self.second_name_ends_at_is_leaf(next, seen)
                }
            };
        }
        let Some(module) = self.import_module_path(name) else {
            return false;
        };
        self.sibling_name_ends_at_is_leaf(&module, name, seen)
    }

    /// Whether `leaf`, the body a chain of second names reached, is a leaf an
    /// `is` arm checks (`Some(true)`), is not (`Some(false)`), or is another
    /// bare name the caller decides whether to follow (`None`).
    fn is_leaf_answer(&self, leaf: &TypeExpr, origin: Origin) -> Option<bool> {
        match leaf {
            TypeExpr::StringLiteralUnion { .. } => Some(true),
            TypeExpr::Path { segments, .. } if segments.len() == 1 => match self.type_shape(leaf, origin) {
                TypeShape::Int | TypeShape::Typeof(_) => Some(true),
                _ => None,
            },
            _ => Some(false),
        }
    }

    /// [`Self::second_name_ends_at_is_leaf`] for the name `name` read in the
    /// project module `module`'s scope: its alias chain inside that module,
    /// then, where the chain reaches a name the module imports by name from
    /// another project module, that module's declaration of it, as many
    /// modules on as the chain runs (G781). The `seen` set is shared with the
    /// caller, keyed `module::name`, so two modules whose aliases name each
    /// other end the walk instead of spinning on it.
    fn sibling_name_ends_at_is_leaf(&self, module: &str, name: &str, seen: &mut IndexSet<String>) -> bool {
        if !seen.insert(format!("{module}::{name}")) {
            return false;
        }
        if self.ctx.plain_descriptors.contains(&(module.to_string(), name.to_string())) {
            return false;
        }
        if let Some((_, leaf)) = self.resolve_imported_alias_leaf(module, name) {
            return match self.is_leaf_answer(&leaf, Origin::Sibling(module)) {
                Some(answer) => answer,
                None => {
                    let TypeExpr::Path { segments, .. } = &leaf else { return false };
                    let next = segments[0].as_ref().to_string();
                    next != name && self.sibling_name_ends_at_is_leaf(module, &next, seen)
                }
            };
        }
        match self.sibling_import(module, name) {
            Some(SiblingImport { module: home, original: Some(original) }) => {
                self.sibling_name_ends_at_is_leaf(&home, &original, seen)
            }
            _ => false,
        }
    }

    /// The check for an `is Record<K, V>` or `is Array<X>` pattern against
    /// `m`, or `None` when a part has no lowering (G357).
    ///
    /// A record is a plain object, not an array, so `Record` excludes arrays
    /// and an `is Array<...>` arm after `is Record<...>` is not dead. It is a
    /// type-predicate IIFE so the scrutinee narrows to the record type
    /// (indexable), not to `{}`. Each value of a `Record` and each element of
    /// an `Array` is checked with its type's check, the check a record field
    /// of that type gets; a part of type `unknown` claims nothing, so a
    /// container of `unknown` is checked by its shape alone, as it was
    /// before parts were checked. A `Record`'s keys are checked against `K`
    /// by [`Self::record_key_check`], the check `json.parse<Record<K, V>>`
    /// runs on them (G367).
    ///
    /// [`Self::unverifiable_is_container`] judges the same parts first, so a
    /// part this answers `None` for is E0304 when its type has no check.
    fn is_container_check(&self, ty: &TypeExpr, m: &str) -> Option<String> {
        let TypeExpr::Generic { args, .. } = ty else {
            return None;
        };
        // The pattern itself is a public entry (D50): a part checked by a
        // descriptor's internal check can throw the depth sentinel, and the
        // pattern answers `false` for it. A container nested in another is
        // not an entry; the outermost one catches for it.
        let root = self.depth().is_root();
        let outer_throws = self.depth_throws.replace(false);
        let parts = self.is_container_check_parts(ty, args, m);
        let inner_throws = self.depth_throws.get();
        self.depth_throws.set(outer_throws || (inner_throws && !root));
        let (head, walk, tail) = parts?;
        match walk.strip_prefix(" && ") {
            Some(rest) if root && inner_throws => Some(format!(
                "{head} && {}(() => {rest}){tail}",
                self.depth_name("within")
            )),
            _ => Some(format!("{head}{walk}{tail}")),
        }
    }

    /// The three pieces of [`Self::is_container_check`]'s check: the test of
    /// the container's own shape, the walk over its parts (` && `-prefixed,
    /// or empty), and what closes the shape test (the `Record` check is a
    /// type-predicate IIFE, applied to `m`).
    fn is_container_check_parts(
        &self,
        ty: &TypeExpr,
        args: &[TypeExpr],
        m: &str,
    ) -> Option<(String, String, String)> {
        let arr = self.g("Array");
        match (self.type_shape(ty, Origin::Local), args) {
            (TypeShape::Array, [elem]) => {
                let walk = match self.one_deeper(|| self.is_part_check(elem, "__e"))? {
                    None => String::new(),
                    Some(c) => format!(" && ({m} as ReadonlyArray<unknown>).every((__e: unknown) => {c})"),
                };
                Some((format!("{arr}.isArray({m}){}", self.depth_conjunct()), walk, String::new()))
            }
            (TypeShape::Array, _) => Some((
                format!("{arr}.isArray({m}){}", self.depth_conjunct()),
                String::new(),
                String::new(),
            )),
            (TypeShape::Record, args) => {
                let rec = self.ty(ty).ok()?;
                let (values, keys) = match args {
                    [key, value] => self.one_deeper(|| {
                        Some((
                            self.is_part_check(value, "__v")?,
                            self.record_key_check(ty, key, "__x", Origin::Local).ok()?,
                        ))
                    })?,
                    _ => (None, None),
                };
                let every = values.map_or_else(String::new, |c| {
                    format!(
                        " && {}.values(__x as Record<string, unknown>).every((__v: unknown) => {c})",
                        self.g("Object")
                    )
                });
                let keys = keys.map_or_else(String::new, |c| format!(" && {c}"));
                let guard = self.depth_conjunct();
                Some((
                    format!(
                        "((__x: unknown): __x is {rec} => typeof __x === \"object\" && __x !== null && !{arr}.isArray(__x){guard}"
                    ),
                    format!("{every}{keys}"),
                    format!(")({m})"),
                ))
            }
            _ => None,
        }
    }

    /// The check for one part of a container `is` pattern at `access`:
    /// `Some(None)` for a part that needs none (`unknown`), `Some(Some(c))`
    /// for a part checked by `c`, and `None` for one with no lowering. A
    /// nested container is checked the way the pattern itself is; any other
    /// part by the check its own `is` pattern lowers to, or failing that by
    /// the check a record field of its type gets (`int`, a literal union,
    /// `Option<T>`, an alias), so no part a field could check is left
    /// unchecked. A namespaced generic has no lowering in an `is` pattern
    /// (G356), and has none as a part either.
    fn is_part_check(&self, ty: &TypeExpr, access: &str) -> Option<Option<String>> {
        match self.type_shape(ty, Origin::Local) {
            TypeShape::UnknownTop => return Some(None),
            TypeShape::Array | TypeShape::Record => {
                return self.is_container_check(ty, access).map(Some)
            }
            _ => {}
        }
        if let Some(c) = self.is_check(ty, access) {
            return Some(Some(c));
        }
        if is_namespaced_generic(ty) {
            return None;
        }
        match self.field_check(ty, access) {
            FieldCheck::Deep(c) => Some(Some(c)),
            FieldCheck::PresenceOnly => Some(None),
            FieldCheck::Unverifiable(_) => None,
        }
    }

    /// True if `name` resolves to a non-generic type with an emitted runtime
    /// descriptor whose `is`/`schema` members this check can call: a record, a
    /// tagged union whose descriptor `const` name is free, or a D39 refined
    /// primitive. Mirrors the emission guards in `emit_decl`/`emit_union`
    /// through the shared [`emits_plain_descriptor`] predicate.
    ///
    /// Resolves a module-local declaration first; on a miss, resolves `name`
    /// through its `ImportNamed` symbol and consults the project-wide descriptor
    /// registry, exactly the way `generic_descriptor_arity` resolves an imported
    /// generic descriptor. A module-local name shadows an import in `by_name`,
    /// so the registry lookup only fires for a genuinely imported type. Without
    /// the import half, a field typed by an imported record fell to the
    /// `!== undefined` presence floor while the type promised a full check.
    fn has_descriptor(&self, name: &str) -> bool {
        if self.module.items.iter().any(|d| matches!(d, Decl::Type(t) if t.name.as_ref() == name)) {
            // A second name has the descriptor of the declaration it names
            // (D46): `type B = A` answers for `A`, and `emit_alias_values`
            // binds the `B` value the emitted `B.is` then reads. A chain that
            // leaves the module answers for the sibling's declaration, which
            // `emit_imported_alias_value` binds the same way (G296). A cycle
            // and a chain ending at a type with no descriptor answer false.
            return self
                .chain_end_decl(name)
                .is_some_and(emits_plain_descriptor)
                || self.imported_second_name(name).is_some();
        }
        let Some(&sym_id) = self.resolved.symbols.by_name.get(name) else {
            return false;
        };
        let Some(sym) = self.resolved.symbols.table.get(sym_id) else {
            return false;
        };
        let SymbolKind::ImportNamed { path, original } = &sym.kind else {
            return false;
        };
        self.ctx
            .plain_descriptors
            .contains(&(glyph_resolver::path_key(path), original.to_string()))
    }

    /// True if the type named by the two-segment path `ns.name` (a namespace or
    /// aliased module import, `import types` then `types.Inner`) has an emitted
    /// descriptor in the module `ns` binds. The same registry lookup as
    /// [`Self::has_descriptor`]'s import half, reached through
    /// `namespace_module_path` rather than an `ImportNamed` symbol.
    fn has_namespaced_descriptor(&self, ns: &str, name: &str) -> bool {
        let Some(module_path) = self.namespace_module_path(ns) else {
            return false;
        };
        self.ctx
            .plain_descriptors
            .contains(&(module_path, name.to_string()))
    }

    /// The project module an imported *name* came from, or `None` for a
    /// module-local name. Mirrors the walk in `has_descriptor`.
    fn import_module_path(&self, name: &str) -> Option<String> {
        let &sym_id = self.resolved.symbols.by_name.get(name)?;
        let sym = self.resolved.symbols.table.get(sym_id)?;
        let SymbolKind::ImportNamed { path, .. } = &sym.kind else {
            return None;
        };
        Some(glyph_resolver::path_key(path))
    }

    /// Resolve a type imported from a sibling module to the leaf a field check
    /// can be built from, following alias hops *inside that module*. The local
    /// twin is `alias_leaf`; without this one a `"text" | "int"` union
    /// keeps its membership check at home and loses it the moment it is
    /// imported, so the boundary check is weaker than the type declares.
    /// Stops at a type that has its own descriptor (that path is already
    /// handled) and guards against a cycle.
    ///
    /// Returns the leaf with the name of the alias whose body it is (the last
    /// hop), which is the alias E0304 names when the body cannot be followed.
    fn resolve_imported_alias_leaf(
        &self,
        module_path: &str,
        name: &str,
    ) -> Option<(String, TypeExpr)> {
        let mut current = name.to_string();
        let mut seen = indexmap::IndexSet::new();
        loop {
            if !seen.insert(current.clone()) {
                return None; // cyclic alias
            }
            let body = self
                .ctx
                .descriptorless_aliases
                .get(&(module_path.to_string(), current.clone()))?;
            match body {
                // Another bare name in the same module: follow it, unless it
                // has a descriptor of its own.
                TypeExpr::Path { segments, .. } if segments.len() == 1 => {
                    let next = segments[0].as_ref().to_string();
                    if self
                        .ctx
                        .plain_descriptors
                        .contains(&(module_path.to_string(), next.clone()))
                    {
                        return None;
                    }
                    if !self
                        .ctx
                        .descriptorless_aliases
                        .contains_key(&(module_path.to_string(), next.clone()))
                    {
                        // A prelude type (`int`, `string`) or a name this module
                        // does not export: the body is already the leaf.
                        return Some((current, body.clone()));
                    }
                    current = next;
                }
                other => return Some((current, other.clone())),
            }
        }
    }

    /// The check for the bare name `name` written in the body of an alias
    /// exported by the sibling `module`, read in that module's scope: its
    /// record by its descriptor, reached through the hidden namespace import,
    /// its descriptorless alias by that alias's own body, and a name it
    /// imports from another project module by that module's declaration of
    /// it (G326), as many modules on as the chain runs.
    ///
    /// Any other name is unverifiable, with the reason (E0304): a type the
    /// sibling keeps private, an interface, a `std` or package type. A
    /// sibling's name was read in this module's scope until 0.1.133, and
    /// checked against the wrong record where this module declared a `User`
    /// of its own; it is never read here.
    fn sibling_name_check(&self, module: &str, name: &str, access: &str) -> FieldCheck {
        let key = (module.to_string(), name.to_string());
        if self.ctx.plain_descriptors.contains(&key) {
            let check = self.descriptor_check_call(&self.sibling_ref(module, name), "", access, "");
            self.note_delegation(Some(key.clone()));
            self.note_key_leaf(access, &check, KeyLeaf::Descriptor(Some(key)));
            return FieldCheck::Deep(check);
        }
        if let Some((owner, leaf)) = self.resolve_imported_alias_leaf(module, name) {
            return self.expand_sibling_alias(module, &owner, &leaf, access);
        }
        match self.sibling_import(module, name) {
            Some(SiblingImport { module: home, original: Some(original) }) => {
                self.follow_sibling_import(&home, &original, |e| e.sibling_name_check(&home, &original, access))
                    .unwrap_or(FieldCheck::Unverifiable(NoCheckCause::Opaque))
            }
            _ => FieldCheck::Unverifiable(self.sibling_miss(module, name, name)),
        }
    }

    /// The import `binding` is in the project module `module`, when it
    /// imports from another module of the project. `None` for any other
    /// binding, an import from `std` or a package included.
    fn sibling_import(&self, module: &str, binding: &str) -> Option<SiblingImport> {
        match self
            .ctx
            .sibling_names
            .get(&(module.to_string(), binding.to_string()))?
        {
            SiblingName::Imported(target) if self.ctx.project_modules.contains(&target.module) => {
                Some(target.clone())
            }
            _ => None,
        }
    }

    /// Run `f` with `(module, name)` held on `following_sibling_imports`,
    /// the hop from a sibling's import binding to the module it imports
    /// from. `None` when the hop is already being followed: two modules
    /// each importing the name from the other declare it nowhere, which the
    /// resolver reports, and this keeps the walk from spinning on it.
    fn follow_sibling_import<T>(
        &self,
        module: &str,
        name: &str,
        f: impl FnOnce(&Self) -> T,
    ) -> Option<T> {
        let key = (module.to_string(), name.to_string());
        if self.following_sibling_imports.borrow().contains(&key) {
            return None;
        }
        self.following_sibling_imports.borrow_mut().push(key);
        let out = f(self);
        self.following_sibling_imports.borrow_mut().pop();
        Some(out)
    }

    /// The expression naming the descriptor `name` that the project module
    /// `module` exports: through the hidden namespace import of `module`, or
    /// by its own name when a chain of hops has led back into this module,
    /// which needs no import of itself.
    fn sibling_ref(&self, module: &str, name: &str) -> String {
        if module == self.ctx.module_path {
            name.to_string()
        } else {
            format!("{}.{name}", self.sibling_namespace(module))
        }
    }

    /// The `(module path, type name)` of the generic record that `base`, the
    /// base of an application in the body of an alias of the sibling
    /// `module`, names in that module's scope: one the sibling exports, one
    /// it imports by name, or one reached through its namespace import.
    /// `None` for any other base, which [`Self::sibling_generic_cause`]
    /// explains.
    fn sibling_generic_home(&self, module: &str, base: &TypeExpr) -> Option<(String, String)> {
        let TypeExpr::Path { segments, .. } = base else {
            return None;
        };
        let (home, name) = match segments.as_slice() {
            [name] => (module.to_string(), name.to_string()),
            [ns, name] => match self.sibling_import(module, ns.as_ref())? {
                SiblingImport { module: home, original: None } => (home, name.to_string()),
                _ => return None,
            },
            _ => return None,
        };
        self.generic_record_home(home, name)
    }

    /// The `(module path, type name)` of the generic record `base`, an
    /// application's base written in this module through a namespace import
    /// of a project module (`m.Box` under `import model as m`), or `None`
    /// for any other base (G354).
    fn local_namespaced_generic_home(&self, base: &TypeExpr) -> Option<(String, String)> {
        let TypeExpr::Path { segments, .. } = base else {
            return None;
        };
        let [ns, name] = segments.as_slice() else {
            return None;
        };
        let module = self.namespace_module_path(ns.as_ref())?;
        self.generic_record_home(module, name.to_string())
    }

    /// Follow `name` as the project module `home` binds it, through its
    /// imports by name, to the module that declares it, when that is a
    /// generic record.
    fn generic_record_home(&self, mut home: String, mut name: String) -> Option<(String, String)> {
        let mut seen = indexmap::IndexSet::new();
        loop {
            if !seen.insert((home.clone(), name.clone())) {
                return None;
            }
            match self.ctx.sibling_names.get(&(home.clone(), name.clone())) {
                Some(SiblingName::GenericRecord) => return Some((home, name)),
                Some(SiblingName::Imported(_)) => match self.sibling_import(&home, &name)? {
                    SiblingImport { module: next, original: Some(original) } => {
                        home = next;
                        name = original;
                    }
                    _ => return None,
                },
                _ => return None,
            }
        }
    }

    /// The first field of the generic record `name`, declared in the project
    /// module `module`, that its descriptor cannot check, with why, or `None`
    /// when every field has a check. Each type parameter counts as checked,
    /// since the descriptor checks it with the checker passed for it. This is
    /// the one judgment of a generic's own fields, on every path that trusts
    /// its descriptor: applied in this module, imported by name or through a
    /// namespace, held by a record's field at any depth, applied in the body
    /// of a sibling's alias (G347; the hop since 0.1.140), passed as a type
    /// argument, or named by an `is` pattern.
    ///
    /// The fields are judged in `module`, with `module`'s own resolution, as
    /// a record's are ([`DescriptorWalks`]): a generic this module declares
    /// is walked here ([`Self::generic_walk`]), and another module's is read
    /// from the walk its own module recorded. So a field typed by a record
    /// the generic's module keeps private is followed into that record's
    /// walk, and is refused only for a field that record cannot check
    /// (G350). A generic with no recorded walk, whose module did not
    /// resolve, is refused: nothing has judged its fields.
    ///
    /// A field applying another generic is judged by that generic's walk, so
    /// `Page<T> = { meta: Meta<T> }` is refused for a field of `Meta`, and a
    /// field calling a record's descriptor is judged by that record's walk
    /// (`Page<T> = { u: Inner }` for a field of `Inner`).
    ///
    /// A generic already being judged answers `None` here, which ends a
    /// recursive one, across modules as well: its own fields are judged
    /// where the walk began.
    ///
    /// `key_args` are the application's type arguments as a `Record` keyed
    /// by a parameter sees them: a field holding one is refused unless the
    /// argument is `string` (G367).
    fn generic_record_unchecked_field(
        &self,
        module: &str,
        name: &str,
        key_args: &[KeyArg],
    ) -> Option<NoCheckCause> {
        let alias = self
            .expanding_sibling_aliases
            .borrow()
            .last()
            .map(|(_, a)| a.clone());
        self.generic_walk_unchecked(module, name, alias, key_args)
    }

    /// [`Self::generic_record_unchecked_field`], with the alias of another
    /// module whose body applies the generic, which the message names, given
    /// rather than read off the aliases being expanded: an application the
    /// walk recorded is followed after the expansion that met it has ended.
    fn generic_walk_unchecked(
        &self,
        module: &str,
        name: &str,
        alias: Option<String>,
        key_args: &[KeyArg],
    ) -> Option<NoCheckCause> {
        let key = (module.to_string(), name.to_string());
        if self.judging_generic_records.borrow().iter().any(|(k, _)| *k == key) {
            return None;
        }
        let local;
        let walk: &GenericWalk = if module == self.ctx.module_path {
            match self.generic_walk(name) {
                Some(w) => {
                    local = w;
                    &local
                }
                None => return Some(NoCheckCause::Opaque),
            }
        } else {
            match self.ctx.descriptor_walks.generics.get(&key) {
                Some(w) => w,
                None => return Some(NoCheckCause::Opaque),
            }
        };
        let namespaces = self.used_sibling_namespaces.borrow().clone();
        // An enclosing generic descriptor's guards are not this generic's
        // parameters; its own are counted through the judged stack.
        let guards = self.desc_param_guards.replace(Vec::new());
        self.judging_generic_records
            .borrow_mut()
            .push((key, walk.params.clone()));
        let wrap = |field: &str, field_ty: &str, cause: &NoCheckCause, variant: &Option<String>| {
            NoCheckCause::GenericField(Box::new(GenericFieldName {
                alias: alias.clone(),
                generic: name.to_string(),
                module: module.to_string(),
                field: field.to_string(),
                field_ty: field_ty.to_string(),
                cause: cause.clone(),
                variant: variant.clone(),
            }))
        };
        // A `Record` keyed by a parameter is checked by the checker passed
        // for it, which cannot list a literal union's members: only a
        // `string` argument there is checked whole (G367, G374).
        let mut found = walk.key_params.iter().find_map(|(param, field, field_ty)| {
            let index = walk.params.iter().position(|p| p == param)?;
            match key_args.get(index) {
                Some(KeyArg::String) => None,
                _ => Some(wrap(field, field_ty, &NoCheckCause::KeyParam, &None)),
            }
        });
        for step in &walk.steps {
            if found.is_some() {
                break;
            }
            found = match step {
                WalkStep::Unverifiable { cause: cause @ NoCheckCause::GenericField(_), .. } => {
                    Some(cause.clone())
                }
                WalkStep::Unverifiable { field, field_ty, cause, variant } => {
                    Some(wrap(field, field_ty, cause, variant))
                }
                // A generic applied in a field answers for itself, in the
                // words of its own field.
                WalkStep::AppliesGeneric { module: m, name: n, alias: a, key_args: inner, .. } => {
                    // An argument that is one of this generic's parameters
                    // is what this use passed for it.
                    let inner: Vec<KeyArg> = inner
                        .iter()
                        .map(|arg| match arg {
                            KeyArg::Param(p) => walk
                                .params
                                .iter()
                                .position(|q| q == p)
                                .and_then(|i| key_args.get(i).cloned())
                                .unwrap_or(KeyArg::Other),
                            other => other.clone(),
                        })
                        .collect();
                    self.generic_walk_unchecked(m, n, a.clone().or_else(|| alias.clone()), &inner)
                }
                WalkStep::Delegates { field, module: m, name: n } => {
                    self.note_delegation(Some((m.clone(), n.clone())));
                    self.first_unverifiable_in(m, n, &mut IndexSet::new()).map(|found| {
                        wrap(
                            &format!("{field}.{}", found.path),
                            &found.field_ty,
                            &found.cause,
                            &found.variant,
                        )
                    })
                }
                // A generic is never a second name.
                WalkStep::SecondNameFor { .. } => None,
            };
            if found.is_some() {
                break;
            }
        }
        self.judging_generic_records.borrow_mut().pop();
        *self.desc_param_guards.borrow_mut() = guards;
        *self.used_sibling_namespaces.borrow_mut() = namespaces;
        found
    }

    /// The E0304 walk of the generic record `name` this module declares,
    /// exported or not, or `None` when it declares no such generic. Each
    /// field is read in this module's scope, a private record included,
    /// with the generic's type parameters counted as checked. A field with
    /// no check ends the walk; a field whose check calls a record's
    /// descriptor or a generic's is recorded as a step to follow, not
    /// judged here, so the walk needs no module order ([`DescriptorWalks`]).
    ///
    /// This is the judgment only: nothing it reaches is emitted, so the
    /// hidden namespace imports the walk records are dropped afterwards.
    fn generic_walk(&self, name: &str) -> Option<GenericWalk> {
        let (params, fields) = self.local_generic_record(name)?;
        let key = (self.ctx.module_path.to_string(), name.to_string());
        let namespaces = self.used_sibling_namespaces.borrow().clone();
        let guards = self.desc_param_guards.replace(Vec::new());
        self.judging_generic_records
            .borrow_mut()
            .push((key, params.clone()));
        let mut steps = Vec::new();
        let mut key_params = Vec::new();
        for f in fields {
            let outer_keys = self.key_param_uses.replace(Some(Vec::new()));
            let (check, called, applied) = self.field_check_collected(&f.ty, "__w");
            let keyed = self.key_param_uses.replace(outer_keys).unwrap_or_default();
            key_params.extend(
                keyed
                    .into_iter()
                    .map(|param| (param, f.name.to_string(), type_label(&f.ty))),
            );
            if let FieldCheck::Unverifiable(cause) = check {
                steps.push(WalkStep::Unverifiable {
                    field: f.name.to_string(),
                    field_ty: type_label(&f.ty),
                    cause,
                    variant: None,
                });
                break;
            }
            steps.extend(applied.into_iter().map(|app| WalkStep::AppliesGeneric {
                field: f.name.to_string(),
                field_ty: type_label(&f.ty),
                variant: None,
                module: app.module,
                name: app.name,
                alias: app.alias,
                key_args: app.key_args,
            }));
            steps.extend(called.into_iter().map(|(module, name)| WalkStep::Delegates {
                field: f.name.to_string(),
                module,
                name,
            }));
        }
        self.judging_generic_records.borrow_mut().pop();
        *self.desc_param_guards.borrow_mut() = guards;
        *self.used_sibling_namespaces.borrow_mut() = namespaces;
        Some(GenericWalk { params, steps, key_params })
    }

    /// The walk of every generic record this module declares, keyed by
    /// `(module path, type name)`: this module's contribution to
    /// [`DescriptorWalks`]. A private one is included, since an exported
    /// generic's field may apply it.
    fn generic_walks_of_module(&self) -> Vec<((String, String), GenericWalk)> {
        self.module
            .items
            .iter()
            .filter_map(|d| match d {
                Decl::Type(td) if !td.generics.is_empty() => {
                    let walk = self.generic_walk(td.name.as_ref())?;
                    Some(((self.ctx.module_path.to_string(), td.name.to_string()), walk))
                }
                _ => None,
            })
            .collect()
    }

    /// `field_check_in` for a field of this module, with the record
    /// descriptors and the generic records the check calls, collected rather
    /// than judged: what a recorded walk is made of.
    fn field_check_collected(
        &self,
        ty: &TypeExpr,
        access: &str,
    ) -> (FieldCheck, Vec<(String, String)>, Vec<GenericApplication>) {
        let outer_calls = self.delegations.replace(Some(Vec::new()));
        let outer_applied = self.generic_applications.replace(Some(Vec::new()));
        let check = self.field_check_in(ty, access, Origin::Local);
        let calls = self.delegations.replace(outer_calls).unwrap_or_default();
        let applied = self.generic_applications.replace(outer_applied).unwrap_or_default();
        (check, calls, applied)
    }

    /// The type parameters and fields of the generic record `name` this
    /// module declares, exported or not.
    fn local_generic_record(&self, name: &str) -> Option<(Vec<String>, &'a [RecordTypeField])> {
        self.module.items.iter().find_map(|d| match d {
            Decl::Type(t) if t.name.as_ref() == name && !t.generics.is_empty() => match &t.body {
                TypeExpr::Record { fields, .. } => {
                    Some((t.generics.iter().map(|g| g.name.to_string()).collect(), fields.as_slice()))
                }
                _ => None,
            },
            _ => None,
        })
    }

    /// The `(module path, type name)` of the generic record a bare name
    /// written in this module stands for: one this module declares, or the
    /// one a named import binds, under the name its own module gave it. The
    /// same resolution as [`Self::generic_descriptor_arity`].
    fn generic_record_target(&self, name: &str) -> Option<(String, String)> {
        if self.local_generic_record(name).is_some() {
            return Some((self.ctx.module_path.to_string(), name.to_string()));
        }
        let &sym_id = self.resolved.symbols.by_name.get(name)?;
        let sym = self.resolved.symbols.table.get(sym_id)?;
        let SymbolKind::ImportNamed { path, original } = &sym.kind else {
            return None;
        };
        Some((glyph_resolver::path_key(path), original.to_string()))
    }

    /// Whether the namespaced generic `base` (`m.Page`) is the declaration
    /// the bare name `gname` (`Page`) resolves to in this module, as it is
    /// under `import model { Page }` beside `import model as m`. The field
    /// check looks a generic up by its bare name, so a namespaced
    /// application is checked only when that name is the same generic;
    /// otherwise (a local `Box` beside `w.Box`, or no bare `Box` at all) it
    /// is refused rather than checked against another type (G366).
    fn namespaced_generic_is_bare_name(&self, base: &TypeExpr, gname: &str) -> bool {
        let TypeExpr::Path { segments, .. } = base else {
            return false;
        };
        let [ns, name] = segments.as_slice() else {
            return false;
        };
        match (self.namespace_module_path(ns.as_ref()), self.generic_record_target(gname)) {
            (Some(module), Some(target)) => target == (module, name.to_string()),
            _ => false,
        }
    }

    /// What each of `args`, the type arguments of a generic record's
    /// application written in `origin`'s scope, is to a `Record` the generic
    /// keys by the parameter it fills (G367): `string` (or a plain alias of
    /// it, or `unknown`), a type parameter of the generic being walked, which
    /// that generic's own use fills in, or anything else.
    fn key_args(&self, args: &[TypeExpr], origin: Origin) -> Vec<KeyArg> {
        let module = match origin {
            Origin::Local => self.ctx.module_path,
            Origin::Sibling(m) => m,
        };
        args.iter()
            .map(|arg| {
                if let TypeExpr::Path { segments, .. } = arg {
                    if let [name] = segments.as_slice() {
                        if self.is_judged_generic_param(module, name.as_ref()) {
                            return KeyArg::Param(name.to_string());
                        }
                    }
                }
                let outer = self.key_leaves.replace(Some(Vec::new()));
                let check = self.field_check_in(arg, KEY_ACCESS, origin);
                let leaves = self.key_leaves.replace(outer).unwrap_or_default();
                match check {
                    FieldCheck::PresenceOnly => KeyArg::String,
                    FieldCheck::Deep(c)
                        if leaves.iter().rev().find(|(lc, _)| *lc == c).map(|(_, l)| l)
                            == Some(&KeyLeaf::String) =>
                    {
                        KeyArg::String
                    }
                    _ => KeyArg::Other,
                }
            })
            .collect()
    }

    /// Record that the check being built calls the descriptor of the generic
    /// record `target`, applied in the body of the sibling alias `alias` when
    /// that is where it was written, when a judged check is collecting (see
    /// `generic_applications`). Answers whether one was.
    fn note_generic_application(
        &self,
        target: Option<(String, String)>,
        alias: Option<String>,
        key_args: Vec<KeyArg>,
    ) -> bool {
        let mut list = self.generic_applications.borrow_mut();
        let Some(list) = list.as_mut() else {
            return false;
        };
        if let Some((module, name)) = target {
            let app = GenericApplication { module, name, alias, key_args };
            if !list.contains(&app) {
                list.push(app);
            }
        }
        true
    }

    /// `field_check` with every generic record the check applies judged by
    /// its own fields ([`Self::generic_record_unchecked_field`]): the check a
    /// use that reports the value checked rests on. The predicate is the one
    /// `field_check` writes; only the verdict differs, so a descriptor that
    /// holds such a generic is emitted as before, and a use of it is refused.
    fn field_check_judged(&self, ty: &TypeExpr, access: &str) -> FieldCheck {
        let outer = self.generic_applications.replace(Some(Vec::new()));
        let check = self.field_check(ty, access);
        let applied = self.generic_applications.replace(outer).unwrap_or_default();
        if let FieldCheck::Unverifiable(_) = check {
            return check;
        }
        let alias = self
            .expanding_sibling_aliases
            .borrow()
            .last()
            .map(|(_, a)| a.clone());
        match applied
            .into_iter()
            .find_map(|app| {
                self.generic_walk_unchecked(
                    &app.module,
                    &app.name,
                    app.alias.or_else(|| alias.clone()),
                    &app.key_args,
                )
            })
        {
            Some(cause) => FieldCheck::Unverifiable(cause),
            None => check,
        }
    }

    /// Whether `name`, written in `module`, is a type parameter of the
    /// generic record being judged there ([`Self::generic_record_unchecked_field`]).
    fn is_judged_generic_param(&self, module: &str, name: &str) -> bool {
        self.judging_generic_records
            .borrow()
            .last()
            .is_some_and(|((m, _), params)| m == module && params.iter().any(|p| p == name))
    }

    /// The check for the application `base<args>` in the body of an alias
    /// of the sibling `module`: the generic record's descriptor in the
    /// module that declares it, with one checker per argument, each argument
    /// read in `module`'s scope, where it was written. The local twin is the
    /// generic-record arm of [`Self::field_check_in`]: an argument with no
    /// check makes the application unverifiable, for the same reason.
    fn sibling_generic_check(
        &self,
        module: &str,
        base: &TypeExpr,
        args: &[TypeExpr],
        access: &str,
    ) -> FieldCheck {
        let Some((home, gname)) = self.sibling_generic_home(module, base) else {
            return FieldCheck::Unverifiable(self.sibling_generic_cause(module, base));
        };
        self.home_generic_check(&home, &gname, args, access, Origin::Sibling(module))
            .unwrap_or_else(|| FieldCheck::Unverifiable(self.sibling_generic_cause(module, base)))
    }

    /// The check for the generic record `gname`, declared in `home`, applied
    /// to `args` written in `origin`'s scope: its descriptor in `home`, with
    /// one checker per argument. `None` when `home` declares no descriptor
    /// of that arity, which the caller explains.
    fn home_generic_check(
        &self,
        home: &str,
        gname: &str,
        args: &[TypeExpr],
        access: &str,
        origin: Origin,
    ) -> Option<FieldCheck> {
        let (home, gname) = (home.to_string(), gname.to_string());
        let arity = self.imported_generic_descriptor_arity(&home, &gname);
        if arity == 0 || arity != args.len() {
            return None;
        }
        // The descriptor checks the record's own fields as well as the
        // arguments, so a field it can only test for presence makes the
        // application unverifiable (record 101). A judged check or a walk
        // being recorded follows the generic's walk itself, after this
        // expansion, the way it follows one applied in this module: while
        // the tables are built, `home`'s walk may not be recorded yet (G350).
        let alias = self
            .expanding_sibling_aliases
            .borrow()
            .last()
            .map(|(_, a)| a.clone());
        let key_args = self.key_args(args, origin);
        if !self.note_generic_application(Some((home.clone(), gname.clone())), alias, key_args.clone()) {
            if let Some(cause) = self.generic_record_unchecked_field(&home, &gname, &key_args) {
                return Some(FieldCheck::Unverifiable(cause));
            }
        }
        let mut checkers = Vec::with_capacity(args.len());
        for a in args {
            let mut cause = None;
            let checker = self.checker_lambda_of(|| match self.field_check_in(a, "__cv", origin) {
                FieldCheck::Deep(c) => c,
                FieldCheck::PresenceOnly => "__cv !== undefined".to_string(),
                FieldCheck::Unverifiable(c) => {
                    cause = Some(c);
                    String::new()
                }
            });
            if let Some(cause) = cause {
                return Some(FieldCheck::Unverifiable(cause));
            }
            checkers.push(checker);
        }
        Some(FieldCheck::Deep(self.descriptor_check_call(
            &self.sibling_ref(&home, &gname),
            "",
            access,
            &format!(", {}", checkers.join(", ")),
        )))
    }

    /// The check for `leaf`, the body of the alias `owner` the sibling
    /// `module` exports, read in that module's scope. `owner` is held on
    /// `expanding_sibling_aliases` while the body is read, which stops a
    /// recursive alias and names the alias in the E0304 of a name in it.
    fn expand_sibling_alias(
        &self,
        module: &str,
        owner: &str,
        leaf: &TypeExpr,
        access: &str,
    ) -> FieldCheck {
        let key = (module.to_string(), owner.to_string());
        if self.expanding_sibling_aliases.borrow().contains(&key) {
            return FieldCheck::Unverifiable(NoCheckCause::Opaque);
        }
        self.expanding_sibling_aliases.borrow_mut().push(key);
        let check = self.field_check_in(leaf, access, Origin::Sibling(module));
        self.expanding_sibling_aliases.borrow_mut().pop();
        check
    }

    /// Why `written`, a name in the body of the sibling alias being read,
    /// has no check here. `binding` is the name the sibling binds it under:
    /// the type's own name, or for `u.User` the namespace `u`. Read off the
    /// sibling's declarations ([`ProjectTables`]), never this module's.
    fn sibling_miss(&self, module: &str, written: &str, binding: &str) -> NoCheckCause {
        let alias = self
            .expanding_sibling_aliases
            .borrow()
            .last()
            .map(|(_, a)| a.clone());
        let entry = self
            .ctx
            .sibling_names
            .get(&(module.to_string(), binding.to_string()));
        let reach = match entry {
            // An import from another project module is followed, so one that
            // reaches here is from `std` or a package.
            Some(SiblingName::Imported(_)) => SiblingReach::Outside,
            Some(SiblingName::Private) => SiblingReach::Private,
            Some(SiblingName::Interface) => return NoCheckCause::Interface,
            Some(SiblingName::GenericUnion) => return NoCheckCause::GenericUnion,
            // A generic record named bare, with no arguments, is a type
            // error the checker reports first.
            Some(SiblingName::GenericRecord | SiblingName::UnannotatedConst) | None => {
                return NoCheckCause::Opaque
            }
        };
        // A generic's fields are read in its own module (G350), so a sibling
        // name is met only in the body of an alias being expanded.
        let Some(alias) = alias else {
            return NoCheckCause::Opaque;
        };
        NoCheckCause::SiblingAlias(Box::new(SiblingAliasName {
            alias,
            module: module.to_string(),
            name: written.to_string(),
            reach,
        }))
    }

    /// Why the application `base<..>` in the body of an alias of the sibling
    /// `module` has no check here: the prelude `Result` by its spelling, as
    /// a sibling's body is read, and otherwise what the sibling binds the
    /// base to.
    fn sibling_generic_cause(&self, module: &str, base: &TypeExpr) -> NoCheckCause {
        let TypeExpr::Path { segments, .. } = base else {
            return NoCheckCause::Opaque;
        };
        match segments.as_slice() {
            [name] if self.prelude_kind_by_spelling(name.as_ref()) == Some(PreludeKind::Result) => {
                NoCheckCause::Result
            }
            // Imported from another project module: the cause is what that
            // module declares under the name (a generic union, an interface).
            [name] => match self.sibling_import(module, name.as_ref()) {
                Some(SiblingImport { module: home, original: Some(original) }) => self
                    .follow_sibling_import(&home, &original, |e| {
                        e.sibling_generic_cause(&home, &TypeExpr::Path {
                            segments: vec![Ident::from(original.as_str())],
                            span: base.span(),
                        })
                    })
                    .unwrap_or(NoCheckCause::Opaque),
                _ => self.sibling_miss(module, name.as_ref(), name.as_ref()),
            },
            [ns, name] => match self.sibling_import(module, ns.as_ref()) {
                Some(SiblingImport { module: home, original: None }) => {
                    self.exported_name_cause(&home, name.as_ref())
                }
                _ => self.sibling_miss(module, &format!("{ns}.{name}"), ns.as_ref()),
            },
            _ => NoCheckCause::Opaque,
        }
    }

    /// Why the type `name`, which the project module `module` exports or
    /// declares, has no check: an interface, a generic union, or a type the
    /// compiler cannot see into.
    fn exported_name_cause(&self, module: &str, name: &str) -> NoCheckCause {
        match self
            .ctx
            .sibling_names
            .get(&(module.to_string(), name.to_string()))
        {
            Some(SiblingName::Interface) => NoCheckCause::Interface,
            Some(SiblingName::GenericUnion) => NoCheckCause::GenericUnion,
            _ => NoCheckCause::Opaque,
        }
    }

    /// Why the bare name `name`, written in this module, has no check: an
    /// interface this module declares or imports, or a type parameter,
    /// `extern_ts` or package type.
    fn local_name_cause(&self, name: &str) -> NoCheckCause {
        let Some(sym) = self
            .resolved
            .symbols
            .by_name
            .get(name)
            .and_then(|&id| self.resolved.symbols.table.get(id))
        else {
            return NoCheckCause::Opaque;
        };
        match &sym.kind {
            SymbolKind::Type { decl_idx } => match self.module.items.get(*decl_idx as usize) {
                Some(Decl::Interface(_)) => NoCheckCause::Interface,
                _ => NoCheckCause::Opaque,
            },
            SymbolKind::ImportNamed { path, original } => {
                self.exported_name_cause(&glyph_resolver::path_key(path), original.as_ref())
            }
            _ => NoCheckCause::Opaque,
        }
    }

    /// Why the application `base<..>`, written in this module, has no
    /// check: the prelude `Result`, or a generic union this module declares
    /// or imports by name or through a namespace.
    fn local_generic_cause(&self, base: &TypeExpr) -> NoCheckCause {
        if self.prelude_kind_of_name(base) == Some(PreludeKind::Result) {
            return NoCheckCause::Result;
        }
        let TypeExpr::Path { segments, .. } = base else {
            return NoCheckCause::Opaque;
        };
        match segments.as_slice() {
            [name] => {
                let local_union = self.module.items.iter().any(|d| {
                    matches!(d, Decl::Type(t) if t.name.as_ref() == name.as_ref()
                        && !t.generics.is_empty()
                        && matches!(t.body, TypeExpr::Union { .. }))
                });
                if local_union {
                    return NoCheckCause::GenericUnion;
                }
                let kind = self
                    .resolved
                    .symbols
                    .by_name
                    .get(name.as_ref())
                    .and_then(|&id| self.resolved.symbols.table.get(id))
                    .map(|sym| &sym.kind);
                match kind {
                    Some(SymbolKind::ImportNamed { path, original }) => {
                        self.exported_name_cause(&glyph_resolver::path_key(path), original.as_ref())
                    }
                    _ => NoCheckCause::Opaque,
                }
            }
            [ns, name] => match self.namespace_module_path(ns.as_ref()) {
                Some(module) => self.exported_name_cause(&module, name.as_ref()),
                None => NoCheckCause::Opaque,
            },
            _ => NoCheckCause::Opaque,
        }
    }

    /// The hidden namespace binding for the sibling `module`, recorded so the
    /// module gets its `import * as` line.
    fn sibling_namespace(&self, module: &str) -> String {
        self.used_sibling_namespaces
            .borrow_mut()
            .insert(module.to_string());
        sibling_namespace_alias(module)
    }

    /// The `Ty::Named` of the type this module declares under `name`, or
    /// `None` for a name it does not declare as a `type` (an import, a prelude
    /// name, a value). The entry from a spelled name into the checker's chain:
    /// `resolve_alias_chain` and `direct_type_decl` take a `Ty`, and this is
    /// the one that names a local declaration as written.
    fn local_type_named(&self, name: &str) -> Option<Ty> {
        let &sym_id = self.resolved.symbols.by_name.get(name)?;
        let sym = self.resolved.symbols.table.get(sym_id)?;
        if !matches!(sym.kind, SymbolKind::Type { .. }) {
            return None;
        }
        Some(Ty::Named {
            symbol: SymbolRef(sym_id.0),
            path: vec![Ident::from(name)],
        })
    }

    /// The declaration this module holds at the end of `name`'s chain of
    /// second names (D46), read through the checker's `resolve_alias_chain`
    /// and `direct_type_decl` rather than a walk of this module's items: with
    /// `type C = B`, `type B = A` and `type A = { .. }`, all three answer `A`.
    /// `None` for a name this module does not declare as a `type` and for a
    /// chain that ends in another module, whose declaration is not this
    /// module's to read here. A cycle answers the declaration as written,
    /// which no caller reads as a descriptor, a refinement base or an alias
    /// of anything.
    fn chain_end_decl(&self, name: &str) -> Option<&'a glyph_ast::TypeDecl> {
        let start = self.local_type_named(name)?;
        let end = resolve_alias_chain(self.module, self.resolved, &self.lowerer, &start);
        direct_type_decl(self.module, self.resolved, &end)
    }

    /// D46 at run time. Every module-local declaration that is a second name
    /// for `t` (its alias chain ends at `t`) is bound to `t`'s descriptor as a
    /// value: `type B = A` emits `const B = A;`, so `B.parse`, `B.is`, `B.schema`
    /// and a field check spelled `B.is(..)` all reach `A`'s descriptor, and the
    /// emitted TypeScript states the identity in one greppable line. Emitted
    /// right after the descriptor rather than at the alias's own position,
    /// because a `const` is not hoisted: `type B = A` written above `type A`
    /// would otherwise read `A` in its temporal dead zone. Each binding is
    /// exported on the alias's own `pub`, not `t`'s. Nothing is emitted for a
    /// `t` with no descriptor, since there is nothing to alias.
    fn emit_alias_values(&mut self, t: &glyph_ast::TypeDecl) {
        if !emits_plain_descriptor(t) {
            return;
        }
        let aliases: Vec<(String, bool)> = self
            .module
            .items
            .iter()
            .filter_map(|d| match d {
                Decl::Type(a) if a.name != t.name && matches!(a.body, TypeExpr::Path { .. }) => {
                    let end = self.chain_end_decl(a.name.as_ref())?;
                    (std::ptr::eq(end, t)).then(|| (a.name.to_string(), a.is_public))
                }
                _ => None,
            })
            .collect();
        for (name, is_public) in aliases {
            let ex = if is_public { "export " } else { "" };
            self.line(&format!("{ex}const {name} = {};", t.name));
        }
    }

    /// The sibling declaration with a descriptor that the chain of second
    /// names (D46) starting at this module's `name` ends at, when the chain
    /// leaves the module (G296). The chain is the checker's
    /// (`resolve_alias_chain`), so what counts as a hop is decided once; the
    /// descriptor is the project table's. `value` is the path the last local
    /// hop names the import by (`Doc`, `a.Doc`, `aa.Doc`), which is the value
    /// the emitted TypeScript holds for the sibling's descriptor in this
    /// module. `None` for a name this module does not declare, for a chain
    /// that stays in the module, and for a sibling type with no descriptor.
    fn imported_second_name(&self, name: &str) -> Option<ImportedSecondName> {
        let mut current = self.local_type_named(name)?;
        let Ty::Imported { module, name: declared } =
            resolve_alias_chain(self.module, self.resolved, &self.lowerer, &current)
        else {
            return None;
        };
        let key = (module.as_str().to_string(), declared.to_string());
        if !self.ctx.plain_descriptors.contains(&key) {
            return None;
        }
        // The chain ended outside the module, so it has no cycle: walk its
        // local hops to the one whose body names the import.
        loop {
            let td = direct_type_decl(self.module, self.resolved, &current)?;
            match alias_target(&self.lowerer, td)? {
                Ty::Imported { .. } => {
                    let TypeExpr::Path { segments, .. } = &td.body else {
                        return None;
                    };
                    // The whole path, so `type Page = a.Doc` binds `a.Doc`:
                    // the expression holding the sibling's descriptor here
                    // is the name as written, by whichever import spelling
                    // brought it into scope (G302).
                    let value = segments.iter().map(|s| s.as_ref()).collect::<Vec<&str>>().join(".");
                    return Some(ImportedSecondName {
                        module: key.0,
                        name: key.1,
                        value,
                    });
                }
                next => current = next,
            }
        }
    }

    /// D46 at run time across a module boundary (G296). `type Page = Doc`
    /// with `Doc` imported emits `const Page = Doc;`, the import binding of
    /// the sibling's descriptor, so `Page.parse` and `Page.is` reach it
    /// exactly as the local spelling does. Emitted at the alias's own
    /// position: an import is initialised before any of the module's code
    /// runs, so no declaration order can read it early. Exported on the
    /// alias's own `pub`.
    fn emit_imported_alias_value(&mut self, t: &glyph_ast::TypeDecl) {
        let Some(end) = self.imported_second_name(t.name.as_ref()) else {
            return;
        };
        let ex = if t.is_public { "export " } else { "" };
        self.line(&format!("{ex}const {} = {};", t.name, end.value));
    }

    /// Every exported second name (D46) of this module whose descriptor the
    /// emitted TypeScript binds, whether the record it names is declared here
    /// or in a sibling: what [`ProjectTables`] adds to its descriptor table so
    /// an importer checks a field typed by one through it.
    fn exported_second_names_with_descriptor(&self) -> Vec<(String, String)> {
        self.module
            .items
            .iter()
            .filter_map(|d| match d {
                Decl::Type(td)
                    if td.is_public
                        && td.generics.is_empty()
                        && alias_target(&self.lowerer, td).is_some()
                        && self.has_descriptor(td.name.as_ref()) =>
                {
                    Some((self.ctx.module_path.to_string(), td.name.to_string()))
                }
                _ => None,
            })
            .collect()
    }

    /// The E0300 refusal for a `where` whose base is a record or a union, or
    /// `None` when the refinement is admissible or absent. The base is judged
    /// by the shape it resolves to: written inline, or reached through a chain
    /// of second names (D46), it is the same record, and D39 refuses it either
    /// way (G207). The chain is the checker's, so the shape refused here is
    /// the shape the checker reads for the same name. A chain that leaves the
    /// module ends at a sibling's declaration, read through the checker's
    /// `imported_type_decl`: `Doc where ..` with `Doc` imported, `a.Doc where
    /// ..`, and a `where` over a local second name of either refine the same
    /// record the local spelling does, and are refused the same way. A base
    /// that is neither (a primitive, a prelude name, a cycle) is left to the
    /// refinement path, which is the existing D39 case.
    ///
    /// A string-literal union, a single literal included, is refused the same
    /// way by every one of those spellings (G377). D39 always said so; the
    /// refusal matched only tagged unions and records, and a refined literal
    /// union emitted as its unrefined base: `tsc` read `Tier where value !=
    /// "c"` as all of `Tier`, the run-time check refused `"c"`, and a
    /// `Record` keyed by it had no value both would accept. A chain that
    /// leaves the module is followed through the sibling's own second names
    /// too, so where the literal set is declared does not change the verdict;
    /// that walk also reaches a record or tagged union a sibling names under
    /// a second name of its own, which 0.1.149 missed (record 120). The
    /// refusal carries the declaration, the base as written, the members and
    /// the predicate, so its message and help are the program's own.
    fn refused_refinement_base(&self, t: &glyph_ast::TypeDecl) -> Option<EmitError> {
        let predicate = t.refinement.as_ref()?;
        let literal = |values: &[String]| {
            let kind = if values.len() == 1 {
                RefinedBaseKind::SingleLiteral
            } else {
                RefinedBaseKind::LiteralUnion
            };
            (kind, values.to_vec())
        };
        let (base, (kind, members)) = match &t.body {
            TypeExpr::Union { .. } => (None, (RefinedBaseKind::TaggedUnion, Vec::new())),
            TypeExpr::Record { .. } => (None, (RefinedBaseKind::Record, Vec::new())),
            TypeExpr::StringLiteralUnion { values, .. } => {
                let text = values
                    .iter()
                    .map(|v| format!("\"{}\"", glyph_formatter::escape_string(v)))
                    .collect::<Vec<_>>()
                    .join(" | ");
                (Some(text), literal(values))
            }
            TypeExpr::Path { segments, .. } => {
                let spelled = segments.iter().map(|s| s.as_ref()).collect::<Vec<&str>>().join(".");
                let start = self.lowerer.lower(&t.body);
                let resolved = match resolve_alias_chain(self.module, self.resolved, &self.lowerer, &start) {
                    end @ Ty::Named { .. } => match &direct_type_decl(self.module, self.resolved, &end)?.body {
                        TypeExpr::Union { .. } => (RefinedBaseKind::TaggedUnion, Vec::new()),
                        TypeExpr::Record { .. } => (RefinedBaseKind::Record, Vec::new()),
                        TypeExpr::StringLiteralUnion { values, .. } => literal(values),
                        _ => return None,
                    },
                    Ty::Imported { module, name } => {
                        let mut current = (module.as_str().to_string(), name.to_string());
                        let mut seen = indexmap::IndexSet::new();
                        loop {
                            if !seen.insert(current.clone()) {
                                return None; // cyclic alias across modules
                            }
                            match self.imported_type_decl(&current.0, &current.1)?.body {
                                Ty::Union { .. } => break (RefinedBaseKind::TaggedUnion, Vec::new()),
                                Ty::Record { .. } => break (RefinedBaseKind::Record, Vec::new()),
                                Ty::StringLiteralUnion(values) => break literal(&values),
                                Ty::Imported { module, name } => {
                                    current = (module.as_str().to_string(), name.to_string());
                                }
                                _ => return None,
                            }
                        }
                    }
                    _ => return None,
                };
                (Some(spelled), resolved)
            }
            _ => return None,
        };
        Some(EmitError::RefinedNonPrimitiveBase {
            name: t.name.to_string(),
            base,
            kind,
            members,
            predicate: glyph_formatter::format_expr(predicate),
            span: t.span,
        })
    }

    /// The body a module-local *descriptorless* alias `name` stands for, so a
    /// field typed by the alias validates like the inline type. The chain is
    /// the checker's (`resolve_alias_chain`), so what counts as a hop is
    /// decided once: with `type A = B` and `type B = "x" | "y"` the answer is
    /// the literal union. A chain that ends at a declaration with a descriptor
    /// never reaches here, because `has_descriptor` answers for the alias
    /// first (D46) and `field_check` emits `.is` on it; a chain that leaves
    /// the module answers the body of the alias that named the import, one
    /// hop, and `field_check`'s recursion on that body takes the import path,
    /// so the sibling's descriptor or leaf is what the field is checked
    /// against. `None` for a name that is not a local non-generic alias, and
    /// for a cycle, which the chain reports by answering its start unchanged.
    fn alias_leaf(&self, name: &str) -> Option<TypeExpr> {
        let start = self.local_type_named(name)?;
        let end = resolve_alias_chain(self.module, self.resolved, &self.lowerer, &start);
        let td = match &end {
            Ty::Named { .. } => {
                let td = direct_type_decl(self.module, self.resolved, &end)?;
                if end == start && alias_target(&self.lowerer, td).is_some() {
                    return None; // cyclic alias
                }
                td
            }
            Ty::Imported { .. } => direct_type_decl(self.module, self.resolved, &start)?,
            _ => return None,
        };
        if !td.generics.is_empty() {
            return None;
        }
        Some(td.body.clone())
    }

    /// The guard variable (`__is_T`) for a type parameter `name` in scope while a
    /// generic descriptor's field checks are generated, or `None` when `name` is
    /// not one of the current descriptor's parameters.
    fn param_guard(&self, name: &str) -> Option<String> {
        self.desc_param_guards
            .borrow()
            .iter()
            .find(|(p, _)| p == name)
            .map(|(_, g)| g.clone())
    }

    /// A runtime checker `(v, depth) => boolean` validating a value against
    /// `ty`, for passing as a generic descriptor's per-parameter checker
    /// argument. Reuses `field_value_check`, so a concrete type argument
    /// (`User`, `number`, `Array<User>`, a nested generic) is validated as
    /// deeply as a field of that type would be; an opaque argument falls back
    /// to the presence floor.
    ///
    /// The descriptor calls it with the depth of the value it hands over
    /// (D50), and the checker counts on from there. Whatever it throws is
    /// thrown inside the descriptor's check, whose public entry catches the
    /// sentinel, so building one does not make the site holding it throw.
    fn checker_lambda(&self, ty: &TypeExpr) -> String {
        self.checker_lambda_of(|| self.field_value_check(ty, "__cv"))
    }

    /// A checker `(__cv, __cd) => <check>`, with `check` built for the value
    /// `__cv` at the depth `__cd` (see [`Self::checker_lambda`]).
    fn checker_lambda_of(&self, check: impl FnOnce() -> String) -> String {
        let throws = self.depth_throws.get();
        let check = self.at_depth(Depth::param(CHECKER_DEPTH_PARAM), check);
        self.depth_throws.set(throws);
        // A checker that is only a call `f(__cv, __cd)` is `f` itself, so a
        // nested generic (`Box<Box<T>>`, `kids: Array<Box<T>>`) passes
        // `__is_T` or `User.__is` along rather than wrapping it in a lambda
        // rebuilt on every element.
        Self::bare_call(&check, "__cv", CHECKER_DEPTH_PARAM)
            .unwrap_or_else(|| format!("(__cv: unknown, {CHECKER_DEPTH_PARAM}: number) => {check}"))
    }

    /// The depth (D50) of the value at the access whose check is being built.
    fn depth(&self) -> Depth {
        self.check_depth.borrow().clone()
    }

    /// Run `f` with the value being checked at depth `d`.
    fn at_depth<T>(&self, d: Depth, f: impl FnOnce() -> T) -> T {
        let outer = self.check_depth.replace(d);
        let out = f();
        self.check_depth.replace(outer);
        out
    }

    /// Run `f` with the value being checked one level deeper: a part of the
    /// container whose check is being built.
    fn one_deeper<T>(&self, f: impl FnOnce() -> T) -> T {
        self.at_depth(self.depth().deeper(), f)
    }

    /// The walk `items.every(...)` over a container's parts, each one level
    /// under the container, with `part` building the check of one part
    /// (bound to `var`). `items` is parenthesized before `.every` when
    /// `paren` says it is an `as` expression.
    ///
    /// When the parts' depth is a parameter (`__d + 2`) and their check reads
    /// it, the walk is `every_at(items, depth, (var, __pd) => check)` instead:
    /// the depth is handed to the per-part check as an argument rather than
    /// captured, because a closure capturing `__d` allocates a context on
    /// every call of the check holding it, which cost a wide tree 10-25% of
    /// its check time. A literal depth (an `is` pattern's root) and a part
    /// check that never reads the depth (`Array<int>`) keep the plain
    /// `.every`, whose closure captures nothing new.
    fn every_part<E>(
        &self,
        items: &str,
        paren: bool,
        var: &str,
        part: impl FnOnce() -> Result<String, E>,
    ) -> Result<String, E> {
        let member = if paren { format!("({items})") } else { items.to_string() };
        let depth = self.depth().deeper();
        if depth.base.is_empty() {
            let check = self.at_depth(depth, part)?;
            return Ok(format!("{member}.every(({var}: unknown) => {check})"));
        }
        let outer_throws = self.depth_throws.replace(false);
        let check = self.at_depth(Depth::param(PART_DEPTH_PARAM), part);
        let reads_depth = self.depth_throws.get();
        self.depth_throws.set(outer_throws || reads_depth);
        let check = check?;
        if reads_depth || check.contains(PART_DEPTH_PARAM) {
            // A part checked by a plain call `f(part, depth)` hands `every_at`
            // the function itself (`Tree.__is`, `m.Tree.__is`, `__is_T`), so
            // no closure is built at all. Anything that binds more arguments
            // keeps its lambda, which `every_at` takes once per container.
            let checker = Self::bare_part_checker(&check, var)
                .unwrap_or_else(|| format!("({var}: unknown, {PART_DEPTH_PARAM}: number) => {check}"));
            Ok(format!(
                "{}({items}, {}, {checker})",
                self.depth_name("every_at"),
                depth.render()
            ))
        } else {
            Ok(format!("{member}.every(({var}: unknown) => {check})"))
        }
    }

    /// The function `f` when a part's check is exactly the call
    /// `f(var, __pd)` and `f` is a plain dotted name: a descriptor's `__is`
    /// (local, sibling or namespaced) or a generic parameter's checker. None
    /// of these reads `this`, so the function can be passed unbound.
    fn bare_part_checker(check: &str, var: &str) -> Option<String> {
        Self::bare_call(check, var, PART_DEPTH_PARAM)
    }

    /// The function `f` when `check` is exactly `f(var, depth)` with `f` a
    /// plain dotted name.
    fn bare_call(check: &str, var: &str, depth: &str) -> Option<String> {
        let callee = check.strip_suffix(&format!("({var}, {depth})"))?;
        let plain = !callee.is_empty()
            && callee.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
            && !callee.starts_with('.')
            && !callee.ends_with('.');
        plain.then(|| callee.to_string())
    }

    /// The aliased name of `internal/depth`'s export `name`, recorded
    /// so the module imports it.
    fn depth_name(&self, name: &'static str) -> String {
        self.used_depth_names.borrow_mut().insert(name);
        format!("{DEPTH_ALIAS_PREFIX}{name}")
    }

    /// The conjunct a check adds once it knows its value is an object or an
    /// array, which is entering one at the current depth (D50): the value is
    /// refused, by the sentinel, past `MAX_DEPTH`. `None` at a depth known to
    /// be within the limit, which is every depth an `is` pattern or a
    /// document writes out before any descriptor is entered.
    fn depth_guard(&self) -> Option<String> {
        let d = self.depth();
        if d.base.is_empty() && d.offset <= MAX_DEPTH {
            return None;
        }
        self.depth_throws.set(true);
        Some(format!(
            "({} <= {} || {}())",
            d.render(),
            self.depth_name("MAX_DEPTH"),
            self.depth_name("too_deep")
        ))
    }

    /// `depth_guard` as a ` && `-prefixed conjunct, or nothing.
    fn depth_conjunct(&self) -> String {
        self.depth_guard().map_or_else(String::new, |g| format!(" && {g}"))
    }

    /// The check of the descriptor `recv` (with the type arguments `targs`,
    /// rendered, and the checkers `checkers`, each comma-prefixed) on the
    /// value at `access`, at the current depth. At the root that is the
    /// descriptor's public `is`, which catches the depth sentinel itself;
    /// anywhere deeper it is the internal `__is`, handed the depth, whose
    /// sentinel the enclosing public entry catches.
    fn descriptor_check_call(&self, recv: &str, targs: &str, access: &str, checkers: &str) -> String {
        let d = self.depth();
        if d.is_root() {
            format!("{recv}.is{targs}({access}{checkers})")
        } else {
            self.depth_throws.set(true);
            format!("{recv}.__is{targs}({access}, {}{checkers})", d.render())
        }
    }

    /// The guard-parameter name a generic descriptor threads for type parameter
    /// `param` (`T` -> `__is_T`). Single-sourced so emission and call sites agree.
    fn guard_param_name(param: &str) -> String {
        format!("__is_{param}")
    }

    /// The issue for a key holding `null` in the optional field `fname` of
    /// type `ty` (D45). It names the declaration that accepts null when that
    /// declaration can be written and compiles: `Nullable<T>` for a plain
    /// `T`, and `Nullable<X>` for a type that is an `Option<X>` written
    /// inline or reached through any chain of aliases, a generic one with its
    /// arguments substituted, since `Nullable` of an `Option`, under any
    /// name, is E0227. When the only candidate would itself be E0227 (`X` is
    /// an `Option` or a `Nullable`) there is no such spelling and the message
    /// says so; when the chain leaves what this module can spell (a sibling's
    /// generic alias, or an `X` naming a sibling's own type) the suggestion
    /// is left out rather than guessed.
    fn null_issue_message(&self, fname: &str, ty: &TypeExpr) -> String {
        match self.null_hint(ty) {
            NullHint::Spell(t) => {
                format!("field `{fname}` is null; declare it `{fname}?: {t}` to accept null")
            }
            NullHint::NoSpelling => {
                format!("field `{fname}` is null, and its type has no spelling that accepts null")
            }
            NullHint::Omit => format!("field `{fname}` is null, and its type does not accept null"),
        }
    }

    fn null_hint(&self, ty: &TypeExpr) -> NullHint {
        match self.null_shape(ty, Origin::Local, 0) {
            NullShape::Option(inner, origin) => {
                match self.null_shape(&inner, origin, 0) {
                    NullShape::Option(..) | NullShape::Nullable => NullHint::NoSpelling,
                    NullShape::Unknown => NullHint::Omit,
                    NullShape::Other => match origin {
                        Origin::Local => NullHint::Spell(format!("Nullable<{}>", type_source(&inner))),
                        // The body is spelled in the sibling's scope; it is
                        // only this module's spelling when it names nothing
                        // but primitives and prelude containers.
                        Origin::Sibling(_) if names_only_builtins(&inner) => {
                            NullHint::Spell(format!("Nullable<{}>", type_source(&inner)))
                        }
                        Origin::Sibling(_) => NullHint::Omit,
                    },
                }
            }
            // A `Nullable` field takes null, so its check never reports one.
            NullShape::Nullable => NullHint::NoSpelling,
            NullShape::Other => NullHint::Spell(format!("Nullable<{}>", type_source(ty))),
            NullShape::Unknown => NullHint::Omit,
        }
    }

    /// Whether `ty`, read in `origin`'s scope, is an `Option` (with its
    /// argument, in the scope that spells it), a `Nullable`, some other type,
    /// or a type whose chain this module cannot follow. Aliases are followed
    /// the way the descriptor follows them: a local one through its body,
    /// a local generic one with its arguments substituted, and a sibling's
    /// non-generic one, by name or through a namespace, through the body the
    /// sibling exports, as many hops as the chain runs.
    fn null_shape<'s>(&'s self, ty: &TypeExpr, origin: Origin<'s>, depth: usize) -> NullShape<'s> {
        if depth > 16 {
            return NullShape::Unknown;
        }
        match ty {
            TypeExpr::Generic { base, args, .. } => {
                let TypeExpr::Path { segments, .. } = &**base else {
                    return NullShape::Other;
                };
                match (segments.len(), origin) {
                    (1, _) => {
                        let b = segments[0].as_ref();
                        let local = match origin {
                            Origin::Local => self.local_type_decl(b),
                            Origin::Sibling(_) => None,
                        };
                        if let Some(td) = local {
                            if td.generics.len() != args.len()
                                || td.refinement.is_some()
                                || matches!(td.body, TypeExpr::Record { .. } | TypeExpr::Union { .. })
                            {
                                return NullShape::Other;
                            }
                            // Unreachable at run time until G399 closes: a field typed by a
                            // generic alias of `Option` is E0304 before any null reaches it.
                            let subst: Vec<(String, TypeExpr)> = td
                                .generics
                                .iter()
                                .map(|g| g.name.to_string())
                                .zip(args.iter().cloned())
                                .collect();
                            return self.null_shape(&substitute_type_params(&td.body, &subst), origin, depth + 1);
                        }
                        let imported = match origin {
                            Origin::Local => self.import_named(b),
                            Origin::Sibling(_) => None,
                        };
                        match (b, args.len(), imported) {
                            (_, _, Some((m, name))) => self.imported_generic_shape(&m, &name),
                            ("Option", 1, None) => NullShape::Option(args[0].clone(), origin),
                            ("Nullable", 1, None) => NullShape::Nullable,
                            (_, _, None) if matches!(origin, Origin::Sibling(_)) => {
                                match b {
                                    "Array" | "Record" => NullShape::Other,
                                    _ => NullShape::Unknown,
                                }
                            }
                            _ => NullShape::Other,
                        }
                    }
                    (2, Origin::Local) => match self.namespace_module_path(segments[0].as_ref()) {
                        Some(m) => self.imported_generic_shape(&m, segments[1].as_ref()),
                        None => NullShape::Unknown,
                    },
                    _ => NullShape::Unknown,
                }
            }
            TypeExpr::Path { segments, .. } if segments.len() == 1 => {
                let b = segments[0].as_ref();
                match origin {
                    Origin::Local => {
                        if let Some(td) = self.local_type_decl(b) {
                            if !td.generics.is_empty()
                                || td.refinement.is_some()
                                || matches!(td.body, TypeExpr::Record { .. } | TypeExpr::Union { .. })
                            {
                                return NullShape::Other;
                            }
                            return self.null_shape(&td.body, origin, depth + 1);
                        }
                        match self.import_named(b) {
                            Some((m, name)) => self.sibling_shape(m, name, depth),
                            None => NullShape::Other,
                        }
                    }
                    Origin::Sibling(m) => {
                        if is_builtin_leaf(b) {
                            NullShape::Other
                        } else {
                            self.sibling_shape(m.to_string(), b.to_string(), depth)
                        }
                    }
                }
            }
            TypeExpr::Path { segments, .. } if segments.len() == 2 => match origin {
                Origin::Local => match self.namespace_module_path(segments[0].as_ref()) {
                    Some(m) => self.sibling_shape(m, segments[1].to_string(), depth),
                    None => NullShape::Unknown,
                },
                Origin::Sibling(_) => NullShape::Unknown,
            },
            _ => NullShape::Other,
        }
    }

    /// [`Self::null_shape`] of the type the sibling `module` exports as `name`.
    fn sibling_shape<'s>(&'s self, module: String, name: String, depth: usize) -> NullShape<'s> {
        let key = (module, name);
        if self.ctx.plain_descriptors.contains(&key) {
            return NullShape::Other;
        }
        if let Some((m, body)) = self.ctx.descriptorless_aliases.get_key_value(&key) {
            return self.null_shape(body, Origin::Sibling(m.0.as_str()), depth + 1);
        }
        self.imported_generic_shape(&key.0, &key.1)
    }

    /// A sibling's type the emitter has no spelled body for (a generic
    /// alias, or one it keeps private): a record or union is some other type,
    /// and anything else is a chain this module does not follow.
    fn imported_generic_shape<'s>(&'s self, module: &str, name: &str) -> NullShape<'s> {
        match self.imported_type_decl(module, name).map(|d| d.body) {
            Some(Ty::Record { .. } | Ty::Union { .. }) => NullShape::Other,
            _ => NullShape::Unknown,
        }
    }

    /// This module's own `type` declaration named `name`.
    fn local_type_decl(&self, name: &str) -> Option<&glyph_ast::TypeDecl> {
        self.module.items.iter().find_map(|d| match d {
            Decl::Type(td) if td.name.as_ref() == name => Some(td),
            _ => None,
        })
    }

    /// The module path and original name of a type imported by name.
    fn import_named(&self, name: &str) -> Option<(String, String)> {
        let &sym_id = self.resolved.symbols.by_name.get(name)?;
        let sym = self.resolved.symbols.table.get(sym_id)?;
        let SymbolKind::ImportNamed { path, original } = &sym.kind else {
            return None;
        };
        Some((glyph_resolver::path_key(path), original.to_string()))
    }

    /// "Field `field` is present on `obj`" (D45): an own key, whatever it
    /// holds. The one presence test every optional-field route uses, in
    /// `parse` and in `is`, so the two cannot disagree. An inherited key
    /// (`toString`) is not present, and a key holding `null` or `undefined`
    /// is.
    fn field_present(&self, obj: &str, field: &str) -> String {
        format!("{}.prototype.hasOwnProperty.call({obj}, \"{field}\")", self.g("Object"))
    }

    /// The `is` check of an optional field: absent, or present holding a
    /// value that is not `undefined` and passes the field type's `check`.
    /// `null` passes only when `check` takes it (`f?: Nullable<T>`).
    fn optional_field_check(present: &str, access: &str, check: &str) -> String {
        format!("(!{present} || ({access} !== undefined && {check}))")
    }

    /// One field's runtime check inside a record descriptor's `is` predicate. A
    /// required field must match its type (a missing field reads as `undefined`,
    /// which every check below rejects); an optional field also passes when its
    /// key is absent, and only then (D45, the rule `parse` applies too).
    fn record_field_check(&self, field: &RecordTypeField) -> String {
        let access = format!("(value as Record<string, unknown>).{}", field.name);
        let check = self.field_value_check(&field.ty, &access);
        if field.optional {
            Self::optional_field_check(&self.field_present("value", &field.name), &access, &check)
        } else {
            check
        }
    }

    /// The payload check for a tagged-union variant whose tag has already
    /// matched (used in the union descriptor's `is`): a record payload's fields
    /// (spread onto `value`) are checked like a record's, a single-value
    /// payload's `value` field is checked against its type, and a no-payload
    /// variant passes (`true`).
    fn union_variant_check(&self, v: &UnionVariant) -> String {
        match &v.payload {
            None => "true".to_string(),
            Some(TypeExpr::Record { fields, .. }) => {
                if fields.is_empty() {
                    "true".to_string()
                } else {
                    fields
                        .iter()
                        .map(|f| self.record_field_check(f))
                        .collect::<Vec<_>>()
                        .join(" && ")
                }
            }
            Some(ty) => self.field_value_check(ty, "(value as Record<string, unknown>).value"),
        }
    }

    /// A boolean expression validating that the unknown value `access` matches
    /// `ty` (G4 — the descriptor recurses rather than checking only one level):
    /// - a primitive by `typeof`;
    /// - a named type with a descriptor by `T.is(...)` (recurses into nested
    ///   records and unions);
    /// - `Array<E>` by `Array.isArray` plus an element check on every item;
    /// - `Option<E>` by its `{ tag: "None" } | { tag: "Some", value: E }` shape,
    ///   validating the payload of a `Some`;
    /// - a function-typed field by `typeof === "function"`;
    /// - anything else (an imported type, a bare generic parameter) conservatively
    ///   by "not undefined", the remaining shallow cases.
    fn field_value_check(&self, ty: &TypeExpr, access: &str) -> String {
        match self.field_check(ty, access) {
            FieldCheck::Deep(c) => c,
            FieldCheck::PresenceOnly | FieldCheck::Unverifiable(_) => {
                format!("{access} !== undefined")
            }
        }
    }

    /// The predicate for a part of a container (an element, a map value, a
    /// payload, an inline record's field), or `None` when the part has no
    /// runtime check, which makes the whole container unverifiable. `origin`
    /// is the enclosing type's, so a sibling's `Array<int>` element is read
    /// where the array was.
    ///
    /// An `unknown` part gets the presence floor a record field of type
    /// `unknown` gets, so a container of `unknown` is checked by its shape:
    /// `Array<unknown>` is an array, `Record<string, unknown>` a non-array
    /// object. Treating that part as unverifiable instead refused
    /// `Bag.parse` over an `items: Array<unknown>` field and left
    /// `json.parse<Array<unknown>>` with nothing to check, though the
    /// container has a complete check: `unknown` claims nothing about the
    /// part, and the container's shape is all the type says.
    ///
    /// `Err` carries why the part has no check, which is the container's
    /// reason too: `Option<Shape>` is refused because `Shape` is an interface.
    fn part_check(&self, ty: &TypeExpr, access: &str, origin: Origin) -> Result<String, NoCheckCause> {
        match self.field_check_in(ty, access, origin) {
            FieldCheck::Deep(c) => Ok(c),
            FieldCheck::PresenceOnly => Ok(format!("{access} !== undefined")),
            FieldCheck::Unverifiable(cause) => Err(cause),
        }
    }

    /// The prelude kind a bare type name written in this module resolved to,
    /// or `None` for a name that is a user's type: a `type` or variant this
    /// module declares, a project sibling's exported type, or a type
    /// parameter. This is the checker's own reading of the name: a user's
    /// `type Option<T> = ...` resolves to the module's declaration and
    /// answers `None` here, where the spelling would have said `Option`.
    ///
    /// Two resolutions read as the prelude type the name spells. A span the
    /// resolver recorded nothing for (a name it could not resolve, which is
    /// already a diagnostic) keeps the reading the program had. And a name
    /// bound to a namespace, an alias or a stdlib import is not a type at
    /// all: the resolver has one symbol table, so `import std/string` binds
    /// `string` and the type `string` resolves to that binding, which the
    /// lowerer answers `Unknown` for. That leaves every `string` annotation
    /// in such a module unchecked by the checker (it is a finding of this
    /// change, not a fix of it), and reading the resolution as a user type
    /// here would turn every such field into E0304 across the corpus. The
    /// type is the prelude's, which is what the lowerer itself says for a
    /// prelude container reached through `import std/result { Result }`.
    fn prelude_kind_of_name(&self, te: &TypeExpr) -> Option<PreludeKind> {
        let TypeExpr::Path { segments, span } = te else {
            return None;
        };
        let [name] = segments.as_slice() else {
            return None;
        };
        let id = match self.resolved.resolutions.get(*span) {
            Some(ResolvedRef::Prelude(id)) => id,
            Some(ResolvedRef::Local(_)) => return None,
            Some(ResolvedRef::Module(id)) => {
                let sym = self.resolved.symbols.table.get(id)?;
                match &sym.kind {
                    SymbolKind::Type { .. } | SymbolKind::Variant { .. } => return None,
                    SymbolKind::ImportNamed { path, .. }
                        if path.segments.first().map(|s| s.as_ref()) != Some("std") =>
                    {
                        return None
                    }
                    _ => self.prelude.lookup(name.as_ref())?,
                }
            }
            None => self.prelude.lookup(name.as_ref())?,
        };
        match self.prelude.table.get(id)?.kind {
            SymbolKind::Prelude { kind } => Some(kind),
            _ => None,
        }
    }

    /// The prelude kind under `name` in the prelude table, by spelling alone:
    /// the reading a sibling's body gets, and the fallback for a local name
    /// the resolver recorded nothing for.
    fn prelude_kind_by_spelling(&self, name: &str) -> Option<PreludeKind> {
        let id = self.prelude.lookup(name)?;
        match self.prelude.table.get(id)?.kind {
            SymbolKind::Prelude { kind } => Some(kind),
            _ => None,
        }
    }

    /// The shape of `te` for a runtime check. A local type is read through
    /// the resolver and the prelude, so the decision is the checker's and a
    /// user declaration named like a prelude type is `Other`; a sibling's
    /// body is read from its spelling (see [`Origin`]).
    fn type_shape(&self, te: &TypeExpr, origin: Origin) -> TypeShape {
        let kind = match (origin, te) {
            (Origin::Local, TypeExpr::Path { .. }) => self.prelude_kind_of_name(te),
            (Origin::Local, TypeExpr::Generic { base, .. }) => self.prelude_kind_of_name(base),
            (Origin::Sibling(_), TypeExpr::Path { segments, .. }) => match segments.as_slice() {
                [name] => self.prelude_kind_by_spelling(name.as_ref()),
                _ => None,
            },
            (Origin::Sibling(_), TypeExpr::Generic { base, .. }) => match base.as_ref() {
                TypeExpr::Path { segments, .. } => segments
                    .last()
                    .and_then(|n| self.prelude_kind_by_spelling(n.as_ref())),
                _ => None,
            },
            _ => None,
        };
        match (te, kind) {
            (TypeExpr::Path { .. }, Some(PreludeKind::UnknownTop)) => TypeShape::UnknownTop,
            (TypeExpr::Path { .. }, Some(PreludeKind::Int)) => TypeShape::Int,
            (TypeExpr::Path { .. }, Some(PreludeKind::String)) => TypeShape::Typeof("string"),
            (TypeExpr::Path { .. }, Some(PreludeKind::Number)) => TypeShape::Typeof("number"),
            (TypeExpr::Path { .. }, Some(PreludeKind::BigInt)) => TypeShape::Typeof("bigint"),
            (TypeExpr::Path { .. }, Some(PreludeKind::Bool)) => TypeShape::Typeof("boolean"),
            (TypeExpr::Path { .. }, Some(PreludeKind::Void)) => TypeShape::Typeof("undefined"),
            (TypeExpr::Generic { .. }, Some(PreludeKind::Array)) => TypeShape::Array,
            (TypeExpr::Generic { .. }, Some(PreludeKind::Nullable)) => TypeShape::Nullable,
            (TypeExpr::Generic { .. }, Some(PreludeKind::Option)) => TypeShape::Option,
            (TypeExpr::Generic { .. }, Some(PreludeKind::Record)) => TypeShape::Record,
            _ => TypeShape::Other,
        }
    }

    /// Record that `field_check_in` reached `leaf` and wrote `check` for it,
    /// when the access is a `Record`'s key ([`KEY_ACCESS`]) and
    /// [`Self::record_key_check`] is collecting.
    fn note_key_leaf(&self, access: &str, check: &str, leaf: KeyLeaf) {
        if access != KEY_ACCESS {
            return;
        }
        if let Some(list) = self.key_leaves.borrow_mut().as_mut() {
            list.push((check.to_string(), leaf));
        }
    }

    /// The check of the keys of the object at `obj`, for `record`, a
    /// `Record` whose key type is `key` (G367): `Ok(None)` when the key type
    /// is `string` (or a plain alias of it, or `unknown`) and there is
    /// nothing to check, `Ok(Some(c))` for a conjunct to add to the object
    /// check, and `Err` when the key type has no runtime check, which makes
    /// the `Record` unverifiable.
    ///
    /// The key type is resolved by the check a field of that type gets,
    /// written at [`KEY_ACCESS`], so it is reached however it is spelled
    /// (declared here, an alias chain, imported by name, through a
    /// namespace, in a sibling alias's body) and refused where a field of it
    /// would be. Which kind of key it is comes from the leaf that check
    /// ended at ([`KeyLeaf`]):
    ///
    /// - a string-literal union: each own key is a member, and there are as
    ///   many keys as members, so every member is present;
    /// - `int`, `number` or a refinement of either: each key is the
    ///   canonical spelling of a number (`"" + Number(k) === k`, the only
    ///   key `m[n] = v` makes), and that number passes the key type's check;
    /// - anything else (a `where`-refined string, a generic's type
    ///   parameter checked by its passed checker): each key passes the key
    ///   type's check.
    ///
    /// The keys are `Object.keys`, the own enumerable ones `Object.values`
    /// walks for the values. Both places that build a `Record` check call
    /// this: [`Self::is_container_check`] for an `is` pattern, and the
    /// `Record` arm of [`Self::field_check_in`] for everything else.
    fn record_key_check(
        &self,
        record: &TypeExpr,
        key: &TypeExpr,
        obj: &str,
        origin: Origin,
    ) -> Result<Option<String>, NoCheckCause> {
        let outer = self.key_leaves.replace(Some(Vec::new()));
        let check = self.field_check_in(key, KEY_ACCESS, origin);
        let leaves = self.key_leaves.replace(outer).unwrap_or_default();
        let check = match check {
            FieldCheck::PresenceOnly => return Ok(None),
            FieldCheck::Unverifiable(_) => {
                return Err(NoCheckCause::RecordKey(Box::new(RecordKeyName {
                    record: type_label(record),
                    key: type_label(key),
                })))
            }
            FieldCheck::Deep(c) => c,
        };
        // The leaf whose check is the whole check: one a wrapper around it
        // (`Nullable<K>`) did not reach, so a wrapped leaf is not the key's.
        let leaf = leaves.into_iter().rev().find(|(c, _)| *c == check).map(|(_, l)| l);
        let domain = match leaf {
            Some(KeyLeaf::String) => KeyDomain::Any,
            Some(KeyLeaf::Number) => KeyDomain::Numbers,
            Some(KeyLeaf::Members(mut members)) => {
                members.sort();
                members.dedup();
                KeyDomain::Members { check, count: members.len() }
            }
            Some(KeyLeaf::Descriptor(target)) => {
                match target.and_then(|(module, name)| self.refined_key_is_numeric(&module, &name)) {
                    Some(true) => KeyDomain::Numbers,
                    _ => KeyDomain::Strings(check),
                }
            }
            Some(KeyLeaf::Param(param)) => {
                if let Some(list) = self.key_param_uses.borrow_mut().as_mut() {
                    if !list.contains(&param) {
                        list.push(param);
                    }
                }
                KeyDomain::Strings(check)
            }
            None => KeyDomain::Strings(check),
        };
        let keys = format!("{}.keys({obj} as object)", self.g("Object"));
        Ok(match domain {
            KeyDomain::Any => None,
            KeyDomain::Members { check, count } => Some(format!(
                "{keys}.length === {count} && {keys}.every(({KEY_ACCESS}: string) => {check})"
            )),
            KeyDomain::Strings(check) => Some(format!("{keys}.every(({KEY_ACCESS}: string) => {check})")),
            KeyDomain::Numbers => {
                let n = format!("{}({KEY_ACCESS})", self.g("Number"));
                let check = match self.field_check_in(key, &n, origin) {
                    FieldCheck::Deep(c) => c,
                    FieldCheck::PresenceOnly => "true".to_string(),
                    FieldCheck::Unverifiable(cause) => return Err(cause),
                };
                Some(format!(
                    "{keys}.every(({KEY_ACCESS}: string) => \"\" + {n} === {KEY_ACCESS} && {check})"
                ))
            }
        })
    }

    /// Whether the type `name` of the project module `module`, a key type
    /// checked by its descriptor, is a refinement of a number (`true`) or of
    /// a string (`false`); `None` for any other type (a record, a tagged
    /// union), whose descriptor no string key passes. Read through the
    /// checker's lowering: this module's declarations by their alias chain
    /// and body, another module's by the declaration its own module lowered.
    fn refined_key_is_numeric(&self, module: &str, name: &str) -> Option<bool> {
        let ty = if module == self.ctx.module_path {
            self.local_type_named(name)?
        } else {
            Ty::Imported { module: module.into(), name: Ident::from(name) }
        };
        self.key_ty_is_numeric(&ty, 0)
    }

    /// [`Self::refined_key_is_numeric`] for a lowered type, `depth` hops in.
    fn key_ty_is_numeric(&self, ty: &Ty, depth: u8) -> Option<bool> {
        if depth > 32 {
            return None;
        }
        match resolve_alias_chain(self.module, self.resolved, &self.lowerer, ty) {
            Ty::Prim(Primitive::Number | Primitive::Int) => Some(true),
            Ty::Prim(Primitive::String) | Ty::StringLiteralUnion(_) => Some(false),
            named @ Ty::Named { .. } => {
                let td = direct_type_decl(self.module, self.resolved, &named)?;
                if !td.generics.is_empty()
                    || matches!(td.body, TypeExpr::Record { .. } | TypeExpr::Union { .. })
                {
                    return None;
                }
                self.key_ty_is_numeric(&self.lowerer.lower(&td.body), depth + 1)
            }
            Ty::Imported { module, name } => {
                let decl = self.ctx.decls.imported_type_decl(module.as_str(), name.as_ref())?;
                if !decl.generics.is_empty() {
                    return None;
                }
                self.key_ty_is_numeric(&decl.body, depth + 1)
            }
            _ => None,
        }
    }

    /// The real check for a field of type `ty`, or `None` when there is nothing
    /// to check it with.
    ///
    /// `None` is the honest answer for a type the emitter cannot see into: a
    /// host handle, an `extern_ts` type, a bare `unknown`, a generic tagged
    /// union (only generic *records* carry a descriptor). It propagates, so an
    /// `Array<Socket>` is unverifiable even though its array-ness is checkable:
    /// what a descriptor claims is the field's declared type, and checking half
    /// of it while reporting all of it is the thing worth refusing.
    ///
    /// `field_value_check` substitutes the old presence floor so the emitted
    /// code is unchanged for callers that only want a boolean. What changed is
    /// that the caller can now *ask* whether the boolean means anything, which
    /// is what E0304 is built on. Deciding it here rather than in a parallel
    /// predicate is deliberate: an error that disagreed with the emitted check
    /// would either refuse a checkable type or let a lie through.
    fn field_check(&self, ty: &TypeExpr, access: &str) -> FieldCheck {
        self.field_check_in(ty, access, Origin::Local)
    }

    /// `field_check` with the type's origin made explicit. The shape of `ty`
    /// is decided by `type_shape` from the checker's reading of a local type
    /// (G213: a user's `type Option<T> = { label: T }` is `Other` and gets
    /// its own descriptor's check, where the spelling gave it the prelude's
    /// `{ tag: "None" } | { tag: "Some", value }` shape and accepted a value
    /// with no `label`), and from the spelling of a sibling's body.
    fn field_check_in(&self, ty: &TypeExpr, access: &str, origin: Origin) -> FieldCheck {
        let shape = self.type_shape(ty, origin);
        // `unknown` is satisfied by every value, so a required field of it is
        // fully checked by being there. Emitting a type branch as well would be
        // a branch that can never fire, which is what this whole change is about.
        if shape == TypeShape::UnknownTop {
            return FieldCheck::PresenceOnly;
        }
        // `int` is a whole `number`: the leaf check that `number` cannot express.
        if shape == TypeShape::Int {
            let check = format!(
                "(typeof {access} === \"number\" && {}.isInteger({access}))",
                self.g("Number")
            );
            self.note_key_leaf(access, &check, KeyLeaf::Number);
            return FieldCheck::Deep(check);
        }
        if let TypeShape::Typeof(jt) = shape {
            let check = format!("typeof {access} === \"{jt}\"");
            match jt {
                "string" => self.note_key_leaf(access, &check, KeyLeaf::String),
                "number" => self.note_key_leaf(access, &check, KeyLeaf::Number),
                _ => {}
            }
            return FieldCheck::Deep(check);
        }
        match ty {
            TypeExpr::Path { segments, .. } if segments.len() == 1 => {
                let name = segments[0].as_ref();
                // A name in a sibling's body is a name in the sibling's scope,
                // and nothing below reads that scope: each branch resolves the
                // name here, where it can be another record of the same name.
                if let Origin::Sibling(module) = origin {
                    // A type parameter of a generic being judged: its checker
                    // is passed in, so the walk counts it as checked.
                    if self.is_judged_generic_param(module, name) {
                        self.note_key_leaf(access, "true", KeyLeaf::Param(name.to_string()));
                        return FieldCheck::Deep("true".to_string());
                    }
                    return self.sibling_name_check(module, name, access);
                }
                if let Some(guard) = self.param_guard(name) {
                    // A field typed as one of the enclosing generic descriptor's
                    // parameters: validate it with the checker threaded in at the
                    // call site, not a presence check. The checker is handed
                    // the field's depth (D50), and may throw the sentinel.
                    self.depth_throws.set(true);
                    let check = format!("{guard}({access}, {})", self.depth().render());
                    self.note_key_leaf(access, &check, KeyLeaf::Param(name.to_string()));
                    FieldCheck::Deep(check)
                } else if self.is_judged_generic_param(self.ctx.module_path, name) {
                    // A type parameter of a generic of this module being
                    // judged: its checker is passed in, as on the sibling path.
                    self.note_key_leaf(access, "true", KeyLeaf::Param(name.to_string()));
                    FieldCheck::Deep("true".to_string())
                } else if self.has_descriptor(name) {
                    let target = self.descriptor_target(name);
                    self.note_delegation(target.clone());
                    let check = self.descriptor_check_call(name, "", access, "");
                    self.note_key_leaf(access, &check, KeyLeaf::Descriptor(target));
                    FieldCheck::Deep(check)
                } else if let Some(leaf) = self.alias_leaf(name) {
                    // A non-record type alias (`type Tier = "free" | "pro"`,
                    // `type Count = int`): resolve to its leaf so a field typed by
                    // the alias gets the same runtime check as the inline type
                    // (membership, isInteger, …), not a bare presence check.
                    // The leaf is this module's, so it keeps the caller's origin.
                    self.field_check_in(&leaf, access, origin)
                } else if let Some((module, owner, leaf)) =
                    self.import_module_path(name).and_then(|m| {
                        let (owner, leaf) = self.resolve_imported_alias_leaf(&m, name)?;
                        Some((m, owner, leaf))
                    })
                {
                    // The same alias, imported from a sibling module. Without
                    // this the D30 membership check survives at home and
                    // evaporates across the import. The leaf is the sibling's
                    // body, read by its spelling.
                    self.expand_sibling_alias(&module, &owner, &leaf, access)
                } else {
                    FieldCheck::Unverifiable(self.local_name_cause(name))
                }
            }
            // A namespaced reference to another project module's type
            // (`import types` then a field typed `types.Inner`): the descriptor
            // is reachable as `types.Inner`, the same binding the emitted type
            // annotation uses, so the check is as deep as the named-import form.
            TypeExpr::Path { segments, .. } if segments.len() == 2 => {
                let ns = segments[0].as_ref();
                let name = segments[1].as_ref();
                // In a sibling's body, `ns` is the sibling's namespace import,
                // not this module's binding of the same name.
                if let Origin::Sibling(module) = origin {
                    return match self.sibling_import(module, ns) {
                        Some(SiblingImport { module: home, original: None }) => self
                            .follow_sibling_import(&home, name, |e| {
                                e.sibling_name_check(&home, name, access)
                            })
                            .unwrap_or(FieldCheck::Unverifiable(NoCheckCause::Opaque)),
                        _ => FieldCheck::Unverifiable(
                            self.sibling_miss(module, &format!("{ns}.{name}"), ns),
                        ),
                    };
                }
                if self.has_namespaced_descriptor(ns, name) {
                    let target = self.namespace_module_path(ns).map(|m| (m, name.to_string()));
                    self.note_delegation(target.clone());
                    let check = self.descriptor_check_call(&format!("{ns}.{name}"), "", access, "");
                    self.note_key_leaf(access, &check, KeyLeaf::Descriptor(target));
                    FieldCheck::Deep(check)
                } else if let Some(module) = self.namespace_module_path(ns) {
                    // `import catalog` then a field typed `catalog.ColType`:
                    // the same descriptorless alias reached through a namespace.
                    match self.resolve_imported_alias_leaf(&module, name) {
                        Some((owner, leaf)) => {
                            self.expand_sibling_alias(&module, &owner, &leaf, access)
                        }
                        None => FieldCheck::Unverifiable(self.exported_name_cause(&module, name)),
                    }
                } else {
                    FieldCheck::Unverifiable(NoCheckCause::Opaque)
                }
            }
            TypeExpr::Generic { base, args, .. } => {
                let base_name = match base.as_ref() {
                    TypeExpr::Path { segments, .. } => segments.last().map(|s| s.as_ref()),
                    _ => None,
                };
                // The prelude containers are matched by shape, which for a
                // local type is the resolution's answer and never the
                // spelling's; a user's own `Option<T>` is `Other` and falls
                // to its descriptor below. The base name is read only for
                // rendering that descriptor call.
                match (shape, base_name, args.as_slice()) {
                    (TypeShape::Array, _, [elem]) => {
                        let walk = match self.every_part(
                            &format!("{access} as ReadonlyArray<unknown>"),
                            true,
                            "__e",
                            || self.part_check(elem, "__e", origin),
                        ) {
                            Ok(c) => c,
                            Err(cause) => return FieldCheck::Unverifiable(cause),
                        };
                        FieldCheck::Deep(format!(
                            "{}.isArray({access}){} && {walk}",
                            self.g("Array"),
                            self.depth_conjunct()
                        ))
                    }
                    // `Nullable<T>` (D45): `null` or a `T`. The inner check is
                    // the one a bare `T` field gets, so `Nullable<int>` still
                    // rejects `3.5` and `Nullable<User>` still delegates to
                    // `User.is`. `Nullable<unknown>` is `unknown`, since that
                    // already admits null, and stays the presence floor; any
                    // other unverifiable `T` stays unverifiable (E0304), because
                    // `=== null || true` would be a check that never checks.
                    (TypeShape::Nullable, _, [inner]) => {
                        if self.type_shape(inner, origin) == TypeShape::UnknownTop {
                            return FieldCheck::PresenceOnly;
                        }
                        let inner_check = match self.part_check(inner, access, origin) {
                            Ok(c) => c,
                            Err(cause) => return FieldCheck::Unverifiable(cause),
                        };
                        FieldCheck::Deep(format!("({access} === null || {inner_check})"))
                    }
                    (TypeShape::Option, _, [inner]) => {
                        let tag = format!("(({access}) as {{ tag?: unknown }}).tag");
                        let value = format!("(({access}) as {{ value?: unknown }}).value");
                        // The `{ tag, value }` object is one level (D50), and
                        // the payload one under it.
                        let inner_check = match self.one_deeper(|| self.part_check(inner, &value, origin)) {
                            Ok(c) => c,
                            Err(cause) => return FieldCheck::Unverifiable(cause),
                        };
                        let guard = self.depth_conjunct();
                        FieldCheck::Deep(format!(
                            "(typeof {access} === \"object\" && {access} !== null{guard} && ({tag} === \"None\" || ({tag} === \"Some\" && {inner_check})))"
                        ))
                    }
                    // `Record<K, V>` is a structural object map: reject non-objects
                    // (a string, an array, null), recurse the value type over
                    // every entry, so a `Record<string, number>` field can never
                    // bind to a string or an object whose values are not numbers,
                    // and check every key against `K` (G367), which for
                    // `string` adds nothing.
                    (TypeShape::Record, _, [key, value]) => {
                        let walk = match self.every_part(
                            &format!("{}.values({access} as Record<string, unknown>)", self.g("Object")),
                            false,
                            "__v",
                            || self.part_check(value, "__v", origin),
                        ) {
                            Ok(c) => c,
                            Err(cause) => return FieldCheck::Unverifiable(cause),
                        };
                        let keys = match self.one_deeper(|| self.record_key_check(ty, key, access, origin)) {
                            Ok(keys) => keys.map_or_else(String::new, |c| format!(" && {c}")),
                            Err(cause) => return FieldCheck::Unverifiable(cause),
                        };
                        FieldCheck::Deep(format!(
                            "(typeof {access} === \"object\" && {access} !== null && !{arr}.isArray({access}){guard} && {walk}{keys})",
                            arr = self.g("Array"),
                            guard = self.depth_conjunct()
                        ))
                    }
                    // A field typed as a generic record (`Paginated<User>`): call
                    // its descriptor's `is` with a synthesized checker per type
                    // argument. Type arguments are omitted here because the call is
                    // used only as a boolean. The descriptor may be module-local or
                    // imported; `generic_descriptor_arity` resolves both, so a
                    // nested cross-module argument (`Box.parse<Box<User>>`)
                    // validates deeply instead of falling to the presence floor.
                    // Only for a local application: the arity and the checkers
                    // are read in this module's scope, so a sibling's
                    // `Page<User>` would be checked with this module's `Page`.
                    // The arity and the descriptor are looked up by `gname`,
                    // the last segment, so `w.Box<int>` would be checked with
                    // a local `Box` (G366). A namespaced application is
                    // checked only when that bare name is the same generic
                    // (`import model { Page }` beside `import model as m`);
                    // otherwise it falls to the refusal below, the one it
                    // gets with no bare name at all (G354).
                    (_, Some(gname), _)
                        if origin == Origin::Local
                            && self.generic_descriptor_arity(gname) > 0
                            && (!is_namespaced_generic(ty)
                                || self.namespaced_generic_is_bare_name(base, gname)) =>
                    {
                        // An argument with no check of its own makes the
                        // application unverifiable, as a container's part
                        // does: its checker would be the presence floor, and
                        // `json.parse<Pair<Shape>>` returned `Ok` with
                        // anything in `a` (record 90).
                        for a in args {
                            if let FieldCheck::Unverifiable(cause) = self.field_check(a, "__cv") {
                                return FieldCheck::Unverifiable(cause);
                            }
                        }
                        let checkers = args
                            .iter()
                            .map(|a| self.checker_lambda(a))
                            .collect::<Vec<_>>()
                            .join(", ");
                        // The descriptor checks the generic's own fields as
                        // well as the arguments; a judged check reads them
                        // (G347), and the predicate is the same either way.
                        self.note_generic_application(
                            self.generic_record_target(gname),
                            None,
                            self.key_args(args, Origin::Local),
                        );
                        FieldCheck::Deep(self.descriptor_check_call(gname, "", access, &format!(", {checkers}")))
                    }
                    // A sibling's application is read in the sibling's scope,
                    // and checked by the generic record of the module that
                    // declares it.
                    _ => match origin {
                        // A generic record named through a namespace import
                        // (`m.Box<int>` under `import model as m`) is checked
                        // by the descriptor of the module that declares it,
                        // with the arguments read here, as a sibling's
                        // application is (G354).
                        Origin::Local => self
                            .local_namespaced_generic_home(base)
                            .and_then(|(home, gname)| {
                                self.home_generic_check(&home, &gname, args, access, Origin::Local)
                            })
                            .unwrap_or_else(|| FieldCheck::Unverifiable(self.local_generic_cause(base))),
                        Origin::Sibling(module) => {
                            self.sibling_generic_check(module, base, args, access)
                        }
                    },
                }
            }
            // A function-typed field (`run: fn(x: number) -> number`) is
            // validated by `typeof === "function"`. Arity and parameter types
            // are unobservable at runtime, but function-ness is the sound floor
            // and strictly better than the old presence-only check (a `run: 5`
            // would have passed).
            TypeExpr::Fn { .. } => FieldCheck::Deep(format!("typeof {access} === \"function\"")),
            // An inline record type (`{ a: number, b: T }`) as a field's type:
            // validate it is a non-null object and recurse into each field, so
            // the descriptor's recursion is not silently shallow here.
            TypeExpr::Record { fields, .. } => {
                let mut checks = vec![
                    format!("typeof {access} === \"object\""),
                    format!("{access} !== null"),
                ];
                checks.extend(self.depth_guard());
                for f in fields {
                    let sub = format!("({access} as Record<string, unknown>).{}", f.name);
                    let c = match self.one_deeper(|| self.part_check(&f.ty, &sub, origin)) {
                        Ok(c) => c,
                        Err(cause) => return FieldCheck::Unverifiable(cause),
                    };
                    if f.optional {
                        let present = self.field_present(&format!("{access} as object"), &f.name);
                        checks.push(Self::optional_field_check(&present, &sub, &c));
                    } else {
                        checks.push(c);
                    }
                }
                FieldCheck::Deep(format!("({})", checks.join(" && ")))
            }
            // A string-literal union field validates by membership: the value
            // must be one of the declared literals, not merely a string. This is
            // the leaf-value check that a bare `string` cannot express.
            TypeExpr::StringLiteralUnion { values, .. } => {
                if values.is_empty() {
                    let check = format!("typeof {access} === \"string\"");
                    self.note_key_leaf(access, &check, KeyLeaf::String);
                    return FieldCheck::Deep(check);
                }
                let arms: Vec<String> = values
                    .iter()
                    .map(|v| format!("{access} === {}", escape_double_quoted(v)))
                    .collect();
                let check = format!("({})", arms.join(" || "));
                self.note_key_leaf(
                    access,
                    &check,
                    KeyLeaf::Members(values.iter().map(|v| v.to_string()).collect()),
                );
                FieldCheck::Deep(check)
            }
            _ => FieldCheck::Unverifiable(NoCheckCause::Opaque),
        }
    }

    /// Bind a constructor arm's payload from the scrutinee temporary `m`: a
    /// single identifier binds the whole scrutinee object when the variant's
    /// payload is a record written inline (its fields are spread flat as
    /// `{ tag, ...fields }`, so the object itself carries them), or reads the
    /// `value` field for any other payload (`Ok(x)`, `Some(x)`, `Paid(r)` over
    /// `Paid(Receipt)`). An object pattern reads its fields from the same
    /// place. No args and a `_` wildcard (`Err(_)`) bind nothing.
    fn emit_arm_binds(&mut self, m: &str, args: &[Pattern], record_payload: bool) {
        match args {
            [Pattern::Ident { name, .. }] => {
                if record_payload {
                    self.line(&format!("const {name} = {m};"));
                } else {
                    self.line(&format!("const {name} = {m}.{PAYLOAD};"));
                }
            }
            // Reading the tag object for a named record payload too gave
            // `undefined` for every field (G915).
            [Pattern::Object { fields, .. }] => {
                let base = if record_payload {
                    m.to_string()
                } else {
                    format!("{m}.{PAYLOAD}")
                };
                for f in fields {
                    if let Some(binding) = f.bound_name() {
                        self.line(&format!("const {binding} = {base}.{};", f.key));
                    }
                }
            }
            _ => {}
        }
    }

    /// Emit the statements of a value block (a function body, or a block match
    /// arm). Every statement but the last emits plainly; the last sits in tail
    /// position, handled by `emit_tail_stmt` per `term`:
    /// - `Return`: the block's value is its final expression (an implicit
    ///   return, like Rust) — a tail bare expression becomes `return expr`, a
    ///   tail `match` lowers in return position, a tail `E?` returns its `Ok`
    ///   payload.
    /// - `Break`: the block runs for effect; a non-diverging tail gets a
    ///   trailing `break;` when `break_on_fall` (inside a `switch` case).
    fn emit_value_block_stmts(
        &mut self,
        stmts: &[Stmt],
        term: ArmTerm,
        break_on_fall: bool,
    ) -> Result<(), EmitError> {
        // 0.1.16 `defer`: the first defer wraps the statements after it in
        // `try { ... } finally { <deferred>; }`. The wrapped rest keeps this
        // block's terminal context (`term`), so a tail `return`/value inside the
        // `try` still produces the block's value and the deferred runs after it
        // on every path. Nested defers recurse for last-in-first-out order.
        if let Some(i) = stmts.iter().position(|s| matches!(s, Stmt::Defer(_))) {
            for s in &stmts[..i] {
                self.emit_stmt(s)?;
            }
            let Stmt::Defer(d) = &stmts[i] else { unreachable!() };
            self.line("try {");
            self.indent += 1;
            self.emit_value_block_stmts(&stmts[i + 1..], term, break_on_fall)?;
            self.indent -= 1;
            self.line("} finally {");
            self.indent += 1;
            let v = self.emit_value(&d.expr)?;
            self.line(&format!("{v};"));
            self.indent -= 1;
            self.line("}");
            return Ok(());
        }
        let Some((last, init)) = stmts.split_last() else {
            // An empty block yields nothing, so it emits no terminating statement
            // of its own. Inside a `switch` case (`break_on_fall`) that means the
            // case would fall through into the next one, so it needs an explicit
            // `break` regardless of position: in statement position it exits the
            // switch after running for effect, and in return position the void
            // arm has no value to `return`, so it breaks out of the switch and
            // the function falls off its end, yielding `void`.
            if break_on_fall {
                self.line("break;");
            }
            return Ok(());
        };
        for stmt in init {
            self.emit_stmt(stmt)?;
        }
        self.emit_tail_stmt(last, term, break_on_fall)
    }

    /// Emit the final statement of a value block in tail position. See
    /// `emit_value_block_stmts` for the `term` contract.
    fn emit_tail_stmt(
        &mut self,
        stmt: &Stmt,
        term: ArmTerm,
        break_on_fall: bool,
    ) -> Result<(), EmitError> {
        self.marked(stmt.span(), MappedKind::Stmt, |e| {
            e.emit_tail_stmt_unmarked(stmt, term, break_on_fall)
        })
    }

    fn emit_tail_stmt_unmarked(
        &mut self,
        stmt: &Stmt,
        term: ArmTerm,
        break_on_fall: bool,
    ) -> Result<(), EmitError> {
        match stmt {
            // A tail `match` inherits the position: its arms `return` the value
            // in return position or run for effect in statement position. It
            // breaks its own arms; a statement-position nested switch still
            // needs the outer break after it.
            Stmt::Expr(Expr::Match { scrutinee, arms, .. }) => {
                self.emit_match_dispatch(scrutinee, arms, term)?;
                // Regardless of `term`: the nested switch breaks its own arms,
                // so control reaches here whenever any inner arm produced no
                // value, and without a break it runs on into the outer switch's
                // next case or its `default: throw`. When every inner arm does
                // diverge this break is unreachable, which is valid.
                if break_on_fall {
                    self.line("break;");
                }
            }
            // A tail `E?`: propagate an `Err`; in value position the block's
            // value is the unwrapped `Ok` payload.
            Stmt::Expr(Expr::Postfix {
                op: PostfixOp::Try,
                operand,
                ..
            }) => {
                let r = self.emit_try_unwrap(operand)?;
                match term {
                    ArmTerm::Return => self.emit_return(&format!("{r}.{PAYLOAD}")),
                    ArmTerm::Break => {
                        if break_on_fall {
                            self.line("break;");
                        }
                    }
                    ArmTerm::Assign => {
                        let t = self.assign_target.borrow().clone().unwrap_or_default();
                        self.line(&format!("{t} = {r}.{PAYLOAD};"));
                        if break_on_fall {
                            self.line("break;");
                        }
                    }
                }
            }
            // A tail bare expression is the block's value.
            Stmt::Expr(e) => {
                let v = self.emit_value(e)?;
                match term {
                    ArmTerm::Return => self.emit_return(&v),
                    ArmTerm::Break => {
                        self.line(&format!("{v};"));
                        if break_on_fall {
                            self.line("break;");
                        }
                    }
                    ArmTerm::Assign => {
                        let t = self.assign_target.borrow().clone().unwrap_or_default();
                        let v = pin_empty_array(v, e);
                        self.line(&format!("{t} = {v};"));
                        if break_on_fall {
                            self.line("break;");
                        }
                    }
                }
            }
            // A tail that already exits the function or loop emits unchanged; no
            // break is reachable after it.
            Stmt::Return(_) | Stmt::Break(_) | Stmt::Continue(_) => self.emit_stmt(stmt)?,
            // Any other tail (let/mut/for/loop) yields no value; emit it and, in
            // a `switch` case, break afterward.
            //
            // The break does not depend on `term`, for the same reason the empty
            // block above breaks regardless of position: this tail produces no
            // value, so return position emits no `return` either, and without a
            // `break` the case runs on into whatever follows it — the next case,
            // or the generated `default: throw new Error("non-exhaustive
            // match")`. That threw at run time on a match that was exhaustive,
            // in code that compiled clean and passed `tsc --strict`. In return
            // position the arm instead breaks out of the switch and the function
            // falls off its end, yielding `void`, which is what an arm with no
            // value means.
            other => {
                self.emit_stmt(other)?;
                if break_on_fall {
                    self.line("break;");
                }
            }
        }
        Ok(())
    }

    /// Emit a match-arm body. `break_on_fall` adds a `break;` after a
    /// fall-through (statement-position) arm — needed inside a `switch` case,
    /// but not in the exclusive `if`/`else if` chain of an `is`-match.
    fn emit_arm_body(
        &mut self,
        body: &MatchArmBody,
        term: ArmTerm,
        break_on_fall: bool,
    ) -> Result<(), EmitError> {
        match body {
            // A nested `match` that is the whole arm body sits in tail position:
            // it inherits the arm's termination (Return stays Return so its arms
            // `return` the value; Break stays Break) and lowers as a statement
            // switch, not a value IIFE. This is what lets the inner arms use
            // block bodies or `return` (e.g. example 04's `Ok(cmd) => match
            // await run(cmd) { Ok(_) => return 0, Err(m) => { ...; return 1 } }`),
            // which the IIFE path rejects. A `match` used as a sub-expression (an
            // argument, an operand) is not an arm body and still routes through
            // `expr`'s value IIFE.
            MatchArmBody::Expr(Expr::Match { scrutinee, arms, .. }) => {
                self.emit_match_dispatch(scrutinee, arms, term)?;
                // Inside a `switch` case, break the OUTER switch after the nested
                // one: the nested arms only `break` themselves. When the nested
                // match diverges (every arm returns/throws) this break is
                // unreachable but valid.
                //
                // Not conditional on `term`. In return position an inner arm
                // that produces no value emits neither a `return` nor anything
                // else, so control arrives here and would otherwise fall into
                // the outer `default: throw new Error("non-exhaustive match")`.
                if break_on_fall {
                    self.line("break;");
                }
            }
            MatchArmBody::Expr(e) => {
                // `emit_value`, not `expr`: an arm body is a statement value
                // like a `let`/`return` value, so a `?` in it hoists to an
                // unwrap emitted just above the arm's value line, inside the
                // `case { ... }` block. `expr` would reject the `?` outright.
                let s = self.emit_value(e)?;
                match term {
                    ArmTerm::Return => self.emit_return(&s),
                    ArmTerm::Break => {
                        self.line(&format!("{s};"));
                        if break_on_fall {
                            self.line("break;");
                        }
                    }
                    ArmTerm::Assign => {
                        let t = self.assign_target.borrow().clone().unwrap_or_default();
                        let s = pin_empty_array(s, e);
                        self.line(&format!("{t} = {s};"));
                        if break_on_fall {
                            self.line("break;");
                        }
                    }
                }
            }
            // A block arm emits its statements into the case/branch as a value
            // block: in return position its final expression is the matched
            // value (implicit return); in statement position it runs for effect
            // and, inside a `switch`, breaks afterward. Block arms are rejected
            // in value position (the IIFE) by the caller, since a block `return`
            // there means function-return.
            MatchArmBody::Block(b) => self.emit_value_block_stmts(&b.stmts, term, break_on_fall)?,
        }
        Ok(())
    }

    // ----- expressions -----

    /// The emitted call suffix: optional `<T, ...>` type arguments followed by
    /// the `(arg, ...)` list. Shared by plain call emission and the await-spine
    /// walk so both render a call the same way.
    fn call_suffix(&self, type_args: &[TypeExpr], args: &[Expr]) -> Result<String, EmitError> {
        let targs = if type_args.is_empty() {
            String::new()
        } else {
            let mut ts = Vec::with_capacity(type_args.len());
            for t in type_args {
                ts.push(self.ty(t)?);
            }
            format!("<{}>", ts.join(", "))
        };
        let mut a = Vec::with_capacity(args.len());
        for arg in args {
            a.push(self.expr(arg)?);
        }
        Ok(format!("{targs}({})", a.join(", ")))
    }

    /// Record that the field check being built calls the descriptor of
    /// `target`, when a walk is collecting (see `delegations`).
    fn note_delegation(&self, target: Option<(String, String)>) {
        if let (Some(list), Some(target)) = (self.delegations.borrow_mut().as_mut(), target) {
            if !list.contains(&target) {
                list.push(target);
            }
        }
    }

    /// The `(module path, type name)` of the record a bare type name written
    /// in this module stands for: a declaration of this module, or the
    /// declaration a named import binds, under the name its own module gave
    /// it. `None` for any other name.
    fn descriptor_target(&self, name: &str) -> Option<(String, String)> {
        if self.module.items.iter().any(|d| matches!(d, Decl::Type(t) if t.name.as_ref() == name)) {
            return Some((self.ctx.module_path.to_string(), name.to_string()));
        }
        let &sym_id = self.resolved.symbols.by_name.get(name)?;
        let sym = self.resolved.symbols.table.get(sym_id)?;
        let SymbolKind::ImportNamed { path, original } = &sym.kind else {
            return None;
        };
        Some((glyph_resolver::path_key(path), original.to_string()))
    }

    /// The check for a field of type `ty`, with every record descriptor that
    /// check calls. The descriptors are the ones `field_check_in` itself wrote
    /// a call to, so the walk follows exactly what the emitted check trusts.
    /// A generic record it applies is judged by its own fields
    /// ([`Self::field_check_judged`]).
    fn field_check_delegations(&self, ty: &TypeExpr) -> (FieldCheck, Vec<(String, String)>) {
        let outer = self.delegations.replace(Some(Vec::new()));
        let check = self.field_check_judged(ty, "__x");
        let called = self.delegations.replace(outer).unwrap_or_default();
        (check, called)
    }

    /// The E0304 walk of the record this module declares under `name`.
    ///
    /// The claim `B.is` makes is the claim of the record `B` names (D46), so
    /// the fields walked are the fields of the declaration the chain ends at.
    /// Each field is either one no check exists for, which ends the walk, or
    /// one whose check calls other records' or generic records' descriptors,
    /// recorded as steps to follow. A tagged union's fields are its variants'
    /// payload fields, each walked like a record's ([`walked_fields`]): the
    /// union's `is` checks the tag and then each of them, so a payload field
    /// with no check makes `U.parse` as unverifiable as a record holding it
    /// (G348). A generic record, whose fields are judged where it is applied
    /// ([`Self::generic_record_unchecked_field`]), and a refined primitive
    /// have no fields to walk here, and answer an empty walk.
    fn descriptor_walk(&self, name: &str) -> Vec<WalkStep> {
        let mut steps = Vec::new();
        let Some(decl) = self.chain_end_decl(name) else {
            // A chain that leaves the module ends at a sibling's record, whose
            // own module records its walk (G296).
            if let Some(end) = self.imported_second_name(name) {
                steps.push(WalkStep::SecondNameFor { module: end.module, name: end.name });
            }
            return steps;
        };
        if !decl.generics.is_empty() {
            return steps;
        }
        for (variant, field, ty) in walked_fields(&decl.body) {
            // The generics the check applies are recorded as steps and
            // judged by their own walks when a use is judged, since another
            // module's walk may not be recorded yet while the tables are
            // built (G350).
            let (check, called, applied) = self.field_check_collected(ty, "__x");
            // `PresenceOnly` is not an error: an `unknown` field claims
            // nothing, so being there is the whole of what the descriptor said.
            if let FieldCheck::Unverifiable(cause) = check {
                steps.push(WalkStep::Unverifiable {
                    field: field.to_string(),
                    field_ty: type_label(ty),
                    cause,
                    variant: variant.map(str::to_string),
                });
                break;
            }
            for app in applied {
                steps.push(WalkStep::AppliesGeneric {
                    field: field.to_string(),
                    field_ty: type_label(ty),
                    variant: variant.map(str::to_string),
                    module: app.module,
                    name: app.name,
                    alias: app.alias,
                    key_args: app.key_args,
                });
            }
            for (module, name) in called {
                steps.push(WalkStep::Delegates {
                    field: field.to_string(),
                    module,
                    name,
                });
            }
        }
        steps
    }

    /// The walk of every record this module declares with a plain
    /// descriptor, keyed by `(module path, type name)`: this module's
    /// contribution to [`DescriptorWalks`]. A private record is included: an
    /// exported record's field may be typed by it, and the walk that
    /// delegates to it has to find its verdict. A second name for a record
    /// (`pub type B = A`, D46) is included, since `B.parse` is a use of the
    /// descriptor too.
    fn descriptor_walks_of_module(&self) -> Vec<((String, String), Vec<WalkStep>)> {
        self.module
            .items
            .iter()
            .filter_map(|d| match d {
                Decl::Type(td)
                    if td.generics.is_empty() && self.has_descriptor(td.name.as_ref()) =>
                {
                    Some((
                        (self.ctx.module_path.to_string(), td.name.to_string()),
                        self.descriptor_walk(td.name.as_ref()),
                    ))
                }
                _ => None,
            })
            .collect()
    }

    /// The first field of the record `name` declared in `module` that has no
    /// runtime check, as a dotted path through the records its check calls,
    /// with that field's type and why it has no check. Drives E0304.
    ///
    /// A record of this module is walked here; a record of another module is
    /// read from the walk its own module recorded ([`DescriptorWalks`]), since
    /// its field types are names in that module's scope. A delegation is
    /// followed into whichever module it names, so a record holding a record
    /// that holds an unverifiable field is refused across any number of
    /// module boundaries. `seen` stops a recursive type from spinning: its
    /// own fields are judged once.
    fn first_unverifiable_in(
        &self,
        module: &str,
        name: &str,
        seen: &mut IndexSet<(String, String)>,
    ) -> Option<Unchecked> {
        if !seen.insert((module.to_string(), name.to_string())) {
            return None;
        }
        let local;
        let steps: &[WalkStep] = if module == self.ctx.module_path {
            local = self.descriptor_walk(name);
            &local
        } else {
            self.ctx
                .descriptor_walks
                .walks
                .get(&(module.to_string(), name.to_string()))?
        };
        for step in steps {
            match step {
                WalkStep::Unverifiable { field, field_ty, cause, variant } => {
                    return Some(Unchecked {
                        path: field.clone(),
                        field_ty: field_ty.clone(),
                        cause: cause.clone(),
                        variant: variant.clone(),
                    });
                }
                WalkStep::Delegates { field, module, name } => {
                    if let Some(found) = self.first_unverifiable_in(module, name, seen) {
                        return Some(Unchecked { path: format!("{field}.{}", found.path), ..found });
                    }
                }
                WalkStep::SecondNameFor { module, name } => {
                    if let Some(found) = self.first_unverifiable_in(module, name, seen) {
                        return Some(found);
                    }
                }
                WalkStep::AppliesGeneric { field, field_ty, variant, module, name, alias, key_args } => {
                    if let Some(cause) = self.generic_walk_unchecked(module, name, alias.clone(), key_args) {
                        return Some(Unchecked {
                            path: field.clone(),
                            field_ty: field_ty.clone(),
                            cause,
                            variant: variant.clone(),
                        });
                    }
                }
            }
        }
        None
    }

    /// Refuse `T.parse`/`T.is`/`T.schema` when `T` cannot be validated
    /// (E0304). Returns the error to raise, or `None` when the use is fine or
    /// is not one of these. `T.schema` is the same claim as `T.parse`: the
    /// schema is built from the descriptor's `is` and `parse`, and
    /// `json.parse<T>` lowers to `json.parse_with(text, T.schema)` (G297).
    ///
    /// The receiver is the record however this module spells it: declared
    /// here (`Doc.parse`), bound by a named import (`import w { Doc }`), or
    /// reached through a namespace (`import w` then `w.Doc.parse`). Each
    /// resolves to the record's `(module, name)`, the verdict is that
    /// record's, and the error names it by the name its declaration gave it,
    /// so the three spellings are refused with one diagnostic. A record of
    /// this module keeps the name the call wrote, which for a second name
    /// (`B.parse` on `type B = A`) is `B`.
    fn unverifiable_descriptor_use(&self, callee: &Expr) -> Option<EmitError> {
        let Expr::Member { object, field, optional: false, span } = callee else {
            return None;
        };
        if !matches!(field.as_ref(), "parse" | "is" | "schema") {
            return None;
        }
        // Inside `fn h<Doc>` the value `Doc` is the type parameter, as the
        // checker reads it, whatever the module declares under that name
        // (G362).
        if let Expr::Ident { name, span: name_span } = object.as_ref() {
            if let Some(owner) = self.type_parameter_owner(*name_span) {
                return Some(EmitError::UnverifiableTypeParameter {
                    container: None,
                    param: name.to_string(),
                    owner,
                    span: *name_span,
                });
            }
        }
        let (module, name) = match object.as_ref() {
            Expr::Ident { name, .. } => {
                let target = self.descriptor_target(name.as_ref())?;
                if target.0 == self.ctx.module_path && !self.has_descriptor(name.as_ref()) {
                    return None;
                }
                target
            }
            Expr::Member { object: inner, field: type_name, optional: false, .. } => {
                let Expr::Ident { name: ns, .. } = inner.as_ref() else {
                    return None;
                };
                (self.namespace_module_path(ns.as_ref())?, type_name.to_string())
            }
            _ => return None,
        };
        let mut seen = IndexSet::new();
        let found = self.first_unverifiable_in(&module, &name, &mut seen)?;
        Some(EmitError::UnverifiableDescriptorUse {
            type_name: name,
            field: found.path,
            field_ty: found.field_ty,
            cause: found.cause,
            variant: found.variant,
            span: *span,
        })
    }

    /// Rewrite `parse<T>(text)` from `std/json`, with a written `T`, to the
    /// validating `parse_with(text, <schema for T>)`. A written `T` validates
    /// or is refused (E0304); it never casts. `parse<unknown>` claims nothing
    /// and stays the plain read (G297).
    ///
    /// Both spellings take the rewrite. The namespace form (`json.parse<T>`,
    /// or `j.parse<T>` under `import std/json as j`) calls `parse_with`
    /// through the same binding. The named form (`import std/json { parse }`
    /// then `parse<T>`) calls it through a hidden aliased import, since the
    /// author imported only `parse`. Before, the named form was never
    /// rewritten and cast every `T`, so the same call validated or not
    /// depending on how the import was spelled.
    ///
    /// Returns `None` (so the caller emits the call as written) for a call
    /// that is not `std/json`'s `parse` with one type argument and one
    /// argument, and for the `T` that claims nothing, which
    /// [`Self::json_parse_schema`] leaves as a plain read.
    fn try_json_parse_validating(
        &self,
        callee: &Expr,
        type_args: &[TypeExpr],
        args: &[Expr],
    ) -> Result<Option<String>, EmitError> {
        let ([type_arg], [arg]) = (type_args, args) else {
            return Ok(None);
        };
        let namespace = match callee {
            Expr::Member { object, field, optional: false, .. } if field.as_ref() == "parse" => {
                let Expr::Ident { name, .. } = object.as_ref() else {
                    return Ok(None);
                };
                if !self.is_json_namespace(name) {
                    return Ok(None);
                }
                Some(object)
            }
            Expr::Ident { name, span } if self.is_json_named_parse(name, *span) => None,
            _ => return Ok(None),
        };
        let Some(schema) = self.json_parse_schema(type_arg)? else {
            return Ok(None);
        };
        let arg_str = self.expr(arg)?;
        Ok(Some(match namespace {
            Some(object) => format!("{}.parse_with({arg_str}, {schema})", self.expr(object)?),
            None => {
                self.used_json_parse_with.set(true);
                format!("{JSON_PARSE_WITH}({arg_str}, {schema})")
            }
        }))
    }

    /// The `Schema<T>` `parse<T>` validates against, or `None` for a `T` it
    /// reads without a check.
    ///
    /// A record or union is checked by its own descriptor's schema (and an
    /// `Array` of one, or an alias of that `Array`, by `.array()` on it), so a
    /// failure reports the field's path. Any other `T` is checked by the
    /// predicate a record field of type `T` gets (`field_check`), made into a
    /// schema by the runtime's `schema(name, is)`: one definition of what a
    /// `T` is, whether it arrives as a field or as the whole document.
    ///
    /// The schema trusts every record descriptor its check calls, so it makes
    /// the claim each of their `parse` makes, and is refused (E0304) where
    /// one of theirs is.
    ///
    /// `None` for a `T` that claims nothing (`unknown`, `Nullable<unknown>`),
    /// where the plain read is the honest lowering. A `T` with no runtime
    /// check of its own (a type parameter, an `extern_ts` type, a package
    /// type, a container of one) is refused with E0304: lowering it to the
    /// casting `parse<T>`, as before 0.1.133, returned `Ok` on any document
    /// under a type argument that reads as the thing checked.
    fn json_parse_schema(&self, type_arg: &TypeExpr) -> Result<Option<String>, EmitError> {
        // A type parameter, or a type holding one, has no check, and is found
        // by scope before any name is looked up, so a module-level type of
        // the same name does not stand in for it (G362).
        if let Some((container, param, owner)) = self.type_parameter_in(type_arg, None) {
            return Err(EmitError::UnverifiableTypeParameter { container, param, owner, span: type_arg.span() });
        }
        let refuse = |module: &str, type_name: &str| {
            let mut seen = IndexSet::new();
            self.first_unverifiable_in(module, type_name, &mut seen).map(|found| {
                EmitError::UnverifiableDescriptorUse {
                    type_name: type_name.to_string(),
                    field: found.path,
                    field_ty: found.field_ty,
                    cause: found.cause,
                    variant: found.variant,
                    span: type_arg.span(),
                }
            })
        };
        if let Some(schema) = self.schema_expr_for(type_arg) {
            if let Some((module, type_name)) = self.schema_target(type_arg) {
                if let Some(err) = refuse(&module, &type_name) {
                    return Err(err);
                }
            }
            return Ok(Some(schema));
        }
        // The factory hands the check the document's depth (D50): 1 for the
        // document, one more per level an array schema adds.
        let throws = self.depth_throws.get();
        let (check, called) =
            self.at_depth(Depth::param(DEPTH_PARAM), || self.field_check_delegations(type_arg));
        self.depth_throws.set(throws);
        let check = match check {
            FieldCheck::Deep(check) => check,
            FieldCheck::PresenceOnly => return Ok(None),
            FieldCheck::Unverifiable(cause) => {
                return Err(EmitError::UnverifiableJsonParse {
                    type_name: type_label(type_arg),
                    cause,
                    span: type_arg.span(),
                })
            }
        };
        for (module, type_name) in called {
            if let Some(err) = refuse(&module, &type_name) {
                return Err(err);
            }
        }
        self.used_schema.set(true);
        let ts = self.ty(type_arg)?;
        let label = escape_double_quoted(&type_label(type_arg));
        Ok(Some(format!(
            "{SCHEMA_FACTORY}<{ts}>({label}, (__x: unknown, {DEPTH_PARAM}: number): __x is {ts} => {check})"
        )))
    }

    /// Whether the identifier `name` at `span` is `std/json`'s `parse` bound
    /// by a named import (`import std/json { parse }`). Read off the
    /// resolution of this use, so a local binding that shadows the import is
    /// not mistaken for it.
    /// Whether `e` names `std/json`'s `parse` itself, in either import
    /// spelling: `json.parse` (or `j.parse` under `import std/json as j`) or
    /// the named-import `parse`.
    fn is_json_parse_ref(&self, e: &Expr) -> bool {
        match e {
            Expr::Member { object, field, optional: false, .. } if field.as_ref() == "parse" => {
                matches!(object.as_ref(), Expr::Ident { name, .. } if self.is_json_namespace(name))
            }
            Expr::Ident { name, span } => self.is_json_named_parse(name, *span),
            _ => false,
        }
    }

    /// `std/json`'s `parse` as a callee, written as the author wrote it. The
    /// value-read rewrite in [`Self::expr_unmarked`] does not apply here: the
    /// call supplies its own type argument.
    fn json_parse_callee(&self, callee: &Expr) -> Result<String, EmitError> {
        let s = match callee {
            Expr::Member { object, .. } => format!("{}.parse", self.expr(object)?),
            Expr::Ident { name, .. } => name.to_string(),
            _ => return self.expr(callee),
        };
        Ok(self.wrap_mark(s, callee.span(), MappedKind::Expr))
    }

    /// The type argument a call of `std/json`'s `parse` takes when the author
    /// wrote none: `unknown`, which is what the checker gave the call.
    ///
    /// Left out, `tsc` infers `T` from where the result goes, so `let a:
    /// Result<User, Array<Issue>> = json.parse(body)` became a cast with no
    /// `as`: it passed `glyph check` and `tsc`, and crashed on the first field
    /// read at run time. Written out, `tsc` refuses every such site (record
    /// 89). A value read gets the same argument as an instantiation
    /// expression, `json.parse<unknown>`.
    fn json_parse_default_type_arg(&self, callee: &Expr, type_args: &[TypeExpr]) -> &'static str {
        if type_args.is_empty() && self.is_json_parse_ref(callee) {
            "<unknown>"
        } else {
            ""
        }
    }

    fn is_json_named_parse(&self, name: &str, span: Span) -> bool {
        if name != "parse" {
            return false;
        }
        let Some(ResolvedRef::Module(id)) = self.resolved.resolutions.get(span) else {
            return false;
        };
        let Some(sym) = self.resolved.symbols.table.get(id) else {
            return false;
        };
        let SymbolKind::ImportNamed { path, original } = &sym.kind else {
            return false;
        };
        original.as_ref() == "parse"
            && path.segments.iter().map(|s| s.as_ref()).eq(["std", "json"])
    }

    /// A descriptor's `Schema<T>` expression for `json.parse<T>`'s type
    /// argument, when one can be derived: a record/union type's descriptor
    /// `T.schema`, or `Array<T>` (and nested arrays) via the schema factory's
    /// `.array()` combinator. A local alias of such an `Array` (`type Rows =
    /// Array<Row>`) is the `Array` it names, and so is one imported from a
    /// sibling, by name or through a namespace ([`Self::imported_array_alias_schema`]).
    /// `None` for any other type, which [`Self::json_parse_schema`] checks by
    /// its field predicate instead.
    fn schema_expr_for(&self, ty: &TypeExpr) -> Option<String> {
        match ty {
            TypeExpr::Path { segments, .. } => match segments.as_slice() {
                [name] if self.has_descriptor(name.as_ref()) => Some(format!("{name}.schema")),
                [name] => self
                    .array_alias_body(name.as_ref())
                    .and_then(|body| self.schema_expr_for(&body))
                    .or_else(|| {
                        let module = self.import_module_path(name.as_ref())?;
                        Some(self.imported_array_alias_schema(&module, name.as_ref())?.0)
                    }),
                // `json.parse<w.Fine>`: the record through a namespace import
                // is the same record, so it validates the same way rather
                // than falling to the casting `parse<T>`.
                [ns, name] if self.has_namespaced_descriptor(ns.as_ref(), name.as_ref()) => {
                    Some(format!("{ns}.{name}.schema"))
                }
                [ns, name] => {
                    let module = self.namespace_module_path(ns.as_ref())?;
                    Some(self.imported_array_alias_schema(&module, name.as_ref())?.0)
                }
                _ => None,
            },
            TypeExpr::Generic { base, args, .. } => {
                let TypeExpr::Path { segments, .. } = base.as_ref() else {
                    return None;
                };
                if segments.last().map(|s| s.as_ref()) != Some("Array") {
                    return None;
                }
                let [elem] = args.as_slice() else {
                    return None;
                };
                Some(format!("{}.array()", self.schema_expr_for(elem)?))
            }
            _ => None,
        }
    }

    /// The body of the local alias `name` when it is an `Array<..>`, the one
    /// alias body `schema_expr_for` reads through. The body is this module's,
    /// so the element type in it is spelled in this module's scope.
    fn array_alias_body(&self, name: &str) -> Option<TypeExpr> {
        let body = self.alias_leaf(name)?;
        let is_array = matches!(&body, TypeExpr::Generic { .. })
            && self.type_shape(&body, Origin::Local) == TypeShape::Array;
        is_array.then_some(body)
    }

    /// The schema of the alias `name` the sibling `module` exports, when its
    /// body is an `Array` of that module's records (`pub type Rows =
    /// Array<User>`), with the record it validates against, for E0304. The
    /// importer's twin of [`Self::array_alias_body`]: the body is read in the
    /// sibling's scope and its record reached through the hidden namespace
    /// import, since the importer may not import `User` or may declare a
    /// `User` of its own. `None` for any other body, which
    /// [`Self::json_parse_schema`] checks by its field predicate, read in the
    /// same scope.
    fn imported_array_alias_schema(
        &self,
        module: &str,
        name: &str,
    ) -> Option<(String, (String, String))> {
        let (_, body) = self.resolve_imported_alias_leaf(module, name)?;
        if self.type_shape(&body, Origin::Sibling(module)) != TypeShape::Array {
            return None;
        }
        self.sibling_schema(module, &body, &mut vec![(module.to_string(), name.to_string())])
    }

    /// [`Self::imported_array_alias_schema`]'s walk over `ty`, a type written
    /// in the sibling `module`: one of its records, an `Array` of one, or an
    /// alias of either, followed into the project module the sibling imports
    /// it from, by name or through a namespace (G326). `seen` holds the
    /// `(module, name)` pairs being expanded, so a recursive alias or a
    /// circular import ends rather than spinning.
    fn sibling_schema(
        &self,
        module: &str,
        ty: &TypeExpr,
        seen: &mut Vec<(String, String)>,
    ) -> Option<(String, (String, String))> {
        match ty {
            TypeExpr::Path { segments, .. } => {
                let (home, name) = match segments.as_slice() {
                    [name] => (module.to_string(), name.to_string()),
                    [ns, name] => match self.sibling_import(module, ns.as_ref())? {
                        SiblingImport { module: home, original: None } => (home, name.to_string()),
                        _ => return None,
                    },
                    _ => return None,
                };
                let key = (home, name);
                if self.ctx.plain_descriptors.contains(&key) {
                    let schema = format!("{}.schema", self.sibling_ref(&key.0, &key.1));
                    return Some((schema, key));
                }
                if seen.contains(&key) {
                    return None;
                }
                seen.push(key.clone());
                let (home, name) = key;
                if let Some((_, body)) = self.resolve_imported_alias_leaf(&home, &name) {
                    return self.sibling_schema(&home, &body, seen);
                }
                match self.sibling_import(&home, &name)? {
                    SiblingImport { module: next, original: Some(original) } => {
                        let path = TypeExpr::Path {
                            segments: vec![Ident::from(original.as_str())],
                            span: ty.span(),
                        };
                        self.sibling_schema(&next, &path, seen)
                    }
                    _ => None,
                }
            }
            TypeExpr::Generic { args, .. }
                if self.type_shape(ty, Origin::Sibling(module)) == TypeShape::Array =>
            {
                let [elem] = args.as_slice() else {
                    return None;
                };
                let (schema, target) = self.sibling_schema(module, elem, seen)?;
                Some((format!("{schema}.array()"), target))
            }
            _ => None,
        }
    }

    /// The record whose descriptor `schema_expr_for` hands `json.parse_with`,
    /// as `(module path, type name)`, so E0304 can judge it. The same cases
    /// `schema_expr_for` derives a schema for: a name, a namespace-qualified
    /// name, and `Array` of either.
    fn schema_target(&self, ty: &TypeExpr) -> Option<(String, String)> {
        match ty {
            TypeExpr::Path { segments, .. } => match segments.as_slice() {
                [name] if !self.has_descriptor(name.as_ref()) => self
                    .array_alias_body(name.as_ref())
                    .and_then(|body| self.schema_target(&body))
                    .or_else(|| {
                        let module = self.import_module_path(name.as_ref())?;
                        Some(self.imported_array_alias_schema(&module, name.as_ref())?.1)
                    }),
                [name] => self.descriptor_target(name.as_ref()),
                [ns, name] => {
                    let module = self.namespace_module_path(ns.as_ref())?;
                    if self.has_namespaced_descriptor(ns.as_ref(), name.as_ref()) {
                        Some((module, name.to_string()))
                    } else {
                        Some(self.imported_array_alias_schema(&module, name.as_ref())?.1)
                    }
                }
                _ => None,
            },
            TypeExpr::Generic { base, args, .. } => {
                let TypeExpr::Path { segments, .. } = base.as_ref() else {
                    return None;
                };
                if segments.last().map(|s| s.as_ref()) != Some("Array") {
                    return None;
                }
                let [elem] = args.as_slice() else {
                    return None;
                };
                self.schema_target(elem)
            }
            _ => None,
        }
    }

    /// Rewrite `Paginated.parse<User>(v)` on a generic descriptor into
    /// `Paginated.parse<User>(v, <checker for User>)`, appending one synthesized
    /// checker per type argument (its `parse`/`is` need a runtime checker per type
    /// parameter). The receiver may be a bare name (`Box`, module-local or a named
    /// import) or a qualified namespace access (`bm.Box`, where `bm` is a
    /// namespace/aliased module import); both resolve their arity so neither drops
    /// the checker argument. Returns `None` for any non-matching call — a
    /// non-descriptor receiver, a wrong arity, or missing type arguments — where
    /// the call is emitted verbatim.
    fn try_generic_descriptor_parse(
        &self,
        callee: &Expr,
        type_args: &[TypeExpr],
        args: &[Expr],
    ) -> Result<Option<String>, EmitError> {
        let Expr::Member { object, field, optional: false, .. } = callee else {
            return Ok(None);
        };
        // `is` takes the same checkers as `parse` (G355): `Page.is<U>(v)`
        // passed Glyph's checker and was emitted with none, which `tsc`
        // refused (TS2554) and `run --no-tsc` answered with no check of `U`.
        if !matches!(field.as_ref(), "parse" | "is") {
            return Ok(None);
        }
        // Resolve the descriptor receiver and its arity. A bare `Box` resolves
        // local-first then through the import registry; a qualified `bm.Box`
        // resolves `bm` to its module path and looks that type up in the registry
        // directly (a namespace member is never a module-local declaration).
        let (receiver, arity, target) = match object.as_ref() {
            Expr::Ident { name, .. } => (
                name.to_string(),
                self.generic_descriptor_arity(name.as_ref()),
                self.generic_record_target(name.as_ref()),
            ),
            Expr::Member { object: inner, field: type_name, optional: false, .. } => {
                let Expr::Ident { name: ns, .. } = inner.as_ref() else {
                    return Ok(None);
                };
                let Some(module_path) = self.namespace_module_path(ns.as_ref()) else {
                    return Ok(None);
                };
                let arity = self.imported_generic_descriptor_arity(&module_path, type_name);
                (format!("{ns}.{type_name}"), arity, Some((module_path, type_name.to_string())))
            }
            _ => return Ok(None),
        };
        // The type arguments must be given explicitly and match the arity; the
        // checker for each is synthesized from it. Anything else is not a call we
        // can complete soundly, so leave it for `tsc` to judge.
        if arity == 0 || type_args.len() != arity {
            return Ok(None);
        }
        if let Some(err) =
            self.unverifiable_generic_application(&receiver, target, type_args, callee.span())
        {
            return Err(err);
        }
        let mut targ_strs = Vec::with_capacity(type_args.len());
        for ta in type_args {
            targ_strs.push(self.ty(ta)?);
        }
        let targs = format!("<{}>", targ_strs.join(", "));
        let mut call_args = Vec::with_capacity(args.len() + type_args.len());
        for arg in args {
            call_args.push(self.expr(arg)?);
        }
        for ta in type_args {
            call_args.push(self.checker_lambda(ta));
        }
        Ok(Some(format!("{receiver}.{field}{targs}({})", call_args.join(", "))))
    }

    /// The E0304 an application `receiver<type_args>` of the generic record
    /// `target` draws when its descriptor's check would test something for
    /// presence only, or `None` when every part of it is checked. One
    /// judgment for every use that runs that check: `Page.parse<U>(v)` and
    /// an `is Page<U>` pattern (G349).
    ///
    /// The descriptor checks the generic's own fields as well as the
    /// arguments, so a field it can only test for presence refuses the
    /// application, named the way `Doc.parse` names a record's field
    /// (G347), at `span`. Each argument's checker calls the descriptors of
    /// the records and unions it names, so an argument with no check, or one
    /// whose descriptor has a field with none, refuses it at the argument,
    /// in the words `U.parse` and `json.parse<Page<U>>` use.
    fn unverifiable_generic_application(
        &self,
        receiver: &str,
        target: Option<(String, String)>,
        type_args: &[TypeExpr],
        span: Span,
    ) -> Option<EmitError> {
        // A bare `is Box` names the generic with no arguments.
        let applied = || match type_args {
            [] => receiver.to_string(),
            _ => {
                let args: Vec<String> = type_args.iter().map(type_label).collect();
                format!("{receiver}<{}>", args.join(", "))
            }
        };
        // A type argument that is, or holds, a type parameter has no check,
        // whatever shares its name (G362).
        for ta in type_args {
            if let Some((container, param, owner)) = self.type_parameter_in(ta, None) {
                let container = container.or_else(|| Some(applied()));
                return Some(EmitError::UnverifiableTypeParameter { container, param, owner, span: ta.span() });
            }
        }
        if let Some(cause) = target
            .and_then(|(module, name)| {
                self.generic_record_unchecked_field(&module, &name, &self.key_args(type_args, Origin::Local))
            })
        {
            return Some(EmitError::UnverifiableGenericUse { type_name: applied(), cause, span });
        }
        for ta in type_args {
            let (check, called) = self.field_check_delegations(ta);
            if let FieldCheck::Unverifiable(cause) = check {
                return Some(EmitError::UnverifiableTypeArgument {
                    type_name: applied(),
                    arg: type_label(ta),
                    cause,
                    span: ta.span(),
                });
            }
            for (module, name) in called {
                if let Some(found) = self.first_unverifiable_in(&module, &name, &mut IndexSet::new()) {
                    return Some(EmitError::UnverifiableDescriptorUse {
                        type_name: name,
                        field: found.path,
                        field_ty: found.field_ty,
                        cause: found.cause,
                        variant: found.variant,
                        span: ta.span(),
                    });
                }
            }
        }
        None
    }

    /// The E0304 an `is T` pattern draws, or `None` when the check it runs
    /// is complete (G349). The pattern narrows the scrutinee to `T` on the
    /// strength of the same descriptor `T.is(v)` calls, so it is judged by
    /// the same walk and refused in the same words, at `span`: a record or
    /// tagged union, however this module names it (declared here, a second
    /// name, a named import, a namespace), by [`Self::first_unverifiable_in`];
    /// a generic record, applied or bare, by
    /// [`Self::unverifiable_generic_application`], as `Page.parse<U>(v)` is;
    /// and `Array<X>` and `Record<K, V>`, whose checks run the part type's on
    /// every element or value, by [`Self::unverifiable_is_container`].
    ///
    /// The cases follow [`Self::is_check`], so what is judged is what runs.
    /// A pattern that check has no lowering for answers here when the walk
    /// refuses its type, so the reason given is the field with no check
    /// rather than a missing lowering.
    fn unverifiable_is_pattern(&self, ty: &TypeExpr, span: Span) -> Option<EmitError> {
        // A type parameter has no check, whatever else shares its name, and
        // is found by scope before any name is looked up (G362).
        if let Some((container, param, owner)) = self.type_parameter_in(ty, None) {
            return Some(EmitError::UnverifiableTypeParameter { container, param, owner, span });
        }
        match ty {
            TypeExpr::Path { segments, .. } => {
                let (module, name) = match segments.as_slice() {
                    [name] => {
                        if self.generic_descriptor_arity(name.as_ref()) > 0 {
                            let target = self.generic_record_target(name.as_ref());
                            return self.unverifiable_generic_application(name.as_ref(), target, &[], span);
                        }
                        let target = self.descriptor_target(name.as_ref())?;
                        if target.0 == self.ctx.module_path && !self.has_descriptor(name.as_ref()) {
                            return None;
                        }
                        target
                    }
                    [ns, name] => {
                        let module = self.namespace_module_path(ns.as_ref())?;
                        if self.imported_generic_descriptor_arity(&module, name.as_ref()) > 0 {
                            let target = Some((module, name.to_string()));
                            return self.unverifiable_generic_application(&format!("{ns}.{name}"), target, &[], span);
                        }
                        (module, name.to_string())
                    }
                    _ => return None,
                };
                let found = self.first_unverifiable_in(&module, &name, &mut IndexSet::new())?;
                Some(EmitError::UnverifiableDescriptorUse {
                    type_name: name,
                    field: found.path,
                    field_ty: found.field_ty,
                    cause: found.cause,
                    variant: found.variant,
                    span,
                })
            }
            TypeExpr::Generic { base, args, .. } => {
                let TypeExpr::Path { segments, .. } = base.as_ref() else {
                    return None;
                };
                let (receiver, target) = match segments.as_slice() {
                    [name] if self.generic_descriptor_arity(name.as_ref()) > 0 => {
                        (name.to_string(), self.generic_record_target(name.as_ref()))
                    }
                    [ns, name] => {
                        let module = self.namespace_module_path(ns.as_ref())?;
                        if self.imported_generic_descriptor_arity(&module, name.as_ref()) == 0 {
                            return None;
                        }
                        (format!("{ns}.{name}"), Some((module, name.to_string())))
                    }
                    // `Array<X>` and `Record<K, V>` check each part with its
                    // type's check (G357).
                    _ => return self.unverifiable_is_container(ty, span),
                };
                self.unverifiable_generic_application(&receiver, target, args, span)
            }
            _ => None,
        }
    }

    /// The first type parameter of the enclosing `fn` or `component` that
    /// `ty` names, at any depth, as the innermost generic application holding
    /// it (`None` when `ty` is the parameter), its name and the callable's
    /// name. The resolver binds a callable's type parameters in its scope,
    /// so a path that resolves to one is the parameter even where the module
    /// declares a type of the same name, and a lambda inside the callable
    /// sees them too (G362). A function type's parameter and return types
    /// are not walked: no check looks inside a function.
    fn type_parameter_in(&self, ty: &TypeExpr, container: Option<&TypeExpr>) -> Option<(Option<String>, String, String)> {
        match ty {
            TypeExpr::Path { segments, span } => {
                let [name] = segments.as_slice() else {
                    return None;
                };
                let owner = self.type_parameter_owner(*span)?;
                Some((container.map(type_label), name.to_string(), owner))
            }
            TypeExpr::Generic { base, args, .. } => self
                .type_parameter_in(base, container)
                .or_else(|| args.iter().find_map(|a| self.type_parameter_in(a, Some(ty)))),
            TypeExpr::Record { fields, .. } => {
                fields.iter().find_map(|f| self.type_parameter_in(&f.ty, container))
            }
            TypeExpr::Union { variants, .. } => variants
                .iter()
                .filter_map(|v| v.payload.as_ref())
                .find_map(|p| self.type_parameter_in(p, container)),
            _ => None,
        }
    }

    /// The name of the `fn` or `component` whose type parameter the type path
    /// at `span` resolves to, or `None` for any other name. The resolver
    /// records a type parameter as a local bound at its declaration, so the
    /// binding's start is matched against each callable's own.
    fn type_parameter_owner(&self, span: Span) -> Option<String> {
        let Some(ResolvedRef::Local(start)) = self.resolved.resolutions.get(span) else {
            return None;
        };
        self.module.items.iter().find_map(|d| {
            let (name, generics) = match d {
                Decl::Fn(f) => (&f.name, &f.generics),
                Decl::Component(c) => (&c.name, &c.generics),
                _ => return None,
            };
            generics.iter().any(|g| g.span.start == start).then(|| name.to_string())
        })
    }

    /// The E0304 an `is Array<X>` or `is Record<K, V>` pattern draws, or
    /// `None` when every part's check is complete (G357). The parts are the
    /// ones [`Self::is_container_check`] checks: a part of type `unknown`
    /// needs no check, a nested container is judged the same way, and any
    /// other part first as an `is` pattern of its own (so a record with an
    /// unchecked field is refused in the words `Doc.is(v)` gets), then by the
    /// walk `json.parse<X>` makes of it: the check a record field of its type
    /// gets, and every descriptor that check calls. A part with no check is
    /// refused naming the innermost container and the part.
    fn unverifiable_is_container(&self, ty: &TypeExpr, span: Span) -> Option<EmitError> {
        let TypeExpr::Generic { args, .. } = ty else {
            return None;
        };
        let part = match (self.type_shape(ty, Origin::Local), args.as_slice()) {
            (TypeShape::Array, [elem]) => elem,
            (TypeShape::Record, [key, value]) => {
                // Every key is checked against `K` (G367), so a key type
                // with no check is refused as a value type with none is.
                if let Err(cause) = self.record_key_check(ty, key, "__x", Origin::Local) {
                    return Some(EmitError::UnverifiablePatternPart {
                        type_name: type_label(ty),
                        arg: type_label(key),
                        cause,
                        span,
                    });
                }
                value
            }
            _ => return None,
        };
        match self.type_shape(part, Origin::Local) {
            TypeShape::UnknownTop => return None,
            TypeShape::Array | TypeShape::Record => return self.unverifiable_is_container(part, span),
            _ => {}
        }
        if let Some(err) = self.unverifiable_is_pattern(part, span) {
            return Some(err);
        }
        // A namespaced generic has no lowering (G356); the judgment above is
        // all it gets, and the lowering's E0300 follows.
        if is_namespaced_generic(part) {
            return None;
        }
        let (check, called) = self.field_check_delegations(part);
        if let FieldCheck::Unverifiable(cause) = check {
            return Some(EmitError::UnverifiablePatternPart {
                type_name: type_label(ty),
                arg: type_label(part),
                cause,
                span,
            });
        }
        called.into_iter().find_map(|(module, name)| {
            let found = self.first_unverifiable_in(&module, &name, &mut IndexSet::new())?;
            Some(EmitError::UnverifiableDescriptorUse {
                type_name: name,
                field: found.path,
                field_ty: found.field_ty,
                cause: found.cause,
                variant: found.variant,
                span,
            })
        })
    }

    /// The imported module path for a namespace/aliased import binding
    /// (`import boxmod` -> `boxmod` under `boxmod`, `import a/b as bm` -> `a/b`
    /// under `bm`), or `None` when `binding` is not such an import. Used to
    /// resolve a qualified descriptor receiver (`bm.Box`) to its declaring module
    /// so its arity can be looked up in the project registry.
    fn namespace_module_path(&self, binding: &str) -> Option<String> {
        self.module.items.iter().find_map(|d| {
            let Decl::Import(im) = d else { return None };
            let matches = match &im.kind {
                ImportKind::Namespace => {
                    im.path.segments.last().map(|s| s.as_ref()) == Some(binding)
                }
                ImportKind::Aliased(alias) => alias.as_ref() == binding,
                // A default binding is a value, not a namespace: `app.Box` is a
                // member read on it, never a module-qualified type.
                ImportKind::Named(_) | ImportKind::Default(_) => false,
            };
            if !matches {
                return None;
            }
            Some(glyph_resolver::path_key(&im.path))
        })
    }

    /// The number of type parameters of the generic record descriptor `name`
    /// declared in the sibling module `module`, or `0` when `name` is not one
    /// there. The rule, that a generic record emits a descriptor whose `parse`
    /// takes one checker per type parameter, is the emitter's, and it is the
    /// same rule `generic_descriptor_arity` applies to a local declaration;
    /// the facts it is applied to, the declaration's parameters and the shape
    /// of its body, are read through the checker's `imported_type_decl`.
    fn imported_generic_descriptor_arity(&self, module: &str, name: &str) -> usize {
        self.imported_type_decl(module, name)
            .filter(|d| !d.generics.is_empty() && matches!(d.body, Ty::Record { .. }))
            .map_or(0, |d| d.generics.len())
    }

    /// The number of type parameters of a generic record descriptor `name`, or
    /// `0` when `name` is not one. Resolves a module-local descriptor first; on a
    /// miss, resolves `name` through its `ImportNamed` symbol and reads the
    /// declaring module's declaration, so an *imported* generic descriptor's
    /// `Imported.parse<T>(v)` call threads its checker argument.
    fn generic_descriptor_arity(&self, name: &str) -> usize {
        if let Some(n) = self.module.items.iter().find_map(|d| match d {
            Decl::Type(t)
                if t.name.as_ref() == name
                    && !t.generics.is_empty()
                    && matches!(&t.body, TypeExpr::Record { .. }) =>
            {
                Some(t.generics.len())
            }
            _ => None,
        }) {
            return n;
        }
        // Imported generic descriptor: resolve via its own module's `ImportNamed`
        // symbol and read the declaring module's declaration. A same-module type
        // name shadows an import in `by_name`, so this only fires for a genuinely
        // imported one.
        let Some(&sym_id) = self.resolved.symbols.by_name.get(name) else {
            return 0;
        };
        let Some(sym) = self.resolved.symbols.table.get(sym_id) else {
            return 0;
        };
        let SymbolKind::ImportNamed { path, original } = &sym.kind else {
            return 0;
        };
        self.imported_generic_descriptor_arity(&glyph_resolver::path_key(path), original)
    }

    /// The local binding names of every namespace/aliased import
    /// (`import std/http` -> `http`, `import x as h` -> `h`). Used to tell a
    /// namespaced function call (`http.get(...)`) from a value method call
    /// (`cursor.to_array(...)`) when placing an `await`.
    fn namespace_bindings(&self) -> Vec<&str> {
        glyph_typechecker::pending::namespace_bindings(self.module)
    }

    /// Whether `name` is the local binding of a `std/json` namespace import
    /// (`import std/json` -> `json`, or `import std/json as j` -> `j`), so a
    /// `<name>.parse<T>` call is the stdlib JSON parse and not a user method.
    /// Whether `e` names the export `name` of the stdlib module `module`,
    /// through a namespace import (`nullable.none`, under `import
    /// std/nullable` or an alias of it) or a named one (`none`, under `import
    /// std/nullable { none }`).
    fn is_std_export_ref(&self, e: &Expr, module: &str, name: &str) -> bool {
        match e {
            Expr::Member { object, field, optional: false, .. } if field.as_ref() == name => {
                matches!(object.as_ref(), Expr::Ident { name: ns, .. }
                    if self.namespace_module_path(ns.as_ref()).as_deref() == Some(module))
            }
            Expr::Ident { span, .. } => self.is_std_named_import(*span, module, name),
            _ => false,
        }
    }

    /// Whether the name at `span` is the stdlib export `module`'s `name`,
    /// brought in by a named import (under any local name).
    fn is_std_named_import(&self, span: Span, module: &str, name: &str) -> bool {
        let Some(ResolvedRef::Module(id)) = self.resolved.resolutions.get(span) else {
            return false;
        };
        let Some(sym) = self.resolved.symbols.table.get(id) else {
            return false;
        };
        let SymbolKind::ImportNamed { path, original } = &sym.kind else {
            return false;
        };
        original.as_ref() == name && glyph_resolver::path_key(path) == module
    }

    /// Whether `base` is `std/dom`'s `HtmlElement` (G600, D85), by namespace
    /// or by name.
    fn is_html_element_base(&self, base: &TypeExpr) -> bool {
        let TypeExpr::Path { segments, span } = base else {
            return false;
        };
        match segments.as_slice() {
            [ns, name] => {
                name.as_ref() == "HtmlElement"
                    && self.namespace_module_path(ns.as_ref()).as_deref() == Some("std/dom")
            }
            [_] => self.is_std_named_import(*span, "std/dom", "HtmlElement"),
            _ => false,
        }
    }

    fn is_json_namespace(&self, name: &str) -> bool {
        self.module.items.iter().any(|d| {
            let Decl::Import(im) = d else { return false };
            let path: Vec<&str> = im.path.segments.iter().map(|s| s.as_ref()).collect();
            if path != ["std", "json"] {
                return false;
            }
            match &im.kind {
                ImportKind::Namespace => {
                    im.path.segments.last().map(|s| s.as_ref()) == Some(name)
                }
                ImportKind::Aliased(alias) => alias.as_ref() == name,
                ImportKind::Named(_) | ImportKind::Default(_) => false,
            }
        })
    }

    /// Emit the operand of an `await`, inserting the `await` at the async call
    /// that heads the receiver spine rather than around the whole chain. Returns
    /// the emitted string and whether an `await` was inserted.
    ///
    /// Glyph async is colorless (a call's type is its awaited type), so
    /// `await load(p).map_err(f)` parses with `await` wrapping the chain, but
    /// the async call is `load(p)`; the chained `.map_err` runs on the awaited
    /// `Result`. Walking the receiver spine (a call's callee, a member/index's
    /// object) to the innermost call and awaiting it there yields
    /// `(await load(p)).map_err(f)`. A spine with no call (e.g. `await x`) is
    /// reported as not-awaited so the caller wraps it directly.
    fn emit_await_spine(&self, e: &Expr) -> Result<(String, bool), EmitError> {
        match e {
            Expr::Call {
                callee,
                type_args,
                args,
                ..
            } => {
                let (callee_str, awaited) = if self.is_json_parse_ref(callee) {
                    (self.json_parse_callee(callee)?, false)
                } else {
                    self.emit_await_spine(callee)?
                };
                let call = format!(
                    "{callee_str}{}{}",
                    self.json_parse_default_type_arg(callee, type_args),
                    self.call_suffix(type_args, args)?
                );
                // If a deeper call already took the `await`, leave it; otherwise
                // this call is the spine head — await it.
                if awaited {
                    Ok((call, true))
                } else {
                    Ok((format!("(await {call})"), true))
                }
            }
            Expr::Member {
                object,
                field,
                optional,
                ..
            } => {
                let (obj, awaited) = self.emit_await_spine(object)?;
                let dot = if *optional { "?." } else { "." };
                Ok((format!("{obj}{dot}{field}"), awaited))
            }
            Expr::Index { object, index, .. } => {
                let (obj, awaited) = self.emit_await_spine(object)?;
                Ok((self.index_read(object, obj, index)?, awaited))
            }
            // Spine bottom (an identifier, a literal, a parenthesized
            // expression): no call here, so no `await` is inserted.
            _ => Ok((self.expr(e)?, false)),
        }
    }

    /// Render an expression, marked for the source map as coming from its
    /// own span (G285). Every sub-expression goes through here too, so a
    /// `tsc` error inside one argument lands on that argument.
    fn expr(&self, e: &Expr) -> Result<String, EmitError> {
        let s = self.expr_unmarked(e)?;
        Ok(self.wrap_mark(s, e.span(), MappedKind::Expr))
    }

    fn expr_unmarked(&self, e: &Expr) -> Result<String, EmitError> {
        Ok(match e {
            Expr::Number { raw, .. } => raw.clone(),
            Expr::String { value, .. } => escape_double_quoted(value),
            Expr::TemplateString { parts, .. } => self.template(parts)?,
            Expr::Bool { value, .. } => value.to_string(),
            Expr::Void { .. } => "undefined".to_string(),
            Expr::Ident { name, span } if self.is_json_named_parse(name, *span) => {
                format!("{name}<unknown>")
            }
            Expr::Ident { name, .. } => name.to_string(),
            Expr::Binary {
                op, left, right, ..
            } => {
                // `==` and `!=` are value equality (D42). `===` delivers that
                // for primitives and nothing else: on a record, a tagged union
                // or an array it compares references, so `Some("a") ==
                // Some("a")` was false with no diagnostic, while the identical
                // expression written as an `@example` compared structurally and
                // passed. A test that reports success on code that does not
                // work is the worst outcome the example gate can produce.
                //
                // `===` is still emitted whenever both sides are known
                // primitives, which is most comparisons, so the common case is
                // byte-identical to what it always was.
                //
                // An operand that names an unannotated `const` keeps the
                // helper even when the checker has typed it (G433, record
                // 163). `tsc` gives that `const` a literal type (`5`, `"read"`)
                // Glyph's checker does not have, so `N === 6` would be TS2367
                // on a comparison Glyph accepts, and full `check` would refuse
                // a program the agent gate passes. Since G438 the checker
                // judges a `const` holding one string literal by its literal
                // type, so `===` would be safe for it; the helper stays for
                // every such operand, numeric ones included, and the emit
                // is what it was before they were typed.
                if matches!(op, BinOp::Eq | BinOp::NotEq)
                    && (!(self.is_primitive_operand(left) && self.is_primitive_operand(right))
                        || self.names_unannotated_const(left)
                        || self.names_unannotated_const(right))
                {
                    let l = self.expr(left)?;
                    let r = self.expr(right)?;
                    let bang = if matches!(op, BinOp::NotEq) { "!" } else { "" };
                    format!("({bang}__glyph_eq({l}, {r}))")
                } else if matches!(op, BinOp::Eq | BinOp::NotEq) {
                    format!(
                        "({} {} {})",
                        self.compared_operand(left)?,
                        bin_op(*op),
                        self.compared_operand(right)?
                    )
                } else {
                    // A lambda operand lowers to an arrow function, which TS
                    // does not accept bare as an operand: `(f ?? (x) => {...})`
                    // is TS1005. It is parenthesized; every other operand is
                    // emitted as before (G798).
                    let l = self.expr(left)?;
                    let r = self.expr(right)?;
                    format!(
                        "({} {} {})",
                        arrow_operand(left, l),
                        bin_op(*op),
                        arrow_operand(right, r)
                    )
                }
            }
            Expr::Unary { op, operand, .. } => {
                let op = match op {
                    UnaryOp::Not => "!",
                    UnaryOp::Neg => "-",
                    UnaryOp::BitNot => "~",
                };
                format!("({op}{})", self.expr(operand)?)
            }
            Expr::Postfix { op, operand, span } => match op {
                // `?` lowers to a hoisted unwrap: a `const` binding plus an
                // early `return` emitted BEFORE the statement it appears in.
                // `emit_value` does that hoisting, so every `?` a statement can
                // reach is already rewritten by the time it gets here. Landing
                // here means the `?` sits in a position rendered as a bare
                // expression, with no statement slot to hoist into (a `match`
                // scrutinee, for instance). Positional, not unimplemented.
                PostfixOp::Try => {
                    let _ = operand;
                    return Err(EmitError::TryInUnhoistablePosition { span: *span });
                }
            },
            Expr::Call {
                callee,
                type_args,
                args,
                ..
            } => {
                if let Some(err) = self.unverifiable_descriptor_use(callee) {
                    return Err(err);
                }
                if let Some(rewritten) = self.try_json_parse_validating(callee, type_args, args)? {
                    rewritten
                } else if let Some(rewritten) =
                    self.try_generic_descriptor_parse(callee, type_args, args)?
                {
                    rewritten
                } else if self.is_json_parse_ref(callee) {
                    format!(
                        "{}{}{}",
                        self.json_parse_callee(callee)?,
                        self.json_parse_default_type_arg(callee, type_args),
                        self.call_suffix(type_args, args)?
                    )
                } else if args.is_empty() && self.is_std_export_ref(callee, "std/nullable", "none") {
                    // `nullable.none()` is TypeScript's `null` (G599, D85), so
                    // an element ref reads `useRef<HTMLInputElement | null>(null)`
                    // as React's own examples write it. A written type argument
                    // stays on the value: `(null as T | null)`.
                    match type_args.as_slice() {
                        [t] => format!("(null as {} | null)", self.ty(t)?),
                        _ => "null".to_string(),
                    }
                } else if let Some(helper) = self.string_code_point_method(callee, type_args, args) {
                    // `s.charAt(i)` and `s.slice(a, b)` on a string read by
                    // code point, as `s[i]` and `string.slice` do (G428).
                    let Expr::Member { object, .. } = callee.as_ref() else { unreachable!() };
                    let suffix = self.call_suffix(type_args, args)?;
                    format!("{helper}({}, {}", self.expr(object)?, &suffix[1..])
                } else {
                    // A lambda called where it is written is parenthesized:
                    // `() => {...}()` is not a call in TypeScript (TS1005),
                    // and `(() => {...})()` is (G343).
                    let target = self.expr(callee)?;
                    let target = match callee.as_ref() {
                        Expr::Lambda { .. } => format!("({target})"),
                        _ => target,
                    };
                    format!("{target}{}", self.call_suffix(type_args, args)?)
                }
            }
            // Interop constructor (D37): emits verbatim as a TS `new`. `tsc`
            // checks it against the imported constructor's signature.
            Expr::New {
                callee,
                type_args,
                args,
                ..
            } => {
                format!(
                    "new {}{}",
                    self.expr(callee)?,
                    self.call_suffix(type_args, args)?
                )
            }
            Expr::Member {
                object,
                field,
                optional,
                ..
            } => {
                // `T.schema` handed on as a value (`json.parse_with(text,
                // T.schema)`) is a use of the descriptor like `T.parse`.
                if field.as_ref() == "schema" {
                    if let Some(err) = self.unverifiable_descriptor_use(e) {
                        return Err(err);
                    }
                }
                if self.is_json_parse_ref(e) {
                    return Ok(format!("{}.parse<unknown>", self.expr(object)?));
                }
                let dot = if *optional { "?." } else { "." };
                format!("{}{dot}{field}", self.expr(object)?)
            }
            // A read goes through the bounds check (G30); an assignment target
            // does not, and is emitted by `lvalue` below.
            Expr::Index { object, index, .. } => {
                let obj = self.expr(object)?;
                if self.is_string_unit_read(object, index) {
                    // A string is read by code point (G428): the whole
                    // character where one starts, and a throw on the second
                    // half of a pair.
                    let key = self.wrap_mark(self.expr(index)?, index.span(), MappedKind::Expr);
                    format!("__glyph_str_index({obj}, {key})")
                } else {
                    self.index_read(object, obj, index)?
                }
            }
            // Glyph async is colorless: a call's declared type is its awaited
            // type and `await` may syntactically wrap a whole method chain
            // (`await load(p).map_err(f)`). The emitted async function returns a
            // `Promise`, so the `await` must apply to the async call at the head
            // of the receiver spine, not the chain as a whole — otherwise the
            // chained method is called on a `Promise`. See `emit_await_spine`.
            Expr::Await { expr, .. } => {
                // A fluent chain (`cursor.find({}).to_array()`) awaits the whole
                // chain (JS semantics); the Result idiom (`load(p).map_err(f)`)
                // awaits the innermost call. See `await_wraps_whole_chain`.
                if await_wraps_whole_chain(expr, &self.namespace_bindings()) {
                    format!("(await {})", self.expr(expr)?)
                } else {
                    let (chain, awaited) = self.emit_await_spine(expr)?;
                    if awaited {
                        chain
                    } else {
                        format!("(await {chain})")
                    }
                }
            }
            Expr::Array { elements, .. } => {
                let mut els = Vec::with_capacity(elements.len());
                for el in elements {
                    els.push(match el {
                        ArrayElem::Expr(e) => self.expr(e)?,
                        ArrayElem::Spread(e) => format!("...{}", self.expr(e)?),
                    });
                }
                format!("[{}]", els.join(", "))
            }
            Expr::Object { fields, .. } => {
                let mut fs = Vec::with_capacity(fields.len());
                for f in fields {
                    fs.push(match f {
                        ObjectField::KeyValue { key, value, .. } => {
                            format!("{}: {}", glyph_ast::render_object_key(key), self.expr(value)?)
                        }
                        ObjectField::Spread { value, .. } => format!("...{}", self.expr(value)?),
                    });
                }
                if fs.is_empty() {
                    "{}".to_string()
                } else {
                    format!("{{ {} }}", fs.join(", "))
                }
            }
            Expr::Lambda {
                params,
                return_ty,
                body,
                is_async,
                ..
            } => {
                let params = self.lambda_params(params)?;
                let prefix = if *is_async { "async " } else { "" };
                // An async arrow returns a Promise, so an annotated return type
                // wraps in `Promise<T>` exactly like an async `fn` declaration.
                let ret = match return_ty {
                    Some(te) if *is_async => format!(": {}<{}>", self.g("Promise"), self.ty(te)?),
                    Some(te) => format!(": {}", self.ty(te)?),
                    None => String::new(),
                };
                // Like a function, a lambda yields its tail expression (Glyph
                // block value). A `void`-annotated lambda runs its tail for
                // effect; any other (including an unannotated lambda) returns
                // it. Returning a `void` value stays valid TS, so defaulting an
                // unannotated lambda to "returns a value" is safe.
                let rv = match return_ty {
                    Some(te) => !is_void_type(te),
                    None => true,
                };
                // A lambda has no generic parameters of its own, so its returns
                // never need the enclosing function's generic return cast.
                let mut sub = self.sub(self.indent);
                sub.emit_fn_block(body, rv, None)?;
                format!("{prefix}({params}){ret} => {}", sub.out)
            }
            // A `match` genuinely nested inside a larger expression (an argument,
            // an operand) wraps the statement lowering in an immediately-invoked
            // arrow. Each arm `return`s from the arrow, so the IIFE evaluates to
            // the matched value. (A `match` that is the whole value of a `let`,
            // `mut`, `return`, or arm body does NOT come through here: those
            // lower to a flat `switch` statement.)
            Expr::Match { scrutinee, arms, .. } => {
                // A block arm's `return` means function-return; inside the IIFE
                // arrow it would return from the arrow instead, so value-position
                // block arms are rejected.
                if let Some(b) = arms.iter().find_map(|a| match &a.body {
                    MatchArmBody::Block(b) => Some(b),
                    _ => None,
                }) {
                    return Err(EmitError::Unsupported {
                        construct: "a block body in an arm of a match nested inside a larger expression",
                        span: b.span,
                    });
                }
                // Same reason, for `?`: the hoisted unwrap ends in `return
                // Err(...)`, which inside the arrow returns from the arrow
                // instead of the enclosing function. Rejecting it here keeps
                // that from becoming a silent miscompile.
                if let Some(span) = arm_try_span(arms) {
                    return Err(EmitError::TryInNestedExpressionMatch { span });
                }
                let mut sub = self.sub(self.indent + 1);
                sub.emit_match_dispatch(scrutinee, arms, ArmTerm::Return)?;
                let pad = "  ".repeat(self.indent);
                // An `await` in an arm cannot run inside a synchronous arrow
                // (TS1308), so the wrapper becomes an awaited async arrow. It is
                // parenthesized as a whole so a following `.field` or `(...)`
                // binds to the match's value, not to `await`'s operand.
                if arms.iter().any(|a| match &a.body {
                    MatchArmBody::Expr(e) => contains_await(e),
                    MatchArmBody::Block(_) => false,
                }) {
                    format!("(await (async () => {{\n{}{pad}}})())", sub.out)
                } else {
                    format!("(() => {{\n{}{pad}}})()", sub.out)
                }
            }
            Expr::Jsx(j) => self.emit_jsx(j)?,
            // The escape hatch emits its raw TypeScript verbatim, parenthesized
            // so it composes safely in any expression position; `tsc` checks it.
            Expr::Extern { raw, .. } => format!("({})", escape_marker_plane(raw)),
        })
    }

    fn template(&self, parts: &[TemplatePart]) -> Result<String, EmitError> {
        let mut out = String::from("`");
        for part in parts {
            match part {
                TemplatePart::Text { content, .. } => out.push_str(&escape_template_text(content)),
                TemplatePart::Expr { value, .. } => {
                    out.push_str("${");
                    out.push_str(&self.expr(value)?);
                    out.push('}');
                }
            }
        }
        out.push('`');
        Ok(out)
    }

    // ----- JSX (D6) + components (D19) -----

    /// Emit a `component` declaration (D19) as a React function component. The
    /// body returns JSX, so it emits with implicit tail returns like a non-void
    /// function.
    fn emit_component(&mut self, c: &ComponentDecl) -> Result<(), EmitError> {
        let generics = self.generics(&c.generics)?;
        let params = self.params(&c.params)?;
        // A component written without a return type returns the prelude
        // `Component` (D19), so it is emitted with the type `-> Component`
        // would write and `tsc` holds the body to what React can render.
        let ret = match &c.return_ty {
            Some(te) => format!(": {}", self.ty(te)?),
            None => format!(": {}", self.react_node()),
        };
        self.pad();
        self.out
            .push_str(&format!("{}function {}{generics}({params}){ret} ", self.emit_export, c.name));
        let cast = self.fn_return_cast(&c.return_ty)?;
        self.emit_fn_block(&c.body, true, cast)?;
        self.out.push('\n');
        Ok(())
    }

    /// Lower a JSX element (D6). Intrinsic (`<div>`) and component (`<Foo>`)
    /// elements become `__glyph_el` / `__glyph_els` calls (D86); the `<if>`/`<for>`/`<match>`
    /// directives lower to a ternary / `.map` / a switch-returning IIFE.
    /// `<else>` and `<case>` are only meaningful inside their directive and are
    /// consumed there.
    fn emit_jsx(&self, j: &JsxElement) -> Result<String, EmitError> {
        match j.kind() {
            JsxKind::Match => self.emit_jsx_match(j),
            JsxKind::For => self.emit_jsx_for(j),
            // A standalone `<if>` (not paired with a sibling `<else>`, which is
            // handled in `jsx_children`) has an empty alternative.
            JsxKind::If => {
                let cond = self.jsx_attr_expr(j, "cond")?;
                let then = self.jsx_branch_node(&j.children)?;
                Ok(format!("({cond} ? {then} : null)"))
            }
            JsxKind::Else => Err(EmitError::MisplacedElse { span: j.span }),
            JsxKind::Case => Err(EmitError::Unsupported {
                construct: "a `<case>` outside a `<match>`",
                span: j.span,
            }),
            JsxKind::Intrinsic | JsxKind::Component | JsxKind::Fragment => {
                self.emit_jsx_element(j, None)
            }
        }
    }

    /// Emit an intrinsic or component element the way TypeScript's `react-jsx`
    /// transform does (D86): `__glyph_el(tag, props, key)`. An intrinsic's tag
    /// is its name as a string literal; a component's tag is the value its
    /// name reads, an identifier (`Button`) or a member access (`ui.Button`).
    ///
    /// Children written between the tags go inside the props object: one as
    /// `children: x`, two or more as `children: [a, b]` through `__glyph_els`,
    /// which hands them to `jsxs` so React treats the array as static and asks
    /// none of them for a key. A `{list}` child is one child holding an array,
    /// so React still asks that array's items for keys, as it should. `key`
    /// is not a prop: React reads it from the element, so a `key` attribute is
    /// the third argument, and so is `for_key`, the key a `<for key={...}>`
    /// pushes onto the element it maps.
    ///
    /// The props object is always written, `{}` when there is nothing in it.
    /// `react/jsx-runtime` takes no `null`, and the typed wrapper checks `{}`
    /// against the props type like any other object: a component with no
    /// parameter, or with only optional props, compiles, and one with a
    /// required prop is refused. (An attribute-less component once passed
    /// `null`, which React's `createElement` declaration accepts for every
    /// component, so `<Card />` compiled whatever `Card` required and crashed
    /// at render on the first prop it read.)
    fn emit_jsx_element(&self, j: &JsxElement, for_key: Option<String>) -> Result<String, EmitError> {
        self.used_jsx.set(true);
        let kind = j.kind();
        let tag = match kind {
            JsxKind::Intrinsic => escape_double_quoted(&j.name),
            JsxKind::Component => j.name.to_string(),
            JsxKind::Fragment => {
                self.used_react.set(true);
                "React.Fragment".to_string()
            }
            _ => unreachable!("directives route through emit_jsx"),
        };
        // Attribute-name remapping (`class`->`className`, `on_click`->`onClick`)
        // applies only to intrinsic DOM elements. On a component, an attribute is
        // a user-defined prop name passed through verbatim (e.g. `on_select`).
        let is_intrinsic = kind == JsxKind::Intrinsic;
        let (mut fields, attr_key) = self.jsx_props(&j.attrs, is_intrinsic)?;
        let key = match (for_key, attr_key) {
            (Some(_), Some(_)) => {
                return Err(EmitError::Unsupported {
                    construct: "a `key` on both a `<for>` and the element it maps",
                    span: j.span,
                })
            }
            (Some(k), None) | (None, Some(k)) => Some(k),
            (None, None) => None,
        };
        let children = self.jsx_children(&j.children)?;
        let ctor = if children.len() >= 2 { JSX_ELS } else { JSX_EL };
        match children.len() {
            0 => {}
            1 => fields.push(format!("children: {}", children[0])),
            _ => fields.push(format!("children: [{}]", children.join(", "))),
        }
        Ok(self.jsx_call(ctor, &tag, &fields, key))
    }

    /// `ctor(tag, { fields }, key)`, the one shape every element lowers to.
    fn jsx_call(&self, ctor: &str, tag: &str, fields: &[String], key: Option<String>) -> String {
        self.used_jsx.set(true);
        let props = if fields.is_empty() {
            "{}".to_string()
        } else {
            format!("{{ {} }}", fields.join(", "))
        };
        match key {
            Some(k) => format!("{ctor}({tag}, {props}, {k})"),
            None => format!("{ctor}({tag}, {props})"),
        }
    }

    /// The props object's fields for an element (`name: value`, or `...expr`
    /// for a spread), and the `key` attribute's expression apart from them,
    /// since React reads the key from the element and not from its props. A
    /// string attribute becomes a quoted value; an expression attribute emits
    /// its expression. A positional attribute is only valid on a directive
    /// (handled there), so it is rejected here.
    fn jsx_props(
        &self,
        attrs: &[JsxAttr],
        is_intrinsic: bool,
    ) -> Result<(Vec<String>, Option<String>), EmitError> {
        let mut fields: Vec<String> = Vec::new();
        let mut key: Option<String> = None;
        for a in attrs {
            match a {
                // An attribute string holds what TSX gives it: TypeScript's JSX
                // transform decodes its entities, so `title="&amp;"` is `&`
                // (G332).
                JsxAttr::String { name, value, .. } if name.as_ref() == "key" => {
                    key = Some(escape_double_quoted(&glyph_ast::decode_jsx_entities(value)));
                }
                JsxAttr::Expr { name, value, .. } if name.as_ref() == "key" => {
                    key = Some(self.expr(value)?);
                }
                JsxAttr::String { name, value, .. } => fields.push(format!(
                    "{}: {}",
                    jsx_prop_key(&react_dom_prop(name, is_intrinsic)),
                    escape_double_quoted(&glyph_ast::decode_jsx_entities(value))
                )),
                JsxAttr::Expr { name, value, .. } => fields.push(format!(
                    "{}: {}",
                    jsx_prop_key(&react_dom_prop(name, is_intrinsic)),
                    self.expr(value)?
                )),
                JsxAttr::Positional { span, .. } | JsxAttr::Pattern { span, .. } => {
                    return Err(EmitError::Unsupported {
                        construct: "a positional attribute on a non-directive JSX element",
                        span: *span,
                    })
                }
                // `{...expr}` becomes an object spread inside the props literal,
                // which React merges just like `<input {...register()} />`.
                JsxAttr::Spread { value, .. } => {
                    fields.push(format!("...{}", self.expr(value)?))
                }
            }
        }
        Ok((fields, key))
    }

    /// Emit a child list, pairing an `<if>` with a following `<else>` sibling
    /// (skipping the whitespace between) into a single ternary. Whitespace-only
    /// text is dropped; other text becomes a quoted string; an `{expr}` child
    /// emits its expression.
    fn jsx_children(&self, children: &[JsxChild]) -> Result<Vec<String>, EmitError> {
        let mut out: Vec<String> = Vec::new();
        let mut i = 0;
        while i < children.len() {
            match &children[i] {
                JsxChild::Text { content, .. } => {
                    let t = glyph_ast::jsx_text_value(content);
                    if !t.is_empty() {
                        out.push(escape_double_quoted(&t));
                    }
                }
                JsxChild::Expr(e) => out.push(self.expr(e)?),
                JsxChild::Element(el) => match el.kind() {
                    JsxKind::If => {
                        let cond = self.jsx_attr_expr(el, "cond")?;
                        let then = self.jsx_branch_node(&el.children)?;
                        // A following `<else>` sibling (past whitespace) is the
                        // alternative; otherwise the alternative is `null`.
                        let (alt, else_idx) = self.find_else(children, i + 1)?;
                        out.push(self.wrap_mark(
                            format!("({cond} ? {then} : {alt})"),
                            el.span,
                            MappedKind::Expr,
                        ));
                        if let Some(e) = else_idx {
                            i = e;
                        }
                    }
                    JsxKind::Else => return Err(EmitError::MisplacedElse { span: el.span }),
                    // A child element is not an `Expr`, so `expr` never marks
                    // it; it is marked here, so a position in its props maps to
                    // the element rather than to the outermost one (G285).
                    _ => out.push(self.wrap_mark(self.emit_jsx(el)?, el.span, MappedKind::Expr)),
                },
            }
            i += 1;
        }
        Ok(out)
    }

    /// Scan from `start` past whitespace-only text for an `<else>`; return its
    /// emitted node and index when found, else (`"null"`, None).
    fn find_else(
        &self,
        children: &[JsxChild],
        start: usize,
    ) -> Result<(String, Option<usize>), EmitError> {
        let mut j = start;
        while j < children.len() {
            match &children[j] {
                JsxChild::Text { content, .. } if glyph_ast::jsx_text_value(content).is_empty() => {
                    j += 1
                }
                JsxChild::Element(el) if el.kind() == JsxKind::Else => {
                    return Ok((self.jsx_branch_node(&el.children)?, Some(j)));
                }
                _ => break,
            }
        }
        Ok(("null".to_string(), None))
    }

    /// Combine a child list into a single React node: `null` for none, the lone
    /// child for one, an array literal for several. Used for the branches of an
    /// `<if>`/`<else>` and the body of a `<for>`.
    fn jsx_node(&self, children: &[JsxChild]) -> Result<String, EmitError> {
        let parts = self.jsx_children(children)?;
        Ok(match parts.len() {
            0 => "null".to_string(),
            1 => parts.into_iter().next().expect("len checked"),
            _ => format!("[{}]", parts.join(", ")),
        })
    }

    /// Combine a conditional (`<if>`/`<else>`) or match (`<case>`) branch body
    /// into a single React node. Identical to `jsx_node` except that several
    /// children are wrapped in a keyless Fragment, `__glyph_els(React.Fragment,
    /// { children: [...] })`, rather than a bare array literal. A branch occupies exactly one node slot,
    /// so a keyless Fragment is the correct grouping; a bare array child would
    /// trip React's "unique key" dev warning. (`<for>` bodies keep `jsx_node`:
    /// they map to sibling list entries and forward `key=` instead.)
    fn jsx_branch_node(&self, children: &[JsxChild]) -> Result<String, EmitError> {
        let parts = self.jsx_children(children)?;
        Ok(match parts.len() {
            0 => "null".to_string(),
            1 => parts.into_iter().next().expect("len checked"),
            _ => {
                self.used_react.set(true);
                self.jsx_call(
                    JSX_ELS,
                    "React.Fragment",
                    &[format!("children: [{}]", parts.join(", "))],
                    None,
                )
            }
        })
    }

    /// A `<for>` body that is not one element, grouped under its key in a
    /// Fragment (G709, G710): one child as `children: x`, two or more as an
    /// array through `__glyph_els`. A body that renders nothing stays `null`,
    /// which needs no key.
    fn keyed_fragment(&self, children: &[JsxChild], key: String) -> Result<String, EmitError> {
        let parts = self.jsx_children(children)?;
        let (ctor, field) = match parts.len() {
            0 => return Ok("null".to_string()),
            1 => (JSX_EL, format!("children: {}", parts[0])),
            _ => (JSX_ELS, format!("children: [{}]", parts.join(", "))),
        };
        self.used_react.set(true);
        Ok(self.jsx_call(ctor, "React.Fragment", &[field], Some(key)))
    }

    /// Lower `<match value={v}> <case P>..</case> .. </match>` as the
    /// value-level `match` it is (D6): `as_value_match` makes each `<case>` an
    /// arm holding its pattern and what it renders, and the arm lowers through
    /// the expression-position `match` path, so a case's pattern binds and
    /// tests exactly what the same arm would. `<case Loaded(items)>` reads the
    /// payload, `<case Loaded({ users })>` a record payload's field, and a
    /// refutable case joins the if-chain a refutable arm does.
    fn emit_jsx_match(&self, j: &JsxElement) -> Result<String, EmitError> {
        for child in &j.children {
            match child {
                JsxChild::Text { content, .. } if glyph_ast::jsx_text_value(content).is_empty() => {}
                JsxChild::Element(el) if el.kind() == JsxKind::Case => {
                    if el.case_pattern().is_none() {
                        return Err(EmitError::Unsupported {
                            construct: "a `<case>` without a pattern",
                            span: el.span,
                        });
                    }
                }
                _ => {
                    return Err(EmitError::Unsupported {
                        construct: "a non-`<case>` child in a `<match>`",
                        span: j.span,
                    })
                }
            }
        }
        let m = j.as_value_match().ok_or(EmitError::Unsupported {
            construct: "a directive missing its required attribute",
            span: j.span,
        })?;
        self.expr(&m)
    }

    /// Lower `<for x in={xs} key={k}>BODY</for>` to `xs.map((x) => BODY)`. When
    /// a `key` is present and the body is a single intrinsic, component or
    /// fragment element, the key becomes that element's key, its third
    /// argument (React keys map entries). Any other keyed body (two or more
    /// children, a lone `<if>` or `<match>`, text or an `{expr}`) is wrapped in
    /// a keyed Fragment, `__glyph_el(React.Fragment, { children }, key)`, which
    /// is how React documents keying a group. Before, such a body either
    /// panicked the emitter (G710) or dropped the key without a word (G709).
    fn emit_jsx_for(&self, j: &JsxElement) -> Result<String, EmitError> {
        let var = first_positional(&j.attrs).ok_or(EmitError::Unsupported {
            construct: "a `<for>` without a loop variable",
            span: j.span,
        })?;
        let iter = self.jsx_attr_expr(j, "in")?;
        let key = match find_expr_attr(&j.attrs, "key") {
            Some(e) => Some(self.expr(e)?),
            None => None,
        };
        let single = single_element_child(&j.children).filter(|el| {
            matches!(el.kind(), JsxKind::Intrinsic | JsxKind::Component | JsxKind::Fragment)
        });
        let body = match (key, single) {
            (Some(k), Some(el)) => self.emit_jsx_element(el, Some(k))?,
            (Some(k), None) => self.keyed_fragment(&j.children, k)?,
            (None, _) => self.jsx_node(&j.children)?,
        };
        Ok(format!("{iter}.map(({var}) => {body})"))
    }

    /// Emit the named expression attribute of `el`, or reject if it is missing.
    fn jsx_attr_expr(&self, el: &JsxElement, name: &str) -> Result<String, EmitError> {
        match find_expr_attr(&el.attrs, name) {
            Some(e) => self.expr(e),
            None => Err(EmitError::Unsupported {
                construct: "a directive missing its required attribute",
                span: el.span,
            }),
        }
    }

    // ----- types -----

    /// The TypeScript type the prelude `Component` lowers to: anything React
    /// can render. A component's body may return an element, a fragment, the
    /// `null` a lone `<if>` lowers to, or the array a `<for>` maps to, and
    /// `React.ReactNode` is the narrowest of React's types that accepts all
    /// four. `React.ReactElement` and `React.JSX.Element` refuse the last two.
    fn react_node(&self) -> String {
        self.used_react.set(true);
        "React.ReactNode".to_string()
    }

    fn ty(&self, te: &TypeExpr) -> Result<String, EmitError> {
        Ok(match te {
            TypeExpr::Path { segments, .. } => {
                let joined = segments
                    .iter()
                    .map(|s| s.as_ref())
                    .collect::<Vec<_>>()
                    .join(".");
                // Glyph `bool` is TS `boolean`; `int` is TS `number` (TypeScript
                // has no integer type; the integer check is in the descriptor);
                // the rest map by name. Which `bool` and `int` are is the
                // resolver's answer, so a module's own `type int = ...`
                // renders under its own name.
                match self.prelude_kind_of_name(te) {
                    Some(PreludeKind::Bool) => "boolean".to_string(),
                    Some(PreludeKind::Int) => "number".to_string(),
                    Some(PreludeKind::Component) => self.react_node(),
                    _ => joined,
                }
            }
            TypeExpr::Generic { base, args, .. } => {
                let mut a = Vec::with_capacity(args.len());
                for arg in args {
                    a.push(self.ty(arg)?);
                }
                // `Nullable<T>` (D45) is TypeScript's own `T | null`, written
                // inline; nothing is imported for it. A function type is
                // parenthesized so the `| null` applies to the function rather
                // than to its return type. The prelude's `Nullable`, by
                // resolution: a user's own `Nullable<T>` renders as written.
                if self.prelude_kind_of_name(base) == Some(PreludeKind::Nullable) {
                    if let ([inner], [rendered]) = (args.as_slice(), a.as_slice()) {
                        let rendered = if matches!(inner, TypeExpr::Fn { .. }) {
                            format!("({rendered})")
                        } else {
                            rendered.clone()
                        };
                        return Ok(format!("{rendered} | null"));
                    }
                }
                // `dom.HtmlElement<Tag>` (G600, D85) is the host's own map
                // from a tag to its element interface, so `tsc` reads
                // `HtmlElement<"input">` as `HTMLInputElement`.
                if let [tag] = a.as_slice() {
                    if self.is_html_element_base(base) {
                        return Ok(format!("HTMLElementTagNameMap[{tag}]"));
                    }
                }
                // `infer_output<S>` (D28) lowers to the injected mapped-type
                // alias; the emitter never writes inline `{ [K in keyof S]... }`
                // so Glyph source stays free of mapped-type syntax.
                if is_infer_output_base(base) {
                    self.used_infer_output.set(true);
                    format!("{INFER_OUTPUT_ALIAS}<{}>", a.join(", "))
                } else {
                    format!("{}<{}>", self.ty(base)?, a.join(", "))
                }
            }
            TypeExpr::Fn {
                params,
                return_ty,
                is_async,
                ..
            } => {
                let mut ps = Vec::with_capacity(params.len());
                for (i, p) in params.iter().enumerate() {
                    let name = p
                        .name
                        .as_ref()
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| format!("a{i}"));
                    ps.push(format!("{name}: {}", self.ty(&p.ty)?));
                }
                let ret = match return_ty {
                    Some(te) => self.ty(te)?,
                    None => "void".to_string(),
                };
                // D40: an `async fn(...) -> T` type is a function returning
                // `Promise<T>`, matching what the declaration path writes for an
                // `async fn` and what an async lambda's inferred type is.
                let ret = if *is_async {
                    format!("{}<{ret}>", self.g("Promise"))
                } else {
                    ret
                };
                format!("({}) => {ret}", ps.join(", "))
            }
            TypeExpr::Record { fields, .. } => {
                let mut fs = Vec::with_capacity(fields.len());
                for f in fields {
                    let opt = if f.optional { "?" } else { "" };
                    fs.push(format!("{}{opt}: {}", f.name, self.ty(&f.ty)?));
                }
                format!("{{ {} }}", fs.join("; "))
            }
            TypeExpr::Union { variants, span } => {
                // An inline structural union of type references (`string |
                // number`, `A | B`) emits as a TS union. A variant that carries a
                // payload is a nominal tagged-union constructor, which has no
                // anonymous inline type: that still needs a named `type`
                // declaration (emitted as a discriminated union with a descriptor).
                if variants.iter().any(|v| v.payload.is_some()) {
                    return Err(EmitError::Unsupported {
                        construct: "an inline union with a payload-carrying variant (declare a named type)",
                        span: *span,
                    });
                }
                variants
                    .iter()
                    .map(|v| match v.name.as_ref() {
                        // Same primitive mapping as `TypeExpr::Path`.
                        "bool" => "boolean".to_string(),
                        "int" => "number".to_string(),
                        // The resolver records nothing for an inline union's
                        // names, so the prelude `Component` is the one this
                        // module does not declare or import itself.
                        "Component" if !self.resolved.symbols.by_name.contains_key("Component") => {
                            self.react_node()
                        }
                        other => other.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join(" | ")
            }
            // The escape hatch emits its raw TypeScript verbatim; `tsc` checks it.
            TypeExpr::Extern { raw, .. } => escape_marker_plane(raw),
            // A string-literal union emits as the TS literal union, so `tsc`
            // enforces the narrowed type at every use.
            TypeExpr::StringLiteralUnion { values, .. } => values
                .iter()
                .map(|v| escape_double_quoted(v))
                .collect::<Vec<_>>()
                .join(" | "),
            // `typeof value` emits as the TS type query; `tsc` reduces it (a
            // `z.infer<typeof s>` becomes the schema's inferred type).
            TypeExpr::TypeOf { path, .. } => {
                let joined = path.iter().map(|s| s.as_ref()).collect::<Vec<_>>().join(".");
                format!("typeof {joined}")
            }
        })
    }
}

/// True when a tagged union's descriptor `const <name>` would not collide with
/// any variant constructor `const`/`function`. A union with a variant sharing
/// its own name cannot also carry a descriptor under that name, so the
/// descriptor is skipped in that degenerate case.
fn union_descriptor_name_free(name: &str, variants: &[UnionVariant]) -> bool {
    variants.iter().all(|v| v.name.as_ref() != name)
}

/// True when a type declaration emits a *non-generic* runtime descriptor whose
/// `is`/`parse`/`schema` members a caller can use directly (no threaded
/// checkers): a record, a tagged union whose descriptor name is free, or a D39
/// refined primitive. Single-sourced so the emitter's descriptor resolution and
/// the CLI's project-wide registry agree on what "has a descriptor" means; a
/// generic record is excluded because its members take one checker per type
/// parameter (see `generic_descriptor_arity`).
pub fn emits_plain_descriptor(t: &glyph_ast::TypeDecl) -> bool {
    if !t.generics.is_empty() {
        return false;
    }
    match &t.body {
        TypeExpr::Record { .. } => true,
        TypeExpr::Union { variants, .. } => {
            union_descriptor_name_free(t.name.as_ref(), variants)
        }
        _ => t.refinement.is_some(),
    }
}

/// True if the type parameter `name` appears anywhere in the type `te`.
fn type_mentions(te: &TypeExpr, name: &str) -> bool {
    match te {
        TypeExpr::Path { segments, .. } => {
            segments.len() == 1 && segments[0].as_ref() == name
        }
        TypeExpr::Generic { base, args, .. } => {
            type_mentions(base, name) || args.iter().any(|a| type_mentions(a, name))
        }
        TypeExpr::Fn { params, return_ty, .. } => {
            params.iter().any(|p| type_mentions(&p.ty, name))
                || return_ty.as_ref().is_some_and(|r| type_mentions(r, name))
        }
        TypeExpr::Record { fields, .. } => fields.iter().any(|f| type_mentions(&f.ty, name)),
        TypeExpr::Union { variants, .. } => variants
            .iter()
            .any(|v| v.payload.as_ref().is_some_and(|p| type_mentions(p, name))),
        // A generic parameter mentioned only inside raw TS is not tracked; the
        // escape hatch is opaque, so treat it as not mentioning the parameter.
        TypeExpr::Extern { .. } => false,
        // String literals mention no type parameter.
        TypeExpr::StringLiteralUnion { .. } => false,
        TypeExpr::TypeOf { .. } => false,
    }
}

/// Render `Name<...>` applying each generic parameter as itself when `used` is
/// true, else widening it to `never`. A non-generic union is just its name.
fn apply_generics(name: &str, generics: &[GenericParam], used: &[bool]) -> String {
    if generics.is_empty() {
        return name.to_string();
    }
    let args = generics
        .iter()
        .zip(used)
        .map(|(g, &u)| if u { g.name.as_ref() } else { "never" })
        .collect::<Vec<_>>()
        .join(", ");
    format!("{name}<{args}>")
}

/// Render a literal pattern as a TS `case` label.
fn literal_label(value: &LiteralPattern) -> String {
    match value {
        LiteralPattern::Number(raw) => raw.clone(),
        LiteralPattern::String(s) => escape_double_quoted(s),
        LiteralPattern::Bool(b) => b.to_string(),
        LiteralPattern::Void => "undefined".to_string(),
    }
}

/// A binary operand's emitted text, parenthesized when the operand is a
/// lambda. An arrow function is not a valid bare operand in TS (G798).
fn arrow_operand(operand: &Expr, text: String) -> String {
    match operand {
        Expr::Lambda { .. } => format!("({text})"),
        _ => text,
    }
}

fn bin_op(op: BinOp) -> &'static str {
    match op {
        BinOp::NullishCoalesce => "??",
        BinOp::LogicalOr => "||",
        BinOp::LogicalAnd => "&&",
        BinOp::BitOr => "|",
        BinOp::BitXor => "^",
        BinOp::BitAnd => "&",
        // Glyph `==`/`!=` are value equality; emit the strict TS forms.
        BinOp::Eq => "===",
        BinOp::NotEq => "!==",
        BinOp::Lt => "<",
        BinOp::Gt => ">",
        BinOp::LtEq => "<=",
        BinOp::GtEq => ">=",
        BinOp::Shl => "<<",
        BinOp::Shr => ">>",
        BinOp::UShr => ">>>",
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Rem => "%",
    }
}

/// Render a de-escaped string value as a double-quoted TS string literal.
/// Format a JSX attribute name as an object-literal key: bare when it is a valid
/// JS identifier, quoted otherwise. Hyphenated names (`aria-label`, `data-testid`)
/// are not identifiers, so they must be quoted for the emitted props object to
/// be valid TypeScript.
/// Map Glyph's documented snake_case JSX idiom to the React DOM prop names an
/// intrinsic element needs. `class` becomes `className`; an `on_<event>` handler
/// becomes the camelCased `on<Event>` (`on_click`->`onClick`,
/// `on_input`->`onInput`, `on_change`->`onChange`). Hyphenated attributes such as
/// `data-testid` and `aria-label` carry no `on_` prefix and are left verbatim, so
/// React passes them through as raw DOM/ARIA attributes. On a component (not an
/// intrinsic element), every attribute is a user-defined prop passed through
/// unchanged, so no remapping happens there.
fn react_dom_prop(name: &str, is_intrinsic: bool) -> String {
    glyph_ast::react_dom_prop(name, is_intrinsic)
}

fn jsx_prop_key(name: &str) -> String {
    let mut chars = name.chars();
    let is_ident = matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    if is_ident {
        name.to_string()
    } else {
        escape_double_quoted(name)
    }
}

/// A string-literal union as TypeScript writes it: `"read" | "write"`.
fn string_literal_union_ts(values: &[String]) -> String {
    values
        .iter()
        .map(|v| escape_double_quoted(v.as_str()))
        .collect::<Vec<_>>()
        .join(" | ")
}

fn escape_double_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            // U+2028 / U+2029 are JS LineTerminators and illegal raw inside a
            // string literal; the remaining C0 controls (NUL, vertical tab,
            // form feed, ...) are also unsafe. Escape all of them as `\uXXXX`.
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            // The source-map markers' plane. Escaped, so the strip pass never
            // reads a user's character as a marker; `\u{...}` is the same
            // string value.
            c if is_marker_plane(c) => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Raw TypeScript from `extern_ts` with any character from the source-map
/// markers' plane written as a `\u{...}` escape. Such a character can only
/// sit in a string, template or comment in valid TypeScript, where the escape
/// means the same thing.
fn escape_marker_plane(raw: &str) -> String {
    if !raw.chars().any(is_marker_plane) {
        return raw.to_string();
    }
    raw.chars()
        .map(|c| {
            if is_marker_plane(c) {
                format!("\\u{{{:x}}}", c as u32)
            } else {
                c.to_string()
            }
        })
        .collect()
}

/// Render a type the way the declaration spells it, for a boundary rejection
/// message. This is deliberately Glyph's spelling and not the emitted
/// TypeScript one (`int` stays `int`, `bool` stays `bool`), so the message a
/// caller reads greps back to the source line that imposed the rule. A shape
/// with no useful short spelling reads as a noun phrase instead (`a function`,
/// `an object`).
/// What the optional-field null issue suggests (see
/// `Emitter::null_issue_message`).
enum NullHint {
    Spell(String),
    NoSpelling,
    Omit,
}

/// What a field type is, for the null issue: an `Option` of a type spelled
/// in the given scope, a `Nullable`, any other type, or a chain the emitter
/// cannot follow.
enum NullShape<'s> {
    Option(TypeExpr, Origin<'s>),
    Nullable,
    Other,
    Unknown,
}

/// A name every module spells the same way: a primitive or `unknown`.
fn is_builtin_leaf(name: &str) -> bool {
    matches!(name, "int" | "number" | "string" | "bool" | "bigint" | "unknown")
}

/// Whether `te` names nothing but primitives, `unknown`, literal unions and
/// the prelude's `Array` and `Record`, so its spelling means the same type
/// in any module.
fn names_only_builtins(te: &TypeExpr) -> bool {
    match te {
        TypeExpr::Path { segments, .. } => segments.len() == 1 && is_builtin_leaf(segments[0].as_ref()),
        TypeExpr::Generic { base, args, .. } => {
            matches!(&**base, TypeExpr::Path { segments, .. }
                if segments.len() == 1 && matches!(segments[0].as_ref(), "Array" | "Record"))
                && args.iter().all(names_only_builtins)
        }
        TypeExpr::Record { fields, .. } => fields.iter().all(|f| names_only_builtins(&f.ty)),
        TypeExpr::StringLiteralUnion { .. } => true,
        _ => false,
    }
}

/// `te` with each bare type-parameter name in `subst` replaced by its
/// argument, for reading a generic alias's body at an application.
fn substitute_type_params(te: &TypeExpr, subst: &[(String, TypeExpr)]) -> TypeExpr {
    match te {
        TypeExpr::Path { segments, .. } if segments.len() == 1 => subst
            .iter()
            .find(|(p, _)| p == segments[0].as_ref())
            .map(|(_, a)| a.clone())
            .unwrap_or_else(|| te.clone()),
        TypeExpr::Generic { base, args, span } => TypeExpr::Generic {
            base: Box::new(substitute_type_params(base, subst)),
            args: args.iter().map(|a| substitute_type_params(a, subst)).collect(),
            span: *span,
        },
        TypeExpr::Record { fields, span } => TypeExpr::Record {
            fields: fields
                .iter()
                .map(|f| RecordTypeField { ty: substitute_type_params(&f.ty, subst), ..f.clone() })
                .collect(),
            span: *span,
        },
        _ => te.clone(),
    }
}

/// `te` written back as Glyph source, close enough to paste into a
/// declaration. [`type_label`] reads better in prose ("an object") and is
/// what the other issues use; this one is for a message that tells the
/// reader what to write.
fn type_source(te: &TypeExpr) -> String {
    match te {
        TypeExpr::Generic { base, args, .. } => format!(
            "{}<{}>",
            type_source(base),
            args.iter().map(type_source).collect::<Vec<_>>().join(", ")
        ),
        TypeExpr::Record { fields, .. } => {
            let fields = fields
                .iter()
                .map(|f| format!("{}{}: {}", f.name, if f.optional { "?" } else { "" }, type_source(&f.ty)))
                .collect::<Vec<_>>();
            format!("{{ {} }}", fields.join(", "))
        }
        TypeExpr::Fn { params, return_ty, is_async, .. } => {
            let params = params
                .iter()
                .map(|p| match &p.name {
                    Some(n) => format!("{n}: {}", type_source(&p.ty)),
                    None => type_source(&p.ty),
                })
                .collect::<Vec<_>>()
                .join(", ");
            let ret = return_ty
                .as_ref()
                .map(|r| format!(" -> {}", type_source(r)))
                .unwrap_or_default();
            format!("{}fn({params}){ret}", if *is_async { "async " } else { "" })
        }
        _ => type_label(te),
    }
}

fn type_label(te: &TypeExpr) -> String {
    match te {
        TypeExpr::Path { segments, .. } => segments
            .iter()
            .map(|s| s.as_ref())
            .collect::<Vec<_>>()
            .join("."),
        TypeExpr::Generic { base, args, .. } => format!(
            "{}<{}>",
            type_label(base),
            args.iter().map(type_label).collect::<Vec<_>>().join(", ")
        ),
        TypeExpr::Fn { .. } => "a function".to_string(),
        TypeExpr::Record { .. } => "an object".to_string(),
        TypeExpr::Union { variants, .. } => variants
            .iter()
            .map(|v| v.name.to_string())
            .collect::<Vec<_>>()
            .join(" | "),
        TypeExpr::StringLiteralUnion { values, .. } => values
            .iter()
            .map(|v| escape_double_quoted(v))
            .collect::<Vec<_>>()
            .join(" | "),
        TypeExpr::Extern { raw, .. } => escape_marker_plane(raw),
        TypeExpr::TypeOf { path, .. } => format!(
            "typeof {}",
            path.iter().map(|s| s.as_ref()).collect::<Vec<_>>().join(".")
        ),
    }
}

/// Drop one redundant enclosing paren pair from an emitted expression, so a
/// predicate reads `value.length >= 8` rather than `(value.length >= 8)` inside
/// a rejection message. Only strips when the opening paren's match is the final
/// character, so `(a) && (b)` is left alone.
fn strip_outer_parens(expr: &str) -> &str {
    let bytes = expr.as_bytes();
    if bytes.first() != Some(&b'(') || bytes.last() != Some(&b')') {
        return expr;
    }
    let mut depth = 0usize;
    for (i, b) in bytes.iter().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return if i + 1 == bytes.len() {
                        &expr[1..bytes.len() - 1]
                    } else {
                        expr
                    };
                }
            }
            _ => {}
        }
    }
    expr
}

/// Whether `arm` is a constructor pattern carrying a single nested constructor
/// argument (`Err(NetworkError({ status }))`), which needs an inner switch on
/// the payload's tag. A whole-payload bind (`Err(e)`), an object destructure
/// (`Err({ ... })`), or a wildcard (`Err(_)`) is not nested.
/// Whether a loop with this body needs a TS label so user `break`/`continue`
/// can target it. A `match` lowers to a `switch`, and an unlabeled `break`
/// inside a `switch` escapes only the switch — so a jump buried in a match arm
/// needs a labeled jump to the loop. Nested loops are not descended into: their
/// `break`/`continue` target themselves, not this loop.
fn loop_body_needs_label(block: &Block) -> bool {
    block.stmts.iter().any(|s| stmt_has_captured_jump(s, false))
}

fn stmt_has_captured_jump(stmt: &Stmt, in_switch: bool) -> bool {
    match stmt {
        Stmt::Break(_) | Stmt::Continue(_) => in_switch,
        // A nested loop owns its own break/continue.
        Stmt::Loop(_) | Stmt::For(_) => false,
        Stmt::Expr(e) => expr_has_captured_jump(e),
        Stmt::Return(r) => r.value.as_ref().is_some_and(expr_has_captured_jump),
        Stmt::Defer(d) => expr_has_captured_jump(&d.expr),
        // A `match` that is the whole value of a `let`/`mut` lowers to a
        // statement `switch`, so a `break`/`continue` in one of its arms lands
        // inside that switch and needs the loop's label.
        Stmt::Let(l) => expr_has_captured_jump(&l.value),
        Stmt::Mut(m) => match &m.kind {
            MutKind::Assign { value, .. } => expr_has_captured_jump(value),
            MutKind::MethodCall { .. } => false,
        },
    }
}

/// Whether emitting `e` puts a `break`/`continue` inside a `switch`. Only a
/// `match` (which lowers to a `switch`) does so; its arm bodies are scanned with
/// the jump now considered captured.
///
/// A `match` that is the operand of a `?` is lowered to a statement `switch`
/// too (G805), wherever hoisting reaches that `?`, so those are found along
/// the same spine `hoist_tries` walks.
fn expr_has_captured_jump(e: &Expr) -> bool {
    match e {
        Expr::Match { arms, .. } => arms.iter().any(|a| match &a.body {
            MatchArmBody::Expr(e) => expr_has_captured_jump(e),
            MatchArmBody::Block(b) => b.stmts.iter().any(|s| stmt_has_captured_jump(s, true)),
        }),
        other => try_match_has_captured_jump(other),
    }
}

/// Whether a `match` that is the operand of a `?` somewhere along `e`'s
/// hoisting spine puts a `break`/`continue` inside its `switch`. A `match`
/// that is not a `?` operand is an arrow there and is not this walk's.
fn try_match_has_captured_jump(e: &Expr) -> bool {
    let go = try_match_has_captured_jump;
    match e {
        Expr::Postfix {
            op: PostfixOp::Try,
            operand,
            ..
        } => match operand.as_ref() {
            m @ Expr::Match { .. } => expr_has_captured_jump(m),
            other => go(other),
        },
        Expr::Binary { left, right, .. } => go(left) || go(right),
        Expr::Unary { operand: x, .. }
        | Expr::Await { expr: x, .. }
        | Expr::Member { object: x, .. } => go(x),
        Expr::Index { object, index, .. } => go(object) || go(index),
        Expr::Call { callee, args, .. } => go(callee) || args.iter().any(go),
        Expr::Array { elements, .. } => elements.iter().any(|el| match el {
            ArrayElem::Expr(x) | ArrayElem::Spread(x) => go(x),
        }),
        Expr::Object { fields, .. } => fields.iter().any(|f| match f {
            ObjectField::KeyValue { value, .. } | ObjectField::Spread { value, .. } => go(value),
        }),
        Expr::TemplateString { parts, .. } => parts.iter().any(|p| match p {
            TemplatePart::Expr { value, .. } => go(value),
            TemplatePart::Text { .. } => false,
        }),
        _ => false,
    }
}

/// How a tagged-union variant stores its payload, as `emit_pattern_chain` needs
/// to know to reach a nested pattern. A variant declared with a literal record
/// payload has its fields spread flat into the tag object; every other payload,
/// the prelude `Result`/`Option` included, sits under `value`.
enum PayloadShape {
    /// The payload's fields are the tag object's own fields.
    Flat,
    /// The payload is under `value`.
    Boxed,
    /// Neither answer can be proved here, so the arm is refused rather than
    /// lowered to an access that may be reading the wrong place.
    Unknown,
}

/// Record a `case` label about to be written, refusing a repeat.
///
/// A `switch` with two identical labels is valid JavaScript that runs the first
/// one for every value, and `tsc --strict` has nothing to say about it, so the
/// whole nested-variant miscompile class shipped green. The guard is
/// spelling-independent: whatever decides that a name is a variant, two arms
/// that reach the same label cannot both be emitted.
fn check_case_label(seen: &mut Vec<String>, label: &str, span: Span) -> Result<(), EmitError> {
    if seen.iter().any(|l| l == label) {
        return Err(EmitError::DuplicateMatchCase {
            tag: label.to_string(),
            span,
        });
    }
    seen.push(label.to_string());
    Ok(())
}

/// Whether any binder this pattern lowers to inside a `switch` case is called
/// `name`. Covers every shape that emits a `const <binder> = ...` line:
/// `Pattern::Ident` (the payload binding and the binding catch-all), the args of
/// a constructor pattern, object-pattern fields (exactly the one name each field
/// binds, mirroring `emit_arm_binds`: the renamed binding when there is one, the
/// key otherwise — a renamed field never binds its key, so checking the key
/// would report a collision that cannot happen), and array-pattern elements plus
/// `...rest`. Wildcards, `else`, literals and `is T` bind nothing.
fn pattern_binds_name(p: &Pattern, name: &str) -> bool {
    match p {
        Pattern::Ident { name: n, .. } => n.as_ref() == name,
        Pattern::Constructor { args, .. } => args.iter().any(|a| pattern_binds_name(a, name)),
        Pattern::Object { fields, .. } => fields.iter().any(|f| match f.bound_name() {
            Some(bound) => bound.as_ref() == name,
            None => f
                .pattern
                .as_ref()
                .is_some_and(|sub| pattern_binds_name(sub, name)),
        }),
        Pattern::Array { elements, rest, .. } => {
            elements.iter().any(|e| pattern_binds_name(e, name))
                || rest.as_deref().is_some_and(|r| pattern_binds_name(r, name))
        }
        Pattern::Wildcard { .. }
        | Pattern::Else { .. }
        | Pattern::Literal { .. }
        | Pattern::IsType { .. } => false,
    }
}

/// Whether a `let` declares `name`: its one name, or one a D48 pattern binds.
fn let_binds_name(b: &LetBinding, name: &str) -> bool {
    match b {
        LetBinding::Name(n) => n.as_ref() == name,
        LetBinding::Pattern(p) => pattern_binds_name(p, name),
    }
}

/// The TypeScript tuple type a D48 pattern's initializer must satisfy:
/// `readonly [unknown, unknown]` for `[a, b]`, a nested pattern as a nested
/// tuple, and a trailing rest as `...unknown[]`. Every element is `unknown`,
/// so the clause proves only the arity and leaves `tsc` to infer each name's
/// type from the value, which `satisfies` (unlike an annotation) does not
/// replace.
fn destructure_shape(p: &Pattern) -> String {
    let Pattern::Array { elements, rest, .. } = p else {
        return "unknown".to_string();
    };
    let mut parts: Vec<String> = elements.iter().map(destructure_shape).collect();
    if rest.is_some() {
        parts.push("...unknown[]".to_string());
    }
    format!("readonly [{}]", parts.join(", "))
}

/// A D48 pattern as a TypeScript array binding pattern. `_` is an elision
/// (`[, b]`), which binds nothing and so cannot collide with a second `_`; a
/// `..._` rest is dropped, since a rest that binds nothing reads nothing.
fn destructure_target(p: &Pattern) -> String {
    match p {
        Pattern::Ident { name, .. } => name.to_string(),
        Pattern::Array { elements, rest, .. } => {
            let mut parts: Vec<String> = elements
                .iter()
                .map(|e| match e {
                    Pattern::Wildcard { .. } => String::new(),
                    other => destructure_target(other),
                })
                .collect();
            if let Some(r @ Pattern::Ident { .. }) = rest.as_deref() {
                parts.push(format!("...{}", destructure_target(r)));
            }
            format!("[{}]", parts.join(", "))
        }
        // The parser admits nothing else in a `let` pattern (E0230).
        _ => String::new(),
    }
}

/// Whether lowering `arms` declares anything called `name` in a scope that
/// encloses the arm's own assignment statement.
///
/// This is the guard for the shadowing hazard in `let x = match ... { }`: the
/// statement form declares `x` outside the `switch` and each arm assigns it, so
/// an arm that *also* binds `x` (a destructured field of the same name, say)
/// would emit `const x = __m0.x; x = x;` — an assignment to a `const`, and, in
/// the shapes TypeScript accepts, a value dropped on the floor.
///
/// Three sources of binders are walked: the arm patterns, a top-level `let` in a
/// block arm body (the same collision through a different door), and a nested
/// `match` that *is* the arm body or a block arm's last statement, since that one
/// assigns the same target from inside its own arms. A `for` binder is not a
/// source: it lowers to `for (const i of ...)`, whose binding is scoped to the
/// loop head and cannot reach the case block the assignment sits in.
fn match_binds_name(arms: &[MatchArm], name: &str) -> bool {
    arms.iter().any(|a| {
        pattern_binds_name(&a.pattern, name)
            || match &a.body {
                MatchArmBody::Expr(Expr::Match { arms, .. }) => match_binds_name(arms, name),
                MatchArmBody::Expr(_) => false,
                MatchArmBody::Block(b) => {
                    b.stmts
                        .iter()
                        .any(|s| matches!(s, Stmt::Let(l) if let_binds_name(&l.binding, name)))
                        || matches!(b.stmts.last(), Some(Stmt::Expr(Expr::Match { arms, .. }))
                            if match_binds_name(arms, name))
                }
            }
    })
}

/// Whether a `mut <lvalue> = match ... { }` needs the assignment routed through
/// a temporary because an arm binds a name the rendered lvalue mentions.
///
/// The lvalue is already rendered TypeScript here (`x`, `a.b`, `a[i]`), so its
/// identifiers are recovered by splitting on everything that cannot appear in
/// one. That over-approximates (`a.text` counts as mentioning `text`, which is
/// harmless — it costs a temporary, never correctness) and cannot under-report,
/// which is the direction that matters: `mut a.b = match { X({ a }) => ... }`
/// would otherwise assign through the arm's `a`, not the outer one.
fn lvalue_mentions_match_binding(arms: &[MatchArm], lvalue: &str) -> bool {
    lvalue
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .filter(|s| !s.is_empty())
        .any(|ident| match_binds_name(arms, ident))
}

/// Wrap the head call of `e`'s receiver spine in an `await`, descending through
/// a call's callee, a member/index's object, and a `?`'s operand to reach it.
/// Glyph async is colorless and `await` may syntactically wrap a whole chain,
/// but the async call is the spine head; awaiting it there keeps a mid-chain
/// `?` unwrapping the AWAITED result. A spine with no call awaits the whole
/// expression. Only the receiver spine is followed, never arguments, so a
/// second async call in an argument keeps its own `await`.
fn await_head(e: &Expr, await_span: Span) -> Expr {
    match e {
        Expr::Call {
            callee,
            type_args,
            args,
            span,
        } if spine_has_call(callee) => Expr::Call {
            callee: Box::new(await_head(callee, await_span)),
            type_args: type_args.clone(),
            args: args.clone(),
            span: *span,
        },
        Expr::Member {
            object,
            field,
            optional,
            span,
        } if spine_has_call(object) => Expr::Member {
            object: Box::new(await_head(object, await_span)),
            field: field.clone(),
            optional: *optional,
            span: *span,
        },
        Expr::Index {
            object,
            index,
            span,
        } if spine_has_call(object) => Expr::Index {
            object: Box::new(await_head(object, await_span)),
            index: index.clone(),
            span: *span,
        },
        Expr::Postfix { op, operand, span } => Expr::Postfix {
            op: *op,
            operand: Box::new(await_head(operand, await_span)),
            span: *span,
        },
        // The spine head (a call with no deeper spine call) or a non-call: this
        // is what the `await` applies to.
        _ => Expr::Await {
            expr: Box::new(e.clone()),
            span: await_span,
        },
    }
}

/// Relocate every `await` in `e` onto the async call at the head of its spine
/// (see `await_head`). Run before `hoist_tries` on a statement value that
/// contains a `?`, so a `?` whose operand is an awaited call hoists the awaited
/// result. Only `await` nodes move; the tree is otherwise preserved.
fn place_awaits(e: &Expr) -> Expr {
    match e {
        Expr::Await { expr, span } => await_head(&place_awaits(expr), *span),
        Expr::Postfix { op, operand, span } => Expr::Postfix {
            op: *op,
            operand: Box::new(place_awaits(operand)),
            span: *span,
        },
        Expr::Binary {
            op,
            left,
            right,
            span,
        } => Expr::Binary {
            op: *op,
            left: Box::new(place_awaits(left)),
            right: Box::new(place_awaits(right)),
            span: *span,
        },
        Expr::Unary { op, operand, span } => Expr::Unary {
            op: *op,
            operand: Box::new(place_awaits(operand)),
            span: *span,
        },
        Expr::Call {
            callee,
            type_args,
            args,
            span,
        } => Expr::Call {
            callee: Box::new(place_awaits(callee)),
            type_args: type_args.clone(),
            args: args.iter().map(place_awaits).collect(),
            span: *span,
        },
        Expr::Member {
            object,
            field,
            optional,
            span,
        } => Expr::Member {
            object: Box::new(place_awaits(object)),
            field: field.clone(),
            optional: *optional,
            span: *span,
        },
        Expr::Index {
            object,
            index,
            span,
        } => Expr::Index {
            object: Box::new(place_awaits(object)),
            index: Box::new(place_awaits(index)),
            span: *span,
        },
        Expr::Array { elements, span } => Expr::Array {
            elements: elements
                .iter()
                .map(|el| match el {
                    ArrayElem::Expr(e) => ArrayElem::Expr(place_awaits(e)),
                    ArrayElem::Spread(e) => ArrayElem::Spread(place_awaits(e)),
                })
                .collect(),
            span: *span,
        },
        Expr::Object { fields, span } => Expr::Object {
            fields: fields
                .iter()
                .map(|f| match f {
                    ObjectField::KeyValue { key, key_span, value, span } => ObjectField::KeyValue {
                        key: key.clone(),
                        key_span: *key_span,
                        value: place_awaits(value),
                        span: *span,
                    },
                    ObjectField::Spread { value, span } => ObjectField::Spread {
                        value: place_awaits(value),
                        span: *span,
                    },
                })
                .collect(),
            span: *span,
        },
        Expr::TemplateString { parts, span } => Expr::TemplateString {
            parts: parts
                .iter()
                .map(|p| match p {
                    TemplatePart::Text { content, span } => TemplatePart::Text {
                        content: content.clone(),
                        span: *span,
                    },
                    TemplatePart::Expr { value, span } => TemplatePart::Expr {
                        value: place_awaits(value),
                        span: *span,
                    },
                })
                .collect(),
            span: *span,
        },
        // Leaves, and the opaque lambda/match/JSX constructs (their `await`s
        // belong to their own statement context).
        other => other.clone(),
    }
}

/// Whether `e` contains a `?` operator that must be hoisted before the
/// enclosing statement (any `?`, since `hoist_tries`/`emit_value` treat a
/// whole-value `?` the same as a nested one). Does not look inside a lambda
/// body or a nested `match`/JSX — those carry their own statement context.
fn contains_hoistable_try(e: &Expr) -> bool {
    try_span(e, false).is_some()
}

/// Whether a `match` before `?` has to be lowered to statements (G805): it has
/// a block arm, or a `?` in an arm, which are the two shapes the value arrow
/// refuses.
fn match_needs_statement_lowering(arms: &[MatchArm]) -> bool {
    arms.iter().any(|a| matches!(a.body, MatchArmBody::Block(_))) || arm_try_span(arms).is_some()
}

/// Whether a callee is reached through `?.` anywhere along its member chain,
/// which makes the call's arguments evaluated only when the chain is present.
fn callee_is_optional_chain(callee: &Expr) -> bool {
    match callee {
        Expr::Member { object, optional, .. } => *optional || callee_is_optional_chain(object),
        Expr::Call { callee, .. } => callee_is_optional_chain(callee),
        Expr::Index { object, .. } => callee_is_optional_chain(object),
        _ => false,
    }
}

/// Whether a `?` stands in an argument or an index of `e`'s receiver chain
/// past a `?.` link, where it runs only when the link's object is there.
fn try_past_optional_link(e: &Expr) -> bool {
    match e {
        Expr::Call { callee, args, .. } => {
            (callee_is_optional_chain(callee) && args.iter().any(contains_hoistable_try))
                || try_past_optional_link(callee)
        }
        Expr::Index { object, index, .. } => {
            (callee_is_optional_chain(object) && contains_hoistable_try(index))
                || try_past_optional_link(object)
        }
        Expr::Member { object, .. } => try_past_optional_link(object),
        _ => false,
    }
}

/// Whether `name` is this module's namespace for `std/array` (`import
/// std/array`, or `import std/array as a`).
fn is_std_array_namespace_in(module: &Module, name: &str) -> bool {
    module.items.iter().any(|d| {
        let Decl::Import(im) = d else { return false };
        let path: Vec<&str> = im.path.segments.iter().map(|s| s.as_ref()).collect();
        if path != ["std", "array"] {
            return false;
        }
        match &im.kind {
            ImportKind::Namespace => {
                im.path.segments.last().map(|s| s.as_ref()) == Some(name)
            }
            ImportKind::Aliased(alias) => alias.as_ref() == name,
            ImportKind::Named(_) | ImportKind::Default(_) => false,
        }
    })
}

/// `array.range(n)` or `array.range_from(a, b)` called directly on this
/// module's `std/array` namespace: its name and its arguments. A
/// single-binding `for` over one lowers to a counting loop, whose head
/// evaluates the bounds before the body binds the loop variable.
pub(crate) fn direct_range_call<'e>(module: &Module, iter: &'e Expr) -> Option<(&'e str, &'e [Expr])> {
    let Expr::Call { callee, args, .. } = iter else {
        return None;
    };
    let Expr::Member { object, field, .. } = callee.as_ref() else {
        return None;
    };
    let Expr::Ident { name, .. } = object.as_ref() else {
        return None;
    };
    if !is_std_array_namespace_in(module, name.as_ref()) {
        return None;
    }
    match (field.as_ref(), args.len()) {
        ("range", 1) | ("range_from", 2) => Some((field.as_ref(), args.as_slice())),
        _ => None,
    }
}

/// The object of the first `?.` link of `e`'s receiver chain, the one
/// evaluated before every other part of the chain.
fn optional_link_object(e: &Expr) -> Option<&Expr> {
    match e {
        Expr::Member {
            object, optional, ..
        } => optional_link_object(object).or_else(|| optional.then_some(object.as_ref())),
        Expr::Call { callee, .. } => optional_link_object(callee),
        Expr::Index { object, .. } => optional_link_object(object),
        _ => None,
    }
}

/// `e` with the object of its first `?.` link replaced by the name `held`,
/// and that link a plain `.`.
fn with_link_object(e: &Expr, held: &str) -> Expr {
    let mut e = e.clone();
    match &mut e {
        Expr::Member {
            object, optional, ..
        } => {
            if optional_link_object(object).is_some() {
                **object = with_link_object(object, held);
            } else if *optional {
                *optional = false;
                **object = Expr::Ident {
                    name: Arc::from(held),
                    span: object.span(),
                };
            }
        }
        Expr::Call { callee: x, .. } | Expr::Index { object: x, .. } => {
            **x = with_link_object(x, held);
        }
        _ => {}
    }
    e
}

/// Whether `ty` is a primitive or a generic type over primitives only
/// (`Array<string>`), so that it names no type parameter and no unknown part.
fn is_made_of_primitives(ty: &Ty) -> bool {
    match ty {
        Ty::Prim(_) => true,
        Ty::App { args, .. } => args.iter().all(is_made_of_primitives),
        _ => false,
    }
}

/// How the text of an operand held by `Emitter::settle_in_place` starts.
const TYPED_IN_PLACE: &str = "0 ? ";

/// Whether every arm of a `match` is a plain literal, so that only its
/// scrutinee does anything.
fn arms_are_literals(arms: &[MatchArm]) -> bool {
    arms.iter().all(|a| {
        matches!(
            a.body,
            MatchArmBody::Expr(
                Expr::Number { .. } | Expr::String { .. } | Expr::Bool { .. } | Expr::Void { .. }
            )
        )
    })
}

/// The locals (keyed by definition-site span start, as `ResolvedRef::Local`
/// keys them) that a `mut` inside an expression reassigns. A `match` that is a
/// whole statement, `let`, `mut` or `return` value is part of the statement
/// order and not counted, and neither is one nested as an arm of it.
fn locals_assigned_in_expressions(module: &Module, resolved: &ResolvedModule) -> IndexSet<u32> {
    fn block(b: &Block, inside: bool, resolved: &ResolvedModule, out: &mut IndexSet<u32>) {
        for s in &b.stmts {
            if let Stmt::Mut(m) = s {
                if let MutKind::Assign {
                    target: Expr::Ident { span, .. },
                    ..
                } = &m.kind
                {
                    if let (true, Some(ResolvedRef::Local(def))) =
                        (inside, resolved.resolutions.get(*span))
                    {
                        out.insert(def);
                    }
                }
            }
            visit::stmt_exprs(s, &mut |e| value(e, inside, resolved, out));
            visit::stmt_blocks(s, &mut |b| block(b, inside, resolved, out));
        }
    }
    fn value(e: &Expr, inside: bool, resolved: &ResolvedModule, out: &mut IndexSet<u32>) {
        let Expr::Match { scrutinee, arms, .. } = e else {
            return expr(e, resolved, out);
        };
        expr(scrutinee, resolved, out);
        for a in arms {
            match &a.body {
                MatchArmBody::Expr(e) => value(e, inside, resolved, out),
                MatchArmBody::Block(b) => block(b, inside, resolved, out),
            }
        }
    }
    fn expr(e: &Expr, resolved: &ResolvedModule, out: &mut IndexSet<u32>) {
        if let Expr::Jsx(j) = e {
            return jsx(j, resolved, out);
        }
        visit::child_exprs(e, &mut |x| expr(x, resolved, out));
        visit::child_blocks(e, &mut |b| block(b, true, resolved, out));
    }
    fn jsx(j: &JsxElement, resolved: &ResolvedModule, out: &mut IndexSet<u32>) {
        for a in &j.attrs {
            if let JsxAttr::Expr { value, .. } | JsxAttr::Spread { value, .. } = a {
                expr(value, resolved, out);
            }
        }
        for c in &j.children {
            match c {
                JsxChild::Element(el) => jsx(el, resolved, out),
                JsxChild::Expr(e) => expr(e, resolved, out),
                JsxChild::Text { .. } => {}
            }
        }
    }
    let mut out = IndexSet::new();
    for d in &module.items {
        match d {
            Decl::Fn(f) => block(&f.body, false, resolved, &mut out),
            Decl::Component(c) => block(&c.body, false, resolved, &mut out),
            Decl::Const(c) => expr(&c.value, resolved, &mut out),
            Decl::Type(_) | Decl::Interface(_) | Decl::Import(_) => {}
        }
    }
    out
}

/// Pin an empty array literal that an arm assigns into a lowered `match`'s
/// binding. A bare `[]` assigned to an unannotated `let` starts TypeScript's
/// evolving-array inference, and every later read of the binding is then an
/// implicit `any[]` (TS7034/TS7005). The value IIFE this lowering replaced
/// inferred `never[]` in the same spot, so the cast keeps the emitted type what
/// it always was; `never[]` is assignable to any annotated array type, so an
/// annotated binding is unaffected.
fn pin_empty_array(rendered: String, e: &Expr) -> String {
    match e {
        Expr::Array { elements, .. } if elements.is_empty() => format!("{rendered} as never[]"),
        _ => rendered,
    }
}

/// The span of a `?` in an arm body of `arms`, if there is one. Used by the
/// nested-expression (IIFE) match lowering, which cannot host a `?`: the hoisted
/// unwrap returns from the enclosing function, and the arrow would swallow it.
///
/// Descends into a nested `match`'s arm bodies (the way `contains_await` does),
/// because a nested match is emitted into the same arrow. A lambda body is not
/// descended into: its `?` belongs to the lambda's own statement context.
fn arm_try_span(arms: &[MatchArm]) -> Option<Span> {
    arms.iter().find_map(|a| match &a.body {
        MatchArmBody::Expr(e) => try_span(e, true),
        MatchArmBody::Block(_) => None,
    })
}

/// The span of the first `?` in `e` in evaluation order, or `None`.
///
/// The single walk behind both `?` questions the emitter asks, since two
/// hand-maintained walks over the same grammar drift (these two did, over
/// `Expr::New`, before they were a week old):
///
/// - `descend_into_match: false` — "is there a `?` the enclosing statement must
///   hoist?" (`contains_hoistable_try`). A nested `match` is opaque: it carries
///   its own statement context and hoists its arms' `?` itself.
/// - `descend_into_match: true` — "is there a `?` anywhere that would end up
///   inside this IIFE?" (`arm_try_span`). A nested match is emitted into the
///   same arrow, so its arms count.
///
/// A lambda body is never descended into (its `?` is hoisted by the lambda's own
/// statement emission), and neither is JSX. `hoist_tries` mirrors the
/// `descend_into_match: false` shape and must be extended alongside this walk;
/// a `?` this walk finds and `hoist_tries` cannot rewrite (inside a `new`, for
/// one) reaches `expr` and is reported as E0303 rather than miscompiled.
fn try_span(e: &Expr, descend_into_match: bool) -> Option<Span> {
    let go = |x: &Expr| try_span(x, descend_into_match);
    match e {
        Expr::Postfix {
            op: PostfixOp::Try,
            span,
            ..
        } => Some(*span),
        Expr::Binary { left, right, .. } => go(left).or_else(|| go(right)),
        Expr::Index {
            object: a,
            index: b,
            ..
        } => go(a).or_else(|| go(b)),
        Expr::Unary { operand: x, .. }
        | Expr::Await { expr: x, .. }
        | Expr::Member { object: x, .. } => go(x),
        Expr::Call { callee, args, .. } | Expr::New { callee, args, .. } => {
            go(callee).or_else(|| args.iter().find_map(go))
        }
        Expr::Array { elements, .. } => elements.iter().find_map(|el| match el {
            ArrayElem::Expr(e) | ArrayElem::Spread(e) => go(e),
        }),
        Expr::Object { fields, .. } => fields.iter().find_map(|f| match f {
            ObjectField::KeyValue { value, .. } | ObjectField::Spread { value, .. } => go(value),
        }),
        Expr::TemplateString { parts, .. } => parts.iter().find_map(|p| match p {
            TemplatePart::Expr { value, .. } => go(value),
            TemplatePart::Text { .. } => None,
        }),
        Expr::Match { arms, .. } if descend_into_match => arm_try_span(arms),
        // Leaves, lambdas (own statement context), JSX, and — when not
        // descending — a nested match.
        _ => None,
    }
}

/// Whether `e` contains an `await` that would run in the current function's
/// async context. A nested lambda body is NOT descended into: it carries its own
/// async-ness, and its `await` belongs to that lambda, not to the expression
/// wrapping it. Used to decide whether a nested value-position `match` needs an
/// awaited async arrow rather than a synchronous one.
fn contains_await(e: &Expr) -> bool {
    match e {
        Expr::Await { .. } => true,
        Expr::Binary { left, right, .. } => contains_await(left) || contains_await(right),
        Expr::Index {
            object: a,
            index: b,
            ..
        } => contains_await(a) || contains_await(b),
        Expr::Unary { operand: x, .. }
        | Expr::Postfix { operand: x, .. }
        | Expr::Member { object: x, .. } => contains_await(x),
        Expr::Call { callee, args, .. } => {
            contains_await(callee) || args.iter().any(contains_await)
        }
        Expr::New { callee, args, .. } => contains_await(callee) || args.iter().any(contains_await),
        Expr::Array { elements, .. } => elements.iter().any(|el| match el {
            ArrayElem::Expr(e) | ArrayElem::Spread(e) => contains_await(e),
        }),
        Expr::Object { fields, .. } => fields.iter().any(|f| match f {
            ObjectField::KeyValue { value, .. } | ObjectField::Spread { value, .. } => {
                contains_await(value)
            }
        }),
        Expr::TemplateString { parts, .. } => parts.iter().any(|p| match p {
            TemplatePart::Expr { value, .. } => contains_await(value),
            TemplatePart::Text { .. } => false,
        }),
        // A nested value-position `match` lowers to its own wrapper; an `await`
        // in its arms makes that wrapper awaited, so this one must be async too.
        Expr::Match { arms, .. } => arms.iter().any(|a| match &a.body {
            MatchArmBody::Expr(e) => contains_await(e),
            MatchArmBody::Block(_) => false,
        }),
        // Leaves, lambdas (own async context), and JSX.
        _ => false,
    }
}

/// The value expression of the named `name={expr}` attribute, if present.
fn find_expr_attr<'a>(attrs: &'a [JsxAttr], name: &str) -> Option<&'a Expr> {
    attrs.iter().find_map(|a| match a {
        JsxAttr::Expr { name: n, value, .. } if n.as_ref() == name => Some(value),
        _ => None,
    })
}

/// The name of the first positional attribute (`<for user ...>` → `user`), if
/// any.
fn first_positional(attrs: &[JsxAttr]) -> Option<&Ident> {
    attrs.iter().find_map(|a| match a {
        JsxAttr::Positional { name, .. } => Some(name),
        _ => None,
    })
}

/// The single element child of a child list, ignoring whitespace-only text;
/// None if there is not exactly one element child.
fn single_element_child(children: &[JsxChild]) -> Option<&JsxElement> {
    let mut found = None;
    for c in children {
        match c {
            JsxChild::Text { content, .. } if glyph_ast::jsx_text_value(content).is_empty() => {}
            JsxChild::Element(el) if found.is_none() => found = Some(el),
            // A second element, or any non-whitespace text / expr child.
            _ => return None,
        }
    }
    found
}

/// Whether `te`'s base is the single-segment path `infer_output` (D28). Written
/// like an ordinary generic application, so it is recognized structurally here.
fn is_infer_output_base(base: &TypeExpr) -> bool {
    matches!(base, TypeExpr::Path { segments, .. } if segments.len() == 1 && segments[0].as_ref() == "infer_output")
}

/// Whether `te` mentions `infer_output<S>` (D28) anywhere. A function whose
/// declared return type does asserts a dynamically-built value matches the
/// shape-derived type (`object_schema<Shape> -> Schema<infer_output<Shape>>`);
/// the emitter casts exactly those returns. Every other generic return is
/// checked precisely by `tsc` with no cast.
fn type_mentions_infer_output(te: &TypeExpr) -> bool {
    match te {
        TypeExpr::Path { .. } => false,
        TypeExpr::Generic { base, args, .. } => {
            is_infer_output_base(base) || args.iter().any(type_mentions_infer_output)
        }
        TypeExpr::Fn {
            params, return_ty, ..
        } => {
            params
                .iter()
                .any(|p: &FnTypeParam| type_mentions_infer_output(&p.ty))
                || return_ty
                    .as_ref()
                    .is_some_and(|r| type_mentions_infer_output(r))
        }
        TypeExpr::Record { fields, .. } => {
            fields.iter().any(|f| type_mentions_infer_output(&f.ty))
        }
        TypeExpr::Union { .. } => false,
        TypeExpr::Extern { .. } => false,
        TypeExpr::StringLiteralUnion { .. } => false,
        TypeExpr::TypeOf { .. } => false,
    }
}

/// Whether `te` is the single-segment type named `name` (`void`, `unknown`).
fn is_named_type(te: &TypeExpr, name: &str) -> bool {
    matches!(te, TypeExpr::Path { segments, .. } if segments.len() == 1 && segments[0].as_ref() == name)
}

/// Whether `te` is the `void` type.
fn is_void_type(te: &TypeExpr) -> bool {
    is_named_type(te, "void")
}

/// Whether a function with this return type yields a value through its tail
/// expression (an implicit return). A `void` or unannotated return does not:
/// its body runs for effect.
fn returns_value(return_ty: &Option<TypeExpr>) -> bool {
    match return_ty {
        Some(te) => !is_void_type(te),
        None => false,
    }
}

/// Escape the literal-text segment of a template so backticks, backslashes,
/// and `${` do not start an interpolation in the emitted TS.
fn escape_template_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push_str("\\\\"),
            '`' => out.push_str("\\`"),
            '$' if chars.peek() == Some(&'{') => out.push_str("\\$"),
            c if is_marker_plane(c) => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            _ => out.push(c),
        }
    }
    out
}

/// Whether `e` is a member, index or call chain with a `?.` link in it,
/// read from the outermost link back to its root (G578).
fn chain_has_optional(e: &Expr) -> bool {
    match e {
        Expr::Member { optional: true, .. } => true,
        Expr::Member { object, .. } | Expr::Index { object, .. } => chain_has_optional(object),
        Expr::Call { callee, .. } => chain_has_optional(callee),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parse, resolve, and typecheck `src`, then return the emitter's
    /// (resolved module, type map) — tolerating resolve/type errors so test
    /// snippets can reference undefined helpers (`log`, `fetch`); the emitter
    /// only consults types where they are known.
    fn pipeline(
        src: &str,
    ) -> (
        glyph_ast::Module,
        glyph_resolver::ResolvedModule,
        glyph_typechecker::TypeMap,
        glyph_resolver::Prelude,
    ) {
        let module = glyph_parser::parse(src).expect("parse failed");
        let syms = glyph_resolver::collect_module_symbols(&module).expect("collect failed");
        let prelude = glyph_resolver::build_prelude();
        let (resolved, _errs) = glyph_resolver::resolve_module(&module, syms, &prelude);
        let (types, _ty_errs) = glyph_typechecker::assign_types(&module, &resolved, &prelude);
        (module, resolved, types, prelude)
    }

    /// Emit `src`, and check on the way that the mapped emit `glyph build`
    /// uses produces the same bytes. Every test that goes through here is a
    /// test that the source-map markers leave the program untouched (G285).
    fn emit(src: &str) -> String {
        let (module, resolved, types, prelude) = pipeline(src);
        let plain = emit_module(&module, &resolved, &types, &prelude, EmitContext::single())
            .expect("emit failed");
        let mapped = emit_module_mapped(&module, &resolved, &types, &prelude, EmitContext::single())
            .expect("the mapped emit fails where the plain one succeeds");
        assert_mapped_matches(&plain, &mapped);
        plain
    }

    /// The mapped emit is byte-identical to the plain one, holds no marker
    /// character, and every range lies on character boundaries inside it.
    fn assert_mapped_matches(plain: &str, mapped: &EmitOutput) {
        assert_eq!(mapped.ts, plain, "the source map changed the emitted TypeScript");
        assert!(
            !mapped.ts.chars().any(is_marker_plane),
            "a marker survived the strip pass:\n{}",
            mapped.ts
        );
        for r in &mapped.source_map {
            assert!(r.start <= r.end && r.end <= mapped.ts.len(), "{r:?}");
            assert!(mapped.ts.is_char_boundary(r.start) && mapped.ts.is_char_boundary(r.end), "{r:?}");
        }
    }

    /// The text of the innermost mapped range of `kind` that covers the first
    /// occurrence of `needle` in the emitted TypeScript, read back from the
    /// Glyph source.
    fn mapped_source_at<'s>(src: &'s str, needle: &str) -> (&'s str, MappedKind) {
        let (module, resolved, types, prelude) = pipeline(src);
        let out = emit_module_mapped(&module, &resolved, &types, &prelude, EmitContext::single())
            .expect("emit failed");
        let at = out.ts.find(needle).unwrap_or_else(|| panic!("`{needle}` not in:\n{}", out.ts));
        let r = out
            .source_map
            .iter()
            .filter(|r| r.start <= at && at < r.end)
            .min_by_key(|r| r.end - r.start)
            .unwrap_or_else(|| panic!("no range covers `{needle}`"));
        (&src[r.span.start as usize..r.span.end as usize], r.kind)
    }

    /// G285. Every expression is mapped, inside a lambda the same as at the
    /// top of a body, so a position maps to the smallest Glyph expression
    /// whose code contains it.
    #[test]
    fn the_source_map_reaches_each_expression() {
        let src = "module x\n\
                   fn g(a: string, b: number) -> string { return a }\n\
                   pub fn f(xs: Array<string>) -> Array<string> {\n\
                   \x20 let y = g(\n\
                   \x20   \"lit\",\n\
                   \x20   41 + 1,\n\
                   \x20 )\n\
                   \x20 return xs.map(fn(s) { s.trimmz() })\n\
                   }\n";
        assert_eq!(mapped_source_at(src, "41"), ("41", MappedKind::Expr));
        assert_eq!(mapped_source_at(src, "\"lit\""), ("\"lit\"", MappedKind::Expr));
        // Inside the lambda the sub-emitter renders: the member access.
        assert_eq!(mapped_source_at(src, "trimmz"), ("s.trimmz", MappedKind::Expr));
        // The `let` keyword the emitter writes belongs to the statement.
        let (text, kind) = mapped_source_at(src, "let y");
        assert!(text.starts_with("let y = g("), "{text}");
        assert_eq!(kind, MappedKind::Stmt);
    }

    /// A string or template literal holding a character from the markers'
    /// plane is escaped, so it reaches TypeScript as the same value and the
    /// strip pass cannot read it as a marker.
    #[test]
    fn a_literal_in_the_marker_plane_is_escaped_not_stripped() {
        let open = MARK_OPEN;
        let (d0, d1) = ('\u{100000}', '\u{100001}');
        let src = format!(
            "module x\npub fn f() -> string {{\n  let a = \"{open}{d0}{d1}z\"\n  return \"t{open}${{a}}\"\n}}\n"
        );
        let ts = emit(&src);
        assert!(ts.contains("\"\\u{10fffa}\\u{100000}\\u{100001}z\""), "{ts}");
        assert!(ts.contains("`t\\u{10fffa}${a}`"), "{ts}");
    }

    /// The whole conformance corpus and every example program emit the same
    /// bytes with and without the source map.
    #[test]
    fn the_mapped_emit_is_byte_identical_across_the_corpora() {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        let mut stack = vec![
            manifest.join("tests/conformance"),
            manifest.join("../../../examples"),
        ];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if path.file_name().is_some_and(|n| n != "node_modules") {
                        stack.push(path);
                    }
                } else if path.extension().is_some_and(|e| e == "glyph") {
                    files.push(path);
                }
            }
        }
        files.sort();
        let mut compared = 0;
        for path in &files {
            let src = std::fs::read_to_string(path).unwrap();
            let Ok(module) = glyph_parser::parse(&src) else { continue };
            let Ok(syms) = glyph_resolver::collect_module_symbols(&module) else { continue };
            let prelude = glyph_resolver::build_prelude();
            let (resolved, _) = glyph_resolver::resolve_module(&module, syms, &prelude);
            let (types, _) = glyph_typechecker::assign_types(&module, &resolved, &prelude);
            let Ok(plain) = emit_module(&module, &resolved, &types, &prelude, EmitContext::single())
            else {
                continue;
            };
            let mapped =
                emit_module_mapped(&module, &resolved, &types, &prelude, EmitContext::single())
                    .unwrap_or_else(|e| panic!("{}: mapped emit failed: {e}", path.display()));
            assert_mapped_matches(&plain, &mapped);
            compared += 1;
        }
        assert!(compared >= 50, "compared only {compared} of {} programs", files.len());
    }

    fn emit_err(src: &str) -> EmitError {
        let (module, resolved, types, prelude) = pipeline(src);
        emit_module(&module, &resolved, &types, &prelude, EmitContext::single())
            .expect_err("expected emit error")
    }

    #[test]
    fn try_in_an_expression_form_arm_hoists_inside_the_case() {
        // An arm body is a statement value, so a `?` in one hoists to an unwrap
        // above the arm's value line. Before this, `expr` rejected it outright
        // with "not implemented yet" while the same `?` in a block arm compiled.
        let ts = emit(
            "module x\ntype Id = | None | Some(number)\n\
             fn f(b: string) -> Result<string, string> { return Ok(b) }\n\
             fn g(b: string, n: number) -> Result<string, string> { return Ok(b) }\n\
             fn pick(id: Id, b: string) -> Result<string, string> {\n  \
               let x = match id {\n    None => f(b)?,\n    Some(n) => g(b, n)?,\n  }\n  \
               return Ok(x)\n}\n",
        );
        assert!(ts.contains("const __r1 = f(b);"), "{ts}");
        assert!(
            ts.contains("if (__r1.tag === \"Err\") { return __glyph_err(__r1.value); }"),
            "{ts}"
        );
        assert!(ts.contains("x = __r1.value;"), "{ts}");
        assert!(ts.contains("const __r2 = g(b, n);"), "{ts}");
        assert!(ts.contains("x = __r2.value;"), "{ts}");
    }

    #[test]
    fn try_in_a_nested_expression_match_is_e0302_not_e0300() {
        // A match inside a larger expression lowers to an arrow, where the
        // hoisted `return Err(...)` would return from the arrow. It is rejected
        // with the rule (E0302), not a false "not implemented yet" (E0300).
        let err = emit_err(
            "module x\ntype Id = | None | Some(number)\n\
             fn f(b: string) -> Result<string, string> { return Ok(b) }\n\
             fn shout(s: string) -> string { return s }\n\
             fn pick(id: Id, b: string) -> Result<string, string> {\n  \
               return Ok(shout(match id {\n    None => f(b)?,\n    Some(n) => b,\n  }))\n}\n",
        );
        assert!(
            matches!(err, EmitError::TryInNestedExpressionMatch { .. }),
            "{err:?}"
        );
        assert_eq!(err.code(), "E0302");
    }

    #[test]
    fn try_in_a_match_scrutinee_is_e0303_not_a_false_not_implemented() {
        // The scrutinee is rendered through `expr`, which has no statement slot
        // to hoist the unwrap into. That is a positional rule, so it reports as
        // one instead of claiming the `?` operator is unimplemented (E0300).
        let err = emit_err(
            "module x\ntype Id = | None | Some(number)\n\
             fn load(p: string) -> Result<Id, string> { return Ok(None) }\n\
             fn pick(p: string) -> Result<string, string> {\n  \
               let x = match load(p)? {\n    None => \"n\",\n    Some(n) => \"s\",\n  }\n  \
               return Ok(x)\n}\n",
        );
        assert!(
            matches!(err, EmitError::TryInUnhoistablePosition { .. }),
            "{err:?}"
        );
        assert_eq!(err.code(), "E0303");
        assert!(!err.to_string().contains("not implemented"), "{err}");
    }

    #[test]
    fn fn_with_params_and_body() {
        let ts = emit("module x\npub fn add(a: number, b: number) -> number { return a + b }\n");
        assert_eq!(
            ts,
            "import \"./.glyph-runtime/glyph-bootstrap\";\n\n\
             export function add(a: number, b: number): number {\n  return (a + b);\n}\n"
        );
    }

    /// G428: a string read at a number goes through the code-point helpers;
    /// an array read keeps the bounds-checked key, and an array's `slice`
    /// is left alone.
    #[test]
    fn string_reads_go_through_the_code_point_helpers() {
        let ts = emit(
            "module x\n\
             pub fn f(s: string, i: int, xs: Array<string>) -> string {\n\
               let a = s[i]\n\
               let b = s.charAt(i)\n\
               let c = s.slice(1, 3)\n\
               let d = s.slice(2)\n\
               let e = xs[i]\n\
               let g = xs.slice(1)\n\
               return a\n\
             }\n",
        );
        assert!(ts.contains("let a = __glyph_str_index(s, i);"), "{ts}");
        assert!(ts.contains("let b = __glyph_str_char_at(s, i);"), "{ts}");
        assert!(ts.contains("let c = __glyph_str_slice(s, 1, 3);"), "{ts}");
        assert!(ts.contains("let d = __glyph_str_slice(s, 2);"), "{ts}");
        assert!(ts.contains("let e = xs[__glyph_key(xs, i)];"), "{ts}");
        assert!(ts.contains("let g = xs.slice(1);"), "{ts}");
    }

    /// G332: an attribute string holds what TSX gives it, so its entities are
    /// decoded as TypeScript's JSX transform decodes them; a name TypeScript
    /// does not list stays as written.
    #[test]
    fn jsx_attribute_strings_decode_entities_as_tsx_does() {
        let ts = emit(
            "module x\npub component C() -> Component { return <p title=\"a &amp; b &lt;c&gt; &#38;&#x26; &quot;q&quot; &nosuch; &amp\" key=\"k&amp;1\">x</p> }\n",
        );
        assert!(
            ts.contains("title: \"a & b <c> && \\\"q\\\" &nosuch; &amp\""),
            "{ts}"
        );
        assert!(ts.contains("\"k&1\""), "the key is decoded too:\n{ts}");
    }

    #[test]
    fn hyphenated_jsx_attr_keys_are_quoted() {
        // A bare `aria-label:` object key is invalid TS; it must be quoted.
        let ts = emit(
            "module x\n@pure\npub fn t() -> string { return \"x\" }\npub component C() -> Component { return <button aria-label=\"Delete\" data-testid={t()}>x</button> }\n",
        );
        assert!(ts.contains("\"aria-label\": \"Delete\""), "{ts}");
        assert!(ts.contains("\"data-testid\": t()"), "{ts}");
        // A plain identifier key stays unquoted.
        assert!(ts.contains("className:") || !ts.contains("\"className\""), "{ts}");
    }

    #[test]
    fn every_module_imports_the_runtime_bootstrap_first() {
        // The bootstrap installs the ambient `number`/`par`/`print` globals; a
        // module must pull it in so an external bundler's entry has them (the bug
        // Serhiy hit: a Vite build never loaded it, so `number` was undefined).
        let ts = emit("module x\npub fn noop() -> number { return 0 }\n");
        assert!(
            ts.starts_with("import \"./.glyph-runtime/glyph-bootstrap\";"),
            "{ts}"
        );
    }

    #[test]
    fn nested_module_reaches_the_bootstrap_with_parent_hops() {
        // A module one directory deep needs `../` to reach the output-root runtime.
        let modules: std::collections::BTreeSet<String> =
            ["sub/a".to_string()].into_iter().collect();
        let (module, resolved, types, prelude) =
            pipeline("module sub/a\npub fn noop() -> number { return 0 }\n");
        let ctx = EmitContext {
            module_path: "sub/a",
            project_modules: &modules,
            plain_descriptors: &EMPTY_DESCRIPTORS,
            descriptorless_aliases: &EMPTY_ALIASES,
            decls: &NoDecls,
            descriptor_walks: &EMPTY_WALKS,
            sibling_names: &EMPTY_SIBLING_NAMES,
        };
        let ts = emit_module(&module, &resolved, &types, &prelude, ctx).expect("emit failed");
        assert!(
            ts.starts_with("import \"../.glyph-runtime/glyph-bootstrap\";"),
            "{ts}"
        );
    }

    #[test]
    fn nested_module_reaches_the_std_runtime_with_parent_hops() {
        // Every runtime specifier is relative for the host-toolchain reason on
        // `runtime_specifier` (G122): a written `std` import, the auto-imported
        // prelude constructors, and the injected `?` machinery all hop out of
        // the module's directory to the output-root `.glyph-runtime/std/`.
        let modules: std::collections::BTreeSet<String> =
            ["sub/a".to_string()].into_iter().collect();
        let (module, resolved, types, prelude) = pipeline(
            "module sub/a\nimport std/io\n\
             pub fn go(p: string) -> Result<number, string> {\n  \
               io.print(p)\n  let n = parse(p)?\n  return Ok(n)\n}\n\
             fn parse(p: string) -> Result<number, string> { return Ok(0) }\n",
        );
        let ctx = EmitContext {
            module_path: "sub/a",
            project_modules: &modules,
            plain_descriptors: &EMPTY_DESCRIPTORS,
            descriptorless_aliases: &EMPTY_ALIASES,
            decls: &NoDecls,
            descriptor_walks: &EMPTY_WALKS,
            sibling_names: &EMPTY_SIBLING_NAMES,
        };
        let ts = emit_module(&module, &resolved, &types, &prelude, ctx).expect("emit failed");
        assert!(
            ts.contains("import * as io from \"../.glyph-runtime/std/io\";"),
            "{ts}"
        );
        assert!(
            ts.contains("from \"../.glyph-runtime/std/result\";"),
            "{ts}"
        );
        assert!(!ts.contains("from \"std/"), "{ts}");
    }

    #[test]
    fn bool_maps_to_boolean_and_eq_is_strict() {
        let ts = emit("module x\npub fn p(a: number, b: number) -> bool { return a == b }\n");
        assert!(ts.contains("): boolean {"), "{ts}");
        assert!(ts.contains("(a === b)"), "{ts}");
    }

    #[test]
    fn async_fn_and_await() {
        let ts = emit("module x\npub async fn run() -> number { return await fetch() }\n");
        assert!(
            ts.contains("export async function run(): Promise<number> {"),
            "{ts}"
        );
        assert!(ts.contains("return (await fetch());"), "{ts}");
    }

    #[test]
    fn async_closure_emits_an_async_arrow() {
        // F11/F12: `async fn() { await ... }` emits an async arrow, and an
        // annotated return type wraps in `Promise<T>` (an async arrow returns a
        // Promise), so a task thunk can await inside a closure. The thunk takes
        // no parameters, which is what makes it the shape `task.all` accepts and
        // `array.map` can build.
        let ts = emit(
            "module x\nimport std/task\nfn t(n: number) -> async fn() -> number {\n  return async fn() -> number { return await work(n) }\n}\npub async fn run(xs: Array<number>) -> Array<number> {\n  return await task.all(array.map(xs, t))\n}\n",
        );
        assert!(ts.contains("async (): Promise<number> =>"), "async arrow with Promise return:\n{ts}");
        // The unannotated form emits a bare async arrow.
        let ts2 = emit(
            "module x\nimport std/task\nfn t(n: number) -> async fn() -> number {\n  return async fn() { await work(n) }\n}\npub async fn run(xs: Array<number>) -> Array<number> {\n  return await task.all(array.map(xs, t))\n}\n",
        );
        assert!(ts2.contains("async () =>"), "bare async arrow:\n{ts2}");
    }

    #[test]
    fn template_literal_passes_through() {
        let ts = emit("module x\npub fn greet(name: string) -> string { return \"hi ${name}\" }\n");
        assert!(ts.contains("return `hi ${name}`;"), "{ts}");
    }

    #[test]
    fn escaped_dollar_is_a_literal_not_an_interpolation() {
        // `\${x}` is a literal `${x}`; a real `${x}` still interpolates. The
        // emitted JS template escapes the literal `${` so it doesn't interpolate
        // in JS either.
        let ts = emit(
            "module x\npub fn f(x: string) -> string { return \"lit \\${x} and ${x}\" }\n",
        );
        assert!(ts.contains("`lit \\${x} and ${x}`"), "{ts}");
    }

    #[test]
    fn non_ascii_template_text_is_not_mangled() {
        // The template splitter must be char-aware: multi-byte text used to be
        // pushed byte-by-byte, producing mojibake.
        let ts = emit(
            "module x\npub fn f(n: string) -> string { return \"café ${n} 日本\" }\n",
        );
        assert!(ts.contains("`café ${n} 日本`"), "{ts}");
    }

    #[test]
    fn plain_string_with_escaped_dollar_resolves() {
        // A non-interpolating string with `\${` becomes a literal `${`.
        let ts = emit("module x\npub const P: string = \"price: \\${5}\"\n");
        assert!(ts.contains("\"price: ${5}\""), "{ts}");
    }

    #[test]
    fn the_escape_marker_codepoint_in_a_string_is_kept() {
        // U+E000 is also the lexer's escape marker. Written raw, as `\u{E000}`,
        // in a template, in a D12 string or in a string-literal type, it is the
        // user's character and must reach the TypeScript as itself, never as
        // the `$` the marker stands for after a backslash.
        let ts = emit(
            "module x\n\
             pub type T = \"t\u{E000}\"\n\
             pub const A: string = \"a\u{E000}b\"\n\
             pub const B: string = \"a\\u{E000}b\"\n\
             pub const C: string = \"\"\"a\u{E000}b\"\"\"\n\
             pub fn f(x: string) -> string { return \"\u{E000}${x}\\$\" }\n",
        );
        assert!(!ts.contains("\"t$\""), "{ts}");
        assert!(!ts.contains("a$b"), "{ts}");
        assert_eq!(ts.matches("a\u{E000}b").count(), 3, "{ts}");
        assert!(ts.contains("`\u{E000}${x}$`"), "{ts}");
    }

    #[test]
    fn const_and_type_alias() {
        let ts = emit("module x\npub const MAX: number = 10\npub type Sku = string\n");
        assert!(ts.contains("export const MAX: number = 10;"), "{ts}");
        assert!(ts.contains("export type Sku = string;"), "{ts}");
    }

    #[test]
    fn record_type_alias_and_void_value() {
        let ts = emit("module x\npub type User = { name: string, age?: number }\n");
        assert!(
            ts.contains("export type User = { name: string; age?: number };"),
            "{ts}"
        );
    }

    #[test]
    fn record_type_emits_an_is_descriptor() {
        let ts = emit(
            "module x\npub type User = { id: string, age: number, admin?: bool, parent: User }\n",
        );
        assert!(ts.contains("export const User = {"), "{ts}");
        assert!(ts.contains("is(value: unknown): value is User {"), "{ts}");
        assert!(
            ts.contains("typeof (value as Record<string, unknown>).id === \"string\""),
            "{ts}"
        );
        assert!(
            ts.contains("typeof (value as Record<string, unknown>).age === \"number\""),
            "{ts}"
        );
        // Optional field: passes when its key is absent, and otherwise must
        // hold a `boolean`. Present is an own key, whatever it holds (D45), so
        // a key holding `null` or `undefined` fails here.
        assert!(
            ts.contains("(!Object.prototype.hasOwnProperty.call(value, \"admin\") || ((value as Record<string, unknown>).admin !== undefined && typeof (value as Record<string, unknown>).admin === \"boolean\"))"),
            "{ts}"
        );
        // Nested record field: recurses through the field type's descriptor
        // (G4), not a shallow presence check.
        assert!(
            ts.contains("User.__is((value as Record<string, unknown>).parent, __d + 1)"),
            "{ts}"
        );
    }

    #[test]
    fn record_field_map_is_structurally_validated() {
        // BUG-2: a `Record<K, V>` field must be checked for object-ness (and its
        // value type recursed over every entry), not merely presence-checked, so
        // a string can never bind where a `Record<string, number>` is required.
        let ts = emit("module x\npub type Config = { name: string, limits: Record<string, number> }\n");
        // No shallow `!== undefined` presence check for the Record field.
        assert!(
            !ts.contains("(value as Record<string, unknown>).limits !== undefined"),
            "Record field must not be presence-checked only: {ts}"
        );
        // Structural object guard plus a per-value recursion into `number`.
        assert!(
            ts.contains("typeof (value as Record<string, unknown>).limits === \"object\""),
            "{ts}"
        );
        assert!(
            ts.contains("!Array.isArray((value as Record<string, unknown>).limits)"),
            "{ts}"
        );
        assert!(
            ts.contains("Object.values((value as Record<string, unknown>).limits as Record<string, unknown>).every((__v: unknown) => typeof __v === \"number\")"),
            "{ts}"
        );
    }

    #[test]
    fn record_descriptor_parse_returns_a_real_result() {
        let ts = emit("module x\npub type User = { id: string }\n");
        // `parse` returns the prelude `Result` under its aliased type name, with
        // an `Issue[]` error (the documented `Result<T, Array<Issue>>` contract).
        assert!(
            ts.contains("parse(value: unknown): __GlyphResult<User, Issue[]> {"),
            "{ts}"
        );
        // It validates field by field, naming the offending field in the issue,
        // and it separates "absent" from "present but the wrong type".
        assert!(
            ts.contains("if ((value as Record<string, unknown>).id === undefined) {"),
            "{ts}"
        );
        assert!(
            ts.contains(
                "__issues.push({ path: [\"id\"], message: \"field `id` is required\", code: \"missing\" });"
            ),
            "{ts}"
        );
        assert!(
            ts.contains(
                "} else if (!(typeof (value as Record<string, unknown>).id === \"string\")) {"
            ),
            "{ts}"
        );
        assert!(
            ts.contains(
                "__issues.push({ path: [\"id\"], message: \"field `id` must be string\", code: \"type\" });"
            ),
            "{ts}"
        );
        // Both arms go through the prelude constructors, so the value carries
        // `map`/`map_err` and is assignable to a declared `Result`.
        assert!(
            ts.contains(
                "return __issues.length === 0 ? __glyph_ok(value as User) : __glyph_err(__issues);"
            ),
            "{ts}"
        );
        assert!(
            ts.contains(
                "return __glyph_err([{ path: [], message: \"expected User (an object)\", code: \"type\" }]);"
            ),
            "{ts}"
        );
        // An array is an object to `typeof`, so it is rejected by name rather
        // than answered with one misleading issue per declared field.
        assert!(
            ts.contains(
                "return __glyph_err([{ path: [], message: \"expected User (an object), got an array\", code: \"type\" }]);"
            ),
            "{ts}"
        );
        // No stale inlined wire format remains.
        assert!(!ts.contains("{ tag: \"Ok\", value: value as User }"), "{ts}");
        assert!(!ts.contains("value: \"expected User\""), "{ts}");
        // Exactly one aliased `std/result` import, carrying both constructors
        // and the type.
        assert!(
            ts.contains(
                "import { Ok as __glyph_ok, Err as __glyph_err, type Result as __GlyphResult } from \"./.glyph-runtime/std/result\";"
            ),
            "{ts}"
        );
        assert_eq!(ts.matches("from \"./.glyph-runtime/std/result\"").count(), 1, "{ts}");
    }

    /// A JSON `null` in an optional field is refused unless the field's type
    /// takes null (D45, G391).
    ///
    /// This pins the rule that replaced 0.1.68's "null is absence". That rule
    /// let `json.parse<Opts>("{\"timeout_ms\": null}")` return `Ok` holding a
    /// `null` the type said was a `number`, on every route, `is` included.
    /// Present now means an own key whatever it holds, so a key holding `null`
    /// is checked as a value of `T` and fails; `f?: Nullable<T>` is the
    /// spelling that takes it. A key holding `undefined` is refused always.
    #[test]
    fn an_optional_field_refuses_a_json_null_unless_its_type_is_nullable() {
        let ts = emit("module x\npub type P = { id: string, nick?: string }\n");
        assert!(
            !ts.contains("(value as Record<string, unknown>).nick !== null"),
            "null must no longer read as absence, got: {ts}"
        );
        assert!(
            ts.contains("Object.prototype.hasOwnProperty.call(value, \"nick\")"),
            "presence is an own-key test, got: {ts}"
        );
        assert!(
            ts.contains("\"field `nick` is null; declare it `nick?: Nullable<string>` to accept null\""),
            "a null names the spelling that accepts it, got: {ts}"
        );
        assert!(
            ts.contains("\"field `nick` is undefined; omit the key\""),
            "an undefined is refused, got: {ts}"
        );
        // A `Nullable` field takes null through its own check, with no
        // special case: the presence test is the same.
        let nullable = emit("module x\npub type P = { nick?: Nullable<string> }\n");
        assert!(
            nullable.contains("(!Object.prototype.hasOwnProperty.call(value, \"nick\") || ((value as Record<string, unknown>).nick !== undefined && ((value as Record<string, unknown>).nick === null || "),
            "{nullable}"
        );
        // And a required field is unaffected: null there is still a value of the
        // wrong type, not a licence to omit it.
        let req = emit("module x\npub type Q = { id: string }\n");
        assert!(
            req.contains("(value as Record<string, unknown>).id === undefined"),
            "a required field still reports missing on absence, got: {req}"
        );
    }

    /// The null issue names a declaration the reader can paste: an `Option`
    /// field's hint is `Nullable` of its inner type, since
    /// `Nullable<Option<T>>` is refused (E0227), and an inline record is
    /// written as source rather than as "an object".
    #[test]
    fn the_optional_null_issue_names_a_legal_declaration() {
        let ts = emit("module x\npub type P = { t?: Option<number>, o?: { a: string, b?: int } }\n");
        assert!(
            ts.contains("\"field `t` is null; declare it `t?: Nullable<number>` to accept null\""),
            "{ts}"
        );
        assert!(
            ts.contains("\"field `o` is null; declare it `o?: Nullable<{ a: string, b?: int }>` to accept null\""),
            "{ts}"
        );
    }

    #[test]
    fn optional_field_is_never_reported_as_missing() {
        // `f?: T` says absence is legal, so `parse` tests the value only when the
        // key is present and never emits the `"missing"` branch for it.
        //
        // Present means an own key, whatever it holds (D45): `undefined` in it
        // is refused first, and anything else must be a `T`, so a `null` fails
        // the `string` check and is reported as the optional-field rule.
        let ts = emit("module x\npub type P = { id: string, nick?: string }\n");
        assert!(
            ts.contains("if (Object.prototype.hasOwnProperty.call(value, \"nick\")) {"),
            "{ts}"
        );
        assert!(
            ts.contains("if ((value as Record<string, unknown>).nick === undefined) {"),
            "{ts}"
        );
        assert!(
            ts.contains("} else if (!(typeof (value as Record<string, unknown>).nick === \"string\")) {"),
            "{ts}"
        );
        assert!(
            !ts.contains("message: \"field `nick` is required\""),
            "{ts}"
        );
        // The required sibling still gets both branches.
        assert!(ts.contains("message: \"field `id` is required\""), "{ts}");
    }

    #[test]
    fn field_with_a_descriptor_delegates_and_prefixes_the_path() {
        // A field whose type has its own descriptor is validated by that type's
        // `parse`, and its issues arrive with the field name prepended to `path`.
        // That is what carries a refinement's constraint message out to the
        // caller instead of flattening it into one "wrong type" string.
        let ts = emit(
            "module x\npub type Password = string where value.length >= 8\npub type Signup = { password: Password }\n",
        );
        assert!(
            ts.contains("const __r0 = Password.__parse((value as Record<string, unknown>).password, __d + 1);"),
            "{ts}"
        );
        assert!(ts.contains("if (__r0.tag === \"Err\") {"), "{ts}");
        assert!(
            ts.contains(
                "__issues.push({ path: [\"password\", ...__i0.path], message: __i0.message, code: __i0.code });"
            ),
            "{ts}"
        );
        // The absent case is still distinguished from the failing one.
        assert!(
            ts.contains("message: \"field `password` is required\", code: \"missing\""),
            "{ts}"
        );
        // No collapsed message survives anywhere.
        assert!(!ts.contains("is missing or has the wrong type"), "{ts}");
    }

    #[test]
    fn leaf_typed_field_keeps_the_flat_check() {
        // The delegation is scoped: a leaf type, an unconstrained type parameter,
        // and an imported type have no descriptor to call, so they keep the
        // inline `field_value_check` and report `code: "type"`.
        let ts = emit("module x\npub type Box<T> = { item: T, label: string }\n");
        assert!(!ts.contains(".parse("), "{ts}");
        assert!(
            ts.contains("if (!(__is_T((value as Record<string, unknown>).item, __d + 1))) {"),
            "{ts}"
        );
        assert!(
            ts.contains("message: \"field `item` must be T\", code: \"type\""),
            "{ts}"
        );
    }

    #[test]
    fn try_and_a_descriptor_share_one_result_import() {
        // `?` binds `__glyph_err` and so does a descriptor's `parse`; a second
        // import line would redeclare it. One merged line covers both.
        let ts = emit(
            "module x\npub type User = { id: string }\nfn f(r: Result<int, string>) -> Result<int, string> {\n  let v = r?\n  return Ok(v)\n}\n",
        );
        assert_eq!(ts.matches("from \"./.glyph-runtime/std/result\";").count(), 2, "{ts}");
        assert!(
            ts.contains(
                "import { Ok as __glyph_ok, Err as __glyph_err, type Result as __GlyphResult } from \"./.glyph-runtime/std/result\";"
            ),
            "{ts}"
        );
        assert!(ts.matches("__glyph_err").count() > 1, "{ts}");
    }

    #[test]
    fn try_alone_still_imports_only_err() {
        let ts = emit(
            "module x\nfn f(r: Result<int, string>) -> Result<int, string> {\n  let v = r?\n  return Ok(v)\n}\n",
        );
        assert!(
            ts.contains("import { Err as __glyph_err } from \"./.glyph-runtime/std/result\";"),
            "{ts}"
        );
        assert!(!ts.contains("__glyph_ok"), "{ts}");
    }

    #[test]
    fn refinement_and_union_descriptors_parse_to_a_real_result() {
        let ts = emit("module x\npub type Amount = int where value >= 0\n");
        assert!(
            ts.contains("parse(value: unknown): __GlyphResult<Amount, Issue[]> {"),
            "{ts}"
        );
        assert!(ts.contains("? __glyph_ok(value as Amount)"), "{ts}");
        // A value that is not an `int` at all failed the base type, not the
        // refinement, and the message says so.
        assert!(
            ts.contains(
                "return __glyph_err([{ path: [], message: \"expected Amount (int)\", code: \"type\" }]);"
            ),
            "{ts}"
        );
        // The rejection names the constraint, base type and predicate as
        // written, so the message greps back to the declaration.
        assert!(
            ts.contains(
                ": __glyph_err([{ path: [], message: \"expected Amount (int where value >= 0)\", code: \"refinement\" }]);"
            ),
            "{ts}"
        );

        let ts = emit("module x\npub type Shape = | Circle(int) | Square(int)\n");
        assert!(
            ts.contains("parse(value: unknown): __GlyphResult<Shape, Issue[]> {"),
            "{ts}"
        );
        assert!(ts.contains("? __glyph_ok(value)"), "{ts}");
    }

    #[test]
    fn record_descriptor_emits_a_schema_member() {
        let ts = emit("module x\npub type User = { id: string }\n");
        // `T.schema` is a `Schema<T>` built by the prelude factory from both
        // halves of the descriptor, referenced by name in lazy closures since
        // `this` is not the descriptor object inside the object literal. The
        // deep `parse` is what gives `json.parse<T>` the same field paths
        // `T.parse` reports (G68); built from the guard alone the schema could
        // only answer yes or no and every failure read `expected User`.
        assert!(
            ts.contains(
                "schema: __glyph_schema<User>(\"User\", (v: unknown, d: number): v is User => User.__is(v, d), \
                 (v: unknown, d: number): __GlyphResult<User, Issue[]> => User.__parse(v, d)),"
            ),
            "{ts}"
        );
        // The module that emits a descriptor gets the aliased factory import.
        assert!(
            ts.contains("import { schema as __glyph_schema } from \"./.glyph-runtime/std/schema\";"),
            "{ts}"
        );
        // Its depth helpers come from the internal module no Glyph program can
        // import (D50), never from `std/schema`.
        assert!(
            ts.contains("import { MAX_DEPTH as __glyph_MAX_DEPTH, depth_issue as __glyph_depth_issue, depth_refused as __glyph_depth_refused, too_deep as __glyph_too_deep } from \"./.glyph-runtime/internal/depth\";"),
            "{ts}"
        );
    }

    /// G644 (D95). A module that binds its own `Issue` spells the prelude
    /// type `__GlyphIssue` at every place the emitter writes it, and the
    /// author's `Issue` keeps its name; a module that binds none is unchanged.
    #[test]
    fn a_module_with_its_own_issue_spells_the_prelude_one_glyph_issue() {
        let ts = emit(
            "module x\npub type Issue = { id: string }\npub type Ticket = { id: string }\npub type Box<T> = { item: T }\n",
        );
        for wanted in [
            "export type Issue = { id: string };",
            "parse(value: unknown): __GlyphResult<Ticket, __GlyphIssue[]> {",
            "__parse(value: unknown, __d: number): __GlyphResult<Issue, __GlyphIssue[]> {",
            "const __issues: __GlyphIssue[] = [];",
            "(v: unknown, d: number): __GlyphResult<Ticket, __GlyphIssue[]> => Ticket.__parse(v, d)),",
            "__GlyphResult<Box<T>, __GlyphIssue[]>",
        ] {
            assert!(ts.contains(wanted), "missing {wanted:?} in:\n{ts}");
        }
        assert!(!ts.contains(", Issue[]>"), "{ts}");
        assert!(!ts.contains(": Issue[]"), "{ts}");

        // Any binding of the name counts, an import and a type parameter of a
        // top-level `type` included, since the descriptor is written in its
        // scope.
        for src in [
            "module x\nimport std/schema { Issue }\npub type Ticket = { id: string }\npub fn f(i: Issue) -> string { return i.message }\n",
            "module x\npub type Box<Issue> = { item: Issue }\n",
            "module x\ntype Kind =\n  | Issue(string)\n  | Other\npub type Ticket = { id: string, k: Kind }\n",
        ] {
            let ts = emit(src);
            assert!(ts.contains("__GlyphIssue[]"), "{src}:\n{ts}");
            assert!(!ts.contains(", Issue[]>"), "{src}:\n{ts}");
        }

        // No `Issue` of its own: the output is what it always was.
        let ts = emit("module x\npub type Ticket = { id: string }\n");
        assert!(ts.contains("__GlyphResult<Ticket, Issue[]>"), "{ts}");
        assert!(ts.contains("const __issues: Issue[] = [];"), "{ts}");
        assert!(!ts.contains("__GlyphIssue"), "{ts}");
    }

    #[test]
    fn parse_does_not_shadow_a_record_named_value() {
        // A record literally named `value` collides with the `parse`/`is`
        // parameter. `parse` validates fields directly against the `value`
        // parameter and never calls the descriptor by name, so no shadow arises.
        let ts = emit("module x\npub type value = { id: string }\n");
        assert!(ts.contains("const __issues: Issue[] = [];"), "{ts}");
        assert!(
            ts.contains("(value as Record<string, unknown>).id"),
            "{ts}"
        );
        assert!(!ts.contains("value.is(value)"), "{ts}");
        // The public entries call the internal check by the descriptor's
        // name, so their parameter steps aside for it (D50).
        assert!(ts.contains("is(__value: unknown): __value is value {"), "{ts}");
        assert!(ts.contains("return value.__is(__value, 1);"), "{ts}");
        assert!(ts.contains("return value.__parse(__value, 1);"), "{ts}");
        assert!(!ts.contains("value.__is(value"), "{ts}");
        assert!(!ts.contains("value.__parse(value"), "{ts}");
    }

    #[test]
    fn primitive_alias_gets_no_descriptor() {
        let ts = emit("module x\npub type Sku = string\n");
        assert!(ts.contains("export type Sku = string;"), "{ts}");
        assert!(!ts.contains("export const Sku"), "{ts}");
    }

    /// D50. The emitter reads its own `MAX_DEPTH` only to leave out a
    /// comparison that cannot fail; the contract is the runtime's constant,
    /// which every emitted check names. The two must agree, and the number
    /// itself must never be written into a check, or a change to the runtime
    /// would leave old literals behind.
    #[test]
    fn the_depth_limit_is_the_runtimes_constant_by_name() {
        let depth = include_str!("../../../runtime/internal/depth.ts");
        assert!(
            depth.contains(&format!("export const MAX_DEPTH = {MAX_DEPTH};")),
            "the emitter's MAX_DEPTH ({MAX_DEPTH}) is not the runtime's"
        );
        let ts = emit(
            "module x
pub type Tree = { n: int, kids: Array<Tree>, tag: Option<Tree>, m: Record<string, Tree> }
             pub type S = | Leaf(int) | Wrap(S)
pub type Box<T> = { v: T, kids: Array<Box<T>> }
",
        );
        assert!(ts.contains("__d <= __glyph_MAX_DEPTH || __glyph_too_deep()"), "{ts}");
        assert!(!ts.contains(&MAX_DEPTH.to_string()), "the limit is written as a number: {ts}");
    }

    /// A recursive record's element walk hands `every_at` its own `__is`, not
    /// a lambda around it: a lambda there was allocated on every call of the
    /// check, once per node of a tree, and cost more than the guards (record
    /// 122). A generic parameter's checker is passed the same way, and a
    /// generic descriptor applied to checkers keeps one lambda per container.
    #[test]
    fn a_recursive_walk_passes_the_descriptors_own_check() {
        let ts = emit("module x\npub type Tree = { n: int, kids: Array<Tree>, m: Record<string, Tree> }\n");
        assert!(
            ts.contains("__glyph_every_at((value as Record<string, unknown>).kids as ReadonlyArray<unknown>, __d + 2, Tree.__is)"),
            "{ts}"
        );
        assert!(
            ts.contains("__glyph_every_at(Object.values((value as Record<string, unknown>).m as Record<string, unknown>), __d + 2, Tree.__is)"),
            "{ts}"
        );
        // The one lambda left is `schema`'s, built once when the module loads
        // because the descriptor is not initialised inside its own literal.
        assert_eq!(ts.matches("=> Tree.__is(").count(), 1, "{ts}");
        assert!(ts.contains("(v: unknown, d: number): v is Tree => Tree.__is(v, d)"), "{ts}");
        let ts = emit("module x\npub type Box<T> = { v: Array<T>, kids: Array<Box<T>> }\n");
        assert!(ts.contains("(value as Record<string, unknown>).v as ReadonlyArray<unknown>, __d + 2, __is_T)"), "{ts}");
        assert!(ts.contains("(__e: unknown, __pd: number) => Box.__is(__e, __pd, __is_T))"), "{ts}");
        assert!(!ts.contains("=> __is_T("), "{ts}");
    }

    #[test]
    fn generic_record_emits_a_checker_threaded_descriptor() {
        // A generic record now emits a descriptor whose `is`/`parse` take one
        // runtime checker per type parameter, and a `T`-typed field is validated
        // with that checker (not presence). It omits the `schema` member.
        let ts = emit("module x\npub type Box<T> = { value: T }\n");
        assert!(ts.contains("export type Box<T> = { value: T };"), "{ts}");
        assert!(ts.contains("export const Box = {"), "{ts}");
        assert!(
            ts.contains("is<T>(value: unknown, __is_T: (v: unknown, depth: number) => boolean): value is Box<T> {"),
            "{ts}"
        );
        assert!(
            ts.contains("parse<T>(value: unknown, __is_T: (v: unknown, depth: number) => boolean):"),
            "{ts}"
        );
        // The `value: T` field is validated by the threaded checker, in both the
        // `is` guard and `parse`'s per-field issue check.
        assert!(
            ts.contains("__is_T((value as Record<string, unknown>).value, __d + 1)"),
            "T-typed field uses the checker: {ts}"
        );
        assert!(
            ts.contains("__issues.push({ path: [\"value\"], message:"),
            "generic parse names the offending field: {ts}"
        );
        // No `schema` member for a generic descriptor.
        assert!(!ts.contains("schema: __glyph_schema<Box"), "{ts}");
    }

    #[test]
    fn generic_descriptor_parse_call_threads_a_checker() {
        // `Box.parse<User>(v)` appends a checker synthesized from `User`.
        let ts = emit(
            "module x\npub type User = { name: string }\npub type Box<T> = { value: T }\npub fn f(v: unknown) -> string {\n  return match Box.parse<User>(v) {\n    Ok(_) => \"ok\",\n    Err(_) => \"no\",\n  }\n}\n",
        );
        assert!(
            ts.contains("Box.parse<User>(v, User.__is)"),
            "{ts}"
        );
    }

    #[test]
    fn imported_generic_descriptor_parse_call_threads_a_checker() {
        // `Box.parse<User>(v)` where `Box` is imported from another module still
        // appends the checker: the arity resolves through the import's
        // `ImportNamed` symbol and the declaring module's declaration, not just
        // a module-local scan (which sees the import as arity 0 and would drop
        // it).
        let (module, resolved, types, prelude) = pipeline(
            "module app\nimport boxmod { Box }\npub type User = { name: string }\npub fn f(v: unknown) -> string {\n  return match Box.parse<User>(v) {\n    Ok(_) => \"ok\",\n    Err(_) => \"no\",\n  }\n}\n",
        );
        let boxmod = "module boxmod\npub type Box<T> = { value: T }\n";
        let siblings = Siblings::new(&[("boxmod", boxmod)]);
        // The project tables hold `boxmod`'s walk of its generic, as
        // `ProjectTables` records it: `Box.parse<User>` judges `Box`'s own
        // fields by that walk (G347, G350), and a generic with no recorded
        // walk is refused. `Box`'s one field is its type parameter, so the
        // walk has no step.
        let walks = DescriptorWalks {
            walks: Default::default(),
            generics: std::collections::BTreeMap::from([(
                ("boxmod".to_string(), "Box".to_string()),
                GenericWalk { params: vec!["T".to_string()], steps: Vec::new(), key_params: Vec::new() },
            )]),
        };
        let ctx = EmitContext {
            module_path: "app",
            project_modules: &EMPTY_MODULES,
            plain_descriptors: &EMPTY_DESCRIPTORS,
            descriptorless_aliases: &EMPTY_ALIASES,
            decls: &siblings,
            descriptor_walks: &walks,
            sibling_names: &EMPTY_SIBLING_NAMES,
        };
        let ts = emit_module(&module, &resolved, &types, &prelude, ctx).expect("emit failed");
        assert!(
            ts.contains("Box.parse<User>(v, User.__is)"),
            "{ts}"
        );
    }

    #[test]
    fn is_pattern_on_a_generic_descriptor_threads_a_checker() {
        // `is Box<User>` narrows via `Box.is<User>(m, checker)`.
        let ts = emit(
            "module x\npub type User = { name: string }\npub type Box<T> = { value: T }\npub fn f(v: unknown) -> string {\n  return match v {\n    is Box<User> => \"box\",\n    else => \"no\",\n  }\n}\n",
        );
        assert!(
            ts.contains("Box.is<User>(") && ts.contains("User.__is"),
            "{ts}"
        );
    }

    #[test]
    fn function_typed_field_is_checked_by_typeof_function() {
        // A function-typed field is validated by `typeof === "function"`, not
        // the old presence-only `!== undefined` (which let `run: 5` pass).
        let ts = emit("module x\npub type Handler = { run: fn(x: number) -> number }\n");
        assert!(
            ts.contains("typeof (value as Record<string, unknown>).run === \"function\""),
            "{ts}"
        );
        assert!(
            !ts.contains(".run !== undefined"),
            "function field must not be presence-only: {ts}"
        );
    }

    #[test]
    fn imports_three_forms() {
        let ts = emit(
            "module x\nimport std/result { Ok, Err }\nimport std/io\nimport std/http as h\npub fn noop() -> void { return void }\n",
        );
        assert!(ts.contains("import { Ok, Err } from \"./.glyph-runtime/std/result\";"), "{ts}");
        assert!(ts.contains("import * as io from \"./.glyph-runtime/std/io\";"), "{ts}");
        assert!(ts.contains("import * as h from \"./.glyph-runtime/std/http\";"), "{ts}");
    }

    #[test]
    fn loop_for_and_array_object() {
        let ts = emit(
            "module x\npub fn f(xs: Array<number>) -> void {\n  for x in xs {\n    log(x)\n  }\n  let o = { a: 1, b: 2 }\n  return void\n}\n",
        );
        assert!(ts.contains("for (const x of xs) {"), "{ts}");
        assert!(ts.contains("let o = { a: 1, b: 2 };"), "{ts}");
        assert!(ts.contains("return undefined;"), "{ts}");
    }

    #[test]
    fn break_inside_match_inside_loop_is_labeled() {
        // G2: a `break`/`continue` buried in a `match` (a `switch`) must target
        // the loop, not the switch — otherwise the loop spins forever. The loop
        // is labeled and the jumps carry the label.
        let ts = emit(
            "module x\npub fn f(c: bool) -> void {\n  loop {\n    match c {\n      true => break,\n      false => continue,\n    }\n  }\n  return void\n}\n",
        );
        assert!(ts.contains("__loop0: while (true) {"), "{ts}");
        assert!(ts.contains("break __loop0;"), "{ts}");
        assert!(ts.contains("continue __loop0;"), "{ts}");
    }

    #[test]
    fn break_directly_in_loop_body_is_not_labeled() {
        // A `break` directly in the loop body (not inside a `match`) breaks the
        // loop already, so no label is emitted.
        let ts = emit(
            "module x\npub fn f() -> void {\n  loop {\n    log(1)\n    break\n  }\n  return void\n}\n",
        );
        assert!(ts.contains("while (true) {"), "{ts}");
        assert!(!ts.contains("__loop"), "should not label a plain loop:\n{ts}");
        assert!(ts.contains("break;"), "{ts}");
    }

    #[test]
    fn break_in_match_in_for_loop_labels_the_for() {
        // The same applies to `for` loops.
        let ts = emit(
            "module x\npub fn f(xs: Array<bool>) -> void {\n  for c in xs {\n    match c {\n      true => break,\n      false => log(0),\n    }\n  }\n  return void\n}\n",
        );
        assert!(ts.contains("__loop0: for (const c of xs) {"), "{ts}");
        assert!(ts.contains("break __loop0;"), "{ts}");
    }

    #[test]
    fn relative_specifier_handles_nesting() {
        // Same directory.
        assert_eq!(relative_specifier("a", "b"), "./b");
        assert_eq!(relative_specifier("sub/a", "sub/b"), "./b");
        // Into a subdirectory.
        assert_eq!(relative_specifier("a", "sub/b"), "./sub/b");
        // Up and over.
        assert_eq!(relative_specifier("sub/a", "top"), "../top");
        assert_eq!(relative_specifier("x/y/a", "x/z/b"), "../z/b");
        assert_eq!(relative_specifier("x/y/a", "top"), "../../top");
    }

    #[test]
    fn project_sibling_import_emits_a_relative_specifier() {
        // A project module import becomes a relative specifier; `std/*` stays
        // bare (tsconfig-mapped) and an unknown module stays bare (external npm).
        let (module, resolved, types, prelude) = pipeline(
            "module a\nimport helpers { greet }\nimport std/io\npub fn f() -> void {\n  return void\n}\n",
        );
        let mut project = std::collections::BTreeSet::new();
        project.insert("a".to_string());
        project.insert("helpers".to_string());
        let ctx = EmitContext {
            module_path: "a",
            project_modules: &project,
            plain_descriptors: &EMPTY_DESCRIPTORS,
            descriptorless_aliases: &EMPTY_ALIASES,
            decls: &NoDecls,
            descriptor_walks: &EMPTY_WALKS,
            sibling_names: &EMPTY_SIBLING_NAMES,
        };
        let ts = emit_module(&module, &resolved, &types, &prelude, ctx).expect("emit");
        assert!(ts.contains("from \"./helpers\""), "{ts}");
        assert!(ts.contains("from \"./.glyph-runtime/std/io\""), "{ts}");
    }

    #[test]
    fn project_tables_build_the_context_every_surface_emits_with() {
        // The project scan has one implementation, so two surfaces cannot end
        // up emitting different TypeScript from the same module. Each assert
        // below is a fact about `palette.glyph` that `main.glyph` alone does
        // not carry, and each was a separately hand-rolled table before.
        let palette =
            glyph_parser::parse("module palette\n\npub type Colour = \"red\" | \"blue\"\n")
                .expect("parse failed");
        let (module, resolved, types, prelude) = pipeline(
            "module main\nimport palette { Colour }\n\npub type Row = {\n  kind: Colour,\n  label: string,\n}\n",
        );
        let tables = ProjectTables::from_modules(
            [
                ProjectModule { module_path: "palette", ast: Some(&palette), checked: None },
                ProjectModule {
                    module_path: "main",
                    ast: Some(&module),
                    checked: Some(CheckedModule {
                        resolved: &resolved,
                        types: &types,
                        decls: &NoDecls,
                    }),
                },
            ],
            &prelude,
        );
        let ts = emit_module(&module, &resolved, &types, &prelude, tables.emit_context("main", &NoDecls))
            .expect("emit failed");
        assert!(
            ts.contains("import { type Colour } from \"./palette\";"),
            "sibling import is relative, and type-only because Colour has no descriptor: {ts}"
        );
        assert!(
            ts.contains("(value as Record<string, unknown>).kind === \"red\""),
            "an imported string-literal union keeps its membership check: {ts}"
        );
        assert!(
            !ts.contains("(value as Record<string, unknown>).kind !== undefined"),
            "no presence floor for an imported literal union: {ts}"
        );
        assert!(
            tables.is_imported_anywhere("palette"),
            "the scan records that some module reaches for `palette`"
        );
        assert!(
            !tables.is_imported_anywhere("main"),
            "nothing imports `main`"
        );
    }

    #[test]
    fn a_module_that_did_not_parse_is_still_a_module_of_the_project() {
        // Whether `b` is a module of this project is a fact about the file
        // tree. Reading it off "did `b.glyph` parse" instead means a syntax
        // error in one file silently changes the TypeScript emitted for a
        // different file that imports it, from `./b` to a bare `b` that
        // resolves against node_modules.
        let (module, resolved, types, prelude) =
            pipeline("module a\nimport b { T }\npub type Row = {\n  t: T,\n}\n");
        let tables = ProjectTables::from_modules(
            [
                ProjectModule {
                    module_path: "a",
                    ast: Some(&module),
                    checked: Some(CheckedModule {
                        resolved: &resolved,
                        types: &types,
                        decls: &NoDecls,
                    }),
                },
                ProjectModule { module_path: "b", ast: None, checked: None },
            ],
            &prelude,
        );
        assert!(
            tables.project_modules().contains("b"),
            "a module that failed to parse is still in the project: {:?}",
            tables.project_modules()
        );
        let ts = emit_module(&module, &resolved, &types, &prelude, tables.emit_context("a", &NoDecls))
            .expect("emit failed");
        assert!(
            ts.contains("from \"./b\""),
            "the import of an unparseable sibling stays a sibling: {ts}"
        );
    }

    #[test]
    fn record_descriptor_recurses_into_nested_fields() {
        // G4: the `is` guard validates nested records (via `T.is`), array
        // elements (via `.every`), and option payloads (by tag + value type),
        // not just one level.
        let ts = emit(
            "module x\npub type Item = { name: string }\npub type Bag = { items: Array<Item>, note: Option<string> }\npub fn f(b: Bag) -> number {\n  return 0\n}\n",
        );
        assert!(
            ts.contains("__glyph_every_at((value as Record<string, unknown>).items as ReadonlyArray<unknown>, __d + 2, Item.__is)"),
            "{ts}"
        );
        assert!(ts.contains("Array.isArray("), "{ts}");
        // Option<string> payload validated by tag and value type.
        assert!(ts.contains(".tag === \"Some\""), "{ts}");
        assert!(ts.contains(".value === \"string\""), "{ts}");
    }

    #[test]
    fn inline_record_field_descriptor_recurses() {
        // A field typed as an inline record validates its nested fields, not
        // just presence (review finding #11).
        let ts = emit(
            "module x\npub type Shape = { name: string, origin: { x: number, y: number } }\npub fn f(s: Shape) -> number {\n  return 0\n}\n",
        );
        assert!(
            ts.contains("typeof ((value as Record<string, unknown>).origin as Record<string, unknown>).x === \"number\""),
            "{ts}"
        );
    }

    #[test]
    fn json_parse_array_routes_through_schema_array() {
        // `json.parse<Array<T>>` validates via `T.schema.array()` (review #12).
        let ts = emit(
            "module x\nimport std/json\npub type User = { name: string }\npub fn load(text: string) -> Result<Array<User>, Array<Issue>> {\n  return json.parse<Array<User>>(text)\n}\n",
        );
        assert!(ts.contains("json.parse_with(text, User.schema.array())"), "{ts}");
    }

    #[test]
    fn json_parse_with_descriptor_routes_through_schema() {
        // G3: `json.parse<T>(text)` for a type with a descriptor validates via
        // `T.schema`.
        let ts = emit(
            "module x\nimport std/json\npub type User = { name: string }\npub fn load(text: string) -> Result<User, Array<Issue>> {\n  return json.parse<User>(text)\n}\npub fn loose(text: string) -> Result<number, Array<Issue>> {\n  return json.parse<number>(text)\n}\n",
        );
        assert!(ts.contains("json.parse_with(text, User.schema)"), "{ts}");
        // A primitive validates too, as every written `T` does that a check can
        // be built for (the rest still cast until 0.1.133, G297).
        assert!(ts.contains("json.parse_with(text, __glyph_schema<number>("), "{ts}");
    }

    /// `json.parse<T>` never casts. A container of `unknown` has a complete
    /// check, its shape, so it validates rather than handing back whatever
    /// the text held under a type that says "array". A `T` with no runtime
    /// check at all (a type parameter, an `extern_ts` type) is refused, where
    /// it used to lower to the casting `parse<T>` and return `Ok` on any
    /// document: a caller branching on that `Ok` would then index a number as
    /// an array, with every build green.
    #[test]
    fn json_parse_checks_a_container_of_unknown_and_refuses_a_type_with_no_check() {
        let ts = emit(
            "module x\nimport std/json\n\
             pub fn arr(text: string) -> Result<Array<unknown>, Array<Issue>> {\n  return json.parse<Array<unknown>>(text)\n}\n\
             pub fn rec(text: string) -> Result<Record<string, unknown>, Array<Issue>> {\n  return json.parse<Record<string, unknown>>(text)\n}\n",
        );
        assert!(
            ts.contains("json.parse_with(text, __glyph_schema<Array<unknown>>(\"Array<unknown>\", (__x: unknown, __d: number): __x is Array<unknown> => Array.isArray(__x) && (__d <= __glyph_MAX_DEPTH || __glyph_too_deep())"),
            "an `Array<unknown>` is checked by being an array: {ts}"
        );
        assert!(
            ts.contains("json.parse_with(text, __glyph_schema<Record<string, unknown>>("),
            "a `Record<string, unknown>` is checked by being an object: {ts}"
        );
        assert!(!ts.contains("json.parse<"), "nothing is left to the casting read: {ts}");

        for src in [
            "module x\nimport std/json\nfn read<T>(body: string) -> Result<T, Array<Issue>> {\n  return json.parse<T>(body)\n}\n",
            "module x\nimport std/json { parse }\nfn read<T>(body: string) -> Result<T, Array<Issue>> {\n  return parse<T>(body)\n}\n",
            "module x\nimport std/json\ntype Handle = extern_ts(\"{ fd: number }\")\npub fn h(body: string) -> Result<Handle, Array<Issue>> {\n  return json.parse<Handle>(body)\n}\n",
            "module x\nimport std/json { parse }\ntype Handle = extern_ts(\"{ fd: number }\")\npub fn h(body: string) -> Result<Handle, Array<Issue>> {\n  return parse<Handle>(body)\n}\n",
        ] {
            let err = emit_err(src);
            assert_eq!(err.code(), "E0304", "{src}\n{err:?}");
        }
    }

    #[test]
    fn prelude_values_used_without_import_are_auto_imported() {
        // G7: a module that uses prelude `Ok`/`Result`/`None`/`Option` without an
        // explicit import still needs the runtime `import` in the emitted TS.
        let ts = emit(
            "module x\npub fn f(n: number) -> Result<number, string> {\n  return Ok(n)\n}\npub fn g() -> Option<number> {\n  return None\n}\n",
        );
        // `Result` and `Option` carry the inline `type` modifier: the runtime
        // declares them with `export type`, so without it the name survives type
        // stripping and the import fails to link (G114). The constructors are
        // real values and stay bare.
        assert!(ts.contains("import { Ok, type Result } from \"./.glyph-runtime/std/result\";"), "{ts}");
        assert!(ts.contains("import { None, type Option } from \"./.glyph-runtime/std/option\";"), "{ts}");
    }

    #[test]
    fn explicitly_imported_prelude_values_are_not_double_imported() {
        // The explicit import resolves to a module symbol, not the prelude, so
        // no second generated import is injected.
        let ts = emit(
            "module x\nimport std/result { Result, Ok }\npub fn f(n: number) -> Result<number, string> {\n  return Ok(n)\n}\n",
        );
        // Exactly one import line mentioning std/result (the user's), no injected one.
        assert_eq!(ts.matches("from \"./.glyph-runtime/std/result\"").count(), 1, "{ts}");
    }

    #[test]
    fn await_on_a_method_chain_awaits_the_head_call() {
        // Glyph async is colorless: `await load().map_err(id)` must await the
        // async call `load()`, not the whole chain, so the chained `.map_err`
        // runs on the awaited `Result` and not on a `Promise`.
        let ts = emit(
            "module x\npub async fn load() -> Result<number, string> { return Ok(0) }\npub fn id(e: string) -> string { return e }\npub async fn run() -> Result<number, string> {\n  let r = await load().map_err(id)\n  return r\n}\n",
        );
        assert!(ts.contains("(await load()).map_err(id)"), "{ts}");
        assert!(!ts.contains("(await load().map_err"), "{ts}");
    }

    #[test]
    fn plain_await_of_a_call_is_unchanged() {
        // A bare `await f()` still awaits the call directly.
        let ts = emit(
            "module x\npub async fn f() -> number { return 1 }\npub async fn run() -> number {\n  return await f()\n}\n",
        );
        assert!(ts.contains("return (await f());"), "{ts}");
    }

    #[test]
    fn await_on_a_fluent_value_chain_awaits_the_whole_chain() {
        // The inverse of the Result idiom: a fluent API whose synchronous call
        // (`find`) precedes the async terminal (`to_array`). `cursor` is a value,
        // not a namespace, so the whole chain is awaited (JS semantics), not the
        // inner `find`. Awaiting `find` would leave a `Promise` for `to_array`.
        let ts = emit(
            "module x\npub async fn run(cursor: unknown) -> void {\n  let docs = await cursor.find(0).to_array()\n  return void\n}\n",
        );
        assert!(
            ts.contains("(await cursor.find(0).to_array())"),
            "fluent chain awaits the whole chain: {ts}"
        );
        assert!(!ts.contains("(await cursor.find(0)).to_array"), "{ts}");
    }

    #[test]
    fn await_on_a_namespaced_call_chain_still_awaits_the_head() {
        // A namespaced function call (`http.get(...)`) is the async head, like a
        // bare function call, so a trailing sync combinator still runs on the
        // awaited value: awaits `http.get`, not the whole chain.
        let ts = emit(
            "module x\nimport std/http\npub fn id(e: string) -> string { return e }\npub async fn run() -> void {\n  let r = await http.get(\"u\").map_err(id)\n  return void\n}\n",
        );
        assert!(ts.contains("(await http.get(\"u\")).map_err(id)"), "{ts}");
    }

    #[test]
    fn async_fn_type_emits_a_promise_returning_function_type() {
        // D40: `async fn() -> T` is the type of an async thunk. Without it the
        // only spellable type was `fn() -> T`, which an async value does not fit.
        let ts = emit(
            "module x\npub type Fetched = { url: string }\npub fn task_for(u: string) -> async fn() -> Fetched {\n  return async fn() -> Fetched { return { url: u } }\n}\n",
        );
        assert!(ts.contains("() => Promise<Fetched>"), "{ts}");
    }

    #[test]
    fn async_fn_type_without_a_return_promises_void() {
        let ts = emit(
            "module x\npub fn f(cb: async fn(string)) -> void {\n  return void\n}\n",
        );
        assert!(ts.contains("(a0: string) => Promise<void>"), "{ts}");
    }

    #[test]
    fn plain_fn_type_still_emits_a_bare_return() {
        // The flag defaults to false, so no existing function type changed.
        let ts = emit("module x\npub fn f(cb: fn(string) -> number) -> void {\n  return void\n}\n");
        assert!(ts.contains("(a0: string) => number"), "{ts}");
        assert!(!ts.contains("Promise"), "{ts}");
    }

    #[test]
    fn a_for_over_a_direct_array_range_lowers_to_a_counting_loop() {
        // `array.range(n)` builds an n-element array, so the idiom that reads
        // like a counting loop allocated one per execution and was the slowest
        // of the three ways to scan: 168 ms against `array.filter`'s 72 and a
        // direct `for c in cells`'s 40, over an 81-element scan. It lowers to a
        // counting `for` now, which allocates nothing (G117).
        let ts = emit(
            "module m\n\
             import std/array\n\
             import std/io\n\
             pub fn f(xs: Array<string>) -> void {\n\
             \x20 for i in array.range(array.len(xs)) { io.println(xs[i]) }\n\
             }\n",
        );
        assert!(
            ts.contains("for (let __i0 = 0, __end1 = array.len(xs); __i0 < __end1; __i0++) {\n    const i = __i0;\n"),
            "a direct `array.range` must count, not walk an array; got:\n{ts}"
        );
        assert!(!ts.contains("of array.range("), "got:\n{ts}");
        // The bound is evaluated once, in the initializer, not per iteration.
        assert!(
            ts.matches("array.len(xs)").count() == 1,
            "the bound must be hoisted, not re-evaluated each step; got:\n{ts}"
        );

        // The bound of an inner loop reads the outer loop's `i`, so nothing in
        // the header may declare one, and it is truncated as `range` does. The
        // loop variable is a `const`, as in a `for...of`; a `let` of its name
        // in the body still shadows it.
        let ts = emit(
            "module m\n\
             import std/array\n\
             pub fn f(end0: number) -> number {\n\
             \x20 let n = 0\n\
             \x20 for i in array.range(end0 / 2) {\n\
             \x20   for i in array.range(i + 1) { mut n = n + 1 }\n\
             \x20 }\n\
             \x20 for i in array.range(3) {\n\
             \x20   let i = 7\n\
             \x20   mut n = n + i\n\
             \x20 }\n\
             \x20 return n\n\
             }\n",
        );
        assert!(ts.contains("__end1 = Math.trunc((end0 / 2));"), "got:\n{ts}");
        assert!(
            ts.contains("__end3 = Math.trunc((i + 1)); __i2 < __end3; __i2++) {\n      const i = __i2;\n"),
            "got:\n{ts}"
        );
        assert!(ts.contains("    const i = __i4;\n    {\n      let i = 7;\n"), "got:\n{ts}");
    }

    #[test]
    fn a_range_that_is_not_iterated_directly_stays_an_array() {
        // Bound to a `let` it is a real array that something else may hold, so
        // the loop keeps walking it. Only the direct call is a counting loop.
        let ts = emit(
            "module m\n\
             import std/array\n\
             import std/io\n\
             pub fn f() -> void {\n\
             \x20 let ns = array.range(3)\n\
             \x20 for i in ns { io.println(number.to_string(i)) }\n\
             }\n",
        );
        assert!(ts.contains("for (const i of ns)"), "got:\n{ts}");
        assert!(!ts.contains("i++"), "got:\n{ts}");
    }

    #[test]
    fn range_from_counts_between_its_two_bounds() {
        let ts = emit(
            "module m\n\
             import std/array\n\
             import std/io\n\
             pub fn f() -> void {\n\
             \x20 for i in array.range_from(2, 7) { io.println(number.to_string(i)) }\n\
             }\n",
        );
        assert!(
            ts.contains("for (let __i0 = 2, __end1 = 7; __i0 < __end1; __i0++) {\n    const i = __i0;\n"),
            "got:\n{ts}"
        );
    }

    #[test]
    fn a_type_only_stdlib_import_carries_the_inline_type_modifier() {
        // `Option` is `export type` in the runtime, so it has no runtime
        // binding. Emitted bare, `tsc` elides it and the build is green, while
        // a type *stripper* leaves it and the import fails to link against a
        // module with no such export (G114). The inline modifier is the
        // spelling a tool with no type information can act on.
        //
        // A Glyph-declared type is not affected and must not be marked: it
        // emits a runtime descriptor `const` under its own name.
        let ts = emit(
            "module m\n\
             import std/option { Option, Some, None }\n\
             pub fn first(xs: Array<string>) -> Option<string> {\n\
             \x20 return match xs { [] => None, [h, ..._r] => Some(h), }\n\
             }\n",
        );
        assert!(
            ts.contains("import { type Option, Some, None } from \"./.glyph-runtime/std/option\";"),
            "the type-only name must carry `type`, the value names must not; got:\n{ts}"
        );
    }

    #[test]
    fn only_the_standard_library_needs_the_type_modifier() {
        // A Glyph-declared type ships a runtime descriptor `const` under its own
        // name, so an import of it has a real binding and must NOT be marked:
        // marking it would elide the import and lose `Point.parse`. Only the
        // hand-written standard library has names with no value behind them,
        // which is why the table is scoped to `std/*`.
        assert!(glyph_resolver::is_stdlib_type_only("std/option", "Option"));
        assert!(glyph_resolver::is_stdlib_type_only("std/result", "Result"));
        assert!(!glyph_resolver::is_stdlib_type_only("std/option", "Some"));
        assert!(!glyph_resolver::is_stdlib_type_only("std/array", "map"));
        // A project module, whatever the name.
        assert!(!glyph_resolver::is_stdlib_type_only("shapes", "Point"));
        assert!(!glyph_resolver::is_stdlib_type_only("shapes", "Option"));
    }

    #[test]
    fn a_default_import_emits_the_form_tsc_demands_for_a_callable_package() {
        // A CommonJS package whose export *is* a function (`module.exports = f`,
        // `export = f` in its `.d.ts`) has nothing else to import. Every other
        // import kind emits a named or namespace import, which `tsc` answers
        // with TS2595 "can only be imported by using a default import" or leaves
        // uncallable. express, lodash, debug, chalk@4 and most of the pre-ESM
        // registry are exactly this shape.
        let ts = emit(
            "module m\n\
             import express { default as express }\n\
             pub fn make() -> unknown { return express() }\n",
        );
        assert!(
            ts.contains("import express from \"express\";"),
            "a default import must emit a default import; got:\n{ts}"
        );
        assert!(
            !ts.contains("import { express }") && !ts.contains("import * as express"),
            "neither of the forms tsc rejects; got:\n{ts}"
        );
    }

    /// A declared `unknown` iterand has no settled shape any more than an
    /// untyped one: the value may be an array, and the record form bound a
    /// string index, so `i + 1` gave `"01"`. It defers to the run time.
    /// A read is the direct `c[k]` with its key checked (G576), so `tsc`
    /// judges and types it as the direct read. A plain name is repeated; it
    /// is read twice before the key runs, which is one value.
    #[test]
    fn a_read_of_a_name_checks_the_key_in_place() {
        let ts = emit(
            "module m\n\
             fn f(rs: Record<string, unknown>, v: Array<string>) -> unknown {\n\
             \x20 let a = rs[1]\n\
             \x20 return v[\"0\"]\n\
             }\n",
        );
        assert!(ts.contains("let a = rs[__glyph_key(rs, 1)];"), "got:\n{ts}");
        assert!(ts.contains("return v[__glyph_key(v, \"0\")];"), "got:\n{ts}");
        assert!(!ts.contains("__glyph_index"), "got:\n{ts}");
    }

    /// G578: an index after a `?.` link keeps the chain going, so a held
    /// container that is `undefined` short-circuits the read.
    #[test]
    fn an_index_after_an_optional_link_keeps_the_chain() {
        let ts = emit(
            "module m\n\
             type Inner = { xs: Array<number> }\n\
             type Outer = { inner: Nullable<Inner> }\n\
             fn first(o: Outer, b: Inner) -> number {\n\
             \x20 let y = b.xs[0]\n\
             \x20 return o.inner?.xs[0] ?? y\n\
             }\n",
        );
        assert!(ts.contains("return ((__glyph$held = o.inner?.xs)?.[__glyph_key(__glyph$held, 0)] ?? y);")
            || ts.contains("return (__glyph$held = o.inner?.xs)?.[__glyph_key(__glyph$held, 0)] ?? y;"), "got:\n{ts}");
        assert!(ts.contains("let y = (__glyph$held = b.xs)[__glyph_key(__glyph$held, 0)];"), "got:\n{ts}");
    }

    /// G343: a lambda called where it is written is parenthesized, so
    /// `tsc` reads a call (`() => {...}()` is TS1005).
    #[test]
    fn a_lambda_called_where_it_is_written_is_parenthesized() {
        let ts = emit(
            "module m\n\
             fn f() -> int {\n\
             \x20 let b = fn(x: int) -> int { x + 1 }(2)\n\
             \x20 return b\n\
             }\n",
        );
        assert!(ts.contains("let b = ((x: number): number => {"), "got:\n{ts}");
        assert!(ts.contains("})(2);"), "got:\n{ts}");
    }

    /// Any other container is held before its key runs, so it is evaluated
    /// once and in source order, a read nested in the key included. An
    /// assignment target is still written bare.
    #[test]
    fn a_read_of_anything_else_holds_the_container_once() {
        let ts = emit(
            "module m\n\
             type Box = { xs: Array<number> }\n\
             fn f(b: Box, g: Array<Array<number>>) -> number {\n\
             \x20 mut g[0][1] = 2\n\
             \x20 return b.xs[g[0][1]]\n\
             }\n",
        );
        assert!(ts.contains("g[__glyph_key(g, 0)][1] = 2;"), "got:\n{ts}");
        assert!(
            ts.contains(
                "return (__glyph$held = b.xs)[__glyph_key(__glyph$held, \
                 (__glyph$held = g[__glyph_key(g, 0)])[__glyph_key(__glyph$held, 1)])];"
            ),
            "got:\n{ts}"
        );
    }

    /// Contextual typing (D55) made this reachable from an omitted lambda
    /// annotation: `01_validator`'s `parse: fn(input) { .. }` types `input`
    /// as the slot's declared `unknown`.
    #[test]
    fn a_declared_unknown_iterand_decides_its_pairs_at_run_time() {
        let ts = emit(
            "module m\n\
             fn last(input: unknown) -> number {\n\
             \x20 let seen: Array<number> = []\n\
             \x20 for i, item in input { mut seen.push(i) }\n\
             \x20 return seen.length\n\
             }\n",
        );
        assert!(ts.contains("__glyph_pairs(input)"), "got:\n{ts}");
        assert!(!ts.contains("Object.entries(input)"), "got:\n{ts}");
    }

    /// Inside an `is Array<unknown>` arm the name is narrowed (G415), so the
    /// loop takes the array form: `Array.isArray` has settled the shape, and
    /// the index is a `number` for `tsc` and at run time.
    #[test]
    fn an_is_array_arm_iterand_takes_the_array_form() {
        let ts = emit(
            "module m\n\
             fn last(input: unknown) -> number {\n\
             \x20 return match input {\n\
             \x20\x20\x20 is Array<unknown> => {\n\
             \x20\x20\x20\x20\x20 let seen: Array<number> = []\n\
             \x20\x20\x20\x20\x20 for i, item in input { mut seen.push(i) }\n\
             \x20\x20\x20\x20\x20 seen.length\n\
             \x20\x20\x20 },\n\
             \x20\x20\x20 else => 0,\n\
             \x20 }\n\
             }\n",
        );
        assert!(ts.contains("of input.entries()"), "got:\n{ts}");
        assert!(!ts.contains("__glyph_pairs(input)"), "got:\n{ts}");
        assert!(!ts.contains("Object.entries(input)"), "got:\n{ts}");
    }

    /// Record 146: the pair a declared `unknown` loop hands `tsc` is
    /// `[unknown, unknown]`, never the helper's declared `any`, so a binding
    /// used as a `string` or a `number` is refused there as the checker reads
    /// it. An untyped iterand gets the same pair (G419).
    #[test]
    fn a_declared_unknown_loop_hands_tsc_unknown_bindings_not_any() {
        let ts = emit(
            "module m\n\
             fn walk(v: unknown) -> number {\n\
             \x20 let n = 0\n\
             \x20 for i, x in v { mut n = n + 1 }\n\
             \x20 return n\n\
             }\n",
        );
        assert!(
            ts.contains("for (const [i, x] of (__glyph_pairs(v) as Iterable<[unknown, unknown]>))"),
            "got:\n{ts}"
        );
        assert!(!ts.contains("[any, any]"), "got:\n{ts}");
    }

    /// G419: a two-binding loop over a value the checker does not type hands
    /// `tsc` the pair `[unknown, unknown]`, the type the checker gives both
    /// bindings. The helper's declared `any` let `let s: string = i` through
    /// `tsc` and `s.toUpperCase()` threw at run time.
    #[test]
    fn an_untyped_loop_hands_tsc_unknown_bindings_not_any() {
        let ts = emit(
            "module m\n\
             fn walk() -> number {\n\
             \x20 let v = extern_ts(\"[10, 20] as number[]\")\n\
             \x20 let n = 0\n\
             \x20 for i, x in v { mut n = n + 1 }\n\
             \x20 return n\n\
             }\n",
        );
        assert!(
            ts.contains("of (__glyph_pairs(v) as Iterable<[unknown, unknown]>))"),
            "got:\n{ts}"
        );
        assert!(!ts.contains("of __glyph_pairs(v))"), "got:\n{ts}");
    }

    /// G916: a two-binding loop reads its iterand through second names, so a
    /// local `type Rows = Array<string>` lowers to `rows.entries()` and binds
    /// a numeric index, where the record lowering bound the string `"0"`. An
    /// iterand typed by an `extern_ts` body is decided at run time and hands
    /// `tsc` the pair `[unknown, unknown]`, where `Object.entries` turned a
    /// `number[]`'s index into a string.
    #[test]
    fn a_two_binding_loop_reads_its_iterand_through_second_names() {
        let ts = emit(
            "module m\n\
             type Rows = Array<string>\n\
             type Raw = extern_ts(\"number[]\")\n\
             fn walk(rows: Rows, v: Raw) -> number {\n\
             \x20 let n = 0\n\
             \x20 for i, x in rows { mut n = n + i }\n\
             \x20 for j, y in v { mut n = n + 1 }\n\
             \x20 return n\n\
             }\n",
        );
        assert!(ts.contains("for (const [i, x] of rows.entries())"), "got:\n{ts}");
        assert!(
            ts.contains("for (const [j, y] of (__glyph_pairs(v) as Iterable<[unknown, unknown]>))"),
            "got:\n{ts}"
        );
        assert!(!ts.contains("Object.entries"), "got:\n{ts}");
    }

    /// A single-binding loop over the same value is unchanged: it emits a
    /// plain `for...of`, so `tsc` reads the value's own type, and no helper is
    /// involved.
    #[test]
    fn an_untyped_single_binding_loop_emits_a_plain_for_of() {
        let ts = emit(
            "module m\n\
             fn walk() -> number {\n\
             \x20 let v = extern_ts(\"[10, 20] as number[]\")\n\
             \x20 let n = 0\n\
             \x20 for x in v { mut n = n + 1 }\n\
             \x20 return n\n\
             }\n",
        );
        assert!(ts.contains("for (const x of v)"), "got:\n{ts}");
        assert!(!ts.contains("__glyph_pairs"), "got:\n{ts}");
    }

    #[test]
    fn a_for_over_an_iterand_of_unknown_type_decides_its_protocol_at_run_time() {
        // An array's pairs bind a NUMBER index, a record's bind a STRING key, so
        // guessing wrong changes what the program computes. This used to default
        // to the record form whenever the checker had not settled the type,
        // which made `index + 1` evaluate `"0" + 1 === "01"` in a build
        // reporting no diagnostics and a clean `tsc --strict`.
        //
        // The iterand here is a generic `parse` with **no** explicit type
        // arguments, which stays `Unknown` on purpose: `parse` takes an
        // `unknown`, so there is nothing to infer an instantiation from and
        // guessing one would put a wrong shape behind a boundary check. Written
        // with type arguments it is typed now, takes the direct array form, and
        // never reaches the helper — which is what the fix to that half did.
        let ts = emit(
            "module m\n\
             type Wire<V> = { keys: Array<string>, values: Array<V> }\n\
             import std/result { Ok, Err }\n\
             import std/io\n\
             fn f(raw: unknown) -> void {\n\
             \x20 match Wire.parse(raw) {\n\
             \x20\x20\x20 Ok(w) => {\n\
             \x20\x20\x20\x20\x20 for i, k in w.keys { io.println(k) }\n\
             \x20\x20\x20 },\n\
             \x20\x20\x20 Err(_e) => void,\n\
             \x20 }\n\
             }\n",
        );
        assert!(
            ts.contains("__glyph_pairs(w.keys)"),
            "an unsettled iterand must decide at run time, not silently take the \
             record form; got:\n{ts}"
        );
        assert!(
            !ts.contains("Object.entries(w.keys)"),
            "the record form binds a string index and is a miscompile here; got:\n{ts}"
        );
    }

    #[test]
    fn a_typed_generic_parse_takes_the_direct_array_form() {
        // The other half: with explicit type arguments the parsed value's shape
        // is known, so the loop needs no run-time decision at all.
        let ts = emit(
            "module m\n\
             type Wire<V> = { keys: Array<string>, values: Array<V> }\n\
             import std/result { Ok, Err }\n\
             import std/io\n\
             fn f(raw: unknown) -> void {\n\
             \x20 match Wire.parse<number>(raw) {\n\
             \x20\x20\x20 Ok(w) => {\n\
             \x20\x20\x20\x20\x20 for i, k in w.keys { io.println(k) }\n\
             \x20\x20\x20 },\n\
             \x20\x20\x20 Err(_e) => void,\n\
             \x20 }\n\
             }\n",
        );
        assert!(ts.contains("w.keys.entries()"), "got:\n{ts}");
        assert!(!ts.contains("__glyph_pairs"), "got:\n{ts}");
    }

    #[test]
    fn a_for_over_a_known_array_or_record_still_emits_directly() {
        // The run-time helper is the fallback, not the new default: a type the
        // checker did settle must keep its direct emit, or every typed loop pays
        // for the one that could not be typed.
        let arr = emit(
            "module m\n\
             import std/io\n\
             fn f(xs: Array<string>) -> void { for i, x in xs { io.println(x) } }\n",
        );
        assert!(arr.contains("xs.entries()"), "got:\n{arr}");
        assert!(!arr.contains("__glyph_pairs"), "got:\n{arr}");

        let rec = emit(
            "module m\n\
             import std/io\n\
             fn f(r: Record<string, string>) -> void { for k, v in r { io.println(v) } }\n",
        );
        assert!(rec.contains("Object.entries(r)"), "got:\n{rec}");
        assert!(!rec.contains("__glyph_pairs"), "got:\n{rec}");
    }

    #[test]
    fn two_binding_for_over_a_stdlib_call_uses_numeric_entries() {
        // The G37 shape: iterating a stdlib call's result directly. Before the
        // call carried a type the iterand was `Unknown` and lowered to
        // `Object.entries`, which binds a STRING index, so the loop counter was
        // silently the wrong type unless the call's result was hoisted into an
        // annotated `let`.
        let ts = emit(
            "module x\nimport std/string\npub fn f(text: string) -> void {\n  for i, raw in string.split(text, \",\") {\n    log(i)\n  }\n  return void\n}\n",
        );
        assert!(
            ts.contains("for (const [i, raw] of string.split(text, \",\").entries()) {"),
            "{ts}"
        );
        assert!(!ts.contains("Object.entries"), "{ts}");
    }

    #[test]
    fn two_binding_for_iterates_record_entries() {
        // `for k, v in rec` over a record lowers to `Object.entries` with an
        // array-destructure binding. This is example 01's `for key, sub_schema
        // in shape` shape.
        let ts = emit(
            "module x\npub fn f(rec: Record<string, number>) -> void {\n  for k, v in rec {\n    log(k)\n    log(v)\n  }\n  return void\n}\n",
        );
        assert!(
            ts.contains("for (const [k, v] of Object.entries(rec)) {"),
            "{ts}"
        );
    }

    #[test]
    fn two_binding_for_over_an_array_uses_numeric_entries() {
        // An array's key/value pairs are `xs.entries()` with a NUMERIC index,
        // not `Object.entries(xs)` (string keys). The iterand type picks the
        // form.
        let ts = emit(
            "module x\npub fn f(xs: Array<string>) -> void {\n  for i, item in xs {\n    log(i)\n  }\n  return void\n}\n",
        );
        assert!(
            ts.contains("for (const [i, item] of xs.entries()) {"),
            "{ts}"
        );
    }

    #[test]
    fn two_binding_for_over_a_let_bound_array_uses_numeric_entries() {
        // A `let`-bound array literal is an inferred (unannotated) array. Its
        // key/value pairs are still `.entries()` with a NUMERIC index, matching
        // a directly-typed `Array<T>` param. Before array-literal type
        // inference the binding typed `Unknown` and misclassified as a record
        // (`Object.entries`, string keys), which miscompiled `match i == 0`.
        let ts = emit(
            "module x\npub fn f() -> void {\n  let xs = [\"a\", \"b\"]\n  for i, item in xs {\n    log(i)\n  }\n  return void\n}\n",
        );
        assert!(
            ts.contains("for (const [i, item] of xs.entries()) {"),
            "{ts}"
        );
        assert!(!ts.contains("Object.entries"), "{ts}");
    }

    #[test]
    fn string_escapes_line_separators_and_controls() {
        // The lexer de-escapes `\u{2028}` to a raw LINE SEPARATOR, which is an
        // unterminated-string error in TS unless re-escaped.
        let ts = emit("module x\npub const s: string = \"a\\u{2028}b\\u{0}c\"\n");
        assert!(ts.contains("\"a\\u2028b\\u0000c\""), "{ts}");
        assert!(!ts.contains('\u{2028}'), "raw U+2028 leaked: {ts}");
    }

    #[test]
    fn empty_object_literal_has_no_double_space() {
        let ts = emit("module x\npub const o = {}\n");
        assert!(ts.contains("export const o = {};"), "{ts}");
    }

    #[test]
    fn return_match_lowers_to_switch_on_tag() {
        let ts = emit(
            "module x\npub fn classify(r: Result<number, string>) -> number {\n  return match r {\n    Ok(value) => value,\n    Err(msg) => 0,\n  }\n}\n",
        );
        assert!(ts.contains("const __m0 = r;"), "{ts}");
        assert!(ts.contains("switch (__m0.tag) {"), "{ts}");
        assert!(ts.contains("case \"Ok\": {"), "{ts}");
        assert!(ts.contains("const value = __m0.value;"), "{ts}");
        assert!(ts.contains("return value;"), "{ts}");
        assert!(ts.contains("case \"Err\": {"), "{ts}");
        // No catch-all → an exhaustiveness assertion makes the switch total
        // from TS's view (so the function/arrow provably returns).
        assert!(
            ts.contains("default: throw new Error(\"non-exhaustive match\");"),
            "{ts}"
        );
    }

    #[test]
    fn try_operator_in_let_unwraps_and_propagates() {
        let ts = emit(
            "module x\npub fn parse(n: number) -> Result<number, string> { return Ok(n) }\npub fn load(n: number) -> Result<number, string> {\n  let x = parse(n)?\n  return Ok(x)\n}\n",
        );
        // A module using `?` gets the aliased `Err` import the re-wrap needs.
        assert!(
            ts.contains("import { Err as __glyph_err } from \"./.glyph-runtime/std/result\";"),
            "{ts}"
        );
        assert!(ts.contains("const __r0 = parse(n);"), "{ts}");
        assert!(
            ts.contains("if (__r0.tag === \"Err\") { return __glyph_err(__r0.value); }"),
            "{ts}"
        );
        assert!(ts.contains("let x = __r0.value;"), "{ts}");
    }

    #[test]
    fn nested_nullary_error_variant_groups_under_one_case() {
        // A Result error union with a nullary variant (`Empty`) beside a payload
        // variant (`BadQty`) must lower to ONE `case "Err"` with an inner switch
        // on the payload tag. The pre-fix miscompile emitted TWO `case "Err"`
        // labels: the first bound the nullary name (`const Empty = __m.value`)
        // and swallowed every `Err`, silently misdispatching or crashing.
        let ts = emit(
            "module x\nimport std/result { Result, Ok, Err }\npub type OrderErr = Empty | BadQty({ sku: string })\npub fn describe(r: Result<number, OrderErr>) -> string {\n  return match r {\n    Ok(v) => \"ok\",\n    Err(Empty) => \"empty\",\n    Err(BadQty({ sku })) => sku,\n  }\n}\n",
        );
        assert_eq!(
            ts.matches("case \"Err\"").count(),
            1,
            "expected a single `case \"Err\"` (not the duplicate-label miscompile):\n{ts}"
        );
        assert!(ts.contains("case \"Empty\""), "{ts}");
        assert!(ts.contains("case \"BadQty\""), "{ts}");
        // The nullary arm must NOT bind the payload as a catch-all.
        assert!(!ts.contains("const Empty ="), "{ts}");
    }

    #[test]
    fn nested_nullary_variant_beside_a_payload_binding_dispatches_on_the_inner_tag() {
        // `Err(Empty) => .., Err(e) => ..` carries no nested *constructor* arm,
        // so the degrouping gate never fired: both arms became `case "Err":` on
        // the outer tag, the first bound the whole payload under the variant's
        // own name and silently won for every `Err`, and the second was dead
        // code that tsc accepted. The inner nullary variant must dispatch on the
        // payload's tag, with the binding arm absorbed as the inner catch-all.
        let ts = emit(
            "module x\nimport std/result { Result, Ok, Err }\npub type OrderErr =\n  | Empty\n  | BadQty({ sku: string })\npub fn describe(r: Result<int, OrderErr>) -> string {\n  return match r {\n    Err(Empty) => \"empty\",\n    Err(e) => \"other\",\n    Ok(v) => \"ok\",\n  }\n}\n",
        );
        assert_eq!(
            ts.matches("case \"Err\"").count(),
            1,
            "expected a single `case \"Err\"` (not the duplicate-label miscompile):\n{ts}"
        );
        assert!(ts.contains("case \"Empty\""), "{ts}");
        assert!(!ts.contains("const Empty ="), "{ts}");
    }

    #[test]
    fn two_nested_nullary_variants_each_get_an_inner_case() {
        // The same hole with no binding arm at all: two nullary payload variants
        // under one outer tag emitted two `case "Err":` labels, so the second arm
        // could never run.
        let ts = emit(
            "module x\nimport std/result { Result, Ok, Err }\npub type OrderErr =\n  | Empty\n  | Blank\npub fn describe(r: Result<int, OrderErr>) -> string {\n  return match r {\n    Err(Empty) => \"empty\",\n    Err(Blank) => \"blank\",\n    Ok(v) => \"ok\",\n  }\n}\n",
        );
        assert_eq!(
            ts.matches("case \"Err\"").count(),
            1,
            "one `case \"Err\"` with an inner tag switch:\n{ts}"
        );
        assert!(ts.contains("case \"Empty\""), "{ts}");
        assert!(ts.contains("case \"Blank\""), "{ts}");
    }

    #[test]
    fn nested_nullary_variant_of_a_user_union_dispatches_on_the_inner_tag() {
        // G130: the outer variant is a user one (`Full(Color)`), not `Ok`/`Err`,
        // so the type-driven lookup that used to decide this never applied and
        // both arms became `case "Full":` binding the payload under the inner
        // variant's name. `describe(Full(Red))` answered "black box". The
        // resolver reads `Black` as a variant reference wherever it appears, and
        // the emitter now agrees with it whatever the outer variant is.
        let ts = emit(
            "module x\ntype Color = | Red | Black\ntype Box = | Empty | Full(Color)\npub fn describe(b: Box) -> string {\n  return match b {\n    Empty => \"empty\",\n    Full(Black) => \"black box\",\n    Full(Red) => \"red box\",\n  }\n}\n",
        );
        // `case "Full": {` counts the switch arms only; the union's runtime
        // descriptor carries a `case "Full": return ...` of its own.
        assert_eq!(
            ts.matches("case \"Full\": {").count(),
            1,
            "one `case \"Full\":` arm with an inner tag switch:\n{ts}"
        );
        assert!(ts.contains("case \"Black\":"), "{ts}");
        assert!(ts.contains("case \"Red\":"), "{ts}");
        assert!(!ts.contains("const Black ="), "{ts}");
    }

    #[test]
    fn nested_lowercase_variant_beside_a_payload_binding_dispatches_on_the_inner_tag() {
        // Glyph accepts a lowercase variant name, and the shape rule alone
        // cannot see one: `Err(blank)` read as a payload binding while the
        // checker read it as a variant reference, so the pair emitted two
        // `case "Err":` labels again and the first swallowed every error. The
        // payload union's own variant list has to decide first, exactly as
        // `assign.rs::check_patterns_exhaustive` decides coverage, so a name's
        // capitalization cannot change what the program means.
        let ts = emit(
            "module x\nimport std/result { Result, Ok, Err }\npub type OrderErr =\n  | blank\n  | BadQty({ sku: string })\npub fn describe(r: Result<int, OrderErr>) -> string {\n  return match r {\n    Err(blank) => \"blank\",\n    Err(e) => \"other\",\n    Ok(v) => \"ok\",\n  }\n}\n",
        );
        assert_eq!(
            ts.matches("case \"Err\"").count(),
            1,
            "expected a single `case \"Err\"` (not the duplicate-label miscompile):\n{ts}"
        );
        assert!(ts.contains("case \"blank\""), "{ts}");
        assert!(!ts.contains("const blank ="), "{ts}");
    }

    #[test]
    fn nested_lowercase_variant_of_a_user_union_dispatches_on_the_inner_tag() {
        // The same lowercase hole under a *user* outer variant (`Full(red)`),
        // whose payload type is written in the variant's own declaration rather
        // than carried as a type argument. Reaching it needs the payload lookup
        // to walk the scrutinee's union declaration, not just `Ty::App`.
        let ts = emit(
            "module x\ntype Color = | red | Black\ntype Box = | Empty | Full(Color)\npub fn describe(b: Box) -> string {\n  return match b {\n    Empty => \"empty\",\n    Full(red) => \"red box\",\n    Full(c) => \"other box\",\n  }\n}\n",
        );
        assert_eq!(
            ts.matches("case \"Full\": {").count(),
            1,
            "one `case \"Full\":` arm with an inner tag switch:\n{ts}"
        );
        assert!(ts.contains("case \"red\":"), "{ts}");
        assert!(!ts.contains("const red ="), "{ts}");
    }

    // The four places the emitter used to decide variant-versus-binding on
    // its own, each reached by a lowercase variant, each asserting the
    // dispatch the checker's `is_variant_reference` decided (G214, change 3).
    // A PascalCase *binding* has no test because the language has no such
    // thing: D9 fixes a PascalCase head as a variant reference before any
    // type is known, the resolver resolves it as a name, and the checker
    // reports E0220 when the union declares no such variant.

    #[test]
    fn lowercase_variant_as_an_arm_head_is_a_case_not_a_default() {
        // `emit_match_dispatch`'s own `is_variant`.
        let ts = emit(
            "module x\ntype Size = | blank | Full(int)\npub fn n(s: Size) -> int {\n  return match s {\n    blank => 0,\n    Full(k) => k,\n  }\n}\n",
        );
        assert!(ts.contains("case \"blank\": {"), "{ts}");
        assert!(!ts.contains("const blank ="), "{ts}");
        assert!(!ts.contains("default: {"), "{ts}");
    }

    #[test]
    fn lowercase_variant_under_a_user_outer_variant_is_grouped_into_the_inner_switch() {
        // `is_nested_variant_arg`, which the gate in `emit_match_dispatch`
        // and the rewrite in `degroup_nested_arms` both ask.
        let ts = emit(
            "module x\ntype Inner = | blank | Full(int)\ntype Outer = | Wrap(Inner) | Leaf\npub fn n(o: Outer) -> int {\n  return match o {\n    Wrap(blank) => 0,\n    Wrap(Full(k)) => k,\n    Leaf => 1,\n  }\n}\n",
        );
        assert_eq!(ts.matches("case \"Wrap\": {").count(), 1, "{ts}");
        assert!(ts.contains("case \"blank\": {"), "{ts}");
        assert!(!ts.contains("const blank ="), "{ts}");
    }

    #[test]
    fn lowercase_variant_as_a_head_of_a_pattern_chain_is_a_tag_test() {
        // `emit_pattern_chain`'s catch-all rule, which consulted no variant
        // list at all: the field test on `color` routes the whole match
        // through the chain, and the lowercase head there was an `else` that
        // bound the scrutinee.
        let ts = emit(
            "module x\ntype Color = | Red | Blue\ntype Outer = | blank | Leaf({ color: Color, n: int })\npub fn n(o: Outer) -> int {\n  return match o {\n    blank => 0,\n    Leaf({ color: Red, n }) => n,\n    Leaf({ color: Blue, n }) => 0 - n,\n  }\n}\n",
        );
        assert!(ts.contains(".tag === \"blank\""), "{ts}");
        assert!(!ts.contains("const blank ="), "{ts}");
    }

    #[test]
    fn lowercase_variant_under_a_payload_in_a_pattern_chain_is_a_tag_test() {
        // `pattern_conditions` and `emit_pattern_binds`: the same chain, with
        // the lowercase variant one level down. Read by shape it tested
        // nothing and bound the payload, so `Wrap(Full(3))` took the
        // `Wrap(blank)` arm.
        let ts = emit(
            "module x\ntype Color = | Red | Blue\ntype Inner = | blank | Full(int)\ntype Outer = | Wrap(Inner) | Leaf({ color: Color, n: int })\npub fn n(o: Outer) -> int {\n  return match o {\n    Wrap(blank) => 0,\n    Wrap(Full(k)) => k,\n    Leaf({ color: Red, n }) => n,\n    Leaf({ color: Blue, n }) => 0 - n,\n  }\n}\n",
        );
        assert!(ts.contains(".value.tag === \"blank\""), "{ts}");
        assert!(!ts.contains("const blank ="), "{ts}");
    }

    #[test]
    fn an_arm_head_the_checker_never_classified_is_refused_not_guessed() {
        // The emitter holds no rule of its own any more. Handed a type map
        // with no classification for the arm (a checker that never walked
        // the match), it stops at E0300 rather than reading the name's shape.
        let src = "module x\ntype Size = | blank | Full(int)\npub fn n(s: Size) -> int {\n  return match s {\n    blank => 0,\n    Full(k) => k,\n  }\n}\n";
        let (module, resolved, _types, prelude) = pipeline(src);
        let empty = glyph_typechecker::TypeMap::new();
        let err = emit_module(&module, &resolved, &empty, &prelude, EmitContext::single())
            .expect_err("an unclassified head must not be guessed");
        assert_eq!(err.code(), "E0300", "{err:?}");
    }


    /// The checker's resolver over a handful of sibling modules held in
    /// memory: what `SalsaDeclTy` answers from the project database, answered
    /// here from parsed and resolved sources and lowered on the export view
    /// exactly as `glyph_db::exported_type` lowers them. A test that hands the
    /// emitter a sibling through this is handing it the checker's reading of
    /// that sibling, not a table it typed out by hand.
    struct Siblings {
        modules: Vec<(String, Module, ResolvedModule, TypeMap)>,
        prelude: Prelude,
    }

    impl Siblings {
        fn new(sources: &[(&str, &str)]) -> Self {
            let prelude = glyph_resolver::build_prelude();
            let modules = sources
                .iter()
                .map(|(path, src)| {
                    let module = glyph_parser::parse(src).expect("sibling parse failed");
                    let syms = glyph_resolver::collect_module_symbols(&module)
                        .expect("sibling collect failed");
                    let (resolved, _errs) =
                        glyph_resolver::resolve_module(&module, syms, &prelude);
                    let (types, _ty_errs) =
                        glyph_typechecker::assign_types(&module, &resolved, &prelude);
                    (path.to_string(), module, resolved, types)
                })
                .collect();
            Siblings { modules, prelude }
        }

        /// The siblings, parsed and checked, in the shape
        /// `ProjectTables::from_modules` takes, so the emission-owned tables
        /// (E0304's walks included) see the same modules. Each sibling's
        /// cross-module questions are answered by these same siblings.
        fn project_modules(&self) -> Vec<ProjectModule<'_>> {
            self.modules
                .iter()
                .map(|(path, module, resolved, types)| ProjectModule {
                    module_path: path.as_str(),
                    ast: Some(module),
                    checked: Some(CheckedModule { resolved, types, decls: self }),
                })
                .collect()
        }
    }

    impl DeclTyResolver for Siblings {
        fn decl_ty(&self, _decl_idx: u32) -> Ty {
            Ty::Unknown
        }

        fn imported_union_of_variant(
            &self,
            module_path: &str,
            variant_name: &str,
        ) -> Option<(String, Vec<Ident>)> {
            let (_, module, _, _) = self.modules.iter().find(|(p, _, _, _)| p == module_path)?;
            module.items.iter().find_map(|item| {
                let Decl::Type(td) = item else { return None };
                let TypeExpr::Union { variants, .. } = &td.body else {
                    return None;
                };
                variants
                    .iter()
                    .any(|v| v.name.as_ref() == variant_name)
                    .then(|| {
                        (
                            td.name.to_string(),
                            variants.iter().map(|v| v.name.clone()).collect(),
                        )
                    })
            })
        }

        fn imported_type_decl(&self, module_path: &str, type_name: &str) -> Option<ImportedTypeDecl> {
            let (path, module, resolved, _) =
                self.modules.iter().find(|(p, _, _, _)| p == module_path)?;
            let td = module.items.iter().find_map(|item| match item {
                Decl::Type(td) if td.name.as_ref() == type_name => Some(td),
                _ => None,
            })?;
            let lowerer =
                glyph_typechecker::Lowerer::for_export(resolved, &self.prelude, path);
            Some(lowerer.lower_exported_type(td))
        }
    }

    /// The checker's resolver for `main` beside its siblings: the module's
    /// own declarations lowered as `assign_types` lowers them, and every
    /// cross-module question answered by [`Siblings`].
    ///
    /// The checker and the emitter are handed this same one, as `glyph build`
    /// hands both the same `SalsaDeclTy`. The emitter reads the checker's
    /// classification of every arm back out of the type map, so a checker
    /// that saw fewer siblings than the emitter would be handing the emitter
    /// an answer about a program the checker never checked, which is the
    /// two-answers situation G214 exists to remove.
    struct MainBeside<'a> {
        module: &'a Module,
        lowerer: Lowerer<'a>,
        siblings: &'a Siblings,
    }

    impl DeclTyResolver for MainBeside<'_> {
        fn decl_ty(&self, decl_idx: u32) -> Ty {
            self.module
                .items
                .get(decl_idx as usize)
                .map(|d| self.lowerer.lower_decl_signature(d))
                .unwrap_or(Ty::Unknown)
        }

        fn imported_union_of_variant(
            &self,
            module_path: &str,
            variant_name: &str,
        ) -> Option<(String, Vec<Ident>)> {
            self.siblings
                .imported_union_of_variant(module_path, variant_name)
        }

        fn imported_type_decl(&self, module_path: &str, type_name: &str) -> Option<ImportedTypeDecl> {
            self.siblings.imported_type_decl(module_path, type_name)
        }
    }

    /// Emit `main_src` as module `main` beside the given sibling modules, so
    /// a test can reach what a single-module `EmitContext::single()` leaves
    /// empty: the emission-owned tables and, through [`Siblings`], the
    /// checker's view of each sibling's declarations. The checker runs with
    /// the same siblings ([`MainBeside`]). Returns the emit result rather than
    /// unwrapping it, because the G147 tests below assert on both outcomes.
    fn emit_beside_all(siblings: &[(&str, &str)], main_src: &str) -> Result<String, EmitError> {
        let siblings = Siblings::new(siblings);
        let module = glyph_parser::parse(main_src).expect("parse failed");
        let syms = glyph_resolver::collect_module_symbols(&module).expect("collect failed");
        let prelude = glyph_resolver::build_prelude();
        let (resolved, _errs) = glyph_resolver::resolve_module(&module, syms, &prelude);
        let resolver = MainBeside {
            module: &module,
            lowerer: Lowerer::new(&resolved, &prelude),
            siblings: &siblings,
        };
        let (types, _ty_errs) = glyph_typechecker::assign_types_with_resolver(
            &module, &resolved, &prelude, &resolver,
        );
        let mut modules = siblings.project_modules();
        modules.push(ProjectModule {
            module_path: "main",
            ast: Some(&module),
            checked: Some(CheckedModule { resolved: &resolved, types: &types, decls: &resolver }),
        });
        let tables = ProjectTables::from_modules(modules, &prelude);
        emit_module(&module, &resolved, &types, &prelude, tables.emit_context("main", &siblings))
    }

    /// `emit_beside_all` with one sibling.
    fn emit_beside(sibling: (&str, &str), main_src: &str) -> Result<String, EmitError> {
        emit_beside_all(&[sibling], main_src)
    }

    #[test]
    fn a_match_over_an_imported_string_literal_union_keeps_its_narrowing_cast() {
        // G233 moved the literal set off the type and onto the declaration, so
        // the scrutinee of this `match` arrives as a `Ty::Imported`. The cast
        // the emitter writes to stop TypeScript narrowing the binding to the
        // one literal last assigned to it has to survive that: without it
        // `switch (m)` over a `let m: Mode = "read"` rejects the `"write"` arm
        // as TS2678, on a program Glyph found nothing wrong with.
        let ts = emit_beside(
            ("modes", "module modes\npub type Mode = \"read\" | \"write\"\n"),
            "module main\nimport modes { Mode }\npub fn main() -> void {\n  let m: Mode = \"read\"\n  let s = match m {\n    \"read\" => \"r\",\n    \"write\" => \"w\",\n  }\n  print(s)\n}\n",
        )
        .expect("emit");
        assert!(
            ts.contains("as \"read\" | \"write\""),
            "the narrowing cast carries the literal set the declaration holds: {ts}"
        );
    }

    fn assert_dispatches_on_b(ts: &str) {
        assert_eq!(
            ts.matches("case \"B\": {").count(),
            1,
            "one `case \"B\":` arm with an inner tag switch, not the duplicate-label stop:\n{ts}"
        );
        assert!(ts.contains("case \"alpha\":"), "{ts}");
        assert!(ts.contains("case \"beta\":"), "{ts}");
        assert!(!ts.contains("const alpha ="), "{ts}");
    }

    #[test]
    fn nested_lowercase_variant_of_an_imported_outer_union_dispatches_on_the_inner_tag() {
        // G147, the half 0.1.96 left open. The *outer* union is imported, so
        // the scrutinee reaches the emitter as a bare `Ty::Imported` with no
        // variant list and no payload types: `outer_variant_payload_ty` wants
        // a prelude `Ty::App`, and `user_variant_payload` walks this module's
        // AST, which never holds `tree`'s declaration. Neither route found
        // `Inner`, so `B(alpha)` fell to the shape rule, read as a binding,
        // and the arm pair stopped the build at E0305 on a valid program.
        let ts = emit_beside(
            ("tree", "module tree\npub type Inner = | alpha | beta\npub type G = | A | B(Inner)\n"),
            "module main\nimport tree { G, A, B, alpha, beta }\npub fn label(g: G) -> string {\n  return match g {\n    A => \"a\",\n    B(alpha) => \"b-alpha\",\n    B(beta) => \"b-beta\",\n  }\n}\n",
        )
        .expect("a lowercase variant of an imported payload union must dispatch, not stop");
        assert_dispatches_on_b(&ts);
    }

    #[test]
    fn imported_outer_union_whose_payload_is_named_imported_from_a_third_module_dispatches() {
        // The payload union lives in a third module and reaches `tree` by a
        // named import. The declaring module's export view resolves the
        // payload path in *its* namespace, so `Inner` here means
        // `inner.Inner` and not a same-named type of the consumer.
        let ts = emit_beside_all(
            &[
                ("inner", "module inner\npub type Inner = | alpha | beta\n"),
                ("tree", "module tree\nimport inner { Inner }\npub type G = | A | B(Inner)\n"),
            ],
            "module main\nimport tree { G, A, B }\nimport inner { alpha, beta }\npub fn label(g: G) -> string {\n  return match g {\n    A => \"a\",\n    B(alpha) => \"b-alpha\",\n    B(beta) => \"b-beta\",\n  }\n}\n",
        )
        .expect("a payload union two hops away must still dispatch");
        assert_dispatches_on_b(&ts);
    }

    #[test]
    fn imported_outer_union_whose_payload_is_spelled_through_a_namespace_dispatches() {
        // Same program, with the declaring module naming its payload as
        // `inner.Inner`. The two import spellings of the payload must resolve
        // to the same declaration, or the spelling decides whether the
        // program builds, which is the module-boundary rule this repo keeps.
        let ts = emit_beside_all(
            &[
                ("inner", "module inner\npub type Inner = | alpha | beta\n"),
                ("tree", "module tree\nimport inner\npub type G = | A | B(inner.Inner)\n"),
            ],
            "module main\nimport tree { G, A, B }\nimport inner { alpha, beta }\npub fn label(g: G) -> string {\n  return match g {\n    A => \"a\",\n    B(alpha) => \"b-alpha\",\n    B(beta) => \"b-beta\",\n  }\n}\n",
        )
        .expect("a namespace-spelled payload union must dispatch like the named one");
        assert_dispatches_on_b(&ts);
    }

    #[test]
    fn local_outer_union_with_an_imported_lowercase_payload_variant_dispatches() {
        // The mirror: the outer union is declared here and only its payload is
        // imported. `user_variant_payload` finds `Inner` as a path, but the
        // name resolves to an `ImportNamed` symbol rather than a local `type`,
        // so the declaration-by-name lookup answered nothing and the shape
        // rule took over. Which side of the boundary the imported half sits on
        // must not decide whether the arm dispatches.
        let ts = emit_beside(
            ("inner", "module inner\npub type Inner = | alpha | beta\n"),
            "module main\nimport inner { Inner, alpha, beta }\ntype Outer = | A | B(Inner)\npub fn label(o: Outer) -> string {\n  return match o {\n    A => \"a\",\n    B(alpha) => \"b-alpha\",\n    B(beta) => \"b-beta\",\n  }\n}\n",
        )
        .expect("a local union's imported payload variants must dispatch");
        assert_dispatches_on_b(&ts);
    }

    #[test]
    fn local_outer_union_with_a_namespace_spelled_imported_payload_dispatches() {
        let ts = emit_beside(
            ("inner", "module inner\npub type Inner = | alpha | beta\n"),
            "module main\nimport inner\ntype Outer = | A | B(inner.Inner)\npub fn label(o: Outer) -> string {\n  return match o {\n    A => \"a\",\n    B(inner.alpha) => \"b-alpha\",\n    B(inner.beta) => \"b-beta\",\n  }\n}\n",
        )
        .expect("a namespace-spelled payload must dispatch like the named one");
        assert_dispatches_on_b(&ts);
    }

    #[test]
    fn a_binding_under_an_imported_outer_union_is_still_a_binding() {
        // Only a name the payload union declares is a variant reference. A
        // lowercase name it does not know stays a binding, so `B(x)` binds the
        // payload and the program keeps meaning what it says.
        let ts = emit_beside(
            ("tree", "module tree\npub type Inner = | alpha | beta\npub type G = | A | B(Inner)\n"),
            "module main\nimport tree { G, A, B, alpha }\npub fn label(g: G) -> string {\n  return match g {\n    A => \"a\",\n    B(alpha) => \"b-alpha\",\n    B(x) => \"b-other\",\n  }\n}\n",
        )
        .expect("a binding beside a variant reference must build");
        assert_eq!(ts.matches("case \"B\": {").count(), 1, "{ts}");
        assert!(ts.contains("case \"alpha\":"), "{ts}");
        assert!(ts.contains("const x ="), "the unknown name binds the payload: {ts}");
    }

    #[test]
    fn nested_literal_payload_degroups_to_a_value_match() {
        // F4: `Ok(true)`/`Ok(false)` (a nested literal payload) lowers to a
        // single `case "Ok"` whose payload dispatches through an inner
        // value-match, instead of an E0300. A later same-variant catch-all is
        // absorbed into that inner match so it stays exhaustive.
        let ts = emit(
            "module x\nimport std/result { Result, Ok, Err }\npub fn describe(r: Result<bool, string>) -> string {\n  return match r {\n    Ok(true) => \"t\",\n    Ok(false) => \"f\",\n    Err(e) => e,\n  }\n}\n",
        );
        assert_eq!(
            ts.matches("case \"Ok\"").count(),
            1,
            "one `case \"Ok\"` with an inner value switch, not a duplicate:\n{ts}"
        );
        // The payload is bound to a temp and switched on its value.
        assert!(ts.contains("case true:"), "inner value dispatch on the payload:\n{ts}");
    }

    #[test]
    fn nested_literal_absorbs_a_trailing_catch_all() {
        // `Some(0) => .., Some(_) => ..` must fold the wildcard into the inner
        // value-match (a single `case "Some"`), so the payload switch is
        // exhaustive rather than emitting a second, shadowed `case "Some"`.
        let ts = emit(
            "module x\nimport std/option { Option, Some, None }\npub fn classify(o: Option<number>) -> string {\n  return match o {\n    Some(0) => \"zero\",\n    Some(_) => \"nonzero\",\n    None => \"none\",\n  }\n}\n",
        );
        assert_eq!(
            ts.matches("case \"Some\"").count(),
            1,
            "the trailing Some(_) must be absorbed, not a second case:\n{ts}"
        );
        assert!(ts.contains("case 0:"), "inner value switch on 0:\n{ts}");
    }

    #[test]
    fn a_nested_literal_before_else_falls_through_to_it() {
        // G890: the inner dispatch of `Some("a")` threw for `Some("b")` where
        // control belongs to `else`. The match lowers to the source-order
        // chain, whose only fallback is the `else` arm.
        let ts = emit(
            "module x\npub fn f(o: Option<string>) -> number {\n  return match o {\n    Some(\"a\") => 0,\n    else => 1,\n  }\n}\n",
        );
        assert!(!ts.contains("non-exhaustive match"), "{ts}");
        assert!(ts.contains("if (__m0.tag === \"Some\" && __m0.value === \"a\") {"), "{ts}");
        assert!(ts.contains("} else {\n    return 1;"), "{ts}");
    }

    #[test]
    fn an_arm_after_the_whole_payload_arm_stays_behind_it() {
        // G890: grouped into one `switch`, `Some("x")` became a `case` after
        // the `default` that `Some(m)` lowered to, and a JavaScript `switch`
        // tries every `case` first, so the dead arm ran. In the chain it can
        // never run, and it is left out.
        let ts = emit(
            "module x\npub fn f(o: Option<string>) -> number {\n  return match o {\n    Some(\"w\") => 0,\n    Some(m) => 1,\n    Some(\"x\") => 2,\n    None => 3,\n  }\n}\n",
        );
        assert!(ts.contains("} else if (__m0.tag === \"Some\") {\n    const m = __m0.value;\n    return 1;"), "{ts}");
        assert!(!ts.contains("=== \"x\""), "{ts}");
    }

    #[test]
    fn a_variant_head_under_an_any_payload_reads_its_storage_from_the_union_it_names() {
        // G896: `Some(Circle(k))` over `Option<Loose>`, with `Loose` declared
        // as `tsc`'s `any`, was E0300 because the payload's storage could not
        // be decided from `any`. The head names `Circle`, whose union stores
        // a number under `value` and a record flat.
        let src = "module x\ntype Shape = Circle(number) | Rect({ w: number, h: number }) | Empty\ntype Loose = extern_ts(\"any\")\npub fn f(o: Option<Loose>) -> number {\n  return match o {\n    Some(Circle(k)) => k,\n    Some(Rect({ w, h })) => w * h,\n    else => 0,\n  }\n}\n";
        let ts = emit(src);
        assert!(ts.contains("__m0.value.tag === \"Circle\""), "{ts}");
        assert!(ts.contains("const k = __m0.value.value;"), "{ts}");
        assert!(ts.contains("const w = __m0.value.w;"), "{ts}");
    }

    #[test]
    fn try_operator_as_statement_propagates_only() {
        let ts = emit(
            "module x\npub fn step() -> Result<number, string> { return Ok(0) }\npub fn run() -> Result<number, string> {\n  step()?\n  return Ok(1)\n}\n",
        );
        assert!(ts.contains("const __r0 = step();"), "{ts}");
        assert!(
            ts.contains("if (__r0.tag === \"Err\") { return __glyph_err(__r0.value); }"),
            "{ts}"
        );
        // A bare `?` statement discards the `Ok` payload: no `= __r0.value`
        // binding (the re-wrap still reads `__r0.value` for the propagated Err).
        assert!(!ts.contains("= __r0.value"), "{ts}");
    }

    #[test]
    fn value_match_switches_on_the_scrutinee() {
        let ts = emit(
            "module x\npub fn sign(n: number) -> string {\n  return match n {\n    0 => \"zero\",\n    1 => \"one\",\n    else => \"many\",\n  }\n}\n",
        );
        assert!(ts.contains("const __m0 = n;"), "{ts}");
        assert!(ts.contains("switch (__m0) {"), "{ts}");
        assert!(ts.contains("case 0: {"), "{ts}");
        assert!(ts.contains("return \"zero\";"), "{ts}");
        assert!(ts.contains("default: {"), "{ts}");
        // Switches on the value, not `.tag`.
        assert!(!ts.contains(".tag"), "{ts}");
    }

    #[test]
    fn bool_value_match_gets_exhaustiveness_default() {
        let ts = emit(
            "module x\npub fn flag(b: bool) -> number {\n  return match b {\n    true => 1,\n    false => 0,\n  }\n}\n",
        );
        assert!(ts.contains("case true: {"), "{ts}");
        assert!(ts.contains("case false: {"), "{ts}");
        assert!(
            ts.contains("default: throw new Error(\"non-exhaustive match\");"),
            "{ts}"
        );
    }

    #[test]
    fn empty_block_arm_in_a_return_switch_breaks_instead_of_falling_through() {
        // A void-typed `match` whose arm is an empty block `{}` must emit a
        // `break` in its `switch` case; otherwise the case falls through and
        // runs the next arm's body (here: unbounded recursion via `f`).
        let ts = emit(
            "module x\npub fn f(n: number) -> void {\n  return match n >= 3 {\n    true => {},\n    false => f(n + 1),\n  }\n}\n",
        );
        assert!(ts.contains("case true: {"), "{ts}");
        // The empty-block arm breaks out of the switch rather than emitting
        // nothing and falling into `case false`.
        assert!(
            ts.contains("case true: {\n      break;\n    }"),
            "empty-block arm should break, not fall through: {ts}"
        );
        assert!(ts.contains("return f((n + 1));"), "{ts}");
    }

    #[test]
    fn is_match_lowers_to_an_if_chain_and_calls_the_descriptor() {
        let ts = emit(
            "module x\npub type User = { id: string }\npub fn check(v: unknown) -> string {\n  return match v {\n    is string => \"str\",\n    is number => \"num\",\n    is User => \"user\",\n    else => \"other\",\n  }\n}\n",
        );
        // An identifier scrutinee is checked directly (no temporary) so the
        // checks narrow it for the arm bodies.
        assert!(ts.contains("if (typeof v === \"string\") {"), "{ts}");
        assert!(ts.contains("} else if (typeof v === \"number\") {"), "{ts}");
        // The `is User` arm consumes the Q8 record descriptor.
        assert!(ts.contains("} else if (User.is(v)) {"), "{ts}");
        assert!(ts.contains("} else {"), "{ts}");
        assert!(ts.contains("return \"other\";"), "{ts}");
        // It is an if-chain, not a switch; no scrutinee temporary for an ident.
        assert!(!ts.contains("switch"), "{ts}");
        assert!(!ts.contains("const __m0 = v;"), "{ts}");
    }

    /// G774: `is int` runs the check an `int` field gets, on the identifier
    /// itself, so `tsc` narrows it to `number` in the arm. Through 0.1.234 it
    /// was E0300 while `is Array<int>` and an `int` field were checked.
    #[test]
    fn is_int_lowers_to_the_int_field_check() {
        let ts = emit(
            "module x\npub fn f(v: unknown) -> string {\n  return match v {\n    is int => \"i\",\n    is number => \"n\",\n    else => \"x\",\n  }\n}\n",
        );
        assert!(
            ts.contains("if ((typeof v === \"number\" && Number.isInteger(v))) {"),
            "{ts}"
        );
        assert!(ts.contains("} else if (typeof v === \"number\") {"), "{ts}");
        // A non-identifier scrutinee is bound once and checked by name.
        let ts = emit(
            "module x\nfn g() -> unknown {\n  return 1\n}\npub fn f() -> bool {\n  return match g() {\n    is int => true,\n    else => false,\n  }\n}\n",
        );
        assert!(ts.contains("const __m0 = g();"), "{ts}");
        assert!(
            ts.contains("if ((typeof __m0 === \"number\" && Number.isInteger(__m0))) {"),
            "{ts}"
        );
    }

    /// G774: `is` on a second name runs the check its leaf gets: `int`'s
    /// whole-number check for `type Seed = int`, membership for a declared
    /// string-literal union and for an alias of one.
    #[test]
    fn is_on_a_second_name_lowers_to_its_leaf_check() {
        let ts = emit(
            "module x\ntype Seed = int\ntype Currency = \"EUR\" | \"USD\"\ntype Code = Currency\npub fn f(v: unknown) -> string {\n  return match v {\n    is Seed => \"s\",\n    is Currency => \"c\",\n    is Code => \"d\",\n    else => \"x\",\n  }\n}\n",
        );
        assert!(
            ts.contains("if ((typeof v === \"number\" && Number.isInteger(v))) {"),
            "{ts}"
        );
        assert!(ts.contains("} else if ((v === \"EUR\" || v === \"USD\")) {\n    return \"c\";"), "{ts}");
        assert!(ts.contains("} else if ((v === \"EUR\" || v === \"USD\")) {\n    return \"d\";"), "{ts}");
    }

    #[test]
    fn is_match_without_else_throws() {
        let ts = emit(
            "module x\npub fn f(v: unknown) -> string {\n  return match v {\n    is string => \"s\",\n    is number => \"n\",\n  }\n}\n",
        );
        assert!(
            ts.contains("} else {\n    throw new Error(\"non-exhaustive match\");"),
            "{ts}"
        );
    }

    #[test]
    fn array_match_lowers_to_a_length_and_element_if_chain() {
        let ts = emit(
            "module x\npub fn f(argv: Array<string>) -> string {\n  return match argv {\n    [] => \"empty\",\n    [\"add\", ...rest] => \"add\",\n    [\"list\", \"--all\"] => \"la\",\n    [\"get\", id] => id,\n    [other, ..._] => other,\n  }\n}\n",
        );
        // Empty array: exact length zero.
        assert!(ts.contains("if (__m0.length === 0) {"), "{ts}");
        // Literal head + `...rest`: a `>=` length check, and `rest` binds slice.
        assert!(
            ts.contains("} else if (__m0.length >= 1 && __m0[0] === \"add\") {"),
            "{ts}"
        );
        assert!(ts.contains("const rest = __m0.slice(1);"), "{ts}");
        // Two fixed literals: exact length and both elements checked.
        assert!(
            ts.contains(
                "} else if (__m0.length === 2 && __m0[0] === \"list\" && __m0[1] === \"--all\") {"
            ),
            "{ts}"
        );
        // Literal head + identifier element: the identifier binds by index.
        assert!(
            ts.contains("} else if (__m0.length === 2 && __m0[0] === \"get\") {"),
            "{ts}"
        );
        assert!(ts.contains("const id = __m0[1];"), "{ts}");
        // Identifier head + wildcard rest: head binds, rest does not.
        assert!(ts.contains("const other = __m0[0];"), "{ts}");
        assert!(!ts.contains("const _ ="), "{ts}");
        // No `_`/`else` arm, so the chain ends with the exhaustiveness throw.
        assert!(
            ts.contains("} else {\n    throw new Error(\"non-exhaustive match\");"),
            "{ts}"
        );
        // It is an if-chain, not a switch.
        assert!(!ts.contains("switch"), "{ts}");
    }

    #[test]
    fn array_match_with_an_else_arm_omits_the_throw() {
        let ts = emit(
            "module x\npub fn f(argv: Array<string>) -> string {\n  return match argv {\n    [] => \"empty\",\n    else => \"other\",\n  }\n}\n",
        );
        assert!(ts.contains("if (__m0.length === 0) {"), "{ts}");
        assert!(ts.contains("} else {"), "{ts}");
        assert!(ts.contains("return \"other\";"), "{ts}");
        assert!(!ts.contains("non-exhaustive match"), "{ts}");
    }

    #[test]
    fn array_match_element_names_a_nullary_variant_not_a_binding() {
        // G138: a top-level array match arm whose element is a PascalCase
        // nullary-variant name (`[Black]`) went through `emit_array_chain`,
        // whose own condition/bind helpers treat every `Pattern::Ident` array
        // element as a bind regardless of case. That emitted an unconditional
        // `const Black = __m0[0];` instead of a `.tag ===` test, so
        // `f([White])` matched the `[Black]` arm and returned the wrong arm's
        // value at runtime. `pattern_conditions`/`emit_pattern_binds` already
        // get this right (the machinery G137 wired for object fields); the
        // fix routes an array pattern with a variant-shaped element through
        // that same `emit_pattern_chain` path instead of `emit_array_chain`.
        let ts = emit(
            "module x\ntype Color =\n  | Red\n  | Black\n  | White\nfn f(xs: Array<Color>) -> string {\n  return match xs {\n    [] => \"empty\",\n    [Black] => \"one-black\",\n    [a, ...rest] => \"other\",\n  }\n}\n",
        );
        assert!(
            ts.contains("__m0[0].tag === \"Black\""),
            "expected a tag test on the length-1 branch, not a binding:\n{ts}"
        );
        assert!(
            !ts.contains("const Black ="),
            "`Black` names a variant, not a binding:\n{ts}"
        );
    }

    #[test]
    fn a_match_over_an_alias_dispatches_on_the_unions_variants() {
        // G224 on the emitter's side. `type Local = Inner` is `Inner` (D46).
        // Before the emitter read the alias through the checker's chain it
        // found no variant list under `Local`, so the lowercase variant
        // `alpha` was lowered as a binding that swallowed every value, while
        // the checker, after G224, certifies the same match as exhaustive.
        let ts = emit(
            "module x\ntype Inner =\n  | alpha\n  | beta\ntype Local = Inner\n\
             fn c(s: Local) -> string {\n  return match s {\n    alpha => \"a\",\n    beta => \"b\",\n  }\n}\n",
        );
        assert!(ts.contains("case \"alpha\":"), "{ts}");
        assert!(ts.contains("case \"beta\":"), "{ts}");
        assert!(!ts.contains("const alpha ="), "{ts}");
    }

    #[test]
    fn a_user_type_named_option_gets_its_own_check_not_the_preludes() {
        // G213. `type Option<T> = { label: T }` shadows the prelude's name and
        // nothing else: the resolver binds `pick`'s `Option` to the module's
        // declaration, and the field check has to follow that binding. Read
        // by spelling, the field got the prelude's `{ tag: "None" } | { tag:
        // "Some", value }` shape and `Poll.parse` accepted `{ tag: "None" }`
        // for a field that requires a `label`.
        let ts = emit(
            "module x\ntype Option<T> = { label: T }\ntype Poll = { pick: Option<string> }\nfn main() {}\n",
        );
        assert!(
            ts.contains("Option.__is((value as Record<string, unknown>).pick, __d + 1, (__cv: unknown, __cd: number) => typeof __cv === \"string\")"),
            "the user's descriptor checks the field:\n{ts}"
        );
        assert!(!ts.contains("=== \"None\""), "no prelude Option shape for a user type:\n{ts}");
    }

    #[test]
    fn is_record_and_array_checks() {
        let ts = emit(
            "module x\npub fn f(v: unknown) -> string {\n  return match v {\n    is Array<string> => \"arr\",\n    is Record<string, unknown> => \"obj\",\n    else => \"x\",\n  }\n}\n",
        );
        // Identifier scrutinee is checked directly so it narrows in the arms;
        // `is Array<string>` also element-checks (sound, like the descriptor).
        assert!(
            ts.contains(
                "if (Array.isArray(v) && (v as ReadonlyArray<unknown>).every((__e: unknown) => typeof __e === \"string\")) {"
            ),
            "{ts}"
        );
        // `is Record` excludes arrays so an `is Array` arm isn't shadowed, and
        // is a type-predicate IIFE so the scrutinee narrows to the record type
        // (indexable), not just `{}`.
        assert!(
            ts.contains(
                "} else if (((__x: unknown): __x is Record<string, unknown> => typeof __x === \"object\" && __x !== null && !Array.isArray(__x))(v)) {"
            ),
            "{ts}"
        );
    }

    /// G357: a container of `unknown` keeps the shape check it always had,
    /// word for word, at the top and in element position, and a `Record`
    /// pattern checks every value with the value type's check.
    #[test]
    fn is_container_checks_its_parts_and_keeps_the_shape_check_for_unknown() {
        let arm = |pat: &str| {
            emit(&format!(
                "module x\npub fn f(v: unknown) -> string {{\n  return match v {{\n    is {pat} => \"a\",\n    else => \"x\",\n  }}\n}}\n"
            ))
        };
        let ts = arm("Array<unknown>");
        assert!(ts.contains("if (Array.isArray(v)) {"), "{ts}");
        let ts = arm("Array<Array<unknown>>");
        assert!(
            ts.contains("if (Array.isArray(v) && (v as ReadonlyArray<unknown>).every((__e: unknown) => Array.isArray(__e))) {"),
            "{ts}"
        );
        let ts = arm("Array<Record<string, unknown>>");
        assert!(
            ts.contains("if (Array.isArray(v) && (v as ReadonlyArray<unknown>).every((__e: unknown) => ((__x: unknown): __x is Record<string, unknown> => typeof __x === \"object\" && __x !== null && !Array.isArray(__x))(__e))) {"),
            "{ts}"
        );
        let ts = arm("Record<string, int>");
        assert!(
            ts.contains("if (((__x: unknown): __x is Record<string, number> => typeof __x === \"object\" && __x !== null && !Array.isArray(__x) && Object.values(__x as Record<string, unknown>).every((__v: unknown) => (typeof __v === \"number\" && Number.isInteger(__v))))(v)) {"),
            "{ts}"
        );
        let ts = arm("Array<int>");
        assert!(
            ts.contains("if (Array.isArray(v) && (v as ReadonlyArray<unknown>).every((__e: unknown) => (typeof __e === \"number\" && Number.isInteger(__e)))) {"),
            "{ts}"
        );
    }

    #[test]
    fn is_match_with_two_catch_alls_is_rejected() {
        let err = emit_err(
            "module x\npub fn f(v: unknown) -> number {\n  return match v {\n    is string => 1,\n    else => 2,\n    else => 3,\n  }\n}\n",
        );
        assert!(
            matches!(err, EmitError::Unsupported { construct, .. } if construct.contains("catch-all")),
            "got {err:?}"
        );
    }

    #[test]
    fn is_check_on_unsupported_type_is_rejected() {
        // A generic union has no runtime descriptor (its type arguments live at
        // the call site), so `is S` over one is still unsupported.
        let err = emit_err(
            "module x\npub type S<T> = A | B(T)\npub fn f(v: unknown) -> number {\n  return match v {\n    is S => 1,\n    else => 0,\n  }\n}\n",
        );
        assert!(
            matches!(err, EmitError::Unsupported { construct, .. } if construct.contains("`is` check")),
            "got {err:?}"
        );
    }

    #[test]
    fn union_type_emits_an_is_descriptor() {
        let ts = emit("module x\npub type S = A | B\npub fn f() {}\n");
        assert!(ts.contains("export const S = {"), "{ts}");
        assert!(ts.contains("is(value: unknown): value is S {"), "{ts}");
        // No-payload variants: the tag switch returns true for each.
        assert!(ts.contains("case \"A\": return true;"), "{ts}");
        assert!(ts.contains("case \"B\": return true;"), "{ts}");
    }

    #[test]
    fn union_descriptor_validates_variant_payloads() {
        // A record-payload variant's fields are validated (not just the tag),
        // and a no-payload variant passes on the tag alone.
        let ts = emit("module x\npub type Msg =\n  | Ping\n  | Say({ text: string })\npub fn f() {}\n");
        assert!(ts.contains("case \"Ping\": return true;"), "{ts}");
        assert!(
            ts.contains("case \"Say\": return typeof (value as Record<string, unknown>).text === \"string\";"),
            "{ts}"
        );
    }

    #[test]
    fn union_descriptor_emits_parse_and_schema() {
        let ts = emit("module x\npub type S = A | B\npub fn f() {}\n");
        assert!(ts.contains("parse(value: unknown):"), "{ts}");
        assert!(ts.contains("return S.__is(value, __d)"), "{ts}");
        assert!(ts.contains("schema: __glyph_schema<S>(\"S\""), "{ts}");
    }

    #[test]
    fn is_union_type_calls_its_descriptor() {
        let ts = emit(
            "module x\npub type S = A | B\npub fn f(v: unknown) -> number {\n  return match v {\n    is S => 1,\n    else => 0,\n  }\n}\n",
        );
        assert!(ts.contains("S.is("), "{ts}");
    }

    #[test]
    fn generic_union_emits_no_descriptor() {
        // The alias and constructors are generic; no `const S = {` descriptor.
        let ts = emit("module x\npub type S<T> = A | B(T)\npub fn f() {}\n");
        assert!(!ts.contains("export const S = {"), "{ts}");
    }

    #[test]
    fn union_descriptor_name_free_guards_self_named_variant() {
        // A variant sharing the union's name would make the descriptor `const`
        // collide with that variant's constructor `const`. (Such a module is
        // already rejected at collection as a duplicate name, so this guard is
        // defensive — exercised directly here rather than through the pipeline.)
        let span = glyph_ast::Span::new(0, 0);
        let collide = [
            UnionVariant { name: "S".into(), payload: None, span },
            UnionVariant { name: "B".into(), payload: None, span },
        ];
        let free = [
            UnionVariant { name: "A".into(), payload: None, span },
            UnionVariant { name: "B".into(), payload: None, span },
        ];
        assert!(!union_descriptor_name_free("S", &collide));
        assert!(union_descriptor_name_free("S", &free));
    }

    /// G135. E0300 promises a construct is coming. It has to promise that only
    /// where it is true, and the multi-argument pattern was never coming: D8
    /// gives a variant one payload, the parser rejects the tuple spelling with
    /// E0010, and it can no longer reach here at all. What is left under this
    /// error is a single payload sub-pattern the emitter cannot lower yet, and
    /// the wording says that and nothing more.
    #[test]
    fn an_array_pattern_under_a_payload_lowers_to_the_chain() {
        // `Hold([a, b])` beside `Hold(xs)` was the E0300 this test pinned the
        // wording of. Both arms share the tag, so the match takes the
        // source-order chain, which tests the length after the tag (G897).
        let ts = emit(
            "module x\npub type W = Hold(Array<number>) | Empty\npub fn f(w: W) -> number {\n  return match w {\n    Hold([a, b]) => a,\n    Hold(xs) => 0,\n    Empty => 1,\n  }\n}\n",
        );
        assert!(
            ts.contains("if (__m0.tag === \"Hold\" && __m0.value.length === 2) {"),
            "{ts}"
        );
        assert!(ts.contains("const a = __m0.value[0];"), "{ts}");
        assert!(ts.contains("} else if (__m0.tag === \"Hold\") {"), "{ts}");
        assert!(ts.contains("const xs = __m0.value;"), "{ts}");
    }

    #[test]
    fn mixed_literal_and_variant_match_is_rejected() {
        // A literal arm and a variant arm in one match would switch some arms
        // on the value and others on the tag; reject rather than misemit.
        let err = emit_err(
            "module x\npub type S = Idle | Busy\npub fn f(s: S) -> number {\n  return match s {\n    0 => 1,\n    Idle => 2,\n    else => 9,\n  }\n}\n",
        );
        assert!(
            matches!(err, EmitError::Unsupported { construct, .. } if construct.contains("mixing")),
            "got {err:?}"
        );
    }

    #[test]
    fn string_value_match_quotes_case_labels() {
        let ts = emit(
            "module x\npub fn parse(s: string) -> number {\n  return match s {\n    \"yes\" => 1,\n    else => 0,\n  }\n}\n",
        );
        assert!(ts.contains("case \"yes\": {"), "{ts}");
    }

    #[test]
    fn nested_try_in_an_argument_is_hoisted() {
        // A `?` nested inside a call argument hoists its unwrap before the
        // statement and substitutes the `Ok` payload.
        let ts = emit(
            "module x\npub fn p() -> Result<number, string> { return Ok(0) }\npub fn run() -> Result<number, string> {\n  return Ok(p()?)\n}\n",
        );
        assert!(ts.contains("const __r0 = p();"), "{ts}");
        assert!(
            ts.contains("if (__r0.tag === \"Err\") { return __glyph_err(__r0.value); }"),
            "{ts}"
        );
        assert!(ts.contains("return Ok(__r0.value);"), "{ts}");
    }

    #[test]
    fn mid_chain_try_under_await_is_hoisted() {
        // Example 02's shape: `await get(url)?` then `.map_err(f)` on the next
        // line — the `?` is mid-chain (on `get(url)`, before `.map_err`), not the
        // trailing postfix, and not the `?.` optional-chaining token. The `await`
        // is placed on the async head call `get(url)` so the hoisted temp holds
        // the AWAITED `Result` (its `tag`/`value` are real, not a Promise's), and
        // `.map_err` runs on the unwrapped payload with no outer await.
        let ts = emit(
            "module x\npub async fn run(url: string) -> Result<number, string> {\n  let response = await get(url)?\n    .map_err(fn(e) { return e })\n  return Ok(0)\n}\n",
        );
        assert!(ts.contains("const __r0 = (await get(url));"), "{ts}");
        assert!(
            ts.contains("if (__r0.tag === \"Err\") { return __glyph_err(__r0.value); }"),
            "{ts}"
        );
        assert!(ts.contains("__r0.value.map_err"), "{ts}");
        // The chain past the `?` is not re-awaited.
        assert!(!ts.contains("(await __r0.value"), "{ts}");
    }

    #[test]
    fn multiple_tries_in_arguments_hoist_in_evaluation_order() {
        // `s(a()?, b()?)` hoists the left argument's `?` before the right's, so
        // the unwraps run in source order.
        let ts = emit(
            "module x\npub fn a() -> Result<number, string> { return Ok(1) }\npub fn b() -> Result<number, string> { return Ok(2) }\npub fn s(x: number, y: number) -> number { return x }\npub fn f() -> Result<number, string> {\n  return Ok(s(a()?, b()?))\n}\n",
        );
        let i0 = ts.find("const __r0 = a();").expect("r0 hoist");
        let i1 = ts.find("const __r1 = b();").expect("r1 hoist");
        assert!(i0 < i1, "left arg hoists first: {ts}");
        assert!(
            ts.contains("return Ok(s(__r0.value, __r1.value));"),
            "{ts}"
        );
    }

    #[test]
    fn try_inside_an_array_literal_is_hoisted() {
        let ts = emit(
            "module x\npub fn a() -> Result<number, string> { return Ok(1) }\npub fn f() -> Result<Array<number>, string> {\n  return Ok([a()?, a()?])\n}\n",
        );
        assert!(ts.contains("return Ok([__r0.value, __r1.value]);"), "{ts}");
    }

    #[test]
    fn empty_jsx_element_emits_empty_props_and_no_children() {
        let ts = emit(
            "module x\npub component V() -> Component {\n  return <div></div>\n}\n",
        );
        assert!(ts.contains("__glyph_el(\"div\", {})"), "{ts}");
    }

    #[test]
    fn extern_ts_expression_emits_parenthesized_raw() {
        let ts = emit(
            "module x\npub fn f() -> unknown {\n  return extern_ts(\"Date.now()\")\n}\n",
        );
        assert!(ts.contains("return (Date.now());"), "{ts}");
    }

    #[test]
    fn aliased_literal_union_and_int_fields_are_validated_through_the_alias() {
        // A field typed by a named alias to a string-literal union or `int` gets
        // the same leaf check as the inline type, not a bare presence check.
        let ts = emit(
            "module x\npub type Tier = \"free\" | \"pro\"\npub type Count = int\n\
             type Item = { tier: Tier, qty: Count }\n",
        );
        assert!(
            ts.contains(r#".tier === "free" || (value as Record<string, unknown>).tier === "pro""#),
            "aliased literal-union membership: {ts}"
        );
        assert!(ts.contains("Number.isInteger("), "aliased int check: {ts}");
    }

    #[test]
    fn int_emits_ts_number_with_an_isinteger_check() {
        let ts = emit("module x\npub type Item = { qty: int }\n");
        // `int` is TS `number` (TypeScript has no integer type).
        assert!(ts.contains("qty: number"), "{ts}");
        // The descriptor adds the whole-number check a bare `number` can't.
        assert!(ts.contains("Number.isInteger("), "{ts}");
    }

    #[test]
    fn string_literal_union_emits_ts_union_and_membership_check() {
        let ts = emit(
            "module x\npub type Account = { id: string, tier: \"free\" | \"pro\" }\n",
        );
        // The TS type is the literal union, so tsc enforces the narrowed type.
        assert!(ts.contains(r#"tier: "free" | "pro""#), "{ts}");
        // The descriptor checks membership on the field, not just `typeof`.
        assert!(
            ts.contains(r#".tier === "free" || (value as Record<string, unknown>).tier === "pro""#),
            "{ts}"
        );
    }

    #[test]
    fn inline_structural_union_emits_a_ts_union() {
        // F3: `string | number` in a signature (and as a type argument) emits as
        // a TS union, mapping primitives (`bool` -> `boolean`). A payload-carrying
        // variant only appears in a named `type` declaration (the parser rejects
        // it inline in a type position), so the ty()-level payload guard is
        // defensive and cannot be reached by well-formed input.
        let ts = emit(
            "module x\npub fn seg(p: string | number) -> string {\n  return match p {\n    is string => p,\n    is number => number.to_string(p),\n  }\n}\npub fn f(xs: Array<bool | number>) -> number {\n  return 0\n}\n",
        );
        assert!(ts.contains("p: string | number"), "inline union param:\n{ts}");
        assert!(ts.contains("Array<boolean | number>"), "union in a type arg, bool mapped:\n{ts}");
    }

    #[test]
    fn value_derived_type_emits_typeof_query() {
        let ts = emit(
            "module x\nimport zod { z }\npub type User = z.infer<typeof user_schema>\n",
        );
        assert!(ts.contains("export type User = z.infer<typeof user_schema>;"), "{ts}");
    }

    #[test]
    fn extern_ts_type_emits_raw_typescript() {
        // The type-level escape hatch emits its raw TS verbatim as the aliased
        // type; `tsc` (not Glyph) checks it.
        let ts = emit(
            "module x\npub type User = extern_ts(\"z.infer<typeof user_schema>\")\n",
        );
        assert!(
            ts.contains("export type User = z.infer<typeof user_schema>;"),
            "{ts}"
        );
    }

    #[test]
    fn jsx_prop_spread_lowers_to_an_object_spread() {
        // `{...register("email")}` merges into the props object, alongside the
        // `class` -> `className` remap, exactly like `<input {...register()} />`.
        let ts = emit(
            "module x\npub fn register(n: string) -> unknown { return n }\n\
             component F() -> Component {\n  return <input {...register(\"email\")} class=\"field\" />\n}\n",
        );
        assert!(
            ts.contains("__glyph_el(\"input\", { ...register(\"email\"), className: \"field\" })"),
            "{ts}"
        );
    }

    #[test]
    fn nested_jsx_for_inside_if_lowers() {
        // A `<for>` nested inside an `<if>` branch, paired with an `<else>`.
        let ts = emit(
            "module x\npub component V(props: { xs: Array<string> }) -> Component {\n  return <ul>\n    <if cond={true}>\n      <for x in={props.xs}><li>{x}</li></for>\n    </if>\n    <else><p>empty</p></else>\n  </ul>\n}\n",
        );
        assert!(
            ts.contains("(true ? props.xs.map((x) => __glyph_el(\"li\", { children: x })) : __glyph_el(\"p\", { children: \"empty\" }))"),
            "{ts}"
        );
    }

    #[test]
    fn let_bound_match_lowers_to_a_flat_switch() {
        // A `match` that is the whole initializer never wraps in an arrow: the
        // binding is declared, the switch assigns it.
        let ts = emit(
            "module x\npub fn f(r: Result<number, string>) -> string {\n  let label = match r {\n    Ok(n) => \"ok\",\n    Err(e) => \"err\",\n  }\n  return label\n}\n",
        );
        assert!(ts.contains("let label;"), "{ts}");
        assert!(!ts.contains("=> {"), "no arrow wrapper:\n{ts}");
        assert!(ts.contains("switch (__m0.tag) {"), "{ts}");
        assert!(ts.contains("label = \"ok\";"), "{ts}");
        assert!(ts.contains("return label;"), "{ts}");
    }

    #[test]
    fn annotated_let_bound_match_keeps_its_type_on_the_declaration() {
        let ts = emit(
            "module x\npub fn f(r: Result<number, string>) -> string {\n  let label: string = match r {\n    Ok(n) => \"ok\",\n    Err(e) => \"err\",\n  }\n  return label\n}\n",
        );
        assert!(ts.contains("let label: string;"), "{ts}");
    }

    #[test]
    fn match_nested_in_an_expression_still_wraps_in_an_iife() {
        // Only a `match` that is NOT the whole statement value goes through the
        // value IIFE: here it is a call argument.
        let ts = emit(
            "module x\npub fn f(r: Result<number, string>) -> string {\n  return show(match r {\n    Ok(n) => \"ok\",\n    Err(e) => \"err\",\n  })\n}\n",
        );
        assert!(ts.contains("show((() => {"), "{ts}");
        assert!(ts.contains("return \"ok\";"), "{ts}");
        assert!(ts.contains("})())"), "{ts}");
    }

    #[test]
    fn awaited_arm_in_a_let_bound_match_needs_no_arrow() {
        // Gap 1: the arm's `await` used to land inside a synchronous IIFE
        // (TS1308). The flat switch puts it in the enclosing async function.
        let ts = emit(
            "module x\npub async fn f(flag: bool) -> number {\n  let n = match flag {\n    true => await slow(),\n    false => 0,\n  }\n  return n\n}\n",
        );
        assert!(ts.contains("let n;"), "{ts}");
        assert!(ts.contains("n = (await slow());"), "{ts}");
        assert!(!ts.contains("() => {"), "no arrow wrapper at all:\n{ts}");
    }

    #[test]
    fn awaited_arm_in_a_nested_match_uses_an_async_arrow() {
        // A `match` nested in a larger expression keeps the IIFE, but an `await`
        // in an arm makes it an awaited async arrow rather than a sync one.
        let ts = emit(
            "module x\npub async fn f(flag: bool) -> number {\n  return use_it(match flag {\n    true => await slow(),\n    false => 0,\n  })\n}\n",
        );
        assert!(ts.contains("(await (async () => {"), "{ts}");
        assert!(ts.contains("return (await slow());"), "{ts}");
    }

    #[test]
    fn await_inside_a_lambda_arm_does_not_make_the_wrapper_async() {
        // The lambda carries its own async-ness; hoisting its `await` to the
        // wrapper would be wrong.
        let ts = emit(
            "module x\npub fn f(flag: bool) -> number {\n  return use_it(match flag {\n    true => async fn() -> number { return await slow() },\n    false => async fn() -> number { return 0 },\n  })\n}\n",
        );
        assert!(ts.contains("(() => {"), "{ts}");
        assert!(!ts.contains("(await (async () => {"), "{ts}");
    }

    #[test]
    fn mut_assigned_match_lowers_to_a_flat_switch() {
        // G25: `mut x = match` with a block arm was a hard EmitError while the
        // `let` form worked. It now mirrors `let`: no declaration, the rendered
        // lvalue is the assign target.
        let ts = emit(
            "module x\npub fn f(r: Result<number, string>) -> string {\n  let label = \"\"\n  mut label = match r {\n    Ok(n) => \"ok\",\n    Err(e) => { log(e)\n      \"err\" },\n  }\n  return label\n}\n",
        );
        assert!(ts.contains("switch (__m0.tag) {"), "{ts}");
        assert!(ts.contains("label = \"ok\";"), "{ts}");
        assert!(ts.contains("label = \"err\";"), "{ts}");
        assert!(!ts.contains("let label;"), "no re-declaration:\n{ts}");
    }

    #[test]
    fn mut_assigned_match_targets_a_field_lvalue() {
        let ts = emit(
            "module x\npub fn f(s: State, flag: bool) -> void {\n  mut s.count = match flag {\n    true => 1,\n    false => 0,\n  }\n}\n",
        );
        assert!(ts.contains("s.count = 1;"), "{ts}");
        assert!(ts.contains("s.count = 0;"), "{ts}");
    }

    #[test]
    fn empty_array_arm_is_pinned_so_the_binding_is_not_an_evolving_any() {
        // `let xs = match ... { [] => [], ... }`: a bare `[]` assigned to an
        // unannotated `let` makes TypeScript infer an evolving `any[]` and reject
        // every later read (TS7034/TS7005).
        let ts = emit(
            "module x\npub fn f(xs: Array<string>) -> Array<string> {\n  let out = match xs {\n    [] => [],\n    [head, ...rest] => rest,\n  }\n  return out\n}\n",
        );
        assert!(ts.contains("out = [] as never[];"), "{ts}");
        assert!(ts.contains("out = rest;"), "{ts}");
    }

    // Round-18 shadowing: an arm binder that shares a name with the binding the
    // match assigns to.
    const TOK_UNION: &str = "module x\npub type Tok =\n  | TPunct({ text: string })\n  | TWord({ word: string })\n";

    #[test]
    fn destructured_arm_binding_does_not_shadow_the_let_it_assigns() {
        // `const text = __m0.text; text = text;` assigned a `const` to itself and
        // dropped the value. The declaration moves to a synthesized temporary.
        let ts = emit(&format!(
            "{TOK_UNION}pub fn f(t: Tok) -> string {{\n  let text = match t {{\n    TPunct({{ text }}) => text,\n    TWord({{ word }}) => word,\n  }}\n  return text\n}}\n"
        ));
        assert!(!ts.contains("text = text;"), "{ts}");
        assert!(ts.contains("let __a0;"), "{ts}");
        assert!(ts.contains("const text = __m1.text;"), "{ts}");
        assert!(ts.contains("__a0 = text;"), "{ts}");
        assert!(ts.contains("let text = __a0;"), "{ts}");
    }

    #[test]
    fn destructured_arm_binding_does_not_shadow_the_mut_target() {
        let ts = emit(&format!(
            "{TOK_UNION}pub fn f(t: Tok) -> string {{\n  let text = \"\"\n  mut text = match t {{\n    TPunct({{ text }}) => text,\n    TWord({{ word }}) => word,\n  }}\n  return text\n}}\n"
        ));
        assert!(!ts.contains("text = text;"), "{ts}");
        assert!(ts.contains("let __a0;"), "{ts}");
        assert!(ts.contains("__a0 = text;"), "{ts}");
        assert!(ts.contains("text = __a0;"), "{ts}");
    }

    #[test]
    fn block_arm_let_does_not_shadow_the_binding_the_match_assigns() {
        // The same collision through a different door: the arm's own `let` is
        // declared in the case block and would swallow the assignment.
        let ts = emit(&format!(
            "{TOK_UNION}pub fn f(t: Tok) -> string {{\n  let text = match t {{\n    TPunct({{ text: p }}) => p,\n    TWord({{ word }}) => {{\n      let text = word\n      text\n    }},\n  }}\n  return text\n}}\n"
        ));
        assert!(!ts.contains("text = text;"), "{ts}");
        assert!(ts.contains("let __a0;"), "{ts}");
        assert!(ts.contains("let text = __a0;"), "{ts}");

        // A `match` ending a block arm assigns the same target, so a `let` or a
        // pattern in one of its arms collides from two levels down, for a `let`
        // and for a `mut`.
        for inner in [
            "Some(r) => {\n          let text = r\n          text\n        }",
            "Some(text) => text",
            "Some(r) => match r == word {\n          true => {\n            let text = r\n            text\n          },\n          false => r,\n        }",
        ] {
            let tail = format!(
                "match t {{\n    TPunct({{ text: p }}) => p,\n    TWord({{ word }}) => {{\n      match o {{\n        {inner},\n        None => word,\n      }}\n    }},\n  }}\n"
            );
            for (head, copied) in [
                ("let text = ", "let text = __a0;"),
                ("let text = \"\"\n  mut text = ", "\n  text = __a0;"),
            ] {
                let ts = emit(&format!(
                    "{TOK_UNION}pub fn f(t: Tok, o: Option<string>) -> string {{\n  {head}{tail}  return text\n}}\n"
                ));
                assert!(!ts.contains("text = text;"), "{ts}");
                assert!(ts.contains("__a0 = text;"), "{ts}");
                assert!(ts.contains(copied), "{ts}");
            }
        }
    }

    #[test]
    fn a_non_colliding_let_match_emits_the_unchanged_shape() {
        // Diff stability: only a real collision changes the output. Rebuilding
        // `examples/apps/` against the 0.1.57 binary emits byte-identical TS.
        let ts = emit(&format!(
            "{TOK_UNION}pub fn f(t: Tok) -> string {{\n  let out = match t {{\n    TPunct({{ text }}) => text,\n    TWord({{ word }}) => word,\n  }}\n  return out\n}}\n"
        ));
        assert!(ts.contains("let out;"), "{ts}");
        assert!(ts.contains("out = text;"), "{ts}");
        assert!(!ts.contains("__a0"), "{ts}");
    }

    #[test]
    fn a_renamed_object_field_does_not_count_as_binding_its_key() {
        // `TPunct({ text: p })` binds `p` and never `text`, so a `let text`
        // outside it is not a collision. Checking the key too was a false
        // positive that cost a temporary and, because the temp counter shifts,
        // renumbered every later temporary in the file.
        let ts = emit(&format!(
            "{TOK_UNION}pub fn f(t: Tok) -> string {{\n  let text = match t {{\n    TPunct({{ text: p }}) => p,\n    TWord({{ word }}) => word,\n  }}\n  return text\n}}\n"
        ));
        assert!(ts.contains("let text;"), "{ts}");
        assert!(ts.contains("const p = __m0.text;"), "{ts}");
        assert!(!ts.contains("__a0"), "{ts}");
    }

    #[test]
    fn a_for_binder_in_a_block_arm_is_not_a_collision() {
        // `for i in ...` lowers to `for (const i of ...)`, whose binding is
        // scoped to the loop and cannot reach the case block the assignment sits
        // in. Treating it as a collision cost a needless temporary and block.
        let ts = emit(&format!(
            "{TOK_UNION}pub fn f(t: Tok) -> string {{\n  let i = match t {{\n    TPunct({{ text }}) => text,\n    TWord({{ word }}) => {{\n      for i in [1, 2] {{\n        log(i)\n      }}\n      word\n    }},\n  }}\n  return i\n}}\n"
        ));
        assert!(ts.contains("let i;"), "{ts}");
        assert!(ts.contains("for (const i of [1, 2])"), "{ts}");
        assert!(!ts.contains("__a0"), "{ts}");
    }

    #[test]
    fn a_lone_binding_arm_named_like_the_let_gets_its_own_scope() {
        // The single-arm lowering emits `const <name> = <scrut>;` at the
        // statement's own level, so a temporary alone still leaves two
        // declarations of `text` in one scope (TS2451). The block is what
        // separates them.
        let ts = emit(
            "module x\npub fn f(t: string) -> string {\n  let text = match t {\n    text => text,\n  }\n  return text\n}\n",
        );
        assert!(ts.contains("let __a0;"), "{ts}");
        assert!(ts.contains("  {\n"), "expected a scoping block:\n{ts}");
        assert!(ts.contains("const text = t;"), "{ts}");
        assert!(ts.contains("let text = __a0;"), "{ts}");
    }

    #[test]
    fn an_arm_binding_named_like_the_mut_lvalue_root_is_routed_through_a_temp() {
        // `mut s.count = match ... { Ok(s) => ... }` would assign through the
        // arm's `s`, not the outer one.
        let ts = emit(
            "module x\npub type S = { count: number }\npub fn f(s: S, r: Result<number, string>) -> void {\n  mut s.count = match r {\n    Ok(s) => s,\n    Err(e) => 0,\n  }\n  return void\n}\n",
        );
        assert!(ts.contains("let __a0;"), "{ts}");
        assert!(ts.contains("s.count = __a0;"), "{ts}");
    }

    #[test]
    fn break_in_a_mut_bound_match_arm_labels_the_loop() {
        // The `mut x = match` statement lowering puts the arm's `break` inside a
        // `switch`, so the loop needs a label for the jump to reach it.
        let ts = emit(
            "module x\nimport std/option { Option, Some, None }\npub fn f(xs: Array<Option<string>>) -> string {\n  let found = \"\"\n  for x in xs {\n    mut found = match x {\n      Some(s) => s,\n      None => break,\n    }\n  }\n  return found\n}\n",
        );
        assert!(ts.contains("__loop0: for (const x of xs) {"), "{ts}");
        assert!(ts.contains("break __loop0;"), "{ts}");
    }

    #[test]
    fn break_in_a_let_bound_match_arm_labels_the_loop() {
        let ts = emit(
            "module x\nimport std/option { Option, Some, None }\npub fn f(xs: Array<Option<string>>) -> string {\n  for x in xs {\n    let found = match x {\n      Some(s) => s,\n      None => break,\n    }\n    log(found)\n  }\n  return \"\"\n}\n",
        );
        assert!(ts.contains("__loop0: for (const x of xs) {"), "{ts}");
        assert!(ts.contains("break __loop0;"), "{ts}");
    }

    #[test]
    fn self_referential_mut_match_in_a_loop_has_no_circular_inference() {
        // Gap 2 / TS7024: `mut on = match on { ... }` inside a loop used to emit
        // an untyped IIFE whose inferred return type referenced the variable
        // being inferred. A flat assignment has no inference cycle.
        let ts = emit(
            "module x\npub fn f(xs: Array<number>) -> bool {\n  let on = false\n  for i in xs {\n    mut on = match on {\n      true => false,\n      false => true,\n    }\n  }\n  return on\n}\n",
        );
        assert!(ts.contains("on = false;"), "{ts}");
        assert!(ts.contains("on = true;"), "{ts}");
        assert!(!ts.contains("() => {"), "no arrow wrapper:\n{ts}");
    }

    #[test]
    fn match_object_pattern_binds_spread_fields() {
        let ts = emit(
            "module x\npub type E =\n  | NetworkError({ url: string, status: number })\n  | NotFound({ id: string })\npub fn show(e: E) -> string {\n  return match e {\n    NetworkError({ url, status }) => url,\n    NotFound({ id }) => id,\n  }\n}\n",
        );
        assert!(ts.contains("case \"NetworkError\": {"), "{ts}");
        assert!(ts.contains("const url = __m0.url;"), "{ts}");
        assert!(ts.contains("const status = __m0.status;"), "{ts}");
        assert!(ts.contains("return url;"), "{ts}");
    }

    #[test]
    fn two_match_statements_use_distinct_temporaries() {
        let ts = emit(
            "module x\npub fn f(a: Result<number, string>, b: Result<number, string>) -> number {\n  match a {\n    Ok(x) => log(x),\n    Err(e) => log(e),\n  }\n  return match b {\n    Ok(y) => y,\n    Err(e) => 0,\n  }\n}\n",
        );
        assert!(ts.contains("const __m0 = a;"), "{ts}");
        assert!(ts.contains("const __m1 = b;"), "{ts}");
    }

    #[test]
    fn two_catch_all_arms_are_rejected() {
        // Two `else` arms would emit two `default:` clauses (TS1113).
        let err = emit_err(
            "module x\npub type E =\n  | A({ x: number })\n  | B({ y: number })\npub fn f(e: E) -> number {\n  return match e {\n    A({ x }) => x,\n    else => 1,\n    else => 2,\n  }\n}\n",
        );
        assert!(
            matches!(err, EmitError::Unsupported { construct, .. } if construct.contains("catch-all")),
            "got {err:?}"
        );
    }

    #[test]
    fn two_arms_reaching_the_same_case_label_are_rejected() {
        // Two arms on one tag whose payload patterns are both plain bindings
        // emit `case "Err":` twice. JavaScript runs the first for every value
        // and `tsc --strict` says nothing, which is how every miscompile in this
        // class shipped green. E0305 refuses the switch instead.
        let err = emit_err(
            "module x\nimport std/result { Result, Ok, Err }\npub fn f(r: Result<int, string>) -> string {\n  return match r {\n    Err(e) => e,\n    Err(other) => other,\n    Ok(v) => \"ok\",\n  }\n}\n",
        );
        assert!(
            matches!(&err, EmitError::DuplicateMatchCase { tag, .. } if tag == "Err"),
            "got {err:?}"
        );
    }

    #[test]
    fn statement_block_arm_emits_block_statements() {
        let ts = emit(
            "module x\npub type E = A | B\npub fn f(e: E) -> number {\n  match e {\n    A => {\n      let x = 1\n      return x\n    },\n    B => {\n      return 2\n    },\n  }\n  return 0\n}\n",
        );
        assert!(ts.contains("case \"A\": {"), "{ts}");
        assert!(ts.contains("let x = 1;"), "{ts}");
        assert!(ts.contains("return x;"), "{ts}");
        // The block returns, so no dead `break;` is appended after the return.
        assert!(!ts.contains("return x;\n      break;"), "{ts}");
    }

    #[test]
    fn statement_block_arm_without_return_gets_break() {
        let ts = emit(
            "module x\npub type E = A | B\npub fn nop(n: number) -> void { return void }\npub fn f(e: E) -> void {\n  match e {\n    A => {\n      nop(1)\n    },\n    B => {\n      nop(2)\n    },\n  }\n  return void\n}\n",
        );
        assert!(ts.contains("nop(1);"), "{ts}");
        assert!(ts.contains("break;"), "{ts}");
    }

    #[test]
    fn return_match_block_arm_implicitly_returns_its_tail() {
        // A block arm in a `return match` whose last statement is a bare
        // expression implicitly returns that value (like Rust), rather than
        // being rejected for not ending in `return`.
        let ts = emit(
            "module x\npub type E = A | B\npub fn f(e: E) -> number {\n  return match e {\n    A => {\n      let x = 1\n      x\n    },\n    B => 2,\n  }\n}\n",
        );
        assert!(ts.contains("case \"A\": {"), "{ts}");
        assert!(ts.contains("let x = 1;"), "{ts}");
        assert!(ts.contains("return x;"), "{ts}");
        assert!(ts.contains("return 2;"), "{ts}");
    }

    #[test]
    fn function_body_implicitly_returns_its_tail_expression() {
        // A non-void function whose body ends in a bare expression returns that
        // value (implicit tail return). Without this the value is dropped and
        // the function falls off the end, which `tsc --strict` rejects (TS2355).
        let ts = emit("module x\npub fn f() -> number {\n  let y = 1\n  y + 41\n}\n");
        assert!(ts.contains("let y = 1;"), "{ts}");
        assert!(ts.contains("return (y + 41);"), "{ts}");
    }

    #[test]
    fn tail_match_in_a_function_body_returns_each_arm_value() {
        // Example 04's `run` shape: the function body is a bare `match` whose
        // arms end in bare expressions. The match is in tail position, so each
        // arm `return`s its value rather than dropping it.
        let ts = emit(
            "module x\npub type E = A | B\npub fn f(e: E) -> number {\n  match e {\n    A => 0,\n    B => 1,\n  }\n}\n",
        );
        assert!(ts.contains("switch (__m0.tag) {"), "{ts}");
        assert!(ts.contains("return 0;"), "{ts}");
        assert!(ts.contains("return 1;"), "{ts}");
    }

    #[test]
    fn void_function_runs_its_tail_for_effect() {
        // A `void` function does not implicitly return; its tail expression
        // runs for effect.
        let ts = emit("module x\npub fn f() -> void {\n  log(1)\n}\n");
        assert!(ts.contains("log(1);"), "{ts}");
        assert!(!ts.contains("return"), "{ts}");
    }

    #[test]
    fn honest_generic_return_is_not_cast() {
        // A function whose return type is just its own generic parameter is
        // checked precisely by tsc — no cast. The pre-0.1.10 blanket cast on
        // any generic return is gone (D28).
        let ts = emit("module x\npub fn id<T>(x: T) -> T { return x }\n");
        assert!(ts.contains("return x;"), "{ts}");
        assert!(!ts.contains("as T"), "honest generic return is cast-free: {ts}");
    }

    #[test]
    fn infer_output_return_carries_the_one_cast_and_alias() {
        // A return type mentioning `infer_output<S>` (D28) is the single case that
        // still casts: the combinator asserts a dynamically-built value matches
        // the shape-derived type. The module also gets the injected mapped-type
        // alias `infer_output` lowers to.
        let ts = emit(
            "module x\npub fn s<Shape: Record<string, Schema<unknown>>>(shape: Shape) -> Schema<infer_output<Shape>> {\n  return shape\n}\n",
        );
        assert!(
            ts.contains("type __GlyphInferOutput<S> = { [K in keyof S]: S[K] extends { parse(input: unknown): infer R } ? (Extract<R, { tag: \"Ok\" }> extends { value: infer V } ? V : never) : never };"),
            "{ts}"
        );
        assert!(
            ts.contains(": Schema<__GlyphInferOutput<Shape>> {"),
            "return type lowers infer_output: {ts}"
        );
        assert!(
            ts.contains("as Schema<__GlyphInferOutput<Shape>>;"),
            "the one boundary cast: {ts}"
        );
    }

    #[test]
    fn infer_output_cast_reaches_every_return_a_match_lowers_to() {
        // `return match { ... }` lowers to a `switch` whose arms carry their own
        // `return`, and a tail `E?` returns the unwrapped payload. Both bypassed
        // `emit_return`, so the one D28 boundary cast never reached them and the
        // combinator's own body failed `tsc`. Every `return` a function with an
        // `infer_output` return type emits carries the cast.
        let ts = emit(
            "module x\npub fn s<Shape: Record<string, Schema<unknown>>>(shape: Shape, ok: bool) -> Result<infer_output<Shape>, string> {\n  return match ok {\n    true => Ok(shape),\n    false => Err(\"no\"),\n  }\n}\n",
        );
        assert!(
            ts.contains("return Ok(shape) as Result<__GlyphInferOutput<Shape>, string>;"),
            "the `Ok` arm carries the boundary cast: {ts}"
        );
        assert!(
            ts.contains("return __glyph_err(\"no\") as Result<__GlyphInferOutput<Shape>, string>;")
                || ts.contains("return Err(\"no\") as Result<__GlyphInferOutput<Shape>, string>;"),
            "the `Err` arm carries the boundary cast: {ts}"
        );
    }

    #[test]
    fn infer_output_cast_reaches_a_tail_try_return() {
        // The other `return` that bypassed `emit_return`: a tail `E?` in return
        // position, which returns the unwrapped `Ok` payload directly.
        let ts = emit(
            "module x\npub fn s<Shape: Record<string, Schema<unknown>>>(r: Result<infer_output<Shape>, string>) -> infer_output<Shape> {\n  r?\n}\n",
        );
        assert!(
            ts.contains("return __r0.value as __GlyphInferOutput<Shape>;"),
            "the tail `?` return carries the boundary cast: {ts}"
        );
    }

    #[test]
    fn bounded_generic_emits_an_extends_clause() {
        // `<T: Bound>` lowers to a TS `extends` clause; tsc enforces the bound.
        let ts = emit(
            "module x\npub type Named = { name: string }\npub fn label<T: Named>(x: T) -> string {\n  return x.name\n}\n",
        );
        assert!(
            ts.contains("export function label<T extends Named>(x: T): string {"),
            "{ts}"
        );
    }

    #[test]
    fn unbounded_generic_has_no_extends() {
        let ts = emit("module x\npub fn id<T>(x: T) -> T { return x }\n");
        assert!(ts.contains("export function id<T>("), "{ts}");
        assert!(!ts.contains("extends"), "no bound, no extends: {ts}");
    }

    #[test]
    fn non_generic_return_is_not_cast() {
        // A non-generic return type is checked precisely, no cast.
        let ts = emit("module x\npub fn f() -> number { return 1 }\n");
        assert!(ts.contains("return 1;"), "{ts}");
        assert!(!ts.contains(" as number"), "{ts}");
    }

    #[test]
    fn a_returned_lambda_body_does_not_inherit_the_infer_output_cast() {
        // The one `infer_output` boundary cast sits on the function's own
        // returned value; a lambda the function returns keeps its own (un-cast)
        // returns — the sub-emitter resets `return_cast`.
        let ts = emit(
            "module x\npub fn mk<Shape: Record<string, Schema<unknown>>>(v: Shape) -> fn() -> infer_output<Shape> {\n  return fn() { v }\n}\n",
        );
        // The function return is cast; the lambda's `v` is not.
        assert!(ts.contains("as () => __GlyphInferOutput<Shape>;"), "{ts}");
        assert!(!ts.contains("v as "), "{ts}");
    }

    #[test]
    fn value_position_block_arm_lowers_to_a_switch() {
        // F5: `let x = match { ... None => return Err(...) }` (a block arm that
        // returns from the function) lowers to a statement `switch` that declares
        // and assigns the binding, not a value IIFE that would capture the
        // `return`.
        let ts = emit(
            "module x\nimport std/result { Result, Ok, Err }\nimport std/option { Option, Some, None }\npub fn f(o: Option<string>) -> Result<string, string> {\n  let x = match o {\n    Some(s) => s,\n    None => return Err(\"none\"),\n  }\n  return Ok(x)\n}\n",
        );
        assert!(ts.contains("let x"), "the binding is declared up front:\n{ts}");
        assert!(ts.contains("switch"), "lowered to a statement switch:\n{ts}");
        assert!(ts.contains("x = s;"), "a value arm assigns the binding:\n{ts}");
        assert!(
            ts.contains("return Err(\"none\");"),
            "the return arm returns from the function, not an arrow:\n{ts}"
        );
    }

    #[test]
    fn bare_variant_match_lowers_to_cases() {
        // With the scrutinee type known, `Idle`/`Busy` are recognized as
        // no-payload variants and become `case` labels (not bindings).
        let ts = emit(
            "module x\npub type S = Idle | Busy\npub fn f(s: S) -> number {\n  return match s {\n    Idle => 0,\n    Busy => 1,\n  }\n}\n",
        );
        assert!(ts.contains("switch (__m0.tag) {"), "{ts}");
        assert!(ts.contains("case \"Idle\": {"), "{ts}");
        assert!(ts.contains("case \"Busy\": {"), "{ts}");
    }

    #[test]
    fn mixed_bare_and_payload_variant_match_lowers() {
        // Example 03's SearchState shape: bare `Idle`/`Loading` plus payload
        // `Loaded({ users })` / `Failed({ message })`.
        let ts = emit(
            "module x\npub type State =\n  | Idle\n  | Loading\n  | Loaded({ users: number })\n  | Failed({ message: string })\npub fn show(s: State) -> number {\n  return match s {\n    Idle => 0,\n    Loading => 1,\n    Loaded({ users }) => users,\n    Failed({ message }) => 2,\n  }\n}\n",
        );
        assert!(ts.contains("case \"Idle\": {"), "{ts}");
        assert!(ts.contains("case \"Loaded\": {"), "{ts}");
        assert!(ts.contains("const users = __m0.users;"), "{ts}");
    }

    #[test]
    fn single_name_bind_of_record_payload_binds_the_whole_object() {
        // `Valid(v)` over a record-payload variant must bind `v` to the flat
        // scrutinee object (the fields are spread as `{ tag, ...fields }`), NOT
        // read `.value`, which does not exist. A single-value payload (`Ok(x)`)
        // still reads `.value`.
        let ts = emit(
            "module x\npub type Row =\n  | Valid({ id: string, amount: number })\n  | Invalid({ id: string })\npub fn amt(r: Row) -> number {\n  return match r {\n    Valid(v) => v.amount,\n    Invalid(_) => 0,\n  }\n}\n",
        );
        assert!(ts.contains("case \"Valid\": {"), "{ts}");
        assert!(ts.contains("const v = __m0;"), "{ts}");
        assert!(!ts.contains("const v = __m0.value;"), "{ts}");
    }

    #[test]
    fn nested_single_name_bind_of_record_payload_binds_the_whole_object() {
        // The nested case: `Err(BadQty(b))` over a `Result` whose `E` is a union
        // with a record-payload variant. The inner match's scrutinee is a
        // synthesized temp the TypeMap doesn't know, so without the payload-type
        // side table the bind would wrongly read `.value` off the flat object.
        let ts = emit(
            "module x\nimport std/result { Result, Ok, Err }\npub type OrderError =\n  | Empty\n  | BadQty({ sku: string, qty: number })\npub fn describe(r: Result<number, OrderError>) -> string {\n  return match r {\n    Ok(v) => \"ok\",\n    Err(Empty) => \"empty\",\n    Err(BadQty(b)) => b.sku,\n  }\n}\n",
        );
        assert!(ts.contains("case \"BadQty\": {"), "{ts}");
        // The whole flattened payload object, not a non-existent `.value`.
        assert!(
            ts.contains("const b = __m") && !ts.contains("const b = __m0.value") && !ts.contains("const b = __m1.value") && !ts.contains("const b = __m2.value") && !ts.contains("const b = __m3.value"),
            "expected `const b = __mN;` (whole object), not `.value`:\n{ts}"
        );
    }

    #[test]
    fn single_name_bind_of_single_value_payload_reads_value() {
        // A user variant whose payload is a single (non-record) value stores it
        // under `value`, so `Wrap(v)` must read `.value`.
        let ts = emit(
            "module x\npub type Box =\n  | Wrap(number)\n  | Empty\npub fn f(b: Box) -> number {\n  return match b {\n    Wrap(v) => v,\n    Empty => 0,\n  }\n}\n",
        );
        assert!(ts.contains("const v = __m0.value;"), "{ts}");
    }

    #[test]
    fn nested_constructor_pattern_emits_a_grouped_inner_switch() {
        // Example 02's shape: `Err(NetworkError({ status }))` over `Result<T,
        // FeedError>` dispatches the outer Ok/Err tag, then the Err payload's
        // inner FeedError tag. The three `Err(..)` arms collapse to one outer
        // `case "Err"` carrying an inner switch.
        let ts = emit(
            "module x\npub type FeedError =\n  | NetworkError({ status: number })\n  | DecodeError({ reason: string })\npub fn handle(r: Result<number, FeedError>) -> number {\n  return match r {\n    Ok(v) => v,\n    Err(NetworkError({ status })) => status,\n    Err(DecodeError({ reason })) => 0,\n  }\n}\n",
        );
        assert!(ts.contains("case \"Ok\": {"), "{ts}");
        assert!(ts.contains("case \"NetworkError\": {"), "{ts}");
        assert!(ts.contains("case \"DecodeError\": {"), "{ts}");
        assert!(ts.contains("const status = "), "{ts}");
        // The three `Err(..)` arms collapse to a single outer `case "Err"`.
        assert_eq!(ts.matches("case \"Err\"").count(), 1, "{ts}");
    }

    #[test]
    fn lambda_returns_its_tail_and_infers_unannotated_params() {
        // A lambda yields its tail expression like a function, and an
        // un-annotated parameter emits without a type so TS infers it from the
        // call-site context rather than being pinned to `unknown`.
        let ts = emit(
            "module x\npub fn apply(f: fn(n: number) -> number) -> number { return f(1) }\npub fn use_it() -> number {\n  return apply(fn(n) { n + 1 })\n}\n",
        );
        assert!(ts.contains("(n) => {"), "{ts}");
        assert!(ts.contains("return (n + 1);"), "{ts}");
    }

    #[test]
    fn explicitly_typed_lambda_param_keeps_its_annotation() {
        let ts = emit(
            "module x\npub fn apply(f: fn(n: number) -> number) -> number { return f(1) }\npub fn use_it() -> number {\n  return apply(fn(n: number) { n + 1 })\n}\n",
        );
        assert!(ts.contains("(n: number) => {"), "{ts}");
    }

    /// Record 130: a written `unknown` is a declared type, and it is emitted,
    /// so `tsc` holds the body to it as Glyph does. It used to be read as an
    /// omitted annotation and dropped, and `tsc` then inferred `number` for a
    /// parameter the program declared `unknown`. The omitted form still emits
    /// bare, so `tsc` infers it from the call site.
    #[test]
    fn written_unknown_lambda_param_is_emitted_and_omitted_stays_bare() {
        let ts = emit(
            "module x\nimport std/array\npub fn f(xs: Array<number>) -> Array<number> {\n  return array.map(xs, fn(p: unknown) -> number { return p + 1 })\n}\npub fn g(xs: Array<number>) -> Array<number> {\n  return array.map(xs, fn(q) -> number { return q + 1 })\n}\n",
        );
        assert!(ts.contains("(p: unknown): number => {"), "{ts}");
        assert!(ts.contains("(q): number => {"), "{ts}");
    }

    #[test]
    fn component_emits_a_react_function_with_create_element() {
        let ts = emit(
            "module x\npub component Greeting(props: { name: string }) -> Component {\n  return <div class=\"g\">{props.name}</div>\n}\n",
        );
        assert!(ts.contains("import * as React from \"react\";"), "{ts}");
        assert!(
            ts.contains("export function Greeting(props: { name: string }): React.ReactNode {"),
            "{ts}"
        );
        assert!(
            ts.contains("return __glyph_el(\"div\", { className: \"g\", children: props.name });"),
            "{ts}"
        );
    }

    /// G247. The prelude `Component` is a rendered React element, and TypeScript
    /// has no `Component` in scope to mean it: written verbatim it was `TS2304`.
    /// It lowers to `React.ReactNode` wherever a type is written, because a
    /// component may return the `null` a lone `<if>` lowers to or the array a
    /// `<for>` maps to, which `React.ReactElement` and `React.JSX.Element`
    /// both refuse.
    #[test]
    fn prelude_component_lowers_to_react_node_in_every_type_position() {
        let ts = emit(
            "module x
             pub type Slot = { header: Component, alt: Component | string }
             pub type View = Component
             pub fn wrap(c: Component) -> Component {\n  return <div>{c}</div>\n}
             pub fn many(xs: Array<Component>) -> Option<Component> {\n  return None\n}
             pub fn pick(f: fn(s: Slot) -> Component) -> View {\n  return <p>x</p>\n}
",
        );
        for want in [
            "export type Slot = { header: React.ReactNode; alt: React.ReactNode | string };",
            "export type View = React.ReactNode;",
            "export function wrap(c: React.ReactNode): React.ReactNode {",
            "export function many(xs: Array<React.ReactNode>): Option<React.ReactNode> {",
            "export function pick(f: (s: Slot) => React.ReactNode): View {",
        ] {
            assert!(ts.contains(want), "missing `{want}` in:\n{ts}");
        }
        assert!(!ts.contains(": Component"), "{ts}");
        assert!(ts.contains("import * as React from \"react\";"), "{ts}");
    }

    /// D19: a component written without a return type returns the prelude
    /// `Component`, so it is emitted with the type `-> Component` writes. A
    /// plain `fn` with no annotation is left for TypeScript to infer.
    #[test]
    fn an_unannotated_component_is_emitted_returning_react_node() {
        let ts = emit(
            "module x\npub component Bare(props: { n: number }) {\n  return <p>{props.n}</p>\n}\n\
             pub fn later() {\n  print(\"x\")\n}\n",
        );
        assert!(
            ts.contains("export function Bare(props: { n: number }): React.ReactNode {"),
            "{ts}"
        );
        assert!(ts.contains("export function later() {"), "{ts}");
    }

    /// A user's own `Component` is not the prelude's. React's class imported by
    /// name and a module's own `type Component` both render as written, so the
    /// lowering never rewrites a binding the module chose.
    #[test]
    fn a_users_own_component_type_is_left_as_written() {
        let imported = emit(
            "module x
import react { Component }
pub fn f(c: Component) -> Component {\n  return c\n}
",
        );
        assert!(
            imported.contains("export function f(c: Component): Component {"),
            "{imported}"
        );
        assert!(!imported.contains("ReactNode"), "{imported}");
        let local = emit(
            "module x
pub type Component = { name: string }
             pub fn f(c: Component, o: { u: Component | string }) -> Component {\n  return c\n}
",
        );
        assert!(
            local.contains("export function f(c: Component, o: { u: Component | string }): Component {"),
            "{local}"
        );
        assert!(!local.contains("ReactNode"), "{local}");
        assert!(!local.contains("import * as React"), "{local}");
    }

    /// A fragment lowers to `React.Fragment` and the prelude `Component` to
    /// `React.ReactNode`, so a module that writes either imports the React
    /// namespace even when it declares no `component`. Before, only a
    /// `component` declaration did, and a module of JSX-returning `fn`s failed
    /// `tsc` with `Cannot find name 'React'`. A module that writes neither
    /// imports nothing.
    #[test]
    fn jsx_or_the_prelude_component_imports_react_without_a_component_decl() {
        let jsx = emit("module x
pub fn view() -> Component {\n  return <p>hi</p>\n}
");
        assert!(jsx.contains("import * as React from \"react\";"), "{jsx}");
        assert!(jsx.contains("export function view(): React.ReactNode {"), "{jsx}");
        let ty_only = emit("module x
pub fn pass(c: Component) -> Component {\n  return c\n}
");
        assert!(ty_only.contains("import * as React from \"react\";"), "{ty_only}");
        let lambda = emit(
            "module x
pub fn later() -> fn() -> string {\n  return fn() { let e = <b>x</b>\n \"s\" }\n}
",
        );
        // An element alone names no `React`: it imports the element
        // constructors instead (D86).
        assert!(!lambda.contains("import * as React"), "{lambda}");
        assert!(
            lambda.contains("import { __glyph_el, __glyph_els } from \"./.glyph-runtime/internal/react\";"),
            "{lambda}"
        );
        let plain = emit("module x
pub fn n() -> number {\n  return 1\n}
");
        assert!(!plain.contains("React"), "{plain}");
    }

    #[test]
    fn jsx_fragment_lowers_to_react_fragment() {
        let ts = emit(
            "module x\npub component P(props: { name: string }) -> Component {\n  return <>\n    <h1>{props.name}</h1>\n    <p>{\"body\"}</p>\n  </>\n}\n",
        );
        assert!(ts.contains("import * as React from \"react\";"), "{ts}");
        assert!(
            ts.contains("__glyph_els(React.Fragment, { children: ["),
            "fragment lowers to React.Fragment: {ts}"
        );
        assert!(ts.contains("__glyph_el(\"h1\", { children: props.name })"), "{ts}");
    }

    /// A component element with no attributes passes `{}`, so `tsc` checks
    /// it against the props type; `null` is accepted for any component by
    /// React's declaration, which let `<Card />` compile with required props
    /// unwritten and crash at render. An intrinsic and a fragment keep `null`.
    #[test]
    fn an_attribute_less_component_element_passes_an_empty_props_object() {
        let ts = emit(
            "module x\npub component Inner() -> Component {\n  return <div />\n}\n\
             pub component Outer() -> Component {\n  return <section><Inner /><Inner>{\"kid\"}</Inner><>{\"f\"}</></section>\n}\n",
        );
        assert!(ts.contains("__glyph_el(Inner, {})"), "{ts}");
        assert!(ts.contains("__glyph_el(Inner, { children: \"kid\" })"), "{ts}");
        assert!(ts.contains("__glyph_el(\"div\", {})"), "{ts}");
        assert!(ts.contains("__glyph_els(\"section\", { children: ["), "{ts}");
        assert!(ts.contains("__glyph_el(React.Fragment, { children: \"f\" })"), "{ts}");
        assert!(!ts.contains("null"), "{ts}");
    }

    /// G709, G710 (record 224). A keyed `<for>` whose body is not one
    /// intrinsic, component or fragment element is grouped under its key in a
    /// Fragment: a lone `<if>` or `<match>` used to panic the emitter, and a
    /// body of two elements used to drop the key without a word. A body that
    /// is one element still takes the key itself.
    #[test]
    fn a_keyed_for_body_that_is_not_one_element_is_a_keyed_fragment() {
        let ts = emit(
            "module x\ntype M = A | B\n\
             pub component L(props: { xs: Array<string>, ms: Array<M>, }) -> Component {\n  return <div>\n\
             <for x in={props.xs} key={x}>\n<if cond={x == \"\"}><b>e</b></if>\n</for>\n\
             <for m in={props.ms} key={1}>\n<match value={m}>\n<case A><b>a</b></case>\n<case B><i>b</i></case>\n</match>\n</for>\n\
             <for x in={props.xs} key={x}>\n<dt>{x}</dt>\n<dd>{x}</dd>\n</for>\n\
             <for x in={props.xs} key={x}>{x}</for>\n\
             <for x in={props.xs} key={x}>\n<li>{x}</li>\n</for>\n\
             </div>\n}\n",
        );
        assert!(ts.contains("props.xs.map((x) => __glyph_el(React.Fragment, { children: ((__glyph_eq(x, \"\")) ? __glyph_el(\"b\", { children: \"e\" }) : null) }, x))"), "{ts}");
        assert!(ts.contains("props.ms.map((m) => __glyph_el(React.Fragment, { children: "), "{ts}");
        assert!(ts.contains("props.xs.map((x) => __glyph_els(React.Fragment, { children: [__glyph_el(\"dt\", { children: x }), __glyph_el(\"dd\", { children: x })] }, x))"), "{ts}");
        assert!(ts.contains("props.xs.map((x) => __glyph_el(React.Fragment, { children: x }, x))"), "{ts}");
        assert!(ts.contains("props.xs.map((x) => __glyph_el(\"li\", { children: x }, x))"), "{ts}");
    }

    #[test]
    fn member_expression_jsx_name_emits_the_dotted_type() {
        // `<Ctx.Provider value={x}>` — a namespaced component (React Context).
        let ts = emit(
            "module x\npub component T(props: { v: string }) -> Component {\n  return <Ctx.Provider value={props.v}>\n    <span>{\"c\"}</span>\n  </Ctx.Provider>\n}\n",
        );
        assert!(
            ts.contains("__glyph_el(Ctx.Provider, { value: props.v, children: "),
            "dotted element name emits as the element's type: {ts}"
        );
    }

    #[test]
    fn jsx_text_keeps_the_space_between_text_and_an_interpolated_expr() {
        // JSX whitespace rules keep a single significant space between text and
        // an `{expr}` child on the same line. Trimming both would render
        // "HelloAlicewelcome"; the space before and after `{name}` must survive.
        let ts = emit(
            "module x\npub component W(props: { name: string }) -> Component {\n  return <p>Hello {props.name} and welcome</p>\n}\n",
        );
        assert!(
            ts.contains("__glyph_els(\"p\", { children: [\"Hello \", props.name, \" and welcome\"] })"),
            "{ts}"
        );
    }

    #[test]
    fn jsx_text_on_its_own_line_after_a_child_drops_its_indentation() {
        // A text run on a line of its own is indented layout, not text, under
        // JSX's rules, whichever child it follows. Below an element or an
        // `{expr}` it used to keep its indentation, because the child's parser
        // consumed the newline and the run looked like it continued the line.
        for child in ["<b>x</b>", "{props.n}"] {
            let ts = emit(&format!(
                "module x\npub component W(props: {{ n: number }}) -> Component {{\n  return <p>\n    {child}\n    and\n  </p>\n}}\n"
            ));
            assert!(ts.contains(", \"and\"] })"), "after `{child}`: {ts}");
        }
    }

    #[test]
    fn jsx_text_keeps_a_bare_dollar_sign_verbatim() {
        // A literal `$` in JSX text (e.g. a price) is ordinary text: JSX uses
        // single-brace `{expr}` interpolation, so `$` carries no meaning and
        // must not be a lex error. It should survive into the emitted text run.
        let ts = emit(
            "module x\npub component Price() -> Component {\n  return <div><span>Cost: $5 today</span></div>\n}\n",
        );
        assert!(
            ts.contains("__glyph_el(\"span\", { children: \"Cost: $5 today\" })"),
            "{ts}"
        );
    }

    #[test]
    fn intrinsic_jsx_class_and_on_event_attrs_map_to_react_dom_props() {
        // On an intrinsic DOM element, Glyph's snake_case idiom must lower to the
        // React DOM prop names, or the handler never wires up and `class` is
        // dropped by React. `class` -> `className`, `on_click` -> `onClick`,
        // `on_input` -> `onInput`.
        let ts = emit(
            "module x\npub component B() -> Component {\n  return <button class=\"x\" on_click={fn() { void }}>hi</button>\n}\n",
        );
        assert!(ts.contains("className: \"x\""), "class not remapped: {ts}");
        assert!(ts.contains("onClick: () =>"), "on_click not remapped: {ts}");
        assert!(!ts.contains("class: "), "verbatim class leaked: {ts}");
        assert!(!ts.contains("on_click:"), "verbatim on_click leaked: {ts}");
    }

    #[test]
    fn component_attrs_are_not_remapped_to_react_dom_props() {
        // On a component (not an intrinsic element), an attribute is a
        // user-defined prop name and must pass through verbatim; remapping
        // `on_select` -> `onSelect` would break the component that reads
        // `props.on_select`.
        let ts = emit(
            "module x\npub type P = { on_select: fn() -> void }\npub component Row(props: P) -> Component { return <button>x</button> }\npub component List() -> Component {\n  return <Row on_select={fn() { void }} />\n}\n",
        );
        assert!(ts.contains("on_select: () =>"), "component prop remapped: {ts}");
        assert!(!ts.contains("onSelect"), "component prop remapped: {ts}");
    }

    /// A `<match>` lowers through the expression-position `match` path, one
    /// arm per `<case>`, so a case binds what the same arm binds: a record
    /// payload's field off the flat tag object, a positional payload off
    /// `value`, a whole record payload as the tag object itself.
    #[test]
    fn jsx_match_lowers_each_case_as_a_match_arm() {
        let ts = emit(
            "module x\npub type S =\n  | Idle\n  | Loaded({ items: number })\n  | Named(string)\n  | Whole({ a: number })\npub component V(props: { s: S }) -> Component {\n  return <match value={props.s}>\n    <case Idle><p>idle</p></case>\n    <case Loaded({ items })><p>{items}</p></case>\n    <case Named(n)><p>{n}</p></case>\n    <case Whole(w)><p>{w.a}</p></case>\n  </match>\n}\n",
        );
        assert!(ts.contains("const __m0 = props.s;"), "{ts}");
        assert!(ts.contains("switch (__m0.tag) {"), "{ts}");
        assert!(ts.contains("case \"Idle\": {\n"), "{ts}");
        assert!(ts.contains("return __glyph_el(\"p\", { children: \"idle\" });"), "{ts}");
        assert!(ts.contains("const items = __m0.items;"), "{ts}");
        assert!(ts.contains("const n = __m0.value;"), "{ts}");
        assert!(ts.contains("const w = __m0;"), "{ts}");
        assert!(ts.contains("default: throw new Error(\"non-exhaustive match\");"), "{ts}");
    }

    /// A refutable case (D44) turns the lowering into the exclusive if-chain a
    /// refutable arm does, so the second `Done` case runs when the first's
    /// field test fails.
    #[test]
    fn a_refutable_jsx_case_lowers_to_the_arm_if_chain() {
        let ts = emit(
            "module x\npub type R =\n  | Pending\n  | Done({ status: number, body: string })\npub component V(props: { r: R }) -> Component {\n  return <match value={props.r}>\n    <case Pending><p>wait</p></case>\n    <case Done({ status: 404 })><p>missing</p></case>\n    <case Done({ body })><p>{body}</p></case>\n  </match>\n}\n",
        );
        assert!(ts.contains("} else if (__m0.tag === \"Done\" && __m0.status === 404) {"), "{ts}");
        assert!(ts.contains("} else if (__m0.tag === \"Done\") {"), "{ts}");
        assert!(ts.contains("const body = __m0.body;"), "{ts}");
    }

    #[test]
    fn jsx_if_else_lowers_to_a_ternary() {
        let ts = emit(
            "module x\npub component V(props: { flag: bool }) -> Component {\n  return <div>\n    <if cond={props.flag}><p>yes</p></if>\n    <else><p>no</p></else>\n  </div>\n}\n",
        );
        assert!(
            ts.contains("(props.flag ? __glyph_el(\"p\", { children: \"yes\" }) : __glyph_el(\"p\", { children: \"no\" }))"),
            "{ts}"
        );
    }

    #[test]
    fn non_adjacent_else_reports_the_adjacency_rule_not_a_missing_feature() {
        // A sibling element between an `<if>` and its `<else>` breaks the
        // pairing (D6 adjacency rule). The diagnostic must name that rule and
        // must not frame it as an unimplemented feature.
        let err = emit_err(
            "module f\npub component Sep(props: { show: bool }) -> Component {\n  return <div>\n    <if cond={props.show}><span>yes</span></if>\n    <p>middle</p>\n    <else><span>no</span></else>\n  </div>\n}\n",
        );
        assert!(matches!(err, EmitError::MisplacedElse { .. }), "{err:?}");
        assert_eq!(err.code(), "E0301");
        let msg = format!("{err}");
        assert_eq!(msg, "an `<else>` must immediately follow its `<if>`");
        assert!(!msg.contains("not implemented"), "{msg}");
        assert!(err.note().unwrap().contains("immediately following sibling"));
    }

    #[test]
    fn jsx_for_lowers_to_map_with_key_merged() {
        let ts = emit(
            "module x\npub component V(props: { xs: Array<string> }) -> Component {\n  return <ul>\n    <for x in={props.xs} key={x}><li>{x}</li></for>\n  </ul>\n}\n",
        );
        assert!(
            ts.contains("props.xs.map((x) => __glyph_el(\"li\", { children: x }, x))"),
            "{ts}"
        );
    }

    #[test]
    fn nested_match_in_an_arm_tail_lowers_as_a_statement_switch() {
        // Example 04's `main` shape: a `match` that is the whole body of an arm
        // sits in tail position and inherits the arm's termination, lowering as
        // a nested statement `switch` rather than a value IIFE. That is what
        // lets the inner arms use `return`/block bodies; the IIFE path rejects
        // them.
        let ts = emit(
            "module x\npub type C = A | B\npub fn run(c: C) -> number {\n  return match c {\n    A => match c {\n      A => 0,\n      B => 1,\n    },\n    B => 2,\n  }\n}\n",
        );
        // Two match switches (outer + nested) on the scrutinee temporaries, no
        // value IIFE wrapper. (The union descriptor also emits a tag switch;
        // count the `__m`-keyed match switches specifically.)
        assert_eq!(ts.matches("switch (__m").count(), 2, "{ts}");
        assert!(!ts.contains("(() =>"), "{ts}");
        assert!(ts.contains("return 0;") && ts.contains("return 1;"), "{ts}");
    }

    #[test]
    fn prelude_none_lowers_to_a_case_even_when_untyped() {
        // G1: even when the scrutinee type is unknown (`find()` is untyped), the
        // prelude `None` is a fixed runtime tag, so it lowers to `case "None":`,
        // not a binding `default:`. The old behavior bound `const None = __m0`
        // and relied on default fall-through, which broke nested patterns.
        let ts = emit(
            "module x\npub fn f() -> number {\n  return match find() {\n    None => 0,\n    Some(_) => 1,\n  }\n}\n",
        );
        assert!(ts.contains("case \"Some\": {"), "{ts}");
        assert!(ts.contains("case \"None\": {"), "{ts}");
        // No junk binding, and no `default` binding catch-all for a variant.
        assert!(!ts.contains("const None"), "{ts}");
        assert!(!ts.contains("default: {"), "{ts}");
    }

    #[test]
    fn binding_arm_alongside_a_variant_lowers_to_a_default() {
        // A genuine binding catch-all (a non-variant name) alongside a payload
        // variant: the payload `Some(_)` arm stays a `case`, and the bare `rest`
        // binding lowers to a `default:` that binds the scrutinee.
        let ts = emit(
            "module x\npub fn f() -> number {\n  return match find() {\n    Some(_) => 1,\n    rest => 0,\n  }\n}\n",
        );
        assert!(ts.contains("case \"Some\": {"), "{ts}");
        assert!(ts.contains("default: {"), "{ts}");
        assert!(ts.contains("const rest = __m0;"), "{ts}");
        // The binding catch-all is the only `default`; no synthetic throw.
        assert!(!ts.contains("non-exhaustive match"), "{ts}");
    }

    #[test]
    fn lone_binding_arm_binds_the_scrutinee() {
        // A match whose only arm is a binding has no tag to switch on: bind the
        // scrutinee to the name and run the body.
        let ts = emit(
            "module x\npub fn f() -> number {\n  return match find() {\n    other => other,\n  }\n}\n",
        );
        assert!(ts.contains("const other = find();"), "{ts}");
        assert!(!ts.contains("switch"), "{ts}");
    }

    #[test]
    fn a_binding_read_in_its_dead_zone_gets_a_name_of_its_own() {
        // G927: Glyph reads the right side's `j` as the outer one, and
        // JavaScript hoists the inner `let` over it. The inner binding and
        // its reads are renamed; the outer reads keep their name.
        let ts = emit(
            "module x\npub fn f(j: number) -> number {\n  let acc = 0\n  for k in [5] {\n    let j = j + k\n    mut acc = acc + j\n  }\n  return acc + j\n}\n",
        );
        assert!(ts.contains("let j$1 = (j + k);"), "{ts}");
        assert!(ts.contains("acc = (acc + j$1);"), "{ts}");
        assert!(ts.contains("return (acc + j);"), "{ts}");
        // A loop head binds before it evaluates the iterand.
        let ts = emit(
            "module x\npub fn f() -> number {\n  let x: Array<number> = [1, 2]\n  let acc = 0\n  for x in x {\n    mut acc = acc + x\n  }\n  return acc\n}\n",
        );
        assert!(ts.contains("for (const x$1 of x) {"), "{ts}");
        assert!(ts.contains("acc = (acc + x$1);"), "{ts}");
        // A read earlier in the block, and a lambda written before the `let`
        // that reads the outer name, both keep reading the outer binding.
        let ts = emit(
            "module x\npub fn f(y: number) -> number {\n  let acc = 0\n  for k in [1] {\n    let g = fn() {\n      y\n    }\n    mut acc = y\n    let y = 9\n    mut acc = acc + y + g() + k\n  }\n  return acc\n}\n",
        );
        assert!(ts.contains("acc = y;"), "{ts}");
        assert!(ts.contains("let y$1 = 9;"), "{ts}");
        assert!(ts.contains("acc = (((acc + y$1) + g()) + k);"), "{ts}");
        assert!(ts.contains("return y;"), "{ts}");
    }

    #[test]
    fn a_lambda_reads_the_binding_in_scope_where_it_is_written() {
        // G927, record 431 section 1: a lambda written before the inner `let`
        // reads the outer `x`, and one written after it reads the inner one,
        // as the resolver ties each read. The inner binding is renamed, so
        // the emitted code agrees on both sides.
        let ts = emit(
            "module x\npub fn f(x: number) -> number {\n  let out = 0\n  for k in [1] {\n    let before = fn() {\n      x\n    }\n    let x = 100\n    let after = fn() {\n      x\n    }\n    mut out = before() + after() + k\n  }\n  return out\n}\n",
        );
        assert!(ts.contains("let x$1 = 100;"), "{ts}");
        let before = ts.split("const before").nth(1).or_else(|| ts.split("let before").nth(1)).expect("before");
        let before = &before[..before.find("};").expect("end of before")];
        assert!(before.contains("return x;") && !before.contains("x$1"), "{ts}");
        let after = ts.split("let after").nth(1).expect("after");
        let after = &after[..after.find("};").expect("end of after")];
        assert!(after.contains("return x$1;"), "{ts}");
    }

    #[test]
    fn a_shadowing_binding_with_no_outer_read_keeps_its_name() {
        let ts = emit(
            "module x\npub fn f(j: number) -> number {\n  let acc = 0\n  for k in [5] {\n    let j = k\n    mut acc = acc + j\n  }\n  return acc + j\n}\n",
        );
        assert!(ts.contains("let j = k;"), "{ts}");
        assert!(!ts.contains('$'), "{ts}");
    }

    #[test]
    fn two_discarded_matches_in_one_scope_declare_no_underscore() {
        // G928: each `let _ = match ..` declared `let _`, and the second one
        // redeclared it (TS2451). The arms assign a temporary instead.
        let ts = emit(
            "module x\nfn tick(n: number) -> number {\n  return n\n}\npub fn f(n: number) -> number {\n  let _ = match n {\n    0 => tick(1),\n    else => 2,\n  }\n  let _ = match n {\n    0 => tick(3),\n    else => 4,\n  }\n  return n\n}\n",
        );
        assert!(!ts.contains("let _;") && !ts.contains("_ = "), "{ts}");
        assert!(ts.contains("let __a0;"), "{ts}");
        assert!(ts.contains("__a0 = tick(1);"), "{ts}");
        assert!(ts.contains("let __a2;"), "{ts}");
        assert!(ts.contains("__a2 = tick(3);"), "{ts}");
    }

    #[test]
    fn a_lone_arm_is_lowered_in_its_own_block() {
        // G926: the lone arm's binding and a block arm's `let` belong to the
        // arm. Written straight into the function, `let x` landed beside the
        // outer `x` (TS2451), and so did `const i` beside an outer `i`.
        let ts = emit(
            "module x\npub fn f(n: number) -> number {\n  let x = 0\n  let y = match n {\n    else => {\n      let x = 1\n      x\n    },\n  }\n  return y + x\n}\n",
        );
        assert!(ts.contains("let y;\n  {\n    (n);\n    let x = 1;\n    y = x;\n  }\n"), "{ts}");
        let ts = emit(
            "module x\npub fn f(n: number) -> number {\n  let i = 0\n  let d = match n {\n    i => i,\n  }\n  return d + i\n}\n",
        );
        assert!(ts.contains("let d;\n  {\n    const i = n;\n    d = i;\n  }\n"), "{ts}");
    }

    #[test]
    fn two_binding_arms_are_rejected_as_two_catch_alls() {
        // Without scrutinee type information two bare bindings are both
        // catch-alls, which would emit two `default:` clauses; reject instead.
        let err = emit_err(
            "module x\npub fn f() -> number {\n  return match find() {\n    a => 0,\n    b => 1,\n  }\n}\n",
        );
        assert!(
            matches!(err, EmitError::Unsupported { construct, .. } if construct.contains("catch-all")),
            "{err:?}"
        );
    }

    #[test]
    fn nested_ok_none_does_not_miscompile() {
        // G1: `Ok(None)` must group with `Ok(Some(x))` under one `case "Ok"` and
        // dispatch the payload by tag — not emit a duplicate `case "Ok"` that
        // binds `None` as a payload and throws on the `None` value at runtime.
        let ts = emit(
            "module x\npub fn f(r: unknown) -> number {\n  return match r {\n    Ok(Some(x)) => x,\n    Ok(None) => 0,\n    Err(_) => -1,\n  }\n}\n",
        );
        // Exactly one outer `case "Ok"` (no duplicate from the un-grouped arm).
        assert_eq!(ts.matches("case \"Ok\":").count(), 1, "{ts}");
        // The inner dispatch handles both Some and None as tags.
        assert!(ts.contains("case \"Some\": {"), "{ts}");
        assert!(ts.contains("case \"None\": {"), "{ts}");
        // `None` is never treated as a binding.
        assert!(!ts.contains("const None"), "{ts}");
    }

    #[test]
    fn wildcard_constructor_arg_binds_nothing() {
        // `Ok(_)` matches the variant and discards its payload: a `case` with
        // no binding, like a no-payload variant.
        let ts = emit(
            "module x\npub type R =\n  | Ok(number)\n  | Bad(string)\npub fn f(r: R) -> string {\n  return match r {\n    Ok(_) => \"ok\",\n    Bad(msg) => msg,\n  }\n}\n",
        );
        assert!(ts.contains("case \"Ok\": {"), "{ts}");
        // No payload binding is emitted for the discarded `_`.
        assert!(!ts.contains("__m0.value;\n      return \"ok\""), "{ts}");
        assert!(ts.contains("const msg = __m0.value;"), "{ts}");
    }

    #[test]
    fn tagged_union_emits_discriminated_union_and_constructors() {
        let ts = emit(
            "module x\npub type SearchState =\n  | Idle\n  | Loaded({ users: number })\n  | Failed({ message: string })\n",
        );
        assert!(ts.contains("export type SearchState ="), "{ts}");
        assert!(ts.contains("| { tag: \"Idle\" }"), "{ts}");
        assert!(
            ts.contains("| { tag: \"Loaded\"; users: number }"),
            "{ts}"
        );
        assert!(
            ts.contains("| { tag: \"Failed\"; message: string };"),
            "{ts}"
        );
        // No-payload variant → const; payload variant → constructor function.
        assert!(
            ts.contains("export const Idle: SearchState = { tag: \"Idle\" };"),
            "{ts}"
        );
        assert!(
            ts.contains("export function Loaded(fields: { users: number }): SearchState { return { ...fields, tag: \"Loaded\" }; }"),
            "{ts}"
        );
    }

    #[test]
    fn payload_field_named_tag_is_rejected() {
        let err = emit_err(
            "module x\npub type T =\n  | V({ tag: string })\n  | W\n",
        );
        assert!(
            matches!(err, EmitError::Unsupported { construct, .. } if construct.contains("tag")),
            "got {err:?}"
        );
    }

    #[test]
    fn single_line_no_payload_union_emits_consts() {
        let ts = emit("module x\npub type Color = Red | Green | Blue\n");
        assert!(ts.contains("export const Red: Color = { tag: \"Red\" };"), "{ts}");
        assert!(ts.contains("| { tag: \"Blue\" };"), "{ts}");
    }

    #[test]
    fn generic_tagged_union_emits_with_type_params() {
        let ts = emit("module x\npub type Box<T> =\n  | Full({ value: T })\n  | Empty\n");
        assert!(ts.contains("export type Box<T> ="), "{ts}");
        assert!(ts.contains("| { tag: \"Full\"; value: T }"), "{ts}");
        // Payload constructor is generic and returns the applied type.
        assert!(
            ts.contains("export function Full<T>(fields: { value: T }): Box<T> { return { ...fields, tag: \"Full\" }; }"),
            "{ts}"
        );
        // No-payload variant is a `const` widened to `Box<never>`.
        assert!(
            ts.contains("export const Empty: Box<never> = { tag: \"Empty\" };"),
            "{ts}"
        );
    }

    #[test]
    fn generic_union_constructors_are_generic_only_over_used_params() {
        let ts = emit(
            "module x\npub type Either<A, B> =\n  | Left({ a: A })\n  | Right({ b: B })\n  | Neither\n",
        );
        // Each constructor is generic over only the param it uses; the rest
        // are widened to `never` in the return type.
        assert!(
            ts.contains("export function Left<A>(fields: { a: A }): Either<A, never>"),
            "{ts}"
        );
        assert!(
            ts.contains("export function Right<B>(fields: { b: B }): Either<never, B>"),
            "{ts}"
        );
        assert!(
            ts.contains("export const Neither: Either<never, never> = { tag: \"Neither\" };"),
            "{ts}"
        );
    }

    #[test]
    fn match_on_a_generic_union_resolves_bare_variants() {
        let ts = emit(
            "module x\npub type Box<T> =\n  | Full({ value: T })\n  | Empty\npub fn f(b: Box<string>) -> string {\n  return match b {\n    Full({ value }) => value,\n    Empty => \"\",\n  }\n}\n",
        );
        assert!(ts.contains("case \"Full\": {"), "{ts}");
        // `Empty` (a bare no-payload variant) resolves even though the
        // scrutinee type is `Box<string>` (a `Ty::App`).
        assert!(ts.contains("case \"Empty\": {"), "{ts}");
    }

    #[test]
    fn bitwise_operators_emit_and_precede_correctly() {
        // `& | ^ ~` emit verbatim; precedence is JS's (| looser than ^ looser
        // than &, all tighter than && and looser than ==).
        let ts = emit("module x\npub fn f(a: number, b: number) -> number { return a & b | a ^ ~b }\n");
        assert!(ts.contains("(a & b)"), "{ts}");
        assert!(ts.contains("(a ^ (~b))"), "{ts}");
        // | is the loosest bitwise, so it wraps the & and ^ subtrees.
        assert!(ts.contains("((a & b) | (a ^ (~b)))"), "{ts}");
    }

    #[test]
    fn shift_operators_emit_and_precede_correctly() {
        // `<< >> >>>` emit verbatim. The lexer keeps `<`/`>` single, so these
        // are recognized from adjacent angle tokens in the parser (D36).
        let ts = emit(
            "module x\npub fn f(a: number, b: number, c: number) -> number { return (a << b) + (a >> c) + (a >>> b) }\n",
        );
        assert!(ts.contains("(a << b)"), "{ts}");
        assert!(ts.contains("(a >> c)"), "{ts}");
        assert!(ts.contains("(a >>> b)"), "{ts}");

        // Shift binds tighter than comparison and looser than additive (JS):
        // `a + b << c` is `(a + b) << c`, and `a << b < c` is `(a << b) < c`.
        let prec = emit(
            "module x\npub fn g(a: number, b: number, c: number) -> bool { return a + b << c < a << b }\n",
        );
        assert!(prec.contains("((a + b) << c)"), "additive tighter: {prec}");
        assert!(prec.contains("(a << b)"), "{prec}");
        assert!(
            prec.contains("(((a + b) << c) < (a << b))"),
            "comparison loosest: {prec}"
        );
    }

    // ----- 0.1.16 language features -----

    #[test]
    fn private_decl_omits_export_and_pub_and_main_keep_it() {
        // Module-private by default: a plain `fn`/`type` emits with no `export`.
        // `pub` exports; `fn main` always exports (the runner imports it).
        let ts = emit(
            "module x\nfn helper() -> number { return 1 }\npub fn api() -> number { return 2 }\ntype Local = { a: number }\npub type Wire = { b: number }\nfn main() -> void { return void }\n",
        );
        assert!(ts.contains("function helper("), "{ts}");
        assert!(!ts.contains("export function helper("), "helper is private: {ts}");
        assert!(ts.contains("export function api("), "{ts}");
        assert!(ts.contains("type Local ="), "{ts}");
        assert!(!ts.contains("export type Local ="), "Local is private: {ts}");
        // A private record's runtime descriptor is private too.
        assert!(ts.contains("const Local = {"), "{ts}");
        assert!(!ts.contains("export const Local = {"), "descriptor is private: {ts}");
        assert!(ts.contains("export type Wire ="), "{ts}");
        assert!(ts.contains("export const Wire = {"), "{ts}");
        assert!(ts.contains("export function main("), "main always exports: {ts}");
    }

    #[test]
    fn interface_emits_typescript_interface_and_bound() {
        let ts = emit(
            "module x\npub interface Named {\n  fn name() -> string\n  id: number\n}\npub fn label<T: Named>(x: T) -> string {\n  return x.name()\n}\n",
        );
        assert!(ts.contains("export interface Named {"), "{ts}");
        assert!(ts.contains("name(): string;"), "method signature: {ts}");
        assert!(ts.contains("id: number;"), "property signature: {ts}");
        // The interface is a purely type-level construct — no runtime descriptor.
        assert!(!ts.contains("const Named = {"), "no descriptor for an interface: {ts}");
        // Used as a bound it lowers to a TS `extends` clause.
        assert!(
            ts.contains("export function label<T extends Named>(x: T): string {"),
            "{ts}"
        );
    }

    #[test]
    fn private_interface_omits_export() {
        let ts = emit("module x\ninterface Show {\n  fn show() -> string\n}\n");
        assert!(ts.contains("interface Show {"), "{ts}");
        assert!(!ts.contains("export interface Show"), "private interface: {ts}");
    }

    #[test]
    fn where_refinement_weaves_the_predicate_into_the_descriptor() {
        // D39: `type Amount = int where value >= 0` emits the base alias plus a
        // descriptor whose `is` runs the leaf-check AND the predicate, so a
        // negative value is rejected at the boundary. The base check narrows
        // `value` first, so the predicate sees the base type (tsc-clean).
        let ts = emit("module x\npub type Amount = int where value >= 0\n");
        assert!(ts.contains("export type Amount = number;"), "alias: {ts}");
        assert!(ts.contains("const Amount = {"), "descriptor: {ts}");
        assert!(
            ts.contains(
                "return (typeof value === \"number\" && Number.isInteger(value)) && (value >= 0);"
            ),
            "leaf-check AND predicate: {ts}"
        );
        assert!(ts.contains("parse(value: unknown)"), "has parse: {ts}");
        // A refinement on a record type is a clear error in v1, not a silent drop.
        let err = emit_err("module x\npub type Bad = {\n  x: int,\n} where value.x > 0\n");
        let (headline, _) = refusal_text(&err);
        assert!(headline.starts_with("`Bad` refines an inline record, and a `where` refines only"), "record refinement errors: {headline}");
    }

    /// G207. D39's refusal is about the shape the base resolves to, not the
    /// shape it is spelled as. `type Positive = Rec where value.x > 0` refines
    /// a record when `Rec` is one, and the alias hop (D46) makes `Rec` and
    /// the base one type, so the two spellings have to agree. Before this the
    /// alias spelling fell through to the refinement path and emitted a
    /// working descriptor while the inline spelling was E0300.
    #[test]
    fn where_over_an_alias_of_a_record_or_union_is_refused_like_the_direct_spelling() {
        let err = emit_err("module x\ntype Rec = { x: int, }\ntype Positive = Rec where value.x > 0\n");
        let (headline, help) = refusal_text(&err);
        assert_eq!(
            headline,
            "`Positive` refines `Rec`, a record, and a `where` refines only `string`, `int`, `number`, `bool` and `bigint` (D39); a check across a record's fields is a planned extension",
            "record through one alias"
        );
        assert_eq!(help, "Put the `where` on the field it constrains, as a refined primitive field type.");
        // Two hops resolve the same way as one.
        let err = emit_err(
            "module x\ntype Rec = { x: int, }\ntype R2 = Rec\ntype Positive = R2 where value.x > 0\n",
        );
        let (headline, _) = refusal_text(&err);
        assert!(headline.starts_with("`Positive` refines `R2`, a record,"), "record through two aliases: {headline}");
        let err = emit_err(
            "module x\ntype Shape = | Circle | Square\ntype S2 = Shape\ntype Round = S2 where value.tag == \"Circle\"\n",
        );
        let (headline, help) = refusal_text(&err);
        assert_eq!(
            headline,
            "`Round` refines `S2`, a tagged union, and a `where` refines only `string`, `int`, `number`, `bool` and `bigint` (D39)",
            "union through an alias"
        );
        assert_eq!(help, "Refine the payload's primitive type inside the variant, or validate after a `match`.");
        // A `where` over an alias of a primitive is D39's own case and still
        // emits its descriptor.
        let ts = emit("module x\ntype Cents = int\ntype PosCents = Cents where value > 0\n");
        assert!(ts.contains("const PosCents = {"), "primitive through an alias: {ts}");
    }

    /// D46 at run time. An alias of a type with a descriptor is a value alias
    /// of that descriptor too, emitted right after the descriptor it names so
    /// it is initialised whatever the declaration order. `B.parse`, `B.is`
    /// and a field typed `B` all reach `A`'s descriptor through it, and the
    /// emitted TypeScript says so in one greppable line.
    #[test]
    fn an_alias_of_a_descriptor_type_is_a_runtime_alias_of_its_descriptor() {
        let ts = emit(
            "module x\n\
             pub type B = A\n\
             type A = { x: number, }\n\
             type C = B\n\
             type R = { b: B, }\n\
             pub fn go(v: unknown) -> number {\n\
             \x20 return match B.parse(v) {\n\
             \x20\x20\x20 Ok(b) => b.x,\n\
             \x20\x20\x20 Err(_) => 0,\n\
             \x20 }\n\
             }\n",
        );
        assert!(ts.contains("B.parse(v)"), "the call is emitted as written: {ts}");
        assert!(ts.contains("export type B = A;"), "type alias: {ts}");
        assert!(ts.contains("export const B = A;"), "value alias: {ts}");
        assert!(ts.contains("\nconst C = A;"), "two hops resolve to the record: {ts}");
        let a = ts.find("const A = {").expect("A's descriptor");
        let b = ts.find("export const B = A;").expect("B's alias");
        assert!(b > a, "the alias follows the descriptor it names: {ts}");
        assert!(ts.contains("B.__is("), "a field typed by the alias checks through it: {ts}");
        // A generic application and a primitive alias have no descriptor to
        // alias, and get no value.
        let ts = emit("module x\ntype W<T> = { v: T, }\ntype Boxed<T> = W<T>\n");
        assert!(!ts.contains("const Boxed"), "generic application: {ts}");
        let ts = emit("module x\ntype Cents = int\ntype C2 = Cents\n");
        assert!(!ts.contains("const C2"), "primitive alias: {ts}");
    }

    /// E0304 reaches through the alias: `B.is` on a second name for a record
    /// with an unverifiable field is refused exactly as `A.is` is, since the
    /// claim `B.is` makes is `A`'s.
    #[test]
    fn unverifiable_descriptor_use_reaches_through_an_alias() {
        let err = emit_err(
            "module x\n\
             type Opaque = extern_ts(\"{ handle: number }\")\n\
             type A = { id: number, cb: Opaque, }\n\
             type B = A\n\
             pub fn go(v: unknown) -> number {\n\
             \x20 return match B.parse(v) {\n\
             \x20\x20\x20 Ok(_) => 1,\n\
             \x20\x20\x20 Err(_) => 0,\n\
             \x20 }\n\
             }\n",
        );
        assert!(
            matches!(&err, EmitError::UnverifiableDescriptorUse { type_name, field, .. } if type_name == "B" && field == "cb"),
            "{err:?}"
        );
    }

    /// The record G210 was reported against: an `extern_ts` field, and an
    /// `Array<unknown>` field, each declared in the module `w`.
    const G210_W: &str = "module w\n\
         pub type Lexer = extern_ts(\"import('marky').Lexer\")\n\
         @open\n\
         pub type Doc = { lexer: Lexer, title: string, }\n\
         pub type Bag = { items: Array<unknown>, title: string, }\n\
         pub type Fine = { title: string, n: int, tags: Array<string>, }\n\
         pub type D2 = Doc\n\
         type Inner = { lexer: Lexer, }\n\
         pub type Holder = { inner: Inner, }\n";

    /// `match <call> { Ok(_) => true, Err(_) => false, }` in a function of
    /// `main`, below the given imports.
    fn g210_main(imports: &str, call: &str) -> String {
        format!(
            "module main\n{imports}\n\
             pub fn go(v: unknown) -> bool {{\n\
             \x20 return match {call} {{ Ok(_) => true, Err(_) => false, }}\n\
             }}\n"
        )
    }

    fn assert_g210_refused(result: Result<String, EmitError>, type_name: &str, field: &str, field_ty: &str) {
        match result {
            Err(EmitError::UnverifiableDescriptorUse { type_name: t, field: f, field_ty: ty, .. }) => {
                assert_eq!((t.as_str(), f.as_str(), ty.as_str()), (type_name, field, field_ty));
            }
            other => panic!("expected E0304 on `{type_name}.{field}`, got {other:?}"),
        }
    }

    /// G210: E0304 fired only in the module that declared the record. The
    /// walk looked the record up in the module being emitted, found nothing
    /// for an import, and `Doc.parse` emitted a descriptor call that returns
    /// `Ok` on a value whose `lexer` it never checked.
    #[test]
    fn e0304_refuses_a_named_import_of_an_unverifiable_record() {
        assert_g210_refused(
            emit_beside(("w", G210_W), &g210_main("import w { Doc }", "Doc.parse(v)")),
            "Doc",
            "lexer",
            "Lexer",
        );
        // A container of `unknown` is checked by its shape (0.1.133), so a
        // record holding one is accepted through the import, as at home.
        let bag = emit_beside(("w", G210_W), &g210_main("import w { Bag }", "Bag.parse(v)"));
        assert!(bag.is_ok(), "`items: Array<unknown>` has a check: {bag:?}");
    }

    /// The same record through a namespace import is the same record, refused
    /// with the same diagnostic: the guarantee does not move with the import
    /// spelling.
    #[test]
    fn e0304_refuses_a_namespace_import_of_an_unverifiable_record() {
        assert_g210_refused(
            emit_beside(("w", G210_W), &g210_main("import w", "w.Doc.parse(v)")),
            "Doc",
            "lexer",
            "Lexer",
        );
        let bag = emit_beside(("w", G210_W), &g210_main("import w as ww", "ww.Bag.parse(v)"));
        assert!(bag.is_ok(), "`items: Array<unknown>` has a check: {bag:?}");
    }

    /// Glyph has no re-exports (D15); the nearest form is a second name the
    /// declaring module exports (`pub type D2 = Doc`, D46). Its descriptor is
    /// `Doc`'s, so its parse is refused for `Doc`'s field.
    #[test]
    fn e0304_refuses_an_imported_second_name_for_an_unverifiable_record() {
        assert_g210_refused(
            emit_beside(("w", G210_W), &g210_main("import w { D2 }", "D2.parse(v)")),
            "D2",
            "lexer",
            "Lexer",
        );
    }

    /// The walk crosses module boundaries in both directions: an imported
    /// record whose field is a private record of its own module, and a local
    /// record whose field is an array of an imported one.
    #[test]
    fn e0304_follows_delegations_across_modules() {
        assert_g210_refused(
            emit_beside(("w", G210_W), &g210_main("import w { Holder }", "Holder.parse(v)")),
            "Holder",
            "inner.lexer",
            "Lexer",
        );
        let main = "module main\nimport w { Doc }\n\
             type Outer = { docs: Array<Doc>, }\n\
             pub fn go(v: unknown) -> bool {\n\
             \x20 return match Outer.parse(v) { Ok(_) => true, Err(_) => false, }\n\
             }\n";
        assert_g210_refused(emit_beside(("w", G210_W), main), "Outer", "docs.lexer", "Lexer");
        // The same composition through a namespace-qualified field type.
        let main = "module main\nimport w\n\
             type Outer = { doc: Option<w.Doc>, }\n\
             pub fn go(v: unknown) -> bool {\n\
             \x20 return match Outer.parse(v) { Ok(_) => true, Err(_) => false, }\n\
             }\n";
        assert_g210_refused(emit_beside(("w", G210_W), main), "Outer", "doc.lexer", "Lexer");
    }

    /// The local twin of the cross-module delegation: an array of a record
    /// with an unverifiable field was let through, because only a field typed
    /// by the bare record name was followed. The walk now follows every
    /// descriptor the field's check calls.
    #[test]
    fn e0304_follows_a_local_record_inside_a_container() {
        let err = emit_err(
            "module x\n\
             type Opaque = extern_ts(\"{ handle: number }\")\n\
             type A = { cb: Opaque, }\n\
             type Many = { all: Array<A>, }\n\
             pub fn go(v: unknown) -> bool {\n\
             \x20 return match Many.parse(v) { Ok(_) => true, Err(_) => false, }\n\
             }\n",
        );
        assert!(
            matches!(&err, EmitError::UnverifiableDescriptorUse { type_name, field, .. } if type_name == "Many" && field == "all.cb"),
            "{err:?}"
        );
    }

    /// Positive control: a verifiable imported record parses through every
    /// spelling, and a local record composed of it does too.
    #[test]
    fn e0304_accepts_a_verifiable_imported_record() {
        for (imports, call) in [
            ("import w { Fine }", "Fine.parse(v)"),
            ("import w", "w.Fine.parse(v)"),
            ("import w as ww", "ww.Fine.parse(v)"),
        ] {
            let ts = emit_beside(("w", G210_W), &g210_main(imports, call))
                .unwrap_or_else(|e| panic!("`{call}` must be accepted: {e:?}"));
            assert!(ts.contains(".parse(v)"), "{ts}");
        }
        let main = "module main\nimport w { Fine }\n\
             type Outer = { all: Array<Fine>, }\n\
             pub fn go(v: unknown) -> bool {\n\
             \x20 return match Outer.parse(v) { Ok(_) => true, Err(_) => false, }\n\
             }\n";
        emit_beside(("w", G210_W), main).expect("a record of verifiable imported records parses");
    }

    /// The sibling G296 was reported against: a record with a check for every
    /// field, and one with a field no check exists for.
    const G296_A: &str = "module a\n\
         pub type Opaque = extern_ts(\"{ handle: number }\")\n\
         pub type Doc = { title: string, }\n\
         pub type Raw = { title: string, h: Opaque, }\n\
         pub type D2 = Doc\n";

    /// A module that names `a`'s records under second names of its own.
    const G296_B: &str = "module b\n\
         import a { Doc, Raw }\n\
         pub type Page = Doc\n\
         pub type RawPage = Raw\n";

    /// G296. D46 across a module boundary: `pub type Page = Doc` with `Doc`
    /// imported is a second name for `a`'s declaration, so `Page.parse` is
    /// `Doc.parse`. The emitter bound the value only when the record was
    /// declared in the same module, so the imported spelling emitted a bare
    /// `type` alias and `Page.parse` was TS2693 from `tsc`. A chain of local
    /// hops binds every hop to the imported descriptor, at its own position,
    /// since an import is initialised before any of the module's code runs.
    #[test]
    fn a_second_name_for_an_imported_record_is_bound_to_its_descriptor() {
        let ts = emit_beside(
            ("a", G296_A),
            "module main\nimport a { Doc }\n\
             pub type Page = Doc\n\
             type P2 = Page\n\
             type Holder = { page: P2, }\n\
             pub fn go(v: unknown) -> bool {\n\
             \x20 return match Page.parse(v) { Ok(_) => true, Err(_) => false, }\n\
             }\n\
             pub fn hold(v: unknown) -> bool {\n\
             \x20 return match Holder.parse(v) { Ok(_) => true, Err(_) => false, }\n\
             }\n",
        )
        .expect("a second name for a verifiable imported record parses");
        assert!(ts.contains("export type Page = Doc;"), "type alias: {ts}");
        assert!(ts.contains("export const Page = Doc;"), "value alias: {ts}");
        assert!(ts.contains("\nconst P2 = Doc;"), "two hops reach the import: {ts}");
        assert!(ts.contains("P2.__is("), "a field typed by the second name checks through it: {ts}");
        // An alias of an imported type that has no descriptor gets no value.
        let ts = emit_beside(
            ("a", "module a\npub type Cents = int\n"),
            "module main\nimport a { Cents }\npub type C2 = Cents\n",
        )
        .expect("emit");
        assert!(!ts.contains("const C2"), "no descriptor to alias: {ts}");
    }

    /// G302. D46 follows a name however it is spelled, so `type Page = a.Doc`
    /// under `import a` (or `aa.Doc` under `import a as aa`) is the second name
    /// `type Page = Doc` is under `import a { Doc }`. The value it binds is the
    /// whole qualified path, the expression that holds the sibling's
    /// descriptor in this module. Before this the qualified spelling emitted a
    /// bare `type` alias and `Page.parse` was TS2693 from `tsc`.
    #[test]
    fn a_qualified_second_name_is_bound_to_the_qualified_descriptor() {
        for (import, q) in [("import a", "a"), ("import a as aa", "aa")] {
            let ts = emit_beside(
                ("a", G296_A),
                &format!(
                    "module main\n{import}\n\
                     pub type Page = {q}.Doc\n\
                     type P2 = Page\n\
                     type Holder = {{ page: P2, }}\n\
                     pub fn go(v: unknown) -> bool {{\n\
                     \x20 return match Page.parse(v) {{ Ok(_) => true, Err(_) => false, }}\n\
                     }}\n\
                     pub fn hold(v: unknown) -> bool {{\n\
                     \x20 return match Holder.parse(v) {{ Ok(_) => true, Err(_) => false, }}\n\
                     }}\n"
                ),
            )
            .unwrap_or_else(|e| panic!("`{q}.Doc` is a verifiable record: {e:?}"));
            assert!(ts.contains(&format!("export const Page = {q}.Doc;")), "value alias: {ts}");
            assert!(ts.contains(&format!("\nconst P2 = {q}.Doc;")), "two hops: {ts}");
            assert!(ts.contains("P2.__is("), "a field typed by the second name checks through it: {ts}");
            // An unverifiable record is refused through the qualified name too.
            assert_g210_refused(
                emit_beside(
                    ("a", G296_A),
                    &g210_main(&format!("{import}\ntype RawPage = {q}.Raw"), "RawPage.parse(v)"),
                ),
                "RawPage",
                "h",
                "Opaque",
            );
        }
    }

    /// D39 refuses a `where` on a record or a union whatever the base is
    /// spelled as (G207), and an imported record is a record. The refusal read
    /// only a chain that ended in this module, so `Doc where ..` with `Doc`
    /// imported, `a.Doc where ..`, and a `where` over a local second name of
    /// either all emitted a working descriptor where the same program with
    /// `Doc` declared locally was E0300.
    #[test]
    fn where_over_an_imported_record_or_union_is_refused_by_every_spelling() {
        let a = "module a\npub type Doc = { title: string, }\npub type Shape = | Circle | Square\n";
        for (import, q) in [("import a { Doc, Shape }", ""), ("import a", "a."), ("import a as aa", "aa.")] {
            for (decls, what) in [
                (format!("type T = {q}Doc where value.title != \"\"\n"), format!("`T` refines `{q}Doc`, a record,")),
                (
                    format!("type Page = {q}Doc\ntype T = Page where value.title != \"\"\n"),
                    "`T` refines `Page`, a record,".to_string(),
                ),
                (format!("type T = {q}Shape where value.tag == \"Circle\"\n"), format!("`T` refines `{q}Shape`, a tagged union,")),
            ] {
                let err = emit_beside(("a", a), &format!("module main\n{import}\n{decls}"))
                    .expect_err(&format!("`{decls}` under `{import}` must be refused"));
                let (headline, _) = refusal_text(&err);
                assert!(headline.starts_with(&what), "`{decls}` under `{import}`: {headline}");
            }
        }
    }

    /// The headline and help of a D39 base refusal, after checking it is
    /// E0300 and does not call a deliberate refusal unfinished work.
    fn refusal_text(err: &EmitError) -> (String, String) {
        assert_eq!(err.code(), "E0300", "{err:?}");
        let headline = err.to_string();
        assert!(!headline.contains("not implemented"), "a refusal, not a missing feature: {headline}");
        (headline, err.help().map(|h| h.to_string()).unwrap_or_default())
    }

    const ONLY_PRIMITIVES: &str = "and a `where` refines only `string`, `int`, `number`, `bool` and `bigint` (D39)";

    /// G377. D39 refuses a `where` whose base is a string-literal union, a
    /// single literal included, by every spelling the checker's chain takes.
    /// Through 0.1.151 the refusal matched only tagged unions and records,
    /// and `Tier where value != "c"` emitted as `type T2 = Tier;`: `tsc`
    /// typed a `Record<T2, int>` as requiring `c`, the run-time check
    /// refused `c`, and no value passed both. The diagnostic names the
    /// declaration, the base as written, the members the base resolves to
    /// and the predicate as written, and offers no subset of its own.
    #[test]
    fn where_over_a_string_literal_union_is_refused_by_every_local_spelling() {
        let err = emit_err("module x\ntype Plan = \"free\" | \"pro\" | \"team\"\npub type Paid = Plan where value != \"free\"\n");
        let (headline, help) = refusal_text(&err);
        assert_eq!(headline, format!("`Paid` refines `Plan`, a string-literal union, {ONLY_PRIMITIVES}"));
        assert_eq!(
            help,
            "Declare `Paid` as the members of `Plan` it keeps, written as a union of their own. \
             `Plan` is `\"free\" | \"pro\" | \"team\"`, and `Paid` is meant to hold the ones that pass `value != \"free\"`. \
             A union of some of `Plan`'s members stands wherever `Plan` is declared (D30 compares literal sets)."
        );
        assert!(!help.contains("T2") && !help.contains("Tier"), "no names from outside the program: {help}");
        // (declarations, headline start, text the help must hold)
        for (decls, start, holds) in [
            (
                "type T = \"a\" | \"b\" where value != \"a\"\n",
                "`T` refines `\"a\" | \"b\"`, a string-literal union,",
                vec!["Declare `T` as the members of `\"a\" | \"b\"` it keeps", "`value != \"a\"`"],
            ),
            (
                "type T = \"a\" where value.length > 0\n",
                "`T` refines `\"a\"`, a single string literal,",
                vec!["`value.length > 0`"],
            ),
            (
                "type One = \"a\"\ntype T = One where value.length > 0\n",
                "`T` refines `One`, a single string literal,",
                vec!["`One` is `\"a\"`", "`value.length > 0`"],
            ),
            (
                "type Tier = \"a\" | \"b\" | \"c\"\ntype T1 = Tier\ntype T2 = T1\ntype T = T2 where value != \"c\"\n",
                "`T` refines `T2`, a string-literal union,",
                vec!["`T2` is `\"a\" | \"b\" | \"c\"`", "`value != \"c\"`", "wherever `T2` is declared"],
            ),
        ] {
            let (headline, help) = refusal_text(&emit_err(&format!("module x\n{decls}")));
            assert!(headline.starts_with(start) && headline.ends_with(ONLY_PRIMITIVES), "`{decls}`: {headline}");
            for h in holds {
                assert!(help.contains(h), "`{decls}`: `{h}` in the help: {help}");
            }
            assert!(!help.contains("__glyph_eq"), "the predicate as written, not as emitted: {help}");
        }
    }

    /// G377 across a module boundary: the literal union imported by name,
    /// through a namespace, through a local second name of either, through a
    /// second name the sibling declares for its own union, and through a
    /// chain of three modules, whose members are gathered from the module
    /// that declares them. The same walk reaches a record and a tagged
    /// union two hops away, which 0.1.149 accepted (record 120, probes `d`
    /// and `g`).
    #[test]
    fn where_over_an_imported_string_literal_union_is_refused_by_every_spelling() {
        let a = "module a\npub type Tier = \"a\" | \"b\" | \"c\"\npub type One = \"a\"\n";
        let b = "module b\nimport a { Tier }\npub type Tier2 = Tier\n";
        let members = "is `\"a\" | \"b\" | \"c\"`";
        for (import, q) in [("import a { Tier, One }", ""), ("import a", "a."), ("import a as aa", "aa.")] {
            for (decls, start, holds) in [
                (
                    format!("type T = {q}Tier where value != \"c\"\n"),
                    format!("`T` refines `{q}Tier`, a string-literal union,"),
                    format!("`{q}Tier` {members}"),
                ),
                (
                    format!("type T = {q}One where value.length > 0\n"),
                    format!("`T` refines `{q}One`, a single string literal,"),
                    format!("`{q}One` is `\"a\"`"),
                ),
                (
                    format!("type L = {q}Tier\ntype T = L where value != \"c\"\n"),
                    "`T` refines `L`, a string-literal union,".to_string(),
                    format!("`L` {members}"),
                ),
            ] {
                let err = emit_beside(("a", a), &format!("module main\n{import}\n{decls}"))
                    .expect_err(&format!("`{decls}` under `{import}` must be refused"));
                let (headline, help) = refusal_text(&err);
                assert!(headline.starts_with(&start), "`{decls}` under `{import}`: {headline}");
                assert!(help.contains(&holds), "`{decls}` under `{import}`: `{holds}` in {help}");
            }
        }
        for (import, q) in [("import b { Tier2 }", ""), ("import b", "b.")] {
            let decls = format!("type T = {q}Tier2 where value != \"c\"\n");
            let err = emit_beside_all(&[("a", a), ("b", b)], &format!("module main\n{import}\n{decls}"))
                .expect_err(&format!("`{decls}` under `{import}` must be refused"));
            let (headline, help) = refusal_text(&err);
            assert!(headline.starts_with(&format!("`T` refines `{q}Tier2`, a string-literal union,")), "sibling hop: {headline}");
            assert!(help.contains(&format!("`{q}Tier2` {members}")), "sibling hop: {help}");
        }
        // Three modules: the members are declared two modules away.
        let x1 = "module x1\npub type Tier = \"a\" | \"b\"\n";
        let x2 = "module x2\nimport x1 as q\npub type Mid = q.Tier\n";
        let err = emit_beside_all(&[("x1", x1), ("x2", x2)], "module main\nimport x2 as w\npub type T = w.Mid where value != \"a\"\n")
            .expect_err("a three-module chain must be refused");
        let (headline, help) = refusal_text(&err);
        assert!(headline.starts_with("`T` refines `w.Mid`, a string-literal union,"), "{headline}");
        assert!(help.contains("`w.Mid` is `\"a\" | \"b\"`, and `T` is meant to hold the ones that pass `value != \"a\"`"), "{help}");
        // A record and a tagged union behind a sibling's own second name.
        let r1 = "module r1\npub type Rec = { x: int, }\n";
        let r2 = "module r2\nimport r1 { Rec }\npub type Rec2 = Rec\n";
        let err = emit_beside_all(&[("r1", r1), ("r2", r2)], "module main\nimport r2 { Rec2 }\npub type T = Rec2 where value.x > 0\n")
            .expect_err("a record two hops away must be refused");
        let (headline, _) = refusal_text(&err);
        assert!(headline.starts_with("`T` refines `Rec2`, a record,"), "{headline}");
        let u1 = "module u1\npub type Sh = | A | B\n";
        let u2 = "module u2\nimport u1 { Sh }\npub type Sh2 = Sh\n";
        let err = emit_beside_all(&[("u1", u1), ("u2", u2)], "module main\nimport u2 { Sh2 }\npub type T = Sh2 where true\n")
            .expect_err("a tagged union two hops away must be refused");
        let (headline, _) = refusal_text(&err);
        assert!(headline.starts_with("`T` refines `Sh2`, a tagged union,"), "{headline}");
    }

    /// The controls for G377: a refinement of a primitive stays legal,
    /// including a `string` whose predicate admits finitely many values,
    /// and an unrefined literal union naming a subset of another is the
    /// spelling the refusal points to.
    #[test]
    fn where_over_a_primitive_stays_legal_beside_the_literal_union_refusal() {
        let ts = emit(
            "module x\n\
             type AB = string where value == \"a\" || value == \"b\"\n\
             type Small = int where value < 10\n\
             type Half = number where value < 0.5\n\
             type Yes = bool where value\n\
             type Big = bigint where value > 0n\n\
             type Tier = \"a\" | \"b\" | \"c\"\n\
             type T2 = \"a\" | \"b\"\n",
        );
        for name in ["AB", "Small", "Half", "Yes", "Big"] {
            assert!(ts.contains(&format!("const {name} = {{")), "`{name}` keeps its descriptor: {ts}");
        }
        assert!(ts.contains("type T2 = \"a\" | \"b\";"), "the subset union emits as written: {ts}");
    }

    /// A second name exported from the module that declares it, or from a
    /// module that imported the record, is a descriptor for a third module,
    /// through a named import and through a namespace alike. Before this, a
    /// field typed by one was E0304 on a record every field of which has a
    /// check, because the project table listed the second name as a
    /// descriptorless alias whose body the importer could not resolve.
    #[test]
    fn an_imported_second_name_is_a_descriptor_in_a_third_module() {
        for (imports, page, d2) in [
            ("import b { Page }\nimport a { D2 }", "Page", "D2"),
            ("import b\nimport a", "b.Page", "a.D2"),
            ("import b as bb\nimport a as aa", "bb.Page", "aa.D2"),
        ] {
            let main = format!(
                "module main\n{imports}\n\
                 type Holder = {{ page: {page}, d: {d2}, }}\n\
                 pub fn go(v: unknown) -> bool {{\n\
                 \x20 return match {page}.parse(v) {{ Ok(_) => true, Err(_) => false, }}\n\
                 }}\n\
                 pub fn hold(v: unknown) -> bool {{\n\
                 \x20 return match Holder.parse(v) {{ Ok(_) => true, Err(_) => false, }}\n\
                 }}\n"
            );
            let ts = emit_beside_all(&[("a", G296_A), ("b", G296_B)], &main)
                .unwrap_or_else(|e| panic!("`{imports}` must be accepted: {e:?}"));
            assert!(ts.contains(&format!("{page}.__is(")), "`{page}` field checks through it: {ts}");
            assert!(ts.contains(&format!("{d2}.__is(")), "`{d2}` field checks through it: {ts}");
        }
    }

    /// E0304 reaches through a second name that crosses a module boundary:
    /// `RawPage.parse` is `Raw.parse`, and `Raw` has a field nothing checks.
    /// Binding the value without this would have turned a `tsc` failure into
    /// a parse that returns `Ok` on a value whose `h` nobody looked at.
    #[test]
    fn e0304_refuses_a_second_name_for_an_imported_unverifiable_record() {
        // In the module that names it.
        assert_g210_refused(
            emit_beside(
                ("a", G296_A),
                &g210_main("import a { Raw }\ntype RawPage = Raw", "RawPage.parse(v)"),
            ),
            "RawPage",
            "h",
            "Opaque",
        );
        // In a third module, by each import spelling, and as a field.
        for (imports, call) in [
            ("import b { RawPage }", "RawPage.parse(v)"),
            ("import b", "b.RawPage.parse(v)"),
            ("import b as bb", "bb.RawPage.parse(v)"),
        ] {
            assert_g210_refused(
                emit_beside_all(&[("a", G296_A), ("b", G296_B)], &g210_main(imports, call)),
                "RawPage",
                "h",
                "Opaque",
            );
        }
        let main = "module main\nimport b { RawPage }\n\
             type Outer = { p: RawPage, }\n\
             pub fn go(v: unknown) -> bool {\n\
             \x20 return match Outer.parse(v) { Ok(_) => true, Err(_) => false, }\n\
             }\n";
        assert_g210_refused(
            emit_beside_all(&[("a", G296_A), ("b", G296_B)], main),
            "Outer",
            "p.h",
            "Opaque",
        );
    }

    /// G297: `json.parse<T>(text)` validates through `T.schema`, so it makes
    /// the claim `T.parse` makes and is refused where `T.parse` is. It
    /// returned `Ok` on a body whose unverifiable field nothing had checked.
    #[test]
    fn e0304_refuses_json_parse_of_an_unverifiable_record() {
        let local = |ty_arg: &str| {
            emit_err(&format!(
                "module x\nimport std/json\n\
                 type Opaque = extern_ts(\"{{ handle: number }}\")\n\
                 type A = {{ id: number, cb: Opaque, }}\n\
                 pub fn go(s: string) -> bool {{\n\
                 \x20 return match json.parse<{ty_arg}>(s) {{ Ok(_) => true, Err(_) => false, }}\n\
                 }}\n"
            ))
        };
        for ty_arg in ["A", "Array<A>", "Array<Array<A>>"] {
            let err = local(ty_arg);
            assert!(
                matches!(&err, EmitError::UnverifiableDescriptorUse { type_name, field, .. } if type_name == "A" && field == "cb"),
                "json.parse<{ty_arg}>: {err:?}"
            );
        }
        // An imported record, by name and through a namespace, and the
        // module's own alias for `std/json`.
        for (imports, call, name, field) in [
            ("import std/json\nimport w { Doc }", "json.parse<Doc>(s)", "Doc", "lexer"),
            ("import std/json\nimport w", "json.parse<w.Doc>(s)", "Doc", "lexer"),
            ("import std/json as j\nimport w { Holder }", "j.parse<Holder>(s)", "Holder", "inner.lexer"),
        ] {
            let main = format!(
                "module main\n{imports}\n\
                 pub fn go(s: string) -> bool {{\n\
                 \x20 return match {call} {{ Ok(_) => true, Err(_) => false, }}\n\
                 }}\n"
            );
            let field_ty = "Lexer";
            assert_g210_refused(emit_beside(("w", G210_W), &main), name, field, field_ty);
        }
    }

    /// G297's positive control, and the namespace spelling it turned up:
    /// `json.parse<w.Fine>` fell to the casting `parse<T>` and validated
    /// nothing, where `json.parse<Fine>` through a named import validated.
    #[test]
    fn json_parse_of_a_namespaced_record_validates_through_its_schema() {
        for (imports, call, expected) in [
            ("import std/json\nimport w { Fine }", "json.parse<Fine>(s)", "json.parse_with(s, Fine.schema)"),
            ("import std/json\nimport w", "json.parse<w.Fine>(s)", "json.parse_with(s, w.Fine.schema)"),
            ("import std/json\nimport w as ww", "json.parse<Array<ww.Fine>>(s)", "json.parse_with(s, ww.Fine.schema.array())"),
        ] {
            let main = format!(
                "module main\n{imports}\n\
                 pub fn go(s: string) -> bool {{\n\
                 \x20 return match {call} {{ Ok(_) => true, Err(_) => false, }}\n\
                 }}\n"
            );
            let ts = emit_beside(("w", G210_W), &main)
                .unwrap_or_else(|e| panic!("`{call}` must be accepted: {e:?}"));
            assert!(ts.contains(expected), "`{call}` lowers to `{expected}`: {ts}");
        }
    }

    /// `T.schema` is the third spelling of the claim. `json.parse<T>` lowers
    /// to `json.parse_with(text, T.schema)`, so refusing the first and not the
    /// written-out second would make the guarantee depend on the spelling.
    #[test]
    fn e0304_refuses_the_schema_of_an_unverifiable_record() {
        let err = emit_err(
            "module x\nimport std/json\n\
             type Opaque = extern_ts(\"{ handle: number }\")\n\
             type A = { id: number, cb: Opaque, }\n\
             pub fn go(s: string) -> bool {\n\
             \x20 return match json.parse_with(s, A.schema) { Ok(_) => true, Err(_) => false, }\n\
             }\n",
        );
        assert!(
            matches!(&err, EmitError::UnverifiableDescriptorUse { type_name, field, .. } if type_name == "A" && field == "cb"),
            "{err:?}"
        );
        assert_g210_refused(
            emit_beside(
                ("w", G210_W),
                "module main\nimport std/json\nimport w\n\
                 pub fn go(s: string) -> bool {\n\
                 \x20 return match json.parse_with(s, w.Doc.schema) { Ok(_) => true, Err(_) => false, }\n\
                 }\n",
            ),
            "Doc",
            "lexer",
            "Lexer",
        );
    }

    /// The two spellings of `std/json`'s `parse`, as `(imports, callee)`.
    /// The named form used to cast whatever `T` it was given, because only
    /// the namespace form was rewritten (G297's open half).
    const JSON_SPELLINGS: [(&str, &str); 3] = [
        ("import std/json", "json.parse"),
        ("import std/json as j", "j.parse"),
        ("import std/json { parse }", "parse"),
    ];

    /// The validating call each spelling lowers to.
    fn parse_with_call(callee: &str) -> &'static str {
        match callee {
            "json.parse" => "json.parse_with(",
            "j.parse" => "j.parse_with(",
            _ => "__glyph_json_parse_with(",
        }
    }

    /// The named-import `parse<T>` is rewritten like the namespace form:
    /// through a hidden, aliased `parse_with` import, so a user binding named
    /// `parse_with` cannot capture it.
    #[test]
    fn named_json_parse_validates_like_the_namespace_form() {
        let ts = emit(
            "module x\nimport std/json { parse }\n\
             pub type User = { name: string, }\n\
             fn parse_with(s: string) -> string { return s }\n\
             pub fn one(s: string) -> Result<User, Array<Issue>> { return parse<User>(s) }\n\
             pub fn many(s: string) -> Result<Array<User>, Array<Issue>> { return parse<Array<User>>(s) }\n",
        );
        assert!(
            ts.contains("import { parse_with as __glyph_json_parse_with } from \"./.glyph-runtime/std/json\";"),
            "the hidden import: {ts}"
        );
        assert!(ts.contains("return __glyph_json_parse_with(s, User.schema);"), "{ts}");
        assert!(ts.contains("return __glyph_json_parse_with(s, User.schema.array());"), "{ts}");
        assert!(!ts.contains("parse<User>(s)"), "no casting parse left: {ts}");
        // The user's own `parse_with` is untouched and unused by the rewrite.
        assert!(ts.contains("function parse_with(s: string)"), "{ts}");
    }

    /// A module that never writes the named `parse<T>` gets no hidden import.
    #[test]
    fn named_json_parse_import_only_when_used() {
        let ts = emit(
            "module x\nimport std/json { parse }\n\
             pub fn raw(s: string) -> Result<unknown, Array<Issue>> { return parse(s) }\n",
        );
        assert!(!ts.contains("__glyph_json_parse_with"), "{ts}");
    }

    /// The named form across a module boundary: a record imported by name and
    /// through a namespace validates the same way the namespace form does.
    #[test]
    fn named_json_parse_of_an_imported_record_validates() {
        for (imports, call, expected) in [
            ("import std/json { parse }\nimport w { Fine }", "parse<Fine>(s)", "__glyph_json_parse_with(s, Fine.schema)"),
            ("import std/json { parse }\nimport w", "parse<w.Fine>(s)", "__glyph_json_parse_with(s, w.Fine.schema)"),
        ] {
            let main = format!(
                "module main\n{imports}\n\
                 pub fn go(s: string) -> bool {{\n\
                 \x20 return match {call} {{ Ok(_) => true, Err(_) => false, }}\n\
                 }}\n"
            );
            let ts = emit_beside(("w", G210_W), &main)
                .unwrap_or_else(|e| panic!("`{call}` must be accepted: {e:?}"));
            assert!(ts.contains(expected), "`{call}` lowers to `{expected}`: {ts}");
        }
    }

    /// E0304 applies to the named form as it does to the namespace form.
    #[test]
    fn e0304_refuses_named_json_parse_of_an_unverifiable_record() {
        for ty_arg in ["A", "Array<A>", "Option<A>", "Nullable<A>", "Record<string, A>"] {
            for (imports, callee) in JSON_SPELLINGS {
                let err = emit_err(&format!(
                    "module x\n{imports}\n\
                     type Opaque = extern_ts(\"{{ handle: number }}\")\n\
                     type A = {{ id: number, cb: Opaque, }}\n\
                     pub fn go(s: string) -> bool {{\n\
                     \x20 return match {callee}<{ty_arg}>(s) {{ Ok(_) => true, Err(_) => false, }}\n\
                     }}\n"
                ));
                assert!(
                    matches!(&err, EmitError::UnverifiableDescriptorUse { type_name, field, .. } if type_name == "A" && field == "cb"),
                    "{callee}<{ty_arg}>: {err:?}"
                );
            }
        }
        for (imports, call, name, field) in [
            ("import std/json { parse }\nimport w { Doc }", "parse<Doc>(s)", "Doc", "lexer"),
            ("import std/json { parse }\nimport w", "parse<w.Doc>(s)", "Doc", "lexer"),
            ("import std/json { parse }\nimport w { Holder }", "parse<Holder>(s)", "Holder", "inner.lexer"),
        ] {
            let main = format!(
                "module main\n{imports}\n\
                 pub fn go(s: string) -> bool {{\n\
                 \x20 return match {call} {{ Ok(_) => true, Err(_) => false, }}\n\
                 }}\n"
            );
            assert_g210_refused(emit_beside(("w", G210_W), &main), name, field, "Lexer");
        }
    }

    /// `parse<T>` for a `T` with no descriptor of its own (a primitive,
    /// `Option`, `Nullable`, `Record`, an alias) validates with the check a
    /// record field of that type gets, built into a schema from its guard. In
    /// every spelling; before, each of these cast.
    #[test]
    fn json_parse_of_a_non_record_type_validates_like_a_field() {
        for (ty_arg, check) in [
            ("number", "typeof __x === \"number\""),
            ("int", "Number.isInteger(__x)"),
            ("string", "typeof __x === \"string\""),
            ("bool", "typeof __x === \"boolean\""),
            ("Tier", "__x === \"free\" || __x === \"pro\""),
            ("Option<User>", "\"Some\" && User.__is(((__x) as { value?: unknown }).value, __d + 1)"),
            ("Nullable<User>", "(__x === null || User.__is(__x, __d))"),
            ("Record<string, int>", ".values(__x as Record<string, unknown>).every("),
            ("Array<number>", "Array.isArray(__x)"),
        ] {
            for (imports, callee) in JSON_SPELLINGS {
                let ts = emit(&format!(
                    "module x\n{imports}\n\
                     pub type User = {{ name: string, }}\n\
                     pub type Tier = \"free\" | \"pro\"\n\
                     pub fn go(s: string) -> bool {{\n\
                     \x20 return match {callee}<{ty_arg}>(s) {{ Ok(_) => true, Err(_) => false, }}\n\
                     }}\n"
                ));
                let with = parse_with_call(callee);
                assert!(ts.contains(&format!("{with}s, __glyph_schema<")), "{callee}<{ty_arg}>: {ts}");
                assert!(ts.contains(check), "{callee}<{ty_arg}> checks `{check}`: {ts}");
                assert!(
                    ts.contains("import { schema as __glyph_schema } from \"./.glyph-runtime/std/schema\";"),
                    "{callee}<{ty_arg}> imports the schema factory: {ts}"
                );
                assert!(!ts.contains(&format!("{callee}<")), "{callee}<{ty_arg}> still casts: {ts}");
            }
        }
    }

    /// An alias of `Array` validates like the `Array` it names, through the
    /// element's schema, so a bad row reports its own path.
    #[test]
    fn json_parse_of_an_array_alias_validates_like_the_array() {
        for (imports, callee) in JSON_SPELLINGS {
            let ts = emit(&format!(
                "module x\n{imports}\n\
                 pub type User = {{ name: string, }}\n\
                 pub type Rows = Array<User>\n\
                 pub fn go(s: string) -> Result<Rows, Array<Issue>> {{ return {callee}<Rows>(s) }}\n"
            ));
            let with = parse_with_call(callee);
            assert!(ts.contains(&format!("{with}s, User.schema.array())")), "{callee}<Rows>: {ts}");
        }
    }

    /// `parse<unknown>` claims nothing, so it stays the plain read in every
    /// spelling, as does `parse(text)` with no type argument, which is written
    /// out as `parse<unknown>(text)` so `tsc` cannot infer a `T` from where
    /// the result goes (record 89). A written `<unknown>` is not doubled.
    #[test]
    fn json_parse_of_unknown_stays_a_plain_read() {
        for (imports, callee) in JSON_SPELLINGS {
            let ts = emit(&format!(
                "module x\n{imports}\n\
                 pub fn a(s: string) -> Result<unknown, Array<Issue>> {{ return {callee}<unknown>(s) }}\n\
                 pub fn b(s: string) -> Result<unknown, Array<Issue>> {{ return {callee}(s) }}\n"
            ));
            assert_eq!(
                ts.matches(&format!("return {callee}<unknown>(s);")).count(),
                2,
                "both the written and the bare form: {ts}"
            );
            assert!(!ts.contains("<unknown><unknown>"), "{ts}");
            assert!(!ts.contains("parse_with"), "{ts}");
        }
    }

    /// A generic record applied to a type with no runtime check is refused,
    /// as a container of one is. Its checker for the argument was the
    /// presence floor, so `json.parse<Pair<Shape>>` and `Pair.parse<Shape>`
    /// returned `Ok` with anything in `a` (record 90). A checkable argument,
    /// `unknown`, and the descriptor's own parameter inside another generic
    /// record are unchanged.
    #[test]
    fn a_generic_record_applied_to_an_unverifiable_type_is_refused() {
        let head = "module x\nimport std/json\n\
                    type Pair<A> = { a: A, }\n\
                    type User = { name: string, }\n\
                    interface Shape { name: string }\n\
                    type Handle = extern_ts(\"{ fd: number }\")\n";
        // The type parameter is named as one, found by scope (G362).
        let err = emit_err(&format!(
            "{head}pub fn f<T>(s: string) -> Result<Pair<T>, Array<Issue>> {{ return json.parse<Pair<T>>(s) }}\n"
        ));
        assert!(
            matches!(&err, EmitError::UnverifiableTypeParameter { container: Some(c), param, owner, .. }
                if c == "Pair<T>" && param == "T" && owner == "f"),
            "{err:?}"
        );
        for body in [
            "pub fn f(s: string) -> bool { let r = json.parse<Pair<Shape>>(s)\n return true }",
            "pub fn f(s: string) -> bool { let r = json.parse<Pair<Handle>>(s)\n return true }",
            "pub fn f(s: string) -> bool { let r = json.parse<Option<Pair<Shape>>>(s)\n return true }",
        ] {
            let err = emit_err(&format!("{head}{body}\n"));
            assert!(
                matches!(&err, EmitError::UnverifiableJsonParse { .. }),
                "{body}: {err:?}"
            );
        }
        let err = emit_err(&format!(
            "{head}pub fn f(v: unknown) -> bool {{ let r = Pair.parse<Shape>(v)\n return true }}\n"
        ));
        assert!(
            matches!(&err, EmitError::UnverifiableTypeArgument { arg, .. } if arg == "Shape"),
            "{err:?}"
        );
        let err = emit_err(&format!(
            "{head}type Doc = {{ p: Pair<Shape>, }}\npub fn f(v: unknown) -> bool {{ let r = Doc.parse(v)\n return true }}\n"
        ));
        assert!(matches!(&err, EmitError::UnverifiableDescriptorUse { .. }), "{err:?}");
        let err = emit_err(&format!(
            "{head}pub fn f(v: unknown) -> bool {{\n return match v {{\n is Pair<Shape> => true,\n else => false,\n }}\n}}\n"
        ));
        // Refused as `Pair.parse<Shape>` is, naming the argument (G349);
        // through 0.1.141 it was E0300, a lowering the `is` chain lacked.
        assert!(
            matches!(&err, EmitError::UnverifiableTypeArgument { arg, .. } if arg == "Shape"),
            "an `is` over it is refused: {err:?}"
        );
        for body in [
            "pub fn f(s: string) -> bool { let r = json.parse<Pair<User>>(s)\n return true }",
            "pub fn f(s: string) -> bool { let r = json.parse<Pair<unknown>>(s)\n return true }",
            "pub fn f(v: unknown) -> bool { let r = Pair.parse<number>(v)\n return true }",
            "type Box<T> = { inner: Pair<T>, }\npub fn f(v: unknown) -> bool { let r = Box.parse<User>(v)\n return true }",
        ] {
            emit(&format!("{head}{body}\n"));
        }
    }

    /// G297's 0.1.133 half: a `T` with no runtime check that is not a record
    /// holding one (a type parameter, an `extern_ts` type) is refused in
    /// every spelling, where it lowered to the casting `parse<T>` and
    /// returned `Ok` on any document. The error names the type argument.
    #[test]
    fn json_parse_of_a_generic_or_extern_type_is_refused_in_every_spelling() {
        for (imports, callee) in JSON_SPELLINGS {
            for (decl, ty) in [
                (format!("pub fn load<T>(s: string) -> Result<T, Array<Issue>> {{ return {callee}<T>(s) }}"), "T"),
                (format!("pub fn raw(s: string) -> Result<Opaque, Array<Issue>> {{ return {callee}<Opaque>(s) }}"), "Opaque"),
            ] {
                let err = emit_err(&format!(
                    "module x\n{imports}\n\
                     type Opaque = extern_ts(\"{{ handle: number }}\")\n\
                     {decl}\n"
                ));
                // A type parameter is named as one, found by scope (G362).
                let named = match ty {
                    "T" => matches!(&err, EmitError::UnverifiableTypeParameter { container: None, param, owner, .. }
                        if param == ty && owner == "load"),
                    _ => matches!(&err, EmitError::UnverifiableJsonParse { type_name, .. } if type_name == ty),
                };
                assert!(named && err.code() == "E0304", "`{callee}<{ty}>` is E0304: {err:?}");
            }
        }
    }

    #[test]
    fn refined_alias_in_field_position_calls_its_descriptor() {
        // The D39 promise has to hold wherever the type is used, not only at a
        // direct `Instant.parse`. A field typed by a refined alias must call
        // `Instant.is`, which runs the predicate; the old resolver knew only
        // records and unions, so the field fell to `typeof ... === "string"` and
        // `Block.parse({ start: "no" })` returned Ok on data the type rejects.
        let ts = emit(
            "module x\npub type Instant = string where value.length > 3\n\
             pub type Block = {\n  start: Instant,\n  tags: Array<Instant>,\n  note: Option<Instant>,\n}\n",
        );
        assert!(
            ts.contains("Instant.__is((value as Record<string, unknown>).start, __d + 1)"),
            "refined field calls the descriptor: {ts}"
        );
        assert!(
            ts.contains("(value as Record<string, unknown>).tags as ReadonlyArray<unknown>, __d + 2, Instant.__is)"),
            "refined array element calls the descriptor: {ts}"
        );
        assert!(
            ts.contains(
                "Instant.__is((((value as Record<string, unknown>).note) as { value?: unknown }).value, __d + 2)"
            ),
            "refined option payload calls the descriptor: {ts}"
        );
        // The presence floor must be gone for these fields.
        assert!(
            !ts.contains("(value as Record<string, unknown>).start !== undefined"),
            "no presence floor for a refined field: {ts}"
        );
    }

    #[test]
    fn json_parse_of_a_refined_type_uses_its_schema() {
        // `json.parse<Instant>` had no descriptor to find, so it degraded to the
        // casting `parse<T>` and validated nothing at all. It now lowers to the
        // schema form, which runs the predicate.
        let ts = emit(
            "module x\nimport std/json\npub type Instant = string where value.length > 3\n\
             pub fn decode(s: string) -> unknown {\n  return json.parse<Instant>(s)\n}\n",
        );
        assert!(
            ts.contains("json.parse_with(s, Instant.schema)"),
            "refined json.parse uses the descriptor schema: {ts}"
        );
    }

    #[test]
    fn imported_record_in_field_position_calls_its_descriptor() {
        // Every non-generic cross-module record composition used to validate by
        // `!== undefined`: the descriptor resolver scanned only the current
        // module. It now resolves the import through its `ImportNamed` symbol and
        // the project registry, the same way generic descriptors already did.
        let (module, resolved, types, prelude) = pipeline(
            "module app\nimport inner { Inner }\npub type Outer = {\n  i: Inner,\n}\n",
        );
        let mut project = std::collections::BTreeSet::new();
        project.insert("app".to_string());
        project.insert("inner".to_string());
        let mut descriptors = std::collections::BTreeSet::new();
        descriptors.insert(("inner".to_string(), "Inner".to_string()));
        let ctx = EmitContext {
            module_path: "app",
            project_modules: &project,
            plain_descriptors: &descriptors,
            descriptorless_aliases: &EMPTY_ALIASES,
            decls: &NoDecls,
            descriptor_walks: &EMPTY_WALKS,
            sibling_names: &EMPTY_SIBLING_NAMES,
        };
        let ts = emit_module(&module, &resolved, &types, &prelude, ctx).expect("emit failed");
        assert!(
            ts.contains("Inner.__is((value as Record<string, unknown>).i, __d + 1)"),
            "imported record field calls the descriptor: {ts}"
        );
        assert!(
            !ts.contains("(value as Record<string, unknown>).i !== undefined"),
            "no presence floor for an imported record field: {ts}"
        );
        // Regression guard for the binding the check depends on: `Inner` is used
        // only in type position here, so an "emit `import type` for type-only
        // uses" optimization would erase the value and break `Inner.is` at
        // runtime with no `tsc` complaint. The import must stay a value import.
        assert!(
            ts.contains("import { Inner } from \"./inner\";"),
            "descriptor reference needs a value import, not `import type`: {ts}"
        );
        assert!(
            !ts.contains("import type"),
            "a type-only import would erase the descriptor binding: {ts}"
        );
    }

    #[test]
    fn imported_type_without_a_descriptor_keeps_the_presence_floor() {
        // The registry is the authority: a type the project does not emit a
        // descriptor for (an `interface`, a `.d.ts` type, a bare alias) must not
        // grow a bogus `X.is` call that would be a runtime ReferenceError.
        let (module, resolved, types, prelude) = pipeline(
            "module app\nimport inner { Opaque }\npub type Outer = {\n  o: Opaque,\n}\n",
        );
        let ts = emit_module(&module, &resolved, &types, &prelude, EmitContext::single())
            .expect("emit failed");
        assert!(
            ts.contains("(value as Record<string, unknown>).o !== undefined"),
            "unknown imported type keeps the presence floor: {ts}"
        );
    }

    #[test]
    fn bigint_type_emits_and_validates_distinctly_from_number() {
        let ts = emit("module x\npub type Account = {\n  id: bigint,\n  balance: int,\n}\n");
        assert!(ts.contains("id: bigint;"), "bigint type emits verbatim: {ts}");
        assert!(ts.contains("=== \"bigint\""), "descriptor checks typeof bigint: {ts}");
        // A `123n` literal and a `bigint` return type both emit verbatim.
        let lit = emit("module x\npub fn f() -> bigint {\n  return 123n\n}\n");
        assert!(lit.contains("return 123n;"), "bigint literal verbatim: {lit}");
        assert!(lit.contains("): bigint {"), "bigint return type: {lit}");
    }

    #[test]
    fn new_expression_emits_a_typescript_constructor() {
        // Interop constructor (D37): `new` emits a verbatim TS `new`, callee and
        // args passed through, and a method chains after it because `new Foo()`
        // carries its own parentheses.
        let ts = emit(
            "module x\npub fn go(url: string) -> void {\n  let c = new Client(url)\n  c.ping()\n}\n",
        );
        assert!(ts.contains("new Client(url)"), "verbatim new: {ts}");
        assert!(ts.contains("c.ping();"), "method chains after new: {ts}");
        // A member callee (`pkg.Kafka`) with an object argument, then a chained
        // method on the fresh instance.
        let ts2 = emit(
            "module x\npub fn go2() -> void {\n  let _ = new pkg.Kafka({ id: \"a\", }).producer()\n}\n",
        );
        assert!(
            ts2.contains("new pkg.Kafka({ id: \"a\" }).producer()"),
            "member callee + chain: {ts2}"
        );
    }

    #[test]
    fn defer_lowers_to_try_finally_around_the_tail() {
        // The deferred expression runs on scope exit; the statements after it
        // (including the tail `return`) go inside the `try`.
        let ts = emit(
            "module x\npub fn read() -> string {\n  defer log()\n  return \"r\"\n}\npub fn log() -> void { return void }\n",
        );
        let read = ts.split("function read(").nth(1).unwrap_or("");
        let read = read.split("function log").next().unwrap_or("");
        assert!(read.contains("try {"), "{read}");
        assert!(read.contains("return \"r\";"), "{read}");
        assert!(read.contains("} finally {"), "{read}");
        assert!(read.contains("log();"), "{read}");
        // The return sits before the finally block (inside the try).
        let try_pos = read.find("try {").unwrap();
        let ret_pos = read.find("return \"r\";").unwrap();
        let fin_pos = read.find("} finally {").unwrap();
        assert!(try_pos < ret_pos && ret_pos < fin_pos, "ordering: {read}");
    }

    #[test]
    fn nested_defers_run_last_in_first_out() {
        // Two defers: the second wraps inside the first, so it runs first.
        let ts = emit(
            "module x\npub fn f() -> void {\n  defer a()\n  defer b()\n  return void\n}\npub fn a() -> void { return void }\npub fn b() -> void { return void }\n",
        );
        let f = ts.split("function f(").nth(1).unwrap_or("");
        let f = f.split("function a").next().unwrap_or("");
        // b()'s finally is nested inside a()'s try, so b() runs before a().
        let b_pos = f.find("b();").expect("b in finally");
        let a_pos = f.find("a();").expect("a in finally");
        assert!(b_pos < a_pos, "LIFO: b before a: {f}");
    }

    /// G915: an object pattern under a variant reads its fields where the
    /// payload is stored. A named record (`Paid(Receipt)`) is stored under
    /// `value`, as `Paid(r)` reads it; a record written inline is spread flat
    /// into the tag object.
    #[test]
    fn an_object_pattern_reads_a_named_record_payload_under_value() {
        let ts = emit(
            "module x\n\
             pub type Receipt = { id: string, n: int }\n\
             pub type Pay = | Pending | Paid(Receipt) | Card({ id: string, n: int })\n\
             pub fn f(p: Pay) -> string {\n\
               return match p {\n\
                 Pending => \"\",\n\
                 Paid({ id, n: k }) => id,\n\
                 Card({ id }) => id,\n\
               }\n\
             }\n",
        );
        assert!(ts.contains("const id = __m0.value.id;"), "the named payload is read under `value`:\n{ts}");
        assert!(ts.contains("const k = __m0.value.n;"), "a renamed field too:\n{ts}");
        assert!(ts.contains("const id = __m0.id;"), "the inline payload is read flat:\n{ts}");
    }

    /// A stdlib union's inline record payload (`fs.ErrorKind.Other({ code })`)
    /// is spread flat, read from the compiler's own table of the union.
    #[test]
    fn a_stdlib_union_inline_payload_is_read_flat() {
        let ts = emit(
            "module x\n\
             import std/fs\n\
             pub fn f(k: fs.ErrorKind) -> string {\n\
               return match k {\n\
                 fs.ErrorKind.Other({ code }) => code,\n\
                 else => \"\",\n\
               }\n\
             }\n\
             pub fn g(k: fs.ErrorKind) -> string {\n\
               return match k {\n\
                 fs.ErrorKind.Other(o) => o.code,\n\
                 else => \"\",\n\
               }\n\
             }\n",
        );
        assert!(ts.contains("const code = __m0.code;"), "{ts}");
        assert!(ts.contains("const o = __m1;"), "a single name binds the tag object:\n{ts}");
        assert!(!ts.contains(".value"), "{ts}");
    }

    /// `==` is value equality, so a record or a tagged union compares by
    /// structure rather than by reference.
    ///
    /// `===` gave reference equality the moment either side was an aggregate,
    /// so `Some("a") == Some("a")` was false with no diagnostic, while the
    /// identical expression written as an `@example` compared structurally and
    /// passed. A test reporting success on code that does not work is the worst
    /// thing the example gate can produce.
    #[test]
    fn equality_on_an_aggregate_compares_by_value() {
        let ts = emit(
            "module x\n\
             pub type Point = { x: int, y: int }\n\
             pub fn same(a: Point, b: Point) -> bool { return a == b }\n\
             pub fn differs(a: Point, b: Point) -> bool { return a != b }\n",
        );
        assert!(ts.contains("__glyph_eq(a, b)"), "got: {ts}");
        assert!(ts.contains("(!__glyph_eq(a, b))"), "`!=` negates it, got: {ts}");
    }

    /// Primitives keep `===`. That is most comparisons, so the emitted
    /// TypeScript for ordinary code is unchanged, and the helper is not paid for
    /// where it cannot change the answer.
    #[test]
    fn equality_on_primitives_stays_strict() {
        let ts = emit(
            "module x\n\
             pub fn checks(n: int, s: string, b: bool) -> bool {\n\
             \x20 return n == 1 && s == \"a\" && b == true\n\
             }\n",
        );
        assert!(ts.contains("n === 1"), "got: {ts}");
        assert!(ts.contains("s === \"a\""), "got: {ts}");
        // The `bool` side is pinned to its own type first: `boolean` is a union
        // to TypeScript, so a binding it has narrowed to one member compares
        // against the other as TS2367. See `narrowable_union_ts`. `number` and
        // `string` are not unions and are rendered bare.
        assert!(ts.contains("(b as boolean) === true"), "got: {ts}");
        assert!(!ts.contains("__glyph_eq"), "no helper for primitives, got: {ts}");
    }

    /// A local alias for a string-literal union is still a primitive
    /// comparison, so `tier == "pro"` reads as `===` in the output. The alias
    /// is re-asserted first (`t as Tier`) because a union is what TypeScript
    /// narrows; see `narrowable_union_ts`.
    #[test]
    fn equality_on_a_string_literal_alias_stays_strict() {
        let ts = emit(
            "module x\n\
             pub type Tier = \"free\" | \"pro\"\n\
             pub fn paid(t: Tier) -> bool { return t == \"pro\" }\n",
        );
        assert!(ts.contains("(t as Tier) === \"pro\""), "got: {ts}");
        assert!(!ts.contains("__glyph_eq"), "got: {ts}");
    }

    /// `let _ = expr` discards rather than binding.
    ///
    /// `_` is the spelling the unused-binding lint tells you to use, so a
    /// function that ignores two results writes it twice, and two `const _` in
    /// one scope is a `tsc` redeclaration error naming a variable the author
    /// never meant to declare. A named `_foo` still binds.
    #[test]
    fn a_bare_underscore_binding_discards_instead_of_declaring() {
        let ts = emit(
            "module x\npub fn f() -> void {\n\
             \x20 let _ = g(1)\n\
             \x20 let _ = g(2)\n\
             \x20 let _kept = g(3)\n\
             \x20 return void\n\
             }\npub fn g(n: int) -> int { return n }\n",
        );
        let body = ts.split("function f(").nth(1).unwrap_or("");
        let body = body.split("function g").next().unwrap_or("");
        assert!(
            !body.contains("let _ ") && !body.contains("let _:") && !body.contains("let _="),
            "a bare `_` must not be declared, got: {body}"
        );
        assert!(body.contains("g(1);") && body.contains("g(2);"), "got: {body}");
        assert!(body.contains("let _kept"), "a named `_foo` still binds, got: {body}");
    }

    /// A match arm whose last statement produces no value must still `break`
    /// out of its `switch`, even in return position.
    ///
    /// A lambda body is a value block in return position, so an arm ending in a
    /// `mut` emitted neither a `return` (there is no value) nor a `break`, and
    /// the case ran straight on into the generated
    /// `default: throw new Error("non-exhaustive match")`. The program compiled
    /// clean, passed `tsc --strict`, and threw at run time on a match that was
    /// exhaustive. Found by a Discord bot whose socket callback did exactly
    /// this.
    #[test]
    fn a_valueless_arm_breaks_its_switch_in_return_position() {
        let ts = emit(
            "module x\npub fn go(flag: bool, n: int) -> void {\n\
             \x20 let run = fn(v: bool) {\n\
             \x20   match v {\n\
             \x20     false => {},\n\
             \x20     true => {\n\
             \x20       mut n = n + 1\n\
             \x20     },\n\
             \x20   }\n\
             \x20 }\n\
             \x20 run(flag)\n\
             \x20 return void\n\
             }\n",
        );
        let arm = ts
            .split("n = (n + 1);")
            .nth(1)
            .expect("the valueless arm is emitted");
        let brk = arm.find("break;");
        let dflt = arm.find("default:");
        assert!(
            brk.is_some() && (dflt.is_none() || brk < dflt),
            "the arm must break before reaching `default: throw`, got: {ts}"
        );
    }

    /// The same, one level down: a nested match in an arm body breaks only its
    /// own arms, so the outer case needs its own break whatever the position.
    #[test]
    fn a_nested_match_breaks_the_outer_switch_in_return_position() {
        let ts = emit(
            "module x\npub fn go(flag: bool, n: int) -> void {\n\
             \x20 let run = fn(v: bool) {\n\
             \x20   match v {\n\
             \x20     false => {},\n\
             \x20     true => match v {\n\
             \x20       false => { mut n = n + 1 },\n\
             \x20       true => { mut n = n + 2 },\n\
             \x20     },\n\
             \x20   }\n\
             \x20 }\n\
             \x20 run(flag)\n\
             \x20 return void\n\
             }\n",
        );
        // Two switches; after the inner one closes, the outer case must break
        // rather than fall into the outer `default: throw`.
        let after_inner = ts
            .split("n = (n + 2);")
            .nth(1)
            .expect("the inner arm is emitted");
        let brk = after_inner.find("break;");
        let dflt = after_inner.find("default:");
        assert!(
            brk.is_some(),
            "the outer case must break after the nested switch, got: {ts}"
        );
        // The first `default:` after the inner arm belongs to the inner switch,
        // and the outer break must come before the outer one. Counting breaks
        // is the robust check: inner arm, inner default-guard, outer.
        assert!(
            after_inner.matches("break;").count() >= 2,
            "expected a break for the inner arm and one for the outer case, got: {ts}"
        );
        let _ = dflt;
    }

    // ----- D45: `Nullable<T>` emits as `T | null` and validates as such -----

    #[test]
    fn a_nullable_field_emits_as_t_or_null() {
        let ts = emit("module x\ntype Frame = { op: int, s: Nullable<int> }\n");
        assert!(ts.contains("type Frame = { op: number; s: number | null };"), "{ts}");
        // No runtime import backs it: `T | null` is TypeScript's own spelling.
        // The name survives only in the descriptor's message, which quotes the
        // type as the program wrote it.
        assert!(!ts.contains("Nullable<number>"), "{ts}");
        assert!(!ts.contains("std/nullable"), "{ts}");
    }

    #[test]
    fn a_nullable_field_check_accepts_null_or_the_inner_type() {
        let ts = emit("module x\ntype Frame = { op: int, s: Nullable<int> }\n");
        let access = "(value as Record<string, unknown>).s";
        let expected = format!(
            "({access} === null || (typeof {access} === \"number\" && Number.isInteger({access})))"
        );
        assert!(ts.contains(&expected), "{ts}");
        assert!(ts.contains("field `s` must be Nullable<int>"), "{ts}");
        // An absent key is still absent: only `s?:` makes it optional.
        assert!(ts.contains("field `s` is required"), "{ts}");
    }

    #[test]
    fn a_nullable_over_a_function_type_is_parenthesized() {
        let ts = emit("module x\ntype H = { cb: Nullable<fn(x: int) -> int> }\n");
        assert!(ts.contains("cb: ((x: number) => number) | null"), "{ts}");
    }

    #[test]
    fn a_nullable_annotation_emits_as_t_or_null_in_a_signature() {
        let ts = emit("module x\nfn f(n: Nullable<string>) -> Nullable<string> { return n }\n");
        assert!(ts.contains("function f(n: string | null): string | null"), "{ts}");
    }

    #[test]
    fn a_nullable_over_a_record_delegates_to_its_descriptor() {
        let ts = emit(
            "module x\ntype User = { name: string }\ntype Frame = { u: Nullable<User> }\n",
        );
        let access = "(value as Record<string, unknown>).u";
        assert!(ts.contains(&format!("({access} === null || User.__is({access}, __d + 1))")), "{ts}");
    }

    // ----- D48: destructuring `let` -----

    fn emit_body(body: &str) -> String {
        emit(&format!(
            "module x\nimport react {{ useState }}\ntype K = | A | B\npub fn run(k: K) -> Result<number, string> {{\n{body}\n  return Ok(0)\n}}\n"
        ))
    }

    #[test]
    fn a_destructuring_let_emits_let_with_satisfies() {
        let ts = emit_body("  let [count, set_count] = useState(0)\n  mut count = 1");
        assert!(
            ts.contains(
                "let [count, set_count] = (useState(0)) satisfies readonly [unknown, unknown];"
            ),
            "{ts}"
        );
        // `let`, so `mut` reassigns a name.
        assert!(ts.contains("count = 1;"), "{ts}");
    }

    #[test]
    fn a_wildcard_element_is_an_elision() {
        let ts = emit_body("  let [_, set_count] = useState(0)");
        assert!(
            ts.contains("let [, set_count] = (useState(0)) satisfies readonly [unknown, unknown];"),
            "{ts}"
        );
    }

    #[test]
    fn a_rest_is_a_variadic_tuple_tail() {
        let ts = emit_body("  let [head, ...tail] = useState(0)\n  let [first, ..._] = useState(1)");
        assert!(
            ts.contains(
                "let [head, ...tail] = (useState(0)) satisfies readonly [unknown, ...unknown[]];"
            ),
            "{ts}"
        );
        // A rest that binds nothing is dropped from the target, and the
        // arity it states stays in the clause.
        assert!(
            ts.contains("let [first] = (useState(1)) satisfies readonly [unknown, ...unknown[]];"),
            "{ts}"
        );
    }

    #[test]
    fn a_nested_pattern_is_a_nested_tuple() {
        let ts = emit_body("  let [[a, b], c] = [[1, 2], 3]");
        assert!(
            ts.contains(
                "let [[a, b], c] = ([[1, 2], 3]) satisfies readonly [readonly [unknown, unknown], unknown];"
            ),
            "{ts}"
        );
    }

    #[test]
    fn a_match_initializer_goes_through_a_temporary() {
        let ts = emit_body("  let [p, q] = match k {\n    A => useState(1),\n    B => useState(2),\n  }");
        assert!(ts.contains("let __a0;"), "{ts}");
        assert!(ts.contains("__a0 = useState(1);"), "{ts}");
        assert!(ts.contains("__a0 = useState(2);"), "{ts}");
        assert!(
            ts.contains("let [p, q] = (__a0) satisfies readonly [unknown, unknown];"),
            "{ts}"
        );
    }

    /// An arm binding a name the pattern also binds is scoped off, so the
    /// arm's `const` cannot collide with the destructured name.
    #[test]
    fn a_match_arm_binding_a_pattern_name_is_scoped() {
        let ts = emit(
            "module x\ntype Sh = | Sq(number) | Ci(number)\npub fn run(s: Sh) -> number {\n  let [p, q] = match s {\n    Sq(p) => [p, p],\n    Ci(q) => [q, q],\n  }\n  return 0\n}\n",
        );
        assert!(ts.contains("let __a0;\n  {\n"), "{ts}");
    }

    #[test]
    fn a_question_mark_on_the_initializer_unwraps_first() {
        let ts = emit_body("  let [u, v] = useState(3)?");
        assert!(ts.contains("const __r0 = useState(3);"), "{ts}");
        assert!(
            ts.contains("if (__r0.tag === \"Err\") { return __glyph_err(__r0.value); }"),
            "{ts}"
        );
        assert!(
            ts.contains("let [u, v] = (__r0.value) satisfies readonly [unknown, unknown];"),
            "{ts}"
        );
    }

    /// G349 through D6: a `<case is T>` is a `match` arm, lowered by the
    /// same type-guard chain, so it is judged by the same walk. A record
    /// with a field no check covers is refused; one whose fields are all
    /// checked still narrows through its descriptor.
    #[test]
    fn a_jsx_case_is_pattern_is_judged_by_the_descriptor_walk() {
        let src = |field: &str| {
            format!(
                "module x\ntype H = extern_ts(\"{{ k: string }}\")\ntype Doc = {{ {field}, }}\ntype Props = {{ v: unknown, }}\n\
                 pub component C(props: Props) -> Component {{\n\
                 \x20 return <match value={{props.v}}>\n\
                 \x20\x20\x20 <case is Doc><p>a</p></case>\n\
                 \x20\x20\x20 <case else><p>b</p></case>\n\
                 \x20 </match>\n}}\n"
            )
        };
        let err = emit_err(&src("h: H"));
        assert!(
            matches!(&err, EmitError::UnverifiableDescriptorUse { type_name, field, .. } if type_name == "Doc" && field == "h"),
            "{err:?}"
        );
        let ts = emit(&src("n: int"));
        assert!(ts.contains("Doc.is("), "{ts}");
    }
}
