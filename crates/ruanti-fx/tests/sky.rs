//! Sky and clouds against recordings of Luanti's own code, made by tests/reference/sky.cpp.

mod common;

use common::*;
use glam::{I16Vec3, Mat3, Mat4, Vec2};
use ruanti_fx::*;
use ruanti_sim::defaults;
use ruanti_types::{CloudParams, Color, MoonParams, SkyColors, SkyParams, StarParams, SunParams};

struct Media([Vec<Color>; 2]);

impl SkyMedia for Media {
    fn is_known(&self, file: &str) -> bool {
        file.starts_with("tone") || file.starts_with("my")
    }
    fn first_row(&self, file: &str) -> Option<Vec<Color>> {
        match file {
            "tone1.png" => Some(self.0[0].clone()),
            "tone2.png" => Some(self.0[1].clone()),
            _ => None,
        }
    }
}

fn set_from_recording(w: &mut Words, sky: &mut Sky, media: &Media) {
    let set = w.u();
    if set & 1 != 0 {
        let kind = w.u();
        let mut c = || w.c();
        let colors = SkyColors {
            day_sky: c(),
            day_horizon: c(),
            dawn_sky: c(),
            dawn_horizon: c(),
            night_sky: c(),
            night_horizon: c(),
            indoors: c(),
        };
        let (bgcolor, fog_sun_tint, fog_moon_tint) = (w.c(), w.c(), w.c());
        let custom = w.b();
        let has_tilt = w.b();
        let tilt = w.f();
        sky.set_sky(&SkyParams {
            bgcolor,
            kind: ["regular", "regular", "skybox", "plain"][kind as usize].into(),
            textures: vec!["side.png".into(); if kind == 2 { 6 } else { 0 }],
            clouds: true,
            colors,
            fog_sun_tint,
            fog_moon_tint,
            fog_tint_type: if custom { "custom" } else { "default" }.into(),
            body_orbit_tilt: has_tilt.then_some(tilt),
            ..defaults::sky()
        });
    }
    if set & 2 != 0 {
        let (visible, t, m, sunrise_visible, scale) = (w.b(), w.u(), w.u(), w.b(), w.f());
        let params = SunParams {
            visible,
            texture: ["", "sun.png", "mysun.png", "missing.png"][t as usize].into(),
            tonemap: ["", "tone1.png", "missingtone.png"][m as usize].into(),
            sunrise: String::new(),
            sunrise_visible,
            scale,
        };
        sky.set_sun(&params, media);
    }
    if set & 4 != 0 {
        let (visible, t, m, scale) = (w.b(), w.u(), w.u(), w.f());
        let params = MoonParams {
            visible,
            texture: ["", "moon.png", "mymoon.png", "missing.png"][t as usize].into(),
            tonemap: ["", "tone2.png", "missingtone.png"][m as usize].into(),
            scale,
        };
        sky.set_moon(&params, media);
    }
    if set & 8 != 0 {
        sky.set_stars(&StarParams {
            visible: w.b(),
            count: w.u(),
            color: w.c(),
            scale: w.f(),
            day_opacity: w.f(),
            seed: w.u() as u64,
        });
    }
}

fn material_of(kind: u32, name: Option<&str>) -> &'static [&'static str] {
    match kind {
        0 => &["Color"],
        1 => &["Skybox"],
        2 => &["Sunrise"],
        3 => &["Sun"],
        4 => &["Moon"],
        5 => &["Sun", "Moon"],
        k => panic!("kind {k} {name:?}"),
    }
}

