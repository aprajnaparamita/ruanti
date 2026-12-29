//! Playing animations on a model: tracks, blending, bone overrides, skinning.
use crate::builder::to_global;
use crate::math::{self, Transform, quat_from_euler, quat_to_euler};
use crate::model::{Model, Pose};
use glam::{Mat4, Quat, Vec3};
use ruanti_types::Aabb;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Which track a server command is about. Numbers start at 0; on the wire and in Lua they
/// start at 1.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TrackId {
    Index(u16),
    Name(String),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TrackError {
    #[error("the model has no track named {0:?}")]
    NoSuchName(String),
    /// Servers before 5.17 send an animation for every object, so this is normal for models
    /// without any.
    #[error("the model has no track number {index}, only {count}")]
    NoSuchIndex { index: u16, count: usize },
}

/// Progress of one track.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackAnim {
    pub min_frame: f32,
    pub max_frame: f32,
    /// Frames per second, negative to play backwards.
    pub fps: f32,
    pub looped: bool,
    /// Seconds to move over from the pose shown before.
    pub blend: f32,
    /// Where two tracks move the same joint, the higher priority wins.
    pub priority: i32,
    pub frame: f32,
    /// Seconds of `blend` that have passed.
    pub blend_progress: f32,
}

impl TrackAnim {
    /// Loops without blending, from the first frame, or from the last if `fps` is negative.
    pub fn new(frame1: f32, frame2: f32, fps: f32) -> Self {
        let min_frame = math::max(0.0, math::min(frame1, frame2));
        let max_frame = math::max(0.0, math::max(frame1, frame2));
        TrackAnim {
            min_frame,
            max_frame,
            fps,
            looped: true,
            blend: 0.0,
            priority: 0,
            frame: if fps >= 0.0 { min_frame } else { max_frame },
            blend_progress: 0.0,
        }
    }

    pub fn advance(&mut self, dtime: f32) {
        self.frame += self.fps * dtime;
        self.blend_progress = math::min(self.blend_progress + dtime, self.blend);
        self.frame = if self.looped {
            let length = self.max_frame - self.min_frame;
            let into = if length == 0.0 {
                0.0
            } else {
                math::frem(self.frame - self.min_frame, length)
            };
            into + self.min_frame
        } else {
            math::clamp(self.frame, self.min_frame, self.max_frame)
        };
    }

    /// Fits the range and the current frame into a track that ends at `end_frame`.
    pub fn clamp_to(&mut self, end_frame: f32) {
        self.max_frame = math::min(self.max_frame, end_frame);
        self.min_frame = math::min(self.max_frame, self.min_frame);
        self.frame = math::clamp(self.frame, self.min_frame, self.max_frame);
    }

    fn blend_factor(&self) -> f32 {
        if self.blend > 0.0 {
            self.blend_progress / self.blend
        } else {
            1.0
        }
    }
}

/// One property of a bone override, moving from `previous` to `next`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoneProperty<T> {
    pub previous: T,
    pub next: T,
    /// Replaces the animated value instead of adding to it.
    pub absolute: bool,
    /// Seconds.
    pub duration: f32,
}

impl<T> BoneProperty<T> {
    fn progress(&self, elapsed: f32) -> f32 {
        let progress = elapsed / self.duration;
        if progress > 1.0 || self.duration == 0.0 {
            1.0
        } else {
            progress
        }
    }
}

/// Changes a joint after animation, as set by `set_bone_override`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoneOverride {
    pub position: BoneProperty<Vec3>,
    pub rotation: BoneProperty<Quat>,
    pub scale: BoneProperty<Vec3>,
    /// Seconds since the last change.
    pub elapsed: f32,
}

/// New target for a bone override, as the server sends it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoneOverrideUpdate {
    pub position: Vec3,
    /// Euler angles in degrees.
    pub rotation: Vec3,
    pub scale: Vec3,
    /// Seconds to move there, for position, rotation and scale.
    pub durations: [f32; 3],
    /// For position, rotation and scale. Servers before protocol 44 send neither scale,
    /// durations nor flags; their overrides are absolute in position and rotation only.
    pub absolute: [bool; 3],
}

