//! Forms described by formspec strings: parsing, layout, input and drawing.
mod draw;
mod input;
mod layout;
mod parse;
pub mod preset;
mod slots;
pub mod style;
mod tree;
#[cfg(test)]
mod tests;

pub use parse::FORMSPEC_VERSION;

use crate::ctx::{Fields, GuiAction, GuiSettings, View};
use crate::event::{ClickCounter, TextCaret};
use crate::geom::IRect;
use crate::widgets::Event;
use layout::Units;
use ruanti_types::{IVec2, InventoryLocation, Rect, SoundSpec, UVec2};
use slots::{Hand, SlotColors};
use tree::{FieldKind, Form, Keep, Kind, Origin, ROOT};

/// A form as the server or the client itself hands it over.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FormSource {
    /// Goes back to the sender with the fields. Forms with the same name count as
    /// updates of each other, which keeps the selection in tables and the focus.
    pub name: String,
    pub formspec: String,
    /// The server's formspec prepend.
    pub prepend: String,
    /// The inventory that `context` means. `None` keeps that of the form shown before.
    /// With a node, `${name}` in texts refers to its metadata.
    pub location: Option<InventoryLocation>,
}

/// What the mouse pointer should look like.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cursor {
    #[default]
    Normal,
    Text,
    Hand,
}

/// How a form is submitted.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Quit {
    No,
    Accept,
    Cancel,
    Try,
}

/// Keys that go into the next submission.
#[derive(Default)]
struct PendingKeys {
    up: bool,
    down: bool,
    enter: bool,
    enter_field: String,
}

/// How long the pointer has been over something.
#[derive(Clone, Copy)]
struct Rest {
    on: usize,
    since: u64,
    /// Long enough for a tooltip.
    ready: bool,
}

/// An open form.
///
/// Call [`FormMenu::tick`] once per frame and [`FormMenu::handle`] for each input
/// event, and carry out what they return before the next call. Then draw.
pub struct FormMenu {
    source: FormSource,
    /// Whether a click outside the form closes it.
    pub close_on_click_outside: bool,
    /// Whether forms may be closed unless they say otherwise.
    pub default_allow_close: bool,
    origin: Origin,
    /// Name of the form that was parsed last.
    last_name: String,
    /// There is a new string to parse.
    changed: bool,
    parsed_for: Option<(UVec2, GuiSettings)>,
    form: Form,
    units: Units,
    colors: SlotColors,
    keep_focus: Option<String>,
    wanted_focus: Option<String>,
    focus: usize,
    /// Outline the focused element, as after pressing the tab key.
    show_focus: bool,
    /// The element last scrolled into view.
    scrolled_to: Option<usize>,
    hand: Hand,
    pointer: Option<IVec2>,
    hovered: Option<usize>,
    buttons: u8,
    shift: bool,
    clicks: ClickCounter,
    /// When and where the pointer was pressed outside the form.
    outside: Option<(u64, IVec2)>,
    tip: Option<Rest>,
    cell_tip: Option<Rest>,
    pending: PendingKeys,
    closed: bool,
}

impl FormMenu {
    pub fn new(source: FormSource) -> Self {
        let mut m = FormMenu {
            source: FormSource::default(),
            close_on_click_outside: true,
            default_allow_close: true,
            origin: Origin::default(),
            last_name: String::new(),
            changed: true,
            parsed_for: None,
            form: Form::empty(),
            units: Units::default(),
            colors: SlotColors::default(),
            keep_focus: None,
            wanted_focus: None,
            focus: ROOT,
            show_focus: false,
            scrolled_to: None,
            hand: Hand::default(),
            pointer: None,
            hovered: None,
            buttons: 0,
            shift: false,
            clicks: ClickCounter::default(),
            outside: None,
            tip: None,
            cell_tip: None,
            pending: PendingKeys::default(),
            closed: false,
        };
        m.show(source);
        m
    }

    /// Replace the form by another one, as when the server shows one while this is open.
    pub fn show(&mut self, source: FormSource) {
        self.changed |= source.formspec != self.source.formspec || source.location.is_some();
        self.origin.node = match source.location {
            Some(InventoryLocation::NodeMeta(p)) => Some(p),
            _ => None,
        };
        if let Some(l) = &source.location {
            self.origin.location = l.clone();
        }
        self.source = source;
    }

