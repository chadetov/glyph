<!-- Markdown copy of https://glyphlang.io/answers/generated-docs/, generated from the same source as the page. Last changed 2026-12-29. -->

25 · Docs that can't drift

# Is the documentation my agent reads generated, or written by hand and out of date?

Generated. `glyph llms --json` emits the diagnostic catalogue, the prelude, the stdlib signatures, the language decisions and the tool manual out of the compiler's own tables, and a gate fails the build when a hand-written copy disagrees. Every Glyph example in the document an agent bootstraps from is compiled, including the wrong ones.

glyph llms --json, the E0200 entry (trimmed)

```
{
  "code": "E0200",
  "phase": "typechecker",
  "meaning": "Non-exhaustive `match` on a tagged union (yours, a prelude
    `Result`/`Option`, or a stdlib one such as `fs.ErrorKind`), or a
    string-literal union (`\"free\" | \"pro\"`, D30) missing a literal ...",
  "fix": "Add an arm for each missing variant",
  "help": "Add an arm for each missing variant.",
  "note": "Tagged unions are sealed (D9): adding a variant forces every
           match to be updated. A `_`/`else` catch-all is allowed but
           forfeits that guarantee.",
  "counter_example": {
    "name": "alias_of_local_union_not_exhaustive",
    "files": [ { "source": "module main\n\ntype Shape =\n  | Circle\n ..." } ],
    "diagnostic": { "code": "E0200",
      "message": "non-exhaustive match on `Shape`: missing variants `Tri`",
      "missing_variants": ["Tri"] },
    "corrected": null,
    "corrected_absent": "`tests/negative/` pairs no repaired program with a
      case: an entry is a wrong program and the code it draws. A fix
      invented here would compile nowhere and be checked by nothing."
  }
}
```

Seven sections, each read off a table the compiler already has.

## Why it matters

Until recently, the answer was "written by hand, and yes."

- **The tool list** The agent bootstrap said the MCP server "exposes five tools" and listed five. The server served seven. The two the server's own instructions tell an agent to reach for first appeared in it zero times.
- **The error codes** The 58 error codes lived in three hand-maintained copies, checked only for whether the code string was present.
- **The examples** Of 19 Glyph examples in that document, 2 were compiled and 17 were skipped as fragments.

Every one of those is the same defect. A document about a compiler, maintained beside the compiler, by people who meant well. An agent that reads it cannot tell which sentences are still true, and neither could we.

## One table for the diagnostics

A diagnostic entry carries the catalogue sentence, the one-line fix, the long explanation, and the help and note taken from a diagnostic the compiler drew.

62 of the 107 codes also carry a wrong program that draws the code, compiled at the moment you ask; the other 45 say the corpus has no case for it.

**Details three copies merged into one **

107 codes come out of one table in the compiler, and `docs/error-codes.md` and the catalogue table in the agent bootstrap are written from it by a script that fails on drift. Merging the three copies that used to exist turned up a code with an explanation and no place in the list, and a row whose escaped pipe had quietly broken the table it sat in.

## The prelude, the stdlib, and the decisions

The prelude is the 25 names the resolver resolves against, with what each one is. The stdlib is 42 modules and 372 exports, and each signature is read out of the checker's own tables and printed by the same type printer a diagnostic uses, so the signature in the document is the signature the checker will hold you to.

"stdlib"

```
{ "path": "std/array", "exports": [
  { "name": "filter",
    "signature":
      "fn(Array<T>, fn(T) -> bool) -> Array<T>" },
  { "name": "find",
    "signature":
      "fn(Array<T>, fn(T) -> bool) -> Option<T>" },
  { "name": "fold",
    "signature":
      "fn(Array<T>, A, fn(A, T) -> A) -> A" } ] }

"modeled": 307, "partially_modeled": 12,
"unmodeled": 53
```

"prelude" and "decisions"

```
"prelude": { "count": 25, "names": [
  { "name": "int", "role": "type" },
  { "name": "Ok",  "role": "value" },
  { "name": "par", "role": "namespace" }, ... ] }

