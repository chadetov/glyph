# Step 7 — LSP

Status: **Shipped, with the editor/agent surface widened past v1.** The v1
deliverables (diagnostics, hover, go-to-definition, completion, format-on-save,
document + workspace symbols, the Q32 canonical agent view, and the Q29 gated
structured edit) all shipped, and so did the increments once tagged v1.1:
**workspace-wide rename and find-references** (identity by def-site for a local
binding, by `(module path, name)` for a module-level symbol, over an on-demand
cross-file index) and a **first-party MCP server** (`glyph mcp`) exposing the same
analysis to an agent. The two servers share the analysis functions and not a
database: the editor's truth is the buffer it last sent, the agent's is what is
on disk. The MCP server serves eighteen tools: `glyph_symbol`,
`glyph_impact`, `glyph_assignable`, `glyph_diagnostics`, `glyph_hover`,
`glyph_definition`, `glyph_references`, `glyph_variants`, `glyph_symbols`,
`glyph_signatures`, `glyph_dependencies`, `glyph_exports`, `glyph_map`, `glyph_verify`,
`glyph_implementations`, `glyph_calls`, `glyph_plan` and `glyph_refactor`, each with a `glyph query <tool>` CLI verb routed through the same `call_tool`
an MCP client reaches. Since 0.1.270 the default `tools/list` names six of them
(`glyph_map`, `glyph_plan`, `glyph_refactor`, `glyph_verify`, `glyph_symbol`
and the dispatcher `glyph_query`), and `glyph mcp --all-tools` lists all
eighteen. `glyph_diagnostics` reads the agent server's project
database, so a file is checked inside its project and answers with the same
structured diagnostic `glyph check --json` prints, from the same Rust type
(`glyph_lsp::diagnostic::Diagnostic`); hover answers a name declared in
another module from that module's own declaration, and definition follows
imports. Follow-ups: caching/incrementality of the workspace index, and a
rename *tool* on the MCP side. Full discussion in
`archive/glyph-lsp-discussion.md`.

## Increment 1 (shipped): diagnostics + formatting

The `glyph-lsp` crate (`crates/glyph-lsp/`, tower-lsp + tokio) is launched by
`glyph lsp` over stdio — the transport an editor extension spawns. It serves:

- **Diagnostics**: the list `glyph check --no-tsc --no-test` reports for each
  open document, the emitter's refusals (E0302 to E0305) included, published
  with its stable code (`E0xxx`), `help` text, and a UTF-16 line/character
  range. The front end publishes on every keystroke; the emitter's list follows
  once typing pauses for 300 ms and at once on open and save, and between runs
  the last one is carried through each edit. A change to one module republishes
  every other open document. A close clears the list. A parse failure
  short-circuits (no AST for later phases).
- **Document formatting** — returns the canonical `glyph fmt` layout as a
  whole-document edit; unparseable source is left untouched, matching the CLI.

The analysis (`analysis.rs`: `analyze` + a UTF-16 `LineIndex`) holds no protocol
types and is unit-tested without an LSP runtime; the diagnostic computation is a
synchronous call that never holds a lock or a non-`Send` value across an
`await`. Verified end to end with a real `initialize`/`didOpen` JSON-RPC
exchange (an `E0210` field-typo squiggle with the right range).

## Increment 2 (shipped): hover + go-to-definition

- **Hover** — the innermost typed expression under the cursor renders its type
  (`Array<number>`, `Result<User, string>`, `{ name: string }`, …) via a public
  `display_ty`, shown as a fenced `glyph` block.
- **Go-to-definition** — the name reference under the cursor resolves to its
  definition: a local binding or a module-level declaration jumps within the
  file; a prelude built-in yields nothing; cross-module targets await workspace
  support. Both reuse the resolution map and type-map side tables (a `TypeMap`
  iterator and a UTF-16 `LineIndex::offset` were added).

Verified end to end: hovering a literal shows `number`, and a call jumps to its
`fn` declaration.

## Increment 3 (shipped): completion

