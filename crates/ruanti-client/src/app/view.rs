//! The Bevy side of the map's view: the resource and the meshing workers.
use crate::world::MeshWorkers;
use bevy::prelude::*;

pub use crate::mapview::MapView;

pub struct ViewPlugin;

impl Plugin for ViewPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MapView>().insert_non_send(Workers::default());
    }
}

impl MeshWorkers for crate::web::mesh_pool::MeshPool {
    fn idle(&self) -> usize {
        Self::idle(self)
    }

    fn submit(&mut self, ticket: u64, input: &[u8]) -> bool {
        Self::submit(self, ticket, input)
    }

    fn drain(&mut self, out: &mut Vec<crate::sched::MeshResult>) {
        Self::drain(self, out);
    }
}

/// The meshing workers. Not `Send`: they are browser objects.
#[derive(Default)]
pub struct Workers {
    pool: Option<crate::web::mesh_pool::MeshPool>,
}

impl Workers {
    /// Starts as many workers as the reference client has meshing threads: a quarter of the
    /// processors, one to three. `base` is the folder with the scripts.
    pub fn start(&mut self, base: &str) {
        if self.pool.is_some() {
            return;
        }
        let cores = web_sys::window().map_or(1.0, |w| w.navigator().hardware_concurrency());
        let count = ((cores / 4.0) as usize).clamp(1, 3);
        match crate::web::mesh_pool::MeshPool::new(base, count) {
            Ok(pool) => self.pool = Some(pool),
            Err(e) => log::warn!("no meshing workers, so the page meshes by itself: {e:?}"),
        }
    }

    /// Tells the workers how to mesh, with the bytes of `Mesher::config_bytes`.
    pub fn configure(&mut self, config: &[u8]) {
        if let Some(pool) = &mut self.pool {
            pool.configure(config);
        }
    }

    /// The workers, unless there are none or they cannot be started: then the page meshes.
    pub fn usable(&mut self) -> Option<&mut dyn MeshWorkers> {
        let pool = self.pool.as_mut()?;
        if pool.broken().is_some() {
            return None;
        }
        Some(pool)
    }
}
