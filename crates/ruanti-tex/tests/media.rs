//! Decoding, lookup, caching, palettes, colours, animations and override files.

mod common;

use common::{png, png_with, run, source};
use ruanti_tex::{
    Image, Limits, MediaStore, TextureSource, TileAnimationExt, average_color, base64_decode,
    decode, override_target, parse_color_string, parse_texture_overrides, scale_nnaa, sha1,
};
use ruanti_types::{Color, TileAnimation, UVec2, Vec2};

fn pixels(data: &[u8]) -> Vec<u32> {
    let img = decode(data, &Limits::default()).unwrap();
    img.rgba.chunks(4).map(|p| u32::from_be_bytes([p[3], p[0], p[1], p[2]])).collect()
}

#[test]
fn png_forms() {
    use png::{BitDepth, ColorType};
    let grey = png_with(8, 1, ColorType::Grayscale, BitDepth::One, &[0b1010_0000], |_| {});
    assert_eq!(pixels(&grey)[..3], [0xFFFF_FFFF, 0xFF00_0000, 0xFFFF_FFFF]);
    let palette = png_with(2, 1, ColorType::Indexed, BitDepth::Four, &[0x10], |e| {
        e.set_palette(vec![10, 20, 30, 40, 50, 60]);
        e.set_trns(vec![0]);
    });
    assert_eq!(pixels(&palette), [0xFF28_323C, 0x000A_141E]);
    // 16 bit is cut to the high byte; the tRNS colour compares all 16 bits.
    let deep = [0x12, 0x34, 0x12, 0x35];
    let deep = png_with(2, 1, ColorType::Grayscale, BitDepth::Sixteen, &deep, |e| {
        e.set_trns(vec![0x12, 0x34]);
    });
    assert_eq!(pixels(&deep), [0x0012_1212, 0xFF12_1212]);
    // A linear gAMA is corrected for a 2.2 screen: 255 * (128/255)^(1/2.2) = 186.
    let linear = png_with(1, 1, ColorType::GrayscaleAlpha, BitDepth::Eight, &[128, 77], |e| {
        e.set_source_gamma(png::ScaledFloat::new(1.0));
    });
    assert_eq!(pixels(&linear), [0x4DBA_BABA]);
}

#[test]
fn interlaced_png() {
    // 2x2 RGB with Adam7: passes 1, 6 (top right) and 7 (bottom row), stored uncompressed.
    let mut raw = Vec::new();
    for row in [&[1, 2, 3][..], &[4, 5, 6], &[7, 8, 9, 10, 11, 12]] {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8], body: &[u8]| {
        file.extend_from_slice(&(body.len() as u32).to_be_bytes());
        let tagged = [kind, body].concat();
        file.extend_from_slice(&tagged);
        file.extend_from_slice(&crc32(&tagged).to_be_bytes());
    };
    chunk(b"IHDR", &[0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 1]);
    let (mut a, mut b) = (1u32, 0u32);
    for &v in &raw {
        a = (a + u32::from(v)) % 65521;
        b = (b + a) % 65521;
    }
    let mut zlib = vec![0x78, 0x01, 0x01, raw.len() as u8, 0, !(raw.len() as u8), 0xFF];
    zlib.extend_from_slice(&raw);
    zlib.extend_from_slice(&(b << 16 | a).to_be_bytes());
    chunk(b"IDAT", &zlib);
    chunk(b"IEND", &[]);
    assert_eq!(pixels(&file), [0xFF01_0203, 0xFF04_0506, 0xFF07_0809, 0xFF0A_0B0C]);
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |mut c, &b| {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = c >> 1 ^ (0xEDB8_8320 & (c & 1).wrapping_neg());
        }
        c
    })
}

fn tga(kind: u8, size: (u16, u16), depth: u8, descriptor: u8, map: &[u8], body: &[u8]) -> Vec<u8> {
    let mut f = vec![0, u8::from(!map.is_empty()), kind, 0, 0];
    f.extend_from_slice(&(map.len() as u16 / 3).to_le_bytes());
    f.extend_from_slice(&[24, 0, 0, 0, 0]);
    f.extend_from_slice(&size.0.to_le_bytes());
    f.extend_from_slice(&size.1.to_le_bytes());
    f.extend_from_slice(&[depth, descriptor]);
    f.extend_from_slice(map);
    f.extend_from_slice(body);
    f.extend_from_slice(&[0; 8]);
    f.extend_from_slice(b"TRUEVISION-XFILE.\0");
    f
}

