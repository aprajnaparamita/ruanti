//! What the application needs from the page around it: the callbacks the page gave us,
//! files from the server, the numbers for whoever watches, and the browser events that Bevy
//! does not pass on.
use super::touch;
use super::typing::{self, Typed, Typing};
use crate::gpu::Gpu;
use bevy::prelude::*;
use js_sys::{Function, Reflect, Uint8Array};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fmt::Write;
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AddEventListenerOptions, ClipboardEvent, Document, HtmlCanvasElement, KeyboardEvent, MouseEvent,
    Response,
};

/// The functions the page handed to `start`. Each is optional.
#[derive(Clone, Default)]
pub struct Hooks {
    status: Option<Function>,
    ready: Option<Function>,
    error: Option<Function>,
    ended: Option<Function>,
    open: Option<Function>,
    hotbar: Option<Function>,
    aim: Option<Function>,
}

fn function(options: &JsValue, name: &str) -> Option<Function> {
    Reflect::get(options, &name.into()).ok()?.dyn_into().ok()
}

impl Hooks {
    pub fn from_js(options: &JsValue) -> Self {
        Hooks {
            status: function(options, "onStatus"),
            ready: function(options, "onReady"),
            error: function(options, "onError"),
            ended: function(options, "onEnded"),
            open: function(options, "onOpen"),
            hotbar: function(options, "onHotbar"),
            aim: function(options, "onAim"),
        }
    }

    /// What is being loaded, and how far it is (0 to 1) if that is known.
    pub fn status(&self, text: &str, fraction: Option<f32>) {
        self.tell(text, fraction, false);
    }

    /// The same when it does not go on. The page offers to leave then.
    pub fn stuck(&self, text: &str, fraction: Option<f32>) {
        self.tell(text, fraction, true);
    }

    fn tell(&self, text: &str, fraction: Option<f32>, is_stuck: bool) {
        if let Some(f) = &self.status {
            let fraction = fraction.map_or(JsValue::NULL, JsValue::from);
            let _ = f.call3(&JsValue::NULL, &text.into(), &fraction, &is_stuck.into());
        }
    }

    /// There is a picture to look at: the page takes its loading screen away.
    pub fn ready(&self) {
        if let Some(f) = &self.ready {
            let _ = f.call0(&JsValue::NULL);
        }
    }

    /// Something broke for good.
    pub fn error(&self, text: &str) {
        if let Some(f) = &self.error {
            let _ = f.call1(&JsValue::NULL, &text.into());
        }
    }

    /// The connection to the game server is over. `retry` is `no`, `hand` or `soon`; `code`
    /// is the gateway's close code, or 0.
    pub fn ended(&self, message: &str, retry: &str, code: u16) {
        if let Some(f) = &self.ended {
            let _ = f.call3(&JsValue::NULL, &message.into(), &retry.into(), &code.into());
        }
    }
}

/// A file that was asked for with [`Page::fetch`].
pub struct Download {
    pub tag: String,
    pub result: Result<Vec<u8>, String>,
}

async fn fetch(url: String) -> Result<Vec<u8>, String> {
    let text = |e: JsValue| e.as_string().unwrap_or_else(|| format!("{e:?}"));
    let window = web_sys::window().ok_or("there is no window")?;
    let response = JsFuture::from(window.fetch_with_str(&url)).await.map_err(text)?;
    let response: Response = response.dyn_into().map_err(text)?;
    if !response.ok() {
        return Err(format!("{url}: the server answered {}", response.status()));
    }
    let buffer = JsFuture::from(response.array_buffer().map_err(text)?).await.map_err(text)?;
    Ok(Uint8Array::new(&buffer).to_vec())
}

/// Whether the player pressed a key or button a moment ago (`navigator.userActivation`).
/// False in browsers that do not tell.
fn user_is_active() -> bool {
    let Some(navigator) = web_sys::window().map(|w| w.navigator()) else { return false };
    Reflect::get(&navigator, &"userActivation".into())
        .and_then(|activation| Reflect::get(&activation, &"isActive".into()))
        .is_ok_and(|active| active.as_bool() == Some(true))
}

thread_local! {
    /// What a refused request for the pointer is answered with: nothing.
    static REFUSED: Closure<dyn FnMut(JsValue)> = Closure::new(|_: JsValue| {});
}

