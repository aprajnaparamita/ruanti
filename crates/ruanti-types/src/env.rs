//! Sky, light, HUD and movement state set by the server.
//! Defaults that depend on more than a constant live in `ruanti-sim`.
use crate::{Color, wire_enum};
use glam::{Vec2, Vec3};

#[derive(Clone, Debug, PartialEq)]
pub struct SkyColors {
    pub day_sky: Color,
    pub day_horizon: Color,
    pub dawn_sky: Color,
    pub dawn_horizon: Color,
    pub night_sky: Color,
    pub night_horizon: Color,
    pub indoors: Color,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SkyParams {
    pub bgcolor: Color,
    /// `regular`, `skybox` or `plain`.
    pub kind: String,
    pub textures: Vec<String>,
    pub clouds: bool,
    pub colors: SkyColors,
    pub fog_sun_tint: Color,
    pub fog_moon_tint: Color,
    pub fog_tint_type: String,
    pub body_orbit_tilt: Option<f32>,
    pub fog_distance: i16,
    pub fog_start: f32,
    pub fog_color: Color,
    pub auto_dim_skybox: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SunParams {
    pub visible: bool,
    pub texture: String,
    pub tonemap: String,
    pub sunrise: String,
    pub sunrise_visible: bool,
    pub scale: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MoonParams {
    pub visible: bool,
    pub texture: String,
    pub tonemap: String,
    pub scale: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StarParams {
    pub visible: bool,
    pub count: u32,
    pub color: Color,
    pub scale: f32,
    pub day_opacity: f32,
    pub seed: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CloudParams {
    pub density: f32,
    pub color_bright: Color,
    pub color_ambient: Color,
    pub color_shadow: Color,
    pub height: f32,
    pub thickness: f32,
    pub speed: Vec2,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lighting {
    pub shadow_intensity: f32,
    pub saturation: f32,
    pub luminance_min: f32,
    pub luminance_max: f32,
    pub exposure_correction: f32,
    pub speed_dark_bright: f32,
    pub speed_bright_dark: f32,
    pub center_weight_power: f32,
    pub volumetric_light_strength: f32,
    pub shadow_tint: Color,
    pub bloom_intensity: f32,
    pub bloom_strength_factor: f32,
    pub bloom_radius: f32,
    /// Zero means "not set".
    pub shadow_direction: Vec3,
}

/// Server-wide movement constants, in nodes (not BS).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Movement {
    pub acceleration_default: f32,
    pub acceleration_air: f32,
    pub acceleration_fast: f32,
    pub speed_walk: f32,
    pub speed_crouch: f32,
    pub speed_fast: f32,
    pub speed_climb: f32,
    pub speed_jump: f32,
    pub liquid_fluidity: f32,
    pub liquid_fluidity_smooth: f32,
    pub liquid_sink: f32,
    pub gravity: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhysicsOverride {
    pub speed: f32,
    pub jump: f32,
    pub gravity: f32,
    pub sneak: bool,
    pub sneak_glitch: bool,
    pub new_move: bool,
    pub speed_climb: f32,
    pub speed_crouch: f32,
    pub liquid_fluidity: f32,
    pub liquid_fluidity_smooth: f32,
    pub liquid_sink: f32,
    pub acceleration_default: f32,
    pub acceleration_air: f32,
    pub speed_fast: f32,
    pub acceleration_fast: f32,
    pub speed_walk: f32,
}

impl Default for PhysicsOverride {
    fn default() -> Self {
        PhysicsOverride {
            speed: 1.0,
            jump: 1.0,
            gravity: 1.0,
            sneak: true,
            sneak_glitch: false,
            new_move: true,
            speed_climb: 1.0,
            speed_crouch: 1.0,
            liquid_fluidity: 1.0,
            liquid_fluidity_smooth: 1.0,
            liquid_sink: 1.0,
            acceleration_default: 1.0,
            acceleration_air: 1.0,
            speed_fast: 1.0,
            acceleration_fast: 1.0,
            speed_walk: 1.0,
        }
    }
}

wire_enum! {
    pub enum HudKind {
        Image = 0, Text = 1, Statbar = 2, Inventory = 3, Waypoint = 4, ImageWaypoint = 5,
        Compass = 6, Minimap = 7, Hotbar = 8,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HudElement {
    pub kind: HudKind,
    pub pos: Vec2,
    pub name: String,
    pub scale: Vec2,
    pub text: String,
    pub number: u32,
    pub item: u32,
    pub dir: u32,
    pub align: Vec2,
    pub offset: Vec2,
    pub world_pos: Vec3,
    pub size: Vec2,
    pub z_index: i16,
    pub text2: String,
    pub style: u32,
    pub hideable: bool,
}

pub mod hud_flags {
    pub const HOTBAR: u32 = 1 << 0;
    pub const HEALTHBAR: u32 = 1 << 1;
    pub const CROSSHAIR: u32 = 1 << 2;
    pub const WIELDITEM: u32 = 1 << 3;
    pub const BREATHBAR: u32 = 1 << 4;
    pub const MINIMAP: u32 = 1 << 5;
    pub const MINIMAP_RADAR: u32 = 1 << 6;
    pub const BASIC_DEBUG: u32 = 1 << 7;
    pub const CHAT: u32 = 1 << 8;
}
