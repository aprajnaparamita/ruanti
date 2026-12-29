//! The walk that finds the blocks to draw.
use super::{
    BlockSource, CullCamera, CullSettings, Frustum, SIDE, block_at, cell_size, node_at,
    world_sphere,
};
use glam::{I16Vec3, IVec3, Vec3};
use ruanti_types::BS;
use std::cmp::Reverse;
use std::collections::VecDeque;

/// Added to the radius of everything while a list is made, because the camera may turn and move
/// until the next one.
const FRUSTUM_MARGIN: f32 = 30.0 * BS;
/// Luanti's `Camera::updateViewingRange` allows no longer range, in nodes. Here the limit also
/// keeps the memory of a walk within bounds.
const MAX_RANGE: f32 = 6000.0;
/// Testing cells of this many blocks per side for occlusion costs more than it saves.
const UNTESTED_CELL_SIZE: i32 = 4;
/// Blocks between the middle of the map and its edge, where node coordinates reach 16 bits.
const MAP_EDGE: IVec3 = IVec3::splat(2048);

/// How the culler finds blocks (Luanti's setting `occlusion_culler`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CullMethod {
    /// `bfs`: walks outwards from the camera and does not get behind solid blocks.
    #[default]
    BreadthFirst,
    /// `loops`: looks at every loaded block in range, and only the raytraced test hides any.
    Loops,
}

/// What a walk met.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CullStats {
    /// Blocks looked at, loaded or not. With meshes of several blocks, a walk counts cells.
    pub visited: u32,
    /// Those of them that are in viewing range and have a mesh.
    pub in_range_with_mesh: u32,
    /// Blocks in range that are outside of the picture, loaded or not.
    pub frustum_culled: u32,
    /// Blocks hidden according to [`BlockSource::is_mesh_occluded`].
    pub occlusion_culled: u32,
    /// Blocks in the list.
    pub drawn: u32,
}

/// Builds the draw list, a bounded number of blocks per call, so that a long walk can be spread
/// over several frames.
#[derive(Debug, Default)]
pub struct Culler {
    method: CullMethod,
    walk: Option<Walk>,
    /// Where to look next: cells while walking, blocks while going through all of them.
    queue: VecDeque<I16Vec3>,
    entered: EnteredCells,
    /// List and numbers of the walk that is under way.
    next_list: Vec<I16Vec3>,
    next_stats: CullStats,
    /// Those of the last complete one.
    list: Vec<I16Vec3>,
    stats: CullStats,
}

/// What stays the same during one walk.
#[derive(Clone, Copy, Debug)]
struct Walk {
    route: Route,
    frustum: Frustum,
    range: ViewRange,
    camera_node: IVec3,
    camera_block: IVec3,
    camera_cell: IVec3,
    cell_size: i32,
    occlusion_culling: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Route {
    /// Needs to ask the source first whether it can list its blocks.
    ListIfPossible,
    Outwards,
    Listed,
}

impl Culler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes effect when the next walk begins.
    pub fn set_method(&mut self, method: CullMethod) {
        self.method = method;
    }

    /// Starts a new walk; an unfinished one is dropped. While the camera turns a new list is due
    /// every few frames, so if walks take longer than that and each is dropped for the next, the
    /// list never changes. Finish a walk first ([`is_walking`](Self::is_walking)), or give
    /// [`step`](Self::step) a larger budget.
    pub fn begin(&mut self, camera: &CullCamera, settings: &CullSettings) {
        let camera_node = node_at(camera.position);
        let camera_block = block_at(camera_node);
        let cell_size = cell_size(settings.mesh_cell_size);
        let list_all = settings.range_all || self.method == CullMethod::Loops;
        let walk = Walk {
            route: if list_all { Route::ListIfPossible } else { Route::Outwards },
            frustum: Frustum::new(camera),
            range: ViewRange::new(camera.position, settings),
            camera_node,
            camera_block,
            camera_cell: camera_block.div_euclid(IVec3::splat(cell_size)),
            cell_size,
            occlusion_culling: settings.occlusion_culling
                && !settings.range_all
                && !settings.camera_in_solid
                && cell_size < UNTESTED_CELL_SIZE,
        };
        self.queue.clear();
        self.next_list.clear();
        self.next_stats = CullStats::default();
        self.walk = Some(walk);
        if walk.route == Route::Outwards {
            self.start_outwards(&walk);
        }
    }

    /// Whether a walk has begun and is not complete yet.
    pub fn is_walking(&self) -> bool {
        self.walk.is_some()
    }

