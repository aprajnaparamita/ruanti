use super::{Event, Place, Widget};
use crate::event::{Key, KeyEvent, Mouse, MouseButton};
use crate::geom::IRect;
use crate::paint::{Env, Painter};
use crate::skin::{self, Icon, PaneColors};
use ruanti_types::IVec2;

/// Whether a scroll bar has buttons at its ends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Arrows {
    Hide,
    Show,
    /// Only when the bar is long enough.
    #[default]
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    /// The thumb, and how far from its start.
    Thumb(i32),
    Up,
    Down,
}

/// Geometry that follows from the rectangle and the values.
struct Track {
    /// Length of one arrow button.
    border: i32,
    /// Length of the thumb and its centre, from the start of the bar.
    thumb: i32,
    center: i32,
}

#[derive(Clone, Debug)]
pub struct ScrollBar {
    horizontal: bool,
    pub arrows: Arrows,
    min: i32,
    max: i32,
    pos: i32,
    target: Option<i32>,
    small_step: i32,
    large_step: i32,
    /// Size of the scrolled contents, which sets the size of the thumb.
    pub page_size: Option<i32>,
    held: Option<Held>,
    /// How long an arrow has been held.
    auto_ms: u64,
    last_tick: Option<u64>,
}

/// Limits what sums of positions and steps can reach.
const LIMIT: i32 = i32::MAX / 4;

impl ScrollBar {
    pub fn new(horizontal: bool) -> Self {
        ScrollBar {
            horizontal,
            arrows: Arrows::Auto,
            min: 0,
            max: 100,
            pos: 0,
            target: None,
            small_step: 10,
            large_step: 50,
            page_size: None,
            held: None,
            auto_ms: 0,
            last_tick: None,
        }
    }

    pub fn horizontal(&self) -> bool {
        self.horizontal
    }
    pub fn pos(&self) -> i32 {
        self.pos
    }
    /// Where a smooth movement will end.
    pub fn target(&self) -> i32 {
        self.target.map_or(self.pos, |t| t.clamp(self.min, self.max))
    }
    pub fn min(&self) -> i32 {
        self.min
    }
    pub fn max(&self) -> i32 {
        self.max
    }
    pub fn small_step(&self) -> i32 {
        self.small_step
    }

    /// Non-positive steps select the default.
    pub fn set_steps(&mut self, small: i32, large: i32) {
        self.small_step = if small > 0 { small.min(LIMIT) } else { 10 };
        self.large_step = if large > 0 { large.min(LIMIT) } else { 50 };
    }

    pub fn set_max(&mut self, max: i32) {
        self.max = max.clamp(-LIMIT, LIMIT);
        self.min = self.min.min(self.max);
        self.pos = self.pos.clamp(self.min, self.max);
    }

    pub fn set_min(&mut self, min: i32) {
        self.min = min.clamp(-LIMIT, LIMIT);
        self.max = self.max.max(self.min);
        self.pos = self.pos.clamp(self.min, self.max);
    }

    pub fn set_pos(&mut self, pos: i32) {
        self.pos = pos.clamp(self.min, self.max);
        self.target = None;
    }

    fn set_and_send(&mut self, pos: i32, out: &mut Vec<Event>) {
        let old = self.pos;
        self.set_pos(pos);
        if self.pos != old {
            out.push(Event::Changed);
        }
    }

    /// Move to a position, smoothly if the settings say so.
    pub fn scroll_to(&mut self, env: &Env, pos: i32, out: &mut Vec<Event>) {
        if env.skin.smooth_scroll {
            let pos = pos.clamp(self.min, self.max);
            self.target = (self.pos != pos).then_some(pos);
        } else {
            self.set_and_send(pos, out);
        }
    }

    /// Length and thickness of the bar.
    fn extent(&self, r: IRect) -> (i32, i32) {
        if self.horizontal { (r.width(), r.height()) } else { (r.height(), r.width()) }
    }

