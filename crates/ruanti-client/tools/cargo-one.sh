#!/bin/sh
# Runs cargo for this crate while holding a lock, so that only one build runs at a time: the
# machine has little memory. Usage: crates/ruanti-client/tools/cargo-one.sh test -p ruanti-client ...
# A copy of the tree (tools/side-tree.sh) names the lock of the tree it came from in
# RUANTI_BUILD_LOCK, so that both wait for each other.
ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
LOCK="${RUANTI_BUILD_LOCK:-$ROOT/target/.client-build.lock}"
mkdir -p "$ROOT/target"
while ! mkdir "$LOCK" 2>/dev/null; do
    # A lock older than 20 minutes was left behind by a build that was killed.
    if [ -n "$(find "$LOCK" -maxdepth 0 -mmin +20 2>/dev/null)" ]; then
        rmdir "$LOCK" 2>/dev/null
    fi
    sleep 2
done
trap 'rmdir "$LOCK" 2>/dev/null' EXIT INT TERM
cd "$ROOT" || exit 1
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target/client}" CARGO_BUILD_JOBS=2 cargo "$@"
