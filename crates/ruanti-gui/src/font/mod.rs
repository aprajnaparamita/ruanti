//! Font metrics, line layout and glyph bitmaps.
//!
//! Layout works in whole pixels with hinted advances, the way Luanti uses FreeType, so
//! text is exactly as wide here as it is there. The renderer must place glyphs with
//! [`Fonts::layout`] and draw them from [`Fonts::rasterize`].
mod face;

use face::{Face, Glyph, Sized};
use ruanti_types::{DrawCmd, DrawList, FontStyle, IVec2, UVec2, Vec2};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::text::EnrichedString;

pub const DEFAULT_FONT_SIZE: u32 = 16;

#[derive(Debug, thiserror::Error)]
pub enum FontError {
    #[error("not a usable font: {0}")]
    Parse(String),
    #[error("broken WOFF file")]
    Woff,
    #[error("unknown media font name {0:?}")]
    UnknownName(String),
    #[error("not a TrueType or WOFF file")]
    Magic,
}

/// The font related client settings.
#[derive(Clone, Debug, PartialEq)]
pub struct FontSettings {
    pub font_size: u32,
    pub mono_font_size: u32,
    pub bold: bool,
    pub italic: bool,
    /// Offset of the text shadow in pixels; 0 turns it off.
    pub shadow: u32,
    pub shadow_alpha: u8,
    /// Display density times `gui_scaling`.
    pub scale: f32,
    /// Round pixel sizes to a multiple, for bitmap-like fonts.
    pub size_divisible_by: u32,
    pub mono_size_divisible_by: u32,
}

impl Default for FontSettings {
    fn default() -> Self {
        FontSettings {
            font_size: DEFAULT_FONT_SIZE,
            mono_font_size: DEFAULT_FONT_SIZE,
            bold: false,
            italic: false,
            shadow: 1,
            shadow_alpha: 127,
            scale: 1.0,
            size_divisible_by: 1,
            mono_size_divisible_by: 1,
        }
    }
}

/// A font request in unscaled units. `size: None` means the user's default size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FontSpec {
    pub size: Option<u32>,
    pub style: FontStyle,
}

/// A concrete font: style and size in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Font {
    pub px: u32,
    pub style: FontStyle,
}

impl Font {
    /// The font of a [`DrawCmd::Text`].
    pub fn from_draw(size: f32, style: FontStyle) -> Font {
        Font { px: size.round().clamp(1.0, 500.0) as u32, style }
    }
}

/// Identifies one bitmap for a texture atlas. Never reused for another image, even when
/// fonts are replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    face: u32,
    px: u16,
    glyph: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GlyphBitmap {
    pub size: UVec2,
    /// From the pen position to the left edge.
    left: i32,
    /// From the baseline up to the top edge.
    top: i32,
    /// Opacity, row by row, one byte per pixel.
    pub alpha: Vec<u8>,
}

/// Where to put the top-left corner of a glyph's bitmap, relative to the line box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlacedGlyph {
    pub key: GlyphKey,
    /// Pen position; add [`GlyphBitmap::offset`] for the bitmap corner.
    pub pen: IVec2,
}

impl GlyphBitmap {
    /// Bitmap corner relative to [`PlacedGlyph::pen`].
    pub fn offset(&self) -> IVec2 {
        IVec2::new(self.left, -self.top)
    }
}

struct LoadedFace {
    id: u32,
    face: Face,
}

#[derive(Default)]
struct Cache {
    faces: Vec<LoadedFace>,
    sized: HashMap<(u32, u32), Sized>,
    next_id: u32,
}

/// All fonts and the caches around them.
pub struct Fonts {
    settings: FontSettings,
    local: HashMap<FontStyle, u32>,
    media: HashMap<FontStyle, u32>,
    fallback: Option<u32>,
    cache: Mutex<Cache>,
}

/// Up to two faces to look a character up in, the first being the one asked for.
type Chain = [Option<u32>; 2];

impl Cache {
    fn sized(&mut self, id: u32, px: u32) -> Option<(&Face, &mut Sized)> {
        let face = &self.faces.iter().find(|f| f.id == id)?.face;
        Some((face, self.sized.entry((id, px)).or_insert_with(|| face.at_size(px))))
    }

