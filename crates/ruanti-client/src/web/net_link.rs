//! The page's end of the connection to the game server.
//!
//! The connection itself lives in a Web Worker: `net-worker.js`, which runs
//! `ruanti_worker::net`. There it goes on while the tab is hidden, when the page gets no
//! animation frames and hardly any timers.
use js_sys::{Array, ArrayBuffer, Date, Object, Reflect, Uint8Array};
use ruanti_worker::net::{Requests, read_events, wipe};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use web_sys::{Event, MessageEvent, Window, Worker, WorkerOptions, WorkerType};

pub use ruanti_worker::net::{
    Bytes, Cause, DenyCode, EndKind, Ended, Login, LoginInfo, LoginMode, NetEvent, PackedBlock,
    Retry, Stats, Target,
};

/// Milliseconds from leaving a server to joining one again.
///
/// Luanti (seen in 5.14.0 and 5.17.0) removes players who have left only twice a second. Those who
/// are back before that exist twice for a moment, its own scripts fail on it, and the whole server
/// shuts down. Loading the page again is quick enough for that.
const REJOIN_PAUSE: f64 = 1500.0;

/// Milliseconds the worker may take to load and start. It keeps all other time limits itself. A
/// request to a gateway that has gone silent can take minutes to fail.
const START_TIMEOUT: i32 = 30_000;

/// Where the time of leaving is kept: in the browser's storage, as the next page has to know it.
const LEFT_AT: &str = "ruanti-left-at";

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch, js_namespace = localStorage, js_name = getItem)]
    fn stored(key: &str) -> Result<Option<String>, JsValue>;
    #[wasm_bindgen(catch, js_namespace = localStorage, js_name = setItem)]
    fn store(key: &str, value: &str) -> Result<(), JsValue>;
}

/// A connection to a game server, from the first attempt to the end. For another attempt, make
/// another one.
///
/// Dropping it leaves the server.
pub struct NetLink {
    shared: Rc<Shared>,
    /// The end has been reported.
    over: bool,
    // Held for as long as the browser may call them.
    on_page_hide: Closure<dyn FnMut()>,
    on_message: Closure<dyn FnMut(MessageEvent)>,
    on_error: Closure<dyn FnMut(Event)>,
}

/// What the browser's callbacks need.
struct Shared {
    window: Window,
    worker: Worker,
    /// Messages from the worker: buffers of events, or a text that says why it broke, or null if
    /// it could not be loaded. They stay outside of our own memory, which could not shrink again
    /// after a long time in a hidden tab.
    inbox: RefCell<Vec<JsValue>>,
    /// The worker has said something. Its first message, an empty buffer, says that it runs.
    is_running: Cell<bool>,
    requests: RefCell<Requests>,
    is_flush_queued: Cell<bool>,
    /// Called when something has arrived.
    on_arrival: RefCell<Option<Box<dyn Fn()>>>,
    /// The player may be on the server.
    has_joined: Cell<bool>,
}

impl NetLink {
    /// Starts connecting and reports everything after that, failures included, as events. `base` is
    /// the address of the folder with the scripts, ending in a slash.
    ///
    /// If this browser has left a server just now, it waits a moment first (`REJOIN_PAUSE`).
    pub fn connect(base: &str, target: &Target, login: Login) -> Result<Self, JsValue> {
        let window = web_sys::window().ok_or("there is no window")?;
        let url = target.url(&window.location().origin()?);
        let options = WorkerOptions::new();
        options.set_type(WorkerType::Module);
        options.set_name("ruanti-net");
        let worker = Worker::new_with_options(&format!("{base}net-worker.js"), &options)?;
        let shared = Rc::new(Shared {
            window,
            worker,
            inbox: RefCell::default(),
            is_running: Cell::new(false),
            requests: RefCell::default(),
            is_flush_queued: Cell::new(false),
            on_arrival: RefCell::default(),
            has_joined: Cell::new(false),
        });

        let inbox = shared.clone();
        let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            inbox.is_running.set(true);
            inbox.arrived(event.data());
        });
        let inbox = shared.clone();
        let on_error = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            // Only an exception has a message. Without one, the script could not be loaded.
            let text = Reflect::get(&event, &"message".into())
                .ok()
                .and_then(|m| m.as_string());
            let message = text.map_or(JsValue::NULL, JsValue::from);
            inbox.arrived(message);
        });
        let leaving = shared.clone();
        let link = NetLink {
            shared,
            over: false,
            on_page_hide: Closure::new(move || leaving.disconnect()),
            on_message,
            on_error,
        };

        let Shared { window, worker, .. } = &*link.shared;
        worker.set_onmessage(Some(link.on_message.as_ref().unchecked_ref()));
        worker.set_onerror(Some(link.on_error.as_ref().unchecked_ref()));
        let on_page_hide = link.on_page_hide.as_ref().unchecked_ref();
        window.add_event_listener_with_callback("pagehide", on_page_hide)?;

        let starting = link.shared.clone();
        let give_up = Closure::once_into_js(move || {
            if !starting.is_running.get() {
                starting.arrived(JsValue::NULL);
            }
        });
        window.set_timeout_with_callback_and_timeout_and_arguments_0(give_up.unchecked_ref(), START_TIMEOUT)?;

        let mut login = login.into_bytes();
        let buffer = Uint8Array::new_from_slice(&login).buffer();
        wipe(&mut login);
        let hello = Object::new();
        Reflect::set(&hello, &"url".into(), &url.into())?;
        Reflect::set(&hello, &"login".into(), &buffer)?;
        Reflect::set(&hello, &"wait".into(), &rejoin_wait().into())?;
        // Handed over, so that the page has no copy of the password left.
        worker.post_message_with_transfer(&hello, &Array::of1(&buffer))?;
        Ok(link)
    }

    /// Has `tell` called whenever something has arrived, at least once a second, even while the
    /// tab is hidden and gets no frames. It may call [`drain`](Self::drain) and
    /// [`send`](Self::send), but must not drop the link.
    pub fn on_arrival(&self, tell: impl Fn() + 'static) {
        *self.shared.on_arrival.borrow_mut() = Some(Box::new(tell));
    }

    /// Queues a command for the server. `payload` starts after the command number. It leaves
    /// when the code that is running now is done. Before [`NetEvent::LoggedIn`] and after
    /// [`NetEvent::Ended`] nothing can be sent, and commands are dropped.
    pub fn send(&self, command: u16, payload: &[u8]) {
        self.shared.requests.borrow_mut().command(command, payload);
        self.shared.flush_soon();
    }

    /// Whether the worker has been loaded and tries to connect.
    pub fn is_running(&self) -> bool {
        self.shared.is_running.get()
    }

    /// Asks the server for another password. [`NetEvent::PasswordChange`] is the answer.
    pub fn change_password(&self, old: &str, new: &str) {
        self.shared.requests.borrow_mut().change_password(old, new);
        self.shared.flush_soon();
    }

    /// Adds the events that have arrived since the last call to `out`, in order.
    ///
    /// They wait here until they are asked for. A page that is hidden for hours should ask from a
    /// timer now and then, or they take up more and more memory.
    pub fn drain(&mut self, out: &mut Vec<NetEvent>) {
        for message in self.shared.inbox.take() {
            if self.over {
                return;
            }
            let first = out.len();
            let result = match message.dyn_ref::<ArrayBuffer>() {
                Some(buffer) => read_events(Uint8Array::new(buffer).to_vec(), out)
                    .map_err(|error| Ended::broken(&error.to_string())),
                None => Err(message
                    .as_string()
                    .map_or_else(Ended::unreachable, |what| Ended::broken(&what))),
            };
            if let Err(ended) = result {
                out.push(NetEvent::Ended(ended));
                self.disconnect();
            }
            for event in &out[first..] {
                match event {
                    NetEvent::LoggedIn(_) => self.shared.has_joined.set(true),
                    NetEvent::Ended(_) => {
                        self.over = true;
                        self.shared.note_leaving();
                        self.shared.has_joined.set(false);
                    }
                    _ => {}
                }
            }
        }
    }

    /// Tells the server goodbye and closes the connection. [`NetEvent::Ended`] follows. Leaving
    /// the page does this too.
    pub fn disconnect(&self) {
        self.shared.disconnect();
    }
}

