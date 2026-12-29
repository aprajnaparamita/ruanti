//! Pictures are compared with what the formulas of Luanti's driver and shaders give, written
//! down here once more in their plainest form.
use super::raster::{Gpu, Image, Picture};
use super::*;
use glam::DVec2;
use ruanti_types::{Color, DrawCmd};
use std::cell::Cell;

const RED: Color = Color::argb(255, 255, 0, 0);
const GREEN: Color = Color::argb(255, 0, 255, 0);
const BLUE: Color = Color::argb(255, 0, 0, 255);

/// Good enough to pick test cases.
struct Random(u64);

impl Random {
    /// From `min` up to and including `max`.
    fn range(&mut self, min: i32, max: i32) -> i32 {
        self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
        min + ((self.0 >> 33) % (max - min + 1) as u64) as i32
    }
}

fn rect(x0: i32, y0: i32, x1: i32, y1: i32) -> Rect {
    Rect::new(IVec2::new(x0, y0).as_vec2(), IVec2::new(x1, y1).as_vec2())
}

fn fill(r: Rect, color: Color) -> DrawCmd {
    DrawCmd::Fill { rect: r, colors: [color; 4] }
}

fn image(texture: &str, rect: Rect, src: Option<Rect>) -> DrawCmd {
    DrawCmd::Image { texture: texture.into(), rect, src, tint: Color::WHITE, rotation: 0.0 }
}

fn turned(texture: &str, rect: Rect, rotation: f32) -> DrawCmd {
    DrawCmd::Image { texture: texture.into(), rect, src: None, tint: Color::WHITE, rotation }
}

fn text(text: &str, x: i32, y: i32, color: Color) -> DrawCmd {
    DrawCmd::Text {
        text: text.into(),
        pos: IVec2::new(x, y).as_vec2(),
        size: 10.0,
        font: FontStyle::default(),
        color,
    }
}

/// Textures are named after their size, "16x8" for example. No two texels are the same.
#[derive(Default)]
struct Textures {
    names: Vec<String>,
    images: Vec<Image>,
    asked: usize,
}

fn texel(x: i64, y: i64) -> [u8; 3] {
    [x as u8, y as u8, (x / 256 * 16 + y / 256) as u8]
}

impl Textures2d for Textures {
    fn texture(&mut self, name: &str) -> Option<TextureInfo> {
        self.asked += 1;
        let (w, h) = name.split_once('x')?;
        let size = UVec2::new(w.parse().ok()?, h.parse().ok()?);
        let id = self.names.iter().position(|n| n == name).unwrap_or_else(|| {
            let texels = (0..size.y).flat_map(|y| (0..size.x).map(move |x| (x, y)));
            let texels = texels.map(|(x, y)| {
                let [r, g, b] = texel(x.into(), y.into());
                [r, g, b, 255]
            });
            self.names.push(name.into());
            self.images.push(Image { size, texels: texels.collect() });
            self.names.len() - 1
        });
        Some(TextureInfo { id: id as u32, size })
    }
}

/// Every character is a glyph 8 wide and 10 high, apart from the space. The bitmap starts 1
/// right and 2 below the pen.
#[derive(Default)]
struct Letters {
    /// Goes up when the font is replaced.
    font: u32,
    laid_out: Cell<usize>,
    rasterized: Cell<usize>,
    longest: usize,
}

impl Letters {
    const SIZE: UVec2 = UVec2::new(6, 7);
    const OFFSET: IVec2 = IVec2::new(1, 2);

    fn alpha(font: u32, c: char, x: u32, y: u32) -> u8 {
        ((c as u32 * 31 + x * 57 + y * 101 + font * 13) % 255 + 1) as u8
    }
}

impl GlyphSource for Letters {
    type Key = (u32, char);

    fn layout(&mut self, text: &str, _: f32, _: FontStyle, out: &mut Vec<(Self::Key, IVec2)>) {
        self.laid_out.set(self.laid_out.get() + 1);
        self.longest = self.longest.max(text.chars().count());
        let pens = (0..).map(|i| IVec2::new(i * 8, 0));
        out.extend(text.chars().map(|c| (self.font, c)).zip(pens));
    }

    fn rasterize(&mut self, (font, c): Self::Key) -> Option<GlyphImage> {
        self.rasterized.set(self.rasterized.get() + 1);
        let pixels = (0..Self::SIZE.y).flat_map(|y| (0..Self::SIZE.x).map(move |x| (x, y)));
        (c != ' ').then(|| GlyphImage {
            size: Self::SIZE,
            offset: Self::OFFSET,
            alpha: pixels.map(|(x, y)| Self::alpha(font, c, x, y)).collect(),
        })
    }
}

/// Everything needed to see a draw list.
#[derive(Default)]
struct Screen {
    textures: Textures,
    letters: Letters,
    tessellator: Tessellator<(u32, char)>,
    frame: Frame2d,
    gpu: Gpu,
}

impl Screen {
    fn tessellate(&mut self, list: &[DrawCmd], size: UVec2) -> &Frame2d {
        self.frame.clear();
        let (textures, letters) = (&mut self.textures, &mut self.letters);
        self.tessellator.tessellate(list, size, textures, letters, &mut self.frame);
        check(&self.frame, size);
        &self.frame
    }

    fn draw(&mut self, list: &[DrawCmd], size: UVec2) -> Picture {
        self.tessellate(list, size);
        self.gpu.upload(&mut self.tessellator.atlas);
        self.gpu.images = std::mem::take(&mut self.textures.images);
        let picture = self.gpu.draw(&self.frame, size);
        self.textures.images = std::mem::take(&mut self.gpu.images);
        picture
    }
}

