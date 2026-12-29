//! The console that drops down from the top of the screen, as `GUIChatConsole`.
use super::{Chat, Delete, Scope};
use crate::ctx::{GuiAction, View};
use crate::event::{InputEvent, Key, KeyEvent, Mouse, MouseButton, TextCaret};
use crate::font::Font;
use crate::geom::{IRect, px, pxf};
use crate::paint::Painter;
use crate::text::EnrichedString;
use crate::widgets::{Event, Place, ScrollBar, Widget};
use ruanti_types::{Color, DrawList, IVec2};
use std::collections::BTreeSet;

/// Screen heights per second the console opens and closes with.
const SPEED: f64 = 5.0;
/// Cursor blinks per second.
const BLINK: f64 = 2.0;
/// Height of the cursor in lines.
const CURSOR: f64 = 0.1;
/// Time between two opened links, so that a double click opens one.
const LINK_PAUSE_MS: u64 = 600;
const BACKGROUND: &str = "background_chat.jpg";

#[derive(Clone, Debug, PartialEq)]
pub struct ConsoleSettings {
    /// `console_color` and `console_alpha` in one.
    pub background: Color,
    /// `chat_font_size`; 0 is the normal size of the fixed-width font.
    pub font_size: u32,
    /// `clickable_chat_weblinks`
    pub links: bool,
    /// Part of the screen that the short prompt opens to.
    pub prompt_height: f32,
}

impl Default for ConsoleSettings {
    fn default() -> Self {
        ConsoleSettings {
            background: Color::argb(200, 0, 0, 0),
            font_size: 0,
            links: true,
            prompt_height: 0.2,
        }
    }
}

/// What the console asks the client to do.
#[derive(Clone, Debug, PartialEq)]
pub enum ChatAction {
    /// A typed line, for [`super::SendQueue::send`].
    Send(String),
    Gui(GuiAction),
}

/// The state of the console on screen. The messages and the input line live in [`Chat`].
#[derive(Clone, Debug)]
pub struct Console {
    pub settings: ConsoleSettings,
    open: bool,
    /// Current height in pixels, while opening and closing.
    height: i32,
    /// Part of the screen it opens to.
    fraction: f32,
    screen: IVec2,
    /// Set for the short prompt that Enter closes.
    close_on_enter: bool,
    blink: u32,
    /// Opening is refused for this long, so that the key that closed it does nothing else.
    inhibit: u64,
    last_tick: u64,
    ctrl: bool,
    scrollbar: ScrollBar,
    link_opened: Option<u64>,
    /// What an input method is putting together at the cursor.
    composed: String,
}

impl Default for Console {
    fn default() -> Self {
        Console::new(ConsoleSettings::default())
    }
}

impl Console {
    pub fn new(settings: ConsoleSettings) -> Self {
        let mut scrollbar = ScrollBar::new(false);
        scrollbar.set_steps(1, 1);
        Console {
            settings,
            open: false,
            height: 0,
            fraction: 0.0,
            screen: IVec2::ZERO,
            close_on_enter: false,
            blink: 0,
            inhibit: 0,
            last_tick: 0,
            ctrl: false,
            scrollbar,
            link_opened: None,
            composed: String::new(),
        }
    }

    /// The console takes the input.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Something is still on screen.
    pub fn is_visible(&self) -> bool {
        self.open || self.height > 0
    }

    /// The key that closed the console may still arrive; do not act on it.
    pub fn open_inhibited(&self) -> bool {
        self.inhibit > 0
    }

    fn font(&self, view: &View) -> Font {
        match self.settings.font_size {
            0 => view.fonts.default_mono(),
            n => {
                let mono = view.fonts.default_mono();
                view.fonts.font(crate::font::FontSpec { size: Some(n.clamp(5, 72)), style: mono.style })
            }
        }
    }

