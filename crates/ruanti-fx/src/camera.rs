//! The camera: where it is, where it looks, how far and how wide.

use crate::Lines;
use glam::{I16Vec3, Mat4, Vec3, Vec4};
use ruanti_sim::map::Map;
use ruanti_sim::math::{Rotation, float_to_int, normalized, rotate_xy};
use ruanti_sim::player::Player;
use ruanti_types::{BS, NodeDefs};
use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CameraMode {
    #[default]
    First,
    /// Behind the player.
    Third,
    /// In front of the player, looking back.
    ThirdFront,
}

impl CameraMode {
    pub fn next(self) -> Self {
        match self {
            CameraMode::First => CameraMode::Third,
            CameraMode::Third => CameraMode::ThirdFront,
            CameraMode::ThirdFront => CameraMode::First,
        }
    }
}

/// The player's own settings, named as in `minetest.conf`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraSettings {
    /// Degrees, 45 to 160.
    pub fov: f32,
    pub view_bobbing_amount: f32,
    /// Nodes.
    pub viewing_range: f32,
}

impl Default for CameraSettings {
    fn default() -> Self {
        CameraSettings { fov: 72.0, view_bobbing_amount: 1.0, viewing_range: 190.0 }
    }
}

/// Offsets of the eyes set by the server, in BS units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EyeOffsets {
    pub first: Vec3,
    pub third: Vec3,
    pub third_front: Vec3,
}

#[derive(Clone, Copy)]
pub struct CameraInput<'a> {
    pub map: &'a Map,
    pub defs: &'a NodeDefs,
    pub player: &'a Player,
    /// World position in BS units of the object the player is attached to.
    pub parent_position: Option<Vec3>,
    /// `Object::properties.step_height` of the player in BS units, infinite before that
    /// object exists.
    pub step_height: f32,
    pub eye_offsets: EyeOffsets,
    pub mode: CameraMode,
    /// `HurtEffect::camera_tilt`.
    pub hurt_tilt: f32,
    /// `ViewBobbing::phase`.
    pub bobbing: f32,
    pub dtime: f32,
    /// Width of the window divided by its height.
    pub aspect: f32,
    /// See as far as there are blocks.
    pub unlimited_range: bool,
}

/// A frame's camera. Positions marked relative are in BS units minus `offset * BS`; that keeps
/// coordinates small, and everything is to be drawn relative to it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraFrame {
    /// In nodes, multiples of 200. When it changes, everything drawn has to move.
    pub offset: I16Vec3,
    /// World position in BS units.
    pub position: Vec3,
    /// `position` relative to the offset.
    pub relative_position: Vec3,
    /// Unit vectors.
    pub direction: Vec3,
    pub up: Vec3,
    /// Radians.
    pub fov_x: f32,
    pub fov_y: f32,
    pub aspect: f32,
    /// Clip distances in BS units.
    pub near: f32,
    pub far: f32,
    /// How far the world is to be drawn, in nodes; grows when zoomed in.
    pub view_range: f32,
    /// Relative positions to camera space: x right, y up, z forward.
    pub view: Mat4,
    /// Left-handed perspective with depth -1 to 1, as in OpenGL.
    pub projection: Mat4,
}

impl CameraFrame {
    pub fn view_projection(&self) -> Mat4 {
        self.projection * self.view
    }

    /// For testing many spheres against the sides of the view.
    pub fn culler(&self) -> Culler {
        let side = |half: f64| Vec4::new(half.cos() as f32, half.sin() as f32, 0.0, 0.0);
        let half_y = self.fov_y as f64 * 0.5;
        let (x, y) = (side((self.aspect as f64 * half_y.tan()).atan()), side(half_y));
        Culler { view: self.view, offset: self.offset.as_vec3() * BS, x: [x.x, x.y], y: [y.x, y.y] }
    }

    /// Turns lines into quads of `width` pixels that face the camera, since WebGL only knows
    /// thin lines. Positions must be relative to the offset; `out` is appended to.
    pub fn widen_lines(&self, lines: &Lines, width: f32, screen_height: f32, out: &mut Vec<crate::FxVertex>) {
        // Size of a pixel at distance 1.
        let pixel = 2.0 * (self.fov_y * 0.5).tan() / screen_height.max(1.0);
        let half = width * 0.5 * pixel;
        let depth = |p: Vec3| (p - self.relative_position).dot(self.direction);
        for line in lines.vertices.as_chunks::<2>().0 {
            let (mut a, mut b) = (line[0].position(), line[1].position());
            let (mut da, mut db) = (depth(a), depth(b));
            if da < self.near && db < self.near {
                continue;
            }
            if da < self.near {
                a = a.lerp(b, (self.near - da) / (db - da));
                da = self.near;
            } else if db < self.near {
                b = b.lerp(a, (self.near - db) / (da - db));
                db = self.near;
            }
            let side = (b - a).cross(a - self.relative_position).normalize_or_zero();
            let color = line[0].color;
            let corner = |p: Vec3| crate::FxVertex { pos: p.to_array(), uv: [0.0; 2], color };
            let (sa, sb) = (side * half * da, side * half * db);
            out.extend([corner(a - sa), corner(a + sa), corner(b + sb), corner(b - sb)]);
        }
    }
}

