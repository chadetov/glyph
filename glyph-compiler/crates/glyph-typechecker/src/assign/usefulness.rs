//! Coverage of nested patterns (G891), by the usefulness algorithm over a
//! matrix of patterns (Maranget, "Warnings for pattern matching", 2007).
//!
//! ```text
//! fn f(o: Option<string>) -> int { return match o { Some("a") => 0, None => 1, } }
//! // E0218: the payload of `Some`: no arm takes the other strings; `Some("b")` is not matched
//! fn g(r: Result<bool, string>) -> int { return match r { Ok(true) => 0, Err(_) => 1, } }
//! // E0209: `false` not covered in the payload of `Ok`; `Ok(false)` is not matched
//! ```
//!
//! The rows are the arms and the columns are positions in the value. A match
//! covers every value when the row of wildcards is not useful against the
//! arms. The constructors of a column come from its type:
//!
//! - a tagged union: its variants, each with its payload as one column;
//! - `bool`: `true` and `false`;
//! - a string-literal union: its values;
//! - `number`, `int`, `bigint` and `string`: literals over a domain with no
//!   end, so only a catch-all completes the column;
//! - an array: its lengths, up to one past the longest pattern, where the
//!   last stands for every longer length, and each element as a column;
//! - a record: one constructor, with each declared field as a column.
//!
//! A column whose type the checker does not decide reads every pattern in it
//! as a wildcard, and so does a pattern this pass does not model there. Both
//! can only hide a gap, never invent one. The pass computes a value no arm
//! takes and the position of the gap in it, which the message names.
//!
//! The same matrix says which arms can never run: an arm is useless when
//! every value it takes lands on an arm above it (E0275, a warning). That
//! question is asked only where no refutable pattern above the arm was read
//! as a wildcard, so a column the pass cannot judge hides a dead arm and
//! never invents one.

use std::collections::HashSet;

use glyph_ast::{Ident, LiteralPattern, MatchArm, Pattern, TypeExpr};

use super::{is_catch_all_pattern, union_base, Assigner, Scrutinee};
use crate::ty::{ty_display, Primitive, Ty};
use crate::{DiagnosticDecl, NestedGap, TypeError};

/// How many matrix steps one match may take before the pass gives up and
/// reports nothing, which is the conservative answer.
const BUDGET: usize = 50_000;

#[derive(Clone, Copy)]
enum Cell<'p> {
    Wild,
    Pat(&'p Pattern),
}

#[derive(Clone)]
enum Seg {
    Payload(Ident),
    Field(Ident),
    Element(usize),
}

