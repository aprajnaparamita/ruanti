# Running ruanti on a server

    browser --HTTPS--> Caddy --HTTP--> ruanti-gateway (127.0.0.1:8080) --UDP--> game servers

`ruanti-gateway` is one static program. It makes the page for each game server, passes game traffic
on, and fetches media. Caddy gets the TLS certificate, sends the page's files, and serves the
owner's own site at `/`.

## The first time

The domain's DNS must already point to the server, or Caddy cannot get a certificate.

1. Copy this folder to the server and look at `setup.sh`: it is the only part that needs root.
   Then run `sudo ./setup.sh DOMAIN USER`, where USER is the one you log in as.
2. On the server, put the game servers into `/etc/ruanti/gateway.toml`. USER may edit it.
3. On your own machine: `tools/build-web.sh`, then `tools/deploy.sh --site FOLDER USER@HOST`.
4. `node web/smoke.mjs https://DOMAIN play` says hello to a game server through the new site.

After that, `tools/deploy.sh USER@HOST` is enough for a new version, and `sudo` asks for nothing: USER
may restart this one service. The new version has to answer and to send the page's script and both
WebAssembly files; if not, the last version that did is started again, and the broken one is removed.
That happens even if the connection is lost in the middle: the result is then in
`/opt/ruanti/switch.log`. The last three versions that worked are kept. `deploy.sh` refuses a development
build, and never uploads files whose names begin with a dot. After a change of the settings:
`sudo systemctl restart ruanti.service`.

`deploy.sh` does not touch what `setup.sh` installed. If a file in this folder has changed, copy it
over and run `setup.sh` again before the next `deploy.sh`.

Players are disconnected when the gateway restarts, and when Caddy is reloaded.

## Good to know

- **Game server on the same machine.** Use `connect = "127.0.0.1:<port>"` for it. Otherwise the
  gateway only reaches public addresses, this machine's own among them, and what it sends always
  starts with Luanti's protocol number. It passes nothing back that does not.
- **The owner's site** may not contain `ruanti` or a folder or file with the name of a game's page: a
  file there wins over the game. The gateway's strict content security policy does not apply to it.
- **Logs**: `journalctl -u ruanti`. They say when a connection began and ended, and why. They never
  hold a visitor's real address or a player's name.
- **Limits** in `ruanti.service`, and in `caddy-limits.conf` for Caddy, keep the two from getting in
  the way of a game server: 512 MB of memory each, and the last place in the queue for the processor.
  If the machine runs out of memory, the kernel ends one of them before the game server.
  `max_mbit` limits the traffic of the games.
- **Media servers.** If a game server announces one (`remote_media`), its URL has to be in
  `gateway.toml` too. The gateway asks no others, because anybody could otherwise make this machine
  send requests to anywhere. Without it, players get the files from the game server, more slowly.
- **No way back to http.** `ruanti.caddy` tells browsers to use only https for this domain for one day
  (`Strict-Transport-Security`), the owner's site included. When all has been well for some
  weeks, make it longer, up to a year (31536000).
- **Caddy's settings** in `/etc/caddy/ruanti-options` hold for every site on this machine: a download
  may take 10 minutes, and HTTP/3 is off. If the Caddyfile had such settings before, `setup.sh` says so and
  leaves them alone.
- **Joining from far away.** While a player joins, the gateway tells the game server that its packets
  have arrived as soon as they are on their way to the page (`fast_join`). A first join of
  Mineclonia from 75 ms away took 7 to 10 seconds with it in tests, and 46 to 51 without. This
  needs a gateway close to the game server: with one lost packet in a hundred between the two, there
  was little or no gain. The game cannot tell, except that `min_rtt` and the jitter in
  `core.get_player_information` are then those of the gateway; `avg_rtt` is the player's.
- **As a second wall**, systemd can block private networks. Look first whether the machine's DNS
  server is in one of them (`/etc/resolv.conf`), then `systemctl edit ruanti` and add under
  `[Service]`: `IPAddressDeny=10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 169.254.0.0/16 100.64.0.0/10 fc00::/7 fe80::/10`.

## Banning web players

