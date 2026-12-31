//! `TypeMap` — the side table that records the inferred / declared `Ty` for
//! every expression in a module.
//!
//! Indexed by the expression's full `Span` (start + end). The start byte
//! alone isn't unique: nested chains like `foo.bar.baz` produce three Member
//! expressions all starting at byte 0. Salsa wraps this cleanly in week 2
//! day-3+; until then it's a plain hash map.

use indexmap::IndexMap;

use glyph_ast::Span;

use crate::ty::Ty;

const UNKNOWN: Ty = Ty::Unknown;

/// What a bare identifier in pattern position is, as the checker decided it.
///
/// D9 gives the question two inputs: the name's shape (a PascalCase head is a
/// variant reference before any type is known) and the variant set of the
/// value it is matched against (Glyph accepts a lowercase variant name, so
/// `blank` is a reference over a union that declares it and a binding
/// anywhere else). The checker answers it once, in `is_variant_reference`,
/// and records the answer here so the emitter lowers the arm the way the
/// checker counted it, rather than re-deriving the rule from the spelling and
/// a variant list of its own (G214).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentPattern {
    /// Names a variant: the arm tests the tag and binds nothing.
    VariantReference,
    /// A fresh binding: the arm matches every value and binds it to the name.
    Binding,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TypeMap {
    by_span: IndexMap<(u32, u32), Ty>,
    /// The expressions whose value may be absent (D45, D102): a plain-dot
    /// read of a field declared `f?:`, and every link of a `?.` chain. Their
    /// type is the field's, and hover says the value may be absent.
    maybe_absent: indexmap::IndexSet<(u32, u32)>,
    /// The checker's classification of every `Pattern::Ident` node inside a
    /// `match` arm, keyed by the node's span. See `IdentPattern`.
    ident_patterns: IndexMap<(u32, u32), IdentPattern>,
    /// The function type a built-in `Array<T>` method expects for the lambda
    /// argument at a span (D55). The generated method rows model those
    /// callbacks as `unknown`, so a pass that reads the callee's signature
    /// (the E0238 help's choice of rewrite) reads the slot from here, the
    /// same answer the checker typed the lambda's parameters from.
    callback_slots: IndexMap<(u32, u32), Ty>,
    /// A call that changes a built-in receiver and does not stand as the
    /// whole call of a `mut` statement (G380). The checker records it with
    /// what the help needs; the pending pass, whose walk knows the position
    /// each expression stands in, decides where it stands and reports E0240.
    mutating_calls: IndexMap<(u32, u32), crate::mutation::MutatingCall>,
    /// The return a callable body is declared to give, keyed by the body's
    /// span, for a `fn` or lambda with a written return type and for every
    /// `component` (D19). The checker lowers it once; the pending pass, which
    /// already walks every body in its return frame, judges whether the body
    /// can end without that value (E0266, G424).
    declared_returns: IndexMap<(u32, u32), Ty>,
    /// The type an unannotated `let` binds its name to, keyed by the `let`
    /// statement's span: the initializer's type after every widening rule
    /// (D92, D98, record 254), which is what each read of the name is checked
    /// against and what an inlay hint shows.
    let_bindings: IndexMap<(u32, u32), Ty>,
    /// The generic calls whose result took a literal from a written one
    /// (G658): `id(3)`, never `id(a)`. Read by the widening of an integer
    /// literal inside an object or array literal (D31, records 255 and 256),
    /// which the `const` rule applies from a finished map.
    literal_bound_calls: indexmap::IndexSet<(u32, u32)>,
    /// The `int` expressions that are written without being literal syntax
    /// (D31, records 259 and 260): a name for an unannotated `const` holding
    /// a written value (G758), and an operator whose operands are all
    /// written (G723). They widen wherever a written integer literal does.
    written_ints: IndexMap<(u32, u32), Written>,
    /// G755 (record 259, section 4): what a `match`'s arms or an array
    /// literal's elements join to field by field, each row widened as it
    /// would be alone at an inferred binding, where their own types do not
    /// agree. Read only by the widening of an unannotated binding.
    row_joins: IndexMap<(u32, u32), Ty>,
    /// G531: where the checker compared a function value against a function
    /// type through `fn_mismatch`, keyed by the span of the value expression
    /// it compared (`width`, or `api.width` read through a namespace), with
    /// the slot's type, the kind of slot and the code a refusal there raises.
    /// Written in one place only, where `fn_mismatch` runs on that
    /// expression's own pair, so a comparison of kind alone (a built-in
    /// method's callback) or a pairing the relation decides before it reaches
    /// the function rule writes nothing. Read by impact, which decides a
    /// value read only where this holds an entry.
    fn_value_slots: IndexMap<(u32, u32), FnValueSlot>,
    /// G735: the tagged union a `match` recovers from its arm patterns when
    /// its scrutinee's type is undecided, keyed by the scrutinee's span. It
    /// is not the scrutinee's type: no argument or declaration gave it, so
    /// `get` never answers with it and hover shows nothing. Exhaustiveness,
    /// the arms' payload bindings and the emitter's variant-or-binding
    /// classification fall back to it through `scrutinee_ty`.
    recovered_scrutinees: IndexMap<(u32, u32), Ty>,
    /// Every value the checker compared at a slot whose declared type is a
    /// declared name, keyed by the value expression's span, with the kind
    /// of slot and the chain of second names the type was written through
    /// (D46). Written where `value_refusal_by_type` runs, so an entry exists
    /// exactly where the checker held that value to that type. Read by
    /// `glyph_implementations`.
    value_slots: IndexMap<(u32, u32), Vec<ValueSlot>>,
    /// G783: for an object literal with a spread whose type the checker
    /// merged, keyed by the literal's span, the span of the written value
    /// each field of the merged record takes its value from, in the record's
    /// field order: a `key: value` of the literal, or of an object literal
    /// written as one of its spreads. `None` for a field any other spread
    /// supplies, or one an optional later source may replace. The widening of
    /// written fields reads it to pair a merged field with the value written
    /// for it.
    spread_origins: IndexMap<(u32, u32), Vec<Option<Span>>>,
    pair_shapes: IndexMap<(u32, u32), PairShape>,
}

