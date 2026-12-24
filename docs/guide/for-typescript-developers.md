# Glyph for TypeScript developers

The website covers the same ground at https://glyphlang.io/from-typescript/.

You already know 90% of Glyph. It has the same primitive types, the same
function-call syntax, generics with `<>`, `async`/`await`, and JSX. It compiles
to TypeScript you can read.

This page is the other 10%: what is different, and why. Every difference earns
its place against one of the four pillars (verifiability, greppability,
abstraction, diff stability). When a restriction feels annoying, the reason is
in the right-hand column.

## The deltas at a glance

| TypeScript | Glyph | Why |
|---|---|---|
| `if (c) { } else { }` | `match` | One branching construct; every branch is a value, every case is checked |
| `throw` / `try`/`catch` | `Result<T, E>` + `match` / `?` | Errors are values; the type signature tells you what can fail |
| `{ name }` shorthand | `{ name: name }` | The value at every key is visible; no hidden bindings |
| optional trailing comma | required trailing comma | Adding a field is a one-line diff |
| `let`/`const`/`var` + free reassignment | `let` to bind, `mut` to reassign | Mutation is greppable and intentional |
| `enum` / union of string literals | tagged unions (`\| Variant({...})`) | Exhaustive matching with payloads |
| barrel files (`index.ts` re-exports) | full-path imports only | `grep` finds the real definition, not a re-export |
| `any` | (does not exist) | What the type claims is true at runtime |
| `class` / data `interface` | `type` records + tagged unions | One shape syntax; behavior lives in functions |
| `interface` as a constraint | `interface` (structural, for `<T: Bound>`) | A generic can require capability of its parameter |
| structural `type` aliases | a declared record is its own type (D49); only an `interface` is structural (D34) | A value fits a record when the record's own `parse` would accept it, so an array never passes as `{ length: number }` |
| `export` by default | private by default, `pub` to export | The public API is `grep '^pub'`; a helper stays internal |
| `try`/`finally` cleanup | `defer expr` | Cleanup runs on every exit path, greppable |
| backtick templates | `"${expr}"` in normal strings, newlines included | Two forms: `"..."` decodes escapes, `"""..."""` is raw; both interpolate |
| `function Card({ title }: Props)` | `component Card(props: Props)` | One props record, read as `props.title`; the element is checked against it before `tsc` |
| `n \|\| 5`, `!s`, `{n && <p/>}` | `n != 0`, `s == ""`, `??`, `<if cond={...}>` | `&&`, `\|\|` and `!` take a `bool`, so a real `0` or `""` is never read as false |
| `===`, reference equality for objects | `==` compares by value on every type (D42) | Two operands that can never be equal are E0270, records and `Option`s included, where `tsc` reports TS2367 only for the types it can see |
| `a < b` on any two values | `<`, `<=`, `>` and `>=` take two numbers or two strings | Two records, an `Option` or a mix of kinds is E0272; `tsc` accepts two objects and orders them by their text |

The rest of this page expands each.

## Concept map (your word → our word)

A quick lookup when you know what you want in TypeScript and need the Glyph name:

| You want (TypeScript) | Glyph |
|---|---|
| `interface`/`type` for data | `type` record (`type User = { name: string }`) |
| `interface` as a constraint | `interface` used as a bound (`<T: Bound>`) |
| `enum` | tagged union, or a string-literal union (`"a" \| "b"`) |
| `number` for an integer | `int` (validated whole number at the boundary) |
| `T \| null` / `T \| undefined` | `Option<T>` (`Some`/`None`) inside the program; `Nullable<T>` for a field the wire sends as `null`, converted with `nullable.to_option` |
| `throw` / `try`/`catch` | `Result<T, E>` + `match` / `?` |
| `if`/`else`/`switch` | `match` |
| `x.map(f)` (method) | `array.map(x, f)` (module function) |
| `class` with methods | a `type` for data + `fn`s for behavior |
| `readonly` / `const` everywhere | `let` is the default; `mut` to reassign |
| `try`/`finally` | `defer expr` |
| `Promise.all` | `task.all([...])` |
| `z.infer<typeof s>` | `typeof` (`type U = z.infer<typeof s>`) |
| `export` | `pub` (module-private is the default) |
| a raw TS type you can't spell | `extern_ts("...")` (rare escape hatch) |

