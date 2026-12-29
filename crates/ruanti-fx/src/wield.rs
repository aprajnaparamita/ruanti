//! The item in the player's hand.
//!
//! It is drawn over the finished world with a camera of its own at the origin, looking along
//! +Z: clear the depth buffer, then use [`wield_projection`] and the pose of
//! [`WieldAnimation::pose`]. Coordinates are left-handed as everywhere, and depend neither on
//! the position nor on the direction of the world's camera.

use crate::math::{ease_curve, rangelim};
use glam::{Affine3A, Mat4, Vec2, Vec3};
use ruanti_sim::feedback::SwingAnimation;
use ruanti_sim::math::Rotation;
use ruanti_types::ItemStack;
use std::f64::consts::PI;

const REST: Vec2 = Vec2::new(55.0, -35.0);
/// How far the arm swings out to each side.
const REACH: Vec2 = Vec2::new(3.5, 5.0);
/// Seconds until a new item is lowered or raised.
const CHANGE_TIME: f32 = 0.125;

#[derive(Clone, Copy, Debug)]
pub struct WieldInput<'a> {
    /// Degrees, of the player.
    pub yaw: f32,
    /// [`CameraFrame::direction`](crate::CameraFrame).
    pub camera_direction: Vec3,
    /// `ViewBobbing::phase`.
    pub bobbing: f32,
    pub swing: &'a SwingAnimation,
    /// See [`tool_reload_ratio`].
    pub reload_ratio: f32,
}

/// Share of the time between two full punches that has passed since the last one.
pub fn tool_reload_ratio(time_from_last_punch: f32, full_punch_interval: f32) -> f32 {
    let r = time_from_last_punch / full_punch_interval;
    if r.is_nan() { 1.0 } else { r.clamp(0.0, 1.0) }
}

/// Clip space with depth -1 to 1, left-handed.
pub fn wield_projection(aspect: f32) -> Mat4 {
    crate::camera::projection((72.0 * PI / 180.0) as f32, aspect, 10.0, 1000.0)
}

pub struct WieldAnimation {
    /// The player's setting `arm_inertia`.
    pub arm_inertia: bool,
    shown: ItemStack,
    next: ItemStack,
    change_timer: f32,
    offset: Vec2,
    arm_direction: Vec2,
    old_speed: Vec2,
    /// Yaw and vertical direction of the camera that the arm has caught up with.
    last_view: Vec2,
}

impl Default for WieldAnimation {
    fn default() -> Self {
        Self::new(true)
    }
}

impl WieldAnimation {
    pub fn new(arm_inertia: bool) -> Self {
        WieldAnimation {
            arm_inertia,
            shown: ItemStack::default(),
            next: ItemStack::default(),
            change_timer: CHANGE_TIME,
            offset: REST,
            arm_direction: Vec2::ZERO,
            old_speed: Vec2::ZERO,
            last_view: Vec2::ZERO,
        }
    }

    /// The item to draw now. While items change, this is still the old one until the hand is
    /// out of sight.
    pub fn item(&self) -> &ItemStack {
        &self.shown
    }

    /// Takes another item. Returns whether [`WieldAnimation::item`] changed at once, which it
    /// does without animation.
    pub fn wield(&mut self, item: &ItemStack, animate: bool) -> bool {
        if item.name == self.next.name && item.meta == self.next.meta {
            return false;
        }
        self.next = item.clone();
        if !animate {
            self.shown = item.clone();
            return true;
        }
        if self.change_timer > 0.0 {
            self.change_timer = -self.change_timer;
        } else if self.change_timer == 0.0 {
            self.change_timer = -0.001;
        }
        false
    }

    /// Returns whether [`WieldAnimation::item`] changed.
    pub fn step(&mut self, dtime: f32) -> bool {
        let was_lowering = self.change_timer < 0.0;
        self.change_timer = (self.change_timer + dtime).min(CHANGE_TIME);
        let changed = was_lowering && self.change_timer >= 0.0;
        if changed {
            self.shown = self.next.clone();
        }
        changed
    }

    /// Where the item is in this frame. Call once per frame, since the arm follows turns of
    /// the head by a fixed amount per frame.
    pub fn pose(&mut self, input: &WieldInput) -> Affine3A {
        if self.arm_inertia {
            self.follow_view(input.yaw, input.camera_direction.y);
        }
        let mut pos = self.offset.extend(65.0);
        let mut rot = Vec3::new(-100.0, 120.0, -100.0);
        pos.y += self.change_timer.abs() * 320.0 - 40.0;

        let progress = input.swing.progress;
        if !(0.05..=0.5).contains(&progress) {
            let part = if progress > 0.5 { 2.0 * (progress - 0.5) } else { 1.0 };
            // From 1 right after a punch to 0.
            let tired = (1.0 - input.reload_ratio).max(0.0).sqrt();
            let tired = ease_curve(tired * 0.5) * 2.0;
            pos.y -= part * 25.0 * tired.powf(1.7);
            pos.x -= part * 35.0 * tired.powf(1.1);
            rot.y += part * 70.0 * tired.powf(1.4);
        }
        if input.swing.active.is_some() {
            let p = progress as f64;
            pos.x -= (50.0 * (progress.powf(0.8) as f64 * PI).sin()) as f32;
            pos.y += (24.0 * (p * 1.8 * PI).sin()) as f32;
            pos.z += 12.5;
            let to_radians = std::f32::consts::PI / 180.0;
            let begin = Quaternion::from_euler(rot * to_radians);
            let end = Quaternion::from_euler(Vec3::new(80.0, 30.0, 100.0) * to_radians);
            rot = begin.slerp(end, (p * PI).sin() as f32).to_euler() / to_radians;
        } else {
            let p = input.bobbing.fract() as f64;
            pos.x -= ((p * PI * 2.0).sin() * 3.0) as f32;
            pos.y += (((p * 2.0).fract() * PI).sin() * 3.0) as f32;
        }
        Affine3A::from_mat3_translation(Rotation::from_euler(rot).matrix(), pos)
    }

