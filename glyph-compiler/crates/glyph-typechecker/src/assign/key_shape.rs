//! E0251 on a `Record` whose key is not key-shaped (G372, D30, D72).
//!
//! ```text
//! fn f(r: Record<bool, int>) -> int { .. }
//! //      ^ E0251: type argument `bool` is not a `Record` key: a key is
//! //        `string`, `int` or `number`, a string-literal set, or a
//! //        refinement of one
//! fn g<K: string>(r: Record<K, int>) -> int { .. }   // accepted
//! fn h<K>(r: Record<K, int>) -> int { .. }           // E0251, as TS2344
//! ```
//!
//! `Record`'s `K` is bounded. A key is key-shaped, through any second name,
//! when it is `string`, `int` or `number`, a string-literal set or a single
//! literal, a refinement of one of those, or a type parameter whose bound is
//! one of those. A type the checker decides and that is none of these is
//! refused at the type application, in every type position the walk of
//! written types reaches: `bool`, `bigint`, `unknown`, a record, a tagged
//! union, a prelude container (`Nullable`, `Option`, `Array`, ...), a
//! function type, and a type parameter with no bound. `tsc` refuses the same
//! programs (TS2344). A key the checker does not read (an `extern_ts` or
//! `typeof` body, an npm type) is left to `tsc`, and so is a type parameter
//! whose bound is written `A | B`: Glyph reads that as a tagged union, while
//! `tsc` reads `string | number` as a union of primitives and accepts it
//! (G799).

use glyph_ast::{Span, TypeExpr};

use super::{imported_decl_chain_end, type_expr_source, Assigner};
use crate::ty::{Primitive, Ty};
use crate::TypeError;

/// What E0251 names for `Record`'s `K`. Glyph has no spelling for the bound
/// itself, so the message names the key kinds instead.
const KEY_BOUND: &str = "a `Record` key";

impl Assigner<'_> {
    /// E0251 when `base<args>` is the prelude `Record` and its key is decidably
    /// not key-shaped.
    pub(super) fn check_record_key(&mut self, base: &TypeExpr, args: &[TypeExpr], span: Span) {
        if !self.is_prelude_named(base, "Record") {
            return;
        }
        let [key, _] = args else { return };
        let key_ty = self.lowerer.lower(key);
        if self.key_shaped(&key_ty, 0) != Some(false) {
            return;
        }
        self.errors.push(TypeError::TypeArgumentBound {
            arg: type_expr_source(key),
            param: "K".to_string(),
            bound: KEY_BOUND.to_string(),
            owner: type_expr_source(base),
            missing: Vec::new(),
            application: true,
            record_key: true,
            span,
        });
    }

    /// Whether `ty` is key-shaped: `Some(true)` when it is, `Some(false)`
    /// when the checker decides it is not, `None` when it does not read it.
    fn key_shaped(&self, ty: &Ty, depth: usize) -> Option<bool> {
        // A chain of names can cross modules, where the per-module cycle
        // guard cannot see it.
        if depth > 16 {
            return None;
        }
        let ty = self.canonicalize_aliases(ty);
        if self.prelude_container(&ty).is_some() {
            return Some(false);
        }
        match &ty {
            Ty::Prim(Primitive::String | Primitive::Number | Primitive::Int) => Some(true),
            Ty::Prim(Primitive::Bool | Primitive::BigInt | Primitive::Void) => Some(false),
            Ty::StringLiteralUnion(_) | Ty::LiteralJoin(_) => Some(true),
            Ty::UnknownTop | Ty::Record { .. } | Ty::Union { .. } | Ty::Fn { .. } => Some(false),
            Ty::Param { name, owner } => {
                let decl = self.owner_bounds(owner)?;
                match decl.bounds.get(name) {
                    // A bound written `A | B` is an inline tagged union to
                    // Glyph and a primitive union to `tsc`: left to `tsc`.
                    Some(Some(Ty::Union { .. })) => None,
                    Some(Some(bound)) => self.key_shaped(bound, depth + 1),
                    // Declared with no bound: `tsc` refuses it too (TS2344).
                    Some(None) | None if decl.generics.contains(name) => Some(false),
                    _ => None,
                }
            }
            Ty::Named { .. } => {
                let end = self.resolve_alias_chain(&ty);
                if !matches!(end, Ty::Named { .. }) {
                    return self.key_shaped(&end, depth + 1);
                }
                let td = self.direct_type_decl(&end)?;
                if !td.generics.is_empty() {
                    return None;
                }
                match &td.body {
                    // A refinement (D39) is a key when its base is one.
                    TypeExpr::Path { .. } | TypeExpr::Generic { .. } => {
                        self.key_shaped(&self.lowerer.lower(&td.body), depth + 1)
                    }
                    TypeExpr::StringLiteralUnion { .. } => Some(true),
                    TypeExpr::Record { .. } | TypeExpr::Union { .. } | TypeExpr::Fn { .. } => Some(false),
                    TypeExpr::Extern { .. } | TypeExpr::TypeOf { .. } => None,
                }
            }
            Ty::Imported { module, name } => {
                let (_, _, decl) = imported_decl_chain_end(self.decl_ty_resolver, module.as_str(), name.as_ref())?;
                if !decl.generics.is_empty() || decl.body.is_unknown() {
                    return None;
                }
                self.key_shaped(&decl.body, depth + 1)
            }
            // An application that is not a second name: a generic record or
            // union is never a key.
            Ty::App { base, .. } => {
                let end = self.resolve_alias_chain(base);
                match &end {
                    Ty::Named { .. } => match &self.direct_type_decl(&end)?.body {
                        TypeExpr::Record { .. } | TypeExpr::Union { .. } => Some(false),
                        _ => None,
                    },
                    Ty::Imported { module, name } => {
                        let (_, _, decl) =
                            imported_decl_chain_end(self.decl_ty_resolver, module.as_str(), name.as_ref())?;
                        matches!(decl.body, Ty::Record { .. } | Ty::Union { .. }).then_some(false)
                    }
                    _ => None,
                }
            }
            Ty::Unknown | Ty::Never | Ty::Pending(_) => None,
        }
    }
}
