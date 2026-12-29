//! Sky colours over the day, the skybox, stars, sun, moon and their glow.
//!
//! All positions are camera-relative directions in a cube of about 1 around the eye: draw
//! them at any distance between the near and far plane, before everything else, without depth
//! test, depth write or culling, and without fog.

use crate::color::{ColorF, dim, mix_truncated};
use crate::math::{ease_curve, rangelim, rotate, rotation_from_up};
use crate::{FxVertex, Rng};
use glam::{Mat3, Vec3};
use ruanti_sim::defaults;
use ruanti_sim::math::{rotate_xy, rotate_xz, rotate_yz, wrap_degrees_0_360};
use ruanti_types::{Color, MoonParams, SkyParams, StarParams, SunParams};
use std::f64::consts::PI;
use std::ops::Range;

/// What the sky asks about textures. Call the setters again when more media have arrived.
pub trait SkyMedia {
    /// Whether an image file of this exact name exists.
    fn is_known(&self, file: &str) -> bool;
    /// The first row of pixels of that file. Tonemaps are 512 pixels wide.
    fn first_row(&self, file: &str) -> Option<Vec<Color>>;
}

/// The player's own settings, named as in `minetest.conf`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkySettings {
    pub directional_colored_fog: bool,
    /// Fraction of the visible distance at which fog starts, unless the server sets it.
    pub fog_start: f32,
    /// `shadow_sky_body_orbit_tilt`, -60 to 60 degrees.
    pub body_orbit_tilt: f32,
}

