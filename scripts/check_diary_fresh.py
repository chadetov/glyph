#!/usr/bin/env python3
"""The diary keeps up with the releases.

Each diary post under site/pages/diary/ names the releases it covers in its
front matter (`covers: 0.1.230, 0.1.231`). This fails when the newest release
any post covers is more than MAX_LAG releases behind the version in
glyph-compiler/Cargo.toml, so a run of releases cannot ship without a post
explaining one of their decisions.

Writing a post: add site/pages/diary/<slug>/index.html in the shape of the
existing posts, from the decision it follows (the options, the one turned
down, what it cost, what is still open), then run
`python3 scripts/build_site.py`. The backlog of topics is the "Diary backlog"
section of docs/roadmap/releases.md.

This runs with the release gates, not on every pull request: the lag only
grows when a release ships.

Run from anywhere: python3 scripts/check_diary_fresh.py
"""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
DIARY = ROOT / "site" / "pages" / "diary"
CARGO = ROOT / "glyph-compiler" / "Cargo.toml"
MAX_LAG = 5
VERSION = re.compile(r"\d+\.\d+\.\d+")


def vkey(v: str) -> tuple[int, ...]:
    return tuple(int(x) for x in v.split("."))


def cargo_version() -> str:
    m = re.search(r'(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"', CARGO.read_text())
    if not m:
        raise SystemExit(f"diary check FAILED: no version in {CARGO.relative_to(ROOT)}")
    return m.group(1)


def covered() -> list[tuple[str, str]]:
    """(version, post) for every release a post covers."""
    out = []
    for page in sorted(DIARY.glob("*/index.html")):
        text = page.read_text()
        if not text.startswith("---\n"):
            continue
        header = text[4:].split("\n---\n", 1)[0]
        m = re.search(r"(?m)^covers:\s*(.+)$", header)
        if not m:
            continue
        for v in (c.strip() for c in m.group(1).split(",")):
            if VERSION.fullmatch(v):
                out.append((v, page.parent.name))
    return out


def main() -> int:
    current = cargo_version()
    seen = covered()
    if not seen:
        print("diary check FAILED: no post under site/pages/diary/ names the releases it covers")
        return 1
    newest, post = max(seen, key=lambda vp: vkey(vp[0]))
    cur, new = vkey(current), vkey(newest)
    lag = cur[2] - new[2] if cur[:2] == new[:2] else MAX_LAG + 1
    if lag > MAX_LAG:
        print(f"diary check FAILED: the newest release a diary post covers is {newest} ({post}), "
              f"{lag} releases behind {current}; the limit is {MAX_LAG}.")
        print("Write a post for a decision in a recent release: see the docstring of this script "
              "and the \"Diary backlog\" section of docs/roadmap/releases.md.")
        return 1
    print(f"diary OK: the newest post covers {newest} ({post}), {lag} release(s) behind {current}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