    fn range(&self) -> f32 {
        (self.max - self.min) as f32
    }

    fn track(&self, r: IRect) -> Track {
        let (len, thick) = self.extent(r);
        let border = match self.arrows {
            Arrows::Hide => 0,
            Arrows::Show => thick,
            Arrows::Auto if len < thick.saturating_mul(4) => 0,
            Arrows::Auto => thick,
        };
        let area = (len - border * 2).max(0);
        let mut thumb = 0;
        if let Some(page) = self.page_size.filter(|p| *p >= 0) {
            thumb = (area as f32 * (area + border * 2) as f32 / page as f32) as i32;
        }
        let thumb = thumb.min(area).max(thick.min(len / 2).min(area));
        let f = if self.min == self.max { 1.0 } else { (area - thumb) as f32 / self.range() };
        let center = ((self.pos - self.min) as f32 * f + thumb as f32 * 0.5) as i32 + border;
        Track { border, thumb, center }
    }

    /// The part of the bar between two distances from its start.
    fn section(&self, r: IRect, from: i32, to: i32) -> IRect {
        if self.horizontal {
            IRect::new(r.min.x + from, r.min.y, r.min.x + to, r.max.y)
        } else {
            IRect::new(r.min.x, r.min.y + from, r.max.x, r.min.y + to)
        }
    }

    fn thumb_rect(&self, r: IRect) -> IRect {
        if self.min == self.max {
            return r;
        }
        let t = self.track(r);
        let start = t.center - t.thumb / 2;
        self.section(r, start, start + t.thumb)
    }

    fn along(&self, r: IRect, p: IVec2) -> i32 {
        if self.horizontal { p.x - r.min.x } else { p.y - r.min.y }
    }

    /// The value for the thumb's centre being under the pointer.
    fn value_at(&self, r: IRect, p: IVec2, offset: i32) -> i32 {
        let t = self.track(r);
        let occupied = 2 * t.border + t.thumb;
        let len = self.extent(r).0 - occupied;
        let p = self.along(r, p) - occupied / 2 - offset;
        if len == 0 {
            return if p > 0 { self.max } else { self.min };
        }
        ((p as f32 * self.range() / len as f32) as i32).saturating_add(self.min)
    }

    fn buttons(&self, r: IRect) -> Option<(IRect, IRect)> {
        let b = self.track(r).border;
        let len = self.extent(r).0;
        (b > 0).then(|| (self.section(r, 0, b), self.section(r, len - b, len)))
    }

    /// Whether the user is moving the thumb.
    pub fn dragging(&self) -> bool {
        self.held.is_some()
    }
}

impl Widget for ScrollBar {
    fn mouse(&mut self, env: &Env, at: Place, ev: Mouse, out: &mut Vec<Event>) -> bool {
        match ev {
            Mouse::Down { pos, button: MouseButton::Left, .. } => {
                if !at.contains(pos) {
                    return false;
                }
                if let Some((up, down)) = self.buttons(at.rect) {
                    for (r, held) in [(up, Held::Up), (down, Held::Down)] {
                        if r.contains(pos) {
                            if self.min != self.max {
                                self.held = Some(held);
                                self.auto_ms = 0;
                            }
                            return true;
                        }
                    }
                }
                let t = self.track(at.rect);
                let thumb = self.thumb_rect(at.rect);
                let grab = if thumb.contains(pos) {
                    self.along(at.rect, pos) - self.along(at.rect, thumb.min)
                } else {
                    // A click beside the thumb moves it there.
                    self.set_and_send(self.value_at(at.rect, pos, 0), out);
                    t.thumb / 2
                };
                self.held = Some(Held::Thumb(grab));
                true
            }
            Mouse::Up { button: MouseButton::Left, pos } => {
                if let Some(Held::Thumb(grab)) = self.held.take() {
                    let offset = grab - self.track(at.rect).thumb / 2;
                    self.set_and_send(self.value_at(at.rect, pos, offset), out);
                }
                at.contains(pos)
            }
            Mouse::Move { pos, left } => {
                if !left {
                    self.held = None;
                }
                let Some(Held::Thumb(grab)) = self.held else { return false };
                let offset = grab - self.track(at.rect).thumb / 2;
                self.set_and_send(self.value_at(at.rect, pos, offset), out);
                at.contains(pos)
            }
            Mouse::Wheel { up, .. } => {
                let d = if (up < 0.0) == self.horizontal { -1 } else { 1 };
                self.scroll_to(env, self.target() + d * self.small_step, out);
                true
            }
            _ => false,
        }
    }

