#!/usr/bin/env bash
# Install the published @glyphlang/glyph@$VERSION the way a user does, then
# run it. release.yml's smoke job runs this on the Mac host, in the pinned
# node bookworm image, and on windows-latest, each with its own empty HOME and
# npm cache.
#
# EXPECT_ARCH, when set, is the `process.arch` node must report, so the x64
# smoke cannot pass by quietly running arm64 node.
set -euo pipefail
: "${VERSION:?VERSION must be set}"
if [ -n "${EXPECT_ARCH:-}" ]; then
  arch="$(node -p process.arch)"
  if [ "$arch" != "$EXPECT_ARCH" ]; then
    echo "::error::node reports process.arch '$arch', this smoke is for '$EXPECT_ARCH'."
    exit 1
  fi
  echo "node $(node --version) on $(node -p process.platform)/$arch"
fi
work="$(mktemp -d)"
cd "$work"
npm init -y >/dev/null
# The registry can take a moment to serve a just-published version.
# npm SILENTLY SKIPS an optionalDependencies entry it cannot fetch and
# still exits 0. Seconds after a publish the platform package may not
# be visible yet, so `npm install` "succeeds" having installed only the
# launcher, and a retry loop that keys on the exit code never fires.
# That is exactly what happened on the 0.1.82 smoke: Windows logged
# "added 1 package" and macOS logged "added 2", and the only thing that
# noticed was the launcher failing to resolve its binary.
#
# So the retry keys on the platform package actually being present.
# `--prefer-online` is load-bearing, not a nicety. npm caches the
# packument including a negative result, so once a runner has been told
# 0.1.83 does not exist it keeps believing that from cache and every
# retry returns the same ETARGET. That is how the 0.1.83 smoke burned
# all ten attempts in 150 seconds while the version was live: two
# runners never re-asked. Registry CDNs also serve regionally, so
# ubuntu saw the publish while macOS and Windows did not.
#
# The loop is bounded by wall clock, not by an attempt count. It
# used to make ten attempts with a growing back-off (15 s, 30 s, ...
# 150 s), which kept the same 825 s budget but spent most of it
# asleep: a version that propagated a few seconds after attempt
# seven was not seen for another two minutes. Polling every 10 s
# finds it within one interval. An attempt count could not express
# that budget at a 10 s interval, because 80-odd `npm install`s would
# outrun the job's timeout; the deadline can, since it counts the
# installs as well as the sleeps. 825 s is the sum of the old
# back-off, so the total patience is unchanged.
interval=10
budget=825
deadline=$((SECONDS + budget))
installed=""
pkg=""
attempt=0
while :; do
  attempt=$((attempt + 1))
  echo "attempt $attempt at $(date -u +%H:%M:%SZ), ${SECONDS}s into the step"
  # Deliberately not pinned by hash, and it cannot be. This step
  # exists to fetch the artifact that was just published and prove it
  # installs and runs; resolving it from a hash recorded beforehand
  # would test a tree the registry never served. The version is
  # exact, the registry is the thing under test, and every later
  # check in this job is an assertion about what came back.
  npm install "@glyphlang/glyph@$VERSION" --no-audit --no-fund --prefer-online || true
  if [ -f node_modules/@glyphlang/glyph/bin/resolve.js ]; then
    pkg="$(node -p "require('./node_modules/@glyphlang/glyph/bin/resolve.js').packageForPlatform(process.platform, process.arch)")"
    if [ -d "node_modules/$pkg" ]; then
      installed=yes
      break
    fi
    echo "launcher installed but $pkg is missing (attempt $attempt); the registry may not be serving it yet"
  else
    echo "install incomplete (attempt $attempt)"
  fi
  # Stop without sleeping when the next attempt could not start
  # inside the budget. Sleeping after the final failure only delays
  # the error.
  if [ $((SECONDS + interval)) -ge "$deadline" ]; then
    break
  fi
  sleep "$interval"
done
if [ -z "$installed" ]; then
  echo "::error::@glyphlang/glyph@$VERSION did not install completely within ${budget}s ($attempt attempts)."
  echo "The launcher resolves its binary from an optional dependency, and npm"
  echo "skips one it cannot fetch without failing the install."
  exit 1
fi
# The mode on the installed platform package, before anything runs
# the launcher. Nothing else in the pipeline sees this hop: the
# launcher chmods its binary at spawn, so by the time `glyph` runs the
# evidence is gone, and `npm/glyph/package.json` has no scripts block
# so installing never triggers it. This is the published npm artifact
# as it lands on disk.
bin="node_modules/$pkg/bin/glyph"
if [ "$(node -p process.platform)" != "win32" ]; then
  if [ ! -x "$bin" ]; then
    echo "::error::$bin is not executable as published ($(ls -l "$bin"))."
    exit 1
  fi
  # `ls -l` only prints the mode for the log; the test is `-x` above.
  # shellcheck disable=SC2012
  echo "published $pkg is executable: $(ls -l "$bin" | awk '{print $1}')"
fi

got="$(./node_modules/.bin/glyph --version)"
echo "reported: $got"
got_version="${got##* }"
if [ "$got_version" != "$VERSION" ]; then
  echo "::error::published glyph reports version '$got_version', expected '$VERSION'."
  exit 1
fi
echo "published package runs and reports $VERSION."
