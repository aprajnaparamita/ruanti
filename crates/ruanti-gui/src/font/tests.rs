use super::*;
use ruanti_types::Color;

fn asset(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../assets/fonts/{name}.ttf", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn fonts(name: &str) -> Fonts {
    let mut f = Fonts::default();
    f.set_font(FontStyle::default(), asset(name)).unwrap();
    f
}

fn at(px: u32) -> Font {
    Font { px, style: FontStyle::default() }
}

const CHARS: &str = "AaBbgijlmMwW.,;0127@#Wäß€";
const KERNED: &str = "AVAToTe. Wavy";

/// FreeType 2.14.3's own numbers (read through Pillow): pixel size, ascender, height,
/// advance of each of `CHARS`, and the kerning in `KERNED`.
type Row = (u32, i32, i32, [i32; 25], i32);

#[rustfmt::skip]
const ARIMO: &[Row] = &[
    (13, 12, 15, [9, 8, 9, 8, 8, 3, 3, 3, 11, 11, 9, 12, 3, 3, 3, 7, 7, 7, 7, 13, 7, 12, 8, 8, 7], -2),
    (14, 13, 16, [9, 8, 9, 8, 8, 3, 3, 3, 11, 11, 10, 13, 4, 4, 4, 8, 8, 8, 8, 14, 8, 13, 8, 9, 7], -5),
    (16, 15, 18, [11, 9, 11, 9, 9, 3, 3, 3, 13, 13, 12, 15, 5, 5, 5, 9, 9, 9, 9, 17, 9, 15, 9, 10, 9], -5),
    (24, 22, 28, [16, 13, 16, 14, 14, 6, 6, 6, 20, 20, 17, 23, 6, 6, 6, 13, 13, 13, 13, 25, 15, 23, 13, 15, 13], -13),
    (32, 29, 37, [21, 18, 22, 17, 17, 7, 7, 7, 27, 28, 23, 30, 9, 9, 9, 18, 18, 18, 18, 33, 20, 30, 18, 19, 18], -15),
];
// This font has no `ä`; half the ascender stands in for it.
#[rustfmt::skip]
const DROID: &[Row] = &[
    (13, 14, 17, [8, 7, 8, 8, 7, 3, 3, 3, 12, 11, 10, 11, 4, 3, 4, 7, 7, 7, 7, 11, 8, 11, 7, 8, 7], 0),
    (16, 17, 21, [10, 9, 10, 9, 8, 4, 4, 4, 14, 14, 12, 14, 4, 4, 4, 9, 9, 9, 9, 14, 10, 14, 8, 10, 9], 0),
    (32, 34, 42, [20, 17, 20, 19, 17, 8, 8, 8, 29, 28, 24, 28, 9, 8, 9, 18, 18, 18, 18, 28, 21, 28, 17, 19, 18], 0),
];

fn check(name: &str, rows: &[Row]) {
    let f = fonts(name);
    for (px, asc, height, adv, kern) in rows {
        let font = at(*px);
        assert_eq!(f.ascender(font), *asc, "{name} {px}");
        assert_eq!(f.line_height(font), height + 1, "{name} {px}");
        let got: Vec<_> = CHARS.chars().map(|c| f.char_width(font, c)).collect();
        assert_eq!(got, adv, "{name} {px}");
        let plain: i32 = KERNED.chars().map(|c| f.char_width(font, c)).sum();
        assert_eq!(f.width(font, KERNED.chars()) - plain, *kern, "{name} {px}");
    }
}

#[test]
fn matches_freetype() {
    check("Arimo-Regular", ARIMO);
    check("DroidSansFallbackFull", DROID);
    let c = fonts("Cousine-Regular");
    for (px, asc, height, w) in [(13, 11, 15, 8), (16, 14, 18, 10), (24, 20, 27, 14), (40, 34, 45, 24)] {
        assert_eq!((c.ascender(at(px)), c.line_height(at(px))), (asc, height + 1));
        assert!(CHARS.chars().all(|ch| c.char_width(at(px), ch) == w));
    }
}

#[test]
fn sizes_and_defaults() {
    let mut f = Fonts::default();
    assert_eq!(f.default_font().px, 16);
    f.set_settings(FontSettings { font_size: 100, scale: 1.5, ..Default::default() });
    assert_eq!(f.default_font().px, 108);
    assert_eq!(f.font(FontSpec { size: Some(999), ..Default::default() }).px, 500);
    f.set_settings(FontSettings { size_divisible_by: 8, font_size: 13, ..Default::default() });
    assert_eq!(f.default_font().px, 16);
}

#[test]
fn lines_and_positions() {
    let f = fonts("Arimo-Regular");
    let h = f.line_height(at(16));
    let w = |s: &str| f.width(at(16), s.chars());
    assert_eq!(f.dimension(at(16), "ab\r\nabcd\rx\n".chars()), IVec2::new(w("abcd"), 4 * h));
    assert_eq!(f.dimension(at(16), "".chars()), IVec2::new(0, h));
    // The first character whose right edge reaches the position.
    assert_eq!(f.char_from_pos(at(16), "aaa".chars(), 0), Some(0));
    assert_eq!(f.char_from_pos(at(16), "aaa".chars(), 9), Some(0));
    assert_eq!(f.char_from_pos(at(16), "aaa".chars(), 10), Some(1));
    assert_eq!(f.char_from_pos(at(16), "aaa".chars(), 28), None);
}

