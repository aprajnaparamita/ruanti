//! Where names float over objects, and how large.

use glam::{Mat4, Vec2, Vec3};
use ruanti_sim::objects::Nametag;
use ruanti_types::{BS, Color};

/// Placement of a nametag. Measure the text without its colour and translation escapes at
/// `font_size`, then centre it on `center`. The background reaches 2 pixels further out on the
/// left and right.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NametagPlacement {
    /// Pixels from the top left of the screen.
    pub center: Vec2,
    pub font_size: u32,
    pub color: Color,
    /// Nothing behind the text if its alpha is 0.
    pub background: Color,
}

#[derive(Clone, Copy, Debug)]
pub struct NametagView {
    /// See [`CameraFrame::view_projection`](crate::CameraFrame::view_projection).
    pub view_projection: Mat4,
    /// Pixels.
    pub screen: Vec2,
    /// The player's font size divided by 16.
    pub font_scale: f32,
    /// The setting `show_nametag_backgrounds`.
    pub backgrounds: bool,
}

/// `position` is that of the object in BS units, relative to the camera offset. `None` when
/// the tag is behind the camera or too small to read.
pub fn place_nametag(tag: &Nametag, position: Vec3, view: &NametagView) -> Option<NametagPlacement> {
    let p = view.view_projection * (position + Vec3::Y * tag.height).extend(1.0);
    if p.w <= 0.0 {
        return None;
    }
    let size = if tag.scale_z {
        let base = tag.font_size.unwrap_or(51) as f32;
        // Full size up to 3 nodes away.
        let distance = (p.w - 3.0 * BS).max(0.0);
        let scale = (4.0 * BS / (distance + 4.0 * BS)) / BS;
        view.font_scale * crate::math::rangelim(base * BS * scale, 0.0, base)
    } else {
        view.font_scale * tag.font_size.unwrap_or(16) as f32
    };
    let size = (size + 0.5) as u32;
    if size <= 1 {
        return None;
    }
    // Steps, so that fonts need not be made for every size.
    let font_size = match size.min(256) {
        s @ 129.. => s & !7,
        s @ 65.. => s & !3,
        s @ 33.. => s & !1,
        s => s,
    };

    let background = tag.background.unwrap_or_else(|| {
        let c = tag.color;
        let brightness = 0.3 * c.r() as f32 + 0.59 * c.g() as f32 + 0.11 * c.b() as f32;
        if !view.backgrounds {
            Color::TRANSPARENT
        } else if brightness > 186.0 {
            Color::argb(50, 50, 50, 50)
        } else {
            Color::argb(50, 255, 255, 255)
        }
    });
    Some(NametagPlacement {
        center: view.screen * Vec2::new(0.5 + p.x / p.w * 0.5, 0.5 - p.y / p.w * 0.5),
        font_size,
        color: tag.color,
        background,
    })
}