    fn glyph(&mut self, chain: Chain, px: u32, c: char) -> Option<(usize, Glyph)> {
        chain.iter().enumerate().find_map(|(i, id)| {
            let (face, sized) = self.sized((*id)?, px)?;
            Some((i, face.glyph(sized, c)?))
        })
    }

    fn width(&mut self, chain: Chain, px: u32, c: char) -> i32 {
        if let Some((_, g)) = self.glyph(chain, px, c) {
            return g.advance;
        }
        let ascender = self.metrics(chain, px, true).0;
        if c >= '\u{2000}' { ascender } else { ascender / 2 }
    }

    /// Ascender and line height. `last` asks for the fallback font's instead.
    fn metrics(&mut self, chain: Chain, px: u32, last: bool) -> (i32, i32) {
        let id = if last { chain[1].or(chain[0]) } else { chain[0].or(chain[1]) };
        match id.and_then(|id| self.sized(id, px)) {
            Some((_, s)) => (s.ascender, s.line_height),
            // No font at all yet: something plausible, so that layout still works.
            None => (px as i32, px as i32 * 9 / 8 + 1),
        }
    }

    fn kerning(&mut self, chain: Chain, px: u32, prev: Option<char>, c: char) -> i32 {
        let (Some(prev), Some((i, g))) = (prev, self.glyph(chain, px, c)) else { return 0 };
        let Some((face, sized)) = chain[i].and_then(|id| self.sized(id, px)) else { return 0 };
        let left = face.glyph(sized, prev).map_or(0, |g| g.id);
        face.kerning(px, left, g.id)
    }

    fn remove(&mut self, id: u32) {
        self.faces.retain(|f| f.id != id);
        self.sized.retain(|k, _| k.0 != id);
    }
}

impl Default for Fonts {
    fn default() -> Self {
        Self::new(FontSettings::default())
    }
}

impl Fonts {
    pub fn new(settings: FontSettings) -> Self {
        Fonts {
            settings,
            local: HashMap::new(),
            media: HashMap::new(),
            fallback: None,
            cache: Mutex::default(),
        }
    }

    fn cache(&self) -> MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn settings(&self) -> &FontSettings {
        &self.settings
    }

    pub fn set_settings(&mut self, settings: FontSettings) {
        if self.settings != settings {
            self.settings = settings;
            self.cache().sized.clear();
        }
    }

    fn load(&mut self, data: Vec<u8>) -> Result<u32, FontError> {
        let face = Face::new(data)?;
        let mut cache = self.cache();
        let id = cache.next_id;
        cache.next_id += 1;
        cache.faces.push(LoadedFace { id, face });
        Ok(id)
    }

    /// Set the client's own font for a style.
    pub fn set_font(&mut self, style: FontStyle, data: Vec<u8>) -> Result<(), FontError> {
        let id = self.load(data)?;
        if let Some(old) = self.local.insert(style, id) {
            self.cache().remove(old);
        }
        Ok(())
    }

    /// Set the font used for characters the others lack.
    pub fn set_fallback(&mut self, data: Vec<u8>) -> Result<(), FontError> {
        let id = self.load(data)?;
        if let Some(old) = self.fallback.replace(id) {
            self.cache().remove(old);
        }
        Ok(())
    }

    /// Use a font the server sent, named as in the media announcement (`regular`,
    /// `mono_bold`, ...). The first one sent for a name stays.
    pub fn set_media_font(&mut self, name: &str, data: Vec<u8>) -> Result<(), FontError> {
        let (mono, rest) = match name.strip_prefix("mono") {
            Some("") => (true, "regular"),
            Some(r) => (true, r.strip_prefix('_').unwrap_or("?")),
            None => (false, name),
        };
        let (bold, italic) = match rest {
            "regular" if !mono || name == "mono" => (false, false),
            "bold" => (true, false),
            "italic" => (false, true),
            "bold_italic" => (true, true),
            _ => return Err(FontError::UnknownName(name.to_owned())),
        };
        if !data.starts_with(b"wOFF") && !data.starts_with(&[0, 1, 0, 0, 0]) {
            return Err(FontError::Magic);
        }
        let style = FontStyle { mono, bold, italic };
        if !self.media.contains_key(&style) {
            let id = self.load(data)?;
            self.media.insert(style, id);
        }
        Ok(())
    }

