# Glyph for agents

- Site: https://glyphlang.io/
- Source: https://github.com/chadetov/glyph
- npm package: `@glyphlang/glyph`
- VS Code extension: `chadetov.glyph-vscode`
- Markdown copies of the site's pages: https://glyphlang.io/llms-pages.txt

Not related to GlyphLang (glyphlang.dev), a different project.

This file takes you from zero to writing correct, runnable Glyph in one read.
No source-diving required. If you only fetch one file about Glyph, fetch this one.

## What Glyph is

Glyph is a statically typed language that **transpiles to TypeScript**. It looks
almost like TypeScript, but it is deliberately stricter on a few axes so that
code is verifiable, greppable, and safe for an agent to edit without breaking it.
Every Glyph module compiles to a readable `.ts` file, runs anywhere TypeScript
runs, and can import any npm package. You adopt it one file at a time.

## Install and run

```sh
npm install -g @glyphlang/glyph     # the compiler (CLI is `glyph`)
npm install -g tsx typescript       # needed for `glyph run` and the `tsc` stage of `build`/`check`
```

No global install needed. Every command below also works through `npx`, which is
what to use in a sandbox that cannot install globally or does not keep an install
between steps:

```sh
npx @glyphlang/glyph init my-app    # same CLI, nothing installed
cd my-app && npx @glyphlang/glyph run
```

`glyph run` and the `tsc` stage still need `tsx` and `typescript` resolvable. In
a project that has them in `devDependencies` a local `npm install` is enough;
otherwise install them globally or run in a sandbox that already has them.

```sh
glyph init [dir]                    # scaffold a runnable starter (src/, .types/, package.json)
glyph check [path]                  # type-check a file or tree, writing nothing; runs the @example/@doc @run gate by default (--no-test to skip)
glyph check --agent [path]          # the --json object plus, per diagnostic, the repair constraints an edit must keep and the glyph_symbol description of every symbol it names
glyph fix [path]                    # apply the repairs the compiler fully determines (unused imports, an arm head or field a character from the right name); it says what it declined and why, and reports a non-exhaustive match without writing arms
glyph run [path] [args...]          # type-check, compile, and run main(argv); no path means the current project; everything after `--` is the program's, so `glyph run -- in.json` (and a scaffold's `npm start -- in.json`) runs the current project with `in.json`
glyph build src/ --out dist/        # compile a tree to TypeScript (tsc --strict and @example/@doc @run by default)
glyph build src/ --out dist/ --json # emit diagnostics as JSON (code, severity, file path, module, range, entity, cause, expected/actual, alternatives, help) for tools/agents
glyph build src/ --out dist/ --no-test # skip the @example / @doc @run / property tests
glyph fmt [path]                    # format in place (one canonical layout)
glyph fmt --check [path]            # exit non-zero if anything is unformatted (CI), writes nothing
glyph gen openapi spec.yaml --out src/  # generate committed Glyph types from an OpenAPI/JSON Schema spec (--client: a typed std/fetch client that bundles for a page; --handlers: server stubs + a router)
glyph gen dts types.d.ts --out src/     # generate committed Glyph types from a TypeScript .d.ts (needs node + typescript)
glyph gen zod schemas.ts --out src/     # generate committed Glyph types from zod schemas (needs tsx + zod)
glyph llms                          # the short core guide for agents, offline (alias: glyph docs)
glyph llms --full                   # reprint this whole reference offline
glyph llms --topic <name>           # one section of it (--list-topics names them)
glyph --explain E0204               # long-form explanation + fix for any error code
glyph --explain E0204 --json        # the same as data, with a wrong program from the negative corpus that draws it, compiled now
glyph mcp [root]                    # run an MCP server (stdio) exposing analysis to an agent as tools
glyph query <tool> ...              # ask one of those tools from the command line and print its JSON
glyph doctor                        # check node/tsx/tsc, and this compiler against the latest release (--offline to skip the lookup)
glyph upgrade [dir]                 # move the project's exact Glyph pin to the latest release and npm install it (--to <version>, --dry-run)
glyph --update                      # move this installed compiler to the newest release (--update-dry-run). Acts on the tool; `upgrade` acts on a project
```

A project pins its compiler exactly (`"@glyphlang/glyph": "0.1.x"`, no `^`),
because a 0.1.x release may add a diagnostic that rejects code which compiled
before. Do not widen that pin to a range to make an install resolve; move it with
`glyph upgrade` and rebuild.

`glyph run` builds the whole directory the file sits in, so it reports exactly
the diagnostics `glyph build` would report on that tree, warnings included. They
go to stderr after the program's output, followed by a `glyph run: N error(s), M
warning(s) in the source tree` line. A sibling module that fails to compile is
not importable but does not stop the run, and today does not change the exit
code: `glyph run` exits with whatever `main` returned.

If you drive Glyph through the Model Context Protocol, `glyph mcp [root]` speaks
MCP over stdio and exposes eighteen tools over the project. By default it lists
six: `glyph_map`, `glyph_plan`, `glyph_refactor`, `glyph_verify`, `glyph_symbol`
and `glyph_query`. `glyph_query` takes `{ tool, arguments }` and runs any of the
other twelve, answering exactly as that tool does. `glyph mcp --all-tools` lists
all eighteen by name, for an editor or client that wants them. Since 0.1.270 the
default server refuses a direct call to one of the twelve and names the
`glyph_query` call that reaches it. The tools:

- `glyph_symbol` — everything the compiler holds about one symbol, addressed by
  its `module::name` identity or by a position: kind, visibility, a record's
  fields with types, a union's variants with payloads and the syntax that
  constructs each, a callable's parameters and return, an interface's members,
  whether a `match` over it must be exhaustive, and its `@example` text. The
  module half is any module the compiler holds, including the stdlib modules it
  carries, so the prelude `Result` is `std/result::Result`. Ask this before
  writing a call, a record literal or a `match` over a type you did not
  declare.
- `glyph_impact` — what breaks if you make one named change to one declaration
  (`add_variant`, `remove_variant`, `rename`, `change_arity`,
  `change_signature_type`, `remove`, `change_behavior`), per site, with the
  diagnostic each will raise. Call it before changing a declaration, not after.
  A function read as a value is decided where the checker compared it (the
  `let` annotation, the argument, the field it lands in), and `change_arity`
  takes an optional `arity`, the parameter count after the edit, so that site
  can say whether the edit is refused there or absorbed. An argument to a
  generic parameter whose type the call infers is undecided, since the call
  infers that slot partly from the value.
  A name used in an `@example` or a `@doc` `glyph @run` fence is a site too:
  its entry carries `context` (`example` or `doc_run`, null for a site in the
  program) and names the declaration the annotation sits above.
  `change_behavior` is the edit
  that keeps a function's or component's signature and changes what it does:
  nothing stops compiling, so it walks every transitive caller instead (calls,
  JSX elements, and value reads, which make a site `UNDETERMINED`), gives each
  site its `hop` and `via`, lists the `@example`s whose call chain reaches the
  change, and names the callers no example reaches under `uncovered`.
- `glyph_variants` — every `match` site in the project over one tagged union and
  which variants each site's arms name, with the union's own variants and their
  construction syntax.
- `glyph_references` — every edge into a symbol across the project, split by
  relation (`CALLS`, `REFERENCES`, `GENERATED_FROM`), each with its provenance.
  A `CALLS` or `REFERENCES` edge carries `context` as `glyph_impact` does.
- `glyph_definition` — where the name at a position is defined, following
  imports, with the `module::name` identity so the answer chains into
  `glyph_impact`.
- `glyph_hover` — the type at a position, read inside the file's project: an
  expression, a declaration name, a parameter, an annotation, a variant, or a
  binding. A name declared in another module answers from that module's own
  declaration, so the binding in `import m { N }`, an imported function at a
  call, an imported variant used as a value and a field read off an imported
  record all have a type. A namespace import binding does not: it names a
  module, and a module has no type.
- `glyph_symbols` — search the project's declarations by name substring; each
  entry carries the identity, whether it is exported, its kind and its
  signature.
- `glyph_signatures` — search by type instead of name: every project `fn`,
  function-typed `const`, fully typed stdlib export and typed built-in method
  that fits a function type such as `fn(string) -> string`, in three tiers
  with no score. A method is named `string#trim` (never `string.trim`, which
  is the stdlib function `std/string::trim`) and matched receiver first: the
  query's first parameter is the receiver. A method newer than the `es2022`
  library the build targets is left out, since `tsc` refuses it there. `EXACT` is
  the same type; `ASSIGNABLE` means a call with arguments of the query's
  parameter types type-checks and its result fits the query's return;
  `UNDETERMINED` means nothing was refused and the checker has no rule for one
  pairing, named in `because`. With a `path`, each match says whether that
  file can import it, so a private helper in another module shows up instead
  of being written a second time. A `type` declared as a function type can be
  the query by name. Each match's `signature` is the declaration as written
  (`int` stays `int`) and `read_as` is what the checker compared. Ask it
  before writing a helper.
- `glyph_diagnostics` — check one file inside its project, returning
  `{ diagnostics, unindexed, not_run }` and the file's identity. `diagnostics`
  holds `glyph check --json`'s own coded diagnostics with ranges; `unindexed`
  names the project files that could not be read; `not_run` names the three
  checks `glyph check` makes and this does not, `tsc`, the `E0104` import
  naming no module, and `E0400` for a failing `@example`. A client that read a
  top-level array reads `diagnostics` now.
- `glyph_assignable` — can a value of one type go where another is declared,
  asked of the checker's own comparison. `WILL_FAIL` with the code it raises,
  `COMPATIBLE` only where a rule accepted, `UNDETERMINED` where no rule covers
  the pairing.
- `glyph_dependencies` — what one declaration depends on: every declaration its
  own source names, split by relation (`CALLS`, `REFERENCES`, `FIELD_ACCESS`),
  each edge with both ends, its provenance and where it sits. The mirror of
  `glyph_references`, read from the same tables at the other end.
- `glyph_exports` — what one module makes visible to an importer, from the
  compiler's own export query: every `pub` declaration and every variant a
  `pub` union hoists, each as a `glyph_symbols` entry with its identity, kind
  and signature.
- `glyph_map` — every module of the project in one call, one line each: its
  module path, the project modules it imports, and its exports' names grouped
  as types, fns, components and consts
  (`ledger/chart  imports: core/{ids, money}  types: Account  fns: kind_text`).
  A line longer than 320 characters is cut at a name and ends in `...`. Call it
  first to orient instead of reading files, then ask `glyph_exports` for the
  signatures of the module you will touch. `under` narrows the map to a path
  prefix. `signatures: true` with `under` gives one line per export with its
  signature, at most 400 characters a module, with the rest counted in
  `more`. Without `under` it is refused: name a directory, or ask
  `glyph_symbol` for one declaration whole.
- `glyph_verify` — the check after every edit. Send `paths`, the files you
  changed. It checks them and every module that imports them, directly or
  through another module, with Glyph's own checker and the server's warm
  database, so a caller the edit broke is reported in the same answer.
  When nothing is wrong the answer is one line,
  `{"checked":3,"clean":true,"not_run":["tsc","E0104","examples"]}`.
  Otherwise `summary` says whether it is `clean`, counts errors and warnings,
  and names the touched and dependent files it checked. `files` lists each touched file
  with all its diagnostics and each dependent with its errors, each carrying
  `next`. A dependent's warning is reported too when it cites a touched file:
  one on an `import` of a touched module, or one that names a declaration of
  it. It does not run `tsc --strict` or the `@example` tests, and says so;
  `glyph check` stays the final word. `glyph query verify --path <file>` is
  the same call and exits 1 when the answer is not clean.
- `glyph_implementations` — what implements a type. Glyph has no interfaces;
  a record of functions and a named function type fill that role. On a record
  type it lists every record literal the checker held to it: an annotated
  `let` or `const`, a factory's `return`, an argument or a field, through any
  second name and across modules. With `member`, each entry says what it
  supplies for that field: a function by name, or a lambda by location. On a
  function type it lists every function or lambda supplied where the type is
  declared. `not_counted` names what is left out: literals that only fit the
  shape (each listed), values passed along rather than built (each listed),
  spreads, npm and `extern_ts` values, and tests. Ask it before adding or
  changing a member.
- `glyph_calls` — the call hierarchy of one function, `incoming` or
  `outgoing`, 1 to 3 levels deep. An edge is `direct` (the callee is the
  function's name), `value` (a `const`, or a `let` no `mut` reassigns, holding
  the function) or `through_field` (`p.cancel(id)` on a record of functions,
  reaching every implementation of that member, marked `may_call`). Edges
  carry `context` for calls in tests, the call's path and range, and `cycle`
  where recursion closes; `budget` says when the depth cut the answer.
- `glyph_plan` — every edit one change needs, in order. Send the entity and
  the change you intend: `rename` (with `new_name`), `remove`,
  `change_signature_type`, `add_variant` or `remove_variant` (with
  `variant`), `add_member` or `change_field_type` (with `field`). It runs the
  queries above that answer that change and lists every site they return,
  once: the declaration first, then the implementations, then the callers,
  each by file and line, and for a variant change the `ABSORBS` sites before
  all of them. By default each entry is compact: `at` (`path:line`), its
  `group`, a one-line `edit`, the `consequence` its source states, and
  `source`, the query behind it, whose arguments are under `sources`, so you
  can run that query to see more. `not_counted` counts what the sources could
  not count, and `summary.cut` says when `limit` cut the plan. `verbose: true`
  adds each entry's range, reasons and other sources, and the text of
  `not_counted`. The answer ends with `next`, the `glyph_verify` call for
  every file it lists. Run it before editing.
- `glyph_refactor` — the plan's edits written as a patch, for `rename` (with
  `new_name`: a function, a type, a variant, a `const` or
  `module::Record.field`), `add_variant` (with `variant`, and `payload` for a
  variant that carries one), `add_member` (with `field` and `type`, and
  `optional`) and `change_signature` (with `add_param` as `name:type` and
  `at`, or `remove_param`, positions counted from 1). Each edit fulfils one
  `glyph_plan` entry, named in `plan_entry`; the only other edit is an import
  line a new arm needs. What only you can decide is written as
  `todo("...")`, which is E0273 until you replace it: a new arm in each
  `match` the plan marks `WILL_FAIL` and before the catch-all of each
  `ABSORBS` match (`leave_absorbing` lists those for review instead), a
  required field's value in each record literal (after any spread), and an
  added parameter's argument at each call, `@example` calls included. A
  removed parameter's argument is deleted. It writes nothing: `patch` is a
  diff per file, `refused` names what stops it (an invalid name, a
  collision, a type that crosses a boundary, an unindexed file, a removed
  parameter the body reads, an argument with effects, a function a field or
  a function type fixes the signature of), and `verify` is `glyph_verify` on
  the patched tree held in memory. Changing a parameter's type, the return
  type or the order is refused: use `glyph_plan`. An answer that applies ends
  with `next`, the `glyph_verify` call for the files it writes. `glyph
  refactor <kind>` writes every file or none.

Positions are 0-based `line`/`character` (UTF-16). This is the interactive
complement to `glyph build --json`, which remains the batch path for coded
diagnostics.

A relative path in a tool argument resolves against the project root, and the
paths in answers are relative to it. The server places the root when it starts:
`glyph mcp ROOT` (or `--root ROOT`), else the nearest directory at or above
where it started whose `package.json` has a `"glyph"` key, else the one such
project below it. Its connect-time instructions name the root, and a relative
path that names nothing under it is refused with the reason. From the command
line, `glyph query ... --path` is relative to the shell's current directory
instead, or to `--root` when one is given.

Without an MCP client, `glyph query` asks the same tools from the command line
and prints the same JSON: one verb per tool, taking the tool's own arguments as
flags.

```sh
glyph query symbol --entity orders::Order
glyph query signatures --type 'fn(string) -> string' --path src/main.glyph
glyph query assignable --path src/main.glyph --from 'Nullable<int>' --to int
glyph query impact --entity orders::Order --change change_signature_type
glyph query dependencies --entity checkout::announce
glyph query exports --module orders
glyph query map
glyph query implementations --entity pay::PaymentProcessor --member cancel
glyph query calls --entity pay::refund --direction incoming --depth 2
glyph query plan --entity orders::Status --change add_variant --variant Refunded
glyph query hover --path src/main.glyph --line 12 --character 6
```

The JSON goes to stdout and the exit code is 0. A refused question (a symbol
this project does not hold, a type spelling that does not parse) writes the
reason to stderr and exits 2.

## The canonical program shape

```glyph
module hello

import std/io
import std/process

fn main(argv: Array<string>) -> number {
  io.println("hello from glyph")
  return 0
}
```

- Every file starts with `module <name>`.
- A sibling module in the same source directory is imported by its bare module
  name: `import world` for `src/world.glyph`. No package prefix. Only `std/...`
  and real npm packages carry a path.
- To use both a module's namespace and its bare constructors, import it twice:
  `import rules` and `import rules { Walked, Refused }`. That is the general
  rule, not a quirk of any one module.
- `main(argv: Array<string>)` is the entrypoint. Its `number` return is the
  process exit code.
- `main` **may be `async`**: `async fn main(argv: Array<string>) -> number`. The
  runtime `await`s it.
- **`await` on a method chain.** A fluent chain of value methods awaits the whole
  chain: `await cursor.find({}).to_array()` awaits `to_array` (the async
  terminal), as in JavaScript. The Result idiom awaits the head call: `await
  load(p).map_err(f)` runs `map_err` on the awaited `Result`. A bare or namespaced
  function head (`load(...)`, `http.get(...)`) is the Result idiom; a value-method
  head (`x.method(...)`) is fluent. You write the natural thing either way.
- Imports are either **named** (`import std/result { Ok, Err }` brings names into
  scope) or **namespaced** (`import std/array` then `array.map(...)`).