/// What has to be true of every frame.
fn check(frame: &Frame2d, target: UVec2) {
    let mut end = 0;
    let mut last = None;
    for step in &frame.steps {
        let (Step::Special(
            Special::Item { clip, .. }
            | Special::Model { clip, .. }
            | Special::Minimap { clip, .. },
        )
        | Step::Batch(Batch { clip, .. })) = step;
        if let Some([x, y, w, h]) = clip {
            assert!(*w > 0 && *h > 0 && x + w <= target.x && y + h <= target.y, "{step:?}");
        }
        if let Step::Batch(b) = step {
            assert_eq!(b.indices.start, end);
            assert!(b.indices.end > b.indices.start && b.indices.end.is_multiple_of(6));
            end = b.indices.end;
            let texture = match b.texture {
                Texture2d::White => Texture2d::Glyphs(0),
                other => other,
            };
            assert_ne!(last, Some((texture, b.linear, b.clip)), "should be one batch");
            last = Some((texture, b.linear, b.clip));
        } else {
            last = None;
        }
    }
    assert_eq!(end as usize, frame.indices.len());
    assert!(frame.indices.iter().all(|i| (*i as usize) < frame.vertices.len()));
    let finite = |v: &Vertex2d| v.pos.iter().chain(&v.uv).all(|c| c.is_finite());
    assert!(frame.vertices.iter().all(finite));
}

fn batches(frame: &Frame2d) -> Vec<(Texture2d, u32)> {
    let batch = |s: &Step| match s {
        Step::Batch(b) => Some((b.texture, b.indices.len() as u32 / 6)),
        Step::Special(_) => None,
    };
    frame.steps.iter().filter_map(batch).collect()
}

/// Positions and texture coordinates in texels of the opposite corners of every quad.
fn quads(frame: &Frame2d, texture: Vec2) -> Vec<[[f32; 2]; 4]> {
    let corners = |q: &[Vertex2d; 4]| {
        let uv = [q[0].uv, q[2].uv].map(|uv| (Vec2::from(uv) * texture).to_array());
        [q[0].pos, q[2].pos, uv[0], uv[1]]
    };
    frame.vertices.as_chunks().0.iter().map(corners).collect()
}

#[test]
fn vertices_are_20_bytes() {
    assert_eq!(size_of::<Vertex2d>(), 20);
}

#[test]
fn fills_cover_whole_pixels() {
    let size = UVec2::new(8, 6);
    let picture = Screen::default().draw(&[fill(rect(3, 1, 4, 5), RED)], size);
    for (x, y) in (0..6).flat_map(|y| (0..8).map(move |x| (x, y))) {
        let inside = x == 3 && (1..5).contains(&y);
        assert_eq!(picture.at(x, y), if inside { [1.0, 0.0, 0.0, 1.0] } else { [0.0; 4] });
    }
}

#[test]
fn blending_is_plain() {
    let half = Color::argb(128, 200, 100, 0);
    let list =
        [fill(rect(0, 0, 4, 1), BLUE), fill(rect(1, 0, 2, 1), half), fill(rect(2, 0, 4, 1), half)];
    let picture = Screen::default().draw(&list, UVec2::new(4, 1));
    assert_eq!(picture.rgb(0, 0), [0, 0, 255]);
    // 200 * 128 / 255, 100 * 128 / 255, 255 * 127 / 255. Neighbours do not overlap.
    for x in 1..4 {
        assert_eq!(picture.rgb(x, 0), [100, 50, 127]);
    }
}

#[test]
fn fractions_go_to_the_nearest_edge() {
    let r = Rect::new(Vec2::new(0.6, -0.4), Vec2::new(2.4, 1.5));
    let frame = Screen::default().tessellate(&[fill(r, RED)], UVec2::splat(8)).clone();
    let [min, max, ..] = quads(&frame, Vec2::ONE)[0];
    assert_eq!((min, max), ([1.0, 0.0], [2.0, 2.0]));
}

/// The shader moves the rectangle by 0.375, so the middle of pixel `x` is 0.125 into the piece
/// of the gradient that belongs to it.
#[test]
fn gradients_are_those_of_the_reference() {
    let size = UVec2::new(10, 10);
    let across = DrawCmd::Fill {
        rect: rect(0, 0, 10, 5),
        colors: [Color::BLACK, Color::WHITE, Color::BLACK, Color::WHITE],
    };
    let down = DrawCmd::Fill {
        rect: rect(0, 5, 10, 10),
        colors: [Color::BLACK, Color::BLACK, Color::WHITE, Color::WHITE],
    };
    let picture = Screen::default().draw(&[across, down], size);
    for i in 0..10 {
        assert!((picture.at(i, 2)[0] - (f64::from(i) + 0.125) / 10.0).abs() < 1e-6);
    }
    for i in 0..5 {
        assert!((picture.at(3, 5 + i)[0] - (f64::from(i) + 0.125) / 5.0).abs() < 1e-6);
    }
}

/// The triangles are top-left, top-right, bottom-right and top-left, bottom-right, bottom-left.
#[test]
fn the_diagonal_starts_at_the_top_left() {
    let colors = [Color::BLACK, Color::WHITE, Color::BLACK, Color::BLACK];
    let list = [DrawCmd::Fill { rect: rect(0, 0, 10, 10), colors }];
    let picture = Screen::default().draw(&list, UVec2::splat(10));
    // White is only in the corner of the first triangle: brightness is x - y there.
    assert_eq!(picture.at(2, 7)[0], 0.0);
    assert_eq!(picture.at(4, 5)[0], 0.0);
    assert!((picture.at(7, 2)[0] - 0.5).abs() < 1e-6);
    assert!((picture.at(9, 0)[0] - 0.9).abs() < 1e-6);
}

/// `draw2DRectangle` clips first and then puts the colours in the corners.
#[test]
fn clipped_gradients_are_squeezed() {
    let colors = [Color::BLACK, Color::WHITE, Color::BLACK, Color::WHITE];
    let gradient = DrawCmd::Fill { rect: rect(0, 0, 20, 4), colors };
    let list = [DrawCmd::Clip(Some(rect(10, 1, 15, 30))), gradient.clone()];
    let picture = Screen::default().draw(&list, UVec2::new(20, 4));
    assert_eq!(picture.at(9, 2), [0.0; 4]);
    assert_eq!(picture.at(15, 2), [0.0; 4]);
    assert_eq!(picture.at(12, 0), [0.0; 4]);
    for x in 10..15 {
        assert!((picture.at(x, 2)[0] - (f64::from(x) - 9.875) / 5.0).abs() < 1e-6);
    }
    // The edge of the screen is not a clip rectangle.
    let picture = Screen::default().draw(&[gradient], UVec2::new(10, 4));
    assert!((picture.at(9, 2)[0] - 9.125 / 20.0).abs() < 1e-6);
}

