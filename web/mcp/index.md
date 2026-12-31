<!-- Markdown copy of https://glyphlang.io/mcp/, generated from the same source as the page. Last changed 2026-12-27. -->

For agents · Model Context Protocol

# Wire your agent into Glyph's compiler

`glyph mcp` runs a **Model Context Protocol server** with eighteen tools over your project: a check to run after every edit, the list of edits a change needs, what a symbol is, what breaks if you change it, whether a value of one type can go where another is declared, what a declaration depends on, what a module exports, diagnostics checked inside the project, the type at a cursor, where a name is defined, every reference to it, every `match` site over a union, and symbol search. Each one is also a `glyph query` verb, so an agent with no MCP client asks the same questions and gets the same bytes.

## Why an agent wants this

An agent editing a codebase usually works blind. It reads files, guesses at types, and finds out whether it broke something only after a build. Glyph already answers those questions for an editor. `glyph mcp` gives an agent the same answers, straight from the compiler. Two of the tools answer questions an editor never asks: `glyph_symbol` returns a union's variants with the syntax that constructs each, which is what an agent needs before it writes the `match`, and `glyph_impact` answers what an edit breaks before the edit exists.

## Set it up

Any MCP client can launch it. Point the client at the `glyph` binary with the `mcp` subcommand, and pass your project root as an argument or run it from the project directory. It speaks MCP over stdio, so there's no port and no daemon.

mcp client config (generic)

```
{
  "mcpServers": {
    "glyph": {
      "command": "glyph",
      "args": ["mcp", "/path/to/your/project"]
    }
  }
}
```

On first connect the client calls `initialize` and `tools/list`. By default the server lists six tools: `glyph_map`, `glyph_plan`, `glyph_refactor`, `glyph_verify`, `glyph_symbol` and `glyph_query`. `glyph_query` takes `{ tool, arguments }` and runs any of the other twelve, answering exactly as that tool does; a test calls every tool both ways and requires the same bytes. `glyph mcp --all-tools` lists all eighteen by name, for an editor or a client that wants them. Since 0.1.270 the default server refuses a direct call to one of the twelve and names the `glyph_query` call that reaches it. Positions you send follow the LSP convention: a 0-based `line` and a 0-based `character` in UTF-16 code units. Diagnostic ranges come back the way `glyph check --json` prints them, with a 1-based `line` and `col` plus the byte `offset`.

