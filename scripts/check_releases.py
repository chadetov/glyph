#!/usr/bin/env python3
"""Every released version has its notes, and no notes run ahead of a release.

The release notes are one file per version under site/releases/ (see
scripts/site_versions.py). Nothing used to read them, so a release could
publish with its own notes missing. This fails when:

  - a version from 0.1.0 up to the one in glyph-compiler/Cargo.toml has no
    site/releases/<version>.html, apart from the two that never had notes
    (0.1.1, never published, and 0.1.33, skipped);
  - a file exists for a version above Cargo's, which the site would announce
    as Latest before it is released;
  - a file does not parse, or the months go backwards as the versions go up;
  - a release held to the release-page format (see the docstring of
    scripts/site_versions.py) breaks it: `title` missing or not 45 to 60
    characters, `description` missing or not 120 to 155, no `headline`, the
    five <h2> sections (#what, #why, #decisions, #for-you, #upgrading)
    missing, renamed or out of order, text before the first one, a section
    with no text, or fewer than 250 words of prose outside <pre> blocks.

Which releases are held to the format is the cutover in site_versions.py:
every release from FORMAT_FROM on, every version in CONVERTED,
and every file that sets `title` or `description`. The rest are legacy and
listed as a count. The gate also fails on a file that is in the format but
below FORMAT_FROM and not in CONVERTED, so the set stays the record of what
has been converted. When no legacy file is left, it says to remove the
cutover.

Writing a release's notes: add site/releases/0.1.N.html in that format,
then run `python3 scripts/build_site.py`.

Run from anywhere: python3 scripts/check_releases.py
"""
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import build_site  # noqa: E402
import site_versions  # noqa: E402


def main() -> int:
    try:
        releases = site_versions.load()
        cargo = build_site.workspace_version()
    except (site_versions.VersionsError, build_site.SiteError) as e:
        print(f"release notes check FAILED: {e}")
        return 1
    have = {r.version for r in releases}
    major, minor, patch = site_versions.vkey(cargo)
    want = {f"{major}.{minor}.{p}" for p in range(patch + 1)} - site_versions.KNOWN_GAPS
    missing = sorted(want - have, key=site_versions.vkey)
    ahead = sorted((v for v in have if site_versions.vkey(v) > site_versions.vkey(cargo)),
                   key=site_versions.vkey)
    stale_gaps = sorted(have & site_versions.KNOWN_GAPS, key=site_versions.vkey)
    problems = []
    for v in missing:
        problems.append(f"{v} has no notes: add site/releases/{v}.html")
    for v in ahead:
        problems.append(f"site/releases/{v}.html is for a version above Cargo's {cargo}; "
                        "the site would show it as Latest before it is released")
    for v in stale_gaps:
        problems.append(f"{v} now has notes; remove it from KNOWN_GAPS in scripts/site_versions.py")
    held = [r for r in releases if r.in_format]
    legacy = [r for r in releases if not r.in_format]
    for r in sorted(held, key=lambda r: r.key):
        where = r.path.relative_to(build_site.ROOT).as_posix()
        for p in site_versions.format_problems(r):
            problems.append(f"{where}: {p}")
        if (r.key < site_versions.vkey(site_versions.FORMAT_FROM)
                and r.version not in site_versions.CONVERTED):
            problems.append(f"{where} is in the release-page format; add {r.version!r} to CONVERTED "
                            "in scripts/site_versions.py")
    if not legacy:
        problems.append("every release is in the release-page format: remove the cutover (FORMAT_FROM, "
                        "CONVERTED and Release.in_format in scripts/site_versions.py) and hold all of them to it")
    if problems:
        print("release notes check FAILED:")
        for p in problems:
            print(f"  - {p}")
        print("Then run: python3 scripts/build_site.py")
        return 1
    print(f"release notes OK: {len(have)} releases, 0.1.0 to {cargo}, "
          f"no gaps besides {', '.join(sorted(site_versions.KNOWN_GAPS, key=site_versions.vkey))}; "
          f"{len(held)} in the release-page format, {len(legacy)} legacy still to convert")
    return 0


if __name__ == "__main__":
    sys.exit(main())
