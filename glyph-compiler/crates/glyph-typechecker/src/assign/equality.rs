//! E0270: an `==` or `!=` whose operands can never be equal (G820, G438).
//!
//! ```text
//! fn find(u: User, id: string) -> bool { return u.id == id }
//! //                                            ^ E0270: `u.id` is a `UserId`
//! //                                              and `id` is a `string`; no
//! //                                              value is both
//! fn f(m: Mode) -> bool { return m == "zzz" }   // E0270: `Mode` never holds "zzz"
//! fn g(m: Mode, s: string) -> bool { return m == s }   // accepted: they overlap
//! ```
//!
//! The comparison is refused when both operand types are decided and neither
//! is assignable to the other by the relation (`assign_incompatible` in both
//! directions). That is the pairing `glyph query assignable` answers
//! `WILL_FAIL` both ways, so the two surfaces agree by construction. It is
//! TypeScript's "no overlap" (TS2367), extended to the comparisons D42 writes
//! through `__glyph_eq`, which `tsc` never sees.
//!
//! Operand types. A string literal written as the operand keeps its literal
//! type, and so do a declared literal-union type and a name for an
//! unannotated `const` holding one string literal (G438). Every other literal
//! type is widened first: a `match` or a record of literals, a call whose
//! result took a written literal, and a name for an unannotated numeric
//! `const` (G433).
//!
//! An operand whose type is one of the enclosing body's own type parameters
//! with a bound is compared as that bound (`T: Named` as `Named`), as `tsc`
//! compares it, and as a literal `match` arm over it is judged (E0274, G729).
//!
//! Not judged: an operand the checker does not type, `unknown`, a type
//! parameter with no bound or an `unknown` one, any other type that mentions
//! a type parameter (D58) or a pending value, and a `Nullable<T>` against
//! `T`. The emitted code does not change.

use glyph_ast::{BinOp, Expr, Span};

use super::Assigner;
use crate::pending::expr_source;
use crate::ty::{ty_display, Ty};
use crate::TypeError;

/// A primitive or a string literal type: a value no container holds.
fn primitive_like(ty: &Ty) -> bool {
    matches!(ty, Ty::Prim(_) | Ty::StringLiteralUnion(_) | Ty::LiteralJoin(_))
}

/// Whether `ty` holds a part the checker cannot judge a comparison by.
pub(super) fn undecided(ty: &Ty) -> bool {
    match ty {
        Ty::Unknown | Ty::UnknownTop | Ty::Param { .. } | Ty::Pending(_) => true,
        Ty::App { base, args } => undecided(base) || args.iter().any(undecided),
        Ty::Record { fields } => fields.iter().any(|f| undecided(&f.ty)),
        Ty::Fn { params, return_ty, .. } => params.iter().any(|p| undecided(&p.ty)) || undecided(return_ty),
        Ty::Union { variants } => variants.iter().any(|v| v.payload.as_ref().is_some_and(undecided)),
        Ty::LiteralJoin(members) => members.iter().any(undecided),
        _ => false,
    }
}

