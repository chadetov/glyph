//! E0274: a `match` arm that can never match the scrutinee (G729).
//!
//! ```text
//! type Rec = { name: string, n: number, }
//! fn f(r: Rec) -> int { return match r { "a" => 0, else => 1, } }   // E0274
//! fn g(s: string) -> int { return match s { 1 => 0, else => 1, } }  // E0274
//! fn h(s: string) -> int { return match s { "a" => 0, else => 1, } } // accepted
//! ```
//!
//! Before coverage is counted, each arm that tests the value is judged
//! against the scrutinee's type, read through second names (D46). A literal
//! arm is refused when the literal and the scrutinee could never be equal, by
//! the relation E0270 applies to `==` (`never_equal`): a `Nullable<T>` holds
//! every value of `T` (D45), so it is judged as `T` or null. `tsc` refuses
//! the same arm as TS2678, or as TS2559 when the scrutinee is a record whose
//! fields are all optional.
//!
//! A string literal over a string-literal union is G305's (E0220): the arm
//! names a value the set does not hold, which is a different mistake with its
//! own did-you-mean. The union reached through a `Nullable` is held to the
//! same rule here, since the coverage path reads only a bare union.
//!
//! A variant head (`Circle`, `Circle(k)`, `Shape.Circle`) is refused when
//! the scrutinee's type, read through a `Nullable`, is decided at its top and
//! is not a tagged union: D9 reads the head as a variant of the scrutinee's
//! own union, and a record, an array or a primitive has none. `tsc` refuses
//! the emitted `.tag` read (TS2339), except over a record that happens to
//! have `tag` and `value` fields, which is refused here alone (class b).
//!
//! An array pattern (`[]`, `[a, ...rest]`) is refused when the scrutinee's
//! type, read through a `Nullable`, is not an array: a `number`, a `bool`, a
//! `bigint`, a tagged union and a declared record or interface with no
//! `length` field, whose emitted `.length` read `tsc` refuses (TS2339,
//! G894), and a `string` or a record with a `length` field, which `tsc`
//! accepts because the emitted test reads `.length` (G900, class b). A
//! function and a map keep it.
//!
//! A scrutinee that is one of the body's own bounded type parameters is
//! judged as its bound, for both rules, as `tsc` judges `case "a"` over a
//! `T extends number` (TS2678); `==` reads it the same way (record 360).
//!
//! Not judged for E0274: a scrutinee the checker does not type, `unknown`, a
//! type parameter with no bound and a pending value, exactly what E0270
//! leaves alone, and `tsc`'s `any` (an `extern_ts("any")` type), which may
//! hold any variant (G892).
//!
//! The declared `unknown` gets E0265 instead, for an arm that reads it by its
//! shape (G732, D65): a variant head, an array pattern or an object pattern,
//! at the top or where a payload or a field is declared `unknown`, read
//! through second names and a `Nullable`. Its emitted test reads `.tag`,
//! `.value`, `.length` or a field, which `tsc` refuses (TS18046). Such an arm could match at run time, so E0274's
//! "can never match" would be false. One mistake gets one diagnostic: the
//! first such arm carries it, with the count of the others. A literal arm, an
//! `is` arm, a binding and `else` read nothing off the value and stay
//! accepted. A `match`
//! with a refused arm gets no coverage error, so the one mistake is reported
//! once (record 148).

use glyph_ast::{Expr, LiteralPattern, MatchArm, ObjectPatternField, Pattern, Span};

use super::{
    nearest_name, number_literal_primitive, split_type_app, stdlib_type_fields, Assigner, ImportedTypeVisibility,
    ReceiverRead,
};
use crate::builtin_members::BuiltinReceiver;
use crate::ty::{ty_display, Primitive, Ty};
use crate::{DiagnosticDecl, ImpossibleArmKind, MemberlessParam, TypeError};

