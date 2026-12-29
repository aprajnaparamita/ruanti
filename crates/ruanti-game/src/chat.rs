//! Chat: what was said, what was typed, and not typing faster than servers allow.
use ruanti_proto::{ChatKind, ChatMessage};
use std::collections::VecDeque;
use std::time::Duration;

/// Lines and typed messages to remember.
const HISTORY: usize = 1500;
/// Seconds after which a line leaves the screen.
const RECENT_AGE: f32 = 60.0;
/// What servers allow by default. They drop what is more, and kick in the end. The reference
/// client allows itself 10 and loses messages this way.
const MESSAGES_PER_10S: f32 = 8.0;

#[derive(Clone, Debug, PartialEq)]
pub struct ChatLine {
    pub kind: ChatKind,
    /// The player who said it, or empty.
    pub sender: String,
    /// The whole line, `<sender>` included, still with colour and translation escapes.
    pub text: String,
    /// Unix time by the server's clock; 0 for lines of the client itself.
    pub timestamp: u64,
    /// Seconds since it arrived.
    pub age: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Chat {
    /// Oldest first.
    pub lines: VecDeque<ChatLine>,
    /// Messages the player has typed, oldest first, without duplicates.
    pub typed: VecDeque<String>,
    waiting: VecDeque<String>,
    allowance: f32,
    last_sent: Option<Duration>,
}

impl Chat {
    /// The newest lines, at most `max`, that are not too old to be shown while playing.
    pub fn recent(&self, max: usize) -> impl Iterator<Item = &ChatLine> {
        let skip = self.lines.len().saturating_sub(max);
        self.lines.iter().skip(skip).filter(|l| l.age <= RECENT_AGE)
    }

    pub(crate) fn receive(&mut self, m: ChatMessage) {
        let text = if m.kind == ChatKind::Normal && !m.sender.is_empty() {
            format!("<{}> {}", m.sender, m.message)
        } else {
            m.message
        };
        let (kind, sender, timestamp) = (m.kind, m.sender, m.timestamp);
        self.push(ChatLine { kind, sender, text, timestamp, age: 0.0 });
    }

    /// Show a line that does not come from the server.
    pub fn local_message(&mut self, text: String) {
        let kind = ChatKind::System;
        self.push(ChatLine { kind, sender: String::new(), text, timestamp: 0, age: 0.0 });
    }

    fn push(&mut self, line: ChatLine) {
        if self.lines.len() >= HISTORY {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }

    pub(crate) fn step(&mut self, dtime: f32) {
        // Everything before the first old line is older still.
        self.lines.iter_mut().rev().take_while(|l| l.age <= RECENT_AGE).for_each(|l| l.age += dtime);
    }

    /// Queue a message; [`take_due`](Self::take_due) says when it may go.
    /// Returns false if too many are waiting already.
    pub(crate) fn send(&mut self, message: &str, max_waiting: usize) -> bool {
        self.typed.retain(|t| t != message);
        self.typed.push_back(message.to_owned());
        if self.typed.len() > HISTORY {
            self.typed.pop_front();
        }
        let room = self.waiting.len() < max_waiting;
        if room {
            self.waiting.push_back(message.to_owned());
        }
        room
    }

    pub(crate) fn take_due(&mut self, now: Duration) -> Option<String> {
        if self.waiting.is_empty() {
            return None;
        }
        let rate = MESSAGES_PER_10S / 8.0;
        let passed = self.last_sent.map_or(f32::MAX, |t| now.saturating_sub(t).as_secs_f32());
        let allowance = (self.allowance + passed * rate).min(MESSAGES_PER_10S);
        if allowance < 1.0 {
            return None;
        }
        self.allowance = allowance - 1.0;
        self.last_sent = Some(now);
        self.waiting.pop_front()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn say(kind: ChatKind, sender: &str) -> ChatMessage {
        ChatMessage { kind, sender: sender.into(), message: "hi".into(), timestamp: 5 }
    }

    #[test]
    fn lines() {
        let mut c = Chat::default();
        c.receive(say(ChatKind::Normal, "sam"));
        c.step(59.0);
        c.receive(say(ChatKind::Normal, ""));
        c.receive(say(ChatKind::Announce, "sam"));
        let text: Vec<_> = c.recent(6).map(|l| l.text.as_str()).collect();
        assert_eq!(text, ["<sam> hi", "hi", "hi"]);
        c.step(2.0);
        assert_eq!(c.recent(6).count(), 2);
        assert_eq!(c.recent(1).count(), 1);
        assert_eq!(c.lines.len(), 3);
        (0..2000).for_each(|_| c.receive(say(ChatKind::Raw, "")));
        assert_eq!(c.lines.len(), HISTORY);
    }

    #[test]
    fn a_burst_is_spread_out() {
        let mut c = Chat::default();
        for i in 0..14 {
            assert_eq!(c.send(&i.to_string(), 12), i < 12);
        }
        let at = |t| Duration::from_secs_f32(t);
        // Eight at once, the next after a second.
        let burst = std::iter::from_fn(|| c.take_due(at(5.0))).count();
        assert_eq!(burst, 8);
        assert_eq!(c.take_due(at(5.9)), None);
        assert_eq!(c.take_due(at(6.1)).as_deref(), Some("8"));
        assert_eq!(c.typed.len(), 14);
        c.send("3", 12);
        assert_eq!((c.typed.len(), c.typed.back().unwrap().as_str()), (14, "3"));
    }
}
