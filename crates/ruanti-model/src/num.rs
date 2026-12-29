//! C's lenient number parsing. The text formats rely on it: `strtod` reads as far as it can and
//! returns 0 when there is no number at all.

pub fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

fn skip(s: &[u8], from: usize, pred: impl Fn(u8) -> bool) -> usize {
    s[from..]
        .iter()
        .position(|&c| !pred(c))
        .map_or(s.len(), |n| from + n)
}

/// Start (after blanks) and end of the longest prefix that is a decimal number.
fn decimal_span(s: &[u8]) -> Option<(usize, usize)> {
    let digit = |c: u8| c.is_ascii_digit();
    let start = skip(s, 0, is_space);
    let int = start + usize::from(matches!(s.get(start), Some(b'+' | b'-')));
    let int_end = skip(s, int, digit);
    let mut end = int_end;
    let mut digits = int_end - int;
    if s.get(int_end) == Some(&b'.') {
        end = skip(s, int_end + 1, digit);
        digits += end - int_end - 1;
    }
    if digits == 0 {
        return None;
    }
    if matches!(s.get(end), Some(b'e' | b'E')) {
        let exp = end + 1 + usize::from(matches!(s.get(end + 1), Some(b'+' | b'-')));
        let exp_end = skip(s, exp.min(s.len()), digit);
        if exp_end > exp {
            end = exp_end;
        }
    }
    Some((start, end))
}

/// `inf`, `infinity` and `nan`, which exporters do write.
fn special(s: &[u8]) -> Option<(f64, usize)> {
    let start = skip(s, 0, is_space);
    let word = start + usize::from(matches!(s.get(start), Some(b'+' | b'-')));
    let sign = if s.get(start) == Some(&b'-') {
        -1.0
    } else {
        1.0
    };
    let has = |w: &str| {
        s.get(word..word + w.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(w.as_bytes()))
    };
    if has("infinity") {
        Some((sign * f64::INFINITY, word + 8))
    } else if has("inf") {
        Some((sign * f64::INFINITY, word + 3))
    } else if has("nan") {
        Some((f64::NAN, word + 3))
    } else {
        None
    }
}

/// `0x1.8p3`: nobody writes these, but C reads them.
fn hexadecimal(s: &[u8]) -> Option<(f64, usize)> {
    let start = skip(s, 0, is_space);
    let signed = usize::from(matches!(s.get(start), Some(b'+' | b'-')));
    let int = start + signed + 2;
    if !s.get(start + signed..int)?.eq_ignore_ascii_case(b"0x") {
        return None;
    }
    let (mut value, mut scale, mut digits, mut point) = (0.0f64, 1.0f64, 0, false);
    let mut end = int;
    while let Some(&c) = s.get(end) {
        match (c as char).to_digit(16) {
            Some(d) => {
                value = value * 16.0 + f64::from(d);
                digits += 1;
                if point {
                    scale /= 16.0;
                }
            }
            None if c == b'.' && !point => point = true,
            None => break,
        }
        end += 1;
    }
    if digits == 0 {
        return None;
    }
    value *= scale;
    if matches!(s.get(end), Some(b'p' | b'P')) {
        let exp = end + 1 + usize::from(matches!(s.get(end + 1), Some(b'+' | b'-')));
        let exp_end = skip(s, exp.min(s.len()), |c| c.is_ascii_digit());
        if exp_end > exp {
            let exponent = std::str::from_utf8(&s[end + 1..exp_end])
                .ok()?
                .parse()
                .unwrap_or(9999);
            value *= 2f64.powi(exponent);
            end = exp_end;
        }
    }
    Some((if s[start] == b'-' { -value } else { value }, end))
}

/// Value and number of bytes used.
pub fn strtod(s: &[u8]) -> (f64, usize) {
    if let Some(hex) = hexadecimal(s) {
        return hex;
    }
    match decimal_span(s) {
        Some((a, b)) => {
            let text = std::str::from_utf8(&s[a..b]).unwrap_or("0");
            (text.parse().unwrap_or(0.0), b)
        }
        None => special(s).unwrap_or((0.0, 0)),
    }
}

pub fn strtof(s: &[u8]) -> f32 {
    if let Some((value, _)) = hexadecimal(s) {
        return value as f32;
    }
    match decimal_span(s) {
        Some((a, b)) => std::str::from_utf8(&s[a..b])
            .unwrap_or("0")
            .parse()
            .unwrap_or(0.0),
        None => special(s).map_or(0.0, |(v, _)| v as f32),
    }
}

/// `strtoul` with a 64-bit `long`, cut to 32 bits as the loaders do. Negative input wraps.
pub fn strtoul(s: &[u8]) -> (u32, usize) {
    let start = skip(s, 0, is_space);
    let first = start + usize::from(matches!(s.get(start), Some(b'+' | b'-')));
    let end = skip(s, first, |c| c.is_ascii_digit());
    if end == first {
        return (0, 0);
    }
    let value = s[first..end].iter().try_fold(0u64, |acc, c| {
        acc.checked_mul(10)?.checked_add(u64::from(c - b'0'))
    });
    let value = match value {
        Some(v) if s[start] == b'-' => v.wrapping_neg(),
        Some(v) => v,
        None => u64::MAX,
    };
    (value as u32, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hexadecimal_floats() {
        assert_eq!(strtod(b" -0x10,"), (-16.0, 6));
        assert_eq!(strtod(b"0x1.8p3z"), (12.0, 7));
        assert_eq!(strtod(b"0x"), (0.0, 1));
    }

    #[test]
    fn floats_stop_where_c_stops() {
        assert_eq!(strtod(b"1.5;"), (1.5, 3));
        assert_eq!(strtod(b"-.25e1x"), (-2.5, 6));
        assert_eq!(strtod(b"3e+"), (3.0, 1));
        assert_eq!(strtod(b"7."), (7.0, 2));
        assert_eq!(strtod(b"-"), (0.0, 0));
        assert_eq!(strtod(b"."), (0.0, 0));
        assert_eq!(strtod(b""), (0.0, 0));
        assert_eq!(strtof(b"1e"), 1.0);
        assert!(strtof(b"-nan").is_nan());
        assert_eq!(strtof(b"-inf"), f32::NEG_INFINITY);
    }

    #[test]
    fn integers_wrap_like_strtoul() {
        assert_eq!(strtoul(b" 12;"), (12, 3));
        assert_eq!(strtoul(b"-3"), (-3i32 as u32, 2));
        assert_eq!(strtoul(b"99999999999999999999"), (u32::MAX, 20));
        assert_eq!(strtoul(b".5"), (0, 0));
    }
}
