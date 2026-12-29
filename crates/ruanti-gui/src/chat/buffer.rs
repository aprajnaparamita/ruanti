//! The console's history, broken into lines of so many characters.
use crate::text::EnrichedString;
use ruanti_types::Color;

/// `chat_weblink_color`
const LINK_COLOR: Color = Color(0xFF88_88FF);

/// A piece of one screen line.
#[derive(Clone, Debug, PartialEq)]
pub struct Fragment {
    pub text: EnrichedString,
    /// Character column where it starts.
    pub column: usize,
    /// The address when this is part of a link.
    pub link: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FormattedLine {
    pub fragments: Vec<Fragment>,
    /// Starts a message.
    pub first: bool,
}

#[derive(Clone, Debug)]
struct Line {
    name: EnrichedString,
    text: EnrichedString,
}

/// Messages and, once [`ChatBuffer::reformat`] has given it a size, the screen lines
/// made of them.
#[derive(Clone, Debug)]
pub struct ChatBuffer {
    scrollback: usize,
    lines: Vec<Line>,
    formatted: Vec<FormattedLine>,
    cols: usize,
    rows: usize,
    /// Index of the screen line in the first row; negative while the text does not
    /// fill the rows.
    scroll: isize,
}

/// A fragment still to be placed. `end_line` closes the screen line after it.
struct Pending {
    fragment: Fragment,
    end_line: bool,
}

fn find(haystack: &[char], from: usize, needle: &str) -> Option<usize> {
    let needle: Vec<char> = needle.chars().collect();
    haystack.get(from..)?.windows(needle.len()).position(|w| w == needle).map(|p| p + from)
}

/// Break one message into screen lines of `cols` characters.
fn format(line: &Line, cols: usize, out: &mut Vec<FormattedLine>) -> usize {
    let plain = |s: &str, column| Fragment { text: EnrichedString::plain(s), column, link: None };
    let mut pending: std::collections::VecDeque<Pending> = Default::default();
    let mut push = |fragment| pending.push_back(Pending { fragment, end_line: false });
    let name_len = line.name.len();
    if name_len > 0 {
        push(plain("<", 0));
        push(Fragment { text: line.name.clone(), column: 0, link: None });
        push(plain("> ", 0));
    }
    // Continuation lines line up with the text after the name where that leaves room.
    let indent = match name_len {
        0 => 0,
        n if n + 3 <= cols / 2 => n + 3,
        _ => 2,
    };
    if indent >= cols {
        return 0;
    }

    let chars = line.text.chars();
    let len = chars.len();
    let mut added = 0;
    let mut next = FormattedLine { fragments: Vec::new(), first: true };
    let (mut column, mut at) = (0, 0);

    while !pending.is_empty() || at < len {
        while let Some(mut p) = pending.pop_front() {
            let room = cols - column;
            if p.fragment.text.len() <= room {
                p.fragment.column = column;
                column += p.fragment.text.len();
                next.fragments.push(p.fragment);
            } else {
                let text = &p.fragment.text;
                next.fragments.push(Fragment {
                    text: text.substr(0, room),
                    column,
                    link: p.fragment.link.clone(),
                });
                let rest = text.substr(room, text.len() - room);
                pending.push_front(Pending {
                    fragment: Fragment { text: rest, column: 0, link: p.fragment.link },
                    end_line: false,
                });
                column = cols;
            }
            if column == cols || p.end_line {
                out.push(std::mem::take(&mut next));
                added += 1;
                column = indent;
            }
        }

        if at >= len {
            continue;
        }
        // Fragments for the next screen line.
        let mut room = cols - column;
        let mut end_line = false;
        while !end_line {
            let left = len - at;
            let link_at = find(chars, at, "https://").or_else(|| find(chars, at, "http://")).map(|p| p - at);
            let mut take = left.min(room);
            // Where the last space within reach is, to end the fragment there.
            let mut space = (0..take).rev().find(|&i| chars[at + i].is_whitespace()).unwrap_or(0);
            let is_link = link_at == Some(0);
            match link_at {
                Some(0) => {
                    take = 6;
                    while take < left
                        && chars.get(at + take).is_some_and(|c| !c.is_whitespace() && !"'\";".contains(*c))
                    {
                        take += 1;
                    }
                    if chars.get(at + take - 1).is_some_and(|c| ",.".contains(*c)) {
                        take -= 1;
                    }
                    take = take.min(left);
                    space = take - 1;
                    end_line = take >= room;
                }
                Some(p) if p < room => {
                    space = p - 1;
                    take = p;
                }
                _ => end_line = true,
            }
            if space != 0 && take < left {
                take = space + 1;
            }
            let mut text = line.text.substr(at, take);
            let mut link = None;
            if is_link {
                let address = text.text();
                text = EnrichedString::plain(&address);
                text.set_default_color(LINK_COLOR);
                link = Some(address);
            }
            pending.push_back(Pending { fragment: Fragment { text, column: 0, link }, end_line });
            at += take;
            room = room.saturating_sub(take);
        }
    }

    if added == 0 || !next.fragments.is_empty() {
        out.push(next);
        added += 1;
    }
    added
}

impl ChatBuffer {
    pub fn new(scrollback: usize) -> Self {
        ChatBuffer {
            scrollback: scrollback.max(1),
            lines: Vec::new(),
            formatted: Vec::new(),
            cols: 0,
            rows: 0,
            scroll: 0,
        }
    }

