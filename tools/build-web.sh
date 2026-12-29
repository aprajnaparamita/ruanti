#!/bin/bash
# Build the browser client into dist/.
#
#   tools/build-web.sh              release build: small and fast, slow to make
#   tools/build-web.sh --dev        quick build for work in progress (large, unoptimised wasm)
#   tools/build-web.sh --check      only see whether the client compiles for the browser, with clippy
#   tools/build-web.sh --base-pack  make web/src-page/js/base.pack again from Luanti's own images
#   tools/build-web.sh --demo-data  copy dist/ to dist-dev/ and add the recorded demo world there
#
# Compiling runs on this machine. If there is a script tools/box.sh that runs a command on another
# one, that is used instead, unless RUANTI_BUILD_HERE is set.
# dist-dev/ is for a local server only: the recorded world has licences of its own, and
# tools/deploy.sh ships dist/ and nothing else.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
MODE=release
case "${1:-}" in
  "") ;;
  --dev) MODE=dev ;;
  --check) MODE=check ;;
  --base-pack) MODE=base-pack ;;
  --demo-data) MODE=demo-data ;;
  *) sed -n '2,13s/^# \{0,1\}//p' "$0" >&2; exit 2 ;;
esac
cd "$ROOT"

if [ "$MODE" = base-pack ]; then
  # The images every Luanti client brings along (crack, hearts, the unknown node ...).
  python3 - "${RUANTI_LUANTI:-.ref/luanti}/textures/base/pack" web/src-page/js/base.pack <<'PY'
import os, struct, sys
folder, out = sys.argv[1:]
names = sorted(n for n in os.listdir(folder) if n.endswith(('.png', '.jpg', '.tga')))
with open(out, 'wb') as f:
    f.write(b'ruantipk' + struct.pack('>I', len(names)))
    for name in names:
        data = open(os.path.join(folder, name), 'rb').read()
        raw = name.encode()
        f.write(struct.pack('>I', len(raw)) + raw + struct.pack('>I', len(data)) + data)
print(f'{out}: {len(names)} files, {os.path.getsize(out)} bytes')
PY
  exit
fi

if [ "$MODE" = demo-data ]; then
  BUNDLE=${RUANTI_DEMO_BUNDLE:-.run/demo-mcl/mcl.bundle}
  [ -f dist/index.html ] || { echo "dist/ is empty: build first" >&2; exit 1; }
  [ -f "$BUNDLE" ] || { echo "$BUNDLE is missing: see crates/ruanti-client/examples/demo_bundle.rs" >&2; exit 1; }
  rm -rf dist-dev && cp -R dist dist-dev && mkdir dist-dev/dev
  cp "$BUNDLE" dist-dev/dev/mcl.bundle
  echo "dist-dev/ is dist/ plus dev/mcl.bundle ($(wc -c < "$BUNDLE") bytes); open it with ?demo=mcl"
  exit
fi

if [ -z "${BOX_RUN:-}" ] && [ -z "${RUANTI_BUILD_HERE:-}" ] && [ -x tools/box.sh ]; then
  [ "$MODE" = check ] && exec tools/box.sh tools/build-web.sh "$@"
  # Files of an older build must not stay around: everything in dist/ gets deployed.
  rm -rf dist.old && { [ ! -d dist ] || mv dist dist.old; }
  if tools/box.sh tools/build-web.sh "$@"; then
    rm -rf dist.old
    exit 0
  fi
  rm -rf dist && { [ ! -d dist.old ] || mv dist.old dist; }
  exit 1
fi

TARGET=${CARGO_TARGET_DIR:-target}
# All browsers that have WebGL 2 and wasm bulk memory also have wasm SIMD.
export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="-C target-feature=+simd128"

if [ "$MODE" = check ]; then
  cargo clippy -p ruanti-client --lib --target wasm32-unknown-unknown -- -D warnings
  cargo clippy -p ruanti-worker --lib --features entry --target wasm32-unknown-unknown -- -D warnings
  exit
fi

if [ "$MODE" = dev ]; then
  PROFILE=wasm-dev
  # The profile lives here and not in Cargo.toml so that this script is all a quick build needs.
  CONFIG=(--config 'profile.wasm-dev.inherits="dev"' --config 'profile.wasm-dev.opt-level=1'
          --config 'profile.wasm-dev.debug=false' --config 'profile.wasm-dev.panic="abort"'
          --config 'profile.wasm-dev.package."*".opt-level=2')
else
  PROFILE=wasm-release
  # Names stay in until wasm-opt has run: wasm-bindgen reads the target features from them,
  # and RUANTI_WASM_NAMES=1 keeps them for a look at what takes the space.
  CONFIG=(--config 'profile.wasm-release.strip="debuginfo"')
  # RUANTI_LTO=thin needs far less memory than the "fat" of Cargo.toml and makes a larger file.
  [ -z "${RUANTI_LTO:-}" ] || CONFIG+=(--config "profile.wasm-release.lto=\"$RUANTI_LTO\"")
fi

# The page and the workers are two programs. They are built one after the other, because
# the workers' entry points must not end up in the page's module.
cargo build -p ruanti-client --lib --target wasm32-unknown-unknown --profile "$PROFILE" "${CONFIG[@]}"
cargo build -p ruanti-worker --lib --features entry --target wasm32-unknown-unknown \
  --profile "$PROFILE" "${CONFIG[@]}"
OUT=$TARGET/wasm32-unknown-unknown/$PROFILE

rm -rf dist && mkdir -p dist/js
wasm-bindgen --target web --no-typescript --out-dir dist/js --out-name ruanti "$OUT/ruanti_client.wasm"
wasm-bindgen --target web --no-typescript --out-dir dist/js --out-name ruanti_worker "$OUT/ruanti_worker.wasm"
if [ "$MODE" = release ]; then
  if [ -n "${RUANTI_WASM_NAMES:-}" ]; then
    python3 crates/ruanti-client/tools/wasm_sizes.py dist/js/ruanti_bg.wasm 45
  fi
  for name in ruanti ruanti_worker; do
    wasm-opt -Os --enable-bulk-memory --enable-bulk-memory-opt --enable-nontrapping-float-to-int \
      --enable-sign-ext --enable-mutable-globals --enable-simd --enable-multivalue \
      --enable-reference-types --enable-call-indirect-overlong --strip-debug --strip-producers \
      -o "dist/js/$name.opt.wasm" "dist/js/${name}_bg.wasm"
    mv "dist/js/$name.opt.wasm" "dist/js/${name}_bg.wasm"
  done
fi

cp web/index.html dist/index.html
cp -R web/src-page/. dist/
mkdir -p dist/js/fonts
cp assets/fonts/*.ttf assets/fonts/*LICENSE* dist/js/fonts/

# The loading bar needs the real sizes: what the server says is the size after compression.
PAGE=$(wc -c < dist/js/ruanti_bg.wasm | tr -d ' ')
WORKER=$(wc -c < dist/js/ruanti_worker_bg.wasm | tr -d ' ')
printf '// Written by tools/build-web.sh: bytes of the modules, for the loading bar.\nexport const sizes = { page: %s, worker: %s };\n' \
  "$PAGE" "$WORKER" > dist/js/sizes.js
echo "ruanti_bg.wasm: $PAGE bytes (raw $(wc -c < "$OUT/ruanti_client.wasm" | tr -d ' '))"
echo "ruanti_worker_bg.wasm: $WORKER bytes (raw $(wc -c < "$OUT/ruanti_worker.wasm" | tr -d ' '))"
