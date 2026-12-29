//! A JSON reader as lenient as the one Luanti uses: comments, trailing commas and anything after
//! the document are accepted.
use std::collections::BTreeMap;

/// Real files nest less than ten deep. Keeps the stack small in the browser.
const MAX_DEPTH: u32 = 200;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    /// Whole numbers from 0 keep all their digits.
    Index(u64),
    Number(f64),
    String(String),
    Array(Vec<Value>),
    Object(BTreeMap<String, Value>),
}

struct Parser<'a> {
    text: &'a [u8],
    pos: usize,
}

pub fn parse(text: &[u8]) -> Result<Value, String> {
    let text = text.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(text);
    let mut p = Parser { text, pos: 0 };
    p.value(0)
        .map_err(|what| format!("invalid JSON: {what} at byte {}", p.pos))
}

type Parsed<T> = Result<T, &'static str>;

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.get(self.pos).copied()
    }

    fn eat(&mut self, token: &[u8]) -> bool {
        let found = self.text[self.pos..].starts_with(token);
        if found {
            self.pos += token.len();
        }
        found
    }

    fn skip_to(&mut self, end: &[u8]) -> bool {
        let found = self.text[self.pos..]
            .windows(end.len())
            .position(|w| w == end);
        self.pos = found.map_or(self.text.len(), |n| self.pos + n + end.len());
        found.is_some()
    }

    fn blanks(&mut self) -> Parsed<()> {
        loop {
            while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
                self.pos += 1;
            }
            if self.eat(b"//") {
                while !matches!(self.peek(), None | Some(b'\n' | b'\r')) {
                    self.pos += 1;
                }
            } else if self.eat(b"/*") {
                if !self.skip_to(b"*/") {
                    return Err("unfinished comment");
                }
            } else {
                return Ok(());
            }
        }
    }

    fn value(&mut self, depth: u32) -> Parsed<Value> {
        if depth > MAX_DEPTH {
            return Err("nested too deeply");
        }
        self.blanks()?;
        match self.peek() {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => self.string().map(Value::String),
            Some(b'0'..=b'9' | b'-' | b'+') => self.number(),
            _ if self.eat(b"true") => Ok(Value::Bool(true)),
            _ if self.eat(b"false") => Ok(Value::Bool(false)),
            _ if self.eat(b"null") => Ok(Value::Null),
            _ => Err("expected a value"),
        }
    }

    fn object(&mut self, depth: u32) -> Parsed<Value> {
        self.pos += 1;
        let mut members = BTreeMap::new();
        loop {
            self.blanks()?;
            if self.eat(b"}") {
                return Ok(Value::Object(members));
            }
            if self.peek() != Some(b'"') {
                return Err("expected a name");
            }
            let name = self.string()?;
            self.blanks()?;
            if !self.eat(b":") {
                return Err("expected ':'");
            }
            members.insert(name, self.value(depth + 1)?);
            self.blanks()?;
            if !self.eat(b",") && self.peek() != Some(b'}') {
                return Err("expected ',' or '}'");
            }
        }
    }

    fn array(&mut self, depth: u32) -> Parsed<Value> {
        self.pos += 1;
        let mut items = Vec::new();
        loop {
            self.blanks()?;
            if self.eat(b"]") {
                return Ok(Value::Array(items));
            }
            items.push(self.value(depth + 1)?);
            self.blanks()?;
            if !self.eat(b",") && self.peek() != Some(b']') {
                return Err("expected ',' or ']'");
            }
        }
    }

    fn number(&mut self) -> Parsed<Value> {
        let rest = &self.text[self.pos..];
        let len = rest
            .iter()
            .position(|c| !matches!(c, b'0'..=b'9' | b'.' | b'+' | b'-' | b'e' | b'E'))
            .unwrap_or(rest.len());
        let text = std::str::from_utf8(&rest[..len]).map_err(|_| "bad number")?;
        let value = match text.parse::<u64>() {
            Ok(n) if text.as_bytes()[0] != b'+' => Value::Index(n),
            _ => Value::Number(text.parse().map_err(|_| "bad number")?),
        };
        self.pos += len;
        Ok(value)
    }

    fn string(&mut self) -> Parsed<String> {
        self.pos += 1;
        let mut out = Vec::new();
        loop {
            let rest = &self.text[self.pos..];
            let len = rest
                .iter()
                .position(|&c| c == b'"' || c == b'\\')
                .ok_or("unfinished string")?;
            out.extend_from_slice(&rest[..len]);
            self.pos += len + 1;
            if rest[len] == b'"' {
                return Ok(match String::from_utf8(out) {
                    Ok(s) => s,
                    Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
                });
            }
            let escape = self.peek().ok_or("unfinished string")?;
            self.pos += 1;
            out.push(match escape {
                b'"' | b'/' | b'\\' => escape,
                b'b' => 8,
                b'f' => 12,
                b'n' => b'\n',
                b'r' => b'\r',
                b't' => b'\t',
                b'u' => {
                    let mut code = self.hex4()?;
                    if (0xD800..0xDC00).contains(&code) {
                        if !self.eat(b"\\u") {
                            return Err("half a surrogate pair");
                        }
                        code = 0x10000 + ((code & 0x3FF) << 10) + (self.hex4()? & 0x3FF);
                    }
                    let c = char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER);
                    out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                    continue;
                }
                _ => return Err("bad escape"),
            });
        }
    }

    fn hex4(&mut self) -> Parsed<u32> {
        let digits = self.text.get(self.pos..self.pos + 4).ok_or("bad escape")?;
        self.pos += 4;
        digits.iter().try_fold(0, |acc, &c| {
            (c as char)
                .to_digit(16)
                .map(|d| acc * 16 + d)
                .ok_or("bad escape")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_what_jsoncpp_accepts() {
        let v = parse(
            b"\xEF\xBB\xBF /* a */ {\"a\": [1, 2.5, -3, 4.0,], // b\n \"a\\u00e9\": null,} x",
        )
        .unwrap();
        let Value::Object(o) = v else { panic!() };
        assert_eq!(
            o["a"],
            Value::Array(vec![
                Value::Index(1),
                Value::Number(2.5),
                Value::Number(-3.0),
                Value::Number(4.0)
            ])
        );
        assert_eq!(o["a\u{e9}"], Value::Null);
    }

    #[test]
    fn last_duplicate_wins() {
        let Value::Object(o) = parse(br#"{"a":1,"a":2}"#).unwrap() else {
            panic!()
        };
        assert_eq!(o["a"], Value::Index(2));
    }

    #[test]
    fn rejects_broken_text() {
        for bad in [
            "", "{", "[1", "{\"a\"}", "{a:1}", "[,]", "\"abc", "tru", "1.2.3", "/*",
        ] {
            assert!(parse(bad.as_bytes()).is_err(), "{bad}");
        }
        assert!(parse(&b"[".repeat(1_000_000)).is_err());
    }
}