#[test]
fn tga_forms() {
    // 24 bit, bottom-up by default.
    let f = tga(2, (1, 2), 24, 0, &[], &[1, 2, 3, 4, 5, 6]);
    assert_eq!(pixels(&f), [0xFF06_0504, 0xFF03_0201]);
    // 32 bit, top-down.
    let f = tga(2, (1, 1), 32, 0x20, &[], &[1, 2, 3, 4]);
    assert_eq!(pixels(&f), [0x0403_0201]);
    // 16 bit: the top bit is alpha, channels are bit-replicated.
    let f = tga(2, (2, 1), 16, 0x20, &[], &[0x00, 0xFC, 0x1F, 0x00]);
    assert_eq!(pixels(&f), [0xFFFF_0000, 0x0000_00FF]);
    // RLE: a run of three then one raw pixel.
    let f = tga(10, (4, 1), 24, 0x20, &[], &[0x82, 1, 2, 3, 0x00, 4, 5, 6]);
    assert_eq!(pixels(&f), [0xFF03_0201, 0xFF03_0201, 0xFF03_0201, 0xFF06_0504]);
    // Colour mapped, with an index past the palette.
    let f = tga(1, (2, 1), 8, 0x20, &[9, 8, 7], &[0, 1]);
    assert_eq!(pixels(&f), [0xFF07_0809, 0xFFFF_00CD]);
    let f = tga(3, (1, 1), 8, 0x20, &[], &[77]);
    assert_eq!(pixels(&f), [0xFF4D_4D4D]);
    // No footer, an unsupported type, or a header promising more than the file holds.
    assert!(decode(&f[..f.len() - 26], &Limits::default()).is_err());
    assert!(decode(&tga(9, (1, 1), 8, 0, &[], &[0]), &Limits::default()).is_err());
    assert!(decode(&tga(2, (4000, 4000), 32, 0, &[], &[0]), &Limits::default()).is_err());
    assert!(decode(&tga(10, (4000, 4000), 32, 0, &[], &[0]), &Limits::default()).is_err());
}

#[test]
fn bad_files() {
    let limits = Limits::default();
    let good = png(2, 2, &[0; 4]);
    for n in 0..good.len() - 12 {
        assert!(decode(&good[..n], &limits).is_err(), "truncated at {n}");
    }
    assert!(decode(b"BM0000", &limits).is_err());
    assert!(decode(b"\xFF\xD8\xFF\x00", &limits).is_err());
    let small = Limits { max_pixels: 3, ..limits };
    assert!(decode(&good, &small).is_err());
}

#[test]
fn lookup_order_and_invalidation() {
    let color = |s: &mut TextureSource, name: &str| run(s, name).2[0];
    let mut s = TextureSource::default();
    let dummy = color(&mut s, "a.png");
    // A missing file that arrives later rebuilds what used it.
    let stale = s.insert_base("a.tga", png(1, 1, &[0xFF00_0001]));
    assert_eq!(stale, ["a.png"]);
    assert_ne!(color(&mut s, "a.png"), dummy);
    // Local files are found by any extension; `.png` comes before `.tga`.
    s.insert_base("a.png", png(1, 1, &[0xFF00_0002]));
    assert_eq!(color(&mut s, "a.tga"), 0xFF00_0002);
    assert_eq!(color(&mut s, "a"), 0xFF00_0002);
    // Server media needs the exact name, and beats the base pack but not a texture pack.
    s.insert_media("a.png", png(1, 1, &[0xFF00_0003]));
    assert_eq!(color(&mut s, "a.png"), 0xFF00_0003);
    assert_eq!(color(&mut s, "a.jpg"), 0xFF00_0002);
    s.insert_texture_pack("a.jpg", png(1, 1, &[0xFF00_0004]));
    assert_eq!(color(&mut s, "a.png"), 0xFF00_0004);
    assert!(s.is_known_source_image("a"));
    assert!(!s.is_known_source_image("b.png"));
    assert!(s.insert_media("a.ogg", vec![]).is_empty());
}

#[test]
fn checksum() {
    let expected = *b"\xa9\x99\x3e\x36\x47\x06\x81\x6a\xba\x3e\x25\x71\x78\x50\xc2\x6c\x9c\xd0\xd8\x9d";
    assert_eq!(sha1(b"abc"), expected);
    let mut media = MediaStore::new();
    assert!(media.insert_checked("x.png", b"abd".to_vec(), &expected).is_err());
    assert!(!media.contains("x.png"));
    assert!(media.insert_checked("x.png", b"abc".to_vec(), &expected).unwrap());
}

