//! What tests/reference does not record: values worked out by hand from Luanti's source, and
//! behaviour with numbers no sane server sends.

mod common;

use common::near3;
use common::world::{Textures, World, image, texture_size, world};
use glam::{Affine3A, I16Vec3, Vec2, Vec3};
use ruanti_fx::*;
use ruanti_mesh::{NodeVisuals, TextureSettings};
use ruanti_sim::collision::ObjectColliders;
use ruanti_sim::dig::DigEvent;
use ruanti_sim::light::LightCurve;
use ruanti_sim::map::Map;
use ruanti_sim::math::Rotation;
use ruanti_sim::objects::SmokePuff;
use ruanti_sim::player::{HurtEffect, Player};
use ruanti_types::*;
use std::collections::HashSet;

struct NoObjects;

impl ObjectColliders for NoObjects {
    fn collect(&self, _: Vec3, _: f32, _: Option<u16>, _: &mut Vec<(u16, Aabb)>) {}
}
impl ParticleObjects for NoObjects {
    fn pose(&self, _: u16) -> Option<Affine3A> {
        None
    }
    fn position(&self, _: u16) -> Option<Vec3> {
        None
    }
}

fn context<'a>(world: &'a World, curve: &'a LightCurve) -> ParticleContext<'a> {
    ParticleContext {
        map: &world.map,
        defs: &world.defs,
        visuals: &world.visuals,
        objects: &NoObjects,
        curve,
        daynight_ratio: 1000,
        player_position: Vec3::ZERO,
        yaw: 0.0,
        pitch: 0.0,
        camera_offset: I16Vec3::ZERO,
        gravity: 9.81,
        texture_size: &texture_size,
    }
}

fn particle(texture: &str) -> Particle {
    let mut p = Particle { expiration_time: 1.0, size: 1.0, ..Default::default() };
    p.common.texture.name = texture.into();
    p
}

#[test]
fn a_batch_and_the_whole_have_limits() {
    let (world, curve) = (world(), LightCurve::default());
    let ctx = context(&world, &curve);
    let mut particles = Particles::new(Rng::new(1));
    for texture in ["a.png", "b.png", "c.png", "d.png"] {
        for _ in 0..17_000 {
            particles.add(&particle(texture), &ctx);
        }
    }
    assert_eq!(particles.len(), 50_000);
    particles.step(0.01, &ctx);
    let sizes: Vec<_> = particles.batches().map(|b| (b.texture, b.vertices.len() / 4)).collect();
    assert_eq!(sizes, [("a.png", 16_000), ("b.png", 16_000), ("c.png", 16_000), ("d.png", 2_000)]);

    // All die, then their batches are forgotten.
    for _ in 0..80 {
        particles.step(0.1, &ctx);
    }
    assert!(particles.is_empty());
    assert_eq!(particles.batches().count(), 0);
}

#[test]
fn many_spawners_cannot_fill_the_memory() {
    let mut particles = Particles::new(Rng::new(1));
    let mut spawner = endless_spawner();
    (spawner.amount, spawner.time) = (u16::MAX, 1e9);
    for id in 0..100 {
        spawner.id = id;
        particles.add_spawner(&spawner);
    }
    assert!((55..=62).contains(&particles.spawner_count()), "{}", particles.spawner_count());
    particles.delete_spawner(3);
    particles.clear();
    assert_eq!(particles.spawner_count(), 0);
}

fn endless_spawner() -> ParticleSpawner {
    let one = |v| Tween::constant(Range { min: v, max: v, bias: 0.0 });
    let zero = one(Vec3::ZERO);
    let zero = || zero;
    ParticleSpawner {
        common: particle("a.png").common,
        id: 1,
        amount: 10,
        time: 0.0,
        attached_id: 0,
        pos: zero(),
        vel: zero(),
        acc: zero(),
        drag: zero(),
        radius: zero(),
        jitter: zero(),
        exptime: Tween::constant(Range { min: 1.0, max: 1.0, bias: 0.0 }),
        size: Tween::constant(Range { min: 1.0, max: 1.0, bias: 0.0 }),
        bounce: Tween::constant(Range { min: 0.0, max: 0.0, bias: 0.0 }),
        attractor: AttractorKind::None,
        attract: Tween::constant(Range { min: 0.0, max: 0.0, bias: 0.0 }),
        attractor_origin: Tween::constant(Vec3::ZERO),
        attractor_origin_object: 0,
        attractor_kill: false,
        attractor_direction: Tween::constant(Vec3::ZERO),
        attractor_direction_object: 0,
        texpool: Vec::new(),
    }
}

