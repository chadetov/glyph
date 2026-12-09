<!-- Markdown copy of https://glyphlang.io/answers/react/, generated from the same source as the page. Last changed 2026-12-10. -->

13 · Frontend

# Does it work with React: components, hooks, and Context?

Yes. A `component` compiles to a React function component, JSX lowers to `react/jsx-runtime` the way TSX does, React's own hooks are imported by name and their pairs destructured, and reducer state gets exhaustiveness plain TypeScript does not have. With `@types/react` 18 or 19 installed, Glyph's own checker types the common hooks, so `set_count("a")` on a number state is an error in the editor, not only in the build. The page itself (its title, the mount point, saved state) is reached through `std/dom` and `std/storage`.

counter.glyph, against react@18 and its types

```
import react { useReducer }

type Action = Inc | Dec | Reset

fn reducer(n: number, a: Action) -> number {
  return match a {
    Inc => n + 1,
    Dec => n - 1,
    Reset => 0,
    // add an Action variant and this match is E0200
  }
}

pub component Counter() {
  let [count, dispatch] = useReducer(reducer, 0)
  return <button on_click={fn() { dispatch(Inc) }}>{count}</button>
}
```

React's real `useReducer`, with a reducer over a tagged union. Every action has to be handled, and the compiler checks it.

## Why it matters

A lot of the code agents write is React. Glyph treats it as a first-class target, not a bolt-on: `component` is its own keyword (so `grep "^component "` audits your whole UI).

React's hooks are imported from `react` and called with their real names. Thirteen of them are typed by Glyph's checker from a table that CI holds to `@types/react` 18.3 and 19.3: `useState`, `useReducer`, `useMemo`, `useCallback`, `useRef`, `useEffect`, `useLayoutEffect`, `useContext`, `useId`, `useTransition`, `useDeferredValue`, `useSyncExternalStore` and `useImperativeHandle`. So `let n: number = useId()` is E0204 before `tsc` runs. Everything else from React is checked by `tsc` against React's own declarations.

## Reducers and hooks

Add a `Double` action and the reducer stops compiling with `E0200` naming it, which a plain TypeScript `switch` would let ship.

E0200

A hook's pair is typed by Glyph's checker when `@types/react` 18 or 19 is installed: after `let [count, set_count] = useState(0)`, `set_count("a")` and `dispatch(5)` on a reducer over `Act` are E0211 in the editor and under `--no-tsc`. With another major, or no types, they are reported by `tsc` in the build only, and hover on the hook says so. On 19, `useRef(0)` is a `RefObject<number>`, as 19 declares it, and `useRef()` with no argument is refused, as `tsc` refuses it there. On 18, `useRef<number>(nullable.none())` is the read-only `RefObject` 18 declares, so writing its `current` is E0212; a ref the program writes is `useRef<Nullable<number>>(nullable.none())`.

**Details how the hook's pair is destructured **

The pair is destructured with `let [count, dispatch]`, and the emitted TypeScript adds `satisfies readonly [unknown, unknown]`. Glyph counts the pattern against the hook's own pair, and `tsc` proves it again from React's declarations. A pair can also be read by position. `p[0]` is the state and `p[1]` the setter, each with its own type, and `p[2]` is E0260, since the pair has two elements and `tsc` refuses the read too. The pair is an array to the rules that hold arrays to `mut`, so `p.push(1)` without `mut` is E0240, as it is on any array. `p[i]` with a `number` variable is left to `tsc`, which types it as either element.

## Effects

React calls whatever an effect returns as its cleanup. A Glyph lambda with no written return type returns its last expression, so `useEffect(fn() { storage.set("k", v) }, [v])` hands React a `Result`. Glyph refuses that with `E0261` at `storage.set("k", v)`, in the editor and under `--no-tsc`.

E0261

two effects, one refused

```
useEffect(fn() { storage.set("k", v) }, [v])
// E0261 `storage.set("k", v)` is the effect's last expression, so the lambda
//       returns it, and React calls what an effect returns as its cleanup

useEffect(fn() {
  io.println("subscribed")
  return fn() -> void { io.println("unsubscribed") }
}, [])
```

Write the effect `-> void`, or return a cleanup that takes nothing and returns nothing. The same check covers `useLayoutEffect` and `useInsertionEffect`, a cleanup that ends in a value, and an effect passed by name whose declared return is a value. `tsc` refuses all of these too, but its message points at `EffectCallback`, not at the line that returned the value.

The check needs `@types/react` 18 or 19, like the typed hooks. A lambda bound with `let` and then passed to `useEffect` by name is left to `tsc`.

## The order of hooks

React tells one hook's state from another's by the order the hooks are called in. Call `useState` inside a `match` arm or a loop and the order changes between renders. `tsc` says nothing, and React throws or mixes up state at run time. Glyph refuses the call with `E0262`.

