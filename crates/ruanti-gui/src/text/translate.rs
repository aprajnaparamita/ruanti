use super::{PluralForm, decode_utf8, read_escape, split_escaped, split_plain};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// Depth of translated arguments inside arguments. The wire format has no limit, so a
/// server could otherwise exhaust the stack.
const MAX_NESTING: u32 = 64;

/// The translation catalogue of one server: every `.tr`, `.po` and `.mo` file it sent
/// for the client's language.
#[derive(Clone, Debug, Default)]
pub struct Translations {
    simple: HashMap<String, String>,
    plural: HashMap<String, (Arc<PluralForm>, Vec<String>)>,
}

fn key(domain: &str, text: &str) -> String {
    format!("{domain}|{text}")
}

/// `mod.de.tr` without its extension, or `None` when it is not a translation file.
fn stem(filename: &str) -> Option<&str> {
    let s = [".tr", ".po", ".mo"].iter().find_map(|e| filename.strip_suffix(e))?;
    (!s.is_empty()).then_some(s)
}

impl Translations {
    pub fn is_translation_file(filename: &str) -> bool {
        stem(filename).is_some()
    }

    /// The language in the file name: `de` for `mod.de.tr`. Empty when there is none.
    pub fn file_language(filename: &str) -> &str {
        stem(filename).and_then(|s| s.rsplit_once('.')).map_or("", |(_, l)| l)
    }

    pub fn clear(&mut self) {
        self.simple.clear();
        self.plural.clear();
    }