    fn key(&mut self, env: &Env, _: Place, ev: &KeyEvent, out: &mut Vec<Event>) -> bool {
        let old = self.target();
        let to = match ev.key {
            _ if !ev.pressed => return false,
            Key::Left | Key::Up => old - self.small_step,
            Key::Right | Key::Down => old + self.small_step,
            Key::Home => self.min,
            Key::End => self.max,
            Key::PageUp => old - self.large_step,
            Key::PageDown => old + self.large_step,
            _ => return false,
        };
        self.scroll_to(env, to, out);
        true
    }

    fn blur(&mut self) {
        self.held = None;
    }

    fn tick(&mut self, env: &Env, _: Place, out: &mut Vec<Event>) {
        /// Until the first and between further steps while an arrow is held.
        const DELAY: (u64, u64) = (300, 150);
        let dt = env.now.saturating_sub(self.last_tick.replace(env.now).unwrap_or(env.now));
        if let Some(target) = self.target {
            // Half the way each 1/60 s, all of it when frames are slower than 1/30 s.
            let amount = (0.5 * (dt as f32 / 16.667)).clamp(0.001, 1.0);
            let step = ((target - self.pos) as f32 * amount + 0.5).floor() as i32;
            self.pos = if step == 0 { target } else { self.pos + step }.clamp(self.min, self.max);
            if self.pos == target {
                self.target = None;
            }
            out.push(Event::Changed);
        }
        let dir = match self.held {
            Some(Held::Up) => -1,
            Some(Held::Down) => 1,
            _ => {
                self.auto_ms = 0;
                return;
            }
        };
        let first = self.auto_ms == 0;
        // At least one, since zero marks the start.
        self.auto_ms += dt.max(1);
        if first || self.auto_ms >= DELAY.0 {
            self.scroll_to(env, self.target() + dir * self.small_step, out);
            if !first {
                self.auto_ms -= DELAY.1;
            }
        }
    }

