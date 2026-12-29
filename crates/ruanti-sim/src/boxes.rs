//! Node, selection and collision boxes for every kind of `param2`.

use crate::map::Map;
use crate::math::{include_box, include_point, rotate_xy, rotate_xz, rotate_yz};
use glam::{I16Vec3, IVec3, Vec3};
use ruanti_types::{
    Aabb, BS, DrawType, LiquidType, MapNode, NodeBox, NodeDef, NodeDefs, ParamType2,
};

/// Facedir that turns a floor-standing box onto each wallmounted face.
pub const WALLMOUNTED_TO_FACEDIR: [u8; 8] = [20, 0, 17, 15, 8, 6, 21, 1];

/// Direction from a wallmounted node to the node it hangs on.
pub const WALLMOUNTED_DIRS: [I16Vec3; 8] = [
    I16Vec3::Y,
    I16Vec3::NEG_Y,
    I16Vec3::X,
    I16Vec3::NEG_X,
    I16Vec3::Z,
    I16Vec3::NEG_Z,
    I16Vec3::Y,
    I16Vec3::NEG_Y,
];

/// "Front" direction of each facedir.
pub const FACEDIR_DIRS: [I16Vec3; 24] = [
    I16Vec3::Z,
    I16Vec3::X,
    I16Vec3::NEG_Z,
    I16Vec3::NEG_X,
    I16Vec3::NEG_Y,
    I16Vec3::X,
    I16Vec3::Y,
    I16Vec3::NEG_X,
    I16Vec3::Y,
    I16Vec3::X,
    I16Vec3::NEG_Y,
    I16Vec3::NEG_X,
    I16Vec3::Z,
    I16Vec3::NEG_Y,
    I16Vec3::NEG_Z,
    I16Vec3::Y,
    I16Vec3::Z,
    I16Vec3::Y,
    I16Vec3::NEG_Z,
    I16Vec3::NEG_Y,
    I16Vec3::Z,
    I16Vec3::NEG_X,
    I16Vec3::NEG_Z,
    I16Vec3::X,
];

const LIQUID_LEVEL_MASK: u8 = 0x07;
pub const LIQUID_LEVEL_SOURCE: u8 = LIQUID_LEVEL_MASK + 1;
const LEVELED_MASK: u8 = 0x7F;

pub fn is_facedir(t: ParamType2) -> bool {
    matches!(t, ParamType2::FaceDir | ParamType2::ColoredFaceDir)
}
pub fn is_fourdir(t: ParamType2) -> bool {
    matches!(t, ParamType2::FourDir | ParamType2::ColoredFourDir)
}
pub fn is_wallmounted(t: ParamType2) -> bool {
    matches!(t, ParamType2::WallMounted | ParamType2::ColoredWallMounted)
}

/// Rotation 0..24 of a node. Wallmounted nodes only count when asked for.
pub fn face_dir(n: MapNode, def: &NodeDef, allow_wallmounted: bool) -> u8 {
    let t = def.param_type_2;
    if is_facedir(t) {
        (n.param2 & 0x1F) % 24
    } else if is_fourdir(t) {
        n.param2 & 0x03
    } else if allow_wallmounted && is_wallmounted(t) {
        WALLMOUNTED_TO_FACEDIR[(n.param2 & 0x07) as usize]
    } else {
        0
    }
}

/// Wallmounted face 0..8. Plant-like nodes without the param type stand on the floor.
pub fn wall_mounted(n: MapNode, def: &NodeDef) -> u8 {
    if is_wallmounted(def.param_type_2) {
        n.param2 & 0x07
    } else if matches!(
        def.drawtype,
        DrawType::Signlike | DrawType::Torchlike | DrawType::Plantlike | DrawType::PlantlikeRooted
    ) {
        1
    } else {
        0
    }
}

pub fn wall_mounted_dir(n: MapNode, def: &NodeDef) -> I16Vec3 {
    WALLMOUNTED_DIRS[wall_mounted(n, def) as usize]
}

/// Rotation in steps of 1.5 degrees, 0..240.
pub fn deg_rotate(n: MapNode, def: &NodeDef) -> u8 {
    match def.param_type_2 {
        ParamType2::DegRotate => n.param2 % 240,
        ParamType2::ColoredDegRotate => 10 * ((n.param2 & 0x1F) % 24),
        _ => 0,
    }
}

/// Fill level of a liquid (0..8) or leveled node (0..127).
pub fn level(n: MapNode, def: &NodeDef) -> u8 {
    if def.liquid_type == LiquidType::Source {
        return LIQUID_LEVEL_SOURCE;
    }
    if def.param_type_2 == ParamType2::FlowingLiquid || def.liquid_type == LiquidType::Flowing {
        return n.param2 & LIQUID_LEVEL_MASK;
    }
    if def.param_type_2 == ParamType2::Leveled {
        let l = n.param2 & LEVELED_MASK;
        if l != 0 {
            return l;
        }
    }
    def.leveled.min(def.leveled_max)
}

