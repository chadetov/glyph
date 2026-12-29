# How Glyph infers types

This page states how Glyph's checker infers the type parameters of a generic
call, and what it does with the result, in the order the checker applies the
rules. Each rule cites the D-decision in [`spec.md`](spec.md) that it belongs
to, and each open edge is named by its number in
[`dogfooding-gaps.md`](../dogfooding-gaps.md).

Every example is a whole module that `scripts/check_docs_compile.py` compiles,
marked with the outcome it has to produce: a plain fence passes `glyph check`
with `tsc` in the loop, `expect-error E0204` has to draw that Glyph code, and
`expect-error TS2322` has to pass every Glyph stage and then draw that code
from `tsc`. If a rule here stops matching the compiler, that gate fails.

Under each example are two verdicts: Glyph's own (`glyph check --no-tsc`), and
`tsc`'s. When Glyph refuses a program, full `check` stops before `tsc` runs,
so for those programs `tsc`'s verdict comes from the same program written as
TypeScript and checked with `tsc --strict` (6.0.3). The verdicts were measured
on 0.1.233.

## Where the binder lives

All of it is in `glyph-compiler/crates/glyph-typechecker/src/assign.rs`:

| part | functions |
|---|---|
| candidate collection and variance | `collect_type_param_bindings`, `bind_candidates`, `mark_undecided`, `literal_candidate` |
| the candidate choice | `Candidates::resolve`, `reduce_literal_candidates` |
| the literal join | `join_literal_candidates` |
| an omitted lambda parameter | `walk_contextual_args`, `without_omitted_params` |
| an array's own `concat` | `array_concat_elem`, `concat_arg_expected` |
| an array or a map where a `Nullable` is declared | `array_or_map_under_nullable`, with the `Nullable` arm of `bind_candidates` |
| a declared result reaching the arguments | `register_result_context`, `generic_slot_context`, `note_type_parameter_return` |
| widening | `literal_widening_params`, `widen_fresh_candidates`, `bound_fallback_for_widened`, `return_top_param`, `takes_written_literals`, `bound_admits_primitive`, `widen_written_literal_call`, `widen_fresh_literals`, `widen_unannotated_const`, `widen_fresh`, `widen_literals` |
| a lambda's return | `lambda_return_ty`, `lambda_returned_exprs`, `judge_disjoint_returns` |
| comparison results | the `Expr::Binary` and `Expr::Unary` arms of `walk_expr_node`, with `is_decided_bool` |

A release that changes any of these updates this page in the same pull
request.

## 1. Candidates and variance

A call collects candidates for each type parameter from all of its arguments,
and then chooses the binding from all of them at once, as `tsc` chooses it
(D92). A candidate is covariant when it comes from the argument itself, an
element of `Array<T>` or `Option<T>`, or a callback's return. It is
contravariant when it comes from a parameter of a function-typed parameter.
A `Nullable<T>` slot collects the whole value, at any depth and at that
position's variance: a `Nullable<X>` gives `X`, any other decided type gives
itself (an array, a map, `unknown` and a written literal included, never an
element), and an undecided one leaves `T` undecided (rule 3). That is how
`tsc` infers to `T | null`: it matches `null` first and infers the rest to
the naked `T` (D92, G680, G738).

A record slot such as `Box<T>`, given an object written by its fields, binds
through them, as `tsc` infers from an object type's properties: each field the
slot declares binds against the same field of the argument (G724). A field's
candidate carries the flags a top-level one carries, so a literal written in
the field is read last (section 2) and widens as it would at the top. A field
holding an undecided value leaves what it reaches undecided. A bound that
names another parameter (`U: T`) is read against `T`'s final binding, so `U`
is undecided where `T` is.

```glyph expect-error E0211
module main

type Mode = "a" | "b"
type Other = { id: number, }
type Box<T> = { v: T, }

fn g<T: Mode>(p0: Box<T>, p1: Box<T>) -> T {
  return p1.v
}

pub fn call(o: Other, m: Mode) -> Other {
  let k: Other = g({ v: o, }, { v: m, })
  return k
}
```

Glyph: E0211 at `{ v: o, }`, "expected `Mode`, found `Other`". `tsc`: TS2322.
Before 0.1.253 the field gave no candidate and Glyph passed it.

The slot and the argument are matched through second names (D46, G817). When
one side is an alias of a container or a function type and the two sides do
not already line up, the binder reads that side as its body first: local,
imported, generic with the alias's arguments put in, and chained. So `r: R2`
with `type R2 = Result<Acc, string>` gives `T` the candidate `Acc` and `E` the
candidate `string` against `Result<T, E>`, as the written type does. A bare
`T` slot takes the argument as written, so a binding keeps the name the
program wrote. A recursive alias (`type F = Array<F>`) gives no candidate.

The choice goes in this order:

1. An undecided covariant candidate leaves the parameter undecided (rule 3).
2. The string-literal candidates and any `string` join into one (rule 2),
   standing where the first of them was written. They join only when every
   candidate is one of them (G846): beside a record, a tagged union or any
   other kind they stay apart, as `tsc` unions literals only when they share
   one base type, so `g3([o], m, r)` with `o: Other`, `m: Mode` and `r: Rec`
   binds `Other`.
3. The candidates written as object or array literals move after the rest,
   as `tsc` orders them (G840). A literal a lambda returns is not one of
   them: `tsc` widens a lambda's inferred return, which drops the literal
   flag, so it stays where the lambda is written (G853). Where they have one shape it stands once,
   last. Where they have several, `tsc` binds a union of them Glyph cannot
   spell, so only a candidate written before them that takes every shape can
   be chosen, and with none the parameter is undecided.
4. The covariant choice is `tsc`'s `getSingleCommonSupertype` (G867). A
   strict fold starts at the first candidate and moves to each later one it
   is a strict subtype of: the relation accepts it there and not the
   reverse, or the two are one structure, a declared record and the same
   fields written inline, which `tsc` relates both ways. Where every
   candidate is accepted into the one it ends on, that is the common
   supertype (G725). So `g(fn() { { name: "x", n: 2, } }, r)` with `p1:
   Nullable<T>` binds `Rec`, and `g({ name: "x", n: 2, }, r)` binds `{ name:
   string, n: number }` in either order. Two candidates each accepted into
   the other that are not one structure leave the parameter undecided, and
   an `int` and a `number` stay joined to the `number`.
5. With no contravariant candidate, that choice binds. Where there is no
   common supertype, the plain left fold of the candidates by the subtype
   relation stands (G847), and the others are judged against it: the fold starts at
   the first candidate and moves to each later one the relation accepts it
   into, as `tsc`'s `getCommonSupertype` does. So `g(am, r, xs)` with `am:
   Array<Mode>`, `r: Rec` and `xs: Array<string>` binds `Array<string>` and
   refuses `r`. A `Nullable` candidate is read through its `Nullable` for the
   choice, which then puts it back.
6. With contravariant candidates, three rules follow `tsc` 6.0.3 (D92):
   - A callback parameter typed `any` or undecided takes the covariant
     candidates' common supertype; with none, the parameter is undecided,
     as `tsc` binds the `any` and accepts.
   - A value with no type given for a whole callback slot contributes no
     candidate, since `tsc` infers nothing from `any` into a function type.
     So `ap2(u, loose())` with `fn ap2<T>(a: T, f: fn() -> T)` binds
     `unknown` from `u`, which G676 left undecided before 0.1.230.
   - Decided contravariant candidates: the covariant choice binds when it
     is a common supertype that fits one of them. Otherwise they bind their
     common subtype, read left to right, and the covariant arguments and
     other callbacks are compared with it; with none, the first stands and
     the others are refused, records included, as `tsc` refuses them
     (G659, G726). Where the bound refuses that common subtype, the
     parameter binds the covariant choice if the bound takes it, and the
     bound otherwise, instantiated with the other bindings; every argument
     is then compared with its slot there (G902). So `g(fn(x:
     string) { })` with `fn g<T: Mode>(a: fn(T) -> void)` binds `Mode` and
     is accepted, and `g(fn(x: number) { })` is E0211 against `fn(Mode) ->
     void`, where `tsc` gives TS2345.
   - The covariant choice is preferred only where every other parameter
     whose bound is this one (`U: T`) has candidates it takes, as `tsc`'s
     preference rule reads them; otherwise the contravariant candidates
     bind as above, with G902's fallback (G905). So `g(fn(x: unknown) { },
     o, m)` with `fn g<T, U: T>(p0: fn(T) -> void, p1: T, p2: U) -> U`, `o:
     Other` and `m: Mode` binds `T = unknown` and is accepted. Without the
     callback there is nothing to fall back to, so `T` binds `Other` and
     `m` is refused, as `tsc` refuses it (TS2345).

The binding is then compared with the bound, if there is one (D72).

```glyph
module main

