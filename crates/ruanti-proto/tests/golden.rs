//! Bytes worked out by hand from the reference's serializers, for what the recordings cannot
//! show: servers too old to record from, rare packets, and exact bytes of our own packets.
mod common;
use common::Recording;
use glam::{I16Vec3, UVec2, Vec2, Vec3};
use ruanti_proto::*;
use ruanti_types::*;

/// Hex digits, with text in single quotes. Spaces are ignored.
fn bytes(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, part) in s.split('\'').enumerate() {
        if i % 2 == 1 {
            out.extend(part.as_bytes());
        } else {
            let hex: String = part.split_whitespace().collect();
            out.extend(
                (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()),
            );
        }
    }
    out
}

fn parse(command: u16, protocol: u16, s: &str) -> Result<ToClient> {
    ToClient::parse(command, &bytes(s), protocol)
}

fn recording(protocol: u16) -> Recording {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data");
    Recording::load(&std::path::Path::new(folder).join(format!("protocol{protocol}.bin")))
}

/// A recorded packet without its last `cut` bytes, as an older server would have sent it.
fn shortened(protocol: u16, command: u16, cut: usize) -> ToClient {
    let r = recording(protocol);
    let payload = &r.packets.iter().find(|p| p.0 == command).unwrap().1;
    ToClient::parse(command, &payload[..payload.len() - cut], protocol).unwrap()
}

#[test]
fn login() {
    let hello = parse(2, 0, "1D 0000 0032 00000006 0000").unwrap();
    assert_eq!(hello, ToClient::Hello { ser_version: 29, protocol: 50, auth_methods: 6 });
    let accept = parse(3, 50, "000000000000000000000000 0102030405060708 3DCCCCCD 00000002");
    let expect = ToClient::AuthAccept {
        map_seed: 0x0102_0304_0506_0708,
        send_interval: 0.1,
        sudo_auth_methods: 2,
    };
    assert_eq!(accept, Ok(expect));
    assert_eq!(parse(4, 50, ""), Ok(ToClient::AcceptSudoMode));
    assert_eq!(parse(5, 50, ""), Ok(ToClient::DenySudoMode));
    let sb = ToClient::SrpBytesSB { salt: vec![1, 2], b: vec![0, 0xFF, 3] };
    assert_eq!(parse(0x60, 50, "0002 0102 0003 00FF03"), Ok(sb));
}

#[test]
fn access_denied() {
    let denied = |command, s: &str| match parse(command, 50, s) {
        Ok(ToClient::AccessDenied(a)) => (a.code, a.message().to_owned(), a.reconnect),
        other => panic!("{other:?}"),
    };
    assert_eq!(denied(0x0A, "00"), (Some(0), "Invalid password".into(), false));
    assert_eq!(denied(0x0A, "0A 0003 'why' 01"), (Some(10), "why".into(), true));
    assert_eq!(denied(0x0A, "0B 0000 00"), (Some(11), "Server shutting down".into(), false));
    // "Too many users" always allows to try again.
    assert_eq!(denied(0x0A, "06 0000 00"), (Some(6), "Too many users".into(), true));
    assert_eq!(denied(0x0A, "FF").1, "Unknown disconnect reason.");
    assert_eq!(denied(0x35, "0002 0068 0069"), (None, "hi".into(), false));
}

#[test]
fn unknown_commands_are_a_distinct_error() {
    assert_eq!(parse(0x7F, 50, "00"), Err(Error::UnknownCommand(0x7F)));
    assert_eq!(parse(0x33, 50, "00"), Err(Error::Truncated));
}

#[test]
fn chat_kinds() {
    // A crab outside of quotes, as the surrogate pair D83E DD80.
    let p = parse(0x2F, 50, "01 01 0001 0061 0003 D83E DD80 0021 0000000000000005");
    let expect = ChatMessage {
        kind: ChatKind::Normal,
        sender: "a".into(),
        message: "🦀!".into(),
        timestamp: 5,
    };
    assert_eq!(p, Ok(ToClient::Chat(expect)));
    assert!(parse(0x2F, 50, "02 01 0000 0000 0000000000000005").is_err());
    assert!(parse(0x2F, 50, "01 04 0000 0000 0000000000000005").is_err());
}

