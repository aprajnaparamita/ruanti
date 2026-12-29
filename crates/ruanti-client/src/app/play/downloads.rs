//! Files from the web servers that a game server names for its media.
//!
//! None of them may hold a player up: the game server has every file as well. So a web server
//! that falls silent or keeps failing is given up as a whole, and not asked again.
use super::core::clock;
use js_sys::{Reflect, Uint8Array};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{AbortController, AbortSignal, ReadableStreamDefaultReader, RequestInit, Response};

/// Milliseconds without news after which a web server is given up.
const PATIENCE: f64 = 15_000.0;
/// Bytes that count as news. A file that ends does too, whatever its size.
const NEWS: usize = 16 * 1024;
/// So many failures in a row, and the rest would fail as well.
const FAILURES: u32 = 20;
/// Milliseconds between two looks that count at most. After a pause of the whole computer, or
/// between the rare steps of a hidden tab, nobody knows who was silent.
const LONGEST_STEP: f64 = 5000.0;

/// Answers, by the number of the request.
type Answers = Rc<RefCell<Vec<(u64, Option<Vec<u8>>)>>>;

struct WebServer {
    /// Requests without an answer.
    open: RefCell<HashSet<u64>>,
    /// Milliseconds without news.
    silent: Cell<f64>,
    /// Bytes since the last news.
    arrived: Cell<usize>,
    failures: Cell<u32>,
    is_given_up: Cell<bool>,
    abort: Option<AbortController>,
}

#[derive(Default)]
pub struct Downloads {
    answers: Answers,
    servers: HashMap<String, Rc<WebServer>>,
    looked_at: f64,
}

impl WebServer {
    fn new() -> Self {
        WebServer {
            open: RefCell::default(),
            silent: Cell::new(0.0),
            arrived: Cell::new(0),
            failures: Cell::new(0),
            is_given_up: Cell::new(false),
            abort: AbortController::new().ok(),
        }
    }

    fn got(&self, bytes: usize) {
        let arrived = self.arrived.get() + bytes;
        if arrived >= NEWS {
            self.silent.set(0.0);
        }
        self.arrived.set(arrived % NEWS);
    }

    /// Answers everything that is open with a failure, and breaks it off.
    fn give_up(&self, answers: &Answers) {
        self.is_given_up.set(true);
        answers.borrow_mut().extend(self.open.take().into_iter().map(|id| (id, None)));
        if let Some(abort) = &self.abort {
            abort.abort();
        }
    }
}

impl Downloads {
    /// Loads `url`, which leads to a file of the web server `server`.
    pub fn start(&mut self, id: u64, server: &str, url: String) {
        let server = self.servers.entry(server.to_owned()).or_insert_with(|| Rc::new(WebServer::new()));
        if server.is_given_up.get() {
            self.answers.borrow_mut().push((id, None));
            return;
        }
        if server.open.borrow().is_empty() {
            server.silent.set(0.0);
        }
        server.open.borrow_mut().insert(id);
        let (server, answers) = (server.clone(), self.answers.clone());
        spawn_local(async move {
            let signal = server.abort.as_ref().map(AbortController::signal);
            let data = download(&url, signal.as_ref(), |bytes| server.got(bytes)).await;
            // Not if it was given up meanwhile.
            if !server.open.borrow_mut().remove(&id) {
                return;
            }
            server.silent.set(0.0);
            server.failures.set(if data.is_some() { 0 } else { server.failures.get() + 1 });
            answers.borrow_mut().push((id, data));
            if server.failures.get() >= FAILURES {
                log::info!("a media server failed {FAILURES} times in a row and is not asked again");
                server.give_up(&answers);
            }
        });
    }

    /// The answers since the last call; `None` for a failure. Call it in every step.
    pub fn take(&mut self) -> Vec<(u64, Option<Vec<u8>>)> {
        let now = clock();
        let passed = (now - self.looked_at).clamp(0.0, LONGEST_STEP);
        self.looked_at = now;
        for server in self.servers.values() {
            if server.open.borrow().is_empty() {
                continue;
            }
            server.silent.set(server.silent.get() + passed);
            if server.silent.get() > PATIENCE {
                log::info!("a media server does not answer any more and is not asked again");
                server.give_up(&self.answers);
            }
        }
        self.answers.take()
    }
}

/// `None` if it cannot be had. Tells `got` how many bytes have come each time some do.
async fn download(url: &str, signal: Option<&AbortSignal>, got: impl Fn(usize)) -> Option<Vec<u8>> {
    let window = web_sys::window()?;
    let options = RequestInit::new();
    options.set_signal(signal);
    let response = JsFuture::from(window.fetch_with_str_and_init(url, &options)).await.ok()?;
    let response: Response = response.dyn_into().ok()?;
    if !response.ok() {
        return None;
    }
    let mut data = Vec::new();
    let Some(body) = response.body() else { return Some(data) };
    let reader: ReadableStreamDefaultReader = body.get_reader().dyn_into().ok()?;
    loop {
        let part = JsFuture::from(reader.read()).await.ok()?;
        let field = |name: &str| Reflect::get(&part, &JsValue::from_str(name)).ok();
        if field("done")?.is_truthy() {
            return Some(data);
        }
        let bytes: Uint8Array = field("value")?.dyn_into().ok()?;
        let start = data.len();
        data.resize(start + bytes.length() as usize, 0);
        bytes.copy_to(&mut data[start..]);
        got(data.len() - start);
    }
}
