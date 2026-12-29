//! Everything drawn over the 3D view that is not a formspec: the server's HUD elements,
//! the hotbar, the crosshair, name tags and the texts of the game screen.
//!
//! [`Hud`] keeps what the server has set up; [`HudState`] is what changes from frame to
//! frame and is passed to [`Hud::draw`].
mod elements;
mod overlay;
#[cfg(test)]
mod tests;

pub use overlay::{DebugInfo, Nametag};

use crate::ctx::View;
use crate::geom::IRect;
use crate::paint::Painter;
use ruanti_proto::{HudChange, HudParam};
use ruanti_types::{Color, DrawList, HudElement, HudKind, InventoryLocation, Vec2, Vec3, hud_flags};
use std::cell::RefCell;
use std::collections::HashMap;

/// Where a point of the world is on the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClipPoint {
    /// Clip space: `x / w` runs from -1 at the left edge to 1 at the right.
    pub x: f32,
    /// `y / w` runs from -1 at the bottom to 1 at the top.
    pub y: f32,
    /// Depth along the view direction in BS units; negative behind the camera.
    pub w: f32,
}

/// The camera, as far as waypoints and name tags need it.
pub trait Projection {
    /// `pos` is in BS space.
    fn project(&self, pos: Vec3) -> ClipPoint;
}

impl<F: Fn(Vec3) -> ClipPoint> Projection for F {
    fn project(&self, pos: Vec3) -> ClipPoint {
        self(pos)
    }
}

/// The settings only the HUD looks at, with the defaults of the reference.
#[derive(Clone, Debug, PartialEq)]
pub struct HudSettings {
    /// `hud_scaling`
    pub scaling: f32,
    /// `hud_hotbar_max_width`: a hotbar wider than this part of the screen gets two rows.
    pub hotbar_max_width: f32,
    /// `crosshair_color` and `crosshair_alpha` in one.
    pub crosshair_color: Color,
    /// `recent_chat_messages`, for the place of the info text.
    pub recent_chat_messages: u32,
    /// `chat_font_size`; 0 is the normal font size.
    pub chat_font_size: u32,
    /// `show_nametag_backgrounds`
    pub nametag_backgrounds: bool,
    /// Physical pixels that the texts at the top leave free above them, for buttons over the picture.
    pub top_margin: i32,
}

impl Default for HudSettings {
    fn default() -> Self {
        HudSettings {
            scaling: 1.0,
            hotbar_max_width: 1.0,
            crosshair_color: Color::WHITE,
            recent_chat_messages: 6,
            chat_font_size: 0,
            nametag_backgrounds: true,
            top_margin: 0,
        }
    }
}

/// What the game knows right now.
#[derive(Clone, Copy)]
pub struct HudState<'a> {
    /// Protocol version of the connection. Old servers leave some elements to the client.
    pub protocol: u16,
    /// Selected hotbar slot, counted from 0.
    pub wield_index: u16,
    /// Feet of the player in BS space.
    pub player_pos: Vec3,
    /// Luanti yaw of the direction the camera looks, in degrees: 0 is +Z, 90 is -X.
    pub camera_yaw: f32,
    /// Luanti pitch in degrees, positive when looking down.
    pub camera_pitch: f32,
    pub projection: &'a dyn Projection,
    pub nametags: &'a [Nametag],
    /// Infotext of the pointed node or object, as the server sent it.
    pub info_text: &'a str,
    /// The last chat lines, see [`crate::chat::Chat::recent_text`].
    pub recent_chat: Option<&'a crate::text::EnrichedString>,
    /// The chat console is visible, so the recent lines are not shown.
    pub console_open: bool,
    /// A form or menu is open, which hides the info text.
    pub menu_open: bool,
    /// The camera mode and the controls allow a crosshair. The HUD flag is checked here.
    pub crosshair: bool,
    pub pointing_at_object: bool,
    /// Show where the player is.
    pub coordinates: bool,
    /// The minimap is switched to a mode other than off.
    pub minimap: bool,
    /// The player has the `debug` privilege.
    pub debug_privilege: bool,
    pub debug: DebugInfo<'a>,
}

fn nowhere(_: Vec3) -> ClipPoint {
    ClipPoint { x: 0.0, y: 0.0, w: -1.0 }
}

