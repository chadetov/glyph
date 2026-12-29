#!/usr/bin/env python3
"""Generated programs that test Glyph's type inference against `tsc`.

Every inference rule the checker has was found by hand, late, in a builder's
probes (Linus records 219, 220, 228, 229, 233, 234). This generator writes
Glyph programs from a small grammar of generic calls, runs each through Glyph's
own checker (`glyph check --no-tsc`) and through `tsc --strict`, and compares
the two verdicts. The specification is Linus record 236, section 2.

The grammar
-----------

One generic function `g` per program, called once at one result position:

  parameter positions  the whole slot `T`; `Array<T>`, `Option<T>`,
                       `Nullable<T>`, a record field (`Box<T>`, `{ v: T }`),
                       `fn() -> T`; a callback `fn(T) -> void`; two or three
                       parameters of the same `T`; a second parameter `U`
  arguments            primitives, written literals, named literal unions, a
                       join (`jn(M, "c")`), records (named and written),
                       tagged unions (named and constructed), arrays (named
                       and written), annotated and unannotated lambdas, async
                       lambdas, `await` of an async function, and undecided
                       values: `extern_ts("any")`, `extern_ts("any[]")`, a
                       `typeof` type
  bounds               none, `unknown`, a record, a literal set, and another
                       parameter (`U: T`)
  result positions     an unannotated `let` (then a `mut`, an annotated read,
                       a `return` or a member read), a module `const`
                       (annotated or not), an annotated `let`, a `return`
                       under a declared type, a call argument, a member read,
                       and a `match`
  callee shape         sync or `async`, returning `T`, `Array<T>` or
                       `Nullable<T>`

How a verdict is taken
----------------------

Glyph's verdict is `glyph check --no-tsc` on the program. `tsc`'s verdict is
`tsc --strict` on the emitted TypeScript, through `glyph check`'s own `tsc`
pass. Glyph emits nothing for a module it refuses, so a refused program has no
emitted TypeScript of its own. For those, the generator also writes the
program's *projection*: the same program with every type Glyph would judge at
the call moved behind `extern_ts` (the generic callee, the declared types at
the result position, the `takes` helper), which Glyph accepts without judging
and emits as the same TypeScript the call would have had. `tsc`'s verdict on a
refused program is its verdict on the projection's emitted TypeScript.

The projection is held to the real emission: for every program Glyph accepts,
`tsc` runs on both, and a program where the two verdicts differ fails the run
as a harness fault. So the projection cannot drift from what the emitter
writes without this check saying so. Refused programs are a different
population, so `--ts-cross-check` (long runs; not CI) also writes each one as
plain TypeScript from the same plan and holds the projection to it.

How each program is classified (record 236)
-------------------------------------------

  Glyph refuses, tsc accepts   false refusal. Fails, unless every refusal code
                               is in the allowlist (a Glyph-only rule, each
                               row citing its decision), or the program's
                               signature is in the known-findings table.
  Glyph silent, tsc refuses    a miss. Allowed when hover on the generic call
                               answers undecided (no type, or a type holding
                               `?`): the binder said "I don't know". A hover
                               that answers the callee's own `T` is "unbound":
                               no candidate reached the parameter, and it
                               fails unless a known row names its gap. A
                               decided type is an unexplained disagreement
                               and fails, unless a known row names it.
  both refuse                  agreement; whether the two point at the same
                               part of the program is recorded, not judged.
  both accept                  agreement.

An allowlisted `match` exhaustiveness code (E0200, E0218) counts only when
nothing at the call is refused and Glyph's type for the call is `tsc`'s
(record 237, choice 3). The probe asks `tsc`'s checker for the type of the
call where it stands in the projection and holds it to the hover type both
ways (G848): a copy of the call in a declaration of its own can read wider
than the binding, because a `let` and the declaration output widen a fresh
literal the binding keeps. Before it reads, the probe checks that the
emitted program gives the call the context the source gives it and no other,
and refuses the read when it does not. Where `tsc`'s type is narrower only by
boolean or number literals, which Glyph does not have, `tsc`'s relation folds
the two (G849). `--self-test` runs the probe on `p2(M, "c")`, whose binding
is `Mode | "c"`, and on the audit's refusals. Record 251 adds two rows: E0235
through the `Nullable` a callee's `-> Nullable<T>` declares (D45), and E0218
over a call Glyph leaves undecided, counted only where `tsc`'s own type for
the call, read off the checker in place as the probe reads it, is not a set
of string literals the arms name in full (D9).

The `int` population
--------------------

A second population (`--population int`, seed 254, record 254 section 4)
holds `int` against `number`: the values `I` (a call's `int`), `1`, `-1`,
`3.0` and a `number`, given to a whole `T`, an `Array<T>` or, under
`T: number`, a `Record<T, number>` (a declared `Record<int, number>` or
`Record<number, number>`), read at an unannotated `let` or `const` and at a
`let`, `return` or argument declared `int`, `number`, `Record<int, number>`
or `Record<number, number>`. Its values are kept out of the main population's
table, so the main population draws and digests exactly what it did. Hover
prints `int`, which the probe writes as `number`, `tsc`'s type for it. Its
known rows are the `known_int` section of the known-findings table. One
allowlist row admits a refusal there: `Record<int, V>` against
`Record<number, V>`, which D30 and D31 make Glyph's own; each run of the
population first checks that row against the notes of the neighbouring key
mismatches (`string`, an alias, a refinement, a string literal) and fails if
it admits one. Some programs give a literal holding an integer literal
(`[1, 2]`, `{ n: 2, }`) to a whole `T` and write `0.5` into the result,
which D31 accepts (record 255). About one in ten binds a whole initializer of
record 257's shapes (rows of records that differ in a string field, a
declared `I` beside a literal, `match` arms of literals with a block arm, a
`match` nested inside a literal) at a `let` or a `const`, and writes `0.5`
or `1.5` into it. A non-whole literal
where `int` is declared (G752) is not an inference rule, so it is not
generated; unit tests pin it.

About one in ten of the programs left is drawn from a fourth stream, the
arithmetic of record 259: an operator expression over `I`, `1`, `-1`, `3.0`,
`N` and a declared `string` `S` (`+ - * / % |` and unary `-` and `~`, nested at most
two deep, a string only under `+`). It stands as a whole initializer at a
`let` or a `const` (bare, in an object or array literal, in `match` arms, in
a block arm), or as the argument of a whole `T`, an `Array<T>`, a key
(`fn g<T: number>(k: T) -> Record<T, number>`, which the key-domain row
admits) or a lambda's tail (`fn() -> T`). It is read at the population's
sites, a declared `string` among them, and the binding is written `0.5` only
where it holds a `number`: an expression whose operands are all written
widens to one wherever an integer literal does, and a declared `int` operand
keeps the `int`, so it is written a whole value (record 259, section 2.3).
Only these programs carry `S`, so the rest of the population is unchanged.

The allowlist and the known-findings table live in
scripts/fixtures/fuzz-inference/. Known findings are one row per program of
the CI seed, keyed by the digest of the generated program and naming its gap,
so a new failure of the same mechanism is not absorbed. A known finding is
deleted when its gap ships, so the release that fixes the gap proves the fix
here.

Runs
----

  python3 scripts/fuzz_inference.py                 the CI run: fixed seed, fixed count
  python3 scripts/fuzz_inference.py --seed 7 --count 5000
  python3 scripts/fuzz_inference.py --seed 7 --only 1234    one program, both outputs
  python3 scripts/fuzz_inference.py --control g659  the broken-rule control (below)
  python3 scripts/fuzz_inference.py --population int   the `int` population: its own seed and count

Program `i` of seed `s` depends on nothing but `s` and `i`, so `--only` gives
the same program the long run saw. Every failure prints its seed, its index,
the one-command repro, the program, its projection and both outputs.

The broken-rule control
-----------------------

A harness that cannot see a regression is not a gate (record 236, acceptance
1). `--control NAME` checks out this commit into a temporary git worktree,
applies `scripts/fixtures/fuzz-inference/control-NAME.patch` (each reverts one
shipped binder rule: `g659` the variance order, `g675` the whole-slot arm;
`g395` removes the relation's `int`/`number` value-position arm and runs the
`int` population; `g723` records an operator result over written operands as
a declared `int`, so it no longer widens, and runs the `int` population),
builds that compiler, runs the CI seed against it and against this tree's
compiler, and exits 0 only if some program passes on this tree and FAILS on
the reverted one (`--control-bin` takes a compiler already built with the
patch). `control.json` names programs of the CI seed the reverted builds were
measured failing on; the normal run checks that the CI seed still
generates each of them, byte for byte, so a change to the generator that
drops the control's coverage fails the gate instead of passing it quietly.
The `int` key-domain rule has no control: a compiler without it accepts
what `tsc` accepts, so no generated program can see it go. Unit tests and the
record's probes hold it.

Needs a built compiler (scripts/glyph_bin.py, or GLYPH_BIN), `tsc` on PATH,
and the same TypeScript as a module for the binding probe (NODE_PATH,
.github/ci-tools or the global npm root).
"""

from __future__ import annotations

import argparse
import concurrent.futures
import dataclasses
import hashlib
import json
import os
import pathlib
import random
import re
import shutil
import subprocess
import sys
import tempfile
import time

import glyph_bin

ROOT = pathlib.Path(__file__).resolve().parent.parent
FIXTURES = ROOT / "scripts" / "fixtures" / "fuzz-inference"
ALLOWLIST = FIXTURES / "allowlist.json"
KNOWN = FIXTURES / "known-findings.json"
CONTROL = FIXTURES / "control.json"

# The CI run. Sized to stay under five minutes on the CI runner with the debug
# compiler CI builds; measured, not guessed (see the CI step's comment).
CI_SEED = 236
CI_COUNT = 5000
BATCH = 150

# The `int` population (record 254, section 4): its own seed, its own count,
# its own known rows, so the main population's draws and digests stay as
# they are. Sized like the CI run, measured against the CI step's timeout.
INT_SEED = 254
INT_COUNT = 5000

# ---------------------------------------------------------------------------
# Types, as the generator holds them. One structure renders to Glyph source,
# to TypeScript (for the projection), and to the signature.


@dataclasses.dataclass(frozen=True)
class Ty:
    kind: str  # prim, name, lit, param, array, option, nullable, box, thunk, cb, rmap, pending
    name: str = ""
    inner: "Ty | None" = None

    def glyph(self) -> str:
        k = self.kind
        if k in ("prim", "name", "lit", "param"):
            return self.name
        i = self.inner.glyph() if self.inner else ""
        return {
            "array": f"Array<{i}>",
            "option": f"Option<{i}>",
            "nullable": f"Nullable<{i}>",
            "box": f"Box<{i}>",
            "thunk": f"fn() -> {i}",
            "cb": f"fn({i}) -> void",
            "rmap": f"Record<{i}, number>",
        }[k]

    def ts(self) -> str:
        k = self.kind
        if k == "prim":
            return {"bool": "boolean", "int": "number"}.get(self.name, self.name)
        if k in ("name", "lit", "param"):
            return self.name
        i = self.inner.ts() if self.inner else ""
        return {
            "array": f"Array<{i}>",
            "option": f"Option<{i}>",
            "nullable": f"{i} | null",
            "box": f"Box<{i}>",
            "thunk": f"() => {i}",
            "cb": f"(a0: {i}) => void",
            "rmap": f"Record<{i}, number>",
        }[k]

    def ts_wrapped(self) -> str:
        """The TypeScript text, parenthesized where it is a union or a
        function so it can sit inside another type."""
        t = self.ts()
        return f"({t})" if self.kind in ("nullable", "thunk", "cb") else t


def prim(n: str) -> Ty:
    return Ty("prim", n)


def named(n: str) -> Ty:
    return Ty("name", n)


def wrap(shape: str, inner: Ty) -> Ty:
    return inner if shape == "whole" else Ty(shape, inner=inner)


STRING, NUMBER, BOOL, UNKNOWN = prim("string"), prim("number"), prim("bool"), prim("unknown")
MODE, OTHER, REC, SHAPE = named("Mode"), named("Other"), named("Rec"), named("Shape")
LOOSE, LOOSE_ARR, SEED_T = named("Loose"), named("LooseArr"), named("Seed")
STR_ARRAY = Ty("array", inner=STRING)
INT = prim("int")
RMAP_INT, RMAP_NUM = Ty("rmap", inner=INT), Ty("rmap", inner=NUMBER)

# ---------------------------------------------------------------------------
# The fixed prelude every program carries. Each program is one module and
# stands alone, so `--only` reproduces it without anything around it.

PRELUDE = '''type Mode = "a" | "b"
type Other = "x" | "y"
type Rec = { name: string, n: number }
type Shape = Circle(number) | Empty
type Box<T> = { v: T }
type Loose = extern_ts("any")
type LooseArr = extern_ts("any[]")
const SEED: string = "q"
type Seed = typeof SEED

const S: string = "s"
const N: number = 1
const B: bool = yes()
const U: unknown = 1
const M: Mode = mode_a()
const O: Other = other_x()
const R: Rec = { name: "r", n: 1, }
const SH: Shape = Circle(1)
const XS: Array<string> = ["a", "b"]
const SD: Seed = SEED

// A union-typed name is initialized through a call, so `tsc` does not
// narrow it to its initializer at module level (`const M: Mode = "a"` is
// `"a"` to `tsc` in a module `const`), where Glyph holds the declared type.
fn mode_a() -> Mode {
  return "a"
}

fn other_x() -> Other {
  return "x"
}

fn yes() -> bool {
  return true
}

fn loose() -> Loose {
  return extern_ts("1")
}

fn loose_arr() -> LooseArr {
  return extern_ts("[1]")
}

async fn af() -> string {
  return "s"
}

async fn am() -> Mode {
  return "a"
}

fn jn<T>(a: T, b: T) -> T {
  return a
}

pub fn keep_opt(o: Option<number>) -> Option<number> {
  return o
}
'''

# ---------------------------------------------------------------------------
# Argument values. (kind, Glyph expression, the type a lambda annotation
# writes for it, group). `group` is what the signature reports.

VALUES = {
    "string": ("S", STRING, "primitive"),
    "number": ("N", NUMBER, "primitive"),
    "bool": ("B", BOOL, "primitive"),
    "unknown": ("U", UNKNOWN, "primitive"),
    "lit_a": ('"a"', STRING, "literal"),
    "lit_c": ('"c"', STRING, "literal"),
    "lit_num": ("1", NUMBER, "literal"),
    "lit_true": ("true", BOOL, "literal"),
    "mode": ("M", MODE, "named-union"),
    "other": ("O", OTHER, "named-union"),
    "join": ('jn(M, "c")', STRING, "join"),
    "rec": ("R", REC, "record"),
    "rec_lit": ('{ name: "x", n: 2, }', REC, "record"),
    "shape": ("SH", SHAPE, "tagged-union"),
    "shape_ctor": ("Circle(2)", SHAPE, "tagged-union"),
    "xs": ("XS", STR_ARRAY, "array"),
    "xs_lit": ('["a", "c"]', STR_ARRAY, "array"),
    "await_string": ("await af()", STRING, "await"),
    "await_mode": ("await am()", MODE, "await"),
    "any": ("loose()", LOOSE, "undecided"),
    "any_arr": ("loose_arr()", LOOSE_ARR, "undecided"),
    "typeof": ("SD", SEED_T, "undecided"),
}
VALUE_KINDS = sorted(VALUES)

# The `int` population's values (record 254, section 4). Kept out of VALUES,
# so the main population draws exactly what it drew before. `I` is a call's
# result, so `tsc` does not narrow it to a literal; `RI` and `RN` give a
# `Record<T, number>` slot its key from a declared map.
INT_VALUES = {
    "int_i": ("I", INT, "int"),
    "int_lit": ("1", INT, "int-literal"),
    "int_neg": ("-1", INT, "int-literal"),
    "num_whole": ("3.0", NUMBER, "number-literal"),
    "num_n": ("N", NUMBER, "number"),
    "map_int": ("RI", RMAP_INT, "int-map"),
    "map_num": ("RN", RMAP_NUM, "number-map"),
    # An integer literal inside a literal (record 255): `tsc` widens it, and
    # so does Glyph where the type is inferred, so a later `0.5` written into
    # it is accepted.
    "lit_arr": ("[1, 2]", Ty("array", inner=INT), "int-literal-in-literal"),
    "lit_rec": ("{ n: 2, }", INT, "int-literal-in-literal"),
}
INT_SCALARS = ("int_i", "int_lit", "int_neg", "num_whole", "num_n")

