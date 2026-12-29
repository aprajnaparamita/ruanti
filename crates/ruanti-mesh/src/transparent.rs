//! Back-to-front order for blended triangles: Luanti's `MapBlockBspTree`.
use glam::Vec3;
use ruanti_types::{BS, BlockMesh};

#[derive(Clone, Copy, Debug)]
struct Triangle {
    buffer: u32,
    indices: [u32; 3],
    centroid: Vec3,
    /// Not normalized; its length is twice the area.
    normal: Vec3,
}

#[derive(Clone, Debug)]
struct Node {
    normal: Vec3,
    origin: Vec3,
    /// Triangles on the plane: a range of `refs`.
    refs: (u32, u32),
    front: Option<u32>,
    back: Option<u32>,
}

/// Sorts the blended triangles of one mesh. Building it costs far more than sorting, so keep it
/// with the mesh.
#[derive(Clone, Debug, Default)]
pub struct TransparentSorter {
    triangles: Vec<Triangle>,
    nodes: Vec<Node>,
    refs: Vec<u32>,
    root: Option<u32>,
    order: Vec<u32>,
}

/// Consecutive indices to draw with one material.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrawRun {
    /// Index into [`BlockMesh::buffers`].
    pub buffer: u32,
    /// Range of [`SortedTriangles::indices`].
    pub start: u32,
    pub count: u32,
}

/// Blended triangles in drawing order. The indices refer to the vertices of the run's buffer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SortedTriangles {
    pub indices: Vec<u32>,
    pub runs: Vec<DrawRun>,
}

impl TransparentSorter {
    /// `None` if the mesh has nothing to sort.
    pub fn new(mesh: &BlockMesh) -> Option<Self> {
        let mut s = TransparentSorter::default();
        for (b, buffer) in mesh.buffers.iter().enumerate() {
            if !buffer.key.material.is_transparent() {
                continue;
            }
            for t in buffer.indices.as_chunks::<3>().0 {
                let [v1, v2, v3] = t.map(|i| buffer.vertices[i as usize].pos);
                s.triangles.push(Triangle {
                    buffer: b as u32,
                    indices: *t,
                    centroid: (v1 + v2 + v3) / 3.0,
                    normal: (v2 - v1).cross(v3 - v1),
                });
            }
        }
        if s.triangles.is_empty() {
            return None;
        }
        // The bounding sphere sits in the middle of the chunk, which gives its size back.
        let side = mesh.center.x / BS * 2.0 + 1.0;
        let all = (0..s.triangles.len() as u32).collect();
        let middle = Vec3::splat((side + 1.0) * 0.5 * BS);
        s.root = s.build(Vec3::X, middle, side * 0.25 * BS, all, 0);
        Some(s)
    }

    pub fn triangle_count(&self) -> usize {
        self.triangles.len()
    }

    fn build(
        &mut self,
        normal: Vec3,
        origin: Vec3,
        delta: f32,
        list: Vec<u32>,
        depth: u32,
    ) -> Option<u32> {
        if list.is_empty() {
            return None;
        }
        if list.len() == 1 || delta < 0.01 {
            return Some(self.push(normal, origin, &list, None, None));
        }
        let (mut front, mut back, mut on_plane) = (Vec::new(), Vec::new(), Vec::new());
        for i in list {
            let d = normal.dot(self.triangles[i as usize].centroid - origin);
            if d > 0.0 {
                front.push(i);
            } else if d < 0.0 {
                back.push(i);
            } else {
                on_plane.push(i);
            }
        }
        let next_delta = if depth % 3 == 2 { delta / 2.0 } else { delta };
        let next = |s: &Self, list: &[u32], origin: Vec3| {
            // Down at the size of a node, split along the triangles themselves.
            if next_delta < 5.0 {
                let t = &s.triangles[s.split_candidate(list) as usize];
                (t.normal, t.centroid)
            } else {
                (Vec3::new(normal.z, normal.x, normal.y), origin)
            }
        };
        let (only_front, only_back) = (
            back.is_empty() && on_plane.is_empty(),
            front.is_empty() && on_plane.is_empty(),
        );
        let mut sides = [None, None];
        for (side, list, sign) in [(0, front, 1.0), (1, back, -1.0)] {
            if !list.is_empty() {
                let (n, o) = next(self, &list, origin + sign * delta * normal);
                sides[side] = self.build(n, o, next_delta, list, depth + 1);
            }
        }
        // No node of its own if this plane did not split anything.
        if only_front {
            return sides[0];
        }
        if only_back {
            return sides[1];
        }
        Some(self.push(normal, origin, &on_plane, sides[0], sides[1]))
    }

