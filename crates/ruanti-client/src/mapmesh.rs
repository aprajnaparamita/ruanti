//! The meshes of the map: where each block's mesh sits on the GPU, and what to draw.
//!
//! Packed meshes come in (from the workers, or meshed on the spot), get a place in the pages
//! of [`crate::pages`], and leave as commands for the renderer. Once per frame
//! [`MapMeshes::update`] lets the culler walk a little further and, when the list of visible
//! blocks or a mesh has changed, makes the draw calls anew. It also keeps the blended faces
//! of the blocks around the camera in order, far to near (see [`crate::blend`]).
use crate::blend::BlendFaces;
use crate::camera::CameraState;
use crate::gpu::{GpuCmd, GpuInbox, PartWrite};
use crate::pages::{DrawPlan, PageOp, Pages, PlanScratch, Slot, VisibleBlock, build_plan};
use crate::visibility::{
    BlockInfo, BlockSource, CullCamera, CullSettings, CullStats, Culler, UpdateTrigger,
    is_block_occluded, solid_sides_from_visibility,
};
use glam::{I16Vec3, IVec3, Vec3};
use ruanti_mesh::SortedTriangles;
use ruanti_types::BS;
use ruanti_worker::pack::{PackError, PackedView, PartKey, Pass, offset_in_region, region_of};
use std::collections::{HashMap, HashSet};

/// Blocks the culler may look at in one frame. A walk at viewing range 190 visits about 2700.
const CULL_BUDGET: usize = 3000;
/// What one frame may spend on the order of blended faces, counted in triangles: about a
/// millisecond in the browser. The blocks that do not fit wait for the next frame, the
/// nearest first.
const SORT_BUDGET: u32 = 40_000;
/// A block's first sort makes its sorter, which takes this many times as long as a sort
/// (measured by `blend::tests::sorting_takes`).
const SORTER_COST: u32 = 14;
/// Meshes this near to the camera are kept whatever the bound on memory says, BS units.
const ALWAYS_KEPT: f32 = 64.0 * BS;
/// Seconds between two looks at the meshes that were given up.
const RETURN_INTERVAL: f32 = 0.5;
/// Meshes asked back in one go.
const RETURN_COUNT: usize = 24;
/// How far beyond the horizon a mesh may stay, BS units. Without this room, meshes at the
/// horizon would go and come back with every step of the player.
const HORIZON_SLACK: f32 = 64.0 * BS;

#[derive(Debug, Default)]
struct Entry {
    slots: Vec<Slot>,
    /// Bounding sphere of the mesh, BS units, relative to the block's first node.
    sphere: Option<(Vec3, f32)>,
    solid_sides: u8,
    vertices: u32,
    indices: u32,
    /// The blended parts, for putting their triangles in order.
    blend: Option<Box<BlendFaces>>,
}

/// Puts the places of the blended parts at the end of the list, in drawing order.
fn order_blend_slots(entry: &mut Entry) {
    let Entry { slots, blend, .. } = entry;
    if let Some(faces) = blend.as_deref() {
        slots.retain(|slot| !faces.holds(slot));
        slots.extend(faces.slots());
    }
}

/// First node of a block, BS units.
fn block_origin(block: I16Vec3) -> Vec3 {
    block.as_vec3() * (16.0 * BS)
}

/// Which blocks have their blended faces in order, and which wait for it.
#[derive(Default)]
struct Sorting {
    /// The camera's node and the reach in BS units, when the blocks around the camera were
    /// last gathered.
    last: Option<(IVec3, f32)>,
    /// Blocks that wait for a new order, the nearest last.
    queue: Vec<I16Vec3>,
    /// Blocks that have a sorter, or an order of their own on the GPU.
    held: HashSet<I16Vec3>,
    /// Blocks whose mesh came in since the last frame.
    fresh: Vec<I16Vec3>,
    scratch: SortedTriangles,
}

/// Middle of a block, BS units.
fn block_middle(block: I16Vec3) -> Vec3 {
    block_origin(block) + Vec3::splat(7.5 * BS)
}

/// Which meshes were given up to stay within [`ViewSettings::mesh_memory`].
///
/// The meshes nearest to the camera are the ones that are kept. Over the bound, the farthest
/// go, and the distance of the farthest one left becomes the horizon: no mesh is taken from
/// beyond it, and one that the camera leaves well behind it goes too. A block that comes
/// within the horizon again is meshed again, and when there is room to spare the horizon
/// moves out.
#[derive(Default)]
struct Memory {
    /// Square of the distance in BS units up to which meshes are kept. `None`: everywhere.
    horizon: Option<f32>,
    /// Blocks that are loaded and have no mesh because of the bound.
    given_up: HashSet<I16Vec3>,
    /// Blocks that should be meshed again.
    wanted: Vec<I16Vec3>,
    /// Where the camera was in the last frame, BS units.
    eye: Vec3,
    /// Bytes that were left when meshes last had to go.
    left: u64,
    timer: f32,
}

