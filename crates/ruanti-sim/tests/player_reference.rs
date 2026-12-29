//! Compares player movement with the reference implementation, bit for bit.
//!
//! `data/player_reference.txt` was written by a small program around the original
//! `collision.cpp`, `localplayer.cpp`, `mapnode.cpp` and the step loop of
//! `clientenvironment.cpp`, compiled without fused multiply-add. Both sides build the
//! same worlds and key presses from the same random numbers. Each line holds position
//! and speed as raw `f32` bits, then flags and counters.
//!
//! Set `PLAYER_REFERENCE` to compare with a longer recording; its first line may be
//! `every N` when it does not hold every tenth step.

mod common;

use common::{Random, b, defs};
use ruanti_sim::collision::{ObjectColliders, ObjectId, World};
use ruanti_sim::map::Map;
use ruanti_sim::player::*;
use ruanti_types::*;
use std::fmt::Write;

struct Obstacles(Vec<Aabb>);

impl ObjectColliders for Obstacles {
    fn collect(&self, _: Vec3, _: f32, _: Option<ObjectId>, out: &mut Vec<(ObjectId, Aabb)>) {
        out.extend(self.0.iter().enumerate().map(|(i, b)| (i as u16 + 10, *b)));
    }
}

fn node(content: u16, param2: u32) -> MapNode {
    MapNode { content, param1: 0, param2: param2 as u8 }
}

