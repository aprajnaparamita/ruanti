//! Luanti's space and Bevy's space, and the only place that converts between them.
//!
//! Luanti is left-handed: X east, Y up, Z north, and one node is [`BS`] units wide with its
//! centre on the integer position. Bevy is right-handed with one unit per node. The conversion
//! is `bevy = (x, y, -z) / BS`.
//!
//! Mirroring one axis turns every triangle around, so what is clockwise in Luanti's data is
//! still clockwise on screen: meshes are drawn with clockwise front faces instead of having
//! their indices rewritten.
use glam::{IVec3, Mat4, Vec3};
pub use ruanti_types::BS;

/// Front faces of meshes in Luanti's space are clockwise, and stay so after the conversion.
pub const FRONT_FACE_CLOCKWISE: bool = true;

/// A point in BS units to Bevy units.
pub fn bs_to_bevy(p: Vec3) -> Vec3 {
    Vec3::new(p.x, p.y, -p.z) / BS
}

/// A point in Bevy units to BS units.
pub fn bevy_to_bs(p: Vec3) -> Vec3 {
    Vec3::new(p.x, p.y, -p.z) * BS
}

/// A direction or normal; the length is kept.
pub fn dir_to_bevy(d: Vec3) -> Vec3 {
    Vec3::new(d.x, d.y, -d.z)
}

/// A direction or normal from Bevy's space; the length is kept.
pub fn dir_to_bs(d: Vec3) -> Vec3 {
    Vec3::new(d.x, d.y, -d.z)
}

/// Centre of a node in Bevy units.
pub fn node_to_bevy(p: IVec3) -> Vec3 {
    Vec3::new(p.x as f32, p.y as f32, -(p.z as f32))
}

/// The node that contains a point in BS units (Luanti's `floatToInt`).
pub fn bs_to_node(p: Vec3) -> IVec3 {
    (p / BS).round().as_ivec3()
}

/// Centre of a node in BS units (Luanti's `intToFloat`).
pub fn node_to_bs(p: IVec3) -> Vec3 {
    p.as_vec3() * BS
}

/// The matrix that takes mesh data in BS units, placed at `origin` (BS units), to Bevy's space.
/// Use it as the model matrix of anything that is stored in Luanti's space.
pub fn bs_model_matrix(origin: Vec3) -> Mat4 {
    Mat4::from_translation(bs_to_bevy(origin)) * Mat4::from_scale(Vec3::new(1.0, 1.0, -1.0) / BS)
}

/// Rotates like Irrlicht's `rotateXZBy`: counter-clockwise seen from above in Luanti's space.
pub fn rotate_xz(v: Vec3, degrees: f32) -> Vec3 {
    let (s, c) = degrees.to_radians().sin_cos();
    Vec3::new(v.x * c - v.z * s, v.y, v.x * s + v.z * c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let p = Vec3::new(12.5, -30.0, 47.0);
        assert_eq!(bs_to_bevy(p), Vec3::new(1.25, -3.0, -4.7));
        assert!((bevy_to_bs(bs_to_bevy(p)) - p).length() < 1e-4);
        assert_eq!(dir_to_bs(dir_to_bevy(Vec3::Z)), Vec3::Z);
    }

    #[test]
    fn nodes() {
        assert_eq!(bs_to_node(Vec3::new(4.9, -5.1, 14.9)), IVec3::new(0, -1, 1));
        assert_eq!(node_to_bs(IVec3::new(1, 2, 3)), Vec3::new(10.0, 20.0, 30.0));
        assert_eq!(node_to_bevy(IVec3::new(1, 2, 3)), Vec3::new(1.0, 2.0, -3.0));
    }

    #[test]
    fn model_matrix_matches_point_conversion() {
        let origin = Vec3::new(640.0, -160.0, 1280.0);
        let p = Vec3::new(15.0, 25.0, 35.0);
        let m = bs_model_matrix(origin);
        assert!((m.transform_point3(p) - bs_to_bevy(origin + p)).length() < 1e-4);
    }

    #[test]
    fn mirrored_triangles_keep_their_screen_winding() {
        // A clockwise triangle seen from -Z in Luanti's space (the camera looks along +Z).
        let tri = [Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 1.0, 5.0), Vec3::new(1.0, 0.0, 5.0)];
        // Bevy's camera then looks along -Z; screen x is world x and screen y is world y in both.
        let b = tri.map(bs_to_bevy);
        let cross = |t: [Vec3; 3]| (t[1] - t[0]).truncate().perp_dot((t[2] - t[0]).truncate());
        assert!(cross(tri) < 0.0, "clockwise on screen in Luanti");
        assert!(cross(b) < 0.0, "still clockwise on screen in Bevy");
    }

    #[test]
    fn rotate_xz_is_irrlichts() {
        // Luanti: yaw 90 looks towards -X.
        let d = rotate_xz(Vec3::Z, 90.0);
        assert!((d - Vec3::NEG_X).length() < 1e-6);
    }
}
