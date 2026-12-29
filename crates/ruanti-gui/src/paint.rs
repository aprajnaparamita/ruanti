//! Emits draw commands for widgets, taking care of clipping.
use crate::font::{Font, Fonts};
use crate::geom::IRect;
use crate::skin::Skin;
use crate::text::EnrichedString;
use ruanti_types::{Color, DrawCmd, DrawList, IVec2, ItemDefs, ItemRotation, ItemStack, UVec2};

/// Where texture sizes come from.
pub trait TextureSizes {
    /// Size in pixels of a texture string, or `None` when it is not loaded.
    fn texture_size(&self, texture: &str) -> Option<UVec2>;

    /// Whether a file of this name exists, for pictures that only replace a built-in
    /// look when somebody supplies them. Override it when `texture_size` answers for
    /// missing files too, as it does with a stand-in picture.
    fn is_known(&self, file: &str) -> bool {
        self.texture_size(file).is_some()
    }
}

/// What widgets need from around them.
#[derive(Clone, Copy)]
pub struct Env<'a> {
    pub fonts: &'a Fonts,
    pub textures: &'a dyn TextureSizes,
    pub items: &'a ItemDefs,
    pub skin: Skin,
    /// Milliseconds since any fixed point.
    pub now: u64,
}

pub struct Painter<'a> {
    pub env: Env<'a>,
    out: &'a mut DrawList,
    /// The clip rectangle the renderer has at this point of the list.
    clip: Option<IRect>,
}

/// Horizontal or vertical placement of text or images.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
}

impl Align {
    /// Where something `size` long starts. It may stick out of the space.
    pub fn place(self, min: i32, max: i32, size: i32) -> i32 {
        match self {
            Align::Start => min,
            Align::Center => min + ((max - min - size) >> 1),
            Align::End => max - size,
        }
    }
}

impl<'a> Painter<'a> {
    pub fn new(env: Env<'a>, out: &'a mut DrawList) -> Self {
        Painter { env, out, clip: None }
    }

    /// Stop clipping. Call when done, since the list may go on with other things.
    pub fn finish(&mut self) {
        self.set_clip(None);
    }

    fn set_clip(&mut self, clip: Option<IRect>) {
        if self.clip != clip {
            self.clip = clip;
            self.out.push(DrawCmd::Clip(clip.map(Into::into)));
        }
    }

    /// Make sure drawing in `rect` stays inside `clip`. False when nothing is visible.
    fn enter(&mut self, rect: IRect, clip: Option<IRect>) -> bool {
        match clip {
            _ if rect.is_empty() => false,
            Some(c) if c.is_empty() || !c.overlaps(rect) => false,
            // No need for a clip change when the current one has the same effect.
            Some(c) if rect.clip(c) == rect && self.clip.is_none_or(|cur| rect.clip(cur) == rect) => true,
            None if self.clip.is_none_or(|cur| rect.clip(cur) == rect) => true,
            _ => {
                self.set_clip(clip);
                true
            }
        }
    }

    pub fn fill(&mut self, rect: IRect, color: Color, clip: Option<IRect>) {
        let rect = clip.map_or(rect, |c| rect.clip(c));
        if color.a() != 0 && self.enter(rect, None) {
            self.out.push(DrawCmd::Fill { rect: rect.into(), colors: [color; 4] });
        }
    }

    /// Colours for the top-left, top-right, bottom-left and bottom-right corners.
    pub fn gradient(&mut self, rect: IRect, colors: [Color; 4], clip: Option<IRect>) {
        if colors.iter().all(|c| *c == colors[0]) {
            self.fill(rect, colors[0], clip);
        } else if self.enter(rect, clip) {
            self.out.push(DrawCmd::Fill { rect: rect.into(), colors });
        }
    }

    /// An outline `width` pixels wide, inside `rect`.
    pub fn outline(&mut self, r: IRect, width: i32, color: Color) {
        self.fill(IRect::new(r.min.x, r.min.y, r.max.x, r.min.y + width), color, None);
        self.fill(IRect::new(r.min.x, r.max.y - width, r.max.x, r.max.y), color, None);
        self.fill(IRect::new(r.min.x, r.min.y, r.min.x + width, r.max.y), color, None);
        self.fill(IRect::new(r.max.x - width, r.min.y, r.max.x, r.max.y), color, None);
    }

    pub fn image(&mut self, texture: &str, rect: IRect, src: Option<IRect>, tint: Color, clip: Option<IRect>) {
        if !texture.is_empty() && self.enter(rect, clip) {
            self.out.push(DrawCmd::Image {
                texture: texture.to_owned(),
                rect: rect.into(),
                src: src.map(Into::into),
                tint,
                rotation: 0.0,
            });
        }
    }