/// What the checker read a two-binding `for`'s iterand as, through second
/// names local or imported (G916). The emitter chooses the loop's pairs from
/// this answer, so the lowering and the bindings' types come from one reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairShape {
    /// The prelude `Array`: the pairs are `xs.entries()` and the index is a
    /// `number`.
    Array,
    /// A record, or a `Record` map, declared in another module: the pairs are
    /// `Object.entries(it)` and the key is a `string`, as for a local one.
    Record,
    /// A declaration whose body the checker does not read (`extern_ts` or
    /// `typeof`): the pairs are decided at run time and both bindings are
    /// `unknown`.
    Opaque,
}

/// A declaration named by its module key and its name: the identity D49
/// compares by.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DeclaredName {
    pub module: String,
    pub name: String,
}

/// One comparison of a value against a declared name at a slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueSlot {
    pub kind: FnSlotKind,
    /// The declared type's chain of second names, first as the slot wrote
    /// it, last the declaration the chain ends at.
    pub declared: Vec<DeclaredName>,
}

/// The kind of position a function value was compared in (G531).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FnSlotKind {
    /// `let x: fn(..) -> .. = f`.
    LetAnnotation,
    /// `const X: fn(..) -> .. = f`.
    ConstAnnotation,
    /// An argument of a call, a generic one included.
    Argument,
    /// A field of a written object literal under a declared record.
    Field,
    /// An element of a written array literal under a declared element type.
    Element,
    /// A `return` or a returned tail under a declared return type.
    Return,
    /// `mut x = f`.
    Assignment,
    /// A JSX attribute under the component's props record.
    Attribute,
}

impl FnSlotKind {
    /// The name an answer carries.
    pub fn wire(self) -> &'static str {
        match self {
            FnSlotKind::LetAnnotation => "let_annotation",
            FnSlotKind::ConstAnnotation => "const_annotation",
            FnSlotKind::Argument => "argument",
            FnSlotKind::Field => "field",
            FnSlotKind::Element => "element",
            FnSlotKind::Return => "return",
            FnSlotKind::Assignment => "assignment",
            FnSlotKind::Attribute => "attribute",
        }
    }
}

