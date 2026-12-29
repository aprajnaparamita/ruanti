//! Relays WebSocket messages to Luanti servers as UDP datagrams, and back.
//!
//! The contract with the page is in `web/PROTOCOL.md`. The gateway does not interpret the game: it
//! only makes sure that it cannot be used for anything else than talking to public Luanti servers.

pub mod addr;
pub mod config;
pub mod door;
pub mod early;
pub mod http;
pub mod limit;
pub mod media;
pub mod relay;
pub mod stall;
pub mod target;
pub mod visitor;