impl Default for BoneOverride {
    fn default() -> Self {
        fn still<T: Copy>(value: T) -> BoneProperty<T> {
            BoneProperty {
                previous: value,
                next: value,
                absolute: false,
                duration: 0.0,
            }
        }
        BoneOverride {
            position: still(Vec3::ZERO),
            rotation: still(Quat::IDENTITY),
            scale: still(Vec3::ONE),
            elapsed: 0.0,
        }
    }
}

impl BoneOverride {
    /// Heads for new values from the previous *target*, even if that was not reached yet.
    pub fn update(&mut self, to: &BoneOverrideUpdate) {
        let [position, rotation, scale] = to.durations;
        let next_rotation = quat_from_euler(to.rotation * (std::f32::consts::PI / 180.0));
        self.position = BoneProperty {
            previous: self.position.next,
            next: to.position,
            absolute: to.absolute[0],
            duration: position,
        };
        self.rotation = BoneProperty {
            previous: self.rotation.next,
            next: next_rotation,
            absolute: to.absolute[1],
            duration: rotation,
        };
        self.scale = BoneProperty {
            previous: self.scale.next,
            next: to.scale,
            absolute: to.absolute[2],
            duration: scale,
        };
        self.elapsed = 0.0;
    }

    pub fn apply(&self, animated: &Transform) -> Transform {
        let position = {
            let t = self.position.progress(self.elapsed);
            let offset = math::lerp(self.position.previous, self.position.next, t);
            if self.position.absolute {
                offset
            } else {
                offset + animated.translation
            }
        };
        // Luanti passes rotations through Euler angles here. That changes the result for files
        // whose quaternions do not have unit length.
        let rotation = {
            let t = self.rotation.progress(self.elapsed);
            let mut rotation = math::slerp(self.rotation.previous, self.rotation.next, t);
            if !self.rotation.absolute {
                rotation = quat_from_euler(quat_to_euler(animated.rotation)) * rotation;
            }
            quat_from_euler(quat_to_euler(rotation))
        };
        let scale = {
            let t = self.scale.progress(self.elapsed);
            let factor = math::lerp(self.scale.previous, self.scale.next, t);
            if self.scale.absolute {
                factor
            } else {
                factor * animated.scale
            }
        };
        Transform {
            translation: position,
            rotation,
            scale,
        }
    }

    fn is_identity(&self) -> bool {
        let longest = self
            .position
            .duration
            .max(self.rotation.duration)
            .max(self.scale.duration);
        self.elapsed >= longest
            && !(self.position.absolute || self.rotation.absolute || self.scale.absolute)
            && self.position.next == Vec3::ZERO
            && self.rotation.next == Quat::IDENTITY
            && self.scale.next == Vec3::ONE
    }
}

/// Plays a shared [`Model`] for one object.
///
/// Call [`advance`](Self::advance) once per frame, then read the matrices, the skinned vertices
/// or the box. Commands in between take effect with the next `advance`; a step of 0 is fine.
#[derive(Clone, Debug)]
pub struct Animator {
    model: Arc<Model>,
    tracks: BTreeMap<u16, TrackAnim>,
    overrides: BTreeMap<String, BoneOverride>,
    /// What was shown last, before overrides. Blending starts from here.
    shown: Vec<Option<Transform>>,
    globals: Vec<Mat4>,
    bounds: Aabb,
}

impl Animator {
    /// Shows the static pose until a track is played.
    pub fn new(model: Arc<Model>) -> Self {
        let mut globals: Vec<Mat4> = model.joints.iter().map(|j| j.pose.to_matrix()).collect();
        to_global(&model.joints, &mut globals);
        Animator {
            tracks: BTreeMap::new(),
            overrides: BTreeMap::new(),
            shown: vec![None; model.joints.len()],
            globals,
            bounds: model.bounds,
            model,
        }
    }

    pub fn model(&self) -> &Arc<Model> {
        &self.model
    }