    fn draw(&self, p: &mut Painter, at: Place, _: bool) {
        let clip = Some(at.clip);
        p.fill(at.rect, skin::SCROLLBAR, clip);
        let colors = PaneColors::default();
        if self.min != self.max {
            skin::button_pane(p, self.thumb_rect(at.rect), false, &colors, clip);
        }
        let Some((up, down)) = self.buttons(at.rect) else { return };
        let icons = if self.horizontal { [Icon::Left, Icon::Right] } else { [Icon::Up, Icon::Down] };
        for (r, icon, held) in [(up, icons[0], Held::Up), (down, icons[1], Held::Down)] {
            let pressed = self.held == Some(held);
            let colors = if pressed { colors.map(|c| skin::multiply(c, 0.85)) } else { colors };
            skin::button_pane(p, r, pressed, &colors, clip);
            if self.min != self.max {
                skin::icon(p, icon, r.center(), p.env.skin.icon_scale(), skin::WINDOW_SYMBOL, clip);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::testing::*;

    /// Vertical, 20 wide and 220 high: arrows of 20 and a tray of 180.
    fn bar() -> (ScrollBar, Place) {
        let mut b = ScrollBar::new(false);
        b.set_max(1000);
        (b, Place::free(IRect::new(100, 50, 120, 270)))
    }

    #[test]
    fn geometry() {
        let (mut b, at) = bar();
        // Without a page size the thumb is as long as the bar is thick.
        assert_eq!(b.thumb_rect(at.rect), IRect::new(100, 70, 120, 90));
        b.set_pos(1000);
        assert_eq!(b.thumb_rect(at.rect), IRect::new(100, 230, 120, 250));
        // 180 * 220 / 440
        b.page_size = Some(440);
        assert_eq!(b.thumb_rect(at.rect).height(), 90);
        b.page_size = Some(0);
        assert_eq!(b.thumb_rect(at.rect), IRect::new(100, 70, 120, 250));
        b.arrows = Arrows::Hide;
        assert_eq!(b.thumb_rect(at.rect), at.rect);
        // Too short for arrows, thumb at most half the length.
        let mut b = ScrollBar::new(true);
        b.set_pos(0);
        assert_eq!(b.thumb_rect(IRect::new(0, 0, 30, 20)), IRect::new(0, 0, 15, 20));
    }

    #[test]
    fn mouse() {
        let (mut b, at) = bar();
        let mut out = vec![];
        // The middle of the tray.
        assert!(b.mouse(&env(0), at, down(110, 160), &mut out));
        assert_eq!((b.pos(), out.len()), (500, 1));
        assert!(b.mouse(&env(0), at, Mouse::Move { pos: IVec2::new(110, 176), left: true }, &mut out));
        assert_eq!(b.pos(), 600);
        // Dragging goes on outside.
        b.mouse(&env(0), at, Mouse::Move { pos: IVec2::new(500, 900), left: true }, &mut out);
        assert_eq!(b.pos(), 1000);
        b.mouse(&env(0), at, Mouse::Move { pos: IVec2::new(110, 80), left: false }, &mut out);
        assert_eq!(b.pos(), 1000);
        // Grabbing the thumb does not move it.
        out.clear();
        b.mouse(&env(0), at, down(110, 232), &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn arrows_repeat() {
        let (mut b, at) = bar();
        b.mouse(&env(0), at, down(110, 260), &mut vec![]);
        let mut seen = vec![];
        for now in (0..700).step_by(10) {
            b.tick(&env(now), at, &mut vec![]);
            if seen.last().is_none_or(|(_, p)| *p != b.pos()) {
                seen.push((now, b.pos()));
            }
        }
        assert_eq!(seen, [(0, 10), (300, 20), (450, 30), (600, 40)]);
        b.mouse(&env(0), at, up(110, 260), &mut vec![]);
        assert!(!b.dragging());
    }

    #[test]
    fn smooth() {
        let (mut b, at) = bar();
        let mut e = env(0);
        e.skin.smooth_scroll = true;
        b.tick(&e, at, &mut vec![]);
        b.key(&e, at, &KeyEvent::press(Key::End), &mut vec![]);
        assert_eq!((b.pos(), b.target()), (0, 1000));
        let mut out = vec![];
        e.now = 17;
        b.tick(&e, at, &mut out);
        assert_eq!((b.pos(), out.len()), (510, 1));
        e.now = 1000;
        b.tick(&e, at, &mut out);
        assert_eq!(b.pos(), 1000);
    }

    #[test]
    fn extreme_values() {
        let mut b = ScrollBar::new(false);
        b.set_max(i32::MAX);
        b.set_min(i32::MIN);
        b.set_steps(i32::MAX, i32::MIN);
        for r in [IRect::default(), IRect::new(0, 0, 1, 1), IRect::new(5, 5, -5, -5)] {
            let at = Place::free(r);
            for key in [Key::Up, Key::Down, Key::End, Key::PageDown] {
                b.key(&env(0), at, &KeyEvent::press(key), &mut vec![]);
                b.mouse(&env(0), at, down(0, 0), &mut vec![]);
                b.thumb_rect(r);
            }
        }
    }
}
