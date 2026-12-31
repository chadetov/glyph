#!/usr/bin/env python3
"""Every released version carries the date its tag was cut, in both places.

A release has a date in three places: the commit its tag `v0.1.N` points at,
the `date` in the front matter of `site/releases/0.1.N.html`, and the
`Shipped YYYY-MM-DD` of its entry in `docs/roadmap/releases.md`. The page and
the entry were written by hand, so they drifted: the ship dates of 0.1.276 to
0.1.297 were wrong until 0.1.298 corrected them, and nothing would have caught
it again.

The tag is the source. For every tag `v0.1.N` this reads the commit date
(`git log -1 --format=%cs v0.1.N`) and checks that

  - the release page's `date` is that day, and
  - the version's `Shipped` entry in the roadmap names that day.

A version with no tag yet (the one being released) is skipped, and so is a
tagged version with no page, which `check_releases.py` reports. The roadmap
entries of a few early releases were written before entries carried a date;
they are listed in UNDATED and may stay undated. Any other `Shipped` entry
without a date fails, and so does an UNDATED entry that gains one, so the list
only shrinks.

KNOWN lists the dates that disagreed with their tags when this gate was
written, by place and version. Each is a release whose tagged commit fell on
one side of midnight and whose page or entry was dated from the other. They
are left as written, since a page and an entry are history; the gate fails on
a disagreement not in KNOWN, and on a KNOWN one that now agrees, so a
correction has to take its line out with it.

Exits 1 on any mismatch, printing each one.
"""

from __future__ import annotations

import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
PAGES = ROOT / "site" / "releases"
ROADMAP = ROOT / "docs" / "roadmap" / "releases.md"

# Roadmap entries written before an entry carried its ship date.
UNDATED = {
    "0.1.5", "0.1.6", "0.1.7", "0.1.8", "0.1.10", "0.1.11", "0.1.12",
    "0.1.96", "0.1.97", "0.1.98", "0.1.99", "0.1.100", "0.1.101", "0.1.102",
    "0.1.103", "0.1.104", "0.1.105", "0.1.106", "0.1.107", "0.1.108",
}

# (place, version): the dates that disagreed with the tag when this gate was
# written, 2026-12-31.
KNOWN = {
    ("page", "0.1.132"), ("page", "0.1.201"), ("page", "0.1.222"),
    ("page", "0.1.225"), ("page", "0.1.230"), ("page", "0.1.249"),
    ("roadmap", "0.1.127"), ("roadmap", "0.1.132"), ("roadmap", "0.1.146"),
    ("roadmap", "0.1.201"), ("roadmap", "0.1.222"), ("roadmap", "0.1.225"),
    ("roadmap", "0.1.230"), ("roadmap", "0.1.249"),
}

ENTRY = re.compile(r"^(?:\*\*|## )(0\.1\.\d+) — Shipped(?: (\d{4}-\d{2}-\d{2}))?", re.M)
PAGE_DATE = re.compile(r"\A---\n(?:.*\n)*?date: (\S+)\n(?:.*\n)*?---\n", re.M)


def tag_dates() -> dict[str, str]:
    """Each `v0.1.N` tag's version and the day of the commit it points at."""
    names = subprocess.run(
        ["git", "tag", "--list", "v0.1.*"],
        cwd=ROOT, capture_output=True, text=True, check=True,
    ).stdout.split()
    return {name.removeprefix("v"): commit_date(name) for name in names}


def commit_date(ref: str) -> str:
    return subprocess.run(
        ["git", "log", "-1", "--format=%cs", ref],
        cwd=ROOT, capture_output=True, text=True, check=True,
    ).stdout.strip()


def main() -> int:
    tags = tag_dates()
    if not tags:
        print("no v0.1.* tags in this clone; fetch the tags before running this gate.")
        return 1
    problems: list[str] = []

    for version, day in sorted(tags.items(), key=lambda kv: int(kv[0].split(".")[2])):
        page = PAGES / f"{version}.html"
        if not page.exists():
            continue
        m = PAGE_DATE.match(page.read_text())
        if not m:
            problems.append(f"{page.relative_to(ROOT)}: no `date` in the front matter")
        else:
            agree = m.group(1) == day
            known = ("page", version) in KNOWN
            if not agree and not known:
                problems.append(
                    f"{page.relative_to(ROOT)}: date {m.group(1)}, but tag v{version} is {day}"
                )
            elif agree and known:
                problems.append(
                    f"{page.relative_to(ROOT)}: now agrees with its tag; take (\"page\", \"{version}\") out of KNOWN"
                )

    for version, day in ENTRY.findall(ROADMAP.read_text()):
        if version not in tags:
            continue
        if not day:
            if version not in UNDATED:
                problems.append(
                    f"{ROADMAP.relative_to(ROOT)}: {version} is Shipped with no date; tag v{version} is {tags[version]}"
                )
            continue
        if version in UNDATED:
            problems.append(
                f"{ROADMAP.relative_to(ROOT)}: {version} now carries a date; take it out of UNDATED"
            )
        known = ("roadmap", version) in KNOWN
        if day != tags[version] and not known:
            problems.append(
                f"{ROADMAP.relative_to(ROOT)}: {version} Shipped {day}, but tag v{version} is {tags[version]}"
            )
        elif day == tags[version] and known:
            problems.append(
                f"{ROADMAP.relative_to(ROOT)}: {version} now agrees with its tag; take (\"roadmap\", \"{version}\") out of KNOWN"
            )

    if problems:
        print("release dates disagree with their tags:")
        for p in problems:
            print(f"  {p}")
        return 1
    print(
        f"release dates: {len(tags)} tags; every page and every dated Shipped entry "
        f"names its tag's day ({len(UNDATED)} early entries undated, {len(KNOWN)} known disagreements)."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