    fn push(
        &mut self,
        normal: Vec3,
        origin: Vec3,
        list: &[u32],
        front: Option<u32>,
        back: Option<u32>,
    ) -> u32 {
        let start = self.refs.len() as u32;
        self.refs.extend_from_slice(list);
        let refs = (start, self.refs.len() as u32);
        self.nodes.push(Node {
            normal,
            origin,
            refs,
            front,
            back,
        });
        self.nodes.len() as u32 - 1
    }

    /// The largest triangle; among equals, the one nearest to the middle.
    fn split_candidate(&self, list: &[u32]) -> u32 {
        let n = list.len() as f32;
        let tri = |i: u32| &self.triangles[i as usize];
        let center = list
            .iter()
            .fold(Vec3::ZERO, |sum, &i| sum + tri(i).centroid / n);
        let rank = |i: u32| {
            let t = tri(i);
            (
                t.normal.length_squared() / 4.0,
                (t.centroid - center).length_squared(),
            )
        };
        let mut best = list[0];
        let (mut area, mut distance) = rank(best);
        for &i in list {
            let (a, d) = rank(i);
            if a > area || (a == area && d < distance) {
                (best, area, distance) = (i, a, d);
            }
        }
        best
    }

    fn traverse(&mut self, node: Option<u32>, camera: Vec3) {
        let Some(i) = node else { return };
        let n = &self.nodes[i as usize];
        let d = n.normal.dot(camera - n.origin);
        let refs = n.refs.0 as usize..n.refs.1 as usize;
        let (far, near) = if d > 0.0 {
            (n.back, n.front)
        } else {
            (n.front, n.back)
        };
        self.traverse(far, camera);
        if d != 0.0 {
            // Seen edge-on, triangles on the plane have no area.
            self.order.extend_from_slice(&self.refs[refs]);
        }
        self.traverse(near, camera);
    }

    /// Orders the triangles back to front for a camera position in BS units relative to the
    /// chunk's first node.
    ///
    /// With `group`, all triangles of a buffer go into one run, and the buffer with the nearest
    /// triangle comes last. That is the default in Luanti (`transparency_sorting_group_by_buffers`):
    /// fewer draw calls for a wrong order where different materials mix.
    pub fn sort_transparent(&mut self, camera: Vec3, group: bool, out: &mut SortedTriangles) {
        out.indices.clear();
        out.runs.clear();
        self.order.clear();
        self.traverse(self.root, camera);
        out.indices.reserve(self.order.len() * 3);
        if !group {
            for &i in &self.order {
                let t = &self.triangles[i as usize];
                if out.runs.last().is_none_or(|r| r.buffer != t.buffer) {
                    let start = out.indices.len() as u32;
                    out.runs.push(DrawRun {
                        buffer: t.buffer,
                        start,
                        count: 0,
                    });
                }
                out.indices.extend_from_slice(&t.indices);
                if let Some(run) = out.runs.last_mut() {
                    run.count += 3;
                }
            }
            return;
        }
        // Buffers by their nearest triangle, then reversed.
        for &i in self.order.iter().rev() {
            let buffer = self.triangles[i as usize].buffer;
            match out.runs.iter_mut().find(|r| r.buffer == buffer) {
                Some(run) => run.count += 3,
                None => out.runs.push(DrawRun {
                    buffer,
                    start: 0,
                    count: 3,
                }),
            }
        }
        out.runs.reverse();
        let mut start = 0;
        for run in &mut out.runs {
            run.start = start;
            start += run.count;
        }
        out.indices.resize(start as usize, 0);
        let mut fill: Vec<u32> = out.runs.iter().map(|r| r.start).collect();
        for &i in &self.order {
            let t = &self.triangles[i as usize];
            if let Some(r) = out.runs.iter().position(|r| r.buffer == t.buffer) {
                let at = fill[r] as usize;
                out.indices[at..at + 3].copy_from_slice(&t.indices);
                fill[r] += 3;
            }
        }
    }
}
