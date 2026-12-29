//! PNG, JPEG and TGA loading with the results of Irrlicht's loaders. The format is told by the
//! content, never by the file name. Luanti reads no other image formats.

use crate::image::{Image, Limits};

#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("not a PNG, JPEG or TGA file")]
    UnknownFormat,
    #[error("image is {width}x{height}, which is empty or too large")]
    Size { width: u32, height: u32 },
    #[error("bad PNG: {0}")]
    Png(#[from] png::DecodingError),
    #[error("bad JPEG: {0}")]
    Jpeg(String),
    #[error("unsupported or bad TGA")]
    Tga,
}

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
/// Old TGA files without this footer are refused.
const TGA_FOOTER: &[u8] = b"TRUEVISION-XFILE.\0";

/// Decodes one image file.
pub fn decode(data: &[u8], limits: &Limits) -> Result<Image, DecodeError> {
    if data.starts_with(PNG_SIGNATURE) {
        decode_png(data, limits)
    } else if data.starts_with(b"\xFF\xD8\xFF") {
        decode_jpeg(data, limits)
    } else if data.ends_with(TGA_FOOTER) {
        decode_tga(data, limits)
    } else {
        Err(DecodeError::UnknownFormat)
    }
}

fn check_size(width: u32, height: u32, limits: &Limits) -> Result<(), DecodeError> {
    if width == 0 || height == 0 || !limits.allows(width, height) {
        Err(DecodeError::Size { width, height })
    } else {
        Ok(())
    }
}

/// Expands 1 to 4 bytes per pixel to RGBA.
fn to_rgba(data: Vec<u8>, channels: usize) -> Vec<u8> {
    if channels == 4 {
        return data;
    }
    let mut out = Vec::with_capacity(data.len() / channels * 4);
    for p in data.chunks_exact(channels) {
        match channels {
            1 => out.extend_from_slice(&[p[0], p[0], p[0], 255]),
            2 => out.extend_from_slice(&[p[0], p[0], p[0], p[1]]),
            _ => out.extend_from_slice(&[p[0], p[1], p[2], 255]),
        }
    }
    out
}

fn decode_png(data: &[u8], limits: &Limits) -> Result<Image, DecodeError> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(data));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let header = decoder.read_header_info()?;
    let (width, height) = (header.width, header.height);
    check_size(width, height, limits)?;
    let mut reader = decoder.read_info()?;
    let size = reader.output_buffer_size().ok_or(DecodeError::Size { width, height })?;
    let mut buf = vec![0; size];
    let frame = reader.next_frame(&mut buf)?;
    buf.truncate(frame.buffer_size());

    // libpng corrects to a 2.2 screen when the file's gamma differs enough; `sRGB` wins over `gAMA`.
    let info = reader.info();
    let gamma = match (info.srgb, info.gama_chunk) {
        (None, Some(g)) => g.into_value(),
        _ => 0.0,
    };
    let channels = frame.color_type.samples();
    let product = f64::from(gamma) * 2.2;
    if gamma > 0.0 && (product - 1.0).abs() > 0.05 {
        let table: [u8; 256] = std::array::from_fn(|i| {
            (255.0 * (i as f64 / 255.0).powf(1.0 / product) + 0.5).floor() as u8
        });
        let colors = if channels < 3 { 1 } else { 3 };
        for p in buf.chunks_exact_mut(channels) {
            for v in &mut p[..colors] {
                *v = table[usize::from(*v)];
            }
        }
    }
    Ok(Image { width, height, rgba: to_rgba(buf, channels) })
}

fn decode_jpeg(data: &[u8], limits: &Limits) -> Result<Image, DecodeError> {
    use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
    let err = |e: zune_jpeg::errors::DecodeErrors| DecodeError::Jpeg(e.to_string());
    let side = limits.max_side as usize;
    let options = DecoderOptions::default().set_max_width(side).set_max_height(side);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(data), options);
    decoder.decode_headers().map_err(err)?;
    let info = decoder.info().ok_or(DecodeError::UnknownFormat)?;
    let (width, height) = (u32::from(info.width), u32::from(info.height));
    check_size(width, height, limits)?;
    let cmyk = decoder.input_colorspace() == Some(ColorSpace::CMYK);
    let out = if cmyk { ColorSpace::CMYK } else { ColorSpace::RGB };
    decoder.set_options(options.jpeg_set_out_colorspace(out));
    let pixels = decoder.decode().map_err(err)?;
    let rgba = if cmyk {
        let mut rgba = Vec::with_capacity(pixels.len());
        for p in pixels.as_chunks::<4>().0 {
            let k = f32::from(p[3]) / 255.0;
            let scale = |v: u8| (f32::from(v) * k) as u8;
            // The reference reverses the channel order here.
            rgba.extend_from_slice(&[scale(p[2]), scale(p[1]), scale(p[0]), 255]);
        }
        rgba
    } else {
        to_rgba(pixels, 3)
    };
    if rgba.len() as u64 != u64::from(width) * u64::from(height) * 4 {
        return Err(DecodeError::Jpeg("short image".into()));
    }
    Ok(Image { width, height, rgba })
}

