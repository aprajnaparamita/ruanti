//! The item in the player's hand, or the hand itself.
//!
//! It is drawn over the finished world by a camera of its own that stands at the origin and
//! looks along +Z, into a depth that starts anew: the hand is never inside a wall, however
//! close the player stands to it.
use super::assets::Assets;
use super::items::ItemModels;
use super::sky::color_factors;
use super::{DEPTH_ZERO_TO_ONE, FrameInfo};
use crate::gpu::{ModelDraw, ModelFrame, Stage};
use glam::{Mat4, Vec4};
use ruanti_fx::{CameraMode, wield_projection};
use ruanti_game::Game;
use ruanti_types::hud_flags;

/// Draws what the player holds, in first person.
#[derive(Default)]
pub struct WieldView {}

impl WieldView {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds this frame's draw calls of the hand. `show_hud` is the player's own switch for
    /// everything that lies over the world.
    pub fn frame(
        &mut self,
        info: &FrameInfo,
        game: &Game,
        show_hud: bool,
        assets: &mut Assets,
        items: &mut ItemModels,
        out: &mut ModelFrame,
    ) {
        let shown = show_hud
            && game.hud_flags & hud_flags::WIELDITEM != 0
            && game.camera_mode == CameraMode::First;
        if !shown {
            return;
        }
        let Some(model) = items.wielded(game.wield.item(), true, &game.items, &game.nodes, assets)
        else {
            return;
        };
        let world = Mat4::from(game.wield_pose) * Mat4::from_scale(model.scale);
        let clip = DEPTH_ZERO_TO_ONE * wield_projection(info.camera.aspect) * world;
        // The hand is as bright as the place where the player stands. Luanti mixes day and
        // night into this colour before the shader does the same once more, which makes
        // the hand brighter than what is around it.
        let day = ruanti_sim::light::sunlight_color(info.daynight_ratio);
        let light = ruanti_sim::light::final_color_blend(game.hand_light(), day);
        for part in &model.parts {
            out.draws.push(ModelDraw {
                stage: Stage::Hand,
                mesh: part.mesh,
                indices: part.indices.clone(),
                texture: part.texture,
                blend: part.blend,
                cull_back: part.cull_back,
                clip,
                // Only the shading by direction asks, and that goes by how the hand is held.
                world,
                color: color_factors(light),
                uv: Vec4::new(1.0, 1.0, 0.0, 0.0).to_array(),
                shaded: true,
                fog: false,
                depth_bias: part.depth_bias,
                bones: None,
                distance: 0.0,
            });
        }
    }
}