/// Texel that `draw2DImage` shows in the pixel `at` of `d0..d1`. Its middle is 0.5 - 0.375, or
/// an eighth, into its piece of the image. `None` when the next texel starts less than a
/// thousandth further on.
fn sampled(at: i32, dest: [i32; 2], src: [i32; 2], size: u32) -> Option<i64> {
    let (at, [d0, d1], [s0, s1]) = (i64::from(at), dest.map(i64::from), src.map(i64::from));
    // Counts in fractions of a texel, so that everything is exact.
    let one = 8 * (d1 - d0);
    let t = s0 * one + (8 * (at - d0) + 1) * (s1 - s0);
    let near_next = t.rem_euclid(one) * 1000 >= one * 999;
    (!near_next).then(|| t.div_euclid(one).rem_euclid(size.into()))
}

#[test]
fn images_show_the_texels_of_the_reference() {
    let mut random = Random(1);
    let mut screen = Screen::default();
    let size = UVec2::new(60, 50);
    let (mut seen, mut skipped) = (0, 0);
    for round in 0..600 {
        let (w, h) = [(16, 16), (7, 33), (64, 48), (1, 5)][round % 4];
        let (x0, y0) = (random.range(-30, 50), random.range(-30, 40));
        let mut dest = [x0, y0, x0 + random.range(1, 70), y0 + random.range(1, 70)];
        // Whole, a part, more than there is, mirrored.
        let src = match round / 4 % 4 {
            0 => [0, 0, w, h],
            1 => [random.range(0, w - 1), random.range(0, h - 1), w, h],
            2 => [random.range(-40, 0), -h, random.range(1, 90), 0],
            _ => [w, h, 0, random.range(0, h - 1)],
        };
        if round % 3 == 0 {
            dest[2] = x0 + (src[2] - src[0]).abs();
            dest[3] = y0 + (src[3] - src[1]).abs();
        }
        let clip = (round % 5 > 1).then(|| {
            let (x, y) = (random.range(-5, 40), random.range(-5, 40));
            [x, y, x + random.range(1, 50), y + random.range(1, 50)]
        });
        let to_rect = |r: [i32; 4]| rect(r[0], r[1], r[2], r[3]);
        let list = [
            DrawCmd::Clip(clip.map(to_rect)),
            image(&format!("{w}x{h}"), to_rect(dest), Some(to_rect(src))),
        ];
        let picture = screen.draw(&list, size);
        let clip = clip.unwrap_or([0, 0, 60, 50]);
        for (x, y) in (0..50).flat_map(|y| (0..60).map(move |x| (x, y))) {
            let covered = |r: [i32; 4]| (r[0]..r[2]).contains(&x) && (r[1]..r[3]).contains(&y);
            let got = picture.at(x as u32, y as u32);
            if !covered(dest) || !covered(clip) {
                assert_eq!(got, [0.0; 4], "{x} {y} {list:?}");
                continue;
            }
            let u = sampled(x, [dest[0], dest[2]], [src[0], src[2]], w as u32);
            let v = sampled(y, [dest[1], dest[3]], [src[1], src[3]], h as u32);
            if let (Some(u), Some(v)) = (u, v) {
                assert_eq!(picture.rgb(x as u32, y as u32), texel(u, v), "{x} {y} {list:?}");
                seen += 1;
            } else {
                skipped += 1;
            }
        }
    }
    assert!(seen > 100_000 && skipped < seen / 1000, "{seen} {skipped}");
}

/// 16 texels on 98 pixels: pixel 6 looks at texel (6 + 0.125) * 16 / 98 = 1, exactly the edge.
/// Whatever is chosen there, it has to be the same in the whole column.
#[test]
fn texel_edges_are_straight() {
    let list = [image("16x16", rect(3, 5, 101, 103), None)];
    let picture = Screen::default().draw(&list, UVec2::splat(110));
    let column = |x: u32| picture.rgb(x, 5)[0];
    // The next edges are at pixels 12.125 and 18.25.
    assert_eq!([3, 8, 9, 15, 16, 21, 22].map(column), [0, 0, 1, 1, 2, 2, 3]);
    for (x, y) in (5..103).flat_map(|y| (3..101).map(move |x| (x, y))) {
        assert_eq!(picture.rgb(x, y), [column(x), column(y - 2), 0], "{x} {y}");
    }
}

/// Not even linear filtering changes images that are not scaled.
#[test]
fn unscaled_images_are_exact() {
    let mut screen = Screen::default();
    let list = [image("300x40", rect(5, 3, 305, 43), None)];
    screen.draw(&list, UVec2::new(320, 50));
    for linear in [false, true] {
        let Some(Step::Batch(b)) = screen.frame.steps.first_mut() else { panic!("no batch") };
        b.linear = linear;
        screen.gpu.images = std::mem::take(&mut screen.textures.images);
        let picture = screen.gpu.draw(&screen.frame, UVec2::new(320, 50));
        screen.textures.images = std::mem::take(&mut screen.gpu.images);
        for (x, y) in (0..40).flat_map(|y| (0..300).map(move |x| (x, y))) {
            assert_eq!(picture.rgb(x + 5, y + 3), texel(x.into(), y.into()));
        }
    }
}

#[test]
fn tints_multiply() {
    let list = [DrawCmd::Image {
        texture: "200x100".into(),
        rect: rect(0, 0, 200, 100),
        src: None,
        tint: Color::argb(255, 128, 255, 0),
        rotation: 0.0,
    }];
    let picture = Screen::default().draw(&list, UVec2::new(200, 100));
    // 180 * 128 / 255 is 90.4.
    assert_eq!(picture.rgb(180, 90), [90, 90, 0]);
}

/// The chat console draws its background with the source rectangle (0, -height, width, 0).
#[test]
fn textures_repeat() {
    let list = [image("10x10", rect(0, 0, 25, 15), Some(rect(0, -15, 25, 0)))];
    let picture = Screen::default().draw(&list, UVec2::new(25, 15));
    assert_eq!(picture.rgb(0, 0), texel(0, 5));
    assert_eq!(picture.rgb(24, 14), texel(4, 9));
}

