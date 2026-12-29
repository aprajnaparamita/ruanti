//! Compares what a real 5.17.0 server sent with what `tests/game` told it to send. The client
//! offered at most the protocol version in the file name, and serialization version 28 below
//! protocol 40. Each expected value here is one written in `tests/game/mods/proto/init.lua`.
//!
//! To record again, start a server with that game, `enable_mod_channels = true` and
//! `remote_media = http://127.0.0.1:1/media/`, and run `examples/capture.rs` for each version.
//! The recordings here are packed with zlib to save space.
mod common;
use common::Recording;
use glam::{I16Vec2, I16Vec3, Vec2, Vec3};
use ruanti_proto::*;
use ruanti_types::*;

const VERSIONS: [u16; 6] = [37, 39, 41, 46, 50, 53];

fn each(check: impl Fn(&Recording)) {
    for v in VERSIONS {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
        let r = Recording::load(&folder.join(format!("protocol{v}.bin")));
        assert_eq!(r.protocol, v);
        println!("protocol {v}");
        check(&r);
    }
}

macro_rules! all {
    ($r:expr, $p:pat => $e:expr) => {
        $r.all(|p| if let $p = p { Some($e) } else { None })
    };
}
/// The only packet of its kind.
macro_rules! only {
    ($r:expr, $p:pat => $e:expr) => {{
        let mut found = all!($r, $p => $e);
        assert_eq!(found.len(), 1);
        found.remove(0)
    }};
}

const fn hex(rgb: u32) -> Color {
    Color(0xFF00_0000 | rgb)
}
fn v3(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}
fn v2(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y)
}
fn sound(name: &str, gain: f32) -> SoundSpec {
    SoundSpec { name: name.into(), gain, ..Default::default() }
}
fn range<T>(min: T, max: T, bias: f32) -> Range<T> {
    Range { min, max, bias }
}
/// Boxes are given in nodes and sent in BS space.
fn bs_box(v: [f32; 6]) -> Aabb {
    let v = v.map(|v| v * 10.0);
    Aabb { min: v3(v[0], v[1], v[2]), max: v3(v[3], v[4], v[5]) }
}

#[test]
fn node_defs() {
    each(|r| {
        let defs = only!(r, ToClient::NodeDefs(d) => d);
        let d = defs.get(defs.id("proto:full").unwrap());
        assert_eq!((d.groups["cracky"], d.groups["neg"]), (3, -5));
        assert_eq!(
            (d.drawtype, d.mesh.as_str(), d.visual_scale),
            (DrawType::Mesh, "proto.obj", 1.5)
        );
        let t = &d.tiles[0];
        assert_eq!((t.name.as_str(), t.backface_culling, t.scale), ("a.png", false, 4));
        assert_eq!((t.align_style, t.color), (AlignStyle::World, Some(hex(0x102030))));
        assert_eq!((t.tileable_horizontal, t.tileable_vertical), (true, false));
        let vertical = TileAnimation::VerticalFrames { aspect_w: 16, aspect_h: 8, length: 2.5 };
        assert_eq!(d.tiles[1].animation, vertical);
        assert_eq!((d.tiles[1].color, d.tiles[1].align_style), (None, AlignStyle::Node));
        let sheet = TileAnimation::Sheet2d { frames_w: 3, frames_h: 4, frame_length: 0.25 };
        assert_eq!((d.tiles[2].animation, &d.tiles[5].name[..]), (sheet, "c.png"));
        assert_eq!((&d.overlay_tiles[0].name[..], &d.overlay_tiles[1].name[..]), ("", "over.png"));
        assert_eq!(d.special_tiles[0].name, "special.png");
        assert_eq!(
            (d.alpha, d.color, &d.palette_name[..]),
            (AlphaMode::Blend, hex(0xAABBCC), "pal.png")
        );
        assert_eq!((d.param_type, d.param_type_2), (ParamType::Light, ParamType2::ColoredFaceDir));
        // Top and left. The server sends the faces of the neighbour, which are opposite.
        assert_eq!((d.waving, d.connect_sides), (2, 2 | 32));
        assert_eq!(
            (d.post_effect_color, d.post_effect_color_shaded),
            (Color::argb(64, 1, 2, 3), true)
        );
        assert_eq!((d.leveled, d.leveled_max, d.light_source), (7, 99, 9));
        assert!(d.light_propagates && d.sunlight_propagates && d.climbable && d.buildable_to);
        assert!(d.rightclickable && d.floodable && d.liquid_move_physics);
        assert!(!d.is_ground_content && !d.walkable && !d.diggable);
        assert_eq!(d.pointable, PointabilityType::Blocking);
        assert_eq!((d.damage_per_second, d.move_resistance, d.drowning), (4, 3, 2));
        let fixed = [[-0.5, -0.5, -0.5, 0.5, 0.0, 0.5], [-0.25, 0.0, -0.25, 0.25, 0.5, 0.25]];
        assert_eq!(d.node_box, NodeBox::Fixed(fixed.map(bs_box).to_vec()));
        let walls = NodeBox::WallMounted {
            top: bs_box([-0.5, 0.25, -0.5, 0.5, 0.5, 0.5]),
            bottom: bs_box([-0.5, -0.5, -0.5, 0.5, -0.25, 0.5]),
            side: bs_box([-0.5, -0.5, -0.5, -0.25, 0.5, 0.5]),
        };
        assert_eq!(d.selection_box, walls);
        let whole = bs_box([-0.5, -0.5, -0.5, 0.5, 0.5, 0.5]);
        assert_eq!(d.collision_box, NodeBox::Leveled(vec![whole]));
        assert_eq!(d.sound_footstep, SoundSpec { pitch: 1.25, fade: 0.75, ..sound("step", 0.5) });
        assert_eq!((&d.sound_dig, &d.sound_dug), (&sound("digsound", 1.0), &sound("dug", 0.25)));
        assert_eq!(d.node_dig_prediction, "proto:source");

        let d = defs.get(defs.id("proto:connected").unwrap());
        assert_eq!(d.alpha, AlphaMode::Clip);
        let mut connects = d.connects_to.clone();
        connects.sort();
        let mut expect =
            ["proto:full", "proto:source", "proto:flowing"].map(|n| defs.id(n).unwrap());
        expect.sort();
        assert_eq!(connects, expect);
        let side = |n: f32| vec![bs_box([-n / 16.0, 0.0, 0.0, n / 16.0, 0.5, 0.5])];
        let NodeBox::Connected { fixed, boxes } = &d.node_box else { panic!() };
        assert_eq!(*fixed, side(1.0));
        assert_eq!(boxes.connect, [2.0, 3.0, 4.0, 5.0, 6.0, 7.0].map(side));
        assert_eq!(boxes.disconnected, [8.0, 9.0, 10.0, 11.0, 12.0, 13.0].map(side));
        assert_eq!(boxes.disconnected_all, side(14.0));
        assert_eq!(boxes.disconnected_sides, [side(15.0), side(16.0)].concat());

        let (source, flowing) =
            (defs.id("proto:source").unwrap(), defs.id("proto:flowing").unwrap());
        for (id, kind) in [(source, LiquidType::Source), (flowing, LiquidType::Flowing)] {
            let d = defs.get(id);
            assert_eq!((d.liquid_type, d.liquid_viscosity, d.liquid_range), (kind, 5, 3));
            assert_eq!(d.liquid_alternative_source_id, source);
            assert_eq!(d.liquid_alternative_flowing_id, flowing);
            assert!(!d.liquid_renewable && d.liquid_move_physics);
        }
    });
}

