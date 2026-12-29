use crate::math::{self, Transform};
use crate::{Error, b3d, gltf, obj, x};
use glam::{Mat4, Quat, Vec2, Vec3};
use ruanti_types::{Aabb, BS, Color};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    B3d,
    X,
    Gltf,
    Obj,
}

/// How a texture continues outside 0..1. Only glTF files can ask for anything but `Repeat`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Wrap {
    #[default]
    Repeat,
    ClampToEdge,
    Mirror,
}

/// Joints that move the vertices of a buffer, at most four per vertex.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Skin {
    /// Indices into [`Model::joints`]. Only meaningful where the weight is not zero.
    pub joints: Vec<[u16; 4]>,
    /// Sums to 1, or all zero for a vertex that does not move.
    pub weights: Vec<[f32; 4]>,
}

/// One draw call's worth of triangles. All vertex arrays have the same length.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Buffer {
    pub positions: Vec<Vec3>,
    /// Zero, or not finite, where the file has none: see [`Model::fix_normals`].
    pub normals: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    /// As the format defines them. Luanti replaces them: with white for entities, with the
    /// light and node colour for nodes.
    pub colors: Vec<Color>,
    /// Triangle list, clockwise is front-facing. Always in range.
    pub indices: Vec<u16>,
    /// Which entry of the object's `textures` or the node's `tiles` belongs here.
    pub texture_slot: u32,
    /// Along U and V.
    pub wrap: [Wrap; 2],
    pub skin: Option<Skin>,
    /// The joint that carries the whole buffer. Never set together with useful `skin` data.
    pub joint: Option<u16>,
    /// Where `joint` puts the buffer in the static pose, identity without one.
    pub transform: Mat4,
    /// Box around `positions`, before `transform`.
    pub bounds: Aabb,
}

impl Buffer {
    pub(crate) fn recalculate_bounds(&mut self) {
        self.bounds = math::bounds(self.positions.iter().copied());
    }

    /// Replaces all normals. `smooth` averages the triangles around a vertex; otherwise the last
    /// triangle that uses a vertex decides.
    pub fn recalculate_normals(&mut self, smooth: bool) {
        if smooth {
            self.normals.fill(Vec3::ZERO);
        }
        for tri in self.indices.as_chunks::<3>().0 {
            let [a, b, c] = tri.map(|i| i as usize);
            let normal = math::face_normal(self.positions[a], self.positions[b], self.positions[c]);
            for i in [a, b, c] {
                self.normals[i] = if smooth {
                    self.normals[i] + normal
                } else {
                    normal
                };
            }
        }
        if smooth {
            self.normals
                .iter_mut()
                .for_each(|n| *n = math::normalize(*n));
        }
    }

    /// Like Luanti, looks at the first vertex only.
    fn has_normals(&self) -> bool {
        self.normals.first().is_none_or(|n| {
            let length = n.length();
            length.is_finite() && length >= 1e-10
        })
    }
}

/// Where a joint is, relative to its parent, when nothing animates it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pose {
    Trs(Transform),
    /// `.x` frames and glTF nodes with a `matrix`. Bone overrides have no effect on these.
    Matrix(Mat4),
}