/// Tells what lies outside the view. The front and far sides are not looked at.
#[derive(Clone, Copy, Debug)]
pub struct Culler {
    view: Mat4,
    offset: Vec3,
    x: [f32; 2],
    y: [f32; 2],
}

impl Culler {
    /// Whether a sphere cannot be seen. `center` is a world position; both in BS units.
    pub fn is_culled(&self, center: Vec3, radius: f32) -> bool {
        let p = self.view.transform_point3(center - self.offset);
        let outside = |v: f32, [cos, sin]: [f32; 2]| v.abs() * cos - p.z * sin > radius;
        outside(p.x, self.x) || outside(p.y, self.y)
    }
}

pub struct Camera {
    settings: CameraSettings,
    offset: I16Vec3,
    position: Vec3,
    /// Height of the player as shown, which lags behind on stairs.
    shown_height: f32,
    climbing_step: bool,

    /// Field of view wanted by the server, in degrees.
    server_fov: Option<f32>,
    fov: f32,
    transition: Option<Transition>,
}

#[derive(Clone, Copy)]
struct Transition {
    target: f32,
    difference: f32,
    time: f32,
}

impl Camera {
    pub fn new(settings: CameraSettings) -> Self {
        let mut camera = Camera {
            settings,
            offset: I16Vec3::ZERO,
            position: Vec3::ZERO,
            shown_height: 0.0,
            climbing_step: false,
            server_fov: None,
            fov: 0.0,
            transition: None,
        };
        camera.set_settings(settings);
        camera.fov = camera.settings.fov;
        camera
    }

    pub fn set_settings(&mut self, mut settings: CameraSettings) {
        settings.fov = settings.fov.clamp(45.0, 160.0);
        settings.view_bobbing_amount = settings.view_bobbing_amount.clamp(0.0, 7.9);
        self.settings = settings;
    }

    /// The server's field of view, in degrees or as a factor; 0 to give it back.
    pub fn set_fov(&mut self, fov: f32, is_multiplier: bool, transition_time: f32) {
        let old = match (self.transition, self.server_fov) {
            (Some(_), _) => self.fov,
            (None, Some(target)) => target,
            (None, None) => self.settings.fov,
        };
        self.server_fov =
            (fov > 0.0).then_some(if is_multiplier { self.settings.fov * fov } else { fov });
        let target = self.server_fov.unwrap_or(self.settings.fov);
        self.transition = (transition_time > 0.0).then_some(Transition {
            target,
            difference: target - old,
            time: transition_time,
        });
    }

    /// Call once per frame, after the player has moved.
    pub fn update(&mut self, input: &CameraInput) -> CameraFrame {
        // Follows the camera of the last frame.
        let step = |v: f32| ((v / BS / 200.0).floor() * 200.0) as i16;
        self.offset =
            I16Vec3::new(step(self.position.x), step(self.position.y), step(self.position.z));

        let player = input.player;
        let mut feet = input.parent_position.unwrap_or(player.position());
        let up = feet.y - self.shown_height;
        if up < 0.01 || up > input.step_height {
            self.climbing_step = false;
        } else if player.touching_ground {
            self.climbing_step = true;
        }
        if self.climbing_step {
            let t = (-23.0 * input.dtime).exp();
            feet.y = self.shown_height * t + feet.y * (1.0 - t);
        }
        self.shown_height = feet.y;

        let body = Rotation::from_euler(Vec3::new(0.0, -player.yaw, 0.0));
        let head = Rotation::from_euler(Vec3::new(player.pitch, 0.0, input.hurt_tilt)).then(&body);
        let mut eye = player.eye_offset();
        eye += match input.mode {
            CameraMode::First => input.eye_offsets.first,
            CameraMode::Third => input.eye_offsets.third,
            CameraMode::ThirdFront => input.eye_offsets.third_front * Vec3::new(1.0, 1.0, -1.0),
        };
        eye.y -= input.hurt_tilt;

        let (bob, up) = self.bobbing(input);
        self.position = head.rotate(bob) + body.rotate(eye) + feet;
        let mut direction = head.rotate(Vec3::Z);
        let up = head.rotate(up);
        if input.mode != CameraMode::First {
            if input.mode == CameraMode::ThirdFront {
                direction = -direction;
            }
            self.position = step_back(input, self.position, direction, feet.y);
        }

        self.update_fov(input);
        let aspect = if input.aspect.is_finite() && input.aspect > 0.0 { input.aspect } else { 1.0 };
        let fov_y = (self.fov as f64 * PI / 180.0) as f32;
        // Narrow windows see more above and below. The reference has no limit, and turns the
        // picture upside down beyond 180 degrees.
        let fov_y = (fov_y as f64 * (1.6 / aspect as f64).sqrt().clamp(1.0, 1.4)) as f32;
        let fov_y = fov_y.min(3.05);
        let fov_x = (2.0 * (aspect as f64 * (0.5 * fov_y as f64).tan()).atan()) as f32;
        let view_range = zoomed_range(self.settings.viewing_range, fov_x.max(fov_y)).min(6000.0);
        let near = 0.1 * BS;
        let far = if input.unlimited_range { 100_000.0 } else { view_range.max(2000.0) * BS };

        let relative = self.position - self.offset.as_vec3() * BS;
        CameraFrame {
            offset: self.offset,
            position: self.position,
            relative_position: relative,
            direction,
            up,
            fov_x,
            fov_y,
            aspect,
            near,
            far,
            view_range,
            view: view_matrix(relative, direction, up),
            projection: projection(fov_y, aspect, near, far),
        }
    }