const REGULAR: Aabb = Aabb::new(Vec3::splat(-BS / 2.0), Vec3::splat(BS / 2.0));

fn rotated(b: Aabb, f: impl Fn(Vec3) -> Vec3) -> Aabb {
    Aabb::new(f(b.min), f(b.max)).repaired()
}

fn rotate_facedir(mut b: Aabb, facedir: u8) -> Aabb {
    // Not repaired in between: each corner is rotated twice first.
    let mut turn = |f: &dyn Fn(Vec3) -> Vec3| {
        b.min = f(b.min);
        b.max = f(b.max);
    };
    match facedir & 0x03 {
        1 => turn(&|v| rotate_xz(v, -90.0)),
        2 => turn(&|v| rotate_xz(v, 180.0)),
        3 => turn(&|v| rotate_xz(v, 90.0)),
        _ => {}
    }
    match facedir >> 2 {
        1 => turn(&|v| rotate_yz(v, 90.0)),
        2 => turn(&|v| rotate_yz(v, -90.0)),
        3 => turn(&|v| rotate_xy(v, -90.0)),
        4 => turn(&|v| rotate_xy(v, 90.0)),
        5 => turn(&|v| rotate_xy(v, -180.0)),
        _ => {}
    }
    b.repaired()
}

/// Boxes of `nodebox` as they stand for node `n`, relative to the node centre.
///
/// `neighbors` has one bit per connected side: top 1, bottom 2, front 4, left 8,
/// back 16, right 32.
pub fn transform_node_box(
    n: MapNode,
    def: &NodeDef,
    nodebox: &NodeBox,
    neighbors: u8,
    out: &mut Vec<Aabb>,
) {
    match nodebox {
        NodeBox::Regular => out.push(REGULAR),
        NodeBox::Fixed(boxes) => {
            let facedir = face_dir(n, def, true);
            out.extend(boxes.iter().map(|b| rotate_facedir(*b, facedir)));
        }
        NodeBox::Leveled(boxes) => {
            let facedir = face_dir(n, def, true);
            let top = (-0.5 + level(n, def) as f32 / 64.0) * BS;
            out.extend(boxes.iter().map(|b| {
                let mut b = *b;
                b.max.y = top;
                rotate_facedir(b, facedir)
            }));
        }
        NodeBox::WallMounted { top, bottom, side } => out.push(match wall_mounted(n, def) {
            0 => *top,
            6 => rotated(*top, |v| rotate_xz(v, 90.0)),
            1 => *bottom,
            7 => rotated(*bottom, |v| rotate_xz(v, -90.0)),
            wall => {
                let angle = match wall {
                    2 => 180.0,
                    3 => 0.0,
                    4 => -90.0,
                    _ => 90.0,
                };
                rotated(*side, |v| rotate_xz(v, angle))
            }
        }),
        NodeBox::Connected { fixed, boxes } => {
            out.extend_from_slice(fixed);
            for side in 0..6 {
                out.extend_from_slice(if neighbors & (1 << side) != 0 {
                    &boxes.connect[side]
                } else {
                    &boxes.disconnected[side]
                });
            }
            if neighbors == 0 {
                out.extend_from_slice(&boxes.disconnected_all);
            }
            if neighbors < 4 {
                out.extend_from_slice(&boxes.disconnected_sides);
            }
        }
    }
}

fn is_connected_nodebox(def: &NodeDef) -> bool {
    def.drawtype == DrawType::NodeBox && matches!(def.node_box, NodeBox::Connected { .. })
}

/// Whether the connected nodebox `from` joins `to` on `face` (a neighbour bit).
pub fn nodebox_connects(defs: &NodeDefs, from: MapNode, to: MapNode, face: u8) -> bool {
    let f1 = defs.get(from.content);
    if !is_connected_nodebox(f1) || !f1.connects_to.contains(&to.content) {
        return false;
    }
    let f2 = defs.get(to.content);
    if is_connected_nodebox(f2) {
        return f2.connects_to.contains(&from.content);
    }
    if f2.connect_sides == 0 {
        return true;
    }
    let face = if (is_facedir(f2.param_type_2) || is_fourdir(f2.param_type_2)) && face >= 4 {
        // Bits 4, 8, 16, 32 are a ring; a rotated node shows an earlier side of it.
        let side = face.trailing_zeros() as u8 - 2;
        4 << ((side + 4 - (to.param2 & 0x03)) % 4)
    } else {
        face
    };
    f2.connect_sides & face != 0
}

