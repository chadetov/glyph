"""G171's measure: how many diagnostics land inside a function body.

The proxy is the indentation of a diagnostic's primary line: two or more
spaces puts it inside a body. Each unit is checked with `check --no-tsc
--no-test --json` on a scratch copy: every case under `catches/`, every entry
under `tests/negative` (a directory, or a single `.glyph` file) and every app
under `examples/apps`. This is a narrower measure than the ledger's original
count of 21,047 diagnostics, whose method was not kept, and the two are not
comparable.

Run by `scripts/recheck_gaps.py` with GLYPH_BIN and GLYPH_REPO set.
"""

import json
import os
import pathlib
import shutil
import subprocess
import tempfile

REPO = pathlib.Path(os.environ["GLYPH_REPO"])
GLYPH = os.environ["GLYPH_BIN"]


def units():
    found = [d for d in sorted((REPO / "catches").iterdir()) if d.is_dir()]
    negative = [e for e in sorted((REPO / "tests" / "negative").iterdir()) if e.is_dir() or e.suffix == ".glyph"]
    apps = [d for d in sorted((REPO / "examples" / "apps").iterdir()) if d.is_dir() and any(d.glob("*.glyph"))]
    return found, negative, apps


def diagnostics(src: pathlib.Path):
    """`(severity, indented)` for each diagnostic `src` gives on its own."""
    work = pathlib.Path(tempfile.mkdtemp())
    root = work / "u"
    try:
        if src.is_dir():
            shutil.copytree(src, root, ignore=shutil.ignore_patterns("node_modules"))
        else:
            root.mkdir()
            shutil.copy(src, root / src.name)
        out = subprocess.run([GLYPH, "check", "--no-tsc", "--no-test", "--json", "."],
                             cwd=root, capture_output=True, text=True).stdout
        try:
            report = json.loads(out)
        except json.JSONDecodeError:
            return []
        got = []
        for d in report.get("diagnostics", []):
            line = (d.get("range") or {}).get("start", {}).get("line")
            path = root / d.get("file", "")
            indented = False
            if line and path.is_file():
                lines = path.read_text().split("\n")
                if 0 < line <= len(lines):
                    indented = lines[line - 1].startswith("  ")
            got.append((d.get("severity"), indented))
        return got
    finally:
        shutil.rmtree(work, ignore_errors=True)


def main():
    found, negative, apps = units()
    neg = [x for e in negative for x in diagnostics(e)]
    every = [x for u in found + apps for x in diagnostics(u)] + neg
    errors = [x for x in every if x[0] == "error"]
    share = lambda xs: sum(1 for _, i in xs if i)
    print(f"units: {len(found)} catches, {len(negative)} negative entries, {len(apps)} apps")
    print(f"diagnostics: {len(every)}, indented {share(every)} ({100 * share(every) / max(1, len(every)):.1f}%)")
    print(f"errors: {len(errors)}, indented {share(errors)} ({100 * share(errors) / max(1, len(errors)):.1f}%)")
    print(f"negative entries: {len(neg)}, indented {share(neg)}")
    print("inside function bodies: " + ("majority" if share(every) * 2 > len(every) else "minority"))


main()