A flat candidate list the editor filters by prefix: Glyph keywords, the open
module's top-level declarations (and a union's variant constructors), and the
prelude names (`Result`/`Ok`/`Option`/`string`/`print`/…), each with an editor
icon kind. It falls back to keywords + prelude when the file does not parse —
exactly when completion matters most (mid-edit). Verified end to end (43
candidates including a module `fn`, a keyword, and prelude `Result`/`Ok`).

**The revised v1 LSP core is complete: diagnostics, hover, go-to-definition,
completion, and format-on-save.** Member completion after `.` is a refinement
left for later.

## Editor client (shipped): VS Code extension

`editors/vscode/` is a minimal VS Code extension (plain CommonJS, no build
step): a TextMate grammar for `.glyph` highlighting plus a Language Client that
launches `glyph lsp` over stdio (configurable via `glyph.serverPath`). `npm
install` then F5 brings up squiggles, hover, completion, and format-on-save.
This makes the language server actually usable in an editor — the "ship the
LSP" bar — and is the editor-support prerequisite for any external trial. Full
activation is verified by launching it in VS Code (cannot be exercised in CI).

## Increment 4 (shipped): document symbols + workspace symbol index (Q12)

- **Document symbols** — `textDocument/documentSymbol` returns the file outline
  (fn/component/type/const, with a union's variants nested), powering the editor
  outline, breadcrumbs, and in-file picker.
- **Workspace symbol index (Q12)** — `workspace/symbol` walks every `.glyph`
  under the workspace root (captured at `initialize`), parses each (parse-only,
  preferring an open buffer over disk), and returns all top-level declarations
  filtered by the query, each with its file location. This answers "what's
  importable from where" — verified across a two-file workspace (`alpha` from one
  file, `Bravo`/`CHARLIE` from another).

## Increment 5 (shipped): cross-module go-to-definition

Go-to-definition on an imported name now jumps into the *target file*: an
`ImportNamed` reference carries its module path and original name, which the
server resolves to a `.glyph` under the workspace root (`sub/b` →
`<root>/sub/b.glyph`, preferring an open buffer over disk) and locates the
declaration in. Within-file definitions still resolve locally; a `std/*` import
(no project source) or unresolved target yields nothing. Verified end to end: a
`greet` call in `app.glyph` jumps to its `fn greet` in `lib.glyph`.

Go-to-definition is now complete (within-file + cross-module). Navigation —
diagnostics, hover, both definition modes, completion, document + workspace
symbols, format-on-save — is the full editor experience minus rename/find-refs.

## Increment 6 (shipped): canonical agent view (Q32, tractable core)

`glyph_formatter::canonical_view(source) -> Result<String, _>` is the
agent-facing rendering of a file: the `glyph fmt` layout, every content line
tagged with a stable `Lddd` number, and a per-declaration content fingerprint
(FNV-1a/64 over the declaration's *canonical* bytes — invariant under
reformatting and whitespace, moving only when the declaration's content does;
the start is pulled back to cover any leading annotations). The line numbers are
decoupled from physical position (the `#`-prefixed fingerprint/header lines sit
*between* numbered lines), giving the future position mapper a stable coordinate.

It is one pure function with two surfaces: the `glyph canonical <file>` CLI
command and a custom LSP request `glyph/canonicalView` (`{ uri }` →
`{ content, error }`). Verified end to end over JSON-RPC (a `fn add` view with
its fingerprint) and by unit tests (numbering, per-decl fingerprints, stability
under reformatting, content-sensitivity, annotation coverage).

**This lands the tractable Q32 core.** The research-heavy parts — SSA-like value
renaming (`$0`, `$1`, …) and the bidirectional text↔canonical *position* mapper
— remain a deliberate v1.1 increment.

## Increment 7 (shipped): gated structured edit (Q29 reconciled)

The custom LSP request `glyph/applyEdit` (`{ uri, edits: [TextEdit] }` or
`{ changes: { <uri>: [TextEdit] } }` → `{ ok, content, contents, rejected,
uri, diagnostics, preexisting, stages, elsewhere }`) applies a set of standard LSP
text edits to one or more open documents and accepts them only if the edit
introduces no diagnostic anywhere in the project. On success it returns the verified new text (the
caller applies it and syncs through the normal `didChange`); on rejection it
changes nothing and returns, under `diagnostics`, what the edit would have
introduced. Under `preexisting`, on both answers, are the diagnostics the
file already had. This makes "the agent broke
the file" a structured rejection rather than a saved edit — the workflow the
manifesto's verifiability pillar is for.

