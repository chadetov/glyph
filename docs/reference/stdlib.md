# Standard library reference

Every module in the Glyph v1 standard library, with exact signatures. Signatures
are written in Glyph terms.

**How to call it.** Functions are namespaced: `import std/array` then
`array.map(xs, f)`. A function can also be named-imported and then called bare:
`import std/io { println }` gives you `println("hi")`. Types and constructors
come in through named imports:
`import std/result { Result, Ok, Err }`, then `Ok(value)` and `Err(e)` are used
bare. A type and its static factory come in either way: `import std/time` gives
you `time.Duration` and `time.Duration.ms(5)`, `import std/time { Duration }`
gives you the bare `Duration` and `Duration.ms(5)`. Write both lines when you
want both spellings.

> This page is kept in step with the runtime by a drift-guard test
> (`glyph-cli/tests/stdlib_docs.rs`): every exported name in
> `glyph-compiler/runtime/std/*.ts` must appear here, so a new stdlib function
> can't ship undocumented.

## Which host each module runs on

There is no build target in Glyph, so the stdlib states where each module can
run. A module that imports a `node:` builtin at load time cannot go into a
browser bundle at all; one that only touches a host global when called loads
anywhere and fails at the call.

| Host | Modules |
|---|---|
| Any host (a page, a worker, node) | `array`, `bigint`, `bytes`, `collections`, `console`, `decimal`, `fetch`, `html`, `intl`, `json`, `log`, `math`, `nullable`, `option`, `random`, `record`, `regex`, `result`, `schema`, `set`, `storage`, `store`, `stream`, `string`, `taint`, `task`, `test`, `time`, `timers`, `url` |
| A browser page | `dom` |
| Node only | `crypto`, `dns`, `fs`, `http`, `io`, `net`, `path`, `sqlite`, `tls`, `websocket` import `node:` modules when they load; `process` and `encoding` load anywhere but call node's `process` and `Buffer` |

Every module in the first row is bundled with `esbuild --platform=browser` by a
test in the compiler's suite, so a `node:` import added to one of them fails the
build rather than a page.

HTTP is the one capability on both sides of the line. `std/fetch` is the client
and runs anywhere; `std/http` is the server, keeps the same client names for the
programs already written against it, and loads `node:http`. New code, and every
module a browser loads, writes `std/fetch`.

`storage` runs on any host because it degrades: with no `localStorage` a read is
`None` and a write is an `Err`. `dom` loads anywhere too, so a module that
imports it can still run under `glyph run` or an `@example`, but each of its
calls throws where there is no document. For a line of output from browser code,
use `std/console` or the prelude `print`; `std/io` is node's streams.

## Prelude (no import required)

These names are global; you use them without an import.

```
number.to_string(n: number) -> string         // format a number
number.parse(s: string) -> Result<number, string>   // parse, validating
print(message: string) -> void                 // quick line to stdout
assert(condition: bool) -> void                 // throw if false (used by @doc @run)
```

Ambient types (no import): `number`, `string`, `bool`, `void`, `Array<T>`,
`Record<K, V>`, `Schema<T>`, `Issue`.

## std/result

The error-handling core. A `Result` is `Ok(value)` or `Err(error)`; match on it,
or use the postfix `?` operator to propagate an `Err`.

```
type Result<T, E>
Ok(value: T) -> Result<T, E>                    // construct a success
Err(error: E) -> Result<T, E>                   // construct a failure
result.map(f: fn(T) -> U) -> Result<U, E>       // method: transform the Ok value
result.map_err(f: fn(E) -> F) -> Result<T, F>   // method: transform the Err value
```

## std/option

```
type Option<T>
Some(value: T) -> Option<T>                     // a present value
None                                            // the absent value (a constant)
option.from_optional(r.f)                       // a read that may be absent, as an Option (D102)
option.map(o: Option<T>, f: fn(T) -> U) -> Option<U>   // Some(f(value)), or None
option.unwrap_or(o: Option<T>, d: T) -> T       // the Some value, or d
option.ok_or(o: Option<T>, err: E) -> Result<T, E>   // Ok(value), or Err(err)
```

`Option` has no methods, so these are module functions: `o.map(f)` is
E0210. `map`'s callback is synchronous, so an `async fn` there is E0211, and
`unwrap_or`'s default has the option's own type. `ok_or` turns a missing value
into an error, so `option.ok_or(o, "missing")?` reads the value or returns the
`Err`.

`option.from_optional` takes a field declared `f?:` read with a plain dot, or a
`?.` chain, and nothing else. `undefined` becomes `None` and any other value
`Some(value)`, so `0`, `""` and `false` are `Some`. Its parameter is a read no
Glyph type spells, so it has no published signature. A value that is always
present is E0267 (write `Some(x)`), and so is an optional field that holds an
`Option` (write `b.o ?? None`).

## std/nullable

A value that is JSON `null` or a `T`, held as `T | null` at run time (D45). The
boundary type for a field a real API sends as `null`. It is not an `Option`:
there is no `match` on it, and the conversion is a call, so the place null
enters a program can be grepped for.

```
type Nullable<T>
to_option(n: Nullable<T>) -> Option<T>          // null becomes None, a value becomes Some(value)
from_option(o: Option<T>) -> Nullable<T>        // None becomes null, Some(value) becomes value
is_null(n: Nullable<T>) -> bool                 // true for null
none<T>() -> Nullable<T>                        // null
of<T>(value: T) -> Nullable<T>                  // value, as a Nullable
```

`none` and `of` build a `Nullable` directly, where the value is not coming
from an `Option`. `nullable.none()` emits as `null` itself, and
`nullable.none<string>()` as `(null as string | null)`. The usual place for
it is the initial value of a React element ref (see `std/dom`).

## std/array

Operations are value-oriented: they return new arrays and never mutate the input.

`Array` is covariant: writing through a wider name can store a value the narrower type excludes, as in TypeScript. Write through the narrowest name, or copy before widening.

`xs[i]` is typed `T` and is bounds-checked at run time: out of range it throws a
`RangeError` naming the index and the length, rather than handing back a value
that was never there. The type still says `T`, which is the same contract Rust's
`xs[i]` has, so the check is about *when* you find out rather than about the
type telling the whole truth. Reach for `array.get` when the index may be out of
range and the absence is something the program handles.

```
array.find<T>(xs, predicate: fn(T) -> bool) -> Option<T>
array.find_last<T>(xs, predicate: fn(T) -> bool) -> Option<T>  // the last match
array.filter<T>(xs, predicate: fn(T) -> bool) -> Array<T>
array.map<T, U>(xs, f: fn(T) -> U) -> Array<U>
array.zip<A, B, C>(a, b, f: fn(A, B) -> C) -> Array<C>
array.len<T>(xs) -> int
array.get<T>(xs, i: number) -> Option<T>   // the element at `i`, `None` when out of range
array.push<T>(xs, x: T) -> Array<T>             // returns a new array with x appended
array.concat<T>(a, b) -> Array<T>
array.reverse<T>(xs) -> Array<T>
array.slice<T>(xs, start: number, end?: number) -> Array<T>
array.any<T>(xs, predicate: fn(T) -> bool) -> bool
array.all<T>(xs, predicate: fn(T) -> bool) -> bool   // true on []; stops at the first false
array.contains<T>(xs, value: T) -> bool
array.sort<T>(xs, compare: fn(T, T) -> number) -> Array<T>
array.fold<T, A>(xs, init: A, f: fn(A, T) -> A) -> A
array.fold_while<T, A>(xs, init: A, f: fn(A, T) -> A, done: fn(A) -> bool) -> A  // stops before the next element once done(acc)
array.try_fold<T, A, E>(xs, init: A, f: fn(A, T) -> Result<A, E>) -> Result<A, E>  // the first Err is the result
array.max(xs: Array<number>) -> Option<number>          // None on an empty array
array.min(xs: Array<number>) -> Option<number>          // None on an empty array
array.sum(xs: Array<number>) -> number                  // 0 on an empty array
array.max_by<T>(xs, key: fn(T) -> number) -> Option<T>  // ties go to the first element
array.min_by<T>(xs, key: fn(T) -> number) -> Option<T>  // ties go to the first element
array.index_of<T>(xs, value: T) -> Option<int>
array.flat_map<T, U>(xs, f: fn(T) -> Array<U>) -> Array<U>
array.range(count: number) -> Array<int>                       // [0, 1, ..., count-1]
array.range_from(start: number, end: number) -> Array<int>     // [start, ..., end-1]
```

`fold` takes the callback last, so it reads like the rest of the module; the
callback gets `(acc, x)` and no index.

`fold_while` is `fold` that can stop. Before each element is consumed, `done(acc)`
is asked whether the answer is already known; when it is, the accumulator is
returned and the rest of the array is never visited (`done(init)` true returns
`init` with nothing consumed). That is the shape of alpha-beta pruning, of a
budget that runs out, and of every search that knows when it is finished.
Written over `fold`, each of those evaluates the whole array and looks correct
doing it. The stop signal is a separate predicate rather than a `Step<A>`
continue-or-stop type, because a generic stdlib union would be the first of its
kind and a `match` over one gets no exhaustiveness check today.

```glyph
module main

import std/array
import std/io

type Budget = { spent: int, taken: int }

fn spend(b: Budget, cost: int) -> Budget {
  return { spent: b.spent + cost, taken: b.taken + 1 }
}

fn exhausted(b: Budget) -> bool {
  return b.spent >= 10
}

pub fn main() -> void {
  let start: Budget = { spent: 0, taken: 0 }
  let b = array.fold_while([4, 5, 6, 7], start, spend, exhausted)
  // spent=15 taken=3: the 7 was never visited
  io.println("spent=${number.to_string(b.spent)} taken=${number.to_string(b.taken)}")
}
```

`try_fold` is `fold` whose step can fail. The first `Err` the callback returns is
the result and the elements after it are never visited; a run with no `Err` is
`Ok` of the final accumulator. The error type is bound from the callback's
declared return, so the call is a prelude `Result`: a `match` over it is held to
an `Err` arm (E0200), and `?` accepts it.

```glyph
module main

import std/array
import std/io

fn add_positive(sum: int, x: int) -> Result<int, string> {
  return match x < 0 {
    true => Err("negative ${number.to_string(x)}"),
    false => Ok(sum + x),
  }
}

pub fn main() -> void {
  match array.try_fold([1, 2, 0 - 1, 4], 0, add_positive) {
    Ok(total) => io.println("total ${number.to_string(total)}"),
    Err(e) => io.println(e),   // "negative -1"; the 4 is never visited
  }
}
```

`max`, `min`, `max_by` and `min_by` are the reductions `fold` makes you spell
out. Picking the highest-scoring element of an array is what every search,
ranking and scheduler does, and written by hand it is four lines of `match acc`
that type-check whether or not the seed and the comparison direction are right,
so the compiler cannot catch a mistake in them. `max_by` and `min_by` take a key
function, which is the general shape; `max`, `min` and `sum` over
`Array<number>` are the cases where the key is the element.

All four return an `Option` because an empty array has no maximum. Returning 0,
or -Infinity, would be a stand-in for an answer that does not exist, and the
caller who forgets to check gets a wrong number rather than a diagnostic; the
`None` arm is the compiler asking what the empty case means. `sum` returns a bare
number because the sum of no numbers is 0, which is a real answer. On ties,
`max_by` and `min_by` return the first element that achieves the extreme, so
input order decides and a caller can rely on it. `key` is called once per
element, left to right.

`index_of` compares with `===`, like `contains`, so for records use `find` with
an explicit comparison, and it returns an `Option` whose missing-`None`-arm case
Glyph does not yet catch (see the note at the end of `std/string`). `flat_map`
flattens one level. `range`/`range_from` are the counted loop `for` has no other
source for (`for i in array.range(n)`).
`range` clamps its count the way `string.repeat` does, so a negative count gives
`[]` and a fractional one truncates. `range_from`'s second argument is an
exclusive end bound, the same reading `array.slice` and `string.slice` give a
second numeric argument: `range_from(2, 5)` is `[2, 3, 4]`, and an end at or
below `start` gives `[]`.

## std/string

```
string.from(value) -> string                    // any value to its string form
string.join(parts: Array<string>, separator: string) -> string
string.split(s: string, separator: string) -> Array<string>
string.len(s: string) -> int
string.trim(s: string) -> string
string.lower(s: string) -> string
string.upper(s: string) -> string
string.contains(s: string, substring: string) -> bool
string.starts_with(s: string, prefix: string) -> bool
string.ends_with(s: string, suffix: string) -> bool
string.repeat(s: string, count: number) -> string
string.pad_start(s: string, width: number, pad?: string) -> string
string.pad_end(s: string, width: number, pad?: string) -> string
string.slice(s: string, start: number, end?: number) -> string
string.index_of(s: string, needle: string, from?: number) -> Option<int>
string.replace_all(s: string, from: string, to: string) -> string
string.trim_start(s: string) -> string
string.trim_end(s: string) -> string
string.char_at(s: string, i: number) -> Option<string>       // the whole character at index i
string.code_point_at(s: string, i: number) -> Option<int>    // its code point
string.chars(s: string) -> Array<string>                     // each whole character
```

