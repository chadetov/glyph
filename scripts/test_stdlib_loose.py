#!/usr/bin/env python3
"""The allowlist of loose stdlib signatures only shrinks.

`stdlib_loose.LOOSE` lists the `std` functions the checker holds to less than
the runtime declares (G895). `check_stdlib_signatures.py` fails on any loose
function the list does not name and on any entry whose function now matches.
This test is the other half: it holds the list as it landed in 0.1.281 and
refuses an entry that was not in it, a loose position it did not name, a row
taken away from a function that had one, and an entry moved to another batch.
Taking an entry out, or naming fewer positions, always passes. The list of
functions the checker types by a rule of its own instead of a row,
`stdlib_loose.WITHHELD`, is held the same way: it may name only
`option.from_optional`, which it was written with, and `schema.schema`,
which the checker refuses at every call. So is the list of positions that take a
function of either kind, `stdlib_loose.EITHER_KIND`: only `http.listen`'s
handler and the thunks of the five `std/task` joins. So is the list of
positions whose type parameter takes only a function,
`stdlib_loose.FUNCTION_VALUE`: only `time.debounce`'s function.

    python3 scripts/test_stdlib_loose.py
"""

from __future__ import annotations

import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import stdlib_loose  # noqa: E402

# The allowlist as it landed: (positions, batch) per function. Never add to
# this table; it is the ceiling the allowlist is held under.
LANDED: dict[tuple[str, str], tuple[tuple[int, ...] | None, str]] = {
    ("std/array", "contains"): ((2,), "a"),
    ("std/array", "index_of"): ((2,), "a"),
    ("std/array", "push"): ((2,), "a"),
    ("std/bytes", "concat"): (None, "c"),
    ("std/bytes", "equals"): (None, "c"),
    ("std/bytes", "from_array"): ((1,), "c"),
    ("std/bytes", "from_base32"): ((1,), "c"),
    ("std/bytes", "from_base64"): ((1,), "c"),
    ("std/bytes", "from_base64url"): ((1,), "c"),
    ("std/bytes", "from_hex"): ((1,), "c"),
    ("std/bytes", "from_text"): (None, "c"),
    ("std/bytes", "get"): (None, "c"),
    ("std/bytes", "index_of"): (None, "c"),
    ("std/bytes", "join"): (None, "c"),
    ("std/bytes", "len"): (None, "c"),
    ("std/bytes", "slice"): (None, "c"),
    ("std/bytes", "starts_with"): (None, "c"),
    ("std/bytes", "to_array"): (None, "c"),
    ("std/bytes", "to_base32"): (None, "c"),
    ("std/bytes", "to_base64"): (None, "c"),
    ("std/bytes", "to_base64url"): (None, "c"),
    ("std/bytes", "to_hex"): (None, "c"),
    ("std/bytes", "to_text"): ((1,), "c"),
    ("std/crypto", "hmac_sha1"): (None, "c"),
    ("std/crypto", "hmac_sha1_bytes"): (None, "c"),
    ("std/crypto", "hmac_sha256"): (None, "c"),
    ("std/crypto", "hmac_sha256_bytes"): (None, "c"),
    ("std/crypto", "hmac_sha512"): (None, "c"),
    ("std/crypto", "hmac_sha512_bytes"): (None, "c"),
    ("std/crypto", "random_bytes"): (None, "c"),
    ("std/crypto", "random_hex"): (None, "c"),
    ("std/crypto", "sha1"): (None, "c"),
    ("std/crypto", "sha1_bytes"): (None, "c"),
    ("std/crypto", "sha256"): (None, "c"),
    ("std/crypto", "sha256_bytes"): (None, "c"),
    ("std/crypto", "sha512"): (None, "c"),
    ("std/crypto", "sha512_bytes"): (None, "c"),
    ("std/crypto", "timing_safe_equal"): (None, "c"),
    ("std/dns", "ipv4"): ((1,), "b"),
    ("std/dns", "ipv6"): ((1,), "b"),
    ("std/dns", "lookup"): ((1,), "b"),
    ("std/dns", "mail"): ((1,), "b"),
    ("std/dns", "text"): ((1,), "b"),
    ("std/encoding", "base64_decode"): (None, "c"),
    ("std/encoding", "base64_encode"): (None, "c"),
    ("std/encoding", "base64url_decode"): (None, "c"),
    ("std/encoding", "base64url_encode"): (None, "c"),
    ("std/encoding", "hex_decode"): (None, "c"),
    ("std/encoding", "hex_encode"): (None, "c"),
    ("std/fetch", "del"): ((1,), "b"),
    ("std/fetch", "get"): ((1,), "b"),
    ("std/fetch", "head"): ((1,), "b"),
    ("std/fetch", "patch"): ((1,), "b"),
    ("std/fetch", "post"): ((1,), "b"),
    ("std/fetch", "put"): ((1,), "b"),
    ("std/fetch", "send"): ((1,), "b"),
    ("std/fetch", "to_text"): ((1,), "b"),
    ("std/http", "del"): ((1,), "b"),
    ("std/http", "form"): (None, "b"),
    ("std/http", "get"): ((1,), "b"),
    ("std/http", "head"): ((1,), "b"),
    ("std/http", "header"): ((1, 2,), "b"),
    ("std/http", "html"): ((1, 2,), "b"),
    ("std/http", "json"): (None, "b"),
    ("std/http", "listen"): ((1, 2, 3,), "b"),
    ("std/http", "patch"): ((1,), "b"),
    ("std/http", "path"): (None, "b"),
    ("std/http", "post"): ((1,), "b"),
    ("std/http", "put"): ((1,), "b"),
    ("std/http", "query"): (None, "b"),
    ("std/http", "query_param"): ((1, 2,), "b"),
    ("std/http", "raw"): (None, "b"),
    ("std/http", "redirect"): ((1, 2,), "b"),
    ("std/http", "segments"): ((1,), "b"),
    ("std/http", "send"): ((1,), "b"),
    ("std/http", "text"): (None, "b"),
    ("std/http", "to_text"): ((1,), "b"),
    ("std/http", "with_header"): ((1, 2, 3,), "b"),
    ("std/intl", "best_locale"): (None, "c"),
    ("std/intl", "compare"): (None, "c"),
    ("std/intl", "format_currency"): (None, "c"),
    ("std/intl", "format_date"): (None, "c"),
    ("std/intl", "format_datetime"): (None, "c"),
    ("std/intl", "format_fixed"): (None, "c"),
    ("std/intl", "format_list"): (None, "c"),
    ("std/intl", "format_number"): (None, "c"),
    ("std/intl", "format_percent"): (None, "c"),
    ("std/intl", "ordinal_category"): ((1, 2,), "c"),
    ("std/intl", "plural_category"): ((1, 2,), "c"),
    ("std/intl", "relative_time"): (None, "c"),
    ("std/json", "discriminant"): ((2,), "a"),
    ("std/json", "stringify"): ((2,), "a"),
    ("std/log", "debug"): (None, "c"),
    ("std/log", "error"): (None, "c"),
    ("std/log", "info"): (None, "c"),
    ("std/log", "warn"): (None, "c"),
    ("std/log", "with_fields"): (None, "c"),
    ("std/net", "close"): (None, "b"),
    ("std/net", "connect"): (None, "b"),
    ("std/net", "destroy"): (None, "b"),
    ("std/net", "listen"): ((1, 2,), "b"),
    ("std/net", "no_delay"): (None, "b"),
    ("std/net", "peer_address"): (None, "b"),
    ("std/net", "peer_port"): (None, "b"),
    ("std/net", "port"): (None, "b"),
    ("std/net", "send"): (None, "b"),
    ("std/net", "send_bytes"): (None, "b"),
    ("std/net", "stop"): (None, "b"),
    ("std/option", "Some"): (None, "a"),
    ("std/option", "from_optional"): (None, "a"),
    ("std/path", "join"): ((1,), "a"),
    ("std/random", "seeded"): (None, "c"),
    ("std/record", "set"): ((3,), "a"),
    ("std/result", "Err"): (None, "a"),
    ("std/result", "Ok"): (None, "a"),
    ("std/result", "all"): (None, "a"),
    ("std/schema", "schema"): (None, "c"),
    ("std/stream", "from"): (None, "c"),
    ("std/string", "join"): ((1,), "a"),
    ("std/taint", "expose"): (None, "c"),
    ("std/taint", "reveal_tainted"): (None, "c"),
    ("std/taint", "sanitize"): (None, "c"),
    ("std/taint", "taint"): (None, "c"),
    ("std/taint", "trust_unchecked"): (None, "c"),
    ("std/task", "all"): (None, "c"),
    ("std/task", "all_settled"): (None, "c"),
    ("std/task", "pool"): (None, "c"),
    ("std/task", "pool_settled"): (None, "c"),
    ("std/task", "race"): (None, "c"),
    ("std/test", "property"): (None, "c"),
    ("std/time", "debounce"): (None, "c"),
    ("std/tls", "connect"): ((1, 2, 3,), "b"),
    ("std/url", "decode_component"): ((1,), "b"),
    ("std/url", "encode_component"): (None, "b"),
    ("std/url", "format"): (None, "b"),
    ("std/url", "join"): ((1, 2,), "b"),
    ("std/url", "parse"): ((1,), "b"),
    ("std/url", "query_param"): (None, "b"),
    ("std/url", "query_params"): (None, "b"),
    ("std/url", "to_query"): (None, "b"),
    ("std/websocket", "close"): (None, "b"),
    ("std/websocket", "connect"): (None, "b"),
    ("std/websocket", "connect_with"): (None, "b"),
    ("std/websocket", "is_open"): (None, "b"),
    ("std/websocket", "listen"): ((1, 2, 3,), "b"),
    ("std/websocket", "on_binary"): ((1,), "b"),
    ("std/websocket", "on_close"): ((1,), "b"),
    ("std/websocket", "on_error"): ((1,), "b"),
    ("std/websocket", "on_message"): ((1,), "b"),
    ("std/websocket", "on_open"): ((1,), "b"),
    ("std/websocket", "port"): (None, "b"),
    ("std/websocket", "protocol"): (None, "b"),
    ("std/websocket", "send"): (None, "b"),
    ("std/websocket", "send_bytes"): (None, "b"),
    ("std/websocket", "stop"): (None, "b"),
}


