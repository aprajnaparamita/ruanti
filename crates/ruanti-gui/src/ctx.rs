//! What the GUI needs from the client, and what it asks the client to do.
use crate::font::Fonts;
use crate::paint::{Env, TextureSizes};
use crate::skin::Skin;
use crate::text::Translations;
use ruanti_proto::InventoryAction;
use ruanti_types::{Color, I16Vec3, Inventory, InventoryLocation, ItemDefs, SoundSpec, UVec2};
use std::collections::BTreeMap;

/// The client's data as far as the GUI looks at it.
pub trait GuiContext: TextureSizes {
    fn inventory(&self, at: &InventoryLocation) -> Option<&Inventory>;
    fn items(&self) -> &ItemDefs;
    /// The server's translations for the player's language.
    fn translations(&self) -> Option<&Translations> {
        None
    }
    /// The value of `${name}` strings, which stand for a text in a node's metadata.
    /// `None` leaves the string as it is.
    fn resolve_text(&self, _node: I16Vec3, _text: &str) -> Option<String> {
        None
    }
    /// Number of the last animation frame of a mesh, or `None` when there is no such mesh.
    fn mesh_frames(&self, _mesh: &str) -> Option<f32> {
        None
    }
    /// How to show a key given by its Luanti name, such as `SYSTEM_SCANCODE_26`.
    fn key_name(&self, symbol: &str) -> String {
        symbol.to_owned()
    }
}

/// The settings the GUI depends on, with the defaults of the reference.
#[derive(Clone, Debug, PartialEq)]
pub struct GuiSettings {
    /// `gui_scaling`
    pub scaling: f32,
    /// Physical pixels per logical pixel, times `display_density_factor`.
    pub density: f32,
    pub smooth_scrolling: bool,
    pub tooltip_show_delay: u64,
    pub tooltip_append_itemname: bool,
    /// Fingers instead of a mouse. They hide what is under them and have no shift key: names stand
    /// above the finger, also of what it holds, and a double tap does what shift-clicking does.
    pub touch: bool,
    /// `formspec_fullscreen_bg_color` and `formspec_fullscreen_bg_opacity` in one.
    pub fullscreen_background: Color,
}

impl Default for GuiSettings {
    fn default() -> Self {
        GuiSettings {
            scaling: 1.0,
            density: 1.0,
            smooth_scrolling: true,
            tooltip_show_delay: 400,
            tooltip_append_itemname: false,
            touch: false,
            fullscreen_background: Color::argb(140, 0, 0, 0),
        }
    }
}

/// Everything a menu gets passed with each call.
#[derive(Clone, Copy)]
pub struct View<'a> {
    pub ctx: &'a dyn GuiContext,
    pub fonts: &'a Fonts,
    pub settings: &'a GuiSettings,
    /// Size of the screen in physical pixels.
    pub screen: UVec2,
    /// Milliseconds since any fixed point.
    pub now: u64,
}

impl<'a> View<'a> {
    pub fn env(&self) -> Env<'a> {
        let s = self.settings;
        Env {
            fonts: self.fonts,
            textures: self.ctx,
            items: self.ctx.items(),
            skin: Skin::new(s.scaling, s.density, s.smooth_scrolling),
            now: self.now,
        }
    }
}

/// Fields as sent to the server, by name.
pub type Fields = BTreeMap<String, String>;

#[derive(Clone, Debug, PartialEq)]
pub enum GuiAction {
    /// Input for the server or whoever showed the form.
    Fields(Fields),
    /// To be sent, and to be applied to the client's own inventory at once; see
    /// [`crate::inventory::predict`].
    Inventory(InventoryAction),
    /// Ask whether to open a web page.
    OpenUrl(String),
    /// Put a text on the clipboard.
    Copy(String),
    /// Send the clipboard's contents as [`crate::event::InputEvent::Paste`].
    RequestPaste,
    Sound(SoundSpec),
    Screenshot,
    /// The menu is done and takes no more input.
    Close,
}
