//! Nonsense from a server must not crash the client or keep it busy.

mod common;

use ruanti_sim::animation::*;
use ruanti_sim::boxes::SelectionReach;
use ruanti_sim::collision::World;
use ruanti_sim::light::LightCurve;
use ruanti_sim::map::Map;
use ruanti_sim::objects::*;
use ruanti_sim::player::*;
use ruanti_sim::raycast::*;
use ruanti_types::*;

const VALUES: [f32; 9] =
    [0.0, -1.0, 1e-30, 327_670.0, -327_680.0, 1e20, -1e38, f32::INFINITY, f32::NAN];

fn map() -> Map {
    let mut map = Map::new();
    for p in [I16Vec3::ZERO, I16Vec3::splat(2047), I16Vec3::splat(-2048)] {
        let block = MapBlock {
            nodes: Box::new(std::array::from_fn(|i| MapNode::new((i % 18) as u16))),
            is_underground: false,
            generated: true,
            lighting_complete: 0,
            meta: Default::default(),
        };
        map.insert_block(p, block);
    }
    map
}

#[test]
fn objects_and_player_survive() {
    let defs = common::defs();
    let map = map();
    let curve = LightCurve::default();
    let started = std::time::Instant::now();
    for (i, v) in VALUES.into_iter().enumerate() {
        for w in VALUES {
            let mut player = Player::default();
            player.set_position(Vec3::new(v, w, 5.0));
            player.speed = Vec3::splat(w);
            player.hp = 20;
            let mut objects = Objects::new("me");
            for id in 1..4 {
                let init = ObjectInit { id, position: Vec3::splat(v), ..Default::default() };
                let o = objects.add(init).unwrap();
                let p = ObjectProperties {
                    physical: i % 2 == 0,
                    collisionbox: Aabb::new(Vec3::splat(w), Vec3::splat(-v)),
                    selectionbox: Aabb::new(Vec3::splat(w), Vec3::splat(v)),
                    visual_size: Vec3::splat(w),
                    stepheight: w,
                    automatic_rotate: v,
                    automatic_face_movement_dir: true,
                    rotate_selectionbox: true,
                    visual: ObjectVisual::Cube,
                    ..Default::default()
                };
                o.set_properties(p, true);
                o.set_model(Some(vec![ModelTrack { name: "a".into(), max_frame: w }]));
                o.set_animation(Track::Number(0), Animation::new(Vec2::new(v, w), w, Some(v)));
                o.set_sprite(I16Vec2::MAX, u16::MAX, w, true);
                let target = BoneTarget {
                    position: Vec3::splat(v),
                    rotation: Vec3::splat(w),
                    scale: Vec3::splat(v),
                    durations: [v, w, v],
                    absolute: [false; 3],
                };
                o.set_bone("b".into(), &target);
                let motion = ObjectMotion {
                    position: Vec3::splat(v),
                    velocity: Vec3::splat(w),
                    acceleration: Vec3::splat(v),
                    rotation: Vec3::splat(w),
                    interpolate: true,
                    is_end: false,
                    interval: w,
                };
                objects.set_motion(id, &motion);
                let a = Attachment {
                    parent: if id == 3 { 1 } else { 0 },
                    bone: "b".into(),
                    position: Vec3::splat(w),
                    rotation: Vec3::splat(v),
                };
                objects.attach(id, a, false);
            }
            for dtime in [0.02, 0.1, v] {
                let ctx = ObjectContext {
                    map: &map,
                    defs: &defs,
                    curve: &curve,
                    bones: &NoBones,
                    player: &player,
                    fast: true,
                    free_move: false,
                };
                objects.step(&ctx, dtime);
                let ctx = PlayerContext {
                    world: World { map: &map, defs: &defs, objects: &objects },
                    settings: MoveSettings::default(),
                    privileges: MovePrivileges { fly: false, fast: false, noclip: false },
                    object: None,
                };
                player.step(&ctx, dtime.clamp(0.0, 0.5));
            }
            for o in objects.iter() {
                o.sprite_cell(Vec3::splat(v));
            }
            let line = Line { start: Vec3::splat(v), end: Vec3::splat(w) };
            let pointing = Pointing {
                map: &map,
                defs: &defs,
                reach: &SelectionReach::of(&defs),
                liquids_pointable: true,
                pointabilities: None,
            };
            point(&pointing, &line, objects.pointed(&line, None));
        }
    }
    assert!(started.elapsed().as_secs() < 60, "{:?}", started.elapsed());
}

#[test]
fn attachment_chains_stay_cheap() {
    let mut objects = Objects::new("me");
    for id in 1..=2000 {
        objects.add(ObjectInit { id, ..Default::default() }).unwrap();
        let a = Attachment {
            parent: id - 1,
            bone: String::new(),
            position: Vec3::X,
            rotation: Vec3::ZERO,
        };
        objects.attach(id, a, false);
    }
    objects.update_poses(&NoBones);
    assert_eq!(objects.get(60).unwrap().position().x, 59.0);
    // Closing the circle is refused.
    let a =
        Attachment { parent: 2000, bone: String::new(), position: Vec3::X, rotation: Vec3::ZERO };
    objects.attach(1, a, false);
    assert!(objects.get(1).unwrap().attachment.is_none());
}
