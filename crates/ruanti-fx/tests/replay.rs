//! Plays what real servers sent, as recorded by crates/ruanti-proto/examples/capture.rs: the
//! small recordings among the tests of ruanti-proto, and those of Mineclonia in `.run`, which
//! are not part of the source and are skipped if missing. Run with `--nocapture` to see what
//! was in them.

mod common;

use common::world::Textures;
use glam::{Affine3A, I16Vec3, UVec2, Vec3};
use ruanti_fx::*;
use ruanti_mesh::{Image, NodeVisuals, TextureSettings};
use ruanti_proto::{ToClient, parse_block};
use ruanti_sim::collision::ObjectColliders;
use ruanti_sim::light::LightCurve;
use ruanti_sim::map::Map;
use ruanti_types::*;
use std::collections::BTreeMap;

/// Every object is where the player is, so that attached spawners work.
struct AtPlayer(Vec3);

impl ObjectColliders for AtPlayer {
    fn collect(&self, _: Vec3, _: f32, _: Option<u16>, _: &mut Vec<(u16, Aabb)>) {}
}
impl ParticleObjects for AtPlayer {
    fn pose(&self, _: u16) -> Option<Affine3A> {
        Some(Affine3A::from_translation(self.0))
    }
    fn position(&self, _: u16) -> Option<Vec3> {
        Some(self.0)
    }
}

struct AllMedia;

impl SkyMedia for AllMedia {
    fn is_known(&self, _: &str) -> bool {
        true
    }
    fn first_row(&self, _: &str) -> Option<Vec<Color>> {
        Some(vec![Color::WHITE; 512])
    }
}

fn check(what: &str, vertices: &[FxVertex]) {
    assert_eq!(vertices.len() % 4, 0, "{what}");
    for v in vertices {
        assert!(v.position().is_finite() && v.uv.iter().all(|c| c.is_finite()), "{what}: {v:?}");
    }
}

