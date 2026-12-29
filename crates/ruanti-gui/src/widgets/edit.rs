use super::{Event, Place, ScrollBar, Widget};
use crate::event::{Key, KeyEvent, Mouse, MouseButton, TextCaret};
use crate::font::{Font, Fonts};
use crate::geom::IRect;
use crate::paint::{Align, Env, Painter};
use crate::skin;
use ruanti_types::{Color, IVec2};
use std::ops::Range;

/// The cursor is on for this long and then off for as long.
const BLINK_MS: u64 = 350;
const CURSOR: char = '_';

/// Text input with one or more lines, selection, clipboard and an optional scroll bar.
#[derive(Clone, Debug)]
pub struct EditBox {
    text: Vec<char>,
    cursor: usize,
    /// Where the selection began and ends; equal when there is none.
    mark: (usize, usize),
    pub font: Option<Font>,
    /// Default: white, or grey when nothing can be typed.
    pub color: Option<Color>,
    /// Default: translucent white if writable, else none.
    pub background: Option<Color>,
    pub border: bool,
    pub writable: bool,
    /// Shown instead of every character.
    pub password: Option<char>,
    pub align: (Align, Align),
    /// Longest text that can be typed; 0 for any length.
    pub max_len: usize,
    multi_line: bool,
    word_wrap: bool,
    overwrite: bool,
    marking: bool,
    /// Ignore the next release, which belongs to a double click.
    skip_up: bool,
    blink_start: u64,
    scroll: IVec2,
    /// Start of every line and the end of its visible text.
    lines: Vec<Range<usize>>,
    /// Width and font the lines were broken for.
    broken_for: Option<(i32, Font)>,
    bar: Option<ScrollBar>,
    bar_visible: bool,
    /// The scroll bar rather than the text has the keyboard.
    bar_focus: bool,
    /// What an input method is putting together at the cursor.
    composed: Vec<char>,
}

impl EditBox {
    pub fn new(text: &str, multi_line: bool, word_wrap: bool, scroll_bar: bool) -> Self {
        let mut chars: Vec<char> = text.chars().collect();
        remove_cr(&mut chars, multi_line, &mut 0);
        let mut e = EditBox {
            text: chars,
            cursor: 0,
            mark: (0, 0),
            font: None,
            color: None,
            background: None,
            border: true,
            writable: true,
            password: None,
            align: (Align::Start, if multi_line { Align::Start } else { Align::Center }),
            max_len: 0,
            multi_line,
            word_wrap,
            overwrite: false,
            marking: false,
            skip_up: false,
            blink_start: 0,
            scroll: IVec2::ZERO,
            lines: vec![],
            broken_for: None,
            bar: scroll_bar.then(|| ScrollBar::new(false)),
            bar_visible: false,
            bar_focus: false,
            composed: vec![],
        };
        e.lines = e.unbroken();
        e
    }

    pub fn text(&self) -> String {
        self.text.iter().collect()
    }
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
    pub fn multi_line(&self) -> bool {
        self.multi_line
    }
    pub fn cursor(&self) -> usize {
        self.cursor
    }
    /// Characters selected, or an empty range.
    pub fn selection(&self) -> Range<usize> {
        self.mark.0.min(self.mark.1)..self.mark.0.max(self.mark.1)
    }

    pub fn set_text(&mut self, text: &str) {
        self.text = text.chars().collect();
        self.cursor = self.cursor.min(self.text.len());
        self.mark = (0, 0);
        self.scroll.x = 0;
        self.broken_for = None;
        self.lines = self.unbroken();
    }

    pub fn set_cursor(&mut self, pos: usize) {
        self.cursor = pos.min(self.text.len());
    }

    fn unbroken(&self) -> Vec<Range<usize>> {
        std::iter::once(0..self.text.len()).collect()
    }

    fn wraps(&self) -> bool {
        self.password.is_none() && (self.multi_line || self.word_wrap)
    }

    fn font(&self, env: &Env) -> Font {
        self.font.unwrap_or_else(|| env.fonts.default_font())
    }