# Values written as a whole binding's initializer (record 257): an integer
# literal or a literal-bound `g(..)` inside a literal, in the shapes whose
# join once dropped the widening. Each is (Glyph lines, TypeScript, the Glyph
# write, the TypeScript write); the write puts `0.5` or `1.5` where the
# literal stood, which D31 accepts. Only the first Glyph line holds the value's
# first `g(`, where hover is asked. The projection writes the TypeScript
# value behind `extern_ts`, so the binding is undecided to Glyph there and
# `tsc` judges the value as written.
INT_SHAPES = {
    "rows_str": (['[{ n: g(1), s: "a", }, { n: g(2), s: "b", }]'], '[{ n: g(1), s: "a" }, { n: g(2), s: "b" }]',
                 'push({ n: 0.5, s: "c", })', 'push({ n: 0.5, s: "c" })'),
    "rows_mix": (["[{ n: I, }, { n: g(2), }, { n: 3, }]"], "[{ n: I }, { n: g(2) }, { n: 3 }]",
                 "push({ n: 0.5, })", "push({ n: 0.5 })"),
    "rec_mix": (["{ n: I, m: g(2), k: 3, }"], "{ n: I, m: g(2), k: 3 }", "m = 0.5", "m = 0.5"),
    "arms_rec": (["match I > 0 { true => { n: g(2), s: \"a\", }, false => { n: g(3), s: \"b\", }, }"],
                 '(I > 0 ? { n: g(2), s: "a" } : { n: g(3), s: "b" })', "n = 0.5", "n = 0.5"),
    "arms_arr": (["match I > 0 { true => [g(1)], false => [I, 2], }"], "(I > 0 ? [g(1)] : [I, 2])",
                 "push(1.5)", "push(1.5)"),
    "arms_mix": (["match I > 0 { true => { n: I, }, false => { n: g(2), }, }"], "(I > 0 ? { n: I } : { n: g(2) })",
                 "n = 0.5", "n = 0.5"),
    "arm_block": (["match I > 0 { false => { n: g(3), },", "    true => {", "      let _z = 1",
                   "      { n: g(2), }", "    },", "  }"], "(I > 0 ? { n: g(2) } : { n: g(3) })", "n = 0.5", "n = 0.5"),
    "nested_rec": (["{ a: match I > 0 { true => [g(1)], false => [g(2)], }, }"], "{ a: (I > 0 ? [g(1)] : [g(2)]) }",
                   "a.push(1.5)", "a.push(1.5)"),
    "nested_arr": (["[match I > 0 { true => g(1), false => g(2), }]"], "[(I > 0 ? g(1) : g(2))]",
                   "push(1.5)", "push(1.5)"),
}
INT_MAPS = ("map_int", "map_num")
ALL_VALUES = {**VALUES, **INT_VALUES}

# The arithmetic stream (record 259, section 8): operator expressions over
# `I` (a declared `int`), `1`, `-1`, `3.0`, `N` (a declared `number`) and `S`
# (a declared `string`), with `+ - * / % |` and unary `-` and `~`, nested at most two
# deep. A string stands only under `+`: every other operator refuses it under
# `tsc` (G756), which is not an inference rule. Each expression is placed as a
# whole initializer (bare, in an object or array literal, in `match` arms, in
# a block arm) at a `let` or a `const`, or given to `g` at a whole `T`, an
# `Array<T>`, a key (`Record<T, number>` under `T: number`) or a lambda's
# tail. An argument value `arith:<text>` is the expression itself.
ARITH_LEAVES = ("I", "1", "-1", "3.0", "N", "S")
ARITH_BINARY = ("+", "-", "*", "/", "%", "|")  # and unary `-` and `~`
ARITH_WRAPS = ("bare", "obj", "arr", "arms", "block")
ARITH_PLACES = ("init", "init", "whole", "array", "key", "lambda", "array-match")

# Only the arithmetic stream's programs carry `S`, so every other program of
# the population is byte for byte what it was. `S` is set through a call so
# `tsc` does not narrow it to its initializer.
ARITH_PRELUDE = '''
const S: string = str()

fn str() -> string {
  return "s"
}
'''
ARITH_PRELUDE_TS = 'function str(): string { return "s"; }\nconst S: string = str();\n'


@dataclasses.dataclass(frozen=True)
class Arith:
    text: str
    kind: str  # "int", "num" or "str": the result record 259's table gives
    written: bool  # every operand written: an integer literal, `-1`, `3.0`, or such an operator
    op_at: int  # the outermost operator's offset in `text`, where hover is asked; -1 for a leaf


def arith_leaf(name: str) -> Arith:
    kind = {"I": "int", "1": "int", "-1": "int", "3.0": "num", "N": "num", "S": "str"}[name]
    return Arith(name, kind, name in ("1", "-1", "3.0"), -1)


def arith_operand(a: Arith) -> str:
    """`a` written as an operand: an operator or a negative literal in
    parentheses."""
    return f"({a.text})" if a.op_at >= 0 or a.text.startswith("-") else a.text


def gen_arith(rnd: random.Random, depth: int, allow_str: bool) -> Arith:
    """An operator expression nested `depth` deep (1 or 2)."""
    def operand(d: int, s: bool) -> Arith:
        if d == 0:
            return arith_leaf(rnd.choice(ARITH_LEAVES if s else ARITH_LEAVES[:5]))
        return gen_arith(rnd, d, s)

    if rnd.random() < 0.15:
        # Unary `-` over a name or an operator; over a literal it is a
        # literal (record 259, row 4), not an operator.
        inner = arith_leaf(rnd.choice(("I", "N"))) if depth == 1 else gen_arith(rnd, depth - 1, False)
        return Arith("-" + arith_operand(inner), inner.kind, inner.written, 0)
    if rnd.random() < 0.08:
        # Unary `~`, over a literal too: `~3` is an operator over a written
        # operand, not a literal (G760, record 261).
        inner = arith_leaf(rnd.choice(("I", "1", "N", "3.0"))) if depth == 1 else gen_arith(rnd, depth - 1, False)
        return Arith("~" + arith_operand(inner), inner.kind, inner.written, 0)
    op = rnd.choice(ARITH_BINARY)
    s = allow_str and op == "+"
    ld = rnd.randrange(depth)
    rd = depth - 1 if ld < depth - 1 else rnd.randrange(depth)
    left, right = operand(ld, s), operand(rd, s)
    if op == "+" and "str" in (left.kind, right.kind):
        kind = "str"
    elif left.kind == right.kind == "int" and op != "/":
        kind = "int"
    else:
        kind = "num"
    lt = arith_operand(left)
    return Arith(f"{lt} {op} {arith_operand(right)}", kind, left.written and right.written, len(lt) + 1)


def arith_at_binding(exprs: list[Arith], at_const: bool, wrap: str) -> str:
    """What an unannotated binding over these expressions holds (record 259,
    section 2.3): a written `int` widens to `number` wherever a written
    integer literal does, a declared `int` operand keeps the `int`, and the
    arms of a `match` join `int` with `number` to `number`. A `let` reading an
    unannotated `const` widens a whole `int` (record 254)."""
    if any(e.kind == "str" for e in exprs):
        return "string"
    if at_const and wrap in ("bare", "arms"):
        return "number"
    if all(e.kind == "int" and not e.written for e in exprs):
        return "int"
    if wrap in ("obj", "arr") and at_const:
        return "number" if all(e.kind == "num" or e.written for e in exprs) else "int"
    return "number"


def arith_write(rnd: random.Random, held: str) -> str:
    """A value to write into a binding holding `held`: `0.5` only where it
    holds a `number`, a whole value where it holds an `int`."""
    if held == "string":
        return "S"
    if held == "number":
        return rnd.choice(("0.5", "0.5", "N", "I"))
    return rnd.choice(("N", "I", "1"))


def value_of(key: str) -> tuple[str, Ty, str]:
    """(Glyph expression, the type a lambda annotation writes for it, group)
    for an argument value: a row of the value tables, or an arithmetic
    expression (`arith:<text>`)."""
    if key.startswith("arith:"):
        return key[len("arith:"):].split("\x01")[0], NUMBER, "arith"
    return ALL_VALUES[key]


def value_ts(key: str) -> str:
    """The TypeScript an argument value is written as: its Glyph text, or for
    an arithmetic value carrying a `match`, the conditional it emits as."""
    if key.startswith("arith:") and "\x01" in key:
        return key.split("\x01", 1)[1]
    return value_of(key)[0]

# The `int` population carries this prelude in place of the main one. No
# literal in it meets a declared type, so a compiler that breaks the `int` and
# `number` relation (`--control g395`) still accepts the prelude and the
# projection, and the break shows as the programs' own refusals.
INT_PRELUDE = '''const N: number = num()
const I: int = one_i()
const RI: Record<int, number> = ri()
const RN: Record<number, number> = rn()

fn num() -> number {
  return extern_ts("1")
}

fn one_i() -> int {
  return extern_ts("1")
}

fn ri() -> Record<int, number> {
  return extern_ts("({})")
}

fn rn() -> Record<number, number> {
  return extern_ts("({})")
}
'''

SHAPES = ("whole", "array", "option", "nullable", "box", "thunk", "cb")
BOUNDS = ("none", "unknown", "record", "literal-set")
BOUND_TY = {"unknown": UNKNOWN, "record": REC, "literal-set": MODE, "number": NUMBER}
SITES = ("let", "const", "let-annotated", "return", "argument", "member", "match")
LET_FOLLOW = ("mut", "annotated-read", "return", "member")
MUT_VALUES = ('"d"', '"a"', "S", "M", "N")
ARRAY_MUT_VALUES = ('["d"]', '["a"]', "XS", "[M]", "[N]")


@dataclasses.dataclass
class Param:
    shape: str
    tp: str  # "T" or "U"

    def ty(self) -> Ty:
        return wrap(self.shape, Ty("param", self.tp))


@dataclasses.dataclass
class Arg:
    value: str
    form: str  # how the value is put in the slot (see render_arg)


@dataclasses.dataclass
class Program:
    seed: int
    index: int
    is_async: bool
    tps: list[str]
    bound: str
    params: list[Param]
    ret: str
    args: list[Arg]
    site: str
    follow: str
    target: Ty
    extra: str  # mut value, member name, or match arm set

    # Filled by render().
    glyph: str = ""
    projection: str = ""
    call_line: int = 0  # 0-based, in both texts
    call_col: int = 0  # 0-based column of the call's `(` in the original
    call_text: str = ""  # the call as written, `await` included
    arg_spans: list[tuple[int, int]] = dataclasses.field(default_factory=list)  # 0-based, on call_line
    needs_async: bool = False
    roles: dict[int, str] = dataclasses.field(default_factory=dict)
    proj_roles: dict[int, str] = dataclasses.field(default_factory=dict)
    population: str = "main"  # or "int" (record 254)
    # The arithmetic stream (record 259): where the expression is placed, and
    # for a whole initializer its expressions (the hovered one first) and the
    # write that follows it (`" = 0.5"`, `".n = 0.5"`, `".push(0.5)"`).
    arith: str = ""
    arith_exprs: tuple = ()
    arith_write: str = ""

    @property
    def module(self) -> str:
        return f"p{self.index:06d}"

    def signature(self) -> dict[str, str]:
        """The features a known-findings row matches on."""
        groups = sorted({value_of(a.value)[2] for a in self.args})
        sig = {
            "callee": "async" if self.is_async else "sync",
            "bound": self.bound,
            "second_param": "U: T" if "U" in self.tps else "none",
            "params": ",".join(f"{p.shape}:{p.tp}" for p in self.params),
            "return": self.ret,
            "args": ",".join(f"{a.value}@{a.form}" for a in self.args),
            "arg_groups": ",".join(groups),
            "site": self.site,
            "follow": self.follow or "none",
            "target": self.target.glyph() if self.target else "none",
            "extra": self.extra or "none",
        }
        if self.population == "int":
            # Only the `int` population carries these, so a main program's
            # signature is what it was.
            maps = any(p.shape == "rmap" for p in self.params) or self.ret.startswith("rmap:") \
                or (self.target is not None and "Record<" in self.target.glyph())
            sig["population"] = "int"
            sig["domain"] = "record" if maps else "scalar"
            if self.arith:
                sig["arith"] = self.arith
        return sig

    def signature_text(self) -> str:
        return "; ".join(f"{k}={v}" for k, v in self.signature().items())

    def digest(self) -> str:
        return hashlib.sha256(self.glyph.encode()).hexdigest()[:16]


# ---------------------------------------------------------------------------
# Generation.


def generate(seed: int, index: int) -> Program:
    rnd = random.Random(f"glyph-inference:{seed}:{index}")
    is_async = rnd.random() < 0.15
    tps = ["T", "U"] if rnd.random() < 0.12 else ["T"]
    bound = rnd.choice(BOUNDS) if rnd.random() < 0.45 else "none"

    nparams = rnd.choice((1, 2, 2, 2, 3, 3))
    params: list[Param] = []
    for i in range(nparams):
        shape = rnd.choice(SHAPES) if rnd.random() < 0.55 else "whole"
        params.append(Param(shape, "T"))
    if "U" in tps:
        if len(params) == 1:
            params.append(Param("whole", "U"))
        else:
            params[-1].tp = "U"
    ret_tp = "U" if "U" in tps and rnd.random() < 0.5 else "T"
    ret = rnd.choice(("whole",) * 6 + ("array", "array", "nullable"))

    site = rnd.choice(SITES)
    # A module `const` cannot `await`. Values a site cannot hold are re-drawn
    # (`pick_arg`), never filtered out afterwards, so every index is a program.
    module_level = site == "const"
    if module_level:
        is_async = False

    args: list[Arg] = []
    for p in params:
        args.append(pick_arg(rnd, p, allow_await=not module_level))

    target = pick_target(rnd, ret, ret_tp, args, params)
    follow = ""
    extra = ""
    if site == "let":
        follow = rnd.choice(LET_FOLLOW)
    elif site == "const":
        follow = rnd.choice(("annotated", "unannotated-read", "unannotated-let-mut"))
    if follow == "mut" or follow == "unannotated-let-mut":
        # A value of the shape the call returns, so a refusal is about the
        # type the binding took and not about the shape.
        extra = rnd.choice(ARRAY_MUT_VALUES if ret == "array" else MUT_VALUES)
    if site == "member" or follow == "member":
        extra = rnd.choice(("length", "name", "n", "length"))
    if site == "match":
        extra = match_arms(rnd, natural(args, params, ret_tp))

    prog = Program(seed, index, is_async, tps, bound, params, f"{ret}:{ret_tp}", args, site, follow, target, extra)
    render(prog)
    return prog


def generate_int(seed: int, index: int) -> Program:
    """A program of the `int` population (record 254, section 4): `int`,
    the literals `1`, `-1` and `3.0`, and a `number`, given to a whole `T`,
    an `Array<T>` or (under `T: number`, which `tsc` needs for a key) a
    `Record<T, number>`, read at an unannotated `let` or `const`, at an
    annotation, a `return` or an argument declared `int`, `number`,
    `Record<int, number>` or `Record<number, number>`."""
    # Some programs give a literal holding an integer literal to a whole `T`
    # and write `0.5` into the result (record 255). Drawn from a stream of
    # their own: about one program in eight is replaced, and the rest are as
    # before.
    lil = random.Random(f"glyph-inference-int-lil:{seed}:{index}")
    if lil.random() < 0.12:
        value = lil.choice(("lit_arr", "lit_rec"))
        follow, extra, target = (("mut-push", "push(0.5)", Ty("array", inner=NUMBER)) if value == "lit_arr"
                                 else ("mut-field", "n = 0.5", NUMBER))
        prog = Program(seed, index, False, ["T"], "none", [Param("whole", "T")], "whole:T",
                       [Arg(value, "direct")], "let", follow, target, extra, population="int")
        render(prog)
        return prog
    # Whole initializers in record 257's shapes, from a third stream of their
    # own: about one program in ten is replaced, and the rest are as before.
    shp = random.Random(f"glyph-inference-int-shape:{seed}:{index}")
    if shp.random() < 0.10:
        shape = shp.choice(sorted(INT_SHAPES))
        site = shp.choice(("let-value", "const-value"))
        if shape == "arm_block":
            # A block arm is emitted only where the `match` is the whole value
            # of a `let` (G25): a module `const` is E0300 on every build.
            site = "let-value"
        prog = Program(seed, index, False, ["T"], "none", [Param("whole", "T")], "whole:T",
                       [], site, "shape-write", NUMBER, shape, population="int")
        render(prog)
        return prog
    # Arithmetic (record 259), from a fourth stream of its own: about one
    # program in ten of those left is replaced, and the rest are as before.
    ar = random.Random(f"glyph-inference-int-arith:{seed}:{index}")
    if ar.random() < 0.10:
        return generate_arith(ar, seed, index)
    rnd = random.Random(f"glyph-inference-int:{seed}:{index}")
    bound = "number" if rnd.random() < 0.5 else "none"
    shapes = ("whole", "whole", "array", "rmap") if bound == "number" else ("whole", "whole", "array")
    params = [Param(rnd.choice(shapes), "T") for _ in range(rnd.choice((1, 2, 2, 3)))]
    args: list[Arg] = []
    for q in params:
        if q.shape == "rmap":
            args.append(Arg(rnd.choice(INT_MAPS), "direct"))
        elif q.shape == "array":
            args.append(Arg(rnd.choice(INT_SCALARS), "element"))
        else:
            args.append(Arg(rnd.choice(INT_SCALARS), "direct"))
    ret = rnd.choice(("whole", "whole", "array") + (("rmap",) if bound == "number" else ()))
    site = rnd.choice(("let", "const", "let-annotated", "return", "argument"))
    if rnd.random() < 0.15:
        # Another shape some of the time. Not a `Record` for an `Array`:
        # `tsc` takes an array where a numeric-keyed `Record` is declared,
        # which is a TypeScript structural rule, not inference.
        target = rnd.choice((INT, NUMBER) if ret == "array" else (INT, NUMBER, RMAP_INT, RMAP_NUM))
    elif ret == "rmap":
        target = rnd.choice((RMAP_INT, RMAP_NUM))
    else:
        target = wrap(ret, rnd.choice((INT, NUMBER)))
    follow = extra = ""
    # Under `T: number`, `tsc` keeps a literal argument's literal type (`g(3)`
    # is `3`) where Glyph has no numeric literal type, so a later write is a
    # disagreement about literal types, not about `int`. No write follows
    # there.
    writes = () if bound == "number" else ("mut",)
    if site == "let":
        follow = rnd.choice(("annotated-read", "return") + writes)
    elif site == "const":
        follow = rnd.choice(("annotated", "unannotated-read") + tuple(f"unannotated-let-{w}" for w in writes))
    if follow in ("mut", "unannotated-let-mut"):
        # A whole value only: a non-whole literal into an `int` is G752,
        # which is not an inference rule and is pinned by unit tests.
        extra = rnd.choice({"whole": ("N", "I", "1"), "array": ("[N]", "[I]", "[1]"),
                            "rmap": ("RI", "RN")}[ret])
    prog = Program(seed, index, False, ["T"], bound, params, f"{ret}:T", args, site, follow, target, extra,
                   population="int")
    render(prog)
    return prog


