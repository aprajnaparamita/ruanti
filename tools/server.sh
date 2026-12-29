#!/bin/bash
# Local Luanti dedicated server for testing the ruanti client.
#
#   tools/server.sh start|stop|status|log <devtest|mineclonia|mineclonia514> [port]
#
# mineclonia514 runs a real Luanti 5.14.0 server (protocol 50), the version of the
# main target server. Its source and binary are in .ref/luanti-5.14.0.
#
# Each game gets its own user path, config, world and log under
# .run/server-<game>/. The server never touches ~/.minetest, the user's
# ~/dev/luanti/bin/games or minetest.conf: the user path, cache and game
# search path are all redirected through environment variables.

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
RUN="$ROOT/.run"
# The engine binary is copied, never run from the user's tree. It takes its
# share directory (builtin, games, ...) to be the folder it lives in, so the
# copy sits in a private share directory whose games/ holds only our links.
LUANTI_SRC="${LUANTI_SRC:-$HOME/dev/luanti/bin/luanti}"
SHARE_DIR="$RUN/share"
LUANTI_BIN="$SHARE_DIR/luanti"
# Engine data comes from the clean reference tree, not the user's local edits.
ENGINE_SRC="$ROOT/.ref/luanti"
DEVTEST_SRC="$ENGINE_SRC/games/devtest"
MINECLONIA_SRC="$HOME/dev/mineclonia"
WAIT_SECONDS=90
MAP_SEED=20261228

usage() {
  echo "usage: $0 start|stop|status|log <devtest|mineclonia|mineclonia514> [port]" >&2
  exit 2
}

[ $# -ge 2 ] || usage
CMD="$1"
GAME="$2"
case "$GAME" in
  devtest) DEFAULT_PORT=30100 ;;
  mineclonia) DEFAULT_PORT=30101 ;;
  mineclonia514) DEFAULT_PORT=30102 ;;
  *) usage ;;
esac
PORT="${3:-$DEFAULT_PORT}"
case "$PORT" in
  ''|*[!0-9]*) echo "port must be a number: $PORT" >&2; exit 2 ;;
esac

SERVER_DIR="$RUN/server-$GAME"
GAMES_DIR="$SHARE_DIR/games"
PID_FILE="$SERVER_DIR/server.pid"
LOG_FILE="$SERVER_DIR/debug.txt"
STDOUT_FILE="$SERVER_DIR/stdout.log"
CONF_FILE="$SERVER_DIR/minetest.conf"
WORLD_DIR="$SERVER_DIR/world"
GAMEID="$GAME"
SERVER_CMD=("$LUANTI_BIN" --server)
if [ "$GAME" = mineclonia514 ]; then
  GAMEID=mineclonia
  OLD_ENGINE="$ROOT/.ref/luanti-5.14.0"
  SERVER_CMD=("$OLD_ENGINE/bin/luantiserver")
fi

# Pid of our server if it is alive and still is a luanti process; empty otherwise.
running_pid() {
  [ -f "$PID_FILE" ] || return 0
  local pid
  pid="$(cat "$PID_FILE")"
  if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null \
     && ps -p "$pid" -o command= | grep -q "luanti"; then
    echo "$pid"
  fi
}

# Builds the private share directory: a copy of the engine binary, links to
# engine data, and a games folder with links to the games. Only links and the
# binary copy are created; the source trees are never written.
ensure_share() {
  if [ ! -f "$LUANTI_SRC" ]; then
    echo "luanti binary not found: $LUANTI_SRC" >&2
    exit 1
  fi
  mkdir -p "$SHARE_DIR" "$GAMES_DIR"
  if ! cmp -s "$LUANTI_SRC" "$LUANTI_BIN"; then
    cp "$LUANTI_SRC" "$LUANTI_BIN"
  fi
  local d
  for d in builtin fonts textures; do
    if [ ! -L "$SHARE_DIR/$d" ] || [ "$(readlink "$SHARE_DIR/$d")" != "$ENGINE_SRC/$d" ]; then
      rm -f "$SHARE_DIR/$d"
      ln -s "$ENGINE_SRC/$d" "$SHARE_DIR/$d"
    fi
  done
  link_game devtest "$DEVTEST_SRC"
  link_game mineclonia "$MINECLONIA_SRC"
}

