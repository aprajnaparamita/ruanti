//! Luanti's client sound.
//!
//! [`SoundManager`] holds the rules of the reference client (sound groups, server
//! ids, fades, removal reports) and drives a [`Backend`]. On wasm32 [`WebAudio`]
//! is that backend. Positions given to the manager are in BS space; everything it
//! hands to the backend is in nodes, still left-handed.

mod cache;
mod decode;
mod maker;
mod manager;
mod mix;
#[cfg(target_arch = "wasm32")]
mod web;

pub use cache::LruBudget;
pub use decode::{DecodeError, Decoded, Decoder, MAX_DECODED_SAMPLES};
pub use maker::{SoundMaker, dig_punch_sound};
pub use manager::{Backend, Listener, MAX_VOICES, SoundManager, VoiceId, VoiceStart, Volume};
pub use mix::{Mix, mix, start_offset, swap_handedness};
#[cfg(target_arch = "wasm32")]
pub use web::{DEFAULT_CACHE_BYTES, WebAudio};