type Mode = "a" | "b"

fn g<T>(p0: Nullable<T>, p1: T) -> T {
  return p1
}

fn n1<T>(p0: Nullable<T>) -> T {
  return n1(p0)
}

pub fn first(s: string, m: Mode) -> string {
  return g(s, m)
}

pub fn whole(xs: Array<string>) -> Array<string> {
  let b: Array<string> = n1(xs)
  return b
}
```

Glyph: exit 0. `tsc`: accepts. `g(s, m)` binds `T` to `string`, the common
supertype of `string` and `Mode`, and `n1(xs)` binds the whole
`Array<string>`. Before 0.1.231 the first was E0211 "expected
`Nullable<Mode>`, found `string`", and the second bound the element.
A slot that binds is a slot whose argument is judged:

```glyph expect-error E0204
module main

fn n1<T>(p0: Nullable<T>) -> T {
  return n1(p0)
}

pub fn count(s: string) -> number {
  let k: number = n1(s)
  return k
}
```

Glyph: E0204, "expected `number`, found `string`". `tsc`: TS2322. On 0.1.230
the slot bound nothing and Glyph was silent.

```glyph
module main

import std/io

type Mode = "a" | "b"

fn ap<T>(a: T, f: fn(T) -> void) -> T {
  f(a)
  return a
}

fn ap2<T>(f: fn(T) -> void, a: T) -> T {
  f(a)
  return a
}

pub fn first(m: Mode) -> Mode {
  return ap(m, fn(x: string) { io.println(x) })
}

pub fn second(m: Mode) -> Mode {
  return ap2(fn(x: string) { io.println(x) }, m)
}
```

Glyph: exit 0. `tsc`: accepts. Both calls bind `T` to `Mode`, whichever side
the callback is written on, and a `fn(string)` callback takes a `Mode`.

When the covariant candidate does not fit the callback, the callback's
parameter binds, and the other argument is the one refused:

```glyph expect-error E0211
module main

import std/io

type Mode = "a" | "b"

fn ap<T>(a: T, f: fn(T) -> void) -> T {
  f(a)
  return a
}

pub fn narrow(s: string) -> string {
  return ap(s, fn(x: Mode) { io.println(x) })
}
```

Glyph: E0211 at `s`, "expected `Mode`, found `string`". `tsc`: refuses at the
same argument (TS2345).

When one candidate is a supertype of the others, it binds, wherever it is
written. This is the first case G725 settled:

```glyph
module main

type Mode = "a" | "b"

fn g<T>(a: T, b: T, c: T) -> T {
  return a
}

pub fn wide(u: unknown, m: Mode) -> unknown {
  let x = g("c", u, m)
  return x
}
```

Glyph: exit 0, and hover on the call shows `unknown`. `tsc`: accepts, with `T`
as `unknown`. The wider binding is then judged where the result goes:

```glyph expect-error E0204
module main

type Mode = "a" | "b"

fn g<T>(a: T, b: T, c: T) -> T {
  return a
}

pub fn narrow(u: unknown, m: Mode) -> Mode {
  let x: Mode = g("c", u, m)
  return x
}
```

Glyph: E0204, "expected `Mode`, found `unknown`". `tsc`: TS2322. A record and
an object literal that fits it bind the record, in either order.

When the covariant candidates have no common supertype, a contravariant
candidate binds instead. This is probe 6:

```glyph
module main

type Rec = { name: string, n: number, }

fn g<T>(p0: fn(T) -> void, p1: T, p2: T) -> T {
  return p1
}

pub fn call(r: Rec) -> unknown {
  let k = g(fn(x: unknown) { }, r, ["a", "c"])
  return k
}
```

Glyph: exit 0, with `T` as `unknown`. `tsc`: accepts, with the same binding.
`Rec` and `Array<string>` have no common supertype, so the callback's
`unknown` binds and both arguments are compared with it. With `fn(x: Rec)` as
the callback, `Rec` fits it and stands, and `["a", "c"]` is E0211, as `tsc`
refuses it (TS2345).

With no contravariant candidate and no common supertype, the first candidate
stands, and every argument is compared with it:

```glyph expect-error E0211
module main

import std/array

pub fn mixed() -> Array<number> {
  return array.concat([1, 2], ["a"])
}
```

Glyph: E0211 at `"a"`, "expected `number`, found `string`". `tsc`: TS2322.
A candidate written as an object or array literal is read after the others,
as `tsc` reads it (G840):

```glyph expect-error E0211
module main

fn pair<T>(a: T, b: T) -> T {
  return a
}

pub fn first(ys: Array<number>) -> Array<number> {
  return pair(["a"], ys)
}
```

Glyph: E0211 at `"a"`, "expected `number`, found `string`". `tsc`: TS2322 at
the same element. Before 0.1.251 the literal bound `Array<string>` and `ys`
was refused against it. In the same way `pair({ name: "x", n: 2, }, xs)` with
`xs: Array<string>` binds `Array<string>`, as `tsc` does. When
the literals have two shapes, as in `pair(["a"], { name: "x", n: 2, })`,
`tsc` binds their union and Glyph leaves `T` undecided, so full `check` gives
`tsc`'s verdict (G746, under rule 7).

An omitted lambda parameter takes its type from the binding the other
arguments make (D55). As `tsc` does, the checker first binds from every
argument that is not a lambda with an omitted parameter, wherever it is
written, and then types those lambdas from that binding, left to right.
A lambda with every parameter annotated is not context-sensitive to `tsc`
unless a value it returns is or holds a lambda with an omitted parameter,
so it is walked in
argument order, against the candidates of the arguments before it, and a
call in a later argument reads its candidate (G853, G852): with `fn
g3<T>(p0: fn() -> T, p1: Option<T>, p2: T) -> T`, `g3(fn() { l },
Some(jn(m, "c")), r)` gives `jn` the `Lit` that `l` holds and refuses the
`Option` argument, as `tsc` does (TS2345). An
omitted parameter gives no candidate of its own. This is probe 12:

```glyph
module main

type Mode = "a" | "b"
type Other = "x" | "y"

fn jn<T>(a: T, b: T) -> T {
  return a
}

fn g<T>(p0: fn(T) -> void, p1: fn() -> T, p2: T) -> T {
  return p2
}

pub fn call(m: Mode, o: Other) -> unknown {
  return g(fn(x) { }, fn() { jn(m, "c") }, o)
}
```

Glyph: exit 0, with `x` typed `Mode | "c" | Other`. `tsc`: accepts, with the
same type. `x` is judged as that type, so `let n: number = x` in its body is
E0204 (TS2322).

### A generic function passed by name

A generic function passed where a function type is expected (`ident` with
`fn ident<T>(x: T) -> T`, given to `array.map`) declares type parameters of
its own, so its return names a `T` the call does not choose. The call binds
it last, the order `tsc` uses for context-sensitive arguments: every other
argument binds first, the value is then instantiated against its slot with
those bindings, and the slot's return binds from the instantiated return
(G814). A value that cannot be instantiated, because a parameter of its own
appears only in its return, binds nothing, and the callee's parameter is
undecided.

```glyph
module main

