# ruanti-client

The browser application: draws a Luanti world and a 2D layer on WebGL 2 with Bevy, and
connects the page, the Web Workers and the gateway. It holds no game rules. The game
(`ruanti-game`) plugs into the resources described below.

## Layout

| Part | What it does |
| --- | --- |
| `coords`, `camera` | Luanti to Bevy coordinates; camera, view modes, near and far plane |
| `visibility` | Frustum and occlusion culling as in `clientmap.cpp` |
| `mapmesh`, `pages` | Which blocks are drawn; merging of block meshes into few GPU buffers and draw calls; the bound on their memory |
| `blend` | Back-to-front order for the blended faces of the blocks around the camera |
| `texarray`, `textures` | Array textures per tile size with mipmaps; the `TextureProvider` of the mesher |
| `world`, `sched` | Meshing pipeline: priorities, workers, the same-frame path, upload budget |
| `scene` | Sky, fog, light and animation numbers of a frame |
| `mapview` | `MapView`: the camera, the environment and the map's meshes of a frame |
| `gameview` | `GameView`: what is drawn and is not the map: sky, clouds, objects, items, the hand, particles, marks, the minimap, the models in forms |
| `draw2d`, `hud` | `DrawList` to triangles, glyph atlas, images |
| `itemart`, `pictures` | Items in inventory slots; the minimap and the models of forms as images for the 2D layer |
| `media` | The files that texture strings and objects name |
| `recording`, `synth` | The two demo worlds: recorded packets and a made-up world |
| `gpu` | The only link to the render world: commands and the frame's data |
| `options` | The player's settings and the client's own menus |
| `web` | Browser objects: `MeshPool`, `NetLink`, `MediaStore` (the media cache in IndexedDB) |
| `app` | Bevy and browser glue, wasm32 only: `render`, `view`, `hud`, `input`, `page`, `demo`, `play` |

Everything outside `app` and `web` is plain Rust and is tested natively:

    crates/ruanti-client/tools/cargo-one.sh test -p ruanti-client -p ruanti-worker \
      --no-default-features --features ruanti-client/logic,ruanti-worker/mesher,ruanti-worker/net

`tools/build-web.sh` builds the page (`--dev` for a quick build, `--check` for clippy on wasm32).
This crate's `tools/build-here.sh` does the same with less memory: it holds the build lock of
`cargo-one.sh`, uses two jobs, and stops by itself when memory runs short.
`tools/side-tree.sh` makes a copy of the sources for a change that must not break the tree
while it grows, and merges the copy back.

## The page and its demo modes

`web/src-page/js/boot.js` loads the program and calls its one export, `start(options)`:
`base` (address of the `js` folder), `query` (the page's `?...`), then either `server` (a
name from `servers.json`) or `host` and `port`, `name`, `password`, `language`, and the
callbacks `onStatus(text, fraction, stuck)`, `onReady()`, `onError(text)` and
`onEnded(message, retry, code)`, where `retry` says what helps: `no` (nothing), `login` (another
name or password), `hand` or `soon` (trying again).

`?demo` draws a made-up world with every kind of node material and a sample 2D layer.
`?demo=mcl` draws a recorded Mineclonia world, meshed in the Web Workers. The recording is
not part of `dist/`: `tools/build-web.sh --demo-data` makes `dist-dev/`, a copy of `dist/`
with `dev/mcl.bundle`, which `examples/demo_bundle.rs` writes from recorded packets.

