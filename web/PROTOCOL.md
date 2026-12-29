# What the page and the gateway say to each other

`ruanti-gateway` serves the page and everything the page needs, on one origin. It runs behind a
reverse proxy that adds TLS (see `deploy/`), or alone on a developer's machine. The proxy sends the
files of `dist/` itself, with the same headers; everything else below comes from the gateway.

## Paths

| Path | What it is |
| --- | --- |
| `/<slug>` | The page that joins one game server, for example `/play` |
| `/ruanti/...` | The files of `dist/`, at the same place as there |
| `/ruanti/servers.json` | The game servers that have a page |
| `/ruanti/connect` | Game connection (WebSocket) |
| `/ruanti/media` | Remote media |
| `/ruanti/list` | Public server list, only if every server is allowed |
| `/ruanti/healthz` | 200 and `ok` |
| `/ruanti/` | The page without a server, only if every server is allowed |

`/` leads to the first server's page. The reverse proxy may serve a site of its own there.

The page is `dist/index.html` with two changes: `<title>` holds the server's title, and
`<base href="/ruanti/">` is added, so relative links work the same from every page. The
last part of `location.pathname` is the slug.

Files below `/ruanti/assets/` are marked as unchangeable, so their path must contain a hash of the
content; `tools/deploy.sh` takes care of that. The browser asks again for all others and gets a 304
if they are the same. A file with `.br` or `.gz` next to it is sent compressed.

The content security policy allows scripts, styles, workers, connections and images from our own
origin only, WebAssembly, and `data:` images. Inline scripts and inline styles do not work.

A visitor may load 24 files at a time (429 above that; browsers load 6), and all visitors
together 128 (503). A connection that takes nothing from the gateway for 30 seconds is ended.
These two are only noticed without a reverse proxy.

## Game servers: `GET /ruanti/servers.json`

    {"servers": [{"slug": "play", "title": "My server", "address": "game.example.org", "port": 30000}],
     "any_server": false}

`address` and `port` are what a player of the native client would type; use them where the client has
to know the server's address. The gateway may reach the server in another way.

## Game connection: `GET /ruanti/connect?server=<slug>` (WebSocket)

If `any_server` is true, `?host=<host>&port=<port>` works too: a DNS name, an IPv4 address or an
IPv6 address (with or without `[]`), percent-encoded, and a port from 1024 to 65535.

No subprotocol. Set `binaryType = "arraybuffer"`.

**One binary message is one UDP datagram, in both directions.** Nothing is added, joined or
split, and only acknowledgements are treated specially (see "Joining from far away"). As with UDP, a datagram can get lost: over the limits below the gateway drops,
and Luanti's reliable transport sends again.

There is no "ready" message. The client may send as soon as the socket is open; the gateway
keeps what comes in while it looks up the name.

Rules for datagrams:

- Every one must start with Luanti's protocol id, `4f 45 74 03`, and hold at least the 7 bytes of
  the base header. From the page, anything else closes the connection (4415). From the server,
  anything else is dropped.
- At most 1400 bytes. Longer ones close the connection (4413) if they come from the page, and are
  dropped if they come from the server. Luanti's own limit is 512.
- Until the server has answered for the first time, the page may send 64 datagrams and
  8 KiB in all. More are dropped.
- After that, per connection: from the server 50000 datagrams and 24 MiB a second; from the page
  2000 datagrams a second plus 1.25 for each one that came from the server (enough to
  acknowledge everything), and 1 MiB a second. More are dropped. There is also a limit for all
  connections together, to which the first 64 KiB a second of each do not count.
- The server must have accepted the login (`TOCLIENT_AUTH_ACCEPT`) 60 seconds after the connection
  was opened (4412). What comes after that may take as long as it needs.
- Text messages are not allowed (4415).

The server gives the connection a peer id. From then on, datagrams from the page with another id
are dropped, id 0 included.

### Joining from far away

Luanti's server hands out the next part of its media when all before it has been acknowledged, or
after 50 ms. Mineclonia has more than 600 parts, so with a round trip time of 50 ms or more, a first
join would take over half a minute. So while a player is joining, the gateway acknowledges the
server's reliable packets in the client's place.

**The client must not lose a message that its WebSocket has received**, since nobody sends that packet
again. Otherwise it does not have to know about this: it acknowledges everything as Luanti's
protocol demands, at all times. In detail:

- The client's own acknowledgements get through for the first 4 reliable packets. From these the
  server measures the round trip time once, and uses it until the player leaves to decide when to
  send a packet again.
- After that, and until the server sends `TOCLIENT_MOVE_PLAYER`, the gateway acknowledges each
  reliable packet once the WebSocket has taken it, and drops the client's acknowledgement of
  the same packet, whenever that comes. What the limits dropped is not acknowledged.
- Only so many of these packets are on their way to the client as it receives within a moment: 64 at
  first, then between 32 and 2048, depending on how long the client's own acknowledgements take.
  The others are held, at most 6144 or 4 MiB, and are not acknowledged yet. So a slow line slows the
  server down, and what keeps the connection alive does not wait behind a download.
- **Datagrams do not keep their order**: everything else overtakes what is held. The numbers of
  reliable packets put them in order, as with UDP. If the server ends the connection, the client
  first gets all that is held.
