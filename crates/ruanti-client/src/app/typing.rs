//! Text from the keyboard while a text field is open.
//!
//! Dead keys, the accents the Mac offers while a letter is held, the emoji picker and the input
//! methods for Chinese, Japanese and Korean only work in an element of the page that takes text.
//! So an invisible one has the focus then and lies where the cursor is drawn, as these show their
//! choices next to it. A key that types itself goes on to the canvas and is a key like any
//! other; all other text goes to the game as text.
use super::page::{Shared, What, on};
use super::touch;
use ruanti_gui::event::{text_change, text_fits};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use web_sys::{
    CompositionEvent, Event, FocusEvent, HtmlCanvasElement, HtmlInputElement, InputEvent, KeyboardEvent,
    KeyboardEventInit,
};

/// What typing did, apart from single keys.
#[derive(Clone, Debug, PartialEq)]
pub enum Typed {
    /// So many characters in front of the cursor are replaced by this text.
    Text { delete: usize, text: String },
    /// What an input method is putting together. Each of these replaces the last.
    Composing(String),
}

/// A text field in the picture that has the keyboard.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    /// The cursor, in CSS pixels from the top left of the picture.
    pub position: glam::Vec2,
    pub height: f32,
    pub password: bool,
    /// The end of the text in front of the cursor.
    pub before: String,
}

/// Whether a key press belongs to the browser rather than to the game.
pub fn is_for_browser(event: &KeyboardEvent) -> bool {
    event.ctrl_key() || event.meta_key() || matches!(event.code().as_str(), "F5" | "F11" | "F12")
}

struct State {
    canvas: HtmlCanvasElement,
    /// For text in the open and for passwords, which browsers hide from input methods.
    elements: [HtmlInputElement; 2],
    /// Which of them has the focus.
    active: Cell<Option<usize>>,
    /// The focus moves because we want it to; the game shall not take it for a loss.
    is_moving: Cell<bool>,
    is_composing: Cell<bool>,
    /// What was in the element when we last looked.
    known: RefCell<String>,
    /// The key press that may turn out to have typed a letter.
    pending: RefCell<Option<KeyboardEvent>>,
    /// Top and height of the text cursor.
    caret: Cell<(f32, f32)>,
    /// The keyboard on the screen came before the field it is for: the time, by the page's clock,
    /// until which that may still open.
    expected: Cell<Option<f64>>,
    shared: Rc<Shared>,
}

pub struct Typing(Rc<State>);

impl State {
    fn element(&self) -> Option<&HtmlInputElement> {
        self.active.get().map(|i| &self.elements[i])
    }

    fn clear(&self) {
        self.known.borrow_mut().clear();
        if let Some(element) = self.element()
            && !element.value().is_empty()
        {
            element.set_value("");
        }
    }

    /// Gives a key to the canvas, where Bevy listens.
    fn pass_on(&self, event: &KeyboardEvent) {
        let init = KeyboardEventInit::new();
        init.set_key(&event.key());
        init.set_code(&event.code());
        init.set_location(event.location());
        init.set_repeat(event.repeat());
        init.set_shift_key(event.shift_key());
        init.set_ctrl_key(event.ctrl_key());
        init.set_alt_key(event.alt_key());
        init.set_meta_key(event.meta_key());
        if let Ok(copy) = KeyboardEvent::new_with_keyboard_event_init_dict(&event.type_(), &init) {
            let _ = self.canvas.dispatch_event(&copy);
        }
    }

    fn key_down(&self, event: &KeyboardEvent) {
        /// The number browsers give to keys that an input method has used.
        const USED: u32 = 229;
        self.pending.take();
        let key = event.key();
        let is_waiting = matches!(key.as_str(), "Dead" | "Process" | "Unidentified" | "Compose");
        if event.is_composing() || self.is_composing.get() || event.key_code() == USED || is_waiting {
            return;
        }
        let alt_gr = event.get_modifier_state("AltGraph");
        let shortcut = (event.ctrl_key() || event.meta_key()) && !alt_gr;
        // The other keys have longer names.
        let types = key.chars().count() == 1;
        if types && !shortcut {
            *self.pending.borrow_mut() = Some(event.clone());
            return;
        }
        let is_modifier = matches!(
            key.as_str(),
            "Shift" | "Control" | "Meta" | "AltGraph" | "CapsLock" | "NumLock" | "OS"
        );
        if !is_modifier {
            // The browser would do to the element what the game does to its own text.
            let edits = matches!(
                key.as_str(),
                "Backspace" | "Delete" | "Enter" | "Tab" | "Home" | "End" | "PageUp" | "PageDown"
            ) || key.starts_with("Arrow");
            if edits || !is_for_browser(event) {
                event.prevent_default();
            }
            // The cursor is about to go elsewhere.
            self.clear();
        }
        self.pass_on(event);
    }