/// `n` bytes from `pos`, zero-filled past the end as a short file read leaves them.
fn read(data: &[u8], pos: &mut usize, out: &mut [u8]) {
    let rest = data.get(*pos..).unwrap_or(&[]);
    let n = rest.len().min(out.len());
    out[..n].copy_from_slice(&rest[..n]);
    *pos = pos.saturating_add(out.len());
}

fn tga_rle(data: &[u8], pos: &mut usize, bpp: usize, size: usize) -> Vec<u8> {
    let mut out = vec![0; size];
    let mut at = 0;
    while at < size {
        // A file that ends early cannot justify more work.
        if *pos >= data.len() {
            break;
        }
        let header = usize::from(data[*pos]);
        *pos += 1;
        if header < 128 {
            let n = bpp * (header + 1);
            if at + n > size {
                break;
            }
            read(data, pos, &mut out[at..at + n]);
            at += n;
        } else {
            // The strict `<` drops a run that starts on the last pixel, as the reference does.
            if at + bpp >= size {
                break;
            }
            let start = at;
            read(data, pos, &mut out[at..at + bpp]);
            at += bpp;
            for _ in 1..header - 127 {
                if at + bpp <= size {
                    out.copy_within(start..start + bpp, at);
                }
                at += bpp;
            }
        }
    }
    out
}

/// Bit-replicating expansion of A1R5G5B5, as `0xAARRGGBB`.
fn from_a1r5g5b5(c: u16) -> u32 {
    let c = u32::from(c);
    (if c & 0x8000 != 0 { 0xFF00_0000 } else { 0 })
        | (c & 0x7C00) << 9
        | (c & 0x7000) << 4
        | (c & 0x03E0) << 6
        | (c & 0x0380) << 1
        | (c & 0x001F) << 3
        | (c & 0x001C) >> 2
}

fn decode_tga(data: &[u8], limits: &Limits) -> Result<Image, DecodeError> {
    let mut header = [0; 18];
    let mut pos = 0;
    read(data, &mut pos, &mut header);
    let word = |i: usize| u16::from_le_bytes([header[i], header[i + 1]]);
    let [id_length, map_type, image_type] = [header[0], header[1], header[2]];
    let (map_length, entry_bits) = (usize::from(word(5)), header[7]);
    let (width, height) = (u32::from(word(12)), u32::from(word(14)));
    let (depth, descriptor) = (header[16], header[17]);
    check_size(width, height, limits)?;
    pos += usize::from(id_length);

    // Indices past the file's palette show bright magenta.
    let mut palette = None;
    if map_type != 0 {
        let mut colors = vec![0xFFFF_00CDu32; map_length.max(256)];
        let entry = usize::from(entry_bits / 8);
        let mut map = vec![0; entry * map_length];
        read(data, &mut pos, &mut map);
        for (i, c) in colors.iter_mut().take(map_length).enumerate() {
            match entry_bits {
                16 => *c = from_a1r5g5b5(u16::from_le_bytes([map[i * 2], map[i * 2 + 1]])),
                24 => *c = u32::from_le_bytes([map[i * 3], map[i * 3 + 1], map[i * 3 + 2], 255]),
                32 => {
                    let p = &map[i * 4..];
                    *c = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
                }
                _ => {}
            }
        }
        palette = Some(colors);
    }

    let bpp = usize::from(depth / 8);
    if !matches!(depth, 8 | 16 | 24 | 32) {
        return Err(DecodeError::Tga);
    }
    let size = width as usize * height as usize * bpp;
    let pixels = match image_type {
        1..=3 => {
            // Do not let an 18-byte header claim megabytes.
            if size > data.len().saturating_sub(pos).saturating_mul(2) {
                return Err(DecodeError::Tga);
            }
            let mut p = vec![0; size];
            read(data, &mut pos, &mut p);
            p
        }
        10 => {
            // One run header covers at most 128 pixels.
            if size / bpp > data.len().saturating_mul(128) {
                return Err(DecodeError::Tga);
            }
            tga_rle(data, &mut pos, bpp, size)
        }
        _ => return Err(DecodeError::Tga),
    };

    // Bit 5 of the descriptor means the first stored row is the top one.
    let bottom_up = descriptor & 0x20 == 0;
    let mut out = Image::new(width, height);
    for (row, src) in pixels.chunks_exact(width as usize * bpp).enumerate() {
        let y = if bottom_up { height - 1 - row as u32 } else { row as u32 };
        for (x, p) in src.chunks_exact(bpp).enumerate() {
            let c = match depth {
                8 => match &palette {
                    Some(colors) if image_type != 3 => colors[usize::from(p[0])],
                    _ => u32::from_le_bytes([p[0], p[0], p[0], 255]),
                },
                16 => from_a1r5g5b5(u16::from_le_bytes([p[0], p[1]])),
                24 => u32::from_le_bytes([p[0], p[1], p[2], 255]),
                _ => u32::from_le_bytes([p[0], p[1], p[2], p[3]]),
            };
            out.set(x as u32, y, c);
        }
    }
    Ok(out)
}