#[test]
fn item_defs() {
    each(|r| {
        let defs = only!(r, ToClient::ItemDefs(d) => d);
        let d = &defs.items["proto:full"];
        assert_eq!((d.kind, d.stack_max, d.range), (ItemType::Node, 42, 7.5));
        assert_eq!((&d.description[..], &d.short_description[..]), ("Full\nnode", "Full"));
        assert_eq!(
            (&d.inventory_image.name[..], &d.wield_image.name[..]),
            ("inv.png", "wield.png")
        );
        let overlays = (&d.inventory_overlay.name[..], &d.wield_overlay.name[..]);
        assert_eq!(overlays, ("invover.png", "wieldover.png"));
        assert_eq!((d.wield_scale, d.color), (v3(1.0, 2.0, 0.5), hex(0xAABBCC)));
        assert_eq!((&d.palette_image[..], d.place_param2), ("pal.png", Some(11)));
        assert_eq!((d.liquids_pointable, &d.node_placement_prediction[..]), (true, "air"));
        assert_eq!((d.groups["cracky"], d.groups["neg"]), (3, -5));
        assert_eq!(
            (&d.sound_place, &d.sound_place_failed),
            (&sound("place", 0.125), &sound("placefailed", 1.0))
        );

        let d = &defs.items["proto:tool"];
        assert_eq!((d.kind, d.usable, d.stack_max), (ItemType::Tool, true, 1));
        let mut c = d.tool_capabilities.clone().unwrap();
        // Sent in no particular order.
        c.group_caps.get_mut("cracky").unwrap().times.sort_by_key(|t| t.0);
        let punch_attack_uses = if r.protocol >= 38 { 77 } else { 0 };
        assert_eq!((c.full_punch_interval, c.max_drop_level), (1.5, 2));
        assert_eq!(c.punch_attack_uses, punch_attack_uses);
        let cracky = ToolGroupCap { times: vec![(1, 4.0), (3, 1.25)], maxlevel: 3, uses: 30 };
        assert_eq!((&c.group_caps["cracky"], c.damage_groups["fleshy"]), (&cracky, 6));
        let p = d.pointabilities.as_ref().unwrap();
        assert_eq!(p.nodes["proto:full"], PointabilityType::Pointable);
        assert_eq!(p.node_groups["cracky"], PointabilityType::Blocking);
        assert_eq!(p.objects["proto:entity"], PointabilityType::Not);
        assert_eq!(p.object_groups["fleshy"], PointabilityType::Pointable);
        let w = d.wear_bar.as_ref().unwrap();
        assert_eq!(w.blend, WearBlend::Linear);
        assert_eq!(w.stops, [(0.0, hex(0xFF0000)), (0.5, Color::argb(0x80, 0, 255, 0))]);
        assert_eq!(d.touch.nothing, TouchMode::LongDigShortPlace);
        assert_eq!(d.touch.node, TouchMode::ShortDigLongPlace);
        assert_eq!(d.touch.object, TouchMode::User);
        assert_eq!((&d.sound_use, &d.sound_use_air), (&sound("use", 0.5), &sound("useair", 1.0)));

        assert_eq!(defs.aliases["proto:old"], "proto:tool");
        let anim = &defs.items["proto:animated"].inventory_image;
        if r.protocol >= 51 {
            let expect = TileAnimation::VerticalFrames { aspect_w: 1, aspect_h: 2, length: 3.0 };
            assert_eq!((&anim.name[..], anim.animation), ("anim.png", expect));
        } else {
            assert!(anim.name.contains("anim.png"));
        }
        assert!(["", "unknown", "air", "ignore"].iter().all(|n| defs.items.contains_key(*n)));
    });
}