import std/array

fn ident<T>(x: T) -> T {
  return x
}

pub fn label() -> string {
  let ys = array.map([1, 2], ident)
  return "${ys[0]}"
}
```

Glyph: exit 0, with `ys` typed `Array<int>`. `tsc`: accepts. Before 0.1.240
the element was `ident`'s own `T`, and the interpolation was a false E0237.

```glyph expect-error E0211
module main

import std/option

fn ident<T>(x: T) -> T {
  return x
}

pub fn pick(o: Option<int>) -> string {
  let m: string = option.unwrap_or(option.map(o, ident), "x")
  return m
}
```

Glyph: E0211 at `"x"` and E0204 at the annotation, since `option.map(o,
ident)` is an `Option<int>`. `tsc`: TS2345 and TS2322. Before 0.1.240 Glyph
passed it.

### A type parameter nothing binds

A callee's type parameter that no argument binds and no type argument names,
such as one that appears only in the return, is undecided in the call's
result, as `tsc` infers `unknown` (G816). The rest of the result keeps its
type: `empty()` below is an `Array<?>`. A call's result never names a type
parameter of a declaration that is not in scope at the call.

```glyph
module main

fn empty<V>() -> Array<V> {
  return []
}

pub fn first() -> string {
  let xs = empty()
  return "${xs[0]}"
}
```

Glyph: exit 0. `tsc`: accepts. Before 0.1.246 the element was `empty`'s own
`V`, and the interpolation was a false E0237. A written type argument binds
the parameter as before, so `empty<Row>()` is an `Array<Row>`.

A parameter nothing binds that has a bound binds the bound, instantiated
with the other bindings, as `tsc`'s `getInferredType` does with no
candidates (G908, 0.1.295). A binding the call's result context gives it
comes first where the bound takes it. An omitted lambda parameter gives no
candidate (D55), so `U` below binds `bool`:

```glyph expect-error E0204
module main

fn pick<T, U: T>(p0: T, p1: fn(U) -> void) -> U {
  return extern_ts("p0")
}

pub fn site() -> number {
  return pick(true, fn(x) { })
}
```

Glyph: E0204 "expected `number`, found `bool`". `tsc`: TS2322. Before
0.1.295 Glyph passed it.

Once a parameter is decided this way, or by the result context, a
parameter whose bound names it binds from its own candidates again, and
its bound is judged: with `fn g<T: unknown, U: T>(p0: fn(T) -> void, p1: U)
-> T`, `g(fn(x) { }, "c")` returned as a `Shape` binds `T = Shape`, and
`"c"` is E0211 against `Shape`, as `tsc` gives TS2345. A parameter bounded
by one that is open and has no bound binds from its own candidates too,
since `tsc` reads the open one as `unknown` (G909). One bounded by a
parameter left open by a value the checker does not read, such as a
`typeof` type, stays undecided (G724).

## 2. The literal join

A string-literal candidate joins a string-literal binding made earlier, as
`tsc` joins them. A named union keeps its name in the join, so `pair(m, "c")`
with `m: Mode` binds `Mode | "c"`, never the flattened `"a" | "b" | "c"`. A
candidate the binding already covers changes nothing, and a `string`
candidate, wherever it is written, makes the join `string` (D92, G648). The join has no spelling in Glyph
source; it exists only as an inferred type.

```glyph
module main

type Mode = "a" | "b"

fn pair<T>(a: T, b: T) -> T {
  return b
}

pub fn wide(m: Mode) -> string {
  return pair(m, "c")
}

pub fn covered(m: Mode) -> Mode {
  return pair(m, "a")
}
```

Glyph: exit 0. `tsc`: accepts.

```glyph expect-error E0204
module main

type Mode = "a" | "b"

fn pair<T>(a: T, b: T) -> T {
  return b
}

pub fn narrow(m: Mode) -> Mode {
  let x: Mode = pair(m, "c")
  return x
}
```

Glyph: E0204, "expected `Mode`, found `Mode | "c"`". `tsc`: TS2322. The join
crosses a module edge under both import spellings; that needs two modules, so
`an_imported_named_union_joins_under_both_import_spellings` in
`glyph-cli/tests/literal_join.rs` pins it.

An `int` and a `number` join the same way a literal and its base type do: the
join is the `number`, in either order and at any depth, so `pair(a, n)` and
`pair(n, a)` with `a: int` and `n: number` both bind `number`, and
`pair([a], [n])` binds `Array<number>`. Only `int` candidates bind `int`, and
a written integer literal is one (rule 5), so `pair(a, 3)` is an `int` (D31). The relation lets a `number` stand where an `int` is declared,
but that is D31's permission in a value position, not a supertype, so the
leftmost-candidate choice never picks `int` because of it.

```glyph
module main

fn pair<T>(a: T, b: T) -> T {
  return b
}

pub fn either(a: int, n: number) -> number {
  let x = pair(n, a)
  let y = pair(a, n)
  mut x = 0.5
  mut y = 0.5
  return x
}
```

Glyph: exit 0. `tsc`: accepts.

```glyph expect-error E0204
module main

fn pair<T>(a: T, b: T) -> T {
  return b
}

pub fn ints(a: int) -> string {
  let s: string = pair(a, 3)
  return s
}
```

Glyph: E0204, "expected `string`, found `int`". `tsc`: TS2322.

## 3. Undecided arguments

A candidate the checker has no type for (an `extern_ts` or `typeof` value, an
npm value) leaves the type parameter undecided rather than letting the other
candidates settle it. Glyph then judges nothing that depends on it, and full
`check` leaves it to `tsc` (D92, G675).

```glyph
module main

type Loose = extern_ts("any")

fn pick<T>(a: T, b: T) -> T {
  return b
}

pub fn take(u: unknown, l: Loose) -> string {
  let s: string = pick(u, l)
  return s
}
```

Glyph: exit 0. `tsc`: accepts, since it infers `any` from the `any`
candidate. With every candidate decided, the binding is decided:

```glyph expect-error E0204
module main

fn pick<T>(a: T, b: T) -> T {
  return b
}

pub fn take(u: unknown, w: string) -> string {
  let s: string = pick(u, w)
  return s
}
```

Glyph: E0204, "expected `string`, found `unknown`". `tsc`: TS2322.

The same holds one level down. An undecided argument leaves undecided every
type parameter its slot mentions, at that position's variance: covariant for
an element of `Array<T>` or `Option<T>`, a field and a callback's return,
contravariant for a callback's parameter. An omitted lambda parameter, which
`tsc` does not infer from, does not displace a decided covariant candidate
(D92, G676). A callback parameter of an `extern_ts` or `typeof` type leaves the
parameter undecided instead: `tsc` keeps the covariant candidate only where it
is assignable to that type, and Glyph does not read the type's body (G839).

```glyph
module main

type LooseArr = extern_ts("any[]")

fn cat<T>(a: Array<T>, b: Array<T>) -> Array<T> {
  return b
}

pub fn join(u: Array<unknown>, la: LooseArr) -> Array<string> {
  let all: Array<string> = cat(u, la)
  return all
}
```

Glyph: exit 0. `tsc`: accepts. The call's result is `Array<?>`, and hover
shows nothing for an undecided value yet (G677).

One body is read: `extern_ts("any")`, written exactly, is TypeScript's `any`
(D29, G864). `tsc` takes an `any` as a candidate only where the slot is `T`
itself or `T | null`. Below the top, in `Array<T>`, a record, `Option<T>`,
a map or a callback, it gives none, so the other arguments bind `T`:

```glyph expect-error E0204
module main

