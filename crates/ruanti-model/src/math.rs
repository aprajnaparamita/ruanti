//! The pieces of Irrlicht's maths whose exact behaviour matters for models.
//!
//! Irrlicht stores bone rotations as the inverse of what it applies and multiplies quaternions
//! the other way round. Here a rotation is an ordinary `glam` quaternion that rotates vectors
//! the way it says; [`stored_quat`] converts at the edge.
use glam::{Mat4, Quat, Vec3};
use ruanti_types::Aabb;

/// `core::equals` for `f32`.
pub fn nearly_equal(a: f32, b: f32) -> bool {
    (a - b).abs() <= 0.000_001
}

/// `std::clamp` semantics: never panics, NaN passes through.
pub fn clamp(v: f32, lo: f32, hi: f32) -> f32 {
    if v < lo {
        lo
    } else if hi < v {
        hi
    } else {
        v
    }
}

/// `std::max(a, b)`: `a` unless `b` is larger, so a NaN in `b` is ignored.
pub fn max(a: f32, b: f32) -> f32 {
    if a < b { b } else { a }
}

/// `std::min(a, b)`.
pub fn min(a: f32, b: f32) -> f32 {
    if b < a { b } else { a }
}

/// `core::frem`: remainder with the sign of the divisor.
pub fn frem(lhs: f32, rhs: f32) -> f32 {
    let res = lhs % rhs;
    if (rhs > 0.0 && res < 0.0) || (rhs < 0.0 && res > 0.0) {
        res + rhs
    } else {
        res
    }
}

/// Leaves a zero vector alone.
pub fn normalize(v: Vec3) -> Vec3 {
    let length = v.length_squared() as f64;
    if length == 0.0 {
        return v;
    }
    let inv = 1.0 / length.sqrt();
    Vec3::new(
        (v.x as f64 * inv) as f32,
        (v.y as f64 * inv) as f32,
        (v.z as f64 * inv) as f32,
    )
}

/// Unit normal of a triangle. Points towards the viewer who sees `a, b, c` clockwise.
pub fn face_normal(a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    normalize((b - a).cross(c - a))
}

/// Component-wise `from` to `to`, evaluated in `f64` like `vector3d::getInterpolated`.
pub fn lerp(from: Vec3, to: Vec3, t: f32) -> Vec3 {
    let d = t as f64;
    let inv = 1.0 - d;
    let mix = |a: f32, b: f32| (a as f64 * inv + b as f64 * d) as f32;
    Vec3::new(mix(from.x, to.x), mix(from.y, to.y), mix(from.z, to.z))
}

pub fn normalize_quat(q: Quat) -> Quat {
    q * ((1.0 / (q.length_squared() as f64).sqrt()) as f32)
}

/// Shortest way round. Close rotations are blended linearly and normalised, others keep the
/// length of the inputs.
pub fn slerp(from: Quat, to: Quat, t: f32) -> Quat {
    let mut from = from;
    let mut cos = from.dot(to);
    if cos < 0.0 {
        from = -from;
        cos = -cos;
    }
    if cos <= 1.0 - 0.001 {
        let theta = cos.acos();
        let inv_sin = 1.0 / theta.sin();
        from * ((theta * (1.0 - t)).sin() * inv_sin) + to * ((theta * t).sin() * inv_sin)
    } else {
        normalize_quat(from * (1.0 - t) + to * t)
    }
}

/// From the components of a quaternion as Irrlicht and the b3d format store it.
pub fn stored_quat(x: f32, y: f32, z: f32, w: f32) -> Quat {
    Quat::from_xyzw(-x, -y, -z, w)
}

/// Rotation about X, then Y, then Z, in radians.
pub fn quat_from_euler(euler: Vec3) -> Quat {
    let (sr, cr) = (euler.x as f64 * 0.5).sin_cos();
    let (sp, cp) = (euler.y as f64 * 0.5).sin_cos();
    let (sy, cy) = (euler.z as f64 * 0.5).sin_cos();
    normalize_quat(Quat::from_xyzw(
        (sr * cp * cy - cr * sp * sy) as f32,
        (cr * sp * cy + sr * cp * sy) as f32,
        (cr * cp * sy - sr * sp * cy) as f32,
        (cr * cp * cy + sr * sp * sy) as f32,
    ))
}

