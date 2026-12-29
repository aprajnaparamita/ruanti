//! Expected values are worked out by hand from `imagesource.cpp`.

mod common;

use common::{png, run, source};
use ruanti_tex::{Limits, MeshFilter, TextureSource, escape_modifier};

const RED: u32 = 0xFFFF_0000;
const GREEN: u32 = 0xFF00_FF00;
const BLUE: u32 = 0xFF00_00FF;
const WHITE: u32 = 0xFFFF_FFFF;
const CLEAR: u32 = 0;
/// An arbitrary opaque colour: (200, 100, 50).
const MID: u32 = 0xFFC8_6432;

fn basic() -> TextureSource {
    source(&[
        ("mid.png", 1, 1, &[MID]),
        ("red.png", 1, 1, &[RED]),
        ("half.png", 1, 1, &[0x80FF_0000]),
        ("faint.png", 1, 1, &[0x4000_00FF]),
        ("clear.png", 1, 1, &[CLEAR]),
        // red green / blue white
        ("quad.png", 2, 2, &[RED, GREEN, BLUE, WHITE]),
        ("strip.png", 1, 4, &[RED, GREEN, BLUE, WHITE]),
        ("big.png", 4, 4, &[MID; 16]),
    ])
}

fn one(name: &str) -> u32 {
    let (w, h, p) = run(&mut basic(), name);
    assert_eq!((w, h), (1, 1), "{name}");
    p[0]
}

#[test]
fn overlay_operator() {
    // Opaque below: (200 * 127 + 255 * 128) / 255 = 227, 100 * 127 / 255 = 49, 50 * 127 / 255 = 24.
    assert_eq!(one("mid.png^half.png"), 0xFFE3_3118);
    // Both semi-transparent: colour is interpolated by the top alpha alone, and alpha becomes
    // 128 + 127 * 64 * 64 / 65025 = 135.
    assert_eq!(one("half.png^faint.png"), 0x87BF_0040);
    // Onto nothing, or fully opaque: replaced.
    assert_eq!(one("clear.png^faint.png"), 0x4000_00FF);
    assert_eq!(one("faint.png^red.png"), RED);
    assert_eq!(one("faint.png^clear.png"), 0x4000_00FF);
}

#[test]
fn upscaling_and_groups() {
    let mut s = basic();
    // The smaller layer is scaled to the larger one, whichever is on top.
    assert_eq!(run(&mut s, "red.png^big.png").0, 4);
    assert_eq!(run(&mut s, "big.png^red.png"), (4, 4, vec![RED; 16]));
    // A parenthesised group is not scaled: only the top left pixel changes.
    let (w, _, p) = run(&mut s, "big.png^(red.png)");
    assert_eq!((w, p[0], p[1], p[4]), (4, RED, MID, MID));
    assert_eq!(run(&mut s, "(quad.png^(clear.png))").2, [RED, GREEN, BLUE, WHITE]);
}

#[test]
fn grammar_errors() {
    let mut s = basic();
    assert!(s.get("").is_none());
    assert!(s.get("red.png)").is_none());
    assert!(s.get("(red.png").is_none());
    // A failed prefix leaves the later parts to start afresh.
    assert_eq!(one("(^red.png"), RED);
    // A failed group discards what was below it.
    assert!(s.get("red.png^()").is_none());
    // Unknown and broken modifiers leave the image alone.
    assert_eq!(one("mid.png^[nonsense"), MID);
    assert_eq!(one("mid.png^[multiply:nocolor"), MID);
    assert_eq!(one("mid.png^"), MID);
    assert!(s.get("[brighten").is_none());
    // A missing file gives a 1x1 opaque dummy, and nothing is made from an empty name.
    let (w, h, p) = run(&mut s, "nope.png");
    assert_eq!((w, h, p[0] >> 24), (1, 1, 255));
}

#[test]
fn brighten_noalpha_makealpha() {
    // 127.5 + 0.5 * v, truncated.
    assert_eq!(one("mid.png^[brighten"), 0xFFE3_B198);
    assert_eq!(one("faint.png^[noalpha"), BLUE);
    assert_eq!(one("mid.png^[makealpha:200,100,50"), 0x00C8_6432);
    assert_eq!(one("mid.png^[makealpha:200,100,51"), MID);
}

#[test]
fn multiply_screen() {
    // 200 * 128 / 255 = 100, 100 * 255 / 255 = 100, 50 * 0 = 0.
    assert_eq!(one("mid.png^[multiply:#80ff00"), 0xFF64_6400);
    // 255 - (55 * 127) / 255 = 228, then 255, and 50.
    assert_eq!(one("mid.png^[screen:#80ff00"), 0xFFE4_FF32);
}

