//! The small world of tests/reference/world.cpp.

use glam::{I16Vec3, UVec2};
use ruanti_mesh::{Image, NodeVisuals, TextureProvider, TextureSettings};
use ruanti_sim::map::Map;
use ruanti_types::*;

pub struct Textures;

/// "16x64_name.png" tells the size, others are 16x16.
pub fn texture_size(name: &str) -> Option<UVec2> {
    let size = name.split_once('_').and_then(|(size, _)| {
        let (w, h) = size.split_once('x')?;
        Some(UVec2::new(w.parse().ok()?, h.parse().ok()?))
    });
    Some(size.unwrap_or(UVec2::splat(16)))
}

pub fn image(name: &str) -> Option<Image> {
    let size = texture_size(name)?;
    let pixels = (0..size.x * size.y).map(|i| Color(i.wrapping_mul(2654435761))).collect();
    Some(Image { size, pixels })
}

impl TextureProvider for Textures {
    fn size(&mut self, name: &str) -> Option<UVec2> {
        texture_size(name)
    }
    fn load(&mut self, _: &[String]) -> Option<TextureRef> {
        Some(TextureRef { array: 0, layer: 0 })
    }
    fn image(&mut self, name: &str) -> Option<Image> {
        image(name)
    }
    fn average_color(&mut self, _: &str) -> Option<Color> {
        Some(Color::argb(255, 100, 150, 200))
    }
}

pub struct World {
    pub map: Map,
    pub defs: NodeDefs,
    pub visuals: NodeVisuals,
}

fn mix(p: I16Vec3) -> u32 {
    let part = |v: i16, f: u32| (v as u32).wrapping_mul(f);
    let h = part(p.x, 73856093) ^ part(p.y, 19349663) ^ part(p.z, 83492791);
    let h = h.wrapping_mul(2654435761);
    h ^ h >> 15
}

fn node_at(p: I16Vec3) -> MapNode {
    let h = mix(p);
    if p.y < -3 || h.is_multiple_of(17) {
        let content = 200 + ((h >> 8) % 4) as u16;
        MapNode { content, param1: (h >> 16) as u8, param2: (h >> 24) as u8 }
    } else {
        MapNode { content: CONTENT_AIR, param1: (h >> 16) as u8, param2: 0 }
    }
}

pub fn world() -> World {
    let mut defs = NodeDefs::default();
    for (i, name) in ["stone", "glass", "colored", "moving"].into_iter().enumerate() {
        let tile = |t: usize| TileDef {
            name: if i == 3 { "16x64_moving.png".into() } else { format!("{name}{t}.png") },
            color: (i == 2).then(|| Color::argb(255, 40 * t as u8, 10, 255 - t as u8)),
            animation: if i == 3 {
                TileAnimation::VerticalFrames { aspect_w: 16, aspect_h: 16, length: 1.0 }
            } else {
                TileAnimation::None
            },
            ..Default::default()
        };
        let def = NodeDef {
            name: name.into(),
            drawtype: if i == 1 { DrawType::Glasslike } else { DrawType::Normal },
            alpha: if i == 1 { AlphaMode::Blend } else { AlphaMode::Opaque },
            param_type: if i == 1 { ParamType::Light } else { ParamType::None },
            color: Color::argb(255, 200, 100 + i as u8, 50),
            tiles: std::array::from_fn(tile),
            ..Default::default()
        };
        defs.insert(200 + i as u16, def);
    }
    let visuals =
        NodeVisuals::build(&defs, &TextureSettings::default(), &mut Textures, &());
    let mut map = Map::new();
    for z in -4..4 {
        for y in -4..4 {
            for x in -4..4 {
                if (x * 3 + y * 5 + z * 7 + 900) % 9 == 0 {
                    continue;
                }
                let bp = I16Vec3::new(x, y, z);
                let nodes = (0..4096i16)
                    .map(|i| node_at(bp * 16 + I16Vec3::new(i & 15, i >> 4 & 15, i >> 8)))
                    .collect::<Vec<_>>();
                let block = MapBlock {
                    nodes: nodes.into_boxed_slice().try_into().unwrap(),
                    is_underground: false,
                    generated: true,
                    lighting_complete: 0xFFFF,
                    meta: Default::default(),
                };
                map.insert_block(bp, block);
            }
        }
    }
    World { map, defs, visuals }
}
