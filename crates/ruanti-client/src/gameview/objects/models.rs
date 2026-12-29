//! Model files as meshes: each is read and sent to the GPU once, and shared by all objects
//! that show it.
use crate::gameview::assets::Assets;
use crate::gpu::{MAX_BONES, MeshLayout, ModelVertex};
use glam::{Mat3A, Vec3};
use ruanti_model::{Buffer, Model, Pose, Skin, Wrap};
use ruanti_sim::animation::{BoneOverride, ModelTrack};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

/// Seconds a model stays although no object shows it. Mobs come and go in herds, and reading
/// a file again in the middle of the game can be felt.
const IDLE_SECONDS: f64 = 60.0;

/// The most a matrix can lengthen a vector. Exact if its columns are at right angles.
pub fn stretch(m: Mat3A) -> f32 {
    let squares = m.transpose() * m;
    let rows = [squares.x_axis, squares.y_axis, squares.z_axis].map(|row| row.abs().element_sum());
    rows[0].max(rows[1]).max(rows[2]).sqrt()
}

/// Triangles of a mesh that can be drawn in one go if they show one texture.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub indices: Range<u32>,
    /// Number of the file's buffer, which is Luanti's material.
    pub material: usize,
    /// The texture goes on beyond 0 to 1; otherwise its edge does.
    pub repeat: bool,
    /// Which of [`DrawModel::palettes`] the vertices count their bones in, if any follows one.
    pub palette: Option<usize>,
    /// The joint that carries the part as a whole.
    pub joint: Option<u16>,
}

impl Part {
    /// Whether the other part can be drawn together with this one.
    pub fn goes_on_with(&self, next: &Part) -> bool {
        self.indices.end == next.indices.start
            && self.repeat == next.repeat
            && self.palette == next.palette
            && self.joint == next.joint
    }
}

/// How far the animations of a model can take its vertices.
#[derive(Clone, Copy, Debug)]
struct Reach {
    /// No vertex comes farther from the origin.
    radius: f32,
    /// No joint enlarges what hangs on it by more. At least 1.
    scale: f32,
}

/// A model file, ready to be drawn.
#[derive(Debug)]
pub struct DrawModel {
    pub model: Arc<Model>,
    pub parts: Vec<Part>,
    /// The joints that vertices follow, in lists short enough for one draw call. There is one
    /// list, unless vertices follow more than [`MAX_BONES`] joints.
    pub palettes: Vec<Vec<u16>>,
    /// Which of the object's textures belongs to each material.
    pub slots: Vec<u32>,
    reach: Reach,
}

impl DrawModel {
    fn new(model: Model) -> (Self, Geometry) {
        let Builder { geometry, parts, palettes } = Builder::of(&model);
        let draw = DrawModel {
            parts,
            palettes,
            slots: model.buffers.iter().map(|b| b.texture_slot).collect(),
            reach: reach(&model),
            model: Arc::new(model),
        };
        (draw, geometry)
    }

    /// What the simulation wants to know of the model.
    pub fn tracks(&self) -> Vec<ModelTrack> {
        let track = |a: &ruanti_model::Animation| ModelTrack {
            name: a.name.clone(),
            max_frame: a.end_frame,
        };
        self.model.animations.iter().map(track).collect()
    }

    /// A distance from the origin that no vertex exceeds, whatever is animated, with these
    /// bones moved by the server.
    pub fn radius<'a>(&self, bones: impl Iterator<Item = &'a BoneOverride>) -> f32 {
        let (mut radius, mut scale) = (self.reach.radius, 1.0);
        for bone in bones {
            // Turning a bone takes nothing farther away from it than it was.
            radius += bone.position(Vec3::ZERO).length() * self.reach.scale;
            scale *= bone.scale(Vec3::ONE).abs().max_element().max(1.0);
        }
        radius * scale
    }
}

fn reach(model: &Model) -> Reach {
    // For each joint: the longest way from its parent, and its largest scale.
    let mut steps: Vec<(f32, f32)> = model
        .joints
        .iter()
        .map(|joint| match joint.pose {
            Pose::Trs(t) => (t.translation.length(), t.scale.abs().max_element()),
            Pose::Matrix(m) => (m.w_axis.truncate().length(), stretch(Mat3A::from_mat4(m))),
        })
        .collect();
    for keys in model.animations.iter().flat_map(|a| &a.joints) {
        let Some((way, scale)) = steps.get_mut(usize::from(keys.joint)) else { continue };
        *way = keys.position.keys.iter().fold(*way, |most, k| most.max(k.value.length()));
        let sizes = keys.scale.keys.iter().map(|k| k.value.abs().max_element());
        *scale = sizes.fold(*scale, f32::max);
    }
    // The same from the origin of the model. Parents come before their children.
    let mut joints: Vec<(f32, f32)> = Vec::with_capacity(steps.len());
    for (joint, (way, scale)) in model.joints.iter().zip(steps) {
        let (far, grown) = joint.parent.map_or((0.0, 1.0), |p| joints[usize::from(p)]);
        joints.push((far + grown * way, grown * scale.max(1.0)));
    }

    let mut radius = 0.0f32;
    for buffer in &model.buffers {
        let (far, grown) = buffer.joint.map_or((0.0, 1.0), |j| joints[usize::from(j)]);
        for (i, &position) in buffer.positions.iter().enumerate() {
            let mut follows = false;
            for (joint, _) in buffer.skin.iter().flat_map(|skin| influences(skin, i)) {
                follows = true;
                let joint = usize::from(joint);
                let (far, grown) = joints[joint];
                let arm = model.joints[joint].inverse_bind.transform_point3(position);
                radius = radius.max(far + grown * arm.length());
            }
            if !follows {
                radius = radius.max(far + grown * position.length());
            }
        }
    }
    Reach { radius, scale: joints.iter().fold(1.0, |most, joint| most.max(joint.1)) }
}

