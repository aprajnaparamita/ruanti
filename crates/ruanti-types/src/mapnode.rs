use crate::NODES_PER_BLOCK;
use glam::I16Vec3;

pub const CONTENT_UNKNOWN: u16 = 125;
pub const CONTENT_AIR: u16 = 126;
pub const CONTENT_IGNORE: u16 = 127;

pub const LIGHT_MAX: u8 = 14;
pub const LIGHT_SUN: u8 = 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MapNode {
    pub content: u16,
    pub param1: u8,
    pub param2: u8,
}

impl MapNode {
    pub const IGNORE: MapNode = MapNode::new(CONTENT_IGNORE);
    pub const AIR: MapNode = MapNode::new(CONTENT_AIR);
    pub const fn new(content: u16) -> Self {
        MapNode { content, param1: 0, param2: 0 }
    }
}

impl Default for MapNode {
    fn default() -> Self {
        MapNode::IGNORE
    }
}

/// Metadata of one node: string fields plus an optional inventory.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodeMeta {
    pub fields: std::collections::HashMap<String, Vec<u8>>,
    /// Fields marked private by the server; still sent, never shown.
    pub private: std::collections::HashSet<String>,
    pub inventory: crate::Inventory,
}

/// A decoded 16x16x16 block. Index with [`block_index`].
#[derive(Clone, Debug)]
pub struct MapBlock {
    pub nodes: Box<[MapNode; NODES_PER_BLOCK]>,
    pub is_underground: bool,
    pub generated: bool,
    /// Bitmask of `lighting_complete`; `0xFFFF` when the format has none.
    pub lighting_complete: u16,
    /// Node metadata by position inside the block.
    pub meta: std::collections::HashMap<I16Vec3, NodeMeta>,
}

/// Index of a block-relative position (each axis 0..16). Order is Z, Y, X.
pub const fn block_index(x: usize, y: usize, z: usize) -> usize {
    z * 256 + y * 16 + x
}
