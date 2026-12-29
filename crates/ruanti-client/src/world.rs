//! From map blocks to meshes on the GPU: which block is meshed when, and where.
//!
//! The map itself belongs to the game. This asks it for snapshots of blocks through
//! [`BlockStore`], has them meshed (by the workers, or on the spot for what the player just
//! changed) and hands the results to [`MapMeshes`].
use crate::gpu::GpuCmd;
use crate::mapmesh::MapMeshes;
use crate::sched::{MeshQueue, MeshResult};
use glam::{I16Vec3, IVec3};
use ruanti_mesh::MeshInput;
use ruanti_types::{MAP_BLOCKSIZE, MapBlock, NodeDefs, block_index};
use ruanti_worker::mesher::Mesher;
use std::collections::{HashMap, VecDeque};

/// Where the nodes are.
pub trait BlockStore {
    fn block(&self, pos: I16Vec3) -> Option<&MapBlock>;
}

#[cfg(feature = "game")]
impl BlockStore for ruanti_sim::map::Map {
    fn block(&self, pos: I16Vec3) -> Option<&MapBlock> {
        ruanti_sim::map::Map::block(self, pos).map(|block| block.data())
    }
}

impl BlockStore for HashMap<I16Vec3, MapBlock> {
    fn block(&self, pos: I16Vec3) -> Option<&MapBlock> {
        self.get(&pos)
    }
}

/// Meshing somewhere else; `crate::web::mesh_pool::MeshPool` in the browser.
pub trait MeshWorkers {
    /// How many jobs can be submitted right now.
    fn idle(&self) -> usize;
    /// Takes a job (`MeshInput::to_bytes`); false if there is no room after all.
    fn submit(&mut self, ticket: u64, input: &[u8]) -> bool;
    /// Results that have arrived. Every job that was taken gives one.
    fn drain(&mut self, out: &mut Vec<MeshResult>);
}

/// How much one frame may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    /// Blocks meshed on the spot when there are no workers.
    pub local_meshes: usize,
    /// Blocks that the player changed, meshed on the spot. More wait for the workers.
    pub urgent_meshes: usize,
    /// Bytes of meshes handed to the GPU; what is over waits for the next frame. One mesh
    /// always goes through.
    pub upload_bytes: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Budget { local_meshes: 4, urgent_meshes: 8, upload_bytes: 2 << 20 }
    }
}

/// Counts since the start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PipelineStats {
    /// Meshes that reached the GPU.
    pub built: u64,
    /// Of those, meshed on the spot.
    pub local: u64,
    /// Results that nobody wanted any more.
    pub stale: u64,
    pub failed: u64,
    pub mesh_bytes: u64,
}

#[derive(Default)]
pub struct MeshPipeline {
    queue: MeshQueue,
    mesher: Option<Mesher>,
    results: Vec<MeshResult>,
    /// Meshes that wait for room in a frame's upload budget.
    ready: VecDeque<(I16Vec3, Vec<u8>)>,
    finished: Vec<I16Vec3>,
    stats: PipelineStats,
    /// The node with the cracks of digging.
    crack: Option<I16Vec3>,
}

impl MeshPipeline {
    pub fn new() -> Self {
        Self::default()
    }

    /// The mesher for blocks that are meshed on the spot. The workers must have the same
    /// configuration. After a change, request every block again: meshes made with the old
    /// one are not told apart.
    pub fn set_mesher(&mut self, mesher: Option<Mesher>) {
        self.mesher = mesher;
    }

    pub fn has_mesher(&self) -> bool {
        self.mesher.is_some()
    }

    /// The node whose faces get the cracks of digging, in meshes made from now on.
    pub fn set_crack(&mut self, node: Option<I16Vec3>) {
        self.crack = node;
    }

    /// What a mesher needs to know about a block and the nodes around it.
    fn input(&self, block: I16Vec3, store: &dyn BlockStore) -> MeshInput {
        let mut input = MeshInput::from_blocks(block, 1, |at| store.block(at));
        if let Some(node) = self.crack {
            let inside = node.as_ivec3() - block.as_ivec3() * 16;
            if inside.cmpge(glam::IVec3::ZERO).all() && inside.cmplt(glam::IVec3::splat(16)).all() {
                input.crack = Some(inside.as_i16vec3());
            }
        }
        input
    }

    /// The block, or one next to it, has changed. `urgent`: the player did it.
    pub fn request(&mut self, block: I16Vec3, urgent: bool) {
        self.queue.request(block, urgent);
    }

