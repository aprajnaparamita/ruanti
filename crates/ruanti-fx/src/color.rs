use crate::math::round32;
use ruanti_types::Color;

/// A colour with fractional channels, nominally 0 to 1, sRGB encoded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorF {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl ColorF {
    pub const WHITE: ColorF = ColorF::new(1.0, 1.0, 1.0, 1.0);

    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        ColorF { r, g, b, a }
    }

    /// Rounds to 8 bits. Channels outside 0..=1 wrap around, as they do in the reference.
    pub fn to_color(self) -> Color {
        let c = |v: f32| round32(v * 255.0) as u8;
        Color::argb(c(self.a), c(self.r), c(self.g), c(self.b))
    }

    pub fn to_array(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }

    /// `keep` of this colour and the rest of the other.
    pub(crate) fn blend(self, other: ColorF, keep: f32) -> ColorF {
        let inv = 1.0 - keep;
        let f = |a: f32, b: f32| b * inv + a * keep;
        ColorF::new(f(self.r, other.r), f(self.g, other.g), f(self.b, other.b), f(self.a, other.a))
    }
}

impl From<Color> for ColorF {
    fn from(c: Color) -> Self {
        let inv = 1.0f32 / 255.0;
        ColorF::new(
            c.r() as f32 * inv,
            c.g() as f32 * inv,
            c.b() as f32 * inv,
            c.a() as f32 * inv,
        )
    }
}

/// Mix with truncation: `factor` 0 is `a`, 1 is `b`.
pub(crate) fn mix_truncated(a: Color, b: Color, factor: f32) -> Color {
    let f = |a: u8, b: u8| (a as f32 * (1.0 - factor) + b as f32 * factor) as u32 as u8;
    Color::argb(f(a.a(), b.a()), f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// Mix with rounding: `keep` of `a` and the rest of `b`.
pub(crate) fn mix_rounded(a: Color, b: Color, keep: f32) -> Color {
    let inv = 1.0 - keep;
    let f = |a: u8, b: u8| round32(b as f32 * inv + a as f32 * keep) as u8;
    Color::argb(f(a.a(), b.a()), f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// Multiply the RGB channels by a brightness, truncating.
pub(crate) fn dim(c: Color, by: f32) -> Color {
    let f = |v: u8| (v as f32 * by) as u32 as u8;
    Color::argb(255, f(c.r()), f(c.g()), f(c.b()))
}
