//! Fingers on the picture. The page draws the pad and the buttons for them and knows what each
//! finger does (`touch.js`); it calls the functions below, and the frame collects what they were
//! told. To the rest of the client a touch button is the key or mouse button it stands for.
use super::page::{Shared, What};
use super::typing;
use bevy::input::keyboard::Key;
use bevy::input::mouse::MouseButton;
use bevy::prelude::KeyCode;
use glam::Vec2;
use ruanti_gui::geom::IRect;
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::prelude::*;

/// Degrees that the view turns per CSS pixel of a finger's way, at the usual sensitivity.
pub const DEGREES_PER_PIXEL: f32 = 0.24;
/// CSS pixels at the top of the picture that the page's buttons take.
pub const TOP_BAR: f32 = 54.0;
/// A stick this close to its middle is at rest.
const DEAD_ZONE: f32 = 0.18;
/// CSS pixels that nine slots of the hotbar need at full size, and the height at which it has that.
const HOTBAR: f32 = 520.0;
const HUD_HEIGHT: f32 = 440.0;
/// Milliseconds after which a finger on the button for digging means it, and does not only tap.
pub const HOLD: f64 = 250.0;
/// The shorter side of a window that shows menus at full size.
const MENUS: f32 = 520.0;

/// What the fingers did since the last frame.
#[derive(Clone, Debug, Default)]
pub struct Touched {
    /// The page shows the controls for fingers.
    pub on: bool,
    /// Where the stick is: to the right and down, 1 at the edge of the pad.
    pub stick: Vec2,
    /// CSS pixels that the finger turning the view has moved.
    pub turn: Vec2,
    pub keys: Vec<(KeyCode, Key, bool)>,
    pub buttons: Vec<(MouseButton, bool)>,
    pub slot: Option<u16>,
}

#[derive(Default)]
struct State {
    touched: Touched,
    /// The slots of the hotbar in CSS pixels.
    slots: Vec<(u16, Vec2, Vec2)>,
    shared: Option<Rc<Shared>>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn with<T>(act: impl FnOnce(&mut State) -> T) -> T {
    STATE.with(|state| act(&mut state.borrow_mut()))
}

pub(super) fn connect(shared: &Rc<Shared>) {
    with(|s| s.shared = Some(shared.clone()));
}

pub fn is_on() -> bool {
    with(|s| s.touched.on)
}

/// What happened since the last call. What is held stays.
pub fn take() -> Touched {
    with(|s| {
        let Touched { on, stick, .. } = s.touched;
        std::mem::replace(&mut s.touched, Touched { on, stick, ..Default::default() })
    })
}

/// Speed and direction (0 forward, positive right) for the game.
pub fn walk(stick: Vec2) -> Option<(f32, f32)> {
    let speed = stick.length().min(1.0);
    (speed > DEAD_ZONE).then(|| (speed, stick.x.atan2(-stick.y)))
}

/// By how much menus and the hotbar have to shrink so that they fit a small window, whose size is
/// in CSS pixels.
pub fn fit(window: Vec2) -> (f32, f32) {
    let menus = (window.min_element() / MENUS).clamp(0.75, 1.0);
    let hud = (window.x / HOTBAR).min(window.y / HUD_HEIGHT).clamp(0.5, 1.0);
    (menus, hud)
}

/// Tells where the hotbar is, in physical pixels. Returns the whole of it in CSS pixels, as its
/// upper left and lower right corner, or zeros while there is none.
pub fn set_slots(places: &[(u16, IRect)], density: f32) -> (Vec2, Vec2) {
    let css = |p: glam::IVec2| p.as_vec2() / density;
    let slots: Vec<_> = places.iter().map(|(i, r)| (*i, css(r.min), css(r.max))).collect();
    let all = slots.iter().map(|s| (s.1, s.2)).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
    with(|s| s.slots = slots);
    all.unwrap_or_default()
}

/// Whether the page's controls for fingers are shown.
#[wasm_bindgen]
pub fn touch_mode(on: bool) {
    with(|s| s.touched = Touched { on, ..Default::default() });
}

#[wasm_bindgen]
pub fn touch_stick(x: f32, y: f32) {
    with(|s| s.touched.stick = Vec2::new(x, y));
}

#[wasm_bindgen]
pub fn touch_turn(x: f32, y: f32) {
    with(|s| s.touched.turn += Vec2::new(x, y));
}

/// A key goes down or up, by the browser's name for its place. Says whether it is one we know.
#[wasm_bindgen]
pub fn touch_key(code: &str, down: bool) -> bool {
    let letter = |c: &str| Key::Character(c.into());
    let (code, key) = match code {
        "Escape" => (KeyCode::Escape, Key::Escape),
        "Space" => (KeyCode::Space, Key::Space),
        "ShiftLeft" => (KeyCode::ShiftLeft, Key::Shift),
        "KeyE" => (KeyCode::KeyE, letter("e")),
        "KeyI" => (KeyCode::KeyI, letter("i")),
        "KeyT" => (KeyCode::KeyT, letter("t")),
        "Slash" => (KeyCode::Slash, letter("/")),
        "KeyQ" => (KeyCode::KeyQ, letter("q")),
        "KeyK" => (KeyCode::KeyK, letter("k")),
        "KeyJ" => (KeyCode::KeyJ, letter("j")),
        "KeyV" => (KeyCode::KeyV, letter("v")),
        "KeyC" => (KeyCode::KeyC, letter("c")),
        "KeyX" => (KeyCode::KeyX, letter("x")),
        "F10" => (KeyCode::F10, Key::F10),
        _ => return false,
    };
    with(|s| s.touched.keys.push((code, key, down)));
    true
}

/// The buttons for digging (0) and placing (2), numbered like those of a mouse.
#[wasm_bindgen]
pub fn touch_button(number: u8, down: bool) {
    let button = if number == 0 { MouseButton::Left } else { MouseButton::Right };
    with(|s| s.touched.buttons.push((button, down)));
}

/// Chooses the slot of the hotbar at this place, in CSS pixels. Says whether there is one.
#[wasm_bindgen]
pub fn touch_slot(x: f32, y: f32) -> bool {
    let at = Vec2::new(x, y);
    with(|s| {
        let slot = s.slots.iter().find(|(_, min, max)| at.cmpge(*min).all() && at.cmplt(*max).all());
        let slot = slot.map(|s| s.0);
        if slot.is_some() {
            s.touched.slot = slot;
        }
        slot.is_some()
    })
}

/// A finger does in a menu what a mouse would: `button` is the browser's number of the button that
/// goes down or up, or negative for a movement.
#[wasm_bindgen]
pub fn touch_pointer(x: f32, y: f32, button: i16, down: bool) {
    let button = (button >= 0).then_some((button, down));
    let what = What::Pointer { position: Vec2::new(x, y), button };
    if let Some(shared) = with(|s| s.shared.clone()) {
        shared.happened(what);
    }
}

/// Shows the keyboard on the screen. Browsers only do so while they handle a finger being lifted,
/// so the page has to call this right then. With `y` it is where the finger was, and the keyboard
/// only comes if the text cursor is there; without, a text field is about to open.
#[wasm_bindgen]
pub fn touch_type(y: Option<f32>) {
    typing::raise_keyboard(y);
}