impl Drop for NetLink {
    fn drop(&mut self) {
        let Shared { window, worker, .. } = &*self.shared;
        worker.set_onmessage(None);
        worker.set_onerror(None);
        // It may hold what holds this.
        self.shared.on_arrival.take();
        let on_page_hide = self.on_page_hide.as_ref().unchecked_ref();
        let _ = window.remove_event_listener_with_callback("pagehide", on_page_hide);
        // The worker ends itself when it is done with this.
        self.disconnect();
    }
}

impl Shared {
    fn arrived(&self, message: JsValue) {
        self.inbox.borrow_mut().push(message);
        if let Some(tell) = &*self.on_arrival.borrow() {
            tell();
        }
    }

    /// Sends the requests of a whole frame as one message, after the frame.
    fn flush_soon(self: &Rc<Self>) {
        if self.is_flush_queued.replace(true) {
            return;
        }
        let shared = self.clone();
        let flush = Closure::once_into_js(move || {
            shared.is_flush_queued.set(false);
            shared.flush();
        });
        self.window.queue_microtask(flush.unchecked_ref());
    }

    fn flush(&self) {
        let mut requests = self.requests.borrow_mut();
        if requests.is_empty() {
            return;
        }
        let buffer = Uint8Array::new_from_slice(requests.as_bytes()).buffer();
        requests.clear();
        if let Err(error) = self
            .worker
            .post_message_with_transfer(&buffer, &Array::of1(&buffer))
        {
            log::error!("cannot send to the network worker: {error:?}");
        }
    }

    /// See [`REJOIN_PAUSE`].
    fn note_leaving(&self) {
        if self.has_joined.get() {
            // Without storage, `rejoin_wait` always waits.
            let _ = store(LEFT_AT, &Date::now().to_string());
        }
    }

    fn disconnect(&self) {
        self.note_leaving();
        // What was asked for before this, such as a last chat message, still goes out.
        self.flush();
        if let Err(error) = self.worker.post_message(&"disconnect".into()) {
            log::error!("cannot stop the network worker: {error:?}");
        }
    }
}

/// Whether this browser has left a server so short a time ago that the server may still count the
/// player as present: it takes half a minute to give up on a connection that broke.
pub fn left_recently() -> bool {
    stored(LEFT_AT).map_or(true, |left_at| {
        let left_at = left_at.and_then(|at| at.parse().ok()).unwrap_or(0.0);
        (0.0..60_000.0).contains(&(Date::now() - left_at))
    })
}

/// How many milliseconds are left of [`REJOIN_PAUSE`].
fn rejoin_wait() -> f64 {
    match stored(LEFT_AT) {
        Ok(left_at) => {
            let left_at = left_at.and_then(|at| at.parse().ok()).unwrap_or(0.0);
            // The upper limit is for a clock that was set back.
            (left_at + REJOIN_PAUSE - Date::now()).clamp(0.0, REJOIN_PAUSE)
        }
        // The browser does not let us store anything, so nobody knows.
        Err(_) => REJOIN_PAUSE,
    }
}

#[cfg(feature = "selftest")]
#[path = "selftest_net.rs"]
mod selftest;