#[derive(Clone)]
struct Col {
    ty: Ty,
    /// From the scrutinee inward.
    path: Vec<Seg>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lit {
    Str,
    Num,
    Big,
}

enum Shape {
    Union {
        name: String,
        decl: Option<DiagnosticDecl>,
        ty: Ty,
        variants: Vec<Ident>,
        /// A `Nullable` of the union: null is one more constructor, which
        /// no pattern names and only a catch-all takes (D45, G739).
        nullable: bool,
    },
    Bool,
    Values {
        name: String,
        decl: Option<DiagnosticDecl>,
        values: Vec<String>,
    },
    Unbounded {
        kind: Lit,
        nullable: bool,
    },
    Array {
        elem: Ty,
    },
    Record {
        fields: Vec<(Ident, Ty)>,
    },
    Opaque,
}

#[derive(Clone, PartialEq, Eq)]
enum Ctor {
    Variant(usize),
    Null,
    Bool(bool),
    Value(String),
    Lit(String),
}

enum Head<'p> {
    Wild,
    Ctor(Ctor, Vec<Cell<'p>>),
    Array(&'p [Pattern], bool),
}

#[derive(Clone)]
enum Wit {
    Wild,
    Variant(String, Option<Box<Wit>>),
    Lit(String),
    Record(Vec<(String, Wit)>),
    Array(Vec<Wit>, bool),
}

enum GapKind {
    Variants {
        name: String,
        decl: Option<DiagnosticDecl>,
        missing: Vec<String>,
        all: Vec<String>,
    },
    Values {
        name: String,
        decl: Option<DiagnosticDecl>,
        missing: Vec<String>,
        all: Vec<String>,
    },
    Bool(&'static str),
    Unbounded {
        kind: Lit,
        nullable: bool,
    },
    Null,
    Length {
        len: usize,
        open: bool,
    },
}

struct Gap {
    path: Vec<Seg>,
    kind: GapKind,
}

struct Found {
    wit: Vec<Wit>,
    gap: Option<Gap>,
}

/// The steps left, and whether some refutable pattern was read as a
/// wildcard because its column could not be judged. A gap found under such
/// a reading is still a gap; the absence of one is not a proof.
struct Walk {
    budget: usize,
    guessed: bool,
}

/// What the pass concluded about one `match`.
pub(super) enum Coverage {
    /// Every value lands on an arm, proved without reading any refutable
    /// pattern as a wildcard.
    Proved,
    /// A value no arm takes, below the top of the scrutinee.
    Gap(Box<TypeError>),
    /// Neither: a column the pass could not judge, a gap at the top, or the
    /// step budget ran out. The top-level checks' answer stands.
    Unsure,
}

impl Assigner<'_> {
    /// The coverage gap the usefulness algorithm finds in `arms` over
    /// `scrutinee_ty`, as the diagnostic the top level uses for the same
    /// kind of gap, with its path and a value no arm takes (record 361 §3:
    /// one mistake, one code). `None` when every value lands on an arm, or
    /// when the gap sits where nothing names a position (the pass then
    /// leaves the match to the top-level checks).
    pub(super) fn nested_coverage(
        &self,
        scrutinee_ty: &Ty,
        arms: &[MatchArm],
        match_span: glyph_ast::Span,
    ) -> Coverage {
        let ty = self.coverage_root(scrutinee_ty, arms);
        let nullable_top = self.nullable_union_inner(&ty).is_some();
        let rows: Vec<Vec<Cell>> = arms.iter().map(|a| vec![Cell::Pat(&a.pattern)]).collect();
        let cols = [Col {
            ty,
            path: Vec::new(),
        }];
        let mut walk = Walk {
            budget: BUDGET,
            guessed: false,
        };
        let found = self.missing_value(rows, &cols, &mut walk);
        if walk.budget == 0 {
            return Coverage::Unsure;
        }
        let Some(found) = found else {
            return match walk.guessed {
                true => Coverage::Unsure,
                false => Coverage::Proved,
            };
        };
        // A gap at the top is the top-level checks' to report. This pass
        // speaks only below the top, and at the top of a `Nullable` of a
        // union, which those checks do not count (G739).
        let Some(gap) = found.gap.filter(|g| !g.path.is_empty() || nullable_top) else {
            return Coverage::Unsure;
        };
        let within = (!gap.path.is_empty()).then(|| NestedGap {
            path: render_path(&gap.path),
            witness: render_wit(found.wit.first().unwrap_or(&Wit::Wild)),
        });
        Coverage::Gap(Box::new(match gap.kind {
            GapKind::Variants {
                name,
                decl,
                missing,
                all,
            } => TypeError::NonExhaustiveMatch {
                type_name: name,
                missing: missing.iter().map(|v| format!("`{v}`")).collect::<Vec<_>>().join(", "),
                union: decl,
                missing_variants: missing,
                variants: all,
                within,
                span: match_span,
            },
            GapKind::Values {
                name,
                decl,
                missing,
                all,
            } => TypeError::NonExhaustiveMatch {
                type_name: name,
                missing: missing.iter().map(|v| format!("\"{v}\"")).collect::<Vec<_>>().join(", "),
                union: decl,
                missing_variants: missing,
                variants: all,
                within,
                span: match_span,
            },
            GapKind::Null => TypeError::NullNotMatched {
                type_name: crate::display_ty(scrutinee_ty),
                within,
                span: match_span,
            },
            GapKind::Bool(missing) => TypeError::NonExhaustiveBoolMatch {
                missing: missing.to_string(),
                within,
                span: match_span,
            },
            GapKind::Unbounded { kind, nullable } => TypeError::NonExhaustiveValueMatch {
                type_name: crate::display_ty(scrutinee_ty),
                others: match (kind, nullable) {
                    (Lit::Str, false) => "the other strings",
                    (Lit::Str, true) => "null and the other strings",
                    (Lit::Num, false) => "the other numbers",
                    (Lit::Num, true) => "null and the other numbers",
                    (Lit::Big, false) => "the other bigints",
                    (Lit::Big, true) => "null and the other bigints",
                },
                widened_let: None,
                within,
                span: match_span,
            },
            GapKind::Length { len, open } => TypeError::NonExhaustiveArrayMatch {
                missing: length_words(len, open),
                within,
                span: match_span,
            },
        }))
    }

    /// The type the arms are matched against at the top: the end of the
    /// scrutinee's chain of second names, and for an undecided scrutinee
    /// whose arms name an imported union, that union, as the top-level
    /// checks count it; its payloads are read the same way.
    pub(super) fn coverage_root(&self, scrutinee_ty: &Ty, arms: &[MatchArm]) -> Ty {
        let ty = self.coverage_end(scrutinee_ty);
        if matches!(union_base(&ty), Ty::Unknown) {
            if let Some((module, name, _)) = self.imported_union_variants_from_arms(arms) {
                return Ty::Imported {
                    module,
                    name: Ident::from(name),
                };
            }
        }
        ty
    }

    /// The arms of `arms` that can never run: every value one takes lands on
    /// an arm above it (D9). Each comes with the earlier arm that takes all of
    /// its values on its own, when one does. An arm is judged only when no
    /// refutable pattern above it was read as a wildcard and the step budget
    /// held, so a column the pass cannot judge hides a dead arm and never
    /// invents one.
    pub(super) fn unreachable_arms(&self, scrutinee_ty: &Ty, arms: &[MatchArm]) -> Vec<(usize, Option<usize>)> {
        let ty = self.coverage_root(scrutinee_ty, arms);
        let cols = [Col {
            ty,
            path: Vec::new(),
        }];
        let mut out = Vec::new();
        for (i, arm) in arms.iter().enumerate().skip(1) {
            let rows: Vec<Vec<Cell>> = arms[..i].iter().map(|a| vec![Cell::Pat(&a.pattern)]).collect();
            if self.arm_is_useful(rows, &arm.pattern, &cols) != Some(false) {
                continue;
            }
            let by = (0..i).find(|&j| {
                self.arm_is_useful(vec![vec![Cell::Pat(&arms[j].pattern)]], &arm.pattern, &cols) == Some(false)
            });
            out.push((i, by));
        }
        out
    }

    /// Whether some value `q` matches gets past `rows`. `None` when the
    /// answer rests on a refutable pattern in `rows` read as a wildcard, or
    /// when the budget ran out.
    fn arm_is_useful<'p>(&self, rows: Vec<Vec<Cell<'p>>>, q: &'p Pattern, cols: &[Col]) -> Option<bool> {
        let mut walk = Walk {
            budget: BUDGET,
            guessed: false,
        };
        let useful = self.useful(rows, vec![Cell::Pat(q)], cols, &mut walk);
        (walk.budget > 0 && (useful || !walk.guessed)).then_some(useful)
    }

    /// The usefulness of `q` against `rows` over `cols` (Maranget's U):
    /// whether a value matches `q` and no row. A refutable pattern of a row
    /// read as a wildcard sets `walk.guessed`, since it can only make `q`
    /// look less useful than it is. One read so in `q` can only make it look
    /// more useful, which is the safe direction.
    fn useful<'p>(&self, rows: Vec<Vec<Cell<'p>>>, q: Vec<Cell<'p>>, cols: &[Col], walk: &mut Walk) -> bool {
        if walk.budget == 0 {
            return true;
        }
        walk.budget -= 1;
        let Some((col, rest)) = cols.split_first() else {
            return rows.is_empty();
        };
        let shape = self.column_shape(&col.ty, rows.iter().map(|r| r[0]).chain(std::iter::once(q[0])));
        let heads = heads(&shape, &rows, walk);
        let qh = head_of(&shape, q[0]);
        match &shape {
            Shape::Opaque => {
                let tail: Vec<Vec<Cell>> = rows.into_iter().map(|r| r[1..].to_vec()).collect();
                self.useful(tail, q[1..].to_vec(), rest, walk)
            }
            Shape::Record { fields } => {
                let spec = spec_record(&rows, &heads, fields.len());
                let qs = spec_record(std::slice::from_ref(&q), std::slice::from_ref(&qh), fields.len());
                let sub = record_cols(fields, col, rest);
                self.useful(spec, qs.into_iter().next().unwrap_or_default(), &sub, walk)
            }
            Shape::Array { elem } => {
                let Some(longest) = heads.iter().chain(std::iter::once(&qh)).filter_map(array_len).max() else {
                    let tail = wild_rows(rows, &heads);
                    return self.useful(tail, q[1..].to_vec(), rest, walk);
                };
                (0..=longest + 1).any(|n| {
                    let Some(qs) = spec_length(std::slice::from_ref(&q), std::slice::from_ref(&qh), n).pop() else {
                        return false;
                    };
                    let spec = spec_length(&rows, &heads, n);
                    let sub = element_cols(elem, n, col, rest);
                    self.useful(spec, qs, &sub, walk)
                })
            }
            Shape::Union { .. } | Shape::Bool | Shape::Values { .. } | Shape::Unbounded { .. } => {
                if let Head::Ctor(c, subs) = &qh {
                    let spec = spec_ctor(&rows, &heads, c);
                    let mut qs = subs.clone();
                    qs.extend_from_slice(&q[1..]);
                    let (sub, _) = self.ctor_cols(&shape, c, col, rest);
                    return self.useful(spec, qs, &sub, walk);
                }
                let present = present_ctors(&heads);
                match signature(&shape) {
                    Some(sig) if !sig.is_empty() && sig.iter().all(|c| present.contains(c)) => sig.iter().any(|c| {
                        let spec = spec_ctor(&rows, &heads, c);
                        let mut qs = match c {
                            Ctor::Variant(_) => vec![Cell::Wild],
                            _ => Vec::new(),
                        };
                        qs.extend_from_slice(&q[1..]);
                        let (sub, _) = self.ctor_cols(&shape, c, col, rest);
                        self.useful(spec, qs, &sub, walk)
                    }),
                    _ => {
                        let tail = wild_rows(rows, &heads);
                        self.useful(tail, q[1..].to_vec(), rest, walk)
                    }
                }
            }
        }
    }