#[test]
fn hud() {
    each(|r| {
        let hud = all!(r, ToClient::HudAdd { element, .. } => element);
        let hud = hud.iter().find(|e| e.name == "hud").unwrap();
        let expect = HudElement {
            kind: HudKind::Image,
            pos: v2(0.25, 0.75),
            name: "hud".into(),
            scale: v2(2.0, 3.0),
            text: "hud.png".into(),
            number: 0x123456,
            item: 7,
            dir: 2,
            align: v2(-1.0, 1.0),
            offset: v2(10.0, -20.0),
            world_pos: v3(1.0, 2.0, 3.0),
            size: v2(30.0, 40.0),
            z_index: -100,
            text2: "text2".into(),
            style: 5,
            hideable: false,
        };
        assert_eq!(**hud, expect);
        let changes = all!(r, ToClient::HudChange { change, .. } => change);
        let expect = [
            HudChange::Pos(v2(0.5, 0.125)),
            HudChange::Name("new".into()),
            HudChange::Scale(v2(4.0, 5.0)),
            HudChange::Text("t".into()),
            HudChange::Number(99),
            HudChange::Item(98),
            HudChange::Dir(1),
            HudChange::Align(v2(1.0, 0.0)),
            HudChange::Offset(v2(1.0, 2.0)),
            HudChange::WorldPos(v3(4.0, 5.0, 6.0)),
            HudChange::Size(v2(7.0, 8.0)),
            HudChange::ZIndex(-7),
            HudChange::Text2("u".into()),
            HudChange::Style(3),
            HudChange::Hideable(true),
        ];
        assert_eq!(changes[..15], expect);
        assert_eq!(
            only!(r, ToClient::HudSetFlags { flags, mask } => (flags, mask)),
            (hud_flags::CROSSHAIR, hud_flags::CROSSHAIR | hud_flags::MINIMAP)
        );
        let params = all!(r, ToClient::HudSetParam(p) => p);
        assert!(params.contains(&HudParam::HotbarItemCount(9)));
        assert!(params.contains(&HudParam::HotbarImage("bar.png".into())));
        assert!(params.contains(&HudParam::HotbarSelectedImage("sel.png".into())));
    });
}

