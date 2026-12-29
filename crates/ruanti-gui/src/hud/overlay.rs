//! What lies on the game screen besides the elements: crosshair, name tags and the
//! texts of `GameUI`.
use super::{Hud, HudState};
use crate::ctx::View;
use crate::font::{Font, FontSpec};
use crate::geom::{IRect, px, pxf};
use crate::paint::Painter;
use crate::text::{EnrichedString, strip_escapes, translate_string};
use crate::widgets::wrap_words;
use ruanti_types::{BS, Color, FontStyle, IVec2, ObjectProperties, Vec3, hud_flags};

const CROSSHAIR_LINE: f32 = 10.0;
const OBJECT_CROSSHAIR_LINE: f32 = 8.0;
/// Where the info text starts, from the left, and how wide it may get.
const INFO_LEFT: i32 = 100;
const INFO_WIDTH: i32 = 400;
/// Behind the coordinates, which have to be read before any background.
const COORDINATES: Color = Color::argb(120, 0, 0, 0);

/// A name floating over an object.
#[derive(Clone, Debug, PartialEq)]
pub struct Nametag {
    pub text: String,
    pub color: Color,
    pub background: Option<Color>,
    /// Size in font units, or the default of 16.
    pub font_size: Option<u32>,
    /// Get smaller with distance.
    pub scale_with_distance: bool,
    /// Where the tag is centred, in BS space.
    pub pos: Vec3,
}

impl Nametag {
    /// The tag of an object at `position` (BS space), if it has one to show. The local
    /// player and hidden objects have none; that is for the caller to check.
    pub fn of(props: &ObjectProperties, position: Vec3) -> Option<Nametag> {
        if props.nametag.is_empty() || props.nametag_color.a() == 0 {
            return None;
        }
        Some(Nametag {
            text: props.nametag.clone(),
            color: props.nametag_color,
            background: props.nametag_bgcolor,
            font_size: props.nametag_fontsize,
            scale_with_distance: props.nametag_scale_z,
            pos: position + Vec3::Y * (props.selectionbox.max.y + 0.3) * BS,
        })
    }
}

/// The numbers of the debug text.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DebugInfo<'a> {
    /// Name and version of the client.
    pub version: &'a str,
    pub fps: u16,
    /// Averaged time to draw a frame, in milliseconds.
    pub drawtime_ms: f32,
    /// Largest deviation of the frame time, as a fraction.
    pub dtime_jitter: f32,
    /// In nodes; `None` for no limit.
    pub view_range: Option<i32>,
    /// Round trip time in seconds.
    pub rtt: f32,
    pub seed: u64,
    /// Name and `param2` of the pointed node. An unregistered one is named `unknown`.
    pub pointed_node: Option<(&'a str, u8)>,
}

/// Where a camera with this yaw looks.
fn direction(yaw: f32) -> &'static str {
    const DIRECTIONS: [&str; 4] = ["North +Z", "West -X", "South -Z", "East +X"];
    DIRECTIONS[(yaw.rem_euclid(360.0) as usize + 45) % 360 / 90]
}

impl DebugInfo<'_> {
    fn minimal(&self) -> String {
        let range = self.view_range.map_or_else(|| "All".to_owned(), |r| r.to_string());
        let decimals = if self.drawtime_ms < 10.0 { 1 } else { 0 };
        format!(
            "{} | FPS: {} | drawtime: {:.decimals$}ms | dtime jitter: {:.1}% | view range: {range} | RTT: {:.2}ms",
            self.version,
            self.fps,
            self.drawtime_ms,
            self.dtime_jitter * 100.0,
            self.rtt * 1000.0,
        )
    }

    fn basic(&self, pos: Vec3, yaw: f32, pitch: f32) -> String {
        let pos = pos / BS;
        let yaw = yaw.rem_euclid(360.0);
        let direction = direction(yaw);
        let pitch = -((pitch + 180.0).rem_euclid(360.0) - 180.0);
        let mut s = format!(
            "pos: ({:.1}, {:.1}, {:.1}) | yaw: {yaw:.1}° {direction} | pitch: {pitch:.1}° | seed: {}",
            pos.x, pos.y, pos.z, self.seed
        );
        if let Some((name, param2)) = self.pointed_node {
            let name = if name == "unknown" { "<unknown node>" } else { name };
            s += &format!(", pointed: {name}, param2: {param2}");
        }
        s
    }
}