    /// Visits up to `budget` blocks. True when the list is complete (also when nothing was
    /// begun). How the visits are divided among calls does not change the list, as long as the
    /// source stays the same.
    pub fn step(&mut self, source: &dyn BlockSource, budget: usize) -> bool {
        let Some(mut walk) = self.walk else { return true };
        if walk.route == Route::ListIfPossible {
            if let Some(blocks) = source.loaded_blocks() {
                self.queue.extend(blocks);
                walk.route = Route::Listed;
            } else {
                self.start_outwards(&walk);
                walk.route = Route::Outwards;
            }
            self.walk = Some(walk);
        }
        for _ in 0..budget {
            let Some(next) = self.queue.pop_front() else { break };
            if walk.route == Route::Listed {
                self.visit_listed(&walk, source, next);
            } else {
                self.visit_cell(&walk, source, next.as_ivec3());
            }
        }
        if !self.queue.is_empty() {
            return false;
        }
        self.finish(&walk, source);
        true
    }

    /// The last complete list, far to near as seen from the block the camera was in when the walk
    /// began. Luanti draws solid things from the back of the list and blended things from the
    /// front.
    ///
    /// The list has blocks around the edges of the picture that are not in it, so check each with
    /// [`Frustum::culls_mesh`]. A block may have lost its mesh since the list was made.
    pub fn draw_list(&self) -> &[I16Vec3] {
        &self.list
    }

    /// Numbers of the walk that made [`draw_list`](Self::draw_list).
    pub fn stats(&self) -> CullStats {
        self.stats
    }

    fn start_outwards(&mut self, walk: &Walk) {
        let cell = |block: IVec3| block.div_euclid(IVec3::splat(walk.cell_size));
        // Cells at the end of the box may stick out of it, and the walk may take one step more.
        self.entered.reset(cell(walk.range.first), cell(walk.range.last) + 1);
        *self.entered.at(walk.camera_cell) = ALL_AXES;
        self.queue.push_back(walk.camera_cell.as_i16vec3());
    }

    /// One iteration of the breadth-first loop in `ClientMap::updateDrawList`.
    fn visit_cell(&mut self, walk: &Walk, source: &dyn BlockSource, cell: IVec3) {
        self.next_stats.visited += 1;
        let size = walk.cell_size;
        let block = cell * size;
        if block.cmplt(-MAP_EDGE).any() || block.cmpge(MAP_EDGE).any() {
            return;
        }
        let pos = block.as_i16vec3();
        let info = source.block(pos);
        let mesh = info.and_then(|info| info.mesh);

        // A cell without a mesh counts with all of its volume, so that sight can cross it.
        let whole_cell = || {
            let nodes = (size * SIDE) as f32;
            (Vec3::splat((nodes * 0.5 - 0.5) * BS), 0.87 * size as f32 * SIDE as f32 * BS)
        };
        let (center, radius) = world_sphere(block, mesh.unwrap_or_else(whole_cell));
        if center.distance(walk.camera_node.as_vec3() * BS) > walk.range.radius + radius {
            return;
        }
        self.next_stats.in_range_with_mesh += u32::from(mesh.is_some());
        if walk.frustum.culls(center, radius + FRUSTUM_MARGIN) {
            self.next_stats.frustum_culled += 1;
            return;
        }
        let entered = *self.entered.at(cell);
        // What sight has reached across all three axes is most likely visible: save the rays.
        if walk.occlusion_culling
            && info.is_some()
            && entered != ALL_AXES
            && source.is_mesh_occluded(pos, walk.camera_node)
        {
            self.next_stats.occlusion_culled += 1;
            return;
        }
        if mesh.is_some() {
            self.next_list.push(pos);
        }

        let open = match info {
            Some(info) if walk.occlusion_culling => !info.solid_sides,
            _ => !0,
        };
        // From the camera to the middle of the cell, times two to stay with whole numbers.
        let to_middle = 2 * (block * SIDE - walk.camera_node) + size * SIDE - 1;
        let exits = exits(cell - walk.camera_cell, to_middle, entered, open);
        for axis in 0..3 {
            if exits & low_side(axis) != 0 && block[axis] > walk.range.first[axis] {
                self.enter(cell, axis, -1);
            }
            if exits & high_side(axis) != 0 && block[axis] < walk.range.last[axis] {
                self.enter(cell, axis, 1);
            }
        }
    }

    /// Lets sight into the neighbour of a cell.
    fn enter(&mut self, mut cell: IVec3, axis: usize, step: i32) {
        cell[axis] += step;
        let entered = self.entered.at(cell);
        // One place in the queue is enough. All neighbours that can let sight into this cell are
        // one step nearer to the camera, so they are visited before it, and it will know all the
        // ways in when its turn comes.
        if *entered == 0 {
            self.queue.push_back(cell.as_i16vec3());
        }
        *entered |= 1 << axis;
    }

