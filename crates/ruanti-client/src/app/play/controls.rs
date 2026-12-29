//! Which key does what: the defaults of the reference (`defaultsettings.cpp`), by the place of
//! the key on the keyboard, so that they are the same with every layout. F5 reloads the page in
//! browsers, so its work is on F6.
use crate::app::input::InputState;
use crate::app::touch;
use bevy::input::mouse::MouseButton;
use bevy::prelude::KeyCode;
use glam::Vec2;
use ruanti_game::{Button, Drop, Input};

/// What a key does besides moving the player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Menu,
    Inventory,
    Chat,
    /// Chat with a slash typed already.
    Slash,
    Console,
    Fly,
    Fast,
    Noclip,
    Minimap,
    Camera,
    Mute,
    Coordinates,
    ToggleHud,
    ToggleChat,
    ToggleDebug,
    RangeUp,
    RangeDown,
}

/// Key, what it does, and how the list of keys in the menu calls both.
pub const COMMANDS: [(KeyCode, Command, &str, &str); 17] = [
    (KeyCode::KeyI, Command::Inventory, "I", "Inventory"),
    (KeyCode::KeyT, Command::Chat, "T", "Chat"),
    (KeyCode::Slash, Command::Slash, "/", "Command"),
    (KeyCode::F10, Command::Console, "F10", "Chat history"),
    (KeyCode::KeyK, Command::Fly, "K", "Fly"),
    (KeyCode::KeyJ, Command::Fast, "J", "Fast"),
    (KeyCode::KeyH, Command::Noclip, "H", "Noclip"),
    (KeyCode::KeyV, Command::Minimap, "V", "Minimap"),
    (KeyCode::KeyC, Command::Camera, "C", "Camera"),
    (KeyCode::KeyM, Command::Mute, "M", "Sound off"),
    (KeyCode::KeyX, Command::Coordinates, "X", "Coordinates"),
    (KeyCode::Equal, Command::RangeUp, "+", "See further"),
    (KeyCode::Minus, Command::RangeDown, "-", "See less far"),
    (KeyCode::F1, Command::ToggleHud, "F1", "HUD"),
    (KeyCode::F2, Command::ToggleChat, "F2", "Chat lines"),
    (KeyCode::F6, Command::ToggleDebug, "F6", "Numbers"),
    (KeyCode::Escape, Command::Menu, "Esc", "Menu"),
];

const SLOTS: [KeyCode; 10] = [
    KeyCode::Digit1,
    KeyCode::Digit2,
    KeyCode::Digit3,
    KeyCode::Digit4,
    KeyCode::Digit5,
    KeyCode::Digit6,
    KeyCode::Digit7,
    KeyCode::Digit8,
    KeyCode::Digit9,
    KeyCode::Digit0,
];

/// Degrees per unit of mouse movement with the usual settings.
const USUAL_DEGREES: f32 = 0.2;

/// Turns keys and mouse into what the game understands.
#[derive(Default)]
pub struct Controls {
    /// Buttons that went down while the mouse was already turning the camera. The click that
    /// catches the pointer must not dig.
    dig: bool,
    place: bool,
    /// Parts of a wheel notch.
    wheel: f32,
    /// Since when a finger is on the button for digging without having decided what it wants.
    undecided: Option<f64>,
}

/// How the mouse turns the view.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// How far one unit of its movement turns the view.
    pub degrees: f32,
    /// Corrects that for the field of view.
    pub zoom: f32,
    pub invert: bool,
}

/// What the player points at, as far as it matters for the two buttons.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Aim {
    #[default]
    Other,
    /// A node that does something when it is used, such as a chest or a door.
    Usable,
    Object,
}

/// Fingers dig and use things with one button. What can be used, a tap uses; it takes a longer
/// touch to dig it. Returns the buttons for digging and placing, in that order.
fn one_button(dig: Button, place: Button, aim: Aim, now: f64, undecided: &mut Option<f64>) -> (Button, Button) {
    if dig.pressed && aim == Aim::Usable {
        *undecided = Some(now);
    }
    let Some(since) = *undecided else { return (dig, place) };
    if !dig.down {
        *undecided = None;
        return (Button::default(), Button { down: true, pressed: true, released: false });
    }
    if now - since < touch::HOLD {
        return (Button::default(), place);
    }
    *undecided = None;
    (Button { pressed: true, ..dig }, place)
}

