#!/bin/bash
# A server of our own for ruanti-bot, with testmod loaded and mod channels on.
#
#   server.sh start|stop|log <mineclonia514|mineclonia|devtest> <port> [extra config line]...
#
# Everything lives in .run/bot-<game>-<port>. tools/server.sh must have run the same game
# once, because it prepares the engine's share directory.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
[ $# -ge 3 ] || { grep '^#  ' "$0" >&2; exit 2; }
CMD="$1" GAME="$2" PORT="$3"
shift 3
DIR="$ROOT/.run/bot-$GAME-$PORT"
case "$GAME" in
  mineclonia514) BIN=("$ROOT/.ref/luanti-5.14.0/bin/luantiserver") ID=mineclonia ;;
  mineclonia|devtest) BIN=("$ROOT/.run/share/luanti" --server) ID="$GAME" ;;
  *) echo "unknown game $GAME" >&2; exit 2 ;;
esac
running() { [ -f "$DIR/pid" ] && ps -p "$(cat "$DIR/pid")" -o command= | grep -q "$DIR"; }
case "$CMD" in
  start)
    if running; then echo "already running"; exit 0; fi
    mkdir -p "$DIR/world/worldmods" "$DIR/cache"
    ln -sfn "$ROOT/crates/ruanti-bot/testmod" "$DIR/world/worldmods/ruanti_test"
    cat > "$DIR/minetest.conf" <<EOF
port = $PORT
bind_address = 127.0.0.1
enable_ipv6 = false
server_announce = false
creative_mode = false
enable_damage = true
enable_mod_channels = true
default_privs = interact, shout, fly, fast, noclip
fixed_map_seed = 20261228
time_speed = 0
only_peaceful_mobs = true
$(printf '%s\n' "$@")
EOF
    rm -f "$DIR/debug.txt"
    LUANTI_USER_PATH="$DIR" XDG_CACHE_HOME="$DIR/cache" "${BIN[@]}" \
      --config "$DIR/minetest.conf" --world "$DIR/world" --gameid "$ID" \
      --logfile "$DIR/debug.txt" >"$DIR/stdout.log" 2>&1 &
    echo $! > "$DIR/pid"
    for _ in $(seq 120); do
      grep -q "listening on" "$DIR/debug.txt" 2>/dev/null && { echo "started pid $(cat "$DIR/pid")"; exit 0; }
      kill -0 "$(cat "$DIR/pid")" 2>/dev/null || break
      sleep 1
    done
    tail -n 30 "$DIR/stdout.log" >&2
    exit 1 ;;
  stop)
    if running; then
      kill -TERM "$(cat "$DIR/pid")"
      # It still writes its world; the next one must not open it before that.
      for _ in $(seq 400); do running || break; sleep 0.1; done
    fi
    rm -f "$DIR/pid" ;;
  log) tail -n 200 "$DIR/debug.txt" ;;
  *) exit 2 ;;
esac