    /// A block has arrived or changed: it and the six around it need a new mesh, as far as
    /// they are there.
    pub fn request_with_neighbours(&mut self, block: I16Vec3, urgent: bool, store: &dyn BlockStore) {
        self.queue.request(block, urgent);
        for axis in 0..3 {
            for step in [-1, 1] {
                let mut at = block.as_ivec3();
                at[axis] += step;
                let Ok(at) = I16Vec3::try_from(at) else { continue };
                if store.block(at).is_some() {
                    self.queue.request(at, urgent);
                }
            }
        }
    }

    /// The block is gone from the map.
    pub fn forget(&mut self, block: I16Vec3) {
        self.queue.cancel(block);
    }

    /// Blocks that wait for a mesh, and jobs under way.
    pub fn waiting(&self) -> (usize, usize) {
        (self.queue.pending(), self.queue.in_flight())
    }

    pub fn stats(&self) -> PipelineStats {
        self.stats
    }

    /// Blocks whose mesh reached the GPU since the last call, for whoever has to tell the
    /// server.
    pub fn take_finished(&mut self) -> Vec<I16Vec3> {
        std::mem::take(&mut self.finished)
    }

    fn accept(&mut self, ticket: u64, mesh: Vec<u8>) {
        let Some(block) = self.queue.finish(ticket) else {
            self.stats.stale += 1;
            return;
        };
        // A newer mesh of a block that still waits here takes its place.
        match self.ready.iter_mut().find(|(waiting, _)| *waiting == block) {
            Some(waiting) => {
                waiting.1 = mesh;
                self.stats.stale += 1;
            }
            None => self.ready.push_back((block, mesh)),
        }
    }

    fn mesh_here(&mut self, block: I16Vec3, ticket: u64, store: &dyn BlockStore) {
        let Some(mesher) = &self.mesher else {
            self.queue.finish(ticket);
            return;
        };
        let input = self.input(block, store);
        let mesh = mesher.mesh_input(&input);
        self.stats.local += 1;
        self.accept(ticket, mesh);
    }

    /// Call once per frame. `camera_block` is the block the camera is in.
    pub fn step(
        &mut self,
        camera_block: I16Vec3,
        store: &dyn BlockStore,
        mut workers: Option<&mut dyn MeshWorkers>,
        meshes: &mut MapMeshes,
        cmds: &mut Vec<GpuCmd>,
        budget: &Budget,
    ) {
        if let Some(workers) = workers.as_deref_mut() {
            workers.drain(&mut self.results);
            for MeshResult { ticket, result } in std::mem::take(&mut self.results) {
                match result {
                    Ok(mesh) => self.accept(ticket, mesh),
                    Err(reason) => {
                        self.queue.finish(ticket);
                        if self.stats.failed == 0 {
                            log::warn!("a block could not be meshed: {reason}");
                        }
                        self.stats.failed += 1;
                    }
                }
            }
        }
        self.queue.set_camera(camera_block);

        if self.mesher.is_some() {
            for _ in 0..budget.urgent_meshes {
                let Some(job) = self.queue.next_urgent() else { break };
                if store.block(job.block).is_some() {
                    self.mesh_here(job.block, job.ticket, store);
                } else {
                    self.queue.finish(job.ticket);
                }
            }
        }
        match workers {
            Some(workers) => {
                while workers.idle() > 0 {
                    let Some(job) = self.queue.next() else { break };
                    if store.block(job.block).is_none() {
                        self.queue.finish(job.ticket);
                        continue;
                    }
                    let input = self.input(job.block, store);
                    if !workers.submit(job.ticket, &input.to_bytes()) {
                        // No room after all: the block takes its turn again.
                        self.queue.finish(job.ticket);
                        self.queue.request(job.block, false);
                        break;
                    }
                }
            }
            None => {
                for _ in 0..budget.local_meshes {
                    let Some(job) = self.queue.next() else { break };
                    if store.block(job.block).is_some() {
                        self.mesh_here(job.block, job.ticket, store);
                    } else {
                        self.queue.finish(job.ticket);
                    }
                }
            }
        }

        let mut bytes = 0;
        while let Some((block, mesh)) = self.ready.pop_front() {
            // The block may have left the map while its mesh waited here.
            if store.block(block).is_none() {
                self.stats.stale += 1;
                continue;
            }
            bytes += mesh.len();
            self.stats.mesh_bytes += mesh.len() as u64;
            match meshes.set_mesh(block, mesh, cmds) {
                Ok(()) => {
                    self.stats.built += 1;
                    self.finished.push(block);
                }
                Err(e) => {
                    if self.stats.failed == 0 {
                        log::warn!("a mesh for {block} is damaged: {e}");
                    }
                    self.stats.failed += 1;
                }
            }
            if bytes >= budget.upload_bytes {
                break;
            }
        }
    }
}