**Q29 design reconciliation.** The original sketch was an `edit { … } @verify {
… }` *source-level* block, which is on CLAUDE.md's abandoned "signature-rich
direction" list. The shipped surface re-derives the idea in TS-family terms:
the edit is plain `TextEdit`s (no new language syntax) and the verification is
the compiler's own gate (`glyph check --no-tsc --no-test`'s list for every
module of the project, emitter included, since 0.1.133), not an
in-source annotation. The edit set is applied atomically — overlapping or
out-of-bounds ranges are rejected before anything is spliced.

The gate's scope, since 0.1.133, is every module of the edited document's
project (G310). A file's list depends on its siblings: renaming a `pub fn` a
sibling calls is E0105 in the sibling, a field rename is E0210 in a module that
reaches the record through another (D46), and deleting the last `import util`
makes `util` draw E0112. Until 0.1.133 the gate compared the edited file's list
only and accepted all three. Each other file's new and pre-existing diagnostics
come back under `elsewhere: [{ uri, diagnostics, preexisting, stages }]`, sorted by
URI, in that file's own coordinates, for every file whose list after the edit
is not empty. `ok` is true exactly when no file has a non-empty `diagnostics`.

A rename across a module boundary cannot pass a project-scoped gate one file
at a time, because each half breaks the other file. The `changes` form, LSP
`WorkspaceEdit.changes`'s shape, checks several documents as one change: every
candidate is swapped in, the project is read, and every buffer is swapped back,
under one hold of the workspace lock. In that form `diagnostics` and
`preexisting` are empty, every edited document is listed under `elsewhere`, and
`contents` (by URI) replaces `content`. A request giving both forms, neither,
or an empty `changes` is refused `invalid_params`; an edited document that is
not open is refused `document_not_open` with its URI under `uri`.

The gate's rule, since 0.1.132: the edit introduces no diagnostic, warnings
included; diagnostics the file already had are returned under `preexisting`
and do not refuse it. A file the edit did not touch has the same text on both
sides, so its diagnostics are matched on their exact ranges. An edited file's
list before the edit is mapped through it: each
`TextEdit` is one region, shrunk by the common prefix and suffix of the text it
replaced and its `newText`; a diagnostic the region overlaps or touches is
dropped, one after it moves by its length change, and one that strictly
encloses it (starts before it and ends after it, like an E0200 over the whole
`match` whose arm the edit changed) keeps its start while its end moves by the
length change. A candidate diagnostic
with the same code, severity, subject and range as an unmatched mapped one is
preexisting; any other is the edit's. The subject is the message with its
suggestion cleared: E0105's "(exports: …)" and "(did you mean …)", and the
"; did you mean …" of E0210, E0220 and the literal-value error. `help` is not
part of it. Without that, adding an export to a module, or a field to a
record, changed the suggestion in another file's existing error and the edit
was refused for an error it did not cause (record 88). So an error left in
text the edit rewrote is the edit's own, a defect that changed (a `match` now
missing two variants instead of one) is new, and an error that a fixed parse
error used to hide is new too. The same key applies to every file of the
project the gate checks. The verdict depends on how wide the edit is: replacing only
the `2` in an existing `hello(2)` arity error leaves it preexisting, while the
same result sent as an edit that reaches the diagnostic's edge is refused with
it. That errs toward refusing, so an agent sending whole-line edits should
expect the stricter answer. `ok: true` therefore means "this edit introduced nothing";
the file is clean only when `preexisting` is empty as well.

