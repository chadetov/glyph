#!/usr/bin/env bash
# Build win32-x64 (x86_64-pc-windows-msvc) with cargo-xwin. Runs inside the
# pinned rust:1.95.0-slim-bookworm image, with the checkout mounted at /glyph:
#
#   docker run --rm -v "$GITHUB_WORKSPACE:/glyph" -w /glyph \
#     -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
#     -e XWIN_VERSION -e XWIN_SDK_VERSION -e XWIN_CRT_VERSION \
#     rust:1.95.0-slim-bookworm@sha256:... bash .github/scripts/build-windows.sh
#
# The target triple and runtime are the same as a native MSVC build. Only the
# linker changes, from MSVC's link.exe to lld-link.
set -euo pipefail

give_back() {
  if [ -n "${HOST_UID:-}" ] && [ -d /glyph/glyph-compiler/target ]; then
    chown -R "${HOST_UID}:${HOST_GID:-$HOST_UID}" /glyph/glyph-compiler/target
  fi
}
trap give_back EXIT

# cargo-xwin downloads the Microsoft CRT and Windows SDK, which are under
# Microsoft's license. The owner accepted it for this project; the URL goes in
# every log so the terms in force are on record next to the build they cover.
echo "Microsoft CRT and Windows SDK license: https://go.microsoft.com/fwlink/?LinkId=2086102"

: "${XWIN_VERSION:?XWIN_VERSION must be set}"
export XWIN_VERSION XWIN_ARCH=x86_64
# An empty pin means "whatever the manifest offers today". cargo-xwin is only
# given the variables that carry a value, and the versions it resolved are
# printed below so they can be pinned.
for v in XWIN_SDK_VERSION XWIN_CRT_VERSION; do
  if [ -n "${!v:-}" ]; then
    export "${v?}"
    echo "$v=${!v} (pinned)"
  else
    unset "$v"
    echo "::warning::$v is not pinned; cargo-xwin takes the newest the manifest lists."
  fi
done

export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq --no-install-recommends clang lld llvm >/dev/null
echo "::group::apt package versions"
dpkg-query -W -f '${db:Status-Abbrev} ${Package} ${Version}\n' | awk '$1 == "ii" && $2 ~ /^(clang|lld|llvm)/ { print $2, $3 }'
echo "::endgroup::"

cargo install --locked cargo-xwin@0.25.0
cargo xwin --version

cd /glyph/glyph-compiler
# Keep the image's rustup as pinned; only the toolchain is fetched.
rustup set auto-self-update disable
rustup toolchain install
rustup target add x86_64-pc-windows-msvc
rustc --version --verbose

export RUSTFLAGS="--remap-path-prefix=${CARGO_HOME}/registry/src=/cargo/registry/src"
# Compile on the container's own disk. The checkout is a bind mount from the
# host, and with other release builds running beside this one a crate rustc
# has just written was sometimes not yet visible to the next rustc through
# it (E0463 "can't find crate", on the first attempt of 0.1.237 and
# 0.1.239). Only the finished binary is copied back into the checkout.
export CARGO_TARGET_DIR=/tmp/glyph-target
cargo xwin build --release --locked -p glyph-cli --target x86_64-pc-windows-msvc
out=/glyph/glyph-compiler/target/x86_64-pc-windows-msvc/release
mkdir -p "$out"
cp "$CARGO_TARGET_DIR/x86_64-pc-windows-msvc/release/glyph.exe" "$out/glyph.exe"

# The SDK and CRT versions xwin unpacked, read back from the payload names
# it records in its cache, e.g. `Microsoft.VC.14.44.17.14.CRT.Headers.base.vsix`
# and `Win11SDK_10.0.26100_headers.msi`. A pinned value must match.
done_file="${XWIN_CACHE_DIR:-$HOME/.cache/cargo-xwin}/xwin/DONE"
crt="$(sed -n 's/^Microsoft\.VC\.\(.*\)\.CRT\.Headers\.base\.vsix$/\1/p' "$done_file")"
sdk="$(sed -n 's/^Win1[01]SDK_\([0-9.]*\)_headers\.msi$/\1/p' "$done_file")"
echo "cargo-xwin resolved XWIN_SDK_VERSION=$sdk XWIN_CRT_VERSION=$crt"
if [ -z "$sdk" ] || [ -z "$crt" ]; then
  echo "::error::could not read the resolved SDK and CRT versions from $done_file."
  exit 1
fi
if [ -n "${XWIN_SDK_VERSION:-}" ] && [ "$sdk" != "$XWIN_SDK_VERSION" ]; then
  echo "::error::cargo-xwin unpacked SDK $sdk, but $XWIN_SDK_VERSION is pinned."
  exit 1
fi
if [ -n "${XWIN_CRT_VERSION:-}" ] && [ "$crt" != "$XWIN_CRT_VERSION" ]; then
  echo "::error::cargo-xwin unpacked CRT $crt, but $XWIN_CRT_VERSION is pinned."
  exit 1
fi

if [ -r /sys/fs/cgroup/memory.peak ]; then
  echo "container memory.peak: $(cat /sys/fs/cgroup/memory.peak) bytes"
fi