impl Pose {
    pub fn to_matrix(&self) -> Mat4 {
        match self {
            Pose::Trs(t) => t.to_matrix(),
            Pose::Matrix(m) => *m,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Joint {
    /// b3d and x joints always have a name, possibly an empty one; glTF nodes may have none.
    pub name: Option<String>,
    /// Always smaller than the joint's own index.
    pub parent: Option<u16>,
    pub pose: Pose,
    /// From model space to the space of this joint, in the bind pose.
    pub inverse_bind: Mat4,
    /// Box around the vertices this joint moves, in joint space.
    pub bounds: Aabb,
    /// Buffers that follow this joint as a whole.
    pub buffers: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key<T> {
    pub time: f32,
    pub value: T,
}

/// Keyframes of one property, in ascending order of time.
#[derive(Clone, Debug, PartialEq)]
pub struct Channel<T> {
    pub keys: Vec<Key<T>>,
    /// `false` holds each value until the next key.
    pub interpolate: bool,
}

impl<T> Default for Channel<T> {
    fn default() -> Self {
        Channel {
            keys: Vec::new(),
            interpolate: true,
        }
    }
}

impl<T: Copy + PartialEq> Channel<T> {
    pub(crate) fn push(&mut self, time: f32, value: T) {
        self.keys.push(Key { time, value });
    }

    fn end(&self) -> f32 {
        self.keys.last().map_or(0.0, |k| k.time)
    }

    /// Drops keys that go back in time and keys that change nothing.
    pub(crate) fn clean_up(&mut self) {
        let Some(&first) = self.keys.first() else {
            return;
        };
        let mut last = first.time;
        let mut ordered = vec![first];
        for key in &self.keys[1..] {
            if key.time > last {
                last = key.time;
                ordered.push(*key);
            }
        }
        self.keys.clear();
        for (i, key) in ordered.iter().enumerate() {
            let middle = i > 0 && i + 1 < ordered.len();
            if !middle || ordered[i - 1].value != key.value || ordered[i + 1].value != key.value {
                self.keys.push(*key);
            }
        }
        self.keys.shrink_to_fit();
    }

    pub(crate) fn sample(&self, time: f32, mix: impl Fn(T, T, f32) -> T) -> Option<T> {
        let next = self.keys.partition_point(|k| k.time < time);
        let Some(after) = self.keys.get(next) else {
            return self.keys.last().map(|k| k.value);
        };
        let Some(before) = next.checked_sub(1).map(|i| &self.keys[i]) else {
            return Some(after.value);
        };
        Some(if self.interpolate {
            mix(
                before.value,
                after.value,
                (time - before.time) / (after.time - before.time),
            )
        } else {
            before.value
        })
    }
}

/// How one track moves one joint. Properties without keys keep the joint's pose.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct JointKeys {
    pub joint: u16,
    pub position: Channel<Vec3>,
    pub rotation: Channel<Quat>,
    pub scale: Channel<Vec3>,
}

impl JointKeys {
    pub(crate) fn is_empty(&self) -> bool {
        self.position.keys.is_empty() && self.rotation.keys.is_empty() && self.scale.keys.is_empty()
    }

    pub(crate) fn clean_up(&mut self) {
        self.position.clean_up();
        self.rotation.clean_up();
        self.scale.clean_up();
    }

    pub(crate) fn end(&self) -> f32 {
        math::max(
            math::max(self.position.end(), self.rotation.end()),
            self.scale.end(),
        )
    }

    pub(crate) fn apply(&self, frame: f32, transform: &mut Transform) {
        if let Some(v) = self.position.sample(frame, math::lerp) {
            transform.translation = v;
        }
        if let Some(v) = self.rotation.sample(frame, math::slerp) {
            transform.rotation = v;
        }
        if let Some(v) = self.scale.sample(frame, math::lerp) {
            transform.scale = v;
        }
    }
}

/// One animation track. b3d and x files have at most one, without a name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Animation {
    pub name: String,
    /// Frames run from 0 to here. For glTF the unit is seconds.
    pub end_frame: f32,
    pub joints: Vec<JointKeys>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub format: Format,
    pub buffers: Vec<Buffer>,
    /// Parents come before their children.
    pub joints: Vec<Joint>,
    pub animations: Vec<Animation>,
    /// Frames per second written in the file (b3d `ANIM`, x `AnimTicksPerSecond`), for
    /// information: Luanti ignores it and plays at the speed the server sends.
    pub file_fps: Option<f32>,
    /// Box of the static pose.
    pub bounds: Aabb,
    /// Box of the vertices no joint weights touch.
    pub(crate) static_bounds: Aabb,
}

impl Model {
    /// The extension of `name` picks the format, as in Luanti; the content is not guessed at.
    pub fn load(name: &str, bytes: &[u8]) -> Result<Model, Error> {
        let ext = name
            .rsplit_once('.')
            .map_or("", |(_, ext)| ext)
            .to_ascii_lowercase();
        let (format, result) = match ext.as_str() {
            "b3d" => ("b3d", b3d::load(bytes)),
            "x" => ("x", x::load(bytes)),
            "obj" => ("obj", obj::load(bytes)),
            "gltf" => ("glTF", gltf::load(bytes, false)),
            "glb" => ("glTF", gltf::load(bytes, true)),
            _ => return Err(Error::UnknownFormat(name.to_owned())),
        };
        result.map_err(|reason| Error::Invalid { format, reason })
    }

    /// Whether any vertex follows joints individually. If not, only whole buffers move and no
    /// skinning shader is needed.
    pub fn has_skin(&self) -> bool {
        self.buffers.iter().any(|b| b.skin.is_some())
    }

    /// Whether tracks can move this model at all.
    pub fn is_animatable(&self) -> bool {
        self.has_skin()
            || self
                .animations
                .iter()
                .any(|a| a.joints.iter().any(|keys| !keys.is_empty()))
    }

    /// The first joint of that name.
    pub fn joint_index(&self, name: &str) -> Option<u16> {
        self.joints
            .iter()
            .position(|j| j.name.as_deref() == Some(name))
            .map(|i| i as u16)
    }

    /// The track with that name, the last one if there are several.
    pub fn track_index(&self, name: &str) -> Option<u16> {
        if name.is_empty() {
            return None;
        }
        self.animations
            .iter()
            .rposition(|a| a.name == name)
            .map(|i| i as u16)
    }

    /// Computes smooth normals for the whole model if one of its buffers has none. Luanti does
    /// this for every entity and every node, so call it once after loading.
    pub fn fix_normals(&mut self) {
        if !self.buffers.iter().all(Buffer::has_normals) {
            self.buffers
                .iter_mut()
                .for_each(|b| b.recalculate_normals(true));
        }
    }

    /// The model as a `mesh` node shows it: static pose, joint transforms applied, scaled to BS
    /// space, normals present.
    ///
    /// `.obj` and unanimated b3d and x files count one unit as one node; glTF files and animated
    /// models count ten. Luanti keeps that difference for old content.
    pub fn node_mesh(&self, visual_scale: f32) -> Vec<Buffer> {
        let unit_is_node = match self.format {
            Format::Obj => true,
            Format::Gltf => false,
            Format::B3d | Format::X => !self.is_animatable(),
        };
        let scale = if unit_is_node { BS } else { 1.0 } * visual_scale;
        let mut buffers = self.buffers.clone();
        for b in &mut buffers {
            for p in &mut b.positions {
                *p = b.transform.transform_point3(*p) * scale;
            }
            // Luanti only does this for formats that can have joints.
            if self.format != Format::Obj {
                for n in &mut b.normals {
                    *n = math::normalize(math::rotate_and_scale(&b.transform, *n));
                }
            }
            b.transform = Mat4::IDENTITY;
            b.joint = None;
            b.skin = None;
            b.recalculate_bounds();
        }
        if !buffers.iter().all(Buffer::has_normals) {
            buffers.iter_mut().for_each(|b| b.recalculate_normals(true));
        }
        buffers
    }
}
