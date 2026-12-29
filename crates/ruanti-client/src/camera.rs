//! The camera, computed the way Luanti's `Camera::update` does it.
//!
//! Everything here is in Luanti's space and units. [`CameraState::view_proj`] is the one place
//! that hands the result to the renderer, in Bevy's space.
use crate::coords::{BS, dir_to_bevy};
use glam::camera::rh::{proj::directx, view};
use glam::{I16Vec3, IVec3, Mat4, Vec3};

/// Luanti's `CAMERA_OFFSET_STEP`, in nodes.
const OFFSET_STEP: f32 = 200.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CameraMode {
    #[default]
    First,
    /// Behind the player.
    Third,
    /// In front of the player, looking back.
    ThirdFront,
}

/// Movement of the camera relative to the head, for view bobbing and the like. The default is
/// no movement. Luanti's bobbing writes exactly these three vectors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewBob {
    /// Added to the camera position, in the head's frame, BS units.
    pub position: Vec3,
    /// Added to the look target `(0, 0, 1)`, in the head's frame.
    pub target: Vec3,
    /// Up vector in the head's frame.
    pub up: Vec3,
}

impl Default for ViewBob {
    fn default() -> Self {
        ViewBob { position: Vec3::ZERO, target: Vec3::ZERO, up: Vec3::Y }
    }
}

/// What the game knows about the player's view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraInput {
    /// Feet of the player, BS units, world space.
    pub player_position: Vec3,
    /// From the feet to the eyes, BS units, in the player's frame. The offsets of the camera
    /// mode are already added.
    pub eye_offset: Vec3,
    /// Degrees. 0 looks north (+Z), 90 west (-X).
    pub yaw: f32,
    /// Degrees. Positive looks down.
    pub pitch: f32,
    /// Degrees; Luanti tilts the head when the player is hurt.
    pub roll: f32,
    pub bob: ViewBob,
    pub mode: CameraMode,
    /// Vertical field of view in degrees, before the correction for narrow windows.
    pub fov: f32,
    /// Width divided by height of the picture.
    pub aspect: f32,
    /// Viewing range in nodes.
    pub wanted_range: f32,
    /// No limit to the viewing range.
    pub range_all: bool,
}

impl Default for CameraInput {
    fn default() -> Self {
        CameraInput {
            player_position: Vec3::ZERO,
            eye_offset: Vec3::new(0.0, 1.625 * BS, 0.0),
            yaw: 0.0,
            pitch: 0.0,
            roll: 0.0,
            bob: ViewBob::default(),
            mode: CameraMode::First,
            fov: 72.0,
            aspect: 16.0 / 9.0,
            wanted_range: 190.0,
            range_all: false,
        }
    }
}

/// The camera of one frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraState {
    /// BS units, world space.
    pub position: Vec3,
    /// Unit vector.
    pub direction: Vec3,
    pub up: Vec3,
    /// In nodes. Rendering happens relative to this point, which keeps `f32` precise far from
    /// the centre of the map.
    pub offset: I16Vec3,
    /// Radians.
    pub fov_x: f32,
    pub fov_y: f32,
    pub aspect: f32,
    /// BS units.
    pub near: f32,
    pub far: f32,
    /// From positions relative to `offset` (BS units, Luanti's space) to clip space with a
    /// depth of 0 to 1, when the camera was worked out elsewhere. `None`: made from the
    /// fields above.
    pub clip: Option<Mat4>,
}

// The three rotations of Irrlicht's left-handed matrices, angles in degrees.
fn rot_x(v: Vec3, deg: f32) -> Vec3 {
    let (s, c) = deg.to_radians().sin_cos();
    Vec3::new(v.x, v.y * c - v.z * s, v.y * s + v.z * c)
}

fn rot_y(v: Vec3, deg: f32) -> Vec3 {
    let (s, c) = deg.to_radians().sin_cos();
    Vec3::new(v.x * c + v.z * s, v.y, -v.x * s + v.z * c)
}

fn rot_z(v: Vec3, deg: f32) -> Vec3 {
    let (s, c) = deg.to_radians().sin_cos();
    Vec3::new(v.x * c - v.y * s, v.x * s + v.y * c, v.z)
}

/// Luanti's `floatToInt(p, BS)`.
fn node_at(p: Vec3) -> IVec3 {
    (p / BS).round().as_ivec3()
}

