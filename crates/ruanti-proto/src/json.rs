//! The small part of JSON that item metadata needs. Tolerant like JsonCpp, which writes
//! infinity as `1e+9999`.
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Array(Vec<Json>),
    Object(BTreeMap<String, Json>),
}

const MAX_DEPTH: u32 = 32;

impl Json {
    pub fn parse(s: &[u8]) -> Option<Json> {
        // Trailing text is ignored, as when JsonCpp reads one value from a stream.
        Parser { s, i: 0 }.value(0)
    }
    /// Member of an object; `Null` when missing or not an object.
    pub fn at(&self, key: &str) -> &Json {
        match self {
            Json::Object(m) => m.get(key).unwrap_or(&Json::Null),
            _ => &Json::Null,
        }
    }
    pub fn f32(&self) -> Option<f32> {
        match self {
            Json::Num(n) => Some(*n as f32),
            _ => None,
        }
    }
    /// Only whole numbers in range, like `Json::Value::isInt`.
    pub fn i32(&self) -> Option<i32> {
        match self {
            Json::Num(n) if *n == (*n as i32) as f64 => Some(*n as i32),
            _ => None,
        }
    }
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn peek(&mut self) -> Option<u8> {
        while self.s.get(self.i).is_some_and(u8::is_ascii_whitespace) {
            self.i += 1;
        }
        self.s.get(self.i).copied()
    }
    fn eat(&mut self, c: u8) -> Option<()> {
        (self.peek()? == c).then(|| self.i += 1)
    }
    fn word(&mut self, w: &str, v: Json) -> Option<Json> {
        self.s[self.i..].starts_with(w.as_bytes()).then(|| {
            self.i += w.len();
            v
        })
    }
    fn value(&mut self, depth: u32) -> Option<Json> {
        if depth > MAX_DEPTH {
            return None;
        }
        match self.peek()? {
            b'n' => self.word("null", Json::Null),
            b't' => self.word("true", Json::Bool(true)),
            b'f' => self.word("false", Json::Bool(false)),
            b'"' => self.string().map(Json::Str),
            b'[' => {
                self.i += 1;
                let mut out = Vec::new();
                if self.eat(b']').is_some() {
                    return Some(Json::Array(out));
                }
                loop {
                    out.push(self.value(depth + 1)?);
                    if self.eat(b',').is_none() {
                        self.eat(b']')?;
                        return Some(Json::Array(out));
                    }
                }
            }
            b'{' => {
                self.i += 1;
                let mut out = BTreeMap::new();
                if self.eat(b'}').is_some() {
                    return Some(Json::Object(out));
                }
                loop {
                    self.peek()?;
                    let key = self.string()?;
                    self.eat(b':')?;
                    out.insert(key, self.value(depth + 1)?);
                    if self.eat(b',').is_none() {
                        self.eat(b'}')?;
                        return Some(Json::Object(out));
                    }
                }
            }
            _ => {
                let rest = &self.s[self.i..];
                let n = rest
                    .iter()
                    .position(|b| !matches!(b, b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E'))
                    .unwrap_or(rest.len());
                self.i += n;
                std::str::from_utf8(&rest[..n]).ok()?.parse().ok().map(Json::Num)
            }
        }
    }
    fn hex4(&mut self) -> Option<u32> {
        let h = std::str::from_utf8(self.s.get(self.i..self.i + 4)?).ok()?;
        self.i += 4;
        u32::from_str_radix(h, 16).ok()
    }
    fn string(&mut self) -> Option<String> {
        if self.s.get(self.i) != Some(&b'"') {
            return None;
        }
        self.i += 1;
        let mut out = Vec::new();
        loop {
            let c = *self.s.get(self.i)?;
            self.i += 1;
            match c {
                b'"' => return Some(crate::read::lossy(&out)),
                b'\\' => {
                    let e = *self.s.get(self.i)?;
                    self.i += 1;
                    match e {
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let mut c = self.hex4()?;
                            if (0xD800..0xDC00).contains(&c) && self.s[self.i..].starts_with(b"\\u")
                            {
                                self.i += 2;
                                c = 0x10000 + ((c & 0x3FF) << 10 | self.hex4()? & 0x3FF);
                            }
                            let c = char::from_u32(c).unwrap_or(char::REPLACEMENT_CHARACTER);
                            out.extend(c.encode_utf8(&mut [0; 4]).as_bytes());
                        }
                        other => out.push(other),
                    }
                }
                _ => out.push(c),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values() {
        let j = Json::parse(
            br#" {"a":[1,null,-2.5e1],"b":{"c":"x\n\u00e9\ud83d\ude00"},"d":1e+9999} "#,
        )
        .unwrap();
        assert_eq!(j.at("a"), &Json::Array(vec![Json::Num(1.0), Json::Null, Json::Num(-25.0)]));
        assert_eq!(j.at("b").at("c"), &Json::Str("x\n\u{e9}\u{1F600}".into()));
        assert_eq!(j.at("d").f32(), Some(f32::INFINITY));
        assert_eq!(j.at("d").i32(), None);
        assert_eq!(Json::Num(1.5).i32(), None);
        assert_eq!(j.at("nope"), &Json::Null);
        for bad in ["", "{", "[1,", "{\"a\"}", "\"\\u12", "tru", "-", "[1 2]"] {
            assert_eq!(Json::parse(bad.as_bytes()), None, "{bad}");
        }
        assert_eq!(Json::parse("[".repeat(100_000).as_bytes()), None);
    }
}
