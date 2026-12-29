//! What items look like in inventory slots: an image, or the node drawn as it stands in the
//! world, turned so that three sides show. This is Luanti's `drawItemStack` without the
//! drawing; the 2D layer keeps the answers.
//!
//! Luanti can also turn the items in slots (`inventory_items_animations`). That setting is
//! off unless the player turns it on, and it is left out here.
use crate::draw2d::soft::{Corner, Mode, Picture, Surface, Texels};
use crate::hud::{ArtLayer, ImageSource, ItemArt};
use crate::textures::NodeTextures;
use glam::UVec2;
use ruanti_mesh::item::{ItemContext, ItemLook, ItemMesh, inventory_mesh};
use ruanti_mesh::{NodeVisuals, animation_frames};
use ruanti_tex::TextureSource;
use ruanti_types::{
    Color, ItemDefs, ItemImage, ItemStack, ItemType, MaterialKind, NodeDefs, TileAnimation,
};
use std::collections::HashMap;
use std::sync::Arc;

/// Shown for an item that has neither an image nor a shape.
const NO_TEXTURE: &str = "no_texture.png";

/// The definitions that items are drawn from.
#[derive(Clone)]
pub struct ItemWorld {
    pub items: Arc<ItemDefs>,
    pub nodes: Arc<NodeDefs>,
    pub visuals: Arc<NodeVisuals>,
}

impl ItemWorld {
    /// Whether both hold the very same definitions.
    pub fn same(&self, other: &ItemWorld) -> bool {
        Arc::ptr_eq(&self.items, &other.items)
            && Arc::ptr_eq(&self.nodes, &other.nodes)
            && Arc::ptr_eq(&self.visuals, &other.visuals)
    }
}

/// Answers the 2D layer's questions about images and items.
pub struct ItemArtist<'a> {
    pub source: &'a mut TextureSource,
    /// Without these two, items cannot be drawn yet.
    pub textures: Option<&'a mut NodeTextures>,
    pub world: Option<&'a ItemWorld>,
    /// Seconds on the clock that animated tiles run by.
    pub time: f32,
}

/// The texture string an image shows at `time`, and how long one of its frames lasts in
/// milliseconds (0 when it does not move). `None` when the item has no such image.
fn frame_of(image: &ItemImage, source: &mut TextureSource, time: f32) -> Option<(String, u16)> {
    if image.name.is_empty() {
        return None;
    }
    if image.animation == TileAnimation::None {
        return Some((source.mesh_texture_name(&image.name), 0));
    }
    let size = source.dimensions(&image.name).map(UVec2::from)?;
    if size.min_element() == 0 {
        return None;
    }
    let (frames, length) = animation_frames(&image.name, &image.animation, size);
    let length = length.max(1);
    let index = (time.max(0.0) * 1000.0 / f32::from(length)) as usize % frames.len().max(1);
    let frame = frames.get(index)?;
    Some((source.mesh_texture_name(frame), if frames.len() > 1 { length } else { 0 }))
}

/// The shorter of two frame lengths, where 0 stands for no animation.
fn shorter(a: u16, b: u16) -> u16 {
    match (a, b) {
        (0, other) | (other, 0) => other,
        _ => a.min(b),
    }
}

fn mode_of(material: MaterialKind) -> Mode {
    use MaterialKind::*;
    match material {
        Opaque | LiquidOpaque | WavingLiquidOpaque => Mode::Opaque,
        Basic | Plain | WavingLeaves | WavingPlants | WavingLiquidBasic => Mode::Clip,
        Alpha | PlainAlpha | LiquidTransparent | WavingLiquidTransparent => Mode::Blend,
    }
}

