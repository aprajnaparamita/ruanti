//! Node types and random numbers used by the programs that recorded the reference data.
#![allow(dead_code)] // Each test uses only a part.

use ruanti_types::*;

pub fn b(v: [f32; 6]) -> Aabb {
    Aabb::new(Vec3::new(v[0], v[1], v[2]), Vec3::new(v[3], v[4], v[5]))
}

pub fn defs() -> NodeDefs {
    let mut defs = NodeDefs::default();
    let group = |name: &str, v: i32| -> Groups { [(name.to_string(), v)].into() };
    let base = |i: u16| NodeDef { name: format!("n{i}"), groups: Groups::new(), ..Default::default() };
    let boxed = |i: u16, node_box: NodeBox| NodeDef { drawtype: DrawType::NodeBox, node_box, ..base(i) };
    let liquid = |i: u16, move_resistance: u8| NodeDef {
        walkable: false,
        liquid_type: LiquidType::Source,
        liquid_move_physics: true,
        move_resistance,
        ..base(i)
    };
    let mut connected = ConnectedBoxes {
        disconnected_all: vec![b([-2., -5., -2., 2., 5.5, 2.])],
        disconnected_sides: vec![b([-2., -5., -2., 2., -4., 2.])],
        ..Default::default()
    };
    connected.connect[2] = vec![b([-1.25, -5., -5., 1.25, 5., -1.25])];
    connected.connect[3] = vec![b([-5., -5., -1.25, -1.25, 5., 1.25])];
    connected.connect[4] = vec![b([-1.25, -5., 1.25, 1.25, 5., 5.])];
    connected.connect[5] = vec![b([1.25, -5., -1.25, 5., 5., 1.25])];
    connected.disconnected[0] = vec![b([-1.5, 5., -1.5, 1.5, 6., 1.5])];

    let list = [
        base(0),
        base(1),
        boxed(2, NodeBox::Fixed(vec![b([-5., -5., -5., 5., 0., 5.])])),
        NodeDef { walkable: false, climbable: true, ..base(3) },
        liquid(4, 1),
        NodeDef { groups: group("slippery", 3), ..base(5) },
        NodeDef { groups: group("bouncy", 70), ..base(6) },
        NodeDef { groups: group("bouncy", -60), ..base(7) },
        NodeDef {
            connects_to: vec![1, 8, 10],
            ..boxed(
                8,
                NodeBox::Connected {
                    fixed: vec![b([-1.25, -5., -1.25, 1.25, 5., 1.25])],
                    boxes: Box::new(connected),
                },
            )
        },
        NodeDef {
            param_type_2: ParamType2::Leveled,
            leveled: 7,
            ..boxed(9, NodeBox::Leveled(vec![b([-5., -5., -5., 5., 5., 5.])]))
        },
        NodeDef {
            param_type_2: ParamType2::FaceDir,
            connect_sides: 4 | 32,
            ..boxed(
                10,
                NodeBox::Fixed(vec![b([-5., -5., -5., 5., 0., 5.]), b([-5., 0., 0., 5., 5., 5.])]),
            )
        },
        NodeDef { walkable: false, move_resistance: 4, groups: group("disable_jump", 1), ..base(11) },
        NodeDef { groups: group("disable_descend", 1), ..liquid(12, 3) },
        NodeDef { groups: group("fall_damage_add_percent", 50), ..base(13) },
        NodeDef {
            param_type_2: ParamType2::WallMounted,
            ..boxed(
                14,
                NodeBox::WallMounted {
                    top: b([-4., 3., -2., 4., 5., 2.]),
                    bottom: b([-4., -5., -2., 4., -3., 2.]),
                    side: b([-5., -4., -2., -3., 4., 2.]),
                },
            )
        },
        NodeDef {
            collision_box: NodeBox::Fixed(vec![b([-3., -5., -4., 4., 1.875, 5.])]),
            ..base(15)
        },
        NodeDef { groups: group("disable_jump", 1), ..base(16) },
        NodeDef {
            param_type_2: ParamType2::ColoredFourDir,
            ..boxed(17, NodeBox::Fixed(vec![b([-5., -5., 3., 2., 7., 5.])]))
        },
    ];
    for (i, d) in list.into_iter().enumerate() {
        defs.insert(i as u16, d);
    }
    defs
}

/// The generator that both sides build their worlds from.
pub struct Random(pub u32);

impl Random {
    pub fn below(&mut self, n: u32) -> u32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.0 >> 8) % n
    }
    pub fn one_in(&mut self, n: u32) -> bool {
        self.below(n) == 0
    }
    pub fn flag(&mut self) -> bool {
        self.below(2) != 0
    }
    pub fn f(&mut self, n: u32) -> f32 {
        self.below(n) as f32
    }
}
