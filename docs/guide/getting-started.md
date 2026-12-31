# Getting started

The website's version of this guide is https://glyphlang.io/start/.

## Start a project

Glyph is on npm, so the quickest start needs nothing installed beyond Node:

```sh
npx @glyphlang/glyph init hello
cd hello
npm install
npx glyph run
# hello from glyph
```

`npx @glyphlang/glyph init hello` fetches the compiler, a small launcher plus a
prebuilt binary for your platform, and runs it once to scaffold the project.
`npm install` then installs the versions the scaffold pinned into the project's
own `node_modules`, so from here on `npx glyph` runs the project's compiler and
not whatever is on your `PATH`.

The scaffold writes seven files:

- `src/main.glyph`, the program.
- `package.json`, which pins `@glyphlang/glyph` exactly (no `^`) along with the
  `typescript` and `tsx` Glyph uses to type-check and run the TypeScript it
  emits. Its `"glyph"` key marks the project root, and its `start` and `build`
  scripts call `glyph run --` and `glyph build src --out dist`.
- `src/.types/README.md`. An npm package that ships its own types, or has an
  `@types/...` package installed, needs nothing in `.types/`; the directory is
  for a package that ships no types.
- `.gitignore`, covering `dist/` and `node_modules/`.
- `AGENTS.md` and `.mcp.json`, for coding agents. `AGENTS.md` points at
  `glyph llms`, which prints the core guide for agents offline, and
  `.mcp.json` registers `glyph mcp` so an agent can ask the compiler for types
  and references. It starts the server with
  `npx -y @glyphlang/glyph@<version> mcp`, where the version is the one
  `package.json` pins. npx uses the project's install when it is that version
  and downloads that version otherwise, so the server is the compiler that
  builds the project. `glyph upgrade` moves both.
- `.vscode/extensions.json`, which recommends the Glyph extension. VS Code,
  Cursor, Windsurf and VSCodium read it and offer to install the extension when
  you open the folder.

`src/main.glyph` is:

```glyph
module main

import std/io

fn main(argv: Array<string>) -> number {
  io.println("hello from glyph")
  return 0
}
```

`glyph run` with no path runs the current project. It type-checks the program,
compiles it to TypeScript, and runs `main(argv)` via `tsx`. To pass arguments,
put them after `--`, which is where `glyph` stops reading its own flags:

```sh
npx glyph run -- one two three
```

or `npm start -- one two three`.

