# Error codes

Every diagnostic the compiler emits carries a stable code. The code appears in
the rendered error (`[E0200] Error: ...`), and `glyph --explain <code>` prints a
longer explanation with a fix example. `glyph --explain <code> --json` answers
the same thing as data, and adds a wrong program from `tests/negative/` that
draws the code, compiled at the moment you ask, with the diagnostic it actually
produces. The corpus pairs no repaired program with a case, so `corrected` is
null with that as its reason rather than a fix nothing compiles. `glyph build` and `glyph run` report the
same set on the same tree, warnings included; `glyph build --json` gives you the
machine-readable form, and the `glyph_diagnostics` MCP tool answers with that
same structured diagnostic for one file, from the same Rust type, so the two
surfaces cannot carry different fields for one error. Codes are allocated by
compiler phase:

| Range | Phase | Source |
|-------|-------|--------|
| `E000x` | Parser | `glyph-parser` |
| `E01xx` | Resolver (collect / resolve / import) | `glyph-resolver` |
| `E02xx` | Typechecker | `glyph-typechecker` |
| `E03xx` | Emitter | `glyph-emit` |
| `E04xx` | `@example` and `@doc @run` tests | `glyph-cli` |
| `E05xx` | Formatter | `glyph-formatter` |

A code, once allocated, is never reused for a different meaning. When a new
error path is added, allocate the next free code in its phase range, give the
error a `code()` and one-line `help()`, and add an `--explain` entry plus a row
below.

## Catalogue

### Parser — `E000x`

| Code | Meaning |
|------|---------|
| `E0001` | Lexical error (unterminated string, invalid escape, stray character) |
| `E0002` | Expected a different token (Glyph is stricter than TS). A `(` or `[` that begins a line does not call or index the line above (D104), and the help says so; `id<int>` with its `(` on the next line is this code at the `(` (G813) |
| `E0003` | Unexpected token in this position |
| `E0004` | Expected end of file (likely an unbalanced brace) |
| `E0005` | Construct recognized but not implemented |
| `E0006` | `if`/`else` used where Glyph has none (`match` is the only conditional; D3) |
| `E0007` | Range or comparison pattern (`500..599 =>`) in a `match` arm; not in v1 |
| `E0008` | Assignment without `mut` (`x = e` should be `mut x = e`, or `let x = e` for a new binding; D5) |
| `E0009` | Retired. An object pattern's field takes any pattern, so `Full({ color: Black })` matches the field value; the code is no longer emitted |
| `E0010` | A union variant given more than one positional payload field, in a declaration (`Node(Color, Tree, int)`) or in a match arm's pattern (`Node(c, k)`); a variant carries one payload, and a multi-field payload is a record (D8) |
| `E0011` | A construct nested past the parser's 64-level limit. Recursive descent spends stack per level, so without the limit a deep enough file aborts the process with a stack overflow instead of reporting anything. A level is one construct the parser descends into, counted once however it is spelled: parentheses around an operand are that operand's level, not a second one, so `-(x)` nests as deep as `-x` |
| `E0012` | What JSX text cannot hold: `}` or `>`, which would close an `{expression}` or a tag that is not open; `//`, which Glyph reads as a comment elsewhere and TSX reads as text; or an HTML entity (`&amp;`, `&#38;`, any `&` name or number `;`), which TSX decodes and Glyph does not (D6). Any other character between a tag and the next `{` or `<` is text, a lone `&` included |
| `E0013` | A statement that begins on the line where the statement before it ended, inside a block (`let a = 1 let b = 2`, `let s = "a" "b"`, `return x as User`, `return h() { k: 2 }`). Glyph has no `;`, and a statement ends where its expression stops (D1), so what follows on the line would be a separate statement and not part of the value. There is no `as` cast, and no `TypeName { ... }` construction form. Since 0.1.229 the same holds at the top level (G379): a `fn`, `type`, `const`, `component`, `interface`, `import` or annotation that begins on the line where the item before it ended, or on the line of the `module` header (`pub fn a() -> int { return 1 } pub fn b() -> int { return 2 }`, `type A = int type B = string`, `module main pub fn f() -> int { return 1 }`), and the help names both items. An `import` or a `module` header followed by an item on its line was E0002 before 0.1.229 |
| `E0269` | A statement that begins a line with `(` or `[`, is not the last statement of its block, and is neither a call nor an `await` (D104, G806). Such a line starts a new expression, so its value is discarded. Before D104 it continued the line above: `let v = xs` then `[0]` was `xs[0]`. `tsc` reads the same text as one expression |

### Resolver — `E01xx`

| Code | Meaning |
|------|---------|
| `E0100` | Duplicate top-level name |
| `E0101` | Relative import (`./`, `../`; D15). A module is named from the source root, with no package prefix: `std/io` for the stdlib, `helper` for a sibling file, `queries/report` for a file in a subdirectory. Two stages raise it: the parser, at a leading `./` or `../`, under the `parse` stage tag, and the resolver, at a `.` or `..` segment deeper in a path, under `collect`. Both carry the same help |
| `E0102` | Barrel file: only imports, no declarations (D15) |
| `E0103` | Unresolved name, a generic bound included |
| `E0104` | Unresolved import: a local import naming no module under the project root. A local import path resolves from the project root, the nearest directory holding a `package.json` with a `"glyph"` key, else the directory passed to `glyph build`/`glyph run` (D15/D41), not from the importing file's directory. When a file with that name exists elsewhere under the root the message says where, and when it belongs to a different project the message says that instead. A `std/` path the standard library does not carry (`import std/zzznope`) is this error too, naming the nearest real module |
| `E0105` | Name not exported by the imported module (reported for a named import, `import lib { Secret }`, and for a name written through a namespace import, `import lib` plus either a `lib.Secret` annotation or a `lib.secret()` call) |
| `E0106` | Unused import (warning) |
| `E0107` | Unused variable binding (warning) |
| `E0108` | Unreachable code after `return`/`break`/`continue` (warning) |
| `E0109` | A TypeScript reserved word (`class`, `new`, `switch`, `eval`, ...) used as a declaration, parameter, or binding name |
| `E0110` | A top-level declaration whose name shadows a name the emitted module depends on (`Array`, or a prelude name such as `number`, `par`, `print`, `string`), or a declaration or binding whose name begins with `__`, the compiler's prefix |
| `E0111` | `type Key = string \| number`: bare primitive names on the right of `\|` declare tagged-union variants, not a union of those types |
| `E0112` | A module with no `pub` declaration, no `main`, and no `import` anywhere in the project naming it: nothing in it is reachable (warning) |
| `E0113` | A `module` line starting with `std` or `extern`: both prefixes are the compiler's own (D15), so nothing can import this file |
| `E0114` | A circular bound: type parameters bounding each other back to the start (`<T: U, U: T>`, `<T: T>`) |
| `E0115` | A banned import: the project's `package.json` bans this path in `glyph.banned_imports` (D74), and this module is neither the replacement `use` names nor one `allow_in` lists. A key bans its own path and every path under it (`axios` bans `axios/lib/core`, not `axios-retry`). The same specifier quoted inside an `extern_ts` body is this error too. When the package is also not installed, this is reported instead of E0104 |
| `E0116` | A malformed `glyph` key in `package.json`, reported at the key or value with its JSON path: an unknown key or ban field (the key is a closed schema, so a typo cannot switch a setting off), a non-string `src`, a ban key that is not an import path, a `use` that names no module (or is itself banned), or an `allow_in` entry that names no module or directory under the source root |
| `E0271` | A statement that is a bare name or a member read rooted at a name, is not the last statement of its block, and is not a call (warning, G807). It computes nothing and does nothing; most often it is a call missing its `()`. A block's last statement is its value, and a call, an `await`, a JSX element and a read through a call (`g().x`) are not reported |

