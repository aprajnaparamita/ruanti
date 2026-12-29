//! Byte forms of meshes and visuals, to pass them between threads or web workers.
//!
//! A mesh is laid out so that vertices and indices can go to the GPU from where they lie:
//! little-endian, each array starting at a multiple of 4. The format is for one build of the
//! program only; it has no version number.
use crate::visuals::{MeshPart, NodeInfo, NodeVisual, NodeVisuals};
use glam::{I16Vec3, Vec2, Vec3};
use ruanti_types::{
    AlphaMode, BlockMesh, BufferKey, CONTENT_UNKNOWN, Color, DrawType, MaterialKind, MeshBuffer,
    TextureRef, Tile, TileLayer, Vertex,
};
use std::borrow::Cow;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BytesError {
    #[error("the data has the wrong length")]
    TooShort,
    #[error("invalid {0}")]
    Invalid(&'static str),
}
use BytesError::{Invalid, TooShort};

const VERTEX: usize = size_of::<Vertex>();
const _: () = assert!(VERTEX == 40 && align_of::<Vertex>() == 4);

/// The bytes of a vertex array.
pub fn vertex_bytes(v: &[Vertex]) -> &[u8] {
    // SAFETY: Vertex is repr(C) and made of 4-byte fields only (checked above: 40 bytes), so it
    // has no padding, and any byte may be read as u8.
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), size_of_val(v)) }
}

fn index_bytes(v: &[u32]) -> &[u8] {
    // SAFETY: u32 has no padding, and any byte may be read as u8.
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), size_of_val(v)) }
}

/// Views bytes as `T` if they happen to be aligned, or copies them.
///
/// # Safety
/// Every bit pattern must be a valid `T`, and `T` must have no padding.
unsafe fn cast<T: Copy + Default>(bytes: &[u8]) -> Cow<'_, [T]> {
    // SAFETY: the caller promises that any bytes make a valid T.
    let (before, items, after) = unsafe { bytes.align_to::<T>() };
    if before.is_empty() && after.is_empty() {
        return Cow::Borrowed(items);
    }
    let n = bytes.len() / size_of::<T>();
    let mut out = vec![T::default(); n];
    // SAFETY: `out` owns n * size_of::<T>() bytes, `bytes` has at least as many, and both are
    // separate allocations.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), out.as_mut_ptr().cast(), n * size_of::<T>());
    }
    Cow::Owned(out)
}

const MESH_HEADER: usize = 36;
const BUFFER_HEADER: usize = 16;

/// Writes a mesh: a header, a table of buffers, then their vertices and indices.
pub fn mesh_to_bytes(mesh: &BlockMesh) -> Vec<u8> {
    let payload: usize = mesh
        .buffers
        .iter()
        .map(|b| b.vertices.len() * VERTEX + b.indices.len() * 4)
        .sum();
    let mut out = Vec::with_capacity(MESH_HEADER + mesh.buffers.len() * BUFFER_HEADER + payload);
    for v in mesh.block.to_array() {
        out.extend(v.to_le_bytes());
    }
    out.extend([0, 0]);
    out.extend(mesh.visibility.to_le_bytes());
    for v in [mesh.center.x, mesh.center.y, mesh.center.z, mesh.radius] {
        out.extend(v.to_le_bytes());
    }
    out.extend((mesh.buffers.len() as u32).to_le_bytes());
    for b in &mesh.buffers {
        let k = &b.key;
        out.extend(k.array.to_le_bytes());
        out.push(k.material as u8);
        out.push(k.crack);
        out.push(
            k.backface_culling as u8
                | (k.polygon_offset as u8) << 1
                | (k.clamp_u as u8) << 2
                | (k.clamp_v as u8) << 3,
        );
        out.extend([0; 3]);
        out.extend((b.vertices.len() as u32).to_le_bytes());
        out.extend((b.indices.len() as u32).to_le_bytes());
    }
    for b in &mesh.buffers {
        out.extend_from_slice(vertex_bytes(&b.vertices));
        out.extend_from_slice(index_bytes(&b.indices));
    }
    out
}

/// A buffer inside the bytes of a mesh.
#[derive(Clone, Copy, Debug)]
pub struct BufferView<'a> {
    pub key: BufferKey,
    /// Ready for upload: 40 bytes per vertex.
    pub vertex_bytes: &'a [u8],
    /// Ready for upload: little-endian u32.
    pub index_bytes: &'a [u8],
}