type Loose = extern_ts("any")

fn k<T>(p0: Array<T>, p1: T) -> Array<T> {
  return p0
}

pub fn site(l: Loose) -> Array<"a"> {
  let xs = k(l, "a")
  return xs
}
```

Glyph: E0204, "expected `Array<"a">`, found `Array<string>`". `tsc`:
TS2322, since it binds `string[]`. Every other body stays opaque, `any[]`
and `Array<any>` included, and keeps `T` undecided as above.

An array's own method is different. In `u.concat(..)` the `T` is the
receiver's, not one the call infers, so an undecided argument has nothing to
leave open (D92, G521):

```glyph expect-error E0204
module main

type LooseArr = extern_ts("any[]")

pub fn join(u: Array<unknown>, la: LooseArr) -> Array<string> {
  let all: Array<string> = u.concat(la)
  return all
}
```

Glyph: E0204, "expected `Array<string>`, found `Array<unknown>`". `tsc`:
TS2322, with `unknown[]`.

Under a bound, an undecided callback parameter is also `tsc`'s fallback.
When the covariant choice fails the bound, `tsc` falls back to the
contravariant inference, and where every contravariant candidate is
undecided that is its `any`, which any bound takes. Glyph leaves the
parameter undecided and refuses nothing at the call (D92, D72, G745):

```glyph
module main

import std/nullable

type Mode = "a" | "b"
type Rec = { name: string, }
type Loose = extern_ts("any")

fn g<T: Mode>(p0: fn(T) -> void, p1: T, p2: T) -> Nullable<T> {
  return nullable.of(p1)
}

pub fn call(r: Rec, u: unknown) -> number {
  let k = g(fn(x: Loose) { }, r, u)
  return 1
}
```

Glyph: exit 0, and the call is `Nullable<?>`. `tsc`: accepts. Before
0.1.231 Glyph refused it with E0211, "expected `Mode`, found `Rec`". A
decided callback parameter, `fn(x: Mode)` or `fn(x: Rec)`, keeps that
refusal, as `tsc` does.

A `typeof` or `extern_ts` callback parameter reads as undecided to Glyph
too, whatever the `extern_ts` body says (`extern_ts("any[]")` included),
though `tsc` types it. So this call is judged by `tsc` alone, and so is
`g(true, fn(x: LooseArr) { })` under `T: Mode` with `type LooseArr =
extern_ts("any[]")`:

```glyph expect-error TS2345 G901
module main

type Mode = "a" | "b"
type Rec = { name: string, }
const SEED: string = "q"
type Seed = typeof SEED

fn g<T: Mode>(p0: fn(T) -> void, p1: T, p2: T) -> T {
  return p1
}

pub fn call(r: Rec, u: unknown) -> number {
  let k = g(fn(x: Seed) { }, r, u)
  return 1
}
```

Glyph: exit 0. `tsc`: TS2345, since its `Seed` is `string` and fails the
bound.

## 4. A declared result type reaches the arguments

When the call's position declares a type for its result, that type reaches a
type parameter the arguments leave unbound, through the callee's return, as
`tsc`'s return-type inference does. Where it holds a literal set, a lambda
argument keeps the literal it returns instead of widening it (D98, G660). The
positions that declare it are an annotated `let` or `const`, a `return` under
a declared return, a `mut` target, a record field, an array element, an
argument slot, and the value a lambda returns when that lambda's return is
known.

```glyph
module main

type Mode = "a" | "b"

fn ap<T>(f: fn() -> T) -> T {
  return f()
}

pub fn chosen() -> Mode {
  let t: Mode = ap(fn() { "a" })
  return t
}
```

Glyph: exit 0. `tsc`: accepts. The literal is kept, not trusted:

```glyph expect-error E0204
module main

type Mode = "a" | "b"

fn ap<T>(f: fn() -> T) -> T {
  return f()
}

pub fn chosen() -> Mode {
  let t: Mode = ap(fn() { "c" })
  return t
}
```

Glyph: E0204, "expected `Mode`, found `"c"`". `tsc`: TS2322. Where nothing
declares the result, the literal widens (rule 5):

```glyph expect-error E0204
module main

type Mode = "a" | "b"

fn ap<T>(f: fn() -> T) -> T {
  return f()
}

pub fn chosen() -> Mode {
  let t = ap(fn() { "a" })
  return t
}
```

Glyph: E0204 at `return t`, "expected `Mode`, found `string`". `tsc`: TS2322.
React's `useMemo` follows the same rule; that needs React's types, so
`a_declared_type_reaches_the_literal_a_memo_factory_returns` in
`glyph-cli/tests/react_rules.rs` pins it.

## 5. Widening

A written number literal has a type of its own, as a written string does: a
literal in D13's integer form (`3`, `-3`, `1_000`) is an `int`, and one written
with a fraction or an exponent (`3.0`, `1e3`) is a `number` (D31).
It widens to `number` exactly where a string literal widens to `string`: at an
unannotated `let`, at a lambda's inferred return, and at an unannotated `let`
reading a generic call that took it, or an unannotated `const` that holds it.
So `let i = 0` is a `number` and `mut i = 0.5` is accepted, while `const N = 3`
is an `int`, and so is `id(3)` read by an annotation or under `T: number`. An
operator whose operands are all written widens the same way (G723):
`let r = 1 + 2` and `let k = N + 1` are `number`s and `const C = 60 * 60` is an
`int`. It is not a literal, so a bound that admits a primitive does not keep
it: `id(1 + 2)` under `T: number` is a `number` at an unannotated `let`.

At an unannotated `let` and a lambda's inferred return, a `match` is read
through each arm it ends in, a block arm through its tail, and each arm is
widened as it would be alone before the arms join (G757). So a
declared `int` arm beside an integer literal arm is a `number`, and a block arm
ending in `3` widens as a plain arm `3` does. An unannotated `const` holding a
written value is written wherever it is read (G758): with `const K = 3`,
`{ n: K, }` and `[K]` hold a `number`, through `import lib { K }` and `lib.K`
as well.

```glyph
module main

const K = 3

pub fn arms(c: bool, i: int) -> number {
  let j = match c {
    true => i,
    false => 2,
  }
  mut j = 0.5
  let k = match c {
    true => {
      print("x")
      3
    },
    false => 4,
  }
  mut k = 0.5
  let q = match c {
    true => {
      print("x")
      "a"
    },
    false => "b",
  }
  mut q = "c"
  let o = { n: K, }
  mut o.n = 0.5
  let ys = [K]
  mut ys.push(0.5)
  return j + k
}
```

Glyph: exit 0. `tsc`: accepts. A `const` keeps its arms, and a generic call
keeps D92's binding: `pair(i, 2)` is an `int` (rule 7).

```glyph
module main

fn id<T>(x: T) -> T {
  return x
}

const N = 3

pub fn widened() -> number {
  let i = 0
  mut i = 0.5
  let j = id(3)
  mut j = 0.5
  let k = N
  mut k = 0.5
  return i + j + k
}
```

Glyph: exit 0. `tsc`: accepts.

```glyph expect-error E0204
module main

const N = 3

pub fn kept() -> string {
  let s: string = N
  return s
}
```

Glyph: E0204, "expected `string`, found `int`". `tsc`: TS2322.

An integer literal inside an object or array literal is a `number` wherever
its type is inferred, as `tsc` widens it: inside a literal a generic call takes,
and as a literal-bound call read inside a literal by an unannotated `let`, a
lambda's inferred return or an unannotated `const`, through each arm of a
`match` the value ends in. A bound that admits a primitive keeps it, and a
declared `int` inside a literal keeps its type (D31). A string
literal written inside an object or array literal a generic call takes widens too, as the next paragraphs after G721's rule say (G744); a literal-bound call read inside a literal by an unannotated `let` is still kept (G753); records whose rows differ only in written string fields join to `string` there (G755), and a join where rows differ in a kept literal stays undecided.

```glyph
module main