def generate_arith(rnd: random.Random, seed: int, index: int) -> Program:
    """A program of the `int` population's arithmetic stream (record 259,
    section 8)."""
    place = rnd.choice(ARITH_PLACES)
    if place == "init":
        shape_of = rnd.choice(ARITH_WRAPS)
        site = "arith-let" if shape_of == "block" else rnd.choice(("arith-let", "arith-const"))
        first = gen_arith(rnd, rnd.choice((1, 2)), True)
        while shape_of == "block" and first.text[0] in "-(":
            # A block's tail on its own line must not read as a
            # continuation of the line before it (`let _z = 1` then `-I`).
            first = gen_arith(rnd, rnd.choice((1, 2)), True)
        exprs = [first]
        if shape_of in ("arms", "block"):
            # The other arm is a string exactly when the first is, so the
            # join is one `tsc` and Glyph both decide.
            while True:
                other = gen_arith(rnd, rnd.choice((1, 2)), True)
                if (other.kind == "str") == (first.kind == "str"):
                    break
            # A block arm is written second, so the first line holds the
            # other arm, which is where hover is asked.
            exprs = [other, first] if shape_of == "block" else [first, other]
        held = arith_at_binding(exprs, site == "arith-const", shape_of)
        value = arith_write(rnd, held)
        write = {"bare": f" = {value}", "obj": f".n = {value}", "arr": f".push({value})",
                 "arms": f" = {value}", "block": f" = {value}"}[shape_of]
        prog = Program(seed, index, False, ["T"], "none", [Param("whole", "T")], "whole:T", [], site,
                       "arith-write", NUMBER, "", population="int", arith=f"init-{shape_of}",
                       arith_exprs=tuple(exprs), arith_write=write)
        render(prog)
        return prog
    if place == "array-match":
        # A `match` of two numeric expressions inside an array literal given
        # to `Array<T>` under `T: number`, where a bound keeps a literal and
        # not an operator's result (G761, record 261).
        first, other = gen_arith(rnd, rnd.choice((1, 2)), False), gen_arith(rnd, rnd.choice((1, 2)), False)
        held = arith_at_binding([first, other], False, "arms")
        glyph = f"match I > 0 {{ true => {first.text}, false => {other.text}, }}"
        ts = f"(I > 0 ? {first.text} : {other.text})"
        site = rnd.choice(("let", "const", "let-annotated", "return", "argument"))
        follow = extra = ""
        if site == "let":
            follow = rnd.choice(("annotated-read", "return", "mut"))
        elif site == "const":
            follow = rnd.choice(("annotated", "unannotated-read", "unannotated-let-mut"))
        if follow in ("mut", "unannotated-let-mut"):
            extra = "[" + arith_write(rnd, held) + "]"
        t = {"number": NUMBER, "int": INT}[held] if rnd.random() < 0.6 else rnd.choice((INT, NUMBER))
        prog = Program(seed, index, False, ["T"], "number", [Param("array", "T")], "array:T",
                       [Arg("arith:" + glyph + "\x01" + ts, "element")], site, follow, Ty("array", inner=t), extra,
                       population="int", arith=place)
        render(prog)
        return prog
    numeric = place == "key" or (place in ("whole", "array") and rnd.random() < 0.5)
    bound = "number" if place == "key" or (numeric and rnd.random() < 0.6) else "none"
    expr = gen_arith(rnd, rnd.choice((1, 2)), not numeric and bound == "none")
    shape, form, ret = {"whole": ("whole", "direct", "whole"), "array": ("array", "element", "array"),
                        "key": ("whole", "direct", "rmap"), "lambda": ("thunk", "lambda", "whole")}[place]
    held = arith_at_binding([expr], False, "bare")
    base = {"string": STRING, "number": NUMBER, "int": INT}[held]
    if ret == "rmap":
        target = rnd.choice((RMAP_INT, RMAP_NUM))
    else:
        # The type the binding holds most of the time; another of `int`,
        # `number` and `string` (an annotated `string` and `takes(x:
        # string)` among them) otherwise.
        t = base if rnd.random() < 0.6 else rnd.choice((INT, NUMBER, STRING))
        target = wrap(ret, t)
    site = rnd.choice(("let", "const", "let-annotated", "return", "argument"))
    follow = extra = ""
    if site == "let":
        follow = rnd.choice(("annotated-read", "return", "mut"))
    elif site == "const":
        follow = rnd.choice(("annotated", "unannotated-read", "unannotated-let-mut"))
    if follow in ("mut", "unannotated-let-mut"):
        if ret == "rmap":
            extra = rnd.choice(("RI", "RN"))
        else:
            # A `let` reading an unannotated `const` widens a whole `int`.
            v = arith_write(rnd, "number" if site == "const" and ret == "whole" and held == "int" else held)
            extra = f"[{v}]" if ret == "array" else v
    prog = Program(seed, index, False, ["T"], bound, [Param(shape, "T")], f"{ret}:T",
                   [Arg("arith:" + expr.text, form)], site, follow, target, extra, population="int",
                   arith=place)
    render(prog)
    return prog


def arith_value(prog: Program) -> tuple[list[str], str, str, int]:
    """A whole initializer of the arithmetic stream: (its Glyph lines, its
    TypeScript, the hovered expression, the column offset of its outermost
    operator within the first line's value)."""
    wrap = prog.arith.removeprefix("init-")
    e = [x.text for x in prog.arith_exprs]
    first = prog.arith_exprs[0]
    if wrap == "bare":
        return [e[0]], e[0], e[0], first.op_at
    if wrap == "obj":
        return [f"{{ n: {e[0]}, }}"], f"{{ n: {e[0]} }}", e[0], len("{ n: ") + first.op_at
    if wrap == "arr":
        return [f"[{e[0]}]"], f"[{e[0]}]", e[0], 1 + first.op_at
    if wrap == "arms":
        head = "match I > 0 { true => "
        return ([f"{head}{e[0]}, false => {e[1]}, }}"], f"(I > 0 ? {e[0]} : {e[1]})", e[0],
                len(head) + first.op_at)
    head = "match I > 0 { false => "
    return ([f"{head}{e[0]},", "    true => {", "      let _z = 1", f"      {e[1]}", "    },", "  }"],
            f"(I > 0 ? {e[1]} : {e[0]})", e[0], len(head) + first.op_at)


def generator(population: str):
    return generate_int if population == "int" else generate


def prelude_of(prog: Program) -> str:
    if prog.arith:
        return INT_PRELUDE + ARITH_PRELUDE
    return INT_PRELUDE if prog.population == "int" else PRELUDE


def match_arms(rnd: random.Random, nat: Ty) -> str:
    """Arms that fit the type the call most likely returns, most of the time,
    so a `match` probes what the call binds rather than the arm patterns."""
    if rnd.random() < 0.85:
        if nat in (MODE, OTHER, STRING, SEED_T, LOOSE) or nat.kind == "lit":
            names = {"Mode": "a,b", "Other": "x,y"}.get(nat.name, "a,b")
            return rnd.choice((names, names + ",else", "a,c,else", "a,b,c", "a,b,c,else"))
        if nat == SHAPE:
            return "Circle,Empty"
        if nat == BOOL:
            return "true,false"
        if nat == NUMBER:
            return "1,else"
    return rnd.choice(("a,b", "a,b,else", "a,c,else", "a,b,c", "Circle,Empty", "true,false", "1,else"))


def pick_arg(rnd: random.Random, p: Param, allow_await: bool) -> Arg:
    while True:
        value = rnd.choice(VALUE_KINDS)
        group = VALUES[value][2]
        if group == "await" and not allow_await:
            continue
        if p.shape == "whole":
            form = "direct"
        elif value == "any" and rnd.random() < 0.5:
            # An undecided value standing for the whole slot (G676). Only
            # `any` fits every slot; `any[]` stands for an array slot below,
            # and a `typeof` (a `string`) only for a whole one.
            form = "direct"
        elif p.shape == "array":
            fits = group == "array" or value == "any_arr"
            form = "direct" if fits and rnd.random() < 0.5 else "element"
        elif p.shape == "option":
            form = "some"
        elif p.shape == "nullable":
            form = "direct"
        elif p.shape == "box":
            form = "field"
        elif p.shape == "thunk":
            form = rnd.choice(("lambda", "lambda", "annotated-lambda", "async-lambda"))
        else:  # cb
            form = rnd.choice(("callback", "annotated-callback", "annotated-callback"))
        if group == "await" and form in ("lambda", "annotated-lambda", "callback", "annotated-callback"):
            continue
        if form == "async-lambda" and not allow_await:
            continue
        return Arg(value, form)


def natural(args: list[Arg], params: list[Param], tp: str) -> Ty:
    """The type of the first argument that reaches parameter `tp` covariantly,
    as an annotation would name it."""
    for a, p in zip(args, params):
        if p.tp != tp or p.shape == "cb":
            continue
        t = VALUES[a.value][1]
        if a.form == "direct" and p.shape == "array" and t.kind == "array":
            return t.inner
        return t
    for a, p in zip(args, params):
        if p.tp == tp:
            return VALUES[a.value][1]
    return STRING


def pick_target(rnd: random.Random, ret: str, ret_tp: str, args: list[Arg], params: list[Param]) -> Ty:
    pool = [STRING, NUMBER, UNKNOWN, MODE, OTHER, REC, SHAPE, BOOL, Ty("lit", '"a"')]
    base = natural(args, params, ret_tp) if rnd.random() < 0.75 else rnd.choice(pool)
    # A written literal is also declared as its own literal type some of the
    # time (`let x: "a" = g("a")`, `-> Array<"c">`), which is where a binding
    # that kept or widened the literal shows (G658, G660, G721).
    lits = [VALUES[a.value][0] for a, p in zip(args, params) if p.tp == ret_tp and a.value in ("lit_a", "lit_c")]
    if lits and rnd.random() < 0.3:
        base = Ty("lit", lits[0])
    if base.kind == "array" and ret == "array" and rnd.random() < 0.5:
        base = base.inner
    return wrap(ret, base) if ret != "whole" else base


# ---------------------------------------------------------------------------
# Rendering. The original and the projection are rendered line by line from
# the same plan, so a line index means the same thing in both.


def render_arg(a: Arg, p: Param) -> str:
    expr, annot, _ = value_of(a.value)
    f = a.form
    if f == "direct":
        return expr
    if f == "element":
        return f"[{expr}]"
    if f == "some":
        return f"Some({expr})"
    if f == "field":
        return f"{{ v: {expr}, }}"
    if f == "lambda":
        return f"fn() {{ {expr} }}"
    if f == "annotated-lambda":
        return f"fn() -> {annot.glyph()} {{ {expr} }}"
    if f == "async-lambda":
        return f"async fn() {{ {expr} }}"
    if f == "callback":
        return "fn(x) { }"
    if f == "annotated-callback":
        return f"fn(x: {annot.glyph()}) {{ }}"
    raise ValueError(f)


def generic_signature_ts(prog: Program) -> str:
    tps = []
    for tp in prog.tps:
        if tp == "T" and prog.bound != "none":
            tps.append(f"T extends {BOUND_TY[prog.bound].ts()}")
        elif tp == "U":
            tps.append("U extends T")
        else:
            tps.append(tp)
    ps = ", ".join(f"p{i}: {p.ty().ts()}" for i, p in enumerate(prog.params))
    shape, tp = prog.ret.split(":")
    r = wrap(shape, Ty("param", tp)).ts()
    if prog.is_async:
        r = f"Promise<{r}>"
    return f"<{', '.join(tps)}>({ps}) => {r}"


def render(prog: Program) -> None:
    shape, ret_tp = prog.ret.split(":")
    ret_ty = wrap(shape, Ty("param", ret_tp))

    def gen_decl(opaque: bool) -> list[str]:
        if opaque:
            impl = "(async (...a: any[]) => a[0])" if prog.is_async else "((...a: any[]) => a[0])"
            return [
                f'type GFn = extern_ts("{esc(generic_signature_ts(prog))}")',
                f'const g: GFn = extern_ts("{esc(impl)}")',
                "",
            ]
        tps = []
        for tp in prog.tps:
            if tp == "T" and prog.bound != "none":
                tps.append(f"T: {BOUND_TY[prog.bound].glyph()}")
            elif tp == "U":
                tps.append("U: T")
            else:
                tps.append(tp)
        ps = ", ".join(f"p{i}: {p.ty().glyph()}" for i, p in enumerate(prog.params))
        kw = "async fn" if prog.is_async else "fn"
        return [
            f"{kw} g<{', '.join(tps)}>({ps}) -> {ret_ty.glyph()} {{",
            '  return extern_ts("undefined as any")',
            "}",
        ]

    def ty_at_site(t: Ty, opaque: bool) -> str:
        return f'extern_ts("{esc(t.ts())}")' if opaque else t.glyph()

    def takes_decl(opaque: bool) -> list[str]:
        if opaque:
            return [
                f'type TakesFn = extern_ts("{esc(f"(x: {prog.target.ts()}) => void")}")',
                'const takes: TakesFn = extern_ts("((x: any) => {})")',
                "",
            ]
        return [f"fn takes(x: {prog.target.glyph()}) -> void {{", "}", ""]

    args = ", ".join(render_arg(a, p) for a, p in zip(prog.args, prog.params))
    call = f"g({args})"
    if prog.is_async:
        call = f"await {call}"
    needs_async = prog.is_async or any(value_of(a.value)[2] == "await" or a.form == "async-lambda" for a in prog.args)
    fkw = "pub async fn" if needs_async else "pub fn"

    def body(opaque: bool) -> tuple[list[str], list[str], dict[int, str]]:
        """-> (module-level lines, site function lines, line roles relative
        to the site function's first line, negative for module-level)."""
        T = lambda t: ty_at_site(t, opaque)  # noqa: E731
        top: list[str] = []
        fn: list[str] = []
        roles: dict[int, str] = {}
        site, follow, extra = prog.site, prog.follow, prog.extra
        if site in ("arith-let", "arith-const"):
            vlines, ts_value, _, _ = arith_value(prog)
            if opaque:
                vlines = [f'extern_ts("{esc(ts_value)}")']
            if site == "arith-const":
                top.append(f"const K = {vlines[0]}")
                top += vlines[1:]
                roles[-1] = "call"
                fn.append(f"{fkw} site() -> void {{")
                fn.append("  let j = K")
            else:
                fn.append(f"{fkw} site() -> void {{")
                fn.append(f"  let j = {vlines[0]}")
                roles[1] = "call"
                fn += vlines[1:]
            fn.append(f"  mut j{prog.arith_write}")
            roles[len(fn) - 1] = "follow"
            fn.append("}")
            return top, fn, roles
        if site in ("let-value", "const-value"):
            vlines, ts_value, write, _ = INT_SHAPES[extra]
            if opaque:
                vlines = [f'extern_ts("{esc(ts_value)}")']
            if site == "const-value":
                top.append(f"const K = {vlines[0]}")
                top += vlines[1:]
                roles[-1] = "call"
                fn.append(f"{fkw} site() -> void {{")
                fn.append("  let j = K")
            else:
                fn.append(f"{fkw} site() -> void {{")
                fn.append(f"  let j = {vlines[0]}")
                roles[1] = "call"
                fn += [f"  {l}" if not l.startswith("  ") else l for l in vlines[1:]]
            fn.append(f"  mut j.{write}")
            roles[len(fn) - 1] = "follow"
            fn.append("}")
            return top, fn, roles
        if site == "const":
            if follow == "annotated":
                top.append(f"const K: {T(prog.target)} = {call}")
            else:
                top.append(f"const K = {call}")
            roles[-1] = "call"
            fn.append(f"{fkw} site() -> void {{")
            if follow == "annotated":
                fn.append("  let _k = K")
            elif follow == "unannotated-read":
                fn.append(f"  let _k: {T(prog.target)} = K")
                roles[1] = "follow"
            else:
                fn.append("  let k = K")
                fn.append(f"  mut k = {extra}")
                roles[2] = "follow"
            fn.append("}")
            return top, fn, roles
        ret = "void"
        if site == "return" or follow == "return":
            ret = T(prog.target)
        fn.append(f"{fkw} site() -> {ret} {{")
        if site == "let":
            fn.append(f"  let j = {call}")
            roles[1] = "call"
            if follow == "mut":
                fn.append(f"  mut j = {extra}")
            elif follow in ("mut-push", "mut-field"):
                fn.append(f"  mut j.{extra}")
            elif follow == "annotated-read":
                fn.append(f"  let _k: {T(prog.target)} = j")
            elif follow == "return":
                fn.append("  return j")
            else:
                fn.append(f"  let _n = j.{extra}")
            roles[2] = "follow"
        elif site == "let-annotated":
            fn.append(f"  let _x: {T(prog.target)} = {call}")
            roles[1] = "call"
        elif site == "return":
            fn.append(f"  return {call}")
            roles[1] = "call"
        elif site == "argument":
            fn.append(f"  takes({call})")
            roles[1] = "call"
        elif site == "member":
            fn.append(f"  let _n = {call}.{extra}")
            roles[1] = "call"
        elif site == "match":
            fn.append(f"  let _r = match {call} {{")
            roles[1] = "call"
            arms = extra.split(",")
            if opaque and "else" not in arms:
                arms = arms + ["else"]
            for i, arm in enumerate(arms):
                pat = {
                    "Circle": "Circle(k)",
                    "Empty": "Empty",
                    "true": "true",
                    "false": "false",
                    "1": "1",
                    "else": "else",
                }.get(arm, f'"{arm}"')
                fn.append(f"    {pat} => {i},")
                roles[len(fn) - 1] = "arm"
            fn.append("  }")
        fn.append("}")
        return top, fn, roles

    def assemble(opaque: bool) -> tuple[str, int, dict[int, str]]:
        lines = [f"module {prog.module}", ""]
        lines += prelude_of(prog).rstrip("\n").split("\n")
        lines.append("")
        # The generic and `takes` take the same number of lines in both
        # renderings, so the site lines line up.
        decl = gen_decl(opaque)
        lines += decl
        lines.append("")
        if prog.site == "argument":
            lines += takes_decl(opaque)
        else:
            lines += ["", "", ""]
        top, fn, rel = body(opaque)
        roles: dict[int, str] = {}
        for k, v in rel.items():
            if k < 0:
                roles[len(lines) + (-k - 1)] = v
        # One line for a module-level `const`, or a blank one in its place.
        lines += top if top else [""]
        lines.append("")
        start = len(lines)
        for k, v in rel.items():
            if k >= 0:
                roles[start + k] = v
        lines += fn
        call_line = next(i for i, v in roles.items() if v == "call")
        return "\n".join(lines) + "\n", call_line, roles

    prog.glyph, prog.call_line, prog.roles = assemble(False)
    prog.projection, proj_call_line, prog.proj_roles = assemble(True)
    assert proj_call_line == prog.call_line, "the two renderings drifted apart"
    # Hover is asked at the call's `(`: the call expression is the narrowest
    # span there (the callee name and the arguments do not cover it). The
    # callee is the first `g(` not preceded by an identifier character, so
    # not the tail of `loose_arr(` or a lambda's text.
    line = prog.glyph.split("\n")[prog.call_line]
    if prog.site in ("arith-let", "arith-const"):
        # No call: hover and the probe read the first expression, at its
        # outermost operator, whose span is the narrowest one there.
        vlines, _, hovered, at = arith_value(prog)
        prog.call_col = line.index(vlines[0]) + at
        prog.call_text = hovered
        prog.needs_async = needs_async
        return
    m = re.search(r"(?<![A-Za-z0-9_])g\(", line)
    assert m, line
    prog.call_col = m.start() + 1
    prog.call_text = call
    if prog.site in ("let-value", "const-value"):
        # The value has no outer call: hover and the probe read its first
        # `g(..)`, written out to its closing parenthesis.
        depth, i = 0, m.start() + 1
        while i < len(line):
            depth += {"(": 1, ")": -1}.get(line[i], 0)
            i += 1
            if depth == 0:
                break
        prog.call_text = line[m.start():i]
    at = prog.call_col + 1
    for a, q in zip(prog.args, prog.params):
        text = render_arg(a, q)
        start = line.index(text, at)
        prog.arg_spans.append((start, start + len(text)))
        at = start + len(text)
    prog.needs_async = needs_async