/// What the camera and the occlusion culler ask about single nodes.
pub struct Occluders {
    /// By content id: light passes through the node. The others block sight, as in the
    /// reference.
    see_through: Vec<bool>,
    /// By content id: the node stops the player, and with that the camera behind them.
    walkable: Vec<bool>,
}

impl Occluders {
    pub fn new(defs: &NodeDefs) -> Self {
        let mut see_through = vec![false; defs.len()];
        let mut walkable = vec![false; defs.len()];
        for (id, def) in defs.iter() {
            see_through[id as usize] = def.light_propagates;
            walkable[id as usize] = def.walkable;
        }
        Occluders { see_through, walkable }
    }

    fn content(store: &dyn BlockStore, node: IVec3) -> Option<u16> {
        let size = i32::from(MAP_BLOCKSIZE);
        let block = I16Vec3::try_from(node.div_euclid(IVec3::splat(size))).ok()?;
        let at = node.rem_euclid(IVec3::splat(size)).as_usizevec3();
        Some(store.block(block)?.nodes[block_index(at.x, at.y, at.z)].content)
    }

    /// Whether one can see through the node, which is what the occlusion culler asks.
    /// `None` where the map is not loaded.
    pub fn lookup(&self, store: &dyn BlockStore, node: IVec3) -> Option<bool> {
        let content = Self::content(store, node)?;
        // Unknown nodes are drawn as full cubes.
        Some(self.see_through.get(content as usize).copied().unwrap_or(false))
    }

