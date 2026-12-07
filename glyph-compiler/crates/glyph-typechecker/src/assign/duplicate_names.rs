//! D94 (G606, G641, record 213): a name is written once in each list.
//!
//! E0263 at the second occurrence of a name in one of five lists:
//!
//! - an element's attributes, on any element: intrinsic, component, and
//!   Glyph's control elements (`<if>`, `<for>`, ...). `tsc` refuses the first
//!   two on the emitted props object (TS1117; TSX says TS17001). The control
//!   elements are Glyph's own: the emitter keeps one of two `cond`s without a
//!   word and `tsc` never sees the other;
//! - `children` given both as an attribute and as children written between
//!   the tags (TSX's TS2710). Children carried in a spread, and a body that is
//!   only whitespace, are not refused, since `tsc` accepts both;
//! - an object literal's keys (TS1117). A spread is not counted, so
//!   `{ ...base, a: 5 }` stays legal;
//! - a record type's fields, a variant's payload record among them, and an
//!   interface's members, where two methods of one name are overloads `tsc`
//!   accepts (TS2300);
//! - a parameter list (a function, a lambda, a component, an interface
//!   method, a function type) and a type parameter list (TS2300).
//!
//! An object pattern is not a list here: `tsc` accepts a key destructured
//! twice. Two top-level declarations or two variants of one name are E0100.
//!
//! A key or an attribute written before a spread that always sets it is
//! written twice too, and the spread wins (G645, TS2783): `{ a: 5, ...base }`
//! with `base: { a: number }`, and `<C a={1} {...base} />`. That one needs the
//! spread's type, so it is read after the values are walked, and only where
//! `tsc` decides it: a field the spread's type declares required, read off a
//! record, an imported record, an interface, or a bounded type parameter's
//! bound. An optional field (`a?:`) may be absent at run time, so it does not
//! overwrite for certain and `tsc` accepts it; a spread whose type the
//! checker does not hold is left to `tsc`.
//!
//! A typecheck rule rather than a parse or resolve one, because an error in
//! either earlier phase hides every type error in the module, and one stray
//! attribute would. It needs no types. The first occurrence is the one that is
//! typed: each second occurrence is recorded in `rewritten`, and the rules
//! that compare a key or an attribute with a declared field skip it, so one
//! span never carries both E0263 and a mismatch.

use std::collections::HashMap;

use glyph_ast::{
    Expr, GenericParam, InterfaceMember, JsxAttr, JsxElement, JsxKind, LambdaParam, ObjectField,
    Param, RecordTypeField, Span,
};

use super::{jsx_child_span, jsx_written_children, widen_literals, Assigner};
use crate::ty::{field_owner_display, Ty};
use crate::{NameList, TypeError};

/// One entry of a list whose later spreads can overwrite its earlier keys:
/// a key with its span, or a spread's value with the spread's span.
enum Written<'a> {
    Key(String, Span),
    Spread(&'a Expr, Span),
}