    /// Take over a new string for the same form, as when a node's metadata changes.
    pub fn update(&mut self, formspec: &str) {
        if self.source.formspec != formspec {
            self.source.formspec = formspec.to_owned();
            self.changed = true;
        }
    }

    pub fn source(&self) -> &FormSource {
        &self.source
    }
    /// The inventory that `context` means.
    pub fn location(&self) -> &InventoryLocation {
        &self.origin.location
    }
    /// The menu asked to be closed and should be dropped.
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Give the keyboard to an element, once the form has been parsed.
    pub fn focus_on(&mut self, name: &str) {
        self.wanted_focus = Some(name.to_owned());
    }

    /// Whether items are being spread over slots. The client's inventory must not be
    /// reset to what the server last sent meanwhile.
    pub fn holds_inventory(&self) -> bool {
        self.hand.spreading()
    }

    /// Where the form is on the screen.
    pub fn rect(&self) -> Rect {
        self.form.nodes[ROOT].abs.into()
    }

    /// Mistakes in the formspec string, for logs and tests.
    pub fn problems(&self) -> &[String] {
        &self.form.problems
    }

    /// The text in a field, the state of a check box and so on, as it would be sent.
    pub fn value(&self, name: &str) -> Option<String> {
        let f = self.form.fields.iter().position(|f| f.name == name)?;
        self.field_value(f, None)
    }

    /// Where typed text goes, if a field for text has the keyboard.
    pub fn caret(&self, v: &View) -> Option<TextCaret> {
        let node = &self.form.nodes[self.focus];
        let mut caret = node.kind.widget().filter(|_| !self.closed)?.caret(&v.env(), node.place())?;
        // It may be scrolled out of sight.
        let seen = node.clip;
        caret.min = caret.min.max(seen.min).min(seen.max.max(seen.min));
        Some(caret)
    }

    pub fn cursor(&self) -> Cursor {
        match self.hovered.map(|h| &self.form.nodes[h].kind) {
            Some(Kind::Edit(_)) => Cursor::Text,
            Some(Kind::Hyper(h)) if h.over_link() => Cursor::Hand,
            _ => Cursor::Normal,
        }
    }

    fn screen(v: &View) -> IRect {
        IRect::from_size(IVec2::ZERO, v.screen.as_ivec2())
    }

    /// Parse again if the string, the screen or the settings changed.
    fn refresh(&mut self, v: &View) {
        let new_text = self.changed;
        let fresh = self.parsed_for.as_ref().is_some_and(|p| p.0 == v.screen && p.1 == *v.settings);
        if (fresh && !new_text) || v.screen.min_element() == 0 {
            return;
        }
        let same = self.source.name == self.last_name;
        let mut keep = Keep { new_form: !same, new_text, ..Default::default() };
        if same {
            for n in &self.form.nodes {
                if let (Kind::Table(t), Some(f)) = (&n.kind, n.field) {
                    keep.tables.insert(self.form.fields[f].name.clone(), t.state());
                }
            }
            if let Some(f) = self.form.nodes[self.focus].field {
                self.keep_focus = Some(self.form.fields[f].name.clone());
            }
        } else {
            self.keep_focus = None;
            self.hand.held = None;
        }
        if let Some(f) = self.wanted_focus.take() {
            self.keep_focus = Some(f);
        }
        if self.hand.held.is_some() {
            self.keep_focus = None;
        }
        keep.focus = self.keep_focus.take();
        let built = parse::build(
            v,
            &self.source.formspec,
            &self.source.prepend,
            self.default_allow_close,
            &self.origin,
            &mut keep,
        );
        self.keep_focus = keep.focus;
        (self.form, self.units, self.colors) = (built.form, built.units, built.colors);
        self.focus = match built.focus {
            Some(f) => f,
            None if self.hand.held.is_some() => ROOT,
            None => self.form.first_focus(),
        };
        self.scrolled_to = None;
        self.hovered = None;
        if new_text {
            self.last_name.clone_from(&self.source.name);
        }
        self.changed = false;
        self.parsed_for = Some((v.screen, v.settings.clone()));
        if let Some(p) = self.pointer {
            for &i in &self.form.lists {
                let place = self.form.nodes[i].place();
                if let Kind::Slots(g) = &mut self.form.nodes[i].kind {
                    g.hovered = g.index_at(v, place, p);
                }
            }
        }
        self.settle(v);
    }