#[test]
fn sky_and_light() {
    each(|r| {
        let skies =
            all!(r, ToClient::SetSky { sky, legacy_show_bodies } => (sky, legacy_show_bodies));
        assert_eq!(skies.len(), 2);
        let (a, b) = (&skies[0].0, &skies[1].0);
        assert_eq!((&a.kind[..], a.bgcolor, a.clouds), ("regular", hex(0x0A0B0C), false));
        assert_eq!(&b.kind, "skybox");
        assert_eq!(b.textures, ["1.png", "2.png", "3.png", "4.png", "5.png", "6.png"]);
        if r.protocol < 39 {
            assert_eq!((skies[0].1, skies[1].1), (Some(true), Some(false)));
        } else {
            assert_eq!(skies[0].1, None);
            let colors = SkyColors {
                day_sky: hex(1),
                day_horizon: hex(2),
                dawn_sky: hex(3),
                dawn_horizon: hex(4),
                night_sky: hex(5),
                night_horizon: hex(6),
                indoors: hex(7),
            };
            assert_eq!(a.colors, colors);
            assert_eq!(
                (a.fog_sun_tint, a.fog_moon_tint, &a.fog_tint_type[..]),
                (hex(8), hex(9), "custom")
            );
            assert_eq!((a.body_orbit_tilt, b.body_orbit_tilt), (Some(-30.0), Some(0.0)));
            assert_eq!((a.fog_distance, a.fog_start, a.fog_color), (88, 0.5, Color(0x0401_0203)));
            assert_eq!((a.auto_dim_skybox, b.auto_dim_skybox), (true, false));

            let sun = only!(r, ToClient::SetSun(s) => s);
            assert_eq!((sun.visible, sun.sunrise_visible, sun.scale), (false, false, 2.0));
            let names = (&sun.texture[..], &sun.tonemap[..], &sun.sunrise[..]);
            assert_eq!(names, ("sun.png", "suntone.png", "rise.png"));
            let moon = only!(r, ToClient::SetMoon(s) => s);
            assert_eq!((moon.visible, moon.scale), (false, 3.0));
            assert_eq!((&moon.texture[..], &moon.tonemap[..]), ("moon.png", "moontone.png"));
            let s = only!(r, ToClient::SetStars(s) => s);
            assert_eq!((s.visible, s.count, s.color), (false, 500, Color(0x0D0A_0B0C)));
            assert_eq!((s.scale, s.day_opacity, s.seed), (0.5, 0.25, 1234567));
        }
        let c = only!(r, ToClient::CloudParams(c) => c);
        assert_eq!((c.density, c.height, c.thickness, c.speed), (0.25, 150.0, 8.0, v2(1.0, -2.0)));
        let colors = (c.color_bright, c.color_ambient, c.color_shadow);
        assert_eq!(colors, (Color(0x0401_0203), hex(0x050607), hex(0x080909)));

        let expect = Lighting {
            shadow_intensity: 0.25,
            saturation: 0.5,
            luminance_min: -4.0,
            luminance_max: -2.0,
            exposure_correction: 1.5,
            speed_dark_bright: 2.0,
            speed_bright_dark: 3.0,
            center_weight_power: 4.0,
            volumetric_light_strength: 0.125,
            shadow_tint: hex(0x0A0B0C),
            bloom_intensity: 0.75,
            bloom_strength_factor: 2.0,
            bloom_radius: 3.0,
            shadow_direction: Vec3::Y,
        };
        assert_eq!(only!(r, ToClient::SetLighting(l) => l), expect);
        let ratio = all!(r, ToClient::OverrideDayNightRatio(o) => o);
        assert!((ratio[0].unwrap() - 0.5).abs() < 1e-4 && ratio[1].is_none());
    });
}

#[test]
fn player() {
    each(|r| {
        let ranges = [v2(0.0, 79.0), v2(168.0, 187.0), v2(189.0, 198.0), v2(200.0, 219.0)];
        let animations =
            only!(r, ToClient::LocalPlayerAnimations { ranges, speed } => (ranges, speed));
        assert_eq!(animations, (ranges, 30.0));
        // The server limits the offsets of the third person cameras to 5 along Z.
        let eye = only!(r, ToClient::EyeOffset { first, third, third_front } => (first, third, third_front));
        assert_eq!(eye, (v3(1.0, 2.0, 3.0), v3(4.0, 5.0, 5.0), v3(-1.0, 7.0, 5.0)));
        let fov = only!(r, ToClient::Fov { fov, is_multiplier, transition_time } => (fov, is_multiplier, transition_time));
        assert_eq!(fov, (1.5, true, 0.25));
        assert_eq!(only!(r, ToClient::Camera(m) => m), CameraMode::Third);
        let (selected, modes) =
            only!(r, ToClient::MinimapModes { selected, modes } => (selected, modes));
        assert_eq!((selected, modes.len(), modes[0].kind, modes[1].size), (1, 3, 0, 256));
        let texture = MinimapMode {
            kind: 3,
            label: "Map".into(),
            size: 100,
            texture: "map.png".into(),
            scale: 4,
        };
        assert_eq!(modes[2], texture);
        assert_eq!(only!(r, ToClient::FormspecPrepend(p) => p), "prepend[]");
        assert_eq!(all!(r, ToClient::InventoryFormspec(p) => p)[1], "size[8,9]");
        let form = only!(r, ToClient::ShowFormspec { formspec, name } => (formspec, name));
        assert_eq!(form, ("size[1,2]".into(), "proto:form".into()));
        let hp = all!(r, ToClient::Hp { hp, .. } => hp);
        assert_eq!(hp, [20, 17, 14]);
        assert_eq!(all!(r, ToClient::Breath(b) => b)[1], 6);
        assert_eq!(only!(r, ToClient::PlayerSpeed { added } => added), v3(5.0, 0.0, 0.0));
        let moved =
            all!(r, ToClient::MovePlayer { position, pitch, yaw } => (position, pitch, yaw));
        assert_eq!(moved[0], (v3(0.0, 100.0, 0.0), 0.0, 0.0));
        let relative = all!(r, ToClient::MovePlayerRel { added } => added);
        match r.protocol {
            // Servers send the new position instead.
            ..44 => assert_eq!((relative, moved.len()), (vec![], 3)),
            _ => assert_eq!(relative, [v3(0.0, 5.0, 0.0)]),
        }
        let privileges = only!(r, ToClient::Privileges(p) => p);
        assert_eq!(
            privileges,
            ["fast", "fly", "give", "interact", "noclip", "settime", "shout", "teleport"]
        );
        let m = only!(r, ToClient::Movement(m) => m);
        assert_eq!((m.speed_walk, m.speed_crouch, m.speed_jump, m.gravity), (4.0, 1.35, 6.5, 9.81));
        assert_eq!((m.acceleration_default, m.acceleration_air, m.liquid_sink), (3.0, 2.0, 10.0));
        let csm = only!(r, ToClient::CsmRestrictions { flags, node_range } => (flags, node_range));
        assert_eq!(csm, (62, 0));
    });
}

