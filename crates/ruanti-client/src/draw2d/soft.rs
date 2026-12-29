//! Draws small pictures of 3D things without the GPU: the nodes in inventory slots, and the
//! models that forms show.
//!
//! Luanti draws them with the graphics card, right into the slot or the form, in every frame. A
//! picture that is made once and then shown as a flat image costs far less, and what comes out
//! here is the same: textures taken at the nearest texel, and a depth buffer. Nodes in slots are
//! drawn without perspective ([`Picture::triangle`]), a model is seen through a camera
//! ([`Picture::triangle_in_clip_space`]).
use glam::{UVec2, Vec2, Vec3, Vec4};

/// Positions have this many steps per pixel, as on a graphics card. Whole numbers make sure
/// that two triangles that share an edge share no pixel and leave none out.
const STEPS: f32 = 256.0;

/// Positions are kept below this, in steps, so that products of two differences fit.
const FAR_OFF: f32 = (1u32 << 28) as f32;

/// The pixels of a texture: RGBA, row by row from the top.
#[derive(Clone, Copy, Debug)]
pub struct Texels<'a> {
    pub size: UVec2,
    pub rgba: &'a [u8],
}

impl Texels<'_> {
    /// Whether there is anything to draw, and as much as the size says.
    fn are_there(&self) -> bool {
        let count = self.size.x as usize * self.size.y as usize;
        count > 0 && self.rgba.len() >= count * 4
    }
}

/// What becomes of a texel's alpha.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Every texel is drawn solid.
    Opaque,
    /// Texels below half alpha are left out, the rest is solid.
    Clip,
    /// Texels without any alpha are left out, the rest is solid, however faint.
    ClipEmpty,
    /// Texels are laid over what is there by their alpha; those without any are left out.
    /// They hide what is drawn behind them later, as in Luanti, which lets see-through
    /// materials write depth.
    Blend,
}

/// How the triangles of one material are drawn.
#[derive(Clone, Copy, Debug)]
pub struct Surface<'a> {
    pub texels: Texels<'a>,
    pub mode: Mode,
    /// Leave out triangles that go counter-clockwise on the screen.
    pub cull_back: bool,
    /// Texture coordinates beyond the edge take the edge's texel instead of repeating.
    pub clamp_u: bool,
    pub clamp_v: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Corner {
    /// The picture spans -1 to 1 in x (to the right) and y (up); z grows away from the viewer.
    pub pos: Vec3,
    /// 0 to 1 is the whole texture, v from the top.
    pub uv: Vec2,
    /// Multiplied with the texel. Alpha is not used.
    pub color: [u8; 4],
}

/// A corner as a camera sees it, before the division that makes far things small.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClipCorner {
    /// In clip space, where a projection matrix leads: the picture spans -w to w in x (to the
    /// right) and y (up), and shows what lies between 0 and w in z.
    pub pos: Vec4,
    /// As in [`Corner`].
    pub uv: Vec2,
    /// As in [`Corner`].
    pub color: [u8; 4],
}

/// A picture that is being drawn. It starts out transparent.
pub struct Picture {
    size: UVec2,
    /// Colour times alpha, and alpha.
    pixels: Vec<[f32; 4]>,
    depth: Vec<f32>,
}

fn edge(a: [i64; 2], b: [i64; 2], p: [i64; 2]) -> i64 {
    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
}

/// Whether the edge from `a` to `b` of a clockwise triangle owns the pixels whose centre lies
/// right on it: the edges at the top and on the left do.
fn owns(a: [i64; 2], b: [i64; 2]) -> bool {
    b[1] < a[1] || (b[1] == a[1] && b[0] > a[0])
}

fn texel_index(at: f32, size: u32, clamp: bool) -> usize {
    let texel = (at * size as f32).floor() as i64;
    let size = i64::from(size);
    // Most coordinates stay within the texture, and a division takes long.
    if (0..size).contains(&texel) {
        return texel as usize;
    }
    (if clamp { texel.clamp(0, size - 1) } else { texel.rem_euclid(size) }) as usize
}

