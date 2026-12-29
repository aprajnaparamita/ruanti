//! What runs off the main thread, and the byte formats that cross to it.
//!
//! - [`pack`]: a block mesh in the form the renderer uploads without touching it.
//! - [`mesher`]: turns a snapshot of the map into such a mesh.
//! - [`net`]: the connection to the game server, kept alive while the page's tab is hidden.
//!
//! Built on its own with the `entry` feature this crate is the wasm module of the page's Web
//! Workers. The page also links it as a library, so that both sides share one definition of
//! the formats and the page can mesh a block on the spot when it cannot wait.

pub mod pack;

#[cfg(feature = "mesher")]
pub mod mesher;
#[cfg(feature = "net")]
pub mod net;

#[cfg(all(feature = "entry-mesh", target_arch = "wasm32"))]
mod entry_mesh;
#[cfg(all(feature = "entry-net", target_arch = "wasm32"))]
mod entry_net;