#[test]
fn sounds() {
    each(|r| {
        let sounds = all!(r, ToClient::PlaySound(s) => s);
        let a = &sounds[0];
        let spec = SoundSpec {
            name: "snd".into(),
            gain: 0.25,
            pitch: 1.5,
            fade: 0.25,
            start_time: 0.75,
            looped: true,
        };
        assert_eq!(
            (&a.spec, a.location, a.position),
            (&spec, SoundLocation::Position, v3(10.0, 20.0, 30.0))
        );
        assert!(!a.ephemeral);
        let b = &sounds[1];
        assert_eq!(
            (&b.spec, b.location, b.ephemeral),
            (&sound("once", 1.0), SoundLocation::Local, true)
        );
        assert_eq!(
            only!(r, ToClient::FadeSound { id, step, gain } => (id, step, gain)),
            (a.id, 0.5, 0.125)
        );
        assert_eq!(only!(r, ToClient::StopSound { id } => id), a.id);
    });
}

#[test]
fn particles() {
    each(|r| {
        let p = only!(r, ToClient::SpawnParticles(p) => p);
        assert_eq!(p.len(), 1);
        let p = &p[0];
        assert_eq!(
            (p.pos, p.vel, p.acc),
            (v3(1.0, 2.0, 3.0), v3(4.0, 5.0, 6.0), v3(7.0, 8.0, 9.0))
        );
        assert_eq!((p.expiration_time, p.size, p.drag), (2.5, 3.0, v3(0.25, 0.5, 0.75)));
        assert_eq!(p.jitter, range(v3(-1.0, -2.0, -3.0), v3(1.0, 2.0, 3.0), 0.5));
        assert_eq!(p.bounce, range(0.25, 0.5, 1.0));
        let c = &p.common;
        assert!(c.collision_detection && c.collision_removal && c.object_collision && c.vertical);
        let node = only!(r, ToClient::NodeDefs(d) => d.id("proto:full").unwrap());
        assert_eq!((c.glow, c.node), (5, Some((node, 3, 2))));
        let t = &c.texture;
        assert_eq!(
            (&t.name[..], t.blend, t.alpha, t.scale),
            ("p.png", ParticleBlend::Add, Tween::constant(0.5), Tween::constant(Vec2::splat(2.0)))
        );
        assert_eq!(
            t.animation,
            TileAnimation::VerticalFrames { aspect_w: 16, aspect_h: 16, length: 1.0 }
        );

        let spawners = all!(r, ToClient::AddParticleSpawner(p) => p);
        assert_eq!(spawners.len(), 2);
        let p = &spawners[0];
        assert_eq!((p.amount, p.time, p.common.collision_detection), (50, 4.0, true));
        let still = |a, b| Tween::constant(range(a, b, 0.0));
        assert_eq!(p.pos, still(v3(1.0, 2.0, 3.0), v3(4.0, 5.0, 6.0)));
        assert_eq!(p.vel, still(v3(0.0, 1.0, 0.0), v3(0.0, 2.0, 0.0)));
        assert_eq!(p.acc, still(v3(0.0, -1.0, 0.0), v3(0.0, -2.0, 0.0)));
        assert_eq!(p.exptime, Tween::constant(range(1.0, 2.0, 0.0)));
        assert_eq!(p.size, Tween::constant(range(3.0, 4.0, 0.0)));
        assert_eq!((&p.common.texture.name[..], p.attractor), ("old.png", AttractorKind::None));

        let p = &spawners[1];
        assert_eq!((p.amount, p.time), (60, 0.0));
        assert_eq!(p.pos, Tween::constant(range(Vec3::ONE, Vec3::splat(2.0), 0.5)));
        let start = range(Vec3::X, Vec3::X, 0.0);
        let end = range(Vec3::X * 2.0, Vec3::X * 3.0, 0.0);
        let expect = if r.protocol >= 42 {
            Tween { style: TweenStyle::Pulse, reps: 3, beginning: 0.5, start, end }
        } else {
            // The older form has no room for the way a value changes.
            Tween { start, end, ..Tween::constant(start) }
        };
        assert_eq!(p.vel, expect);
        assert_eq!((p.exptime.start, p.size.start), (range(3.0, 3.0, 0.0), range(1.0, 2.0, 0.0)));
        assert_eq!(p.drag, still(v3(1.0, 2.0, 3.0), v3(1.0, 2.0, 3.0)));
        assert_eq!(p.jitter, still(Vec3::splat(0.5), Vec3::splat(0.5)));
        assert_eq!(p.radius, still(Vec3::ONE, Vec3::splat(2.0)));
        assert_eq!(p.bounce, Tween::constant(range(0.5, 0.5, 0.0)));
        assert_eq!((p.attractor, p.attractor_kill), (AttractorKind::Line, false));
        assert_eq!(p.attract, Tween::constant(range(1.0, 2.0, 0.0)));
        assert_eq!(p.attractor_origin, Tween::constant(v3(7.0, 8.0, 9.0)));
        assert_eq!(p.attractor_direction, Tween::constant(Vec3::Y));
        let t = &p.common.texture;
        assert_eq!((&t.name[..], t.blend), ("new.png", ParticleBlend::Screen));
        assert_eq!((t.alpha.start, t.alpha.end), (1.0, 0.0));
        let own = TileAnimation::Sheet2d { frames_w: 2, frames_h: 3, frame_length: 0.5 };
        assert_eq!(t.animation, own);
        assert_eq!(p.texpool.len(), 2);
        assert_eq!(p.texpool[0].name, "pool1.png");
        let t = &p.texpool[1];
        assert_eq!(
            (&t.name[..], t.blend, t.scale.start),
            ("pool2.png", ParticleBlend::Sub, Vec2::splat(3.0))
        );
        assert_eq!(
            t.animation,
            TileAnimation::VerticalFrames { aspect_w: 4, aspect_h: 5, length: 6.0 }
        );
        assert_eq!(only!(r, ToClient::DeleteParticleSpawner { id } => id), p.id);
    });
}

