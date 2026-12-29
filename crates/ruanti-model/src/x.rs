//! DirectX `.x` models, text and binary. Compressed ones are refused, as in Luanti.
//!
//! The text format is read token by token with C's number parsing. Missing separators are
//! forgiven the way Luanti forgives them, by stepping back one character, so files that load
//! there load here.
use crate::builder::{Builder, Vertex};
use crate::math::{self, quat_from_matrix, stored_quat};
use crate::model::{Buffer, Format, JointKeys, Model, Pose};
use crate::num::{is_space, strtod, strtoul};
use glam::{Mat4, Vec2, Vec3};
use ruanti_types::Color;
use std::borrow::Cow;
use std::collections::HashMap;

/// Why reading stopped.
enum Stop {
    /// The file ended inside something Luanti does not care about. What was read so far counts.
    Early,
    Error(String),
}

type Read<T = ()> = Result<T, Stop>;

fn error<T>(reason: impl Into<String>) -> Read<T> {
    Err(Stop::Error(reason.into()))
}

type Token<'a> = Cow<'a, [u8]>;

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    binary: bool,
    wide_floats: bool,
    /// Numbers left in the current binary list.
    list_left: u32,
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a [u8] {
        &self.data[self.pos..]
    }

    fn eof(&self) -> bool {
        self.pos >= self.data.len()
    }

    fn peek(&self, ahead: usize) -> u8 {
        self.data.get(self.pos + ahead).copied().unwrap_or(0)
    }

    fn advance(&mut self, n: usize) {
        self.pos = self.pos.saturating_add(n).min(self.data.len());
    }

    fn back(&mut self) {
        self.pos = self.pos.saturating_sub(1);
    }

    fn bytes<const N: usize>(&mut self) -> [u8; N] {
        let mut out = [0; N];
        let n = self.rest().len().min(N);
        out[..n].copy_from_slice(&self.rest()[..n]);
        self.pos += n;
        out
    }

    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.bytes())
    }

    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.bytes())
    }

    fn skip_line(&mut self) {
        while !self.eof() {
            let c = self.peek(0);
            self.pos += 1;
            if c == b'\n' || c == b'\r' {
                break;
            }
        }
    }

    fn at_comment(&self) -> bool {
        self.peek(0) == b'#' || (self.peek(0) == b'/' && self.peek(1) == b'/')
    }

    fn skip_blanks(&mut self) {
        loop {
            while !self.eof() && is_space(self.peek(0)) {
                self.pos += 1;
            }
            if self.eof() || !self.at_comment() {
                break;
            }
            self.skip_line();
        }
    }

    fn skip_to_number(&mut self) {
        while !self.eof() && !matches!(self.peek(0), b'-' | b'.' | b'0'..=b'9') {
            if self.at_comment() {
                self.skip_line();
            } else {
                self.pos += 1;
            }
        }
    }

    fn binary_string(&mut self) -> &'a [u8] {
        let len = self.u32() as usize;
        let s = &self.rest()[..len.min(self.rest().len())];
        self.pos += s.len();
        s
    }

    /// The next token, empty at the end of the file.
    fn token(&mut self) -> Token<'a> {
        if self.binary {
            self.binary_token()
        } else {
            self.text_token()
        }
    }

    fn text_token(&mut self) -> Token<'a> {
        self.skip_blanks();
        let rest = self.rest();
        let delimiter = |c: &u8| matches!(c, b';' | b'}' | b'{' | b',');
        let len = match rest.first() {
            Some(c) if delimiter(c) => 1,
            _ => rest
                .iter()
                .position(|c| is_space(*c) || delimiter(c))
                .unwrap_or(rest.len()),
        };
        self.pos += len;
        rest[..len].into()
    }

    fn binary_token(&mut self) -> Token<'a> {
        let kind = self.u16();
        if self.eof() {
            return Cow::default();
        }
        let text: &'static [u8] = match kind {
            1 => return self.binary_string().into(),
            2 => {
                let s = self.binary_string();
                self.advance(2);
                return s.into();
            }
            3 => {
                self.advance(4);
                b"<integer>"
            }
            5 => {
                self.advance(16);
                b"<guid>"
            }
            6 => {
                let len = self.u32() as usize;
                self.advance(len.saturating_mul(4));
                b"<int_list>"
            }
            7 => {
                let len = self.u32() as usize;
                self.advance(len.saturating_mul(if self.wide_floats { 8 } else { 4 }));
                b"<flt_list>"
            }
            0x0a => b"{",
            0x0b => b"}",
            0x0c => b"(",
            0x0d => b")",
            0x0e => b"[",
            0x0f => b"]",
            0x10 => b"<",
            0x11 => b">",
            0x12 => b".",
            0x13 => b",",
            0x14 => b";",
            0x1f => b"template",
            // Type names, which only occur in templates.
            0x28..=0x34 => b"<type>",
            // Unknown: Luanti treats this like the end of the file.
            _ => b"",
        };
        text.into()
    }

    /// A string in quotes with a semicolon after it, or a binary string.
    fn quoted(&mut self) -> Read<Token<'a>> {
        if self.binary {
            return Ok(self.binary_token());
        }
        self.skip_blanks();
        if self.peek(0) != b'"' {
            return error("expected a string");
        }
        self.pos += 1;
        let rest = self.rest();
        match rest.iter().position(|&c| c == b'"') {
            Some(len) if rest.get(len + 1) == Some(&b';') => {
                self.pos += len + 2;
                Ok(rest[..len].into())
            }
            _ => error("unfinished string"),
        }
    }

    fn next_in_list(&mut self, list_token: u16) {
        if self.list_left == 0 {
            self.list_left = if self.u16() == list_token {
                self.u32()
            } else {
                1
            };
        }
        self.list_left = self.list_left.wrapping_sub(1);
    }

    fn int(&mut self) -> u32 {
        if self.binary {
            self.next_in_list(6);
            return self.u32();
        }
        self.skip_to_number();
        let (value, len) = strtoul(self.rest());
        self.pos += len;
        value
    }

    fn float(&mut self) -> f32 {
        if self.binary {
            self.next_in_list(7);
            return if self.wide_floats {
                f64::from_le_bytes(self.bytes()) as f32
            } else {
                f32::from_le_bytes(self.bytes())
            };
        }
        self.skip_to_number();
        let (value, len) = strtod(self.rest());
        self.pos += len;
        value as f32
    }

    /// How many things follow, at `numbers` numbers each. A count that the rest of the file has
    /// no room for is cut, so that it cannot make us allocate anything: reading then arrives at
    /// the end of the file, and Luanti only has zeros from there on. It is cut to a few more than
    /// fit, as a face at the end still needs its 3 corners.
    fn count(&mut self, numbers: usize) -> usize {
        let n = self.int() as usize;
        let smallest = if self.binary {
            4 * numbers
        } else {
            2 * numbers - 1
        };
        n.min(self.rest().len() / smallest + 3)
    }

    fn vec2(&mut self) -> Vec2 {
        Vec2::new(self.float(), self.float())
    }

    fn vec3(&mut self) -> Vec3 {
        Vec3::new(self.float(), self.float(), self.float())
    }

    fn matrix(&mut self) -> Mat4 {
        let m = std::array::from_fn(|_| self.float());
        self.semicolons(1);
        Mat4::from_cols_array(&m)
    }

    fn color(&mut self) -> Color {
        let [r, g, b, a] =
            std::array::from_fn(|_| (self.float() * 255.0 + 0.5).floor() as i32 as u8);
        self.semicolons(1);
        Color::argb(a, r, g, b)
    }

    /// Whether they were there. If not, only the last character read is given back.
    fn semicolons(&mut self, n: usize) -> bool {
        if self.binary {
            return true;
        }
        for _ in 0..n {
            if *self.token() != *b";" {
                self.back();
                return false;
            }
        }
        true
    }

    /// Optional name, then an opening brace.
    fn open(&mut self) -> Read<Token<'a>> {
        let name = self.token();
        if *name == *b"{" {
            return Ok(Cow::default());
        }
        if *self.token() == *b"{" {
            Ok(name)
        } else {
            error("expected {")
        }
    }

    fn close(&mut self) -> Read {
        if *self.token() == *b"}" {
            Ok(())
        } else {
            error("expected }")
        }
    }

    /// The next token inside an object; `None` at its closing brace.
    fn member(&mut self) -> Read<Option<Token<'a>>> {
        let token = self.token();
        match &*token {
            b"" => error("unexpected end of file"),
            b"}" => Ok(None),
            _ => Ok(Some(token)),
        }
    }

    fn skip_object(&mut self) -> Read {
        let mut depth = 0usize;
        loop {
            match &*self.token() {
                b"" => return Err(Stop::Early),
                b"{" => depth += 1,
                // Closing braces before the object opens are ignored.
                b"}" if depth > 0 => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(());
                    }
                }
                _ => {}
            }
        }
    }
}

