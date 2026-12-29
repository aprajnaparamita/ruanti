//! Particles, minimap and camera against recordings of Luanti's own code, made by
//! tests/reference/world.cpp.

mod common;

use common::world::{image, texture_size, world};
use common::*;
use glam::{Affine3A, I16Vec3, Mat3, Vec2, Vec3};
use ruanti_fx::*;
use ruanti_sim::collision::ObjectColliders;
use ruanti_sim::feedback::{Swing, SwingAnimation};
use ruanti_sim::light::LightCurve;
use ruanti_sim::objects::Nametag;
use ruanti_sim::player::Player;
use ruanti_types::*;
use std::collections::HashMap;

struct Objects([(Vec3, Affine3A); 2]);

impl ObjectColliders for Objects {
    fn collect(&self, _: Vec3, _: f32, _: Option<u16>, _: &mut Vec<(u16, Aabb)>) {}
}
impl ParticleObjects for Objects {
    fn pose(&self, id: u16) -> Option<Affine3A> {
        self.0.get(id as usize - 1).map(|o| o.1)
    }
    fn position(&self, id: u16) -> Option<Vec3> {
        self.0.get(id as usize - 1).map(|o| o.0)
    }
}

fn style<T: Copy>(w: &mut Words, mut value: impl FnMut(&mut Words) -> T) -> Tween<T> {
    let style = TweenStyle::from_u8(w.u() as u8).unwrap();
    let (reps, beginning) = (w.u() as u16, w.f());
    Tween { style, reps, beginning, start: value(w), end: value(w) }
}
fn vrange(w: &mut Words) -> Range<Vec3> {
    Range { min: w.v3(), max: w.v3(), bias: w.f() }
}
fn frange(w: &mut Words) -> Range<f32> {
    Range { min: w.f(), max: w.f(), bias: w.f() }
}

fn texture(w: &mut Words) -> ParticleTexture {
    let n = w.u() as usize;
    let animation = match n {
        2 => TileAnimation::Sheet2d { frames_w: 4, frames_h: 2, frame_length: w.f() },
        3 => TileAnimation::VerticalFrames { aspect_w: 16, aspect_h: 16, length: w.f() },
        _ => TileAnimation::None,
    };
    ParticleTexture {
        name: ["a.png", "b.png", "64x32_sheet.png", "16x128_strip.png"][n].into(),
        blend: ParticleBlend::from_u8(w.u() as u8).unwrap(),
        alpha: style(w, Words::f),
        scale: style(w, Words::v2),
        animation,
    }
}

fn common_params(w: &mut Words) -> ParticleCommon {
    let mut c = ParticleCommon {
        collision_detection: w.b(),
        collision_removal: w.b(),
        vertical: w.b(),
        glow: w.u() as u8,
        ..Default::default()
    };
    match w.u() {
        0 => c.texture = texture(w),
        node => c.node = Some((node as u16, 7, w.u() as u8)),
    }
    c
}

fn spawner(w: &mut Words) -> ParticleSpawner {
    ParticleSpawner {
        common: common_params(w),
        id: 5,
        amount: w.u() as u16,
        time: w.f(),
        pos: style(w, vrange),
        vel: style(w, vrange),
        acc: style(w, vrange),
        drag: style(w, vrange),
        radius: style(w, vrange),
        jitter: style(w, vrange),
        bounce: style(w, frange),
        exptime: style(w, frange),
        size: style(w, frange),
        attractor: AttractorKind::from_u8(w.u() as u8).unwrap(),
        attract: style(w, frange),
        attractor_origin: style(w, Words::v3),
        attractor_direction: style(w, Words::v3),
        attractor_origin_object: w.u() as u16,
        attractor_direction_object: w.u() as u16,
        attractor_kill: w.b(),
        attached_id: w.u() as u16,
        texpool: (0..w.u()).map(|_| texture(w)).collect(),
    }
}