#[test]
fn inventories() {
    each(|r| {
        let mut inv = Inventory::default();
        let updates = all!(r, ToClient::Inventory { update, .. } => update);
        for update in updates.into_iter().take(2) {
            update.apply(&mut inv, None);
        }
        let main = inv.list("main").unwrap();
        assert_eq!((main.width, main.items.len()), (3, 9));
        assert_eq!((&main.items[0].name[..], main.items[0].count), ("proto:full", 5));
        let tool = &main.items[8];
        assert_eq!((&tool.name[..], tool.count, tool.wear), ("proto:tool", 1, 1234));
        assert_eq!(tool.meta["description"], "Ünïcode \"quoted\"\nline".as_bytes());
        let caps = tool_capabilities_override(tool).unwrap();
        assert_eq!((caps.full_punch_interval, caps.max_drop_level), (0.5, 1));
        let snappy = ToolGroupCap { times: vec![(2, 0.75)], maxlevel: 2, uses: 5 };
        assert_eq!((&caps.group_caps["snappy"], caps.damage_groups["fleshy"]), (&snappy, 9));
        let wear = wear_bar_override(tool).unwrap();
        assert_eq!(
            (wear.blend, &wear.stops[..]),
            (WearBlend::Constant, &[(0.25, hex(0x0000FF))][..])
        );
        assert_eq!(inv.list("craft").unwrap().items.len(), 9);

        let detached = all!(r, ToClient::DetachedInventory { name, update } => (name, update));
        let d = detached.iter().find(|d| d.0 == "proto_det").unwrap();
        let d = d.1.clone().unwrap().into_inventory();
        assert_eq!(
            (&d.lists[0].items[1].name[..], d.lists[0].items[1].count),
            ("proto:animated", 3)
        );
        assert!(detached.iter().any(|d| d.0 == "proto_gone" && d.1.is_some()));
        assert!(detached.iter().any(|d| d.0 == "proto_gone" && d.1.is_none()));
    });
}

#[test]
fn map() {
    each(|r| {
        let defs = only!(r, ToClient::NodeDefs(d) => d);
        let pos = I16Vec3::new(3, 5, -2);
        let full = defs.id("proto:full").unwrap();
        let connected = defs.id("proto:connected").unwrap();
        let changed = I16Vec3::new(5, 6, -3);
        let nodes = all!(r, ToClient::AddNode { pos, node, keep_metadata }
            => (pos, node.content, node.param2, keep_metadata));
        assert!(nodes.contains(&(changed, full, 35, false)), "{nodes:?}");
        assert!(nodes.contains(&(changed, connected, 0, true)), "{nodes:?}");
        assert!(all!(r, ToClient::RemoveNode { pos } => pos).contains(&changed));
        let blocks = all!(r, ToClient::BlockData { pos, data } => (pos, data));
        assert!(blocks.len() > 10);
        let mut blocks = blocks.iter().map(|(p, d)| (*p, parse_block(d, r.ser_version).unwrap()));
        // Blocks sent before the node was placed do not have it.
        let block = blocks.rfind(|(p, b)| *p == I16Vec3::new(0, 0, -1) && !b.meta.is_empty());
        let (_, block) = block.unwrap();
        // Node (3, 5, -2) is (3, 5, 14) in this block; X varies fastest.
        let node = block.nodes[14 * 256 + 5 * 16 + 3];
        assert_eq!((node.content, node.param2), (full, 34));
        assert_eq!(block.nodes[0], MapNode { content: CONTENT_AIR, param1: 15, param2: 0 });
        // To the server, everything at or below block height 0 is underground.
        assert!(block.generated && block.is_underground);
        let check = |m: &NodeMeta| {
            assert_eq!(m.fields["infotext"], b"changed");
            // Servers keep private fields to themselves.
            assert!(!m.fields.contains_key("secret"));
            let items = &m.inventory.list("box").unwrap().items;
            assert_eq!((items.len(), &items[0].name[..], items[0].count), (2, "proto:animated", 8));
        };
        check(&block.meta[&I16Vec3::new(3, 5, 14)]);
        let changes = all!(r, ToClient::NodeMetaChanged(m) => m);
        check(&changes.last().unwrap()[&pos]);
        assert_eq!(all!(r, ToClient::TimeOfDay { speed, .. } => speed)[0], 72.0);
    });
}

