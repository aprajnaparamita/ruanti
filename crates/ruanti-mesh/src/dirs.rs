//! Direction tables and rotations.
use glam::{IVec3, Vec3};

const fn v(x: i32, y: i32, z: i32) -> IVec3 {
    IVec3::new(x, y, z)
}

/// Faces in tile order: +Y, -Y, +X, -X, +Z, -Z.
pub(crate) const FACE_DIRS: [IVec3; 6] = [
    v(0, 1, 0),
    v(0, -1, 0),
    v(1, 0, 0),
    v(-1, 0, 0),
    v(0, 0, 1),
    v(0, 0, -1),
];

/// Neighbours in Luanti's `g_26dirs` order; the first six are `g_6dirs`.
pub(crate) const DIRS_18: [IVec3; 18] = [
    v(0, 0, 1),
    v(0, 1, 0),
    v(1, 0, 0),
    v(0, 0, -1),
    v(0, -1, 0),
    v(-1, 0, 0),
    v(-1, 1, 0),
    v(1, 1, 0),
    v(0, 1, 1),
    v(0, 1, -1),
    v(-1, 0, 1),
    v(1, 0, 1),
    v(-1, 0, -1),
    v(1, 0, -1),
    v(-1, -1, 0),
    v(1, -1, 0),
    v(0, -1, 1),
    v(0, -1, -1),
];

/// Order of the connected node box bits: top, bottom, front, left, back, right.
pub(crate) const CONNECTION_DIRS: [IVec3; 6] = [
    v(0, 1, 0),
    v(0, -1, 0),
    v(0, 0, -1),
    v(-1, 0, 0),
    v(0, 0, 1),
    v(1, 0, 0),
];

pub(crate) const WALLMOUNTED_TO_FACEDIR: [u8; 8] = [20, 0, 17, 15, 8, 6, 21, 1];

/// Values of a wallmounted param2.
pub(crate) mod wall {
    pub const YP: u8 = 0;
    pub const YN: u8 = 1;
    pub const XP: u8 = 2;
    pub const XN: u8 = 3;
    pub const ZP: u8 = 4;
    pub const ZN: u8 = 5;
    /// Ceiling, turned by 90 degrees.
    pub const S1: u8 = 6;
    /// Floor, turned by 90 degrees.
    pub const S2: u8 = 7;
}

/// A rotation by some degrees, in double precision like Irrlicht's `rotate**By`.
#[derive(Clone, Copy)]
pub(crate) struct Rot {
    cos: f64,
    sin: f64,
}

impl Rot {
    pub fn deg(degrees: f64) -> Self {
        let (sin, cos) = (degrees * (std::f64::consts::PI / 180.0)).sin_cos();
        Rot { cos, sin }
    }
    fn turn(self, a: f32, b: f32) -> (f32, f32) {
        let (a, b) = (a as f64, b as f64);
        (
            (a * self.cos - b * self.sin) as f32,
            (a * self.sin + b * self.cos) as f32,
        )
    }
    pub fn xz(self, p: &mut Vec3) {
        (p.x, p.z) = self.turn(p.x, p.z);
    }
    pub fn xy(self, p: &mut Vec3) {
        (p.x, p.y) = self.turn(p.x, p.y);
    }
    pub fn yz(self, p: &mut Vec3) {
        (p.y, p.z) = self.turn(p.y, p.z);
    }
}

/// Which two axes a mesh rotation turns.
#[derive(Clone, Copy)]
pub(crate) enum Plane {
    Xy,
    Xz,
    Yz,
}

/// A chain of single-precision rotations, as Luanti applies them to whole meshes.
#[derive(Clone, Copy, Default)]
pub(crate) struct MeshRot {
    steps: [Option<(Plane, f32, f32)>; 2],
}