/// The sum of three values by their weights.
fn sum(value: [f32; 3], weight: [f32; 3]) -> f32 {
    value[0] * weight[0] + value[1] * weight[1] + value[2] * weight[2]
}

fn rgb(color: [u8; 4]) -> [f32; 3] {
    [color[0], color[1], color[2]].map(f32::from)
}

/// Which pixels of a picture a triangle covers.
struct Coverage {
    /// The corners in clockwise order.
    order: [usize; 3],
    /// Twice the area of the triangle, in square steps.
    area: i64,
    /// The first pixel column and row, and the last ones, whose centres can be inside.
    first: [i64; 2],
    last: [i64; 2],
    /// Pixels in a row of the picture.
    row: i64,
    /// How much each corner counts at the centre of the first pixel, and how much that changes
    /// from pixel to pixel, to the right and down. Together they always count `area`.
    start: [i64; 3],
    right: [i64; 3],
    down: [i64; 3],
    /// 1 if the edge across from the corner owns the pixels on it.
    slack: [i64; 3],
}

impl Coverage {
    /// `None` for a triangle without any area, and for one that is seen from behind if those are
    /// to be left out. The positions must be finite.
    fn new(corners: [Vec2; 3], size: UVec2, cull_back: bool) -> Option<Self> {
        let half = size.as_vec2() * 0.5;
        let place = |c: Vec2| {
            let x = (c.x + 1.0) * half.x * STEPS;
            let y = (1.0 - c.y) * half.y * STEPS;
            [x, y].map(|v| v.round().clamp(-FAR_OFF, FAR_OFF) as i64)
        };
        let mut order = [0, 1, 2];
        let mut at = corners.map(place);
        let mut area = edge(at[0], at[1], at[2]);
        if area == 0 || (area < 0 && cull_back) {
            return None;
        }
        if area < 0 {
            order.swap(1, 2);
            at.swap(1, 2);
            area = -area;
        }
        let steps = STEPS as i64;
        let below = |v: i64| (v - steps / 2).div_euclid(steps);
        let above = |v: i64| below(v) + i64::from((v - steps / 2).rem_euclid(steps) != 0);
        let low = |i: usize| at.iter().map(|p| p[i]).min().unwrap_or(0);
        let high = |i: usize| at.iter().map(|p| p[i]).max().unwrap_or(0);
        let first = [above(low(0)).max(0), above(low(1)).max(0)];
        let last =
            [below(high(0)).min(i64::from(size.x) - 1), below(high(1)).min(i64::from(size.y) - 1)];
        // Each corner's weight comes from the edge across from it.
        let edges = [(at[1], at[2]), (at[2], at[0]), (at[0], at[1])];
        let centre = first.map(|pixel| pixel * steps + steps / 2);
        Some(Coverage {
            order,
            area,
            first,
            last,
            row: i64::from(size.x),
            start: edges.map(|(a, b)| edge(a, b, centre)),
            right: edges.map(|(a, b)| (a[1] - b[1]) * steps),
            down: edges.map(|(a, b)| (b[0] - a[0]) * steps),
            slack: edges.map(|(a, b)| i64::from(owns(a, b))),
        })
    }

    /// The number of pixels that have to be looked at to find the ones that are covered.
    fn cost(&self) -> u64 {
        let [columns, rows] = [0, 1].map(|i| (self.last[i] - self.first[i] + 1).max(0) as u64);
        columns * rows
    }

    /// Calls `pixel` for every covered one, with its index in the picture and with how much each
    /// corner counts there.
    fn each(&self, mut pixel: impl FnMut(usize, [i64; 3])) {
        let mut start = self.start;
        for y in self.first[1]..=self.last[1] {
            let mut weight = start;
            let mut entered = false;
            for x in self.first[0]..=self.last[0] {
                if (0..3).all(|i| weight[i] + self.slack[i] > 0) {
                    entered = true;
                    pixel((y * self.row + x) as usize, weight);
                } else if entered {
                    // A row goes through a triangle in one piece.
                    break;
                }
                weight = [0, 1, 2].map(|i| weight[i] + self.right[i]);
            }
            start = [0, 1, 2].map(|i| start[i] + self.down[i]);
        }
    }
}

