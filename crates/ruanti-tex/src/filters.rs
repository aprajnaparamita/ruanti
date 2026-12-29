//! `imagefilters.cpp`.

use crate::image::Image;
use ruanti_types::Color;

/// Spreads the colour of pixels with alpha above `threshold` into the transparent ones around
/// them, leaving alpha alone, so that filtering does not sample stray colours.
pub fn clean_transparent(img: &mut Image, threshold: u8) {
    let (w, h) = (img.width as usize, img.height as usize);
    let mut done = vec![false; w * h];
    let (mut min, mut max) = ((w, h), (0, 0));
    let mut count = 0;
    for y in 0..h {
        for x in 0..w {
            if img.rgba[(y * w + x) * 4 + 3] > threshold {
                done[y * w + x] = true;
                count += 1;
                min = (min.0.min(x), min.1.min(y));
                max = (max.0.max(x), max.1.max(y));
            }
        }
    }
    if count == 0 || count == w * h {
        return;
    }
    let mut next = done.clone();
    // Larger textures get fewer passes, to bound the run time.
    let iterations = (11 - (w.max(h) / 16).min(100) as i32).max(2);
    for _ in 0..iterations {
        let (x0, y0) = (min.0.saturating_sub(1), min.1.saturating_sub(1));
        let (x1, y1) = ((max.0 + 2).min(w), (max.1 + 2).min(h));
        for y in y0..y1 {
            for x in x0..x1 {
                if done[y * w + x] {
                    continue;
                }
                let mut sum = [0u32; 4];
                for sy in y.saturating_sub(1)..(y + 2).min(h) {
                    for sx in x.saturating_sub(1)..(x + 2).min(w) {
                        if !done[sy * w + sx] {
                            continue;
                        }
                        let p = &img.rgba[(sy * w + sx) * 4..][..4];
                        let a = u32::from(if p[3] <= threshold { 255 } else { p[3] });
                        sum[0] += a * u32::from(p[0]);
                        sum[1] += a * u32::from(p[1]);
                        sum[2] += a * u32::from(p[2]);
                        sum[3] += a;
                    }
                }
                if sum[3] == 0 {
                    continue;
                }
                for (i, &channel) in sum[..3].iter().enumerate() {
                    img.rgba[(y * w + x) * 4 + i] = channel.checked_div(sum[3]).unwrap_or(0) as u8;
                }
                next[y * w + x] = true;
                count += 1;
                min = (min.0.min(x), min.1.min(y));
                max = (max.0.max(x), max.1.max(y));
            }
        }
        if count == w * h {
            return;
        }
        // Updated only between passes, so colour does not drift in the scan direction.
        done.copy_from_slice(&next);
    }
}

fn srgb_to_linear(v: f32) -> f32 {
    if v > 0.04045 { ((v + 0.055) / 1.055).powf(2.4) } else { v / 12.92 }
}

fn linear_to_srgb(v: f32) -> u8 {
    let v = if v > 0.0031308 { 1.055 * v.powf(1.0 / 2.4) - 0.055 } else { 12.92 * v };
    ((v * 255.0).clamp(0.0, 255.0) + 0.5) as u8
}

/// The colour used for a texture on the minimap: the linear-light mean of its visible pixels,
/// sampled on a grid of about 16 by 16. Always opaque; black if nothing is visible.
pub fn average_color(img: &Image) -> Color {
    let table: [f32; 256] = std::array::from_fn(|i| srgb_to_linear(i as f32 / 255.0));
    let step_x = (img.width / 16).max(1) as usize;
    let step_y = (img.height / 16).max(1) as usize;
    let mut sum = [0f32; 3];
    let mut total = 0u32;
    for y in (0..img.height as usize).step_by(step_y) {
        for x in (0..img.width as usize).step_by(step_x) {
            let p = &img.rgba[(y * img.width as usize + x) * 4..][..4];
            if p[3] > 0 {
                total += 1;
                for i in 0..3 {
                    sum[i] += table[usize::from(p[i])];
                }
            }
        }
    }
    if total == 0 {
        return Color::BLACK;
    }
    let [r, g, b] = sum.map(|v| linear_to_srgb(v / total as f32));
    Color::argb(255, r, g, b)
}

/// The anti-aliased nearest-neighbour scaler behind the `gui_scaling_filter` setting. Scales the
/// `src_rect` (`x, y, width, height`) part of `src` to `width` by `height`.
pub fn scale_nnaa(src: &Image, src_rect: [i32; 4], width: u32, height: u32) -> Image {
    let [sox, soy, sw, sh] = src_rect.map(|v| v as f32);
    let mut out = Image::new(width, height);
    let span = |i: u32, origin: f32, len: f32, count: u32| {
        let limit = (origin + len).max(0.0);
        let a = (origin + i as f32 * len / count as f32).clamp(0.0, limit);
        let b = (a + len / count as f32).clamp(0.0, limit);
        (a.min(b), a.max(b))
    };
    for dy in 0..height {
        let (min_y, max_y) = span(dy, soy, sh, height);
        for dx in 0..width {
            let (min_x, max_x) = span(dx, sox, sw, width);
            let mut area = 0f32;
            let mut sum = [0f32; 4];
            let mut sy = min_y.floor();
            while sy < max_y && sy < src.height as f32 {
                let mut sx = min_x.floor();
                while sx < max_x && sx < src.width as f32 {
                    let mut pw = 1.0;
                    if min_x > sx {
                        pw += sx - min_x;
                    }
                    if max_x < sx + 1.0 {
                        pw += max_x - sx - 1.0;
                    }
                    let mut ph = 1.0;
                    if min_y > sy {
                        ph += sy - min_y;
                    }
                    if max_y < sy + 1.0 {
                        ph += max_y - sy - 1.0;
                    }
                    let pa = pw * ph;
                    let p = src.get(sx as u32, sy as u32).to_be_bytes();
                    area += pa;
                    for i in 0..4 {
                        sum[i] += pa * f32::from(p[i]);
                    }
                    sx += 1.0;
                }
                sy += 1.0;
            }
            if area > 0.0 {
                out.set(dx, dy, u32::from_be_bytes(sum.map(|v| (v / area + 0.5) as u8)));
            }
        }
    }
    out
}
