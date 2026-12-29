//! Colours, sizes and frames of the widgets that have no textures of their own, with
//! the values Luanti sets for its client.
use crate::geom::IRect;
use crate::paint::Painter;
use ruanti_types::{Color, IVec2};

pub const DARK_SHADOW: Color = Color(0x6532_3232);
pub const SHADOW: Color = Color(0xFF00_0000);
pub const FACE: Color = Color(0xB955_5555);
pub const HIGH_LIGHT_3D: Color = Color(0xFF1E_1E1E);
pub const LIGHT: Color = Color(0);
pub const BUTTON_TEXT: Color = Color(0xFFFF_FFFF);
pub const GRAY_TEXT: Color = Color(0xF082_8282);
/// Background of a selection.
pub const HIGH_LIGHT: Color = Color(0xFF46_7832);
pub const HIGH_LIGHT_TEXT: Color = Color(0xFFFF_FFFF);
pub const SCROLLBAR: Color = Color(0x65E6_E6E6);
pub const WINDOW_SYMBOL: Color = Color(0xFFFF_FFFF);
pub const GRAY_WINDOW_SYMBOL: Color = Color(0xF064_6464);
pub const EDITABLE: Color = Color(0xFF80_8080);
pub const GRAY_EDITABLE: Color = Color(0xFF78_7878);
pub const FOCUSED_EDITABLE: Color = Color(0xFF60_8631);

/// Gap between a frame and the text in it.
pub const TEXT_DISTANCE_X: i32 = 2;
/// How far the contents of a pressed button move.
pub const PRESSED_OFFSET: IVec2 = IVec2::ONE;

/// Sizes that follow `gui_scaling` and the display density.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Skin {
    pub scale: f32,
    pub check_box_width: i32,
    pub scrollbar_size: i32,
    pub window_button_width: i32,
    pub smooth_scroll: bool,
}

impl Default for Skin {
    fn default() -> Self {
        Skin::new(1.0, 1.0, true)
    }
}

impl Skin {
    /// Enlargement of the symbols on buttons.
    pub fn icon_scale(&self) -> i32 {
        (self.scale.floor() as i32).max(1)
    }

    pub fn new(gui_scaling: f32, display_density: f32, smooth_scroll: bool) -> Self {
        let scale = gui_scaling.clamp(0.5, 20.0) * display_density;
        Skin {
            scale,
            check_box_width: (17.0 * scale) as i32,
            scrollbar_size: (21.0 * scale) as i32,
            window_button_width: (15.0 * scale) as i32,
            smooth_scroll,
        }
    }
}

/// The colours a button frame is made of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneColors {
    pub dark_shadow: Color,
    pub shadow: Color,
    pub face: Color,
    pub high_light: Color,
}

impl Default for PaneColors {
    fn default() -> Self {
        PaneColors { dark_shadow: DARK_SHADOW, shadow: SHADOW, face: FACE, high_light: HIGH_LIGHT_3D }
    }
}

impl PaneColors {
    pub fn map(self, f: impl Fn(Color) -> Color) -> Self {
        PaneColors {
            dark_shadow: f(self.dark_shadow),
            shadow: f(self.shadow),
            face: f(self.face),
            high_light: f(self.high_light),
        }
    }
}

