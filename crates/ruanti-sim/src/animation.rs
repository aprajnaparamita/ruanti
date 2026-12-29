//! Things that change over time on objects: smooth movement, model animations and
//! bones moved by the server.

use crate::collision::ObjectId;
use crate::math::{Rotation, wrapped_approach_shortest};
use glam::{Affine3A, Quat, Vec2, Vec3};

// ---- smooth movement ----

/// Moves a value towards the last one received, a little past it if more may come.
#[derive(Clone, Copy, Debug)]
pub struct Smooth {
    old: Vec3,
    pub current: Vec3,
    pub(crate) target: Vec3,
    time: f32,
    counter: f32,
    is_end: bool,
}

impl Smooth {
    pub fn new(v: Vec3) -> Self {
        Smooth { old: v, current: v, target: v, time: 0.0, counter: 0.0, is_end: true }
    }

    /// `interval` is the expected time until the next value; if not positive it is
    /// estimated from the time since the last one.
    pub fn update(&mut self, target: Vec3, is_end: bool, interval: f32) {
        self.is_end = is_end;
        self.old = self.current;
        self.target = target;
        self.time = if interval > 0.0 {
            interval
        } else if self.time < 0.001 || self.time > 1.0 {
            self.counter
        } else {
            (self.time as f64 * 0.9 + self.counter as f64 * 0.1) as f32
        };
        self.counter = 0.0;
    }

    /// Like [`update`](Self::update) with the same expectations as before.
    pub fn retarget(&mut self, target: Vec3) {
        self.update(target, self.is_end, self.time);
    }

    fn advance(&mut self, dtime: f32) -> f32 {
        self.counter += dtime;
        let ratio = if self.time > 0.001 { self.counter / self.time } else { 1.0 };
        // A bit less than needed, to avoid oscillation.
        (ratio * 0.8).min(if self.is_end { 1.0 } else { 1.5 })
    }

    pub fn step(&mut self, dtime: f32) {
        let ratio = self.advance(dtime);
        self.current = self.old + (self.target - self.old) * ratio;
    }

    /// For angles in degrees, each taking the short way round.
    pub fn step_angles(&mut self, dtime: f32) {
        let ratio = self.advance(dtime);
        for a in 0..3 {
            let mut diff = (self.target[a] - self.old[a]).abs();
            if diff > 180.0 {
                diff = 360.0 - diff;
            }
            self.current[a] =
                wrapped_approach_shortest(self.current[a], self.target[a], diff * ratio, 360.0);
        }
    }
}

// ---- animation ----

/// An animation track, by number or by name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Track {
    Number(u16),
    Name(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelTrack {
    pub name: String,
    pub max_frame: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Animation {
    pub min_frame: f32,
    pub max_frame: f32,
    /// Negative plays backwards.
    pub fps: f32,
    pub looped: bool,
    pub priority: i32,
    pub frame: f32,
    /// Seconds over which to blend from the pose before this animation.
    pub blend_duration: f32,
    pub blend_progress: f32,
}

impl Animation {
    /// `start` is the first frame shown; by default the one that plays first.
    pub fn new(range: Vec2, fps: f32, start: Option<f32>) -> Self {
        let min_frame = range.x.min(range.y).max(0.0);
        let max_frame = range.x.max(range.y).max(0.0);
        let first = if fps >= 0.0 { min_frame } else { max_frame };
        Animation {
            min_frame,
            max_frame,
            fps,
            looped: true,
            priority: 0,
            frame: start.unwrap_or(first),
            blend_duration: 0.0,
            blend_progress: 0.0,
        }
    }

    pub fn step(&mut self, dtime: f32) {
        self.frame += self.fps * dtime;
        self.blend_progress = (self.blend_progress + dtime).min(self.blend_duration);
        if self.looped {
            let duration = self.max_frame - self.min_frame;
            let offset =
                if duration == 0.0 { 0.0 } else { (self.frame - self.min_frame) % duration };
            // Backwards play leaves a negative rest.
            let offset = if offset < 0.0 { offset + duration } else { offset };
            self.frame = offset + self.min_frame;
        } else {
            self.frame = self.frame.max(self.min_frame).min(self.max_frame);
        }
    }

    pub(crate) fn limit(&mut self, model_max: f32) {
        self.max_frame = self.max_frame.min(model_max);
        self.min_frame = self.min_frame.min(self.max_frame);
        self.frame = self.frame.max(self.min_frame).min(self.max_frame);
    }
}

/// Animations the client itself chooses for the local player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum LocalKind {
    Idle,
    Walk,
    Dig,
    WalkAndDig,
}

/// Frame ranges for the local player, sent by the server. A zero range means "none".
#[derive(Clone, Copy, Debug, Default)]
pub struct LocalAnimations {
    /// Idle, walking, digging, both.
    pub ranges: [Vec2; 4],
    pub speed: f32,
}

// ---- bones ----

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Blend<T> {
    pub previous: T,
    pub target: T,
    /// Replaces the animated value instead of adding to it.
    pub absolute: bool,
    pub duration: f32,
}

/// A bone moved by the server on top of the animation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoneOverride {
    pub position: Blend<Vec3>,
    pub rotation: Blend<Quat>,
    pub scale: Blend<Vec3>,
    pub(crate) time: f32,
}