- If the server repeats one of these packets, the client does not get it again. The gateway repeats
  its acknowledgement, if it has sent one.
- `TOCLIENT_MOVE_PLAYER` and everything new after it is up to the client alone.

An acknowledged packet is only on its way to the page: if the connection breaks, it is lost, and
the client has to connect again, as after any other break. `fast_join = false` in the gateway's
settings turns this off. Remote media has nothing to do with it.

### Leaving, and coming back

Before it closes the socket, the client should send Luanti's own disconnect packet. That ends the
connection: the gateway drops whatever the page sends after it. If the connection ends without
one, for example because the tab was closed, the gateway sends it in the client's place. Without
that the server would keep the player for 30 seconds and refuse to let them in again.

If the server sends a disconnect packet, the page still gets everything up to it, and then the
connection is closed with 1000.

After a player has left a server, the gateway holds back what the same visitor sends to that
server on other connections for **2 seconds**, unless that connection is in the game already,
so that the server can finish with the earlier player first. The page only notices that the first
answer takes longer. Up to 64 datagrams are kept meanwhile. The same goes for everybody in the
first 2 seconds after the gateway has started. "The same visitor" means the same IPv4 address or
IPv6 /56, here and in all limits.

### Close codes

The reason is a short English sentence that can be shown to the player.

| Code | Meaning | Try again? |
| --- | --- | --- |
| 1000 | The page closed the connection, or the server ended it (then there is a reason). | |
| 1001 | The gateway is restarting. | yes, after a few seconds |
| 4400 | `host` or `port` is missing or malformed. | no |
| 4403 | This server cannot be joined from here: no `server` was given, or the address is not a public one. | no |
| 4404 | There is no such server, or its name has no address. | no |
| 4408 | The server sent nothing in the first 10 seconds. | yes, by hand |
| 4409 | All places for web players on this server are taken. | later |
| 4410 | The server has sent nothing for 40 seconds. | yes, by hand |
| 4411 | For 27 seconds, the page has sent nothing, or nothing of it has reached the server, so the gateway has logged the player out. | yes, by hand |
| 4412 | The login took longer than 60 seconds. | yes, by hand |
| 4413 | A datagram was too large. | no |
| 4415 | A message was not a Luanti datagram. | no |
| 4429 | Too many connections from this address. | later |
| 4502 | The server cannot be reached (for example, nothing listens on the port). | yes, by hand |
| 4503 | The gateway is full. | later |

1006 without a reason means that the network failed, or that the request was refused before it
became a WebSocket: a page from another origin gets HTTP 403.

The 40 seconds are longer than Luanti's own timeout of 30, so the client normally notices first. The
27 seconds are a bit shorter: the server would log the player out anyway, and so the gateway knows
when it happens.

## Remote media: `GET /ruanti/media?server=<slug>&base=<url>&file=<file>`

A server can announce base URLs from which its media can be loaded over HTTP (faster than UDP).
Most of them lack CORS headers, and a page on `https:` may not load from `http:`.

- `server`, or `host` and `port`: as for the game connection. The game connection must be open
  meanwhile, or the answer is 403.
- `base`: the announced URL, unchanged and percent-encoded. It must be one of those that the
  gateway's settings list for this server, or for all servers without settings of their own. If not,
  the answer is 403 at once. As in the reference, the file name is appended to it as it stands, so
  a base without a final `/` is not repaired.
- `file`: `index.mth`, or a SHA-1 in 40 lower-case hex digits.

The gateway loads the index itself before anything else and only fetches files that are listed in
it, so ask for the index first. Redirects are followed only to addresses that begin with a listed
URL. It sends the `Referer` that the reference sends. There is no POST: the reference stopped
sending the wanted hashes in 5.12.0.

A visitor may have 32 requests at a time, and files of 48 MiB together on their way. More wait for up
to 10 seconds and then get a 502. What the page does not read counts until it has read it, so the
client should ask for fewer at a time (24), and read all answers.

The proxy in `deploy/` speaks HTTP/1.1 only, and over that a browser has 6 requests to one origin under way
and keeps the others back. So a request can take long only because it has not been sent yet.

Answers:

- 200, `application/octet-stream`. The index has been checked, and a file has the SHA-1 it was asked
  for by. Files are marked as unchangeable, so the browser keeps them itself.
- 400: a parameter is malformed.
- 403: the settings do not list `base` for this server, there is no open game connection, or the
  address is not a public one.
- 404: the media server does not have the file.
- 429: too many requests from this address.
- 502: the media server failed, what it sent is not what was asked for, or the request has waited
  too long. The largest file is 32 MiB, the largest index 2 MiB.

On any error the client should ask for the file over the game connection instead. After a 403 for
the index it need not ask this address for anything else, and it should give up an address from
which nothing has come for 15 seconds.

## Server list: `GET /ruanti/list`

The JSON of `https://servers.luanti.org/list`, unchanged: `{"list": [...], "total": {...},
"total_max": {...}}`. Kept for 60 seconds. It is about 800 KB before compression. 502 with a plain
text reason if the list cannot be loaded and no older copy is at hand.
