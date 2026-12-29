//! Marks and colours over the world: particles, the outline of the pointed thing, the colour
//! of what the camera is in, and the flash of damage. Name tags are the HUD's.
//!
//! `ruanti_fx` works out how all of this looks. Here it is fed from the game, and what it
//! gives becomes draw calls. Everything but the images is new in every frame, so no meshes
//! stay on the GPU.
use super::FrameInfo;
use super::assets::Assets;
use crate::gpu::{Blend, Depth, FxDraw, FxFog, FxFrame, Stage};
use glam::{I16Vec3, Mat4, UVec2, Vec3};
use ruanti_fx::{
    CameraMode, FxVertex, Lines, ParticleContext, Particles, PostEffectInput, QUAD, Rng,
    damage_flash_color, halo_mesh, post_effect_color,
};
use ruanti_game::{Game, GameEvent};
use ruanti_mesh::NodeVisuals;
use ruanti_sim::light::{final_color_blend, sunlight_color};
use ruanti_sim::math::{Rotation, node_at, node_center};
use ruanti_sim::objects::SmokePuff;
use ruanti_sim::raycast::{highlight_color, outline_boxes};
use ruanti_types::{
    Aabb, Color, MapNode, Particle, ParticleBlend, PointedThing,
};
use std::cell::RefCell;
use std::ops::Range;

#[cfg(test)]
mod tests;

/// Particles that may wait for the next frame. While the world is loading there are no
/// frames, and a server could send particles all that time.
const WAITING_LIMIT: usize = 10_000;

/// How the thing under the crosshair is marked: the reference's `node_highlighting`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Highlighting {
    /// The edges of its selection boxes.
    #[default]
    Box,
    /// A glow around it.
    Halo,
    None,
}

/// What the player can choose here, with the reference's defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EffectSettings {
    pub highlighting: Highlighting,
    /// `selectionbox_color`: the edges in full light.
    pub line_color: Color,
    /// `selectionbox_width`: 1 to 5 pixels.
    pub line_width: f32,
    /// `show_entity_selectionbox`: mark objects too, not only nodes.
    pub mark_objects: bool,
}

impl Default for EffectSettings {
    fn default() -> Self {
        EffectSettings {
            highlighting: Highlighting::default(),
            line_color: Color::BLACK,
            line_width: 2.0,
            mark_objects: false,
        }
    }
}

/// Particles that begin with the next frame. Only a frame knows the textures and the light
/// that they are made with.
enum Start {
    Particle(Box<Particle>),
    Smoke(SmokePuff),
    Crumb(I16Vec3, MapNode),
    Dug(I16Vec3, MapNode),
}

/// The thing under the crosshair, as far as its mark goes.
struct Pointed {
    /// Relative to `position`, before `rotation`.
    boxes: Vec<Aabb>,
    /// World position in BS units.
    position: Vec3,
    rotation: Rotation,
    /// Of the side that the crosshair is on, before `rotation`.
    normal: Vec3,
}

pub struct EffectsView {
    pub settings: EffectSettings,
    /// The player's own switch for what lies over the world. Here it hides the mark on the
    /// pointed thing; the rest belongs to the world and stays.
    pub show_hud: bool,
    particles: Particles,
    /// In the order of their events.
    waiting: Vec<Start>,
    // Only used inside `frame`; kept for their memory.
    lines: Lines,
    vertices: Vec<FxVertex>,
}

impl Default for EffectsView {
    fn default() -> Self {
        Self::new()
    }
}

impl EffectsView {
    pub fn new() -> Self {
        EffectsView {
            settings: EffectSettings::default(),
            show_hud: true,
            particles: Particles::new(Rng::new(super::seed())),
            waiting: Vec::new(),
            lines: Lines::default(),
            vertices: Vec::new(),
        }
    }