    /// One iteration of the loop over all blocks in `ClientMap::updateDrawList`.
    fn visit_listed(&mut self, walk: &Walk, source: &dyn BlockSource, pos: I16Vec3) {
        // Blocks can be unloaded between two steps.
        let Some(info) = source.block(pos) else { return };
        self.next_stats.visited += 1;
        if !walk.range.contains(pos, info.mesh) {
            return;
        }
        self.next_stats.in_range_with_mesh += u32::from(info.mesh.is_some());
        let block = pos.as_ivec3();
        let (center, radius) = world_sphere(block, info.mesh.unwrap_or(MIDDLE_OF_BLOCK));
        if walk.frustum.culls(center, radius + FRUSTUM_MARGIN) {
            self.next_stats.frustum_culled += 1;
            return;
        }
        if walk.occlusion_culling && source.is_mesh_occluded(pos, walk.camera_node) {
            self.next_stats.occlusion_culled += 1;
            return;
        }
        if walk.cell_size > 1 {
            // Any block that shows brings in the mesh of its cell.
            let first = block.div_euclid(IVec3::splat(walk.cell_size)) * walk.cell_size;
            self.next_list.push(first.as_i16vec3());
        } else if info.mesh.is_some() {
            self.next_list.push(pos);
        }
    }

    fn finish(&mut self, walk: &Walk, source: &dyn BlockSource) {
        sort_far_to_near(&mut self.next_list, walk.camera_block);
        if walk.route == Route::Listed && walk.cell_size > 1 {
            self.next_list.dedup();
            self.next_list.retain(|&pos| source.block(pos).is_some_and(|info| info.mesh.is_some()));
        }
        self.next_stats.drawn = self.next_list.len() as u32;
        self.stats = self.next_stats;
        std::mem::swap(&mut self.list, &mut self.next_list);
        self.walk = None;
    }
}

/// Luanti's `MapBlockComparer`: the greatest distance from the camera's block first, and among
/// equals the greatest x, then y, then z. (Luanti squares the distance in 16 bits, so its order
/// goes wrong beyond 181 blocks. This one does not.)
fn sort_far_to_near(blocks: &mut [I16Vec3], camera_block: IVec3) {
    let camera_block = camera_block.as_i64vec3();
    blocks.sort_unstable_by_key(|block| {
        Reverse((block.as_i64vec3().distance_squared(camera_block), block.to_array()))
    });
}

/// The viewing range as Luanti tests it for blocks it does not find by walking: from the exact
/// position of the camera, and a block without a mesh counts as the point in its middle.
#[derive(Clone, Copy, Debug)]
pub struct ViewRange {
    camera: Vec3,
    /// BS units.
    radius: f32,
    /// `range_all`: everything is in range.
    unlimited: bool,
    /// The box of blocks around the range, both ends included.
    first: IVec3,
    last: IVec3,
}

/// Bounding sphere of a block without a mesh, for [`ViewRange`].
const MIDDLE_OF_BLOCK: (Vec3, f32) = (Vec3::splat((SIDE as f32 * 0.5 - 0.5) * BS), 0.0);

impl ViewRange {
    pub fn new(camera_position: Vec3, settings: &CullSettings) -> Self {
        let range = settings.wanted_range.clamp(0.0, MAX_RANGE);
        // `ClientMap::getBlocksInViewRange`. The divisions round towards zero, not down; the box
        // is made larger to make up for that.
        let camera_node = node_at(camera_position);
        let reach = range as i32;
        ViewRange {
            camera: camera_position,
            radius: range * BS,
            unlimited: settings.range_all,
            first: (camera_node - reach) / SIDE - 3,
            last: (camera_node + reach) / SIDE + 1,
        }
    }

    /// Whether a loaded block is in range (`ClientMap::touchMapBlocks`). `mesh` is that of
    /// [`super::BlockInfo`]. Luanti unloads blocks that have not been in range for a while, see
    /// [`super::UpdateTrigger::needs_touch`].
    pub fn contains(&self, block: I16Vec3, mesh: Option<(Vec3, f32)>) -> bool {
        if self.unlimited {
            return true;
        }
        let block = block.as_ivec3();
        // Whole columns of blocks are left out first.
        let column = |axis: usize| (self.first[axis]..=self.last[axis]).contains(&block[axis]);
        let (center, radius) = world_sphere(block, mesh.unwrap_or(MIDDLE_OF_BLOCK));
        column(0) && column(2) && center.distance(self.camera) <= self.radius + radius
    }
}

/// One bit for each axis: x = 1, y = 2, z = 4.
const ALL_AXES: u8 = 7;

/// The bits of `solid_sides` for the two sides across an axis.
fn low_side(axis: usize) -> u8 {
    1 << (2 * axis)
}

fn high_side(axis: usize) -> u8 {
    2 << (2 * axis)
}