struct Weight {
    joint: u16,
    vertex: u32,
    strength: f32,
}

#[derive(Default)]
struct Mesh {
    joint: Option<u16>,
    vertices: Vec<Vertex>,
    /// Triangles, faces with more corners are already split.
    indices: Vec<u32>,
    /// Index count of each face in the file.
    face_sizes: Vec<u32>,
    /// One per triangle, or none at all.
    materials: Vec<u32>,
    material_count: usize,
    weights: Vec<Weight>,
    has_skin: bool,
    has_colors: bool,
}

struct Loader<'a> {
    r: Reader<'a>,
    out: Builder,
    meshes: Vec<Mesh>,
    joints_by_name: HashMap<Vec<u8>, u16>,
    /// Joint to its place in the animation.
    keys_of_joint: HashMap<u16, usize>,
}

pub fn load(data: &[u8]) -> Result<Model, String> {
    if data.len() < 16 || !data.starts_with(b"xof ") {
        return Err("no xof header".into());
    }
    let binary = match &data[8..12] {
        b"txt " => false,
        b"bin " => true,
        _ => return Err("compressed files are not supported".into()),
    };
    let wide_floats = match &data[12..16] {
        b"0032" => false,
        b"0064" => true,
        _ => return Err("unknown float size".into()),
    };
    let mut l = Loader {
        r: Reader {
            data,
            pos: 16,
            binary,
            wide_floats,
            list_left: 0,
        },
        out: Builder::new(Format::X),
        meshes: Vec::new(),
        joints_by_name: HashMap::new(),
        keys_of_joint: HashMap::new(),
    };
    if !binary {
        l.r.skip_line();
    }
    match l.objects() {
        Ok(()) | Err(Stop::Early) => {}
        Err(Stop::Error(e)) => return Err(format!("{e} near byte {}", l.r.pos)),
    }
    for mesh in std::mem::take(&mut l.meshes) {
        mesh.finish(&mut l.out)?;
    }
    l.out.finish()
}

