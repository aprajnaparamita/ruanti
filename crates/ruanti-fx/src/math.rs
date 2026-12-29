use glam::{Mat3, Vec3};
use ruanti_sim::math::normalized;

pub(crate) fn round32(x: f32) -> i32 {
    (x + 0.5).floor() as i32
}

/// Clamp that lets NaN pass instead of panicking.
pub(crate) fn rangelim(v: f32, min: f32, max: f32) -> f32 {
    if v < min {
        min
    } else if v > max {
        max
    } else {
        v
    }
}

pub(crate) fn ease_curve(t: f32) -> f32 {
    t * t * t * (t * (6.0 * t - 15.0) + 10.0)
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(a.y * b.z - a.z * b.y, a.z * b.x - a.x * b.z, a.x * b.y - a.y * b.x)
}

fn dot(a: Vec3, b: Vec3) -> f32 {
    a.x * b.x + a.y * b.y + a.z * b.z
}

/// Rotation that turns the Y axis into the direction `to`.
pub(crate) fn rotation_from_up(to: Vec3) -> Mat3 {
    let f = Vec3::Y;
    let t = normalized(to);
    let vs = cross(t, f);
    let v = normalized(vs);
    let ca = dot(f, t);
    let mut vt = v * (1.0 - ca);
    let diagonal = Vec3::new(vt.x * v.x + ca, vt.y * v.y + ca, vt.z * v.z + ca);
    vt.x *= v.y;
    vt.z *= v.x;
    vt.y *= v.z;
    Mat3::from_cols(
        Vec3::new(diagonal.x, vt.x - vs.z, vt.z + vs.y),
        Vec3::new(vt.x + vs.z, diagonal.y, vt.y - vs.x),
        Vec3::new(vt.z - vs.y, vt.y + vs.x, diagonal.z),
    )
}

pub(crate) fn rotate(m: &Mat3, v: Vec3) -> Vec3 {
    m.x_axis * v.x + m.y_axis * v.y + m.z_axis * v.z
}
