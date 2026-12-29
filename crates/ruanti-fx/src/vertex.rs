use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use ruanti_types::Color;
use std::ops::Range;

/// The one vertex format of this crate, 24 bytes, ready for upload.
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
#[repr(C)]
pub struct FxVertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    /// RGBA, sRGB encoded like everything in Luanti, alpha not premultiplied.
    pub color: [u8; 4],
}

impl FxVertex {
    pub fn new(pos: Vec3, uv: [f32; 2], color: Color) -> Self {
        FxVertex { pos: pos.to_array(), uv, color: color.rgba() }
    }
    pub fn position(&self) -> Vec3 {
        Vec3::from_array(self.pos)
    }
}

/// Index order of one quad.
pub const QUAD: [u32; 6] = [0, 1, 2, 2, 3, 0];

/// Extends an index buffer until it covers at least `quads` quads of four consecutive
/// vertices each. All quad lists of this crate can share one such buffer.
pub fn grow_quad_indices(indices: &mut Vec<u32>, quads: usize) {
    for q in indices.len() / 6..quads {
        indices.extend(QUAD.map(|i| q as u32 * 4 + i));
    }
}

/// The part of the shared quad indices that draws these quads.
pub fn quad_index_range(quads: &Range<u32>) -> Range<u32> {
    quads.start * 6..quads.end * 6
}
