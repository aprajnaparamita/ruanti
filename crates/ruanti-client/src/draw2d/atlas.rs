//! Glyph bitmaps packed into textures.
//!
//! Glyphs are only ever added while a frame is put together, so everything drawn in it stays
//! right. When the pages have filled up with glyphs that are no longer in use, the atlas starts
//! over between two frames and the glyphs still needed are rasterized again.
use super::GlyphImage;
use glam::{IVec2, UVec2};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hash, Hasher};

/// Width and height of a page. Every WebGL2 device can do 2048.
const PAGE: u32 = 1024;
/// Texture coordinate of the white texel, which sits in the first corner of every page. In a
/// texture that is all white it does as well as any other.
pub(super) const WHITE: f32 = 0.5 / PAGE as f32;
/// Transparent pixels to the right of and below each bitmap.
const GAP: u32 = 1;
/// Widest and tallest bitmap. Fonts stop at 500 pixels, so few glyphs come close.
const LARGEST: u32 = PAGE - 8;
/// With more pages than this the atlas starts over. One page holds a few thousand glyphs of
/// ordinary text.
const BUDGET: usize = 4;
/// A single frame may need more, but never gets more than this. Together these pages have as
/// many pixels as a 4K screen.
const MAX_PAGES: usize = 8;
/// Frames that have to pass before the atlas starts over again. Only a screen that really needs
/// that many glyphs gets there twice in a row.
const MIN_AGE: u32 = 600;

/// Hash of small keys. The standard one takes longer than drawing the glyph does.
#[derive(Clone, Copy, Default)]
pub(super) struct KeyHasher(u64);

pub(super) type KeyMap<K, V> = HashMap<K, V, BuildHasherDefault<KeyHasher>>;

