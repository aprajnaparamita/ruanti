//! The layer of block clouds.
//!
//! Vertices are world positions in BS units as of the last rebuild. Add
//! [`Clouds::translation`], which already takes the camera offset into account, to get
//! positions relative to that offset. Draw them after the solid world with alpha blending,
//! depth test, and back faces culled if [`Clouds::is_3d`]. The colour of a pixel is vertex
//! colour times [`Clouds::color`], then mixed with the fog.

use crate::color::ColorF;
use crate::math::rangelim;
use crate::noise::fractal;
use crate::FxVertex;
use glam::{I16Vec2, I16Vec3, IVec2, Vec2, Vec3};
use ruanti_types::{BS, CloudParams, Color};

const CLOUD_SIZE: f32 = 64.0 * BS;

/// The player's own settings, named as in `minetest.conf`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CloudSettings {
    pub enable_3d_clouds: bool,
    pub soft_clouds: bool,
    /// In clouds of 64 nodes. Limited to 8..=25 for 3D and 8..=62 for flat clouds.
    pub cloud_radius: u16,
}

impl Default for CloudSettings {
    fn default() -> Self {
        CloudSettings { enable_3d_clouds: true, soft_clouds: false, cloud_radius: 12 }
    }
}

pub struct Clouds {
    settings: CloudSettings,
    params: CloudParams,
    seed: i32,
    origin: Vec2,
    camera: Vec3,
    camera_inside: bool,
    color: ColorF,

    /// State the mesh was made for, `None` if it has to be made again.
    built: Option<(Vec2, I16Vec2)>,
    vertices: Vec<FxVertex>,
    grid: Vec<bool>,
    revision: u32,
}

impl Clouds {
    pub fn new(settings: CloudSettings, seed: u32) -> Self {
        Clouds {
            settings,
            params: ruanti_sim::defaults::clouds(),
            seed: seed as i32,
            origin: Vec2::ZERO,
            camera: Vec3::ZERO,
            camera_inside: false,
            color: ColorF::WHITE,
            built: None,
            vertices: Vec::new(),
            grid: Vec::new(),
            revision: 0,
        }
    }

    pub fn set_settings(&mut self, settings: CloudSettings) {
        self.settings = settings;
        self.built = None;
    }

    pub fn set_params(&mut self, params: &CloudParams) {
        let shape = |p: &CloudParams| (p.density, p.color_shadow, p.height, p.thickness);
        if shape(params) != shape(&self.params) {
            self.built = None;
        }
        self.params = params.clone();
    }

    pub fn is_3d(&self) -> bool {
        self.settings.enable_3d_clouds && self.params.thickness >= 0.01
    }

    fn radius(&self) -> i16 {
        let max = if self.settings.enable_3d_clouds { 25 } else { 62 };
        self.settings.cloud_radius.clamp(8, max) as i16
    }

    /// Lets the clouds drift. Not called while they are invisible, they stand still then.
    pub fn step(&mut self, dtime: f32) {
        self.origin += dtime * BS * self.params.speed;
    }

    /// `camera` is a world position in BS units. `diffuse` comes from
    /// [`Sky::cloud_color`](crate::Sky::cloud_color).
    pub fn update(&mut self, camera: Vec3, diffuse: ColorF) {
        let ambient = ColorF::from(self.params.color_ambient);
        let bright = ColorF::from(self.params.color_bright);
        let f = |d: f32, b: f32, a: f32| rangelim(d * b, a, 1.0);
        self.color = ColorF::new(
            f(diffuse.r, bright.r, ambient.r),
            f(diffuse.g, bright.g, ambient.g),
            f(diffuse.b, bright.b, ambient.b),
            bright.a,
        );

        self.camera = camera;
        let bottom = self.params.height * BS;
        let top = bottom + self.params.thickness * BS;
        self.camera_inside = self.is_3d() && camera.y >= bottom && camera.y <= top && {
            let cell = |c: f32, o: f32| ((c - o) / CLOUD_SIZE + 0.5).floor() as i32;
            self.is_filled(cell(camera.x, self.origin.x), cell(camera.z, self.origin.y))
        };
    }

    pub fn camera_inside(&self) -> bool {
        self.camera_inside
    }

    /// The factor for all vertex colours.
    pub fn color(&self) -> Color {
        self.color.to_color()
    }

    fn is_filled(&self, x: i32, z: i32) -> bool {
        const SCALE: f32 = CLOUD_SIZE / (BS * 200.0);
        let noise = fractal(x as f32 * SCALE, z as f32 * SCALE, self.seed, 3, 0.5);
        // The sum of three octaves, brought to 0..1.
        noise / 1.75 * 0.5 + 0.5 < self.params.density
    }