- An npm package whose export *is* a function (`module.exports = f`: express,
  lodash, debug, chalk@4, commander, `gray-matter`'s `matter(text)`) is imported
  with `import express { default as app }`. `as` is legal only after `default`;
  renaming an ordinary imported name is still an error.

## The language on one page

The whole language in one program and the rules around it. Read this before
writing new code; `glyph llms` prints the rules that cause most errors, and the
sections below give each part in full.

```glyph
module orders

import std/array

pub type Status =
  | Pending
  | Paid({ transaction_id: string })
  | Cancelled

pub type Order = {
  id: string,
  total: number,
  status: Status,
  note?: string,
}

pub fn label(o: Order) -> string {
  return match o.status {
    Pending => "pending",
    Paid({ transaction_id }) => "paid ${transaction_id}",
    Cancelled => "cancelled",
  }
}

pub fn parse_total(s: string) -> Result<number, string> {
  let n = number.parse(s)?
  return match n >= 0 {
    true => Ok(n),
    false => Err("negative total: ${s}"),
  }
}

pub fn first_paid(orders: Array<Order>) -> Option<Order> {
  return array.find(orders, fn(o) -> bool { return label(o) != "pending" })
}

pub fn sum(orders: Array<Order>) -> number {
  let total = 0
  for o in orders {
    mut total = total + o.total
  }
  return total
}

pub fn make(id: string) -> Order {
  let o: Order = {
    id: id,
    total: 0,
    status: Pending,
  }
  return o
}
```

- **Modules.** Every file starts with `module <name>`. Import a sibling by
  its module name (`import orders`, then `orders.make("a")`) and the stdlib by
  path (`import std/array`). `import orders { Order, Paid }` brings names in
  bare. No relative paths, no `node:` prefix. Only `pub` names are visible
  outside.
- **`match` is the only conditional.** No `if`, `else` or `while`: write
  `match c { true => a, false => b, }`. Every arm and every record field ends
  with a comma, the last one included.
- **A `match` over a union names every variant** (E0200). An `else` arm on
  your own union hides the next variant someone adds.
- **Mutation starts with `mut`:** `mut x = e`, `mut o.status = Pending`,
  `mut m[k] = v`, `mut xs.push(v)`. `x = e` is E0008 and `xs.push(v)` without
  `mut` is E0240. `const` is for module-level values.
- **Records.** A literal takes its type from the annotation, the parameter or
  the return type. There is no `Order { ... }` form, no `{ id }` shorthand and
  no `as` cast; validate unknown data with `Order.parse(v)`, a `Result`. `==`
  compares values. Comparing types that can never be equal is E0270.
- **Tagged unions.** One variant per `|` line, at most one payload each.
  Construct `Paid({ transaction_id: "t1" })`, match `Paid({ transaction_id })`.
- **`Result` and `Option`** need no import (`Ok`, `Err`, `Some`, `None`). `e?`
  unwraps an `Ok` or returns the `Err`, inside a function returning a `Result`
  with the same error type. `Option` has no methods: `match` it or use
  `option.unwrap_or(o, d)`. A lookup that can miss returns an `Option`
  (`array.find`, `array.get`); `xs.find(f)` and `xs.at(i)` are E0242.
- **No null in Glyph's own types.** `Nullable<T>` is for boundary values. Read
  `note?: string` as `o.note ?? ""` or `option.from_optional(o.note)`.
- **Spelling.** `bool`, not `boolean`. `&&`, `||` and `!` take `bool` only.
  `"${x}"` and `+` with a string take only text-like values; a record, union
  or `Option` there is E0237. One statement per line, no `;`.
- **Functions.** `fn name(a: T) -> R { ... }`; a lambda is
  `fn(n: number) -> number { n * 2 }`. Every call to an `async fn` needs
  `await` (E0238). Loops are `for x in xs`, `for i, x in xs`,
  `for k, v in record` and `loop { ... }` with `break`.
- **Entry point.** `fn main(argv: Array<string>) -> number` returns the exit
  code, and may be `async`.

## Syntax cheat-sheet

### Bindings (`let` / `const`) and mutation (`mut`)

`mut` is a **statement prefix on a mutation**, not a kind of binding. You
introduce a binding with `let` (function-level) or `const` (module-level), and to
*change* it later you write a `mut` statement:

```glyph
module bindings

type Role =
  | Admin
  | Member

type User = {
  role: Role,
}

pub fn demo(user: User, grid: Record<string, number>, key: string, value: number, xs: Array<number>, item: number) -> number {
  let total = 0          // binding (immutable by default; prefer let)
  mut total = total + 5  // reassignment: `mut` PREFIXES the assignment
  mut user.role = Admin  // field assignment
  mut grid[key] = value  // index assignment
  mut xs.push(item)      // mutating method call
  return total
}
```

`mut` is legal in exactly four forms — `mut x = e`, `mut x.field = e`,
`mut x[k] = e`, `mut x.method(args)`. A bare assignment without `mut`
(`total = ...`) is a parse error, and `mut foo()` (a free-function call) is
illegal. Because every mutation is marked, `grep -n "^\s*mut "` is a complete
audit of all mutation in a file, for every value whose type Glyph's checker
knows.

A method that changes its array (`push`, `pop`, `shift`, `unshift`, `splice`,
`sort`, `reverse`, `fill`, `copyWithin`) is written only as the whole call of
a `mut` statement. `xs.push(4)` on its own line is E0240 (`glyph fix` writes
the `mut`), and so is using the call's value: `return xs.sort(cmp)[0]` sorts
the caller's array, so write `array.sort(xs, cmp)`, which returns a sorted
copy; read `array.get(xs, array.len(xs) - 1)` before `mut xs.pop()`. The
last expression of a body that returns a value is a use too: in
`fn f(ys: Array<number>) -> number { ys.push(4) }` write `mut ys.push(4)`,
then `return array.len(ys)`. A write through an optional field is
`mut s.opt?.push(1)`, and a deferred one goes in a function,
`let undo = fn() -> void { mut xs.pop() }` then `defer undo()`. The
receiver must be a place, as for `mut x = e`: `mut make().push(1)` is E0240.
The other way round, `mut` before a call that changes nothing is E0241:
`mut xs.concat(ys)` (write `mut xs = xs.concat(ys)`), `mut s.trim()`,
`mut array.push(xs, 1)`, `mut io.println(s)`. A receiver the checker cannot
type (an npm value) is not judged either way, and neither are the stdlib
`Set`, `Store` and `Deque` yet (G423).

A built-in method that answers "nothing there" with `undefined` is E0242
(D56): `xs.find(f)`, `xs.findLast(f)`, `xs.at(i)`, `s.at(i)`,
`s.codePointAt(i)` and `s.match(p)`. Look things up through `std/*`, which
returns an `Option` you `match`: `array.find(xs, f)`, `array.find_last(xs, f)`,
`array.get(xs, i)` (`array.get(xs, array.len(xs) - 1)` for the last element;
`array.get` answers `None` for a negative index), `string.char_at(s, i)`,
`string.code_point_at(s, i)`, and `regex.matches(p, s)` or
`regex.captures(p, s)`. A `??` default becomes the `None` arm:
`match array.get(xs, 0) { Some(v) => v, None => 0, }`.

`sort()` and `toSorted()` with no comparator compare each element's text, so
`[100, 9, 25]` sorts as `100, 25, 9`. They are E0243 unless the elements are
text (a `string`, a string-literal union, a refined `string`, or a second name
for one). Pass a comparator that is negative when `a` comes first:
`mut scores.sort(fn(a: number, b: number) -> number { return a - b })`. For a
sorted copy write `array.sort(scores, cmp)`, which always takes one;
`toSorted` is newer than the `es2022` library Glyph's tsconfig asks for.

The string members TypeScript marks deprecated draw warning E0244, which does
not fail the build: write `s.slice(1, 3)` for `s.substr(1, 2)`,
`s.trimStart()` and `s.trimEnd()` for `s.trimLeft()` and `s.trimRight()`, and
a template string such as `"<b>${s}</b>"` for `s.bold()` and the other HTML
methods.

A `let` can destructure a fixed-length array (D48), which is how a React hook's
pair is written: `let [count, set_count] = useState(0)`. The pattern holds
names, `_`, nested `[...]` patterns and a trailing `...rest`, and nothing that
can fail to match. The length must be provable: a written array literal is
counted, an `Array<T>` is refused (E0230) because it may be shorter, a React
hook's pair is counted from the hook's own type (below), and any other npm
value is emitted with a `satisfies` clause so `tsc` proves it. A `const` binds
one name and cannot destructure.

```glyph
module pairs

pub fn demo() -> number {
  let [first, [x, y], ...rest] = [1, [2, 3], 4, 5]
  return first + x + y + rest.length
}
```

### `match` is the only conditional

There is **no `if`/`else`**. Every branch is a `match`, and **every arm ends with
a trailing comma** (including the last).

```glyph
module conditionals

type Role =
  | Admin
  | Member
  | Guest

pub fn describe(role: Role, n: number, argv: Array<string>) -> string {
  let label = match role {
    Admin => "admin",
    Member => "member",
    Guest => "guest",
  }

  let sign = match n > 0 {     // match on a bool
    true => "positive",
    false => "non-positive",
  }

  let kind = match argv {                 // string-literal + array-destructuring patterns
    [] => "empty",
    ["add", text] => "add",
    [head, ..._] => "other",
    else => "fallback",                   // `else` is the catch-all, only as a whole arm
  }

  return "${label} ${sign} ${kind}"
}
```

A `match` that is the whole value of a `let` or a `mut` accepts everything a
statement accepts: a block-bodied arm, an `await` in an arm, a `break` or
`continue` that leaves the surrounding loop, and an arm that reads the binding it
is assigning (the accumulator form).

```glyph
module accumulators

import std/array
import std/io

fn is_fence(line: string) -> bool { return line == "---" }

fn no_cache() -> Array<string> { return [] }

async fn fetch_all(urls: Array<string>) -> Array<string> { return urls }

pub async fn render(lines: Array<string>, offline: bool, urls: Array<string>) -> void {
  let in_fence = false
  for line in lines {
    mut in_fence = match is_fence(line) {   // reads the binding it assigns
      true => !in_fence,
      false => in_fence,
    }
  }

  let cache = match offline {
    true => no_cache(),                   // `{}` here is an empty BLOCK, not a record
    false => await fetch_all(urls),
  }
  io.println("${in_fence} ${array.len(cache)}")
}
```

A `match` nested **inside a larger expression** (an argument, an operand, a field
of a literal) compiles to a closure, so its arms must be single expressions and a
`return` inside one is illegal. Hoist it into its own `let` and the restriction
goes away.

A name in a constructor's payload position tests the payload when it is a variant
of that payload's own union, and binds it when it is not. So
`Err(Blank) => .., Err(e) => ..` handles the `Blank` error and then every other
one, which is how it reads. Two arms that ask about the same tag twice
(`Err(e) => .., Err(other) => ..`) are `E0305`: only the first could ever run.

### Loops (`for` / `loop`)

There is no `while`. `for` iterates a bounded collection; `loop` is the
unbounded form and needs a `break`.

```glyph
module loops

import std/array
import std/io

type Item = {
  name: string,
}

fn done() -> bool { return true }

fn step() -> void { }

pub fn walk(items: Array<Item>, scores: Record<string, number>, lines: Array<string>) -> void {
  for item in items {                  // one binding: the element
    io.println(item.name)
  }

  for i, item in items {               // two bindings: index (0-based number), element
    io.println("${i}: ${item.name}")
  }

  for key, value in scores {           // over a Record: key (string), value
    io.println("${key} = ${value}")
  }

  // The array form is picked from the iterand's declared type. Iterating a call's
  // result directly gives you a STRING index and nothing complains, so bind it:
  let rows: Array<string> = array.slice(lines, 1)

  for i, row in rows {
    io.println("${i}: ${row}")
  }

  loop {                               // unbounded; `break`/`continue` are legal
    match done() {
      true => break,
      false => step(),
    }
  }
}
```

### Closures

```glyph
module closures

import std/io

pub fn demo() -> number {
  let double = fn(n: number) -> number { n * 2 }   // tail expression is the return value
  let log = fn(s: string) -> void { io.println(s) }
  log("two times four")
  return double(4)
}
```

A function type is written the same way, and `async fn(...) -> T` is the type of
one you have to await:

```glyph
module function_types

type Fetched = {
  url: string,
  outcome: bool,
}

async fn check(url: string) -> bool { return url != "" }

pub fn apply(f: fn(number) -> number, n: number) -> number { return f(n) }

pub fn task_for(url: string) -> async fn() -> Fetched {
  return async fn() -> Fetched { return { url: url, outcome: await check(url) } }
}
```

A plain `fn() -> T` emits `() => T`, so an async value does not fit it. Write the
`async` out.

A lambda's parameter may leave its type off when the lambda stands where a
function type is expected: a call argument (an array method's callback
included), an annotated `let` or `const`, a `return` from a function declared
to return one, a field of a record literal whose type is declared, or an
attribute of one of your components. It takes the type from there, with the
callee's type parameters bound from the arguments before it, so in
`array.map(users, fn(u) -> string { return u.nmae })` and in
`users.map(fn(u) -> string { return u.nmae })` `u` is a `User` and the typo is
`E0210`. With no such position (`let f = fn(q) { .. }`, an `onClick` on a DOM
element, or a value the compiler has not typed) Glyph's checker does not type
the parameter and only `tsc` sees its uses, so write the annotation there. A
written annotation is always the parameter's type.

### `Result` / `Option` and the `?` operator

```glyph
module parsing

import std/result { Result, Ok, Err }

pub fn parse_age(s: string) -> Result<number, string> {
  let n = number.parse(s)?    // `?` unwraps Ok, or returns the Err from this fn
  return Ok(n)
}
```

Rules for `?`: it may appear **only inside a function whose return type is a
`Result`**; the operand must be a `Result`; on `Ok` it unwraps to the success
value, on `Err` it returns that error from the enclosing function. The error type
`E` must match the enclosing function's `E` **exactly** (there is no `From`
conversion in v1).

`f()?.name` is optional chaining, not `?` then `.` (E0236). To read a member of
what `?` unwraps, bind it first (`let r = f()?`, then `r.name`). `glyph fmt`
writes `f()?(x)`, `f()?[0]` and `f()? ?` without parentheses (two `?` a space
apart, because `??` is the nullish operator). A statement that would start with
`(f()?).run()` comes out as `f()?` with `.run()` indented on the next line,
because a line starting with `(` starts a new expression (D104).

`??` on an `Option` or a `Result` is E0236 as well. Neither is ever null or
undefined, so `u ?? 0` on an `Option<number>` is the `Option` itself and prints
`[object Object]`. Open it with `match u { Some(n) => n, None => 0 }`. A left
side that can itself be missing (a `?.` chain, a field declared `f?:`) takes
`?? None`, which is typed as the `Option`: `match b.o ?? None {
Some(n) => n, None => 0 }`.

A `??` default has the type of its left side (D103). With `n:
Nullable<number>`, `n ?? 0` is a `number`, `n ?? m` with `m:
Nullable<number>` is a `Nullable<number>`, and `n ?? "x"` is E0204 at
`"x"`. `??` binds looser than `==`, as in TypeScript, so bracket a `??`
inside a comparison or a logical operator: `(r?.as_of ?? fallback) == "x"`.
Write `??` only on a value that can be absent: a `Nullable`, a field declared
`f?:` or a `?.` chain. On anything else the default never applies, which is
E0268, and that includes an index read (`xs[i] ?? 0`), since an index out of
range throws.
A React hook result the compiler models is typed, so a dead default on it is
E0268 too: `useId() ?? "x"`, and `n ?? 1` after `let [n, set_n] =
useState(0)`.

`&&`, `||` and `!` take `bool` operands (E0264, D99). `n || 5` on a number is
refused, because a real `0` would become `5`, and so is `!s` on a string. Write
the test out (`n != 0`, `s == ""`), give a `Nullable` its default with `??`,
and `match` on an `Option`, which JavaScript reads as true even when it is
`None`.

### Record literals and sum types

```glyph
module records

type Role =
  | Admin
  | Member
  | Guest

type User = {
  email: string,
  role: Role,
}

pub fn one() -> User {
  let u: User = {                // bare object literal; type comes from the annotation
    email: "a@b.com",            // every field, trailing comma, no `TypeName {}` prefix
    role: Admin,
  }
  return u
}
```

Every key the literal writes must be a field the declared record declares. One
it does not (`nik` where the record has `nick?`) is E0210 at the key (D57), at a
`let`, a `return`, an argument, a variant payload, a `mut`, a nested field, an
array element, a `match` arm and inside `Some`, `Ok` or `Err`. Fields from a
`...spread` and a binding that holds a wider record are not judged. The values
inside `Some`, `Ok`, `Err`, a variant payload, a `match` arm and a `mut` literal
are compared too (E0204, or E0211 for a payload).

A union **variant that carries a payload** is constructed
`Variant({ field: value })`:

```glyph
module shapes

type Shape =
  | Circle({ radius: number })
  | Square({ side: number })

pub fn unit() -> Shape {
  let c: Shape = Circle({ radius: 2 })
  return c
}
```

There is **no object-literal shorthand** (`{ email }` is rejected; write
`{ email: email }`).

**Reading an optional field.** A field declared `f?:` holds its type or
JavaScript's `undefined`, and Glyph has no type for `undefined` (D102). So
`u.middle` with `middle?: string`, and any `?.` chain, stands only where the
absence is handled on the spot:

```
u.middle ?? ""                          // a default: a `string`
u.middle == "Lee"                       // a comparison: false when absent
u.inner?.name ?? ""                     // a further `?.` link, then `??`
mut s.tags?.push("x")                   // the whole call of a `mut` statement
option.from_optional(u.middle)          // an `Option<string>` (import std/option)
```

Binding it, passing it, returning it, interpolating it, putting it in a record
field or a JSX child, using it as an operand, reading `.x` off it, and
`match`ing on it are E0235. `tsc` accepts several of these, and at run time an
interpolation prints `undefined` and a record built from the value fails its
own `parse` (D45). Copy a record that has one with a spread:
`{ ...u, email: e }` keeps an absent field absent. An object pattern may
compare the field with a literal (`{ middle: "x" }`) or skip it with `_`, and
do nothing else with it. `glyph fix` wraps the scrutinee of `match r.f { Some(..) => .., None => .. }`
in `option.from_optional(...)`; every other E0235 is yours to repair.
A field typed `Component` or React's `ReactNode` is the exception: both include
`undefined`, which React renders as nothing, so `{props.children}` with
`children?: ReactNode` reads as a `ReactNode` anywhere.

### JSX (components)

`component` declarations emit React function components. JSX control flow uses a
**restricted set of directives** — `<if>`, `<else>`, `<for>`, `<match>`,
`<case>` — not arbitrary `{cond && ...}` expressions: a `{cond && <el/>}` child
is E0264, whose help writes the `<if>`. An `<if>`'s `cond` is a `bool`, as every
operand of `&&`, `||` and `!` is (D99), so a number is tested with `!= 0` and a
string with `!= ""`. A component takes no parameter or one props record, which
is the object its element's attributes build: `component Greeting(name:
string)` is E0229.

```glyph needs-react
module greeting

pub component Greeting(props: { name: string }) {
  return <div>
    <if cond={props.name != ""}>
      <span>Hello, {props.name}</span>
    </if>
    <else>
      <span>Hello, stranger</span>
    </else>
  </div>
}
```

Children written between a component element's tags are its `children` prop,
as in TSX: they fill a required `children: Component`, a lone `{expr}` child is
checked against the declared type, and a component whose props record declares
no `children` refuses them (E0210). `key` is not a prop: write it as its own
attribute, never inside a spread (E0211).

```glyph needs-react
module card

pub component Card(props: { title: string, children: Component }) {
  return <section>
    <h2>{props.title}</h2>
    {props.children}
  </section>
}

pub component Page() {
  return <Card title="Notes">nothing yet</Card>
}
```

`<for>` names its loop variable before `in`, and takes the list and the React
key as attributes. `<match>` takes the value, and each `<case>` takes the
pattern a `match` arm takes: `<case Loading>`, `<case Loaded(items)>` for one
value, `<case Loaded({ todos })>` for the fields of a record payload. There is
no `bind` attribute (E0231). The names are typed from the payload, so a
misspelled field is E0210, and a case whose pattern tests a value
(`<case Done({ status: 404 })>`) does not cover its variant by itself:

```glyph needs-react
module todo_list

type Todo = { id: number, text: string, }

pub type Load = Loading | Loaded({ todos: Array<Todo> }) | Failed({ message: string })

pub component TodoList(props: { load: Load }) {
  return <match value={props.load}>
    <case Loading>
      <p>Loading...</p>
    </case>
    <case Loaded({ todos })>
      <ul>
        <for todo in={todos} key={todo.id}>
          <li>{todo.text}</li>
        </for>
      </ul>
    </case>
    <case Failed({ message })>
      <p>{message}</p>
    </case>
  </match>
}
```

Text between tags is read as written, so `<p>don't stop</p>` and `<p>50% off; "quoted"</p>`
are plain text, and text over several lines is one child joined with spaces.
Spaces on one line are kept, so `{first} {last}` renders with the space. Four
things cannot appear in it (E0012): `}` and `>` (write `{"}"}`, `{">"}`), `//`
(write `{"see http://example.com"}`), and an HTML entity such as `&amp;` or
`&nbsp;`, which TSX would decode (write the character itself, `{"<"}` for
`&lt;`, or `{"\u{A0}"}` for `&nbsp;`; the error names the character). A comment
among children goes in a comment-only child:

```glyph needs-react
module notes

pub component Notes() {
  return <div>
    {
      // the heading comes from the route
    }
    <h1>Notes</h1>
  </div>
}
```

### Template strings

`"Hello, ${user.email}"` interpolates expressions, calls included:
`"total: ${format_money(sum)}"`. Write `\${` for a literal dollar-brace. Inside
the `${}` of a `"..."` string you cannot write another string literal
(`"${f("x")}"`) or a backslash (`"${f(\"x\")}"` is E0002). Bind the value to a
`let` first, or write the whole string as `"""..."""`, whose `${}` holds a string
literal as written: `"""total: ${f("x")}"""`. An escape outside the `${}`
(`"a\n${x}"`) is fine.

A `"..."` string decodes six escapes and nothing else: `\n` (newline), `\t`
(tab), `\r` (carriage return), `\"` (a literal quote), `\\` (a literal
backslash), and `\u{HEX}` for an arbitrary Unicode code point by its hex value,
`\u{1b}` for ESC among them. Anything else after a backslash is a lex error
(E0001).

A normal string may also span lines: a raw newline inside `"…"` is kept
verbatim, and it means the same thing as `\n`.

```
let usage = "usage: report <file>
  --json    machine-readable output
"
```

There is a second spelling, `"""..."""`, which is raw: escapes are not decoded,
so a `\n` inside one stays a backslash and an `n`. Everything else is the same,
including interpolation: `"""a ${b}"""` interpolates just like `"a ${b}"`. Reach
for it when the text is full of backslashes or quotes (a regex, a snippet of
another language, a `@doc` block), or when a `${}` needs a string literal.
`glyph fmt` copies a multi-line `"""` literal through verbatim, and keeps a
single-line one that interpolates in the `"""` spelling.

## The standard library

Two ways to read a module's real signatures when it is not written out below
(`std/intl` and `std/schema` are shipped and importable but not detailed
here). Import a name it does not export and read
the error, which lists the ones it does:

```
[E0105] import: `nonexistent` is not exported by `std/random` (exports: Rng, seeded)
```

Or read the emitted runtime: `glyph build` writes the stdlib source it used to
`<out>/.glyph-runtime/std/*.ts`. That directory holds only the modules your
project imports, not all 37, so it answers "what does this give me" for a module
you already use and cannot introduce you to one you do not.


Call namespaced functions as `module.fn(...)`. Types and constructors come in via
named imports. Signatures below are in Glyph terms.

### Prelude — available with no import

```
number.to_string(n: number) -> string
number.parse(s: string) -> Result<number, string>
result.all<T, E>(xs: Array<Result<T, E>>) -> Result<Array<T>, E>   // first Err wins
print(message: string) -> void                       // quick stdout line
assert(condition: bool) -> void                      // throws if false
todo(note: string) -> never                          // E0273 at every use (D105)
```

Ambient types (usable with no import): `number`, `string`, `bool`, `void`,
`Array<T>`, `Record<K, V>`, `Schema<T>`, `Issue`. A module may declare its own
`Issue`; it then names the prelude one `schema.Issue` (`import std/schema`,
D95). A name beginning with `__` is the compiler's and is E0110 anywhere it
would bind.

### std/result

```
type Result<T, E>            // constructors: Ok(value), Err(error)
result.map(f)               // method: transform the Ok value, fn(T) -> U gives Result<U, E>
result.map_err(f)           // method: transform the Err value, fn(E) -> F gives Result<T, F>
```

Both are typed. The callback's parameter is the receiver's `T` or `E`, so an
untyped lambda reads it from there, and the value after `r.map_err(f)?` has the
payload's type. An `async` callback is refused (D40). A callback that returns a
`Result` nests: `map` gives `Result<Result<U, E2>, E>`.

### std/option

```
type Option<T>              // constructors: Some(value), None
option.from_optional(r.f)   // a read that may be absent, as an Option (D102)
option.map(o, f)            // Some(f(value)), or None
option.unwrap_or(o, d)      // the Some value, or d
option.ok_or(o, err)        // Ok(value), or Err(err): a Result<T, E>
```

`Option` has no methods: `o.map(f)` is E0210, and its help names
`option.map(o, f)`. `option.unwrap_or` takes a default of the option's own
type, so `option.unwrap_or(o, "x")` on an `Option<int>` is E0211.
`option.ok_or(o, "missing")?` reads the value or returns the `Err`.

`option.from_optional` takes a field declared `f?:` read with a plain dot, or a
`?.` chain, and nothing else: `undefined` becomes `None` and any other value
`Some(value)`, so `0`, `""` and `false` are `Some`. A value that is always
present is E0267 (write `Some(x)`), and so is an optional field that holds an
`Option` (write `b.o ?? None`).

### std/nullable

`Nullable<T>` is TypeScript's `T | null` (D45), the shape a wire field takes
when the sender writes `null`. There is no `null` literal: write the empty value
as `nullable.none()` and a present one as `nullable.of(v)`. Compare a `Nullable`
with `==` or `!=` against a value or against either of those
(`n == nullable.none()`, `status == nullable.of("chargeback")`). Give it a
default with `??`. To `match` on it, turn it into an `Option` first.

```
nullable.to_option<T>(n: Nullable<T>) -> Option<T>    // null becomes None
nullable.from_option<T>(o: Option<T>) -> Nullable<T>  // None becomes null
nullable.none<T>() -> Nullable<T>                     // the empty value
nullable.of<T>(value: T) -> Nullable<T>               // a present value
nullable.is_null<T>(n: Nullable<T>) -> bool
```

### std/regex

A pattern is a `regex.Pattern`: a string whose text is fixed when the program
is written, compiled to a JavaScript `RegExp` on each call, so character
classes, anchors and groups work as they do there (`regex.matches("\\s", s)`
tests for whitespace). Write a pattern with many backslashes as a raw
`"""..."""` string.

```
regex.matches(pattern: Pattern, text: string) -> bool
regex.find_first(pattern: Pattern, text: string) -> string        // "" when nothing matches
regex.find_all(pattern: Pattern, text: string) -> Array<string>   // every match
regex.captures(pattern: Pattern, text: string) -> Array<string>   // groups of the first match, from group 1
regex.captures_all(pattern: Pattern, text: string) -> Array<Array<string>>
regex.replace_all(pattern: Pattern, text: string, replacement: string) -> string  // inserts it as written
regex.replace_all_template(pattern: Pattern, text: string, template: Template) -> string  // expands $&, $1, $$; a constant
regex.split(pattern: Pattern, text: string) -> Array<string>
regex.escape(text: string) -> Pattern                             // a pattern matching exactly text
regex.from_trusted(p: Trusted<string>) -> Result<Regex, RegexError>  // a pattern decided at run time
regex.matches_with(r: Regex, text: string) -> bool                // each function has a `_with` twin taking a Regex
```

A pattern read at run time is E0239: a parameter, a field, a call result. A
literal, a `const`, a `+` of constants and `regex.escape(text)` are constant,
and a function that passes a pattern through declares it `regex.Pattern`. A
constant pattern that does not compile is E0276. A pattern decided at run time
goes through `regex.from_trusted`, which answers `Err` instead of throwing. A
replacement built at run time is inserted as written. See the `untrusted-text`
topic.

### std/array

A stdlib function never mutates an array it is passed; the runtime declares
every array parameter `ReadonlyArray<T>`, and the signature gate holds every
row to it.

```
array.find<T>(xs, predicate) -> Option<T>
array.find_last<T>(xs, predicate) -> Option<T>   // the last match
array.filter<T>(xs, predicate) -> Array<T>
array.map<T, U>(xs, f) -> Array<U>
array.zip<A, B, C>(a, b, f) -> Array<C>
array.len<T>(xs) -> int
array.push<T>(xs, x) -> Array<T>            // returns a new array
array.concat<T>(a, b) -> Array<T>
array.reverse<T>(xs) -> Array<T>
array.slice<T>(xs, start, end?) -> Array<T>
array.any<T>(xs, predicate) -> bool
array.all<T>(xs, predicate) -> bool       // true on []; stops at the first false
array.contains<T>(xs, value) -> bool
array.sort<T>(xs, compare) -> Array<T>
array.fold<T, A>(xs, init, f) -> A          // f is (acc, x); no index
array.fold_while<T, A>(xs, init, f, done) -> A   // stops before the next element once done(acc) is true
array.try_fold<T, A, E>(xs, init, f) -> Result<A, E>  // f returns Result<A, E>; the first Err is the result
array.max(xs: Array<number>) -> Option<number>          // None on []
array.min(xs: Array<number>) -> Option<number>          // None on []
array.sum(xs: Array<number>) -> number                  // 0 on []
array.max_by<T>(xs, key: fn(T) -> number) -> Option<T>  // ties: first element wins
array.min_by<T>(xs, key: fn(T) -> number) -> Option<T>  // ties: first element wins
array.index_of<T>(xs, value) -> Option<int>
array.flat_map<T, U>(xs, f) -> Array<U>     // flattens one level
array.range(count) -> Array<int>               // [0, 1, ..., count-1]
array.range_from(start, end) -> Array<int>     // [start, ..., end-1]
```

`fold_while` is the early exit `fold` lacks: `done(acc)` is checked before each
element, so a search stops the moment the answer is known (alpha-beta pruning is
`done = fn(w) { return w.alpha >= w.beta }`). `try_fold` is the error-carrying
form: its callback returns `Result<A, E>`, the first `Err` is the result, and a
`match` over the call must have an `Err` arm. There is no `Step<A>` type.