impl Assigner<'_> {
    /// The type an operand of `==` is compared as (see the module docs).
    pub(super) fn compared_ty(&self, e: &Expr) -> Ty {
        let ty = self.tm.get(e.span()).clone();
        if matches!(e, Expr::String { .. }) {
            return ty;
        }
        // A literal operand the other operand gave a context (G887) widens
        // only what that context does not admit.
        let ty = match self.comparison_contexts.get(&e.span()) {
            Some(context) => self.widen_fresh_strings_inside(e, &ty, Some(context)),
            None => self.widen_fresh_literals(e, ty),
        };
        let ty = self.widen_written_literal_call(e, ty);
        // An unannotated `const` holding one string literal keeps its literal
        // type here (G438), as `tsc` types the `const` the emitter writes:
        // `MODE == "zzz"` with `const MODE = "read"` is refused. A `const`
        // holding a `match` of literals still widens, as `tsc` widens the
        // function the emitter writes for it, and so does a numeric or
        // boolean `const`, since Glyph has no literal types for them.
        if matches!(self.canonicalize_aliases(&ty), Ty::StringLiteralUnion(v) if v.len() == 1)
            && self.const_annotated(e) == Some(false)
        {
            return ty;
        }
        self.widen_unannotated_const(e, ty)
    }

    /// Whether no value of `a` is ever equal to a value of `b`: both are
    /// decided, neither is a `Nullable` of the other, and neither is
    /// assignable to the other. The one relation E0270 refuses `==` by and
    /// E0274 refuses a literal `match` arm by (G729), so the two never
    /// disagree on a pair.
    ///
    /// A side that is one of the body's own bounded type parameters is read
    /// as its bound first (record 360, F3); an unbounded one stays a
    /// parameter, which is not judged.
    ///
    /// A part the checker cannot decide leaves the pair unjudged, with one
    /// exception (record 361): a primitive or literal against an `Array`, an
    /// `Option`, a `Result` or a tagged union is refused whatever is
    /// undecided inside the container, since the container's kind alone
    /// never holds a primitive. A structural record is not such a kind: a
    /// string fits `{ length: number }`.
    pub(super) fn never_equal(&self, a: &Ty, b: &Ty) -> bool {
        let (a, b) = (&self.read_through_bound(a), &self.read_through_bound(b));
        let (ae, be) = (self.expand_transparent(a), self.expand_transparent(b));
        if undecided(&ae) || undecided(&be) {
            let kind_decides = |prim: &Ty, other: &Ty| {
                primitive_like(prim) && !undecided(prim) && self.container_kind(other).is_some()
            };
            return kind_decides(&ae, &be) || kind_decides(&be, &ae);
        }
        if self.nullable_of(&ae, &be) || self.nullable_of(&be, &ae) {
            return false;
        }
        self.assign_incompatible(a, b) && self.assign_incompatible(b, a)
    }

    /// The name of the container kind `ty` is, when that kind alone never
    /// holds a primitive: `Array`, `Option`, `Result`, or a tagged union's
    /// own name. `None` for anything else, a structural record and a
    /// `Nullable` included.
    pub(super) fn container_kind(&self, ty: &Ty) -> Option<String> {
        let ty = self.expand_transparent(ty);
        if let Some((name @ ("Array" | "Option" | "Result"), _)) = self.prelude_container(&ty) {
            return Some(name.to_string());
        }
        if let Some((name, _)) = self.prelude_union(&ty) {
            return Some(name.to_string());
        }
        if matches!(ty, Ty::Union { .. }) {
            return Some(crate::display_ty(&ty));
        }
        if self.required_variants(&ty).is_some() {
            let (base, _) = super::split_type_app(&ty);
            return Some(crate::display_ty(base));
        }
        None
    }

    /// How a diagnostic names an operand or a scrutinee of type `ty`: by
    /// its container kind when a part of it is undecided, so a message never
    /// prints `unknown` or `?` as if it were known.
    pub(super) fn judged_display(&self, ty: &Ty, shown: String) -> String {
        if undecided(&self.expand_transparent(ty)) {
            if let Some(kind) = self.container_kind(ty) {
                return kind;
            }
        }
        shown
    }

    /// E0270 on `left == right` or `left != right`.
    pub(super) fn judge_equality(&mut self, left: &Expr, right: &Expr, op: BinOp, span: Span) {
        let (lt, rt) = (self.compared_ty(left), self.compared_ty(right));
        if !self.never_equal(&lt, &rt) {
            return;
        }
        let (left_text, right_text) = (expr_source(left), expr_source(right));
        // Two declarations that print alike (`ids.UserId` against
        // `other.UserId`) are named with their modules.
        // A bounded type parameter, compared as its bound, is named by its
        // own name, as `tsc` names it.
        let shown = |t: &Ty| match t {
            Ty::Param { .. } => crate::display_ty(t),
            _ => ty_display(t),
        };
        let (mut left_ty, mut right_ty) =
            (self.judged_display(&lt, shown(&lt)), self.judged_display(&rt, shown(&rt)));
        if left_ty == right_ty {
            let qualified = |t: &Ty, shown: String| match t {
                Ty::Imported { module, name } => format!("{}::{name}", module.as_str()),
                _ => shown,
            };
            left_ty = qualified(&lt, left_ty);
            right_ty = qualified(&rt, right_ty);
        }
        let symbol = if op == BinOp::NotEq { "!=" } else { "==" };
        // G826: two declarations refused only by their identity (D49) could
        // hold the same data, and `==` would compare it at run time, so the
        // message says why it is refused rather than "always false".
        if self.shapes_overlap(&lt, &rt) {
            let help = self.same_shape_help(&lt, &rt, &left_text, &right_text, symbol);
            self.errors.push(TypeError::NoOverlapComparison {
                left_text,
                left_ty,
                right_text,
                right_ty,
                not_eq: op == BinOp::NotEq,
                same_shape: true,
                help: Some(help),
                span,
            });
            return;
        }
        let help = self
            .literal_outside_help(right, &lt)
            .or_else(|| self.literal_outside_help(left, &rt))
            .or_else(|| self.field_help(&lt, &rt, &left_text, &right_text, symbol, true))
            .or_else(|| self.field_help(&rt, &lt, &right_text, &left_text, symbol, false));
        self.errors.push(TypeError::NoOverlapComparison {
            left_text,
            left_ty,
            right_text,
            right_ty,
            not_eq: op == BinOp::NotEq,
            same_shape: false,
            help,
            span,
        });
    }

    /// The body of a declared record or tagged union, local or imported, read
    /// through any second names. `None` for anything else, a generic
    /// application included.
    fn declared_shape(&self, ty: &Ty) -> Option<Ty> {
        if !matches!(ty, Ty::Named { .. } | Ty::Imported { .. }) {
            return None;
        }
        match self.resolve_alias_chain(ty) {
            imported @ Ty::Imported { .. } => self.imported_union_or_record(&imported).map(|d| d.body),
            named => {
                let td = self.local_type_decl(&named)?;
                if !td.generics.is_empty() {
                    return None;
                }
                self.declared_union_or_record_body(&named).map(|te| self.lowerer.lower(te))
            }
        }
    }

    /// G826. Both operands are declared records, or both declared unions,
    /// and their bodies compared as shapes could hold equal data: only
    /// declaration identity (D49) keeps them apart. Two records overlap when
    /// the relation does not refuse their field sets in at least one
    /// direction. Two unions overlap when a variant of one has the same name
    /// as a variant of the other and their payloads overlap the same way
    /// (both absent, or not refused in one direction), since a union's value
    /// is its tag and payload at run time. A record against a union never
    /// does.
    fn shapes_overlap(&self, left: &Ty, right: &Ty) -> bool {
        let (Some(l), Some(r)) = (self.declared_shape(left), self.declared_shape(right)) else {
            return false;
        };
        if undecided(&l) || undecided(&r) {
            return false;
        }
        let overlap = |a: &Ty, b: &Ty| !self.assign_incompatible(a, b) || !self.assign_incompatible(b, a);
        match (&l, &r) {
            (Ty::Record { .. }, Ty::Record { .. }) => overlap(&l, &r),
            (Ty::Union { variants: lv }, Ty::Union { variants: rv }) => lv.iter().any(|a| {
                rv.iter().any(|b| {
                    a.name == b.name
                        && match (&a.payload, &b.payload) {
                            (None, None) => true,
                            (Some(x), Some(y)) => overlap(x, y),
                            _ => false,
                        }
                })
            }),
            _ => false,
        }
    }

    /// G826's help, after "Compare values of one type: ". The field
    /// comparison is offered only when both records have exactly one field,
    /// the same by name and type.
    fn same_shape_help(&self, left: &Ty, right: &Ty, left_text: &str, right_text: &str, symbol: &str) -> String {
        let (left_name, right_name) = (ty_display(left), ty_display(right));
        let build = format!(
            "build {} `{right_name}` from the `{left_name}`'s fields",
            crate::indefinite_article(&right_name)
        );
        let one_field = |t: &Ty| match self.declared_shape(t) {
            Some(Ty::Record { fields }) if fields.len() == 1 => fields.into_iter().next(),
            _ => None,
        };
        let spelled = !left_text.contains("...") && !right_text.contains("...");
        match (one_field(left), one_field(right)) {
            (Some(a), Some(b)) if spelled && a.name == b.name && a.ty == b.ty => format!(
                "{build}, or compare the fields themselves (`{left_text}.{f} {symbol} {right_text}.{f}`).",
                f = a.name
            ),
            _ => format!("{build}, or compare the fields that should match."),
        }
    }

    /// Whether `outer` is `Nullable<inner>`: the two overlap at every value
    /// of `inner`, whatever the relation says.
    fn nullable_of(&self, outer: &Ty, inner: &Ty) -> bool {
        match self.prelude_container(outer) {
            Some(("Nullable", args)) => args
                .first()
                .is_some_and(|a| self.expand_transparent(a) == *inner),
            _ => false,
        }
    }

    /// The help sentence for a string literal written as one operand whose
    /// value is outside the declared literal union the other operand is.
    fn literal_outside_help(&self, literal: &Expr, other: &Ty) -> Option<String> {
        let Expr::String { .. } = literal else { return None };
        if matches!(other, Ty::StringLiteralUnion(_) | Ty::LiteralJoin(_)) {
            return None;
        }
        let values = self.string_literal_union_values(other)?;
        let shown: Vec<String> = values.iter().map(|v| format!("`\"{v}\"`")).collect();
        Some(format!(
            "`{}` is not one of `{}`'s values ({}).",
            expr_source(literal),
            ty_display(other),
            shown.join(", ")
        ))
    }

    /// The help sentence when `record` is a declared record with one field
    /// whose type fits `other`: compare the field, or make the other side
    /// the record. `record_left` says which side of the operator it is on.
    fn field_help(
        &self,
        record: &Ty,
        other: &Ty,
        record_text: &str,
        other_text: &str,
        symbol: &str,
        record_left: bool,
    ) -> Option<String> {
        if !matches!(record, Ty::Named { .. } | Ty::Imported { .. }) || record_text.contains("...") || other_text.contains("...") {
            return None;
        }
        let shape = self.props_record_of(record)?;
        let [field] = shape.fields.as_slice() else { return None };
        if self.assign_incompatible(&field.ty, other) {
            return None;
        }
        let name = ty_display(record);
        let read = format!("{record_text}.{}", field.name);
        let compared = match record_left {
            true => format!("{read} {symbol} {other_text}"),
            false => format!("{other_text} {symbol} {read}"),
        };
        Some(format!(
            "To compare the `{}` field, write `{compared}`; to compare `{name}` values, make `{other_text}` a `{name}`.",
            field.name
        ))
    }
}