Since 0.1.142 the lint tier runs on a file whose only errors are type errors
(G313, record 88): it reads the resolution map and nothing the checker
decides, so it waits only for parse, symbols, imports and resolution to
produce no error. An edit that adds an unused binding to a file with an E0200
is refused with E0107, as it is on a clean file. The emitter still runs only
on a file with no error, because it is not hardened for an ill-typed program
(G322), so an edit to a file that already has an error can add an E0302 to
E0305 emitter refusal and still get `ok: true`; the refusal surfaces on the
edit that fixes the last error, and that edit is refused for it. Every verdict
says which stages ran on the candidate: `stages` on the single-form answer and
on each `elsewhere` entry is `["front", "lints", "emit"]` or a prefix of it
(`front` is parse through the type checker). `ok: true` claims nothing about
a stage the list leaves out. On a structural refusal nothing ran, and
`stages` is empty. In the `changes` form the top-level `stages` is empty too,
because that answer is about no one document; each edited document's stages
are on its `elsewhere` entry. When a file belongs to two projects, a stage
counts only if it ran in both. `glyph check`
and `glyph build` follow the same rule, so they report more warnings on a file
with a type error than 0.1.141 did, with no change to any exit code. Before 0.1.132 the
result had to have no diagnostics at all, so an edit to a file that already
had one was always refused. Running the `@example`/property tests as part of the gate is
a v1.1 enhancement; it needs the `glyph build`/test pipeline factored into a
library the server can call, since today `glyph-cli` depends on `glyph-lsp` (for
`run_stdio`), so the server cannot depend back on the cli's build code without a
dependency cycle. Verified end to end over JSON-RPC (an `a * b` edit accepted
with new content; a string-for-number edit rejected with `E0204`) and by unit
tests (single/multi-edit splicing, overlap and out-of-bounds rejection, the
clean-vs-broken gate).

**Step 7's v1 deliverable list is now complete:** diagnostics, hover types,
go-to-definition (within-file + cross-module), completion, format-on-save,
document + workspace symbols, the canonical agent view (Q32 core), and the gated
structured edit (Q29). The two remaining items are explicit v1.1 increments:

- **Q32 — SSA renaming + position mapper.** The canonical view (layout + line
  numbers + per-declaration fingerprints) ships above. What remains is the
  research-heavy tail: SSA-like value names and a bidirectional text↔canonical
  position mapper, so an agent's edit in canonical coordinates maps back to a
  buffer edit.
- **Q29 — test-gated `applyEdit`.** The typecheck gate ships; gating on the
  `@example`/property suite as well awaits the build-pipeline library extraction
  noted above.

Rename + find-references remain v1.1. The analysis will move onto the salsa
`glyph-db` queries for incremental multi-file work later (the substrate is
already there).

## Increment 8 (landed for 0.1.261): implementations and the call hierarchy

- **`textDocument/implementation`** and the MCP tool `glyph_implementations`.
  Glyph has no interfaces; a record of functions and a named function type
  fill that role. On a record type the answer is every record literal the
  checker held to it at a slot (an annotated `let` or `const`, a `return`, an
  argument, a field or element of a written literal, an attribute, a `mut`),
  through any second name (D46) and across modules. On a field name in the
  record's declaration, or with `member`, it is the value each one supplies
  for that field. On a function type it is every lambda or function name
  compared where the type is declared. The checker records each comparison it
  makes at a slot in `TypeMap::value_slots`, so a site is listed exactly when
  that comparison ran; the `implementation-sites` case in
  `check_exact_or_absent.py` checks that against the checker's own refusals.
  Literals that only fit the shape, values passed along, spreads, npm and
  `extern_ts` values and tests are named under `not_counted`.
- **`prepareCallHierarchy`, `incomingCalls` and `outgoingCalls`**, and the MCP
  tool `glyph_calls` (1 to 3 levels). Edges are `direct` (the `CALLS`
  relation), `value` (through a `const`, or a `let` no `mut` reassigns,
  initialized with the function's name) and `through_field` (a call through a
  field of a record of functions, reaching every implementation of that
  member, marked `may_call`). Recursion is marked as a cycle; a depth limit
  that cuts the answer is reported in `budget`.
- Both surfaces read one core (`mcp/hierarchy.rs`) and a test compares the
  editor's answers with the tools' over the wire. The server advertises
  `implementationProvider` and `callHierarchyProvider` at `initialize`.

## Increment 9 (landed for 0.1.262): the edit list for one change

- **Each tool description is two sentences**: when to call the tool, then
  what it answers. The rest is the tool's manual in `glyph llms --json`. The
  `tools/list` reply for sixteen tools fell from 29,369 bytes to 19,679, and
  a test holds it to 1,700 bytes a tool on average and 30,000 in all.
