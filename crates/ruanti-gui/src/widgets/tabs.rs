use super::{Event, Place, Widget};
use crate::event::{Mouse, MouseButton};
use crate::geom::IRect;
use crate::paint::{Align, Env, Painter};
use crate::skin::{self, Icon, PaneColors};
use crate::text::EnrichedString;
use ruanti_types::{Color, IVec2};

/// A row of tabs. The widget is as high as the tabs; their pages are not its business.
#[derive(Clone, Debug)]
pub struct Tabs {
    tabs: Vec<EnrichedString>,
    active: usize,
    /// First tab shown when they do not all fit.
    first: usize,
    pressed: Option<Icon>,
    pub color: Color,
    pub border: bool,
}

/// Space around the text of a tab, both sides together.
const EXTRA_WIDTH: i32 = 20;

impl Tabs {
    pub fn new(tabs: Vec<EnrichedString>) -> Self {
        Tabs { tabs, active: 0, first: 0, pressed: None, color: Color::WHITE, border: true }
    }

    pub fn active(&self) -> usize {
        self.active
    }
    pub fn len(&self) -> usize {
        self.tabs.len()
    }
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    fn width(&self, env: &Env, i: usize) -> i32 {
        env.fonts.width(env.fonts.default_font(), self.tabs[i].chars().iter().copied()) + EXTRA_WIDTH
    }

    /// The two buttons that scroll through the tabs.
    fn arrows(&self, env: &Env, r: IRect) -> [(Icon, IRect); 2] {
        let (h, size) = (r.height(), env.skin.window_button_width.min(r.height()));
        let height = if h >= 2 { h - 2 } else { h };
        let x = r.max.x - (2.5 * size as f32) as i32 - 1;
        let y = r.min.y + 2 + h / 2 - height / 2;
        let at = |x| IRect::from_size(IVec2::new(x, y), IVec2::new(size, height));
        [(Icon::Left, at(x)), (Icon::Right, at(x + size + 1))]
    }

    /// Whether tabs from `start` on reach past `right`.
    fn overflows(&self, env: &Env, r: IRect, start: usize, right: i32) -> Result<i32, ()> {
        let mut x = r.min.x + 2;
        for i in start..self.tabs.len() {
            x += self.width(env, i);
            if x > right {
                return Err(());
            }
        }
        Ok(x)
    }

    fn scrolls(&self, env: &Env, r: IRect) -> bool {
        self.first > 0 || self.overflows(env, r, 0, r.max.x).is_err()
    }

    /// Where the visible tabs are, and whether some are missing at the end.
    fn place(&self, env: &Env, r: IRect) -> (Vec<(usize, IRect)>, bool) {
        let right = self.scrolls(env, r).then(|| self.arrows(env, r)[0].1.min.x - 2);
        let mut x = r.min.x + 2;
        let mut out = vec![];
        for i in self.first..self.tabs.len() {
            let mut w = self.width(env, i);
            let cut = right.is_some_and(|right| right - x < w);
            if let Some(right) = right.filter(|_| cut) {
                w = right - x;
            }
            out.push((i, IRect::new(x, r.min.y + 2, x + w, r.max.y + 2)));
            if cut {
                return (out, true);
            }
            x += w;
        }
        (out, false)
    }

    /// Make a tab the active one and scroll to it. Returns whether it is a new one.
    pub fn activate(&mut self, env: &Env, r: IRect, tab: usize) -> bool {
        if tab >= self.tabs.len() {
            return false;
        }
        let changed = self.active != tab;
        self.active = tab;
        if self.scrolls(env, r) {
            self.first = self.scroll_for_active(env, r);
        }
        changed
    }

    /// Scroll so that the active tab is near the middle without wasting space.
    fn scroll_for_active(&self, env: &Env, r: IRect) -> usize {
        let (left, right) = (r.min.x + 2, self.arrows(env, r)[0].1.min.x - 2);
        let mut center = (left + right) / 2;
        let mut i = self.active;
        while i > 0 {
            let w = self.width(env, i);
            let w = if i == self.active { w / 2 } else { w };
            if center - w < left {
                break;
            }
            center -= w;
            i -= 1;
        }
        if i == 0 {
            return 0;
        }
        let Ok(mut end) = self.overflows(env, r, i, right) else { return i };
        i -= 1;
        while i > 0 {
            end += self.width(env, i);
            if end > right {
                break;
            }
            i -= 1;
        }
        i + 1
    }

    /// Go to the next or previous tab, around the ends.
    pub fn cycle(&mut self, env: &Env, r: IRect, back: bool) -> bool {
        let n = self.tabs.len();
        n > 0 && self.activate(env, r, (self.active + if back { n - 1 } else { 1 }) % n)
    }
}