#[cfg(test)]
mod tests {
    use crate::assign::assign_types;
    use crate::TypeError;
    use glyph_resolver::{build_prelude, collect_module_symbols, resolve_module};

    const HEAD: &str = "module main\n\n\
        pub type UserId = { value: string, }\n\
        pub type AccountId = { value: string, }\n\
        pub type Uid = UserId\n\
        pub type Mode = \"read\" | \"write\"\n\
        pub type Named = { name: string, }\n\
        pub type Status = | Open | Closed\n\
        pub type Phase = | Started | Done\n\
        pub type Email = string where value.length > 3\n\
        pub type User = { id: UserId, name: string, }\n\
        const MODE = \"read\"\n\
        const N = 5\n\n";

    fn errors_of(src: &str) -> Vec<TypeError> {
        let m = glyph_parser::parse(src).expect("parse failed");
        let syms = collect_module_symbols(&m).unwrap();
        let prelude = build_prelude();
        let (resolved, _errs) = resolve_module(&m, syms, &prelude);
        assign_types(&m, &resolved, &prelude).1
    }

    /// The E0270s of `fn f(<params>) -> bool { return <cmp> }` under `HEAD`.
    fn e0270(params: &str, cmp: &str) -> Vec<TypeError> {
        e0270_in(&format!("pub fn f({params}) -> bool {{\n  return {cmp}\n}}\n"))
    }