`E0106`–`E0108` are the lint tier: warnings, not errors. They surface in the
build output but never fail the build or block emission. They run when parse,
symbols, imports and resolution produced no error, whatever the type errors,
so a file with an E0200 still reports its unused binding (since 0.1.142,
G313). A resolve error stops them, because a binding the resolver could not
place would read as unused. `E0107` exempts names
led by `_` (the conventional "intentionally unused" marker). `E0112` is the
same tier, computed project-wide rather than per module: a module written for
a host TypeScript project (the hybrid embedding shape, `glyph build` output
imported directly by a React/Vite app) can have its whole export surface
silently private, and the first tool to notice used to be the host's own
`tsc`, failing TS2459 on every import of the generated file. Mark what the
module exports with `pub`, give it a `fn main`, or import it from another
module in the project. `E0271` (a bare name or member read as a statement,
G807) is the same tier and runs with the per-module lints, though its number
sits in the checker's range beside E0269.

`E0109` is an error: Glyph permits these words as identifiers (they are not
Glyph keywords), but they cannot name a binding in the emitted TypeScript, so
Glyph rejects them at the source instead of letting `tsc` fail on generated
code. Only binding positions are checked; object keys, record fields, and
member access (`{ default: v }`, `x.new`) are unaffected.

`E0110` is the other half of the same problem, and the harder half: these names
are legal TypeScript, so `tsc` accepts the emitted module and the mistake is
silent. A variant named `Error` emits `export function Error(...)` at module
top level, and every `new Error(...)` the compiler emits below it resolves to
the variant instead. The list is in
`crates/glyph-resolver/src/reserved.rs`; the full set is tabulated in
[reserved words](reference/reserved-words.md). `Error`, `Number`, `Object`,
`Promise` and `Issue` were once on it and are free now: a module that takes one
of those names gets the compiler's references routed through a private alias
instead (G63, D95). That alias is why a name beginning with `__` is also
`E0110`: the prefix is the compiler's, and a `type __GlyphResult` of yours
collides with the import the emitted module already writes. `E0111` is the case that reads most like a TypeScript program
and is not one: see the same page.

`E0104` fires when a local import names no module under the project root. Glyph
resolves a local import path from the project root: the nearest directory holding
a `package.json` with a `"glyph"` key, else the directory passed to `glyph build`
(D15/D41). So `import model` from `apps/auth_api/main.glyph` resolves when
`apps/auth_api` carries that marker, or when it is itself the build target.
Without this the import failed silently, the imported type degraded, and what the
user saw was a `E0218` non-exhaustive match on a match that was exhaustive. The
message names the module and, when a `.glyph` file whose module path ends in that
import exists elsewhere under the root, where it actually is.

A project's imports resolve within its own root only (D41). When the file that
would answer to the import belongs to a *different* project in the same tree (a
nested one, an enclosing one, or a sibling), the message says which file it found
and which project holds it, rather than suggesting a spelling fix that cannot
work. That project is named relative to what you asked to build, so the message
is the same on every machine. Reach another project the way TypeScript does, by
package name through npm.

A `std/` import is checked against the modules the compiler carries, so
`import std/zzznope { thing }` is `E0104` under `glyph check --no-tsc`, the build
and the editor alike. The message names the nearest real module when the path is
a typo of one and lists them otherwise. Before 0.1.128 a `std/` path was skipped
like an npm package, so the program passed every Glyph stage and failed only in
`tsc`, with a TS2307 about `./.glyph-runtime/std/zzznope`.

An npm import is not this error. Before reporting, the build collects the module
names it can resolve without a `.glyph` file: every `declare module "X"` in
`<root>/.types/**/*.d.ts` and in the bundled Node shim, plus every package in a
`node_modules` within the project. A name on that list is never reported, so a
declared or installed package is safe even when a local file happens to share its
basename.

When the project has no `node_modules` at all, what the `package.json` files
between the sources and the project root declare decides instead. A name any of
them lists under `dependencies`, `devDependencies`, `peerDependencies` or
`optionalDependencies` is a package waiting on `npm install`, and is not
reported. A name none of them lists cannot be produced by any install, so it is
a local module that does not exist and the build says so without waiting for
`tsc`. With no manifest anywhere the build has no view of either, and reports
only what it can prove: an import some `.glyph` file under the root answers to.

