//! Which key does what: the defaults of the reference (`defaultsettings.cpp`), by the place of
//! the key on the keyboard, so that they are the same with every layout. F5 reloads the page in
//! browsers, so its work is on F6.
use crate::app::input::InputState;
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
    ToggleHud,
    ToggleChat,
    ToggleDebug,
    RangeUp,
    RangeDown,
}

/// Key, what it does, and how the list of keys in the menu calls both.
pub const COMMANDS: [(KeyCode, Command, &str, &str); 16] = [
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

/// Turns keys and mouse into what the game understands.
#[derive(Default)]
pub struct Controls {
    /// Buttons that went down while the mouse was already turning the camera. The click that
    /// catches the pointer must not dig.
    dig: bool,
    place: bool,
    /// Parts of a wheel notch.
    wheel: f32,
}

/// A mouse button as the game sees it. `held` remembers it between frames.
fn button(state: &InputState, which: MouseButton, held: &mut bool) -> Button {
    let mut out = Button::default();
    if !state.pointer_locked {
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
    /// `degrees` is how far one unit of mouse movement turns the view.
    pub fn read(
        &mut self,
        state: &InputState,
        new_keys: &[KeyCode],
        degrees: f32,
        invert: bool,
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
        let turn = if state.pointer_locked {
            let down = if invert { -state.motion.y } else { state.motion.y };
            Vec2::new(-state.motion.x, down) * degrees
        } else {
            Vec2::ZERO
        };
        let drop = new_keys.contains(&KeyCode::KeyQ).then(|| {
            // As in the reference: the whole stack, and a single one with the sneak key.
            if state.pressed(KeyCode::ShiftLeft) { Drop::One } else { Drop::Stack }
        });
        Input {
            up: axis(KeyCode::KeyW),
            down: axis(KeyCode::KeyS),
            left: axis(KeyCode::KeyA),
            right: axis(KeyCode::KeyD),
            stick: None,
            jump: state.pressed(KeyCode::Space),
            sneak: state.pressed(KeyCode::ShiftLeft),
            aux1: state.pressed(KeyCode::KeyE),
            zoom: state.pressed(KeyCode::KeyZ),
            dig: button(state, MouseButton::Left, &mut self.dig),
            place: button(state, MouseButton::Right, &mut self.place),
            turn,
            hotbar_step: step,
            hotbar_slot: SLOTS.iter().position(|k| new_keys.contains(k)).map(|i| i as u16),
            drop,
        }
    }

    /// For a frame in which a menu has the keyboard.
    pub fn release(&mut self) -> Input {
        let dig = Button { released: std::mem::take(&mut self.dig), ..Default::default() };
        let place = Button { released: std::mem::take(&mut self.place), ..Default::default() };
        self.wheel = 0.0;
        Input { dig, place, ..Default::default() }
    }
}

/// What a key does.
pub fn command(code: KeyCode) -> Option<Command> {
    COMMANDS.iter().find(|c| c.0 == code).map(|c| c.1)
}