#[test]
fn hidden_and_missing_images_are_left_out() {
    let mut screen = Screen::default();
    let list = [
        image("nonsense", rect(0, 0, 5, 5), None),
        image("0x4", rect(0, 0, 5, 5), None),
        image("4x4", rect(50, 0, 55, 5), None),
        image("4x4", rect(5, 0, 5, 5), None),
        image("4x4", rect(5, 0, 2, 5), None),
    ];
    assert_eq!(*screen.tessellate(&list, UVec2::splat(20)), Frame2d::default());
    // What does not show is not even asked for.
    assert_eq!(screen.textures.asked, 2);
}

/// A 16x16 texture with a frame 4 wide on the left, 5 at the top, 3 on the right and 2 at the
/// bottom, on 40x30 pixels.
#[test]
fn nine_slices_by_hand() {
    let nine = |middle| DrawCmd::NineSlice {
        texture: "16x16".into(),
        rect: rect(10, 20, 50, 50),
        src: None,
        middle,
        tint: Color::WHITE,
    };
    let mut screen = Screen::default();
    let frame = screen.tessellate(&[nine(rect(4, 5, 13, 14))], UVec2::splat(100)).clone();
    let (x, y) = ([10.0, 14.0, 47.0, 50.0], [20.0, 25.0, 48.0, 50.0]);
    let (u, v) = ([0.0, 4.0, 13.0, 16.0], [0.0, 5.0, 14.0, 16.0]);
    let quads = quads(&frame, Vec2::splat(16.0));
    assert_eq!(quads.len(), 9);
    for (i, [min, max, uv_min, uv_max]) in quads.into_iter().enumerate() {
        let (c, r) = (i % 3, i / 3);
        assert_eq!((min, max), ([x[c], y[r]], [x[c + 1], y[r + 1]]));
        // Stretched parts are sampled 0.375 pixels further to the left and top, or almost.
        let shift = |stretched: bool, scale: f32| if stretched { 0.375 * scale } else { 0.0 };
        let shift = Vec2::new(shift(c == 1, 9.0 / 33.0), shift(r == 1, 9.0 / 23.0));
        let expected = [Vec2::new(u[c], v[r]), Vec2::new(u[c + 1], v[r + 1])].map(|e| e - shift);
        assert!((Vec2::from(uv_min) - expected[0]).length() < 2e-3, "{i}");
        assert!((Vec2::from(uv_max) - expected[1]).length() < 2e-3, "{i}");
    }
    assert_eq!(batches(&frame), [(Texture2d::Image(0), 9)]);
    // Measured from the other end it is the same.
    assert_eq!(*screen.tessellate(&[nine(rect(4, 5, -3, -2))], UVec2::splat(100)), frame);
}

/// `middle` starts at the corner of the source rectangle.
#[test]
fn nine_slices_of_a_part() {
    let list = [DrawCmd::NineSlice {
        texture: "32x32".into(),
        rect: rect(0, 0, 8, 8),
        src: Some(rect(16, 8, 24, 16)),
        middle: rect(2, 2, -2, -2),
        tint: Color::WHITE,
    }];
    let picture = Screen::default().draw(&list, UVec2::splat(8));
    for (x, y) in (0..8).flat_map(|y| (0..8).map(move |x| (x, y))) {
        assert_eq!(picture.rgb(x, y), texel(i64::from(x) + 16, i64::from(y) + 8));
    }
}

/// The corners keep their size and overlap; there is no room for the rest.
#[test]
fn nine_slices_smaller_than_their_corners() {
    let list = [DrawCmd::NineSlice {
        texture: "16x16".into(),
        rect: rect(10, 10, 16, 16),
        src: None,
        middle: rect(4, 4, 12, 12),
        tint: Color::WHITE,
    }];
    let frame = Screen::default().tessellate(&list, UVec2::splat(100)).clone();
    let expected = [
        [[10.0, 10.0], [14.0, 14.0], [0.0, 0.0], [4.0, 4.0]],
        [[12.0, 10.0], [16.0, 14.0], [12.0, 0.0], [16.0, 4.0]],
        [[10.0, 12.0], [14.0, 16.0], [0.0, 12.0], [4.0, 16.0]],
        [[12.0, 12.0], [16.0, 16.0], [12.0, 12.0], [16.0, 16.0]],
    ];
    assert_eq!(quads(&frame, Vec2::splat(16.0)), expected);
}

/// `drawCompassRotate`: counter-clockwise, in the square that is then stretched.
#[test]
fn rotated_images() {
    let mut screen = Screen::default();
    let size = UVec2::new(60, 40);
    // Texels 2 wide become 20x10 pixels each. Looks at the middle of each quarter.
    let mut quarters = |degrees: f32| {
        let picture = screen.draw(&[turned("2x2", rect(10, 10, 50, 30), degrees)], size);
        [(20, 15), (40, 15), (20, 25), (40, 25)].map(|(x, y)| {
            let [r, g, b, a] = picture.at(x, y).map(|c| (c * 255.0).round());
            assert_eq!((b, a), (0.0, 255.0));
            [r, g]
        })
    };
    let (top_left, top_right) = ([0.0, 0.0], [1.0, 0.0]);
    let (bottom_left, bottom_right) = ([0.0, 1.0], [1.0, 1.0]);
    assert_eq!(quarters(360.0), [top_left, top_right, bottom_left, bottom_right]);
    assert_eq!(quarters(90.0), [top_right, bottom_right, top_left, bottom_left]);
    assert_eq!(quarters(-90.0), [bottom_left, top_left, bottom_right, top_right]);
    assert_eq!(quarters(180.0), [bottom_right, bottom_left, top_right, top_left]);
}

