//! Drawtypes made of boxes.
use super::*;
use crate::dirs::{CONNECTION_DIRS, DIRS_18};
use crate::node::{is_wallmounted, node_boxes, nodebox_connects};
use ruanti_types::{AlphaMode, NodeBox, ParamType2};

const HALF: f32 = BS / 2.0;

const fn aabb(x1: f32, y1: f32, z1: f32, x2: f32, y2: f32, z2: f32) -> Aabb {
    Aabb::new(Vec3::new(x1, y1, z1), Vec3::new(x2, y2, z2))
}

impl<'a> Generator<'a> {
    pub(super) fn allfaces(&mut self, c: &Current<'a>) {
        let b = Aabb::new(Vec3::splat(-HALF), Vec3::splat(HALF));
        self.cuboid(c, b, &c.face_tiles(), None, 0);
    }

    pub(super) fn fencelike(&mut self, c: &Current<'a>) {
        const POST: f32 = BS / 8.0;
        const BAR: f32 = BS / 16.0;
        const LEN: f32 = BS / 2.0 - POST;
        #[rustfmt::skip]
        const POST_UV: BoxUvs = [
            0.375, 0.375, 0.625, 0.625,
            0.375, 0.375, 0.625, 0.625,
            0.000, 0.000, 0.250, 1.000,
            0.250, 0.000, 0.500, 1.000,
            0.500, 0.000, 0.750, 1.000,
            0.750, 0.000, 1.000, 1.000,
        ];
        #[rustfmt::skip]
        const X_UV: BoxUvs = [
            0.000, 0.125, 1.000, 0.250,
            0.000, 0.250, 1.000, 0.375,
            0.375, 0.375, 0.500, 0.500,
            0.625, 0.625, 0.750, 0.750,
            0.000, 0.500, 1.000, 0.625,
            0.000, 0.875, 1.000, 1.000,
        ];
        #[rustfmt::skip]
        const Z_UV: BoxUvs = [
            0.1875, 0.0625, 0.3125, 0.3125,
            0.2500, 0.0625, 0.3750, 0.3125,
            0.0000, 0.5625, 1.0000, 0.6875,
            0.0000, 0.3750, 1.0000, 0.5000,
            0.3750, 0.3750, 0.5000, 0.5000,
            0.6250, 0.6250, 0.7500, 0.7500,
        ];
        // Fences never show cracks.
        let bar = DrawTile {
            crack: [false; 2],
            ..c.tile(0)
        };
        let post = DrawTile { rotation: 1, ..bar };
        self.cuboid(
            c,
            aabb(-POST, -HALF, -POST, POST, HALF, POST),
            &[post],
            Some(&POST_UV),
            0,
        );
        // Two bars to each post in +X and +Z. The other two directions are theirs.
        for (dir, uvs) in [(IVec3::X, &X_UV), (IVec3::Z, &Z_UV)] {
            if self.def_and_visual(self.neighbor(c, dir)).1.drawtype != DrawType::Fencelike {
                continue;
            }
            for y in [BS / 4.0, -BS / 4.0] {
                let (a, b) = (HALF - LEN, HALF + LEN);
                let b = if dir == IVec3::X {
                    aabb(a, y - BAR, -BAR, b, y + BAR, BAR)
                } else {
                    aabb(-BAR, y - BAR, a, BAR, y + BAR, b)
                };
                self.cuboid(c, b, &[bar], Some(uvs), 0);
            }
        }
    }

    pub(super) fn glasslike_framed(&mut self, c: &Current<'a>) {
        const A: f32 = HALF;
        const G: f32 = A - 0.03;
        const B: f32 = 0.876 * HALF;
        const EDGES: [Aabb; 12] = [
            aabb(B, B, -A, A, A, A),
            aabb(-A, B, -A, -B, A, A),
            aabb(B, -A, -A, A, -B, A),
            aabb(-A, -A, -A, -B, -B, A),
            aabb(B, -A, B, A, A, A),
            aabb(B, -A, -A, A, A, -B),
            aabb(-A, -A, B, -B, A, A),
            aabb(-A, -A, -A, -B, A, -B),
            aabb(-A, B, B, A, A, A),
            aabb(-A, -A, B, A, -B, A),
            aabb(-A, -A, -A, A, -B, -B),
            aabb(-A, B, -A, A, A, -B),
        ];
        // For each edge the two nodes beside it and the one diagonally across.
        const EDGE_NEIGHBORS: [[usize; 3]; 12] = [
            [1, 2, 7],
            [1, 5, 6],
            [4, 2, 15],
            [4, 5, 14],
            [2, 0, 11],
            [2, 3, 13],
            [5, 0, 10],
            [5, 3, 12],
            [0, 1, 8],
            [0, 4, 16],
            [3, 4, 17],
            [3, 1, 9],
        ];

        let is_tank = c.f.param_type_2 == ParamType2::GlasslikeLiquidLevel;
        let param2 = if is_tank { c.n.param2 } else { 0 };
        let merge_h = param2 & 128 == 0;
        let merge_v = param2 & 64 == 0;
        let level = param2 & 63;

        // Which neighbours this node grows together with.
        let joined: [bool; 18] = std::array::from_fn(|i| {
            let d = DIRS_18[i];
            let wanted = match (merge_h, merge_v) {
                (true, true) => true,
                (true, false) => d.y == 0,
                (false, true) => d.x == 0 && d.z == 0,
                (false, false) => false,
            };
            wanted && self.neighbor(c, d).content == c.n.content
        });

        let frame = c.face_tile(0);
        for (b, [n1, n2, across]) in EDGES.iter().zip(EDGE_NEIGHBORS) {
            let hidden = if joined[across] {
                joined[n1] && joined[n2]
            } else {
                joined[n1] != joined[n2]
            };
            if !hidden {
                self.cuboid(c, *b, &[frame], Some(&box_uvs(b)), 0);
            }
        }

        let glass = c.face_tile(1);
        for (face, joined) in joined[..6].iter().enumerate() {
            if !joined {
                self.glass_face(c, &glass, face, G);
            }
        }

        if level > 0 && c.v.has_special(0) {
            let height = (level as f32 / 63.0) * 2.0 - 1.0;
            let r = |i: usize| if joined[i] { G } else { B };
            let b = aabb(-r(5), -r(4), -r(3), r(2), r(1) * height, r(0));
            self.cuboid(c, b, &[c.special_tile(0, false)], Some(&box_uvs(&b)), 0);
        }
    }