static NOWHERE: fn(Vec3) -> ClipPoint = nowhere;

impl Default for HudState<'_> {
    fn default() -> Self {
        HudState {
            protocol: ruanti_proto::PROTOCOL_VERSION_MAX,
            wield_index: 0,
            player_pos: Vec3::ZERO,
            camera_yaw: 0.0,
            camera_pitch: 0.0,
            projection: &NOWHERE,
            nametags: &[],
            info_text: "",
            recent_chat: None,
            console_open: false,
            menu_open: false,
            crosshair: true,
            pointing_at_object: false,
            coordinates: false,
            minimap: false,
            debug_privilege: false,
            debug: DebugInfo::default(),
        }
    }
}

/// How long a status text stays, in milliseconds.
const STATUS_MS: u64 = 1500;

/// The HUD of one connection.
#[derive(Clone, Debug)]
pub struct Hud {
    pub settings: HudSettings,
    /// Elements in the client's own numbering. A new one takes the first free place,
    /// which decides the order of elements with equal `z_index`.
    slots: Vec<Option<HudElement>>,
    ids: HashMap<u32, usize>,
    flags: u32,
    hotbar_items: u16,
    hotbar_image: String,
    hotbar_selected_image: String,
    show_hud: bool,
    show_chat: bool,
    debug_state: u8,
    minimal_debug: bool,
    basic_debug: bool,
    status: Option<(String, u64)>,
    /// The hotbar's slots as they were last drawn.
    hotbar_places: RefCell<Vec<(u16, IRect)>>,
}

impl Default for Hud {
    fn default() -> Self {
        Hud::new(HudSettings::default())
    }
}

impl Hud {
    pub fn new(settings: HudSettings) -> Self {
        Hud {
            settings,
            slots: Vec::new(),
            ids: HashMap::new(),
            flags: hud_flags::HOTBAR
                | hud_flags::HEALTHBAR
                | hud_flags::CROSSHAIR
                | hud_flags::WIELDITEM
                | hud_flags::BREATHBAR
                | hud_flags::MINIMAP
                | hud_flags::MINIMAP_RADAR
                | hud_flags::BASIC_DEBUG
                | hud_flags::CHAT,
            hotbar_items: 8,
            hotbar_image: String::new(),
            hotbar_selected_image: String::new(),
            show_hud: true,
            show_chat: true,
            debug_state: 0,
            minimal_debug: false,
            basic_debug: false,
            status: None,
            hotbar_places: RefCell::default(),
        }
    }

    /// `TOCLIENT_HUDADD`. An id that is in use is left alone.
    pub fn add(&mut self, id: u32, element: HudElement) {
        if self.ids.contains_key(&id) {
            return;
        }
        let slot = self.slots.iter().position(Option::is_none).unwrap_or(self.slots.len());
        if slot == self.slots.len() {
            self.slots.push(None);
        }
        self.slots[slot] = Some(element);
        self.ids.insert(id, slot);
    }

    /// Give an element its new state as a whole. It keeps its place among the others.
    pub fn replace(&mut self, id: u32, element: HudElement) {
        if let Some(slot) = self.ids.get(&id) {
            self.slots[*slot] = Some(element);
        }
    }

    pub fn remove(&mut self, id: u32) {
        if let Some(slot) = self.ids.remove(&id) {
            self.slots[slot] = None;
        }
    }

    pub fn change(&mut self, id: u32, change: HudChange) {
        if let Some(element) = self.ids.get(&id).and_then(|&s| self.slots[s].as_mut()) {
            change.apply(element);
        }
    }

    /// `TOCLIENT_HUD_SET_FLAGS`
    pub fn set_flags(&mut self, flags: u32, mask: u32) {
        self.flags = (self.flags & !mask) | (flags & mask);
    }

    /// `TOCLIENT_HUD_SET_PARAM`
    pub fn set_param(&mut self, param: HudParam) {
        match param {
            HudParam::HotbarItemCount(n) if (1..=32).contains(&n) => self.hotbar_items = n as u16,
            HudParam::HotbarImage(t) => self.hotbar_image = t,
            HudParam::HotbarSelectedImage(t) => self.hotbar_selected_image = t,
            _ => {}
        }
    }

    pub fn flags(&self) -> u32 {
        self.flags
    }