/// Numbers for the statistics display.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MapStats {
    /// Blocks known, with or without a mesh.
    pub blocks: u32,
    /// Blocks with something to draw.
    pub meshes: u32,
    pub vertices: u64,
    pub indices: u64,
    pub pages: u32,
    /// Blocks in the last draw list that have a mesh.
    pub listed: u32,
    /// Draw calls of the plan before the renderer drops what is outside the view.
    pub runs: u32,
    /// Blocks whose blended faces are kept in order.
    pub sorted: u32,
    /// Bytes that the buffers of all meshes take on the GPU.
    pub buffer_bytes: u64,
    /// Blocks without a mesh because of the bound on that memory.
    pub given_up: u32,
    pub cull: CullStats,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewSettings {
    /// Nodes.
    pub wanted_range: f32,
    pub range_all: bool,
    pub occlusion_culling: bool,
    /// See [`CullSettings::camera_in_solid`].
    pub camera_in_solid: bool,
    /// Blended faces are put in order as far as this many nodes from the camera: Luanti's
    /// setting of the same name, 0 to 128. 0 leaves all of them in the order of the mesh.
    pub transparency_sorting_distance: f32,
    /// Bytes of GPU memory that the meshes of the map may take; 0 for no bound. Over it, the
    /// meshes farthest from the camera are given up, except those within 64 nodes.
    pub mesh_memory: u64,
}

impl Default for ViewSettings {
    fn default() -> Self {
        ViewSettings {
            wanted_range: 190.0,
            range_all: false,
            occlusion_culling: true,
            camera_in_solid: false,
            transparency_sorting_distance: 16.0,
            mesh_memory: 512 << 20,
        }
    }
}

#[derive(Default)]
pub struct MapMeshes {
    pages: Pages,
    blocks: HashMap<I16Vec3, Entry>,
    ops: Vec<PageOp>,
    culler: Culler,
    trigger: UpdateTrigger,
    /// A new list is due but the walk for the last one is not complete.
    list_due: bool,
    /// Something changed that the draw calls depend on.
    plan_stale: bool,
    last_settings: Option<ViewSettings>,
    scratch: PlanScratch,
    sorting: Sorting,
    memory: Memory,
    stats: MapStats,
}

struct Source<'a> {
    blocks: &'a HashMap<I16Vec3, Entry>,
    nodes: &'a dyn Fn(IVec3) -> Option<bool>,
}

impl BlockSource for Source<'_> {
    fn block(&self, pos: I16Vec3) -> Option<BlockInfo> {
        self.blocks.get(&pos).map(|e| BlockInfo { solid_sides: e.solid_sides, mesh: e.sphere })
    }

    fn is_mesh_occluded(&self, pos: I16Vec3, camera_node: IVec3) -> bool {
        is_block_occluded(pos, camera_node, 1, self.nodes)
    }

    fn loaded_blocks(&self) -> Option<Box<dyn Iterator<Item = I16Vec3> + '_>> {
        Some(Box::new(self.blocks.keys().copied()))
    }
}

impl MapMeshes {
    pub fn new() -> Self {
        Self::default()
    }

    /// A block has arrived. Until it has a mesh the culler walks through it freely.
    pub fn set_loaded(&mut self, block: I16Vec3) {
        self.blocks.entry(block).or_default();
    }

    pub fn is_loaded(&self, block: I16Vec3) -> bool {
        self.blocks.contains_key(&block)
    }

    pub fn has_mesh(&self, block: I16Vec3) -> bool {
        self.blocks.get(&block).is_some_and(|e| !e.slots.is_empty())
    }

    fn free(&mut self, block: I16Vec3) {
        if let Some(entry) = self.blocks.get_mut(&block) {
            for slot in entry.slots.drain(..) {
                self.pages.free(slot, &mut self.ops);
            }
            self.stats.vertices -= u64::from(entry.vertices);
            self.stats.indices -= u64::from(entry.indices);
            (entry.vertices, entry.indices, entry.sphere) = (0, 0, None);
            entry.blend = None;
            self.plan_stale = true;
        }
    }

    fn flush_ops(&mut self, out: &mut Vec<GpuCmd>) {
        out.extend(self.ops.drain(..).map(GpuCmd::Page));
    }

    /// Takes the mesh of a block in the form that `ruanti_worker::pack` makes, in place of
    /// the one it had. The block counts as loaded from now on.
    pub fn set_mesh(
        &mut self,
        block: I16Vec3,
        mut data: Vec<u8>,
        out: &mut Vec<GpuCmd>,
    ) -> Result<(), PackError> {
        struct Part {
            key: PartKey,
            vertices: u32,
            indices: u32,
            vertices_at: usize,
            indices_at: usize,
        }
        let view = PackedView::new(&data)?;
        if view.block != block {
            return Err(PackError::Invalid("block"));
        }
        let parts: Vec<Part> = view
            .parts
            .iter()
            .map(|p| Part {
                key: p.key,
                vertices: p.vertex_count,
                indices: p.index_count,
                vertices_at: p.vertices_at,
                indices_at: p.indices_at,
            })
            .collect();
        let origin = offset_in_region(block);
        let sphere = (view.center - origin, view.radius);
        let solid_sides = solid_sides_from_visibility(view.visibility);

        self.free(block);
        let far = block_middle(block).distance_squared(self.memory.eye);
        // A mesh with nothing in it needs no memory.
        if !parts.is_empty() && self.memory.horizon.is_some_and(|horizon| far > horizon) {
            // Too far away for the memory there is. The culler still learns which sides of
            // the block are closed.
            self.blocks.entry(block).or_default().solid_sides = solid_sides;
            self.memory.given_up.insert(block);
            self.flush_ops(out);
            return Ok(());
        }
        self.memory.given_up.remove(&block);
        let region = region_of(block);
        let mut slots = Vec::with_capacity(parts.len());
        let mut writes = Vec::with_capacity(parts.len());
        let mut blend: Option<Box<BlendFaces>> = None;
        let (mut vertices, mut indices) = (0, 0);
        for part in &parts {
            let Some(slot) =
                self.pages.alloc(region, part.key, part.vertices, part.indices, &mut self.ops)
            else {
                continue;
            };
            let vertex_bytes = part.vertices as usize * ruanti_worker::pack::VERTEX_SIZE;
            let index_bytes = part.indices as usize * 2;
            if part.key.pass == Pass::Blend {
                blend.get_or_insert_with(|| Box::new(BlendFaces::new(sphere.0))).add(
                    slot,
                    &data[part.vertices_at..part.vertices_at + vertex_bytes],
                    &data[part.indices_at..part.indices_at + index_bytes],
                    origin,
                );
            }
            // WebGL cannot add a base to indices when drawing, so they are stored counted
            // from the start of the page's vertex buffer.
            if slot.vertex_start != 0 {
                let range = part.indices_at..part.indices_at + index_bytes;
                for pair in data[range].as_chunks_mut::<2>().0 {
                    let index = u32::from(u16::from_le_bytes(*pair)) + slot.vertex_start;
                    *pair = (index as u16).to_le_bytes();
                }
            }
            writes.push(PartWrite {
                page: slot.page,
                vertex_start: slot.vertex_start,
                index_start: slot.index_start,
                vertices: part.vertices_at..part.vertices_at + vertex_bytes,
                // With the padding, so that the length is a multiple of four.
                indices: part.indices_at..part.indices_at + index_bytes.next_multiple_of(4),
            });
            vertices += part.vertices;
            indices += part.indices;
            slots.push(slot);
        }
        let entry = self.blocks.entry(block).or_default();
        entry.sphere = (!slots.is_empty()).then_some(sphere);
        entry.slots = slots;
        entry.solid_sides = solid_sides;
        (entry.vertices, entry.indices) = (vertices, indices);
        if blend.is_some() {
            self.sorting.fresh.push(block);
        }
        entry.blend = blend;
        self.stats.vertices += u64::from(vertices);
        self.stats.indices += u64::from(indices);
        self.plan_stale = true;
        self.flush_ops(out);
        if !writes.is_empty() {
            out.push(GpuCmd::Block { data, writes });
        }
        Ok(())
    }

