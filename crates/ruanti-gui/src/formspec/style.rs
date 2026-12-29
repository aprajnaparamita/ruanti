//! `style[]` and `style_type[]`: string properties per element state.
use crate::font::{Font, FontSpec, Fonts};
use crate::geom::IRect;
use crate::paint::Align;
use crate::text::{atof, atoi, is_yes, parse_color, split_escaped, unescape};
use ruanti_types::{Color, IVec2, Vec2};
use std::collections::HashMap;

macro_rules! props {
    ($($var:ident = $name:literal),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Prop { $($var),* }
        impl Prop {
            pub const COUNT: usize = [$($name),*].len();
            pub fn from_name(s: &str) -> Option<Prop> {
                match s { $($name => Some(Prop::$var),)* _ => None }
            }
        }
    };
}

props! {
    TextColor = "textcolor", BgColor = "bgcolor", BgColorHovered = "bgcolor_hovered",
    BgColorPressed = "bgcolor_pressed", NoClip = "noclip", Border = "border",
    BgImg = "bgimg", BgImgHovered = "bgimg_hovered", BgImgMiddle = "bgimg_middle",
    BgImgPressed = "bgimg_pressed", FgImg = "fgimg", FgImgHovered = "fgimg_hovered",
    FgImgMiddle = "fgimg_middle", FgImgPressed = "fgimg_pressed", Alpha = "alpha",
    ContentOffset = "content_offset", Padding = "padding", Font = "font",
    FontSize = "font_size", HAlign = "halign", VAlign = "valign", Colors = "colors",
    BorderColors = "bordercolors", BorderWidths = "borderwidths", Sound = "sound",
    Spacing = "spacing", Size = "size",
}

/// Bits of an element's state; any combination selects one of [`Styles`].
pub const FOCUSED: usize = 1;
pub const HOVERED: usize = 2;
pub const PRESSED: usize = 4;
const STATES: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct Style([Option<String>; Prop::COUNT]);

impl Default for Style {
    fn default() -> Self {
        Style(std::array::from_fn(|_| None))
    }
}

impl Style {
    pub fn set(&mut self, p: Prop, v: &str) {
        self.0[p as usize] = Some(v.to_owned());
    }

    /// The value, unless it is missing or empty.
    pub fn get(&self, p: Prop) -> Option<&str> {
        self.0[p as usize].as_deref().filter(|v| !v.is_empty())
    }

    /// Take over every property `other` sets, including empty ones.
    pub fn merge(&mut self, other: &Style) {
        for (a, b) in self.0.iter_mut().zip(&other.0) {
            if b.is_some() {
                a.clone_from(b);
            }
        }
    }

    pub fn bool(&self, p: Prop, default: bool) -> bool {
        self.get(p).map_or(default, is_yes)
    }

    pub fn color(&self, p: Prop) -> Option<Color> {
        parse_color(self.get(p)?)
    }

    pub fn str(&self, p: Prop) -> &str {
        self.get(p).unwrap_or_default()
    }

    fn array(&self, p: Prop) -> Option<[String; 4]> {
        let v = split_escaped(self.get(p)?, ',');
        Some(match v.as_slice() {
            [a] => [a, a, a, a].map(Clone::clone),
            [a, b] => [a, b, a, b].map(Clone::clone),
            [a, b, c, d] => [a, b, c, d].map(Clone::clone),
            _ => {
                log::warn!("style: expected 1, 2 or 4 values, got {}", v.len());
                return None;
            }
        })
    }

    /// Four colours; the ones that do not parse are transparent.
    pub fn colors(&self, p: Prop) -> [Color; 4] {
        self.array(p).map_or([Color::TRANSPARENT; 4], |a| {
            a.map(|c| parse_color(&c).unwrap_or(Color::TRANSPARENT))
        })
    }

    pub fn ints(&self, p: Prop) -> [i32; 4] {
        self.array(p).map_or([0; 4], |a| a.map(|v| atoi(&v)))
    }

    pub fn rect(&self, p: Prop) -> Option<IRect> {
        parse_middle_rect(self.get(p)?)
    }

    pub fn vec2(&self, p: Prop) -> Option<Vec2> {
        let v = split_escaped(self.get(p)?, ',');
        match v.as_slice() {
            [a] => Some(Vec2::splat(atof(a))),
            [a, b] => Some(Vec2::new(atof(a), atof(b))),
            _ => None,
        }
    }

    pub fn ivec2(&self, p: Prop) -> Option<IVec2> {
        self.vec2(p).map(|v| IVec2::new(crate::geom::pxf(v.x), crate::geom::pxf(v.y)))
    }

