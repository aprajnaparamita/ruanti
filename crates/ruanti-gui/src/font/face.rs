use super::{FontError, GlyphBitmap};
use ab_glyph_rasterizer::{Rasterizer, point};
use ruanti_types::IVec2;
use skrifa::outline::pen::{ControlBoundsPen, NullPen, OutlinePen};
use skrifa::outline::{DrawSettings, Engine, GlyphStyles, HintingInstance, HintingOptions};
use skrifa::raw::{TableProvider, types::Tag};
use skrifa::{FontRef, GlyphId, MetadataProvider, prelude::Size};
use std::cmp::Ordering;
use std::collections::HashMap;

/// Widest or tallest glyph bitmap, in pixels. Only broken fonts exceed it.
const MAX_BITMAP: i32 = 4096;
/// Largest font file accepted once unpacked.
const MAX_FONT_BYTES: usize = 64 << 20;

/// A `kern` subtable that applies to horizontal text: a sorted pair list in the file.
struct KernPairs {
    at: usize,
    count: usize,
    /// Replaces what earlier subtables gave instead of adding to it.
    replaces: bool,
}

/// One font file.
pub(super) struct Face {
    data: Vec<u8>,
    kern: Vec<KernPairs>,
    /// Derived once per file for fonts without their own hinting program.
    autohint: Option<GlyphStyles>,
    units_per_em: i32,
    ascender: i32,
    height: i32,
}

/// A face at one pixel size, with the numbers FreeType derives for it.
pub(super) struct Sized {
    px: u32,
    pub ascender: i32,
    pub line_height: i32,
    hinting: Option<HintingInstance>,
    glyphs: HashMap<char, Option<Glyph>>,
}

#[derive(Clone, Copy)]
pub(super) struct Glyph {
    pub id: u32,
    pub advance: i32,
}

/// `FT_MulFix`: multiply by a 16.16 number, rounding halves away from zero.
fn mul_fix(a: i32, scale: i64) -> i32 {
    let v = i64::from(a) * scale;
    let r = (v.abs() + 0x8000) >> 16;
    (if v < 0 { -r } else { r }) as i32
}