    /// The block was unloaded.
    pub fn remove(&mut self, block: I16Vec3, out: &mut Vec<GpuCmd>) {
        self.free(block);
        self.blocks.remove(&block);
        self.memory.given_up.remove(&block);
        self.flush_ops(out);
    }

    /// Everything on the GPU is gone (the browser took the graphics context away). Returns
    /// the blocks that had a mesh: they need a new one.
    pub fn forget_gpu(&mut self) -> Vec<I16Vec3> {
        let mut lost = Vec::new();
        for (pos, entry) in &mut self.blocks {
            if !entry.slots.is_empty() {
                lost.push(*pos);
            }
            *entry = Entry::default();
        }
        self.pages = Pages::new();
        self.ops.clear();
        self.sorting = Sorting::default();
        // With nothing on the GPU there is room for all of them again.
        lost.extend(self.memory.given_up.drain());
        self.memory = Memory::default();
        self.stats.vertices = 0;
        self.stats.indices = 0;
        self.plan_stale = true;
        lost
    }

    pub fn stats(&self) -> MapStats {
        self.stats
    }

    /// Blocks that were left without a mesh to save memory and should get one now.
    pub fn take_wanted(&mut self) -> Vec<I16Vec3> {
        std::mem::take(&mut self.memory.wanted)
    }

    /// Stays within the bound on memory: gives up the farthest meshes when it is passed, and
    /// asks back those that have come near again.
    fn keep_within_bound(&mut self, dtime: f32, eye: Vec3, bound: u64) {
        self.memory.eye = eye;
        if bound == 0 || self.memory.given_up.is_empty() && self.pages.bytes() <= bound {
            self.memory.horizon = None;
            self.memory.wanted.extend(self.memory.given_up.drain());
            return;
        }
        let distance = |block: I16Vec3| block_middle(block).distance_squared(eye);
        if self.pages.bytes() > bound {
            let mut kept: Vec<(f32, I16Vec3)> = self
                .blocks
                .iter()
                .filter(|(_, entry)| !entry.slots.is_empty())
                .map(|(block, _)| (distance(*block), *block))
                .collect();
            kept.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            // A little more than needed, so that this does not happen in every frame.
            let target = bound / 10 * 9;
            while self.pages.bytes() > target {
                match kept.last() {
                    Some(&(far, block)) if far > ALWAYS_KEPT * ALWAYS_KEPT => {
                        kept.pop();
                        self.free(block);
                        self.memory.given_up.insert(block);
                        self.pages.collect_empty(&mut self.ops);
                    }
                    _ => break,
                }
            }
            let horizon = kept.last().map_or(0.0, |k| k.0);
            self.memory.horizon = Some(horizon.max(ALWAYS_KEPT * ALWAYS_KEPT));
            self.memory.left = self.pages.bytes();
            self.memory.timer = 0.0;
            return;
        }
        self.memory.timer += dtime;
        if self.memory.timer < RETURN_INTERVAL {
            return;
        }
        self.memory.timer = 0.0;
        let Some(horizon) = self.memory.horizon else {
            return;
        };
        // The meshes that are kept are the ones around the camera, not the ones where it
        // has been.
        let edge = (horizon.sqrt() + HORIZON_SLACK).powi(2);
        let behind: Vec<I16Vec3> = self
            .blocks
            .iter()
            .filter(|(block, entry)| !entry.slots.is_empty() && distance(**block) > edge)
            .map(|(block, _)| *block)
            .collect();
        for block in behind {
            self.free(block);
            self.memory.given_up.insert(block);
        }
        let mut near: Vec<(f32, I16Vec3)> = self
            .memory
            .given_up
            .iter()
            .map(|block| (distance(*block), *block))
            .filter(|(far, _)| *far <= horizon)
            .collect();
        if near.is_empty() {
            // Nothing within the horizon is missing. With room to spare, it moves out; but
            // not while there is as much in memory as when meshes last had to go, or a bound
            // that holds only a few pages would move it out and in forever.
            if self.pages.bytes() < (bound / 4 * 3).min(self.memory.left) {
                let wider = horizon.sqrt() + 32.0 * BS;
                self.memory.horizon = Some(wider * wider);
            }
            return;
        }
        near.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        for (_, block) in near.into_iter().take(RETURN_COUNT) {
            self.memory.given_up.remove(&block);
            self.memory.wanted.push(block);
        }
    }