/// Draws an inventory mesh into a picture of `size` pixels. Also says how long a frame of its
/// fastest animated tile lasts, in milliseconds (0 when nothing moves).
fn draw(
    mesh: &ItemMesh,
    size: UVec2,
    time: f32,
    textures: &NodeTextures,
    source: &mut TextureSource,
) -> (Vec<u8>, u16) {
    let mut picture = Picture::new(size);
    let mut images = HashMap::new();
    let mut frame_ms = 0u16;
    for buffer in &mesh.buffers {
        let (key, vertices) = (buffer.mesh.key, &buffer.mesh.vertices);
        for triangle in buffer.mesh.indices.as_chunks::<3>().0 {
            let [Some(a), Some(b), Some(c)] = triangle.map(|i| vertices.get(i as usize)) else {
                continue;
            };
            // Animated tiles lie on consecutive layers, as in the map.
            let (mut layer, frames) = (a.layer & 0xffff, (a.layer >> 16) & 0xff);
            if frames > 1 {
                let length = (a.layer >> 24).max(1);
                layer += (time.max(0.0) * 32.0 / length as f32) as u32 % frames;
                let ms = (length * 1000 / 32).clamp(1, u32::from(u16::MAX)) as u16;
                frame_ms = shorter(frame_ms, ms);
            }
            let image = images.entry(layer).or_insert_with(|| {
                let name = textures.layer_name(key.array, layer as u16)?;
                source.get(&source.mesh_texture_name(name))
            });
            let Some(image) = image else { continue };
            let surface = Surface {
                texels: Texels { size: UVec2::new(image.width, image.height), rgba: &image.rgba },
                mode: mode_of(key.material),
                cull_back: key.backface_culling,
                clamp_u: key.clamp_u,
                clamp_v: key.clamp_v,
            };
            let corners = [a, b, c].map(|v| Corner { pos: v.pos, uv: v.uv, color: v.color });
            picture.triangle(corners, &surface);
        }
        // Layers of other arrays have the same numbers.
        images.clear();
    }
    (picture.into_rgba(), frame_ms)
}

