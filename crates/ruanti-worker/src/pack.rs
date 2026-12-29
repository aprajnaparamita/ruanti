//! A block mesh, packed for the GPU.
//!
//! The renderer keeps the meshes of neighbouring blocks in shared vertex buffers, so that many
//! blocks go out in one draw call. For that the worker already does everything that depends on
//! where the block lies: positions are relative to the block's *region*, buffers that differ
//! only in material kind are joined (the kind travels in each vertex), and indices are 16 bit.
//! The page then only copies bytes.
//!
//! Layout, little endian:
//!
//! ```text
//! header   u32 magic, i16 x, y, z (block), u16 parts,
//!          f32 centre x, y, z (BS, relative to the region), f32 radius, u64 visibility
//! parts    16 bytes each: u16 array, u8 pass, u8 flags, u8 crack, 3 unused,
//!          u32 vertices, u32 indices
//! data     per part: vertices (32 bytes each), then indices (u16, counted from the part's
//!          first vertex), padded to 4 bytes
//! ```
use glam::{I16Vec3, Vec3};
use ruanti_types::{BS, BlockMesh, BufferKey, MaterialKind, MeshBuffer};

pub const MAGIC: u32 = u32::from_le_bytes(*b"RPK1");
/// Blocks per side of a region. Positions inside a region stay small enough for `f32`, and a
/// region is the unit that shares vertex buffers.
pub const REGION_BLOCKS: i16 = 4;
/// Bytes per vertex: position `f32 x 3`, uv `f32 x 2`, colour `u8 x 4`, layer `u32`,
/// normal and material kind `i8 x 4`.
pub const VERTEX_SIZE: usize = 32;
/// A part never has more vertices than a 16 bit index can address.
pub const MAX_PART_VERTICES: usize = 1 << 16;

const HEADER_SIZE: usize = 36;
const PART_SIZE: usize = 16;
const BLOCK_NODES: i16 = 16;

/// The region a block belongs to.
pub fn region_of(block: I16Vec3) -> I16Vec3 {
    I16Vec3::new(
        block.x.div_euclid(REGION_BLOCKS),
        block.y.div_euclid(REGION_BLOCKS),
        block.z.div_euclid(REGION_BLOCKS),
    )
}

/// First node of a region.
pub fn region_origin_nodes(region: I16Vec3) -> glam::IVec3 {
    region.as_ivec3() * (REGION_BLOCKS as i32 * BLOCK_NODES as i32)
}

/// Where a block's first node lies inside its region, in BS units.
pub fn offset_in_region(block: I16Vec3) -> Vec3 {
    let local = block - region_of(block) * REGION_BLOCKS;
    local.as_vec3() * (BLOCK_NODES as f32 * BS)
}

/// When a part is drawn. Parts of one pass share shader and render state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Pass {
    /// No holes: every texel is drawn.
    Opaque = 0,
    /// Texels below half alpha are left out, the rest is solid.
    Clip = 1,
    /// Blended, drawn back to front after everything else, without writing depth.
    Blend = 2,
}

impl Pass {
    pub fn of(kind: MaterialKind) -> Pass {
        use MaterialKind::*;
        match kind {
            Opaque | LiquidOpaque | WavingLiquidOpaque => Pass::Opaque,
            Basic | Plain | WavingLeaves | WavingPlants | WavingLiquidBasic => Pass::Clip,
            Alpha | PlainAlpha | LiquidTransparent | WavingLiquidTransparent => Pass::Blend,
        }
    }

    fn from_u8(v: u8) -> Option<Pass> {
        Some(match v {
            0 => Pass::Opaque,
            1 => Pass::Clip,
            2 => Pass::Blend,
            _ => return None,
        })
    }
}

/// Everything that forces a separate draw call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PartKey {
    pub pass: Pass,
    pub array: u16,
    pub backface_culling: bool,
    /// An overlay: drawn a little nearer to the camera, so that it wins against the base
    /// layer on the same face.
    pub polygon_offset: bool,
    pub clamp_u: bool,
    pub clamp_v: bool,
    /// 0, or the scale of the crack texture on the node being dug.
    pub crack: u8,
}

