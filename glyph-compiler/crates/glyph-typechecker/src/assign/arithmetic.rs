//! E0277: an operand of an arithmetic, bitwise or shift operator that is not
//! a number (G756).
//!
//! ```text
//! fn f(s: string, t: bool, u: unknown) -> number {
//!   let a = s - 1   // E0277: `s` is a `string`, and `-` takes numbers
//!   let c = t + t   // E0277: `t` is a `bool`
//!   let d = u + 1   // E0277: `u` is `unknown`
//!   return 0
//! }
//! ```
//!
//! `-`, `*`, `/`, `%`, `|`, `^`, `&`, `<<`, `>>` and `>>>` take two numbers:
//! a `number`, an `int` or a `bigint`, read through second names and `where`
//! refinements. `+` takes the same, or a string on either side, which makes
//! it a concatenation (D54 judges the other side then, E0237). Any other
//! operand whose type is decided is refused: a `string` (outside a `+`), a
//! string-literal union, a `bool`, a record, a tagged union, an `Option`, a
//! `Nullable`, an array, a function, `void` and `unknown`. `tsc` refuses
//! each of them (TS2362, TS2363, TS2365, TS18046, TS18047). A `bigint`
//! beside a `number` is D38's E0258, not this rule.
//!
//! Not judged: an operand the checker does not type, a type that mentions a
//! type parameter or a pending value, an inline union of primitives, an
//! `extern_ts` or `typeof` body, and `never`. The emitted code does not
//! change.

use glyph_ast::{BinOp, Expr, Span};

use super::equality::undecided;
use super::text::{is_primitive_union, Scalar};
use super::Assigner;
use crate::pending::expr_source;
use crate::ty::{ty_display, Ty};
use crate::TypeError;

/// How an operand stands under an arithmetic operator.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Operand {
    /// A `number`, an `int` or a `bigint`.
    Numeric,
    /// A `string`, or a string-literal union: `+` concatenates.
    Text,
    /// Not judged.
    Unjudged,
    /// Decided, and no number.
    Refused,
}

impl Assigner<'_> {
    fn arithmetic_operand(&self, ty: &Ty) -> Operand {
        let expanded = self.expand_transparent(ty);
        if matches!(expanded, Ty::UnknownTop) {
            return Operand::Refused;
        }
        if undecided(&expanded) || matches!(expanded, Ty::Never | Ty::LiteralJoin(_)) || self.has_opaque_body(&expanded) {
            return Operand::Unjudged;
        }
        if let Some(("Nullable", [inner])) = self.prelude_container(&expanded) {
            if self.has_opaque_body(&self.expand_transparent(inner)) {
                return Operand::Unjudged;
            }
        }
        if let Ty::Union { variants } = &expanded {
            if is_primitive_union(variants) {
                return Operand::Unjudged;
            }
        }
        match self.scalar_of(ty) {
            Some(Scalar::Number | Scalar::BigInt) => Operand::Numeric,
            Some(Scalar::String) => Operand::Text,
            Some(Scalar::Bool) | None => Operand::Refused,
        }
    }

    /// E0277 on an arithmetic, bitwise or shift operator.
    pub(super) fn judge_arithmetic(&mut self, left: &Expr, right: &Expr, op: BinOp, span: Span) {
        let symbol = match op {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
            BinOp::BitOr => "|",
            BinOp::BitXor => "^",
            BinOp::BitAnd => "&",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
            BinOp::UShr => ">>>",
            _ => return,
        };
        let (lt, rt) = (self.tm.get(left.span()).clone(), self.tm.get(right.span()).clone());
        let (l, r) = (self.arithmetic_operand(&lt), self.arithmetic_operand(&rt));
        // `+` beside a string concatenates, and beside a value `tsc` may
        // read as `any` it may too, so neither is judged here.
        if op == BinOp::Add && [l, r].iter().any(|o| matches!(o, Operand::Text | Operand::Unjudged)) {
            return;
        }
        let bad = |o: Operand| matches!(o, Operand::Refused | Operand::Text);
        let refused: Vec<(String, String)> = [(l, left, &lt), (r, right, &rt)]
            .into_iter()
            .filter(|(o, _, _)| bad(*o))
            .map(|(_, e, t)| (expr_source(e), ty_display(t)))
            .collect();
        if refused.is_empty() {
            return;
        }
        self.errors.push(TypeError::ArithmeticOperand {
            operands: refused,
            symbol,
            span,
        });
    }
}
