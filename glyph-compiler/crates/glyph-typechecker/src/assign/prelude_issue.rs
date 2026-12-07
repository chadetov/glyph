//! The prelude `Issue` against a record or union the program declares (G647,
//! D49 and D95 as amended by record 231).
//!
//! The verdict depends on which side of the pairing the prelude type is on,
//! the cut D49 already makes for an interface, and never on how either type
//! is spelled:
//!
//! - **As the value's type**, where a record or tagged union of the program is
//!   declared (local or imported, by name or through a namespace), the prelude
//!   `Issue` is another declaration and is refused whatever the declaration's
//!   shape. The declaration has a descriptor whose `parse` and `is` define
//!   membership, and an issue value carries keys a closed record refuses.
//! - **As the declared type**, a record value is compared field by field, as
//!   an interface is. No descriptor validates an issue (only a parser builds
//!   one), so D49's runtime reason does not reach it. The value is refused only
//!   where `tsc` refuses it against the prelude declaration in
//!   `runtime/glyph-prelude.d.ts`, and left undecided where the checker does
//!   not read a field's type.
//!
//! Before this, a local record was refused in both directions by its name and
//! an imported one in neither, so the same record got two verdicts depending
//! on the file it was declared in.

use super::{split_type_app, Assigner};
use crate::ty::{is_prelude_issue, ty_display, Primitive, RecordField, Ty};

/// The literal set of the prelude `Issue`'s optional `code` field, in the
/// order `runtime/glyph-prelude.d.ts` declares it. A drift test holds the two
/// equal.
pub(crate) const PRELUDE_ISSUE_CODES: [&str; 5] = ["missing", "type", "refinement", "unexpected", "depth"];

