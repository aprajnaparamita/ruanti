//! Which element gets which input, and what the form itself does with the rest.
use super::FormMenu;
use super::slots::{Press, SlotEvent};
use super::tree::{Form, Kind, ROOT, Scroll};
use crate::ctx::{GuiAction, View};
use crate::event::{Binding, InputEvent, Key, KeyEvent, Mouse, MouseButton};
use crate::geom::IRect;
use crate::widgets::{Event, Widget};
use ruanti_types::IVec2;

/// An event on its way through the elements.
#[derive(Clone, Copy)]
enum Input<'a> {
    Mouse(Mouse),
    Key(&'a KeyEvent),
}

fn button_bit(b: MouseButton) -> u8 {
    match b {
        MouseButton::Left => 1,
        MouseButton::Right => 2,
        MouseButton::Middle => 4,
        MouseButton::Other(_) => 0,
    }
}

impl Form {
    /// What has the keyboard first when the form does not say so.
    pub(super) fn first_focus(&self) -> usize {
        // In the order of the formspec string, not that of drawing.
        let children = || (1..self.nodes.len()).filter(|i| self.nodes[*i].parent == ROOT);
        let edit = |i: &usize, empty: bool| match &self.nodes[*i].kind {
            Kind::Edit(e) => !empty || e.is_empty(),
            _ => false,
        };
        children()
            .find(|i| edit(i, true))
            .or_else(|| children().find(|i| edit(i, false)))
            .or_else(|| children().find(|i| matches!(self.nodes[*i].kind, Kind::Table(_))))
            .or_else(|| children().rfind(|i| matches!(self.nodes[*i].kind, Kind::Button(_) | Kind::KeyButton(_))))
            .unwrap_or(ROOT)
    }

    /// The element the tab key goes to.
    fn next_tab_stop(&self, from: usize, back: bool) -> Option<usize> {
        let mut stops = (0..self.nodes.len()).filter(|i| self.nodes[*i].kind.is_tab_stop());
        // From outside the cycle it starts at one of the ends.
        let from = Some(from).filter(|i| self.nodes[*i].kind.is_tab_stop());
        let (first, last) = (stops.clone().next(), stops.clone().next_back());
        match (from, back) {
            (None, false) => first,
            (None, true) => last,
            (Some(f), false) => stops.find(|i| *i > f).or(first),
            (Some(f), true) => stops.rfind(|i| *i < f).or(last),
        }
    }
}

impl FormMenu {
    /// The topmost element at a position; `None` outside the form.
    pub(super) fn hit(&self, v: &View, p: IVec2) -> Option<usize> {
        // An open drop-down list covers everything else.
        let open = |k: &Kind| matches!(k, Kind::Combo(c) if c.open_list().is_some_and(|r| r.contains(p)));
        if let Some(i) = self.form.nodes.iter().position(|n| open(&n.kind)) {
            return Some(i);
        }
        self.hit_in(v, ROOT, p)
    }

    fn hit_in(&self, v: &View, i: usize, p: IVec2) -> Option<usize> {
        let n = &self.form.nodes[i];
        if n.ghost {
            return None;
        }
        n.children.iter().rev().find_map(|c| self.hit_in(v, *c, p)).or_else(|| {
            let inside = match &n.kind {
                Kind::Slots(g) => g.index_at(v, n.place(), p).is_some(),
                _ => n.clip.contains(p),
            };
            inside.then_some(i)
        })
    }

