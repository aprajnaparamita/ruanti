//! State before the server says otherwise.

use glam::{Vec2, Vec3};
use ruanti_types::{
    CloudParams, Color, Inventory, InventoryList, ItemStack, Lighting, MoonParams, Movement,
    SkyColors, SkyParams, StarParams, SunParams, hud_flags,
};

/// Movement constants in nodes.
pub fn movement() -> Movement {
    Movement {
        acceleration_default: 3.0,
        acceleration_air: 2.0,
        acceleration_fast: 10.0,
        speed_walk: 4.0,
        speed_crouch: 1.35,
        speed_fast: 20.0,
        speed_climb: 2.0,
        speed_jump: 6.5,
        liquid_fluidity: 1.0,
        liquid_fluidity_smooth: 0.5,
        liquid_sink: 10.0,
        gravity: 9.81,
    }
}

pub fn sky_colors() -> SkyColors {
    SkyColors {
        day_sky: Color::argb(255, 97, 181, 245),
        day_horizon: Color::argb(255, 144, 211, 246),
        dawn_sky: Color::argb(255, 180, 186, 250),
        dawn_horizon: Color::argb(255, 186, 193, 240),
        night_sky: Color::argb(255, 0, 107, 255),
        night_horizon: Color::argb(255, 64, 144, 255),
        indoors: Color::argb(255, 100, 100, 100),
    }
}

pub fn sky() -> SkyParams {
    SkyParams {
        bgcolor: Color::WHITE,
        kind: "regular".into(),
        textures: Vec::new(),
        clouds: true,
        colors: sky_colors(),
        fog_sun_tint: Color::argb(255, 244, 125, 29),
        fog_moon_tint: Color::argb(255, 128, 153, 204),
        fog_tint_type: "default".into(),
        body_orbit_tilt: None,
        fog_distance: -1,
        fog_start: -1.0,
        // Only used when its alpha is not zero.
        fog_color: Color::TRANSPARENT,
        auto_dim_skybox: true,
    }
}

pub fn sun() -> SunParams {
    SunParams {
        visible: true,
        texture: "sun.png".into(),
        tonemap: "sun_tonemap.png".into(),
        sunrise: "sunrisebg.png".into(),
        sunrise_visible: true,
        scale: 1.0,
    }
}

pub fn moon() -> MoonParams {
    MoonParams {
        visible: true,
        texture: "moon.png".into(),
        tonemap: "moon_tonemap.png".into(),
        scale: 1.0,
    }
}

pub fn stars() -> StarParams {
    StarParams {
        visible: true,
        count: 1000,
        color: Color::argb(105, 235, 235, 255),
        scale: 1.0,
        day_opacity: 0.0,
        seed: 0,
    }
}

pub fn clouds() -> CloudParams {
    CloudParams {
        density: 0.4,
        color_bright: Color::argb(229, 240, 240, 255),
        color_ambient: Color::BLACK,
        color_shadow: Color::argb(255, 204, 204, 204),
        height: 120.0,
        thickness: 16.0,
        speed: Vec2::new(0.0, -2.0),
    }
}

pub fn lighting() -> Lighting {
    Lighting {
        shadow_intensity: 0.0,
        saturation: 1.0,
        luminance_min: -3.0,
        luminance_max: -3.0,
        exposure_correction: 0.0,
        speed_dark_bright: 1000.0,
        speed_bright_dark: 1000.0,
        center_weight_power: 1.0,
        volumetric_light_strength: 0.0,
        shadow_tint: Color::BLACK,
        bloom_intensity: 0.05,
        bloom_strength_factor: 1.0,
        bloom_radius: 1.0,
        shadow_direction: Vec3::ZERO,
    }
}

/// Every built-in HUD part is shown.
pub const HUD_FLAGS: u32 = hud_flags::HOTBAR
    | hud_flags::HEALTHBAR
    | hud_flags::CROSSHAIR
    | hud_flags::WIELDITEM
    | hud_flags::BREATHBAR
    | hud_flags::MINIMAP
    | hud_flags::MINIMAP_RADAR
    | hud_flags::BASIC_DEBUG
    | hud_flags::CHAT;
pub const HOTBAR_ITEM_COUNT: i32 = 8;
pub const PLAYER_MAX_HP: u16 = 20;
pub const PLAYER_MAX_BREATH: u16 = 10;

/// The player inventory before the first inventory packet.
pub fn player_inventory() -> Inventory {
    let list = |name: &str, size: usize, width: u32| InventoryList {
        name: name.into(),
        width,
        items: vec![ItemStack::default(); size],
    };
    Inventory {
        lists: vec![
            list("main", 32, 0),
            list("craft", 9, 3),
            list("craftpreview", 1, 0),
            list("craftresult", 1, 0),
        ],
    }
}