/// Asks the browser to hide the pointer and report its movements. Browsers refuse now and
/// then, for example in the second after Escape, and the newer ones say so through a promise.
/// Left alone, that refusal shows up as an error on the page; the next click asks again, so
/// there is nothing to do about it.
fn ask_for_pointer(canvas: &HtmlCanvasElement) {
    let asked = Reflect::get(canvas, &"requestPointerLock".into())
        .and_then(|method| method.dyn_into::<Function>())
        .and_then(|method| method.call0(canvas));
    if let Ok(promise) = asked.and_then(|answer| answer.dyn_into::<js_sys::Promise>()) {
        REFUSED.with(|refused| {
            let _ = promise.catch(refused);
        });
    }
}

/// Something the player did that Bevy does not tell of, or not in which order.
#[derive(Clone, Debug, PartialEq)]
pub struct PageEvent {
    pub what: What,
    /// How many keys went down or up since the last [`Page::events`] and before this.
    pub keys_before: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    /// The pointer moved, or a button of it went down or up, at this place.
    Pointer {
        /// CSS pixels from the top left of the picture.
        position: Vec2,
        /// The browser's number of the button and whether it went down; `None` for a movement.
        button: Option<(i16, bool)>,
    },
    /// Text that did not come from a single key, while a text field is open.
    Typed(Typed),
    Pasted(String),
}

/// Browser state that event handlers write and the frame reads.
#[derive(Default)]
pub(super) struct Shared {
    downloads: RefCell<Vec<Download>>,
    fetching: Cell<usize>,
    /// The game wants the mouse to turn the camera.
    wants_pointer: Cell<bool>,
    pointer_locked: Cell<bool>,
    /// The pointer is free because we let go of it. Browsers give it back without waiting for
    /// a click then.
    released: Cell<bool>,
    /// The browser took the pointer away and nobody has been told yet.
    taken: Cell<bool>,
    events: RefCell<Vec<PageEvent>>,
    /// Keys that went down or up since `events` was taken.
    keys: Cell<usize>,
    on_graphics_lost: RefCell<Option<Box<dyn Fn()>>>,
}

impl Shared {
    pub(super) fn happened(&self, what: What) {
        let mut events = self.events.borrow_mut();
        // A hidden tab reads none of this; do not collect it for ever.
        if events.len() < 256 {
            events.push(PageEvent { what, keys_before: self.keys.get() });
        }
    }
}

/// Calls `handler` for every event of this kind, for as long as the page lives.
pub(super) fn on(
    target: &web_sys::EventTarget,
    kind: &str,
    capture: bool,
    handler: impl FnMut(JsValue) + 'static,
) -> Result<(), JsValue> {
    let handler = Closure::<dyn FnMut(JsValue)>::new(handler);
    let options = AddEventListenerOptions::new();
    options.set_passive(false);
    options.set_capture(capture);
    let result = target.add_event_listener_with_callback_and_add_event_listener_options(
        kind,
        handler.as_ref().unchecked_ref(),
        &options,
    );
    handler.forget();
    result
}

/// The page, as far as the application deals with it. Not `Send`: it holds browser objects.
pub struct Page {
    pub hooks: Hooks,
    /// Address of the folder with our files, ending in a slash.
    pub base: String,
    shared: Rc<Shared>,
    document: Option<Document>,
    canvas: Option<HtmlCanvasElement>,
    typing: Option<Typing>,
    is_ready: bool,
    /// The shape of the pointer that the canvas has.
    cursor: Cell<&'static str>,
    /// What the page was last told of the things over the world.
    open: Cell<u8>,
    hotbar: Cell<[f32; 4]>,
    aim: Cell<[&'static str; 2]>,
}

impl Page {
    pub fn new(hooks: Hooks, base: String) -> Self {
        let document = web_sys::window().and_then(|w| w.document());
        let canvas = document
            .as_ref()
            .and_then(|d| d.query_selector("#ruanti").ok().flatten())
            .and_then(|e| e.dyn_into::<HtmlCanvasElement>().ok());
        let mut page = Page {
            hooks,
            base,
            shared: Rc::default(),
            document,
            canvas,
            typing: None,
            is_ready: false,
            cursor: Cell::new(""),
            open: Cell::new(0),
            hotbar: Cell::default(),
            aim: Cell::default(),
        };
        touch::connect(&page.shared);
        if let Err(e) = page.listen() {
            log::warn!("cannot listen to the page's events: {e:?}");
        }
        if let Some(canvas) = &page.canvas {
            match Typing::new(canvas, &page.shared) {
                Ok(typing) => page.typing = Some(typing),
                Err(e) => log::warn!("there will be no accents and input methods: {e:?}"),
            }
        }
        page
    }

