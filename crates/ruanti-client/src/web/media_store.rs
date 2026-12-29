//! Media files kept in the browser between visits, by SHA-1, in IndexedDB.
//!
//! Everything about it may fail: private windows have no storage or forget it, disks fill up,
//! and the browser may throw it all away at any time. Then files count as missing and come from
//! the server again. What is read is checked by `ruanti-game`, which knows the checksums.
//!
//! IndexedDB and not the Cache API, because that one only exists on `https:` pages.
use js_sys::{Promise, Uint8Array};
use ruanti_game::{MediaCache, Sha1};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::fmt::Write;
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    Event, IdbDatabase, IdbObjectStore, IdbOpenDbRequest, IdbRequest, IdbTransaction, IdbTransactionMode,
};

const DATABASE: &str = "ruanti-media";
const FILES: &str = "files";

/// Bytes of files handed to the game per step. Checking and unpacking them takes time, and the
/// page has to stay alive.
const BYTES_PER_STEP: usize = 1 << 20;
/// Bytes of files written per transaction.
const BYTES_PER_WRITE: usize = 4 << 20;
/// Milliseconds without an answer after which the storage counts as broken. Browsers have been
/// seen to never answer.
const PATIENCE: f64 = 5000.0;

/// What passes between the game's side and the browser's side.
#[derive(Default)]
struct Queues {
    lookups: Vec<Sha1>,
    /// Files asked for from the browser and not answered yet.
    asked: VecDeque<Sha1>,
    answers: VecDeque<(Sha1, Option<Vec<u8>>)>,
    writes: Vec<(Sha1, Vec<u8>)>,
    /// What may still be handed out in this step.
    allowance: usize,
}

/// The end that goes into the game.
pub struct Cache(Arc<Mutex<Queues>>);

fn lock(queues: &Mutex<Queues>) -> MutexGuard<'_, Queues> {
    queues.lock().unwrap_or_else(|e| e.into_inner())
}

impl MediaCache for Cache {
    fn lookup(&mut self, files: &[Sha1]) {
        lock(&self.0).lookups.extend(files);
    }

    fn poll(&mut self) -> Option<(Sha1, Option<Vec<u8>>)> {
        let mut queues = lock(&self.0);
        if queues.allowance == 0 {
            return None;
        }
        let answer = queues.answers.pop_front()?;
        let size = answer.1.as_ref().map_or(0, Vec::len);
        queues.allowance = queues.allowance.saturating_sub(size);
        Some(answer)
    }

    fn store(&mut self, sha1: &Sha1, data: &[u8]) {
        lock(&self.0).writes.push((*sha1, data.to_vec()));
    }
}

enum Database {
    Unopened,
    Opening,
    Open(IdbDatabase),
    /// Not to be had. Nothing is kept.
    Missing,
}

/// The end that talks to the browser. Call [`MediaStore::step`] now and then.
pub struct MediaStore {
    queues: Arc<Mutex<Queues>>,
    database: Rc<RefCell<Database>>,
    /// A write is under way.
    writing: Rc<RefCell<bool>>,
    /// Writing failed; it is not tried again.
    full: Rc<RefCell<bool>>,
    /// Time and number of unanswered files when that number last changed.
    progress: (f64, usize),
}

fn key(sha1: &Sha1) -> JsValue {
    let mut hex = String::with_capacity(40);
    for byte in sha1 {
        let _ = write!(hex, "{byte:02x}");
    }
    hex.into()
}

/// A promise that `start` settles through the two functions it gets.
fn promise(mut start: impl FnMut(js_sys::Function, js_sys::Function)) -> JsFuture {
    Promise::new(&mut |resolve, reject| start(resolve, reject)).into()
}

async fn open() -> Result<IdbDatabase, JsValue> {
    let window = web_sys::window().ok_or("there is no window")?;
    let factory = window.indexed_db()?.ok_or("this window has no storage")?;
    let request: IdbOpenDbRequest = factory.open_with_u32(DATABASE, 1)?;
    let upgraded = request.clone();
    let on_upgrade = Closure::<dyn FnMut(Event)>::new(move |_| {
        if let Ok(database) = upgraded.result().and_then(|r| r.dyn_into::<IdbDatabase>()) {
            let _ = database.create_object_store(FILES);
        }
    });
    request.set_onupgradeneeded(Some(on_upgrade.as_ref().unchecked_ref()));
    let done = promise(|resolve, reject| {
        request.set_onsuccess(Some(&resolve));
        request.set_onerror(Some(&reject));
    });
    done.await?;
    request.result()?.dyn_into()
}

/// Resolves when the transaction is over, and fails if it was undone.
fn finished(transaction: &IdbTransaction) -> JsFuture {
    promise(|resolve, reject| {
        transaction.set_oncomplete(Some(&resolve));
        transaction.set_onabort(Some(&reject));
    })
}

fn store_of(
    database: &IdbDatabase,
    mode: IdbTransactionMode,
) -> Result<(IdbTransaction, IdbObjectStore), JsValue> {
    let transaction = database.transaction_with_str_and_mode(FILES, mode)?;
    let store = transaction.object_store(FILES)?;
    Ok((transaction, store))
}

