# Troubleshooting

Common failures, and what they mean. For a specific error code, run
`glyph --explain E0217` (or any code) for the full explanation.

## Setup and toolchain

**`glyph: command not found`** after `npm install`. The binary is a platform
package pulled in as an optional dependency. If your install skipped optional
deps, reinstall without `--no-optional`, or run it through `npx @glyphlang/glyph`.

**`glyph run` says tsx or tsc is missing.** `glyph run` and `glyph build --check`
shell out to `tsx` (to run) and `tsc` (to type-check). Install them in your
project (`npm i -D tsx typescript`) or globally. `glyph init` scaffolds a
`package.json` that pins both. Run `glyph doctor` to check the toolchain.

**A build passes for me but fails in CI (or vice versa).** The type-check depends
on the TypeScript version on the path. Pin `typescript` in `devDependencies` so
every machine resolves the same one; a project pin wins over a global install.
Below 4.9, a destructuring `let` fails to type-check, because the TypeScript it
emits uses `satisfies`; `glyph doctor` asks for 5 or later.

**`import fs` (a node builtin) doesn't type-check.** Node builtins work out of
the box against a bundled shim. For the full surface, add `@types/node`
(`npm i -D @types/node`); the build detects it and loads it.

**`import extern/x` is not found by one command and is by the other.** The two
commands pick the source root differently: `glyph run apps/app.glyph` roots at
`apps/`, so the shim must be `apps/extern/x.ts`, while `glyph build .` roots at
`.` and wants `./extern/x.ts`. Keep the shim reachable from both roots (a
symlink works) until this is settled. A missing one is a `TS2307` mapped onto
the `import` line, never a silent skip.

**`glyph run` seems to be running an older version of my code.** It should not,
and it is worth reporting if it does. The cache key covers every `.glyph` file,
every `.d.ts` under `.types/`, and every `.ts` and `.tsx` under `extern/`, by
path as well as by contents, so an edit, a rename, or a deletion rebuilds.
The type check that ran with it is repeated when a file `tsc` read has changed
since, an installed package's types included, or when the package manager's
record in `node_modules` has.
Before 0.1.44 the `extern/` half was missing, so editing a hand-written shim
left a stale build in place; upgrade if you are on an older version.

## Language errors people hit first

**E0006: Glyph has no `if` / `else`.** Branch with `match` (every branch is a
value, every case is checked). See [how to think in Glyph](how-to-think.md).

**E0008: assignment requires `mut`.** A bare `x = e` is not an assignment
statement. Reassigning an existing binding is `mut x = e`; introducing a new one
is `let x = e`. The mark is what makes every mutation greppable (D5), and it
applies to fields and elements too (`mut r.count = 1`, `mut xs[0] = v`).

**E0009 is retired.** An object pattern's field used to accept only a name,
so `Full({ color: Black })` was rejected. A field now takes any pattern and
matches the field's value, which is what that spelling always looked like it
meant. One thing to know about it: a field that tests a value can fail, so the
arm alone does not cover its variant. `match t { Leaf => .., Node({ color: Red,
.. }) => .. }` is non-exhaustive (E0200) until a `Node({ color: Black, ... })`
arm takes the rest. The two arms together cover `Node`.

**E0010: a variant carries one payload.** `Node(Color, Tree, int)` writes three
positional fields where a variant takes one. A multi-field payload is a record:
`Node({ color: Color, left: Tree, height: int })`, matched as `Node({ color: c,
left: l, height: h })`, and an arm names only the fields it uses. Position three
of a tuple tells a reader nothing, and swapping two same-typed fields still
type-checks, which is why the record form is the only one (D8).

**"expected `,`" at the end of a list.** Trailing commas are required, including
on the last element and the last `match` arm. This is what keeps adding an item
to a one-line diff.

**"unresolved name `boolean`" / `int` / `any`.** The boolean type is `bool`. An
integer is `int` (a boundary-validated `number`). There is no `any`; narrow an
`unknown` through `.parse` or `match`. The compiler suggests the Glyph spelling.