#[test]
fn rotated_images_stay_in_their_rectangle() {
    let mut screen = Screen::default();
    let size = UVec2::new(60, 40);
    let list = [turned("8x8", rect(10, 10, 50, 30), 45.0)];
    let picture = screen.draw(&list, size);
    let Step::Batch(b) = &screen.frame.steps[0] else { panic!("no batch") };
    assert_eq!((b.linear, b.clip), (true, Some([10, 10, 40, 20])));
    // The corners of the square end up 1.41 from the centre, so those of the rectangle are
    // empty: |x| + |y| <= 1.41 is inside.
    let mut empty = 0;
    for (x, y) in (0..40).flat_map(|y| (0..60).map(move |x| (x, y))) {
        let p = DVec2::new(f64::from(x) + 0.5 - 30.0, f64::from(y) + 0.5 - 20.0);
        let p = (p / DVec2::new(20.0, 10.0)).abs();
        let inside = p.max_element() < 1.0 && p.element_sum() < std::f64::consts::SQRT_2;
        assert_eq!(picture.at(x, y)[3] > 0.99, inside, "{x} {y}");
        empty += u32::from(p.max_element() < 1.0 && !inside);
    }
    assert!(empty > 100);

    // A clip rectangle and the edge of the target make it smaller still.
    let list = [DrawCmd::Clip(Some(rect(20, 0, 90, 25))), list[0].clone()];
    screen.tessellate(&list, UVec2::new(40, 40));
    let Step::Batch(b) = &screen.frame.steps[0] else { panic!("no batch") };
    assert_eq!(b.clip, Some([20, 10, 20, 15]));
}

#[test]
fn clip_rectangles_replace_each_other() {
    let everything = fill(rect(-10, -10, 30, 30), RED);
    let painted = |list: &[DrawCmd]| {
        let picture = Screen::default().draw(list, UVec2::splat(20));
        let pixels = (0..20).flat_map(|y| (0..20).map(move |x| (x, y)));
        pixels.filter(|(x, y)| picture.at(*x, *y)[3] > 0.0).count()
    };
    let clip = |r| DrawCmd::Clip(Some(r));
    assert_eq!(painted(std::slice::from_ref(&everything)), 400);
    assert_eq!(painted(&[clip(rect(2, 3, 5, 7)), everything.clone()]), 12);
    assert_eq!(painted(&[clip(rect(15, 15, 90, 90)), everything.clone()]), 25);
    let list = [clip(rect(2, 3, 5, 7)), clip(rect(4, 4, 14, 5)), everything.clone()];
    assert_eq!(painted(&list), 10);
    assert_eq!(painted(&[clip(rect(2, 3, 5, 7)), DrawCmd::Clip(None), everything.clone()]), 400);
    // Empty, inverted, elsewhere, nonsense: nothing shows, until the next one.
    let nan = Rect::new(Vec2::new(f32::NAN, 0.0), Vec2::splat(9.0));
    for r in [rect(5, 5, 5, 9), rect(9, 9, 5, 5), rect(30, 30, 40, 40), nan] {
        assert_eq!(painted(&[clip(r), everything.clone()]), 0);
        assert_eq!(painted(&[clip(r), DrawCmd::Clip(None), everything.clone()]), 400);
    }
}

#[test]
fn text_is_put_together_from_glyphs() {
    let size = UVec2::new(60, 30);
    let list = [
        fill(rect(0, 0, 60, 30), BLUE),
        // Cuts through the first and the last letter, and through all of them from above.
        DrawCmd::Clip(Some(rect(8, 7, 33, 30))),
        text("a bc", 5, 3, Color::argb(100, 255, 0, 0)),
    ];
    let picture = Screen::default().draw(&list, size);
    let mut expected = Picture::new(size);
    for (x, y) in (0..30).flat_map(|y| (0..60).map(move |x| (x, y))) {
        expected.blend(x, y, [0.0, 0.0, 1.0, 1.0]);
    }
    for (i, c) in "a bc".chars().enumerate().filter(|(_, c)| *c != ' ') {
        for (x, y) in (0..7).flat_map(|y| (0..6).map(move |x| (x, y))) {
            let alpha = f64::from(Letters::alpha(0, c, x, y)) / 255.0 * 100.0 / 255.0;
            let (x, y) = (5 + i as u32 * 8 + 1 + x, 3 + 2 + y);
            if (8..33).contains(&x) && y >= 7 {
                expected.blend(x, y, [1.0, 0.0, 0.0, alpha]);
            }
        }
    }
    for (x, y) in (0..30).flat_map(|y| (0..60).map(move |x| (x, y))) {
        assert_eq!(picture.rgb(x, y), expected.rgb(x, y), "{x} {y}");
    }
}

#[test]
fn neighbours_share_a_batch() {
    let glyphs = Texture2d::Glyphs(0);
    let mut screen = Screen::default();
    let list = [
        fill(rect(0, 0, 9, 9), RED),
        fill(rect(1, 1, 9, 9), GREEN),
        image("8x8", rect(0, 0, 9, 9), None),
        image("8x8", rect(9, 0, 18, 9), None),
        image("4x4", rect(9, 0, 18, 9), None),
        // Text is clipped before it is drawn, so the clip rectangle does not matter.
        DrawCmd::Clip(Some(rect(0, 0, 40, 6))),
        text("ab", 0, 0, RED),
        DrawCmd::Clip(None),
        text("cd", 0, 10, RED),
        // The cursor, a selected line.
        fill(rect(0, 0, 1, 9), RED),
        text("e", 0, 20, RED),
        image("4x4", rect(9, 0, 18, 9), None),
        fill(rect(0, 0, 1, 9), RED),
        text("f", 0, 30, RED),
    ];
    let frame = screen.tessellate(&list, UVec2::splat(50));
    let expected = [
        (Texture2d::White, 2),
        (Texture2d::Image(0), 2),
        (Texture2d::Image(1), 1),
        (glyphs, 6),
        (Texture2d::Image(1), 1),
        (glyphs, 2),
    ];
    assert_eq!(batches(frame), expected);
    let picture =
        screen.draw(&[text("a", 0, 0, RED), fill(rect(0, 0, 40, 40), GREEN)], UVec2::splat(50));
    assert_eq!((picture.rgb(3, 3), picture.rgb(39, 39)), ([0, 255, 0], [0, 255, 0]));
}