/// The sides through which sight leaves a cell, with the bits of `solid_sides`.
///
/// Sight only ever moves away from the camera: it comes in through the near sides, which face the
/// camera, and goes out through the far sides.
///
/// - `look`: from the camera's cell to this one. On an axis where this is 0 the cell is level with
///   the camera, so both sides are far sides.
/// - `to_middle`: from the camera to the middle of the cell, to any scale.
/// - `entered`: the axes across which the neighbours let sight into this cell.
/// - `open`: the sides of the cell that are not solid.
fn exits(look: IVec3, to_middle: IVec3, entered: u8, open: u8) -> u8 {
    // The axes across which sight not only reaches the cell but gets past its near side too. In
    // the camera's own cell it starts inside.
    let inside = (0..3).filter(|&axis| {
        let near_side = match look[axis] {
            1.. => low_side(axis),
            0 => 0,
            _ => high_side(axis),
        };
        look == IVec3::ZERO || open & near_side != 0
    });
    let inside = entered & inside.fold(0, |axes, axis| axes | 1 << axis);

    // The axis the view mostly follows; none if two are equal.
    let size = to_middle.abs();
    let main_axis = (0..3).find(|&axis| (0..3).all(|o| o == axis || size[axis] > size[o]));

    (0..3).fold(0, |exits, axis| {
        // A far side is seen through the near sides next to it. Through the one opposite it is
        // only seen on the main axis; elsewhere the view is too slanted to go straight across.
        let through = if main_axis == Some(axis) { inside } else { inside & !(1 << axis) };
        if through == 0 {
            return exits;
        }
        let low = if look[axis] <= 0 { low_side(axis) } else { 0 };
        let high = if look[axis] >= 0 { high_side(axis) } else { 0 };
        exits | open & (low | high)
    })
}

/// For each cell of a box, the axes across which sight entered it; 0 for cells it did not reach.
///
/// A walk sees a small part of the box, so memory is set up in chunks as it gets there. It is kept
/// from one walk to the next.
#[derive(Debug, Default)]
struct EnteredCells {
    first: IVec3,
    /// Size of the box in chunks.
    size: IVec3,
    /// For each chunk of the box, its place in `chunks` plus one, or 0.
    places: Vec<u32>,
    chunks: Vec<[u8; Self::CHUNK_CELLS]>,
    chunks_used: usize,
}

impl EnteredCells {
    const CHUNK_SIDE: i32 = 8;
    const CHUNK_CELLS: usize = (Self::CHUNK_SIDE * Self::CHUNK_SIDE * Self::CHUNK_SIDE) as usize;

    /// Forgets everything and prepares for the cells from `first` to `last`.
    fn reset(&mut self, first: IVec3, last: IVec3) {
        self.first = first;
        self.size = (last - first) / Self::CHUNK_SIDE + 1;
        self.places.clear();
        self.places.resize(self.size.element_product() as usize, 0);
        self.chunks_used = 0;
    }

    fn at(&mut self, cell: IVec3) -> &mut u8 {
        let index = |p: IVec3, size: IVec3| (p.x + size.x * (p.y + size.y * p.z)) as usize;
        let cell = cell - self.first;
        let place = &mut self.places[index(cell / Self::CHUNK_SIDE, self.size)];
        if *place == 0 {
            if self.chunks_used == self.chunks.len() {
                self.chunks.push([0; Self::CHUNK_CELLS]);
            } else {
                self.chunks[self.chunks_used] = [0; Self::CHUNK_CELLS];
            }
            self.chunks_used += 1;
            *place = self.chunks_used as u32;
        }
        let chunk = &mut self.chunks[*place as usize - 1];
        &mut chunk[index(cell % Self::CHUNK_SIDE, IVec3::splat(Self::CHUNK_SIDE))]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::visibility::BlockInfo;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::f32::consts::FRAC_PI_2;

    /// Blocks by position, and the positions the culler asked about with rays.
    #[derive(Default)]
    struct Blocks {
        loaded: HashMap<I16Vec3, BlockInfo>,
        hidden: Vec<I16Vec3>,
        asked: RefCell<Vec<I16Vec3>>,
    }

    impl BlockSource for Blocks {
        fn block(&self, pos: I16Vec3) -> Option<BlockInfo> {
            self.loaded.get(&pos).copied()
        }
        fn is_mesh_occluded(&self, pos: I16Vec3, _camera_node: IVec3) -> bool {
            self.asked.borrow_mut().push(pos);
            self.hidden.contains(&pos)
        }
        fn loaded_blocks(&self) -> Option<Box<dyn Iterator<Item = I16Vec3> + '_>> {
            Some(Box::new(self.loaded.keys().copied()))
        }
    }

    impl Blocks {
        /// Every block with coordinates from -`reach` to `reach` has a mesh; `sides` gives the
        /// solid ones.
        fn cube(reach: i16, sides: impl Fn(I16Vec3) -> u8) -> Self {
            let mut loaded = HashMap::new();
            for x in -reach..=reach {
                for y in -reach..=reach {
                    for z in -reach..=reach {
                        let pos = I16Vec3::new(x, y, z);
                        let mesh = Some((Vec3::splat(75.0), 130.0));
                        loaded.insert(pos, BlockInfo { solid_sides: sides(pos), mesh });
                    }
                }
            }
            Blocks { loaded, ..Default::default() }
        }
    }

