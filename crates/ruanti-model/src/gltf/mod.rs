//! glTF 2.0, as text with embedded data or as a binary `.glb`.
//!
//! What Luanti takes: triangle lists only (others are skipped), linear and stepped keyframes, no
//! morph targets, no extensions, no external files, one set of texture coordinates. Nodes become
//! joints, so a node can carry a mesh as a whole, move vertices through a skin, or both.
mod json;
mod schema;

use crate::builder::{Builder, Vertex};
use crate::math::{Transform, stored_quat};
use crate::model::{Animation, Channel, Format, JointKeys, Model, Pose};
use glam::{Mat4, Quat, Vec2, Vec3};
use schema::{Component, Document, Interpolation, NodePose, Path, Place, Primitive};

type Res<T> = Result<T, String>;

/// Upper bound for the elements read from accessors. A file can use the same data any number of
/// times, or have none at all behind an accessor, so its size does not limit the result.
const MAX_ELEMENTS: usize = 1 << 22;
/// What a vertex counts for in that sum.
const VERTEX_COST: usize = 4;

pub fn load(data: &[u8], binary: bool) -> Res<Model> {
    let doc = if binary {
        let (text, buffer) = split_glb(data)?;
        Document::new(&json::parse(text)?, buffer)?
    } else {
        Document::new(&json::parse(data)?, None)?
    };
    if doc.needs_extensions {
        return Err("the model needs extensions".into());
    }
    if doc.buffers.is_empty()
        || doc.views.is_empty()
        || doc.accessors.is_empty()
        || doc.nodes.is_empty()
    {
        return Err("no buffers, bufferViews, accessors or nodes".into());
    }
    if doc.has_images {
        log::warn!("glTF: embedded images are not supported");
    }
    let mut loader = Loader {
        joint_of_node: vec![None; doc.nodes.len()],
        doc,
        out: Builder::new(Format::Gltf),
        budget: MAX_ELEMENTS,
    };
    loader.nodes()?;
    loader.skins()?;
    for i in 0..loader.doc.animations.len() {
        let animation = loader.animation(i)?;
        loader.out.animations.push(animation);
    }
    loader.out.finish()
}

/// The JSON text and the binary data, if any.
fn split_glb(data: &[u8]) -> Res<(&[u8], Option<&[u8]>)> {
    const JSON: u32 = u32::from_le_bytes(*b"JSON");
    const BIN: u32 = u32::from_le_bytes(*b"BIN\0");
    fn u32_at(data: &mut &[u8]) -> Res<u32> {
        let (value, rest) = data
            .split_first_chunk::<4>()
            .ok_or("unexpected end of file")?;
        *data = rest;
        Ok(u32::from_le_bytes(*value))
    }
    fn chunk<'a>(data: &mut &'a [u8]) -> Res<(u32, &'a [u8])> {
        let length = u32_at(data)? as usize;
        if !length.is_multiple_of(4) {
            return Err("chunk length is not a multiple of 4".into());
        }
        let kind = u32_at(data)?;
        let (content, rest) = data
            .split_at_checked(length)
            .ok_or("unexpected end of file")?;
        *data = rest;
        Ok((kind, content))
    }

    let mut rest = data;
    if !data.starts_with(b"glTF") {
        return Err("no glTF header".into());
    }
    u32_at(&mut rest)?;
    if u32_at(&mut rest)? != 2 {
        return Err("only version 2 is supported".into());
    }
    if u32_at(&mut rest)? as usize != data.len() {
        return Err("wrong length in header".into());
    }
    let (kind, text) = chunk(&mut rest)?;
    if kind != JSON {
        return Err("the first chunk is not JSON".into());
    }
    let mut buffer = None;
    let mut first = true;
    while !rest.is_empty() {
        match chunk(&mut rest)? {
            (BIN, content) if first => buffer = Some(content),
            (BIN | JSON, _) => return Err("unexpected chunk".into()),
            _ => {}
        }
        first = false;
    }
    Ok((text, buffer))
}

