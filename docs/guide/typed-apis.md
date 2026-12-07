# Typed APIs: the `type` is the validator

In most TypeScript stacks a payload has to be described *twice*: once as a
`type`/`interface` for the compiler, and once as a runtime validator (a hand
written `zod` schema, an `io-ts` codec, a pile of `if (typeof ...)` checks) so
the value is actually what the type claims at the boundary. The two drift, and
the drift is where bad data gets in.

Glyph collapses that into one declaration. When you write

```glyph
type NewTask = {
  title: string,
  done: bool,
}
```

the compiler generates a runtime **descriptor** for `NewTask` alongside the
type — a value with `is`, `parse`, and `schema` members. You get the static
type *and* the runtime validator from the same line, and they cannot drift
because one produces the other. This is the manifesto-native inverse of
`z.infer`: not *value → inferred type*, but *type → generated validator*, with a
real greppable `type` declaration as the single source of truth.

There is nothing to import and nothing to wire up. Declare the type; the
descriptor is there.

## The three descriptor members

For every `type X = { ... }` you can use, from Glyph source:

| Call | Takes | Returns | Use when |
|---|---|---|---|
| `X.parse(v)` | an already-decoded `unknown` value | `Result<X, Array<Issue>>` | you have a parsed value (an HTTP body, a config object) and need it validated into `X` |
| `X.is(v)` | an `unknown` value | `bool` (type guard) | you want a boolean check, or to narrow inside a `match` |
| `X.schema` | — | `Schema<X>` | you need to hand the schema to another API (e.g. `json.parse_with`) |

And the two entry points on `std/json`:

| Call | Takes | Returns |
|---|---|---|
| `json.parse<X>(text)` | a JSON **string** | `Result<X, Array<Issue>>` |
| `json.parse_with<X>(text, schema)` | a JSON string + an explicit `Schema<X>` | `Result<X, Array<Issue>>` |

## The one distinction that matters: string vs. already-parsed value

This trips people up once, so learn it once. There are two different situations
and they take two different calls:

- You have **JSON text** (you read a file, you got a raw string): use
  `json.parse<X>(text)`. It parses the string *and* validates in one step.
- You have an **already-decoded value** of static type `unknown` (an HTTP
  request body, a value handed to you by another library): use `X.parse(value)`.
  The bytes are already JSON-decoded; there is no string left to parse — you
  only need to validate the shape.

```glyph
// From JSON text (a string you read, received, or have as a literal):
let text = "{\"title\": \"buy milk\", \"done\": false}"
match json.parse<NewTask>(text) {
  Ok(task) => print(task.title),
  Err(issues) => print("bad json"),
}

// From an already-parsed value (std/http decodes the body for you):
match NewTask.parse(req.body) {       // req.body is `unknown`, already decoded
  Ok(task) => print(task.title),
  Err(issues) => print("bad body"),
}
```

Reaching for `json.parse<Task>(req.body)` is the common mistake: `req.body` is
not a string, so it will not type-check. `Task.parse(req.body)` is the call.

## A request body, validated into a DTO

Put together, a validated `std/http` handler is short. The body arrives as
`unknown`; one `match` on `NewTask.parse` either gives you a fully typed
`NewTask` or a list of `Issue`s to turn into a 400.

```glyph
import std/http { Request, Response, serve, json, path }
import std/result { Result, Ok, Err }

type NewTask = {
  title: string,
  done: bool,
}

fn create(req: Request) -> Result<Response, string> {
  return match NewTask.parse(req.body) {
    // `input` is a fully typed NewTask here — validated, not asserted.
    Ok(input) => Ok(json(201, { title: input.title, done: input.done })),
    Err(issues) => Ok(json(400, { error: "invalid task" })),
  }
}
```

No `zod` schema, no `as NewTask` cast, no separate validator to keep in sync. If
a request sends `{"title": 123}` the `Err` arm runs; if a field is missing the
`Err` arm runs; only a well-formed body reaches `Ok`.

The `Err` arm is told which rule the value broke, so it can answer differently
for a malformed request and a rejected value. Each `Issue` carries a `code`:

| `code` | what happened | message it reads like |
| --- | --- | --- |
| `"missing"` | a required field was absent | ``field `title` is required`` |
| `"type"` | the value was the wrong shape | ``field `title` must be string`` |
| `"refinement"` | it passed the base type and failed a `where` predicate | `expected Password (string where value.length >= 8)` |
| `"unexpected"` | a key the type does not declare | ``unexpected field `role` `` |
| `"depth"` | the value nests more than 1000 objects and arrays deep | `nested more than 1000 objects and arrays deep` |

