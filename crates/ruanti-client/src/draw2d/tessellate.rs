//! Draw commands to quads.
use super::atlas::{GlyphAtlas, KeyMap, Slot, WHITE};
use super::{
    Batch, Frame2d, GlyphSource, ItemLayer, Special, Step, Texture2d, TextureInfo, Textures2d,
    Vertex2d,
};
use glam::{I64Vec2, IVec2, UVec2, Vec2};
use ruanti_types::{Color, DrawCmd, FontStyle, Rect};
use std::collections::HashMap;
use std::hash::Hash;

/// Luanti's shader for 2D drawing moves everything right and down by this many pixels. That is
/// too little to change which pixels a rectangle covers, but what varies from pixel to pixel
/// is taken at another point: the texel a scaled image shows, the colour of a gradient.
const SHIFT: f32 = 0.375;

/// Texels that scaled images are moved by as well. The place where a pixel looks is often right
/// between two texels, for example in the seventh pixel when 16 texels are drawn on 98 pixels.
/// Rounding errors would pick one of them, and not the same in both triangles of the quad.
const NUDGE: f64 = 1.0 / 1024.0;

/// Longest line that is drawn, in characters. Luanti's index buffer has room for as many glyphs.
const MAX_LINE: usize = 16384;

/// Frames a line that is not drawn any more is remembered for.
const KEEP: u32 = 64;

/// A letter that every text font has, and one that only the fallback font has. Fonts are
/// replaced while the game runs, whenever a better one has arrived. These come out differently
/// then, which tells that the remembered lines are out of date.
const PROBE: &str = "a\u{4e00}";

/// A rectangle in whole pixels; `max` is outside. An inverted one is empty.
#[derive(Clone, Copy, Debug)]
struct Area {
    min: IVec2,
    max: IVec2,
}

/// The nearest pixel edge.
fn whole(p: Vec2) -> IVec2 {
    (p + 0.5).floor().as_ivec2()
}

impl Area {
    const EMPTY: Area = Area { min: IVec2::ZERO, max: IVec2::ZERO };

    /// `None` when a coordinate is not a number.
    fn new(r: Rect) -> Option<Area> {
        let valid = !r.min.is_nan() && !r.max.is_nan();
        valid.then(|| Area { min: whole(r.min), max: whole(r.max) })
    }

    fn cut(self, to: Area) -> Area {
        Area { min: self.min.max(to.min), max: self.max.min(to.max) }
    }

    fn is_empty(self) -> bool {
        self.max.cmple(self.min).any()
    }

    fn contains(self, p: IVec2) -> bool {
        p.cmpge(self.min).all() && p.cmplt(self.max).all()
    }

    /// As a scissor rectangle. Only for what is inside the picture.
    fn scissor(self) -> [u32; 4] {
        let (at, size) = (self.min.as_uvec2(), (self.max - self.min).as_uvec2());
        [at.x, at.y, size.x, size.y]
    }
}

/// Texture coordinates at the pixel edges `at` of an image that puts the texels `src` on the
/// pixels `dest`, along one axis.
fn texture_coords(dest: [i32; 2], src: [f32; 2], size: u32, at: [i32; 2]) -> [f32; 2] {
    let [d0, d1] = dest.map(f64::from);
    let [s0, s1] = src.map(f64::from);
    let scale = (s1 - s0) / (d1 - d0);
    // Unscaled, each pixel has a texel of its own, and its middle is the safest place to look.
    let start = if scale.abs() == 1.0 { s0 } else { s0 - f64::from(SHIFT) * scale + NUDGE };
    at.map(|p| ((start + (f64::from(p) - d0) * scale) / f64::from(size)) as f32)
}

/// One axis of a nine-slice image: pixels and texels of the parts before, in and after the
/// middle. A middle that ends below zero ends that far from the end of the source.
fn slices(dest: [i32; 2], src: [f32; 2], middle: [i32; 2]) -> [([i32; 2], [f32; 2]); 3] {
    let length = (src[1] - src[0]) as i32;
    let end = if middle[1] < 0 { middle[1].saturating_add(length) } else { middle[1] };
    let (before, after) = (middle[0], length.saturating_sub(end));
    let d = [dest[0].saturating_add(before), dest[1].saturating_sub(after)];
    let s = [src[0] + before as f32, src[1] - after as f32];
    [([dest[0], d[0]], [src[0], s[0]]), (d, s), ([d[1], dest[1]], [s[1], src[1]])]
}