#[test]
fn small_packets() {
    let names = vec!["a".to_owned(), "bc".to_owned()];
    let p = parse(0x56, 50, "02 0002 0001 'a' 0002 'bc'");
    assert_eq!(p, Ok(ToClient::PlayerList { kind: PlayerListKind::Remove, names }));
    // An older server without an effect flag, and one that turns the effect off.
    assert_eq!(parse(0x33, 37, "0005"), Ok(ToClient::Hp { hp: 5, damage_effect: true }));
    assert_eq!(parse(0x33, 50, "0005 00"), Ok(ToClient::Hp { hp: 5, damage_effect: false }));
    let fov = ToClient::Fov { fov: 1.0, is_multiplier: false, transition_time: 0.0 };
    assert_eq!(parse(0x36, 37, "3F800000 00"), Ok(fov));
    assert_eq!(parse(0x37, 50, "00 000000000000000000000000"), Ok(ToClient::DeathScreen));
    assert_eq!(
        parse(0x22, 50, "0001 FFFF 8000"),
        Ok(ToClient::RemoveNode { pos: I16Vec3::new(1, -1, -32768) })
    );
    let time = parse(0x29, 50, "5DC1 42900000"); // 24001
    assert_eq!(time, Ok(ToClient::TimeOfDay { time: 1, speed: 72.0 }));
    let state = |read_only| ToClient::ModChannelSignal {
        channel: "c".into(),
        signal: ModChannelSignal::SetState { read_only },
    };
    assert_eq!(parse(0x58, 50, "05 0001 'c' 02"), Ok(state(true)));
    assert_eq!(parse(0x58, 50, "05 0001 'c' 01"), Ok(state(false)));
    // A count that is not four bytes long is ignored by the reference, and an error here.
    assert!(parse(0x4D, 50, "0001 0001 '9'").is_err());
    assert_eq!(
        parse(0x4B, 60, "00000001 63 ABCDEF"),
        Ok(ToClient::HudChange { id: 1, change: HudChange::Unknown(0x63) })
    );
}

#[test]
fn whole_numbers_became_floats() {
    let size = |protocol, s: &str| match parse(0x4B, protocol, &format!("00000001 0A {s}")) {
        Ok(ToClient::HudChange { change: HudChange::Size(v), .. }) => v,
        other => panic!("{other:?}"),
    };
    assert_eq!(size(50, "00000007 FFFFFFFF"), Vec2::new(7.0, -1.0));
    assert_eq!(size(52, "40E00000 BF800000"), Vec2::new(7.0, -1.0));
    let ranges =
        |protocol, s: &str| match parse(0x51, protocol, &format!("{} 41F00000", s.repeat(4))) {
            Ok(ToClient::LocalPlayerAnimations { ranges, .. }) => ranges[3],
            other => panic!("{other:?}"),
        };
    assert_eq!(ranges(45, "00000001 00000002"), Vec2::new(1.0, 2.0));
    assert_eq!(ranges(46, "3F800000 40000000"), Vec2::new(1.0, 2.0));
}

#[test]
fn media_push() {
    let hash = "0014 000102030405060708090A0B0C0D0E0F10111213";
    let push = |source| MediaPush {
        name: "a-b_1.png".into(),
        sha1: std::array::from_fn(|i| i as u8),
        cached: true,
        source,
    };
    let old = parse(0x2C, 39, &format!("{hash} 0009 'a-b_1.png' 01 00000002 'hi'"));
    assert_eq!(old, Ok(ToClient::MediaPush(push(MediaPushSource::Data(b"hi".to_vec())))));
    let new = parse(0x2C, 40, &format!("{hash} 0009 'a-b_1.png' 01 00000002"));
    assert_eq!(new, Ok(ToClient::MediaPush(push(MediaPushSource::Token(2)))));
    // Names end up in file paths and URLs.
    assert!(parse(0x2C, 40, &format!("{hash} 0004 '../a' 01 00000002")).is_err());
    assert!(parse(0x2C, 40, "0001 00 0001 'a' 01 00000002").is_err());
}

