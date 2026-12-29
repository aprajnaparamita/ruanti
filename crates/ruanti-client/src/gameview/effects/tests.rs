//! The draw calls for a small made-up world, against numbers worked out by hand from the
//! reference.
//!
//! The camera stands 200 nodes out on the X axis at the height of a player's eyes and looks
//! along +Z. The camera offset is those 200 nodes, so it shows if one is forgotten.
use super::*;
use crate::gameview::assets::{Images, MeshIds};
use crate::gameview::clip_matrix;
use crate::gpu::{GpuCmd, WHITE_IMAGE};
use crate::texarray::TextureFilter;
use crate::textures::NodeTextures;
use glam::Vec2;
use ruanti_fx::Fog;
use ruanti_game::{Display, Login, Settings};
use ruanti_mesh::TextureSettings;
use ruanti_sim::animation::NoBones;
use ruanti_sim::objects::{Attachment, ObjectInit};
use ruanti_tex::TextureSource;
use ruanti_types::{
    AlphaMode, AttractorKind, BS, CONTENT_AIR, DrawType, Hit, MapBlock, NODES_PER_BLOCK, NodeDef,
    NodeDefs, ObjectProperties, ObjectVisual, ParamType, ParticleSpawner, PointabilityType,
    TileAnimation, TileDef, Tween,
};
use std::collections::HashMap;
use std::sync::Arc;

const STONE: u16 = 1;
const WATER: u16 = 2;
const MURK: u16 = 3;

/// Seconds per frame; a number without rounding in binary.
const DTIME: f32 = 0.25;
/// Of the camera, relative to its offset.
const EYE: Vec3 = Vec3::new(0.0, 16.25, 0.0);
/// The node the camera is in, and one straight ahead.
const HEAD: I16Vec3 = I16Vec3::new(200, 2, 0);
const AHEAD: I16Vec3 = I16Vec3::new(200, 2, 3);
/// The centre of [`AHEAD`] relative to the camera offset.
const AHEAD_AT: Vec3 = Vec3::new(0.0, 20.0, 30.0);

struct Rig {
    game: Game,
    view: EffectsView,
    visuals: NodeVisuals,
    source: TextureSource,
    node_textures: NodeTextures,
    images: Images,
    cmds: Vec<GpuCmd>,
    time: f64,
}

fn node_defs() -> NodeDefs {
    let see_through = NodeDef {
        param_type: ParamType::Light,
        light_propagates: true,
        sunlight_propagates: true,
        walkable: false,
        ..Default::default()
    };
    let tile = |name: &str| TileDef { name: name.into(), ..Default::default() };
    let water = NodeDef {
        drawtype: DrawType::Liquid,
        alpha: AlphaMode::Blend,
        post_effect_color: Color::argb(103, 30, 60, 90),
        ..see_through.clone()
    };
    let mut defs = NodeDefs::default();
    defs.insert(CONTENT_AIR, NodeDef { drawtype: DrawType::Airlike, ..see_through });
    let stone = std::array::from_fn(|_| tile("[fill:16x16:#808080"));
    defs.insert(STONE, NodeDef { tiles: stone, ..Default::default() });
    let murk = NodeDef {
        post_effect_color: Color::argb(200, 60, 60, 60),
        post_effect_color_shaded: true,
        ..water.clone()
    };
    defs.insert(WATER, water);
    defs.insert(MURK, murk);
    defs
}

/// Full daylight.
fn lit(content: u16) -> MapNode {
    MapNode { content, param1: 15, param2: 0 }
}

impl Rig {
    /// Air all around and one stone ahead.
    fn new() -> Self {
        let login = Login { protocol_version: 50, serialization_version: 29, send_interval: 0.09 };
        let mut game = Game::new("sam", login, Settings::default(), Display::default());
        game.nodes = Arc::new(node_defs());
        let air = vec![lit(CONTENT_AIR); NODES_PER_BLOCK].into_boxed_slice();
        let block = MapBlock {
            nodes: air.try_into().expect("a whole block"),
            is_underground: false,
            generated: true,
            lighting_complete: 0xFFFF,
            meta: HashMap::new(),
        };
        game.map.insert_block(I16Vec3::new(12, 0, 0), block);
        assert!(game.map.set_node_raw(AHEAD, MapNode { content: STONE, param1: 0, param2: 0 }));

        assert_eq!(game.view.position, EYE);
        assert_eq!(game.view.direction, Vec3::Z);
        let far_out = Vec3::X * 200.0 * BS;
        game.view.offset = I16Vec3::new(200, 0, 0);
        game.view.position += far_out;
        game.player.set_position(far_out);

        let mut source = TextureSource::default();
        let mut node_textures = NodeTextures::new(256, TextureFilter::default());
        let mut provider = node_textures.provider(&mut source);
        let settings = TextureSettings::default();
        let visuals = NodeVisuals::build(&game.nodes, &settings, &mut provider, &());
        Rig {
            game,
            view: EffectsView::new(),
            visuals,
            source,
            node_textures,
            images: Images::default(),
            cmds: Vec::new(),
            time: 1.25,
        }
    }