/// The texture that will do for both, if there is one. Fills only need something white, and
/// every page of glyphs has that where fills look for it.
fn common(a: Texture2d, b: Texture2d) -> Option<Texture2d> {
    match (a, b) {
        _ if a == b => Some(a),
        (Texture2d::White, Texture2d::Glyphs(_)) => Some(b),
        (Texture2d::Glyphs(_), Texture2d::White) => Some(a),
        _ => None,
    }
}

fn shorten(text: &str) -> &str {
    if text.len() <= MAX_LINE {
        return text;
    }
    text.char_indices().nth(MAX_LINE).map_or(text, |(end, _)| &text[..end])
}

/// The output, and which part of the picture can be drawn to.
struct Canvas<'a> {
    out: &'a mut Frame2d,
    target: Area,
    clip: Option<Area>,
    /// What the clip rectangle leaves of the target.
    visible: Area,
}

impl<'a> Canvas<'a> {
    fn new(target: UVec2, out: &'a mut Frame2d) -> Self {
        let size = target.min(UVec2::splat(i32::MAX as u32)).as_ivec2();
        let target = Area { min: IVec2::ZERO, max: size };
        Canvas { out, target, clip: None, visible: target }
    }

    fn set_clip(&mut self, clip: Option<Rect>) {
        // Nonsense hides everything, as an empty rectangle does.
        self.clip = clip.map(|r| Area::new(r).unwrap_or(Area::EMPTY));
        self.visible = self.clip.map_or(self.target, |c| c.cut(self.target));
    }

    fn shows(&self, area: Area) -> bool {
        !area.cut(self.visible).is_empty()
    }

    /// The page that the last batch uses.
    fn page(&self) -> Option<u32> {
        match self.out.steps.last() {
            Some(Step::Batch(Batch { texture: Texture2d::Glyphs(page), .. })) => Some(*page),
            _ => None,
        }
    }

