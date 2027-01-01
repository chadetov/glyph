//! A React hook's result read by index (G591, D82, record 223).
//!
//! `useState`, `useReducer` and `useTransition` return a tuple of two, which
//! the checker holds as the internal pair `react_model::hook_result`. A
//! destructuring `let` reads it (D48); this reads it by position:
//!
//! ```text
//! let p = useState(0)
//! let a: string = p[0]   // E0204: `p[0]` is a `number`
//! mut p[0] = "x"         // E0204, through G501's helper
//! let t = p[2]           // E0260: past the end (TS2493)
//! let u = p["01"]        // E0204 at the key (TS7015), D79's rule
//! let x = p[i]           // undecided: `tsc` types it as a union
//! ```
//!
//! A literal key that is a number, or a string that is a numeric name (D79,
//! `String(Number(s)) === s`), names a position. `0` and `1` are the
//! elements; any other position, a fraction or a negative number is E0260,
//! as `tsc` refuses it (TS2493, TS2514) and as Glyph's index throws a
//! `RangeError` there at run time (D77). A key that is not a literal (`p[i]`
//! with `i: number`) leaves the read undecided: `tsc` types it as the union
//! of the two elements, which Glyph cannot hold, and typing it `unknown`
//! would refuse reads `tsc` accepts. The key itself is judged as an
//! array's (D79), since the pair is an array receiver (`builtin_receiver_elem`).

use glyph_ast::{Expr, Span, UnaryOp};

use super::Assigner;
use crate::pending::expr_source;
use crate::react_model::hook_result_items;
use crate::ty::{ty_display, Ty};
use crate::TypeError;

/// What a literal index of a hook result names.
pub(super) enum PairSlot {
    /// The element at this position, with its type.
    Element(Ty),
    /// No element: past the end, a fraction or a negative position.
    PastEnd,
}

impl Assigner<'_> {
    /// The slot `object[index]` names when `obj_ty` is a hook result and the
    /// key is a literal position. `None` for any other receiver or key.
    pub(super) fn hook_pair_slot(&self, obj_ty: &Ty, index: &Expr) -> Option<PairSlot> {
        let items = hook_result_items(obj_ty)?;
        let position = literal_position(index)?;
        let slot = match position {
            p if p >= 0.0 && p.fract() == 0.0 && (p as usize) < items.len() => {
                PairSlot::Element(items[p as usize].clone())
            }
            _ => PairSlot::PastEnd,
        };
        Some(slot)
    }

    /// E0260 at `span` for `object[index]`, a position past the end of the
    /// hook result `obj_ty`.
    pub(super) fn report_hook_index_past_end(&mut self, object: &Expr, index: &Expr, obj_ty: &Ty, span: Span) {
        let Some(items) = hook_result_items(obj_ty) else {
            return;
        };
        let recv = expr_source(object);
        let key = match index {
            Expr::Unary { op: UnaryOp::Neg, operand, .. } => format!("-{}", expr_source(operand)),
            _ => expr_source(index),
        };
        let message = format!(
            "index `{key}` is past the end of a hook result, which has {} elements",
            items.len()
        );
        let listed: Vec<String> = items
            .iter()
            .enumerate()
            .map(|(i, t)| format!("`{recv}[{i}]` is a `{}`", ty_display(&self.named_params(t))))
            .collect();
        let names: Vec<&str> = items.iter().enumerate().map(|(i, t)| element_name(t, i)).collect();
        let help = format!(
            "{}. Name them with a destructuring `let`: `let [{}] = {recv}`",
            join_and(&listed),
            names.join(", ")
        );
        self.errors.push(TypeError::HookIndexPastEnd { message, help, span });
    }
}

/// The position a literal key names: a number literal, a negated one, or a
/// string literal that is a numeric name. `None` for any other key, and for
/// a numeric name that is not finite (`"NaN"`, `"Infinity"`).
fn literal_position(index: &Expr) -> Option<f64> {
    let value = match index {
        Expr::Number { raw, .. } => number_value(raw)?,
        Expr::Unary { op: UnaryOp::Neg, operand, .. } => match operand.as_ref() {
            Expr::Number { raw, .. } => -number_value(raw)?,
            _ => return None,
        },
        Expr::String { value, .. } if super::index_key::is_numeric_name(value) => value.parse::<f64>().ok()?,
        _ => return None,
    };
    value.is_finite().then_some(value)
}

/// The value of a number literal as written: decimal, with `_` separators,
/// or `0x`/`0o`/`0b`. A `bigint` literal (`2n`) is not a position.
pub(super) fn number_value(raw: &str) -> Option<f64> {
    let raw = raw.replace('_', "");
    let radix = |digits: &str, r: u32| u64::from_str_radix(digits, r).ok().map(|v| v as f64);
    match raw.get(..2) {
        Some("0x" | "0X") => radix(&raw[2..], 16),
        Some("0o" | "0O") => radix(&raw[2..], 8),
        Some("0b" | "0B") => radix(&raw[2..], 2),
        _ if raw.ends_with('n') => None,
        _ => raw.parse::<f64>().ok(),
    }
}

/// A name for the element at position `i` in the destructuring help, read
/// off its type: the setter a `useState` pair hands back, a dispatcher, or
/// `useTransition`'s pending flag and start function.
fn element_name(ty: &Ty, i: usize) -> &'static str {
    let shown = ty_display(ty);
    match (i, shown.as_str()) {
        (_, s) if s.starts_with("Dispatch<SetStateAction<") => "set_value",
        (_, s) if s.starts_with("Dispatch<") => "dispatch",
        (_, "TransitionStartFunction") => "start_transition",
        (0, "bool") => "pending",
        (0, _) => "value",
        _ => "second",
    }
}

fn join_and(items: &[String]) -> String {
    match items.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::number_value;

    #[test]
    fn a_number_literal_is_read_as_written() {
        assert_eq!(number_value("2"), Some(2.0));
        assert_eq!(number_value("1.5"), Some(1.5));
        assert_eq!(number_value("1_0"), Some(10.0));
        assert_eq!(number_value("0x1"), Some(1.0));
        assert_eq!(number_value("0b10"), Some(2.0));
        assert_eq!(number_value("2n"), None);
    }
}
