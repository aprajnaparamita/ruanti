#!/bin/bash
# Put ruanti on a server that deploy/setup.sh has prepared.
#
#   tools/deploy.sh [--site FOLDER] [USER@HOST]   build the gateway, upload it with dist/, switch
#                                                 over, check, and go back if it does not work
#   tools/deploy.sh --build-only                  only build; prints where the result is
#   tools/deploy.sh --built USER@HOST             upload what --build-only made, without building
#
# --site also uploads the static site that is shown at / . With --site-only nothing else is done.
# Files and folders whose names begin with a dot are never uploaded.
# The host can be in RUANTI_HOST instead. Build the page first, with tools/build-web.sh.
# Needs Rust, clang, Node and ssh here. Players are disconnected for a moment.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
TARGET=x86_64-unknown-linux-musl
HOST=${RUANTI_HOST:-}
SITE=
BUILD_ONLY=
BUILT=
SITE_ONLY=

while [ $# -gt 0 ]; do
  case $1 in
    --site) SITE=${2:?--site needs a folder}; shift ;;
    --site-only) SITE_ONLY=1 ;;
    --build-only) BUILD_ONLY=1 ;;
    --built) BUILT=1 ;;
    -*) sed -n '2,13s/^# \{0,1\}//p' "$0" >&2; exit 2 ;;
    *) HOST=$1 ;;
  esac
  shift
done
if [ -z "$HOST" ] && [ -z "$BUILD_ONLY" ]; then
  echo "to which host? Give USER@HOST or set RUANTI_HOST" >&2
  exit 2
fi
if [ -n "$SITE" ] && [ ! -f "$SITE/index.html" ]; then
  echo "$SITE has no index.html" >&2
  exit 1
fi
if [ -n "$SITE_ONLY" ] && [ -z "$SITE" ]; then echo "--site-only needs --site" >&2; exit 2; fi

# With names in it and without wasm-opt, the program is several times as large.
LARGEST=30000000

STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT

build() {
  if [ ! -f "$ROOT/dist/index.html" ]; then
    echo "dist/index.html is missing: run tools/build-web.sh first" >&2
    exit 1
  fi
  local wasm
  for wasm in ruanti_bg ruanti_worker_bg; do
    if [ ! -s "$ROOT/dist/js/$wasm.wasm" ]; then
      echo "dist/js/$wasm.wasm is missing: run tools/build-web.sh again" >&2
      exit 1
    fi
  done
  if [ "$(wc -c < "$ROOT/dist/js/ruanti_bg.wasm")" -gt "$LARGEST" ] || [ -e "$ROOT/dist/dev" ]; then
    echo "dist/ is a development build: run tools/build-web.sh without options first" >&2
    exit 1
  fi
  if find "$ROOT/dist" -name '.*' ! -name .DS_Store | grep .; then
    echo "these do not belong into dist/" >&2
    exit 1
  fi
  echo "== page"
  cp -R "$ROOT/dist" "$STAGE/page"
  find "$STAGE/page" -name .DS_Store -delete
  # Under a path that changes with the content, the browser may keep files for good. The folders
  # move together, so links between them stay right.
  local hash folder
  hash=$(cd "$STAGE/page" && find . -type f ! -name index.html | LC_ALL=C sort |
    tr '\n' '\0' | xargs -0 shasum -a 256 | shasum -a 256 | cut -c1-12)
  mkdir -p "$STAGE/page/assets/$hash"
  for folder in js css; do
    [ -d "$STAGE/page/$folder" ] || continue
    mv "$STAGE/page/$folder" "$STAGE/page/assets/$hash/"
    sed -i.bak "s#\"\./$folder/#\"./assets/$hash/$folder/#g" "$STAGE/page/index.html"
  done
  rm -f "$STAGE/page/index.html.bak"
  if perl -0ne 'exit !/<script(?![^>]*\ssrc=)[^>]*>\s*\S/' "$STAGE/page/index.html"; then
    echo "index.html has an inline script, which the gateway's content security policy blocks" >&2
    exit 1
  fi
  node --input-type=module - "$STAGE/page" <<'JS'
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { brotliCompressSync, constants, gzipSync } from "node:zlib";
const root = process.argv[2];
for (const name of readdirSync(root, { recursive: true })) {
  // The gateway changes index.html, so that one is sent as it is.
  if (!/\.(wasm|js|css|json|svg|txt|ttf)$/.test(name)) continue;
  const data = readFileSync(`${root}/${name}`);
  const br = brotliCompressSync(data, {
    params: {
      [constants.BROTLI_PARAM_QUALITY]: 11,
      [constants.BROTLI_PARAM_LGWIN]: 24,
      [constants.BROTLI_PARAM_SIZE_HINT]: data.length,
    },
  });
  writeFileSync(`${root}/${name}.br`, br);
  writeFileSync(`${root}/${name}.gz`, gzipSync(data, { level: 9 }));
  if (data.length > 100_000) console.log(`${name}: ${data.length} bytes, ${br.length} compressed`);
}
JS

  echo "== gateway"
  rustup target list --installed | grep -qx "$TARGET" || rustup target add "$TARGET"
  # Rust and clang are enough: Rust brings the linker and the C library, and the little C code
  # there is only needs clang's own headers, which look for musl's if __musl__ is defined.
  local host out
  host=$(rustc -vV | sed -n 's/^host: //p')
  out=${CARGO_TARGET_DIR:-$ROOT/target/gateway}
  if [ -x "$(rustc --print sysroot)/lib/rustlib/$host/bin/llvm-ar" ]; then
    export AR_x86_64_unknown_linux_musl="$(rustc --print sysroot)/lib/rustlib/$host/bin/llvm-ar"
  fi
  (
    cd "$ROOT"
    unset CPPFLAGS LDFLAGS
    export CC_x86_64_unknown_linux_musl=clang
    export CFLAGS_x86_64_unknown_linux_musl="--target=x86_64-linux-musl -ffreestanding -nostdlibinc -U__musl__ -DRING_CORE_NOSTDLIBINC=1"
    export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
    export CARGO_PROFILE_RELEASE_STRIP=true CARGO_PROFILE_RELEASE_LTO=thin
    CARGO_TARGET_DIR=$out CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-2} \
      cargo build -q -p ruanti-gateway --release --target "$TARGET"
  )
  cp "$out/$TARGET/release/ruanti-gateway" "$STAGE/ruanti-gateway"
  echo "ruanti-gateway: $(wc -c < "$STAGE/ruanti-gateway") bytes"
}

