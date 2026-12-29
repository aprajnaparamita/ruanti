//! Marks around the pointed thing, and the edges of map blocks.

use crate::FxVertex;
use glam::{I16Vec3, Vec3};
use ruanti_types::{Aabb, BS, Color};

/// Pairs of vertices, one pair per line; `uv` is not used.
/// [`CameraFrame::widen_lines`](crate::CameraFrame::widen_lines) makes thick ones.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lines {
    pub vertices: Vec<FxVertex>,
}

impl Lines {
    pub fn clear(&mut self) {
        self.vertices.clear();
    }

    pub fn push(&mut self, a: Vec3, b: Vec3, color: Color) {
        self.vertices.extend([a, b].map(|p| FxVertex::new(p, [0.0; 2], color)));
    }

    /// The twelve edges of a box, turned by `rotate` and moved to `position`.
    fn push_box(&mut self, b: &Aabb, rotate: impl Fn(Vec3) -> Vec3, position: Vec3, color: Color) {
        let corner = |i: usize| {
            let pick = |bit: usize, axis: usize| if i & bit != 0 { b.max[axis] } else { b.min[axis] };
            rotate(Vec3::new(pick(4, 0), pick(1, 1), pick(2, 2))) + position
        };
        const EDGES: [(usize, usize); 12] = [
            (5, 1), (1, 3), (3, 7), (7, 5), (0, 2), (2, 6), (6, 4), (4, 0), (1, 0), (3, 2), (7, 6),
            (5, 4),
        ];
        for (from, to) in EDGES {
            self.push(corner(from), corner(to), color);
        }
    }

    /// Outline of the pointed thing.
    ///
    /// `boxes` are relative to `position`, which like the result is in whatever space the
    /// caller draws in. `rotation` is that of the object if it has the property
    /// `rotate_selectionbox`, otherwise the identity. `setting` is the player's
    /// `selectionbox_color` (black by default) and `light` comes from
    /// `ruanti_sim::raycast::highlight_color`. Lines are `selectionbox_width` pixels wide, 2 by
    /// default.
    pub fn push_selection(
        &mut self,
        boxes: &[Aabb],
        position: Vec3,
        rotation: &ruanti_sim::math::Rotation,
        setting: Color,
        light: Color,
    ) {
        let f = |a: u8, b: u8| (a as u32 * b as u32 / 255) as u8;
        let color = Color::argb(
            255,
            f(setting.r(), light.r()),
            f(setting.g(), light.g()),
            f(setting.b(), light.b()),
        );
        for b in boxes {
            self.push_box(b, |v| rotation.rotate(v), position, color);
        }
    }

    /// Edges of the map blocks around the player: red where a mesh ends, yellow elsewhere.
    ///
    /// `radius` is 0 for the player's own block. `block` is the one the player stands in and
    /// `mesh_chunk` the number of blocks per mesh along an axis. Relative to the camera offset.
    pub fn push_block_bounds(
        &mut self,
        block: I16Vec3,
        radius: u16,
        mesh_chunk: u16,
        camera_offset: I16Vec3,
    ) {
        // More would be millions of lines.
        let radius = radius.min(100) as i32;
        let chunk = mesh_chunk.max(1) as i32;
        let base = (block.as_vec3() * 16.0 - camera_offset.as_vec3()) * BS - BS / 2.0;
        let b = block.as_ivec3();
        let size = 16.0 * BS;
        let (low, high) = (-radius as f32 * size, (1 + radius) as f32 * size);
        for x in -radius..=radius + 1 {
            for y in -radius..=radius + 1 {
                let color = |bx: i32, by: i32| {
                    if (x + bx) % chunk == 0 && (y + by) % chunk == 0 {
                        Color::argb(255, 255, 0, 0)
                    } else {
                        Color::argb(255, 255, 255, 0)
                    }
                };
                let (u, v) = (x as f32 * size, y as f32 * size);
                let (z, y, x) = (Vec3::new, |u, w, v| Vec3::new(u, w, v), |w, u, v| Vec3::new(w, u, v));
                self.push(base + z(u, v, low), base + z(u, v, high), color(b.x, b.y));
                self.push(base + y(u, low, v), base + y(u, high, v), color(b.x, b.z));
                self.push(base + x(low, u, v), base + x(high, u, v), color(b.y, b.z));
            }
        }
    }
}

/// The glow around the pointed thing, for players with `node_highlighting = halo`: six quads
/// with the texture `halo.png`, alpha blended, filtered linearly, culled from behind. Only the
/// texture's alpha counts, not that of the vertices.
///
/// Relative to the thing's position, before its rotation. The hovered face is brighter.
/// `None` when nothing is pointed at.
pub fn halo_mesh(boxes: &[Aabb], hovered_normal: Vec3, light: Color) -> Option<[FxVertex; 24]> {
    const EXPAND: f32 = 0.5;
    let mut all = *boxes.first()?;
    for b in boxes {
        all = Aabb::new(all.min.min(b.min), all.max.max(b.max));
    }
    let (min, max) = (all.min - EXPAND, all.max + EXPAND);
    let bright = |c: u8| (c as f64 * 1.5).min(255.0) as u8;
    let face_color = Color::argb(0, bright(light.r()), bright(light.g()), bright(light.b()));

    // Each face from its upper left corner clockwise; true picks the maximum.
    const T: bool = true;
    const F: bool = false;
    const FACES: [(Vec3, [[bool; 3]; 4]); 6] = [
        (Vec3::Y, [[F, T, T], [T, T, T], [T, T, F], [F, T, F]]),
        (Vec3::NEG_Y, [[F, F, F], [T, F, F], [T, F, T], [F, F, T]]),
        (Vec3::X, [[T, T, F], [T, T, T], [T, F, T], [T, F, F]]),
        (Vec3::NEG_X, [[F, T, T], [F, T, F], [F, F, F], [F, F, T]]),
        (Vec3::Z, [[T, T, T], [F, T, T], [F, F, T], [T, F, T]]),
        (Vec3::NEG_Z, [[F, T, F], [T, T, F], [T, F, F], [F, F, F]]),
    ];
    const UVS: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    Some(std::array::from_fn(|i| {
        let (normal, corners) = FACES[i / 4];
        let c = corners[i % 4];
        let pick = |a: usize| if c[a] { max[a] } else { min[a] };
        let color = if normal == hovered_normal { face_color } else { light };
        FxVertex::new(Vec3::new(pick(0), pick(1), pick(2)), UVS[i % 4], color)
    }))
}
