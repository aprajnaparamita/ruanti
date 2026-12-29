#!/bin/bash
# Runs on the server, sent there by tools/deploy.sh: starts another version of the gateway and
# page, and goes back to the last one that worked if it does not.
#
#   releases/<version>   what tools/deploy.sh has uploaded
#   current              the version that is shown
#   good                 the last version that has passed the checks below, as has every one
#                        with a file .worked
set -euo pipefail

ROOT=${RUANTI_ROOT:-/opt/ruanti}
CONFIG=${RUANTI_CONFIG:-/etc/ruanti/gateway.toml}
# Versions to keep that have worked, the new one included. Each takes about 35 MB.
KEEP=3

target() { basename "$(readlink "$1" || true)"; }

# point LINK VERSION: there is no moment without the link.
point() { rm -f ".$1" && ln -s "releases/$2" ".$1" && mv -T ".$1" "$1"; }

use() {
  point current "$1" &&
    sudo -n systemctl restart ruanti.service
}

# served VERSION FILE [KIND]: the gateway sends exactly this file.
served() {
  local file=releases/$1/page/$2
  [ -s "$file" ] || { echo "$1 has no $2"; return 1; }
  if [ "${3:-}" = wasm ] && [ "$(head -c 4 "$file" | tail -c 3)" != asm ]; then
    echo "$2 is not a WebAssembly file"
    return 1
  fi
  curl -fsS -m 20 "$URL/ruanti/$2" | cmp -s - "$file" || { echo "$2 is not served"; return 1; }
}

answers() {
  local _
  for _ in $(seq 20); do
    sleep 0.5
    if [ "$(curl -fsS -m 2 "$URL/ruanti/healthz" 2> /dev/null)" = ok ] &&
      systemctl is-active -q ruanti.service; then
      return 0
    fi
  done
  echo "the gateway does not answer"
  return 1
}

# Everything without which a browser shows nothing.
works() {
  local page script folder
  answers || return 1
  page=$(curl -fsSL -m 5 "$URL/" || true)
  script=$(sed -n 's/.*<script[^>]* src="\.\/\([^"]*\)".*/\1/p' <<< "$page" | head -n 1)
  [ -n "$script" ] || { echo "the page has no script"; return 1; }
  # A page of another version would name another folder.
  served "$1" "$script" || return 1
  folder=${script%/*}
  served "$1" "$folder/ruanti_bg.wasm" wasm && served "$1" "$folder/ruanti_worker_bg.wasm" wasm
}

# The same through Caddy, as a browser would see it.
seen_outside() {
  local origin script
  origin=$(sed -n 's/^origins *= *\["\(https:[^"]*\)".*/\1/p' "$CONFIG")
  [ -n "$origin" ] || return 0
  script=$(cd "releases/$1/page" && find . -name ruanti_bg.wasm | sed 's#^\./##')
  curl -fsS -m 20 --connect-to "::127.0.0.1:" "$origin/ruanti/$script" |
    cmp -s - "releases/$1/page/$script" && return 0
  echo "but $origin does not show it: look at Caddy with sudo systemctl status caddy"
  return 1
}

switch() {
  local new=$1 good version kept=1
  cd "$ROOT"
  exec 9> .lock
  flock -n 9 || { echo "another deployment is running"; return 1; }
  good=$(target good)
  # Before the first version has worked there is nothing better to go back to.
  [ -n "$good" ] || good=$(target current)
  URL=$(sed -n 's/^listen *= *"\(.*\)".*/\1/p' "$CONFIG")
  URL=http://${URL:-127.0.0.1:8080}

  if use "$new" && works "$new"; then
    touch "releases/$new/.worked"
    point good "$new"
    # Names begin with the date, so the newest come first.
    # shellcheck disable=SC2045 # we have made the names ourselves
    for version in $(ls -r releases); do
      if [ "$version" = "$new" ] || [ "$version" = "$good" ]; then continue; fi
      kept=$((kept + 1))
      if [ "$kept" -ge "$KEEP" ] || [ ! -e "releases/$version/.worked" ]; then
        rm -rf "releases/$version"
      fi
    done
    echo "ruanti $new runs${good:+, before it was $good}"
    seen_outside "$new"
    return
  fi

  echo "ruanti $new does not work"
  systemctl status --no-pager -n 0 ruanti.service || true
  if [ -n "$good" ] && [ "$good" != "$new" ]; then
    if use "$good" && works "$good"; then
      rm -rf "releases/$new"
      echo "went back to $good, which works"
    else
      echo "$good does not work either; both are still there"
    fi
  fi
  echo "to see why, on the server: sudo journalctl -u ruanti -n 50"
  return 1
}

# The whole script has been read when this is called, and the work goes on in the background even
# if the connection to the one who deploys breaks: a broken version must not stay.
main() {
  local log=$ROOT/switch.log status=0
  (
    trap '' HUP INT PIPE TERM
    switch "$1"
  ) > "$log" 2>&1 < /dev/null &
  wait $! || status=$?
  cat "$log"
  return $status
}

main "$1"; exit