impl<'a> Loader<'a> {
    fn objects(&mut self) -> Read {
        loop {
            match &*self.r.token() {
                b"" => return Ok(()),
                b"template" => self.template()?,
                b"Frame" => self.frames()?,
                b"Mesh" => self.mesh(None)?,
                b"AnimationSet" => self.animation_set()?,
                b"AnimTicksPerSecond" => {
                    self.r.open()?;
                    let ticks = self.r.int();
                    if !self.r.semicolons(1) {
                        return error("expected ;");
                    }
                    self.r.close()?;
                    self.out.file_fps = Some(ticks as f32);
                }
                b"}" => {}
                _ => self.r.skip_object()?,
            }
        }
    }

    fn template(&mut self) -> Read {
        self.r.open()?;
        let _guid = self.r.token();
        loop {
            match &*self.r.token() {
                b"}" => return Ok(()),
                b"" => return Err(Stop::Early),
                _ => {}
            }
        }
    }

    /// The joint of that name, or a new one.
    fn joint(&mut self, name: &[u8], parent: Option<u16>) -> Read<u16> {
        let display = String::from_utf8_lossy(name).into_owned();
        let joint = self
            .out
            .add_joint(Some(display), parent)
            .map_err(Stop::Error)?;
        self.joints_by_name.entry(name.to_vec()).or_insert(joint);
        Ok(joint)
    }

