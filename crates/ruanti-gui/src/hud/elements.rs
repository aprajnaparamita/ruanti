//! The elements the server sets up, as `Hud::drawLuaElements` places them.
use super::{Hud, HudState};
use crate::ctx::View;
use crate::font::FontSpec;
use crate::geom::{IRect, px, pxf};
use crate::item;
use crate::paint::Painter;
use crate::text::{EnrichedString, strip_escapes, translate_string, unescape};
use std::cell::RefCell;
use ruanti_types::{
    BS, Color, DrawCmd, FontStyle, HudElement, HudKind, IVec2, InventoryList, ItemRotation, Vec2, Vec3,
    hud_flags,
};

/// Slot size of the hotbar before scaling.
const HOTBAR_IMAGE_SIZE: f32 = 48.0;
/// Slots and statbar pieces beyond these are not worth drawing: no screen holds them.
const MAX_SLOTS: i32 = 1024;
const MAX_PIECES: i32 = 4096;

const WHITE: Color = Color::WHITE;
const SELECTED_FRAME: Color = Color::argb(255, 255, 0, 0);
const SLOT_BACKGROUND: Color = Color::argb(128, 0, 0, 0);

const RIGHT_LEFT: u32 = 1;
const TOP_BOTTOM: u32 = 2;
const BOTTOM_TOP: u32 = 3;

/// What servers before protocol 44 expect the client to show by itself.
fn legacy_minimap() -> HudElement {
    HudElement {
        pos: Vec2::new(1.0, 0.0),
        align: Vec2::new(-1.0, 1.0),
        offset: Vec2::new(-10.0, 10.0),
        size: Vec2::splat(256.0),
        ..blank(HudKind::Minimap)
    }
}

/// And before protocol 46.
fn legacy_hotbar() -> HudElement {
    HudElement {
        pos: Vec2::new(0.5, 1.0),
        align: Vec2::new(0.0, -1.0),
        offset: Vec2::new(0.0, -4.0),
        ..blank(HudKind::Hotbar)
    }
}

pub(super) fn blank(kind: HudKind) -> HudElement {
    HudElement {
        kind,
        pos: Vec2::ZERO,
        name: String::new(),
        scale: Vec2::ZERO,
        text: String::new(),
        number: 0,
        item: 0,
        dir: 0,
        align: Vec2::ZERO,
        offset: Vec2::ZERO,
        world_pos: Vec3::ZERO,
        size: Vec2::ZERO,
        z_index: 0,
        text2: String::new(),
        style: 0,
        hideable: true,
    }
}

/// Two numbers truncated to whole pixels.
fn whole(x: f32, y: f32) -> IVec2 {
    IVec2::new(pxf(x), pxf(y))
}

/// How far something of `size` moves to be aligned: -1 keeps it left of or above the
/// point, 1 right of or below it.
fn aligned(align: Vec2, size: IVec2) -> IVec2 {
    let f = |a: f32, s: i32| px((f64::from(a) - 1.0) * f64::from(s) / 2.0);
    IVec2::new(f(align.x, size.x), f(align.y, size.y))
}

/// A size where negative numbers are percentages of the screen.
fn percent(size: f32, screen: f32) -> i32 {
    px(f64::from(screen) * (f64::from(size) * -0.01))
}

/// A number the way C++ streams print a `float`: six significant digits.
pub(super) fn c_float(v: f32) -> String {
    let scientific = format!("{v:.5e}");
    let Some((mantissa, exponent)) = scientific.split_once('e') else { return scientific };
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let trim = |s: &str| {
        if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s.to_owned() }
    };
    if (-4..6).contains(&exponent) {
        trim(&format!("{v:.*}", (5 - exponent) as usize))
    } else {
        let sign = if exponent < 0 { '-' } else { '+' };
        format!("{}e{sign}{:02}", trim(mantissa), exponent.abs())
    }
}

/// Screen position of a point given in nodes, when it is not behind the camera.
fn waypoint_pos(view: &View, state: &HudState, world: Vec3) -> Option<IVec2> {
    let at = state.projection.project(world * BS);
    if at.w < 0.0 || at.w.is_nan() {
        return None;
    }
    let div = if at.w == 0.0 { 1.0 } else { 1.0 / at.w };
    let screen = Hud::screen(view);
    Some(IVec2::new(
        px(f64::from(screen.x) * (0.5 * f64::from(at.x * div) + 0.5)),
        px(f64::from(screen.y) * (0.5 - f64::from(at.y * div) * 0.5)),
    ))
}