/// Lists can be tessellated one after another into the same frame.
#[test]
fn lists_are_appended() {
    let (mut frame, mut screen) = (Frame2d::default(), Screen::default());
    let mut add = |list: &[DrawCmd]| {
        let (textures, letters) = (&mut screen.textures, &mut screen.letters);
        screen.tessellator.tessellate(list, UVec2::splat(50), textures, letters, &mut frame);
    };
    add(&[fill(rect(0, 0, 9, 9), RED), DrawCmd::Clip(Some(rect(0, 0, 2, 2)))]);
    add(&[fill(rect(10, 10, 19, 19), GREEN)]);
    assert_eq!(batches(&frame), [(Texture2d::White, 2)]);
    // The clip rectangle of the first one is gone.
    assert_eq!(quads(&frame, Vec2::ONE)[1][..2], [[10.0, 10.0], [19.0, 19.0]]);
    check(&frame, UVec2::splat(50));
}

#[test]
fn things_in_3d_keep_their_place() {
    let stack = ItemStack { name: "default:dirt".into(), count: 3, ..Default::default() };
    let item = |r| DrawCmd::Item { stack: stack.clone(), rect: r, rotation: ItemRotation::Hovered };
    let model = DrawCmd::Model {
        mesh: "character.b3d".into(),
        textures: vec!["character.png".into()],
        rect: rect(-5, 0, 5, 9),
        rotation: Vec2::new(10.0, 20.0),
        frame: 1.5,
    };
    let list = [
        fill(rect(0, 0, 9, 9), RED),
        item(rect(1, 1, 5, 5)),
        DrawCmd::Clip(Some(rect(-3, 2, 30, 6))),
        model,
        item(rect(1, 6, 9, 9)),
        DrawCmd::Minimap { rect: rect(8, 0, 9, 9) },
        fill(rect(0, 0, 9, 9), RED),
    ];
    let mut screen = Screen::default();
    let frame = screen.tessellate(&list, UVec2::splat(20));
    let clip = Some([0, 2, 20, 4]);
    let red = |start| {
        Step::Batch(Batch {
            texture: Texture2d::White,
            linear: false,
            clip: None,
            indices: start..start + 6,
        })
    };
    let rotation = ItemRotation::Hovered;
    let expected = [
        red(0),
        Step::Special(Special::Item {
            stack: stack.clone(),
            rect: rect(1, 1, 5, 5),
            rotation,
            clip: None,
        }),
        Step::Special(Special::Model {
            mesh: "character.b3d".into(),
            textures: vec!["character.png".into()],
            rect: rect(-5, 0, 5, 9),
            rotation: Vec2::new(10.0, 20.0),
            frame: 1.5,
            clip,
        }),
        Step::Special(Special::Minimap { rect: rect(8, 0, 9, 9), clip }),
        red(6),
    ];
    assert_eq!(frame.steps, expected);
}

/// Draw lists come from what servers send.
#[test]
fn odd_numbers_do_no_harm() {
    const ODD: [f32; 14] = [
        0.0,
        -0.0,
        1.0,
        7.5,
        -3.0,
        40.0,
        1e-40,
        65536.0,
        -2e9,
        2.5e9,
        f32::MAX,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NAN,
    ];
    let mut random = Random(7);
    let mut screen = Screen::default();
    for _ in 0..3000 {
        let mut odd = || ODD[random.range(0, 13) as usize];
        let mut r = || Rect { min: Vec2::new(odd(), odd()), max: Vec2::new(odd(), odd()) };
        let stack = ItemStack { name: "x".into(), count: 1, ..Default::default() };
        let (rects, tint) = ([r(), r(), r(), r(), r(), r(), r(), r(), r(), r()], RED);
        let texture = ["3x5", "0x0", "1x300", "", "x"][random.range(0, 4) as usize].to_string();
        let mut odd = || ODD[random.range(0, 13) as usize];
        let list = [
            DrawCmd::Fill { rect: rects[0], colors: [RED, GREEN, BLUE, RED] },
            DrawCmd::Clip(Some(rects[1])),
            DrawCmd::Fill { rect: rects[2], colors: [RED, GREEN, BLUE, RED] },
            fill(rects[3], RED),
            DrawCmd::Image {
                texture: texture.clone(),
                rect: rects[4],
                src: Some(rects[5]),
                tint,
                rotation: 0.0,
            },
            DrawCmd::Image {
                texture: texture.clone(),
                rect: rects[5],
                src: Some(rects[6]),
                tint,
                rotation: odd(),
            },
            DrawCmd::NineSlice {
                texture,
                rect: rects[7],
                src: Some(rects[8]),
                middle: rects[9],
                tint,
            },
            DrawCmd::Text {
                text: "ab \u{0}\u{1f600}".into(),
                pos: rects[8].min,
                size: odd(),
                font: FontStyle::default(),
                color: tint,
            },
            DrawCmd::Item { stack, rect: rects[4], rotation: ItemRotation::None },
            DrawCmd::Minimap { rect: rects[6] },
        ];
        // Checks what comes out.
        screen.tessellate(&list, UVec2::new(30, 20));
        screen.tessellator.atlas.mark_uploaded();
        screen.tessellate(&list, UVec2::ZERO);
        assert_eq!(screen.frame, Frame2d::default());
        screen.tessellate(&list, UVec2::MAX);
    }
}

#[test]
fn long_lines_are_cut_off() {
    let mut screen = Screen::default();
    let line = "\u{e9}".repeat(100_000);
    let frame = screen.tessellate(&[text(&line, -100_000, 0, RED)], UVec2::new(100, 20));
    // 13 letters of 8 pixels, the last one cut in half.
    assert_eq!(batches(frame), [(Texture2d::Glyphs(0), 13)]);
    assert_eq!(screen.letters.longest, 16384);
    let frame = screen.tessellate(&[text(&line, -200_000, 0, RED)], UVec2::new(100, 20));
    assert_eq!(*frame, Frame2d::default());
}

