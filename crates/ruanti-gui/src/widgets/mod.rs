//! Reusable widgets. Each draws itself and reacts to input inside a rectangle it is
//! given; they know nothing about formspecs.
mod button;
mod combo;
mod edit;
mod hypertext;
mod label;
mod list;
mod scrollbar;
mod table;
mod tabs;

pub use button::{Button, KeyButton};
pub use combo::ComboBox;
pub use edit::EditBox;
pub use hypertext::HyperText;
pub use label::{CheckBox, Label, wrap_words};
pub use list::ListBox;
pub use scrollbar::{Arrows, ScrollBar};
pub use table::{Table, TableColumn, TableOption, TableState};
pub use tabs::Tabs;

use crate::event::{KeyEvent, Mouse, TextCaret};
use crate::geom::IRect;
use crate::paint::{Env, Painter};
use ruanti_types::IVec2;

/// Where a widget is and which part of the screen it may draw on and be clicked in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub rect: IRect,
    pub clip: IRect,
}

impl Place {
    /// A widget that nothing cuts off.
    pub fn free(rect: IRect) -> Self {
        Place { rect, clip: rect }
    }
    /// A part of this widget.
    pub fn part(self, rect: IRect) -> Self {
        Place { rect, clip: self.clip.clip(rect) }
    }
    pub fn contains(self, p: IVec2) -> bool {
        self.clip.contains(p)
    }
}

/// What a widget has to say to its owner.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The text, position, choice or state changed.
    Changed,
    /// The same thing was chosen again.
    Again,
    /// A button was pressed and let go.
    Clicked,
    /// A link in formatted text was clicked.
    Link { name: String, url: Option<String> },
    /// Enter was pressed in a one-line edit box.
    Enter,
    /// Something happened in a table; the text describes it to the server.
    Table(String),
    /// Put this on the clipboard.
    Copy(String),
    /// Send the clipboard's contents back as input.
    Paste,
}

/// Handlers return whether they used the input; unused input goes on to the parent.
#[allow(unused_variables)]
pub trait Widget {
    fn mouse(&mut self, env: &Env, at: Place, ev: Mouse, out: &mut Vec<Event>) -> bool {
        false
    }
    fn key(&mut self, env: &Env, at: Place, ev: &KeyEvent, out: &mut Vec<Event>) -> bool {
        false
    }
    fn text(&mut self, env: &Env, at: Place, text: &str, out: &mut Vec<Event>) -> bool {
        false
    }
    fn paste(&mut self, env: &Env, at: Place, text: &str, out: &mut Vec<Event>) -> bool {
        false
    }
    /// Show what an input method is putting together.
    fn compose(&mut self, env: &Env, text: &str) {}
    /// Where typed text goes, if this takes any.
    fn caret(&self, env: &Env, at: Place) -> Option<TextCaret> {
        None
    }
    /// The keyboard focus went elsewhere.
    fn blur(&mut self) {}
    /// Called once per frame, before drawing.
    fn tick(&mut self, env: &Env, at: Place, out: &mut Vec<Event>) {}
    fn draw(&self, p: &mut Painter, at: Place, focused: bool);
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use crate::event::MouseButton;
    use crate::font::Fonts;
    use crate::paint::TextureSizes;
    use crate::skin::Skin;
    use ruanti_types::{FontStyle, ItemDefs, UVec2};
    use std::sync::LazyLock;

    pub struct NoTextures;
    impl TextureSizes for NoTextures {
        fn texture_size(&self, _: &str) -> Option<UVec2> {
            None
        }
    }

    /// The real regular and monospace fonts.
    pub static FONTS: LazyLock<Fonts> = LazyLock::new(|| {
        let mut f = Fonts::default();
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/fonts/");
        for (file, mono) in [("Arimo-Regular.ttf", false), ("Cousine-Regular.ttf", true)] {
            let data = std::fs::read(format!("{dir}{file}")).unwrap();
            f.set_font(FontStyle { mono, ..Default::default() }, data).unwrap();
        }
        f
    });

    static ITEMS: LazyLock<ItemDefs> = LazyLock::new(ItemDefs::default);

    pub fn env(now: u64) -> Env<'static> {
        Env { fonts: &FONTS, textures: &NoTextures, items: &ITEMS, skin: Skin::new(1.0, 1.0, false), now }
    }

    pub fn down(x: i32, y: i32) -> Mouse {
        Mouse::Down { pos: IVec2::new(x, y), button: MouseButton::Left, clicks: 1 }
    }
    pub fn up(x: i32, y: i32) -> Mouse {
        Mouse::Up { pos: IVec2::new(x, y), button: MouseButton::Left }
    }
}