    /// Adds a quad, in the batch before it if that is possible. The corners go around from the
    /// top-left. The diagonal starts there, as in Luanti, which shows in gradients.
    fn push(
        &mut self,
        texture: Texture2d,
        linear: bool,
        clip: Option<[u32; 4]>,
        corners: [Vertex2d; 4],
    ) {
        let first = self.out.vertices.len() as u32;
        let start = self.out.indices.len() as u32;
        self.out.vertices.extend_from_slice(&corners);
        self.out.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3].map(|i| first + i));
        if let Some(Step::Batch(last)) = self.out.steps.last_mut()
            && (last.linear, last.clip) == (linear, clip)
            && let Some(common) = common(last.texture, texture)
        {
            last.texture = common;
            last.indices.end = start + 6;
        } else {
            let indices = start..start + 6;
            self.out.steps.push(Step::Batch(Batch { texture, linear, clip, indices }));
        }
    }

    /// Adds an upright quad in one colour. `uv` belongs to the corners of `area`.
    fn quad(&mut self, texture: Texture2d, area: Area, uv: [[f32; 2]; 2], color: [u8; 4]) {
        let (min, max) = (area.min.as_vec2(), area.max.as_vec2());
        let [[u0, v0], [u1, v1]] = uv;
        let corners = [
            Vertex2d { pos: [min.x, min.y], uv: [u0, v0], color },
            Vertex2d { pos: [max.x, min.y], uv: [u1, v0], color },
            Vertex2d { pos: [max.x, max.y], uv: [u1, v1], color },
            Vertex2d { pos: [min.x, max.y], uv: [u0, v1], color },
        ];
        self.push(texture, false, None, corners);
    }

    /// Colours are top-left, top-right, bottom-left, bottom-right.
    fn fill(&mut self, area: Area, colors: &[Color; 4]) {
        if colors.iter().all(|c| c.a() == 0) || !self.shows(area) {
            return;
        }
        let uv = [WHITE; 2];
        if colors.iter().all(|c| *c == colors[0]) {
            self.quad(Texture2d::White, area.cut(self.visible), [uv; 2], colors[0].rgba());
            return;
        }
        // Luanti clips the rectangle before it puts the colours in the corners, so a clipped
        // gradient is squeezed instead of cut off. The edge of the screen does cut it off.
        let area = self.clip.map_or(area, |c| area.cut(c));
        let (min, max) = (area.min.as_vec2() + SHIFT, area.max.as_vec2() + SHIFT);
        let [top_left, top_right, bottom_left, bottom_right] = colors.map(Color::rgba);
        let corners = [
            Vertex2d { pos: [min.x, min.y], uv, color: top_left },
            Vertex2d { pos: [max.x, min.y], uv, color: top_right },
            Vertex2d { pos: [max.x, max.y], uv, color: bottom_right },
            Vertex2d { pos: [min.x, max.y], uv, color: bottom_left },
        ];
        self.push(Texture2d::White, false, None, corners);
    }

    /// Stretches the part `src` of a texture over `dest`.
    fn image(&mut self, texture: TextureInfo, dest: Area, src: Rect, tint: Color) {
        let shown = dest.cut(self.visible);
        if shown.is_empty() {
            return;
        }
        let axis = |i: usize| {
            let (src, at) = ([src.min[i], src.max[i]], [shown.min[i], shown.max[i]]);
            texture_coords([dest.min[i], dest.max[i]], src, texture.size[i], at)
        };
        let ([u0, u1], [v0, v1]) = (axis(0), axis(1));
        if [u0, u1, v0, v1].iter().all(|c| c.is_finite()) {
            let uv = [[u0, v0], [u1, v1]];
            self.quad(Texture2d::Image(texture.id), shown, uv, tint.rgba());
        }
    }

    /// Luanti's `draw2DImage9Slice`: the corners keep their size, the rest is stretched.
    fn nine_slice(
        &mut self,
        texture: TextureInfo,
        dest: Area,
        src: Rect,
        middle: Area,
        tint: Color,
    ) {
        let axis = |i: usize| {
            let (src, middle) = ([src.min[i], src.max[i]], [middle.min[i], middle.max[i]]);
            slices([dest.min[i], dest.max[i]], src, middle)
        };
        let columns = axis(0);
        for (y, v) in axis(1) {
            for (x, u) in columns {
                let dest = Area { min: IVec2::new(x[0], y[0]), max: IVec2::new(x[1], y[1]) };
                let src = Rect::new(Vec2::new(u[0], v[0]), Vec2::new(u[1], v[1]));
                self.image(texture, dest, src, tint);
            }
        }
    }

    /// Luanti's `Hud::drawCompassRotate`. The image is turned while it is still a square, by
    /// `degrees` counter-clockwise around its centre, and then stretched over `dest`. What
    /// reaches out of `dest` is cut off.
    fn rotated(&mut self, texture: TextureInfo, dest: Area, src: Rect, tint: Color, degrees: f32) {
        let shown = dest.cut(self.visible);
        let (min, max) = (src.min / texture.size.as_vec2(), src.max / texture.size.as_vec2());
        if shown.is_empty() || !min.is_finite() || !max.is_finite() {
            return;
        }
        let (d0, d1) = (dest.min.as_vec2(), dest.max.as_vec2());
        let (center, half) = ((d0 + d1) * 0.5, (d1 - d0) * 0.5);
        let (sin, cos) = degrees.to_radians().sin_cos();
        let color = tint.rgba();
        // `x` and `y` are -1 or 1, Y down.
        let corner = |x: f32, y: f32, u: f32, v: f32| {
            let turned = Vec2::new(x * cos + y * sin, y * cos - x * sin);
            Vertex2d { pos: (center + turned * half).to_array(), uv: [u, v], color }
        };
        let corners = [
            corner(-1.0, -1.0, min.x, min.y),
            corner(1.0, -1.0, max.x, min.y),
            corner(1.0, 1.0, max.x, max.y),
            corner(-1.0, 1.0, min.x, max.y),
        ];
        self.push(Texture2d::Image(texture.id), true, Some(shown.scissor()), corners);
    }

    /// Draws a glyph at one texel per pixel.
    fn glyph(&mut self, slot: &Slot, pen: IVec2, color: [u8; 4]) {
        let min = pen.saturating_add(slot.offset);
        let shown = Area { min, max: min.saturating_add(slot.size) }.cut(self.visible);
        if !shown.is_empty() {
            let uv = [shown.min, shown.max].map(|p| slot.uv(p - min));
            self.quad(Texture2d::Glyphs(slot.page), shown, uv, color);
        }
    }

    /// Adds something for the 3D renderer, if any of it shows.
    fn special(&mut self, rect: Rect, make: impl FnOnce(Option<[u32; 4]>) -> Special) {
        if Area::new(rect).is_some_and(|r| self.shows(r)) {
            let clip = self.clip.map(|_| self.visible.scissor());
            self.out.steps.push(Step::Special(make(clip)));
        }
    }
}