A `module` line may not start with `std` or `extern` (`E0113`). Both name
modules the compiler resolves itself, so an import of such a path reaches the
compiler's module and never the project file that declared it: `import std/io
{ println }` takes the stdlib function, and `import std/io { shout }` reports
the project's own as a name `std/io` does not export. Before this code existed
the declaring file compiled clean and was unreachable, with nothing pointing at
it. The prefix is a whole first segment, so a module called `standard`, or
`app/std`, is not this error, and importing under either prefix is unchanged.

### Typechecker — `E02xx`

| Code | Meaning |
|------|---------|
| `E0200` | Non-exhaustive `match` on a tagged union (yours, a prelude `Result`/`Option`, or a stdlib one such as `fs.ErrorKind`), or a string-literal union (`"free" \| "pro"`, D30) missing a literal. Either kind counts whether it is declared in this module or imported from a sibling. A union that takes type parameters counts the same as its bare form, whether the matching module declares it or imports it, and whether the argument is an open type parameter or a concrete instantiation (`tree.Tree<string>`). A gap below the top counts the same way: a variant head or a literal-union value under a payload, a record field or an array element. The message names the path and a value no arm takes ("missing variants `Blank` in the payload of `Err`; `Err(Blank)` is not matched") |
| `E0201` | `?` used outside a `Result`-returning function |
| `E0202` | `?` applied to a non-`Result` operand |
| `E0203` | `?` error type does not match the function's `E` (no `From` in v1) |
| `E0204` | Type mismatch. Includes a prelude container (`Result`, `Option`, `Array`, `Record`, `Nullable`) where a declared record or union is expected, such as `let user: User = json.parse(body)`, the reverse, a declared record or union where `Array`, `Option` or `Result` is declared (`let r: Result<User, string> = u`), a declared record where a `Record<string, V>` is declared with a required field that is not a `V`, an `@open` record there unless `V` is `unknown`, a record value where a `Record<K, V>` with a string-literal-union `K` is declared whose fields are not exactly the members of `K`, each required and each a `V`, whether it is an object literal, an inline record type or a declared record (`const T: Record<Currency, int> = {}` names the missing `EUR` and `USD`, G775, D30; an object literal with a spread is not judged by this rule yet, G783), an object literal or inline record type with a field that is not a `V` where a `Record<string, V>` is declared, a tagged union where any `Record<K, V>` is declared, a `Record` whose key is not the same key domain as the declared one (`Record<string, V>` against `Record<Tier, V>` in either direction, two literal unions with different members, a refined key against its base, a type parameter against `string`, and `Record<int, V>` against `Record<number, V>` in either direction, D31), a function value against a function type it does not fit, by kind, arity, a parameter or the return, with both signatures printed (`let k: fn(string) -> void = h` with `h: fn(number) -> void`, G491), also where the function type is declared through an alias (`type Handler = fn(number) -> number`) or a `Nullable<fn(...)>` (G773), a generic function's own type parameter against any other type the checker reads, at any depth (`Array<T>` returned where `Array<string>` is declared, D58), an `unknown` where any type but `unknown` is declared, at any depth (`let s: string = u`, `json.parse(text)` with no type argument where `Result<User, Array<Issue>>` is declared, G325), an interface's value where a `string`, `number`, `bool`, string-literal union or `Array` is declared, a parameter bounded by an interface there included (G460), a primitive, string-literal union or `Array` where an interface is declared when it lacks a member the interface requires or has one the relation refuses (`fn n1(s: string) -> HasName { return s }`, G502, D34), and an object pattern matched against a value that is not a record (`Loaded({ users })` where `Loaded` carries an `Array<string>`), in a `match` arm or a JSX `<case>`. An element read by index has its element's type (D77), so `return xs[0]` with `xs: Array<string>` under `-> number` is refused. A value is compared with a declared return whether it is written after `return` or is the last expression of the body (`fn z() -> string { 5 }`), and a `match` standing where a type is declared is compared arm by arm, so the refusal underlines the arm that disagrees (`true => 5` in `return match b { true => 5, false => "x" }` under `-> string`). A value written by `mut` is compared with its place the same way (D5, D66): `mut x = "s"` where `x` holds a `number`, `mut r.n = "x"` on a `number` field, `mut v[0] = 5` on an `Array<string>` and `mut m["k"] = 5` on a `Record<string, string>`, with a note saying where the place's type came from. The key of an index, read or written, is compared with the key type (D79): `m["exec"]` on a `Record<Mode, number>` and `v["a"]` on an `Array<string>`, underlined at the key, with a note naming the key type. A numeric literal whose value is not whole (`1.5`, `-0.5`, `1e-3`) where the type is `int` is refused at every one of these positions, an index key included (`let a: int = 1.5`, `mut r[1.5] = 7` on a `Record<int, int>`), with a note saying an `int` holds only whole numbers (G752, D31); `3.0` and `1e3` are whole and pass, and a `number` value is accepted, as D31 has it. One of the nine stdlib object types D49 lists (`timers.Timer`, `bytes.Bytes`, `time.Duration`, `fetch.Fetch`, `fetch.Response`, `fs.LineReader`, `net.Server`, `net.Socket` and `websocket.Server`) is refused where a `string`, `number`, `bigint` or `bool` is declared, and a primitive where one of them is (`let s: string = t` with `t` a `timers.Timer`, `return text` under `-> bytes.Bytes`, G563). A `??` default its left side does not accept is refused at the default (D103, G432): `n ?? "x"` with `n: Nullable<number>`, `n ?? Some(1)`, `n?.count ?? 0.5` on an `int` field, and `r?.as_of ?? fallback == "x"`, where the help names the brackets `(r?.as_of ?? fallback) == "x"`. A `Nullable<T>` default and a default that may be absent itself are accepted |
| `E0205` | `owned` used on a non-`resource` type (D25) |
| `E0206` | `owned` resource not consumed on every path (D25) |
| `E0207` | `owned` resource used after it was consumed (D25) |
| `E0208` | Non-exhaustive `match` on an array (length not covered), at the top or below it. An arm whose elements test values covers a length only with the arms beside it; when every length is covered and an element is not, the gap gets the element's own code (`E0200` for a variant) |
| `E0209` | Non-exhaustive `match` on a `bool`, at the top or under a payload, a field or an element ("`false` not covered in the payload of `Ok`; `Ok(false)` is not matched") |
| `E0210` | A field a record type does not declare: a field access (`x.rowz`), a JSX attribute naming a field of a component's props record, children written between a component element's tags when its props record declares no `children` (D86), a record pattern naming one (`Loaded({ totl })`) in a `match` arm or a JSX `<case>`, or a key an object literal writes where a record type is declared (`let b: Opt = { name: "b", extra: 1 }`, D57), at a `let`, `const`, `return`, argument, variant payload, `mut`, nested field, array element, `Some`/`Ok`/`Err` argument, `match` arm or lambda return; fields from a spread and a declared `Record<K, V>`, `unknown` or type parameter are not judged. A key a call argument writes is also judged against the parameter with the call's binding put in, where another argument decided it: `pick(r, { name: "a", n: 1, extra: 2, })` with `fn pick<T>(a: T, b: T) -> T` and `r: Rec` names `Rec` (TS2353, G728). Includes a record declared in a sibling module under any import spelling, where the message names that record's own type. The message also names the nearest declared field when one is close enough to be a typo (`did you mean`). Also a member an `Array<T>`, a `string`, a `number`, a `bigint` or a `bool` does not have (`xs.lenght`, `n.toFixd`, `b.to_string()`), checked against the members TypeScript's library gives a JavaScript array, string, number, bigint or boolean; the message names the type and the nearest real member. Also any member read on one of the enclosing function's type parameters whose bound declares nothing (no bound, a bound of `unknown`, or another such parameter): `x.name` and `x.toString()` on `fn f<T>(x: T)` are refused naming `T`, as `tsc` gives that parameter no members (TS2339, D58, G504). Also a variant head, an array pattern or an object pattern that tests a field over a value of such a parameter, at the top, through a `Nullable`, and where a payload or a field is one (`Circle(k)`, `Some(v)`, `[]` or `{ name: "a" }` over `x: T`): its emitted test reads `.tag`, `.length` or the field, which `tsc` refuses (TS2339); one per match, at the first such arm, with the count of the others; an object pattern that only binds keeps E0305 (G893). Also a plain-dot member on the prelude `Option` or `Result`, through any alias: a `Result`'s only members are `map` and `map_err` and an `Option` has none, so `o.name`, `o.tag` and `r.value` are refused (`tag` and `value` are the runtime encoding, D49, not members); the message names the member set. Also any member written with `.` or `?.` on a tagged union the program declares (local, imported, or reached through a second name, a bound or a `Nullable` after `?.`): a tagged union has no members, so `s.radius`, `s.tag`, `s.value` and `s.toString()` are refused, the last three although `tsc` reads them off the emitted object (G731); read the variant with `match`. Also an index on a decided receiver, read or written, reported at the key: a string literal on a record whose fields do not include it (`r["zz"]`, G889), a key typed as a string-literal union with a member that is not a field, a key typed `string` on a record or an interface (a record has no string index; read a field, or use a `Record` map), a key typed `number` on a record or an interface (`r[0]`), a name a `string` does not have or a `string` key on a `string`, and any string key on a tagged union, an `Option` or a `Result` other than a `Result`'s `map` and `map_err` (G899). A field read by index has the field's type |
| `E0211` | Call argument type does not match the parameter type. A JSX attribute on a component element counts: the element passes one props object, so the attribute is checked against the props record's field of that name, and so do children written between its tags, which are its `children` field (D86): one child as the field's value, two or more as an array, checked child by child against an `Array<E>` field; a spread whose type carries a `key` field is refused at the spread, on a component or an intrinsic element, since React warns when a key arrives in spread props and the key it uses then depends on attribute order. A record argument where a `Record<K, V>` is declared is held to E0204's member rule (`take({ EUR: 1 })` into `Record<Currency, int>`, G775). A `Record` argument is held to E0204's key rule (`Record<int, V>` and `Record<number, V>` are two key domains, D31), a non-whole numeric literal where the parameter is `int` is refused (`take(-0.5)`, G752), a `std/record` key argument must be the record's own key type, and `record.remove` on a `Record` keyed by a string-literal union is refused at the record. An argument that binds a bounded type parameter to a type outside its bound is refused at that argument (D72): with `fn label<T: HasName>`, `label(o)` for `o: Other` expects `HasName` and the note names `T`. When the arguments give the parameter candidates with no binding the checker chooses, the first value in a covariant position outside the bound is refused the same way: `g([m, s])` with `fn g<T: Mode>(a: Array<T>) -> T` and `s: string` expects `Mode` at `s` (G728). An async function passed where a sync `fn(...) -> void` is declared (`ids.forEach(save)`, an async lambda given to `timers.every` or a socket handler) is refused too: the slot calls it without waiting, so each call runs on its own and its errors are lost (D40). A function argument is compared with the parameter's function type by arity, by each parameter (what the slot passes must be accepted by the function's own parameter) and by the return, and the message prints both signatures and the first position that differs (G491, G434). A parameter typed by a function-type alias or a `Nullable<fn(...)>` is compared the same way (G773). A `match` written as the argument is compared arm by arm, as under E0204. An `unknown` argument where any type but `unknown` is declared is refused (G325). A built-in method's arguments are checked against the signature TypeScript's library declares, under `mut` as anywhere else, and a rest parameter (`push`, `unshift`, `splice`'s items, `string.concat`) checks each argument against its element type; an array's `xs.concat(..)` takes each argument as an element or an array of elements, and `array.concat(a, b)` takes two arrays of one element type (G307, G521); a `sort` or `toSorted` comparator that takes more than two parameters or returns something other than a `number` is refused (G505, G492). A `ref` on an HTML element must hold the interface `HTMLElementTagNameMap` gives that tag: `<section ref={inputRef}>` is refused (G601, D85). A value of one of the nine stdlib object types D49 lists (`timers.Timer`, `bytes.Bytes`, ...) is refused where a `string`, `number`, `bigint` or `bool` parameter is declared, and a primitive where its type is (`label(t)` with `t` a `timers.Timer` and `label(id: string)`, G563) |
| `E0212` | `mut` reassigns a `const` binding (D20), or writes a field its type declares read-only: the `current` of the `RefObject<T>` that `useRef<T>(initialValue: T \| null)` returns under `@types/react` 18 (G741, D82), which `tsc` refuses as TS2540 |
| `E0213` | Wrong number of call arguments. A Glyph function takes exactly one per parameter; a built-in method or a stdlib function with optional parameters takes a range, and the help names it |
| `E0214` | Component declared with multiple parameters (use a props record) |
| `E0215` | Aliasing an `owned` handle (D25) |
| `E0216` | Unreachable `match` arm after a total pattern (D9) |
| `E0217` | Discarded `Result`. A warning rather than an error: its `Err` is silently ignored. A `Result` an async call has not produced yet (a pending one) is E0238 instead |
| `E0218` | Non-exhaustive `match` on `number`/`string` (no catch-all for the unbounded rest; a bounded string-literal union is E0200 instead, including one imported from another module, and a type whose declaration this compile cannot see is E0232). Literals under a payload, a field or an element need a catch-all at that position the same way ("the payload of `Some`: no arm takes the other strings; `Some("b")` is not matched") |
| `E0219` | `@redact` names a field the type does not have (D24) |
| `E0220` | A `match` arm's PascalCase head is not a variant of the scrutinee's union (a typo or wrong-union variant, escalated with a nearest-variant suggestion instead of being read as a silent binding catch-all; covers the bare `Loadign`, payload `Loadign(x)`, and qualified `Feed.Loadign` shapes, for a union declared in the module and for one reached through a namespace import (`model.Loadign`); D9). Also a literal arm over a string-literal union for a value the union does not hold (`"c"` over `"a" \| "b"`, or `"manuel"` beside `"manual"`), with or without an `else`, for a local, imported or stdlib union (D30) |
| `E0221` | Unknown `@annotation` (D27); the recognized set is `@example`, `@doc`, `@redact`, `@open`, `@pure`, `@public` |
| `E0222` | `await` outside an `async fn` (the innermost enclosing callable decides, so a sync lambda inside an `async fn` is flagged) |
| `E0223` | A `match` arm produces no value while the `match` is used as a value (an empty block, or a block whose tail is a `let`/`mut`/`for`/`loop`) |
| `E0224` | Reading a key out of a `Record<K, V>` map (`m.name` or `m[k]`), where the key may not be there and `V` is not `unknown`. A read is allowed, and typed `V`, where `K` is a literal key (a string-literal union, a single literal or a second name of one) and the key read is one of its members (G372, D77). Elsewhere use `record.get`, which returns `Option<V>` |
| `E0225` | A parameter's field or element (`c.n`, `c[0]`, `m["k"]`, `a[i].n`) is read before an `await`, and a value from that read is written back to it after the `await`, directly or through a `let` derived from it, so a concurrent write in between is lost. A read through `array.get` or `record.get` counts. Inside an `async` lambda, a binding it captures counts as a parameter does. Move the read after the `await` |
| `E0226` | A `match` whose scrutinee has no variant set to count against, where every arm's pattern can fail and no arm is a catch-all, and the checker cannot judge the values: a type it does not resolve, or an optional record field. A record whose declared fields it reads is judged field by field: arms that take every record between them pass, and a gap is reported at the field (`E0200`, `E0209`, `E0218`) |
| `E0227` | `Nullable<T>` where `T` is itself `Nullable` or `Option` (D45). Two states would share one runtime spelling, or a tagged object would sit under a null-tolerant field. Write `Nullable` over the plain type |
| `E0228` | A type's name where a value is expected (`return Order`, `f(Order)`). Glyph has no `TypeName { ... }` construction form: the value is written on its own and the annotation carries the type. The message names the construction the declaration has, so a record lists its fields, a tagged union its variants, a string-literal union its literals. The receiver of a type's own descriptor (`Order.parse`, `Order.is`) is not this error, and `Order { ... }` written on one line is E0013, at parse |
| `E0229` | A component's one parameter is not a record (`component Greeting(name: string)`). React calls a component with the one props object its element builds, so the parameter holds that object whatever it declares: an element with attributes fails `tsc` and `<Greeting />` hands it `{}`. Raised for a primitive, a string-literal union, a tagged union, an `Array`, a `Nullable`, a function type, `unknown` (which gives the component nothing it can read) and a type parameter with no bound; a bounded type parameter and `Record<K, V>` draw nothing |
| `E0230` | A destructuring `let` that might not match (D48). Raised at parse for a pattern that tests the value (a literal, a variant, a constructor, an `is` guard), for `let owned [..]`, an annotated pattern and `const [..]`; raised at check when the length cannot be proved: a written literal of another length, an `Array<T>`, or a value that is not an array. A tuple from an npm library is proved by `tsc` through the emitted `satisfies` |
| `E0231` | `bind={x}` on a JSX `<case>`. A `<case>` takes the pattern a `match` arm takes (D6), so the payload is bound by the pattern: `<case Loaded(items)>` for one value, `<case Loaded({ users })>` for a record payload's fields. The help writes the rewrite for the variant's payload |
| `E0232` | A `match` with literal arms and no catch-all over a named type whose declaration this compile cannot see (a module outside the build, an npm package whose types were not materialized, any sibling import in the one-file playground). It could be a literal union the arms cover or a `string` they cannot, so coverage is undecided and the match is refused. A visible type is checked as usual (E0200, E0218) |
| `E0233` | Wrong number of type arguments: a call (`id<number, bool>(x)` on `fn id<T>`) or a type application (`Box<number, string>` on `type Box<T>`) writes more or fewer type arguments than the declaration has parameters. Raised for every declaration whose parameter list the checker reads: one of this module, a project sibling's, a prelude container, a modeled stdlib function, and a function value holding one of these, a lambda, a field of a function type or an interface method. A `json.parse` value takes none, so `let p = json.parse` then `p<User>(s)` is refused: only the direct call validates. TypeScript's TS2558 and TS2314; `tsc` accepts the `json.parse` value form |
| `E0234` | A method of an `Array<T>`, a `string`, a `number`, a `bigint` or a `bool` read without being called: `let up = s.toUpperCase`, or `xs.map(s.trim)`. The read hands on a bare function, and an ES module is strict, so calling it later runs it with `this` undefined and throws a TypeError. `tsc` accepts the read. A call is never refused (`s.toUpperCase()`, `mut xs.push(x)`), and neither is a data property (`xs.length`). The methods are the ones in the table generated from TypeScript's library, which also types each call's arguments and result (G312). `.bind`, `.call` and `.apply` on the read are refused too: their results are untyped in Glyph, and `tsc` accepts them. A string index naming one of these methods, a `bigint`'s or a `bool`'s, or a member of a `set.Set`, a `store.Store` or a `collections.Deque`, is the same read in a second spelling (G425) and is refused called or not: `xs["push"](4)`, `s["toUpperCase"]()`, `let f = xs["map"]`, `seen["add"](x)`, and a key whose type is a string-literal union with a method among its members. `tsc` accepts all of these, and since 0.1.200 a called one runs as the method, so `xs["push"](4)` changed `xs` with no `mut` (D5). The help writes the dot call, with `mut` for a method that changes its receiver (`mut xs.push(4)`); a key that can name more than one method gets the advice to call each by name. `mut xs["push"](4)` is E0002, whose help names the same statement. On a receiver that is not a name, a field or an index (`mk()["push"](1)`, `o?.xs["push"](1)`), the help is E0240's: bind it with `let` first, then write the `mut` statement on the name. A data property (`xs["length"]`), a numeric name (`v["0"]`), a key of a `Record` map and a record field holding a function (`r["f"](1)`) are not refused. Not judged: a key whose type is an `extern_ts` or `typeof` body, and a `decimal.Decimal` or `sqlite.Db` receiver. A `bool` is judged in both spellings, dot and index, since its members are checked (G431): `let f = b.valueOf` is refused as `b["valueOf"]` is, because calling the bare `valueOf` later throws |
| `E0235` | A value that may be absent stands where a value is needed (D45, D102). Three forms: `n.f` with the plain dot on a `Nullable<R>`, or any index on one (`n["f"]`, `xs[0]`) (the value may be null); the value of a `?.` chain (`n?.f`, `n?.a.b`, `r.inner?.x`); and a plain-dot read of a field declared `f?:` (`u.middle`) or its index spelling (`u["middle"]`), or a chain it starts, unless the field's type is `Component` or React's `ReactNode`, which include `undefined`. A chain or an optional read is used anywhere but the left of `??`, an operand of `==`/`!=`, the argument of `option.from_optional`, the receiver of a further `?.`, or the whole call of a `mut` statement (a binding, an argument, a `return`, a field value, an interpolation, a JSX child or attribute, an operand, a plain-dot read, an index, a call, a `match` scrutinee): that value is `F` or `undefined`, and Glyph has no type for `undefined`. An object pattern that binds an optional field, or matches it with anything but a literal or `_`, is the same error. TypeScript's TS18047 and TS18048; the escaping forms `tsc` accepts (an interpolation, an `unknown` argument, a JSX child) and Glyph does not |
| `E0236` | `?.` or `??` on a value that resolves to an `Option` or a `Result` (G311, G429, D18), through any alias. Neither is ever null or undefined, so `?.` never short-circuits: it reads the member off the tag object. On a `Result` it is also not `?` followed by `.`, and propagates no `Err` (csvql's `bind_agg(...)?.label`). A method called through `?.` (`r?.map(f)`) is refused too. Reported once, where the chain starts. `u ?? 0` never applies its default and is the tag object, which `tsc` accepts; a left side that can itself be missing (a `?.` chain, a field declared `f?:`) is refused unless the default is the container (`b.o ?? None`), which is then typed as it. A type parameter, a `Nullable` and a value the checker does not type are not judged. `tsc` accepts `o?.tag`, `r?.tag`, `r?.value`, `r?.map(..)` and `r?.map_err(..)` |
| `E0237` | A value with no text form converted to text (G385, D54): in a `${}` (in `"..."` or `"""..."""`), as an operand of `+` beside a string, or as the argument of `string.from`. Text-like is an allowlist: `string`, a string-literal union, `number`, `int`, `bigint`, `bool`, an alias or `where` refinement of these, and `never`. A record, tagged union, `Option`, `Result`, `Array`, `Record` map, `Nullable`, `Decimal`, `Bytes`, function, `void`, `unknown` (except at `string.from`, the explicit renderer) or type parameter is refused: these print `[object Object]`, `1,2`, `null`, `undefined` or source code. A value the checker cannot type is not judged. `tsc` accepts all three spellings |
| `E0238` | A pending value nothing waits for (G384, D51): a call to a function the checker knows is async (an `async fn`, an async lambda, an `async fn(...)` value, a stdlib function modeled async) used anywhere but the operand of `await`, the return or tail value of an async function, a named `let` that is read, or an argument to a function with no Glyph signature. A statement (the last one in a block included), `let _ =`, a never-read `let`, a typed `let`, a `match` scrutinee, an operand, a `${}`, a field, an element, a member read, a Glyph-typed argument and a `return` or tail value of a sync function or lambda (with or without a written return type) are refused. A pending `Result` is E0238, not E0217. A call whose callee the checker types `Unknown` is not judged. `tsc` accepts most of these |
| `E0239` | A SQL query built from a run-time value (G387, D52): the `sql` argument of `std/sqlite`'s `exec`, `run`, `query` or `query_one`, or any parameter, `let`, `const` or `return` declared `sqlite.Sql`, holds text that is not a constant string expression. Constant is a literal with no `${}`, a literal whose every `${}` is constant, a `+` of constants, a `match` whose every arm is constant, a module `const` or a `let` no `mut` reassigns whose initializer is constant, or a `sqlite.Sql` value; a name is followed to its initializer, so `let q = "...${name}..."` then `db.query(q, [])` is refused. A constant from another module counts only when declared `sqlite.Sql`. `tsc` accepts all of these: the emitted type is `string` |
| `E0240` | A call that changes its receiver, outside a `mut` statement (G380, D5): `push`, `pop`, `shift`, `unshift`, `splice`, `sort`, `reverse`, `fill` or `copyWithin` on an `Array<T>` (an element read by index included) anywhere but as the whole call of a `mut` statement (a statement, a `return`, a `let` initializer, an argument, an operand, the receiver of another call, an arm value, the last expression of a block whose value is used, a `defer`), or under `mut` on a receiver that is not a place (`mut make().push(1)`, `mut ys.filter(f).sort(cmp)`). A write through an optional field is `mut s.opt?.push(1)`. The same rule covers the stdlib state holders' writing members: `add` and `remove` on a `set.Set`, `set` and `update` on a `store.Store`, `push_back`, `push_front`, `pop_back` and `pop_front` on a `collections.Deque` (G423). An array method on what a `store.Store`'s `get()` returns changes the store and is refused too. A receiver the checker cannot type and a `sqlite.Db` member are not judged. `tsc` accepts all of these |
| `E0241` | `mut` on a call that changes nothing (G380, D5): a method of an `Array<T>`, a `string` or a `number` that leaves its receiver unchanged (`mut xs.concat(ys)`, `mut s.toUpperCase()`), any member of a `decimal.Decimal` (`mut d.add(e)`), a reader of a stdlib `Set`, `Store` or `Deque` (`mut seen.has(x)`, `mut q.len()`), or a function read through a namespace import of a Glyph module (`mut array.push(xs, 1)`, `mut io.println(s)`). Decided from what the name resolves to; an npm namespace, an untyped receiver and a `sqlite.Db` member are not judged |
| `E0242` | A built-in method that answers absence with `undefined` or `null` (G392, D56): `find`, `findLast` or `at` on an `Array<T>`, or `at`, `codePointAt` or `match` on a `string`, in any position, through an index or a `?.` included. Glyph writes a value that may be missing as an `Option`, and these hand back a value Glyph's checker cannot see; `xs.at(-1) ?? 0` passes `tsc` too. `pop` and `shift` are E0240's; a call under `mut` is E0241's; a receiver the checker cannot type is not judged |
| `E0243` | `sort()` or `toSorted()` with no comparator on an `Array<E>` whose elements are not text (G388): `number`, `int`, `bigint`, `bool`, a record, an interface, a tagged union, `Option`, `Nullable`, an array, `unknown`, or a type parameter with no bound. JavaScript's default order compares each element's text, so `[100, 9, 25]` sorts as `100, 25, 9`; `tsc` accepts it. Text (`string`, a string-literal union, a refined `string`, a second name for one, a type parameter bounded by one) is accepted; a bounded type parameter is judged as its bound; a receiver the checker cannot type is not judged |
| `E0244` | A built-in member TypeScript's library marks `@deprecated` (G389). A warning rather than an error: the member runs in every engine and `tsc --strict` accepts it. The 16 are string members: `substr`, `trimLeft`, `trimRight` and the 13 HTML methods (`anchor`, `big`, `blink`, `bold`, `fixed`, `fontcolor`, `fontsize`, `italics`, `link`, `small`, `strike`, `sub`, `sup`), read or called, through `?.` included. The list is read from the pinned TypeScript when the member table is generated. A member of a value the checker cannot type (an npm package's, a node builtin's) is not judged |
| `E0251` | A written type argument does not satisfy the bound of the type parameter it fills (D72): `label<Other>(o)` on `fn label<T: HasName>`, or `Box<Other>` on `type Box<T: HasName>` in any type position (a parameter, a return, a field, an annotation, an alias body, a bound, nested). A bound naming the declaration's own parameters is checked with the arguments put in (`Ranked<Ord>` under `T: Cmp<T>` checks `Ord` against `Cmp<Ord>`). Inside a generic declaration, its own `U` is read through its bound, so `Box<U>` is accepted with `U: HasName` and refused with an unbounded `U`. A binding the arguments infer is E0211 at the argument instead. Not judged: an `extern_ts` or `typeof` bound and a stdlib function's type parameters. A sibling module's `interface` bound is judged by its members, as a local one is (G541). `Record`'s `K` is bounded by the key shape (D30, G372): `Record<bool, int>`, `Record<Doc, int>`, `Record<Nullable<Tier>, int>` and `Record<K, int>` with an unbounded `K` are E0251; a `string`, `int`, `number`, literal-set or refined key passes, and a type parameter bounded by `A \| B` is left to `tsc` (G799). TypeScript's TS2344 |
| `E0258` | An arithmetic, bitwise or shift operator with a `bigint` on one side and a `number` (or `int`) on the other, or `>>>` on a `bigint` (G500, D38). JavaScript throws a TypeError for both and `tsc` refuses both (TS2365). A comparison between the two is legal and is not refused. An operand the checker cannot type is not judged |
| `E0260` | A literal index past the end of a React hook's result (G591, D82): `p[2]`, `p["2"]`, `p[1.5]` or `p[-1]` on the pair `useState`, `useReducer` or `useTransition` returns, read or written. The pair is a tuple of two, so `tsc` refuses each (TS2493, TS2514), and Glyph's index throws a `RangeError` there at run time. A position that is not a literal is not judged, and neither is any hook result when the project's `@types/react` is not version 18 or 19 |
| `E0261` | The effect given to React's `useEffect`, `useLayoutEffect` or `useInsertionEffect` returns something other than nothing or a cleanup `fn() -> void` (G594, D83). React calls what an effect returns as its cleanup, and `tsc` refuses it (TS2345 against `EffectCallback`). The value judged is the one the emitted lambda returns: an unannotated lambda's last expression and every `return`, read through the tail rule the emitter uses. A cleanup that takes a parameter, is `async` or returns a value is refused the same way, and an effect passed by name is judged by the return its signature carries, which for a lambda bound by `let` is what its body returns (D98, G595). A value the checker cannot type, an `async` effect, and any project whose `@types/react` is not version 18 or 19 are not judged |
| `E0262` | A call of a React hook, or of a Glyph function that calls one, that may not run exactly once per render (G596, D84): inside a `match` arm, a `for`, a `loop`, a lambda, a `defer` or the children of `<if>`, `<else>`, `<case>` or `<for>`, or after a statement in the same body that can return early (a `match` or a loop holding a `return`, or a `?`), in a `component` or a hook. React matches hook calls by their order. A Glyph function is a hook when its body calls one, at any depth and across modules; names decide nothing. A Glyph-only rule: `tsc` does not check it |
| `E0263` | A name written twice in one list (D94): an element's attributes (a control element's included, on a DOM element compared after the `class`/`className` and `on_click`/`onClick` remap, and `children` given as an attribute beside children written between the tags), an object literal's keys, a record type's fields or an interface's members, a parameter list, or a type parameter list. `tsc` refuses each on the emitted TypeScript (TS1117, TS2300) except a control element's attribute, which the emitter drops without a word. A key or an attribute written before a spread whose type declares that field required is written twice too (G645, TS2783), since the spread's value is kept. A key after a spread, a field the spread declares optional, children in a spread, and an object pattern reading a key twice are not refused |
| `E0264` | An operand of `&&`, `\|\|` or `!`, or the `cond` of an `<if>`, that is not a `bool` (G386, D99): a `number`, a `string`, a `bigint`, a `Nullable`, an `Option`, a record, an array or an unbounded type parameter. JavaScript reads `0` and `""` as false and every object as true, so `n \|\| 5` replaces a real `0`. A JSX child written as `{cond && <el/>}` is refused whatever `cond` is (G442). `tsc` accepts all of these; the rule is Glyph's own. An operand the checker cannot type is not judged. A comparison or `!` is a `bool`, and a `&&` or `\|\|` is one when both operands are (G678); an operand this rule refuses leaves its `&&` or `\|\|` undecided, so the mistake is reported once |
| `E0265` | A member read, an index or a call on a value whose type is `unknown` (G381, D65): the written `unknown`, a second name of it, a slot or field declared `unknown`, or `json.parse(text)` with no type argument. A `match` arm that reads such a value by its shape is the same read (G732): a variant head, an array pattern or an object pattern, at the top or nested, one diagnostic per match. `tsc` refuses the same reads (TS18046, TS2571). A literal arm, an `is` arm, a binding and `else` are accepted. A value the checker has no type for (an npm value, an `extern_ts` or `typeof` type) is not judged |
| `E0266` | A body that can end without the value its callable declares (G424, D4): a `fn` or lambda with a written return other than `void`, or a `component`, whose last statement is a `let`, a `mut`, a `for`, a `defer` or a `loop` a `break` leaves, or whose body is empty, with no `return` on that path. `tsc` refuses the same body (TS2355, TS2366). A `-> never` body that can reach its end is refused too (TS2534). A path ends at a `return`, a `match` all of whose arms end, a `loop` with no `break`, or a `-> never` call written as a statement |
| `E0267` | The argument of `option.from_optional` is not a read that may be absent (G393, D102): a value that is always present, or a field declared `f?:` whose type is an `Option` or a `Result`. The call takes a plain-dot read of an optional field, or a `?.` chain, and nothing else, because no Glyph type spells a value JavaScript may hold as `undefined`. `tsc` accepts these calls |
| `E0268` | A `??` whose left side is never null or undefined, so its default never applies (D103, G432): a primitive, a record, an array, a required field, an index read (D77) or a map read whose key is in its literal set (G372). `Option` and `Result` stay E0236. `unknown`, a type parameter, an untyped value, `Component` and `ReactNode` are not judged. `tsc` accepts the dead default |
| `E0270` | An `==` or `!=` whose operand types are both decided and neither is assignable to the other (G820): two distinct declared records (D49), a record and a `string`, an `Option<int>` and a `string`, `Array<int>` and `Array<string>`, `int` and `string`, or a string literal outside a declared union. `tsc` refuses the primitive cases (TS2367) and never sees the others, which D42 compiles to a runtime helper call. A type parameter with a bound is compared as its bound. A literal union against `string`, `int` against `number`, `unknown`, an untyped value, a type parameter with no bound and a `Nullable<T>` against `T` are not refused. A type with an undecided part is not judged, except a primitive against an `Array`, an `Option`, a `Result` or a tagged union, which is refused whatever its element is and named by its kind. A name for an unannotated `const` is compared as `string` or `number`. Where no value is both, the message says the result is always false (or true for `!=`); two declarations of one shape, kept apart by D49 alone, are named as two declared types whose fields `==` would compare at run time (G826) |
| `E0272` | An ordering (`<`, `<=`, `>`, `>=`) whose operand types are both decided and are not two numbers (`number`, `int` or `bigint`, in any mix, as D38 allows) or two strings (G823). A string-literal union orders as a `string`, and a second name or `where` refinement as its base. Refused: a record, a tagged union, an `Option`, a `Nullable`, a `bool`, an array or an inline union on either side, and two primitives of different kinds. `tsc` refuses a `string` against a number (TS2365) and accepts two records of one type, which JavaScript orders by their text, so they always compare equal. `unknown`, an untyped value, a type parameter and `never` are not judged |
| `E0273` | A use of the prelude `todo(note)` (D105): an unfinished arm or value, as `glyph refactor` leaves it. Always an error, never a warning, in `glyph check`, `glyph build` and `glyph_verify`, so a program holding one never builds. Its `next` is the `glyph_symbol` query for the declared payload type of the variant whose arm it is, when there is one |
| `E0274` | A `match` arm that can never match the scrutinee, whose type is decided (G729, D9): a literal arm no value of the type is ever equal to, by the rule E0270 applies to `==` (`"a"` over a record or an array, `1` over a `string`, `true` over a string-literal union), or a variant head over a scrutinee that is not a tagged union (`Circle(k)` over a record, an array or a primitive), or an array pattern over a scrutinee that is not an array (`[]` over a record, an interface, a tagged union, an `Option`, a `Result`, a `number`, a `bool` or a `string`, G894, G900). `tsc` refuses the same arms (TS2678, TS2559, and TS2339 on the emitted `.tag` or `.length` read), apart from a variant head over a record that has `tag` and `value` fields and an array pattern over a `string`, a string-literal union or a record with a `length` field, which Glyph alone refuses. An array pattern over a function or a `Record<K, V>` map is not judged. The same rule judges a pattern inside an arm against the value it is matched against: a payload's pattern (`Circle("a")` over `Circle(number)`, `Some("a")` over `Option<number>`) and a record field's pattern (`{ name: 1, n }` over `name: string`), which `tsc` refuses as TS2678 or TS2367. A `Nullable<T>` is judged as `T` or null (D45). A string literal outside a string-literal union stays E0220. A type parameter with a bound is judged as its bound. An `Array`, `Option`, `Result` or tagged union is judged whatever its element is, and named by its kind. `unknown`, an untyped value, `tsc`'s `any` (a type whose body is `extern_ts("any")`), a type parameter with no bound, a record with an undecided field and `{}` are not judged. Its `next` is the `glyph_symbol` query for the scrutinee's type, when that type is a declaration |
| `E0275` | A `match` arm that can never run, because the arms above it match every value it matches between them, and no one of them does on its own (warning, D9). Read with the matrix that proves coverage (G891), at every depth, and only where no refutable pattern above the arm was read as a wildcard. An arm one earlier arm covers is E0305, and one after a catch-all is E0216, both errors |
| `E0305` | A `match` arm that one earlier arm, other than a catch-all, already matches entirely, so it can never run (D9): the same head with a binding or `_` payload (`Err(e)` then `Err(other)`), or a pattern that takes every value of a later one (`Some(m)` then `Some("x")`). The checker raises it with the usefulness algorithm and names both arms and the earlier one's line; its `next` lists every `match` over the scrutinee's tagged union. The emitter keeps its own refusal of two arms that lower to one `case` label as a defence behind it |

### Emitter — `E03xx`

| Code | Meaning |
|------|---------|
| `E0300` | Either a construct the v1 TypeScript emitter does not handle yet, or a `where` refinement (D39) whose base resolves, by any spelling, to a string-literal union, a single string literal, a record or a tagged union: a `where` refines only `string`, `int`, `number`, `bool` and `bigint`. The refusal names the declaration, its base as written, the members a literal base resolves to and the predicate |
| `E0301` | An `<else>` that is not the immediate sibling of its `<if>` (D6) |
| `E0302` | `?` in an arm of a `match` nested inside a larger expression (bind the match first) |
| `E0303` | `?` in a position with nothing to hoist the unwrap into, such as a `match` scrutinee (bind the operand first) |
| `E0304` | `parse`/`is`/`schema` on a record holding a field whose type has no runtime check (a host handle, an `extern_ts` type, a generic tagged union), and `json.parse<T>` for such a `T`, which validates through `T.schema`; declaring the record is fine. Judged by the declaring module, so the use is refused from a module that imports the record too. Also `json.parse<T>` for any `T` with no runtime check: a type parameter, an `extern_ts` type, a package type, an interface, `Result`, a generic tagged union, or an `Option`, `Nullable` or `Record` of one; and an alias from another module whose body names a type that module keeps private, or a `std` or package type (a name it imports from another project module is followed there), and any use of a generic record (`json.parse<Page<User>>`, `Page.parse<User>(v)`, a field typed `Page<User>`, an alias applying it) with a field of its own that has no runtime check, its type parameters counted as checked (a generic imported from another module is judged by its declaring module's own walk, as an imported record is, so a field typed by a record that module keeps private is followed into that record and refused only for a field it cannot check). A tagged union's variant payloads are walked like a record's fields, so `parse`/`is`/`schema` on `U = A({ h: H }) \| B`, `json.parse<U>` and a field typed `U` are refused naming the variant and the field. The type argument of a generic descriptor call is walked the same way, so `Page.parse<U>(v)` and `Page.parse<Doc>(v)` are refused naming the argument's field, however `Page` and the argument are imported. An `is T` pattern in a `match` arm or a `<case>` is judged by the walk `T.is` uses, so `is Doc`, `is U`, `is Array<Doc>`, `is Box<int>` and `is Page<U>` are refused where `Doc.is(v)` or `Page.parse<U>(v)` is. `is Array<X>` and `is Record<K, V>` check every element or value with `X`'s or `V`'s check, so one whose part type has no runtime check (`is Array<H>`, `is Record<string, H>`, and either as an element or a generic's argument) is refused. Every `Record<K, V>` check also checks each key against `K` (a string-literal union's members, every one present; a `where`-refined string's predicate; the spelling of an `int` or `number`), so a key type with no runtime check (`json.parse<Record<H, int>>`) is refused, and so is a generic record with a `Record` field keyed by one of its type parameters applied to anything but `string` (`json.parse<Idx<Tier>>`), whose passed checker cannot see that every member is present. Inside a generic `fn` or `component`, a check naming one of its type parameters, bare or as a part, is refused: `is T`, `is Array<T>`, `json.parse<T>`, `json.parse<Array<T>>`, `Box.parse<T>(v)`, `T.parse(v)`, `T.is(v)` and `T.schema`. The name is read by scope, so a module-level type of the same name does not stand in for the parameter. The `is` pattern forms are reported by the typechecker, every one in a file in one run, with the arm's name left untyped; the rest by the emitter. The note names the cause. A container of `unknown` (`Array<unknown>`, `Record<string, unknown>`) is checked by its shape and is not this error; `json.parse(text)` with no type argument is the unchecked read |
| `E0310` | `glyph run` on a module with no `fn main` (it's a library — nothing to run) |

### Examples — `E04xx`

| Code | Meaning |
|------|---------|
| `E0400` | An `@example` compared unequal, or threw while it was evaluated |
| `E0401` | A fenced block tagged `glyph @run` in a `@doc` comment threw |
| `E0402` | The text after `@example` does not parse as a Glyph expression |
| `E0403` | The copy of the project carrying the `@example` and `@doc @run` tests did not compile, so no test ran |
| `E0404` | The tests could not all run: `tsx` is not on `PATH`, the harness could not start, or it exited without a result for every test (`N example(s) not run`) |
| `E0405` | An `@example`, or a `@doc` with a `glyph @run` block, written inside a `///` comment, so it is a comment and never runs (warning; D14, G885) |