# ---------------------------------------------------------------------------
# The plain-TypeScript rendering: each program as an engineer would write it
# in TypeScript, from the same plan, without Glyph's emitter in the way.
# Long runs compare `tsc`'s verdict on it with its verdict on the projection
# for every program Glyph refuses (record 237, choice 1), so a projection
# whose verdict depends on the refused population shows up as a harness
# fault.

PRELUDE_TS = """type Mode = "a" | "b";
type Other = "x" | "y";
type Rec = { name: string; n: number };
type Shape = { tag: "Circle"; value: number } | { tag: "Empty" };
function Circle(value: number): Shape { return { tag: "Circle", value }; }
type Box<T> = { v: T };
type Option<T> = { tag: "Some"; value: T } | { tag: "None" };
function Some<T>(value: T): Option<T> { return { tag: "Some", value }; }
type Loose = any;
type LooseArr = any[];
const SEED: string = "q";
type Seed = typeof SEED;
const S: string = "s";
const N: number = 1;
function mode_a(): Mode { return "a"; }
function other_x(): Other { return "x"; }
function yes(): boolean { return true; }
const B: boolean = yes();
const U: unknown = 1;
const M: Mode = mode_a();
const O: Other = other_x();
const R: Rec = { name: "r", n: 1 };
const SH: Shape = Circle(1);
const XS: Array<string> = ["a", "b"];
const SD: Seed = SEED;
function loose(): Loose { return 1; }
function loose_arr(): LooseArr { return [1]; }
async function af(): Promise<string> { return "s"; }
async function am(): Promise<Mode> { return "a"; }
function jn<T>(a: T, b: T): T { return a; }
"""

INT_PRELUDE_TS = """function num(): number { return 1; }
const N: number = num();
function one_i(): number { return 1; }
const I: number = one_i();
function ri(): Record<number, number> { return {}; }
function rn(): Record<number, number> { return {}; }
const RI: Record<number, number> = ri();
const RN: Record<number, number> = rn();
"""


def render_arg_ts(a: Arg) -> str:
    _, annot, _ = value_of(a.value)
    expr = value_ts(a.value)
    f = a.form
    if f == "direct":
        return expr
    if f == "element":
        return f"[{expr}]"
    if f == "some":
        return f"Some({expr})"
    if f == "field":
        return f"{{ v: {expr} }}"
    if f == "lambda":
        return f"() => {{ return {expr}; }}"
    if f == "annotated-lambda":
        return f"(): {annot.ts()} => {{ return {expr}; }}"
    if f == "async-lambda":
        return f"async () => {{ return {expr}; }}"
    if f == "callback":
        return "(x) => { }"
    if f == "annotated-callback":
        return f"(x: {annot.ts()}) => {{ }}"
    raise ValueError(f)


def render_plain_ts(prog: Program) -> str:
    shape, ret_tp = prog.ret.split(":")
    ret_ty = wrap(shape, Ty("param", ret_tp)).ts()
    tps = []
    for tp in prog.tps:
        if tp == "T" and prog.bound != "none":
            tps.append(f"T extends {BOUND_TY[prog.bound].ts()}")
        elif tp == "U":
            tps.append("U extends T")
        else:
            tps.append(tp)
    ps = ", ".join(f"p{i}: {p.ty().ts()}" for i, p in enumerate(prog.params))
    kw = "async function" if prog.is_async else "function"
    r = f"Promise<{ret_ty}>" if prog.is_async else ret_ty
    prelude_ts = INT_PRELUDE_TS if prog.population == "int" else PRELUDE_TS
    if prog.arith:
        prelude_ts += ARITH_PRELUDE_TS
    out = [prelude_ts, f"{kw} g<{', '.join(tps)}>({ps}): {r} {{ return undefined as any; }}"]
    t = prog.target.ts() if prog.target else "void"
    if prog.site == "argument":
        out.append(f"function takes(x: {t}): void {{ }}")
    call = "g(" + ", ".join(render_arg_ts(a) for a in prog.args) + ")"
    if prog.is_async:
        call = f"(await {call})"
    needs_async = prog.is_async or any(value_of(a.value)[2] == "await" or a.form == "async-lambda" for a in prog.args)
    site, follow, extra = prog.site, prog.follow, prog.extra
    fkw = "export async function" if needs_async else "export function"
    if site in ("arith-let", "arith-const"):
        _, ts_value, _, _ = arith_value(prog)
        write = f"j{prog.arith_write};"
        if site == "arith-const":
            out.append(f"const K = {ts_value};")
            out.append(f"{fkw} site(): void {{\n  let j = K;\n  {write}\n}}")
        else:
            out.append(f"{fkw} site(): void {{\n  let j = {ts_value};\n  {write}\n}}")
        return "\n".join(out) + "\n"
    if site in ("let-value", "const-value"):
        _, ts_value, _, ts_write = INT_SHAPES[extra]
        if site == "const-value":
            out.append(f"const K = {ts_value};")
            out.append(f"{fkw} site(): void {{\n  let j = K;\n  j.{ts_write};\n}}")
        else:
            out.append(f"{fkw} site(): void {{\n  let j = {ts_value};\n  j.{ts_write};\n}}")
        return "\n".join(out) + "\n"

    def wrapret(x: str) -> str:
        return f"Promise<{x}>" if needs_async else x

    if site == "const":
        out.append(f"const K: {t} = {call};" if follow == "annotated" else f"const K = {call};")
        body = {
            "annotated": ["let _k = K;"],
            "unannotated-read": [f"let _k: {t} = K;"],
        }.get(follow, ["let k = K;", f"k = {extra};"])
        out.append(f"{fkw} site(): {wrapret('void')} {{\n  " + "\n  ".join(body) + "\n}")
        return "\n".join(out) + "\n"
    ret = t if (site == "return" or follow == "return") else "void"
    body = []
    if site == "let":
        body.append(f"let j = {call};")
        body.append({
            "mut": f"j = {extra};",
            "mut-push": f"j.{extra};",
            "mut-field": f"j.{extra};",
            "annotated-read": f"let _k: {t} = j;",
            "return": "return j;",
        }.get(follow, f"let _n = j.{extra};"))
    elif site == "let-annotated":
        body.append(f"let _x: {t} = {call};")
    elif site == "return":
        body.append(f"return {call};")
    elif site == "argument":
        body.append(f"takes({call});")
    elif site == "member":
        body.append(f"let _n = {call}.{extra};")
    elif site == "match":
        arms = extra.split(",")
        body.append(f"const __m = {call};")
        if "Circle" in arms or "Empty" in arms:
            body.append("switch (__m.tag) {")
        else:
            body.append("switch (__m) {")
        for i, arm in enumerate(arms):
            if arm == "else":
                body.append("  default: break;")
            elif arm == "Circle":
                body.append('  case "Circle": { const _k = __m.value; break; }')
            elif arm == "Empty":
                body.append('  case "Empty": break;')
            elif arm in ("true", "false", "1"):
                body.append(f"  case {arm}: break;")
            else:
                body.append(f'  case "{arm}": break;')
        body.append("}")
    out.append(f"{fkw} site(): {wrapret(ret)} {{\n  " + "\n  ".join(body) + "\n}")
    return "\n".join(out) + "\n"


TSCONFIG_PLAIN = {
    "compilerOptions": {
        "strict": True, "noEmit": True, "target": "es2022", "lib": ["es2022"],
        "module": "esnext", "moduleResolution": "bundler", "moduleDetection": "force",
        "skipLibCheck": True, "types": [], "noUnusedLocals": False,
    },
    "include": ["*.ts"],
}

TSC_LINE = re.compile(r"^(?P<file>[^(\s]+)\((?P<line>\d+),(?P<col>\d+)\): error (?P<code>TS\d+): (?P<msg>.*)$")


def plain_tsc(progs: list[Program], work: pathlib.Path) -> dict[str, list[Diag]]:
    """`tsc --strict` on the plain-TypeScript rendering of each program."""
    d = work / "plain"
    if d.exists():
        shutil.rmtree(d)
    d.mkdir(parents=True)
    (d / "tsconfig.json").write_text(json.dumps(TSCONFIG_PLAIN))
    for p in progs:
        (d / f"{p.module}.ts").write_text(render_plain_ts(p))
    r = subprocess.run(["tsc", "-p", str(d / "tsconfig.json")], capture_output=True, text=True, cwd=d)
    out: dict[str, list[Diag]] = {p.module: [] for p in progs}
    for line in r.stdout.splitlines():
        m = TSC_LINE.match(line.strip())
        if m:
            mod = pathlib.Path(m["file"]).stem
            out.setdefault(mod, []).append(Diag(m["code"], "tsc", int(m["line"]), int(m["col"]), m["msg"]))
    return out


def esc(s: str) -> str:
    return s.replace("\\", "\\\\").replace('"', '\\"')


# ---------------------------------------------------------------------------
# Running the compiler.


@dataclasses.dataclass
class Diag:
    code: str
    stage: str
    line: int  # 1-based
    col: int  # 1-based
    message: str
    note: str = ""  # the diagnostic's note, which an allowlist row's `in_note` reads


@dataclasses.dataclass
class Verdict:
    glyph: list[Diag] = dataclasses.field(default_factory=list)
    tsc: list[Diag] = dataclasses.field(default_factory=list)  # from the real emission or the projection
    tsc_source: str = ""  # "emitted" or "projection"
    proj_glyph: list[Diag] = dataclasses.field(default_factory=list)  # must stay empty
    proj_tsc: list[Diag] = dataclasses.field(default_factory=list)
    emitted_tsc: list[Diag] | None = None
    hover: str | None = None
    hover_asked: bool = False
    # Whether Glyph's type for the call is `tsc`'s (choice 3 of record 237):
    # None when not asked, else the probe's verdict and what it saw.
    binding_matches: bool | None = None
    binding_probe: str = ""
    probe_relation: str | None = None  # equal, tsc-wider, glyph-wider, different
    probe_tsc_type: str | None = None
    # `tsc`'s type for the call, read without the hover (record 251): asked
    # only for a refused `match` whose hover is undecided.
    call_tsc_type: str | None = None
    plain_tsc: list[Diag] | None = None


def write_project(d: pathlib.Path, files: dict[str, str]) -> None:
    if d.exists():
        shutil.rmtree(d)
    (d / "src").mkdir(parents=True)
    (d / "package.json").write_text('{ "name": "inference-fuzz", "private": true, "type": "module", "glyph": {} }\n')
    for name, text in files.items():
        (d / "src" / f"{name}.glyph").write_text(text)


def run_check(glyph: pathlib.Path, d: pathlib.Path, tsc: bool) -> dict:
    cmd = [str(glyph), "check", "--json", "--no-test"]
    if not tsc:
        cmd.append("--no-tsc")
    cmd.append(".")
    r = subprocess.run(cmd, capture_output=True, text=True, cwd=d)
    try:
        return json.loads(r.stdout)
    except json.JSONDecodeError:
        raise SystemExit(
            f"glyph check did not answer JSON (exit {r.returncode}) in {d}:\n{r.stdout[-2000:]}\n{r.stderr[-2000:]}"
        )


def errors_by_module(report: dict) -> dict[str, list[Diag]]:
    out: dict[str, list[Diag]] = {}
    for x in report.get("diagnostics", []):
        if x.get("severity") != "error":
            continue
        mod = x.get("module") or pathlib.Path(x.get("file") or "?").stem
        start = (x.get("range") or {}).get("start") or {}
        d = Diag(x.get("code") or "?", x.get("stage") or "?", start.get("line", 0), start.get("col", 0), x.get("message") or "",
                 x.get("note") or "")
        # `tsc` reports some errors twice (once per program it is part of);
        # one copy is the fact.
        if d not in out.setdefault(mod, []):
            out[mod].append(d)
    return out


