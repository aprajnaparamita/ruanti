//! Numeric helpers whose rounding matches the reference client bit for bit.
//!
//! The reference mixes `f32` storage with `f64` intermediates in a few vector
//! operations. Movement is checked by servers, so those details are kept here
//! instead of using the nearest glam function.

use glam::{Mat3, I16Vec3, Vec3};
use ruanti_types::{Aabb, BS, MAP_BLOCKSIZE};

pub const DEG_TO_RAD: f32 = std::f32::consts::PI / 180.0;
pub const RAD_TO_DEG: f32 = 180.0 / std::f32::consts::PI;
pub const DEG_TO_RAD_64: f64 = std::f64::consts::PI / 180.0;

/// Node that contains a position given in units of `d` per node.
///
/// Out-of-range values saturate; the reference leaves them undefined.
pub fn float_to_int(p: Vec3, d: f32) -> I16Vec3 {
    let f = |x: f32| ((x + if x > 0.0 { d / 2.0 } else { -d / 2.0 }) / d) as i16;
    I16Vec3::new(f(p.x), f(p.y), f(p.z))
}

/// Node that contains a position in BS space.
pub fn node_at(p: Vec3) -> I16Vec3 {
    float_to_int(p, BS)
}

pub fn int_to_float(p: I16Vec3, d: f32) -> Vec3 {
    p.as_vec3() * d
}

/// Centre of a node in BS space.
pub fn node_center(p: I16Vec3) -> Vec3 {
    int_to_float(p, BS)
}

/// The full cube of a node in BS space.
pub fn node_cube(p: I16Vec3) -> Aabb {
    let c = p.as_vec3() * BS;
    Aabb::new(c - Vec3::splat(0.5 * BS), c + Vec3::splat(0.5 * BS))
}

/// Block that contains a node.
pub fn block_of(p: I16Vec3) -> I16Vec3 {
    I16Vec3::new(p.x >> 4, p.y >> 4, p.z >> 4)
}

/// Block that contains a node, and the node's position inside it.
pub fn block_and_offset(p: I16Vec3) -> (I16Vec3, I16Vec3) {
    let mask = MAP_BLOCKSIZE - 1;
    (block_of(p), I16Vec3::new(p.x & mask, p.y & mask, p.z & mask))
}

/// Squared length, evaluated in the reference's order.
pub fn length_sq(v: Vec3) -> f32 {
    v.x * v.x + v.y * v.y + v.z * v.z
}

pub fn length(v: Vec3) -> f32 {
    length_sq(v).sqrt()
}

/// Unit vector; the zero vector stays zero.
pub fn normalized(v: Vec3) -> Vec3 {
    let len_sq = length_sq(v) as f64;
    if len_sq == 0.0 {
        return v;
    }
    let inv = 1.0 / len_sq.sqrt();
    Vec3::new((v.x as f64 * inv) as f32, (v.y as f64 * inv) as f32, (v.z as f64 * inv) as f32)
}

/// Rotate around Y (X towards Z).
pub fn rotate_xz(v: Vec3, degrees: f64) -> Vec3 {
    let (a, b) = rotate2(v.x, v.z, degrees);
    Vec3::new(a, v.y, b)
}

/// Rotate around X (Y towards Z).
pub fn rotate_yz(v: Vec3, degrees: f64) -> Vec3 {
    let (a, b) = rotate2(v.y, v.z, degrees);
    Vec3::new(v.x, a, b)
}

/// Rotate around Z (X towards Y).
pub fn rotate_xy(v: Vec3, degrees: f64) -> Vec3 {
    let (a, b) = rotate2(v.x, v.y, degrees);
    Vec3::new(a, b, v.z)
}

fn rotate2(a: f32, b: f32, degrees: f64) -> (f32, f32) {
    let r = degrees * DEG_TO_RAD_64;
    let (sn, cs) = (r.sin(), r.cos());
    let (a, b) = (a as f64, b as f64);
    ((a * cs - b * sn) as f32, (a * sn + b * cs) as f32)
}

/// Grow a box so that it contains a point.
pub fn include_point(b: &mut Aabb, p: Vec3) {
    b.min = b.min.min(p);
    b.max = b.max.max(p);
}

/// Grow a box so that it contains another box.
pub fn include_box(b: &mut Aabb, o: Aabb) {
    b.min = b.min.min(o.min);
    b.max = b.max.max(o.max);
}

/// Overlap test that also accepts touching faces.
pub fn boxes_touch(a: &Aabb, b: &Aabb) -> bool {
    a.min.cmple(b.max).all() && a.max.cmpge(b.min).all()
}

/// Wrap to (-360, 360), keeping the sign.
pub fn modulo_360(f: f32) -> f32 {
    f % 360.0
}

pub fn wrap_degrees_0_360(f: f32) -> f32 {
    let v = modulo_360(f);
    if v < 0.0 { v + 360.0 } else { v }
}

pub fn wrap_degrees_180(f: f32) -> f32 {
    let v = modulo_360(f + 180.0);
    (if v < 0.0 { v + 360.0 } else { v }) - 180.0
}