/// A line of text as laid out: glyphs and pen positions.
struct Line<K> {
    glyphs: Box<[(K, IVec2)]>,
    /// The last frame it was drawn in.
    used: u32,
}

/// Lines in one font. Laying out takes much longer than drawing, most text stays the same from
/// frame to frame, and text with a shadow comes twice in every one.
struct Lines<K> {
    lines: HashMap<Box<str>, Line<K>>,
    /// What [`PROBE`] looked like in frame `probed`.
    probe: Vec<(K, IVec2)>,
    probed: u32,
}

impl<K> Default for Lines<K> {
    fn default() -> Self {
        Lines { lines: HashMap::new(), probe: Vec::new(), probed: 0 }
    }
}

/// Turns draw lists into vertices. Remembers glyphs and lines of text from frame to frame.
pub struct Tessellator<K> {
    /// The glyphs drawn so far. The backend uploads its pages.
    pub atlas: GlyphAtlas<K>,
    fonts: KeyMap<(u32, FontStyle), Lines<K>>,
    frame: u32,
    laid_out: Vec<(K, IVec2)>,
    /// Glyphs of the current line that are on other pages than its first.
    other_pages: Vec<(Slot, IVec2)>,
}

impl<K: Copy + Eq + Hash> Default for Tessellator<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Copy + Eq + Hash> Tessellator<K> {
    pub fn new() -> Self {
        Tessellator {
            atlas: GlyphAtlas::new(),
            fonts: KeyMap::default(),
            frame: 0,
            laid_out: Vec::new(),
            other_pages: Vec::new(),
        }
    }

    /// Appends `list` to `out`, in order (later commands are drawn on top). Consecutive
    /// commands with the same texture, filter and clip share a batch. `target` is the size of
    /// the picture in pixels. No clip rectangle is set at first. An empty `out` starts a new
    /// frame.
    pub fn tessellate<G: GlyphSource<Key = K>>(
        &mut self,
        list: &[DrawCmd],
        target: UVec2,
        textures: &mut dyn Textures2d,
        glyphs: &mut G,
        out: &mut Frame2d,
    ) {
        if out.steps.is_empty() {
            self.next_frame();
        }
        fn find(
            textures: &mut dyn Textures2d,
            name: &str,
            src: Option<Rect>,
        ) -> Option<(TextureInfo, Rect)> {
            let texture = textures.texture(name).filter(|t| t.size.min_element() > 0)?;
            Some((texture, src.unwrap_or(Rect::new(Vec2::ZERO, texture.size.as_vec2()))))
        }
        let mut canvas = Canvas::new(target, out);
        for cmd in list {
            match cmd {
                DrawCmd::Clip(clip) => canvas.set_clip(*clip),
                DrawCmd::Fill { rect, colors } => {
                    if let Some(area) = Area::new(*rect) {
                        canvas.fill(area, colors);
                    }
                }
                DrawCmd::Image { texture, rect, src, tint, rotation } => {
                    if let Some(dest) = Area::new(*rect)
                        && tint.a() != 0
                        && canvas.shows(dest)
                        && let Some((texture, src)) = find(textures, texture, *src)
                    {
                        if *rotation == 0.0 || !rotation.is_finite() {
                            canvas.image(texture, dest, src, *tint);
                        } else {
                            canvas.rotated(texture, dest, src, *tint, *rotation);
                        }
                    }
                }
                DrawCmd::NineSlice { texture, rect, src, middle, tint } => {
                    // Corners that are larger than the rectangle reach out of it, so it does
                    // not tell yet whether anything shows.
                    if let (Some(dest), Some(middle)) = (Area::new(*rect), Area::new(*middle))
                        && tint.a() != 0
                        && let Some((texture, src)) = find(textures, texture, *src)
                    {
                        canvas.nine_slice(texture, dest, src, middle, *tint);
                    }
                }
                DrawCmd::Text { text, pos, size, font, color } => {
                    self.text(&mut canvas, glyphs, text, *pos, (*size, *font), *color);
                }
                DrawCmd::Item { stack, rect, rotation } => {
                    let Some(dest) = Area::new(*rect).filter(|dest| canvas.shows(*dest)) else {
                        continue;
                    };
                    // Odd rectangles can be wider than an `i32` holds.
                    let extent = dest.max.as_i64vec2() - dest.min.as_i64vec2();
                    let most = I64Vec2::splat(i64::from(u32::MAX));
                    let size = extent.clamp(I64Vec2::ZERO, most).as_uvec2();
                    let Some(picture) = textures.item(stack, size) else {
                        canvas.special(*rect, |clip| Special::Item {
                            stack: stack.clone(),
                            rect: *rect,
                            rotation: *rotation,
                            clip,
                        });
                        continue;
                    };
                    for layer in picture.layers.into_iter().flatten() {
                        match layer {
                            ItemLayer::Image { texture, tint } => {
                                if tint.a() != 0
                                    && let Some((texture, src)) = find(textures, &texture, None)
                                {
                                    canvas.image(texture, dest, src, tint);
                                }
                            }
                            ItemLayer::Part { texture, src } => {
                                canvas.image(texture, dest, src, Color::WHITE);
                            }
                        }
                    }
                }
                DrawCmd::Model { mesh, textures, rect, rotation, frame } => {
                    canvas.special(*rect, |clip| Special::Model {
                        mesh: mesh.clone(),
                        textures: textures.clone(),
                        rect: *rect,
                        rotation: *rotation,
                        frame: *frame,
                        clip,
                    });
                }
                DrawCmd::Minimap { rect } => {
                    canvas.special(*rect, |clip| Special::Minimap { rect: *rect, clip });
                }
            }
        }
    }