    /// In the middle of block (0, 0, 0), looking north, 90 degrees wide and high.
    const CAMERA: CullCamera = CullCamera {
        position: Vec3::splat(80.0),
        direction: Vec3::Z,
        up: Vec3::Y,
        fov_x: FRAC_PI_2,
        fov_y: FRAC_PI_2,
    };

    const SETTINGS: CullSettings = CullSettings {
        wanted_range: 100.0,
        range_all: false,
        occlusion_culling: true,
        mesh_cell_size: 1,
        camera_in_solid: false,
    };

    fn list(source: &Blocks, camera: &CullCamera, settings: &CullSettings) -> Vec<I16Vec3> {
        let mut culler = Culler::new();
        culler.begin(camera, settings);
        assert!(culler.step(source, usize::MAX));
        assert_eq!(culler.stats().drawn as usize, culler.draw_list().len());
        culler.draw_list().to_vec()
    }

    fn pos(x: i16, y: i16, z: i16) -> I16Vec3 {
        I16Vec3::new(x, y, z)
    }

    #[test]
    fn box_around_the_range() {
        let view = |node: IVec3, wanted_range| {
            let settings = CullSettings { wanted_range, ..SETTINGS };
            let range = ViewRange::new(node.as_vec3() * BS, &settings);
            (range.first.to_array(), range.last.to_array())
        };
        // Printed by Luanti's `getBlocksInViewRange`.
        assert_eq!(view(IVec3::ZERO, 190.0), ([-14; 3], [12; 3]));
        assert_eq!(view(IVec3::new(100, -100, 7), 35.9), ([1, -11, -4], [9, -3, 3]));
        assert_eq!(view(IVec3::new(-1, 15, 16), 0.0), ([-3, -3, -2], [1, 1, 2]));
        let edge = IVec3::new(-32768, 32767, 30927);
        assert_eq!(view(edge, 6000.0), ([-2426, 1669, 1554], [-1672, 2423, 2308]));
        // Longer ranges are cut, and there is nothing shorter than 0.
        assert_eq!(view(edge, f32::INFINITY), view(edge, 6000.0));
        assert_eq!(view(edge, -10.0), view(edge, 0.0));
    }

    #[test]
    fn exits_follow_the_reference() {
        // The bit arithmetic of `ClientMap::updateDrawList`, for every possible input.
        let reference = |look: IVec3, precise_look: IVec3, visible_outer_sides: u8, solid: u8| {
            let mut block_inner_sides = (if look.x == 0 { 3u8 } else { 0 })
                | (if look.y == 0 { 12 } else { 0 })
                | (if look.z == 0 { 48 } else { 0 });
            let near_inner_sides = (if look.x > 0 { 1u8 } else { 2 })
                | (if look.y > 0 { 4 } else { 8 })
                | (if look.z > 0 { 16 } else { 32 });
            let transparent_sides = !solid;
            let mut near_transparency = if block_inner_sides == 0x3F {
                near_inner_sides
            } else {
                transparent_sides & near_inner_sides
            };
            if block_inner_sides == 0x3F {
                block_inner_sides = 0;
            }
            near_transparency &= !block_inner_sides & 0x3F;
            near_transparency |= near_transparency >> 1;
            near_transparency = (near_transparency & 1)
                | ((near_transparency >> 1) & 2)
                | ((near_transparency >> 2) & 4);
            near_transparency &= visible_outer_sides;
            let p = precise_look.abs();
            let dominant_axis = u8::from(p.x > p.y && p.x > p.z)
                | u8::from(p.y > p.z && p.y > p.x) << 1
                | u8::from(p.z > p.x && p.z > p.y) << 2;
            let mut out = 0;
            for axis in 0..3 {
                let my_side = 1u8 << axis;
                let adjacent_sides = my_side ^ 7;
                let visible = ((near_transparency & adjacent_sides)
                    | (near_transparency & my_side & dominant_axis))
                    != 0;
                for (mask, allowed) in
                    [(1u8 << (2 * axis), look[axis] <= 0), (2 << (2 * axis), look[axis] >= 0)]
                {
                    if allowed && visible && mask & transparent_sides != 0 {
                        out |= mask;
                    }
                }
            }
            out
        };
        let mut checked = 0;
        for i in 0..27 {
            let look = IVec3::new(i % 3, i / 3 % 3, i / 9) - 1;
            for middle in [[9, 5, 7], [5, 9, 7], [5, 7, 9], [9, 9, 5], [9, 5, 9], [5, 9, 9], [7; 3]]
            {
                let middle = IVec3::from(middle) * (look * 2 + 1).signum();
                for solid in 0..64 {
                    for entered in 0..8 {
                        assert_eq!(
                            exits(look, middle, entered, !solid),
                            reference(look, middle, entered, solid),
                            "look {look}, middle {middle}, entered {entered}, solid {solid}",
                        );
                        checked += 1;
                    }
                }
            }
        }
        assert_eq!(checked, 27 * 7 * 64 * 8);
    }