/// The camera offset for a camera position (`Camera::updateOffset`).
pub fn camera_offset(position: Vec3) -> I16Vec3 {
    let cp = position / BS;
    let snap = |v: f32| ((v / OFFSET_STEP).floor() * OFFSET_STEP) as i16;
    I16Vec3::new(snap(cp.x), snap(cp.y), snap(cp.z))
}

/// Vertical and horizontal field of view in radians, for a window of the given aspect ratio.
/// Windows narrower than 16:10 see more vertically, as in Luanti.
pub fn field_of_view(fov_degrees: f32, aspect: f32) -> (f32, f32) {
    let widen = ((16.0 / 10.0) / aspect as f64).sqrt().clamp(1.0, 1.4) as f32;
    let fov_y = fov_degrees.to_radians() * widen;
    let fov_x = 2.0 * (aspect * (0.5 * fov_y).tan()).atan();
    (fov_x, fov_y)
}

impl CameraState {
    /// `walkable` tells whether a node stops the third person camera; it is not asked in first
    /// person.
    pub fn compute(input: &CameraInput, walkable: impl Fn(IVec3) -> bool) -> CameraState {
        // The head sits on the player, turned by the yaw; pitch and roll turn the head itself.
        let head = |v: Vec3| rot_y(rot_z(rot_x(v, input.pitch), input.roll), -input.yaw);
        let eye = input.player_position + rot_y(input.eye_offset, -input.yaw);
        let mut position = eye + head(input.bob.position);
        let mut direction = head(Vec3::Z + input.bob.target - input.bob.position);
        let up = head(input.bob.up);

        if input.mode != CameraMode::First {
            if input.mode == CameraMode::ThirdFront {
                direction = -direction;
            }
            let mut cp = position;
            cp.y += 2.0;
            let mut blocked = false;
            let (first, last) = (BS as i32, (BS * 2.75) as i32);
            for i in first..=last {
                let back = -(i as f32);
                cp.x = position.x + direction.x * back;
                cp.z = position.z + direction.z * back;
                if i > 12 {
                    cp.y = position.y + direction.y * back;
                }
                // Keep the camera out of walls.
                if walkable(node_at(cp)) {
                    cp += direction * (BS / 2.0);
                    blocked = true;
                    break;
                }
            }
            let ceiling = input.player_position.y + BS * 2.0;
            if blocked && cp.y > ceiling {
                cp.y = ceiling;
            }
            position = cp;
        }

        let (fov_x, fov_y) = field_of_view(input.fov, input.aspect);
        let far = if input.range_all { 100_000.0 } else { input.wanted_range.max(2000.0) * BS };
        CameraState {
            position,
            direction: direction.normalize_or(Vec3::Z),
            up,
            offset: camera_offset(position),
            fov_x,
            fov_y,
            aspect: input.aspect,
            near: 0.1 * BS,
            far,
            clip: None,
        }
    }

    /// The offset in BS units.
    pub fn offset_bs(&self) -> Vec3 {
        self.offset.as_vec3() * BS
    }

    /// Camera position relative to the camera offset, BS units. The renderer's world is
    /// relative to the offset too.
    pub fn eye(&self) -> Vec3 {
        self.position - self.offset_bs()
    }

    /// The node the camera is in.
    pub fn node(&self) -> IVec3 {
        node_at(self.position)
    }

    /// The map block the camera is in.
    pub fn block(&self) -> I16Vec3 {
        let n = self.node();
        I16Vec3::new(
            n.x.div_euclid(16) as i16,
            n.y.div_euclid(16) as i16,
            n.z.div_euclid(16) as i16,
        )
    }

    /// Takes points in BS units relative to the camera offset to clip space. Depth runs from
    /// 0 at the near plane to 1 at the far plane.
    pub fn view_proj(&self) -> Mat4 {
        if let Some(clip) = self.clip {
            return clip;
        }
        // Bevy's space is right-handed and has one unit per node; the scale goes into the view
        // matrix so that mesh data can stay in BS units.
        let to_bevy = Mat4::from_scale(Vec3::new(1.0, 1.0, -1.0) / BS);
        let eye = to_bevy.transform_point3(self.eye());
        let view = view::look_to_mat4(eye, dir_to_bevy(self.direction), dir_to_bevy(self.up));
        let proj = directx::perspective(self.fov_y, self.aspect, self.near / BS, self.far / BS);
        proj * view * to_bevy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-4
    }

