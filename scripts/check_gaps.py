#!/usr/bin/env python3
"""Backlog discipline: every gap in docs/dogfooding-gaps.md carries a status, and
the count in the header matches the entries.

The gap list grows one dogfooding trip at a time, and the status markers fell
behind the source once already: entries stayed unmarked long after the release
that closed them, so working out what was actually left meant re-reading all 59
against the compiler. This keeps that from recurring.

Open entries also carry evidence, not just a description. A gap is a claim about
a compiler that keeps moving, and the claims rot: one reconciliation pass found
five of ten entries already fixed, closable with no code change, or resting on a
premise that had stopped being true. A release spent implementing a fix for a gap
that closed two releases ago is a release spent on nothing. So every open entry
records the version it was last reproduced against, and the stamp has to be
recent:

    *Reproduced against 0.1.68.*

Hard-fails (exit 1) when:
  - a `G` entry carries a marker other than `[FIXED]`, `[HALF FIXED]` or
    `[DECIDED]`, each optionally followed by a note after a dash
    (`[DECIDED - not planned]`); no marker means open,
  - the same `G` number is defined twice with different markers,
  - a `[DECIDED - duplicate of GNNN]` names a number the ledger does not
    define, or one that is itself a duplicate (the canonical entry is one step
    away, never a chain),
  - the header's reconciled counts disagree with the entries,
  - an open entry has no `Reproduced against <version>` stamp,
  - that stamp is more than STALE_AFTER patch releases behind the current one.

Numbering gaps (a missing G number) is fine: entries get retired.
"""

from __future__ import annotations

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
GAPS = ROOT / "docs" / "dogfooding-gaps.md"

# The documented vocabulary, from the file's own "Reading the markers" section:
# four statuses, the fourth being no marker (open). A marker may carry a note
# after a dash ("[DECIDED - documented v1 stance]"), which is read as its word.
# Older spellings (RESOLVED, IMPROVED, DUPLICATE, a bare HALF) were mapped to
# these in 0.1.296 and are refused, so every reader of the ledger, this gate and
# the agreement check alike, reads one vocabulary.
FIXED = {"FIXED"}
PARTIAL = {"HALF"}
SETTLED = {"DECIDED"}
KNOWN = FIXED | PARTIAL | SETTLED
MARKER = re.compile(r"^\[(FIXED|HALF FIXED|DECIDED)(?: - [^\]]+)?\]$")
# An entry filed twice is closed as `[DECIDED - duplicate of G594]`: its
# reproductions, probe and known rows move into the canonical entry.
DUPLICATE_OF = re.compile(r"^\[DECIDED - duplicate of G(\d+)\]$")

ENTRY = re.compile(r"\*\*G(\d+)\.\s*(\[[^\]]*\])?")

# An open entry says when it was last reproduced. Beyond this many patch
# releases the evidence is too old to act on without re-checking.
STALE_AFTER = 5
REPRODUCED = re.compile(r"Reproduced against (\d+)\.(\d+)\.(\d+)")
PACKAGE = ROOT / "npm" / "glyph" / "package.json"

# A marker written inside backticks (``**G70. `[FIXED]` ...``) does not parse as
# one, so the entry silently counts as open while reading as closed. Two entries
# sat like that for releases, and the counts they were reconciled against were
# wrong the whole time. A marker is either a real marker or it is not written.
QUOTED_MARKER = re.compile(r"\*\*G(\d+)\.\s*`\[")
COUNTS = re.compile(
    r"of (\d+) entries, (\d+) are fixed, (\d+) are partly fixed, "
    r"(\d+) are decided, and (\d+) (?:are|is) open",
)


def marker_word(marker: str) -> str:
    """`[HALF FIXED]` -> `HALF`; `[]`/absent -> `` (open)."""
    if not marker:
        return ""
    return marker.strip("[]").split()[0].upper() if marker.strip("[]").split() else ""


def current_version() -> tuple[int, int, int]:
    import json

    v = json.loads(PACKAGE.read_text())["version"]
    a, b, c = v.split(".")
    return int(a), int(b), int(c)


def entry_blocks(text: str) -> dict[int, str]:
    """G number -> the prose of its first definition."""
    hits = [(m.start(), int(m.group(1))) for m in ENTRY.finditer(text)]
    blocks: dict[int, str] = {}
    for i, (pos, n) in enumerate(hits):
        if n in blocks:
            continue
        end = hits[i + 1][0] if i + 1 < len(hits) else len(text)
        blocks[n] = text[pos:end]
    return blocks