impl<'a> BufferView<'a> {
    pub fn vertex_count(&self) -> usize {
        self.vertex_bytes.len() / VERTEX
    }
    pub fn index_count(&self) -> usize {
        self.index_bytes.len() / 4
    }
    /// Copies only if the data is not aligned to 4 bytes in memory.
    pub fn vertices(&self) -> Cow<'a, [Vertex]> {
        // SAFETY: Vertex holds f32, u8 and u32 only and has no padding.
        unsafe { cast(self.vertex_bytes) }
    }
    /// Copies only if the data is not aligned to 4 bytes in memory.
    pub fn indices(&self) -> Cow<'a, [u32]> {
        // SAFETY: any four bytes are a valid u32.
        unsafe { cast(self.index_bytes) }
    }
}

/// A mesh that still lies in its bytes. The indices are not checked against the vertices.
#[derive(Clone, Debug)]
pub struct BlockMeshView<'a> {
    pub block: I16Vec3,
    pub center: Vec3,
    pub radius: f32,
    pub visibility: u64,
    pub buffers: Vec<BufferView<'a>>,
}

impl<'a> BlockMeshView<'a> {
    pub fn new(data: &'a [u8]) -> Result<Self, BytesError> {
        let mut r = Reader(data);
        let block = I16Vec3::from_array([r.u16()?, r.u16()?, r.u16()?].map(|v| v as i16));
        r.take(2)?;
        let visibility = u64::from_le_bytes(r.array()?);
        let center = r.vec3()?;
        let radius = r.f32()?;
        let count = r.u32()? as usize;
        let mut table = Reader(r.take(count.checked_mul(BUFFER_HEADER).ok_or(TooShort)?)?);
        let mut buffers = Vec::with_capacity(count);
        for _ in 0..count {
            let array = table.u16()?;
            let material = MaterialKind::from_u8(table.u8()?).ok_or(Invalid("material"))?;
            let crack = table.u8()?;
            let flags = table.u8()?;
            table.take(3)?;
            let bytes = |n: u32, size: usize| (n as usize).checked_mul(size).ok_or(TooShort);
            let (vertices, indices) = (bytes(table.u32()?, VERTEX)?, bytes(table.u32()?, 4)?);
            buffers.push(BufferView {
                key: BufferKey {
                    array,
                    material,
                    crack,
                    backface_culling: flags & 1 != 0,
                    polygon_offset: flags & 2 != 0,
                    clamp_u: flags & 4 != 0,
                    clamp_v: flags & 8 != 0,
                },
                vertex_bytes: r.take(vertices)?,
                index_bytes: r.take(indices)?,
            });
        }
        if !r.0.is_empty() {
            return Err(TooShort);
        }
        Ok(BlockMeshView {
            block,
            center,
            radius,
            visibility,
            buffers,
        })
    }

    pub fn to_mesh(&self) -> BlockMesh {
        BlockMesh {
            block: self.block,
            center: self.center,
            radius: self.radius,
            visibility: self.visibility,
            buffers: self
                .buffers
                .iter()
                .map(|b| MeshBuffer {
                    key: b.key,
                    vertices: b.vertices().into_owned(),
                    indices: b.indices().into_owned(),
                })
                .collect(),
        }
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], BytesError> {
        let (head, rest) = self.0.split_at_checked(n).ok_or(TooShort)?;
        self.0 = rest;
        Ok(head)
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], BytesError> {
        self.take(N)?.try_into().map_err(|_| TooShort)
    }
    fn u8(&mut self) -> Result<u8, BytesError> {
        Ok(self.array::<1>()?[0])
    }
    fn u16(&mut self) -> Result<u16, BytesError> {
        Ok(u16::from_le_bytes(self.array()?))
    }
    fn u32(&mut self) -> Result<u32, BytesError> {
        Ok(u32::from_le_bytes(self.array()?))
    }
    fn f32(&mut self) -> Result<f32, BytesError> {
        Ok(f32::from_le_bytes(self.array()?))
    }
    fn vec2(&mut self) -> Result<Vec2, BytesError> {
        Ok(Vec2::new(self.f32()?, self.f32()?))
    }
    fn vec3(&mut self) -> Result<Vec3, BytesError> {
        Ok(Vec3::new(self.f32()?, self.f32()?, self.f32()?))
    }
    /// A list whose items take at least `size` bytes each.
    fn list<T>(
        &mut self,
        size: usize,
        mut item: impl FnMut(&mut Self) -> Result<T, BytesError>,
    ) -> Result<Vec<T>, BytesError> {
        let n = self.u32()? as usize;
        if n.checked_mul(size).is_none_or(|bytes| bytes > self.0.len()) {
            return Err(TooShort);
        }
        (0..n).map(|_| item(self)).collect()
    }
}

