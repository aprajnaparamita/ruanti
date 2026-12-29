// Each test program is compiled with its own copy of this file and uses only a part of it.
#![allow(dead_code)]

use ruanti_proto::{Error, ToClient, parse_block};
use std::path::Path;
use std::sync::{Mutex, Once};

/// A recording made by `examples/capture.rs`.
pub struct Recording {
    pub protocol: u16,
    pub ser_version: u8,
    pub packets: Vec<(u16, Vec<u8>)>,
}

impl Recording {
    /// Reads a recording, which may be packed with zlib.
    pub fn load(path: &Path) -> Self {
        let mut data = std::fs::read(path).unwrap();
        if data[0] == 0x78 {
            data = miniz_oxide::inflate::decompress_to_vec_zlib(&data).unwrap();
        }
        let protocol = u16::from_be_bytes([data[0], data[1]]);
        let mut packets = Vec::new();
        let mut rest = &data[3..];
        while let Some((head, tail)) = rest.split_first_chunk::<6>() {
            let command = u16::from_be_bytes([head[0], head[1]]);
            let len = u32::from_be_bytes([head[2], head[3], head[4], head[5]]);
            let (payload, tail) = tail.split_at(len as usize);
            packets.push((command, payload.to_vec()));
            rest = tail;
        }
        Recording { protocol, ser_version: data[2], packets }
    }

    /// Everything of a kind, parsed.
    pub fn all<T>(&self, pick: impl Fn(ToClient) -> Option<T>) -> Vec<T> {
        let parse = |(c, p): &(u16, Vec<u8>)| ToClient::parse(*c, p, self.protocol).unwrap();
        self.packets.iter().map(parse).filter_map(pick).collect()
    }
}

/// Parses a packet together with the map block that may be in it.
pub fn parse_deep(command: u16, payload: &[u8], protocol: u16, ser: u8) -> Result<(), Error> {
    if let ToClient::BlockData { data, .. } = ToClient::parse(command, payload, protocol)? {
        parse_block(&data, ser)?;
    }
    Ok(())
}

static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Collect;
impl log::Log for Collect {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.target().starts_with("ruanti_proto")
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            LOG.lock().unwrap().push(r.args().to_string());
        }
    }
    fn flush(&self) {}
}

/// Runs `f` and returns what the crate logged: unread bytes and things it skipped.
/// Only for test programs with a single test, as the log is shared by all threads.
pub fn logged(f: impl FnOnce()) -> Vec<String> {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        log::set_logger(&Collect).unwrap();
        log::set_max_level(log::LevelFilter::Trace);
    });
    LOG.lock().unwrap().clear();
    f();
    std::mem::take(&mut LOG.lock().unwrap())
}
