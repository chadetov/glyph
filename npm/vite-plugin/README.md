# @glyphlang/vite-plugin

Runs the [Glyph](https://glyphlang.io) compiler inside Vite. One `npx vite`
builds your `.glyph` modules, swaps an edited component in place with React Fast
Refresh, and shows a Glyph error in Vite's overlay at its `.glyph` line.

```sh
npm install -D --save-exact @glyphlang/glyph @glyphlang/vite-plugin
npm install -D vite@5 @vitejs/plugin-react@4 typescript
```

```js
// vite.config.js
import glyph from "@glyphlang/vite-plugin";
import react from "@vitejs/plugin-react";

export default {
  plugins: [glyph(), react()],
};
```

The page imports the compiler's output the way it would without the plugin:

```html
<script type="module">
  import { main } from "./gen/main.ts";
  main();
</script>
```

## What it does

Under `npx vite` it starts `glyph build <src> --out <out> --watch --json` and
stops it with the server. The dev server starts serving once the first build has
finished. After each rebuild:

- A clean build hands Vite the output files whose bytes changed. An edited
  component is swapped by Fast Refresh and keeps its state.
- A build with errors shows the first one in the overlay with its `.glyph` file,
  line and column, and lists the rest under it and in the terminal. The page
  keeps the code it already had. The next clean build clears the overlay.

Under `npx vite build` it runs one `glyph build` before bundling, and a failed
build fails the bundle with the diagnostics.

Each emitted module is served with its source map, so the browser's devtools and
a production `--sourcemap` build point at the `.glyph` source.

The compiler is your project's `@glyphlang/glyph`, never a global one. The two
packages are released together and the plugin pins the compiler exactly as a
peer dependency, so upgrade both at once. The plugin reads the compiler's build
reports and export listings, and only the pair released together is tested, so
when the installed `@glyphlang/glyph` is another version the plugin stops `vite`
and `vite build` with an error naming both versions. The check runs even where
the package manager skipped the peer pin (pnpm, `--legacy-peer-deps`). `GLYPH_BINARY` overrides the binary,
the same as for `npx glyph`. `tsc` comes from `PATH`, which `npx vite` sets to
include your project's `node_modules/.bin`.

## Options

```js
glyph({ src: "src", out: "gen" })
```

- `src`: the directory holding the `.glyph` sources, relative to Vite's root.
  It defaults to `glyph.src` in `package.json`, else `src/` when it exists, else
  the root itself. That is the rule `glyph build` follows.
- `out`: where the TypeScript goes. Defaults to `gen`. Keep it out of `dist/`,
  which Vite's dev server does not watch.

Put `glyph()` before `react()`. The plugin runs in Vite's `pre` phase either
way, but `@vitejs/plugin-react` stays yours to install and configure.

## Which edits keep state

React Fast Refresh swaps a module in place only when everything it exports is a
component. For a `.glyph` module that means every `pub fn`, `pub const` and
`pub component` it exports is a `pub component`. A `pub type` or `pub interface`
does not count either way. The plugin reads this from `glyph query exports`.

A module that exports a component and something else reloads its importers, and
usually the page, on every edit. The first time you edit one, the plugin says
which export is in the way:

```
[glyph] app.glyph exports `helper`, which is not a component, so Fast Refresh reloads the page on every edit; move it to its own module
```

Changing the shape of an exported type also reloads the page, because modules
that imported the type keep the validator they loaded first.

Fast Refresh needs `@vitejs/plugin-react` 4.x, after `glyph()` in `plugins`.
The plugin depends on two of its internals: plugin-react gives a `.ts` module
Fast Refresh only when the code mentions `react/jsx-runtime`, so the plugin
appends that import to each dev-served module that exports a component; and the
runtime companions of exported types are named through plugin-react's
`window.__getReactRefreshIgnoredExports` hook, so they do not stop a module
being a boundary. When plugin-react is missing, comes first, or is another
major, the dev server says so once at startup:

```
[glyph] Fast Refresh unavailable: @vitejs/plugin-react 5.0.0 is installed, and only 4.x is supported; every edit reloads the page
```

CI runs the acceptance test with plugin-react 4.3.4 on Vite 5.4, and nightly
against the newest 4.x and the latest release. The `vite` peer range is
`^5.4.0` for the same reason: 5.4 is the line CI runs.

## Publishing (maintainers)

This package is published by the repository's `release.yml` beside the compiler
packages, at the same version, through npm trusted publishing. Before the first
release that carries it, the owner sets its trusted publisher on npmjs.com
(`chadetov/glyph`, `release.yml`, no environment). The release's dry-run step
requires the OIDC token exchange to succeed for every package, so a missing
publisher stops the release before anything is published. If npmjs.com only
offers trusted publishing for a package that already exists, create it first
with a manual publish under a non-`latest` dist-tag, then set the publisher.

## License

MIT OR Apache-2.0.
