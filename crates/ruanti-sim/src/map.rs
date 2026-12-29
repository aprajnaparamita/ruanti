//! Block storage: node access, unloading, and which meshes a change affects.

use crate::light::{self, LightBank, LightingFlags};
use crate::math::{block_and_offset, block_of};
use glam::I16Vec3;
use ruanti_types::{
    CONTENT_AIR, CONTENT_IGNORE, MapBlock, MapNode, NodeDefs, NodeMeta, block_index,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{BuildHasherDefault, Hasher};

/// Multiplicative hasher for positions; the default one is slow for per-node lookups.
#[derive(Clone, Copy, Default)]
pub struct PosHasher(u64);

impl Hasher for PosHasher {
    fn finish(&self) -> u64 {
        // The table uses the top bits, which the multiplication mixes best.
        self.0 ^ (self.0 >> 29)
    }
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.write_u64(*b as u64);
        }
    }
    fn write_i16(&mut self, v: i16) {
        self.write_u64(v as u16 as u64);
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(21) ^ v).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

pub type PosMap<T> = HashMap<I16Vec3, T, BuildHasherDefault<PosHasher>>;
pub type PosSet = HashSet<I16Vec3, BuildHasherDefault<PosHasher>>;

/// A loaded block with the bookkeeping needed to age it out.
#[derive(Clone, Debug)]
pub struct Block {
    data: MapBlock,
    /// Nodes that are not air; zero means nothing to draw or collide with.
    solid_count: u16,
    usage_timer: f32,
    pins: u32,
}

impl Block {
    fn new(data: MapBlock) -> Self {
        let solid_count = data.nodes.iter().filter(|n| n.content != CONTENT_AIR).count() as u16;
        Block { data, solid_count, usage_timer: 0.0, pins: 0 }
    }
    /// The block as received, plus later node changes.
    pub fn data(&self) -> &MapBlock {
        &self.data
    }
    /// Node at a position inside the block; only the low four bits of each axis count.
    pub fn node(&self, rel: I16Vec3) -> MapNode {
        self.data.nodes[rel_index(rel)]
    }
    /// Every node is air.
    pub fn is_air(&self) -> bool {
        self.solid_count == 0
    }
    /// Seconds since the block was last in use.
    pub fn usage_timer(&self) -> f32 {
        self.usage_timer
    }

    pub(crate) fn set_node(&mut self, rel: I16Vec3, n: MapNode) {
        let slot = &mut self.data.nodes[rel_index(rel)];
        self.solid_count -= (slot.content != CONTENT_AIR) as u16;
        self.solid_count += (n.content != CONTENT_AIR) as u16;
        *slot = n;
    }
    pub(crate) fn mark_light_incomplete(&mut self, bank: LightBank, dir: u8) {
        self.data.lighting_complete &= !(1 << (dir + if bank == LightBank::Night { 6 } else { 0 }));
    }
}

fn rel_index(rel: I16Vec3) -> usize {
    block_index((rel.x & 15) as usize, (rel.y & 15) as usize, (rel.z & 15) as usize)
}

/// All loaded blocks.
#[derive(Clone, Debug, Default)]
pub struct Map {
    blocks: PosMap<Block>,
}

