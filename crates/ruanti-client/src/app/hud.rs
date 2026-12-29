//! The 2D layer and what it is made of: a draw list from the game, the fonts, and the images
//! that texture strings name.
use super::page::Page;
use crate::gpu::Gpu;
use crate::hud::{Hud, Skipped};
use crate::itemart::{ItemArtist, ItemWorld};
use crate::pictures::{Painter, Pictures};
use bevy::prelude::*;
use ruanti_gui::font::{Fonts, GlyphKey};
use ruanti_types::{DrawList, FontStyle};

pub use crate::media::Media;

/// What is drawn over the world. The game replaces `list` whenever it likes.
#[derive(Resource, Default)]
pub struct HudLayer {
    pub list: DrawList,
    pub fonts: Fonts,
    hud: Hud<GlyphKey>,
    /// `list` with the game's own pictures in the place of what only the game can draw,
    /// when it has such things.
    shown: DrawList,
    /// Names of the game's pictures that have changed.
    stale: Vec<String>,
    epoch: u32,
    /// The definitions the pictures of items were made from.
    items_seen: Option<ItemWorld>,
    /// What the last list asked for that cannot be drawn yet.
    pub skipped: Skipped,
    fallback_asked: bool,
}

impl HudLayer {
    /// Images made from these texture strings are out of date.
    pub fn invalidate<'a>(&mut self, names: impl IntoIterator<Item = &'a str>, gpu: &Gpu) {
        self.hud.invalidate(names, &mut gpu.lock().cmds);
    }

    /// Every image is out of date, for example after all media was replaced.
    pub fn invalidate_all(&mut self, gpu: &Gpu) {
        self.hud.reset(&mut gpu.lock().cmds);
    }
}

/// Font files below the page's folder, in the order they are fetched: what most text needs
/// first.
const FONT_FILES: [(&str, &str); 8] = [
    ("font:regular", "fonts/Arimo-Regular.ttf"),
    ("font:mono", "fonts/Cousine-Regular.ttf"),
    ("font:bold", "fonts/Arimo-Bold.ttf"),
    ("font:italic", "fonts/Arimo-Italic.ttf"),
    ("font:bold_italic", "fonts/Arimo-BoldItalic.ttf"),
    ("font:mono_bold", "fonts/Cousine-Bold.ttf"),
    ("font:mono_italic", "fonts/Cousine-Italic.ttf"),
    ("font:mono_bold_italic", "fonts/Cousine-BoldItalic.ttf"),
];

/// The font for scripts that the others lack, Chinese, Japanese and Korean among them. It is
/// several megabytes, so it is only fetched once a text asks for it.
const FALLBACK_FONT: (&str, &str) = ("font:fallback", "fonts/DroidSansFallbackFull.ttf");

/// Whether a character is beyond what Arimo and Cousine cover: Latin, Greek, Cyrillic,
/// Hebrew, and the common signs and symbols.
fn needs_fallback(c: char) -> bool {
    matches!(c as u32, 0x0600..=0x1DFF | 0x2E80..=0xD7FF | 0xF900..=0xFAFF | 0xFE30..=0xFFEF | 0x1_0000..)
}

/// The pack with Luanti's own images, in the format of [`crate::textures::read_pack`].
const BASE_PACK: (&str, &str) = ("base", "base.pack");

fn style_of(tag: &str) -> Option<FontStyle> {
    let name = tag.strip_prefix("font:")?;
    Some(FontStyle {
        mono: name.starts_with("mono"),
        bold: name.contains("bold"),
        italic: name.contains("italic"),
    })
}

fn fetch_first(page: NonSend<Page>) {
    page.fetch(FONT_FILES[0].0, FONT_FILES[0].1);
    page.fetch(BASE_PACK.0, BASE_PACK.1);
}

