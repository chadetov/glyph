<!-- Markdown copy of https://glyphlang.io/answers/impact/, generated from the same source as the page. Last changed 2026-12-20. -->

22 · Before you edit

# Can the compiler tell me what a change will break before I make it?

For seven kinds of edit, yes. Glyph's `glyph_impact` takes the declaration you're about to change and the change itself (rename it, drop a variant, change a parameter's type, change its arity, remove it, change what it does), and answers with **one verdict per site** from a closed list, each with the reason that verdict and no other.

A module declares `label(s: string) -> number`. Three callers reach it: one passes a string literal, one passes a value whose type is an alias for `string` imported from another module, and one reads `label` as a value and never calls it. Asking what `change_signature_type` does to each gets three different verdicts, because they're three different claims:

request

```
{
  "method": "tools/call",
  "params": {
    "name": "glyph_impact",
    "arguments": {
      "entity": "lib::label",
      "change": { "kind": "change_signature_type" }
    }
  }
}
```

result, trimmed to the three sites

```
{
  "entity": "lib::label",
  "impact": [
    {
      "entity": "literal::probe",
      "verdict": "WILL_FAIL",
      "diagnostic": "E0211",
      "because": "every argument at this site is paired with
        a parameter the relation reads in full, so a
        replacement parameter type any of those pairings does
        not accept is E0211 here. The pairings: argument 1
        (`\"x\"`, `\"x\"`) against parameter `s: string`: ..."
    },
    {
      "entity": "imported::probe",
      "verdict": "UNDETERMINED",
      "diagnostic": null,
      "because": "argument 1 (`c`, `Cell`) against parameter
        `s: string`: `Cell` is declared in another module as
        an `extern_ts` or `typeof` body, which its module's
        export view lowers to `Unknown`, and the checker
        compares an imported declaration only when the
        declaration at the
        end of its chain of names is a tagged union or a
        record (G215, G226), so a replacement is compared
        against nothing here and only `tsc` on a full `glyph
        build` would see a mismatch"
    },
    {
      "entity": "reader::sizer",
      "verdict": "WILL_FAIL",
      "diagnostic": "E0204",
      "because": "the checker compared this value against
        `fn(string) -> number` (const_annotation), and every
        parameter position the slot passes is a pairing the
        relation reads in full, so a replacement parameter
        type the slot's argument does not satisfy is refused
        here. The positions are in `parameters`",
      "slot": { "type": "fn(string) -> number", "kind": "const_annotation", ... },
      "parameters": [
        { "index": 1, "slot_passes": "string", "parameter": "s: string", "verdict": "WILL_FAIL", ... }
      ]
    }
  ]
}
```

Same edit, three sites, and the `because` on each is the sentence the compiler produces. The two failing sites name different codes: a call argument is E0211, a value stored under a `fn` annotation is E0204.

**Details the compiler test this mirrors **

This mirrors the compiler's own test for the change (`a_signature_type_change_gets_one_verdict_per_kind_of_site` in `glyph-cli/tests/agent_loop.rs`): the test makes the edit afterward and checks that E0211 lands exactly where `WILL_FAIL` said it would and that the compiler stays silent at the `UNDETERMINED` one. The value read is decided at the slot the checker compared it in, here the `const` annotation, and the edit lands E0204 there. A value read the checker compared against nothing (`let e = label`, `Some(label)`, `xs.map(label)`) is `UNDETERMINED` and says why in `slot_absent`. Under `change_arity`, send `arity` with the parameter count after the edit: adding a parameter past what the slot passes is refused there, and removing one is `ABSORBS`.

## Why it matters

Renaming a function, widening a union, or changing what a parameter accepts, you either grep for the old name and hope you found every call, or you make the edit and read what the compiler says afterward.

Neither approach tells you which sites will keep compiling while quietly becoming wrong: a `match` with a catch-all arm doesn't fail when you add a variant, it just starts routing the new case somewhere nobody chose. That site never shows up in a build. `glyph_impact` answers before the edit, over the same analysis the compiler runs.

## What comes back

The request names an entity by its `module::name` identity and a change from a closed list: `add_variant`, `remove_variant`, `rename`, `change_arity`, `change_signature_type`, `remove`. The verdicts are closed and each means one thing:

| Verdict | Meaning |

|---|---|

| `WILL_FAIL` | the compiler can prove the site stops compiling |
| `ABSORBS` | it can prove the change is taken here silently |
| `SAFE` | it can prove the site stays correct |
| `UNDETERMINED` | it looked at this site and can't establish the consequence |
| `NOT_INDEXED` | the question isn't askable for a site of this shape at all |

**Details why the change is required, and what each entry holds **

The change is required, because a verdict is a fact about an edit; with no edit named, every site would come back as a bare reference. The answer names the entity, the change, and an `impact` list: one entry per site, each with the declaration it sits in, a `relation`, a `verdict`, a `because`, and the diagnostic code the compiler raises when there is exactly one.

A call inside an `@example`, or inside a `@doc` fence tagged `glyph @run`, is a site too. The build runs those tests, so a rename breaks them like any other caller. Each entry carries `context`: `"example"` or `"doc_run"` for a site in a test, null for one in the program. Renaming `normalize` below lists its own example as well as the two calls in `twice`:

main.glyph

```
module main