/// Move `current` towards `target` on a circle of size `maximum`, the short way round.
pub fn wrapped_approach_shortest(current: f32, target: f32, step: f32, maximum: f32) -> f32 {
    let mut delta = target - current;
    if delta < 0.0 {
        delta += maximum;
    }
    if delta > step && maximum - delta > step {
        let next = current + if delta < maximum / 2.0 { step } else { -step };
        if next >= maximum { next - maximum } else { next }
    } else {
        target
    }
}

/// Clamp like the reference's `rangelim`: a NaN passes through instead of panicking.
pub(crate) fn rangelim(v: f32, min: f32, max: f32) -> f32 {
    if v < min {
        min
    } else if v > max {
        max
    } else {
        v
    }
}

/// Column-vector rotation matrix rows as the reference stores them (`v' = v * M`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rotation {
    pub x: Vec3,
    pub y: Vec3,
    pub z: Vec3,
}

impl Rotation {
    pub const IDENTITY: Rotation = Rotation { x: Vec3::X, y: Vec3::Y, z: Vec3::Z };

    /// `setPitchYawRoll`: left-handed, applied in the order Z, X, Y. Angles in degrees.
    pub fn from_pitch_yaw_roll(degrees: Vec3) -> Self {
        let r = degrees * DEG_TO_RAD;
        let (s1, c1) = ((r.z as f64).sin(), (r.z as f64).cos());
        let (s2, c2) = ((r.x as f64).sin(), (r.x as f64).cos());
        let (s3, c3) = ((r.y as f64).sin(), (r.y as f64).cos());
        Rotation {
            x: Vec3::new(
                (s1 * s2 * s3 + c1 * c3) as f32,
                (s1 * c2) as f32,
                (s1 * s2 * c3 - c1 * s3) as f32,
            ),
            y: Vec3::new(
                (c1 * s2 * s3 - s1 * c3) as f32,
                (c1 * c2) as f32,
                (c1 * s2 * c3 + s1 * s3) as f32,
            ),
            z: Vec3::new((c2 * s3) as f32, (-s2) as f32, (c2 * c3) as f32),
        }
    }

    /// Irrlicht's own Euler order, X then Y then Z, used for attachments and bones.
    /// Angles in degrees.
    pub fn from_euler(degrees: Vec3) -> Self {
        let r = (degrees * DEG_TO_RAD).as_dvec3();
        let ((sx, cx), (sy, cy), (sz, cz)) = (r.x.sin_cos(), r.y.sin_cos(), r.z.sin_cos());
        let axis = |x: f64, y: f64, z: f64| Vec3::new(x as f32, y as f32, z as f32);
        Rotation {
            x: axis(cy * cz, cy * sz, -sy),
            y: axis(sx * sy * cz - cx * sz, sx * sy * sz + cx * cz, sx * cy),
            z: axis(cx * sy * cz + sx * sz, cx * sy * sz - sx * cz, cx * cy),
        }
    }

    pub fn matrix(&self) -> Mat3 {
        Mat3::from_cols(self.x, self.y, self.z)
    }

    pub fn rotate(&self, v: Vec3) -> Vec3 {
        self.x * v.x + self.y * v.y + self.z * v.z
    }

    pub fn rotate_inverse(&self, v: Vec3) -> Vec3 {
        Vec3::new(self.x.dot(v), self.y.dot(v), self.z.dot(v))
    }

    /// `self` first, then `outer`: the rotation of a child inside a rotated parent.
    pub fn then(&self, outer: &Rotation) -> Rotation {
        Rotation { x: outer.rotate(self.x), y: outer.rotate(self.y), z: outer.rotate(self.z) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nodes_round_away_from_zero_at_halves() {
        assert_eq!(node_at(Vec3::new(5.0, -5.0, 4.99)), I16Vec3::new(1, -1, 0));
        assert_eq!(node_at(Vec3::new(1e9, -1e9, f32::NAN)), I16Vec3::new(i16::MAX, i16::MIN, 0));
    }

    #[test]
    fn block_positions_floor() {
        let (b, o) = block_and_offset(I16Vec3::new(-1, 16, -17));
        assert_eq!((b, o), (I16Vec3::new(-1, 1, -2), I16Vec3::new(15, 0, 15)));
    }

    #[test]
    fn quarter_turns() {
        // X towards Z for +90, as in Irrlicht's rotateXZBy.
        let v = rotate_xz(Vec3::new(1.0, 2.0, 0.0), 90.0);
        assert!((v - Vec3::new(0.0, 2.0, 1.0)).length() < 1e-6);
        // Yaw 90 turns +Z to +X (left-handed).
        let m = Rotation::from_pitch_yaw_roll(Vec3::new(0.0, 90.0, 0.0));
        assert!((m.rotate(Vec3::Z) - Vec3::X).length() < 1e-6);
        assert!((m.rotate_inverse(Vec3::X) - Vec3::Z).length() < 1e-6);
    }

    #[test]
    fn approach_takes_the_short_way() {
        assert_eq!(wrapped_approach_shortest(350.0, 10.0, 5.0, 360.0), 355.0);
        assert_eq!(wrapped_approach_shortest(358.0, 10.0, 5.0, 360.0), 3.0);
        assert_eq!(wrapped_approach_shortest(8.0, 10.0, 5.0, 360.0), 10.0);
    }
}
