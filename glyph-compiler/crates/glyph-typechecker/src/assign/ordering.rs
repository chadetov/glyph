//! E0272: an ordering operator whose operands are not two numbers or two
//! strings (G823).
//!
//! ```text
//! fn f(i: Instant, s: string) -> bool { return i <= s }
//! //                                           ^ E0272: `i` is an `Instant`
//! //                                             and `s` is a `string`
//! fn g(x: Instant, y: Instant) -> bool { return x < y }   // E0272
//! fn h(n: int, m: number) -> bool { return n < m }        // accepted
//! ```
//!
//! `<`, `<=`, `>` and `>=` take two operands of one orderable kind: two
//! numbers (`number`, `int` or `bigint`, in any mix) or two strings. A
//! `bigint` against a `number` stays legal, as D38 decided: JavaScript
//! orders the pair by value and `tsc` accepts it. A string-literal union
//! is a `string`, and so is a second name or a `where` refinement of one; the
//! same holds for the numeric kinds. Any other pairing is refused when both
//! operand types are decided: a record, a tagged union, an `Option`, a
//! `Nullable`, a `bool`, an array, an inline union of primitives, and two
//! primitives of different kinds. JavaScript orders two objects by their text
//! (`"[object Object]"`), so two records of one type always compare equal,
//! and `tsc` accepts that pairing. It refuses the primitive mismatches
//! (TS2365).
//!
//! Not judged, as in E0270: an operand the checker does not type, `unknown`,
//! a type that mentions a type parameter or a pending value, an `extern_ts`
//! or `typeof` body, and `never`.
//! The emitted code does not change.

use glyph_ast::{BinOp, Expr, Span};

use super::equality::undecided;
use super::text::Scalar;
use super::Assigner;
use crate::pending::expr_source;
use crate::ty::{ty_display, Ty};
use crate::TypeError;

/// The orderable kind of an operand: what `<` compares it as.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    Number,
    BigInt,
    String,
}

