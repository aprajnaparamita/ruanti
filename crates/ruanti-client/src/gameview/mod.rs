//! Everything of the game that is drawn and is not the map: the camera, sky and fog, objects,
//! the hand, particles, marks over the picture, and the minimap.
//!
//! [`GameView`] reads the game's state once per frame and tells the renderer what to draw. It
//! decides nothing about the game. The game's loop calls [`GameView::prepare`] after the
//! definitions have arrived, [`GameView::event`] for everything the game reports, and
//! [`GameView::frame`] once per frame after `Game::frame`.
pub mod assets;
pub mod effects;
pub mod items;
pub mod minimap;
pub mod objects;
pub mod preview;
mod sky;
pub mod wield;

use crate::camera::CameraState;
use crate::gpu::{FxFrame, Gpu, GpuCmd, ModelFrame};
use crate::itemart::ItemWorld;
use crate::mapview::MapView;
use crate::media::Media;
use crate::scene::Crack;
use crate::world::MeshWorkers;
use assets::{Assets, Images, MeshIds};
use glam::{Mat4, UVec2, Vec4};
use ruanti_fx::{
    Atmosphere, AtmosphereInput, CameraFrame, CameraMode, CloudSettings, Fog, Rng, SkySettings,
};
use ruanti_game::{Game, GameEvent};
use ruanti_mesh::NodeVisuals;
use ruanti_types::BS;
use std::sync::Arc;

/// The image with the cracks of digging, the stages one below the other.
const CRACK_IMAGE: &str = "crack_anylength.png";

/// What the parts of the view know about the frame.
#[derive(Clone, Copy, Debug)]
pub struct FrameInfo {
    pub dtime: f32,
    /// Seconds since the view began.
    pub time: f64,
    pub camera: CameraFrame,
    /// From BS units relative to the camera offset to clip space, depth 0 to 1.
    pub clip: Mat4,
    /// Size of the picture in pixels.
    pub screen: UVec2,
    /// The fog of the world.
    pub fog: Fog,
    /// 0 to 1000: how much of the light is daylight now.
    pub daynight_ratio: u32,
}

/// Luanti's matrices give a depth of -1 to 1; the renderer wants 0 to 1.
pub(crate) const DEPTH_ZERO_TO_ONE: Mat4 = Mat4::from_cols(
    Vec4::new(1.0, 0.0, 0.0, 0.0),
    Vec4::new(0.0, 1.0, 0.0, 0.0),
    Vec4::new(0.0, 0.0, 0.5, 0.0),
    Vec4::new(0.0, 0.0, 0.5, 1.0),
);

/// From positions relative to the camera offset to the renderer's clip space.
pub fn clip_matrix(frame: &CameraFrame) -> Mat4 {
    DEPTH_ZERO_TO_ONE * frame.projection * frame.view
}

/// The game's camera in the form the map's view takes.
pub fn camera_state(frame: &CameraFrame) -> CameraState {
    CameraState {
        position: frame.position,
        direction: frame.direction,
        up: frame.up,
        offset: frame.offset,
        fov_x: frame.fov_x,
        fov_y: frame.fov_y,
        aspect: frame.aspect,
        near: frame.near,
        far: frame.far,
        clip: Some(clip_matrix(frame)),
    }
}

/// A seed for what the server leaves to chance, like the places of stars.
fn seed() -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        (js_sys::Math::random() * (1u64 << 53) as f64) as u64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        0x5eed_cafe
    }
}