def check_batch(glyph: pathlib.Path, progs: list[Program], work: pathlib.Path,
                cross_check: bool = False) -> dict[str, Verdict]:
    verdicts = {p.module: Verdict() for p in progs}
    by_mod = {p.module: p for p in progs}

    # 1. Glyph's own verdict on every original.
    a = work / "orig"
    write_project(a, {p.module: p.glyph for p in progs})
    for mod, diags in errors_by_module(run_check(glyph, a, tsc=False)).items():
        if mod in verdicts:
            verdicts[mod].glyph = diags

    # 2. tsc on every projection. A projection Glyph refuses is a harness
    # fault; it is reported and taken out so the rest still reach tsc.
    pending = dict((p.module, p.projection) for p in progs)
    b = work / "proj"
    for _ in range(3):
        if not pending:
            break
        write_project(b, pending)
        report = run_check(glyph, b, tsc=True)
        errs = errors_by_module(report)
        bad = {m for m, ds in errs.items() if any(d.stage != "tsc" for d in ds)}
        if bad:
            for m in bad:
                verdicts[m].proj_glyph = errs[m]
                pending.pop(m, None)
            continue
        for m in pending:
            verdicts[m].proj_tsc = errs.get(m, [])
        break

    # 3. tsc on the real emission of every original Glyph accepts.
    accepted = {m: by_mod[m].glyph for m, v in verdicts.items() if not v.glyph}
    if accepted:
        c = work / "emit"
        write_project(c, accepted)
        errs = errors_by_module(run_check(glyph, c, tsc=True))
        for m in accepted:
            ds = errs.get(m, [])
            if any(d.stage != "tsc" for d in ds):
                # Glyph refused under the full check what it accepted under
                # --no-tsc: report it as Glyph's refusal.
                verdicts[m].glyph = [d for d in ds if d.stage != "tsc"]
                continue
            verdicts[m].emitted_tsc = ds

    for m, v in verdicts.items():
        if v.emitted_tsc is not None:
            v.tsc, v.tsc_source = v.emitted_tsc, "emitted"
        else:
            v.tsc, v.tsc_source = v.proj_tsc, "projection"

    # 4. Hover on the generic call, for every program Glyph passes and tsc
    # refuses.
    # Each program is asked about in a project of its own: a query analyses
    # the whole project it is pointed at, and one module is all it needs.
    for m, v in verdicts.items():
        if bool(v.glyph) != bool(v.tsc):
            p = by_mod[m]
            h = work / "hover" / m
            write_project(h, {m: p.glyph})
            r = subprocess.run(
                [
                    str(glyph), "query", "--root", str(h), "hover",
                    "--path", f"src/{m}.glyph",
                    "--line", str(p.call_line), "--character", str(p.call_col),
                ],
                capture_output=True, text=True,
            )
            v.hover_asked = True
            try:
                v.hover = json.loads(r.stdout)
            except json.JSONDecodeError:
                v.hover = None

    # 5. For every program where the two disagree, whether the type Glyph
    # holds for the call (hover) is the one `tsc` infers. It decides whether
    # an allowlisted E0200 or E0218 is Glyph's own rule (record 237, choice
    # 3), and it is the first split when a finding is assigned a gap (record
    # 238, section d). `tsc`'s type is read off its checker at the call where
    # the call stands in the projection (G848).
    probes = {}
    for m, v in verdicts.items():
        if bool(v.glyph) != bool(v.tsc):
            p = by_mod[m]
            req = binding_request(p, v.hover)
            if isinstance(req, str):
                v.binding_matches = False
                v.binding_probe = req
            else:
                probes[m] = req
    if probes:
        for m, r in read_bindings(glyph, work / "probe", probes).items():
            v = verdicts[m]
            if "problem" in r:
                v.binding_matches = False
                v.binding_probe = r["problem"]
                continue
            v.probe_relation, v.probe_tsc_type = binding_relation(r)
            v.binding_matches = v.probe_relation == "equal"
            v.binding_probe = (
                "same type" if v.binding_matches
                else f"{v.probe_relation}: Glyph {json.dumps(v.hover)}, tsc {json.dumps(v.probe_tsc_type)}"
            )

    # 5b. For a refused `match` whose hover on the call is undecided, `tsc`'s
    # own type for the call (record 251), read off the checker where the
    # call stands, as step 5 reads it (G848). It decides whether E0218 over
    # an undecided scrutinee is D9's rule judging a value the arms do not
    # cover. A read the audit refuses leaves the type unknown.
    never_probes = {}
    for m, v in verdicts.items():
        p = by_mod[m]
        if p.site == "match" and v.hover_asked and undecided(v.hover) and any(d.code == "E0218" for d in v.glyph):
            req = binding_request(p, None, compare=False)
            if not isinstance(req, str):
                never_probes[m] = req
    if never_probes:
        for m, r in read_bindings(glyph, work / "never", never_probes).items():
            if "problem" not in r:
                verdicts[m].call_tsc_type = "any" if r["any"] else r["tsc"]

    # 6. Long runs: tsc on the plain-TypeScript rendering of each program
    # Glyph refuses, to hold the projection to it.
    if cross_check:
        refused = [by_mod[m] for m, v in verdicts.items() if v.glyph]
        if refused:
            plain = plain_tsc(refused, work)
            for p in refused:
                verdicts[p.module].plain_tsc = plain.get(p.module, [])
    return verdicts


def display_to_ts(h: str) -> str | None:
    """A type as hover prints it, written as TypeScript, or None when it is
    not one the probe can write (undecided, the callee's own parameter, a
    function type)."""
    if undecided(h) or leaked(h) or "fn(" in h or "\n" in h:
        return None
    t = re.sub(r"\bbool\b", "boolean", h)
    # `int` is a `number` to `tsc` (D31); `widened` already reads `tsc`'s
    # `1` as `number`, so the two compare equal (record 254, section 4).
    t = re.sub(r"\bint\b", "number", t)
    while (m := re.search(r"\bNullable<", t)):
        i, depth = m.end(), 1
        while depth and i < len(t):
            depth += {"<": 1, ">": -1}.get(t[i], 0)
            i += 1
        t = t[: m.start()] + f"({t[m.end(): i - 1]} | null)" + t[i:]
    return t


# `tsc`'s binding for a call, read off its own checker (G848). Both readers
# use it: the binding probe (step 5), which holds `tsc`'s type to the hover
# type, and the never-binding probe (step 5b), which reads `tsc`'s type for a
# call whose hover is undecided. The call is left where it stands in the
# projection, so `tsc` infers it under the same contextual type it had there,
# and the checker answers the type of the call expression itself. Copying the
# call into a declaration of its own and asking for `typeof` that declaration
# gives a different answer twice over: away from its context `tsc` may widen a
# fresh literal it keeps in place (seed 236 program 4365, under `const K:
# "a"`), and a `let` widens a fresh literal in its declared type (`let k =
# p2(M, "c")` is `string` while the call is `Mode | "c"`).
#
# Reading the emitted program is only sound when the emitter gives the call
# the context the source gives it and no other, so each read first checks
# that: the node the call stands under in the emitted program (a `let` or
# `const`, a `return` under the function's declared type, an argument of a
# named callee, a member read, a `match` scrutinee's temporary) must be the
# kind the source line has, with an annotation exactly where the source
# writes one, of the same type. A cast or an annotation the source does not
# have refuses the read, with its reason.
#
# Glyph's hover type is written as the annotation of a declaration beside the
# program, and the checker holds the two to each other both ways. It is not
# written as a type alias: `tsc` relates two instances of one alias
# (`Record<number, number>` to `Record<3 | -1, number>`) by the alias's type
# arguments, and the same type under an alias of its own is compared
# structurally, which can answer differently.
#
# Glyph has no `true`/`false` or number literal types (`int` is a `number`
# to `tsc`, D31), so where `tsc`'s type is narrower only by such literals the
# two are the same binding (G849). `tsc`'s type is written again with those
# literals widened, and `tsc`'s relation holds that type to the hover type
# both ways; the spellings are never compared (`1[]` and `Array<int>`).
BINDING_DECL = "PROBE_H"
CONTEXT_DECL = "PROBE_CTX"


def typed_decl(name: str, h: str) -> str:
    """A Glyph declaration whose annotation is `h`, written as TypeScript."""
    return f'const {name}: extern_ts("{esc(h)}") = extern_ts("(undefined as any)")\n'


BINDING_ORACLE = r"""
const ts = require(process.argv[1]);
const fs = require("fs");
const path = require("path");
const req = JSON.parse(fs.readFileSync(process.argv[2], "utf8"));
const cfgPath = path.join(req.out, "tsconfig.json");
const cfg = ts.readConfigFile(cfgPath, ts.sys.readFile);
const parsed = ts.parseJsonConfigFileContent(cfg.config, ts.sys, req.out);
const host = ts.createCompilerHost(parsed.options);
const program = ts.createProgram(parsed.fileNames, parsed.options, host);
const checker = program.getTypeChecker();
const flat = (s) => s.replace(/\s+/g, " ").trim();
const same = (c, a, b) => c.isTypeAssignableTo(a, b) && c.isTypeAssignableTo(b, a);
// The probed expression: the first call of the named callee in document
// order (the outer call before the ones inside it), with the `await` over it
// when the call is written awaited, or the first expression written as the
// given text inside `site` or the declaration of `K`.
function locate(sf, probe) {
  let hit = null;
  let done = false;
  const visit = (n, inside) => {
    if (done) return;
    if (probe.callee && ts.isCallExpression(n) && ts.isIdentifier(n.expression) && n.expression.text === probe.callee) {
      done = true;
      hit = n;
      if (probe.awaited) {
        let up = n.parent;
        while (up && ts.isParenthesizedExpression(up)) up = up.parent;
        hit = up && ts.isAwaitExpression(up) ? up : null;
      }
      return;
    }
    if (probe.text && inside && ts.isExpression(n) && flat(n.getText(sf)) === flat(probe.text)) {
      done = true;
      hit = n;
      return;
    }
    const here = inside
      || (ts.isFunctionDeclaration(n) && n.name && n.name.text === "site")
      || (ts.isVariableStatement(n) && n.declarationList.declarations.some((d) => ts.isIdentifier(d.name) && d.name.text === "K"));
    ts.forEachChild(n, (c) => visit(c, here));
  };
  visit(sf, false);
  return hit;
}
// The node the probed expression takes its context from, in the emitted
// program. Parentheses and an `await` pass the context through; inside a
// value written whole (an object or array literal, a conditional's arms) the
// walk climbs to the declaration holding the value.
function context(sf, node, value) {
  let cur = node;
  for (;;) {
    const p = cur.parent;
    if (!p) return { kind: "none" };
    if (ts.isParenthesizedExpression(p) || ts.isAwaitExpression(p)) { cur = p; continue; }
    if (ts.isAsExpression(p) || ts.isTypeAssertionExpression(p) || ts.isSatisfiesExpression(p) || ts.isNonNullExpression(p)) {
      return { kind: "cast", text: flat(p.getText(sf)) };
    }
    if (value && ((ts.isPropertyAssignment(p) && p.initializer === cur) || ts.isObjectLiteralExpression(p)
        || ts.isArrayLiteralExpression(p) || (ts.isConditionalExpression(p) && p.condition !== cur))) {
      cur = p;
      continue;
    }
    if (ts.isVariableDeclaration(p) && p.initializer === cur) {
      return { kind: "decl", name: p.name.getText(sf), type: p.type || null };
    }
    if (ts.isReturnStatement(p)) {
      let f = p.parent;
      while (f && !ts.isFunctionLike(f)) f = f.parent;
      return { kind: "return", type: (f && f.type) || null };
    }
    if (ts.isCallExpression(p) && p.arguments.indexOf(cur) >= 0) {
      return { kind: "argument", callee: flat(p.expression.getText(sf)) };
    }
    if (ts.isPropertyAccessExpression(p) && p.expression === cur) return { kind: "member" };
    return { kind: ts.SyntaxKind[p.kind] };
  }
}
function describe(sf, c) {
  if (c.kind === "decl") return (c.type ? `a declaration annotated \`${flat(c.type.getText(sf))}\`` : "an unannotated declaration") + ` (\`${c.name}\`)`;
  if (c.kind === "return") return c.type ? `a return under \`${flat(c.type.getText(sf))}\`` : "a return with no declared type";
  if (c.kind === "argument") return `an argument of \`${c.callee}\``;
  if (c.kind === "cast") return `a cast \`${c.text}\``;
  return c.kind === "member" ? "a member read" : `a \`${c.kind}\` node`;
}
function decl(sf, name) {
  for (const s of sf.statements) {
    if (!ts.isVariableStatement(s)) continue;
    for (const d of s.declarationList.declarations) {
      if (ts.isIdentifier(d.name) && d.name.text === name && d.type) return d.type;
    }
  }
  return null;
}
// Whether the emitted context is the one the source gives the call; ->
// null, or the reason it is not.
function audit(sf, got, want) {
  const ctxType = decl(sf, req.ctx);
  const typed = (node) => {
    if (!ctxType) return "the source's annotation was not emitted";
    if (!node) return "the emitted program drops the source's annotation";
    return same(checker, checker.getTypeFromTypeNode(node), checker.getTypeFromTypeNode(ctxType))
      ? null : `the emitted annotation \`${flat(node.getText(sf))}\` is not the source's \`${flat(ctxType.getText(sf))}\``;
  };
  if (got.kind === "cast") return `the emitted program casts the call (${describe(sf, got)}), which the source does not`;
  if (want.kind === "match") {
    return got.kind === "decl" && /^__m\d+$/.test(got.name) && !got.type ? null
      : `the emitted program gives the call ${describe(sf, got)} where the source has a \`match\` scrutinee`;
  }
  if (got.kind !== want.kind) return `the emitted program gives the call ${describe(sf, got)} where the source gives it ${want.kind === "decl" ? "a declaration" : want.kind === "argument" ? "an argument" : "a " + want.kind}`;
  if (want.kind === "decl") {
    if (!want.typed) return got.type ? `the emitted program annotates the declaration \`${flat(got.type.getText(sf))}\`, and the source does not` : null;
    return typed(got.type);
  }
  if (want.kind === "return") return typed(got.type);
  if (want.kind === "argument" && got.callee !== want.callee) return `the emitted call is an argument of \`${got.callee}\`, and the source's of \`${want.callee}\``;
  return null;
}
const widen = (s) => s.replace(/\b(true|false)\b/g, "boolean").replace(/(?<![\w"'])-?\d+(\.\d+)?(?![\w"'])/g, "number");
const out = { version: ts.version, results: {} };
const refold = [];
for (const probe of req.probes) {
  const file = path.join(req.out, probe.module + ".ts");
  const sf = program.getSourceFile(file);
  if (!sf) { out.results[probe.module] = { problem: "the probe's module was not emitted" }; continue; }
  // Check the file first, so every expression's type is the one the full
  // check gave it in its context.
  const diags = program.getSyntacticDiagnostics(sf).concat(program.getSemanticDiagnostics(sf));
  const node = locate(sf, probe);
  if (!node) { out.results[probe.module] = { problem: "the probe did not find the call in the emitted TypeScript" }; continue; }
  const got = context(sf, node, !!probe.expect.value);
  const why = audit(sf, got, probe.expect);
  if (why) { out.results[probe.module] = { problem: why, context: describe(sf, got) }; continue; }
  const t = checker.getTypeAtLocation(node);
  const r = { tsc: checker.typeToString(t, undefined, ts.TypeFormatFlags.NoTruncation), any: (t.flags & ts.TypeFlags.Any) !== 0, context: describe(sf, got) };
  out.results[probe.module] = r;
  if (!probe.compare) continue;
  const held = decl(sf, req.decl);
  if (!held) { out.results[probe.module] = { problem: "the hover type was not emitted" }; continue; }
  const bad = diags.filter((d) => d.start !== undefined && d.start >= held.pos && d.start < held.end);
  if (bad.length) {
    out.results[probe.module] = { problem: "tsc refused the hover type: " + ts.flattenDiagnosticMessageText(bad[0].messageText, " ") };
    continue;
  }
  const h = checker.getTypeFromTypeNode(held);
  r.tsc_not_in_glyph = !checker.isTypeAssignableTo(t, h);
  r.glyph_not_in_tsc = !checker.isTypeAssignableTo(h, t);
  r.folds = false;
  if (!r.any && !r.tsc_not_in_glyph && r.glyph_not_in_tsc && widen(r.tsc) !== r.tsc) refold.push({ probe, file, r });
}
// G849: `tsc`'s type with its boolean and number literals widened, written
// beside the hover type in a second program built on the first, and held to
// it both ways by `tsc`'s relation.
if (refold.length) {
  const extra = new Map(refold.map((x) => [x.file, x]));
  const read = host.getSourceFile.bind(host);
  host.getSourceFile = (name, lang, onError, fresh) => {
    const x = extra.get(path.resolve(name));
    if (!x) return read(name, lang, onError, fresh);
    const text = fs.readFileSync(name, "utf8") + `\nconst PROBE_W: ${widen(x.r.tsc)} = (undefined as any);\n`;
    return ts.createSourceFile(name, text, lang);
  };
  const p2 = ts.createProgram(parsed.fileNames, parsed.options, host, program);
  const c2 = p2.getTypeChecker();
  for (const x of refold) {
    const sf = p2.getSourceFile(x.file);
    const diags = p2.getSemanticDiagnostics(sf);
    const w = decl(sf, "PROBE_W");
    const held = decl(sf, req.decl);
    if (!w || diags.some((d) => d.start !== undefined && d.start >= w.pos && d.start < w.end)) continue;
    x.r.folds = same(c2, c2.getTypeFromTypeNode(w), c2.getTypeFromTypeNode(held));
    x.r.widened = flat(w.getText(sf));
  }
}
process.stdout.write(JSON.stringify(out));
"""

VALUE_SITES = ("let-value", "const-value", "arith-let", "arith-const")


