//! The planes at the edges of the picture.
use super::{CullCamera, world_sphere};
use glam::{I16Vec3, Vec3};

/// The four side planes Luanti culls with, and the test (`Camera::getFrustumCuller`).
///
/// There is no near or far plane: distance is limited by the viewing range.
#[derive(Clone, Copy, Debug)]
pub struct Frustum {
    /// The position of the camera, where the planes meet.
    apex: Vec3,
    /// Unit normals that point out of the picture: left, right, bottom, top.
    normals: [Vec3; 4],
}

impl Frustum {
    pub fn new(camera: &CullCamera) -> Self {
        // The axes of Irrlicht's view matrix.
        let forward = camera.direction.normalize_or_zero();
        let mut up = camera.up.normalize_or_zero();
        if (forward.dot(up).abs() - 1.0).abs() <= 1e-6 {
            // A camera that looks along its up vector could be turned any way. This is the way
            // that `CCameraSceneNode::updateMatrices` picks.
            up.x += 0.5;
        }
        let right = up.cross(forward).normalize_or_zero();
        let up = forward.cross(right);
        // Clip space ends where the coordinate across the picture, scaled by the projection,
        // equals the depth. `inward` points from the edge to the middle of the picture.
        let side = |inward: Vec3, fov: f32| {
            let scale = (fov * 0.5).tan().recip();
            -(forward + inward * scale).normalize_or_zero()
        };
        Frustum {
            apex: camera.position,
            normals: [
                side(right, camera.fov_x),
                side(-right, camera.fov_x),
                side(up, camera.fov_y),
                side(-up, camera.fov_y),
            ],
        }
    }

    /// True when a sphere (centre in world BS units) is entirely outside.
    pub fn culls(&self, center: Vec3, radius: f32) -> bool {
        let from_camera = center - self.apex;
        self.normals.iter().any(|normal| normal.dot(from_camera) > radius)
    }

    #[cfg(test)]
    pub(super) fn normals(&self) -> [Vec3; 4] {
        self.normals
    }

    /// The test `ClientMap::renderMap` does in every frame for each block of the draw list. `mesh`
    /// is the bounding sphere of [`super::BlockInfo`].
    pub fn culls_mesh(&self, block: I16Vec3, mesh: (Vec3, f32)) -> bool {
        let (center, radius) = world_sphere(block.as_ivec3(), mesh);
        self.culls(center, radius)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::{FRAC_PI_2, PI};

    fn camera(direction: Vec3) -> CullCamera {
        CullCamera {
            position: Vec3::new(1000.0, 200.0, -300.0),
            direction,
            up: Vec3::Y,
            fov_x: FRAC_PI_2,
            fov_y: FRAC_PI_2,
        }
    }

    #[test]
    fn square_view() {
        let camera = camera(Vec3::Z);
        let frustum = Frustum::new(&camera);
        let culls = |x, y, z, r| frustum.culls(camera.position + Vec3::new(x, y, z), r);
        // 90 degrees wide: the edge is where |x| = z. One unit beyond is 1 / sqrt(2) from it.
        for (x, y) in [(-101.0, 0.0), (101.0, 0.0), (0.0, -101.0), (0.0, 101.0)] {
            assert!(culls(x, y, 100.0, 0.70));
            assert!(!culls(x, y, 100.0, 0.71));
            assert!(!culls(x * 0.98, y * 0.98, 100.0, 0.0));
        }
        // No near and no far plane, but nothing behind the camera.
        assert!(!culls(0.0, 0.0, 0.01, 0.0));
        assert!(!culls(0.0, 0.0, 1e6, 0.0));
        assert!(culls(0.0, 0.0, -100.0, 70.7));
        assert!(!culls(0.0, 0.0, -100.0, 70.8));
    }

    #[test]
    fn wide_view_is_wider_than_high() {
        let mut camera = camera(Vec3::X);
        camera.fov_x = 2.0 * 2f32.atan();
        let frustum = Frustum::new(&camera);
        let culls = |x, y, z| frustum.culls(camera.position + Vec3::new(x, y, z), 0.0);
        assert!(!culls(100.0, 99.0, 199.0) && !culls(100.0, -99.0, -199.0));
        assert!(culls(100.0, 101.0, 0.0) && culls(100.0, 0.0, 201.0) && culls(100.0, 0.0, -201.0));
    }

    #[test]
    fn meshes_are_placed_by_block() {
        let camera = camera(Vec3::Z);
        let frustum = Frustum::new(&camera);
        // Centre at (-385, 75, 235): 1385 to the left and 535 ahead, 601 outside the left edge.
        let (block, center) = (I16Vec3::new(-3, 0, 1), Vec3::new(95.0, 75.0, 75.0));
        assert!(frustum.culls_mesh(block, (center, 601.0)));
        assert!(!frustum.culls_mesh(block, (center, 601.1)));
    }

    #[test]
    fn unusual_cameras_give_usable_planes() {
        let down = Frustum::new(&camera(Vec3::NEG_Y));
        assert!(!down.culls(Vec3::new(1000.0, 0.0, -300.0), 0.0));
        assert!(down.culls(Vec3::new(1000.0, 400.0, -300.0), 0.0));
        // Nothing left to turn the picture by: only what is behind the camera goes.
        let sideways = CullCamera { up: Vec3::X, ..camera(Vec3::X) };
        assert!(!Frustum::new(&sideways).culls(Vec3::new(1100.0, 9e3, 9e3), 0.0));
        for (fov, direction) in [(0.0, Vec3::Z), (PI, Vec3::Z), (1e-30, Vec3::Z), (1.0, Vec3::ZERO)]
        {
            let odd = CullCamera { fov_x: fov, fov_y: fov, ..camera(direction) };
            let frustum = Frustum::new(&odd);
            assert!(frustum.normals.iter().all(|n| n.is_finite()));
            assert!(!frustum.culls(odd.position + direction * 100.0, 1.0));
        }
    }
}
