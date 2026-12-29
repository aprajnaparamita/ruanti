use super::{Event, Place, Widget};
use crate::event::{Key, KeyEvent, Mouse, MouseButton};
use crate::font::{Font, Fonts};
use crate::geom::IRect;
use crate::paint::{Align, Painter};
use crate::paint::Env;
use crate::skin;
use crate::text::EnrichedString;
use ruanti_types::{Color, IVec2};

/// Text that cannot be edited, with optional word wrap, frame and background.
#[derive(Clone, Debug, Default)]
pub struct Label {
    /// The text as shown, with the line breaks of the word wrap.
    pub text: EnrichedString,
    /// Default: the regular font.
    pub font: Option<Font>,
    pub align: (Align, Align),
    pub border: bool,
    pub background: Option<Color>,
}

impl Label {
    /// The text's own background escape is taken over.
    pub fn new(text: EnrichedString) -> Self {
        Label { background: text.background(), text, ..Default::default() }
    }
}

impl Widget for Label {
    fn draw(&self, p: &mut Painter, at: Place, _: bool) {
        let mut r = at.rect;
        if let Some(c) = self.background {
            p.fill(r, c, Some(at.clip));
        }
        if self.border {
            skin::sunken_pane(p, r, None, true, Some(at.clip));
            r.min.x += skin::TEXT_DISTANCE_X;
        }
        let font = self.font.unwrap_or_else(|| p.env.fonts.default_font());
        let size = p.env.fonts.dimension(font, self.text.chars().iter().copied());
        let place = |align, min: i32, max: i32, size: i32| match align {
            Align::Start => min,
            Align::Center => min.midpoint(max) - size / 2,
            Align::End => max - size,
        };
        let pos = IVec2::new(
            place(self.align.0, r.min.x, r.max.x, size.x),
            place(self.align.1, r.min.y, r.max.y, size.y),
        );
        p.text(font, &self.text, pos, Some(at.clip));
    }
}

/// Break text into lines no wider than `width` where it has spaces.
pub fn wrap_words(fonts: &Fonts, font: Font, text: &EnrichedString, width: i32) -> EnrichedString {
    const SOFT_HYPHEN: char = '\u{ad}';
    let measure = |s: &EnrichedString| fonts.width(font, s.chars().iter().copied());
    let empty = || {
        let mut e = EnrichedString::default();
        e.set_default_color(text.default_color());
        e
    };
    let mut out = empty();
    let mut lines = 0;
    let mut add_line = |line: &EnrichedString| {
        if lines > 0 {
            out.push_same_color('\n');
        }
        lines += 1;
        out.append(line);
    };
    let (mut line, mut word, mut space) = (empty(), empty(), empty());
    let mut length = 0;
    let n = text.len();
    for (i, (&c, &color)) in text.chars().iter().zip(text.colors()).enumerate() {
        let newline = matches!(c, '\r' | '\n');
        let blank = newline || c == ' ';
        if !blank {
            word.push(c, color);
        }
        if !blank && i + 1 != n {
            continue;
        }
        if !word.is_empty() {
            let (space_len, word_len) = (measure(&space), measure(&word));
            if word_len > width {
                if let Some(at) = word.chars().iter().position(|c| *c == SOFT_HYPHEN) {
                    line.append(&word.substr(0, at));
                    line.push_same_color('-');
                    add_line(&line);
                    line = word.substr(at, word.len() - at);
                    length = measure(&line);
                } else {
                    if length > 0 {
                        add_line(&line);
                    }
                    line = word;
                    length = word_len;
                }
            } else if length > 0 && length + word_len + space_len > width {
                add_line(&line);
                line = word;
                length = word_len;
            } else {
                line.append(&space);
                line.append(&word);
                length += space_len + word_len;
            }
            word = empty();
            space = empty();
        }
        if newline {
            line.append(&space);
            add_line(&line);
            line = empty();
            space = empty();
            length = 0;
        } else if blank {
            space.push(c, color);
        }
    }
    line.append(&space);
    line.append(&word);
    add_line(&line);
    out
}