    fn event(&mut self, event: GameEvent) {
        self.view.event(&event, &self.game);
    }

    fn info(&self) -> FrameInfo {
        FrameInfo {
            dtime: DTIME,
            time: self.time,
            camera: self.game.view,
            clip: clip_matrix(&self.game.view),
            screen: UVec2::new(1280, 720),
            fog: Fog { color: Color::WHITE, start: 100.0, end: 500.0 },
            daynight_ratio: 1000,
        }
    }

    fn frame(&mut self) -> FxFrame {
        let mut out = FxFrame::default();
        // In the game the sky is there already.
        out.push(&[0; 4 * 24], QUAD);
        let info = self.info();
        let (models, mut meshes) = (HashMap::new(), MeshIds::default());
        let mut assets = Assets {
            visuals: &self.visuals,
            source: &mut self.source,
            node_textures: &mut self.node_textures,
            models: &models,
            images: &mut self.images,
            meshes: &mut meshes,
            cmds: &mut self.cmds,
        };
        self.view.frame(&info, &self.game, &mut assets, &mut out);
        out
    }

    /// The size of an image that was sent to the renderer.
    fn image_size(&self, image: u32) -> UVec2 {
        let sent = self.cmds.iter().find_map(|cmd| match cmd {
            GpuCmd::Image { id, size, .. } if *id == image => Some(*size),
            _ => None,
        });
        sent.expect("the image was sent")
    }

    fn point_at_node(&mut self) {
        let hit = Hit {
            point: Vec3::new(2000.0, 16.25, 25.0),
            normal: Vec3::NEG_Z,
            distance_sq: 625.0,
            pointability: PointabilityType::Pointable,
        };
        self.game.pointed = PointedThing::Node {
            under: AHEAD,
            above: AHEAD - I16Vec3::Z,
            real_under: AHEAD,
            box_id: 0,
            hit,
        };
    }

    fn add_object(&mut self, init: ObjectInit, properties: ObjectProperties) {
        let id = init.id;
        let object = self.game.objects.add(init).expect("a free number");
        object.set_properties(properties, true);
        self.attach(id, 0, Vec3::ZERO);
    }

    /// A server says this about every object, with a parent of zero for one that is free.
    fn attach(&mut self, id: u16, parent: u16, position: Vec3) {
        let rotation = Vec3::ZERO;
        let attachment = Attachment { parent, bone: String::new(), position, rotation };
        self.game.objects.attach(id, attachment, false);
        self.game.objects.update_poses(&NoBones);
    }
}

/// The quads of a draw call, found through its indices as the renderer does it.
fn quads(out: &FxFrame, draw: &FxDraw) -> Vec<[FxVertex; 4]> {
    assert_eq!(draw.mesh, None);
    let vertex = |index: u32| -> FxVertex {
        let start = index as usize * 24;
        bytemuck::pod_read_unaligned(&out.vertices[start..start + 24])
    };
    let indices = &out.indices[draw.indices.start as usize..draw.indices.end as usize];
    let (quads, rest) = indices.as_chunks::<6>();
    assert!(rest.is_empty());
    let corners = |&[a, b, c, c2, d, a2]: &[u32; 6]| {
        assert_eq!((c, a), (c2, a2));
        [a, b, c, d].map(vertex)
    };
    quads.iter().map(corners).collect()
}

fn positions(quad: &[FxVertex; 4]) -> [Vec3; 4] {
    quad.map(|vertex| vertex.position())
}

