//! Meshing in Web Workers: the page's end. The other end is `web/src-page/js/mesh-worker.js`,
//! which also describes the messages.
//!
//! Meshes arrive between two frames. The handlers of the browser's events only take them in;
//! everything else happens when the game calls the pool.
pub use crate::sched::MeshResult;
use js_sys::{Array, ArrayBuffer, Object, Uint8Array};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use web_sys::{ErrorEvent, Event, MessageEvent, Worker, WorkerOptions, WorkerType};

/// Jobs that a worker may have at a time. It gets new ones once per frame, so with only one it
/// would sit idle for most of the frame.
const JOBS_PER_WORKER: usize = 8;

/// Failed attempts in a row after which a worker is given up.
const MAX_FAILURES: u32 = 3;

struct Job {
    ticket: u64,
    /// Kept for another worker, in case the one that has it dies.
    input: Vec<u8>,
}

#[wasm_bindgen]
extern "C" {
    /// A message to a worker: the configuration, or a job.
    #[wasm_bindgen(extends = Object)]
    type ToWorker;
    #[wasm_bindgen(method, setter)]
    fn set_config(this: &ToWorker, bytes: &ArrayBuffer);
    #[wasm_bindgen(method, setter)]
    fn set_ticket(this: &ToWorker, ticket: u64);
    #[wasm_bindgen(method, setter)]
    fn set_input(this: &ToWorker, bytes: &ArrayBuffer);

    /// A message from a worker: what came of a job, or news about the worker itself.
    #[wasm_bindgen(extends = Object)]
    type FromWorker;
    #[wasm_bindgen(method, getter)]
    fn ticket(this: &FromWorker) -> Option<u64>;
    #[wasm_bindgen(method, getter)]
    fn mesh(this: &FromWorker) -> Option<ArrayBuffer>;
    #[wasm_bindgen(method, getter)]
    fn error(this: &FromWorker) -> Option<String>;
    #[wasm_bindgen(method, getter)]
    fn fatal(this: &FromWorker) -> Option<String>;
}

type Results = Rc<RefCell<Vec<MeshResult>>>;

/// What is known about a running worker. Its event handlers write this too.
#[derive(Default)]
struct State {
    /// Sent and not answered yet, in the order in which the worker takes them.
    jobs: VecDeque<Job>,
    /// The worker has taken the last configuration.
    ready: bool,
    /// Why the worker cannot go on.
    dead: Option<String>,
}

/// A running worker. Dropping it stops the worker.
struct Thread {
    worker: Worker,
    state: Rc<RefCell<State>>,
    results: Results,
    _on_message: Closure<dyn FnMut(MessageEvent)>,
    _on_error: Closure<dyn FnMut(Event)>,
}

impl Thread {
    fn start(
        script: &str,
        config: Option<&ArrayBuffer>,
        results: &Results,
    ) -> Result<Self, JsValue> {
        let options = WorkerOptions::new();
        options.set_type(WorkerType::Module);
        // For the browser's developer tools.
        options.set_name("mesh");
        let worker = Worker::new_with_options(script, &options)?;
        let state: Rc<RefCell<State>> = Rc::default();

        let (shared, arrived) = (state.clone(), results.clone());
        let on_message = Closure::new(move |event: MessageEvent| {
            let message: FromWorker = event.data().unchecked_into();
            let state = &mut *shared.borrow_mut();
            let Some(ticket) = message.ticket() else {
                match message.fatal() {
                    Some(reason) => state.dead = Some(reason),
                    None => state.ready = true,
                }
                return;
            };
            let result = match message.mesh() {
                // The buffer itself has changed hands. This is the only copy on our side.
                Some(mesh) => Ok(Uint8Array::new(&mesh).to_vec()),
                None => Err(message.error().unwrap_or_default()),
            };
            state.jobs.retain(|job| job.ticket != ticket);
            arrived.borrow_mut().push(MeshResult { ticket, result });
        });
        worker.set_onmessage(Some(on_message.as_ref().unchecked_ref()));

        // The script itself reports what goes wrong in the module. This is for a script that
        // does not load, for which browsers give no text, and for the unforeseen.
        let shared = state.clone();
        let on_error = Closure::new(move |event: Event| {
            // Otherwise the error goes on to the page's own handler, as if the game had crashed.
            event.prevent_default();
            let text = event.dyn_ref().map(ErrorEvent::message);
            let text = text.filter(|t| !t.is_empty());
            let text = text.unwrap_or_else(|| "the script did not load".into());
            shared.borrow_mut().dead.get_or_insert(text);
        });
        let handler = Some(on_error.as_ref().unchecked_ref());
        worker.set_onerror(handler);
        worker.set_onmessageerror(handler);

        let thread = Thread {
            worker,
            state,
            results: results.clone(),
            _on_message: on_message,
            _on_error: on_error,
        };
        if let Some(config) = config {
            thread.configure(config);
        }
        Ok(thread)
    }