def source_context(p: Program) -> tuple[dict, str | None] | None:
    """The context the Glyph source gives the probed call, read off its
    line: -> (the context, its declared type written as TypeScript or None),
    or None when the line is not one the probe can read."""
    line = p.glyph.split("\n")[p.call_line]
    if p.site in VALUE_SITES:
        return ({"kind": "decl", "typed": False, "value": True}, None) if re.match(r"\s*(let|const) \w+ = ", line) else None
    at = line.find(p.call_text)
    if at < 0:
        return None
    before, after = line[:at], line[at + len(p.call_text):]
    if re.fullmatch(r"\s*let \w+ = ", before) and after.startswith("."):
        return {"kind": "member"}, None
    if re.fullmatch(r"\s*let \w+ = match ", before):
        return {"kind": "match"}, None
    if re.fullmatch(r"\s*return ", before):
        m = re.search(r"^pub (async )?fn site\(\) -> (.+) \{$", p.glyph, re.M)
        ty = display_to_ts(m.group(2)) if m else None
        if ty is None:
            return None
        return {"kind": "return", "typed": True}, (f"Promise<{ty}>" if m.group(1) else ty)
    m = re.fullmatch(r"\s*(?:let|const) \w+(?:: (.+))? = ", before)
    if m:
        if m.group(1) is None:
            return {"kind": "decl", "typed": False}, None
        ty = display_to_ts(m.group(1))
        return ({"kind": "decl", "typed": True}, ty) if ty is not None else None
    m = re.fullmatch(r"\s*(\w+)\(", before)
    if m and after.startswith(")"):
        return {"kind": "argument", "callee": m.group(1)}, None
    return None


def binding_request(p: Program, hover: object, callee: str = "g", compare: bool = True) -> tuple[str, dict] | str:
    """The projection with what the probe reads written beside it (the
    hover type when `compare`, and the source's declared type for the call),
    and where the checker finds the call and what context it must find
    there; -> (text, request), or why the probe cannot ask."""
    h = None
    if compare:
        h = display_to_ts(hover) if isinstance(hover, str) else None
        if h is None:
            return f"hover {json.dumps(hover)} is not a type the probe can write"
    ctx = source_context(p)
    if ctx is None:
        return "the probe cannot read the context the source gives the call"
    expect, ctx_ty = ctx
    text = p.projection.rstrip("\n") + "\n\n"
    if h is not None:
        text += typed_decl(BINDING_DECL, h)
    if ctx_ty is not None:
        text += typed_decl(CONTEXT_DECL, ctx_ty)
    req = {"expect": expect, "compare": compare}
    called = re.match(rf"(await )?{re.escape(callee)}[(<]", p.call_text)
    if called:
        req.update({"callee": callee, "awaited": bool(called.group(1))})
    else:
        req["text"] = p.call_text
    return text, req


_TS_MODULE: list[pathlib.Path] = []


def typescript_module() -> pathlib.Path:
    """The TypeScript module the checker is read from: the one `tsc` on PATH
    is, so the binding and the verdict come from the same `tsc`."""
    if _TS_MODULE:
        return _TS_MODULE[0]
    from check_builtin_members import typescript_dir

    d = typescript_dir()
    if d is None:
        raise SystemExit("the TypeScript module is not installed (NODE_PATH, .github/ci-tools or npm root -g); "
                         "the binding probe reads tsc's checker through it")
    have = json.loads((d / "package.json").read_text())["version"]
    r = subprocess.run(["tsc", "--version"], capture_output=True, text=True)
    want = r.stdout.strip().split()[-1] if r.returncode == 0 and r.stdout.strip() else "?"
    if have != want:
        raise SystemExit(f"the TypeScript module at {d} is {have} and `tsc` on PATH is {want}; "
                         "the binding probe and the verdict must come from the same tsc")
    _TS_MODULE.append(d)
    return d


def read_bindings(glyph: pathlib.Path, d: pathlib.Path, probes: dict[str, tuple[str, dict]]) -> dict[str, dict]:
    """`tsc`'s type for each probe's call, read off the checker after the
    emitted context is audited; with `compare`, how it relates to Glyph's
    hover type. -> per module, either `tsc` (the type as `tsc` prints it),
    `any` and `context`, plus `tsc_not_in_glyph`, `glyph_not_in_tsc` and
    `folds` with `compare`; or `problem`."""

    def emit(where: pathlib.Path, mods: dict[str, tuple[str, dict]]) -> dict:
        write_project(where, {m: t for m, (t, _) in mods.items()})
        cmd = [str(glyph), "build", "--json", "--no-test", "--no-tsc", "--out", str(where / "out"), "src"]
        r = subprocess.run(cmd, capture_output=True, text=True, cwd=where)
        try:
            return json.loads(r.stdout)
        except json.JSONDecodeError:
            raise SystemExit(
                f"glyph build did not answer JSON (exit {r.returncode}) in {where}:\n{r.stdout[-2000:]}\n{r.stderr[-2000:]}"
            )

    def oracle(where: pathlib.Path, mods: dict[str, tuple[str, dict]]) -> dict[str, dict]:
        req = where / "probes.json"
        req.write_text(json.dumps({
            "out": str((where / "out").resolve()), "decl": BINDING_DECL, "ctx": CONTEXT_DECL,
            "probes": [{"module": m, **loc} for m, (_, loc) in mods.items()],
        }))
        r = subprocess.run(["node", "-e", BINDING_ORACLE, str(typescript_module()), str(req)],
                           capture_output=True, text=True)
        if r.returncode != 0:
            raise SystemExit(f"the binding probe failed in {where}:\n{r.stderr[-2000:]}")
        return json.loads(r.stdout)["results"]

    out: dict[str, dict] = {}
    groups = [(d, probes)]
    refused = errors_by_module(emit(d, probes))
    if any(dg.stage != "tsc" for ds in refused.values() for dg in ds):
        # One module Glyph refuses keeps the others from being emitted:
        # probe each on its own.
        groups = []
        for m, item in probes.items():
            dd = d.parent / f"{d.name}1" / m
            errs = errors_by_module(emit(dd, {m: item})).get(m, [])
            if any(dg.stage != "tsc" for dg in errs):
                out[m] = {"problem": "Glyph refused the probe: " + "; ".join(dg.message for dg in errs if dg.stage != "tsc")}
            else:
                groups.append((dd, {m: item}))
    for where, mods in groups:
        out.update(oracle(where, mods))
    return out


def binding_relation(r: dict) -> tuple[str, str]:
    """How `tsc`'s type for the call relates to Glyph's hover type; ->
    (equal, tsc-wider, glyph-wider or different; `tsc`'s type)."""
    rel = {
        (False, False): "equal",
        (True, False): "tsc-wider",
        (False, True): "glyph-wider",
        (True, True): "different",
    }[(r["tsc_not_in_glyph"], r["glyph_not_in_tsc"])]
    if r["any"]:
        # `any` is assignable both ways, so it is asked about on its own.
        return "different", "any"
    if rel == "glyph-wider" and r.get("folds"):
        # Narrower only by boolean or number literals, which Glyph does
        # not have (G849).
        rel = "equal"
    return rel, r["tsc"]


def string_literal_arms(t: str) -> set[str] | None:
    """The members of `t` when it is a union of string literals, else
    None."""
    parts = [x.strip() for x in t.split(" | ")]
    if not parts or not all(re.fullmatch(r'"[^"]*"', x) for x in parts):
        return None
    return {x[1:-1] for x in parts}


def _bare(t: str | None) -> str | None:
    return None if t is None else " | ".join(sorted(t.replace("(", "").replace(")", "").split(" | ")))


def widened(t: str | None) -> str | None:
    """`tsc`'s type with boolean and number literals widened, as Glyph has
    them."""
    if t is None:
        return None
    t = re.sub(r"\b(true|false)\b", "boolean", t)
    t = re.sub(r"(?<![\w\"'])-?\d+(\.\d+)?(?![\w\"'])", "number", t)
    parts = []
    for x in t.split(" | "):
        if x not in parts:
            parts.append(x)
    return " | ".join(parts)


def leaked(hover: object) -> bool:
    """Hover answers the callee's own type parameter: no candidate bound it
    (record 234, G677), so it is neither decided nor undecided."""
    return isinstance(hover, str) and bool(re.search(r"\b[TU]\b", hover))


# ---------------------------------------------------------------------------
# Classification.

UNDECIDED_MARK = re.compile(r"(?:^|[<(,|\s\[])\?(?=$|[>),|\s\[])")


def undecided(hover: object) -> bool:
    if hover is None:
        return True
    if not isinstance(hover, str):
        return False
    return hover.strip() == "?" or bool(UNDECIDED_MARK.search(hover))


def load_table(path: pathlib.Path, key: str) -> list[dict]:
    if not path.exists():
        return []
    return json.loads(path.read_text())[key]


def row_matches(row: dict, prog: Program, codes: list[str]) -> bool:
    if "digest" in row:
        # A row keyed by one program: the generator's output for it, byte
        # for byte (record 237, section 4).
        return row["digest"] == prog.digest()
    sig = prog.signature()
    for k, want in row.get("match", {}).items():
        have = sig.get(k, "")
        alts = want if isinstance(want, list) else [want]
        if not any(re.fullmatch(a, have) for a in alts):
            return False
    if "codes" in row and not set(codes) <= set(row["codes"]):
        return False
    return True


def row_matches_diags(row: dict, prog: Program, ds: list[Diag], projection: bool) -> bool:
    """`row_matches`, and every diagnostic at one of the row's `roles` (the
    part of the program it points at: `call`, `follow`, `arm`,
    `declaration`), when the row names any."""
    if not row_matches(row, prog, sorted({d.code for d in ds})):
        return False
    roles = row.get("roles")
    return not roles or all(role_of(prog, d.line, projection) in roles for d in ds)


def allowed(d: Diag, prog: Program, v: "Verdict", allow: list[dict]) -> dict | None:
    """The allowlist row that names this refusal as a Glyph-only rule."""
    for row in allow:
        if d.code not in row.get("codes", [row.get("code")]):
            continue
        if "message" in row and not re.search(row["message"], d.message):
            continue
        if "in_note" in row and not re.search(row["in_note"], d.note):
            continue
        if row.get("requires") == "binding-matches-tsc":
            # The rule judges the type Glyph bound. It is Glyph's own only
            # when that is `tsc`'s type and nothing at the call was refused
            # (record 237, choice 3).
            at_call = [x for x in v.glyph if x.code in ("E0211", "E0204") and role_of(prog, x.line, False) == "call"]
            if at_call or v.binding_matches is not True:
                continue
        if row.get("requires") == "undecided-uncovered":
            # D9 over an undecided scrutinee (record 251): Glyph's binding is
            # undecided, and `tsc`'s own type for the call is not a set of
            # string literals the arms name in full, so the emitted default
            # can run. A type the arms do cover is G734's true residue and
            # stays a failure.
            if not undecided(v.hover) or v.call_tsc_type is None:
                continue
            members = string_literal_arms(v.call_tsc_type)
            if members is not None and members <= set(prog.extra.split(",")):
                continue
        if all(
            any(re.fullmatch(a, prog.signature().get(k, "")) for a in (w if isinstance(w, list) else [w]))
            for k, w in row.get("when", {}).items()
        ):
            return row
    return None


@dataclasses.dataclass
class Outcome:
    prog: Program
    verdict: Verdict
    kind: str  # agree-accept, agree-refuse, false-refusal, allowlisted, miss-undecided,
    # disagreement, known, harness
    detail: str = ""

    @property
    def fails(self) -> bool:
        return self.kind in ("false-refusal", "disagreement", "unbound", "harness")


def role_of(prog: Program, line1: int, projection: bool) -> str:
    roles = prog.proj_roles if projection else prog.roles
    return roles.get(line1 - 1, "declaration")


def comparable(prog: Program, ds: list[Diag]) -> list[Diag]:
    """The diagnostics the projection is held to. At a `match` the emitter
    pins a union-typed scrutinee to the type Glyph inferred (`(g(true) as
    boolean)`, `narrowable_union_ts`), so `tsc` compares the arms with Glyph's
    type, and a refused program has no type to pin. The projection's TS2678
    (an arm not comparable to the scrutinee) at a `match` is therefore not
    compared with the emission's."""
    if prog.site != "match":
        return ds
    return [d for d in ds if d.code != "TS2678"]


def classify(prog: Program, v: Verdict, allow: list[dict], known: list[dict]) -> Outcome:
    if v.proj_glyph:
        return Outcome(prog, v, "harness", "Glyph refused the projection, so tsc's verdict on the refused program is unknown")
    if v.emitted_tsc is not None and bool(comparable(prog, v.emitted_tsc)) != bool(comparable(prog, v.proj_tsc)):
        return Outcome(
            prog, v, "harness",
            "tsc's verdict on the projection differs from its verdict on the emitted program, "
            "so the projection does not stand for the emission here",
        )
    if v.plain_tsc is not None and bool(v.plain_tsc) != bool(v.proj_tsc):
        return Outcome(
            prog, v, "harness",
            "tsc's verdict on the plain-TypeScript rendering differs from its verdict on the projection "
            f"(plain {sorted({d.code for d in v.plain_tsc})}, projection {sorted({d.code for d in v.proj_tsc})})",
        )
    g_codes = sorted({d.code for d in v.glyph})
    t_codes = sorted({d.code for d in v.tsc})
    if not v.glyph and not v.tsc:
        return Outcome(prog, v, "agree-accept")
    if v.glyph and v.tsc:
        g_roles = {role_of(prog, d.line, False) for d in v.glyph}
        t_roles = {role_of(prog, d.line, v.tsc_source == "projection") for d in v.tsc}
        same = "same-site" if g_roles & t_roles else "different-site"
        return Outcome(prog, v, "agree-refuse", f"{same}: Glyph {g_codes} at {sorted(g_roles)}, tsc {t_codes} at {sorted(t_roles)}")
    if v.glyph:
        rows = [allowed(d, prog, v, allow) for d in v.glyph]
        if all(rows):
            cites = sorted({f"{d.code} ({r['cite']})" for d, r in zip(v.glyph, rows)})
            return Outcome(prog, v, "allowlisted", "; ".join(cites))
        for row in known:
            if row.get("outcome") == "false-refusal" and row_matches_diags(row, prog, v.glyph, False):
                return Outcome(prog, v, "known", f"{row['gap']}: {row.get('note', '')}")
        return Outcome(prog, v, "false-refusal", f"Glyph {g_codes}, tsc accepts")
    if undecided(v.hover):
        return Outcome(prog, v, "miss-undecided", f"tsc {t_codes}; hover on the call: {json.dumps(v.hover)}")
    kind = "unbound" if leaked(v.hover) else "disagreement"
    for row in known:
        if row.get("outcome") == kind and row_matches_diags(row, prog, v.tsc, False):
            return Outcome(prog, v, "known", f"{row['gap']}: {row.get('note', '')}")
    if kind == "unbound":
        return Outcome(prog, v, "unbound", f"tsc {t_codes}; hover on the call answers the callee's own parameter {json.dumps(v.hover)}: no candidate bound it")
    return Outcome(prog, v, "disagreement", f"tsc {t_codes}; hover on the call answers decided {json.dumps(v.hover)}")


# ---------------------------------------------------------------------------
# Which open gap a finding belongs to (record 238, section d, and record
# 239's and record 240's rule tables, which come first). This writes the known table
# (`--propose-known`); it never decides whether a run passes. A missed
# refusal inside the call's argument list is classified by column before any
# probe, since `tsc`'s type for a call it refuses is error recovery.
# The first split is the probe: is Glyph's type for the call `tsc`'s? A
# finding no rule matches is unmatched, a failure for triage, and never a
# fallthrough into an existing gap.

D40_MESSAGE = "the function is `async` and the slot is not"
ARG_CODES = {"TS2345", "TS2322", "TS2353", "TS2739", "TS2740", "TS2741"}


def _has_callback(p: Program) -> bool:
    return any(q.shape == "cb" for q in p.params)


OPAQUE_VALUES = {"any_arr", "typeof"}


def _arg_gap(p: Program) -> str:
    """The gap a missed refusal at an argument belongs to. An argument of
    opaque type (`LooseArr`, an `extern_ts` body other than `any`, D29; a
    `Seed`, a `typeof` type, D32), passed as a value, a field or a callback's
    parameter, is G901: Glyph does not compare it with its slot, by
    decision. Every other one is G728's."""
    return "G901" if any(a.value in OPAQUE_VALUES for a in p.args) else "G728"


def _object_union(t: str | None) -> bool:
    """`tsc` built a union of unrelated candidates (an array or an object
    among its members), not a join of literals."""
    return bool(t) and " | " in t and ("[" in t or "{" in t)


def _in_list_e0211(o: "Outcome") -> list["Diag"]:
    return [d for d in o.verdict.glyph if d.code == "E0211" and _arg_at(o.prog, d) is not None]


def _g724_alone(o: "Outcome") -> bool:
    """Record 249: a `field` argument exists and every E0211 inside the
    argument list is at one. The field gives no candidate (G724), so another
    argument decided the binding; G725's supertype rule is not the cause."""
    p = o.prog
    fields = [i for i, a in enumerate(p.args) if a.form == "field"]
    return bool(fields) and all(_arg_at(p, d) in fields for d in _in_list_e0211(o))


