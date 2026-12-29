//! The mesh generator (`content_mapblock.cpp` and the light functions of `mapblock_mesh.cpp`).
mod boxes;
mod liquid;
mod quads;
mod solid;

use crate::collector::{Collector, DrawTile, QUAD_02, QUAD_13};
use crate::dirs::{FACE_DIRS, FACEDIR_TILES};
use crate::input::MeshInput;
use crate::light::{LightPair, LightTable, apply_face_shading, encode_light, round_u8};
use crate::node::facedir_or_wall;
use crate::visibility;
use crate::visuals::{NodeVisual, NodeVisuals, cell};
use glam::{IVec3, Vec2, Vec3};
use ruanti_types::{
    Aabb, BS, BlockMesh, Color, DrawType, LIGHT_SUN, MapNode, NodeDef, NodeDefs, Vertex,
};

/// The settings that change meshes. A change needs all meshes made again.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshSettings {
    pub smooth_lighting: bool,
    /// Gives liquid surfaces normals that differ between corners.
    pub water_reflections: bool,
    /// Keeps liquid surfaces under solid nodes, which waves would uncover.
    pub waving_water: bool,
    pub light: LightTable,
    pub ambient_occlusion_gamma: f32,
}

impl Default for MeshSettings {
    fn default() -> Self {
        MeshSettings {
            smooth_lighting: true,
            water_reflections: false,
            waving_water: false,
            light: LightTable::default(),
            ambient_occlusion_gamma: 1.8,
        }
    }
}

/// Makes the mesh of a snapshot.
pub fn generate(
    input: &MeshInput,
    defs: &NodeDefs,
    visuals: &NodeVisuals,
    settings: &MeshSettings,
) -> BlockMesh {
    let center = Vec3::splat((input.side() as f32 * 0.5 - 0.5) * BS);
    let mut g = Generator::new(input, defs, visuals, settings, Collector::new(center, true));
    g.run();
    let visibility = visibility::through(input, &g.cells);
    BlockMesh {
        block: input.block,
        center,
        radius: g.out.radius_sq.sqrt(),
        visibility,
        buffers: g.out.into_buffers(),
    }
}

/// Runs the generator for a single node in the open, in full light and with flat lighting.
pub(crate) fn single_node(
    node: MapNode,
    defs: &NodeDefs,
    visuals: &NodeVisuals,
    bake_color: bool,
) -> Collector {
    let settings = MeshSettings {
        smooth_lighting: false,
        ..Default::default()
    };
    let input = MeshInput::single(MapNode {
        param1: 0xFF,
        ..node
    });
    let out = Collector::new(Vec3::ZERO, bake_color);
    let mut g = Generator::new(&input, defs, visuals, &settings, out);
    g.run();
    g.out
}

/// Corner index of each vertex of each face. Bits: 4 is +X, 2 is +Y, 1 is +Z.
const FACE_CORNERS: [[u8; 4]; 6] = [
    [3, 7, 6, 2],
    [0, 4, 5, 1],
    [6, 7, 5, 4],
    [3, 2, 0, 1],
    [7, 3, 1, 5],
    [2, 6, 4, 0],
];

/// Shade factors of [`apply_face_shading`] matter only for faces that are not +Y.
fn shade_face(color: &mut [u8; 4], face: usize) {
    if face != 0 {
        apply_face_shading(color, FACE_DIRS[face].as_vec3());
    }
}

/// Texture coordinates of the two opposite corners of each face.
type BoxUvs = [f32; 24];

/// Texture coordinates as if the box were cut out of a full node.
fn box_uvs(b: &Aabb) -> BoxUvs {
    let [x1, y1, z1] = b.min.to_array().map(|v| v / BS + 0.5);
    let [x2, y2, z2] = b.max.to_array().map(|v| v / BS + 0.5);
    #[rustfmt::skip]
    let uvs = [
        x1, 1.0 - z2, x2, 1.0 - z1,
        x1, z1, x2, z2,
        z1, 1.0 - y2, z2, 1.0 - y1,
        1.0 - z2, 1.0 - y2, 1.0 - z1, 1.0 - y1,
        1.0 - x2, 1.0 - y2, 1.0 - x1, 1.0 - y1,
        x1, 1.0 - y2, x2, 1.0 - y1,
    ];
    uvs
}