This page shows `glyph` from here on; inside a project that is `npx glyph`.
For a page in a browser rather than a program under node, the layout differs:
see "Running Glyph in a browser page" in
[`AGENTS.md`](../../AGENTS.md#running-glyph-in-a-browser-page), which `glyph
llms` prints.

## Installing globally

To have `glyph` on your `PATH` everywhere, install it globally. Running a file
outside a project also needs `tsx` and `typescript` where Glyph can find them,
so install those too. TypeScript 5 or later is what `glyph doctor` checks for,
and what `glyph build` itself needs; the floor the emitted code and its runtime
need, compiled in your own project, is 4.9, for the `satisfies` a destructuring
`let` writes.

```sh
npm install -g @glyphlang/glyph
npm install -g tsx typescript
glyph doctor                    # confirm the toolchain is ready
```

### Building from source

If you are working from the repository (or your platform has no prebuilt
binary):

```sh
cd glyph-compiler
cargo build --release
# the binary is target/release/glyph
```

Put `target/release` on your `PATH`, or invoke it directly.

## Running a single file

A program does not need a project. Create `hello.glyph`:

```glyph
module hello

import std/io

fn main(argv: Array<string>) -> number {
  io.println("hello from glyph")
  return 0
}
```

Run it:

```sh
glyph run hello.glyph
```

Arguments after the file are passed through as `argv`:

```sh
glyph run hello.glyph one two three
```

`main` returns a `number`, the process exit code.

Returning from `main` sets that code but does not force the process to stop. It
stops when there is nothing left to wait for, which is Node's own rule. A
program that only computes and prints exits the moment `main` returns; a program
that started a server or scheduled a timer keeps running until that work is
done. See [long-running programs](#long-running-programs) below.

`glyph run` reports every diagnostic `glyph build` would report on the same
directory, warnings included, and prints them after the program's output with a
one-line count. A sibling module that failed to compile does not stop the run
(it is simply not importable), but its errors are still printed, so `run` and
`build` never disagree about what is wrong with your tree.

## The commands

| Command | What it does |
|---|---|
| `glyph init [dir]` | Scaffold a runnable starter project (`src/main.glyph`, `src/.types/README.md`, `package.json`, `.gitignore`, `AGENTS.md`, `.mcp.json`, `.vscode/extensions.json`). `--template web` starts an HTTP server, `--template lib` a library |
| `glyph check [path]` | Type-check a file or a tree without running it or writing output |
| `glyph check --json [path]` | The same diagnostics as a JSON object on stdout, for tools and agents |
| `glyph check --agent [path]` | The `--json` object plus, per diagnostic, the repair constraints an edit must keep and the `glyph_symbol` description of every symbol the diagnostic names |
| `glyph run [path] [-- args]` | Type-check, compile, and run a program. With no path it runs the current project; a path is a `.glyph` file, or a directory whose `main.glyph` is the program, the same spelling `glyph build` takes. Arguments go after `--` |
| `glyph build <src> --out <dir>` | Compile a source tree to TypeScript, type-checked with `tsc --strict`, running every `@example` and `@doc @run` test |
| `glyph build <src> --out <dir> --no-test` | Skip the `@example` and `@doc @run` tests |
| `glyph fix [path]` | Apply the repairs the compiler fully determines: drop unused imports, take a did-you-mean the checker computed for an arm head or a field name. It says what it applied and what it declined, with the reason. A non-exhaustive `match` is reported, not repaired |
| `glyph fmt [path]` | Format files in place (the one canonical layout) |
| `glyph fmt --check [path]` | Check formatting for CI: writes nothing, exits non-zero if any file is unformatted |
| `glyph canonical <file>` | Print the agent canonical view (stable line numbers + per-declaration fingerprints) |
| `glyph publish [dir]` | Audit-gate, build, and type-check a package for `npm publish` |
| `glyph doctor` | Check the JavaScript toolchain (node/tsx/tsc present + new enough), and report this compiler against the latest published release. `--offline` skips the registry lookup |
| `glyph upgrade [dir]` | Move the project's pinned Glyph version to the latest release and `npm install` it. `--to <version>` for a specific one, `--dry-run` to preview |
| `glyph lsp` | Run the language server (an editor extension spawns this) |
| `glyph mcp [root]` | Run the MCP server over stdio, exposing the compiler's analysis to an agent as tools |
| `glyph query <tool> ...` | Ask one of those tools from the command line and print its JSON. `--root <dir>` names the project (default: the current directory) |
| `glyph llms` | Print the core guide for agents offline: the workflow, the rules that cause most errors, the ten common errors. `--topic language` is the language on one page. `--list-topics` and `--topic <name>` reach the full `AGENTS.md` reference one section at a time, and `--full` prints all of it; alias `glyph docs` |
| `glyph --explain <code>` | Long-form explanation and fix for an error code |
| `glyph --update` | Move this installed compiler to the newest published release. `--update-dry-run` to preview. Only a global npm install is touched, checked against `npm root -g`; a project's own `node_modules` is pointed at `glyph upgrade`, and anything else is told what to run |

### Asking the compiler a question

`glyph query` is one verb per MCP tool, so an agent (or you) with no MCP client
reaches the same answers. Each verb takes the tool's own arguments as flags and
prints the tool's JSON on stdout.

```sh
glyph query symbols --query order                  # find a declaration by name
glyph query symbol --entity orders::Order          # its kind, fields, variants, signature
glyph query assignable --path src/main.glyph --from 'Nullable<int>' --to int
glyph query impact --entity orders::Order --change change_signature_type
glyph query diagnostics --path src/main.glyph
glyph query hover --path src/main.glyph --line 12 --character 6
glyph query definition --path src/main.glyph --line 12 --character 6
glyph query references --path src/main.glyph --name Order
glyph query variants --path src/main.glyph --name OrderStatus
```

A question the compiler answers exits 0 with the JSON. A question it refuses,
such as a symbol the project does not hold or a type spelling that does not
parse, writes the reason to stderr and exits 2.

`glyph query assignable` is the one with no counterpart anywhere else: it asks
the checker's own comparison whether a value of one type can go where another
is declared. `WILL_FAIL` means a rule refuses the pairing, and the answer names
the code you would get. `COMPATIBLE` means a rule read it and accepted.
`UNDETERMINED` means no rule covers it, so Glyph reports nothing and only `tsc`
on a full `glyph build` would see a mismatch. The third is not a softer version
of the second, and the tool never rounds one to the other.

The scaffolded `package.json` pins `typescript` and `tsx` in `devDependencies`,
so after `glyph init` you can run `npm install` in the project to get a
consistent toolchain locally (instead of, or in addition to, the global install
above) — everyone on the team then builds against the same TypeScript.

It pins Glyph itself the same way, and **exactly**, with no `^`. Before 1.0 a
0.1.x release may add a diagnostic that rejects code which compiled yesterday,
which is usually the point of the release; a floating range would let that reach
you through an `npm install` you ran for some unrelated reason. Commit the
`package-lock.json` alongside it and a clone builds with the toolchain you
tested. When you want a newer compiler, ask for one:

```sh
glyph doctor            # is there a newer release?
glyph upgrade --dry-run # what would change
glyph upgrade           # move the pin and install it
glyph build src --out dist
```

`glyph upgrade` rewrites one line of `package.json`, moves the version in
`.mcp.json` to match, and runs `npm install`. It
prints the release-notes link, and building after it is on you: a new release is
allowed to report diagnostics the project did not have before.

`glyph --update` is the other command, and it is a flag rather than a subcommand
because the split is a rule: flags act on the tool (`--version`, `--explain`,
`--update`), subcommands act on your code. Use it when the compiler on your
`PATH` is what is behind, rather than a project's pin:

```sh
glyph --update --update-dry-run   # what it would run
glyph --update                    # npm install -g the newest release
glyph --version                   # confirm which binary you now have
```

It moves a global npm install and nothing else. A compiler reached through
`npx`, built out of a Glyph source tree, or at a path it cannot classify gets
the command printed and nothing overwritten. It does not claim success either,
because npm can exit zero having skipped an `optionalDependency` it could not
fetch, so the check it names is `glyph --version`.

`glyph build` type-checks and runs your `@example`s by default; `--no-tsc`
skips the `tsc` pass and `--no-test` skips the examples. `--no-tsc` is the same
flag on all three of `build`, `check`, and `run` (`--no-check` is its old
spelling on `build` and `run`, still accepted). The example runner needs `tsx`
on `PATH`; if it is missing on a project that has examples, the build fails
rather than reporting a pass it never checked.

## Editor support

The VS Code extension launches `glyph lsp` and gives you live diagnostics,
hover types, go-to-definition, completion, and format-on-save. Install it from
the Marketplace:

```sh
code --install-extension chadetov.glyph-vscode
```

Point `glyph.serverPath` at your `glyph` binary if it is not on `PATH`. For
format-on-save, other editors, and troubleshooting, see the
[editor setup guide](editor-setup.md).

## Tests live next to the code

Glyph runs example tests on build. Add an `@example` above a function and it is
checked every time you run `glyph build`:

```glyph
@example double(21) == 42
fn double(n: number) -> number {
  return n * 2
}
```

## Long-running programs

A server, a watcher, a bot: anything driven by events rather than by one pass
through `main`. These work the way they do in Node. `main` sets things up and
returns, and the process stays alive as long as something is holding it open.

```glyph
module main

import std/io
import net { createServer }

fn main(argv: Array<string>) -> number {
  let server = createServer(fn(socket) {
    mut socket.write("hello\n")
    mut socket.end()
  })
  mut server.listen(4000, fn() {
    io.println("listening on 4000")
  })
  return 0
}
```

`net` is a Node builtin and imports like any other. The compiler ships ambient
types for it, so nothing is installed and no declaration file is written. See
[`external-imports.md`](external-imports.md) for the full list and for what to
do about a package that ships no types.

Two things to know about the shape.

The `return 0` runs immediately, long before the first client connects. It is
the exit code the process will eventually leave with, not a statement about when
it leaves.

Anything that fails after `main` has returned has to set its own exit code,
because `main`'s return value is already spent. A listener that cannot bind its
port is the common case, and without this the process drains its event loop and
exits 0, reporting success for a server that never started:

```glyph
mut server.on("error", fn(err) {
  io.eprintln("cannot listen on 4000: ${err.message}")
  process.exit(1)
})
```

A program that schedules rather than listens uses `std/timers`
(`timers.every`, `timers.after`, `timers.cancel`), and one that talks to a
WebSocket uses `std/websocket`. Both keep the process alive the same way a
listening socket does.

Two worked examples: `examples/apps/chat` is a chat server holding several TCP
clients at once, and `examples/apps/discord` is a gateway client with a
heartbeat, resume, and reconnect backoff. Both keep the parts that do not touch
the network separate and tested with `@example`, and neither contains a line of
TypeScript.

## Next

- A guided build of something real: [`tutorial.md`](tutorial.md).
- Coming from TypeScript: [`for-typescript-developers.md`](for-typescript-developers.md).
- The language reference: [`../language/spec.md`](../language/spec.md).
- Error codes and fixes: [`../error-codes.md`](../error-codes.md).
