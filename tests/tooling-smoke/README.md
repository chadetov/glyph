# Tooling smoke matrix

`scripts/check_tooling_smoke.py` runs the `glyph` binary the way a user does,
on small projects in temporary directories. It checks what the user sees: the
exit status, what is written and where, and what is left running afterwards.
The projects are written by the script, so nothing here but this file.

## The bar

**Every check passes on Linux and macOS, and the known-failure list is empty.**

Today 24 of 27 checks pass. Three are known failures, each a finding with its gap (G961 to G963): a build
writes through a link planted at `<out>/.glyph-runtime` and at
`<out>/<module>.ts.map`, and `glyph init` creates a file through a dangling
link planted at a scaffold path.

```sh
python3 scripts/check_tooling_smoke.py
python3 scripts/check_tooling_smoke.py --only signal-term
```

CI runs it in its own job, and so does `scripts/check_release.py`. It takes
about twenty seconds. It needs `node`, `tsx` and `tsc` on `PATH`, and fails
rather than skips without them.

## What it checks

| Checks | What they hold |
|---|---|
| `init-cli`, `init-web`, `init-lib`, `init-keeps-edits` | each template scaffolds a project that checks clean, the cli one runs, and a second `init` keeps an edited file |
| `run-status` | `glyph run` exits with the program's status: 0, a returned 3, `process.exit(4)`, a `set_exit_code(5)` from a `-> void` main, and 1 for an uncaught error, with and without `--no-tsc` |
| `run-refuses` | a type error or a failing example stops the run with a non-zero status before the program starts |
| `run-broken-neighbour` | a module the program does not import may fail to compile: the program runs, and `glyph run` names the examples it could not run (#426) |
| `http-status-zero` | a handler that answers status 0 gives the client a 500, and the server goes on answering (#414) |
| `build-clean`, `build-errors`, `build-nested-tsc`, `build-silent-tsc` | `build` and `build --json` give the same verdict, and `ok` is false on a Glyph error, a failing example, a nested project's `tsc` error, and a `tsc` that fails without a word (#419) |
| `out-kept`, `out-no-overwrite` | hand-written files in the output folder are kept, a deleted module's output is removed, and a file Glyph did not write is never overwritten (#413) |
| `out-link-*`, `init-link`, `cache-link`, `fmt-link` | nothing is written through a symbolic link planted where a file or folder would go (#425) |
| `cache-private` | the run cache is a folder per user with mode 0700, a planted folder others can write to is closed first, and an edited program runs its new code (#425) |
| `fmt-file`, `fmt-corpus` | `fmt --check` reports and writes nothing, `fmt` rewrites, a second `fmt` changes nothing, and two rounds of `fmt` over a copy of `examples/` change no byte |
| `signal-term`, `signal-int`, `signal-int-group` | SIGTERM or SIGINT to `glyph run`, or SIGINT to its whole process group as Ctrl-C sends it, stops the program: `glyph run` exits with the program's status, its port closes, and no process of the run is left (#424) |

Each run starts in a session of its own, so its process group is exactly the
run. The script ends that group by its exact id when the check is done, never
with a negative number a `kill` command could misread (#434).

## Known failures

`KNOWN` in the script names each check that fails today with its finding. A
known failure must still fail: one that passes fails the run until its entry is
deleted. The list only shrinks; `LANDED_KNOWN` is the set it landed with.