#[test]
fn objects() {
    each(|r| {
        let added: Vec<_> = all!(r, ToClient::Objects { added, .. } => added).concat();
        let entity = added.iter().rfind(|o| o.name == "proto:entity").unwrap();
        assert_eq!((entity.is_player, entity.hp), (false, 12));
        let ObjectMessage::SetProperties { properties: p, minimap_sent } = &entity.messages[0]
        else {
            panic!()
        };
        assert!(*minimap_sent);
        let node = only!(r, ToClient::NodeDefs(d) => d.id("proto:full").unwrap());
        let expect = ObjectProperties {
            textures: vec!["e1.png".into(), "e2.png".into()],
            colors: vec![hex(0x010203), hex(0xFF0000)],
            // Unlike those of nodes, these boxes are in nodes.
            collisionbox: Aabb { min: v3(-0.25, -0.5, -0.25), max: v3(0.25, 0.5, 0.25) },
            selectionbox: Aabb { min: v3(-0.5, -1.0, -0.5), max: v3(0.5, 1.0, 0.5) },
            visual: ObjectVisual::Mesh,
            mesh: "entity.glb".into(),
            damage_texture_modifier: "^[brighten".into(),
            nametag: "Näme".into(),
            infotext: "info".into(),
            wield_item: String::new(),
            visual_size: v3(1.0, 2.0, 3.0),
            nametag_color: Color(0x4411_2233),
            nametag_bgcolor: Some(Color(0x8855_6677)),
            nametag_fontsize: Some(21),
            nametag_scale_z: true,
            spritediv: I16Vec2::new(4, 5),
            initial_sprite_basepos: I16Vec2::new(1, 2),
            stepheight: 6.0,
            automatic_rotate: 0.5,
            automatic_face_movement_dir: true,
            automatic_face_movement_dir_offset: 45.0,
            automatic_face_movement_max_rotation_per_sec: 90.0,
            node: MapNode { content: node, param1: 1, param2: 2 },
            hp_max: 12,
            breath_max: 0,
            glow: -3,
            pointable: PointabilityType::Pointable,
            physical: true,
            collide_with_objects: false,
            rotate_selectionbox: true,
            is_visible: true,
            makes_footstep_sound: true,
            backface_culling: false,
            use_texture_alpha: true,
            shaded: false,
            show_on_minimap: true,
            ..(**p).clone()
        };
        assert_eq!(**p, expect);

        let messages: Vec<_> = all!(r, ToClient::ObjectMessages(m) => m).concat();
        let of = |id| messages.iter().filter(move |m| m.0 == id).map(|m| m.1.clone());
        let bone = ObjectMessage::SetBone {
            bone: "Head".into(),
            position: v3(1.0, 2.0, 3.0),
            rotation: v3(90.0, 0.0, 0.0),
            scale: Vec3::splat(2.0),
            position_interp: 0.25,
            rotation_interp: 0.5,
            scale_interp: 0.75,
            position_absolute: true,
            rotation_absolute: false,
            scale_absolute: false,
        };
        assert!(entity.messages.contains(&bone));
        let armor = [("fleshy".to_owned(), 100), ("immortal".to_owned(), 1)].into();
        assert!(entity.messages.contains(&ObjectMessage::ArmorGroups(armor)));
        assert!(entity.messages.iter().any(|m| matches!(m, ObjectMessage::SetAnimation {
            range, fps: 25.0, blend: 0.5, looped: false, track: TrackId::Number(0), ..
        } if *range == v2(1.0, 20.0))));
        let mine: Vec<_> = of(entity.id).collect();
        assert!(mine.contains(&ObjectMessage::SetTextureMod("^mod.png".into())));
        assert!(mine.contains(&ObjectMessage::SetSprite {
            base: I16Vec2::new(2, 3),
            num_frames: 4,
            frame_length: 0.5,
            select_horiz_by_yaw_pitch: true,
        }));
        assert!(
            mine.contains(&ObjectMessage::SetAnimationSpeed {
                fps: 12.0,
                track: TrackId::Number(0)
            })
        );
        assert!(mine.iter().any(|m| matches!(m, ObjectMessage::UpdatePosition {
            acceleration, interpolate: true, is_end_position: false, ..
        } if *acceleration == v3(0.0, -10.0, 0.0))));
        if r.protocol >= 53 {
            let walk = ObjectMessage::SetAnimation {
                range: v2(2.0, 9.0),
                fps: 1.0,
                blend: 0.5,
                looped: true,
                track: TrackId::Name("walk".into()),
                priority: 4,
                cur_frame: Some(2.0),
            };
            assert!(mine.contains(&walk), "{mine:?}");
            assert!(
                mine.contains(&ObjectMessage::StopAnimation {
                    track: TrackId::Name("walk".into())
                })
            );
        }

        let child = added.iter().rfind(|o| o.name == "proto:child").unwrap();
        assert!(entity.messages.contains(&ObjectMessage::SpawnInfant { child: child.id }));
        let attach = ObjectMessage::AttachTo {
            parent: entity.id,
            bone: "Arm".into(),
            position: v3(1.0, 0.0, 0.0),
            rotation: v3(0.0, 90.0, 0.0),
            force_visible: true,
        };
        assert!(of(child.id).any(|m| m == attach));
        let ObjectMessage::SetProperties { properties: p, .. } = &child.messages[0] else {
            panic!()
        };
        assert_eq!((p.visual, p.nametag_bgcolor), (ObjectVisual::Cube, None));
        let removed: Vec<_> = all!(r, ToClient::Objects { removed, .. } => removed).concat();
        assert!(removed.contains(&child.id));

        let me = added.iter().find(|o| o.is_player).unwrap();
        let physics = PhysicsOverride {
            speed: 1.5,
            jump: 1.25,
            gravity: 0.5,
            sneak: false,
            sneak_glitch: true,
            new_move: false,
            speed_climb: 2.0,
            speed_crouch: 3.0,
            liquid_fluidity: 4.0,
            liquid_fluidity_smooth: 5.0,
            liquid_sink: 6.0,
            acceleration_default: 7.0,
            acceleration_air: 8.0,
            speed_fast: 9.0,
            acceleration_fast: 10.0,
            speed_walk: 11.0,
        };
        assert!(of(me.id).any(|m| m == ObjectMessage::PhysicsOverride(physics)));
        assert!(of(me.id).any(|m| m == ObjectMessage::Punched { hp: 17 }));
    });
}