A body nested deeper than 1000 levels is refused with one `"depth"` issue
instead of a stack overflow, so a hostile payload gets an answer like any other
bad one. Real requests never come close; the limit is there so the check
always returns.

A refined type reports the two failures separately. `42` is not a `string` at
all, so it comes back as `expected Password (string)` with `code: "type"`;
only `"short"`, which is a string, gets the `where` predicate in its message.
A handler branching on `code` can answer 400 for one and 422 for the other.

A non-object body is rejected before any field is looked at, and an array is
named as one (`expected NewTask (an object), got an array`). Branch on `code`
rather than on the message text: the message is for the human reading the
response body, and it is free to get clearer. A field whose type has its own
descriptor is validated by that type's `parse`, so a nested failure comes back
with the whole path (`["body", "password"]`) and its own message.

The full worked server (auth, in-memory store, every method) is
[`examples/05_rest_api.glyph`](../../examples/05_rest_api.glyph); run it with
`glyph run examples/05_rest_api.glyph`.

The rest of the untrusted boundary is typed the same way. `http.header(req,
name)` and `http.query_param(req, name)` return `Option<string>`, so a missing
header or query parameter is `None` and the `match` forces you to handle it — it
can't be read as if it were present:

```glyph
match header(req, "authorization") {
  Some(token) => check(token),
  None => reject(),   // omitting this arm is a compile error
}
```

## The type survives the `match`

You do not have to do the work inside the `Ok` arm. A `match` whose arms agree
has their type, so pulling the value out into a `let` keeps it typed, and
`T.parse` is known to return `Result<T, Array<Issue>>` for any type that gets a
descriptor:

```glyph
let ledger = match Ledger.parse(decoded) {
  Ok(l) => l,
  Err(issues) => {
    return Err("not a ledger")
  },
}

for i, e in ledger.expenses {      // `i` is a number
  print("${number.to_string(i + 1)}: ${e.description}")
}
```

`ledger` is a `Ledger` from there on, so `ledger.expensez` is `E0210` from Glyph
rather than a `TS2339` on the emitted TypeScript, and the index loop gets the
array lowering with no `Array<T>` annotation to remember. Before 0.1.45 every
`match` typed as unknown, which is why older code carries that annotation. Arms
that produce *different* types still leave the result unknown to Glyph's checker;
`tsc` is what checks uses of it then.

The commonest shape this covers is a lookup with an empty fallback:

```glyph
let path = match record.get(reached, name) {
  Some(p) => p,
  None => [],
}

for i, hop in path {               // `i` is a number
  let indent = string.repeat(STEP, i + 1)
  print("${indent}${hop}")
}
```

`record.get` on a `Record<string, Array<string>>` is an `Option<Array<string>>`,
and `[]` is an array of nothing in particular, so the two arms agree on `Array`
and the element type comes from the arm that has one. Before 0.1.55 the arms were
compared for equality, `[]` counted as a disagreement, and the loop below bound
`i` as a string key on a build that reported nothing.

## How deep the check goes

A descriptor validates the type as declared, not just its top level. If a field
is typed by another type that has a descriptor, the field is checked against that
descriptor, and this holds through the containers too: an `Array` element, an
`Option` payload, a union variant's payload.

```glyph
import rooms { Room }

type Slug = string where value.length > 0

type Block = {
  slug: Slug,             // the `where` predicate runs here
  room: Room,             // checked against Room, from the rooms module
  aliases: Array<Slug>,   // every element runs the predicate
}

// Block.parse({ slug: "", room: 42, aliases: [] })
//   => Err, on the slug and on the room. It returned Ok before 0.1.41.
```

The same resolution backs `json.parse<T>`, `T.is`, and `is T` narrowing inside a
`match`, so all of them agree on what a `T` is. A refined alias
(`type Instant = string where ...`) and a type imported from another Glyph module
both used to fall back to checking that the key was present, which validates
nothing about the value under it.

A `Record` checks its keys against its key type on every one of those paths
(0.1.148). Keyed by a string-literal union, it needs exactly the members:

```glyph
type Tier = "free" | "pro"

// json.parse<Record<Tier, int>>("{\"free\":1,\"pro\":2}")   => Ok
// json.parse<Record<Tier, int>>("{\"free\":1}")              => Err, `pro` is missing
// json.parse<Record<Tier, int>>("{\"free\":1,\"pro\":2,\"x\":3}") => Err, `x` is not a Tier
```

