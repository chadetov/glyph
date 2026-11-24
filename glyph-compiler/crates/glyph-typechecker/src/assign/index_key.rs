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
//!   spelling a number (`v["0"]`) is not judged, since `tsc` writes it as
//!   the numeric property.
//! * `Record<K, V>` with `K` a `string`: any string, and a number, which
//!   `keyof` of a string index signature holds too.
//! * `Record<K, V>` with `K` a `number`: a number. A string literal spelling
//!   a number (`r["1"]`) is not judged, since `tsc` reads it as the numeric
//!   property on a write.
//! * `Record<K, V>` with `K` a string-literal union: a key the union holds.
//!
//! Not judged: a container the checker does not read as one of these, a key
//! type that is none of these (a type parameter, an interop type), and a key
//! whose own type the checker does not know. Every refusal here is one `tsc`
//! makes, at the write (TS7053, TS7015, TS2538) or through the emitted
//! `__glyph_index` helper at a read (TS2345).

use glyph_ast::Expr;

use super::{ty_is_decidable, Assigner, KeyDomain};
use crate::builtin_members::BuiltinReceiver;
use crate::pending::expr_source;
use crate::ty::{ty_display, Primitive, Ty};
use crate::TypeError;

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
        let (expected, map) = match &domain {
            IndexKey::Array => {
                if self.names_array_member(&found_canon) || spells_a_number(&found_canon) {
                    return;
                }
                (Ty::Prim(Primitive::Number), None)
            }
            IndexKey::Map { declared, domain } => {
                match domain {
                    // `keyof Record<string, V>` is `string | number`.
                    KeyDomain::String => {
                        if self.value_refusal(index, &found, &Ty::Prim(Primitive::Number)).is_none() {
                            return;
                        }
                    }
                    KeyDomain::Number => {
                        if spells_a_number(&found_canon) {
                            return;
                        }
                    }
                    KeyDomain::Literals(_) => {}
                    // A refined key, a type parameter and a key the checker
                    // cannot read are not judged.
                    KeyDomain::Refined(_) | KeyDomain::Param(_) | KeyDomain::Undecided => return,
                }
                (declared.clone(), Some(expr_source(object)))
            }
        };
        let Some(r) = self.value_refusal(index, &found, &expected) else {
            return;
        };
        let accepted = self.accepted_values(&expected);
        self.errors.push(TypeError::IndexKeyMismatch {
            expected: ty_display(&self.named_params(&expected)),
            found: r.found,
            accepted,
            map,
            span: index.span(),
        });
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

/// Whether `ty` is a string-literal type whose every member spells a number.
fn spells_a_number(ty: &Ty) -> bool {
    match ty {
        Ty::StringLiteralUnion(values) => {
            !values.is_empty() && values.iter().all(|v| v.parse::<f64>().is_ok_and(f64::is_finite))
        }
        _ => false,
    }
}
