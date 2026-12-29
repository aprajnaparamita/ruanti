#!/bin/bash
# Prepares a Debian server for ruanti. Run once as root, by hand; running it again does no harm.
#
#   sudo ./setup.sh DOMAIN USER
#
# DOMAIN is where the page will be, USER is who will run tools/deploy.sh. It
#   - installs Caddy (web server, gets the TLS certificate) and curl from Debian, if missing
#   - creates /opt/ruanti, owned by USER, and /etc/ruanti/gateway.toml
#   - installs the service, and allows USER to restart it, and nothing else, without a password
#   - limits what Caddy may take from this machine, and adds the page to /etc/caddy
#   - opens the TCP ports 80 and 443 in ufw, if ufw is active, and changes no other rule
# It starts, stops and changes no service except ruanti and Caddy.
set -euo pipefail

DOMAIN=${1:-} DEPLOYER=${2:-}
if ! [[ $DOMAIN =~ ^[a-z0-9.-]+\.[a-z0-9-]+$ ]] || ! id -u "$DEPLOYER" > /dev/null 2>&1; then
  echo "usage: sudo $0 DOMAIN USER" >&2
  exit 2
fi
if [ "$(id -u)" != 0 ]; then echo "run this as root" >&2; exit 2; fi
cd "$(dirname "$0")"

OTHERS=$(ss -Hltnp '( sport = :80 or sport = :443 )' | grep -v '(("caddy"' || true)
if [ -n "$OTHERS" ]; then
  echo "another program already serves web pages here, so nothing has been changed:" >&2
  echo "$OTHERS" >&2
  exit 1
fi

echo "== programs"
MISSING=()
for program in caddy curl ca-certificates; do
  [ "$(dpkg-query -W -f '${db:Status-Status}' "$program" 2> /dev/null)" = installed ] ||
    MISSING+=("$program")
done
if [ ${#MISSING[@]} -gt 0 ]; then
  # needrestart, where it is installed, would restart other services after this, and with them
  # perhaps the game server.
  NEEDRESTART_SUSPEND=1 DEBIAN_FRONTEND=noninteractive \
    apt-get install -y --no-install-recommends --no-upgrade --no-remove "${MISSING[@]}"
fi

echo "== folders and settings"
install -d -o "$DEPLOYER" -g "$(id -gn "$DEPLOYER")" -m 755 /opt/ruanti /opt/ruanti/releases /opt/ruanti/sites
install -d -m 755 /etc/ruanti
if [ ! -e /etc/ruanti/gateway.toml ]; then
  sed "s#https://example\.org#https://$DOMAIN#" gateway.example.toml > /etc/ruanti/gateway.toml
  chown "$DEPLOYER" /etc/ruanti/gateway.toml
  chmod 644 /etc/ruanti/gateway.toml
  echo "now put the game servers into /etc/ruanti/gateway.toml"
fi

echo "== service"
install -m 644 ruanti.service /etc/systemd/system/ruanti.service
RULE="$DEPLOYER ALL=(root) NOPASSWD: /usr/bin/systemctl restart ruanti.service"
echo "$RULE" > /etc/sudoers.d/ruanti.new
chmod 440 /etc/sudoers.d/ruanti.new
visudo -cf /etc/sudoers.d/ruanti.new
mv /etc/sudoers.d/ruanti.new /etc/sudoers.d/ruanti
systemctl daemon-reload
systemctl enable ruanti.service

echo "== web server"
MAIN=/etc/caddy/Caddyfile
FILES=("$MAIN" /etc/caddy/ruanti-options /etc/caddy/conf.d/ruanti.caddy)
BEFORE=$(mktemp -d)
restore() {
  local file
  for file in "${FILES[@]}"; do
    if [ -e "$BEFORE/${file##*/}" ]; then
      cp -p "$BEFORE/${file##*/}" "$file"
    else
      rm -f "$file"
    fi
  done
  rm -rf "$BEFORE"
  echo "/etc/caddy is as it was before, and Caddy has not been touched" >&2
}
for file in "${FILES[@]}"; do
  if [ -e "$file" ]; then cp -p "$file" "$BEFORE/"; fi
done
# Also if something in between fails.
trap restore EXIT

[ -e $MAIN.before-ruanti ] || cp -p $MAIN $MAIN.before-ruanti
install -d -m 755 /etc/caddy/conf.d
sed "s/^DOMAIN /$DOMAIN /" ruanti.caddy > /etc/caddy/conf.d/ruanti.caddy
install -m 644 ruanti-options.caddy /etc/caddy/ruanti-options
if ! grep -qxF 'import /etc/caddy/ruanti-options' $MAIN; then
  # Only one block without a name is allowed, before all others.
  if grep -v '^[[:space:]]*\(#.*\)\{0,1\}$' $MAIN | head -n 1 | grep -q '^[[:space:]]*{'; then
    echo "WARNING: $MAIN has settings of its own at the top. Put those from" >&2
    echo "/etc/caddy/ruanti-options there by hand, or stuck connections stay open for good." >&2
  else
    { echo 'import /etc/caddy/ruanti-options'; echo; cat "$BEFORE/Caddyfile"; } > $MAIN
  fi
fi
if ! grep -qxF 'import /etc/caddy/conf.d/*.caddy' $MAIN; then
  printf '\nimport /etc/caddy/conf.d/*.caddy\n' >> $MAIN
fi
caddy validate --adapter caddyfile --config $MAIN
trap - EXIT
rm -rf "$BEFORE"

LIMITS=/etc/systemd/system/caddy.service.d/ruanti.conf
CADDY=reload-or-restart
if ! cmp -s caddy-limits.conf $LIMITS; then
  install -D -m 644 caddy-limits.conf $LIMITS
  # Most of them only hold for a new process.
  CADDY=restart
fi
systemctl daemon-reload
systemctl enable caddy
systemctl $CADDY caddy

echo "== firewall"
RULES=$(command -v ufw > /dev/null && ufw status || true)
if [[ $RULES == "Status: active"* ]]; then
  echo "$RULES"
  # Web pages, and the certificate.
  ufw allow 80/tcp
  ufw allow 443/tcp
  ufw status
else
  echo "ufw is not active: nothing to open here"
fi

echo
echo "Done. Next, on your own machine: tools/deploy.sh $DEPLOYER@<this server>"