    fn e0270_in(body: &str) -> Vec<TypeError> {
        errors_of(&format!("{HEAD}{body}"))
            .into_iter()
            .filter(|e| e.code() == "E0270")
            .collect()
    }

    /// Record 297 §3.1: one row per probe, with the verdict the rule gives.
    #[test]
    fn each_probe_row_gets_its_verdict() {
        let rows: &[(&str, &str, &str, bool)] = &[
            ("ids", "a: UserId, b: string", "a == b", true),
            ("two", "a: UserId, b: AccountId", "a != b", true),
            ("prim", "x: int, y: string", "x == y", true),
            ("lit_out", "m: Mode", "m == \"delete\"", true),
            ("opt_bad", "o: Option<int>, s: string", "o == s", true),
            ("arr", "xs: Array<int>, ys: Array<string>", "xs == ys", true),
            ("res", "r: Result<int, string>, x: int", "r == x", true),
            ("lit_ok", "m: Mode, s: string", "m == s", false),
            ("lit_in", "m: Mode", "m == \"read\"", false),
            ("num", "x: int, y: number", "x == y", false),
            ("opt", "o: Option<int>", "o == None", false),
            ("opt_some", "o: Option<int>", "o == Some(3)", false),
            // `Some("x")` is an `Option<string>` since 0.1.255 (G344), and
            // no value is both it and an `Option<int>` (class (b): `==`
            // lowers to `__glyph_eq`, so `tsc` never sees it).
            ("opt_some_bad", "o: Option<int>", "o == Some(\"x\")", true),
            ("rec", "a: UserId", "a == ({ value: \"u1\", })", false),
            ("nul", "n: Nullable<int>, x: int", "n == x", false),
            ("unk", "u: unknown, s: string", "u == s", false),
            // An unannotated string `const` keeps its literal (G438).
            ("p2 const", "", "MODE == \"write\"", true),
            ("p2 const in", "", "MODE == \"read\"", false),
            ("p2 const int", "", "N == 6", false),
            ("find_by_id", "u: User, id: string", "u.id == id", true),
        ];
        for (name, params, cmp, refused) in rows {
            let errs = e0270(params, cmp);
            assert_eq!(!errs.is_empty(), *refused, "{name}: `{cmp}`: {errs:?}");
            // Every refused row but the two declarations of one shape keeps
            // "always false" or "always true" (G826).
            let same_shape = *name == "two";
            for e in &errs {
                let text = e.to_string();
                assert_eq!(text.contains("(D49)"), same_shape, "{name}: {text}");
                assert_eq!(text.contains("is always"), !same_shape, "{name}: {text}");
            }
        }
        let generic = e0270_in("pub fn f<T>(t: T, s: string) -> bool {\n  return t == s\n}\n");
        assert!(generic.is_empty(), "gen: {generic:?}");
        let widened = e0270_in("pub fn f(m: Mode) -> bool {\n  let w = \"write\"\n  let s = \"a\"\n  return m == w && s == \"b\"\n}\n");
        assert!(widened.is_empty(), "p2 lets: {widened:?}");
    }