/// A block of text broken to fit `width`, and the size it takes.
fn block(view: &View, font: Font, text: &EnrichedString, width: i32) -> (EnrichedString, IVec2) {
    let wrapped = wrap_words(view.fonts, font, text, width);
    let size = view.fonts.dimension(font, wrapped.chars().iter().copied());
    (wrapped, size)
}

impl Hud {
    pub(super) fn crosshair(&self, p: &mut Painter, view: &View, pointing_at_object: bool) {
        let center = view.screen.as_ivec2() / 2;
        let color = self.settings.crosshair_color;
        let scale = self.scale_factor(view);
        let image = if pointing_at_object { "object_crosshair.png" } else { "crosshair.png" };
        if p.env.textures.is_known(image)
            && let Some(size) = p.env.textures.texture_size(image)
        {
            // Whole multiples only, to keep the pixels sharp.
            let size = size.as_ivec2().saturating_mul(IVec2::splat(pxf(scale.floor().max(1.0))));
            p.image(image, IRect::from_size(center - size / 2, size), None, color, None);
        } else if pointing_at_object {
            let l = pxf((OBJECT_CROSSHAIR_LINE * scale).round());
            for i in -l..=l {
                for dy in [i, -i] {
                    p.fill(IRect::from_size(center + IVec2::new(i, dy), IVec2::ONE), color, None);
                }
            }
        } else {
            let l = pxf((CROSSHAIR_LINE * scale).round());
            p.fill(IRect::new(center.x - l, center.y, center.x + l + 1, center.y + 1), color, None);
            p.fill(IRect::new(center.x, center.y - l, center.x + 1, center.y + l + 1), color, None);
        }
    }

    pub(super) fn nametags(&self, p: &mut Painter, view: &View, state: &HudState) {
        const DEFAULT_SIZE: u32 = 16;
        /// Tags nearer than this keep their size.
        const MIN_DISTANCE: f32 = 3.0 * BS;
        const SMOOTHING: f32 = 4.0 * BS;
        let preference = view.fonts.default_size(false) as f32 / DEFAULT_SIZE as f32;
        let screen = Hud::screen(view);

        for tag in state.nametags {
            let at = state.projection.project(tag.pos);
            if at.w <= 0.0 || at.w.is_nan() {
                continue;
            }
            let size = if tag.scale_with_distance {
                let base = tag.font_size.unwrap_or((DEFAULT_SIZE as f32 * 3.2) as u32) as f32;
                let distance = (at.w - MIN_DISTANCE).max(0.0);
                let shrink = SMOOTHING / (distance + SMOOTHING) / BS;
                preference * (base * BS * shrink).clamp(0.0, base)
            } else {
                preference * tag.font_size.unwrap_or(DEFAULT_SIZE) as f32
            };
            let mut size = size.round().min(256.0) as u32;
            if size <= 1 {
                continue;
            }
            // Large sizes come in steps to spare the glyph cache.
            size &= !match size {
                129.. => 7,
                65.. => 3,
                33.. => 1,
                _ => 0,
            };
            let font = view.fonts.font(FontSpec { size: Some(size), style: FontStyle::default() });
            let text = EnrichedString::with_color(&tag.text, tag.color, view.ctx.translations());
            let extent = view.fonts.dimension(font, text.chars().iter().copied());
            let div = 1.0 / at.w;
            let pos = IVec2::new(
                pxf(screen.x * (0.5 + at.x * div * 0.5) - (extent.x / 2) as f32),
                pxf(screen.y * (0.5 - at.y * div * 0.5) - (extent.y / 2) as f32),
            );
            let background = tag.background.unwrap_or_else(|| {
                let c = tag.color;
                let brightness = 0.3 * f32::from(c.r()) + 0.59 * f32::from(c.g()) + 0.11 * f32::from(c.b());
                match self.settings.nametag_backgrounds {
                    false => Color::TRANSPARENT,
                    true if brightness > 186.0 => Color::argb(50, 50, 50, 50),
                    true => Color::argb(50, 255, 255, 255),
                }
            });
            let around = IRect::new(pos.x - 2, pos.y, pos.x + extent.x + 2, pos.y + extent.y);
            p.fill(around, background, None);
            p.text(font, &text, pos, None);
        }
    }