fn put_layer(out: &mut Vec<u8>, l: &TileLayer) {
    out.extend(l.texture.array.to_le_bytes());
    out.extend(l.texture.layer.to_le_bytes());
    out.extend(l.frame_count.to_le_bytes());
    out.extend(l.frame_length_ms.to_le_bytes());
    out.extend(l.color.0.to_le_bytes());
    out.extend([l.material as u8, l.scale]);
    let flags = [
        l.backface_culling,
        l.tileable_horizontal,
        l.tileable_vertical,
        l.polygon_offset,
        l.has_color,
    ];
    out.push(flags.iter().enumerate().map(|(i, &f)| (f as u8) << i).sum());
}

fn get_layer(r: &mut Reader) -> Result<TileLayer, BytesError> {
    let texture = TextureRef {
        array: r.u16()?,
        layer: r.u16()?,
    };
    let (frame_count, frame_length_ms) = (r.u16()?, r.u16()?);
    let color = Color(r.u32()?);
    let material = MaterialKind::from_u8(r.u8()?).ok_or(Invalid("material"))?;
    let scale = r.u8()?;
    let flags = r.u8()?;
    Ok(TileLayer {
        texture,
        material,
        frame_count,
        frame_length_ms,
        scale,
        backface_culling: flags & 1 != 0,
        tileable_horizontal: flags & 2 != 0,
        tileable_vertical: flags & 4 != 0,
        polygon_offset: flags & 8 != 0,
        color,
        has_color: flags & 16 != 0,
    })
}

/// Index of `item` in a list of shared things, 0 for none; adds it if it is new.
fn share<T: ?Sized>(list: &mut Vec<Arc<T>>, item: &Option<Arc<T>>) -> u32 {
    let Some(item) = item else { return 0 };
    let i = list
        .iter()
        .position(|o| Arc::ptr_eq(o, item))
        .unwrap_or_else(|| {
            list.push(item.clone());
            list.len() - 1
        });
    i as u32 + 1
}

fn shared<T: ?Sized>(list: &[Arc<T>], i: u32) -> Result<Option<Arc<T>>, BytesError> {
    match i {
        0 => Ok(None),
        i => list
            .get(i as usize - 1)
            .cloned()
            .map(Some)
            .ok_or(Invalid("reference")),
    }
}

impl NodeVisuals {
    /// Everything a worker needs besides the node definitions, so that it does not have to load
    /// textures or models itself.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut palettes = Vec::new();
        let mut meshes = Vec::new();
        let mut body = Vec::new();
        body.extend((self.nodes.len() as u32).to_le_bytes());
        for v in &self.nodes {
            let Some(v) = v else {
                body.push(0);
                continue;
            };
            body.extend([
                1,
                v.drawtype as u8,
                v.alpha as u8,
                v.solidness,
                v.visual_solidness,
            ]);
            body.extend(v.color.0.to_le_bytes());
            body.extend(v.minimap_color.0.to_le_bytes());
            body.extend(v.rail_group.to_le_bytes());
            body.extend(share(&mut palettes, &v.palette).to_le_bytes());
            body.extend(share(&mut meshes, &v.mesh).to_le_bytes());
            for t in v.tiles.iter().chain(&v.special_tiles) {
                body.extend([
                    t.layers[0].is_some() as u8 | (t.layers[1].is_some() as u8) << 1,
                    t.world_aligned as u8,
                    t.rotation,
                    t.emissive_light,
                ]);
                t.layers
                    .iter()
                    .flatten()
                    .for_each(|l| put_layer(&mut body, l));
            }
        }
        body.extend((self.infos.len() as u32).to_le_bytes());
        for i in &self.infos {
            body.extend(i.cell.to_le_bytes());
            body.extend([
                i.light_source,
                i.has_light as u8 | (i.invisible as u8) << 1 | (i.cube as u8) << 2,
            ]);
        }

