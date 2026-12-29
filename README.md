<p align="center">
  <img src="assets/logo.png" alt="Ruanti" width="820">
</p>

<p align="center">
  <strong>A Luanti client for the web browser, written in Rust with Bevy and compiled to WebAssembly.</strong>
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: LGPL-2.1-or-later" src="https://img.shields.io/badge/license-LGPL--2.1--or--later-blue"></a>
  <img alt="Rust edition 2024" src="https://img.shields.io/badge/rust-edition%202024-orange">
  <img alt="Bevy 0.20" src="https://img.shields.io/badge/bevy-0.20-purple">
  <img alt="Target: WebAssembly and WebGL 2" src="https://img.shields.io/badge/target-WASM%20%2B%20WebGL%202-green">
</p>

<p align="center">
  <a href="https://friedcake.online"><strong>Play now</strong></a> ·
  <a href="#getting-started">Getting started</a> ·
  <a href="ARCHITECTURE.md">Architecture</a> ·
  <a href="deploy/README.md">Deployment</a> ·
  <a href="#contributing">Contributing</a>
</p>

<p align="center">
  ⭐ <strong>Like Ruanti? Please <a href="https://github.com/aprajnaparamita/ruanti">star the repo</a>.</strong> It helps other people find it.
</p>

> [!NOTE]
> **Try it on Fried Cake SMP.** Ruanti runs live at
> **[friedcake.online](https://friedcake.online)**, where you can join the Fried Cake SMP server from your
> browser, with nothing to install. Its world has 208 bases from the history of 2b2t, imported with
> [museum-import-kit](https://github.com/aprajnaparamita/museum-import-kit). The first visit downloads
> the game's files and can take several minutes on a slow connection.

> [!IMPORTANT]
> **AI disclosure.** Ruanti was built by Claude Opus 5.6 (XHigh), an AI model by Anthropic, under
> human direction. Parts of the work were delegated to other Claude models.

## About

[Luanti](https://www.luanti.org/) (formerly Minetest) is an open source voxel game engine. Ruanti is an
independent client for it that runs in a web page and joins **unmodified** Luanti servers. A small
gateway relays the traffic, because browsers cannot send UDP.

Ruanti is a client only: it does not host worlds and does not replace the engine. For the full desktop and
mobile application, use the main Luanti project:

- Website and downloads: [luanti.org](https://www.luanti.org/)
- Source code: [github.com/luanti-org/luanti](https://github.com/luanti-org/luanti)

Ruanti is not affiliated with or endorsed by the Luanti project.

## Features

- **Play on existing servers.** Movement, digging, building, inventory, crafting, chat, and death and
  respawn. No server-side mod is needed.
- **Rendering on WebGL 2.** Terrain, lighting, liquids, animated models, sky, clouds, weather,
  particles, and a minimap.
- **Luanti's interface.** Formspecs, HUD, chat console, and settings.
- **Positional sound**, with distance, loops, and fading.
- **Login in the browser.** Luanti's SRP login runs on the player's side, so the gateway does not
  receive the password.
- **Cached media.** Files that a server sends are kept in the browser for the next visit.
- **A gateway made for public use**, with connection and traffic limits, a server allowlist, and a
  separate address for each web visitor when the game server runs on the same Linux machine.

## Compatibility

| Area | Status |
| --- | --- |
| Network protocol | Versions 37 to 53, with Luanti 5.17.0 as the reference |
| Tested servers | Luanti 5.14.0 and 5.17.0, with Mineclonia; Development Test on 5.17.0 |
| Chromium | Tested on macOS |
| Firefox | Main features tested on macOS |
| Safari | Tested with the WebKit engine only, not with Safari itself |
| Windows and Linux browsers | Not tested yet |

### Known limitations

- Touch controls for phones and tablets are new, and mostly tested at simulated screen sizes.
- Client-side Lua mods are not supported.
- Emoji are sent correctly but shown as blanks.
- A first join over a slow or distant connection can take several minutes.

## Getting started

### Requirements

- [Rust](https://rustup.rs/) with the `wasm32-unknown-unknown` target (developed with 1.100.1)
- [`wasm-bindgen-cli`](https://github.com/wasm-bindgen/wasm-bindgen) 0.2.130, the same version as in
  `Cargo.lock`
- [Binaryen](https://github.com/WebAssembly/binaryen) for `wasm-opt` (developed with version 134)
- Bash; and [Node.js](https://nodejs.org/) for the browser tests and for deployment

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
```

### Build

```sh
tools/build-web.sh        # optimized build, into dist/
tools/build-web.sh --dev  # quicker, larger build for development
```

The optimized build needs a lot of memory. Set `RUANTI_LTO=thin` to reduce that, at the cost of a
larger file.

### Run

```sh
cargo run -p ruanti-gateway -- --serve-dir dist --any-server --allow-private
```

Open <http://127.0.0.1:8080/ruanti/> and enter the address of a Luanti server.

> [!WARNING]
> `--any-server` and `--allow-private` are for local development only. On a public machine, list the
> allowed servers in a settings file, as described in [`deploy/README.md`](deploy/README.md).

## How it works

```text
Browser (Ruanti, WebAssembly)
   │  WebSocket: one message per datagram
TLS reverse proxy ── ruanti-gateway
   │  UDP
Luanti server
```

The game itself runs in the browser. The gateway serves the page and relays datagrams; it reads only
what it needs to manage the connection.

| Path | Contents |
| --- | --- |
| `crates/ruanti-client` | Bevy application: rendering, input, and browser integration |
| `crates/ruanti-worker` | Meshing and networking in Web Workers |
| `crates/ruanti-game` | Client logic without graphics, sound, or network |
| `crates/ruanti-net`, `ruanti-proto` | Transport, login, and packet formats |
| `crates/ruanti-sim` | World state, physics, and prediction |
| `crates/ruanti-mesh`, `ruanti-model`, `ruanti-tex` | Meshes, 3D models, and textures |
| `crates/ruanti-gui`, `ruanti-fx`, `ruanti-audio` | Interface, visual effects, and sound |
| `crates/ruanti-types` | Data types shared by all crates |
| `crates/ruanti-gateway` | WebSocket to UDP gateway |
| `crates/ruanti-bot` | Headless client for tests |
| `web/` | The page, its browser tests, and the [gateway protocol](web/PROTOCOL.md) |
| `deploy/` | Installation files and the deployment guide |

See [`ARCHITECTURE.md`](ARCHITECTURE.md) for the design rules.

## Testing

```sh
cargo test --workspace --exclude ruanti-client
```

The [client's README](crates/ruanti-client/README.md) describes its own tests. The browser tests in
`web/play-test.mjs` play against a real Luanti server; the top of that file explains the setup.

## Contributing

Bug reports and pull requests are welcome.

- **Bug reports:** include your browser and operating system, the server's Luanti version and game, the steps
  to reproduce the problem, and any messages in the browser console.
- **Pull requests:** keep each one to a single topic, add tests for changed behavior, and run
  `cargo fmt` and `cargo clippy` first. For larger changes, open an issue to discuss the idea.
- **Behavior questions:** Luanti 5.17.0 is the reference. Where Ruanti differs, that is usually a bug.

By contributing, you agree to license your work under the terms below.

**Security:** please do not describe a vulnerability in a public issue. Contact the maintainers
privately first.

## License

Ruanti is free software under the [GNU Lesser General Public License, version 2.1](LICENSE) or, at
your option, any later version (`LGPL-2.1-or-later`), the same license as Luanti's code.

Some bundled files have their own licenses:

- **Arimo** and **Cousine** fonts: SIL Open Font License 1.1
- **Droid Sans Fallback** font: Apache License 2.0
- **Luanti's base textures** (`web/src-page/js/base.pack`): mostly CC BY-SA 3.0, with exceptions listed in
  [Luanti's `LICENSE.txt`](https://github.com/luanti-org/luanti/blob/master/LICENSE.txt)

The font licenses are in [`assets/fonts`](assets/fonts). Media sent by a game server remains under
the license of that server's game and mods.

## Acknowledgments

- The [Luanti contributors](https://github.com/luanti-org/luanti/graphs/contributors), whose engine
  Ruanti follows and partly ports
- [Mineclonia](https://codeberg.org/mineclonia/mineclonia), the main game used for testing
- [Bevy](https://bevyengine.org/), the engine that renders it