impl PartKey {
    pub fn of(key: &BufferKey) -> PartKey {
        PartKey {
            pass: Pass::of(key.material),
            array: key.array,
            backface_culling: key.backface_culling,
            polygon_offset: key.polygon_offset,
            clamp_u: key.clamp_u,
            clamp_v: key.clamp_v,
            crack: key.crack,
        }
    }

    fn flags(&self) -> u8 {
        self.backface_culling as u8
            | (self.polygon_offset as u8) << 1
            | (self.clamp_u as u8) << 2
            | (self.clamp_v as u8) << 3
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PackError {
    #[error("packed mesh is cut short")]
    Truncated,
    #[error("not a packed mesh")]
    Magic,
    #[error("packed mesh has a bad {0}")]
    Invalid(&'static str),
}

fn put_vertex(out: &mut Vec<u8>, v: &ruanti_types::Vertex, origin: Vec3, kind: MaterialKind) {
    let p = v.pos + origin;
    for f in [p.x, p.y, p.z, v.uv.x, v.uv.y] {
        out.extend_from_slice(&f.to_le_bytes());
    }
    out.extend_from_slice(&v.color);
    out.extend_from_slice(&v.layer.to_le_bytes());
    let n = (v.normal.clamp(Vec3::NEG_ONE, Vec3::ONE) * 127.0).round();
    out.extend_from_slice(&[n.x as i8 as u8, n.y as i8 as u8, n.z as i8 as u8, kind as u8]);
}

struct Part<'a> {
    key: PartKey,
    /// Source buffers and the first vertex of each to take.
    pieces: Vec<(&'a MeshBuffer, usize, usize)>,
    vertices: usize,
    indices: usize,
}

/// Cuts a buffer that is too long for 16 bit indices. Triangles stay whole; vertices are not
/// shared between the pieces, which costs nothing for the quads that node meshes are made of.
fn split_large(buffer: &MeshBuffer) -> Vec<MeshBuffer> {
    let mut out: Vec<MeshBuffer> = Vec::new();
    let mut map: std::collections::HashMap<u32, u16> = std::collections::HashMap::new();
    let mut cur = MeshBuffer { key: buffer.key, vertices: Vec::new(), indices: Vec::new() };
    for tri in buffer.indices.as_chunks::<3>().0 {
        let fresh = tri.iter().filter(|i| !map.contains_key(i)).count();
        if cur.vertices.len() + fresh > MAX_PART_VERTICES {
            let key = cur.key;
            out.push(std::mem::replace(
                &mut cur,
                MeshBuffer { key, vertices: Vec::new(), indices: Vec::new() },
            ));
            map.clear();
        }
        for &i in tri {
            let Some(v) = buffer.vertices.get(i as usize) else {
                continue;
            };
            let at = *map.entry(i).or_insert_with(|| {
                cur.vertices.push(*v);
                (cur.vertices.len() - 1) as u16
            });
            cur.indices.push(at as u32);
        }
    }
    out.push(cur);
    out
}

/// Packs a mesh. An empty mesh still gives a header: the renderer wants the visibility bits
/// of blocks that have nothing to draw.
pub fn pack(mesh: &BlockMesh) -> Vec<u8> {
    let origin = offset_in_region(mesh.block);

    // Buffers that are too long are rare (a block full of plants); cut them first.
    let split: Vec<MeshBuffer> = mesh
        .buffers
        .iter()
        .filter(|b| b.vertices.len() > MAX_PART_VERTICES)
        .flat_map(split_large)
        .collect();
    let buffers = mesh
        .buffers
        .iter()
        .filter(|b| b.vertices.len() <= MAX_PART_VERTICES)
        .chain(split.iter())
        .filter(|b| !b.vertices.is_empty() && b.indices.len() >= 3);

    // Join buffers with an equal key, in the order the mesher gave them: base layers come
    // before their overlays.
    let mut parts: Vec<Part> = Vec::new();
    for b in buffers {
        let key = PartKey::of(&b.key);
        let n = b.vertices.len();
        let found = parts
            .iter_mut()
            .find(|p| p.key == key && p.vertices + n <= MAX_PART_VERTICES);
        let part = match found {
            Some(p) => p,
            None => {
                parts.push(Part { key, pieces: Vec::new(), vertices: 0, indices: 0 });
                parts.last_mut().expect("just pushed")
            }
        };
        part.pieces.push((b, part.vertices, n));
        part.vertices += n;
        part.indices += b.indices.len() / 3 * 3;
    }

    let data: usize = parts
        .iter()
        .map(|p| p.vertices * VERTEX_SIZE + (p.indices * 2).next_multiple_of(4))
        .sum();
    let mut out = Vec::with_capacity(HEADER_SIZE + parts.len() * PART_SIZE + data);
    out.extend_from_slice(&MAGIC.to_le_bytes());
    for v in [mesh.block.x, mesh.block.y, mesh.block.z] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&(parts.len() as u16).to_le_bytes());
    let center = mesh.center + origin;
    for f in [center.x, center.y, center.z, mesh.radius] {
        out.extend_from_slice(&f.to_le_bytes());
    }
    out.extend_from_slice(&mesh.visibility.to_le_bytes());
    for p in &parts {
        out.extend_from_slice(&p.key.array.to_le_bytes());
        out.extend_from_slice(&[p.key.pass as u8, p.key.flags(), p.key.crack, 0, 0, 0]);
        out.extend_from_slice(&(p.vertices as u32).to_le_bytes());
        out.extend_from_slice(&(p.indices as u32).to_le_bytes());
    }
    for p in &parts {
        for (b, _, _) in &p.pieces {
            for v in &b.vertices {
                put_vertex(&mut out, v, origin, b.key.material);
            }
        }
        for (b, first, n) in &p.pieces {
            for tri in b.indices.as_chunks::<3>().0 {
                for &i in tri {
                    // An index outside its buffer would read another block's vertices once the
                    // part sits in a shared buffer; point it at the buffer's first vertex.
                    let i = if (i as usize) < *n { i as usize } else { 0 };
                    out.extend_from_slice(&((first + i) as u16).to_le_bytes());
                }
            }
        }
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }
    out
}

/// One part of a packed mesh.
#[derive(Clone, Copy, Debug)]
pub struct PartView<'a> {
    pub key: PartKey,
    pub vertex_count: u32,
    pub index_count: u32,
    /// [`VERTEX_SIZE`] bytes per vertex.
    pub vertices: &'a [u8],
    /// `u16`, little endian, counted from the part's first vertex.
    pub indices: &'a [u8],
    /// Where the vertices start in the packed bytes.
    pub vertices_at: usize,
    /// Where the indices start in the packed bytes. They are followed by padding up to a
    /// multiple of 4 bytes, which may be uploaded along with them.
    pub indices_at: usize,
}

/// Reads a packed mesh without copying.
#[derive(Clone, Debug)]
pub struct PackedView<'a> {
    pub block: I16Vec3,
    /// Bounding sphere, BS units, relative to the region.
    pub center: Vec3,
    pub radius: f32,
    pub visibility: u64,
    pub parts: Vec<PartView<'a>>,
}