    /// A frame and those inside it. Kept on a list, not on the stack: the file decides how deep
    /// they nest.
    fn frames(&mut self) -> Read {
        let mut open = Vec::new();
        self.open_frame(&mut open)?;
        while let Some(&joint) = open.last() {
            let Some(object) = self.r.member()? else {
                open.pop();
                continue;
            };
            match &*object {
                b"Frame" => self.open_frame(&mut open)?,
                b"FrameTransformMatrix" => {
                    self.r.open()?;
                    let matrix = self.r.matrix();
                    self.r.semicolons(1);
                    self.r.close()?;
                    self.out.joints[joint as usize].pose = Pose::Matrix(matrix);
                }
                b"Mesh" => self.mesh(Some(joint))?,
                _ => self.r.skip_object()?,
            }
        }
        Ok(())
    }

    fn open_frame(&mut self, open: &mut Vec<u16>) -> Read {
        let name = self.r.open()?;
        let parent = open.last().copied();
        let known = if name.is_empty() {
            None
        } else {
            self.joints_by_name.get(&*name).copied()
        };
        let joint = match known {
            Some(joint) => {
                self.out.joints[joint as usize].parent = parent;
                joint
            }
            None => self.joint(&name, parent)?,
        };
        open.push(joint);
        Ok(())
    }

    fn mesh(&mut self, joint: Option<u16>) -> Read {
        // Even an unfinished mesh counts if the file just stops, so it has to be in the list.
        let mut mesh = Mesh {
            joint,
            ..Mesh::default()
        };
        let result = self.mesh_content(&mut mesh);
        self.meshes.push(mesh);
        result
    }

    fn mesh_content(&mut self, mesh: &mut Mesh) -> Read {
        let r = &mut self.r;
        r.open()?;
        let count = r.count(3);
        mesh.vertices = (0..count)
            .map(|_| Vertex {
                position: r.vec3(),
                ..Vertex::default()
            })
            .collect();
        r.semicolons(2);

        let faces = r.count(4);
        let mut corners = Vec::new();
        for _ in 0..faces {
            let n = r.count(1);
            if n < 3 {
                return error("face with fewer than 3 corners");
            }
            corners.clear();
            corners.extend((0..n).map(|_| r.int()));
            if corners.iter().any(|&i| i as usize >= mesh.vertices.len()) {
                return error("face uses a vertex that does not exist");
            }
            for pair in corners[1..].windows(2) {
                mesh.indices.extend([corners[0], pair[0], pair[1]]);
            }
            mesh.face_sizes.push((n as u32 - 2) * 3);
        }
        r.semicolons(2);

        while let Some(object) = self.r.member()? {
            match &*object {
                b"MeshNormals" => self.normals(mesh)?,
                b"MeshTextureCoords" => {
                    self.r.open()?;
                    let count = self.r.count(2);
                    if count > mesh.vertices.len() {
                        return error("too many texture coordinates");
                    }
                    mesh.vertices[..count]
                        .iter_mut()
                        .for_each(|v| v.uv = self.r.vec2());
                    self.r.semicolons(2);
                    self.r.close()?;
                }
                b"MeshVertexColors" => self.vertex_colors(mesh)?,
                b"MeshMaterialList" => self.material_list(mesh)?,
                b"DeclData" => self.declared_data(mesh)?,
                b"FVFData" => {
                    // Can only hold a second set of texture coordinates, which nothing uses.
                    self.r.open()?;
                    let _format = self.r.int();
                    let count = self.r.count(1);
                    (0..count).for_each(|_| _ = self.r.int());
                    self.r.semicolons(1);
                    self.r.close()?;
                }
                b"XSkinMeshHeader" => {
                    self.r.open()?;
                    let _limits = [self.r.int(), self.r.int(), self.r.int()];
                    if !self.r.binary {
                        self.r.token();
                    }
                    self.r.close()?;
                }
                b"SkinWeights" => self.skin_weights(mesh)?,
                _ => self.r.skip_object()?,
            }
        }
        Ok(())
    }