Indices are UTF-16 code units, the same space `len` uses, and
negative `slice` indices count back from the end exactly as `array.slice` does.
No function here hands back half of a surrogate pair, because the half reads as
a character right up to the point where it is written out. `char_at` and
`code_point_at` take a code-unit index and return the whole character that
starts there, as a one- or two-unit string or as its code point. They answer
`None` when the index is not an integer or is out of range (a negative index
included), and when it falls on the second half of a pair or on a lone
surrogate. On `"a😀"`, `char_at` at 1 is `Some("😀")` and at 2 is `None`. They
are the `Option` forms of `s.at(i)` and `s.codePointAt(i)`, which E0242 refuses
(G392). `slice` and its method spelling `s.slice(a, b)`
cut only between characters, and `s[i]` and `s.charAt(i)` give the whole
character that starts at `i` (G428). On `"a😀"`, `slice(s, 1, 3)` and `s[1]`
are `"😀"`; `slice(s, 2, 3)`, `slice(s, 0, 2)`, `s[2]` and `s.charAt(2)` throw a
`RangeError` that names the index, as an array read past the end does.
`s.substring(a, b)` cuts the same way, with `substring`'s own reading of its
bounds (a negative bound is 0, and the two are swapped when the first is the
larger), and `split(s, "")` splits into whole characters:
`split("a😀b", "")` is `["a", "😀", "b"]` (G919). To
step through a string by character, write `for c in s`, or call `chars(s)`,
which gives the characters in order (`chars("a😀b")` is `["a", "😀", "b"]`);
neither ever stops on the half of a pair. A program that has to walk
codepoints (a percent-encoder, a width calculator) can also encode to bytes
first with `encoding.hex_encode` and read two hex digits at a time;
`examples/apps/shortlink/main.glyph` does that in its slug encoder.
Two functions diverge from their TypeScript namesakes on purpose: `repeat`
clamps a negative count to `""` where TS throws, which is what makes
`repeat(pad, width - len(s))` safe, and `index_of` returns `None` instead of
`-1`. `replace_all` replaces every occurrence; there is no first-only form.
`pad_start` and `pad_end` leave a string that is already at least `width` long
untouched, and default the pad to a single space.

The string methods TypeScript marks deprecated (`substr`, `trimLeft`,
`trimRight`, and the HTML builders such as `bold` and `link`) still work, and
each draws warning E0244 with the spelling to use instead: `s.slice(1, 3)` for
`s.substr(1, 2)`, `s.trimStart()` for `s.trimLeft()`, and a template string
such as `"<b>${s}</b>"` for `s.bold()`. `substr` takes a length where `slice`
takes an end, so the two agree only when the start and the length are whole
numbers of zero or more: `s.substr(0.5, 0.6)` is `""`, and `s.slice(0.5, 1.1)`
is one character.

Glyph's checker models the return type of the `std/string` and `std/array`
functions, so a `match` on `string.index_of` or `array.index_of` that leaves out
the `None` arm is E0200. That holds for the six functions with an optional
trailing argument (`string.slice`, `string.index_of`, `string.pad_start`,
`string.pad_end`, `array.slice`, `json.stringify`) too: the arity check takes a
range, so a call that omits the last argument passes and one with too few or too
many is E0213. `glyph llms --json` lists each legal arity of these rows under
`call_forms`, since a Glyph function type cannot spell an optional parameter.

## std/io

```
io.println(message: string) -> void             // stdout, with newline
io.eprintln(message: string) -> void            // stderr, with newline
io.print(message: string) -> void               // stdout, no newline (a prompt)
io.eprint(message: string) -> void              // stderr, no newline
io.is_terminal() -> bool                        // is stdout a terminal, not a pipe
io.stdin_is_terminal() -> bool                  // is a person typing, not a file piped in
io.read_line() -> Option<string>                // one line from stdin (None at EOF); for a file, fs.open_lines
io.read_to_string() -> string                   // the rest of stdin
io.inspect(value: unknown) -> void              // pretty-print any value to stderr (debugging)
io.render(value: unknown) -> string             // the same rendering as a string
```

`print` is what a prompt needs: `> ` with the answer typed on the same line.
It shares a stream with `println`, so mixing them keeps their order. On a
terminal the write is synchronous and the prompt appears before the read that
follows it.

`is_terminal` and `stdin_is_terminal` are the predicate behind colouring
output, drawing a progress line, or deciding whether to prompt at all. Without
them a program has to be told by a flag, and the default is wrong half the time.

`read_line` returns as soon as a full line has arrived, so a prompt/read/respond
loop answers while the writer is still connected. It does not wait for the
stream to close. A trailing `\r` is stripped, so CRLF input yields the same
lines as LF, and input that ends without a newline still hands back that last
partial line once before `None`.

`read_to_string` drains the same buffer, so it returns whatever stdin has left:
call it first and you get all of stdin, call it after some `read_line`s and you
get the rest.

## std/json

```
json.parse<T>(text: string) -> Result<T, Array<Issue>>          // checks the value against T; see below
json.parse_with<T>(text: string, schema: Schema<T>) -> Result<T, Array<Issue>>
json.stringify(value, options?: { indent: number }) -> string
json.discriminant(value: unknown, field: string) -> Option<string>  // read a string discriminator property; dispatch a discriminated union
```

`json.parse<T>(text)` checks the decoded value against `T` before it returns
`Ok`, in both import spellings: `import std/json` then `json.parse<T>`, and
`import std/json { parse }` then `parse<T>`. The two compile to the same check.

- A record or union is checked by its `T.schema`, and an `Array` of one (or an
  alias of that `Array`, `type Rows = Array<Row>`) by `T.schema.array()`, so a
  failure reports the field's path (`2.port`). An alias imported from another
  module validates when its body names only types that module declares and
  exports. A body that names a type the module imports, keeps private or
  applies as a generic is E0304 for now; following it into the declaring module
  is planned for 0.1.140. Those names are never read in your module's scope,
  where a type of the same name would be the wrong one.
- Any other `T` (`number`, `int`, a string-literal union, `Option<User>`,
  `Nullable<User>`, `Record<string, int>`) gets the check a record field of that
  type gets. `json.parse<int>("2.5")` is an `Err`. A container of `unknown` is
  checked by its shape: `json.parse<Array<unknown>>("{}")` is an `Err`.
- If `T` is a record with a field that has no runtime check (an `extern_ts`
  type, a host handle), or contains one, the call is E0304, as `T.parse` is.
- If `T` itself has no runtime check (a type parameter, an `extern_ts` type, a
  package type, an interface, `Result`, a generic tagged union, or an `Option`,
  `Nullable` or `Record` of one), the call is E0304 too, and the note names
  which. Take a `Schema<T>` and call `json.parse_with(text, schema)` instead.
- A value nested more than 1000 objects and arrays deep is an `Err` with one
  issue, `code: "depth"`, rather than a stack overflow (D50). Decoding itself
  has no limit; only the check refuses.
- `json.parse` validates only where it is called by name. A `json.parse` value
  (`let p = json.parse`) takes no type arguments, which is E0233, and returns
  `unknown`.

`json.parse(text)` with no type argument returns `Result<unknown, Array<Issue>>`
and checks nothing beyond the JSON syntax; `json.parse<unknown>` is the same
read. No written `T` other than `unknown` is cast.

## std/url

Parse, build and resolve URLs, and percent-encoding both ways, over the host's
WHATWG parser (the same one `fetch` and a browser use). No node dependency, so
it runs in a Web Worker.

```
type Url = { scheme: string, host: string, port: Option<int>,
             path: string, query: string, fragment: Option<string> }
type Param = { key: string, value: string }
url.parse(text: string) -> Result<Url, string>            // absolute URLs only
url.join(base: string, relative: string) -> Result<Url, string>   // resolves ../ and //host
url.format(u: Url) -> string
url.query_params(query: string) -> Array<Param>           // in order, repeats kept
url.query_param(query: string, name: string) -> Option<string>
url.to_query(params: Array<Param>) -> string
url.encode_component(text: string) -> string
url.decode_component(text: string) -> Result<string, string>
```

`Url` is a record, not an opaque handle, so its parts are ordinary fields you
match and grep. That is the opposite of `std/net`'s `Socket`, for the opposite
reason: a socket is a live resource with no meaningful parts, a parsed URL is
data. `query` and `fragment` carry no leading `?` or `#`, and `port` is `None`
when the URL leaves it to the scheme, so `format` does not turn `https://x/`
into `https://x:443/`.

**Use this rather than splitting the string yourself.** `https://evil.com@example.com/`
has host `example.com`, and a hand-rolled parser that looks for the first `.` or
the text before the first `/` gets that wrong in the direction that matters.

`Url` has no field for a username or a password, so `parse` drops them and
`format` never writes them: `url.format(url.parse("https://u:p@x.test/")?)` is
`https://x.test/`. A parsed URL is a value programs log, print and put in
error messages, and credentials carried along with it would leak through all
three. A program that needs them reads them before parsing.

`query_params` answers an array rather than a `Record` because `?tag=a&tag=b` is
legal and a map would silently drop one. Values are percent-decoded and `+`
counts as a space, which is what a form post sends. A malformed escape there
decodes to itself rather than failing the whole read; `decode_component` is the
strict form that tells you.

**`join`'s `Err` branch comes from the base argument, not the relative one.**
Against a valid base, the WHATWG parser treats anything that is not itself a
URL as a relative path, so `join("https://x.test/feed.xml", ":::")` is
`Ok(https://x.test/:::)` rather than an error. Only a `base` the parser cannot
resolve fails: `join("not a base", "/x")` is
`Err(cannot resolve "/x" against "not a base")`. A caller that writes an `Err`
arm expecting it to catch a malformed link will find it unreachable there; the
signature cannot be tightened without lying about the base, so the arm still
has to exist, it just never fires on a bad `relative`.

## std/dns

Name lookups. Every one is async and returns a `Result`, because a lookup fails
for ordinary reasons: the name does not exist, the resolver did not answer, the
record type is not present. Node throws for all of those.

```
type MailHost = { priority: int, host: string }
dns.lookup(hostname: string) -> Result<string, string>          // async
dns.ipv4(hostname: string) -> Result<Array<string>, string>     // async
dns.ipv6(hostname: string) -> Result<Array<string>, string>     // async
dns.text(hostname: string) -> Result<Array<string>, string>     // async
dns.mail(hostname: string) -> Result<Array<MailHost>, string>   // async
```

**`lookup` and `ipv4` are not the same question.** `lookup` asks the operating
system, so it sees `/etc/hosts` and whatever the resolver is configured to do,
which is what you want before dialling: a name pointed at `127.0.0.1` for local
development resolves there. `ipv4` queries DNS directly and ignores all of that,
which is what you want when the question is about the record itself.

`text` joins the 255-byte chunks DNS splits a long TXT record into, so an SPF
record or a verification token arrives as one string rather than several.

## std/tls

TCP with the certificate checked. A TLS socket **is** a `net.Socket`, so
everything in `std/net` applies to it and only `connect` differs.

```
tls.connect(host: string, port: int, timeout_ms: int) -> Result<Socket, string>   // async
```

Verification is on and there is no argument to turn it off, because "disable
certificate validation" is a line that gets added to make development work and
then ships. `connect` resolves after the handshake, so an `Ok` means the peer
proved it is who it said; an expired certificate, a name mismatch or an untrusted
issuer is the `Err`. That is the difference from `net.connect`, which returns
immediately: a plain socket has nothing to fail at yet, and a caller that writes
a password to an unverified peer has already lost.

**`timeout_ms` is required, and 0 is not a way to ask for no bound.** A peer that
accepts the TCP connection and then sends nothing never finishes the handshake,
and there is no handle to abort the attempt: the dial would sit pending, neither
`Ok` nor `Err`, with a socket holding node's event loop open for the life of the
process. Racing a `timers.sleep` against it does not bound it either, because
the losing dial is the thing pinning the loop. The bound lives on the dial
because that is the only place that can destroy the socket.

The clock starts at the call rather than at the handshake, so a slow TCP connect
spends the same budget, and a deadline that passes is an `Err` like any other
failure. What is tested is the socket phase: the deadline destroys the socket
and the process exits without waiting on it. A dial still resolving a name when
the deadline passes is not tested, and there is nothing for `destroy` to reach
in that phase, so such a dial may answer on time and still hold the process open
until the resolver replies.

Both ends of the range are checked, and both refusals are usage errors that read
as usage errors: they do not carry the `host: ` prefix the network failures use.
0 or less is `a TLS dial needs a deadline greater than 0ms, got 0`. Anything past
2147483647ms is refused too, because node clamps a longer `setTimeout` delay to
one millisecond instead of rejecting it, and a dial asked to wait 35 days that
fails after a millisecond and blames the 35 days is worse than one that hangs.
Neither is caught at compile time: the stdlib signature table carries arity
and a return type, not a parameter's type or a literal range (G52), so the
check runs where the value is.

There is no TLS **server** here. One needs a certificate and a private key, which
means a file format, a renewal story and a cipher policy, and shipping those
half-done is worse than not shipping them. Terminate TLS in front of a
`std/net` or `std/http` server.

## std/net

TCP: a server that accepts many clients, and a client that talks to one. Events
are individual functions, as in `std/websocket`, so no callback parameter needs
narrowing and there is no event-name string to misspell.

```
type Socket                                       // one connection
type Server                                       // a listening server
type ServerErrorKind = "in_use" | "denied" | "unavailable" | "other"
type ServerError = { kind: ServerErrorKind, message: string, code: string }
net.listen(host: string, port: int, on_connection: fn(Socket) -> void)
    -> Result<Server, ServerError>                // async; resolves when BOUND
net.stop(s: Server) -> void                       // graceful; safe to call twice
net.port(s: Server) -> int                        // the port, including one 0 picked
net.on_stop(s: Server, handler: fn() -> void) -> void
net.on_server_error(s: Server, handler: fn(ServerError) -> void) -> void
net.connect(host: string, port: int) -> Socket
net.on_connect(s: Socket, handler: fn() -> void) -> void
net.on_text(s: Socket, handler: fn(string) -> void) -> void      // whole characters only
net.on_data(s: Socket, handler: fn(Bytes) -> void) -> void       // raw octets
net.on_close(s: Socket, handler: fn() -> void) -> void
net.on_error(s: Socket, handler: fn(string) -> void) -> void
net.send(s: Socket, text: string) -> void
net.send_bytes(s: Socket, data: Bytes) -> void
net.close(s: Socket) -> void                      // finish writing, then close
net.destroy(s: Socket) -> void                    // drop now, discarding what is queued
net.no_delay(s: Socket, enabled: bool) -> void    // Nagle off, for an interactive protocol
net.peer_address(s: Socket) -> Option<string>
net.peer_port(s: Socket) -> Option<int>
```

