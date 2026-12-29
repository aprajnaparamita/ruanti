//! The 2D layer: from a draw list to what the renderer needs to show it.
//!
//! [`crate::draw2d`] makes the triangles. This keeps the images and the glyph atlas on the
//! GPU up to date and puts the result where the renderer finds it.
use crate::draw2d::{
    Frame2d, GlyphSource, ItemPicture, Special, Step, Tessellator, Texture2d, TextureInfo,
    Textures2d,
};
use crate::gpu::{GLYPH_IMAGES, GpuCmd, GpuInbox, UiBatch, UiFrame, WHITE_IMAGE};
use glam::UVec2;
use items::{Easel, ItemPictures};
use ruanti_types::{DrawCmd, ItemStack};
use std::collections::HashMap;
use std::hash::Hash;

mod items;

pub use items::{ArtLayer, ItemArt};

/// Images that were not drawn for this many frames are dropped, once there are many.
const KEEP_FRAMES: u32 = 600;
/// How many images may pile up before unused ones are looked for.
const MANY_IMAGES: usize = 512;

/// Where the pixels of 2D images come from: `ruanti_tex::TextureSource` in the game.
pub trait ImageSource {
    /// Size and RGBA pixels for a texture string, or `None` if it gives no image.
    fn image(&mut self, name: &str) -> Option<(UVec2, Vec<u8>)>;

    /// How an item shows in a slot of `size` pixels. `None` while that cannot be told, for
    /// example before the item definitions have arrived. The answer is kept, so this is
    /// asked once per look and size, and again when an animated picture moves on.
    fn item(&mut self, _stack: &ItemStack, _size: UVec2) -> Option<ItemArt> {
        None
    }

    /// Seconds on the clock that animated item pictures run by.
    fn time(&self) -> f32 {
        0.0
    }
}

#[cfg(feature = "textures")]
impl ImageSource for ruanti_tex::TextureSource {
    fn image(&mut self, name: &str) -> Option<(UVec2, Vec<u8>)> {
        let image = self.get(name)?;
        Some((UVec2::new(image.width, image.height), image.rgba.clone()))
    }
}

struct Known {
    /// `None`: the string gives no image; remembered so that it is not tried in every frame.
    info: Option<TextureInfo>,
    last_used: u32,
    /// The source has other pixels for it now: ask again before it is drawn.
    stale: bool,
}

/// Things in a draw list that are not flat images and were not drawn: models and the
/// minimap always, items while the game cannot tell what they look like.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Skipped {
    pub items: u32,
    pub models: u32,
    pub minimaps: u32,
}

pub struct Hud<K> {
    tessellator: Tessellator<K>,
    frame: Frame2d,
    images: HashMap<String, Known>,
    next_id: u32,
    free_ids: Vec<u32>,
    /// Glyph pages that exist on the GPU.
    glyph_pages: u32,
    frame_number: u32,
    skipped: Skipped,
    item_pictures: ItemPictures,
}

struct Images<'a> {
    known: &'a mut HashMap<String, Known>,
    next_id: &'a mut u32,
    free_ids: &'a mut Vec<u32>,
    item_pictures: &'a mut ItemPictures,
    source: &'a mut dyn ImageSource,
    cmds: &'a mut Vec<GpuCmd>,
    frame_number: u32,
    max_size: u32,
}

impl Textures2d for Images<'_> {
    fn texture(&mut self, name: &str) -> Option<TextureInfo> {
        let old = match self.known.get_mut(name) {
            Some(known) if !known.stale => {
                known.last_used = self.frame_number;
                return known.info;
            }
            Some(known) => known.info,
            None => None,
        };
        let new = self.source.image(name).filter(|(size, rgba)| {
            let fits = size.min_element() > 0 && size.max_element() <= self.max_size;
            fits && rgba.len() == (size.x * size.y * 4) as usize
        });
        let info = match (old, new) {
            // New pixels for an image of the same size go into the texture that is there.
            (Some(old), Some((size, rgba))) if old.size == size => {
                self.cmds.push(GpuCmd::ImagePart { id: old.id, origin: UVec2::ZERO, size, rgba });
                Some(old)
            }
            (old, new) => {
                if let Some(old) = old {
                    self.cmds.push(GpuCmd::DropImage { id: old.id });
                    self.free_ids.push(old.id);
                }
                new.map(|(size, rgba)| {
                    let id = self.free_ids.pop().unwrap_or_else(|| {
                        *self.next_id += 1;
                        *self.next_id - 1
                    });
                    self.cmds.push(GpuCmd::Image { id, size, rgba });
                    TextureInfo { id, size }
                })
            }
        };
        let known = Known { info, last_used: self.frame_number, stale: false };
        self.known.insert(name.to_owned(), known);
        info
    }

    fn item(&mut self, stack: &ItemStack, size: UVec2) -> Option<ItemPicture> {
        let mut easel = Easel {
            source: &mut *self.source,
            cmds: &mut *self.cmds,
            frame_number: self.frame_number,
            max_texture_size: self.max_size,
        };
        self.item_pictures.picture(stack, size, &mut easel)
    }
}

