# Deployment

Glyph compiles to standard TypeScript, which compiles to standard JavaScript, so
a Glyph program deploys **anywhere JavaScript runs**. There is no Glyph runtime to
install on the target; you ship the emitted output and run it with the same tools
you already use for a Node or TypeScript project.

## The build artifact

`glyph build src --out dist` emits one `.ts` per module plus a source map. Those
files are modules: they export `main`, and nothing in them calls it. `glyph run`
generates the file that does; for a deployment you write it, once, beside
`package.json`:

```js
// entry.mjs
import { main } from "./dist/main";

async function run() {
  const code = await main(process.argv.slice(2));
  if (typeof code === "number") process.exitCode = code;
}

run();
```

It assigns the exit code instead of calling `process.exit`, so a program that
started a server keeps serving. Bundle it into one JavaScript file and run that:

```sh
npm install --save-dev esbuild
npx glyph build src --out dist
npx esbuild entry.mjs --bundle --platform=node --sourcemap --outfile=dist/main.cjs
node --enable-source-maps dist/main.cjs
```

`dist/main.cjs` holds your modules, the parts of the standard library they
reach, and the npm packages they import, so it is all you copy to the target,
with `dist/main.cjs.map` beside it for stack traces that name `.glyph` lines. A
package with a native addon cannot be bundled: add `--external:<package>` and
ship its `node_modules` too.

Compiling `dist/` with `tsc` alone does not give files `node` can run. The
imports in it have no extension, which a bundler and `tsx` resolve and node's
ES module loader does not.

Glyph checks the emitted code with `noUncheckedIndexedAccess` off, as the
tsconfig it generates has it. An index read `xs[i]` on an `Array<E>` is an `E`
because Glyph's read throws a `RangeError` out of range instead of handing back
`undefined`. Under a tsconfig of your own that turns the flag on, `tsc` types the
same read as `E | undefined` and refuses the uses that expect an `E`, so leave
the flag off for the emitted files, or compile them with their own tsconfig.

What you deploy is ordinary JavaScript. Nothing about it announces that it came
from Glyph, which is the point: your ops story is your existing JavaScript ops
story.

## Targets

- **Node servers and CLIs.** The default. Run the bundle with `node`; in
  development use `glyph run`, or `npx tsx entry.mjs` on the emitted `.ts`.
- **Containers.** The output runs on any Node base image, including minimal ones
  (`node:*-slim`, `distroless/nodejs`), so the image is small and the attack
  surface is a plain Node app, nothing Glyph-specific to harden.
- **Serverless and edge.** Because the artifact is standard JS/TS, it deploys to
  AWS Lambda, Cloudflare Workers, Vercel, Deno Deploy, and similar. Bundle the
  emitted output the same way you would a TypeScript function; there is no cold-
  start penalty beyond the JS runtime's own.
- **The browser and other hosts.** The emitted JS runs wherever a JS engine does;
  a front-end build (via React interop) bundles like any other TypeScript. A name
  the source module exports only as a type is emitted with the inline `type`
  modifier (`import { type Option, Some, None }`), so the output is safe for a
  bundler that elides type imports *and* for a plain type stripper (`swc`,
  `node --strip-types`, Bun), and it type-checks under `verbatimModuleSyntax`.
  What the build does **not** do yet is prune: the whole standard library is
  materialized whatever you import, and the runtime lands under `.glyph-runtime`,
  a directory name most static hosts hide. A bundler's tree-shaking answers both;
  a no-bundler deployment has to walk the graph and rename that directory
  itself.

## Embedding in an existing app (Vite, React)

You don't have to write a whole application in Glyph. A common shape keeps the
domain core (models, permissions, state transitions, calculations) in `.glyph`
files and the UI and infrastructure in ordinary TypeScript:

```
src/
  glyph/         # Glyph sources: models.glyph, permissions.glyph, ...
  generated/     # glyph build output, imported by the rest of the app
  components/    # hand-written React/TSX
```

```sh
glyph build src/glyph --out src/generated
```

Then import the output like any local module:

```ts
import { TaskCard, can_edit } from "./generated/models";

const parsed = TaskCard.parse(payload);   // Result, not an exception
```

Everything the emitted code needs travels with it: imports are relative
(including the bundled standard library under `.glyph-runtime/`), and the
prelude types ride in on a `/// <reference>` from the bootstrap module every
file imports. Your project's own `tsconfig.json` and bundler need no path
aliases and no plugins; a stock Vite scaffold compiles and bundles the output
as-is. Mark what the app imports with `pub`, since a declaration without it is
private to its module and is not exported.

The tooling writes only files it creates. A symbolic link where `glyph build`
would write a module, a source map, the runtime folder or the config, or where
`glyph init`, `fmt`, `gen`, `fix` or `upgrade` would write a file, stops the
command with a message that names the link. The output folder itself may be a
link you made; only what lies below it is checked.

Two caveats. Rerun `glyph build` after editing `.glyph` sources, or leave
`glyph build --watch` running beside the dev server. And a
module that uses the Node-flavored parts of the standard library (`std/fs`,
`std/net`, `std/process`) needs `@types/node` in the host project, same as any
TypeScript that touches Node.

## A whole browser app in Glyph

An app can also be Glyph from the entry down, with no TypeScript of its own.
`examples/apps/todo` is one: React 19 and its hooks imported by name,
`std/dom` for the mount point and the title, `std/storage` for saved state.
Glyph has no top-level statements, so the entry module declares
`pub fn main() -> void` and the page calls it. That is not the
`main(argv) -> number` `glyph init` writes: `glyph run` calls that one under
node, and a page calls whatever its module script imports, with no arguments:

```html
<div id="root"></div>
<script type="module">
  import { main } from "./gen/main.ts";
  main();
</script>
```

```sh
glyph build . --out gen && vite build
```

Vite compiles the emitted TypeScript and bundles it with React. The whole
page, with the two modules, the `package.json` and the install line, is
"Running Glyph in a browser page" in [`AGENTS.md`](../../AGENTS.md#running-glyph-in-a-browser-page),
the reference `glyph llms --topic browser` prints. Only the
modules the host table in the [stdlib reference](../reference/stdlib.md) lists
for a page can go into the bundle; the node-only ones import `node:` builtins
when they load.

## Bundle size and tree-shaking

The emitted TypeScript uses plain `export`s and no barrel files, so a bundler's
**tree-shaking** removes whatever you don't import, the standard-library runtime
included. You ship only the code you actually reach. Keep imports specific
(`import std/array`, not a re-export layer) and the dead-code elimination stays
effective.

## Reproducibility

`glyph build` is deterministic: the same sources and compiler produce the same
output. Combined with a committed `package-lock.json` and an immutable npm
version pin, a deployment is reproducible from source. `glyph run` additionally
caches the build and type-check by a fingerprint of the sources, so repeated runs
of an unchanged program skip straight to execution. "Sources" means everything
the build type-checks: `.glyph` files, `.d.ts` under `.types/`, and `.ts` or
`.tsx` under `extern/`.

## What Glyph does not change

Performance, cold start, and memory are the JavaScript runtime's, not Glyph's
(see [performance](performance.md)). Glyph doesn't make deployment faster or
slower than the equivalent hand-written TypeScript; it makes the TypeScript
easier to keep correct on the way there.