/// New values for a bone. Rotation in degrees, Irrlicht's Euler order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoneTarget {
    pub position: Vec3,
    pub rotation: Vec3,
    pub scale: Vec3,
    /// Seconds to blend position, rotation and scale over.
    pub durations: [f32; 3],
    pub absolute: [bool; 3],
}

impl BoneOverride {
    pub(crate) fn new(old: Option<&BoneOverride>, t: &BoneTarget) -> Self {
        let rotation = Quat::from_mat3(&Rotation::from_euler(t.rotation).matrix());
        let blend = |i: usize| (t.absolute[i], t.durations[i]);
        let vector = |previous, target, (absolute, duration)| Blend {
            previous,
            target,
            absolute,
            duration,
        };
        BoneOverride {
            position: vector(
                old.map_or(Vec3::ZERO, |o| o.position.target),
                t.position,
                blend(0),
            ),
            rotation: Blend {
                previous: old.map_or(Quat::IDENTITY, |o| o.rotation.target),
                target: rotation,
                absolute: t.absolute[1],
                duration: t.durations[1],
            },
            scale: vector(old.map_or(Vec3::ONE, |o| o.scale.target), t.scale, blend(2)),
            time: 0.0,
        }
    }

    fn progress(&self, duration: f32) -> f32 {
        let p = self.time / duration;
        // Also catches a duration of zero.
        if (0.0..=1.0).contains(&p) { p } else { 1.0 }
    }

    /// Bone position given the animated one.
    pub fn position(&self, animated: Vec3) -> Vec3 {
        let b = &self.position;
        let v = b.previous.lerp(b.target, self.progress(b.duration));
        if b.absolute { v } else { v + animated }
    }

    /// Bone rotation given the animated one.
    pub fn rotation(&self, animated: Quat) -> Quat {
        let b = &self.rotation;
        let q = b.previous.slerp(b.target, self.progress(b.duration));
        if b.absolute { q } else { animated * q }
    }

    pub fn scale(&self, animated: Vec3) -> Vec3 {
        let b = &self.scale;
        let v = b.previous.lerp(b.target, self.progress(b.duration));
        if b.absolute { v } else { v * animated }
    }

    pub(crate) fn is_identity(&self) -> bool {
        let longest = self.position.duration.max(self.rotation.duration).max(self.scale.duration);
        self.time >= longest
            && !(self.position.absolute || self.rotation.absolute || self.scale.absolute)
            && self.position.target == Vec3::ZERO
            && self.rotation.target.dot(Quat::IDENTITY).abs() >= 1.0
            && self.scale.target == Vec3::ONE
    }
}

/// Where the bones of drawn models are.
pub trait Bones {
    /// Pose of a bone relative to the object's model, before the object's own scale.
    /// `None` if there is no such bone; the attachment then follows the whole object.
    fn bone(&self, object: ObjectId, name: &str) -> Option<Affine3A>;
}

pub struct NoBones;

impl Bones for NoBones {
    fn bone(&self, _: ObjectId, _: &str) -> Option<Affine3A> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolation() {
        let mut s = Smooth::new(Vec3::ZERO);
        s.update(Vec3::X * 10.0, false, 0.1);
        s.step(0.05);
        assert!((s.current.x - 4.0).abs() < 1e-5);
        // Runs up to half the way past the target while waiting for more.
        s.step(1.0);
        assert!((s.current.x - 15.0).abs() < 1e-5);
        s.update(Vec3::X * 10.0, true, 0.1);
        s.step(1.0);
        assert!((s.current.x - 10.0).abs() < 1e-5);

        let mut s = Smooth::new(Vec3::Y * 350.0);
        s.update(Vec3::Y * 10.0, false, 0.1);
        s.step_angles(0.05);
        assert!((s.current.y - 358.0).abs() < 1e-3, "{}", s.current.y);
        s.step_angles(0.05);
        // The second step starts from the current angle, as in the reference.
        assert!((s.current.y - 10.0).abs() < 1e-3, "{}", s.current.y);
    }
}
