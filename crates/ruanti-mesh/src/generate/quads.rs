//! Drawtypes made of flat quads, and meshes.
use super::*;
use crate::dirs::{DIRS_18, MeshRot, Plane, Rot, WALLMOUNTED_TO_FACEDIR, wall};
use crate::node::{degrotate, facedir, is_wallmounted, wallmounted};
use ruanti_types::{CONTENT_AIR, CONTENT_IGNORE, ParamType2 as P2};

const HALF: f32 = BS / 2.0;

const fn v(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

/// Luanti's `PseudoRandom`.
struct PseudoRandom(i32);

impl PseudoRandom {
    fn next(&mut self) -> u32 {
        self.0 = (self.0 as u32).wrapping_mul(1103515245).wrapping_add(12345) as i32;
        (self.0 / 65536) as u32 % 32768
    }
    /// One of 16 steps in 0..1.
    fn sixteenth(&mut self) -> f64 {
        (self.next() % 16) as f64 / 16.0
    }
}

struct Plant {
    offset: Vec3,
    scale: f32,
    rotation: f32,
    random_y: bool,
    faces: i32,
    height: f32,
}

impl<'a> Generator<'a> {
    pub(super) fn glasslike(&mut self, c: &Current<'a>) {
        let tile = c.tile(0);
        for (face, &dir) in DIRS_18[..6].iter().enumerate() {
            if self.neighbor(c, dir).content != c.n.content {
                self.glass_face(c, &tile, face, HALF);
            }
        }
    }

    /// A full face in the direction `DIRS_18[face]`, `depth` from the centre.
    pub(super) fn glass_face(&mut self, c: &Current, tile: &DrawTile, face: usize, depth: f32) {
        let mut q = [
            v(-HALF, HALF, -depth),
            v(HALF, HALF, -depth),
            v(HALF, -HALF, -depth),
            v(-HALF, -HALF, -depth),
        ];
        let r = Rot::deg([180.0, 90.0, 90.0, 0.0, -90.0, -90.0][face]);
        for p in &mut q {
            if matches!(face, 1 | 4) {
                r.yz(p)
            } else {
                r.xz(p)
            }
        }
        self.quad(c, tile, q, DIRS_18[face], 1.0);
    }

    pub(super) fn torchlike(&mut self, c: &Current<'a>) {
        let w = wallmounted(c.n, c.f);
        let tile = match w {
            wall::YP | wall::S1 => 1,
            wall::YN | wall::S2 => 0,
            _ => 2,
        };
        let tile = DrawTile {
            culling: Some(false),
            ..c.tile(tile)
        };
        let size = HALF * c.f.visual_scale;
        let mut q = [
            v(-size, size, 0.0),
            v(size, size, 0.0),
            v(size, -size, 0.0),
            v(-size, -size, 0.0),
        ];
        let shift = match w {
            wall::YP | wall::S1 => v(0.0, -size + HALF, 0.0),
            wall::YN | wall::S2 => v(0.0, size - HALF, 0.0),
            _ => v(-size + HALF, 0.0, 0.0),
        };
        let r = Rot::deg(match w {
            wall::YP | wall::S2 => -45.0,
            wall::YN | wall::S1 => 45.0,
            wall::XN => 180.0,
            wall::ZP => 90.0,
            wall::ZN => -90.0,
            _ => 0.0,
        });
        for p in &mut q {
            *p += shift;
            r.xz(p);
        }
        self.quad(c, &tile, q, IVec3::ZERO, 1.0);
    }

    pub(super) fn signlike(&mut self, c: &Current<'a>) {
        let tile = DrawTile {
            culling: Some(false),
            ..c.tile(0)
        };
        let x = HALF - BS / 16.0;
        let size = HALF * c.f.visual_scale;
        let mut q = [
            v(x, size, size),
            v(x, size, -size),
            v(x, -size, -size),
            v(x, -size, size),
        ];
        let w = wallmounted(c.n, c.f);
        for p in &mut q {
            match w {
                wall::YP => Rot::deg(90.0).xy(p),
                wall::YN => Rot::deg(-90.0).xy(p),
                wall::XN => Rot::deg(180.0).xz(p),
                wall::ZP => Rot::deg(90.0).xz(p),
                wall::ZN => Rot::deg(-90.0).xz(p),
                wall::S1 => {
                    Rot::deg(90.0).xy(p);
                    Rot::deg(90.0).xz(p);
                }
                wall::S2 => {
                    Rot::deg(-90.0).xy(p);
                    Rot::deg(-90.0).xz(p);
                }
                _ => {}
            }
        }
        self.quad(c, &tile, q, IVec3::ZERO, 1.0);
    }

    fn plant_quad(
        &mut self,
        c: &Current,
        tile: &DrawTile,
        plant: &mut Plant,
        rotation: f32,
        shift: f32,
        shift_top_only: bool,
    ) {
        let s = plant.scale;
        let top = (-HALF as f64 + 2.0 * s as f64 * plant.height as f64) as f32;
        let mut q = [
            v(-s, top, 0.0),
            v(s, top, 0.0),
            v(s, -HALF, 0.0),
            v(-s, -HALF, 0.0),
        ];
        if plant.random_y {
            let seed = plant.faces | c.p.x << 16 | c.p.z << 8 | c.p.y << 24;
            plant.faces += 1;
            plant.offset.y = (-BS as f64 * (PseudoRandom(seed).sixteenth() * 0.125)) as f32;
        }
        for p in &mut q[..if shift_top_only { 2 } else { 4 }] {
            p.z += shift;
        }
        let r = Rot::deg((rotation + plant.rotation) as f64);
        for p in &mut q {
            r.xz(p);
            *p += plant.offset;
        }
        let quarter = Rot::deg(90.0);
        let back = Rot::deg(-90.0);
        let half = Rot::deg(180.0);
        let w = wallmounted(c.n, c.f);
        for p in &mut q {
            match w {
                wall::YP => {
                    half.yz(p);
                    half.xz(p);
                }
                wall::XP => quarter.xy(p),
                wall::XN => {
                    back.xy(p);
                    half.yz(p);
                }
                wall::ZP => {
                    back.yz(p);
                    quarter.xy(p);
                }
                wall::ZN => {
                    quarter.yz(p);
                    quarter.xy(p);
                }
                _ => {}
            }
        }
        self.quad(c, tile, q, IVec3::ZERO, plant.height);
    }

    pub(super) fn plantlike(&mut self, c: &Current<'a>, tile: &DrawTile, rooted: bool) {
        let mut plant = Plant {
            offset: Vec3::ZERO,
            scale: HALF * c.f.visual_scale,
            rotation: 0.0,
            random_y: false,
            faces: 0,
            height: 1.0,
        };
        let param2 = c.n.param2;
        let mut style = 0;
        match c.f.param_type_2 {
            P2::MeshOptions => {
                style = param2 & 7;
                if param2 & 0x10 != 0 {
                    #[expect(clippy::approx_constant, reason = "the same digits as in Luanti")]
                    const SQRT_2: f64 = 1.41421;
                    plant.scale = (plant.scale as f64 * SQRT_2) as f32;
                }
                if param2 & 8 != 0 {
                    let mut rng = PseudoRandom(c.p.x << 8 | c.p.z | c.p.y << 16);
                    let mut next = || (BS as f64 * (rng.sixteenth() * 0.29 - 0.145)) as f32;
                    plant.offset.x = next();
                    plant.offset.z = next();
                }
                plant.random_y = param2 & 0x20 != 0;
            }
            P2::DegRotate | P2::ColoredDegRotate => {
                plant.rotation = 1.5 * degrotate(c.n, c.f) as f32;
            }
            P2::Leveled => plant.height = param2 as f32 / 16.0,
            _ => {}
        }
        if rooted {
            match wallmounted(c.n, c.f) {
                wall::YP => plant.offset.y += BS * 2.0,
                wall::XN | wall::XP | wall::ZN | wall::ZP => {
                    plant.offset.x -= BS;
                    plant.offset.y += BS;
                }
                _ => {}
            }
        }
        // Rotations, shift, and whether only the top is shifted.
        let (turns, shift, top_only): (&[f32], f32, bool) = match style {
            0 => (&[46.0, -44.0], 0.0, false),
            1 => (&[91.0, 1.0], 0.0, false),
            2 => (&[121.0, 241.0, 1.0], 0.0, false),
            3 => (&[1.0, 91.0, 181.0, 271.0], BS / 4.0, false),
            4 => (&[1.0, 91.0, 181.0, 271.0], -BS / 2.0, true),
            _ => (&[], 0.0, false),
        };
        for &r in turns {
            self.plant_quad(c, tile, &mut plant, r, shift, top_only);
        }
    }

    pub(super) fn plantlike_rooted(&mut self, c: &mut Current<'a>) {
        self.solid(c);
        let tile = c.special_tile(0, c.cracked);
        // The plant stands in the node above and takes its light.
        c.p.y += 1;
        c.origin.y += BS;
        c.index = c.index.wrapping_add_signed(self.offset(IVec3::Y));
        if self.set.smooth_lighting {
            c.frame = self.light_frame(c.index);
        } else {
            let above = self.nodes[c.index];
            let light = self
                .set
                .light
                .interior(above, self.defs.get(above.content), 0);
            c.flat = encode_light(light, c.f.light_source);
        }
        self.plantlike(c, &tile, true);
    }

    pub(super) fn firelike(&mut self, c: &Current<'a>) {
        let tile = c.tile(0);
        let near: [bool; 6] = std::array::from_fn(|i| {
            let n = self.neighbor(c, DIRS_18[i]).content;
            n != CONTENT_IGNORE && n != CONTENT_AIR && n != c.n.content
        });
        let basic = near[4] || near == [false; 6];
        let hanging = near[1];
        const LEAN: f64 = 0.4 * BS as f64;
        const DOWN: (f64, f64) = (0.47 * BS as f64, 0.484 * BS as f64);
        // Flames on the walls, or along the ceiling.
        for (side, turn) in [(0, 0.0), (5, 90.0), (3, 180.0), (2, 270.0)] {
            if basic || near[side] {
                self.fire_quad(c, &tile, turn, -10.0, LEAN as f32, 0.0);
            } else if hanging {
                self.fire_quad(c, &tile, turn, 70.0, DOWN.0 as f32, DOWN.1 as f32);
            }
        }
        if basic {
            self.fire_quad(c, &tile, 45.0, 0.0, 0.0, 0.0);
            self.fire_quad(c, &tile, -45.0, 0.0, 0.0, 0.0);
        }
    }

    fn fire_quad(&mut self, c: &Current, tile: &DrawTile, turn: f64, lean: f64, out: f32, up: f32) {
        let s = HALF * c.f.visual_scale;
        let top = -HALF + s * 2.0;
        let mut q = [
            v(-s, top, 0.0),
            v(s, top, 0.0),
            v(s, -HALF, 0.0),
            v(-s, -HALF, 0.0),
        ];
        let (lean, turn) = (Rot::deg(lean), Rot::deg(turn));
        for p in &mut q {
            lean.yz(p);
            p.z += out;
            turn.xz(p);
            p.y += up;
        }
        self.quad(c, tile, q, IVec3::ZERO, 1.0);
    }

    fn is_same_rail(&self, c: &Current, d: IVec3) -> bool {
        let n = self.neighbor(c, d);
        if n.content == c.n.content {
            return true;
        }
        let v = self.visuals.get(n.content);
        v.drawtype == DrawType::Raillike && v.rail_group == c.v.rail_group
    }

    pub(super) fn raillike(&mut self, c: &Current<'a>) {
        const DIRS: [IVec3; 4] = [IVec3::Z, IVec3::NEG_Z, IVec3::NEG_X, IVec3::X];
        const SLOPE: [i32; 4] = [0, 180, 90, -90];
        // Tile (straight, curved, junction, cross) and angle by connections: +Z, -Z, -X, +X.
        const KINDS: [(usize, i32); 16] = [
            (0, 0),
            (0, 0),
            (0, 0),
            (0, 0),
            (0, 90),
            (1, 180),
            (1, 270),
            (2, 180),
            (0, 90),
            (1, 90),
            (1, 0),
            (2, 0),
            (0, 90),
            (2, 90),
            (2, 270),
            (3, 0),
        ];
        let mut code = 0;
        let mut slope = None;
        for (i, d) in DIRS.into_iter().enumerate() {
            let above = self.is_same_rail(c, d + IVec3::Y);
            if above {
                slope = Some(SLOPE[i]);
            }
            if above || self.is_same_rail(c, d) || self.is_same_rail(c, d - IVec3::Y) {
                code |= 1 << i;
            }
        }
        let (tile, angle) = slope.map_or(KINDS[code], |a| (0, a));
        let tile = DrawTile {
            culling: Some(false),
            ..c.tile(tile)
        };
        const OFFSET: f32 = BS / 64.0;
        let top = if slope.is_some() { HALF } else { -HALF };
        let mut q = [
            v(-HALF, top + OFFSET, HALF),
            v(HALF, top + OFFSET, HALF),
            v(HALF, -HALF + OFFSET, -HALF),
            v(-HALF, -HALF + OFFSET, -HALF),
        ];
        if angle != 0 {
            let r = Rot::deg(angle as f64);
            q.iter_mut().for_each(|p| r.xz(p));
        }
        self.quad(c, &tile, q, IVec3::ZERO, 1.0);
    }

    pub(super) fn mesh(&mut self, c: &Current<'a>) {
        let Some(parts) = &c.v.mesh else { return };
        let turn = match c.f.param_type_2 {
            p if is_wallmounted(p) => {
                MeshRot::facedir(WALLMOUNTED_TO_FACEDIR[wallmounted(c.n, c.f) as usize])
            }
            P2::DegRotate | P2::ColoredDegRotate => match degrotate(c.n, c.f) {
                0 => MeshRot::default(),
                d => MeshRot::default().then(Plane::Xz, 1.5 * d as f32),
            },
            _ => MeshRot::facedir(facedir(c.n, c.f)),
        };
        let mut vertices = Vec::new();
        for part in parts.iter() {
            let tile = c.tile(part.texture_slot.min(5) as usize);
            vertices.clear();
            vertices.extend(part.positions.iter().zip(&part.normals).zip(&part.uvs).map(
                |((p, normal), uv)| {
                    let (pos, normal) = (turn.apply(*p), turn.apply(*normal));
                    let mut color = if self.set.smooth_lighting {
                        let light = c.frame.at(pos).pair(normal.y.max(0.0));
                        encode_light(light, c.f.light_source)
                    } else {
                        c.flat
                    };
                    if !c.emits() {
                        apply_face_shading(&mut color, normal);
                    }
                    Vertex {
                        pos: pos + c.origin,
                        normal,
                        uv: *uv,
                        color,
                        layer: 0,
                    }
                },
            ));
            self.out.append(&tile, &vertices, &part.indices);
        }
    }
}