#[test]
fn particles_match_reference() {
    let world = world();
    let curve = LightCurve::default();
    let mut w = Words::open("particles.bin");
    let mut seen = 0;
    for case in 0..w.u() {
        let mut particles = Particles::new(Rng::new(w.u() as u64));
        let (player_position, yaw, pitch, gravity) = (w.v3(), w.f(), w.f(), w.f());
        let camera_offset = I16Vec3::new(w.i() as i16, w.i() as i16, w.i() as i16);
        let daynight_ratio = w.u();
        let objects = Objects(std::array::from_fn(|_| {
            let (pos, turn) = (w.v3(), w.m());
            (pos, Affine3A::from_mat3_translation(Mat3::from_mat4(turn), pos))
        }));
        let ctx = ParticleContext {
            map: &world.map,
            defs: &world.defs,
            visuals: &world.visuals,
            objects: &objects,
            curve: &curve,
            daynight_ratio,
            player_position,
            yaw,
            pitch,
            camera_offset,
            gravity,
            texture_size: &texture_size,
        };
        for _ in 0..w.u() {
            let p = Particle {
                common: common_params(&mut w),
                pos: w.v3(),
                vel: w.v3(),
                acc: w.v3(),
                drag: w.v3(),
                expiration_time: w.f(),
                size: w.f(),
                jitter: vrange(&mut w),
                bounce: frange(&mut w),
            };
            particles.add(&p, &ctx);
        }
        for _ in 0..w.u() {
            let p = I16Vec3::new(w.i() as i16, w.i() as i16, w.i() as i16);
            let node = MapNode { content: w.u() as u16, param1: 0, param2: w.u() as u8 };
            if w.b() { particles.add_dug(p, node, &ctx) } else { particles.add_crumb(p, node, &ctx) }
        }
        if w.b() {
            particles.add_spawner(&spawner(&mut w));
        }
        for step in 0..40 {
            let what = format!("case {case} step {step}");
            particles.step(w.f(), &ctx);
            let drawn: usize = particles.batches().map(|b| b.vertices.len() / 4).sum();
            let (count, full) = (w.u() as usize, w.b());
            assert_eq!(drawn, count, "{what}");
            if !full {
                continue;
            }
            // Within a batch, both keep the same order.
            let mut next = HashMap::new();
            for i in 0..count {
                let (name, blend) = (w.s(), ParticleBlend::from_u8(w.u() as u8).unwrap());
                let batch = particles.batches().find(|b| b.texture == name && b.blend == blend);
                let batch = batch.unwrap_or_else(|| panic!("{what}: no {name} {blend:?}"));
                let at = next.entry((name, blend as u8)).or_insert(0);
                for v in &batch.vertices[*at..*at + 4] {
                    let mut theirs = w.vert();
                    // Rounding differs a little between compilers' maths libraries.
                    let near = (v.color[3] as i32 - theirs.color[3] as i32).abs() <= 1;
                    if near {
                        theirs.color[3] = v.color[3];
                    }
                    same_vertex(v, &theirs, 2e-3, &format!("{what} particle {i}"));
                }
                *at += 4;
                seen += 1;
            }
        }
    }
    assert!(w.is_done());
    assert!(seen > 1000, "{seen}");
}

fn sum(words: impl Iterator<Item = u32>) -> u32 {
    words.fold(2166136261, |sum, w| (sum ^ w).wrapping_mul(16777619))
}

