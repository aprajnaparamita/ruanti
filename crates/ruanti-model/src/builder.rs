//! Collects what a loader finds and turns it into a [`Model`].
use crate::math::{self, Transform};
use crate::model::{Animation, Buffer, Format, Joint, Model, Pose, Skin};
use glam::{Mat4, Vec2, Vec3};
use ruanti_types::{Aabb, Color};
use std::collections::HashMap;

/// Indices are 16 bits wide in Luanti's own structures.
const MAX_BUFFERS: usize = 1 << 16;
const MAX_JOINTS: usize = u16::MAX as usize;

#[derive(Clone, Copy, Debug)]
pub struct Vertex {
    pub position: Vec3,
    pub normal: Vec3,
    pub uv: Vec2,
    pub color: Color,
}

impl Default for Vertex {
    fn default() -> Self {
        Vertex {
            position: Vec3::ZERO,
            normal: Vec3::ZERO,
            uv: Vec2::ZERO,
            color: Color::WHITE,
        }
    }
}

impl Buffer {
    pub(crate) fn push(&mut self, v: Vertex) {
        self.positions.push(v.position);
        self.normals.push(v.normal);
        self.uvs.push(v.uv);
        self.colors.push(v.color);
    }

    /// Keeps the four strongest weights of a vertex.
    pub(crate) fn add_weight(&mut self, vertex: usize, joint: u16, weight: f32) {
        // Also rejects NaN.
        if vertex >= self.positions.len() || weight.is_nan() || weight <= 0.0 {
            return;
        }
        let count = self.positions.len();
        let skin = self.skin.get_or_insert_with(|| Skin {
            joints: vec![[0; 4]; count],
            weights: vec![[0.0; 4]; count],
        });
        let slots = &mut skin.weights[vertex];
        let mut weakest = 0;
        for i in 1..4 {
            if slots[i] < slots[weakest] {
                weakest = i;
            }
        }
        if slots[weakest] <= weight {
            slots[weakest] = weight;
            skin.joints[vertex][weakest] = joint;
        }
    }
}

pub struct Builder {
    format: Format,
    pub buffers: Vec<Buffer>,
    pub joints: Vec<Joint>,
    pub animations: Vec<Animation>,
    /// For joints whose file gives the bind pose. The others get theirs from the static pose.
    pub inverse_binds: HashMap<u16, Mat4>,
    pub file_fps: Option<f32>,
}

impl Builder {
    pub fn new(format: Format) -> Self {
        Builder {
            format,
            buffers: Vec::new(),
            joints: Vec::new(),
            animations: Vec::new(),
            inverse_binds: HashMap::new(),
            file_fps: None,
        }
    }

    /// Texture slots count up with the buffers unless the loader changes them.
    pub fn add_buffer(&mut self) -> Result<usize, String> {
        let index = self.buffers.len();
        if index >= MAX_BUFFERS {
            return Err("too many mesh buffers".into());
        }
        self.buffers.push(Buffer {
            texture_slot: index as u32,
            ..Buffer::default()
        });
        Ok(index)
    }

    pub fn add_joint(&mut self, name: Option<String>, parent: Option<u16>) -> Result<u16, String> {
        let index = self.joints.len();
        if index >= MAX_JOINTS {
            return Err("too many joints".into());
        }
        self.joints.push(Joint {
            name,
            parent,
            pose: Pose::Trs(Transform::default()),
            inverse_bind: Mat4::IDENTITY,
            bounds: Aabb::default(),
            buffers: Vec::new(),
        });
        Ok(index as u16)
    }

    /// The one track of formats that cannot have more.
    pub fn single_animation(&mut self) -> &mut Animation {
        if self.animations.is_empty() {
            self.animations.push(Animation::default());
        }
        &mut self.animations[0]
    }

    /// Puts parents before children, level by level. The order is visible: it decides which of
    /// two joints with the same name is found.
    fn sort_joints(&mut self) -> Result<(), String> {
        let count = self.joints.len();
        let mut children: Vec<Vec<u16>> = vec![Vec::new(); count];
        let mut order: Vec<u16> = Vec::with_capacity(count);
        for (i, joint) in self.joints.iter().enumerate() {
            match joint.parent {
                Some(parent) => children[parent as usize].push(i as u16),
                None => order.push(i as u16),
            }
        }
        let mut next = 0;
        while let Some(&joint) = order.get(next) {
            order.extend_from_slice(&children[joint as usize]);
            next += 1;
        }
        if order.len() != count {
            return Err("joints form a loop".into());
        }

        let mut new_index = vec![0u16; count];
        for (new, &old) in order.iter().enumerate() {
            new_index[old as usize] = new as u16;
        }
        let mut old: Vec<Option<Joint>> = self.joints.drain(..).map(Some).collect();
        for &i in &order {
            if let Some(mut joint) = old[i as usize].take() {
                joint.parent = joint.parent.map(|p| new_index[p as usize]);
                self.joints.push(joint);
            }
        }
        for skin in self.buffers.iter_mut().filter_map(|b| b.skin.as_mut()) {
            for (joints, weights) in skin.joints.iter_mut().zip(&skin.weights) {
                for (joint, weight) in joints.iter_mut().zip(weights) {
                    if *weight > 0.0 {
                        *joint = new_index[*joint as usize];
                    }
                }
            }
        }
        for keys in self.animations.iter_mut().flat_map(|a| &mut a.joints) {
            keys.joint = new_index[keys.joint as usize];
        }
        self.inverse_binds = self
            .inverse_binds
            .drain()
            .map(|(j, m)| (new_index[j as usize], m))
            .collect();
        Ok(())
    }