    #[test]
    fn nothing_loaded() {
        let mut culler = Culler::new();
        assert!(culler.step(&Blocks::default(), 0), "nothing was begun");
        culler.begin(&CAMERA, &CullSettings { wanted_range: 0.0, ..SETTINGS });
        assert!(culler.is_walking());
        assert!(culler.step(&Blocks::default(), 100));
        assert!(!culler.is_walking());
        assert!(culler.draw_list().is_empty());
        // The camera's block and its six neighbours. Their middles are 155 and 165 BS units from
        // the camera's node, and the radius of a block without a mesh is 0.87 * 160 = 139.2.
        assert_eq!(culler.stats(), CullStats { visited: 7, ..Default::default() });
    }

    #[test]
    fn far_to_near() {
        let mut blocks =
            [[0, 0, 0], [-2, 0, 0], [1, 1, 1], [0, 2, 0], [2, 0, 0], [0, 0, -3]].map(I16Vec3::from);
        sort_far_to_near(&mut blocks, IVec3::ZERO);
        let sorted = [[0, 0, -3], [2, 0, 0], [0, 2, 0], [-2, 0, 0], [1, 1, 1], [0, 0, 0]];
        assert_eq!(blocks, sorted.map(I16Vec3::from));
        // 182 squared does not fit into 16 bits.
        let mut blocks = [pos(181, 0, 0), pos(182, 0, 0), I16Vec3::MIN, I16Vec3::MAX];
        sort_far_to_near(&mut blocks, IVec3::ZERO);
        assert_eq!(blocks, [I16Vec3::MIN, I16Vec3::MAX, pos(182, 0, 0), pos(181, 0, 0)]);
    }

    #[test]
    fn open_space_is_drawn_up_to_range_and_margin() {
        let source = Blocks::cube(8, |_| 0);
        let drawn = list(&source, &CAMERA, &SETTINGS);
        // North: the middle of block z is 160 z + 75, the camera's node is at 80, and the limit is
        // 1000 + 130 away: z = 7 is 1115 away, z = 8 is 1275.
        assert!(drawn.contains(&pos(0, 0, 7)) && !drawn.contains(&pos(0, 0, 8)));
        // South: the planes are at 45 degrees, so what is d behind the camera and 5 to the side is
        // (d + 5) / sqrt(2) outside. The limit is 130 + 300 = 430, and d is 160 n + 5: 485 for
        // n = 3, which gives 346, and 645 for n = 4, which gives 460.
        assert!(drawn.contains(&pos(0, 0, -3)) && !drawn.contains(&pos(0, 0, -4)));
        assert_eq!(drawn.last(), Some(&pos(0, 0, 0)));
        // Rays are for what sight did not reach across all three axes. That is never the case for
        // blocks level with the camera.
        let asked = source.asked.take();
        assert!(asked.contains(&pos(0, 0, 1)) && asked.contains(&pos(0, 2, 3)));
        assert!(!asked.contains(&pos(0, 0, 0)));
        assert!(!asked.contains(&pos(1, 1, 1)) && !asked.contains(&pos(-2, 1, 3)));
    }

    #[test]
    fn solid_ground_hides_what_is_below() {
        // The camera's block is above ground whose top side is solid.
        let source = Blocks::cube(4, |p| if p.y < 0 { 8 } else { 0 });
        let drawn = list(&source, &CAMERA, &SETTINGS);
        assert!(drawn.contains(&pos(0, -1, 0)) && drawn.contains(&pos(2, -1, 3)));
        assert!(drawn.contains(&pos(0, 4, 4)));
        assert!(drawn.iter().all(|p| p.y >= -1));
        // Without occlusion culling, for whatever reason, the caves show too.
        for settings in [
            CullSettings { occlusion_culling: false, ..SETTINGS },
            CullSettings { camera_in_solid: true, ..SETTINGS },
        ] {
            assert!(list(&source, &CAMERA, &settings).contains(&pos(0, -3, 3)));
        }
    }

    #[test]
    fn sight_goes_straight_only_along_the_main_axis() {
        // A corridor to the north and one that turns east at its end. All other sides are solid.
        let mut source = Blocks::default();
        let mesh = Some((Vec3::splat(75.0), 130.0));
        let mut corridor = |p: [i16; 3], open: u8| {
            source.loaded.insert(p.into(), BlockInfo { solid_sides: 0x3F & !open, mesh });
        };
        let (east, west, south, north) = (2, 1, 16, 32);
        corridor([0, 0, 0], north);
        corridor([0, 0, 1], south | north);
        corridor([0, 0, 2], south | east);
        corridor([1, 0, 2], west | east | north);
        corridor([2, 0, 2], west | east | north);
        corridor([1, 0, 3], south);
        corridor([2, 0, 3], south);
        corridor([3, 0, 2], west);
        let drawn = list(&source, &CAMERA, &SETTINGS);
        // At (1, 0, 2) the main axis is z: sight that came in from the west goes on to the north,
        // but not straight on to the east.
        let expected = [[1, 0, 3], [1, 0, 2], [0, 0, 2], [0, 0, 1], [0, 0, 0]];
        assert_eq!(drawn, expected.map(I16Vec3::from));
    }