```glyph
module main

import std/array
import std/io

fn spend(spent: int, cost: int) -> int {
  return spent + cost
}

fn over(spent: int) -> bool {
  return spent >= 10
}

fn add_positive(sum: int, x: int) -> Result<int, string> {
  return match x < 0 {
    true => Err("negative ${number.to_string(x)}"),
    false => Ok(sum + x),
  }
}

pub fn main() -> void {
  // 15: stops before the 7, because 4 + 5 + 6 already reached the budget
  io.println(number.to_string(array.fold_while([4, 5, 6, 7], 0, spend, over)))
  match array.try_fold([1, 2, 0 - 1, 4], 0, add_positive) {
    Ok(total) => io.println(number.to_string(total)),
    Err(e) => io.println(e),   // "negative -1"; the 4 is never visited
  }
}
```

### std/string

```
string.from(value) -> string
string.join(parts, separator) -> string
string.split(s, separator) -> Array<string>
string.len(s) -> int
string.trim(s) -> string
string.lower(s) -> string
string.upper(s) -> string
string.contains(s, substring) -> bool
string.starts_with(s, prefix) -> bool
string.ends_with(s, suffix) -> bool
string.repeat(s, count) -> string           // a negative count yields "" (TS throws)
string.pad_start(s, width, pad?) -> string  // pad defaults to a space
string.pad_end(s, width, pad?) -> string
string.slice(s, start, end?) -> string
string.index_of(s, needle, from?) -> Option<int>      // None, not -1
string.replace_all(s, from, to) -> string   // every occurrence
string.trim_start(s) -> string
string.trim_end(s) -> string
string.char_at(s, i) -> Option<string>       // the whole character starting at index i
string.code_point_at(s, i) -> Option<int>    // its code point
string.chars(s) -> Array<string>             // each whole character, as `for c in s` steps
```

Argument order: every module except `std/regex` takes the subject first;
`std/regex` takes the pattern first. So `string.replace_all(s, from, to)` and
`regex.replace_all(pattern, text, replacement)` are opposite orders, as are
`string.split(s, separator)` and `regex.split(pattern, text)`. A swapped
`string` call compiles and prints the wrong thing; a swapped `regex` call puts
the text where a constant pattern belongs and is E0239.

Indices are UTF-16 code units, and no function hands back half of a surrogate
pair. `string.char_at` and `string.code_point_at` return the whole character
that starts at a code-unit index, or `None` when the index is out of range
(negative included) or falls on the second half of a pair or a lone surrogate:
on `"a😀"`, `char_at` at 1 is `Some("😀")` and at 2 is `None`. There is no
`chars`. `s[i]` and `s.charAt(i)` give the whole character that starts at
`i`, and `string.slice` (and `s.slice` and `s.substring`) cuts only between
characters, and `string.split(s, "")` splits into whole characters: on
`"a😀"`, `s[1]` is `"😀"`, while `s[2]`, `s.charAt(2)` and
`string.slice(s, 2, 3)` throw a `RangeError` naming the index. To step by
character, write `for c in s` or use `string.chars(s)` (`["a", "😀"]`).

Glyph models the return type of these functions, so `for i, part in string.split(s, ",")`
binds a numeric index with no annotation. That includes the six with a `?`
parameter (`string.slice`, `string.index_of`, `string.pad_start`,
`string.pad_end`, `array.slice`, `json.stringify`): the arity check takes a
range, so `string.pad_end(s, 4)` and `string.pad_end(s, 4, "-")` both pass and
`string.pad_end(s)` is E0213 ("Pass from 2 to 3 arguments"). A `match` on
`string.index_of` with no `None` arm is E0200. A Glyph function type cannot
spell an optional parameter, so `glyph llms --json` gives these rows
`signature: null` and lists one complete type per legal arity under
`call_forms`; read that field, not `signature`, for them.

### std/io

```
io.println(message) -> void
io.eprintln(message) -> void                // to stderr
io.print(message) -> void                   // no newline: a prompt shares its line
io.eprint(message) -> void                  // to stderr, no newline
io.is_terminal() -> bool                    // is stdout a terminal, not a pipe
io.stdin_is_terminal() -> bool              // is a person typing, not a file piped in
io.read_line() -> Option<string>            // one line, as soon as it arrives; None at EOF (files: fs.open_lines)
io.read_to_string() -> string               // the rest of stdin
```

`read_line` does not wait for stdin to close, so an interactive loop (prompt,
read, respond) works. It strips a trailing `\r`, and returns a final
newline-less line once before `None`. `read_to_string` drains the same buffer:
first call gets all of stdin, a call after some `read_line`s gets the rest.

### std/json

```
json.parse<T>(text) -> Result<T, Array<Issue>>            // checks the value against T; see below
json.parse_with<T>(text, schema) -> Result<T, Array<Issue>>
json.stringify(value, options?) -> string                 // options: { indent: number }
```

`json.parse<T>(text)` checks the decoded value against `T` before it returns
`Ok`, whether you import the module (`import std/json`) or the function
(`import std/json { parse }`). A record or union is checked by `T.schema`, so a
failure names the field's path. Any other `T` (`int`, `Option<User>`,
`Record<string, int>`, an alias of `Array<User>`) gets the check a record field
of that type gets. If `T` is a record with a field that has no runtime check,
the call is E0304, and so is a `T` with no runtime check of its own: a type
parameter, an `extern_ts` type, a package type, an interface, `Result`, a
generic tagged union, or an `Option`, `Nullable` or `Record` of one. A
container of `unknown` is checked by its shape (`Array<unknown>` must be an
array). An alias imported from another module is checked against that
module's types: a name its body imports from a third module, by name or
through a namespace, is followed there, generic records included. A body
naming a type its module keeps private, or a `std` or package type, is E0304,
and so is one applying a generic record with a field of its own that has no
runtime check (`h: H` with `H` an `extern_ts` type). That last rule also
covers `json.parse<Page<User>>`, `Page.parse<User>(v)` and a field typed
`Page<User>`. A `Page` imported from another module is judged by its own
module's walk, as an imported record is: a field typed by a record that module
keeps private is followed into that record, and is E0304 only for a field the
record cannot check. A `match … is T` or `<case is T>` pattern is judged the
same way, and `is Array<X>` and `is Record<K, V>` check every element or
value with `X`'s or `V`'s check, so one whose part type has no runtime check
is E0304. An `is T` arm runs the check a field of type `T` gets:
`typeof` for a primitive, `Number.isInteger` for `int`, membership for a
string-literal union and the descriptor for a record or tagged union, each
reached through second names (`type Seed = int`, then `is Seed`), across
as many modules as the chain runs through.
`Option`, `Result`, `Nullable` and `unknown` are not `is` targets (E0300). Every
`Record<K, V>` check also checks each key against `K`: a
string-literal union's keys are exactly its members, every member present; a
`where`-refined string's keys pass its predicate; an `int` or `number` key is
the spelling of a number. A key type with no runtime check is E0304, and so is
a generic record with a `Record` field keyed by one of its type parameters,
applied to anything but `string` (`json.parse<Idx<Tier>>`). Inside a generic `fn` or
`component`, any check naming one of its type parameters, bare or as a part, is
E0304 too, since the parameter is erased at run time: `is T`, `is Array<T>`,
`json.parse<T>`, `json.parse<Array<T>>`, `Box.parse<T>(v)`, `T.parse(v)`,
`T.is(v)` and `T.schema`. The name is read by scope, so inside `fn f<Doc>`
both the type and the value `Doc` mean the parameter even when the module
declares a `type Doc`.
A tagged union's variant payloads are checked like a record's fields: with
`U = A({ h: H }) | B`, `json.parse<U>`, `U.parse(v)` and a field typed `U` are
E0304 naming `h` of variant `A`.
`json.parse(text)` with no type argument, or
`json.parse<unknown>`, is the unchecked read; to read a `T` you cannot name a
check for, take a `Schema<T>` and call `json.parse_with(text, schema)`.
`json.parse` validates only where it is called by name: a `json.parse` value
(`let p = json.parse`) takes no type arguments (E0233) and returns `unknown`.
The unchecked read is a `Result<unknown, Array<Issue>>` wherever it lands;
annotating it as `Result<User, …>` does not make it one.

### Runtime validators (`T.parse` / `T.is` / `T.schema`)

Every record (and non-generic union) type `T` you declare also generates a
runtime descriptor with three members. This is the mechanism behind
`json.parse<T>`, and it is how a boundary value becomes typed:

```
T.is(value: unknown) -> bool                          // shape guard for declared fields
T.parse(value: unknown) -> Result<T, Array<Issue>>    // validate an unknown into a Result
T.schema                                              // a Schema<T> (e.g. T.schema.array())
```

Use `T.parse` on an already-decoded `unknown` (a request body, a config object);
use `json.parse<T>(text)` when you have a raw JSON *string*. There is no `as`
cast in Glyph, so `T.parse` (or a `match`/`is` narrowing) is the only way to go
from `unknown` to `T`. An annotation is not one: `let a: Result<User,
Array<Issue>> = json.parse(body)` does not make the unchecked read a `User`,
and the checker refuses it (E0204). An `unknown` value stands only where
`unknown` is declared, at any depth: `let s: string = u` is E0204, `takes(u)`
is E0211, and so is an `Array<unknown>` where `Array<string>` is declared.
`glyph check --no-tsc` and the agent gate refuse these too.

```glyph
module validate

type User = { id: number, name: string }

pub fn handle(body: unknown) -> string {
  return match User.parse(body) {   // untrusted input, validated
    Ok(user) => user.name,
    Err(_) => "invalid",
  }
}
```

A type parameter has no runtime check, so `json.parse<T>` inside `fn
decode<T>` is E0304. Take the schema as an argument instead, and the caller
passes the one its type has:

```glyph
module decode

import std/array
import std/json

type User = { id: number, name: string }

fn decode<T>(text: string, schema: Schema<T>) -> Result<T, string> {
  return match json.parse_with(text, schema) {
    Ok(value) => Ok(value),
    Err(issues) => Err("${array.len(issues)} issue(s)"),
  }
}

pub fn user(text: string) -> Result<User, string> {
  return decode(text, User.schema)
}
```

A record descriptor is strict by default: it confirms the declared fields *and*
rejects a value carrying undeclared keys. Put `@open` above a `type` to allow
extra keys (`@open` then the `type` line). An optional field (`f?: T`) is an
absent key or a `T`: a key holding `null` or `undefined` is a `"type"` issue,
in `is` and `parse` alike, so declare `f?: Nullable<T>` where the sender writes
`null` (D45).

Each `Issue` has a `message` string and an optional `code`: `"missing"`,
`"type"`, `"refinement"`, `"unexpected"`, or `"depth"`. A `??` default for
`code` is held to that set, so read it with `option.from_optional(i.code)`
when you want a fallback outside it. No generated check walks a value nested more
than 1000 objects and arrays deep (`MAX_DEPTH` in `std/schema`, D50): `is` and
`T.is` answer `false`, and `T.parse`, `T.schema.parse` and `json.parse<T>`
return one issue with `code: "depth"`, never a stack overflow. A cyclic value
is refused the same way.

A **generic** record type (`Paginated<T>`) also gets a descriptor. Call it with
the type argument: `Paginated.parse<User>(body)` validates the page deeply —
each `items` entry is checked as a `User`, not just for presence. The `is`
pattern works the same: `match v { is Paginated<User> => ..., else => ... }`.
The compiler synthesizes the per-parameter checker at the call site, so the type
argument must be given explicitly. A generic descriptor omits the `.schema`
member. Scope today: descriptors cover records, generic records and
non-generic tagged unions; a generic union and an imported `.d.ts` type don't
get one (materialize an imported type with `glyph gen dts` to give it one). A `.d.ts` (or OpenAPI) discriminated
union (`{ kind: "a"; ... } | { kind: "b"; ... }`) materializes as a tagged union
of generated variant records plus a `parse_<Name>(v)` dispatcher that reads the
tag and validates into the right variant.

To build a validator *combinator* (a `zod`-style `object_schema`) whose output
type follows the shape you pass, use the `infer_output<Shape>` type operator so
you don't repeat the output type by hand:

```glyph fragment-of=infer-output
fn object_schema<Shape: Record<string, Schema<unknown>>>(
  shape: Shape,
) -> Schema<infer_output<Shape>> {
  // the body builds the validator; the whole program is below
}

// The shape must produce a `User`, or this does not compile:
const user_schema: Schema<User> = object_schema({
  name: string_schema(),
  age: number_schema(),
})
```

Whole, and compiled. `string_schema` and `number_schema` stand in for the leaf
parsers a validator library gives you, which is what `extern_ts` is for:

```glyph example=infer-output
module schemas

type User = {
  name: string,
  age: number,
}

fn string_schema() -> Schema<string> {
  return extern_ts("{ parse: (v: unknown) => typeof v === 'string' ? { ok: true, value: v } : { ok: false, issues: [] } } as never")
}

fn number_schema() -> Schema<number> {
  return extern_ts("{ parse: (v: unknown) => typeof v === 'number' ? { ok: true, value: v } : { ok: false, issues: [] } } as never")
}

fn object_schema<Shape: Record<string, Schema<unknown>>>(
  shape: Shape,
) -> Schema<infer_output<Shape>> {
  return extern_ts("shape as never")
}

// The shape must produce a `User`, or this does not compile:
const user_schema: Schema<User> = object_schema({
  name: string_schema(),
  age: number_schema(),
})
```

`infer_output<Shape>` unwraps each field's parser to the type it outputs, so the
compiler derives the schema's output type from the shape and checks it against
your annotation. It matches a parser field *structurally* (any
`{ parse(input: unknown) -> Result<V, _> }`), so the wrapper need not be named
`Schema` — your own `Codec<T>` works too. The generic parameter is bound with
`<Shape: Bound>` (this is how generic bounds are written; they lower to a
TypeScript `extends` clause).

### std/fs

```
type ErrorKind = NotFound | IsADirectory | NotADirectory | PermissionDenied | AlreadyExists | Other({ code: string })
type FsError = { kind: ErrorKind, message: string }
type FileInfo = { is_dir: bool, is_file: bool, size: int, modified: int }   // size bytes, modified epoch ms
fs.read_text(path) -> Result<string, FsError>
fs.write_text(path, contents, options?) -> Result<void, FsError>   // options: { create?: "always" | "exclusive", follow_links?: bool }
fs.append_text(path, contents, options?) -> Result<void, FsError>   // append, creating the file (append-only logs)
fs.make_dir(path) -> Result<void, FsError>                // create dir + parents, idempotent (mkdir -p)
fs.exists(path) -> bool
fs.remove(path) -> Result<void, FsError>     // ErrorKind.NotFound for a missing file
fs.read_dir(path) -> Result<Array<string>, FsError>       // entry names, not full paths; not recursive, OS order
fs.is_dir(path) -> bool                                   // false for a missing or unreadable path
fs.stat(path) -> Result<FileInfo, FsError>                // follows symlinks
fs.read_bytes(path) -> Result<Bytes, FsError>             // the octets, undecoded (std/bytes)
fs.write_bytes(path, contents, options?) -> Result<void, FsError>
fs.append_bytes(path, contents, options?) -> Result<void, FsError>
type LineReader                                           // a file open for reading line by line; opaque
fs.open_lines(path) -> Result<LineReader, FsError>        // a directory opens, then fails on the first next_line
fs.next_line(r) -> Result<Option<string>, FsError>        // next line without its `\n` (and a `\r` before it); Ok(None) at the end
fs.close_lines(r) -> void                                 // for stopping early; idempotent
```

`match e.kind` is checked for exhaustiveness like any union you declared: cover
all six kinds (including `fs.ErrorKind.Other({ code })`) and you need no `else`
arm; omit one and the build fails with E0200. A write follows a link at its path
and replaces an existing file unless told otherwise: `{ create: "exclusive" }`
is `AlreadyExists` for anything there, and `{ follow_links: false }` is `Other`
with `ELOOP` for a link. Walk a tree with `read_dir` +
`is_dir` + `path.join`; there is no `walk` helper.

`read_text` holds the whole file; `open_lines` holds one 64 KiB chunk per reader
and hands out a line at a time. A read error is `Err`, never `None`, so a
`match` over `next_line` with no `Err` arm is E0200. Reaching the end closes the
reader and so does an error; `close_lines` is for stopping early. No `owned`
tracking: close it or let `next_line` reach the end. The reads block the event
loop, so not in a program that also serves a socket or HTTP.

```
let r = fs.open_lines(path)?
let first = fs.next_line(r)?     // Ok(Some(line)), Ok(None) at the end, Err on a read error
fs.close_lines(r)                // only when stopping before the end
```

The `_text` calls decode and encode UTF-8; use `_bytes` for any file that is not
text. `read_text` on a PNG replaces every byte that is not valid UTF-8 with
U+FFFD and reports success.

### std/bytes

An immutable sequence of octets, and the codecs between octets and text. Reach
for it whenever the data is not text: a binary file, an HMAC key, a wire frame.

```
type Bytes                                   // a Uint8Array at run time
type BytesError = { message: string, index: int }   // index is a position in the rejected input
bytes.empty -> Bytes
bytes.from_array(xs: Array<int>) -> Result<Bytes, BytesError>   // rejects anything outside 0..255
bytes.to_array(b) -> Array<int>
bytes.from_text(text) -> Bytes               // UTF-8 encode; total
bytes.to_text(b) -> Result<string, BytesError>      // UTF-8 decode; rejects, never substitutes U+FFFD
bytes.len(b) -> int
bytes.get(b, i) -> Option<int>
bytes.slice(b, start, end?) -> Bytes         // a copy; bounds clamp
bytes.concat(a, b) -> Bytes
bytes.join(parts: Array<Bytes>) -> Bytes
bytes.equals(a, b) -> bool                   // by value; `==` compares references
bytes.index_of(haystack, needle) -> Option<int>
bytes.starts_with(b, prefix) -> bool
bytes.to_hex(b) -> string / bytes.from_hex(s) -> Result<Bytes, BytesError>
bytes.to_base64(b) -> string / bytes.from_base64(s) -> Result<Bytes, BytesError>
bytes.to_base64url(b) -> string / bytes.from_base64url(s) -> Result<Bytes, BytesError>
bytes.to_base32(b) -> string / bytes.from_base32(s) -> Result<Bytes, BytesError>
```

Every decode returns a `Result` and names the offending position in `index`,
because node's `Buffer` accepts malformed input silently: `Buffer.from("zz",
"hex")` is an empty buffer and no error. There is no integer codec; a big-endian
read is ordinary arithmetic over `bytes.get`, and past 32 bits a shift is wrong
anyway, so divide. The module touches no host API, so it runs in a Web Worker.

### std/net

TCP. Events are individual functions, as in `std/websocket`; there is no
event-name string to misspell and no callback parameter to narrow.

```
type Socket
type Server / type ServerError = { kind, message, code }
net.listen(host, port, on_connection) -> Result<Server, ServerError>   // async; resolves when BOUND
net.stop(s) / net.port(s) / net.on_stop(s, fn() {}) / net.on_server_error(s, fn(e) {})
net.connect(host, port) -> Socket
net.on_connect(s, fn() {}) / on_text(s, fn(text) {}) / on_data(s, fn(bytes) {})
net.on_close(s, fn() {}) / on_error(s, fn(message) {})
net.send(s, text) / net.send_bytes(s, data)
net.close(s) / net.destroy(s) / net.no_delay(s, enabled)
net.peer_address(s) -> Option<string> / net.peer_port(s) -> Option<int>
```

`listen` resolves when the port is **bound**, so a port already in use is an
`Err` you match rather than a throw, and `e.kind` is `"in_use"`/`"denied"`/
`"unavailable"`/`"other"` rather than a string to scrape. A server is a resource:
`stop` it, `on_stop` says when it stopped, stopping twice is a no-op. `host` has
no default: `"127.0.0.1"` is local-only, `"0.0.0.0"` is the network. There is no
`serve`; it resolved only on close, nothing could close it, and every caller was
forced to write a `match` arm that could never run. Use `on_text` for a text protocol: it holds a decoder
per socket, so a character split across two packets survives, where decoding each
chunk alone would produce two replacement characters. Use `on_data` for binary.
TCP has no message boundaries, so carry your own delimiter; two `send`s can
arrive as one read. A server cannot be stopped once started.

### std/url

Parse, build and resolve URLs, over the host's WHATWG parser. No node
dependency. A `Url` is a record because its parts are data.

```
type Url = { scheme, host, port: Option<int>, path, query, fragment: Option<string> }
type Param = { key: string, value: string }
url.parse(text) -> Result<Url, string>          // absolute only; a username and password are dropped
url.join(base, relative) -> Result<Url, string> // resolves ../ and //host
url.format(u) -> string
url.query_params(query) -> Array<Param>         // in order, repeats kept
url.query_param(query, name) -> Option<string>
url.to_query(params) -> string
url.encode_component(text) -> string
url.decode_component(text) -> Result<string, string>
```

Use it rather than splitting the string: `https://evil.com@example.com/` has host
`example.com`, and a hand-rolled parser gets that wrong in the direction that
matters. `query_params` is an array because `?tag=a&tag=b` is legal.

`join`'s `Err` comes from the *base*, not the relative reference. The WHATWG
parser resolves anything that is not itself a URL as a relative path, so
`join("https://x.test/feed.xml", ":::")` is `Ok(https://x.test/:::)`. Only a
`base` the parser cannot make sense of fails:
`join("not a base", "/x")` is `Err(cannot resolve "/x" against "not a base")`.
Do not expect an `Err` arm to catch a malformed link; it never will.

### std/dns

```
type MailHost = { priority: int, host: string }
dns.lookup(hostname) -> Result<string, string>          // async; asks the OS, sees /etc/hosts
dns.ipv4(hostname) / ipv6 / text -> Result<Array<string>, string>   // async; queries DNS directly
dns.mail(hostname) -> Result<Array<MailHost>, string>   // async
```

`lookup` before dialling, `ipv4` when the question is about the record itself.
`text` joins the 255-byte chunks DNS splits a long TXT value into.

### std/tls

```
tls.connect(host, port, timeout_ms) -> Result<Socket, string>   // async; Ok means the certificate was accepted; the deadline is required
```

A TLS socket is a `net.Socket`, so `std/net`'s functions all apply. Verification
is on and cannot be turned off. Resolves after the handshake, so the failure
arrives before there is anything to write. No TLS server; terminate in front.

### std/process

```
process.args() -> Array<string>
process.exit(code) -> never
process.set_exit_code(code) -> void         // record the code, keep running
process.exit_code() -> int                  // what it will currently leave with
process.env(name) -> Option<string>
process.cwd() -> string
```

### std/record

```
record.get<V, K>(r, key: K) -> Option<V>      // absence-aware read
record.has<V, K>(r, key: string) -> bool
record.keys<V, K>(r) -> Array<K>              // Array<string> for an int or number key
record.values<V, K>(r) -> Array<V>
record.set<V, K>(r, key: K, value) -> Record<K, V>   // returns a new record
record.remove<V, K>(r, key: K) -> Record<K, V>       // E0211 when K is a literal union
```

A `Record`'s key is invariant: `Record<string, V>` and `Record<Tier, V>` do not
stand for each other in either direction (E0204, E0211). Go from an open map to
a closed one with `is Record<Tier, V>` or `json.parse<Record<Tier, V>>`.

On a `Record<Tier, V>`, read a member directly: `m[t]` with `t: Tier`,
`m["free"]` and `m.free` are each a `V`, because every member is there (G372).
A `string` key, or one outside `Tier`, is E0224; use `record.get` there.

### std/random

A seeded, reproducible PRNG (mulberry32), not cryptographic (use `std/crypto`
for security-sensitive randomness):

```
type Rng
seeded(seed: number) -> Rng                       // a generator fixed by the seed
rng.next() -> number                              // method: next float in [0, 1)
rng.int(lo: number, hi: number) -> number         // method: whole number in [lo, hi)
rng.bool(probability?: number) -> bool            // method: true with this probability (default 0.5)
rng.pick<T>(items: Array<T>) -> T                 // method: a uniform element
```

### std/store

A shared-state primitive. A `Store<T>` holds a value; create one at module
scope (`const s = create(initial)`) so many functions share it without
threading a `let` through `main`. The binding stays `const`, and `set` and
`update` change the store, so each is a `mut` statement (`mut s.set(...)`,
`mut s.update(...)`, D5; E0240 without it) and `grep "^\s*mut "` finds every
write. `mut s.get()` is E0241, and `s.get().push(x)` on a store of an array is
E0240: write it through the store, `mut s.update(fn(current) { array.push(current, x) })`:

```
type Store<T>
create<T>(initial: T) -> Store<T>               // a store seeded with initial
store.get() -> T                                 // method: read the current value
store.set(next: T) -> void                       // method: replace it
store.update(change: fn(T) -> T) -> void         // method: map it
```

An empty-collection seed can't infer its element type, so pass an explicit type
argument: `const tasks = create<Array<Task>>([])`.

### std/task

Structured-concurrency helpers over promises. Pass task thunks (`fn() -> T`,
usually `async`); `all` is fail-fast, `all_settled` keeps every outcome so a
partial failure never loses the successes:

```
type Settled<T>                                                 // { ok: true, value: T } | { ok: false, error: unknown }
all<T>(tasks: Array<fn() -> T>) -> Array<T>                     // concurrent, joined in order (fail-fast)
race<T>(tasks: Array<fn() -> T>) -> T                           // first task to settle
pool<T>(limit: number, tasks: Array<fn() -> T>) -> Array<T>     // at most `limit` in flight (fail-fast)
all_settled<T>(tasks: Array<fn() -> T>) -> Array<Settled<T>>    // one outcome per task, never rejects
pool_settled<T>(limit: number, tasks: Array<fn() -> T>) -> Array<Settled<T>>  // bounded, never rejects
detach(work: async fn() -> void) -> void                        // start work without waiting; a failure goes to stderr
```

Each join is `async`, so `await` the result. JavaScript can't force-cancel a
running task, so a failure in `all`/`pool` abandons its siblings' work rather
than halting it; the `_settled` forms exist for when you want every outcome
instead. Read a failed outcome's `unknown` with `string.from(e)`.

A call to an async function that nothing awaits is E0238, so `detach` is how a
sync callback (a timer, a socket event) starts work on purpose:
`task.detach(async fn() -> void { await save(x) })`. Pass the work as a
function; `task.detach(save(x))` has already started the call. The callback
itself stays sync: an `async fn` given to a `fn(...) -> void` parameter (a
timer, a socket handler, `forEach`) is E0211, because nothing waits for it.

### std/set

A hash set with value semantics for primitives; maps use the built-in
`Record<K, V>`. Like `std/store`, state lives in a closure; `add` and `remove`
change the set, so each is a `mut` statement (`mut seen.add(x)`). To keep what
`remove` returns, read `seen.has(x)` first:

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

### std/path

Cross-platform filesystem paths over node's `path`; the host separator is
respected, so the same code runs on Unix and Windows:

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

`join` does not contain: `join([root, "../secret.txt"])` is the file beside
`root`. A name from outside the program goes through `within(root, name)`, which
answers the joined path or an `Err` whose `kind` is `Absolute`, `Escapes` (a
`..` climbs out), `LinkOutside` (an existing link resolves outside `root`) or
`Other({ code })`. It checks once, so a link planted after the check is not
caught.

### std/crypto

Hashing, HMAC, and randomness over node's `crypto`. Each algorithm comes in
two forms: the plain name takes a UTF-8 string and returns lowercase hex; the
`_bytes` form takes and returns `Bytes` from `std/bytes`, for a key or wire
protocol that is arbitrary octets rather than text:

```
sha1(input: string) -> string                     // legacy protocols only (RFC 4226/6238 OTP, WS handshake)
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

A key from `bytes.from_base64` or `crypto.random_bytes` should use the
`_bytes` form: routing real key octets through a string replaces any byte
that is not valid UTF-8, so the string form computes a different MAC than the
specification says. Verify anything an attacker supplies against a secret
with `timing_safe_equal`, not `bytes.equals`, which returns as soon as it
finds a mismatch and so leaks timing.

### std/math

Numeric helpers over JavaScript's `Math`:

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

### std/encoding

base64, base64url, and hex text encodings, for when both sides are strings.
When either side is octets, the codecs are on `std/bytes`
(`bytes.to_base64`, `bytes.from_hex`), which also covers base32 and refuses
malformed input instead of skipping it. These six do not: `base64_decode("!!!")`
is `""` with no error, and a decode that is not valid UTF-8 comes back with
U+FFFD substituted:

```
encoding.base64_encode(s: string) -> string
encoding.base64_decode(s: string) -> string
encoding.base64url_encode(s: string) -> string    // URL-safe alphabet, no padding
encoding.base64url_decode(s: string) -> string
encoding.hex_encode(s: string) -> string
encoding.hex_decode(s: string) -> string
```

### std/log

Structured (JSON-line) logging. Each call emits one JSON object with `level`,
`msg`, and a timestamp to stdout (info/debug) or stderr (warn/error):

```
type Level                                        // "debug" | "info" | "warn" | "error"
log.debug(message: string) -> void
log.info(message: string) -> void
log.warn(message: string) -> void
log.error(message: string) -> void
log.with_fields(level: Level, message: string, fields: Record<string, unknown>) -> void
```

### std/collections

Ordered collections beyond `Array`/`Record`. A `Deque<T>` is a double-ended
queue; ends that may be empty return `Option<T>`. The pushes and pops change it,
so each is a `mut` statement (`mut q.pop_front()`); read the value a pop
returns with `q.peek_front()` or `q.peek_back()` first:

```
type Deque<T>
deque<T>(initial?: Array<T>) -> Deque<T>
dq.push_back(value: T) -> void                    // method
dq.push_front(value: T) -> void                   // method
dq.pop_back() -> Option<T>                        // method
dq.pop_front() -> Option<T>                        // method
dq.peek_front() -> Option<T>                       // method
dq.peek_back() -> Option<T>                        // method
dq.len() -> int                                   // method
dq.values() -> Array<T>                           // method
```

### std/timers

Run something later, or repeatedly, and stop it again. Scheduling is a
global in JavaScript, and Glyph resolves imported module names rather than
ambient globals, so this module is the only way to reach it. A pending timer
keeps the process alive, which is what makes a scheduled program a program
rather than a script that exits:

```
type Timer                                                 // opaque; give it to cancel

timers.after(delay_ms: number, handler: fn()) -> Timer     // once
timers.every(interval_ms: number, handler: fn()) -> Timer  // until cancelled
timers.cancel(timer: Timer) -> void                        // safe to repeat
timers.unref(timer: Timer) -> Timer                        // stop holding the process open
timers.sleep(delay_ms: number) -> Promise<void>            // for `await`
```

`unref` opts a background tick out of holding the process open, and
`cancel` on a timer that already fired (or was already cancelled) does
nothing, so teardown paths are safe to run more than once.

### std/dom, std/storage and std/console (browser code)

`document`, `window`, `localStorage` and `console` are globals in JavaScript,
and Glyph does not resolve ambient globals, so these three modules are how
browser code reaches the page. Each is small on purpose: React owns the DOM it
renders, so there are no element setters or event listeners here.

```
type Element                                     // opaque: hand it to a library
type HtmlElement<Tag>                            // HtmlElement<"input"> is HTMLInputElement
dom.title() -> string
dom.set_title(text: string) -> void
dom.element_by_id(id: string) -> Option<Element>
dom.location() -> url.Url

type StorageError = { kind: "quota" | "unavailable", message: string }
storage.get(key: string) -> Option<string>
storage.set(key: string, value: string) -> Result<void, StorageError>
storage.remove(key: string) -> void

console.log(text: string) -> void
console.warn(text: string) -> void
console.error(text: string) -> void
```

Importing `std/dom` is safe anywhere, but its calls throw where there is no
document (under `glyph run`, an `@example` or server rendering). Storage never
throws: with no store a read is `None` and a write is an `Err`. A React app
mounts by matching on `dom.element_by_id("root")`; the whole page, from the
`index.html` to the Vite build, is under
[Running Glyph in a browser page](#running-glyph-in-a-browser-page).

An effect is written `fn() -> void { ... }`. Without the annotation a lambda
returns its last expression, and React calls whatever an effect returns as its
cleanup, so `useEffect(fn() { storage.set(k, v) }, deps)` hands React a
`Result`. With `@types/react` 18 or 19 installed that is E0261 at `storage.set(k, v)`
(D83), in the editor as well as under `tsc`.

### std/websocket

A WebSocket client and server. Each event is its own function taking exactly
what that event carries, rather than the host's
`addEventListener(name, handler)` with an event object whose useful field
depends on the name, so no handler parameter needs narrowing and no
event-name string can be misspelled:

```
type Socket                                         // one connection, either end
type Server                                         // a listening server

websocket.connect(url: string) -> Socket            // ws:// or wss://; returns before it opens
websocket.connect_with(url: string, protocols: Array<string>) -> Socket
websocket.protocol(socket: Socket) -> string        // the subprotocol the server accepted, or ""

websocket.listen(host: string, port: int, on_connection: fn(Socket) -> void, options?)
    -> Result<Server, ServerError>                  // async; resolves when BOUND; ServerError is std/net's
                                                    // options: { max_message_bytes?: number, handshake_timeout_ms?: int, idle_timeout_ms?: int }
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

A server connection is the same `Socket` as a client one, so `on_message`,
`on_binary`, `send`, `send_bytes`, `close` and `is_open` work on either end,
and `listen` has `net.listen`'s contract, including the explicit host and the
structured `ServerError`. Text and binary frames are delivered to separate
handlers, and a frame reaches exactly one: before 0.1.80 a binary frame was
decoded as UTF-8 and delivered to `on_message`, which silently corrupts
anything that is not a JSON protocol. The server implements RFC 6455
(handshake, masked client frames, fragmented messages reassembled before
delivery, ping answered with pong); compression and a TLS (`wss://`)
listener are not implemented, so terminate TLS in front. `close` sends 1000
unless given a code, which must be 1000 or from 3000 to 4999, with a reason of
at most 123 bytes; anything else throws a `RangeError` before a frame is sent.
A connection that has not finished its handshake 10 000 ms after it was
accepted (`handshake_timeout_ms`) is answered `408 Request Timeout` and closed,
with no `on_close`, since no `Socket` was handed out. `idle_timeout_ms`, off
unless set, closes a connection that has received nothing for that long with
1000 and the reason `idle for <n> ms`, which its `on_close` reports.

### std/time

`import std/time` buys the `time` namespace (`time.now()`, `time.sleep(d)`, and
`time.Duration` as both a type and a factory). `import std/time { Duration }`
buys the bare name `Duration`, also as both. They are independent, so code that
writes `time.sleep(d)` and types values as `Duration` needs both lines:

```
import std/time
import std/time { Duration }
```

```
type Duration                                 // Duration.ms(n), or time.Duration.ms(n)
time.now() -> int                             // epoch milliseconds
time.sleep(duration) -> void                  // async; await it
time.debounce<F>(wait, f: F) -> F with return void  // the result takes f's arguments and returns nothing; f runs at most once per wait, with the latest arguments
time.format_iso(epoch_ms) -> string           // ISO-8601 UTC string; RangeError outside ±8.64e15 ms
time.parse_iso(iso) -> Option<int>             // epoch ms; strict ISO-8601 only (see below)
time.add_days(epoch_ms, days) -> number
time.add_hours(epoch_ms, hours) -> number
time.year(epoch_ms) / month(epoch_ms) / day(epoch_ms) -> number   // UTC; month is 1-12
```

`parse_iso` takes a bare `YYYY-MM-DD` (UTC midnight) or a datetime with an
explicit `Z`/`+HH:MM`/`-HH:MM` offset, and returns `None` for anything else. An
offset-less datetime (`"2026-01-03T10:00"`) is rejected: ECMAScript reads it in
local time, which would move the day the UTC accessors report. `"2026-1-3"`,
`"January 5 2026"`, and an impossible day like `"2026-02-31"` are `None` too.

### std/stream and std/test (property testing)

```
type Stream<T>
stream.ints() -> Stream<number>               // 0, -1, 1, -2, 2, ...
stream.bools() -> Stream<bool>
stream.from<T>(values) -> Stream<T>
test.property<T>(predicate, gen, count?) -> Result<void, string>
```

Property tests are deterministic (sampled by index, no RNG). Run them with
`@example` (see Testing below).

### std/fetch (HTTP client, any host)

```
type Response = { status: number, headers: Record<string, string>, body: unknown, raw: string, url: string }
type HttpError = { status: number, message: string, kind: "timeout" | "network" | "status" | "argument" | "body_limit" }
type Fetch = { url: string, method: string, body: Option<unknown>, timeout_ms: number, redirect: "follow" | "manual" | "error", max_body_bytes?: int }
                                                      // timeout_ms defaults to 30000; 0 means no timeout
                                                      // max_body_bytes defaults to 8 MiB (8388608)

fetch.get(url) -> Result<Response, HttpError>         // async, await it; 30 000 ms deadline
fetch.post(url, body) -> Result<Response, HttpError>  // async; put/patch/del/head likewise
fetch.head(url) -> Result<Response, HttpError>        // status and headers, no body
fetch.fetch_of(url, method) -> Fetch                  // the verbs' defaults: timeout_ms 30000, redirect "follow", no body
fetch.send(f: Fetch) -> Result<Response, HttpError>   // your own deadline and redirect policy; timeout_ms 0 opts out
fetch.to_text(resp) -> Result<string, string>         // the body as the exact text received
```

`std/fetch` imports nothing from node, so it runs in a page, a worker and node
alike. Write it in new code and in every module a browser loads; the global
`fetch` is E0103. Read a typed body with the type's descriptor:
`match await fetch.get(url) { Ok(r) => Ticket.parse(r.body), ... }`.

Every verb gives up after 30 000 ms with `kind: "timeout"`; a peer that accepts
and never answers is an `Err`, not a hang. To change the bound, build the
request with `fetch.fetch_of(url, "GET")`, set `timeout_ms` on it (0 means no
timeout, written at the call site so it is greppable), and `await
fetch.send(req)`. A deadline above 2147483647 ms is refused with an `Err` of
`kind: "argument"` naming the limit. A response body longer than
`max_body_bytes` (8 MiB when left out, a whole number of at least 1) stops the
read and is an `Err` of `kind: "body_limit"` carrying the response's status;
raise it on the request for a larger download. `match e.kind` is exhaustive over
all five kinds. A client call reports the response headers it received, with the names
lowercased. In a browser a CORS refusal or an offline host is
`kind: "network"`, and a `manual` redirect is an `Err` of `kind: "status"`,
because a page cannot see the redirect's status or `location`.

### std/http (server, node only; keeps the client names)

```
type Request  = { url: string, method: string, headers: Record<string, string>, body: unknown, raw: string }
type Handler  = fn(Request) -> Result<Response, string>   // may be async
                                                     // Response, HttpError, HttpErrorKind, RedirectPolicy and
                                                     // Fetch are std/fetch's types under a second name

http.get/post/put/patch/del/head/send/fetch_of/to_text // std/fetch's functions, same signatures
http.listen(host, port, handler) -> Result<Server, ServerError>   // async; resolves when BOUND
                                                     // Server is std/net's: stop with net.stop
http.json(status, body) -> Response                   // application/json response
http.text(status, body) -> Response                   // text/plain response
http.html(status, body: Html) -> Response             // text/html response; body built with std/html
http.redirect(status, location) -> Response           // 30x with a `location` header
http.with_header(resp, name, value) -> Response       // a copy carrying one more header
http.query(req) -> Record<string, string>             // parse the URL query string
http.path(req) -> string                              // URL path without the query
http.form(req) -> Record<string, string>              // parse an x-www-form-urlencoded body
http.raw(req) -> string                               // unparsed request body, for HMAC signature verification
```

`std/http` loads `node:http`, so a page that imports it does not bundle. An
`http.Response` is a `fetch.Response`, so a value passes between the two
modules with no conversion.

`req.body` is the parsed body; `http.raw(req)` is the unparsed text it came from,
what an HMAC signature must be verified over (re-serializing the parsed body
changes whitespace and key order, so a recomputed signature would not match). It
is decoded as UTF-8, so a body in another encoding does not match either.
`http.form(req)` parses that raw body as `x-www-form-urlencoded` (`+` is a space,
percent escapes decode, a repeated key keeps the last value) without touching
`req.body`.

`Response.headers` is required and every constructor fills it in. The content
type is inferred from the body only when the headers do not already name one.
Every character Node refuses to write in a header is stripped from the value
first, so a `location` built from user input can neither split the response
(CR/LF) nor crash the server (anything above U+00FF).

A `Handler` returns `Ok(response)` for any status (a 404 is a normal `Ok`) or
`Err(message)` (sent as a 500 with `message` in the body). A handler that throws
sends `internal server error` instead, and the exception goes to stderr.
`handler` may also be an `async fn` of the same shape.
`await http.listen(host, port, handler)` binds
the port and returns a `Server`; the process stays alive on its own while a
listener is pending (see the execution model below), so `main` returns normally.

### std/sqlite (persisted SQL over node:sqlite)

```
type Row = Record<string, unknown>            // a queried row: the untrusted boundary
type Db                                        // an open database handle
type Sql                                       // a query's text: a constant (D52); string in TS

open(path) -> Db                               // ":memory:" or a file path (persists)
from_trusted(t: taint.Trusted<string>) -> Sql  // text built at run time; greppable
db.exec(sql) -> void                           // DDL / statements with no params or result
db.run(sql, params) -> int                     // INSERT/UPDATE/DELETE; returns rows affected
db.last_insert_id() -> int                     // last AUTOINCREMENT rowid on this connection
db.query(sql, params) -> Array<Row>            // rows come back as Record<string, unknown>
db.query_one(sql, params) -> Option<Row>       // first row, or None
db.close() -> void
```

A query returns rows as `Record<string, unknown>`, so a row is a validated
boundary like a request body: reach for `RowType.parse(row)` before trusting it,
never a cast. SQLite has no boolean type (a flag column is an integer `0`/`1`),
so model the storage shape and the domain shape as separate types and map
between them. A full example is `examples/apps/tasks/main.glyph`.

Every `sql` is a `sqlite.Sql`: its text must be a constant (a literal, a module
`const`, a `let` no `mut` reassigns, `${}` or `+` of those). A value goes in
the `params` array: `db.query("SELECT * FROM users WHERE name = ?", [name])`.
`"...'${name}'"`, `"..." + name` and a `let` built from `name` are E0239, whose
help writes the placeholder rewrite; `exec` takes no values, so use
`db.run(sql, [values])`. A function taking a query declares `sql: sqlite.Sql`.
A column picked from a list is a `match` whose arms are constant strings,
which is constant (`?` cannot stand for a name). Text no `match` can list (an
`IN (?, ?)` list sized at run time) goes through
`sqlite.from_trusted(taint.trust_unchecked(text))`.

### std/decimal (exact money math, no floats)

```
type Decimal
decimal(text) -> Result<Decimal, string>   // parse "10.50"; Err on malformed, never NaN
from_int(units, scale) -> Decimal            // from_int(1050, 2) is 10.50
zero: Decimal
d.add(o) / d.sub(o) / d.mul(o) -> Decimal    // methods; exact
d.div(o, scale) -> Decimal                   // method; rounds half away from zero to `scale` digits
d.round(scale) / d.neg() / d.abs() -> Decimal
d.cmp(o) -> int    d.eq(o) -> bool    d.is_zero() -> bool    d.is_negative() -> bool
d.to_string() -> string    d.to_number() -> number   // to_number is lossy, display only
```

Use this for money, never `number`: JS `number` is a float (`0.1 + 0.2 != 0.3`)
and loses precision past 2^53. Glyph has no operator overloading, so operations
are methods (`price.add(tax)`). A `Decimal` never changes: each method returns a
new one, so keep it with `mut price = price.add(tax)`; `mut price.add(tax)` is
E0241. Construction validates and returns a `Result`.

For exact large *whole* numbers (account ids, counters, 64-bit values) use the
`bigint` prelude type, not `number`: write literals as `123n`, and a record field
typed `bigint` validates `typeof === "bigint"` at the boundary (a JSON number is
rejected, not silently truncated). `number` loses precision past 2^53; `bigint`
does not. Glyph's checker keeps `bigint` and `number` apart, as `tsc` does:
neither goes where the other is declared, and an operator that mixes them is
E0258. Convert with `std/bigint`, never `BigInt()`/`Number()` (both are E0103):

```
bigint.from_number(n: number) -> Result<bigint, string>  // Err for a fraction, NaN, Infinity, -Infinity
bigint.to_number(b: bigint) -> Result<number, string>    // Err when |b| > Number.MAX_SAFE_INTEGER
```

`BigInt(1.5)` throws and `Number(b)` past 2^53 rounds silently, so both
directions are a `Result` to `match` (or `?`).

A `where` refinement types an *invariant* that a boundary must validate:
`type Amount = int where value >= 0`, `type Rating = int where value >= 1 && value <= 5`,
`type NonEmpty = string where value.length > 0`. The predicate (over a bound
`value`) is woven into the type's descriptor, so `Amount.parse(x)` rejects a
negative value, not just a non-number. The predicate runs wherever the type is
used: a record field typed `Amount`, an `Array<Amount>` element, an
`Option<Amount>` payload, a union variant's payload, and `json.parse<Amount>`.
So does the descriptor of a type imported from another Glyph module, so a field
typed by an imported record is checked against that record and not just for
presence. v1 refines primitive base types only
(`int`/`number`/`string`/`bool`/`bigint`); a `where` on a record, a tagged
union or a string-literal union is a compile error (E0300), not a silent drop.
For a subset of a literal union, write the members as their own union
(`type T2 = "a" | "b"`), which stands wherever the full union is declared.

### std/taint (untrusted-input discipline as types)

```
type Tainted<T>    type Trusted<T>
taint(value) -> Tainted<T>                                  // wrap untrusted input
sanitize(t: Tainted<T>, clean: fn(T) -> T) -> Trusted<T>    // escape/validate, then trust
trust_unchecked(value) -> Trusted<T>                        // escape hatch (literals); greppable
expose(t: Trusted<T>) -> T                                  // unwrap at the sink
reveal_tainted(t: Tainted<T>) -> T                          // read raw, only to inspect/sanitize
```

Type a sink's parameter `Trusted<string>` (a SQL runner, a shell command, an HTML
renderer) and a `Tainted<string>` cannot reach it without going through
`sanitize` first: `tsc` rejects the call. This is discipline enforced by types
(you opt in per sink), not automatic flow analysis. SQL injection becomes a
compile error.

### std/html

```
html.text(s: string) -> Html                 // s as text: & < > " ' as entities
html.markup(s: Markup) -> Html               // markup the program writes; s is a constant
html.raw(markup: Trusted<string>) -> Html    // markup as written, by an explicit trust
html.join(parts: Array<Html>) -> Html        // the pieces in order
html.escape(text: string) -> string          // the same entities, into a string
```

`http.html` serves an `Html`; a `string` there is E0211. `html.markup` takes
only a constant (D52): markup built from a run-time value is E0239. An `Html`
has no text form, so it cannot go into `${}` (E0237). JSX escapes text and attributes
itself; `dangerouslySetInnerHTML` bypasses that and is not checked.

### Untrusted text: patterns, replacements and pages

Text from a user, a file or a request is data. Four places read text as
something else, and each has a spelling that keeps it data:

```glyph
module page

import std/html
import std/http
import std/regex

pub fn mentions(line: string, word: string) -> bool {
  return regex.matches(regex.escape(word), line)
}

pub fn fill(template: string, amount: string) -> string {
  return regex.replace_all("PRICE", template, amount)
}

pub fn greeting(name: string) -> http.Response {
  return http.html(200, html.join([
    html.markup("<p>Hello, "),
    html.text(name),
    html.markup("</p>"),
  ]))
}
```

- A `std/regex` pattern is fixed when the program is written. `regex.matches(word,
  line)` with a run-time `word` is E0239; `regex.escape(word)` is a pattern that
  matches exactly `word`. A constant pattern that does not compile is E0276.
  A pattern the program decides at run time goes through
  `regex.from_trusted(taint.trust_unchecked(p))`, a `Result`, and the `*_with`
  functions.
- `regex.replace_all` inserts its replacement as written.
  `regex.replace_all_template` expands `$&`, `$1` and `$$`, and its template is
  a constant (E0239 otherwise).
- `http.html` serves an `html.Html`. `html.text` escapes `& < > " '`, which is
  safe inside an element and a quoted attribute; `html.markup` takes markup
  the program writes as a constant, and `html.raw` takes markup decided at
  run time only through a `taint.Trusted<string>`.