    /// React to input. Must not be called again before the inventory actions it
    /// returned have been applied.
    pub fn handle(&mut self, v: &View, ev: &InputEvent) -> Vec<GuiAction> {
        let mut out = vec![];
        if self.closed {
            return out;
        }
        self.refresh(v);
        match ev {
            InputEvent::MouseMove { pos, shift } => {
                self.shift = *shift;
                self.mouse(v, Mouse::Move { pos: *pos, left: self.buttons & 1 != 0 }, &mut out);
            }
            InputEvent::MouseDown { pos, button, shift, .. } => {
                self.shift = *shift;
                self.buttons |= button_bit(*button);
                // A finger does not hit the same place twice.
                let distance = if v.settings.touch { 24.0 * v.settings.density } else { 0.0 };
                let distance = (distance as i32).max(crate::event::ClickCounter::MAX_DISTANCE);
                let clicks = self.clicks.press(v.now, *pos, *button, distance);
                self.mouse(v, Mouse::Down { pos: *pos, button: *button, clicks }, &mut out);
            }
            InputEvent::MouseUp { pos, button, shift, .. } => {
                self.shift = *shift;
                self.buttons &= !button_bit(*button);
                self.mouse(v, Mouse::Up { pos: *pos, button: *button }, &mut out);
            }
            InputEvent::Wheel { pos, up, shift } => {
                self.shift = *shift;
                self.mouse(v, Mouse::Wheel { pos: *pos, up: *up, shift: *shift }, &mut out);
            }
            InputEvent::Key(k) => self.key(v, k, &mut out),
            InputEvent::Text(s) => {
                self.with_widget(v, self.focus, &mut out, |w, env, at, ev| w.text(env, at, s, ev));
            }
            InputEvent::Compose(s) => {
                self.with_widget(v, self.focus, &mut out, |w, env, _, _| w.compose(env, s));
            }
            InputEvent::Paste(s) => {
                self.with_widget(v, self.focus, &mut out, |w, env, at, ev| w.paste(env, at, s, ev));
            }
        }
        if !self.closed {
            self.settle(v);
        }
        out
    }

    /// Let the widget of a node do something and react to its events.
    fn with_widget<R: Default>(
        &mut self,
        v: &View,
        node: usize,
        out: &mut Vec<GuiAction>,
        f: impl FnOnce(&mut dyn Widget, &crate::paint::Env, crate::widgets::Place, &mut Vec<Event>) -> R,
    ) -> R {
        let place = self.form.nodes[node].place();
        let mut events = vec![];
        let r = match self.form.nodes[node].kind.widget_mut() {
            Some(w) => f(w, &v.env(), place, &mut events),
            None => return R::default(),
        };
        for e in events {
            self.widget_event(node, e, out);
        }
        r
    }

    /// Give the keyboard to an element.
    fn set_focus(&mut self, node: usize) {
        if self.focus == node {
            return;
        }
        let old = &mut self.form.nodes[self.focus].kind;
        if matches!(old, Kind::KeyButton(k) if k.capturing()) {
            return;
        }
        if let Some(w) = old.widget_mut() {
            w.blur();
        }
        self.focus = node;
    }

    // ---- mouse ----

    fn mouse(&mut self, v: &View, ev: Mouse, out: &mut Vec<GuiAction>) {
        let pos = ev.pos();
        self.pointer = Some(pos);
        if self.click_outside(v, ev, out) {
            return;
        }
        if matches!(ev, Mouse::Down { .. }) {
            self.show_focus = false;
            self.scrolled_to = None;
        }
        self.settle(v);
        let hovered = self.hovered;
        let child = hovered.filter(|h| *h != ROOT);
        match (ev, child) {
            (Mouse::Up { button: MouseButton::Left, .. }, Some(h)) if matches!(self.form.nodes[h].kind, Kind::Tabs(_)) => {
                self.deliver(v, h, Input::Mouse(ev), out);
                self.hand.held = None;
                return;
            }
            (Mouse::Wheel { .. }, Some(h)) => {
                self.deliver(v, h, Input::Mouse(ev), out);
                return;
            }
            (Mouse::Move { .. }, Some(h)) if self.buttons == 0 => {
                self.deliver(v, h, Input::Mouse(ev), out);
                if h == self.focus || self.closed {
                    return;
                }
            }
            _ => {}
        }
        if let (Mouse::Down { button: MouseButton::Left, .. }, Some(h)) = (ev, hovered) {
            self.set_focus(h);
        }
        self.deliver(v, self.focus, Input::Mouse(ev), out);
        if matches!(ev, Mouse::Down { button: MouseButton::Left, clicks: 2, .. }) && !self.closed {
            self.hand.event(&self.form, v, SlotEvent::DoubleClick, pos, self.shift, out);
        }
    }