#[test]
fn minimap_matches_reference() {
    let world = world();
    let mut w = Words::open("minimap.bin");
    let mut map = Minimap::new(true, true);
    let mode = |size, scale| MinimapMode {
        kind: MinimapKind::Texture,
        size,
        scale,
        texture: "90x60_map.png".into(),
        ..Default::default()
    };
    let surface = |size| MinimapMode { kind: MinimapKind::Surface, size, ..Default::default() };
    let radar = |size| MinimapMode { kind: MinimapKind::Radar, size, ..Default::default() };
    let modes = [
        MinimapMode::default(),
        surface(256),
        surface(128),
        surface(64),
        radar(512),
        radar(256),
        radar(128),
        mode(100, 3),
        mode(300, 1),
    ];
    map.set_modes(modes, 0);
    let mask = |shape| {
        let path = format!(
            "{}/../../.ref/luanti/textures/base/pack/minimap_mask_{shape}.png",
            env!("CARGO_MANIFEST_DIR")
        );
        let image = ruanti_tex::decode(&std::fs::read(path).ok()?, &Default::default()).ok()?;
        Some(ruanti_mesh::Image {
            size: glam::UVec2::new(image.width, image.height),
            pixels: image.rgba.chunks(4).map(|p| Color::argb(p[3], p[0], p[1], p[2])).collect(),
        })
    };
    let (Some(round), Some(square)) = (mask("round"), mask("square")) else {
        eprintln!("needs the reference's textures, skipped");
        return;
    };
    map.set_masks(Some(&round), Some(&square));
    for (bp, block) in world.map.iter() {
        map.update_block(bp, block.data(), &world.defs);
    }
    let mut markers = Vec::new();
    let mut shown = 0;
    for case in 0..w.u() {
        let mode = w.u() as usize;
        let what = format!("case {case} mode {mode}");
        map.set_mode(mode);
        map.set_round(w.b());
        let (yaw, position) = (w.f(), w.v3());
        map.set_player(position, yaw);
        map.update(&world.defs, &world.visuals, &mut image);
        let pixels = map.image().chunks(4).map(|p| Color::argb(p[3], p[0], p[1], p[2]).0);
        assert_eq!(sum(pixels), w.u(), "{what}");
        let heights = w.u();
        if mode <= 3 {
            assert_eq!(sum(map.heights().0.iter().map(|&h| h as u32)), heights, "{what}");
        }
        near3(map.yaw_vector(), w.v3(), 1e-6, &what);
        let objects: Vec<Vec3> = (0..12).map(|_| w.v3()).collect();
        map.markers(objects, &mut markers);
        assert_eq!(markers.len(), w.u() as usize, "{what}");
        for m in &markers {
            let at = w.v2();
            assert!((at - m).abs().max_element() < 3e-5, "{what}: {m} {at}");
            near(w.f(), 0.05, 1e-4, &what);
            shown += 1;
        }
    }
    assert!(w.is_done() && shown > 30);
}

#[test]
fn brightness_matches_reference() {
    let world = world();
    let curve = LightCurve::default();
    let mut w = Words::open("brightness.bin");
    let mut probe = BrightnessProbe::new(&mut Rng::new(77));
    let mut sunny = 0;
    for case in 0..w.u() {
        let (position, direction) = (w.v3(), w.v3());
        let (daynight_ratio, old) = (w.u(), w.i());
        let input = ProbeInput {
            map: &world.map,
            defs: &world.defs,
            curve: &curve,
            daynight_ratio,
            position,
            direction,
            max_distance: w.f(),
        };
        let expected = (w.i(), w.b());
        assert_eq!(probe.measure(&input, old), expected, "case {case}");
        sunny += expected.1 as u32;
    }
    assert!(sunny > 30 && sunny < 370, "{sunny}");
}