import std/array

fn id<T>(x: T) -> T {
  return x
}

const L = [id(1), id(2)]

pub fn widened(c: bool) -> number {
  let r = id({ n: 2, })
  mut r.n = 0.5
  let e = array.reverse([1, 2])
  mut e.push(1.5)
  let ys = [id(1), id(2)]
  mut ys.push(1.5)
  let l = L
  mut l.push(1.5)
  let o = match c {
    true => { n: id(2), },
    false => { n: id(3), },
  }
  mut o.n = 0.5
  return r.n
}
```

Glyph: exit 0. `tsc`: accepts.

The arms of a `match` and the elements of an array literal join records field
by field (G755): a field the rows type alike keeps its type, `int`
beside `number` is a `number`, and a field where the rows hold different
written strings is a `string`, as `tsc` widens it.

```glyph
module main

fn one() -> int {
  return 1
}

const I: int = one()

pub fn joined(c: bool) -> number {
  let o = match c { true => { n: I, s: "a", }, false => { n: I, s: "b", } }
  mut o.s = "c"
  return o.n
}
```

Glyph: exit 0. `tsc`: accepts.

```glyph expect-error E0204
module main

fn one() -> int {
  return 1
}

const I: int = one()

pub fn joined(c: bool) -> number {
  let o = match c { true => { n: I, s: "a", }, false => { n: I, s: "b", } }
  mut o.n = 0.5
  return o.n
}
```

Glyph: E0204, "expected `int`, found `number`" (D31, exception 2). `tsc`:
accepts.

An unannotated `let` widens the literals a generic call took from written
literals, as TypeScript's `let` does: `let j = pair("a", "b")` is a `string`.
Literals that arrived through a name are kept, so a named union keeps its
name. A `const`, an annotated `let`, a written type argument and a type
parameter whose bound admits a primitive (a `string`, `number`, `bigint` or
`bool`, a literal set, or a `Nullable`) keep the binding, as `tsc` keeps a
literal under a primitive constraint. Any other bound, such as `unknown` or a
record, widens like no bound (G737). Only a type parameter at the top of the
return is read this way: the whole return, or the `T` of a `Nullable<T>`,
which `tsc` reads at its top because `T | null` is a union (D66, D92, G658).
So `let j = nl("a")` with `fn nl<T>(a: T) -> Nullable<T>` is a
`Nullable<string>`.

```glyph
module main

type Mode = "a" | "b"

fn pair<T>(a: T, b: T) -> T {
  return b
}

const K = pair("a", "b")

pub fn widened() -> string {
  let j = pair("a", "b")
  mut j = "d"
  return j
}

pub fn kept(m: Mode) -> Mode {
  let g = pair(m, "a")
  return g
}

pub fn constant() -> "a" | "b" {
  return K
}
```

Glyph: exit 0. `tsc`: accepts.

```glyph expect-error E0204
module main

type Abc = "a" | "b" | "c"

fn pair<T>(a: T, b: T) -> T {
  return b
}

pub fn widened() -> Abc {
  let j = pair("a", "b")
  return j
}
```

Glyph: E0204, "expected `Abc`, found `string`". `tsc`: TS2322.

The bound decides it. This is probe 14, with probe 16's `string` bound beside
it:

```glyph
module main

fn top<T: unknown>(a: T) -> T {
  return a
}

pub fn widened() -> string {
  let j = top("a")
  mut j = "d"
  return j
}
```

Glyph: exit 0. `tsc`: accepts. Under `T: string`, or `T: Mode`, the same lines
keep `"a"` and `mut j = "d"` is E0204, which `tsc` refuses too (TS2322).

A type parameter below the top of the return widens a written literal while
the call infers it, under every binding form (G721). This is `tsc`'s rule, and
each of its conditions has to hold:

- The parameter does not stand at the top of the return. `T` and
  `Nullable<T>` stand at the top; `Array<T>`, `Option<Array<T>>` and a record
  do not. An `async fn` returns a `Promise<T>` to `tsc`, so none of its
  parameters stands at the top.
- Its base constraint admits no primitive. `T: string` and `T: Mode` keep the
  literal, and so does `U: T` with `T: Mode`; `U: T` with `T` unbounded
  widens.
- The type the call's position declares does not keep it. A declared `let`,
  a `return` under a declared type, an argument slot and an `await` of the
  call each read that type through the callee's return, so `return
  wrap("a")` under `-> Array<"a">` keeps `"a"`.
- At the top of a slot, the literal widens only when every slot that names
  the parameter and gave it a candidate names it at the top. A slot whose
  argument gives no candidate does not count: `tsc` infers nothing from an
  `any` given for a function type, so `g(loose(), "a")` with `fn g<T>(p0:
  fn() -> T, p1: T) -> Array<T>` widens `"a"` (G850). A literal written
  inside an array or an object field typed `T` widens where it is written.
  A lambda's return widens there only when it is one literal, as `tsc`
  widens a unit return type; a literal union the lambda returns, written
  or reached through a call, is kept (G906, 0.1.295), so `g(jn(m, "c"),
  fn() { jn(m, "c") })` with `fn g<T>(p0: T, p1: fn() -> T) -> Array<T>`
  binds `Array<Mode | "c">`.
- A literal is fresh where it was written and no name supplies it too. A
  generic call whose own position kept its literal is not fresh where it is
  passed on, and an `int` keeps Glyph's own kind.
- A widened binding its bound refuses binds the bound, as `tsc` falls back
  to the constraint.
- A generic call nested in another call's argument (inside an array, a
  record, a `match` arm, `??` or `await`) reads its context as `tsc` does:
  first the type its position declares, then the outer call's arguments
  inferred so far, fixed. A fresh literal widens there only while the
  parameter stands at the top of every slot and its bound admits no
  primitive (G852). A parameter of the outer call that nothing has bound
  yet reads as unknown there, and the rest of the slot still applies: with
  `fn answer<T>(r: Result<T, Body>)`, `answer(Err({ code: "NOT_FOUND" }))`
  gives `Err`'s payload the type `Body`, so the literal field keeps its
  literal type (G881).

```glyph
module main

type Mode = "a" | "b"

fn wrap<T>(a: T) -> Array<T> {
  return [a]
}

async fn pick<T>(a: T, b: T) -> T {
  return a
}

pub fn grow() -> Array<string> {
  let xs = wrap("a")
  mut xs = wrap("b")
  return xs
}

pub fn declared() -> Array<"a"> {
  return wrap("a")
}

pub async fn waited(m: Mode) -> string {
  let j = await pick(m, "c")
  mut j = "d"
  return j
}
```

Glyph: exit 0. `tsc`: accepts.

```glyph expect-error E0204
module main

const XS = wrap("a")

fn wrap<T>(a: T) -> Array<T> {
  return [a]
}

pub fn kept() -> Array<"a"> {
  return XS
}
```

Glyph: E0204, "expected `Array<"a">`, found `Array<string>`". `tsc`: TS2322.

Here `jn` sits inside the array `g` takes. The argument before it bound `T`
to `Other`, so `jn` is given `Other`, its `"c"` stays a literal, and `g` binds
`Array<Other | Mode | "c">`, which the declaration accepts.

```glyph
module main

type Mode = "a" | "b"
type Other = "x" | "y"
type All = "a" | "b" | "c" | "x" | "y"

fn jn<T>(a: T, b: T) -> T {
  return a
}

fn g<T>(p0: T, p1: Array<T>) -> Array<T> {
  return p1
}

