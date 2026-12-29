//! Between the last media file and the first view of the world: loading every texture of
//! every node type. That takes a second or two with a big game, so it is cut into slices, and
//! the page stays alive.
use super::core::clock;
use crate::app::gameview::GameView;
use crate::app::hud::Media;
use crate::app::view::{MapView, Workers};
use crate::gpu::Gpu;
use crate::recording::read_node_mesh;
use ruanti_game::Game;
use ruanti_mesh::{
    LightTable, MeshProvider, MeshSettings, NodeMesh, NodeVisuals, RequiredTextures, TextureProvider,
    TextureSettings, animation_frames,
};
use ruanti_types::{DrawType, TileAnimation};
use ruanti_worker::mesher::Mesher;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

/// Milliseconds of work per frame.
const SLICE: f64 = 10.0;

/// The models of nodes, read beforehand.
#[derive(Default)]
struct Models(HashMap<String, Option<NodeMesh>>);

impl MeshProvider for Models {
    fn mesh(&self, name: &str) -> Option<NodeMesh> {
        self.0.get(name)?.clone()
    }
}

enum Work {
    Texture(String, TileAnimation),
    Palette(String),
    Average(String),
    Model(String),
}

enum Stage {
    /// Waiting for Luanti's own images and for the renderer.
    Waiting,
    Loading,
    /// The node types are done; the rest of the view gets ready.
    View(Arc<NodeVisuals>),
    Done,
}

pub struct Preparation {
    stage: Stage,
    work: Vec<Work>,
    total: usize,
    models: Models,
}

impl Default for Preparation {
    fn default() -> Self {
        Preparation { stage: Stage::Waiting, work: Vec::new(), total: 0, models: Models::default() }
    }
}

/// Loads one texture the way `NodeVisuals::build` will ask for it, so that it is there then.
fn load(name: &str, animation: &TileAnimation, textures: &mut dyn TextureProvider) {
    if *animation != TileAnimation::None
        && let Some(size) = textures.size(name)
    {
        let (frames, _) = animation_frames(name, animation, size);
        if frames.len() > 1 && textures.load(&frames).is_some() {
            return;
        }
    }
    textures.load(&[name.to_owned()]);
}

impl Preparation {
    #[allow(clippy::too_many_arguments)]
    /// Works for a moment. Returns whether everything is ready for the world.
    pub fn step(
        &mut self,
        game: &Game,
        node_defs_packet: &[u8],
        view: &mut MapView,
        game_view: &mut GameView,
        media: &mut Media,
        workers: &mut Workers,
        gpu: &Gpu,
    ) -> bool {
        match &self.stage {
            Stage::Waiting => {
                if media.base_loaded && media.node_textures(gpu).is_some() {
                    self.plan(game);
                    self.stage = Stage::Loading;
                }
                false
            }
            Stage::Loading => {
                if self.load_some(media, gpu) {
                    let visuals = self.build(game, node_defs_packet, view, media, workers, gpu);
                    self.stage = Stage::View(visuals);
                }
                false
            }
            Stage::View(visuals) => {
                if game_view.prepare(game, visuals, media, gpu) {
                    self.stage = Stage::Done;
                }
                false
            }
            Stage::Done => true,
        }
    }

    /// How far it is, 0 to 1.
    pub fn fraction(&self) -> f32 {
        match self.stage {
            Stage::Waiting => 0.0,
            Stage::Loading => 0.9 * (1.0 - self.work.len() as f32 / self.total.max(1) as f32),
            Stage::View(_) => 0.9,
            Stage::Done => 1.0,
        }
    }

    fn plan(&mut self, game: &Game) {
        let RequiredTextures { tiles, palettes, averages } =
            NodeVisuals::required_textures(&game.nodes, &TextureSettings::default());
        let models: BTreeSet<&str> = game
            .nodes
            .iter()
            .filter(|(_, def)| def.drawtype == DrawType::Mesh && !def.mesh.is_empty())
            .map(|(_, def)| def.mesh.as_str())
            .collect();
        let models = models.into_iter().map(|name| Work::Model(name.to_owned()));
        self.work = models.collect();
        self.work.extend(averages.into_iter().map(Work::Average));
        self.work.extend(palettes.into_iter().map(Work::Palette));
        self.work.extend(tiles.into_iter().map(|(name, animation)| Work::Texture(name, animation)));
        // From the end, so that places in the arrays follow the order of the names.
        self.work.reverse();
        self.total = self.work.len();
    }

    /// Returns whether nothing is left.
    fn load_some(&mut self, media: &mut Media, gpu: &Gpu) -> bool {
        let start = clock();
        let Media { source, nodes, models, .. } = media;
        let Some(textures) = nodes.as_mut() else { return false };
        while clock() - start < SLICE {
            let mut provider = textures.provider(source);
            match self.work.pop() {
                Some(Work::Texture(name, animation)) => load(&name, &animation, &mut provider),
                Some(Work::Palette(name)) => drop(provider.image(&name)),
                Some(Work::Average(name)) => drop(provider.average_color(&name)),
                Some(Work::Model(name)) => {
                    let mesh = match models.get(&name).map(|data| read_node_mesh(&name, data)) {
                        Some(Ok(mesh)) => Some(mesh),
                        Some(Err(e)) => {
                            log::warn!("model {name:?}: {e}");
                            None
                        }
                        None => {
                            log::warn!("model {name:?} is not among the media");
                            None
                        }
                    };
                    self.models.0.insert(name, mesh);
                }
                None => break,
            }
        }
        // Mipmaps are made here, so it belongs to the slice.
        textures.flush(&mut gpu.lock().cmds);
        self.work.is_empty()
    }

    fn build(
        &mut self,
        game: &Game,
        node_defs_packet: &[u8],
        view: &mut MapView,
        media: &mut Media,
        workers: &mut Workers,
        gpu: &Gpu,
    ) -> Arc<NodeVisuals> {
        let Media { source, nodes, .. } = media;
        let textures = nodes.as_mut().expect("it was there while the textures were loaded");
        let visuals = Arc::new(NodeVisuals::build(
            &game.nodes,
            &TextureSettings::default(),
            &mut textures.provider(source),
            &self.models,
        ));
        textures.flush(&mut gpu.lock().cmds);
        self.models.0.clear();
        if !textures.failed().is_empty() {
            log::warn!("{} textures could not be made", textures.failed().len());
        }
        let settings = MeshSettings {
            smooth_lighting: game.settings.smooth_lighting,
            waving_water: true,
            light: LightTable(*game.light_curve.table()),
            ..Default::default()
        };
        let protocol = game.login.protocol_version;
        workers.configure(&Mesher::config_bytes(node_defs_packet, protocol, &visuals, &settings));
        view.set_mesher(Some(Mesher::new(game.nodes.clone(), visuals.clone(), settings)));
        visuals
    }
}