#[derive(Clone, Debug, Default)]
pub struct CheckBox {
    pub text: EnrichedString,
    pub checked: bool,
    pressed: bool,
}

impl CheckBox {
    pub fn new(text: EnrichedString, checked: bool) -> Self {
        CheckBox { text, checked, pressed: false }
    }

    fn toggle(&mut self, out: &mut Vec<Event>) {
        self.checked = !self.checked;
        out.push(Event::Changed);
    }
}

impl Widget for CheckBox {
    fn mouse(&mut self, _: &Env, at: Place, ev: Mouse, out: &mut Vec<Event>) -> bool {
        match ev {
            Mouse::Down { button: MouseButton::Left, .. } => self.pressed = true,
            Mouse::Up { button: MouseButton::Left, pos } => {
                if std::mem::take(&mut self.pressed) && at.contains(pos) {
                    self.toggle(out);
                }
            }
            _ => return false,
        }
        true
    }

    fn key(&mut self, _: &Env, _: Place, ev: &KeyEvent, out: &mut Vec<Event>) -> bool {
        match (ev.pressed, self.pressed) {
            (true, _) if ev.activates() => self.pressed = true,
            (true, true) if ev.key == Key::Escape => self.pressed = false,
            (false, true) if ev.activates() => {
                self.pressed = false;
                self.toggle(out);
            }
            _ => return false,
        }
        true
    }

    fn blur(&mut self) {
        self.pressed = false;
    }

    fn draw(&self, p: &mut Painter, at: Place, _: bool) {
        let clip = Some(at.clip);
        let size = p.env.skin.check_box_width;
        let min = IVec2::new(at.rect.min.x, (at.rect.height() - size) / 2 + at.rect.min.y);
        let r = IRect::from_size(min, IVec2::splat(size));
        let fill = if self.pressed { skin::FOCUSED_EDITABLE } else { skin::EDITABLE };
        skin::sunken_pane(p, r, Some(fill), false, clip);
        if self.checked {
            skin::check_mark(p, r.center(), clip);
        }
        let text = at.rect.with(|r| r.min.x += size + 5);
        p.text_in(p.env.fonts.default_font(), &self.text, text, (Align::Start, Align::Center), clip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::testing::*;

    fn wrap(s: &str, columns: i32) -> String {
        let font = FONTS.default_mono();
        let width = columns * FONTS.char_width(font, 'x');
        wrap_words(&FONTS, font, &EnrichedString::plain(s), width).text()
    }

    #[test]
    fn wrapping() {
        assert_eq!(wrap("one two three", 7), "one two\nthree");
        assert_eq!(wrap("one two three", 100), "one two three");
        assert_eq!(wrap("one  two", 3), "one\ntwo");
        assert_eq!(wrap("a verylongword b", 6), "a\nverylongword\nb");
        assert_eq!(wrap("very\u{ad}long", 5), "very-\n\u{ad}long");
        assert_eq!(wrap("a\n\nb\n", 5), "a\n\nb\n");
        assert_eq!(wrap("", 5), "");
        assert_eq!(wrap(" x ", 5), " x ");
    }

    #[test]
    fn check_box() {
        let mut c = CheckBox::default();
        let at = Place::free(IRect::new(0, 0, 100, 20));
        let mut out = vec![];
        c.mouse(&env(0), at, down(5, 5), &mut out);
        c.mouse(&env(0), at, up(50, 10), &mut out);
        assert!(c.checked && out == [Event::Changed]);
        c.mouse(&env(0), at, down(5, 5), &mut out);
        c.mouse(&env(0), at, up(500, 10), &mut out);
        assert!(c.checked && out.len() == 1);
        c.key(&env(0), at, &KeyEvent::press(Key::Space), &mut out);
        assert!(c.checked);
        c.key(&env(0), at, &KeyEvent::release(Key::Space), &mut out);
        assert!(!c.checked && out.len() == 2);
    }
}