# upload FOLDER KIND: copies FOLDER to /opt/ruanti/KIND/<version>, and prints the version.
upload() {
  local version
  version=$(date -u +%Y%m%d-%H%M%S)
  # The remote folder gets its name only when it is complete. Names with a dot hold settings, keys
  # and history, and links could lead to them.
  (
    cd "$1"
    find . -type f ! -path '*/.*' ! -path '*/node_modules/*' -print0 |
      COPYFILE_DISABLE=1 tar --null -T - -czf -
  ) | ssh "$HOST" "set -e
    cd \"\${RUANTI_ROOT:-/opt/ruanti}/$2\"
    rm -rf .incoming && mkdir .incoming
    tar -xzf - -C .incoming --no-same-owner
    chmod -R u+rwX,go+rX,go-w .incoming
    mv .incoming $version"
  echo "$version"
}

if [ -n "$BUILT" ]; then
  if [ ! -x "$ROOT/target/release-files/ruanti-gateway" ]; then
    echo "nothing is built yet: run tools/deploy.sh --build-only first" >&2
    exit 1
  fi
  cp -R "$ROOT/target/release-files/." "$STAGE/"
elif [ -z "$SITE_ONLY" ]; then
  build
  if [ -n "$BUILD_ONLY" ]; then
    rm -rf "$ROOT/target/release-files"
    mkdir -p "$ROOT/target"
    cp -R "$STAGE" "$ROOT/target/release-files"
    echo "in $ROOT/target/release-files"
    exit
  fi
fi

if [ -n "$SITE" ]; then
  echo "== site"
  VERSION=$(upload "$SITE" sites)
  ssh "$HOST" bash -s -- "$VERSION" < "$ROOT/deploy/switch-site.sh"
fi
if [ -z "$SITE_ONLY" ]; then
  echo "== upload"
  VERSION=$(upload "$STAGE" releases)
  ssh "$HOST" bash -s -- "$VERSION" < "$ROOT/deploy/switch.sh"
fi