/// One face of a box, without colours.
fn box_face(
    face: usize,
    b: &Aabb,
    uvs: Option<&BoxUvs>,
    tile: &DrawTile,
    at: IVec3,
) -> [Vertex; 4] {
    let uv = uvs.map_or([0.0, 0.0, 1.0, 1.0], |t| {
        [
            t[face * 4],
            t[face * 4 + 1],
            t[face * 4 + 2],
            t[face * 4 + 3],
        ]
    });
    let corners = [(0, 1), (2, 1), (2, 3), (0, 3)];
    let normal = FACE_DIRS[face].as_vec3();
    std::array::from_fn(|j| {
        let c = FACE_CORNERS[face][j];
        let pos = Vec3::new(
            if c & 4 != 0 { b.max.x } else { b.min.x },
            if c & 2 != 0 { b.max.y } else { b.min.y },
            if c & 1 != 0 { b.max.z } else { b.min.z },
        );
        let (u, v) = (uv[corners[j].0], uv[corners[j].1]);
        let mut uv = match tile.rotation {
            1 => Vec2::new(1.0 - v, u),
            2 => Vec2::new(1.0 - u, 1.0 - v),
            3 => Vec2::new(v, 1.0 - u),
            _ => Vec2::new(u, v),
        };
        if tile.tile.world_aligned {
            uv = world_aligned_uv(face, uv, tile.scale(), at);
        }
        Vertex {
            pos,
            normal,
            uv,
            color: [0; 4],
            layer: 0,
        }
    })
}

/// Picks the node's part of a texture that spans `scale` nodes.
fn world_aligned_uv(face: usize, uv: Vec2, scale: i32, at: IVec3) -> Vec2 {
    let factor = 1.0 / scale as f32;
    let (x, y) = match face {
        0 | 1 => (at.x, at.z),
        2 | 3 => (at.z, at.y),
        _ => (at.x, at.y),
    };
    let (x, y) = ((x % scale) as f32, (y % scale) as f32);
    let last = (scale - 1) as f32;
    // Texture axes that run against the world's.
    let x = if matches!(face, 3 | 4) { last - x } else { x };
    let y = if face != 1 { last - y } else { y };
    Vec2::new((uv.x + x) * factor, (uv.y + y) * factor)
}

/// Splits a quad along the diagonal whose ends are lit more alike.
fn split(lights: [LightPair; 4]) -> &'static [u32; 6] {
    if lights[1].diff(lights[3]) < lights[0].diff(lights[2]) {
        &QUAD_13
    } else {
        &QUAD_02
    }
}

/// Light at the eight corners of a node.
#[derive(Clone, Copy, Default)]
struct LightFrame {
    day: [f32; 8],
    night: [f32; 8],
    /// Daylight, or full sunlight if the vertical edge of this corner is in the sun.
    boosted: [f32; 8],
}

/// Light at a point, before rounding.
#[derive(Clone, Copy, Default)]
struct LightInfo {
    day: f32,
    night: f32,
    boosted: f32,
}

impl LightInfo {
    fn pair(&self, sunlight_boost: f32) -> LightPair {
        LightPair::from_f32(
            (1.0 - sunlight_boost) * self.day + sunlight_boost * self.boosted,
            self.night,
        )
    }
}

impl LightFrame {
    /// Interpolates between the corners. `pos` is relative to the node centre; lighting is
    /// extrapolated for up to one node outside.
    fn at(&self, pos: Vec3) -> LightInfo {
        let [x, y, z] = pos
            .to_array()
            .map(|v| ((v / BS) as f64 + 0.5).clamp(-1.0, 2.0) as f32);
        let mut out = LightInfo::default();
        for k in 0..8 {
            let dx = if k & 4 != 0 { x } else { 1.0 - x };
            let dy = if k & 2 != 0 { y } else { 1.0 - y };
            let dz = if k & 1 != 0 { z } else { 1.0 - z };
            let w = dx * dy * dz;
            out.day += w * self.day[k];
            out.night += w * self.night[k];
            out.boosted += w * self.boosted[k];
        }
        out
    }
}

/// The node being drawn.
#[derive(Clone, Copy)]
struct Current<'a> {
    /// Relative to the first node.
    p: IVec3,
    index: usize,
    origin: Vec3,
    n: MapNode,
    f: &'a NodeDef,
    v: &'a NodeVisual,
    color: Color,
    cracked: bool,
    frame: LightFrame,
    /// Colour with flat lighting.
    flat: [u8; 4],
}

