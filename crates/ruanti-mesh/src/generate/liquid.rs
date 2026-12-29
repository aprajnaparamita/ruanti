//! Flowing liquids.
use super::*;
use crate::visuals::normalize;
use ruanti_types::{CONTENT_AIR, CONTENT_IGNORE};

#[derive(Clone, Copy, Default)]
struct Neighbor {
    content: u16,
    /// Height of the surface, -0.5..=0.5.
    level: f32,
    same: bool,
    top_same: bool,
}

struct Liquid {
    flowing: u16,
    source: u16,
    top_same: bool,
    /// By z, then x, from -1 to 1.
    around: [[Neighbor; 3]; 3],
    /// Surface height at the node's corners, by z, then x.
    corners: [[f32; 2]; 2],
}

impl Liquid {
    fn is_same(&self, content: u16) -> bool {
        content == self.flowing || content == self.source
    }

    fn corner(&self, z: usize, x: usize) -> f32 {
        let mut sum = 0.0;
        let mut count = 0;
        let mut air = 0;
        for n in [
            self.around[z][x],
            self.around[z][x + 1],
            self.around[z + 1][x],
            self.around[z + 1][x + 1],
        ] {
            // A liquid with more on top, or a source, is full.
            if n.top_same || n.content == self.source {
                return 0.5;
            }
            if n.content == self.flowing {
                sum += n.level;
                count += 1;
            } else if n.content == CONTENT_AIR {
                air += 1;
            }
        }
        if air >= 2 {
            -0.5 + 0.2 / BS
        } else if count > 0 {
            sum / count as f32
        } else {
            0.0
        }
    }
}

impl<'a> Generator<'a> {
    pub(super) fn liquid(&mut self, c: &mut Current<'a>) {
        let top = c.special_tile(0, false);
        let side = c.special_tile(1, false);
        let above = self.neighbor(c, FACE_DIRS[0]);
        let below = self.neighbor(c, FACE_DIRS[1]);
        let mut l = Liquid {
            flowing: c.f.liquid_alternative_flowing_id,
            source: c.f.liquid_alternative_source_id,
            top_same: false,
            around: Default::default(),
            corners: Default::default(),
        };
        l.top_same = l.is_same(above.content);
        let draw_bottom =
            !l.is_same(below.content) && self.visuals.get(below.content).solidness <= 1;

        if !self.set.smooth_lighting {
            let table = &self.set.light;
            let mut light = table.interior(c.n, c.f, 0);
            let f_above = self.defs.get(above.content);
            if c.emits() {
                let e = table.decode(c.f.light_source);
                light = LightPair {
                    day: light.day.max(e),
                    night: light.night.max(e),
                };
            } else if self.visuals.info(above.content).has_light {
                light = table.interior(above, f_above, 0);
            }
            c.flat = encode_light(light, c.f.light_source);
        }

        self.look_around(c, &mut l);
        l.corners = [
            [l.corner(0, 0), l.corner(0, 1)],
            [l.corner(1, 0), l.corner(1, 1)],
        ];

        self.liquid_sides(c, &l, &side);
        if !l.top_same {
            self.liquid_top(c, &l, &top);
        }
        if draw_bottom {
            let h = BS / 2.0;
            let at = [
                (-h, -h, 0.0, 0.0),
                (h, -h, 1.0, 0.0),
                (h, h, 1.0, 1.0),
                (-h, h, 0.0, 1.0),
            ];
            let vertices = at.map(|(x, z, u, v)| {
                let pos = Vec3::new(x, -h, z);
                Vertex {
                    pos: pos + c.origin,
                    uv: Vec2::new(u, v),
                    color: self.color_at(c, pos),
                    ..Default::default()
                }
            });
            self.out.append(&top, &vertices, &QUAD_02);
        }
    }

    fn look_around(&self, c: &Current, l: &mut Liquid) {
        let range = self.defs.get(l.flowing).liquid_range.clamp(1, 8);
        for z in 0..3 {
            for x in 0..3 {
                let d = IVec3::new(x as i32 - 1, 0, z as i32 - 1);
                let n = self.neighbor(c, d);
                let mut out = Neighbor {
                    content: n.content,
                    level: -0.5,
                    ..Default::default()
                };
                if n.content != CONTENT_IGNORE {
                    if n.content == l.source {
                        out.same = true;
                        out.level = 0.5;
                    } else if n.content == l.flowing {
                        out.same = true;
                        let level = (n.param2 & 7).saturating_sub(8 - range);
                        out.level = -0.5 + (level as f32 + 0.5) / range as f32;
                    }
                    out.top_same = l.is_same(self.neighbor(c, d + IVec3::Y).content);
                }
                l.around[z][x] = out;
            }
        }
    }