    #[test]
    fn the_message_names_both_operands_and_the_result() {
        let errs = e0270("a: UserId, b: string", "a == b");
        assert_eq!(
            errs[0].to_string(),
            "`a` is a `UserId` and `b` is a `string`; no value is both, so `a == b` is always false"
        );
        assert_eq!(
            errs[0].help().as_deref(),
            Some(
                "Compare values of one type. To compare the `value` field, write `a.value == b`; \
                 to compare `UserId` values, make `b` a `UserId`."
            )
        );
        // Two declarations of one shape are G826's wording, below.
        let errs = e0270("a: UserId, b: AccountId", "a != b");
        assert_eq!(
            errs[0].to_string(),
            "`a` is a `UserId` and `b` is an `AccountId`, two different declared types (D49), so Glyph \
             does not compare them; at run time `!=` would compare their fields, and they can hold the same data"
        );
        let errs = e0270("m: Mode", "m == \"zzz\"");
        assert_eq!(
            errs[0].to_string(),
            "`m` is a `Mode`, which never holds `\"zzz\"`, so `m == \"zzz\"` is always false"
        );
        assert_eq!(
            errs[0].help().as_deref(),
            Some("Compare values of one type. `\"zzz\"` is not one of `Mode`'s values (`\"read\"`, `\"write\"`).")
        );
        let errs = e0270("b: string, a: UserId", "b != a");
        assert_eq!(
            errs[0].help().as_deref(),
            Some(
                "Compare values of one type. To compare the `value` field, write `b != a.value`; \
                 to compare `UserId` values, make `b` a `UserId`."
            )
        );
    }