/// One function value the checker compared against a function type (G531).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnValueSlot {
    /// The slot's function type, as the checker compared it.
    pub ty: Ty,
    pub kind: FnSlotKind,
    /// The code a refusal at this slot raises: `E0204` or `E0211`.
    pub code: &'static str,
}

/// How a written value was written (D31, records 259 and 260): as literals
/// only, or with an operator in it. `tsc` keeps a literal type for the first
/// under a bound that admits a primitive, and never for the second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    Literal,
    Operator,
}

impl Written {
    /// The join of two written values: an operator anywhere makes the whole
    /// value one `tsc` types without a literal.
    pub fn join(self, other: Written) -> Written {
        match (self, other) {
            (Written::Literal, Written::Literal) => Written::Literal,
            _ => Written::Operator,
        }
    }
}

impl TypeMap {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record `ty` as the type of the expression at `span`. Last write wins —
    /// callers should write each expression once.
    pub fn insert(&mut self, span: Span, ty: Ty) {
        self.by_span.insert((span.start, span.end), ty);
    }

    /// Look up the type for the expression at `span`. Returns a reference to
    /// the stored `Ty`, or to a sentinel `Ty::Unknown` if nothing was recorded.
    /// Callers that mutate must clone explicitly; the salsa-wrapped reader
    /// path stays clone-free.
    pub fn get(&self, span: Span) -> &Ty {
        self.by_span
            .get(&(span.start, span.end))
            .unwrap_or(&UNKNOWN)
    }

    /// True iff `span` has a recorded type (whether or not it's `Unknown`).
    /// Distinct from `get` returning `Ty::Unknown`: a sentinel `Unknown` means
    /// "no entry"; a stored `Unknown` means "I looked and don't know yet."
    pub fn has_entry(&self, span: Span) -> bool {
        self.by_span.contains_key(&(span.start, span.end))
    }

    /// Record what the `Pattern::Ident` at `span` is. Written once per node
    /// by the checker's pattern walk.
    pub fn record_ident_pattern(&mut self, span: Span, kind: IdentPattern) {
        self.ident_patterns.insert((span.start, span.end), kind);
    }

    /// The checker's classification of the `Pattern::Ident` at `span`, or
    /// `None` when the checker never walked that node. A caller that gets
    /// `None` has a pattern the checker did not classify, which is a fact
    /// about the pattern and not a licence to guess from its spelling.
    pub fn ident_pattern(&self, span: Span) -> Option<IdentPattern> {
        self.ident_patterns.get(&(span.start, span.end)).copied()
    }

    /// Record where the checker compared the function value at `span`
    /// (G531). Written only where `fn_mismatch` runs on that value.
    pub fn record_fn_value_slot(&mut self, span: Span, slot: FnValueSlot) {
        self.fn_value_slots.insert((span.start, span.end), slot);
    }

    /// The slot the checker compared the function value at `span` in, or
    /// `None` when it compared none there.
    pub fn fn_value_slot(&self, span: Span) -> Option<&FnValueSlot> {
        self.fn_value_slots.get(&(span.start, span.end))
    }

    /// Every recorded function-value slot, with the span of the value.
    pub fn fn_value_slots(&self) -> impl Iterator<Item = (Span, &FnValueSlot)> {
        self.fn_value_slots
            .iter()
            .map(|((start, end), slot)| (Span::new(*start, *end), slot))
    }

    /// The tightest recorded value expression that ends where the name at
    /// `name` ends and contains it: the name itself, or `api.width` around
    /// `width` read through a namespace, so the answer does not depend on the
    /// import spelling. With its span.
    pub fn fn_value_slot_for_name(&self, name: Span) -> Option<(Span, &FnValueSlot)> {
        self.fn_value_slots
            .iter()
            .filter(|((start, end), _)| *end == name.end && *start <= name.start)
            .max_by_key(|((start, _), _)| *start)
            .map(|((start, end), slot)| (Span::new(*start, *end), slot))
    }