/// The smallest box around all vertices.
fn bounds(quads: &[[FxVertex; 4]]) -> Aabb {
    let all = quads.iter().flatten().map(FxVertex::position);
    let (min, max) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    all.fold(Aabb { min, max }, |b, p| Aabb { min: b.min.min(p), max: b.max.max(p) })
}

fn near(a: Vec3, b: Vec3) -> bool {
    a.abs_diff_eq(b, 1e-3)
}

fn assert_bounds(quads: &[[FxVertex; 4]], min: Vec3, max: Vec3) {
    let b = bounds(quads);
    assert!(near(b.min, min) && near(b.max, max), "{b:?} is not {min} to {max}");
}

fn only(out: &FxFrame) -> &FxDraw {
    assert_eq!(out.draws.len(), 1, "{:?}", out.draws);
    &out.draws[0]
}

fn particle(texture: &str) -> Particle {
    let mut particle = Particle {
        pos: Vec3::new(200.0, 2.0, 5.0),
        expiration_time: 1.0,
        size: 1.0,
        ..Default::default()
    };
    particle.common.texture.name = texture.into();
    particle
}

/// Makes `amount` still particles per second without an end.
fn spawner(id: u32, amount: u16) -> ParticleSpawner {
    let one = |v| ruanti_types::Range { min: v, max: v, bias: 0.0 };
    let point = |v: Vec3| Tween::constant(ruanti_types::Range { min: v, max: v, bias: 0.0 });
    let Particle { common, pos, .. } = particle("[fill:8x8:#ff0000");
    ParticleSpawner {
        common,
        id,
        amount,
        time: 0.0,
        attached_id: 0,
        pos: point(pos),
        vel: point(Vec3::ZERO),
        acc: point(Vec3::ZERO),
        drag: point(Vec3::ZERO),
        radius: point(Vec3::ZERO),
        jitter: point(Vec3::ZERO),
        exptime: Tween::constant(one(1.0)),
        size: Tween::constant(one(1.0)),
        bounce: Tween::constant(one(0.0)),
        attractor: AttractorKind::None,
        attract: Tween::constant(one(0.0)),
        attractor_origin: Tween::constant(Vec3::ZERO),
        attractor_origin_object: 0,
        attractor_kill: false,
        attractor_direction: Tween::constant(Vec3::ZERO),
        attractor_direction_object: 0,
        texpool: Vec::new(),
    }
}

#[test]
fn the_view_can_live_in_a_resource() {
    fn is_shared<T: Send + Sync + 'static>() {}
    is_shared::<EffectsView>();
}

#[test]
fn nothing_happens_nothing_is_drawn() {
    let mut rig = Rig::new();
    let out = rig.frame();
    assert!(out.draws.is_empty(), "{:?}", out.draws);
    assert_eq!((out.vertices.len(), out.indices.len()), (4 * 24, 6));
}

// -- particles --

#[test]
fn particles_are_drawn_by_their_blend() {
    let mut rig = Rig::new();
    use ParticleBlend::*;
    for (i, blend) in [Alpha, Add, Sub, Screen, Clip].into_iter().enumerate() {
        let mut particle = particle(&format!("[fill:{}x8:#ff0000", i + 1));
        particle.common.texture.blend = blend;
        rig.event(GameEvent::SpawnParticle(Box::new(particle)));
    }
    let out = rig.frame();
    let ways: Vec<_> = out.draws.iter().map(|d| (d.stage, d.blend, d.depth)).collect();
    assert_eq!(ways, [
        (Stage::Blended, Blend::Alpha, Depth::Test),
        (Stage::Blended, Blend::Add, Depth::Test),
        (Stage::Blended, Blend::Subtract, Depth::Test),
        (Stage::Blended, Blend::Screen, Depth::Test),
        (Stage::Solid, Blend::Clip, Depth::TestAndWrite),
    ]);
    for (i, draw) in (0..).zip(&out.draws) {
        assert_eq!(rig.image_size(draw.image), UVec2::new(i + 1, 8));
        // After the sky's one quad.
        assert_eq!(draw.indices, 6 + i * 6..12 + i * 6);
        assert_eq!(quads(&out, draw).len(), 1);
        assert!(draw.repeat && !draw.linear && !draw.cull_back);
        assert_eq!((draw.clip, draw.world), (rig.info().clip, Mat4::IDENTITY));
        assert_eq!(draw.color, [1.0; 4]);
        assert_eq!(draw.fog, FxFog::Linear { start: 100.0, end: 500.0 });
    }
}