/// `a * d + b * (1 - d)` on every channel.
pub fn mix(a: Color, b: Color, d: f32) -> Color {
    let m = |a: u8, b: u8| (f32::from(b) * (1.0 - d) + f32::from(a) * d + 0.5).floor() as u8;
    Color::argb(m(a.a(), b.a()), m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// Scale the colour channels but not the opacity.
pub fn multiply(c: Color, by: f32) -> Color {
    let m = |v: u8| (f32::from(v) * by) as u8;
    Color::argb(c.a(), m(c.r()), m(c.g()), m(c.b()))
}

fn edges(r: IRect, x0: i32, y0: i32, x1: i32, y1: i32) -> IRect {
    IRect::new(r.min.x + x0, r.min.y + y0, r.max.x + x1, r.max.y + y1)
}

pub fn button_pane(p: &mut Painter, r: IRect, pressed: bool, c: &PaneColors, clip: Option<IRect>) {
    // Later rectangles lie over earlier ones; most of the colours are translucent.
    let layers = if pressed {
        [
            (r, c.high_light),
            (edges(r, 0, 0, -1, -1), c.dark_shadow),
            (edges(r, 1, 1, -1, -1), c.shadow),
            (edges(r, 2, 2, -1, -1), c.face),
        ]
    } else {
        [
            (r, c.dark_shadow),
            (edges(r, 0, 0, -1, -1), c.high_light),
            (edges(r, 1, 1, -1, -1), c.shadow),
            (edges(r, 1, 1, -2, -2), c.face),
        ]
    };
    for (r, color) in layers {
        p.fill(r, color, clip);
    }
}

/// The frame of edit boxes and lists. `background` fills it first.
pub fn sunken_pane(p: &mut Painter, r: IRect, background: Option<Color>, flat: bool, clip: Option<IRect>) {
    if let Some(c) = background {
        p.fill(r, c, clip);
    }
    let (x0, y0, x1, y1) = (r.min.x, r.min.y, r.max.x, r.max.y);
    let mut fill = |a, b, c, d, color| p.fill(IRect::new(a, b, c, d), color, clip);
    fill(x0, y0, x1, y0 + 1, SHADOW);
    if !flat {
        fill(x0 + 1, y0 + 1, x1 - 1, y0 + 2, DARK_SHADOW);
    }
    fill(x0, y0 + 1, x0 + 1, y1, SHADOW);
    if !flat {
        fill(x0 + 1, y0 + 2, x0 + 2, y1 - 1, DARK_SHADOW);
    }
    fill(x1 - 1, y0 + 1, x1, y1, HIGH_LIGHT_3D);
    if !flat {
        fill(x1 - 2, y0 + 2, x1 - 1, y1 - 1, LIGHT);
    }
    fill(x0 + 1, y1 - 1, x1 - 1, y1, HIGH_LIGHT_3D);
    if !flat {
        fill(x0 + 2, y1 - 2, x1 - 2, y1 - 1, LIGHT);
    }
}

/// One tab above its page.
pub fn tab_button(p: &mut Painter, r: IRect, c: &PaneColors, clip: Option<IRect>) {
    let (x0, y0, x1, y1) = (r.min.x, r.min.y, r.max.x, r.max.y);
    let mut fill = |a, b, c, d, color| p.fill(IRect::new(a, b, c, d), color, clip);
    fill(x0 + 1, y0, x1 - 2, y0 + 1, c.high_light);
    fill(x0, y0 + 1, x0 + 1, y1, c.high_light);
    fill(x0 + 1, y0 + 1, x1 - 2, y1, c.face);
    fill(x1 - 2, y0 + 1, x1 - 1, y1, c.shadow);
    fill(x1 - 1, y0 + 2, x1, y1, c.dark_shadow);
}

/// Small symbols from Irrlicht's built-in bitmap font.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Up,
    Down,
    Left,
    Right,
    Check,
}

impl Icon {
    /// Width and the ten rows of the bitmap, leftmost pixel in the highest used bit.
    fn bitmap(self) -> (i32, [u8; 10]) {
        match self {
            Icon::Up => (7, [0, 0, 0, 0b0001000, 0b0011100, 0b0111110, 0b1111111, 0, 0, 0]),
            Icon::Down => (7, [0, 0, 0, 0, 0b1111111, 0b0111110, 0b0011100, 0b0001000, 0, 0]),
            Icon::Left => (4, [0, 0, 0b0001, 0b0011, 0b0111, 0b1111, 0b0111, 0b0011, 0b0001, 0]),
            Icon::Right => (4, [0, 0, 0b1000, 0b1100, 0b1110, 0b1111, 0b1110, 0b1100, 0b1000, 0]),
            Icon::Check => (
                7,
                [0, 0, 1, 0b0000011, 0b1000111, 0b1101110, 0b1111100, 0b0111000, 0b0010000, 0],
            ),
        }
    }
}

/// Draw a symbol centred on `center`, enlarged `scale` times.
pub fn icon(p: &mut Painter, icon: Icon, center: IVec2, scale: i32, color: Color, clip: Option<IRect>) {
    let (w, rows) = icon.bitmap();
    let min = center - IVec2::new(w, 10) * scale / 2;
    for (y, row) in rows.into_iter().enumerate() {
        // One rectangle per run; every row has at most two.
        let mut x = 0;
        while x < w {
            let run = (x..w).take_while(|x| row >> (w - 1 - x) & 1 != 0).count() as i32;
            let at = min + IVec2::new(x, y as i32) * scale;
            p.fill(IRect::from_size(at, IVec2::new(run, 1) * scale), color, clip);
            x += run + 1;
        }
    }
}

/// The tick of a checkbox: the bitmap symbol, or a texture on dense displays.
pub fn check_mark(p: &mut Painter, center: IVec2, clip: Option<IRect>) {
    let texture = match p.env.skin.scale {
        s if s > 3.5 => "checkbox_64.png",
        s if s > 2.0 => "checkbox_32.png",
        s if s > 1.5 => "checkbox_16.png",
        _ => "",
    };
    match p.env.textures.texture_size(texture).filter(|_| !texture.is_empty()) {
        Some(size) => {
            let size = size.as_ivec2();
            let r = IRect::from_size(center - size / 2, size);
            p.image(texture, r, None, WINDOW_SYMBOL, clip);
        }
        None => icon(p, Icon::Check, center, 1, WINDOW_SYMBOL, clip),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_maths() {
        // Shadow of a button with bgcolor #ff0000: 0.65 of the base, 0.35 of the colour.
        assert_eq!(mix(SHADOW, Color(0xFFFF_0000), 0.65), Color(0xFF59_0000));
        assert_eq!(multiply(Color(0x80FF_1020), 1.25), Color(0x80FF_1428));
        assert_eq!(multiply(FACE, 0.85), Color(0xB948_4848));
    }
}
