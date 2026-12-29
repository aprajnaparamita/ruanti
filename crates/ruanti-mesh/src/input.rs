//! The snapshot of the map that one mesh is made from.
use glam::{I16Vec3, IVec3};
use ruanti_types::{MAP_BLOCKSIZE, MapBlock, MapNode, NODES_PER_BLOCK, block_index};

const BLOCK: i32 = MAP_BLOCKSIZE as i32;

/// Position of the mesh chunk that holds a block, when chunks are `blocks` blocks wide.
pub fn chunk_of(block: I16Vec3, blocks: u8) -> I16Vec3 {
    let n = blocks.max(1) as i16;
    let f = |v: i16| v.div_euclid(n).saturating_mul(n);
    I16Vec3::new(f(block.x), f(block.y), f(block.z))
}

/// All nodes of a mesh chunk and the nodes around it, copied out of the map.
///
/// The border is one node thick, and two at the top: plants rooted in the topmost nodes stand in
/// the layer above and are lit by the one above that.
#[derive(Clone, Debug, PartialEq)]
pub struct MeshInput {
    /// Position of the first block, in blocks.
    pub block: I16Vec3,
    /// The node to draw cracks on, relative to the first node.
    pub crack: Option<I16Vec3>,
    side: u8,
    nodes: Vec<MapNode>,
}

impl MeshInput {
    /// Largest chunk that fits, in blocks per side.
    pub const MAX_BLOCKS: u8 = 15;

    fn empty(block: I16Vec3, side: u8) -> Self {
        let n = side as usize + 2;
        MeshInput {
            block,
            crack: None,
            side,
            nodes: vec![MapNode::IGNORE; n * (n + 1) * n],
        }
    }

    /// Copies a chunk of `blocks` blocks per side (1..=[`Self::MAX_BLOCKS`]) that starts at
    /// `block`. `get` returns the block at a position; missing ones read as "ignore".
    pub fn from_blocks<'a>(
        block: I16Vec3,
        blocks: u8,
        mut get: impl FnMut(I16Vec3) -> Option<&'a MapBlock>,
    ) -> Self {
        let blocks = blocks.clamp(1, Self::MAX_BLOCKS);
        let mut out = Self::empty(block, blocks * BLOCK as u8);
        let side = out.side as i32;
        let n = blocks as i32;
        // Part of a neighbour that is inside the snapshot, relative to the first node.
        let range = |b: i32, end: i32| (b * BLOCK).max(-1)..((b + 1) * BLOCK).min(end);
        for bz in -1..=n {
            for by in -1..=n {
                for bx in -1..=n {
                    let at = block.as_ivec3() + IVec3::new(bx, by, bz);
                    if at.cmplt(IVec3::splat(i16::MIN as i32)).any()
                        || at.cmpgt(IVec3::splat(i16::MAX as i32)).any()
                    {
                        continue;
                    }
                    let Some(src) = get(at.as_i16vec3()) else {
                        continue;
                    };
                    let src: &[MapNode; NODES_PER_BLOCK] = &src.nodes;
                    let xs = range(bx, side + 1);
                    for z in range(bz, side + 1) {
                        for y in range(by, side + 2) {
                            let from = block_index(
                                (xs.start - bx * BLOCK) as usize,
                                (y - by * BLOCK) as usize,
                                (z - bz * BLOCK) as usize,
                            );
                            let to = out.index(IVec3::new(xs.start, y, z));
                            out.nodes[to..to + xs.len()]
                                .copy_from_slice(&src[from..from + xs.len()]);
                        }
                    }
                }
            }
        }
        out
    }

    /// Fills a snapshot of `side` nodes per side from a function of the position relative to the
    /// first node, which also sees the border.
    pub fn from_fn(block: I16Vec3, side: u8, mut node: impl FnMut(IVec3) -> MapNode) -> Self {
        let side = side.clamp(1, Self::MAX_BLOCKS * BLOCK as u8);
        let mut out = Self::empty(block, side);
        let s = side as i32;
        let mut i = 0;
        for z in -1..=s {
            for y in -1..=s + 1 {
                for x in -1..=s {
                    out.nodes[i] = node(IVec3::new(x, y, z));
                    i += 1;
                }
            }
        }
        out
    }

    /// One node surrounded by air, as used for items and objects.
    pub(crate) fn single(node: MapNode) -> Self {
        Self::from_fn(I16Vec3::ZERO, 1, |p| {
            if p == IVec3::ZERO { node } else { MapNode::AIR }
        })
    }

    /// Nodes per side, without the border.
    pub fn side(&self) -> u8 {
        self.side
    }

    /// Absolute position of the first node.
    pub fn first_node(&self) -> IVec3 {
        self.block.as_ivec3() * BLOCK
    }

    /// A node by its position relative to the first one, border included.
    pub fn node(&self, p: IVec3) -> Option<MapNode> {
        let s = self.side as i32;
        let inside = p.cmpge(IVec3::NEG_ONE).all() && p.cmple(IVec3::new(s, s + 1, s)).all();
        inside.then(|| self.nodes[self.index(p)])
    }

    pub(crate) fn nodes(&self) -> &[MapNode] {
        &self.nodes
    }

    /// Distance between nodes that are neighbours in x, y and z.
    pub(crate) fn strides(&self) -> [isize; 3] {
        let n = self.side as isize + 2;
        [1, n, n * (n + 1)]
    }

    pub(crate) fn index(&self, p: IVec3) -> usize {
        let [_, dy, dz] = self.strides();
        (p.x as isize + 1 + (p.y as isize + 1) * dy + (p.z as isize + 1) * dz) as usize
    }

    /// A flat byte form for sending to a worker: 12 bytes and 4 per node.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(12 + self.nodes.len() * 4);
        for v in self.block.to_array() {
            out.extend_from_slice(&v.to_le_bytes());
        }
        // A crack outside the chunk draws nothing, so it need not survive.
        let side = 0..self.side as i16;
        let crack = self
            .crack
            .filter(|c| c.to_array().iter().all(|v| side.contains(v)));
        out.extend(crack.unwrap_or(I16Vec3::ZERO).to_array().map(|v| v as u8));
        out.push(crack.is_some() as u8);
        out.push(self.side);
        out.push(0);
        out.extend(self.nodes.iter().flat_map(|n| {
            let [a, b] = n.content.to_le_bytes();
            [a, b, n.param1, n.param2]
        }));
        out
    }

    pub fn from_bytes(data: &[u8]) -> Result<Self, crate::BytesError> {
        use crate::BytesError::*;
        let (head, body) = data.split_at_checked(12).ok_or(TooShort)?;
        let block =
            I16Vec3::from_array([0, 2, 4].map(|i| i16::from_le_bytes([head[i], head[i + 1]])));
        let side = head[10];
        if side == 0 || side > Self::MAX_BLOCKS * BLOCK as u8 {
            return Err(Invalid("side"));
        }
        let n = side as usize + 2;
        if body.len() != n * (n + 1) * n * 4 {
            return Err(TooShort);
        }
        let crack = I16Vec3::from_array([6, 7, 8].map(|i| head[i] as i16));
        Ok(MeshInput {
            block,
            crack: (head[9] != 0).then_some(crack),
            side,
            nodes: body
                .as_chunks()
                .0
                .iter()
                .map(|&[low, high, param1, param2]| MapNode {
                    content: u16::from_le_bytes([low, high]),
                    param1,
                    param2,
                })
                .collect(),
        })
    }
}