    /// Reports how the text in the element has changed.
    fn look(&self) {
        let Some(element) = self.element().filter(|_| !self.is_composing.get()) else { return };
        let value = element.value();
        let (delete, text) = text_change(&self.known.borrow(), &value);
        if self.active.get() == Some(PASSWORD) {
            self.clear();
        } else {
            *self.known.borrow_mut() = value;
        }
        if delete == 0 && text.is_empty() {
            return;
        }
        let pending = self.pending.take();
        // With AltGr some systems say that Ctrl is down as well, and the game would see a shortcut.
        let is_key =
            |e: &KeyboardEvent| delete == 0 && e.key() == text && !e.get_modifier_state("AltGraph");
        match pending.filter(is_key) {
            Some(event) => self.pass_on(&event),
            None => self.shared.happened(What::Typed(Typed::Text { delete, text })),
        }
    }

    fn compose(&self, text: String) {
        self.shared.happened(What::Typed(Typed::Composing(text)));
    }

    /// Moves the focus without the game noticing.
    fn focus(&self, to: Option<usize>, shows_keyboard: bool) {
        self.is_moving.set(true);
        self.clear();
        self.pending.take();
        let from = self.active.replace(to);
        let _ = match to {
            Some(i) => {
                // Else the keyboard on the screen comes whenever a form with a text field opens.
                let kind = if touch::is_on() && !shows_keyboard { "none" } else { "text" };
                let _ = self.elements[i].set_attribute("inputmode", kind);
                let _ = self.elements[i].style().set_property("display", "block");
                self.elements[i].focus()
            }
            None => self.canvas.focus(),
        };
        if let Some(i) = from.filter(|_| from != to) {
            let _ = self.elements[i].style().set_property("display", "none");
        }
        self.is_composing.set(false);
        self.is_moving.set(false);
    }

    fn is_ours(&self, target: Option<web_sys::EventTarget>) -> bool {
        let Some(target) = target else { return false };
        let target: &JsValue = target.as_ref();
        let canvas: &JsValue = self.canvas.as_ref();
        target == canvas || self.is_element(target)
    }

    fn is_element(&self, target: &JsValue) -> bool {
        self.elements.iter().any(|e| {
            let element: &JsValue = e.as_ref();
            element == target
        })
    }
}

const PASSWORD: usize = 1;
/// Milliseconds within which a field opens after its button was touched.
const OPENS_WITHIN: f64 = 1500.0;

thread_local! {
    static TYPING: RefCell<Option<Rc<State>>> = const { RefCell::new(None) };
}

/// See [`touch::touch_type`].
pub(super) fn raise_keyboard(y: Option<f32>) {
    let Some(state) = TYPING.with(|slot| slot.borrow().clone()) else { return };
    match (y, state.active.get()) {
        (None, active) => {
            state.expected.set(Some(js_sys::Date::now() + OPENS_WITHIN));
            state.focus(active.or(Some(0)), true);
        }
        (Some(y), Some(active)) => {
            let (top, height) = state.caret.get();
            if (top - height..top + height * 2.0).contains(&y) {
                // The keyboard only comes to an element that gets the focus.
                state.is_moving.set(true);
                let _ = state.elements[active].blur();
                state.focus(Some(active), true);
            }
        }
        (Some(_), None) => {}
    }
}

const STYLE: &str = "position:absolute;display:none;width:1px;margin:0;padding:0;border:0;outline:0;\
    opacity:0;pointer-events:none;overflow:hidden;background:none";

fn make_element(canvas: &HtmlCanvasElement, password: bool) -> Result<HtmlInputElement, JsValue> {
    let document = canvas.owner_document().ok_or("the canvas is not in a page")?;
    let element: HtmlInputElement = document.create_element("input")?.dyn_into()?;
    // Browsers may offer a password they have saved for this site, and some fill it in without being
    // asked. The one who asks here is the game server, so they are told that it is a new one.
    let (kind, fill) = if password { ("password", "new-password") } else { ("text", "off") };
    for (name, value) in [
        ("type", kind),
        ("class", "ruanti-typing"),
        ("aria-label", "Text field in the game"),
        ("autocomplete", fill),
        ("autocorrect", "off"),
        ("autocapitalize", "off"),
        ("spellcheck", "false"),
        ("tabindex", "-1"),
    ] {
        element.set_attribute(name, value)?;
    }
    // As an attribute the page's security policy would not let it pass.
    element.style().set_css_text(STYLE);
    canvas.parent_node().ok_or("the canvas is not in a page")?.append_child(&element)?;
    Ok(element)
}

