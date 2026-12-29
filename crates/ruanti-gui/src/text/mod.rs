//! Text handling shared by formspecs, HUD, chat and name tags: escape sequences,
//! colours, translations and the small string helpers the formspec syntax needs.
mod color;
mod enriched;
mod plural;
mod translate;

pub use color::{parse_color, parse_color_alpha};
pub use enriched::EnrichedString;
pub use plural::PluralForm;
pub use translate::{Translations, translate_string};

/// What Luanti shows in place of text that is not UTF-8.
pub const INVALID_UTF8: &str = "<invalid UTF-8 string>";

/// Decode text for display. Bad UTF-8 replaces the whole string, as in Luanti.
pub fn decode_utf8(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap_or(INVALID_UTF8)
}

/// Split at unescaped delimiters, keeping the backslashes in the tokens.
/// Always gives at least one token; a lone backslash at the end is dropped.
pub fn split_escaped(s: &str, delim: char) -> Vec<String> {
    split_escaped_n(s, delim, usize::MAX)
}

/// Like [`split_escaped`] but gives up after `max` tokens.
pub fn split_escaped_n(s: &str, delim: char, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut escaped = false;
    for c in s.chars() {
        if escaped {
            cur.push('\\');
            cur.push(c);
            escaped = false;
        } else if c == delim {
            if out.len() + 1 >= max {
                break;
            }
            out.push(std::mem::take(&mut cur));
        } else if c == '\\' {
            escaped = true;
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

/// Remove one level of backslash escaping.
pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            out.extend(it.next());
        } else {
            out.push(c);
        }
    }
    out
}

/// Escape text so that it can be put inside a formspec element.
pub fn formspec_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | ']' | '[' | ';' | ',' | '$') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// One escape sequence of the form `ESC x` or `ESC ( ... )`. `i` points just after the
/// escape character and is moved past the sequence. Returns the contents.
pub(crate) fn read_escape(s: &[char], i: &mut usize) -> String {
    let mut out = String::new();
    match s.get(*i) {
        None => {}
        Some('(') => {
            *i += 1;
            let start = *i;
            while *i < s.len() && s[*i] != ')' {
                if s[*i] == '\\' {
                    *i += 1;
                }
                *i += 1;
            }
            let end = (*i).min(s.len());
            out.extend(&s[start..end]);
            *i = (*i + 1).min(s.len());
        }
        Some(&c) => {
            out.push(c);
            *i += 1;
        }
    }
    out
}