        let mut out = Vec::with_capacity(body.len() + palettes.len() * 1024);
        out.extend((palettes.len() as u32).to_le_bytes());
        for p in palettes {
            out.extend(p.iter().flat_map(|c| c.0.to_le_bytes()));
        }
        out.extend((meshes.len() as u32).to_le_bytes());
        for m in meshes {
            out.extend((m.len() as u32).to_le_bytes());
            for part in m.iter() {
                out.extend(part.texture_slot.to_le_bytes());
                out.extend((part.positions.len() as u32).to_le_bytes());
                for ((p, n), uv) in part.positions.iter().zip(&part.normals).zip(&part.uvs) {
                    for v in [p.x, p.y, p.z, n.x, n.y, n.z, uv.x, uv.y] {
                        out.extend(v.to_le_bytes());
                    }
                }
                out.extend((part.indices.len() as u32).to_le_bytes());
                out.extend_from_slice(index_bytes(&part.indices));
            }
        }
        out.extend(body);
        out
    }

    pub fn from_bytes(data: &[u8]) -> Result<Self, BytesError> {
        let r = &mut Reader(data);
        let palettes = r.list(1024, |r| {
            let mut p = [Color(0); 256];
            for c in &mut p {
                *c = Color(r.u32()?);
            }
            Ok(Arc::new(p))
        })?;
        let meshes = r.list(4, |r| {
            let parts = r.list(12, |r| {
                let texture_slot = r.u32()?;
                let vertices = r.list(32, |r| Ok((r.vec3()?, r.vec3()?, r.vec2()?)))?;
                let indices = r.list(4, Reader::u32)?;
                if indices.iter().any(|&i| i as usize >= vertices.len()) {
                    return Err(Invalid("mesh index"));
                }
                Ok(MeshPart {
                    texture_slot,
                    positions: vertices.iter().map(|v| v.0).collect(),
                    normals: vertices.iter().map(|v| v.1).collect(),
                    uvs: vertices.iter().map(|v| v.2).collect(),
                    indices,
                })
            })?;
            Ok(Arc::new(parts))
        })?;
        let nodes = r.list(1, |r| {
            if r.u8()? == 0 {
                return Ok(None);
            }
            let drawtype = DrawType::from_u8(r.u8()?).ok_or(Invalid("drawtype"))?;
            let alpha = AlphaMode::from_u8(r.u8()?).ok_or(Invalid("alpha mode"))?;
            let (solidness, visual_solidness) = (r.u8()?, r.u8()?);
            let (color, minimap_color) = (Color(r.u32()?), Color(r.u32()?));
            let rail_group = r.u32()? as i32;
            let palette = shared(&palettes, r.u32()?)?;
            let mesh = shared(&meshes, r.u32()?)?;
            let mut tiles = [Tile::default(); 12];
            for t in &mut tiles {
                let layers = r.u8()?;
                t.world_aligned = r.u8()? != 0;
                t.rotation = r.u8()?;
                t.emissive_light = r.u8()?;
                for (i, l) in t.layers.iter_mut().enumerate() {
                    if layers & 1 << i != 0 {
                        *l = Some(get_layer(r)?);
                    }
                }
            }
            Ok(Some(Box::new(NodeVisual {
                drawtype,
                alpha,
                tiles: std::array::from_fn(|i| tiles[i]),
                special_tiles: std::array::from_fn(|i| tiles[i + 6]),
                solidness,
                visual_solidness,
                color,
                palette,
                minimap_color,
                mesh,
                rail_group,
            })))
        })?;
        let infos = r.list(6, |r| {
            let (cell, light_source, flags) = (r.u32()?, r.u8()?, r.u8()?);
            Ok(NodeInfo {
                cell,
                light_source,
                has_light: flags & 1 != 0,
                invisible: flags & 2 != 0,
                cube: flags & 4 != 0,
            })
        })?;
        let unknown = CONTENT_UNKNOWN as usize;
        if infos.len() <= unknown || !nodes.get(unknown).is_some_and(Option::is_some) {
            return Err(Invalid("node list"));
        }
        Ok(NodeVisuals { nodes, infos })
    }
}