    /// The font asked for, or `None` for the form's own.
    pub fn font(&self, fonts: &Fonts) -> Option<Font> {
        let (font, size) = (self.str(Prop::Font), self.str(Prop::FontSize));
        if font.is_empty() && size.is_empty() {
            return None;
        }
        let mut spec = FontSpec::default();
        for m in split_escaped(font, ',') {
            match m.as_str() {
                "normal" => spec.style.mono = false,
                "mono" => spec.style.mono = true,
                "bold" => spec.style.bold = true,
                "italic" => spec.style.italic = true,
                _ => {}
            }
        }
        if !size.is_empty() {
            let default = fonts.default_size(spec.style.mono);
            let v = match size.as_bytes()[0] {
                b'*' => (atof(&size[1..]) * default as f32) as i32,
                b'+' | b'-' => atoi(size).saturating_add(default as i32),
                _ => atoi(size),
            };
            spec.size = Some(v.clamp(1, 999) as u32);
        }
        Some(fonts.font(spec))
    }

    pub fn halign(&self) -> Align {
        match self.str(Prop::HAlign) {
            "center" => Align::Center,
            "right" => Align::End,
            _ => Align::Start,
        }
    }

    pub fn valign(&self) -> Align {
        match self.str(Prop::VAlign) {
            "center" => Align::Center,
            "bottom" => Align::End,
            _ => Align::Start,
        }
    }
}

/// `x`, `x,y` or `left,top,right,bottom`; negative right and bottom edges count from
/// the far side.
pub fn parse_middle_rect(s: &str) -> Option<IRect> {
    // Halved range, so that adding a texture or element size cannot overflow.
    let v: Vec<i32> =
        split_escaped(s, ',').iter().map(|v| atoi(v).clamp(-(1 << 20), 1 << 20)).collect();
    match *v.as_slice() {
        [x] => Some(IRect::new(x, x, -x, -x)),
        [x, y] => Some(IRect::new(x, y, -x, -y)),
        [a, b, c, d] => Some(IRect::new(a, b, c, d)),
        _ => {
            log::warn!("invalid rectangle {s:?}");
            None
        }
    }
}

/// The styles of one element for every state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Styles([Style; STATES]);

impl Styles {
    /// Properties for a state: those of all states contained in it, from simple to
    /// complex.
    pub fn resolve(&self, state: usize) -> Style {
        let mut s = self.0[0].clone();
        for i in (1..=state.min(STATES - 1)).filter(|i| i & state != 0) {
            s.merge(&self.0[i]);
        }
        s
    }

    pub fn normal(&self) -> &Style {
        &self.0[0]
    }

    pub fn exact(&self, state: usize) -> &Style {
        &self.0[state & (STATES - 1)]
    }

    pub fn exact_mut(&mut self, state: usize) -> &mut Style {
        &mut self.0[state & (STATES - 1)]
    }
}

type Rules = HashMap<String, Vec<(usize, Style)>>;

/// All style rules of a form.
#[derive(Clone, Debug, Default)]
pub struct Theme {
    by_type: Rules,
    by_name: Rules,
}

impl Theme {
    /// Parse the description of `style[]` or, with `by_type`, `style_type[]`.
    pub fn add(&mut self, desc: &str, by_type: bool) {
        let parts = split_escaped(desc, ';');
        if parts.len() < 2 {
            log::warn!("invalid style element {desc:?}");
            return;
        }
        let mut style = Style::default();
        for p in &parts[1..] {
            let Some((name, value)) = p.split_once('=') else {
                log::warn!("invalid style element {desc:?}: property without value");
                return;
            };
            match Prop::from_name(&name.trim().to_ascii_lowercase()) {
                Some(prop) => style.set(prop, unescape(value).trim()),
                None => log::debug!("unknown style property {:?}", name.trim()),
            }
        }
        // Older forms use `_hovered` and `_pressed` properties instead of states.
        let legacy = |from: [Prop; 3]| {
            let mut s = Style::default();
            for (from, to) in from.into_iter().zip([Prop::BgColor, Prop::BgImg, Prop::FgImg]) {
                s.0[to as usize].clone_from(&style.0[from as usize]);
            }
            s
        };
        let hovered = legacy([Prop::BgColorHovered, Prop::BgImgHovered, Prop::FgImgHovered]);
        let pressed = legacy([Prop::BgColorPressed, Prop::BgImgPressed, Prop::FgImgPressed]);
        let rules = if by_type { &mut self.by_type } else { &mut self.by_name };
        for selector in split_escaped(&parts[0], ',') {
            let selector = selector.trim();
            let (name, states) = selector.split_once(':').map_or((selector, None), |(n, s)| (n, Some(s)));
            let mut state = 0;
            if let Some(states) = states {
                let bits = split_escaped(states, '+').into_iter().map(|s| match s.as_str() {
                    "default" => Some(0),
                    "focused" => Some(FOCUSED),
                    "hovered" => Some(HOVERED),
                    "pressed" => Some(PRESSED),
                    _ => None,
                });
                match bits.into_iter().try_fold(0, |a, b| Some(a | b?)) {
                    Some(s) => state = s,
                    None => {
                        log::info!("unknown style state {states:?}");
                        continue;
                    }
                }
            }
            let list = rules.entry(name.to_owned()).or_default();
            list.push((state, style.clone()));
            for (state, s) in [(HOVERED, &hovered), (PRESSED, &pressed)] {
                if *s != Style::default() {
                    list.push((state, s.clone()));
                }
            }
        }
    }