#[test]
fn a_particle_flies_relative_to_the_camera_offset() {
    let mut rig = Rig::new();
    let pos = Vec3::new(201.0, 2.0, 5.0);
    let vel = Vec3::new(0.0, 0.0, 10.0);
    let size = 2.0;
    let flying = Particle { pos, vel, size, ..particle("[fill:8x8:#ff0000") };
    rig.event(GameEvent::SpawnParticle(Box::new(flying)));
    // A quarter of a second at 10 nodes per second: 7.5 nodes ahead, one to the right. The
    // size is in BS units.
    for z in [75.0, 100.0] {
        let out = rig.frame();
        let quad = quads(&out, only(&out))[0];
        let corners = [(9.0, 19.0), (11.0, 19.0), (11.0, 21.0), (9.0, 21.0)];
        assert_eq!(positions(&quad), corners.map(|(x, y)| Vec3::new(x, y, z)));
        assert_eq!(quad.map(|v| v.uv), [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]]);
        assert_eq!(quad[0].color, [255; 4]);
    }
}

#[test]
fn an_animated_particle_shows_one_frame() {
    let mut rig = Rig::new();
    // Two square frames, one below the other, half a second each.
    let mut moving = particle("[fill:16x32:#ff0000");
    moving.common.texture.animation =
        TileAnimation::VerticalFrames { aspect_w: 16, aspect_h: 16, length: 1.0 };
    rig.event(GameEvent::SpawnParticle(Box::new(moving)));
    let mut rows = || {
        let out = rig.frame();
        let quad = quads(&out, only(&out))[0];
        (quad[2].uv[1], quad[0].uv[1])
    };
    assert_eq!([rows(), rows(), rows()], [(0.0, 0.5), (0.0, 0.5), (0.5, 1.0)]);
}

#[test]
fn a_particle_without_an_image_is_left_out() {
    let mut rig = Rig::new();
    for texture in ["", "[noalpha", "[fill:8x8:#ff0000"] {
        rig.event(GameEvent::SpawnParticle(Box::new(particle(texture))));
    }
    let out = rig.frame();
    assert_eq!(rig.view.particles.len(), 3);
    assert_eq!(rig.image_size(only(&out).image), UVec2::new(8, 8));
}

#[test]
fn crumbs_look_like_their_node() {
    let mut rig = Rig::new();
    let stone = MapNode { content: STONE, param1: 0, param2: 0 };
    rig.event(GameEvent::NodeCrumb(AHEAD, stone));
    rig.event(GameEvent::NodeDug(AHEAD, stone));
    let out = rig.frame();
    let draw = only(&out);
    assert_eq!((draw.stage, draw.blend), (Stage::Solid, Blend::Clip));
    assert_eq!(rig.image_size(draw.image), UVec2::new(16, 16));
    let quads = quads(&out, draw);
    // One, and the sixteen of a node that is gone.
    assert_eq!(quads.len(), 17);
    // They begin within a quarter of a node of the centre and have at most a quarter of a
    // second at 3 nodes per second behind them.
    let b = bounds(&quads);
    assert!((b.min - AHEAD_AT).abs().max_element() < 11.0, "{b:?}");
    assert!((b.max - AHEAD_AT).abs().max_element() < 11.0, "{b:?}");
}

#[test]
fn crumbs_fall_as_fast_as_the_player() {
    let crumb = |gravity: f32| {
        let mut rig = Rig::new();
        rig.game.player.physics.gravity = gravity;
        rig.event(GameEvent::NodeCrumb(AHEAD, MapNode { content: STONE, param1: 0, param2: 0 }));
        let out = rig.frame();
        quads(&out, only(&out))[0][0].position()
    };
    // Half of 9.81 nodes per second squared for a quarter of a second, squared, in BS units.
    let fall = crumb(1.0) - crumb(0.0);
    assert!(near(fall, Vec3::NEG_Y * 3.065625), "{fall}");
    let fall = crumb(2.0) - crumb(0.0);
    assert!(near(fall, Vec3::NEG_Y * 6.13125), "{fall}");
}