/// The part of a polygon where `inside` is not negative.
fn cut(polygon: &[ClipCorner], inside: fn(Vec4) -> f32) -> Vec<ClipCorner> {
    let mut out = Vec::with_capacity(polygon.len() + 1);
    let next = polygon.iter().cycle().skip(1);
    for (a, b) in polygon.iter().zip(next) {
        let (at_a, at_b) = (inside(a.pos), inside(b.pos));
        if at_a >= 0.0 {
            out.push(*a);
        }
        if (at_a >= 0.0) == (at_b >= 0.0) {
            continue;
        }
        // Always from the inner end to the outer one: the triangle on the other side of this
        // edge goes along it the other way and has to come to the same point.
        let (from, to, t) =
            if at_a >= 0.0 { (a, b, at_a / (at_a - at_b)) } else { (b, a, at_b / (at_b - at_a)) };
        let channel = |i: usize| {
            let [from, to] = [from, to].map(|c| f32::from(c.color[i]));
            (from + (to - from) * t).round() as u8
        };
        out.push(ClipCorner {
            pos: from.pos.lerp(to.pos, t),
            uv: from.uv.lerp(to.uv, t),
            color: std::array::from_fn(channel),
        });
    }
    out
}

impl Picture {
    pub fn new(size: UVec2) -> Self {
        let count = size.x as usize * size.y as usize;
        Picture { size, pixels: vec![[0.0; 4]; count], depth: vec![f32::INFINITY; count] }
    }

    pub fn size(&self) -> UVec2 {
        self.size
    }

    /// Draws a triangle without perspective.
    pub fn triangle(&mut self, corners: [Corner; 3], surface: &Surface) {
        if !surface.texels.are_there()
            || corners.iter().any(|c| !c.pos.is_finite() || !c.uv.is_finite())
        {
            return;
        }
        let positions = corners.map(|c| c.pos.truncate());
        let Some(coverage) = Coverage::new(positions, self.size, surface.cull_back) else { return };
        let corners = coverage.order.map(|i| corners[i]);
        let colors = corners.map(|c| rgb(c.color));
        coverage.each(|index, weight| {
            let weight = weight.map(|w| w as f32 / coverage.area as f32);
            let mix = |value: [f32; 3]| sum(value, weight);
            let z = mix(corners.map(|c| c.pos.z));
            if self.hides(index, z) {
                return;
            }
            let uv = Vec2::new(mix(corners.map(|c| c.uv.x)), mix(corners.map(|c| c.uv.y)));
            let shade = |i: usize| mix(colors.map(|c| c[i])) / 255.0;
            self.put(index, z, uv, shade, surface);
        });
    }

    /// Draws a triangle as a camera sees it, without the parts that lie before its near plane or
    /// behind its far plane. Returns how many pixels had to be looked at, for callers that must
    /// not go on forever.
    pub fn triangle_in_clip_space(&mut self, corners: [ClipCorner; 3], surface: &Surface) -> u64 {
        if !surface.texels.are_there()
            || corners.iter().any(|c| !c.pos.is_finite() || !c.uv.is_finite())
        {
            return 0;
        }
        let planes: [fn(Vec4) -> f32; 2] = [|p| p.z, |p| p.w - p.z];
        if corners.iter().all(|c| planes.iter().all(|inside| inside(c.pos) >= 0.0)) {
            return self.in_perspective(corners, surface);
        }
        let polygon = planes.iter().fold(corners.to_vec(), |polygon, plane| cut(&polygon, *plane));
        let Some((first, rest)) = polygon.split_first() else { return 0 };
        rest.windows(2).map(|pair| self.in_perspective([*first, pair[0], pair[1]], surface)).sum()
    }