    /// Debug text, recent chat, info text and status text, in this order.
    pub(super) fn texts(&self, p: &mut Painter, view: &View, state: &HudState) {
        let screen = view.screen.as_ivec2();
        let font = view.fonts.default_font();
        let tr = view.ctx.translations();
        let margin = self.settings.top_margin;
        let mut top = 5 + margin;

        for (shown, text) in [
            (self.minimal_debug, self.minimal_debug.then(|| state.debug.minimal())),
            (
                self.basic_debug,
                self.basic_debug
                    .then(|| state.debug.basic(state.player_pos, state.camera_yaw, state.camera_pitch)),
            ),
        ] {
            let Some(text) = text.filter(|_| shown) else { continue };
            let (text, size) = block(view, font, &EnrichedString::plain(&text), screen.x - 5);
            p.text(font, &text, IVec2::new(5, top), None);
            top += size.y;
        }

        if state.coordinates && !state.console_open {
            // The node that the feet are in, as `/teleport` and other players count.
            let at = (state.player_pos / BS + 0.5).floor().as_ivec3();
            let text = format!("X {}  Y {}  Z {}  {}", at.x, at.y, at.z, direction(state.camera_yaw));
            let (text, size) = block(view, font, &EnrichedString::plain(&text), screen.x - 5);
            p.fill(IRect::from_size(IVec2::new(0, top), size + IVec2::new(10, 0)), COORDINATES, None);
            p.text(font, &text, IVec2::new(5, top), None);
            top += size.y;
        }

        let chat_font = match self.settings.chat_font_size {
            0 => font,
            n => view.fonts.font(FontSpec { size: Some(n.clamp(5, 72)), style: font.style }),
        };
        if self.show_chat
            && !state.console_open
            && self.flags & hud_flags::CHAT != 0
            && let Some(chat) = state.recent_chat.filter(|c| !c.is_empty())
        {
            let width = screen.x - 30;
            let (chat, size) = block(view, chat_font, chat, width);
            let area = IRect::new(10, top, screen.x - 20, screen.y.min(size.y + top));
            p.text(chat_font, &chat, area.min, Some(area));
        }

        if self.show_hud && !state.menu_open && !state.info_text.is_empty() {
            let shown = strip_escapes(&translate_string(state.info_text, tr));
            let (text, _) = block(view, font, &EnrichedString::plain(&shown), INFO_WIDTH);
            let line = view.fonts.dimension(chat_font, "Ay".chars()).y;
            let rows = px(f64::from(self.settings.recent_chat_messages) + 3.0);
            let area = IRect::from_size(
                IVec2::new(INFO_LEFT, line.saturating_mul(rows).saturating_add(margin)),
                IVec2::new(INFO_WIDTH, view.fonts.line_height(font) * 6),
            );
            p.text(font, &text, area.min, Some(area));
        }

        if let Some((text, since)) = &self.status {
            let age = view.now.saturating_sub(*since) as f32 / super::STATUS_MS as f32;
            let mut text = EnrichedString::new(text, tr);
            text.set_default_color(Color::WHITE.with_alpha((255.0 * (1.0 - age * age)) as u8));
            let size = view.fonts.dimension(font, text.chars().iter().copied());
            // The reference has 150 whatever the scale, which is on the hotbar if pixels are small.
            let above = (150.0 * self.scale_factor(view)).max(150.0) as i32;
            let pos = IVec2::new((screen.x - size.x) / 2, screen.y - above - size.y);
            p.text(font, &text, pos, None);
        }
    }
}