#[test]
fn smoke_rises_where_an_object_died() {
    let mut rig = Rig::new();
    let puff = SmokePuff { position: Vec3::new(2000.0, 20.0, 30.0), size: Vec2::new(8.0, 6.0) };
    rig.event(GameEvent::Smoke(puff));
    let out = rig.frame();
    let draw = only(&out);
    assert_eq!((draw.stage, draw.blend), (Stage::Blended, Blend::Alpha));
    assert_bounds(
        &quads(&out, draw),
        Vec3::new(-4.0, 17.0, 30.0),
        Vec3::new(4.0, 23.0, 30.0),
    );
}

#[test]
fn a_spawner_runs_until_it_is_stopped() {
    let mut rig = Rig::new();
    rig.event(GameEvent::AddParticleSpawner(Box::new(spawner(7, 1000))));
    // What a spawner makes is first seen in the frame after.
    assert!(rig.frame().draws.is_empty());
    let counts: Vec<_> = (0..3)
        .map(|_| {
            let out = rig.frame();
            quads(&out, only(&out)).len()
        })
        .collect();
    // About 250 more each time.
    assert!(counts[0] > 150 && counts[1] > counts[0] + 150, "{counts:?}");
    assert!(counts[2] > counts[1] + 150, "{counts:?}");

    rig.event(GameEvent::RemoveParticleSpawner(8));
    assert_eq!(rig.view.particles.spawner_count(), 1);
    rig.event(GameEvent::RemoveParticleSpawner(7));
    assert_eq!(rig.view.particles.spawner_count(), 0);
    // Those in the air live out their second.
    assert_eq!(rig.frame().draws.len(), 1);
    for _ in 0..5 {
        rig.frame();
    }
    assert!(rig.frame().draws.is_empty());
}

#[test]
fn what_waits_for_a_frame_has_a_limit() {
    let mut rig = Rig::new();
    rig.event(GameEvent::AddParticleSpawner(Box::new(spawner(1, 10))));
    for _ in 0..WAITING_LIMIT + 5 {
        rig.event(GameEvent::SpawnParticle(Box::new(particle("[fill:8x8:#ff0000"))));
    }
    assert_eq!(rig.view.waiting.len(), WAITING_LIMIT);
    // There is always room for a stop.
    rig.event(GameEvent::RemoveParticleSpawner(1));
    let out = rig.frame();
    assert_eq!(quads(&out, only(&out)).len(), WAITING_LIMIT);
    assert!(rig.view.waiting.is_empty());
    assert_eq!(rig.view.particles.spawner_count(), 0);
}

// -- the pointed thing --

/// Lines are bands across the line of sight, so the picture stretches them towards its edges.
/// The farthest corner of the node ahead is 5.02 to the side and 8.77 up at a distance of
/// 24.98, where that makes sqrt(1 + (5.02^2 + 8.77^2) / 24.98^2).
const STRETCH: f32 = 1.079;

/// How wide each line is on the screen, in pixels, at its beginning.
fn line_widths(out: &FxFrame, draw: &FxDraw) -> Vec<f32> {
    let pixel = |p: Vec3| {
        let clip = draw.clip * p.extend(1.0);
        Vec2::new(clip.x, clip.y) / clip.w * Vec2::new(640.0, 360.0)
    };
    let width = |quad: &[FxVertex; 4]| {
        pixel(quad[0].position()).distance(pixel(quad[1].position()))
    };
    quads(out, draw).iter().map(width).collect()
}

#[test]
fn the_pointed_node_gets_lines_around_it() {
    let mut rig = Rig::new();
    rig.point_at_node();
    let out = rig.frame();
    let draw = only(&out);
    // `EMT_SOLID`: no blending, tests and writes depth, no fog.
    assert_eq!(draw.stage, Stage::Overlay);
    assert_eq!((draw.blend, draw.depth), (Blend::Opaque, Depth::TestAndWrite));
    assert_eq!((draw.image, draw.fog), (WHITE_IMAGE, FxFog::None));
    assert_eq!((draw.clip, draw.world), (rig.info().clip, Mat4::IDENTITY));
    assert_eq!(draw.color, [1.0; 4]);
    assert_eq!(draw.indices, 6..6 + 12 * 6);

    let lines = quads(&out, draw);
    assert!(lines.iter().flatten().all(|v| v.color == [0, 0, 0, 255]), "black by default");
    // The box is 0.002 nodes larger than the node on every side, and each of its corners is
    // the end of three lines.
    let ends: Vec<Vec3> = lines
        .iter()
        .map(positions)
        .flat_map(|[a, b, c, d]| [(a + b) * 0.5, (c + d) * 0.5])
        .collect();
    for i in 0..8 {
        let side = |bit: i32| if i & bit == 0 { -5.02 } else { 5.02 };
        let corner = AHEAD_AT + Vec3::new(side(1), side(2), side(4));
        assert_eq!(ends.iter().filter(|p| near(**p, corner)).count(), 3, "{corner}");
    }
    let widths = line_widths(&out, draw);
    assert!(widths.iter().all(|w| (2.0 - 1e-3..2.0 * STRETCH).contains(w)), "{widths:?}");
}

