#!/usr/bin/env python3
"""Suite 2: every documented `std` function is run under node by a test.

The signature gate (`check_stdlib_signatures.py`) holds each stdlib row to the
runtime's types. It says nothing about what a function does when it runs: a
30-day timer that fired after a millisecond (#421) and a status 0 that took the
server down (#414) both had the right types. This suite runs the functions.

The tests live in `tests/stdlib-runtime/`:

- `glyph/src/*.glyph`: Glyph programs with `@example` tests, one file per
  module, built with `glyph build`, which runs every example under node.
- `ts/*.test.ts`: TypeScript tests against the runtime, for what an example
  cannot reach: servers, sockets, timers on a fake clock, host failures.
- `known/<slug>/`: one Glyph project per documented behaviour that does not
  hold today. Its build must fail on an example.

The list of documented functions comes from the compiler, not from a hand
list: every value export `glyph llms --json` publishes for a `std/` module. A
function counts as tested when a test file writes it:

- a Glyph file that has `import std/<m>` and writes `<m>.<name>`, or that
  imports `<name>` by name (`import std/option { Some }`) and uses it;
- a TypeScript file that imports `runtime/std/<m>` as a namespace and writes
  `<alias>.<name>`, or imports `<name>` by name and uses it.

A documented function no test writes fails the check unless
`tests/stdlib-runtime/untested.txt` names it with its reason. That list only
shrinks: `LANDED_UNTESTED` below is the set it landed with, an entry outside it
fails, and an entry whose function now has a test fails until it is deleted.
The bar is an empty list. The known-failure list,
`tests/stdlib-runtime/known-failures.json`, is held the same way by
`stdlib_suite.check_known_list`.

Usage:
    python3 scripts/check_stdlib_runtime.py              # run everything and check coverage
    python3 scripts/check_stdlib_runtime.py --coverage   # coverage and lists only, run nothing
    python3 scripts/check_stdlib_runtime.py --report     # also print each function's tests
"""

from __future__ import annotations

import argparse
import json
import pathlib
import re
import subprocess
import sys
import time

import glyph_bin
import stdlib_suite

ROOT = pathlib.Path(__file__).resolve().parent.parent
SUITE = ROOT / "tests" / "stdlib-runtime"
GLYPH_PROJECT = SUITE / "glyph"
TS_DIR = SUITE / "ts"
KNOWN_DIR = SUITE / "known"
UNTESTED = SUITE / "untested.txt"

# The allowlist of untested documented functions as it landed. Never add to
# this set; it is the ceiling `untested.txt` is held under.
LANDED_UNTESTED = frozenset(
    {
        "std/io.read_line",
        "std/io.read_to_string",
        "std/process.exit",
        "std/schema.schema",
    }
)

# Documented functions that are untested because every call is refused on
# purpose (record 430 section 3). They are listed in `untested.txt` with the
# reason starting "refused on purpose:", and they do not count toward the bar.
REFUSED_ON_PURPOSE = frozenset({"std/schema.schema"})

# The known failures as they landed. Never add to this set.
LANDED_KNOWN = frozenset(
    {
        "decimal-div-zero",
        "decimal-from-int-fraction",
        "intl-best-locale-malformed-tag",
        "net-peer-address-after-close",
        "random-int-empty-range",
        "random-int-fractional-bound",
        "random-pick-empty",
        "stream-from-empty",
        "timers-infinite-delay-fires-at-once",
        "tls-network-error-without-host-prefix",
        "websocket-no-close-before-open",
    }
)

GLYPH_NS_IMPORT = re.compile(r"^import std/([a-z_]+)\s*$", re.M)
GLYPH_NAMED_IMPORT = re.compile(r"^import std/([a-z_]+)\s*\{([^}]*)\}", re.M)
TS_NS_IMPORT = re.compile(r"""^import \* as (\w+) from ["'][./]*glyph-compiler/runtime/std/([a-z_]+)(?:\.ts)?["'];""", re.M)
TS_NAMED_IMPORT = re.compile(r"""^import \{([^}]*)\} from ["'][./]*glyph-compiler/runtime/std/([a-z_]+)(?:\.ts)?["'];""", re.M)
LINE_COMMENT = re.compile(r"//[^\n]*")


def documented(binary: pathlib.Path) -> list[str]:
    """`std/<m>.<name>` for every value export the compiler publishes."""
    out = subprocess.run([str(binary), "llms", "--json"], capture_output=True, text=True, check=True).stdout
    doc = json.loads(out)
    names = []
    for module in doc["stdlib"]["modules"]:
        for e in module["exports"]:
            if e["kind"] == "value":
                names.append(f"{module['path']}.{e['name']}")
    return sorted(names)


def test_files() -> list[pathlib.Path]:
    files = sorted(GLYPH_PROJECT.glob("src/**/*.glyph"))
    files += sorted(KNOWN_DIR.glob("*/src/**/*.glyph"))
    files += sorted(TS_DIR.glob("*.test.ts"))
    return files


