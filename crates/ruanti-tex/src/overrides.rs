//! `override.txt` of a texture pack (`texture_override.cpp`).

use crate::text::atoi_clamped;

/// Bits of [`TextureOverride::target`].
pub mod override_target {
    pub const TOP: u32 = 1 << 0;
    pub const BOTTOM: u32 = 1 << 1;
    pub const LEFT: u32 = 1 << 2;
    pub const RIGHT: u32 = 1 << 3;
    pub const FRONT: u32 = 1 << 4;
    pub const BACK: u32 = 1 << 5;
    pub const INVENTORY: u32 = 1 << 6;
    pub const WIELD: u32 = 1 << 7;
    pub const SPECIAL_1: u32 = 1 << 8;
    pub const SPECIAL_2: u32 = 1 << 9;
    pub const SPECIAL_3: u32 = 1 << 10;
    pub const SPECIAL_4: u32 = 1 << 11;
    pub const SPECIAL_5: u32 = 1 << 12;
    pub const SPECIAL_6: u32 = 1 << 13;
    pub const OVERLAY_TOP: u32 = 1 << 14;
    pub const OVERLAY_BOTTOM: u32 = 1 << 15;
    pub const OVERLAY_RIGHT: u32 = 1 << 16;
    pub const OVERLAY_LEFT: u32 = 1 << 17;
    pub const OVERLAY_FRONT: u32 = 1 << 18;
    pub const OVERLAY_BACK: u32 = 1 << 19;

    pub const SIDES: u32 = LEFT | RIGHT | FRONT | BACK;
    pub const ALL_FACES: u32 = TOP | BOTTOM | SIDES;
    pub const ALL_SPECIAL: u32 =
        SPECIAL_1 | SPECIAL_2 | SPECIAL_3 | SPECIAL_4 | SPECIAL_5 | SPECIAL_6;
    pub const OVERLAY_SIDES: u32 = OVERLAY_LEFT | OVERLAY_RIGHT | OVERLAY_FRONT | OVERLAY_BACK;
    pub const OVERLAY_ALL: u32 = OVERLAY_TOP | OVERLAY_BOTTOM | OVERLAY_SIDES;
    pub const NODE_TARGETS: u32 = ALL_FACES | ALL_SPECIAL | OVERLAY_ALL;
    pub const ITEM_TARGETS: u32 = INVENTORY | WIELD;
}

fn target_bits(name: &str) -> Option<u32> {
    use override_target::*;
    Some(match name {
        "top" => TOP,
        "bottom" => BOTTOM,
        "left" => LEFT,
        "right" => RIGHT,
        "front" => FRONT,
        "back" => BACK,
        "inventory" => INVENTORY,
        "wield" => WIELD,
        "special1" => SPECIAL_1,
        "special2" => SPECIAL_2,
        "special3" => SPECIAL_3,
        "special4" => SPECIAL_4,
        "special5" => SPECIAL_5,
        "special6" => SPECIAL_6,
        "overlay_top" => OVERLAY_TOP,
        "overlay_bottom" => OVERLAY_BOTTOM,
        "overlay_left" => OVERLAY_LEFT,
        "overlay_right" => OVERLAY_RIGHT,
        "overlay_front" => OVERLAY_FRONT,
        "overlay_back" => OVERLAY_BACK,
        "sides" => SIDES,
        "all" | "*" => ALL_FACES,
        "overlay_sides" => OVERLAY_SIDES,
        "overlay_all" | "overlay_*" => OVERLAY_ALL,
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextureOverride {
    /// Item or node name.
    pub id: String,
    pub texture: String,
    pub target: u32,
    /// From `align_world=N`; 0 if absent.
    pub world_scale: u8,
}

/// Parses the file: `mod:item target[,target...] texture` per line. Bad lines are skipped.
pub fn parse_texture_overrides(text: &str) -> Vec<TextureOverride> {
    let mut out = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim_matches([' ', '\t', '\r', '\n']);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split(' ').collect();
        let [id, targets, texture, ..] = fields[..] else {
            log::warn!("override.txt:{}: expected 3 arguments", number + 1);
            continue;
        };
        let mut entry = TextureOverride {
            id: id.to_owned(),
            texture: texture.to_owned(),
            target: 0,
            world_scale: 0,
        };
        for target in targets.split_terminator(',') {
            if let Some(("align_world", value)) = target.split_once('=') {
                entry.world_scale = atoi_clamped(value, 0, 255) as u8;
            } else if let Some(bits) = target_bits(target) {
                entry.target |= bits;
            } else {
                log::warn!("override.txt:{}: unknown target {target:?}", number + 1);
            }
        }
        if entry.target != 0 {
            out.push(entry);
        }
    }
    out
}