    /// Characters as they are shown.
    fn shown(&self, r: Range<usize>) -> impl Iterator<Item = char> + '_ {
        self.text[r].iter().map(|c| self.password.unwrap_or(*c))
    }

    fn width(&self, env: &Env, r: Range<usize>) -> i32 {
        env.fonts.width(self.font(env), self.shown(r))
    }

    fn break_lines(&mut self, env: &Env, r: IRect) {
        let bar = if self.bar.is_some() { env.skin.scrollbar_size } else { 0 };
        let width = r.width() - 10 - bar;
        let font = self.font(env);
        if self.broken_for == Some((width, font)) {
            return;
        }
        self.broken_for = Some((width, font));
        if self.password.is_some() {
            self.lines = self.unbroken();
            return;
        }
        if self.wraps() {
            remove_cr(&mut self.text, self.multi_line, &mut self.cursor);
        }
        self.lines = match self.wraps() {
            true => break_text(env.fonts, font, &self.text, self.multi_line, self.word_wrap, width),
            false => self.unbroken(),
        };
    }

    /// The area for text, without frame and scroll bar.
    fn frame(&self, env: &Env, r: IRect) -> IRect {
        let mut f = r;
        if self.border {
            f = IRect::new(r.min.x + 3, r.min.y + 1, r.max.x - 3, r.max.y - 1);
        }
        if self.bar_visible {
            f.max.x -= env.skin.scrollbar_size;
        }
        f
    }

    fn bar_place(&self, env: &Env, at: Place) -> Option<Place> {
        self.bar_visible.then(|| at.part(at.rect.with(|r| r.min.x = r.max.x - env.skin.scrollbar_size)))
    }

    fn line_height(&self, env: &Env) -> i32 {
        env.fonts.line_height(self.font(env)).max(1)
    }

    /// Height of the text after word wrap in a widget with this rectangle.
    pub fn wrapped_height(&mut self, env: &Env, r: IRect) -> i32 {
        self.break_lines(env, r);
        self.text_height(env)
    }

    fn text_height(&self, env: &Env) -> i32 {
        self.line_height(env).saturating_mul(self.lines.len().min(1 << 16) as i32)
    }

    fn line_of(&self, pos: usize) -> usize {
        self.lines.partition_point(|l| l.start <= pos).saturating_sub(1)
    }

    /// Where a line is on the screen.
    fn line_rect(&self, env: &Env, r: IRect, line: usize) -> IRect {
        let f = self.frame(env, r);
        let w = self.width(env, self.lines[line].clone());
        let h = if self.wraps() { self.line_height(env) } else { r.height() };
        let x = match self.align.0 {
            Align::Start => 0,
            Align::Center => f.width() / 2 - w / 2,
            Align::End => f.width() - w,
        };
        let total = h.saturating_mul(self.lines.len().min(1 << 16) as i32);
        let y = match self.align.1 {
            Align::Start => 0,
            Align::Center => f.height() / 2 - total / 2,
            Align::End => f.height() - total,
        } + h.saturating_mul(line.min(1 << 16) as i32);
        IRect::from_size(IVec2::new(x, y) - self.scroll + f.min, IVec2::new(w, h))
    }

    /// Bring line breaks, scroll bar and frame up to date.
    fn layout(&mut self, env: &Env, r: IRect) {
        let changed = self.broken_for.is_none();
        self.break_lines(env, r);
        if self.bar.is_none() {
            return;
        }
        let height = self.text_height(env);
        let max = (height - self.frame(env, r).height()).max(0);
        let step = self.line_height(env);
        let y = self.scroll.y;
        let Some(bar) = &mut self.bar else { return };
        bar.set_steps(step * 3, step * 10);
        bar.set_max(if max > 0 { max } else { 1 });
        bar.page_size = Some(height);
        if max == 0 {
            bar.set_pos(0);
        } else if changed {
            bar.set_pos(y);
        }
        self.scroll.y = bar.pos();
        self.bar_visible = max > 0;
        if !self.bar_visible {
            self.bar_focus = false;
        }
    }

    /// Scroll so that the cursor can be seen.
    fn show_cursor(&mut self, env: &Env, r: IRect) {
        self.layout(env, r);
        let f = self.frame(env, r);
        let line = self.line_of(self.cursor);
        let l = self.lines[line].clone();
        let start = self.width(env, l.start..self.cursor.clamp(l.start, l.end));
        let end = start + env.fonts.width(self.font(env), [CURSOR]);
        if self.width(env, l) < f.width() {
            self.scroll.x = 0;
        }
        let x = self.line_rect(env, r, line).min.x;
        if x + start < f.min.x {
            self.scroll.x -= f.min.x - (x + start);
        } else if x + end > f.max.x {
            self.scroll.x += x + end - f.max.x;
        }
        if self.wraps() {
            let h = self.line_height(env);
            if h >= f.height() {
                // Only one line fits: keep it in place.
                self.scroll.y = 0;
                let y = self.line_rect(env, r, line).min.y;
                self.scroll.y = match self.align.1 {
                    Align::Start => y - f.min.y,
                    Align::Center => y + h / 2 - f.min.y - f.height() / 2,
                    Align::End => y + h - f.max.y,
                };
            } else {
                if self.align.1 != Align::End && self.line_rect(env, r, 0).min.y > f.min.y {
                    self.scroll.y = 0;
                } else if self.align.1 != Align::Start {
                    let last = self.line_rect(env, r, self.lines.len() - 1).max.y;
                    self.scroll.y -= (f.max.y - last).max(0);
                }
                let l = self.line_rect(env, r, line);
                if l.min.y < f.min.y {
                    self.scroll.y -= f.min.y - l.min.y;
                } else if l.max.y > f.max.y {
                    self.scroll.y += l.max.y - f.max.y;
                }
            }
        }
        if let Some(bar) = &mut self.bar {
            bar.set_pos(self.scroll.y);
            self.scroll.y = bar.pos();
        }
    }

    fn position_at(&mut self, env: &Env, r: IRect, p: IVec2) -> usize {
        self.layout(env, r);
        let last = self.lines.len() - 1;
        let y = p.y.clamp(self.line_rect(env, r, 0).min.y, self.line_rect(env, r, last).max.y);
        let line = (0..=last).find(|l| y <= self.line_rect(env, r, *l).max.y).unwrap_or(last);
        let l = self.lines[line].clone();
        let x = (p.x + 3 - self.line_rect(env, r, line).min.x).max(0);
        let i = env.fonts.char_from_pos(self.font(env), self.shown(l.clone()), x);
        i.map_or(l.end, |i| l.start + i)
    }

    fn changed(&mut self, env: &Env, r: IRect, out: &mut Vec<Event>) {
        self.blink_start = env.now;
        self.mark = (0, 0);
        self.broken_for = None;
        self.show_cursor(env, r);
        out.push(Event::Changed);
    }

    /// Put text in place of a range and the cursor after it.
    fn replace(&mut self, range: Range<usize>, new: &[char]) {
        self.cursor = range.start + new.len();
        self.text.splice(range, new.iter().copied());
    }

    /// The box as it would be with the text that is being put together, and where that is.
    fn with_composed(&self, env: &Env, r: IRect) -> (EditBox, Range<usize>) {
        let mut e = self.clone();
        let new = std::mem::take(&mut e.composed);
        let old = if e.selection().is_empty() { e.cursor..e.cursor } else { e.selection() };
        let start = old.start;
        e.replace(old, &new);
        e.mark = (0, 0);
        e.broken_for = None;
        e.show_cursor(env, r);
        (e, start..start + new.len())
    }

    /// The horizontal extent on the screen of the part of a range that is in a line.
    fn extent(&self, env: &Env, r: IRect, line: usize, range: &Range<usize>) -> Option<(i32, i32)> {
        let l = self.lines[line].clone();
        let (from, to) = (range.start.clamp(l.start, l.end), range.end.clamp(l.start, l.end));
        let x = self.line_rect(env, r, line).min.x;
        (from < to).then(|| (x + self.width(env, l.start..from), x + self.width(env, l.start..to)))
    }

    fn insert(&mut self, env: &Env, r: IRect, text: &str, out: &mut Vec<Event>) {
        if !self.writable || text.is_empty() {
            return;
        }
        let new: Vec<char> = text.chars().collect();
        let fits = self.max_len == 0 || self.text.len() + new.len() <= self.max_len;
        let sel = self.selection();
        if !sel.is_empty() {
            self.replace(sel, &new);
        } else if self.overwrite && self.cursor + new.len() < self.text.len() {
            // Stops at the end of the line, which is not overwritten.
            let over = self.cursor..self.cursor + new.len();
            let eol = over.clone().find(|i| matches!(self.text[*i], '\n' | '\r'));
            if eol.is_none() || fits {
                self.replace(over.start..eol.unwrap_or(over.end), &new);
            }
        } else if fits {
            self.replace(self.cursor..self.cursor, &new);
        }
        self.changed(env, r, out);
    }

    /// Where a jump by one word ends.
    fn word_edge(&self, start: usize, forward: bool) -> usize {
        let dir = if forward { 1 } else { -1 };
        let (mut end, mut prev) = (start as isize, '\0');
        let mut i = start as isize;
        while i >= 0 && i <= self.text.len() as isize {
            let c = self.text.get(i as usize).copied().unwrap_or('\0');
            end = i;
            if (i - start as isize).abs() > 2
                && ((!prev.is_whitespace() && c.is_whitespace())
                    || (prev.is_ascii_punctuation() && !c.is_ascii_punctuation()))
            {
                break;
            }
            prev = c;
            i += dir;
        }
        // Going back it stops after the space.
        (end + isize::from(end > 0 && !forward)) as usize
    }

    /// Move the cursor, with the selection following if `select`.
    fn go(&mut self, to: usize, select: bool) {
        if !select {
            self.mark = (0, 0);
        } else if self.mark.0 == self.mark.1 {
            self.mark = (self.cursor, to);
        } else {
            self.mark.1 = to;
        }
        self.cursor = to;
    }

    fn vertical(&self, down: bool, count: i32) -> usize {
        let mut pos = self.cursor;
        for i in 0..count {
            let line = self.line_of(pos);
            let next = if down { line + 1 } else { line.wrapping_sub(1) };
            let Some(next) = self.lines.get(next) else {
                if i == 0 {
                    pos = if down { self.text.len() } else { 0 };
                }
                break;
            };
            pos = (next.start + pos - self.lines[line].start).min(next.end);
        }
        pos
    }

    fn copy(&self, out: &mut Vec<Event>) {
        if self.password.is_none() && !self.selection().is_empty() {
            out.push(Event::Copy(self.text[self.selection()].iter().collect()));
        }
    }

    /// The text part of [`Widget::mouse`].
    fn text_mouse(&mut self, env: &Env, at: Place, ev: Mouse) -> bool {
        match ev {
            Mouse::Down { button: MouseButton::Left, clicks: 2 | 3, .. } if !self.text.is_empty() => {
                let clicks = if let Mouse::Down { clicks, .. } = ev { clicks } else { 0 };
                let class = |c: char| c.is_alphanumeric();
                let here = class(self.text[self.cursor.min(self.text.len() - 1)]);
                let in_word = |c: &char| class(*c) == here;
                let in_line = |c: &char| !self.multi_line || !matches!(c, '\r' | '\n');
                let keep: &dyn Fn(&char) -> bool = if clicks == 2 { &in_word } else { &in_line };
                let (before, after) = self.text.split_at(self.cursor);
                let start = self.cursor - before.iter().rev().take_while(|c| keep(c)).count();
                let end = self.cursor + after.iter().take_while(|c| keep(c)).count();
                self.mark = (start, end);
                self.skip_up = true;
                self.marking = false;
            }
            Mouse::Down { button: MouseButton::Left, pos, .. } => {
                if !at.contains(pos) {
                    return false;
                }
                self.blink_start = env.now;
                self.cursor = self.position_at(env, at.rect, pos);
                self.mark = (self.cursor, self.cursor);
                self.marking = true;
                self.show_cursor(env, at.rect);
            }
            Mouse::Move { pos, .. } if self.marking => {
                self.cursor = self.position_at(env, at.rect, pos);
                self.mark.1 = self.cursor;
                self.show_cursor(env, at.rect);
            }
            Mouse::Up { button: MouseButton::Left, pos } => {
                if std::mem::take(&mut self.skip_up) {
                    return true;
                }
                self.cursor = self.position_at(env, at.rect, pos);
                if std::mem::take(&mut self.marking) {
                    self.mark.1 = self.cursor;
                }
                self.show_cursor(env, at.rect);
            }
            _ => return false,
        }
        true
    }
}