@example normalize("  Hi ") == "hi"
pub fn normalize(s: string) -> string {
  return s.trim().toLowerCase()
}

@example twice("a") == "aa"
pub fn twice(s: string) -> string {
  return normalize(s) + normalize(s)
}
```

glyph query impact --entity main::normalize --change rename, the third entry

```
{
  "entity": "main::normalize",
  "context": "example",
  "relation": "CALLS",
  "line": 2,
  "verdict": "WILL_FAIL",
  "diagnostic": "E0103"
}
```

## When the signature stays the same

The other six kinds stop at the sites that name the declaration, because a Glyph type never flows out of a function body. A change to what a function does, with its signature left alone, is the opposite case: nothing stops compiling, and every caller of a caller computes something different. `change_behavior` walks that whole chain. Each site gets a `hop` and the `via` it was reached through, and its verdict is `ABSORBS` when resolved calls reach it all the way down, or `UNDETERMINED` when the path crosses a place the function is passed as a value, since whether that value gets called depends on code the index does not follow.

main.glyph

```
@example normalize("  Hi ") == "hi"
pub fn normalize(s: string) -> string {
  return s.trim().toLowerCase()
}

@example shout("a") == "A!"
pub fn shout(s: string) -> string {
  return normalize(s).toUpperCase() + "!"
}

@example greet("a") == "Hello A!"
pub fn greet(s: string) -> string {
  return "Hello " + shout(s)
}

@example indirect(" X") == "x"
pub fn indirect(s: string) -> string {
  return apply(normalize, s)
}

pub fn main() -> string {
  return greet("x") + indirect("y")
}
```

glyph query impact --entity main::normalize --change change_behavior, abridged

```
impact:
  main::shout     hop 1  via normalize  ABSORBS
  main::indirect  hop 1  via normalize  UNDETERMINED
  main::greet     hop 2  via shout      ABSORBS
  main::main      hop 2  via indirect   UNDETERMINED
  main::main      hop 3  via greet      ABSORBS
examples:
  main::normalize  [normalize]                CALLED
  main::shout      [shout, normalize]         CALLED
  main::indirect   [indirect, normalize]      UNDETERMINED
  main::greet      [greet, shout, normalize]  CALLED
uncovered: ["main::main"]
complete: true
```

The `examples` list is every `@example` whose calls reach the change, with the chain that gets there, and `uncovered` is the callers none of them reaches. That is the list to read before you change what a function returns: `main` is reached twice and exercised by nothing. `CALLED` means the example reaches `normalize` through calls the compiler resolved, not that it runs the line you changed. `--depth N` stops the walk early and the answer says `complete: false`.

## Which tests does it find?

Glyph's own tests: an `@example` line above a declaration, and a `@doc` fence tagged `glyph @run`. The build runs both. A test written in TypeScript, or for a runner the build does not drive, is not in the index. Under `change_behavior`, each entry in `examples` names the test's `owner`, the `chain` of calls from the test to the change, and a `reach`. Asked about `is_digits` in `examples/apps/csvql`, it finds 13 tests:

$ glyph query impact --entity table::is_digits --change change_behavior

```
{
  "chain": [
    "table::coerce_cell",
    "table::looks_like_int",
    "table::is_digits"
  ],
  "context": "example",
  "line": 79,
  "owner": "table::coerce_cell",
  "path": "table.glyph",
  "reach": "CALLED",
  "text": "coerce_cell(\"int\", \"42\") == Some(Num({ n: 42 }))"
}
```

the rest of the answer, abridged

```
examples:
  5 tests owned by table::looks_like_int  CALLED
  8 tests owned by table::coerce_cell     CALLED