    /// Starts loading a file that sits below [`Page::base`]. It turns up in
    /// [`Page::take_downloads`] under `tag`.
    pub fn fetch(&self, tag: &str, path: &str) {
        let (shared, tag, url) = (self.shared.clone(), tag.to_owned(), format!("{}{path}", self.base));
        shared.fetching.set(shared.fetching.get() + 1);
        wasm_bindgen_futures::spawn_local(async move {
            let result = fetch(url).await;
            shared.fetching.set(shared.fetching.get() - 1);
            shared.downloads.borrow_mut().push(Download { tag, result });
        });
    }

    /// The files that have arrived or failed and whose tag is `wanted`. The others stay for
    /// whoever asked for them.
    pub fn take_downloads(&self, wanted: impl Fn(&str) -> bool) -> Vec<Download> {
        let mut all = self.shared.downloads.borrow_mut();
        let (taken, left) = all.drain(..).partition(|file| wanted(&file.tag));
        *all = left;
        taken
    }

    /// Files asked for that have neither arrived nor failed.
    pub fn fetching(&self) -> usize {
        self.shared.fetching.get()
    }

    /// Tells the page once that there is a picture.
    pub fn ready(&mut self) {
        if !self.is_ready {
            self.is_ready = true;
            self.hooks.ready();
        }
    }

    pub fn is_ready(&self) -> bool {
        self.is_ready
    }

    /// Whether the mouse should turn the camera. The browser only lets go of the pointer or
    /// takes it when the player is doing something, so this is a wish: `pointer_locked` says
    /// what is.
    pub fn want_pointer(&self, wanted: bool) {
        if self.shared.wants_pointer.replace(wanted) == wanted {
            return;
        }
        let (Some(document), Some(canvas)) = (&self.document, &self.canvas) else { return };
        if wanted {
            // The browser only allows this just after a key or button was pressed or after we
            // let go ourselves, and complains loudly otherwise. If it is not the moment, the
            // next click does it.
            if !touch::is_on() && (self.shared.released.get() || user_is_active()) {
                ask_for_pointer(canvas);
            }
        } else if self.shared.pointer_locked.get() {
            self.shared.released.set(true);
            document.exit_pointer_lock();
        }
    }

    pub fn pointer_locked(&self) -> bool {
        self.shared.pointer_locked.get()
    }

    /// Whether the browser took the pointer back since the last call, as it does when the
    /// player presses Escape or goes to another window.
    pub fn pointer_taken(&self) -> bool {
        self.shared.taken.take()
    }

    /// Tells the page what is open over the world, for its controls for fingers.
    pub fn set_open(&self, what: u8) {
        if self.open.replace(what) != what
            && let Some(f) = &self.hooks.open
        {
            let _ = f.call1(&JsValue::NULL, &what.into());
        }
    }

    /// Tells the page where the hotbar is: left, top, right and bottom in CSS pixels.
    pub fn set_hotbar(&self, place: [f32; 4]) {
        if self.hotbar.replace(place) != place
            && let Some(f) = &self.hooks.hotbar
        {
            let _ = f.apply(&JsValue::NULL, &place.iter().map(|n| JsValue::from(*n)).collect());
        }
    }

