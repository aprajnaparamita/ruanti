use thiserror::Error;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Error {
    /// Newer servers may send commands we do not know. Log it and carry on.
    #[error("unknown command {0:#04x}")]
    UnknownCommand(u16),
    #[error("data ended too early")]
    Truncated,
    #[error("unsupported {what} version {version}")]
    Unsupported { what: &'static str, version: u8 },
    #[error("{0}")]
    Invalid(&'static str),
    #[error("decompression failed: {0}")]
    Decompress(String),
    #[error("{0} is larger than allowed")]
    TooLarge(&'static str),
}
