//! The `ref` attribute on an intrinsic element (G601, D85).
//!
//! React writes the element it renders into a ref, and writes `null` into it
//! when the element unmounts. `<input>` renders an `HTMLInputElement`, so the
//! ref `<input ref={r}>` takes is one whose value can hold an
//! `HTMLInputElement` and `null`:
//! - a `MutableRefObject<Nullable<dom.HtmlElement<L>>>` (under `@types/react`
//!   19, the `RefObject` its `useRef` returns), or under 18 the
//!   `RefObject<dom.HtmlElement<L>>` its `useRef<T>(initialValue: T | null)`
//!   returns, whose `current` reads as the same `Nullable` (G741);
//! - a `fn(Nullable<dom.HtmlElement<L>>) -> void` callback;
//! - either of those as a `Nullable`, which React reads as no ref.
//!
//! `L` must hold a tag whose `HTMLElementTagNameMap` interface is the same
//! interface as the element's; `html_elements.rs` records each tag's. The
//! rule compares interfaces, not tags: `<h1 ref={h2Ref}>` is sound, since both
//! tags render an `HTMLHeadingElement`, and so is `<header ref={sectionRef}>`,
//! since both render a plain `HTMLElement`.
//!
//! Anything else is E0211 at the attribute. The rule applies to the elements
//! whose name is a key of `HTMLElementTagNameMap`, and only where the table of
//! React's hooks applies (D82, `@types/react` 18 or 19), since the ref object
//! is that table's type. A value the checker cannot type, an element type it
//! cannot read, and a `ref` on a component element are not judged.
//!
//! Which refusals `tsc` makes too. An intrinsic element is emitted as
//! `__glyph_el("input", props)`, which types its props through
//! `JSX.IntrinsicElements[tag]` (the props-object emission, D86), so `tsc`
//! checks the ref against the element's `LegacyRef<HTMLInputElement>`
//! (TS2769), and the rule splits in two:
//! - a ref of the wrong content (`useRef(0)`, a string ref, an `Option`) and a
//!   ref of an element whose shape does not fit (`<a ref={inputRef}>`) are
//!   refused by `tsc` as well; Glyph refuses them first, at the attribute;
//! - a ref of an element `tsc` reads as structurally wider is accepted by
//!   `tsc` and refused only here. `tsc` compares the ref's `current`
//!   covariantly (a `readonly` field under 18, a mutable one under 19, which
//!   TypeScript also compares covariantly), the reverse of the direction
//!   React writes in, and 39 tags render a plain `HTMLElement`:
//!   `<section ref={inputRef}>` type-checks, and `inputRef.current.value` is
//!   then `undefined` at run time. That half is Glyph's own.
//!
//! The rule's one refusal of a sound program is a ref declared for a
//! narrower interface's tag attached to a wider one's (`<span
//! ref={sectionRef}>`: an `HTMLSpanElement` written into a ref read as an
//! `HTMLElement`). Naming both tags, `HtmlElement<"span" | "section">`, says
//! where the ref is attached and is accepted.

use std::sync::Arc;

use glyph_ast::{JsxAttr, JsxElement, JsxKind};

use super::{split_type_app, stdlib_named, stdlib_type_path, Assigner};
use crate::stdlib::html_tag_interface;
use crate::ty::{ty_display, FnParam, Primitive, Ty};
use crate::TypeError;

/// What a value is as the `ref` of one element.
enum RefFit {
    /// A ref or callback whose element type holds the element.
    Fits,
    /// A value the checker cannot read as one or the other.
    Undecided,
    /// Not a ref of this element, and why. When the ref is one of another
    /// element, the tags it was declared for.
    Refused(String, Option<Vec<String>>),
}

/// The element a judged `ref` is attached to.
#[derive(Clone, Copy)]
struct RefTarget<'j> {
    tag: &'j str,
    /// The interface `HTMLElementTagNameMap` maps `tag` to.
    interface: &'static str,
}

/// The interfaces of the tags in `tags`, deduplicated in order and joined as
/// a TypeScript union: `HTMLInputElement | HTMLTextAreaElement`.
fn interfaces_of(tags: &[String]) -> String {
    let mut out: Vec<&str> = Vec::new();
    for i in tags.iter().filter_map(|t| html_tag_interface(t)) {
        if !out.contains(&i) {
            out.push(i);
        }
    }
    out.join(" | ")
}