#[test]
fn colorize() {
    assert_eq!(one("mid.png^[colorize:#0000ff"), BLUE);
    assert_eq!(one("mid.png^[colorize:#0000ff:255"), BLUE);
    assert_eq!(one("clear.png^[colorize:#0000ff"), CLEAR);
    // Full ratio replaces the alpha too; `alpha` keeps it (64 * 255 / 255).
    assert_eq!(one("faint.png^[colorize:red:255"), RED);
    assert_eq!(one("faint.png^[colorize:red:alpha"), 0x40FF_0000);
    // d = 51 / 255 = 0.2: r = 200 * 0.8 = 160, g = 80, b = 50 * 0.8 + 255 * 0.2 = 91.
    assert_eq!(one("mid.png^[colorize:#0000ff:51"), 0xFFA0_505B);
    // No ratio with a translucent colour uses its alpha (51); alpha is interpolated too.
    assert_eq!(one("mid.png^[colorize:#0000ff33"), 0xD6A0_505B);
    // `alpha` with a translucent colour: ratio is the colour's alpha, not a replacement.
    assert_eq!(one("mid.png^[colorize:#0000ff33:alpha"), 0xD6A0_505B);
}

#[test]
fn opacity_invert() {
    // 255 * 127 / 255 = 127; 128 * 127 / 255 = 63 (the reference truncates).
    assert_eq!(one("mid.png^[opacity:127"), 0x7FC8_6432);
    assert_eq!(one("half.png^[opacity:127"), 0x3FFF_0000);
    assert_eq!(one("mid.png^[invert:rgb"), 0xFF37_9BCD);
    assert_eq!(one("mid.png^[invert:ab"), 0x00C8_64CD);
}

#[test]
fn contrast() {
    // Zero and zero: the slope is tan(atan(1)), c is 0.5.
    assert_eq!(one("mid.png^[contrast:0:0"), MID);
    // Brightness 127: slope 0, c = 255 + 0.5.
    assert_eq!(one("mid.png^[contrast:0:127"), WHITE);
    assert_eq!(one("mid.png^[contrast:0:-127"), 0xFF00_0000);
    // Contrast -127, brightness 0: slope = tan(pi/4 / 128) = 0.006136,
    // c = 127.5 - 0.782 + 0.5 = 127.218, so 200 -> 128, 100 -> 127, 50 -> 127.
    assert_eq!(one("mid.png^[contrast:-127"), 0xFF80_7F7F);
}

#[test]
fn hsl() {
    assert_eq!(one("red.png^[hsl:120"), GREEN);
    assert_eq!(one("red.png^[hsl:-120"), BLUE);
    // Saturation -100 leaves the lightness of (200, 100, 50): 125.
    assert_eq!(one("mid.png^[hsl:0:-100"), 0xFF7D_7D7D);
    assert_eq!(one("faint.png^[hsl:0:0:100"), 0x40FF_FFFF);
    // Colorize: brightness 0.3 * 255 = 76.5, saturation 0 gives grey 77 (76.5 rounds up),
    // and the result is opaque whatever the input alpha was.
    assert_eq!(one("half.png^[colorizehsl:0:0"), 0xFF4D_4D4D);
    // Hue 0, saturation 50, lightness of white 100%: stays white.
    assert_eq!(one("[fill:1x1:white^[colorizehsl:0"), WHITE);
}

#[test]
fn overlay_and_hardlight() {
    // base (200, 100, 50)/255, blend (64, 128, 192)/255:
    // r >= .5: 1 - 2 * (55/255) * (191/255) = 0.6769 -> 172
    // g < .5: 2 * (100/255) * (128/255) = 0.3937 -> 100
    // b < .5: 2 * (50/255) * (192/255) = 0.2953 -> 75
    let mut s = source(&[("mid.png", 1, 1, &[MID]), ("top.png", 1, 1, &[0x8040_80C0])]);
    assert_eq!(run(&mut s, "mid.png^[overlay:top.png").2, [0xFFAC_644B]);
    // Hard light swaps the roles, and takes the other image's alpha:
    // r: 2 * 64/255 * 200/255 -> 100; g: 1 - 2 * (127/255) * (155/255) -> 100;
    // b: 1 - 2 * (63/255) * (205/255) -> 153
    assert_eq!(run(&mut s, "mid.png^[hardlight:top.png").2, [0x8064_6499]);
}