    /// Tells the page what its buttons for digging and placing would do now.
    pub fn set_aim(&self, what: [&'static str; 2]) {
        if self.aim.replace(what) != what
            && let Some(f) = &self.hooks.aim
        {
            let _ = f.call2(&JsValue::NULL, &what[0].into(), &what[1].into());
        }
    }

    /// The shape of the pointer over the picture, as CSS names it.
    pub fn set_cursor(&self, shape: &'static str) {
        if self.cursor.replace(shape) != shape
            && let Some(canvas) = &self.canvas
        {
            let _ = canvas.style().set_property("cursor", shape);
        }
    }

    /// What happened since the last call, in order. Bevy tells of the pointer's movements and
    /// buttons separately, so that nobody knows where a quick click was.
    pub fn events(&self) -> Vec<PageEvent> {
        self.shared.keys.set(0);
        self.shared.events.take()
    }

    /// What to do when the browser takes the graphics away, instead of what was to be done so far.
    /// They do not come back: the page says so and has to be loaded again.
    pub fn on_graphics_lost(&self, act: impl Fn() + 'static) {
        *self.shared.on_graphics_lost.borrow_mut() = Some(Box::new(act));
    }

    /// Where text goes that the player types, if anywhere. Call it in every frame.
    pub fn text_field(&self, field: Option<typing::Field>) {
        if let Some(typing) = &self.typing {
            typing.set_field(field);
        }
    }

    /// Puts text on the clipboard. Works while a key or button is being handled.
    pub fn copy(&self, text: &str) {
        let Some(navigator) = web_sys::window().map(|w| w.navigator()) else { return };
        // Missing on pages that are not served over https.
        if Reflect::get(&navigator, &"clipboard".into()).is_ok_and(|c| c.is_object()) {
            let _ = navigator.clipboard().write_text(text);
        }
    }

    fn listen(&self) -> Result<(), JsValue> {
        let (Some(document), Some(canvas)) = (&self.document, &self.canvas) else {
            return Err("the page has no canvas".into());
        };
        // Keys belong to the game, except those the browser needs: with Ctrl or the command
        // key (paste and copy among them), and the keys for reloading, full screen and tools.
        let shared = self.shared.clone();
        on(canvas, "keyup", false, move |_| shared.keys.set(shared.keys.get() + 1))?;
        let shared = self.shared.clone();
        on(canvas, "keydown", false, move |event| {
            shared.keys.set(shared.keys.get() + 1);
            let event: KeyboardEvent = event.unchecked_into();
            if !typing::is_for_browser(&event) {
                event.prevent_default();
            }
        })?;
        for kind in ["contextmenu", "wheel", "dragstart"] {
            on(canvas, kind, false, |event| event.unchecked_into::<web_sys::Event>().prevent_default())?;
        }
        for kind in ["mousemove", "mousedown", "mouseup"] {
            let shared = self.shared.clone();
            on(canvas, kind, false, move |event| {
                let event: MouseEvent = event.unchecked_into();
                let position = Vec2::new(event.offset_x() as f32, event.offset_y() as f32);
                let button = (kind != "mousemove").then(|| (event.button(), kind == "mousedown"));
                // Only the last of many movements counts.
                let is_older = |e: &mut PageEvent| {
                    matches!(e.what, What::Pointer { button: None, .. }) && e.keys_before == shared.keys.get()
                };
                if button.is_none() {
                    shared.events.borrow_mut().pop_if(is_older);
                }
                shared.happened(What::Pointer { position, button });
            })?;
        }
        let (shared, target) = (self.shared.clone(), canvas.clone());
        on(canvas, "mousedown", false, move |event| {
            let event: MouseEvent = event.unchecked_into();
            // The middle button would start scrolling.
            if event.button() == 1 {
                event.prevent_default();
            }
            let _ = target.focus();
            if shared.wants_pointer.get() && !shared.pointer_locked.get() && !touch::is_on() {
                ask_for_pointer(&target);
            }
        })?;
        let shared = self.shared.clone();
        on(canvas, "webglcontextlost", false, move |_| {
            if let Some(act) = &*shared.on_graphics_lost.borrow() {
                act();
            }
        })?;
        let (shared, target, owner) = (self.shared.clone(), canvas.clone(), document.clone());
        on(document, "pointerlockchange", false, move |_| {
            let ours: &JsValue = target.as_ref();
            let locked = owner.pointer_lock_element().is_some_and(|e| {
                let holder: &JsValue = e.as_ref();
                holder == ours
            });
            let was_locked = shared.pointer_locked.replace(locked);
            if locked {
                shared.released.set(false);
            } else if was_locked && !shared.released.get() {
                shared.taken.set(true);
            }
        })?;
        let shared = self.shared.clone();
        on(document, "paste", false, move |event| {
            let event: ClipboardEvent = event.unchecked_into();
            if let Some(text) = event.clipboard_data().and_then(|d| d.get_data("text").ok())
                && !text.is_empty()
            {
                shared.happened(What::Pasted(text));
                event.prevent_default();
            }
        })?;
        let _ = canvas.focus();
        Ok(())
    }
}

/// How long the last frames took, and what happened in them. Anyone may add lines.
#[derive(Resource)]
pub struct Stats {
    frames: VecDeque<f32>,
    since_publish: f32,
    /// Shown below the frame times; cleared when published.
    pub fields: Vec<(&'static str, f64)>,
    /// The numbers of the last full interval.
    pub fps: f32,
    pub frame_avg_ms: f32,
    pub frame_p99_ms: f32,
    pub frame_max_ms: f32,
}

impl Default for Stats {
    fn default() -> Self {
        Stats {
            frames: VecDeque::with_capacity(512),
            since_publish: 0.0,
            fields: Vec::new(),
            fps: 0.0,
            frame_avg_ms: 0.0,
            frame_p99_ms: 0.0,
            frame_max_ms: 0.0,
        }
    }
}

impl Stats {
    /// Sets a number that goes out with the next report.
    pub fn set(&mut self, name: &'static str, value: f64) {
        match self.fields.iter_mut().find(|f| f.0 == name) {
            Some(field) => field.1 = value,
            None => self.fields.push((name, value)),
        }
    }
}

/// How often the numbers go to the page, in seconds.
const PUBLISH_EVERY: f32 = 0.5;

/// Measures frames and, twice a second, puts the numbers where a test or a curious person
/// finds them: `window.__ruanti_stats`, as JSON.
fn publish_stats(time: Res<Time<Real>>, gpu: Res<Gpu>, mut stats: ResMut<Stats>) {
    let frame = time.delta_secs();
    if frame <= 0.0 {
        return;
    }
    if stats.frames.len() == 512 {
        stats.frames.pop_front();
    }
    stats.frames.push_back(frame * 1000.0);
    stats.since_publish += frame;
    if stats.since_publish < PUBLISH_EVERY {
        return;
    }
    stats.since_publish = 0.0;
    // Of the frames of the last two seconds or so.
    let recent = (2.0 / frame.max(0.001)).clamp(8.0, 512.0) as usize;
    let mut times: Vec<f32> = stats.frames.iter().rev().take(recent).copied().collect();
    times.sort_by(f32::total_cmp);
    let sum: f32 = times.iter().sum();
    stats.frame_avg_ms = sum / times.len() as f32;
    stats.fps = 1000.0 / stats.frame_avg_ms.max(0.001);
    stats.frame_p99_ms = times[(times.len() * 99 / 100).min(times.len() - 1)];
    stats.frame_max_ms = times[times.len() - 1];

    let render = gpu.stats();
    let mut json = String::with_capacity(512);
    let _ = write!(
        json,
        "{{\"fps\":{:.1},\"frame_avg_ms\":{:.2},\"frame_p99_ms\":{:.2},\"frame_max_ms\":{:.2},\
         \"draw_calls\":{},\"triangles\":{},\"culled_runs\":{},\"pages\":{},\"buffer_bytes\":{},\
         \"uploaded_bytes\":{},\"ui_draw_calls\":{},\"width\":{},\"height\":{},\
         \"waiting_pipelines\":{}",
        stats.fps,
        stats.frame_avg_ms,
        stats.frame_p99_ms,
        stats.frame_max_ms,
        render.draw_calls,
        render.triangles,
        render.culled_runs,
        render.pages,
        render.buffer_bytes,
        render.uploaded_bytes,
        render.ui_draw_calls,
        render.width,
        render.height,
        render.waiting_pipelines,
    );
    for (name, value) in &stats.fields {
        let _ = write!(json, ",\"{name}\":{value}");
    }
    json.push('}');
    if let Some(window) = web_sys::window() {
        let _ = Reflect::set(&window, &"__ruanti_stats".into(), &json.into());
    }
}

thread_local! {
    /// Where a panic reports to. A panic hook may only hold what can go to another thread,
    /// which browser objects cannot, so it looks here instead.
    static ON_PANIC: RefCell<Option<Hooks>> = const { RefCell::new(None) };
}

/// Has the page told when the program stops because of an error in itself. Bevy's own hook,
/// which writes the message to the console, stays in place and runs first.
pub fn report_panics(hooks: Hooks) {
    ON_PANIC.with(|slot| *slot.borrow_mut() = Some(hooks));
    let earlier = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        earlier(info);
        let hooks = ON_PANIC.with(|slot| slot.try_borrow().ok().and_then(|h| h.clone()));
        if let Some(hooks) = hooks {
            hooks.error(&format!("The game stopped because of an error in the program.\n{info}"));
        }
    }));
}

/// Publishes the numbers. The [`Page`] itself is put in by [`crate::app::run`], because a
/// plugin cannot carry browser objects.
pub struct PagePlugin;

impl Plugin for PagePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Stats>().add_systems(Last, publish_stats);
    }
}
