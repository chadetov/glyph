//! The type of `left ?? right`; E0204 at a default its left side does not
//! accept (D103, G432); and E0236 on a `??` whose left operand is a prelude
//! `Option` or `Result` (G429, decision record 157, D18).
//!
//! ```text
//! let is_x = r?.as_of ?? fallback == "x"
//! //                     ^ E0204: expected `string`, found `bool`; `??`
//! //                       binds looser than `==`
//! let z = n ?? m         // n, m: Nullable<number>; typed `Nullable<number>`
//! ```
//!
//! ```text
//! let v = array.find(xs, f) ?? 0
//! //      ^ E0236: an `Option` is never null or undefined, so `?? 0` never
//! //        applies and the value is the `Option` itself
//! let w = b.inner?.opt ?? 0
//! //      ^ E0236: a present `b.inner?.opt` hands back the `Option`
//! let x = b.o ?? None
//! //      accepted, and typed `Option<number>`
//! ```
//!
//! An `Option` and a `Result` are tagged objects at run time, so `??` never
//! replaces one. Which `??` is judged turns on the left operand's type (the
//! prelude `Option` or `Result`, through aliases) and on whether the operand
//! itself can be absent:
//!
//! * (a) It cannot (a name, a call, a literal, a `match`, a required field):
//!   refused whatever the default is, because the default never applies.
//! * (b) It can (a `?.` chain, a read whose last link is a field declared
//!   `f?:`, an index read): refused unless the default is accepted where the
//!   container is declared. When it is (`b.o ?? None`), the `??` is typed as
//!   the container, so a `match` over it is held to its arms.
//!
//! Not judged by E0236: a left operand the checker types `Unknown` or
//! `unknown`, a type parameter (it may be instantiated as a `Nullable`), a
//! `Nullable`, and anything that is not an `Option` or a `Result`.
//!
//! D103 judges the default of a left side that can be absent: a
//! `Nullable<T>`, or a read that may be absent (D102) of type `F`. The
//! default must be accepted where `T` (or `F`) is declared, and the `??` is
//! then a `T`; or be a `Nullable<T>`, and the `??` is a `Nullable<T>`; or be
//! a value that may be absent itself, which D102 holds to its places. A
//! default the checker does not type is not judged. Anything else is E0204 at
//! the default, with no repair, since which value was meant is the author's.

use glyph_ast::{Expr, Span};

use super::{ty_is_decidable, Assigner};
use crate::absent::{AbsentRepair, Default};
use crate::pending::expr_source;
use crate::ty::{ty_display, Ty};
use crate::{CoalesceSite, TaggedContainer, TypeError};

/// How a `??`'s default stands to the container its left operand is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fit {
    /// It is one: `None`, `Some(x)` with `x` the payload, a value of the
    /// container's type.
    Container,
    /// It decidably is not one, and is not some other `Option` or
    /// `Result` either: `0`, `"x"`, a record.
    Other,
    /// An `Option` or `Result` of another payload, or a constructor whose
    /// argument the container does not take (G432's question).
    Undecided,
    /// A default the checker does not type: whether it is the container
    /// is not known.
    Untyped,
}

/// The left operand of a judged `??`, as the message, help and fix need it.
pub(super) struct Left {
    container: TaggedContainer,
    /// The container resolved through aliases, as the prelude application.
    resolved: Ty,
    /// The payload type (`Option<T>`'s `T`, `Result<T, E>`'s `T`).
    payload: Ty,
    /// `Option<number>`, as the message shows it.
    pub(super) shown: String,
    /// The name the help binds the payload to.
    binding: String,
}

