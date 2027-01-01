//! A constant `rng.int` range that holds no whole number (G966, E0280).
//!
//! ```text
//! let rng = random.seeded(1)
//! let a = rng.int(3, 3)     // E0280: no whole number in [3, 3)
//! let b = rng.int(5, 1)     // E0280: no whole number in [5, 1)
//! let c = rng.int(0, 3)     // fine: 0, 1 or 2
//! let d = rng.int(lo, 3)    // not judged: `lo` is decided at run time
//! ```
//!
//! `rng.int(lo, hi)` draws from the whole numbers in `[lo, hi)` and throws a
//! `RangeError` when there are none (G943), as an index read out of range
//! does (D77). When both bounds are written as integer literals the checker
//! knows the range, so the throw is certain and it is refused here instead,
//! as E0260 refuses a literal index past the end of a hook's pair. A bound
//! that is not a literal is not judged. A fractional literal is E0211
//! already, since the bounds are `int`s (D31), so it is left to that.

use glyph_ast::{Expr, UnaryOp};

use super::hook_pair::number_value;
use super::Assigner;
use crate::pending::expr_source;
use crate::TypeError;

impl Assigner<'_> {
    /// E0280 for `rng.int(lo, hi)` on a `random.Rng` when both bounds are
    /// whole literals and `lo` is not below `hi`.
    pub(super) fn check_empty_draw(&mut self, call: &Expr) {
        let Expr::Call { callee, args, span, .. } = call else {
            return;
        };
        let Expr::Member { object, field, .. } = callee.as_ref() else {
            return;
        };
        if field.as_ref() != "int" || args.len() != 2 {
            return;
        }
        if !matches!(self.stdlib_member(object, "int"), Some((("random", "Rng", "int", _), _))) {
            return;
        }
        let (Some((lo, lo_text)), Some((hi, hi_text))) = (whole_literal(&args[0]), whole_literal(&args[1])) else {
            return;
        };
        if lo < hi {
            return;
        }
        let recv = expr_source(object);
        let message = format!(
            "`{recv}.int({lo_text}, {hi_text})` has no whole number to draw: the range `[{lo_text}, {hi_text})` is empty"
        );
        let help = if lo == hi {
            format!("`int` draws from `lo` up to but not including `hi`; write `int({lo_text}, {})` for `{lo_text}` alone", lo + 1.0)
        } else {
            format!("`int` draws from `lo` up to but not including `hi`, so `lo` comes first: write `int({hi_text}, {lo_text})`")
        };
        self.errors.push(TypeError::EmptyDrawRange { message, help, span: *span });
    }
}

/// The value and source text of an integer literal, negated or not. A
/// fraction, a `bigint` and anything else is `None`.
fn whole_literal(e: &Expr) -> Option<(f64, String)> {
    let (value, text) = match e {
        Expr::Number { raw, .. } => (number_value(raw)?, raw.to_string()),
        Expr::Unary { op: UnaryOp::Neg, operand, .. } => match operand.as_ref() {
            Expr::Number { raw, .. } => (-number_value(raw)?, format!("-{raw}")),
            _ => return None,
        },
        _ => return None,
    };
    (value.is_finite() && value.fract() == 0.0).then_some((value, text))
}