#[test]
fn camera_matches_reference() {
    let world = world();
    let mut w = Words::open("camera.bin");
    let (cases, frames) = (w.u(), w.u());
    let (mut tags, mut culled) = (0, 0);
    for case in 0..cases {
        let mut camera = Camera::new(CameraSettings {
            fov: w.f(),
            view_bobbing_amount: w.f(),
            viewing_range: w.f(),
        });
        let mut hand = WieldAnimation::new(w.b());
        let unlimited_range = w.b();
        let step_height = if w.b() { 6.0 } else { f32::INFINITY };
        let mode = [CameraMode::First, CameraMode::Third, CameraMode::ThirdFront][w.u() as usize];
        let eye_offsets = EyeOffsets { first: w.v3(), third: w.v3(), third_front: w.v3() };
        let screen = Vec2::new(w.u() as f32, w.u() as f32);
        let attached = w.b();
        for frame in 0..frames {
            let what = format!("case {case} frame {frame}");
            let dtime = w.f();
            let position = w.v3();
            let mut player = Player::default();
            (player.yaw, player.pitch) = (w.f(), w.f());
            player.set_position(position);
            player.touching_ground = w.b();
            player.eye_height = w.f() / BS;
            let hurt_tilt = ((w.f() - 0.75).abs() - 0.75).abs() * w.f();
            player.control.zoom = w.b();
            player.zoom_fov = w.f();
            if w.b() {
                camera.set_fov(w.f(), w.b(), w.f());
            }
            let active = match w.i() {
                -1 => None,
                0 => Some(Swing::Dig),
                _ => Some(Swing::Place),
            };
            let swing = SwingAnimation { active, progress: w.f() };
            let bobbing = w.f();
            let reload_ratio = w.f();
            let (wield, animate, item) = (w.b(), w.b(), w.u());
            if wield {
                let name = if item > 0 { format!("item{item}") } else { String::new() };
                hand.wield(&ItemStack { name, count: 1, ..Default::default() }, animate);
            }
            let f = camera.update(&CameraInput {
                map: &world.map,
                defs: &world.defs,
                player: &player,
                parent_position: attached.then_some(position + Vec3::new(3.0, 4.0, 5.0)),
                step_height,
                eye_offsets,
                mode,
                hurt_tilt,
                bobbing,
                dtime,
                aspect: screen.x / screen.y,
                unlimited_range,
            });
            // Far from the origin, single precision allows no more.
            let tolerance = 1e-3 + f.position.abs().max_element() * 2e-7;
            assert_eq!(
                f.offset.as_ivec3(),
                glam::IVec3::new(w.i(), w.i(), w.i()),
                "{what} offset"
            );
            near3(f.position, w.v3(), tolerance, &format!("{what} position"));
            near3(f.direction, w.v3(), 1e-5, &format!("{what} direction"));
            near(f.fov_x, w.f(), 1e-5, &what);
            near(f.fov_y, w.f(), 1e-5, &what);
            near(f.near, w.f(), 0.0, &what);
            let (far, range) = (w.f(), w.f());
            near(f.far, far, far * 1e-5, &what);
            near(f.view_range, range, range * 1e-5, &what);
            let (view, projection) = (w.m(), w.m());
            for v in [Vec3::X * 100.0, Vec3::new(50.0, -80.0, 70.0), Vec3::Z * 900.0] {
                let v = v + f.relative_position;
                let (a, b) = (f.view.transform_point3(v), view.transform_point3(v));
                // The offset follows a frame later, so the first positions are far out.
                let far_out =
                    f.relative_position.abs().max_element() * 1e-6 + 2.0 * (tolerance - 1e-3);
                near3(a, b, 0.002 + far_out, &format!("{what} view"));
                let (a, b) = (f.view_projection() * v.extend(1.0), projection * view * v.extend(1.0));
                assert!((a - b).abs().max_element() < 0.01 + far_out * 4.0, "{what}: {a} {b}");
            }
            assert!(f.projection.abs_diff_eq(projection, 1e-3), "{what}");
            let culler = f.culler();
            for _ in 0..6 {
                let (p, radius) = (w.v3(), w.f());
                let expected = w.b();
                culled += expected as u32;
                assert_eq!(culler.is_culled(p, radius), expected, "{what} {p} {radius}");
            }

            let pose = hand.pose(&WieldInput {
                yaw: player.yaw,
                camera_direction: f.direction,
                bobbing,
                swing: &swing,
                reload_ratio,
            });
            near3(pose.translation.into(), w.v3(), 2e-3, &format!("{what} hand"));
            let turn = Mat3::from_mat4(w.m());
            assert!(Mat3::from(pose.matrix3).abs_diff_eq(turn, 1e-3), "{what} hand");
            assert_eq!(hand.item().name, w.s(), "{what}");

            let at = w.v3();
            let color = w.c();
            let (has_background, background) = (w.b(), w.c());
            let size = w.u();
            let tag = Nametag {
                text: "x".into(),
                color,
                background: has_background.then_some(background),
                font_size: (size > 0).then_some(size),
                scale_z: w.b(),
                height: w.f() * BS,
            };
            let view = NametagView {
                view_projection: f.view_projection(),
                screen,
                font_scale: w.u() as f32 / 16.0,
                backgrounds: true,
            };
            let place = place_nametag(&tag, at - f.offset.as_vec3() * BS, &view);
            if w.b() {
                let place = place.unwrap_or_else(|| panic!("{what}: no tag"));
                assert_eq!(place.font_size, w.u(), "{what}");
                let corner = Vec2::new(w.i() as f32, w.i() as f32);
                // Close to the camera plane the position is huge.
                let tolerance = 1.1 + corner.abs().max_element() * 2e-2;
                if corner.abs().max_element() < 1e4 {
                    let error = (place.center - corner).abs().max_element();
                    assert!(error < tolerance, "{what}: {place:?} {corner}");
                }
                let drawn = w.c();
                assert_eq!(place.background.a(), drawn.a(), "{what}");
                if drawn.a() > 0 {
                    assert_eq!(place.background, drawn, "{what}");
                }
                tags += 1;
            } else {
                assert_eq!(place, None, "{what}");
            }
            hand.step(dtime);
        }
    }
    assert!(w.is_done());
    assert!(tags > 100 && culled > 100, "{tags} {culled}");
}