### Formatter — `E05xx`

| Code | Meaning |
|------|---------|
| `E0500` | A comment sits where the canonical layout has no place for it (inside an index, a unary or `await` operand, a type annotation, a pattern, or after a call in the middle of a member chain), so `glyph fmt` refuses the file and leaves it unchanged (warning; D14) |

## The structured shape

`glyph check --json`, `glyph build --json` and the `glyph_diagnostics` MCP tool
answer with one Rust type, so the two surfaces cannot carry different fields for
one error. Every key below is always present. A fact the compiler does not hold
arrives as an explicit `null`, never as a missing key, so absence has one
spelling on every code.

| Field | What it is |
|-------|-----------|
| `code` | The stable code in the catalogue above |
| `severity` | `error` or `warning` |
| `stage` | `parse`, `format`, `collect`, `resolve`, `import`, `lint`, `typecheck`, `emit` or `tsc` |
| `message` | The sentence the compiler wrote, with nothing appended |
| `help` | The one-line fix |
| `note` | The background, when the code has one |
| `file` | The file's path under the root module keys are counted from (`queries/report.glyph`). A `tsc` error that was never mapped onto Glyph source carries the `.ts` path instead |
| `module` | The module key `glyph_symbol`, `glyph_variants` and `glyph_impact` take. `null` for a diagnostic about no Glyph module |
| `range` | `start` and `end`, each a 1-based `line` and `col` with the byte `offset` |
| `entity` | The `module::name` of the declaration the diagnostic sits in |
| `cause` | The `module::name` of the symbol at fault, when it is a declaration other than the enclosing one: the record for `E0210`, the union for `E0200` |
| `expected` | The type this position required, on the codes that compare two types (`E0203`, `E0204`, `E0211`) |
| `actual` | The type found. Answers for one class more than `expected`: a code that names one offending type and states its requirement in prose (`E0202`, `E0205`, `E0304`) has an `actual` and no `expected` |
| `alternatives` | What may legally stand where the wrong thing stands, when the compiler holds a finite list: the record's fields, or an array's, a string's or a number's members, or a `Result`'s (`map`, `map_err`) (`E0210`), the union's variants, or a string-literal union's literals (`E0204`, `E0211`), the module's exports (`E0105`), the did-you-mean (`E0220`) |
| `alternatives_kind` | Which of the five kinds `alternatives` holds: `fields` (a record's), `members` (an array's, a string's or a number's, which no declaration holds), `variants`, `literals` or `exports`; `null` exactly when `alternatives` is |
| `related` | The union's whole variant list, in declaration order (`E0200`) |
| `union` | The union a `match` diagnostic is over: `kind`, `module`, `name`, `declaration` |
| `missing_variants` | The variants the match leaves unmentioned, in declaration order |
| `missing_fields` | The required fields a refused record lacks, in the declared record's order, on an `E0204` or `E0211` whose value is a record literal missing one or a component element missing a required prop. A field declared with `?` is never listed |
| `explain` | `command` (`glyph --explain E0200`, which takes `--json`) and `docs`, the catalogue section for the code. `null` for a `tsc` passthrough code, which has no Glyph documentation |
| `next` | The query that lists the other sites the repair has to look at, when there are some: `command` (the `glyph query` line, with real names and paths), `tool` and `arguments` (the MCP call that answers the same question) and `lists` (what the answer lists). See the table below. `null` on every other diagnostic |

