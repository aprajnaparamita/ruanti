//! Back-to-front order for the blended faces of the blocks around the camera.
//!
//! Blended faces only look right when the far ones are drawn first. Blocks as a whole are
//! drawn far to near, but inside a block the triangles lie in the order the mesher made them:
//! the far side of a glass cube may come after the near side, and water after the window it
//! is seen through. Luanti puts the triangles of the blocks within
//! `transparency_sorting_distance` in order each time the camera enters another node.
//! [`BlendFaces`] keeps what that needs for one block, and turns an order into indices for
//! the places the block has on the GPU.
use crate::gpu::IndexWrite;
use crate::pages::Slot;
use glam::Vec3;
use ruanti_mesh::{SortedTriangles, TransparentSorter};
use ruanti_types::{BlockMesh, BufferKey, MaterialKind, MeshBuffer, Vertex};
use ruanti_worker::pack::VERTEX_SIZE;

#[derive(Debug)]
struct Part {
    slot: Slot,
    /// BS units, relative to the block's first node.
    positions: Vec<Vec3>,
    /// In the order of the mesh, counted from the part's first vertex.
    indices: Vec<u16>,
}

/// The blended parts of one block's mesh.
#[derive(Debug)]
pub struct BlendFaces {
    parts: Vec<Part>,
    /// Middle of the block, which tells the sorter how large the block is.
    center: Vec3,
    /// Made when the block is first sorted: it costs much more than a sort.
    sorter: Option<TransparentSorter>,
    /// Parts in drawing order.
    order: Vec<u16>,
    /// The indices on the GPU are no longer those of the mesh.
    sorted: bool,
}

impl BlendFaces {
    /// `center`: the middle of the mesh's bounding sphere, relative to the block's first node.
    pub fn new(center: Vec3) -> Self {
        BlendFaces { parts: Vec::new(), center, sorter: None, order: Vec::new(), sorted: false }
    }

    /// Adds a part, as it lies in a packed mesh: `vertices` with [`VERTEX_SIZE`] bytes each,
    /// `indices` 16 bit and counted from the part's first vertex. `origin` is where the
    /// block's first node lies in the space of the packed positions.
    pub fn add(&mut self, slot: Slot, vertices: &[u8], indices: &[u8], origin: Vec3) {
        let positions = vertices
            .as_chunks::<VERTEX_SIZE>()
            .0
            .iter()
            .map(|v| {
                let f = |at: usize| f32::from_le_bytes([v[at], v[at + 1], v[at + 2], v[at + 3]]);
                Vec3::new(f(0), f(4), f(8)) - origin
            })
            .collect();
        let indices = indices.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        self.order.push(self.parts.len() as u16);
        self.parts.push(Part { slot, positions, indices });
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    pub fn triangles(&self) -> u32 {
        self.parts.iter().map(|p| p.indices.len() as u32 / 3).sum()
    }

    /// Whether the block holds more than its mesh: a sorter, or an order of its own on the GPU.
    pub fn is_held(&self) -> bool {
        self.sorter.is_some() || self.sorted
    }

    pub fn has_sorter(&self) -> bool {
        self.sorter.is_some()
    }

    pub fn holds(&self, slot: &Slot) -> bool {
        self.parts.iter().any(|p| p.slot == *slot)
    }

    /// The places of the parts, in drawing order.
    pub fn slots(&self) -> impl Iterator<Item = Slot> + '_ {
        self.order.iter().filter_map(|&i| Some(self.parts.get(i as usize)?.slot))
    }

    fn put(part: &Part, indices: impl Iterator<Item = u32>, data: &mut Vec<u8>, writes: &mut Vec<IndexWrite>) {
        let start = data.len();
        for i in indices {
            // The place lies in a buffer of at most 65536 vertices, so this fits.
            data.extend_from_slice(&((i + part.slot.vertex_start) as u16).to_le_bytes());
        }
        // The place holds an even number of indices. What is left of it is filled with
        // triangles without area: the triangles that were left out must not stay behind.
        let whole = part.slot.index_count.next_multiple_of(2) as usize * 2;
        data.resize(start + whole, 0);
        writes.push(IndexWrite {
            page: part.slot.page,
            index_start: part.slot.index_start,
            indices: start..start + whole,
        });
    }

