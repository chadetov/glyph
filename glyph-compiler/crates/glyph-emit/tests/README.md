# Run-time tests of the emitter

## `runtime_semantics.rs`: the core semantics, run

This test generates Glyph programs from a fixed seed and runs them. Each
program is a `pub fn fN(fx: fn(number) -> number)` whose only effect is calling
`fx`. A reference evaluator in the test runs the same program and records the
calls to `fx` in order and the result. The test emits every program, runs it
under `tsx`, and compares the two.

There are five categories:

| Category | What it checks |
|---|---|
| `try_order` | effects run in source order across `?`, and an `Err` stops every effect after it |
| `short_circuit` | `&&`, `||` and `??` skip their right operand |
| `nested_match` | nested `match`es, with block arms that bind and shadow, give the arm's value |
| `loops` | nested `for` loops over arrays, `array.range` and `array.range_from` run as many times as the arrays hold, with `break` and `continue` |
| `captures` | lambdas read the bindings they capture, including loop bindings and bindings written after the lambda was made |

Every program the test runs passes the checks `glyph check --no-tsc` makes.
Programs `glyph check` refuses at one of the emitter's documented limits
(E0300, E0302, E0303) are left out and counted in the output.

### The bar

**2000 programs per category, zero mismatches** outside the known-failure
list.

- `cargo test -p glyph-emit --test runtime_semantics` runs a fixed sample of
  300 programs per category. It runs with the workspace suite.
- `python3 scripts/check_runtime_semantics.py` runs the bar, 2000 per
  category. CI runs it after the workspace tests, and so does
  `scripts/check_release.py`.

### Known failures

`KNOWN` in the test lists program shapes that mismatch on `main` today. Each
entry names the shape and either the pull request that fixes it or its gap
in `docs/dogfooding-gaps.md`. A mismatch outside the list fails the test.
`KNOWN_CEILING` caps the list, and `known_failure_list_only_shrinks` fails if
the list grows past it. When a fix lands, delete its entry and lower the
ceiling by one.

### Working on it

| Variable | Effect |
|---|---|
| `GLYPH_RUNTIME_SEMANTICS_PROGRAMS=N` | programs per category |
| `GLYPH_RUNTIME_SEMANTICS_ONLY=loops` | one category |
| `GLYPH_RUNTIME_SEMANTICS_SHRINK=1` | shrink each printed mismatch to a small program that fails the same way |
| `GLYPH_RUNTIME_SEMANTICS_KEEP=1` | keep the generated `main.glyph`, `main.ts` and driver |
| `GLYPH_RUNTIME_SEMANTICS_GLYPH=/path/to/glyph` | build with that binary's `glyph build --no-tsc` instead of the in-process emitter, to measure another build on the same programs |
| `GLYPH_RUNTIME_SEMANTICS_IGNORE_KNOWN=1` | report every mismatch, the known ones included |
| `GLYPH_RUNTIME_SEMANTICS_PRS_APPLIED=1` | entries naming a pull request excuse nothing; use it with `GLYPH_RUNTIME_SEMANTICS_GLYPH` set to a build that has those pull requests merged |

## `match_fallthrough.rs`

Arm lists over small scrutinee types, run on every value of the type: every
value lands on the arm a source-order reading picks (G890, G891, G915).