    /// Record the built-in method callback slot for the lambda at `span`.
    pub fn record_value_slot(&mut self, span: Span, slot: ValueSlot) {
        let entry = self.value_slots.entry((span.start, span.end)).or_default();
        if !entry.contains(&slot) {
            entry.push(slot);
        }
    }

    /// Every value compared at a declared slot, keyed by its span.
    pub fn value_slots(&self) -> impl Iterator<Item = ((u32, u32), &[ValueSlot])> {
        self.value_slots.iter().map(|(k, v)| (*k, v.as_slice()))
    }

    pub fn value_slots_at(&self, span: Span) -> &[ValueSlot] {
        self.value_slots
            .get(&(span.start, span.end))
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    pub fn record_callback_slot(&mut self, span: Span, ty: Ty) {
        self.callback_slots.insert((span.start, span.end), ty);
    }

    /// Record a mutating call at `span` for the pending pass to place.
    pub fn record_mutating_call(&mut self, span: Span, call: crate::mutation::MutatingCall) {
        self.mutating_calls.insert((span.start, span.end), call);
    }

    /// The mutating call recorded at `span`, if any.
    pub fn mutating_call(&self, span: Span) -> Option<&crate::mutation::MutatingCall> {
        self.mutating_calls.get(&(span.start, span.end))
    }

    /// Record the return the callable whose body is at `span` declares.
    pub fn record_declared_return(&mut self, span: Span, ty: Ty) {
        self.declared_returns.insert((span.start, span.end), ty);
    }

    /// Record that the call at `span` took a literal from a written one.
    pub fn insert_literal_bound_call(&mut self, span: Span) {
        self.literal_bound_calls.insert((span.start, span.end));
    }

    /// Record that the `int` expression at `span` is written (G758, G723).
    pub fn insert_written_int(&mut self, span: Span, how: Written) {
        self.written_ints.insert((span.start, span.end), how);
    }

    /// Whether the `int` expression at `span` is written (G758, G723).
    pub fn is_written_int(&self, span: Span) -> bool {
        self.written_ints.contains_key(&(span.start, span.end))
    }

    /// Record that the value at `span` may be absent (D102).
    pub fn mark_maybe_absent(&mut self, span: Span) {
        self.maybe_absent.insert((span.start, span.end));
    }

    /// Whether the value at `span` may be absent (D102): an optional read or
    /// a `?.` chain.
    pub fn is_maybe_absent(&self, span: Span) -> bool {
        self.maybe_absent.contains(&(span.start, span.end))
    }

    /// Record the union a `match` recovered from its arms for the undecided
    /// scrutinee at `span` (G735).
    pub fn insert_recovered_scrutinee(&mut self, span: Span, ty: Ty) {
        self.recovered_scrutinees.insert((span.start, span.end), ty);
    }

    /// The type a `match` arm is judged and lowered against for the
    /// scrutinee at `span`: its own type, or, when that is undecided or
    /// `tsc`'s `any`, the union the arms recovered (G735, G892). A union is
    /// recovered only for those two. Only a reader that classifies or checks
    /// the arms asks this; every other reader asks `get`.
    pub fn scrutinee_ty(&self, span: Span) -> &Ty {
        match self.recovered_scrutinees.get(&(span.start, span.end)) {
            Some(recovered) => recovered,
            None => self.get(span),
        }
    }

    /// Record where each field of the merged type of the object literal with
    /// a spread at `span` takes its value from (G783).
    pub fn insert_spread_origins(&mut self, span: Span, origins: Vec<Option<Span>>) {
        self.spread_origins.insert((span.start, span.end), origins);
    }

    /// Where each field of the merged type of the object literal with a
    /// spread at `span` takes its value from (G783), when the checker merged
    /// one.
    pub fn spread_origins(&self, span: Span) -> Option<&[Option<Span>]> {
        self.spread_origins.get(&(span.start, span.end)).map(Vec::as_slice)
    }

    /// Record the field-by-field join of the rows of the `match` or array
    /// literal at `span` (G755).
    pub fn insert_row_join(&mut self, span: Span, ty: Ty) {
        self.row_joins.insert((span.start, span.end), ty);
    }

    /// The field-by-field join of the rows of the `match` or array literal at
    /// `span`, when its rows disagree and join that way (G755).
    pub fn row_join(&self, span: Span) -> Option<&Ty> {
        self.row_joins.get(&(span.start, span.end))
    }

    /// How the written `int` expression at `span` was written, if it is one.
    pub fn written_int(&self, span: Span) -> Option<Written> {
        self.written_ints.get(&(span.start, span.end)).copied()
    }

    /// Whether the call at `span` took a literal from a written one.
    pub fn is_literal_bound_call(&self, span: Span) -> bool {
        self.literal_bound_calls.contains(&(span.start, span.end))
    }

    /// Record what the checker read the iterand of a two-binding `for` at
    /// `span` as (G916).
    pub fn insert_pair_shape(&mut self, span: Span, shape: PairShape) {
        self.pair_shapes.insert((span.start, span.end), shape);
    }

    /// What the checker read the iterand of a two-binding `for` at `span`
    /// as, when it read it through a second name or an opaque body (G916).
    pub fn pair_shape(&self, span: Span) -> Option<PairShape> {
        self.pair_shapes.get(&(span.start, span.end)).copied()
    }

    /// Record the type an unannotated `let` at `span` binds its name to.
    pub fn insert_let_binding(&mut self, span: Span, ty: Ty) {
        self.let_bindings.insert((span.start, span.end), ty);
    }

    /// The type the unannotated `let` at `span` binds its name to, if the
    /// checker decided one.
    pub fn let_binding(&self, span: Span) -> Option<&Ty> {
        self.let_bindings.get(&(span.start, span.end))
    }

    /// The return the callable whose body is at `span` declares, when it
    /// writes one (or is a component).
    pub fn declared_return(&self, span: Span) -> Option<&Ty> {
        self.declared_returns.get(&(span.start, span.end))
    }

    /// The built-in method callback slot recorded for the lambda at `span`.
    pub fn callback_slot(&self, span: Span) -> Option<&Ty> {
        self.callback_slots.get(&(span.start, span.end))
    }

    /// Iterate recorded `(span, type)` entries in arbitrary order. Used by the
    /// LSP to find the innermost typed expression under a hover position.
    pub fn iter(&self) -> impl Iterator<Item = (Span, &Ty)> {
        self.by_span
            .iter()
            .map(|(&(start, end), ty)| (Span::new(start, end), ty))
    }

    /// Number of recorded entries. Diagnostic helper.
    pub fn len(&self) -> usize {
        self.by_span.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_span.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ty::Primitive;

    #[test]
    fn insert_and_get() {
        let mut m = TypeMap::new();
        let s = Span::new(10, 20);
        m.insert(s, Ty::Prim(Primitive::String));
        assert!(matches!(m.get(s), Ty::Prim(Primitive::String)));
    }

    #[test]
    fn missing_lookup_returns_unknown() {
        let m = TypeMap::new();
        assert!(m.get(Span::new(0, 1)).is_unknown());
    }

    #[test]
    fn ident_pattern_is_recorded_per_span_and_absent_when_never_walked() {
        let mut m = TypeMap::new();
        let head = Span::new(4, 9);
        m.record_ident_pattern(head, IdentPattern::VariantReference);
        assert_eq!(m.ident_pattern(head), Some(IdentPattern::VariantReference));
        assert_eq!(m.ident_pattern(Span::new(4, 8)), None);
        // The classification and the type live in separate tables: recording
        // one says nothing about the other.
        assert!(!m.has_entry(head));
    }

    #[test]
    fn distinct_spans_with_same_start_do_not_collide() {
        let mut m = TypeMap::new();
        let outer = Span::new(0, 11); // foo.bar.baz
        let middle = Span::new(0, 7); //  foo.bar
        let inner = Span::new(0, 3); //   foo
        m.insert(outer, Ty::Unknown);
        m.insert(middle, Ty::Prim(Primitive::Number));
        m.insert(inner, Ty::Prim(Primitive::String));
        assert!(matches!(m.get(inner), Ty::Prim(Primitive::String)));
        assert!(matches!(m.get(middle), Ty::Prim(Primitive::Number)));
        assert!(matches!(m.get(outer), Ty::Unknown));
    }
}
