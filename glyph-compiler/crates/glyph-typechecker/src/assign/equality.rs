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
//! type, and so does a declared literal-union type. Every other literal type
//! is widened first: a `match` or a record of literals, a call whose result
//! took a written literal, and a name for an unannotated `const` (G433, the
//! open half of G438).
//!
//! Not judged: an operand the checker does not type, `unknown`, any type that
//! mentions a type parameter (bound or rigid, D58) or a pending value, and a
//! `Nullable<T>` against `T`. The emitted code does not change.

use glyph_ast::{BinOp, Expr, Span};

use super::Assigner;
use crate::pending::expr_source;
use crate::ty::{ty_display, Ty};
use crate::TypeError;

/// Whether `ty` holds a part the checker cannot judge a comparison by.
fn undecided(ty: &Ty) -> bool {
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
    fn compared_ty(&self, e: &Expr) -> Ty {
        let ty = self.tm.get(e.span()).clone();
        if matches!(e, Expr::String { .. }) {
            return ty;
        }
        let ty = self.widen_fresh_literals(e, ty);
        let ty = self.widen_written_literal_call(e, ty);
        self.widen_unannotated_const(e, ty)
    }

    /// E0270 on `left == right` or `left != right`.
    pub(super) fn judge_equality(&mut self, left: &Expr, right: &Expr, op: BinOp, span: Span) {
        let (lt, rt) = (self.compared_ty(left), self.compared_ty(right));
        let (le, re) = (self.expand_transparent(&lt), self.expand_transparent(&rt));
        if undecided(&le) || undecided(&re) {
            return;
        }
        if self.nullable_of(&le, &re) || self.nullable_of(&re, &le) {
            return;
        }
        if !(self.assign_incompatible(&lt, &rt) && self.assign_incompatible(&rt, &lt)) {
            return;
        }
        let (left_text, right_text) = (expr_source(left), expr_source(right));
        // Two declarations that print alike (`ids.UserId` against
        // `other.UserId`) are named with their modules.
        let (mut left_ty, mut right_ty) = (ty_display(&lt), ty_display(&rt));
        if left_ty == right_ty {
            let qualified = |t: &Ty, shown: String| match t {
                Ty::Imported { module, name } => format!("{}::{name}", module.as_str()),
                _ => shown,
            };
            left_ty = qualified(&lt, left_ty);
            right_ty = qualified(&rt, right_ty);
        }
        let symbol = if op == BinOp::NotEq { "!=" } else { "==" };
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
            help,
            span,
        });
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
            ("opt_some_bad", "o: Option<int>", "o == Some(\"x\")", false),
            ("rec", "a: UserId", "a == ({ value: \"u1\", })", false),
            ("nul", "n: Nullable<int>, x: int", "n == x", false),
            ("unk", "u: unknown, s: string", "u == s", false),
            ("p2 const", "", "MODE == \"write\"", false),
            ("p2 const int", "", "N == 6", false),
            ("find_by_id", "u: User, id: string", "u.id == id", true),
        ];
        for (name, params, cmp, refused) in rows {
            let errs = e0270(params, cmp);
            assert_eq!(!errs.is_empty(), *refused, "{name}: `{cmp}`: {errs:?}");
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
        let errs = e0270("a: UserId, b: AccountId", "a != b");
        assert_eq!(
            errs[0].to_string(),
            "`a` is a `UserId` and `b` is an `AccountId`; no value is both, so `a != b` is always true"
        );
        assert_eq!(errs[0].help().as_deref(), Some("Compare values of one type."));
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
        // 4: `Some(s)` is untyped (G344), so not judged: a known limit.
        assert!(e0270("o: Option<UserId>, s: string", "o == Some(s)").is_empty());
        // 5: a structural record missing the field.
        let errs = e0270("a: UserId", "a == ({ other: \"u1\", })");
        assert_eq!(errs.len(), 1);
        assert!(errs[0].to_string().starts_with("the left side is a `UserId` and the right side is a `record`"), "{errs:?}");
        // 6: a second name is the declaration.
        assert!(e0270("a: Uid, b: UserId", "a == b").is_empty());
        // 8: a bound type parameter is not judged.
        assert!(e0270_in("pub fn f<T: Named>(t: T, s: string) -> bool {\n  return t == s\n}\n").is_empty());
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

    /// No E0270 names a type parameter or `unknown` (record 297 §3.2).
    #[test]
    fn no_refusal_names_a_parameter_or_unknown() {
        let body = "pub fn f<T, K: Named>(t: T, k: K, u: unknown, xs: Array<T>, ys: Array<unknown>, s: string, \
                    o: Option<T>, n: Nullable<unknown>) -> bool {\n  \
                    return t == s && k == s && u == s && xs == ys && ys == s && o == s && n == s && xs == s\n}\n";
        assert!(e0270_in(body).is_empty(), "{:?}", e0270_in(body));
    }
}
