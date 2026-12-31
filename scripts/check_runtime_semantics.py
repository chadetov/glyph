#!/usr/bin/env python3
"""The run-time property test of the core semantics, at its full count.

`glyph-compiler/crates/glyph-emit/tests/runtime_semantics.rs` generates Glyph
programs in five categories from a fixed seed (effects in order across `?`,
short-circuit evaluation, nested matches, loop counts, captured values), runs
each one emitted under `tsx`, and compares its trace of effects and its result
with a reference evaluator written in the test.

`cargo test` runs a fixed sample of each category. This script runs the bar:
2000 programs per category, with zero mismatches outside the test's list of
known failures, each of which names the open pull request that fixes it. The
README next to the test states the same.

It needs `cargo`, `node` and `tsx` on PATH. The test reports a missing `tsx`
as a failure when CI is set, and so does this script.

Usage:
    python3 scripts/check_runtime_semantics.py              # the bar, 2000 per category
    python3 scripts/check_runtime_semantics.py --count 500  # a quicker look
    python3 scripts/check_runtime_semantics.py --shrink     # shrink each mismatch it prints
"""

from __future__ import annotations

import argparse
import os
import pathlib
import shutil
import subprocess
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
COMPILER = ROOT / "glyph-compiler"

# The bar the suite is held to. The test's own `BAR` constant says the same,
# and `the_sample_is_smaller_than_the_bar` keeps the cargo sample below it.
BAR = 2000


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--count", type=int, default=BAR, help="programs per category")
    ap.add_argument("--shrink", action="store_true", help="shrink each printed mismatch")
    ap.add_argument("--only", help="run one category (try_order, short_circuit, nested_match, loops, captures)")
    args = ap.parse_args()

    if shutil.which("tsx") is None:
        print("tsx is not on PATH: the suite cannot run", file=sys.stderr)
        return 1

    env = dict(os.environ)
    env["GLYPH_RUNTIME_SEMANTICS_PROGRAMS"] = str(args.count)
    if args.shrink:
        env["GLYPH_RUNTIME_SEMANTICS_SHRINK"] = "1"
    if args.only:
        env["GLYPH_RUNTIME_SEMANTICS_ONLY"] = args.only

    start = time.monotonic()
    code = subprocess.call(
        [
            "cargo",
            "test",
            "--locked",
            "-p",
            "glyph-emit",
            "--test",
            "runtime_semantics",
            "--",
            "--nocapture",
        ],
        cwd=COMPILER,
        env=env,
    )
    elapsed = time.monotonic() - start
    print(f"runtime semantics: {args.count} programs per category, exit {code}, {elapsed:.0f}s")
    if code == 0 and args.count < BAR and not args.only:
        print(f"note: {args.count} is below the bar of {BAR}; this run does not count for a release")
    return code


if __name__ == "__main__":
    raise SystemExit(main())