    fn cell(&self, view: &View) -> IVec2 {
        view.fonts.dimension(self.font(view), "M".chars()).max(IVec2::ONE)
    }

    fn desired_height(&self) -> i32 {
        pxf(self.fraction * self.screen.y as f32)
    }

    fn reformat(&mut self, view: &View, chat: &mut Chat) {
        let cell = self.cell(view);
        let mut cols = self.screen.x / cell.x - 2;
        let mut rows = self.desired_height() / cell.y - 1;
        if cols <= 0 || rows <= 0 {
            (cols, rows) = (0, 0);
        }
        chat.console.reformat(cols as usize, rows as usize);
        chat.prompt.reformat(cols as usize);
    }

    /// Drop the console down over `fraction` of the screen.
    pub fn open(&mut self, view: &View, chat: &mut Chat, fraction: f32) {
        if self.open || self.inhibit > 0 {
            return;
        }
        self.open = true;
        self.composed.clear();
        self.close_on_enter = false;
        self.fraction = if fraction > 0.0 { fraction.min(1.0) } else { 0.6 };
        self.screen = view.screen.as_ivec2();
        self.last_tick = view.now;
        self.reformat(view, chat);
    }

    /// The short prompt for one message or command, which starts with `line`.
    pub fn open_prompt(&mut self, view: &View, chat: &mut Chat, line: &str) {
        if self.open || self.inhibit > 0 {
            return;
        }
        self.open(view, chat, self.settings.prompt_height);
        self.close_on_enter = true;
        let typed = chat.prompt.line();
        chat.prompt.add_to_history(&typed);
        chat.prompt.replace(line);
    }

    /// Slide away. This is also what the console key does while it is open.
    pub fn close(&mut self) {
        if self.open {
            self.open = false;
            self.close_on_enter = false;
            self.inhibit = 50;
        }
    }

    /// Disappear without sliding.
    fn close_at_once(&mut self) {
        self.open = false;
        self.close_on_enter = false;
        self.height = 0;
    }

    /// Advance the animation. Call once per frame, open or not.
    pub fn tick(&mut self, view: &View, chat: &mut Chat) {
        let ms = view.now.saturating_sub(self.last_tick);
        self.last_tick = view.now;
        self.inhibit = self.inhibit.saturating_sub(ms);
        if !self.is_visible() {
            return;
        }
        let screen = view.screen.as_ivec2();
        if screen != self.screen {
            if self.screen.y > 0 {
                self.height =
                    (i64::from(self.height) * i64::from(screen.y) / i64::from(self.screen.y)) as i32;
            }
            self.screen = screen;
            self.reformat(view, chat);
        }
        let goal = if self.open { self.desired_height() } else { 0 };
        let change = px(ms as f64 * f64::from(self.screen.y) * (SPEED / 1000.0)).max(1);
        if self.height < goal {
            self.height = self.height.saturating_add(change).min(goal);
        } else {
            self.height = self.height.saturating_sub(change).max(goal);
        }
        let blink = ((ms.min(1000) as f64 * (BLINK / 1000.0) * 65536.0) as u32).max(1);
        self.blink = self.blink.wrapping_add(blink) & 0xffff;

        let mut events = Vec::new();
        let env = view.env();
        let place = self.scrollbar_place(view);
        self.sync_scrollbar(view, chat);
        self.scrollbar.tick(&env, place, &mut events);
        self.scrolled(chat, &events);
    }

    fn scrollbar_place(&self, view: &View) -> Place {
        let width = view.env().skin.scrollbar_size;
        Place::free(IRect::new(self.screen.x - width, 0, self.screen.x, self.height))
    }

    fn scrollbar_shown(&self, chat: &Chat) -> bool {
        chat.console.top() != chat.console.bottom()
    }