Each tool's description says when to call it ("Before changing a type or function: ...", "After every edit: ..."), and a tool the default lists says only that, with one short line per argument. The full manual lives in `glyph llms --json` under `tools`, keyed by tool name, with each tool's `glyph query` verb beside it. That reply used to carry every manual: eleven tools, 31,446 bytes of description in a 45,509-byte reply. With sixteen tools in 0.1.261 it was 13,815 in a 29,369-byte reply. In 0.1.262 each description became two sentences, and the same sixteen tools came to 4,125 in a 19,679-byte reply. In 0.1.270 the default listing became the six tools above, and its reply fell from 25,838 bytes to 7,509. In 0.1.274 the core schemas were cut to one line per argument and the reply fell to 3,956 bytes. A test holds it to 4 KB, and the full listing to 30,000 bytes. Nothing was deleted. Every session pays for `tools/list` on connect and pays for the manual only when it asks. The same release made answers compact: `glyph_plan` gives each entry's place, edit, consequence and source query, and `verbose: true` adds the ranges and reasons. A 15-entry plan on a 78-module application fell from 10,093 bytes to 3,033. Each answer's fixed guarantee is stated once, in the manual, and `glyph_plan` and `glyph_refactor` end with `next`, the `glyph_verify` call for their files. [That document](https://glyphlang.io/answers/generated-docs/) is generated from the compiler's own tables, and a test fails the build if it names a tool this server does not serve.

## The eighteen tools

tools exposed by glyph mcp

```
// everything the compiler holds about one symbol: kind, identity,
// visibility, a record's fields, a union's variants with payloads and
// construction syntax, parameters and return, interface members,
// whether a `match` over it must be exhaustive, its `@example`.
// The identity reaches the stdlib: std/result::Result answers with
// Ok(T) and Err(E), and `path` is null beside the reason why
glyph_symbol(entity)                       // or (path, line, character)

// what breaks if you make one named change to one declaration:
// add_variant, remove_variant, rename, change_arity,
// change_signature_type, remove. One verdict per site
glyph_impact(entity, change)

// can a value of `from` go where a `to` is declared? Asked of the
// checker's own comparison. Each side is a `module::name` or a
// Glyph type spelling read in the scope of `path`
glyph_assignable(path, from, to)

// every diagnostic for one file, checked inside its project, in the
// shape `glyph check --json` prints, plus what was not checked
glyph_diagnostics(path)

// the type at a position: an expression, a declaration name, a
// parameter, an annotation, a variant, or a binding
glyph_hover(path, line, character)

// where the name is defined, following imports across modules,
// with the `module::name` so the answer chains into glyph_impact
glyph_definition(path, line, character)

// every edge into a symbol across the project, split by relation
// (CALLS, REFERENCES, GENERATED_FROM), each with its provenance
glyph_references(path, name)               // or by position

// every `match` site over one tagged union and which variants each
// site's arms name, with the union's own variants
glyph_variants(path, name)

// search top-level declarations and union variants by name, each
// entry with its identity, `pub`, kind and one-line signature
glyph_symbols(query)

// search by type instead: every project fn, function-typed const,
// typed stdlib export and built-in method (string#trim) that fits a function type, as EXACT,
// ASSIGNABLE or UNDETERMINED, with whether `path` can import it
glyph_signatures(type)                     // and optionally path, limit

// what one declaration depends on: every declaration its own source
// names, split by relation (CALLS, REFERENCES, FIELD_ACCESS), each
// edge with both ends and its provenance. The mirror of references
glyph_dependencies(entity)

// what one module makes visible to an importer: every `pub`
// declaration and every variant a `pub` union hoists, each with
// its identity, kind and signature
glyph_exports(module)

// every module of the project in one call, one line each: its
// imports and its exports' names grouped by kind. Call it first,
// then glyph_exports for the module you will touch. `under`
// narrows it to a path prefix; `signatures` adds them per export,
// and needs `under`
glyph_map()                                // or (path, signatures, under)

// after every edit: the files you changed and every module that
// imports them, checked with Glyph's own checker on the warm
// database. One line when clean; otherwise a summary, then each
// file's diagnostics with their `next` query. No tsc, no @example
// tests: glyph check stays the final word
glyph_verify(paths)

// what implements a record of functions or a function type: every
// value the checker held to it, across modules and second names.
// With `member`, the function or lambda each one supplies for it
glyph_implementations(entity)              // and optionally member

// who calls a function, or what it calls, 1 to 3 levels: direct,
// value and through_field edges, cycles marked, the depth budget
glyph_calls(entity, direction)             // and optionally depth

// before editing: every site one change needs, in order, each with a
// one-line edit, its consequence and the query behind it
glyph_plan(entity, change)                 // and new_name, variant or field

// a rename, a new variant, a new member, or an added or removed
// parameter written as a patch: one edit per plan entry, each value
// only you can write a todo, verify run on the patched tree in
// memory. It writes nothing; glyph refactor applies it
glyph_refactor(kind, entity)               // and the change's own arguments
```

## The check after every edit

`glyph_verify` takes the files you changed. It checks them and every module that imports them, directly or through another module, on the database the server keeps warm. An edit that changes an export's type is refused in the importer, so checking the edited file alone reports it clean. Here `prices.glyph` now returns a `string` and `cart.glyph` still stores the result in a `number`:

glyph query verify, summary and files

```
$ glyph query verify --path prices.glyph | jq -c '.summary, (.files[] | {path, role, codes: [.diagnostics[].code]})'
{"checked":2,"clean":false,"dependents":["cart.glyph"],"errors":1,"touched":["prices.glyph"],"warnings":0}
{"path":"prices.glyph","role":"touched","codes":[]}
{"path":"cart.glyph","role":"dependent","codes":["E0204"]}
```

Each diagnostic is the one `glyph check --json` prints, with its `next` query. A dependent lists its errors, and a warning only when it cites the edited files, such as an import of them. On `examples/apps/csvql` (11 modules, 2,793 lines), verify on `fail.glyph` checks it and its 8 importers in 53 ms on a fresh server and in 40 ms after an edit once the server is warm. It does not run `tsc --strict` or the `@example` tests, and every answer says so: finish with `glyph check`. When nothing is wrong the answer is one line, `{"checked":2,"clean":true,"not_run":["tsc","E0104","examples"]}`. On the command line it exits 1 when the answer is not clean.

## What implements a type, and who calls it

Glyph has no interfaces or classes. A record of functions does that job, as in `type PaymentProcessor = { charge: fn(number) -> string, cancel: fn(string) -> bool }`. `glyph_implementations` lists every record literal the checker held to that type: an annotated `let` or `const`, a factory's `return`, an argument, through any second name and in any module. With `member` it says what each one supplies for that field. A literal with the same keys that nothing held to the type is not listed; it is named under `not_counted`.

glyph query implementations, one member

```
$ glyph query implementations --entity pay::PaymentProcessor --member cancel | jq -c '.implementations[] | {path, line: (.range.start.line + 1), slot, factory, cancel: (.member.function // .member.supplied)}'
{"path":"src/pay.glyph","line":25,"slot":"return","factory":"pay::make_cash","cancel":"pay::cancel_never"}
{"path":"src/pay.glyph","line":56,"slot":"let_annotation","factory":null,"cancel":"pay::cancel_card"}
{"path":"src/pay.glyph","line":60,"slot":"let_annotation","factory":null,"cancel":"lambda"}
{"path":"src/pay.glyph","line":68,"slot":"argument","factory":null,"cancel":"pay::cancel_never"}
{"path":"src/shop.glyph","line":7,"slot":"const_annotation","factory":null,"cancel":"pay::cancel_card"}
```

`glyph_calls` walks the call graph 1 to 3 levels in either direction. A call through a field, `p.cancel(id)`, is a `through_field` edge to every function and lambda supplied for `cancel`, marked `may_call`. Here nothing calls `cancel_card` by name, and the field call in `refund` still reaches it:

glyph query calls, two levels in

```
$ glyph query calls --entity pay::cancel_card --direction incoming --depth 2 | jq -c '.edges[] | {depth, kind, from, to, line: (.range.start.line + 1)}'
{"depth":1,"kind":"through_field","from":"pay::refund","to":"pay::cancel_card","line":36}
{"depth":2,"kind":"direct","from":"pay::top","to":"pay::refund","line":74}
```

## The edit list for one change

`glyph_plan` takes the change you are about to make and gives back every site to edit, in the order to edit them: the declaration, then the values that implement it, then the callers, each by file and line. For a variant change the `ABSORBS` sites come first, because they keep compiling and nothing else will point at them. The changes are `rename`, `remove`, `change_signature_type`, `add_variant`, `remove_variant`, `add_member` and `change_field_type`.

The plan runs the tools above that answer that change and lists what they return. Each entry names its `source`, the query and the arguments it was asked with, so you can run that query to see more of one site. A test asks every source again and checks both directions: each entry is a site its source returned, and each site a source returned is an entry. Here a union gains a variant over three exhaustive matches and one with a catch-all:

glyph query plan, adding a variant

```
$ glyph query plan --entity status::Status --change add_variant --variant Refunded | jq -c '.plan[] | {path, line: (.range.start.line + 1), consequence, edit, source: .source.query}'
{"path":"src/status.glyph","line":25,"consequence":"ABSORBS","edit":"add an arm for `Refunded`, or confirm the catch-all is right for it","source":"variants"}
{"path":"src/status.glyph","line":3,"consequence":null,"edit":"add the variant `Refunded` to `Status`","source":"symbol"}
{"path":"src/status.glyph","line":9,"consequence":"WILL_FAIL","edit":"add an arm for `Refunded`","source":"variants"}
{"path":"src/status.glyph","line":17,"consequence":"WILL_FAIL","edit":"add an arm for `Refunded`","source":"variants"}
{"path":"src/view.glyph","line":6,"consequence":"WILL_FAIL","edit":"add an arm for `Refunded`","source":"variants"}
```

A `match` inside an `@example` is not a site any source holds, so it is not in the list. It is named under `not_counted`, which is every source's own list of what it does not hold, and `budget` says when `limit` cut a long plan.

## The plan, written for you

For a rename, a new variant, a new member, or an added or removed parameter, `glyph_refactor` writes the plan's edits as a patch. Each edit fulfils one plan entry and names it. The one edit the plan does not list is an import line a new arm needs, and it says why. A rename never touches a comment, a string or another declaration with the same spelling.

Some values only you can write, so the patch writes `todo("...")` for each: a new arm in every match the plan marks `WILL_FAIL` and before the catch-all of every `ABSORBS` match, a new required field in every record literal of the type, and a new parameter's argument at every call, `@example` calls included. Every use of `todo` is E0273, so the tree does not build until you replace each one. A removed parameter's argument is deleted, and an optional field changes only the declaration and lists each literal for you to review.

`verify` is `glyph_verify` run on the patched tree in memory, and `refused` lists what stops the patch: an invalid name, a collision, a type parsed from outside data, a file the index could not read, a removed parameter the body still reads, an argument whose call would be dropped, or a function whose signature a record field or a function type fixes. Changing a parameter's type, the return type or the order is refused, because each call site needs a decision: run `glyph_plan` for those. `glyph refactor` writes every file or none.

glyph refactor, adding a variant

```
$ glyph refactor add_variant --entity pay::Payment --variant Refunded --payload Receipt
7 edits across 3 files, 6 from the plan
1 import line the written arms need
5 `todo` arms to fill
nothing refused: `glyph refactor` writes this patch
wrote 3 files
verify: 5 errors, 0 warnings
  src/pay.glyph:19: [E0273] `todo("write the Refunded arm")` is an unfinished arm or value, as `glyph refactor` leaves it: replace it with the value this case needs
  ...
```

glyph refactor, adding a parameter

```
$ glyph refactor change_signature --entity calc::total --add-param factor:int --at 3
9 edits across 2 files, 12 from the plan
8 `todo` arguments to fill
1 `todo` in `@example` code, reported by `glyph check` and not by `verify`
nothing refused: `glyph refactor` writes this patch
wrote 2 files
verify: 7 errors, 0 warnings
  src/app.glyph:7: [E0273] `todo("pass factor")` is an unfinished arm or value, as `glyph refactor` leaves it: replace it with the value this case needs
  ...
```

The editor gets the same answers: `glyph lsp` serves `textDocument/implementation` and the call hierarchy from the same code.

## See it

A `tools/call` for `glyph_diagnostics` on a file with a field typo returns the compiler's own diagnostic, the same Rust type `glyph check --json` serializes, inside an envelope that also says what the check did not cover.

request

```
{
  "method": "tools/call",
  "params": {
    "name": "glyph_diagnostics",
    "arguments": { "path": "src/user.glyph" }
  }
}
```

result (the tool's JSON content)

```
{
  "path": "src/user.glyph",
  "module": "user",
  "project_root": "src",
  "member": true,
  "diagnostics": [
    {
      "code": "E0210",
      "severity": "error",
      "stage": "typecheck",
      "message": "type `U` has no field `naem`; did you mean `name`?",
      "help": "Check the field name for a typo,
        or add the field to the type.",
      "entity": "user::greet",
      "file": "user",
      "range": {
        "start": { "line": 9, "col": 10, "offset": 99 },
        "end":   { "line": 9, "col": 16, "offset": 105 }
      },
      "union": null,
      "missing_variants": null,
      "next": {
        "command": "glyph query symbol --entity user::U
          --path src/user.glyph",
        "tool": "glyph_symbol",
        "arguments": { "entity": "user::U",
          "path": "src/user.glyph" },
        "lists": "the fields and variants of `user::U`"
      }
    }
  ],
  "unindexed": [],
  "not_run": [ ... ]
}
```

The file is checked inside its project, so a wrong field on an imported record and a `match` missing arms over an imported union are reported here the way `glyph check` reports them. The answer also says what the tool could not cover. `member` says whether the project walk reaches the file. `unindexed` names project files that don't parse. `not_run` names the three checks `glyph check` makes and this one doesn't: `tsc`; `E0104` for an import naming no module, which needs the build's view of `node_modules`; and `E0400` for a failing `@example`, which is decided by running the emitted project. A test runs both surfaces on six projects and compares the JSON key for key, so the two can't drift.

When the repair reaches past the site, `next` is the query that lists the other sites, as a command and as the tool and arguments that answer it: every `match` over the union for an `E0200`, every caller of the function whose parameter refused an argument for an `E0211`, the record's fields for an `E0210`, the module's exports for an `E0105`. Its paths are relative to the server's root. `glyph check` prints the same query as a `next:` line, and the editor shows it under the message.

`glyph_references` is workspace-wide: ask about a symbol and you get its declaration, every use, and each importing module's `import` binding, across every file. It uses the same cross-file identity the editor's rename does.

## No MCP client? Same questions on the command line

Every tool has a `glyph query` verb taking the tool's own arguments as flags and printing the tool's JSON on stdout. An answered question exits 0; a refused one writes the reason to stderr and exits 2. `glyph query verify` is the one check among them and exits 1 when a file it checked has an error. The verbs route through the same entry point an MCP client reaches, and an integration test asks both surfaces the same question and compares the answers as text, so a verb that reformatted or summarized would fail it.

the same eighteen tools, without a client

```
glyph query symbol       --path src/main.glyph --entity orders::OrderStatus
glyph query impact       --entity orders::OrderStatus --change add_variant --variant Refunded
glyph query assignable   --path src/main.glyph --from 'Nullable<int>' --to int
glyph query diagnostics  --path src/main.glyph
glyph query hover        --path src/main.glyph --line 9 --character 6
glyph query definition   --path src/main.glyph --line 9 --character 6
glyph query references   --path src/orders.glyph --name create
glyph query variants     --path src/orders.glyph --name OrderStatus
glyph query symbols      --query order
glyph query signatures   --path src/main.glyph --type 'fn(string) -> string'
glyph query dependencies --path src/main.glyph --entity main::build
glyph query exports      --path src/main.glyph --module orders
glyph query map
glyph query verify       --path src/orders.glyph --path src/main.glyph
glyph query implementations --entity pay::PaymentProcessor --member cancel
glyph query calls        --entity pay::refund --direction incoming --depth 2
glyph query plan         --entity orders::OrderStatus --change add_variant --variant Refunded
glyph query refactor     --kind rename --entity orders::create --new-name place_order
glyph query refactor     --kind change_signature --entity orders::create --remove-param 2

// the same two, asked about a module the compiler carries
glyph query symbol       --path src/main.glyph --entity std/result::Result
glyph query exports      --path src/main.glyph --module std/result
```

## When the build is already red

The tools answer questions asked before an edit. After one, the thing to read is `glyph check --agent`, which prints `check --json`'s diagnostics with two more keys on each: `constraints`, the invariants a repairing edit has to keep, and `symbols`, the `glyph_symbol` answer for every symbol the diagnostic names, so the next edit needs no second call. On a `match` missing arms, the union's variants and their payloads arrive with the error. So does a sentence saying that an `else` arm would give up the guarantee the diagnostic protects. Where the repair is fully determined, `glyph fix` writes it and says what it declined. There is a [walkthrough of the whole loop](https://glyphlang.io/answers/repair-protocol/) with real output.

## Where it stands

### Shipping today

A `glyph mcp [root]` server over stdio with eighteen tools: `glyph_plan`, `glyph_refactor`, `glyph_verify`, `glyph_symbol`, `glyph_impact`, `glyph_assignable`, `glyph_diagnostics`, `glyph_hover`, `glyph_definition`, `glyph_references` (workspace-wide), `glyph_variants`, `glyph_symbols`, `glyph_signatures`, `glyph_dependencies`, `glyph_exports`, `glyph_map`, `glyph_implementations` and `glyph_calls`. Six are listed by default and `glyph_query` reaches the rest; `--all-tools` lists all eighteen. Each has a `glyph query` verb printing the same JSON. Answers come from the compiler's own queries, and every fact a tool does not hold is null beside a `<key>_absent` sentence saying why. Hover answers at a name declared in another module, so an imported function at its call site and a field read off an imported record both have a type. An entity identity reaches the stdlib. The prelude `Result` is `std/result::Result`, the module the resolver registers it under and the emitter imports it from. `glyph_symbol` on it answers with `Ok(T)` and `Err(E)`, and `glyph_exports` on `std/result` lists the surface. There is no Glyph source behind it, so `path` and `range` are null, with that reason given.

### On the way

The tools only read. `glyph_refactor` writes a patch for a rename, a new variant, a new member, or an added or removed parameter without writing a file, and `glyph refactor` on the command line applies it. Every other edit is yours, or `glyph fix`'s. The plan does not list a `match` inside an `@example` yet, so a new variant's arm there is named and left to you. The server rescans the project on each call, and it skips any file that doesn't parse. The default `tools/list` reply is 3,956 bytes and the core guide 4,389, which is still context every session pays for on connect.

Beside the tools, the server serves the agent guide as resources: `glyph://guide` is the core guide `glyph llms` prints, and `glyph://guide/<topic>` is one topic of the full reference. A resource costs nothing until a client reads it. Offline, [llms.txt](https://glyphlang.io/llms.txt) is the prose, `glyph llms --json` the same knowledge as data out of the compiler's own tables, and `glyph build --json` the batch path for coded diagnostics across a whole tree.
