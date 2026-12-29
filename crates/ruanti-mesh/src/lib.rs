//! Turns nodes, items and objects into triangles, the way Luanti 5.17 does.
//!
//! - [`NodeVisuals`] resolves node definitions to textures, materials and meshes, once.
//! - [`MeshInput`] is a copy of a piece of the map, [`generate`] makes a [`BlockMesh`] of it.
//!   Both have a byte form for web workers, see [`bytes`].
//! - [`TransparentSorter`] orders blended triangles for a camera position.
//! - [`item`] and [`object`] make meshes for inventory slots, the hand and entities.
//!
//! Positions are in BS units, left-handed, and clockwise triangles face the viewer.
//!
//! [`BlockMesh`]: ruanti_types::BlockMesh

#[cfg(target_endian = "big")]
compile_error!("vertex data is exchanged as little-endian bytes");

pub mod bytes;
mod collector;
mod dirs;
mod generate;
mod input;
pub mod item;
mod light;
mod node;
pub mod object;
mod transparent;
pub mod visibility;
mod visuals;

pub use bytes::{BlockMeshView, BufferView, BytesError, mesh_to_bytes};
pub use generate::{MeshSettings, generate};
pub use input::{MeshInput, chunk_of};
pub use light::{
    LightCurve, LightPair, LightTable, apply_face_shading, encode_light, final_color,
    sunlight_color,
};
pub use transparent::{DrawRun, SortedTriangles, TransparentSorter};
pub use visuals::{
    AutoscaleMode, Image, LeavesStyle, MeshPart, MeshProvider, NodeMesh, NodeVisual, NodeVisuals,
    Palette, RequiredTextures, TextureProvider, TextureSettings, WorldAlignMode, animation_frames,
    palette_from_image,
};