    /// Styles of an element from the least to the most specific rule. `parent_type` is
    /// the type this one is a variant of, such as `button` for `button_exit`.
    pub fn lookup(&self, kind: &str, name: &str, parent_type: &str) -> Styles {
        let mut out = Styles::default();
        let rules = [
            self.by_type.get("*"),
            self.by_name.get("*"),
            self.by_type.get(parent_type).filter(|_| !parent_type.is_empty()),
            self.by_type.get(kind),
            self.by_name.get(name),
        ];
        for (state, style) in rules.into_iter().flatten().flatten() {
            out.0[*state].merge(style);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_and_states() {
        let mut t = Theme::default();
        t.add("button;bgcolor=red;border=false;textcolor=#123", true);
        t.add("button_exit;bgcolor=green", true);
        t.add("a,b:hovered;bgcolor=blue", false);
        t.add("b:hovered+pressed;bgimg=x\\;y.png", false);
        t.add("b:focused;bgcolor=", false);
        t.add("*;font=mono", true);
        let s = t.lookup("button_exit", "b", "button");
        assert_eq!(s.normal().get(Prop::BgColor), Some("green"));
        assert_eq!(s.normal().get(Prop::Font), Some("mono"));
        assert!(!s.normal().bool(Prop::Border, true));
        assert_eq!(s.resolve(HOVERED).get(Prop::BgColor), Some("blue"));
        // A state takes from every numbered state that shares a bit with it.
        assert_eq!(s.resolve(PRESSED).get(Prop::BgImg), None);
        assert_eq!(s.resolve(HOVERED | PRESSED).get(Prop::BgImg), Some("x;y.png"));
        assert_eq!(s.resolve(FOCUSED).get(Prop::BgColor), None, "empty values reset");
        assert_eq!(t.lookup("button", "a", "").normal().get(Prop::BgColor), Some("blue"));
    }

    #[test]
    fn legacy_and_broken() {
        let mut t = Theme::default();
        t.add("x; BGColor_Hovered = red ;fgimg_pressed=p.png", false);
        t.add("x:nope;bgcolor=red", false);
        t.add("x;bgcolor", false);
        t.add("x", false);
        let s = t.lookup("button", "x", "");
        assert_eq!(s.resolve(HOVERED).get(Prop::BgColor), Some("red"));
        assert_eq!(s.resolve(PRESSED).get(Prop::FgImg), Some("p.png"));
        assert_eq!(s.normal().get(Prop::BgColor), None);
    }

    #[test]
    fn values() {
        let mut s = Style::default();
        s.set(Prop::Padding, "3");
        s.set(Prop::BgImgMiddle, "1,2,-3,-4");
        s.set(Prop::BorderWidths, "1,-2");
        s.set(Prop::ContentOffset, "1.9,-1.9");
        s.set(Prop::Colors, "red,zzz");
        assert_eq!(s.rect(Prop::Padding), Some(IRect::new(3, 3, -3, -3)));
        assert_eq!(s.rect(Prop::BgImgMiddle), Some(IRect::new(1, 2, -3, -4)));
        assert_eq!(s.ints(Prop::BorderWidths), [1, -2, 1, -2]);
        assert_eq!(s.ivec2(Prop::ContentOffset), Some(IVec2::new(1, -1)));
        assert_eq!(s.colors(Prop::Colors)[..2], [Color(0xFFFF_0000), Color(0)]);
        let f = Fonts::default();
        assert_eq!(s.font(&f), None);
        for (size, px) in [("*2", 32), ("+4", 20), ("-20", 1), ("24", 24), ("9999", 500)] {
            s.set(Prop::FontSize, size);
            assert_eq!(s.font(&f).unwrap().px, px, "{size}");
        }
    }
}