**A server is a resource.** `listen` resolves when the socket is *bound*, so an
`Ok` means the port is yours and an `Err` says why it is not, from the call that
tried to take it. `stop` ends it, `on_stop` says when it ended, and stopping
twice does nothing. The process stays alive while a listener is pending, so a
server nobody stops runs for the life of the program with nothing awaiting it:

```
match await net.listen("127.0.0.1", 4000, fn(sock: Socket) { greet(sock) }) {
  Ok(server) => io.println("on ${number.to_string(net.port(server))}"),
  Err(e) => match e.kind {
    "in_use" => io.eprintln("port taken"),
    "denied" => io.eprintln("not allowed to bind that port"),
    "unavailable" => io.eprintln("no such address here"),
    "other" => io.eprintln(e.message),
  },
}
```

**`host` has no default, deliberately.** `"127.0.0.1"` accepts only local
connections; `"0.0.0.0"` accepts from anywhere on the network. Node's default is
the second, and a standard library that will not ship a switch for turning off
certificate checking should not quietly expose a port either.

**Handlers are sync.** Every handler above, the connection handler `listen`
takes included, is a `fn(...) -> void` that the socket calls without waiting.
An `async fn` there is E0211; start async work from a sync handler with
`task.detach(async fn() -> void { ... })`, which reports a failure instead of
losing it. The same holds for `std/websocket`.

**Pick `on_text` or `on_data`.** TCP is a stream of octets with no message
boundaries, so a multi-byte character can be split across two packets. `on_text`
holds a decoder per socket and emits whole characters, and reports whatever is
still incomplete when the connection ends rather than dropping it. `on_data`
hands over the octets untouched. Registering both is fine; both see every byte.

There is no message framing here, because TCP has none: two `send` calls can
arrive as one `on_text`, and one `send` can arrive as two. Carry your own
delimiter (`examples/apps/chat/framing.glyph` is a newline framer in 60 lines).

A socket the server hands you cannot kill the process: `listen` attaches a
default error handler to every accepted connection before your handler sees it,
so a peer that resets mid-write is an event rather than an uncaught throw.
`on_error` adds reporting on top of that. A server error *after* the bind goes
to `on_server_error`, or to stderr when nothing asked for it.

There is no `serve`. It resolved only when the server closed, nothing could
close one, and because a `match` on a `Result` must be exhaustive every caller
was forced to write an arm that could never run.

## std/bytes

An immutable sequence of octets, and the codecs between octets and text. This is
the type to reach for whenever the data is not text: a PNG's first byte is 137,
which is not valid UTF-8 on its own, so a binary file read as a string is corrupt
before your program sees it, and an HMAC key routed through one computes a
different MAC than the specification says.

```
type Bytes                                        // a Uint8Array at run time
type BytesError = { message: string, index: int } // index is a position in the rejected input
bytes.empty -> Bytes
bytes.from_array(xs: Array<int>) -> Result<Bytes, BytesError>   // rejects anything outside 0..255
bytes.to_array(b: Bytes) -> Array<int>
bytes.from_text(text: string) -> Bytes            // UTF-8 encode; total
bytes.to_text(b: Bytes) -> Result<string, BytesError>           // UTF-8 decode; rejects, never substitutes
bytes.len(b: Bytes) -> int
bytes.get(b: Bytes, i: int) -> Option<int>
bytes.slice(b: Bytes, start: int, end?: int) -> Bytes           // a copy; bounds clamp
bytes.concat(a: Bytes, b: Bytes) -> Bytes
bytes.join(parts: Array<Bytes>) -> Bytes          // many, in one allocation
bytes.equals(a: Bytes, b: Bytes) -> bool          // by value; `==` compares references
bytes.index_of(haystack: Bytes, needle: Bytes) -> Option<int>
bytes.starts_with(b: Bytes, prefix: Bytes) -> bool
bytes.to_hex(b: Bytes) -> string                  // lowercase, two characters per octet
bytes.from_hex(encoded: string) -> Result<Bytes, BytesError>
bytes.to_base64(b: Bytes) -> string               // RFC 4648 §4, padded
bytes.from_base64(encoded: string) -> Result<Bytes, BytesError>
bytes.to_base64url(b: Bytes) -> string            // RFC 4648 §5: `-_`, no padding
bytes.from_base64url(encoded: string) -> Result<Bytes, BytesError>
bytes.to_base32(b: Bytes) -> string               // RFC 4648 §6, uppercase, padded
bytes.from_base32(encoded: string) -> Result<Bytes, BytesError>  // either case; padding optional
```

Every decode returns a `Result` because every one of them can be handed input
that is not what it claims to be, and the alternative is silence. Node's
`Buffer.from("zz", "hex")` returns an empty buffer and reports success;
`Buffer.from` under base64 skips any character outside the alphabet, so a
base64url string decodes to quietly wrong bytes. These refuse instead, and
`index` says where:

```
match bytes.from_hex(input) {
  Ok(b) => use(b),
  Err(e) => io.eprintln("${e.message} at ${number.to_string(e.index)}"),
}
```

`to_text` is the same rule on the other side. `Buffer.toString("utf8")`
substitutes U+FFFD for a malformed sequence and reports success, which turns a
truncated read into plausible-looking text; `to_text` returns the index of the
first byte that cannot be part of a valid sequence.

One valid sequence does not reach the text. `to_text` leaves out a UTF-8 byte
order mark (`EF BB BF`) at the start, which some Windows programs write in front
of a file, so `json.parse` reads such a file through `fs.read_bytes` and
`to_text`. `fs.read_text` keeps the mark as the first character, and `json.parse`
refuses it. When the exact octets matter, keep the `Bytes`: encoding the text
again does not bring the mark back.

**A `Bytes` that came off the network is a view, not a copy.** `net.on_data` and
`websocket.on_binary` hand over a window onto node's pooled read buffer, which is
8 KiB whatever the frame's size, so keeping a 20-byte frame keeps the whole pool
block alive. Holding one frame per connection therefore costs 8 KiB per
connection. `bytes.slice` returns a real copy, so slicing what you keep releases
the rest.

Nothing here mutates its argument, and nothing here touches a host API:
`Uint8Array`, `TextEncoder` and `TextDecoder` are the whole of it, so a bundle
that reaches only for `std/bytes` still runs in a Web Worker.

Reading a multi-byte integer out of a buffer is deliberately absent. D36's
operators do it in ordinary Glyph, and past 32 bits a shift is the wrong tool
anyway, so a big-endian read divides:

```
fn u32_be(b: bytes.Bytes, at: int) -> int {
  return (byte(b, at) * 16777216) + (byte(b, at + 1) * 65536)
    + (byte(b, at + 2) * 256) + byte(b, at + 3)
}
```

## std/fs

Synchronous file I/O and directory inspection. Errors are values: match on
`e.kind` to recover.

```
type ErrorKind =
  | NotFound | IsADirectory | NotADirectory | PermissionDenied | AlreadyExists
  | Other({ code: string })                    // the raw errno for everything unnamed
type FsError = { kind: ErrorKind, message: string }
type FileInfo = { is_dir: bool, is_file: bool, size: int, modified: int }  // size in bytes, modified in epoch ms
fs.read_text(path: string) -> Result<string, FsError>
type WriteOptions = { create?: "always" | "exclusive", follow_links?: bool }   // written inline; both optional
fs.write_text(path: string, contents: string, options?: WriteOptions) -> Result<void, FsError>
fs.append_text(path: string, contents: string, options?: WriteOptions) -> Result<void, FsError>   // append, creating the file; the primitive for an append-only log
fs.make_dir(path: string) -> Result<void, FsError>                        // create the dir and any parents; idempotent (`mkdir -p`)
fs.exists(path: string) -> bool
fs.remove(path: string) -> Result<void, FsError>
fs.read_dir(path: string) -> Result<Array<string>, FsError>               // entry names, not full paths; not recursive
fs.is_dir(path: string) -> bool                                           // false for a missing or unreadable path
fs.stat(path: string) -> Result<FileInfo, FsError>                        // follows symlinks
fs.read_bytes(path: string) -> Result<Bytes, FsError>                     // the octets, undecoded
fs.write_bytes(path: string, contents: Bytes, options?: WriteOptions) -> Result<void, FsError>
fs.append_bytes(path: string, contents: Bytes, options?: WriteOptions) -> Result<void, FsError>
type LineReader                                                           // a file open for reading line by line; opaque
fs.open_lines(path: string) -> Result<LineReader, FsError>                // a directory opens and fails on the first next_line
fs.next_line(r: LineReader) -> Result<Option<string>, FsError>            // the next line without its `\n` (and a `\r` before it); Ok(None) at the end
fs.close_lines(r: LineReader) -> void                                     // for stopping early; idempotent
```

The `_text` calls decode and encode as UTF-8. Use the `_bytes` calls for any
file that is not text: `read_text` on a PNG replaces every byte that is not
valid UTF-8 with U+FFFD and reports success. When you have octets that ought to
be text, `bytes.to_text` converts and says where it is not.

The five named kinds cover what a filesystem program recovers from. EACCES and
EPERM both arrive as `PermissionDenied`, so those two raw codes are the ones you
cannot recover; every other unnamed errno keeps its code on `Other`. The
typechecker knows this shape, so a `match e.kind` is held to the same
exhaustiveness bar as a union you declared yourself: cover all six kinds and no
`else` arm is needed, omit one and the build fails with E0200 on
`fs.ErrorKind`. `e.kind` and `e.message` are checked members too, so a typo is
E0210 rather than a `tsc` error.

```
fn reason(e: fs.FsError) -> string {
  return match e.kind {
    fs.ErrorKind.NotFound => "no such file or directory",
    fs.ErrorKind.PermissionDenied => "permission denied",
    fs.ErrorKind.IsADirectory => "is a directory",
    fs.ErrorKind.NotADirectory => "not a directory",
    fs.ErrorKind.AlreadyExists => "already exists",
    fs.ErrorKind.Other({ code }) => "unrecognized error ${code}",
  }
}
```

The four writes take an options record last. Left out, a write creates the
file or replaces it, and follows a symbolic link at the path to its target,
which is right for a configuration file reached through a link. `create:
"exclusive"` creates the file only when nothing is at the path, else `Err`
with `AlreadyExists`. `follow_links: false` refuses a link at the path, `Err`
with `Other` and the host's code (`ELOOP`). A link in a folder above the path
is followed either way; `path.within` is the check for those. Where the path
or its folder is not trusted (a shared temporary folder, an upload folder),
write with both:

```
fn save(name: string, body: string) -> string {
  return match path.within("uploads", name) {
    Ok(p) => match fs.write_text(p, body, { create: "exclusive", follow_links: false, }) {
      Ok(_) => "saved",
      Err(e) => e.message,
    },
    Err(e) => e.message,
  }
}
```

`read_dir` returns names in whatever order the OS gives, which differs across
platforms and filesystems. Sort them when the output has to be reproducible.
Walking a tree is `read_dir` + `is_dir` + `path.join([dir, name])`; there is no
`walk` or glob helper.

```
fs.read_dir(dir).map(fn(names: Array<string>) {
  return array.filter(names, fn(n: string) { return fs.is_dir(path.join([dir, n])) })
})
```

`read_text` holds the whole file. `open_lines` holds one 64 KiB chunk per open
reader and hands out one line at a time, which is what a merge of sorted files,
a log scan, or anything else that must not have the file in memory needs.
`next_line` answers `Result<Option<string>, FsError>` rather than
`Option<string>`: `Ok(Some(line))` is a line, `Ok(None)` is the end of input,
and a read error is `Err`, so a disc failing at line 400,000 is a value the
`match` has to handle and not a shorter file. The typechecker knows the shape,
so a `match` with the two `Ok` arms and no `Err` arm is E0200. Reaching the end
closes the descriptor, and so does a read error; `close_lines` is for stopping
before the end, and calling it twice is fine. Nothing tracks a reader: close it
or let `next_line` reach the end.

The reads block. A `next_line` that has to refill waits for the disc with the
event loop stopped, the same way `read_text` does, so the reader is for a
command-line program and not for one that also serves a socket or an HTTP
request.

A three-way merge of sorted files, holding one line per source and never a
file. The recursion advances only the reader whose head was written out:

```glyph
module merge

import std/fs
import std/io
import std/option { Option, Some, None }
import std/result { Result, Ok, Err }

type Pick = "a" | "b" | "c" | "done"

fn before(x: string, y: Option<string>) -> bool {
  return match y {
    None => true,
    Some(v) => x <= v,
  }
}

fn pick(a: Option<string>, b: Option<string>, c: Option<string>) -> Pick {
  return match a {
    Some(x) => match before(x, b) && before(x, c) {
      true => "a",
      false => pick(None, b, c),
    },
    None => match b {
      Some(y) => match before(y, c) {
        true => "b",
        false => "c",
      },
      None => match c {
        Some(_) => "c",
        None => "done",
      },
    },
  }
}

fn emit(head: Option<string>, r: fs.LineReader) -> Result<Option<string>, fs.FsError> {
  match head {
    None => return Ok(None),
    Some(line) => io.println(line),
  }
  return fs.next_line(r)
}

fn merge(
  ra: fs.LineReader, a: Option<string>,
  rb: fs.LineReader, b: Option<string>,
  rc: fs.LineReader, c: Option<string>,
  written: int,
) -> Result<int, fs.FsError> {
  return match pick(a, b, c) {
    "a" => merge(ra, emit(a, ra)?, rb, b, rc, c, written + 1),
    "b" => merge(ra, a, rb, emit(b, rb)?, rc, c, written + 1),
    "c" => merge(ra, a, rb, b, rc, emit(c, rc)?, written + 1),
    "done" => Ok(written),
  }
}

pub fn merge_files(a: string, b: string, c: string) -> Result<int, fs.FsError> {
  let ra = fs.open_lines(a)?
  let rb = fs.open_lines(b)?
  let rc = fs.open_lines(c)?
  return merge(ra, fs.next_line(ra)?, rb, fs.next_line(rb)?, rc, fs.next_line(rc)?, 0)
}
```