- **The MCP tool `glyph_plan`** (`glyph query plan`). It takes an entity and
  a change (`rename`, `remove`, `change_signature_type`, `add_variant`,
  `remove_variant`, `add_member`, `change_field_type`) and lists every site
  the queries that answer that change return, once, in edit order: the
  declaration, the implementations, then the callers, with the `ABSORBS`
  sites first for a variant change. Each entry names its source query and
  arguments, a one-line edit and the consequence the source states. The
  plan infers nothing; the `plan-sites` case in `check_exact_or_absent.py`
  checks both directions against the sources' own answers. There is no LSP
  request for it: it is an agent tool. Seventeen tools come to 21,100 bytes.
- `glyph_variants` and `glyph_impact`'s match sites carry `range`, the whole
  `match` expression, beside `line`.

## Increment 10 (landed for 0.1.263): the plan, written as a patch

- **The MCP tool `glyph_refactor`** (`glyph query refactor`) and the command
  `glyph refactor <kind>`. Kinds `rename` (a function, a type, a variant, a
  record field, a `const`) and `add_variant`. The tool asks `glyph_plan` for
  the same change and writes one edit per entry at the entry's own path and
  range; the only other edit is an import line a new arm needs. It writes no
  file: the answer holds the edits, a unified diff per file, the refusals
  with their sites, and `verify`, which is `glyph_verify` run on the patched
  tree held in memory. The command writes every file or none, and refuses a
  file whose content hash changed since the patch was computed.
- **`todo(note)` (D105, E0273).** A new arm is written as `V =>
  todo("...")`. Every use is an error, so the tree does not build until each
  arm is filled. The diagnostic's `next` is `glyph_symbol` on the arm's
  declared payload type.
- The `refactor-plan` case in `check_exact_or_absent.py` (78 cases) checks
  that the edits are the plan's entries plus named import lines, and that the
  verify computed in memory is the verify a real write gives. A field
  destructured in a pattern is refused at that site, because the plan does
  not list pattern sites yet (G860). `glyph_variants` names the tests that
  hold a `match` under `not_counted` (G858). Eighteen tools come to 22,216
  bytes.

## Increment 11 (landed for 0.1.264): a new member and a changed parameter list

- **`glyph_refactor` kind `add_member`** (`field`, `type`, `optional`). The
  declaration gets the field. For a required field every record literal the
  plan lists gets `f: todo("supply f")` as its last key, after any spread; a
  value passed on gets no edit and is listed under `forwarded`. For an
  optional field only the declaration changes, and each literal is listed
  under `review`. A required field on a type whose runtime check is used is a
  wire change, refused unless `allow_wire_change`.
- **Kind `change_signature`**, with `add_param` and `at`, or `remove_param`.
  The plan's entries are the declaration's name and each callee, so an edit
  starts at its entry and covers the list after it; `plan_entry` names the
  entry's own path and range. An added parameter gets `todo("pass name")` at
  every direct and `value` call, `@example` calls included; a removed one's
  argument is deleted. A function a record field or a function type fixes the
  signature of is refused at the slot, and so is a call through the field. A
  removed parameter the body reads, and an argument with effects (unless
  `drop_effects`), are refused. A type change, a return change and a reorder
  are not mechanical and are refused.
- The `refactor-plan` case gains four rows and stays one of 78. Eighteen
  tools come to 22,540 bytes.

## Increment 12 (landed for 0.1.270): a smaller agent surface

- **The default listing is six tools.** `glyph_map`, `glyph_plan`,
  `glyph_refactor`, `glyph_verify`, `glyph_symbol`, and `glyph_query`, which
  takes `{ tool, arguments }` and runs any of the other twelve through the
  same `call_tool`. The reply is 7,509 bytes, held under 8 KB by a test.
  `glyph mcp --all-tools` lists all eighteen. Under the default listing a
  direct call to one of the twelve is refused with the `glyph_query` call that
  reaches it. Agreement tests call every tool both ways and require the same
  text and error flag.
- **The core guide is 7,996 bytes**, held to 8,192. It drops its tool list,
  which repeated the schemas, and its step 4 gives `glyph_verify`'s exact call.