    pub fn add_line(&mut self, name: EnrichedString, text: EnrichedString) {
        let line = Line { name, text };
        if self.rows > 0 {
            let at_bottom = self.scroll == self.bottom();
            let added = format(&line, self.cols, &mut self.formatted);
            if at_bottom {
                self.scroll += added as isize;
            }
        }
        self.lines.push(line);
        if self.lines.len() > self.scrollback {
            self.delete_oldest(self.lines.len() - self.scrollback);
        }
    }

    fn delete_oldest(&mut self, count: usize) {
        let at_bottom = self.scroll == self.bottom();
        let count = count.min(self.lines.len());
        self.lines.drain(..count);
        // The screen lines up to the start of the first message that stays.
        let gone = self
            .formatted
            .iter()
            .enumerate()
            .filter(|(_, l)| l.first)
            .nth(count)
            .map_or(self.formatted.len(), |(i, _)| i);
        self.formatted.drain(..gone);
        if at_bottom {
            self.scroll = self.bottom();
        } else {
            self.scroll_to(self.scroll - gone as isize);
        }
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.formatted.clear();
        self.scroll = 0;
    }

    /// Number of messages.
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn scroll_pos(&self) -> isize {
        self.scroll
    }

    /// Set the size in characters. Zero for either drops the screen lines.
    pub fn reformat(&mut self, cols: usize, rows: usize) {
        if cols == 0 || rows == 0 {
            (self.cols, self.rows, self.scroll) = (0, 0, 0);
            self.formatted.clear();
            return;
        }
        if (cols, rows) == (self.cols, self.rows) {
            return;
        }
        // Which message is at the top, when not following the end.
        let at_bottom = self.scroll == self.bottom();
        let above = self.formatted.iter().take(self.scroll.max(0) as usize).filter(|l| l.first).count();
        let mut restore = 0;
        if cols != self.cols {
            self.formatted.clear();
            for (i, line) in self.lines.iter().enumerate() {
                if i == above {
                    restore = self.formatted.len() as isize;
                }
                format(line, cols, &mut self.formatted);
            }
        }
        (self.cols, self.rows) = (cols, rows);
        if at_bottom {
            self.scroll = self.bottom();
        } else {
            self.scroll_to(restore);
        }
    }

    /// The screen line shown in a row, empty rows included.
    pub fn line(&self, row: usize) -> Option<&FormattedLine> {
        let index = self.scroll.checked_add_unsigned(row)?;
        self.formatted.get(usize::try_from(index).ok()?)
    }

    pub fn top(&self) -> isize {
        if self.rows == 0 {
            return 0;
        }
        (self.formatted.len() as isize - self.rows as isize).min(0)
    }

    pub fn bottom(&self) -> isize {
        if self.rows == 0 {
            return 0;
        }
        self.formatted.len() as isize - self.rows as isize
    }

    pub fn scroll_to(&mut self, scroll: isize) {
        self.scroll = scroll.max(self.top()).min(self.bottom());
    }

    pub fn scroll_by(&mut self, rows: isize) {
        self.scroll_to(self.scroll.saturating_add(rows));
    }
}