impl Assigner<'_> {
    /// The type of `left ?? right` (G304, D45, G429).
    ///
    /// Two lefts that may be absent have a type here, and each removes an
    /// absence: an optional chain over a `Nullable` (its `undefined`, and
    /// also the field's own null when the field is a `Nullable<T>`), and a
    /// `Nullable<T>` value itself. The expression is the field's type, or
    /// `T`, when the default is accepted there by a rule of the relation.
    ///
    /// A left that is an `Option` or a `Result` is judged by
    /// `coalesce_on_tagged` first: refused, or typed as the container. A
    /// default the left side does not accept is judged by D103
    /// (`judge_coalesce_default`). Any other left stays `Unknown`.
    pub(super) fn coalesce_ty(&mut self, node: &Expr, left: &Expr, right: &Expr, whole: Span) -> Ty {
        let handled = self.null_chains.handle(left.span());
        let mut left_ty = self.tm.get(left.span()).clone();
        if handled {
            left_ty = self.nullable_inner(&left_ty).unwrap_or(left_ty);
        }
        if left_ty.is_unknown() {
            // An element of an `Array<E>` read by index is an `E` here, as
            // it is to E0240's receiver rule; the index read itself keeps
            // the type it carries everywhere else.
            if let Expr::Index { .. } = left {
                if let Some(elem) = self.receiver_ty(left) {
                    left_ty = elem;
                }
            }
        }
        if let Some(tagged) = self.tagged_left(&left_ty) {
            return self.coalesce_on_tagged(node, left, right, whole, tagged);
        }
        let target = if handled {
            left_ty
        } else {
            match self.nullable_inner(&left_ty) {
                Some(inner) => inner,
                None => {
                    if self.never_absent(&left_ty) {
                        self.refuse_dead_coalesce(node, left, right, whole, &left_ty);
                    }
                    return Ty::Unknown;
                }
            }
        };
        let default = self.tm.get(right.span()).clone();
        // `unknown ?? d` with a default the checker has no type for is
        // undecided too (G381, record 220): `tsc` types `n ?? l` with `l:
        // any` as `any`, so settling it as `unknown` would invent the fact
        // E0265 then refuses on.
        if matches!(self.canonicalize_aliases(&target), Ty::UnknownTop)
            && (default.is_unknown() || self.has_opaque_body(&default))
        {
            return Ty::Unknown;
        }
        if !ty_is_decidable(&target) {
            return Ty::Unknown;
        }
        let refusal = self.value_refusal(right, &default, &target);
        if refusal.is_none() && self.accepting_rule(&default, &target).is_some() {
            return target;
        }
        self.judge_coalesce_default(left, right, &default, &target, refusal)
    }

    /// D103 for a default the left side's `T` does not accept: a
    /// `Nullable<T>` makes the `??` a `Nullable<T>`, a default that may be
    /// absent itself (D102) or that the checker does not type is left as it
    /// is, and anything else is E0204 at the default.
    fn judge_coalesce_default(
        &mut self,
        left: &Expr,
        right: &Expr,
        default: &Ty,
        target: &Ty,
        refusal: Option<super::Refusal>,
    ) -> Ty {
        if let Some(nullable) = crate::stdlib::nullable_ty(self.lowerer.prelude, target.clone()) {
            if self.nullable_inner(default).is_some() && self.accepting_rule(default, &nullable).is_some() {
                return nullable;
            }
        }
        // `Some(x)`, `None`, `Ok(x)` and `Err(e)` are an `Option` or a
        // `Result` whatever their argument is, so where the left side's `T`
        // is neither, one is refused even when the checker leaves it untyped.
        let refusal = refusal.or_else(|| self.container_default_refusal(right, target));
        let undecided = refusal.is_none() && (!ty_is_decidable(default) || self.has_opaque_body(default));
        if undecided || self.tm.is_maybe_absent(right.span()) || self.null_chains.root_at(right.span()).is_some() {
            return Ty::Unknown;
        }
        let Some(r) = refusal else { return Ty::Unknown };
        let site = CoalesceSite {
            left: code(&spell(left)).map(str::to_string),
            precedence: self.precedence_reading(left, right, target),
        };
        // No alternatives: which value was meant is the author's, and the
        // left side's members would read as a list to pick from.
        self.errors.push(TypeError::TypeMismatch {
            expected: ty_display(&r.expected),
            found: r.found,
            accepted: None,
            missing_fields: r.missing_fields,
            no_common_field: r.no_common_field,
            record_key: r.record_key,
            non_whole: r.non_whole,
            unknown_value: r.unknown_value,
            place: None,
            interface_reason: r.interface_reason,
            fn_cause: r.fn_cause,
            lambda_slot: None,
            coalesce: Some(Box::new(site)),
            declared_by: None,
            span: r.span,
        });
        Ty::Unknown
    }

    /// The refusal of a default written as a prelude constructor where the
    /// left side's `T` is not an `Option` or a `Result`.
    fn container_default_refusal(&self, right: &Expr, target: &Ty) -> Option<super::Refusal> {
        if self.tagged_left(target).is_some() || !ty_is_decidable(target) {
            return None;
        }
        let (name, arg) = self.prelude_ctor(right)?;
        let container = match name {
            "Some" | "None" => "Option",
            _ => "Result",
        };
        let found = match arg.map(|a| self.tm.get(a.span())).filter(|t| ty_is_decidable(t)) {
            Some(t) if container == "Option" => format!("Option<{}>", ty_display(t)),
            _ => container.to_string(),
        };
        Some(self.refusal(target, found, right.span()))
    }

    /// `(l ?? a) op b`, when the default is `a op b` with a comparison or a
    /// logical operator and `a` would fit the left side: the reading `??`'s
    /// precedence hides.
    fn precedence_reading(&self, left: &Expr, right: &Expr, target: &Ty) -> Option<String> {
        use glyph_ast::BinOp as B;
        let Expr::Binary { left: a, op, right: b, .. } = right else { return None };
        let sym = match op {
            B::Eq => "==",
            B::NotEq => "!=",
            B::Lt => "<",
            B::Gt => ">",
            B::LtEq => "<=",
            B::GtEq => ">=",
            B::LogicalAnd => "&&",
            B::LogicalOr => "||",
            _ => return None,
        };
        let a_ty = self.tm.get(a.span());
        if !ty_is_decidable(a_ty) || self.accepting_rule(a_ty, target).is_none() {
            return None;
        }
        let side = |x: &Expr| match x {
            Expr::Binary { .. } => format!("({})", spell(x)),
            _ => spell(x),
        };
        let written = format!("({} ?? {}) {sym} {}", side(left), side(a), side(b));
        code(&written).map(|w| format!("`??` binds looser than `{sym}`; write `{w}`"))
    }

    /// Whether a value of `ty` is decidably never null or undefined (D103's
    /// second clause): a primitive other than `void`, a string-literal set, a
    /// record, an array or map, a tagged union, a function. Not judged:
    /// `unknown`, a type parameter, a value the checker does not type or
    /// reads through an opaque body, `never`, `void`, and `Component` and
    /// React's `ReactNode`, which include `undefined` (record 276).
    fn never_absent(&self, ty: &Ty) -> bool {
        if self.renders_undefined(ty) || self.has_opaque_body(ty) {
            return false;
        }
        match self.canonicalize_aliases(ty) {
            Ty::Unknown | Ty::UnknownTop | Ty::Never | Ty::Pending(_) | Ty::Param { .. } => false,
            Ty::Prim(crate::ty::Primitive::Void) => false,
            Ty::Imported { module, name } => {
                super::imported_decl_chain_end(self.decl_ty_resolver, module.as_str(), name.as_ref()).is_some_and(
                    |(_, _, decl)| {
                        matches!(
                            decl.body,
                            Ty::Record { .. } | Ty::Union { .. } | Ty::StringLiteralUnion(_)
                        ) || matches!(decl.body, Ty::Prim(p) if p != crate::ty::Primitive::Void)
                    },
                )
            }
            other => ty_is_decidable(&other),
        }
    }

    /// E0268 on a `??` whose left side is never null or undefined, with the
    /// removal of ` ?? d` as its repair: the value is the left side either
    /// way, so the repair is determined.
    fn refuse_dead_coalesce(&mut self, node: &Expr, left: &Expr, right: &Expr, whole: Span, left_ty: &Ty) {
        let left_text = code(&spell(left)).map(str::to_string);
        let default = code(&spell(right)).map(str::to_string);
        let repair = match &left_text {
            Some(l) => AbsentRepair::Checked {
                edits: vec![(left.span().end, whole.end, String::new())],
                what: match &default {
                    Some(d) => format!("`{l} ?? {d}` had a default that never applies; it is now `{l}`"),
                    None => format!("the `??` after `{l}` had a default that never applies; it is now `{l}`"),
                },
                node: crate::absent::NodeShape::of(node),
            },
            None => AbsentRepair::Decline(
                "the left side has no spelling a code span can hold; remove the `??` and its default by hand".to_string(),
            ),
        };
        self.errors.push(TypeError::DeadCoalesce {
            left: ty_display(&self.named_params(left_ty)),
            left_text,
            default,
            repair,
            span: whole,
        });
    }

    /// The prelude `Option` or `Result` `ty` resolves to, through aliases.
    pub(super) fn tagged_left(&self, ty: &Ty) -> Option<Left> {
        let prelude = self.lowerer.prelude;
        let (container, resolved, args) = match self.container_through_aliases(ty, 0)? {
            ("Option", args) if args.len() == 1 => (
                TaggedContainer::Option,
                crate::stdlib::option_ty(prelude, args[0].clone())?,
                args,
            ),
            ("Result", args) if args.len() == 2 => (
                TaggedContainer::Result,
                crate::stdlib::result_ty(prelude, args[0].clone(), args[1].clone())?,
                args,
            ),
            _ => return None,
        };
        let name = match container {
            TaggedContainer::Option => "Option",
            TaggedContainer::Result => "Result",
        };
        // A type parameter of the body is shown by the name the program
        // gave it (`Option<T>`), never as the shared display's `?`.
        let shown_args: Vec<String> = args.iter().map(|a| ty_display(&self.named_params(a))).collect();
        let payload_shown = shown_args.first().cloned().unwrap_or_default();
        let binding = payload_shown
            .chars()
            .next()
            .filter(|c| c.is_ascii_alphabetic())
            .map(|c| c.to_ascii_lowercase().to_string())
            .unwrap_or_else(|| "v".to_string());
        Some(Left {
            container,
            resolved,
            payload: args[0].clone(),
            shown: format!("{name}<{}>", shown_args.join(", ")),
            binding,
        })
    }

    /// Whether `e` can be absent at run time although its type is not a
    /// `Nullable`: a `?.` chain, or a read whose last link is a field
    /// declared `f?:`. An index read is not: Glyph's emitted index throws a
    /// `RangeError` out of range and never gives `undefined` (record 159),
    /// so `xs[i] ?? None` is refused like a name, unless a `?.` link in its
    /// chain can make it `undefined`.
    fn may_be_absent(&self, e: &Expr) -> bool {
        match e {
            Expr::Member { optional: true, .. } => true,
            Expr::Index { object, .. } => has_optional_link(object),
            Expr::Member { object, field, .. } => {
                has_optional_link(object)
                    || self
                        .receiver_ty(object)
                        .and_then(|t| self.record_fields_of(&t))
                        .is_some_and(|fields| {
                            fields.iter().any(|f| f.name.as_ref() == field.as_ref() && f.optional)
                        })
            }
            Expr::Call { callee, .. } => has_optional_link(callee),
            _ => false,
        }
    }

    /// E0236 on a `??` whose left operand is an `Option` or a `Result`, or
    /// the container's type when the left can be absent and the default is
    /// accepted where the container is declared.
    fn coalesce_on_tagged(&mut self, node: &Expr, left: &Expr, right: &Expr, whole: Span, mut t: Left) -> Ty {
        let absent = self.may_be_absent(left);
        let default = self.tm.get(right.span()).clone();
        let fit = self.default_fit(right, &default, &t);
        if absent {
            match fit {
                Fit::Container => return t.resolved,
                // Whether the default is the container is not known here.
                Fit::Undecided | Fit::Untyped => return Ty::Unknown,
                Fit::Other => {}
            }
        }
        let d = Default {
            whole,
            value: right.span(),
            text: spell(right),
        };
        let l = spell(left);
        // The payload's name must not shadow one the `match` reads.
        let words = |text: &str, w: &str| text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).any(|x| x == w);
        if words(&l, &t.binding) || words(&d.text, &t.binding) {
            t.binding = "v".to_string();
        }
        let (message, help) = self.coalesce_text(&t, absent, fit, left, right, &l, &d.text);
        let repair = self.coalesce_repair(&t, absent, fit, node, left, &default, &d, &l);
        self.errors.push(TypeError::CoalesceOnTagged { message, help, repair, span: whole });
        Ty::Unknown
    }

    /// Whether `default` is the container `t` is: `None`, `Some(x)`,
    /// `Ok(x)` or `Err(e)` with an argument the container accepts (or one
    /// the checker does not type), or a value the relation accepts where the
    /// container is declared.
    fn default_fit(&self, default: &Expr, ty: &Ty, t: &Left) -> Fit {
        if self.accepting_rule(ty, &t.resolved).is_some() {
            return Fit::Container;
        }
        let arg_fits = |arg: &Expr, slot: &Ty| {
            let a = self.tm.get(arg.span());
            !ty_is_decidable(a) || self.accepting_rule(a, slot).is_some()
        };
        let args: Vec<Ty> = match self.container_through_aliases(&t.resolved, 0) {
            Some((_, args)) => args,
            None => Vec::new(),
        };
        match (t.container, self.prelude_ctor(default)) {
            (TaggedContainer::Option, Some(("None", None))) => return Fit::Container,
            (TaggedContainer::Option, Some(("Some", Some(x)))) if arg_fits(x, &t.payload) => return Fit::Container,
            (TaggedContainer::Result, Some(("Ok", Some(x)))) if arg_fits(x, &t.payload) => return Fit::Container,
            (TaggedContainer::Result, Some(("Err", Some(e)))) if args.get(1).is_some_and(|slot| arg_fits(e, slot)) => {
                return Fit::Container
            }
            (_, Some(_)) => return Fit::Undecided,
            (_, None) => {}
        }
        if self.tagged_left(ty).is_some() {
            return Fit::Undecided;
        }
        if !ty_is_decidable(ty) {
            return Fit::Untyped;
        }
        Fit::Other
    }

    /// The prelude constructor `e` is written as, with its argument:
    /// `None`, or `Some(x)`, `Ok(x)`, `Err(e)`. A user binding of the same
    /// name is not one.
    fn prelude_ctor<'e>(&self, e: &'e Expr) -> Option<(&'static str, Option<&'e Expr>)> {
        let (name_span, arg) = match e {
            Expr::Ident { span, .. } => (*span, None),
            Expr::Call { callee, args, type_args, .. } if type_args.is_empty() && args.len() == 1 => {
                let Expr::Ident { span, .. } = callee.as_ref() else {
                    return None;
                };
                (*span, Some(&args[0]))
            }
            _ => return None,
        };
        let Some(glyph_resolver::ResolvedRef::Prelude(id)) = self.resolved.resolutions.get(name_span) else {
            return None;
        };
        let prelude = self.lowerer.prelude;
        ["None", "Some", "Ok", "Err"]
            .into_iter()
            .find(|n| prelude.lookup(n) == Some(id))
            .filter(|n| (*n == "None") == arg.is_none())
            .map(|n| (n, arg))
    }

    /// The message and the help, in the program's own names.
    #[allow(clippy::too_many_arguments)]
    fn coalesce_text(
        &self,
        t: &Left,
        absent: bool,
        fit: Fit,
        left: &Expr,
        right: &Expr,
        l: &str,
        d: &str,
    ) -> (String, String) {
        let (article, name) = match t.container {
            TaggedContainer::Option => ("an", "Option"),
            TaggedContainer::Result => ("a", "Result"),
        };
        let shown = &t.shown;
        let dq = code(d).map(|d| format!("`?? {d}`"));
        let message = match (absent, code(l)) {
            (false, _) => {
                let applies = match &dq {
                    Some(dq) => format!("{dq} never applies"),
                    None => "the default never applies".to_string(),
                };
                format!(
                    "`??` on {article} `{shown}`: {article} `{name}` is never null or undefined, so {applies} and the value is the `{name}` itself"
                )
            }
            (true, left) => {
                let left = left.map(|l| format!("`{l}`")).unwrap_or_else(|| "the left side".to_string());
                let dq = dq.unwrap_or_else(|| "the default".to_string());
                format!(
                    "{left} is {article} `{shown}` when present: {dq} replaces only its absence, so a present {left} hands back the `{name}`, not its value"
                )
            }
        };
        let b = &t.binding;
        let d_arm = code(d).unwrap_or("<default>");
        // What the help cannot spell (a lambda argument) it writes as
        // `(...)`, the way E0236's `?.` help does.
        let spelled = match code(l) {
            Some(l) => l.to_string(),
            None => super::receiver_source(left),
        };
        let subject = match (absent, spelled.as_str()) {
            (false, l) => l.to_string(),
            (true, l) => match t.container {
                TaggedContainer::Option => format!("{l} ?? None"),
                TaggedContainer::Result => format!("{l} ?? Err(<error>)"),
            },
        };
        let payload = ty_display(&self.named_params(&t.payload));
        // A default that is itself the container (`u ?? Some(4)`) never
        // applies either, and it cannot be the `None` arm's value beside
        // the payload: the help keeps it an `Option` in both arms.
        if !absent && matches!(fit, Fit::Container | Fit::Undecided) {
            let help = match (t.container, code(l), self.prelude_ctor(right)) {
                (TaggedContainer::Option, Some(l), Some(("None", None))) => {
                    format!("Write `{l}` alone; it is already the `Option`, and `?? None` never applies.")
                }
                (TaggedContainer::Option, _, _) => format!(
                    "To replace a `None` with {}, write `match {subject} {{ Some({b}) => Some({b}), None => {d_arm} }}`; otherwise write `{subject}` alone.",
                    code(d).map(|d| format!("`{d}`")).unwrap_or_else(|| "the default".to_string())
                ),
                (TaggedContainer::Result, _, _) => format!(
                    "To replace an `Err` with {}, write `match {subject} {{ Ok({b}) => Ok({b}), Err(_) => {d_arm} }}`; otherwise write `{subject}` alone.",
                    code(d).map(|d| format!("`{d}`")).unwrap_or_else(|| "the default".to_string())
                ),
            };
            return (message, help);
        }
        let snippet = match t.container {
            TaggedContainer::Option => format!("match {subject} {{ Some({b}) => {b}, None => {d_arm} }}"),
            TaggedContainer::Result => format!("match {subject} {{ Ok({b}) => {b}, Err(_) => {d_arm} }}"),
        };
        // A `match` is not written inside a `${}`: the help hoists it.
        let open = if self.template_depth > 0 {
            format!("Bind it before the string, `let t = {snippet}`, then interpolate `${{t}}`")
        } else {
            format!("Open it with `{snippet}`")
        };
        let help = match t.container {
            // A payload that is itself an `Option` or a `Result` has no
            // `Nullable` spelling worth pointing at.
            TaggedContainer::Option if self.tagged_left(&t.payload).is_some() => format!("{open}."),
            TaggedContainer::Option => format!(
                "{open}. If the absence is a JSON `null` from the wire, declare the type `Nullable<{payload}>` (D45)."
            ),
            TaggedContainer::Result => {
                let propagate = match (absent, code(l), self.return_stack.last().map(|r| &r.class)) {
                    (false, Some(l), Some(super::ReturnClass::Result)) => format!(", or propagate it with `{l}?`"),
                    _ => String::new(),
                };
                format!("{open}{propagate}.")
            }
        };
        (message, help)
    }

    /// What `glyph fix` does: the `match` that gives the value or the
    /// default, re-checked after it is written, or why it writes none.
    #[allow(clippy::too_many_arguments)]
    fn coalesce_repair(
        &self,
        t: &Left,
        absent: bool,
        fit: Fit,
        node: &Expr,
        left: &Expr,
        default: &Ty,
        d: &Default,
        l: &str,
    ) -> AbsentRepair {
        if t.container == TaggedContainer::Result {
            return AbsentRepair::Decline(
                "an `Err` can be dropped, propagated with `?` or handled, and which one is meant is not determined; \
                 the help names the `match`"
                    .to_string(),
            );
        }
        let dq = code(&d.text).map(|d| format!("`{d}`")).unwrap_or_else(|| "the default".to_string());
        if !ty_is_decidable(&t.payload) || super::ty_has_param(&t.payload) {
            return AbsentRepair::Decline(format!(
                "the `Option`'s payload type is not decided, so whether {dq} stands for its value is not determined"
            ));
        }
        if self.template_depth > 0 {
            return AbsentRepair::Decline(
                "the `??` is inside a `${}`, where a `match` is not laid out; bind it with `let` before the string, \
                 as the help writes, then interpolate the name"
                    .to_string(),
            );
        }
        if fit == Fit::Untyped {
            return AbsentRepair::Decline(format!(
                "the checker does not know the type of {dq}, so whether it is the value or a whole `Option` is not \
                 determined"
            ));
        }
        if fit != Fit::Other {
            return AbsentRepair::Decline(format!(
                "{dq} is an `Option` itself, or may be one, so whether it was meant as the value or as the whole \
                 `Option` is not determined"
            ));
        }
        if self.accepting_rule(default, &t.payload).is_none() {
            return AbsentRepair::Decline(format!(
                "{dq} is not of the `Option`'s payload type, `{}`, so the `match` that gives the value or the \
                 default would not check",
                ty_display(&self.named_params(&t.payload))
            ));
        }
        if !matches!(left, Expr::Ident { .. } | Expr::Member { .. } | Expr::Call { .. } | Expr::Index { .. }) {
            return AbsentRepair::Decline(
                "the left side is not a name, a field, a call or an index, so it cannot stand as the `match`'s \
                 subject as written; bind it with `let` first, then write the help's `match`"
                    .to_string(),
            );
        }
        let suffix = if absent { " ?? None" } else { "" };
        let mut edits = vec![(d.whole.start, left.span().start, "match ".to_string())];
        edits.extend(crate::absent::coalesce_match_edits(left.span().end, d, suffix, &t.binding));
        let whole = match (code(l), code(&d.text)) {
            (Some(l), Some(dt)) => format!("`{l} ?? {dt}`"),
            _ => "the `??`".to_string(),
        };
        let what = if absent {
            format!("{whole} handed back the `Option` when present; it now gives its value or {dq}")
        } else {
            format!("{whole} handed back the `Option`; it now gives its value or {dq}")
        };
        AbsentRepair::Checked { edits, what, node: crate::absent::NodeShape::of(node) }
    }
}