/// A mouse button as the game sees it. `held` remembers it between frames.
fn button(state: &InputState, which: MouseButton, held: &mut bool) -> Button {
    let mut out = Button::default();
    if !state.pointer_locked && !state.has_touch_controls {
        // Let go of the pointer is let go of the button.
        out.released = std::mem::take(held);
        return out;
    }
    for (changed, pressed) in &state.button_events {
        if *changed == which {
            if *pressed {
                *held = true;
                out.pressed = true;
            } else if std::mem::take(held) {
                out.released = true;
            }
        }
    }
    if state.focus_lost {
        out.released |= std::mem::take(held);
    }
    out.down = *held;
    out
}

impl Controls {
    /// What the player does in the world in this frame. `new_keys` went down in it and no menu
    /// took them: a chat line and the enter key that closes the chat may lie within one frame.
    /// `now` is in milliseconds.
    pub fn read(
        &mut self,
        state: &InputState,
        new_keys: &[KeyCode],
        look: Look,
        aim: Aim,
        now: f64,
    ) -> Input {
        let axis = |key: KeyCode| f32::from(u8::from(state.pressed(key)));
        self.wheel -= state.wheel.y;
        let notches = self.wheel.trunc();
        self.wheel -= notches;
        let mut step = notches as i32;
        if new_keys.contains(&KeyCode::KeyN) {
            step += 1;
        }
        if new_keys.contains(&KeyCode::KeyB) {
            step -= 1;
        }
        let mouse = if state.pointer_locked { state.motion } else { Vec2::ZERO };
        let finger = state.touch_turn * (touch::DEGREES_PER_PIXEL / USUAL_DEGREES);
        // An upright window sees much more up and down than to the sides, and `zoom` goes by that.
        // A finger's way should not grow with it.
        let way = (mouse * look.zoom + finger * look.zoom.min(1.0)) * look.degrees;
        let turn = Vec2::new(-way.x, if look.invert { -way.y } else { way.y });
        let drop = new_keys.contains(&KeyCode::KeyQ).then(|| {
            // As in the reference: the whole stack, and a single one with the sneak key. Fingers
            // have no second key at hand, and one item is the smaller mistake.
            if state.pressed(KeyCode::ShiftLeft) || state.has_touch_controls { Drop::One } else { Drop::Stack }
        });
        let mut dig = button(state, MouseButton::Left, &mut self.dig);
        let mut place = button(state, MouseButton::Right, &mut self.place);
        if state.has_touch_controls {
            if state.focus_lost {
                // The button went up, but not because of the finger.
                self.undecided = None;
            }
            (dig, place) = one_button(dig, place, aim, now, &mut self.undecided);
        }
        Input {
            up: axis(KeyCode::KeyW),
            down: axis(KeyCode::KeyS),
            left: axis(KeyCode::KeyA),
            right: axis(KeyCode::KeyD),
            stick: touch::walk(state.stick),
            jump: state.pressed(KeyCode::Space),
            sneak: state.pressed(KeyCode::ShiftLeft),
            aux1: state.pressed(KeyCode::KeyE),
            zoom: state.pressed(KeyCode::KeyZ),
            dig,
            place,
            turn,
            hotbar_step: step,
            hotbar_slot: state
                .touch_slot
                .or_else(|| SLOTS.iter().position(|k| new_keys.contains(k)).map(|i| i as u16)),
            drop,
        }
    }

    /// For a frame in which a menu has the keyboard.
    pub fn release(&mut self) -> Input {
        let dig = Button { released: std::mem::take(&mut self.dig), ..Default::default() };
        let place = Button { released: std::mem::take(&mut self.place), ..Default::default() };
        self.wheel = 0.0;
        self.undecided = None;
        Input { dig, place, ..Default::default() }
    }
}

/// What a key does.
pub fn command(code: KeyCode) -> Option<Command> {
    COMMANDS.iter().find(|c| c.0 == code).map(|c| c.1)
}
