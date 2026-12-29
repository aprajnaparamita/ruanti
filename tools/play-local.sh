#!/bin/bash
# Play ruanti on this Mac: a local Mineclonia server, the gateway and the page.
#
#   tools/play-local.sh start [folder with the built page]   (default: dist)
#   tools/play-local.sh stop
#
# The page is copied when it starts, so later builds do not disturb a running game.
# The world is kept in .run/server-mineclonia/ between runs.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIR="$ROOT/.run/play-local"
PORT=18800
GAME_PORT=30101
PID="$DIR/gateway.pid"

stop_gateway() {
  if [ -f "$PID" ] && ps -p "$(cat "$PID")" -o command= 2>/dev/null | grep -q ruanti-gateway; then
    kill "$(cat "$PID")"
  fi
  rm -f "$PID"
}

case "${1:-}" in
  stop)
    stop_gateway
    "$ROOT/tools/server.sh" stop mineclonia
    exit ;;
  start) ;;
  *) echo "usage: $0 start [folder] | stop" >&2; exit 2 ;;
esac

PAGE="${2:-$ROOT/dist}"
[ -f "$PAGE/index.html" ] || { echo "no built page in $PAGE" >&2; exit 1; }
stop_gateway
mkdir -p "$DIR/page" "$DIR/state"
rsync -a --delete "$PAGE/" "$DIR/page/"
cat > "$DIR/gateway.toml" <<T
listen = "127.0.0.1:$PORT"
origins = ["http://127.0.0.1:$PORT", "http://localhost:$PORT"]
any_server = false

[[server]]
slug = "play"
title = "Local Mineclonia"
address = "127.0.0.1"
port = $GAME_PORT
connect = "127.0.0.1:$GAME_PORT"
T
(cd "$ROOT" && CARGO_TARGET_DIR=target/ruanti-gateway cargo build -q -p ruanti-gateway)
cp "$ROOT/target/ruanti-gateway/debug/ruanti-gateway" "$DIR/ruanti-gateway"
"$ROOT/tools/server.sh" status mineclonia "$GAME_PORT" 2>/dev/null | grep -qi "running (" \
  || "$ROOT/tools/server.sh" start mineclonia "$GAME_PORT"
nohup "$DIR/ruanti-gateway" --config "$DIR/gateway.toml" --serve-dir "$DIR/page" --state-dir "$DIR/state" \
  > "$DIR/gateway.log" 2>&1 < /dev/null &
echo $! > "$PID"
for _ in $(seq 20); do
  curl -fsS -m 2 -o /dev/null "http://127.0.0.1:$PORT/play" 2>/dev/null && { echo "http://127.0.0.1:$PORT/play"; exit; }
  sleep 0.5
done
echo "the gateway did not start:" >&2; tail -5 "$DIR/gateway.log" >&2; exit 1