#[test]
fn cache_is_bounded_and_shared() {
    let mut s = source(&[("a.png", 4, 4, &[0; 16])]);
    let first = s.get("a.png").unwrap();
    assert!(std::sync::Arc::ptr_eq(&first, &s.get("a.png").unwrap()));
    s.set_cache_budget(2000);
    for i in 0..100 {
        s.get(&format!("a.png^[opacity:{i}"));
        assert!(s.cached_bytes() <= 2000);
    }
    s.set_cache_budget(0);
    assert_eq!(s.cached_bytes(), 0);
    assert!(s.get("a.png^[brighten").is_some());
    // A prefix taken from the cache gives the same result and keeps its dependencies.
    let mut s = source(&[("a.png", 1, 1, &[0xFF10_2030])]);
    s.get("a.png^[brighten");
    assert_eq!(run(&mut s, "a.png^[brighten^[invert:r").2, [0xFF78_8F97]);
    let mut stale = s.insert_media("a.png", png(1, 1, &[0]));
    stale.sort();
    assert_eq!(stale, ["a.png^[brighten", "a.png^[brighten^[invert:r"]);
}

#[test]
fn palettes() {
    let mut s = source(&[("p.png", 3, 1, &[0xFF00_0001, 0xFF00_0002, 0x8000_0003])]);
    let p = s.palette("p.png").unwrap();
    // step = 256 / 3 = 85; one entry is left over and stays white.
    assert_eq!((p[0], p[84], p[85]), (Color(0xFF00_0001), Color(0xFF00_0001), Color(0xFF00_0002)));
    assert_eq!((p[254], p[255]), (Color(0x8000_0003), Color::WHITE));
    assert!(s.palette("").is_none());
    let many: Vec<u32> = (0..300).map(|i| 0xFF00_0000 | i).collect();
    let mut s = source(&[("p.png", 20, 15, &many)]);
    assert_eq!(s.palette("p.png").unwrap()[255], Color(0xFF00_00FF));
}

#[test]
fn average_and_gui_scaling() {
    // Linear mean of black and white is 0.5, which is 188 in sRGB; clear pixels do not count.
    let mut s = source(&[("a.png", 3, 1, &[0xFF00_0000, 0x01FF_FFFF, 0x00FF_0000])]);
    assert_eq!(s.average_color("a.png"), Color(0xFFBC_BCBC));
    assert_eq!(average_color(&Image::new(2, 2)), Color::BLACK);
    let mut two = Image::filled(2, 1, 0xFF00_0000);
    two.set(1, 0, 0xFFFF_FFFF);
    assert_eq!(scale_nnaa(&two, [0, 0, 2, 1], 1, 1).get(0, 0), 0xFF80_8080);
    assert_eq!(scale_nnaa(&two, [1, 0, 1, 1], 2, 2), Image::filled(2, 2, 0xFFFF_FFFF));
}

#[test]
fn colors() {
    let c = |s| parse_color_string(s, 255);
    assert_eq!(c("#123"), Some(Color(0xFF11_2233)));
    assert_eq!(c("#1234"), Some(Color(0x4411_2233)));
    assert_eq!(c("#a0B1c2"), Some(Color(0xFFA0_B1C2)));
    assert_eq!(c("#a0B1c2d3"), Some(Color(0xD3A0_B1C2)));
    assert_eq!(parse_color_string("#123", 7), Some(Color(0x0711_2233)));
    assert_eq!(c("RebeccaPurple"), Some(Color(0xFF66_3399)));
    assert_eq!(c("black"), Some(Color(0xFF00_0000)));
    assert_eq!(c("yellowgreen#8"), Some(Color(0x889A_CD32)));
    assert_eq!(c("aliceblue#0a"), Some(Color(0x0AF0_F8FF)));
    assert_eq!(c("red#"), Some(Color(0xFFFF_0000)));
    for bad in ["", "#", "#12", "#12345", "#1234567", "#gggggg", "redd", "red#123", "red#x", "#é1"] {
        assert_eq!(c(bad), None, "{bad}");
    }
}

#[test]
fn base64_validity() {
    assert_eq!(base64_decode("aGVsbG8="), Some(b"hello".to_vec()));
    assert_eq!(base64_decode("aGVsbG8"), Some(b"hello".to_vec()));
    assert_eq!(base64_decode(""), Some(Vec::new()));
    for bad in ["a", "aGVsbG9=x", "aGVsbG8==", "aGVsbG9", "===", "ab!="] {
        assert_eq!(base64_decode(bad), None, "{bad}");
    }
}