    /// Call for every event of the game, in order.
    pub fn event(&mut self, event: &GameEvent, _game: &Game) {
        let start = match event {
            // Spawners need nothing from the frame, so they never wait. A stop that was
            // dropped for lack of room would leave one running for ever.
            GameEvent::AddParticleSpawner(spawner) => {
                self.particles.add_spawner(spawner);
                return;
            }
            GameEvent::RemoveParticleSpawner(id) => {
                self.particles.delete_spawner(*id);
                return;
            }
            GameEvent::SpawnParticle(particle) => Start::Particle(particle.clone()),
            GameEvent::Smoke(puff) => Start::Smoke(*puff),
            GameEvent::NodeCrumb(at, node) => Start::Crumb(*at, *node),
            GameEvent::NodeDug(at, node) => Start::Dug(*at, *node),
            _ => return,
        };
        if self.waiting.len() < WAITING_LIMIT {
            self.waiting.push(start);
        }
    }

    /// Adds this frame's draw calls. Call it once per frame after `Game::frame`.
    pub fn frame(&mut self, info: &FrameInfo, game: &Game, assets: &mut Assets, out: &mut FxFrame) {
        self.step_particles(info, game, assets);
        self.draw_particles(info, assets, out);
        if self.show_hud {
            self.draw_mark(info, game, assets, out);
        }
        if let Some(color) = tint(info, game, assets.visuals) {
            cover_screen(Stage::Screen, color, out);
        }
        if let Some(color) = damage_flash_color(&game.hurt) {
            cover_screen(Stage::Top, color, out);
        }
    }

    fn step_particles(&mut self, info: &FrameInfo, game: &Game, assets: &mut Assets) {
        // Asking for the size of a texture may make it, but particles ask through a shared
        // reference.
        let source = RefCell::new(&mut *assets.source);
        let texture_size = |name: &str| source.borrow_mut().dimensions(name).map(UVec2::from);
        let ctx = ParticleContext {
            map: &game.map,
            defs: &game.nodes,
            visuals: assets.visuals,
            objects: &game.objects,
            curve: &game.light_curve,
            daynight_ratio: info.daynight_ratio,
            player_position: game.player.position(),
            yaw: game.player.yaw,
            pitch: game.player.pitch,
            camera_offset: info.camera.offset,
            gravity: game.player.fall_acceleration(),
            texture_size: &texture_size,
        };
        for start in self.waiting.drain(..) {
            match start {
                Start::Particle(particle) => self.particles.add(&particle, &ctx),
                Start::Smoke(puff) => self.particles.add_smoke(&puff, &ctx),
                Start::Crumb(at, node) => self.particles.add_crumb(at, node, &ctx),
                Start::Dug(at, node) => self.particles.add_dug(at, node, &ctx),
            }
        }
        self.particles.step(info.dtime, &ctx);
    }

    fn draw_particles(&self, info: &FrameInfo, assets: &mut Assets, out: &mut FxFrame) {
        let fog = FxFog::Linear { start: info.fog.start, end: info.fog.end };
        for batch in self.particles.batches() {
            let Some(image) = assets.image(batch.texture) else { continue };
            let blend = match batch.blend {
                ParticleBlend::Alpha => Blend::Alpha,
                ParticleBlend::Add => Blend::Add,
                ParticleBlend::Sub => Blend::Subtract,
                ParticleBlend::Screen => Blend::Screen,
                ParticleBlend::Clip => Blend::Clip,
            };
            let (stage, depth) = match blend {
                Blend::Clip => (Stage::Solid, Depth::TestAndWrite),
                _ => (Stage::Blended, Depth::Test),
            };
            let mut draw = FxDraw::new(stage, push_quads(out, batch.vertices));
            draw.image = image.id;
            draw.repeat = true;
            draw.blend = blend;
            draw.depth = depth;
            draw.clip = info.clip;
            draw.fog = fog;
            out.draws.push(draw);
        }
    }