pub fn nested(m: Mode, o: Other) -> Array<All> {
  let j = g(o, [jn(m, "c")])
  let k: Array<All> = j
  return k
}
```

Glyph: exit 0. `tsc`: accepts.

A string literal written inside an object or array literal widens in the type
a generic call infers from it, wherever the parameter stands in the return
(G744). This is `tsc`'s widening of the chosen candidate. The literal stays
where the type the slot gives its place admits literals: the binding the
call's result context gives the parameter, through every `match` arm, block
arm, nested `match`, `??` and lambda tail, and a type parameter whose bound
admits a primitive. A literal a name supplies is not fresh, and an integer
keeps the rule above. A binding from the result context that the bound
refuses gives the bound in its place, as `tsc`'s return mapper falls back to
the constraint (G904). So `takes(g({ v: "a", }))` with `fn g<T: Mode>(p1:
Box<T>) -> Array<T>` and `takes(x: Array<string>)` gives the field `Mode`,
keeps its `"a"` and is accepted, as `tsc` accepts it. A bound that is
another parameter the result context leaves open takes the binding's
place the same way, and the literal is then kept only when that
parameter's own bound admits a primitive (G907, 0.1.295): with `fn g<T, U:
T>(p0: Array<T>, p1: Array<U>) -> U` and `takes(x: "c")`, `takes(g([u],
["c"]))` widens the `"c"` and is E0211, as `tsc` gives TS2345, while under
`T: string` the `"c"` is kept and the call is accepted. Any literal that
widens there gives a widened binding, so a bound that refuses it binds the
bound, as the same literal at the top would and as `getInferredType` reads
it: `let x: Array<"c"> = g("c", { v: "a", })` with `fn g<T: Rec>(p0: T, p1:
Box<T>) -> Array<T>` binds `Array<Rec>` and refuses `"c"` against `Rec`, as
`tsc` does (TS2345), and `g({ kind: "a", })` with `fn g<T: K>(p0: T) -> T`
and `type K = { kind: "a" | "b" }` binds `K` and is accepted. Where the
literal then has a key the bound does not declare, that key is one E0210,
as `tsc` gives one TS2353, and the literal draws no E0211 for it:
`label({ title: "x", })` under `T: HasName`. A mismatch at one of the
literal's own fields is still E0211.

```glyph
module main

type Mode = "x" | "y"
type Lab = { name: Mode, n: number, }

fn g<T>(a: T) -> T {
  return a
}

fn h<T: string>(a: Array<T>) -> Array<T> {
  return a
}

pub fn widened() -> number {
  let r = g({ name: "x", n: 2, })
  mut r = { name: "y", n: 3, }
  return r.n
}

pub fn declared(t: string) -> Lab {
  return match t {
    "a" => g({ name: "x", n: 2, }),
    else => g({ name: "y", n: 2, }),
  }
}

pub fn bounded() -> Array<"a"> {
  let xs = h(["a"])
  return xs
}
```

Glyph: exit 0. `tsc`: accepts.

```glyph expect-error E0204
module main

type Mode = "x" | "y"
type Lab = { name: Mode, n: number, }

fn g<T>(a: T) -> T {
  return a
}

pub fn unannotated() -> Lab {
  let l = g({ name: "x", n: 2, })
  return l
}
```

Glyph: E0204, "expected `Lab`, found `record`". `tsc`: TS2322.

A widened binding is then judged as any `string`, so a `match` with only
literal arms and no `else` over it is E0218, Glyph's exhaustiveness rule (D9).
The help says how to keep the set: write the type, match the call itself, or
add an `else` arm.

```glyph expect-error E0218
module main

fn pair<T>(a: T, b: T) -> T {
  return b
}

pub fn pick() -> number {
  let j = pair("a", "b")
  return match j {
    "a" => 1,
    "b" => 2,
  }
}
```

Glyph: E0218, "non-exhaustive match on `string`". `tsc`: accepts the emitted
code, whose `switch` ends in a `default` that throws. This is a refusal only
Glyph makes, and D9 names it.

A lambda with no written return type returns the join of its last expression
and every `return` in it outside a nested lambda. A bare `return`, or a body
that can end without a value, adds `void`. A literal returned from a written
one widens unless the lambda's position declares the return (D98, G406).

```glyph
module main

type Mode = "a" | "b"

pub fn five() -> number {
  let f = fn() { 5 }
  let n: number = f()
  return n
}

pub fn declared() -> Mode {
  let g: fn() -> Mode = fn() { "a" }
  return g()
}
```

Glyph: exit 0. `tsc`: accepts.

```glyph expect-error E0204
module main

type Mode = "a" | "b"

pub fn returns() -> Mode {
  let g = fn() { "a" }
  let m: Mode = g()
  return m
}
```

Glyph: E0204, "expected `Mode`, found `string`". `tsc`: TS2322.

Returns that do not join (`1` in one arm, `"a"` in another) leave the return
undecided. Where the lambda's position declares a return with no unbound type
parameter in it, each returned value is compared with it instead, so the
refusal lands on the value that does not fit:

```glyph expect-error E0204
module main

fn apply(f: fn(number) -> number) -> number {
  return f(1)
}

pub fn run() -> number {
  return apply(fn(x) {
    match x > 0 {
      true => { return 1 },
      false => { return "a" },
    }
  })
}
```

Glyph: E0204 at `"a"`, "expected `number`, found `string`". `tsc`: TS2345, on
the whole lambda.

An `async` lambda with no written return type returns the same values, each
settled as a `return` in an `async fn` settles (D51): a pending `T` counts as
`T`, so `async fn() { load() }` returns what `load` produces (G661). Its
literals follow the same rule, with one difference `tsc` makes: the declared
result of the call it is passed to does not keep them, so `let z: Mode =
ap(async fn() { "a" })` binds `string`. A declared function type and a bound
that admits a primitive keep them, as for a sync lambda.

```glyph
module main

pub async fn plus_one() -> number {
  let h = async fn() { 5 }
  let k = async fn() {
    let x = await h()
    x + 1
  }
  let r = await k()
  return r
}
```

Glyph: exit 0. `tsc`: accepts. `k` is an `async fn() -> number`.

```glyph expect-error E0204
module main

pub async fn label() -> string {
  let h: async fn() -> string = async fn() { 5 }
  return await h()
}
```

Glyph: E0204, "the function returns an `int`, where the slot declares
`string`". `tsc`: TS2322.

An async lambda written where a sync function is declared is D40's refusal,
and it gives the call no candidate, so the other arguments are not refused
against what it returns (G733). The other direction is the same: a sync
lambda written where an async function is declared gives no candidate
through its return, unless it returns a pending value, which binds what it
settles with. So `g(fn() { 5 }, "s")` with `fn g<T>(p0: async fn() -> T, p1:
T) -> T` binds `"s"`, and D40's E0211 at the lambda is the call's one
refusal, as `tsc` gives one TS2345 there (G880).

## 6. Operator and comparison results

`==`, `!=`, `<`, `>`, `<=`, `>=` and `!` give a `bool`, whatever their
operands are, undecided ones included. `&&` and `||` give one of their
operands at run time, so the result is a `bool` only when both operands are.
It stays undecided when an operand is undecided, or when E0264 refused one,
so one mistake gets one diagnostic (D99, G678).

```glyph expect-error E0210
module main

pub fn same() -> string {
  let same = 1 == 2
  return same.to_string()
}
```

Glyph: E0210, "type `bool` has no field `to_string`; did you mean
`toString`?". `tsc`: TS2339.

```glyph expect-error E0204
module main

pub fn count(a: number, b: number) -> number {
  let n: number = a == b
  return n
}
```

Glyph: E0204, "expected `number`, found `bool`". `tsc`: TS2322.

```glyph
module main

type Loose = extern_ts("any")

pub fn larger(a: number, b: number) -> string {
  return match a > b {
    true => "a",
    false => "b",
  }
}

