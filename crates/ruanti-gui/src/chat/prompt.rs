//! The line being typed, with its history and name completion.
use std::collections::BTreeSet;

const NAME_SEPARATOR: &str = ", ";

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

/// How far a cursor movement or deletion goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Character,
    Word,
    Line,
}

/// Which side of the cursor to delete on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delete {
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    line: Vec<char>,
    /// What the line was when sent, if it has been edited since.
    saved: Option<Vec<char>>,
}

impl Entry {
    fn same(&self, other: &Entry) -> bool {
        let unchanged = |e: &Entry| e.saved.as_ref().is_none_or(|s| *s == e.line);
        self.line == other.line && (self.saved == other.saved || unchanged(self) && unchanged(other))
    }
}

#[derive(Clone, Debug)]
pub struct Prompt {
    prompt: Vec<char>,
    line: Vec<char>,
    history: Vec<Entry>,
    /// The history entry being shown; its length while typing a new line.
    index: usize,
    limit: usize,
    /// Characters that fit after the prompt.
    cols: usize,
    /// First visible character.
    view: usize,
    cursor: usize,
    /// Length of the selection that starts at the cursor.
    selected: usize,
}

impl Prompt {
    pub fn new(prompt: &str, history_limit: usize) -> Self {
        Prompt {
            prompt: prompt.chars().collect(),
            line: Vec::new(),
            history: Vec::new(),
            index: 0,
            limit: history_limit,
            cols: 0,
            view: 0,
            cursor: 0,
            selected: 0,
        }
    }

    fn current(&self) -> &[char] {
        self.history.get(self.index).map_or(&self.line, |e| &e.line)
    }

    fn current_mut(&mut self) -> &mut Vec<char> {
        match self.history.get_mut(self.index) {
            Some(e) => {
                e.saved.get_or_insert_with(|| e.line.clone());
                &mut e.line
            }
            None => &mut self.line,
        }
    }