#[test]
fn only_lines_in_sight_are_laid_out() {
    let (mut screen, size) = (Screen::default(), UVec2::new(900, 100));
    // 1600 pixels wide. Letters 100 and 101 are in the clip rectangle.
    let line = "x".repeat(200);
    let list = [DrawCmd::Clip(Some(rect(800, 0, 816, 100))), text(&line, 0, 0, RED)];
    assert_eq!(batches(screen.tessellate(&list, size)), [(Texture2d::Glyphs(0), 2)]);
    let before = screen.letters.laid_out.get();
    for (x, y) in [(0, -500), (0, 600), (1500, 0)] {
        let list = [DrawCmd::Clip(None), text(&line, x, y, RED)];
        assert_eq!(*screen.tessellate(&list, size), Frame2d::default());
    }
    assert_eq!(screen.letters.laid_out.get(), before);
}

#[test]
fn lines_are_laid_out_once() {
    let mut screen = Screen::default();
    let size = UVec2::splat(100);
    // The shadow and the text itself.
    let list = [text("hello", 1, 1, Color::BLACK), text("hello", 0, 0, RED), text("hi", 0, 9, RED)];
    for _ in 0..10 {
        screen.draw(&list, size);
    }
    // One look at the font in each frame, and the two lines.
    assert_eq!(screen.letters.laid_out.get(), 10 + 2);
    assert_eq!(screen.letters.rasterized.get(), "helo".len() + "i".len());

    // A new font is noticed, and drawn.
    screen.letters.font = 1;
    let picture = screen.draw(&list, size);
    assert_eq!(screen.letters.laid_out.get(), 10 + 2 + 3);
    let alpha = Letters::alpha(1, 'h', 2, 6);
    assert_eq!(picture.rgb(3, 9 + 2 + 6)[0], alpha);

    // What was not drawn for a while is forgotten.
    assert_eq!(screen.tessellator.remembered(), 2);
    for _ in 0..200 {
        screen.draw(&[], size);
    }
    assert_eq!(screen.tessellator.remembered(), 0);
}

mod packing {
    use super::*;

    /// Glyphs are numbers; each has a size and a pattern of its own.
    fn glyph(key: u32, largest: i32) -> GlyphImage {
        let mut random = Random(key.into());
        random.range(0, 1);
        let size = IVec2::new(random.range(1, largest), random.range(1, largest)).as_uvec2();
        let alpha = (0..size.x * size.y).map(|i| (i * 7 + key * 31) as u8).collect();
        GlyphImage { size, offset: IVec2::new(1, -1), alpha }
    }

    /// Whether the texture at `slot` is the glyph `key`, with nothing right next to it.
    fn is_glyph(gpu: &Gpu, slot: &super::super::atlas::Slot, image: &GlyphImage) -> bool {
        let [u, v] = slot.uv(IVec2::ZERO).map(|c| (c * 1024.0) as u32);
        let page = &gpu.glyphs[slot.page as usize];
        let texel = |x: u32, y: u32| page.texels[((v + y) * 1024 + u + x) as usize];
        let (w, h) = (image.size.x, image.size.y);
        slot.size == image.size.as_ivec2()
            && slot.offset == image.offset
            && (0..h).all(|y| {
                (0..w).all(|x| texel(x, y) == [255, 255, 255, image.alpha[(y * w + x) as usize]])
                    && texel(w, y)[3] == 0
            })
            && (0..=w).all(|x| texel(x, h)[3] == 0)
    }

    #[test]
    fn glyphs_stay_apart() {
        let mut atlas = GlyphAtlas::new();
        let mut gpu = Gpu::default();
        let mut slots = Vec::new();
        for key in 0..6000 {
            let image = glyph(key, 30);
            slots.push((atlas.slot(key, || Some(image.clone())).expect("room"), image));
            // Uploads in between must not lose anything.
            if key % 1000 == 7 {
                gpu.upload(&mut atlas);
                assert!(atlas.pages().iter().all(|p| p.dirty().is_none()));
            }
        }
        gpu.upload(&mut atlas);
        assert!(slots.iter().all(|(slot, image)| is_glyph(&gpu, slot, image)));
        // 6000 glyphs of 15.5 x 15.5 on average are 1.4 pages.
        assert_eq!(atlas.pages().len(), 2);
        // They are remembered.
        assert!(atlas.slot(3, || panic!("known already")).is_some());
    }

    #[test]
    fn blank_glyphs_take_no_room() {
        let mut atlas = GlyphAtlas::new();
        let nothing = GlyphImage { size: UVec2::new(5, 0), offset: IVec2::ZERO, alpha: vec![] };
        assert!(atlas.slot('a', || None).is_none());
        assert!(atlas.slot('b', || Some(nothing)).is_none());
        assert!(atlas.slot('a', || panic!("known already")).is_none());
        assert!(atlas.pages().is_empty());
        // Neither do those with less data than there should be hurt.
        let short = GlyphImage { size: UVec2::new(5, 9), offset: IVec2::ZERO, alpha: vec![9; 8] };
        assert!(atlas.slot('c', || Some(short)).is_some());
        let huge = GlyphImage { size: UVec2::new(5000, 9), offset: IVec2::ZERO, alpha: vec![] };
        assert!(atlas.slot('d', || Some(huge)).is_none());
        let largest = GlyphImage { size: UVec2::splat(1016), offset: IVec2::ZERO, alpha: vec![] };
        assert!(atlas.slot('e', || Some(largest)).is_some());
        assert_eq!(atlas.pages().len(), 2);
    }

    /// Goes through many more glyphs than fit, with some on the screen all the time. Within a
    /// frame none may be wrong, and memory has to stay limited.
    #[test]
    fn the_atlas_starts_over() {
        let mut atlas = GlyphAtlas::new();
        let mut gpu = Gpu::default();
        let (mut most, mut restarts, mut pages) = (0, 0, 0);
        for frame in 0..4000_u32 {
            atlas.next_frame();
            restarts += u32::from(atlas.pages().len() < pages);
            let keys = (0..5).chain(frame * 5 + 5..frame * 5 + 10);
            let slots: Vec<_> = keys
                .map(|key| {
                    let image = glyph(key, 60);
                    (atlas.slot(key, || Some(image.clone())).expect("room"), image)
                })
                .collect();
            gpu.upload(&mut atlas);
            assert!(slots.iter().all(|(slot, image)| is_glyph(&gpu, slot, image)), "{frame}");
            pages = atlas.pages().len();
            most = most.max(pages);
        }
        // Some 750 glyphs of 31 x 31 on average fit on a page, and five pages are too many.
        assert!((3..=7).contains(&restarts), "{restarts}");
        assert_eq!(most, 5);
    }