pub fn either(l: Loose, b: bool) -> number {
  let r = l && b
  let n: number = r
  return n
}
```

Glyph: exit 0. `tsc`: accepts. A `match` on `a > b` is a `match` on a `bool`,
and `l && b` with an undecided `l` is undecided, as `tsc` types it `any`.
The rest of this rule is pinned in `glyph-cli/tests/comparison_results.rs`,
including the hover on a comparison binding.

An arithmetic, bitwise or shift operator's result has a type too (G723). In this rule a number is an `int` or a `number`, and a string is
a `string` or a string-literal set; a second name, a `where` refinement and a
type parameter's bound are read through to what they name.

- `+` is a `string` when either operand is a string, whatever the other one
  is, and never a literal: `"x" + "y"` is a `string`. D54 still judges the
  other operand. Otherwise two `int`s give an `int`, two numbers a `number`
  and two `bigint`s a `bigint`; a `bigint` beside a number is E0258, and any
  other pair is undecided, as `tsc` types `x + 1` with `x: any` as `any`.
- `-`, `*`, `/`, `%`, `&`, `|`, `^`, `<<`, `>>`, `>>>`, unary `-` and `~`
  give an `int` when every operand is an `int`, except `/`, which gives a
  `number`; a `bigint` over `bigint`s (D38); and a `number` when some operand
  cannot be a `bigint`, since JavaScript then gives a number or throws. Where
  every operand is undecided, `unknown` or an unbounded type parameter, the
  result is undecided, since two bigints give a bigint.
- Comparisons and `!` give a `bool`, as below.

An operator whose operands are all written (an integer literal, `-N`, an
unannotated `const` holding one, or such an operator) widens to `number`
wherever a written literal does (rule 5). One with a declared `int` operand
keeps the `int`.

```glyph expect-error E0204
module main

pub fn double(x: number) -> string {
  let n = x * 2
  let s: string = n
  return s
}
```

Glyph: E0204, "expected `string`, found `number`". `tsc`: TS2322.

```glyph expect-error E0204
module main

import std/array

pub fn doubled(xs: Array<number>) -> Array<string> {
  let ys: Array<string> = array.map(xs, fn(x) { x * 2 })
  return ys
}
```

Glyph: E0204, "expected `Array<string>`, found `Array<number>`". `tsc`:
TS2322.

```glyph expect-error E0204
module main

fn with_tax(input: string) -> number {
  return input + 1
}
```

Glyph: E0204, "expected `number`, found `string`". `tsc`: TS2322.

```glyph
module main

type Loose = extern_ts("any")

fn loose() -> Loose {
  return extern_ts("1")
}

pub fn written() -> number {
  let r = 1 + 2
  mut r = 0.5
  let o = { n: 2 * 3, }
  mut o.n = 0.5
  let l = loose() + 1
  return r + o.n
}
```

Glyph: exit 0. `tsc`: accepts. `l` is undecided, as `tsc` types it `any`.

An `==` or `!=` on two known primitives emits `===` or `!==` (D42), so an
equality on a typed operator result now does. On every primitive the
structural helper it emitted before gives the same answer. `tsc` reads the
`===`, so comparing an operator result with a value of a disjoint type is
TS2367 under full `check`, as it is on declared operands.

## 7. What stays undecided, and where `tsc` takes over

Glyph's checker says nothing where it does not know a type, and full `check`
leaves those programs to `tsc`. By design, that covers an undecided candidate
(rule 3), returns that do not join where nothing declares the return
(rule 5), `&&` or `||` over an undecided operand (rule 6), and a `match`
whose scrutinee is undecided: its variant arms are counted and lowered
against the union they name, and hover on the scrutinee answers nothing
(G735, decided). The cases
below are open gaps. Each example draws the verdict it has today; the release
that closes the gap changes that verdict, and with it this page.

### Glyph is silent and `tsc` refuses

G662. A function returning `void` stands where one returning a value is
declared.

```glyph expect-error TS2322 G662
module main

import std/io

pub fn count() -> number {
  let h: fn() -> number = fn() { io.println("x") }
  return h()
}
```

Glyph: exit 0. `tsc`: TS2322, `() => void` into `() => number`.

G679. An index or a call on an unbounded type parameter, or one bounded by
`unknown`, is not judged.

```glyph expect-error TS7053 G679
module main

pub fn first<T>(x: T) -> unknown {
  return x[0]
}
```

Glyph: exit 0. `tsc`: TS7053. A call, `x()`, is TS2349.

G901, decided. An argument of opaque type is not compared with the
binding: a `LooseArr` (`extern_ts("any[]")`, D29) or a `typeof` type (D32)
given where `T` is bound to `Mode` passes `check --no-tsc`, and `tsc`, which
reads both, refuses it. Every argument Glyph can read is compared with the
binding in every slot, and since 0.1.289 a fresh object literal's keys are
judged against the slot the binding instantiates:

```glyph expect-error E0210
module main

type Rec = { name: string, n: number }

fn pick<T>(a: T, b: T) -> T {
  return a
}

pub fn call(r: Rec) -> Rec {
  return pick(r, { name: "a", n: 1, extra: 2, })
}
```

Glyph: E0210 "type `Rec` has no field `extra`". `tsc`: TS2353. A bound is
held to every value when the candidates have no binding Glyph chooses:

```glyph expect-error E0211
module main

type Mode = "a" | "b"

fn first<T: Mode>(xs: Array<T>) -> T {
  return xs[0]
}

pub fn call(m: Mode, s: string) -> Mode {
  return first([m, s])
}
```

Glyph: E0211 at `s`, "expected `Mode`, found `string`". `tsc`: TS2322.

G747. `nullable.none()` in a `Nullable<T>` slot leaves `T` undecided, where
`tsc` infers nothing from `null` and binds from the other arguments.

```glyph expect-error TS2322 G747
module main

import std/nullable

type Mode = "a" | "b"

fn g<T>(p0: Nullable<T>, p1: T) -> T {
  return p1
}

pub fn call(m: Mode) -> number {
  let k: number = g(nullable.none(), m)
  return k
}
```

Glyph: exit 0. `tsc`: TS2322, `Mode` into `number`.

- G746. A call whose object or array literal candidates have two shapes or
  more, and no candidate before them that takes every shape, is undecided,
  where `tsc` binds their union and then
  judges the result. Glyph has no inferred union beyond the literal join,
  so these calls are judged only by `tsc`.

### Glyph refuses and `tsc` accepts

These are false refusals.

- G748. A generic application other than `Array` and `Record`
  (`Box<number>`, `Result<number, string>`) is refused where a `Nullable` of
  it is declared.
- G749. An `Option` given to a `Nullable<T>` slot binds `T` to the `Option`,
  and the argument is then refused against `Nullable<Option<..>>`.

### Glyph refuses by its own rule where `tsc` reads `any`

Two refusals stay where `tsc` accepts, because each is a Glyph rule about
something the undecided type does not change (D45). `tsc` accepts
only because `any | null` is `any`.

D45: a plain-dot read through a `Nullable` is E0235, whatever its inner
type. The callee declares `-> Nullable<T>`, so the value may be null.

```glyph expect-error E0235
module main

type Loose = extern_ts("any")
type Rec = { name: string, }

fn g<T>(p0: T, p1: Nullable<T>) -> Nullable<T> {
  return p1
}

pub fn call(l: Loose, r: Rec) -> unknown {
  return g(l, r).name
}
```

Glyph: E0235, "`.name` reads through a `Nullable<?>`, which may be null".
`tsc`: accepts. The read written with `?.` and `??` passes both:

```glyph
module main

type Loose = extern_ts("any")
type Rec = { name: string, }

fn g<T>(p0: T, p1: Nullable<T>) -> Nullable<T> {
  return p1
}

