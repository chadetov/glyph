#!/usr/bin/env python3
"""Refuse a tar archive with an entry not owned by root:root, an extended
attribute, or macOS metadata.

    python3 .github/scripts/check-archive.py <archive.tar.gz>...

The archives are packed by .github/scripts/pack.sh. This reads them back
with Python's tarfile so the check means the same thing on bsdtar and GNU tar
runners, whose `tar -tv` listings differ.
"""
import sys
import tarfile


def problems(path):
    with tarfile.open(path, "r:gz") as archive:
        for member in archive.getmembers():
            name = member.name
            base = name.rstrip("/").rsplit("/", 1)[-1]
            owner = (member.uid, member.gid, member.uname, member.gname)
            if owner != (0, 0, "root", "root"):
                yield f"{name}: owned by {member.uname}:{member.gname} ({member.uid}:{member.gid})"
            if base.startswith("._") or "__MACOSX" in name:
                yield f"{name}: macOS metadata entry"
            attrs = [k for k in member.pax_headers if "xattr" in k.lower() or "acl" in k.lower()]
            if attrs:
                yield f"{name}: extended attributes {', '.join(sorted(attrs))}"
            print(f"{path}: {member.mode:o} {member.uname}:{member.gname} {name}")


def main(paths):
    if not paths:
        print(__doc__.strip(), file=sys.stderr)
        return 2
    failed = False
    for path in paths:
        for problem in problems(path):
            print(f"::error::{path}: {problem}")
            failed = True
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
