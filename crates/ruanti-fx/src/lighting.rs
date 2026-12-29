//! Numbers that shaders need besides fog.

use crate::Sky;
use crate::sky::wicked_time_of_day;
use glam::{Mat4, Vec3};
use ruanti_types::{Color, Lighting};

/// Uniforms of exposure, bloom and saturation, computed as in the reference.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightingUniforms {
    /// `luminanceMin`, `luminanceMax`, `exposureCorrection`, `speedDarkBright`,
    /// `speedBrightDark`, `centerWeightPower`, `compensationFactor`.
    pub exposure: [f32; 7],
    pub bloom_intensity: f32,
    pub bloom_strength: f32,
    pub bloom_radius: f32,
    pub saturation: f32,
    pub volumetric_light_strength: f32,
    pub shadow_tint: Color,
}

impl LightingUniforms {
    /// `exposure_compensation` is the player's setting of that name, -1 to 1.
    pub fn new(l: &Lighting, exposure_compensation: f32) -> Self {
        LightingUniforms {
            exposure: [
                2f32.powf(l.luminance_min),
                2f32.powf(l.luminance_max),
                l.exposure_correction,
                l.speed_dark_bright,
                l.speed_bright_dark,
                l.center_weight_power,
                2f32.powf(exposure_compensation.clamp(-1.0, 1.0)),
            ],
            bloom_intensity: l.bloom_intensity.max(0.0),
            bloom_strength: l.bloom_strength_factor.max(0.0),
            bloom_radius: l.bloom_radius.max(0.0),
            saturation: l.saturation,
            volumetric_light_strength: l.volumetric_light_strength,
            shadow_tint: l.shadow_tint,
        }
    }
}

/// `animationTimer` of the shaders that make liquids and leaves wave.
pub fn animation_timer(time_ms: u64) -> f32 {
    (time_ms % 1_000_000) as f32 / 100_000.0
}

/// Where shadows come from (not normalised) and how strong they are.
pub fn shadow_light(sky: &Sky, lighting: &Lighting, time_of_day: f32) -> (Vec3, f32) {
    if lighting.shadow_direction.length_squared() > 0.0 {
        return (lighting.shadow_direction, lighting.shadow_intensity);
    }
    let t = wicked_time_of_day(time_of_day % 1.0);
    let (direction, visible) = if t > 0.25 && t < 0.75 {
        (sky.sun_direction(), sky.sun_visible())
    } else {
        (sky.moon_direction(), sky.moon_visible())
    };
    (direction, if visible { lighting.shadow_intensity } else { 0.0 })
}

/// `sunPositionScreen` and `sunBrightness` (or those of the moon) for volumetric light.
///
/// `view_projection` and `camera_position` belong together: both relative to the camera
/// offset, as in [`CameraFrame`](crate::CameraFrame).
pub fn volumetric_body(
    direction: Vec3,
    visible: bool,
    view_projection: &Mat4,
    camera_position: Vec3,
) -> (Vec3, f32) {
    if !visible {
        return (Vec3::NEG_Z, 0.0);
    }
    let p = view_projection.transform_point3(camera_position + 10_000.0 * direction);
    (p.normalize_or_zero(), (107.143 * direction.y).clamp(0.0, 1.0))
}