## Files start with `module`

```glyph
module billing/invoice
```

The module path mirrors the file path (`billing/invoice.glyph`). Imports use the
full path; there are no barrel files and no `index.ts` indirection.

```glyph
import std/result { Result, Ok, Err }
import std/array
import billing/customer { Customer }
```

A named import (`{ Ok, Err }`) brings names into scope; a bare import
(`std/array`) is used namespaced (`array.map(...)`).

## The prelude: a few names need no import

Most things require an explicit import, but a small prelude is always in scope
(the runtime installs it):

- Values: `number` (`number.to_string`, `number.parse`), `par` (`par.all`,
  `par.all_ok`), `print`, `assert`.
- Types: `number`, `string`, `bool`, `void`, `Array<T>`, `Record<K, V>`, and the
  ambient `Schema<T>` / `Issue`.

Note that `Result`/`Ok`/`Err` and `Option`/`Some`/`None` are **not** prelude —
import them (`import std/result { Result, Ok, Err }`). Also note the boolean type
is spelled **`bool`**, not `boolean`.

## No `if` statement — `match` is the only branch

`match` is an expression, so every branch produces a value and the compiler
checks that you covered every case.

```ts
// TypeScript
function sign(n: number): string {
  if (n > 0) return "positive";
  else if (n < 0) return "negative";
  else return "zero";
}
```

```glyph
// Glyph
fn sign(n: number) -> string {
  return match n {
    0 => "zero",
    else => match n > 0 {
      true => "positive",
      false => "negative",
    },
  }
}
```

`match` works on numbers, strings, booleans, arrays (`[]`, `[head, ...rest]`,
`[a, b]`), and tagged unions. `else` is the catch-all and is legal only as a
whole arm.

## Errors are values, not exceptions

There is no `throw`. A function that can fail returns `Result<T, E>`:

```glyph
import std/result { Result, Ok, Err }

fn parse_port(s: string) -> Result<number, string> {
  return match number.parse(s) {
    Ok(n) => match n >= 0 {
      true => Ok(n),
      false => Err("port must be non-negative"),
    },
    Err(_) => Err("not a number: ${s}"),
  }
}
```

To propagate an error without handling it here, use `?`. It unwraps `Ok` or
returns the `Err` from the enclosing function:

```glyph
fn connect(port_text: string) -> Result<Connection, string> {
  let port = parse_port(port_text)?
  return open(port)
}
```

Two rules keep `?` honest: it is only allowed inside a function whose return
type is `Result`, and the error type it propagates must match the enclosing
function's error type exactly. There is no implicit `From` conversion in v1.

## Tagged unions instead of `enum`

```glyph
type Event =
  | Click({ x: number, y: number })
  | KeyPress({ key: string })
  | Close
```

Match a union and the compiler forces every variant (and lets you destructure
the payload):

```glyph
fn describe(e: Event) -> string {
  return match e {
    Click({ x, y }) => "click at ${number.to_string(x)},${number.to_string(y)}",
    KeyPress({ key }) => "key ${key}",
    Close => "close",
  }
}
```

Add a variant later and every non-exhaustive `match` is a compile error that
names the missing case. That is the payoff: the compiler maintains your switch
statements for you.

A payload field can carry a pattern of its own rather than just a name, so an
arm can recognise a shape several levels down: `Click({ x: 0, y })` matches only
a click on the left edge, and `Node({ color: Black, left: Node({ color: Red,
value: v }) })` is one arm of a red-black rebalance. A field that tests a value
can fail, which means the arm no longer counts as covering its variant: if your
only `Click` arm tests `x`, the match is non-exhaustive until another `Click` arm
takes the rest. The same holds when there are no variants at all:
`match p { { x: 0, y: y, } => .. }` over a plain record is E0226 until you add an
`else`.

The union does not have to be declared in the file you are matching in. An
imported one behaves the same way, under any of the three import spellings.

## `let` binds, `mut` reassigns

`let` introduces an immutable binding. Reassignment requires `mut` — it is the
only form that changes a binding, so every mutation is greppable.

```glyph
fn running_max(xs: Array<number>) -> number {
  let best = 0
  for x in xs {
    mut best = match x > best {
      true => x,
      false => best,
    }
  }
  return best
}
```

