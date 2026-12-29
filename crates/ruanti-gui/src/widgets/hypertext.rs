use super::{Event, Place, ScrollBar, Widget};
use crate::event::{KeyEvent, Mouse, MouseButton};
use crate::font::{Font, FontSpec, Fonts};
use crate::formspec::style::{Prop, Style};
use crate::geom::IRect;
use crate::item;
use crate::paint::{Align, Env, Painter};
use crate::text::{EnrichedString, atoi, is_yes, parse_color};
use ruanti_types::{Color, FontStyle, IVec2, ItemRotation, UVec2};
use std::collections::HashMap;
use std::sync::Arc;

type Attrs = HashMap<String, String>;

/// Style properties a tag sets. Unset ones come from the tags around it.
#[derive(Clone, Debug, Default, PartialEq)]
struct TagStyle {
    font_size: Option<i32>,
    mono: Option<bool>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    color: Option<Color>,
    hover_color: Option<Color>,
    halign: Option<HAlign>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum HAlign {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

impl HAlign {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "left" => HAlign::Left,
            "center" => HAlign::Center,
            "right" => HAlign::Right,
            "justify" => HAlign::Justify,
            _ => return None,
        })
    }
}

impl TagStyle {
    fn merge(&mut self, o: &TagStyle) {
        fn set<T: Copy>(a: &mut Option<T>, b: Option<T>) {
            *a = b.or(*a);
        }
        set(&mut self.font_size, o.font_size);
        set(&mut self.mono, o.mono);
        set(&mut self.bold, o.bold);
        set(&mut self.italic, o.italic);
        set(&mut self.underline, o.underline);
        set(&mut self.color, o.color);
        set(&mut self.hover_color, o.hover_color);
        set(&mut self.halign, o.halign);
    }

    fn set_attr(&mut self, name: &str, value: &str) {
        match name {
            "color" => self.color = parse_color(value).or(self.color),
            "hovercolor" => self.hover_color = parse_color(value).or(self.hover_color),
            // The reference stores these in a way that it later reads as "no", so only
            // the <b>, <i> and <u> tags have an effect.
            "bold" => self.bold = Some(false),
            "italic" => self.italic = Some(false),
            "underline" => self.underline = Some(false),
            "size" if is_int(value) => self.font_size = Some(atoi(value)),
            "font" if matches!(value, "mono" | "normal") => self.mono = Some(value == "mono"),
            _ => {}
        }
    }

    fn from_attrs(attrs: &Attrs) -> Self {
        let mut s = TagStyle::default();
        attrs.iter().for_each(|(k, v)| s.set_attr(k, v));
        s
    }

    fn font(&self, fonts: &Fonts) -> Font {
        let mono = self.mono.unwrap_or(false);
        let size = f64::from(self.font_size.unwrap_or(16).max(0));
        // Sizes are relative to a normal font of 16.
        let size = (size / 16.0 * f64::from(fonts.default_size(mono)) + 0.5).floor();
        let style = FontStyle {
            mono,
            bold: self.bold.unwrap_or(false),
            italic: self.italic.unwrap_or(false),
        };
        fonts.font(FontSpec { size: Some(size.clamp(1.0, 999.0) as u32), style })
    }
}