#[test]
fn lines_follow_the_settings_and_the_light() {
    let mut rig = Rig::new();
    rig.point_at_node();
    rig.view.settings.line_color = Color::argb(255, 255, 128, 0);
    rig.view.settings.line_width = 40.0;
    let out = rig.frame();
    let draw = only(&out);
    let widths = line_widths(&out, draw);
    assert!(widths.iter().all(|w| (5.0 - 1e-3..5.0 * STRETCH).contains(w)), "{widths:?}");

    let game = &rig.game;
    let light = highlight_color(&game.map, &game.nodes, &game.light_curve, AHEAD, 1000, 1250);
    assert!(light.r() > 100, "{light:?}");
    let part = |setting: u32, light: u8| (setting * u32::from(light) / 255) as u8;
    let color = [part(255, light.r()), part(128, light.g()), 0, 255];
    assert!(quads(&out, draw).iter().flatten().all(|v| v.color == color));
}

#[test]
fn the_pointed_node_can_glow_instead() {
    let mut rig = Rig::new();
    rig.point_at_node();
    rig.view.settings.highlighting = Highlighting::Halo;
    let out = rig.frame();
    let draw = only(&out);
    assert_eq!(draw.stage, Stage::Overlay);
    assert_eq!((draw.blend, draw.depth), (Blend::Alpha, Depth::Test));
    assert!(draw.cull_back && draw.linear && draw.repeat);
    assert_eq!((draw.fog, draw.color), (FxFog::None, [1.0; 4]));
    // No base images here, so `halo.png` is the dummy for missing files.
    assert_eq!(rig.image_size(draw.image), UVec2::ONE);
    assert_eq!(draw.world, Mat4::from_translation(AHEAD_AT));
    assert_eq!(draw.clip, rig.info().clip * draw.world);

    let faces = quads(&out, draw);
    assert_eq!(faces.len(), 6);
    assert_bounds(&faces, Vec3::splat(-5.52), Vec3::splat(5.52));
    // The alpha of the texture alone counts.
    assert!(faces.iter().flatten().all(|v| v.color[3] == 255));

    // The hovered side is half as bright again.
    let game = &rig.game;
    let light = highlight_color(&game.map, &game.nodes, &game.light_curve, AHEAD, 1000, 1250);
    let bright = |c: u8| (f64::from(c) * 1.5).min(255.0) as u8;
    for face in &faces {
        let hovered = positions(face).iter().all(|p| p.z < 0.0);
        let [r, g, b, _] = face[0].color;
        if hovered {
            assert_eq!([r, g, b], [bright(light.r()), bright(light.g()), bright(light.b())]);
        } else {
            assert_eq!([r, g, b], [light.r(), light.g(), light.b()]);
        }
        // Clockwise on the screen is the front, so of the two sides across the view only the
        // near one is seen.
        let [a, b, c, _] = positions(face).map(|p| draw.clip.project_point3(p).truncate());
        let turn = (b - a).perp_dot(c - a);
        if hovered {
            assert!(turn < 0.0);
        } else if positions(face).iter().all(|p| p.z > 0.0) {
            assert!(turn > 0.0);
        }
    }
}

