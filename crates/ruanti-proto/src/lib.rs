//! The contents of Luanti packets, for protocol versions 37 to 53.
//!
//! [`ToClient::parse`] reads everything a server sends, [`ToServer::build`] writes everything a
//! client sends. Payloads start after the command number; getting them across the network is
//! someone else's job.
//!
//! Fields that servers of some age leave out get the value the reference client assumes. Bytes
//! at the end that we do not know are ignored, because that is how the protocol grows; the log
//! mentions them at trace level.
//!
//! Servers are not trusted: bad data gives an [`Error`], and memory use stays in proportion to
//! what was sent, up to a fixed limit for compressed data.

mod block;
mod compress;
mod error;
mod item;
mod json;
mod nodedef;
mod object;
mod particle;
mod read;
mod toclient;
mod toserver;

pub use block::{SER_VERSION_MAX, SER_VERSION_MIN, parse_block, parse_node_metas};
pub use error::{Error, Result};
pub use item::{
    InventoryUpdate, ListUpdate, item_string, normalize_stack, parse_item_def, parse_item_defs,
    parse_item_string, tool_capabilities_override, wear_bar_override,
};
pub use nodedef::{parse_node_def, parse_node_defs};
pub use object::{ObjectInit, ObjectMessage, TrackId};
pub use particle::{parse_particle, parse_particle_spawner};
pub use read::Reader;
pub use toclient::*;
pub use toserver::*;

pub const PROTOCOL_VERSION_MIN: u16 = 37;
pub const PROTOCOL_VERSION_MAX: u16 = 53;
