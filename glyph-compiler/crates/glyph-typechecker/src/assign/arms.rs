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
//! A scrutinee that is one of the body's own bounded type parameters is
//! judged as its bound, for both rules, as `tsc` judges `case "a"` over a
//! `T extends number` (TS2678); `==` reads it the same way (record 360).
//!
//! Not judged: a scrutinee the checker does not type, `unknown`, a type
//! parameter with no bound and a pending value, exactly what E0270 leaves
//! alone. A `match`
//! with a refused arm gets no coverage error, so the one mistake is reported
//! once (record 148).

use glyph_ast::{LiteralPattern, MatchArm, Pattern};

use super::{nearest_name, number_literal_primitive, split_type_app, Assigner, ImportedTypeVisibility};
use crate::ty::{ty_display, Primitive, Ty};
use crate::{DiagnosticDecl, TypeError};

impl Assigner<'_> {
    /// E0274 and the `Nullable` half of G305 over `arms`, against the
    /// scrutinee's own type (`decided`, before any union is recovered from
    /// the arms). True when an arm was refused with E0274, which the caller
    /// reads to leave coverage uncounted.
    pub(super) fn judge_impossible_arms(&mut self, decided: &Ty, arms: &[MatchArm]) -> bool {
        let scrutinee = self.coverage_end(decided);
        let shown = self.judged_display(decided, crate::display_ty(decided));
        let mut refused = false;
        let not_a_union = self.not_a_union(&scrutinee);
        for arm in arms {
            if let Some(head) = variant_head(&arm.pattern) {
                // A head that names nothing is the resolver's E0103 already:
                // one mistake, one diagnostic.
                let resolved = self.resolved.resolutions.get(arm.pattern.span()).is_some();
                if not_a_union && resolved {
                    refused = true;
                    self.errors.push(TypeError::ImpossibleArm {
                        arm: head,
                        scrutinee: shown.clone(),
                        variant: true,
                        cause: self.scrutinee_decl(&scrutinee),
                        span: arm.pattern.span(),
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
                    variant: false,
                    cause: self.scrutinee_decl(&scrutinee),
                    span: *span,
                });
            }
        }
        refused
    }

    /// Whether a variant head can never match `scrutinee`: its type is
    /// decided at the top, read through a `Nullable` (D45), and is not a
    /// tagged union. Only the top decides, since no array, record or
    /// primitive is a union whatever its parts are. A type from a module this
    /// compile cannot read is not judged.
    fn not_a_union(&self, scrutinee: &Ty) -> bool {
        let scrutinee = &self.read_through_bound(scrutinee);
        let inner = self.nullable_inner(scrutinee).unwrap_or_else(|| scrutinee.clone());
        if !matches!(self.imported_type_visibility(&inner), ImportedTypeVisibility::Visible) {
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
        type Loose = extern_ts(\"any\")\n";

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
            ("Nullable<Shape>", "Circle(k) => k, Empty => 1, else => 2,"),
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
}