impl<'a> Current<'a> {
    fn tile(&self, i: usize) -> DrawTile<'a> {
        DrawTile {
            tile: &self.v.tiles[i],
            rotation: 0,
            node_color: self.color,
            culling: None,
            crack: [self.cracked; 2],
        }
    }

    /// The tile on a face (in [`FACE_DIRS`] order) after turning the node by param2.
    fn face_tile(&self, face: usize) -> DrawTile<'a> {
        let (tile, turns) = FACEDIR_TILES[facedir_or_wall(self.n, self.f) as usize][face];
        let t = self.tile(tile as usize);
        DrawTile {
            rotation: if t.tile.world_aligned { 0 } else { turns },
            ..t
        }
    }

    fn face_tiles(&self) -> [DrawTile<'a>; 6] {
        std::array::from_fn(|face| self.face_tile(face))
    }

    fn special_tile(&self, i: usize, crack: bool) -> DrawTile<'a> {
        let tile = &self.v.special_tiles[i];
        // The crack goes on the topmost layer only.
        let top = tile.layers.iter().rposition(Option::is_some);
        DrawTile {
            tile,
            rotation: 0,
            node_color: self.color,
            culling: None,
            crack: std::array::from_fn(|l| crack && top == Some(l)),
        }
    }

    fn emits(&self) -> bool {
        self.f.light_source != 0
    }
}

struct Generator<'a> {
    input: &'a MeshInput,
    nodes: &'a [MapNode],
    strides: [isize; 3],
    defs: &'a NodeDefs,
    visuals: &'a NodeVisuals,
    set: &'a MeshSettings,
    /// Brightness factors for 5, 6 and 7 occluded neighbours.
    occlusion: [f32; 3],
    /// Light and opacity of every node of the snapshot, see [`cell`].
    cells: Vec<u32>,
    crack: Option<IVec3>,
    out: Collector,
    boxes: Vec<Aabb>,
}

impl<'a> Generator<'a> {
    fn new(
        input: &'a MeshInput,
        defs: &'a NodeDefs,
        visuals: &'a NodeVisuals,
        set: &'a MeshSettings,
        out: Collector,
    ) -> Self {
        let gamma = set.ambient_occlusion_gamma.clamp(0.25, 4.0);
        let table = &set.light;
        let cells = input
            .nodes()
            .iter()
            .map(|n| {
                let info = visuals.info(n.content);
                let (day, night) = if info.has_light {
                    (n.param1 & 15, n.param1 >> 4)
                } else {
                    (0, 0)
                };
                let (day, night) = (day.max(info.light_source), night.max(info.light_source));
                let sun = if day == LIGHT_SUN { cell::SUN } else { 0 };
                info.cell | sun | table.decode(day) as u32 | (table.decode(night) as u32) << 8
            })
            .collect();
        Generator {
            input,
            nodes: input.nodes(),
            strides: input.strides(),
            defs,
            visuals,
            set,
            occlusion: [0.75f32, 0.5, 0.25].map(|v| v.powf((1.0 / gamma as f64) as f32)),
            cells,
            crack: input.crack.map(|c| c.as_ivec3()),
            out,
            boxes: Vec::new(),
        }
    }

    fn run(&mut self) {
        let side = self.input.side() as i32;
        let around = FACE_DIRS.map(|d| self.offset(d));
        for z in 0..side {
            for y in 0..side {
                if self.out.is_full() {
                    return;
                }
                let row = self.input.index(IVec3::new(0, y, z));
                for (index, x) in (row..).zip(0..side) {
                    let info = self.visuals.info(self.nodes[index].content);
                    let covers = |step: isize| {
                        let c = self.cells[index.wrapping_add_signed(step)];
                        c & (cell::OPAQUE | cell::IGNORE) != 0
                    };
                    if info.invisible || info.cube && around.into_iter().all(covers) {
                        continue;
                    }
                    self.draw_node(IVec3::new(x, y, z), index);
                }
            }
        }
    }

