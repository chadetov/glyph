#!/usr/bin/env bash
# Build linux-arm64 and linux-x64 in one cargo call. Runs inside the pinned
# rust:1.95.0-slim-bookworm image, with the checkout mounted at /glyph:
#
#   docker run --rm -v "$GITHUB_WORKSPACE:/glyph" -w /glyph \
#     -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
#     rust:1.95.0-slim-bookworm@sha256:... bash .github/scripts/build-linux.sh
#
# The image is arm64 on the Mac and on ubuntu-24.04-arm, so arm64 builds
# natively and x64 is cross-compiled with Debian's own cross gcc and cross
# libc. Both link against bookworm's glibc 2.36 headers, which is what holds
# the floor at 2.34 (release.yml asserts it in verify).
set -euo pipefail

# The container runs as root, so give the build output back to the runner's
# user even when the build fails. On Docker Desktop this is a no-op; on a
# Linux runner it lets the later host steps and the workspace cleanup touch it.
give_back() {
  if [ -n "${HOST_UID:-}" ] && [ -d /glyph/glyph-compiler/target ]; then
    chown -R "${HOST_UID}:${HOST_GID:-$HOST_UID}" /glyph/glyph-compiler/target
  fi
}
trap give_back EXIT

export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq --no-install-recommends gcc-x86-64-linux-gnu libc6-dev-amd64-cross >/dev/null
# apt packages are not pinned. Their versions go into the log so a change in
# what the build linked against is visible after the fact.
echo "::group::apt package versions"
dpkg-query -W gcc gcc-x86-64-linux-gnu libc6-dev libc6-dev-amd64-cross binutils binutils-x86-64-linux-gnu
echo "::endgroup::"

cd /glyph/glyph-compiler
# rust-toolchain.toml pins the channel; install it, then the two targets.
# Keep the image's rustup as pinned; only the toolchain is fetched.
rustup set auto-self-update disable
rustup toolchain install
rustup target add aarch64-unknown-linux-gnu x86_64-unknown-linux-gnu
rustc --version --verbose

# The checkout is mounted at /glyph, so its paths are already the fixed
# prefix the darwin build remaps to. The registry lives under the image's
# CARGO_HOME, fresh in every container, and gets the same /cargo prefix.
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc
export RUSTFLAGS="--remap-path-prefix=${CARGO_HOME}/registry/src=/cargo/registry/src"
cargo build --release --locked -p glyph-cli \
  --target aarch64-unknown-linux-gnu --target x86_64-unknown-linux-gnu

# cgroup v2 records the container's peak memory. Two thin-LTO links with one
# codegen unit each are the heaviest thing the release does.
if [ -r /sys/fs/cgroup/memory.peak ]; then
  echo "container memory.peak: $(cat /sys/fs/cgroup/memory.peak) bytes"
fi
