<!-- Markdown copy of https://glyphlang.io/agents/, generated from the same source as the page. Last changed 2026-12-31. -->

For agents and tool builders

# The compiler's interface for agents

An agent can ask Glyph's compiler what a symbol is, what an edit will break, and why a build failed, and get JSON back. `glyph mcp` serves eighteen tools over stdio, each one also a `glyph query` verb. It lists six by default and reaches the rest through `glyph_query`, and `glyph llms` prints a short guide to the workflow.

## Set it up

`glyph init` writes this `.mcp.json` into a new project, and `glyph agents` writes it (with an `AGENTS.md` pointing at `glyph llms`) into an existing one. Any MCP client that reads the file launches the server; there is no port and no daemon.

.mcp.json, as glyph init writes it

```
{
  "mcpServers": {
    "glyph": {
      "command": "npx",
      "args": ["-y", "@glyphlang/glyph@0.1.304", "mcp"]
    }
  }
}
```

## One call, with its real answer

A file reads a field that its record doesn't declare (`u.naem`). The agent calls `glyph_diagnostics` and gets the compiler's own diagnostic, with the fields the record does declare and the record that owns them. This is the tool's output on 0.1.229, trimmed only where marked.

request

```
{
  "method": "tools/call",
  "params": {
    "name": "glyph_diagnostics",
    "arguments": {
      "path": "src/user.glyph"
    }
  }
}
```

result

```
{
  "diagnostics": [ {
    "code": "E0210",
    "severity": "error",
    "stage": "typecheck",
    "message": "type `U` has no field
      `naem`; did you mean `name`?",
    "alternatives": ["name", "email"],
    "alternatives_kind": "fields",
    "cause": "user::U",
    "entity": "user::greet",
    "file": "user.glyph",
    "range": {
      "start": { "line": 9, "col": 10 },
      "end": { "line": 9, "col": 16 } },
    ...
  } ],
  "member": true,
  "member_detail": null,
  "module": "user",
  "not_run": [
    { "what": "tsc", ... },
    { "what": "E0104, ...", ... },
    { "what": "E0400, ...", ... } ],
  "path": "src/user.glyph",
  "project_root": "src",
  "unindexed": []
}
```

`not_run` names what this check did not cover, so an empty `diagnostics` list can't be mistaken for a full build. Without an MCP client, `glyph query diagnostics --path src/user.glyph` prints the same JSON. The full tool list, with every verb, is on [the MCP page](https://glyphlang.io/mcp/).

## Before an edit: what will it break?

`examples/apps/csvql` is an eleven-file CSV query engine with a four-case union, `Value`. Asked what adding a fifth case does, `glyph_impact` lists 10 `match` sites in 4 files: 8 `WILL_FAIL` and 2 `ABSORBS`, where a catch-all arm will swallow the new case and keep compiling. Adding the case gives exactly 8 `E0200` errors, at those 8 sites. The 2 absorbing sites stay silent, which is why the answer names them.

the same question on the command line

```
glyph query impact --path value.glyph --entity value::Value \
  --change add_variant --variant Blob
```

## First: the map of the project

`glyph_map` answers in one call what an agent would otherwise read every file for: one line per module with the project modules it imports and the names it exports, grouped by kind. Names come first because the map stays in the agent's context for the rest of the session; `glyph_exports` gives the signatures of the module you are about to touch, and `signatures: true` with `under` puts one directory's in the map. A whole-project request for signatures is refused with the two calls that answer it. On `examples/apps/csvql` (11 modules, 2,793 lines) the answer is 1,731 bytes.

$ glyph query map, four of csvql's eleven lines

```
catalog  types: ColType, ColumnSpec, TableSpec, CatalogFile  fns: table_named,
  column_named, column_index, column_names, is_numeric
csv  imports: fail  types: Sheet  fns: read
exec  imports: bind, fail, plan, table, value  types: Rows  fns: run, sources
plan  imports: bind  types: Plan  fns: schema, build
```

## Five questions to ask before an edit

Each is a tool on Glyph's MCP server and a `glyph query` verb on the command line. The answers below come from running them on `examples/apps/csvql`, trimmed to the fields shown; lines are 0-based, as the JSON gives them.

### [What will break if I change this function?](https://glyphlang.io/answers/impact/#see-it)

1. `glyph_impact` takes the change as well as the name. Changing how many parameters `looks_like_int` takes breaks six sites, each listed with the error it will raise: one caller and the function's five `@example` tests. A site that keeps compiling and goes wrong comes back `ABSORBS`, and one that stays correct comes back `SAFE`.

  $ glyph query impact --entity table::looks_like_int --change change_arity