    /// Record 297 §3.5, the single-module half.
    #[test]
    fn the_adversarial_rows_hold() {
        // 1: `!=` gives the same verdicts, "always true".
        for (params, cmp, refused) in [
            ("x: int, y: string", "x != y", true),
            ("m: Mode, s: string", "m != s", false),
            ("m: Mode", "m != \"zzz\"", true),
        ] {
            let errs = e0270(params, cmp);
            assert_eq!(!errs.is_empty(), refused, "`{cmp}`: {errs:?}");
            assert!(errs.iter().all(|e| e.to_string().ends_with("always true")), "{errs:?}");
        }
        // 4: `Some(s)` is an `Option<string>` since 0.1.255 (G344), and
        // `UserId` is a declared record, so neither side is assignable to
        // the other and E0270 is right (record 317 §5). `==` lowers to
        // `__glyph_eq`, so `tsc` never sees it: class (b).
        let errs = e0270("o: Option<UserId>, s: string", "o == Some(s)");
        assert_eq!(errs.len(), 1, "{errs:?}");
        // 5: a structural record missing the field.
        let errs = e0270("a: UserId", "a == ({ other: \"u1\", })");
        assert_eq!(errs.len(), 1);
        assert!(errs[0].to_string().starts_with("the left side is a `UserId` and the right side is a `record`"), "{errs:?}");
        // 6: a second name is the declaration.
        assert!(e0270("a: Uid, b: UserId", "a == b").is_empty());
        // 8: a bounded type parameter is compared as its bound (record 360,
        // F3), and an unbounded one is not judged.
        let bounded = e0270_in("pub fn f<T: Named>(t: T, s: string) -> bool {\n  return t == s\n}\n");
        assert_eq!(bounded.len(), 1);
        assert!(bounded[0].to_string().starts_with("`t` is a `T`"), "{}", bounded[0]);
        assert!(e0270_in("pub fn f<T>(t: T, s: string) -> bool {\n  return t == s\n}\n").is_empty());
        assert!(e0270_in("pub fn f<T: string>(t: T, s: string) -> bool {\n  return t == s\n}\n").is_empty());
        assert!(e0270_in("pub fn f<T: unknown>(t: T, s: string) -> bool {\n  return t == s\n}\n").is_empty());
        // 9: `Nullable<UserId>` against `string`.
        assert_eq!(e0270("n: Nullable<UserId>, s: string", "n == s").len(), 1);
        // 10: a refinement against its base.
        assert!(e0270("e: Email, s: string", "e == s").is_empty());
        // 11: two unions' values. A bare constructor is untyped (G344), so
        // only declared values are judged.
        assert_eq!(e0270("s: Status, p: Phase", "s == p").len(), 1);
        assert!(e0270("", "Status.Open == Phase.Started").is_empty());
        // 12: a function value.
        assert_eq!(e0270("g: fn(string) -> string, s: string", "g == s").len(), 1);
        assert!(e0270("g: fn(string) -> string, h: fn(string) -> string", "g == h").is_empty());
        // 13: `bigint` against `number`, as `tsc` (TS2367).
        assert_eq!(e0270("x: bigint, y: number", "x == y").len(), 1);
    }