    pub(super) fn nodebox(&mut self, c: &Current<'a>) {
        let tiles = c.face_tiles();
        let p2 = c.f.param_type_2;
        let turned = is_wallmounted(p2)
            || matches!(
                p2,
                ParamType2::FaceDir
                    | ParamType2::ColoredFaceDir
                    | ParamType2::FourDir
                    | ParamType2::ColoredFourDir
            );
        let leveled = p2 == ParamType2::Leveled;
        let connected = matches!(c.f.node_box, NodeBox::Connected { .. });

        let (mut solid, mut same, mut connections) = (0u8, 0u8, 0u8);
        for i in 0..6 {
            let bit = 1 << i;
            let n2 = self.neighbor(c, FACE_DIRS[i]);
            if n2.content == c.n.content
                && (!turned || c.n.param2 == n2.param2)
                && (!leveled || c.n.param2 <= n2.param2)
            {
                same |= bit;
            }
            if self.visuals.get(n2.content).drawtype == DrawType::Normal {
                solid |= bit;
            }
            if connected {
                let n2 = self.neighbor(c, CONNECTION_DIRS[i]);
                if nodebox_connects(c.n, c.f, n2, self.defs.get(n2.content), bit) {
                    connections |= bit;
                }
            }
        }

        let mut boxes = std::mem::take(&mut self.boxes);
        boxes.clear();
        node_boxes(c.n, c.f, connections, &mut boxes);
        let mut masks: Vec<u8> = boxes
            .iter()
            .map(|b| hidden_faces(b, c.v.alpha, solid, same))
            .collect();
        let blended = |t: &DrawTile| t.tile.layers[0].is_some_and(|l| l.material.is_transparent());
        if tiles.iter().any(blended) {
            split_boxes(&mut boxes, &mut masks);
        }
        for (b, mask) in boxes.iter().zip(masks) {
            self.cuboid(c, *b, &tiles, Some(&box_uvs(b)), mask);
        }
        self.boxes = boxes;
    }
}

/// Faces at the edge of the node that a neighbour covers: a solid one, or in opaque boxes that
/// span the whole node also another of the same kind.
fn hidden_faces(b: &Aabb, alpha: AlphaMode, solid: u8, same: u8) -> u8 {
    let (lo, hi) = (b.min.to_array(), b.max.to_array());
    if hi.iter().any(|&v| v > HALF) || lo.iter().any(|&v| v < -HALF) {
        return 0;
    }
    let mut touching = 0u8;
    // Masks go in face order: Y, X, Z.
    for (i, axis) in [1, 0, 2].into_iter().enumerate() {
        touching |= ((hi[axis] == HALF) as u8) << (2 * i);
        touching |= ((lo[axis] == -HALF) as u8) << (2 * i + 1);
    }
    let mut spanning = 0;
    if alpha == AlphaMode::Opaque {
        for pair in [3, 12, 48] {
            if touching & pair == pair {
                spanning |= pair;
            }
        }
    }
    (touching & solid) | (spanning & same)
}

/// Cuts boxes where others begin or end, so that blended faces can be sorted by distance.
fn split_boxes(boxes: &mut Vec<Aabb>, masks: &mut Vec<u8>) {
    for (axis, mask_axis) in [(0, 1), (1, 0), (2, 2)] {
        let mask_pos = 1u8 << (mask_axis * 2);
        let mask_neg = mask_pos << 1;
        let mut cuts: Vec<f32> = (0..8).map(|i| (2 * i - 7) as f32 * 0.5 * BS).collect();
        cuts.extend(boxes.iter().flat_map(|b| [b.min[axis], b.max[axis]]));
        // The new boxes are cut as well, but never more than 100 in all.
        let mut i = 0;
        while i < boxes.len() && i < 100 {
            for &cut in &cuts {
                if boxes[i].min[axis] < cut - 1.0e-3 && boxes[i].max[axis] > cut + 1.0e-3 {
                    let mut rest = boxes[i];
                    rest.min[axis] = cut;
                    boxes[i].max[axis] = cut;
                    boxes.push(rest);
                    masks.push(masks[i] | mask_neg);
                    masks[i] |= mask_pos;
                }
            }
            i += 1;
        }
    }
}