impl MeshRot {
    pub fn then(mut self, plane: Plane, degrees: f32) -> Self {
        let r = (degrees as f64 * (std::f64::consts::PI / 180.0)) as f32;
        let slot = self.steps.iter().position(Option::is_none).unwrap_or(1);
        self.steps[slot] = Some((plane, r.cos(), r.sin()));
        self
    }
    pub fn facedir(facedir: u8) -> Self {
        let mut r = MeshRot::default();
        r = match facedir & 3 {
            1 => r.then(Plane::Xz, -90.0),
            2 => r.then(Plane::Xz, 180.0),
            3 => r.then(Plane::Xz, 90.0),
            _ => r,
        };
        match facedir >> 2 {
            1 => r.then(Plane::Yz, 90.0),
            2 => r.then(Plane::Yz, -90.0),
            3 => r.then(Plane::Xy, -90.0),
            4 => r.then(Plane::Xy, 90.0),
            5 => r.then(Plane::Xy, -180.0),
            _ => r,
        }
    }
    pub fn apply(&self, mut p: Vec3) -> Vec3 {
        for &(plane, c, s) in self.steps.iter().flatten() {
            let (u, v) = match plane {
                Plane::Xy => (&mut p.x, &mut p.y),
                Plane::Xz => (&mut p.x, &mut p.z),
                Plane::Yz => (&mut p.y, &mut p.z),
            };
            (*u, *v) = (c * *u - s * *v, s * *u + c * *v);
        }
        p
    }
}

/// `(tile, quarter turns)` for each facedir and each face in [`FACE_DIRS`] order.
pub(crate) const FACEDIR_TILES: [[(u8, u8); 6]; 24] = {
    // Luanti's table, whose columns are +X, +Y, +Z, -Z, -Y, -X.
    const T: [[(u8, u8); 6]; 24] = [
        [(2, 0), (0, 0), (4, 0), (5, 0), (1, 0), (3, 0)],
        [(4, 0), (0, 3), (3, 0), (2, 0), (1, 1), (5, 0)],
        [(3, 0), (0, 2), (5, 0), (4, 0), (1, 2), (2, 0)],
        [(5, 0), (0, 1), (2, 0), (3, 0), (1, 3), (4, 0)],
        [(2, 3), (5, 0), (0, 2), (1, 0), (4, 2), (3, 1)],
        [(4, 3), (2, 0), (0, 1), (1, 1), (3, 2), (5, 1)],
        [(3, 3), (4, 0), (0, 0), (1, 2), (5, 2), (2, 1)],
        [(5, 3), (3, 0), (0, 3), (1, 3), (2, 2), (4, 1)],
        [(2, 1), (4, 2), (1, 2), (0, 0), (5, 0), (3, 3)],
        [(4, 1), (3, 2), (1, 3), (0, 3), (2, 0), (5, 3)],
        [(3, 1), (5, 2), (1, 0), (0, 2), (4, 0), (2, 3)],
        [(5, 1), (2, 2), (1, 1), (0, 1), (3, 0), (4, 3)],
        [(0, 3), (3, 3), (4, 1), (5, 3), (2, 3), (1, 3)],
        [(0, 2), (5, 3), (3, 1), (2, 3), (4, 3), (1, 0)],
        [(0, 1), (2, 3), (5, 1), (4, 3), (3, 3), (1, 1)],
        [(0, 0), (4, 3), (2, 1), (3, 3), (5, 3), (1, 2)],
        [(1, 1), (2, 1), (4, 3), (5, 1), (3, 1), (0, 1)],
        [(1, 2), (4, 1), (3, 3), (2, 1), (5, 1), (0, 0)],
        [(1, 3), (3, 1), (5, 3), (4, 1), (2, 1), (0, 3)],
        [(1, 0), (5, 1), (2, 3), (3, 1), (4, 1), (0, 2)],
        [(3, 2), (1, 2), (4, 2), (5, 2), (0, 2), (2, 2)],
        [(5, 2), (1, 3), (3, 2), (2, 2), (0, 1), (4, 2)],
        [(2, 2), (1, 0), (5, 2), (4, 2), (0, 0), (3, 2)],
        [(4, 2), (1, 1), (2, 2), (3, 2), (0, 3), (5, 2)],
    ];
    let mut out = [[(0, 0); 6]; 24];
    let mut i = 0;
    while i < 24 {
        let t = T[i];
        out[i] = [t[1], t[4], t[0], t[5], t[2], t[3]];
        i += 1;
    }
    out
};