Each `?` in `merge_files` returns with any reader opened before it still open.
The process exit closes those; a program that carries on after the failure
calls `close_lines` on them first.

## std/process

```
process.args() -> Array<string>                 // program arguments
process.exit(code: number) -> never             // stop now; pending work is abandoned
process.set_exit_code(code: int) -> void        // record the code, keep running
process.exit_code() -> int                      // the code it will currently leave with
process.env(name: string) -> Option<string>
process.cwd() -> string
```

`main` returning sets the exit code, but a long-running program has usually
outlived its `main` by the time it learns it failed. `set_exit_code` records the
verdict and lets the program shut down on its own terms; `exit` stops it
immediately and can truncate output still queued on a pipe. Reach for `exit`
when nothing is left worth finishing, and `set_exit_code` when something is.

A recorded code survives `main` returning. `glyph run` only takes `main`'s
return value as the exit code when it actually returns a number, so a `main`
declared `-> void` that recorded a verdict leaves with it, and a numeric
`return` overrides an earlier `set_exit_code` because it is the later verdict.

An uncaught error thrown after `main` has returned already exits non-zero by
itself, so these are for failures the program detects and decides about.

## std/record

Helpers over `Record<K, V>`. Reads are absence-aware; updates return a new
record and never mutate the input.

```
record.get<V, K>(r: Record<K, V>, key: K) -> Option<V>
record.has<V, K>(r: Record<K, V>, key: string) -> bool
record.keys<V, K>(r: Record<K, V>) -> Array<K>     // Array<string> when K is numeric
record.values<V, K>(r: Record<K, V>) -> Array<V>
record.set<V, K>(r: Record<K, V>, key: K, value: V) -> Record<K, V>
record.remove<V, K>(r: Record<K, V>, key: K) -> Record<K, V>
```

All six are modeled in the checker, and `K` and `V` are read off the record you
pass. `V` comes first, so a call written with one type argument,
`record.set<Message>(m, key, v)`, names the value type as it did before the key
was a parameter. So `record.get(t, k)` over a `Record<string, Array<string>>` is an
`Option<Array<string>>`, the `Some(p)` arm of a `match` over it binds an
`Array<string>`, and `for i, hop in p` binds `i` as a number without an
annotation. `record.keys(t)` is an `Array<string>`, which is what lets
`array.sort(record.keys(t), cmp)` keep its element type.

The key is the record's own. A `Record`'s key is invariant (D30), so on a
`Record<Tier, int>`, `record.set(r, "a", 9)` returns a `Record<Tier, int>` and
`record.keys(r)` is an `Array<Tier>`, while `record.set(r, "zzz", 9)` and
`record.get(r, k)` with `k: string` are E0211 at the key. `has` answers a
question about any string, so it takes a `string`. For an `int` or `number` key
`keys` is an `Array<string>`, because that is what `Object.keys` returns.
`record.remove` on a key with a fixed member set (a string-literal union, by any
spelling) is E0211: a `Record<Tier, int>` holds every `Tier`, so removing one
leaves a value of no declared type. Use a record with optional fields for a
partial map, and `record.set` to replace a value.

## std/time

Two import lines, and they buy different names:

```
import std/time                                 // the `time` namespace: time.now(), time.sleep(d),
                                                // and time.Duration as both a type and a factory
import std/time { Duration }                    // the bare name `Duration`, as a type and a factory
```

They are independent. `import std/time` alone gives you `time.Duration.ms(5)`
and `x: time.Duration`; `import std/time { Duration }` alone gives you
`Duration.ms(5)` and `x: Duration`, but not `time.sleep`. Code that wants both
spellings writes both lines, which is why `examples/apps/linkcheck/main.glyph` has
them on consecutive lines.

```
type Duration                                   // Duration.ms(n) or time.Duration.ms(n)
time.now() -> int                               // epoch milliseconds
time.sleep(duration: Duration) -> void          // async; await it
time.debounce<F>(wait: Duration, f: F) -> F with return void
time.format_iso(epoch_ms: number) -> string     // ISO-8601 UTC string; throws outside the Date range
time.parse_iso(iso: string) -> Option<int>      // epoch ms; strict ISO-8601 only
time.add_days(epoch_ms: number, days: number) -> number
time.add_hours(epoch_ms: number, hours: number) -> number
time.year(epoch_ms: number) -> number           // UTC calendar accessors
time.month(epoch_ms: number) -> number          // 1-12 (not JS's 0-11)
time.day(epoch_ms: number) -> number
```

The result takes `f`'s arguments and returns nothing; `f` runs at most once per
`wait`, with the latest arguments. `f` may take any arguments, return anything
and be `async`; the result has `f`'s parameters, returns `void` and is never
`async`. Any other value is E0211.

All calendar work is in UTC, so results don't shift with the host timezone.

`format_iso` answers for the range a `Date` holds, ±8.64e15 ms (about
±273,790 years) around 1970. An epoch outside it, or one that is not a number,
throws a `RangeError` (`Invalid time value`), as an index read out of range
does.

`parse_iso` accepts two shapes and returns `None` for everything else: a bare
date `YYYY-MM-DD`, read as UTC midnight, or `YYYY-MM-DDTHH:MM(:SS)?(.sss)?`
followed by `Z`, `+HH:MM`, or `-HH:MM`. The surprising rejection is a datetime
with no offset: `"2026-01-03T10:00"` is `None`, because ECMAScript reads that
form in the host's local time and the day it lands on would then depend on where
the process runs. `"2026-1-3"` and `"January 5 2026"` are `None` for the same
reason. An impossible day is `None` as well: `"2026-02-31"` does not become
March 3, and February 29 is only accepted in a leap year.

## std/store

A shared-state primitive. A `Store<T>` holds a value; create one at module scope
(`const s = create(initial)`) so many functions share it without threading a
`let` through `main`. The binding stays `const`; only the store's internal value
changes, through `set` or `update`, and each of those calls is a `mut` statement
(`mut s.set(...)`, `mut s.update(...)`, D5), so `grep "^\s*mut "` finds every
write. Without the `mut` it is E0240, and `glyph fix` writes it. `mut s.get()` is
E0241. On a store of an array, `s.get().push(x)` changes the store through the
array `get()` hands back, so it is E0240 too; write it through the store,
`mut s.update(fn(current) { array.push(current, x) })`.

```
type Store<T>
create<T>(initial: T) -> Store<T>               // a store seeded with initial
store.get() -> T                                 // method: read the current value
store.set(next: T) -> void                       // method: replace it
store.update(change: fn(T) -> T) -> void         // method: map it
```

An empty-collection seed can't infer its element type, so pass an explicit type
argument: `const tasks = create<Array<Task>>([])`.

## std/task

Structured-concurrency helpers over promises. Pass task thunks (`fn() -> T`,
usually `async`); the scope bounds the lifetime you await, so concurrent work is
joinable rather than detached. `all` is fail-fast; `all_settled` keeps every
outcome so a partial failure never loses the successes.

```
type Settled<T>                                          // { ok: true, value: T } | { ok: false, error: unknown }
all<T>(tasks: Array<fn() -> T>) -> Array<T>              // run concurrently, join in order (fail-fast)
race<T>(tasks: Array<fn() -> T>) -> T                    // first task to settle
pool<T>(limit: number, tasks: Array<fn() -> T>) -> Array<T>   // at most `limit` in flight, join in order (fail-fast)
all_settled<T>(tasks: Array<fn() -> T>) -> Array<Settled<T>>  // one outcome per task, never rejects
pool_settled<T>(limit: number, tasks: Array<fn() -> T>) -> Array<Settled<T>>  // bounded, one outcome per task, never rejects
detach(work: async fn() -> void) -> void                 // start work without waiting; a failure is reported, not lost
```

`pool` is fail-fast: the first rejection rejects the pool. It does not stop the
run, because nothing in JavaScript can. The other workers keep draining the queue
and every result they produce is thrown away, so a fail-fast pool over 500 URLs
still sends all 500. `pool_settled` is the same bound with `all_settled`'s
behaviour: a task that throws costs one result, and you get the other 499. Read
the `unknown` in a failed outcome with `string.from(e)`.

A thunk may be a `fn` or an `async fn`, and one array can hold both. `T` is
what each thunk settles to, so `[load_cached, load_fresh]` with an `int` from
each joins to an `Array<int>`.

Each of the joins is `async`, so `await` the result. JavaScript can't
force-cancel a running task, so a failure in `all` abandons its siblings'
results rather than halting their work; thread an AbortSignal into your task
bodies for cooperative cancellation.

`detach` is the one way to start work and not wait for it. A call to an async
function that nothing awaits is E0238 (D51), and a sync callback (a timer, a
socket event) cannot wait, so that is where it belongs:

```
let _pump = timers.every(200, fn() {
  task.detach(async fn() -> void { await worker.drain(db) })
})
```

It starts the work at once and returns. Nothing joins it, so a failure cannot
reach the caller; it is printed to stderr as `std/task: a detached task failed:
...` instead of becoming an unhandled rejection. Pass the work as a function:
`task.detach(save(1))` has already started the call and is E0238 itself. The
callback around it stays sync: `timers.every(200, async fn() { ... })` is E0211,
because the timer calls an `async fn` without waiting for it.

## std/regex

Regular expressions over the JS engine. Every call is stateless (a fresh
`RegExp`), so there is no shared-`lastIndex` surprise.

```
matches(pattern: Pattern, text: string) -> bool           // does it match anywhere
find_all(pattern: Pattern, text: string) -> Array<string> // every match (global)
find_first(pattern: Pattern, text: string) -> string      // first match, or ""
captures(pattern: Pattern, text: string) -> Array<string> // capture groups of the first match
captures_all(pattern: Pattern, text: string) -> Array<Array<string>>  // capture groups of every match
replace_all(pattern: Pattern, text: string, replacement: string) -> string  // inserts the replacement as written
replace_all_template(pattern: Pattern, text: string, template: Template) -> string  // expands $&, $1, $$; template is a constant
split(pattern: Pattern, text: string) -> Array<string>
escape(text: string) -> Pattern                           // a pattern that matches exactly text
from_trusted(pattern: Trusted<string>) -> Result<Regex, RegexError>  // a pattern decided at run time
matches_with(r: Regex, text: string) -> bool              // and find_all_with, find_first_with,
                                                          // captures_with, captures_all_with,
                                                          // replace_all_with, replace_all_template_with,
                                                          // split_with:
                                                          // the same, taking a Regex
```

A pattern is a `regex.Pattern`, a `string` whose text is fixed when the program
is written (D52, the rule `std/sqlite` holds a query to). A literal, a module
`const`, a `let` holding a constant, a `+` or `${}` of constants, a `match`
whose arms are constants, and `regex.escape(s)` for any `s` are constant.
Anything read at run time is E0239. Text from a user is matched as written with
`regex.escape`, so `regex.matches(regex.escape(word), line)` asks whether `line`
contains `word`, whatever characters `word` holds. A function that takes a
pattern from its caller declares the parameter `regex.Pattern`, and each
caller's argument is checked.

A constant pattern is compiled when checking, so one that would throw a
`SyntaxError` is E0276, with the fault and its position. A `regex.escape(s)`
piece is read for every text `s` can hold, the empty one included, so
`regex.escape(s) + "*"` is refused.

A pattern the program decides at run time is compiled by
`regex.from_trusted`. It takes a `taint.Trusted<string>`, so trusting the text
is a step written in the program (`taint.sanitize` or `taint.trust_unchecked`),
and it answers `Err(RegexError)` with the engine's message for a pattern that
does not compile:

```
match regex.from_trusted(taint.trust_unchecked(rule)) {
  Ok(r) => regex.matches_with(r, line),
  Err(e) => false,
}
```

A match runs with no limit on backtracking. A pattern with a nested
quantifier, such as `(a+)+$`, can take time exponential in the length of the
text it is matched against, so a long crafted input hangs the process. E0276
checks a constant pattern's syntax only. Keep nested quantifiers out of any
pattern that runs on untrusted text, and trust a run-time pattern only when
its source is yours.

`replace_all` inserts its replacement as written, however it is called:
`regex.replace_all("o", "foo", "[$&]")` is `"f[$&][$&]"`. A replacement that
uses JavaScript's template goes through `replace_all_template`, where `$&` is
the match, `$1` a capture group and `$$` one dollar sign:
`regex.replace_all_template("(o)", "foo", "<$1>")` is `"f<o><o>"`. Its
template is a `regex.Template`, held to the same constant rule as a pattern, so
a template built from a run-time value is E0239 and text from a user is never
read as a template. `replace_all_literal`, which was the same as
`replace_all`, is removed in 0.1.301, and a call to it is E0105 naming
`regex.replace_all`.

`captures` and `captures_all` return groups 1 onward: the whole match is not in
the array, so group 1 is at index 0. That differs from JavaScript's `matchAll`,
which puts the whole match at index 0. They also differ on absence: a group that
did not participate is `""`, not `undefined`, so an empty capture and a missing
one read the same.