impl Map {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.blocks.len()
    }
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
    pub fn iter(&self) -> impl Iterator<Item = (I16Vec3, &Block)> {
        self.blocks.iter().map(|(p, b)| (*p, b))
    }

    pub fn block(&self, bp: I16Vec3) -> Option<&Block> {
        self.blocks.get(&bp)
    }
    pub(crate) fn block_mut(&mut self, bp: I16Vec3) -> Option<&mut Block> {
        self.blocks.get_mut(&bp)
    }

    /// Store a block sent by the server, replacing what was there.
    pub fn insert_block(&mut self, bp: I16Vec3, data: MapBlock) {
        let mut block = Block::new(data);
        if let Some(old) = self.blocks.get(&bp) {
            block.pins = old.pins;
        }
        self.blocks.insert(bp, block);
    }

    pub fn remove_block(&mut self, bp: I16Vec3) -> Option<MapBlock> {
        self.blocks.remove(&bp).map(|b| b.data)
    }

    pub fn clear(&mut self) {
        self.blocks.clear();
    }

    /// `None` when the block is not loaded.
    pub fn try_node(&self, p: I16Vec3) -> Option<MapNode> {
        let (bp, rel) = block_and_offset(p);
        Some(self.blocks.get(&bp)?.node(rel))
    }

    /// Node at a position, `IGNORE` where nothing is loaded.
    pub fn node(&self, p: I16Vec3) -> MapNode {
        self.try_node(p).unwrap_or(MapNode::IGNORE)
    }

    /// Overwrite a node without touching light or metadata.
    ///
    /// Returns false when the block is not loaded or the node is `IGNORE`, which must
    /// never be placed.
    pub fn set_node_raw(&mut self, p: I16Vec3, n: MapNode) -> bool {
        let (bp, rel) = block_and_offset(p);
        if n.content == CONTENT_IGNORE {
            return false;
        }
        match self.blocks.get_mut(&bp) {
            Some(b) => {
                b.set_node(rel, n);
                true
            }
            None => false,
        }
    }

    /// Place a node and recompute light around it (`addNodeAndUpdate`).
    ///
    /// Returns the blocks whose nodes or light changed; empty when the position is not
    /// loaded.
    pub fn add_node(
        &mut self,
        defs: &NodeDefs,
        p: I16Vec3,
        mut n: MapNode,
        keep_metadata: bool,
    ) -> Vec<I16Vec3> {
        let (bp, rel) = block_and_offset(p);
        let Some(block) = self.blocks.get_mut(&bp) else { return Vec::new() };
        let old = block.node(rel);
        if !keep_metadata {
            block.data.meta.remove(&rel);
        }
        if n.content == CONTENT_IGNORE {
            log::warn!("refusing to place an \"ignore\" node at {p}");
            return Vec::new();
        }
        let flags = LightingFlags::of(defs.get(n.content));
        let old_flags = LightingFlags::of(defs.get(old.content));
        if flags == old_flags {
            for bank in LightBank::BOTH {
                light::set_light(&mut n, bank, light::raw_light(old, bank, old_flags), flags);
            }
            block.set_node(rel, n);
            vec![bp]
        } else {
            for bank in LightBank::BOTH {
                light::set_light(&mut n, bank, 0, flags);
            }
            block.set_node(rel, n);
            crate::light_update::update_lighting(self, defs, &[(p, old)])
        }
    }

    /// Replace a node with air.
    pub fn remove_node(&mut self, defs: &NodeDefs, p: I16Vec3) -> Vec<I16Vec3> {
        self.add_node(defs, p, MapNode::AIR, false)
    }

    pub fn meta(&self, p: I16Vec3) -> Option<&NodeMeta> {
        let (bp, rel) = block_and_offset(p);
        self.blocks.get(&bp)?.data.meta.get(&rel)
    }

    /// Mutable metadata, for predicting inventory moves in nodes.
    pub fn meta_mut(&mut self, p: I16Vec3) -> Option<&mut NodeMeta> {
        let (bp, rel) = block_and_offset(p);
        self.blocks.get_mut(&bp)?.data.meta.get_mut(&rel)
    }

    /// Returns false when the block is not loaded.
    pub fn set_meta(&mut self, p: I16Vec3, meta: NodeMeta) -> bool {
        let (bp, rel) = block_and_offset(p);
        match self.blocks.get_mut(&bp) {
            Some(b) => {
                b.data.meta.insert(rel, meta);
                true
            }
            None => false,
        }
    }

    /// Keep a block loaded while something (a mesh job) uses it.
    pub fn pin(&mut self, bp: I16Vec3) {
        if let Some(b) = self.blocks.get_mut(&bp) {
            b.pins += 1;
        }
    }
    pub fn unpin(&mut self, bp: I16Vec3) {
        if let Some(b) = self.blocks.get_mut(&bp) {
            b.pins = b.pins.saturating_sub(1);
        }
    }

    /// Reset the age of blocks that are in view range or drawn.
    pub fn touch(&mut self, bp: I16Vec3) {
        if let Some(b) = self.blocks.get_mut(&bp) {
            b.usage_timer = 0.0;
        }
    }

    /// Reset the age of every block whose centre is within `range` nodes of `camera`
    /// (BS space).
    pub fn touch_in_range(&mut self, camera: glam::Vec3, range: f32) {
        use ruanti_types::BS;
        let max_sq = (range * BS) * (range * BS);
        for (bp, b) in &mut self.blocks {
            let center = (bp.as_vec3() * 16.0 + glam::Vec3::splat(7.5)) * BS;
            if center.distance_squared(camera) <= max_sq {
                b.usage_timer = 0.0;
            }
        }
    }

    /// Age all blocks and drop those that are too old or over the limit, oldest first.
    ///
    /// The returned positions are to be reported to the server as deleted.
    pub fn unload(&mut self, dtime: f32, timeout: f32, max_blocks: Option<usize>) -> Vec<I16Vec3> {
        let mut by_age: Vec<(f32, I16Vec3, bool)> = self
            .blocks
            .iter_mut()
            .map(|(p, b)| {
                b.usage_timer += dtime;
                (b.usage_timer, *p, b.pins != 0)
            })
            .collect();
        by_age.sort_unstable_by(|a, b| {
            b.0.total_cmp(&a.0).then_with(|| a.1.to_array().cmp(&b.1.to_array()))
        });
        let mut removed = Vec::new();
        let total = by_age.len();
        for (i, (age, p, pinned)) in by_age.into_iter().enumerate() {
            // Pinned blocks count as handled, so they do not make others go instead.
            let over_limit = max_blocks.is_some_and(|m| total - i > m);
            if !over_limit && age <= timeout {
                break;
            }
            if !pinned {
                self.blocks.remove(&p);
                removed.push(p);
            }
        }
        removed
    }
}

