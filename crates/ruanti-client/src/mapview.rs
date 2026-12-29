//! The view of the world: the camera, what the sky looks like, and the meshes of the map.
//!
//! [`MapView`] is where the game plugs in. It sets the camera and the environment, tells
//! which blocks have arrived, changed or gone, and calls [`MapView::frame`] once per frame
//! with the map; meshing, culling and the frame's numbers for the shaders follow from that.
use crate::camera::{CameraInput, CameraState};
use crate::gpu::Gpu;
use crate::mapmesh::{MapMeshes, MapStats, ViewSettings};
use crate::scene::{Environment, frame_params};
use crate::world::{BlockStore, Budget, MeshPipeline, MeshWorkers, Occluders};
use glam::{I16Vec3, IVec3};
use ruanti_worker::mesher::Mesher;

#[cfg_attr(feature = "app", derive(bevy::prelude::Resource))]
#[derive(Default)]
pub struct MapView {
    /// Where the camera is; set it before [`MapView::frame`].
    pub camera: CameraInput,
    pub environment: Environment,
    pub settings: ViewSettings,
    pub budget: Budget,
    meshes: MapMeshes,
    pipeline: MeshPipeline,
    nodes: Option<Occluders>,
    state: Option<CameraState>,
    /// The renderer's start count that the meshes on the GPU belong to.
    epoch: u32,
    gpu_lost: bool,
}

impl MapView {
    /// The mesher for blocks that are meshed on the spot, and with it the node types. The
    /// workers need the same configuration (`Mesher::config_bytes`). Request all blocks again
    /// after a change.
    pub fn set_mesher(&mut self, mesher: Option<Mesher>) {
        self.nodes = mesher.as_ref().map(|m| Occluders::new(m.defs()));
        self.pipeline.set_mesher(mesher);
    }

    /// A block has arrived or changed. `urgent`: the player did it, so it is meshed in this
    /// frame. The blocks around it get a new mesh too, as far as they are in `store`.
    pub fn block_changed(&mut self, block: I16Vec3, urgent: bool, store: &dyn BlockStore) {
        self.meshes.set_loaded(block);
        self.pipeline.request_with_neighbours(block, urgent, store);
    }

    /// A block is in the map now. Unlike [`MapView::block_changed`] this asks for no mesh:
    /// it is for a game that names the blocks to mesh itself, with
    /// [`MapView::request_mesh`].
    pub fn block_loaded(&mut self, block: I16Vec3) {
        self.meshes.set_loaded(block);
    }

    /// Only this block needs a new mesh.
    pub fn request_mesh(&mut self, block: I16Vec3, urgent: bool) {
        self.pipeline.request(block, urgent);
    }

    /// The node that shows the cracks of digging, if any. Meshes that are made from now on
    /// mark its faces; ask for a new mesh of its block when it changes.
    pub fn set_crack(&mut self, node: Option<I16Vec3>) {
        self.pipeline.set_crack(node);
    }

    /// The block is gone from the map.
    pub fn block_removed(&mut self, block: I16Vec3, gpu: &Gpu) {
        self.pipeline.forget(block);
        self.meshes.remove(block, &mut gpu.lock().cmds);
    }

    /// Blocks whose mesh reached the GPU since the last call.
    pub fn take_finished(&mut self) -> Vec<I16Vec3> {
        self.pipeline.take_finished()
    }

    /// The camera of the last frame.
    pub fn camera_state(&self) -> Option<&CameraState> {
        self.state.as_ref()
    }

    pub fn map_stats(&self) -> MapStats {
        self.meshes.stats()
    }

    pub fn pipeline(&self) -> &MeshPipeline {
        &self.pipeline
    }

    /// True once after the browser took the graphics context away and gave a new one.
    /// Meshes come back by themselves; textures have to be sent again by whoever made them.
    pub fn take_gpu_lost(&mut self) -> bool {
        std::mem::take(&mut self.gpu_lost)
    }

    /// Does a frame's work for the map: takes finished meshes, hands out new jobs, decides
    /// what is visible and gives the renderer the camera. Does nothing until the renderer
    /// has started. The camera is worked out from [`MapView::camera`].
    pub fn frame(
        &mut self,
        dtime: f32,
        store: &dyn BlockStore,
        workers: Option<&mut dyn MeshWorkers>,
        gpu: &Gpu,
    ) {
        let nodes = &self.nodes;
        let camera = CameraState::compute(&self.camera, |node| {
            nodes.as_ref().is_some_and(|n| n.walkable(store, node))
        });
        self.frame_with(dtime, camera, store, workers, gpu);
    }

    /// Like [`MapView::frame`], with a camera that was worked out elsewhere: the fields of
    /// `ruanti_fx`'s `CameraFrame` have the same names and meanings. [`MapView::camera`] is
    /// not looked at.
    pub fn frame_with(
        &mut self,
        dtime: f32,
        camera: CameraState,
        store: &dyn BlockStore,
        workers: Option<&mut dyn MeshWorkers>,
        gpu: &Gpu,
    ) {
        let mut inbox = gpu.lock();
        if inbox.limits.is_none() {
            return;
        }
        if inbox.epoch != self.epoch {
            if self.epoch != 0 {
                self.gpu_lost = true;
            }
            self.epoch = inbox.epoch;
            for block in self.meshes.forget_gpu() {
                self.pipeline.request(block, false);
            }
        }
        for block in self.meshes.take_wanted() {
            self.pipeline.request(block, false);
        }
        self.pipeline.step(
            camera.block(),
            store,
            workers,
            &mut self.meshes,
            &mut inbox.cmds,
            &self.budget,
        );
        let nodes = &self.nodes;
        let lookup = |node: IVec3| nodes.as_ref().and_then(|n| n.lookup(store, node));
        self.meshes.update(dtime, &camera, &self.settings, &lookup, &mut inbox);
        inbox.frame = frame_params(&camera, &self.environment);
        self.state = Some(camera);
    }
}

impl MapView {
    /// One node has changed. Its block gets a new mesh, and so do the blocks of the nodes
    /// around it, whose faces and corner shading depend on it.
    pub fn node_changed(&mut self, node: IVec3, urgent: bool) {
        let mut seen = [None; 8];
        for dz in -1..=1 {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let at = (node + IVec3::new(dx, dy, dz)).div_euclid(IVec3::splat(16));
                    let Ok(block) = I16Vec3::try_from(at) else { continue };
                    if seen.contains(&Some(block)) || !self.meshes.is_loaded(block) {
                        continue;
                    }
                    if let Some(free) = seen.iter_mut().find(|s| s.is_none()) {
                        *free = Some(block);
                    }
                    self.pipeline.request(block, urgent);
                }
            }
        }
    }
}