E0262

a Glyph hook called in a `match` arm

```
fn counter() -> number {
  let [n, _set_n] = useState(0)
  return n
}

pub component Page(props: { on: bool, }) {
  let shown = match props.on {
    true => counter(),
    false => 0,
  }
// E0262 `counter` calls the hook `useState` and is called inside a `match` arm,
//       so it runs on some renders and not others; React matches hook calls by their order
  return <p>{shown}</p>
}
```

A Glyph function is a hook when its body calls one, whatever its name, so `counter` above is held to the rule wherever it is called, including from another module. The same goes for a call in a `for`, a `loop`, a lambda, a `defer`, the children of `<if>` and `<for>`, and after a statement that can return early.

A hook call on the right of `&&`, `||` or `??` is not checked yet, and neither is a hook called from a function no component reaches.

## Context and libraries

React **Context** is `createContext`, a provider and `useContext`, as in TypeScript, and Glyph's checker types all three under `@types/react` 18 and 19. `createContext("light")` is a `Context<string>`, so what `useContext` reads is a `string`, and a provider's `value` is checked like any other prop:

theme.glyph

```
import react { createContext, useContext }

const Theme = createContext("light")

pub component Toolbar() {
  let n: number = useContext(Theme)
// E0204 type mismatch: expected `number`, found `string`
  return <p>{n}</p>
}

pub component App() {
  return <Theme.Provider value={5}><Toolbar /></Theme.Provider>
// E0211 argument type mismatch: expected `string`, found `number`
}
```

A custom hook is a plain `fn` that calls hooks, and the hook rules above follow it wherever it is called. There is no naming convention to learn and no annotation: Glyph finds a hook by what it calls. Glyph has no tuple type yet, so a hook that returns state and its setter returns them in a record, and the setter keeps its type through it. Under 19 you can render the context itself, `<Theme value="dark">`, and it is checked the same way. `Theme.Consumer` still works, but only `tsc` checks its render function.

- **Prop spread** JSX prop spreading works too: `<input {...register("email")} />` lowers to an object spread in the props, so the react-hook-form idiom needs no adapter.
- **Zod types** Zod's value-derived types are first-class: `type FormData = z.infer<typeof schema>` works directly, no escape hatch.

