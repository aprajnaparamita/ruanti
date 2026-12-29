#![allow(dead_code)]
//! Builds image files in memory for the tests.

use ruanti_tex::{MediaStore, TextureSource};

pub fn png_with(
    width: u32,
    height: u32,
    color: png::ColorType,
    depth: png::BitDepth,
    data: &[u8],
    setup: impl FnOnce(&mut png::Encoder<&mut Vec<u8>>),
) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(color);
    encoder.set_depth(depth);
    setup(&mut encoder);
    encoder.write_header().unwrap().write_image_data(data).unwrap();
    out
}

/// An RGBA PNG from `0xAARRGGBB` pixels.
pub fn png(width: u32, height: u32, argb: &[u32]) -> Vec<u8> {
    let data: Vec<u8> = argb
        .iter()
        .flat_map(|c| {
            let [a, r, g, b] = c.to_be_bytes();
            [r, g, b, a]
        })
        .collect();
    png_with(width, height, png::ColorType::Rgba, png::BitDepth::Eight, &data, |_| {})
}

pub fn source(files: &[(&str, u32, u32, &[u32])]) -> TextureSource {
    let mut media = MediaStore::new();
    for &(name, w, h, pixels) in files {
        media.insert(name, png(w, h, pixels));
    }
    TextureSource::new(media)
}

/// The result of a texture string as `(width, height, 0xAARRGGBB pixels)`.
pub fn run(source: &mut TextureSource, name: &str) -> (u32, u32, Vec<u32>) {
    let img = source.get(name).unwrap_or_else(|| panic!("{name} gave no image"));
    let pixels = (0..img.height)
        .flat_map(|y| (0..img.width).map(move |x| (x, y)))
        .map(|(x, y)| img.get(x, y))
        .collect();
    (img.width, img.height, pixels)
}