That matters when one pattern alternates over several shapes and you need to know
which one fired. Wrap each branch's group around the whole construct rather than
around the part you want, and nest the payload group inside it. A group that
fired then always starts with a literal character and can never be empty, so
non-empty is a reliable test, and the payload group is never the thing you ask
about:

```
// 1 fired: a code span. 2 fired: a link, and 3 is its target, which may be empty.
const INLINE = "(`[^`]*`?)|(!?\\[[^\\]]*\\]\\(([^)]*)\\))"
```

Neither function reports where a match started. A scanner that needs the offset,
or whose discriminator can legitimately match empty, still writes its own loop.

`std/regex` takes the pattern first. Every other module takes the subject first,
so `regex.replace_all(pattern, text, replacement)` and
`string.replace_all(s, from, to)` are the same idea in opposite orders, as are
`regex.split(pattern, text)` and `string.split(s, separator)`. A pattern is a
`string` to `tsc`, so a swapped call passes `tsc --strict`. Glyph refuses the
swap when the text is a run-time value, since it then stands where a constant
pattern belongs (E0239).

## std/html

Text that goes into an HTML page.

```
text(s: string) -> Html                  // s as text: & < > " ' written as entities
markup(s: Markup) -> Html                // markup the program writes; s is a constant
raw(markup: Trusted<string>) -> Html     // markup inserted as written, by an explicit trust
join(parts: Array<Html>) -> Html         // the pieces in order
escape(text: string) -> string           // the same entities, into a string
```

`http.html` serves an `html.Html`, and a `string` there is refused (E0211, and
`tsc` refuses it too). So a page that puts in text it did not write itself (a
name from a form, a line from a file) passes it through `html.text`, and the
markup it writes goes through `html.markup`:

```
http.html(200, html.join([
  html.markup("<p>Hello, "),
  html.text(name),
  html.markup("</p>"),
]))
```

`html.markup` takes an `html.Markup`, a `string` whose text is fixed when the
program is written. It is held to the same rule as a query and a pattern
(D52): a literal, a module `const` or unreassigned `let` holding a constant, a
`+` or `${}` of constants, or a `match` of constant arms. Markup built from a
run-time value is E0239, so text from a user reaches a page only through
`html.text`. Markup the program decides at run time goes through `html.raw`,
which takes it only by an explicit trust. A function that passes markup along
declares the parameter `html.Markup`, so each caller's is checked.

`html.text` is safe inside an element and inside a quoted attribute value. It
is not a URL, a script or a style: a link's `href` built from user text still
needs its scheme checked. An `Html` has no text form, so it cannot be dropped
into a `${}` (E0237). `html.escape` writes the same entities into a `string`,
for HTML built outside `http.html`.

JSX rendered through React escapes text children and attribute values itself.
The `dangerouslySetInnerHTML` prop bypasses that escaping: the string it is
given is inserted as markup, and Glyph does not check it.

## std/set

A hash set with value semantics for primitives; maps use the built-in
`Record<K, V>`. Like `std/store`, state lives in a closure. `add` and `remove`
change the set, so each is a `mut` statement (`mut seen.add(x)`, E0240 without
it); `has`, `size` and `values` read it, and `mut` before one is E0241. To keep
what `remove` returns, read `seen.has(x)` first, then write `mut seen.remove(x)`.

```
type Set<T>
create<T>(initial?: Array<T>) -> Set<T>          // an empty or seeded set
set.add(value: T) -> void                         // method: insert
set.has(value: T) -> bool                         // method: membership
set.remove(value: T) -> bool                      // method: delete (was it present)
set.size() -> int                                 // method: cardinality
set.values() -> Array<T>                          // method: members as an array
unique<T>(values: Array<T>) -> Array<T>           // de-duplicate, order-preserving
```

## std/path

Cross-platform filesystem paths over node's `path`; the host separator is
respected, so the same code runs on Unix and Windows.

```
join(parts: Array<string>) -> string             // join segments; does not contain
dirname(p: string) -> string
basename(p: string) -> string
extname(p: string) -> string
is_absolute(p: string) -> bool
normalize(p: string) -> string
relative(from: string, to: string) -> string
within(root: string, name: string) -> Result<string, PathError>   // name kept under root

type PathError = { kind: PathErrorKind, message: string }
type PathErrorKind = Absolute | Escapes | LinkOutside | Other({ code: string })
```

`join` does not keep a name under a root: `join([root, "../secret.txt"])` is
the file beside `root`, as node's `join` is. A name from outside the program (a
request, an upload, an archive entry) goes through `within(root, name)`, which
answers the joined, normalized path, or an `Err` saying why it would leave
`root`: `Absolute` for an absolute name, `Escapes` for a `..` that climbs out,
`LinkOutside` when a part of the path that exists is a symbolic link resolving
outside `root`, a dangling one included, and `Other({ code })` with the errno
when resolving fails. A root that does not exist holds no links, so only the
first two apply to it.

```
fn load(name: string) -> string {
  return match path.within("uploads", name) {
    Ok(p) => match fs.read_text(p) {
      Ok(text) => text,
      Err(e) => e.message,
    },
    Err(e) => e.message,
  }
}
```

The check is made once, when `within` runs. A link planted after it, between
the check and the read or write, is not caught. For a write, `{ follow_links:
false }` refuses a link at the path itself when the write runs (see
[`std/fs`](#stdfs)).

## std/crypto

Hashing, HMAC, and randomness over node's `crypto`. Security primitives belong
in the standard library, not an unvetted dependency.

Each algorithm comes in two forms. The plain name takes a UTF-8 string and
returns lowercase hex, which is what hashing a password or building an ETag
wants. The `_bytes` form takes and returns `Bytes` from `std/bytes`, which is
what a wire protocol wants: an HMAC key is arbitrary octets, and a string cannot
hold one.

```
sha1(input: string) -> string                     // legacy protocols only; see below
sha256(input: string) -> string
sha512(input: string) -> string
sha1_bytes(input: Bytes) -> Bytes
sha256_bytes(input: Bytes) -> Bytes
sha512_bytes(input: Bytes) -> Bytes
hmac_sha1(key: string, input: string) -> string
hmac_sha256(key: string, input: string) -> string
hmac_sha512(key: string, input: string) -> string
hmac_sha1_bytes(key: Bytes, input: Bytes) -> Bytes
hmac_sha256_bytes(key: Bytes, input: Bytes) -> Bytes
hmac_sha512_bytes(key: Bytes, input: Bytes) -> Bytes
random_uuid() -> string                           // a v4 UUID
random_hex(count: int) -> string                  // count random bytes, hex (length count * 2)
random_bytes(count: int) -> Bytes                 // count random octets, for a key or a nonce
timing_safe_equal(a: Bytes, b: Bytes) -> bool     // compare a secret without leaking where it differs
```

`random_hex` and `random_bytes` take a whole count. A count with a fraction is
refused when checking (E0211 for a literal, the E0279 warning for a `number`),
and a negative or fractional count that reaches them throws a `RangeError`,
``crypto.random_hex: the count must be a whole number of at least 0, got
1.5``, where `random_hex(1.5)` used to answer one byte.

Which form you pick changes the answer. A key with a byte that is not valid
UTF-8 loses that byte on the way through a string, so the text form of a real
key computes a different MAC than the specification says. If the key came from
`bytes.from_base64` or `crypto.random_bytes`, use the `_bytes` form.

SHA-1 is not collision-resistant and must not be used for signatures,
certificates, or deduplicating untrusted content. It is here because some
protocols specify it and interoperating means computing what they compute: RFC
4226/6238 one-time passwords default to HMAC-SHA-1, as does every authenticator
app. Reach for `sha256` unless a specification names this one.

Verifying anything an attacker supplies against anything secret uses
`timing_safe_equal`, not `bytes.equals`. `equals` returns as soon as it finds a
mismatch, so how long it takes says how many leading bytes were right, and an
attacker who can time the answer recovers a MAC a byte at a time.

An RFC 6238 authenticator, end to end:

```
fn totp(secret: string, counter: number) -> Result<string, bytes.BytesError> {
  let key = bytes.from_base32(secret)?          // or from_base64, or from_hex
  let mac = crypto.hmac_sha1_bytes(key, bytes.from_array(counter_bytes(counter))?)
  return Ok(truncate(mac))
}
```

## std/math

Numeric helpers over JavaScript's `Math`.

```
math.PI, math.E                                  // constants
math.abs(x: N) -> N                              // N is int or number: int in, int out
math.floor(x: number) -> number
math.ceil(x: number) -> number
math.round(x: number) -> number
math.trunc(x: number) -> number
math.sqrt(x: number) -> number
math.sign(x: number) -> number                   // -1, 0, or 1
math.min(a: N, b: N) -> N                        // two ints give an int; an int and a number, a number
math.max(a: N, b: N) -> N
math.pow(base: number, exponent: number) -> number
math.imul(a: number, b: number) -> int           // 32-bit integer multiply
math.clamp(x: number, lo: number, hi: number) -> number
```

## std/random

A seeded, reproducible PRNG (mulberry32). Not cryptographic, use `std/crypto`
for security-sensitive randomness.

```
type Rng
seeded(seed: number) -> Rng                       // a generator fixed by the seed
rng.next() -> number                              // method: next float in [0, 1)
rng.int(lo: int, hi: int) -> int                  // method: whole number in [lo, hi)
rng.bool(probability?: number) -> bool            // method: true with this probability (default 0.5)
rng.pick<T>(items: Array<T>) -> Option<T>         // method: a uniform element, None when empty
```

`rng.int`'s bounds are `int`s, so `int(0.5, 3)` is refused (E0211) and a
`number` the checker cannot show is whole is the warning E0279. At run time it
draws uniformly from the whole numbers in the real interval `[lo, hi)`, from
`ceil(lo)` to `ceil(hi) - 1`, so a fractional bound that reaches it anyway
(`int(0.5, 3)` gives 1 or 2) still draws a whole number. A range holding no
whole number (`int(3, 3)`, `int(5, 1)`) throws a `RangeError`, ``rng.int: no
whole number in [lo, hi)`` with the bounds written in, as an index read out of
range throws. When both bounds are written as integer literals that range is
refused when checking instead (E0280).
A draw changes state that no field, index or copy of the program's data
reaches, so `mut` before a call is allowed and not required (D5's `Outside`
class).
`rng.pick` answers `None` for an empty array, as `array.get` does, since
whether the array is empty depends on the data.

## std/encoding

base64, base64url, and hex text encodings, for when both sides are strings. When
either side is octets, the codecs are on [`std/bytes`](#stdbytes)
(`bytes.to_base64`, `bytes.from_hex`), which also covers base32 and refuses
malformed input instead of skipping it. These six do not: `base64_decode("!!!")`
is `""` with no error, and a decode that is not valid UTF-8 comes back with
U+FFFD substituted.

```
encoding.base64_encode(s: string) -> string
encoding.base64_decode(s: string) -> string
encoding.base64url_encode(s: string) -> string    // URL-safe alphabet, no padding
encoding.base64url_decode(s: string) -> string
encoding.hex_encode(s: string) -> string
encoding.hex_decode(s: string) -> string
```

## std/log

Structured (JSON-line) logging. Each call emits one JSON object with `level`,
`msg`, and a timestamp to stdout (info/debug) or stderr (warn/error).

```
type Level                                        // "debug" | "info" | "warn" | "error"
log.debug(message: string) -> void
log.info(message: string) -> void
log.warn(message: string) -> void
log.error(message: string) -> void
log.with_fields(level: Level, message: string, fields: Record<string, unknown>) -> void
```

`Level` is a string-literal union the checker reads, so a `match` over one
covering all four levels needs no `else`, and one that misses a level is E0200
naming it, the same as for a union you declare yourself.

## std/collections

Ordered collections beyond `Array`/`Record`. A `Deque<T>` is a double-ended
queue; ends that may be empty return `Option<T>`. `push_back`, `push_front`,
`pop_back` and `pop_front` change it, so each is a `mut` statement
(`mut q.pop_front()`, E0240 without it); to use what a pop returns, read
`q.peek_front()` or `q.peek_back()` first. `let _ = q.pop_front()` is E0240 too,
and `glyph fix` rewrites it to `mut q.pop_front()`.

```
type Deque<T>
deque<T>(initial?: Array<T>) -> Deque<T>
dq.push_back(value: T) -> void                    // method
dq.push_front(value: T) -> void                   // method
dq.pop_back() -> Option<T>                        // method
dq.pop_front() -> Option<T>                       // method
dq.peek_front() -> Option<T>                      // method
dq.peek_back() -> Option<T>                       // method
dq.len() -> int                                   // method
dq.values() -> Array<T>                           // method
```

## std/sqlite

A persisted SQL database over Node's built-in synchronous SQLite
(`node:sqlite`). `open` returns a `Db` handle; rows come back as
`Record<string, unknown>` (the untrusted boundary), so validate each with a
type's `.parse` before trusting it. A `Db` call writes to the database, not to
the program's data, so D5's `mut` rule does not apply to it: `db.run(...)` needs
no `mut`, and `mut` before one is not refused.

```
type Row                                          // Record<string, unknown>
type Db
type Sql                                          // a query's text; `string` in TypeScript (D52)
open(path: string) -> Db
from_trusted(t: taint.Trusted<string>) -> Sql      // run text built at run time; greppable
db.exec(sql: Sql) -> void                          // method: DDL, no params/result
db.run(sql: Sql, params: Array<unknown>) -> int           // method: INSERT/UPDATE/DELETE, rows affected
db.last_insert_id() -> int                         // method: last auto-increment rowid
db.query(sql: Sql, params: Array<unknown>) -> Array<Row>          // method
db.query_one(sql: Sql, params: Array<unknown>) -> Option<Row>     // method: first row or None
db.close() -> void                                 // method
```

`Sql` is the text of a query, and its text is fixed when the program is
written (D52). A value passes where a `Sql` is declared when it is a string
literal with no `${}`, a literal whose every `${}` holds a constant, a `+` of
constants, a `match` whose every arm is one of these, a module `const` or a
`let` that no `mut` reassigns whose initializer is one of these, or a value
already typed `Sql`. Anything else,
a parameter, a call result or a reassigned `let`, is E0239, whose help
rewrites a literal query to `?` placeholders and the parameter array. Values
belong in the array, where SQLite binds them as data. A function that takes a
query from its caller declares the parameter `sql: Sql`, and its callers are
then held to the same rule.

The rewrite is offered only where a parameter can stand: a value, not a
table or a column name. A column picked from a fixed list is a `match` whose
arms are constant strings, which is constant. When the text has to be built
at run time and no `match` can list it (an `IN (?, ?, ?)` list sized at run
time), pass it through `taint.sanitize` or `taint.trust_unchecked` and hand
the result to `from_trusted`. Both `taint` names and `from_trusted` are greppable, so every
query that is not a constant can be found. A constant imported from another
module is a `Sql` only when its module declares it one
(`pub const BY_ID: sqlite.Sql = "..."`); a plain `string` constant from
another module is E0239, because this module cannot see its initializer.

## std/bigint

The two conversions between `number` and `bigint` (D38). Glyph keeps the two
types apart, as `tsc` does, and has no bare `BigInt()` or `Number()`, because
each goes wrong on part of its input: `BigInt(1.5)` throws a RangeError, and
`Number(b)` past `Number.MAX_SAFE_INTEGER` rounds to the nearest float without
saying so. Both functions here return a `Result` instead, and neither throws.

```
from_number(n: number) -> Result<bigint, string>   // Err for a fraction, NaN, Infinity, -Infinity
to_number(b: bigint) -> Result<number, string>     // Err when |b| > Number.MAX_SAFE_INTEGER
```

`from_number(-0)` is `Ok(0n)`. A whole number past 2^53 converts to exactly the
value the float holds: `from_number(9007199254740992)` is `Ok(9007199254740992n)`.
`to_number` answers `Ok` for every `bigint` from `-9007199254740991n` to
`9007199254740991n` and `Err` one past either end. The `Err` text names the
function and the value.

```glyph
module ids

