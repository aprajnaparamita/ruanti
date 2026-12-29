//! Full cubes: normal nodes, liquid sources, and the base of rooted plants.
use super::*;
use ruanti_types::{CONTENT_AIR, CONTENT_IGNORE};

impl<'a> Generator<'a> {
    pub(super) fn solid(&mut self, c: &Current<'a>) {
        let is_liquid = c.v.drawtype == DrawType::Liquid;
        for face in 0..6 {
            let step = self.offset(FACE_DIRS[face]);
            let beside = c.index.wrapping_add_signed(step);
            let n2 = self.nodes[beside];
            if n2.content == c.n.content || n2.content == CONTENT_IGNORE {
                continue;
            }
            let mut culling = c.v.drawtype == DrawType::Normal;
            let keep_top = is_liquid && face == 0 && self.waves_uncover_top(c, beside);
            if n2.content != CONTENT_AIR {
                let (f2, v2) = self.def_and_visual(n2);
                if v2.solidness == 2 && !keep_top {
                    continue;
                }
                if is_liquid {
                    if c.f.same_liquid_render(f2) {
                        continue;
                    }
                    culling = !keep_top && (v2.solidness != 0 || v2.visual_solidness != 0);
                }
            }

            let mut tile = c.face_tile(face);
            if culling {
                tile.culling = Some(true);
            }
            let half = Vec3::splat(0.5 * BS);
            let cube = Aabb::new(c.origin - half, c.origin + half);
            let mut vertices = box_face(face, &cube, None, &tile, c.p);
            let mut indices = &QUAD_02;
            if self.set.smooth_lighting {
                // Light comes from the layer of nodes in front of the face.
                let lights = FACE_CORNERS[face].map(|corner| {
                    let mut steps = self.corner_steps(corner);
                    steps[[1, 1, 0, 0, 2, 2][face]] = -step;
                    self.corner_light(beside, steps)
                });
                for (v, light) in vertices.iter_mut().zip(lights) {
                    v.color = encode_light(light, c.f.light_source);
                }
                indices = split(lights);
            } else {
                let light = self.set.light.face(c.n, c.f, n2, self.defs.get(n2.content));
                let color = encode_light(light, c.f.light_source);
                vertices.iter_mut().for_each(|v| v.color = color);
            }
            if !c.emits() {
                vertices
                    .iter_mut()
                    .for_each(|v| shade_face(&mut v.color, face));
            }
            self.out.append(&tile, &vertices, indices);
        }
    }

    /// Whether waves can pull this liquid's surface down far enough to show that its top face is
    /// missing: true if anything see-through is next to the node above.
    fn waves_uncover_top(&self, c: &Current, above: usize) -> bool {
        if c.f.waving != 3 || !self.set.waving_water {
            return false;
        }
        [FACE_DIRS[2], FACE_DIRS[3], FACE_DIRS[4], FACE_DIRS[5]]
            .iter()
            .any(|&d| {
                let (f, v) =
                    self.def_and_visual(self.nodes[above.wrapping_add_signed(self.offset(d))]);
                let translucent = v.solidness == 0 && v.visual_solidness == 0;
                let same_flowing =
                    v.drawtype == DrawType::FlowingLiquid && c.f.same_liquid_render(f);
                translucent && !same_flowing
            })
    }
}