/// Whether a postfix chain has a `?.` link, so the whole chain is
/// `undefined` when what the link reads through is missing.
fn has_optional_link(e: &Expr) -> bool {
    match e {
        Expr::Member { optional: true, .. } => true,
        Expr::Member { object, .. } | Expr::Index { object, .. } => has_optional_link(object),
        Expr::Call { callee, .. } => has_optional_link(callee),
        _ => false,
    }
}

/// `e` as source, for the message and the help: `expr_source`, plus a
/// binary operator (`w ?? 0`), with a nested operation in parentheses so
/// the text keeps the tree's grouping.
fn spell(e: &Expr) -> String {
    use glyph_ast::BinOp as B;
    let Expr::Binary { left, op, right, .. } = e else {
        return expr_source(e);
    };
    let sym = match op {
        B::NullishCoalesce => "??",
        B::LogicalOr => "||",
        B::LogicalAnd => "&&",
        B::BitOr => "|",
        B::BitXor => "^",
        B::BitAnd => "&",
        B::Eq => "==",
        B::NotEq => "!=",
        B::Lt => "<",
        B::Gt => ">",
        B::LtEq => "<=",
        B::GtEq => ">=",
        B::Shl => "<<",
        B::Shr => ">>",
        B::UShr => ">>>",
        B::Add => "+",
        B::Sub => "-",
        B::Mul => "*",
        B::Div => "/",
        B::Rem => "%",
    };
    let side = |x: &Expr| match x {
        Expr::Binary { .. } => format!("({})", spell(x)),
        _ => spell(x),
    };
    format!("{} {sym} {}", side(left), side(right))
}

/// `text`, when it has a spelling a code span can hold: `expr_source` writes
/// `...` for what it cannot spell (a lambda).
fn code(text: &str) -> Option<&str> {
    (!text.contains("...")).then_some(text)
}