import std/bigint

// A count read as a `number`, added to an id held as a `bigint`.
pub fn next_id(id: bigint, step: number) -> Result<bigint, string> {
  let n = bigint.from_number(step)?
  return Ok(id + n)
}
```

## std/decimal

Exact base-10 fixed-point arithmetic for money. A `Decimal` is an
arbitrary-precision integer scaled by a number of fractional digits (BigInt
under the hood), so there is no floating-point error (`0.1 + 0.2` is exactly
`0.3`) and no precision loss past 2^53. Operations are methods (Glyph has no
operator overloading). Construction validates and returns a `Result`.

```
type Decimal
decimal(text: string) -> Result<Decimal, string>   // parse "10.50"; Err on malformed
from_int(units: int, scale: int) -> Decimal          // from_int(1050, 2) is 10.50
zero: Decimal
d.add(other: Decimal) -> Decimal                     // method; exact
d.sub(other: Decimal) -> Decimal                     // method; exact
d.mul(other: Decimal) -> Decimal                     // method; exact
d.div(other: Decimal, scale: int) -> Decimal         // method; rounds half away from zero to `scale` digits
d.round(scale: int) -> Decimal                       // method
d.neg() -> Decimal                                   // method
d.abs() -> Decimal                                   // method
d.cmp(other: Decimal) -> int                         // method; -1 | 0 | 1
d.eq(other: Decimal) -> bool                         // method
d.is_zero() -> bool                                  // method
d.is_negative() -> bool                              // method
d.scale() -> int                                     // method
d.to_string() -> string                              // method; canonical "10.50"
d.to_number() -> number                              // method; lossy, for display only
```

`d.div` by a zero divisor throws a `RangeError`, ``division by zero: the
divisor is 0``, as an index read out of range throws; check `is_zero` first
when the divisor comes from data.

A `Decimal` never changes. Each method returns a new value, so keep the result
with `mut price = price.add(tax)`; `mut price.add(tax)` throws the sum away and
is E0241.

## std/taint

Untrusted-input discipline as types. `Tainted<T>` marks a value from outside the
program (a request body, a query param, user input); `Trusted<T>` marks one that
has been sanitized. They are structurally distinct, so a sink whose parameter is
`Trusted<string>` (a SQL runner, a shell command, an HTML renderer) **cannot**
receive a `Tainted<string>` without going through `sanitize` first: `tsc` rejects
it. This is discipline enforced by types, not automatic flow analysis; you opt in
by typing a sink's parameter `Trusted<...>`.

```
type Tainted<T>                                      // untrusted, from outside
type Trusted<T>                                      // sanitized
taint(value: T) -> Tainted<T>                        // wrap untrusted input
sanitize(t: Tainted<T>, clean: fn(T) -> T) -> Trusted<T>   // escape/validate, then trust
trust_unchecked(value: T) -> Trusted<T>              // escape hatch (literals/constants); greppable
expose(t: Trusted<T>) -> T                           // unwrap at the sink
reveal_tainted(t: Tainted<T>) -> T                   // read raw, only to inspect/sanitize
```

## std/stream

Deterministic generators for property testing (sampled by index, no RNG).

```
type Stream<T>
stream.ints() -> Stream<number>                 // 0, -1, 1, -2, 2, ...
stream.bools() -> Stream<bool>                  // alternating
stream.from<T>(values: Array<T>) -> Stream<T>   // cycle through a fixed list; [] yields nothing
```

## std/intl

Locale-aware plurals, numbers, money, dates, lists and collation.

JavaScript ships the CLDR data every localized program needs behind the `Intl`
global, and Glyph resolves imported module names rather than ambient globals, so
this module is the only way to reach it. Method forms that hang off a value
(`n.toLocaleString(...)`, `a.localeCompare(...)`) do pass through to TypeScript,
but everything namespace-only had no route at all.

Plurals are the reason it exists. An app that branches on `n == 1` is wrong in
most of the world: Polish selects between one, few, many and other, Arabic uses
all six categories, and the correct rules are about 200 locale-specific tables
the host already has.

```
intl.plural_category(locale: string, count: number)
  -> "zero" | "one" | "two" | "few" | "many" | "other"   // CLDR category
intl.ordinal_category(locale: string, count: number)
  -> "zero" | "one" | "two" | "few" | "many" | "other"   // for "1st", "2nd"

intl.format_number(locale: string, value: number) -> string
intl.format_fixed(locale: string, value: number, digits: number) -> string
intl.format_currency(locale: string, value: number, currency: string) -> string
intl.format_percent(locale: string, value: number) -> string
intl.format_list(locale: string, items: Array<string>) -> string
intl.relative_time(locale: string, value: number, unit: string) -> string
intl.format_date(locale: string, epoch_ms: number) -> string
intl.format_datetime(locale: string, epoch_ms: number) -> string
intl.compare(locale: string, a: string, b: string) -> number   // for array.sort
intl.best_locale(requested: Array<string>) -> string            // "" if none; a malformed tag is skipped
```

`plural_category` answers a **string-literal union**, not a `string`, so a match
over it is exhaustive with no catch-all and a missing category is named:

```glyph
module plurals

import std/intl

pub fn messages(count: number) -> string {
  let n = number.to_string(count)
  return match intl.plural_category("pl", count) {
    "one" => "${n} wiadomosc",
    "few" => "${n} wiadomosci",
    "many" => "${n} wiadomosci",
    "other" => "${n} wiadomosci",
    "two" => "${n} wiadomosci",
    "zero" => "${n} wiadomosci",
  }
}
```

Dropping an arm is `[E0200] non-exhaustive match on `"zero" | "one" | ...`:
missing variants "zero"`. That is the whole reason to wrap `Intl` rather than
expose it: as a bare `string` the same match would be told to add an `else`, and
an `else` over a plural category is how a locale's `few` silently renders as
`other`.

Every function here that takes a `locale` throws a `RangeError` for a tag
that is not well formed, such as `"en_US"`, the shape a POSIX `LANG` value
has. A tag in the program is the author's to write correctly, as an index
bound is. A tag from outside the program (a request header, an environment
variable) goes through `intl.best_locale`, which skips a malformed tag and
never throws. `format_fixed` takes 0 to 100 digits and throws a `RangeError`
for a count outside that range.

`format_currency` is for display. For money *arithmetic* use `std/decimal`,
which is exact; a `number` has already lost cents by the time you format it.

`compare` is what `array.sort` wants, and it is not `a < b`: comparing strings
with `<` compares UTF-16 code units, which puts `Z` before `a` and every
accented letter after `z`.

## std/timers

Run something later, or repeatedly, and stop it again.

Scheduling is a global in JavaScript, and Glyph resolves imported module names
rather than ambient globals, so this module is the only way to reach it. Any
long-running program needs it: a heartbeat, a retry, a poll.

A pending timer keeps the process alive, which is what makes a scheduled
program a program rather than a script that exits. `unref` opts a background
tick out of that.

```
type Timer                                          // opaque; give it to cancel

timers.after(delay_ms: number, handler: fn()) -> Timer     // once
timers.every(interval_ms: number, handler: fn()) -> Timer  // until cancelled
timers.cancel(timer: Timer) -> void                        // safe to repeat
timers.unref(timer: Timer) -> Timer                        // stop holding the process open
timers.sleep(delay_ms: number) -> Promise<void>            // for `await`
```

`cancel` takes a timer from either constructor, and cancelling one that has
already fired does nothing, so teardown paths are safe to run more than once.

A `Timer` is an opaque host value, like a socket or a `dom.Element`.
Comparing opaque host values by `==` compares their visible structure, not
their identity (D42, G272). To keep track of one timer, hold it in a binding
rather than finding it again by `==`.

A wait may be longer than the 2 147 483 647 ms (about 24.8 days) the host's own
timers can hold, so "every 30 days" is `timers.every(2592000000, ...)`. The same
holds for `time.sleep` and `time.debounce`.

An infinite delay (`1 / 0`) never fires: the timer stays pending and holds
the process like any other, and `cancel` and `unref` work on it, so
`timers.sleep(1 / 0)` waits forever. A `NaN` or negative delay runs on the
next turn, as a delay of 0.

A handler is a sync `fn()`. The timer calls it and waits for nothing, so an
`async fn` handler is E0211: each tick would start work nobody awaits and a
failure would be lost. Start the work from a sync handler with `task.detach`
(see `std/task`).

## std/websocket

A WebSocket client and server.

Each event is its own function taking exactly what that event carries, rather
than the host's `addEventListener(name, handler)` with an event object whose
useful field depends on the name. So every handler parameter is typed, and an
event name cannot be misspelled because there are no event-name strings.

```
type Socket                                         // one connection, either end
type Server                                         // a listening server

websocket.connect(url: string) -> Socket            // ws:// or wss://; returns before it opens
websocket.connect_with(url: string, protocols: Array<string>) -> Socket
websocket.protocol(socket: Socket) -> string        // the subprotocol the server accepted, or ""

websocket.listen(host: string, port: int, on_connection: fn(Socket) -> void,
    options?: { max_message_bytes?: number, handshake_timeout_ms?: int, idle_timeout_ms?: int })
    -> Result<Server, ServerError>                  // async; resolves when BOUND
websocket.stop(server: Server) -> void              // graceful; safe to call twice
websocket.port(server: Server) -> int
websocket.on_stop(server: Server, handler: fn() -> void) -> void

websocket.on_open(socket: Socket, handler: fn()) -> void
websocket.on_message(socket: Socket, handler: fn(text: string)) -> void   // text frames
websocket.on_binary(socket: Socket, handler: fn(data: Bytes)) -> void     // binary frames
websocket.on_close(socket: Socket, handler: fn(code: number, reason: string)) -> void
websocket.on_error(socket: Socket, handler: fn()) -> void