# Links one game into the private games folder.
link_game() {
  local name="$1" src="$2"
  if [ ! -f "$src/game.conf" ]; then
    echo "missing $src/game.conf" >&2
    exit 1
  fi
  local link="$GAMES_DIR/$name"
  if [ ! -L "$link" ] || [ "$(readlink "$link")" != "$src" ]; then
    rm -f "$link"
    ln -s "$src" "$link"
  fi
}

write_config() {
  cat > "$CONF_FILE" <<EOF
# Written by tools/server.sh. Edit the script, not this file.
name = ruanti-$GAME
bind_address = 127.0.0.1
port = $PORT
enable_ipv6 = false
server_announce = false
creative_mode = true
enable_damage = true
default_privs = interact, shout, fly, fast, noclip, teleport, settime, give
fixed_map_seed = $MAP_SEED
time_speed = 0
EOF
}

wait_listening() {
  local pid="$1" waited=0
  while [ "$waited" -lt "$WAIT_SECONDS" ]; do
    if grep -q "listening on" "$LOG_FILE" "$STDOUT_FILE" 2>/dev/null; then
      return 0
    fi
    if ! kill -0 "$pid" 2>/dev/null; then
      echo "server exited before listening; tail of log:" >&2
      tail -n 40 "$STDOUT_FILE" >&2 || true
      return 1
    fi
    sleep 1
    waited=$((waited + 1))
  done
  echo "server not listening after ${WAIT_SECONDS}s; tail of log:" >&2
  tail -n 40 "$STDOUT_FILE" >&2 || true
  return 1
}

cmd_start() {
  local pid
  pid="$(running_pid)"
  if [ -n "$pid" ]; then
    echo "$GAME already running pid $pid port $PORT"
    return 0
  fi
  if [ "$GAME" = mineclonia514 ]; then
    [ -x "${SERVER_CMD[0]}" ] || { echo "not built: ${SERVER_CMD[0]}" >&2; exit 1; }
    ln -sfn "$MINECLONIA_SRC" "$OLD_ENGINE/games/mineclonia"
  else
    ensure_share
  fi
  mkdir -p "$SERVER_DIR" "$WORLD_DIR" "$SERVER_DIR/xdg-cache"
  write_config
  rm -f "$LOG_FILE"
  env \
    LUANTI_USER_PATH="$SERVER_DIR" \
    XDG_CACHE_HOME="$SERVER_DIR/xdg-cache" \
    "${SERVER_CMD[@]}" \
      --config "$CONF_FILE" \
      --world "$WORLD_DIR" \
      --gameid "$GAMEID" \
      --logfile "$LOG_FILE" \
      >"$STDOUT_FILE" 2>&1 &
  pid=$!
  echo "$pid" > "$PID_FILE"
  if wait_listening "$pid"; then
    echo "$GAME started pid $pid port $PORT (udp, 127.0.0.1)"
    grep -h "listening on" "$LOG_FILE" "$STDOUT_FILE" | head -n 1
  else
    kill "$pid" 2>/dev/null || true
    rm -f "$PID_FILE"
    exit 1
  fi
}

cmd_stop() {
  local pid
  pid="$(running_pid)"
  if [ -z "$pid" ]; then
    echo "$GAME not running"
    rm -f "$PID_FILE"
    return 0
  fi
  kill -TERM "$pid"
  local waited=0
  while kill -0 "$pid" 2>/dev/null && [ "$waited" -lt 30 ]; do
    sleep 1
    waited=$((waited + 1))
  done
  if kill -0 "$pid" 2>/dev/null; then
    echo "pid $pid ignored TERM for 30s, sending KILL" >&2
    kill -KILL "$pid" 2>/dev/null || true
  fi
  rm -f "$PID_FILE"
  echo "$GAME stopped pid $pid"
}

cmd_status() {
  local pid
  pid="$(running_pid)"
  if [ -n "$pid" ]; then
    echo "$GAME running pid $pid port $PORT"
  else
    echo "$GAME stopped"
    return 1
  fi
}

cmd_log() {
  local f="$LOG_FILE"
  [ -f "$f" ] || f="$STDOUT_FILE"
  if [ ! -f "$f" ]; then
    echo "no log for $GAME yet" >&2
    exit 1
  fi
  tail -n 200 "$f"
}

case "$CMD" in
  start) cmd_start ;;
  stop) cmd_stop ;;
  status) cmd_status ;;
  log) cmd_log ;;
  *) usage ;;
esac