/// How often the reference runs [`Map::unload`], in seconds.
pub const UNLOAD_INTERVAL: f32 = 5.25;
/// Default of `client_unload_unused_data_timeout`, in seconds.
pub const DEFAULT_UNLOAD_TIMEOUT: f32 = 600.0;
/// Default of `client_mapblock_limit`.
pub const DEFAULT_BLOCK_LIMIT: i32 = 7500;
/// Longest list a got/deleted blocks packet can hold.
pub const MAX_BLOCKS_PER_REPORT: usize = 255;

/// Block limit for a view range in nodes: the setting, but never less than what the
/// view needs. A negative setting means no limit.
pub fn block_limit(setting: i32, view_range: f32) -> Option<usize> {
    if setting < 0 {
        return None;
    }
    // Very large ranges would make the limit useless on small machines.
    let r = (view_range.min(200.0) / 16.0).ceil();
    let needed = (4.0 / 3.0) * std::f32::consts::PI * r * r * r;
    Some((needed as i32).max(setting) as usize)
}

const DIRS_6: [I16Vec3; 6] =
    [I16Vec3::Z, I16Vec3::Y, I16Vec3::X, I16Vec3::NEG_Z, I16Vec3::NEG_Y, I16Vec3::NEG_X];

/// One mesh to build.
#[derive(Clone, Debug, PartialEq)]
pub struct MeshJob {
    pub block: I16Vec3,
    /// The player caused it; do it before anything else.
    pub urgent: bool,
    /// The server waits for a "got block" message once the mesh is done.
    pub ack: bool,
}

/// Blocks waiting for a new mesh, without duplicates.
#[derive(Clone, Debug, Default)]
pub struct MeshQueue {
    order: VecDeque<I16Vec3>,
    jobs: PosMap<MeshJob>,
}