    /// Sends a copy, as other workers need the configuration too.
    fn configure(&self, config: &ArrayBuffer) {
        let message: ToWorker = Object::new().unchecked_into();
        message.set_config(config);
        let sent = self.worker.post_message(&message);
        let state = &mut *self.state.borrow_mut();
        state.ready = false;
        if let Err(e) = sent {
            state.dead = Some(describe(&e));
        }
    }

    fn submit(&self, job: Job) {
        let buffer = Uint8Array::new_from_slice(&job.input).buffer();
        let message: ToWorker = Object::new().unchecked_into();
        message.set_ticket(job.ticket);
        message.set_input(&buffer);
        let transfer = Array::of1(&buffer);
        match self.worker.post_message_with_transfer(&message, &transfer) {
            Ok(()) => self.state.borrow_mut().jobs.push_back(job),
            Err(e) => self.results.borrow_mut().push(MeshResult {
                ticket: job.ticket,
                result: Err(describe(&e)),
            }),
        }
    }

    /// Jobs that it can take now.
    fn room(&self) -> usize {
        let state = self.state.borrow();
        match state.dead {
            Some(_) => 0,
            None => JOBS_PER_WORKER.saturating_sub(state.jobs.len()),
        }
    }
}

impl Drop for Thread {
    fn drop(&mut self) {
        // Messages may be on their way already, and the handlers are about to go.
        self.worker.set_onmessage(None);
        self.worker.set_onerror(None);
        self.worker.set_onmessageerror(None);
        self.worker.terminate();
    }
}

fn describe(error: &JsValue) -> String {
    match error.dyn_ref::<js_sys::Error>() {
        Some(e) => e.to_string().into(),
        None => format!("{error:?}"),
    }
}

/// The place of one worker.
#[derive(Default)]
struct Slot {
    thread: Option<Thread>,
    /// How many workers in a row died before they were ready.
    failures: u32,
    /// Calls of `drain` until the next attempt.
    wait: u32,
}

impl Slot {
    fn failed(&mut self) {
        self.failures += 1;
        // About half a second, then two: the network may have had a hiccup.
        self.wait = 30 * 4u32.pow(self.failures - 1);
    }
}

/// Web Workers that mesh blocks. Dropping the pool stops them, and jobs that are on their way
/// are lost: start with a new queue then, too.
pub struct MeshPool {
    script: String,
    config: Option<ArrayBuffer>,
    slots: Vec<Slot>,
    /// Jobs for the next worker that has room.
    waiting: VecDeque<Job>,
    results: Results,
    /// What kept the last worker that failed from getting ready.
    failure: String,
}

impl MeshPool {
    /// Starts `workers` workers, at least one. `base` is the address of the folder with the
    /// scripts, ending in a slash.
    pub fn new(base: &str, workers: usize) -> Result<Self, JsValue> {
        let script = format!("{base}mesh-worker.js");
        let results = Results::default();
        let start = |_| {
            Thread::start(&script, None, &results).map(|thread| Slot {
                thread: Some(thread),
                ..Default::default()
            })
        };
        Ok(MeshPool {
            slots: (0..workers.max(1)).map(start).collect::<Result<_, _>>()?,
            script,
            config: None,
            waiting: VecDeque::new(),
            results,
            failure: String::new(),
        })
    }