impl<K: Copy + Eq + Hash> Default for Hud<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Copy + Eq + Hash> Hud<K> {
    pub fn new() -> Self {
        Hud {
            tessellator: Tessellator::new(),
            frame: Frame2d::default(),
            images: HashMap::new(),
            // 0 is the white texel.
            next_id: WHITE_IMAGE + 1,
            free_ids: Vec::new(),
            glyph_pages: 0,
            frame_number: 0,
            skipped: Skipped::default(),
            item_pictures: ItemPictures::default(),
        }
    }

    /// What the last draw list asked for that is not drawn yet.
    pub fn skipped(&self) -> Skipped {
        self.skipped
    }

    /// Images made from these texture strings are out of date (their media changed).
    pub fn invalidate<'a>(
        &mut self,
        names: impl IntoIterator<Item = &'a str>,
        cmds: &mut Vec<GpuCmd>,
    ) {
        for name in names {
            self.drop_image(name, cmds);
        }
        // Which of them an item's picture was made from is not kept: all are made again.
        self.item_pictures.clear(cmds);
    }

    /// The source has other pixels for these names now, though no media changed: pictures
    /// that the game draws itself, like the minimap. They are asked for again when they are
    /// next drawn. Everything else stays, the pictures of items too.
    pub fn refresh<'a>(&mut self, names: impl IntoIterator<Item = &'a str>) {
        for name in names {
            if let Some(known) = self.images.get_mut(name) {
                known.stale = true;
            }
        }
    }

    /// The pictures of items are out of date: their definitions changed.
    pub fn invalidate_items(&mut self, cmds: &mut Vec<GpuCmd>) {
        self.item_pictures.clear(cmds);
    }

    /// Forgets every image and glyph, for example when all media is replaced, or when the
    /// GPU lost what it had.
    pub fn reset(&mut self, cmds: &mut Vec<GpuCmd>) {
        let names: Vec<String> = self.images.keys().cloned().collect();
        for name in names {
            self.drop_image(&name, cmds);
        }
        self.images.clear();
        self.item_pictures.clear(cmds);
        self.tessellator = Tessellator::new();
        self.glyph_pages = 0;
    }

    fn drop_image(&mut self, name: &str, cmds: &mut Vec<GpuCmd>) {
        if let Some(Known { info: Some(info), .. }) = self.images.remove(name) {
            cmds.push(GpuCmd::DropImage { id: info.id });
            self.free_ids.push(info.id);
        }
    }

    /// Shows `list` from now on, in a picture of `target` pixels. `max_texture_size` is
    /// `GpuLimits::texture_size`.
    pub fn draw<G: GlyphSource<Key = K>>(
        &mut self,
        list: &[DrawCmd],
        target: UVec2,
        max_texture_size: u32,
        images: &mut dyn ImageSource,
        glyphs: &mut G,
        inbox: &mut GpuInbox,
    ) {
        self.frame_number = self.frame_number.wrapping_add(1);
        if self.images.len() > MANY_IMAGES && self.frame_number.is_multiple_of(64) {
            let now = self.frame_number;
            let old: Vec<String> = self
                .images
                .iter()
                .filter(|(_, k)| now.wrapping_sub(k.last_used) > KEEP_FRAMES)
                .map(|(name, _)| name.clone())
                .collect();
            for name in old {
                self.images.remove(&name).and_then(|k| k.info).inspect(|info| {
                    inbox.cmds.push(GpuCmd::DropImage { id: info.id });
                    self.free_ids.push(info.id);
                });
            }
        }

        if self.frame_number.is_multiple_of(64) {
            self.item_pictures.tidy(self.frame_number, &mut inbox.cmds);
        }

        self.frame.clear();
        let mut textures = Images {
            known: &mut self.images,
            next_id: &mut self.next_id,
            free_ids: &mut self.free_ids,
            item_pictures: &mut self.item_pictures,
            source: images,
            cmds: &mut inbox.cmds,
            frame_number: self.frame_number,
            max_size: max_texture_size,
        };
        self.tessellator.tessellate(list, target, &mut textures, glyphs, &mut self.frame);

        // New glyphs: the changed part of each page.
        let atlas = &mut self.tessellator.atlas;
        for (index, page) in atlas.pages().iter().enumerate() {
            let id = GLYPH_IMAGES + index as u32;
            let size = page.size();
            if index as u32 >= self.glyph_pages {
                inbox.cmds.push(GpuCmd::Image { id, size, rgba: Vec::new() });
                self.glyph_pages = index as u32 + 1;
            }
            let Some([x, y, w, h]) = page.dirty() else {
                continue;
            };
            let pixels = page.pixels();
            let mut rgba = Vec::with_capacity((w * h * 4) as usize);
            for row in y..y + h {
                let at = ((row * size.x + x) * 4) as usize;
                rgba.extend_from_slice(&pixels[at..at + (w * 4) as usize]);
            }
            inbox.cmds.push(GpuCmd::ImagePart {
                id,
                origin: UVec2::new(x, y),
                size: UVec2::new(w, h),
                rgba,
            });
        }
        atlas.mark_uploaded();

        let mut skipped = Skipped::default();
        let mut batches = Vec::with_capacity(self.frame.steps.len());
        for step in &self.frame.steps {
            match step {
                Step::Batch(batch) => batches.push(UiBatch {
                    image: match batch.texture {
                        Texture2d::White => WHITE_IMAGE,
                        Texture2d::Image(id) => id,
                        Texture2d::Glyphs(page) => GLYPH_IMAGES + page,
                    },
                    linear: batch.linear,
                    clip: batch.clip,
                    indices: batch.indices.clone(),
                }),
                Step::Special(Special::Item { .. }) => skipped.items += 1,
                Step::Special(Special::Model { .. }) => skipped.models += 1,
                Step::Special(Special::Minimap { .. }) => skipped.minimaps += 1,
            }
        }
        self.skipped = skipped;
        inbox.ui = Some(UiFrame {
            vertices: bytemuck::cast_slice(&self.frame.vertices).to_vec(),
            indices: self.frame.indices.clone(),
            batches,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw2d::GlyphImage;
    use crate::gpu::ITEM_IMAGES;
    use glam::{IVec2, Vec2};
    use ruanti_types::{Color, FontStyle, Rect};

    struct OneImage(u32);

    impl ImageSource for OneImage {
        fn image(&mut self, name: &str) -> Option<(UVec2, Vec<u8>)> {
            self.0 += 1;
            (name == "a.png").then(|| (UVec2::new(2, 1), vec![255; 8]))
        }
    }

    /// Every character is a 4 by 6 box.
    struct Boxes;

    impl GlyphSource for Boxes {
        type Key = char;

        fn layout(&mut self, text: &str, _: f32, _: FontStyle, out: &mut Vec<(char, IVec2)>) {
            out.extend(text.chars().enumerate().map(|(i, c)| (c, IVec2::new(i as i32 * 5, 0))));
        }

        fn rasterize(&mut self, _: char) -> Option<GlyphImage> {
            Some(GlyphImage { size: UVec2::new(4, 6), offset: IVec2::ZERO, alpha: vec![255; 24] })
        }
    }

    fn image(texture: &str) -> DrawCmd {
        DrawCmd::Image {
            texture: texture.into(),
            rect: Rect::new(Vec2::ZERO, Vec2::splat(10.0)),
            src: None,
            tint: Color::WHITE,
            rotation: 0.0,
        }
    }

    #[test]
    fn images_and_glyphs_are_uploaded_once() {
        let mut hud = Hud::<char>::new();
        let mut source = OneImage(0);
        let list = [
            image("a.png"),
            image("missing.png"),
            DrawCmd::Text {
                text: "ab".into(),
                pos: Vec2::new(20.0, 20.0),
                size: 16.0,
                font: FontStyle::default(),
                color: Color::WHITE,
            },
        ];
        let mut inbox = GpuInbox::default();
        hud.draw(&list, UVec2::new(100, 100), 4096, &mut source, &mut Boxes, &mut inbox);
        let ui = inbox.ui.take().unwrap();
        assert_eq!(ui.batches.len(), 2);
        assert_eq!(ui.batches[0].image, 1);
        assert_eq!(ui.batches[1].image, GLYPH_IMAGES);
        assert_eq!(ui.vertices.len(), 3 * 4 * 20);
        // The image, the new glyph page and the part of it with the two glyphs.
        assert!(matches!(&inbox.cmds[0], GpuCmd::Image { id: 1, rgba, .. } if rgba.len() == 8));
        assert!(
            matches!(&inbox.cmds[1], GpuCmd::Image { id: GLYPH_IMAGES, rgba, .. } if rgba.is_empty())
        );
        assert!(matches!(&inbox.cmds[2], GpuCmd::ImagePart { id: GLYPH_IMAGES, .. }));
        assert_eq!(inbox.cmds.len(), 3);

        // The next frame uploads nothing and asks for no image again, not even the missing one.
        inbox.cmds.clear();
        hud.draw(&list, UVec2::new(100, 100), 4096, &mut source, &mut Boxes, &mut inbox);
        assert!(inbox.cmds.is_empty());
        assert_eq!(source.0, 2);

        // New media: the image is made again under the id that became free.
        hud.invalidate(["a.png"], &mut inbox.cmds);
        hud.draw(&list, UVec2::new(100, 100), 4096, &mut source, &mut Boxes, &mut inbox);
        assert!(matches!(inbox.cmds[0], GpuCmd::DropImage { id: 1 }));
        assert!(matches!(inbox.cmds[1], GpuCmd::Image { id: 1, .. }));
    }

    /// A picture that changes, like one that the game draws itself.
    struct Live {
        size: UVec2,
        shade: u8,
        asked: u32,
    }

    impl ImageSource for Live {
        fn image(&mut self, name: &str) -> Option<(UVec2, Vec<u8>)> {
            self.asked += 1;
            let pixels = vec![self.shade; (self.size.x * self.size.y * 4) as usize];
            (name == "live").then_some((self.size, pixels))
        }
    }

    #[test]
    fn refreshed_images_are_asked_for_again() {
        let mut hud = Hud::<char>::new();
        let mut source = Live { size: UVec2::new(2, 2), shade: 1, asked: 0 };
        let list = [image("live"), image("other")];
        let target = UVec2::new(100, 100);
        let mut inbox = GpuInbox::default();
        hud.draw(&list, target, 4096, &mut source, &mut Boxes, &mut inbox);
        assert!(matches!(&inbox.cmds[..], [GpuCmd::Image { id: 1, .. }]));
        assert_eq!(source.asked, 2);

        // The same size: only the pixels go to the texture that is there. What gave no
        // image is not asked for again, and a name that was never drawn is no matter.
        inbox.cmds.clear();
        source.shade = 2;
        hud.refresh(["live", "never drawn"]);
        hud.draw(&list, target, 4096, &mut source, &mut Boxes, &mut inbox);
        assert!(matches!(
            &inbox.cmds[..],
            [GpuCmd::ImagePart { id: 1, origin, size, rgba }]
                if *origin == UVec2::ZERO && *size == UVec2::new(2, 2) && rgba == &vec![2; 16]
        ));
        assert_eq!(source.asked, 3);
        assert_eq!(inbox.ui.take().unwrap().batches.len(), 1);

        // Nothing is asked or sent until the next refresh.
        inbox.cmds.clear();
        hud.draw(&list, target, 4096, &mut source, &mut Boxes, &mut inbox);
        assert!(inbox.cmds.is_empty());
        assert_eq!(source.asked, 3);

        // Another size: a new texture under the same number.
        source.size = UVec2::new(4, 2);
        hud.refresh(["live"]);
        hud.draw(&list, target, 4096, &mut source, &mut Boxes, &mut inbox);
        assert!(matches!(
            &inbox.cmds[..],
            [GpuCmd::DropImage { id: 1 }, GpuCmd::Image { id: 1, size, .. }]
                if *size == UVec2::new(4, 2)
        ));

        // The picture is gone: so is the texture, and nothing is drawn for it.
        inbox.cmds.clear();
        source.size = UVec2::ZERO;
        hud.refresh(["live"]);
        hud.draw(&list, target, 4096, &mut source, &mut Boxes, &mut inbox);
        assert!(matches!(&inbox.cmds[..], [GpuCmd::DropImage { id: 1 }]));
        assert!(inbox.ui.take().unwrap().batches.is_empty());

        // And back again, under the number that became free.
        inbox.cmds.clear();
        source.size = UVec2::new(1, 1);
        hud.refresh(["live"]);
        hud.draw(&list, target, 4096, &mut source, &mut Boxes, &mut inbox);
        assert!(matches!(&inbox.cmds[..], [GpuCmd::Image { id: 1, .. }]));
    }

    /// Knows two items: `cube` is drawn (in one colour that changes with the time when
    /// `moving`), `tool` is an image with an overlay.
    #[derive(Default)]
    struct Shop {
        asked: u32,
        time: f32,
        moving: bool,
    }

    impl ImageSource for Shop {
        fn image(&mut self, name: &str) -> Option<(UVec2, Vec<u8>)> {
            name.ends_with(".png").then(|| (UVec2::new(2, 1), vec![255; 8]))
        }

        fn time(&self) -> f32 {
            self.time
        }

        fn item(&mut self, stack: &ItemStack, size: UVec2) -> Option<ItemArt> {
            self.asked += 1;
            let tint = Color::argb(255, 10, 20, 30);
            match stack.name.as_str() {
                "cube" => {
                    let shade = if self.moving { (self.time * 10.0) as u8 } else { 7 };
                    let pixels = vec![shade; (size.x * size.y * 4) as usize];
                    let frame_ms = if self.moving { 100 } else { 0 };
                    Some(ItemArt { layers: [Some(ArtLayer::Drawn(pixels)), None], frame_ms })
                }
                "tool" => Some(ItemArt {
                    layers: [
                        Some(ArtLayer::Image { texture: "tool.png".into(), tint }),
                        Some(ArtLayer::Image { texture: "over.png".into(), tint: Color::WHITE }),
                    ],
                    frame_ms: 0,
                }),
                _ => None,
            }
        }
    }

    fn slot(name: &str, x: f32, size: f32) -> DrawCmd {
        DrawCmd::Item {
            stack: ItemStack { name: name.into(), count: 1, ..Default::default() },
            rect: Rect::new(Vec2::new(x, 0.0), Vec2::new(x + size, size)),
            rotation: ruanti_types::ItemRotation::None,
        }
    }

    fn vertices(ui: &UiFrame) -> Vec<crate::draw2d::Vertex2d> {
        let whole = ui.vertices.as_chunks::<20>().0;
        whole.iter().map(|bytes| bytemuck::pod_read_unaligned(bytes)).collect()
    }

    #[test]
    fn drawn_items_get_a_cell_on_a_page_once() {
        let mut hud = Hud::<char>::new();
        let mut shop = Shop::default();
        let list = [slot("cube", 0.0, 32.0), slot("cube", 40.0, 32.0), slot("cube", 80.0, 16.0)];
        let mut inbox = GpuInbox::default();
        hud.draw(&list, UVec2::new(200, 100), 4096, &mut shop, &mut Boxes, &mut inbox);
        // One picture per size, each size on a page of its own.
        assert_eq!(shop.asked, 2);
        assert_eq!(hud.item_pictures.counts(), (2, 2));
        let page = |n: u32| ITEM_IMAGES + n;
        assert!(matches!(
            &inbox.cmds[..],
            [
                GpuCmd::Image { id: a, size: big, rgba: none },
                GpuCmd::ImagePart { id: b, origin: UVec2::ZERO, size: cell, rgba },
                GpuCmd::Image { id: c, .. },
                GpuCmd::ImagePart { id: d, origin: UVec2::ZERO, rgba: small, .. },
            ] if *a == page(0) && *b == page(0) && *c == page(1) && *d == page(1)
                && *big == UVec2::splat(1024) && none.is_empty()
                && *cell == UVec2::splat(32) && rgba.len() == 32 * 32 * 4
                && small.len() == 16 * 16 * 4
        ));
        // The two slots of one size share a draw call and show the same cell, texel for pixel.
        let ui = inbox.ui.take().unwrap();
        assert_eq!(ui.batches.len(), 2);
        assert_eq!((ui.batches[0].image, ui.batches[0].indices.clone()), (page(0), 0..12));
        assert_eq!(ui.batches[1].image, page(1));
        let v = vertices(&ui);
        for quad in [&v[0..4], &v[4..8]] {
            let uv = |i: usize| Vec2::from(quad[i].uv) * 1024.0;
            assert!(uv(0).abs_diff_eq(Vec2::ZERO, 0.01), "{:?}", uv(0));
            assert!(uv(2).abs_diff_eq(Vec2::splat(32.0), 0.01), "{:?}", uv(2));
            assert_eq!(quad[0].color, [255; 4]);
        }
        assert_eq!(v[4].pos, [40.0, 0.0]);
        assert_eq!(hud.skipped(), Skipped::default());

        // Nothing is asked or sent again.
        inbox.cmds.clear();
        hud.draw(&list, UVec2::new(200, 100), 4096, &mut shop, &mut Boxes, &mut inbox);
        assert_eq!(shop.asked, 2);
        assert!(inbox.cmds.is_empty());

        // Another stack of the same size goes into the next cell.
        let mut more = list.to_vec();
        let mut named = ItemStack { name: "cube".into(), count: 1, ..Default::default() };
        named.meta.insert("color".into(), b"red".to_vec());
        let rect = Rect::new(Vec2::new(120.0, 0.0), Vec2::new(152.0, 32.0));
        more.push(DrawCmd::Item { stack: named, rect, rotation: ruanti_types::ItemRotation::None });
        hud.draw(&more, UVec2::new(200, 100), 4096, &mut shop, &mut Boxes, &mut inbox);
        assert!(matches!(
            &inbox.cmds[..],
            [GpuCmd::ImagePart { id, origin, .. }] if *id == page(0) && *origin == UVec2::new(32, 0)
        ));

        // New definitions or media: the pages go and the pictures are made again.
        inbox.cmds.clear();
        hud.invalidate_items(&mut inbox.cmds);
        assert!(matches!(
            &inbox.cmds[..],
            [GpuCmd::DropImage { id: a }, GpuCmd::DropImage { id: b }] if (*a, *b) == (page(0), page(1))
        ));
        inbox.cmds.clear();
        hud.draw(&list, UVec2::new(200, 100), 4096, &mut shop, &mut Boxes, &mut inbox);
        assert_eq!(shop.asked, 5);
        assert_eq!(inbox.cmds.len(), 4);
    }

    #[test]
    fn items_with_an_image_are_two_tinted_images() {
        let mut hud = Hud::<char>::new();
        let mut shop = Shop::default();
        let list = [slot("tool", 10.0, 32.0)];
        let mut inbox = GpuInbox::default();
        hud.draw(&list, UVec2::new(100, 100), 4096, &mut shop, &mut Boxes, &mut inbox);
        let ui = inbox.ui.take().unwrap();
        assert_eq!(ui.batches.iter().map(|b| b.image).collect::<Vec<_>>(), [1, 2]);
        let v = vertices(&ui);
        assert_eq!((v[0].pos, v[2].pos), ([10.0, 0.0], [42.0, 32.0]));
        assert_eq!((v[0].color, v[4].color), ([10, 20, 30, 255], [255; 4]));
        assert_eq!(hud.item_pictures.counts(), (1, 0));
        assert!(inbox.cmds.iter().all(|c| matches!(c, GpuCmd::Image { id: 1 | 2, .. })));
    }

    #[test]
    fn moving_pictures_are_drawn_again_in_their_cell() {
        let mut hud = Hud::<char>::new();
        let mut shop = Shop { moving: true, ..Default::default() };
        let list = [slot("cube", 0.0, 8.0)];
        let mut inbox = GpuInbox::default();
        let mut draw = |shop: &mut Shop, inbox: &mut GpuInbox| {
            inbox.cmds.clear();
            hud.draw(&list, UVec2::new(100, 100), 4096, shop, &mut Boxes, inbox);
        };
        draw(&mut shop, &mut inbox);
        assert_eq!(inbox.cmds.len(), 2);
        // Still the same step of the animation.
        shop.time = 0.09;
        draw(&mut shop, &mut inbox);
        assert!(inbox.cmds.is_empty());
        shop.time = 0.25;
        draw(&mut shop, &mut inbox);
        assert!(matches!(
            &inbox.cmds[..],
            [GpuCmd::ImagePart { origin: UVec2::ZERO, rgba, .. }] if rgba[0] == 2
        ));
        assert_eq!(shop.asked, 2);
    }

    #[test]
    fn unknown_items_are_counted_and_empty_slots_are_nothing() {
        let mut hud = Hud::<char>::new();
        let mut shop = Shop::default();
        let mut empty = slot("cube", 50.0, 32.0);
        if let DrawCmd::Item { stack, .. } = &mut empty {
            stack.count = 0;
        }
        let list = [slot("what", 0.0, 32.0), empty];
        let mut inbox = GpuInbox::default();
        hud.draw(&list, UVec2::new(100, 100), 4096, &mut shop, &mut Boxes, &mut inbox);
        assert_eq!(hud.skipped(), Skipped { items: 1, models: 0, minimaps: 0 });
        assert!(inbox.ui.take().unwrap().batches.is_empty());
        // It is asked again in every frame: the definitions may arrive any time.
        hud.draw(&list, UVec2::new(100, 100), 4096, &mut shop, &mut Boxes, &mut inbox);
        assert_eq!(shop.asked, 2);
    }

    #[test]
    fn pictures_that_are_not_shown_make_room() {
        let mut hud = Hud::<char>::new();
        let mut shop = Shop::default();
        let mut inbox = GpuInbox::default();
        let list = [slot("cube", 0.0, 32.0)];
        hud.draw(&list, UVec2::new(100, 100), 4096, &mut shop, &mut Boxes, &mut inbox);
        assert_eq!(hud.item_pictures.counts(), (1, 1));
        inbox.cmds.clear();
        for _ in 0..700 {
            hud.draw(&[], UVec2::new(100, 100), 4096, &mut shop, &mut Boxes, &mut inbox);
        }
        assert_eq!(hud.item_pictures.counts(), (0, 0));
        assert!(matches!(&inbox.cmds[..], [GpuCmd::DropImage { id: ITEM_IMAGES }]));
    }

    #[test]
    fn huge_slots_show_a_smaller_picture_stretched() {
        let mut hud = Hud::<char>::new();
        let mut shop = Shop::default();
        let mut inbox = GpuInbox::default();
        let list = [DrawCmd::Item {
            stack: ItemStack { name: "cube".into(), count: 1, ..Default::default() },
            rect: Rect::new(Vec2::new(-1e12, -4000.0), Vec2::new(1e12, 4000.0)),
            rotation: ruanti_types::ItemRotation::None,
        }];
        hud.draw(&list, UVec2::new(100, 100), 4096, &mut shop, &mut Boxes, &mut inbox);
        // As wide as an `i32` can say, and 8000 high: drawn 512 wide and one texel high.
        assert!(matches!(
            &inbox.cmds[..],
            [GpuCmd::Image { size: page, .. }, GpuCmd::ImagePart { size: cell, rgba, .. }]
                if *page == UVec2::new(1024, 1024) && *cell == UVec2::new(512, 1) && rgba.len() == 2048
        ));
        assert_eq!(inbox.ui.take().unwrap().batches.len(), 1);
        // A graphics card with small textures gets small pictures.
        hud.invalidate_items(&mut inbox.cmds);
        inbox.cmds.clear();
        hud.draw(&[slot("cube", 0.0, 64.0)], UVec2::new(100, 100), 32, &mut shop, &mut Boxes, &mut inbox);
        assert!(matches!(
            &inbox.cmds[..],
            [GpuCmd::Image { size: page, .. }, GpuCmd::ImagePart { size: cell, .. }]
                if *page == UVec2::splat(32) && *cell == UVec2::splat(32)
        ));
    }

    #[test]
    fn specials_are_counted_not_drawn() {
        let mut hud = Hud::<char>::new();
        let list = [DrawCmd::Minimap { rect: Rect::new(Vec2::ZERO, Vec2::splat(10.0)) }];
        let mut inbox = GpuInbox::default();
        hud.draw(&list, UVec2::new(100, 100), 4096, &mut OneImage(0), &mut Boxes, &mut inbox);
        assert_eq!(hud.skipped(), Skipped { items: 0, models: 0, minimaps: 1 });
        assert!(inbox.ui.unwrap().batches.is_empty());
    }
}