    pub fn clear_media_fonts(&mut self) {
        for id in std::mem::take(&mut self.media).into_values() {
            self.cache().remove(id);
        }
    }

    fn chain(&self, style: FontStyle) -> Chain {
        // Fonts arrive over the network; until a style is there its closest relative
        // stands in.
        let regular = FontStyle { bold: false, italic: false, ..style };
        let id = self
            .media
            .get(&style)
            .or_else(|| self.local.get(&style))
            .or_else(|| self.local.get(&regular))
            .or_else(|| self.local.get(&FontStyle::default()));
        [id.copied(), self.fallback]
    }

    /// Turn a request into a concrete font, applying defaults, scale and limits.
    pub fn font(&self, spec: FontSpec) -> Font {
        let s = &self.settings;
        let (default, div) = if spec.style.mono {
            (s.mono_font_size, s.mono_size_divisible_by)
        } else {
            (s.font_size, s.size_divisible_by)
        };
        let size = spec.size.unwrap_or_else(|| default.clamp(5, 72));
        let mut px = (size as f32 * s.scale).clamp(1.0, 500.0) as u32;
        if div > 1 {
            px = ((px as f32 / div as f32).round() as u32 * div).max(div);
        }
        Font { px, style: spec.style }
    }

    /// The font of ordinary GUI text.
    pub fn default_font(&self) -> Font {
        self.default_style(false)
    }

    pub fn default_mono(&self) -> Font {
        self.default_style(true)
    }

    fn default_style(&self, mono: bool) -> Font {
        let style = FontStyle { mono, bold: self.settings.bold, italic: self.settings.italic };
        self.font(FontSpec { size: None, style })
    }

    /// Default size in unscaled units.
    pub fn default_size(&self, mono: bool) -> u32 {
        if mono { self.settings.mono_font_size } else { self.settings.font_size }.clamp(5, 72)
    }

    pub fn line_height(&self, f: Font) -> i32 {
        self.cache().metrics(self.chain(f.style), f.px, false).1
    }

    /// Distance from the top of the line box to the baseline.
    pub fn ascender(&self, f: Font) -> i32 {
        self.cache().metrics(self.chain(f.style), f.px, false).0
    }

    pub fn char_width(&self, f: Font, c: char) -> i32 {
        self.cache().width(self.chain(f.style), f.px, c)
    }

    /// Extra space between two neighbouring characters.
    pub fn kerning(&self, f: Font, prev: char, c: char) -> i32 {
        self.cache().kerning(self.chain(f.style), f.px, Some(prev), c)
    }

    /// Width of the widest line and height of all lines together.
    pub fn dimension(&self, f: Font, text: impl IntoIterator<Item = char>) -> IVec2 {
        let chain = self.chain(f.style);
        let mut cache = self.cache();
        let line_height = cache.metrics(chain, f.px, false).1;
        let mut size = IVec2::new(0, line_height);
        let (mut width, mut prev) = (0i32, None);
        let mut after_cr = false;
        for c in text {
            let newline = c == '\r' || c == '\n';
            if newline {
                if !(c == '\n' && after_cr) {
                    size.y = size.y.saturating_add(line_height);
                    size.x = size.x.max(width);
                    width = 0;
                    prev = None;
                }
            } else {
                width = width
                    .saturating_add(cache.kerning(chain, f.px, prev, c))
                    .saturating_add(cache.width(chain, f.px, c));
                prev = Some(c);
            }
            after_cr = c == '\r';
        }
        size.x = size.x.max(width);
        size
    }

    pub fn width(&self, f: Font, text: impl IntoIterator<Item = char>) -> i32 {
        self.dimension(f, text).x
    }

    /// Index of the character at a horizontal position, or `None` past the end.
    pub fn char_from_pos(&self, f: Font, text: impl IntoIterator<Item = char>, x: i32) -> Option<usize> {
        let chain = self.chain(f.style);
        let mut cache = self.cache();
        let (mut at, mut prev) = (0i32, None);
        text.into_iter().position(|c| {
            at = at
                .saturating_add(cache.width(chain, f.px, c))
                .saturating_add(cache.kerning(chain, f.px, prev, c));
            prev = Some(c);
            at >= x
        })
    }

