#!/usr/bin/env python3
"""Tests for check_closed_gaps.py: an open entry claiming a shipped fix is
refused, `[FIXED]` is taken as it stands, and `[HALF FIXED]` passes only when
it names its open half.

    python3 scripts/test_check_closed_gaps.py
"""
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import check_closed_gaps as c  # noqa: E402

CUR = (0, 1, 270)


def gaps(*entries: str) -> str:
    return "\n\n".join(entries) + "\n"


def main() -> int:
    cases = [
        ("open, claims a shipped fix", gaps("- **G1. A thing.** Fixed in 0.1.269."), [1], []),
        ("open, claims a later fix", gaps("- **G2. A thing.** Fixed in 0.1.299."), [], []),
        ("fixed", gaps("- **G3. [FIXED] A thing.** Fixed in 0.1.200."), [], []),
        ("half fixed, open half named",
         gaps("- **G4. [HALF FIXED] A thing.** Half fixed in 0.1.246. The open half: the arms; it ships after G841."), [], []),
        ("half fixed, no open half", gaps("- **G5. [HALF FIXED] A thing.** Fixed in 0.1.246."), [], [5]),
        ("half fixed, no fix claimed", gaps("- **G6. [HALF FIXED] A thing.** Partly done."), [], []),
    ]
    failed = 0
    for label, text, want_bad, want_half in cases:
        bad, half = c.findings(text, CUR)
        got_bad = [n for n, _, _ in bad]
        if got_bad != want_bad or half != want_half:
            failed += 1
            print(f"FAIL {label}: bad {got_bad} (want {want_bad}), half {half} (want {want_half})")
    if failed:
        return 1
    print(f"check_closed_gaps tests OK: {len(cases)} cases")
    return 0


if __name__ == "__main__":
    sys.exit(main())