The one thing that differs: a component takes a single props record, not multiple positional params. See [using your libraries](https://glyphlang.io/answers/imports/) and the [hardening page](https://glyphlang.io/hardening/) for exactly where that boundary is.

## Are props checked before tsc?

Yes. Glyph compares each element with its component's props record itself, so a wrong value, a misspelled prop and a missing required one are Glyph errors that name the prop. It works the same whether the component was imported by name or through its module:

main.glyph, with `Card` declared in `ui.glyph`

```
import ui

pub component App() {
  return <div>
    <ui.Card title="Q3" />
    <ui.Card title="Q4" cout={2} />
  </div>
}

// E0211 argument type mismatch: expected `CardProps`, found `{ title: string }`: missing field `count`
// E0210 type `CardProps` has no field `cout`; did you mean `count`?
// E0211 argument type mismatch: expected `CardProps`, found `{ title: string, cout: number }`: missing field `count`
```

You see them in the editor and over MCP, not only in a full build.

**Details missing_fields in --json, and one props record (E0229) **

`--json` carries the missing names as a `missing_fields` list, so an agent can add the props without parsing the message. A component also has to take its props as one record: `component Greeting(name: string)` is E0229 at the parameter, because React only ever passes the props object and that element could never type-check. If you call it as a function rather than render it, declare it with `fn`. Children written between the tags are the `children` prop, as in TSX. `<Card title="x">hello</Card>` fills a required `children: Component`, a lone `{expr}` child is checked against the declared type (E0211), and a component whose props declare no `children` refuses them (E0210). A spread that carries a `key` field is E0211, on a component or a DOM element: React warns when a key arrives in spread props, and the key it uses then depends on the order of the attributes, so write `key={...}` as its own attribute.

## Is a <match> in JSX checked like a match?

It is the same thing. Each `<case>` takes the pattern a `match` arm takes, and the compiler runs it through the code it uses for the arm.

- **Payload types** The names a case binds have the payload's types, a field the payload record doesn't have is E0210, and a missing variant is E0200.
- **Partial cases** A case that tests a value only covers part of its variant, so it needs a sibling case or an `<case else>` to take the rest.

results.glyph

```
type Page =
  | Loading
  | Loaded({ users: Array<User>, total: number })
  | Failed(string)

component Results(props: { page: Page }) {
  return <match value={props.page}>
    <case Loading><p>Loading...</p></case>
    <case Loaded({ users, totl })><p>{users.length} of {totl}</p></case>
    <case Failed(message)><p>{message}</p></case>
  </match>
}

// E0210 type `{ users: Array<User>, total: number }` has no field `totl`; did you mean `total`?
```

## How does a page start it?

Glyph has no top-level statements, so the page calls an exported `main` itself. The app is two modules: one holding the components, and one that mounts them on `#root` through `std/dom` and react-dom's `createRoot`.

Event attributes are snake case (`on_change` emits React's `onChange`), a handler is a lambda, and an input's text is `e.currentTarget.value`.

app.glyph

```
module app

import react { useState }

pub component App() {
  let [name, set_name] = useState("")
  return <main>
    <input value={name} on_change={fn(e) { set_name(e.currentTarget.value) }} />
    <p>Hello, {name}</p>
  </main>
}
```

main.glyph

```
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

index.html, next to the two modules

```
<div id="root"></div>
<script type="module">
  import { main } from "./gen/main.ts";
  main();
</script>
```

1. `npx glyph build . --out gen`
2. `tsc --strict`
3. `npx vite build`

**Details the build, why this main takes nothing, the walkthrough **

`npx glyph build . --out gen` checks the modules, runs `tsc --strict` against React's declarations and writes TypeScript to `gen`. `npx vite build` then reads `index.html`, follows the import and bundles it with React. This `main` takes nothing and returns nothing, because the script calls it with no arguments; the `main(argv) -> number` that `glyph init` writes is the one `glyph run` calls under node. The full walkthrough, with the `package.json` and the install line, is [running Glyph in a browser page](https://github.com/chadetov/glyph/blob/main/AGENTS.md#running-glyph-in-a-browser-page) in the reference `glyph llms` prints. CI builds [examples/apps/todo](https://github.com/chadetov/glyph/tree/main/examples/apps/todo) the same way and renders it in headless Chromium.

## Where it stands

### Shipping today

- Components, JSX, fragments (`<>...</>`)
- Member-expression element names (`<Ctx.Provider>`)
- JSX prop spread (`{...register()}`)
- Props checked against the component before `tsc` under every import spelling, children written between the tags included
- React's own hooks imported by name, their pairs destructured (`let [count, set_count] = useState(0)`) or read by position, and thirteen of them typed by Glyph's checker under `@types/react` 18 and 19: `set_count("a")` on a number state is E0211 before `tsc` runs. An element ref is `useRef<Nullable<dom.HtmlElement<"input">>>(nullable.none())`, emitted as `useRef<HTMLElementTagNameMap["input"] | null>(null)`
- `useReducer` with exhaustive tagged-union actions
- An effect that returns a value instead of nothing or a cleanup is `E0261` at that value
- A hook called inside a `match` arm, a loop or a lambda, or after an early return, is `E0262`, for React's hooks (19's `useActionState`, `useOptimistic` and `useEffectEvent` included) and for Glyph functions that call them. React's `use` may be called conditionally and is not held to it.
- `<match>`/`<case>` checked and lowered as a `match` with the arm's patterns
- Context typed by Glyph: `createContext`, the provider's `value` and what `useContext` reads, under both import spellings
- The page through `std/dom` (title, mount point, address), `std/storage` and `std/console`
- JSX text is read as TSX reads it, so `<p>Don't stop</p>` is plain text; `}`, `>`, `//` and an HTML entity such as `&amp;` are refused in text (E0012), with the spelling to use instead. E0012
- A member read on an array is checked, so `{items.foo}` on an `Array<string>` is E0210. E0210
- [examples/apps/todo](https://github.com/chadetov/glyph/tree/main/examples/apps/todo) is a whole app on React 18 that bundles with Vite and renders in a browser.

### On the way

- Every React pattern Glyph does not handle yet, with its gap number and what to write meanwhile, is listed in [What doesn't Glyph do for React yet?](https://glyphlang.io/answers/react-not-yet/)
- `useDebugValue`, `useInsertionEffect`, the types of 19's `useActionState`, `useOptimistic` and `useEffectEvent`, `useState()` with no argument, and a hook's pair passed where an array is declared are still checked by `tsc` alone.
- `std/dom` stops at reading the page and setting its title: React owns the DOM it renders, so there are no element setters or event listeners. An element's members (`el.value`) are checked by `tsc` alone. The `ref` attribute is checked by Glyph: `<div ref={input}>` with an input's ref is E0211.
- A props type written inline still shows as `record` in these messages; a named one shows its name.
- Embedding the Glyph output in an existing Vite app, with the UI in TypeScript, is in [the deployment guide](https://github.com/chadetov/glyph/blob/main/docs/guide/deployment.md).

Code examples on this page are checked against Glyph 0.1.228 on every build. Last changed 10 Dec 2026.
