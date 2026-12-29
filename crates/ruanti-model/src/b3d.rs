//! Blitz3D models.
//!
//! Chunks nest: a four letter name, a length, then content. Luanti checks that a chunk fits into
//! its parent, but individual values may run over the end of their chunk, and past the end of the
//! file they read as whatever was there before. Here they read as zero.
use crate::builder::{Builder, Vertex};
use crate::math::{self, Transform, stored_quat};
use crate::model::{Format, JointKeys, Model, Pose};
use glam::{Mat4, Vec2, Vec3};
use ruanti_types::Color;

const CHUNK_HEADER: usize = 8;
const MAX_TEXTURES: usize = 4;
/// Texture flag: uses the second set of texture coordinates (a light map).
const TEXTURE_SECOND_UV: i32 = 65536;

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn bytes<const N: usize>(&mut self) -> [u8; N] {
        let mut out = [0; N];
        let rest = &self.data[self.pos..];
        let n = rest.len().min(N);
        out[..n].copy_from_slice(&rest[..n]);
        self.pos += n;
        out
    }

    fn i32(&mut self) -> i32 {
        i32::from_le_bytes(self.bytes())
    }

    fn f32(&mut self) -> f32 {
        f32::from_le_bytes(self.bytes())
    }

    fn vec3(&mut self) -> Vec3 {
        Vec3::new(self.f32(), self.f32(), self.f32())
    }

    /// Stored with the real part first.
    fn quat(&mut self) -> glam::Quat {
        let [w, x, y, z] = [self.f32(), self.f32(), self.f32(), self.f32()];
        stored_quat(x, y, z, w)
    }

    fn string(&mut self) -> String {
        let rest = &self.data[self.pos..];
        let len = rest.iter().position(|&c| c == 0);
        self.pos += len.map_or(rest.len(), |n| n + 1);
        String::from_utf8_lossy(&rest[..len.unwrap_or(rest.len())]).into_owned()
    }

    /// Name and end of the next chunk, which must end before `limit`.
    fn chunk(&mut self, limit: usize) -> Result<([u8; 4], usize), String> {
        let space = limit.saturating_sub(self.pos);
        let start = self.pos;
        let name = self.bytes();
        match usize::try_from(self.i32()) {
            Ok(size) if size.saturating_add(CHUNK_HEADER) <= space => {
                Ok((name, start + CHUNK_HEADER + size))
            }
            _ => Err(format!("invalid chunk size at byte {start}")),
        }
    }
}

struct Texture {
    flags: i32,
    scale: Vec2,
}

struct Brush {
    color: [f32; 4],
    /// Of the first texture.
    uv_scale: Vec2,
}

/// Where a vertex of the file ended up.
#[derive(Clone, Copy)]
struct Placed {
    buffer: u32,
    index: u32,
}

struct Loader<'a> {
    r: Reader<'a>,
    out: Builder,
    textures: Vec<Texture>,
    brushes: Vec<Brush>,
    vertices: Vec<Vertex>,
    placed: Vec<Option<Placed>>,
    /// First vertex of the current mesh. Bones that follow refer to it.
    first_vertex: usize,
    mesh_has_normals: bool,
    mesh_has_colors: bool,
}

pub fn load(data: &[u8]) -> Result<Model, String> {
    let mut l = Loader {
        r: Reader { data, pos: 0 },
        out: Builder::new(Format::B3d),
        textures: Vec::new(),
        brushes: Vec::new(),
        vertices: Vec::new(),
        placed: Vec::new(),
        first_vertex: 0,
        mesh_has_normals: false,
        mesh_has_colors: false,
    };
    let (name, end) = l.r.chunk(data.len())?;
    if &name != b"BB3D" {
        return Err("no BB3D header".into());
    }
    let _version = l.r.i32();
    while l.r.pos < end {
        let (name, chunk_end) = l.r.chunk(end)?;
        match &name {
            b"TEXS" => l.textures(chunk_end),
            b"BRUS" => l.brushes(chunk_end),
            b"NODE" => l.nodes(chunk_end)?,
            _ => l.r.pos = chunk_end,
        }
    }
    l.out.finish()
}

fn color(rgba: [f32; 4]) -> Color {
    let [r, g, b, a] = rgba.map(|v| (v * 255.0 + 0.5).floor() as i32 as u8);
    Color::argb(a, r, g, b)
}