    fn normals(&mut self, mesh: &mut Mesh) -> Read {
        let r = &mut self.r;
        r.open()?;
        let count = r.count(3);
        let normals: Vec<Vec3> = (0..count).map(|_| r.vec3()).collect();
        r.semicolons(2);

        let faces = r.count(4);
        if faces > mesh.face_sizes.len() {
            return error("more face normals than faces");
        }
        let mut targets = mesh.indices.iter();
        let mut corners = Vec::new();
        for &size in &mesh.face_sizes[..faces] {
            let n = r.int();
            if n.wrapping_sub(2).wrapping_mul(3) != size {
                return error("face normals do not match the faces");
            }
            corners.clear();
            corners.extend((0..size / 3 + 2).map(|_| r.int()));
            for pair in corners[1..].windows(2) {
                for normal in [corners[0], pair[0], pair[1]] {
                    let Some(&vertex) = targets.next() else {
                        continue;
                    };
                    if let Some(normal) = normals.get(normal as usize) {
                        mesh.vertices[vertex as usize].normal = *normal;
                    }
                }
            }
        }
        r.semicolons(2);
        r.close()
    }

    fn vertex_colors(&mut self, mesh: &mut Mesh) -> Read {
        self.r.open()?;
        mesh.has_colors = true;
        for _ in 0..self.r.count(5) {
            let index = self.r.int() as usize;
            let Some(vertex) = mesh.vertices.get_mut(index) else {
                return error("colour for a vertex that does not exist");
            };
            vertex.color = self.r.color();
            self.r.semicolons(1);
        }
        self.r.semicolons(1);
        // Luanti gives up on the rest of the file here, but not on the model.
        self.r.close().map_err(|_| Stop::Early)
    }

    fn material_list(&mut self, mesh: &mut Mesh) -> Read {
        let r = &mut self.r;
        r.open()?;
        let count = r.int().clamp(1, 30000);
        mesh.material_count = count as usize;
        let listed = r.int() as usize;
        // Often shorter than the face list: the last entry is good for all further faces.
        mesh.materials.clear();
        let mut material = 0;
        for (i, &size) in mesh.face_sizes.iter().enumerate() {
            if i < listed {
                material = r.int();
            }
            if material >= count {
                return error("face uses a material that does not exist");
            }
            mesh.materials
                .extend(std::iter::repeat_n(material, size as usize / 3));
        }
        if !r.binary && r.peek(0) == b';' {
            r.pos += 1;
        }

        while let Some(object) = self.r.member()? {
            match &*object {
                b"{" => {
                    let _reference = self.r.token();
                    let _brace = self.r.token();
                }
                b"Material" => {
                    // Counted on top of the number announced above. The extra buffers stay
                    // empty, but they are there, and take texture slots.
                    mesh.material_count += 1;
                    self.r.skip_object()?;
                }
                b";" => {}
                _ => self.r.skip_object()?,
            }
        }
        Ok(())
    }