def _g744(o: "Outcome", hover: str | None) -> list[str] | None:
    """Records 249 and 250: a fresh literal inside an object or array
    literal candidate kept where `tsc` widens it while it infers (G744),
    seen in the hover or a refusal's expected type: an object literal's
    `name: "x"`, or an array literal's `"a" | "c"`, or its `"a"` or `"c"`
    inside `Array<..>` (for an element argument, its own literal). It holds
    only where F4a's G721 shape does not, the parameter standing alone as
    the whole return. Adds G724 where a `field` argument exists."""
    p, v = o.prog, o.verdict
    seen = [t for t in [hover or ""] + [_expected(d) or "" for d in v.glyph] if t]
    obj = any(a.value == "rec_lit" for a in p.args) and any('name: "x"' in t for t in seen)

    def arr_hit(t: str) -> bool:
        if '"a" | "c"' in t:
            return True
        inside = re.findall(r"Array<([^<>]*)>", t)
        if any('"a"' in x or '"c"' in x for x in inside):
            return True
        own = {LITERAL_VALUE[a.value] for a in p.args if a.form == "element" and a.value in LITERAL_VALUE}
        return bool(own & set(re.findall(r'"[^"]*"', t)))

    arrays = [a for a in p.args if a.value == "xs_lit" or a.form == "element"]
    arr = bool(arrays) and any(arr_hit(t) for t in seen)
    if not (obj or arr):
        return None
    if any(_g721_shape(p, t) for t in seen):
        return None
    return ["G744"] + (["G724"] if any(a.form == "field" for a in p.args) else [])


def _binding_gap(o: "Outcome") -> list[str] | None:
    """The predicates for a binding disagreement, in record 238's order,
    with record 249's G744 and G724-alone ahead of G726 and G725. G680's
    branch left with G680 (record 251)."""
    p, v = o.prog, o.verdict
    hover = v.hover if isinstance(v.hover, str) else None
    g744 = _g744(o, hover)
    if g744:
        return g744
    if _g724_alone(o):
        return ["G724"]
    if _has_callback(p) or _object_union(v.probe_tsc_type):
        return ["G726"]
    if v.probe_relation == "tsc-wider":
        return ["G725"]
    return None


def _first_backticked(message: str, after: str = "") -> str | None:
    i = message.find(after) if after else 0
    if i < 0:
        return None
    m = re.search(r"`([^`]*)`", message[i:])
    return m.group(1) if m else None


def _arg_at(p: Program, d: Diag) -> int | None:
    """The argument a diagnostic on the call line points into, by column."""
    if d.line != p.call_line + 1:
        return None
    col = d.col - 1
    for i, (a, b) in enumerate(p.arg_spans):
        if a <= col < b:
            return i
    return None


def _mr_call(p: Program, v: "Verdict") -> bool:
    """MR-CALL (record 239): `tsc` refuses inside the call's argument list,
    by column, not by line."""
    return any(
        d.code in ARG_CODES | {"TS2739"} and d.line == p.call_line + 1 and d.col - 1 > p.call_col
        for d in v.tsc
    )


TAGGED_UNIONS = {"Shape": ("Circle", "Empty")}


LITERAL_KINDS = {"lit_a", "lit_c", "lit_num", "lit_true", "join", "mode", "other"}


LITERAL_VALUE = {"lit_a": '"a"', "lit_c": '"c"', "join": '"c"'}


def _g721_shape(p: Program, t: str | None) -> bool:
    """F4a (records 240 and 241): `t` (a refusal's expected type, or a miss's
    hover) holds a literal that some type parameter P kept where `tsc`
    widens it. P does not stand alone as the return (or the callee is
    async); every argument in a slot of P other than a callback is a literal
    kind, one of them written; and every `"x"` in `t` comes from one of
    P's written literals or joins."""
    if not t:
        return False
    lits = set(re.findall(r'"[^"]*"', _strip_wrappers(t)))
    if not lits:
        return False
    shape, ret_tp = p.ret.split(":")
    for tp in p.tps:
        if shape == "whole" and ret_tp == tp and not p.is_async:
            continue
        kinds = [a.value for a, q in zip(p.args, p.params) if q.tp == tp and q.shape != "cb"]
        # Record 249: a written array of literals counts, contributing its
        # `"a"` and `"c"`.
        if not kinds or not all(k in LITERAL_KINDS or k == "xs_lit" for k in kinds):
            continue
        if not any(k.startswith("lit_") or k in ("join", "xs_lit") for k in kinds):
            continue
        written = {LITERAL_VALUE[k] for k in kinds if k in LITERAL_VALUE}
        if "xs_lit" in kinds:
            written |= {'"a"', '"c"'}
        if lits <= written:
            return True
    return False


def _at_result_site(p: Program, d: Diag) -> bool:
    """A diagnostic outside the call's argument list."""
    if d.line == p.call_line + 1:
        return d.col - 1 < p.call_col
    return role_of(p, d.line, False) == "follow"


def _expected(d: Diag) -> str | None:
    return _first_backticked(d.message, "expected")


def _found(d: Diag) -> str | None:
    return _first_backticked(d.message, "found")


def _strip_wrappers(t: str) -> str:
    while (m := re.fullmatch(r"(?:Array|Nullable)<(.*)>", t)):
        t = m.group(1)
    return t


def _literalish(t: str | None) -> bool:
    if t is None:
        return False
    parts = [x.strip() for x in _strip_wrappers(t).split("|")]
    return all(re.fullmatch(r'"[^"]*"', x) or x in ("Mode", "Other", "record") for x in parts)


def _void_cascade(d: Diag) -> bool:
    return d.code in ("E0211", "E0204") and (
        "expected `void`" in d.message or "expected `Nullable<void>`" in d.message)


def _false_refusal(o: "Outcome", hover: str | None, diags: list[Diag]) -> tuple[list[str] | None, str]:
    """Records 239 and 240's F rules over `diags`, which F0 and the adds
    narrow to what is left to explain."""
    p, v = o.prog, o.verdict
    # F0 (with F1): D40's own refusal is allowlisted; what remains is
    # classified on its own.
    d40 = [d for d in diags if d.code == "E0211" and D40_MESSAGE in d.message]
    if d40:
        rest = [d for d in diags if d not in d40]
        if not rest:
            return None, "F0: D40 alone (allowlisted)"
        if all(_void_cascade(d) for d in rest):
            return ["G733"], "F1: D40 refusal plus its `void` cascade"
        gaps, why = _false_refusal(o, hover, rest)
        return gaps, f"F0: D40 + {why}"
    # F2' (record 251, where F2 and F3 were): an E0218 or E0235 one of
    # record 251's allowlist rows takes is D9's or D45's own rule; what
    # remains is classified on its own.
    allow = [r for r in load_table(ALLOWLIST, "allow") if "record 251" in r.get("cite", "")]
    own = [d for d in diags if allowed(d, p, v, allow)]
    if own:
        rest = [d for d in diags if d not in own]
        if not rest:
            return None, "F2': D9 or D45 alone (allowlisted, record 251)"
        gaps, why = _false_refusal(o, hover, rest)
        return gaps, f"F2': record 251's rule + {why}"
    # F2'b (record 251): an E0218 over a call whose hover answers the
    # callee's own parameter is the unbound call's cascade, filed by slot kind
    # as M5 files the call (G724 for a `Box<T>` field); F2 added it before.
    e0218 = [d for d in diags if d.code == "E0218"]
    if e0218 and hover is not None and leaked(hover):
        add = [g for g, sh in (("G724", "box"),) if sh in {q.shape for q in p.params}]
        rest = [d for d in diags if d not in e0218]
        if add and not rest:
            return add, "F2'b: exhaustiveness over an unbound call, by slot kind"
        if add:
            gaps, why = _false_refusal(o, hover, rest)
            return ((gaps + [g for g in add if g not in gaps]) if gaps else None), f"{why}; F2'b adds {add}"
    # F4
    if any(a.value in ("any", "any_arr") and a.form == "field" for a in p.args):
        return ["G724"], "F4: an `any` inside a record field"
    field = ["G724"] if any(a.form == "field" for a in p.args) else []
    in_list = [d for d in diags if d.code == "E0211" and _arg_at(p, d) is not None]
    # F4a, standalone: no refusal inside the argument list.
    if not in_list and any(_g721_shape(p, _expected(d)) for d in diags):
        return ["G721"] + field, "F4a: a literal kept inside the return"
    # F5' (record 241): it reads the E0211s inside the argument list; every
    # other diagnostic must be a cascade at the result site. A refusal F7
    # describes (an omitted callback parameter typed from a later argument,
    # G736) is left to F7, as record 239 ruled #4629.
    rest = [d for d in diags if d not in in_list]
    f7_shaped = v.probe_relation == "equal" and in_list and all(
        "parameter" in d.message and "does not take" in d.message
        and p.args[_arg_at(p, d)].form == "callback" for d in in_list)
    if in_list and not f7_shaped and all(
            d.code in ("E0211", "E0204") and _at_result_site(p, d) for d in rest):
        idx = [_arg_at(p, d) for d in in_list]
        gap = None
        # F5'a, F5'b (G738, G680) and F5'g745 (G745) left with their gaps
        # (record 251): a recurrence is unmatched, not filed under a closed gap.
        if any(_g721_shape(p, _expected(d)) for d in in_list):
            return ["G721"] + field, "F5'a': a literal kept where tsc widens it"
        if _g724_alone(o):
            return ["G724"], "F5'g724: every refusal in the list is at a record field"
        g744 = _g744(o, hover)
        if g744:
            return g744, "F5'g744: an object literal's field literal kept"
        if _has_callback(p):
            gap, why = "G726", "F5'c: a callback beside covariant candidates"
        elif any(_found(d) == "unknown" or re.fullmatch(r"(async )?fn\(.*\) -> unknown", _found(d) or "")
                 for d in in_list) or all(_literalish(_expected(d)) for d in in_list):
            gap, why = "G725", "F5'd: the wider candidate refused"
        if gap:
            return [gap] + field, why
        return None, "F5': E0211 at an argument that no branch explains"
    # F6'
    if (v.probe_relation == "equal" and p.follow in ("mut", "unannotated-let-mut")
            and p.bound == "unknown" and p.ret == "whole:T" and not p.is_async
            and all(d.code == "E0204" and role_of(p, d.line, False) == "follow" for d in diags)):
        return ["G737"], "F6': D66's widening skipped under `T: unknown`"
    # F7
    if v.probe_relation == "equal" and diags and all(
        d.code == "E0211" and "parameter" in d.message and "does not take" in d.message
        and (i := _arg_at(p, d)) is not None and p.args[i].form == "callback"
        for d in diags
    ):
        return ["G736"], "F7: an omitted lambda parameter typed from a later argument"
    # F8
    if v.probe_relation not in (None, "equal"):
        g = _binding_gap(o)
        if g:
            return g, f"F8: binding disagreement ({v.probe_relation})"
    return None, f"F9: false refusal, probe {v.probe_relation or v.binding_probe}"


def proposed_gaps(o: "Outcome") -> tuple[list[str] | None, str]:
    """-> (the gaps a finding belongs to, or None when unmatched; why).
    Record 239's rule table, in its order; the first match wins except where
    a rule adds."""
    p, v = o.prog, o.verdict
    kind = o.kind
    if kind == "known":
        return None, "already known"
    if kind == "harness":
        return None, "harness"
    if kind == "unbound":  # M5
        shapes = {q.shape for q in p.params}
        gaps = [g for g, sh in (("G724", "box"),) if sh in shapes]
        return (gaps or None), "unbound: by slot kind"
    hover = v.hover if isinstance(v.hover, str) else None
    if kind == "false-refusal":
        return _false_refusal(o, hover, list(v.glyph))
    if kind == "disagreement":
        gaps = []
        # M0
        if (p.site == "match" and hover in TAGGED_UNIONS
                and set(p.extra.split(",")) - {"else"} <= set(TAGGED_UNIONS[hover])
                and not any(VALUES[a.value][2] == "tagged-union" for a in p.args)):
            gaps.append("G735")
        # M1
        if _mr_call(p, v):
            return gaps + [_arg_gap(p)], "M1: missed refusal at the call"
        # M2
        if gaps:
            return gaps, "M2: the arms typed the call"
        # F4a, missed-refusal side
        # Record 250: a `match` arm `tsc` refuses (TS2678) counts as the
        # result site when the call is the scrutinee.
        if _g721_shape(p, hover) and any(
            (d.code == "TS2322" and _at_result_site(p, d)) or (p.site == "match" and d.code == "TS2678")
            for d in v.tsc
        ):
            return ["G721"] + (["G724"] if any(a.form == "field" for a in p.args) else []), \
                "F4a: a literal kept inside the return"
        # M3a
        if (p.site == "match" and hover is not None and hover.startswith("Nullable<")
                and any(d.code in ("TS18047", "TS18046") for d in v.tsc)):
            gaps = ["G739"]
            if hover == "Nullable<unknown>":
                gaps.append("G732")
            for d in v.tsc:
                m = re.search(r"on type '([^']*)'", d.message)
                if d.code in ("TS2339", "TS2551") and m and m.group(1) not in TAGGED_UNIONS and "G729" not in gaps:
                    gaps.append("G729")
            return gaps, "M3a: variant arms over a Nullable scrutinee"
        # M3
        if v.probe_relation == "equal":
            for d in v.tsc:
                role = role_of(p, d.line, False)
                g = None
                if d.code in ARG_CODES:
                    g = _arg_gap(p)
                elif p.site == "match" and d.code == "TS18046":
                    g = "G732" if hover == "unknown" else None
                elif p.site == "match" and d.code in ("TS2678", "TS2339", "TS2551"):
                    g = "G729"
                elif d.code in ("TS2339", "TS2551") and hover == "Shape" and role in ("call", "follow"):
                    g = "G731"
                if g is None:
                    return None, f"M3: {d.code} at {role} with the types equal"
                if g not in gaps:
                    gaps.append(g)
            return gaps, "M3: types equal"
        # M4
        if v.probe_relation is not None:
            g = _binding_gap(o)
            if g:
                return g, f"M4: binding disagreement ({v.probe_relation})"
        return None, f"M: missed refusal, probe {v.probe_relation or v.binding_probe}"
    return None, kind


# ---------------------------------------------------------------------------
# Reporting.


def show_diags(ds: list[Diag]) -> str:
    if not ds:
        return "    (none: accepted)"
    return "\n".join(f"    {d.code} [{d.stage}] line {d.line}:{d.col}: {d.message}" for d in ds)


def numbered(text: str) -> str:
    return "\n".join(f"  {i + 1:3} | {line}" for i, line in enumerate(text.rstrip("\n").split("\n")))


def site_excerpt(text: str, prelude_lines: int) -> str:
    """The program after the prelude, numbered with its real line numbers."""
    lines = text.rstrip("\n").split("\n")
    return "\n".join(f"  {i + 1:3} | {lines[i]}" for i in range(prelude_lines, len(lines)))


PRELUDE_END = 2 + len(PRELUDE.rstrip("\n").split("\n"))


def prelude_end(p: Program) -> int:
    return 2 + len(prelude_of(p).rstrip("\n").split("\n"))


def report_failure(o: Outcome, full: bool) -> str:
    p, v = o.prog, o.verdict
    out = [
        f"=== {o.kind.upper()}: seed {p.seed}, program {p.index} ({p.module})",
        f"  {o.detail}",
        f"  repro: python3 scripts/fuzz_inference.py --seed {p.seed} --only {p.index}",
        f"  signature: {p.signature_text()}",
        "  program" + (":" if full else " (the fixed prelude is omitted; --only prints it whole):"),
        numbered(p.glyph) if full else site_excerpt(p.glyph, prelude_end(p)),
        "  Glyph (check --no-tsc):",
        show_diags(v.glyph),
        f"  tsc --strict (on the {'emitted program' if v.tsc_source == 'emitted' else 'projection, since Glyph emits nothing for a refused module'}):",
        show_diags(v.tsc),
    ]
    if v.tsc_source == "emitted":
        out += ["  tsc --strict on the projection:", show_diags(v.proj_tsc)]
    if v.proj_glyph:
        out += ["  Glyph on the projection:", show_diags(v.proj_glyph)]
    if v.hover_asked:
        out.append(f"  hover at line {p.call_line + 1}, column {p.call_col + 1} (the generic call): {json.dumps(v.hover)}")
    if v.binding_matches is not None:
        out.append(f"  Glyph's type for the call against tsc's: {v.binding_probe}")
    if v.plain_tsc is not None:
        out += ["  tsc --strict on the plain-TypeScript rendering:", show_diags(v.plain_tsc)]
    out += ["  projection (the declarations Glyph would judge, behind extern_ts):",
            site_excerpt(p.projection, prelude_end(p))]
    return "\n".join(out)


# ---------------------------------------------------------------------------
# Driving a run.


def run(glyph: pathlib.Path, seed: int, indexes: list[int], jobs: int, keep: pathlib.Path | None,
        cross_check: bool = False, known: list[dict] | None = None, population: str = "main") -> list[Outcome]:
    allow = load_table(ALLOWLIST, "allow")
    if known is None:
        known = load_table(KNOWN, known_key(population))
    gen = generator(population)
    progs = [gen(seed, i) for i in indexes]
    batches = [progs[i : i + BATCH] for i in range(0, len(progs), BATCH)]
    base = keep or pathlib.Path(tempfile.mkdtemp(prefix="glyph-inference-"))
    outcomes: list[Outcome] = []
    try:
        with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, jobs)) as pool:
            futs = [pool.submit(check_batch, glyph, b, base / f"batch{n:04d}", cross_check) for n, b in enumerate(batches)]
            for b, fut in zip(batches, futs):
                verdicts = fut.result()
                for p in b:
                    outcomes.append(classify(p, verdicts[p.module], allow, known))
    finally:
        if keep is None:
            shutil.rmtree(base, ignore_errors=True)
    return outcomes


def known_key(population: str) -> str:
    return "known_int" if population == "int" else "known"