/// Fields the 5.17 server that made the recordings always sends, but older ones do not. The
/// comments name what is cut off.
#[test]
fn missing_tails() {
    // Seed; then daytime opacity too.
    let ToClient::SetStars(s) = shortened(50, 0x5C, 8) else { panic!() };
    assert_eq!((s.seed, s.day_opacity), (0, 0.25));
    let ToClient::SetStars(s) = shortened(50, 0x5C, 12) else { panic!() };
    assert_eq!((s.scale, s.day_opacity), (0.5, 0.0));

    // Automatic dimming; fog colour; fog distances; tilt.
    let sky = |cut| match shortened(50, 0x4F, cut) {
        ToClient::SetSky { sky, .. } => sky,
        other => panic!("{other:?}"),
    };
    let s = sky(1);
    assert_eq!((s.fog_color, s.auto_dim_skybox), (Color(0x0401_0203), true));
    let s = sky(1 + 4);
    assert_eq!((s.fog_color, s.fog_start, s.fog_distance), (Color(0), 0.5, 88));
    let s = sky(1 + 4 + 6);
    assert_eq!((s.fog_start, s.fog_distance, s.body_orbit_tilt), (-1.0, -1, Some(-30.0)));
    let s = sky(1 + 4 + 6 + 4);
    assert_eq!((s.body_orbit_tilt, s.colors.indoors), (None, Color(0xFF00_0007)));

    // Shadow direction; tint and bloom; volumetric light; exposure and saturation.
    let light = |cut| match shortened(50, 0x63, cut) {
        ToClient::SetLighting(l) => l,
        other => panic!("{other:?}"),
    };
    let l = light(12);
    assert_eq!((l.shadow_direction, l.bloom_radius), (Vec3::ZERO, 3.0));
    let l = light(12 + 16);
    assert_eq!((l.shadow_tint, l.bloom_intensity, l.bloom_radius), (Color(0xFF00_0000), 0.05, 1.0));
    assert_eq!(l.volumetric_light_strength, 0.125);
    let l = light(12 + 16 + 4);
    assert_eq!((l.volumetric_light_strength, l.center_weight_power), (0.0, 4.0));
    let l = light(12 + 16 + 4 + 28);
    assert_eq!((l.shadow_intensity, l.saturation, l.center_weight_power), (0.25, 1.0, 1.0));
    assert_eq!((l.luminance_min, l.speed_dark_bright, l.exposure_correction), (-3.0, 1000.0, 0.0));

    // Cloud shadow colour, third camera offset.
    let ToClient::CloudParams(c) = shortened(50, 0x54, 4) else { panic!() };
    assert_eq!((c.color_shadow, c.speed), (Color(0xFFCC_CCCC), Vec2::new(1.0, -2.0)));
    let ToClient::EyeOffset { third, third_front, .. } = shortened(50, 0x52, 12) else { panic!() };
    assert_eq!(third, third_front);

    // Start time; ephemeral flag.
    let ToClient::PlaySound(s) = shortened(50, 0x3F, 4) else { panic!() };
    assert_eq!((s.spec.start_time, s.spec.pitch), (0.0, 1.5));
    let ToClient::PlaySound(s) = shortened(50, 0x3F, 5) else { panic!() };
    assert!(!s.ephemeral);

    // Hideable flag; style; second text ("text2"); Z index.
    let r = recording(50);
    let hud =
        r.packets.iter().map(|p| &p.1).find(|p| p.windows(7).any(|w| w == b"hud.png")).unwrap();
    let element = |cut| match ToClient::parse(0x49, &hud[..hud.len() - cut], 50) {
        Ok(ToClient::HudAdd { element: e, .. }) => (e.hideable, e.style, e.text2, e.z_index),
        other => panic!("{other:?}"),
    };
    assert_eq!(element(0), (false, 5, "text2".into(), -100));
    assert_eq!(element(1), (true, 5, "text2".into(), -100));
    assert_eq!(element(1 + 4), (true, 0, "text2".into(), -100));
    assert_eq!(element(1 + 4 + 7), (true, 0, String::new(), -100));
    assert_eq!(element(1 + 4 + 7 + 2), (true, 0, String::new(), 0));
}