    /// Vertex attributes in a layout that the file describes itself.
    fn declared_data(&mut self, mesh: &mut Mesh) -> Read {
        const FLOAT2: u32 = 1;
        const FLOAT3: u32 = 2;
        const NORMAL: u32 = 3;
        const TEXCOORD: u32 = 5;
        let r = &mut self.r;
        r.open()?;
        let (mut normal, mut uv) = (None, None);
        let mut stride = 0usize;
        for _ in 0..r.count(4) {
            let kind = r.int();
            let _tesselator = r.int();
            let (usage, usage_index) = (r.int(), r.int());
            match (usage, usage_index) {
                (NORMAL, _) => normal = (kind == FLOAT3).then_some(stride),
                (TEXCOORD, 0) => uv = (kind == FLOAT2).then_some(stride),
                _ => {}
            }
            // In 32-bit words.
            stride += match kind {
                0 | 4..=6 | 8 | 9 | 11 | 13..=15 => 1,
                1 | 7 | 10 | 12 | 16 => 2,
                2 => 3,
                3 => 4,
                _ => 0,
            };
        }
        let count = r.count(1);
        let data: Vec<f32> = (0..count).map(|_| f32::from_bits(r.int())).collect();
        r.semicolons(1);
        r.close()?;
        for (i, vertex) in mesh.vertices.iter_mut().enumerate() {
            let read = |offset: Option<usize>, len: usize| match offset {
                None => Ok(None),
                Some(offset) => {
                    let at = i.saturating_mul(stride).saturating_add(offset);
                    data.get(at..at.saturating_add(len)).map(Some).ok_or(())
                }
            };
            let (Ok(normal), Ok(uv)) = (read(normal, 3), read(uv, 2)) else {
                return error("vertex data is too short");
            };
            if let Some(n) = normal {
                vertex.normal = Vec3::from_slice(n);
            }
            if let Some(t) = uv {
                vertex.uv = Vec2::from_slice(t);
            }
        }
        Ok(())
    }

    fn skin_weights(&mut self, mesh: &mut Mesh) -> Read {
        self.r.open()?;
        let name = self.r.quoted()?;
        mesh.has_skin = true;
        let joint = match self.joints_by_name.get(&*name) {
            Some(&joint) => joint,
            None => self.joint(&name, None)?,
        };
        let count = self.r.count(2);
        let vertices: Vec<u32> = (0..count).map(|_| self.r.int()).collect();
        for vertex in vertices {
            mesh.weights.push(Weight {
                joint,
                vertex,
                strength: self.r.float(),
            });
        }
        let matrix = self.r.matrix();
        self.out.inverse_binds.insert(joint, matrix);
        self.r.semicolons(1);
        self.r.close()
    }

    fn animation_set(&mut self) -> Read {
        self.r.open()?;
        while let Some(object) = self.r.member()? {
            match &*object {
                b"Animation" => self.animation()?,
                _ => self.r.skip_object()?,
            }
        }
        Ok(())
    }

    fn animation(&mut self) -> Read {
        self.r.open()?;
        let mut keys = JointKeys::default();
        let mut name = Token::default();
        while let Some(object) = self.r.member()? {
            match &*object {
                b"AnimationKey" => self.animation_key(&mut keys)?,
                b"AnimationOptions" => self.r.skip_object()?,
                b"{" => {
                    name = self.r.token();
                    self.r.close()?;
                }
                _ => {
                    if self.r.skip_object().is_err() {
                        return error("unexpected end of file");
                    }
                }
            }
        }
        if name.is_empty() {
            log::debug!("x: animation without a frame name");
            return Ok(());
        }
        keys.joint = match self.joints_by_name.get(&*name) {
            Some(&joint) => joint,
            None => self.joint(&name, None)?,
        };
        let joints = &mut self.out.single_animation().joints;
        match self.keys_of_joint.get(&keys.joint) {
            Some(&i) => {
                let known = &mut joints[i];
                known.position.keys.extend(keys.position.keys);
                known.rotation.keys.extend(keys.rotation.keys);
                known.scale.keys.extend(keys.scale.keys);
            }
            None => {
                self.keys_of_joint.insert(keys.joint, joints.len());
                joints.push(keys);
            }
        }
        Ok(())
    }