    fn in_perspective(&mut self, corners: [ClipCorner; 3], surface: &Surface) -> u64 {
        // One over the distance.
        let nearness = corners.map(|c| c.pos.w.recip());
        let places: [Vec3; 3] = std::array::from_fn(|i| corners[i].pos.truncate() * nearness[i]);
        if !places.iter().all(|p| p.is_finite()) {
            return 0;
        }
        let positions = places.map(|p| p.truncate());
        let Some(coverage) = Coverage::new(positions, self.size, surface.cull_back) else {
            return 0;
        };
        let depths = coverage.order.map(|i| places[i].z);
        let nearness = coverage.order.map(|i| nearness[i]);
        let corners = coverage.order.map(|i| corners[i]);
        let colors = corners.map(|c| rgb(c.color));
        let white = colors.iter().all(|c| *c == [255.0; 3]);
        coverage.each(|index, weight| {
            let weight = weight.map(|w| w as f32);
            // Depth changes evenly across the picture. Everything else does so on the triangle
            // itself, where a pixel takes up more room the farther away it is: there the near
            // corners count for more.
            let z = sum(depths, weight) / coverage.area as f32;
            if self.hides(index, z) {
                return;
            }
            let total = sum(nearness, weight);
            let weight = [0, 1, 2].map(|i| nearness[i] * weight[i] / total);
            let mix = |value: [f32; 3]| sum(value, weight);
            let uv = Vec2::new(mix(corners.map(|c| c.uv.x)), mix(corners.map(|c| c.uv.y)));
            let shade = |i: usize| if white { 1.0 } else { mix(colors.map(|c| c[i])) / 255.0 };
            self.put(index, z, uv, shade, surface);
        });
        coverage.cost()
    }

    /// Whether what is there already hides something at the depth `z`. A face in the same place
    /// as an earlier one is drawn over it, which is how overlays work.
    fn hides(&self, index: usize, z: f32) -> bool {
        z.is_nan() || z > self.depth[index]
    }

    /// Draws one pixel, unless its texel is left out. `shade` tells the light of a channel.
    fn put(
        &mut self,
        index: usize,
        z: f32,
        uv: Vec2,
        shade: impl Fn(usize) -> f32,
        surface: &Surface,
    ) {
        let Texels { size, rgba } = surface.texels;
        let u = texel_index(uv.x, size.x, surface.clamp_u);
        let v = texel_index(uv.y, size.y, surface.clamp_v);
        let texel = (v * size.x as usize + u) * 4;
        let [r, g, b, a] = [0, 1, 2, 3].map(|i| f32::from(rgba[texel + i]) / 255.0);
        let alpha = match surface.mode {
            Mode::Opaque => 1.0,
            Mode::Clip if a < 0.5 => return,
            Mode::ClipEmpty | Mode::Blend if a == 0.0 => return,
            Mode::Clip | Mode::ClipEmpty => 1.0,
            Mode::Blend => a,
        };
        let rgb = [r, g, b];
        let src: [f32; 3] = std::array::from_fn(|i| rgb[i] * shade(i).clamp(0.0, 1.0));
        let dst = &mut self.pixels[index];
        for i in 0..3 {
            dst[i] = src[i] * alpha + dst[i] * (1.0 - alpha);
        }
        dst[3] = alpha + dst[3] * (1.0 - alpha);
        self.depth[index] = z;
    }