    /// Rebuilds the mesh if the clouds or the camera moved far enough. Returns whether the
    /// vertices changed and have to be uploaded again.
    pub fn build_mesh(&mut self) -> bool {
        let center = ((Vec2::new(self.camera.x, self.camera.z) - self.origin) / CLOUD_SIZE).floor();
        let center = I16Vec2::new(center.x as i32 as i16, center.y as i32 as i16);
        if let Some((origin, noise_center)) = self.built
            && origin.distance_squared(self.origin) < (5.0 * BS) * (5.0 * BS)
            && noise_center == center
        {
            return false;
        }
        self.built = Some((self.origin, center));
        self.revision += 1;
        self.rebuild(center.as_ivec2());
        true
    }

    fn rebuild(&mut self, center: IVec2) {
        self.vertices.clear();
        if self.params.density <= 0.0 {
            return;
        }
        let is_3d = self.is_3d();
        let radius = self.radius() as i32;
        let width = radius * 2;
        self.grid.clear();
        for z in -radius..radius {
            for x in -radius..radius {
                self.grid.push(self.is_filled(x + center.x, z + center.y));
            }
        }
        let inside = |x: i32, z: i32| {
            (-radius..radius).contains(&x) && (-radius..radius).contains(&z)
        };
        let index = |x: i32, z: i32| ((z + radius) * width + x + radius) as usize;

        let shadow = ColorF::from(self.params.color_shadow);
        let shade = |by: f32| {
            let f = |c: f32| c * by + (1.0 - by);
            ColorF::new(f(shadow.r), f(shadow.g), f(shadow.b), 1.0).to_color()
        };
        let (top, bottom) = (Color::WHITE, shade(1.0));
        let (side_1, side_2) = if self.settings.soft_clouds {
            ([top, bottom], [top, bottom])
        } else {
            ([shade(0.25); 2], [shade(0.5); 2])
        };

        let world_center = center.as_vec2() * CLOUD_SIZE + self.origin;
        let r = CLOUD_SIZE / 2.0;
        // Flat clouds have their one face at the given height.
        let h = if is_3d { self.params.thickness * BS } else { 0.0 };
        let base = self.params.height * BS;

        // From the outside in, so that nearer clouds blend over farther ones.
        let order = || (-radius..0).chain((0..radius).rev());
        for z in order() {
            for x in order() {
                if !self.grid[index(x, z)] {
                    continue;
                }
                let p = Vec2::new(x as f32, z as f32) * CLOUD_SIZE + world_center;
                let p = Vec3::new(p.x, base, p.y);
                let mut face = |[upper, lower]: [Color; 2], corners: [[f32; 3]; 4]| {
                    let colors = [upper, upper, lower, lower];
                    self.vertices.extend(
                        corners
                            .into_iter()
                            .zip(colors)
                            .map(|(c, color)| FxVertex::new(Vec3::from(c) + p, [0.0; 2], color)),
                    );
                };
                face([top; 2], [[-r, h, -r], [-r, h, r], [r, h, r], [r, h, -r]]);
                if !is_3d {
                    continue;
                }
                let open = |x: i32, z: i32| !(inside(x, z) && self.grid[index(x, z)]);
                if open(x, z - 1) {
                    face(side_1, [[-r, h, -r], [r, h, -r], [r, 0.0, -r], [-r, 0.0, -r]]);
                }
                if open(x + 1, z) {
                    face(side_2, [[r, h, -r], [r, h, r], [r, 0.0, r], [r, 0.0, -r]]);
                }
                if open(x, z + 1) {
                    face(side_1, [[r, h, r], [-r, h, r], [-r, 0.0, r], [r, 0.0, r]]);
                }
                if open(x - 1, z) {
                    face(side_2, [[-r, h, r], [-r, h, -r], [-r, 0.0, -r], [-r, 0.0, r]]);
                }
                face([bottom; 2], [[r, 0.0, r], [-r, 0.0, r], [-r, 0.0, -r], [r, 0.0, -r]]);
            }
        }
    }

    /// Four vertices per face; see [`grow_quad_indices`](crate::grow_quad_indices).
    pub fn vertices(&self) -> &[FxVertex] {
        &self.vertices
    }

    /// Increases with every rebuild.
    pub fn revision(&self) -> u32 {
        self.revision
    }

    /// `camera_offset` is in nodes.
    pub fn translation(&self, camera_offset: I16Vec3) -> Vec3 {
        let moved = self.built.map_or(Vec2::ZERO, |(origin, _)| self.origin - origin);
        Vec3::new(moved.x, 0.0, moved.y) - camera_offset.as_vec3() * BS
    }

    /// Clouds fade out at their own distance: where fog starts and ends for them.
    pub fn fog_range(&self) -> (f32, f32) {
        let radius = CLOUD_SIZE * self.radius() as f32;
        ((radius as f64 * 0.5) as f32, (radius as f64 * 1.2) as f32)
    }
}