/// What C's `strtol` takes without leaving a rest.
fn is_int(s: &str) -> bool {
    let digits = s.trim_start().trim_start_matches(['+', '-']);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

#[derive(Debug)]
struct Tag {
    name: String,
    attrs: Attrs,
    style: TagStyle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Text,
    Space,
    Image,
    Item,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Float {
    Left,
    Right,
}

#[derive(Clone, Debug)]
struct Element {
    kind: Kind,
    text: String,
    style: TagStyle,
    /// The innermost link around this, if any.
    action: Option<Arc<Tag>>,
    float: Option<Float>,
    size: IVec2,
    // Filled in by the layout:
    font: Font,
    /// Space below the baseline.
    descent: i32,
    pos: IVec2,
    /// Including the gap a justified line leaves.
    draw_width: i32,
}

#[derive(Clone, Debug, Default)]
struct Paragraph {
    align: HAlign,
    elements: Vec<Element>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    Text,
    Tag,
    Newline,
}

struct Parser<'a> {
    text: &'a [char],
    root: TagStyle,
    /// Open tags, innermost last.
    open: Vec<Arc<Tag>>,
    element_tags: HashMap<String, TagStyle>,
    paragraph_tags: HashMap<String, TagStyle>,
    style: TagStyle,
    out: Vec<Paragraph>,
    /// Text goes on in the last paragraph or the last element.
    in_paragraph: bool,
    in_element: bool,
    paragraph_empty: bool,
    last_end: End,
    page: Page,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Page {
    margin: Option<i32>,
    valign: Align,
    background: Option<Option<Color>>,
}

impl<'a> Parser<'a> {
    fn new(text: &'a [char], color: Color) -> Self {
        let root = TagStyle {
            font_size: Some(16),
            color: Some(color),
            hover_color: Some(Color::argb(255, 255, 0, 0)),
            ..Default::default()
        };
        let d = TagStyle::default;
        let yes = Some(true);
        let element_tags = [
            ("action", TagStyle { color: Some(Color::argb(255, 0, 0, 255)), underline: yes, ..d() }),
            ("b", TagStyle { bold: yes, ..d() }),
            ("i", TagStyle { italic: yes, ..d() }),
            ("u", TagStyle { underline: yes, ..d() }),
            ("mono", TagStyle { mono: yes, ..d() }),
            ("normal", TagStyle { font_size: Some(16), ..d() }),
            ("big", TagStyle { font_size: Some(24), ..d() }),
            ("bigger", TagStyle { font_size: Some(36), ..d() }),
        ];
        let paragraph_tags = ["left", "center", "right", "justify"]
            .map(|n| (n.to_owned(), TagStyle { halign: HAlign::parse(n), ..d() }));
        Parser {
            text,
            style: root.clone(),
            root,
            open: vec![],
            element_tags: element_tags.map(|(n, s)| (n.to_owned(), s)).into(),
            paragraph_tags: paragraph_tags.into(),
            out: vec![],
            in_paragraph: false,
            in_element: false,
            paragraph_empty: true,
            last_end: End::Text,
            page: Page::default(),
        }
    }

    fn parse(&mut self) {
        let mut i = 0;
        let mut escape = false;
        while let Some(&c) = self.text.get(i) {
            i += 1;
            if matches!(c, '\r' | '\n') {
                if c == '\r' && self.text.get(i) == Some(&'\n') {
                    i += 1;
                }
                if self.in_paragraph {
                    self.end_paragraph(End::Newline);
                    self.enter_element(Kind::Space);
                }
                escape = false;
            } else if std::mem::take(&mut escape) {
                self.push(c);
            } else if c == '\\' {
                escape = true;
            } else if c == '<'
                && let Some(next) = self.tag(i)
            {
                i = next;
            } else {
                self.push(c);
            }
        }
        self.end_paragraph(End::Text);
    }

    fn end_paragraph(&mut self, reason: End) {
        if !self.in_paragraph {
            return;
        }
        let previous = std::mem::replace(&mut self.last_end, reason);
        if self.paragraph_empty
            && (reason == End::Tag || (reason == End::Newline && previous == End::Tag))
        {
            self.out.pop();
        }
        self.in_paragraph = false;
        self.in_element = false;
    }

    fn enter_element(&mut self, kind: Kind) {
        if !self.in_paragraph {
            let align = self.style.halign.unwrap_or_default();
            self.out.push(Paragraph { align, elements: vec![] });
            self.in_paragraph = true;
            self.in_element = false;
            self.paragraph_empty = true;
        }
        let Some(p) = self.out.last_mut() else { return };
        if self.in_element && p.elements.last().is_some_and(|e| e.kind == kind) {
            return;
        }
        p.elements.push(Element {
            kind,
            text: String::new(),
            style: self.style.clone(),
            action: self.open.iter().rfind(|t| t.name == "action").cloned(),
            float: None,
            size: IVec2::ZERO,
            font: Font { px: 0, style: FontStyle::default() },
            descent: 0,
            pos: IVec2::ZERO,
            draw_width: 0,
        });
        self.in_element = true;
    }

    fn last_element(&mut self) -> Option<&mut Element> {
        self.out.last_mut()?.elements.last_mut()
    }

    fn push(&mut self, c: char) {
        if matches!(c, ' ' | '\t') {
            if self.paragraph_empty {
                return;
            }
            self.enter_element(Kind::Space);
        } else {
            self.enter_element(Kind::Text);
            self.paragraph_empty = false;
        }
        if let Some(e) = self.last_element() {
            e.text.push(c);
        }
    }

    fn open_tag(&mut self, name: &str, attrs: Attrs, style: TagStyle) {
        self.in_element = false;
        self.open.push(Arc::new(Tag { name: name.to_owned(), attrs, style }));
    }

    fn close_tag(&mut self, name: &str) {
        if let Some(i) = self.open.iter().rposition(|t| t.name == name) {
            self.open.remove(i);
        }
    }

    /// Read a tag from after its `<`. Returns the position behind it, or `None` if it is
    /// not a valid tag and so just text.
    fn tag(&mut self, mut i: usize) -> Option<usize> {
        let closing = self.text.get(i) == Some(&'/');
        i += usize::from(closing);
        let len = self.text[i..].iter().position(|c| matches!(c, ' ' | '>'))?;
        let name: String = self.text[i..i + len].iter().collect();
        let (attrs, end) = self.attributes(i + len)?;
        let style = |s: &Self| s.element_tags.get(&name).cloned();
        match name.as_str() {
            "global" if closing => return None,
            "global" => self.global(&attrs),
            "style" => {
                if closing {
                    self.close_tag(&name);
                } else {
                    let style = TagStyle::from_attrs(&attrs);
                    self.open_tag(&name, attrs, style);
                }
                self.in_element = false;
            }
            "img" | "item" => self.picture(&name, closing, &attrs)?,
            "tag" => {
                let tag = attrs.get("name")?.clone();
                let style = TagStyle::from_attrs(&attrs);
                let paragraph = attrs.get("paragraph").is_some_and(|v| is_yes(v));
                let tags = if paragraph { &mut self.paragraph_tags } else { &mut self.element_tags };
                tags.insert(tag, style);
            }
            _ if let Some(style) = style(self) => {
                if closing {
                    self.close_tag(&name);
                } else {
                    if name == "action" {
                        attrs.get("name")?;
                    }
                    self.open_tag(&name, attrs, style);
                }
                self.in_element = false;
            }
            _ => {
                let style = self.paragraph_tags.get(&name).cloned()?;
                if closing {
                    self.close_tag(&name);
                } else {
                    self.open_tag(&name, attrs, style);
                }
                self.end_paragraph(End::Tag);
            }
        }
        self.style = self.root.clone();
        for t in &self.open {
            self.style.merge(&t.style);
        }
        Some(end)
    }

    /// `name=value` pairs up to and including the `>`.
    fn attributes(&self, mut i: usize) -> Option<(Attrs, usize)> {
        let at = |i: usize| self.text.get(i).copied();
        let mut attrs = Attrs::new();
        while at(i)? != '>' {
            while at(i)? == ' ' {
                i += 1;
                if at(i)? == '=' {
                    return None;
                }
            }
            let start = i;
            while !matches!(at(i)?, ' ' | '=') {
                i += 1;
                if at(i)? == '>' {
                    return None;
                }
            }
            let name = self.text[start..i].iter().collect();
            while at(i)? == ' ' {
                i += 1;
            }
            if at(i)? != '=' {
                return None;
            }
            i += 1;
            let quote = at(i).filter(|c| matches!(c, '"' | '\''));
            i += usize::from(quote.is_some());
            let mut value = String::new();
            let mut escape = false;
            loop {
                let c = at(i)?;
                let done = match quote {
                    Some(q) => c == q,
                    None => matches!(c, '>' | ' '),
                };
                if done && !escape {
                    break;
                }
                if quote.is_some() && !escape && c == '\\' {
                    escape = true;
                } else {
                    escape = false;
                    value.push(c);
                }
                i += 1;
            }
            i += usize::from(quote.is_some());
            attrs.insert(name, value);
        }
        Some((attrs, i + 1))
    }

    fn global(&mut self, attrs: &Attrs) {
        for (name, value) in attrs {
            match name.as_str() {
                "margin" if is_int(value) => {
                    self.page.margin = Some(atoi(value).clamp(-(1 << 16), 1 << 16));
                }
                "valign" => {
                    self.page.valign = match value.as_str() {
                        "top" => Align::Start,
                        "middle" => Align::Center,
                        "bottom" => Align::End,
                        _ => self.page.valign,
                    }
                }
                "background" if value == "none" => self.page.background = Some(None),
                "background" => {
                    if let Some(c) = parse_color(value) {
                        self.page.background = Some(Some(c));
                    }
                }
                "halign" => self.root.halign = HAlign::parse(value).or(self.root.halign),
                _ => self.root.set_attr(name, value),
            }
        }
    }

    fn picture(&mut self, name: &str, closing: bool, attrs: &Attrs) -> Option<()> {
        let source = attrs.get("name").filter(|_| !closing)?;
        let is_item = name == "item";
        if !is_item && (attrs.contains_key("rotate") || attrs.contains_key("angle")) {
            return None;
        }
        self.in_element = false;
        self.enter_element(if is_item { Kind::Item } else { Kind::Image });
        let side = |key: &str| attrs.get(key).map_or(0, |v| atoi(v).clamp(0, 1 << 16));
        if let Some(e) = self.last_element() {
            e.text.clone_from(source);
            e.float = match attrs.get("float").map(String::as_str) {
                Some("left") => Some(Float::Left),
                Some("right") => Some(Float::Right),
                _ => None,
            };
            e.size = IVec2::new(side("width"), side("height"));
        }
        self.in_element = false;
        Some(())
    }
}

/// Space between paragraphs and around floating pictures.
const MARGIN: i32 = 10;

/// `hypertext[]`: formatted text with links, pictures and items.
#[derive(Clone, Debug)]
pub struct HyperText {
    paragraphs: Vec<Paragraph>,
    margin: i32,
    valign: Align,
    background: Option<Color>,
    image: String,
    image_middle: IRect,
    border: bool,
    bar: ScrollBar,
    height: i32,
    /// Extra space above, from the vertical alignment.
    offset: i32,
    placed_for: Option<(IVec2, bool)>,
    hovered: Option<Arc<Tag>>,
}

impl HyperText {
    pub fn new(env: &Env, text: &str, style: &Style, background: Color, color: Color) -> Self {
        let chars: Vec<char> = text.chars().collect();
        let mut p = Parser::new(&chars, color);
        p.parse();
        let page = p.page;
        let mut paragraphs = p.out;
        for e in paragraphs.iter_mut().flat_map(|p| &mut p.elements) {
            size_element(env, e);
        }
        // Only a page colour wins over the style; `background=none` does not.
        let styled = match style.get(Prop::BgColor) {
            Some(_) => style.color(Prop::BgColor).unwrap_or_default(),
            None => background,
        };
        HyperText {
            paragraphs,
            margin: page.margin.unwrap_or(3),
            valign: page.valign,
            background: Some(page.background.flatten().unwrap_or(styled)),
            image: style.str(Prop::BgImg).to_owned(),
            image_middle: style.rect(Prop::BgImgMiddle).unwrap_or_default(),
            border: style.bool(Prop::Border, true),
            bar: ScrollBar::new(false),
            height: 0,
            offset: 0,
            placed_for: None,
            hovered: None,
        }
    }

    /// Height of the whole text when it is `width` wide.
    pub fn height_for(&mut self, width: i32) -> i32 {
        self.place(IVec2::new(width, i32::MAX));
        self.placed_for = None;
        self.height
    }

    /// Whether the pointer is over a link, so that it should look like a hand.
    pub fn over_link(&self) -> bool {
        self.hovered.is_some()
    }

    fn layout(&mut self, env: &Env, r: IRect) {
        let size = r.size();
        let bar = self.bar.max() > 0;
        if self.placed_for == Some((size, bar)) {
            return;
        }
        self.place(size);
        if self.height > size.y {
            self.place(size - IVec2::new(env.skin.scrollbar_size, 0));
            self.bar.set_steps((size.y as f32 * 0.1) as i32, (size.y as f32 * 0.5) as i32);
            self.bar.set_max((self.height - size.y).max(0));
            self.bar.page_size = Some(self.height);
        } else {
            self.bar.set_max(0);
        }
        self.placed_for = Some((size, self.bar.max() > 0));
    }

    fn bar_place(&self, env: &Env, at: Place) -> Option<Place> {
        (self.bar.max() > 0)
            .then(|| at.part(at.rect.with(|r| r.min.x = r.max.x - env.skin.scrollbar_size)))
    }

    /// Put all elements where they belong in a page of this size.
    fn place(&mut self, page: IVec2) {
        let margin = self.margin;
        let mut floats: Vec<IRect> = vec![];
        let mut y = 0;
        let mut y_margin = margin;
        for (n, p) in self.paragraphs.iter_mut().enumerate() {
            let gap = if n == 0 { y_margin } else { y_margin.max(MARGIN) };
            for e in &mut p.elements {
                let Some(float) = e.float else { continue };
                let x = match float {
                    Float::Left => margin,
                    Float::Right => page.x - e.size.x - margin,
                };
                e.pos = IVec2::new(x, y + gap);
                floats.push(IRect::from_size(e.pos, e.size));
            }
            y += gap;
            y_margin = MARGIN;
            let mut i = 0;
            while i < p.elements.len() {
                let (left, right);
                (left, right, y) = free_span(&floats, margin, page.x - margin, y);
                let height;
                (i, height) = place_line(p, i, left, right, y);
                y += height;
            }
        }
        y = floats.iter().map(|f| f.max.y).fold(y, i32::max);
        self.height = y + margin;
        self.offset = match self.valign {
            _ if self.height >= page.y => 0,
            Align::Start => 0,
            Align::Center => (page.y - self.height) / 2,
            Align::End => page.y - self.height,
        };
    }

    fn element_at(&self, r: IRect, p: IVec2) -> Option<&Element> {
        let p = p - r.min + IVec2::new(0, self.bar.pos() - self.offset);
        let mut all = self.paragraphs.iter().flat_map(|p| &p.elements);
        all.find(|e| IRect::from_size(e.pos, e.size).contains(p))
    }

    fn hover(&mut self, at: Place, p: IVec2) {
        let e = if at.rect.contains(p) { self.element_at(at.rect, p) } else { None };
        self.hovered = e.and_then(|e| e.action.clone());
    }
}

fn size_element(env: &Env, e: &mut Element) {
    match e.kind {
        Kind::Text | Kind::Space => {
            e.font = e.style.font(env.fonts);
            let text = EnrichedString::plain(&e.text);
            e.size = IVec2::new(
                env.fonts.width(e.font, text.chars().iter().copied()),
                env.fonts.line_height(e.font),
            );
            e.descent = e.size.y - 1 - env.fonts.ascender(e.font);
        }
        Kind::Image | Kind::Item => {
            if e.size.min_element() > 0 {
                return;
            }
            let size = match e.kind {
                Kind::Image => env.textures.texture_size(&e.text),
                _ => None,
            };
            let size = size.filter(|s| s.min_element() > 0).unwrap_or(UVec2::splat(80));
            // A side that is not given follows from the other one.
            let scale = |a: u32, b: i32, c: u32| {
                (u64::from(a) * b as u64 / u64::from(c)).min(1 << 20) as i32
            };
            e.size = match (e.size.x, e.size.y) {
                (0, 0) => size.min(UVec2::splat(1 << 16)).as_ivec2(),
                (w, 0) => IVec2::new(w, scale(size.y, w, size.x)),
                (_, h) => IVec2::new(scale(size.x, h, size.y), h),
            };
        }
    }
}

/// The part of a line at `y` that floating pictures leave free, going further down if
/// there is none.
fn free_span(floats: &[IRect], min: i32, max: i32, mut y: i32) -> (i32, i32, i32) {
    loop {
        let (mut left, mut right) = (min, max);
        let mut next: Option<i32> = None;
        for f in floats.iter().filter(|f| f.min.y - MARGIN <= y && f.max.y + MARGIN >= y) {
            next = Some(next.map_or(f.max.y + MARGIN + 1, |n| {
                if f.max.y + MARGIN < n { f.max.y + MARGIN + 1 } else { n }
            }));
            let on_left = f.min.x - MARGIN <= left;
            let on_right = f.max.x + MARGIN >= right;
            match (on_left, on_right) {
                (true, false) => left = left.max(f.max.x + MARGIN),
                (false, true) => right = right.min(f.min.x - MARGIN),
                (true, true) => left = right,
                (false, false) => {}
            }
        }
        match next {
            Some(next) if right <= left => y = next,
            _ => return (left, right, y),
        }
    }
}

/// Place one line starting with element `i`. Returns the next element and the height.
fn place_line(p: &mut Paragraph, mut i: usize, left: i32, right: i32, y: i32) -> (usize, i32) {
    let e = &mut p.elements;
    // Compared as unsigned numbers in the reference: a negative width has no limit.
    let width = u32::try_from(right - left).unwrap_or(u32::MAX);
    let mut height = 0;
    // Spaces at the start take no room, but they do count for the height.
    while let Some(e) = e.get_mut(i).filter(|e| e.kind == Kind::Space) {
        e.draw_width = 0;
        height = height.max(e.size.y);
        i += 1;
    }
    let start = i;
    let mut end = None;
    let (mut used, mut words) = (0, 0);
    while let Some(e) = e.get(i).filter(|e| used == 0 || (used + e.size.x) as u32 <= width) {
        if e.float.is_none() {
            if e.kind != Kind::Space {
                end = Some(i + 1);
                words += 1;
            }
            used += e.size.x;
            height = height.max(e.size.y);
        }
        i += 1;
    }
    let Some(end) = end else { return (i, height) };
    let last_line = end == e.len();
    let line = || start..end;
    let inline = |e: &&Element| e.float.is_none();
    let used: i32 = e[line()].iter().filter(inline).map(|e| e.size.x).sum();
    let top = e[line()].iter().filter(inline).map(|e| e.size.y - e.descent).max().unwrap_or(0).max(0);
    let spare = (right - left - used) as f32;
    let mut x = left as f32;
    let mut extra = 0.0;
    match p.align {
        HAlign::Left => {}
        HAlign::Center => x += spare / 2.0,
        HAlign::Right => x += spare,
        HAlign::Justify if words > 1 && !last_line => extra = spare / (words - 1) as f32,
        HAlign::Justify => {}
    }
    for e in e[line()].iter_mut().filter(|e| e.float.is_none()) {
        let is_text = matches!(e.kind, Kind::Text | Kind::Space);
        let dy = if is_text { top + e.descent - e.size.y } else { 0 };
        e.pos = IVec2::new(x as i32, y + dy);
        x += e.size.x as f32;
        if e.kind == Kind::Space {
            x += extra;
        }
        e.draw_width = (x - e.pos.x as f32) as i32;
    }
    (i, height)
}

impl Widget for HyperText {
    fn mouse(&mut self, env: &Env, at: Place, ev: Mouse, out: &mut Vec<Event>) -> bool {
        self.layout(env, at.rect);
        if let Some(place) = self.bar_place(env, at) {
            if let Mouse::Wheel { up, pos, .. } = ev {
                let step = up * self.bar.small_step() as f32;
                let to = (self.bar.target() as f32 - step) as i32;
                self.bar.scroll_to(env, to, &mut vec![]);
                self.hover(at, pos);
                return true;
            }
            if self.bar.dragging() || place.contains(ev.pos()) {
                self.bar.mouse(env, place, ev, &mut vec![]);
                return true;
            }
        }
        match ev {
            Mouse::Move { pos, .. } => self.hover(at, pos),
            Mouse::Down { button: MouseButton::Left, pos, .. } => {
                let e = self.element_at(at.rect, pos).filter(|_| at.contains(pos));
                if let Some(tag) = e.and_then(|e| e.action.as_ref()) {
                    out.push(Event::Link {
                        name: tag.attrs.get("name").cloned().unwrap_or_default(),
                        url: tag.attrs.get("url").cloned(),
                    });
                    return true;
                }
            }
            _ => {}
        }
        false
    }

    fn key(&mut self, env: &Env, at: Place, ev: &KeyEvent, _: &mut Vec<Event>) -> bool {
        self.bar.max() > 0 && self.bar.key(env, at, ev, &mut vec![])
    }

    fn blur(&mut self) {
        self.bar.blur();
    }

    fn tick(&mut self, env: &Env, at: Place, _: &mut Vec<Event>) {
        self.layout(env, at.rect);
        if let Some(place) = self.bar_place(env, at) {
            self.bar.tick(env, place, &mut vec![]);
        }
    }

    fn draw(&self, p: &mut Painter, at: Place, _: bool) {
        let clip = Some(at.clip);
        if let Some(c) = self.background {
            p.fill(at.clip, c, None);
        }
        if self.border {
            // Lines to the far corner lie just outside, and outside is cut off.
            p.outline(at.clip, 1, Color::BLACK);
        }
        p.nine_slice(&self.image, at.clip, None, self.image_middle, Color::WHITE, None);
        let origin = at.rect.min + IVec2::new(0, self.offset - self.bar.pos());
        for e in self.paragraphs.iter().flat_map(|p| &p.elements) {
            let r = IRect::from_size(e.pos + origin, e.size);
            if !r.overlaps(at.clip) && e.draw_width <= e.size.x {
                continue;
            }
            match e.kind {
                Kind::Text | Kind::Space => {
                    let hot = |a: &Arc<Tag>| self.hovered.as_ref().is_some_and(|h| Arc::ptr_eq(a, h));
                    let hot = e.action.as_ref().is_some_and(hot);
                    let color = if hot { e.style.hover_color } else { e.style.color };
                    let color = color.unwrap_or(Color::WHITE);
                    if e.kind == Kind::Text {
                        p.text_in(e.font, &EnrichedString::with_color(&e.text, color, None), r, (Align::Start, Align::Center), clip);
                    }
                    if e.style.underline == Some(true) && e.draw_width > 0 {
                        let y = r.max.y - (e.descent >> 1);
                        let thick = e.descent >> 3;
                        let line = IRect::new(r.min.x, y - thick - 1, r.min.x + e.draw_width, y + thick);
                        p.fill(line, color, clip);
                    }
                }
                Kind::Image => {
                    if p.env.textures.texture_size(&e.text).is_some() {
                        p.image(&e.text, r, None, Color::WHITE, clip);
                    }
                }
                Kind::Item => {
                    let stack = item::parse(&e.text, p.env.items);
                    item::draw(p, &stack, r, ItemRotation::None, clip);
                }
            }
        }
        if let Some(place) = self.bar_place(&p.env, at) {
            self.bar.draw(p, place, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::testing::*;

    fn hyper(text: &str) -> HyperText {
        HyperText::new(&env(0), text, &Style::default(), Color::TRANSPARENT, Color::WHITE)
    }

    fn placed(text: &str, w: i32) -> HyperText {
        let mut h = hyper(text);
        h.layout(&env(0), IRect::new(0, 0, w, 1000));
        h
    }

    /// Texts of the elements, one list per paragraph.
    fn texts(h: &HyperText) -> Vec<Vec<&str>> {
        h.paragraphs.iter().map(|p| p.elements.iter().map(|e| e.text.as_str()).collect()).collect()
    }

    #[test]
    fn parsing() {
        assert_eq!(texts(&hyper("one two\n\nthree")), [vec!["one", " ", "two"], vec![""], vec!["", "three"]]);
        // Unknown and broken tags are text, `\\` escapes.
        assert_eq!(texts(&hyper(r"<foo>a\<b>")), [["<foo>a<b>"]]);
        assert_eq!(texts(&hyper("<b")), [["<b"]]);
        assert_eq!(texts(&hyper("<img x=1>")), [["<img", " ", "x=1>"][..].to_vec()]);
        // Paragraph tags end paragraphs, and empty ones vanish.
        assert_eq!(texts(&hyper("<center>a</center>\nb")), [vec!["a"], vec!["b"]]);
        let h = hyper("a<b>b<i>c</b>d</i>");
        let styles: Vec<_> = h.paragraphs[0].elements.iter().map(|e| (e.style.bold, e.style.italic)).collect();
        let yes = Some(true);
        assert_eq!(styles, [(None, None), (yes, None), (yes, yes), (None, yes)]);
        let h = hyper("<tag name=t color=#123456 size=20><t>x</t><global color=red halign=right>y");
        let e = &h.paragraphs[0].elements;
        assert_eq!((e[0].style.color, e[0].style.font_size), (Some(Color(0xFF12_3456)), Some(20)));
        assert_eq!(e[1].style.color, Some(Color(0xFFFF_0000)));
    }

    #[test]
    fn lines() {
        let space = FONTS.char_width(FONTS.default_font(), ' ');
        let w = |s: &str| FONTS.width(FONTS.default_font(), s.chars());
        let h = placed("aaa bbb ccc", 2 * 3 + w("aaa") + space + w("bbb"));
        let e = &h.paragraphs[0].elements;
        assert_eq!(e[0].pos, IVec2::new(3, 3));
        assert_eq!(e[2].pos, IVec2::new(3 + w("aaa") + space, 3));
        assert_eq!(e[4].pos, IVec2::new(3, 3 + e[0].size.y));
        assert_eq!(h.height, 3 + 2 * e[0].size.y + 3);
        // Justified: the first line fills the width, the last does not.
        let width = 2 * 3 + w("aaa") + space + w("bbb") + 10;
        let h = placed("<justify>aaa bbb ccc", width);
        let e = &h.paragraphs[0].elements;
        assert_eq!(e[2].pos.x + e[2].size.x, width - 3);
        let h = placed("<right>aaa", 200);
        assert_eq!(h.paragraphs[0].elements[0].pos.x, 200 - 3 - w("aaa"));
        let mut h = hyper("<global valign=bottom margin=5>x");
        h.layout(&env(0), IRect::new(0, 0, 100, 100));
        assert_eq!(h.offset, 100 - (10 + h.paragraphs[0].elements[0].size.y));
    }

    #[test]
    fn floats() {
        let h = placed("<img name=a float=left width=50>text", 200);
        let e = &h.paragraphs[0].elements;
        assert_eq!((e[0].pos, e[0].size), (IVec2::new(3, 3), IVec2::splat(50)));
        assert_eq!(e[1].pos, IVec2::new(53 + 10, 3));
        assert_eq!(h.height, 53 + 3);
        // No room beside it: the text goes below.
        let h = placed("<img name=a float=right width=95>text", 101);
        assert_eq!(h.paragraphs[0].elements[1].pos, IVec2::new(3, 3 + 95 + 11));
    }

    #[test]
    fn links() {
        let mut h = hyper("<action name=\"a b\" url=https://x>link</action> rest");
        let at = Place::free(IRect::new(10, 10, 300, 100));
        let mut out = vec![];
        h.mouse(&env(0), at, Mouse::Move { pos: IVec2::new(16, 20), left: false }, &mut out);
        assert!(h.over_link());
        assert!(h.mouse(&env(0), at, down(16, 20), &mut out));
        assert_eq!(out, [Event::Link { name: "a b".into(), url: Some("https://x".into()) }]);
        h.mouse(&env(0), at, Mouse::Move { pos: IVec2::new(250, 20), left: false }, &mut out);
        assert!(!h.over_link() && !h.mouse(&env(0), at, down(250, 20), &mut out));
    }

    #[test]
    fn hostile() {
        for s in ["<global margin=-99999999>x y", "<img name=x width=99999999999 height=1 float=left>a",
            "<big size=99999999>x", "<global size=-5>x", "</b></b>", "<item name=\"\">"] {
            for w in [-5, 0, 1, 5000] {
                let mut h = hyper(s);
                let at = Place::free(IRect::new(0, 0, w, 50));
                h.tick(&env(0), at, &mut vec![]);
                h.draw(&mut Painter::new(env(0), &mut vec![]), at, false);
            }
        }
    }
}