/// Something an accessor can hold.
trait Element: Copy + Default {
    const COMPONENT: Component;
    const WIDTH: usize;
    /// `data` has exactly the size of one element.
    fn read(data: &[u8]) -> Self;
}

macro_rules! scalar_element {
    ($t:ty, $component:ident) => {
        impl Element for $t {
            const COMPONENT: Component = Component::$component;
            const WIDTH: usize = 1;
            fn read(data: &[u8]) -> Self {
                data.first_chunk()
                    .map_or_else(Default::default, |b| <$t>::from_le_bytes(*b))
            }
        }
    };
}
scalar_element!(u8, U8);
scalar_element!(u16, U16);
scalar_element!(u32, U32);
scalar_element!(f32, F32);

#[derive(Clone, Copy)]
struct Vector<T, const N: usize>([T; N]);

impl<T: Copy + Default, const N: usize> Default for Vector<T, N> {
    fn default() -> Self {
        Vector([T::default(); N])
    }
}

impl<T: Element, const N: usize> Element for Vector<T, N> {
    const COMPONENT: Component = T::COMPONENT;
    const WIDTH: usize = N;
    fn read(data: &[u8]) -> Self {
        let size = T::COMPONENT.size();
        Vector(std::array::from_fn(|i| T::read(&data[i * size..])))
    }
}

macro_rules! glam_element {
    ($t:ty, $n:literal, $make:expr) => {
        impl Element for $t {
            const COMPONENT: Component = Component::F32;
            const WIDTH: usize = $n;
            fn read(data: &[u8]) -> Self {
                $make(Vector::<f32, $n>::read(data).0)
            }
        }
    };
}
glam_element!(Vec3, 3, Vec3::from_array);
glam_element!(Quat, 4, Quat::from_array);
glam_element!(Mat4, 16, |m| Mat4::from_cols_array(&m));

/// Right-handed to left-handed: Z is mirrored, triangles are turned round to match.
fn flip(v: Vec3) -> Vec3 {
    Vec3::new(v.x, v.y, -v.z)
}

fn flip_quat(q: Quat) -> Quat {
    stored_quat(q.x, q.y, -q.z, q.w)
}

fn flip_matrix(m: Mat4) -> Mat4 {
    let mirror = Mat4::from_scale(Vec3::new(1.0, 1.0, -1.0));
    mirror * m * mirror
}

fn joint_of(joint_of_node: &[Option<u16>], node: usize) -> Res<u16> {
    joint_of_node[node].ok_or_else(|| "a node that is used is below itself".into())
}

struct Loader {
    doc: Document,
    out: Builder,
    /// `None` for nodes that are never reached, because their parents form a loop.
    joint_of_node: Vec<Option<u16>>,
    budget: usize,
}

impl Loader {
    fn spend(&mut self, elements: usize) -> Res<()> {
        self.budget = self
            .budget
            .checked_sub(elements)
            .ok_or("the model is too large")?;
        Ok(())
    }

    fn joint(&self, node: usize) -> Res<u16> {
        joint_of(&self.joint_of_node, node)
    }

    fn read<T: Element>(&mut self, accessor: usize) -> Res<Vec<T>> {
        let count = self.doc.accessors[accessor].count;
        self.spend(count)?;
        let a = &self.doc.accessors[accessor];
        if a.component != T::COMPONENT || a.width != T::WIDTH || a.is_mat2 {
            return Err(format!("accessor {accessor} has the wrong type"));
        }
        let mut out = match a.place {
            Some(place) => self
                .elements(place, count, a.element_size())?
                .map(T::read)
                .collect(),
            None => vec![T::default(); count],
        };
        if let Some(sparse) = &a.sparse {
            let size = sparse.index_type.size();
            let indices = self.elements(sparse.indices, sparse.count, size)?.map(|b| {
                let mut wide = [0; 4];
                wide[..b.len()].copy_from_slice(b);
                u32::from_le_bytes(wide) as usize
            });
            let values = self.elements(sparse.values, sparse.count, a.element_size())?;
            for (i, value) in indices.zip(values) {
                *out.get_mut(i).ok_or("sparse index out of bounds")? = T::read(value);
            }
        }
        Ok(out)
    }