#[test]
fn fallback_font() {
    let mut f = fonts("Arimo-Regular");
    let han = f.char_width(at(16), '漢');
    assert_eq!(han, 15, "without a glyph anywhere the ascender is used");
    f.set_fallback(asset("DroidSansFallbackFull")).unwrap();
    assert_eq!(f.char_width(at(16), '漢'), 16);
    let g = f.layout(at(16), "a漢");
    assert_eq!(g.len(), 2);
    assert_ne!(g[0].key.face, g[1].key.face);
    assert_eq!(g[0].pen, IVec2::new(0, 15));
    assert_eq!(g[1].pen, IVec2::new(8, 16));
    assert!(f.rasterize(g[1].key).is_some());
}

#[test]
fn bitmaps() {
    let f = fonts("Arimo-Regular");
    let g = f.layout(at(32), "l ");
    assert_eq!(g.len(), 1);
    let b = f.rasterize(g[0].key).unwrap();
    assert_eq!(b.alpha.len(), (b.size.x * b.size.y) as usize);
    // A hinted `l` is a solid bar that stands on the baseline.
    assert_eq!(b.offset().y + b.size.y as i32, 0);
    assert!(b.alpha.iter().filter(|a| **a == 254).count() * 10 > b.alpha.len() * 6);
}

#[test]
fn media_fonts() {
    let mut f = fonts("Arimo-Regular");
    let mono = Font { px: 16, style: FontStyle { mono: true, ..Default::default() } };
    assert!(matches!(f.set_media_font("regularr", vec![]), Err(FontError::UnknownName(_))));
    assert!(matches!(f.set_media_font("mono_regular", vec![]), Err(FontError::UnknownName(_))));
    assert!(matches!(f.set_media_font("mono", b"OTTO....".to_vec()), Err(FontError::Magic)));
    f.set_media_font("mono", asset("Cousine-Regular")).unwrap();
    assert_eq!(f.char_width(mono, 'i'), 10);
    f.clear_media_fonts();
    assert_eq!(f.char_width(mono, 'i'), 3);
}

/// Pack a font as WOFF with every table compressed.
fn woff(ttf: &[u8]) -> Vec<u8> {
    let n = usize::from(u16::from_be_bytes([ttf[4], ttf[5]]));
    let mut dir = Vec::new();
    let mut body = Vec::new();
    for t in 0..n {
        let e = &ttf[12 + 16 * t..28 + 16 * t];
        let at = |i: usize| u32::from_be_bytes(e[i..i + 4].try_into().unwrap()) as usize;
        let raw = &ttf[at(8)..at(8) + at(12)];
        let z = miniz_oxide::deflate::compress_to_vec_zlib(raw, 6);
        let z = if z.len() < raw.len() { z } else { raw.to_vec() };
        dir.extend(&e[..4]);
        for v in [44 + 20 * n + body.len(), z.len(), raw.len()] {
            dir.extend((v as u32).to_be_bytes());
        }
        dir.extend(&e[4..8]);
        body.extend(&z);
        body.resize(body.len().next_multiple_of(4), 0);
    }
    let mut out = b"wOFF\0\x01\0\0".to_vec();
    out.extend((44 + dir.len() as u32 + body.len() as u32).to_be_bytes());
    out.extend((n as u16).to_be_bytes());
    out.resize(44, 0);
    out.extend(dir);
    out.extend(body);
    out
}

#[test]
fn woff_and_broken_files() {
    let ttf = asset("Arimo-Regular");
    let packed = woff(&ttf);
    let mut f = Fonts::default();
    f.set_media_font("regular", packed.clone()).unwrap();
    assert_eq!(f.char_width(at(16), 'W'), 15);
    for step in 1..40 {
        let mut f = Fonts::default();
        for d in [&ttf, &packed] {
            if f.set_font(FontStyle::default(), d[..d.len() * step / 40].to_vec()).is_ok() {
                f.layout(at(16), "abc").iter().for_each(|g| drop(f.rasterize(g.key)));
            }
        }
    }
    // Overwrite pieces of the file: nothing may panic.
    for i in 0..200 {
        let mut d = ttf.clone();
        let at_byte = i * 7919 * 13 % d.len();
        let end = (at_byte + 64).min(d.len());
        d[at_byte..end].fill(if i % 2 == 0 { 0xFF } else { 0x7F });
        let mut f = Fonts::default();
        if f.set_font(FontStyle::default(), d).is_ok() {
            f.layout(at(16), "Agß").iter().for_each(|g| drop(f.rasterize(g.key)));
        }
    }
}

#[test]
fn drawing_runs() {
    let f = fonts("Arimo-Regular");
    let mut out = DrawList::new();
    let e = EnrichedString::new("AV\x1b(c@#ff000080)A b\n c", None);
    f.draw(&mut out, at(16), &e, IVec2::new(10, 20));
    let got: Vec<_> = out
        .iter()
        .map(|c| match c {
            DrawCmd::Text { text, pos, color, .. } => (text.as_str(), pos.x as i32, pos.y as i32, *color),
            _ => panic!(),
        })
        .collect();
    let x = 10 + f.width(at(16), "AVA".chars()) - f.char_width(at(16), 'A');
    let red = Color(0x80FF_0000);
    let line2 = 20 + f.line_height(at(16));
    assert_eq!(
        got,
        [
            ("AV", 11, 21, Color(0x7F00_0000)),
            ("AV", 10, 20, Color::WHITE),
            ("A b", x + 1, 21, Color(0x4000_0000)),
            ("A b", x, 20, red),
            (" c", 11, line2 + 1, Color(0x4000_0000)),
            (" c", 10, line2, red),
        ]
    );
}
