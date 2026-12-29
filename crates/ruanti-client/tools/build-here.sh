#!/bin/bash
# Builds the browser client on this machine, with little memory. Usage: crates/ruanti-client/tools/build-here.sh --check | --dev | --release
# --release links with thin LTO, because the usual fat LTO needs more memory than people
# working on this machine can spare.
#
# It holds the lock of cargo-one.sh, so that no other build runs beside it, and it stops by
# itself when the machine runs short of memory: people work on it at the same time. A build
# that was stopped loses nothing but the crate it was in the middle of.
#
#   CARGO_BUILD_JOBS      compilers at once, 2 unless set
#   RUANTI_MEMORY_FLOOR   stop below this share of free memory in percent, 15 unless set
set -u
ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
LOCK="$ROOT/target/.client-build.lock"
FLOOR="${RUANTI_MEMORY_FLOOR:-15}"
case "${1:-}" in
  --check | --dev) MODE=$1 ;;
  --release) MODE= ; export RUANTI_LTO="${RUANTI_LTO:-thin}" ;;
  *)
    echo "usage: $0 --check | --dev | --release" >&2
    exit 2
    ;;
esac

mkdir -p "$ROOT/target"
while ! mkdir "$LOCK" 2>/dev/null; do
  # A lock older than 20 minutes was left behind by a build that was killed.
  if [ -n "$(find "$LOCK" -maxdepth 0 -mmin +20 2>/dev/null)" ]; then
    rmdir "$LOCK" 2>/dev/null
  fi
  sleep 2
done
cd "$ROOT" || exit 1

# With job control the build gets a process group of its own, so that stopping it also stops
# the compilers it started.
set -m
RUANTI_BUILD_HERE=1 CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target/web}" \
  CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" nice -n 15 tools/build-web.sh $MODE &
BUILD=$!
stop() {
  kill -TERM -- "-$BUILD" 2>/dev/null
  wait "$BUILD" 2>/dev/null
  rmdir "$LOCK" 2>/dev/null
}
trap 'stop; exit 130' INT TERM

while kill -0 "$BUILD" 2>/dev/null; do
  # The others take a lock for abandoned after 20 minutes, and this build can be longer.
  touch "$LOCK"
  free=$(memory_pressure -Q 2>/dev/null | sed -n 's/.*free percentage: \([0-9]*\)%.*/\1/p')
  if [ -n "$free" ] && [ "$free" -lt "$FLOOR" ]; then
    echo "build-here: $free % of the memory is free, less than $FLOOR %: build stopped" >&2
    stop
    exit 75
  fi
  sleep 10
done
wait "$BUILD"
code=$?
rmdir "$LOCK" 2>/dev/null
exit "$code"