A wrong argument *count* (`E0213`) is not a type comparison: its two numbers stay
in its sentence rather than arriving under `expected` and `actual`, which a
consumer reads as types.

`glyph check --agent` prints the same object with two more keys on every
diagnostic: `constraints`, the invariants an edit repairing it has to keep
(preserve exhaustiveness and do not add an `else` for `E0200`, do not cast for
`E0204` and `E0211`, keep the consume for `E0206` and the other `owned` codes,
the record's fields are closed for `E0210`), and `symbols`, the `glyph_symbol`
description of every symbol the diagnostic names, with `symbols_absent` for the
ones the tool refused and its reason for each.

### The next query

When a repair reaches past the site, the diagnostic names the query that lists
the rest. The terminal prints it as a `next:` line in the note, after the
background note and before the docs pointer, so a diagnostic keeps one `Help:`
line. The language server appends the same line to the message and puts the
object in the diagnostic's `data`.

| Code | When | Query |
|------|------|-------|
| `E0200` | A `match` over a tagged union misses variants | `glyph query variants --path <the union's file> --name <Union>`: every `match` over it. A prelude or stdlib union is asked of the diagnostic's own file |
| `E0211` | An argument refused by the parameter of a project `fn` or `component` (or the props of a component element) | `glyph query impact --entity <module::fn> --change change_signature_type`: every site that depends on the signature, and which break if it changes |
| `E0204` | A returned value refused by the declared return of the enclosing `fn` or `component` | The same `impact` query on that function |
| `E0204`, `E0211` | A value refused by the declared type of a module `const` | `glyph query references --path <the const's file> --name <CONST>`: every read of it |
| `E0210` | A field read a declared record does not have | `glyph query symbol --entity <module::Record>`: its fields and variants |
| `E0105` | A name the module imported from does not export | `glyph query exports --module <module>` |
| `E0103` | A name that resolves to nothing | `glyph query symbols --query <name>`: where a declaration of that name is |
| `E0104` | A local import naming no module | `glyph query map`: every module of the project |

A value refused against a `let` annotation, a `mut` place or a lambda's return
names no query, since no other site depends on that type. Paths are spelled by
each surface: `glyph check` relative to where it ran, the MCP server relative
to its root, the editor as an absolute path.

## What `glyph fix` repairs

Each code below has a repair the compiler settles on its own, and
`glyph fix [path]` writes it:

| Code | What it writes | When it declines |
|------|----------------|------------------|
| `E0106` | Drops the unused import, or the dead names out of a named import list | never; an unused name is unused |
| `E0210` | The one field or member within edit distance one of the wrong name, at a read, a JSX attribute or a key an object literal writes | nothing the type declares is that close, or more than one is; for a literal key, the literal already writes that field |
| `E0220` | The suggestion in `alternatives`, when there is exactly one, written over a variant head | the suggestion is not one of the cases the match is missing |
| `E0405` | Drops the `///` before an `@example`, so the line is the annotation and the example runs | the comment is a `/// @doc` block, which becomes a `@doc` string by hand, or the line is not above a declaration |

`E0200` is not on the list. The compiler knows which cases a match is missing
and the pattern each one takes, but not what the program should do in any of
them, and an arm with a made-up body passes the check and turns the missing
case into a failure at run time. `glyph fix` declines every `E0200` and names
the cases; `glyph check --agent` carries `missing_variants` and each variant's
construction syntax for whoever writes the arms. Every decline is printed with
its reason beside what was applied.