/// Object messages in the short forms of 5.0 to 5.8.
#[test]
fn old_object_messages() {
    let one = |s: &str| {
        let m = bytes(s);
        let mut p = vec![0, 7];
        p.extend((m.len() as u16).to_be_bytes());
        p.extend(m);
        match ToClient::parse(0x32, &p, 37) {
            Ok(ToClient::ObjectMessages(mut m)) if m.len() == 1 && m[0].0 == 7 => m.remove(0).1,
            other => panic!("{other:?}"),
        }
    };
    let v = "3F800000 40000000 40400000";
    let bone = ObjectMessage::SetBone {
        bone: "b".into(),
        position: Vec3::new(1.0, 2.0, 3.0),
        rotation: Vec3::new(1.0, 2.0, 3.0),
        scale: Vec3::ONE,
        position_interp: 0.0,
        rotation_interp: 0.0,
        scale_interp: 0.0,
        position_absolute: true,
        rotation_absolute: true,
        scale_absolute: false,
    };
    assert_eq!(one(&format!("07 0001 'b' {v} {v}")), bone);
    let attach = one(&format!("08 0005 0000 {v} {v}"));
    assert!(matches!(attach, ObjectMessage::AttachTo { parent: 5, force_visible: false, .. }));
    let animation = one("06 3F800000 40000000 41200000 00000000 01");
    let expect = ObjectMessage::SetAnimation {
        range: Vec2::new(1.0, 2.0),
        fps: 10.0,
        blend: 0.0,
        looped: false,
        track: TrackId::Number(0),
        priority: 0,
        cur_frame: None,
    };
    assert_eq!(animation, expect);
    let physics = |tail: &str| match one(&format!("09 {v} 00 01 01 {tail}")) {
        ObjectMessage::PhysicsOverride(p) => p,
        other => panic!("{other:?}"),
    };
    let p = physics("");
    assert_eq!((p.speed, p.jump, p.gravity), (1.0, 2.0, 3.0));
    assert_eq!((p.sneak, p.sneak_glitch, p.new_move), (true, false, false));
    assert_eq!((p.speed_climb, p.speed_walk), (1.0, 1.0));
    let p = physics(&"40000000".repeat(7));
    assert_eq!((p.speed_climb, p.acceleration_air, p.speed_fast), (2.0, 2.0, 1.0));
    // Before protocol 38 the child came with a copy of its initial data.
    assert_eq!(one("0B 0003 65 00000002 0102"), ObjectMessage::SpawnInfant { child: 3 });
    assert_eq!(one("0A 0102"), ObjectMessage::Obsolete);
    assert_eq!(one("EE 01"), ObjectMessage::Unknown(0xEE));
}

#[test]
fn broken_objects_do_not_spoil_the_rest() {
    let p = parse(0x32, 50, "0001 0001 04 0002 0003 04 0009").unwrap();
    assert_eq!(p, ToClient::ObjectMessages(vec![(2, ObjectMessage::Punched { hp: 9 })]));
    let player = "01 0001 'p' 01 0002 000000000000000000000000 000000000000000000000000 0014 00";
    let len = bytes(player).len();
    let p =
        format!("0001 0009 0003 0005 01 00000000 0006 65 00000001 01 0007 65 {len:08X} {player}");
    let Ok(ToClient::Objects { removed, added }) = parse(0x31, 50, &p) else { panic!() };
    assert_eq!((removed, added.len()), (vec![9], 1));
    assert_eq!((added[0].id, &added[0].name[..], added[0].is_player), (7, "p", true));
}