    #[test]
    fn hidden_blocks_end_the_walk() {
        let mut source = Blocks::cube(3, |_| 0);
        source.hidden = [[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1]]
            .map(I16Vec3::from)
            .to_vec();
        let mut culler = Culler::new();
        culler.begin(&CAMERA, &SETTINGS);
        assert!(culler.step(&source, usize::MAX));
        // The camera's own block is not tested, and nothing is behind its six neighbours.
        assert_eq!(culler.draw_list(), [pos(0, 0, 0)]);
        assert_eq!(
            culler.stats(),
            CullStats {
                visited: 7,
                in_range_with_mesh: 7,
                frustum_culled: 0,
                occlusion_culled: 6,
                drawn: 1,
            },
        );
        assert_eq!(source.asked.take().len(), 6);
        // Cells of four blocks are not worth the rays.
        let settings = CullSettings { mesh_cell_size: 4, ..SETTINGS };
        assert!(!list(&source, &CAMERA, &settings).is_empty());
        assert_eq!(source.asked.take(), []);
    }

    #[test]
    fn everything_in_the_picture_with_range_all() {
        let mut source = Blocks::cube(1, |_| 0x3F);
        let info = source.loaded[&I16Vec3::ZERO];
        source.loaded.insert(pos(0, 0, 500), info);
        source.loaded.insert(pos(0, 0, -500), info);
        source.loaded.insert(pos(1, 0, 400), BlockInfo { mesh: None, ..info });
        source.hidden.push(pos(0, 0, 1));
        let settings = CullSettings { range_all: true, wanted_range: 20.0, ..SETTINGS };
        let drawn = list(&source, &CAMERA, &settings);
        // The cube around the camera is within the margin of the picture, also behind.
        assert_eq!((drawn.len(), drawn[0]), (3 * 3 * 3 + 1, pos(0, 0, 500)));
        assert_eq!(source.asked.take(), []);

        /// The same blocks, but the culler cannot get a list of them.
        struct Unlisted(Blocks);
        impl BlockSource for Unlisted {
            fn block(&self, pos: I16Vec3) -> Option<BlockInfo> {
                self.0.block(pos)
            }
        }
        let mut culler = Culler::new();
        culler.begin(&CAMERA, &settings);
        assert!(culler.step(&Unlisted(source), usize::MAX));
        // It walks through all of the solid blocks, but no farther than the wanted range.
        assert_eq!(culler.draw_list().len(), 3 * 3 * 3);
    }

    #[test]
    fn loops_look_at_everything_in_range() {
        let mut source = Blocks::cube(2, |_| 0x3F);
        source.hidden = vec![pos(0, 0, 1), pos(0, 0, 0)];
        let mut culler = Culler::new();
        culler.set_method(CullMethod::Loops);
        culler.begin(&CAMERA, &CullSettings { wanted_range: 20.0, ..SETTINGS });
        assert!(!culler.step(&source, 10));
        assert!(culler.step(&source, 1000));
        // Solid sides do not matter. What is in range has its middle, 160 n - 5 from the camera on
        // each axis, within 200 + 130 = 330. None of that is as much as 430 outside the picture.
        let square = |n: i16| (160 * i32::from(n) - 5).pow(2);
        let mut expected: Vec<_> = source
            .loaded
            .keys()
            .copied()
            .filter(|p| square(p.x) + square(p.y) + square(p.z) <= 330 * 330)
            .filter(|p| !source.hidden.contains(p))
            .collect();
        sort_far_to_near(&mut expected, IVec3::ZERO);
        assert_eq!(culler.draw_list(), expected);
        assert_eq!(culler.stats().visited, 125);
        assert_eq!(culler.stats().occlusion_culled, 2);
    }