**E0217: `Result` used as a non-final statement.** You called something that
returns a `Result` and dropped it, discarding a possible `Err`. Handle it with
`match`, propagate it with `?`, or make it the block's final expression.

**E0200 / E0218: match is not exhaustive.** A `match` over a tagged union or a
string-literal union must cover every case (E0200 lists the missing ones). A
`match` over an unbounded `number`/`string` can never be exhaustive, so it needs
an `else` (E0218). If you get E0218 on a `match` over a type you believe is a
string-literal union, check what the scrutinee's type actually is: E0218 means
the checker read it as a bare `string`. Importing the type from another module is
no longer a reason for that, whichever spelling you used. The same holds below
the top: `Some("a")` beside `None` over an `Option<string>` is E0218, and the
message names the path ("the payload of `Some`") and a value no arm takes
(`Some("b")`). A catch-all at that position, `Some(_)`, closes it.

**E0232: the match is over a type the checker cannot see.** The scrutinee's type
is declared in a module that is not part of this compile: a sibling outside the
directory you built, an npm package whose types were never materialized, or any
sibling import in the playground, which compiles one file. The type might be a
literal union your arms cover or a plain `string` they cannot, and without the
declaration the checker cannot tell. Build from the project root, or run
`glyph gen dts <package>` and import the type from the generated module. An
`else` arm also compiles, but then the match is never checked again. The
standard library's own literal unions (`http.RedirectPolicy`, `log.Level`) are
always in sight, so a match over one of them never draws this.

**E0226: every arm can fail and none is a catch-all.** A `match` over something
with no cases to count, where every arm's pattern tests a value and the checker
cannot judge the values: a type it could not resolve, or a record field that is
optional. The emitted chain throws when nothing matches. Add an `else`. A record
whose fields the checker reads is judged field by field instead:
`{ flag: true, .. }` beside `{ flag: false, .. }` covers a required `bool` field,
and `match p { { x: 0, y: y, } => .. }` is E0218 at the field `x`, since no arm
takes the other numbers.

**E0220: unknown variant in a `match` arm.** A PascalCase arm head that names no
variant of the union you are matching, usually a typo (`Loadign` for `Loading`)
or a variant from the wrong union. Glyph reads a capitalized bare head as a
variant reference, not a fresh binding, so it does not silently swallow the arm;
the message suggests the nearest real variant when one is close and no other
arm already names it. A lowercase head (`rest`) is still a binding. A qualified
head over a union you imported by namespace (`model.Loadign`) gets the same
check; a misspelled bare head is caught one stage earlier as an unresolved name
(E0103) and again here. Fix it by correcting the spelling or adding the variant
to the union.

A literal arm over a string-literal union draws the same code when the union
does not hold the value (`"c"` over `"a" | "b"`, or `"manuel"` beside
`"manual"`), with or without an `else`, since the arm can never run. Write a
value the union has, add the value to the union, or delete the arm.

**E0105: `N` is not exported by `M`.** The name you imported is either
misspelled or private. Declarations are module-private by default; mark the one
you want to expose `pub` in its own module. A type written through a namespace
import gets the same check at the annotation, so `import lib` plus a `lib.Secret`
parameter reports this too.

**E0221: unknown annotation.** An `@name` the compiler doesn't recognize (a typo
like `@puer`). The recognized set is small and documented in the spec (D27).

**E0223: this `match` arm produces no value.** The `match` is used as a value (a
`let`, a `mut`, a `return`, or the tail of a function with a declared return
type) and one arm yields nothing, usually `X => {}`. That arm lowers to
`case X: { break; }`, so the binding would be `undefined` at run time. Give the
arm a value, or `return` from it. `X => {}` is still a legal no-op where the
`match` is a statement.

**E0266: the body can end without a value.** A function or lambda that declares
a return type other than `void`, or a component, runs off the end of its body on
some path: its last statement is a `let`, a `mut`, a `for` or a `defer`, a
`loop` that a `break` leaves, or there is nothing in it. A `for` can run zero
times, so a `return` inside one does not cover the path after it. End the body
with the value, or add a `return` after the loop. `tsc` reports the same body as
TS2355 or TS2366; a `-> never` function that can reach its end is TS2534 there.

