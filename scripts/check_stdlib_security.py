#!/usr/bin/env python3
"""Suite 4: the security checklist for std/http, std/websocket, std/fs and the run cache.

Each item of the checklist is a set of tests in `tests/stdlib-security/`, run
under `tsx --test` against the runtime (and, for the run cache, against the
compiler). A test's name starts with the item it belongs to (`500:`,
`body limit:`, `symlinks:` and so on), and `CHECKLIST` below says which file
must carry at least one test for each item, so an item cannot lose its last
test without this failing.

An item that does not hold today is a `known("<slug>", ...)` test, which passes
while its body fails. `tests/stdlib-security/known-failures.json` names each
slug and its finding. That list only shrinks: `LANDED_KNOWN` is the set it
landed with, a slug outside it fails, and a known failure that starts passing
fails until its entry and its marker are removed. The bar is every test
passing with that list empty; the README next to the tests says the same.

Usage:
    python3 scripts/check_stdlib_security.py
"""

from __future__ import annotations

import os
import pathlib
import re
import sys
import time

import glyph_bin
import stdlib_suite

ROOT = pathlib.Path(__file__).resolve().parent.parent
SUITE = ROOT / "tests" / "stdlib-security"

# item -> [(file, test-name prefix)]: each pair must name at least one test.
CHECKLIST: dict[str, list[tuple[str, str]]] = {
    "no exception text in a 500 body (#365)": [("http.test.ts", "500:")],
    "message and body size limits (#416)": [
        ("http.test.ts", "body limit:"),
        ("http.test.ts", "header limit:"),
        ("websocket.test.ts", "message limit:"),
        ("websocket.test.ts", "handshake limit:"),
    ],
    "path traversal in fs": [("fs.test.ts", "traversal:")],
    "symlink handling, fs and the run cache (#425)": [
        ("fs.test.ts", "symlinks:"),
        ("cache.test.ts", "symlinks:"),
        ("cache.test.ts", "cache permissions:"),
    ],
    "header injection (CR/LF in header values)": [("http.test.ts", "header injection:")],
    "read timeouts (a slow client)": [
        ("http.test.ts", "read timeout:"),
        ("websocket.test.ts", "read timeout:"),
    ],
}

# The known failures as they landed. Never add to this set.
LANDED_KNOWN = frozenset(
    {
        "fetch-response-body-unbounded",
        "fs-no-contained-path",
        "fs-write-follows-planted-symlink",
        "websocket-no-handshake-timeout",
    }
)

TEST_NAME = re.compile(r"""^(?:test|known)\((?:\s*["'][a-z0-9-]+["'],)?\s*["']([^"']+)["']""", re.M)


def main() -> int:
    start = time.monotonic()
    problems: list[str] = []
    for item, needs in CHECKLIST.items():
        for file, prefix in needs:
            f = SUITE / file
            names = TEST_NAME.findall(f.read_text()) if f.is_file() else []
            if not any(n.startswith(prefix) for n in names):
                problems.append(f"checklist item `{item}` has no `{prefix}` test in {file}")

    found = set(stdlib_suite.ts_known_slugs(SUITE))
    problems += stdlib_suite.check_known_list(SUITE, found, LANDED_KNOWN)

    # The run-cache tests run the compiler.
    os.environ.setdefault("GLYPH_BIN", str(glyph_bin.resolve()))
    ok, passed, failed, tail = stdlib_suite.run_ts(sorted(SUITE.glob("*.test.ts")), timeout_s=300)
    if not ok:
        problems.append(f"the security suite failed ({failed} failing):\n{tail}")

    print(
        f"stdlib security: {len(CHECKLIST)} checklist items, {passed} tests passed, "
        f"{len(found)} known failures (bar 0) ({time.monotonic() - start:.0f}s)"
    )
    if problems:
        print()
        for p in problems:
            print(f"FAIL {p}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
