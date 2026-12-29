//! The 2D draw list: the only thing GUI code emits and the only thing the client's
//! 2D renderer reads. Units are physical pixels, origin top-left, Y down.
use crate::{Color, ItemStack};
use glam::Vec2;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub min: Vec2,
    pub max: Vec2,
}

impl Rect {
    pub const fn new(min: Vec2, max: Vec2) -> Self {
        Rect { min, max }
    }
    pub fn from_size(min: Vec2, size: Vec2) -> Self {
        Rect { min, max: min + size }
    }
    pub fn size(self) -> Vec2 {
        self.max - self.min
    }
    pub fn center(self) -> Vec2 {
        (self.min + self.max) * 0.5
    }
    pub fn contains(self, p: Vec2) -> bool {
        p.x >= self.min.x && p.y >= self.min.y && p.x < self.max.x && p.y < self.max.y
    }
    pub fn intersect(self, o: Rect) -> Rect {
        let min = self.min.max(o.min);
        Rect { min, max: self.max.min(o.max).max(min) }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FontStyle {
    pub mono: bool,
    pub bold: bool,
    pub italic: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DrawCmd {
    /// Everything after this is clipped to the rectangle; `None` lifts the clip.
    Clip(Option<Rect>),
    /// Corner colours: top-left, top-right, bottom-left, bottom-right.
    Fill { rect: Rect, colors: [Color; 4] },
    /// `texture` is a full Luanti texture string, modifiers included.
    /// `src` is in texture pixels; `None` means the whole texture.
    Image { texture: String, rect: Rect, src: Option<Rect>, tint: Color, rotation: f32 },
    /// Nine-slice. `middle` is the centre rectangle in texture pixels.
    NineSlice { texture: String, rect: Rect, src: Option<Rect>, middle: Rect, tint: Color },
    /// One line in one style. `pos` is the top-left of the line box.
    Text { text: String, pos: Vec2, size: f32, font: FontStyle, color: Color },
    /// An item as shown in inventories: image or 3D node, without count or wear bar.
    Item { stack: ItemStack, rect: Rect, rotation: ItemRotation },
    /// A formspec `model[]`.
    Model {
        mesh: String,
        textures: Vec<String>,
        rect: Rect,
        /// Pitch and yaw in degrees.
        rotation: Vec2,
        /// Animation frame, already advanced by the GUI.
        frame: f32,
    },
    /// The minimap surface, drawn by the client.
    Minimap { rect: Rect },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ItemRotation {
    #[default]
    None,
    Selected,
    Hovered,
    Dragged,
}

pub type DrawList = Vec<DrawCmd>;
