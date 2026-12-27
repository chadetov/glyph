#!/usr/bin/env python3
"""Text a user reads cites decisions by D-number or gap number, never as "record N".

The ledger, `docs/roadmap/releases.md` and code comments may say where a
decision came from ("record 254"). Text a user reads may not: it cites the
decision by its D-number or gap number, or says it in plain words. This gate
refuses the pattern `record <number>`, also when a line break falls between
the two words, in:

  - the site sources (`site/`, diary posts included) and the generated `web/`;
  - the guide `glyph llms` prints: `AGENTS.md`, `docs/reference/agent-guide.md`,
    `llms.txt`, and the D-decision titles of `docs/language/spec.md`, which
    `glyph llms` lists as its decision index;
  - the `--explain` catalogue, `docs/error-codes.md`;
  - the public docs: `docs/README.md`, `docs/guide/`, `docs/reference/` and
    `docs/language/` (for `spec.md`, its D-decision titles only, as above);
  - the string literals of the compiler crates' sources, outside their test
    modules: error messages, help lines, `--explain` text and MCP tool
    descriptions are all written there. Comments are left alone.

Exempt: the ledger (`docs/dogfooding-gaps.md`), `docs/roadmap/`,
`docs/implementation-plan.md`, `docs/open-questions.md` and `archive/`, which
are records of how decisions were reached.

Exits 1 with one line per hit.

    python3 scripts/check_record_citations.py
    python3 scripts/test_check_record_citations.py   # the gate's own tests
"""

from __future__ import annotations

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
# One space or one line break between the words, and a number that is not
# the start of a version (`a record` ending a line before `0.1.38`).
PATTERN = re.compile(r"\brecords?(?:[ \t]+|[ \t]*\n[ \t]*)\d+(?!\.\d)", re.IGNORECASE)

TEXT_FILES = ["AGENTS.md", "llms.txt", "docs/error-codes.md", "docs/README.md"]
TEXT_TREES = ["site", "web", "docs/guide", "docs/reference", "docs/language"]
TEXT_SUFFIXES = {".html", ".md", ".json", ".txt", ".xml", ".js"}
SPEC = "docs/language/spec.md"
CRATES = "glyph-compiler/crates"


def text_hits(rel: str, text: str) -> list[str]:
    out = []
    for m in PATTERN.finditer(text):
        line = text.count("\n", 0, m.start()) + 1
        out.append(f"{rel}:{line}: `{' '.join(m.group(0).split())}`")
    return out


def spec_title_hits(rel: str, text: str) -> list[str]:
    """Hits in the D-decision titles, the bold opener `glyph llms` lists."""
    out = []
    for n, line in enumerate(text.split("\n"), 1):
        m = re.match(r"- \*\*(D\d+\..*?)\*\*", line)
        if m:
            for hit in PATTERN.finditer(m.group(1)):
                out.append(f"{rel}:{n}: `{hit.group(0)}` in the title of {m.group(1).split('.')[0]}")
    return out


def rust_strings(src: str) -> list[tuple[int, str]]:
    """Each string literal of `src` with the line it starts on, comments and
    character literals skipped, and nothing after a `#[cfg(test)]` module."""
    cut = re.search(r"^#\[cfg\(test\)\]\s*\n\s*(pub(\(crate\))? )?mod \w+", src, re.M)
    if cut:
        src = src[: cut.start()]
    out: list[tuple[int, str]] = []
    i, line, n = 0, 1, len(src)
    while i < n:
        c = src[i]
        if c == "\n":
            line += 1
            i += 1
        elif src.startswith("//", i):
            j = src.find("\n", i)
            i = n if j < 0 else j
        elif src.startswith("/*", i):
            j = src.find("*/", i + 2)
            j = n if j < 0 else j + 2
            line += src.count("\n", i, j)
            i = j
        elif c == "r" and re.match(r'r#*"', src[i:]) and not (i and (src[i - 1].isalnum() or src[i - 1] == "_")):
            hashes = re.match(r"r(#*)\"", src[i:]).group(1)
            start = i + 2 + len(hashes)
            end = src.find('"' + hashes, start)
            end = n if end < 0 else end
            out.append((line, src[start:end]))
            line += src.count("\n", i, end)
            i = end + 1 + len(hashes)
        elif c == '"':
            j = i + 1
            while j < n and src[j] != '"':
                j += 2 if src[j] == "\\" else 1
            out.append((line, src[i + 1 : j]))
            line += src.count("\n", i, j)
            i = j + 1
        elif c == "'" and re.match(r"'(\\.|[^\\'])'", src[i:]):
            i += len(re.match(r"'(\\.|[^\\'])'", src[i:]).group(0))
        else:
            i += 1
    return out


def rust_hits(rel: str, src: str) -> list[str]:
    out = []
    for line, s in rust_strings(src):
        for m in PATTERN.finditer(s):
            out.append(f"{rel}:{line}: `{m.group(0)}` in a string literal")
    return out


def scan(root: pathlib.Path = ROOT) -> list[str]:
    hits: list[str] = []
    for rel in TEXT_FILES:
        p = root / rel
        if p.is_file():
            hits += text_hits(rel, p.read_text(errors="replace"))
    for tree in TEXT_TREES:
        base = root / tree
        if not base.is_dir():
            continue
        for p in sorted(base.rglob("*")):
            if p.is_file() and p.suffix in TEXT_SUFFIXES and str(p.relative_to(root)) != SPEC:
                hits += text_hits(str(p.relative_to(root)), p.read_text(errors="replace"))
    spec = root / SPEC
    if spec.is_file():
        hits += spec_title_hits(SPEC, spec.read_text())
    crates = root / CRATES
    if crates.is_dir():
        for p in sorted(crates.glob("*/src/**/*.rs")):
            hits += rust_hits(str(p.relative_to(root)), p.read_text(errors="replace"))
    return hits


def main() -> int:
    hits = scan()
    if hits:
        print("record citations in user-facing text (cite the D-number or gap number instead):")
        for h in hits:
            print("  - " + h)
        return 1
    print("record citations OK: none in the site, the guide, the public docs, the explain catalogue or the compiler's strings.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