impl Default for SkySettings {
    fn default() -> Self {
        SkySettings { directional_colored_fog: true, fog_start: 0.4, body_orbit_tilt: 0.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkyInput {
    /// 0 to 1, midnight at 0.
    pub time_of_day: f32,
    /// Brightness of sunlight at this time, 0 to 1.
    pub time_brightness: f32,
    /// Brightness of what is visible around the camera, 0 to 1.
    pub direct_brightness: f32,
    pub sunlight_seen: bool,
    /// Third person, looking at the player's face.
    pub front_view: bool,
    /// Degrees.
    pub yaw: f32,
    pub pitch: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SkyMaterial {
    /// No texture, alpha blended.
    Color,
    /// One side of the skybox, opaque, linear filter, clamped. The index is the one into
    /// `SkyParams::textures`: top, bottom, left, right, front, back.
    Skybox(u8),
    /// Alpha blended, linear filter, clamped.
    Sunrise,
    /// Alpha blended, nearest filter, clamped.
    Sun,
    /// Like the sun.
    Moon,
    /// Draw [`Sky::star_vertices`] with [`Sky::star_rotation`] and [`Sky::star_color`].
    Stars,
}

/// Consecutive quads of one material. Layers are drawn in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkyLayer {
    pub material: SkyMaterial,
    /// Into [`Sky::vertices`]; for stars into [`Sky::star_vertices`].
    pub quads: Range<u32>,
}

/// Warps the time of day so that days look longer than nights.
pub fn wicked_time_of_day(time_of_day: f32) -> f32 {
    let wn = 0.415f32 / 2.0;
    if time_of_day > wn && time_of_day < 1.0 - wn {
        (time_of_day - wn) / (1.0 - wn * 2.0) * 0.5 + 0.25
    } else if time_of_day < 0.5 {
        time_of_day / wn * 0.25
    } else {
        1.0 - ((1.0 - time_of_day) / wn * 0.25)
    }
}

const STAR_LIMIT: u16 = 0x4000;

pub struct Sky {
    settings: SkySettings,

    // What the server set.
    visible: bool,
    fallback_background: Color,
    clouds_enabled: bool,
    default_tint: bool,
    params: SkyParams,
    tilt: f32,
    fog_start: f32,
    sun: SunParams,
    moon: MoonParams,
    stars: StarParams,
    sun_textured: bool,
    moon_textured: bool,
    sun_tonemap: Option<Vec<Color>>,
    moon_tonemap: Option<Vec<Color>>,

    // What changes over time.
    first_update: bool,
    time_of_day: f32,
    time_brightness: f32,
    sunlight_seen: bool,
    brightness: f32,
    cloud_brightness: f32,
    clouds_visible: bool,
    in_clouds: bool,
    background_bright: ColorF,
    sky_bright: ColorF,
    cloud_bright: ColorF,
    background: Color,
    sky: Color,
    cloud_color: ColorF,

    vertices: Vec<FxVertex>,
    layers: Vec<SkyLayer>,
    star_seed: u64,
    star_vertices: Vec<FxVertex>,
    star_revision: u32,
}

impl Sky {
    /// `rng` decides where stars are when the server does not.
    pub fn new(settings: SkySettings, rng: &mut Rng) -> Self {
        let seed = (rng.next_u32() as u64) << 32 | rng.next_u32() as u64;
        let mut sky = Sky {
            settings,
            visible: true,
            fallback_background: Color::WHITE,
            clouds_enabled: true,
            default_tint: true,
            params: defaults::sky(),
            tilt: rangelim(settings.body_orbit_tilt, -60.0, 60.0),
            fog_start: rangelim(settings.fog_start, 0.0, 0.99),
            sun: defaults::sun(),
            moon: defaults::moon(),
            stars: defaults::stars(),
            sun_textured: false,
            moon_textured: false,
            sun_tonemap: None,
            moon_tonemap: None,
            first_update: true,
            time_of_day: 0.0,
            time_brightness: 0.0,
            sunlight_seen: false,
            brightness: 0.5,
            cloud_brightness: 0.5,
            clouds_visible: false,
            in_clouds: true,
            background_bright: ColorF::WHITE,
            sky_bright: ColorF::WHITE,
            cloud_bright: ColorF::WHITE,
            background: Color::TRANSPARENT,
            sky: Color::TRANSPARENT,
            cloud_color: ColorF::new(0.0, 0.0, 0.0, 1.0),
            vertices: Vec::new(),
            layers: Vec::new(),
            star_seed: seed,
            star_vertices: Vec::new(),
            star_revision: 0,
        };
        sky.rebuild_stars();
        sky
    }

    pub fn set_sky(&mut self, params: &SkyParams) {
        self.clouds_enabled = params.clouds;
        let mut kept = params.clone();
        kept.textures.clear();
        if params.kind == "regular" {
            self.visible = true;
            self.default_tint = params.fog_tint_type != "custom";
        } else {
            self.visible = false;
            self.fallback_background = params.bgcolor;
            // Colours of the gradient come back when a regular sky does, with its own values.
            kept.colors = self.params.colors.clone();
            if params.kind == "skybox" && params.textures.len() == 6 {
                kept.textures = params.textures.clone();
                self.default_tint = params.fog_tint_type != "custom";
            } else {
                kept.fog_sun_tint = params.bgcolor;
                kept.fog_moon_tint = params.bgcolor;
                self.default_tint = false;
            }
        }
        if let Some(tilt) = params.body_orbit_tilt {
            self.tilt = rangelim(tilt, -90.0, 90.0);
        }
        let start =
            if params.fog_start >= 0.0 { params.fog_start } else { self.settings.fog_start };
        self.fog_start = rangelim(start, 0.0, 0.99);
        self.params = kept;
    }

    /// Servers with a protocol before 39 only say whether sun, moon and stars are shown at all.
    pub fn set_legacy_bodies(&mut self, visible: bool, media: &impl SkyMedia) {
        self.set_sun(&SunParams { visible, sunrise_visible: visible, ..defaults::sun() }, media);
        self.set_moon(&MoonParams { visible, ..defaults::moon() }, media);
        self.set_stars(&StarParams { visible, ..defaults::stars() });
    }

    pub fn set_sun(&mut self, params: &SunParams, media: &impl SkyMedia) {
        self.sun_textured = is_textured(&params.texture, "sun.png", media);
        self.sun_tonemap = tonemap(&params.tonemap, media);
        self.sun = params.clone();
    }

    pub fn set_moon(&mut self, params: &MoonParams, media: &impl SkyMedia) {
        self.moon_textured = is_textured(&params.texture, "moon.png", media);
        self.moon_tonemap = tonemap(&params.tonemap, media);
        self.moon = params.clone();
    }

    pub fn set_stars(&mut self, params: &StarParams) {
        let before = (self.stars.count as u16, self.stars.scale, self.stars.seed);
        self.stars = params.clone();
        if before != (params.count as u16, params.scale, params.seed) {
            self.rebuild_stars();
        }
    }

    fn rebuild_stars(&mut self) {
        let count = (self.stars.count as u16).min(STAR_LIMIT);
        let mut rng = Rng::new(if self.stars.seed == 0 { self.star_seed } else { self.stars.seed });
        let d = ((0.006f64 / 2.0) * self.stars.scale as f64) as f32;
        let corners = [
            Vec3::new(-d, 1.0, -d),
            Vec3::new(d, 1.0, -d),
            Vec3::new(d, 1.0, d),
            Vec3::new(-d, 1.0, d),
        ];
        self.star_vertices.clear();
        self.star_vertices.reserve(count as usize * 4);
        for _ in 0..count {
            let mut axis = || rng.range(-10000, 10000) as f32;
            let to = Vec3::new(axis(), axis(), axis());
            let turn = rotation_from_up(to);
            self.star_vertices
                .extend(corners.map(|c| FxVertex::new(rotate(&turn, c), [0.0; 2], Color::WHITE)));
        }
        self.star_revision += 1;
    }

    /// How much sunset and sunrise colour the horizon.
    fn horizon_blend(&self) -> f32 {
        if !self.sunlight_seen {
            return 0.0;
        }
        let t = self.time_of_day;
        let x = (if t >= 0.5 { (1.0 - t) * 2.0 } else { t * 2.0 }) as f64;
        let blend = if x <= 0.3 {
            0.0
        } else if x <= 0.4 {
            (x - 0.3) * 10.0
        } else if x <= 0.5 {
            (0.5 - x) * 10.0
        } else {
            0.0
        };
        blend as f32
    }

    /// Advances colours by one frame. Smoothing counts frames, not time, like the reference.
    pub fn update(&mut self, input: &SkyInput) {
        // The very first frame should not fade in.
        let rounds = if std::mem::take(&mut self.first_update) { 100 } else { 1 };
        for _ in 0..rounds {
            self.step(input);
        }
    }

    fn step(&mut self, input: &SkyInput) {
        let SkyInput { time_brightness, direct_brightness, sunlight_seen, .. } = *input;
        self.time_of_day = input.time_of_day;
        self.time_brightness = time_brightness;
        self.sunlight_seen = sunlight_seen;
        self.in_clouds = false;

        let ease = |old: f32, new: f32, keep: f64, take: f64| {
            (old as f64 * keep + new as f64 * take) as f32
        };
        let mut keep_cloud = 0.95f32;
        self.brightness = if sunlight_seen {
            if (time_brightness - self.brightness).abs() < 0.2 {
                ease(self.brightness, time_brightness, 0.95, 0.05)
            } else {
                keep_cloud = 0.0;
                ease(self.brightness, time_brightness, 0.80, 0.20)
            }
        } else if direct_brightness < self.brightness {
            ease(self.brightness, direct_brightness, 0.95, 0.05)
        } else {
            ease(self.brightness, direct_brightness, 0.98, 0.02)
        };

        let colors = &self.params.colors;
        let is_dawn = time_brightness as f64 >= 0.20 && (time_brightness as f64) < 0.35;
        let white = ColorF::WHITE;
        // Red goes above 1 on purpose.
        let dawn_cloud = ColorF::new(255.0 / 240.0, 223.0 / 240.0, 191.0 / 255.0, 1.0);
        let (background, sky, cloud) = if !sunlight_seen {
            (colors.indoors, colors.indoors, white)
        } else if is_dawn {
            (colors.dawn_horizon, colors.dawn_sky, dawn_cloud)
        } else if time_brightness < 0.13 {
            (colors.night_horizon, colors.night_sky, white)
        } else {
            (colors.day_horizon, colors.day_sky, white)
        };
        const KEEP: f32 = 0.98;
        self.background_bright = self.background_bright.blend(background.into(), KEEP);
        self.sky_bright = self.sky_bright.blend(sky.into(), KEEP);
        self.cloud_bright = self.cloud_bright.blend(cloud, KEEP);
        self.clouds_visible = sunlight_seen;

        self.background = dim(self.background_bright.to_color(), self.brightness);
        self.sky = dim(self.sky_bright.to_color(), self.brightness);

        let directional = self.settings.directional_colored_fog;
        let blend = self.horizon_blend();
        let mut point = Color::WHITE;
        if directional {
            if blend != 0.0 {
                point = self.horizon_glow(input);
            }
            self.background = mix_truncated(self.background, point, blend * 0.5);
            self.sky = mix_truncated(self.sky, point, blend * 0.25);
        }

        let cloud_brightness = if !sunlight_seen {
            direct_brightness
        } else if directional {
            let b = (blend * 0.15 + time_brightness).min(1.0);
            // The same minimum at night as without directional colours.
            if time_brightness < 0.5 { b.max(time_brightness * 1.3) } else { b }
        } else if time_brightness < 0.7 {
            time_brightness * 1.3
        } else {
            time_brightness
        };
        self.cloud_brightness = ((self.cloud_brightness * keep_cloud) as f64
            + cloud_brightness as f64 * (1.0 - keep_cloud as f64))
            as f32;
        let (c, b) = (self.cloud_bright, self.cloud_brightness);
        self.cloud_color = ColorF::new(c.r * b, c.g * b, c.b * b, 1.0);
        if directional {
            self.cloud_color = ColorF::from(point).blend(self.cloud_color, blend * 0.25);
        }
    }

    /// Colour of the horizon in the direction of view while the sun or moon rises or sets.
    fn horizon_glow(&self, input: &SkyInput) -> Color {
        let yaw = if input.front_view { -input.yaw } else { input.yaw };
        let mut toward = wrap_degrees_0_360(yaw + 90.0);
        if toward > 180.0 {
            toward = 360.0 - toward;
        }
        toward /= 180.0;
        // Bound the angle in which the transition happens.
        toward = ((1.0 - toward as f64 * 1.375).clamp(0.0, 1.0 / 1.375) * 1.375) as f32;
        // Mix both when looking up or down, otherwise turning looks weird.
        let level = (((90.0 - input.pitch.abs()) / 90.0) as f64 * 1.5).min(1.0);
        toward = (toward as f64 + (0.5 - toward as f64) * (1.0 - level)) as f32;
        if self.time_of_day > 0.5 {
            toward = 1.0 - toward;
        }

        let tb = self.time_brightness as f64;
        let light = (tb as f32 * 3.0).clamp(0.2, 1.0);
        let channels = |c: Color| {
            let f = |v: u8| light * v as f32 / 255.0;
            ColorF::new(f(c.r()), f(c.g()), f(c.b()), 1.0)
        };
        let sun = if !self.default_tint {
            self.params.fog_sun_tint.into()
        } else if let Some(map) = &self.sun_tonemap {
            channels(self.tonemap_color(map))
        } else {
            let light = light as f64;
            let b = (light * (0.25 + (tb.clamp(0.25, 0.75) - 0.25) * 2.0 * 0.75)) as f32;
            let g = light * (b as f64 * 0.375 + (tb.clamp(0.05, 0.15) - 0.05) * 10.0 * 0.625);
            ColorF::new(light as f32, g as f32, b, 1.0)
        };
        let moon = if !self.default_tint {
            let c = self.params.fog_moon_tint;
            let f = |v: u8| (v as f32 / 255.0) * light;
            ColorF::new(f(c.r()), f(c.g()), f(c.b()), 1.0)
        } else if let Some(map) = &self.moon_tonemap {
            channels(self.tonemap_color(map))
        } else {
            let f = |v: f64| (v * light as f64) as f32;
            ColorF::new(f(0.5), f(0.6), f(0.8), 1.0)
        };
        mix_truncated(moon.to_color(), sun.to_color(), toward)
    }

    fn tonemap_color(&self, row: &[Color]) -> Color {
        let offset = (1.0 - ((self.time_of_day as f64 - 0.5) * PI as f32 as f64).sin().abs()) * 511.0;
        let c = row.get(offset as f32 as usize).copied().unwrap_or(Color::TRANSPARENT);
        c.with_alpha(255)
    }

    // --- results ---

    /// Fill the frame with this before drawing. Also the fog colour unless the server set one.
    pub fn background_color(&self) -> Color {
        if self.visible { self.background } else { self.fallback_background }
    }
    pub fn sky_color(&self) -> Color {
        if self.visible { self.sky } else { self.fallback_background }
    }
    pub fn fog_color(&self) -> Color {
        if self.params.fog_color.a() > 0 { self.params.fog_color } else { self.background_color() }
    }
    /// Smoothed brightness of the surroundings, 0 to 1.
    pub fn brightness(&self) -> f32 {
        self.brightness
    }
    pub fn cloud_color(&self) -> ColorF {
        self.cloud_color
    }
    pub fn clouds_visible(&self) -> bool {
        self.clouds_visible && self.clouds_enabled
    }
    /// Greatest visible distance in nodes set by the server, negative if unset.
    pub fn fog_distance(&self) -> i16 {
        self.params.fog_distance
    }
    pub fn fog_start(&self) -> f32 {
        self.fog_start
    }
    pub fn auto_dim(&self) -> bool {
        self.params.auto_dim_skybox
    }
    pub fn sun_visible(&self) -> bool {
        self.sun.visible
    }
    pub fn moon_visible(&self) -> bool {
        self.moon.visible
    }
    /// Unit vector towards the sun.
    pub fn sun_direction(&self) -> Vec3 {
        self.body_direction(90.0)
    }
    pub fn moon_direction(&self) -> Vec3 {
        self.body_direction(270.0)
    }
    fn body_direction(&self, horizon: f64) -> Vec3 {
        let day = wicked_time_of_day(self.time_of_day) * 360.0 - 90.0;
        place(Vec3::NEG_Z, horizon, day, self.tilt)
    }

    /// Replaces the gradient while the camera is inside a cloud. Lasts until the next update.
    pub(crate) fn enter_cloud(&mut self, background: Color, sky: Color) {
        self.background = background;
        self.sky = sky;
        self.in_clouds = true;
    }

    /// Name of the texture a material needs, `None` for untextured ones.
    pub fn texture(&self, material: SkyMaterial) -> Option<&str> {
        match material {
            SkyMaterial::Skybox(side) => self.params.textures.get(side as usize).map(|t| &**t),
            SkyMaterial::Sunrise if self.sun.sunrise.is_empty() => Some("sunrisebg.png"),
            SkyMaterial::Sunrise => Some(&self.sun.sunrise),
            SkyMaterial::Sun => Some(&self.sun.texture),
            SkyMaterial::Moon => Some(&self.moon.texture),
            SkyMaterial::Color | SkyMaterial::Stars => None,
        }
    }

    /// Four vertices per star; only changes when [`Sky::star_revision`] does.
    pub fn star_vertices(&self) -> &[FxVertex] {
        &self.star_vertices
    }
    pub fn star_revision(&self) -> u32 {
        self.star_revision
    }
    /// Turns [`Sky::star_vertices`] into camera-relative directions.
    pub fn star_rotation(&self) -> Mat3 {
        let day = 2.0 * PI * (wicked_time_of_day(self.time_of_day) - 0.25) as f64;
        Mat3::from_rotation_x((self.tilt as f64 * PI / 180.0) as f32)
            * Mat3::from_rotation_z(day as f32)
    }
    /// Colour of all stars, alpha blended. `None` when they cannot be seen.
    pub fn star_color(&self) -> Option<Color> {
        let t = wicked_time_of_day(self.time_of_day);
        let t = if t < 0.5 { t } else { 1.0 - t };
        let day_opacity = rangelim(self.stars.day_opacity, 0.0, 1.0);
        let mut color = ColorF::from(self.stars.color);
        color.a *= rangelim((0.25 - t.abs()) * 20.0, day_opacity, 1.0);
        (color.a > 0.0).then(|| color.to_color())
    }

    pub fn vertices(&self) -> &[FxVertex] {
        &self.vertices
    }
    /// Empty when nothing but the background colour is to be seen.
    pub fn layers(&self) -> &[SkyLayer] {
        &self.layers
    }

    /// Rebuilds [`Sky::vertices`] and [`Sky::layers`] for the current state. At most 27 quads.
    pub fn build_mesh(&mut self) {
        self.vertices.clear();
        self.layers.clear();
        if !self.sunlight_seen || self.in_clouds {
            return;
        }
        let time = wicked_time_of_day(self.time_of_day);
        let quad = |x: [f32; 2], y: [f32; 2], z: f32, low: Color, high: Color| {
            [
                FxVertex::new(Vec3::new(x[0], y[0], z), [1.0, 1.0], low),
                FxVertex::new(Vec3::new(x[1], y[0], z), [0.0, 1.0], low),
                FxVertex::new(Vec3::new(x[1], y[1], z), [0.0, 0.0], high),
                FxVertex::new(Vec3::new(x[0], y[1], z), [1.0, 0.0], high),
            ]
        };
        let turned = |mut q: [FxVertex; 4], f: &dyn Fn(Vec3) -> Vec3| {
            for v in &mut q {
                v.pos = f(v.position()).to_array();
            }
            q
        };
        const WHITE: Color = Color::WHITE;
        // South, east, west, north.
        const SIDES: [f64; 4] = [0.0, 90.0, -90.0, -180.0];

        if self.params.textures.len() == 6 {
            // A little further out than sun, moon and stars.
            const D: f32 = 1.05;
            let side = quad([-D, D], [-D, D], -D, WHITE, WHITE);
            let turns: [(f64, f64); 6] =
                [(90.0, 90.0), (-90.0, 90.0), (0.0, 90.0), (0.0, -90.0), (0.0, 0.0), (0.0, 180.0)];
            for (i, (yz, xz)) in turns.into_iter().enumerate() {
                let q = turned(side, &|v| rotate_xz(rotate_yz(v, yz), xz));
                self.push(SkyMaterial::Skybox(i as u8), q);
            }
        }
        if self.visible {
            for side in SIDES {
                let q = quad([-1.0, 1.0], [-0.02, 0.45], -1.0, self.background, self.sky);
                self.push(SkyMaterial::Color, turned(q, &|v| rotate_xz(v, side)));
            }
        }
        if self.stars.visible && !self.star_vertices.is_empty() && self.star_color().is_some() {
            let quads = 0..self.star_vertices.len() as u32 / 4;
            self.layers.push(SkyLayer { material: SkyMaterial::Stars, quads });
        }
        if self.sun.sunrise_visible {
            let (mid, side) = if time < 0.5 { (0.25, 90.0) } else { (0.75, -90.0) };
            let a = ease_curve((1.0 - (time - mid).abs() * 35.0).clamp(0.0, 1.0));
            let y = (-(1.0 - a as f64) * 0.22) as f32 as f64;
            let rows = [(-0.05 + y) as f32, (0.2 + y) as f32];
            let q = quad([-1.0, 1.0], rows, -1.0, WHITE, WHITE);
            self.push(SkyMaterial::Sunrise, turned(q, &|v| rotate_xz(v, side)));
        }

        let day = time * 360.0 - 90.0;
        let mut bodies = Vec::with_capacity(8);
        if self.sun.visible {
            const SIZE: f32 = 0.07;
            let scale = self.sun.scale;
            let tilt = self.tilt;
            let mut body = |material, d: f32, color| {
                let q = quad([-d, d], [-d, d], -1.0, color, color);
                bodies.push((material, turned(q, &|v| place(v, 90.0, day, tilt))));
            };
            if self.sun_textured {
                let d = (SIZE as f64 * 1.7) as f32 * scale;
                let color = self.sun_tonemap.as_ref().map_or(WHITE, |m| self.tonemap_color(m));
                body(SkyMaterial::Sun, d, color);
            } else {
                let g = (0.85 + self.time_brightness as f64 * 0.5).clamp(0.3, 1.0) as f32;
                let color = ColorF::new(1.0, g, self.brightness.max(0.0), 1.0).to_color();
                body(SkyMaterial::Color, SIZE * 1.7 * scale, color.with_alpha(12));
                body(SkyMaterial::Color, SIZE * 1.2 * scale, color.with_alpha(38));
                body(SkyMaterial::Color, SIZE * scale, color);
                body(SkyMaterial::Color, SIZE * 0.7 * scale, WHITE);
            }
        }
        if self.moon.visible {
            const SIZE: f32 = 0.04;
            let scale = self.moon.scale;
            let tilt = self.tilt;
            let mut body = |material, a: f32, b: f32, color| {
                let q = quad([a, b], [a, b], -1.0, color, color);
                bodies.push((material, turned(q, &|v| place(v, -90.0, day, tilt))));
            };
            if self.moon_textured {
                let d = (SIZE as f64 * 1.9) as f32 * scale;
                // The moon is only tinted when the sun is, and invisible if it then has no tonemap.
                let color = match (&self.sun_tonemap, &self.moon_tonemap) {
                    (None, _) => WHITE,
                    (Some(_), Some(m)) => self.tonemap_color(m),
                    (Some(_), None) => Color::TRANSPARENT,
                };
                body(SkyMaterial::Moon, -d, d, color);
            } else {
                let color = ColorF::new(0.50, 0.57, 0.65, 1.0).to_color();
                let bright = ColorF::new(0.85, 0.875, 0.9, 1.0).to_color();
                let d = SIZE * scale;
                body(SkyMaterial::Color, -SIZE * 1.9 * scale, SIZE * 1.9 * scale, color.with_alpha(12));
                body(SkyMaterial::Color, -SIZE * 1.3 * scale, SIZE * 1.3 * scale, color.with_alpha(38));
                body(SkyMaterial::Color, -d, d, color);
                body(SkyMaterial::Color, -d, SIZE * 0.6 * scale, bright);
            }
        }

        for (material, q) in bodies {
            self.push(material, q);
        }

        if self.visible {
            // Hides what is below the horizon.
            let c = self.background;
            for side in SIDES {
                let q = quad([-1.0, 1.0], [-1.0, -0.02], -1.0, c, c);
                self.push(SkyMaterial::Color, turned(q, &|v| rotate_xz(v, side)));
            }
            let mut q = quad([-1.0, 1.0], [-1.0, -1.0], -1.0, c, c);
            q[2].pos[2] = 1.0;
            q[3].pos[2] = 1.0;
            self.push(SkyMaterial::Color, q);
        }
    }

    fn push(&mut self, material: SkyMaterial, quad: [FxVertex; 4]) {
        let at = self.vertices.len() as u32 / 4;
        self.vertices.extend(quad);
        match self.layers.last_mut() {
            Some(l) if l.material == material => l.quads.end = at + 1,
            _ => self.layers.push(SkyLayer { material, quads: at..at + 1 }),
        }
    }
}

/// Moves something that lies in the south to where the sun or moon is.
fn place(v: Vec3, horizon: f64, day: f32, tilt: f32) -> Vec3 {
    rotate_yz(rotate_xy(rotate_xz(v, horizon), day as f64), tilt as f64)
}

fn is_textured(name: &str, default: &str, media: &impl SkyMedia) -> bool {
    // The usual names stand for "no texture" unless a texture pack has them.
    if name == default { media.is_known(name) } else { !name.is_empty() }
}

fn tonemap(name: &str, media: &impl SkyMedia) -> Option<Vec<Color>> {
    if media.is_known(name) { media.first_row(name) } else { None }
}