    /// Whether the row of wildcards is useful against `rows` over `cols`,
    /// and if so a value no row takes (one witness per column) and where its
    /// leftmost, outermost gap is.
    fn missing_value<'p>(&self, rows: Vec<Vec<Cell<'p>>>, cols: &[Col], walk: &mut Walk) -> Option<Found> {
        if walk.budget == 0 {
            return None;
        }
        walk.budget -= 1;
        let Some((col, rest)) = cols.split_first() else {
            return rows.is_empty().then(|| Found {
                wit: Vec::new(),
                gap: None,
            });
        };
        let shape = self.column_shape(&col.ty, rows.iter().map(|r| r[0]));
        let heads = heads(&shape, &rows, walk);
        match &shape {
            Shape::Opaque => {
                let tail: Vec<Vec<Cell>> = rows.into_iter().map(|r| r[1..].to_vec()).collect();
                let mut found = self.missing_value(tail, rest, walk)?;
                found.wit.insert(0, Wit::Wild);
                Some(found)
            }
            Shape::Record { fields } => {
                let n = fields.len();
                let spec = spec_record(&rows, &heads, n);
                let sub = record_cols(fields, col, rest);
                let mut found = self.missing_value(spec, &sub, walk)?;
                let inner: Vec<Wit> = found.wit.drain(..n).collect();
                let rec = fields.iter().map(|(f, _)| f.to_string()).zip(inner).collect();
                found.wit.insert(0, Wit::Record(rec));
                Some(found)
            }
            Shape::Array { elem } => {
                let Some(longest) = heads.iter().filter_map(array_len).max() else {
                    return self.default_rows(rows, &heads, rest, walk, None);
                };
                for n in 0..=longest + 1 {
                    let open = n == longest + 1;
                    let spec = spec_length(&rows, &heads, n);
                    if spec.is_empty() {
                        let mut wit = vec![Wit::Array(vec![Wit::Wild; n], open)];
                        wit.extend(std::iter::repeat_n(Wit::Wild, rest.len()));
                        return Some(Found {
                            wit,
                            gap: Some(Gap {
                                path: col.path.clone(),
                                kind: GapKind::Length { len: n, open },
                            }),
                        });
                    }
                    let sub = element_cols(elem, n, col, rest);
                    if let Some(mut found) = self.missing_value(spec, &sub, walk) {
                        let inner: Vec<Wit> = found.wit.drain(..n).collect();
                        found.wit.insert(0, Wit::Array(inner, open));
                        return Some(found);
                    }
                }
                None
            }
            Shape::Union { .. } | Shape::Bool | Shape::Values { .. } | Shape::Unbounded { .. } => {
                let present = present_ctors(&heads);
                let signature = signature(&shape);
                let complete = signature
                    .as_ref()
                    .is_some_and(|sig| !sig.is_empty() && sig.iter().all(|c| present.contains(c)));
                if !complete {
                    let gap_here = (!present.is_empty()).then(|| self.missing_ctors(&shape, &present, col));
                    return self.default_rows(rows, &heads, rest, walk, gap_here);
                }
                for c in signature.unwrap_or_default() {
                    let spec = spec_ctor(&rows, &heads, &c);
                    let (sub, nullary) = self.ctor_cols(&shape, &c, col, rest);
                    if let Some(mut found) = self.missing_value(spec, &sub, walk) {
                        let w = match &c {
                            Ctor::Variant(i) => {
                                let Shape::Union { variants, .. } = &shape else { unreachable!() };
                                let payload = found.wit.remove(0);
                                Wit::Variant(
                                    variants[*i].to_string(),
                                    (!nullary).then(|| Box::new(payload)),
                                )
                            }
                            Ctor::Null => Wit::Lit("null".to_string()),
                            Ctor::Bool(b) => Wit::Lit(b.to_string()),
                            Ctor::Value(v) => Wit::Lit(format!("\"{v}\"")),
                            Ctor::Lit(l) => Wit::Lit(l.clone()),
                        };
                        found.wit.insert(0, w);
                        return Some(found);
                    }
                }
                None
            }
        }
    }

    /// The columns a constructor of a union-like column opens: a variant's
    /// payload, then `rest`; no column for any other constructor. The flag
    /// says the constructor has no payload.
    fn ctor_cols(&self, shape: &Shape, c: &Ctor, col: &Col, rest: &[Col]) -> (Vec<Col>, bool) {
        match (shape, c) {
            (Shape::Union { ty, variants, .. }, Ctor::Variant(i)) => {
                let v = &variants[*i];
                let payload = self.variant_payload(ty, v);
                let nullary = payload.is_none();
                let mut sub = vec![Col {
                    ty: payload.unwrap_or(Ty::Unknown),
                    path: extend(&col.path, Seg::Payload(v.clone())),
                }];
                sub.extend_from_slice(rest);
                (sub, nullary)
            }
            _ => (rest.to_vec(), true),
        }
    }

    /// The default matrix: the rows whose head is a wildcard, without that
    /// column. A value no row of it takes, with a constructor no arm names
    /// put in front, is a value no arm takes. `gap_here` is that
    /// constructor and the gap it opens at this column, when the column
    /// names any constructor at all.
    fn default_rows<'p>(
        &self,
        rows: Vec<Vec<Cell<'p>>>,
        heads: &[Head<'p>],
        rest: &[Col],
        walk: &mut Walk,
        gap_here: Option<(Wit, Gap)>,
    ) -> Option<Found> {
        let tail = wild_rows(rows, heads);
        let mut found = self.missing_value(tail, rest, walk)?;
        match gap_here {
            Some((w, gap)) => {
                found.wit.insert(0, w);
                found.gap = Some(gap);
            }
            None => found.wit.insert(0, Wit::Wild),
        }
        Some(found)
    }

    /// The constructors of an incomplete column that no arm names, as a
    /// witness for one of them and the gap they make.
    fn missing_ctors(&self, shape: &Shape, present: &[Ctor], col: &Col) -> (Wit, Gap) {
        let gap = |kind| Gap {
            path: col.path.clone(),
            kind,
        };
        match shape {
            Shape::Union {
                name,
                decl,
                ty,
                variants,
                ..
            } => {
                let missing: Vec<&Ident> = variants
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| !present.contains(&Ctor::Variant(*i)))
                    .map(|(_, v)| v)
                    .collect();
                // Every variant has an arm, so what is missing is the null
                // of a `Nullable` (G739).
                let Some(&first) = missing.first() else {
                    return (Wit::Lit("null".to_string()), gap(GapKind::Null));
                };
                let wit = Wit::Variant(
                    first.to_string(),
                    self.variant_payload(ty, first).map(|_| Box::new(Wit::Wild)),
                );
                (
                    wit,
                    gap(GapKind::Variants {
                        name: name.clone(),
                        decl: decl.clone(),
                        missing: missing.iter().map(|v| v.to_string()).collect(),
                        all: variants.iter().map(|v| v.to_string()).collect(),
                    }),
                )
            }
            Shape::Bool => {
                let (wit, missing) = match present.contains(&Ctor::Bool(true)) {
                    true => ("false", "`false`"),
                    false => ("true", "`true`"),
                };
                (Wit::Lit(wit.to_string()), gap(GapKind::Bool(missing)))
            }
            Shape::Values { name, decl, values } => {
                let missing: Vec<String> = values
                    .iter()
                    .filter(|v| !present.contains(&Ctor::Value((*v).clone())))
                    .cloned()
                    .collect();
                (
                    Wit::Lit(format!("\"{}\"", missing[0])),
                    gap(GapKind::Values {
                        name: name.clone(),
                        decl: decl.clone(),
                        missing,
                        all: values.clone(),
                    }),
                )
            }
            Shape::Unbounded { kind, nullable } => {
                let taken: Vec<&str> = present
                    .iter()
                    .filter_map(|c| match c {
                        Ctor::Lit(l) => Some(l.as_str()),
                        _ => None,
                    })
                    .collect();
                (
                    Wit::Lit(fresh_literal(*kind, &taken)),
                    gap(GapKind::Unbounded {
                        kind: *kind,
                        nullable: *nullable,
                    }),
                )
            }
            Shape::Array { .. } | Shape::Record { .. } | Shape::Opaque => {
                unreachable!("only a column with a finite or unbounded set of constructors is incomplete")
            }
        }
    }

    /// The tagged union inside a `Nullable`, read through second names (D46):
    /// `Shape` for `Nullable<Shape>`. `None` for a `Nullable` of anything
    /// else, which keeps its own reading below.
    fn nullable_union_inner(&self, ty: &Ty) -> Option<Ty> {
        let inner = self.coverage_end(&self.nullable_inner(&self.coverage_end(ty))?);
        self.required_variants(&inner).map(|_| inner)
    }

    /// The constructors a column's type gives it. `cells` is read only where
    /// the type alone does not decide: the domain of a `Nullable` the arms
    /// test with literals, and the union a pattern under `tsc`'s `any` names.
    fn column_shape<'p>(&self, ty: &Ty, cells: impl Iterator<Item = Cell<'p>> + Clone) -> Shape {
        let ty = self.coverage_end(ty);
        if let Some((union, variants)) = self.required_variants(&ty) {
            return Shape::Union {
                name: union.display().to_string(),
                decl: Some(DiagnosticDecl::from(&union)),
                ty,
                variants,
                nullable: false,
            };
        }
        // A `Nullable` of a tagged union is the union's variants and null
        // (D45). The arms name the variants, and only a catch-all takes the
        // null, which the emitted `switch` on the tag never reaches (G739).
        if let Some(inner) = self.nullable_union_inner(&ty) {
            if let Some((union, variants)) = self.required_variants(&inner) {
                return Shape::Union {
                    name: format!("Nullable<{}>", union.display()),
                    decl: Some(DiagnosticDecl::from(&union)),
                    ty: inner,
                    variants,
                    nullable: true,
                };
            }
        }
        if let Some(("Array", args)) = self.container_through_aliases(&ty, 0) {
            return Shape::Array {
                elem: args.first().cloned().unwrap_or(Ty::Unknown),
            };
        }
        if matches!(ty, Ty::Prim(Primitive::Bool)) {
            return Shape::Bool;
        }
        if let Some(values) = self.string_literal_union_values(&ty) {
            let name = match &ty {
                Ty::LiteralJoin(_) => ty_display(&ty),
                _ => values.iter().map(|v| format!("\"{v}\"")).collect::<Vec<_>>().join(" | "),
            };
            return Shape::Values {
                name,
                decl: self.string_literal_union_ref(&ty),
                values,
            };
        }
        match &ty {
            Ty::Prim(Primitive::Number | Primitive::Int) => {
                return Shape::Unbounded {
                    kind: Lit::Num,
                    nullable: false,
                }
            }
            Ty::Prim(Primitive::BigInt) => {
                return Shape::Unbounded {
                    kind: Lit::Big,
                    nullable: false,
                }
            }
            Ty::Prim(Primitive::String) => {
                return Shape::Unbounded {
                    kind: Lit::Str,
                    nullable: false,
                }
            }
            _ => {}
        }
        if self.nullable_inner(&ty).is_some() {
            // Literal arms never take null (D92), so a `Nullable` tested by
            // literals needs a catch-all, as at the top.
            let kind = cells.clone().find_map(|c| match c {
                Cell::Pat(Pattern::Literal {
                    value: LiteralPattern::String(_),
                    ..
                }) => Some(Lit::Str),
                Cell::Pat(Pattern::Literal {
                    value: LiteralPattern::Number(n),
                    ..
                }) => Some(if n.ends_with('n') { Lit::Big } else { Lit::Num }),
                _ => None,
            });
            return match kind {
                Some(kind) => Shape::Unbounded { kind, nullable: true },
                None => Shape::Opaque,
            };
        }
        let tests_fields = cells.clone().any(|c| matches!(c, Cell::Pat(Pattern::Object { .. })));
        if tests_fields {
            if let Some(fields) = self.record_fields_of(&ty) {
                return Shape::Record {
                    // An optional field may be absent, which no pattern
                    // here names, so it is not judged.
                    fields: fields
                        .into_iter()
                        .map(|f| (f.name, if f.optional { Ty::Unknown } else { f.ty }))
                        .collect(),
                };
            }
        }
        // `tsc`'s `any` may hold any variant, so a payload declared `any` is
        // read through the union its arms name, as a scrutinee of that type
        // is at the top (G892).
        if self.is_extern_any(&ty) {
            let recovered = cells.clone().find_map(|c| {
                let name = match c {
                    Cell::Pat(Pattern::Constructor { path, .. }) => path.last()?,
                    Cell::Pat(Pattern::Ident { name, .. }) => name,
                    _ => return None,
                };
                self.union_ty_of_variant(name)
            });
            if let Some(union) = recovered {
                return self.column_shape(&union, cells);
            }
        }
        Shape::Opaque
    }
}

