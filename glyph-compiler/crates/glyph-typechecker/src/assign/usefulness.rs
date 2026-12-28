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
//! The same matrix says which arms can never run. That is left for a later
//! warning; this pass reports coverage only.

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
        let mut ty = self.coverage_end(scrutinee_ty);
        // An undecided scrutinee whose arms name an imported union is counted
        // against that union at the top; its payloads are read the same way.
        if matches!(union_base(&ty), Ty::Unknown) {
            if let Some((module, name, _)) = self.imported_union_variants_from_arms(arms) {
                ty = Ty::Imported {
                    module,
                    name: Ident::from(name),
                };
            }
        }
        let rows: Vec<Vec<Cell>> = arms.iter().map(|a| vec![Cell::Pat(&a.pattern)]).collect();
        let cols = [Col {
            ty: ty.clone(),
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
        // speaks only below the top.
        let Some(gap) = found.gap.filter(|g| !g.path.is_empty()) else {
            return Coverage::Unsure;
        };
        let within = Some(NestedGap {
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
        let heads: Vec<Head<'p>> = rows
            .iter()
            .map(|r| {
                let h = head_of(&shape, r[0]);
                if matches!((&h, r[0]), (Head::Wild, Cell::Pat(p)) if p.is_refutable()) {
                    walk.guessed = true;
                }
                h
            })
            .collect();
        match &shape {
            Shape::Opaque => {
                let tail: Vec<Vec<Cell>> = rows.into_iter().map(|r| r[1..].to_vec()).collect();
                let mut found = self.missing_value(tail, rest, walk)?;
                found.wit.insert(0, Wit::Wild);
                Some(found)
            }
            Shape::Record { fields } => {
                let n = fields.len();
                let spec: Vec<Vec<Cell>> = rows
                    .iter()
                    .zip(&heads)
                    .map(|(r, h)| {
                        let mut out = match h {
                            Head::Ctor(_, subs) => subs.clone(),
                            _ => vec![Cell::Wild; n],
                        };
                        out.extend_from_slice(&r[1..]);
                        out
                    })
                    .collect();
                let mut sub: Vec<Col> = fields
                    .iter()
                    .map(|(name, ty)| Col {
                        ty: ty.clone(),
                        path: extend(&col.path, Seg::Field(name.clone())),
                    })
                    .collect();
                sub.extend_from_slice(rest);
                let mut found = self.missing_value(spec, &sub, walk)?;
                let inner: Vec<Wit> = found.wit.drain(..n).collect();
                let rec = fields.iter().map(|(f, _)| f.to_string()).zip(inner).collect();
                found.wit.insert(0, Wit::Record(rec));
                Some(found)
            }
            Shape::Array { elem } => {
                let longest = heads
                    .iter()
                    .filter_map(|h| match h {
                        Head::Array(els, _) => Some(els.len()),
                        _ => None,
                    })
                    .max();
                let Some(longest) = longest else {
                    return self.default_rows(rows, &heads, rest, walk, None);
                };
                for n in 0..=longest + 1 {
                    let open = n == longest + 1;
                    let spec: Vec<Vec<Cell>> = rows
                        .iter()
                        .zip(&heads)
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
                        .collect();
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
                    let mut sub: Vec<Col> = (0..n)
                        .map(|i| Col {
                            ty: elem.clone(),
                            path: extend(&col.path, Seg::Element(i)),
                        })
                        .collect();
                    sub.extend_from_slice(rest);
                    if let Some(mut found) = self.missing_value(spec, &sub, walk) {
                        let inner: Vec<Wit> = found.wit.drain(..n).collect();
                        found.wit.insert(0, Wit::Array(inner, open));
                        return Some(found);
                    }
                }
                None
            }
            Shape::Union { .. } | Shape::Bool | Shape::Values { .. } | Shape::Unbounded { .. } => {
                let present: Vec<Ctor> = {
                    let mut seen: Vec<Ctor> = Vec::new();
                    for h in &heads {
                        if let Head::Ctor(c, _) = h {
                            if !seen.contains(c) {
                                seen.push(c.clone());
                            }
                        }
                    }
                    seen
                };
                let signature: Option<Vec<Ctor>> = match &shape {
                    Shape::Union { variants, .. } => Some((0..variants.len()).map(Ctor::Variant).collect()),
                    Shape::Bool => Some(vec![Ctor::Bool(true), Ctor::Bool(false)]),
                    Shape::Values { values, .. } => Some(values.iter().cloned().map(Ctor::Value).collect()),
                    _ => None,
                };
                let complete = signature
                    .as_ref()
                    .is_some_and(|sig| !sig.is_empty() && sig.iter().all(|c| present.contains(c)));
                if !complete {
                    let gap_here = (!present.is_empty()).then(|| self.missing_ctors(&shape, &present, col));
                    return self.default_rows(rows, &heads, rest, walk, gap_here);
                }
                for c in signature.unwrap_or_default() {
                    let spec: Vec<Vec<Cell>> = rows
                        .iter()
                        .zip(&heads)
                        .filter_map(|(r, h)| {
                            let mut out: Vec<Cell> = match h {
                                Head::Ctor(hc, subs) if *hc == c => subs.clone(),
                                Head::Ctor(..) => return None,
                                _ => match c {
                                    Ctor::Variant(_) => vec![Cell::Wild],
                                    _ => Vec::new(),
                                },
                            };
                            out.extend_from_slice(&r[1..]);
                            Some(out)
                        })
                        .collect();
                    let (sub, nullary) = match (&shape, &c) {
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
                    };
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
        let tail: Vec<Vec<Cell>> = rows
            .into_iter()
            .zip(heads)
            .filter(|(_, h)| matches!(h, Head::Wild))
            .map(|(r, _)| r[1..].to_vec())
            .collect();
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
            } => {
                let missing: Vec<&Ident> = variants
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| !present.contains(&Ctor::Variant(*i)))
                    .map(|(_, v)| v)
                    .collect();
                let first = missing[0];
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
            };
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

fn extend(path: &[Seg], seg: Seg) -> Vec<Seg> {
    let mut out = path.to_vec();
    out.push(seg);
    out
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