impl Assigner<'_> {
    /// E0274 and the `Nullable` half of G305 over `arms`, against the
    /// scrutinee's own type (`decided`, before any union is recovered from
    /// the arms). True when an arm was refused with E0274, which the caller
    /// reads to leave coverage uncounted.
    pub(super) fn judge_impossible_arms(&mut self, subject: &Expr, decided: &Ty, arms: &[MatchArm]) -> bool {
        let scrutinee = self.coverage_end(decided);
        let shown = self.judged_display(decided, crate::display_ty(decided));
        let mut refused = false;
        let not_a_union = self.not_a_union(&scrutinee);
        // G732: the patterns that read a value of the decided `unknown` by its
        // shape, at the top and nested, in source order. One E0265 per match.
        let mut reads: Vec<ShapeRead> = Vec::new();
        let top_unknown = self.decided_unknown(decided);
        // G893: a variant head, an array pattern or an object pattern that
        // tests a field, over a memberless type parameter, at the top and
        // nested. One E0210 per match.
        let mut param_reads: Vec<ParamRead> = Vec::new();
        let top_param = self.memberless_scrutinee(decided);
        for arm in arms {
            if top_unknown && reads_shape(&arm.pattern) && self.head_resolved(&arm.pattern) {
                reads.push(ShapeRead {
                    head: shape_head(&arm.pattern),
                    within: None,
                    type_name: ty_display(decided),
                    span: arm.pattern.span(),
                });
                continue;
            }
            if let (Some((param, type_name)), Some(head)) = (&top_param, memberless_read(&arm.pattern)) {
                if self.head_resolved(&arm.pattern) {
                    param_reads.push(ParamRead {
                        head,
                        within: None,
                        type_name: type_name.clone(),
                        param: *param,
                        span: arm.pattern.span(),
                    });
                }
                continue;
            }
            if let Some((head, kind)) = self.over_nullable(decided, &arm.pattern) {
                refused = true;
                self.errors.push(TypeError::ImpossibleArm {
                    arm: head,
                    scrutinee: shown.clone(),
                    kind,
                    nested: false,
                    cause: None,
                    span: arm.pattern.span(),
                });
                continue;
            }
            if let Some(head) = variant_head(&arm.pattern) {
                // A head that names nothing is the resolver's E0103 already:
                // one mistake, one diagnostic.
                let resolved = self.resolved.resolutions.get(arm.pattern.span()).is_some();
                if not_a_union && resolved {
                    refused = true;
                    self.errors.push(TypeError::ImpossibleArm {
                        arm: head,
                        scrutinee: shown.clone(),
                        kind: ImpossibleArmKind::Variant,
                        nested: false,
                        cause: self.scrutinee_decl(&scrutinee),
                        span: arm.pattern.span(),
                    });
                } else {
                    // The head can match: the same rule, one level down, at
                    // the pattern its payload is matched against.
                    refused |= self.judge_payload(decided, &arm.pattern, &mut reads, &mut param_reads);
                }
                continue;
            }
            if let Pattern::Object { fields, .. } = &arm.pattern {
                refused |= self.judge_fields(decided, fields, &mut reads, &mut param_reads);
                continue;
            }
            if let Pattern::Array { elements, rest, span } = &arm.pattern {
                if self.not_an_array(&scrutinee) {
                    refused = true;
                    self.errors.push(TypeError::ImpossibleArm {
                        arm: array_text(elements, rest),
                        scrutinee: shown.clone(),
                        kind: ImpossibleArmKind::Array,
                        nested: false,
                        cause: self.scrutinee_decl(&scrutinee),
                        span: *span,
                    });
                }
                continue;
            }
            let Pattern::Literal { value, span } = &arm.pattern else {
                continue;
            };
            let Some(literal) = literal_ty(value) else { continue };
            if let LiteralPattern::String(s) = value {
                if self.outside_nullable_literal_set(&scrutinee, s, arms, *span) {
                    continue;
                }
                if self.string_literal_union_values(&self.expand_transparent(&scrutinee)).is_some() {
                    // G305 judges it where coverage is counted.
                    continue;
                }
            }
            if self.never_equal(&literal, &scrutinee) {
                refused = true;
                self.errors.push(TypeError::ImpossibleArm {
                    arm: literal_text(value),
                    scrutinee: shown.clone(),
                    kind: ImpossibleArmKind::Literal,
                    nested: false,
                    cause: self.scrutinee_decl(&scrutinee),
                    span: *span,
                });
            }
        }
        if let Some(first) = reads.first() {
            let subject = match first.within {
                Some(_) => None,
                None => {
                    let source = crate::pending::expr_source(subject);
                    (!source.contains("...")).then_some(source)
                }
            };
            self.errors.push(TypeError::UnknownTopUse {
                subject,
                type_name: first.type_name.clone(),
                use_: crate::UnknownTopUseKind::Pattern {
                    head: first.head.clone(),
                    within: first.within.clone(),
                    others: reads.len() - 1,
                },
                param: None,
                span: first.span,
            });
            refused = true;
        }
        if let Some(first) = param_reads.first() {
            self.errors.push(TypeError::PatternOnMemberlessParam {
                head: first.head.clone(),
                within: first.within.clone(),
                others: param_reads.len() - 1,
                type_name: first.type_name.clone(),
                param: first.param,
                span: first.span,
            });
            refused = true;
        }
        refused
    }

    /// G893: which memberless kind `ty` is, read through a `Nullable` (D45),
    /// when it is one of the enclosing body's own type parameters whose bound
    /// declares no member (G504, D58), with the parameter as the program
    /// writes it.
    fn memberless_scrutinee(&self, ty: &Ty) -> Option<(MemberlessParam, String)> {
        let inner = self.nullable_inner(ty).unwrap_or_else(|| ty.clone());
        let param = self.memberless_param(&inner)?;
        Some((param, ty_display(&self.named_params(&inner))))
    }

    /// Whether `ty` is the decided `unknown` (G381's predicate): the written
    /// word, a second name of it (D46), or either inside a `Nullable` (D45:
    /// `Nullable<unknown>` is `unknown | null`, which `tsc` reads as
    /// `unknown`). A value the checker has no type for is not.
    pub(super) fn decided_unknown(&self, ty: &Ty) -> bool {
        let inner = self.nullable_inner(ty).unwrap_or_else(|| ty.clone());
        matches!(self.canonicalize_aliases(&inner), Ty::UnknownTop)
    }

    /// Whether a variant head names something, so an unresolved one stays the
    /// resolver's E0103 alone. An array or object pattern has no head to
    /// resolve.
    fn head_resolved(&self, pattern: &Pattern) -> bool {
        match pattern {
            Pattern::Array { .. } | Pattern::Object { .. } => true,
            _ => self.resolved.resolutions.get(pattern.span()).is_some(),
        }
    }

    /// G729's nested positions: the arm rule at a pattern inside an arm,
    /// against the type of the value it is matched against. `ty` is that
    /// value's type as the checker decided it. True when a pattern was
    /// refused.
    ///
    /// A literal is refused when `never_equal` says so, a variant head when
    /// the value is decided and not a tagged union, as at the top. A string
    /// literal over a string-literal union, read through a `Nullable`, is
    /// G305's: a value the set does not hold is E0220, as at the top, so one
    /// mistake has one code wherever it is written. A head that can match,
    /// and an object pattern, are walked one more level. Array elements are
    /// not walked.
    fn judge_nested(
        &mut self,
        ty: &Ty,
        pattern: &Pattern,
        within: &str,
        reads: &mut Vec<ShapeRead>,
        param_reads: &mut Vec<ParamRead>,
    ) -> bool {
        let scrutinee = self.coverage_end(ty);
        if reads_shape(pattern) && self.head_resolved(pattern) && self.decided_unknown(ty) {
            reads.push(ShapeRead {
                head: shape_head(pattern),
                within: Some(within.to_string()),
                type_name: ty_display(ty),
                span: pattern.span(),
            });
            return false;
        }
        if let Some(head) = memberless_read(pattern) {
            if let Some((param, type_name)) = self.memberless_scrutinee(ty) {
                if self.head_resolved(pattern) {
                    param_reads.push(ParamRead {
                        head,
                        within: Some(within.to_string()),
                        type_name,
                        param,
                        span: pattern.span(),
                    });
                }
                return false;
            }
        }
        if let Some((head, kind)) = self.over_nullable(ty, pattern) {
            self.errors.push(TypeError::ImpossibleArm {
                arm: head,
                scrutinee: self.judged_display(ty, crate::display_ty(ty)),
                kind,
                nested: true,
                cause: None,
                span: pattern.span(),
            });
            return true;
        }
        if let Some(head) = variant_head(pattern) {
            let resolved = self.resolved.resolutions.get(pattern.span()).is_some();
            if resolved && self.not_a_union(&scrutinee) {
                self.errors.push(TypeError::ImpossibleArm {
                    arm: head,
                    scrutinee: self.judged_display(ty, crate::display_ty(ty)),
                    kind: ImpossibleArmKind::Variant,
                    nested: true,
                    cause: self.scrutinee_decl(&scrutinee),
                    span: pattern.span(),
                });
                return true;
            }
            return self.judge_payload(ty, pattern, reads, param_reads);
        }
        match pattern {
            Pattern::Object { fields, .. } => self.judge_fields(ty, fields, reads, param_reads),
            Pattern::Array { elements, rest, span } => {
                if !self.not_an_array(&scrutinee) {
                    return false;
                }
                self.errors.push(TypeError::ImpossibleArm {
                    arm: array_text(elements, rest),
                    scrutinee: self.judged_display(ty, crate::display_ty(ty)),
                    kind: ImpossibleArmKind::Array,
                    nested: true,
                    cause: self.scrutinee_decl(&scrutinee),
                    span: *span,
                });
                true
            }
            Pattern::Literal { value, span } => {
                let Some(literal) = literal_ty(value) else { return false };
                if let LiteralPattern::String(text) = value {
                    let inner = self.nullable_inner(&scrutinee).unwrap_or_else(|| scrutinee.clone());
                    if let Some(values) = self.string_literal_union_values(&self.expand_transparent(&inner)) {
                        // G305's rule, one level down: a value the set does
                        // not hold is E0220 with its did-you-mean, the code
                        // the same arm gets at the top (record 361).
                        if values.iter().any(|v| v == text) {
                            return false;
                        }
                        self.errors.push(TypeError::UnknownLiteralPattern {
                            union: ty_display(&scrutinee),
                            value: text.clone(),
                            suggestion: nearest_name(text, values.iter().map(String::as_str)),
                            span: *span,
                        });
                        return true;
                    }
                }
                if !self.never_equal(&literal, &scrutinee) {
                    return false;
                }
                self.errors.push(TypeError::ImpossibleArm {
                    arm: literal_text(value),
                    scrutinee: self.judged_display(ty, crate::display_ty(ty)),
                    kind: ImpossibleArmKind::Literal,
                    nested: true,
                    cause: self.scrutinee_decl(&scrutinee),
                    span: *span,
                });
                true
            }
            _ => false,
        }
    }

    /// The pattern a variant's payload is matched against (`Circle("a")`,
    /// `Some("a")`), judged against the payload's type over `ty`. A payload
    /// whose type is not known is not judged.
    fn judge_payload(
        &mut self,
        ty: &Ty,
        pattern: &Pattern,
        reads: &mut Vec<ShapeRead>,
        param_reads: &mut Vec<ParamRead>,
    ) -> bool {
        let Pattern::Constructor { path, args, .. } = pattern else { return false };
        let [sub] = args.as_slice() else { return false };
        let Some(variant) = path.last() else { return false };
        let Some(payload) = self.variant_payload(ty, variant) else { return false };
        let within = format!("the payload of `{variant}`");
        self.judge_nested(&payload, sub, &within, reads, param_reads)
    }

    /// Each field pattern of an object pattern (`{ name: 1, n }`), judged
    /// against the field's type in `ty`, read as the field check reads it.
    /// A field that only binds a name is not a test and is not judged, and a
    /// type with no field table is not judged.
    fn judge_fields(
        &mut self,
        ty: &Ty,
        fields: &[ObjectPatternField],
        reads: &mut Vec<ShapeRead>,
        param_reads: &mut Vec<ParamRead>,
    ) -> bool {
        let shape = self
            .record_shape_of(ty)
            .or_else(|| self.record_shape_of(&self.canonicalize_aliases(ty)));
        let Some(shape) = shape else { return false };
        let mut refused = false;
        for pf in fields {
            if pf.bound_name().is_some() {
                continue;
            }
            let Some(sub) = &pf.pattern else { continue };
            let Some(rf) = shape.fields.iter().find(|rf| rf.name == pf.key) else { continue };
            let field_ty = rf.ty.clone();
            let within = format!("the field `{}`", pf.key);
            refused |= self.judge_nested(&field_ty, sub, &within, reads, param_reads);
        }
        refused
    }

    /// Whether a variant head can never match `scrutinee`: its type is
    /// decided at the top, read through a `Nullable` (D45), and is not a
    /// tagged union. Only the top decides, since no array, record or
    /// primitive is a union whatever its parts are. A type from a module this
    /// compile cannot read is not judged, and neither is `tsc`'s `any` (a
    /// declaration whose body is `extern_ts("any")`, G864), which may hold a
    /// `Circle` and is read as an undecided value is (G892).
    fn not_a_union(&self, scrutinee: &Ty) -> bool {
        let scrutinee = &self.read_through_bound(scrutinee);
        let inner = self.nullable_inner(scrutinee).unwrap_or_else(|| scrutinee.clone());
        if !matches!(self.imported_type_visibility(&inner), ImportedTypeVisibility::Visible) {
            return false;
        }
        if self.is_extern_any(&inner) {
            return false;
        }
        if self.required_variants(&inner).is_some() {
            return false;
        }
        let top = self.expand_transparent(&inner);
        if self.required_variants(&top).is_some() {
            return false;
        }
        !matches!(
            top,
            Ty::Unknown | Ty::UnknownTop | Ty::Param { .. } | Ty::Pending(_) | Ty::Never | Ty::Union { .. }
        )
    }

    /// Whether an array pattern can never match `scrutinee`: its type, read
    /// through a `Nullable` (D45) and a type parameter's bound, is not an
    /// array. That is a `number`, an `int`, a `bigint`, a `bool`, a tagged
    /// union (the prelude `Option` and `Result` among them), and a record or
    /// interface the program declares, structural or by name, whose emitted
    /// `.length` read `tsc` refuses (TS2339, G894). A `string`, a
    /// string-literal union and a record with a `length` field are not arrays
    /// either (G900): Glyph reads nothing through a value's apparent type, so
    /// the `.length` the emitted test reads, which `tsc` accepts and which
    /// lets an empty string match `[]` at run time, is an accident of the
    /// lowering (class b).
    ///
    /// Not judged: an array; a `Record<K, V>` map; a function type; a stdlib
    /// type; `tsc`'s `any`; a type from a module this compile cannot read; and
    /// every undecided type, `unknown` included (E0265 reads it).
    fn not_an_array(&self, scrutinee: &Ty) -> bool {
        let scrutinee = &self.read_through_bound(scrutinee);
        let inner = self.nullable_inner(scrutinee).unwrap_or_else(|| scrutinee.clone());
        if !matches!(self.imported_type_visibility(&inner), ImportedTypeVisibility::Visible) {
            return false;
        }
        if self.is_extern_any(&inner) {
            return false;
        }
        // A type the walk cannot read to its end may still be a declared
        // record, an interface or a prelude union, which the steps below read.
        if let ReceiverRead::Receiver(receiver, _) = self.builtin_receiver_read(&inner) {
            return matches!(
                receiver,
                BuiltinReceiver::Number | BuiltinReceiver::BigInt | BuiltinReceiver::Bool | BuiltinReceiver::String
            );
        }
        let top = self.expand_transparent(&inner);
        if self.required_variants(&inner).is_some() || self.required_variants(&top).is_some() {
            return true;
        }
        if self.resolves_to_map(&inner) || stdlib_type_fields(self, &inner).is_some() {
            return false;
        }
        let shape = self
            .record_shape_of(&inner)
            .or_else(|| self.record_shape_of(&self.canonicalize_aliases(&inner)));
        shape.is_some()
    }

    /// G305 through a `Nullable`: a string literal over `Nullable<U>`, where
    /// `U` is a string-literal union that does not hold it, is E0220 as it is
    /// over `U` itself. True when that is the case and the error is written.
    fn outside_nullable_literal_set(&mut self, scrutinee: &Ty, s: &str, arms: &[MatchArm], span: glyph_ast::Span) -> bool {
        let Some(inner) = self.nullable_inner(scrutinee) else { return false };
        let Some(values) = self.string_literal_union_values(&self.expand_transparent(&inner)) else {
            return false;
        };
        if values.iter().any(|v| v == s) {
            // A value of the set: never refused.
            return true;
        }
        let named = |v: &&String| {
            arms.iter().any(|a| {
                matches!(&a.pattern, Pattern::Literal { value: LiteralPattern::String(o), .. } if o == *v)
            })
        };
        self.errors.push(TypeError::UnknownLiteralPattern {
            union: ty_display(scrutinee),
            value: s.to_string(),
            suggestion: nearest_name(s, values.iter().filter(|v| !named(v)).map(String::as_str)),
            span,
        });
        true
    }

    /// G911: a variant head or an array pattern over a value of type
    /// `Nullable<..>`, read through second names (D46), with the kind E0274
    /// gives it. D45 has no `match` on a `Nullable`: the emitted test reads
    /// `.tag` or `.length` before any arm, so a null throws, and `tsc`
    /// refuses the read (TS18047), whatever the arms beside it. The spelling
    /// is `??` or `nullable.to_option(x)` and a match on the `Option`. A head
    /// that names nothing is the resolver's E0103 alone. A literal, a
    /// binding, `else`, an `is` arm and an object pattern are not judged
    /// here.
    ///
    /// A `Nullable` whose inner type the checker does not know (`Nullable<?>`,
    /// an undecided binding) or that is `tsc`'s `any` (an `extern_ts("any")`
    /// body) is not judged, as E0274 judges neither at the top: `tsc` reads
    /// `any | null` as `any` and accepts the read, so the refusal would be one
    /// only Glyph makes.
    fn over_nullable(&self, ty: &Ty, pattern: &Pattern) -> Option<(String, ImpossibleArmKind)> {
        let inner = self
            .nullable_inner(ty)
            .or_else(|| self.nullable_inner(&self.coverage_end(ty)))?;
        if matches!(self.canonicalize_aliases(&inner), Ty::Unknown) || self.is_extern_any(&inner) {
            return None;
        }
        if let Some(head) = variant_head(pattern) {
            self.resolved.resolutions.get(pattern.span())?;
            return Some((head, ImpossibleArmKind::NullableVariant));
        }
        match pattern {
            Pattern::Array { elements, rest, .. } => Some((array_text(elements, rest), ImpossibleArmKind::NullableArray)),
            _ => None,
        }
    }

    /// The declaration E0274's `next` describes: the scrutinee's own `type`,
    /// with a `Nullable` read through. A prelude, stdlib or structural type
    /// has none.
    fn scrutinee_decl(&self, scrutinee: &Ty) -> Option<DiagnosticDecl> {
        let inner = self.nullable_inner(scrutinee).unwrap_or_else(|| scrutinee.clone());
        let (base, _) = split_type_app(&inner);
        match base {
            Ty::Imported { .. } => self.string_literal_union_ref(base),
            Ty::Named { .. } if self.local_type_decl(base).is_some() => self.string_literal_union_ref(base),
            _ => None,
        }
    }
}