/// Remove all escape sequences (colours, translation marks).
pub fn strip_escapes(s: &str) -> String {
    if !s.contains('\x1b') {
        return s.to_owned();
    }
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\x1b' {
            i += 1;
            read_escape(&chars, &mut i);
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// C's `atoi`: leading spaces, sign, digits; anything else ends the number; saturates.
pub fn atoi(s: &str) -> i32 {
    let s = s.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
    let (neg, digits) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let mut v: i64 = 0;
    for d in digits.bytes().take_while(u8::is_ascii_digit) {
        v = (v * 10 + i64::from(d - b'0')).min(1 << 40);
    }
    (if neg { -v } else { v }).clamp(i32::MIN.into(), i32::MAX.into()) as i32
}

/// C's `atof` for decimal numbers: the longest numeric prefix, or 0. Never NaN.
pub fn atof(s: &str) -> f32 {
    let s = s.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
    let b = s.as_bytes();
    let digits = |mut i: usize| {
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        i
    };
    let start = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let int_end = digits(start);
    let mut end = int_end;
    if b.get(end) == Some(&b'.') {
        let frac = digits(end + 1);
        if frac > end + 1 || int_end > start {
            end = frac;
        }
    }
    if end == start {
        return 0.0;
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let sign = end + 1 + usize::from(matches!(b.get(end + 1), Some(b'+' | b'-')));
        let exp = digits(sign);
        if exp > sign {
            end = exp;
        }
    }
    s[..end].parse().unwrap_or(0.0)
}

/// Luanti's idea of a true value: `y`, `yes`, `true` or a non-zero number.
pub fn is_yes(s: &str) -> bool {
    let s = s.trim().to_ascii_lowercase();
    s == "y" || s == "yes" || s == "true" || atoi(&s) != 0
}

/// Insert a line break after every `row_len` characters. With `color_codes` the last
/// colour escape is repeated on each new row, and escapes do not count as characters.
pub fn wrap_rows(from: &str, row_len: usize, color_codes: bool) -> String {
    let row_len = row_len.max(1);
    let mut to = String::with_capacity(from.len());
    let mut last_color = String::new();
    let mut n = 0;
    let mut inside = false;
    for c in from.chars() {
        if inside {
            last_color.push(c);
            inside = c != ')';
        } else if color_codes && c == '\x1b' {
            inside = true;
            last_color.clear();
            last_color.push(c);
        } else {
            if n > 0 && n % row_len == 0 {
                to.push('\n');
                to.push_str(&last_color);
            }
            n += 1;
        }
        to.push(c);
    }
    to
}

/// Drop control characters from text a server sent, and either all escape sequences'
/// introducers or only those that are not Luanti's own.
pub fn sanitize_untrusted(s: &str, keep_escapes: bool) -> String {
    let s: Vec<char> = s
        .chars()
        .take_while(|&c| c != '\0')
        .filter(|&c| !(c < '\t' || ('\r'..'\x1b').contains(&c) || ('\x1c'..' ').contains(&c)))
        .collect();
    let letter = |i: usize| s.get(i).is_some_and(char::is_ascii_alphabetic);
    s.iter()
        .enumerate()
        .filter(|&(i, &c)| {
            c != '\x1b'
                || keep_escapes && if s.get(i + 1) == Some(&'(') { letter(i + 2) } else { letter(i + 1) }
        })
        .map(|(_, &c)| c)
        .collect()
}

/// `std::getline`-style splitting: no token after a trailing delimiter.
pub(crate) fn split_plain(s: &str, delim: char) -> Vec<&str> {
    let mut v: Vec<&str> = s.split(delim).collect();
    if v.last().is_some_and(|l| l.is_empty()) {
        v.pop();
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitting_keeps_escapes() {
        assert_eq!(split_escaped(r"a\;b;c\\;d", ';'), [r"a\;b", r"c\\", "d"]);
        assert_eq!(split_escaped("", ';'), [""]);
        assert_eq!(split_escaped("a;", ';'), ["a", ""]);
        assert_eq!(split_escaped(r"a\", ';'), ["a"]);
        assert_eq!(unescape(r"a\;b\\c\"), r"a;b\c");
        assert_eq!(formspec_escape(r"a[b],c;d\$"), r"a\[b\]\,c\;d\\\$");
        assert_eq!(unescape(&formspec_escape(r"a[b],c;d\$")), r"a[b],c;d\$");
    }

    #[test]
    fn numbers_like_c() {
        assert_eq!(atoi(" -12abc"), -12);
        assert_eq!(atoi("99999999999999999999"), i32::MAX);
        assert_eq!(atoi("x"), 0);
        assert_eq!(atof("1.5x"), 1.5);
        assert_eq!(atof(".5"), 0.5);
        assert_eq!(atof("-3."), -3.0);
        assert_eq!(atof("2e2"), 200.0);
        assert_eq!(atof("2e"), 2.0);
        assert_eq!(atof("."), 0.0);
        assert_eq!(atof("nan"), 0.0);
        assert!(is_yes(" True ") && is_yes("5") && is_yes("y") && !is_yes("0") && !is_yes("no"));
    }

    // Cases from the reference's own unit tests for these functions.
    #[test]
    fn wrapping_and_sanitising() {
        assert_eq!(wrap_rows("12345678", 4, false), "1234\n5678");
        assert_eq!(wrap_rows("äöüß", 2, false), "äö\nüß");
        assert_eq!(wrap_rows("\x1b(c@red)1234", 2, true), "\x1b(c@red)12\n\x1b(c@red)34");
        assert_eq!(sanitize_untrusted("a\x01b\tc\nd\0e", true), "ab\tc\nd");
        assert_eq!(sanitize_untrusted("\x1b(T@es)Red\x1bE", true), "\x1b(T@es)Red\x1bE");
        assert_eq!(sanitize_untrusted("\x1b[31mRed\x1b(7", true), "[31mRed(7");
        assert_eq!(sanitize_untrusted("\x1b(T@es)Red\x1bE", false), "(T@es)RedE");
        assert_eq!(strip_escapes("\x1b(c@#f00)hi\x1bE!\x1b"), "hi!");
        assert_eq!(strip_escapes("\x1b(unclosed"), "");
    }
}