- **Compact answers.** `glyph_plan` answers each entry's place, edit,
  consequence and source query, and `verbose: true` gives the full form, which
  the `plan-sites` and `refactor-plan` cases check. Fixed guarantee paragraphs
  moved to each tool's `manual.guarantee` in `glyph llms --json`. `glyph_map`
  with `signatures` holds each module to 400 characters of export lines.
- **`next` on editing answers.** `glyph_plan` and `glyph_refactor` end with the
  `glyph_verify` call for the files they list or write.
- The fixed context a session reads at connect (instructions, `tools/list`
  and `glyph llms`) fell from 40,646 bytes to 17,463, about 10,200 tokens to
  4,400 at four bytes a token.

## Increment 13 (landed for 0.1.274): the agent surface, a second pass

- **Core schemas at one line per argument.** A core tool's description is its
  one sentence on when to call it, and each argument carries one short line or
  none; the manual in `glyph llms --json` holds the rest. `glyph_query` lists
  the tools it reaches with their arguments and a few words each. The default
  `tools/list` reply is 3,956 bytes (7,509 before), held to 4 KB by a test.
- **The core guide was cut to 5,217 bytes**, held to 6,144. It keeps the workflow, a
  short program, the rules behind the ten common errors and the errors
  themselves. The language on one page is the `language` topic
  (`glyph llms --topic language`, `glyph://guide/language`), a section of
  `AGENTS.md`, and the guide says to read it before writing new code.
- **No whole-project signatures.** `glyph_map` with `signatures` needs
  `under`; without it the request is refused in one line naming `under` and
  `glyph_symbol`. The default map is unchanged.
- **A clean verify is one line:**
  `{"checked":3,"clean":true,"not_run":["tsc","E0104","examples"]}`. The full
  shape comes back when there is a diagnostic or an unreadable file.
- **The guide points at the topic list.** It names no topic but `language`;
  `glyph llms --list-topics` lists them, `language` first. The guide is
  4,389 bytes.
- **The instructions hold what the guide does not:** the guide pointer, the
  update commands, and the project root with the relative-path rule. They
  are 746 bytes in a marked project (1,936 before), held to 1 KB.
- The fixed context a session reads at connect (instructions, `tools/list`
  and `glyph llms`) fell from 17,441 bytes to 9,091, about 4,360 tokens to
  2,270 at four bytes a token. A client adds framing per tool schema, so the
  tokens it counts run higher.

## Updates from brainstorm session 1 (2026-05-26)

- **Q5 → hybrid compiler architecture.** The typechecker is built around salsa-style queries from day one (in step 4). Step 7's 4-week LSP budget is preserved — diagnostics, hover, and go-to-def reuse the existing compiler queries; no compiler refactor needed before LSP work starts.

## Updates from brainstorm session 2 (2026-05-26)

- **Q32 → LSP exposes virtual agent view.** The LSP must serve a virtual document `agent://file.glyph.canonical` for any open Glyph file. The canonical document has stable line numbers (`L001`, `L002`, ...), SSA-like value names (`$0`, `$1`, ...), and a `@hash:blake3:...` per declaration. Agents query the LSP RPC for the canonical form. **Scope addition for v1**: the canonical-document generator (a normalized AST printer with stable numbering) plus the bidirectional position mapper (text position ↔ canonical position).
- **Likely scope expansion**: if Q29 (structured edit API) lands as Option B (LSP RPC), the LSP also exposes an `applyEdit` operation that accepts `edit { ... } @verify { ... }` blocks and returns `{ ok, rejected, reason }`. Decide Q29 in session 3.
- **Revised estimate**: 4 weeks holds for diagnostics + hover + go-to-def + completion + format-on-save. With Q32's virtual document, realistic estimate is **5–6 weeks**. If Q29 lands as LSP RPC too, **6–8 weeks**.

## Updates from brainstorm session 3 (2026-05-26)