#[test]
fn an_attached_spawner_waits_for_its_object() {
    let (world, curve) = (world(), LightCurve::default());
    let ctx = context(&world, &curve);
    let mut particles = Particles::new(Rng::new(1));
    let mut spawner = endless_spawner();
    (spawner.amount, spawner.attached_id) = (1000, 9);
    particles.add_spawner(&spawner);
    for _ in 0..20 {
        particles.step(0.05, &ctx);
    }
    assert_eq!((particles.len(), particles.spawner_count()), (0, 1));
}

#[test]
fn strange_numbers_neither_hang_nor_panic() {
    let (world, curve) = (world(), LightCurve::default());
    let ctx = context(&world, &curve);
    let mut particles = Particles::new(Rng::new(1));
    let odd = [0.0, -1.0, -0.0, 1e-30, 1e30, f32::MAX, f32::INFINITY, f32::NEG_INFINITY, f32::NAN];
    for v in odd {
        for (texture, animation) in [
            ("16x128_a.png", TileAnimation::VerticalFrames { aspect_w: 16, aspect_h: 16, length: v }),
            ("16x128_a.png", TileAnimation::VerticalFrames { aspect_w: 0, aspect_h: 0, length: v }),
            ("64x32_b.png", TileAnimation::Sheet2d { frames_w: 0, frames_h: 0, frame_length: v }),
            ("64x32_b.png", TileAnimation::Sheet2d { frames_w: 255, frames_h: 255, frame_length: v }),
        ] {
            let mut p = particle(texture);
            p.common.texture.animation = animation;
            p.common.collision_detection = true;
            for field in 0..7 {
                let mut p = p.clone();
                let all = Vec3::splat(v);
                match field {
                    0 => {}
                    1 => p.pos = all,
                    2 => p.vel = all,
                    3 => (p.acc, p.drag) = (all, all),
                    4 => p.size = v,
                    5 => p.jitter = Range { min: all, max: -all, bias: v },
                    _ => p.expiration_time = v,
                }
                particles.add(&p, &ctx);
            }
        }
        let mut s = endless_spawner();
        let all = Vec3::splat(v);
        s.id = v.to_bits();
        s.amount = 100;
        s.time = v.abs();
        s.attractor = AttractorKind::Line;
        s.radius = Tween::constant(Range { min: all, max: all, bias: v });
        s.pos.reps = 0;
        s.pos.beginning = v;
        s.pos.style = TweenStyle::Pulse;
        s.attract = Tween::constant(Range { min: v, max: v, bias: v });
        particles.add_spawner(&s);
    }
    for dtime in [0.0, 0.02, 0.05, 1.0, 100.0] {
        particles.step(dtime, &ctx);
    }
}

#[test]
fn a_dug_node_bursts_into_sixteen_crumbs() {
    let (world, curve) = (world(), LightCurve::default());
    let ctx = context(&world, &curve);
    let mut particles = Particles::new(Rng::new(5));
    let node = |content| MapNode { content, param1: 0, param2: 0 };
    let at = I16Vec3::new(3, 40, -7);
    particles.dig_event(&DigEvent::Crumb(at, node(200)), &ctx);
    assert_eq!(particles.len(), 1);
    particles.dig_event(&DigEvent::Dug(at, node(200)), &ctx);
    assert_eq!(particles.len(), 17);
    // There is nothing to see of air.
    particles.dig_event(&DigEvent::Dug(at, MapNode::AIR), &ctx);
    assert_eq!(particles.len(), 17);
    particles.step(0.001, &ctx);
    for b in particles.batches() {
        assert_eq!(b.blend, ParticleBlend::Clip);
        assert!(b.texture.starts_with("stone"), "{}", b.texture);
        for quad in b.vertices.chunks(4) {
            let center = quad.iter().map(|v| v.position()).sum::<Vec3>() / 4.0;
            let from_node = center - at.as_vec3() * BS;
            assert!(from_node.abs().max_element() <= 0.25 * BS + 0.05, "{from_node}");
        }
    }
}