    /// The picture as RGBA bytes, row by row from the top, alpha not multiplied in.
    pub fn into_rgba(self) -> Vec<u8> {
        let mut out = vec![0; self.pixels.len() * 4];
        for (out, [r, g, b, a]) in out.as_chunks_mut::<4>().0.iter_mut().zip(self.pixels) {
            if a > 0.0 {
                let byte = |v: f32| (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                *out = [byte(r / a), byte(g / a), byte(b / a), byte(a)];
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: [u8; 4] = [255; 4];

    fn corner(x: f32, y: f32, z: f32, u: f32, v: f32) -> Corner {
        Corner { pos: Vec3::new(x, y, z), uv: Vec2::new(u, v), color: WHITE }
    }

    /// Two clockwise triangles that cover the square from `min` to `max`.
    fn square(min: f32, max: f32, z: f32) -> [[Corner; 3]; 2] {
        let top_left = corner(min, max, z, 0.0, 0.0);
        let top_right = corner(max, max, z, 1.0, 0.0);
        let bottom_right = corner(max, min, z, 1.0, 1.0);
        let bottom_left = corner(min, min, z, 0.0, 1.0);
        [[top_left, top_right, bottom_right], [top_left, bottom_right, bottom_left]]
    }

    fn surface(texels: Texels, mode: Mode) -> Surface {
        Surface { texels, mode, cull_back: true, clamp_u: false, clamp_v: false }
    }

    fn pixel(rgba: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * size + x) * 4) as usize;
        [rgba[at], rgba[at + 1], rgba[at + 2], rgba[at + 3]]
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const GREY: [u8; 4] = [128, 128, 128, 255];

    #[test]
    fn a_square_shows_its_texture_upright() {
        // Red and green on top, blue and grey below.
        let rgba = [RED, GREEN, BLUE, GREY].concat();
        let texels = Texels { size: UVec2::new(2, 2), rgba: &rgba };
        let mut picture = Picture::new(UVec2::new(8, 8));
        for triangle in square(-1.0, 1.0, 0.0) {
            picture.triangle(triangle, &surface(texels, Mode::Opaque));
        }
        let out = picture.into_rgba();
        for (x, y) in (0..8).flat_map(|y| (0..8).map(move |x| (x, y))) {
            let want = [[RED, GREEN], [BLUE, GREY]][(y / 4) as usize][(x / 4) as usize];
            assert_eq!(pixel(&out, 8, x, y), want, "at {x}, {y}");
        }
    }

    #[test]
    fn neighbours_share_no_pixel_and_leave_none_out() {
        let rgba = [255, 255, 255, 128];
        let texels = Texels { size: UVec2::ONE, rgba: &rgba };
        let mut picture = Picture::new(UVec2::new(9, 7));
        // A slanted quad next to another one, so that edges cross pixel centres.
        let a = corner(-1.0, 1.0, 0.0, 0.0, 0.0);
        let b = corner(0.25, 1.0, 0.0, 0.0, 0.0);
        let c = corner(-0.25, -1.0, 0.0, 0.0, 0.0);
        let d = corner(-1.0, -1.0, 0.0, 0.0, 0.0);
        let e = corner(1.0, 1.0, 0.0, 0.0, 0.0);
        let f = corner(1.0, -1.0, 0.0, 0.0, 0.0);
        for triangle in [[a, b, c], [a, c, d], [b, e, f], [b, f, c]] {
            picture.triangle(triangle, &surface(texels, Mode::Blend));
        }
        let out = picture.into_rgba();
        for (x, y) in (0..7).flat_map(|y| (0..9).map(move |x| (x, y))) {
            assert_eq!(pixel(&out, 9, x, y), [255, 255, 255, 128], "at {x}, {y}");
        }
        // The diagonal of a square runs right through the centres of its pixels.
        let mut picture = Picture::new(UVec2::new(8, 8));
        for triangle in square(-1.0, 1.0, 0.0) {
            picture.triangle(triangle, &surface(texels, Mode::Blend));
        }
        let out = picture.into_rgba();
        for (x, y) in (0..8).flat_map(|y| (0..8).map(move |x| (x, y))) {
            assert_eq!(pixel(&out, 8, x, y), [255, 255, 255, 128], "at {x}, {y}");
        }
    }

    #[test]
    fn the_nearer_face_hides_the_other_in_any_order() {
        let (red, green) = (RED, GREEN);
        let near = surface(Texels { size: UVec2::ONE, rgba: &red }, Mode::Opaque);
        let far = surface(Texels { size: UVec2::ONE, rgba: &green }, Mode::Opaque);
        for near_first in [false, true] {
            let mut picture = Picture::new(UVec2::new(4, 4));
            let mut draw = |z: f32, surface: &Surface| {
                for triangle in square(-1.0, 1.0, z) {
                    picture.triangle(triangle, surface);
                }
            };
            if near_first {
                draw(-0.5, &near);
                draw(0.5, &far);
            } else {
                draw(0.5, &far);
                draw(-0.5, &near);
            }
            assert_eq!(pixel(&picture.into_rgba(), 4, 2, 2), RED);
        }
        // In the same place the later one wins.
        let mut picture = Picture::new(UVec2::new(4, 4));
        for surface in [&near, &far] {
            for triangle in square(-1.0, 1.0, 0.0) {
                picture.triangle(triangle, surface);
            }
        }
        assert_eq!(pixel(&picture.into_rgba(), 4, 2, 2), GREEN);
    }

    #[test]
    fn back_faces_are_left_out_only_when_asked() {
        let red = RED;
        let mut culled = surface(Texels { size: UVec2::ONE, rgba: &red }, Mode::Opaque);
        let [mut triangle, _] = square(-1.0, 1.0, 0.0);
        triangle.swap(1, 2);
        let mut picture = Picture::new(UVec2::new(4, 4));
        picture.triangle(triangle, &culled);
        assert!(picture.into_rgba().iter().all(|&b| b == 0));
        culled.cull_back = false;
        let mut picture = Picture::new(UVec2::new(4, 4));
        picture.triangle(triangle, &culled);
        assert_eq!(pixel(&picture.into_rgba(), 4, 3, 1), RED);
    }

    #[test]
    fn alpha_makes_holes_or_mixes() {
        // Left texel faint, right texel strong.
        let rgba = [[255, 0, 0, 100], [0, 0, 255, 200]].concat();
        let texels = Texels { size: UVec2::new(2, 1), rgba: &rgba };
        let draw = |mode: Mode| {
            let mut picture = Picture::new(UVec2::new(2, 2));
            for triangle in square(-1.0, 1.0, 0.0) {
                picture.triangle(triangle, &surface(texels, mode));
            }
            let out = picture.into_rgba();
            [pixel(&out, 2, 0, 0), pixel(&out, 2, 1, 0)]
        };
        assert_eq!(draw(Mode::Opaque), [RED, BLUE]);
        assert_eq!(draw(Mode::Clip), [[0; 4], BLUE]);
        assert_eq!(draw(Mode::Blend), [[255, 0, 0, 100], [0, 0, 255, 200]]);

        // What comes behind a blended face later is hidden; what was there shows through.
        let green = GREEN;
        let solid = surface(Texels { size: UVec2::ONE, rgba: &green }, Mode::Opaque);
        for solid_first in [false, true] {
            let mut picture = Picture::new(UVec2::new(2, 2));
            let mut draw = |z: f32, surface: &Surface| {
                for triangle in square(-1.0, 1.0, z) {
                    picture.triangle(triangle, surface);
                }
            };
            if solid_first {
                draw(0.5, &solid);
            }
            draw(0.0, &surface(texels, Mode::Blend));
            if !solid_first {
                draw(0.5, &solid);
            }
            let seen = pixel(&picture.into_rgba(), 2, 1, 1);
            // Blue of strength 200 over green, or over nothing.
            assert_eq!(seen, if solid_first { [0, 55, 200, 255] } else { [0, 0, 255, 200] });
        }
    }

    #[test]
    fn colours_shade_and_edges_clamp() {
        let rgba = [[200, 100, 50, 255], [0, 0, 0, 255]].concat();
        let texels = Texels { size: UVec2::new(2, 1), rgba: &rgba };
        let mut clamped = surface(texels, Mode::Opaque);
        clamped.clamp_u = true;
        let mut picture = Picture::new(UVec2::new(4, 1));
        for mut triangle in square(-1.0, 1.0, 0.0) {
            for c in &mut triangle {
                // Twice the texture to the left of its start: the first texel when clamped.
                c.uv.x -= 2.0;
                c.color = [128, 128, 128, 0];
            }
            picture.triangle(triangle, &clamped);
        }
        let out = picture.into_rgba();
        assert_eq!(pixel(&out, 4, 0, 0), [100, 50, 25, 255]);
        assert_eq!(pixel(&out, 4, 3, 0), [100, 50, 25, 255]);
    }

    #[test]
    fn bad_input_draws_nothing() {
        let red = RED;
        let texels = Texels { size: UVec2::ONE, rgba: &red };
        let mut picture = Picture::new(UVec2::new(4, 4));
        let [mut triangle, _] = square(-1.0, 1.0, 0.0);
        triangle[0].pos.x = f32::NAN;
        picture.triangle(triangle, &surface(texels, Mode::Opaque));
        // Fewer bytes than the size says.
        let short = Texels { size: UVec2::new(2, 2), rgba: &red };
        let [triangle, _] = square(-1.0, 1.0, 0.0);
        picture.triangle(triangle, &surface(short, Mode::Opaque));
        assert!(picture.into_rgba().iter().all(|&b| b == 0));
        // Huge: whatever it covers is drawn, and nothing overflows.
        let mut picture = Picture::new(UVec2::new(4, 4));
        let mut huge = triangle;
        huge[1].pos.x = 1e30;
        huge[2].pos.y = -1e30;
        picture.triangle(huge, &surface(texels, Mode::Opaque));
        let out = picture.into_rgba();
        assert_eq!(pixel(&out, 4, 2, 1), RED);
        // All of it far away.
        let mut picture = Picture::new(UVec2::new(4, 4));
        let away = triangle.map(|mut c| {
            c.pos.x += 1e30;
            c
        });
        picture.triangle(away, &surface(texels, Mode::Opaque));
        assert!(picture.into_rgba().iter().all(|&b| b == 0));
        // An empty picture is fine too.
        let mut none = Picture::new(UVec2::ZERO);
        none.triangle(triangle, &surface(texels, Mode::Opaque));
        assert!(none.into_rgba().is_empty());
    }
    /// Two triangles that show the square from `at(0, 0)`, the left top of the texture, to
    /// `at(1, 1)`.
    fn seen(at: impl Fn(f32, f32) -> Vec4) -> [[ClipCorner; 3]; 2] {
        let corner = |u, v| ClipCorner { pos: at(u, v), uv: Vec2::new(u, v), color: WHITE };
        let [a, b, c, d] = [corner(0.0, 0.0), corner(1.0, 0.0), corner(1.0, 1.0), corner(0.0, 1.0)];
        [[a, b, c], [a, c, d]]
    }

    #[test]
    fn far_parts_of_a_face_look_smaller() {
        // A wall that fills the picture: its left edge is at a distance of 1, its right one of 3.
        let wall = seen(|u, v| {
            let w = 1.0 + 2.0 * u;
            Vec4::new((2.0 * u - 1.0) * w, (1.0 - 2.0 * v) * w, 0.5 * w, w)
        });
        let rgba = [RED, GREEN].concat();
        let texels = Texels { size: UVec2::new(2, 1), rgba: &rgba };
        let mut picture = Picture::new(UVec2::new(16, 4));
        let looked_at: u64 = wall
            .map(|triangle| {
                picture.triangle_in_clip_space(triangle, &surface(texels, Mode::Opaque))
            })
            .iter()
            .sum();
        assert_eq!(looked_at, 2 * 16 * 4);
        let out = picture.into_rgba();
        for (x, y) in (0..4).flat_map(|y| (0..16).map(move |x| (x, y))) {
            // The middle of the wall is at a distance of 2, three quarters to the right.
            assert_eq!(pixel(&out, 16, x, y), if x < 12 { RED } else { GREEN }, "at {x}, {y}");
        }
    }

    #[test]
    fn the_camera_sees_from_its_near_plane_to_its_far_plane() {
        // A floor one unit below the camera, from one unit behind it to three in front. The
        // texture has a row for every unit, the farthest at the top.
        let (near, far) = (1.0, 3.0);
        let floor = |far: f32| {
            seen(move |u, v| {
                let distance = 3.0 - 4.0 * v;
                let depth = far / (far - near) * (distance - near);
                Vec4::new((2.0 * u - 1.0) * 9.0, -1.0, depth, distance)
            })
        };
        let rgba = [GREEN, RED, BLUE, GREY].concat();
        let texels = Texels { size: UVec2::new(1, 4), rgba: &rgba };
        let draw = |far: f32| {
            let mut picture = Picture::new(UVec2::new(1, 12));
            for triangle in floor(far) {
                picture.triangle_in_clip_space(triangle, &surface(texels, Mode::Opaque));
            }
            let out = picture.into_rgba();
            std::array::from_fn::<_, 12, _>(|y| pixel(&out, 1, 0, y as u32))
        };
        // At a distance of 3 the floor is a third of the way down from the middle, at 2 it is
        // half way down, at 1 it leaves the picture. Nothing of it is seen upside down above.
        let none = [0; 4];
        let mut want = [none; 12];
        want[8] = GREEN;
        want[9..].fill(RED);
        assert_eq!(draw(far), want);
        want[8] = none;
        assert_eq!(draw(2.0), want);
    }

    #[test]
    fn only_empty_texels_are_left_out() {
        let rgba = [[255, 0, 0, 0], [0, 255, 0, 1], [0, 0, 255, 255]].concat();
        let texels = Texels { size: UVec2::new(3, 1), rgba: &rgba };
        let mut picture = Picture::new(UVec2::new(3, 1));
        for triangle in square(-1.0, 1.0, 0.0) {
            picture.triangle(triangle, &surface(texels, Mode::ClipEmpty));
        }
        // What is behind a hole shows even if it comes later, what is behind the rest does not.
        for triangle in square(-1.0, 1.0, 0.5) {
            let grey = GREY;
            let texels = Texels { size: UVec2::ONE, rgba: &grey };
            picture.triangle(triangle, &surface(texels, Mode::ClipEmpty));
        }
        let out = picture.into_rgba();
        assert_eq!([0, 1, 2].map(|x| pixel(&out, 3, x, 0)), [GREY, GREEN, BLUE]);
    }

    #[test]
    fn what_a_camera_sees_is_shaded_and_culled_like_the_rest() {
        let rgba = [200, 100, 50, 255];
        let texels = Texels { size: UVec2::ONE, rgba: &rgba };
        let mut faces = surface(texels, Mode::Opaque);
        let wall = seen(|u, v| Vec4::new(4.0 * u - 2.0, 2.0 - 4.0 * v, 1.0, 2.0));
        let draw = |faces: &Surface, order: [usize; 3]| {
            let mut picture = Picture::new(UVec2::new(4, 4));
            for triangle in wall {
                let half = triangle.map(|c| ClipCorner { color: [128, 128, 128, 0], ..c });
                picture.triangle_in_clip_space(order.map(|i| half[i]), faces);
            }
            pixel(&picture.into_rgba(), 4, 3, 1)
        };
        assert_eq!(draw(&faces, [0, 1, 2]), [100, 50, 25, 255]);
        assert_eq!(draw(&faces, [0, 2, 1]), [0; 4]);
        faces.cull_back = false;
        assert_eq!(draw(&faces, [0, 2, 1]), [100, 50, 25, 255]);
    }

    #[test]
    fn bad_corners_in_clip_space_draw_nothing() {
        let red = RED;
        let faces = surface(Texels { size: UVec2::ONE, rgba: &red }, Mode::Opaque);
        let mut picture = Picture::new(UVec2::new(4, 4));
        let [good, _] = seen(|u, v| Vec4::new(2.0 * u - 1.0, 1.0 - 2.0 * v, 0.5, 1.0));
        for bad in [f32::NAN, f32::INFINITY] {
            for i in 0..4 {
                let mut corners = good;
                corners[1].pos[i] = bad;
                assert_eq!(picture.triangle_in_clip_space(corners, &faces), 0);
            }
        }
        // Right where the camera is, and all of it behind the camera.
        for w in [0.0, -1.0] {
            let corners = good.map(|c| ClipCorner { pos: c.pos.with_w(w).with_z(w), ..c });
            assert_eq!(picture.triangle_in_clip_space(corners, &faces), 0);
        }
        assert!(picture.into_rgba().iter().all(|&b| b == 0));
    }
}