def referenced(path: pathlib.Path) -> set[str]:
    """The `std/<m>.<name>` a test file writes."""
    text = path.read_text()
    out: set[str] = set()
    if path.suffix == ".glyph":
        ns = [(m, m) for m in GLYPH_NS_IMPORT.findall(text)]
        named = [(m, names) for m, names in GLYPH_NAMED_IMPORT.findall(text)]
    else:
        ns = [(alias, m) for alias, m in TS_NS_IMPORT.findall(text)]
        named = [(m, names) for names, m in TS_NAMED_IMPORT.findall(text)]
    body = LINE_COMMENT.sub("", text)
    # The import lines themselves are not uses.
    body_no_imports = re.sub(r"^import [^\n]*$", "", body, flags=re.M)
    for alias, module in ns:
        for name in re.findall(rf"(?<!\w)(?<!\w\.){re.escape(alias)}\.([A-Za-z_]\w*)", body_no_imports):
            out.add(f"std/{module}.{name}")
    for module, names in named:
        for item in names.split(","):
            item = item.strip().removeprefix("type ").strip()
            if not item:
                continue
            parts = item.split(" as ")
            name, local = parts[0].strip(), parts[-1].strip()
            if re.search(rf"(?<!\w)(?<!\w\.){re.escape(local)}\b", body_no_imports):
                out.add(f"std/{module}.{name}")
    return out


def read_untested() -> dict[str, str]:
    out: dict[str, str] = {}
    for line in UNTESTED.read_text().splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        name, _, reason = line.partition(" ")
        out[name] = reason.strip()
    return out


def coverage(binary: pathlib.Path, report: bool) -> tuple[list[str], int, int, int]:
    """(problems, documented, tested, allowlisted)."""
    docs = documented(binary)
    by_fn: dict[str, list[str]] = {d: [] for d in docs}
    for f in test_files():
        for r in referenced(f):
            if r in by_fn:
                by_fn[r].append(str(f.relative_to(SUITE)))
    untested_list = read_untested()
    problems: list[str] = []
    untested = [d for d, fs in by_fn.items() if not fs]
    for d in untested:
        if d not in untested_list:
            problems.append(f"{d} is documented and no test runs it (add a test; the allowlist only shrinks)")
    for name, reason in untested_list.items():
        if name not in by_fn:
            problems.append(f"untested.txt names {name}, which is not a documented std function: delete the line")
        elif by_fn[name]:
            problems.append(f"untested.txt names {name}, which {by_fn[name][0]} now tests: delete the line")
        if not reason:
            problems.append(f"untested.txt names {name} with no reason")
        if name not in LANDED_UNTESTED:
            problems.append(f"untested.txt gained {name}: the list only shrinks")
        if reason.startswith("refused on purpose:") != (name in REFUSED_ON_PURPOSE):
            problems.append(
                f"untested.txt: only {', '.join(sorted(REFUSED_ON_PURPOSE))} may be marked "
                "\"refused on purpose:\", and it must be"
            )
    if report:
        for d, fs in by_fn.items():
            print(f"{d:<42} {', '.join(sorted(set(fs))) or '-'}")
    tested = len(docs) - len(untested)
    open_entries = [n for n, r in untested_list.items() if not r.startswith("refused on purpose:")]
    return problems, len(docs), tested, len(open_entries)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--coverage", action="store_true", help="check coverage and the lists; run no test")
    ap.add_argument("--report", action="store_true", help="print each documented function and its tests")
    args = ap.parse_args()

    binary = glyph_bin.resolve()
    start = time.monotonic()
    problems, total, tested, allowed = coverage(binary, args.report)

    found = set(stdlib_suite.ts_known_slugs(TS_DIR)) | set(stdlib_suite.glyph_known_slugs(KNOWN_DIR))
    problems += stdlib_suite.check_known_list(SUITE, found, LANDED_KNOWN)

    examples = ts_passed = 0
    if not args.coverage:
        code, out = stdlib_suite.build_examples(binary, GLYPH_PROJECT)
        m = stdlib_suite.EXAMPLES_PASSED.search(out)
        examples = int(m.group(1)) if m else 0
        if code != 0:
            problems.append("the Glyph suite failed:\n" + out[-4000:])
        elif "warning" in out.lower() or "error" in out.lower():
            problems.append("the Glyph suite built with diagnostics; it must build clean:\n" + out[-4000:])
        for slug in stdlib_suite.glyph_known_slugs(KNOWN_DIR):
            changed = stdlib_suite.run_glyph_known(binary, KNOWN_DIR / slug)
            if changed:
                problems.append(f"known failure {slug} {changed}")
        ok, ts_passed, ts_failed, tail = stdlib_suite.run_ts(sorted(TS_DIR.glob("*.test.ts")), timeout_s=180)
        if not ok:
            problems.append(f"the TypeScript suite failed ({ts_failed} failing):\n{tail}")

    print(
        f"stdlib runtime: {tested} of {total} documented std functions tested, "
        f"{allowed} on the untested allowlist (bar 0), "
        f"{len(REFUSED_ON_PURPOSE)} refused on purpose, "
        f"{len(found)} known failures"
        + ("" if args.coverage else f"; {examples} examples and {ts_passed} TypeScript tests passed")
        + f" ({time.monotonic() - start:.0f}s)"
    )
    if problems:
        print()
        for p in problems:
            print(f"FAIL {p}")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