#[test]
fn animations() {
    let size = UVec2::new(16, 64);
    let v = TileAnimation::VerticalFrames { aspect_w: 16, aspect_h: 16, length: 2.0 };
    let f = v.frames(size).unwrap();
    assert_eq!((f.count, f.length_ms, f.size), (4, 500, UVec2::new(16, 16)));
    assert_eq!(v.texture_modifier(size, 3).unwrap(), "^[verticalframe:4:3");
    assert_eq!(v.texture_coords(size, 3), Vec2::new(0.0, 0.75));
    assert_eq!(v.extract_first_frame("a^b"), "[combine:16x16:0,0=a\\^b");
    assert!(v.frames(UVec2::new(16, 8)).is_none());

    let s = TileAnimation::Sheet2d { frames_w: 4, frames_h: 2, frame_length: 0.1 };
    let size = UVec2::new(64, 32);
    let f = s.frames(size).unwrap();
    assert_eq!((f.count, f.length_ms, f.size), (8, 100, UVec2::new(16, 16)));
    assert_eq!(s.texture_modifier(size, 5).unwrap(), "^[sheet:4x2:1,1");
    assert_eq!(s.texture_coords(size, 5), Vec2::new(0.25, 0.5));
    assert_eq!(s.extract_first_frame("a"), "a^[sheet:4x2:0,0");
    assert!(TileAnimation::None.frames(size).is_none());
}

#[test]
fn override_file() {
    use override_target::*;
    let text = "# comment\r\n\ndefault:dirt top,sides,align_world=4 a.png\r\n\
        x:y bogus b.png\nx:y inventory,bogus c.png extra\nshort line\n";
    let found = parse_texture_overrides(text);
    assert_eq!(found.len(), 2);
    assert_eq!((found[0].id.as_str(), found[0].texture.as_str()), ("default:dirt", "a.png"));
    assert_eq!((found[0].target, found[0].world_scale), (TOP | SIDES, 4));
    assert_eq!((found[1].target, found[1].texture.as_str()), (INVENTORY, "c.png"));
}

#[test]
fn jpeg() {
    // An 8x8 block of (200, 100, 50), saved at full quality.
    #[rustfmt::skip]
    const FILE: &[u8] = &[
        0xff, 0xd8, 0xff, 0xc0, 0x00, 0x11, 0x08, 0x00, 0x08, 0x00, 0x08, 0x03, 0x01, 0x11, 0x00, 0x02,
        0x11, 0x01, 0x03, 0x11, 0x01, 0xff, 0xc4, 0x00, 0x1f, 0x00, 0x00, 0x01, 0x05, 0x01, 0x01, 0x01,
        0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05,
        0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0xff, 0xc4, 0x00, 0xb5, 0x10, 0x00, 0x02, 0x01, 0x03, 0x03,
        0x02, 0x04, 0x03, 0x05, 0x05, 0x04, 0x04, 0x00, 0x00, 0x01, 0x7d, 0x01, 0x02, 0x03, 0x00, 0x04,
        0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81,
        0x91, 0xa1, 0x08, 0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0, 0x24, 0x33, 0x62, 0x72, 0x82,
        0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x34, 0x35, 0x36,
        0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56,
        0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76,
        0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95,
        0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3,
        0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca,
        0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7,
        0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa, 0xff, 0xc4, 0x00,
        0x1f, 0x01, 0x00, 0x03, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0xff, 0xc4,
        0x00, 0xb5, 0x11, 0x00, 0x02, 0x01, 0x02, 0x04, 0x04, 0x03, 0x04, 0x07, 0x05, 0x04, 0x04, 0x00,
        0x01, 0x02, 0x77, 0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51,
        0x07, 0x61, 0x71, 0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23,
        0x33, 0x52, 0xf0, 0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18,
        0x19, 0x1a, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45,
        0x46, 0x47, 0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65,
        0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84,
        0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2,
        0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9,
        0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7,
        0xd8, 0xd9, 0xda, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf2, 0xf3, 0xf4, 0xf5,
        0xf6, 0xf7, 0xf8, 0xf9, 0xfa, 0xff, 0xdb, 0x00, 0x43, 0x00, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
        0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
        0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
        0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
        0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0xff, 0xdb, 0x00, 0x43, 0x01, 0x01,
        0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
        0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
        0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
        0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0xff,
        0xdd, 0x00, 0x04, 0x00, 0x01, 0xff, 0xda, 0x00, 0x0c, 0x03, 0x01, 0x00, 0x02, 0x11, 0x03, 0x11,
        0x00, 0x3f, 0x00, 0xe7, 0xeb, 0xfc, 0xaf, 0x3f, 0xdb, 0x03, 0xff, 0xd9,
    ];
    let img = decode(FILE, &Limits::default()).unwrap();
    assert_eq!((img.width, img.height), (8, 8));
    for p in img.rgba.chunks(4) {
        for (got, want) in p.iter().zip([200u8, 100, 50, 255]) {
            assert!(got.abs_diff(want) <= 2, "{p:?}");
        }
    }
}