    fn sync_scrollbar(&mut self, view: &View, chat: &Chat) {
        let buffer = &chat.console;
        let clamp = |v: isize| v.clamp(i32::MIN as isize, i32::MAX as isize) as i32;
        // Leave a thumb being moved alone.
        self.scrollbar.set_max(clamp(buffer.bottom()));
        self.scrollbar.set_min(clamp(buffer.top()));
        if !self.scrollbar.dragging() {
            self.scrollbar.set_pos(clamp(buffer.scroll_pos()));
        }
        self.scrollbar.page_size = Some(self.cell(view).y.saturating_mul(clamp(buffer.len() as isize)));
    }

    fn scrolled(&mut self, chat: &mut Chat, events: &[Event]) {
        if events.contains(&Event::Changed) {
            chat.console.scroll_to(self.scrollbar.pos() as isize);
        }
    }

    /// Input while the console is open. `players` are the names to complete from.
    pub fn handle(
        &mut self,
        view: &View,
        chat: &mut Chat,
        event: &InputEvent,
        players: &BTreeSet<String>,
    ) -> Vec<ChatAction> {
        let mut out = Vec::new();
        if !self.open {
            return out;
        }
        let env = view.env();
        let bar = self.scrollbar_place(view);
        let mouse = |console: &mut Console, chat: &mut Chat, m: Mouse| {
            console.sync_scrollbar(view, chat);
            let mut events = Vec::new();
            let used = console.scrollbar_shown(chat) && console.scrollbar.mouse(&env, bar, m, &mut events);
            console.scrolled(chat, &events);
            used
        };
        match *event {
            InputEvent::Key(ref key) => {
                // An input method keeps the keys to itself until it is done.
                self.composed.clear();
                self.key(chat, key, players, &mut out);
            }
            InputEvent::Text(ref text) => chat.prompt.input(text),
            InputEvent::Compose(ref text) => self.composed.clone_from(text),
            InputEvent::Paste(ref text) => chat.prompt.input(text),
            InputEvent::Wheel { up, .. } => chat.console.scroll_by(pxf((-3.0 * up).round()) as isize),
            InputEvent::MouseMove { pos, .. } => {
                let left = self.scrollbar.dragging();
                mouse(self, chat, Mouse::Move { pos, left });
            }
            InputEvent::MouseUp { pos, button, .. } => {
                mouse(self, chat, Mouse::Up { pos, button });
            }
            InputEvent::MouseDown { pos, button, ctrl, .. } => {
                if mouse(self, chat, Mouse::Down { pos, button, clicks: 1 }) {
                    return out;
                }
                if button == MouseButton::Middle || button == MouseButton::Left && (ctrl || self.ctrl) {
                    self.click_link(view, chat, pos, &mut out);
                }
            }
        }
        out
    }

    fn click_link(&mut self, view: &View, chat: &mut Chat, pos: IVec2, out: &mut Vec<ChatAction>) {
        let cell = self.cell(view);
        if !self.settings.links || pos.min_element() < 0 || pos.y / cell.y >= self.height / cell.y - 1 {
            return;
        }
        if self.link_opened.is_some_and(|at| view.now.saturating_sub(at) < LINK_PAUSE_MS) {
            return;
        }
        let column = (pos.x / cell.x) as usize;
        let link = chat
            .console
            .line((pos.y / cell.y) as usize)
            // The text is one column in from the left edge.
            .and_then(|l| l.fragments.iter().rev().find(|f| column > f.column))
            .and_then(|f| f.link.clone());
        if let Some(link) = link {
            self.link_opened = Some(view.now);
            let note = format!(" * Opening webpage '{link}'");
            chat.console.add_line(EnrichedString::default(), EnrichedString::plain(&note));
            out.push(ChatAction::Gui(GuiAction::OpenUrl(link)));
        }
    }