#[test]
fn media() {
    each(|r| {
        let (files, servers) =
            only!(r, ToClient::AnnounceMedia { files, remote_servers } => (files, remote_servers));
        assert_eq!(servers, ["http://127.0.0.1:1/media/"]);
        let file = files.iter().find(|f| f.name == "proto_a.png").unwrap();
        // From the program sha1sum.
        let sha1 = [
            0x60, 0xe5, 0x49, 0xb2, 0x27, 0xcb, 0xfa, 0xc4, 0xc9, 0x11, 0x8a, 0xf0, 0x66, 0x6a,
            0x28, 0x2c, 0xd4, 0x83, 0x3e, 0x06,
        ];
        assert_eq!(file.sha1, sha1);
        let files: Vec<_> = all!(r, ToClient::Media { files, .. } => files).concat();
        let file = files.iter().find(|f| f.name == "proto_a.png").unwrap();
        assert_eq!(file.data, b"not a real image");
        if r.protocol >= 40 {
            let push = only!(r, ToClient::MediaPush(m) => m);
            assert!(push.name.starts_with("cap") && !push.cached);
            assert!(chat(r).contains(&"media done".into()));
        }
    });
}

fn chat(r: &Recording) -> Vec<String> {
    all!(r, ToClient::Chat(c) => c.message)
}

/// What the server understood of the packets built by `ToServer::build`.
#[test]
fn echoes_of_client_packets() {
    each(|r| {
        let chat = chat(r);
        let has = |s: &str| assert!(chat.iter().any(|c| c == s), "{s} not in {chat:#?}");
        has("héllo 🦀");
        has("chat return \"zażółć 🦀\"");
        has(&format!("info return {{\"de\",{},\"capture\"}}", r.protocol));
        // Position, speed, yaw, pitch, up, jump, sneak, zoom, movement x and y, slot, health.
        // Before protocol 44 the server told us to move, and `capture` always obeys.
        let y = if r.protocol < 44 { "0.5" } else { "10" };
        has(&format!(
            "state return {{{{0,{y},0}},{{0.10000000149011612,-0.25,0}},1.5707963705062866,\
            -0.52359879016876221,true,true,false,true,0.12370198220014572,0.48445621132850647,9,14}}"
        ));
        has("window return {1280,720,1.5,1.25,20,11.25,true}");
        has("inventory return {\"move\",\"main\",1,\"main\",4,2}");
        // The server cuts values off at the first zero byte.
        has("fields return {\"proto:form\",\"1\",\"ü\"}");
        has("punch return {3,5,-2,6}");
        has("use nothing");
        assert!(
            chat.iter()
                .any(|c| c.starts_with("modchannel return {\"proto\",\"cap")
                    && c.ends_with("\"hi\"}"))
        );
        let signals = all!(r, ToClient::ModChannelSignal { channel, signal } => (channel, signal));
        let expect = [ModChannelSignal::JoinOk, ModChannelSignal::LeaveOk];
        assert_eq!(signals, expect.map(|s| ("proto".to_owned(), s)));
        let back =
            only!(r, ToClient::ModChannelMessage { channel, message, .. } => (channel, message));
        assert_eq!(back, ("proto".into(), b"back".to_vec()));
    });
}
