//! The small string helpers the texture grammar is defined in terms of. Their quirks decide how
//! malformed strings behave, so they are ported as they are.

/// `Strfnd`: splits a string at separators, one token per call.
pub(crate) struct Strfnd<'a> {
    s: &'a str,
    pos: usize,
}

impl<'a> Strfnd<'a> {
    pub fn new(s: &'a str) -> Self {
        Strfnd { s, pos: 0 }
    }

    pub fn at_end(&self) -> bool {
        self.pos >= self.s.len()
    }

    fn find(&self, from: usize, sep: u8) -> Option<usize> {
        self.s.as_bytes()[from..].iter().position(|&c| c == sep).map(|i| from + i)
    }

    /// The text up to the next `sep` (an ASCII byte), or everything left.
    pub fn next(&mut self, sep: u8) -> &'a str {
        if self.at_end() {
            return "";
        }
        let end = self.find(self.pos, sep).unwrap_or(self.s.len());
        let out = &self.s[self.pos..end];
        self.pos = end + 1;
        out
    }

    pub fn rest(&mut self) -> &'a str {
        let out = self.s.get(self.pos..).unwrap_or("");
        self.pos = self.s.len();
        out
    }

    /// Like `next`, but a separator preceded by `\` does not end the token.
    pub fn next_esc(&mut self, sep: u8) -> &'a str {
        if self.at_end() {
            return "";
        }
        let start = self.pos;
        loop {
            let Some(n) = self.find(self.pos, sep) else {
                self.pos = self.s.len();
                return &self.s[start..];
            };
            self.pos = n + 1;
            if !(n > 0 && self.s.as_bytes()[n - 1] == b'\\') {
                return &self.s[start..n];
            }
        }
    }
}

/// Removes one level of `\` escaping.
pub(crate) fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
        } else if let Some(next) = chars.next() {
            out.push(next);
        }
    }
    out
}

/// Escapes a texture string so it can be the argument of `[combine`, `[mask` and the like.
pub fn escape_modifier(s: &str) -> String {
    s.replace('\\', "\\\\").replace('^', "\\^").replace(':', "\\:")
}

/// C's `atoi`: leading blanks, a sign, then as many digits as there are; 0 if there are none.
pub(crate) fn atoi(s: &str) -> i32 {
    let s = s.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let (negative, digits) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let mut v: i64 = 0;
    for d in digits.bytes().take_while(u8::is_ascii_digit) {
        let d = i64::from(d - b'0');
        let d = if negative { -d } else { d };
        v = v.saturating_mul(10).saturating_add(d);
    }
    // `long` to `int` truncation, as glibc does it.
    v as i32
}

pub(crate) fn atoi_clamped(s: &str, min: i32, max: i32) -> i32 {
    atoi(s).clamp(min, max)
}

fn is_base64(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'+' || c == b'/'
}

fn base64_value(c: u8) -> u32 {
    u32::from(match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        _ => 63,
    })
}

/// Decodes base64 with optional padding, rejecting what `base64_is_valid` rejects.
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let n = b.iter().position(|&c| !is_base64(c)).unwrap_or(b.len());
    let padding = match n % 4 {
        0 => 0,
        2 if b"AQgw".contains(&b[n - 1]) => 2,
        3 if b"AEIMQUYcgkosw048".contains(&b[n - 1]) => 1,
        _ => return None,
    };
    let tail = &b[n..];
    if !tail.is_empty() && (tail.len() != padding || tail.iter().any(|&c| c != b'=')) {
        return None;
    }
    let mut out = Vec::with_capacity(n / 4 * 3 + 2);
    for group in b[..n].chunks(4) {
        let mut v = 0;
        for i in 0..4 {
            v = v << 6 | group.get(i).map_or(0, |&c| base64_value(c));
        }
        let bytes = [(v >> 16) as u8, (v >> 8) as u8, v as u8];
        out.extend_from_slice(&bytes[..group.len() - 1]);
    }
    Some(out)
}