    pub fn len(&self) -> usize {
        self.simple.len() + self.plural.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get<'a>(&'a self, domain: &str, text: &'a str) -> &'a str {
        self.simple.get(&key(domain, text)).map_or(text, String::as_str)
    }

    pub fn get_plural<'a>(&'a self, domain: &str, text: &'a str, n: u64) -> &'a str {
        self.plural
            .get(&key(domain, text))
            .and_then(|(form, v)| v.get(form.index(n)))
            .filter(|t| !t.is_empty())
            .map_or(text, String::as_str)
    }

    /// The first translation loaded for a text wins.
    pub fn add(&mut self, domain: &str, text: &str, translated: String) {
        if !translated.is_empty() {
            self.simple.entry(key(domain, text)).or_insert(translated);
        }
    }

    fn add_plural(&mut self, domain: &str, form: Option<&Arc<PluralForm>>, texts: [&str; 2], tr: &[String]) {
        let Some(form) = form else {
            log::warn!("plural translation without Plural-Forms in {domain}");
            return;
        };
        if tr.len() != form.count() {
            log::warn!("{domain}: expected {} plural forms, got {}", form.count(), tr.len());
            return;
        }
        for t in texts {
            self.plural.entry(key(domain, t)).or_insert_with(|| (form.clone(), tr.to_vec()));
        }
    }

    /// Load a file by its extension. Unknown extensions are ignored with a warning.
    pub fn load(&mut self, filename: &str, data: &[u8]) {
        let base = filename.split('.').next().unwrap_or_default();
        if stem(filename).is_none() {
            log::warn!("not a translation file: {filename}");
        } else if filename.ends_with(".tr") {
            self.load_tr(data);
        } else if filename.ends_with(".po") {
            self.load_po(base, data);
        } else {
            self.load_mo(base, data);
        }
    }

    fn load_tr(&mut self, data: &[u8]) {
        let mut lines = data.split(|&b| b == b'\n');
        let mut domain = String::new();
        while let Some(raw) = lines.next() {
            let line = decode_utf8(raw.strip_suffix(b"\r").unwrap_or(raw));
            if let Some(d) = line.strip_prefix("# textdomain:") {
                domain = d.split(':').next().unwrap_or_default().trim().to_owned();
            }
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut cur = Cursor { line, lines: &mut lines };
            let Some(source) = cur.word(true) else {
                log::warn!("malformed translation line {line:?} in {domain}");
                continue;
            };
            let translated = cur.word(false).unwrap_or_default();
            self.add(&domain, &source, translated);
        }
    }

    fn load_po(&mut self, base: &str, data: &[u8]) {
        let mut entry: BTreeMap<String, String> = BTreeMap::new();
        let mut last_key = String::new();
        let mut form = None;
        // A fuzzy comment belongs to the entry after it, which may start before the
        // previous one has been stored.
        let (mut skip, mut skip_last) = (false, false);
        for raw in data.split(|&b| b == b'\n') {
            let line = decode_utf8(raw.strip_suffix(b"\r").unwrap_or(raw));
            if let Some(comment) = line.strip_prefix('#') {
                if comment.starts_with(',') && format!("{comment} ").contains(" fuzzy ") {
                    if entry.is_empty() { skip_last = true } else { skip = true }
                }
                continue;
            }
            let Some((prefix, text)) = parse_po_line(line) else { continue };
            if prefix.is_empty() {
                if let Some(v) = entry.get_mut(&last_key) {
                    v.push_str(&text);
                }
                continue;
            }
            if prefix == "msgctxt" || prefix == "msgid" && entry.contains_key("msgid") {
                if entry.contains_key("msgid") {
                    if !skip_last {
                        self.po_entry(base, &mut form, &entry);
                    }
                    entry.clear();
                    skip_last = skip;
                } else if !entry.is_empty() {
                    log::warn!("{base}: entry without msgid");
                    entry.clear();
                    skip_last = skip;
                }
            } else {
                skip = false;
            }
            if entry.contains_key(prefix) {
                log::warn!("{base}: duplicate {prefix:?}");
                continue;
            }
            prefix.clone_into(&mut last_key);
            entry.insert(last_key.clone(), text);
        }
        if !skip_last && entry.get("msgid").is_some_and(|m| !m.is_empty()) {
            self.po_entry(base, &mut form, &entry);
        }
    }

    fn po_entry(&mut self, base: &str, form: &mut Option<Arc<PluralForm>>, e: &BTreeMap<String, String>) {
        let id = e.get("msgid").map_or("", String::as_str);
        if id.is_empty() {
            read_header(form, e.get("msgstr").map_or("", String::as_str));
            return;
        }
        let domain = e.get("msgctxt").map_or(base, String::as_str);
        if let Some(id_plural) = e.get("msgid_plural") {
            let forms: Vec<String> =
                (0..).map_while(|i| e.get(&format!("msgstr[{i}]")).cloned()).collect();
            self.add_plural(domain, form.as_ref(), [id, id_plural], &forms);
        } else if let Some(t) = e.get("msgstr") {
            self.add(domain, id, t.clone());
        } else {
            log::warn!("{base}: {id:?} has no msgstr");
        }
    }

    fn load_mo(&mut self, base: &str, data: &[u8]) {
        let word = |be: bool, at: u64| {
            let at = usize::try_from(at).ok()?;
            let b: [u8; 4] = data.get(at..at.checked_add(4)?)?.try_into().ok()?;
            Some(if be { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) })
        };
        let be = match word(false, 0) {
            Some(0x9504_12de) => false,
            Some(0xde12_0495) => true,
            _ => {
                log::warn!("{base}: not a .mo file");
                return;
            }
        };
        let (Some(0), Some(count), Some(from), Some(to)) =
            (word(be, 4), word(be, 8), word(be, 12), word(be, 16))
        else {
            log::warn!("{base}: unsupported .mo file");
            return;
        };
        let end = |off: u32| u64::from(off) + 8 * u64::from(count);
        if end(from).max(end(to)) > data.len() as u64 {
            log::warn!("{base}: truncated .mo file");
            return;
        }
        // Each string is followed by a NUL that its length does not count.
        let string = |table: u32, i: u32| {
            let at = u64::from(table) + 8 * u64::from(i);
            let (len, off) = (word(be, at)? as usize, word(be, at + 4)? as usize);
            let end = off.checked_add(len)?;
            (data.get(end) == Some(&0)).then(|| &data[off..end])
        };
        let mut form = None;
        for i in 0..count {
            let (Some(id), Some(text)) = (string(from, i), string(to, i)) else {
                log::warn!("{base}: broken string {i} in .mo file");
                continue;
            };
            let text = decode_utf8(text);
            if id.is_empty() {
                read_header(&mut form, text);
                continue;
            }
            let (domain, id) = match id.iter().position(|&b| b == 4) {
                Some(p) => (decode_utf8(&id[..p]), &id[p + 1..]),
                None => (base, id),
            };
            match id.iter().position(|&b| b == 0) {
                Some(p) => {
                    let forms: Vec<String> =
                        split_plain(text, '\0').into_iter().map(str::to_owned).collect();
                    let ids = [decode_utf8(&id[..p]), decode_utf8(&id[p + 1..])];
                    self.add_plural(domain, form.as_ref(), ids, &forms);
                }
                None => self.add(domain, decode_utf8(id), text.to_owned()),
            }
        }
    }
}