    #[test]
    fn yaw_and_pitch_follow_luanti() {
        let look = |yaw: f32, pitch: f32| {
            let input = CameraInput { yaw, pitch, ..Default::default() };
            CameraState::compute(&input, |_| false).direction
        };
        assert!(close(look(0.0, 0.0), Vec3::Z));
        assert!(close(look(90.0, 0.0), Vec3::NEG_X));
        assert!(close(look(180.0, 0.0), Vec3::NEG_Z));
        assert!(close(look(0.0, 90.0), Vec3::NEG_Y));
        assert!(close(look(90.0, -90.0), Vec3::Y));
        let d = look(45.0, 30.0);
        let (s, c) = 45f32.to_radians().sin_cos();
        let (ps, pc) = 30f32.to_radians().sin_cos();
        assert!(close(d, Vec3::new(-s * pc, -ps, c * pc)));
    }

    #[test]
    fn eye_and_offset() {
        let input = CameraInput {
            player_position: Vec3::new(-3000.5 * BS, 12.0 * BS, 30999.0 * BS),
            eye_offset: Vec3::new(0.0, 16.25, 0.0),
            ..Default::default()
        };
        let cam = CameraState::compute(&input, |_| false);
        assert!(close(cam.position, input.player_position + Vec3::new(0.0, 16.25, 0.0)));
        assert_eq!(cam.offset, I16Vec3::new(-3200, 0, 30800));
        assert_eq!(cam.block(), I16Vec3::new(-188, 0, 1937));
        // Small numbers remain for the GPU.
        assert!(cam.eye().abs().max_element() < 2000.0);
    }

    #[test]
    fn fov_widens_in_narrow_windows() {
        let (x, y) = field_of_view(72.0, 16.0 / 9.0);
        assert!((y - 72f32.to_radians()).abs() < 1e-6);
        assert!((x - 2.0 * ((16.0 / 9.0) * (36f32.to_radians()).tan()).atan()).abs() < 1e-6);
        let (_, y) = field_of_view(72.0, 1.0);
        assert!((y - 72f32.to_radians() * 1.6f32.sqrt()).abs() < 1e-5);
        let (_, y) = field_of_view(72.0, 0.5);
        assert!((y - 72f32.to_radians() * 1.4).abs() < 1e-5);
    }

    #[test]
    fn third_person_stops_at_walls() {
        let input = CameraInput { mode: CameraMode::Third, ..Default::default() };
        let free = CameraState::compute(&input, |_| false);
        // 27 BS units behind the eye; the direction stays.
        assert!(close(free.direction, Vec3::Z));
        assert!(close(free.position, Vec3::new(0.0, 16.25, -27.0)));
        // A wall two nodes behind.
        let wall = CameraState::compute(&input, |p| p.z <= -2);
        assert!(wall.position.z > -15.0 && wall.position.z < -5.0);
        let front = CameraInput { mode: CameraMode::ThirdFront, ..Default::default() };
        let cam = CameraState::compute(&front, |_| false);
        assert!(close(cam.direction, Vec3::NEG_Z));
        assert!(close(cam.position, Vec3::new(0.0, 16.25, 27.0)));
    }

    #[test]
    fn view_proj_puts_things_where_luanti_does() {
        let input = CameraInput { aspect: 1.0, fov: 60.0, ..Default::default() };
        let cam = CameraState::compute(&input, |_| false);
        let m = cam.view_proj();
        let project = |p: Vec3| m.project_point3(p - cam.offset_bs());
        // Straight ahead is the middle of the screen.
        let ahead = project(cam.position + Vec3::Z * 100.0);
        assert!(ahead.x.abs() < 1e-5 && ahead.y.abs() < 1e-5);
        assert!(ahead.z > 0.0 && ahead.z < 1.0);
        // East (+X) is right and up is up when looking north.
        let p = project(cam.position + Vec3::new(10.0, 20.0, 100.0));
        assert!(p.x > 0.0 && p.y > 0.0);
        // The near plane is a tenth of a node away.
        let near = project(cam.position + Vec3::Z * cam.near);
        assert!(near.z.abs() < 1e-4);
    }

    #[test]
    fn far_plane() {
        let input = CameraInput { wanted_range: 500.0, ..Default::default() };
        assert_eq!(CameraState::compute(&input, |_| false).far, 20_000.0);
        let input = CameraInput { wanted_range: 4000.0, ..Default::default() };
        assert_eq!(CameraState::compute(&input, |_| false).far, 40_000.0);
        let input = CameraInput { range_all: true, ..Default::default() };
        assert_eq!(CameraState::compute(&input, |_| false).far, 100_000.0);
    }
}