impl MeshQueue {
    pub fn len(&self) -> usize {
        self.jobs.len()
    }
    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }

    /// Queue one block. `from_neighbor` jobs are dropped for blocks that are all air,
    /// which cannot become visible because of a neighbour.
    pub fn add(&mut self, map: &Map, bp: I16Vec3, ack: bool, urgent: bool, from_neighbor: bool) {
        let Some(block) = map.block(bp) else { return };
        if let Some(job) = self.jobs.get_mut(&bp) {
            job.ack |= ack;
            job.urgent |= urgent;
            return;
        }
        if from_neighbor && block.is_air() {
            return;
        }
        self.jobs.insert(bp, MeshJob { block: bp, urgent, ack });
        self.order.push_back(bp);
    }

    /// Queue a block whose content changed, and the neighbours that show it.
    ///
    /// Smooth lighting samples nodes across edges and corners, so it needs all 26.
    pub fn add_with_neighbors(
        &mut self,
        map: &Map,
        bp: I16Vec3,
        ack: bool,
        urgent: bool,
        smooth_lighting: bool,
    ) {
        if map.block(bp).is_none() {
            return;
        }
        self.add(map, bp, ack, urgent, false);
        if smooth_lighting {
            for z in -1..=1 {
                for y in -1..=1 {
                    for x in -1..=1 {
                        let d = I16Vec3::new(x, y, z);
                        if d != I16Vec3::ZERO {
                            self.add(map, bp.saturating_add(d), false, urgent, true);
                        }
                    }
                }
            }
        } else {
            for d in DIRS_6 {
                self.add(map, bp.saturating_add(d), false, urgent, true);
            }
        }
    }

    /// Queue the meshes that draw one node, for the crack overlay.
    pub fn add_for_node(&mut self, map: &Map, p: I16Vec3) {
        let (bp, rel) = block_and_offset(p);
        self.add(map, bp, false, true, false);
        // Faces on the leading edge belong to the previous block's mesh.
        for (on_edge, d) in
            [(rel.x == 0, I16Vec3::NEG_X), (rel.y == 0, I16Vec3::NEG_Y), (rel.z == 0, I16Vec3::NEG_Z)]
        {
            if on_edge {
                self.add(map, bp.saturating_add(d), false, true, false);
            }
        }
    }

    /// Next job: urgent ones first, otherwise in order of arrival.
    pub fn pop(&mut self) -> Option<MeshJob> {
        let i = self
            .order
            .iter()
            .position(|p| self.jobs.get(p).is_some_and(|j| j.urgent))
            .unwrap_or(0);
        let p = self.order.remove(i)?;
        self.jobs.remove(&p)
    }

    pub fn clear(&mut self) {
        self.order.clear();
        self.jobs.clear();
    }
}

/// The digging crack shown on one node.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Crack {
    pub shown: Option<(i32, I16Vec3)>,
}

impl Crack {
    /// Change the crack; a negative level hides it.
    ///
    /// Only appearing, disappearing and moving need new meshes: the level itself is a
    /// texture change.
    pub fn set(&mut self, map: &Map, queue: &mut MeshQueue, level: i32, p: I16Vec3) {
        let old = self.shown;
        self.shown = (level >= 0).then_some((level, p));
        if let Some((_, old_p)) = old
            && self.shown.is_none_or(|(_, p)| p != old_p)
        {
            queue.add_for_node(map, old_p);
        }
        if level >= 0 && old.is_none_or(|(_, old_p)| old_p != p) {
            queue.add_for_node(map, p);
        }
    }
}