#[test]
fn smoke_lasts_a_second() {
    let (world, curve) = (world(), LightCurve::default());
    let ctx = ParticleContext { camera_offset: I16Vec3::new(0, 200, 0), ..context(&world, &curve) };
    let mut particles = Particles::new(Rng::new(5));
    // Not loaded there, so the light is unknown.
    let puff = SmokePuff { position: Vec3::new(0.0, 5000.0, 0.0), size: Vec2::new(10.0, 0.0) };
    particles.add_smoke(&puff, &ctx);
    particles.step(0.5, &ctx);
    let batch = particles.batches().next().unwrap();
    assert_eq!((batch.texture, batch.blend), ("smoke_puff.png", ParticleBlend::Alpha));
    let xs: Vec<_> = batch.vertices.iter().map(|v| (v.pos[0], v.pos[1])).collect();
    assert_eq!(xs.iter().map(|p| p.0).fold(f32::MIN, f32::max), 5.0);
    assert_eq!(xs.iter().map(|p| p.1).fold(f32::MIN, f32::max), 3000.5);
    assert!(batch.vertices.iter().all(|v| v.color == FxVertex::new(Vec3::ZERO, [0.0; 2], Color::argb(255, 64, 64, 64)).color));
    particles.step(0.6, &ctx);
    assert!(particles.is_empty());
}

fn cube(min: f32, max: f32) -> Aabb {
    Aabb::new(Vec3::splat(min), Vec3::splat(max))
}

#[test]
fn selection_has_the_edges_of_the_box() {
    let mut lines = Lines::default();
    let place = Vec3::new(100.0, 20.0, 30.0);
    let light = Color::argb(255, 128, 255, 0);
    let setting = Color::argb(255, 100, 50, 25);
    lines.push_selection(&[cube(-5.0, 5.0)], place, &Rotation::from_euler(Vec3::ZERO), setting, light);
    assert_eq!(lines.vertices.len(), 24);
    let mut edges = HashSet::new();
    for line in lines.vertices.chunks(2) {
        let (a, b) = (line[0].position() - place, line[1].position() - place);
        assert_eq!((b - a).length(), 10.0);
        assert!([a, b].iter().all(|p| p.abs() == Vec3::splat(5.0)));
        let mid = ((a + b) / 2.0).as_ivec3();
        assert!(edges.insert(mid), "{mid} twice");
        // 100 * 128 / 255, 50 * 255 / 255, 25 * 0 / 255
        assert_eq!(line[0].color, FxVertex::new(a, [0.0; 2], Color::argb(255, 50, 50, 0)).color);
    }
    lines.clear();
    lines.push_selection(&[], place, &Rotation::from_euler(Vec3::ZERO), setting, light);
    assert!(lines.vertices.is_empty());
}

#[test]
fn block_bounds_are_red_between_meshes() {
    let mut lines = Lines::default();
    lines.push_block_bounds(I16Vec3::new(-1, 0, 2), 0, 2, I16Vec3::ZERO);
    // Four lines along each axis.
    assert_eq!(lines.vertices.len(), 24);
    let red = FxVertex::new(Vec3::ZERO, [0.0; 2], Color::argb(255, 255, 0, 0)).color;
    let (min, max) = (Vec3::new(-165.0, -5.0, 315.0), Vec3::new(-5.0, 155.0, 475.0));
    for line in lines.vertices.chunks(2) {
        let (a, b) = (line[0].position(), line[1].position());
        for p in [a, b] {
            assert!((p.cmpeq(min) | p.cmpeq(max)).all(), "{p}");
        }
        // Blocks -2 to -1, 0 to 1 and 2 to 3 share a mesh. An edge is red if both of its
        // coordinates lie where a mesh begins.
        let begins = |p: Vec3, axis: usize| ((p[axis] + 5.0) / 160.0) as i32 % 2 == 0;
        let along = (0..3).find(|&i| a[i] != b[i]).unwrap();
        let expected = (0..3).filter(|&i| i != along).all(|i| begins(a, i));
        assert_eq!(line[0].color == red, expected, "{a} {b}");
    }
    lines.clear();
    lines.push_block_bounds(I16Vec3::MAX, u16::MAX, 0, I16Vec3::MIN);
    assert_eq!(lines.vertices.len(), 202 * 202 * 3 * 2);
}