    /// Positions of the blocks in the current draw list, far to near.
    pub fn draw_list(&self) -> &[I16Vec3] {
        self.culler.draw_list()
    }

    /// Once per frame, after the meshes of the frame are in. `nodes` answers for a node
    /// position whether light passes through it, `None` where the map is not loaded; it is
    /// used to find blocks that are hidden behind solid ground.
    pub fn update(
        &mut self,
        dtime: f32,
        camera: &CameraState,
        settings: &ViewSettings,
        nodes: &dyn Fn(IVec3) -> Option<bool>,
        inbox: &mut GpuInbox,
    ) {
        let cull_camera = CullCamera {
            position: camera.position,
            direction: camera.direction,
            up: camera.up,
            fov_x: camera.fov_x,
            fov_y: camera.fov_y,
        };
        let forced = self.last_settings != Some(*settings);
        self.last_settings = Some(*settings);
        self.list_due |= self.trigger.needs_update(dtime, &cull_camera, camera.offset, forced);
        // A walk that is under way is finished first: dropping it for a new one each time
        // would never give a list while the camera turns.
        if self.list_due && !self.culler.is_walking() {
            self.list_due = false;
            self.culler.begin(
                &cull_camera,
                &CullSettings {
                    wanted_range: settings.wanted_range,
                    range_all: settings.range_all,
                    occlusion_culling: settings.occlusion_culling,
                    mesh_cell_size: 1,
                    camera_in_solid: settings.camera_in_solid,
                },
            );
        }
        if self.culler.is_walking() {
            let source = Source { blocks: &self.blocks, nodes };
            if self.culler.step(&source, CULL_BUDGET) {
                self.plan_stale = true;
                self.stats.cull = self.culler.stats();
            }
        }

        self.keep_within_bound(dtime, camera.position, settings.mesh_memory);
        self.pages.collect_empty(&mut self.ops);
        inbox.cmds.extend(self.ops.drain(..).map(GpuCmd::Page));
        self.sort_blend(camera, settings, &mut inbox.cmds);

        if self.plan_stale {
            self.plan_stale = false;
            let mut plan = DrawPlan::default();
            let mut listed = 0;
            let blocks = &self.blocks;
            let visible = self.culler.draw_list().iter().filter_map(|pos| {
                let entry = blocks.get(pos)?;
                let (center, radius) = entry.sphere?;
                listed += 1;
                Some(VisibleBlock {
                    slots: &entry.slots,
                    center: center + offset_in_region(*pos),
                    radius,
                })
            });
            build_plan(visible, &self.pages, &mut self.scratch, &mut plan);
            self.stats.listed = listed;
            self.stats.runs = (plan.solid.len() + plan.blend.len()) as u32;
            inbox.plan = Some(plan);
        }
        self.stats.blocks = self.blocks.len() as u32;
        self.stats.meshes = self.blocks.values().filter(|e| !e.slots.is_empty()).count() as u32;
        self.stats.pages = self.pages.len() as u32;
        self.stats.buffer_bytes = self.pages.bytes();
        self.stats.given_up = self.memory.given_up.len() as u32;
    }

