use super::{Event, ListBox, Place, Widget};
use crate::event::{Key, KeyEvent, Mouse, MouseButton};
use crate::geom::IRect;
use crate::paint::{Align, Env, Painter};
use crate::skin::{self, Icon, PaneColors};
use crate::text::EnrichedString;
use ruanti_types::IVec2;

/// A drop-down menu.
#[derive(Clone, Debug)]
pub struct ComboBox {
    items: Vec<EnrichedString>,
    selected: Option<usize>,
    /// The open list and where it is.
    list: Option<(ListBox, IRect)>,
    button_down: bool,
}

/// Rows shown at once; the rest is reached by scrolling.
const MAX_ROWS: usize = 5;

impl ComboBox {
    pub fn new(items: Vec<EnrichedString>, selected: Option<usize>) -> Self {
        let selected = selected.filter(|i| *i < items.len()).or((!items.is_empty()).then_some(0));
        ComboBox { items, selected, list: None, button_down: false }
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Where the open list is. It covers other widgets and reaches outside its own.
    pub fn open_list(&self) -> Option<IRect> {
        self.list.as_ref().map(|l| l.1)
    }

    fn open(&mut self, env: &Env, at: Place, screen: IVec2) {
        let rows = self.items.len().clamp(1, MAX_ROWS) as i32;
        let size = IVec2::new(at.rect.width(), rows * ListBox::row_height(env));
        let mut r = IRect::from_size(IVec2::new(at.rect.min.x, at.rect.max.y), size);
        if r.max.y > screen.y {
            r = IRect::from_size(at.rect.min - IVec2::new(0, size.y), size);
        }
        let mut list = ListBox::new(self.items.clone());
        list.select(env, r, self.selected);
        self.list = Some((list, r));
    }

    pub fn close(&mut self) {
        self.list = None;
        self.button_down = false;
    }

    fn toggle(&mut self, env: &Env, at: Place, screen: IVec2) {
        if self.list.is_some() { self.close() } else { self.open(env, at, screen) }
    }

    fn step(&mut self, to: i64, out: &mut Vec<Event>) {
        let last = self.items.len() as i64 - 1;
        let new = usize::try_from(to.clamp(0, last.max(0))).ok().filter(|_| last >= 0);
        if new != self.selected {
            self.selected = new;
            out.push(Event::Changed);
        }
    }

    fn list_events(&mut self, events: Vec<Event>, out: &mut Vec<Event>) {
        if !events.is_empty()
            && let Some((list, _)) = &self.list
        {
            self.selected = list.selected();
            self.close();
            out.push(Event::Changed);
        }
    }

    /// Like [`Widget::mouse`]; `screen` is what the open list has to fit into.
    pub fn mouse_in(&mut self, env: &Env, at: Place, screen: IVec2, ev: Mouse, out: &mut Vec<Event>) -> bool {
        if let Some((list, r)) = &mut self.list {
            let place = Place::free(*r);
            let dragging = list.bar_held();
            if dragging || r.contains(ev.pos()) || !at.contains(ev.pos()) {
                let mut events = vec![];
                let used = list.mouse(env, place, ev, &mut events);
                self.list_events(events, out);
                return used;
            }
        }
        match ev {
            Mouse::Down { button: MouseButton::Left, pos, .. } if at.contains(pos) => {
                if self.list.is_some() {
                    self.button_down = self.button(env, at.rect).contains(pos);
                } else {
                    // Pressing, dragging to an item and letting go selects it.
                    self.open(env, at, screen);
                }
                true
            }
            Mouse::Up { button: MouseButton::Left, pos } if at.contains(pos) => {
                if std::mem::take(&mut self.button_down) && self.button(env, at.rect).contains(pos) {
                    self.close();
                }
                true
            }
            Mouse::Wheel { up, .. } => {
                let old = self.selected;
                self.step(old.map_or(-1, |i| i as i64) + if up < 0.0 { 1 } else { -1 }, out);
                self.selected != old
            }
            ev => at.contains(ev.pos()),
        }
    }

    pub fn key_in(&mut self, env: &Env, at: Place, screen: IVec2, ev: &KeyEvent, out: &mut Vec<Event>) -> bool {
        if let Some((list, r)) = &mut self.list {
            let mut events = vec![];
            if list.key(env, Place::free(*r), ev, &mut events) {
                self.list_events(events, out);
                return true;
            }
        }
        if ev.pressed && ev.key == Key::Escape && self.list.is_some() {
            self.close();
            return true;
        }
        if ev.activates() {
            if !ev.pressed {
                self.toggle(env, at, screen);
            }
            return true;
        }
        if !ev.pressed {
            return false;
        }
        let i = self.selected.map_or(-1, |i| i as i64);
        let to = match ev.key {
            Key::Down => i + 1,
            Key::Up => i - 1,
            Key::Home | Key::PageUp => 0,
            Key::End | Key::PageDown => i64::MAX,
            _ => return false,
        };
        self.step(to, out);
        true
    }

    fn button(&self, env: &Env, r: IRect) -> IRect {
        let w = env.skin.scrollbar_size;
        IRect::new(r.max.x - w - 2, r.min.y + 2, r.max.x - 2, r.max.y - 2)
    }

    /// The open list goes over everything else, so it is drawn separately.
    pub fn draw_list(&self, p: &mut Painter) {
        if let Some((list, r)) = &self.list {
            list.draw(p, Place::free(*r), true);
        }
    }
}

impl Widget for ComboBox {
    fn blur(&mut self) {
        self.close();
    }

