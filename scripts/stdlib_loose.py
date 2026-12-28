"""Standard-library functions whose Glyph signature is looser than the runtime's.

`check_stdlib_signatures.py` reads every `std` function's declaration out of
`glyph-compiler/runtime/std/` with the pinned TypeScript, and fails when the
checker holds an argument to less than the runtime declares: a row with a `?`
where the runtime names a type, or no row at all while the runtime types a
parameter. `check --no-tsc` passes such a call and full `check` refuses it
(G895). Each entry here is one such function, as it stood when the gate
landed in 0.1.281, with the positions that are loose (`None` for a function
with no row), the batch its fix is scheduled in, and the gap in words.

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
    ("std/array", "contains"): Loose((2,), "a", 'parameter 2 is `?` where the runtime declares `T`'),
    ("std/array", "index_of"): Loose((2,), "a", 'parameter 2 is `?` where the runtime declares `T`'),
    ("std/array", "push"): Loose((2,), "a", 'parameter 2 is `?` where the runtime declares `T`'),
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
    ("std/dns", "ipv4"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/dns", "ipv6"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/dns", "lookup"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/dns", "mail"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/dns", "text"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/encoding", "base64_decode"): Loose(None, "c", 'no row; the runtime declares `encoded: string`'),
    ("std/encoding", "base64_encode"): Loose(None, "c", 'no row; the runtime declares `text: string`'),
    ("std/encoding", "base64url_decode"): Loose(None, "c", 'no row; the runtime declares `encoded: string`'),
    ("std/encoding", "base64url_encode"): Loose(None, "c", 'no row; the runtime declares `text: string`'),
    ("std/encoding", "hex_decode"): Loose(None, "c", 'no row; the runtime declares `encoded: string`'),
    ("std/encoding", "hex_encode"): Loose(None, "c", 'no row; the runtime declares `text: string`'),
    ("std/fetch", "del"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/fetch", "get"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/fetch", "head"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/fetch", "patch"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/fetch", "post"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/fetch", "put"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/fetch", "send"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `Fetch`'),
    ("std/fetch", "to_text"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `Response`'),
    ("std/http", "del"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/http", "form"): Loose(None, "b", 'no row; the runtime declares `req: Request`'),
    ("std/http", "get"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/http", "head"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/http", "header"): Loose((1, 2,), "b", 'parameter 1 is `?` where the runtime declares `Request`; parameter 2 is `?` where the runtime declares `string`'),
    ("std/http", "html"): Loose((1, 2,), "b", 'parameter 1 is `?` where the runtime declares `number`; parameter 2 is `?` where the runtime declares `string`'),
    ("std/http", "json"): Loose(None, "b", 'no row; the runtime declares `status: number`'),
    ("std/http", "listen"): Loose((1, 2, 3,), "b", 'parameter 1 is `?` where the runtime declares `string`; parameter 2 is `?` where the runtime declares `number`; parameter 3 is `?` where the runtime declares `Handler`'),
    ("std/http", "patch"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/http", "path"): Loose(None, "b", 'no row; the runtime declares `req: Request`'),
    ("std/http", "post"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/http", "put"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/http", "query"): Loose(None, "b", 'no row; the runtime declares `req: Request`'),
    ("std/http", "query_param"): Loose((1, 2,), "b", 'parameter 1 is `?` where the runtime declares `Request`; parameter 2 is `?` where the runtime declares `string`'),
    ("std/http", "raw"): Loose(None, "b", 'no row; the runtime declares `req: Request`'),
    ("std/http", "redirect"): Loose((1, 2,), "b", 'parameter 1 is `?` where the runtime declares `number`; parameter 2 is `?` where the runtime declares `string`'),
    ("std/http", "segments"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `Request`'),
    ("std/http", "send"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `Fetch`'),
    ("std/http", "text"): Loose(None, "b", 'no row; the runtime declares `status: number, body: string`'),
    ("std/http", "to_text"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `Response`'),
    ("std/http", "with_header"): Loose((1, 2, 3,), "b", 'parameter 1 is `?` where the runtime declares `Response`; parameter 2 is `?` where the runtime declares `string`; parameter 3 is `?` where the runtime declares `string`'),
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
    ("std/json", "discriminant"): Loose((2,), "a", 'parameter 2 is `?` where the runtime declares `string`'),
    ("std/json", "stringify"): Loose((2,), "a", 'parameter 2 is `?` where the runtime declares `{ indent?: number | undefined; } | undefined`'),
    ("std/log", "debug"): Loose(None, "c", 'no row; the runtime declares `message: string`'),
    ("std/log", "error"): Loose(None, "c", 'no row; the runtime declares `message: string`'),
    ("std/log", "info"): Loose(None, "c", 'no row; the runtime declares `message: string`'),
    ("std/log", "warn"): Loose(None, "c", 'no row; the runtime declares `message: string`'),
    ("std/log", "with_fields"): Loose(None, "c", 'no row; the runtime declares `level: Level, message: string, fields: Record<string, unknown>`'),
    ("std/net", "close"): Loose(None, "b", 'no row; the runtime declares `socket: Socket`'),
    ("std/net", "connect"): Loose(None, "b", 'no row; the runtime declares `host: string, port: number`'),
    ("std/net", "destroy"): Loose(None, "b", 'no row; the runtime declares `socket: Socket`'),
    ("std/net", "listen"): Loose((1, 2,), "b", 'parameter 1 is `?` where the runtime declares `string`; parameter 2 is `?` where the runtime declares `number`'),
    ("std/net", "no_delay"): Loose(None, "b", 'no row; the runtime declares `socket: Socket, enabled: boolean`'),
    ("std/net", "peer_address"): Loose(None, "b", 'no row; the runtime declares `socket: Socket`'),
    ("std/net", "peer_port"): Loose(None, "b", 'no row; the runtime declares `socket: Socket`'),
    ("std/net", "port"): Loose(None, "b", 'no row; the runtime declares `server: Server`'),
    ("std/net", "send"): Loose(None, "b", 'no row; the runtime declares `socket: Socket, text: string`'),
    ("std/net", "send_bytes"): Loose(None, "b", 'no row; the runtime declares `socket: Socket, data: Bytes`'),
    ("std/net", "stop"): Loose(None, "b", 'no row; the runtime declares `server: Server`'),
    ("std/option", "Some"): Loose(None, "a", 'no row; the runtime declares `value: T`'),
    ("std/option", "from_optional"): Loose(None, "a", 'no row; the runtime declares `v: T | undefined`'),
    ("std/path", "join"): Loose((1,), "a", 'parameter 1 is `Array<?>` where the runtime declares `readonly string[]`'),
    ("std/random", "seeded"): Loose(None, "c", 'no row; the runtime declares `seed: number`'),
    ("std/record", "set"): Loose((3,), "a", 'parameter 3 is `?` where the runtime declares `V`'),
    ("std/result", "Err"): Loose(None, "a", 'no row; the runtime declares `error: E`'),
    ("std/result", "Ok"): Loose(None, "a", 'no row; the runtime declares `value: T`'),
    ("std/result", "all"): Loose(None, "a", 'no row; the runtime declares `results: readonly Result<T, E>[]`'),
    ("std/schema", "schema"): Loose(None, "c", 'no row; the runtime declares `name: string, is_at: (value: unknown, depth: number) => value is T, parse_at: ((value: unknown, depth: number) => Result<T, Issue[]>) | undefined`'),
    ("std/stream", "from"): Loose(None, "c", 'no row; the runtime declares `values: readonly T[]`'),
    ("std/string", "join"): Loose((1,), "a", 'parameter 1 is `Array<?>` where the runtime declares `readonly string[]`'),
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
    ("std/tls", "connect"): Loose((1, 2, 3,), "b", 'parameter 1 is `?` where the runtime declares `string`; parameter 2 is `?` where the runtime declares `number`; parameter 3 is `?` where the runtime declares `number`'),
    ("std/url", "decode_component"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/url", "encode_component"): Loose(None, "b", 'no row; the runtime declares `text: string`'),
    ("std/url", "format"): Loose(None, "b", 'no row; the runtime declares `u: Url`'),
    ("std/url", "join"): Loose((1, 2,), "b", 'parameter 1 is `?` where the runtime declares `string`; parameter 2 is `?` where the runtime declares `string`'),
    ("std/url", "parse"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `string`'),
    ("std/url", "query_param"): Loose(None, "b", 'no row; the runtime declares `query: string, name: string`'),
    ("std/url", "query_params"): Loose(None, "b", 'no row; the runtime declares `query: string`'),
    ("std/url", "to_query"): Loose(None, "b", 'no row; the runtime declares `params: readonly Param[]`'),
    ("std/websocket", "close"): Loose(None, "b", 'no row; the runtime declares `socket: Socket`'),
    ("std/websocket", "connect"): Loose(None, "b", 'no row; the runtime declares `url: string`'),
    ("std/websocket", "connect_with"): Loose(None, "b", 'no row; the runtime declares `url: string, protocols: readonly string[]`'),
    ("std/websocket", "is_open"): Loose(None, "b", 'no row; the runtime declares `socket: Socket`'),
    ("std/websocket", "listen"): Loose((1, 2, 3,), "b", 'parameter 1 is `?` where the runtime declares `string`; parameter 2 is `?` where the runtime declares `number`; parameter 3 is `fn(?) -> void` where the runtime declares `(socket: Socket) => void`'),
    ("std/websocket", "on_binary"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `Socket`'),
    ("std/websocket", "on_close"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `Socket`'),
    ("std/websocket", "on_error"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `Socket`'),
    ("std/websocket", "on_message"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `Socket`'),
    ("std/websocket", "on_open"): Loose((1,), "b", 'parameter 1 is `?` where the runtime declares `Socket`'),
    ("std/websocket", "port"): Loose(None, "b", 'no row; the runtime declares `server: Server`'),
    ("std/websocket", "protocol"): Loose(None, "b", 'no row; the runtime declares `socket: Socket`'),
    ("std/websocket", "send"): Loose(None, "b", 'no row; the runtime declares `socket: Socket, text: string`'),
    ("std/websocket", "send_bytes"): Loose(None, "b", 'no row; the runtime declares `socket: Socket, data: Bytes`'),
    ("std/websocket", "stop"): Loose(None, "b", 'no row; the runtime declares `server: Server`'),
}