    /// The arm lags behind when the head turns, and swings back afterwards.
    fn follow_view(&mut self, yaw: f32, direction_y: f32) {
        let last = self.last_view;
        let speed = Vec2::new(
            (rangelim(last.x - yaw, -100.0, 100.0) / 0.016).abs() * 0.01,
            ((last.y - direction_y) / 0.016).abs(),
        );
        let gap = (REST - self.offset).abs();
        if speed.x > 1.0 || speed.y > 1.0 {
            if speed.x > 1.0 {
                self.old_speed.x = self.old_speed.x.max(speed.x);
                let push = 0.12 * (speed.x - gap.x * 0.1);
                self.offset.x += if last.x < yaw { push } else { -push };
                self.last_view.x = yaw;
                self.offset.x = rangelim(self.offset.x, REST.x - REACH.x, REST.x + REACH.x);
            }
            if speed.y > 1.0 {
                self.old_speed.y = self.old_speed.y.max(speed.y);
                let push = 0.12 * (speed.y - gap.y * 0.1);
                self.offset.y += if last.y > direction_y { push } else { -push };
                self.last_view.y = direction_y;
                self.offset.y = rangelim(self.offset.y, REST.y - REACH.y, REST.y + REACH.y);
            }
            self.arm_direction = arm_direction(self.offset - REST);
        } else {
            let back = Vec2::new(
                0.35 * (self.old_speed.x.min(15.0) * (1.0 + (1.0 - self.arm_direction.x)))
                    * (gap.x / 20.0),
                0.25 * (self.old_speed.y.min(15.0) * (1.0 + (1.0 - self.arm_direction.y)))
                    * (gap.y / 15.0),
            );
            if gap.x < 0.1 {
                self.old_speed.x = 0.0;
            }
            self.offset.x -= if self.offset.x > REST.x { back.x } else { -back.x };
            if gap.y < 0.1 {
                self.old_speed.y = 0.0;
            }
            self.offset.y -= if self.offset.y > REST.y { back.y } else { -back.y };
        }
    }
}

/// Scaled so that the greater component is 1.
fn arm_direction(v: Vec2) -> Vec2 {
    let abs = v.abs();
    let max = abs.max_element();
    if max > 0.0 { abs / max } else { Vec2::ONE }
}

/// Rotations as Irrlicht computes them, which decides the way a swing takes.
#[derive(Clone, Copy)]
struct Quaternion([f32; 4]);

impl Quaternion {
    fn from_euler(v: Vec3) -> Self {
        let half = |a: f32| (a as f64 * 0.5).sin_cos();
        let ((sr, cr), (sp, cp), (sy, cy)) = (half(v.x), half(v.y), half(v.z));
        let q = [
            (sr * cp * cy - cr * (sp * sy)) as f32,
            (cr * (sp * cy) + sr * (cp * sy)) as f32,
            (cr * (cp * sy) - sr * (sp * cy)) as f32,
            (cr * (cp * cy) + sr * (sp * sy)) as f32,
        ];
        Quaternion(q).normalized()
    }

    fn dot(self, o: Self) -> f32 {
        self.0.iter().zip(o.0).map(|(a, b)| a * b).sum()
    }

    fn normalized(self) -> Self {
        let f = (1.0 / (self.dot(self) as f64).sqrt()) as f32;
        Quaternion(self.0.map(|v| v * f))
    }

    fn slerp(mut self, to: Self, time: f32) -> Self {
        let mut cos = self.dot(to);
        if cos < 0.0 {
            self = Quaternion(self.0.map(|v| -v));
            cos = -cos;
        }
        let mix = |a: f32, b: f32| {
            Quaternion(std::array::from_fn(|i| self.0[i] * a + to.0[i] * b))
        };
        if cos <= 0.95 {
            let angle = cos.acos();
            let inv = 1.0 / angle.sin();
            mix((angle * (1.0 - time)).sin() * inv, (angle * time).sin() * inv)
        } else {
            mix(1.0 - time, time).normalized()
        }
    }

    fn to_euler(self) -> Vec3 {
        let [x, y, z, w] = self.0.map(|v| v as f64);
        let test = 2.0 * (y * w - x * z);
        if (test.abs() - 1.0).abs() <= 1e-6 {
            let sign = test.signum();
            return Vec3::new(0.0, (sign * PI / 2.0) as f32, (-sign * 2.0 * x.atan2(w)) as f32);
        }
        let (sx, sy, sz, sw) = (x * x, y * y, z * z, w * w);
        Vec3::new(
            (2.0 * (y * z + x * w)).atan2(-sx - sy + sz + sw) as f32,
            test.clamp(-1.0, 1.0).asin() as f32,
            (2.0 * (x * y + z * w)).atan2(sx - sy - sz + sw) as f32,
        )
    }
}
