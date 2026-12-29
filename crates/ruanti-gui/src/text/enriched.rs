use super::{Translations, parse_color, read_escape, split_escaped, translate_string};
use ruanti_types::Color;

/// Text where every character has its own colour, plus an optional background.
///
/// The text up to the first colour escape follows the default colour, so changing that
/// recolours it afterwards.
#[derive(Clone, Debug, PartialEq)]
pub struct EnrichedString {
    chars: Vec<char>,
    colors: Vec<Color>,
    background: Option<Color>,
    default_color: Color,
    default_len: usize,
}

impl Default for EnrichedString {
    fn default() -> Self {
        EnrichedString {
            chars: Vec::new(),
            colors: Vec::new(),
            background: None,
            default_color: Color::WHITE,
            default_len: 0,
        }
    }
}

impl EnrichedString {
    /// Parse escape sequences. Translation marks are resolved first.
    pub fn new(s: &str, tr: Option<&Translations>) -> Self {
        Self::with_color(s, Color::WHITE, tr)
    }

    /// As [`EnrichedString::new`], starting in `color`. Only white text keeps following
    /// the default colour.
    pub fn with_color(s: &str, color: Color, tr: Option<&Translations>) -> Self {
        let mut e = Self::default();
        if s.contains('\x1b') {
            e.push_str(&translate_string(s, tr), color);
        } else {
            e.push_str(s, color);
        }
        e
    }

    /// Text without any escape handling, all in the default colour.
    pub fn plain(s: &str) -> Self {
        let chars: Vec<char> = s.chars().collect();
        EnrichedString {
            colors: vec![Color::WHITE; chars.len()],
            default_len: chars.len(),
            chars,
            ..Self::default()
        }
    }

    /// Append already translated text, applying colour escapes.
    pub fn push_str(&mut self, s: &str, color: Color) {
        let mut color = color;
        let mut use_default = self.default_len == self.chars.len() && color == self.default_color;
        let s: Vec<char> = s.chars().collect();
        let mut i = 0;
        while i < s.len() {
            if s[i] != '\x1b' {
                self.chars.push(s[i]);
                self.colors.push(color);
                i += 1;
                continue;
            }
            i += 1;
            let parts = split_escaped(&read_escape(&s, &mut i), '@');
            let Some(arg) = parts.get(1) else { continue };
            match parts[0].as_str() {
                "c" => {
                    color = parse_color(arg).unwrap_or(color);
                    if use_default {
                        self.default_len = self.chars.len();
                        use_default = false;
                    }
                }
                "b" => {
                    self.background =
                        Some(parse_color(arg).or(self.background).unwrap_or(Color::TRANSPARENT));
                }
                _ => {}
            }
        }
        if use_default {
            self.default_len = self.chars.len();
        }
    }

    pub fn push(&mut self, c: char, color: Color) {
        self.chars.push(c);
        self.colors.push(color);
    }

    /// Append a character in the colour of the one before it.
    pub fn push_same_color(&mut self, c: char) {
        self.push(c, self.colors.last().copied().unwrap_or(self.default_color));
    }

    pub fn append(&mut self, other: &EnrichedString) {
        let follows = self.default_len == self.chars.len();
        self.chars.extend_from_slice(&other.chars);
        self.colors.extend_from_slice(&other.colors);
        if follows {
            self.default_len += other.default_len;
            self.set_default_color(self.default_color);
        }
    }

    pub fn set_default_color(&mut self, color: Color) {
        self.default_color = color;
        self.colors[..self.default_len].fill(color);
    }

    pub fn default_color(&self) -> Color {
        self.default_color
    }

    pub fn set_background(&mut self, color: Color) {
        self.background = Some(color);
    }

    pub fn background(&self) -> Option<Color> {
        self.background
    }

    pub fn substr(&self, pos: usize, len: usize) -> EnrichedString {
        if pos >= self.chars.len() {
            return EnrichedString::default();
        }
        let end = pos.saturating_add(len).min(self.chars.len());
        let mut e = EnrichedString {
            chars: self.chars[pos..end].to_vec(),
            colors: self.colors[pos..end].to_vec(),
            background: self.background,
            default_color: self.default_color,
            default_len: self.default_len.saturating_sub(pos).min(end - pos),
        };
        e.set_default_color(self.default_color);
        e
    }

    /// Split at line feeds. Empty text gives one empty line.
    pub fn lines(&self) -> Vec<EnrichedString> {
        let mut out = Vec::new();
        let mut pos = 0;
        loop {
            let end = self.chars[pos..].iter().position(|&c| c == '\n').map(|e| pos + e);
            out.push(self.substr(pos, end.unwrap_or(self.chars.len()) - pos));
            match end {
                Some(e) => pos = e + 1,
                None => return out,
            }
        }
    }

    pub fn len(&self) -> usize {
        self.chars.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    pub fn chars(&self) -> &[char] {
        &self.chars
    }

    pub fn colors(&self) -> &[Color] {
        &self.colors
    }

    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    /// Runs of equal colour as `(first character, text, colour)`.
    pub fn runs(&self) -> impl Iterator<Item = (usize, &[char], Color)> {
        let mut at = 0;
        self.colors.chunk_by(|a, b| a == b).map(move |run| {
            let start = at;
            at += run.len();
            (start, &self.chars[start..at], run[0])
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Color = Color(0xFFFF_0000);

    #[test]
    fn colours_and_default() {
        let mut e = EnrichedString::new("ab\x1b(c@red)cd\x1b(c@nope)e\x1b(b@#0008)f", None);
        assert_eq!(e.text(), "abcdef");
        assert_eq!(e.background(), Some(Color(0x8800_0000)));
        e.set_default_color(Color::BLACK);
        assert_eq!(e.colors()[..2], [Color::BLACK; 2]);
        assert_eq!(e.colors()[2..], [RED; 4]);
        let runs: Vec<_> = e.runs().map(|(i, t, c)| (i, t.len(), c)).collect();
        assert_eq!(runs, [(0, 2, Color::BLACK), (2, 4, RED)]);
        let mut s = e.substr(1, 2);
        s.set_default_color(Color::WHITE);
        assert_eq!(s.colors(), [Color::WHITE, RED]);
    }

    #[test]
    fn line_splitting() {
        let e = EnrichedString::new("a\n\nb\n", None);
        let l: Vec<_> = e.lines().iter().map(EnrichedString::text).collect();
        assert_eq!(l, ["a", "", "b", ""]);
        assert_eq!(EnrichedString::default().lines().len(), 1);
    }

    #[test]
    fn hostile_escapes() {
        for s in ["\x1b", "\x1b(", "\x1b(c", "\x1b(c@)", "\x1b()", "\x1b(\\", "\x1b(c@red\\)"] {
            assert_eq!(EnrichedString::new(s, None).len(), 0, "{s:?}");
        }
    }
}