def summarize(outcomes: list[Outcome]) -> dict[str, int]:
    counts: dict[str, int] = {}
    for o in outcomes:
        counts[o.kind] = counts.get(o.kind, 0) + 1
    return dict(sorted(counts.items()))


def check_control_coverage(seed: int, count: int, population: str = "main") -> list[str]:
    """The control's programs are still generated by the CI seed, unchanged."""
    if not CONTROL.exists():
        return [f"{CONTROL.relative_to(ROOT)} is missing"]
    data = json.loads(CONTROL.read_text())
    problems = []
    for name, ctl in data["controls"].items():
        if ctl["seed"] != seed or ctl.get("population", "main") != population:
            continue
        gen = generator(population)
        for item in ctl["programs"]:
            i = item["index"]
            if i >= count:
                problems.append(f"control {name}: program {i} is beyond --count {count}")
                continue
            if gen(seed, i).digest() != item["digest"]:
                problems.append(
                    f"control {name}: program {i} of seed {seed} is no longer the program the reverted "
                    f"build failed on (digest {item['digest']}); re-run --control {name} and update {CONTROL.name}"
                )
    return problems


def control(name: str, seed: int, count: int, jobs: int, prebuilt: pathlib.Path | None,
            population: str = "main") -> int:
    """Run the seeded programs against a compiler with one shipped rule
    reverted, and against this tree's compiler. The control holds when some
    program the real compiler passes fails against the reverted one: the run
    sees the regression, whatever else it already reports."""
    patch = FIXTURES / f"control-{name}.patch"
    if not patch.exists():
        print(f"no control patch {patch.relative_to(ROOT)}")
        return 2
    real = glyph_bin.resolve()
    scratch = pathlib.Path(tempfile.mkdtemp(prefix=f"glyph-control-{name}-"))
    tree = scratch / "tree"
    try:
        if prebuilt:
            binary = prebuilt
        else:
            subprocess.run(["git", "worktree", "add", "--detach", str(tree), "HEAD"], cwd=ROOT, check=True,
                           capture_output=True)
            subprocess.run(["git", "apply", str(patch)], cwd=tree, check=True)
            print(f"control {name}: building the compiler with {patch.name} applied ...", flush=True)
            target = os.environ.get("GLYPH_CONTROL_TARGET_DIR")
            env = dict(os.environ)
            if target:
                env["CARGO_TARGET_DIR"] = target
            subprocess.run(["cargo", "build", "--release", "-q", "-p", "glyph-cli"],
                           cwd=tree / "glyph-compiler", check=True, env=env)
            binary = pathlib.Path(target or tree / "glyph-compiler" / "target") / "release" / "glyph"
        indexes = list(range(count))
        base = {o.prog.index: o for o in run(real, seed, indexes, jobs, None, population=population)}
        broken = run(binary, seed, indexes, jobs, None, population=population)
        print(f"control {name}: this tree's compiler: {summarize(list(base.values()))}")
        print(f"control {name}: with {patch.name}:   {summarize(broken)}")
        new = [o for o in broken if o.fails and not base[o.prog.index].fails]
        if not new:
            print(f"control {name}: FAILED. No program fails against the compiler with {patch.name} applied "
                  "that passes against this tree's, so the run cannot see that regression.")
            return 1
        for o in new[:3]:
            print(report_failure(o, full=False))
            print(f"  (against this tree's compiler: {base[o.prog.index].kind})")
            print()
        print(f"control {name}: ok. {len(new)} program(s) of seed {seed} pass against this tree's compiler "
              f"and fail against the reverted rule: {[o.prog.index for o in new]}")
        print(json.dumps({"seed": seed, "population": population, "programs": [{"index": o.prog.index, "digest": o.prog.digest()}
                                                     for o in new]}, indent=2))
        return 0
    finally:
        if tree.exists():
            subprocess.run(["git", "worktree", "remove", "--force", str(tree)], cwd=ROOT, capture_output=True)
        shutil.rmtree(scratch, ignore_errors=True)


def propose_known(seed: int, count: int, jobs: int, population: str = "main") -> int:
    table = json.loads(KNOWN.read_text())
    key = known_key(population)
    # Every row comes from a predicate (record 240), so the run sees no
    # known rows at all.
    outcomes = run(glyph_bin.resolve(), seed, list(range(count)), jobs, None, known=[], population=population)
    rows, unmatched = [], []
    for o in outcomes:
        if not o.fails:
            continue
        gaps, why = proposed_gaps(o)
        if not gaps:
            unmatched.append((o, why))
            continue
        rows.append({"gap": ", ".join(gaps), "outcome": o.kind, "seed": seed, "index": o.prog.index,
                     "digest": o.prog.digest()})
    rows.sort(key=lambda r: (r["gap"], r["index"]))
    counts: dict[str, int] = {}
    for r in rows:
        counts[r["gap"]] = counts.get(r["gap"], 0) + 1
    print(f"seed {seed}, {count} program(s): {len(rows)} row(s)")
    for g, n in sorted(counts.items()):
        print(f"  {g:12} {n}")
    for o, why in unmatched:
        print(report_failure(o, full=False))
        print(f"  unmatched: {why}")
        print()
    if unmatched:
        print(f"{len(unmatched)} finding(s) match no rule. They get no row, so the run keeps failing on "
              "them until triage names their gap.")
    if (seed, count) != ((INT_SEED, INT_COUNT) if population == "int" else (CI_SEED, CI_COUNT)):
        print("not the CI seed and count; the table was not rewritten.")
        return 1 if unmatched else 0
    lines = ",\n".join("    " + json.dumps(r) for r in rows)
    rest = [k for k in table if k not in ("_comment", "gaps", key)]
    head = {k: table[k] for k in ("_comment", "gaps") if k in table}
    text = json.dumps(head, indent=2)[:-2]
    for k in rest:
        text += f',\n  "{k}": [\n' + ",\n".join("    " + json.dumps(r) for r in table[k]) + ("\n  ]" if table[k] else "]")
    text += f',\n  "{key}": [\n' + lines + ("\n  ]\n}\n" if rows else "]\n}\n")
    if not rows:
        text = text.replace(f'"{key}": [\n]', f'"{key}": []')
    json.loads(text)
    KNOWN.write_text(text)
    print(f"wrote {KNOWN.relative_to(ROOT)}")
    return 1 if unmatched else 0


def allowlist_self_test() -> list[str]:
    """The key-domain row admits an `int`/`number` key mismatch and nothing
    else (records 254 and 255): run it against the notes of its neighbours."""
    allow = load_table(ALLOWLIST, "allow")
    prog = next(p for p in (generate_int(INT_SEED, i) for i in range(1000)) if p.signature().get("domain") == "record")
    head = "a `Record`'s key type must match exactly."
    tail = "are different key types, so a `Record` keyed by one is not a `Record` keyed by the other."
    cases = [
        (f"{head} `number` and `int` {tail}", True),
        (f"{head} `int` and `number` {tail}", True),
        (f"{head} `string` and `number` {tail}", False),
        (f"{head} `Count` and `number` {tail}", False),
        (f"{head} `Pos` and `int` {tail}", False),
        (f"{head} A `Record` keyed by `string` may hold keys outside `\"a\"` or lack one of its members, and a "
         "`Record` keyed by `\"a\"` passed on as one keyed by `string` can be written a key outside `\"a\"`.", False),
    ]
    problems = []
    for note, admits in cases:
        for code in ("E0204", "E0211"):
            d = Diag(code, "typecheck", 1, 1, "type mismatch", note)
            if bool(allowed(d, prog, Verdict(), allow)) != admits:
                problems.append(f"allowlist self-test: {code} with note {note!r} should {'' if admits else 'not '}be admitted")
    return problems


SELF_TEST_HEAD = """type Mode = "a" | "b"

const M: Mode = mode_a()

fn mode_a() -> Mode {
  return "a"
}

fn p2<T>(a: T, b: T) -> T {
  return a
}

fn p3<T: number>(a: T) -> Array<T> {
  return [a]
}
"""


def binding_probe_self_test(glyph: pathlib.Path) -> list[str]:
    """G848: `tsc` binds `p2(M, "c")` to `Mode | "c"`, and the probe reads
    that at a module `const`, at a `let` the program widens with a later
    write, and at an annotated `let`. The declaration output prints `string`
    for such a `const`, and a `let` holding the call is `string`, so a probe
    that read either would call the binding wider than it is. The emitted
    context is audited: an emitted cast, or an emitted annotation the source
    does not write (here put in by hand where the emitter would put it), is
    refused. G849: under `T: number`, `p3(1)` is `1[]` to `tsc`, and the
    probe folds it to Glyph's `Array<int>` through `tsc`'s relation."""
    untyped = {"kind": "decl", "typed": False}
    typed = {"kind": "decl", "typed": True}
    # (where, body, the context the source gives the call, its declared
    # type, hover, the relation wanted or the refusal's start, tsc's type)
    cases = [
        ("a module `const`", 'const K = p2(M, "c")\n\npub fn site() -> void {\n  let _k = K\n}\n',
         untyped, None, 'Mode | "c"', "equal", 'Mode | "c"'),
        ("a module `const`", 'const K = p2(M, "c")\n\npub fn site() -> void {\n  let _k = K\n}\n',
         untyped, None, "string", "glyph-wider", 'Mode | "c"'),
        ("a widened `let`", 'pub fn site() -> void {\n  let k = p2(M, "c")\n  mut k = "c"\n}\n',
         untyped, None, 'Mode | "c"', "equal", 'Mode | "c"'),
        ("an annotated `let`", 'type Mc = "a" | "b" | "c"\n\npub fn site() -> void {\n  let k: Mc = p2(M, "c")\n  let _k = k\n}\n',
         typed, 'Mode | "c"', 'Mode | "c"', "equal", 'Mode | "c"'),
        ("an emitted annotation the source does not write",
         'pub fn site() -> void {\n  let k: string = p2(M, "c")\n  let _k = k\n}\n',
         untyped, None, 'Mode | "c"', "refused: the emitted program annotates", None),
        ("an emitted cast", 'pub fn site() -> void {\n  let k = extern_ts("p2(M, \\"c\\") as string")\n  let _k = k\n}\n',
         untyped, None, 'Mode | "c"', "refused: the emitted program casts", None),
        ("a number literal kept in a binding", 'pub fn site() -> void {\n  let k = p3(1)\n  let _k = k\n}\n',
         untyped, None, "Array<int>", "equal", "1[]"),
    ]
    probes, plan = {}, {}
    for n, (where, body, expect, ctx_ty, hover, want, tsc_want) in enumerate(cases):
        m = f"pselftest{n}"
        text = f"module {m}\n\n{SELF_TEST_HEAD}\n{body}\n" + typed_decl(BINDING_DECL, display_to_ts(hover))
        if ctx_ty is not None:
            text += typed_decl(CONTEXT_DECL, ctx_ty)
        callee = re.search(r"\b(p[23])\(", body).group(1)
        probes[m] = (text, {"callee": callee, "awaited": False, "expect": expect, "compare": True})
        plan[m] = (where, hover, want, tsc_want)
    with tempfile.TemporaryDirectory(prefix="glyph-binding-") as tmp:
        got = read_bindings(glyph, pathlib.Path(tmp) / "probe", probes)
    problems = []
    for m, (where, hover, want, tsc_want) in plan.items():
        r = got.get(m, {"problem": "no answer"})
        if want.startswith("refused: "):
            if not r.get("problem", "").startswith(want[len("refused: "):]):
                problems.append(f"binding probe self-test: at {where} the probe should refuse "
                                f"({want[len('refused: '):]}...), and it answered {json.dumps(r)}")
            continue
        if "problem" in r:
            problems.append(f"binding probe self-test: at {where}: {r['problem']}")
            continue
        rel, tsc_type = binding_relation(r)
        if rel != want or _bare(tsc_type) != _bare(tsc_want):
            problems.append(f"binding probe self-test: at {where} against `{hover}`: the probe says "
                            f"{rel} with tsc `{tsc_type}`, and the answer is {want} with tsc `{tsc_want}`")
    return problems


# A control that reverts a rule only one population exercises runs that one.
CONTROL_POPULATION = {"g395": "int", "g723": "int"}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--population", choices=("main", "int"), default="main",
                    help="the main population (seed 236), or the `int` population of record 254 (seed 254)")
    ap.add_argument("--seed", type=int, default=None)
    ap.add_argument("--count", type=int, default=None)
    ap.add_argument("--only", type=str, help="comma-separated program indexes; prints each whole")
    ap.add_argument("--jobs", type=int, default=min(4, os.cpu_count() or 1))
    ap.add_argument("--keep", type=pathlib.Path, help="keep the generated projects in this directory")
    ap.add_argument("--control", choices=("g659", "g675", "g395", "g723"),
                    help="the broken-rule control: must FAIL (g395 and g723 run the `int` population)")
    ap.add_argument("--control-bin", type=pathlib.Path,
                    help="with --control, a compiler already built with the control's patch applied")
    ap.add_argument("--report", type=pathlib.Path, help="write every outcome as JSON here")
    ap.add_argument("--propose-known", action="store_true",
                    help="run the seed with no known rows, assign every finding its gap by records "
                         "238, 239 and 240's rules, and rewrite the "
                         "known table (CI seed and count only); a finding no rule matches gets no "
                         "row, and the mode exits 1")
    ap.add_argument("--ts-cross-check", action="store_true",
                    help="also check every refused program's plain-TypeScript rendering against its "
                         "projection (long runs; not in CI)")
    ap.add_argument("--self-test", action="store_true",
                    help="run the binding probe's and the allowlist's self-tests, and nothing else")
    ap.add_argument("--print", dest="print_only", action="store_true",
                    help="print the program(s) --only names and their projections, and run nothing")
    args = ap.parse_args()
    if args.control in CONTROL_POPULATION:
        args.population = CONTROL_POPULATION[args.control]
    is_int = args.population == "int"
    if args.seed is None:
        args.seed = INT_SEED if is_int else CI_SEED
    if args.count is None:
        args.count = INT_COUNT if is_int else CI_COUNT
    gen = generator(args.population)

    if args.print_only:
        for i in [int(x) for x in (args.only or "0").split(",")]:
            p = gen(args.seed, i)
            print(f"// seed {args.seed}, program {i}\n// signature: {p.signature_text()}\n")
            print(p.glyph)
            print("// projection\n")
            print(p.projection)
        return 0

    if args.control:
        return control(args.control, args.seed, args.count, args.jobs, args.control_bin, args.population)

    if args.propose_known:
        return propose_known(args.seed, args.count, args.jobs, args.population)

    if shutil.which("tsc") is None:
        print("tsc is not on PATH; this check compares Glyph with `tsc --strict` and cannot run without it.")
        return 1
    glyph = glyph_bin.resolve()

    if args.self_test:
        problems = binding_probe_self_test(glyph) + allowlist_self_test()
        for msg in problems:
            print(msg)
        print("FAILED" if problems else "ok")
        return 1 if problems else 0

    started = time.time()
    if args.only:
        indexes = [int(x) for x in args.only.split(",")]
    else:
        indexes = list(range(args.count))
    outcomes = run(glyph, args.seed, indexes, args.jobs, args.keep, args.ts_cross_check, population=args.population)
    elapsed = time.time() - started

    failing = [o for o in outcomes if o.fails]
    if args.only:
        for o in outcomes:
            print(report_failure(o, full=True))
            print()
    else:
        for o in failing:
            print(report_failure(o, full=False))
            print()

    counts = summarize(outcomes)
    agree = [o for o in outcomes if o.kind == "agree-refuse"]
    same = sum(1 for o in agree if o.detail.startswith("same-site"))
    pop = " (int population)" if is_int else ""
    print(f"seed {args.seed}{pop}, {len(outcomes)} program(s) in {elapsed:.0f}s with {glyph}")
    for k, n in counts.items():
        print(f"  {k:16} {n}")
    if agree:
        print(f"  both refuse at the same part of the program: {same} of {len(agree)}")

    problems = []
    if not args.only and args.seed == (INT_SEED if is_int else CI_SEED):
        problems = check_control_coverage(args.seed, args.count, args.population)
        if is_int:
            problems += allowlist_self_test()
        else:
            problems += binding_probe_self_test(glyph)
        for msg in problems:
            print(msg)

    if args.report:
        args.report.write_text(json.dumps([
            {
                "seed": o.prog.seed, "index": o.prog.index, "kind": o.kind, "detail": o.detail,
                "signature": o.prog.signature(),
                "glyph": [dataclasses.asdict(d) for d in o.verdict.glyph],
                "tsc": [dataclasses.asdict(d) for d in o.verdict.tsc],
                "tsc_source": o.verdict.tsc_source, "hover": o.verdict.hover,
                "binding_matches": o.verdict.binding_matches, "binding_probe": o.verdict.binding_probe,
                "probe_relation": o.verdict.probe_relation, "probe_tsc_type": o.verdict.probe_tsc_type,
                "gaps": proposed_gaps(o)[0] if o.fails or o.kind == "known" else None,
                "plain_tsc": None if o.verdict.plain_tsc is None else [dataclasses.asdict(d) for d in o.verdict.plain_tsc],
            }
            for o in outcomes
        ], indent=1))

    if failing or problems:
        print(f"FAILED: {len(failing)} program(s) Glyph and tsc disagree on without a recorded reason.")
        return 1
    print("ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