/// Definitions as sent by 5.0: the parts added later are missing, and transparency is a number.
#[test]
fn old_definitions() {
    let r = recording(37);
    let defs = &r.packets.iter().find(|p| p.0 == 0x3A).unwrap().1;
    let list = miniz_oxide::inflate::decompress_to_vec_zlib(&defs[4..]).unwrap();
    // version, count, length; then id and length-prefixed definitions
    let mut rest = &list[7..];
    let mut checked = 0;
    while !rest.is_empty() {
        let len = usize::from(u16::from_be_bytes([rest[2], rest[3]]));
        let one = &rest[4..4 + len];
        rest = &rest[4 + len..];
        let full = parse_node_def(one).unwrap();
        // leveled_max, alpha, move_resistance, liquid_move_physics, post_effect_color_shaded
        let old = parse_node_def(&one[..len - 5]).unwrap();
        assert_eq!(old.leveled_max, NodeDef::default().leveled_max);
        assert_eq!(old.move_resistance, old.liquid_viscosity);
        if full.name == "proto:source" {
            assert!(old.liquid_move_physics && !old.post_effect_color_shaded);
            assert_eq!(old.alpha, AlphaMode::Opaque);
            checked += 1;
        }
        if full.name == "proto:full" {
            assert_eq!((full.alpha, old.alpha), (AlphaMode::Blend, AlphaMode::Blend));
            assert!(!old.liquid_move_physics);
            checked += 1;
        }
    }
    assert_eq!(checked, 2);
}

fn build(p: ToServer, command: u16, s: &str) {
    for protocol in [37, 50, 53] {
        let (c, payload) = p.build(protocol);
        assert_eq!((c, payload), (command, bytes(s)));
    }
}

#[test]
fn client_packets() {
    let init = ToServer::Init {
        max_ser_version: 29,
        min_protocol: 37,
        max_protocol: 53,
        player_name: "bob".into(),
    };
    build(init, 0x02, "1D 0000 0025 0035 0003 'bob'");
    build(ToServer::Init2 { language: "de".into() }, 0x11, "0002 'de'");
    build(ToServer::Init2 { language: String::new() }, 0x11, "0000");
    let blocks = vec![I16Vec3::new(1, -1, 2), I16Vec3::ZERO];
    build(ToServer::GotBlocks(blocks.clone()), 0x24, "02 0001FFFF0002 000000000000");
    build(ToServer::DeletedBlocks(blocks), 0x25, "02 0001FFFF0002 000000000000");
    build(ToServer::Chat { message: "a🦀".into() }, 0x32, "0003 0061 D83E DD80");
    build(ToServer::Damage { hp: 3 }, 0x35, "0003");
    build(ToServer::WieldIndex(258), 0x37, "0102");
    build(ToServer::RespawnLegacy, 0x38, "");
    build(ToServer::RemovedSounds(vec![1, -2]), 0x3A, "0002 00000001 FFFFFFFE");
    let ready = ToServer::ClientReady { version: [5, 17, 0], version_string: "x".into() };
    build(ready, 0x43, "05 11 00 00 0001 'x' 000B");
    build(ToServer::RequestMedia(vec!["a".into(), "bc".into()]), 0x40, "0002 0001 'a' 0002 'bc'");
    build(ToServer::HaveMedia(vec![7]), 0x41, "01 00000007");
    let srp = ToServer::FirstSrp { salt: vec![1], verifier: vec![2, 3], is_empty: true };
    build(srp, 0x50, "0001 01 0002 0203 01");
    build(ToServer::SrpBytesA { a: vec![9], based_on: 1 }, 0x51, "0001 09 01");
    build(ToServer::SrpBytesM { m: vec![9, 8] }, 0x52, "0002 0908");
    build(ToServer::ModChannelJoin { channel: "c".into() }, 0x17, "0001 'c'");
    build(ToServer::ModChannelLeave { channel: "c".into() }, 0x18, "0001 'c'");
    let message = ToServer::ModChannelMessage { channel: "c".into(), message: vec![255] };
    build(message, 0x19, "0001 'c' 0001 FF");
    let info = ToServer::UpdateClientInfo {
        render_size: UVec2::new(1280, 720),
        gui_scaling: 1.0,
        hud_scaling: 2.0,
        max_formspec_size: Vec2::new(3.0, 4.0),
        touch_controls: true,
    };
    build(info, 0x53, "00000500 000002D0 3F800000 40000000 40400000 40800000 01");
    let fields = vec![("k".to_owned(), vec![0, 1])];
    let f = "0001 0001 'k' 00000002 0001";
    let form = ToServer::InventoryFields { form_name: "f".into(), fields: fields.clone() };
    build(form, 0x3C, &format!("0001 'f' {f}"));
    let pos = I16Vec3::new(1, 2, -3);
    let form = ToServer::NodeMetaFields { pos, form_name: String::new(), fields };
    build(form, 0x3B, &format!("0001 0002 FFFD 0000 {f}"));
}