/// Make every line end in a plain newline.
fn remove_cr(text: &mut Vec<char>, multi_line: bool, cursor: &mut usize) {
    if !multi_line || !text.contains(&'\r') {
        return;
    }
    let mut out = Vec::with_capacity(text.len());
    let mut new_cursor = *cursor;
    for (i, &c) in text.iter().enumerate() {
        if c != '\r' {
            out.push(c);
        } else if text.get(i + 1) != Some(&'\n') {
            out.push('\n');
        } else if i < *cursor {
            new_cursor -= 1;
        }
    }
    *text = out;
    *cursor = new_cursor;
}

/// Lines of a text: at newlines if `multi_line`, at spaces if `word_wrap`. A space where
/// a line is broken starts neither line; it stays between them.
fn break_text(
    fonts: &Fonts,
    font: Font,
    text: &[char],
    multi_line: bool,
    word_wrap: bool,
    width: i32,
) -> Vec<Range<usize>> {
    let measure = |r: Range<usize>| fonts.width(font, text[r].iter().copied());
    let mut lines = vec![];
    // The current line is `line..word`, then spaces from `space`, then the word.
    let (mut line, mut space, mut word) = (0, 0, 0);
    let mut length = 0;
    for (i, &c) in text.iter().enumerate() {
        let newline = multi_line && c == '\n';
        let last = i + 1 == text.len();
        if c != ' ' && !newline && !last {
            continue;
        }
        let word_end = if c == ' ' || newline { i } else { i + 1 };
        let (space_len, word_len) = (measure(space..word), measure(word..word_end));
        if word_wrap && length + word_len + space_len > width && space > line {
            lines.push(line..space);
            line = word;
            length = word_len;
        } else {
            length += space_len + word_len;
        }
        if newline {
            lines.push(line..i);
            line = i + 1;
            length = 0;
            (space, word) = (line, line);
        } else {
            (space, word) = (word_end, i + 1);
        }
    }
    lines.push(line..text.len());
    lines
}