    fn tick(&mut self, env: &Env, _: Place, out: &mut Vec<Event>) {
        if let Some((list, r)) = &mut self.list {
            list.tick(env, Place::free(*r), out);
        }
    }

    fn draw(&self, p: &mut Painter, at: Place, focused: bool) {
        let clip = Some(at.clip);
        skin::sunken_pane(p, at.rect, Some(skin::HIGH_LIGHT_3D), true, clip);
        let button = self.button(&p.env, at.rect);
        skin::button_pane(p, button, self.button_down, &PaneColors::default(), clip);
        skin::icon(p, Icon::Down, button.center(), p.env.skin.icon_scale(), skin::WINDOW_SYMBOL, clip);
        let text = IRect::new(at.rect.min.x + 2, at.rect.min.y + 2, button.min.x, at.rect.max.y - 2);
        if focused {
            p.fill(text, skin::HIGH_LIGHT, clip);
        }
        if let Some(item) = self.selected.and_then(|i| self.items.get(i)) {
            let font = p.env.fonts.default_font();
            p.text_in(font, item, text, (Align::Start, Align::Center), Some(at.clip.clip(text)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::testing::*;

    const SCREEN: IVec2 = IVec2::new(800, 600);

    fn combo() -> (ComboBox, Place) {
        let items = ["apple", "banana", "cherry", "date", "elder", "fig", "banjo"].map(EnrichedString::plain);
        (ComboBox::new(items.to_vec(), Some(1)), Place::free(IRect::new(10, 10, 110, 40)))
    }

    #[test]
    fn mouse_selection() {
        let (mut c, at) = combo();
        let row = ListBox::row_height(&env(0));
        let mut out = vec![];
        c.mouse_in(&env(0), at, SCREEN, down(20, 20), &mut out);
        c.mouse_in(&env(0), at, SCREEN, up(20, 20), &mut out);
        assert_eq!(c.open_list(), Some(IRect::new(10, 40, 110, 40 + 5 * row)));
        assert!(out.is_empty());
        let y = 40 + 2 * row + 5;
        c.mouse_in(&env(0), at, SCREEN, down(20, y), &mut out);
        c.mouse_in(&env(0), at, SCREEN, up(20, y), &mut out);
        assert_eq!((c.selected(), &out[..]), (Some(2), &[Event::Changed][..]));
        assert_eq!(c.open_list(), None);
        // Not enough space below: the list goes above.
        c.mouse_in(&env(0), at, IVec2::new(800, 60), down(20, 20), &mut out);
        assert_eq!(c.open_list().unwrap().max.y, 10);
    }

    #[test]
    fn keys() {
        let (mut c, at) = combo();
        let mut out = vec![];
        let mut press = |c: &mut ComboBox, k: KeyEvent| c.key_in(&env(0), at, SCREEN, &k, &mut out);
        press(&mut c, KeyEvent::press(Key::Up));
        press(&mut c, KeyEvent::press(Key::Up));
        assert_eq!(c.selected(), Some(0));
        press(&mut c, KeyEvent::press(Key::End));
        assert_eq!(c.selected(), Some(6));
        press(&mut c, KeyEvent::release(Key::Enter));
        assert!(c.open_list().is_some());
        press(&mut c, KeyEvent::typed('b'));
        press(&mut c, KeyEvent::release(Key::Enter));
        assert_eq!((c.selected(), c.open_list()), (Some(1), None));
        // Up, End, and the choice in the list.
        assert_eq!(out.len(), 3);
    }

    #[test]
    fn empty() {
        let mut c = ComboBox::new(vec![], Some(3));
        let at = Place::free(IRect::new(0, 0, 50, 20));
        let mut out = vec![];
        c.key_in(&env(0), at, SCREEN, &KeyEvent::press(Key::Down), &mut out);
        c.mouse_in(&env(0), at, SCREEN, down(5, 5), &mut out);
        c.mouse_in(&env(0), at, SCREEN, down(5, 25), &mut out);
        c.mouse_in(&env(0), at, SCREEN, up(5, 25), &mut out);
        assert_eq!(c.selected(), None);
    }
}