#[test]
fn position_and_interaction() {
    let pos = PlayerPos {
        position: Vec3::new(1.0, -0.255, 1e30),
        speed: Vec3::new(0.0, -1.0, 0.0),
        pitch: -1.5,
        yaw: 360.0,
        keys: keys::UP | keys::ZOOM,
        fov: 1.0,
        wanted_range: 17.0,
        camera_inverted: true,
        movement_speed: 1.0,
        movement_direction: -1.0,
    };
    // Rounds toward zero: -25.5 becomes -25. Values out of range stop at the limit.
    let p = "00000064 FFFFFFE7 7FFFFFFF 00000000 FFFFFF9C 00000000 FFFFFF6A 00008CA0 00000201 \
        50 02 01 3F800000 BF800000";
    build(ToServer::PlayerPos(pos), 0x23, p);
    let far = PlayerPos { wanted_range: 1e6, fov: 4.0, ..pos };
    assert_eq!(ToServer::PlayerPos(far).build(50).1[36..38], [255, 255]);

    let hit = Hit {
        point: Vec3::ZERO,
        normal: Vec3::ZERO,
        distance_sq: 0.0,
        pointability: PointabilityType::Pointable,
    };
    let (under, above) = (I16Vec3::new(1, 2, 3), I16Vec3::new(1, 3, 3));
    let interact = |action, pointed| ToServer::Interact { action, wield_index: 4, pointed, pos };
    let node = PointedThing::Node { under, above, real_under: under, box_id: 9, hit };
    build(
        interact(InteractAction::Place, node),
        0x39,
        &format!("03 0004 0000000E 00 01 000100020003 000100030003 {p}"),
    );
    let object = PointedThing::Object { id: 513, box_id: 0, raw_normal: Vec3::ZERO, hit };
    build(
        interact(InteractAction::StartDigging, object),
        0x39,
        &format!("00 0004 00000004 00 02 0201 {p}"),
    );
    build(
        interact(InteractAction::Activate, PointedThing::Nothing),
        0x39,
        &format!("05 0004 00000002 00 00 {p}"),
    );
}

#[test]
fn inventory_actions() {
    let chest = InventoryLocation::NodeMeta(I16Vec3::new(-1, 2, 3));
    let me = InventoryLocation::CurrentPlayer;
    let action = |to_index| {
        ToServer::InventoryAction(InventoryAction::Move {
            count: 5,
            from: chest.clone(),
            from_list: "main".into(),
            from_index: 0,
            to: InventoryLocation::Player("bob".into()),
            to_list: "craft".into(),
            to_index,
        })
    };
    build(action(Some(2)), 0x31, "'Move 5 nodemeta:-1,2,3 main 0 player:bob craft 2'");
    build(action(None), 0x31, "'MoveSomewhere 5 nodemeta:-1,2,3 main 0 player:bob craft'");
    let drop = InventoryAction::Drop {
        count: 0,
        from: InventoryLocation::Detached("d".into()),
        from_list: "l".into(),
        from_index: 7,
    };
    build(ToServer::InventoryAction(drop), 0x31, "'Drop 0 detached:d l 7'");
    let craft = InventoryAction::Craft { count: 1, inventory: me };
    build(ToServer::InventoryAction(craft), 0x31, "'Craft 1 current_player '");
}

#[test]
fn too_long_for_the_length_field() {
    let (_, p) = ToServer::GotBlocks(vec![I16Vec3::ONE; 300]).build(50);
    assert_eq!((p[0], p.len()), (255, 1 + 255 * 6));
    let (_, p) = ToServer::Init2 { language: "x".repeat(70000) }.build(50);
    assert_eq!((&p[..2], p.len()), (&[255, 255][..], 2 + 65535));
}