    pub fn resolve(&self, track: &TrackId) -> Result<u16, TrackError> {
        match track {
            TrackId::Name(name) => self
                .model
                .track_index(name)
                .ok_or_else(|| TrackError::NoSuchName(name.clone())),
            &TrackId::Index(index) => {
                let count = self.model.animations.len();
                if (index as usize) < count {
                    Ok(index)
                } else {
                    Err(TrackError::NoSuchIndex { index, count })
                }
            }
        }
    }

    /// Starts or restarts a track, cut to the length the model has. Returns its number.
    pub fn play(&mut self, track: &TrackId, mut anim: TrackAnim) -> Result<u16, TrackError> {
        let index = self.resolve(track)?;
        anim.clamp_to(self.model.animations[index as usize].end_frame);
        self.tracks.insert(index, anim);
        Ok(index)
    }

    /// Changes the speed without restarting. Does nothing if the track is not playing.
    pub fn set_speed(&mut self, track: &TrackId, fps: f32) -> Result<(), TrackError> {
        let index = self.resolve(track)?;
        if let Some(anim) = self.tracks.get_mut(&index) {
            anim.fps = fps;
        }
        Ok(())
    }

    /// Joints only this track moved return to their static pose.
    pub fn stop(&mut self, track: &TrackId) -> Result<(), TrackError> {
        let index = self.resolve(track)?;
        self.tracks.remove(&index);
        Ok(())
    }

    /// Playing tracks by number.
    pub fn tracks(&self) -> &BTreeMap<u16, TrackAnim> {
        &self.tracks
    }

    /// Replaces everything that plays: for local player animations, and to carry on after the
    /// object's mesh changed. Tracks the model does not have are dropped.
    pub fn set_tracks(&mut self, tracks: &BTreeMap<u16, TrackAnim>) {
        self.tracks.clear();
        for (&index, anim) in tracks {
            let _ = self.play(&TrackId::Index(index), *anim);
        }
    }

    /// Names that match no joint are kept, they just have no effect.
    pub fn set_bone_override(&mut self, bone: &str, update: &BoneOverrideUpdate) {
        self.overrides
            .entry(bone.to_owned())
            .or_default()
            .update(update);
    }

    pub fn bone_overrides(&self) -> &BTreeMap<String, BoneOverride> {
        &self.overrides
    }

    /// Takes over the overrides of the animator this one replaces.
    pub fn set_bone_overrides(&mut self, overrides: BTreeMap<String, BoneOverride>) {
        self.overrides = overrides;
    }

    /// Moves time on by `dtime` seconds and poses all joints.
    pub fn advance(&mut self, dtime: f32) {
        self.tracks.values_mut().for_each(|t| t.advance(dtime));

        let model = Arc::clone(&self.model);
        let mut poses: Vec<Pose> = model.joints.iter().map(|j| j.pose).collect();
        let mut done = vec![false; poses.len()];
        // Even a track without keys resets the matrix poses it names, but not in a static model.
        let mut playing: Vec<(u16, TrackAnim)> = if model.is_animatable() {
            self.tracks.iter().map(|(&i, &t)| (i, t)).collect()
        } else {
            Vec::new()
        };
        playing.sort_by_key(|(_, t)| std::cmp::Reverse(t.priority));
        for (index, track) in playing {
            let animation = &model.animations[index as usize];
            let frame = math::clamp(track.frame, 0.0, animation.end_frame);
            let blend = track.blend_factor();
            for keys in &animation.joints {
                let joint = keys.joint as usize;
                if std::mem::replace(&mut done[joint], true) {
                    continue;
                }
                // A matrix pose is dropped, not taken apart: it may not be expressible.
                let mut transform = match poses[joint] {
                    Pose::Trs(t) => t,
                    Pose::Matrix(_) => Transform::default(),
                };
                keys.apply(frame, &mut transform);
                if let Some(old) = self.shown[joint].filter(|_| blend < 1.0) {
                    transform = old.interpolate(&transform, blend);
                }
                poses[joint] = Pose::Trs(transform);
            }
        }
        for (shown, pose) in self.shown.iter_mut().zip(&poses) {
            *shown = match pose {
                Pose::Trs(t) => Some(*t),
                Pose::Matrix(_) => None,
            };
        }

        self.overrides.retain(|name, bone| {
            bone.elapsed += dtime;
            if bone.is_identity() {
                return false;
            }
            if let Some(joint) = model.joint_index(name)
                && let Pose::Trs(t) = &mut poses[joint as usize]
            {
                *t = bone.apply(t);
            }
            true
        });

        self.globals.clear();
        self.globals.extend(poses.iter().map(Pose::to_matrix));
        to_global(&model.joints, &mut self.globals);
        self.bounds = model.posed_bounds(&self.globals);
    }