impl Assigner<'_> {
    /// Report the second occurrence of each name in `names`, in source order.
    fn refuse_rewritten_names<'n>(
        &mut self,
        list: NameList,
        names: impl IntoIterator<Item = (&'n str, Span)>,
    ) {
        let mut first: HashMap<&str, Span> = HashMap::new();
        for (name, span) in names {
            match first.get(name) {
                None => {
                    first.insert(name, span);
                }
                Some(at) => {
                    // A type written in two places the walk reaches twice is
                    // reported once.
                    if self.rewritten.insert(span) {
                        self.errors.push(TypeError::NameWrittenTwice {
                            name: name.to_string(),
                            list,
                            written_as: None,
                            first: *at,
                            span,
                        });
                    }
                }
            }
        }
    }

    /// Whether `span` is a second occurrence E0263 has already refused, which
    /// the rules comparing a key or an attribute with a declared field skip.
    pub(super) fn is_rewritten(&self, span: Span) -> bool {
        self.rewritten.contains(&span)
    }

    /// An object literal's keys. A spread is not a key.
    pub(super) fn check_object_keys(&mut self, fields: &[ObjectField]) {
        self.refuse_rewritten_names(
            NameList::ObjectLiteral,
            fields.iter().filter_map(|f| match f {
                ObjectField::KeyValue { key, key_span, .. } => Some((key.as_ref(), *key_span)),
                ObjectField::Spread { .. } => None,
            }),
        );
    }

    /// G645: an object literal's key written before a spread that always
    /// sets it. Called after the values are walked, since it reads the
    /// spreads' types.
    pub(super) fn check_keys_before_spreads(&mut self, fields: &[ObjectField]) {
        let written = fields.iter().map(|f| match f {
            ObjectField::KeyValue { key, key_span, .. } => Written::Key(key.to_string(), *key_span),
            ObjectField::Spread { value, span } => Written::Spread(value, *span),
        });
        let written: Vec<Written> = written.collect();
        self.refuse_overwritten_keys(NameList::ObjectLiteral, &written);
    }

    /// G645 on an element: an attribute written before a spread that always
    /// sets the prop. Names are compared as the props object's keys, so on an
    /// intrinsic element `class` is `className` (G711); a spread's fields are
    /// emitted as they are named. `key` is not counted (record 230): a spread
    /// whose type carries `key` is E0211 under D86 whether that field is
    /// required or optional, and that refusal names the cause, so a second
    /// diagnostic at the attribute would point at the wrong fix.
    pub(super) fn check_attrs_before_spreads(&mut self, j: &JsxElement) {
        let is_intrinsic = match j.kind() {
            JsxKind::Intrinsic => true,
            JsxKind::Component => false,
            _ => return,
        };
        let written = j.attrs.iter().filter_map(|a| match a {
            JsxAttr::String { name, .. } | JsxAttr::Expr { name, .. } if name.as_ref() == "key" => {
                None
            }
            JsxAttr::String { name, span, .. } | JsxAttr::Expr { name, span, .. } => Some(
                Written::Key(glyph_ast::react_dom_prop(name, is_intrinsic), *span),
            ),
            JsxAttr::Spread { value, span } => Some(Written::Spread(value, *span)),
            JsxAttr::Positional { .. } | JsxAttr::Pattern { .. } => None,
        });
        let written: Vec<Written> = written.collect();
        self.refuse_overwritten_keys(NameList::ElementAttributes, &written);
    }

    /// E0263 at each key a later spread always overwrites, naming the first
    /// such spread. A field is always set when the spread's type declares it
    /// without `?`, as `tsc` reads it (TS2783). A second occurrence E0263 has
    /// already refused is not counted again, and a refused key is recorded in
    /// `rewritten`, so the rules comparing an attribute with a declared field
    /// skip it: the spread's value is the one the object keeps.
    fn refuse_overwritten_keys(&mut self, list: NameList, written: &[Written]) {
        let mut keys: Vec<(&str, Span)> = Vec::new();
        for item in written {
            match item {
                Written::Key(name, span) => {
                    if !self.rewritten.contains(span) && !keys.iter().any(|(n, _)| n == name) {
                        keys.push((name.as_str(), *span));
                    }
                }
                Written::Spread(value, spread_span) => {
                    if keys.is_empty() {
                        continue;
                    }
                    let found = self.tm.get(value.span()).clone();
                    let read = self.read_through_bound(&found);
                    let Some(shape) = self.props_record_of(&read) else {
                        continue;
                    };
                    // A bounded parameter is named as written: every type
                    // it stands for has the bound's required fields.
                    let spread = match &found {
                        Ty::Param { name, .. } => name.to_string(),
                        _ => field_owner_display(&widen_literals(&found)),
                    };
                    let mut kept = Vec::with_capacity(keys.len());
                    for (name, span) in keys {
                        let sets = shape
                            .fields
                            .iter()
                            .any(|f| f.name.as_ref() == name && !f.optional);
                        if sets && self.rewritten.insert(span) {
                            self.errors.push(TypeError::KeyOverwrittenBySpread {
                                name: name.to_string(),
                                list,
                                spread: spread.clone(),
                                spread_span: *spread_span,
                                span,
                            });
                        } else if !sets {
                            kept.push((name, span));
                        }
                    }
                    keys = kept;
                }
            }
        }
    }

    /// An element's named attributes, and `children` given both as an
    /// attribute and between the tags.
    pub(super) fn check_jsx_attr_names(&mut self, j: &JsxElement) {
        let named = j.attrs.iter().filter_map(|a| match a {
            JsxAttr::String { name, span, .. } | JsxAttr::Expr { name, span, .. } => {
                Some((name.as_ref(), *span))
            }
            JsxAttr::Positional { .. } | JsxAttr::Pattern { .. } | JsxAttr::Spread { .. } => None,
        });
        let named: Vec<(&str, Span)> = named.collect();
        self.refuse_rewritten_attrs(j.kind() == JsxKind::Intrinsic, &named);
        if !matches!(j.kind(), JsxKind::Intrinsic | JsxKind::Component) {
            return;
        }
        let Some((_, attr)) = named.iter().find(|(n, _)| *n == "children") else {
            return;
        };
        let written = jsx_written_children(&j.children);
        let Some(child) = written.first() else {
            return;
        };
        if self.rewritten.insert(*attr) {
            self.errors.push(TypeError::ChildrenGivenTwice {
                first: jsx_child_span(child),
                span: *attr,
            });
        }
    }

    /// An element's attribute names, compared as the props object's keys
    /// (G711). On an intrinsic element the emitter writes `class` as
    /// `className` and `on_click` as `onClick` (`react_dom_prop`), so
    /// `class="a" className="b"` is one key written twice, and `tsc` would
    /// refuse the emitted object (TS1117). When the two spellings differ the
    /// message names both.
    fn refuse_rewritten_attrs(&mut self, is_intrinsic: bool, named: &[(&str, Span)]) {
        let mut first: HashMap<String, (&str, Span)> = HashMap::new();
        for &(written, span) in named {
            let key = glyph_ast::react_dom_prop(written, is_intrinsic);
            match first.get(&key) {
                None => {
                    first.insert(key, (written, span));
                }
                Some(&(first_written, at)) => {
                    if self.rewritten.insert(span) {
                        let written_as = (first_written != written)
                            .then(|| Box::new((first_written.to_string(), written.to_string())));
                        self.errors.push(TypeError::NameWrittenTwice {
                            name: key,
                            list: NameList::ElementAttributes,
                            written_as,
                            first: at,
                            span,
                        });
                    }
                }
            }
        }
    }

    /// A record type's fields.
    pub(super) fn check_record_type_fields(&mut self, fields: &[RecordTypeField]) {
        self.refuse_rewritten_names(
            NameList::RecordType,
            fields.iter().map(|f| (f.name.as_ref(), f.span)),
        );
    }

    /// An interface's members. Two methods of one name are overloads, which
    /// `tsc` accepts; a field beside anything of its name is not.
    pub(super) fn check_interface_members(&mut self, members: &[InterfaceMember]) {
        let mut method_names: Vec<&str> = Vec::new();
        let named = members.iter().filter_map(|m| match m {
            InterfaceMember::Field(f) => Some((f.name.as_ref(), f.span)),
            InterfaceMember::Method { name, span, .. } => {
                // The first method of a name stands for its overloads.
                if method_names.contains(&name.as_ref()) {
                    None
                } else {
                    method_names.push(name.as_ref());
                    Some((name.as_ref(), *span))
                }
            }
        });
        let named: Vec<(&str, Span)> = named.collect();
        self.refuse_rewritten_names(NameList::RecordType, named);
    }

    pub(super) fn check_param_names(&mut self, params: &[Param]) {
        self.refuse_rewritten_names(
            NameList::Parameters,
            params.iter().map(|p| (p.name.as_ref(), p.span)),
        );
    }

    pub(super) fn check_lambda_param_names(&mut self, params: &[LambdaParam]) {
        self.refuse_rewritten_names(
            NameList::Parameters,
            params.iter().map(|p| (p.name.as_ref(), p.span)),
        );
    }

    pub(super) fn check_fn_type_param_names(&mut self, params: &[glyph_ast::FnTypeParam]) {
        self.refuse_rewritten_names(
            NameList::Parameters,
            params
                .iter()
                .filter_map(|p| p.name.as_ref().map(|n| (n.as_ref(), p.span))),
        );
    }

    pub(super) fn check_generic_names(&mut self, generics: &[GenericParam]) {
        self.refuse_rewritten_names(
            NameList::TypeParameters,
            generics.iter().map(|g| (g.name.as_ref(), g.span)),
        );
    }
}