- A file name from outside the program goes through `path.within(root, name)`,
  which refuses an absolute name, a `..` that leaves `root` and a link that
  resolves outside it. `path.join` does not contain. Write the file with
  `{ create: "exclusive", follow_links: false }`, which refuses a link planted
  at the path after the check.

`std/taint` makes the rule a type when a sink should only take checked text:
give the sink a `Trusted<string>` parameter and reach it through `sanitize`.

## Importing external code (npm packages and Node builtins)

A Glyph import path is emitted **verbatim** as the TypeScript module specifier:

```glyph needs-npm
module main

import zod { z }                 // emits: import { z } from "zod";
import http { createServer }     // emits: import { createServer } from "http";

pub fn main() -> void {
  let name = z.string().min(1)
  let server = createServer()
  server.listen(8080)
  print(name.parse("glyph"))
}
```

So you import an npm package by its package name, and a **Node builtin by its
bare name** (`http`, `fs`, `path`) — **not** `node:http` (the `:` is not a legal
path character in a Glyph import; Node resolves the bare name to the builtin
anyway).

An installed package that ships its own types (`zod`, `date-fns`) or has an
`@types/...` package installed (`@types/react`) needs nothing else: `glyph
build` points `tsc` at the project's `node_modules`, and the package's own
declarations check your calls. The common Node builtins are typed out of the
box. Only a package that ships no types and has no `@types/...` needs a
declaration you write, as an ambient `declare module` file under
`<src>/.types/`. Anything matching `<src>/.types/**/*.d.ts` is auto-discovered
and type-checked with your build. (Full guide with a worked example:
`docs/guide/external-imports.md`.)