    /// Tells every worker how to mesh, with the bytes of `Mesher::config_bytes`. This holds for
    /// the jobs submitted from now on. Jobs submitted before the first call wait for it.
    pub fn configure(&mut self, config: &[u8]) {
        let config = Uint8Array::new_from_slice(config).buffer();
        for slot in &mut self.slots {
            match &slot.thread {
                Some(thread) => thread.configure(&config),
                // The old configuration may be what kept it from starting.
                None => *slot = Slot::default(),
            }
        }
        self.config = Some(config);
    }

    /// How many jobs can be submitted right now.
    pub fn idle(&self) -> usize {
        let room: usize = self.threads().map(Thread::room).sum();
        room.saturating_sub(self.waiting.len())
    }

    /// Hands a job to a worker; false when they all have enough. Every job that is taken gives
    /// one result. `input` is `MeshInput::to_bytes`.
    pub fn submit(&mut self, ticket: u64, input: &[u8]) -> bool {
        let taken = self.idle() > 0;
        if taken {
            self.waiting.push_back(Job {
                ticket,
                input: input.to_vec(),
            });
            self.send();
        }
        taken
    }

    /// Results that have arrived, in order of arrival. Call this in every frame, as it also
    /// replaces workers that died.
    pub fn drain(&mut self, out: &mut Vec<MeshResult>) {
        for slot in &mut self.slots {
            if let Some(thread) = slot.thread.take_if(|t| t.state.borrow().dead.is_some()) {
                let mut state = thread.state.take();
                let reason = state.dead.unwrap_or_default();
                log::warn!("a meshing worker died: {reason}");
                if state.ready {
                    slot.failures = 0;
                    // The block it was working on must not kill the next worker as well.
                    if let Some(Job { ticket, .. }) = state.jobs.pop_front() {
                        let result = Err(reason);
                        self.results
                            .borrow_mut()
                            .push(MeshResult { ticket, result });
                    }
                } else {
                    slot.failed();
                    self.failure = reason;
                }
                self.waiting.append(&mut state.jobs);
            }
            if slot.thread.is_some() || slot.failures >= MAX_FAILURES {
                continue;
            }
            if slot.wait > 0 {
                slot.wait -= 1;
                continue;
            }
            match Thread::start(&self.script, self.config.as_ref(), &self.results) {
                Ok(thread) => slot.thread = Some(thread),
                Err(e) => {
                    slot.failed();
                    self.failure = describe(&e);
                }
            }
        }
        self.send();
        out.append(&mut self.results.borrow_mut());
        if self.broken().is_some() {
            out.extend(self.waiting.drain(..).map(|job| MeshResult {
                ticket: job.ticket,
                result: Err(self.failure.clone()),
            }));
        }
    }

    /// Set when no worker could be started in several attempts. Nothing can be submitted any
    /// more, so the page has to mesh by itself or give up. A new configuration starts over.
    pub fn broken(&self) -> Option<&str> {
        let given_up = |s: &Slot| s.failures >= MAX_FAILURES;
        self.slots.iter().all(given_up).then_some(&*self.failure)
    }

    fn threads(&self) -> impl Iterator<Item = &Thread> {
        self.slots.iter().filter_map(|s| s.thread.as_ref())
    }

    /// Sends waiting jobs to the workers that have the most room, preferably running ones.
    fn send(&mut self) {
        while let Some(job) = self.waiting.pop_front() {
            let best = self
                .threads()
                .filter(|t| t.room() > 0)
                .max_by_key(|t| (t.state.borrow().ready, t.room()));
            match best {
                Some(thread) => thread.submit(job),
                None => return self.waiting.push_front(job),
            }
        }
    }
}

#[cfg(feature = "selftest")]
#[path = "selftest_mesh.rs"]
mod selftest;