/// Inverse of [`quat_from_euler`], in radians.
pub fn quat_to_euler(q: Quat) -> Vec3 {
    use std::f64::consts::FRAC_PI_2;
    let sq = |v: f32| (v * v) as f64;
    let (sqx, sqy, sqz, sqw) = (sq(q.x), sq(q.y), sq(q.z), sq(q.w));
    let test = 2.0 * ((q.y * q.w - q.x * q.z) as f64);
    if (test - 1.0).abs() <= 0.000_001 {
        Vec3::new(
            0.0,
            FRAC_PI_2 as f32,
            (-2.0 * (q.x as f64).atan2(q.w as f64)) as f32,
        )
    } else if (test + 1.0).abs() <= 0.000_001 {
        Vec3::new(
            0.0,
            -FRAC_PI_2 as f32,
            (2.0 * (q.x as f64).atan2(q.w as f64)) as f32,
        )
    } else {
        Vec3::new(
            (2.0 * ((q.y * q.z + q.x * q.w) as f64)).atan2(-sqx - sqy + sqz + sqw) as f32,
            test.clamp(-1.0, 1.0).asin() as f32,
            (2.0 * ((q.x * q.y + q.z * q.w) as f64)).atan2(sqx - sqy - sqz + sqw) as f32,
        )
    }
}

/// The rotation in a matrix that may also hold scale, computed like Irrlicht's
/// `quaternion(matrix4)`. With scale the result is not the true rotation, but it is what models
/// with matrix keys have always been shown with.
pub fn quat_from_matrix(mat: &Mat4) -> Quat {
    let m = mat.to_cols_array();
    let diag = m[0] + m[5] + m[10] + 1.0;
    let q = if diag > 0.0 {
        let s = diag.sqrt() * 2.0;
        Quat::from_xyzw(
            (m[6] - m[9]) / s,
            (m[8] - m[2]) / s,
            (m[1] - m[4]) / s,
            0.25 * s,
        )
    } else if m[0] > m[5] && m[0] > m[10] {
        let s = (1.0 + m[0] - m[5] - m[10]).sqrt() * 2.0;
        Quat::from_xyzw(
            0.25 * s,
            (m[4] + m[1]) / s,
            (m[2] + m[8]) / s,
            (m[6] - m[9]) / s,
        )
    } else if m[5] > m[10] {
        let s = (1.0 + m[5] - m[0] - m[10]).sqrt() * 2.0;
        Quat::from_xyzw(
            (m[4] + m[1]) / s,
            0.25 * s,
            (m[9] + m[6]) / s,
            (m[8] - m[2]) / s,
        )
    } else {
        let s = (1.0 + m[10] - m[0] - m[5]).sqrt() * 2.0;
        Quat::from_xyzw(
            (m[8] + m[2]) / s,
            (m[9] + m[6]) / s,
            0.25 * s,
            (m[1] - m[4]) / s,
        )
    };
    normalize_quat(q)
}

/// The inverse, or the matrix itself when it has none: that is what Irrlicht's `makeInverse`
/// leaves behind, and bones scaled to zero depend on it.
pub fn inverse_or_same(m: &Mat4) -> Mat4 {
    let det = m.determinant();
    if det.abs() <= f32::MIN_POSITIVE {
        *m
    } else {
        m.inverse()
    }
}

pub fn rotate_and_scale(m: &Mat4, v: Vec3) -> Vec3 {
    m.transform_vector3(v)
}

/// Translation, rotation and scale of a joint relative to its parent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Transform {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }
}

impl Transform {
    pub fn to_matrix(&self) -> Mat4 {
        // Written out rather than `from_scale_rotation_translation`, which asserts a unit
        // quaternion; a file can hold a zero one, and that must give a NaN matrix, not a panic.
        let q = normalize_quat(self.rotation);
        let (x, y, z, w) = (q.x, q.y, q.z, q.w);
        let s = self.scale;
        Mat4::from_cols(
            (Vec3::new(
                1.0 - 2.0 * y * y - 2.0 * z * z,
                2.0 * x * y + 2.0 * z * w,
                2.0 * x * z - 2.0 * y * w,
            ) * s.x)
                .extend(0.0),
            (Vec3::new(
                2.0 * x * y - 2.0 * z * w,
                1.0 - 2.0 * x * x - 2.0 * z * z,
                2.0 * z * y + 2.0 * x * w,
            ) * s.y)
                .extend(0.0),
            (Vec3::new(
                2.0 * x * z + 2.0 * y * w,
                2.0 * z * y - 2.0 * x * w,
                1.0 - 2.0 * x * x - 2.0 * y * y,
            ) * s.z)
                .extend(0.0),
            self.translation.extend(1.0),
        )
    }