impl ImageSource for ItemArtist<'_> {
    fn image(&mut self, name: &str) -> Option<(UVec2, Vec<u8>)> {
        self.source.image(name)
    }

    fn time(&self) -> f32 {
        self.time
    }

    fn item(&mut self, stack: &ItemStack, size: UVec2) -> Option<ItemArt> {
        let world = self.world?;
        let textures = self.textures.as_deref_mut()?;
        let look = ItemLook::new(stack, &world.items, &mut textures.provider(self.source))?;
        let image = frame_of(&look.inventory_image, self.source, self.time);
        let overlay = frame_of(&look.inventory_overlay, self.source, self.time);
        let length = |frame: &Option<(String, u16)>| frame.as_ref().map_or(0, |f| f.1);
        let mut frame_ms = shorter(length(&image), length(&overlay));
        let over = overlay.map(|(texture, _)| ArtLayer::Image { texture, tint: Color::WHITE });
        let layers = if let Some((texture, _)) = image {
            [Some(ArtLayer::Image { texture, tint: look.color }), over]
        } else if look.def.kind == ItemType::Node {
            let mesh = {
                let mut provider = textures.provider(self.source);
                let (nodes, visuals) = (&*world.nodes, &*world.visuals);
                let mut ctx = ItemContext { nodes, visuals, textures: &mut provider };
                inventory_mesh(&look, &mut ctx)
            };
            let drawn = mesh.buffers.iter().any(|b| !b.mesh.indices.is_empty()).then(|| {
                let (rgba, ms) = draw(&mesh, size, self.time, textures, self.source);
                frame_ms = shorter(frame_ms, ms);
                ArtLayer::Drawn(rgba)
            });
            [drawn, over]
        } else {
            let texture = self.source.mesh_texture_name(NO_TEXTURE);
            [Some(ArtLayer::Image { texture, tint: Color::WHITE }), over]
        };
        Some(ItemArt { layers, frame_ms })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::texarray::TextureFilter;
    use ruanti_mesh::TextureSettings;
    use ruanti_types::{AlphaMode, ItemDef, NodeDef, TileDef};

    const CUBE: u16 = 10;
    const GLASS: u16 = 11;
    const LAVA: u16 = 12;

    struct Rig {
        source: TextureSource,
        textures: NodeTextures,
        world: ItemWorld,
    }

    fn tile(name: &str) -> TileDef {
        TileDef { name: name.into(), ..Default::default() }
    }

    fn image(name: &str) -> ItemImage {
        ItemImage { name: name.into(), animation: TileAnimation::None }
    }

    impl Rig {
        fn new() -> Self {
            let mut nodes = NodeDefs::default();
            // Red on top, then down, +X, -X, +Z, -Z.
            let colors = ["#ff0000", "#ffff00", "#0000ff", "#ff00ff", "#00ffff", "#00ff00"];
            let tiles = colors.map(|c| tile(&format!("[fill:16x16:{c}")));
            nodes.insert(CUBE, NodeDef { name: "t:cube".into(), tiles, ..Default::default() });
            let pane = std::array::from_fn(|_| tile("[fill:16x16:#ffffff80"));
            let glass = NodeDef {
                name: "t:glass".into(),
                tiles: pane,
                alpha: AlphaMode::Blend,
                ..Default::default()
            };
            nodes.insert(GLASS, glass);
            // Four frames of half a second: black, red, green, blue from the top.
            let strip = "[combine:16x64:0,16=[fill\\:16x16\\:#ff0000:0,32=[fill\\:16x16\\:#00ff00\
                         :0,48=[fill\\:16x16\\:#0000ff";
            let flow = TileDef {
                animation: TileAnimation::VerticalFrames { aspect_w: 16, aspect_h: 16, length: 2.0 },
                ..tile(strip)
            };
            let tiles = std::array::from_fn(|_| flow.clone());
            nodes.insert(LAVA, NodeDef { name: "t:lava".into(), tiles, ..Default::default() });

            let mut items = ItemDefs::default();
            let mut add = |name: &str, def: ItemDef| {
                items.items.insert(name.into(), ItemDef { name: name.into(), ..def });
            };
            for node in ["t:cube", "t:glass", "t:lava"] {
                add(node, ItemDef { kind: ItemType::Node, ..Default::default() });
            }
            let tool = ItemDef {
                kind: ItemType::Tool,
                inventory_image: image("tool.png"),
                inventory_overlay: image("over.png"),
                color: Color::argb(255, 10, 20, 30),
                ..Default::default()
            };
            add("t:tool", tool);
            add("t:craft", ItemDef { kind: ItemType::Craft, ..Default::default() });
            let moving = ItemImage {
                name: "[fill:16x64:#ffffff".into(),
                animation: TileAnimation::VerticalFrames { aspect_w: 16, aspect_h: 16, length: 2.0 },
            };
            add("t:film", ItemDef { kind: ItemType::Craft, inventory_image: moving, ..Default::default() });
            let flag = ItemDef {
                kind: ItemType::Node,
                inventory_overlay: image("flag.png"),
                ..Default::default()
            };
            add("t:flagged", flag);
            add("unknown", ItemDef { inventory_image: image("unknown_item.png"), ..Default::default() });

            let mut source = TextureSource::default();
            let mut textures = NodeTextures::new(256, TextureFilter::default());
            let visuals = {
                let mut provider = textures.provider(&mut source);
                NodeVisuals::build(&nodes, &TextureSettings::default(), &mut provider, &())
            };
            let world = ItemWorld {
                items: Arc::new(items),
                nodes: Arc::new(nodes),
                visuals: Arc::new(visuals),
            };
            Rig { source, textures, world }
        }

        fn art(&mut self, stack: &ItemStack, size: u32, time: f32) -> Option<ItemArt> {
            let mut artist = ItemArtist {
                source: &mut self.source,
                textures: Some(&mut self.textures),
                world: Some(&self.world),
                time,
            };
            artist.item(stack, UVec2::splat(size))
        }
    }

    fn stack(name: &str) -> ItemStack {
        ItemStack { name: name.into(), count: 1, ..Default::default() }
    }

    fn drawn(art: &ItemArt) -> &[u8] {
        match &art.layers[0] {
            Some(ArtLayer::Drawn(rgba)) => rgba,
            other => panic!("not drawn: {other:?}"),
        }
    }

    fn pixel(rgba: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * size + x) * 4) as usize;
        [rgba[at], rgba[at + 1], rgba[at + 2], rgba[at + 3]]
    }

    #[test]
    fn a_node_shows_three_sides() {
        let mut rig = Rig::new();
        let art = rig.art(&stack("t:cube"), 64, 0.0).unwrap();
        assert_eq!((art.frame_ms, &art.layers[1]), (0, &None));
        let rgba = drawn(&art);
        assert_eq!(rgba.len(), 64 * 64 * 4);
        // The top in full light, the front on the left, the side that faces +X on the
        // right and darkest: Luanti's light for slots comes from the upper left.
        assert_eq!(pixel(rgba, 64, 32, 14), [255, 0, 0, 255]);
        assert_eq!(pixel(rgba, 64, 18, 40), [0, 204, 0, 255]);
        assert_eq!(pixel(rgba, 64, 46, 40), [0, 0, 159, 255]);
        for (x, y) in [(0, 0), (63, 0), (0, 63), (63, 63), (4, 8), (59, 8)] {
            assert_eq!(pixel(rgba, 64, x, y), [0; 4], "at {x}, {y}");
        }
        // The picture is as wide as the slot allows and stands in its middle.
        let covered = |x: u32| (0..64).any(|y| pixel(rgba, 64, x, y)[3] != 0);
        let (left, right) = ((0..64).find(|&x| covered(x)), (0..64).rev().find(|&x| covered(x)));
        assert_eq!((left, right), (Some(5), Some(58)));
        // In another size it is drawn anew, not scaled.
        let small = rig.art(&stack("t:cube"), 16, 0.0).unwrap();
        assert_eq!(drawn(&small).len(), 16 * 16 * 4);
        assert_eq!(pixel(drawn(&small), 16, 8, 3), [255, 0, 0, 255]);
    }

    #[test]
    fn see_through_nodes_stay_see_through() {
        let mut rig = Rig::new();
        let art = rig.art(&stack("t:glass"), 64, 0.0).unwrap();
        let rgba = drawn(&art);
        assert_eq!(pixel(rgba, 64, 32, 14), [255, 255, 255, 128]);
        assert_eq!(pixel(rgba, 64, 18, 40), [204, 204, 204, 128]);
        // The sides at the back are not drawn: nothing shows twice.
        assert!(rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0 || p[3] == 128));
    }

    #[test]
    fn animated_tiles_follow_the_clock() {
        let mut rig = Rig::new();
        let at = |rig: &mut Rig, time: f32| {
            let art = rig.art(&stack("t:lava"), 32, time).unwrap();
            assert_eq!(art.frame_ms, 500);
            pixel(drawn(&art), 32, 16, 7)
        };
        assert_eq!(at(&mut rig, 0.0), [0, 0, 0, 255]);
        assert_eq!(at(&mut rig, 0.6), [255, 0, 0, 255]);
        assert_eq!(at(&mut rig, 1.2), [0, 255, 0, 255]);
        assert_eq!(at(&mut rig, 2.1), [0, 0, 0, 255]);
    }

    #[test]
    fn items_with_an_image_show_it_in_their_colour() {
        let mut rig = Rig::new();
        let art = rig.art(&stack("t:tool"), 32, 0.0).unwrap();
        let tint = Color::argb(255, 10, 20, 30);
        assert_eq!(
            art,
            ItemArt {
                layers: [
                    Some(ArtLayer::Image { texture: "tool.png".into(), tint }),
                    Some(ArtLayer::Image { texture: "over.png".into(), tint: Color::WHITE }),
                ],
                frame_ms: 0,
            }
        );
        // The stack's own colour and image win over the definition's.
        let mut own = stack("t:tool");
        own.meta.insert("color".into(), b"#102030".to_vec());
        own.meta.insert("inventory_image".into(), b"other.png".to_vec());
        let art = rig.art(&own, 32, 0.0).unwrap();
        let tint = Color::argb(255, 0x10, 0x20, 0x30);
        assert_eq!(art.layers[0], Some(ArtLayer::Image { texture: "other.png".into(), tint }));

        // An image wins over the shape of a node.
        let mut node = stack("t:cube");
        node.meta.insert("inventory_image".into(), b"flat.png".to_vec());
        let art = rig.art(&node, 32, 0.0).unwrap();
        let white = Color::WHITE;
        assert_eq!(art.layers[0], Some(ArtLayer::Image { texture: "flat.png".into(), tint: white }));
    }

    #[test]
    fn items_without_image_or_shape() {
        let mut rig = Rig::new();
        let white = Color::WHITE;
        let art = rig.art(&stack("t:craft"), 32, 0.0).unwrap();
        let missing = ArtLayer::Image { texture: NO_TEXTURE.into(), tint: white };
        assert_eq!(art, ItemArt { layers: [Some(missing), None], frame_ms: 0 });
        // Items the server never defined look like its `unknown` item.
        let art = rig.art(&stack("t:nothing"), 32, 0.0).unwrap();
        let unknown = ArtLayer::Image { texture: "unknown_item.png".into(), tint: white };
        assert_eq!(art.layers[0], Some(unknown));
        // A node keeps its shape under an overlay. Without a node of its name that is the
        // shape of an unknown node.
        let art = rig.art(&stack("t:flagged"), 32, 0.0).unwrap();
        assert_eq!(drawn(&art).len(), 32 * 32 * 4);
        let flag = ArtLayer::Image { texture: "flag.png".into(), tint: white };
        assert_eq!(art.layers[1], Some(flag));
    }

    #[test]
    fn animated_images_step_through_their_frames() {
        let mut rig = Rig::new();
        let frame = |rig: &mut Rig, time: f32| match rig.art(&stack("t:film"), 32, time) {
            Some(ItemArt { layers: [Some(ArtLayer::Image { texture, .. }), None], frame_ms: 500 }) => {
                texture
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(frame(&mut rig, 0.0), "[fill:16x64:#ffffff^[verticalframe:4:0");
        assert_eq!(frame(&mut rig, 0.6), "[fill:16x64:#ffffff^[verticalframe:4:1");
        assert_eq!(frame(&mut rig, 2.2), "[fill:16x64:#ffffff^[verticalframe:4:0");
    }

    #[test]
    fn nothing_can_be_told_before_the_definitions_are_there() {
        let mut rig = Rig::new();
        let mut artist =
            ItemArtist { source: &mut rig.source, textures: None, world: Some(&rig.world), time: 0.0 };
        assert_eq!(artist.item(&stack("t:cube"), UVec2::splat(32)), None);
        let mut artist = ItemArtist {
            source: &mut rig.source,
            textures: Some(&mut rig.textures),
            world: None,
            time: 0.0,
        };
        assert_eq!(artist.item(&stack("t:cube"), UVec2::splat(32)), None);
        let empty = ItemWorld { items: Arc::default(), ..rig.world.clone() };
        let mut artist = ItemArtist {
            source: &mut rig.source,
            textures: Some(&mut rig.textures),
            world: Some(&empty),
            time: 0.0,
        };
        assert_eq!(artist.item(&stack("t:cube"), UVec2::splat(32)), None);
        assert!(!empty.same(&rig.world) && rig.world.same(&rig.world.clone()));
    }
}