    pub fn line(&self) -> String {
        self.current().iter().collect()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Up to so many characters of the line in front of the cursor.
    pub fn before_cursor(&self, limit: usize) -> String {
        let end = self.cursor.min(self.current().len());
        self.current()[end.saturating_sub(limit)..end].iter().collect()
    }

    /// The selection's length in characters.
    pub fn selection_len(&self) -> usize {
        self.selected.min(self.current().len().saturating_sub(self.cursor))
    }

    pub fn selection(&self) -> String {
        self.current().iter().skip(self.cursor).take(self.selected).collect()
    }

    /// Insert at the cursor. Control characters, line breaks among them, become spaces.
    pub fn input(&mut self, text: &str) {
        let at = self.cursor.min(self.current().len());
        let added: Vec<char> = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        self.cursor = at + added.len();
        self.current_mut().splice(at..at, added);
        self.clamp_view();
    }

    /// The line with something inserted that is not part of it yet, only to be shown.
    pub fn with(&self, text: &str) -> Prompt {
        let mut shown = Prompt {
            prompt: self.prompt.clone(),
            line: self.current().to_vec(),
            history: Vec::new(),
            index: 0,
            ..*self
        };
        shown.input(text);
        shown
    }

    /// Put a sent line into the history, and go back to a new line.
    pub fn add_to_history(&mut self, line: &str) {
        let line: Vec<char> = line.chars().collect();
        let old = self.current().to_vec();
        // Sending an edited history entry leaves the original where it was.
        if let Some(e) = self.history.get_mut(self.index)
            && e.line == line
            && let Some(saved) = e.saved.take()
        {
            e.line = saved;
            let i = self.index;
            let entry = self.history[i].clone();
            if let Some(before) = self.history[..i].iter().position(|h| h.same(&entry)) {
                self.history.remove(before);
            } else if self.history[i + 1..].iter().any(|h| h.same(&entry)) {
                self.history.remove(i);
            }
        }
        if !line.is_empty() && self.history.last().is_none_or(|e| e.line != line) {
            let entry = Entry { line, saved: None };
            self.history.retain(|h| !h.same(&entry));
            self.history.push(entry);
        }
        if self.history.len() > self.limit {
            self.history.remove(0);
        }
        self.index = self.history.len();
        self.line = old;
    }

    /// Set the line and return what it was.
    pub fn replace(&mut self, line: &str) -> String {
        let old = self.line();
        let new: Vec<char> = line.chars().collect();
        self.cursor = new.len();
        self.view = new.len();
        self.selected = 0;
        *self.current_mut() = new;
        self.clamp_view();
        old
    }

    fn show(&mut self, index: usize) {
        self.index = index;
        self.cursor = self.current().len();
        self.view = self.cursor;
        self.selected = 0;
        self.clamp_view();
    }

    pub fn history_previous(&mut self) {
        if self.index > 0 {
            self.show(self.index - 1);
        }
    }

    pub fn history_next(&mut self) {
        if self.index < self.history.len() {
            self.show(self.index + 1);
        }
    }

    /// Where the cursor would get to.
    fn target(&self, right: bool, scope: Scope) -> usize {
        let line = self.current();
        let len = line.len();
        let mut at = self.cursor.min(len);
        match scope {
            Scope::Character => {
                return if right { (at + 1).min(len) } else { at.saturating_sub(1) };
            }
            Scope::Line => return if right { len } else { 0 },
            Scope::Word => {}
        }
        if right {
            while at < len && line[at].is_whitespace() {
                at += 1;
            }
            while at < len && !line[at].is_whitespace() {
                at += 1;
            }
            while at < len && line[at].is_whitespace() {
                at += 1;
            }
        } else {
            while at > 0 && line[at - 1].is_whitespace() {
                at -= 1;
            }
            while at > 0 && !line[at - 1].is_whitespace() {
                at -= 1;
            }
        }
        at
    }

    pub fn move_cursor(&mut self, right: bool, scope: Scope) {
        self.cursor = self.target(right, scope);
        self.selected = 0;
        self.clamp_view();
    }

    /// Extend the selection. It only grows, and starts at the leftmost place the cursor
    /// has been.
    pub fn select(&mut self, right: bool, scope: Scope) {
        let len = self.current().len();
        if scope == Scope::Line {
            (self.cursor, self.selected) = (0, len);
        } else {
            let to = self.target(right, scope);
            let old = self.cursor.min(len);
            self.cursor = to.min(old);
            self.selected = (self.selected + to.abs_diff(old)).min(len - self.cursor);
        }
        self.clamp_view();
    }

    /// Remove the selection, if any, and report whether there was one.
    pub fn delete_selection(&mut self) -> bool {
        let n = self.selection_len();
        if n > 0 {
            let at = self.cursor;
            self.current_mut().drain(at..at + n);
        }
        self.selected = 0;
        self.clamp_view();
        n > 0
    }

    /// Remove the selection, or else what lies beside the cursor.
    pub fn delete(&mut self, side: Delete, scope: Scope) {
        if self.delete_selection() {
            return;
        }
        let old = self.cursor.min(self.current().len());
        let to = self.target(side == Delete::Right, scope);
        self.cursor = to.min(old);
        let range = self.cursor..to.max(old);
        if !range.is_empty() {
            self.current_mut().drain(range);
        }
        self.clamp_view();
    }

    /// Complete the player name around the cursor. Returns the choices to show when
    /// there are several and nothing could be added.
    pub fn complete_name(&mut self, names: &BTreeSet<String>) -> Option<String> {
        let line = self.current().to_vec();
        let cursor = self.cursor.min(line.len());
        let start = cursor - line[..cursor].iter().rev().take_while(|c| is_name_char(**c)).count();
        let end = cursor + line[cursor..].iter().take_while(|c| is_name_char(**c)).count();
        if start == end {
            return None;
        }
        let prefix = &line[start..end];
        let same = |a: char, b: char| a.eq_ignore_ascii_case(&b);

        let mut matches = Vec::new();
        let mut common: Vec<char> = Vec::new();
        for name in names {
            let chars: Vec<char> = name.chars().collect();
            if chars.len() < prefix.len() || !prefix.iter().zip(&chars).all(|(a, b)| same(*a, *b)) {
                continue;
            }
            matches.push(name.as_str());
            if common.is_empty() {
                common = chars;
                continue;
            }
            let shared = common.iter().zip(&chars).take_while(|(a, b)| same(**a, **b)).count();
            if shared < common.len().min(chars.len()) {
                common.truncate(shared.max(prefix.len()));
            } else if chars.len() < common.len() {
                common = chars;
            }
        }
        if matches.is_empty() {
            return None;
        }
        if matches.len() > 1 && common.len() == prefix.len() {
            return Some(format!("Player names: {}", matches.join(NAME_SEPARATOR)));
        }
        if matches.len() == 1 {
            if prefix.len() == line.len() {
                common.extend([':', ' ']);
            } else if end == line.len() {
                common.push(' ');
            }
        }
        self.cursor = start + common.len();
        self.selected = 0;
        self.current_mut().splice(start..end, common);
        self.clamp_view();
        None
    }

    /// Set the width of the console in characters.
    pub fn reformat(&mut self, cols: usize) {
        if cols <= self.prompt.len() {
            self.cols = 0;
            self.view = self.cursor;
            return;
        }
        let len = self.current().len();
        let at_end = self.view + self.cols > len;
        self.cols = cols - self.prompt.len();
        if at_end {
            self.view = len;
        }
        self.clamp_view();
    }

    /// The prompt sign and as much of the line as fits.
    pub fn visible(&self) -> String {
        self.prompt.iter().chain(self.current().iter().skip(self.view).take(self.cols)).collect()
    }

    /// Column of the cursor in [`Prompt::visible`].
    pub fn visible_cursor(&self) -> usize {
        (self.cursor + self.prompt.len()).saturating_sub(self.view)
    }

    fn clamp_view(&mut self) {
        let len = self.current().len() as isize;
        let (cols, cursor) = (self.cols as isize, self.cursor as isize);
        self.view = if len < cols {
            0
        } else {
            (self.view as isize).min(len + 1 - cols).min(cursor).max(cursor - cols + 1).max(0) as usize
        };
    }
}
