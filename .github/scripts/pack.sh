#!/usr/bin/env bash
# Pack a gzipped tar with every entry owned by root:root and no extended
# attributes or macOS metadata, whichever tar the runner has.
#
#   .github/scripts/pack.sh <archive.tar.gz> <directory> <entry>...
#
# bsdtar on macOS records the packing user (an archive packed on the owner's
# Mac listed `onurbuyukceran/wheel`) and can add AppleDouble `._` entries,
# which GNU tar extracts as stray files. .github/scripts/check-archive.py
# asserts the result.
set -euo pipefail
if [ "$#" -lt 3 ]; then
  echo "usage: $0 <archive.tar.gz> <directory> <entry>..." >&2
  exit 2
fi
out="$1"
dir="$2"
shift 2
if tar --version 2>/dev/null | grep -q 'GNU tar'; then
  tar --owner=root:0 --group=root:0 -czf "$out" -C "$dir" "$@"
else
  flags=(--no-xattrs --uid 0 --gid 0 --uname root --gname root)
  if [ "$(uname -s)" = "Darwin" ]; then
    flags+=(--no-mac-metadata)
  fi
  COPYFILE_DISABLE=1 tar "${flags[@]}" -czf "$out" -C "$dir" "$@"
fi
