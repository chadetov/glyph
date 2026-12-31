# Recorded run output

These records say what each program under `examples/` prints when it runs.
`glyph check` never starts a program, so a program could build clean and print
the wrong thing. `scripts/check_recorded_output.py` runs the programs and
compares what they print with the records here.

## The bar

**Zero differences.** Every run matches its record under both modes, every
program with a `main` has a record, and both lists below are empty.

Today 41 cases cover 28 of the 34 programs with a `main`. One case is a known
difference and six programs are on the unrecorded list.

```sh
python3 scripts/check_recorded_output.py                  # everything
python3 scripts/check_recorded_output.py --no-examples    # the run transcripts only
python3 scripts/check_recorded_output.py --only csvql-explain
python3 scripts/check_recorded_output.py --show csvql-explain   # what it prints now
```

CI runs the first after the examples type-check, and so does
`scripts/check_release.py`. It takes about four minutes with a debug build.

## What is here

| Path | What it holds |
|---|---|
| `cases.json` | each run: the program, the steps (arguments and standard input), fixture files, and patterns that blank out timings |
| `expected/<case>.out` | the transcript of a case |
| `fixtures/<name>/` | files copied into the program's folder before it runs |
| `examples.json` | how many `@example` tests `glyph check` runs in each project |
| `unrecorded.json` | programs with no transcript, each with the reason |
| `known-differences.json` | cases that differ from their record today, each with its finding |

## How a case runs

Each case runs twice: under `glyph run` and under `glyph run --no-tsc`. Each
run gets a fresh copy of the program in a temporary directory, laid out as the
repository is (`examples/apps/<name>`), because several programs name their
data files from the repository root. A case runs from that root unless it says
`"cwd": "project"`. The run cache goes to a temporary directory of its own, and
`TZ` is `UTC`.

A transcript holds, for each step, the command, its standard output, its
standard error and its exit status. The compiler's own lines on standard error
are taken out: its summary lines (`glyph run: ...`) and the diagnostics it
renders. Trailing newlines are not compared. The temporary directory's path
reads `<ROOT>`, and a case's `normalize` patterns replace what changes from run
to run, such as a measured time in milliseconds.

The `@example` counts are taken with `glyph check --json` and with
`glyph check --json --no-tsc`, over the whole `examples/` tree and over each
app. Both must run the recorded number of examples with none failing, so an
example that stops running is a difference too.

## Adding or changing a record

`--record` writes a transcript for a case that has none, from the binary under
test. A record says the output is right, so read the program and check the
output against it before committing one. If you cannot tell whether an output
is right, leave the program on `unrecorded.json` and say why.

When a program's output changes on purpose, delete its record, run `--record`,
and read the new one the same way.

## The two lists

`unrecorded.json` names a program that runs but has no transcript: a server
that listens until it is stopped, a program that watches a folder, the browser
app. `known-differences.json` names a case whose record holds the right output
and which prints something else today; its finding says what.

Both lists only shrink. The script holds them under the sets they landed with
(`LANDED_UNRECORDED` and `LANDED_KNOWN`). It fails when an entry is added, when
an unrecorded program gets a case and is still listed, and when a known
difference matches its record and is still listed.