impl Widget for EditBox {
    fn mouse(&mut self, env: &Env, at: Place, ev: Mouse, _: &mut Vec<Event>) -> bool {
        self.layout(env, at.rect);
        if let (Some(place), Some(bar)) = (self.bar_place(env, at), &mut self.bar) {
            if let Mouse::Wheel { up, .. } = ev {
                let to = bar.target() - (up * bar.small_step() as f32) as i32;
                bar.scroll_to(env, to, &mut vec![]);
                self.scroll.y = bar.pos();
                return true;
            }
            if bar.dragging() || (place.contains(ev.pos()) && !self.marking) {
                self.bar_focus |= matches!(ev, Mouse::Down { .. });
                bar.mouse(env, place, ev, &mut vec![]);
                self.scroll.y = bar.pos();
                return true;
            }
        }
        if matches!(ev, Mouse::Down { .. }) {
            self.bar_focus = false;
        }
        self.text_mouse(env, at, ev)
    }

    fn key(&mut self, env: &Env, at: Place, ev: &KeyEvent, out: &mut Vec<Event>) -> bool {
        let r = at.rect;
        self.layout(env, r);
        if self.bar_focus
            && let Some(bar) = &mut self.bar
        {
            let used = bar.key(env, at, ev, &mut vec![]);
            self.scroll.y = bar.pos();
            return used;
        }
        if !ev.pressed {
            return false;
        }
        let edited = |e: &mut Self, out: &mut Vec<Event>| e.changed(env, r, out);
        match ev.key {
            Key::Backspace | Key::Delete => {
                if !self.writable || self.text.is_empty() {
                    return true;
                }
                let mut range = self.selection();
                if range.is_empty() {
                    let forward = ev.key == Key::Delete;
                    let to = match (ev.ctrl, forward) {
                        (true, _) => self.word_edge(self.cursor, forward),
                        (_, true) => self.cursor + 1,
                        _ => self.cursor.saturating_sub(1),
                    };
                    range = self.cursor.min(to)..self.cursor.max(to).min(self.text.len());
                }
                self.replace(range, &[]);
                edited(self, out);
                return true;
            }
            Key::Left | Key::Right => {
                let forward = ev.key == Key::Right;
                let to = if ev.ctrl {
                    Some(self.word_edge(self.cursor, forward))
                } else if forward {
                    Some(self.cursor + 1)
                } else {
                    self.cursor.checked_sub(1)
                };
                match to.filter(|t| *t <= self.text.len()) {
                    Some(to) => self.go(to, ev.shift),
                    None if !ev.shift => self.mark = (0, 0),
                    None => {}
                }
            }
            Key::Home if ev.ctrl => self.go(0, ev.shift),
            Key::End if ev.ctrl => self.go(self.text.len(), ev.shift),
            Key::Home => self.go(self.lines[self.line_of(self.cursor)].start, ev.shift),
            Key::End => self.go(self.lines[self.line_of(self.cursor)].end, ev.shift),
            Key::A if ev.ctrl => self.mark = (0, self.text.len()),
            Key::C if ev.ctrl => self.copy(out),
            Key::X if ev.ctrl => {
                self.copy(out);
                if self.writable && self.password.is_none() && !self.selection().is_empty() {
                    self.replace(self.selection(), &[]);
                    edited(self, out);
                }
                return true;
            }
            Key::V if ev.ctrl => {
                if self.writable {
                    out.push(Event::Paste);
                }
                return true;
            }
            _ if ev.ctrl => return false,
            Key::Enter => {
                if self.multi_line {
                    self.insert(env, r, "\n", out);
                } else {
                    out.push(Event::Enter);
                }
                return true;
            }
            Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                if !self.wraps() || (!self.multi_line && self.lines.len() < 2) {
                    return false;
                }
                let count = match ev.key {
                    Key::Up | Key::Down => 1,
                    // Three quarters of what can be seen.
                    _ => {
                        let h = self.line_height(env) as f32;
                        (0.75 * at.clip.height() as f32 / h).round() as i32
                    }
                };
                self.go(self.vertical(matches!(ev.key, Key::Down | Key::PageDown), count), ev.shift);
            }
            Key::Insert => self.overwrite ^= self.writable,
            Key::Escape | Key::Tab | Key::F(_) => return false,
            _ => {
                // Keys without a character, like Shift, are for nobody else either.
                if let Some(c) = ev.ch.filter(|c| !c.is_control()) {
                    self.insert(env, r, c.encode_utf8(&mut [0; 4]), out);
                }
                return true;
            }
        }
        self.blink_start = env.now;
        self.show_cursor(env, r);
        true
    }

    fn text(&mut self, env: &Env, at: Place, text: &str, out: &mut Vec<Event>) -> bool {
        self.layout(env, at.rect);
        self.insert(env, at.rect, text, out);
        true
    }

    fn paste(&mut self, env: &Env, at: Place, text: &str, out: &mut Vec<Event>) -> bool {
        self.layout(env, at.rect);
        let sel = self.selection();
        let new: Vec<char> = text.chars().collect();
        let len = self.text.len() - sel.len() + new.len();
        if self.writable && (self.max_len == 0 || len <= self.max_len) {
            let range = if sel.is_empty() { self.cursor..self.cursor } else { sel };
            self.replace(range, &new);
        }
        self.changed(env, at.rect, out);
        true
    }

    fn compose(&mut self, env: &Env, text: &str) {
        self.composed = if self.writable { text.chars().collect() } else { vec![] };
        self.blink_start = env.now;
    }

    fn caret(&self, env: &Env, at: Place) -> Option<TextCaret> {
        if !self.writable || self.bar_focus {
            return None;
        }
        let i = self.line_of(self.cursor);
        let (l, line) = (self.lines[i].clone(), self.line_rect(env, at.rect, i));
        let height = self.line_height(env);
        let x = line.min.x + self.width(env, l.start..self.cursor.clamp(l.start, l.end));
        let min = IVec2::new(x, line.min.y + ((line.height() - height) >> 1));
        let before = self.text[self.cursor.saturating_sub(TextCaret::CONTEXT)..self.cursor].iter().collect();
        Some(TextCaret { min, height, password: self.password.is_some(), before })
    }

    fn blur(&mut self) {
        self.composed.clear();
        self.marking = false;
        self.mark = (0, 0);
        self.bar_focus = false;
        if let Some(bar) = &mut self.bar {
            bar.blur();
        }
    }

    fn tick(&mut self, env: &Env, at: Place, _: &mut Vec<Event>) {
        self.layout(env, at.rect);
        if let (Some(place), Some(bar)) = (self.bar_place(env, at), &mut self.bar) {
            bar.tick(env, place, &mut vec![]);
            self.scroll.y = bar.pos();
        }
    }

    fn draw(&self, p: &mut Painter, at: Place, focused: bool) {
        let env = p.env;
        let (r, font) = (at.rect, self.font(&env));
        if focused && !self.composed.is_empty() {
            let (e, new) = self.with_composed(&env, r);
            e.draw(p, at, focused);
            let clip = e.frame(&env, r).clip(at.clip);
            let height = e.line_height(&env);
            for i in 0..e.lines.len() {
                let Some((from, to)) = e.extent(&env, r, i, &new) else { continue };
                let line = e.line_rect(&env, r, i);
                let bottom = line.min.y + ((line.height() - height) >> 1) + height;
                let under = IRect::new(from, bottom - (height / 14).max(1), to, bottom);
                p.fill(under, e.color.unwrap_or(skin::BUTTON_TEXT), Some(clip));
            }
            return;
        }
        let background = self.background.unwrap_or(match self.writable {
            true => Color(0x65FF_FFFF),
            false => Color::TRANSPARENT,
        });
        if !self.border {
            p.fill(r, background, Some(at.clip));
        } else if self.writable {
            skin::sunken_pane(p, r, Some(background), false, Some(at.clip));
        }
        let clip = self.frame(&env, r).clip(at.clip);
        let color = self.color.unwrap_or(skin::BUTTON_TEXT);
        let focused = focused && !self.bar_focus;
        let sel = self.selection();
        let v = |rect: IRect| rect.min.y + ((rect.height() - self.line_height(&env)) >> 1);
        for (i, l) in self.lines.iter().enumerate() {
            let line = self.line_rect(&env, r, i);
            if line.max.y < clip.min.y {
                continue;
            }
            if line.min.y > clip.max.y {
                break;
            }
            let text: String = self.shown(l.clone()).collect();
            p.plain_text(font, &text, IVec2::new(line.min.x, v(line)), color, Some(clip));
            let (from, to) = (sel.start.clamp(l.start, l.end), sel.end.clamp(l.start, l.end));
            if focused && from < to {
                let x = line.min.x + self.width(&env, l.start..from);
                let marked = IRect::new(x, line.min.y, line.min.x + self.width(&env, l.start..to), line.max.y);
                p.fill(marked, skin::HIGH_LIGHT, Some(clip));
                let text: String = self.shown(from..to).collect();
                let color = self.color.unwrap_or(skin::HIGH_LIGHT_TEXT);
                p.plain_text(font, &text, IVec2::new(x, v(line)), color, Some(clip));
            }
        }
        let blink_on = env.now.saturating_sub(self.blink_start) % (2 * BLINK_MS) < BLINK_MS;
        if self.writable && focused && blink_on {
            let i = self.line_of(self.cursor);
            let (l, line) = (self.lines[i].clone(), self.line_rect(&env, r, i));
            let x = line.min.x + self.width(&env, l.start..self.cursor.clamp(l.start, l.end));
            let pos = IVec2::new(x, v(line));
            if self.overwrite {
                let under: String = self.shown(self.cursor..self.text.len()).take(1).collect();
                let w = match env.fonts.width(font, under.chars()) {
                    0 => env.fonts.width(font, [CURSOR]),
                    w => w,
                };
                p.fill(IRect::new(x, line.min.y, x + w, line.max.y), skin::HIGH_LIGHT, Some(clip));
                p.plain_text(font, &under, pos, color, Some(clip));
            } else {
                p.plain_text(font, "_", pos, color, Some(clip));
            }
        }
        if let (Some(place), Some(bar)) = (self.bar_place(&env, at), &self.bar) {
            bar.draw(p, place, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::testing::*;

    struct T {
        e: EditBox,
        at: Place,
        out: Vec<Event>,
    }

    impl T {
        fn new(text: &str, multi: bool, width: i32) -> T {
            let mut e = EditBox::new(text, multi, multi, multi);
            e.font = Some(FONTS.default_mono());
            T { e, at: Place::free(IRect::new(0, 0, width, 100)), out: vec![] }
        }
        fn key(&mut self, key: Key, mods: &str) -> bool {
            let (shift, ctrl) = (mods.contains('s'), mods.contains('c'));
            let ev = KeyEvent { shift, ctrl, ..KeyEvent::press(key) };
            self.e.key(&env(0), self.at, &ev, &mut self.out)
        }
        fn typed(&mut self, s: &str) {
            for c in s.chars() {
                self.e.key(&env(0), self.at, &KeyEvent::typed(c), &mut self.out);
            }
        }
        fn mouse(&mut self, ev: Mouse) {
            self.e.mouse(&env(0), self.at, ev, &mut self.out);
        }
        fn lines(&mut self) -> Vec<String> {
            self.e.layout(&env(0), self.at.rect);
            self.e.lines.iter().map(|l| self.e.text[l.clone()].iter().collect()).collect()
        }
    }

    #[test]
    fn typing_and_selection() {
        let mut t = T::new("", false, 200);
        t.typed("hello world");
        t.key(Key::Left, "s");
        t.key(Key::Left, "sc");
        assert_eq!(t.e.selection(), 6..11);
        t.typed("ä");
        assert_eq!((t.e.text().as_str(), t.e.cursor()), ("hello ä", 7));
        t.key(Key::A, "c");
        t.key(Key::C, "c");
        assert_eq!(t.out.pop(), Some(Event::Copy("hello ä".into())));
        t.key(Key::X, "c");
        assert_eq!(t.e.text(), "");
        assert!(t.key(Key::V, "c"));
        assert_eq!(t.out.pop(), Some(Event::Paste));
        t.e.paste(&env(0), t.at, "abc", &mut t.out);
        t.key(Key::Home, "");
        t.key(Key::Delete, "");
        t.key(Key::End, "");
        t.key(Key::Backspace, "");
        t.key(Key::Right, "");
        assert_eq!((t.e.text().as_str(), t.e.cursor()), ("b", 1));
        assert!(t.key(Key::Enter, ""));
        assert_eq!(t.out.pop(), Some(Event::Enter));
        assert!(!t.key(Key::Escape, "") && !t.key(Key::Tab, "") && !t.key(Key::Up, ""));
    }

    #[test]
    fn words() {
        let mut t = T::new("one two, three", false, 300);
        for end in [3, 8, 14, 14] {
            t.key(Key::Right, "c");
            assert_eq!(t.e.cursor(), end);
        }
        for end in [9, 7, 4, 0] {
            t.key(Key::Left, "c");
            assert_eq!(t.e.cursor(), end);
        }
        t.key(Key::Delete, "c");
        assert_eq!(t.e.text(), " two, three");
    }

    #[test]
    fn lines_and_cursor() {
        let ch = FONTS.char_width(FONTS.default_mono(), 'x');
        // Room for eight characters beside the scroll bar and margins.
        let mut t = T::new("aaa bbb ccc\r\nddd\n\neeee", true, 10 + 21 + 8 * ch);
        assert_eq!(t.lines(), ["aaa bbb", "ccc", "ddd", "", "eeee"]);
        assert_eq!(t.e.text(), "aaa bbb ccc\nddd\n\neeee");
        t.key(Key::End, "");
        assert_eq!(t.e.cursor(), 7);
        t.key(Key::Down, "");
        assert_eq!(t.e.cursor(), 11);
        t.key(Key::Down, "");
        t.key(Key::Down, "");
        assert_eq!(t.e.cursor(), 16);
        t.key(Key::Down, "s");
        t.key(Key::Down, "s");
        assert_eq!(t.e.selection(), 16..21);
        t.key(Key::Home, "c");
        t.key(Key::Enter, "");
        assert_eq!(t.lines()[0], "");
    }

    #[test]
    fn scrolls_to_cursor() {
        let mut t = T::new(&"line\n".repeat(30), true, 200);
        let h = FONTS.line_height(FONTS.default_mono());
        t.key(Key::End, "c");
        assert!(t.e.bar_visible);
        // 98 pixels of text area inside the frame.
        assert_eq!(t.e.scroll.y, 31 * h - 98);
        t.key(Key::Home, "c");
        assert_eq!(t.e.scroll.y, 0);
        t.mouse(Mouse::Wheel { pos: IVec2::new(5, 5), up: -1.0, shift: false });
        assert_eq!(t.e.scroll.y, 3 * h);
        t.e.tick(&env(5), t.at, &mut vec![]);
        assert_eq!(t.e.scroll.y, 3 * h, "stays where the user put it");
        t.key(Key::A, "c");
        t.key(Key::Delete, "");
        assert!(!t.e.bar_visible && t.e.scroll.y == 0);
    }

    #[test]
    fn mouse_marking() {
        let ch = FONTS.char_width(FONTS.default_mono(), 'x');
        let mut t = T::new("one two three", false, 300);
        // Three pixels of frame; positions round at a small offset to the right.
        t.mouse(down(3 + 4 * ch, 50));
        t.mouse(Mouse::Move { pos: IVec2::new(3 + 7 * ch, 50), left: true });
        t.mouse(up(3 + 7 * ch, 50));
        assert_eq!(t.e.selection(), 4..7);
        t.mouse(down(3 + 9 * ch, 50));
        assert!(t.e.selection().is_empty());
        t.mouse(Mouse::Down { pos: IVec2::new(3 + 9 * ch, 50), button: MouseButton::Left, clicks: 2 });
        t.mouse(up(3 + 9 * ch, 50));
        assert_eq!(t.e.selection(), 8..13);
        t.mouse(Mouse::Down { pos: IVec2::new(3 + 9 * ch, 50), button: MouseButton::Left, clicks: 3 });
        assert_eq!(t.e.selection(), 0..13);
    }

    #[test]
    fn password_and_limits() {
        let mut t = T::new("secret", false, 200);
        t.e.password = Some('*');
        t.key(Key::A, "c");
        t.key(Key::C, "c");
        t.key(Key::X, "c");
        assert!(t.out.is_empty() && t.e.text() == "secret");
        let mut out = vec![];
        t.e.draw(&mut Painter::new(env(0), &mut out), t.at, true);
        let shown = |c: &ruanti_types::DrawCmd| matches!(c, ruanti_types::DrawCmd::Text { text, .. } if text.contains("sec"));
        assert!(!out.iter().any(shown));
        let mut t = T::new("abc", false, 200);
        t.e.max_len = 4;
        t.typed("xyz");
        assert_eq!(t.e.text(), "xabc");
        t.e.writable = false;
        t.key(Key::Delete, "");
        t.typed("q");
        assert_eq!(t.e.text(), "xabc");
        let mut t = T::new("ab\ncd", true, 200);
        t.key(Key::Insert, "");
        t.typed("12345");
        assert_eq!(t.e.text(), "12345\ncd");
    }
}