#[test]
fn transforms() {
    let (r, g, b, w) = (RED, GREEN, BLUE, WHITE);
    let expect = [
        ("I", [r, g, b, w]),
        // Counter-clockwise: the top right pixel moves to the top left.
        ("R90", [g, w, r, b]),
        ("R180", [w, b, g, r]),
        ("R270", [b, r, w, g]),
        ("FX", [g, r, w, b]),
        ("FXR90", [r, b, g, w]),
        ("FY", [b, w, r, g]),
        ("FYR90", [w, g, b, r]),
    ];
    let mut s = basic();
    for (i, (name, pixels)) in expect.iter().enumerate() {
        assert_eq!(run(&mut s, &format!("quad.png^[transform{name}")).2, pixels, "{name}");
        assert_eq!(run(&mut s, &format!("quad.png^[transform{i}")).2, pixels, "{i}");
        let lower = name.to_lowercase();
        assert_eq!(run(&mut s, &format!("quad.png^[transform{lower}")).2, pixels, "{lower}");
    }
    assert_eq!(run(&mut s, "quad.png^[transformFXR90"), run(&mut s, "quad.png^[transform4r90"));
    assert_eq!(run(&mut s, "quad.png^[transformR90R90"), run(&mut s, "quad.png^[transform2"));
    assert_eq!(run(&mut s, "strip.png^[transformR90").0, 4);
}

#[test]
fn combine() {
    let mut s = basic();
    let (w, h, p) = run(&mut s, "[combine:3x2:0,0=red.png:2,1=mid.png:-1,0=quad.png");
    // The last part hangs off the left edge: only its right column lands on x = 0.
    assert_eq!((w, h), (3, 2));
    assert_eq!(p, [GREEN, CLEAR, CLEAR, WHITE, CLEAR, MID]);
    // Escaped modifiers in an argument.
    let inner = escape_modifier("red.png^[opacity:127");
    assert_eq!(inner, "red.png\\^[opacity\\:127");
    assert_eq!(run(&mut s, &format!("[combine:1x1:0,0={inner}")).2, [0x7FFF_0000]);
    // Two levels of nesting.
    let nested = escape_modifier(&format!("[combine:1x1:0,0={inner}"));
    assert_eq!(run(&mut s, &format!("[combine:1x1:0,0={nested}")).2, [0x7FFF_0000]);
    // Over an existing image the size is ignored.
    assert_eq!(run(&mut s, "red.png^[combine:9x9:0,0=mid.png"), (1, 1, vec![MID]));
}

#[test]
fn fill() {
    let mut s = basic();
    assert_eq!(run(&mut s, "[fill:2x1:#20F02080"), (2, 1, vec![0x8020_F020; 2]));
    let (_, _, p) = run(&mut s, "quad.png^[fill:5x5:1,1:red");
    assert_eq!(p, [RED, GREEN, BLUE, RED]);
    assert_eq!(run(&mut s, "quad.png^[fill:1x1:2,0:red").2, [RED, GREEN, BLUE, WHITE]);
    assert!(s.get("[fill:0x1:red").is_none());
    assert!(s.get("[fill:23001x1:red").is_none());
    assert!(s.get("[fill:-1x1:red").is_none());
}

#[test]
fn lowpart() {
    let mut s = basic();
    // From y = 4 * 50 / 100 = 2, height 4 * 50 / 100 + 1 = 3, clipped to the image.
    assert_eq!(run(&mut s, "[lowpart:50:strip.png").2, [CLEAR, CLEAR, BLUE, WHITE]);
    // 25%: y = 3.
    assert_eq!(run(&mut s, "[lowpart:25:strip.png").2, [CLEAR, CLEAR, CLEAR, WHITE]);
    // 0% still covers one row, but it lies outside the image.
    assert_eq!(run(&mut s, "[lowpart:0:strip.png").2, [CLEAR; 4]);
}

#[test]
fn frames_and_sheets() {
    let mut s = basic();
    assert_eq!(run(&mut s, "strip.png^[verticalframe:4:2"), (1, 1, vec![BLUE]));
    assert_eq!(run(&mut s, "strip.png^[verticalframe:2:1").2, [BLUE, WHITE]);
    // Index clamped to the last frame.
    assert_eq!(run(&mut s, "strip.png^[verticalframe:4:9").2, [WHITE]);
    // More frames than rows: one row each, and past the end Irrlicht copies the last row.
    assert_eq!(run(&mut s, "strip.png^[verticalframe:8:6").2, [WHITE]);
    assert_eq!(run(&mut s, "quad.png^[sheet:2x2:1,0"), (1, 1, vec![GREEN]));
    assert_eq!(run(&mut s, "quad.png^[sheet:2x2:0,1").2, [BLUE]);
    assert_eq!(run(&mut s, "quad.png^[sheet:2x2:2,0").0, 2);
}