To write **whole hand-written TypeScript** a Glyph module calls (an idiom Glyph
can't spell, a node-stream loop, a `new Promise`), put the `.ts` under
`<src>/extern/` and import it as `import extern/<name>`. The build stages
`<src>/extern/**` into the output and emits a relative specifier, so the file is
type-checked (its exported types enforce your Glyph calls) and resolved at
runtime, and a rebuild never prunes it. This is the only way a Glyph module
imports a local `.ts`: relative imports are illegal (D15), so `extern/*` is the
reserved, greppable path. (`extern_ts("...")` is the smaller escape hatch, for a
single inline type or expression rather than a module.) `glyph run`'s build
cache hashes every `.ts` and `.tsx` under `<src>/extern/` by path and by
contents, so editing, renaming, adding, or deleting a shim rebuilds and
re-type-checks; symlinked shims are followed.

A class-based client is instantiated with `new`, which Glyph has for exactly
this interop and nothing else: `import kafkajs { Kafka }` then
`let k = new Kafka({ clientId: "app", brokers: [b], })`. `new <callee>(<args>)`
emits a verbatim TypeScript `new` and is type-checked by `tsc` against the real
constructor (a wrong argument is a real error; an undefined callee is E0103).
Glyph has no `class` declarations of its own; `new` only constructs a type that
comes from an npm package, a `.types` ambient declaration, or `extern_ts`. A
factory-style client (`createClient()`, `createConnection()`) needs no `new` at
all: call it directly.

Worked example, for a package with no types of its own:

```
src/
  main.glyph
  .types/
    leftpad.d.ts
```

```ts
// src/.types/leftpad.d.ts
declare module "leftpad" {
  export function leftpad(s: string, width: number): string;
}
```

```glyph needs-npm
module main

import leftpad { leftpad }       // typed from .types/leftpad.d.ts

pub fn main() -> void {
  print(leftpad("7", 3))
}
```

## The `glyph` key in package.json

A `package.json` with a top-level `"glyph"` key marks a project root. Import
paths resolve from its source directory, and the nearest marker above a file
wins. The key holds:

| key | what it does |
|---|---|
| `src` | The source directory, relative to package.json. Without it, `src/` when it exists, else the package directory |
| `banned_imports` | Import paths this project's code may not use, each with the import to write instead |
| `imports`, `audit` | `glyph publish`'s review-currency policy for third-party imports |

Anything else in the key is E0116, at the key, naming its JSON path. A typo
such as `banned_import` would otherwise switch the policy off without a word.

```json
"glyph": {
  "src": "src",
  "banned_imports": {
    "axios":  { "use": "http/client", "reason": "requests go through the retry and auth wrapper" },
    "std/fs": { "use": "storage", "allow_in": ["storage", "migrations/"] }
  }
}
```

A ban's key is an import path as written after `import`: an npm package
(scoped included), a `std/` module, or a project module. It bans that path and
every path under it, so `axios` bans `axios/lib/core` and not `axios-retry`.
A Node builtin is keyed by its bare name (`fs`), as Glyph imports it.
`use` is required and names the replacement, which may always import the banned
path. `reason` is one line, quoted in the error. `allow_in` lists other modules
that may import it; an entry ending in `/` covers a directory.

An import of a banned path is E0115, and its help names the replacement:

```
[E0115] Error: import: `axios` is banned in this project: requests go through the retry and auth wrapper
  Help: import `http/client` instead; `glyph query exports --module http/client` lists what it offers.
```

Write the import the help names. Do not route around the ban: the same
specifier quoted inside an `extern_ts` body (`extern_ts("require('axios')")`)
is E0115 too. When the package is also not installed, E0115 is the only error
reported. A ban is not inherited by a nested project with its own marker, and
a package.json that does not parse is not a marker, so its bans do not apply.

## The execution model

`glyph run` (and a built `main`) does, in effect:

```ts
const code = await main(process.argv.slice(2));
process.exitCode = typeof code === "number" ? code : 0;
```

It **awaits `main` and assigns the exit code**; it does not force the process to
stop. The process leaves when nothing is left to wait for, which is Node's own
rule. A CLI that computes and prints has nothing pending and exits the moment
`main` returns, with that code.

A **long-running process** (a server, a watcher, a bot) therefore does not need
`main` to stay suspended. Start the work and return: a listening socket, a
`timers.every` interval, or a pending promise all keep the process alive on
their own. That is why `http.listen` and `net.listen` resolve as soon as the
port is bound rather than staying pending: there is nothing for `main` to wait
on, and a server that runs forever is one nobody stopped.

Two consequences worth knowing:

- `main`'s `return 0` runs long before the first request arrives. It is the code
  the process will eventually leave with, not a statement about when it leaves.
- Anything that fails **after** `main` has returned has to report itself, because
  `main`'s return value is already spent. `process.set_exit_code(1)` records a
  failure without tearing down work still in flight; `process.exit(1)` stops
  immediately. A listener that cannot bind its port is the usual case.

## Running Glyph in a browser page

`glyph init` scaffolds a node program. A page is laid out differently, so start
it from an empty directory. This is the shape of `examples/apps/todo` in the
repository, which CI bundles with Vite and renders in headless Chromium.

```
package.json
index.html     the page; its module script calls main()
app.glyph      module app: the components
main.glyph     module main: mounts App on #root
```

`package.json` carries the `"glyph"` key, which marks the project root. The
`.glyph` files sit next to `index.html` rather than under `src/`, and the build
below is pointed at `.`:

```json
{
  "name": "hello-page",
  "private": true,
  "type": "module",
  "glyph": {},
  "scripts": {
    "bundle": "glyph build . --out gen && vite build"
  }
}
```

Then install React, its types, Vite and the compiler. The compiler is pinned
exactly, like every Glyph project's:

```sh
npm install react@18 react-dom@18
npm install -D typescript vite@5 @types/react@18 @types/react-dom@18
npm install -D --save-exact @glyphlang/glyph
```

`app.glyph` holds the components. Event attributes are snake case (`on_change`,
`on_click`, emitted as React's `onChange` and `onClick`), and a CSS class is
`class`. A handler is a lambda that takes React's event, and an input's text is
`e.currentTarget.value`, read off the element the handler is attached to. `tsc`
checks `e` against React's own event types:

```glyph needs-react
module app

import react { useState }

pub component App() {
  let [name, set_name] = useState("")
  let [count, set_count] = useState(0)
  return <main>
    <input value={name} on_change={fn(e) { set_name(e.currentTarget.value) }} />
    <p>Hello, {name}</p>
    <button on_click={fn() { set_count(count + 1) }}>clicked {count}</button>
  </main>
}
```

With `@types/react` 18 or 19 installed, Glyph's own checker types React's hooks
(D82): `useState`, `useReducer`, `useMemo`, `useCallback`, `useRef`,
`useEffect`, `useLayoutEffect`, `useContext`, `useId`, `useTransition`,
`useDeferredValue`, `useSyncExternalStore` and `useImperativeHandle`. In the
app above `name` is a `string` and
`set_name` a `Dispatch<SetStateAction<string>>`, so `set_name(5)` is E0211 and
`let n: number = name` is E0204 under `--no-tsc` and in the editor, not only
under `tsc`. A setter takes the state's type or an updater,
`set_count(fn(c: number) -> number { return c + 1 })`, and passes where
`fn(number) -> void` is declared. `useRef(0)` is a `MutableRefObject<number>`
under 18 and a `RefObject<number>` under 19, whose `current` is written with
`mut r.current = 1`. `Dispatch`, `SetStateAction` and `MutableRefObject` (and
under 19 `RefObject`) can be imported from `react` for an annotation. Under 19
`useRef()` needs its argument, as 19's types require. The other hooks
(`useDebugValue`, `useInsertionEffect`, 19's `useActionState`, `useOptimistic`
and `useEffectEvent`), `useState()` with no argument, and every hook under
another `@types/react` major are typed by `tsc` alone, and hover on the hook
says so.

A context is typed too (D100). `const Theme = createContext("light")` is a
`Context<string>`, so `let n: number = useContext(Theme)` is E0204, and
`<Theme.Provider value={5}>` is E0211 at the value. `createContext` needs its
default; a context with none is `createContext<Nullable<User>>(nullable.none())`.
A custom hook is an ordinary `fn` that calls hooks: D84's order rule (E0262)
follows it to every call site, and no name or annotation marks it. Glyph has no
tuple type, so a custom hook returns state and setter in a record.

React calls what an effect returns as its cleanup, so the effect given to
`useEffect`, `useLayoutEffect` or `useInsertionEffect` returns nothing or a
`fn() -> void` (D83). A lambda with no written return type returns its last
expression, so `useEffect(fn() { storage.set("k", v) }, [v])` hands React a
`Result`, and Glyph refuses it with E0261 at that expression. Write the effect
`fn() -> void { ... }`, or return a cleanup:

```glyph needs-react
module clock

import react { useEffect, useState }
import std/io

pub component Clock() {
  let [ticks, set_ticks] = useState(0)
  useEffect(fn() -> void { io.println("mounted") }, [])
  useEffect(fn() {
    io.println("tick ${ticks}")
    return fn() -> void { io.println("cleared") }
  }, [ticks])
  return <button on_click={fn() { set_ticks(ticks + 1) }}>{ticks}</button>
}
```

A cleanup is checked the same way: it takes nothing and returns nothing.

React tells one hook's state from another's by the order the hooks are
called in, so a component calls the same hooks in the same order on every
render (D84). A hook call inside a `match` arm, a `for`, a `loop`, a lambda,
a `defer` or the children of `<if>`, `<else>`, `<case>` and `<for>`, or after
a statement that can return early (a `return` under a `match` arm, or a
`?`), is E0262. `tsc` does not check this, so the rule is Glyph's own. A
Glyph function whose body calls a hook is a hook too, whatever it is
called, and is held to the same rule where it is called and in its own body:

```glyph needs-react
module counter

import react { useState }

fn counter(start: number) -> number {
  let [n, _set_n] = useState(start)
  return n
}

pub component Badge(props: { on: bool, }) {
  let n = counter(0)
  let shown = match props.on {
    true => n,
    false => 0,
  }
  return <span>{shown}</span>
}
```

Calling `counter(0)` inside the `match` arm instead would be E0262. For a
list, move the item into a component of its own and call the hook there.
An element ref names the element's tag and starts empty (D85):
`let input = useRef<Nullable<dom.HtmlElement<"input">>>(nullable.none())`,
then `<input ref={input}>`. It emits as
`useRef<HTMLElementTagNameMap["input"] | null>(null)`. Read the element with
`match nullable.to_option(input.current) { Some(el) => .., None => .. }`.
Glyph does not type an element's members (`el.value` is checked by `tsc`).
The `ref` attribute is checked by the interface the tag renders (G601):
`<section ref={input}>` is E0211, since React writes an `HTMLElement` into a
ref read as an `HTMLInputElement`, while `<h1 ref={h2Ref}>` is accepted, both
being `HTMLHeadingElement`. A callback ref, `ref={fn(el) { .. }}`, takes its
parameter's type from the element. A ref attached to tags of two interfaces
names both: `dom.HtmlElement<"span" | "section">`.

`main.glyph` finds the mount point through `std/dom` and hands it to
react-dom's `createRoot`. It imports `App` from the sibling module by its bare
name:

```glyph needs-react
module main

import react-dom/client { createRoot }
import std/dom
import std/console
import std/option { Some, None }
import app { App }

pub fn main() -> void {
  match dom.element_by_id("root") {
    Some(root) => createRoot(root).render(<App />),
    None => console.error("the page has no #root element"),
  }
}
```

Glyph has no top-level statements, so a module declares things and does not
start anything. The page calls `main` itself, from a module script that imports
the TypeScript `glyph build` wrote:

```html
<!doctype html>
<html>
  <head>
    <meta charset="utf-8" />
    <title>hello</title>
  </head>
  <body>
    <div id="root"></div>
    <script type="module">
      import { main } from "./gen/main.ts";
      main();
    </script>
  </body>
</html>
```

Build it in two steps. `glyph build` type-checks the Glyph, runs `tsc --strict`
against React's declarations, and writes TypeScript to `gen`. Vite reads
`index.html` from this directory, follows its import into `gen`, compiles that
TypeScript and bundles it with React into `dist`:

```sh
npx glyph build . --out gen
npx vite build
npx vite preview     # serve the bundle locally
```

While you work, run the compiler in watch mode beside Vite's dev server:

```sh
npx glyph build . --out gen --watch
npx vite             # in a second terminal
```

Vite only sees the compiler's output. A build writes a file only when its
bytes changed, so saving one `.glyph` file rewrites that module's `.ts` and
`.ts.map` and nothing else. Vite reloads the page once, for that module, and
sees no change to the runtime files or to `gen/tsconfig.json`. Component state
does not survive the reload.

Keep the output out of `dist/`. Vite's dev server does not watch its own build
directory, so output written under `dist/` never reaches the page. Both `gen/`
and `dist/` are generated; put them in `.gitignore`.

The two `main` signatures belong to two hosts. `glyph run` runs under node and
calls `main(argv: Array<string>) -> number`, using the number as the exit code;
that is the scaffold's `main`. A page has no arguments and no exit code, and
`glyph run` never sees it: the module script calls whatever the entry module
exports, with whatever arguments the script passes. Here that is
`pub fn main() -> void`. It has to be `pub`, because a declaration without it
is not exported and the script's import would find nothing.

Only some of the standard library can go into a page. `std/dom` needs one;
`std/fs`, `std/net`, `std/process` and the other node modules import `node:`
builtins when they load, so a page that imports one breaks as it loads. The
host table at the top of `docs/reference/stdlib.md` lists which is which. A page
that talks to a server imports `std/fetch`, not `std/http`: `std/http` loads
`node:http` for its server half, and Vite refuses to bundle it.

## Testing

Tests live next to the code and run on build:

```glyph
module examples

@example double(21) == 42
pub fn double(n: number) -> number {
  n * 2
}
```

```glyph
module properties

import std/stream
import std/test
import std/result { Ok }

@example test.property(fn(n: number) -> bool { n + 0 == n }, stream.ints()) == Ok(void)
pub fn identity_holds() -> bool { true }
```

They run on every `glyph build` (needs `tsx` on PATH; `--no-test` skips them).
An `@example expr == expr` passes when both sides are structurally equal; a bare
`@example expr` asserts the expression is `true`. A `@doc """..."""` block whose
Markdown holds a `glyph @run` fence executes that fence too. A failing one fails
the build, under `--json` too. An `@example` or a `@run` fence may `await` an
async function: `@example (await twice(2)) == 4`. Without the `await` the value
is pending and the example is E0238. **Limitation:** an `@example` that compares against a prelude
constructor (e.g. `Ok`) must import it (`import std/result { Ok }`).

## Gotchas (read these once, save an hour)

- **`bool`, not `boolean`.** The boolean type is spelled `bool`.
- **`void` is a value and a type.** `-> void` is a valid return type, and `void`
  is a usable value (`Ok(void)`).
- **The tail expression is the return value.** A non-`void` function or block
  returns its last expression; an explicit `return` is optional (both `{ n * 2 }`
  and `{ return n * 2 }` work). `return` is **not** mandatory.
- **Object-literal shorthand is rejected.** Write `{ email: email }`, never
  `{ email }`.
- **Every `match` arm needs a trailing comma**, including the last.
- **Object keys may be quoted strings.** Use `{"Content-Type": x}` for keys that
  are not identifiers; an identifier key stays bareword (`{ plain: x }`).
  Object-literal *shorthand* is still rejected — always write the value. An
  interpolated key (`{"${e}": x}`) is not allowed (no computed keys).
- **`mut` is narrow, but it is not a restriction on parameters.** It marks the
  four assignment and mutating-call forms above; there is no `mut` *declaration*
  modifier, so you cannot write `fn f(mut x: T)` or a `mut` field in a record.
  A parameter's fields are mutable in place: inside `fn drain(s: Stats)`,
  `mut s.energy = s.energy - 30` is legal and the caller sees it. You do not
  have to rebuild and return a whole record to change one field of it.
- **Write a `//` comment on its own line, above what it documents.** `glyph fmt`
  keeps a comment above the same item, including inside a record, a union variant
  list, an array or object literal, an argument list, and a `match` (a construct
  holding an interior comment stays one-element-per-line so the comment has an
  item to sit above), between the operands of an operator, and between the
  steps of a method chain (one step per line, dot leading). A comment always
  lands on its own line, so one written at the end of a code line moves to the
  line above the next item.
- **When `glyph fmt` refuses a file, move the comment where it says.** A
  comment inside an index, a unary or `await` operand, a type annotation, a
  pattern, a JSX tag, or after a call in the middle of a chain has no place in
  the canonical layout. `glyph fmt` does not move it for you: it leaves the
  file as it was, prints `file:line:col: comment ... has no canonical place;
  move it above ...`, and exits 1. `glyph check` reports the same thing as
  warning E0500. Move the comment where the message says and run it again.
- **No `node:` import prefix.** Import Node builtins by bare name (`import http`).
- **One statement per line in a block.** There is no `;`. A statement that
  begins on the line where the previous one ended is E0013: `let a = 1 let b =
  2`, `let s = "a" "b"` (join with `+`), `return x as User` (there is no cast;
  use `User.parse(x)`). A one-line body such as `fn f() -> int { return 1 }` or
  `for x in xs { f(x) }` holds one statement and is fine.
- **A line that begins with `(` or `[` starts a new expression (D104).** A
  call's `(` and an index's `[` go on the line of what they apply to, and so
  does a generic call's `(` after its `>`. TypeScript continues the line above;
  Glyph does not. A block can end in `(d + 1) * 2` or `[d, 1]`. Such a line
  whose value nothing uses, and that is not a call or an `await`, is E0269:
  `let v = xs` then `[0]` (write `let v = xs[0]`), or `[1, 2]` alone. A call
  such as `(pick(flag))("y")` on its own line runs for its effect (a lambda
  called in place still fails full `check`: G343).
- **One top-level item per line.** A `fn`, `type`, `const`, `component`,
  `interface`, `import` or annotation that begins on the line where the item
  before it ended, or on the `module` header's line, is E0013 too: `type A =
  int type B = string`, `import std/io pub fn main() ...`, `@doc "x" pub fn
  f() ...`, `module main pub fn f() ...`. Start each on its own line.

### Reserved words

These cannot name a binding, parameter, function, type, generic, loop variable
or pattern binding. A record field or an object-literal key may use one
(`{ type: "post" }`), and after a dot one is a name like any other: the field is
read as `e.type`, and a module's export as `pkg.type` in a value or a type.
Using one as a name draws E0002 naming the word; `where_` or a more specific
name is the usual fix. An export named with one cannot be an imported item
(`import pkg { type }` is E0002); import the module by namespace and read it as
`pkg.type`.

```text
fn type record component const let mut owned resource pub interface defer
module import as match else for loop break continue in async await new where
return is true false void if
```

### The five wrong forms, and the code each draws

Each of these is a whole program that does not compile, and the diagnostic
beside it is the one this compiler raises. They are compiled on every build of
this document, so the pairing cannot go stale.

Constructing a record by naming its type. Glyph has no `TypeName { ... }` form,
and a statement cannot begin on the line where the one before it ended
(the name alone, `return Order`, is E0228):

```glyph expect-error E0013
module wrong

type Order = {
  id: string,
}

pub fn make() -> Order {
  return Order { id: "a" }
}
```

Assigning without `mut`:

```glyph expect-error E0008
module wrong

pub fn count(xs: Array<number>) -> number {
  let total = 0
  for x in xs {
    total = total + x
  }
  return total
}
```

Reaching for `if`/`else`:

```glyph expect-error E0006
module wrong

pub fn label(ready: bool) -> string {
  if (ready) { return "go" } else { return "wait" }
}
```

Object-literal shorthand:

```glyph expect-error E0002
module wrong

type User = {
  email: string,
}

pub fn make(email: string) -> User {
  return { email }
}
```

Spelling the boolean type `boolean`:

```glyph expect-error E0103
module wrong

pub fn ready(flag: boolean) -> boolean {
  return flag
}
```

## Diagnostic codes

Every error and warning carries a stable code and a one-line fix. `glyph
--explain <code>` prints the long form; `glyph build --json` emits them
machine-readably. The lint warnings (E0106 to E0108, E0112, E0271) are reported on a
file with a type error too, once parse, imports and resolution are clean; an
import a missing `match` arm would use reads as unused until that arm is
written. The full catalogue:

| Code | Meaning | Fix |
|---|---|---|
| E0001 | Lexical error (unterminated string, invalid escape, stray character) | Fix the string/escape/character |
| E0002 | Expected a different token (Glyph is stricter than TS). A `(` or `[` that begins a line does not call or index the line above (D104), and the help says so; `id<int>` with its `(` on the next line is this code at the `(` (G813) | Match the expected syntax |
| E0003 | Unexpected token in this position | Remove or relocate it |
| E0004 | Expected end of file (likely an unbalanced brace) | Balance your braces |
| E0005 | Construct recognized but not implemented | Use a supported form |
| E0006 | `if`/`else` used where Glyph has none (`match` is the only conditional; D3) | Rewrite as a `match` |
| E0007 | Range or comparison pattern (`500..599 =>`) in a `match` arm; not in v1 | Enumerate the values as separate arms |
| E0008 | Assignment without `mut` (`x = e` should be `mut x = e`, or `let x = e` for a new binding; D5) | Write `mut x = e`, or `let x = e` for a new binding |
| E0009 | Retired. An object pattern's field takes any pattern, so `Full({ color: Black })` matches the field value; the code is no longer emitted | Nothing; `{ color: Black }` matches the field value |
| E0010 | A union variant given more than one positional payload field, in a declaration (`Node(Color, Tree, int)`) or in a match arm's pattern (`Node(c, k)`); a variant carries one payload, and a multi-field payload is a record (D8) | One record payload: `Node({ left: A, right: B })` |
| E0011 | A construct nested past the parser's 64-level limit. Recursive descent spends stack per level, so without the limit a deep enough file aborts the process with a stack overflow instead of reporting anything. A level is one construct the parser descends into, counted once however it is spelled: parentheses around an operand are that operand's level, not a second one, so `-(x)` nests as deep as `-x` | Pull the inner levels into `let` bindings |
| E0012 | What JSX text cannot hold: `}` or `>`, which would close an `{expression}` or a tag that is not open; `//`, which Glyph reads as a comment elsewhere and TSX reads as text; or an HTML entity (`&amp;`, `&#38;`, any `&` name or number `;`), which TSX decodes and Glyph does not (D6). Any other character between a tag and the next `{` or `<` is text, a lone `&` included | A string child (`{"}"}`, `{">"}`, `{"see http://x"}`, `{"\u{A0}"}`), the character itself for an entity, or a comment-only child for a comment |
| E0013 | A statement that begins on the line where the statement before it ended, inside a block (`let a = 1 let b = 2`, `let s = "a" "b"`, `return x as User`, `return h() { k: 2 }`). Glyph has no `;`, and a statement ends where its expression stops (D1), so what follows on the line would be a separate statement and not part of the value. There is no `as` cast, and no `TypeName { ... }` construction form. Since 0.1.229 the same holds at the top level (G379): a `fn`, `type`, `const`, `component`, `interface`, `import` or annotation that begins on the line where the item before it ended, or on the line of the `module` header (`pub fn a() -> int { return 1 } pub fn b() -> int { return 2 }`, `type A = int type B = string`, `module main pub fn f() -> int { return 1 }`), and the help names both items. An `import` or a `module` header followed by an item on its line was E0002 before 0.1.229 | Start each statement and each top-level item on its own line. If the rest was meant as part of the value, join it with an operator (`"a" + "b"`), validate instead of casting (`User.parse(x)`), or write the literal alone with the type on the annotation (`let o: Order = { id: "a" }`) |
| E0100 | Duplicate top-level name, or a second `let` of a name in one block (G929), or a `let` of a parameter's name in its callable's top block or of a match arm's binding in the arm's block (G935), which `tsc` refuses as TS2451 or TS2300 | Rename one; names are unique. In a block, reassign with `mut` or give the second binding a new name |
| E0101 | Relative import (`./`, `../`; D15). A module is named from the source root, with no package prefix: `std/io` for the stdlib, `helper` for a sibling file, `queries/report` for a file in a subdirectory. Two stages raise it: the parser, at a leading `./` or `../`, under the `parse` stage tag, and the resolver, at a `.` or `..` segment deeper in a path, under `collect`. Both carry the same help | Use an absolute module path (`std/io`, `myapp/x`) |
| E0102 | Barrel file: only imports, no declarations (D15) | Add a declaration or remove the file |
| E0103 | Unresolved name, a generic bound included | Declare it, import it, or fix the spelling |
| E0104 | Unresolved import: a local import naming no module under the project root. A local import path resolves from the project root, the nearest directory holding a `package.json` with a `"glyph"` key, else the directory passed to `glyph build`/`glyph run` (D15/D41), not from the importing file's directory. When a file with that name exists elsewhere under the root the message says where, and when it belongs to a different project the message says that instead. A `std/` path the standard library does not carry (`import std/zzznope`) is this error too, naming the nearest real module | Check the path / that the module exists |
| E0105 | Name not exported by the imported module (reported for a named import, `import lib { Secret }`, and for a name written through a namespace import, `import lib` plus either a `lib.Secret` annotation or a `lib.secret()` call) | Check the export name |
| E0106 | Unused import (warning) | Remove it |
| E0107 | Unused variable binding (warning) | Remove it, or prefix the name with `_` |
| E0108 | Unreachable code after `return`/`break`/`continue` (warning) | Remove the dead code |
| E0109 | A TypeScript reserved word (`class`, `new`, `switch`, `eval`, ...) used as a declaration, parameter, or binding name | Rename the declaration or binding |
| E0110 | A top-level declaration whose name shadows a name the emitted module depends on (`Array`, or a prelude name such as `number`, `par`, `print`, `string`), or a declaration or binding whose name begins with `__`, the compiler's prefix | Rename the declaration |
| E0111 | `type Key = string \| number`: bare primitive names on the right of `\|` declare tagged-union variants, not a union of those types | Name each case, or `extern_ts("string \| number")` |
| E0112 | A module with no `pub` declaration, no `main`, and no `import` anywhere in the project naming it: nothing in it is reachable (warning) | Mark what callers need `pub`, or delete the module |
| E0113 | A `module` line starting with `std` or `extern`: both prefixes are the compiler's own (D15), so nothing can import this file | Rename the module so its first segment is neither `std` nor `extern` |
| E0114 | A circular bound: type parameters bounding each other back to the start (`<T: U, U: T>`, `<T: T>`) | Bound one of them by a type that is not another parameter of the list, or drop the bound |
| E0115 | A banned import: the project's `package.json` bans this path in `glyph.banned_imports` (D74), and this module is neither the replacement `use` names nor one `allow_in` lists. A key bans its own path and every path under it (`axios` bans `axios/lib/core`, not `axios-retry`). The same specifier quoted inside an `extern_ts` body is this error too. When the package is also not installed, this is reported instead of E0104 | Import the module the help names instead |
| E0116 | A malformed `glyph` key in `package.json`, reported at the key or value with its JSON path: an unknown key or ban field (the key is a closed schema, so a typo cannot switch a setting off), a non-string `src`, a ban key that is not an import path, a `use` that names no module (or is itself banned), or an `allow_in` entry that names no module or directory under the source root | Fix the key or value the message names |
| E0200 | Non-exhaustive `match` on a tagged union (yours, a prelude `Result`/`Option`, or a stdlib one such as `fs.ErrorKind`), or a string-literal union (`"free" \| "pro"`, D30) missing a literal. Either kind counts whether it is declared in this module or imported from a sibling. A union that takes type parameters counts the same as its bare form, whether the matching module declares it or imports it, and whether the argument is an open type parameter or a concrete instantiation (`tree.Tree<string>`). A gap below the top counts the same way: a variant head or a literal-union value under a payload, a record field or an array element. The message names the path and a value no arm takes ("missing variants `Blank` in the payload of `Err`; `Err(Blank)` is not matched") | Add an arm for each missing variant |
| E0201 | `?` used outside a function whose written return is a `Result`: a `fn` with no written return (G936), or a lambda whose return is not a `Result`, the one its slot declares or with no slot its tail, `void` included (G934, G936); the message names the lambda or the return to write | Return `Result`, or handle with `match` |
| E0202 | `?` applied to a non-`Result` operand | Drop the `?`, or return a `Result` |
| E0203 | `?` error type does not match the function's `E` (no `From` in v1) | `.map_err(...)` to line the error types up |
| E0204 | Type mismatch. Includes a prelude container (`Result`, `Option`, `Array`, `Record`, `Nullable`) where a declared record or union is expected, such as `let user: User = json.parse(body)`, the reverse, a declared record or union where `Array`, `Option` or `Result` is declared (`let r: Result<User, string> = u`), a declared record where a `Record<string, V>` is declared with a required field that is not a `V`, an `@open` record there unless `V` is `unknown`, a record value where a `Record<K, V>` with a string-literal-union `K` is declared whose fields are not exactly the members of `K`, each required and each a `V`, whether it is an object literal, an inline record type or a declared record (`const T: Record<Currency, int> = {}` names the missing `EUR` and `USD`, G775, D30; an object literal with a spread is not judged by this rule yet, G783), an object literal or inline record type with a field that is not a `V` where a `Record<string, V>` is declared, a tagged union where any `Record<K, V>` is declared, a `Record` whose key is not the same key domain as the declared one (`Record<string, V>` against `Record<Tier, V>` in either direction, two literal unions with different members, a refined key against its base, a type parameter against `string`, and `Record<int, V>` against `Record<number, V>` in either direction, D31), a function value against a function type it does not fit, by kind, arity, a parameter or the return, with both signatures printed (`let k: fn(string) -> void = h` with `h: fn(number) -> void`, G491), also where the function type is declared through an alias (`type Handler = fn(number) -> number`) or a `Nullable<fn(...)>` (G773), a generic function's own type parameter against any other type the checker reads, at any depth (`Array<T>` returned where `Array<string>` is declared, D58), an `unknown` where any type but `unknown` is declared, at any depth (`let s: string = u`, `json.parse(text)` with no type argument where `Result<User, Array<Issue>>` is declared, G325), an interface's value where a `string`, `number`, `bool`, string-literal union or `Array` is declared, a parameter bounded by an interface there included (G460), a primitive, string-literal union or `Array` where an interface is declared when it lacks a member the interface requires or has one the relation refuses (`fn n1(s: string) -> HasName { return s }`, G502, D34), and an object pattern matched against a value that is not a record (`Loaded({ users })` where `Loaded` carries an `Array<string>`), in a `match` arm or a JSX `<case>`. An element read by index has its element's type (D77), so `return xs[0]` with `xs: Array<string>` under `-> number` is refused. A value is compared with a declared return whether it is written after `return` or is the last expression of the body (`fn z() -> string { 5 }`), and a `match` standing where a type is declared is compared arm by arm, so the refusal underlines the arm that disagrees (`true => 5` in `return match b { true => 5, false => "x" }` under `-> string`). A value written by `mut` is compared with its place the same way (D5, D66): `mut x = "s"` where `x` holds a `number`, `mut r.n = "x"` on a `number` field, `mut v[0] = 5` on an `Array<string>` and `mut m["k"] = 5` on a `Record<string, string>`, with a note saying where the place's type came from. The key of an index, read or written, is compared with the key type (D79): `m["exec"]` on a `Record<Mode, number>` and `v["a"]` on an `Array<string>`, underlined at the key, with a note naming the key type. A numeric literal whose value is not whole (`1.5`, `-0.5`, `1e-3`) where the type is `int` is refused at every one of these positions, an index key included (`let a: int = 1.5`, `mut r[1.5] = 7` on a `Record<int, int>`), with a note saying an `int` holds only whole numbers (G752, D31); `3.0` and `1e3` are whole and pass, and a `number` value is accepted, as D31 has it. One of the nine stdlib object types D49 lists (`timers.Timer`, `bytes.Bytes`, `time.Duration`, `fetch.Fetch`, `fetch.Response`, `fs.LineReader`, `net.Server`, `net.Socket` and `websocket.Server`) is refused where a `string`, `number`, `bigint` or `bool` is declared, and a primitive where one of them is (`let s: string = t` with `t` a `timers.Timer`, `return text` under `-> bytes.Bytes`, G563). A `??` default its left side does not accept is refused at the default (D103, G432): `n ?? "x"` with `n: Nullable<number>`, `n ?? Some(1)`, `n?.count ?? 0.5` on an `int` field, and `r?.as_of ?? fallback == "x"`, where the help names the brackets `(r?.as_of ?? fallback) == "x"`. A `Nullable<T>` default and a default that may be absent itself are accepted. The prelude `Issue`'s optional `code` is its declared literal set, so `i.code ?? "none"` is refused and the note names the set (G397); read it with `option.from_optional(i.code)` | Make the value and the expected type agree; check an `unknown` with `json.parse<T>`, `T.parse` or an `is` pattern; check an open map with `is Record<Tier, V>`; bind a non-record payload to one name, `Loaded(users)` |
| E0205 | `owned` used on a non-`resource` type (D25) | Mark the type `resource`, or drop `owned` |
| E0206 | `owned` resource not consumed on every path (D25) | Consume it (move to an `owned` param) on all paths |
| E0207 | `owned` resource used after it was consumed (D25) | Reorder so uses precede the consume |
| E0208 | Non-exhaustive `match` on an array (length not covered), at the top or below it. An arm whose elements test values covers a length only with the arms beside it; when every length is covered and an element is not, the gap gets the element's own code (`E0200` for a variant) | Cover the length, or add a catch-all |
| E0209 | Non-exhaustive `match` on a `bool`, at the top or under a payload, a field or an element ("`false` not covered in the payload of `Ok`; `Ok(false)` is not matched") | Cover `true` and `false`, or add `else` |
| E0210 | A field a record type does not declare: a field access (`x.rowz`), a JSX attribute naming a field of a component's props record, children written between a component element's tags when its props record declares no `children` (D86), a record pattern naming one (`Loaded({ totl })`) in a `match` arm or a JSX `<case>`, or a key an object literal writes where a record type is declared (`let b: Opt = { name: "b", extra: 1 }`, D57), at a `let`, `const`, `return`, argument, variant payload, `mut`, nested field, array element, `Some`/`Ok`/`Err` argument, `match` arm or lambda return; fields from a spread and a declared `Record<K, V>`, `unknown` or type parameter are not judged. A key a call argument writes is also judged against the parameter with the call's binding put in, where another argument decided it: `pick(r, { name: "a", n: 1, extra: 2, })` with `fn pick<T>(a: T, b: T) -> T` and `r: Rec` names `Rec` (TS2353, G728). Includes a record declared in a sibling module under any import spelling, where the message names that record's own type. The message also names the nearest declared field when one is close enough to be a typo (`did you mean`). Also a member an `Array<T>`, a `string`, a `number`, a `bigint` or a `bool` does not have (`xs.lenght`, `n.toFixd`, `b.to_string()`), checked against the members TypeScript's library gives a JavaScript array, string, number, bigint or boolean; the message names the type and the nearest real member. Also any member read on one of the enclosing function's type parameters whose bound declares nothing (no bound, a bound of `unknown`, or another such parameter): `x.name` and `x.toString()` on `fn f<T>(x: T)` are refused naming `T`, as `tsc` gives that parameter no members (TS2339, D58, G504). Also a variant head, an array pattern or an object pattern that tests a field over a value of such a parameter, at the top, through a `Nullable`, and where a payload or a field is one (`Circle(k)`, `Some(v)`, `[]` or `{ name: "a" }` over `x: T`): its emitted test reads `.tag`, `.length` or the field, which `tsc` refuses (TS2339); one per match, at the first such arm, with the count of the others; an object pattern that only binds keeps E0305 (G893). Also a plain-dot member on the prelude `Option` or `Result`, through any alias: a `Result`'s only members are `map` and `map_err` and an `Option` has none, so `o.name`, `o.tag` and `r.value` are refused (`tag` and `value` are the runtime encoding, D49, not members); the message names the member set. Also any member written with `.` or `?.` on a tagged union the program declares (local, imported, or reached through a second name, a bound or a `Nullable` after `?.`): a tagged union has no members, so `s.radius`, `s.tag`, `s.value` and `s.toString()` are refused, the last three although `tsc` reads them off the emitted object (G731); read the variant with `match`. Also an index on a decided receiver, read or written, reported at the key: a string literal on a record whose fields do not include it (`r["zz"]`, G889), a key typed as a string-literal union with a member that is not a field, a key typed `string` on a record or an interface (a record has no string index; read a field, or use a `Record` map), a key typed `number` on a record or an interface (`r[0]`), a name a `string` does not have or a `string` key on a `string`, and any string key on a tagged union, an `Option` or a `Result` other than a `Result`'s `map` and `map_err` (G899). A field read by index has the field's type. Also a spread in an object literal of a value that is not a record, at the spread: a tagged union, an `Option` or a `Result` ("a tagged union has no fields to spread; `match` it first"), an `Array` or a primitive (G783) | Fix the field name / add it to the type |
| E0211 | Call argument type does not match the parameter type. A JSX attribute on a component element counts: the element passes one props object, so the attribute is checked against the props record's field of that name, and so do children written between its tags, which are its `children` field (D86): one child as the field's value, two or more as an array, checked child by child against an `Array<E>` field; a spread whose type carries a `key` field is refused at the spread, on a component or an intrinsic element, since React warns when a key arrives in spread props and the key it uses then depends on attribute order. A record argument where a `Record<K, V>` is declared is held to E0204's member rule (`take({ EUR: 1 })` into `Record<Currency, int>`, G775). A `Record` argument is held to E0204's key rule (`Record<int, V>` and `Record<number, V>` are two key domains, D31), a non-whole numeric literal where the parameter is `int` is refused (`take(-0.5)`, G752), a `std/record` key argument must be the record's own key type, and `record.remove` on a `Record` keyed by a string-literal union is refused at the record. An argument that binds a bounded type parameter to a type outside its bound is refused at that argument (D72): with `fn label<T: HasName>`, `label(o)` for `o: Other` expects `HasName` and the note names `T`. When the arguments give the parameter candidates with no binding the checker chooses, the first value in a covariant position outside the bound is refused the same way: `g([m, s])` with `fn g<T: Mode>(a: Array<T>) -> T` and `s: string` expects `Mode` at `s` (G728). An async function passed where a sync `fn(...) -> void` is declared (`ids.forEach(save)`, an async lambda given to `timers.every` or a socket handler) is refused too: the slot calls it without waiting, so each call runs on its own and its errors are lost (D40). A function argument is compared with the parameter's function type by arity, by each parameter (what the slot passes must be accepted by the function's own parameter) and by the return, and the message prints both signatures and the first position that differs (G491, G434). A parameter typed by a function-type alias or a `Nullable<fn(...)>` is compared the same way (G773). A `match` written as the argument is compared arm by arm, as under E0204. An `unknown` argument where any type but `unknown` is declared is refused (G325). A built-in method's arguments are checked against the signature TypeScript's library declares, under `mut` as anywhere else, and a rest parameter (`push`, `unshift`, `splice`'s items, `string.concat`) checks each argument against its element type; an array's `xs.concat(..)` takes each argument as an element or an array of elements, and `array.concat(a, b)` takes two arrays of one element type (G307, G521); a `sort` or `toSorted` comparator that takes more than two parameters or returns something other than a `number` is refused (G505, G492). A `ref` on an HTML element must hold the interface `HTMLElementTagNameMap` gives that tag: `<section ref={inputRef}>` is refused (G601, D85). A value of one of the nine stdlib object types D49 lists (`timers.Timer`, `bytes.Bytes`, ...) is refused where a `string`, `number`, `bigint` or `bool` parameter is declared, and a primitive where its type is (`label(t)` with `t` a `timers.Timer` and `label(id: string)`, G563) | Pass a value of the expected type; check an `unknown` with `T.parse` or an `is` pattern first |
| E0212 | `mut` reassigns a `const` binding (D20), a `for` loop's binding (G930) or a `match` arm's pattern binding (G965), or writes a field its type declares read-only: the `current` of the `RefObject<T>` that `useRef<T>(initialValue: T \| null)` returns under `@types/react` 18 (G741, D82), which `tsc` refuses as TS2540 | Use a function-level `let`, or bind a new name in the loop body. For a ref the program writes, declare the type argument `Nullable`: `useRef<Nullable<T>>(nullable.none())` |
| E0213 | Wrong number of call arguments. A Glyph function takes exactly one per parameter; a built-in method or a stdlib function with optional parameters takes a range, and the help names it | One argument per parameter; a built-in method takes the range its help names |
| E0214 | Component declared with multiple parameters (use a props record) | Take a single props record |
| E0215 | Aliasing an `owned` handle (D25) | Consume it directly, don't rebind |
| E0216 | Unreachable `match` arm after a total pattern (D9) | Remove it, or move the catch-all last |
| E0217 | Discarded `Result`. A warning rather than an error: its `Err` is silently ignored. A `Result` an async call has not produced yet (a pending one) is E0238 instead | `match`/`?` it, or `let _ = ...` to say it's intentional |
| E0218 | Non-exhaustive `match` on `number`/`string` (no catch-all for the unbounded rest; a bounded string-literal union is E0200 instead, including one imported from another module, and a type whose declaration this compile cannot see is E0232). Literals under a payload, a field or an element need a catch-all at that position the same way ("the payload of `Some`: no arm takes the other strings; `Some("b")` is not matched") | Add an `else` arm |
| E0219 | `@redact` names a field the type does not have (D24) | Fix the field name |
| E0220 | A `match` arm's PascalCase head is not a variant of the scrutinee's union (a typo or wrong-union variant, escalated with a nearest-variant suggestion instead of being read as a silent binding catch-all; covers the bare `Loadign`, payload `Loadign(x)`, and qualified `Feed.Loadign` shapes, for a union declared in the module and for one reached through a namespace import (`model.Loadign`); D9). Also a literal arm over a string-literal union for a value the union does not hold (`"c"` over `"a" \| "b"`, or `"manuel"` beside `"manual"`), with or without an `else`, for a local, imported or stdlib union (D30) | Fix the spelling (a `did you mean` suggestion names the nearest case no other arm already names), add the variant or value, or delete an arm for a value the union does not have |
| E0221 | Unknown `@annotation` (D27); the recognized set is `@example`, `@doc`, `@redact`, `@open`, `@pure`, `@public` | Use a recognized one: `@example`, `@doc`, `@redact`, `@open`, `@pure`, `@public` |
| E0222 | `await` outside an `async fn` (the innermost enclosing callable decides, so a sync lambda inside an `async fn` is flagged) | Mark the enclosing callable `async fn` (a sync lambda is its own context) |
| E0223 | A `match` arm produces no value while the `match` is used as a value (an empty block, or a block whose tail is a `let`/`mut`/`for`/`loop`) | End the arm with an expression, or `return` from it |
| E0224 | Reading a key out of a `Record<K, V>` map (`m.name` or `m[k]`), where the key may not be there and `V` is not `unknown`. A read is allowed, and typed `V`, where `K` is a literal key (a string-literal union, a single literal or a second name of one) and the key read is one of its members (G372, D77). Elsewhere use `record.get`, which returns `Option<V>` | `record.get(m, k)` returns `Option<V>`; `record.has(m, k)` tests for it. Writing (`mut m[k] = v`) is fine |
| E0225 | A parameter's field or element (`c.n`, `c[0]`, `m["k"]`, `a[i].n`) is read before an `await`, and a value from that read is written back to it after the `await`, directly or through a `let` derived from it, so a concurrent write in between is lost. A read through `array.get` or `record.get` counts. Inside an `async` lambda, a binding it captures counts as a parameter does. Move the read after the `await` | Move the read after the `await`. A value read again after the `await` is current and is not reported, nor is a local counter across an `await` or an index whose key can change (`c[i + 1]`, or a name some `mut` reassigns) |
| E0226 | A `match` whose scrutinee has no variant set to count against, where every arm's pattern can fail and no arm is a catch-all, and the checker cannot judge the values: a type it does not resolve, or an optional record field. A record whose declared fields it reads is judged field by field: arms that take every record between them pass, and a gap is reported at the field (`E0200`, `E0209`, `E0218`) | Add an `else` arm |
| E0227 | `Nullable<T>` where `T` is itself `Nullable` or `Option` (D45). Two states would share one runtime spelling, or a tagged object would sit under a null-tolerant field. Write `Nullable` over the plain type | Write `Nullable<int>`; convert to an `Option` inside the program with `nullable.to_option` |
| E0228 | A type's name where a value is expected (`return Order`, `f(Order)`). Glyph has no `TypeName { ... }` construction form: the value is written on its own and the annotation carries the type. The message names the construction the declaration has, so a record lists its fields, a tagged union its variants, a string-literal union its literals. The receiver of a type's own descriptor (`Order.parse`, `Order.is`) is not this error; a member a record's or a tagged union's descriptor does not hold (it holds `is`, `parse`, `schema`, and `redact` under `@redact`), and any member read off a string-literal union's name, which has no descriptor, are (G876, TS2339 and TS2693 under `tsc`). `Order { ... }` written on one line is E0013, at parse | Write the value on its own (`return { id: "a" }`) and let the annotation carry the type. `Order.parse(raw)` and `Order.is(v)`, the descriptor forms, are not this error |
| E0229 | A component's one parameter is not a record (`component Greeting(name: string)`). React calls a component with the one props object its element builds, so the parameter holds that object whatever it declares: an element with attributes fails `tsc` and `<Greeting />` hands it `{}`. Raised for a primitive, a string-literal union, a tagged union, an `Array`, a `Nullable`, a function type, `unknown` (which gives the component nothing it can read) and a type parameter with no bound; a bounded type parameter and `Record<K, V>` draw nothing | Take one props record: `component Greeting(props: { name: string })`, then read `props.name`; give a type parameter a record or interface bound (`<T: HasLabel>`); a function called directly rather than rendered is an `fn` |
| E0230 | A destructuring `let` that might not match (D48). Raised at parse for a pattern that tests the value (a literal, a variant, a constructor, an `is` guard), for `let owned [..]`, an annotated pattern and `const [..]`; raised at check when the length cannot be proved: a written literal of another length, an `Array<T>`, or a value that is not an array. A tuple from an npm library is proved by `tsc` through the emitted `satisfies` | Match an `Array<T>` with a fallback arm, `match xs { [a, b] => ..., else => ... }`; write one name or `_` per element of a literal, or end the pattern with `...rest` |
| E0231 | `bind={x}` on a JSX `<case>`. A `<case>` takes the pattern a `match` arm takes (D6), so the payload is bound by the pattern: `<case Loaded(items)>` for one value, `<case Loaded({ users })>` for a record payload's fields. The help writes the rewrite for the variant's payload | Record payload: write `<case Loaded({ users })>`; one value: write `<case Loaded(items)>`; no payload: write `<case Loading>` |
| E0232 | A `match` with literal arms and no catch-all over a named type whose declaration this compile cannot see (a module outside the build, an npm package whose types were not materialized, any sibling import in the one-file playground). It could be a literal union the arms cover or a `string` they cannot, so coverage is undecided and the match is refused. A visible type is checked as usual (E0200, E0218) | Make the type visible: build from the project root, or `glyph gen dts <package>` and import from the generated module. An `else` arm opts the match out of exhaustiveness checking |
| E0233 | Wrong number of type arguments: a call (`id<number, bool>(x)` on `fn id<T>`) or a type application (`Box<number, string>` on `type Box<T>`) writes more or fewer type arguments than the declaration has parameters. Raised for every declaration whose parameter list the checker reads: one of this module, a project sibling's, a prelude container, a modeled stdlib function, and a function value holding one of these, a lambda, a field of a function type or an interface method. A `json.parse` value takes none, so `let p = json.parse` then `p<User>(s)` is refused: only the direct call validates. TypeScript's TS2558 and TS2314; `tsc` accepts the `json.parse` value form | Write one type argument per type parameter, or none on a call and let the arguments infer them; for `json.parse`, write the call directly, `json.parse<User>(s)` |
| E0234 | A method of an `Array<T>`, a `string`, a `number`, a `bigint` or a `bool` read without being called: `let up = s.toUpperCase`, or `xs.map(s.trim)`. The read hands on a bare function, and an ES module is strict, so calling it later runs it with `this` undefined and throws a TypeError. `tsc` accepts the read. A call is never refused (`s.toUpperCase()`, `mut xs.push(x)`), and neither is a data property (`xs.length`). The methods are the ones in the table generated from TypeScript's library, which also types each call's arguments and result (G312). `.bind`, `.call` and `.apply` on the read are refused too: their results are untyped in Glyph, and `tsc` accepts them. A string index naming one of these methods, a `bigint`'s or a `bool`'s, or a member of a `set.Set`, a `store.Store` or a `collections.Deque`, is the same read in a second spelling (G425) and is refused called or not: `xs["push"](4)`, `s["toUpperCase"]()`, `let f = xs["map"]`, `seen["add"](x)`, and a key whose type is a string-literal union with a method among its members. `tsc` accepts all of these, and since 0.1.200 a called one runs as the method, so `xs["push"](4)` changed `xs` with no `mut` (D5). The help writes the dot call, with `mut` for a method that changes its receiver (`mut xs.push(4)`); a key that can name more than one method gets the advice to call each by name. `mut xs["push"](4)` is E0002, whose help names the same statement. On a receiver that is not a name, a field or an index (`mk()["push"](1)`, `o?.xs["push"](1)`), the help is E0240's: bind it with `let` first, then write the `mut` statement on the name. A data property (`xs["length"]`), a numeric name (`v["0"]`), a key of a `Record` map and a record field holding a function (`r["f"](1)`) are not refused. Not judged: a key whose type is an `extern_ts` or `typeof` body, and a `decimal.Decimal` or `sqlite.Db` receiver. A `bool` is judged in both spellings, dot and index, since its members are checked (G431): `let f = b.valueOf` is refused as `b["valueOf"]` is, because calling the bare `valueOf` later throws | Call the method where it is read, `s.toUpperCase()`; to hand it on as a value, wrap the call in a lambda, `fn() -> string { return s.toUpperCase() }`, or pass the `std/array`, `std/string` or `std/math` function. Not `.bind` or `.call`. For the index spelling, write the dot call, `mut xs.push(4)` |
| E0235 | A value that may be absent stands where a value is needed (D45, D102). Three forms: `n.f` with the plain dot on a `Nullable<R>`, or any index on one (`n["f"]`, `xs[0]`) (the value may be null); the value of a `?.` chain (`n?.f`, `n?.a.b`, `r.inner?.x`); and a plain-dot read of a field declared `f?:` (`u.middle`) or its index spelling (`u["middle"]`), or a chain it starts, unless the field's type is `Component` or React's `ReactNode`, which include `undefined`. A chain or an optional read is used anywhere but the left of `??`, an operand of `==`/`!=`, the argument of `option.from_optional`, the receiver of a further `?.`, or the whole call of a `mut` statement (a binding, an argument, a `return`, a field value, an interpolation, a JSX child or attribute, an operand, a plain-dot read, an index, a call, a `match` scrutinee): that value is `F` or `undefined`, and Glyph has no type for `undefined`. An object pattern that binds an optional field, or matches it with anything but a literal or `_`, is the same error. TypeScript's TS18047 and TS18048; the escaping forms `tsc` accepts (an interpolation, an `unknown` argument, a JSX child) and Glyph does not | Give the absent case a value with `??` (`u.middle ?? ""`), compare it with `==`, or turn it into an `Option` with `option.from_optional(u.middle)` and `match` on that. For a `Nullable` as a whole, use `nullable.to_option(n)` |
| E0236 | `?.` or `??` on a value that resolves to an `Option` or a `Result` (G311, G429, D18), through any alias. Neither is ever null or undefined, so `?.` never short-circuits: it reads the member off the tag object. On a `Result` it is also not `?` followed by `.`, and propagates no `Err` (csvql's `bind_agg(...)?.label`). A method called through `?.` (`r?.map(f)`) is refused too. Reported once, where the chain starts. `u ?? 0` never applies its default and is the tag object, which `tsc` accepts; a left side that can itself be missing (a `?.` chain, a field declared `f?:`) is refused unless the default is the container (`b.o ?? None`), which is then typed as it. A type parameter, a `Nullable` and a value the checker does not type are not judged. `tsc` accepts `o?.tag`, `r?.tag`, `r?.value`, `r?.map(..)` and `r?.map_err(..)` | On an `Option`, `match` on it (`match u { Some(n) => n, None => 0 }`, or `match b.o ?? None { .. }` for a left side that can be missing); on a `Result`, propagate first (`let n = f()?`, then `n.name`), or drop the `?` before a method (`r.map(f)`). A JSON `null` from the wire is a `Nullable<T>`. `glyph fix` writes the `match` for an `Option` with a payload-typed default, after re-checking |
| E0237 | A value with no text form converted to text (G385, D54): in a `${}` (in `"..."` or `"""..."""`), as an operand of `+` beside a string, or as the argument of `string.from`. Text-like is an allowlist: `string`, a string-literal union, `number`, `int`, `bigint`, `bool`, an alias or `where` refinement of these, and `never`. A record, tagged union, `Option`, `Result`, `Array`, `Record` map, `Nullable`, `Decimal`, `Bytes`, function, `void`, `unknown` (except at `string.from`, the explicit renderer) or type parameter is refused: these print `[object Object]`, `1,2`, `null`, `undefined` or source code. A value the checker cannot type is not judged. `tsc` accepts all three spellings | Convert it yourself first: a field (`${user.name}`), a `match` bound with `let` for an `Option` or `Result`, `string.join` for an array, `??` for a `Nullable`, `to_string()` for a `Decimal`; the help computes the snippet |
| E0238 | A pending value nothing waits for (G384, D51): a call to a function the checker knows is async (an `async fn`, an async lambda, an `async fn(...)` value, a stdlib function modeled async) used anywhere but the operand of `await`, the return or tail value of an async function, a named `let` that is read, or an argument to a function with no Glyph signature. A statement (the last one in a block included), `let _ =`, a never-read `let`, a typed `let`, a `match` scrutinee, an operand, a `${}`, a field, an element, a member read, a Glyph-typed argument and a `return` or tail value of a sync function or lambda (with or without a written return type) are refused. A pending `Result` is E0238, not E0217. A call whose callee the checker types `Unknown` is not judged. `tsc` accepts most of these | Write `await` before the call. In a function that cannot wait, make it `async fn`, or start the work on purpose with `task.detach(async fn() -> void { await f() })` from `std/task` |
| E0239 | A SQL query, a regular expression pattern, a replacement template or markup built from a run-time value (G387, G409, G920, G921, D52): the `sql` argument of `std/sqlite`'s `exec`, `run`, `query` or `query_one`, or any parameter, `let`, `const` or `return` declared `sqlite.Sql`, holds text that is not a constant string expression. Constant is a literal with no `${}`, a literal whose every `${}` is constant, a `+` of constants, a `match` whose every arm is constant, a module `const` or a `let` no `mut` reassigns whose initializer is constant, or a `sqlite.Sql` value; a name is followed to its initializer, so `let q = "...${name}..."` then `db.query(q, [])` is refused. A constant from another module counts only when declared `sqlite.Sql`. The same rule holds a `std/regex` pattern, a `regex.Pattern`, where a constant is also a `regex.escape(s)` result, the template `regex.replace_all_template` reads, a `regex.Template` (G921), and the markup `html.markup` takes, an `html.Markup` (G920). `tsc` accepts all of these: the emitted type is `string` | Put the value in the parameter array: `db.query("SELECT * FROM users WHERE name = ?", [name])` (the help computes this rewrite); `exec` takes no values, so use `db.run(sql, [values])`. A column or table picked at run time is a `match` whose arms are constant strings; text that no `match` can list goes through `taint.sanitize` or `taint.trust_unchecked` and `sqlite.from_trusted`. For a pattern, `regex.escape(text)` matches the text as written, a pattern passed in is declared `regex.Pattern`, and one decided at run time goes through `regex.from_trusted` and the `*_with` functions. A replacement decided at run time goes through `regex.replace_all`, which inserts it as written. For markup, text goes through `html.text`, markup passed in is declared `html.Markup`, and markup decided at run time goes through `html.raw` |
| E0240 | A call that changes its receiver, outside a `mut` statement (G380, D5): `push`, `pop`, `shift`, `unshift`, `splice`, `sort`, `reverse`, `fill` or `copyWithin` on an `Array<T>` (an element read by index included) anywhere but as the whole call of a `mut` statement (a statement, a `return`, a `let` initializer, an argument, an operand, the receiver of another call, an arm value, the last expression of a block whose value is used, a `defer`), or under `mut` on a receiver that is not a place (`mut make().push(1)`, `mut ys.filter(f).sort(cmp)`). A write through an optional field is `mut s.opt?.push(1)`. The same rule covers the stdlib state holders' writing members: `add` and `remove` on a `set.Set`, `set` and `update` on a `store.Store`, `push_back`, `push_front`, `pop_back` and `pop_front` on a `collections.Deque` (G423). An array method on what a `store.Store`'s `get()` returns changes the store and is refused too. A receiver the checker cannot type and a `sqlite.Db` or `random.Rng` member are not judged. `tsc` accepts all of these | Write `mut xs.push(v)` as its own statement (`glyph fix` inserts the `mut` for a statement whose value nothing reads, and rewrites `let _ = q.pop_front()` to `mut q.pop_front()`); for a returned tail, add `return array.len(xs)` after it; for a `defer`, defer a `fn() -> void` holding the `mut` statement. For a value, `array.sort(xs, cmp)` or `array.reverse(xs)` return a copy; read with `array.get` before `mut xs.pop()`, `seen.has(x)` before `mut seen.remove(x)`, `q.peek_front()` before `mut q.pop_front()`; write a store's array through `mut s.update(...)`; the help computes the rewrite |
| E0241 | `mut` on a call that changes nothing (G380, D5): a method of an `Array<T>`, a `string` or a `number` that leaves its receiver unchanged (`mut xs.concat(ys)`, `mut s.toUpperCase()`), any member of a `decimal.Decimal` (`mut d.add(e)`), a reader of a stdlib `Set`, `Store` or `Deque` (`mut seen.has(x)`, `mut q.len()`), or a function read through a namespace import of a Glyph module (`mut array.push(xs, 1)`, `mut io.println(s)`). Decided from what the name resolves to; an npm namespace, an untyped receiver and a `sqlite.Db` or `random.Rng` member are not judged | Assign the result to keep it (`mut xs = xs.concat(ys)`, `mut d = d.add(e)`), call the in-place method (`mut xs.push(1)`), or drop the `mut` from a function call or a read |
| E0242 | A built-in method that answers absence with `undefined` or `null` (G392, D56): `find`, `findLast` or `at` on an `Array<T>`, or `at`, `codePointAt` or `match` on a `string`, in any position, through an index or a `?.` included. Glyph writes a value that may be missing as an `Option`, and these hand back a value Glyph's checker cannot see; `xs.at(-1) ?? 0` passes `tsc` too. `pop` and `shift` are E0240's; a call under `mut` is E0241's; a receiver the checker cannot type is not judged | Call the `std/*` function that returns an `Option` and `match` it: `array.find(xs, f)`, `array.find_last(xs, f)`, `array.get(xs, i)` (`array.get(xs, array.len(xs) - 1)` for `at(-1)`), `string.char_at(s, i)`, `string.code_point_at(s, i)`, `regex.matches(p, s)` or `regex.captures(p, s)`. A `??` default becomes the `None` arm. `glyph fix` writes the array rewrites; the help computes the call |
| E0243 | `sort()` or `toSorted()` with no comparator on an `Array<E>` whose elements are not text (G388): `number`, `int`, `bigint`, `bool`, a record, an interface, a tagged union, `Option`, `Nullable`, an array, `unknown`, or a type parameter with no bound. JavaScript's default order compares each element's text, so `[100, 9, 25]` sorts as `100, 25, 9`; `tsc` accepts it. Text (`string`, a string-literal union, a refined `string`, a second name for one, a type parameter bounded by one) is accepted; a bounded type parameter is judged as its bound; a receiver the checker cannot type is not judged | Pass a comparator that is negative when `a` comes first: `mut xs.sort(fn(a: number, b: number) -> number { return a - b })`; for `toSorted`, or where a sort's value is read, `array.sort(xs, cmp)` returns a sorted copy (`toSorted` is newer than the `es2022` library the emitted tsconfig asks for). The help writes the comparator in |
| E0244 | A built-in member TypeScript's library marks `@deprecated` (G389). A warning rather than an error: the member runs in every engine and `tsc --strict` accepts it. The 16 are string members: `substr`, `trimLeft`, `trimRight` and the 13 HTML methods (`anchor`, `big`, `blink`, `bold`, `fixed`, `fontcolor`, `fontsize`, `italics`, `link`, `small`, `strike`, `sub`, `sup`), read or called, through `?.` included. The list is read from the pinned TypeScript when the member table is generated. A member of a value the checker cannot type (an npm package's, a node builtin's) is not judged | Write the replacement the help names: `s.slice(1, 3)` for `s.substr(1, 2)` (`substr` takes a length, `slice` an end, and they agree when both are whole numbers of zero or more), `s.trimStart()` for `s.trimLeft()`, `s.trimEnd()` for `s.trimRight()`, a template string such as `"<b>${s}</b>"` for `s.bold()`. `glyph fix` does not rewrite these |
| E0251 | A written type argument does not satisfy the bound of the type parameter it fills (D72): `label<Other>(o)` on `fn label<T: HasName>`, or `Box<Other>` on `type Box<T: HasName>` in any type position (a parameter, a return, a field, an annotation, an alias body, a bound, nested). A bound naming the declaration's own parameters is checked with the arguments put in (`Ranked<Ord>` under `T: Cmp<T>` checks `Ord` against `Cmp<Ord>`). Inside a generic declaration, its own `U` is read through its bound, so `Box<U>` is accepted with `U: HasName` and refused with an unbounded `U`. A binding the arguments infer is E0211 at the argument instead. Not judged: an `extern_ts` or `typeof` bound and a stdlib function's type parameters. A sibling module's `interface` bound is judged by its members, as a local one is (G541). `Record`'s `K` is bounded by the key shape (D30, G372): `Record<bool, int>`, `Record<Doc, int>`, `Record<Nullable<Tier>, int>` and `Record<K, int>` with an unbounded `K` are E0251; a `string`, `int`, `number`, literal-set or refined key passes, and a type parameter bounded by `A \| B` is left to `tsc` (G799). `std/dom`'s `HtmlElement<Tag>` takes a tag `HTMLElementTagNameMap` lists, or a union of them, so `dom.HtmlElement<"inptu">` and `dom.HtmlElement<string>` are E0251 (G599). TypeScript's TS2344 | Write a type that has every member the bound requires; on a call, or leave the type argument out so the arguments decide it; on a type, or loosen the declaration's bound |
| E0258 | An arithmetic, bitwise or shift operator with a `bigint` on one side and a `number` (or `int`) on the other, or `>>>` on a `bigint` (G500, D38). JavaScript throws a TypeError for both and `tsc` refuses both (TS2365). A comparison between the two is legal and is not refused. An operand the checker cannot type is not judged | Give both operands the same type. A number literal beside a `bigint` takes the `n` suffix (`id + 1n`); use `>>` for a `bigint`'s right shift. To convert one operand, `import std/bigint`: `bigint.from_number(n)` and `bigint.to_number(b)` each return a `Result` |
| E0260 | A literal index past the end of a React hook's result (G591, D82): `p[2]`, `p["2"]`, `p[1.5]` or `p[-1]` on the pair `useState`, `useReducer` or `useTransition` returns, read or written. The pair is a tuple of two, so `tsc` refuses each (TS2493, TS2514), and Glyph's index throws a `RangeError` there at run time. A position that is not a literal is not judged, and neither is any hook result when the project's `@types/react` is not version 18 or 19 | Read the element at `0` or `1`, or name both with a destructuring `let`: `let [count, set_count] = useState(0)` |
| E0261 | The effect given to React's `useEffect`, `useLayoutEffect` or `useInsertionEffect` returns something other than nothing or a cleanup `fn() -> void` (G594, D83). React calls what an effect returns as its cleanup, and `tsc` refuses it (TS2345 against `EffectCallback`). The value judged is the one the emitted lambda returns: an unannotated lambda's last expression and every `return`, read through the tail rule the emitter uses. A cleanup that takes a parameter, is `async` or returns a value is refused the same way, and an effect passed by name is judged by the return its signature carries, which for a lambda bound by `let` is what its body returns (D98, G595). A value the checker cannot type, an `async` effect, and any project whose `@types/react` is not version 18 or 19 are not judged | Annotate the effect `-> void` so its last expression runs for effect, or return a cleanup written `fn() -> void { ... }` |
| E0262 | A call of a React hook, or of a Glyph function that calls one, that may not run exactly once per render (G596, D84): inside a `match` arm, a `for`, a `loop`, a lambda, a `defer` or the children of `<if>`, `<else>`, `<case>` or `<for>`, or after a statement in the same body that can return early (a `match` or a loop holding a `return`, or a `?`), in a `component` or a hook. React matches hook calls by their order. A Glyph function is a hook when its body calls one, at any depth and across modules; names decide nothing. A Glyph-only rule: `tsc` does not check it | Call the hook at the top of the component and use its value inside the arm or the lambda; for a list, move the item into a component of its own that calls the hook |
| E0263 | A name written twice in one list (D94): an element's attributes (a control element's included, on a DOM element compared after the `class`/`className` and `on_click`/`onClick` remap, and `children` given as an attribute beside children written between the tags), an object literal's keys, a record type's fields or an interface's members, a parameter list, or a type parameter list. `tsc` refuses each on the emitted TypeScript (TS1117, TS2300) except a control element's attribute, which the emitter drops without a word. A key or an attribute written before a spread whose type declares that field required is written twice too (G645, TS2783), since the spread's value is kept. A key after a spread, a field the spread declares optional, children in a spread, and an object pattern reading a key twice are not refused | Keep one. In a type or a parameter list, rename one if both are meant. Before a spread that sets the key, move the key after the spread or delete it |
| E0264 | An operand of `&&`, `\|\|` or `!`, or the `cond` of an `<if>`, that is not a `bool` (G386, D99): a `number`, a `string`, a `bigint`, a `Nullable`, an `Option`, a record, an array or an unbounded type parameter. JavaScript reads `0` and `""` as false and every object as true, so `n \|\| 5` replaces a real `0`. A JSX child written as `{cond && <el/>}` is refused whatever `cond` is (G442). `tsc` accepts all of these; the rule is Glyph's own. An operand the checker cannot type is not judged. A comparison or `!` is a `bool`, and a `&&` or `\|\|` is one when both operands are (G678); an operand this rule refuses leaves its `&&` or `\|\|` undecided, so the mistake is reported once | Write the test out: `n != 0`, `s != ""`, `b != 0n`. Give a `Nullable` a default with `??`, and `match` on an `Option`. In JSX, write `<if cond={...}>` with a `bool` condition |
| E0265 | A member read, an index or a call on a value whose type is `unknown` (G381, D65): the written `unknown`, a second name of it, a slot or field declared `unknown`, or `json.parse(text)` with no type argument. An index or a call on a value of one of the enclosing body's own type parameters whose bound declares nothing (no bound, a bound of `unknown`, or another such parameter) is the same use (G679, D58), as `tsc` reads that parameter as `unknown` (TS7053, TS2349); a member read on one is E0210 (G504). A `match` arm that reads such a value by its shape is the same read (G732): a variant head, an array pattern or an object pattern, at the top or nested, one diagnostic per match. `tsc` refuses the same reads (TS18046, TS2571, TS7053, TS2349). A literal arm, an `is` arm, a binding and `else` are accepted. A value the checker has no type for (an npm value, an `extern_ts` or `typeof` type) is not judged | Check the value first: `json.parse<T>(text)` or `T.parse(value)` gives a `Result` whose `Ok` holds a `T`, and a `match` arm with an `is` pattern narrows the value inside the arm |
| E0266 | A body that can end without the value its callable declares (G424, D4): a `fn` or lambda with a written return other than `void`, or a `component`, whose last statement is a `let`, a `mut`, a `for`, a `defer` or a `loop` a `break` leaves, or whose body is empty, with no `return` on that path. `tsc` refuses the same body (TS2355, TS2366). A `-> never` body that can reach its end is refused too (TS2534). A path ends at a `return`, a `match` all of whose arms end, a `loop` with no `break`, or a `-> never` call written as a statement whose callee carries a written type, so a `-> never` lambda bound by an unannotated `let` does not end one (G681) | End the body with the value it returns, or `return` one after the loop or the last statement. For `-> never`, end it in a `-> never` call or a `loop` with no `break` |
| E0267 | The argument of `option.from_optional` is not a read that may be absent (G393, D102): a value that is always present, or a field declared `f?:` whose type is an `Option` or a `Result`. The call takes a plain-dot read of an optional field, or a `?.` chain, and nothing else, because no Glyph type spells a value JavaScript may hold as `undefined`. `tsc` accepts these calls | For a value that is always present, write `Some(x)`. For an optional `Option` field, write `b.o ?? None`, which is the container itself |
| E0268 | A `??` whose left side is never null or undefined, so its default never applies (D103, G432): a primitive, a record, an array, a required field, an index read (D77) or a map read whose key is in its literal set (G372). `Option` and `Result` stay E0236. `unknown`, a type parameter, an untyped value, `Component` and `ReactNode` are not judged. `tsc` accepts the dead default | Remove ` ?? d`: the value is the left side either way. `glyph fix` removes it |
| E0269 | A statement that begins a line with `(` or `[`, is not the last statement of its block, and is neither a call nor an `await` (D104, G806). Such a line starts a new expression, so its value is discarded. Before D104 it continued the line above: `let v = xs` then `[0]` was `xs[0]`. `tsc` reads the same text as one expression | To call or index the line above, put the `(` or `[` on that line. To keep it a separate expression, use its value |
| E0270 | An `==` or `!=` whose operand types are both decided and neither is assignable to the other (G820): two distinct declared records (D49), a record and a `string`, an `Option<int>` and a `string`, `Array<int>` and `Array<string>`, `int` and `string`, or a string literal outside a declared union. `tsc` refuses the primitive cases (TS2367) and never sees the others, which D42 compiles to a runtime helper call. A type parameter with a bound is compared as its bound. A literal union against `string`, `int` against `number`, `unknown`, an untyped value, a type parameter with no bound and a `Nullable<T>` against `T` are not refused. A type with an undecided part is not judged, except a primitive against an `Array`, an `Option`, a `Result` or a tagged union, which is refused whatever its element is and named by its kind. A name for an unannotated `const` holding one string literal keeps that literal type, so `MODE == "zzz"` with `const MODE = "read"` is refused (G438); any other unannotated `const` is compared as `string` or `number`. Where no value is both, the message says the result is always false (or true for `!=`); two declarations of one shape, kept apart by D49 alone, are named as two declared types whose fields `==` would compare at run time (G826) | Compare values of one type: read the field (`a.value == b`) or make the other side the same type |
| E0271 | A statement that is a bare name or a member read rooted at a name, is not the last statement of its block, and is not a call (warning, G807). It computes nothing and does nothing; most often it is a call missing its `()`. A block's last statement is its value, and a call, an `await`, a JSX element and a read through a call (`g().x`) are not reported | Call it (`save()`), use the value (`let v = o.field`), or remove the line |
| E0272 | An ordering (`<`, `<=`, `>`, `>=`) whose operand types are both decided and are not two numbers (`number`, `int` or `bigint`, in any mix, as D38 allows) or two strings (G823). A string-literal union orders as a `string`, and a second name or `where` refinement as its base. Refused: a record, a tagged union, an `Option`, a `Nullable`, a `bool`, an array or an inline union on either side, and two primitives of different kinds. `tsc` refuses a `string` against a number (TS2365) and accepts two records of one type, which JavaScript orders by their text, so they always compare equal. `unknown`, an untyped value, a type parameter and `never` are not judged | Order two values of one kind: read the field that orders them (`x.ms < y.ms`) or convert one side |
| E0273 | A use of the prelude `todo(note)` (D105): an unfinished arm or value, as `glyph refactor` leaves it. Always an error, never a warning, in `glyph check`, `glyph build` and `glyph_verify`, so a program holding one never builds. Its `next` is the `glyph_symbol` query for the declared payload type of the variant whose arm it is, when there is one | Replace the `todo(...)` call with the value this case needs |
| E0274 | A `match` arm that can never match the scrutinee, whose type is decided (G729, D9): a literal arm no value of the type is ever equal to, by the rule E0270 applies to `==` (`"a"` over a record or an array, `1` over a `string`, `true` over a string-literal union), or a variant head over a scrutinee that is not a tagged union (`Circle(k)` over a record, an array or a primitive), or an array pattern over a scrutinee that is not an array (`[]` over a record, an interface, a tagged union, an `Option`, a `Result`, a `number`, a `bool` or a `string`, G894, G900). `tsc` refuses the same arms (TS2678, TS2559, and TS2339 on the emitted `.tag` or `.length` read), apart from a variant head over a record that has `tag` and `value` fields and an array pattern over a `string`, a string-literal union or a record with a `length` field, which Glyph alone refuses. An array pattern over a function or a `Record<K, V>` map is not judged. The same rule judges a pattern inside an arm against the value it is matched against: a payload's pattern (`Circle("a")` over `Circle(number)`, `Some("a")` over `Option<number>`) and a record field's pattern (`{ name: 1, n }` over `name: string`), which `tsc` refuses as TS2678 or TS2367. A `Nullable<T>` is judged as `T` or null (D45) by a literal arm, and a variant head or an array pattern over a `Nullable`, at the top or below a payload (`Some(Circle(k))` over `Option<Nullable<Shape>>`), is refused whatever the other arms are, with "a `Nullable` cannot be matched by variant; use `??` or `nullable.to_option(x)` and match the `Option`" (G911): D45 has no `match` on a `Nullable`, and the emitted test reads the tag or the length before any arm, so a null throws (TS18047); its `next` lists what `std/nullable` exports. A string literal outside a string-literal union stays E0220. A type parameter with a bound is judged as its bound. An `Array`, `Option`, `Result` or tagged union is judged whatever its element is, and named by its kind. `unknown`, an untyped value, `tsc`'s `any` (a type whose body is `extern_ts("any")`), a type parameter with no bound, a record with an undecided field and `{}` are not judged. Its `next` is the `glyph_symbol` query for the scrutinee's type, when that type is a declaration | Write arms of the scrutinee's own type, or match the part of the value the arm is about |
| E0275 | A `match` arm that can never run, because the arms above it match every value it matches between them, and no one of them does on its own (warning, D9). Read with the matrix that proves coverage (G891), at every depth, and only where no refutable pattern above the arm was read as a wildcard. An arm one earlier arm covers is E0305, and one after a catch-all is E0216, both errors | Delete the arm, or move it above the arms that take its values |
| E0276 | A constant `regex.Pattern` that does not compile (G409): the pattern of a `std/regex` function, or any parameter, `let`, `const` or `return` declared `regex.Pattern`, is constant and is refused by the grammar `new RegExp` reads with no `u` flag, so the call would throw a `SyntaxError`. The message names the fault and its position. A `regex.escape(s)` piece is read for every text, the empty one included; a `regex.Pattern` made elsewhere joined with more text is refused unless it stands alone in `(?:...)` in a pattern with no named group and no `\k`. Where engines differ the check follows Node 18 to 22, which throw on `(?i:...)` and on a group name used twice; they are accepted once Glyph's minimum Node version supports them. `tsc` accepts all of these | Fix the pattern as the help says (close the group, escape the character with `\`); wrap a `regex.Pattern` made elsewhere in `(?:...)`, or build the whole pattern from constants in one place; a pattern decided at run time goes through `regex.from_trusted`, which answers `Err` instead of throwing |
| E0278 | A type declaration whose body reaches it again through second names and generic aliases alone (G924): two aliases that only name each other (`type A<T> = B<T>` beside `type B<T> = A<T>`), an alias of itself, or an alias applied to itself (`type F = Option<F>`, `Result<F, E>`, `Record<string, F>`, or a declared generic type such as `Box<F>`). It is reported at the declaration, as `tsc` refuses it there (TS2456): resolving the body needs the alias first. Recursion through a constructor is accepted, since `tsc` defers it: an array's element (`type T = Array<T>`, `Option<Array<T>>`), a record's field, a tagged union's payload and a function type. The path back may go through another module (G933), and each module's declaration is reported in that module; a recursive `Nullable` argument is E0227 | Put a constructor on the path back: a record (`{ kids: Array<T> }`), a tagged union's variant, a function type or an `Array` |
| E0279 | A `number` where an `int` is declared that the checker cannot show is whole (warning, G947, D31): a `return`, a `let` or `const` annotation, an argument, a `mut` target, a field or an element; a `number` inside a value where the declared `Array`, `Option`, `Result` or `Nullable` holds an `int`, the payload of `Some`, `Ok` or `Err` judged where it is written; and a function whose parameter is `int` given where its callers pass a `number`. Accepted with no warning: an `int` (every standard function that always answers a whole number returns one), an integer literal, `+`, `-` and `*` of such values, a unary `-` of one, `math.floor`, `math.ceil`, `math.trunc` and `math.round`, and a `match` each of whose values is one of these. `tsc` has no `int`, so the warning is Glyph's own | Write `math.trunc(n)` or `math.round(n)`, or declare the source `int` |
| E0280 | `rng.int(lo, hi)` on a `random.Rng` with both bounds written as integer literals and no whole number in `[lo, hi)` (G966): `int(3, 3)`, `int(5, 1)`. The call would throw a `RangeError` when it runs (G943). A bound that is not a literal is not judged; a fractional one is E0211, since the bounds are `int`s. `tsc` accepts these | Write the lower bound first and a higher upper bound: `int(3, 4)` draws `3`, `int(1, 5)` draws 1 to 4 |
| E0277 | An operand of an arithmetic, bitwise or shift operator (`+`, `-`, `*`, `/`, `%`, `\|`, `^`, `&`, `<<`, `>>`, `>>>`) whose type is decided and is not a number (`number`, `int` or `bigint`), read through second names and `where` refinements (G756). `+` with a string on either side concatenates and is not judged here (E0237 judges the other side). Refused: a `string` or string-literal union outside such a `+`, a `bool`, a record, a tagged union, an `Option`, a `Nullable`, an array, a function, `void` and `unknown`. `tsc` refuses each (TS2362, TS2363, TS2365, TS18046, TS18047). A `bigint` beside a `number` is E0258. An untyped value, a type parameter, an inline union of primitives, an `extern_ts` or `typeof` body and `never` are not judged, and `+` beside one is not judged | Give the operator numbers: read the field that holds one, convert with `number.parse` or `string.from`, or narrow an `unknown` or a `Nullable` first |
| E0300 | Either a construct the v1 TypeScript emitter does not handle yet, or a `where` refinement (D39) whose base resolves, by any spelling, to a string-literal union, a single string literal, a record or a tagged union: a `where` refines only `string`, `int`, `number`, `bool` and `bigint`. The refusal names the declaration, its base as written, the members a literal base resolves to and the predicate | Use a supported form. For a refined literal union, declare the members you mean as a union of their own; for a record, put the `where` on the field it constrains |
| E0301 | An `<else>` that is not the immediate sibling of its `<if>` (D6) | Move the `<else>` next to its `<if>` |
| E0302 | `?` in an arm of a `match` nested inside a larger expression (bind the match first) | Bind the match first (`let x = match ...`), then use `?` |
| E0303 | `?` in a position with nothing to hoist the unwrap into, such as a `match` scrutinee (bind the operand first) | Bind the operand first (`let r = f(x)?`), then use `r` |
| E0304 | `parse`/`is`/`schema` on a record holding a field whose type has no runtime check (a host handle, an `extern_ts` type, a generic tagged union), and `json.parse<T>` for such a `T`, which validates through `T.schema`; declaring the record is fine. Judged by the declaring module, so the use is refused from a module that imports the record too. Also `json.parse<T>` for any `T` with no runtime check: a type parameter, an `extern_ts` type, a package type, an interface, `Result`, a generic tagged union, or an `Option`, `Nullable` or `Record` of one; and an alias from another module whose body names a type that module keeps private, or a `std` or package type (a name it imports from another project module is followed there), and any use of a generic record (`json.parse<Page<User>>`, `Page.parse<User>(v)`, a field typed `Page<User>`, an alias applying it) with a field of its own that has no runtime check, its type parameters counted as checked (a generic imported from another module is judged by its declaring module's own walk, as an imported record is, so a field typed by a record that module keeps private is followed into that record and refused only for a field it cannot check). A tagged union's variant payloads are walked like a record's fields, so `parse`/`is`/`schema` on `U = A({ h: H }) \| B`, `json.parse<U>` and a field typed `U` are refused naming the variant and the field. The type argument of a generic descriptor call is walked the same way, so `Page.parse<U>(v)` and `Page.parse<Doc>(v)` are refused naming the argument's field, however `Page` and the argument are imported. An `is T` pattern in a `match` arm or a `<case>` is judged by the walk `T.is` uses, so `is Doc`, `is U`, `is Array<Doc>`, `is Box<int>` and `is Page<U>` are refused where `Doc.is(v)` or `Page.parse<U>(v)` is. `is Array<X>` and `is Record<K, V>` check every element or value with `X`'s or `V`'s check, so one whose part type has no runtime check (`is Array<H>`, `is Record<string, H>`, and either as an element or a generic's argument) is refused. Every `Record<K, V>` check also checks each key against `K` (a string-literal union's members, every one present; a `where`-refined string's predicate; the spelling of an `int` or `number`), so a key type with no runtime check (`json.parse<Record<H, int>>`) is refused, and so is a generic record with a `Record` field keyed by one of its type parameters applied to anything but `string` (`json.parse<Idx<Tier>>`), whose passed checker cannot see that every member is present. Inside a generic `fn` or `component`, a check naming one of its type parameters, bare or as a part, is refused: `is T`, `is Array<T>`, `json.parse<T>`, `json.parse<Array<T>>`, `Box.parse<T>(v)`, `T.parse(v)`, `T.is(v)` and `T.schema`. The name is read by scope, so a module-level type of the same name does not stand in for the parameter. The `is` pattern forms are reported by the typechecker, every one in a file in one run, with the arm's name left untyped; the rest by the emitter. The note names the cause. A container of `unknown` (`Array<unknown>`, `Record<string, unknown>`) is checked by its shape and is not this error; `json.parse(text)` with no type argument is the unchecked read | Split the wire type from the domain type: parse the checkable fields, then build the record. For a `T` with no check of its own, take a `Schema<T>` and read with `json.parse_with(text, schema)` |
| E0305 | A `match` arm that one earlier arm, other than a catch-all, already matches entirely, so it can never run (D9): the same head with a binding or `_` payload (`Err(e)` then `Err(other)`), or a pattern that takes every value of a later one (`Some(m)` then `Some("x")`). The checker raises it with the usefulness algorithm and names both arms and the earlier one's line; its `next` lists every `match` over the scrutinee's tagged union. The emitter keeps its own refusal of two arms that lower to one `case` label as a defence behind it | Delete the arm, or give the two arms patterns that test different values |
| E0310 | `glyph run` on a module with no `fn main` (it's a library — nothing to run) | Add `fn main`, or `glyph build` it as a library |
| E0400 | An `@example` compared unequal, or threw while it was evaluated | Fix the code if the example states what you meant, or the example if it does not |
| E0401 | A fenced block tagged `glyph @run` in a `@doc` comment threw | Fix the function or the block; drop `@run` from a block that is only illustration |
| E0402 | The text after `@example` does not parse as a Glyph expression | Write it as one expression, usually `call(args) == expected` |
| E0403 | The copy of the project carrying the `@example` and `@doc @run` tests did not compile, so no test ran | Each diagnostic that follows points at the annotation or `@run` line; under `--agent` it is a `compile` failure with a `range` in the source file. The two sides of an example usually disagree on type |
| E0404 | The tests could not all run: `tsx` is not on `PATH`, the harness could not start, or it exited without a result for every test (`N example(s) not run`) | Install `tsx`, or fix what stopped the harness (often a module it could not load); `--no-test` skips the tests |
| E0405 | An `@example`, or a `@doc` with a `glyph @run` block, written inside a `///` comment, so it is a comment and never runs (warning; D14, G885) | Drop the `///` so the line is an `@example` annotation above the declaration; `glyph fix` writes it |
| E0500 | A comment sits where the canonical layout has no place for it (inside an index, a unary or `await` operand, a type annotation, a pattern, or after a call in the middle of a member chain), so `glyph fmt` refuses the file and leaves it unchanged (warning; D14) | Move the comment where the help says, usually above the statement |

### A diagnostic in the self-correction loop

`glyph build --json` and `glyph check --json` give you the machine-readable
version an agent can act on directly, and the `glyph_diagnostics` MCP tool
answers with the same object from the same Rust type. A program that forgets a
`match` arm over a union declared in `orders`:

```
$ glyph check --json --no-tsc
{
  "ok": false,
  "errors": 1,
  "diagnostics": [
    {
      "code": "E0200",
      "severity": "error",
      "stage": "typecheck",
      "message": "non-exhaustive match on `OrderStatus`: missing variants `Paid`, `Cancelled`",
      "help": "Add an arm for each missing variant.",
      "note": "Tagged unions are sealed (D9): adding a variant forces every match to be updated. A `_`/`else` catch-all is allowed but forfeits that guarantee.",
      "file": "main.glyph",
      "module": "main",
      "range": {
        "start": { "line": 6, "col": 10, "offset": 119 },
        "end": { "line": 8, "col": 4, "offset": 158 }
      },
      "entity": "main::describe",
      "cause": "orders::OrderStatus",
      "expected": null,
      "actual": null,
      "alternatives": null,
      "alternatives_kind": null,
      "related": ["Pending", "Paid", "Cancelled"],
      "union": {
        "kind": "declaration",
        "module": "orders",
        "name": "OrderStatus",
        "declaration": "orders::OrderStatus"
      },
      "missing_fields": null,
      "missing_variants": ["Paid", "Cancelled"],
      "explain": {
        "command": "glyph --explain E0200",
        "docs": "https://github.com/chadetov/glyph/blob/main/docs/error-codes.md#e0200"
      },
      "next": {
        "command": "glyph query variants --path orders.glyph --name OrderStatus",
        "tool": "glyph_variants",
        "arguments": { "path": "orders.glyph", "name": "OrderStatus" },
        "lists": "every `match` over `OrderStatus` and the variants each one names"
      }
    }
  ]
}
```

Read `code` + `help`, add the missing arm, rebuild. That is the loop the design
is built for, and the fields beside them are there so the next step needs no
second call:

- `file` is a path under the root the module keys are counted from, so you can
  open it. `module` is the key `glyph_symbol`, `glyph_variants` and
  `glyph_impact` take.
- `entity` is the declaration the diagnostic sits in. `cause` is the symbol at
  fault, which is a different thing: for `o.totl` inside `fn main`, `entity` is
  `main::main` and `cause` is `orders::Order`.
- `expected` and `actual` are the two types, as the checker displays them, on
  every code that compares two (E0203, E0204, E0211).
- `alternatives` is what may legally stand where the wrong thing stands, when
  the compiler holds a finite list: a record's own fields against a field typo,
  an array's, a string's or a number's members against a member typo, a
  union's variants against a mismatch, a module's exports against an unknown
  import, the did-you-mean a mistyped pattern head gets.
- `alternatives_kind` says which of those five it is: `fields`, `members`,
  `variants`, `literals` or `exports`. The names alone do not say, because
  `Paid` and `read` are both bare identifiers on the wire and writing the first
  means constructing a variant while writing the second means `"read"`. A
  record's `fields` have a declaration you can add one to; an array's
  `members` do not. The compiler sets the kind where it builds the list, so it
  is right for a union written inline as well as for one with a name. It is
  null exactly when `alternatives` is.
- `related` is the union's whole variant list on a non-exhaustive match;
  `missing_variants` is the gap inside it.
- `missing_fields` lists the required fields a record literal or a component
  element left out, on the E0204 or E0211 that refused it, in the declared
  record's order. A field declared with `?` is never listed.
- `explain` says where the code's own explanation is. `glyph --explain E0200
  --json` returns it as data, with the compiled counter-example that draws it.
- `next` is the query that lists the other sites the repair has to look at,
  as a command and as the MCP tool and arguments: every `match` over the union
  for an E0200, every caller of the function whose parameter refused an
  argument for an E0211, the record's fields for an E0210, the module's
  exports for an E0105. Run it before editing, so the fix covers every site
  at once. The terminal prints the same query as a `next:` line in the note.
  `null` when the repair stays at the site.

Every one of these keys is always present. A fact the compiler does not hold
arrives as an explicit `null`, never as a missing key, so absence has one
spelling on every code and on both surfaces.

### `glyph check --agent`: the same object, plus what the next edit needs

`--agent` prints the `--json` object with two more keys on every diagnostic, so
the edit that answers a diagnostic needs no second call.

`constraints` are the invariants an edit repairing this diagnostic has to keep.
They are not the repair. Each one is something the compiler already enforces,
written out so the edit that satisfies the diagnostic does not break the
guarantee the diagnostic existed to protect. For the `E0200` above:

```json
"constraints": [
  "preserve exhaustiveness: this match must name every case of `OrderStatus`, so add one arm for each of `Paid`, `Cancelled`.",
  "do not add an `else` arm: `OrderStatus` is declared in this project, and a catch-all forfeits the guarantee that adding a variant to it later forces this match to be updated (D9)."
]
```

`E0204` and `E0211` say not to cast, and name the type the position requires.
`E0210` says the record's fields are closed and lists them. `E0206` and the
other `owned` codes say to keep the consume. A code the compiler holds no such
invariant for gets an empty list rather than a sentence written to fill it.

`symbols` is the `glyph_symbol` answer for every symbol the diagnostic names:
the declaration at fault (`cause`), the declaration it sits in (`entity`), and
the types in `expected`/`actual` when they name a declaration. For the `E0200`
above, `symbols` carries `orders::OrderStatus` with each variant's name,
payload and construction syntax, which is what a pattern has to match. A symbol
the tool refuses is listed in `symbols_absent` with the tool's own reason, so
"we did not look" and "we looked and it is not there" stay distinguishable.

### `glyph fix`: the repairs the compiler fully determines

`glyph fix [path]` writes only what the compiler settles on its own:

- unused imports are dropped, whole or name by name (`E0106`);
- an arm head that is not a variant takes the checker's suggestion (`E0220`),
  and only when that variant is one the match is actually missing;
- a field the record does not declare takes the one declared field a character
  away from it (`E0210`).
- a `??` whose left side is never null or undefined loses its default, so
  `k ?? 0` on a `number` becomes `k` (`E0268`).

Nothing here guesses. A rule that cannot settle the answer says so and why, on
the same output as what it applied: a union no project declares has no payload
shapes to write patterns from, two fields a character away from the typo are
two, not one. An arm head whose suggested variant is already handled by a
catch-all arm is left alone, and the decline names that arm as the checker
recorded it (`_`, `else`, or a lowercase binding, never a lowercase variant).
A non-exhaustive match (`E0200`) is reported and never
repaired: the compiler knows the missing cases and their patterns, not what the
program should do in them. Write the arms from `missing_variants` and the
variants' `construct` in `glyph check --agent`.

## Recipes by task (copy, adapt)

- **read a file:** `import std/fs` then `match fs.read_text(path) { Ok(t) => ..., Err(e) => ... }`
- **parse untrusted JSON to a type:** `let v = json.parse(body)?` then `T.parse(v)` (validates structure and leaf values)
- **HTTP GET + decode:** `import std/fetch`; `let r = await fetch.get(url).map_err(fn(e) { e.message })?` then `T.parse(r.body)`. Works in a page and under node
- **serve HTTP:** `import std/http { listen, text, Request, Response }` and `import std/net`; `await listen("127.0.0.1", 8080, handler)` is `Ok(server)` once the port is bound (`net.port(server)`, `net.stop(server)`), and the handler returns `Result<Response, string>` via `Ok(text(200, "..."))`. `glyph init --template web` writes this program
- **branch:** `match x { A => ..., B => ..., }` (no `if`; every case, trailing comma)
- **fail:** return `Result<T, E>`; propagate with `?`, recover with `match`
- **share state:** module-level `const s = store.create(init)`; `mut s.update(fn(v) { ... })`
- **run concurrently:** `await task.all([fn() { a() }, fn() { b() }])`
- **await every async call:** a call to an `async fn` is a pending value until it is awaited; `save(1)` alone, `let _ = save(1)` and `let n: number = load()` are E0238. Write `await save(1)`; in a sync callback, `task.detach(async fn() -> void { await save(1) })`. An `async fn` passed where `fn(...) -> void` is declared (`ids.forEach(save)`, `timers.every(200, async fn() { ... })`) is E0211: await each call in a loop, or pass a sync callback that calls `task.detach`
- **bounded concurrency:** `await task.pool(4, tasks)` runs the thunks with at most 4 in flight (fail-fast); `task.pool_settled(4, tasks)` keeps going past a failure
- **regex:** `regex.matches(pat, text)`, `regex.find_all(pat, text)`, `regex.captures_all(pat, text)` for the groups of every match; `pat` is a constant or `regex.escape(text)`, and a pattern decided at run time is `regex.from_trusted` with `regex.matches_with`
- **walk a directory:** `let names = fs.read_dir(dir)?` for entry names, `fs.is_dir(path.join([dir, name]))` to recurse, `let info = fs.stat(p)?` for size/mtime
- **hash / uuid:** `crypto.sha256(s)`, `crypto.random_uuid()`
- **binary data:** `import std/bytes`; `fs.read_bytes(p)?` for a file that is not text, `bytes.from_base64(s)?` / `bytes.to_hex(b)` to cross to text
- **HMAC over real octets:** `crypto.hmac_sha256_bytes(key, msg)` (the string form loses any byte that is not valid UTF-8); compare with `crypto.timing_safe_equal`
- **paths:** `path.join(["a", "b"])`, `path.extname(p)`
- **cleanup:** `defer handle.close()` (runs on every exit path)
- **generic bound:** `interface Named { fn name() -> string }` then `fn f<T: Named>(x: T)`
- **async interface member:** a property, `interface Store { load: async fn(id: string) -> int }`; `async fn load(...)` inside an interface is E0002
- **hide a helper:** omit `pub` (module-private by default); `pub` to export

## Where to go deeper

- Five-minute tour: https://github.com/chadetov/glyph/blob/main/docs/guide/tour.md
- For TypeScript developers (deltas + gotchas): https://github.com/chadetov/glyph/blob/main/docs/guide/for-typescript-developers.md
- Tutorial (a todo CLI): https://github.com/chadetov/glyph/blob/main/docs/guide/tutorial.md
- Full standard-library reference: https://github.com/chadetov/glyph/blob/main/docs/reference/stdlib.md
- Language spec: https://github.com/chadetov/glyph/blob/main/docs/language/spec.md
- Error codes and fixes: https://github.com/chadetov/glyph/blob/main/docs/error-codes.md
- Editor setup: https://github.com/chadetov/glyph/blob/main/docs/guide/editor-setup.md