/// A pattern that reads a value of the decided `unknown` by its shape, kept
/// until the match is judged so the match gets one E0265 (G732).
struct ShapeRead {
    head: String,
    /// Where the value sits, for a nested pattern: "the payload of `Some`".
    within: Option<String>,
    type_name: String,
    span: Span,
}

/// A pattern that reads a memberless type parameter's value by its shape,
/// kept until the match is judged so the match gets one E0210 (G893).
struct ParamRead {
    head: String,
    /// Where the value sits, for a nested pattern: "the payload of `Ok`".
    within: Option<String>,
    type_name: String,
    param: MemberlessParam,
    span: Span,
}

/// Whether `pattern` reads the value it meets by its shape: a variant head
/// (its emitted test reads `.tag`), an array pattern (`.length`) or an object
/// pattern (each field). A literal, an `is` test, a binding and `else` read
/// nothing off the value.
fn reads_shape(pattern: &Pattern) -> bool {
    matches!(pattern, Pattern::Array { .. } | Pattern::Object { .. }) || variant_head(pattern).is_some()
}

/// The pattern as the message names it: the head as written, `[..]` for an
/// array pattern and `{..}` for an object pattern.
fn shape_head(pattern: &Pattern) -> String {
    match pattern {
        Pattern::Object { .. } => "{..}".to_string(),
        _ => variant_head(pattern).unwrap_or_else(|| "[..]".to_string()),
    }
}

