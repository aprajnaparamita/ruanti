//! A Luanti client without graphics, sound or network.
//!
//! [`Game`] keeps everything a player can see or do. It takes the server's packets and the
//! player's [`Input`], and gives back packets to send and [`GameEvent`]s for whoever draws the
//! world, plays the sounds and shows the forms. It never reads a clock or a file and never
//! waits: caches, downloads and block decoding are requests that are answered later.
//!
//! The session (`ruanti-net`) is separate, because in the browser it lives in a worker.
//!
//! ```no_run
//! # use ruanti_game::*;
//! # let (login, mut from_server) = (Login {
//! #     protocol_version: 50, serialization_version: 29, send_interval: 0.1,
//! # }, Vec::<(u16, Vec<u8>)>::new());
//! let mut game = Game::new("sam", login, Settings::default(), Display::default());
//! loop {
//!     for (command, payload) in from_server.drain(..) {
//!         game.packet(command, &payload);
//!     }
//! #   let (now, dtime) = Default::default();
//!     let out = game.frame(now, dtime, &Input { up: 1.0, ..Default::default() });
//!     // Send out.packets, download out.http, act on out.events, draw the game's state.
//! }
//! ```
mod chat;
mod events;
mod forms;
mod game;
mod input;
mod media;
mod minimap;
mod packets;

pub use chat::{Chat, ChatLine};
pub use events::{FrameOutput, GameEvent, Progress};
pub use forms::{FormSource, Forms, OpenForm};
pub use game::{Game, Login, Phase, Stats};
pub use input::{Button, DigSettings, Display, Drop, Input, Settings};
pub use media::{
    HttpRequest, MediaCache, MediaItem, MediaKind, MediaProgress, NoCache, Sha1, checksum,
};
pub use minimap::{Minimap, kind as minimap_kind};

#[cfg(test)]
mod tests;