/// Block holding a node; a convenience for callers that only queue meshes.
pub fn block_pos(p: I16Vec3) -> I16Vec3 {
    block_of(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, block_filled};

    #[test]
    fn missing_blocks_are_ignore_and_not_writable() {
        let mut map = Map::new();
        let defs = NodeDefs::default();
        assert_eq!(map.node(I16Vec3::ZERO), MapNode::IGNORE);
        assert!(map.add_node(&defs, I16Vec3::ZERO, MapNode::AIR, false).is_empty());
        assert!(!map.set_node_raw(I16Vec3::ZERO, MapNode::AIR));
    }

    #[test]
    fn air_state_follows_changes() {
        let (defs, ids) = testing::defs();
        let mut map = Map::new();
        map.insert_block(I16Vec3::ZERO, block_filled(MapNode::AIR));
        assert!(map.block(I16Vec3::ZERO).unwrap().is_air());
        let p = I16Vec3::new(3, 4, 5);
        map.add_node(&defs, p, MapNode::new(ids.stone), false);
        assert!(!map.block(I16Vec3::ZERO).unwrap().is_air());
        map.remove_node(&defs, p);
        assert!(map.block(I16Vec3::ZERO).unwrap().is_air());
    }

    #[test]
    fn metadata_is_dropped_unless_swapping() {
        let (defs, ids) = testing::defs();
        let mut map = Map::new();
        map.insert_block(I16Vec3::ZERO, block_filled(MapNode::AIR));
        let p = I16Vec3::ONE;
        assert!(map.set_meta(p, NodeMeta::default()));
        map.add_node(&defs, p, MapNode::new(ids.stone), true);
        assert!(map.meta(p).is_some());
        map.add_node(&defs, p, MapNode::new(ids.stone), false);
        assert!(map.meta(p).is_none());
    }

    #[test]
    fn unload_takes_oldest_first_and_skips_pinned() {
        let mut map = Map::new();
        for x in 0..4 {
            map.insert_block(I16Vec3::new(x, 0, 0), block_filled(MapNode::AIR));
            assert!(map.unload(1.0, 600.0, None).is_empty());
        }
        map.pin(I16Vec3::ZERO);
        // Ages are now 4, 3, 2, 1; two over the limit, one of them pinned.
        assert_eq!(map.unload(0.0, 600.0, Some(2)), [I16Vec3::new(1, 0, 0)]);
        map.unpin(I16Vec3::ZERO);
        map.touch(I16Vec3::new(2, 0, 0));
        assert_eq!(map.unload(0.0, 0.5, None), [I16Vec3::ZERO, I16Vec3::new(3, 0, 0)]);
        assert_eq!(map.len(), 1);
    }

    #[test]
    fn mesh_queue_merges_and_orders() {
        let (defs, ids) = testing::defs();
        let mut map = Map::new();
        for x in -1..=1 {
            map.insert_block(I16Vec3::new(x, 0, 0), block_filled(MapNode::AIR));
        }
        map.add_node(&defs, I16Vec3::new(20, 0, 0), MapNode::new(ids.stone), false);
        let mut q = MeshQueue::default();
        q.add_with_neighbors(&map, I16Vec3::ZERO, true, false, true);
        // The all-air neighbour at x = -1 is skipped, missing ones as well.
        assert_eq!(q.len(), 2);
        q.add_for_node(&map, I16Vec3::new(16, 5, 5));
        assert_eq!(q.len(), 2);
        let first = q.pop().unwrap();
        assert_eq!(first, MeshJob { block: I16Vec3::ZERO, urgent: true, ack: true });
        assert_eq!(q.pop().unwrap().block, I16Vec3::X);
        assert!(q.pop().is_none());
    }

    #[test]
    fn crack_remeshes_only_on_moves() {
        let mut map = Map::new();
        map.insert_block(I16Vec3::ZERO, block_filled(MapNode::AIR));
        let (mut q, mut crack) = (MeshQueue::default(), Crack::default());
        let p = I16Vec3::ONE;
        crack.set(&map, &mut q, 0, p);
        assert!(q.pop().is_some());
        crack.set(&map, &mut q, 1, p);
        assert!(q.is_empty());
        crack.set(&map, &mut q, -1, p);
        assert!(q.pop().is_some());
    }

    #[test]
    fn limit_covers_the_view() {
        // 200 nodes are 13 blocks: 4/3 pi 13^3 = 9202.77.
        assert_eq!(block_limit(7500, 1000.0), Some(9202));
        assert_eq!(block_limit(7500, 100.0), Some(7500));
        assert_eq!(block_limit(-1, 100.0), None);
    }
}
