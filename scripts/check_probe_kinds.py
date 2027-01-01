#!/usr/bin/env python3
"""Every stored gap probe says which kind of gap it shows.

`scripts/check_no_tsc_agreement.py` measures gate condition 3, and it refuses
to start while any probe under `tests/gap-probes/` is ambiguous: a probe whose
commands do not settle whether it shows a missed refusal, a false refusal or
neither, and whose probe.json has no `kind` of "missed-refusal",
"false-refusal" or "other". A probe filed with another word there stopped the
tool for two releases, and nothing failed until someone ran it.

This runs the tool's own loading and kind-check step (`probe_programs`), and
nothing else: no compiler, no npm. It fails on every ambiguous probe, naming
why, so a probe filed without a kind fails the release that files it.

Exits 1 on any ambiguous probe.
"""

from __future__ import annotations

import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts"))
import check_no_tsc_agreement as agreement  # noqa: E402


def main() -> int:
    excluded: list[tuple[str, str]] = []
    ambiguous: list[tuple[str, str]] = []
    programs = agreement.probe_programs(excluded, ambiguous)
    if ambiguous:
        print("these probes carry no usable `kind` "
              "(\"missed-refusal\", \"false-refusal\" or \"other\"), so the agreement tool cannot run:")
        for name, why in sorted(ambiguous):
            print(f"  {name}: {why}")
        return 1
    print(f"probe kinds OK: {len(programs)} probe program(s) are condition 3's subject, "
          f"{len(excluded)} excluded with a reason, none ambiguous.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
