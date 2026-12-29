use super::{Event, Place, ScrollBar, Widget};
use crate::event::{Key, KeyEvent, Mouse, MouseButton};
use crate::geom::IRect;
use crate::paint::{Align, Env, Painter};
use crate::skin;
use crate::text::EnrichedString;
use ruanti_types::IVec2;

/// The choices of a combo box: one selectable line of text each.
#[derive(Clone, Debug)]
pub struct ListBox {
    items: Vec<EnrichedString>,
    selected: Option<usize>,
    bar: ScrollBar,
    selecting: bool,
    last_select: u64,
    /// What was typed lately, to jump to the item starting with it.
    typed: Vec<char>,
    last_typed: Option<u64>,
}

impl ListBox {
    pub fn new(items: Vec<EnrichedString>) -> Self {
        ListBox {
            items,
            selected: None,
            bar: ScrollBar::new(false),
            selecting: false,
            last_select: 0,
            typed: vec![],
            last_typed: None,
        }
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub(super) fn bar_held(&self) -> bool {
        self.bar.dragging()
    }

    pub fn row_height(env: &Env) -> i32 {
        env.fonts.line_height(env.fonts.default_font()) + 4
    }

    fn total(&self, env: &Env) -> i32 {
        Self::row_height(env).saturating_mul(self.items.len().min(1 << 20) as i32)
    }

    fn layout(&mut self, env: &Env, r: IRect) {
        let h = Self::row_height(env);
        self.bar.set_max((self.total(env) - r.height()).max(0));
        self.bar.set_steps(h, 2 * h);
    }

    fn bar_place(&self, env: &Env, at: Place) -> Option<Place> {
        (self.total(env) > at.rect.height())
            .then(|| at.part(at.rect.with(|r| r.min.x = r.max.x - env.skin.scrollbar_size)))
    }

    pub fn select(&mut self, env: &Env, r: IRect, index: Option<usize>) {
        self.layout(env, r);
        self.selected = index.filter(|i| *i < self.items.len());
        self.last_select = env.now;
        let h = Self::row_height(env);
        let top = self.selected.map_or(self.total(env), |i| i as i32 * h) - self.bar.pos();
        if top < 0 {
            self.bar.set_pos(self.bar.pos() + top);
        } else if top > r.height() - h {
            self.bar.set_pos(self.bar.pos() + top - r.height() + h);
        }
    }

    fn select_at(&mut self, env: &Env, r: IRect, y: i32) -> Event {
        let row = (y - r.min.y - 1 + self.bar.pos()) / Self::row_height(env).max(1);
        // Below the last item the first one is taken, as in Irrlicht.
        let index = usize::try_from(row).ok().filter(|i| *i < self.items.len()).unwrap_or(0);
        let again = self.selected == Some(index) && env.now < self.last_select + 500;
        self.select(env, r, Some(index));
        if again { Event::Again } else { Event::Changed }
    }

    fn starts_with(&self, i: usize, typed: &[char]) -> bool {
        let text = self.items[i].chars();
        let lower = |c: &char| c.to_ascii_lowercase();
        text.len() >= typed.len() && text.iter().map(lower).zip(typed.iter().map(lower)).all(|(a, b)| a == b)
    }
}

impl Widget for ListBox {
    fn mouse(&mut self, env: &Env, at: Place, ev: Mouse, out: &mut Vec<Event>) -> bool {
        self.layout(env, at.rect);
        if let Some(bar) = self.bar_place(env, at)
            && (self.bar.dragging() || bar.contains(ev.pos()))
            && !matches!(ev, Mouse::Wheel { .. })
        {
            self.bar.mouse(env, bar, ev, &mut vec![]);
            return true;
        }
        match ev {
            Mouse::Wheel { up, .. } => {
                let step = Self::row_height(env) / 2;
                self.bar.set_pos(self.bar.pos() + if up < 0.0 { step } else { -step });
            }
            Mouse::Down { button: MouseButton::Left, .. } => self.selecting = true,
            Mouse::Up { button: MouseButton::Left, pos } => {
                self.selecting = false;
                if at.contains(pos) {
                    out.push(self.select_at(env, at.rect, pos.y));
                }
            }
            // The selection follows the pointer.
            Mouse::Move { pos, .. } if at.contains(pos) => {
                self.select_at(env, at.rect, pos.y);
            }
            _ => return false,
        }
        true
    }

    fn key(&mut self, env: &Env, at: Place, ev: &KeyEvent, out: &mut Vec<Event>) -> bool {
        if !ev.pressed {
            if ev.activates() {
                out.push(Event::Again);
            }
            return ev.activates();
        }
        let page = at.rect.height() / Self::row_height(env).max(1);
        let old = self.selected.map_or(-1, |i| i as i32);
        let last = self.items.len() as i32 - 1;
        let new = match ev.key {
            Key::Down => old + 1,
            Key::Up => old - 1,
            Key::Home => 0,
            Key::End => last,
            Key::PageDown => old + page,
            Key::PageUp => old - page,
            Key::Tab => return false,
            _ => {
                let Some(ch) = ev.ch else { return false };
                let recent = self.last_typed.replace(env.now).is_some_and(|t| env.now - t < 500);
                if !recent {
                    self.typed = vec![ch];
                } else if self.typed != [ch] {
                    self.typed.push(ch);
                }
                if self.typed.len() > 1
                    && self.selected.is_some_and(|i| self.starts_with(i, &self.typed))
                {
                    return true;
                }
                let start = self.selected.map_or(0, |i| i + 1);
                let n = self.items.len();
                let found = (start..n).chain(0..start.min(n)).find(|i| self.starts_with(*i, &self.typed));
                if found.is_some() {
                    self.select(env, at.rect, found);
                }
                return true;
            }
        };
        self.select(env, at.rect, usize::try_from(new.max(0).min(last)).ok());
        true
    }

    fn blur(&mut self) {
        self.selecting = false;
        self.bar.blur();
    }

    fn tick(&mut self, env: &Env, at: Place, _: &mut Vec<Event>) {
        self.layout(env, at.rect);
        if let Some(bar) = self.bar_place(env, at) {
            self.bar.tick(env, bar, &mut vec![]);
        }
    }

    fn draw(&self, p: &mut Painter, at: Place, _: bool) {
        let bar = self.bar_place(&p.env, at);
        skin::sunken_pane(p, at.rect, Some(skin::HIGH_LIGHT_3D), true, Some(at.clip));
        let inner = at.rect.shrink(1).with(|r| {
            if let Some(b) = bar {
                r.max.x = b.rect.min.x;
            }
        });
        let clip = Some(at.clip.clip(inner));
        let h = Self::row_height(&p.env);
        let font = p.env.fonts.default_font();
        let first = self.bar.pos() / h.max(1);
        let rows = at.rect.height() / h.max(1) + 2;
        for (i, item) in self.items.iter().enumerate().skip(first as usize).take(rows as usize) {
            let min = IVec2::new(inner.min.x, at.rect.min.y + i as i32 * h - self.bar.pos());
            let r = IRect::from_size(min, IVec2::new(inner.width(), h));
            if self.selected == Some(i) {
                p.fill(r, skin::HIGH_LIGHT, clip);
            }
            let text = r.with(|r| r.min.x += 6);
            p.text_in(font, item, text, (Align::Start, Align::Center), clip);
        }
        if let Some(bar) = bar {
            self.bar.draw(p, bar, false);
        }
    }
}