/// How a column of `shape` reads one cell. A pattern the column does not
/// model reads as a wildcard, which can only hide a gap.
fn head_of<'p>(shape: &Shape, cell: Cell<'p>) -> Head<'p> {
    let Cell::Pat(pat) = cell else { return Head::Wild };
    match shape {
        Shape::Opaque => Head::Wild,
        Shape::Union { variants, .. } => {
            let index = |name: &Ident| variants.iter().position(|v| v == name);
            match pat {
                Pattern::Ident { name, .. } => {
                    if is_catch_all_pattern(pat, Scrutinee::Union(variants)) {
                        return Head::Wild;
                    }
                    match index(name) {
                        Some(i) => Head::Ctor(Ctor::Variant(i), vec![Cell::Wild]),
                        None => Head::Wild,
                    }
                }
                Pattern::Constructor { path, args, .. } => {
                    let Some(i) = path.last().and_then(index) else { return Head::Wild };
                    let sub = match args.as_slice() {
                        [one] => Cell::Pat(one),
                        _ => Cell::Wild,
                    };
                    Head::Ctor(Ctor::Variant(i), vec![sub])
                }
                Pattern::IsType {
                    ty: TypeExpr::Path { segments, .. },
                    ..
                } => match segments.last().and_then(index) {
                    Some(i) => Head::Ctor(Ctor::Variant(i), vec![Cell::Wild]),
                    None => Head::Wild,
                },
                _ => Head::Wild,
            }
        }
        Shape::Bool => match pat {
            Pattern::Literal {
                value: LiteralPattern::Bool(b),
                ..
            } => Head::Ctor(Ctor::Bool(*b), Vec::new()),
            _ => Head::Wild,
        },
        Shape::Values { .. } => match pat {
            Pattern::Literal {
                value: LiteralPattern::String(s),
                ..
            } => Head::Ctor(Ctor::Value(s.clone()), Vec::new()),
            _ => Head::Wild,
        },
        Shape::Unbounded { kind, .. } => match (pat, kind) {
            (
                Pattern::Literal {
                    value: LiteralPattern::String(s),
                    ..
                },
                Lit::Str,
            ) => Head::Ctor(Ctor::Lit(format!("{s:?}")), Vec::new()),
            (
                Pattern::Literal {
                    value: LiteralPattern::Number(n),
                    ..
                },
                Lit::Num | Lit::Big,
            ) => Head::Ctor(Ctor::Lit(n.clone()), Vec::new()),
            _ => Head::Wild,
        },
        Shape::Array { .. } => match pat {
            Pattern::Array { elements, rest, .. } => Head::Array(elements, rest.is_some()),
            _ => Head::Wild,
        },
        Shape::Record { fields } => match pat {
            Pattern::Object { fields: written, .. } => {
                let subs = fields
                    .iter()
                    .map(|(name, _)| {
                        match written.iter().find(|f| &f.key == name).and_then(|f| f.pattern.as_ref()) {
                            Some(p) => Cell::Pat(p),
                            None => Cell::Wild,
                        }
                    })
                    .collect();
                Head::Ctor(Ctor::Lit(String::new()), subs)
            }
            _ => Head::Wild,
        },
    }
}