    /// Whether the camera has to stay out of the node. Not where the map is not loaded.
    pub fn walkable(&self, store: &dyn BlockStore, node: IVec3) -> bool {
        Self::content(store, node)
            .is_some_and(|content| self.walkable.get(content as usize).copied().unwrap_or(true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruanti_mesh::{MeshSettings, NodeVisuals, TextureSettings};
    use ruanti_types::{MapNode, NodeDef, TextureRef};
    use ruanti_worker::pack::PackedView;

    struct OneTexture;

    impl ruanti_mesh::TextureProvider for OneTexture {
        fn size(&mut self, _: &str) -> Option<glam::UVec2> {
            Some(glam::UVec2::splat(16))
        }
        fn load(&mut self, _: &[String]) -> Option<TextureRef> {
            Some(TextureRef { array: 0, layer: 0 })
        }
        fn image(&mut self, _: &str) -> Option<ruanti_mesh::Image> {
            None
        }
        fn average_color(&mut self, _: &str) -> Option<ruanti_types::Color> {
            None
        }
    }

    const STONE: u16 = 1;

    fn mesher() -> Mesher {
        let mut defs = NodeDefs::default();
        let mut stone = NodeDef { name: "stone".into(), ..Default::default() };
        for tile in &mut stone.tiles {
            tile.name = "stone.png".into();
        }
        defs.insert(STONE, stone);
        let visuals = NodeVisuals::build(&defs, &TextureSettings::default(), &mut OneTexture, &());
        Mesher::new(defs, visuals, MeshSettings::default())
    }

    /// A block of air with a floor of stone.
    fn block() -> MapBlock {
        let mut nodes = Box::new([MapNode { param1: 15, ..MapNode::AIR }; 4096]);
        for z in 0..16 {
            for x in 0..16 {
                nodes[block_index(x, 0, z)] = MapNode::new(STONE);
            }
        }
        MapBlock {
            nodes,
            is_underground: false,
            generated: true,
            lighting_complete: 0xFFFF,
            meta: HashMap::new(),
        }
    }

    /// Workers that mesh when they are drained, a call later than they were asked.
    struct Later {
        mesher: Mesher,
        jobs: Vec<(u64, Vec<u8>)>,
        room: usize,
    }

    impl MeshWorkers for Later {
        fn idle(&self) -> usize {
            self.room - self.jobs.len()
        }
        fn submit(&mut self, ticket: u64, input: &[u8]) -> bool {
            self.jobs.push((ticket, input.to_vec()));
            true
        }
        fn drain(&mut self, out: &mut Vec<MeshResult>) {
            out.extend(self.jobs.drain(..).map(|(ticket, input)| MeshResult {
                ticket,
                result: self.mesher.mesh(&input).map_err(|e| e.to_string()),
            }));
        }
    }

    #[test]
    fn blocks_are_meshed_here_or_by_workers() {
        let mut store = HashMap::new();
        for x in 0..6 {
            store.insert(I16Vec3::new(x, 0, 0), block());
        }
        let mut meshes = MapMeshes::new();
        let mut cmds = Vec::new();
        let budget = Budget { local_meshes: 2, ..Default::default() };

        // Without workers: two per frame, nearest first.
        let mut pipeline = MeshPipeline::new();
        pipeline.set_mesher(Some(mesher()));
        for &at in store.keys() {
            pipeline.request(at, false);
        }
        pipeline.step(I16Vec3::new(5, 0, 0), &store, None, &mut meshes, &mut cmds, &budget);
        assert_eq!(pipeline.take_finished(), [I16Vec3::new(5, 0, 0), I16Vec3::new(4, 0, 0)]);
        assert!(meshes.has_mesh(I16Vec3::new(5, 0, 0)) && !meshes.has_mesh(I16Vec3::new(0, 0, 0)));
        assert_eq!(pipeline.waiting(), (4, 0));

        // With workers the rest goes out at once and comes back in the next frame.
        let mut workers = Later { mesher: mesher(), jobs: Vec::new(), room: 3 };
        let at = I16Vec3::new(5, 0, 0);
        pipeline.step(at, &store, Some(&mut workers), &mut meshes, &mut cmds, &budget);
        assert_eq!(pipeline.waiting(), (1, 3));
        assert!(pipeline.take_finished().is_empty());
        // What the player changed does not wait for them.
        pipeline.request(I16Vec3::new(3, 0, 0), true);
        // A block that leaves the map takes its mesh with it.
        store.remove(&I16Vec3::new(2, 0, 0));
        pipeline.forget(I16Vec3::new(2, 0, 0));
        pipeline.step(at, &store, Some(&mut workers), &mut meshes, &mut cmds, &budget);
        let mut finished = pipeline.take_finished();
        finished.sort_by_key(|b| b.x);
        assert_eq!(finished, [I16Vec3::new(1, 0, 0), I16Vec3::new(3, 0, 0)]);
        assert!(!meshes.has_mesh(I16Vec3::new(2, 0, 0)));
        pipeline.step(at, &store, Some(&mut workers), &mut meshes, &mut cmds, &budget);
        assert_eq!(pipeline.take_finished(), [I16Vec3::new(0, 0, 0)]);
        assert_eq!(pipeline.waiting(), (0, 0));
        let stats = pipeline.stats();
        // The worker's mesh of the urgent block came after the one made here, and was dropped.
        assert_eq!((stats.built, stats.local, stats.stale, stats.failed), (5, 3, 2, 0));
        assert!(cmds.iter().any(|c| matches!(c, GpuCmd::Block { .. })));
    }

    #[test]
    fn uploads_keep_to_the_budget() {
        let mut store = HashMap::new();
        for x in 0..4 {
            store.insert(I16Vec3::new(x, 0, 0), block());
        }
        let mut pipeline = MeshPipeline::new();
        pipeline.set_mesher(Some(mesher()));
        for &at in store.keys() {
            pipeline.request(at, false);
        }
        let size = {
            let input = MeshInput::from_blocks(I16Vec3::ZERO, 1, |at| store.block(at));
            let mesh = mesher().mesh_input(&input);
            assert!(PackedView::new(&mesh).is_ok());
            mesh.len()
        };
        let mut meshes = MapMeshes::new();
        let mut cmds = Vec::new();
        let budget = Budget { local_meshes: 4, urgent_meshes: 0, upload_bytes: size + 1 };
        pipeline.step(I16Vec3::ZERO, &store, None, &mut meshes, &mut cmds, &budget);
        assert_eq!(pipeline.take_finished().len(), 2);
        pipeline.step(I16Vec3::ZERO, &store, None, &mut meshes, &mut cmds, &budget);
        assert_eq!(pipeline.take_finished().len(), 2);
    }

    #[test]
    fn occluders_follow_the_node_types() {
        let mut store = HashMap::new();
        store.insert(I16Vec3::new(0, -1, 0), block());
        let occluders = Occluders::new(mesher().defs());
        assert_eq!(occluders.lookup(&store, IVec3::new(3, -16, 3)), Some(false));
        assert_eq!(occluders.lookup(&store, IVec3::new(3, -15, 3)), Some(true));
        assert_eq!(occluders.lookup(&store, IVec3::new(3, 0, 3)), None);
        assert!(occluders.walkable(&store, IVec3::new(3, -16, 3)));
        assert!(!occluders.walkable(&store, IVec3::new(3, -15, 3)));
        assert!(!occluders.walkable(&store, IVec3::new(3, 0, 3)));
    }
}
