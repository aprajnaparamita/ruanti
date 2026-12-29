//! The Bevy application: wires the plain logic of this crate to the window, the GPU and the
//! page. `README.md` says where the game plugs in.
pub mod demo;
pub mod gameview;
pub mod hud;
pub mod input;
pub mod page;
pub mod play;
pub mod render;
pub mod touch;
pub mod typing;
pub mod view;

use bevy::asset::{AssetMetaCheck, AssetPlugin};
use bevy::prelude::*;
use demo::{DemoKind, DemoOptions};
use js_sys::Reflect;
use wasm_bindgen::JsValue;

/// The part of the page's address after the question mark.
#[derive(Clone, Debug, Default)]
pub struct Query(Vec<(String, String)>);

impl Query {
    pub fn parse(query: &str) -> Self {
        let pairs = query.trim_start_matches('?').split('&').filter(|p| !p.is_empty());
        Query(
            pairs
                .map(|pair| {
                    let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
                    (name.to_owned(), value.to_owned())
                })
                .collect(),
        )
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.iter().find(|p| p.0 == name).map(|p| p.1.as_str())
    }

    pub fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    fn number(&self, name: &str, default: f32, range: std::ops::RangeInclusive<f32>) -> f32 {
        let value = self.get(name).and_then(|v| v.parse::<f32>().ok()).unwrap_or(default);
        if value.is_finite() { value.clamp(*range.start(), *range.end()) } else { default }
    }
}

pub enum Mode {
    Demo(DemoOptions),
    Play(play::Join),
}

/// What the page asks for when it starts the application.
pub struct Launch {
    pub mode: Mode,
    /// Address of the folder with the scripts, workers and data, ending in a slash.
    pub base: String,
    pub hooks: page::Hooks,
}

fn text(options: &JsValue, name: &str) -> Option<String> {
    Reflect::get(options, &name.into()).ok()?.as_string()
}

impl Launch {
    /// Reads the object the page passes to `start`:
    ///
    /// - `base`: address of the folder with the scripts, ending in a slash
    /// - `query`: the page's query string; `demo` in it asks for a demo
    /// - `server`: the slug of the game server to join, or `host` and `port` for any server
    /// - `name`, `password`, `language`: who joins
    /// - `onStatus(text, fraction, stuck)`, `onReady()`, `onError(text)`,
    ///   `onEnded(message, retry, code)`: what the page wants to hear
    /// - `onOpen(what)`: what lies over the world has changed: 0 nothing, 1 a form, 2 a menu,
    ///   4 the chat, or a sum of these
    /// - `onHotbar(left, top, right, bottom)`: where the hotbar is, in CSS pixels
    /// - `onAim(first, second)`: what the buttons for digging (`dig`, `hit` or `use`) and placing
    ///   (`place`, `item` or `use`) would do now
    pub fn from_js(options: &JsValue) -> Result<Launch, String> {
        let base = text(options, "base").ok_or("start needs the address of its folder")?;
        let query = Query::parse(&text(options, "query").unwrap_or_default());
        let hooks = page::Hooks::from_js(options);
        let mode = match query.get("demo") {
            Some(kind) => Mode::Demo(DemoOptions {
                kind: if kind == "mcl" { DemoKind::Recorded } else { DemoKind::Synth },
                radius: query.number("size", 8.0, 2.0..=24.0) as i16,
                range: query.number("range", 140.0, 20.0..=1000.0),
                rate: query.number("rate", 400.0, 1.0..=100_000.0),
                still: query.has("still"),
                edit: query.has("edit"),
                cycle: query.has("cycle"),
                mesh_memory: (query.number("memory", 512.0, 0.0..=4096.0) as u64) << 20,
            }),
            None => {
                let target = match (text(options, "server"), text(options, "host")) {
                    (Some(slug), _) => play::Target::Preset(slug),
                    (None, Some(host)) => {
                        let port = Reflect::get(options, &"port".into()).ok().and_then(|p| p.as_f64());
                        let port = port.filter(|p| (1.0..=65535.0).contains(p)).unwrap_or(30000.0);
                        play::Target::Address { host, port: port as u16 }
                    }
                    (None, None) => return Err("start needs a server to join".into()),
                };
                Mode::Play(play::Join {
                    target,
                    name: text(options, "name").unwrap_or_default(),
                    password: text(options, "password").unwrap_or_default(),
                    language: text(options, "language").unwrap_or_default(),
                })
            }
        };
        Ok(Launch { mode, base, hooks })
    }
}

/// Starts the application on the canvas `#ruanti`. Returns at once; the browser calls it
/// back for every frame.
pub fn run(launch: Launch) {
    let Launch { mode, base, hooks } = launch;
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: Some(Window {
                    canvas: Some("#ruanti".into()),
                    fit_canvas_to_parent: true,
                    // The page decides key by key what the browser may keep: see `page.rs`.
                    prevent_default_event_handling: false,
                    ..default()
                }),
                ..default()
            })
            // Shaders are built in; there are no files next to them to ask the server for.
            .set(AssetPlugin { meta_check: AssetMetaCheck::Never, ..default() }),
    );
    // After the default plugins, so that Bevy's panic hook is the earlier one.
    page::report_panics(hooks.clone());
    app.insert_non_send(page::Page::new(hooks, base)).add_plugins((
        page::PagePlugin,
        render::RenderPlugin,
        input::InputPlugin,
        view::ViewPlugin,
        hud::HudPlugin,
    ));
    match mode {
        Mode::Demo(options) => app.add_plugins(demo::DemoPlugin(options)),
        Mode::Play(join) => app.add_plugins(play::PlayPlugin::new(join)),
    };
    app.run();
}