def problems(loose: dict) -> list[str]:
    out = []
    for key, entry in sorted(loose.items()):
        name = f"{key[0]}::{key[1]}"
        if key not in LANDED:
            out.append(f"{name} is not in the allowlist as it landed; a new loose function needs a row that matches")
            continue
        positions, batch = LANDED[key]
        if entry.batch != batch:
            out.append(f"{name} moved from batch {batch} to batch {entry.batch}")
        if entry.positions is None and positions is not None:
            out.append(f"{name} had a row naming parameters {positions}; its entry now says it has none")
        if entry.positions is not None and positions is not None and not set(entry.positions) <= set(positions):
            extra = sorted(set(entry.positions) - set(positions))
            out.append(f"{name} names loose parameters {extra} the landed entry did not")
    return out


# The functions `stdlib_loose.WITHHELD` may name. Never add to this set
# without a ruling: `schema.schema` is refused at every call (record 391).
WITHHELD_LANDED = {("std/option", "from_optional"), ("std/schema", "schema")}

# The positions `stdlib_loose.EITHER_KIND` may name: `http.listen`'s handler
# (record 389) and the thunks of the five `std/task` joins (record 390), and
# nothing else. Never add to this table without a ruling.
EITHER_KIND_LANDED = {
    ("std/http", "listen"): (3,),
    ("std/task", "all"): (1,),
    ("std/task", "all_settled"): (1,),
    ("std/task", "pool"): (2,),
    ("std/task", "pool_settled"): (2,),
    ("std/task", "race"): (1,),
}