impl Assigner<'_> {
    /// The kind an operand of type `ty` orders as, read through second names
    /// and `where` refinements. `None` for every type that is not one.
    fn order_kind(&self, ty: &Ty) -> Option<Order> {
        match self.scalar_of(ty)? {
            Scalar::Number => Some(Order::Number),
            Scalar::BigInt => Some(Order::BigInt),
            Scalar::String => Some(Order::String),
            Scalar::Bool => None,
        }
    }

    /// E0272 on `left < right`, `<=`, `>` or `>=`.
    pub(super) fn judge_ordering(&mut self, left: &Expr, right: &Expr, op: BinOp, span: Span) {
        let (lt, rt) = (self.tm.get(left.span()).clone(), self.tm.get(right.span()).clone());
        let (le, re) = (self.expand_transparent(&lt), self.expand_transparent(&rt));
        let unjudged = |me: &Self, t: &Ty| undecided(t) || matches!(t, Ty::Never) || me.opaque_operand(t);
        if unjudged(self, &le) || unjudged(self, &re) {
            return;
        }
        let (lk, rk) = (self.order_kind(&lt), self.order_kind(&rt));
        let numeric = |k: Option<Order>| matches!(k, Some(Order::Number | Order::BigInt));
        if (lk.is_some() && lk == rk) || (numeric(lk) && numeric(rk)) {
            return;
        }
        let symbol = match op {
            BinOp::Lt => "<",
            BinOp::LtEq => "<=",
            BinOp::Gt => ">",
            _ => ">=",
        };
        let (left_text, right_text) = (expr_source(left), expr_source(right));
        let help = self
            .order_field_help(&lt, &rt, &left_text, &right_text, symbol)
            .or_else(|| self.order_field_help_one_side(&lt, rk, &left_text, &right_text, symbol, true))
            .or_else(|| self.order_field_help_one_side(&rt, lk, &right_text, &left_text, symbol, false));
        self.errors.push(TypeError::UnorderedOperands {
            left_text,
            left_ty: ty_display(&lt),
            right_text,
            right_ty: ty_display(&rt),
            symbol,
            help,
            span,
        });
    }

    /// Whether an operand's type is one the checker does not read: an
    /// `extern_ts` or `typeof` body under any second name, or a `Nullable`
    /// of one. `tsc` may see `any` there, which orders against anything.
    fn opaque_operand(&self, ty: &Ty) -> bool {
        if let Some(("Nullable", [inner])) = self.prelude_container(ty) {
            return self.opaque_operand(&self.expand_transparent(inner));
        }
        self.has_opaque_body(ty)
    }

    /// The one field of a declared record, when the record has exactly one
    /// and that field orders as a number or a string.
    fn one_ordered_field(&self, ty: &Ty) -> Option<(String, Order)> {
        if !matches!(ty, Ty::Named { .. } | Ty::Imported { .. }) {
            return None;
        }
        let shape = self.props_record_of(ty)?;
        let [field] = shape.fields.as_slice() else { return None };
        Some((field.name.to_string(), self.order_kind(&field.ty)?))
    }

    /// Two values of one declared record whose one field orders: compare the
    /// field on both sides.
    fn order_field_help(&self, left: &Ty, right: &Ty, left_text: &str, right_text: &str, symbol: &str) -> Option<String> {
        if self.canonicalize_aliases(left) != self.canonicalize_aliases(right) || left_text.contains("...") || right_text.contains("...") {
            return None;
        }
        let (field, _) = self.one_ordered_field(left)?;
        Some(format!(
            "To order by the `{field}` field, write `{left_text}.{field} {symbol} {right_text}.{field}`."
        ))
    }

    /// A declared record whose one field orders as the other operand does:
    /// compare the field. `record_left` says which side the record is on.
    fn order_field_help_one_side(
        &self,
        record: &Ty,
        other: Option<Order>,
        record_text: &str,
        other_text: &str,
        symbol: &str,
        record_left: bool,
    ) -> Option<String> {
        if record_text.contains("...") || other_text.contains("...") {
            return None;
        }
        let (field, kind) = self.one_ordered_field(record)?;
        if Some(kind) != other {
            return None;
        }
        let read = format!("{record_text}.{field}");
        let compared = match record_left {
            true => format!("{read} {symbol} {other_text}"),
            false => format!("{other_text} {symbol} {read}"),
        };
        Some(format!("To order by the `{field}` field, write `{compared}`."))
    }
}

#[cfg(test)]
mod tests {
    use crate::assign::assign_types;
    use crate::TypeError;
    use glyph_resolver::{build_prelude, collect_module_symbols, resolve_module};

    const HEAD: &str = "module main\n\n\
        pub type Instant = { ms: int, }\n\
        pub type Pair = { a: int, b: int, }\n\
        pub type Mode = \"read\" | \"write\"\n\
        pub type Moment = Instant\n\
        pub type Status = | Open | Closed\n\
        pub type Email = string where value.length > 3\n\
        pub type Count = int\n\n";

    fn e0272_in(body: &str) -> Vec<TypeError> {
        let src = format!("{HEAD}{body}");
        let m = glyph_parser::parse(&src).expect("parse failed");
        let syms = collect_module_symbols(&m).unwrap();
        let prelude = build_prelude();
        let (resolved, _errs) = resolve_module(&m, syms, &prelude);
        assign_types(&m, &resolved, &prelude)
            .1
            .into_iter()
            .filter(|e| e.code() == "E0272")
            .collect()
    }

    /// The E0272s of `fn f(<params>) -> bool { return <cmp> }` under `HEAD`.
    fn e0272(params: &str, cmp: &str) -> Vec<TypeError> {
        e0272_in(&format!("pub fn f({params}) -> bool {{\n  return {cmp}\n}}\n"))
    }

    /// Record 307's probes, with the verdict each gets.
    #[test]
    fn each_probe_row_gets_its_verdict() {
        let rows: &[(&str, &str, bool)] = &[
            ("i: Instant, s: string", "i <= s", true),
            ("x: int, s: string", "x < s", true),
            ("x: Instant, y: Instant", "x < y", true),
            ("n: int", "n < 5", false),
            ("s: string", "s < \"m\"", false),
            ("m: Mode, s: string", "m < s", false),
            ("m: Mode", "m >= \"zzz\"", false),
            ("x: int, y: number", "x > y", false),
            ("a: bigint, b: bigint", "a >= b", false),
            ("e: Email, s: string", "e < s", false),
            ("c: Count, n: number", "c <= n", false),
        ];
        for (params, cmp, refused) in rows {
            let errs = e0272(params, cmp);
            assert_eq!(!errs.is_empty(), *refused, "`{cmp}`: {errs:?}");
        }
    }