/// A pattern that reads a value by its shape, as the message names it, when
/// it is one G893 judges over a memberless type parameter: a variant head
/// (its test reads `.tag`), an array pattern (`.length`) or an object
/// pattern with a field that can fail to match (the field). An object
/// pattern that only binds tests nothing, and keeps E0305.
fn memberless_read(pattern: &Pattern) -> Option<String> {
    match pattern {
        Pattern::Array { elements, rest, .. } => Some(array_text(elements, rest)),
        Pattern::Object { fields, .. } => fields.iter().any(ObjectPatternField::is_refutable).then(|| "{..}".to_string()),
        _ => variant_head(pattern),
    }
}

/// An array pattern as the message names it: `[]` when it is empty, and
/// `[..]` otherwise.
fn array_text(elements: &[Pattern], rest: &Option<Box<Pattern>>) -> String {
    match elements.is_empty() && rest.is_none() {
        true => "[]".to_string(),
        false => "[..]".to_string(),
    }
}

/// A variant head as written (`Circle`, `Shape.Circle`), when `pattern` is
/// one: a constructor pattern, or a bare PascalCase name, which D9 reads as a
/// variant reference and never as a binding.
fn variant_head(pattern: &Pattern) -> Option<String> {
    match pattern {
        Pattern::Constructor { path, .. } => {
            Some(path.iter().map(|s| s.as_ref()).collect::<Vec<&str>>().join("."))
        }
        Pattern::Ident { name, .. } if name.starts_with(|c: char| c.is_ascii_uppercase()) => Some(name.to_string()),
        _ => None,
    }
}

/// The type a literal arm compares the scrutinee with, as the same literal
/// written as an operand of `==` is typed. `void` is not judged.
fn literal_ty(value: &LiteralPattern) -> Option<Ty> {
    Some(match value {
        LiteralPattern::String(s) => Ty::StringLiteralUnion(vec![s.clone()]),
        LiteralPattern::Number(raw) if raw.ends_with('n') => Ty::Prim(Primitive::BigInt),
        LiteralPattern::Number(raw) => Ty::Prim(number_literal_primitive(raw)),
        LiteralPattern::Bool(_) => Ty::Prim(Primitive::Bool),
        LiteralPattern::Void => return None,
    })
}