    /// The bytes of each element. Checked to be in bounds when the document was read.
    fn elements(
        &self,
        place: Place,
        count: usize,
        size: usize,
    ) -> Res<impl Iterator<Item = &[u8]>> {
        let view = &self.doc.views[place.view];
        let data = self.doc.buffers[view.buffer]
            .get(view.offset..view.offset + view.length)
            .and_then(|d| d.get(place.offset..))
            .ok_or("accessor out of bounds")?;
        let elements = data.chunks(view.stride.unwrap_or(size)).take(count);
        Ok(elements.filter_map(move |e| e.get(..size)))
    }

    /// Texture coordinates and weights: floats, or integers that stand for 0 to 1.
    fn read_scaled<const N: usize>(&mut self, accessor: usize) -> Res<Vec<[f32; N]>> {
        fn scale<T: Copy, const N: usize>(
            values: Vec<Vector<T, N>>,
            f: impl Fn(T) -> f32,
        ) -> Vec<[f32; N]> {
            values.into_iter().map(|v| v.0.map(&f)).collect()
        }
        Ok(match self.doc.accessors[accessor].component {
            Component::U8 => scale(self.read(accessor)?, |v: u8| f32::from(v) / 255.0),
            Component::U16 => scale(self.read(accessor)?, |v: u16| f32::from(v) / 65535.0),
            Component::F32 => scale(self.read(accessor)?, |v: f32| v),
            _ => return Err(format!("accessor {accessor} has the wrong type")),
        })
    }

    fn nodes(&mut self) -> Res<()> {
        let count = self.doc.nodes.len();
        let mut is_child = vec![false; count];
        for &child in self.doc.nodes.iter().flat_map(|n| &n.children) {
            let known = is_child.get_mut(child).ok_or("child node does not exist")?;
            if std::mem::replace(known, true) {
                return Err("node has two parents".into());
            }
        }
        // Parents first, then their children one by one with all that is below them.
        let mut order = Vec::with_capacity(count);
        let mut open: Vec<(usize, Option<u16>)> = (0..count)
            .rev()
            .filter(|&i| !is_child[i])
            .map(|i| (i, None))
            .collect();
        while let Some((i, parent)) = open.pop() {
            order.push(i);
            let node = &self.doc.nodes[i];
            let joint = self.out.add_joint(node.name.clone(), parent)?;
            self.joint_of_node[i] = Some(joint);
            self.out.joints[joint as usize].pose = match &node.pose {
                NodePose::Matrix(m) => {
                    Pose::Matrix(flip_matrix(Mat4::from_cols_array(&m.map(|v| v as f32))))
                }
                NodePose::Trs {
                    translation,
                    rotation,
                    scale,
                } => Pose::Trs(Transform {
                    translation: flip(Vec3::from_array(translation.map(|v| v as f32))),
                    rotation: flip_quat(Quat::from_array(rotation.map(|v| v as f32))),
                    scale: Vec3::from_array(scale.map(|v| v as f32)),
                }),
            };
            open.extend(node.children.iter().rev().map(|&c| (c, Some(joint))));
        }

        for i in order {
            let Some(mesh) = self.doc.nodes[i].mesh else {
                continue;
            };
            for p in 0..self.doc.meshes[mesh].len() {
                self.primitive(mesh, p, self.doc.nodes[i].skin, self.joint(i)?)?;
            }
        }
        Ok(())
    }