More parameters: `still` (no automatic flight), `size=8` (the made-up world's radius in
blocks), `range=140` (viewing range in nodes), `rate=400` (blocks arriving per second),
`edit` (a node changes every moment), `cycle` (day and night), `memory=512` (MiB of GPU
memory for the map's meshes, 0 for no bound). Keys: P flight, R range,
F fog, O occlusion culling, T day and night; WASD, Space, Shift and the mouse after a click;
left button digs, right button places.

Both modes write their measurements to `window.__ruanti_stats` and into the picture.

To look at a build, serve `dist-dev/` (any static server, or the gateway with
`--serve-dir`) and open it with `tools/shot.mjs --gpu`, or with this crate's
`tools/drive.mjs`, which also presses keys, moves the mouse and watches frame times:

    node crates/ruanti-client/tools/drive.mjs "http://127.0.0.1:8931/?demo=mcl" /tmp/mcl- \
      --gpu ready samples:10000 click move:200,40 shot:view stats

Its steps are listed at the top of the file; they also fill in the join form, type chat
commands and run a line of JavaScript in the page. It prints the page's console as it comes.
Without `--gpu` Chromium draws with software GL, which shows what a machine without a graphics
card gets. Two drivers that play two players keep in step with `mark` and `await`.

## Where the game plugs in

A game mode is a Bevy plugin like `app::demo::DemoPlugin`, added in `app::run`. Each frame it
reads input, advances the game, and fills these resources. `app/demo.rs` is a complete
example of every step; `app/play/` is the real thing, described at the end of this section.

**`MapView`** (resource, `app/view.rs`): the world.

- `camera: CameraInput`: player position, yaw, pitch, field of view, view mode, bobbing;
  `frame` works the camera out from it. `ruanti-fx` has a verified port of Luanti's camera:
  to use that one, call `frame_with` with a `CameraState` filled from its `CameraFrame`
  (same field names and meanings) and leave `camera` alone.
- `environment: Environment`: sky and fog colour, fog range, day light, time, waving
  switches, the crack animation's image.
- `settings: ViewSettings`: viewing range, occlusion culling,
  `transparency_sorting_distance` (Luanti's setting of that name, 16 nodes) and `mesh_memory`
  (bytes of GPU memory for the map's meshes, 512 MiB), both described under Rendering.
- `set_mesher(Some(Mesher))` once node definitions and textures are known, built as in
  `Demo::open_world`: `NodeVisuals::build` with `Media::nodes.provider(&mut media.source)`,
  then `NodeTextures::flush`, then `Mesher::new`; the workers get the same through
  `Workers::configure(&Mesher::config_bytes(node_def_packet, protocol, &visuals, &settings))`.
- `block_changed(pos, urgent, store)` for a block that arrived or changed (`BlocksChanged`,
  `BlockLoaded`), `node_changed(node, true)` for a node the player dug or placed (meshed in
  the same frame), `block_removed`. With `Settings.build_meshes`, pop `game.mesh_queue` into
  `request_mesh(job.block, job.urgent)` and answer with `Game::mesh_built` for the
  positions of `take_finished()`.
- `frame(dtime, store, workers, gpu)` once per frame. `store` is anything that implements
  `world::BlockStore` (one method: the block at a position); implement it for the game's map.
  `workers` is `Workers::usable()`; without it the page meshes by itself, a few blocks a frame.

**`HudLayer`** (resource, `app/hud.rs`): set `list` to the frame's `DrawList` (HUD, formspec,
chat, joined in drawing order). `fonts` is the `ruanti_gui::font::Fonts` that the layer
rasterizes with; it is filled as the font files arrive, so lay text out with the same
object. Call `invalidate(names)` when media with those names changed. Items in slots, the
minimap and the models of forms reach the layer as images: `itemart` draws items as Luanti's
`drawItemStack` does, and `pictures` holds what the game draws itself, the minimap on a grid
of 256 by 256 and the models without the graphics card (`gameview::preview`). `skipped` counts
what a list asked for and no picture exists for, such as items before their definitions have
arrived.

**`Media`** (resource): `source` is the `ruanti_tex::TextureSource` for all texture strings.
Put the server's media in with `insert_media`; Luanti's own images arrive by themselves
(`base_loaded`). `TextureSizes::is_known` can ask `source.dimensions(name)`.

**`InputState`** (resource, `app/input.rs`): keys with physical code and typed text, mouse
buttons, motion while the pointer is locked, wheel, touches, focus and pointer-lock loss,
pasted text, canvas size in pixels and the device pixel ratio. Map it to
`ruanti_game::Input` and `Display`. The mouse is locked on the next click after
`Page::want_pointer(true)`; ask for `false` while a menu is open.

**`Page`** (non-send resource, `app/page.rs`): `hooks.status(text, fraction)` drives the
loading screen, `ready()` takes it away, `hooks.error` and `hooks.ended` end the session
with a message; `fetch(tag, path)` and `take_downloads` load files of the page;
`copy(text)` writes the clipboard.

**`Stats`** (resource): `set(name, value)` adds a number to `window.__ruanti_stats`, a JSON
string that is written twice a second with frame times and draw calls.

**`Gpu`** (resource, `gpu.rs`): for a new kind of drawing (sky, clouds, particles, objects,
the wielded item) add a `GpuCmd` variant or a field of `GpuInbox`, fill it from the main
world and draw it in `app/render/mod.rs::draw_frame`, between the node passes and the 2D
layer. The render world owns no logic.

**`GameView`** (`gameview/`): everything of the game that is drawn and is not the map. Call
`prepare` after the definitions have arrived, `event` for every `GameEvent`, and `frame` once
per frame after `Game::frame`. It sets the camera, fog and range of `MapView` from the game
and fills `GpuInbox::fx` and `GpuInbox::models`: sky, sun, moon, stars and clouds; objects with
their animations, bones and attachments; items as objects; the hand; particles; the box of
the pointed node; the colour of what the camera is in; the minimap's picture.

### The game itself: `app/play/`

- `core`: connection, game and sound, everything that has to go on without frames. A frame
  calls `step`. A hidden tab gets no frames, but the network worker's messages still arrive,
  one a second at least, so `NetLink::on_arrival` calls `background` then.
- `prepare`: loads the textures of all node types in slices of 10 ms between
  `GameEvent::ContentReceived` and `Game::start`, so that the page stays alive.
- `controls`: which key does what. `ui`: HUD, forms, chat and menus into `HudLayer::list`,
  and which of them has the keyboard. `sound`: events to `ruanti-audio`.
- `mod`: joins these with `GameView`, `MapView` and `Page`, once per frame.

The server is paced by meshes: a block counts as received once its mesh is there, or after ten
seconds without one.

`web/play-test.mjs` plays all of this in Chromium against a local server and asks the server
what came of it.

## Rendering, in short

One render pass draws the world into an off-screen picture with a depth buffer. A second
applies the server's `saturation` when it is not 1. A third, with a depth buffer of its own,
draws the hand, the colour of what the camera is in and the 2D layer, and the last copies the
picture to the canvas without changing a colour. There is no tonemapping and no `bevy_pbr`.
Node vertices are 32 bytes; light, fog, waving and texture animation happen in `nodes.wesl`.
Blocks are merged by region of 4×4×4 blocks into buffers of up to 65536 vertices, so a view of
thousands of blocks is a few hundred draw calls. Parts flagged `polygon_offset` are drawn
slightly in front of the others.

The world is drawn in the order of `gpu::Stage`: the sky; the opaque and alpha-clipped faces
of the map front to back, solid objects and clipped particles; the clouds; the blended faces
of the map, blocks far to near; see-through objects far to near and blended particles; the
marks on the pointed node.

**Blended faces.** Inside a block the triangles lie in the order the mesher made them. For
the blocks within `transparency_sorting_distance` of the camera, `blend` puts them back to
front with the mesher's `TransparentSorter` each time the camera enters another node, as
Luanti does, and `GpuCmd::Indices` sends the new order. A frame sorts 40,000 triangles at
most (a block's first sort counts 14 times), so after a jump the order arrives over a few
frames. Triangles in a plane that the camera lies in exactly are left out, as in Luanti.

**Memory.** `ViewSettings::mesh_memory` bounds the bytes that the map's buffers take on the
GPU. Over the bound the meshes farthest from the camera go, except those within 64 nodes,
and the distance of the farthest one that is left becomes a horizon: no mesh is taken from
beyond it, and a mesh that the camera leaves 64 nodes behind the horizon goes too. Blocks stay
loaded. A block that comes within the horizon is meshed again, and the horizon moves out
when a quarter of the bound is free. A view of 240 nodes takes about 310 MB, so the default
of 512 MiB only matters beyond that.

**A lost graphics context.** WebGL cannot give a context back to wgpu, so the page ends the
session and offers to join again. `GpuInbox::epoch` counts the renderers that have started;
whatever keeps things on the GPU compares it and sends everything again.

### Where the picture differs from Luanti's

- Clouds are always drawn before the blended faces of the map, so glass and water tint the
  clouds behind them. Luanti sorts the two by the distance of their origins from the camera,
  which gives the same order everywhere but near the origin of the world: there it draws the
  clouds last, and they do not show behind glass and water at all.
- The blended faces of the map do not write depth. In Luanti they do, so what it draws after
  them is hidden behind glass and water: blended particles, see-through objects, the box of
  the pointed node. Here those are drawn, without the tint of the glass.
- Of the effects that Luanti has switched off by default, none is drawn: automatic exposure,
  bloom, volumetric light, shadows, tone mapping. The dither against colour bands, which is on
  by default, is left out too. The picture has 8 bits per colour between the world and the
  saturation pass where Luanti has 16-bit floats; the result differs by one step of 255 at
  most.
- `transparency_sorting_group_by_buffers = false` is not there: triangles are always grouped
  as with Luanti's default. A group is all faces of a block with one render state, so faces
  with different textures of one size are in order among each other, where Luanti keeps the
  faces of each texture together.
- Items in slots do not turn (`inventory_items_animations`), and their pictures follow an
  animated texture in steps. The models in forms and the minimap are drawn without the
  graphics card: the minimap is shaded on a grid of 256 by 256 and updated five times a
  second at most.
- An object with `use_texture_alpha` whose texture has only fully clear and fully solid texels
  is drawn alpha-clipped, so that it hides and is hidden like a solid thing. A model's texture
  repeats or clamps in both directions at once, and mirrored wrapping repeats.
- The bounds of blocks (F-key debug view) are not drawn.
