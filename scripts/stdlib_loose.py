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
    ("std/bytes", "concat"): Loose(None, "c", 'no row; the runtime declares `a: Bytes, b: Bytes`'),
    ("std/bytes", "equals"): Loose(None, "c", 'no row; the runtime declares `a: Bytes, b: Bytes`'),
    ("std/bytes", "from_array"): Loose((1,), "c", 'parameter 1 is `?` where the runtime declares `readonly number[]`'),
    ("std/bytes", "from_base32"): Loose((1,), "c", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/bytes", "from_base64"): Loose((1,), "c", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/bytes", "from_base64url"): Loose((1,), "c", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/bytes", "from_hex"): Loose((1,), "c", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/bytes", "from_text"): Loose(None, "c", 'no row; the runtime declares `text: string`'),
    ("std/bytes", "get"): Loose(None, "c", 'no row; the runtime declares `b: Bytes, i: number`'),
    ("std/bytes", "index_of"): Loose(None, "c", 'no row; the runtime declares `haystack: Bytes, needle: Bytes`'),
    ("std/bytes", "join"): Loose(None, "c", 'no row; the runtime declares `parts: readonly Bytes[]`'),
    ("std/bytes", "len"): Loose(None, "c", 'no row; the runtime declares `b: Bytes`'),
    ("std/bytes", "slice"): Loose(None, "c", 'no row; the runtime declares `b: Bytes, start: number, end: number | undefined`'),
    ("std/bytes", "starts_with"): Loose(None, "c", 'no row; the runtime declares `b: Bytes, prefix: Bytes`'),
    ("std/bytes", "to_array"): Loose(None, "c", 'no row; the runtime declares `b: Bytes`'),
    ("std/bytes", "to_base32"): Loose(None, "c", 'no row; the runtime declares `b: Bytes`'),
    ("std/bytes", "to_base64"): Loose(None, "c", 'no row; the runtime declares `b: Bytes`'),
    ("std/bytes", "to_base64url"): Loose(None, "c", 'no row; the runtime declares `b: Bytes`'),
    ("std/bytes", "to_hex"): Loose(None, "c", 'no row; the runtime declares `b: Bytes`'),
    ("std/bytes", "to_text"): Loose((1,), "c", 'parameter 1 is `?` where the runtime declares `Bytes`'),
    ("std/crypto", "hmac_sha1"): Loose(None, "c", 'no row; the runtime declares `key: string, input: string`'),
    ("std/crypto", "hmac_sha1_bytes"): Loose(None, "c", 'no row; the runtime declares `key: Bytes, input: Bytes`'),
    ("std/crypto", "hmac_sha256"): Loose(None, "c", 'no row; the runtime declares `key: string, input: string`'),
    ("std/crypto", "hmac_sha256_bytes"): Loose(None, "c", 'no row; the runtime declares `key: Bytes, input: Bytes`'),
    ("std/crypto", "hmac_sha512"): Loose(None, "c", 'no row; the runtime declares `key: string, input: string`'),
    ("std/crypto", "hmac_sha512_bytes"): Loose(None, "c", 'no row; the runtime declares `key: Bytes, input: Bytes`'),
    ("std/crypto", "random_bytes"): Loose(None, "c", 'no row; the runtime declares `count: number`'),
    ("std/crypto", "random_hex"): Loose(None, "c", 'no row; the runtime declares `count: number`'),
    ("std/crypto", "sha1"): Loose(None, "c", 'no row; the runtime declares `input: string`'),
    ("std/crypto", "sha1_bytes"): Loose(None, "c", 'no row; the runtime declares `input: Bytes`'),
    ("std/crypto", "sha256"): Loose(None, "c", 'no row; the runtime declares `input: string`'),
    ("std/crypto", "sha256_bytes"): Loose(None, "c", 'no row; the runtime declares `input: Bytes`'),
    ("std/crypto", "sha512"): Loose(None, "c", 'no row; the runtime declares `input: string`'),
    ("std/crypto", "sha512_bytes"): Loose(None, "c", 'no row; the runtime declares `input: Bytes`'),
    ("std/crypto", "timing_safe_equal"): Loose(None, "c", 'no row; the runtime declares `a: Bytes, b: Bytes`'),
    ("std/encoding", "base64_decode"): Loose(None, "c", 'no row; the runtime declares `encoded: string`'),
    ("std/encoding", "base64_encode"): Loose(None, "c", 'no row; the runtime declares `text: string`'),
    ("std/encoding", "base64url_decode"): Loose(None, "c", 'no row; the runtime declares `encoded: string`'),
    ("std/encoding", "base64url_encode"): Loose(None, "c", 'no row; the runtime declares `text: string`'),
    ("std/encoding", "hex_decode"): Loose(None, "c", 'no row; the runtime declares `encoded: string`'),
    ("std/encoding", "hex_encode"): Loose(None, "c", 'no row; the runtime declares `text: string`'),
    ("std/intl", "best_locale"): Loose(None, "c", 'no row; the runtime declares `requested: string[]`'),
    ("std/intl", "compare"): Loose(None, "c", 'no row; the runtime declares `locale: string, a: string, b: string`'),
    ("std/intl", "format_currency"): Loose(None, "c", 'no row; the runtime declares `locale: string, value: number, currency: string`'),
    ("std/intl", "format_date"): Loose(None, "c", 'no row; the runtime declares `locale: string, epoch_ms: number`'),
    ("std/intl", "format_datetime"): Loose(None, "c", 'no row; the runtime declares `locale: string, epoch_ms: number`'),
    ("std/intl", "format_fixed"): Loose(None, "c", 'no row; the runtime declares `locale: string, value: number, digits: number`'),
    ("std/intl", "format_list"): Loose(None, "c", 'no row; the runtime declares `locale: string, items: string[]`'),
    ("std/intl", "format_number"): Loose(None, "c", 'no row; the runtime declares `locale: string, value: number`'),
    ("std/intl", "format_percent"): Loose(None, "c", 'no row; the runtime declares `locale: string, value: number`'),
    ("std/intl", "ordinal_category"): Loose((1, 2,), "c", 'parameter 1 is `?` where the runtime declares `string`; parameter 2 is `?` where the runtime declares `number`'),
    ("std/intl", "plural_category"): Loose((1, 2,), "c", 'parameter 1 is `?` where the runtime declares `string`; parameter 2 is `?` where the runtime declares `number`'),
    ("std/intl", "relative_time"): Loose(None, "c", 'no row; the runtime declares `locale: string, value: number, unit: "year" | "quarter" | "month" | "week" | "day" | "hour" | "minute" | "second"`'),
    ("std/log", "debug"): Loose(None, "c", 'no row; the runtime declares `message: string`'),
    ("std/log", "error"): Loose(None, "c", 'no row; the runtime declares `message: string`'),
    ("std/log", "info"): Loose(None, "c", 'no row; the runtime declares `message: string`'),
    ("std/log", "warn"): Loose(None, "c", 'no row; the runtime declares `message: string`'),
    ("std/log", "with_fields"): Loose(None, "c", 'no row; the runtime declares `level: Level, message: string, fields: Record<string, unknown>`'),
    ("std/random", "seeded"): Loose(None, "c", 'no row; the runtime declares `seed: number`'),
    ("std/schema", "schema"): Loose(None, "c", 'no row; the runtime declares `name: string, is_at: (value: unknown, depth: number) => value is T, parse_at: ((value: unknown, depth: number) => Result<T, Issue[]>) | undefined`'),
    ("std/stream", "from"): Loose(None, "c", 'no row; the runtime declares `values: readonly T[]`'),
    ("std/taint", "expose"): Loose(None, "c", 'no row; the runtime declares `t: Trusted<T>`'),
    ("std/taint", "reveal_tainted"): Loose(None, "c", 'no row; the runtime declares `t: Tainted<T>`'),
    ("std/taint", "sanitize"): Loose(None, "c", 'no row; the runtime declares `t: Tainted<T>, clean: (raw: T) => T`'),
    ("std/taint", "taint"): Loose(None, "c", 'no row; the runtime declares `value: T`'),
    ("std/taint", "trust_unchecked"): Loose(None, "c", 'no row; the runtime declares `value: T`'),
    ("std/task", "all"): Loose(None, "c", 'no row; the runtime declares `tasks: readonly (() => T | Promise<T>)[]`'),
    ("std/task", "all_settled"): Loose(None, "c", 'no row; the runtime declares `tasks: readonly (() => T | Promise<T>)[]`'),
    ("std/task", "pool"): Loose(None, "c", 'no row; the runtime declares `limit: number, tasks: readonly (() => T | Promise<T>)[]`'),
    ("std/task", "pool_settled"): Loose(None, "c", 'no row; the runtime declares `limit: number, tasks: readonly (() => T | Promise<T>)[]`'),
    ("std/task", "race"): Loose(None, "c", 'no row; the runtime declares `tasks: readonly (() => T | Promise<T>)[]`'),
    ("std/test", "property"): Loose(None, "c", 'no row; the runtime declares `predicate: (x: T) => boolean, gen: Stream<T>, count: number | undefined`'),
    ("std/time", "debounce"): Loose(None, "c", 'no row; the runtime declares `delay: Duration, f: (...args: A) => void`'),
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
# as returning `R | Promise<R>`, so it counts as matching. The gate holds this
# list to the checker's, and `test_stdlib_loose.py` to `http.listen`'s
# handler. Positions are 1-based, as in LOOSE.
EITHER_KIND: dict[tuple[str, str], tuple[int, ...]] = {
    ("std/http", "listen"): (3,),
}