    fn primitive(&mut self, mesh: usize, index: usize, skin: Option<usize>, joint: u16) -> Res<()> {
        let primitive = &self.doc.meshes[mesh][index];
        let &Primitive {
            position,
            normal,
            indices,
            material,
            is_triangles,
            ..
        } = primitive;
        let uvs = primitive.uvs.first().copied();
        let Some(position) = position else {
            return Ok(());
        };
        let count = self.doc.accessors[position].count;
        if count >= usize::from(u16::MAX) {
            return Err("too many vertices".into());
        }

        self.spend(count * VERTEX_COST)?;
        let mut vertices: Vec<Vertex> = self
            .read(position)?
            .into_iter()
            .map(|p| Vertex {
                position: flip(p),
                ..Vertex::default()
            })
            .collect();
        if let Some(normal) = normal {
            for (v, n) in vertices.iter_mut().zip(self.read(normal)?) {
                v.normal = flip(n);
            }
        }
        if let Some(uvs) = uvs {
            for (v, uv) in vertices.iter_mut().zip(self.read_scaled(uvs)?) {
                v.uv = Vec2::from_array(uv);
            }
        }
        if !is_triangles {
            log::warn!("glTF: ignoring a primitive that is not made of triangles");
            return Ok(());
        }

        let mut triangles: Vec<u16> = match indices {
            None => (0..count as u16).collect(),
            Some(i) => self.indices(i)?,
        };
        if triangles.iter().any(|&i| usize::from(i) >= count) {
            return Err("index out of bounds".into());
        }
        if !triangles.len().is_multiple_of(3) {
            return Err("number of indices is not a multiple of 3".into());
        }
        // Turns the triangles round, and incidentally the order in which they are drawn.
        triangles.reverse();

        let b = self.out.add_buffer()?;
        let buffer = &mut self.out.buffers[b];
        vertices.into_iter().for_each(|v| buffer.push(v));
        buffer.indices = triangles;
        if let Some(texture) = material.and_then(|m| self.doc.materials[m].texture) {
            buffer.texture_slot = texture as u32;
            let sampler = self
                .doc
                .textures
                .get(texture)
                .ok_or("texture does not exist")?;
            buffer.wrap = sampler.map_or_else(Default::default, |s| self.doc.samplers[s].wrap);
        }

        match skin {
            // The node only matters without a skin.
            None => self.out.joints[joint as usize].buffers.push(b as u32),
            Some(skin) => {
                for set in 0..self.doc.meshes[mesh][index].joints.len() {
                    let primitive = &self.doc.meshes[mesh][index];
                    let (joints, weights) = (primitive.joints[set], primitive.weights[set]);
                    self.weights(b, skin, joints, weights)?;
                }
            }
        }
        Ok(())
    }

    fn indices(&mut self, accessor: usize) -> Res<Vec<u16>> {
        // glTF reserves the highest value of each type.
        let narrow = |i: u32, max: u32| {
            if i >= max {
                Err("index too large".to_owned())
            } else {
                Ok(i as u16)
            }
        };
        const U8_MAX: u32 = u8::MAX as u32;
        const U16_MAX: u32 = u16::MAX as u32;
        match self.doc.accessors[accessor].component {
            Component::U8 => self
                .read::<u8>(accessor)?
                .into_iter()
                .map(|i| narrow(i.into(), U8_MAX))
                .collect(),
            Component::U16 => self
                .read::<u16>(accessor)?
                .into_iter()
                .map(|i| narrow(i.into(), U16_MAX))
                .collect(),
            Component::U32 => self
                .read::<u32>(accessor)?
                .into_iter()
                .map(|i| narrow(i, U16_MAX))
                .collect(),
            _ => Err("indices have the wrong type".into()),
        }
    }

