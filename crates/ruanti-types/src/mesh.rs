//! What the mesher hands to the renderer.
//!
//! Node textures live in 2D array textures, one array per texture size. Animation frames take
//! consecutive layers, and the shader picks the frame from the time, so animated and still
//! tiles share a buffer and a draw call.
use crate::{Color, wire_enum};
use glam::{I16Vec3, Vec2, Vec3};

/// First layer of a texture inside one of the renderer's array textures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TextureRef {
    pub array: u16,
    pub layer: u16,
}

wire_enum! {
    /// Same meaning and order as Luanti's `MaterialType`.
    pub enum MaterialKind {
        Basic = 0, Alpha = 1, LiquidTransparent = 2, LiquidOpaque = 3, WavingLeaves = 4,
        WavingPlants = 5, Opaque = 6, WavingLiquidBasic = 7, WavingLiquidTransparent = 8,
        WavingLiquidOpaque = 9, Plain = 10, PlainAlpha = 11,
    }
}

impl MaterialKind {
    /// Needs blending and back-to-front order.
    pub fn is_transparent(self) -> bool {
        matches!(
            self,
            Self::Alpha | Self::PlainAlpha | Self::LiquidTransparent | Self::WavingLiquidTransparent
        )
    }
}

/// One texture layer of a tile, ready to draw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TileLayer {
    pub texture: TextureRef,
    pub material: MaterialKind,
    pub frame_count: u16,
    pub frame_length_ms: u16,
    /// Texture scale for world-aligned tiles, at least 1.
    pub scale: u8,
    pub backface_culling: bool,
    pub tileable_horizontal: bool,
    pub tileable_vertical: bool,
    /// Drawn slightly in front of the base layer (overlays).
    pub polygon_offset: bool,
    pub color: Color,
    /// `color` belongs to the tile and replaces the node's colour.
    pub has_color: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tile {
    /// Base and overlay.
    pub layers: [Option<TileLayer>; 2],
    pub world_aligned: bool,
    pub rotation: u8,
    pub emissive_light: u8,
}

/// 40 bytes, laid out for direct upload.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct Vertex {
    /// BS space, relative to the block's first node.
    pub pos: Vec3,
    pub normal: Vec3,
    pub uv: Vec2,
    /// RGBA. RGB is light times node colour; A is the share of daylight, as made by Luanti's
    /// `encode_light`.
    pub color: [u8; 4],
    /// Low 16 bits: array layer of the first frame. Bits 16..24: frame count.
    /// Bits 24..32: frame length in 1/32 s, at least 1 when animated.
    pub layer: u32,
}

/// Buffers with an equal key can share a material and a draw call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BufferKey {
    pub array: u16,
    pub material: MaterialKind,
    pub backface_culling: bool,
    pub polygon_offset: bool,
    pub clamp_u: bool,
    pub clamp_v: bool,
    /// 0 for normal faces. On the faces of the node being dug it is the texture scale (at least
    /// 1): multiply the uv by it to get the uv of the crack texture.
    pub crack: u8,
}

impl Default for BufferKey {
    fn default() -> Self {
        BufferKey {
            array: 0,
            material: MaterialKind::Basic,
            backface_culling: true,
            polygon_offset: false,
            clamp_u: false,
            clamp_v: false,
            crack: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct MeshBuffer {
    pub key: BufferKey,
    pub vertices: Vec<Vertex>,
    /// Clockwise is front-facing, as in Irrlicht.
    pub indices: Vec<u32>,
}

/// The mesh of one mesh chunk (one or more map blocks).
#[derive(Clone, Debug, Default)]
pub struct BlockMesh {
    /// Position in blocks.
    pub block: I16Vec3,
    pub buffers: Vec<MeshBuffer>,
    /// Bounding sphere, BS space, relative to the first node.
    pub center: Vec3,
    pub radius: f32,
    /// Which of the 6 sides can see each other through the block, for occlusion culling.
    /// Bit `a * 6 + b`; sides are +Y, -Y, +X, -X, +Z, -Z.
    pub visibility: u64,
}
