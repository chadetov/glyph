#!/usr/bin/env python3
"""Every stored gap probe parses and belongs to a gap that is still open.

A probe under `tests/gap-probes/GNNN/` is how `scripts/recheck_gaps.py`
re-reproduces a gap and stamps it (the format is in
`tests/gap-probes/README.md`). This gate runs no compiler. It checks that:

  - every folder there is named `G<number>`, and the only loose file is the
    README;
  - every probe.json parses and is well formed, by the same validator the
    runner uses, so the two never disagree;
  - the gap it names is defined in docs/dogfooding-gaps.md;
  - that gap is open or partly fixed. A probe for a `[FIXED]` gap fails: the
    probe would keep reproducing a closed gap, or start failing for a reason
    nobody is tracking. A probe for a decided, resolved or duplicate entry
    fails the same way.

Exits 1 on any problem.
"""

from __future__ import annotations

import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts"))
import check_gaps  # noqa: E402
import recheck_gaps  # noqa: E402

PROBES = recheck_gaps.PROBES


def ledger_status() -> dict[int, str]:
    status: dict[int, str] = {}
    for num, marker in check_gaps.ENTRY.findall(check_gaps.GAPS.read_text()):
        status.setdefault(int(num), check_gaps.marker_word(marker or ""))
    return status


def main() -> int:
    if not PROBES.exists():
        print(f"no {PROBES.relative_to(ROOT)}; nothing to check.")
        return 0
    status = ledger_status()
    problems: list[str] = []
    count = 0

    for entry in sorted(PROBES.iterdir()):
        if entry.is_file():
            if entry.name != "README.md":
                problems.append(f"{entry.name}: a loose file; probes live in G<number>/ folders")
            continue
        if not recheck_gaps.PROBE_DIR.match(entry.name):
            problems.append(f"{entry.name}/: not a gap number; name the folder G<number>")
            continue
        count += 1
        _, errs = recheck_gaps.load_probe(entry)
        problems.extend(errs)

        n = int(entry.name[1:])
        word = status.get(n)
        if word is None:
            problems.append(f"{entry.name}: the ledger defines no {entry.name}")
        elif word in check_gaps.FIXED:
            problems.append(f"{entry.name} is marked [FIXED] in the ledger: delete the probe or reopen the gap")
        elif word in check_gaps.SETTLED:
            problems.append(f"{entry.name} is marked [{word}] in the ledger, so nothing reproduces it: "
                            f"delete the probe or reopen the gap")

    if problems:
        print("gap probe problems:")
        for p in problems:
            print(f"  {p}")
        return 1
    print(f"gap probes OK: {count} probe(s), each well formed and naming an open gap.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