    /// Number of lines of text that are remembered.
    #[cfg(test)]
    pub(super) fn remembered(&self) -> usize {
        self.fonts.values().map(|f| f.lines.len()).sum()
    }

    fn next_frame(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        self.atlas.next_frame();
        if self.frame.is_multiple_of(KEEP) {
            let frame = self.frame;
            self.fonts.retain(|_, font| {
                font.lines.retain(|_, line| frame.wrapping_sub(line.used) <= KEEP);
                !font.lines.is_empty()
            });
        }
    }

    fn text<G: GlyphSource<Key = K>>(
        &mut self,
        canvas: &mut Canvas,
        glyphs: &mut G,
        text: &str,
        pos: Vec2,
        (size, style): (f32, FontStyle),
        color: Color,
    ) {
        if text.is_empty() || color.a() == 0 || pos.is_nan() || size.is_nan() {
            return;
        }
        // Glyphs that are far away are not even looked up. Bitmaps start near the pen, and
        // hardly any is wider than this.
        let reach = IVec2::splat((size.max(4.0) * 4.0) as i32);
        let near = Area {
            min: canvas.visible.min.saturating_sub(reach),
            max: canvas.visible.max.saturating_add(reach),
        };
        let start = whole(pos);
        // Lines go to the right, so from the left this one may still get there.
        let closest = IVec2::new(start.x.max(near.min.x), start.y);
        if canvas.visible.is_empty() || !near.contains(closest) {
            return;
        }
        let text = shorten(text);

        let font = self.fonts.entry((size.to_bits(), style)).or_default();
        if font.probed != self.frame {
            font.probed = self.frame;
            self.laid_out.clear();
            glyphs.layout(PROBE, size, style, &mut self.laid_out);
            if font.probe != self.laid_out {
                font.probe.clone_from(&self.laid_out);
                font.lines.clear();
            }
        }
        let line = match font.lines.get_mut(text) {
            Some(line) => line,
            None => {
                self.laid_out.clear();
                glyphs.layout(text, size, style, &mut self.laid_out);
                let line = Line { glyphs: self.laid_out.as_slice().into(), used: 0 };
                font.lines.entry(text.into()).or_insert(line)
            }
        };
        line.used = self.frame;

        let color = color.rgba();
        // Glyphs of one line do not depend on their order. Going page by page saves changing
        // the texture back and forth.
        let mut page = canvas.page();
        for (key, pen) in &line.glyphs {
            let pen = start.saturating_add(*pen);
            if near.contains(pen)
                && let Some(slot) = self.atlas.slot(*key, || glyphs.rasterize(*key))
            {
                if *page.get_or_insert(slot.page) == slot.page {
                    canvas.glyph(&slot, pen, color);
                } else {
                    self.other_pages.push((slot, pen));
                }
            }
        }
        self.other_pages.sort_unstable_by_key(|(slot, _)| slot.page);
        for (slot, pen) in self.other_pages.drain(..) {
            canvas.glyph(&slot, pen, color);
        }
    }
}