**E0300: a block body in an arm of a match nested inside a larger expression.**
Only the nested form hits this, because it compiles to a closure. A `match` that
is the whole value of a `let` or a `mut` takes block arms, `await`, and `break`.
Pull the nested one out into its own `let` and the arms can be blocks again.

**E0302 / E0303: `?` in a position it cannot propagate from.** `?` becomes a
`const` plus an early `return` placed before the statement it sits in, so it
needs a statement to hoist into. E0302 is a `?` in an arm of a `match` nested in
a larger expression (that match is a closure, and the `return` would leave the
closure); E0303 is a position with no statement slot at all, such as a `match`
scrutinee. Both are fixed by binding first: `let id = load(p)?`, then match on
`id`.

**E0222: `await` outside an `async fn`.** Mark the enclosing function `async fn`.
The innermost callable decides, so a synchronous lambda inside an `async fn` is
its own context and cannot `await` either; write `async fn(x) { ... }` for the
lambda or move the `await` out of it.

**E0238: a call to an async function that nothing awaits.** The call starts and
the program moves on, so whatever follows runs before it finishes and its
failure is lost. Write `await` before it. `let _ = save(1)` is the same mistake,
because it discards the pending call rather than its result; write `let _ =
await save(1)`. In a function that cannot be async (a timer or socket callback),
start the work on purpose with `task.detach(async fn() -> void { await save(1)
})` from `std/task`; a failure is printed on stderr. If the call returns a
`Result`, this is E0238 and not E0217: await it first, then `match` it. The
callback itself has to stay sync: an `async fn` passed where `fn(...) -> void`
is declared is E0211, because whatever calls it drops the promise. For
`ids.forEach(save)` in an async function, write `for id in ids { await save(id)
}`.

**TS2678, "type 'true' is not comparable to type 'false'", on a `bool` that came
from another module.** Glyph gives a binding one type for its whole life;
TypeScript narrows it to what it last saw assigned. `glyph build` pins the
scrutinee back to its own type before the emitted `switch` sees it, but it
follows a type alias only inside the module it is emitting. So `pub type Ready =
bool` in one module and `let r: catalog.Ready = false` in another still reaches
`tsc` typed `false`. Annotate the binding `bool` instead of the alias, or match
the expression directly. A union of string literals does not have this problem
in any import spelling.

## Runtime

**A stack trace points at a `.ts` file, not my `.glyph`.** `glyph run` prints
frames from your program at their `.glyph` line, as an absolute path
(`at boom (/home/me/app/src/main.glyph:6:10)`); frames from the runtime and the
run entrypoint print as they are. Outside `glyph run`, every emitted `.ts` has a
`.ts.map` beside it that names the `.glyph` file by its path from the map, for a
debugger or a bundler that reads input maps.

**`glyph run` printed an error and still exited 0.** The error is in a sibling
module, not in the file you ran. `glyph run` builds the whole directory and
reports everything it finds, but a module that failed to compile is only
unavailable to import; it does not stop a program that never imported it. The
exit code is whatever `main` returned. Run `glyph check` on the file or the
directory if you want the tree's health to decide the exit code without
running anything.

**I want to know whether a file compiles, without running it.** `glyph check
path.glyph` does exactly that: it type-checks the file in the context of its
directory, runs `tsc --strict` over the emitted TypeScript, writes nothing, and
never starts your program. It also accepts a directory. `--no-tsc` stops after
the Glyph stages when you want the fast answer and no toolchain. It runs your `@example` and `@doc @run`
tests too, the same gate `glyph build` uses, so it cannot report a clean tree
that `build` would fail. Pass `--no-test` when you want the answer without
executing anything.

**`T.parse` accepts a value I expected it to reject.** A field typed by a
`.d.ts` type has no runtime check, so `parse`/`is`/`schema` on its record, an
`is` pattern naming it, and `json.parse<T>` are E0304. Run `glyph gen dts
<package>` to materialize it, and the field is validated.

Still stuck? Open an issue at
<https://github.com/chadetov/glyph/issues> with the smallest program that
reproduces it.