- **Q12 → discoverability via LSP workspace indexing.** "What's importable from where" is answered by the workspace symbol index. No dedicated CLI command needed in v1.
- **Q29 → confirmed as LSP RPC (`applyEdit`).** Agents call the LSP with an `edit { ... } @verify { ... }` block; the LSP either applies it atomically or returns a structured rejection (`{ ok: false, failed: "all_tests_pass", counterexamples: [...] }`). This is the workflow that makes "the agent broke the file" structurally impossible.
- **Estimate confirmed at 5–6 weeks** (with Q29 lands in v1, possibly stretching to 6–8 if `applyEdit` semantics get complicated).

**Step 7 v1 deliverable list:**
1. Diagnostics (Elm-quality bar, from Q6)
2. Hover types
3. Go-to-definition (cross-module via D15 full-path imports)
4. Completion
5. Format-on-save (calls `glyph fmt`)
6. Virtual document `agent://file.glyph.canonical` (Q32)
7. `applyEdit` RPC for structured edits (Q29)
8. Workspace symbol index for discoverability (Q12)

**Update (0.1.11): rename and find-references shipped, workspace-wide** (see `docs/roadmap/releases.md` §0.1.11). The scope debate below is kept as the record of how it was decided.

## What the original strategy said

> Ship the LSP (4 weeks). Non-negotiable. Diagnostics, go-to-definition, hover types, autocomplete, rename, find-references. Use tower-lsp if you're in Rust. Make it fast.

## What's right about it

No LSP, no adoption. TypeScript developers don't evaluate languages by reading manifestos — they install the extension, type three characters, and judge on whether the completion popup feels alive. If hover doesn't show types in under ~50ms they assume the project is unserious. `tower-lsp` is the right choice if the compiler is Rust; don't reinvent the protocol layer.

## What's wrong about it

**Four weeks is a fantasy budget for that feature list.** Diagnostics and hover are achievable. Go-to-definition across modules with the full-path import rule is actually easier than in TS because barrel files are banned. But **rename** and **find-references** done correctly require a project-wide symbol index with incremental updates, and **incremental compilation is the part that eats months, not weeks**. If rename ships in four weeks it will be textual and will corrupt code on the first edge case — which is worse than not shipping it at all.

**"Make it fast" is not a spec.** The number that matters for TS-developer retention is keystroke-to-diagnostic latency on a warm file. Without a budget, the team ships something that feels fast on the maintainer's M3 Max and dies on a reviewer's work laptop.

**Formatter-on-save is missing from the original list and belongs in v1.** Given that diff stability is one of the four pillars, an LSP that doesn't format on save out of the box undermines the pillar on day one. Cheap to ship; the demo value is enormous — a TS developer pastes messy code, hits save, watches it snap into Glyph's fixed-width layout, and that's the moment they get the manifesto without reading it.

## Revised v1 scope

Ship in 4 weeks (or honestly slip to 8):

- **Diagnostics**
- **Hover types**
- **Go-to-definition**
- **Completion**
- **Format-on-save**

**Defer to v1.1:** rename, find-references. Called out explicitly in the launch communication.

## Launch gates (concrete, not "fast")

- **p95 < 100ms** diagnostics on a warm file under 1000 lines.
- **p95 < 30ms** completion.

Gate the launch on hitting them. If the build can't, push the four weeks to eight rather than ship something TS developers judge harshly — which, as the original framing correctly notes, they will.

## Load-bearing prerequisite

**The LSP is downstream of the compiler's query architecture.** If the compiler isn't built around incremental, demand-driven queries (salsa-style), then "ship the LSP in 4 weeks" is really "rewrite the compiler in 4 weeks *and* ship an LSP."

The step-4 transpiler plan currently says **"dumb visitor, no IR."** That position is inconsistent with what step 7 needs. One of the two has to give:

- Adopt salsa-style queries in step 4 from day one (more upfront work, transpiler ships later, LSP timeline plausible).
- Or accept that step 4 ships fast on a dumb visitor and step 7 is **8–12 weeks**, not 4, with the first few weeks being a compiler refactor into incremental queries.

This is the single biggest risk to the launch date. Tracked as blocker in `open-questions.md`.

## Connection to step 5 (typechecker)

The error-message bar — tsc-quality vs Elm-quality — is also a step-7 concern, because LSP diagnostics *are* the error messages. Decide the bar in step 5; pay for it in step 7.