    pub fn interpolate(&self, to: &Transform, t: f32) -> Transform {
        Transform {
            translation: lerp(self.translation, to.translation, t),
            rotation: slerp(self.rotation, to.rotation, t),
            scale: lerp(self.scale, to.scale, t),
        }
    }
}

/// Grows a box point by point; NaN coordinates are ignored.
pub fn add_point(b: &mut Aabb, p: Vec3) {
    for i in 0..3 {
        if p[i] > b.max[i] {
            b.max[i] = p[i];
        }
        if p[i] < b.min[i] {
            b.min[i] = p[i];
        }
    }
}

pub fn add_box(b: &mut Aabb, other: Aabb) {
    add_point(b, other.max);
    add_point(b, other.min);
}

/// Box of the given points, or an empty box at the origin.
pub fn bounds(points: impl IntoIterator<Item = Vec3>) -> Aabb {
    let mut points = points.into_iter();
    let Some(first) = points.next() else {
        return Aabb::default();
    };
    let mut b = Aabb::new(first, first);
    points.for_each(|p| add_point(&mut b, p));
    b
}

/// Box around a transformed box.
pub fn transform_box(m: &Mat4, b: Aabb) -> Aabb {
    let t = m.w_axis.truncate();
    let mut out = Aabb::new(t, t);
    for (axis, lo, hi) in [
        (m.x_axis, b.min.x, b.max.x),
        (m.y_axis, b.min.y, b.max.y),
        (m.z_axis, b.min.z, b.max.z),
    ] {
        let (p, q) = (axis.truncate() * lo, axis.truncate() * hi);
        for i in 0..3 {
            let (small, large) = if p[i] < q[i] {
                (p[i], q[i])
            } else {
                (q[i], p[i])
            };
            out.min[i] += small;
            out.max[i] += large;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn euler_round_trip_and_axis_order() {
        let e = Vec3::new(0.3, -0.7, 1.2);
        assert!((quat_to_euler(quat_from_euler(e)) - e).length() < 1e-6);
        // X first, then Y, then Z.
        let q =
            Quat::from_rotation_z(e.z) * Quat::from_rotation_y(e.y) * Quat::from_rotation_x(e.x);
        assert!(quat_from_euler(e).abs_diff_eq(q, 1e-6));
        for y in [std::f32::consts::FRAC_PI_2, -std::f32::consts::FRAC_PI_2] {
            let q = quat_from_euler(Vec3::new(0.4, y, 0.9));
            let back = quat_from_euler(quat_to_euler(q));
            assert!(q.dot(back).abs() > 0.999_99);
        }
    }

    #[test]
    fn remainder_follows_the_divisor() {
        assert_eq!(frem(-1.0, 4.0), 3.0);
        assert_eq!(frem(5.0, 4.0), 1.0);
        assert_eq!(frem(1.0, -4.0), -3.0);
    }

    #[test]
    fn singular_matrix_is_left_alone() {
        let flat = Mat4::from_scale(Vec3::new(1.0, 0.0, 1.0));
        assert_eq!(inverse_or_same(&flat), flat);
    }

    #[test]
    fn matrix_agrees_with_glam() {
        let t = Transform {
            translation: Vec3::new(1.0, 2.0, 3.0),
            rotation: Quat::from_euler(glam::EulerRot::XYZ, 0.2, 0.5, -1.0),
            scale: Vec3::new(1.0, 2.0, 0.5),
        };
        let m = Mat4::from_scale_rotation_translation(t.scale, t.rotation, t.translation);
        assert!(t.to_matrix().abs_diff_eq(m, 1e-6));
        assert!(quat_from_matrix(&Mat4::from_quat(t.rotation)).abs_diff_eq(t.rotation, 1e-6));
    }
}
