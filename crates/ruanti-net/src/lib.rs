//! Everything between raw UDP datagrams and whole Luanti command packets.
//!
//! - [`transport`]: the reliable transport.
//! - [`srp`]: password authentication.
//! - [`session`]: logging in, on top of both. This is what a client uses.
//! - [`command`]: command numbers, and the channel each client command belongs to.
//!
//! Nothing here does I/O, reads a clock or makes random numbers. All of that is passed in, so
//! that the crate works the same in a browser, in a native program and in a test.

pub mod command;
pub mod session;
pub mod srp;
pub mod transport;

pub use session::{Session, SessionConfig, SessionEvent};
pub use transport::Connection;
