"""Standard-library functions whose Glyph signature is looser than the runtime's.

`check_stdlib_signatures.py` reads every `std` function's declaration out of
`glyph-compiler/runtime/std/` with the pinned TypeScript, and fails when the
checker holds an argument to less than the runtime declares: a row with a `?`
where the runtime names a type, or no row at all while the runtime types a
parameter. `check --no-tsc` passes such a call and full `check` refuses it
(G895). Each entry here is one such function, as it stood when the gate
landed in 0.1.281, with the positions that are loose (`None` for a function
with no row), the batch its fix is scheduled in, and the gap in words.

A function the checker types by a rule of its own, with no row because no
Glyph type spells its parameter, is listed in WITHHELD with the rule instead.
The gate holds the two lists to `glyph llms --json`: a withheld signature
needs an entry there, and an entry needs the checker to withhold it.

The list only shrinks. `test_stdlib_loose.py` holds the list as it landed and
refuses an entry that is not in it, a position it did not name, and a batch
moved. The gate refuses an entry whose function now matches, so a fix takes
its entry out with it. A new `std` function needs a row that matches.

The batches, by module, as `docs/roadmap/releases.md` schedules them:

- a: `string`, `array`, `path`, `record`, `json`, `option`, `result`
- b: `http`, `fetch`, `url`, `websocket`, `net`, `dns`, `tls`
- c: `bytes`, `intl`, `encoding`, `crypto`, `log`, `random`, `schema`,
  `stream`, `taint`, `task`, `test`, `time`
"""

from __future__ import annotations

from typing import NamedTuple


class Loose(NamedTuple):
    # The 1-based parameter positions the row leaves `?` where the runtime
    # declares a type, or None when the checker holds no row at all.
    positions: tuple[int, ...] | None
    batch: str
    gap: str


LOOSE: dict[tuple[str, str], Loose] = {
    ("std/schema", "schema"): Loose(None, "c", 'no row; the runtime declares `name: string, is_at: (value: unknown, depth: number) => value is T, parse_at: ((value: unknown, depth: number) => Result<T, Issue[]>) | undefined`'),
}


# Functions whose row the checker withholds (`stdlib_signature_withheld`) and
# whose argument it holds by a rule of its own, with the code that refuses
# any other argument.
WITHHELD: dict[tuple[str, str], str] = {
    # The parameter is a read that may be absent, `T | undefined` in the
    # runtime, which no Glyph type spells (D102). Any other argument is E0267.
    ("std/option", "from_optional"): "E0267",
}


# The positions whose row takes "a function of either kind": one function
# type, accepted as a sync or an `async` function with the same parameters
# and return (`EITHER_KIND_PARAMS` in `glyph-typechecker/src/stdlib.rs`). The
# runtime declares each as a function returning `R | Promise<R>`. The row
# writes the sync form, and the gate compares the position with the runtime
# as returning `R | Promise<R>`, so it counts as matching. Where the row
# writes an `Array` of the function type, the form is on the elements, and
# the gate compares the element the same way. The gate holds this list to
# the checker's, and `test_stdlib_loose.py` to `http.listen`'s handler and
# the thunks of the five `std/task` joins. Positions are 1-based, as in LOOSE.
EITHER_KIND: dict[tuple[str, str], tuple[int, ...]] = {
    ("std/http", "listen"): (3,),
    ("std/task", "all"): (1,),
    ("std/task", "all_settled"): (1,),
    ("std/task", "pool"): (2,),
    ("std/task", "pool_settled"): (2,),
    ("std/task", "race"): (1,),
}


# The positions whose type parameter takes only a function: any function, of
# any arity and any return, and nothing else (`FUNCTION_VALUE_PARAMS` in
# `glyph-typechecker/src/stdlib.rs`). The row writes a bare type parameter
# there, `fn(Duration, F) -> F`, and the checker refuses an argument that is
# not a function with E0211. The runtime declares the position as a variadic
# generic, `f: (...args: A) => void`, which Glyph cannot write, and the gate
# reads the row's type parameter as that generic. The gate holds this list to
# the checker's, and `test_stdlib_loose.py` to `time.debounce`'s function
# (record 391). Positions are 1-based, as in LOOSE.
FUNCTION_VALUE: dict[tuple[str, str], tuple[int, ...]] = {
    ("std/time", "debounce"): (2,),
}