impl Typing {
    pub(super) fn new(canvas: &HtmlCanvasElement, shared: &Rc<Shared>) -> Result<Self, JsValue> {
        let state = Rc::new(State {
            canvas: canvas.clone(),
            elements: [make_element(canvas, false)?, make_element(canvas, true)?],
            active: Cell::new(None),
            is_moving: Cell::new(false),
            is_composing: Cell::new(false),
            known: RefCell::default(),
            pending: RefCell::default(),
            caret: Cell::default(),
            expected: Cell::new(None),
            shared: shared.clone(),
        });
        for element in &state.elements {
            let s = state.clone();
            on(element, "keydown", false, move |event| s.key_down(event.unchecked_ref()))?;
            let s = state.clone();
            on(element, "keyup", false, move |event| s.pass_on(event.unchecked_ref()))?;
            on(element, "beforeinput", false, |event| {
                let event: InputEvent = event.unchecked_into();
                // Undoing would bring back what is long gone from the game's text.
                if event.input_type().starts_with("history") {
                    event.prevent_default();
                }
            })?;
            let s = state.clone();
            on(element, "input", false, move |_| s.look())?;
            let s = state.clone();
            on(element, "compositionstart", false, move |_| {
                s.is_composing.set(true);
                s.pending.take();
            })?;
            let s = state.clone();
            on(element, "compositionupdate", false, move |event| {
                let event: CompositionEvent = event.unchecked_into();
                s.compose(event.data().unwrap_or_default());
            })?;
            let s = state.clone();
            on(element, "compositionend", false, move |_| {
                s.is_composing.set(false);
                s.compose(String::new());
                // While the focus moves, the field the text was for is already gone.
                if !s.is_moving.get() {
                    s.look();
                }
            })?;
        }
        // Bevy only looks at the canvas. To it, the elements are a part of that.
        let window = web_sys::window().ok_or("there is no window")?;
        for kind in ["focus", "blur"] {
            let s = state.clone();
            on(&window, kind, true, move |event| {
                let event: FocusEvent = event.unchecked_into();
                let Some(target) = event.target().filter(|t| s.is_ours(Some(t.clone()))) else { return };
                if s.is_moving.get() {
                    event.stop_propagation();
                } else if s.is_element(&target)
                    && !s.is_ours(event.related_target())
                    && let Ok(copy) = Event::new(kind)
                {
                    let _ = s.canvas.dispatch_event(&copy);
                }
            })?;
        }
        TYPING.with(|slot| *slot.borrow_mut() = Some(state.clone()));
        Ok(Typing(state))
    }

    /// Gives the keyboard to the field, or back to the canvas.
    pub fn set_field(&self, field: Option<Field>) {
        let s = &*self.0;
        if field.is_some() {
            s.expected.set(None);
        } else if s.expected.get().is_some_and(|until| js_sys::Date::now() < until) {
            return;
        }
        let wanted = field.as_ref().map(|f| usize::from(f.password));
        let focused = s.canvas.owner_document().and_then(|d| d.active_element());
        let has_focus = |i: Option<usize>| {
            let element: &JsValue = match i {
                Some(i) => s.elements[i].as_ref(),
                None => s.canvas.as_ref(),
            };
            focused.as_ref().is_some_and(|f| {
                let focused: &JsValue = f.as_ref();
                focused == element
            })
        };
        // Something else on the page may have it, and keeps it.
        let is_ours = has_focus(None) || has_focus(Some(0)) || has_focus(Some(PASSWORD));
        if is_ours && (s.active.get() != wanted || !has_focus(wanted)) {
            s.focus(wanted, false);
        }
        let Some((field, element)) = field.zip(s.element()) else { return };
        s.caret.set((field.position.y, field.height));
        if s.is_composing.get() {
            return;
        }
        if !text_fits(&s.known.borrow(), &field.before) {
            s.clear();
        }
        let (canvas, style) = (&s.canvas, element.style());
        let x = field.position.x.clamp(0.0, (canvas.offset_width() - 1).max(0) as f32);
        let room = (canvas.offset_height() as f32 - field.height).max(0.0);
        let y = field.position.y.clamp(0.0, room);
        let px = |name, value: f32| {
            let value = format!("{}px", value.round());
            if style.get_property_value(name).is_ok_and(|old| old != value) {
                let _ = style.set_property(name, &value);
            }
        };
        px("left", x + canvas.offset_left() as f32);
        px("top", y + canvas.offset_top() as f32);
        px("height", field.height);
        px("font-size", field.height * 0.8);
    }
}