impl Widget for Tabs {
    fn mouse(&mut self, env: &Env, at: Place, ev: Mouse, out: &mut Vec<Event>) -> bool {
        let arrows = self.scrolls(env, at.rect).then(|| self.arrows(env, at.rect));
        let arrow = arrows.and_then(|a| a.into_iter().find(|a| a.1.contains(ev.pos())));
        match ev {
            Mouse::Down { button: MouseButton::Left, .. } => {
                self.pressed = arrow.map(|a| a.0);
                arrow.is_some()
            }
            Mouse::Up { button: MouseButton::Left, pos } => {
                let pressed = self.pressed.take();
                if let Some((icon, _)) = arrow {
                    if pressed == Some(icon) {
                        let more = self.place(env, at.rect).1;
                        match icon {
                            Icon::Left => self.first = self.first.saturating_sub(1),
                            _ if more => self.first = (self.first + 1).min(self.tabs.len() - 1),
                            _ => {}
                        }
                    }
                    return true;
                }
                if !at.contains(pos) {
                    return false;
                }
                let hit = self.place(env, at.rect).0.into_iter().find(|(_, r)| r.contains(pos));
                let Some((tab, _)) = hit else { return false };
                if self.activate(env, at.rect, tab) {
                    out.push(Event::Changed);
                }
                true
            }
            _ => false,
        }
    }

    fn blur(&mut self) {
        self.pressed = None;
    }

    fn draw(&self, p: &mut Painter, at: Place, _: bool) {
        let (r, clip) = (at.rect, Some(at.clip));
        if self.tabs.is_empty() {
            p.fill(r, skin::HIGH_LIGHT_3D, clip);
        }
        let env = p.env;
        let colors = PaneColors::default();
        let font = env.fonts.default_font();
        let label = |p: &mut Painter, i: usize, r: IRect| {
            let mut text = self.tabs[i].clone();
            text.set_default_color(self.color);
            p.text_in(font, &text, r, (Align::Center, Align::Center), Some(at.clip.clip(r)));
        };
        let (tabs, more) = self.place(&env, r);
        for (i, tab) in tabs.iter().filter(|t| t.0 != self.active) {
            skin::tab_button(p, *tab, &colors, clip);
            label(p, *i, *tab);
        }
        // The line under the tabs has a gap at the active one.
        let line = |x0, x1| IRect::new(x0, r.max.y + 1, x1, r.max.y + 2);
        if let Some((i, tab)) = tabs.iter().find(|t| t.0 == self.active) {
            let front = IRect::new(tab.min.x - 2, tab.min.y - 2, tab.max.x + 2, tab.max.y);
            skin::tab_button(p, front, &colors, clip);
            label(p, *i, front);
            p.fill(line(r.min.x, tab.min.x - 1), skin::HIGH_LIGHT_3D, clip);
            p.fill(line(tab.max.x, r.max.x), skin::HIGH_LIGHT_3D, clip);
        } else {
            p.fill(line(r.min.x, r.max.x), skin::HIGH_LIGHT_3D, clip);
        }
        if self.border {
            p.fill(r.with(|r| r.min.y = r.max.y - 1), skin::SHADOW, clip);
        }
        if self.scrolls(&env, r) {
            let enabled = [self.first > 0, more];
            for ((icon, r), enabled) in self.arrows(&env, r).into_iter().zip(enabled) {
                skin::button_pane(p, r, self.pressed == Some(icon), &colors, clip);
                let color = if enabled { skin::WINDOW_SYMBOL } else { skin::GRAY_WINDOW_SYMBOL };
                skin::icon(p, icon, r.center(), env.skin.icon_scale(), color, clip);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::testing::*;

    fn tabs(n: usize) -> Tabs {
        Tabs::new((0..n).map(|i| EnrichedString::plain(&format!("Tab {i}"))).collect())
    }

    #[test]
    fn clicking() {
        let mut t = tabs(3);
        let at = Place::free(IRect::new(10, 100, 400, 130));
        let w = t.width(&env(0), 0);
        let mut out = vec![];
        t.mouse(&env(0), at, up(12 + w + 5, 110), &mut out);
        assert_eq!((t.active(), out.len()), (1, 1));
        // The active one again; then beside all tabs.
        assert!(t.mouse(&env(0), at, up(12 + w + 5, 110), &mut out));
        assert!(!t.mouse(&env(0), at, up(390, 110), &mut out));
        assert_eq!(out.len(), 1);
        assert!(t.cycle(&env(0), at.rect, false) && t.cycle(&env(0), at.rect, false));
        assert_eq!(t.active(), 0);
        assert!(t.cycle(&env(0), at.rect, true));
        assert_eq!(t.active(), 2);
    }

    #[test]
    fn scrolling() {
        let mut t = tabs(30);
        let at = Place::free(IRect::new(0, 0, 300, 30));
        assert!(t.scrolls(&env(0), at.rect));
        t.activate(&env(0), at.rect, 20);
        let shown = |t: &Tabs| t.place(&env(0), at.rect).0.iter().map(|x| x.0).collect::<Vec<_>>();
        assert!(shown(&t).contains(&20));
        let first = t.first;
        let right = t.arrows(&env(0), at.rect)[1].1.center();
        t.mouse(&env(0), at, down(right.x, right.y), &mut vec![]);
        t.mouse(&env(0), at, up(right.x, right.y), &mut vec![]);
        assert_eq!(t.first, first + 1);
        t.activate(&env(0), at.rect, 29);
        let (all, more) = t.place(&env(0), at.rect);
        assert!(!more && all.last().unwrap().0 == 29);
    }
}