/// Offsets of the six neighbours in the order of the neighbour bits.
pub const NEIGHBOR_BIT_DIRS: [I16Vec3; 6] =
    [I16Vec3::Y, I16Vec3::NEG_Y, I16Vec3::NEG_Z, I16Vec3::NEG_X, I16Vec3::Z, I16Vec3::X];

/// Bits of the sides on which a connected nodebox has something to join.
pub fn neighbors(map: &Map, defs: &NodeDefs, p: I16Vec3, n: MapNode) -> u8 {
    if !is_connected_nodebox(defs.get(n.content)) {
        return 0;
    }
    let mut bits = 0;
    for (i, d) in NEIGHBOR_BIT_DIRS.iter().enumerate() {
        let n2 = map.node(p.saturating_add(*d));
        if nodebox_connects(defs, n, n2, 1 << i) {
            bits |= 1 << i;
        }
    }
    bits
}

/// Boxes used for rendering `NodeBox` nodes.
pub fn node_boxes(n: MapNode, def: &NodeDef, neighbors: u8, out: &mut Vec<Aabb>) {
    transform_node_box(n, def, &def.node_box, neighbors, out);
}

pub fn selection_boxes(n: MapNode, def: &NodeDef, neighbors: u8, out: &mut Vec<Aabb>) {
    transform_node_box(n, def, &def.selection_box, neighbors, out);
}

pub fn collision_boxes(n: MapNode, def: &NodeDef, neighbors: u8, out: &mut Vec<Aabb>) {
    // The reference looks at the "fixed" list only, so a collision box of another
    // kind falls back to the node box.
    let own = match &def.collision_box {
        NodeBox::Fixed(b) | NodeBox::Leveled(b) => !b.is_empty(),
        NodeBox::Connected { fixed, .. } => !fixed.is_empty(),
        NodeBox::Regular | NodeBox::WallMounted { .. } => false,
    };
    let nodebox = if own { &def.collision_box } else { &def.node_box };
    transform_node_box(n, def, nodebox, neighbors, out);
}

/// How far selection boxes of any node reach, in whole nodes around their own.
///
/// Pointing has to look at that many nodes around the line of sight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectionReach {
    union: Aabb,
    pub min: IVec3,
    pub max: IVec3,
}

impl Default for SelectionReach {
    fn default() -> Self {
        SelectionReach { union: Aabb::default(), min: IVec3::ZERO, max: IVec3::ZERO }
    }
}

impl SelectionReach {
    pub fn of(defs: &NodeDefs) -> Self {
        let mut union = Aabb::default();
        for (_, def) in defs.iter() {
            add_box_union(&mut union, def);
        }
        // A server could send absurd boxes; searching more nodes than this per step
        // would only freeze the client.
        let limit = |v: f32| v.clamp(-16.0, 16.0) as i32;
        let lo = |v: f32| limit((v / BS + 0.5).floor());
        let hi = |v: f32| limit((v / BS - 0.5).ceil());
        SelectionReach {
            union,
            min: IVec3::new(lo(union.min.x), lo(union.min.y), lo(union.min.z)),
            max: IVec3::new(hi(union.max.x), hi(union.max.y), hi(union.max.z)),
        }
    }

    /// Union of all selection boxes in BS space.
    pub fn bounds(&self) -> Aabb {
        self.union
    }
}

fn add_box_union(union: &mut Aabb, def: &NodeDef) {
    let add_all = |list: &[Aabb], u: &mut Aabb| list.iter().for_each(|b| include_box(u, *b));
    match &def.selection_box {
        NodeBox::Regular => include_box(union, REGULAR),
        NodeBox::Fixed(list) | NodeBox::Leveled(list) => {
            let mut own = Aabb::default();
            add_all(list, &mut own);
            if matches!(def.selection_box, NodeBox::Leveled(_)) {
                own.max.y = BS / 2.0;
            }
            if is_facedir(def.param_type_2) || is_fourdir(def.param_type_2) {
                let m = own.min.abs().max(own.max.abs()).max_element();
                include_box(union, Aabb::new(Vec3::splat(-m), Vec3::splat(m)));
            } else {
                include_box(union, own);
            }
        }
        NodeBox::WallMounted { top, bottom, side } => {
            include_box(union, *top);
            include_box(union, *bottom);
            let m = side.min.x.abs().max(side.min.z.abs()).max(side.max.x.abs()).max(side.max.z.abs());
            include_point(union, Vec3::new(-m, side.min.y, -m));
            include_point(union, Vec3::new(m, side.max.y, m));
        }
        NodeBox::Connected { fixed, boxes } => {
            add_all(fixed, union);
            for side in 0..6 {
                add_all(&boxes.connect[side], union);
                add_all(&boxes.disconnected[side], union);
            }
            add_all(&boxes.disconnected_all, union);
            add_all(&boxes.disconnected_sides, union);
        }
    }
}