    #[test]
    fn the_message_names_both_operands_and_the_kinds() {
        let errs = e0272("i: Instant, s: string", "i <= s");
        assert_eq!(
            errs[0].to_string(),
            "`i` is an `Instant` and `s` is a `string`; `<=` orders two numbers or two strings"
        );
        assert_eq!(
            errs[0].help().as_deref(),
            Some("Order two values of one kind. Read the field that orders them, or convert one side.")
        );
        let errs = e0272("x: Instant, y: Instant", "x < y");
        assert_eq!(
            errs[0].help().as_deref(),
            Some("Order two values of one kind. To order by the `ms` field, write `x.ms < y.ms`.")
        );
        let errs = e0272("x: int, i: Instant", "x > i");
        assert_eq!(
            errs[0].help().as_deref(),
            Some("Order two values of one kind. To order by the `ms` field, write `x > i.ms`.")
        );
        // A record with two fields has no field to name.
        let errs = e0272("p: Pair, q: Pair", "p < q");
        assert_eq!(
            errs[0].help().as_deref(),
            Some("Order two values of one kind. Read the field that orders them, or convert one side.")
        );
    }

    /// Record 307's adversarial list, the single-module rows.
    #[test]
    fn the_adversarial_rows_hold() {
        // 1: `bigint` against `number` stays legal (D38), and a `bigint`
        // against a `string` is two kinds.
        assert!(e0272("a: bigint, n: number", "a < n").is_empty());
        assert_eq!(e0272("a: bigint, s: string", "a < s").len(), 1);
        // 2: `Option<int>` against `int`.
        assert_eq!(e0272("o: Option<int>, n: int", "o < n").len(), 1);
        // 3: inside a `match` head.
        let errs = e0272_in(
            "pub fn f(i: Instant, s: string) -> int {\n  return match i > s {\n    true => 1,\n    false => 0,\n  }\n}\n",
        );
        assert_eq!(errs.len(), 1, "{errs:?}");
        // 7: a literal union against a literal outside it orders as a string.
        assert!(e0272("m: Mode", "m < \"zzz\"").is_empty());
        // A second name of a record is the record.
        assert_eq!(e0272("a: Moment, b: Instant", "a < b").len(), 1);
        // Two values of one union, a `bool`, a `Nullable`, an array and an
        // inline union of primitives.
        for (params, cmp) in [
            ("a: Status, b: Status", "a < b"),
            ("a: bool, b: bool", "a < b"),
            ("a: Nullable<int>, b: int", "a < b"),
            ("a: Array<int>, b: Array<int>", "a < b"),
            ("a: string | number, b: number", "a < b"),
        ] {
            assert_eq!(e0272(params, cmp).len(), 1, "`{cmp}` with {params}");
        }
    }

    /// No E0272 names a type parameter, `unknown` or an undecided value
    /// (record 307, as in E0270).
    #[test]
    fn no_refusal_names_a_parameter_or_unknown() {
        let body = "pub fn f<T, K: Instant>(t: T, k: K, u: unknown, xs: Array<T>, o: Option<T>, s: string, n: number) -> bool {\n  \
                    return t < s && k < n && u < s && xs < s && o < n && s > t\n}\n";
        assert!(e0272_in(body).is_empty(), "{:?}", e0272_in(body));
        // A body the checker does not read, plain or under `Nullable`.
        let opaque = "pub type Loose = extern_ts(\"any\")\n\
                      pub fn g(x: Loose, y: Nullable<Loose>, i: Instant) -> bool {\n  return x < 1 && y > \"a\" && i < x\n}\n";
        assert!(e0272_in(opaque).is_empty(), "{:?}", e0272_in(opaque));
    }
}