websocket.send(socket: Socket, text: string) -> bool        // false if not open
websocket.send_bytes(socket: Socket, data: Bytes) -> bool   // false if not open
websocket.close(socket: Socket, code?: int, reason?: string) -> void   // 1000 by default; safe to repeat
websocket.is_open(socket: Socket) -> bool
```

**Text and binary are separate handlers, and a frame reaches exactly one.**
Before 0.1.80 there was no byte type, so a binary frame was decoded as UTF-8 and
delivered to `on_message`, which is right for a JSON protocol and silently
corrupts everything else. If you were relying on that, register `on_binary` and
convert with `bytes.to_text`, which tells you when it is not text.

Unlike TCP, a WebSocket frame carries its own boundaries, so a message arrives
whole. There is none of the partial-character handling `std/net` needs, and no
framing to write.

**A server connection is the same `Socket` as a client one**, so `on_message`,
`on_binary`, `send`, `send_bytes`, `close` and `is_open` work on either end and
a program handling both carries one vocabulary rather than two. `listen` has the
same contract as `net.listen`, including the explicit host and the structured
`ServerError`.

```
match await websocket.listen("127.0.0.1", 8080, fn(peer: Socket) {
  websocket.on_message(peer, fn(text) { websocket.send(peer, "echo:${text}") })
}) {
  Ok(server) => io.println("on ${number.to_string(websocket.port(server))}"),
  Err(e) => io.eprintln("cannot listen: ${e.message}"),
}
```

The server implements RFC 6455: the handshake, masked client frames, the three
payload-length encodings, fragmented messages reassembled before delivery, and
ping answered with pong. It closes with status 1000 rather than no status, so a
peer can tell a deliberate close from a connection that just ended. A message
may hold at most 8 MB (8 388 608 bytes) by default, whole or in fragments, the
limit `std/http` puts on a request body. A frame that would pass it is refused
as soon as its length arrives: the peer gets close code 1009, `on_error` fires,
and `on_close` follows. A handshake request over 16 KB is answered with a 431.
These are the server's limits. A client connection is the host's own
`WebSocket`, and this module puts no limit on what it receives.

Pass `max_message_bytes` after the handler to set a connection's message limit
in bytes. It must be a whole number of at least 1; any other value throws a
`RangeError` before the port is bound.

```
match await websocket.listen("127.0.0.1", 8080, fn(peer: Socket) {
  websocket.on_binary(peer, fn(data) { io.println("${number.to_string(bytes.len(data))} bytes") })
}, { max_message_bytes: 64 * 1024 * 1024 }) {
  Ok(server) => io.println("on ${number.to_string(websocket.port(server))}"),
  Err(e) => io.eprintln("cannot listen: ${e.message}"),
}
```

A connection has 10 000 ms from the moment it is accepted to finish its
handshake. One that has not, whether it sent nothing, half a request line or a
request a byte at a time, is answered `HTTP/1.1 408 Request Timeout` with
`Connection: close`, and the TCP connection is closed. No `Socket` was handed
out, so `on_connection` never ran and no `on_close` runs. After the handshake a
connection has no idle timeout unless you set one: with `idle_timeout_ms`, a
connection that has received nothing from its peer for that long is closed
with 1000 and the reason `idle for <n> ms`, and its `on_close` reports that code
and reason. Sending from the server does not count as activity; a ping from the
peer does. Both options are whole milliseconds from 1 to 2 147 483 647, the
most a timer holds, and any other value throws a `RangeError` before the port
is bound.

```
match await websocket.listen("127.0.0.1", 8080, fn(peer: Socket) {
  websocket.on_close(peer, fn(code, reason) { io.println("closed ${number.to_string(code)} ${reason}") })
}, { handshake_timeout_ms: 5000, idle_timeout_ms: 60000 }) {
  Ok(server) => io.println("on ${number.to_string(websocket.port(server))}"),
  Err(e) => io.eprintln("cannot listen: ${e.message}"),
}
```

Compression
(`permessage-deflate`) is not implemented, and neither is a TLS (`wss://`)
listener; terminate TLS in front.

`connect` returns before the connection is established: register handlers
first and write in `on_open`. `send` into a socket that is not open reports
`false` rather than throwing, so a frame racing a disconnect is a value you can
act on instead of an exception on a callback stack you do not control.

`close` sends the code and reason it is given, and 1000 ("normal closure")
when given no code, from either end. The code must be 1000 or an application
code from 3000 to 4999, the host's own rule for a client close, and the reason
at most 123 bytes of UTF-8, which is what fits a close frame. Anything else
throws a `RangeError` before a frame is sent. Until 0.1.309 a client's close
sent no code, so the server's `on_close` read 1005.

`on_close` is handed the code because that is what separates an outage worth
retrying from a rejection that will be rejected identically forever. Both ends
get the code and the reason the other one sent, or 1005 when its close carried no
code. 1006 means there was no close at all: the connection dropped, or it failed
before opening. By the time `on_close` runs, `is_open` and `send` are `false`.

## std/dom

The page a browser program runs in: its title, an element to mount on, and its
address.

`document` and `window` are globals in JavaScript, and Glyph resolves imported
names rather than ambient ones, so this module is how a Glyph program reaches
the page. It is small on purpose. React owns the DOM it renders, and writing to
that DOM underneath React is a bug, so there are no text or attribute setters,
event listeners or focus calls here.

```
type Element                                    // opaque; hand it to a library
type HtmlElement<Tag>                           // the element an HTML tag makes

dom.title() -> string                           // the tab's title
dom.set_title(text: string) -> void
dom.element_by_id(id: string) -> Option<Element>
dom.location() -> url.Url                       // std/url's record
```

`Element` is the host's `HTMLElement` in the emitted TypeScript, so
`createRoot(el)` from `react-dom/client` type-checks against React's own
declarations. In Glyph it is opaque: reading any member of one is E0210, and an
object literal is not one. Pass it to a library or back to this module.

`HtmlElement<Tag>` is the element an HTML tag makes: `HtmlElement<"input">` is
the host's `HTMLInputElement`, and it emits as `HTMLElementTagNameMap["input"]`.
`Tag` is a tag name or a union of them (`HtmlElement<"input" | "textarea">`),
from TypeScript's `HTMLElementTagNameMap`; the list is generated from it and
checked in CI. Glyph does not type its members yet, so `el.value` is checked by
`tsc` alone, and Glyph refuses no pair of two element types, because `tsc`
compares the host interfaces by shape. A tag outside the map, or a `string`,
is E0251, as `tsc` refuses it.

Its use is a React element ref. The ref starts empty and React sets it to the
element on mount and back to `null` on unmount, so its type is a `Nullable`:

```glyph needs-react
module field

import react { useRef }
import std/dom
import std/nullable

pub component Field() {
  let input = useRef<Nullable<dom.HtmlElement<"input">>>(nullable.none())
  let label = match nullable.to_option(input.current) {
    Some(el) => "mounted",
    None => "not mounted",
  }
  return <input ref={input} placeholder={label} />
}
```

That emits `useRef<HTMLElementTagNameMap["input"] | null>(null)`, which React
18's types accept as the `ref` of an `<input>`. The `ref` attribute is
checked against the interface `HTMLElementTagNameMap` gives the tag (G601,
D85): `<div ref={input}>` is E0211, because a `<div>` writes an
`HTMLDivElement` into a ref read as an `HTMLInputElement`. Two tags with one
interface share refs (`<h1 ref={h2Ref}>`, `<header ref={sectionRef}>`), and a
ref attached to tags of two interfaces names both,
`dom.HtmlElement<"span" | "section">`.

The title is set with a call, `dom.set_title(s)`, rather than an assignment, so
`grep "dom\.set_"` finds every write a program makes to the page.

A page either has a document or it does not, so the calls return plain values
rather than `Result`s. Importing the module is safe anywhere; calling one of
its functions where there is no document (under `glyph run`, an `@example`,
server-side rendering) throws, and the message names the function:
`std/dom.title: this runtime has no browser document`.

```glyph
module page

import std/dom

pub fn titled(count: number) -> string {
  dom.set_title("${number.to_string(count)} todos")
  return dom.title()
}

pub fn mount_point() -> Option<dom.Element> {
  return dom.element_by_id("root")
}

pub fn on_https() -> bool {
  return dom.location().scheme == "https"
}
```

**An effect lambda says `-> void`.** A Glyph lambda returns its tail value, so
`useEffect(fn() { dom.set_title(t) }, [t])` is fine but
`useEffect(fn() { storage.set(k, v) }, [v])` hands React the `Result` that
`storage.set` returns, React calls it as a cleanup function, and `tsc` refuses
it against `void | Destructor`. Write every effect as `fn() -> void { ... }`.

## std/storage

Small string values the browser keeps across reloads, over `localStorage`.

```
type StorageError = { kind: "quota" | "unavailable", message: string }

storage.get(key: string) -> Option<string>
storage.set(key: string, value: string) -> Result<void, StorageError>
storage.remove(key: string) -> void
```

Storage fails per call in an ordinary browser: the quota is full, or the user
has blocked site data and touching `localStorage` at all throws. So nothing
here throws. A read that cannot happen is `None`, the same as a key that was
never written. A write that cannot happen is an `Err` whose `kind` says which
reason it was, and because `kind` is a string-literal union a `match` over it is
exhaustive with no `else`. A removal that cannot happen does nothing.

A host with no `localStorage` (node, unless started with
`--localstorage-file`) behaves like a browser with storage blocked: `get` is
`None`, `set` is `Err` with `kind: "unavailable"`. Node prints its own warning
the first time the global is read.

```glyph
module prefs

import std/storage

pub fn remember(theme: string) -> string {
  return match storage.set("theme", theme) {
    Ok(_) => "saved",
    Err(e) => match e.kind {
      "quota" => "storage is full: ${e.message}",
      "unavailable" => "storage is off: ${e.message}",
    },
  }
}

pub fn theme() -> string {
  return match storage.get("theme") {
    Some(t) => t,
    None => "light",
  }
}

pub fn forget() -> void {
  storage.remove("theme")
}
```

## std/console

A line to the host's console, on any host.

```
console.log(text: string) -> void       // the ordinary level; what `print` does
console.warn(text: string) -> void
console.error(text: string) -> void     // under node, stderr
```

`std/io` imports `node:fs` when it loads, so it cannot go into a page; this is
the module browser code, a worker and a server can all write through. `warn`
and `error` are the levels a browser's devtools filter on. Importing it binds
`console` inside the importing file, which hides the host global there; Glyph
code cannot name that global anyway.

```glyph
module report

import std/console

pub fn report(failures: number) -> void {
  match failures {
    0 => console.log("all passed"),
    else => console.error("${number.to_string(failures)} failed"),
  }
}
```

## std/test

```
test.property<T>(predicate: fn(T) -> bool, gen: Stream<T>, count?: number) -> Result<void, string>
```

Invoke inside an `@example` or `@doc @run` block; it runs at build time and
returns `Ok(void)` when every sample passes, or `Err` with the first
counterexample. Example:

```glyph
module properties

import std/stream
import std/test
import std/result { Ok }

@example test.property(fn(n: number) -> bool { n + 0 == n }, stream.ints()) == Ok(void)
pub fn addition_has_an_identity() -> bool { true }
```

## std/fetch

An HTTP client over the host's `fetch`, errors-as-values, on any host: a page,
a worker, or node. It imports nothing from node, so a bundler takes it into a
page. `std/http` used to be the only client, and it loads `node:http` for its
server, so a page that imported it passed `glyph check` and then failed to
bundle.

```
type Response = { status: number, headers: Record<string, string>, body: unknown, raw: string, url: string }
type HttpErrorKind = "timeout" | "network" | "status" | "argument" | "body_limit"
type HttpError = { status: number, message: string, kind: HttpErrorKind }
type RedirectPolicy = "follow" | "manual" | "error"
type Fetch = { url: string, method: string, body: Option<unknown>, timeout_ms: number, redirect: RedirectPolicy, max_body_bytes?: int }
                                                                 // timeout_ms defaults to 30000; 0 means no timeout
                                                                 // max_body_bytes defaults to 8388608 (8 MiB)
```

The calls (async; `await` them):

```
fetch.get(url: string) -> Result<Response, HttpError>    // 30 000 ms deadline, follows redirects
fetch.post(url: string, body) -> Result<Response, HttpError>
fetch.put(url: string, body) -> Result<Response, HttpError>
fetch.patch(url: string, body) -> Result<Response, HttpError>
fetch.del(url: string) -> Result<Response, HttpError>    // `del`, not `delete` (reserved word)
fetch.head(url: string) -> Result<Response, HttpError>   // status and headers, no body fetched
fetch.send(f: Fetch) -> Result<Response, HttpError>      // the spelled-out form: your own deadline and redirect policy
fetch.fetch_of(url: string, method: string) -> Fetch     // a Fetch with the verbs' defaults: timeout_ms 30000, redirect "follow", no body
fetch.to_text(response: Response) -> Result<string, string>  // the body as the exact text received
```

`std/http` exports the same nine functions and the same five types. Its types
are second names for these declarations (D46), so an `http.Response` is a
`fetch.Response`: a value passes from one module's function to the other's with
no conversion, and a diagnostic may name either. Moving a client module over is
a change of import and prefix and nothing else.

`Response.headers` is a required field: a client call reports the response
headers it received with the names lowercased, so a program never has to check
whether the header set is there before reading it.

`HttpError.kind` says *why*, the way `FsError.kind` does, so a caller matches on
it instead of parsing a message. `timeout` is a request this client aborted for
outliving its budget, `network` is one that never got an answer (DNS, refused
connection), `status` is a response that arrived and was not ok, and `argument`
is a request that was never issued because one of its arguments was invalid (a
deadline `setTimeout` cannot hold), and `body_limit` is a response whose body
was longer than the request's `max_body_bytes`. Before `kind` existed a slow
site and a dead one both arrived as `status: 0`. The checker models the field,
so `match e.kind` is held to D30 exhaustiveness: drop an arm and you get `E0200`
naming the kind you missed. `argument` arrived in 0.1.118 and `body_limit` in
0.1.310, so a `match` written against the earlier kinds without an `else` arm is
E0200 on upgrade until it names the new one.

The same holds wherever these types are written as annotations. A parameter
typed `fetch.RedirectPolicy` or `fetch.HttpErrorKind` (or `http.RedirectPolicy`,
`net.ServerErrorKind`, `log.Level`) is matched without an `else`, a missing
value is E0200, and a literal outside the set, such as `"folow"` returned as a
`RedirectPolicy`, is E0204.

`Response.url` is where the response actually came from. After a followed
redirect that is where you landed rather than where you asked, which is the only
way a client can tell it was redirected at all. It is empty on a response a
`std/http` handler builds, because nothing was fetched.

`Response.body` is `unknown` because a body is whatever the server sent, and a
client best-effort JSON-parses it. That parse is lossy: a `text/plain` body of
`42` becomes the number 42 and an empty body becomes `null`, so the parsed value
cannot tell you what arrived. `to_text` reads the unparsed bytes instead.
Reaching for `string.from(response.body)` was the alternative, and it
stringifies a JSON object into the literal `[object Object]` with nothing to
catch it, because `String(...)` on an object is legal.

`to_text` returns `Result` for a failure that does not exist yet: every response
carries its bytes, so today the answer is always `Ok`. Whether a non-text
`content-type` should be `Err` is still open.

A typed body goes through the type's own descriptor, the same boundary every
other untrusted value crosses. There is no `get_json<T>`, so a response is read
the one way:

```glyph
module issues

import std/fetch
import std/result { Result, Ok, Err }

pub type Ticket = { id: int, title: string }

pub async fn load(url: string) -> Result<Ticket, string> {
  return match await fetch.get(url) {
    Ok(r) => match Ticket.parse(r.body) {
      Ok(t) => Ok(t),
      Err(_) => Err("the server sent a ticket of the wrong shape"),
    },
    Err(e) => Err(e.message),
  }
}
```

`get` and the other verbs follow redirects and give up after 30 000 ms with
`kind: "timeout"`. Every one of them is `send` over `fetch.fetch_of(url, verb)`,
so the default is written once and a verb cannot drift from it. A peer that
accepts the connection and never answers used to hang the caller for as long as
the process lived; now it is an `Err` a `match` has to handle. `send` takes the
whole request as one record so it can carry its own `timeout_ms` and a
`redirect` policy:

```glyph
module main

import std/fetch
import std/io
import std/option { None }

async fn main(argv: Array<string>) -> number {
  let req: fetch.Fetch = {
    url: "https://example.com/slow",
    method: "GET",
    body: None,
    timeout_ms: 2000,
    redirect: "error",
  }
  return match await fetch.send(req) {
    Ok(r) => io_status(r),
    Err(e) => io_fail(e),
  }
}

fn io_status(r: fetch.Response) -> number {
  io.println("status ${number.to_string(r.status)} from ${r.url}")
  return 0
}

fn io_fail(e: fetch.HttpError) -> number {
  io.println(e.message)
  return 1
}
```

The timeout aborts the request rather than abandoning it. Racing a timer against
the call with `task.race` resolves the caller while the request stays in flight,
which is the thing `std/task`'s scope rule exists to prevent. `timeout_ms` of `0`
means no timeout, and it is the only way to get one: write the literal at the
call site when a request really has no bound, so the opt-out is greppable. A
deadline above 2 147 483 647 ms (2^31-1, the most `setTimeout` can hold) is
refused with an `Err` of `kind: "argument"` naming the limit, because the
alternative was a request aborted after one millisecond claiming the deadline
you asked for had elapsed.

A response body is read up to `max_body_bytes`, 8 MiB (8 388 608 bytes) when
the request leaves it out, the limit `std/http` puts on a request body. A longer
body stops the read: a `content-length` over the limit is refused before the
body arrives, and a body without one stops as soon as it passes the limit, so a
server that streams without end cannot make the program hold all of it. The
call is an `Err` with `kind: "body_limit"`, the response's own `status`, and a
message naming the URL and the limit and saying `max_body_bytes` raises it.
Fetching it again fetches the same body, so it is not an outage to retry. Set
the field on the request for a larger download:

```
let req = fetch.fetch_of(url, "GET")
mut req.max_body_bytes = 64 * 1024 * 1024
```

It must be a whole number of at least 1; anything else is an `Err` with
`kind: "argument"` and nothing is sent. There is no setting for no limit: raise
it to the largest body you expect.

Building a `Fetch` by hand needs the annotation (`let req: fetch.Fetch = ...`),
because an unannotated `"manual"` infers as `string`. `fetch_of` avoids that:

```
let req = fetch.fetch_of(url, "GET")
mut req.timeout_ms = 2000
```

What differs in a browser:

- A CORS refusal and an offline host both reach the client as a failed fetch, so
  both are `kind: "network"`, carrying the browser's message. A page cannot tell
  them apart, and neither can this module.
- A `manual` redirect under node hands back the 3xx itself, so `status` and the
  `location` header are readable. A browser hides both: the page gets an opaque
  response with status 0 and no `location`. That is an `Err` with
  `kind: "status"` and the message `a browser hides a redirect's target; use
  "follow" or "error"`, rather than an `Ok` whose status is 0. `error` fails the
  call on any host.
- The deadline is the same 30 000 ms default, enforced the same way, with an
  `AbortController`.

## std/http

A small HTTP server, errors-as-values, on node. The module loads `node:http`,
so it cannot go into a browser bundle. It also keeps the client it used to own:
`http.get`, `http.post`, `http.put`, `http.patch`, `http.del`, `http.head`,
`http.send`, `http.fetch_of` and `http.to_text` are `std/fetch`'s functions,
and its `Response`, `HttpError`, `HttpErrorKind`, `RedirectPolicy` and `Fetch`
are second names for `std/fetch`'s types. Every signature and every default is
the one [std/fetch](#stdfetch) documents. Programs written against `std/http`
keep compiling unchanged; new code, and every module a browser loads, writes
`std/fetch`.

```
type Request  = { url: string, method: string, headers: Record<string, string>, body: unknown, raw: string }
type Response = fetch.Response                                   // the same type, under its std/http name
type HttpErrorKind = fetch.HttpErrorKind
type HttpError = fetch.HttpError
type RedirectPolicy = fetch.RedirectPolicy
type Fetch = fetch.Fetch
type Handler  = fn(Request) -> Result<Response, string>         // may be async
```

`body` is the parsed body; `raw` is the unparsed text it came from (read it with
`http.raw(req)`, below), which is what a signature check (HMAC over the payload)
must run over, since re-serializing a parsed body changes whitespace and key
order. The text is the body decoded as UTF-8, so for a UTF-8 body, which JSON
always is, encoding it again gives exactly the bytes the client sent. In a body
that is not UTF-8 every invalid byte sequence becomes U+FFFD, and a signature
computed over `raw` does not match.

`Response.headers` is a required field on both halves of the module: a
constructor always fills it in, so a program never has to check whether the
header set is there before reading it.

Client (async; `await` them; each is `std/fetch`'s):

```
http.get(url: string) -> Result<Response, HttpError>
http.post(url: string, body) -> Result<Response, HttpError>
http.put(url: string, body) -> Result<Response, HttpError>
http.patch(url: string, body) -> Result<Response, HttpError>
http.del(url: string) -> Result<Response, HttpError>
http.head(url: string) -> Result<Response, HttpError>
http.send(f: Fetch) -> Result<Response, HttpError>
http.fetch_of(url: string, method: string) -> Fetch
http.to_text(response: Response) -> Result<string, string>
```

Server:

```
http.listen(host: string, port: int, handler: Handler)
    -> Result<Server, ServerError>                   // async; resolves when BOUND (Server is std/net's)
http.json(status: number, body) -> Response          // application/json response
http.text(status: number, body: string) -> Response  // text/plain response
http.html(status: number, body: Html) -> Response    // text/html response; an `html.Html` from std/html
http.redirect(status: number, location: string) -> Response  // 302/301/303/307/308 with a `location` header
http.with_header(resp: Response, name: string, value: string) -> Response  // a copy carrying one more header
http.query(req: Request) -> Record<string, string>   // parse the URL query string
http.path(req: Request) -> string                    // URL path without the query
http.form(req: Request) -> Record<string, string>    // parse an x-www-form-urlencoded body
http.raw(req: Request) -> string                     // the unparsed request body, for signature (HMAC) verification
http.header(req: Request, name: string) -> Option<string>       // a header (case-insensitive), None if absent
http.query_param(req: Request, name: string) -> Option<string>  // one query parameter, None if absent
http.segments(req: Request) -> Array<string>         // path split into non-empty segments, for array-pattern routing
```

A `Handler` returns `Ok(response)` for any status (a 404 is a normal `Ok`) or
`Err(message)` to send a 500 whose body is `{"error": message}`. `handler` may
also be an `async fn` of the same shape. A handler that throws (a rejected npm
promise, an index out of range) sends a 500 whose body is
`{"error": "internal server error"}`, and the exception goes to stderr with its
stack: its text can name hosts, paths and queries. To tell the client more,
return an `Err`.

`listen` resolves when the socket is **bound**, and hands back the same `Server`
`std/net` uses, because node's HTTP server is a TCP server: stop it with
`net.stop`, ask its port with `net.port`, and learn when it stopped with
`net.on_stop`. The process stays alive while a listener is pending, so a server
nobody stops runs for the life of the program.

This replaced a `serve` that resolved only when the server closed. Nothing could
close one, so its `Ok` branch could never run, and a `match` on a `Result` must
be exhaustive, so every caller was made to write an arm that could not execute.
It was also wrong in a way that mattered more: a failure *after* a successful
bind resolved the same promise with `Err` while the server was still listening
and still answering, so the value said dead and the process said alive.

The content type comes from the constructor: `json` sets `application/json`,
`text` sets `text/plain; charset=utf-8`, `html` sets `text/html; charset=utf-8`.
A response whose headers do not name a content type gets one inferred from the
body (a string is text, anything else is JSON), which is what every response did
before `headers` existed. `with_header` returns a new `Response` rather than
mutating one, since Glyph has no record-field mutation, and it replaces a header
of the same name compared case-insensitively. Every character Node refuses to
write in a header is removed from the value on the way out, so a `location` built
from user input cannot inject a second header or a second response (CR and LF),
and cannot take the server down either (a character above U+00FF makes Node throw
from inside the response writer, where there is no `Result` to catch it in).

`form` reads `req.raw`, so it does not change what `req.body` holds: a handler
that wants the raw text or a JSON body still gets exactly those. It decodes `+`
as a space and percent-escapes as their bytes, and a key repeated in the body
keeps the last value.

A minimal server:

```glyph
module multiply_server

import std/http { listen, query, text, Request, Response }
import std/record
import std/result { Result, Ok, Err }
import std/option { Some, None }

fn multiply(req: Request) -> Result<Response, string> {
  let a = match record.get(query(req), "a") { Some(v) => number.parse(v), None => number.parse(""), }
  let b = match record.get(query(req), "b") { Some(v) => number.parse(v), None => number.parse(""), }
  return match a {
    Ok(av) => match b {
      Ok(bv) => Ok(text(200, number.to_string(av * bv))),
      Err(e) => Ok(text(400, e)),
    },
    Err(e) => Ok(text(400, e)),
  }
}

pub async fn main(argv: Array<string>) -> number {
  let _ = await listen("127.0.0.1", 8080, multiply)
  return 0
}
```

A page, a form post, and a redirect:

```glyph
module form_server

import std/html
import std/http
import std/http { path, form, redirect, text, Request, Response }
import std/record
import std/result { Result, Ok }
import std/option { Some, None }

pub fn route(req: Request) -> Result<Response, string> {
  return match path(req) {
    "/" => Ok(http.html(200, html.markup("<form method=\"post\" action=\"/new\"><input name=\"url\"></form>"))),
    "/new" => match record.get(form(req), "url") {
      Some(url) => Ok(redirect(302, "/")),
      None => Ok(http.html(400, html.text("missing url"))),
    },
    else => Ok(text(404, "not found")),
  }
}
```

## std/schema

Mostly internal: the depth limit every generated check obeys (D50), and a
second name for the prelude `Issue` (D95).

```
MAX_DEPTH: number                                    // 1000
type Issue                                           // the prelude Issue
```

`schema.schema`, the factory behind a record type's generated `T.schema`, is
unavailable from Glyph. Its second parameter is a TypeScript type predicate
(`value is T`), which no Glyph function is, so every call is E0211. Use
`T.schema`, the schema Glyph derives from the type `T` and checks.

`schema.Issue` is the prelude `Issue` under a module's name. A module that
declares or imports an `Issue` of its own (an issue tracker's core type) uses
it to name the one every parser reports:

```glyph
module tracker

import std/json
import std/schema

pub type Issue = { id: string, title: string }

pub fn load(text: string) -> Result<Array<Issue>, Array<schema.Issue>> {
  return json.parse<Array<Issue>>(text)
}
```

In that module, diagnostics and hover print the prelude type `schema.Issue`.
Everywhere else it is plain `Issue`, and the two spellings are one type.

The prelude `Issue` is never one of your records. Returning a parser's
`Array<schema.Issue>` where `Array<Issue>` (yours, local or imported) is
declared is E0204 whatever fields your record has, because your record's
`parse` would refuse an issue's keys. Declare the error side as
`Array<schema.Issue>`, or map each issue into your record with an object
literal (`{ message: i.message }`). The other way round is compared by field:
a record with a string `message` and a `path` that is an array of strings or
numbers stands where `schema.Issue` is declared, as `tsc` accepts it.

`is_at` and `parse_at` are handed the value and its depth, counted in objects
and arrays from 1 at the root, so an `array()` schema checks its elements one
level under the array.

No generated check walks a value nested more than `MAX_DEPTH` (1000) objects
and arrays deep. `is T` and `T.is` answer `false` for one; `T.parse`,
`T.schema.parse` and `json.parse<T>` answer `Err` with a single issue,
`code: "depth"`, at the path where the type issue for that part would be.
A cyclic value is refused the same way. The root object or array is depth 1,
an `Option` or union `{ tag, value }` object counts like any other, and a part
typed `unknown` is not entered, so it does not count.

`Schema<T>` and `Issue` are ambient prelude types:

```
type Issue = {
  path: Array<string | number>,
  message: string,
  code?: "missing" | "type" | "refinement" | "unexpected" | "depth",
}
type Schema<T> = {
  name: string,
  parse(input: unknown) -> Result<T, Array<Issue>>,
  array() -> Schema<Array<T>>,
}
```

`code` says which rule the value broke, so a handler branches on it instead of
matching the message text: `"missing"` for a required field that was absent,
`"type"` for a value of the wrong shape (including a non-object or an array
where a record was expected), `"refinement"` for a value that passed its base
type but failed a `where` predicate, `"unexpected"` for a key the type does
not declare, and `"depth"` for a value nested more than 1000 objects and arrays
deep. It is optional, so an `Issue` you build by hand still checks.

The `message` names the field and what it needed. A record field whose type has
its own descriptor delegates to that type's `parse`, so nested failures arrive
with the full path (`["body", "password"]`) and a refinement's rejection carries
its predicate: `expected Password (string where value.length >= 8)`. A value
that is not a `string` in the first place failed the base type, not the
predicate, and reports `expected Password (string)` with `code: "type"`.