#[cfg_attr(feature = "app", derive(bevy::prelude::Resource))]
pub struct GameView {
    atmosphere: Atmosphere,
    /// Seconds since the view began; drives animated tiles and waving.
    time: f64,
    /// The sky, sun, moon, stars or clouds have new settings.
    sky_changed: bool,
    visuals: Option<Arc<NodeVisuals>>,
    images: Images,
    meshes: MeshIds,
    items: items::ItemModels,
    sky: sky::SkyView,
    objects: objects::ObjectView,
    wield: wield::WieldView,
    effects: effects::EffectsView,
    minimap: minimap::MinimapView,
    /// Names of the server's files that arrived since the last frame.
    files_arrived: Vec<String>,
    bones_given: bool,
    /// The player's own switch for what lies over the world: the hand, marks, name tags.
    /// The game's loop sets it.
    pub show_hud: bool,
    /// The renderer's start count that everything on the GPU belongs to.
    epoch: u32,
    /// Waiting to go to the renderer.
    cmds: Vec<GpuCmd>,
    fx: FxFrame,
    models: ModelFrame,
}

impl Default for GameView {
    fn default() -> Self {
        Self::new()
    }
}

impl GameView {
    pub fn new() -> Self {
        let mut rng = Rng::new(seed());
        GameView {
            atmosphere: Atmosphere::new(SkySettings::default(), CloudSettings::default(), &mut rng),
            time: 0.0,
            sky_changed: true,
            visuals: None,
            images: Images::default(),
            meshes: MeshIds::default(),
            items: items::ItemModels::default(),
            sky: sky::SkyView::default(),
            objects: objects::ObjectView::new(),
            wield: wield::WieldView::new(),
            effects: effects::EffectsView::new(),
            minimap: minimap::MinimapView::new(),
            files_arrived: Vec::new(),
            bones_given: false,
            show_hud: true,
            epoch: 0,
            cmds: Vec::new(),
            fx: FxFrame::default(),
            models: ModelFrame::default(),
        }
    }

    /// Gets ready for the world, a slice of work at a time so that the loading screen keeps
    /// moving. Call it once per frame after `GameEvent::ContentReceived` until it says true.
    pub fn prepare(
        &mut self,
        _game: &Game,
        visuals: &Arc<NodeVisuals>,
        _media: &mut Media,
        _gpu: &Gpu,
    ) -> bool {
        self.visuals = Some(visuals.clone());
        true
    }

    /// Call for every event of the game, in order.
    pub fn event(&mut self, event: &GameEvent, game: &Game) {
        match event {
            GameEvent::SkyChanged
            | GameEvent::SunChanged
            | GameEvent::MoonChanged
            | GameEvent::StarsChanged
            | GameEvent::CloudsChanged => self.sky_changed = true,
            GameEvent::Media(item) => {
                // The images of the sun, the moon and the sky's colours may have arrived,
                // and whatever was drawn with a stand-in for this file is out of date.
                self.sky_changed = true;
                self.images.invalidate(&item.name, &mut self.cmds);
                self.files_arrived.push(item.name.clone());
            }
            _ => {}
        }
        self.objects.event(event, game);
        self.effects.event(event, game);
        self.minimap.event(event);
    }

