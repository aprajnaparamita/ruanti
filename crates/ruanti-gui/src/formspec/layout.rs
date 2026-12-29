//! The size and place of a form, and the units its coordinates are in.
use crate::geom::{IRect, px, pxf};
use ruanti_types::{IVec2, UVec2, Vec2};

/// The elements that have to come first, in this order: size, position, anchor, padding.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Header {
    pub real_coordinates: bool,
    /// Size in form units, if given.
    pub size: Option<Vec2>,
    /// `size[w,h,true]`: do not adapt to the screen.
    pub fixed: bool,
    pub position: Vec2,
    pub anchor: Vec2,
    pub padding: Vec2,
}

impl Default for Header {
    fn default() -> Self {
        Header {
            real_coordinates: false,
            size: None,
            fixed: false,
            position: Vec2::splat(0.5),
            anchor: Vec2::splat(0.5),
            padding: Vec2::splat(0.05),
        }
    }
}

/// How form units become pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Units {
    /// Size of an inventory slot, the unit of real coordinates.
    pub image: IVec2,
    /// From one slot to the next, the unit of legacy coordinates.
    pub spacing: Vec2,
    pub padding: IVec2,
    /// Half the height of a button in legacy coordinates.
    pub button_height: i32,
    /// The form on the screen.
    pub rect: IRect,
}

/// Fixed-size forms are placed as if the screen had this size.
const FIXED_SCREEN: UVec2 = UVec2::new(800, 600);

/// The rectangle for `size`, with `anchor` of it at `position` of the screen.
fn place(h: &Header, screen: UVec2, size: Vec2, offset: IVec2) -> IRect {
    let at = screen.as_vec2() * h.position;
    let at = IVec2::new(pxf(at.x), pxf(at.y));
    let before = h.anchor * size;
    let after = (1.0 - h.anchor.as_dvec2()) * size.as_dvec2();
    IRect {
        min: at - IVec2::new(pxf(before.x), pxf(before.y)) + offset,
        max: at + IVec2::new(px(after.x), px(after.y)) + offset,
    }
}

impl Units {
    pub fn new(h: &Header, screen: UVec2, scaling: f32, density: f32, line_height: i32) -> Self {
        let Some(size) = h.size else {
            // Only a few text fields; the size is corrected when their number is known.
            return Units {
                button_height: px(f64::from(line_height) * 0.875),
                rect: place(h, screen, Vec2::new(580.0, 300.0), IVec2::ZERO),
                ..Default::default()
            };
        };
        let (mut screen, mut offset) = (screen, IVec2::ZERO);
        let image = image_size(h, size, screen, scaling, density);
        if h.fixed {
            offset = (screen.saturating_sub(FIXED_SCREEN) / 2).as_ivec2();
            screen = FIXED_SCREEN;
        }
        let whole = IVec2::splat(px(image));
        let spacing = Vec2::new((image * 5.0 / 4.0) as f32, (image * 15.0 / 13.0) as f32);
        let padding = IVec2::splat(px(image * 3.0 / 8.0));
        let button_height = px(image * 15.0 / 13.0 * 0.35);
        let total = if h.real_coordinates {
            (size * whole.as_vec2()).as_dvec2()
        } else {
            let mut t = (padding * 2 + whole).as_dvec2() + spacing.as_dvec2() * (size.as_dvec2() - 1.0);
            t.y += f64::from(button_height) * 2.0 / 3.0;
            t
        };
        let total = IVec2::new(px(total.x), px(total.y)).as_vec2();
        Units { image: whole, spacing, padding, button_height, rect: place(h, screen, total, offset) }
    }

    /// Room for `count` text fields and the button after them.
    pub fn fit_fields(&mut self, screen: UVec2, count: i32) {
        let c = (screen / 2).as_ivec2();
        self.rect = IRect::new(c.x - 290, c.y - 150, c.x + 290, c.y + 120 + count * 60);
    }
}