fn texture_size(p: &Painter, texture: &str) -> Option<IVec2> {
    let size = p.env.textures.texture_size(texture)?.as_ivec2();
    (size.x > 0 && size.y > 0).then_some(size)
}

/// Frame and background pictures of the hotbar, which inventory elements use too.
#[derive(Clone, Copy)]
struct Slots<'a> {
    image: &'a str,
    selected_image: &'a str,
    size: i32,
    padding: i32,
    scale: f32,
    /// Takes down where each slot is, if someone wants to know.
    places: Option<&'a RefCell<Vec<(u16, IRect)>>>,
}

/// One row or column of item slots.
struct Row<'a> {
    at: IVec2,
    offset: IVec2,
    count: i32,
    first: i32,
    align: Vec2,
    /// Index of the highlighted slot plus 1.
    selected: i64,
    dir: u32,
    list: Option<&'a InventoryList>,
}

impl Slots<'_> {
    fn draw_row(&self, p: &mut Painter, row: &Row) {
        let (size, padding) = (self.size, self.padding);
        let step = size + padding * 2;
        let count = row.count.clamp(-MAX_SLOTS, MAX_SLOTS);
        let mut extent = IVec2::new((count - row.first) * step, step);
        if row.dir == TOP_BOTTOM || row.dir == BOTTOM_TOP {
            extent = IVec2::new(extent.y, extent.x);
        }
        let mut pos = row.at + whole(row.offset.x as f32 * self.scale, row.offset.y as f32 * self.scale);
        pos.x = pxf(pos.x as f32 + (row.align.x - 1.0) * (extent.x as f32 * 0.5));
        pos.y = pxf(pos.y as f32 + (row.align.y - 1.0) * (extent.y as f32 * 0.5));

        if !self.image.is_empty() {
            let half = padding / 2;
            let back = IRect::new(-half, -half, extent.x + half, extent.y + half).offset(pos);
            p.image(self.image, back, None, WHITE, None);
        }
        let Some(list) = row.list else { return };
        let end = count.min(list.items.len().try_into().unwrap_or(MAX_SLOTS));
        for i in row.first.max(0)..end {
            // The reversed directions count the first slot twice; with two rows the
            // upper part of a reversed hotbar is therefore shifted, as in Luanti.
            let along = match row.dir {
                RIGHT_LEFT | BOTTOM_TOP => end - 1 - i - row.first,
                _ => i - row.first,
            } * step
                + padding;
            let within = match row.dir {
                TOP_BOTTOM | BOTTOM_TOP => IVec2::new(padding, along),
                _ => IVec2::new(along, padding),
            };
            let rect = IRect::from_size(pos + within, IVec2::splat(size));
            if let Some(places) = self.places {
                // The room between two slots belongs to them too.
                places.borrow_mut().push((i as u16, rect.shrink(-padding)));
            }
            let selected = i64::from(i) + 1 == row.selected;
            if selected {
                self.highlight(p, rect);
            }
            if self.image.is_empty() {
                p.fill(rect, SLOT_BACKGROUND, None);
            }
            let rotation = if selected { ItemRotation::Selected } else { ItemRotation::None };
            if let Some(stack) = list.items.get(i as usize) {
                item::draw(p, stack, rect, rotation, None);
            }
        }
    }

    fn highlight(&self, p: &mut Painter, r: IRect) {
        let pad = self.padding;
        if !self.selected_image.is_empty() {
            p.image(self.selected_image, r.shrink(-pad * 2), None, WHITE, None);
            return;
        }
        let (x0, y0, x1, y1) = (r.min.x, r.min.y, r.max.x, r.max.y);
        for edge in [
            IRect::new(x0 - pad, y0 - pad, x1 + pad, y0),
            IRect::new(x0 - pad, y1, x1 + pad, y1 + pad),
            IRect::new(x0 - pad, y0, x0, y1),
            IRect::new(x1, y0, x1 + pad, y1),
        ] {
            p.fill(edge, SELECTED_FRAME, None);
        }
    }
}