"decisions": { "count": 85,
  "duplicate_numbers": [],
  "decisions": [
    { "id": "D9",
      "section": "Control flow & expressions",
      "title": "`else` is a catch-all arm; `_` is a
        position-level wildcard; a PascalCase arm
        head is a variant reference ..." }, ... ] }
```

**Details how the exports split **

The exports split three ways: 307 signatures are modeled in every position, 12 carry a `?` where a parameter type belongs and are counted `partially_modeled` with a line saying how many positions are left, and 53 have no signature at all. A `?` is `unknown` rendered, so it is never published as a complete signature.

**History why `duplicate_numbers` exists **

`duplicate_numbers` is there because the generator reads the spec's own list, and the first time it ran it found two different decisions both numbered D43 and printed `"duplicate_numbers": [43]`. It reports a collision, which is how anyone found out. Nothing in the compiler keys on a D number, so no program was affected; a reader following a citation was. That one is fixed: D43 is the `mut`-across-`await` rule and `never` is D47, so the list comes back empty. There are 85 decisions today, numbered between D1 and D105.

## The wrong programs are readable too

The compiler's negative corpus is a set of programs that must fail, with the code each one must draw. It used to be visible only to `cargo test`.

An agent learning what a rule refuses is the reader it was written for, so it answers now, and each case is compiled when you ask so the diagnostic beside it is this compiler's.

glyph llms --negative E0008

```
{
  "code": "E0008",
  "meaning": "Assignment without `mut` (`x = e` should be `mut x = e`, or
              `let x = e` for a new binding; D5)",
  "fix": "Write `mut x = e`, or `let x = e` for a new binding",
  "negative": [ {
    "name": "bare_assignment_without_mut",
    "files": [ { "path": "bare_assignment_without_mut.glyph",
      "source": "module neg\n\nfn count() -> number {\n  let total = 0\n
                 total = total + 1\n  return total\n}\n" } ],
    "diagnostic": { "code": "E0008", "stage": "parse",
      "message": "assignment requires `mut`",
      "help": "Glyph marks every mutation (D5): write `mut x = ...` to
               reassign an existing binding, or `let x = ...` to
               introduce a new one.",
      "range": { "start": { "line": 5, "col": 3, "offset": 53 }, ... } } } ],
  "catches": [],
  "catches_absent": "`catches/` pairs no TypeScript-accepted program with E0008"
}
```

**Details coverage, and the `catches/` corpus **

With no code it lists 172 cases over 65 of the 97 codes in 0.1.229, and names the 32 that have none. A second corpus, `catches/`, pairs a program `tsc --strict` accepts with the Glyph that refuses it, and those come back on the same answer where they exist. Both are embedded from the directories themselves, so a case added to either is in the answer with no second edit to remember.

## Every example compiles, including the wrong ones

Generating the reference is half of it. The other half is the prose an agent bootstraps from, where the examples are the part it copies.

Every Glyph fence in that document is either a complete program that compiles, or is marked as a fragment of a named complete example whose lines it has to appear in.

- **The bootstrap** It was 19 fences with 2 compiled; it is 24 with 20 compiled and 4 marked, and none skipped.
- **The stdlib reference** The stdlib reference went from 4 of 8 to 8 of 8.
- **The wrong forms** A fence can also be marked as a program that must fail, naming the code it draws, which is how the document carries the five wrong forms it warns you about: the one that draws `E0228`, the one that draws `E0008`, and three more. A warning paired with the diagnostic is checkable. A warning written in prose is a promise.

**Details two things compiling the documents found **

Compiling the documents found two things that reading them had missed. An inline triple backtick had read as a fence opener, so 250 lines counted as one snippet and nothing inside them was checked. And a worked server in the stdlib reference called `http.serve`, which `std/http` does not export. The function is `listen`.

## What it costs to hand over, and what it stopped costing

The eleven MCP tools used to carry their whole manual in the `tools/list` reply, which every session pays for on connect: 31,446 bytes of description in a 45,509-byte reply. The same eleven tools then carried 8,627 in a 20,386-byte reply. Since 0.1.270 the server lists six tools by default and reaches the other twelve through `glyph_query`. Since 0.1.274 that reply is 3,956 bytes, with one short line per argument, and eighteen tools come to 20,557 bytes with `--all-tools`.

Nothing was deleted. The previous text is held verbatim, keyed by tool name, and published inside `glyph llms --json`, so the contract you need at the moment of the call is in the description and the rest is one command away.

**Details the test that holds the count **

A test reads the tool list and the document together, so a document naming a tool the server does not serve, or a count that disagrees with the list, fails the build. That is the check "exposes five tools" needed.

### Offline and local

All of this is offline and local. `glyph llms` prints the core guide and `glyph llms --full` the whole prose reference, `glyph llms --json` the data, `glyph llms --negative` the wrong programs.

The same prose is served at [llms.txt](https://glyphlang.io/llms.txt) for an agent with a network and no binary. What an agent asks about *your* code, rather than about the language, is the [query tools](https://glyphlang.io/answers/ask-the-compiler/).

## Where it stands

### Shipping today

- `glyph llms --json` emits seven sections out of the compiler

  **Details**

  `glyph llms --json` emits seven sections out of the compiler: 107 diagnostic codes, 62 of them with a compiled counter-example, the 32 reserved words, the 25 prelude names, 42 stdlib modules with 372 exports, 85 language decisions parsed from the spec, and the eighteen tools with their `glyph query` verbs and full manuals.

- `docs/error-codes.md` and the bootstrap's diagnostic table are written from the compiler's own code table

  **Details**

  `docs/error-codes.md` and the bootstrap's diagnostic table are written from the compiler's own code table by a script that fails on drift and re-mirrors `llms.txt` with it.

- A test holds the tool catalogue to what the server serves.
- Every Glyph fence in the bootstrap and the stdlib reference compiles or is a marked fragment of one that does

  **Details**

  Every Glyph fence in the bootstrap and the stdlib reference compiles or is a marked fragment of one that does, and five wrong forms are programs paired with the code each draws.

- `glyph llms --negative` answers from the same corpora `cargo test` runs.

### Where it stops

- Two counts of the wrong programs appear in this document and they count different things

  **Details**

  Two counts of the wrong programs appear in this document and they count different things: 62 of the 107 codes carry a counter-example from `tests/negative/`, and `glyph llms --negative` lists 172 cases over 65 codes in 0.1.229 because it reads the refusals in `catches/` as well.

- In 0.1.229, 32 codes have no wrong program in either corpus, and the answer names them.
- 53 of the 372 stdlib exports come back with no signature

  **Details**

  53 of the 372 stdlib exports come back with no signature. Most are types and constants, such as `std/schema::MAX_DEPTH`, and `glyph_symbol` on one reports `kind: null` with that reason. `std/schema::schema` is one too: the checker refuses every call to it, and `glyph_symbol` says why and points to `T.schema`.

- Of the 319 that do have one, 12 still carry a `?` where a parameter type belongs.
- The document is a snapshot you fetch. No retrieval layer, embeddings or chat surface sits over it.

Code examples on this page are checked against Glyph 0.1.294 on every build. Last changed 29 Dec 2026.