`mut` is restricted to assignments and method calls; you cannot use it to
declare.

## Records, no shorthand, trailing commas

```glyph
type Point = { x: number, y: number }

fn shift(p: Point, dx: number) -> Point {
  return { x: p.x + dx, y: p.y }
}
```

Object-literal shorthand (`{ x, y }`) does not exist: you always write the value
(`{ x: x, y: y }`). A key that is not an identifier is written quoted, as in
TypeScript (`{ "Content-Type": v }`); an identifier key stays bareword. Trailing
commas are required on every multi-element list, so inserting an element touches
exactly one line.

## The tail expression is the return value

A non-`void` function, lambda, or block evaluates to its final expression, so an
explicit `return` is optional. These are equivalent:

```glyph
fn double(n: number) -> number { n * 2 }
fn double(n: number) -> number { return n * 2 }
```

`return` is **not** mandatory — use whichever reads better. (Most examples here
use explicit `return` for clarity; closures usually drop it.)

What is mandatory is a value on every path. A function declared `-> number`
whose last statement is a `let`, a `mut`, or a `for` has nothing to return when
it gets there, and the checker refuses it (E0266), as `tsc` does with TS2355:

```glyph
fn first(xs: Array<number>) -> number {
  for x in xs {
    return x
  }
  return 0 // without this line, an empty `xs` runs off the end: E0266
}
```

## No classes; behavior lives in functions

Glyph has no `class` and no methods on your own types (in v1). Data is records
and tagged unions; behavior is functions, often namespaced through a module:

```glyph
import std/array

fn evens(xs: Array<number>) -> Array<number> {
  return array.filter(xs, fn(n) { n % 2 == 0 })
}
```

## Visibility: private by default, `pub` to export

A top-level declaration is visible only inside its module unless you mark it
`pub`. `pub` sits just before the keyword (`pub fn`, `pub type`, `pub interface`,
`pub const`). Importing a name another module did not make `pub` is an error at
the import site, so the public surface is exactly `grep '^pub'`. `fn main` is
always exported, so a single-file program needs no `pub`.

```glyph
pub fn public_api() -> int { helper() }

fn helper() -> int { 42 }   // module-private; importing it elsewhere is an error
```

## Interfaces are structural, and mainly for bounds

Glyph's `interface` is not a class contract you `implements`; it is a structural
set of member signatures, like a TypeScript `interface`, whose main job is to
constrain a generic. Any value with the members satisfies it, no declaration
needed.

It does not work the other way round. A value whose type is an interface,
written plain (`HasV`) or applied (`Box<number>`), is not a declared record, so
it is refused where one is declared even when it has the fields; TypeScript
would accept it, but the record's `parse` never saw the value. It is refused
where a `Record<string, V>` is declared too, as TypeScript refuses it, because
an interface has no index signature. The one exception is a `V` that comes from
`extern_ts` or `typeof`: TypeScript may read it as `any`, and `Record<string,
any>` takes any object, so Glyph leaves that pairing to `tsc`. Where an
`Option`, a `Result` or an `Array` is declared, the interface value is refused
in either spelling, as TypeScript refuses it. An interface that spells out the
`{ tag, value }` object an `Option` compiles to is refused as well: that
object is how an `Option` is stored, not a type to match.

```glyph
interface Named {
  fn name() -> string
}

pub fn label<T: Named>(x: T) -> string {
  return x.name()
}
```

## `defer` for cleanup instead of `try`/`finally`

`defer expr` runs its expression when the enclosing block exits, on every path
(normal, `return`, or a thrown error). It composes with `owned` handles, and
multiple defers run last-in-first-out.

```glyph
fn read_config() -> string {
  defer file.close()
  return file.read_all()   // close() runs after this, on the way out
}
```

## Concurrency joins with `std/task`

`import std/task` gives `all` (run task thunks concurrently, join in order),
`race`, and `all_settled`, over the same `async`/`await` you know.

```glyph
let results = await task.all([fn() { fetch_a() }, fn() { fetch_b() }])
```

## Components take one props record

A React component is a `component`, and it takes no parameter or exactly one,
the props record. There is no destructuring in the parameter list, so you read
`props.title`:

```glyph needs-react
module card

type CardProps = { title: string, count: number, note?: string }

pub component Card(props: CardProps) {
  return <p>{props.title}: {props.count}</p>
}
```

Writing it the way a plain function takes arguments, `component Greeting(name:
string)`, is E0229. React only ever hands a component the one props object its
element builds, so that parameter would hold an object while its type says
`string`. A function that returns JSX and is called directly rather than
rendered is an `fn`.

Elements are checked against the props record by Glyph itself, before `tsc`
runs: `<Card title="Q3" />` is E0211 naming the missing `count`, a misspelled
prop is E0210, and a `?` prop like `note` may be left out. An element whose
name is dotted, such as `<ui.Card />` under `import ui`, is a component
whatever the case of its first letter, the same rule TypeScript applies.

Conditional rendering is the `<if>` directive, with an `<else>` beside it when
there is one. `{count && <Badge />}` is E0264 in Glyph, whatever `count` is:
with a number it renders `0` when the count is zero, which is the bug
TypeScript lets through. The condition is a `bool`, so a number is compared:

```glyph needs-react
module badge

pub component Unread(props: { count: number }) {
  return <div>
    <if cond={props.count != 0}>
      <span>{props.count} unread</span>
    </if>
  </div>
}
```

The same holds outside JSX. Each operand of `&&` and `||`, and the operand of
`!`, is a `bool`, so `retries || 3` on a number is refused: a caller asking for
zero retries would get three. Write `retries != 0` for a test, give a
`Nullable` its default with `??`, and `match` on an `Option`.

React's hooks are imported by name, `import react { useState }`, and with
`@types/react` 18 or 19 installed Glyph's checker types thirteen of them, so
`let n: number = useId()` is E0204 in the editor, not only in the build. A pair
such as `useState`'s is destructured, `let [count, set_count] = useState(0)`,
or read by position: `p[0]` is the state, `p[1]` the setter, and `p[2]` is
E0260. It is an array to D5, so `p.push(1)` needs a `mut` like any other
array change. Under 18, `useRef<number>(nullable.none())` is the read-only
`RefObject` React fills itself; a ref your code writes is
`useRef<Nullable<number>>(nullable.none())`. Under 19 the same call gives a
`RefObject<Nullable<number>>` whose `current` you may write.

### Context and custom hooks

A context is made with `createContext` at module level and read with
`useContext`, as in TypeScript. Glyph types both: `createContext("light")`
is a `Context<string>`, so `useContext(Theme)` is a `string`, and a
provider's `value` is checked against it like any other prop. A context with
no sensible default takes a `Nullable`. A custom hook is an ordinary `fn`
that calls hooks; there is no naming rule and no keyword, and Glyph finds it
by what it calls.

```glyph needs-react
module theme

import react { createContext, useContext, useState, Dispatch, SetStateAction }
import std/nullable

type User = { name: string }

const Theme = createContext("light")
const CurrentUser = createContext<Nullable<User>>(nullable.none())

type Counter = { count: number, set_count: Dispatch<SetStateAction<number>> }

fn counter() -> Counter {
  let [count, set_count] = useState(0)
  return { count: count, set_count: set_count }
}

pub component Toolbar() {
  let theme = useContext(Theme)
  let c = counter()
  return <button class={theme} on_click={fn() { c.set_count(c.count + 1) }}>{c.count}</button>
}

pub component App() {
  return <Theme.Provider value="dark">
    <CurrentUser.Provider value={nullable.none()}>
      <Toolbar />
    </CurrentUser.Provider>
  </Theme.Provider>
}
```

`<Theme.Provider value={5}>` is E0211, and so is `let n: number =
useContext(Theme)`. Under `@types/react` 19 you can also write `<Theme
value="dark">`, and it is checked the same way. `createContext` needs its
default: `createContext<string>()` is E0213, as it is in TypeScript.

A custom hook follows the hook rules where it is called. `counter()` inside a
`match` arm is E0262, naming the `useState` it calls, because React tells
hooks apart by the order they run in. Glyph has no tuple type yet, so a hook
that hands back a value and its setter returns a record, as `counter` does;
the setter keeps its type through it, and `c.set_count("x")` is E0211.
`Theme.Consumer` works, but Glyph does not check its render function; use
`useContext`.

## Async is the same, with two differences

`async`/`await` work as you expect, and `?` composes with `await`:

```glyph
async fn load(url: string) -> Result<string, string> {
  let response = await http.get(url).map_err(fn(e) { e.message })?
  return Ok(response.body)
}
```

The other difference is the forgotten `await`. In TypeScript, `save(1);` on its
own line compiles, starts the save, and moves on; a failure becomes an unhandled
rejection, and `const n: number = load()` is caught only because the types
differ. In Glyph a call to an async function is a pending value until something
awaits it, and leaving one anywhere but `await`, a `return` from an async
function, or a `let` you await later is E0238. That covers `let _ = save(1)`,
which TypeScript lint rules often let through. Work that should run on its own,
from a timer callback for example, is started with `task.detach(async fn() ->
void { await save(1) })`, which prints a failure on stderr instead of losing it.
The callback stays a plain `fn`: TypeScript lets `ids.forEach(async (id) => {
await save(id) })` through because any function fits a `void` callback, and
Glyph refuses it (E0211), since `forEach`, a timer and a socket handler call
the callback without waiting for it. In an async function, `for id in ids {
await save(id) }` runs the calls in order.

## Formatting is fixed, not configurable

`glyph fmt` has one layout: two-space indent, trailing commas, and a list that
stays on one line while it fits inside 100 columns and goes one element per line
when it doesn't. There are no options. The point is diff stability: everyone's
files look identical, so a semantic one-line change is a one-line diff. The LSP
runs it on save.

The width rule is all-or-nothing. Glyph never repacks a list to fill the line,
so a list is either entirely inline or entirely one-per-line, and inserting an
element touches one line. What it does cost you is the threshold itself: rename
a binding so a call crosses 100 columns and the call expands to one argument per
line, which is a four-line diff from a one-token edit.

A long `&&`, `||`, or `??` condition breaks the same way, one operand per line
with the operator leading:

```
fn item_matches(item: Item, noun: string) -> bool {
  return item.id == noun
    || item.name == noun
    || string.contains(item.name, noun)
}
```

The operator goes first so it stays at a fixed column, and only the loosest
operator in the expression breaks: `a && b || c && d` breaks at `||` and leaves
each `&&` pair on its line. A condition that is not inside a `{ ... }` block
stays on one line however long it is, because D1 ends a statement at a newline
outside brackets, so breaking a module-level `const` would change the program.

Comments stay where you put them. A `//` written inside a record body, a union
variant list, an array or object literal, an argument list, or above a `match`
arm is re-emitted above the same item, and a construct holding an interior
comment stays one-element-per-line so the comment has something to sit above.
So `type Shape = { w: int, h: int }` collapses to one line, but the moment you
document `h` the record stays expanded. One placement rule to know: a comment
always lands on its own line, so `w: int, // width in cells` moves to the line
above `h`. Prefer writing the comment on its own line to begin with and the file
is already formatted.

## What is deliberately missing in v1

- No `if`/`else`, no ternary, no `switch` (use `match`).
- No `any`, no non-null assertion `!`, no `as` casts in source.
- No classes, no `this`, no methods on user types.
- No object destructuring in a `let`. An array destructures with `let [a, b] =
  expr` only when its length is proved: a written literal, or a tuple an npm
  library returns, such as `useState`'s (D48). An `Array<T>` goes through a
  `match` with an `else` arm.
- No barrel files / re-export indirection.
- Resource handles can use a narrow `owned` modifier (files/sockets/db
  connections) for single-consumption; that is the only affine-typing feature
  and it is not a general borrow checker.

## Try it against TypeScript

The fastest way to internalize the mapping is to read a Glyph file and the TS it
produces side by side:

```sh
glyph build examples --out /tmp/out
# compare examples/02_async_errors.glyph with /tmp/out/user_feed.ts
```

That one command builds the whole tree. Each directory under `examples/apps/` is
its own program whose modules import each other by bare name, and each carries a
`package.json` with a `"glyph"` key. That marker makes the directory its own
module-resolution root (D41), so a build over any enclosing tree compiles it in
its own root and its bare-name imports resolve exactly as they do when you build
the app on its own. See `examples/README.md`.

The async-errors example is the best one to start with: the manual `Promise`
error handling and discriminated-union plumbing that Glyph generates is exactly
the boilerplate the language saves you from writing by hand.