/// Each row's head in a column of `shape`. A refutable pattern read as a
/// wildcard sets `walk.guessed`.
fn heads<'p>(shape: &Shape, rows: &[Vec<Cell<'p>>], walk: &mut Walk) -> Vec<Head<'p>> {
    rows.iter()
        .map(|r| {
            let h = head_of(shape, r[0]);
            if matches!((&h, r[0]), (Head::Wild, Cell::Pat(p)) if p.is_refutable()) {
                walk.guessed = true;
            }
            h
        })
        .collect()
}

/// The rows whose head is a wildcard, without that column.
fn wild_rows<'p>(rows: Vec<Vec<Cell<'p>>>, heads: &[Head<'p>]) -> Vec<Vec<Cell<'p>>> {
    rows.into_iter()
        .zip(heads)
        .filter(|(_, h)| matches!(h, Head::Wild))
        .map(|(r, _)| r[1..].to_vec())
        .collect()
}

/// The rows specialized by a record's one constructor: a field pattern per
/// declared field, a wildcard where the row names none.
fn spec_record<'p>(rows: &[Vec<Cell<'p>>], heads: &[Head<'p>], n: usize) -> Vec<Vec<Cell<'p>>> {
    rows.iter()
        .zip(heads)
        .map(|(r, h)| {
            let mut out = match h {
                Head::Ctor(_, subs) => subs.clone(),
                _ => vec![Cell::Wild; n],
            };
            out.extend_from_slice(&r[1..]);
            out
        })
        .collect()
}

fn record_cols(fields: &[(Ident, Ty)], col: &Col, rest: &[Col]) -> Vec<Col> {
    let mut sub: Vec<Col> = fields
        .iter()
        .map(|(name, ty)| Col {
            ty: ty.clone(),
            path: extend(&col.path, Seg::Field(name.clone())),
        })
        .collect();
    sub.extend_from_slice(rest);
    sub
}

fn array_len(h: &Head) -> Option<usize> {
    match h {
        Head::Array(els, _) => Some(els.len()),
        _ => None,
    }
}

/// The rows that take an array of length `n`, specialized to its elements.
fn spec_length<'p>(rows: &[Vec<Cell<'p>>], heads: &[Head<'p>], n: usize) -> Vec<Vec<Cell<'p>>> {
    rows.iter()
        .zip(heads)
        .filter_map(|(r, h)| {
            let mut out: Vec<Cell> = match h {
                Head::Wild | Head::Ctor(..) => vec![Cell::Wild; n],
                Head::Array(els, has_rest) => {
                    let fits = if *has_rest { els.len() <= n } else { els.len() == n };
                    if !fits {
                        return None;
                    }
                    let mut v: Vec<Cell> = els.iter().map(Cell::Pat).collect();
                    v.resize(n, Cell::Wild);
                    v
                }
            };
            out.extend_from_slice(&r[1..]);
            Some(out)
        })
        .collect()
}

fn element_cols(elem: &Ty, n: usize, col: &Col, rest: &[Col]) -> Vec<Col> {
    let mut sub: Vec<Col> = (0..n)
        .map(|i| Col {
            ty: elem.clone(),
            path: extend(&col.path, Seg::Element(i)),
        })
        .collect();
    sub.extend_from_slice(rest);
    sub
}

/// The rows that take constructor `c`, specialized to its payload.
fn spec_ctor<'p>(rows: &[Vec<Cell<'p>>], heads: &[Head<'p>], c: &Ctor) -> Vec<Vec<Cell<'p>>> {
    rows.iter()
        .zip(heads)
        .filter_map(|(r, h)| {
            let mut out: Vec<Cell> = match h {
                Head::Ctor(hc, subs) if hc == c => subs.clone(),
                Head::Ctor(..) => return None,
                _ => match c {
                    Ctor::Variant(_) => vec![Cell::Wild],
                    _ => Vec::new(),
                },
            };
            out.extend_from_slice(&r[1..]);
            Some(out)
        })
        .collect()
}

/// The constructors the heads name, each once, in order.
fn present_ctors(heads: &[Head]) -> Vec<Ctor> {
    let mut seen: Vec<Ctor> = Vec::new();
    for h in heads {
        if let Head::Ctor(c, _) = h {
            if !seen.contains(c) {
                seen.push(c.clone());
            }
        }
    }
    seen
}

/// Every constructor of a column with a finite set of them.
fn signature(shape: &Shape) -> Option<Vec<Ctor>> {
    match shape {
        Shape::Union { variants, nullable, .. } => Some(
            (0..variants.len())
                .map(Ctor::Variant)
                .chain(nullable.then_some(Ctor::Null))
                .collect(),
        ),
        Shape::Bool => Some(vec![Ctor::Bool(true), Ctor::Bool(false)]),
        Shape::Values { values, .. } => Some(values.iter().cloned().map(Ctor::Value).collect()),
        _ => None,
    }
}

fn extend(path: &[Seg], seg: Seg) -> Vec<Seg> {
    let mut out = path.to_vec();
    out.push(seg);
    out
}

/// A pattern as source, for a message that names an arm.
pub(super) fn pattern_text(p: &Pattern) -> String {
    match p {
        Pattern::Wildcard { .. } => "_".to_string(),
        Pattern::Else { .. } => "else".to_string(),
        Pattern::Ident { name, .. } => name.to_string(),
        Pattern::Literal { value, .. } => match value {
            LiteralPattern::String(s) => format!("\"{s}\""),
            LiteralPattern::Number(raw) => raw.clone(),
            LiteralPattern::Bool(b) => b.to_string(),
            LiteralPattern::Void => "void".to_string(),
        },
        Pattern::Constructor { path, args, .. } => {
            let head = path.iter().map(|s| s.as_ref()).collect::<Vec<_>>().join(".");
            match args.as_slice() {
                [] => head,
                _ => format!("{head}({})", args.iter().map(pattern_text).collect::<Vec<_>>().join(", ")),
            }
        }
        Pattern::Object { fields, .. } => {
            let inner: Vec<String> = fields
                .iter()
                .map(|f| match &f.pattern {
                    Some(sub) => format!("{}: {}", f.key, pattern_text(sub)),
                    None => f.key.to_string(),
                })
                .collect();
            format!("{{ {} }}", inner.join(", "))
        }
        Pattern::Array { elements, rest, .. } => {
            let mut inner: Vec<String> = elements.iter().map(pattern_text).collect();
            if let Some(r) = rest {
                inner.push(format!("...{}", pattern_text(r)));
            }
            format!("[{}]", inner.join(", "))
        }
        Pattern::IsType { ty, .. } => format!("is {}", super::type_expr_source(ty)),
    }
}

/// A literal of `kind` that no arm names, written as source. Strings are
/// taken in order from "a", numbers from 0.
fn fresh_literal(kind: Lit, taken: &[&str]) -> String {
    let taken: HashSet<&str> = taken.iter().copied().collect();
    match kind {
        Lit::Str => {
            for c in 'a'..='z' {
                let s = format!("{:?}", c.to_string());
                if !taken.contains(s.as_str()) {
                    return s;
                }
            }
            (0..)
                .map(|i| format!("{:?}", format!("a{i}")))
                .find(|s| !taken.contains(s.as_str()))
                .expect("an unbounded supply")
        }
        Lit::Num => {
            let used: Vec<f64> = taken.iter().filter_map(|t| t.parse::<f64>().ok()).collect();
            (0..)
                .find(|i: &i64| !used.contains(&(*i as f64)))
                .expect("an unbounded supply")
                .to_string()
        }
        Lit::Big => (0..)
            .map(|i: i64| format!("{i}n"))
            .find(|s| !taken.contains(s.as_str()))
            .expect("an unbounded supply"),
    }
}

/// The words the top-level E0208 uses for an uncovered length.
fn length_words(len: usize, open: bool) -> String {
    match (len, open) {
        (0, false) => "the empty array".to_string(),
        (0, true) => "arrays of any length".to_string(),
        (n, true) => format!("arrays of length {n} or longer"),
        (n, false) => format!("arrays of length {n}"),
    }
}

/// The path to a gap, read from the gap outward.
fn render_path(path: &[Seg]) -> String {
    path.iter()
        .rev()
        .map(|s| match s {
            Seg::Payload(v) => format!("the payload of `{v}`"),
            Seg::Field(f) => format!("field `{f}`"),
            Seg::Element(i) => format!("element {i}"),
        })
        .collect::<Vec<_>>()
        .join(" of ")
}

/// A witness written as a value of the scrutinee's type, `_` for any value.
fn render_wit(w: &Wit) -> String {
    match w {
        Wit::Wild => "_".to_string(),
        Wit::Lit(l) => l.clone(),
        Wit::Variant(n, None) => n.clone(),
        Wit::Variant(n, Some(p)) => format!("{n}({})", render_wit(p)),
        Wit::Record(fields) => {
            let shown: Vec<String> = fields
                .iter()
                .filter(|(_, w)| !matches!(w, Wit::Wild))
                .map(|(f, w)| format!("{f}: {}", render_wit(w)))
                .collect();
            if shown.is_empty() {
                return "_".to_string();
            }
            let more = if shown.len() < fields.len() { ", ..." } else { "" };
            format!("{{ {}{more} }}", shown.join(", "))
        }
        Wit::Array(items, open) => {
            let mut parts: Vec<String> = items.iter().map(render_wit).collect();
            if *open {
                parts.push("...".to_string());
            }
            format!("[{}]", parts.join(", "))
        }
    }
}
