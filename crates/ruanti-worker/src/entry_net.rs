//! What `net-worker.js` calls. Times are milliseconds on the clock of `performance.now()`.
//!
//! A string that is thrown out of here means that something passed in was no good. Anything else
//! is a trap: then the memory of this module can be in any state and must not be used again.
use crate::net::Driver;
use js_sys::{ArrayBuffer, Function, Uint8Array};
use std::time::Duration;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    /// The script's way to the gateway.
    pub type Wire;
    /// `datagram` is a view of this module's memory and must be copied before this returns.
    #[wasm_bindgen(method)]
    fn send(this: &Wire, datagram: &[u8]);

    #[wasm_bindgen(js_namespace = console, js_name = warn)]
    fn console_warn(text: &str);
}

/// Has the text of a panic passed to `report`. The trap that follows says only "unreachable".
#[wasm_bindgen]
pub fn net_on_panic(report: Function) {
    std::panic::set_hook(Box::new(move |info| {
        // There is nobody left to tell about a second failure.
        let _ = report.call1(&JsValue::NULL, &info.to_string().into());
    }));
}

/// Writes warnings to the browser's console.
struct Console;

impl log::Log for Console {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Warn
    }
    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            console_warn(&format!("{}: {}", record.target(), record.args()));
        }
    }
    fn flush(&self) {}
}

/// A time that makes no sense counts as the beginning of time. The driver's clock stands still
/// then, as it never runs backwards.
fn time(now: f64) -> Duration {
    Duration::try_from_secs_f64(now / 1000.0).unwrap_or_default()
}

/// One connection. See [`Driver`] for what the functions do.
#[wasm_bindgen]
pub struct NetWorker {
    driver: Driver,
    wake_at: Option<Duration>,
}

#[wasm_bindgen]
impl NetWorker {
    #[wasm_bindgen(constructor)]
    pub fn new(now: f64, login: Vec<u8>, seed: &[u8]) -> Result<NetWorker, String> {
        // Fails only if there is a logger already.
        if log::set_logger(&Console).is_ok() {
            log::set_max_level(log::LevelFilter::Warn);
        }
        let seed = seed
            .try_into()
            .map_err(|_| "the random seed must have 32 bytes")?;
        let driver = Driver::new(time(now), login, seed).map_err(|e| e.to_string())?;
        Ok(NetWorker {
            driver,
            wake_at: None,
        })
    }

    pub fn opened(&mut self, now: f64) {
        self.driver.opened(time(now));
    }

    pub fn closed(&mut self, code: u16, reason: &str) {
        self.driver.closed(code, reason);
    }

    pub fn receive(&mut self, now: f64, datagram: &[u8]) {
        self.driver.receive(time(now), datagram);
    }

    pub fn request(&mut self, now: f64, requests: &[u8]) -> Result<(), String> {
        self.driver
            .request(time(now), requests)
            .map_err(|e| e.to_string())
    }

    pub fn disconnect(&mut self, now: f64) {
        self.driver.disconnect(time(now));
    }

    /// Sends what has to be sent now, and gives the events for the page, if there are any.
    pub fn poll(&mut self, now: f64, wire: &Wire) -> Option<ArrayBuffer> {
        let output = self.driver.poll(time(now));
        for datagram in &output.datagrams {
            wire.send(datagram);
        }
        self.wake_at = output.wake_at;
        let batch = self.driver.take_batch()?;
        Some(Uint8Array::new_from_slice(&batch).buffer())
    }

    /// When to call `poll` again at the latest. Nothing if the connection is over.
    pub fn wake_at(&self) -> Option<f64> {
        self.wake_at.map(|at| at.as_secs_f64() * 1000.0)
    }
}