    /// Nine-slice image, or a plain one when `middle` is empty. Non-positive right and
    /// bottom edges of `middle` count from the far side of the source.
    pub fn nine_slice(
        &mut self,
        texture: &str,
        rect: IRect,
        src: Option<IRect>,
        middle: IRect,
        tint: Color,
        clip: Option<IRect>,
    ) {
        if middle.area() == 0 {
            self.image(texture, rect, src, tint, clip);
            return;
        }
        let full = || {
            let size = self.env.textures.texture_size(texture)?;
            Some(IRect::from_size(IVec2::ZERO, size.as_ivec2()))
        };
        let Some(source) = src.or_else(full) else { return };
        let mut middle = middle;
        if middle.max.x < 0 {
            middle.max.x += source.width();
        }
        if middle.max.y < 0 {
            middle.max.y += source.height();
        }
        if self.enter(rect, clip) {
            self.out.push(DrawCmd::NineSlice {
                texture: texture.to_owned(),
                rect: rect.into(),
                src: src.map(Into::into),
                middle: middle.into(),
                tint,
            });
        }
    }

    /// Text with its top-left at `pos`; may have several lines and colours.
    pub fn text(&mut self, f: Font, text: &EnrichedString, pos: IVec2, clip: Option<IRect>) {
        if text.is_empty() {
            return;
        }
        // Glyphs may reach a little over their line box.
        let size = self.env.fonts.dimension(f, text.chars().iter().copied());
        let rect = IRect::from_size(pos, size).shrink(-(f.px as i32) / 4 - 1);
        if self.enter(rect, clip) {
            self.env.fonts.draw(self.out, f, text, pos);
        }
    }

    pub fn plain_text(&mut self, f: Font, text: &str, pos: IVec2, color: Color, clip: Option<IRect>) {
        let mut e = EnrichedString::plain(text);
        e.set_default_color(color);
        self.text(f, &e, pos, clip);
    }

    /// Text placed inside a rectangle.
    pub fn text_in(
        &mut self,
        f: Font,
        text: &EnrichedString,
        r: IRect,
        align: (Align, Align),
        clip: Option<IRect>,
    ) {
        let size = self.env.fonts.dimension(f, text.chars().iter().copied());
        let pos = IVec2::new(
            align.0.place(r.min.x, r.max.x, size.x),
            align.1.place(r.min.y, r.max.y, size.y),
        );
        self.text(f, text, pos, clip);
    }

    pub fn item(&mut self, stack: &ItemStack, rect: IRect, rotation: ItemRotation, clip: Option<IRect>) {
        if self.enter(rect, clip) {
            self.out.push(DrawCmd::Item { stack: stack.clone(), rect: rect.into(), rotation });
        }
    }

    /// Any other command that covers `rect`.
    pub fn command(&mut self, cmd: DrawCmd, rect: IRect, clip: Option<IRect>) {
        if self.enter(rect, clip) {
            self.out.push(cmd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoTextures;
    impl TextureSizes for NoTextures {
        fn texture_size(&self, t: &str) -> Option<UVec2> {
            (t == "known").then_some(UVec2::new(16, 8))
        }
    }

    fn env(fonts: &Fonts) -> Env<'_> {
        static ITEMS: std::sync::LazyLock<ItemDefs> = std::sync::LazyLock::new(ItemDefs::default);
        Env { fonts, textures: &NoTextures, items: &ITEMS, skin: Skin::default(), now: 0 }
    }

    #[test]
    fn clipping() {
        let fonts = Fonts::default();
        let mut out = DrawList::new();
        let mut p = Painter::new(env(&fonts), &mut out);
        let c = IRect::new(0, 0, 10, 10);
        p.fill(IRect::new(5, 5, 20, 20), Color::WHITE, Some(c));
        p.image("a", IRect::new(1, 1, 9, 9), None, Color::WHITE, Some(c));
        p.image("a", IRect::new(1, 1, 19, 9), None, Color::WHITE, Some(c));
        p.image("a", IRect::new(11, 1, 19, 9), None, Color::WHITE, Some(c));
        p.image("a", IRect::new(11, 1, 19, 9), None, Color::WHITE, None);
        p.finish();
        let clips: Vec<_> = out
            .iter()
            .map(|c| match c {
                DrawCmd::Clip(c) => if c.is_some() { 'c' } else { 'n' },
                DrawCmd::Fill { rect, .. } => {
                    assert_eq!(*rect, IRect::new(5, 5, 10, 10).into());
                    'f'
                }
                _ => 'i',
            })
            .collect();
        assert_eq!(clips, ['f', 'i', 'c', 'i', 'n', 'i']);
    }

    #[test]
    fn nine_slice_middle() {
        let fonts = Fonts::default();
        let mut out = DrawList::new();
        let mut p = Painter::new(env(&fonts), &mut out);
        let r = IRect::new(0, 0, 50, 50);
        p.nine_slice("known", r, None, IRect::new(2, 3, -2, -3), Color::WHITE, None);
        p.nine_slice("unknown", r, None, IRect::new(2, 3, -2, -3), Color::WHITE, None);
        p.nine_slice("unknown", r, None, IRect::default(), Color::WHITE, None);
        assert!(matches!(&out[..], [DrawCmd::NineSlice { middle, .. }, DrawCmd::Image { .. }]
            if *middle == IRect::new(2, 3, 14, 5).into()));
    }
}