    pub fn finish(mut self) -> Result<Model, String> {
        self.sort_joints()?;

        for skin in self.buffers.iter_mut().filter_map(|b| b.skin.as_mut()) {
            for weights in &mut skin.weights {
                let total: f32 = weights.iter().sum();
                if math::nearly_equal(total, 0.0) {
                    *weights = [0.0; 4];
                } else if !math::nearly_equal(total, 1.0) {
                    *weights = weights.map(|w| w / total);
                }
            }
        }
        for animation in &mut self.animations {
            for keys in &mut animation.joints {
                keys.clean_up();
                animation.end_frame = math::max(animation.end_frame, keys.end());
            }
        }

        let mut globals: Vec<Mat4> = self.joints.iter().map(|j| j.pose.to_matrix()).collect();
        to_global(&self.joints, &mut globals);
        for (i, joint) in self.joints.iter_mut().enumerate() {
            joint.inverse_bind = match self.inverse_binds.get(&(i as u16)) {
                Some(given) => *given,
                None => math::inverse_or_same(&globals[i]),
            };
        }
        for (i, joint) in self.joints.iter().enumerate() {
            for &b in &joint.buffers {
                let buffer = &mut self.buffers[b as usize];
                buffer.joint = Some(i as u16);
                buffer.transform = globals[i];
            }
        }

        let still = self.buffers.iter().flat_map(|b| {
            b.positions.iter().enumerate().filter_map(|(v, p)| {
                let moved = b.skin.as_ref().is_some_and(|s| s.weights[v] != [0.0; 4]);
                (!moved).then_some(*p)
            })
        });
        let static_bounds = math::bounds(still);
        self.set_joint_bounds();
        self.buffers.iter_mut().for_each(Buffer::recalculate_bounds);

        let mut model = Model {
            format: self.format,
            buffers: self.buffers,
            joints: self.joints,
            animations: self.animations,
            file_fps: self.file_fps,
            bounds: Aabb::default(),
            static_bounds,
        };
        model.bounds = model.posed_bounds(&globals);
        Ok(model)
    }

    fn set_joint_bounds(&mut self) {
        let mut boxes: Vec<Option<Aabb>> = vec![None; self.joints.len()];
        for buffer in &self.buffers {
            let Some(skin) = &buffer.skin else { continue };
            for (v, &position) in buffer.positions.iter().enumerate() {
                for (&joint, &weight) in skin.joints[v].iter().zip(&skin.weights[v]) {
                    if math::nearly_equal(weight, 0.0) {
                        continue;
                    }
                    let p = self.joints[joint as usize]
                        .inverse_bind
                        .transform_point3(position);
                    let bounds = boxes[joint as usize].get_or_insert(Aabb::new(p, p));
                    math::add_point(bounds, p);
                }
            }
        }
        for (joint, bounds) in self.joints.iter_mut().zip(boxes) {
            joint.bounds = bounds.unwrap_or_default();
        }
    }
}

/// Turns matrices relative to the parent joint into matrices relative to the model.
pub fn to_global(joints: &[Joint], matrices: &mut [Mat4]) {
    for (i, joint) in joints.iter().enumerate() {
        if let Some(parent) = joint.parent {
            matrices[i] = matrices[parent as usize] * matrices[i];
        }
    }
}

impl Model {
    /// Box of the model with its joints at the given model-space transforms. Every joint counts,
    /// even one that moves nothing, so the box may be larger than what is drawn.
    pub fn posed_bounds(&self, globals: &[Mat4]) -> Aabb {
        let mut result = self.static_bounds;
        for (joint, global) in self.joints.iter().zip(globals) {
            math::add_box(&mut result, math::transform_box(global, joint.bounds));
            for &b in &joint.buffers {
                let bounds = self.buffers[b as usize].bounds;
                math::add_box(&mut result, math::transform_box(global, bounds));
            }
        }
        result
    }
}
