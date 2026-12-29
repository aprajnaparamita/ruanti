//! The RGBA buffer and the two Irrlicht copy operations every modifier is built from.

/// An image with 8-bit R, G, B, A in that byte order, rows from the top.
#[derive(Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Image({}x{})", self.width, self.height)
    }
}

/// Caps on what one server-supplied image or texture string may cost.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Longest side; the reference rejects more than 23000.
    pub max_side: u32,
    /// Area of one image.
    pub max_pixels: u64,
    /// Total area of all images made while building one texture.
    pub max_allocated: u64,
    /// Total pixels visited while building one texture.
    pub max_work: u64,
    /// Nesting of parentheses and modifier arguments.
    pub max_depth: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_side: 23000,
            max_pixels: 1 << 24,
            max_allocated: 1 << 26,
            max_work: 1 << 29,
            max_depth: 64,
        }
    }
}

impl Limits {
    pub(crate) fn allows(&self, width: u32, height: u32) -> bool {
        width <= self.max_side
            && height <= self.max_side
            && u64::from(width) * u64::from(height) <= self.max_pixels
    }
}

impl Image {
    /// A transparent black image.
    pub fn new(width: u32, height: u32) -> Self {
        Image { width, height, rgba: vec![0; width as usize * height as usize * 4] }
    }

    /// An image filled with one `0xAARRGGBB` colour.
    pub fn filled(width: u32, height: u32, argb: u32) -> Self {
        let [a, r, g, b] = argb.to_be_bytes();
        Image { width, height, rgba: [r, g, b, a].repeat(width as usize * height as usize) }
    }

    pub fn pixels(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    fn offset(&self, x: u32, y: u32) -> usize {
        (y as usize * self.width as usize + x as usize) * 4
    }

    /// The pixel as `0xAARRGGBB`; 0 outside the image.
    pub fn get(&self, x: u32, y: u32) -> u32 {
        if x >= self.width || y >= self.height {
            return 0;
        }
        let i = self.offset(x, y);
        argb(&self.rgba[i..i + 4])
    }

    /// Writes `0xAARRGGBB`; does nothing outside the image.
    pub fn set(&mut self, x: u32, y: u32, c: u32) {
        if x < self.width && y < self.height {
            let i = self.offset(x, y);
            put(&mut self.rgba[i..i + 4], c);
        }
    }

    pub(crate) fn map(&mut self, mut f: impl FnMut(u32) -> u32) {
        for p in self.rgba.as_chunks_mut::<4>().0 {
            let c = f(argb(p));
            put(p, c);
        }
    }

    /// `IImage::copyTo` with a source rectangle: a plain copy of `(x0, y0)..(x1, y1)` to `(dx, dy)`.
    /// The rectangle is clamped as Irrlicht does it, so one below the image yields its last row.
    pub(crate) fn copy_rect(&mut self, src: &Image, [x0, y0, x1, y1]: [i32; 4], dx: u32, dy: u32) {
        if src.width == 0 || src.height == 0 {
            return;
        }
        let (w, h) = (src.width as i32, src.height as i32);
        let x0 = x0.clamp(0, w - 1);
        let y0 = y0.clamp(0, h - 1);
        let width = (i64::from(x1.clamp(0, w)) - i64::from(x0))
            .min(i64::from(self.width) - i64::from(dx));
        let height = (i64::from(y1.clamp(0, h)) - i64::from(y0))
            .min(i64::from(self.height) - i64::from(dy));
        if width <= 0 || height <= 0 {
            return;
        }
        let len = width as usize * 4;
        for y in 0..height as u32 {
            let s = src.offset(x0 as u32, y0 as u32 + y);
            let d = self.offset(dx, dy + y);
            self.rgba[d..d + len].copy_from_slice(&src.rgba[s..s + len]);
        }
    }

    /// `copyToScaling`: nearest-neighbour, with Irrlicht's choice of sample positions.
    pub(crate) fn scaled(&self, width: u32, height: u32) -> Image {
        let mut out = Image::new(width, height);
        if out.rgba.is_empty() || self.rgba.is_empty() {
            return out;
        }
        if (width, height) == (self.width, self.height) {
            out.rgba.copy_from_slice(&self.rgba);
            return out;
        }
        // Whole multiples sample from the pixel edge; other sizes keep the border pixels.
        let axis = |from: u32, to: u32| -> (f32, f32) {
            if to.is_multiple_of(from) {
                (0.0, from as f32 / to as f32)
            } else if to > 1 {
                (0.5, (from - 1) as f32 / (to - 1) as f32)
            } else {
                (0.5, 0.0)
            }
        };
        let (start_x, step_x) = axis(self.width, width);
        let (start_y, step_y) = axis(self.height, height);
        // The positions are accumulated, not multiplied, so rounding matches.
        let mut columns = Vec::with_capacity(width as usize);
        let mut sx = start_x;
        for _ in 0..width {
            columns.push(sx as usize);
            sx += step_x;
        }
        let last = self.rgba.len() / 4 - 1;
        let mut sy = start_y;
        let mut row = 0usize;
        for dst in out.rgba.chunks_exact_mut(width as usize * 4) {
            for (p, &x) in dst.as_chunks_mut::<4>().0.iter_mut().zip(&columns) {
                let s = (row + x).min(last) * 4;
                p.copy_from_slice(&self.rgba[s..s + 4]);
            }
            sy += step_y;
            row = sy as usize * self.width as usize;
        }
        out
    }
}

#[inline]
pub(crate) fn argb(p: &[u8]) -> u32 {
    u32::from_be_bytes([p[3], p[0], p[1], p[2]])
}

#[inline]
pub(crate) fn put(p: &mut [u8], c: u32) {
    let [a, r, g, b] = c.to_be_bytes();
    p.copy_from_slice(&[r, g, b, a]);
}
