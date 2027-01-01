# Gap probes

Each folder here re-reproduces one open gap from `docs/dogfooding-gaps.md`.
`scripts/recheck_gaps.py` runs them against a compiler and stamps the gaps that
still reproduce. `scripts/check_gap_probes.py` checks that every probe is well
formed and names a gap that is still open.

## Running

```sh
python3 scripts/recheck_gaps.py --binary path/to/glyph            # every probe
python3 scripts/recheck_gaps.py --binary path/to/glyph --gaps G328,G344
python3 scripts/recheck_gaps.py --binary path/to/glyph --stale    # gaps stale within 2 releases
python3 scripts/recheck_gaps.py --binary path/to/glyph --stale --write
python3 scripts/check_gaps.py
```

Each probe runs in a fresh copy under the system temp folder. The runner sorts
it into one of three results:

- `STILL`: every expectation held.
- `CHANGED`: an expectation failed. The runner prints what differs and the
  start of the output. A person reads it: the gap may be fixed, or it may have
  moved.
- `ERROR`: the probe could not run, for example `tsc` is not on PATH or an npm
  install failed.

With `--write`, each `STILL` gap gets its probe's stamp appended to its ledger
entry. A `CHANGED` or `ERROR` gap is never stamped, and either one makes the
runner exit 1. `--stale` picks the gaps `check_gaps.py` would flag within the
next `--horizon` releases (default 2) and lists the ones that have no probe yet.

## A probe

```
tests/gap-probes/G328/
  package.json        { "name": "p", "private": true, "type": "module", "glyph": {} }
  src/main.glyph
  probe.json
```

A probe that needs several projects (two React versions, a broken manifest
beside a clean one) puts each in its own subfolder with its own `package.json`,
and its commands name the folder in `cwd`. Every folder a `glyph` command runs
in holds a `package.json` with a `glyph` key. Set `"malformed_manifest": true`
when a broken `package.json` is the point of the probe.

`probe.json`:

```json
{
  "gap": "G328",
  "npm": { ".": { "react": "18.3.1", "@types/react": "18.3.32" } },
  "commands": [
    {
      "args": ["check", "--no-tsc", "--no-test", "."],
      "cwd": ".",
      "expect": {
        "exit": 1,
        "contains": ["[E0008] Error: parse: assignment requires `mut`"],
        "absent": ["E0204"],
        "matches": ["^L007    \\(fn\\(\\) \\{ return 1 \\}\\)\\(\\)$"],
        "not_matches": ["\\[TS\\d+\\]"]
      }
    }
  ],
  "stamp": "Reproduced against {version} (the stored probe): `const s = \"a\"` in a function body is E0008."
}
```

- `gap` is the folder name.
- `kind` at the top says which kind of gap the probe shows, for
  `scripts/check_no_tsc_agreement.py`: `"missed-refusal"` (`check --no-tsc`
  passes where full `check` fails with a `tsc` code), `"false-refusal"` (a
  Glyph code on a program `tsc` accepts) or `"other"` (anything else: a wrong
  result at run time, a message, the docs). It may be left out when the
  commands settle it. Any other word fails `scripts/check_probe_kinds.py`,
  which the release gates run.
- `npm` is optional. It maps a probe folder to exact package versions. Each set
  is installed once into a cache outside the repository and linked into that
  folder as `node_modules`.
- `commands` run in order, in one copy of the probe, so a later command sees
  what an earlier one wrote (`glyph fix`, then `glyph check`).
  - `args` follow the binary: `check --no-tsc --no-test .`, `run src/main.glyph`,
    `query hover --path src/main.glyph --line 5 --character 41`.
  - `cwd` is a folder inside the probe. It defaults to `.`.
  - `stdin` is optional text fed to the command, for `glyph mcp`.
  - `timeout` is optional, in seconds. The default is 180.
  - `"kind": "fuzz"` runs `scripts/fuzz_inference.py` with `args` instead of the
    binary, with `GLYPH_BIN` set to the compiler under test. Its exit status
    follows the fuzzer's table of known findings, so a fuzz command may leave
    `exit` out.
  - `"kind": "script"` runs a Python file of the probe (`args[0]`, then its
    arguments) with `GLYPH_BIN` set to the compiler under test and
    `GLYPH_REPO` to the repository. It is for a gap whose evidence is a
    measurement: the script that took the measure is kept as the probe, so
    the next stamp re-runs the same measure.
- `expect` is checked against stdout and stderr together. Color is off, and the
  temp folder's path reads as `<probe>`.
  - `exit` is the exit code.
  - `contains` and `absent` are substrings.
  - `matches` and `not_matches` are Python regexes, searched with `re.M`.
  - A command names at least one thing it `contains` or `matches`.
- `stamp` is one line that starts with `Reproduced against {version}`. The
  runner fills in the version the binary prints and adds the `*` around it.

Expect stable facts: codes, the key phrase of a message, exit codes, a hover
answer. Do not paste whole outputs. A probe that breaks on a reworded help
line reports a change nobody needs to read.

A command that runs the `tsc` pass (`check`, `build` or `run` without
`--no-tsc`, and every fuzz command) needs `tsc` on PATH. `run` also needs
`tsx`. Without them the probe is an `ERROR`.

## When a probe comes back CHANGED

Read the differences and rerun the commands by hand. If the gap closed, mark it
`[FIXED]` in the ledger with a note and delete the probe; `check_gap_probes.py`
fails while a probe names a fixed gap. If the gap moved, write a note in its
entry and update the probe to the new behaviour. Do not loosen an expectation
to make the probe pass.
