//! Compositing and colour operations from `imagesource.cpp`, with its exact arithmetic.

use crate::image::{Image, argb, put};

/// The `^` operator for one pixel. It is deliberately not true alpha blending when both pixels
/// are semi-transparent. With `OVERLAY`, only fully opaque destination pixels change.
#[inline]
fn blit_pixel<const OVERLAY: bool>(src: &[u8], dst: &mut [u8]) {
    let (sa, da) = (u32::from(src[3]), u32::from(dst[3]));
    if (OVERLAY && da != 255) || sa == 0 {
        return;
    }
    if sa == 255 || da == 0 {
        dst.copy_from_slice(src);
        return;
    }
    for i in 0..3 {
        dst[i] = ((u32::from(dst[i]) * (255 - sa) + u32::from(src[i]) * sa) / 255) as u8;
    }
    dst[3] = if da == 255 { 255 } else { (da + (255 - da) * sa * sa / (255 * 255)) as u8 };
}

/// `blit_with_alpha2`: draws the part of `src` at `src_pos` onto `dst` at `dst_pos`.
pub(crate) fn blit<const OVERLAY: bool>(
    src: &Image,
    dst: &mut Image,
    src_pos: (i32, i32),
    dst_pos: (i32, i32),
    size: (u32, u32),
) {
    // A negative offset on one side is a positive one on the other.
    let axis = |s: i32, d: i32, len: u32, src_len: u32, dst_len: u32| {
        let (mut s, mut d) = (i64::from(s), i64::from(d));
        d -= s.min(0);
        s = s.max(0);
        s -= d.min(0);
        d = d.max(0);
        let len = i64::from(len).min(i64::from(src_len) - s).min(i64::from(dst_len) - d);
        (len > 0).then_some((s as usize, d as usize, len as usize))
    };
    let Some((sx, dx, w)) = axis(src_pos.0, dst_pos.0, size.0, src.width, dst.width) else {
        return;
    };
    let Some((sy, dy, h)) = axis(src_pos.1, dst_pos.1, size.1, src.height, dst.height) else {
        return;
    };
    for y in 0..h {
        let s = ((sy + y) * src.width as usize + sx) * 4;
        let d = ((dy + y) * dst.width as usize + dx) * 4;
        let row = src.rgba[s..s + w * 4].as_chunks::<4>().0.iter();
        for (s, d) in row.zip(dst.rgba[d..d + w * 4].as_chunks_mut::<4>().0.iter_mut()) {
            blit_pixel::<OVERLAY>(s, d);
        }
    }
}

/// `apply_colorize`. `ratio` is `None` when the modifier gave none.
pub(crate) fn colorize(img: &mut Image, color: u32, ratio: Option<i32>, keep_alpha: bool) {
    let alpha = color >> 24;
    if (ratio.is_none() && alpha == 255) || ratio == Some(255) {
        if keep_alpha {
            img.map(|c| match c >> 24 {
                0 => c,
                a => color & 0x00FF_FFFF | (a * alpha / 255) << 24,
            });
        } else {
            img.map(|c| if c >> 24 > 0 { color } else { c });
        }
        return;
    }
    let d = (ratio.map_or(alpha as f32, |r| r as f32) / 255.0).clamp(0.0, 1.0);
    let inv = 1.0 - d;
    img.map(|c| {
        if c >> 24 == 0 {
            return c;
        }
        let mix = |shift: u32| {
            let other = ((c >> shift) & 0xFF) as f32;
            let own = ((color >> shift) & 0xFF) as f32;
            (round32(other * inv + own * d) as u32 & 0xFF) << shift
        };
        mix(24) | mix(16) | mix(8) | mix(0)
    });
}

/// Irrlicht's `round32`.
fn round32(x: f32) -> i32 {
    (x + 0.5).floor() as i32
}

fn map_rgb(img: &mut Image, f: impl Fn(u32, usize) -> u32) {
    for p in img.rgba.as_chunks_mut::<4>().0 {
        for (i, v) in p[..3].iter_mut().enumerate() {
            *v = f(u32::from(*v), i) as u8;
        }
    }
}

fn rgb(color: u32) -> [u32; 3] {
    [(color >> 16) & 0xFF, (color >> 8) & 0xFF, color & 0xFF]
}

pub(crate) fn multiply(img: &mut Image, color: u32) {
    let c = rgb(color);
    map_rgb(img, |v, i| v * c[i] / 255);
}