**On the game server on this machine**, `/ban <name>` works as it does for everybody else: it
blocks that web visitor, under any name, and no other web player. `/unban <name>` lets them in
again. Nothing has to be set up in the game.

Luanti bans by address, and without help every web player would come from 127.0.0.1. So the
gateway gives each visitor an address of their own, such as 127.217.73.177, computed from their
real address and a secret. The same visitor always gets the same one, also after restarts and
updates. The game's ban list and log show this address, and so does `journalctl -u ruanti`, where
you can look up when that visitor came and went. The real address cannot be found out from it.
If the game server listens on IPv6 too, it writes `::ffff:127.217.73.177` for the same address.

What it cannot do:

- **Web and native bans are separate.** Somebody banned in the native client can still come through
  the web page, and the other way round. To shut somebody out completely, ban them in both.
- As with every ban by address, a visitor who changes their address gets in again, for example by
  switching from Wi-Fi to mobile data. Everybody behind one router is banned together.
  With IPv6, a /56 counts as one visitor, which is what many homes get. Who gets a /48 has 256 of them,
  and who gets only a /64 can share a ban with neighbours. The same visitor through IPv4 is
  another one.
- Two visitors can get the same address by chance. For any two of them it is 1 in 16 million.
- **Remote servers**, those without `connect`, still see all web players under one address: that
  of this server. A ban there hits all of them. `max_players` limits how many there can be.

The secret is `/var/lib/ruanti/visitor-key`. **Do not delete it**: every visitor would get a new
address, and old bans would hit nobody or somebody else. If it is damaged, the gateway does not
start; restore it from a backup, or delete it and clear the 127.x.x.x entries from the ban list.

This needs the game server to run directly on this machine. In a Docker container with a published
port it may see Docker's address for everybody. To check, join twice from different networks and
compare the addresses in the game server's log.

## Coming back

After a player has left, the gateway lets the same visitor join the same server again only after
2 seconds, so that the server can finish with the earlier player first. They just see a slightly
longer loading screen. Others at the same address who are about to join wait too; those who are
playing do not notice. If a tab is closed, or the page has been silent for 27 seconds, the gateway
logs the player out at the server, so that they do not stand around and can come back.

## If the domain goes through Cloudflare's proxy

It is made for "DNS only". With the proxy on, Caddy sees Cloudflare's addresses instead of the
players'. They would all share a few limits and bans, so this has to be changed first:

- **Get the certificate first**, with the proxy off. Then turn it on and set SSL/TLS to
  "Full (strict)". With "Flexible", Cloudflare and Caddy redirect to each other forever.
- **Player addresses.** In `ruanti.caddy`, in both places, put this instead of
  `reverse_proxy 127.0.0.1:8080`, and run `setup.sh` again:

      @cloudflare remote_ip 173.245.48.0/20 103.21.244.0/22 103.22.200.0/22 103.31.4.0/22 141.101.64.0/18 108.162.192.0/18 190.93.240.0/20 188.114.96.0/20 197.234.240.0/22 198.41.128.0/17 162.158.0.0/15 104.16.0.0/13 104.24.0.0/14 172.64.0.0/13 131.0.72.0/22 2400:cb00::/32 2606:4700::/32 2803:f800::/32 2405:b500::/32 2405:8100::/32 2a06:98c0::/29 2c0f:f248::/32
      handle @cloudflare {
          reverse_proxy 127.0.0.1:8080 {
              header_up X-Forwarded-For {header.CF-Connecting-IP}
          }
      }
      handle {
          reverse_proxy 127.0.0.1:8080
      }

  **Never believe `CF-Connecting-IP` from any other address**: anybody could write into it what they
  like, and get around every ban and limit, or get somebody else banned. Compare the list with
  https://www.cloudflare.com/ips/ first, and again from time to time.
- **WebSockets** must be on under Network (they are by default). Cloudflare ends one when nothing
  is sent for 100 seconds; the gateway sends something every 20. It also ends them now and then
  when it updates its own servers, which players see as a lost connection.
- **The game's own name must stay "DNS only"**: the proxy does not pass UDP, so native clients
  could not join, and the gateway could not either if it uses that name.
- Every datagram takes a detour through Cloudflare. For a game, "DNS only" is usually better.