    /// Pen offset of every character of one line, as Luanti draws it. Kerning before
    /// spaces is skipped, unlike in [`Fonts::dimension`].
    fn pens(&self, f: Font, line: impl IntoIterator<Item = char>) -> Vec<(i32, Option<(usize, Glyph)>)> {
        let chain = self.chain(f.style);
        let mut cache = self.cache();
        let (mut x, mut prev) = (0i32, None);
        line.into_iter()
            .map(|c| {
                let glyph = if c == ' ' { None } else { cache.glyph(chain, f.px, c) };
                if glyph.is_some() {
                    x = x.saturating_add(cache.kerning(chain, f.px, prev, c));
                }
                let at = x;
                x = x.saturating_add(cache.width(chain, f.px, c));
                prev = Some(c);
                (at, glyph)
            })
            .collect()
    }

    /// Glyphs of one line of text, relative to the top-left of its line box.
    pub fn layout(&self, f: Font, line: &str) -> Vec<PlacedGlyph> {
        let chain = self.chain(f.style);
        let pens = self.pens(f, line.chars());
        let mut cache = self.cache();
        let baseline = [cache.metrics(chain, f.px, false).0, cache.metrics(chain, f.px, true).0];
        pens.into_iter()
            .filter_map(|(x, g)| {
                let (i, g) = g?;
                // Luanti draws fallback glyphs one pixel up and left.
                let shift = i as i32;
                Some(PlacedGlyph {
                    key: GlyphKey { face: chain[i]?, px: f.px as u16, glyph: g.id },
                    pen: IVec2::new(x - shift, baseline[i] - shift),
                })
            })
            .collect()
    }

    /// The bitmap of a glyph, or `None` when it is blank.
    pub fn rasterize(&self, key: GlyphKey) -> Option<GlyphBitmap> {
        let mut cache = self.cache();
        let (face, sized) = cache.sized(key.face, u32::from(key.px))?;
        face.rasterize(sized, key.glyph)
    }

    /// Emit text with its shadow. Line breaks start new lines below; each run of one
    /// colour becomes one command.
    pub fn draw(&self, out: &mut DrawList, f: Font, text: &EnrichedString, pos: IVec2) {
        self.draw_centered(out, f, text, pos, None);
    }

    /// As [`Fonts::draw`], with every line centred in `width` when given.
    pub fn draw_centered(
        &self,
        out: &mut DrawList,
        f: Font,
        text: &EnrichedString,
        pos: IVec2,
        width: Option<i32>,
    ) {
        if text.is_empty() {
            return;
        }
        let line_height = self.line_height(f);
        // The block is centred as a whole: every line starts at the same place.
        let x = pos.x
            + width.map_or(0, |w| (w - self.width(f, text.chars().iter().copied())) / 2);
        let mut y = pos.y;
        for line in text.lines() {
            // A carriage return only breaks lines in files from old systems.
            let pens = self.pens(f, line.chars().iter().copied());
            for (start, chars, color) in line.runs() {
                if color.a() == 0 || chars.iter().all(|c| *c == ' ') {
                    continue;
                }
                let run: String = chars.iter().filter(|c| **c != '\r').collect();
                let at = IVec2::new(x + pens[start].0, y);
                let mut push = |at: IVec2, color| {
                    out.push(DrawCmd::Text {
                        text: run.clone(),
                        pos: at.as_vec2(),
                        size: f.px as f32,
                        font: f.style,
                        color,
                    });
                };
                if self.settings.shadow > 0 {
                    let a = (f32::from(self.settings.shadow_alpha) * f32::from(color.a()) / 255.0).round();
                    let shadow = ruanti_types::Color::argb(a as u8, 0, 0, 0);
                    push(at + self.settings.shadow as i32, shadow);
                }
                push(at, color);
            }
            y += line_height;
        }
    }

    /// Draw plain text in one colour.
    pub fn draw_plain(&self, out: &mut DrawList, f: Font, text: &str, pos: IVec2, color: ruanti_types::Color) {
        let mut e = EnrichedString::plain(text);
        e.set_default_color(color);
        self.draw(out, f, &e, pos);
    }

    /// Size of a line of text as the renderer will draw it.
    pub fn measure(&self, size: f32, style: FontStyle, text: &str) -> Vec2 {
        self.dimension(Font::from_draw(size, style), text.chars()).as_vec2()
    }
}

#[cfg(test)]
mod tests;