pub fn call(l: Loose, r: Rec) -> unknown {
  return g(l, r)?.name ?? "x"
}
```

D9 and D92: a literal-only `match` with no `else` never covers a `Nullable`
or a scrutinee whose binding is undecided, so it is E0218, and the emitted
default would throw for the values the arms miss.

```glyph expect-error E0218
module main

const SEED = "a"
type Seed = typeof SEED

fn g<T>(p0: T, p1: Nullable<T>) -> Nullable<T> {
  return p1
}

pub fn pick(sd: Seed, s: Nullable<string>) -> number {
  return match g(sd, s) {
    "a" => 1,
    "b" => 2,
    "c" => 3,
  }
}
```

Glyph: E0218, "non-exhaustive match on `Nullable<?>`: no catch-all for null
and the other values". Before 0.1.231 the message said `string`, a type the
call does not have. `tsc`: accepts. With an `else` arm it passes both:

```glyph
module main

const SEED = "a"
type Seed = typeof SEED

fn g<T>(p0: T, p1: Nullable<T>) -> Nullable<T> {
  return p1
}

pub fn pick(sd: Seed, s: Nullable<string>) -> number {
  return match g(sd, s) {
    "a" => 1,
    "b" => 2,
    else => 3,
  }
}
```

### Glyph refuses by its own rule where `tsc` reads `number`

Two Glyph-only rules reach through an `int` result (G723). `let r =
a + 1` with `a: int` is an `int`, so a non-whole literal written into it is
refused by D31's exception 2:

```glyph expect-error E0204
module main

pub fn bump(a: int) -> number {
  let r = a + 1
  mut r = 0.5
  return r
}
```

Glyph: E0204, "expected `int`, found `number`". `tsc`: accepts.

And a key built from an `int` result is an `int` key, which D30 and D31 keep
apart from a `number` key:

```glyph expect-error E0204
module main

fn keyed<K: number>(k: K) -> Record<K, number> {
  return extern_ts("({}) as Record<K, number>")
}

pub fn counts(i: int) -> number {
  let w: Record<number, number> = keyed(i + 1)
  return 1
}
```

Glyph: E0204, "expected `Record<number, number>`, found `Record<int,
number>`". `tsc`: accepts.

Two refusals that keep an `int` where `tsc` reads `number`: a
generic call binds `int` from a declared `int` beside a literal (D92), and a
`const` holding a declared `int` keeps it inside a literal (D31):

```glyph expect-error E0204
module main

fn pair<T>(a: T, b: T) -> T {
  return a
}

pub fn f(i: int) -> number {
  let j = pair(i, 2)
  mut j = 0.5
  return j
}
```

Glyph: E0204, "expected `int`, found `number`". `tsc`: accepts.

```glyph expect-error E0211
module main

fn one() -> int {
  return 1
}

const I: int = one()
const K2 = I

pub fn f() -> number {
  let ys = [K2]
  mut ys.push(0.5)
  return 1
}
```

Glyph: E0211, "expected `int`, found `number`". `tsc`: accepts.

### Other edges of the binder

- G677. Hover answers nothing for a value the binder left undecided.

### Found by the same generator, but not binder rules

G729 (a `match` arm of another kind than its scrutinee), G731 (a field read on
a tagged union), G732 (a variant arm over an `unknown` scrutinee), G739
(variant arms over a `Nullable` with no null case) and G740 (an object
literal's binding printed as `record` in E0211).

## How inference is tested against `tsc`

`scripts/fuzz_inference.py` writes Glyph programs from a small grammar of
generic calls: whole and nested slots, callbacks, two parameters of one `T`,
bounds, sync and async callees, written literals, named unions, records,
tagged unions, lambdas and undecided `extern_ts` and `typeof` values, read at
an unannotated `let`, a `const`, an annotation, a `return`, an argument, a
member read and a `match`. Each program runs through `glyph check --no-tsc`
and through `tsc --strict` on the emitted TypeScript. Glyph emits nothing for
a program it refuses, so for those the script checks a projection: the same
program with the generic callee and the declared types moved behind
`extern_ts`, which emits the same call. For every accepted program the
projection is held to the real emission, and a difference fails the run.

The run fails on two things:

- a false refusal: Glyph refuses, and `tsc` accepts. A refusal passes only
  when every code it draws is a Glyph-only rule listed in
  `scripts/fixtures/fuzz-inference/allowlist.json`, each row citing its
  decision. E0200 and E0218 count there only when Glyph's type for the call
  equals `tsc`'s, or, for E0218, when hover on the call is undecided and
  `tsc`'s own type for the call is not a set of string literals the arms
  name in full.
- a decided disagreement: Glyph accepts with a decided type, and `tsc`
  refuses. A miss is allowed only when hover on the call shows an undecided
  type, which is the binder saying it does not know. A hover that shows the
  callee's own `T`, where no candidate reached it, fails too.

Known findings are rows in `scripts/fixtures/fuzz-inference/known-findings.json`.
Each row is one program of the CI seed, keyed by the digest of its source,
and names its gap, one of the generator's gaps listed in rule 7. A digest key
cannot absorb a new failure of the same mechanism. The release that fixes a
gap deletes its rows, and the run then shows the fix holds.

CI runs it as the step "Check inference against tsc on generated programs" in
`.github/workflows/ci.yml`, with a fixed seed and count and a five-minute
timeout. `--control g659` and `--control g675` rebuild the compiler with one
shipped binder rule reverted and require the seeded run to fail, so the gate
is shown to see a regression. `--seed` and `--count` run longer locally, and
`--only N` prints one program with both verdicts.

A second population holds `int` against `number` (D31):
`--population int`, the CI step "Check int against tsc on generated
programs", with its own seed (254), count and `known_int` rows. Its values
are an `int` returned by a call, the literals `1`, `-1` and `3.0`, and a
`number`, given to a whole `T`, an `Array<T>`, or a `Record<T, number>` under
`T: number`, and read at an unannotated `let` or `const` and where `int`,
`number`, `Record<int, number>` or `Record<number, number>` is declared. One
allowlist row admits a refusal there, `Record<int, V>` against
`Record<number, V>` (D30, D31), and only when its note names the two keys.
`--control g395` removes the relation's arm that lets `int` and `number`
stand for each other in a value position, and the seeded run must then fail.
The key rule itself has no control: a compiler without it accepts what `tsc`
accepts, so no generated program can show it gone. Unit tests and hand-written
probes hold it, and the non-whole-literal refusal (G752), which is not
an inference rule, is held by unit tests alone. The population also gives an array or record literal holding an integer
literal to a generic and writes `0.5` into the result, which must be
accepted, and binds whole initializers in these shapes
(rows of records that differ in a string field, a declared `int` beside a
literal, `match` arms of literals with a block arm, a `match` inside a
literal) and writes into them. The binding probe cannot tell `{ n: int }` from `tsc`'s
`{ n: number }`, since it reads `int` as `number`, so unit tests hold the
rest of that rule.

About one in ten of the population's remaining programs comes from a fourth
stream, the arithmetic of G723: an operator expression over `I`, `1`,
`-1`, `3.0`, `N` and a declared `string` `S`, with `+ - * / % |` and unary
`-` and `~`, nested at most two deep, a string only under `+`. It stands as a whole
initializer (bare, in an object or array literal, in `match` arms, in a block
arm) at a `let` or a `const`, or as the argument of a whole `T`, an
`Array<T>`, a key slot (`fn g<T: number>(k: T) -> Record<T, number>`, which
the key row admits) or a lambda's tail, and is read at the population's sites
and where a `string` is declared. A binding is written `0.5` only where it
holds a `number`. `--control g723` records an operator result over written
operands as a declared `int`, so it no longer widens, and the seeded run must
then fail on the `0.5` writes.