    /// Clicking next to the form closes it, unless an item is in the hand.
    fn click_outside(&mut self, v: &View, ev: Mouse, out: &mut Vec<GuiAction>) -> bool {
        /// Longest time and distance between press and release.
        const LIMITS: (u64, f32) = (400, 30.0);
        let down = match ev {
            Mouse::Down { button: MouseButton::Left, .. } => true,
            Mouse::Up { button: MouseButton::Left, .. } => false,
            _ => return false,
        };
        if !self.close_on_click_outside || self.hand.selected.is_some() {
            return false;
        }
        let last = self.outside.take();
        let pos = ev.pos();
        if self.hit(v, pos).is_some() {
            return false;
        }
        if down {
            self.outside = Some((v.now, pos));
            return true;
        }
        let related = last.is_some_and(|(t, p)| {
            v.now.saturating_sub(t) < LIMITS.0 && p.as_vec2().distance(pos.as_vec2()) < LIMITS.1
        });
        if related {
            self.try_close(out);
        }
        related
    }

    /// Offer an event to an element, then to those it is in, then to the form.
    fn deliver(&mut self, v: &View, mut node: usize, ev: Input, out: &mut Vec<GuiAction>) -> bool {
        loop {
            if self.closed {
                return true;
            }
            if node == ROOT {
                return match ev {
                    Input::Mouse(m) => self.root_mouse(v, m, out),
                    Input::Key(k) => self.root_key(v, k, out),
                };
            }
            if self.offer(v, node, ev, out) {
                return true;
            }
            node = self.form.nodes[node].parent;
        }
    }

    fn offer(&mut self, v: &View, node: usize, ev: Input, out: &mut Vec<GuiAction>) -> bool {
        let n = &mut self.form.nodes[node];
        let place = n.place();
        let screen = v.screen.as_ivec2();
        let is_wheel = matches!(ev, Input::Mouse(Mouse::Wheel { .. }));
        match (&mut n.kind, ev) {
            (Kind::Scroll(Scroll { bar: Some(bar), .. }), _) if is_wheel && self.buttons & 1 == 0 => {
                let bar = *bar;
                self.set_focus(bar);
                let used = self.offer(v, bar, ev, out);
                self.settle(v);
                used
            }
            (Kind::Slots(g), Input::Mouse(m)) => {
                g.hovered = g.index_at(v, place, m.pos());
                false
            }
            (Kind::Model(s), Input::Mouse(m)) if s.mouse_control => match m {
                Mouse::Down { button: MouseButton::Left, pos, .. } => {
                    s.drag = pos;
                    true
                }
                Mouse::Move { left: true, pos } => {
                    let by = pos - s.drag;
                    s.rotate(IVec2::new(-by.y, by.x).as_vec2());
                    s.drag = pos;
                    true
                }
                _ => false,
            },
            (Kind::Combo(c), Input::Mouse(m)) => {
                let on_list = c.open_list().is_some_and(|r| r.contains(m.pos()));
                if is_wheel && !on_list {
                    // Scrolling the container is more important.
                    let parent = n.parent;
                    if self.deliver(v, parent, ev, out) || self.closed {
                        return true;
                    }
                }
                let mut events = vec![];
                let Kind::Combo(c) = &mut self.form.nodes[node].kind else { return false };
                let used = c.mouse_in(&v.env(), place, screen, m, &mut events);
                for e in events {
                    self.widget_event(node, e, out);
                }
                used || is_wheel
            }
            (Kind::Combo(c), Input::Key(k)) => {
                let mut events = vec![];
                let used = c.key_in(&v.env(), place, screen, k, &mut events);
                for e in events {
                    self.widget_event(node, e, out);
                }
                used
            }
            // A bar next to other things must not steal the wheel from them.
            (Kind::Bar(_), _) if is_wheel && self.focus != node => false,
            (_, Input::Mouse(m)) => self.with_widget(v, node, out, |w, env, at, ev| w.mouse(env, at, m, ev)),
            (_, Input::Key(k)) => self.with_widget(v, node, out, |w, env, at, ev| w.key(env, at, k, ev)),
        }
    }

    /// Mouse events that no element used are about inventories.
    fn root_mouse(&mut self, v: &View, ev: Mouse, out: &mut Vec<GuiAction>) -> bool {
        let press = |b| match b {
            MouseButton::Left => Some(Press::Left),
            MouseButton::Right => Some(Press::Right),
            MouseButton::Middle => Some(Press::Middle),
            MouseButton::Other(_) => None,
        };
        let slot_event = match ev {
            Mouse::Down { button, .. } => press(button).map(SlotEvent::Down),
            Mouse::Up { button, .. } => press(button).map(SlotEvent::Up),
            Mouse::Wheel { up, .. } => {
                Some(SlotEvent::Down(if up > 0.0 { Press::WheelUp } else { Press::WheelDown }))
            }
            Mouse::Move { .. } => (self.buttons != 0).then_some(SlotEvent::Move),
        };
        let Some(slot_event) = slot_event else { return false };
        if slot_event != SlotEvent::Move {
            self.tip = None;
        }
        self.hand.event(&self.form, v, slot_event, ev.pos(), self.shift, out)
    }