    pub fn element(&self, id: u32) -> Option<&HudElement> {
        self.ids.get(&id).and_then(|&s| self.slots[s].as_ref())
    }

    /// All elements in the client's order.
    pub fn elements(&self) -> impl Iterator<Item = &HudElement> {
        self.slots.iter().flatten()
    }

    pub fn has_element(&self, kind: HudKind) -> bool {
        self.elements().any(|e| e.kind == kind)
    }

    /// Number of slots of the hotbar for a `main` list of `main_size` slots.
    pub fn hotbar_len(&self, main_size: usize) -> u16 {
        self.hotbar_items.min(main_size.try_into().unwrap_or(u16::MAX))
    }

    /// Whether the player has not switched the HUD off.
    pub fn visible(&self) -> bool {
        self.show_hud
    }

    /// Show a short notice above the bottom of the screen. It fades out.
    pub fn show_status(&mut self, text: impl Into<String>, now: u64) {
        self.status = Some((text.into(), now));
    }

    pub fn toggle_hud(&mut self, now: u64) {
        self.show_hud = !self.show_hud;
        self.show_status(if self.show_hud { "HUD shown" } else { "HUD hidden" }, now);
    }

    pub fn toggle_chat(&mut self, now: u64) {
        let text = if self.flags & hud_flags::CHAT == 0 {
            "Chat currently disabled by game or mod"
        } else {
            self.show_chat = !self.show_chat;
            if self.show_chat { "Chat shown" } else { "Chat hidden" }
        };
        self.show_status(text, now);
    }

    fn basic_debug_allowed(&self, debug_privilege: bool) -> bool {
        debug_privilege || self.flags & hud_flags::BASIC_DEBUG != 0
    }

    /// The debug key. Returns the new state: 1 shows text, 2 adds the profiler graph,
    /// 3 is wireframe and 4 bounding boxes; 3 and 4 need the privilege. The client draws
    /// what goes beyond text.
    pub fn toggle_debug(&mut self, debug_privilege: bool, now: u64) -> u8 {
        self.debug_state = (self.debug_state + 1) % 5;
        if self.debug_state >= 3 && !debug_privilege {
            self.debug_state = 0;
        }
        self.minimal_debug = self.debug_state > 0;
        self.basic_debug = self.minimal_debug && self.basic_debug_allowed(debug_privilege);
        let text = match self.debug_state {
            1 => "Debug info shown",
            2 => "Profiler graph shown",
            3 => "Wireframe shown",
            4 => "Bounding boxes shown",
            _ => "All debug info hidden",
        };
        self.show_status(text, now);
        self.debug_state
    }

    /// Draw everything, back to front.
    pub fn draw(&mut self, view: &View, state: &HudState, out: &mut DrawList) {
        // Whether position and the like may be shown can change at any time.
        if !self.basic_debug_allowed(state.debug_privilege) {
            self.basic_debug = false;
        } else if self.minimal_debug {
            self.basic_debug = true;
        }
        if self.status.as_ref().is_some_and(|(_, at)| view.now.saturating_sub(*at) >= STATUS_MS) {
            self.status = None;
        }
        self.hotbar_places.borrow_mut().clear();
        let mut p = Painter::new(view.env(), out);
        if self.show_hud && state.crosshair && self.flags & hud_flags::CROSSHAIR != 0 {
            self.crosshair(&mut p, view, state.pointing_at_object);
        }
        self.draw_elements(&mut p, view, state);
        if self.show_hud {
            self.nametags(&mut p, view, state);
        }
        self.texts(&mut p, view, state);
        p.finish();
    }

    /// Where the last [`Hud::draw`] put the slots of the hotbar, by number, for fingers.
    pub fn hotbar_places(&self) -> Vec<(u16, IRect)> {
        self.hotbar_places.borrow().clone()
    }

    /// Pixels per HUD unit.
    fn scale_factor(&self, view: &View) -> f32 {
        self.settings.scaling.clamp(0.5, 20.0) * view.settings.density
    }

    /// The `main` list of the player.
    fn main_list<'a>(view: &View<'a>) -> Option<&'a ruanti_types::InventoryList> {
        view.ctx.inventory(&InventoryLocation::CurrentPlayer)?.list("main")
    }

    fn screen(view: &View) -> Vec2 {
        view.screen.as_vec2()
    }
}