pub(crate) fn screen(img: &mut Image, color: u32) {
    let c = rgb(color);
    map_rgb(img, |v, i| 255 - (255 - v) * (255 - c[i]) / 255);
}

pub(crate) fn brighten(img: &mut Image) {
    map_rgb(img, |v, _| (127.5 + 0.5 * v as f32) as u32);
}

pub(crate) fn opacity(img: &mut Image, ratio: u32) {
    for p in img.rgba.as_chunks_mut::<4>().0 {
        // Integer division: the reference's `+ 0.5` never rounds anything up.
        p[3] = (u32::from(p[3]) * ratio / 255) as u8;
    }
}

/// `apply_brightness_contrast`.
pub(crate) fn brightness_contrast(img: &mut Image, brightness: i32, contrast: i32) {
    let norm_c = contrast.clamp(-127, 127) as f32 / 128.0;
    let norm_b = brightness.clamp(-127, 127) as f32 / 127.0;
    let scaled_b = brightness as f32 * 127.5 / 127.0;
    let slope = 1.0 - norm_b.abs();
    let mut angle = slope.atan();
    let delta = if norm_c <= 0.0 {
        f64::from(norm_c * angle)
    } else {
        f64::from(norm_c) * (std::f64::consts::FRAC_PI_2 - f64::from(angle))
    };
    angle = (f64::from(angle) + delta) as f32;
    let slope = angle.tan();
    let mut c = if slope <= 1.0 {
        -slope * 127.5 + 127.5 + scaled_b
    } else {
        -slope * (127.5 - scaled_b) + 127.5
    };
    c += 0.5;
    map_rgb(img, |v, _| ((slope * v as f32 + c) as i32).clamp(0, 255) as u32);
}

/// `[overlay` (`hardlight` false) and `[hardlight`. Both images have the same size.
///
/// The result takes its alpha from the base layer, which for hard light is `layer`.
pub(crate) fn overlay(layer: &Image, dst: &mut Image, hardlight: bool) {
    for (l, d) in layer.rgba.as_chunks::<4>().0.iter().zip(dst.rgba.as_chunks_mut::<4>().0.iter_mut()) {
        let (lc, dc) = (argb(l), argb(d));
        let (blend, base) = if hardlight { (dc, lc) } else { (lc, dc) };
        let channel = |shift: u32| {
            let b = ((base >> shift) & 0xFF) as f32 / 255.0;
            let t = ((blend >> shift) & 0xFF) as f32 / 255.0;
            let v = if b < 0.5 { 2.0 * b * t } else { 1.0 - 2.0 * (1.0 - b) * (1.0 - t) };
            (((v * 255.0) as u32) & 0xFF) << shift
        };
        put(d, base & 0xFF00_0000 | channel(16) | channel(8) | channel(0));
    }
}

const FLOAT_TOLERANCE: f32 = 0.000001;

fn equals(a: f32, b: f32) -> bool {
    a + FLOAT_TOLERANCE >= b && a - FLOAT_TOLERANCE <= b
}

/// Hue in degrees, saturation and luminance in percent (`SColorHSL::fromRGB`).
fn rgb_to_hsl([r, g, b]: [f32; 3]) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let lum = (max + min) * 50.0;
    if equals(max, min) {
        return (0.0, 0.0, lum);
    }
    let delta = max - min;
    let sat = if lum <= 50.0 { delta / (max + min) } else { delta / (2.0 - max - min) } * 100.0;
    let mut hue = if equals(max, r) {
        (g - b) / delta
    } else if equals(max, g) {
        2.0 + (b - r) / delta
    } else {
        4.0 + (r - g) / delta
    } * 60.0;
    while hue < 0.0 {
        hue += 360.0;
    }
    (hue, sat, lum)
}

fn hsl_to_rgb(hue: f32, sat: f32, lum: f32) -> [f32; 3] {
    let l = lum / 100.0;
    if sat.abs() <= FLOAT_TOLERANCE {
        return [l, l, l];
    }
    let rm2 = if lum <= 50.0 { l + l * (sat / 100.0) } else { l + (1.0 - l) * (sat / 100.0) };
    let rm1 = 2.0 * l - rm2;
    let channel = |mut h: f32| {
        if h < 0.0 {
            h += 1.0;
        }
        if h > 1.0 {
            h -= 1.0;
        }
        if h < 1.0 / 6.0 {
            rm1 + (rm2 - rm1) * h * 6.0
        } else if h < 0.5 {
            rm2
        } else if h < 2.0 / 3.0 {
            rm1 + (rm2 - rm1) * ((2.0 / 3.0) - h) * 6.0
        } else {
            rm1
        }
    };
    let h = hue / 360.0;
    [channel(h + 1.0 / 3.0), channel(h), channel(h - 1.0 / 3.0)]
}