/// Takes in fonts and the base pack as they arrive. The fonts come one after the other, so
/// that they do not hold up what the game itself loads.
fn take_files(
    page: NonSend<Page>,
    mut layer: ResMut<HudLayer>,
    mut media: ResMut<Media>,
    gpu: Res<Gpu>,
) {
    for file in page.take_downloads(|tag| tag == BASE_PACK.0 || tag.starts_with("font:")) {
        // A font that is missing must not keep the others from coming.
        if let Some(next) = FONT_FILES.iter().skip_while(|f| f.0 != file.tag).nth(1) {
            page.fetch(next.0, next.1);
        }
        let data = match file.result {
            Ok(data) => data,
            Err(e) => {
                log::warn!("{e}");
                continue;
            }
        };
        if file.tag == BASE_PACK.0 {
            match crate::textures::read_pack(&data) {
                Ok(files) => {
                    for (name, contents) in files {
                        media.source.insert_base(name, contents.to_vec());
                    }
                    media.base_loaded = true;
                    layer.invalidate_all(&gpu);
                }
                Err(e) => log::warn!("the pack of Luanti's own images is damaged: {e}"),
            }
        } else if let Some(style) = style_of(&file.tag) {
            let result = if file.tag == "font:fallback" {
                layer.fonts.set_fallback(data)
            } else {
                layer.fonts.set_font(style, data)
            };
            if let Err(e) = result {
                log::warn!("{}: {e}", file.tag);
            }
        }
    }
}

fn draw(mut layer: ResMut<HudLayer>, mut media: ResMut<Media>, gpu: Res<Gpu>, page: NonSend<Page>) {
    if !layer.fallback_asked {
        let foreign = layer.list.iter().any(|cmd| match cmd {
            ruanti_types::DrawCmd::Text { text, .. } => text.chars().any(needs_fallback),
            _ => false,
        });
        if foreign {
            layer.fallback_asked = true;
            page.fetch(FALLBACK_FONT.0, FALLBACK_FONT.1);
        }
    }
    let mut inbox = gpu.lock();
    let Some(limits) = inbox.limits else { return };
    let size = glam::UVec2::new(inbox.stats.width, inbox.stats.height);
    let layer = &mut *layer;
    if layer.epoch != inbox.epoch {
        layer.epoch = inbox.epoch;
        layer.hud.reset(&mut inbox.cmds);
    }
    if size.min_element() == 0 {
        return;
    }
    let media = &mut *media;
    let same = match (&layer.items_seen, &media.items) {
        (Some(seen), Some(now)) => seen.same(now),
        (None, None) => true,
        _ => false,
    };
    if !same {
        layer.items_seen = media.items.clone();
        layer.hud.invalidate_items(&mut inbox.cmds);
    }
    let mut fonts = &layer.fonts;
    // The minimap and the models of forms are the game's own pictures: images take their
    // place in the list.
    let list = if Pictures::concerns(&layer.list) {
        media.pictures.rewrite(&layer.list, &mut layer.shown, &mut layer.stale);
        layer.hud.refresh(layer.stale.iter().map(String::as_str));
        &layer.shown
    } else {
        media.pictures.nothing_shown();
        &layer.list
    };
    let artist = ItemArtist {
        source: &mut media.source,
        textures: media.nodes.as_mut(),
        world: media.items.as_ref(),
        time: media.time,
    };
    let mut painter = Painter { artist, pictures: &mut media.pictures, models: &media.models };
    layer.hud.draw(list, size, limits.texture_size, &mut painter, &mut fonts, &mut inbox);
    layer.skipped = layer.hud.skipped();
    // Drawing an item can ask for a tile that no node on the screen has used so far.
    if let Some(nodes) = &mut media.nodes {
        nodes.flush(&mut inbox.cmds);
    }
}

pub struct HudPlugin;

impl Plugin for HudPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<HudLayer>()
            .init_resource::<Media>()
            .add_systems(Startup, fetch_first)
            .add_systems(PreUpdate, take_files)
            .add_systems(Last, draw);
    }
}