    /// Marks the thing under the crosshair.
    fn draw_mark(
        &mut self,
        info: &FrameInfo,
        game: &Game,
        assets: &mut Assets,
        out: &mut FxFrame,
    ) {
        let Some(pointed) = pointed(game, self.settings.mark_objects) else { return };
        let light = highlight_color(
            &game.map,
            &game.nodes,
            &game.light_curve,
            node_at(pointed.position),
            info.daynight_ratio,
            (info.time * 1000.0) as u64,
        );
        let position = pointed.position - camera_offset(info);
        let draw = match self.settings.highlighting {
            Highlighting::None => return,
            Highlighting::Box => {
                let (boxes, rotation) = (&pointed.boxes, &pointed.rotation);
                let color = self.settings.line_color;
                self.lines.clear();
                self.lines.push_selection(boxes, position, rotation, color, light);
                let width = self.settings.line_width.clamp(1.0, 5.0);
                let height = info.screen.y as f32;
                self.vertices.clear();
                info.camera.widen_lines(&self.lines, width, height, &mut self.vertices);
                let mut draw = FxDraw::new(Stage::Overlay, push_quads(out, &self.vertices));
                draw.blend = Blend::Opaque;
                draw.depth = Depth::TestAndWrite;
                draw.clip = info.clip;
                draw
            }
            Highlighting::Halo => {
                let Some(image) = assets.image("halo.png") else { return };
                let Some(mut mesh) = halo_mesh(&pointed.boxes, pointed.normal, light) else {
                    return;
                };
                // The reference's shader takes alpha from the texture alone, ours multiplies.
                for vertex in &mut mesh {
                    vertex.color[3] = 255;
                }
                let mut draw = FxDraw::new(Stage::Overlay, push_quads(out, &mesh));
                draw.image = image.id;
                // The reference chooses no filter here, and its engine's own is linear.
                draw.linear = true;
                draw.repeat = true;
                draw.depth = Depth::Test;
                draw.cull_back = true;
                let turn = Mat4::from_mat3(pointed.rotation.matrix());
                draw.world = Mat4::from_translation(position) * turn;
                draw.clip = info.clip * draw.world;
                draw
            }
        };
        if !draw.indices.is_empty() {
            out.draws.push(draw);
        }
    }
}

/// What everything drawn is relative to, in BS units.
fn camera_offset(info: &FrameInfo) -> Vec3 {
    node_center(info.camera.offset)
}

fn pointed(game: &Game, objects_too: bool) -> Option<Pointed> {
    match &game.pointed {
        PointedThing::Nothing => None,
        PointedThing::Node { under, hit, .. } => Some(Pointed {
            boxes: outline_boxes(&game.map, &game.nodes, *under),
            position: node_center(*under),
            rotation: Rotation::IDENTITY,
            normal: hit.normal,
        }),
        PointedThing::Object { id, raw_normal, .. } => {
            let object = game.objects.get(*id).filter(|_| objects_too)?;
            Some(Pointed {
                boxes: vec![object.selection_box()?],
                position: object.position(),
                rotation: object.selection_rotation(),
                normal: *raw_normal,
            })
        }
    }
}

/// What the node around the camera does to the picture, like the blue of water.
fn tint(info: &FrameInfo, game: &Game, visuals: &NodeVisuals) -> Option<Color> {
    post_effect_color(&PostEffectInput {
        map: &game.map,
        defs: &game.nodes,
        visuals,
        camera_position: info.camera.position,
        // Unlike objects and the hand, which leave that to the shader, this has to have day
        // and night mixed already.
        light: final_color_blend(game.hand_light(), sunlight_color(info.daynight_ratio)),
        first_person: game.camera_mode == CameraMode::First,
        noclip: game.is_noclip(),
    })
}

/// Lays one colour over the whole picture.
fn cover_screen(stage: Stage, color: Color, out: &mut FxFrame) {
    let corners = [(-1.0, 1.0), (1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)];
    let vertices = corners.map(|(x, y)| FxVertex::new(Vec3::new(x, y, 0.0), [0.0; 2], color));
    let indices = push_quads(out, &vertices);
    out.draws.push(FxDraw::new(stage, indices));
}

/// Adds quads of four vertices each and gives the range of their indices.
///
/// The indices count from the first vertex of the frame, not of the quads: WebGL2 has no base
/// vertex that a draw call could add to them.
fn push_quads(out: &mut FxFrame, vertices: &[FxVertex]) -> Range<u32> {
    let first = (out.vertices.len() / size_of::<FxVertex>()) as u32;
    let start = out.indices.len() as u32;
    let quads = (vertices.len() / 4) as u32;
    out.vertices.extend_from_slice(bytemuck::cast_slice(vertices));
    let corners = (0..quads).flat_map(|quad| QUAD.map(|corner| first + quad * 4 + corner));
    out.indices.extend(corners);
    start..out.indices.len() as u32
}