/// `apply_hue_saturation`: `[hsl` and `[colorizehsl`.
///
/// `[colorizehsl` makes every pixel opaque, because the reference never reads the source alpha
/// back into its output colour on that path.
pub(crate) fn hue_saturation(img: &mut Image, hue: i32, sat: i32, light: i32, colorize: bool) {
    let norm_s = sat.clamp(-100, 1000) as f32 / 100.0;
    let norm_l = light.clamp(-100, 100) as f32 / 100.0;
    let colorize_sat = (sat as f32).clamp(0.0, 100.0);
    let mut last: Option<(u32, u32)> = None;
    img.map(|c| {
        // Textures repeat colours in runs, and the conversion is costly.
        if let Some((from, to)) = last
            && from == c
        {
            return to;
        }
        let [r, g, b] = rgb(c);
        let (h, s, l, a) = if colorize {
            let brightness = 0.3 * r as f32 + 0.59 * g as f32 + 0.11 * b as f32;
            let mut lum = brightness / 255.0;
            if norm_l < 0.0 {
                lum *= norm_l + 1.0;
            } else {
                lum = lum * (1.0 - norm_l) + norm_l;
            }
            (0.0, colorize_sat, lum * 100.0, 1.0)
        } else {
            let inv = 1.0 / 255.0;
            let (h, s, mut l) = rgb_to_hsl([r as f32 * inv, g as f32 * inv, b as f32 * inv]);
            if norm_l < 0.0 {
                l *= norm_l + 1.0;
            } else {
                l += norm_l * (100.0 - l);
            }
            let s = (s * (norm_s + 1.0)).clamp(0.0, 100.0);
            (h, s, l, (c >> 24) as f32 * inv)
        };
        let mut h = (h + hue as f32) % 360.0;
        if h < 0.0 {
            h += 360.0;
        }
        let [r, g, b] = hsl_to_rgb(h, s, l);
        let byte = |v: f32| round32(v * 255.0) as u32 & 0xFF;
        let out = byte(a) << 24 | byte(r) << 16 | byte(g) << 8 | byte(b);
        last = Some((c, out));
        out
    });
}

/// `parseImageTransform`: composes the named or numbered transforms into one of the eight.
pub(crate) fn parse_transform(s: &str) -> u32 {
    const NAMES: [&str; 8] = ["i", "r90", "r180", "r270", "fx", "", "fy", ""];
    let b = s.as_bytes();
    let mut total = 0u32;
    let mut pos = 0;
    while pos < b.len() {
        let found = NAMES.iter().enumerate().find_map(|(i, name)| {
            if b[pos] == b'0' + i as u8 {
                return Some((i as u32, 1));
            }
            let n = name.len();
            (n > 0 && b.get(pos..pos + n).is_some_and(|t| t.eq_ignore_ascii_case(name.as_bytes())))
                .then_some((i as u32, n))
        });
        let Some((t, len)) = found else { break };
        pos += len;
        // Product in the dihedral group D4.
        let mut next = if t < 4 { (t + total) % 4 } else { (t + 8 - total) % 4 };
        if (t >= 4) ^ (total >= 4) {
            next += 4;
        }
        total = next;
    }
    total
}

pub(crate) fn transform(src: &Image, t: u32) -> Image {
    let (w, h) =
        if t.is_multiple_of(2) { (src.width, src.height) } else { (src.height, src.width) };
    let mut out = Image::new(w, h);
    // Which of [dx, W-1-dx, dy, H-1-dy] gives the source x and y.
    let (xn, yn) =
        [(0, 2), (3, 0), (1, 3), (2, 1), (1, 2), (2, 0), (0, 3), (3, 1)][(t & 7) as usize];
    for dy in 0..h {
        for dx in 0..w {
            let e = [dx, w - 1 - dx, dy, h - 1 - dy];
            out.set(dx, dy, src.get(e[xn], e[yn]));
        }
    }
    out
}