# The positions `stdlib_loose.FUNCTION_VALUE` may name: `time.debounce`'s
# function (record 391), and nothing else. Never add to this table without a
# ruling.
FUNCTION_VALUE_LANDED = {
    ("std/time", "debounce"): (2,),
}


def function_value_problems(function_value: dict) -> list[str]:
    out = []
    for key, positions in sorted(function_value.items()):
        allowed = FUNCTION_VALUE_LANDED.get(key, ())
        extra = sorted(set(positions) - set(allowed))
        if extra:
            out.append(f"{key[0]}::{key[1]} takes only a function at {extra}; "
                       "the form is limited to time.debounce's function")
    return out


def either_kind_problems(either: dict) -> list[str]:
    out = []
    for key, positions in sorted(either.items()):
        allowed = EITHER_KIND_LANDED.get(key, ())
        extra = sorted(set(positions) - set(allowed))
        if extra:
            out.append(f"{key[0]}::{key[1]} takes a function of either kind at {extra}; "
                       "the form is limited to http.listen's handler and the std/task joins' thunks")
    return out


def main() -> int:
    if len(LANDED) != 155:
        print(f"the landed table holds {len(LANDED)} entries; it was written with 155 and is never edited")
        return 1
    found = problems(stdlib_loose.LOOSE)
    for key in sorted(set(stdlib_loose.WITHHELD) - WITHHELD_LANDED):
        found.append(f"{key[0]}::{key[1]} is withheld without a row; a new std function needs a row that matches")
    found += either_kind_problems(stdlib_loose.EITHER_KIND)
    found += function_value_problems(stdlib_loose.FUNCTION_VALUE)
    for label, fv, want in [
        ("another function", {("std/timers", "after"): (2,)}, 1),
        ("another position", {("std/time", "debounce"): (1, 2)}, 1),
        ("the debounced function", {("std/time", "debounce"): (2,)}, 0),
    ]:
        got = len(function_value_problems(fv))
        if got != want:
            found.append(f"the function-value rule is broken: {label} gives {got} problem(s), not {want}")
    for label, either, want in [
        ("another function", {("std/time", "debounce"): (2,)}, 1),
        ("another position", {("std/http", "listen"): (2, 3)}, 1),
        ("another task position", {("std/task", "pool"): (1, 2)}, 1),
        ("the handler", {("std/http", "listen"): (3,)}, 0),
        ("the thunks", {("std/task", "all"): (1,), ("std/task", "pool_settled"): (2,)}, 0),
    ]:
        got = len(either_kind_problems(either))
        if got != want:
            found.append(f"the either-kind rule is broken: {label} gives {got} problem(s), not {want}")
    # The rule itself, on lists made to break it.
    Loose = stdlib_loose.Loose
    cases = [
        ("an added function", {("std/fs", "read_text"): Loose(None, "c", "x")}, 1),
        ("a moved batch", {("std/array", "contains"): Loose((2,), "b", "x")}, 1),
        ("an added position", {("std/array", "contains"): Loose((1, 2), "a", "x")}, 1),
        ("a row taken away", {("std/array", "contains"): Loose(None, "a", "x")}, 1),
        ("a narrowed entry", {("std/http", "listen"): Loose((3,), "b", "x")}, 0),
        ("a row added to a function with none", {("std/bytes", "slice"): Loose((3,), "c", "x")}, 0),
        ("nothing", {}, 0),
    ]
    for label, loose, want in cases:
        got = len(problems(loose))
        if got != want:
            found.append(f"the rule is broken: {label} gives {got} problem(s), not {want}")
    if found:
        print("\n".join(found))
        return 1
    print(f"stdlib allowlist OK: {len(stdlib_loose.LOOSE)} of the {len(LANDED)} landed entries remain")
    return 0


if __name__ == "__main__":
    sys.exit(main())