    #[test]
    fn too_much_for_one_frame() {
        let mut atlas = GlyphAtlas::new();
        let mut gpu = Gpu::default();
        atlas.next_frame();
        let big = |key| {
            let alpha = vec![key as u8; 300 * 300];
            Some(GlyphImage { size: UVec2::splat(300), offset: IVec2::ZERO, alpha })
        };
        // Nine on each of eight pages, and no more than that.
        let drawn = (0..100).filter(|key| atlas.slot(*key, || big(*key)).is_some()).count();
        assert_eq!((drawn, atlas.pages().len()), (72, 8));
        assert!(atlas.slot(99, || panic!("there is no room")).is_none());
        assert!(atlas.slot(5, || panic!("known already")).is_some());
        // Not until they are uploaded, and not too often.
        for _ in 0..1000 {
            atlas.next_frame();
        }
        assert_eq!(atlas.pages().len(), 8);
        gpu.upload(&mut atlas);
        atlas.next_frame();
        assert_eq!(atlas.pages().len(), 1);
        assert!(atlas.slot(99, || big(99)).is_some());
        gpu.upload(&mut atlas);
        assert_eq!(gpu.glyphs.len(), 1);
    }
}

#[cfg(feature = "fonts")]
mod fonts {
    use super::*;
    use ruanti_gui::font::{Font, Fonts};

    fn load(name: &str) -> Vec<u8> {
        let path = format!("{}/../../assets/fonts/{name}.ttf", env!("CARGO_MANIFEST_DIR"));
        std::fs::read(path).expect("font in assets/fonts")
    }

    fn fonts() -> Fonts {
        let mut fonts = Fonts::default();
        fonts.set_font(FontStyle::default(), load("Arimo-Regular")).expect("a font");
        fonts
    }

    /// Text comes out as the GUI lays it out and rasterizes it.
    #[test]
    fn real_glyphs() {
        let (size, at) = (UVec2::new(200, 40), IVec2::new(7, 5));
        let line = "Wavy gj, \u{c4}!";
        let list = [DrawCmd::Text {
            text: line.into(),
            pos: at.as_vec2(),
            size: 22.0,
            font: FontStyle::default(),
            color: RED,
        }];
        let fonts = fonts();
        let mut expected = Picture::new(size);
        for placed in fonts.layout(Font::from_draw(22.0, FontStyle::default()), line) {
            let Some(bitmap) = fonts.rasterize(placed.key) else { continue };
            let start = at + placed.pen + bitmap.offset();
            for (i, alpha) in (0..).zip(&bitmap.alpha) {
                let p = start + UVec2::new(i % bitmap.size.x, i / bitmap.size.x).as_ivec2();
                expected.blend(p.x as u32, p.y as u32, [1.0, 0.0, 0.0, f64::from(*alpha) / 255.0]);
            }
        }
        let (mut frame, mut tessellator) = (Frame2d::default(), Tessellator::new());
        tessellator.tessellate(&list, size, &mut Textures::default(), &mut &fonts, &mut frame);
        let mut gpu = Gpu::default();
        gpu.upload(&mut tessellator.atlas);
        let picture = gpu.draw(&frame, size);
        let mut drawn = 0;
        for (x, y) in (0..size.y).flat_map(|y| (0..size.x).map(move |x| (x, y))) {
            assert_eq!(picture.rgb(x, y), expected.rgb(x, y), "{x} {y}");
            drawn += u32::from(picture.at(x, y)[3] > 0.5);
        }
        assert!(drawn > 200);
    }

    /// Fonts arrive one after another; text drawn before that has to change.
    #[test]
    fn fonts_that_arrive_later() {
        let mut fonts = fonts();
        let mut tessellator = Tessellator::new();
        let mut draw = |fonts: &mut Fonts| {
            let mut frame = Frame2d::default();
            let list = [text("hello \u{4e2d}", 0, 0, RED)];
            let size = UVec2::new(200, 40);
            tessellator.tessellate(&list, size, &mut Textures::default(), fonts, &mut frame);
            frame.vertices
        };
        let first = draw(&mut fonts);
        assert_eq!(draw(&mut fonts), first);
        fonts.set_fallback(load("DroidSansFallbackFull")).expect("a font");
        let second = draw(&mut fonts);
        assert_ne!(second, first);
        fonts.set_font(FontStyle::default(), load("Cousine-Regular")).expect("a font");
        assert_ne!(draw(&mut fonts), second);
    }

    /// How long a frame full of text takes: `cargo test --release -- --ignored --nocapture`.
    #[test]
    #[ignore = "measures time"]
    fn speed() {
        let fonts = fonts();
        let list = |round: usize| -> Vec<DrawCmd> {
            let rows = (0..60).flat_map(|i| {
                let line = format!("<player{i}> the quick brown fox jumps over the dog {round}");
                [
                    image("64x64", rect(500, i * 16, 516, i * 16 + 16), None),
                    fill(rect(0, i * 16, 500, i * 16 + 16), BLUE),
                    text(&line, 1, i * 16 + 1, Color::BLACK),
                    text(&line, 0, i * 16, RED),
                ]
            });
            rows.collect()
        };
        let (size, mut textures) = (UVec2::new(1920, 1080), Textures::default());
        let (mut frame, mut tessellator) = (Frame2d::default(), Tessellator::new());
        let mut time = |lists: &[Vec<DrawCmd>], rounds: u32| {
            let start = std::time::Instant::now();
            for list in lists.iter().cycle().take(rounds as usize) {
                frame.clear();
                tessellator.tessellate(list, size, &mut textures, &mut &fonts, &mut frame);
                tessellator.atlas.mark_uploaded();
            }
            start.elapsed() / rounds
        };
        let lists: Vec<_> = (0..300).map(list).collect();
        println!("first frame {:?}", time(&lists[..1], 1));
        println!("the same text again {:?}", time(&lists[..1], 1000));
        println!("new text in every frame {:?}", time(&lists[1..], 299));
        println!("{} commands, {} quads", lists[0].len(), frame.vertices.len() / 4);
    }
}