impl Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.write_u64((*b).into());
        }
    }
    fn write_u8(&mut self, v: u8) {
        self.write_u64(v.into());
    }
    fn write_u16(&mut self, v: u16) {
        self.write_u64(v.into());
    }
    fn write_u32(&mut self, v: u32) {
        self.write_u64(v.into());
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

/// Glyphs stand in rows. A row is as tall as its first glyph.
struct Shelf {
    y: u32,
    height: u32,
    /// Width taken so far.
    used: u32,
}

/// One texture full of glyphs: RGBA, white, with the opacity in alpha.
pub struct GlyphPage {
    pixels: Vec<u8>,
    /// Corners of the part that changed since the last upload; the second one is outside.
    dirty: Option<(UVec2, UVec2)>,
    shelves: Vec<Shelf>,
    /// Height taken by the shelves.
    filled: u32,
}

impl GlyphPage {
    fn new() -> Self {
        let mut page = GlyphPage {
            pixels: vec![0; (PAGE * PAGE * 4) as usize],
            dirty: None,
            shelves: Vec::new(),
            filled: 0,
        };
        page.start_over();
        page
    }

    /// Width and height in pixels. The same for every page.
    pub fn size(&self) -> UVec2 {
        UVec2::splat(PAGE)
    }

    /// The whole page, row by row from the top, four bytes per pixel.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// The part to upload as x, y, width and height. Pixels outside of it that were never
    /// uploaded do not matter.
    pub fn dirty(&self) -> Option<[u32; 4]> {
        self.dirty.map(|(min, max)| [min.x, min.y, max.x - min.x, max.y - min.y])
    }

    /// Forgets all glyphs. Their pixels stay until others are written over them.
    fn start_over(&mut self) {
        self.shelves.clear();
        self.filled = 0;
        self.insert(&GlyphImage { size: UVec2::ONE, offset: IVec2::ZERO, alpha: vec![255] });
    }

    /// Finds a free place. `size` is at most that of the page.
    fn place(&mut self, size: UVec2) -> Option<UVec2> {
        let best = (0..self.shelves.len())
            .filter(|i| self.shelves[*i].height >= size.y && PAGE - self.shelves[*i].used >= size.x)
            .min_by_key(|i| self.shelves[*i].height);
        // Rounded up, so that glyphs of nearly the same height share a shelf.
        let height = size.y.next_multiple_of(4);
        let room = PAGE - self.filled >= height;
        let i = match best {
            // Much too tall is only good enough when there is no room for another shelf.
            Some(i) if !room || self.shelves[i].height * 3 / 4 <= height => i,
            _ if room => {
                self.shelves.push(Shelf { y: self.filled, height, used: 0 });
                self.filled += height;
                self.shelves.len() - 1
            }
            _ => return None,
        };
        let shelf = &mut self.shelves[i];
        let at = UVec2::new(shelf.used, shelf.y);
        shelf.used += size.x;
        Some(at)
    }

    /// Copies a bitmap to a free place.
    fn insert(&mut self, image: &GlyphImage) -> Option<UVec2> {
        let size = image.size + GAP;
        let at = self.place(size)?;
        for y in 0..size.y {
            let start = ((at.y + y) * PAGE + at.x) as usize * 4;
            let row = &mut self.pixels[start..start + size.x as usize * 4];
            for (x, pixel) in row.as_chunks_mut().0.iter_mut().enumerate() {
                // The gap is written as well: after starting over there are old glyphs in it.
                let inside = y < image.size.y && x < image.size.x as usize;
                let alpha = image.alpha.get(y as usize * image.size.x as usize + x);
                let alpha = alpha.filter(|_| inside).copied().unwrap_or(0);
                *pixel = [255, 255, 255, alpha];
            }
        }
        let (min, max) = self.dirty.unwrap_or((at, at + size));
        self.dirty = Some((min.min(at), max.max(at + size)));
        Some(at)
    }
}

/// Where a glyph is.
#[derive(Clone, Copy)]
pub(super) struct Slot {
    pub page: u32,
    /// Top-left corner on the page, in pixels.
    at: IVec2,
    pub size: IVec2,
    pub offset: IVec2,
}

impl Slot {
    /// Texture coordinate of a corner between pixels of the bitmap.
    pub fn uv(&self, corner: IVec2) -> [f32; 2] {
        ((self.at + corner).as_vec2() / PAGE as f32).to_array()
    }
}

/// Glyph bitmaps packed into square pages. Pages are RGBA (white, alpha = opacity) so that text
/// uses the same shader as images.
///
/// Memory is limited: a page is 4 MiB. Usually there is one, at most eight. Glyphs beyond that
/// are not drawn, which takes a screen full of huge letters.
pub struct GlyphAtlas<K> {
    pages: Vec<GlyphPage>,
    /// `None` for glyphs that are not drawn.
    slots: KeyMap<K, Option<Slot>>,
    /// Glyphs were drawn that are not on the GPU yet.
    waiting: bool,
    /// There was no room for a glyph.
    full: bool,
    /// Frames since the atlas started over.
    age: u32,
}

impl<K: Copy + Eq + Hash> GlyphAtlas<K> {
    pub(super) fn new() -> Self {
        GlyphAtlas {
            pages: Vec::new(),
            slots: KeyMap::default(),
            waiting: false,
            full: false,
            age: 0,
        }
    }

    /// All pages; [`Texture2d::Glyphs`](super::Texture2d::Glyphs) is an index into this. Pages
    /// may go away between frames; a new one with the same index is uploaded like any other.
    pub fn pages(&self) -> &[GlyphPage] {
        &self.pages
    }

    /// Call this in every frame, after the dirty parts of all pages have been uploaded and
    /// before the next frame is put together.
    pub fn mark_uploaded(&mut self) {
        for page in &mut self.pages {
            page.dirty = None;
        }
        self.waiting = false;
    }

    /// Between frames: starts over when there is too much in the atlas.
    pub(super) fn next_frame(&mut self) {
        self.age = self.age.saturating_add(1);
        let crowded = self.full || self.pages.len() > BUDGET;
        // What waits for its upload was drawn with the pixels as they are now.
        if crowded && self.age > MIN_AGE && !self.waiting {
            self.slots.clear();
            self.pages.truncate(1);
            self.pages.iter_mut().for_each(GlyphPage::start_over);
            self.full = false;
            self.age = 0;
        }
    }

    /// Where the glyph is, or `None` when there is nothing to draw.
    pub(super) fn slot(
        &mut self,
        key: K,
        rasterize: impl FnOnce() -> Option<GlyphImage>,
    ) -> Option<Slot> {
        let slot = match self.slots.get(&key) {
            Some(slot) => *slot,
            // Rasterizing the same glyphs in every frame just to find no room takes too long.
            None if self.full => None,
            None => {
                let image = rasterize().filter(|i| i.size.min_element() > 0);
                let slot = image.and_then(|i| self.insert(&i));
                self.slots.insert(key, slot);
                slot
            }
        };
        self.waiting |= slot.is_some();
        slot
    }

    fn insert(&mut self, image: &GlyphImage) -> Option<Slot> {
        if image.size.max_element() > LARGEST {
            log::warn!("a glyph of {} pixels is too large to draw", image.size);
            return None;
        }
        let pages = self.pages.iter_mut().enumerate();
        let mut place = pages.rev().find_map(|(i, p)| Some((i, p.insert(image)?)));
        if place.is_none() && self.pages.len() < MAX_PAGES {
            let mut page = GlyphPage::new();
            place = page.insert(image).map(|at| (self.pages.len(), at));
            self.pages.push(page);
        }
        let Some((page, at)) = place else {
            log::warn!("too many different glyphs on the screen, some are missing");
            self.full = true;
            return None;
        };
        Some(Slot {
            page: page as u32,
            at: at.as_ivec2(),
            size: image.size.as_ivec2(),
            offset: image.offset,
        })
    }
}
