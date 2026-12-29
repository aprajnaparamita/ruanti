//! Colours laid over the whole picture.

use crate::math::round32;
use glam::Vec3;
use ruanti_mesh::NodeVisuals;
use ruanti_sim::map::Map;
use ruanti_sim::math::float_to_int;
use ruanti_sim::player::HurtEffect;
use ruanti_types::{BS, Color, NodeDefs};

#[derive(Clone, Copy)]
pub struct PostEffectInput<'a> {
    pub map: &'a Map,
    pub defs: &'a NodeDefs,
    pub visuals: &'a NodeVisuals,
    /// World position of the camera in BS units.
    pub camera_position: Vec3,
    /// Light at the player with day and night already mixed, as it is on the wielded item:
    /// `final_color_blend` of the light at the player's head.
    pub light: Color,
    pub first_person: bool,
    /// The player may fly through nodes and does.
    pub noclip: bool,
}

/// What the node around the camera does to the picture, such as the blue of water. Drawn
/// after the world and before the wielded item, alpha blended.
pub fn post_effect_color(input: &PostEffectInput) -> Option<Color> {
    let content = input.map.node(float_to_int(input.camera_position, BS)).content;
    let def = input.defs.get(content);
    let mut color = def.post_effect_color;
    if def.post_effect_color_shaded {
        let f = |c: u8, light: u8| {
            round32((c as u32 * light as u32) as f32 / 255.0).clamp(0, 255) as u8
        };
        let l = input.light;
        color =
            Color::argb(color.a(), f(color.r(), l.r()), f(color.g(), l.g()), f(color.b(), l.b()));
    }
    // Nobody shall look out of a wall.
    if input.visuals.get(content).solidness == 2 && input.first_person && !input.noclip {
        color = Color::BLACK;
    }
    (color.a() != 0).then_some(color)
}

/// The red flash when the player is hurt. Drawn over everything.
pub fn damage_flash_color(hurt: &HurtEffect) -> Option<Color> {
    let alpha = hurt.flash_alpha();
    (alpha > 0).then(|| Color::argb(alpha, 180, 0, 0))
}