#[test]
fn halo_surrounds_all_boxes() {
    let light = Color::argb(255, 100, 200, 10);
    assert!(halo_mesh(&[], Vec3::Y, light).is_none());
    let boxes = [cube(-5.0, 0.0), cube(-1.0, 5.0)];
    let mesh = halo_mesh(&boxes, Vec3::Y, light).unwrap();
    let normals = [Vec3::Y, Vec3::NEG_Y, Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z];
    for (quad, normal) in mesh.chunks(4).zip(normals) {
        let p: Vec<_> = quad.iter().map(|v| v.position()).collect();
        assert!(p.iter().all(|p| p.abs() == Vec3::splat(5.5) && p.dot(normal) == 5.5));
        // Clockwise seen from outside, in a left-handed world.
        for t in QUAD.chunks(3) {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| p[i as usize]);
            assert!((b - a).cross(c - a).dot(normal) > 0.0, "{normal}");
        }
        let expected = if normal == Vec3::Y {
            Color::argb(0, 150, 255, 15)
        } else {
            light
        };
        assert_eq!(quad[0].color, FxVertex::new(p[0], [0.0; 2], expected).color);
    }
}

#[test]
fn wide_lines_have_their_width_in_pixels() {
    let world = world();
    let player = Player::default();
    let mut camera = Camera::new(CameraSettings::default());
    let frame = camera.update(&CameraInput {
        map: &world.map,
        defs: &world.defs,
        player: &player,
        parent_position: None,
        step_height: 0.0,
        eye_offsets: EyeOffsets::default(),
        mode: CameraMode::First,
        hurt_tilt: 0.0,
        bobbing: 0.0,
        dtime: 0.02,
        aspect: 1.6,
        unlimited_range: false,
    });
    let at = |x: f32, y: f32, z: f32| {
        frame.view.inverse().transform_point3(Vec3::new(x, y, z))
    };
    let mut lines = Lines::default();
    lines.push(at(-20.0, 5.0, 50.0), at(30.0, 5.0, 80.0), Color::WHITE);
    lines.push(at(0.0, 0.0, -50.0), at(3.0, 0.0, 50.0), Color::WHITE);
    lines.push(at(0.0, 0.0, -50.0), at(3.0, 0.0, -20.0), Color::WHITE);
    let mut out = Vec::new();
    frame.widen_lines(&lines, 4.0, 1000.0, &mut out);
    // The last one is behind the camera.
    assert_eq!(out.len(), 8);
    let pixel = |v: &FxVertex| {
        let p = frame.view_projection().project_point3(v.position());
        Vec2::new(p.x * 800.0, p.y * 500.0)
    };
    for quad in out.chunks(4) {
        for (a, b) in [(0, 1), (3, 2)] {
            let width = pixel(&quad[a]).distance(pixel(&quad[b]));
            assert!((width - 4.0).abs() < 0.35, "{width}");
        }
    }
    assert!(out.iter().all(|v| v.position().is_finite()));
}