#[test]
fn mask_and_resize() {
    let mut s = basic();
    // Bitwise AND of all four channels, with the mask upscaled.
    assert_eq!(run(&mut s, "quad.png^[mask:mid.png").2, [0xFFC8_0000, 0xFF00_6400,
        0xFF00_0032, MID]);
    // Exact multiple: samples from the pixel edge.
    let (w, h, p) = run(&mut s, "quad.png^[resize:4x2");
    assert_eq!((w, h), (4, 2));
    assert_eq!(p, [RED, RED, GREEN, GREEN, BLUE, BLUE, WHITE, WHITE]);
    // Not a multiple: borders are kept, x = 0.5, 1.0, 1.5 -> columns 0, 1, 1.
    assert_eq!(run(&mut s, "quad.png^[resize:3x2").2, [RED, GREEN, GREEN, BLUE, WHITE, WHITE]);
    assert!(run(&mut s, "quad.png^[resize:0x2").0 == 2);
}

#[test]
fn crack() {
    // Two 2x2 frames: the first marks the top left pixel black, the second the bottom right.
    let black = 0xFF00_0000;
    let frames = [black, CLEAR, CLEAR, CLEAR, CLEAR, CLEAR, CLEAR, black];
    let holed = [CLEAR, WHITE, WHITE, WHITE];
    let mut s = source(&[
        ("crack_anylength.png", 2, 4, &frames),
        ("w.png", 2, 2, &[WHITE; 4]),
        ("tall.png", 2, 4, &[WHITE; 8]),
        ("holed.png", 2, 2, &holed),
        ("wide.png", 4, 4, &[WHITE; 16]),
    ]);
    assert_eq!(run(&mut s, "w.png^[crack:1:1").2, [WHITE, WHITE, WHITE, black]);
    // A frame past the end shows the last one.
    assert_eq!(run(&mut s, "w.png^[crack:1:7").2, [WHITE, WHITE, WHITE, black]);
    // Two animation frames are each cracked.
    let (_, _, p) = run(&mut s, "tall.png^[crack:2:0");
    assert_eq!(p, [black, WHITE, WHITE, WHITE, black, WHITE, WHITE, WHITE]);
    // `o` only draws over opaque pixels.
    assert_eq!(run(&mut s, "holed.png^[crack:1:0").2[0], black);
    assert_eq!(run(&mut s, "holed.png^[cracko:1:0").2, holed);
    // A 2x2 grid: each tile is the whole frame.
    let (_, _, p) = run(&mut s, "wide.png^[crack:2:1:0");
    let at: Vec<usize> = p.iter().enumerate().filter(|&(_, &c)| c == black).map(|(i, _)| i).collect();
    assert_eq!(at, [0, 2, 8, 10]);
    assert_eq!(run(&mut s, "w.png^[crack:1:-1").2, [WHITE; 4]);
}

#[test]
fn inventorycube() {
    let mut s = source(&[
        ("t.png", 4, 4, &[0xFF64_6464; 16]),
        ("l.png", 4, 4, &[0xFFC8_0000; 16]),
        ("r.png", 4, 4, &[0xFF00_C800; 16]),
    ]);
    let (w, h, p) = run(&mut s, "[inventorycube{t.png{l.png{r.png");
    assert_eq!((w, h), (36, 36));
    let at = |x: usize, y: usize| p[y * 36 + x];
    // Top: (u, v) = (0, 0) anchors at (12, 0), offset size / 2 = 2; its row 1 starts at dx 0.
    assert_eq!(at(14, 1), 0xFF64_6464);
    assert_eq!(at(16, 0), 0xFF64_6464);
    // Left anchors at (0, 8), shaded 214/256: 200 * 214 / 256 = 167.
    assert_eq!(at(2, 8), 0xFFA7_0000);
    // Right anchors at (16, 14), shaded 171/256: 200 * 171 / 256 = 133.
    assert_eq!(at(18, 15), 0xFF00_8500);
    // The corners stay empty.
    assert_eq!((at(0, 0), at(35, 0), at(0, 35), at(35, 35)), (0, 0, 0, 0));
    // At this size the side faces reach row 2 * 3 + 5 * 3 + 8 + 5 = 34 and no further.
    let used: Vec<bool> = (0..36).map(|y| (0..36).any(|x| at(x, y) != 0)).collect();
    assert_eq!(used, [vec![true; 35], vec![false]].concat());
    // `&` means `^`.
    let (w, _, p) = run(&mut s, "[inventorycube{t.png&l.png{l.png{r.png");
    assert_eq!((w, p[36 + 14]), (36, 0xFFC8_0000));
    assert!(s.get("t.png^[inventorycube{t.png{l.png{r.png").is_some_and(|i| i.width == 4));
}