    fn key(&mut self, chat: &mut Chat, ev: &KeyEvent, players: &BTreeSet<String>, out: &mut Vec<ChatAction>) {
        self.ctrl = ev.ctrl;
        if !ev.pressed {
            return;
        }
        let scope = if ev.ctrl { Scope::Word } else { Scope::Character };
        let rows = chat.console.rows() as isize;
        let letter = ev.ch.map(|c| c.to_ascii_lowercase());
        match ev.key {
            Key::Escape => {
                self.close_at_once();
                self.inhibit = 1;
            }
            Key::PageUp => chat.console.scroll_by(-rows),
            Key::PageDown => chat.console.scroll_by(rows),
            Key::Enter => {
                let line = chat.prompt.line();
                chat.prompt.add_to_history(&line);
                let line = chat.prompt.replace("");
                if !line.is_empty() {
                    out.push(ChatAction::Send(line));
                }
                if self.close_on_enter {
                    self.close_at_once();
                }
            }
            Key::Up => chat.prompt.history_previous(),
            Key::Down => chat.prompt.history_next(),
            Key::Left | Key::Right => {
                let right = ev.key == Key::Right;
                if ev.shift {
                    chat.prompt.select(right, scope);
                } else {
                    chat.prompt.move_cursor(right, scope);
                }
            }
            Key::Home => chat.prompt.move_cursor(false, Scope::Line),
            Key::End => chat.prompt.move_cursor(true, Scope::Line),
            Key::Backspace => chat.prompt.delete(Delete::Left, scope),
            Key::Delete => chat.prompt.delete(Delete::Right, scope),
            Key::Tab => {
                if let Some(choices) = chat.prompt.complete_name(players) {
                    let grey = Color::argb(255, 200, 200, 200);
                    let choices = EnrichedString::with_color(&choices, grey, None);
                    chat.console.add_line(EnrichedString::default(), choices);
                }
            }
            Key::A if ev.ctrl => chat.prompt.select(true, Scope::Line),
            Key::C | Key::X if ev.ctrl => {
                if chat.prompt.selection_len() > 0 {
                    out.push(ChatAction::Gui(GuiAction::Copy(chat.prompt.selection())));
                    if ev.key == Key::X {
                        chat.prompt.delete_selection();
                    }
                }
            }
            Key::V if ev.ctrl => {
                chat.prompt.delete_selection();
                out.push(ChatAction::Gui(GuiAction::RequestPaste));
            }
            _ if ev.ctrl && letter == Some('u') => chat.prompt.delete(Delete::Left, Scope::Line),
            _ if ev.ctrl && letter == Some('k') => chat.prompt.delete(Delete::Right, Scope::Line),
            _ => {
                // Some systems send private use characters along with function keys.
                if let Some(c) = ev.ch
                    && !ev.ctrl
                    && !c.is_control()
                    && !('\u{e000}'..='\u{f8ff}').contains(&c)
                {
                    chat.prompt.input(c.encode_utf8(&mut [0; 4]));
                }
            }
        }
    }

    /// Height of the line being typed, and where its upper edge is.
    fn prompt_line(&self, view: &View, chat: &Chat, prompt: &str) -> (i32, i32) {
        let line = view.fonts.dimension(self.font(view), prompt.chars()).y.max(self.cell(view).y);
        (line, chat.console.rows() as i32 * line + self.height - self.desired_height())
    }

    /// Where typed text goes, while the console is open.
    pub fn caret(&self, view: &View, chat: &Chat) -> Option<TextCaret> {
        let prompt = chat.prompt.visible();
        let (height, y) = self.prompt_line(view, chat, &prompt);
        let before = prompt.chars().take(chat.prompt.visible_cursor());
        let x = self.cell(view).x + view.fonts.width(self.font(view), before);
        let before = chat.prompt.before_cursor(TextCaret::CONTEXT);
        self.open.then_some(TextCaret { min: IVec2::new(x, y), height, password: false, before })
    }