    fn animation_key(&mut self, keys: &mut JointKeys) -> Read {
        const ROTATION: u32 = 0;
        const SCALE: u32 = 1;
        const POSITION: u32 = 2;
        let r = &mut self.r;
        r.open()?;
        let kind = r.int();
        if kind > 4 {
            return error("unknown kind of animation key");
        }
        let count = r.count(5);
        if count == 0 {
            r.semicolons(1);
        }
        for _ in 0..count {
            let time = r.int() as f32;
            let values = r.int();
            let expected = match kind {
                ROTATION => 4,
                SCALE | POSITION => 3,
                _ => 16,
            };
            if values != expected {
                return error(format!("expected {expected} numbers in animation key"));
            }
            match kind {
                ROTATION => {
                    let [w, x, y, z] = [r.float(), r.float(), r.float(), r.float()];
                    r.semicolons(2);
                    let q = stored_quat(-x, -y, -z, -w);
                    keys.rotation.push(time, math::normalize_quat(q));
                }
                SCALE | POSITION => {
                    let v = r.vec3();
                    r.semicolons(2);
                    if kind == POSITION {
                        keys.position.push(time, v);
                    } else {
                        keys.scale.push(time, v);
                    }
                }
                _ => {
                    // Luanti ignores the scale in matrix keys.
                    let m = r.matrix();
                    r.semicolons(1);
                    keys.rotation.push(time, quat_from_matrix(&m));
                    keys.position.push(time, m.w_axis.truncate());
                }
            }
        }
        if !r.semicolons(1) {
            r.back();
        }
        r.close()
    }
}

impl Mesh {
    /// Splits the mesh into one buffer per material.
    fn finish(mut self, out: &mut Builder) -> Result<(), String> {
        let first = out.buffers.len();
        for _ in 0..self.material_count.max(1) {
            let buffer = out.add_buffer()?;
            if let (false, Some(joint)) = (self.has_skin, self.joint) {
                out.joints[joint as usize].buffers.push(buffer as u32);
            }
        }
        if self.materials.is_empty() {
            self.materials = vec![0; self.indices.len() / 3];
        }
        if !self.has_colors {
            for &i in &self.indices {
                self.vertices[i as usize].color = Color(0xFF77_7777);
            }
        }

        // A vertex belongs to one buffer. Others that use it get copies, which bones do not move.
        let mut buffer_of: Vec<Option<u32>> = vec![None; self.vertices.len()];
        for (triangle, &material) in self
            .indices
            .as_chunks_mut::<3>()
            .0
            .iter_mut()
            .zip(&self.materials)
        {
            for index in triangle {
                let i = *index as usize;
                if buffer_of[i].is_some_and(|m| m != material) {
                    *index = self.vertices.len() as u32;
                    self.vertices.push(self.vertices[i]);
                    buffer_of.push(Some(material));
                } else {
                    buffer_of[i] = Some(material);
                }
            }
        }

        let buffers: &mut [Buffer] = &mut out.buffers[first..];
        let mut index_in_buffer = vec![0u32; self.vertices.len()];
        for ((vertex, material), index) in self
            .vertices
            .iter()
            .zip(&buffer_of)
            .zip(&mut index_in_buffer)
        {
            if let Some(material) = material {
                let buffer = &mut buffers[*material as usize];
                *index = buffer.positions.len() as u32;
                buffer.push(*vertex);
            }
        }
        for (triangle, &material) in self.indices.as_chunks::<3>().0.iter().zip(&self.materials) {
            // Wraps in buffers with more than 65536 vertices, as in Luanti.
            let corners = triangle.iter().map(|&i| index_in_buffer[i as usize] as u16);
            buffers[material as usize].indices.extend(corners);
        }
        for weight in &self.weights {
            let vertex = weight.vertex as usize;
            if let Some(&Some(material)) = buffer_of.get(vertex) {
                let index = index_in_buffer[vertex] as usize;
                buffers[material as usize].add_weight(index, weight.joint, weight.strength);
            }
        }
        Ok(())
    }
}