    /// No E0270 is refused on a part the checker cannot decide (record 297
    /// §3.2), unless the container's kind alone decides it (record 361): a
    /// string against an `Array`, an `Option` or a `Result` with an
    /// undecided element is refused, and named by the container's kind, never
    /// as `unknown`, `?` or `T`. A record with an undecided field, a
    /// `Nullable` of `unknown`, two containers and a bare parameter are not
    /// judged.
    #[test]
    fn no_refusal_names_a_parameter_or_unknown() {
        let body = "pub fn f<T, K: unknown>(t: T, k: K, u: unknown, xs: Array<T>, ys: Array<unknown>, s: string, \
                    o: Option<T>, n: Nullable<unknown>, r: { v: T, }) -> bool {\n  \
                    return t == s && k == s && u == s && xs == ys && n == s && r == s\n}\n";
        assert!(e0270_in(body).is_empty(), "{:?}", e0270_in(body));
        let kinds = "pub fn f<T>(xs: Array<T>, ys: Array<unknown>, s: string, o: Option<T>, \
                     res: Result<unknown, string>) -> bool {\n  \
                     return ys == s && o == s && xs == s && res == 1\n}\n";
        let errs = e0270_in(kinds);
        assert_eq!(errs.len(), 4, "{errs:?}");
        for e in &errs {
            let m = e.to_string();
            assert!(!m.contains("unknown") && !m.contains('?') && !m.contains("`T`"), "{m}");
        }
        assert!(errs[0].to_string().starts_with("`ys` is an `Array`"), "{}", errs[0]);
        assert!(errs[1].to_string().starts_with("`o` is an `Option`"), "{}", errs[1]);
    }

    /// G826 (record 307a). Two declared records of one shape are refused by
    /// declaration identity (D49) alone, and `==` at run time would compare
    /// their fields, so the message says that and claims no result. With
    /// exactly one field alike in name and type, the help writes the field
    /// comparison.
    #[test]
    fn two_declarations_of_one_shape_say_why_they_are_refused() {
        let body = "pub type OrderId = { value: string, }\n\
                    pub fn same(u: UserId, o: OrderId) -> bool {\n  return u == o\n}\n";
        let errs = e0270_in(body);
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert_eq!(
            errs[0].to_string(),
            "`u` is a `UserId` and `o` is an `OrderId`, two different declared types (D49), so Glyph \
             does not compare them; at run time `==` would compare their fields, and they can hold the same data"
        );
        assert_eq!(
            errs[0].help().as_deref(),
            Some(
                "Compare values of one type: build an `OrderId` from the `UserId`'s fields, or compare \
                 the fields themselves (`u.value == o.value`)."
            )
        );
        assert!(errs[0].alternatives().is_none());
        // Shapes that overlap without one shared field get the general help.
        let errs = e0270_in(
            "pub type Pair = { value: string, extra: int, }\npub fn f(u: UserId, p: Pair) -> bool {\n  return u != p\n}\n",
        );
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert!(errs[0].to_string().contains("(D49)"), "{errs:?}");
        assert_eq!(
            errs[0].help().as_deref(),
            Some("Compare values of one type: build a `Pair` from the `UserId`'s fields, or compare the fields that should match.")
        );
    }

    /// The other wording stays wherever no value is both (record 307a): a
    /// record of another shape, a primitive, two unions with no variant in
    /// common, a record against a union.
    #[test]
    fn shapes_that_cannot_hold_equal_data_keep_always() {
        for (extra, params, cmp) in [
            ("pub type Code = { code: int, }\n", "u: UserId, c: Code", "u == c"),
            ("", "u: UserId, s: string", "u == s"),
            ("", "s: Status, p: Phase", "s == p"),
            ("", "u: UserId, s: Status", "u != s"),
        ] {
            let errs = e0270_in(&format!("{extra}pub fn f({params}) -> bool {{\n  return {cmp}\n}}\n"));
            assert_eq!(errs.len(), 1, "`{cmp}`: {errs:?}");
            let text = errs[0].to_string();
            assert!(text.contains("is always") && !text.contains("(D49)"), "`{cmp}`: {text}");
        }
    }
}
