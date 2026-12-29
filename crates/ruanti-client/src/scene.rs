//! What the frame looks like apart from meshes: camera, sky colour, fog, light, time.
//!
//! The game fills in an [`Environment`] and a camera; [`frame_params`] turns them into the
//! numbers the shaders get, with Luanti's formulas.
use crate::camera::CameraState;
use crate::gpu::{FrameParams, WHITE_IMAGE};
use crate::texarray::TextureFilter;
use glam::Vec3;
use ruanti_types::{BS, Color};

/// Luanti's `FOG_RANGE_ALL`: where fog is when there is none.
const FOG_RANGE_ALL: f32 = 100_000.0 * BS;

/// The crack on the node that is being dug.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crack {
    /// Which frame of the crack texture, from 0.
    pub level: u32,
    /// Frames in the crack texture, stacked vertically.
    pub frames: u32,
    /// The 2D image that holds the texture.
    pub image: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Environment {
    /// What shows where nothing is drawn.
    pub sky_color: Color,
    pub fog_color: Color,
    pub fog_enabled: bool,
    /// Where fog is complete, in nodes: Luanti's `wanted_range`, unless the sky asks for less.
    pub fog_range: f32,
    /// Share of the fog range that is clear (the setting `fog_start`, or the sky's).
    pub fog_start: f32,
    /// Where fog begins and where it is complete, in BS units, when that was worked out
    /// elsewhere. It replaces the three fields above.
    pub fog_limits: Option<(f32, f32)>,
    /// Colour of sunlight, each part 0 to 1: `ruanti_mesh::sunlight_color` of the
    /// day/night ratio.
    pub day_light: Vec3,
    /// Seconds since the game started; drives animated tiles and waving.
    pub time: f64,
    pub crack: Option<Crack>,
    pub waving_water: bool,
    pub waving_leaves: bool,
    pub waving_plants: bool,
    /// The settings `water_wave_height`, `water_wave_length` and `water_wave_speed`.
    pub wave_height: f32,
    pub wave_length: f32,
    pub wave_speed: f32,
    pub filter: TextureFilter,
    /// The server's `saturation`: 1 leaves colours as they are.
    pub saturation: f32,
}

impl Default for Environment {
    fn default() -> Self {
        Environment {
            sky_color: Color::argb(255, 140, 186, 250),
            fog_color: Color::argb(255, 140, 186, 250),
            fog_enabled: true,
            fog_range: 190.0,
            fog_start: 0.4,
            fog_limits: None,
            day_light: Vec3::ONE,
            time: 0.0,
            crack: None,
            waving_water: false,
            waving_leaves: false,
            waving_plants: false,
            wave_height: 1.0,
            wave_length: 20.0,
            wave_speed: 5.0,
            filter: TextureFilter::default(),
            saturation: 1.0,
        }
    }
}

fn rgba(color: Color) -> [f32; 4] {
    let part = |shift: u32| ((color.0 >> shift) & 0xff) as f32 / 255.0;
    [part(16), part(8), part(0), part(24)]
}

/// Everything the renderer needs to know about this frame.
pub fn frame_params(camera: &CameraState, env: &Environment) -> FrameParams {
    // `Game::drawScene` and `FogShaderUniformSetter`.
    let (fog_start, fog_end) = if let Some(limits) = env.fog_limits {
        limits
    } else if env.fog_enabled {
        let range = env.fog_range * BS;
        (range * env.fog_start.clamp(0.0, 0.99), range)
    } else {
        (FOG_RANGE_ALL, FOG_RANGE_ALL + 100.0 * BS)
    };
    let fog_shading = if fog_end > 0.0 { 1.0 / (1.0 - fog_start / fog_end) } else { 0.0 };
    // Luanti's animation timer counts from 0 to 10 in 1000 seconds and starts again.
    let millis = (env.time * 1000.0) as u64;
    let animation_timer = (millis % 1_000_000) as f32 / 100_000.0;
    let (crack_level, crack_frames, crack_image) = match env.crack {
        Some(crack) => (crack.level as f32, crack.frames.max(1) as f32, crack.image),
        None => (-1.0, 1.0, WHITE_IMAGE),
    };
    let [r, g, b, _] = rgba(env.sky_color);
    FrameParams {
        view_proj: camera.view_proj(),
        eye: camera.eye(),
        camera_offset: camera.offset.as_ivec3(),
        clear_color: [r, g, b, 1.0],
        fog_color: rgba(env.fog_color),
        fog_distance: fog_end,
        fog_shading,
        day_light: env.day_light,
        animation_timer,
        // Kept small so that single precision is enough for the frame of an animation; a
        // day is longer than any animation's period by far.
        animation_time: (env.time % 86_400.0) as f32,
        crack_level,
        crack_frames,
        crack_image,
        waving: [env.waving_water, env.waving_leaves, env.waving_plants],
        wave: [env.wave_height, env.wave_length, env.wave_speed],
        filter: env.filter,
        saturation: env.saturation,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::CameraInput;

    #[test]
    fn fog_and_timers_are_luantis() {
        let camera = CameraState::compute(&CameraInput::default(), |_| false);
        let mut env = Environment { time: 123.456, ..Default::default() };
        let p = frame_params(&camera, &env);
        assert_eq!(p.fog_distance, 1900.0);
        assert!((p.fog_shading - 1.0 / 0.6).abs() < 1e-6);
        assert!((p.animation_timer - 1.23456).abs() < 1e-6);
        assert_eq!(p.crack_level, -1.0);
        assert_eq!(p.clear_color, [140.0 / 255.0, 186.0 / 255.0, 250.0 / 255.0, 1.0]);

        // Without fog everything nearer than a million units is clear.
        env.fog_enabled = false;
        let p = frame_params(&camera, &env);
        let clarity = |distance: f32| {
            (p.fog_shading - p.fog_shading * distance / p.fog_distance).clamp(0.0, 1.0)
        };
        assert_eq!(clarity(50_000.0), 1.0);
        assert_eq!(p.fog_distance, 1_001_000.0);

        // The timer starts again after 1000 seconds.
        env.time = 1000.5;
        assert!((frame_params(&camera, &env).animation_timer - 0.005).abs() < 1e-5);
        env.crack = Some(Crack { level: 3, frames: 5, image: 7 });
        let p = frame_params(&camera, &env);
        assert_eq!((p.crack_level, p.crack_frames, p.crack_image), (3.0, 5.0, 7));
    }
}
