//! Gathers faces into buffers that share a material.
use glam::Vec3;
use ruanti_types::{BufferKey, Color, MeshBuffer, Tile, TileLayer, Vertex};

/// Two triangles on four vertices, split along either diagonal.
pub(crate) const QUAD_02: [u32; 6] = [0, 1, 2, 2, 3, 0];
pub(crate) const QUAD_13: [u32; 6] = [0, 1, 3, 3, 1, 2];

/// A tile as one node uses it.
#[derive(Clone, Copy)]
pub(crate) struct DrawTile<'a> {
    pub tile: &'a Tile,
    /// Quarter turns of the texture.
    pub rotation: u8,
    /// For layers without their own colour.
    pub node_color: Color,
    /// Overrides the tile's own backface culling.
    pub culling: Option<bool>,
    pub crack: [bool; 2],
}

impl DrawTile<'_> {
    pub fn scale(&self) -> i32 {
        self.tile.layers[0].map_or(1, |l| l.scale.max(1) as i32)
    }
}

/// The texture word of a vertex: see [`Vertex::layer`].
pub(crate) fn texture_word(l: &TileLayer) -> u32 {
    let frames = l.frame_count.clamp(1, 255) as u32;
    let length = if frames > 1 {
        ((l.frame_length_ms as u32 * 32 + 500) / 1000).clamp(1, 255)
    } else {
        0
    };
    l.texture.layer as u32 | frames << 16 | length << 24
}

pub(crate) fn buffer_key(l: &TileLayer) -> BufferKey {
    BufferKey {
        array: l.texture.array,
        material: l.material,
        backface_culling: l.backface_culling,
        polygon_offset: l.polygon_offset,
        clamp_u: !l.tileable_horizontal,
        clamp_v: !l.tileable_vertical,
        crack: 0,
    }
}

/// `color * tint`, leaving alpha alone, with Luanti's rounding.
pub(crate) fn tint(c: [u8; 4], t: Color) -> [u8; 4] {
    let mul = |a: u8, b: u8| (a as u32 * b as u32 / 255) as u8;
    [mul(c[0], t.r()), mul(c[1], t.g()), mul(c[2], t.b()), c[3]]
}

pub(crate) struct Buffer {
    pub mesh: MeshBuffer,
    /// Colour of the tile itself, kept apart when colours are not baked.
    pub own_color: Option<Color>,
}

/// Far more than any real map needs. Keeps node types made of thousands of boxes from using up
/// all memory.
const MAX_VERTICES: usize = 1 << 23;

pub(crate) struct Collector {
    vertex_count: usize,
    /// Base and overlay buffers.
    pub layers: [Vec<Buffer>; 2],
    /// Buffer used last, which is usually the one needed next.
    last: [usize; 2],
    center: Vec3,
    pub radius_sq: f32,
    /// Multiply vertex colours by the tile colour. Without this, tiles with colours of their own
    /// get separate buffers.
    bake_color: bool,
}

impl Collector {
    pub fn new(center: Vec3, bake_color: bool) -> Self {
        Collector {
            vertex_count: 0,
            layers: [Vec::new(), Vec::new()],
            last: [0; 2],
            center,
            radius_sq: 0.0,
            bake_color,
        }
    }

    pub fn append(&mut self, tile: &DrawTile, vertices: &[Vertex], indices: &[u32]) {
        if tile.tile.layers == [None, None] || self.is_full() {
            return;
        }
        self.vertex_count += vertices.len();
        if self.is_full() {
            log::warn!("a mesh is too big, leaving out the rest");
        }
        for v in vertices {
            self.radius_sq = self.radius_sq.max((v.pos - self.center).length_squared());
        }
        for (i, layer) in tile.tile.layers.iter().enumerate() {
            let Some(layer) = layer else { continue };
            let mut key = buffer_key(layer);
            if let Some(culling) = tile.culling {
                key.backface_culling = culling;
            }
            if tile.crack[i] {
                key.crack = layer.scale.max(1);
            }
            let own_color = (!self.bake_color && layer.has_color).then_some(layer.color);
            let color = if !self.bake_color {
                Color::WHITE
            } else if layer.has_color {
                layer.color
            } else {
                tile.node_color
            };
            let word = texture_word(layer);
            let buf = self.buffer(i, key, own_color);
            let first = buf.vertices.len() as u32;
            if color == Color::WHITE {
                buf.vertices
                    .extend(vertices.iter().map(|v| Vertex { layer: word, ..*v }));
            } else {
                buf.vertices.extend(vertices.iter().map(|v| Vertex {
                    layer: word,
                    color: tint(v.color, color),
                    ..*v
                }));
            }
            buf.indices.extend(indices.iter().map(|i| first + i));
        }
    }

    pub fn is_full(&self) -> bool {
        self.vertex_count > MAX_VERTICES
    }

    fn buffer(&mut self, i: usize, key: BufferKey, own_color: Option<Color>) -> &mut MeshBuffer {
        let list = &mut self.layers[i];
        let fits = |b: &Buffer| b.mesh.key == key && b.own_color == own_color;
        if !list.get(self.last[i]).is_some_and(fits) {
            self.last[i] = list.iter().position(fits).unwrap_or_else(|| {
                list.push(Buffer {
                    mesh: MeshBuffer {
                        key,
                        vertices: Vec::new(),
                        indices: Vec::new(),
                    },
                    own_color,
                });
                list.len() - 1
            });
        }
        &mut list[self.last[i]].mesh
    }

    /// Base buffers first, then overlays.
    pub fn into_buffers(self) -> Vec<MeshBuffer> {
        self.layers.into_iter().flatten().map(|b| b.mesh).collect()
    }
}