/// Pixels per inventory slot.
fn image_size(h: &Header, size: Vec2, screen: UVec2, scaling: f32, density: f32) -> f64 {
    let scaling = f64::from(scaling.clamp(0.5, 42.0));
    let fixed = 0.5555 * f64::from(density) * 96.0 * scaling;
    if h.fixed {
        return fixed;
    }
    let room = screen.as_vec2() * (1.0 - h.padding * 2.0);
    let (w, h_) = (f64::from(room.x), f64::from(room.y));
    let fit = if h.real_coordinates {
        (room.x / size.x).min(room.y / size.y).into()
    } else {
        // Leaves a tenth of a slot and room for the help text.
        let x = w / ((5.0 / 4.0) * (0.5 + f64::from(size.x)));
        x.min(h_ / ((15.0 / 13.0) * (0.85 + f64::from(size.y))))
    };
    let preferred = f64::from(room.x.max(0.0).min(room.y.max(0.0)) as u32 / 15) * scaling;
    let image = preferred.max(fixed).min(fit);
    // Negative with more than half the screen as padding.
    if image.is_finite() { image.max(0.0) } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(size: Vec2, real: bool, screen: (u32, u32)) -> Units {
        let h = Header { size: Some(size), real_coordinates: real, ..Default::default() };
        Units::new(&h, screen.into(), 1.0, 1.0, 18)
    }

    #[test]
    fn real_coordinates() {
        // 1920x1080 less 5% on each side is 1728x972; 972/15 = 64 pixels per slot, more
        // than the 53.328 of the fixed size and less than 972/11.
        let u = units(Vec2::new(10.5, 11.0), true, (1920, 1080));
        assert_eq!(u.image, IVec2::splat(64));
        assert_eq!(u.rect, IRect::new(960 - 336, 540 - 352, 960 + 336, 540 + 352));
        // Limited by the width: 1728/40 = 43.2.
        let u = units(Vec2::new(40.0, 11.0), true, (1920, 1080));
        assert_eq!(u.image, IVec2::splat(43));
    }

    #[test]
    fn legacy_coordinates() {
        // 64 pixels per slot: spacing 80 and 73.846, padding 24, button 25.846.
        let u = units(Vec2::new(8.0, 9.0), false, (1920, 1080));
        assert_eq!((u.image.x, u.padding.x, u.button_height), (64, 24, 25));
        assert_eq!(u.spacing.x, 80.0);
        // Width 48 + 80*7 + 64 = 672, height 48 + 73.846*8 + 64 + 25*2/3 = 719.4.
        assert_eq!(u.rect, IRect::new(960 - 336, 540 - 359, 960 + 336, 540 + 359));
        // 800x600 leaves 720x540; the height allows 540 / (15/13 * 9.85) = 47.51.
        let u = units(Vec2::new(8.0, 9.0), false, (800, 600));
        assert_eq!(u.image.x, 47);
    }

    #[test]
    fn placement() {
        let h = Header {
            size: Some(Vec2::new(10.0, 5.0)),
            real_coordinates: true,
            position: Vec2::new(1.0, 0.0),
            anchor: Vec2::new(1.0, 0.0),
            padding: Vec2::ZERO,
            fixed: false,
        };
        let u = Units::new(&h, UVec2::new(1500, 1500), 1.0, 1.0, 18);
        assert_eq!((u.image.x, u.rect), (100, IRect::new(500, 0, 1500, 500)));
        // Fixed size: 0.5555 * 96 = 53.328 whatever the screen is, centred.
        let h = Header { size: Some(Vec2::new(11.0, 5.5)), fixed: true, ..Default::default() };
        let u = Units::new(&h, UVec2::new(1000, 700), 1.0, 1.0, 18);
        assert_eq!(u.image.x, 53);
        // Width 19*2 + 66.66*10 + 53 = 757; 800/2 - 378 + 100.
        assert_eq!(u.rect.min.x, 122);
        // Without size[].
        let mut u = Units::new(&Header::default(), UVec2::new(800, 600), 1.0, 1.0, 18);
        assert_eq!((u.button_height, u.rect), (15, IRect::new(110, 150, 690, 450)));
        u.fit_fields(UVec2::new(800, 600), 2);
        assert_eq!(u.rect, IRect::new(110, 150, 690, 540));
        assert_eq!(units(Vec2::ZERO, true, (800, 600)).image, IVec2::splat(53));
    }
}