fn read_header(form: &mut Option<Arc<PluralForm>>, header: &str) {
    if form.is_some() {
        return;
    }
    for line in header.split('\n').filter(|l| l.starts_with("Plural-Forms:")) {
        *form = PluralForm::parse_header(line).map(Arc::new);
        if form.is_none() {
            log::warn!("invalid {line:?}");
        }
    }
}

/// Position in a `.tr` file; an `@` at the end of a line continues on the next one.
struct Cursor<'a, 'b, L> {
    line: &'a str,
    lines: &'b mut L,
}

impl<'a, L: Iterator<Item = &'a [u8]>> Cursor<'a, '_, L> {
    /// Read up to an unescaped `=` (which must be there) or to the end.
    fn word(&mut self, until_eq: bool) -> Option<String> {
        let mut out = String::new();
        loop {
            let mut it = self.line.chars();
            let c = it.next();
            self.line = it.as_str();
            match c {
                None if until_eq => return None,
                None => return Some(out),
                Some('=') if until_eq => return Some(out),
                Some('@') => match it.next() {
                    Some(e) => {
                        self.line = it.as_str();
                        match e {
                            '=' => out.push('='),
                            'n' => out.push('\n'),
                            _ => out.extend(['@', e]),
                        }
                    }
                    None => {
                        out.push('\n');
                        self.line = decode_utf8(self.lines.next()?);
                    }
                },
                Some(c) => out.push(c),
            }
        }
    }
}

/// Split `keyword "text" "more"` into the keyword and the unescaped text.
fn parse_po_line(line: &str) -> Option<(&str, String)> {
    let (prefix, mut rest) = line.split_once('"')?;
    let mut text = String::new();
    loop {
        let bytes = rest.as_bytes();
        let mut end = 0;
        while *bytes.get(end)? != b'"' {
            end += 1 + usize::from(bytes[end] == b'\\');
        }
        unescape_c(&rest[..end], &mut text);
        let after = rest[end + 1..].trim_start();
        match after.strip_prefix('"') {
            Some(r) => rest = r,
            None if after.is_empty() => return Some((prefix.trim(), text)),
            None => return None,
        }
    }
}

fn unescape_c(s: &str, out: &mut String) {
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let rest = it.as_str();
        // Consume up to `max` digits of a base; gives the value and how many there were.
        let digits = |s: &str, radix: u32, max: usize| {
            s.chars()
                .take(max)
                .map_while(|c| c.to_digit(radix))
                .fold((0u32, 0usize), |(v, n), d| (v.saturating_mul(radix).saturating_add(d), n + 1))
        };
        let Some(e) = it.next() else { return };
        match e {
            'a' => out.push('\x07'),
            'b' => out.push('\x08'),
            'e' => out.push('\x1b'),
            'f' => out.push('\x0c'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'v' => out.push('\x0b'),
            '\\' | '\'' | '"' | '?' => out.push(e),
            '0'..='7' => {
                let (v, n) = digits(rest, 8, 3);
                out.extend(u8::try_from(v).ok().map(char::from));
                it = rest[n..].chars();
            }
            'x' => {
                let (v, n) = digits(&rest[1..], 16, usize::MAX);
                out.extend(char::from_u32(v).filter(|_| n > 0 && v <= 0xFFFF));
                it = rest[1 + n..].chars();
            }
            'u' | 'U' => {
                let want = if e == 'u' { 4 } else { 8 };
                let (v, n) = digits(&rest[1..], 16, want);
                if n == want {
                    out.push(char::from_u32(v).unwrap_or(char::REPLACEMENT_CHARACTER));
                }
                it = rest[1..].chars();
                it.by_ref().take(want).for_each(drop);
            }
            _ => {}
        }
    }
}