    /// Transforms of all joints in model space.
    pub fn joint_transforms(&self) -> &[Mat4] {
        &self.globals
    }

    /// Where something attached to this bone goes, in model space. `None` if there is no such
    /// bone; Luanti then attaches nothing.
    pub fn bone_transform(&self, bone: &str) -> Option<Mat4> {
        self.model
            .joint_index(bone)
            .map(|i| self.globals[i as usize])
    }

    /// For skinning on the GPU: `sum(weight * matrix[joint] * vertex)`. Vertices whose weights
    /// are all zero stay where they are. The blended normal needs normalising.
    pub fn skin_matrices(&self) -> Vec<Mat4> {
        self.globals
            .iter()
            .zip(&self.model.joints)
            .map(|(g, j)| *g * j.inverse_bind)
            .collect()
    }

    /// Model matrix of a buffer. The identity unless one joint carries the whole buffer.
    pub fn buffer_transform(&self, buffer: usize) -> Mat4 {
        self.model
            .buffers
            .get(buffer)
            .and_then(|b| b.joint)
            .map_or(Mat4::IDENTITY, |j| self.globals[j as usize])
    }

    /// Positions and normals of all buffers in model space, computed on the CPU. Includes
    /// [`buffer_transform`](Self::buffer_transform).
    pub fn skin(&self) -> Vec<(Vec<Vec3>, Vec<Vec3>)> {
        let matrices = self.skin_matrices();
        let mut out = Vec::with_capacity(self.model.buffers.len());
        for (i, buffer) in self.model.buffers.iter().enumerate() {
            let mut positions = buffer.positions.clone();
            let mut normals = buffer.normals.clone();
            if let Some(skin) = &buffer.skin {
                for v in 0..positions.len() {
                    if let Some((p, n)) = skin_vertex(
                        positions[v],
                        normals[v],
                        &skin.joints[v],
                        &skin.weights[v],
                        &matrices,
                    ) {
                        positions[v] = p;
                        normals[v] = n;
                    }
                }
            }
            if buffer.joint.is_some() {
                let m = self.buffer_transform(i);
                positions
                    .iter_mut()
                    .for_each(|p| *p = m.transform_point3(*p));
                normals
                    .iter_mut()
                    .for_each(|n| *n = math::rotate_and_scale(&m, *n));
            }
            out.push((positions, normals));
        }
        out
    }

    /// Box in model space around everything drawn, and around all joints.
    pub fn bounds(&self) -> Aabb {
        self.bounds
    }
}

fn skin_vertex(
    position: Vec3,
    normal: Vec3,
    joints: &[u16; 4],
    weights: &[f32; 4],
    matrices: &[Mat4],
) -> Option<(Vec3, Vec3)> {
    let (mut p, mut n, mut total) = (Vec3::ZERO, Vec3::ZERO, 0.0);
    for (&joint, &weight) in joints.iter().zip(weights) {
        if math::nearly_equal(weight, 0.0) {
            continue;
        }
        let m = &matrices[joint as usize];
        p += weight * m.transform_point3(position);
        n += weight * math::rotate_and_scale(m, normal);
        total += weight;
    }
    (!math::nearly_equal(total, 0.0)).then(|| (p, math::normalize(n)))
}