    /// Keeps the blended faces of the blocks around the camera in order, as Luanti's
    /// `ClientMap::updateTransparentMeshBuffers` does: all of them anew when the camera has
    /// entered another node, and a block with a new mesh at once.
    fn sort_blend(&mut self, camera: &CameraState, settings: &ViewSettings, out: &mut Vec<GpuCmd>) {
        let reach = settings.transparency_sorting_distance.clamp(0.0, 128.0) * BS;
        let eye = camera.position;
        // Luanti's test: the distance to the middle of the mesh's sphere, less its radius.
        let near = |block: I16Vec3, entry: &Entry| {
            entry.blend.is_some()
                && entry.sphere.is_some_and(|(center, radius)| {
                    let limit = reach + radius;
                    reach > 0.0
                        && (block_origin(block) + center).distance_squared(eye) <= limit * limit
                })
        };
        let (mut data, mut writes) = (Vec::new(), Vec::new());
        let mut reordered = false;
        let Self { blocks, sorting, stats, plan_stale, .. } = self;

        let here = (camera.node(), reach);
        if sorting.last != Some(here) {
            sorting.last = Some(here);
            sorting.fresh.clear();
            // Blocks that have fallen behind get the order of their mesh back.
            sorting.held.retain(|block| {
                let Some(entry) = blocks.get_mut(block) else {
                    return false;
                };
                if near(*block, entry) {
                    return entry.blend.as_deref().is_some_and(BlendFaces::is_held);
                }
                if let Some(faces) = entry.blend.as_deref_mut()
                    && faces.release(&mut data, &mut writes)
                {
                    order_blend_slots(entry);
                    reordered = true;
                }
                false
            });
            sorting.queue.clear();
            if reach > 0.0 {
                // A mesh is not much larger than its block, so nothing further away than
                // this can be within reach.
                let span = ((reach / BS + 32.0) / 16.0) as i32;
                let middle = camera.block().as_ivec3();
                for dz in -span..=span {
                    for dy in -span..=span {
                        for dx in -span..=span {
                            let at = middle + IVec3::new(dx, dy, dz);
                            let Ok(block) = I16Vec3::try_from(at) else {
                                continue;
                            };
                            if blocks.get(&block).is_some_and(|entry| near(block, entry)) {
                                sorting.queue.push(block);
                            }
                        }
                    }
                }
                let distance = |block: &I16Vec3| {
                    (block_origin(*block) + Vec3::splat(7.5 * BS)).distance_squared(eye)
                };
                sorting.queue.sort_unstable_by(|a, b| distance(b).total_cmp(&distance(a)));
            }
        } else {
            for block in sorting.fresh.drain(..) {
                if blocks.get(&block).is_some_and(|entry| near(block, entry))
                    && !sorting.queue.contains(&block)
                {
                    sorting.queue.push(block);
                }
            }
        }

        let mut budget = SORT_BUDGET;
        while budget > 0 {
            let Some(block) = sorting.queue.pop() else {
                break;
            };
            let Some(entry) = blocks.get_mut(&block) else {
                continue;
            };
            if !near(block, entry) {
                continue;
            }
            let Some(faces) = entry.blend.as_deref_mut() else {
                continue;
            };
            let cost = faces.triangles() * if faces.has_sorter() { 1 } else { SORTER_COST };
            let camera = eye - block_origin(block);
            if faces.sort(camera, &mut sorting.scratch, &mut data, &mut writes) {
                order_blend_slots(entry);
                reordered = true;
            }
            sorting.held.insert(block);
            budget = budget.saturating_sub(cost.max(1));
        }
        stats.sorted = sorting.held.len() as u32;
        *plan_stale |= reordered;
        if !writes.is_empty() {
            out.push(GpuCmd::Indices { data, writes });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{CameraInput, CameraState};
    use glam::Vec2;
    use ruanti_types::{BS, BlockMesh, BufferKey, MaterialKind, MeshBuffer, Vertex};
    use ruanti_worker::pack::pack;

    /// A block with one quad per material, across the middle of the block.
    fn mesh(block: I16Vec3, kinds: &[MaterialKind]) -> Vec<u8> {
        let side = 16.0 * BS;
        let buffers = kinds
            .iter()
            .map(|&material| {
                let corner = |x: f32, y: f32| Vertex {
                    pos: Vec3::new(x, y, side / 2.0),
                    normal: Vec3::NEG_Z,
                    uv: Vec2::new(x, y),
                    color: [255; 4],
                    layer: 0,
                };
                MeshBuffer {
                    key: BufferKey { material, ..Default::default() },
                    vertices: vec![
                        corner(0.0, 0.0),
                        corner(0.0, side),
                        corner(side, side),
                        corner(side, 0.0),
                    ],
                    indices: vec![0, 1, 2, 2, 3, 0],
                }
            })
            .collect();
        pack(&BlockMesh {
            block,
            buffers,
            center: Vec3::splat(side / 2.0),
            radius: side * 0.75,
            visibility: (1 << 36) - 1,
        })
    }

    fn camera() -> CameraState {
        let input = CameraInput { player_position: Vec3::new(80.0, 80.0, -300.0), ..Default::default() };
        CameraState::compute(&input, |_| false)
    }

    fn frame(map: &mut MapMeshes, dtime: f32) -> GpuInbox {
        let mut inbox = GpuInbox::default();
        map.update(dtime, &camera(), &ViewSettings::default(), &|_| Some(true), &mut inbox);
        inbox
    }

    #[test]
    fn meshes_get_places_and_absolute_indices() {
        let mut map = MapMeshes::new();
        let mut out = Vec::new();
        let a = I16Vec3::new(0, 0, 0);
        let b = I16Vec3::new(1, 0, 0);
        map.set_mesh(a, mesh(a, &[MaterialKind::Opaque, MaterialKind::Alpha]), &mut out).unwrap();
        map.set_mesh(b, mesh(b, &[MaterialKind::Opaque]), &mut out).unwrap();
        assert!(map.has_mesh(a) && map.has_mesh(b));
        // Two pages for the first block, then the second block shares the opaque one.
        let created = out.iter().filter(|c| matches!(c, GpuCmd::Page(PageOp::Create { .. }))).count();
        assert_eq!(created, 2);
        let GpuCmd::Block { data, writes } = out.last().unwrap() else {
            panic!("the mesh comes last")
        };
        assert_eq!(writes.len(), 1);
        assert_eq!((writes[0].vertex_start, writes[0].index_start), (4, 6));
        let indices: Vec<u16> = data[writes[0].indices.clone()]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        assert_eq!(indices[..6], [4, 5, 6, 6, 7, 4]);
        assert_eq!((map.stats().vertices, map.stats().indices), (12, 18));

        // The wrong block or damaged data changes nothing.
        assert!(map.set_mesh(a, mesh(b, &[MaterialKind::Opaque]), &mut out).is_err());
        assert!(map.set_mesh(a, vec![1, 2, 3], &mut out).is_err());
        assert!(map.has_mesh(a));
    }

    #[test]
    fn plan_follows_meshes() {
        let mut map = MapMeshes::new();
        let mut out = Vec::new();
        let a = I16Vec3::new(0, 0, 0);
        let b = I16Vec3::new(1, 0, 0);
        map.set_mesh(a, mesh(a, &[MaterialKind::Opaque, MaterialKind::Alpha]), &mut out).unwrap();
        map.set_mesh(b, mesh(b, &[MaterialKind::Opaque]), &mut out).unwrap();
        // The first plan has nothing in it: the culler has not come round yet. With nothing
        // loaded around the camera sight goes everywhere, and the walk takes several frames.
        let mut inbox = frame(&mut map, 0.0);
        assert_eq!(inbox.plan.take(), Some(DrawPlan::default()));
        let mut frames = 0;
        let plan = loop {
            frames += 1;
            if let Some(plan) = frame(&mut map, 0.01).plan {
                break plan;
            }
            assert!(frames < 20, "the walk ends");
        };
        // Both opaque quads in one call, the blended one in another.
        assert_eq!(plan.solid.len(), 1);
        assert_eq!((plan.solid[0].index_start, plan.solid[0].index_count), (0, 12));
        assert_eq!(plan.blend.len(), 1);
        assert_eq!(map.stats().listed, 2);

        // Nothing changed: no new plan.
        assert!(frame(&mut map, 0.01).plan.is_none());

        // A block that goes away: its place is wiped, the page of its own goes, and the
        // plan is made again at once.
        out.clear();
        map.remove(a, &mut out);
        assert!(matches!(out[0], GpuCmd::Page(PageOp::Clear { index_start: 0, index_count: 6, .. })));
        let inbox = frame(&mut map, 0.01);
        assert!(inbox.cmds.iter().any(|c| matches!(c, GpuCmd::Page(PageOp::Destroy { .. }))));
        let plan = inbox.plan.expect("a mesh changed");
        assert_eq!((plan.solid.len(), plan.blend.len()), (1, 0));
        assert_eq!((plan.solid[0].index_start, plan.solid[0].index_count), (6, 6));
        // The block is no longer known, so the culler stops there; b is still listed
        // until the next walk.
        assert!(!map.is_loaded(a));
    }

    /// A block with blended quads that face -Z, one for each `(array, z)` in that order: the
    /// front faces of the nodes at (4, 4, z / BS). Quads of one array end up in one part.
    fn glass(block: I16Vec3, quads: &[(u16, f32)]) -> Vec<u8> {
        let buffers = quads
            .iter()
            .map(|&(array, z)| {
                let corner = |x: f32, y: f32| Vertex {
                    pos: Vec3::new(x, y, z),
                    normal: Vec3::NEG_Z,
                    uv: Vec2::new(x, y),
                    color: [255; 4],
                    layer: 0,
                };
                MeshBuffer {
                    key: BufferKey { material: MaterialKind::Alpha, array, ..Default::default() },
                    vertices: vec![
                        corner(35.0, 35.0),
                        corner(35.0, 45.0),
                        corner(45.0, 45.0),
                        corner(45.0, 35.0),
                    ],
                    indices: vec![0, 1, 2, 2, 3, 0],
                }
            })
            .collect();
        pack(&BlockMesh {
            block,
            buffers,
            center: Vec3::splat(7.5 * BS),
            radius: 100.0,
            visibility: (1 << 36) - 1,
        })
    }

    fn frame_with(
        map: &mut MapMeshes,
        position: Vec3,
        yaw: f32,
        settings: &ViewSettings,
    ) -> GpuInbox {
        let input = CameraInput {
            player_position: position,
            eye_offset: Vec3::ZERO,
            yaw,
            ..Default::default()
        };
        let camera = CameraState::compute(&input, |_| false);
        assert_eq!(camera.position, position);
        let mut inbox = GpuInbox::default();
        map.update(0.01, &camera, settings, &|_| Some(true), &mut inbox);
        inbox
    }

    fn frame_at(map: &mut MapMeshes, position: Vec3, yaw: f32) -> GpuInbox {
        frame_with(map, position, yaw, &ViewSettings::default())
    }

    /// The index writes of a frame: page, first index, indices.
    fn index_writes(inbox: &GpuInbox) -> Vec<(u32, u32, Vec<u16>)> {
        let mut out = Vec::new();
        for cmd in &inbox.cmds {
            if let GpuCmd::Indices { data, writes } = cmd {
                for w in writes {
                    let indices = data[w.indices.clone()]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|c| u16::from_le_bytes(*c))
                        .collect();
                    out.push((w.page, w.index_start, indices));
                }
            }
        }
        out
    }

    // The quad at z = 20 comes first in the mesh, the one at z = 100 second.
    const MESH_ORDER: [u16; 12] = [0, 1, 2, 2, 3, 0, 4, 5, 6, 6, 7, 4];
    const OTHER_ORDER: [u16; 12] = [4, 5, 6, 6, 7, 4, 0, 1, 2, 2, 3, 0];
    const FRONT: Vec3 = Vec3::new(80.0, 80.0, -30.0);
    const BEHIND: Vec3 = Vec3::new(80.0, 80.0, 200.0);

    #[test]
    fn blended_triangles_are_in_order_near_the_camera() {
        let mut map = MapMeshes::new();
        let mut out = Vec::new();
        let a = I16Vec3::new(0, 0, 0);
        let b = I16Vec3::new(1, 0, 0);
        map.set_mesh(a, glass(a, &[(0, 20.0), (0, 100.0)]), &mut out).unwrap();
        map.set_mesh(b, glass(b, &[(0, 20.0), (0, 100.0)]), &mut out).unwrap();

        // From the front the quad at z = 100 is the far one and is drawn first. The second
        // block lies behind the first in the page, and its indices say so.
        let inbox = frame_at(&mut map, FRONT, 0.0);
        let plus_8 = |order: [u16; 12]| order.map(|i| i + 8).to_vec();
        assert_eq!(
            index_writes(&inbox),
            [(0, 0, OTHER_ORDER.to_vec()), (0, 12, plus_8(OTHER_ORDER))]
        );
        assert_eq!(map.stats().sorted, 2);

        // Nothing happens while the camera stays in its node.
        let inbox = frame_at(&mut map, FRONT + Vec3::new(1.0, 0.0, 0.0), 0.0);
        assert!(index_writes(&inbox).is_empty());

        // From behind, the quad at z = 20 is the far one.
        let inbox = frame_at(&mut map, BEHIND, 180.0);
        assert_eq!(
            index_writes(&inbox),
            [(0, 0, MESH_ORDER.to_vec()), (0, 12, plus_8(MESH_ORDER))]
        );

        // A new mesh is put in order at once, without the camera moving.
        out.clear();
        map.set_mesh(b, glass(b, &[(0, 100.0), (0, 20.0)]), &mut out).unwrap();
        let inbox = frame_at(&mut map, BEHIND, 180.0);
        assert_eq!(index_writes(&inbox), [(0, 12, plus_8(OTHER_ORDER))]);

        // A block that falls behind gets the order of its mesh back and is let go.
        frame_at(&mut map, FRONT, 0.0);
        let inbox = frame_at(&mut map, FRONT - Vec3::new(0.0, 0.0, 3000.0), 0.0);
        let mut writes = index_writes(&inbox);
        writes.sort();
        assert_eq!(writes, [(0, 0, MESH_ORDER.to_vec()), (0, 12, plus_8(MESH_ORDER))]);
        assert_eq!(map.stats().sorted, 0);
        let inbox = frame_at(&mut map, FRONT - Vec3::new(0.0, 0.0, 3020.0), 0.0);
        assert!(index_writes(&inbox).is_empty());
    }

    #[test]
    fn blended_parts_are_drawn_far_to_near() {
        let mut map = MapMeshes::new();
        let mut out = Vec::new();
        let a = I16Vec3::new(0, 0, 0);
        // Two textures that cannot share a draw call: two parts, each in a page of its own.
        map.set_mesh(a, glass(a, &[(0, 20.0), (1, 100.0)]), &mut out).unwrap();
        let pages = |plan: &DrawPlan| plan.blend.iter().map(|r| r.page).collect::<Vec<_>>();

        // The culler needs a few frames before the block is listed.
        let mut plan = None;
        for _ in 0..20 {
            plan = frame_at(&mut map, FRONT, 0.0).plan.or(plan);
        }
        assert_eq!(pages(&plan.expect("a plan")), [1, 0]);

        // From the other side the order turns round in the same frame.
        let inbox = frame_at(&mut map, BEHIND, 180.0);
        assert_eq!(index_writes(&inbox).len(), 2);
        assert_eq!(pages(&inbox.plan.expect("the order of the parts changed")), [0, 1]);
    }

    #[test]
    fn triangles_left_out_of_the_order_are_not_drawn() {
        let mut map = MapMeshes::new();
        let mut out = Vec::new();
        let a = I16Vec3::new(0, 0, 0);
        map.set_mesh(a, glass(a, &[(0, 20.0), (0, 100.0)]), &mut out).unwrap();
        // A camera in the plane of the first quad sees it edge-on, and Luanti's tree leaves
        // it out of the order. Its place is filled with triangles without area.
        let inbox = frame_at(&mut map, Vec3::new(80.0, 80.0, 20.0), 0.0);
        assert_eq!(index_writes(&inbox), [(0, 0, vec![4, 5, 6, 6, 7, 4, 0, 0, 0, 0, 0, 0])]);
        // In another node, both quads are there again.
        let inbox = frame_at(&mut map, FRONT, 0.0);
        assert_eq!(index_writes(&inbox), [(0, 0, OTHER_ORDER.to_vec())]);
    }

    #[test]
    fn sorting_can_be_switched_off() {
        let mut map = MapMeshes::new();
        let mut out = Vec::new();
        let a = I16Vec3::new(0, 0, 0);
        map.set_mesh(a, glass(a, &[(0, 20.0), (0, 100.0)]), &mut out).unwrap();
        let off = ViewSettings { transparency_sorting_distance: 0.0, ..Default::default() };
        assert!(index_writes(&frame_with(&mut map, FRONT, 0.0, &off)).is_empty());
        assert_eq!(index_writes(&frame_at(&mut map, FRONT, 0.0)), [(0, 0, OTHER_ORDER.to_vec())]);
        // Switched off again, the order of the mesh comes back.
        assert_eq!(
            index_writes(&frame_with(&mut map, FRONT, 0.0, &off)),
            [(0, 0, MESH_ORDER.to_vec())]
        );
        assert_eq!(map.stats().sorted, 0);
    }

    #[test]
    fn a_frame_sorts_only_so_much() {
        let mut map = MapMeshes::new();
        let mut out = Vec::new();
        // 19 blocks around the camera are within reach, each with 512 triangles.
        let quads: Vec<(u16, f32)> = (0..256).map(|i| (0, 5.0 + i as f32 * 0.5)).collect();
        for z in -1..=1 {
            for y in -1..=1 {
                for x in -1..=1 {
                    let block = I16Vec3::new(x, y, z);
                    map.set_mesh(block, glass(block, &quads), &mut out).unwrap();
                }
            }
        }
        let eye = Vec3::splat(75.0);
        // Making a sorter is the expensive part: a frame gets through six blocks.
        let frames: Vec<usize> =
            (0..5).map(|_| index_writes(&frame_at(&mut map, eye, 0.0)).len()).collect();
        assert_eq!(frames, [6, 6, 6, 1, 0]);
        // With the sorters made, all blocks fit into one frame.
        let moved = index_writes(&frame_at(&mut map, eye + Vec3::new(10.0, 0.0, 0.0), 0.0));
        assert_eq!(moved.len(), 19);
        assert_eq!(map.stats().sorted, 19);
    }

    #[test]
    fn the_farthest_meshes_go_when_memory_is_short() {
        let mut map = MapMeshes::new();
        let mut out = Vec::new();
        // Ten blocks in a row, 128 nodes apart: each has a page of the smallest size.
        let row: Vec<I16Vec3> = (0..10).map(|i| I16Vec3::new(i * 8, 0, 0)).collect();
        for &block in &row {
            map.set_mesh(block, mesh(block, &[MaterialKind::Opaque]), &mut out).unwrap();
        }
        let page = 2048 * 32 + 3072 * 2;
        let eye = |block: I16Vec3| block_middle(block);
        let short = ViewSettings { mesh_memory: 5 * page + 1000, ..Default::default() };
        let with_mesh = |map: &MapMeshes| {
            row.iter().filter(|b| map.has_mesh(**b)).map(|b| b.x / 8).collect::<Vec<_>>()
        };

        // No bound, or a wide one: all ten stay.
        frame_with(&mut map, eye(row[0]), 0.0, &ViewSettings::default());
        assert_eq!((map.stats().buffer_bytes, map.stats().given_up), (10 * page, 0));

        // Over the bound the farthest go, a little more than needed.
        let inbox = frame_with(&mut map, eye(row[0]), 0.0, &short);
        assert_eq!(with_mesh(&map), [0, 1, 2, 3]);
        assert_eq!((map.stats().buffer_bytes, map.stats().given_up), (4 * page, 6));
        let destroyed =
            inbox.cmds.iter().filter(|c| matches!(c, GpuCmd::Page(PageOp::Destroy { .. }))).count();
        assert_eq!(destroyed, 6);

        // A mesh from beyond the farthest one that is kept is not taken.
        map.set_mesh(row[9], mesh(row[9], &[MaterialKind::Opaque]), &mut out).unwrap();
        assert!(!map.has_mesh(row[9]) && map.is_loaded(row[9]));
        for _ in 0..60 {
            frame_with(&mut map, eye(row[0]), 0.0, &short);
        }
        assert!(map.take_wanted().is_empty());

        // At the other end of the row the blocks there are wanted again, the nearest first,
        // as far as the kept ones reached before; and the ones left behind have gone.
        for _ in 0..60 {
            frame_with(&mut map, eye(row[9]), 0.0, &short);
        }
        assert!(with_mesh(&map).is_empty());
        assert_eq!(map.stats().buffer_bytes, 0);
        let wanted = map.take_wanted();
        assert_eq!(wanted, [row[9], row[8], row[7], row[6]]);
        for block in wanted {
            map.set_mesh(block, mesh(block, &[MaterialKind::Opaque]), &mut out).unwrap();
        }
        frame_with(&mut map, eye(row[9]), 0.0, &short);
        assert_eq!(with_mesh(&map), [6, 7, 8, 9]);
        assert_eq!(map.stats().given_up, 6);

        // With as much in memory as when meshes had to go, the horizon stays where it is.
        for _ in 0..600 {
            frame_with(&mut map, eye(row[9]), 0.0, &short);
        }
        assert!(map.take_wanted().is_empty());
        // When the game unloads blocks there is room again, and the horizon moves out step
        // by step until memory is as full as before.
        map.remove(row[6], &mut out);
        map.remove(row[7], &mut out);
        let mut returned = Vec::new();
        for _ in 0..2000 {
            frame_with(&mut map, eye(row[9]), 0.0, &short);
            for block in map.take_wanted() {
                map.set_mesh(block, mesh(block, &[MaterialKind::Opaque]), &mut out).unwrap();
                returned.push(block);
            }
        }
        assert_eq!(returned, [row[5], row[4]]);
        assert_eq!(with_mesh(&map), [4, 5, 8, 9]);
        assert_eq!(map.stats().given_up, 4);

        // What is near stays, however little memory there is.
        frame_with(&mut map, eye(row[9]), 0.0, &ViewSettings { mesh_memory: 1, ..short });
        assert_eq!(with_mesh(&map), [9]);

        // Without a bound, everything that is loaded is wanted back.
        frame_with(&mut map, eye(row[9]), 0.0, &ViewSettings { mesh_memory: 0, ..short });
        let mut wanted = map.take_wanted();
        wanted.sort_by_key(|b| b.x);
        let loaded: Vec<I16Vec3> = [0, 1, 2, 3, 4, 5, 8].map(|i| row[i]).to_vec();
        assert_eq!(wanted, loaded);
        assert_eq!(map.stats().given_up, 0);
    }

    #[test]
    fn losing_the_gpu_asks_for_all_meshes() {
        let mut map = MapMeshes::new();
        let mut out = Vec::new();
        let a = I16Vec3::new(0, 0, 0);
        map.set_mesh(a, mesh(a, &[MaterialKind::Opaque]), &mut out).unwrap();
        map.set_loaded(I16Vec3::new(5, 0, 0));
        assert_eq!(map.forget_gpu(), [a]);
        assert!(map.is_loaded(a) && !map.has_mesh(a));
        assert_eq!(map.stats().vertices, 0);
        out.clear();
        map.set_mesh(a, mesh(a, &[MaterialKind::Opaque]), &mut out).unwrap();
        assert!(matches!(out[0], GpuCmd::Page(PageOp::Create { page: 0, .. })));
    }
}
