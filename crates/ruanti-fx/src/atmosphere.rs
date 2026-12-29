//! Sky, clouds and fog of a frame, in the order they depend on each other.

use crate::brightness::{BrightnessProbe, ProbeInput};
use crate::clouds::{CloudSettings, Clouds};
use crate::color::mix_rounded;
use crate::sky::{Sky, SkyInput, SkySettings};
use crate::Rng;
use glam::Vec3;
use ruanti_sim::light::{LightCurve, smooth_time_of_day};
use ruanti_sim::map::Map;
use ruanti_types::{BS, Color, NodeDefs};

/// Distance that stands for "no fog".
pub const FOG_RANGE_ALL: f32 = 100_000.0 * BS;

/// Linear fog by distance from the camera, in BS units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fog {
    pub color: Color,
    pub start: f32,
    pub end: f32,
}

impl Fog {
    /// The uniforms `fogDistance` and `fogShadingParameter` of the reference shaders:
    /// `clarity = clamp(shading - shading * length(eye) / distance, 0, 1)` is how much of a
    /// pixel's own colour is left.
    pub fn uniforms(&self) -> [f32; 2] {
        let shading = if self.end > 0.0 { 1.0 / (1.0 - self.start / self.end) } else { 0.0 };
        [self.end, shading]
    }
}

pub struct AtmosphereInput<'a> {
    pub map: &'a Map,
    pub defs: &'a NodeDefs,
    pub curve: &'a LightCurve,
    pub dtime: f32,
    /// 0 to 1, as the server's clock says; smoothed here.
    pub time_of_day: f32,
    pub daynight_ratio: u32,
    /// World position in BS units and direction (a unit vector) of the camera itself.
    pub camera_position: Vec3,
    pub camera_direction: Vec3,
    /// Degrees, of the player.
    pub yaw: f32,
    pub pitch: f32,
    /// Third person, looking at the player's face.
    pub front_view: bool,
    /// Visible distance in nodes, see [`CameraFrame::view_range`](crate::CameraFrame).
    pub view_range: f32,
    pub unlimited_range: bool,
    /// The player's `enable_fog` setting.
    pub fog_enabled: bool,
    /// Whether that setting also counts when the server sets a fog distance: the privilege
    /// `debug`.
    pub may_disable_fog: bool,
    /// Flying through solid nodes: the sky is then as bright as outside.
    pub noclip_fly: bool,
}

/// What to draw the frame with. The meshes are in [`Atmosphere::sky`] and
/// [`Atmosphere::clouds`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AtmosphereFrame {
    /// The frame is cleared to this.
    pub clear_color: Color,
    pub fog: Fog,
    /// Fog of the clouds, `None` when they are not to be drawn.
    pub cloud_fog: Option<Fog>,
    /// Whether the cloud vertices have to be uploaded again.
    pub clouds_changed: bool,
    /// Visible distance in BS units, already shortened by the server or by a cloud. Blocks
    /// beyond need no drawing.
    pub range: f32,
    pub sunlight_seen: bool,
    /// Smoothed time of day, 0 to 1.
    pub time_of_day: f32,
}

pub struct Atmosphere {
    pub sky: Sky,
    pub clouds: Clouds,
    probe: BrightnessProbe,
    time_of_day: f32,
}

impl Atmosphere {
    pub fn new(sky: SkySettings, clouds: CloudSettings, rng: &mut Rng) -> Self {
        Atmosphere {
            sky: Sky::new(sky, rng),
            clouds: Clouds::new(clouds, rng.next_u32()),
            probe: BrightnessProbe::new(rng),
            time_of_day: 0.0,
        }
    }

    /// Advances everything by one frame and rebuilds the meshes that changed.
    pub fn update(&mut self, input: &AtmosphereInput) -> AtmosphereFrame {
        let sky = &mut self.sky;
        let limited = sky.fog_distance() >= 0;
        let mut range = if limited {
            input.view_range.min(sky.fog_distance() as f32) * BS
        } else if input.unlimited_range {
            FOG_RANGE_ALL
        } else {
            input.view_range * BS
        };
        let fog_enabled = if limited && !input.may_disable_fog { true } else { input.fog_enabled };

        let time_brightness = input.curve.decode_f(input.daynight_ratio as f32 / 1000.0);
        let (direct_brightness, sunlight_seen) = if !sky.auto_dim() || input.noclip_fly {
            (time_brightness, true)
        } else {
            let probe = ProbeInput {
                map: input.map,
                defs: input.defs,
                curve: input.curve,
                daynight_ratio: input.daynight_ratio,
                position: input.camera_position,
                direction: input.camera_direction,
                max_distance: (range as f64 * 1.2).min(60.0 * BS as f64) as f32,
            };
            let old = (sky.brightness() as f64 * 255.5) as i32;
            let (b, seen) = self.probe.measure(&probe, old);
            ((b as f64 / 255.0) as f32, seen)
        };

        self.time_of_day = smooth_time_of_day(self.time_of_day, input.time_of_day);
        sky.update(&SkyInput {
            time_of_day: self.time_of_day,
            time_brightness,
            direct_brightness,
            sunlight_seen,
            front_view: input.front_view,
            yaw: input.yaw,
            pitch: input.pitch,
        });

        let mut draw_clouds = sky.clouds_visible();
        if draw_clouds {
            let clouds = &mut self.clouds;
            clouds.step(input.dtime);
            clouds.update(input.camera_position, sky.cloud_color());
            if clouds.camera_inside() && fog_enabled {
                let color = clouds.color();
                let dark = mix_rounded(color, Color::BLACK, 0.9);
                sky.enter_cloud(dark, color);
                range = (range * 0.5).min(32.0 * BS);
                draw_clouds = false;
            }
        }
        sky.build_mesh();
        let clouds_changed = draw_clouds && self.clouds.build_mesh();

        let color = sky.fog_color();
        let (start, end) = if fog_enabled {
            (range * sky.fog_start(), range)
        } else {
            (FOG_RANGE_ALL, FOG_RANGE_ALL + 100.0 * BS)
        };
        let fog = Fog { color, start, end };
        let cloud_fog = draw_clouds.then(|| {
            if start >= FOG_RANGE_ALL {
                return fog;
            }
            let (start, end) = self.clouds.fog_range();
            Fog { color, start, end }
        });
        AtmosphereFrame {
            clear_color: sky.sky_color(),
            fog,
            cloud_fog,
            clouds_changed,
            range,
            sunlight_seen,
            time_of_day: self.time_of_day,
        }
    }
}