fn replay(data: &[u8]) {
    let protocol = u16::from_be_bytes([data[0], data[1]]);
    let version = data[2];
    let mut rest = &data[3..];

    let curve = LightCurve::default();
    let mut defs = NodeDefs::default();
    let mut visuals = NodeVisuals::build(&defs, &TextureSettings::default(), &mut Textures, &());
    let mut map = Map::new();
    let mut air =
        Atmosphere::new(SkySettings::default(), CloudSettings::default(), &mut Rng::new(1));
    let mut particles = Particles::new(Rng::new(2));
    let mut minimap = Minimap::new(true, false);
    let mut camera = Camera::new(CameraSettings::default());
    let mut lighting = ruanti_sim::defaults::lighting();
    let (mut player, mut yaw, mut pitch) = (Vec3::ZERO, 0.0, 0.0);
    let (mut time_of_day, mut ratio) = (0.5, None);
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    let mut textures: BTreeMap<String, usize> = BTreeMap::new();
    let mut most = 0;

    let mut frame = |air: &mut Atmosphere,
                     particles: &mut Particles,
                     map: &Map,
                     defs: &NodeDefs,
                     visuals: &NodeVisuals,
                     (player, yaw, pitch, time_of_day, ratio): (Vec3, f32, f32, f32, Option<f32>)| {
        let daynight_ratio = ratio.map_or(1000, |r| (r * 1000.0) as u32);
        let f = air.update(&AtmosphereInput {
            map,
            defs,
            curve: &curve,
            dtime: 0.05,
            time_of_day,
            daynight_ratio,
            camera_position: player + Vec3::Y * 16.0,
            camera_direction: Vec3::Z,
            yaw,
            pitch,
            front_view: false,
            view_range: 190.0,
            unlimited_range: false,
            fog_enabled: true,
            may_disable_fog: false,
            noclip_fly: false,
        });
        assert!(f.range > 0.0 && f.fog.end > f.fog.start, "{f:?}");
        check("sky", air.sky.vertices());
        check("clouds", air.clouds.vertices());
        particles.step(0.05, &ParticleContext {
            map,
            defs,
            visuals,
            objects: &AtPlayer(player),
            curve: &curve,
            daynight_ratio,
            player_position: player,
            yaw,
            pitch,
            camera_offset: I16Vec3::ZERO,
            gravity: 9.81,
            texture_size: &|_| Some(UVec2::new(16, 128)),
        });
        let mut drawn = 0;
        for b in particles.batches() {
            check(b.texture, b.vertices);
            *textures.entry(b.texture.to_string()).or_default() += 1;
            drawn += b.vertices.len() / 4;
        }
        most = most.max(drawn);
    };

    while let [c0, c1, l0, l1, l2, l3, after @ ..] = rest {
        let command = u16::from_be_bytes([*c0, *c1]);
        let (payload, next) = after.split_at(u32::from_be_bytes([*l0, *l1, *l2, *l3]) as usize);
        rest = next;
        let packet = ToClient::parse(command, payload, protocol).unwrap();
        let what = match packet {
            ToClient::NodeDefs(d) => {
                defs = *d;
                visuals =
                    NodeVisuals::build(&defs, &TextureSettings::default(), &mut Textures, &());
                "node definitions"
            }
            ToClient::BlockData { pos, data } => {
                let block = parse_block(&data, version).unwrap();
                minimap.update_block(pos, &block, &defs);
                map.insert_block(pos, block);
                "map block"
            }
            ToClient::MovePlayer { position, pitch: p, yaw: y } => {
                (player, pitch, yaw) = (position, p, y);
                "move player"
            }
            ToClient::TimeOfDay { time, .. } => {
                time_of_day = time as f32 / 24000.0;
                "time of day"
            }
            ToClient::SetSky { sky, legacy_show_bodies } => {
                air.sky.set_sky(&sky);
                if let Some(show) = legacy_show_bodies {
                    air.sky.set_legacy_bodies(show, &AllMedia);
                }
                "sky"
            }
            ToClient::SetSun(p) => {
                air.sky.set_sun(&p, &AllMedia);
                "sun"
            }
            ToClient::SetMoon(p) => {
                air.sky.set_moon(&p, &AllMedia);
                "moon"
            }
            ToClient::SetStars(p) => {
                air.sky.set_stars(&p);
                "stars"
            }
            ToClient::CloudParams(p) => {
                air.clouds.set_params(&p);
                "clouds"
            }
            ToClient::SetLighting(l) => {
                lighting = l;
                "lighting"
            }
            ToClient::OverrideDayNightRatio(r) => {
                ratio = r;
                "day-night ratio"
            }
            ToClient::Fov { fov, is_multiplier, transition_time } => {
                camera.set_fov(fov, is_multiplier, transition_time);
                "fov"
            }
            ToClient::SpawnParticles(list) => {
                let ctx = ParticleContext {
                    map: &map,
                    defs: &defs,
                    visuals: &visuals,
                    objects: &AtPlayer(player),
                    curve: &curve,
                    daynight_ratio: 1000,
                    player_position: player,
                    yaw,
                    pitch,
                    camera_offset: I16Vec3::ZERO,
                    gravity: 9.81,
                    texture_size: &|_| Some(UVec2::new(16, 128)),
                };
                list.iter().for_each(|p| particles.add(p, &ctx));
                "particle"
            }
            ToClient::AddParticleSpawner(s) => {
                particles.add_spawner(&s);
                "particle spawner"
            }
            ToClient::DeleteParticleSpawner { id } => {
                particles.delete_spawner(id);
                "end of a particle spawner"
            }
            ToClient::MinimapModes { selected, modes } => {
                let modes = modes.into_iter().map(|m| MinimapMode {
                    kind: MinimapKind::from_wire(m.kind).unwrap_or_default(),
                    label: m.label,
                    size: m.size,
                    texture: m.texture,
                    scale: m.scale,
                });
                minimap.set_modes(modes, selected as usize);
                "minimap modes"
            }
            _ => continue,
        };
        *seen.entry(what).or_default() += 1;
        if what != "map block" {
            let place = (player, yaw, pitch, time_of_day, ratio);
            frame(&mut air, &mut particles, &map, &defs, &visuals, place);
        }
    }
    // A whole day, with the spawners that are still there.
    for i in 0..1200 {
        let place = (player, yaw, pitch, i as f32 / 1200.0, ratio);
        frame(&mut air, &mut particles, &map, &defs, &visuals, place);
    }

    assert!(LightingUniforms::new(&lighting, 0.0).exposure.iter().all(|v| v.is_finite()));
    minimap.set_modes(
        [MinimapMode { kind: MinimapKind::Surface, size: 256, ..Default::default() }],
        0,
    );
    minimap.set_player(player, yaw);
    let none = &mut |_: &str| -> Option<Image> { None };
    assert!(minimap.update(&defs, &visuals, none));
    let colors: std::collections::HashSet<_> = minimap.image().chunks(4).collect();
    println!("{} map blocks, {} nodes", map.len(), defs.len());
    println!("packets: {seen:#?}");
    println!("spawners left: {}, most particles drawn: {most}", particles.spawner_count());
    println!("textures, by frames drawn: {textures:#?}");
    println!("colours on the minimap: {}", colors.len());
    if seen.contains_key("particle spawner") {
        assert!(most > 0, "spawners without particles");
    }
}

#[test]
fn recorded_servers() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut files: Vec<_> = [37, 39, 41, 46, 50, 53]
        .iter()
        .map(|p| (format!("{root}/crates/ruanti-proto/tests/data/protocol{p}.bin"), true))
        .collect();
    for name in [
        "rec-514/rec/mcl514-max50",
        "rec-514/rec/mcl514-max53",
        "proto/mcl/m39",
        "proto/mcl/m41",
        "proto/mcl/m46",
        "proto/mcl/m53",
    ] {
        files.push((format!("{root}/.run/{name}.bin"), false));
    }
    for (file, required) in files {
        println!("--- {file}");
        match std::fs::read(&file) {
            // The small ones are packed with zlib.
            Ok(data) if data[0] == 0x78 => {
                replay(&miniz_oxide::inflate::decompress_to_vec_zlib(&data).unwrap())
            }
            Ok(data) => replay(&data),
            Err(e) => assert!(!required, "{file}: {e}"),
        }
    }
}