```
WILL_FAIL  table::coerce_cell     null     E0213  line 95
WILL_FAIL  table::looks_like_int  example  E0213  line 45
WILL_FAIL  table::looks_like_int  example  E0213  line 46
WILL_FAIL  table::looks_like_int  example  E0213  line 47
WILL_FAIL  table::looks_like_int  example  E0213  line 48
WILL_FAIL  table::looks_like_int  example  E0213  line 49
```

### [Which tests exercise this behaviour?](https://glyphlang.io/answers/impact/#tests)

2. Under `change_behavior`, `glyph_impact` walks every caller of a function, and its `examples` list names the tests that reach it. Thirteen reach `is_digits`, through `looks_like_int` and `coerce_cell`, and none reaches `build` or anything above it. Only Glyph's own tests count: `@example` lines and `@doc` fences tagged `glyph @run`. A field read or a `match` arm inside a test is not indexed.

  $ glyph query impact --entity table::is_digits --change change_behavior

```
examples:
  CALLED  table::looks_like_int  looks_like_int("42") == true
  CALLED  table::looks_like_int  looks_like_int("-7") == true
  CALLED  table::coerce_cell     coerce_cell("int", "42") == Some(Num({ n: 42 }))
  ... 10 more, 13 in all, each one CALLED
uncovered: ["table::build", "main::load_table", "main::load_tables",
            "main::answer", "main::main"]
```

### [Is there already a function that does what I need?](https://glyphlang.io/answers/ask-the-compiler/#is-there-already-a-function-for-this)

3. `glyph_signatures` searches by type, not by meaning. Asking for `fn(string) -> bool` finds 13 exact matches, and two of them show why the names still matter: `sql::is_digit` tests one character and `table::is_digits` a whole string. Built-in methods are searched too, named like `string#trim`; the one string method of this shape, `isWellFormed`, is left out because the `es2022` library a build compiles against doesn't have it.

  $ glyph query signatures --path table.glyph --type 'fn(string) -> bool'

```
EXACT         table::looks_like_int  importable_from_scope: true
EXACT         sql::is_digit          importable_from_scope: false
EXACT         table::is_digits       importable_from_scope: true
EXACT         std/fs::exists         importable_from_scope: true
ASSIGNABLE    std/nullable::is_null  importable_from_scope: true
... 9 more
totals: {"ASSIGNABLE": 1, "EXACT": 13, "UNDETERMINED": 0}
```

### [Which callers are affected?](https://glyphlang.io/answers/ask-the-compiler/#the-other-direction-what-does-this-depend-on-and-what-does)

4. `glyph_references` splits every edge into a symbol by relation: `CALLS`, `REFERENCES` for a use that is not a call, and `FIELD_ACCESS` when you ask about a field. `value::is_null` has seven calls in two files. A file that does not parse is listed under `unindexed`, so an empty list there means every file was read.

  $ glyph query references --path value.glyph --name is_null

```
CALLS       exec::holds      exec.glyph   line 51
CALLS       exec::holds      exec.glyph   line 51
CALLS       exec::hash_join  exec.glyph   line 80
CALLS       exec::hash_join  exec.glyph   line 94
CALLS       exec::column_of  exec.glyph   line 117
CALLS       value::equal     value.glyph  line 139
CALLS       value::equal     value.glyph  line 139
REFERENCES  value::is_null   value.glyph  line 43
unindexed: []
```

### [Can I make this change without violating existing contracts?](https://glyphlang.io/answers/ask-the-compiler/#the-second-question-an-agent-asks)

5. Here a contract is what the compiler enforces: types, exhaustive matches and the `@example` tests. Glyph has no pre- or postconditions. Widening the first parameter of `coerce_cell` from `ColType` to `string` keeps every caller compiling, which `glyph_assignable` confirms, and `glyph_impact` lists the nine call sites. The function's own `match` over that parameter stops being exhaustive, so the language server's edit gate refuses the edit.

  $ glyph query assignable --path table.glyph --from catalog::ColType --to string

```
"verdict": "COMPATIBLE"
```

  the edit gate, `glyph/applyEdit`, given the same change

```
"ok": false,
"rejected": "verification_failed",
"diagnostics": [
  { "code": "E0218", "message": "non-exhaustive match on `string`:
      no catch-all for the other values ..." },
  { "code": "E0106", "message": "unused import `ColType` ..." } ]
```

## Before changing a member or a function: who depends on it

