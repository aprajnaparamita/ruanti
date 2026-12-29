//! The ruanti browser client: a Bevy application that draws a Luanti world on WebGL2.
//!
//! The crate has two layers. The plain logic (coordinates, culling, buffer bookkeeping, 2D
//! tessellation, job scheduling) knows nothing about Bevy or the browser and is tested natively.
//! The application in [`app`] wires that logic to Bevy, the GPU and the page.
//!
//! See `README.md` for where the rest of the game plugs in.

pub mod camera;
pub mod coords;
pub mod gpu;
pub mod pages;
pub mod texarray;

#[cfg(feature = "visibility")]
pub mod blend;
#[cfg(feature = "visibility")]
pub mod mapmesh;
#[cfg(all(feature = "visibility", feature = "workers"))]
pub mod mapview;
#[cfg(feature = "textures")]
pub mod media;
#[cfg(feature = "game")]
pub mod gameview;

#[cfg(feature = "draw2d")]
pub mod draw2d;
#[cfg(feature = "draw2d")]
pub mod hud;
#[cfg(all(feature = "draw2d", feature = "textures"))]
pub mod itemart;
#[cfg(feature = "fonts")]
pub mod options;
#[cfg(feature = "game")]
pub mod pictures;
#[cfg(feature = "recording")]
pub mod recording;
#[cfg(feature = "workers")]
pub mod sched;
pub mod scene;
pub mod synth;
#[cfg(feature = "textures")]
pub mod textures;
#[cfg(feature = "visibility")]
pub mod visibility;
#[cfg(all(feature = "visibility", feature = "workers"))]
pub mod world;
#[cfg(all(any(feature = "workers", feature = "netlink"), target_arch = "wasm32"))]
pub mod web;

#[cfg(all(feature = "app", target_arch = "wasm32"))]
pub mod app;

/// Starts the game on the canvas `#ruanti`. `options` is described at
/// [`app::Launch::from_js`]. Call it once.
#[cfg(all(feature = "app", target_arch = "wasm32"))]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn start(options: wasm_bindgen::JsValue) -> Result<(), wasm_bindgen::JsValue> {
    app::run(app::Launch::from_js(&options)?);
    Ok(())
}