    /// Shift and up vector of the camera within the head.
    fn bobbing(&self, input: &CameraInput) -> (Vec3, Vec3) {
        let amount = self.settings.view_bobbing_amount;
        let phase = input.bobbing;
        if amount == 0.0 || phase == 0.0 || input.mode != CameraMode::First {
            return (Vec3::ZERO, Vec3::Y);
        }
        let part = (phase * 2.0).fract();
        let side = if phase < 0.5 { 1.0 } else { -1.0 };
        let down = (part.powf(1.2) as f64 * PI).sin() as f32 as f64;
        let shift = Vec3::new(
            (0.3 * side * (part as f64 * PI).sin()) as f32,
            (-0.28 * down * down) as f32,
            0.0,
        );
        let roll = -0.03 * side * down * PI * amount as f64;
        (shift * amount, rotate_xy(Vec3::Y, roll))
    }

    fn update_fov(&mut self, input: &CameraInput) {
        let player = input.player;
        if let Some(t) = self.transition {
            self.fov += input.dtime / t.time * t.difference;
            let left = (t.target - self.fov) * t.difference.signum();
            if left <= 0.0 || t.difference == 0.0 {
                self.fov = t.target;
                self.transition = None;
            }
        } else if let Some(fov) = self.server_fov {
            self.fov = fov;
        } else if player.control.zoom && player.zoom_fov > 0.001 {
            self.fov = player.zoom_fov;
        } else {
            self.fov = self.settings.fov;
        }
        self.fov = crate::math::rangelim(self.fov, 1.0, 160.0);
    }
}

/// Moves the camera away from the player until something is in the way.
fn step_back(input: &CameraInput, eye: Vec3, direction: Vec3, feet: f32) -> Vec3 {
    let mut p = eye;
    p.y += 2.0;
    for i in 10..=27 {
        let back = -(i as f32);
        p.x = eye.x + direction.x * back;
        p.z = eye.z + direction.z * back;
        if i > 12 {
            p.y = eye.y + direction.y * back;
        }
        if input.defs.get(input.map.node(float_to_int(p, BS)).content).walkable {
            p += direction * (BS / 2.0);
            p.y = p.y.min(feet + BS * 2.0);
            break;
        }
    }
    p
}

/// Zooming in shows more distant blocks. Whole nodes only.
fn zoomed_range(range: f32, fov: f32) -> f32 {
    const THRESHOLD: f32 = 1.775 / 2.0;
    let range = range.trunc();
    if !(0.001..=THRESHOLD).contains(&fov) {
        return range;
    }
    (range * ((1.0 - THRESHOLD.cos()) / (1.0 - (fov / 2.0).cos())).cbrt()).round()
}

fn view_matrix(eye: Vec3, direction: Vec3, up: Vec3) -> Mat4 {
    let z = normalized(direction);
    let x = normalized(up.cross(z));
    let y = z.cross(x);
    Mat4::from_cols(
        Vec4::new(x.x, y.x, z.x, 0.0),
        Vec4::new(x.y, y.y, z.y, 0.0),
        Vec4::new(x.z, y.z, z.z, 0.0),
        Vec4::new(-x.dot(eye), -y.dot(eye), -z.dot(eye), 1.0),
    )
}

/// Left-handed perspective with depth -1 to 1.
pub(crate) fn projection(fov_y: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let h = 1.0 / (fov_y as f64 * 0.5).tan();
    let w = (h / aspect as f64) as f32;
    Mat4::from_cols(
        Vec4::new(w, 0.0, 0.0, 0.0),
        Vec4::new(0.0, h as f32, 0.0, 0.0),
        Vec4::new(0.0, 0.0, (far + near) / (far - near), 1.0),
        Vec4::new(0.0, 0.0, 2.0 * near * far / (near - far), 0.0),
    )
}
