# Run-time tests of the standard library

These tests run every documented `std` function under node and check the edge
cases its documentation states: limits, invalid input, errors, timers, sockets
and HTTP statuses. The signature gate checks the types of the stdlib. This
suite checks what the functions do.

## The bar

**Every documented `std` function has a test, and every test passes.** The
untested allowlist, `untested.txt`, is empty at the bar, and so is the
known-failure list, `known-failures.json`. A function whose every call is
refused on purpose is listed with a reason that starts "refused on purpose:"
and does not count: `schema.schema` is the one (record 430 section 3), and the
script holds the list of such functions fixed.

Today 338 of the 342 documented functions are tested. Three are on the
allowlist, each with its reason, `schema.schema` is refused on purpose, and
eleven tests are known failures, each naming its gap in the ledger.

```sh
python3 scripts/check_stdlib_runtime.py              # run everything, check coverage
python3 scripts/check_stdlib_runtime.py --coverage   # coverage and the lists only
python3 scripts/check_stdlib_runtime.py --report     # each function and the files that test it
```

CI runs the first after the workspace tests, and so does
`scripts/check_release.py`.

## What is here

| Path | What it holds |
|---|---|
| `glyph/src/<module>.glyph` | Glyph programs whose `@example` tests run under `glyph build`, one file per module |
| `ts/*.test.ts` | TypeScript tests under `tsx --test`, importing the runtime from `glyph-compiler/runtime/std/` |
| `ts/harness.ts` | the `known` marker, a fake clock that clamps like node, a raw socket helper |
| `known/<slug>/` | one Glyph project per documented behaviour that does not hold; its build must fail on an example |
| `known-failures.json` | each known-failure slug and the finding it reproduces |
| `untested.txt` | documented functions no test runs yet, with the reason |

A test is written in Glyph when Glyph can reach the behaviour. The TypeScript
tests cover servers, sockets, timers on a fake clock, `std/dom` without a page,
the failure paths of `std/task`, and file system cases that need a temporary
directory or a symlink.

## How coverage is counted

The list of documented functions comes from the compiler: every value export
`glyph llms --json` publishes for a `std/` module. A function counts as tested
when a test file writes it. In Glyph that is `<m>.<name>` after
`import std/<m>`, or a bare name imported with `import std/<m> { name }`. In
TypeScript it is `<alias>.<name>` after `import * as <alias>` from the runtime
module, or a name imported from it.

Methods on stdlib types (`Set`, `Deque`, `Decimal`, `sqlite.Db`, ...) are
tested by the same files but are not counted.

## Known failures

A documented behaviour that does not hold gets a test that is marked as a known
failure. In Glyph it is its own project under `known/`. In TypeScript it is a
`known("<slug>", name, fn)` call, which passes while `fn` fails. Both lists only
shrink. The checker holds them under the sets they landed with
(`LANDED_UNTESTED` and `LANDED_KNOWN`), and fails on a known failure that
starts passing. When a fix lands, delete the entry and the marker, and move the
case into the main suite.