fn be16(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(d.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

fn be32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// Unpack a WOFF file into the plain font it wraps.
fn unpack_woff(d: &[u8]) -> Option<Vec<u8>> {
    let tables = usize::from(be16(d, 12)?);
    let mut dir = Vec::with_capacity(12 + 16 * tables);
    dir.extend_from_slice(d.get(4..8)?);
    dir.extend_from_slice(d.get(12..14)?);
    dir.extend_from_slice(&[0; 6]);
    let mut body = Vec::new();
    for t in 0..tables {
        let e = 44 + 20 * t;
        let (off, packed, len) = (be32(d, e + 4)? as usize, be32(d, e + 8)? as usize, be32(d, e + 12)? as usize);
        let src = d.get(off..off.checked_add(packed)?)?;
        let start = 12 + 16 * tables + body.len();
        if start.checked_add(len)? > MAX_FONT_BYTES {
            return None;
        }
        if packed < len {
            let t = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(src, len).ok()?;
            if t.len() != len {
                return None;
            }
            body.extend(t);
        } else {
            body.extend_from_slice(src.get(..len)?);
        }
        dir.extend_from_slice(d.get(e..e + 4)?);
        dir.extend_from_slice(d.get(e + 16..e + 20)?);
        dir.extend_from_slice(&(start as u32).to_be_bytes());
        dir.extend_from_slice(&(len as u32).to_be_bytes());
        body.resize(body.len().next_multiple_of(4), 0);
    }
    dir.extend(body);
    Some(dir)
}

fn kern_pairs(font: &FontRef, data: &[u8]) -> Vec<KernPairs> {
    let Some(table) = font.data_for_tag(Tag::new(b"kern")) else { return Vec::new() };
    let table = table.as_bytes();
    let base = table.as_ptr() as usize - data.as_ptr() as usize;
    let mut out = Vec::new();
    let mut at = 4;
    let count = be16(table, 2).unwrap_or(0).min(32);
    for _ in 0..count {
        let (Some(len), Some(coverage)) = (be16(table, at + 2), be16(table, at + 4)) else { break };
        // FreeType stops at the first empty subtable. The bundled fallback font starts
        // with one, so its kerning is never used.
        let len = usize::from(len);
        if len <= 14 {
            break;
        }
        let end = (at + len).min(table.len());
        // Format 0, horizontal, kerning values rather than minimums.
        if coverage >> 8 == 0 && coverage & 3 == 1 && let Some(pairs) = be16(table, at + 6) {
            out.push(KernPairs {
                at: base + at + 14,
                count: usize::from(pairs).min(end.saturating_sub(at + 14) / 6),
                replaces: coverage & 8 != 0,
            });
        }
        at = end;
    }
    out
}

impl Face {
    pub fn new(data: Vec<u8>) -> Result<Face, FontError> {
        let data = if data.starts_with(b"wOFF") {
            unpack_woff(&data).ok_or(FontError::Woff)?
        } else {
            data
        };
        let font = FontRef::new(&data).map_err(|e| FontError::Parse(e.to_string()))?;
        let head = font.head().map_err(|e| FontError::Parse(e.to_string()))?;
        let hhea = font.hhea().map_err(|e| FontError::Parse(e.to_string()))?;
        let units_per_em = i32::from(head.units_per_em());
        if units_per_em < 16 {
            return Err(FontError::Parse("bad units per em".into()));
        }
        // Same preference as FreeType: typographic metrics only when the font asks for
        // them, then `hhea`, then `OS/2`.
        let mut v = [
            hhea.ascender().to_i16(),
            hhea.descender().to_i16(),
            hhea.line_gap().to_i16(),
        ]
        .map(i32::from);
        if let Ok(os2) = font.os2() {
            let typo =
                [os2.s_typo_ascender(), os2.s_typo_descender(), os2.s_typo_line_gap()].map(i32::from);
            if os2.fs_selection().bits() & 0x80 != 0 || v[..2] == [0, 0] && typo[..2] != [0, 0] {
                v = typo;
            } else if v[..2] == [0, 0] {
                v = [i32::from(os2.us_win_ascent()), -i32::from(os2.us_win_descent()), 0];
            }
        }
        let outlines = font.outline_glyphs();
        let autohint = (!outlines.prefer_interpreter()).then(|| GlyphStyles::new(&outlines));
        Ok(Face {
            kern: kern_pairs(&font, &data),
            autohint,
            units_per_em,
            ascender: v[0],
            height: v[0] - v[1] + v[2],
            data,
        })
    }

    fn font(&self) -> Option<FontRef<'_>> {
        FontRef::new(&self.data).ok()
    }

    fn scale(&self, px: u32) -> i64 {
        // `FT_DivFix(px * 64, units_per_em)`
        let em = i64::from(self.units_per_em);
        ((i64::from(px) << 22) + em / 2) / em
    }

    pub fn at_size(&self, px: u32) -> Sized {
        let scale = self.scale(px);
        let ascender = (mul_fix(self.ascender, scale) + 63) >> 6;
        let height = (mul_fix(self.height, scale) + 32) >> 6;
        let hinting = self.font().and_then(|f| {
            let engine = match &self.autohint {
                Some(styles) => Engine::Auto(Some(styles.clone())),
                None => Engine::AutoFallback,
            };
            let options = HintingOptions { engine, ..Default::default() };
            HintingInstance::new(
                &f.outline_glyphs(),
                Size::new(px as f32),
                skrifa::instance::LocationRef::default(),
                options,
            )
            .inspect_err(|e| log::warn!("font hinting unavailable: {e}"))
            .ok()
        });
        Sized {
            px,
            ascender: ascender.max(1),
            line_height: (height + 1).max(1),
            hinting,
            glyphs: HashMap::new(),
        }
    }

    fn draw(&self, size: &Sized, id: u32, pen: &mut impl OutlinePen) -> Option<f32> {
        let glyph = self.font()?.outline_glyphs().get(GlyphId::new(id))?;
        let hinted = size
            .hinting
            .as_ref()
            .and_then(|h| glyph.draw(DrawSettings::hinted(h, false), pen).ok());
        match hinted {
            Some(m) => m.advance_width,
            None => glyph.draw(Size::new(size.px as f32), pen).ok()?.advance_width,
        }
    }

    /// The glyph for a character, or `None` when the font has none.
    pub fn glyph(&self, size: &mut Sized, c: char) -> Option<Glyph> {
        if let Some(g) = size.glyphs.get(&c) {
            return *g;
        }
        let glyph = self.font().and_then(|f| {
            let id = f.charmap().map(c).filter(|g| g.to_u32() != 0)?;
            let advance = self.draw(size, id.to_u32(), &mut NullPen).unwrap_or_else(|| {
                let units = f.glyph_metrics(Size::unscaled(), skrifa::instance::LocationRef::default());
                let w = units.advance_width(id).unwrap_or(0.0);
                (w * size.px as f32 / self.units_per_em as f32).round()
            });
            Some(Glyph { id: id.to_u32(), advance: advance as i32 })
        });
        size.glyphs.insert(c, glyph);
        glyph
    }

    /// Kerning in whole pixels, rounded and damped at small sizes like FreeType does.
    pub fn kerning(&self, px: u32, left: u32, right: u32) -> i32 {
        let key = left << 16 | right;
        if self.kern.is_empty() || left > 0xFFFF || right > 0xFFFF {
            return 0;
        }
        let find = |k: &KernPairs| {
            let (mut lo, mut hi) = (0, k.count);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let at = k.at + mid * 6;
                match be32(&self.data, at)?.cmp(&key) {
                    Ordering::Less => lo = mid + 1,
                    Ordering::Greater => hi = mid,
                    Ordering::Equal => return Some(i32::from(be16(&self.data, at + 4)? as i16)),
                }
            }
            None
        };
        let units = self.kern.iter().fold(0, |sum, k| match find(k) {
            Some(v) if k.replaces => v,
            Some(v) => sum + v,
            None => sum,
        });
        let mut v = i64::from(mul_fix(units, self.scale(px)));
        if px < 25 {
            v = (v.abs() * i64::from(px) + 12) / 25 * v.signum();
        }
        ((v + 32) >> 6) as i32
    }

    pub fn rasterize(&self, size: &Sized, id: u32) -> Option<GlyphBitmap> {
        let mut bounds = ControlBoundsPen::new();
        self.draw(size, id, &mut bounds)?;
        let b = bounds.bounding_box()?;
        let (x0, x1) = (b.x_min.floor() as i32, b.x_max.ceil() as i32);
        let (y0, y1) = (b.y_min.floor() as i32, b.y_max.ceil() as i32);
        let size_px = IVec2::new(x1.checked_sub(x0)?, y1.checked_sub(y0)?);
        if size_px.min_element() <= 0 || size_px.max_element() > MAX_BITMAP {
            return None;
        }
        let mut pen = RasterPen {
            r: Rasterizer::new(size_px.x as usize, size_px.y as usize),
            left: x0 as f32,
            top: y1 as f32,
            start: point(0.0, 0.0),
            at: point(0.0, 0.0),
        };
        self.draw(size, id, &mut pen)?;
        let mut alpha = vec![0; (size_px.x * size_px.y) as usize];
        pen.r.for_each_pixel(|i, v| {
            if let Some(a) = alpha.get_mut(i) {
                // FreeType counts coverage in 256 steps with a ceiling of 255, and
                // Luanti scales that by 255/256.
                let steps = (v * 256.0).clamp(0.0, 255.0) as u32;
                *a = (steps * 255 / 256) as u8;
            }
        });
        Some(GlyphBitmap { size: size_px.as_uvec2(), left: x0, top: y1, alpha })
    }
}

struct RasterPen {
    r: Rasterizer,
    left: f32,
    top: f32,
    start: ab_glyph_rasterizer::Point,
    at: ab_glyph_rasterizer::Point,
}

impl RasterPen {
    fn p(&self, x: f32, y: f32) -> ab_glyph_rasterizer::Point {
        point(x - self.left, self.top - y)
    }
}

impl OutlinePen for RasterPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.start = self.p(x, y);
        self.at = self.start;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.p(x, y);
        self.r.draw_line(self.at, p);
        self.at = p;
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let (c, p) = (self.p(cx, cy), self.p(x, y));
        self.r.draw_quad(self.at, c, p);
        self.at = p;
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        let (a, b, p) = (self.p(ax, ay), self.p(bx, by), self.p(x, y));
        self.r.draw_cubic(self.at, a, b, p);
        self.at = p;
    }
    fn close(&mut self) {
        self.r.draw_line(self.at, self.start);
        self.at = self.start;
    }
}