#[test]
fn objects_are_marked_only_if_wanted() {
    let mut rig = Rig::new();
    let position = Vec3::new(2000.0, 10.0, 40.0);
    // Sprites, the usual visual, never turn.
    let properties = ObjectProperties {
        visual: ObjectVisual::Cube,
        selectionbox: Aabb::new(Vec3::new(-0.5, 0.0, -0.1), Vec3::new(0.5, 1.0, 0.1)),
        ..Default::default()
    };
    let rotation = Vec3::new(0.0, 90.0, 0.0);
    let init = ObjectInit { id: 5, position, rotation, ..Default::default() };
    rig.add_object(init, properties.clone());
    let hit = Hit {
        point: Vec3::new(2000.0, 16.25, 39.0),
        normal: Vec3::NEG_Z,
        distance_sq: 1521.0,
        pointability: PointabilityType::Pointable,
    };
    rig.game.pointed = PointedThing::Object { id: 5, box_id: 0, raw_normal: Vec3::NEG_X, hit };
    assert!(rig.frame().draws.is_empty(), "off by default");

    rig.view.settings.mark_objects = true;
    rig.view.settings.highlighting = Highlighting::Halo;
    let placed = |rig: &mut Rig| {
        let out = rig.frame();
        let draw = only(&out);
        assert_eq!(draw.clip, rig.info().clip * draw.world);
        let world = draw.world;
        let place = |v: FxVertex| {
            let pos = world.transform_point3(v.position()).into();
            FxVertex { pos, ..v }
        };
        quads(&out, draw).into_iter().map(|quad| quad.map(place)).collect::<Vec<_>>()
    };
    // The glow reaches half a unit further than the box. The box does not turn with the
    // object unless it says so.
    let faces = placed(&mut rig);
    assert_bounds(&faces, Vec3::new(-5.5, 9.5, 38.5), Vec3::new(5.5, 20.5, 41.5));
    // The brightest side is the one of the raw normal, -X.
    let brightest = faces.iter().max_by_key(|face| face[0].color[0]).expect("six faces");
    assert!(positions(brightest).iter().all(|p| (p.x + 5.5).abs() < 1e-3));

    let turning = ObjectProperties { rotate_selectionbox: true, ..properties };
    let object = rig.game.objects.get_mut(5).expect("it was added");
    object.set_properties(turning, true);
    rig.game.objects.update_poses(&NoBones);
    assert_bounds(&placed(&mut rig), Vec3::new(-1.5, 9.5, 34.5), Vec3::new(1.5, 20.5, 45.5));

    rig.view.settings.highlighting = Highlighting::Box;
    let out = rig.frame();
    // Lines are placed by their vertices; they are up to a pixel thick on both sides.
    let b = bounds(&quads(&out, only(&out)));
    assert!((b.min - Vec3::new(-1.0, 10.0, 35.0)).abs().max_element() < 0.2, "{b:?}");
    assert!((b.max - Vec3::new(1.0, 20.0, 45.0)).abs().max_element() < 0.2, "{b:?}");

    // It is gone, but the crosshair has not moved yet.
    rig.game.objects.remove(5);
    assert!(rig.frame().draws.is_empty());
}

#[test]
fn a_hidden_hud_hides_marks_only() {
    let mut rig = Rig::new();
    rig.point_at_node();
    assert!(rig.game.map.set_node_raw(HEAD, lit(WATER)));
    rig.game.hurt.hurt(5, 15, 20);
    let long = Particle { expiration_time: 9.0, ..particle("[fill:8x8:#ff0000") };
    rig.event(GameEvent::SpawnParticle(Box::new(long)));
    let stages = |out: &FxFrame| out.draws.iter().map(|d| d.stage).collect::<Vec<_>>();
    let all = [Stage::Blended, Stage::Overlay, Stage::Screen, Stage::Top];
    assert_eq!(stages(&rig.frame()), all);

    rig.view.show_hud = false;
    assert_eq!(stages(&rig.frame()), [Stage::Blended, Stage::Screen, Stage::Top]);

    rig.view.show_hud = true;
    rig.view.settings.highlighting = Highlighting::None;
    assert_eq!(stages(&rig.frame()), [Stage::Blended, Stage::Screen, Stage::Top]);
}

// -- colours over the picture --

/// Checks that a draw call covers the picture, and gives its colour.
fn cover(out: &FxFrame, stage: Stage) -> Option<[u8; 4]> {
    let draw = out.draws.iter().find(|draw| draw.stage == stage)?;
    assert_eq!((draw.blend, draw.depth), (Blend::Alpha, Depth::None));
    assert_eq!((draw.clip, draw.image), (Mat4::IDENTITY, WHITE_IMAGE));
    assert_eq!((draw.color, draw.fog), ([1.0; 4], FxFog::None));
    assert!(!draw.cull_back);
    let quads = quads(out, draw);
    assert_eq!(quads.len(), 1);
    let corners = [(-1.0, 1.0), (1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)];
    assert_eq!(positions(&quads[0]), corners.map(|(x, y)| Vec3::new(x, y, 0.0)));
    assert!(quads[0].iter().all(|v| v.color == quads[0][0].color));
    Some(quads[0][0].color)
}