#[test]
fn colour_over_the_picture() {
    let mut defs = NodeDefs::default();
    let color = Color::argb(120, 30, 60, 90);
    for (id, drawtype, shaded) in
        [(200, DrawType::Liquid, false), (201, DrawType::Liquid, true), (202, DrawType::Normal, false)]
    {
        let def = NodeDef {
            name: format!("n{id}"),
            drawtype,
            post_effect_color: color,
            post_effect_color_shaded: shaded,
            alpha: if id == 202 { AlphaMode::Opaque } else { AlphaMode::Blend },
            ..Default::default()
        };
        defs.insert(id, def);
    }
    let visuals = NodeVisuals::build(&defs, &TextureSettings::default(), &mut Textures, &());
    let mut map = Map::new();
    map.insert_block(I16Vec3::ZERO, MapBlock {
        nodes: Box::new(std::array::from_fn(|i| {
            let content = if i & 15 < 3 { 200 + (i & 15) as u16 } else { CONTENT_AIR };
            MapNode { content, param1: 0, param2: 0 }
        })),
        is_underground: false,
        generated: true,
        lighting_complete: 0xFFFF,
        meta: Default::default(),
    });
    let at = |x: f32, first_person: bool, noclip: bool| {
        post_effect_color(&PostEffectInput {
            map: &map,
            defs: &defs,
            visuals: &visuals,
            camera_position: Vec3::new(x, 1.0, 1.0) * BS,
            light: Color::argb(255, 255, 128, 0),
            first_person,
            noclip,
        })
    };
    assert_eq!(at(0.0, true, false), Some(color));
    // 60 * 128 / 255 = 30.1
    assert_eq!(at(1.0, true, false), Some(Color::argb(120, 30, 30, 0)));
    assert_eq!(at(2.0, true, false), Some(Color::BLACK));
    assert_eq!(at(2.0, false, false), Some(color));
    assert_eq!(at(2.0, true, true), Some(color));
    assert_eq!(at(3.0, true, false), None);
}

#[test]
fn damage_flash_fades() {
    let mut hurt = HurtEffect::default();
    assert_eq!(damage_flash_color(&hurt), None);
    hurt.hurt(5, 15, 20);
    // 95 + 64 * 5 / 20
    assert_eq!(damage_flash_color(&hurt), Some(Color::argb(111, 180, 0, 0)));
    hurt.step(0.25);
    assert_eq!(damage_flash_color(&hurt), Some(Color::argb(15, 180, 0, 0)));
    hurt.step(0.25);
    assert_eq!(damage_flash_color(&hurt), None);
}

#[test]
fn lighting_uniforms() {
    let lighting = Lighting {
        luminance_min: -3.0,
        luminance_max: 1.0,
        exposure_correction: 0.5,
        speed_dark_bright: 1000.0,
        speed_bright_dark: 900.0,
        center_weight_power: 1.5,
        saturation: 0.7,
        bloom_intensity: -1.0,
        bloom_strength_factor: 2.0,
        bloom_radius: 3.0,
        ..ruanti_sim::defaults::lighting()
    };
    let u = LightingUniforms::new(&lighting, 5.0);
    assert_eq!(u.exposure, [0.125, 2.0, 0.5, 1000.0, 900.0, 1.5, 2.0]);
    assert_eq!((u.bloom_intensity, u.bloom_strength, u.bloom_radius), (0.0, 2.0, 3.0));
    assert_eq!(u.saturation, 0.7);
    assert_eq!(animation_timer(1_250_000), 2.5);
}

#[test]
fn shadows_follow_what_shines() {
    let mut sky = Sky::new(SkySettings::default(), &mut Rng::new(1));
    let mut lighting = Lighting { shadow_intensity: 0.4, ..ruanti_sim::defaults::lighting() };
    lighting.shadow_direction = Vec3::ZERO;
    let mut at = |time_of_day: f32| {
        sky.update(&SkyInput {
            time_of_day,
            time_brightness: 1.0,
            direct_brightness: 1.0,
            sunlight_seen: true,
            front_view: false,
            yaw: 0.0,
            pitch: 0.0,
        });
        shadow_light(&sky, &lighting, time_of_day)
    };
    let (noon, strength) = at(0.5);
    near3(noon, Vec3::Y, 1e-3, "noon");
    assert_eq!(strength, 0.4);
    // The moon stands high at midnight.
    near3(at(0.0).0, Vec3::Y, 1e-3, "midnight");
    lighting.shadow_direction = Vec3::new(1.0, 2.0, 3.0);
    assert_eq!(shadow_light(&sky, &lighting, 0.5), (Vec3::new(1.0, 2.0, 3.0), 0.4));
}