impl Hud {
    fn slots(&self, view: &View) -> Slots<'_> {
        let unscaled = (HOTBAR_IMAGE_SIZE * view.settings.density + 0.5).floor().clamp(0.0, 4096.0);
        let size = pxf(unscaled.trunc() * self.settings.scaling.clamp(0.5, 20.0));
        Slots {
            image: &self.hotbar_image,
            selected_image: &self.hotbar_selected_image,
            size,
            padding: size / 12,
            scale: self.scale_factor(view),
            places: None,
        }
    }

    pub(super) fn draw_elements(&self, p: &mut Painter, view: &View, state: &HudState) {
        let minimap = (state.protocol < 44 && self.flags & hud_flags::MINIMAP != 0).then(legacy_minimap);
        let hotbar = (state.protocol < 46 && self.flags & hud_flags::HOTBAR != 0).then(legacy_hotbar);
        let mut elements: Vec<&HudElement> = self.elements().chain(&minimap).chain(&hotbar).collect();
        elements.sort_by_key(|e| e.z_index);

        let screen = Hud::screen(view);
        for e in elements {
            if !self.show_hud && e.hideable {
                continue;
            }
            let at = IVec2::new(
                px((f64::from(e.pos.x * screen.x) + 0.5).floor()),
                px((f64::from(e.pos.y * screen.y) + 0.5).floor()),
            );
            match e.kind {
                HudKind::Text => self.text_element(p, view, e, at),
                HudKind::Statbar => self.statbar(p, view, e, at),
                HudKind::Inventory => {
                    let list = view
                        .ctx
                        .inventory(&ruanti_types::InventoryLocation::CurrentPlayer)
                        .and_then(|i| i.list(&e.text));
                    self.slots(view).draw_row(
                        p,
                        &Row {
                            at,
                            offset: whole(e.offset.x, e.offset.y),
                            count: e.number as i32,
                            first: 0,
                            align: e.align,
                            selected: e.item.into(),
                            dir: e.dir,
                            list,
                        },
                    );
                }
                HudKind::Waypoint => self.waypoint(p, view, state, e),
                HudKind::ImageWaypoint => {
                    if let Some(at) = waypoint_pos(view, state, e.world_pos) {
                        self.image_element(p, view, e, at);
                    }
                }
                HudKind::Image => self.image_element(p, view, e, at),
                // A compass or minimap without a size ends the whole HUD in Luanti too.
                HudKind::Compass => {
                    if !self.compass(p, view, state, e, at) {
                        return;
                    }
                }
                HudKind::Minimap => {
                    if state.minimap && !self.minimap(p, view, e, at) {
                        return;
                    }
                }
                HudKind::Hotbar => self.hotbar(p, view, state, e, at),
            }
        }
    }

    fn text_element(&self, p: &mut Painter, view: &View, e: &HudElement, at: IVec2) {
        let fonts = view.fonts;
        let mut size = fonts.default_size(false);
        if e.size.x > 0.0 {
            size = (size as f32 * e.size.x).min(1000.0) as u32;
        }
        let style = FontStyle { bold: e.style & 1 != 0, italic: e.style & 2 != 0, mono: e.style & 4 != 0 };
        let font = fonts.font(FontSpec { size: Some(size), style });

        let mut color = Color(e.number);
        if color.a() == 0 {
            color = color.with_alpha(255);
        }
        let text = EnrichedString::with_color(&unescape(&e.text), color, view.ctx.translations());
        if text.is_empty() {
            return;
        }
        let height = fonts.dimension(font, text.chars().iter().copied()).y;
        let align_y = px((f64::from(e.align.y) - 1.0) * f64::from(height / 2));
        let scale = self.scale_factor(view);
        let offset = whole(e.offset.x * scale, e.offset.y * scale);

        let mut y = align_y;
        for line in text.lines() {
            let line_size = fonts.dimension(font, line.chars().iter().copied());
            let x = px((f64::from(e.align.x) - 1.0) * f64::from(line_size.x / 2));
            p.text(font, &line, at + IVec2::new(x, y) + offset, None);
            y += line_size.y;
        }
    }

    fn image_element(&self, p: &mut Painter, view: &View, e: &HudElement, at: IVec2) {
        let Some(image) = texture_size(p, &e.text) else { return };
        let scale = self.scale_factor(view);
        let screen = Hud::screen(view);
        let mut size = whole(image.x as f32 * e.scale.x * scale, image.y as f32 * e.scale.y * scale);
        if e.scale.x < 0.0 {
            size.x = percent(e.scale.x, screen.x);
        }
        if e.scale.y < 0.0 {
            size.y = percent(e.scale.y, screen.y);
        }
        let min = at + aligned(e.align, size) + whole(e.offset.x * scale, e.offset.y * scale);
        p.image(&e.text, IRect::from_size(min, size), None, WHITE, None);
    }

    fn statbar(&self, p: &mut Painter, view: &View, e: &HudElement, at: IVec2) {
        let Some(src) = texture_size(p, &e.text) else { return };
        let background = (!e.text2.is_empty() && texture_size(p, &e.text2).is_some()).then_some(&*e.text2);
        let scale = self.scale_factor(view);
        let base = if e.size == Vec2::ZERO { src.as_vec2() } else { e.size };
        let dst = whole(base.x * scale, base.y * scale);
        if dst.x <= 0 || dst.y <= 0 {
            return;
        }
        let offset = whole(e.offset.x, e.offset.y);
        let mut pos = at + whole(offset.x as f32 * scale, offset.y as f32 * scale);
        let dir = match e.dir {
            RIGHT_LEFT => IVec2::new(-1, 0),
            TOP_BOTTOM => IVec2::new(0, 1),
            BOTTOM_TOP => IVec2::new(0, -1),
            _ => IVec2::new(1, 0),
        };
        // The half of a picture that lies towards the start of the bar.
        let half = |size: IVec2, dir: IVec2| {
            let extent = size - dir.abs() * size / 2;
            let min = IVec2::new(
                if dir.x == -1 { size.x / 2 } else { 0 },
                if dir.y == -1 { size.y / 2 } else { 0 },
            );
            IRect::from_size(min, extent)
        };
        let step = dir * dst;
        let (number, max) = (e.number as i32, e.item as i32);
        let full = IRect::from_size(IVec2::ZERO, dst);
        let mut piece = |texture: &str, part: IRect, src: Option<IRect>, pos: IVec2| {
            p.image(texture, part.offset(pos), src, WHITE, None);
        };

        for _ in 0..(number / 2).min(MAX_PIECES) {
            piece(&e.text, full, None, pos);
            pos = pos.saturating_add(step);
        }
        if number % 2 == 1 {
            piece(&e.text, half(dst, dir), Some(half(src, dir)), pos);
            if let Some(background) = background
                && max > number
            {
                piece(background, half(dst, -dir), Some(half(src, -dir)), pos);
                pos = pos.saturating_add(step);
            }
        }
        if let Some(background) = background
            && max > number
        {
            let start = number / 2 + i32::from(number % 2 == 1);
            for _ in start..(max / 2).min(MAX_PIECES) {
                piece(background, full, None, pos);
                pos = pos.saturating_add(step);
            }
            if max % 2 == 1 {
                // These rectangles only exist when some count is odd, which this is.
                piece(background, half(dst, dir), Some(half(src, dir)), pos);
            }
        }
    }

    fn waypoint(&self, p: &mut Painter, view: &View, state: &HudState, e: &HudElement) {
        let Some(mut pos) = waypoint_pos(view, state, e.world_pos) else { return };
        pos = pos.saturating_add(whole(e.offset.x, e.offset.y));
        let color = Color(e.number).with_alpha(255);
        let font = view.fonts.default_font();
        let line = view.fonts.line_height(font);
        let shown = |s: &str| strip_escapes(&translate_string(s, view.ctx.translations()));
        let width = |s: &str| view.fonts.width(font, s.chars());

        // `item` is the precision plus 1, or 0 for the default of 10.
        let precision = if e.item == 0 { 10.0 } else { e.item as f32 - 1.0 };
        let name = shown(&e.name);
        let height = if precision > 0.0 { 2 } else { 1 } * line;
        pos.y = px(f64::from(pos.y) + (f64::from(e.align.y) - 1.0) * f64::from(height) / 2.0);
        let x = |width: i32| pos.x + px((f64::from(e.align.x) - 1.0) * f64::from(width) / 2.0);
        p.plain_text(font, &name, IVec2::new(x(width(&name)), pos.y), color, None);
        if precision > 0.0 {
            let distance = (state.player_pos / BS).distance(e.world_pos);
            let rounded = (precision * distance).floor() / precision;
            let text = shown(&format!("{}{}", c_float(rounded), e.text));
            p.plain_text(font, &text, IVec2::new(x(width(&text)), pos.y + line), color, None);
        }
    }

    /// False when the element has no size.
    fn compass(&self, p: &mut Painter, view: &View, state: &HudState, e: &HudElement, at: IVec2) -> bool {
        let Some(image) = texture_size(p, &e.text) else { return true };
        let screen = Hud::screen(view);
        let mut size = whole(e.size.x, e.size.y);
        if e.size.x < 0.0 {
            size.x = percent(e.size.x, screen.x);
        }
        if e.size.y < 0.0 {
            size.y = percent(e.size.y, screen.y);
        }
        if size.x <= 0 || size.y <= 0 {
            return false;
        }
        // Irrlicht's heading runs the other way round than Luanti's yaw.
        let heading = (-state.camera_yaw).rem_euclid(360.0);
        let angle = ((-heading) as i32).wrapping_add(e.number as i32) % 360;
        // Unlike other elements the compass ignores the display density here.
        let scaling = self.settings.scaling.clamp(0.5, 20.0);
        let rect = IRect::from_size(
            at + aligned(e.align, size) + whole(e.offset.x * scaling, e.offset.y * scaling),
            size,
        );
        match e.dir {
            0 | 1 => {
                let degrees = if e.dir == 0 { angle } else { -angle } as f32;
                let cmd = DrawCmd::Image {
                    texture: e.text.clone(),
                    rect: rect.into(),
                    src: None,
                    tint: WHITE,
                    rotation: degrees,
                };
                p.command(cmd, rect, None);
            }
            2 | 3 => {
                let angle = if e.dir == 2 { angle } else { -angle };
                let tile = whole(
                    rect.height() as f32 * e.scale.x * image.x as f32 / image.y as f32,
                    rect.height() as f32 * e.scale.y,
                );
                if tile.x <= 0 || tile.y <= 0 {
                    return true;
                }
                let min = rect.min + (rect.size() - tile) / 2;
                let shift = (i64::from(angle) * i64::from(tile.x) / 360) as i32;
                let mut x = min.x.saturating_add(shift);
                // Skip straight to the tile that covers the left edge.
                if x > rect.min.x {
                    x -= (x - rect.min.x + tile.x - 1) / tile.x * tile.x;
                } else {
                    x += (rect.min.x - x) / tile.x * tile.x;
                }
                let right = rect.max.x.min(view.screen.x as i32);
                for _ in 0..MAX_PIECES {
                    let to = IRect::from_size(IVec2::new(x, min.y), tile);
                    p.image(&e.text, to, None, WHITE, Some(rect));
                    x = x.saturating_add(tile.x);
                    if x >= right {
                        break;
                    }
                }
            }
            _ => {}
        }
        true
    }

    /// False when the element has no size.
    fn minimap(&self, p: &mut Painter, view: &View, e: &HudElement, at: IVec2) -> bool {
        let scale = self.scale_factor(view);
        let screen = Hud::screen(view);
        let mut size = whole(e.size.x * scale, e.size.y * scale);
        // Only one of the two may be a percentage, so that the map stays square.
        if e.size.x < 0.0 {
            size = IVec2::splat(percent(e.size.x, screen.x));
        } else if e.size.y < 0.0 {
            size = IVec2::splat(percent(e.size.y, screen.y));
        }
        if size.x <= 0 || size.y <= 0 {
            return false;
        }
        let min = at + aligned(e.align, size) + whole(e.offset.x * scale, e.offset.y * scale);
        let rect = IRect::from_size(min, size);
        p.command(DrawCmd::Minimap { rect: rect.into() }, rect, None);
        true
    }

    fn hotbar(&self, p: &mut Painter, view: &View, state: &HudState, e: &HudElement, at: IVec2) {
        let Some(list) = Hud::main_list(view) else { return };
        let slots = Slots { places: Some(&self.hotbar_places), ..self.slots(view) };
        let count = i32::from(self.hotbar_len(list.items.len()));
        let selected = i64::from(state.wield_index.min(count as u16)) + 1;
        let row = |at: IVec2, count: i32, first: i32| Row {
            at,
            offset: whole(e.offset.x, e.offset.y),
            count,
            first,
            align: e.align,
            selected,
            dir: e.dir,
            list: Some(list),
        };
        let width = count * (slots.size + slots.padding * 2);
        if width as f32 / view.screen.x as f32 <= self.settings.hotbar_max_width {
            slots.draw_row(p, &row(at, count, 0));
        } else {
            let upper = at - IVec2::new(0, slots.size + slots.padding);
            slots.draw_row(p, &row(upper, count / 2, 0));
            slots.draw_row(p, &row(at, count, count / 2));
        }
    }
}