    pub fn draw(&self, view: &View, chat: &Chat, out: &mut DrawList) {
        if self.height <= 0 {
            return;
        }
        let mut p = Painter::new(view.env(), out);
        let font = self.font(view);
        let cell = self.cell(view);
        let area = IRect::new(0, 0, self.screen.x, self.height);
        self.background(&mut p, area);

        let shown = self.scrollbar_shown(chat);
        let mut text_area = area;
        if shown {
            text_area.max.x -= view.env().skin.scrollbar_size;
        }
        // The text keeps its place on the sliding sheet.
        let top = self.height - self.desired_height();
        for row in 0..chat.console.rows() {
            let y = row as i32 * cell.y + top;
            if y + cell.y < 0 {
                continue;
            }
            let Some(line) = chat.console.line(row) else { continue };
            for f in &line.fragments {
                let column = i32::try_from(f.column).unwrap_or(0);
                let pos = IVec2::new((column + 1) * cell.x, y);
                p.text(font, &f.text, pos, Some(text_area));
            }
        }

        let with_composed = self.open.then_some(&self.composed).filter(|c| !c.is_empty());
        let with_composed = with_composed.map(|c| chat.prompt.with(c));
        let typed = with_composed.as_ref().unwrap_or(&chat.prompt);
        let prompt = typed.visible();
        let (line, y) = self.prompt_line(view, chat, &prompt);
        p.plain_text(font, &prompt, IVec2::new(cell.x, y), Color::WHITE, Some(area));
        if with_composed.is_some() {
            let end = typed.visible_cursor();
            let start = end.saturating_sub(self.composed.chars().count());
            let x = |chars: usize| cell.x + view.fonts.width(font, prompt.chars().take(chars));
            let under = IRect::new(x(start), y + line - (line / 14).max(1), x(end), y + line);
            p.fill(under, Color::WHITE, Some(area));
        }
        if self.blink & 0x8000 != 0 {
            let before = prompt.chars().take(typed.visible_cursor());
            let x = cell.x + view.fonts.width(font, before);
            let len = typed.selection_len() as i32;
            let at = |f: f64| px(f64::from(y) + f64::from(line) * f);
            let bottom = at(if len > 0 { CURSOR + 1.0 } else { 1.0 });
            let right = x + cell.x * len.max(1);
            p.fill(IRect::new(x, at(1.0 - CURSOR), right, bottom), Color::WHITE, Some(area));
        }

        if shown {
            let mut scrollbar = self.scrollbar.clone();
            let clamp = |v: isize| v.clamp(i32::MIN as isize, i32::MAX as isize) as i32;
            scrollbar.set_max(clamp(chat.console.bottom()));
            scrollbar.set_min(clamp(chat.console.top()));
            scrollbar.set_pos(clamp(chat.console.scroll_pos()));
            scrollbar.page_size = Some(cell.y.saturating_mul(clamp(chat.console.len() as isize)));
            scrollbar.draw(&mut p, self.scrollbar_place(view), false);
        }
        p.finish();
    }

    /// The colour, or the server's picture repeated with its bottom edge on the bottom
    /// of the console.
    fn background(&self, p: &mut Painter, area: IRect) {
        let known = p.env.textures.is_known(BACKGROUND);
        // Only then its size: asking for it makes a stand-in for a missing file.
        let size = known.then(|| p.env.textures.texture_size(BACKGROUND)).flatten();
        let Some(size) = size.map(|s| s.as_ivec2()) else {
            p.fill(area, self.settings.background, None);
            return;
        };
        if size.min_element() <= 0 {
            return;
        }
        let tint = Color::WHITE.with_alpha(self.settings.background.a());
        // A tiny picture must not flood the draw list.
        let tile = size.max(IVec2::splat(16));
        let mut y = area.max.y - tile.y;
        while y > area.min.y - tile.y {
            for x in (area.min.x..area.max.x).step_by(tile.x as usize) {
                p.image(BACKGROUND, IRect::from_size(IVec2::new(x, y), tile), None, tint, Some(area));
            }
            y -= tile.y;
        }
    }
}
