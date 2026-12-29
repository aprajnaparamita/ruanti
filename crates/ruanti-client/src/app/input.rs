//! What the player does with keyboard, mouse and fingers, gathered once per frame into one
//! resource. It says which key and which button, not what they mean: turning that into the
//! game's device-independent input is the game's side.
use super::page::{Page, PageEvent, What};
use super::touch::{self, Touched};
use super::typing::Typed;
use bevy::input::ButtonState;
use bevy::input::keyboard::{Key, KeyboardFocusLost, KeyboardInput, NativeKey};
use bevy::input::mouse::{MouseButtonInput, MouseMotion, MouseScrollUnit, MouseWheel};
use bevy::input::touch::{TouchInput, TouchPhase};
use bevy::prelude::*;
use bevy::window::{PrimaryWindow, WindowFocused};
use glam::{UVec2, Vec2};
use std::collections::HashSet;

/// A key going down or up, in the order it happened.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyEvent {
    /// Where the key is on the keyboard.
    pub code: KeyCode,
    /// What the key means with the player's layout.
    pub key: Key,
    pub pressed: bool,
    /// The key is held and the system sends it again.
    pub repeat: bool,
    /// What the key press types, if anything.
    pub text: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Touch {
    pub id: u64,
    /// Physical pixels from the top left of the picture.
    pub position: Vec2,
    pub start: Vec2,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TouchEvent {
    pub id: u64,
    pub position: Vec2,
    pub phase: TouchPhase,
}

/// What the player did apart from keys, for menus.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuEvent {
    pub what: MenuInput,
    /// How many of the frame's `key_events` came first.
    pub keys_before: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MenuInput {
    /// The mouse was moved to a place, or a button changed there.
    Pointer {
        /// Physical pixels from the top left of the picture.
        position: Vec2,
        button: Option<(MouseButton, bool)>,
    },
    /// Text that did not come from a single key.
    Typed(Typed),
    Pasted(String),
}

/// Lines that one notch of a wheel scrolls, for wheels that report pixels.
const PIXELS_PER_LINE: f32 = 100.0;

#[derive(Resource, Default)]
pub struct InputState {
    /// Keys that are down, by place on the keyboard.
    pub keys: HashSet<KeyCode>,
    /// This frame's key presses and releases.
    pub key_events: Vec<KeyEvent>,
    pub buttons: HashSet<MouseButton>,
    pub button_events: Vec<(MouseButton, bool)>,
    /// Physical pixels from the top left of the picture; `None` while the pointer is
    /// elsewhere or turns the camera.
    pub cursor: Option<Vec2>,
    /// How far the mouse moved in this frame, as the device reports it. This is what turns
    /// the camera while the pointer is locked.
    pub motion: Vec2,
    /// Wheel movement of this frame in lines; positive is away from the player.
    pub wheel: Vec2,
    /// The browser has given us the pointer: it is hidden and cannot leave.
    pub pointer_locked: bool,
    /// The browser took the pointer back in this frame (the player pressed Escape or left).
    pub pointer_lost: bool,
    pub focused: bool,
    /// The picture lost the keyboard in this frame. All keys and buttons count as released.
    pub focus_lost: bool,
    /// The page shows its controls for fingers, and nobody waits for a mouse.
    pub has_touch_controls: bool,
    /// Where the stick of these is, how far the view was turned (CSS pixels), and which slot of the
    /// hotbar was chosen.
    pub stick: Vec2,
    pub touch_turn: Vec2,
    pub touch_slot: Option<u16>,
    pub touches: Vec<Touch>,
    pub touch_events: Vec<TouchEvent>,
    /// Movements and buttons of the mouse, typed and pasted text, in the order they happened. The
    /// mouse is missing while the pointer turns the camera.
    pub menu_events: Vec<MenuEvent>,
    /// Size of the picture in physical pixels, and how many of them make a CSS pixel.
    pub size: UVec2,
    pub scale_factor: f32,
}

impl InputState {
    pub fn pressed(&self, code: KeyCode) -> bool {
        self.keys.contains(&code)
    }

    /// Whether a key was down before this frame's events.
    pub fn was_pressed(&self, code: KeyCode) -> bool {
        let first = self.key_events.iter().find(|e| e.code == code && !e.repeat);
        first.map_or(self.pressed(code), |e| !e.pressed)
    }

    /// The key went down in this frame; repeats do not count.
    pub fn just_pressed(&self, code: KeyCode) -> bool {
        self.key_events.iter().any(|e| e.code == code && e.pressed && !e.repeat)
    }

    pub fn button_just_pressed(&self, button: MouseButton) -> bool {
        self.button_events.contains(&(button, true))
    }
}

fn is_modifier(code: KeyCode) -> bool {
    use KeyCode as K;
    let shift = matches!(code, K::ShiftLeft | K::ShiftRight);
    shift || matches!(code, K::ControlLeft | K::ControlRight | K::SuperLeft | K::SuperRight)
}

#[allow(clippy::too_many_arguments)]
fn collect(
    mut state: ResMut<InputState>,
    page: NonSend<Page>,
    window: Query<&Window, With<PrimaryWindow>>,
    mut keys: MessageReader<KeyboardInput>,
    mut key_focus: MessageReader<KeyboardFocusLost>,
    mut focus: MessageReader<WindowFocused>,
    mut buttons: MessageReader<MouseButtonInput>,
    mut motion: MessageReader<MouseMotion>,
    mut wheel: MessageReader<MouseWheel>,
    mut touches: MessageReader<TouchInput>,
) {
    let state = &mut *state;
    state.key_events.clear();
    state.button_events.clear();
    state.touch_events.clear();
    state.motion = Vec2::ZERO;
    state.wheel = Vec2::ZERO;
    state.focus_lost = false;

    let scale = match window.single() {
        Ok(window) => {
            state.size = window.physical_size();
            state.scale_factor = window.scale_factor();
            state.cursor = window.physical_cursor_position();
            window.scale_factor()
        }
        Err(_) => 1.0,
    };
    state.pointer_locked = page.pointer_locked();
    state.pointer_lost = page.pointer_taken();
    if state.pointer_locked {
        state.cursor = None;
    }
    let is_locked = state.pointer_locked;
    let menu_event = |event: PageEvent| {
        let what = match event.what {
            What::Pointer { .. } if is_locked => return None,
            What::Pointer { position, button } => {
                let button = button.map(|(number, pressed)| {
                    let button = match number {
                        0 => MouseButton::Left,
                        1 => MouseButton::Middle,
                        2 => MouseButton::Right,
                        3 => MouseButton::Back,
                        4 => MouseButton::Forward,
                        n => MouseButton::Other(n as u16),
                    };
                    (button, pressed)
                });
                MenuInput::Pointer { position: position * scale, button }
            }
            What::Typed(typed) => MenuInput::Typed(typed),
            What::Pasted(text) => MenuInput::Pasted(text),
        };
        Some(MenuEvent { what, keys_before: event.keys_before })
    };
    state.menu_events = page.events().into_iter().filter_map(menu_event).collect();

    for event in keys.read() {
        let pressed = event.state == ButtonState::Pressed;
        if pressed {
            state.keys.insert(event.key_code);
        } else {
            state.keys.remove(&event.key_code);
        }
        state.key_events.push(KeyEvent {
            code: event.key_code,
            key: event.logical_key.clone(),
            pressed,
            repeat: event.repeat,
            text: event.text.as_ref().map(|t| t.to_string()),
        });
        // On a Mac nothing tells of keys that are let go while the command key is held. Those
        // that are still down send repeats, which bring them back.
        if !pressed && matches!(event.key_code, KeyCode::SuperLeft | KeyCode::SuperRight) {
            for code in state.keys.extract_if(|code| !is_modifier(*code)) {
                state.key_events.push(KeyEvent {
                    code,
                    key: Key::Unidentified(NativeKey::Unidentified),
                    pressed: false,
                    repeat: false,
                    text: None,
                });
            }
        }
    }
    for event in buttons.read() {
        let pressed = event.state == ButtonState::Pressed;
        if pressed {
            state.buttons.insert(event.button);
        } else {
            state.buttons.remove(&event.button);
        }
        state.button_events.push((event.button, pressed));
    }
    for event in motion.read() {
        state.motion += event.delta;
    }
    for event in wheel.read() {
        let lines = match event.unit {
            MouseScrollUnit::Line => 1.0,
            MouseScrollUnit::Pixel => 1.0 / PIXELS_PER_LINE,
        };
        state.wheel += Vec2::new(event.x, event.y) * lines;
    }
    for event in touches.read() {
        let position = event.position * scale;
        state.touch_events.push(TouchEvent { id: event.id, position, phase: event.phase });
        match event.phase {
            TouchPhase::Started => {
                state.touches.push(Touch { id: event.id, position, start: position });
            }
            TouchPhase::Moved => {
                if let Some(touch) = state.touches.iter_mut().find(|t| t.id == event.id) {
                    touch.position = position;
                }
            }
            TouchPhase::Ended | TouchPhase::Canceled => state.touches.retain(|t| t.id != event.id),
        }
    }

    let mut lost = key_focus.read().count() > 0;
    for event in focus.read() {
        state.focused = event.focused;
        lost |= !event.focused;
    }
    if lost {
        // Nothing tells us about keys that are let go while we cannot hear them.
        state.focus_lost = true;
        state.keys.clear();
        state.buttons.clear();
        state.touches.clear();
    }

    let Touched { on, stick, turn, keys, buttons, slot } = touch::take();
    state.has_touch_controls = on;
    state.stick = stick;
    state.touch_turn = turn;
    state.touch_slot = slot;
    for (code, key, pressed) in keys {
        if pressed {
            state.keys.insert(code);
        } else {
            state.keys.remove(&code);
        }
        state.key_events.push(KeyEvent { code, key, pressed, repeat: false, text: None });
    }
    for (button, pressed) in buttons {
        if pressed {
            state.buttons.insert(button);
        } else {
            state.buttons.remove(&button);
        }
        state.button_events.push((button, pressed));
    }
}

pub struct InputPlugin;

impl Plugin for InputPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<InputState>().add_systems(PreUpdate, collect.after(bevy::input::InputSystems));
    }
}