fn simulate(scenario: u32, frames: usize, every: usize) -> Vec<String> {
    let mut r = Random(1000 + scenario * 77);
    let defs = defs();
    let mut map = Map::new();
    for z in -1..=1 {
        for y in -1..=1 {
            for x in -1..=1 {
                map.insert_block(
                    I16Vec3::new(x, y, z),
                    MapBlock {
                        nodes: Box::new([MapNode::AIR; NODES_PER_BLOCK]),
                        is_underground: false,
                        generated: true,
                        lighting_complete: 0,
                        meta: Default::default(),
                    },
                );
            }
        }
    }
    for z in -16..32 {
        for x in -16..32 {
            let h = if r.one_in(4) { r.below(4) as i16 - 2 } else { 0 };
            for y in -5..h {
                map.set_node_raw(I16Vec3::new(x, y, z), node(1, 0));
            }
            let top = if r.flag() { 1 } else { 1 + r.below(17) as u16 };
            map.set_node_raw(I16Vec3::new(x, h, z), node(top, r.below(256)));
            if r.one_in(4) {
                let c = 1 + r.below(17) as u16;
                let q = r.below(256);
                let y = h + 1 + r.below(5) as i16;
                map.set_node_raw(I16Vec3::new(x, y, z), node(c, q));
                if r.flag() {
                    map.set_node_raw(I16Vec3::new(x, y + 1, z), node(c, q));
                }
            }
        }
    }

    let has_object = r.below(8) != 0;
    let step_up_mode = StepUpMode::from_u8(r.below(3) as u8).unwrap();
    let mut armor_groups = Groups::new();
    if r.one_in(4) {
        armor_groups.insert("fall_damage_add_percent".into(), -30);
    }
    let step_height = if r.below(4) != 0 { 6.0 } else { 11.0 };
    let privileges = MovePrivileges { fly: r.flag(), fast: r.flag(), noclip: r.one_in(4) };
    let settings = MoveSettings {
        free_move: r.one_in(4),
        fast_move: r.flag(),
        noclip: r.flag(),
        pitch_move: r.one_in(3),
        always_fly_fast: r.flag(),
        aux1_descends: r.one_in(3),
        autojump: r.one_in(3),
        continuous_forward: false,
    };
    let mut player = Player::default();
    player.hp = u16::MAX;
    player.physics.new_move = r.below(5) != 0;
    player.physics.sneak_glitch = r.one_in(3);
    if r.one_in(4) {
        player.physics.speed = 0.5 + r.f(4) * 0.5;
    }
    if r.one_in(4) {
        player.physics.gravity = 0.3 + r.f(3) * 0.4;
    }
    if r.one_in(4) {
        player.physics.jump = 0.5 + r.f(4) * 0.5;
    }
    let (ox, oz) = (r.f(100) - 50.0, r.f(100) - 50.0);
    let obstacle = b([ox - 6.0, 6.0, oz - 6.0, ox + 6.0, 14.0, oz + 6.0]);
    let objects = Obstacles(if r.flag() { vec![obstacle] } else { vec![] });
    player.set_position(Vec3::new(r.f(200) - 100.0, 20.0 + r.f(80), r.f(200) - 100.0));

    let ctx = PlayerContext {
        world: World { map: &map, defs: &defs, objects: &objects },
        settings,
        privileges,
        object: has_object.then_some(PlayerObject {
            id: 1,
            step_height,
            step_up_mode,
            armor_groups: &armor_groups,
            attached_at: None,
        }),
    };

    let mut lines = vec![format!("S {scenario}")];
    let (mut landed, mut jumped, mut fallen, mut damage) = (0, 0, 0, 0u32);
    for i in 0..frames {
        if i % 12 == 0 {
            let c = &mut player.control;
            c.up = if r.below(4) != 0 { 1.0 } else { 0.0 };
            c.down = r.one_in(6) as u8 as f32;
            c.left = if r.one_in(5) { 0.5 } else { 0.0 };
            c.right = r.one_in(5) as u8 as f32;
            c.jump = r.flag();
            c.sneak = r.one_in(3);
            c.aux1 = r.one_in(3);
            c.pitch = r.f(180) - 90.0;
            c.yaw = r.f(3600) / 10.0;
            c.movement_speed = 0.0;
            c.set_movement_from_keys();
            if r.one_in(12) {
                let v = Vec3::new(r.f(400) - 200.0, r.f(600) - 100.0, r.f(400) - 200.0);
                player.add_velocity(v);
            }
        }
        let dtime = [0.0166, 0.05, 0.1, 0.013, 0.33][r.below(5) as usize];
        for e in player.step(&ctx, dtime) {
            match e {
                PlayerEvent::Jumped => jumped += 1,
                PlayerEvent::RegainedGround => landed += 1,
                PlayerEvent::FallDamage(d) => {
                    fallen += 1;
                    damage += d as u32;
                }
            }
        }
        if i % every == every - 1 {
            let mut line = String::new();
            for v in player.position().to_array().into_iter().chain(player.speed.to_array()) {
                write!(line, "{:08x} ", v.to_bits()).unwrap();
            }
            let flags = [
                player.touching_ground,
                player.in_liquid,
                player.in_liquid_stable,
                player.is_climbing,
                player.swimming_vertical,
                player.swimming_pitch,
                player.autojump(),
            ]
            .iter()
            .enumerate()
            .fold(0, |a, (i, f)| a | (*f as u32) << i);
            let st = player.standing_node();
            write!(
                line,
                "{flags} {landed} {jumped} {fallen} {} {damage} {} {} {}",
                player.move_resistance, st.x, st.y, st.z
            )
            .unwrap();
            lines.push(line);
        }
    }
    lines
}

#[test]
fn matches_reference_bit_for_bit() {
    let long = std::env::var("PLAYER_REFERENCE").ok();
    let text = match &long {
        Some(path) => std::fs::read_to_string(path).unwrap(),
        None => include_str!("data/player_reference.txt").to_string(),
    };
    let mut lines: Vec<&str> = text.lines().collect();
    let mut every = 10;
    if let Some(n) = lines[0].strip_prefix("every ") {
        every = n.parse().unwrap();
        lines.remove(0);
    }
    let mut bad = Vec::new();
    let scenarios: Vec<&[&str]> = lines.chunk_by(|_, next| !next.starts_with('S')).collect();
    for (s, expected) in scenarios.iter().enumerate() {
        let actual = simulate(s as u32, (expected.len() - 1) * every, every);
        if let Some(i) = (0..expected.len()).find(|i| actual[*i] != expected[*i]) {
            bad.push(format!("scenario {s} step {i}\n  want {}\n  got  {}", expected[i], actual[i]));
        }
    }
    assert!(!scenarios.is_empty());
    assert!(bad.is_empty(), "{} of {} differ:\n{}", bad.len(), scenarios.len(), bad[..bad.len().min(8)].join("\n"));
}