    #[test]
    fn slicing_does_not_change_the_result() {
        // Sides and gaps from a simple hash.
        let hash = |p: I16Vec3| {
            let n = p.as_ivec3().dot(IVec3::new(7349, 9151, 5381)) as u32;
            n.wrapping_mul(0x9E37_79B1).rotate_left(13).wrapping_mul(0x85EB_CA77) >> 8
        };
        let mut source = Blocks::cube(9, |p| (hash(p) & hash(p) >> 7 & 0x3F) as u8);
        source.loaded.retain(|&p, _| hash(p) % 11 != 0);
        source.hidden = source.loaded.keys().copied().filter(|&p| hash(p) % 13 == 0).collect();
        for method in [CullMethod::BreadthFirst, CullMethod::Loops] {
            for mesh_cell_size in [1, 2, 3] {
                let settings = CullSettings { mesh_cell_size, ..SETTINGS };
                let mut whole = Culler::new();
                whole.set_method(method);
                whole.begin(&CAMERA, &settings);
                assert!(whole.step(&source, usize::MAX));
                assert!(whole.draw_list().len() > 10);
                // One culler for all budgets, so that leftovers of a walk would show.
                let mut sliced = Culler::new();
                sliced.set_method(method);
                for budget in [1, 7, 100, 1000] {
                    sliced.begin(&CullCamera { direction: Vec3::X, ..CAMERA }, &settings);
                    sliced.step(&source, 50);
                    let before = sliced.draw_list().to_vec();
                    sliced.begin(&CAMERA, &settings);
                    let mut steps = 1;
                    while !sliced.step(&source, budget) {
                        assert_eq!(sliced.draw_list(), before, "the old list stays until the end");
                        steps += 1;
                    }
                    assert_eq!(steps, (whole.stats().visited as usize).div_ceil(budget).max(1));
                    assert_eq!(sliced.draw_list(), whole.draw_list());
                    assert_eq!(sliced.stats(), whole.stats());
                }
            }
        }
    }

    #[test]
    fn memory_is_reused() {
        let source = Blocks::cube(8, |_| 0);
        let mut culler = Culler::new();
        let walk = |culler: &mut Culler| {
            culler.begin(&CAMERA, &SETTINGS);
            culler.step(&source, usize::MAX);
            (culler.queue.capacity(), culler.entered.places.capacity(), culler.entered.chunks.len())
        };
        let first = walk(&mut culler);
        assert_eq!([walk(&mut culler), walk(&mut culler)], [first, first]);
    }

    #[test]
    fn blocks_in_use() {
        let settings = CullSettings { wanted_range: 100.0, ..SETTINGS };
        // The exact position counts, not the node: 4.9 units east of the middle of the node.
        let range = ViewRange::new(Vec3::new(84.9, 75.0, 75.0), &settings);
        // Without a mesh only the middle of a block counts: 160 x + 75 - 84.9 up to 1000.
        assert!(range.contains(pos(6, 0, 0), None) && !range.contains(pos(7, 0, 0), None));
        assert!(range.contains(pos(-6, 0, 0), None) && !range.contains(pos(-7, 0, 0), None));
        // 1110.1 to the middle of block 7.
        assert!(range.contains(pos(7, 0, 0), Some((Vec3::splat(75.0), 110.2))));
        assert!(!range.contains(pos(7, 0, 0), Some((Vec3::splat(75.0), 110.0))));
        // Columns: nodes 8 - 100 and 8 + 100 are in blocks -5 (rounded towards zero) and 6, and
        // the box goes from -5 - 3 to 6 + 1. A huge mesh does not get past that sideways.
        let huge = Some((Vec3::splat(75.0), 1e6));
        assert!(range.contains(pos(7, 100, -8), huge));
        assert!(!range.contains(pos(8, 0, 0), huge) && !range.contains(pos(0, 0, -9), huge));
        let all = ViewRange::new(Vec3::ZERO, &CullSettings { range_all: true, ..settings });
        assert!(all.contains(I16Vec3::MIN, None));
    }

    #[test]
    fn strange_input_does_not_panic() {
        let source = Blocks::cube(1, |_| 0);
        let numbers = [0.0, -0.0, 1e-30, -5.0, 327_670.0, -327_680.0, 1e30, -1e30, f32::MAX];
        let mut culler = Culler::new();
        for (i, &x) in numbers.iter().enumerate() {
            for (k, &y) in numbers.iter().enumerate() {
                let camera = CullCamera {
                    position: Vec3::new(x, y, x),
                    direction: Vec3::new(y, x, 1.0),
                    up: Vec3::new(0.0, y, x),
                    fov_x: x,
                    fov_y: y,
                };
                for mesh_cell_size in [0, 1, 5, u16::MAX] {
                    let settings = CullSettings {
                        wanted_range: if k % 2 == 0 { y.min(100.0) } else { 40.0 },
                        range_all: i % 3 == 0,
                        mesh_cell_size,
                        ..SETTINGS
                    };
                    culler.set_method([CullMethod::BreadthFirst, CullMethod::Loops][k % 2]);
                    culler.begin(&camera, &settings);
                    assert!(culler.step(&source, usize::MAX));
                }
            }
        }
        // The longest range there is, for as long as we care to wait.
        culler.set_method(CullMethod::BreadthFirst);
        culler.begin(&CAMERA, &CullSettings { wanted_range: f32::INFINITY, ..SETTINGS });
        assert!(!culler.step(&source, 10_000));
    }
}