fn u16_at(d: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([d[at], d[at + 1]])
}

fn u32_at(d: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]])
}

fn f32_at(d: &[u8], at: usize) -> f32 {
    f32::from_bits(u32_at(d, at))
}

impl<'a> PackedView<'a> {
    /// Checks everything the renderer relies on, indices included: a bad index would draw
    /// vertices of another block.
    pub fn new(data: &'a [u8]) -> Result<Self, PackError> {
        if data.len() < HEADER_SIZE {
            return Err(PackError::Truncated);
        }
        if u32_at(data, 0) != MAGIC {
            return Err(PackError::Magic);
        }
        let block = I16Vec3::new(
            u16_at(data, 4) as i16,
            u16_at(data, 6) as i16,
            u16_at(data, 8) as i16,
        );
        let count = u16_at(data, 10) as usize;
        let center = Vec3::new(f32_at(data, 12), f32_at(data, 16), f32_at(data, 20));
        let radius = f32_at(data, 24);
        let visibility = u64::from_le_bytes(
            data[28..36].try_into().map_err(|_| PackError::Truncated)?,
        );
        let mut at = HEADER_SIZE + count * PART_SIZE;
        if data.len() < at {
            return Err(PackError::Truncated);
        }
        let mut parts = Vec::with_capacity(count);
        for i in 0..count {
            let h = HEADER_SIZE + i * PART_SIZE;
            let flags = data[h + 3];
            let key = PartKey {
                array: u16_at(data, h),
                pass: Pass::from_u8(data[h + 2]).ok_or(PackError::Invalid("pass"))?,
                backface_culling: flags & 1 != 0,
                polygon_offset: flags & 2 != 0,
                clamp_u: flags & 4 != 0,
                clamp_v: flags & 8 != 0,
                crack: data[h + 4],
            };
            let vertex_count = u32_at(data, h + 8);
            let index_count = u32_at(data, h + 12);
            if vertex_count as usize > MAX_PART_VERTICES || !index_count.is_multiple_of(3) {
                return Err(PackError::Invalid("count"));
            }
            let vbytes = vertex_count as usize * VERTEX_SIZE;
            let ibytes = index_count as usize * 2;
            let end = at
                .checked_add(vbytes)
                .and_then(|e| e.checked_add(ibytes.next_multiple_of(4)))
                .ok_or(PackError::Truncated)?;
            if data.len() < end {
                return Err(PackError::Truncated);
            }
            let vertices = &data[at..at + vbytes];
            let indices = &data[at + vbytes..at + vbytes + ibytes];
            let (pairs, _) = indices.as_chunks::<2>();
            if pairs.iter().any(|c| u16::from_le_bytes(*c) as u32 >= vertex_count) {
                return Err(PackError::Invalid("index"));
            }
            parts.push(PartView {
                key,
                vertex_count,
                index_count,
                vertices,
                indices,
                vertices_at: at,
                indices_at: at + vbytes,
            });
            at = end;
        }
        Ok(PackedView { block, center, radius, visibility, parts })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec2;
    use ruanti_types::Vertex;

    fn quad(key: BufferKey, at: f32) -> MeshBuffer {
        let v = |x: f32, y: f32| Vertex {
            pos: Vec3::new(x + at, y, 5.0),
            normal: Vec3::new(0.0, 0.0, -1.0),
            uv: Vec2::new(x, y),
            color: [10, 20, 30, 40],
            layer: 7 | 3 << 16 | 2 << 24,
        };
        MeshBuffer {
            key,
            vertices: vec![v(0.0, 0.0), v(0.0, 1.0), v(1.0, 1.0), v(1.0, 0.0)],
            indices: vec![0, 1, 2, 2, 3, 0],
        }
    }

    fn key(material: MaterialKind) -> BufferKey {
        BufferKey { material, ..Default::default() }
    }

    #[test]
    fn regions() {
        assert_eq!(region_of(I16Vec3::new(0, 3, 4)), I16Vec3::new(0, 0, 1));
        assert_eq!(region_of(I16Vec3::new(-1, -4, -5)), I16Vec3::new(-1, -1, -2));
        assert_eq!(offset_in_region(I16Vec3::new(-1, 5, 0)), Vec3::new(480.0, 160.0, 0.0));
        assert_eq!(region_origin_nodes(I16Vec3::new(-1, 0, 2)), glam::IVec3::new(-64, 0, 128));
    }

    #[test]
    fn joins_kinds_of_one_pass() {
        let mesh = BlockMesh {
            block: I16Vec3::new(1, 0, -1),
            buffers: vec![
                quad(key(MaterialKind::Basic), 0.0),
                quad(key(MaterialKind::Opaque), 1.0),
                quad(key(MaterialKind::WavingLeaves), 2.0),
                quad(key(MaterialKind::Alpha), 3.0),
            ],
            center: Vec3::splat(75.0),
            radius: 12.0,
            visibility: 0xabc,
        };
        let bytes = pack(&mesh);
        let view = PackedView::new(&bytes).unwrap();
        assert_eq!(view.block, mesh.block);
        assert_eq!(view.visibility, 0xabc);
        assert_eq!(view.radius, 12.0);
        // Block (1, 0, -1) is at (1, 0, 3) inside region (0, 0, -1).
        assert_eq!(view.center, Vec3::new(75.0 + 160.0, 75.0, 75.0 + 480.0));
        let passes: Vec<_> = view.parts.iter().map(|p| (p.key.pass, p.vertex_count)).collect();
        assert_eq!(passes, [(Pass::Clip, 8), (Pass::Opaque, 4), (Pass::Blend, 4)]);

        let clip = &view.parts[0];
        assert_eq!(clip.index_count, 12);
        let idx: Vec<u16> =
            clip.indices.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        assert_eq!(idx, [0, 1, 2, 2, 3, 0, 4, 5, 6, 6, 7, 4]);
        // Second vertex of the leaves quad: position moved into the region, kind in the last byte.
        let v = &clip.vertices[5 * VERTEX_SIZE..6 * VERTEX_SIZE];
        assert_eq!(f32_at(v, 0), 2.0 + 160.0);
        assert_eq!(f32_at(v, 4), 1.0);
        assert_eq!(f32_at(v, 8), 5.0 + 480.0);
        assert_eq!(f32_at(v, 16), 1.0);
        assert_eq!(&v[20..24], &[10, 20, 30, 40]);
        assert_eq!(u32_at(v, 24), 7 | 3 << 16 | 2 << 24);
        assert_eq!(&v[28..32], &[0, 0, (-127i8) as u8, MaterialKind::WavingLeaves as u8]);
    }

    #[test]
    fn keeps_state_apart() {
        let mut offset = key(MaterialKind::Opaque);
        offset.polygon_offset = true;
        let mut other_array = key(MaterialKind::Opaque);
        other_array.array = 3;
        let mesh = BlockMesh {
            buffers: vec![
                quad(offset, 0.0),
                quad(key(MaterialKind::Opaque), 0.0),
                quad(other_array, 0.0),
            ],
            ..Default::default()
        };
        let bytes = pack(&mesh);
        let view = PackedView::new(&bytes).unwrap();
        assert_eq!(view.parts.len(), 3);
        assert!(view.parts[0].key.polygon_offset);
        assert!(!view.parts[1].key.polygon_offset);
        assert_eq!(view.parts[2].key.array, 3);
    }

    #[test]
    fn splits_long_buffers() {
        let mut big = quad(key(MaterialKind::Opaque), 0.0);
        let one = big.clone();
        for i in 1..20000u32 {
            big.vertices.extend_from_slice(&one.vertices);
            big.indices.extend(one.indices.iter().map(|x| x + i * 4));
        }
        let mesh = BlockMesh { buffers: vec![big], ..Default::default() };
        let bytes = pack(&mesh);
        let view = PackedView::new(&bytes).unwrap();
        assert_eq!(view.parts.len(), 2);
        assert_eq!(view.parts.iter().map(|p| p.vertex_count).sum::<u32>(), 80000);
        assert_eq!(view.parts.iter().map(|p| p.index_count).sum::<u32>(), 120000);
        assert!(view.parts.iter().all(|p| p.vertex_count as usize <= MAX_PART_VERTICES));
    }

    #[test]
    fn empty_mesh_keeps_visibility() {
        let mesh = BlockMesh { visibility: 5, ..Default::default() };
        let bytes = pack(&mesh);
        let view = PackedView::new(&bytes).unwrap();
        assert!(view.parts.is_empty());
        assert_eq!(view.visibility, 5);
    }

    #[test]
    fn rejects_damage() {
        let mesh = BlockMesh {
            buffers: vec![quad(key(MaterialKind::Opaque), 0.0)],
            ..Default::default()
        };
        let bytes = pack(&mesh);
        assert_eq!(PackedView::new(&bytes[..10]).unwrap_err(), PackError::Truncated);
        assert_eq!(PackedView::new(&bytes[..bytes.len() - 4]).unwrap_err(), PackError::Truncated);
        let mut bad = bytes.clone();
        bad[0] ^= 1;
        assert_eq!(PackedView::new(&bad).unwrap_err(), PackError::Magic);
        // An index that points past the part's vertices.
        let mut bad = bytes.clone();
        let n = bad.len();
        bad[n - 2] = 200;
        assert_eq!(PackedView::new(&bad).unwrap_err(), PackError::Invalid("index"));
    }
}