#[test]
fn inline_png() {
    let mut s = basic();
    let data = base64(&png(1, 1, &[0x80FF_0000]));
    assert_eq!(run(&mut s, &format!("[png:{data}")).2, [0x80FF_0000]);
    assert_eq!(run(&mut s, &format!("mid.png^[png:{data}")).2, [0xFFE3_3118]);
    assert_eq!(one("mid.png^[png:!!!"), MID);
}

fn base64(data: &[u8]) -> String {
    let table = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let v = c.iter().enumerate().fold(0u32, |v, (i, &b)| v | u32::from(b) << (16 - 8 * i));
        for i in 0..=c.len() {
            out.push(table[(v >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

#[test]
fn mesh_filter() {
    let pixels = [RED, CLEAR, CLEAR, CLEAR];
    let mut s = source(&[("a.png", 4, 1, &pixels)]);
    assert_eq!(run(&mut s, "a.png^[applyfiltersformesh").2, pixels);
    assert_eq!(s.mesh_texture_name("a.png"), "a.png");
    s.set_mesh_filter(MeshFilter { clean_transparent: true, min_size: None });
    assert_eq!(s.mesh_texture_name("a.png"), "a.png^[applyfiltersformesh");
    // Two passes, for a 4 pixel wide image: colour spreads two pixels, alpha stays 0.
    assert_eq!(run(&mut s, "a.png^[applyfiltersformesh").2, [RED, 0x00FF_0000, 0x00FF_0000,
        0x00FF_0000]);
    s.set_mesh_filter(MeshFilter { clean_transparent: false, min_size: Some(192) });
    // ceil(192 / 1) = 192 times, so the long side is 768.
    assert_eq!(run(&mut s, "a.png^[applyfiltersformesh").0, 768);
}

#[test]
fn hostile_strings_are_bounded() {
    let mut s = basic();
    let deep = format!("{}red.png{}", "(".repeat(10_000), ")".repeat(10_000));
    assert!(s.get(&deep).is_none());
    let long = format!("red.png{}", "^[brighten".repeat(20_000));
    assert!(s.get(&long).is_some());
    assert!(s.get("[fill:23000x23000:red").is_none());
    s.set_limits(Limits { max_allocated: 100, ..Limits::default() });
    assert_eq!(run(&mut s, "[combine:8x8:0,0=[fill\\:8x8\\:red").2, [CLEAR; 64]);
    // Junk must not panic.
    s.set_limits(Limits::default());
    for name in [
        "[", "[combine", "[combine:", "[combine:4x4:", "[combine:4x4:,=", "[fill", "[fill:",
        "[inventorycube", "[inventorycube{{{", "[lowpart:", "red.png^[crack", "red.png^[sheet:",
        "red.png^[verticalframe:", "red.png^[resize", "red.png^[hsl:", "red.png^[contrast:",
        "[png:", "\\", "^", "^^^", "()", "red.png^[mask:", "red.png^[overlay:", "é^[transformé",
        "red.png^[transformf", "[combine:4x4:99999999999,-99999999999=red.png",
        "red.png^[verticalframe:-1:-1", "quad.png^[sheet:23000x23000:22999,22999",
    ] {
        s.get(name);
    }
}

#[test]
fn shipped_crack_texture() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../.ref/luanti/textures/base/pack/crack_anylength.png"
    );
    let Ok(data) = std::fs::read(path) else { return };
    let mut s = source(&[("w.png", 16, 16, &[WHITE; 256])]);
    s.insert_base("crack_anylength.png", data);
    let first = run(&mut s, "w.png^[crack:1:0").2;
    let last = run(&mut s, "w.png^[crack:1:4").2;
    let touched = |p: &[u32]| p.iter().filter(|&&c| c != WHITE).count();
    assert!(touched(&first) > 0 && touched(&last) > touched(&first));
}
