//! Chat: the history of messages, the input line, the console that shows both and the
//! limit on how fast messages may be sent.
mod buffer;
mod console;
mod prompt;
#[cfg(test)]
mod tests;

pub use buffer::{ChatBuffer, FormattedLine, Fragment};
pub use console::{ChatAction, Console, ConsoleSettings};
pub use prompt::{Delete, Prompt, Scope};

use crate::text::{EnrichedString, Translations};
use std::collections::VecDeque;

/// Lines the console keeps.
const SCROLLBACK: usize = 1500;
/// How long a message stays on the game screen, in milliseconds.
const RECENT_MS: u64 = 60_000;

/// All messages received and the line being typed.
#[derive(Clone, Debug)]
pub struct Chat {
    pub console: ChatBuffer,
    pub prompt: Prompt,
    /// The lines on the game screen and when they arrived.
    recent: VecDeque<(u64, EnrichedString)>,
    recent_limit: usize,
}

impl Default for Chat {
    fn default() -> Self {
        Chat::new()
    }
}

impl Chat {
    pub fn new() -> Self {
        Chat {
            console: ChatBuffer::new(SCROLLBACK),
            prompt: Prompt::new("]", SCROLLBACK),
            recent: VecDeque::new(),
            recent_limit: 6,
        }
    }

    /// `recent_chat_messages`
    pub fn set_recent_limit(&mut self, lines: u32) {
        self.recent_limit = lines.clamp(2, 20) as usize;
        self.trim_recent();
    }

    /// Add a message as the server sent it. One of the form `<name> text` is laid out
    /// with its sender. Line breaks make separate lines.
    pub fn add_message(&mut self, message: &str, tr: Option<&Translations>, now: u64) {
        let (name, text) = message
            .strip_prefix('<')
            .and_then(|rest| rest.split_once('>'))
            .and_then(|(name, rest)| Some((name, rest.strip_prefix(' ')?)))
            .unwrap_or(("", message));
        let name = EnrichedString::new(name, tr);
        let text = EnrichedString::new(text, tr);
        if text.is_empty() {
            return;
        }
        let mut lines = text.lines();
        // A line break at the very end does not open another line.
        if lines.len() > 1 && lines.last().is_some_and(EnrichedString::is_empty) {
            lines.pop();
        }
        for line in lines {
            let mut shown = EnrichedString::default();
            if !name.is_empty() {
                shown.push('<', ruanti_types::Color::WHITE);
                shown.append(&name);
                shown.push('>', ruanti_types::Color::WHITE);
                shown.push(' ', ruanti_types::Color::WHITE);
            }
            shown.append(&line);
            self.recent.push_back((now, shown));
            self.console.add_line(name.clone(), line);
        }
        self.trim_recent();
    }

    fn trim_recent(&mut self) {
        while self.recent.len() > self.recent_limit {
            self.recent.pop_front();
        }
    }

    /// Forget lines that have been on the game screen long enough. Call once per frame.
    pub fn expire(&mut self, now: u64) {
        while self.recent.front().is_some_and(|(at, _)| now.saturating_sub(*at) > RECENT_MS) {
            self.recent.pop_front();
        }
    }

    /// Empty the game screen's chat; the console keeps everything.
    pub fn clear_recent(&mut self) {
        self.recent.clear();
    }

    /// The lines for the game screen, as one text.
    pub fn recent_text(&self) -> EnrichedString {
        let mut out = EnrichedString::default();
        for (i, (_, line)) in self.recent.iter().enumerate() {
            if i > 0 {
                out.push('\n', ruanti_types::Color::WHITE);
            }
            out.append(line);
        }
        out
    }
}

/// Messages a server accepts in ten seconds, as the client assumes.
const PER_10_S: f32 = 10.0;

/// Holds messages back so that the server does not kick for flooding.
#[derive(Clone, Debug)]
pub struct SendQueue {
    allowance: f32,
    /// In whole seconds, as Luanti counts.
    last_sent: u64,
    queue: VecDeque<String>,
}

impl SendQueue {
    const MAX_QUEUED: usize = 20;
    /// The most UTF-16 units the packet can carry.
    const MAX_UNITS: usize = u16::MAX as usize;

    pub fn new(now: u64) -> Self {
        SendQueue { allowance: 5.0, last_sent: now / 1000, queue: VecDeque::new() }
    }

    fn earned(&self, now: u64) -> f32 {
        self.allowance + (now / 1000).saturating_sub(self.last_sent) as f32 * (PER_10_S / 8.0)
    }

    fn take(&mut self, now: u64) -> bool {
        if self.earned(now) < 1.0 {
            return false;
        }
        self.allowance = self.earned(now).min(PER_10_S) - 1.0;
        self.last_sent = now / 1000;
        true
    }

    /// Take a typed message. Returns it when it may be sent at once; otherwise it waits
    /// for [`SendQueue::poll`], unless too many are waiting already. Empty messages are
    /// dropped. The length the server allows is the server's to check.
    pub fn send(&mut self, mut message: String, now: u64) -> Option<String> {
        let mut units = 0;
        if let Some((end, _)) = message.char_indices().find(|(_, c)| {
            units += c.len_utf16();
            units > Self::MAX_UNITS
        }) {
            message.truncate(end);
        }
        if message.is_empty() {
            return None;
        }
        if self.take(now) {
            return Some(message);
        }
        if self.queue.len() < Self::MAX_QUEUED {
            self.queue.push_back(message);
        }
        None
    }

    /// The next waiting message that is due. Call once per frame.
    pub fn poll(&mut self, now: u64) -> Option<String> {
        if self.queue.is_empty() || !self.take(now) {
            return None;
        }
        self.queue.pop_front()
    }
}