#[test]
fn sky_matches_reference() {
    let mut w = Words::open("sky.bin");
    let cases = w.u();
    let media = Media(std::array::from_fn(|_| (0..512).map(|_| w.c()).collect()));
    let mut drawn = 0;
    for case in 0..cases {
        let mut rng = Rng::new(w.u() as u64);
        let settings = SkySettings { directional_colored_fog: w.b(), ..Default::default() };
        let mut sky = Sky::new(settings, &mut rng);
        set_from_recording(&mut w, &mut sky, &media);
        for step in 0..12 {
            let what = format!("case {case} step {step}");
            let input = SkyInput {
                time_of_day: w.f(),
                time_brightness: w.f(),
                direct_brightness: w.f(),
                sunlight_seen: w.b(),
                front_view: w.b(),
                yaw: w.f(),
                pitch: w.f(),
            };
            for _ in 0..w.u() {
                sky.update(&input);
            }
            sky.build_mesh();
            near(sky.brightness(), w.f(), 1e-6, &what);
            assert_eq!(sky.background_color(), w.c(), "{what} background");
            assert_eq!(sky.sky_color(), w.c(), "{what} sky");
            for v in sky.cloud_color().to_array() {
                near(v, w.f(), 1e-6, &what);
            }
            assert_eq!(sky.clouds_visible(), w.b(), "{what} clouds");
            near3(sky.sun_direction(), w.v3(), 2e-6, &what);
            near3(sky.moon_direction(), w.v3(), 2e-6, &what);

            let draws = w.u();
            let mut ours = sky.layers().iter().flat_map(|l| {
                let star = l.material == SkyMaterial::Stars;
                let quads = if star { 0..1 } else { l.quads.clone() };
                quads.map(|q| (l.material, q))
            });
            for _ in 0..draws {
                let kind = w.u();
                let mut next = ours.next();
                if kind == 9 {
                    let color = w.c();
                    let world = Mat4::from_cols_array(&std::array::from_fn(|_| w.f()));
                    let count = w.u();
                    if next.is_some_and(|n| n.0 != SkyMaterial::Stars) || next.is_none() {
                        panic!("{what}: stars missing, {next:?}");
                    }
                    assert_eq!(sky.star_color(), Some(color), "{what}");
                    // The recorded matrix also moves everything 1500.5 units away.
                    let turn = sky.star_rotation() * 1500.5;
                    assert!(turn.abs_diff_eq(Mat3::from_mat4(world), 1e-3), "{what}: {turn} {world}");
                    if count > 0 {
                        assert_eq!(sky.star_vertices().len(), count as usize);
                        for v in sky.star_vertices() {
                            near3(v.position(), w.v3(), 2e-6, &what);
                        }
                    }
                    continue;
                }
                let theirs: [FxVertex; 4] = std::array::from_fn(|_| w.vert());
                let Some((material, quad)) = next.take() else { panic!("{what}: too few") };
                let name = format!("{material:?}");
                let expected = material_of(kind, None);
                assert!(expected.iter().any(|e| name.starts_with(e)), "{what}: {name} {expected:?}");
                let at = quad as usize * 4;
                for (a, b) in sky.vertices()[at..at + 4].iter().zip(&theirs) {
                    same_vertex(a, b, 2e-6, &what);
                    drawn += 1;
                }
            }
            assert!(ours.next().is_none(), "{what}: too many");
        }
    }
    assert!(w.is_done());
    assert!(drawn > 10_000, "{drawn}");
}

#[test]
fn clouds_match_reference() {
    let mut w = Words::open("clouds.bin");
    let (mut inside, mut meshes) = (0, 0);
    for case in 0..w.u() {
        let settings =
            CloudSettings { enable_3d_clouds: w.b(), soft_clouds: w.b(), cloud_radius: w.u() as u16 };
        let mut clouds = Clouds::new(settings, w.u());
        if w.b() {
            clouds.set_params(&CloudParams {
                density: w.f(),
                color_bright: w.c(),
                color_ambient: w.c(),
                color_shadow: w.c(),
                height: w.f(),
                thickness: w.f(),
                speed: Vec2::new(w.f(), w.f()),
            });
        }
        for step in 0..6 {
            let what = format!("case {case} step {step}");
            let (dtime, camera) = (w.f(), w.v3());
            let diffuse = ColorF::new(w.f(), w.f(), w.f(), 1.0);
            let offset = I16Vec3::new(w.i() as i16, w.i() as i16, w.i() as i16);
            clouds.step(dtime);
            clouds.update(camera, diffuse);
            let is_inside = w.b();
            assert_eq!(clouds.camera_inside(), is_inside, "{what}");
            inside += is_inside as u32;
            assert_eq!(clouds.color(), w.c(), "{what}");
            clouds.build_mesh();
            let draws = w.u();
            if draws == 0 {
                assert!(clouds.vertices().is_empty(), "{what}");
                continue;
            }
            near3(clouds.translation(offset), w.v3(), 0.0, &what);
            assert_eq!(clouds.fog_range(), (w.f(), w.f()), "{what}");
            assert_eq!(clouds.is_3d(), w.b(), "{what}");
            let _same = w.b();
            assert_eq!(clouds.vertices().len(), w.u() as usize, "{what}");
            meshes += 1;
            let sum = clouds.vertices().iter().fold(2166136261u32, |sum, v| {
                let [x, y, z] = v.pos.map(f32::to_bits);
                let [r, g, b, a] = v.color;
                [x, y, z, Color::argb(a, r, g, b).0].iter().fold(sum, |s, w| (s ^ w).wrapping_mul(16777619))
            });
            let expected = w.u();
            for i in (0..clouds.vertices().len()).step_by(97) {
                let (a, b) = (clouds.vertices()[i], w.vert());
                near3(a.position(), b.position(), 0.0, &what);
                assert_eq!(a.color, b.color, "{what}");
            }
            assert_eq!(sum, expected, "{what}: somewhere between");
        }
    }
    assert!(inside > 10 && meshes > 50, "{inside} {meshes}");
}