#[test]
fn atmosphere_puts_fog_where_the_server_wants_it() {
    let (world, curve) = (world(), LightCurve::default());
    let mut air =
        Atmosphere::new(SkySettings::default(), CloudSettings::default(), &mut Rng::new(3));
    let mut input = AtmosphereInput {
        map: &world.map,
        defs: &world.defs,
        curve: &curve,
        dtime: 0.05,
        time_of_day: 0.5,
        daynight_ratio: 1000,
        camera_position: Vec3::new(0.0, 100.0, 0.0),
        camera_direction: Vec3::Z,
        yaw: 0.0,
        pitch: 0.0,
        front_view: false,
        view_range: 100.0,
        unlimited_range: false,
        fog_enabled: true,
        may_disable_fog: false,
        noclip_fly: true,
    };
    let f = air.update(&input);
    assert_eq!((f.fog.start, f.fog.end, f.range), (400.0, 1000.0, 1000.0));
    assert!(f.sunlight_seen && f.clouds_changed && f.cloud_fog.is_some());
    let [distance, shading] = f.fog.uniforms();
    let clarity = |d: f32| (shading - shading * d / distance).clamp(0.0, 1.0);
    assert_eq!((clarity(400.0), clarity(1000.0)), (1.0, 0.0));
    assert!((clarity(700.0) - 0.5).abs() < 1e-5);

    input.unlimited_range = true;
    assert_eq!(air.update(&input).range, FOG_RANGE_ALL);
    input.fog_enabled = false;
    assert_eq!(air.update(&input).fog.start, FOG_RANGE_ALL);

    // A distance set by the server also shortens unlimited view, and cannot be switched off.
    let sky = SkyParams { fog_distance: 40, fog_start: 0.5, ..ruanti_sim::defaults::sky() };
    air.sky.set_sky(&sky);
    let f = air.update(&input);
    assert_eq!((f.fog.start, f.fog.end), (200.0, 400.0));
    input.may_disable_fog = true;
    assert_eq!(air.update(&input).fog.start, FOG_RANGE_ALL);

    // Within a cloud: half as far, no clouds drawn, and a darker fog of its colour.
    air.sky.set_sky(&ruanti_sim::defaults::sky());
    (input.unlimited_range, input.fog_enabled) = (false, true);
    let mut inside = 0;
    for x in 0..200 {
        input.camera_position = Vec3::new(x as f32 * 200.0, 1250.0, 0.0);
        let f = air.update(&input);
        if air.clouds.camera_inside() {
            inside += 1;
            assert_eq!((f.range, f.cloud_fog, f.clouds_changed), (320.0, None, false));
            let color = air.clouds.color();
            assert_eq!(f.clear_color, color);
            assert_eq!(f.fog.color.r(), (color.r() as f32 * 0.9).round() as u8);
        } else {
            assert_eq!(f.range, 1000.0);
        }
    }
    assert!((5..195).contains(&inside), "{inside}");
}

#[test]
fn minimap_modes_from_a_careless_server() {
    let world = world();
    let mut map = Minimap::new(true, false);
    map.set_modes([], 7);
    assert!(!map.is_visible());
    assert_eq!(map.next_mode(false), "Minimap hidden");

    let mode = |kind, size| MinimapMode {
        kind,
        size,
        texture: "64x32_map.png".into(),
        ..Default::default()
    };
    for kind in [MinimapKind::Surface, MinimapKind::Radar, MinimapKind::Texture] {
        for size in [0, 1, 7, u16::MAX] {
            map.set_modes([mode(kind, size)], 0);
            map.set_player(Vec3::splat(-1e9), f32::NAN);
            assert!(map.update(&world.defs, &world.visuals, &mut image));
            assert_eq!(map.image().len(), MINIMAP_SIZE * MINIMAP_SIZE * 4);
            assert!(!map.update(&world.defs, &world.visuals, &mut image));
            let mut out = Vec::new();
            map.render(50, &mut out);
            assert_eq!(out.len(), 50 * 50 * 4);
        }
    }

    // Radar is not for everyone.
    let modes = || [mode(MinimapKind::Off, 0), mode(MinimapKind::Radar, 64), mode(MinimapKind::Surface, 64)];
    map.set_modes(modes(), 1);
    assert_eq!(map.label(), "Minimap in radar mode, Zoom x8");
    map.leave_radar();
    assert_eq!(map.mode().kind, MinimapKind::Surface);
    assert_eq!(map.label(), "Minimap in surface mode, Zoom x4");
    assert_eq!(map.next_mode(false), "Minimap hidden");
    assert_eq!(map.next_mode(false), "Minimap in surface mode, Zoom x4");
}