/// Resolve translation marks (`ESC(T@domain)...ESC E`). Other escapes stay in place.
/// Without a catalogue the original texts are used.
pub fn translate_string(s: &str, tr: Option<&Translations>) -> String {
    if !s.contains('\x1b') {
        return s.to_owned();
    }
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    translate_all(&chars, &mut i, tr, &mut out, MAX_NESTING);
    out
}

fn translate_all(s: &[char], i: &mut usize, tr: Option<&Translations>, out: &mut String, depth: u32) {
    while *i < s.len() {
        if s[*i] != '\x1b' {
            out.push(s[*i]);
            *i += 1;
            continue;
        }
        let start = *i;
        *i += 1;
        let parts = split_escaped(&read_escape(s, i), '@');
        match parts[0].as_str() {
            "E" => return,
            "T" if depth > 0 => {
                let domain = parts.get(1).map_or("", String::as_str);
                let number = parts.get(2).and_then(|n| plural_number(n));
                translate_one(s, i, tr, domain, number, out, depth - 1);
            }
            _ => out.extend(&s[start..*i]),
        }
    }
}

/// Large numbers keep their last six digits, as gettext advises.
fn plural_number(s: &str) -> Option<u64> {
    const MAX: u64 = 1_000_000;
    if s.is_empty() {
        return None;
    }
    s.chars().try_fold(0, |n, c| {
        let n = 10 * n + u64::from(c.to_digit(10)?);
        Some(if n >= 2 * MAX { n % MAX + MAX } else { n })
    })
}

