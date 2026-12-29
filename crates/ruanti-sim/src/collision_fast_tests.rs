//! The shortcuts of [`movement`] against the same code without them.

use super::*;
use crate::testing::block_filled;
use ruanti_types::{DrawType, LiquidType, MapNode, ParamType2};

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (self.next() >> 40) as f32 / (1u64 << 24) as f32 * (b - a)
    }
    fn vector(&mut self, r: f32) -> Vec3 {
        Vec3::new(self.range(-r, r), self.range(-r, r), self.range(-r, r))
    }
}

fn boxed(v: [f32; 6]) -> Aabb {
    Aabb::new(Vec3::new(v[0], v[1], v[2]) * BS, Vec3::new(v[3], v[4], v[5]) * BS)
}

/// Contents 0..N of every kind of box, walkable or not.
fn defs() -> (NodeDefs, Vec<u16>) {
    let slab = boxed([-0.5, -0.5, -0.5, 0.5, 0.0, 0.5]);
    let post = boxed([-0.125, -0.5, -0.125, 0.125, 1.0, 0.125]);
    let arm = |x: f32, z: f32| vec![boxed([x - 0.1, 0.0, z - 0.1, x + 0.1, 0.3, z + 0.1])];
    let inverted = boxed([0.4, 0.4, 0.4, -0.4, -0.4, -0.4]);
    let connected = NodeBox::Connected {
        fixed: vec![post],
        boxes: Box::new(ruanti_types::ConnectedBoxes {
            connect: [
                arm(0.0, 0.0),
                arm(0.0, 0.0),
                arm(0.0, -0.4),
                arm(-0.4, 0.0),
                arm(0.0, 0.4),
                arm(0.4, 0.0),
            ],
            disconnected_sides: vec![inverted],
            ..Default::default()
        }),
    };
    let kinds: Vec<NodeDef> = vec![
        NodeDef::default(),
        NodeDef { groups: [("bouncy".to_string(), 70)].into(), ..Default::default() },
        NodeDef { groups: [("bouncy".to_string(), -150)].into(), ..Default::default() },
        NodeDef { collision_box: NodeBox::Fixed(vec![slab]), ..Default::default() },
        NodeDef { collision_box: NodeBox::Fixed(Vec::new()), ..Default::default() },
        NodeDef {
            drawtype: DrawType::NodeBox,
            node_box: NodeBox::Fixed(vec![slab, post]),
            param_type_2: ParamType2::FaceDir,
            ..Default::default()
        },
        NodeDef {
            node_box: NodeBox::Leveled(vec![slab]),
            param_type_2: ParamType2::Leveled,
            ..Default::default()
        },
        NodeDef {
            node_box: NodeBox::WallMounted { top: slab, bottom: post, side: inverted },
            param_type_2: ParamType2::WallMounted,
            ..Default::default()
        },
        NodeDef {
            drawtype: DrawType::NodeBox,
            node_box: connected,
            connects_to: vec![100, 108],
            ..Default::default()
        },
        NodeDef { walkable: false, liquid_type: LiquidType::Source, ..Default::default() },
        NodeDef { walkable: false, ..Default::default() },
    ];
    let mut defs = NodeDefs::default();
    let mut ids = vec![CONTENT_AIR, CONTENT_IGNORE];
    for (i, mut def) in kinds.into_iter().enumerate() {
        let id = 100 + i as u16;
        def.name = format!("test:{i}");
        defs.insert(id, def);
        ids.push(id);
    }
    (defs, ids)
}

struct Boxes(Vec<(ObjectId, Aabb)>);

impl ObjectColliders for Boxes {
    fn collect(&self, _: Vec3, _: f32, _: Option<ObjectId>, out: &mut Vec<(ObjectId, Aabb)>) {
        out.extend_from_slice(&self.0);
    }
}

fn bits(v: Vec3) -> [u32; 3] {
    v.to_array().map(f32::to_bits)
}

