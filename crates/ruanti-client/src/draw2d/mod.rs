//! The half of the 2D renderer that needs no GPU: turns a [`DrawList`](ruanti_types::DrawList)
//! into vertices and draw calls, which the backend uploads and draws as they are.
//!
//! The picture is the one Luanti's OpenGL 3 driver makes. For that the backend has to do this:
//!
//! - A pixel is `texture(uv) * color`, blended with `src * alpha + dst * (1 - alpha)`. There is
//!   no depth test, no culling and no multisampling.
//! - Colours are used as they are stored: neither the textures nor the render target may be of
//!   an sRGB format, and alpha is not premultiplied.
//! - Textures repeat in both directions. Source rectangles reach over the edge on purpose, for
//!   example to tile the background of the chat console.
//! - Pixel `n` covers `n..n + 1` from the left and top edge, so clip space is
//!   `(x * 2 / width - 1, 1 - y * 2 / height)` with nothing added.
//! - Before drawing, the dirty parts of the pages in [`Tessellator::atlas`] are uploaded and
//!   [`GlyphAtlas::mark_uploaded`] is called.
//!
//! Commands are in whole pixels, as in Luanti. Fractions are rounded to the nearest pixel edge.
use glam::{IVec2, UVec2, Vec2};
use ruanti_types::{FontStyle, ItemRotation, ItemStack, Rect};
use std::ops::Range;

mod atlas;
#[cfg(feature = "fonts")]
mod fonts;
pub mod soft;
#[cfg(test)]
mod raster;
mod tessellate;
#[cfg(test)]
mod tests;

pub use atlas::{GlyphAtlas, GlyphPage};
pub use tessellate::Tessellator;

/// 20 bytes, uploaded as it is.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex2d {
    /// In pixels.
    pub pos: [f32; 2],
    /// 0 to 1 is the whole texture; beyond that it repeats.
    pub uv: [f32; 2],
    /// Red, green, blue, alpha.
    pub color: [u8; 4],
}

/// A texture the backend can bind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Texture2d {
    /// One white texel: fills are images of it, so everything is one shader.
    White,
    /// A texture made from a Luanti texture string; the id is the backend's.
    Image(u32),
    /// A page of the glyph atlas, by index. Fills next to text use it as well, as every page
    /// has a white texel; that saves draw calls.
    Glyphs(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextureInfo {
    pub id: u32,
    /// In texels, as the texture string gives it.
    pub size: UVec2,
}

/// One flat image of an item's picture, stretched over the slot.
#[derive(Clone, Debug, PartialEq)]
pub enum ItemLayer {
    /// A texture string, tinted.
    Image { texture: std::sync::Arc<str>, tint: ruanti_types::Color },
    /// A part of a texture that the backend made itself, in texels: an item that is a
    /// shape, drawn beforehand in the size of the slot.
    Part { texture: TextureInfo, src: Rect },
}

/// How an item shows in a slot: its picture, and the overlay on top if it has one. Both
/// `None` shows nothing, which is right for an empty slot.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ItemPicture {
    pub layers: [Option<ItemLayer>; 2],
}

/// Where textures come from. Called at most once per image command, and only for images that
/// show; the backend caches.
pub trait Textures2d {
    /// `None` when the texture cannot be made: the command is then skipped.
    fn texture(&mut self, name: &str) -> Option<TextureInfo>;

    /// The picture of an item for a slot of `size` pixels. `None` when the backend cannot
    /// make it, or not yet: the command then comes out as a [`Special`].
    fn item(&mut self, _stack: &ItemStack, _size: UVec2) -> Option<ItemPicture> {
        None
    }
}

/// Where glyphs come from. The source lays out and rasterizes; the renderer only packs.
pub trait GlyphSource {
    /// Stands for one bitmap, always the same one.
    type Key: Copy + Eq + std::hash::Hash;

    /// Appends the glyphs of one line: key and pen position relative to the top-left of the
    /// line box.
    fn layout(&mut self, text: &str, size: f32, font: FontStyle, out: &mut Vec<(Self::Key, IVec2)>);

    /// `None` for blank glyphs.
    fn rasterize(&mut self, key: Self::Key) -> Option<GlyphImage>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlyphImage {
    pub size: UVec2,
    /// From the pen position to the bitmap's top-left corner.
    pub offset: IVec2,
    /// Opacity, row by row.
    pub alpha: Vec<u8>,
}

/// One draw call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Batch {
    pub texture: Texture2d,
    /// Sample with linear filtering instead of nearest. Only rotated images do, as in Luanti,
    /// which draws them like 3D objects.
    pub linear: bool,
    /// Scissor rectangle in pixels (x, y, width, height), never empty and inside the target;
    /// `None` = whole target. Upright quads are already cut to the clip rectangle and need none.
    pub clip: Option<[u32; 4]>,
    /// Range in [`Frame2d::indices`]: triangles.
    pub indices: Range<u32>,
}

/// Things that are not flat images; the backend draws them in 3D between the batches. `clip` is
/// as in [`Batch`], `None` when no clip rectangle is set. `rect` may stick out of it.
#[derive(Clone, Debug, PartialEq)]
pub enum Special {
    Item {
        stack: ItemStack,
        rect: Rect,
        rotation: ItemRotation,
        clip: Option<[u32; 4]>,
    },
    /// `rotation` is pitch and yaw in degrees.
    Model {
        mesh: String,
        textures: Vec<String>,
        rect: Rect,
        rotation: Vec2,
        frame: f32,
        clip: Option<[u32; 4]>,
    },
    Minimap {
        rect: Rect,
        clip: Option<[u32; 4]>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Batch(Batch),
    Special(Special),
}

/// Output of one frame. Keep it and [`clear`](Frame2d::clear) it before the next one, which
/// keeps the allocations. It is good for one frame only: later ones may move glyphs around in
/// the atlas.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame2d {
    pub vertices: Vec<Vertex2d>,
    pub indices: Vec<u32>,
    /// To be drawn in this order.
    pub steps: Vec<Step>,
}

impl Frame2d {
    pub fn clear(&mut self) {
        self.vertices.clear();
        self.indices.clear();
        self.steps.clear();
    }
}