/// The joints a vertex follows, with their shares.
fn influences(skin: &Skin, vertex: usize) -> impl Iterator<Item = (u16, f32)> {
    let joints = skin.joints[vertex].into_iter().zip(skin.weights[vertex]);
    joints.filter(|(_, weight)| *weight > 0.0)
}

/// Shares of 255 that add up to exactly that, or all zero for a vertex that follows nothing.
fn whole_weights(weights: [f32; 4]) -> [u8; 4] {
    let total: f32 = weights.iter().sum();
    if !(total.is_finite() && total > 0.0) {
        return [0; 4];
    }
    let mut out = weights.map(|w| (w / total * 255.0).round() as u8);
    let rest = 255 - out.iter().map(|w| i32::from(*w)).sum::<i32>();
    // Rounding leaves the sum off by two at most, which the largest share does not feel.
    if let Some(largest) = out.iter_mut().max() {
        *largest = (i32::from(*largest) + rest).clamp(0, 255) as u8;
    }
    out
}

/// What the GPU gets of a model.
#[derive(Default)]
struct Geometry {
    vertices: Vec<ModelVertex>,
    indices: Vec<u32>,
}

/// Puts all buffers of a model into one mesh.
#[derive(Default)]
struct Builder {
    geometry: Geometry,
    parts: Vec<Part>,
    palettes: Vec<Vec<u16>>,
}

impl Builder {
    fn of(model: &Model) -> Self {
        let mut out = Builder::default();
        for (material, buffer) in model.buffers.iter().enumerate() {
            out.add(material, buffer);
        }
        out
    }

    fn add(&mut self, material: usize, buffer: &Buffer) {
        let count = buffer.positions.len();
        let weights: Vec<[u8; 4]> = match &buffer.skin {
            Some(skin) => skin.weights.iter().map(|w| whole_weights(*w)).collect(),
            None => vec![[0; 4]; count],
        };
        let skin = buffer.skin.as_ref().filter(|_| weights.iter().any(|w| *w != [0; 4]));
        let mut start = self.geometry.indices.len() as u32;
        // The numbers of vertices that are in the mesh already.
        let mut placed: Vec<Option<u32>> = vec![None; count];
        let mut joints = Vec::with_capacity(12);
        for triangle in buffer.indices.as_chunks::<3>().0 {
            let corners = triangle.map(usize::from);
            if let Some(skin) = skin {
                joints.clear();
                for i in corners {
                    let used = (0..4).filter(|&k| weights[i][k] > 0);
                    joints.extend(used.map(|k| skin.joints[i][k]));
                }
                if !self.palettes.last_mut().is_some_and(|palette| take_in(palette, &joints)) {
                    // Those before this triangle go into a draw call of their own, with other
                    // bones. Vertices on the border are in the mesh twice.
                    self.finish(material, buffer, start, true);
                    start = self.geometry.indices.len() as u32;
                    placed.fill(None);
                    let mut palette = Vec::new();
                    take_in(&mut palette, &joints);
                    self.palettes.push(palette);
                }
            }
            for i in corners {
                let number = placed[i].unwrap_or_else(|| {
                    let vertex = self.vertex(buffer, i, weights[i]);
                    self.geometry.vertices.push(vertex);
                    self.geometry.vertices.len() as u32 - 1
                });
                placed[i] = Some(number);
                self.geometry.indices.push(number);
            }
        }
        self.finish(material, buffer, start, skin.is_some());
    }

    fn vertex(&self, buffer: &Buffer, i: usize, weights: [u8; 4]) -> ModelVertex {
        let normal = buffer.normals[i];
        let place = |k: usize| {
            let joint = buffer.skin.as_ref().filter(|_| weights[k] > 0)?.joints[i][k];
            self.palettes.last()?.iter().position(|j| *j == joint)
        };
        ModelVertex {
            position: buffer.positions[i].to_array(),
            // Zero is not shaded. Anything that is not a number would turn the vertex black.
            normal: if normal.is_finite() { normal.to_array() } else { [0.0; 3] },
            uv: buffer.uvs[i].to_array(),
            // Luanti paints the models of objects white, whatever colours the file has.
            color: [255; 4],
            joints: std::array::from_fn(|k| place(k).unwrap_or(0) as u8),
            weights,
        }
    }