    /// Puts the triangles in order for a camera at `camera`, in BS units relative to the
    /// block's first node. The indices are added to `data`, and where they go to `writes`.
    /// Returns whether the order of the parts has changed.
    ///
    /// Triangles of one part are in exact order. Parts are drawn one after the other, the one
    /// with the nearest triangle last, which is what Luanti does by default
    /// (`transparency_sorting_group_by_buffers`).
    pub fn sort(
        &mut self,
        camera: Vec3,
        scratch: &mut SortedTriangles,
        data: &mut Vec<u8>,
        writes: &mut Vec<IndexWrite>,
    ) -> bool {
        if self.sorter.is_none() {
            let buffers = self
                .parts
                .iter()
                .map(|p| MeshBuffer {
                    key: BufferKey { material: MaterialKind::Alpha, ..Default::default() },
                    vertices: p
                        .positions
                        .iter()
                        .map(|&pos| Vertex { pos, ..Default::default() })
                        .collect(),
                    indices: p.indices.iter().map(|&i| u32::from(i)).collect(),
                })
                .collect();
            let mesh = BlockMesh { buffers, center: self.center, ..Default::default() };
            self.sorter = TransparentSorter::new(&mesh);
        }
        let Some(sorter) = &mut self.sorter else {
            return false;
        };
        sorter.sort_transparent(camera, true, scratch);
        self.sorted = true;

        let mut order: Vec<u16> = Vec::with_capacity(self.parts.len());
        for run in &scratch.runs {
            let Some(part) = self.parts.get(run.buffer as usize) else {
                continue;
            };
            let range = run.start as usize..(run.start + run.count) as usize;
            let Some(indices) = scratch.indices.get(range) else {
                continue;
            };
            Self::put(part, indices.iter().copied(), data, writes);
            order.push(run.buffer as u16);
        }
        // A part that is seen exactly edge-on as a whole has no run.
        for (i, part) in self.parts.iter().enumerate() {
            if !order.contains(&(i as u16)) {
                Self::put(part, std::iter::empty(), data, writes);
                order.push(i as u16);
            }
        }
        let changed = order != self.order;
        self.order = order;
        changed
    }

    /// The block is too far away for its order to matter: forgets the sorter and, if the
    /// block was sorted, writes the order of the mesh again. Returns whether the order of the
    /// parts has changed.
    pub fn release(&mut self, data: &mut Vec<u8>, writes: &mut Vec<IndexWrite>) -> bool {
        self.sorter = None;
        if !std::mem::take(&mut self.sorted) {
            return false;
        }
        for part in &self.parts {
            Self::put(part, part.indices.iter().map(|&i| u32::from(i)), data, writes);
        }
        let order: Vec<u16> = (0..self.parts.len() as u16).collect();
        let changed = order != self.order;
        self.order = order;
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The faces of `nodes` cubes in a grid, as a packed part would hold them.
    fn cubes(nodes: &[[i32; 3]]) -> BlendFaces {
        let mut vertices = Vec::new();
        let mut indices: Vec<u8> = Vec::new();
        let mut count = 0u16;
        for n in nodes {
            let c = Vec3::new(n[0] as f32, n[1] as f32, n[2] as f32) * 10.0;
            for axis in 0..3 {
                for sign in [-5.0f32, 5.0] {
                    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                    for (du, dv) in [(-5.0, -5.0), (-5.0, 5.0), (5.0, 5.0), (5.0, -5.0)] {
                        let mut p = c;
                        p[axis] += sign;
                        p[u] += du;
                        p[v] += dv;
                        let mut bytes = [0u8; VERTEX_SIZE];
                        for (i, f) in [p.x, p.y, p.z].iter().enumerate() {
                            bytes[i * 4..i * 4 + 4].copy_from_slice(&f.to_le_bytes());
                        }
                        vertices.extend_from_slice(&bytes);
                    }
                    for i in [0, 1, 2, 2, 3, 0] {
                        indices.extend_from_slice(&(count + i).to_le_bytes());
                    }
                    count += 4;
                }
            }
        }
        let slot = Slot {
            page: 0,
            vertex_start: 0,
            vertex_count: u32::from(count),
            index_start: 0,
            index_count: indices.len() as u32 / 2,
        };
        let mut faces = BlendFaces::new(Vec3::splat(75.0));
        faces.add(slot, &vertices, &indices, Vec3::ZERO);
        faces
    }

    /// How long the first sort and the later ones take; the budget of a frame rests on it.
    /// `cargo test -p ruanti-client --no-default-features --features visibility --release
    /// --lib -- --ignored --nocapture sorting_takes`
    #[test]
    #[ignore]
    fn sorting_takes() {
        let water: Vec<[i32; 3]> =
            (0..16).flat_map(|x| (0..16).map(move |z| [x, 8, z])).collect();
        let lattice: Vec<[i32; 3]> = (0..16)
            .flat_map(|x| (0..16).flat_map(move |y| (0..16).map(move |z| [x, y, z])))
            .filter(|n| n.iter().all(|c| c % 2 == 0))
            .collect();
        for (name, nodes) in [("a layer of 256 cubes", water), ("512 cubes apart", lattice)] {
            let mut scratch = SortedTriangles::default();
            let (mut data, mut writes) = (Vec::new(), Vec::new());
            let mut faces = cubes(&nodes);
            let start = std::time::Instant::now();
            faces.sort(Vec3::new(31.0, 120.0, -40.0), &mut scratch, &mut data, &mut writes);
            let first = start.elapsed();
            let start = std::time::Instant::now();
            let rounds = 50;
            for i in 0..rounds {
                data.clear();
                writes.clear();
                let camera = Vec3::new(31.0 + i as f32 * 10.0, 120.0, -40.0);
                faces.sort(camera, &mut scratch, &mut data, &mut writes);
            }
            let later = start.elapsed() / rounds;
            println!("{name}: {} triangles, first sort {first:?}, later {later:?}", faces.triangles());
        }
    }
}