uncovered: ["table::build", "main::load_table",
  "main::load_tables", "main::answer", "main::main"]
complete: true
```

`reach` is `CALLED` when every link in the chain is a call the compiler resolved, and `UNDETERMINED` when the chain passes through a place where the function is handed over as a value, as `indirect` does in the walk above. `uncovered` is the list to read before you change what a function returns: here it is `build` and every caller above it, which no test reaches.

Some uses are not indexed, and the answer names them. A field read or a `match` inside a test is one (G547): the field index is written by the checker over the program, and the checker does not type the tests. A renamed field still fails the test when the build runs it. A call through a function stored in a record field, passed as a parameter or reached through an interface method is another, and so is a callback from npm code. A test that reaches the change only that way is not listed.

$ glyph query references --path csv.glyph --name Sheet.header, the first not_indexed entry

```
"a field access inside an `@example` or a `@doc` `glyph @run` fence. The example
gate compiles those, and the field-use relation is written by the checker pass over
the program, which does not type them, so a renamed field breaks the test and the
gate is what reports it (G547)."
```

## On a real application

`examples/apps/csvql`, an eleven-file CSV query engine in this repository, has one tagged union, `Value`, with four variants today. Asking `glyph_impact` what adding a fifth (`Blob`) does finds 10 match sites across 4 files: 8 will fail compilation, and 2 contain a catch-all arm that will silently absorb the new variant.

- **Checked by the build** Adding the variant, the compiler reports exactly 8 `E0200` failures, at exactly the 8 predicted sites, and says nothing at the 2 `ABSORBS` sites, before or after.
- **A text search instead** A text search for catch-all arms across the same app, the thing you'd do without the tool, finds those same 2 real sites buried in 20 hits (precision 0.10), and says nothing at all about the 8 that fail, because it has no notion of which type a `match` scrutinizes.

## Where it stands

### Shipping today

- Seven closed change kinds (`add_variant`, `remove_variant`, `rename`, `change_arity`, `change_signature_type`, `remove`, `change_behavior`) and five closed verdicts, one entry per affected site with its reason and diagnostic code.
- `change_signature_type` is decided per call argument against the checker's own comparison rules, and a site is the weakest of its arguments.
- A JSX element is decided as the call it lowers to

  **Details**

  A JSX element is decided as the call it lowers to: `<Card title="x" />` is one props record passed to `Card`, and each attribute is listed against the field it is checked against, with the verdict a call argument of the same type would get.

- Coverage is stated per search, and every node carries where it came from

  **Details**

  Coverage (what a search could and couldn't read) is stated per search rather than once for the whole answer, and every node carries whether it came from Glyph source, an `extern_ts` escape, or an opaque `.d.ts`.

- `change_behavior` lists every transitive caller of a function or component, with the `@example`s that reach it and the callers no example reaches.
- Calls and names inside an `@example` or a `@doc` `glyph @run` fence are listed with `context`, and `glyph_references` and `glyph_dependencies` list them the same way.

### Where it stops

- Depth is exact at one hop and empty past it

  **Details**

  Depth is exact at one hop and empty past it: Glyph never infers a declaration's type from its body, so a callee's type can't reach a caller's signature, and a change to X can only invalidate expressions that name X.

- Ask for depth 2 and the answer comes back with `next_query` naming the next question

  **Details**

  Ask for depth 2 and the answer comes back with `next_query` naming the next question, because what a second hop needs is the repair someone gives the first site, and that repair doesn't exist yet.

- `UNDETERMINED` and `NOT_INDEXED` are different claims

  **Details**

  `UNDETERMINED` and `NOT_INDEXED` are different claims: an argument the checker holds no type for, or a record pairing with a field no rule reads, is `UNDETERMINED` (it looked and couldn't decide); an element of a component with no parameter under `change_arity` is `NOT_INDEXED`, because what it gets depends on the props record the edit adds, which the change doesn't name (the question was never askable there).

- `change_behavior` cannot see a call made through a function stored in a record field, a function-typed parameter or an interface method, or a callback from npm code. Each search names those under `not_indexed`, and a caller reached only that way is left out of the list.
- The editor's rename does not reach tests yet, so it leaves an `@example` spelling the old name (G546). A field access or a `match` inside a test is not listed; those searches name the case under `not_indexed` (G547).
- `ABSORBS` is the one to watch: the site keeps compiling and is proved wrong anyway, and a green build hides it.

Code examples on this page are checked against Glyph 0.1.239 on every build. Last changed 20 Dec 2026.