`glyph_implementations` (`glyph query implementations`) lists every value that implements a record of functions or a function type, the job an interface does in TypeScript, and with `member` what each one supplies for that field. `glyph_calls` (`glyph query calls`) gives who calls a function and what it calls, 1 to 3 levels deep, including calls through a field of a record of functions, which reach every implementation.

## Before editing: the plan

`glyph_plan` (`glyph query plan --entity <module::name> --change <kind>`) is the default call before an edit. Name the change you intend, such as `add_variant` with `variant`, and it lists every site to edit in order: the declaration, the implementations, then the callers, with the sites that would absorb a new variant first. Each entry has a one-line edit, the consequence and the query behind it, so a site you want to know more about is one call away.

For a rename, a new variant, a new member, or an added or removed parameter, `glyph_refactor` (`glyph query refactor --kind <kind> --entity <module::name>`) writes those edits as a patch, with what `glyph_verify` would report on the patched tree. Each new arm, required field and new argument is `todo("...")`, which stays an error (E0273) until you write its value. `glyph refactor` applies the patch to every file or to none.

## After every edit: verify

`glyph_verify` (`glyph query verify --path <file>`) is the call after each edit. It checks the files you changed and every module that imports them, so a caller the edit broke in another file is in the same answer, with its `next` query. When nothing is wrong the answer is one line: clean, how many files it checked, and the checks it left to `glyph check`. Otherwise it opens with a summary: the counts and the files it looked at. On `examples/apps/csvql` a call on `fail.glyph` checks 9 files in 40 ms once the server is warm. It runs Glyph's own checker only and says so; `glyph check` adds `tsc --strict` and the `@example` tests, and is the last call before you finish.

## After a red build: what does the fix have to keep?

`glyph check --agent` prints `check --json`'s diagnostics with two more keys on each. `constraints` lists what a repairing edit must not break; for the typo above it reads "the record's fields are closed: `user::U` declares `name`, `email` and no others". `symbols` carries the `glyph_symbol` answer for every symbol the diagnostic names, so the next edit needs no second call. Where the fix is fully determined, `glyph fix` writes it.

## Reading the language offline

`glyph llms` prints the core guide: how to work, the rules that cause most errors, and the ten common errors. It is under 6 KB because harnesses put it in the agent's context on every turn, and it leaves the tools to their own schemas. `glyph llms --topic language` is the language on one page, to read before writing new code. The full reference is `glyph llms --full`, and `/llms.txt` on this site is the same document. It is cut into topics by its own headings: `glyph llms --list-topics` lists them, `glyph llms --topic std/array` prints one, and the MCP server serves each as a resource at `glyph://guide/<topic>`. `glyph llms --json` is that knowledge as data, read from the compiler's own tables: 110 diagnostic codes, 25 prelude names, 43 stdlib modules with 395 exports, 85 language decisions, and the eighteen tools. `glyph llms --negative` returns 172 wrong programs in 0.1.229 with the code each one draws, compiled when you ask. `scripts/check_llms_sync.py` fails when the diagnostic and reserved-word tables in the reference drift from the compiler's own.

offline entry points

```
glyph llms                  # the core guide
glyph llms --topic language # the language on one page
glyph llms --topic std/fs   # one topic of the full reference
glyph llms --list-topics    # every topic, with its size
glyph llms --full           # the whole reference, as prose
glyph llms --json           # the same, as data from the compiler's tables
glyph llms --negative E0200 # wrong programs that draw E0200
glyph --explain E0200       # the long explanation of one code
```

## Each piece in depth

- [Start here The MCP server Setup, the eighteen tools with their arguments, the glyph query verbs, and what the server doesn't do yet. Set up the server](https://glyphlang.io/mcp/)
- [Can my agent ask the compiler what a symbol is? glyph_symbol: a union's cases with the syntax that constructs each.](https://glyphlang.io/answers/ask-the-compiler/)
- [Can the compiler say what a change breaks first? Six change kinds, one verdict per site, and the csvql run above in full.](https://glyphlang.io/answers/impact/)
- [Does a failed build tell my agent how to fix it? check --agent, glyph fix, and a walkthrough with real output.](https://glyphlang.io/answers/repair-protocol/)
- [Is the agent's documentation generated? What glyph llms emits, where each number comes from, and what is still missing.](https://glyphlang.io/answers/generated-docs/)
- [Can an AI write a language it has barely seen? What carries over from TypeScript, and how the compiler covers the rest.](https://glyphlang.io/answers/ai-authoring/)