/// How a record value fits where the prelude `Issue` is declared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum IssueFit {
    /// Every field the prelude declares is accepted by a rule that looked.
    Fits,
    /// At least one field's type is one the checker does not read, and none is
    /// refused: left to `tsc`.
    Undecided,
    /// `tsc` refuses it, for the first reason in declaration order.
    Refused(IssueGap),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum IssueGap {
    /// A required field (`path`, `message`) the value does not have.
    Missing(&'static str),
    /// A required field the value declares optional.
    Optional(&'static str),
    /// A field whose type does not fit the prelude's.
    Mismatch(&'static str),
    /// The value is a tagged union, which has no fields.
    Union,
}

/// Three-valued answer for one field.
enum Tri {
    Fits,
    Undecided,
    Refused,
}

pub(super) fn is_prelude_issue_ty(ty: &Ty) -> bool {
    matches!(ty, Ty::Named { symbol, path } if is_prelude_issue(*symbol, path))
}

impl Assigner<'_> {
    /// The relation's verdict for a pairing with the prelude `Issue` on
    /// exactly one side, on canonical types: `Some(true)` refused,
    /// `Some(false)` not refused, `None` when this rule does not decide the
    /// pairing and the rest of the relation should.
    pub(super) fn prelude_issue_verdict(&self, found: &Ty, expected: &Ty) -> Option<bool> {
        match (is_prelude_issue_ty(found), is_prelude_issue_ty(expected)) {
            (true, false) => self.is_program_union_or_record(expected).then_some(true),
            (false, true) => match self.issue_fit(found)? {
                IssueFit::Refused(_) => Some(true),
                IssueFit::Fits | IssueFit::Undecided => Some(false),
            },
            _ => None,
        }
    }

    /// A record or tagged union the program declares, in this module or a
    /// sibling, written bare. An application of a generic one stays
    /// undecided against a bare name, as it does between two program types.
    fn is_program_union_or_record(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Imported { .. } => self.imported_union_or_record(ty).is_some(),
            Ty::Named { .. } => self.declared_union_or_record_body(ty).is_some(),
            _ => false,
        }
    }

    /// How `found` fits where the prelude `Issue` is declared, or `None` when
    /// `found` is not a record or union value this rule reads (an interface, a
    /// stdlib type, a primitive, a container), which the rest of the relation
    /// keeps deciding as it did.
    pub(super) fn issue_fit(&self, found: &Ty) -> Option<IssueFit> {
        let (base, _) = split_type_app(found);
        let is_union = match base {
            Ty::Record { .. } if base == found => false,
            Ty::Imported { .. } => matches!(self.imported_union_or_record(base)?.body, Ty::Union { .. }),
            Ty::Named { .. } => matches!(
                self.declared_union_or_record_body(found)?,
                glyph_ast::TypeExpr::Union { .. }
            ),
            _ => return None,
        };
        if is_union {
            return Some(IssueFit::Refused(IssueGap::Union));
        }
        let fields = self.record_fields_of(found)?;
        Some(self.issue_fields_fit(&fields))
    }

    /// The field-by-field comparison against
    /// `{ path: ReadonlyArray<string | number>, message: string, code?: ... }`,
    /// in that order. Other fields are allowed: a value that is not a literal
    /// may carry more properties under `tsc`.
    fn issue_fields_fit(&self, fields: &[RecordField]) -> IssueFit {
        let field = |name: &str| fields.iter().find(|f| f.name.as_ref() == name);
        let mut undecided = false;
        for name in ["path", "message"] {
            let Some(f) = field(name) else {
                return IssueFit::Refused(IssueGap::Missing(name));
            };
            if f.optional {
                return IssueFit::Refused(IssueGap::Optional(name));
            }
            let tri = match name {
                "path" => self.issue_path_fit(&f.ty),
                _ => self.fit_against(&f.ty, &Ty::Prim(Primitive::String)),
            };
            match tri {
                Tri::Fits => {}
                Tri::Undecided => undecided = true,
                Tri::Refused => return IssueFit::Refused(IssueGap::Mismatch(name)),
            }
        }
        if let Some(f) = field("code") {
            let codes = Ty::StringLiteralUnion(PRELUDE_ISSUE_CODES.iter().map(|c| c.to_string()).collect());
            match self.fit_against(&f.ty, &codes) {
                Tri::Fits => {}
                Tri::Undecided => undecided = true,
                Tri::Refused => return IssueFit::Refused(IssueGap::Mismatch("code")),
            }
        }
        if undecided {
            IssueFit::Undecided
        } else {
            IssueFit::Fits
        }
    }

    /// `path` is a `ReadonlyArray<string | number>` in the prelude. An
    /// `Array` passes, since a mutable array stands where a read-only one is
    /// declared, when its element is a `string` or a `number` (an `int` and a
    /// string-literal set included). Anything the relation refuses as both an
    /// `Array<string>` and an `Array<number>` is no such array.
    fn issue_path_fit(&self, ty: &Ty) -> Tri {
        let ty = self.canonicalize_aliases(ty);
        let string = Ty::Prim(Primitive::String);
        let number = Ty::Prim(Primitive::Number);
        if let Some([elem]) = self.prelude_app(&ty, "Array") {
            return match (self.fit_against(elem, &string), self.fit_against(elem, &number)) {
                (Tri::Fits, _) | (_, Tri::Fits) => Tri::Fits,
                (Tri::Refused, Tri::Refused) => Tri::Refused,
                _ => Tri::Undecided,
            };
        }
        let prelude = self.lowerer.prelude;
        let (Some(strings), Some(numbers)) = (
            crate::stdlib::array_ty(prelude, string),
            crate::stdlib::array_ty(prelude, number),
        ) else {
            return Tri::Undecided;
        };
        if self.assign_incompatible(&ty, &strings) && self.assign_incompatible(&ty, &numbers) {
            Tri::Refused
        } else {
            Tri::Undecided
        }
    }

    /// One field against the prelude's type for it, through the whole
    /// relation: accepted by a rule that looked, refused, or neither.
    fn fit_against(&self, ty: &Ty, declared: &Ty) -> Tri {
        if self.accepting_rule(ty, declared).is_some() {
            Tri::Fits
        } else if self.assign_incompatible(ty, declared) {
            Tri::Refused
        } else {
            Tri::Undecided
        }
    }

    /// The tail of an E0204/E0211 sentence when the refusal is a pairing with
    /// the prelude `Issue`, at the top or under the arguments of two
    /// applications of the same arity (`Array<..>`, `Result<.., ..>`).
    pub(super) fn prelude_issue_reason(&self, found: &Ty, expected: &Ty) -> Option<String> {
        let found = self.canonicalize_aliases(&self.expand_transparent(found));
        let expected = self.canonicalize_aliases(&self.expand_transparent(expected));
        if self.prelude_issue_verdict(&found, &expected) == Some(true) {
            let (shown, declared) = self.issue_pair_display(&found, &expected);
            return Some(if is_prelude_issue_ty(&found) {
                format!(
                    "`{shown}` is the issue every parser reports, and it is another declaration \
                     than `{declared}` whatever their fields (D49)"
                )
            } else {
                match self.issue_fit(&found)? {
                    IssueFit::Refused(IssueGap::Missing(n)) => {
                        format!("`{shown}` has no field `{n}`, which `{declared}` requires")
                    }
                    IssueFit::Refused(IssueGap::Optional(n)) => {
                        format!("the field `{n}` of `{shown}` is optional, and `{declared}` requires it")
                    }
                    IssueFit::Refused(IssueGap::Mismatch(n)) => format!(
                        "the field `{n}` of `{shown}` does not fit the `{n}` `{declared}` declares"
                    ),
                    IssueFit::Refused(IssueGap::Union) => {
                        format!("`{shown}` is a tagged union, and `{declared}` is a record")
                    }
                    IssueFit::Fits | IssueFit::Undecided => return None,
                }
            });
        }
        let (Ty::App { base: fb, args: fa }, Ty::App { base: eb, args: ea }) = (&found, &expected) else {
            return None;
        };
        if fa.len() != ea.len() || self.assign_incompatible(fb, eb) {
            return None;
        }
        fa.iter()
            .zip(ea.iter())
            .find_map(|(f, e)| self.prelude_issue_reason(f, e))
    }

    /// The two sides as the sentence's tail names them. They are the head's
    /// spellings, except that an imported declaration that would read the
    /// same as the prelude type (a sibling's `Issue` under `import a`, where
    /// the module binds no `Issue` and the prelude one prints bare) is
    /// qualified by its module, so the sentence never says a type is another
    /// declaration than itself.
    fn issue_pair_display(&self, found: &Ty, expected: &Ty) -> (String, String) {
        let shown = ty_display(&self.named_params(found));
        let declared = ty_display(&self.named_params(expected));
        if shown != declared {
            return (shown, declared);
        }
        let qualified = |ty: &Ty, plain: String| match ty {
            Ty::Imported { module, name } => {
                let key = module.as_str();
                let last = key.rsplit(['/', '.']).next().unwrap_or(key);
                format!("{last}.{name}")
            }
            _ => plain,
        };
        (qualified(found, shown.clone()), qualified(expected, declared))
    }
}

#[cfg(test)]
mod tests {
    use super::PRELUDE_ISSUE_CODES;

    /// The literal set the declared-side rule reads `code` against is the one
    /// `runtime/glyph-prelude.d.ts` declares, in its order. Adding a code to
    /// the runtime without this table would refuse a record `tsc` accepts.
    #[test]
    fn the_issue_code_set_is_the_preludes() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../runtime/glyph-prelude.d.ts");
        let text = std::fs::read_to_string(path).expect("glyph-prelude.d.ts");
        let start = text.find("type Issue = {").expect("the prelude declares Issue");
        let body = &text[start..];
        let body = &body[..body.find("};").expect("Issue's body closes")];
        let line = body
            .lines()
            .find(|l| l.trim_start().starts_with("code?:"))
            .expect("Issue declares an optional code");
        let declared: Vec<&str> = line
            .split('"')
            .enumerate()
            .filter(|(i, _)| i % 2 == 1)
            .map(|(_, s)| s)
            .collect();
        assert_eq!(declared, PRELUDE_ISSUE_CODES, "{line}");
    }
}