    fn finish(&mut self, material: usize, buffer: &Buffer, start: u32, is_skinned: bool) {
        let end = self.geometry.indices.len() as u32;
        if start == end {
            return;
        }
        self.parts.push(Part {
            indices: start..end,
            material,
            // There is only one switch for both directions. Mirrored textures repeat instead.
            repeat: buffer.wrap.iter().any(|wrap| *wrap != Wrap::ClampToEdge),
            palette: self.palettes.len().checked_sub(1).filter(|_| is_skinned),
            joint: buffer.joint,
        });
    }
}

/// Adds the joints that are missing in a palette. Does nothing and says `false` if it would
/// become too long.
fn take_in(palette: &mut Vec<u16>, joints: &[u16]) -> bool {
    let length = palette.len();
    for joint in joints {
        if !palette.contains(joint) {
            palette.push(*joint);
        }
    }
    if palette.len() > MAX_BONES {
        palette.truncate(length);
        return false;
    }
    true
}

struct Loaded {
    draw: Arc<DrawModel>,
    /// Until it is sent.
    geometry: Option<Geometry>,
    mesh: Option<u32>,
}

impl Loaded {
    fn read(name: &str, bytes: &[u8]) -> Option<Self> {
        let mut model = match Model::load(name, bytes) {
            Ok(model) => model,
            Err(e) => {
                log::warn!("objects with the model {name:?} are not drawn: {e}");
                return None;
            }
        };
        model.fix_normals();
        let (draw, geometry) = DrawModel::new(model);
        Some(Loaded { draw: Arc::new(draw), geometry: Some(geometry), mesh: None })
    }

    /// The mesh on the GPU, which is sent if it is not there.
    fn mesh(&mut self, assets: &mut Assets) -> u32 {
        if let Some(mesh) = self.mesh {
            return mesh;
        }
        let Geometry { vertices, indices } =
            self.geometry.take().unwrap_or_else(|| Builder::of(&self.draw.model).geometry);
        let vertices = bytemuck::cast_slice(&vertices).to_vec();
        let mesh = assets.meshes.add(MeshLayout::Model, vertices, indices, assets.cmds);
        self.mesh = Some(mesh);
        mesh
    }
}

/// What came of a file name.
struct Slot {
    /// `None` if the file is missing or cannot be read.
    loaded: Option<Loaded>,
    is_missing: bool,
    /// Another version of the file has arrived.
    is_outdated: bool,
    /// When an object last asked for it, in seconds.
    used: f64,
}

/// The models of all objects, by file name.
#[derive(Default)]
pub struct Models {
    slots: HashMap<String, Slot>,
}

impl Models {
    /// The model in a file, and its mesh on the GPU. `None` as long as there is no such file, or
    /// nothing useful in it. Objects ask in every frame: what nobody asks for goes away after a
    /// while.
    pub fn get(
        &mut self,
        name: &str,
        now: f64,
        assets: &mut Assets,
    ) -> Option<(&Arc<DrawModel>, u32)> {
        let is_due = self.slots.get(name).is_none_or(|slot| {
            slot.is_outdated || (slot.is_missing && assets.models.contains_key(name))
        });
        if is_due {
            self.load(name, now, assets);
        }
        let slot = self.slots.get_mut(name)?;
        slot.used = now;
        let loaded = slot.loaded.as_mut()?;
        let mesh = loaded.mesh(assets);
        Some((&loaded.draw, mesh))
    }

    fn load(&mut self, name: &str, now: f64, assets: &mut Assets) {
        let bytes = assets.models.get(name);
        if bytes.is_none() {
            log::warn!("objects with the model {name:?} are not drawn: there is no such file");
        }
        let slot = Slot {
            loaded: bytes.and_then(|bytes| Loaded::read(name, bytes)),
            is_missing: bytes.is_none(),
            is_outdated: false,
            used: now,
        };
        if let Some(old) = self.slots.insert(name.to_owned(), slot) {
            old.drop_mesh(assets);
        }
    }

    /// A model file has arrived. It is read when an object needs it.
    pub fn file_arrived(&mut self, name: &str) {
        if let Some(slot) = self.slots.get_mut(name) {
            slot.is_outdated = true;
        }
    }

    /// Drops what no object has asked for in a while.
    pub fn drop_unused(&mut self, now: f64, assets: &mut Assets) {
        self.slots.retain(|_, slot| {
            let keep = now - slot.used < IDLE_SECONDS;
            if !keep {
                slot.drop_mesh(assets);
            }
            keep
        });
    }

    /// The GPU has forgotten everything (a new graphics context).
    pub fn forget_gpu(&mut self) {
        for loaded in self.slots.values_mut().filter_map(|slot| slot.loaded.as_mut()) {
            loaded.mesh = None;
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.slots.len()
    }
}

impl Slot {
    fn drop_mesh(&self, assets: &mut Assets) {
        if let Some(mesh) = self.loaded.as_ref().and_then(|loaded| loaded.mesh) {
            assets.meshes.drop(mesh, assets.cmds);
        }
    }
}