/// The shader `minimap_shader` of the reference for one place of the map, written out
/// plainly: `heights` is the texture it reads with a linear filter, repeated past its edges.
fn minimap_shader(heights: (&[u8], usize), uv: Vec2, light: Vec3) -> f32 {
    let (heights, size) = heights;
    let texel = |x: f32, y: f32| {
        let wrap = |v: f32| (v as i32).rem_euclid(size as i32) as usize;
        heights[wrap(y) * size + wrap(x)] as f32 / 255.0
    };
    let sample = |uv: Vec2| {
        let p = uv * size as f32 - 0.5;
        let (corner, f) = (p.floor(), p - p.floor());
        let row = |y: f32| texel(corner.x, y) * (1.0 - f.x) + texel(corner.x + 1.0, y) * f.x;
        row(corner.y) * (1.0 - f.y) + row(corner.y + 1.0) * f.y
    };
    let step = 1.0 / 256.0;
    let h = |x: f32, y: f32| sample(uv + Vec2::new(x, y) * step);
    let dx = (h(1.0, 1.0) + 2.0 * h(1.0, 0.0) + h(1.0, -1.0))
        - (h(-1.0, 1.0) + 2.0 * h(-1.0, 0.0) + h(-1.0, -1.0));
    let dy = (h(-1.0, -1.0) + 2.0 * h(0.0, -1.0) + h(1.0, -1.0))
        - (h(-1.0, 1.0) + 2.0 * h(0.0, 1.0) + h(1.0, 1.0));
    let bump = Vec3::new(dx, dy, 0.1).normalize();
    let height = 2.0 * sample(uv) - 1.0;
    let from = Vec3::new(0.0, 0.75, 1.0).normalize();
    let specular = (from - 2.0 * bump.dot(from) * bump).dot(light).clamp(0.0, 1.0);
    1.1 * light.dot(bump) + 0.05 * height + 0.5 * specular
}