    fn weights(&mut self, buffer: usize, skin: usize, joints: usize, weights: usize) -> Res<()> {
        let joints: Vec<[u16; 4]> = match self.doc.accessors[joints].component {
            Component::U8 => self
                .read::<Vector<u8, 4>>(joints)?
                .into_iter()
                .map(|v| v.0.map(u16::from))
                .collect(),
            _ => self
                .read::<Vector<u16, 4>>(joints)?
                .into_iter()
                .map(|v| v.0)
                .collect(),
        };
        let weights = self.read_scaled::<4>(weights)?;
        let nodes = &self.doc.skins[skin].joints;
        let buffer = &mut self.out.buffers[buffer];
        for (v, (joints, weights)) in joints.iter().zip(&weights).enumerate() {
            for (&joint, &weight) in joints.iter().zip(weights) {
                // Negative ones are dropped. They need not add up to 1.
                if weight <= 0.0 {
                    continue;
                }
                let node = nodes
                    .get(usize::from(joint))
                    .ok_or("weight for an unknown joint")?;
                buffer.add_weight(v, joint_of(&self.joint_of_node, *node)?, weight);
            }
        }
        Ok(())
    }

    fn skins(&mut self) -> Res<()> {
        for i in 0..self.doc.skins.len() {
            let Some(accessor) = self.doc.skins[i].inverse_binds else {
                continue;
            };
            let matrices: Vec<Mat4> = self.read(accessor)?;
            let joints = &self.doc.skins[i].joints;
            if matrices.len() < joints.len() {
                return Err("fewer inverse bind matrices than joints".into());
            }
            for (&node, matrix) in joints.iter().zip(matrices) {
                let joint = joint_of(&self.joint_of_node, node)?;
                self.out.inverse_binds.insert(joint, flip_matrix(matrix));
            }
        }
        Ok(())
    }

    fn animation(&mut self, index: usize) -> Res<Animation> {
        let mut order: Vec<usize> = (0..self.doc.animations[index].channels.len()).collect();
        order.sort_by_key(|&i| self.doc.animations[index].channels[i].node);
        let mut joints: Vec<JointKeys> = Vec::new();
        for i in order {
            let animation = &self.doc.animations[index];
            let channel = &animation.channels[i];
            let Some(node) = channel.node else {
                log::warn!("glTF: ignoring an animation channel without a node");
                continue;
            };
            let joint = self.joint(node)?;
            if matches!(self.out.joints[joint as usize].pose, Pose::Matrix(_)) {
                log::warn!("glTF: ignoring the animation of a node with a matrix");
                continue;
            }
            let path = channel.path;
            let sampler = &animation.samplers[channel.sampler];
            let (input, output) = (sampler.input, sampler.output);
            let interpolate = match sampler.interpolation {
                Interpolation::Linear => true,
                Interpolation::Step => false,
                Interpolation::Cubic => {
                    return Err("cubic spline interpolation is not supported".into());
                }
            };
            if joints.last().is_none_or(|k| k.joint != joint) {
                joints.push(JointKeys {
                    joint,
                    ..JointKeys::default()
                });
            }
            let Some(keys) = joints.last_mut() else {
                continue;
            };
            match path {
                Path::Translation => {
                    self.channel(&mut keys.position, input, output, interpolate, flip)?;
                }
                Path::Rotation => {
                    self.channel(&mut keys.rotation, input, output, interpolate, flip_quat)?;
                }
                Path::Scale => {
                    self.channel(&mut keys.scale, input, output, interpolate, |v| v)?;
                }
                Path::Weights => return Err("morph targets cannot be animated".into()),
            }
        }
        let name = self.doc.animations[index].name.clone();
        Ok(Animation {
            name,
            end_frame: 0.0,
            joints,
        })
    }

    fn channel<T: Element + PartialEq>(
        &mut self,
        channel: &mut Channel<T>,
        input: usize,
        output: usize,
        interpolate: bool,
        convert: impl Fn(T) -> T,
    ) -> Res<()> {
        let times: Vec<f32> = self.read(input)?;
        let values: Vec<T> = self.read(output)?;
        if !channel.keys.is_empty() {
            log::warn!("glTF: ignoring a second channel for the same property");
            return Ok(());
        }
        channel.interpolate = interpolate;
        for (time, value) in times.into_iter().zip(values) {
            channel.push(time, convert(value));
        }
        Ok(())
    }
}