def check_evidence(text: str, open_numbers: list[int]) -> list[str]:
    cur = current_version()
    floor = (cur[0], cur[1], max(0, cur[2] - STALE_AFTER))
    blocks = entry_blocks(text)
    out: list[str] = []

    for n in sorted(open_numbers):
        # An entry keeps every reproduction it has had, oldest first, so the
        # newest stamp is the one that says how fresh the evidence is.
        stamps = [
            tuple(int(g) for g in m.groups())
            for m in REPRODUCED.finditer(blocks.get(n, ""))
        ]
        m = max(stamps) if stamps else None
        if not m:
            out.append(
                f"G{n} is open with no evidence. Reproduce it against the compiler "
                f"you just built and add: *Reproduced against "
                f"{cur[0]}.{cur[1]}.{cur[2]}.*"
            )
            continue
        stamp = m
        if stamp < floor:
            out.append(
                f"G{n} was last reproduced against {stamp[0]}.{stamp[1]}.{stamp[2]}, "
                f"more than {STALE_AFTER} releases ago. Re-check it before acting on it."
            )
    return out


def main() -> int:
    if not GAPS.exists():
        print(f"missing {GAPS.relative_to(ROOT)}")
        return 1
    text = GAPS.read_text()

    # First definition of a G number wins; a later bare mention is a reference,
    # not a redefinition. A genuine double-definition with a different marker is
    # the ambiguity worth failing on.
    status: dict[int, str] = {}
    duplicate_of: dict[int, int] = {}
    bad: list[str] = []

    for num in QUOTED_MARKER.findall(text):
        bad.append(
            f"G{num}: its status marker is inside backticks, so it does not "
            f"count. Write it as `**G{num}. [FIXED] ...`"
        )
    for num, marker in ENTRY.findall(text):
        n = int(num)
        word = marker_word(marker or "")
        if marker and not MARKER.match(marker):
            bad.append(
                f"G{n} has marker {marker}; write [FIXED], [HALF FIXED] or [DECIDED], "
                f"with any note after a dash: [DECIDED - duplicate of G431]"
            )
            continue
        # Two definitions of one number is an ambiguity whatever the markers
        # say. The spec carried a D43 collision for four releases and
        # `glyph llms --json` found it; the ledger carried a G65 collision for
        # far longer and nothing looked. A round that finds a gap already
        # recorded writes `**G65 again. [FIXED] ...`, which reads as the same
        # entry and is not a second definition.
        dm = DUPLICATE_OF.match(marker or "")
        if dm and n not in status:
            duplicate_of[n] = int(dm.group(1))
        if n in status:
            bad.append(
                f"G{n} is defined twice. A number is an identity: give the second "
                f"entry the next free number, or, when it is the same gap found "
                f"again, write its heading `**G{n} again. [MARKER] ...` so it reads "
                f"as one entry."
            )
            continue
        status[n] = word

    for n, target in sorted(duplicate_of.items()):
        if target == n or target not in status:
            bad.append(
                f"G{n} is a duplicate of G{target}, which the ledger does not define. "
                f"Point it at the canonical entry."
            )
        elif target in duplicate_of:
            bad.append(
                f"G{n} is a duplicate of G{target}, which is itself a duplicate of "
                f"G{duplicate_of.get(target)}. Point it at the canonical entry directly."
            )

    if bad:
        print("gap marker problems:")
        for b in bad:
            print(f"  {b}")
        print("allowed markers: [FIXED], [HALF FIXED], [DECIDED], each with an optional ' - note', or none for open.")
        return 1

    total = len(status)
    fixed = sum(1 for w in status.values() if w in FIXED)
    partly = sum(1 for w in status.values() if w in PARTIAL)
    settled = sum(1 for w in status.values() if w in SETTLED)
    openn = sum(1 for w in status.values() if not w)

    # The sentence wraps across lines in the markdown, so match on a
    # whitespace-collapsed copy.
    m = COUNTS.search(" ".join(text.split()))
    if not m:
        print("no reconciled-count sentence found in the header.")
        print("add one reading: of N entries, N are fixed, N are partly fixed, N are decided, and N are open")
        return 1

    claimed = tuple(int(g) for g in m.groups())
    actual = (total, fixed, partly, settled, openn)
    if claimed != actual:
        labels = ("entries", "fixed", "partly fixed", "decided", "open")
        print("the header's counts no longer match the entries:")
        for label, c, a in zip(labels, claimed, actual):
            flag = "" if c == a else "   <-- "
            print(f"  {label:18} header says {c:3}, entries say {a:3}{flag}")
        print("\nupdate the sentence in 'Reading the markers' to match, and mark any gap this")
        print("release closed with [FIXED] plus a note saying what closed it.")
        return 1

    stale = check_evidence(text, [n for n, w in status.items() if not w])
    if stale:
        print("open gaps whose evidence is missing or too old:")
        for s in stale:
            print(f"  {s}")
        print()
        print("A gap is a claim about a compiler that keeps moving. Reproducing it is")
        print("cheap; implementing a fix for one that already closed is not.")
        return 1

    print(
        f"gap list OK: {total} entries, {fixed} fixed, {partly} partly fixed, "
        f"{settled} decided, {openn} open (each reproduced recently)."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