    fn draw_node(&mut self, p: IVec3, index: usize) {
        let n = self.nodes[index];
        let v = self.visuals.get(n.content);
        let mut c = Current {
            p,
            index,
            origin: p.as_vec3() * BS,
            n,
            f: self.defs.get(n.content),
            v,
            color: v.node_color(n.param2),
            cracked: self.crack == Some(p),
            frame: LightFrame::default(),
            flat: [0; 4],
        };
        if matches!(v.drawtype, DrawType::Normal | DrawType::Liquid) {
            return self.solid(&c);
        }
        if self.set.smooth_lighting {
            c.frame = self.light_frame(index);
        } else {
            c.flat = encode_light(self.set.light.interior(n, c.f, 0), c.f.light_source);
        }
        match v.drawtype {
            DrawType::FlowingLiquid => self.liquid(&mut c),
            DrawType::Glasslike => self.glasslike(&c),
            DrawType::GlasslikeFramed => self.glasslike_framed(&c),
            DrawType::AllFaces => self.allfaces(&c),
            DrawType::Torchlike => self.torchlike(&c),
            DrawType::Signlike => self.signlike(&c),
            DrawType::Plantlike => {
                let tile = c.tile(0);
                self.plantlike(&c, &tile, false);
            }
            DrawType::PlantlikeRooted => self.plantlike_rooted(&mut c),
            DrawType::Firelike => self.firelike(&c),
            DrawType::Fencelike => self.fencelike(&c),
            DrawType::Raillike => self.raillike(&c),
            DrawType::NodeBox => self.nodebox(&c),
            DrawType::Mesh => self.mesh(&c),
            // Drawn above, or replaced when the visuals were made.
            DrawType::Normal
            | DrawType::Liquid
            | DrawType::Airlike
            | DrawType::AllFacesOptional
            | DrawType::GlasslikeFramedOptional => {}
        }
    }

    fn offset(&self, d: IVec3) -> isize {
        d.x as isize * self.strides[0]
            + d.y as isize * self.strides[1]
            + d.z as isize * self.strides[2]
    }

    fn neighbor(&self, c: &Current, d: IVec3) -> MapNode {
        self.nodes[c.index.wrapping_add_signed(self.offset(d))]
    }

    fn def_and_visual(&self, n: MapNode) -> (&'a NodeDef, &'a NodeVisual) {
        (self.defs.get(n.content), self.visuals.get(n.content))
    }

    /// Light at one corner of a node, from the eight nodes around the corner. `x`, `y` and `z`
    /// lead from the node to its neighbours on the corner's side.
    fn corner_light(&self, index: usize, [x, y, z]: [isize; 3]) -> LightPair {
        #[derive(Default)]
        struct Sum {
            day: u32,
            night: u32,
            count: u32,
            occluded: i32,
            source: u32,
            sun: bool,
        }
        let mut sum = Sum::default();
        // Returns whether light passes through the node.
        let mut add = |offset: isize| {
            let c = self.cells[index.wrapping_add_signed(offset)];
            if c & cell::IGNORE != 0 {
                return true;
            }
            sum.source = sum.source.max(c >> cell::SOURCE_SHIFT);
            if c & cell::LIT != 0 {
                sum.sun |= c & cell::SUN != 0;
                sum.day += c & 0xFF;
                sum.night += c >> 8 & 0xFF;
                sum.count += 1;
            } else {
                sum.occluded += 1;
            }
            c & cell::PROPAGATES != 0
        };
        add(0);
        let open = [add(x), add(y), add(z)];
        // The nodes reached over two others, and whether both of those block the light.
        let edges = [
            (x + y, !open[0] && !open[1]),
            (x + z, !open[0] && !open[2]),
            (y + z, !open[1] && !open[2]),
        ];
        // Hidden nodes count as occluding without being looked at.
        let mut hidden = 0;
        let mut corner_open = false;
        for (offset, blocked) in edges {
            if blocked {
                hidden += 1;
            } else if add(offset) {
                corner_open = true;
            }
        }
        if !corner_open {
            hidden += 1;
        } else if add(x + y + z) {
            // Light wraps around the corner and reaches the hidden nodes after all.
            hidden = 0;
            for (offset, blocked) in edges {
                if blocked {
                    add(offset);
                }
            }
        }
        let occluded = sum.occluded + hidden;

        let average = |v: u32| v.checked_div(sum.count).unwrap_or(0);
        let mut day = if sum.sun { 255 } else { average(sum.day) } as u8;
        let mut night = average(sum.night) as u8;
        // Nodes that emit light brighten their surroundings and undo the occlusion.
        let source = self.set.light.decode(sum.source as u8);
        let factor = usize::try_from(occluded - 5)
            .ok()
            .and_then(|i| self.occlusion.get(i));
        for bank in [&mut day, &mut night] {
            if source >= *bank {
                *bank = source;
            } else if let Some(f) = factor {
                *bank = round_u8(*bank as f32 * f);
            }
        }
        LightPair { day, night }
    }