    fn liquid_sides(&mut self, c: &Current, l: &Liquid, tile: &DrawTile) {
        // Direction, and the two corners (x, z) of the face.
        const FACES: [(IVec3, [(usize, usize); 2]); 4] = [
            (FACE_DIRS[2], [(1, 1), (1, 0)]),
            (FACE_DIRS[3], [(0, 0), (0, 1)]),
            (FACE_DIRS[4], [(0, 1), (1, 1)]),
            (FACE_DIRS[5], [(1, 0), (0, 0)]),
        ];
        for (dir, corners) in FACES {
            let n = l.around[(dir.z + 1) as usize][(dir.x + 1) as usize];
            // Between two nodes of the same liquid there is only a face if this one goes on
            // above and the other does not.
            if n.same && (!l.top_same || n.top_same) {
                continue;
            }
            if self.visuals.get(n.content).solidness == 2 {
                continue;
            }
            let vertices = [(0, 1), (1, 1), (1, 0), (0, 0)].map(|(u, v): (usize, u8)| {
                let (x, z) = corners[u];
                let level = l.corners[z][x];
                let mut tv = v as f32;
                let y = if v == 1 {
                    if n.same { level } else { -0.5 }
                } else if l.top_same {
                    0.5
                } else {
                    tv += 0.5 - level;
                    level
                };
                let pos = Vec3::new(x as f32 - 0.5, y, z as f32 - 0.5) * BS;
                Vertex {
                    pos: pos + c.origin,
                    normal: dir.as_vec3(),
                    uv: Vec2::new(u as f32, tv),
                    color: self.color_at(c, pos),
                    layer: 0,
                }
            });
            self.out.append(tile, &vertices, &QUAD_02);
        }
    }

    fn liquid_top(&mut self, c: &Current, l: &Liquid, tile: &DrawTile) {
        let k = &l.corners;
        // Slope: positive when flowing towards +Z and +X.
        let dz = (k[0][0] + k[0][1]) - (k[1][0] + k[1][1]);
        let dx = (k[0][0] + k[1][0]) - (k[0][1] + k[1][1]);

        // The texture scrolls along +Z, so turn it into the direction of the flow, and shift it
        // to continue across nodes.
        let mut dir = Vec2::new(dx, dz);
        let len = dir.x * dir.x + dir.y * dir.y;
        dir = if len == 0.0 {
            Vec2::X
        } else {
            dir * (1.0 / len.sqrt())
        };
        let turn = |v: Vec2| Vec2::new(dir.x * v.x - dir.y * v.y, dir.y * v.x + dir.x * v.y);
        let at = self.input.first_node() + c.p;
        let mut shift = turn(Vec2::new(at.z as f32, at.x as f32));
        shift -= shift.floor();
        let half = Vec2::splat(0.5);

        // Corners as (x, z), clockwise from above.
        let mut vertices = [(0usize, 1usize), (1, 1), (1, 0), (0, 0)].map(|(x, z)| {
            let normal = if self.set.water_reflections {
                let n = &l.around;
                let level = |z: usize, x: usize| n[z][x].level;
                let dx =
                    0.5 * (level(z, x) - level(z, x + 1) + level(z + 1, x) - level(z + 1, x + 1));
                let dz =
                    0.5 * (level(z, x) - level(z + 1, x) + level(z, x + 1) - level(z + 1, x + 1));
                normalize(Vec3::new(dx, 1.0, dz))
            } else {
                normalize(Vec3::new(dx, 1.0, dz))
            };
            let pos = Vec3::new(
                if x == 1 { BS / 2.0 } else { -BS / 2.0 },
                k[z][x] * BS,
                if z == 1 { BS / 2.0 } else { -BS / 2.0 },
            );
            Vertex {
                pos: pos + c.origin,
                normal,
                uv: turn(Vec2::new(x as f32, z as f32) - half) + half + shift,
                color: self.color_at(c, pos),
                layer: 0,
            }
        });
        let uv = vertices[0].uv;
        vertices[0].uv = vertices[2].uv;
        vertices[2].uv = uv;
        self.out.append(tile, &vertices, &QUAD_02);
    }
}