/// The arm as written, for the message.
fn literal_text(value: &LiteralPattern) -> String {
    match value {
        LiteralPattern::String(s) => format!("\"{s}\""),
        LiteralPattern::Number(raw) => raw.clone(),
        LiteralPattern::Bool(b) => b.to_string(),
        LiteralPattern::Void => "void".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use crate::assign::assign_types;
    use crate::TypeError;
    use glyph_resolver::{build_prelude, collect_module_symbols, resolve_module};

    const HEAD: &str = "module m\n\
        type Mode = \"a\" | \"b\"\n\
        type Rec = { name: string, n: number, }\n\
        type Opt = { a?: number, }\n\
        type Empty0 = {}\n\
        type Shape = Circle(number) | Empty\n\
        type Loose = extern_ts(\"any\")\n\
        type Named = Moded(Mode) | Boxed(Rec) | Deep(Shape) | Bare\n\
        type Holder = { name: string, n: number, shape: Shape, mode: Mode, opt: Option<number>, }\n";

    fn errors_of(body: &str) -> Vec<TypeError> {
        let src = format!("{HEAD}{body}\n");
        let m = glyph_parser::parse(&src).expect("parse failed");
        let syms = collect_module_symbols(&m).unwrap();
        let prelude = build_prelude();
        let (resolved, _errs) = resolve_module(&m, syms, &prelude);
        assign_types(&m, &resolved, &prelude).1
    }

    fn codes(body: &str) -> Vec<&'static str> {
        errors_of(body).iter().map(|e| e.code()).collect()
    }

    /// The literal half of the refuse matrix: one E0274 per arm `tsc`
    /// refuses (TS2678, or TS2559 for `Opt`), and no coverage error beside
    /// it.
    #[test]
    fn literal_arms_the_scrutinee_never_equals_are_refused() {
        let cases = [
            ("Array<string>", "\"a\" => 0, else => 1,"),
            ("Rec", "\"a\" => 0, else => 1,"),
            ("bool", "\"a\" => 0, else => 1,"),
            ("Shape", "\"a\" => 0, else => 1,"),
            ("Option<number>", "\"a\" => 0, else => 1,"),
            ("Nullable<Rec>", "\"a\" => 0, else => 1,"),
            ("number", "\"a\" => 0, else => 1,"),
            ("Opt", "\"a\" => 0, else => 1,"),
            ("string", "1 => 0, else => 1,"),
            ("Mode", "1 => 0, else => 1,"),
            ("bool", "1 => 0, else => 1,"),
            ("bigint", "1 => 0, else => 1,"),
            ("Nullable<string>", "1 => 0, else => 1,"),
            ("Array<Array<string>>", "1 => 0, else => 1,"),
            ("number", "true => 0, false => 1,"),
            ("Rec", "true => 0, false => 1,"),
            ("Mode", "true => 0, false => 1,"),
            ("Shape", "true => 0, else => 1,"),
            ("Array<string>", "true => 0, else => 1,"),
            ("Nullable<number>", "true => 0, else => 1,"),
            ("Result<number, string>", "true => 0, false => 1,"),
        ];
        for (ty, arms) in cases {
            let body = format!("pub fn f(x: {ty}) -> number {{ return match x {{ {arms} }} }}");
            let errs = errors_of(&body);
            let want = arms.matches("=>").count() - usize::from(arms.contains("else"));
            let got: Vec<&str> = errs.iter().map(|e| e.code()).collect();
            assert_eq!(got, vec!["E0274"; want], "{ty} with {arms}: {errs:?}");
        }
    }

    /// The accept matrix: literal arms `tsc` accepts draw nothing.
    #[test]
    fn literal_arms_the_scrutinee_may_equal_are_accepted() {
        let cases = [
            ("unknown", "\"a\" => 0, else => 1,"),
            ("Loose", "\"a\" => 0, else => 1,"),
            ("int", "1 => 0, else => 1,"),
            ("string", "\"a\" => 0, else => 1,"),
            ("Nullable<string>", "\"a\" => 0, else => 1,"),
            ("Mode", "\"a\" => 0, \"b\" => 1,"),
            ("Nullable<Mode>", "\"a\" => 0, else => 1,"),
            ("Empty0", "\"a\" => 0, else => 1,"),
            ("bool", "true => 0, false => 1,"),
        ];
        for (ty, arms) in cases {
            let body = format!("pub fn f(x: {ty}) -> number {{ return match x {{ {arms} }} }}");
            assert_eq!(codes(&body), Vec::<&str>::new(), "{ty} with {arms}");
        }
        let generic = codes("pub fn f<T>(x: T) -> number { return match x { \"a\" => 0, else => 1, } }");
        assert_eq!(generic, Vec::<&str>::new());
        let bounded_unknown = codes("pub fn f<T: unknown>(x: T) -> number { return match x { \"a\" => 0, else => 1, } }");
        assert_eq!(bounded_unknown, Vec::<&str>::new());
        let bounded_string = codes("pub fn f<T: string>(x: T) -> number { return match x { \"a\" => 0, else => 1, } }");
        assert_eq!(bounded_string, Vec::<&str>::new());
        let nullable = codes("pub fn f(x: Nullable<unknown>) -> number { return match x { \"a\" => 0, else => 1, } }");
        assert_eq!(nullable, Vec::<&str>::new());
    }

    /// The arm and `==` read one relation. A container whose kind never
    /// holds a primitive is judged whatever its element is (record 361), and
    /// named by its kind; a record with an undecided field and a `Nullable`
    /// of `unknown` stay unjudged in both.
    #[test]
    fn the_arm_and_equality_agree_on_a_container_with_an_undecided_part() {
        assert_eq!(codes("pub fn f(x: Array<unknown>) -> bool { return x == \"a\" }"), ["E0270"]);
        let errs = errors_of("pub fn f(x: Array<unknown>) -> number { return match x { \"a\" => 0, else => 1, } }");
        let got: Vec<&str> = errs.iter().map(|e| e.code()).collect();
        assert_eq!(got, ["E0274"]);
        assert_eq!(errs[0].to_string(), "the arm `\"a\"` can never match a value of type `Array`");
        assert_eq!(codes("pub fn f<T>(x: Option<T>) -> number { return match x { 1 => 0, else => 1, } }"), ["E0274"]);
        assert_eq!(codes("pub fn f<T>(x: { v: T, }) -> number { return match x { \"a\" => 0, else => 1, } }"), Vec::<&str>::new());
        assert_eq!(codes("pub fn f<T>(x: { v: T, }) -> bool { return x == \"a\" }"), Vec::<&str>::new());
        assert_eq!(codes("pub fn f(x: Nullable<unknown>) -> bool { return x == \"a\" }"), Vec::<&str>::new());
    }

    /// One mistake, one diagnostic: without an `else`, the refused arm is
    /// reported and the coverage error that used to fire is not.
    #[test]
    fn a_refused_arm_leaves_coverage_uncounted() {
        let codes = codes("pub fn f(x: number) -> number { return match x { true => 0, false => 1, } }");
        assert_eq!(codes, ["E0274", "E0274"]);
        let codes2 = crate::assign::arms::tests::codes("pub fn f(x: Rec) -> number { return match x { \"a\" => 0, } }");
        assert_eq!(codes2, ["E0274"]);
    }

    /// The variant half of the refuse matrix: a variant head, bare or with a
    /// payload, over a decided scrutinee that is not a tagged union. `Tagged`
    /// has the fields the emitted `.tag` read needs, so `tsc` accepts it; D9
    /// refuses it (class b).
    #[test]
    fn variant_heads_over_a_scrutinee_that_is_not_a_union_are_refused() {
        let cases = [
            ("Rec", "Circle(k) => k, Empty => 1,", 2),
            ("Rec", "Circle(k) => k, else => 1,", 1),
            ("Array<string>", "Circle(k) => k, else => 1,", 1),
            ("Array<string>", "Circle(k) => k, Empty => 1,", 2),
            ("Array<unknown>", "Circle(k) => k, else => 1,", 1),
            ("Mode", "Circle(k) => k, else => 1,", 1),
            ("Mode", "Circle(k) => k, Empty => 1,", 2),
            ("number", "Circle(k) => k, else => 1,", 1),
            ("string", "Empty => 0, else => 1,", 1),
            ("bool", "Circle(k) => k, else => 1,", 1),
            ("Nullable<Rec>", "Circle(k) => k, else => 1,", 1),
            ("Tagged", "Circle(k) => k, Empty => 1,", 2),
            ("Tagged", "Shape.Empty => 0, else => 1,", 1),
        ];
        for (ty, arms, want) in cases {
            let body = format!("type Tagged = {{ tag: string, value: number, }}\npub fn f(x: {ty}) -> number {{ return match x {{ {arms} }} }}");
            let errs = errors_of(&body);
            let got: Vec<&str> = errs.iter().map(|e| e.code()).collect();
            assert_eq!(got, vec!["E0274"; want], "{ty} with {arms}: {errs:?}");
        }
        let errs = errors_of("pub fn f(x: Rec) -> number { return match x { Circle(k) => k, else => 1, } }");
        assert_eq!(
            errs[0].to_string(),
            "the arm `Circle` can never match a value of type `Rec`, which is not a tagged union"
        );
    }

    /// Variant heads over a union, an undecided scrutinee or a binding draw
    /// nothing new.
    #[test]
    fn variant_heads_over_a_union_or_an_undecided_scrutinee_are_not_judged() {
        let cases = [
            ("Shape", "Circle(k) => k, Empty => 1,"),
            ("Option<number>", "Some(k) => k, None => 1,"),
            ("unknown", "x => 1,"),
            ("Rec", "r => 1,"),
        ];
        for (ty, arms) in cases {
            let body = format!("pub fn f(x: {ty}) -> number {{ return match x {{ {arms} }} }}");
            let errs = errors_of(&body);
            assert!(errs.iter().all(|e| e.code() != "E0274"), "{ty} with {arms}: {errs:?}");
        }
        let generic = codes("pub fn f<T>(x: T) -> number { return match x { Circle(k) => k, else => 1, } }");
        assert!(!generic.contains(&"E0274"), "{generic:?}");
        // A head no union in scope declares is the resolver's E0103 alone.
        let unresolved = codes("pub fn f(x: Rec) -> number { return match x { Square(k) => k, else => 1, } }");
        assert!(!unresolved.contains(&"E0274"), "{unresolved:?}");
    }

    /// G732: a variant head or an array pattern over the declared `unknown`
    /// is one E0265 per match, at the first such arm, and the coverage error
    /// it would have drawn is not reported beside it. An undecided value is
    /// not judged.
    #[test]
    fn a_shape_read_over_the_declared_unknown_is_one_e0265() {
        for (ty, arms) in [
            ("unknown", "Circle(k) => k, Empty => 1,"),
            ("unknown", "Circle(k) => k,"),
            ("unknown", "[] => 0, else => 1,"),
            ("Nullable<unknown>", "Empty => 0, else => 1,"),
            ("Option<unknown>", "Some(Circle(k)) => k, Some(Empty) => 0, None => 1,"),
            ("{ v: unknown, }", "{ v: Circle(k) } => k, else => 1,"),
            ("unknown", "{ name, n } => 0, else => 1,"),
            ("Option<unknown>", "Some({ name, n }) => 0, else => 1,"),
        ] {
            let body = format!("pub fn f(x: {ty}) -> number {{ return match x {{ {arms} }} }}");
            assert_eq!(codes(&body), ["E0265"], "{ty} with {arms}");
        }
        let errs = errors_of("pub fn f(x: unknown) -> number { return match x { Circle(k) => k, Empty => 1, } }");
        assert_eq!(errs[0].to_string(), "`x` is `unknown`, so the arm `Circle` and 1 more cannot test it");
        let generic = codes("pub fn f<T>(x: T) -> number { return match x { Circle(k) => k, else => 1, } }");
        assert!(!generic.contains(&"E0265"), "{generic:?}");
    }

    /// G892: `tsc`'s `any` may hold a `Circle`, so a variant head over it is
    /// not E0274, at the top, through a second name or a `Nullable`, or one
    /// level down. It is read as an undecided scrutinee is: the arms recover
    /// the union, so a missing variant is E0200 and the payload is typed.
    #[test]
    fn variant_heads_over_tscs_any_are_read_as_undecided() {
        let decls = "type L2 = Loose\n";
        for (ty, arms) in [
            ("Loose", "Circle(k) => k, Empty => 1,"),
            ("Loose", "Circle(k) => 0, else => 1,"),
            ("Loose", "Empty => 0, else => 1,"),
            ("Loose", "Some(k) => 0, None => 1,"),
            ("L2", "Circle(k) => k, Empty => 1,"),
            ("Nullable<Loose>", "Circle(k) => 0, else => 1,"),
            ("Option<Loose>", "Some(Circle(k)) => 0, else => 1,"),
        ] {
            let body = format!("{decls}pub fn f(x: {ty}) -> number {{ return match x {{ {arms} }} }}");
            assert_eq!(codes(&body), Vec::<&str>::new(), "{ty} with {arms}");
        }
        let missing = codes("pub fn f(x: Loose) -> number { return match x { Circle(k) => k, } }");
        assert_eq!(missing, ["E0200"]);
        let typed = codes("pub fn f(x: Loose) -> string { return match x { Circle(k) => k, Empty => \"e\", } }");
        assert_eq!(typed, ["E0204"]);
    }

    /// A bounded type parameter is judged as its bound by the arm rule and by
    /// `==` alike (record 360, F3): `"a"` over `T: number` is refused, as
    /// `tsc` refuses `case "a"` there (TS2678), and so is `t == "a"`.
    #[test]
    fn a_bounded_type_parameter_is_judged_as_its_bound() {
        assert_eq!(codes("pub fn f<T: number>(x: T) -> number { return match x { \"a\" => 0, else => 1, } }"), ["E0274"]);
        assert_eq!(codes("pub fn f<T: number>(x: T) -> bool { return x == \"a\" }"), ["E0270"]);
        assert_eq!(codes("pub fn f<T: Rec>(x: T) -> number { return match x { Circle(k) => k, else => 1, } }"), ["E0274"]);
        assert_eq!(codes("pub fn f<T: Shape>(x: T) -> number { return match x { Circle(k) => k, else => 1, } }"), Vec::<&str>::new());
        let errs = errors_of("pub fn f<T: number>(x: T) -> number { return match x { \"a\" => 0, else => 1, } }");
        assert_eq!(errs[0].to_string(), "the arm `\"a\"` can never match a value of type `T`");
    }

    /// G893: a variant head over one of the body's own type parameters whose
    /// bound declares nothing is one E0210 per match, at the top, through a
    /// `Nullable`, a second name of `unknown` and a parameter bound, and where
    /// a payload or a field is such a parameter. `tsc` refuses each emitted
    /// `.tag` read (TS2339). No coverage error is reported beside it.
    #[test]
    fn a_variant_head_over_a_memberless_parameter_is_one_e0210() {
        for (generics, ty, arms) in [
            ("<T>", "T", "Circle(k) => k, else => 1,"),
            ("<T>", "T", "Circle(k) => k, Empty => 1,"),
            ("<T>", "T", "Circle(k) => k,"),
            ("<T: unknown>", "T", "Empty => 0, else => 1,"),
            ("<T: U0>", "T", "Empty => 0, else => 1,"),
            ("<U, T: U>", "T", "Circle(k) => k, else => 1,"),
            ("<T>", "T", "Some(v) => 0, else => 1,"),
            ("<T>", "T", "Ok(v) => 0, else => 1,"),
            ("<T>", "T", "None => 0, else => 1,"),
            ("<T>", "T", "Shape.Empty => 0, else => 1,"),
            ("<T>", "Nullable<T>", "Circle(k) => k, else => 1,"),
            ("<T>", "Result<T, string>", "Ok(Empty) => 0, else => 1,"),
            ("<T>", "Option<T>", "Some(Circle(k)) => k, else => 1,"),
            ("<T>", "{ v: T, }", "{ v: Empty } => 0, else => 1,"),
        ] {
            let body = format!("type U0 = unknown\npub fn f{generics}(x: {ty}) -> number {{ return match x {{ {arms} }} }}");
            assert_eq!(codes(&body), ["E0210"], "{generics} {ty} with {arms}");
        }
        let errs = errors_of("pub fn f<T>(x: T) -> number { return match x { Circle(k) => k, Empty => 1, else => 2, } }");
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert_eq!(errs[0].to_string(), "the arm `Circle` and 1 more cannot test a value of type `T`, which has no members");
        assert!(matches!(errs[0], TypeError::PatternOnMemberlessParam { param: crate::MemberlessParam::Unbounded, .. }));
        let help = errs[0].help().expect("help");
        assert!(help.contains("`T` writes no bound"), "{help}");
        let nested = errors_of("pub fn f<T>(x: Result<T, string>) -> number { return match x { Ok(Empty) => 0, else => 1, } }");
        assert_eq!(
            nested[0].to_string(),
            "the pattern `Empty` cannot test the payload of `Ok`, a value of type `T`, which has no members"
        );
        let bound = errors_of("pub fn f<T: unknown>(x: T) -> number { return match x { Empty => 0, else => 1, } }");
        assert!(matches!(bound[0], TypeError::PatternOnMemberlessParam { param: crate::MemberlessParam::UnknownBound, .. }));
        let chain = errors_of("pub fn f<U, T: U>(x: T) -> number { return match x { Empty => 0, else => 1, } }");
        assert!(matches!(chain[0], TypeError::PatternOnMemberlessParam { param: crate::MemberlessParam::ParamBound, .. }));
    }

    /// G893's open half: an array pattern, and an object pattern that tests
    /// a field, over a memberless parameter are the same E0210, at the top
    /// and nested, one per match with the variant heads. `tsc` refuses the
    /// emitted `.length` or field read (TS2339). An object pattern that only
    /// binds keeps E0305.
    #[test]
    fn an_array_or_testing_object_pattern_over_a_memberless_parameter_is_one_e0210() {
        for (generics, ty, arms) in [
            ("<T>", "T", "[] => 0, else => 1,"),
            ("<T>", "T", "[a, ...rest] => 0, else => 1,"),
            ("<T: unknown>", "T", "[a] => 0, else => 1,"),
            ("<T>", "T", "{ name: \"a\" } => 0, else => 1,"),
            ("<T>", "T", "{ name: \"a\", n } => 0, else => 1,"),
            ("<T>", "Nullable<T>", "[] => 0, else => 1,"),
            ("<T>", "Option<T>", "Some([]) => 0, else => 1,"),
            ("<T>", "{ v: T, }", "{ v: { name: \"a\" } } => 0, else => 1,"),
            ("<T>", "T", "Empty => 0, [] => 1, else => 2,"),
        ] {
            let body = format!("pub fn f{generics}(x: {ty}) -> number {{ return match x {{ {arms} }} }}");
            assert_eq!(codes(&body), ["E0210"], "{generics} {ty} with {arms}");
        }
        let errs = errors_of("pub fn f<T>(x: T) -> number { return match x { [] => 0, { name: \"a\" } => 1, else => 2, } }");
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert_eq!(errs[0].to_string(), "the arm `[]` and 1 more cannot test a value of type `T`, which has no members");
        let object = errors_of("pub fn f<T>(x: T) -> number { return match x { { name: \"a\" } => 0, else => 1, } }");
        assert_eq!(object[0].to_string(), "the arm `{..}` cannot test a value of type `T`, which has no members");
        let binds = codes("pub fn f<T>(x: T) -> number { return match x { { name, n } => 0, else => 1, } }");
        assert!(!binds.contains(&"E0210"), "{binds:?}");
    }

    /// G893's edges: arms that read nothing off the value, a bound that
    /// declares the variants or members, a bound the checker does not read,
    /// and a head that names nothing are not this error.
    #[test]
    fn arms_over_a_memberless_parameter_that_read_nothing_are_accepted() {
        for (generics, arms) in [
            ("<T>", "1 => 0, else => 1,"),
            ("<T>", "y => 0,"),
            ("<T>", "is string => 0, else => 1,"),
            ("<T>", "else => 1,"),
            ("<T: Shape>", "Circle(k) => k, else => 1,"),
            ("<T: Ext>", "Empty => 0, else => 1,"),
        ] {
            let body = format!("type Ext = extern_ts(\"{{ tag: string }}\")\npub fn f{generics}(x: T) -> number {{ return match x {{ {arms} }} }}");
            let got = codes(&body);
            assert!(!got.contains(&"E0210"), "{generics} with {arms}: {got:?}");
        }
        // A bound that declares members but no variants stays E0274.
        assert_eq!(codes("pub fn f<T: Rec>(x: T) -> number { return match x { Empty => 0, else => 1, } }"), ["E0274"]);
        // A head no union in scope declares is the resolver's E0103 alone.
        let unresolved = codes("pub fn f<T>(x: T) -> number { return match x { Square(k) => 0, else => 1, } }");
        assert!(!unresolved.contains(&"E0210"), "{unresolved:?}");
        // A parameter some other declaration owns is not the body's own.
        let outer = codes("type Box<T> = { v: T, }\npub fn f(b: Box<number>) -> number { return match b.v { 1 => 0, else => 1, } }");
        assert!(!outer.contains(&"E0210"), "{outer:?}");
    }

    /// G305 through a `Nullable`: `"c"` over `Nullable<Mode>` is E0220 with
    /// its did-you-mean, as over `Mode`; `3` over `Mode` is E0274.
    #[test]
    fn a_literal_outside_a_nullable_set_is_e0220_and_another_kind_is_e0274() {
        let errs = errors_of("pub fn f(x: Nullable<Mode>) -> number { return match x { \"a\" => 0, \"c\" => 2, else => 1, } }");
        let got: Vec<&str> = errs.iter().map(|e| e.code()).collect();
        assert_eq!(got, ["E0220"], "{errs:?}");
        let got = codes("pub fn f(x: Mode) -> number { return match x { \"a\" => 0, \"b\" => 1, 3 => 2, } }");
        assert_eq!(got, ["E0274"]);
    }

    /// The message names the arm and the scrutinee's type as hover shows it,
    /// and `cause` is the declaration, for the `next` query.
    #[test]
    fn the_message_and_cause_name_the_scrutinee() {
        let errs = errors_of("pub fn f(x: Rec) -> number { return match x { \"a\" => 0, else => 1, } }");
        assert_eq!(errs[0].to_string(), "the arm `\"a\"` can never match a value of type `Rec`");
        assert_eq!(errs[0].cause(), Some(&crate::DiagnosticDecl::Local { name: "Rec".to_string() }));
        let errs = errors_of("pub fn f(x: Array<string>) -> number { return match x { \"a\" => 0, else => 1, } }");
        assert_eq!(errs[0].cause(), None);
    }

    /// G729's nested positions: the arm rule applied at a pattern inside the
    /// arm, against the type of the value it is matched against. Each row is
    /// one `tsc` refuses (TS2678 on the `case`, TS2367 on the field compare).
    #[test]
    fn nested_patterns_the_value_never_equals_are_refused() {
        let cases = [
            ("Shape", "Circle(\"a\") => 0, else => 1,", "the pattern `\"a\"` can never match a value of type `number`"),
            ("Option<number>", "Some(\"a\") => 0, else => 1,", "the pattern `\"a\"` can never match a value of type `number`"),
            ("Result<number, string>", "Ok(true) => 0, else => 1,", "the pattern `true` can never match a value of type `number`"),
            ("Result<number, string>", "Err(1) => 0, else => 1,", "the pattern `1` can never match a value of type `string`"),
            ("Rec", "{ name: 1, n } => n, else => 1,", "the pattern `1` can never match a value of type `string`"),
            ("Named", "Boxed({ n: \"a\", name }) => 0, else => 1,", "the pattern `\"a\"` can never match a value of type `number`"),
            ("Named", "Deep(Circle(\"a\")) => 0, else => 1,", "the pattern `\"a\"` can never match a value of type `number`"),
            ("Named", "Moded(1) => 0, else => 1,", "the pattern `1` can never match a value of type `Mode`"),
            ("Holder", "{ shape: Circle(true), n } => n, else => 1,", "the pattern `true` can never match a value of type `number`"),
            ("Holder", "{ opt: Some(\"x\"), n } => n, else => 1,", "the pattern `\"x\"` can never match a value of type `number`"),
            ("Option<Rec>", "Some(Circle(k)) => k, else => 1,", "the pattern `Circle` can never match a value of type `Rec`, which is not a tagged union"),
            ("Option<number>", "Some(\"a\") => 0, Some(n) => n, None => 1,", "the pattern `\"a\"` can never match a value of type `number`"),
        ];
        for (ty, arms, message) in cases {
            let body = format!("pub fn f(x: {ty}) -> number {{ return match x {{ {arms} }} }}");
            let errs = errors_of(&body);
            let got: Vec<&str> = errs.iter().map(|e| e.code()).collect();
            assert_eq!(got, ["E0274"], "{ty} with {arms}: {errs:?}");
            assert_eq!(errs[0].to_string(), message, "{ty} with {arms}");
        }
    }

    /// Nested patterns the value may match draw nothing, and neither does a
    /// string literal over a string-literal union, an undecided payload, a
    /// field that only binds, or a field the record does not declare (that
    /// is E0210's).
    #[test]
    fn nested_patterns_the_value_may_match_are_accepted() {
        let cases = [
            ("Shape", "Circle(1) => 0, else => 1,"),
            ("Option<number>", "Some(1) => 0, else => 1,"),
            ("Option<string>", "Some(\"a\") => 0, else => 1,"),
            ("Option<unknown>", "Some(\"a\") => 0, else => 1,"),
            ("Option<Loose>", "Some(\"a\") => 0, else => 1,"),
            ("Option<Nullable<string>>", "Some(\"a\") => 0, else => 1,"),
            ("Option<Mode>", "Some(\"a\") => 0, else => 1,"),
            ("Rec", "{ name: \"x\", n } => n, else => 1,"),
            ("Rec", "{ name: who, n } => n,"),
            ("Named", "Moded(\"a\") => 0, else => 1,"),
            ("Named", "Deep(Circle(k)) => k, else => 1,"),
            ("Holder", "{ mode: \"b\", n } => n, else => 1,"),
        ];
        for (ty, arms) in cases {
            let body = format!("pub fn f(x: {ty}) -> number {{ return match x {{ {arms} }} }}");
            assert_eq!(codes(&body), Vec::<&str>::new(), "{ty} with {arms}");
        }
        let generic = codes("pub fn f<T>(x: Option<T>) -> number { return match x { Some(\"a\") => 0, else => 1, } }");
        assert_eq!(generic, Vec::<&str>::new());
    }

    /// A string literal outside a string-literal union, one level down, is
    /// E0220 with its did-you-mean, as the same arm is at the top (G305,
    /// record 361); `tsc` refuses it as TS2678.
    #[test]
    fn a_nested_literal_outside_a_set_is_e0220() {
        for (ty, arms) in [
            ("Option<Mode>", "Some(\"c\") => 0, else => 1,"),
            ("Option<Nullable<Mode>>", "Some(\"c\") => 0, else => 1,"),
            ("Named", "Moded(\"c\") => 0, else => 1,"),
            ("Holder", "{ mode: \"c\", n } => n, else => 1,"),
        ] {
            let body = format!("pub fn f(x: {ty}) -> number {{ return match x {{ {arms} }} }}");
            let errs = errors_of(&body);
            let got: Vec<&str> = errs.iter().map(|e| e.code()).collect();
            assert_eq!(got, ["E0220"], "{ty} with {arms}: {errs:?}");
        }
    }

    /// G894: an array pattern over a scrutinee whose emitted `.length` read
    /// `tsc` refuses (TS2339) is E0274 naming the type, at the top, through a
    /// `Nullable`, a bound and a payload. One arm, one diagnostic.
    #[test]
    fn array_patterns_over_a_scrutinee_that_is_not_an_array_are_refused() {
        let cases = [
            ("Rec", "[] => 0, else => 1,", "the arm `[]` can never match a value of type `Rec`, which is not an array"),
            ("number", "[a] => a, else => 1,", "the arm `[..]` can never match a value of type `number`, which is not an array"),
            ("bool", "[] => 0, else => 1,", "the arm `[]` can never match a value of type `bool`, which is not an array"),
            ("Shape", "[] => 0, else => 1,", "the arm `[]` can never match a value of type `Shape`, which is not an array"),
            ("Option<number>", "[...xs] => 0, else => 1,", "the arm `[..]` can never match a value of type `Option<number>`, which is not an array"),
            ("Empty0", "[] => 0, else => 1,", "the arm `[]` can never match a value of type `Empty0`, which is not an array"),
            // A `Nullable` gets G911's message, whatever is inside it.
            ("Nullable<Rec>", "[] => 0, else => 1,", "the arm `[]` matches a value of type `Nullable<Rec>` as an array: a `Nullable` cannot be matched by an array pattern; use `??` or `nullable.to_option(x)` and match the `Option`"),
            ("Named", "Boxed([]) => 0, else => 1,", "the pattern `[]` can never match a value of type `Rec`, which is not an array"),
        ];
        for (ty, arms, want) in cases {
            let body = format!("pub fn f(x: {ty}) -> number {{ return match x {{ {arms} }} }}");
            let errs = errors_of(&body);
            let got: Vec<(&str, String)> = errs.iter().map(|e| (e.code(), e.to_string())).collect();
            assert_eq!(got, vec![("E0274", want.to_string())], "{ty} with {arms}");
        }
        let bound = codes("pub fn f<T: Rec>(x: T) -> number { return match x { [] => 0, else => 1, } }");
        assert_eq!(bound, ["E0274"]);
    }

    /// G900: a `string`, a string-literal union and a record with a
    /// `length` field are not arrays, so an array pattern over one is E0274,
    /// at the top and one level down. `tsc` accepts each (class b): the
    /// emitted test reads `.length`.
    #[test]
    fn array_patterns_over_a_string_or_a_length_record_are_refused() {
        let cases = [
            ("string", "[] => 0, else => 1,", "the arm `[]` can never match a value of type `string`, which is not an array"),
            ("Mode", "[a, ...rest] => 0, else => 1,", "the arm `[..]` can never match a value of type `Mode`, which is not an array"),
            ("{ length: number, }", "[] => 0, else => 1,", "the arm `[]` can never match a value of type `{ length: number }`, which is not an array"),
            ("Nullable<string>", "[] => 0, else => 1,", "the arm `[]` matches a value of type `Nullable<string>` as an array: a `Nullable` cannot be matched by an array pattern; use `??` or `nullable.to_option(x)` and match the `Option`"),
            ("Option<string>", "Some([]) => 0, else => 1,", "the pattern `[]` can never match a value of type `string`, which is not an array"),
        ];
        for (ty, arms, want) in cases {
            let body = format!("pub fn f(x: {ty}) -> number {{ return match x {{ {arms} }} }}");
            let errs = errors_of(&body);
            let got: Vec<(&str, String)> = errs.iter().map(|e| (e.code(), e.to_string())).collect();
            assert_eq!(got, vec![("E0274", want.to_string())], "{ty} with {arms}");
        }
        assert_eq!(codes("pub fn f<T: string>(x: T) -> number { return match x { [] => 0, else => 1, } }"), ["E0274"]);
    }

    /// An array pattern stays accepted over an array, a function, a map and
    /// every undecided scrutinee.
    #[test]
    fn array_patterns_over_an_array_or_an_undecided_scrutinee_are_not_judged() {
        let cases = ["Array<number>", "fn() -> void", "Record<string, number>", "Loose"];
        for ty in cases {
            let body = format!("pub fn f(x: {ty}) -> number {{ return match x {{ [] => 0, else => 1, }} }}");
            assert!(!codes(&body).contains(&"E0274"), "{ty}: {:?}", errors_of(&body));
        }
        let generic = codes("pub fn f<T>(x: T) -> number { return match x { [] => 0, else => 1, } }");
        assert!(!generic.contains(&"E0274"), "{generic:?}");
    }
}
