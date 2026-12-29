//! What param2 means for a node, and its node boxes (`mapnode.cpp`, `nodedef.cpp`).
use crate::dirs::{Rot, WALLMOUNTED_TO_FACEDIR, wall};
use glam::Vec3;
use ruanti_types::{Aabb, BS, DrawType, LiquidType, MapNode, NodeBox, NodeDef, ParamType2 as P2};

fn is_facedir(p: P2) -> bool {
    matches!(p, P2::FaceDir | P2::ColoredFaceDir)
}
fn is_fourdir(p: P2) -> bool {
    matches!(p, P2::FourDir | P2::ColoredFourDir)
}
pub(crate) fn is_wallmounted(p: P2) -> bool {
    matches!(p, P2::WallMounted | P2::ColoredWallMounted)
}

/// Facedir 0..24, or 0 when the node does not turn.
pub(crate) fn facedir(n: MapNode, f: &NodeDef) -> u8 {
    if is_facedir(f.param_type_2) {
        (n.param2 & 0x1F) % 24
    } else if is_fourdir(f.param_type_2) {
        n.param2 & 3
    } else {
        0
    }
}

/// Like [`facedir`], but also converts wallmounted directions.
pub(crate) fn facedir_or_wall(n: MapNode, f: &NodeDef) -> u8 {
    if is_wallmounted(f.param_type_2) {
        WALLMOUNTED_TO_FACEDIR[(n.param2 & 7) as usize]
    } else {
        facedir(n, f)
    }
}

pub(crate) fn wallmounted(n: MapNode, f: &NodeDef) -> u8 {
    if is_wallmounted(f.param_type_2) {
        n.param2 & 7
    } else if matches!(
        f.drawtype,
        DrawType::Signlike | DrawType::Torchlike | DrawType::Plantlike | DrawType::PlantlikeRooted
    ) {
        wall::YN
    } else {
        wall::YP
    }
}

/// Rotation in steps of 1.5 degrees.
pub(crate) fn degrotate(n: MapNode, f: &NodeDef) -> u8 {
    match f.param_type_2 {
        P2::DegRotate => n.param2 % 240,
        P2::ColoredDegRotate => 10 * ((n.param2 & 0x1F) % 24),
        _ => 0,
    }
}

fn level(n: MapNode, f: &NodeDef) -> u8 {
    if f.liquid_type == LiquidType::Source {
        return 8;
    }
    if f.param_type_2 == P2::FlowingLiquid || f.liquid_type == LiquidType::Flowing {
        return n.param2 & 7;
    }
    if f.param_type_2 == P2::Leveled && n.param2 & 0x7F != 0 {
        return n.param2 & 0x7F;
    }
    f.leveled.min(f.leveled_max)
}

/// Whether the connected node box of `from` reaches out to `to`. `face` is the bit of the side,
/// in the order top, bottom, front, left, back, right.
pub(crate) fn nodebox_connects(
    from: MapNode,
    f1: &NodeDef,
    to: MapNode,
    f2: &NodeDef,
    face: u8,
) -> bool {
    let connected = |f: &NodeDef| {
        f.drawtype == DrawType::NodeBox && matches!(f.node_box, NodeBox::Connected { .. })
    };
    if !connected(f1) || !f1.connects_to.contains(&to.content) {
        return false;
    }
    if connected(f2) {
        // Does not check whether a back connection exists, only that it is allowed.
        return f2.connects_to.contains(&from.content);
    }
    if f2.connect_sides == 0 {
        // A plain node: always connect.
        return true;
    }
    let mut face = face;
    if (is_facedir(f2.param_type_2) || is_fourdir(f2.param_type_2)) && face >= 4 {
        // Turn the side into the other node's frame. Only turns around Y are supported.
        let turned: [u8; 4] = match face {
            4 => [4, 32, 16, 8],
            8 => [8, 4, 32, 16],
            16 => [16, 8, 4, 32],
            _ => [32, 16, 8, 4],
        };
        face = turned[(to.param2 & 3) as usize];
    }
    f2.connect_sides & face != 0
}

/// Appends the node's boxes, turned by param2.
pub(crate) fn node_boxes(n: MapNode, f: &NodeDef, neighbors: u8, out: &mut Vec<Aabb>) {
    let both = |b: Aabb, r: &dyn Fn(&mut Vec3)| {
        let mut b = b;
        r(&mut b.min);
        r(&mut b.max);
        b.repaired()
    };
    match &f.node_box {
        NodeBox::Regular => {
            out.push(Aabb::new(Vec3::splat(-BS / 2.0), Vec3::splat(BS / 2.0)));
        }
        NodeBox::Fixed(boxes) | NodeBox::Leveled(boxes) => {
            let leveled = matches!(f.node_box, NodeBox::Leveled(_));
            let facedir = facedir_or_wall(n, f);
            let turn = match facedir & 3 {
                1 => Some(Rot::deg(-90.0)),
                2 => Some(Rot::deg(180.0)),
                3 => Some(Rot::deg(90.0)),
                _ => None,
            };
            let tilt = match facedir >> 2 {
                1 | 4 => Some(Rot::deg(90.0)),
                2 | 3 => Some(Rot::deg(-90.0)),
                5 => Some(Rot::deg(-180.0)),
                _ => None,
            };
            let around_x = matches!(facedir >> 2, 1 | 2);
            out.extend(boxes.iter().map(|b| {
                let mut b = *b;
                if leveled {
                    b.max.y = (-0.5 + level(n, f) as f32 / 64.0) * BS;
                }
                both(b, &|p| {
                    if let Some(r) = turn {
                        r.xz(p);
                    }
                    if let Some(r) = tilt {
                        if around_x { r.yz(p) } else { r.xy(p) }
                    }
                })
            }));
        }
        NodeBox::WallMounted { top, bottom, side } => {
            let w = wallmounted(n, f);
            out.push(match w {
                wall::YP => *top,
                wall::YN => *bottom,
                wall::S1 => both(*top, &|p| Rot::deg(90.0).xz(p)),
                wall::S2 => both(*bottom, &|p| Rot::deg(-90.0).xz(p)),
                _ => {
                    let r = Rot::deg(match w {
                        wall::XP => 180.0,
                        wall::ZN => 90.0,
                        wall::ZP => -90.0,
                        _ => 0.0,
                    });
                    both(*side, &|p| r.xz(p))
                }
            });
        }
        NodeBox::Connected { fixed, boxes } => {
            out.extend_from_slice(fixed);
            for i in 0..6 {
                let on = neighbors & (1 << i) != 0;
                out.extend_from_slice(if on {
                    &boxes.connect[i]
                } else {
                    &boxes.disconnected[i]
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