impl Loader<'_> {
    fn textures(&mut self, end: usize) {
        while self.r.pos < end {
            let _name = self.r.string();
            let flags = self.r.i32();
            let _blend = self.r.i32();
            let _position = [self.r.f32(), self.r.f32()];
            let scale = Vec2::new(self.r.f32(), self.r.f32());
            let _angle = self.r.f32();
            self.textures.push(Texture { flags, scale });
        }
    }

    fn brushes(&mut self, end: usize) {
        let ids_per_brush = self.r.i32() as u32 as usize;
        let used = ids_per_brush.min(MAX_TEXTURES);
        while self.r.pos < end {
            let _name = self.r.string();
            let color = [self.r.f32(), self.r.f32(), self.r.f32(), self.r.f32()];
            let _shininess = self.r.f32();
            let _blend = self.r.i32();
            let _fx = self.r.i32();
            let mut ids = [None; MAX_TEXTURES];
            for id in &mut ids[..used] {
                let n = self.r.i32();
                // Compared after cutting to 16 bits, as Luanti does.
                *id = (n >= 0 && usize::from(n as u16) < self.textures.len())
                    .then_some(usize::from(n as u16));
            }
            let skipped = (ids_per_brush - used).saturating_mul(4);
            self.r.pos = self.r.pos.saturating_add(skipped).min(self.r.data.len());

            // The light map is not the main texture.
            if ids[0].is_some_and(|i| self.textures[i].flags & TEXTURE_SECOND_UV != 0) {
                ids.swap(0, 1);
            }
            let main = ids[..used].iter().flatten().next().copied();
            let uv_scale = main.map_or(Vec2::ONE, |i| self.textures[i].scale);
            self.brushes.push(Brush { color, uv_scale });
        }
    }

    /// A node and everything below it. Kept on a list, not on the stack: the file decides how
    /// deep it goes.
    fn nodes(&mut self, end: usize) -> Result<(), String> {
        let mut open: Vec<(usize, u16, Mat4)> = Vec::new();
        self.node_header(&mut open, end)?;
        while let Some(&(end, joint, global)) = open.last() {
            if self.r.pos >= end {
                open.pop();
                continue;
            }
            let (name, chunk_end) = self.r.chunk(end)?;
            match &name {
                b"NODE" => self.node_header(&mut open, chunk_end)?,
                b"MESH" => self.mesh(chunk_end, &global)?,
                b"BONE" => self.bone(chunk_end, joint)?,
                b"KEYS" => self.keys(chunk_end, joint),
                b"ANIM" => {
                    let _flags = self.r.i32();
                    let _frames = self.r.i32();
                    let fps = self.r.f32();
                    self.out.file_fps.get_or_insert(fps);
                }
                _ => self.r.pos = chunk_end,
            }
        }
        Ok(())
    }

    fn node_header(
        &mut self,
        open: &mut Vec<(usize, u16, Mat4)>,
        end: usize,
    ) -> Result<(), String> {
        let name = self.r.string();
        let translation = self.r.vec3();
        let scale = self.r.vec3();
        let rotation = self.r.quat();
        let pose = Transform {
            translation,
            rotation,
            scale,
        };
        let parent = open.last();
        let joint = self.out.add_joint(Some(name), parent.map(|p| p.1))?;
        self.out.joints[joint as usize].pose = Pose::Trs(pose);
        let global = parent.map_or(Mat4::IDENTITY, |p| p.2) * pose.to_matrix();
        open.push((end, joint, global));
        Ok(())
    }

    fn check_brush(&self, id: i32) -> Result<Option<usize>, String> {
        match usize::try_from(id) {
            Ok(id) if id < self.brushes.len() => Ok(Some(id)),
            _ if id == -1 => Ok(None),
            _ => Err(format!("brush {id} does not exist")),
        }
    }

    fn mesh(&mut self, end: usize, global: &Mat4) -> Result<(), String> {
        self.first_vertex = self.vertices.len();
        self.mesh_has_normals = false;
        self.mesh_has_colors = false;
        // Checked only once there are triangles. Colours come from the brush of the triangles.
        let brush = self.r.i32();
        while self.r.pos < end {
            let (name, chunk_end) = self.r.chunk(end)?;
            match &name {
                b"VRTS" => self.vertex_chunk(chunk_end, global)?,
                b"TRIS" => {
                    self.check_brush(brush)?;
                    self.triangles(chunk_end)?;
                }
                _ => self.r.pos = chunk_end,
            }
        }
        Ok(())
    }

    fn vertex_chunk(&mut self, end: usize, global: &Mat4) -> Result<(), String> {
        let flags = self.r.i32();
        let (uv_sets, uv_size) = (self.r.i32(), self.r.i32());
        if !(0..3).contains(&uv_sets) || !(0..4).contains(&uv_size) {
            return Err("too many texture coordinates".into());
        }
        let (has_normal, has_color) = (flags & 1 != 0, flags & 2 != 0);
        self.mesh_has_normals |= has_normal;
        self.mesh_has_colors |= has_color;
        while self.r.pos < end {
            let mut v = Vertex {
                position: self.r.vec3(),
                ..Vertex::default()
            };
            if has_normal {
                v.normal = self.r.vec3();
            }
            if has_color {
                v.color = color([self.r.f32(), self.r.f32(), self.r.f32(), self.r.f32()]);
            }
            for set in 0..uv_sets {
                let mut uv = [0.0; 3];
                for value in &mut uv[..uv_size as usize] {
                    *value = self.r.f32();
                }
                if set == 0 && uv_size >= 2 {
                    v.uv = Vec2::new(uv[0], uv[1]);
                }
            }
            v.position = global.transform_point3(v.position);
            v.normal = math::normalize(math::rotate_and_scale(global, v.normal));
            self.vertices.push(v);
            self.placed.push(None);
        }
        Ok(())
    }

    fn triangles(&mut self, end: usize) -> Result<(), String> {
        let buffer = self.out.add_buffer()?;
        let brush_id = self.r.i32();
        let brush = self.check_brush(brush_id)?.map(|i| &self.brushes[i]);
        let out = &mut self.out.buffers[buffer];
        while self.r.pos < end {
            let mut triangle = [0u16; 3];
            let ids = [self.r.i32(), self.r.i32(), self.r.i32()];
            for id in ids {
                let in_range = usize::try_from(id)
                    .is_ok_and(|id| id < self.vertices.len() - self.first_vertex);
                if !in_range {
                    return Err(format!("vertex {id} does not exist"));
                }
            }
            for (corner, id) in triangle.iter_mut().zip(ids) {
                let id = self.first_vertex + id as usize;
                let placed = match self.placed[id] {
                    Some(p) if p.buffer as usize == buffer => p,
                    // New, or last used by another buffer: bones then move only this copy.
                    _ => {
                        let mut v = self.vertices[id];
                        if let Some(brush) = brush {
                            if !self.mesh_has_colors {
                                v.color = color(brush.color);
                            } else if v.color.a() == 255 {
                                v.color = v.color.with_alpha((brush.color[3] * 255.0) as i32 as u8);
                            }
                            v.uv *= brush.uv_scale;
                        }
                        let p = Placed {
                            buffer: buffer as u32,
                            index: out.positions.len() as u32,
                        };
                        out.push(v);
                        self.placed[id] = Some(p);
                        p
                    }
                };
                // Wraps in buffers with more than 65536 vertices, as in Luanti.
                *corner = placed.index as u16;
            }
            out.indices.extend(triangle);
        }
        if !self.mesh_has_normals {
            out.recalculate_normals(true);
        }
        Ok(())
    }

    fn bone(&mut self, end: usize, joint: u16) -> Result<(), String> {
        while self.r.pos < end {
            let id = self.r.i32() as u32;
            let strength = self.r.f32();
            let id = id.wrapping_add(self.first_vertex as u32) as usize;
            match self.placed.get(id) {
                None => return Err(format!("bone moves vertex {id}, which does not exist")),
                Some(None) => log::debug!("b3d: bone moves a vertex that no triangle uses"),
                Some(Some(p)) => self.out.buffers[p.buffer as usize].add_weight(
                    p.index as usize,
                    joint,
                    strength,
                ),
            }
        }
        Ok(())
    }

    fn keys(&mut self, end: usize, joint: u16) {
        let flags = self.r.i32();
        let mut keys = JointKeys {
            joint,
            ..JointKeys::default()
        };
        while self.r.pos < end {
            // The format counts from 1, Luanti from 0.
            let time = (self.r.i32().max(1) - 1) as f32;
            if flags & 1 != 0 {
                keys.position.push(time, self.r.vec3());
            }
            if flags & 2 != 0 {
                keys.scale.push(time, self.r.vec3());
            }
            if flags & 4 != 0 {
                keys.rotation.push(time, self.r.quat());
            }
        }
        self.out.single_animation().joints.push(keys);
    }
}