    /// Steps towards a corner.
    fn corner_steps(&self, corner: u8) -> [isize; 3] {
        let [x, y, z] = self.strides;
        [
            if corner & 4 != 0 { x } else { -x },
            if corner & 2 != 0 { y } else { -y },
            if corner & 1 != 0 { z } else { -z },
        ]
    }

    fn light_frame(&self, index: usize) -> LightFrame {
        let mut out = LightFrame::default();
        let mut sun = [false; 8];
        for k in 0..8 {
            let light = self.corner_light(index, self.corner_steps(k as u8));
            out.day[k] = light.day as f32;
            out.night[k] = light.night as f32;
            if light.day == 255 {
                // The whole vertical edge counts as sunlit.
                sun[k] = true;
                sun[k ^ 2] = true;
            }
        }
        out.boosted = std::array::from_fn(|k| if sun[k] { 255.0 } else { out.day[k] });
        out
    }

    /// Vertex colour at a point relative to the node centre, without shading by direction.
    fn color_at(&self, c: &Current, pos: Vec3) -> [u8; 4] {
        if self.set.smooth_lighting {
            encode_light(c.frame.at(pos).pair(0.0), c.f.light_source)
        } else {
            c.flat
        }
    }

    /// Draws a box given relative to the node centre. `tiles` holds one tile, or one per face;
    /// faces with their bit set in `mask` are left out.
    fn cuboid(&mut self, c: &Current, b: Aabb, tiles: &[DrawTile], uvs: Option<&BoxUvs>, mask: u8) {
        let scale = c.f.visual_scale;
        let mut moved = b;
        if (scale - 1.0).abs() > 1e-3 {
            moved.min *= scale;
            moved.max *= scale;
        }
        let moved = moved.translated(c.origin);
        let mut lights = [LightInfo::default(); 8];
        if self.set.smooth_lighting {
            for (j, light) in lights.iter_mut().enumerate() {
                *light = c.frame.at(Vec3::new(
                    if j & 4 != 0 { b.max.x } else { b.min.x },
                    if j & 2 != 0 { b.max.y } else { b.min.y },
                    if j & 1 != 0 { b.max.z } else { b.min.z },
                ));
            }
        }
        for face in 0..6 {
            if mask & 1 << face != 0 {
                continue;
            }
            let tile = &tiles[face.min(tiles.len() - 1)];
            let mut vertices = box_face(face, &moved, uvs, tile, c.p);
            let mut indices = &QUAD_02;
            if self.set.smooth_lighting {
                let boost = if face == 0 { 1.0 } else { 0.0 };
                let pairs = FACE_CORNERS[face].map(|k| lights[k as usize].pair(boost));
                for (v, pair) in vertices.iter_mut().zip(pairs) {
                    v.color = encode_light(pair, c.f.light_source);
                }
                indices = split(pairs);
            } else {
                vertices.iter_mut().for_each(|v| v.color = c.flat);
            }
            if !c.emits() {
                vertices
                    .iter_mut()
                    .for_each(|v| shade_face(&mut v.color, face));
            }
            self.out.append(tile, &vertices, indices);
        }
    }

    /// Draws four corners given relative to the node centre, with the whole texture on them
    /// (`v_repeat` times from top to bottom). A zero normal is not shaded.
    fn quad(
        &mut self,
        c: &Current,
        tile: &DrawTile,
        corners: [Vec3; 4],
        normal: IVec3,
        v_repeat: f32,
    ) {
        let uvs = [(0.0, 0.0), (1.0, 0.0), (1.0, v_repeat), (0.0, v_repeat)];
        let normal = normal.as_vec3();
        let shaded = !c.emits() && normal != Vec3::ZERO;
        let vertices: [Vertex; 4] = std::array::from_fn(|j| {
            let mut color = self.color_at(c, corners[j]);
            if shaded {
                apply_face_shading(&mut color, normal);
            }
            Vertex {
                pos: corners[j] + c.origin,
                normal,
                uv: uvs[j].into(),
                color,
                layer: 0,
            }
        });
        self.out.append(tile, &vertices, &QUAD_02);
    }
}
