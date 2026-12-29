//! A graphics card for the tests: draws a frame the way the backend is asked to.
use super::{Batch, Frame2d, GlyphAtlas, Step, Texture2d, Vertex2d};
use glam::{DVec2, UVec2};
use std::hash::Hash;

pub type Pixel = [f64; 4];

pub struct Image {
    pub size: UVec2,
    pub texels: Vec<[u8; 4]>,
}

impl Image {
    fn texel(&self, x: i64, y: i64) -> Pixel {
        let (w, h) = (i64::from(self.size.x), i64::from(self.size.y));
        let i = y.rem_euclid(h) * w + x.rem_euclid(w);
        self.texels[i as usize].map(|c| f64::from(c) / 255.0)
    }

    fn sample(&self, uv: DVec2, linear: bool) -> Pixel {
        let p = uv * self.size.as_dvec2();
        if !linear {
            return self.texel(p.x.floor() as i64, p.y.floor() as i64);
        }
        let p = p - 0.5;
        let (f, x, y) = (p - p.floor(), p.x.floor() as i64, p.y.floor() as i64);
        let [a, b, c, d] = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(i, j)| self.texel(x + i, y + j));
        std::array::from_fn(|i| {
            let (top, bottom) = (a[i] + (b[i] - a[i]) * f.x, c[i] + (d[i] - c[i]) * f.x);
            top + (bottom - top) * f.y
        })
    }
}

/// What is drawn to. Starts out transparent black.
pub struct Picture {
    pub size: UVec2,
    pixels: Vec<Pixel>,
}

impl Picture {
    pub fn new(size: UVec2) -> Self {
        Picture { size, pixels: vec![[0.0; 4]; (size.x * size.y) as usize] }
    }

    pub fn at(&self, x: u32, y: u32) -> Pixel {
        self.pixels[(y * self.size.x + x) as usize]
    }

    /// Rounded to bytes, as a screen shows it.
    pub fn rgb(&self, x: u32, y: u32) -> [u8; 3] {
        let [r, g, b, _] = self.at(x, y).map(|c| (c * 255.0).round() as u8);
        [r, g, b]
    }

    pub fn blend(&mut self, x: u32, y: u32, src: Pixel) {
        let dst = &mut self.pixels[(y * self.size.x + x) as usize];
        *dst = std::array::from_fn(|i| src[i] * src[3] + dst[i] * (1.0 - src[3]));
    }
}

/// Twice the area of the triangle; positive when it goes clockwise on the screen.
fn area(a: DVec2, b: DVec2, c: DVec2) -> f64 {
    (b - a).perp_dot(c - a)
}

/// Whether the edge from `a` to `b` owns the pixels right on it, in a clockwise triangle: those
/// at the top and on the left do, so that neighbours never draw a pixel twice.
fn owns(a: DVec2, b: DVec2) -> bool {
    (a.y == b.y && b.x > a.x) || b.y < a.y
}

#[derive(Default)]
pub struct Gpu {
    /// By texture id.
    pub images: Vec<Image>,
    pub glyphs: Vec<Image>,
}

impl Gpu {
    /// Copies the dirty parts of the pages and nothing else.
    pub fn upload<K: Copy + Eq + Hash>(&mut self, atlas: &mut GlyphAtlas<K>) {
        self.glyphs.truncate(atlas.pages().len());
        for (i, page) in atlas.pages().iter().enumerate() {
            let size = page.size();
            if i == self.glyphs.len() {
                // Rubbish, to see what was forgotten.
                let texels = vec![[255, 0, 255, 200]; (size.x * size.y) as usize];
                self.glyphs.push(Image { size, texels });
            }
            let Some([x, y, w, h]) = page.dirty() else { continue };
            assert!(w > 0 && h > 0 && x + w <= size.x && y + h <= size.y);
            for row in y..y + h {
                let range = (row * size.x + x) as usize..(row * size.x + x + w) as usize;
                let from = &page.pixels()[range.start * 4..range.end * 4];
                self.glyphs[i].texels[range].copy_from_slice(bytemuck::cast_slice(from));
            }
        }
        atlas.mark_uploaded();
    }

    /// Draws all batches. The 3D things are left out.
    pub fn draw(&self, frame: &Frame2d, target: UVec2) -> Picture {
        let mut picture = Picture::new(target);
        for step in &frame.steps {
            let Step::Batch(batch) = step else { continue };
            let indices = &frame.indices[batch.indices.start as usize..batch.indices.end as usize];
            for triangle in indices.as_chunks::<3>().0 {
                let corners = triangle.map(|i| frame.vertices[i as usize]);
                self.triangle(&mut picture, batch, corners);
            }
        }
        picture
    }

    fn triangle(&self, picture: &mut Picture, batch: &Batch, mut v: [Vertex2d; 3]) {
        let position = |v: &Vertex2d| glam::Vec2::from(v.pos).as_dvec2();
        if area(position(&v[0]), position(&v[1]), position(&v[2])) < 0.0 {
            v.swap(1, 2);
        }
        let [a, b, c] = [0, 1, 2].map(|i| position(&v[i]));
        let whole = area(a, b, c);
        if whole == 0.0 {
            return;
        }
        let (mut min, mut max) = (UVec2::ZERO, picture.size);
        if let Some([x, y, w, h]) = batch.clip {
            assert!(w > 0 && h > 0 && x + w <= max.x && y + h <= max.y, "bad scissor rectangle");
            (min, max) = (UVec2::new(x, y), UVec2::new(x + w, y + h));
        }
        let min = min.max(a.min(b).min(c).floor().as_uvec2());
        let max = max.min(a.max(b).max(c).ceil().as_uvec2());
        for (x, y) in (min.y..max.y).flat_map(|y| (min.x..max.x).map(move |x| (x, y))) {
            let p = DVec2::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
            let edges = [(b, c), (c, a), (a, b)];
            let weights = edges.map(|(from, to)| area(from, to, p));
            let inside =
                |i: usize| weights[i] > 0.0 || (weights[i] == 0.0 && owns(edges[i].0, edges[i].1));
            if !(0..3).all(inside) {
                continue;
            }
            let mix = |value: &dyn Fn(&Vertex2d) -> f64| -> f64 {
                (0..3).map(|i| value(&v[i]) * weights[i] / whole).sum()
            };
            let uv = DVec2::new(mix(&|v| v.uv[0].into()), mix(&|v| v.uv[1].into()));
            let texel = match batch.texture {
                Texture2d::White => [1.0; 4],
                Texture2d::Image(id) => self.images[id as usize].sample(uv, batch.linear),
                Texture2d::Glyphs(page) => self.glyphs[page as usize].sample(uv, batch.linear),
            };
            let src = std::array::from_fn(|i| texel[i] * mix(&|v| f64::from(v.color[i]) / 255.0));
            picture.blend(x, y, src);
        }
    }
}