A `where`-refined key type runs its predicate on each key, and an `int` or
`number` key must be the plain spelling of a number (`"1"`, not `"01"`): a key
is accepted when `m[n] = v` could have written it for some `n` of the key type.
That makes `"NaN"` and `"Infinity"` valid `number` keys but not `int` keys, and
`"1e+21"` valid for both, while `"1e21"` and `"-0"` are refused for both.
`Record<string, V>` checks no key. The checker holds the key the same way: a `Record<string, int>` does not stand where a `Record<Tier, int>` is declared, or the reverse, so going from an open map to a closed one is a `json.parse` like the ones above or an `is Record<Tier, int>` arm. A `where` cannot refine a literal union
(`type T2 = Tier where value != "pro"` is E0300); write the members you mean as
their own union, `type T2 = "free"`, and it keys a `Record` like any other. A generic record whose `Record` field is
keyed by one of its type parameters is E0304 unless the argument is `string`,
because the checker passed for the parameter cannot see that every member is
present. When the map may hold only some members, declare a record with
optional fields instead.

A field typed by a `.d.ts` type has no runtime check, so `parse`/`is`/`schema`
on its record, an `is` pattern naming it, and `json.parse<T>` are E0304. Run
`glyph gen dts <package>` to materialize it, and the field is validated.

## A field that may be null

Real APIs send `null`. A Discord gateway frame carries `"s": null` in every
HELLO, and a `nullable` OpenAPI field is the bare value or `null`. Neither is an
`Option<T>`: that type's wire form is the tagged `{"tag": "Some", "value": 3}`,
which nobody outside Glyph sends. `Nullable<T>` is the type for the field
(D45). It is `T | null` in the emitted TypeScript, and its check accepts `null`
or a `T`:

```glyph
module gateway

import std/json
import std/nullable

type Frame = { op: int, s: Nullable<int> }

pub fn sequence(raw: string) -> Option<int> {
  return match json.parse(raw) {
    Err(_) => None,
    Ok(v) => match Frame.parse(v) {
      Err(_) => None,
      Ok(f) => nullable.to_option(f.s),
    },
  }
}
```

`{"op": 10, "s": null}` and `{"op": 10, "s": 3}` both parse. The tagged form
does not, because a non-null value is checked as an `int` and an object is not
one. An absent `s` is still `field \`s\` is required`; write `s?: Nullable<int>`
when the key may be missing too.

The `?` alone does not take a null. `s?: int` is an absent key or an `int`, so
`{"op": 10, "s": null}` against it is an `Err` with path `["s"]` and the message
``field `s` is null; declare it `s?: Nullable<int>` to accept null``. A key
holding `undefined`, which only a host value can carry, is refused too
(``field `s` is undefined; omit the key``). `T.is`, `is T` and every `parse`
route give the same answer. Until 0.1.152 an optional field read a `null` as
absence and returned `Ok` with the `null` still in it, where the type said
`int`.

There is no `match` on a `Nullable` and no `Some`/`None` for it. The crossing to
`Option` is `nullable.to_option`, and back is `nullable.from_option`; `is_null`
tests without converting. That is deliberate: `grep to_option` lists every place
a null from the outside becomes a value the program reasons about.
`json.stringify` of a `Nullable` is `null` or the value, so what you parsed is
what you send back. `Nullable<Option<int>>` and `Nullable<Nullable<int>>` are
E0227; there is nothing either could mean that the plain type does not.

## Generating DTOs from a spec

You do not have to hand-write the types either. If you have an OpenAPI 3,
Swagger 2, or JSON Schema document, `glyph gen openapi` turns it into committed
Glyph types:

```sh
glyph gen openapi petstore.yaml --out src/
# → src/petstore.glyph: `module petstore` with a real `type` per schema
```

The output is ordinary, greppable, `glyph fmt`-clean Glyph — one `type` per
schema, each with its descriptor — not an inferred phantom. Regeneration is
idempotent, so re-running after a spec change produces a minimal diff you can
review. Because every generated type is a real record, a response body from that
API validates through `PetstoreType.parse(...)` exactly like a hand-written one.

Every generated file records the exact command that produced it in its header
(`Regenerate with \`glyph gen openapi petstore.yaml --out src/\``). When a spec
changes, you don't have to remember which commands to re-run:

```sh
glyph regen          # re-run every recorded gen command under the current dir
glyph regen src/api  # or scope it to a subtree / a single file
```

