# ruanti

A Luanti client written in Rust on Bevy 0.20, compiled to WebAssembly, that joins
unmodified Luanti servers from a browser. One small server program delivers the page and relays
the packets.

The reference is Luanti 5.17.0 (protocol 37 to 53, serialization 28 and 29). A clean copy is
expected in `.ref/luanti`, which is not part of the repository. When this page and the reference disagree about behaviour, the reference wins.

Scope: a client only. It is good enough when a player can join and play a public Mineclonia
server on Luanti 5.14 (protocol 50). Local Lua client mods are out of scope.

## The path of a packet

    browser (ruanti-client, WASM)
      | WebSocket, one binary message per UDP datagram
    TLS reverse proxy -> ruanti-gateway (one Linux binary)
      | UDP
    Luanti server

Browsers cannot send UDP, so the gateway turns each WebSocket message into one datagram and back.
It does not interpret the game: the reliable transport, login and encryption of the password all
happen in the browser. The same program serves the page, the public server list and remote media.

## Crates

| Crate | Holds | Bevy? |
| --- | --- | --- |
| `ruanti-types` | Shared plain data and the 2D draw list. The contract between all others. | no |
| `ruanti-net` | Reliable UDP transport (sans-IO), SRP login, session state machine. | no |
| `ruanti-proto` | Every packet and content format: parse and build. | no |
| `ruanti-sim` | Client world state, map storage, physics, collision, pointing, digging, inventory prediction. | no |
| `ruanti-tex` | Media store, texture strings and all texture modifiers. | no |
| `ruanti-model` | b3d, x, obj, glTF and glb loaders, skeletal animation. | no |
| `ruanti-mesh` | Map block, item and wield meshes. | no |
| `ruanti-gui` | Formspecs, HUD, chat console, menus. Emits a draw list. | no |
| `ruanti-client` | The Bevy app: rendering, input, sound, wiring. | yes |
| `ruanti-gateway` | Serves the page and relays WebSocket to UDP. | no |
| `ruanti-bot` | Headless native client for tests against a real server. | no |

`web/` holds the page. `tools/` holds scripts, `deploy/` the service files.

## Rules

- Everything outside `ruanti-client` uses Luanti coordinates: left-handed, Y up, positions in BS
  space (one node is 10 units, node centres on multiples of 10). `ruanti-client` converts in one
  place: Bevy position = `(x, y, -z) / 10`, which also flips triangle winding.
- Every crate but the gateway and the bot must compile for `wasm32-unknown-unknown` with no C code.
- No clocks in library crates: time is passed in (`std::time::Instant` panics in the browser).
- Data from a server is untrusted. Parsers return errors; they never panic, and never allocate
  more than the input justifies.
- The renderer must work on WebGL2. Bevy 0.20 shaders are WESL, not the old extended WGSL.
- Keep the final `.wasm` small (aim below 25 MiB uncompressed): players download it before they play.
- Ported logic follows the reference closely, including its quirks: servers and mods rely on them.

## Working on it

- `tools/build-web.sh` builds the page into `dist/`. Only `ruanti-client` needs Bevy; all other
  crates build and test quickly on their own: `cargo test -p <crate>`.
- `tools/server.sh` starts a local test server with its own world. `mineclonia514` is a real
  Luanti 5.14.0 with Mineclonia: the closest thing to the target, so test against it first.
- `tools/shot.mjs` opens a page in Chromium, prints its console and takes a screenshot.
