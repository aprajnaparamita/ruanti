//! Input as the GUI wants it.
use ruanti_types::IVec2;

/// Keys with a meaning in the GUI. Everything else is `Other`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Key {
    Escape,
    Enter,
    Space,
    Tab,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Backspace,
    Delete,
    Insert,
    A,
    C,
    V,
    X,
    F(u8),
    #[default]
    Other,
}

/// Game actions that also do something while a form is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Binding {
    Inventory,
    Pause,
    Screenshot,
    /// Any other bound key; it does nothing in forms.
    Other,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    /// False when the key is let go. Forms need both.
    pub pressed: bool,
    pub shift: bool,
    /// Control, or Command on a Mac.
    pub ctrl: bool,
    /// The character the key types, if any. Not to be sent as `Text` as well.
    pub ch: Option<char>,
    /// The action the key is bound to, if any.
    pub binding: Option<Binding>,
    /// Luanti's name of the key, such as `SYSTEM_SCANCODE_26`; used by `button_key[]`.
    pub symbol: String,
}

impl KeyEvent {
    pub fn press(key: Key) -> Self {
        KeyEvent { key, pressed: true, ..Default::default() }
    }
    pub fn release(key: Key) -> Self {
        KeyEvent { key, ..Default::default() }
    }
    /// A key that types a character.
    pub fn typed(ch: char) -> Self {
        KeyEvent { pressed: true, ch: Some(ch), ..Default::default() }
    }
    pub(crate) fn activates(&self) -> bool {
        matches!(self.key, Key::Enter | Key::Space)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    /// Further buttons, by Luanti's number.
    Other(u8),
}

impl MouseButton {
    /// Luanti's name of the button as a key.
    pub fn symbol(self) -> String {
        let n = match self {
            MouseButton::Left => 1,
            MouseButton::Middle => 2,
            MouseButton::Right => 3,
            MouseButton::Other(n) => n,
        };
        format!("MOUSE_BUTTON_{n}")
    }
}

/// Positions are physical pixels from the top-left corner of the screen.
#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    MouseMove { pos: IVec2, shift: bool },
    MouseDown { pos: IVec2, button: MouseButton, shift: bool, ctrl: bool },
    MouseUp { pos: IVec2, button: MouseButton, shift: bool, ctrl: bool },
    /// Notches, positive when turned away from the user.
    Wheel { pos: IVec2, up: f32, shift: bool },
    Key(KeyEvent),
    /// Text from an input method.
    Text(String),
    /// What an input method is putting together, to be shown at the cursor. It is not part of
    /// the text yet, and each of these replaces the last. Empty when it is done or given up.
    Compose(String),
    /// The clipboard's contents, in answer to a request for them.
    Paste(String),
}

/// Where text goes that is typed now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextCaret {
    /// The cursor on the screen, next to which an input method shows its choices.
    pub min: IVec2,
    pub height: i32,
    /// What is typed must not be seen, nor kept by an input method.
    pub password: bool,
    /// The end of the text in front of the cursor, at most [`TextCaret::CONTEXT`] characters: a
    /// letter that was just typed may still be exchanged for one with an accent.
    pub before: String,
}

impl TextCaret {
    pub const CONTEXT: usize = 64;
}

/// What changed at the end of a text: how many characters went, and which came.
pub fn text_change(old: &str, new: &str) -> (usize, String) {
    let same = old.chars().zip(new.chars()).take_while(|(a, b)| a == b).count();
    (old.chars().count() - same, new.chars().skip(same).collect())
}

/// Whether a text typed elsewhere is still what stands in front of the cursor. `before` is that
/// of a [`TextCaret`].
pub fn text_fits(typed: &str, before: &str) -> bool {
    let is_cut = before.chars().count() >= TextCaret::CONTEXT;
    before.ends_with(typed) || is_cut && typed.ends_with(before)
}

/// A mouse event on its way to one widget.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mouse {
    /// `clicks` counts quick presses in the same place, up to three.
    Down { pos: IVec2, button: MouseButton, clicks: u8 },
    Up { pos: IVec2, button: MouseButton },
    /// `left` tells whether the left button is held.
    Move { pos: IVec2, left: bool },
    Wheel { pos: IVec2, up: f32, shift: bool },
}

impl Mouse {
    pub fn pos(&self) -> IVec2 {
        match *self {
            Mouse::Down { pos, .. } | Mouse::Up { pos, .. } | Mouse::Move { pos, .. } | Mouse::Wheel { pos, .. } => pos,
        }
    }
}

/// Counts double and triple clicks.
#[derive(Clone, Copy, Debug, Default)]
pub struct ClickCounter {
    last: Option<(u64, IVec2, MouseButton)>,
    count: u8,
}

impl ClickCounter {
    /// Clicks further apart in time are separate.
    const MAX_MS: u64 = 500;
    pub const MAX_DISTANCE: i32 = 3;

    /// Presses up to `distance` from the last one count as in the same place.
    pub fn press(&mut self, now: u64, pos: IVec2, button: MouseButton, distance: i32) -> u8 {
        let again = self.last.is_some_and(|(t, p, b)| {
            now.saturating_sub(t) < Self::MAX_MS
                && b == button
                && (p.saturating_sub(pos)).abs().max_element() <= distance
        });
        self.count = if again { self.count % 3 + 1 } else { 1 };
        self.last = Some((now, pos, button));
        self.count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_of_typed_text() {
        assert_eq!(text_change("", "a"), (0, "a".into()));
        assert_eq!(text_change("cafe", "café"), (1, "é".into()));
        assert_eq!(text_change("日x", "日"), (1, String::new()));
        assert_eq!(text_change("same", "same"), (0, String::new()));
    }

    #[test]
    fn typed_text_in_front_of_the_cursor() {
        assert!(text_fits("", "anything") && text_fits("ing", "anything"));
        let long = "0123456789".repeat(9);
        assert!(text_fits(&long, &long[90 - TextCaret::CONTEXT..]));
        assert!(!text_fits("a long text", "text"));
        // A letter was refused, or the cursor is elsewhere.
        assert!(!text_fits("abc", "ab"));
        // At the start of a text everything typed before is behind the cursor.
        assert!(!text_fits("abc", ""));
    }
}