    /// Advance animations and timers and react to changes from outside.
    pub fn tick(&mut self, v: &View) -> Vec<GuiAction> {
        let mut out = vec![];
        if self.closed {
            return out;
        }
        self.refresh(v);
        self.hand.update(&self.form, v, &mut out);
        self.scroll_to_focus(v);
        let env = v.env();
        for i in 0..self.form.nodes.len() {
            let place = self.form.nodes[i].place();
            let mut events = vec![];
            match &mut self.form.nodes[i].kind {
                Kind::Picture(p) => p.tick(v.now, env.textures.texture_size(&p.texture).map(|s| s.y)),
                Kind::Model(m) => m.tick(v.now),
                k => {
                    if let Some(w) = k.widget_mut() {
                        w.tick(&env, place, &mut events);
                    }
                }
            }
            for e in events {
                self.widget_event(i, e, &mut out);
            }
        }
        self.settle(v);
        self.rest(v);
        out
    }

    /// Bring everything in line after input or changes.
    fn settle(&mut self, v: &View) {
        let env = v.env();
        let screen = Self::screen(v);
        self.form.place_all(screen);
        let hovered = self.pointer.and_then(|p| self.hit(v, p));
        if hovered != self.hovered {
            for (i, on) in [(self.hovered, false), (hovered, true)] {
                let Some(i) = i else { continue };
                let place = self.form.nodes[i].place();
                if let Kind::Slots(g) = &mut self.form.nodes[i].kind {
                    g.hovered = self.pointer.filter(|_| on).and_then(|p| g.index_at(v, place, p));
                }
            }
            self.hovered = hovered;
        }
        let mut moved = false;
        for (i, n) in self.form.nodes.iter_mut().enumerate() {
            let (hovered, focused) = (self.hovered == Some(i), self.focus == i);
            let b = match &mut n.kind {
                Kind::Button(b) => &mut **b,
                Kind::KeyButton(k) => {
                    let text = if k.capturing() { "Press Button".into() } else { v.ctx.key_name(k.symbol()) };
                    k.button.text = crate::text::EnrichedString::plain(&text);
                    &mut k.button
                }
                _ => continue,
            };
            b.set_state(&env, hovered, focused);
            moved |= n.noclip != b.noclip();
            n.noclip = b.noclip();
        }
        if moved {
            self.form.place_all(screen);
        }
    }

    /// Measure how long the pointer stays on the same element.
    fn rest(&mut self, v: &View) {
        let advance = |rest: Option<Rest>, on: Option<usize>, delay: u64| {
            let on = on?;
            let since = rest.filter(|r| r.on == on).map_or(v.now, |r| r.since);
            Some(Rest { on, since, ready: v.now.saturating_sub(since) >= delay })
        };
        // Elements without a field belong to the one they are in.
        let mut node = self.hovered;
        let mut field = None;
        while let Some(n) = node {
            field = self.form.nodes[n].field;
            node = (n != ROOT && field.is_none()).then(|| self.form.nodes[n].parent);
        }
        self.tip = advance(self.tip, field, v.settings.tooltip_show_delay);
        const CELL_DELAY: u64 = 1000;
        self.cell_tip = advance(self.cell_tip, self.hovered, CELL_DELAY);
    }

    // ---- submitting ----

    /// The value of a field. `changed` is set for the field that caused the submission.
    fn field_value(&self, field: usize, changed: Option<&str>) -> Option<String> {
        let f = &self.form.fields[field];
        let kind = &self.form.nodes[f.node?].kind;
        Some(match (f.kind, kind) {
            (FieldKind::Button, _) => f.label.clone(),
            (FieldKind::Table | FieldKind::Hyper, _) if changed.is_some() => changed?.to_owned(),
            (FieldKind::Table, Kind::Table(t)) => t.event_text(),
            (FieldKind::Combo, Kind::Combo(c)) => {
                let i = c.selected()?;
                if self.form.index_events.contains(&f.name) {
                    (i + 1).to_string()
                } else {
                    f.values.get(i)?.clone()
                }
            }
            (FieldKind::Tabs, Kind::Tabs(t)) => (t.active() + 1).to_string(),
            (FieldKind::Check, Kind::Check(c)) => c.checked.to_string(),
            (FieldKind::Bar, Kind::Bar(b)) => {
                format!("{}:{}", if changed.is_some() { "CHG" } else { "VAL" }, b.pos())
            }
            (FieldKind::Animation, Kind::Picture(p)) => (p.frame + 1).to_string(),
            (_, Kind::Edit(e)) => e.text(),
            (_, Kind::KeyButton(k)) => k.symbol().to_owned(),
            _ => return None,
        })
    }

