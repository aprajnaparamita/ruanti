//! Glyphs from the GUI's fonts.
use super::{GlyphImage, GlyphSource};
use glam::IVec2;
use ruanti_gui::font::{Font, Fonts, GlyphKey};
use ruanti_types::FontStyle;

impl GlyphSource for &Fonts {
    type Key = GlyphKey;

    fn layout(&mut self, text: &str, size: f32, font: FontStyle, out: &mut Vec<(GlyphKey, IVec2)>) {
        let glyphs = Fonts::layout(self, Font::from_draw(size, font), text);
        out.extend(glyphs.into_iter().map(|g| (g.key, g.pen)));
    }

    fn rasterize(&mut self, key: GlyphKey) -> Option<GlyphImage> {
        let bitmap = Fonts::rasterize(self, key)?;
        Some(GlyphImage { size: bitmap.size, offset: bitmap.offset(), alpha: bitmap.alpha })
    }
}

impl GlyphSource for Fonts {
    type Key = GlyphKey;

    fn layout(&mut self, text: &str, size: f32, font: FontStyle, out: &mut Vec<(GlyphKey, IVec2)>) {
        GlyphSource::layout(&mut &*self, text, size, font, out);
    }

    fn rasterize(&mut self, key: GlyphKey) -> Option<GlyphImage> {
        GlyphSource::rasterize(&mut &*self, key)
    }
}