`glyph regen` scans for those headers, runs each unique command once (from the
project root, where the recorded relative paths resolve), and rewrites the
output. It is idempotent — a regen with no spec change leaves the files
untouched — so it fits naturally in a pre-commit hook or CI drift check.

Add `--client` to also generate a typed client: one `async fn` per operation,
with typed path parameters and request bodies. It imports `std/fetch`, which
loads in a browser page as well as under node, so the same generated file
serves a server-side caller and a page you bundle:

```sh
glyph gen openapi tasks.yaml --out src/ --client
# → async fn createTask(base: string, body: NewTask) -> Result<Response, HttpError>
# → async fn getTask(base: string, id: number)       -> Result<Response, HttpError>
```

Each function takes the server `base` URL, sends the right verb to the right
path, and returns the HTTP `Response`. The response body stays `unknown` by
design — validate it with the matching type's `.parse`, so the boundary is
checked on the way in just like a request body.

Building the server side instead? `--handlers` emits a typed stub per operation
and a `route` dispatcher that matches the method and path for you:

```sh
glyph gen openapi tasks.yaml --out src/ --handlers
```

The router matches path segments with array patterns, so `/tasks/{id}` binds
`id` and passes it to your handler:

```glyph
fn route(req: Request) -> Result<Response, string> {
  return match req.method {
    "GET" => match segments(req) {
      ["tasks"] => listTasks(req),
      ["tasks", id] => getTask(req, id),   // id captured from the path
      else => Ok(json(404, { error: "not found" })),
    },
    else => Ok(json(405, { error: "method not allowed" })),
  }
}
```

Fill in the stubs (each starts as a 501, with a comment showing the body-parse
for POST/PUT/PATCH) and wire it up with `await serve(PORT, route)`.

The generator maps the wire-faithful core (objects, `string`/`number`/`bool`,
`array`, `$ref`, optional and `nullable` fields, `additionalProperties` →
`Record<string, T>`). A `string` enum comes across as a string-literal union
(`tier: "free" | "pro"`, D30), so the descriptor checks membership rather than
accepting any string. Where a construct has no faithful Glyph representation, an
undiscriminated `oneOf` being the main one, it narrows to `unknown` and **prints
a note** rather than emit a validator that would reject real payloads. Read the
notes; they tell you exactly what was approximated.

### From a TypeScript `.d.ts`

The same command works against a TypeScript declaration file, so you can pull an
external package's or a `zod` schema's types into first-class, descriptor-bearing
Glyph:

```sh
glyph gen dts node_modules/some-pkg/types.d.ts --out src/
```

It maps the same wire-faithful core — `interface`/`type` declarations, objects,
primitives, arrays, references, optional (`field?:`) and `| null` members, and
string-literal unions (`kind: "free" | "paid"`). This needs `node` and
the `typescript` package, resolved from the target file's own project first (a
pinned version wins) then a global install. Both the classic compiler (5/6) and
the 7.x native port are supported.

If your source of truth is a `zod` schema rather than a plain type, use
`glyph gen zod` instead:

```sh
glyph gen zod schemas.ts --out src/    # needs tsx + zod
```

It executes the module, converts each exported schema to a Glyph type (via zod
4's `z.toJSONSchema`, or `zod-to-json-schema` on zod 3), and normalizes zod's
nullable/optional shapes into the same wire-faithful mapping. That closes the
`value → type` loop from the other side: your zod schema becomes a first-class
Glyph type with its own descriptor.

Materializing a `.d.ts` this way turns
an ambient, unvalidated phantom into a real Glyph type you own and can validate —
which is the whole point of the boundary below.

## What this does and does not cover

- **Your own DTOs**: fully covered. Any `type` you declare in Glyph carries a
  descriptor, so every boundary you own validates for free.
- **Someone else's types** (an npm package's `.d.ts`, an external `zod` schema):
  those are *type-only* — they type-check but carry no Glyph descriptor, because
  Glyph did not generate them. That is the boundary the manifesto draws
  deliberately: a type Glyph did not emit cannot promise runtime validation.
  Bring such a shape in as a real Glyph `type` (hand-written, or generated) and
  it gets a descriptor like any other. See
  [`external-imports.md`](external-imports.md) for the `.types/` path.

## See also

- [`../reference/stdlib.md`](../reference/stdlib.md) — exact signatures for
  `std/json` and `std/http`.
- [`../language/spec.md`](../language/spec.md) — D8, the runtime-descriptor
  decision, in full.