#[test]
fn water_colours_the_picture() {
    let mut rig = Rig::new();
    assert_eq!(cover(&rig.frame(), Stage::Screen), None);
    assert!(rig.game.map.set_node_raw(HEAD, lit(WATER)));
    assert_eq!(cover(&rig.frame(), Stage::Screen), Some([30, 60, 90, 103]));
    rig.game.camera_mode = CameraMode::Third;
    assert_eq!(cover(&rig.frame(), Stage::Screen), Some([30, 60, 90, 103]));
}

#[test]
fn a_shaded_colour_is_as_bright_as_the_place() {
    let mut rig = Rig::new();
    assert!(rig.game.map.set_node_raw(HEAD, lit(MURK)));
    // Daylight of 255 is packed as 127, and mixed to 127 * 2 * 0.96 = 243 for red and green
    // and to more than 255 for blue. Then 60 * 243 / 255 = 57.2.
    assert_eq!(cover(&rig.frame(), Stage::Screen), Some([57, 57, 60, 200]));
}

#[test]
fn nobody_looks_out_of_a_wall() {
    let mut rig = Rig::new();
    let stone = MapNode { content: STONE, param1: 0, param2: 0 };
    assert!(rig.game.map.set_node_raw(HEAD, stone));
    let black = Some([0, 0, 0, 255]);
    assert_eq!(cover(&rig.frame(), Stage::Screen), black);
    rig.game.camera_mode = CameraMode::ThirdFront;
    assert_eq!(cover(&rig.frame(), Stage::Screen), None);

    // Noclip counts if it is both wanted and allowed.
    rig.game.camera_mode = CameraMode::First;
    rig.game.settings.movement.noclip = true;
    assert_eq!(cover(&rig.frame(), Stage::Screen), black);
    rig.game.privileges.insert("noclip".into());
    assert_eq!(cover(&rig.frame(), Stage::Screen), None);
}

#[test]
fn damage_flashes_red() {
    let mut rig = Rig::new();
    assert_eq!(cover(&rig.frame(), Stage::Top), None);
    rig.game.hurt.hurt(5, 15, 20);
    // 95 + 64 * 5 / 20
    let out = rig.frame();
    assert_eq!(cover(&out, Stage::Top), Some([180, 0, 0, 111]));
    assert_eq!(cover(&out, Stage::Screen), None);
    // It loses 384 per second.
    rig.game.hurt.step(0.25);
    assert_eq!(cover(&rig.frame(), Stage::Top), Some([180, 0, 0, 15]));
    rig.game.hurt.step(0.25);
    assert_eq!(cover(&rig.frame(), Stage::Top), None);
}

/// How long a frame full of particles takes: `cargo test --release -- --ignored --nocapture`.
#[test]
#[ignore = "measures time"]
fn speed() {
    for count in [1000, 5000, 10_000] {
        let mut rig = Rig::new();
        for i in 0..count {
            let kind = particle(["[fill:8x8:#ff0000", "[fill:8x8:#00ff00"][i % 2]);
            let acc = Vec3::NEG_Y;
            let still = Particle { acc, expiration_time: 1e9, ..kind };
            rig.event(GameEvent::SpawnParticle(Box::new(still)));
        }
        rig.frame();
        let info = rig.info();
        let (models, mut meshes) = (HashMap::new(), MeshIds::default());
        let mut assets = Assets {
            visuals: &rig.visuals,
            source: &mut rig.source,
            node_textures: &mut rig.node_textures,
            models: &models,
            images: &mut rig.images,
            meshes: &mut meshes,
            cmds: &mut rig.cmds,
        };
        let mut out = FxFrame::default();
        let rounds = 500;
        let start = std::time::Instant::now();
        for _ in 0..rounds {
            out.clear();
            rig.view.frame(&info, &rig.game, &mut assets, &mut out);
        }
        println!("{count} particles: {:?} per frame", start.elapsed() / rounds);
        assert_eq!(out.indices.len(), count * 6);
    }
}