    /// Send the fields. `cause` is the element that was used, with its value if the
    /// element itself does not have it.
    fn submit(&mut self, quit: Quit, cause: Option<(usize, &str)>, out: &mut Vec<GuiAction>) {
        let mut fields = Fields::new();
        let mut flag = |name: &str| fields.insert(name.to_owned(), "true".to_owned());
        match quit {
            Quit::No => {}
            Quit::Accept => _ = flag("quit"),
            Quit::Try => _ = flag("try_quit"),
            Quit::Cancel => {
                flag("quit");
                out.push(GuiAction::Fields(fields));
                return;
            }
        }
        let keys = std::mem::take(&mut self.pending);
        for (name, pressed) in [("key_down", keys.down), ("key_up", keys.up), ("key_enter", keys.enter)] {
            if pressed {
                flag(name);
            }
        }
        if !keys.enter_field.is_empty() {
            fields.insert("key_enter_field".into(), keys.enter_field);
        }
        let combo = cause.is_some_and(|c| self.form.fields[c.0].kind == FieldKind::Combo);
        for (i, f) in self.form.fields.iter().enumerate() {
            let changed = cause.filter(|c| c.0 == i).map(|c| c.1);
            // A drop-down menu that was used is sent without the others.
            let wanted = changed.is_some() || (f.send && !(combo && f.kind == FieldKind::Combo));
            if wanted && let Some(value) = self.field_value(i, changed) {
                fields.insert(f.name.clone(), value);
            }
        }
        out.push(GuiAction::Fields(fields));
    }

    fn close(&mut self, out: &mut Vec<GuiAction>) {
        self.closed = true;
        out.push(GuiAction::Close);
    }

    /// Close without sending what was entered.
    fn try_close(&mut self, out: &mut Vec<GuiAction>) {
        if self.form.allow_close {
            self.submit(Quit::Cancel, None, out);
            self.close(out);
        } else {
            self.submit(Quit::Try, None, out);
        }
    }

    fn try_submit_close(&mut self, out: &mut Vec<GuiAction>) {
        if self.form.allow_close {
            self.submit(Quit::Accept, None, out);
            self.close(out);
        } else {
            self.submit(Quit::Try, None, out);
        }
    }

    /// React to what a widget has to say.
    fn widget_event(&mut self, node: usize, event: Event, out: &mut Vec<GuiAction>) {
        if self.closed {
            return;
        }
        match event {
            Event::Copy(s) => return out.push(GuiAction::Copy(s)),
            Event::Paste => return out.push(GuiAction::RequestPaste),
            _ => {}
        }
        if self.form.proceed == Some(node) {
            return self.try_submit_close(out);
        }
        let Some(i) = self.form.nodes[node].field else { return };
        let f = &self.form.fields[i];
        if !f.sound.is_empty() && !matches!(f.kind, FieldKind::Bar | FieldKind::Table) {
            out.push(GuiAction::Sound(SoundSpec { name: f.sound.clone(), ..Default::default() }));
        }
        match event {
            Event::Enter => {
                self.pending.enter_field.clone_from(&f.name);
                self.pending.enter = true;
                if self.form.close_on_enter.get(&f.name).copied().unwrap_or(true) {
                    self.try_submit_close(out);
                } else {
                    self.submit(Quit::No, None, out);
                }
            }
            Event::Link { name, url } => {
                self.submit(Quit::No, Some((i, &format!("action:{name}"))), out);
                out.extend(url.map(GuiAction::OpenUrl));
            }
            Event::Table(text) => self.submit(Quit::No, Some((i, &text)), out),
            _ if matches!(self.form.nodes[node].kind, Kind::Edit(_)) => {}
            _ => {
                if !f.url.is_empty() {
                    out.push(GuiAction::OpenUrl(f.url.clone()));
                }
                if f.exit {
                    self.submit(Quit::Accept, Some((i, "")), out);
                    self.close(out);
                } else {
                    self.submit(Quit::No, Some((i, "")), out);
                }
            }
        }
    }
}