#[test]
fn shortcuts_change_nothing() {
    let (defs, ids) = defs();
    let mut random = Random(0x1234_5678_9ABC_DEF1);
    let mut scratch = Scratch::default();
    let mut plain = Buffers::default();
    let (mut collisions, mut moves) = (0, 0);
    let centers = [0, 15, 16, -16, 100, 30999, -30999, 31000, -31000, 32760];
    for scene in 0..300 {
        let center = I16Vec3::from_array(std::array::from_fn(|_| {
            centers[random.below(centers.len() as u64) as usize]
        }));
        // Share of the nodes that are not air, in eighths.
        let density = random.below(9);
        let mut map = Map::new();
        let block = crate::math::block_of(center);
        for z in -1..=1 {
            for y in -1..=1 {
                for x in -1..=1 {
                    if random.below(8) == 0 {
                        continue;
                    }
                    let mut data = block_filled(MapNode::AIR);
                    if random.below(8) != 0 {
                        for n in data.nodes.iter_mut() {
                            if random.below(8) < density {
                                n.content = ids[random.below(ids.len() as u64) as usize];
                                n.param2 = random.next() as u8;
                            }
                        }
                    }
                    map.insert_block(block.saturating_add(I16Vec3::new(x, y, z)), data);
                }
            }
        }
        let base = center.as_vec3() * BS;
        let objects = Boxes(
            (0..random.below(4))
                .map(|i| {
                    let p = base + random.vector(2.0 * BS);
                    let half = Vec3::splat(random.range(0.1, 1.0) * BS);
                    (i as u16, Aabb::new(p - half, p + half))
                })
                .collect(),
        );
        let world = World { map: &map, defs: &defs, objects: &objects };

        for _ in 0..100 {
            let half = match random.below(4) {
                0 => Vec3::splat(random.range(0.0, 0.1) * BS),
                1 => Vec3::splat(random.range(0.1, 0.5) * BS),
                2 => Vec3::new(0.3, 0.9, 0.3) * BS,
                _ => random.vector(1.5 * BS),
            };
            let fast_one = random.below(8) == 0;
            let speed_range = if fast_one { 60.0 * BS } else { 8.0 * BS };
            let mover = Mover {
                collision_box: Aabb::new(-half, half),
                step_height: if random.below(2) == 0 { 0.0 } else { 0.6 * BS },
                step_up_mode: [StepUpMode::Legacy, StepUpMode::Floaty, StepUpMode::Rigid]
                    [random.below(3) as usize],
                acceleration: if random.below(3) == 0 {
                    random.vector(20.0 * BS)
                } else {
                    Vec3::new(0.0, -9.81 * BS, 0.0)
                },
                collide_with_objects: random.below(2) == 0,
                this: None,
            };
            let dtime = match random.below(8) {
                0 => random.range(0.1, if fast_one { 0.5 } else { 3.0 }),
                _ => random.range(0.0, 0.1),
            };
            // Half of them start on a face, edge or middle of a node.
            let mut pos = base + random.vector(3.0 * BS);
            if random.below(2) == 0 {
                pos = (pos / (BS / 2.0)).round() * (BS / 2.0);
            }
            let speed = random.vector(speed_range);

            let (mut pos_a, mut speed_a) = (pos, speed);
            let (mut pos_b, mut speed_b) = (pos, speed);
            let a = move_simple_with(
                &mut scratch, &world, &mover, dtime, &mut pos_a, &mut speed_a,
            );
            let mut b = MoveResult::default();
            movement::<false>(&mut plain, &mut b, &world, &mover, dtime, &mut pos_b, &mut speed_b);
            let context = || format!("scene {scene}: {mover:?} {dtime} {pos} {speed}");
            assert_eq!(bits(pos_a), bits(pos_b), "{}", context());
            assert_eq!(bits(speed_a), bits(speed_b), "{}", context());
            assert_eq!(a, &b, "{}", context());
            collisions += b.collisions.len();
            moves += 1;
        }
    }
    // The scenes are worth nothing when hardly anything is hit.
    assert!(collisions > moves / 4, "{collisions} collisions in {moves} moves");
}