    // ---- keyboard ----

    fn key(&mut self, v: &View, k: &KeyEvent, out: &mut Vec<GuiAction>) {
        self.shift = k.shift;
        let tab = k.pressed && k.key == Key::Tab && !k.ctrl;
        if tab {
            self.show_focus = true;
            self.scrolled_to = None;
        }
        // These elements would use up keys that are meant for the form.
        let escape = k.key == Key::Escape || k.binding == Some(Binding::Inventory);
        let for_form = match &self.form.nodes[self.focus].kind {
            Kind::Check(_) => escape || k.key == Key::Enter,
            Kind::Combo(c) => c.open_list().is_some() && escape,
            _ => false,
        };
        if for_form {
            self.root_key(v, k, out);
            return;
        }
        if !self.deliver(v, self.focus, Input::Key(k), out)
            && tab
            && let Some(next) = self.form.next_tab_stop(self.focus, k.shift)
        {
            self.set_focus(next);
        }
    }

    fn root_key(&mut self, v: &View, k: &KeyEvent, out: &mut Vec<GuiAction>) -> bool {
        if !k.pressed {
            return false;
        }
        if k.key == Key::Tab && k.ctrl {
            let tabs = |n: &super::tree::Node| matches!(&n.kind, Kind::Tabs(t) if t.len() > 1);
            if let Some(i) = self.form.nodes.iter().position(tabs) {
                let rect = self.form.nodes[i].abs;
                if let Kind::Tabs(t) = &mut self.form.nodes[i].kind
                    && t.cycle(&v.env(), rect, k.shift)
                {
                    self.widget_event(i, Event::Changed, out);
                }
                return true;
            }
        }
        if k.key == Key::Escape || k.binding == Some(Binding::Inventory) {
            self.try_close(out);
            return true;
        }
        if k.binding == Some(Binding::Screenshot) {
            out.push(GuiAction::Screenshot);
        }
        match k.key {
            Key::Enter => {
                self.pending.enter = true;
                self.try_submit_close(out);
            }
            Key::Up | Key::Down => {
                self.pending.up |= k.key == Key::Up;
                self.pending.down |= k.key == Key::Down;
                self.submit(super::Quit::No, None, out);
            }
            _ if k.binding == Some(Binding::Pause) => self.try_close(out),
            _ => return false,
        }
        true
    }

    /// After the tab key moved the focus, scroll it into view.
    pub(super) fn scroll_to_focus(&mut self, v: &View) {
        if !self.show_focus || self.scrolled_to == Some(self.focus) {
            return;
        }
        let first = self.scrolled_to.replace(self.focus).is_none();
        let Some(container) =
            self.form.containers.iter().copied().find(|c| self.form.is_inside(self.focus, *c))
        else {
            return;
        };
        let Kind::Scroll(scroll) = &self.form.nodes[container].kind else { return };
        let factor = scroll.factor;
        if factor == 0.0 {
            return;
        }
        let clip = self.form.nodes[self.form.nodes[container].parent].clip;
        let element = self.form.nodes[self.focus].abs;
        let name = scroll.scrollbar.clone();
        for i in 0..self.form.nodes.len() {
            let Some(f) = self.form.nodes[i].field else { continue };
            if self.form.fields[f].name != name {
                continue;
            }
            let Kind::Bar(bar) = &mut self.form.nodes[i].kind else { continue };
            let along = |r: IRect| if bar.horizontal() { (r.min.x, r.max.x) } else { (r.min.y, r.max.y) };
            let ((min, max), (from, to)) = (along(element), along(clip));
            if !first && min >= from && max <= to {
                continue;
            }
            let (size, room) = (max - min, to - from);
            let target = if size < room { from + (room - size) / 2 } else { min };
            let steps = ((target - min) as f32 / factor).round();
            bar.set_pos(bar.pos().saturating_add(crate::geom::pxf(steps)));
        }
        self.form.place_all(Self::screen(v));
    }
}
