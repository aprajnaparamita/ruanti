#!/bin/sh
# Build the check page and run it in headless (muted) Chromium.
# Needs wasm-bindgen, Playwright (tools/), and the Mineclonia sounds.
# Start it as `sh run.sh`.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
game=${MINECLONIA:-$HOME/dev/mineclonia}
target=${CARGO_TARGET_DIR:-$root/target/ruanti-audio}
out=$target/web-test

CARGO_TARGET_DIR=$target cargo build --manifest-path "$root/Cargo.toml" -p ruanti-audio \
    --example web_check --target wasm32-unknown-unknown --release
mkdir -p "$out"
wasm-bindgen --target web --no-typescript --out-dir "$out" \
    "$target/wasm32-unknown-unknown/release/examples/web_check.wasm"
cp "$here/index.html" "$out/"

pick() { cp "$(find "$game" -name "$1" | head -n 1)" "$out/$2"; }
pick default_dig_cracky.1.ogg mono.ogg
# Files of other kinds, chosen by what they contain.
find "$game" -name '*.ogg' | sort | {
    s=; a=; b=; c=
    while read -r f; do
        kind=$(ffprobe -v error -show_entries stream=channels,sample_rate -of csv=p=0 "$f")
        case $kind in
            44100,2) [ -n "$s" ] || { s=1; cp "$f" "$out/stereo.ogg"; } ;;
            11025,1) [ -n "$a" ] || { a=1; cp "$f" "$out/odd0.ogg"; } ;;
            16000,1) [ -n "$b" ] || { b=1; cp "$f" "$out/odd1.ogg"; } ;;
            96000,1) [ -n "$c" ] || { c=1; cp "$f" "$out/odd2.ogg"; } ;;
        esac
    done
}

port=${PORT:-$(python3 -I -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')}
python3 -I -m http.server "$port" --bind 127.0.0.1 --directory "$out" >/dev/null 2>&1 &
server=$!
trap 'kill $server' EXIT
sleep 1
url=http://127.0.0.1:$port/index.html
node "$root/tools/shot.mjs" "$url" "$out/shot.png" --wait 1000 --eval 'window.result' | tee "$out/result.txt"
node "$here/gesture.mjs" "$url"
grep -q 'ALL PASSED' "$out/result.txt"