async fn read(database: IdbDatabase, queues: Arc<Mutex<Queues>>, files: Vec<Sha1>) -> Result<(), JsValue> {
    let (transaction, store) = store_of(&database, IdbTransactionMode::Readonly)?;
    // The requests of a transaction are answered in the order they were made.
    let mut order: VecDeque<Sha1> = files.iter().copied().collect();
    let on_answer = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
        let Some(sha1) = order.pop_front() else { return };
        let request = event.target().and_then(|t| t.dyn_into::<IdbRequest>().ok());
        let value = request.and_then(|r| r.result().ok());
        let data = value.and_then(|v| v.dyn_into::<Uint8Array>().ok()).map(|v| v.to_vec());
        let mut queues = lock(&queues);
        // The game has given up on those that are not in the list any more.
        if let Some(i) = queues.asked.iter().position(|s| *s == sha1) {
            queues.asked.remove(i);
            queues.answers.push_back((sha1, data));
        }
    });
    for sha1 in &files {
        let request = store.get(&key(sha1))?;
        request.set_onsuccess(Some(on_answer.as_ref().unchecked_ref()));
        request.set_onerror(Some(on_answer.as_ref().unchecked_ref()));
    }
    finished(&transaction).await.map(|_| ())
}

async fn write(database: &IdbDatabase, files: Vec<(Sha1, Vec<u8>)>) -> Result<(), JsValue> {
    let (transaction, store) = store_of(database, IdbTransactionMode::Readwrite)?;
    let done = finished(&transaction);
    for (sha1, data) in files {
        store.put_with_key(&Uint8Array::from(&data[..]), &key(&sha1))?;
    }
    done.await.map(|_| ())
}

async fn clear(database: &IdbDatabase) -> Result<(), JsValue> {
    let (transaction, store) = store_of(database, IdbTransactionMode::Readwrite)?;
    store.clear()?;
    finished(&transaction).await.map(|_| ())
}

impl Default for MediaStore {
    fn default() -> Self {
        MediaStore {
            queues: Arc::default(),
            database: Rc::new(RefCell::new(Database::Unopened)),
            writing: Rc::default(),
            full: Rc::default(),
            progress: (0.0, 0),
        }
    }
}

impl MediaStore {
    pub fn cache(&self) -> Cache {
        Cache(self.queues.clone())
    }

    /// Passes questions and files on to the browser. `now` is in milliseconds.
    pub fn step(&mut self, now: f64) {
        let mut queues = lock(&self.queues);
        queues.allowance = BYTES_PER_STEP;
        if queues.lookups.is_empty() && queues.asked.is_empty() && queues.writes.is_empty() {
            self.progress.0 = now;
            return;
        }
        let open_now = match &*self.database.borrow() {
            Database::Open(database) => Some(database.clone()),
            Database::Missing => {
                queues.writes.clear();
                let nothing = std::mem::take(&mut queues.lookups);
                queues.answers.extend(nothing.into_iter().map(|sha1| (sha1, None)));
                return;
            }
            Database::Unopened | Database::Opening => None,
        };

        // Answers that do not come must not stop the player from joining.
        let open_questions = queues.lookups.len() + queues.asked.len();
        if open_questions != self.progress.1 || open_questions == 0 {
            self.progress = (now, open_questions);
        } else if now - self.progress.0 > PATIENCE {
            log::warn!("the browser's storage does not answer; media will be downloaded");
            *self.database.borrow_mut() = Database::Missing;
            let mut nothing: Vec<Sha1> = queues.asked.drain(..).collect();
            nothing.append(&mut queues.lookups);
            queues.answers.extend(nothing.into_iter().map(|sha1| (sha1, None)));
            return;
        }

        let Some(database) = open_now else {
            if matches!(*self.database.borrow(), Database::Unopened) {
                *self.database.borrow_mut() = Database::Opening;
                let slot = self.database.clone();
                spawn_local(async move {
                    let result = open().await;
                    // It may have been given up meanwhile.
                    if matches!(*slot.borrow(), Database::Opening) {
                        *slot.borrow_mut() = match result {
                            Ok(database) => Database::Open(database),
                            Err(e) => {
                                log::info!("media cannot be kept in this browser: {e:?}");
                                Database::Missing
                            }
                        };
                    }
                });
            }
            return;
        };
        if !queues.lookups.is_empty() {
            let files = std::mem::take(&mut queues.lookups);
            queues.asked.extend(&files);
            let (slot, shared) = (self.queues.clone(), database.clone());
            spawn_local(async move {
                if let Err(e) = read(shared, slot.clone(), files).await {
                    log::warn!("cannot read from the browser's storage: {e:?}");
                    let mut queues = lock(&slot);
                    let nothing: Vec<Sha1> = queues.asked.drain(..).collect();
                    queues.answers.extend(nothing.into_iter().map(|sha1| (sha1, None)));
                }
            });
        }
        if *self.full.borrow() {
            queues.writes.clear();
        }
        if !queues.writes.is_empty() && !*self.writing.borrow() {
            let mut size = 0;
            let count = queues.writes.iter().take_while(|(_, data)| {
                let fits = size < BYTES_PER_WRITE;
                size += data.len();
                fits
            });
            let count = count.count();
            let files: Vec<_> = queues.writes.drain(..count).collect();
            *self.writing.borrow_mut() = true;
            let (writing, full) = (self.writing.clone(), self.full.clone());
            spawn_local(async move {
                if let Err(e) = write(&database, files).await {
                    // Most likely there is no room left. Old files of servers that nobody
                    // visits any more are the likely reason, so start over next time.
                    log::info!("media cannot be kept, so the storage is emptied: {e:?}");
                    *full.borrow_mut() = true;
                    let _ = clear(&database).await;
                }
                *writing.borrow_mut() = false;
            });
        }
    }

    /// Files that wait to be written.
    pub fn unsaved(&self) -> usize {
        lock(&self.queues).writes.len() + usize::from(*self.writing.borrow())
    }
}
