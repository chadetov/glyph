#!/usr/bin/env python3
"""No temp directory in the crates is named by the process id alone.

Two `glyph init` tests failed with "0 files created" when the system handed a
test run a process id an earlier run had used: the scratch directory was named
by the process id and a counter, the earlier run had left it behind, and the
scaffold skipped every file it found there (G877). The fix was a name that adds
the time in nanoseconds, from one helper per crate:

- `crates/glyph-cli/tests/support/mod.rs`, `Scratch`, for integration tests;
- `crates/glyph-cli/src/test_support.rs`, `scratch_path`, for the CLI's unit
  tests and for test files without `mod support;`;
- `crates/glyph-lsp/src/scratch.rs`, `scratch_path`, for the language
  server's unit tests.

This reads every `.rs` file under `glyph-compiler/crates` and refuses a
statement that builds a path from `process::id()` (a `temp_dir()`, a
`TMPDIR` or a `.join(`) without the time in it. A process id in a port number
or an identifier is not a path and is not read.

A few paths in the shipped compiler are per-call directories it clears before
use, where a reused process id finds nothing to inherit. They are listed in
ALLOWED with the reason, by file and the text of the statement, so a new one
anywhere fails until somebody decides it belongs on the list.

    python3 scripts/check_temp_dirs.py
"""

from __future__ import annotations

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
CRATES = ROOT / "glyph-compiler" / "crates"

# (file relative to CRATES, a fragment of the statement, why it may stay)
ALLOWED = [
    ("glyph-cli/src/outputs.rs", "{RECORD}.{}-{n}.tmp",
     "the compiler's record of what a build wrote; unique per call by the process id and COUNTER, written and renamed into place"),
    ("glyph-cli/src/check.rs", "glyph-check-scratch-",
     "the compiler's check output; unique per call by the process id and SCRATCH_COUNTER, cleared before use and removed after"),
    ("glyph-cli/src/run.rs", "glyph-run-{stem}-",
     "the compiler's `glyph run` output when no fingerprint exists; unique per call by the process id and STAGING_COUNTER, cleared before each build"),
    ("glyph-cli/src/run.rs", ".glyph-staging-",
     "the compiler's staging directory; unique per call by the process id and STAGING_COUNTER, cleared before use and renamed into place"),
    ("glyph-cli/src/run.rs", ".{name}.{}-{n}.tmp",
     "the compiler's temporary file; unique per call by the process id and STAGING_COUNTER, written and renamed into place"),
    ("glyph-cli/src/run.rs", "glyph-run-cache-{uid}-{}-{n}",
     "the run cache when somebody else holds its name; unique per call by the process id and STAGING_COUNTER, and made by a create that fails on a taken name"),
    ("glyph-cli/src/explain.rs", "glyph_explain_",
     "the compiler's `--explain` build directory; unique per call by the process id, the code and a counter, cleared before use"),
    ("glyph-cli/src/bench.rs", "glyph-bench-",
     "the compiler's `glyph bench` output directory; unique per call by the process id and BENCH_COUNTER, cleared before use"),
    ("glyph-cli/src/examples.rs", "glyph-examples-",
     "the compiler's `@example` build directory; unique per call by the process id and a counter, cleared before use"),
    ("glyph-cli/src/gen.rs", "{name}-{}-{seq}.mjs",
     "the compiler's helper script for `glyph gen`; unique per call by the process id and SEQ, written and removed"),
]

# A name the shipped compiler uses must also be unique per call, since a
# long-running server can run two calls at once in one process: each listed
# statement has to carry a counter as well as the process id.
COUNTER_MARKERS = ("fetch_add", "{n}", "{seq}", "_N", "COUNTER")

PATH_MARKERS = ("temp_dir()", "TMPDIR", ".join(")


def statement_at(text: str, at: int) -> str:
    """The statement around offset `at`: back to the previous `;` or the
    previous brace that ends a line (a block's, not a format string's),
    forward to the next `;`."""
    start = max(text.rfind(";", 0, at), text.rfind("{\n", 0, at), text.rfind("}\n", 0, at)) + 1
    end = text.find(";", at)
    return text[start:end if end != -1 else len(text)]


def main() -> int:
    bad: list[str] = []
    allowed_hit: set[tuple[str, str]] = set()
    files = 0
    for path in sorted(CRATES.rglob("*.rs")):
        if "target" in path.relative_to(CRATES).parts:
            continue
        files += 1
        text = path.read_text(errors="replace")
        rel = path.relative_to(CRATES).as_posix()
        for m in re.finditer(r"process::id\(\)", text):
            stmt = statement_at(text, m.start())
            if not any(marker in stmt for marker in PATH_MARKERS):
                continue
            if "nanos" in stmt:
                continue
            allowed = [a for a in ALLOWED if a[0] == rel and a[1] in stmt]
            if allowed:
                allowed_hit.add((allowed[0][0], allowed[0][1]))
                if not any(c in stmt for c in COUNTER_MARKERS) and "fetch_add" not in text[max(0, m.start() - 400):m.start()]:
                    line = text.count("\n", 0, m.start()) + 1
                    bad.append(f"{rel}:{line}: a listed compiler path named by the process id with no per-call counter")
                continue
            line = text.count("\n", 0, m.start()) + 1
            bad.append(f"{rel}:{line}: a path named by the process id alone: {' '.join(stmt.split())[:140]}")
    stale = [f"{f}: `{frag}` is listed in ALLOWED and no longer found" for f, frag, _ in ALLOWED if (f, frag) not in allowed_hit]
    if bad or stale:
        for b in bad:
            print(b)
        for s in stale:
            print(s)
        if bad:
            print(
                "\nName a test's directory with the crate's scratch helper (`support::Scratch`, "
                "`glyph_cli::test_support::scratch_path`, or `crate::scratch::scratch_path` in glyph-lsp), "
                "which adds the time, so a process id the system reuses never lands in an old directory (G877)."
            )
        return 1
    print(
        f"temp dirs: {files} files read; no path is named by the process id alone "
        f"outside the {len(ALLOWED)} listed compiler paths."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