fn translate_one(
    s: &[char],
    i: &mut usize,
    tr: Option<&Translations>,
    domain: &str,
    number: Option<u64>,
    out: &mut String,
    depth: u32,
) {
    // The catalogue is keyed by the text with `@1`..`@9` in place of the arguments.
    let mut args: Vec<String> = Vec::new();
    let mut template = String::new();
    while *i < s.len() {
        let c = s[*i];
        *i += 1;
        if c != '\x1b' {
            template.push(c);
            if c == '@' {
                template.push('@');
            }
            continue;
        }
        let parts = split_escaped(&read_escape(s, i), '@');
        match parts[0].as_str() {
            "E" => break,
            "F" => {
                let mut arg = String::new();
                translate_all(s, i, tr, &mut arg, depth);
                if args.len() < 9 {
                    args.push(arg);
                    template.push('@');
                    template.push(char::from(b'0' + args.len() as u8));
                }
            }
            _ => {}
        }
    }
    let translated = match (tr, number) {
        (None, _) => &template,
        (Some(t), Some(n)) => t.get_plural(domain, &template, n),
        (Some(t), None) => t.get(domain, &template),
    };
    let mut it = translated.chars();
    while let Some(c) = it.next() {
        if c != '@' {
            out.push(c);
            continue;
        }
        match it.next() {
            None | Some('@') => out.push('@'),
            Some(d) => {
                let arg = d.to_digit(10).and_then(|d| args.get((d as usize).wrapping_sub(1)));
                out.push_str(arg.map_or("", String::as_str));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(tr: &Translations, s: &str) -> String {
        translate_string(s, Some(tr))
    }

    #[test]
    fn tr_files() {
        let mut tr = Translations::default();
        tr.load(
            "m.de.tr",
            "# textdomain: m\r\n@1 Wool=@1 Wolle\r\nWhite=Weiß\na@=b=c@=d=e\nline@nbreak=x@ny\n\
             two@\nlines=zwei@\nZeilen\nWhite=Second\nEmpty=\nbroken\n# textdomain: n\nWhite=Blanc\n"
                .as_bytes(),
        );
        assert_eq!(t(&tr, "\x1b(T@m)\x1bF\x1b(T@m)White\x1bE\x1bE Wool\x1bE!"), "Weiß Wolle!");
        assert_eq!(t(&tr, "\x1b(T@n)White\x1bE"), "Blanc");
        assert_eq!(tr.get("m", "a=b"), "c=d=e");
        assert_eq!(tr.get("m", "line\nbreak"), "x\ny");
        assert_eq!(tr.get("m", "two\nlines"), "zwei\nZeilen");
        assert_eq!(tr.get("m", "Empty"), "Empty");
        assert_eq!(Translations::file_language("m.de.tr"), "de");
        assert_eq!(Translations::file_language("m.txt"), "");
    }

    #[test]
    fn untranslated_text_and_escapes() {
        let tr = Translations::default();
        for tr in [None, Some(&tr)] {
            let f = |s| translate_string(s, tr);
            assert_eq!(f("\x1b(T@a)x@y \x1bF1\x1bE\x1bE\x1b(c@red)z"), "x@y 1\x1b(c@red)z");
            assert_eq!(f("\x1b(T@a)x\x1b(c@red)y\x1bE"), "xy");
            assert_eq!(f("\x1bTold\x1bE style"), "old style");
        }
        let ten = "\x1b(T@a)".to_owned() + &"\x1bFv\x1bE".repeat(10) + "\x1bE";
        assert_eq!(translate_string(&ten, None), "v".repeat(9));
        // Neither deep nesting nor cut-off input may crash.
        translate_string(&"\x1b(T@a)\x1bF".repeat(50_000), None);
        for s in ["\x1b", "\x1b(T@a", "\x1b(T@a)", "\x1b(T@a)\x1bF", "\x1b(T@a)x\x1b"] {
            translate_string(s, None);
        }
    }

    const PO: &str = r#"
msgid ""
msgstr ""
"Content-Type: text/plain; charset=UTF-8\n"
"Plural-Forms: nplurals=2; plural=(n != 1);\n"

msgctxt "dom"
msgid "Hello"
msgstr "Hal" "lo\t\x21\u00e4\101"

#, fuzzy
msgid "Skipped"
msgstr "Nicht"

msgid "@1 egg"
msgid_plural "@1 eggs"
msgstr[0] "@1 Ei"
msgstr[1] "@1 Eier"
"#;

    #[test]
    fn po_files() {
        let mut tr = Translations::default();
        tr.load("base.de.po", PO.as_bytes());
        assert_eq!(tr.get("dom", "Hello"), "Hallo\t!äA");
        assert_eq!(tr.get("base", "Skipped"), "Skipped");
        let egg = |n: &str| t(&tr, &format!("\x1b(T@base@{n})\x1bF{n}\x1bE eggs\x1bE"));
        assert_eq!(egg("1"), "1 Ei");
        assert_eq!(egg("3"), "3 Eier");
        assert_eq!(egg("123456789012345678901"), "123456789012345678901 Eier");
        assert_eq!(egg("x"), "x eggs");
    }

    fn mo(be: bool, entries: &[(&[u8], &[u8])]) -> Vec<u8> {
        let w = |v: usize| if be { (v as u32).to_be_bytes() } else { (v as u32).to_le_bytes() };
        let n = entries.len();
        let mut out = Vec::new();
        for v in [0x950412de, 0, n, 28, 28 + 8 * n, 0, 0] {
            out.extend(w(v));
        }
        let mut blob = Vec::new();
        let base = 28 + 16 * n;
        for side in [0, 1] {
            for e in entries {
                let s = if side == 0 { e.0 } else { e.1 };
                out.extend(w(s.len()));
                out.extend(w(base + blob.len()));
                blob.extend_from_slice(s);
                blob.push(0);
            }
        }
        out.extend(blob);
        out
    }

    #[test]
    fn mo_files() {
        let entries: &[(&[u8], &[u8])] = &[
            (b"", b"Plural-Forms: nplurals=2; plural=n>1;\n"),
            (b"dom\x04Hello", b"Salut"),
            (b"one\0many", b"un\0plusieurs"),
            (b"World", b"Monde"),
        ];
        for be in [false, true] {
            let data = mo(be, entries);
            let mut tr = Translations::default();
            tr.load("b.fr.mo", &data);
            assert_eq!(tr.get("dom", "Hello"), "Salut");
            assert_eq!(tr.get("b", "World"), "Monde");
            assert_eq!(tr.get_plural("b", "many", 0), "un");
            assert_eq!(tr.get_plural("b", "one", 2), "plusieurs");
            for cut in 0..data.len() {
                Translations::default().load("b.fr.mo", &data[..cut]);
            }
        }
    }
}