    /// Call once per frame after `Game::frame`: gives the map's view its camera, fog and
    /// range, and the renderer everything else there is to see.
    pub fn frame(
        &mut self,
        dtime: f32,
        game: &mut Game,
        media: &mut Media,
        view: &mut MapView,
        workers: Option<&mut dyn MeshWorkers>,
        gpu: &Gpu,
    ) {
        self.time += f64::from(dtime);
        let epoch = gpu.lock().epoch;
        if epoch != self.epoch {
            // A new graphics context has nothing of what was sent before.
            self.epoch = epoch;
            self.images.forget_gpu();
            self.meshes.forget_gpu();
            self.items.forget_gpu();
            self.sky.forget_gpu();
            self.objects.forget_gpu();
        }
        if !self.bones_given {
            self.bones_given = true;
            game.set_bones(self.objects.bones());
        }
        if std::mem::take(&mut self.sky_changed) {
            sky::apply_settings(&mut self.atmosphere, game, &mut media.source);
        }
        let camera = game.view;
        let air = self.atmosphere.update(&AtmosphereInput {
            map: &game.map,
            defs: &game.nodes,
            curve: &game.light_curve,
            dtime,
            time_of_day: game.clock.time_f(),
            daynight_ratio: game.clock.daynight_ratio(),
            camera_position: camera.position,
            camera_direction: camera.direction,
            yaw: game.player.yaw,
            pitch: game.player.pitch,
            front_view: game.camera_mode == CameraMode::ThirdFront,
            view_range: camera.view_range,
            unlimited_range: false,
            fog_enabled: true,
            may_disable_fog: game.privileges.contains("debug"),
            noclip_fly: game.is_noclip() && game.is_flying(),
        });

        let env = &mut view.environment;
        env.sky_color = air.clear_color;
        env.fog_color = air.fog.color;
        env.fog_limits = Some((air.fog.start, air.fog.end));
        env.day_light = ruanti_mesh::sunlight_color(game.clock.daynight_ratio());
        env.time = self.time;
        env.saturation = game.lighting.saturation;
        view.settings.wanted_range = air.range / BS;
        view.settings.range_all = false;
        view.set_crack(game.crack.shown.map(|(_, node)| node));

        // The 2D layer draws the items in slots from the same definitions and clock.
        media.time = (self.time % 86_400.0) as f32;
        if let Some(visuals) = &self.visuals {
            let world = ItemWorld {
                items: game.items.clone(),
                nodes: game.nodes.clone(),
                visuals: visuals.clone(),
            };
            if !media.items.as_ref().is_some_and(|known| known.same(&world)) {
                media.items = Some(world);
            }
        }

        // The models that forms show are made from these files as well.
        for file in self.files_arrived.drain(..) {
            media.pictures.media_changed(&file);
        }
        if let Some(visuals) = &self.visuals {
            let (source, loaded) = (&mut media.source, media.base_loaded);
            self.minimap.frame(dtime, game, visuals, source, loaded, &mut media.pictures);
        }

        self.fx.clear();
        self.models.clear();
        if let (Some(visuals), Some(node_textures)) = (&self.visuals, media.nodes.as_mut()) {
            let info = FrameInfo {
                dtime,
                time: self.time,
                camera,
                clip: clip_matrix(&camera),
                screen: game.display.size,
                fog: air.fog,
                daynight_ratio: game.clock.daynight_ratio(),
            };
            let mut assets = Assets {
                visuals,
                source: &mut media.source,
                node_textures,
                models: &media.models,
                images: &mut self.images,
                meshes: &mut self.meshes,
                cmds: &mut self.cmds,
            };
            self.sky.draw(&self.atmosphere, &air, &info, &mut assets, &mut self.fx);
            self.objects.frame(&info, game, &mut assets, &mut self.items, &mut self.models);
            let show_hud = self.show_hud;
            self.wield.frame(&info, game, show_hud, &mut assets, &mut self.items, &mut self.models);
            self.effects.show_hud = show_hud;
            self.effects.frame(&info, game, &mut assets, &mut self.fx);
            // The cracks on the node being dug: one of the frames that the image holds one
            // below the other.
            view.environment.crack = game.crack.shown.and_then(|(level, _)| {
                let image = assets.image(CRACK_IMAGE)?;
                let frames = image.size.y.checked_div(image.size.x)?.max(1);
                Some(Crack { level: u32::try_from(level).ok()?, frames, image: image.id })
            });
            self.images.end_frame(&mut self.cmds);
        } else {
            view.environment.crack = None;
        }
        {
            let mut inbox = gpu.lock();
            inbox.cmds.append(&mut self.cmds);
            // The renderer keeps what it got until the next arrives, so the buffers of the
            // frame before come back here to be filled again.
            let old = inbox.fx.replace(std::mem::take(&mut self.fx));
            self.fx = old.unwrap_or_default();
            let old = inbox.models.replace(std::mem::take(&mut self.models));
            self.models = old.unwrap_or_default();
        }

        view.frame_with(dtime, camera_state(&camera), &game.map, workers, gpu);
    }
}