impl Assigner<'_> {
    /// `dom.HtmlElement<"tag">`.
    fn html_element_ty(tag: &str) -> Ty {
        Ty::App {
            base: Arc::new(stdlib_named("dom", "HtmlElement")),
            args: vec![Ty::StringLiteralUnion(vec![tag.to_string()])],
        }
    }

    /// The callback form of `tag`'s ref, `fn(Nullable<dom.HtmlElement<"tag">>)
    /// -> void`: the type a lambda written as the attribute takes its
    /// parameter from (D55).
    fn ref_callback_ty(&self, tag: &str) -> Option<Ty> {
        let el = crate::stdlib::nullable_ty(self.lowerer.prelude, Self::html_element_ty(tag))?;
        Some(Ty::Fn {
            params: vec![FnParam {
                name: Some(glyph_ast::Ident::from("element")),
                owned: false,
                ty: el,
                optional: false,
            }],
            return_ty: Arc::new(Ty::Prim(Primitive::Void)),
            is_async: false,
            type_params: Some(Vec::new()),
        })
    }

    /// The element whose `ref` this JSX element writes and the checker
    /// judges.
    fn judged_ref_target<'j>(&self, j: &'j JsxElement) -> Option<RefTarget<'j>> {
        if j.kind() != JsxKind::Intrinsic || !self.react_modeled() {
            return None;
        }
        let tag = j.name.as_ref();
        html_tag_interface(tag).map(|interface| RefTarget { tag, interface })
    }

    /// Before the attributes are walked: a lambda written as `ref={...}`
    /// takes its parameter's type from the callback form.
    pub(super) fn register_ref_context(&mut self, j: &JsxElement) {
        let Some(target) = self.judged_ref_target(j) else { return };
        let Some(callback) = self.ref_callback_ty(target.tag) else { return };
        for attr in &j.attrs {
            if let JsxAttr::Expr { name, value, .. } = attr {
                if name.as_ref() == "ref" {
                    self.register_lambda_context(value, &callback);
                }
            }
        }
    }

    /// E0211 on a `ref` attribute whose value is not a ref of the element.
    pub(super) fn check_jsx_ref(&mut self, j: &JsxElement) {
        let Some(target) = self.judged_ref_target(j) else { return };
        let RefTarget { tag, interface } = target;
        for attr in &j.attrs {
            let (found, span) = match attr {
                JsxAttr::Expr { name, value, .. } if name.as_ref() == "ref" => {
                    (self.tm.get(value.span()).clone(), value.span())
                }
                // `ref="name"` is a string ref, which a function component's
                // elements cannot use: React throws at render.
                JsxAttr::String { name, value, span } if name.as_ref() == "ref" => {
                    (Ty::StringLiteralUnion(vec![value.clone()]), *span)
                }
                _ => continue,
            };
            let RefFit::Refused(reason, other) = self.ref_fit(&found, target) else {
                continue;
            };
            let element = format!("Nullable<dom.HtmlElement<\"{tag}\">>");
            // A ref of another element: the spelling that shares it names
            // the tags it was declared for and this one.
            let shared = other
                .map(|tags| {
                    let both = tags.iter().map(|t| format!("\"{t}\"")).chain([format!("\"{tag}\"")]);
                    format!(
                        " To attach one ref to both elements, name every tag it is attached to: `dom.HtmlElement<{}>`.",
                        both.collect::<Vec<_>>().join(" | ")
                    )
                })
                .unwrap_or_default();
            // A `Nullable` value: its `null` is fine (React attaches no ref),
            // so what is expected and what the help talks about is the ref
            // inside it (record 213).
            let canonical = self.canonicalize_aliases(&found);
            // The inner type as written (an alias keeps its name), and as
            // the checker reads it.
            let written = match self.prelude_container(&found) {
                Some(("Nullable", [inner])) => Some(inner.clone()),
                _ => match self.prelude_container(&canonical) {
                    Some(("Nullable", [inner])) => Some(inner.clone()),
                    _ => None,
                },
            };
            let read = written.as_ref().map(|w| self.canonicalize_aliases(w));
            let expected = match read.as_ref().unwrap_or(&canonical) {
                Ty::Fn { .. } => format!("fn({element}) -> void"),
                _ => format!(
                    "{}<{element}>",
                    crate::react_model::ref_object_name(self.react_major().unwrap_or(18))
                ),
            };
            let (expected, nullable) = match &written {
                Some(inner) => (
                    format!("Nullable<{expected}>"),
                    format!(
                        "The value is a `Nullable`, and its `null` case is fine: React attaches no ref for `null`. The `{}` inside it is what does not fit. ",
                        ty_display(inner)
                    ),
                ),
                None => (expected, String::new()),
            };
            self.errors.push(TypeError::ArgumentTypeMismatch {
                expected,
                found: ty_display(&found),
                accepted: None,
                missing_fields: Vec::new(),
                no_common_field: false,
                sql_escape: false,
                record_key: None,
                unknown_value: false,
                interface_reason: Some(reason),
                fn_cause: None,
                kind_help: Some(format!(
                    "{nullable}React writes the `<{tag}>`'s `{interface}` into its ref. Declare the ref for the element it is attached to: `let r = useRef<{element}>(nullable.none())`, then `<{tag} ref={{r}}>`. A ref declared for another tag that renders an `{interface}` fits too, and a callback ref takes a `{element}`.{shared}"
                )),
                bound: None,
                non_whole: None,
                declared_by: None,
                span,
            });
        }
    }

    /// Whether `found` is a ref of the target's element.
    fn ref_fit(&self, found: &Ty, target: RefTarget<'_>) -> RefFit {
        let RefTarget { tag, interface } = target;
        let any = || {
            RefFit::Refused(format!(
                "`ref` on `<{tag}>` takes a ref object or a callback that holds an `{interface}`"
            ), None)
        };
        let canonical = self.canonicalize_aliases(found);
        match &canonical {
            Ty::Unknown | Ty::Param { .. } | Ty::Never => RefFit::Undecided,
            // `MutableRefObject<T>` (and 19's `RefObject<T>`) reads as the
            // record `{ current: T }`.
            Ty::Record { fields } => match fields.as_slice() {
                [f] if f.name.as_ref() == "current" && !f.optional => self.element_fit(&f.ty, target),
                _ => any(),
            },
            Ty::Fn { params, .. } => match params.as_slice() {
                [] => RefFit::Fits,
                [p] => self.element_fit(&p.ty, target),
                _ => RefFit::Refused(format!(
                    "React calls a callback ref with one argument, the `<{tag}>`'s `{interface}` or `null`"
                ), None),
            },
            Ty::Prim(_)
            | Ty::StringLiteralUnion(_)
            | Ty::LiteralJoin(_)
            | Ty::UnknownTop
            | Ty::Union { .. }
            | Ty::Pending(_) => any(),
            Ty::Named { .. } | Ty::App { .. } | Ty::Imported { .. } => {
                // A `Nullable` ref is `null` or a ref. React attaches nothing
                // for `null`, so the ref inside is what is judged.
                if let Some(("Nullable", [inner])) = self.prelude_container(&canonical) {
                    return self.ref_fit(inner, target);
                }
                let decided = self.prelude_container(&canonical).is_some_and(|(n, _)| n != "Record")
                    || stdlib_type_path(split_type_app(&canonical).0).is_some()
                    || self.record_shape_of(&canonical).is_some()
                    || self.required_variants(&canonical).is_some()
                    || self.string_literal_union_values(&canonical).is_some();
                match decided {
                    true => any(),
                    false => RefFit::Undecided,
                }
            }
        }
    }

    /// Whether `slot`, a ref's `current` or a callback's parameter, holds the
    /// target's element and `null`.
    fn element_fit(&self, slot: &Ty, target: RefTarget<'_>) -> RefFit {
        let RefTarget { tag, interface } = target;
        let slot = self.canonicalize_aliases(slot);
        if matches!(slot, Ty::Unknown | Ty::Param { .. }) {
            return RefFit::Undecided;
        }
        let Some(("Nullable", [inner])) = self.prelude_container(&slot) else {
            let (base, _) = split_type_app(&slot);
            return RefFit::Refused(match stdlib_type_path(base) {
                Some(("dom", "HtmlElement")) => format!(
                    "React sets a ref to `null` when the `<{tag}>` unmounts, so the element type is a `Nullable<{}>`",
                    ty_display(&slot)
                ),
                _ => format!(
                    "`<{tag}>` writes an `{interface}` or `null`; this ref holds a `{}`",
                    ty_display(&slot)
                ),
            }, None);
        };
        let inner = self.canonicalize_aliases(inner);
        if matches!(inner, Ty::Unknown | Ty::Param { .. }) {
            return RefFit::Undecided;
        }
        let (base, args) = split_type_app(&inner);
        if stdlib_type_path(base) == Some(("dom", "HtmlElement")) {
            return match args {
                [arg] => match self.string_literal_union_values(arg) {
                    Some(tags) if tags.iter().any(|t| html_tag_interface(t) == Some(interface)) => RefFit::Fits,
                    Some(tags) => RefFit::Refused(
                        format!("`<{tag}>` writes an `{interface}`; this ref holds an `{}`", interfaces_of(&tags)),
                        Some(tags),
                    ),
                    None => RefFit::Undecided,
                },
                _ => RefFit::Undecided,
            };
        }
        RefFit::Refused(format!(
            "`<{tag}>` writes an `{interface}`; this ref holds a `{}`",
            ty_display(&inner)
        ), None)
    }
}