#[test]
fn minimap_picture_is_shaded_like_the_shader() {
    let world = world();
    let mut map = Minimap::new(true, true);
    for (bp, block) in world.map.iter() {
        map.update_block(bp, block.data(), &world.defs);
    }
    let surface = |size| MinimapMode { kind: MinimapKind::Surface, size, ..Default::default() };
    let radar = MinimapMode { kind: MinimapKind::Radar, size: 128, ..Default::default() };
    map.set_modes([MinimapMode::default(), surface(256), surface(64), surface(100), radar], 0);

    // Nothing to show: transparent, whatever the size.
    let mut picture = vec![7; 3];
    map.picture(16, &mut picture);
    assert_eq!(picture, vec![0; 16 * 16 * 4]);
    map.picture(0, &mut picture);
    assert!(picture.is_empty());

    let (mut shaded, mut dark, mut bright) = (0, 0, 0);
    for (mode, round, yaw) in
        [(1, false, 40.0), (1, true, 0.0), (1, true, 90.0), (2, true, 213.0), (3, true, -70.0)]
    {
        map.set_mode(mode);
        map.set_round(round);
        map.set_player(Vec3::new(30.0, 80.0, -20.0), yaw);
        assert!(map.update(&world.defs, &world.visuals, &mut image));
        let light = map.yaw_vector();
        for side in [256, 512, 96] {
            map.picture(side, &mut picture);
            assert_eq!(picture.len(), side * side * 4);
            for (i, got) in picture.as_chunks::<4>().0.iter().enumerate() {
                // The middle of the pixel, then the middle of the cell of the 256 by 256
                // grid that it lies in: the picture is shaded once per cell.
                let middle = |v: usize| (v as f32 + 0.5) / side as f32;
                let (u, v) = (middle(i % side), middle(i / side));
                let texel = |v: f32| (v * MINIMAP_SIZE as f32) as usize;
                let base = &map.image()[(texel(v) * MINIMAP_SIZE + texel(u)) * 4..][..4];
                if base[3] == 0 {
                    assert_eq!(*got, [0; 4], "mode {mode} side {side} pixel {i}");
                    continue;
                }
                let cell = |v: f32| ((v * 256.0).floor() + 0.5) / 256.0;
                let brightness = minimap_shader(map.heights(), Vec2::new(cell(u), cell(v)), light);
                for (got, base) in got.iter().zip(base).take(3) {
                    let expected = (*base as f32 * brightness).clamp(0.0, 255.0);
                    let what = format!("mode {mode} yaw {yaw} side {side} pixel {i}");
                    assert!((*got as f32 - expected).abs() <= 0.52, "{what}: {got} {expected}");
                }
                assert_eq!(got[3], base[3]);
                shaded += 1;
                dark += (brightness < 0.9) as u32;
                bright += (brightness > 1.3) as u32;
            }
        }
        // A square map does not turn, so the turned picture is the same one.
        if !round {
            let mut turned = Vec::new();
            map.render(256, &mut turned);
            map.picture(256, &mut picture);
            let differ = |(a, b): (&u8, &u8)| a.abs_diff(*b) > 1;
            assert_eq!(picture.iter().zip(&turned).filter(|p| differ(*p)).count(), 0);
        }
    }
    // The world of the test has hills and hollows: light and shade both show.
    assert!(shaded > 500_000 && dark > 5000 && bright > 5000, "{shaded} {dark} {bright}");

    // Radar is not shaded: the picture is the image.
    map.set_mode(4);
    map.set_round(true);
    assert!(map.update(&world.defs, &world.visuals, &mut image));
    map.picture(MINIMAP_SIZE, &mut picture);
    assert!(picture == map.image());
    assert!(picture.as_chunks::<4>().0.iter().any(|p| p[3] != 0));
}

/// How long the minimap's work takes: `cargo test --release -- --ignored --nocapture timing`.
#[test]
#[ignore]
fn minimap_timing() {
    let world = world();
    let mut map = Minimap::new(true, true);
    for (bp, block) in world.map.iter() {
        map.update_block(bp, block.data(), &world.defs);
    }
    map.set_modes([MinimapMode { kind: MinimapKind::Surface, size: 256, ..Default::default() }], 0);
    let mut picture = Vec::new();
    let clock = || std::time::Instant::now();
    for side in [256, 512] {
        let (mut scan, mut first, mut turn) = (0.0, 0.0, 0.0);
        const ROUNDS: u32 = 20;
        for round in 0..ROUNDS {
            map.set_player(Vec3::new(30.0 + round as f32 * 10.0, 80.0, -20.0), 10.0);
            let start = clock();
            assert!(map.update(&world.defs, &world.visuals, &mut image));
            scan += start.elapsed().as_secs_f64();
            let start = clock();
            map.picture(side, &mut picture);
            first += start.elapsed().as_secs_f64();
            map.set_player(Vec3::new(30.0 + round as f32 * 10.0, 80.0, -20.0), 55.0);
            let start = clock();
            map.picture(side, &mut picture);
            turn += start.elapsed().as_secs_f64();
        }
        let ms = |seconds: f64| seconds * 1000.0 / ROUNDS as f64;
        println!(
            "side {side}: update {:.2} ms, picture of a new map {:.2} ms, after a turn {:.2} ms",
            ms(scan),
            ms(first),
            ms(turn)
        );
    }
}
