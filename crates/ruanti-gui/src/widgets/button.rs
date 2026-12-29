use super::{Event, Place, Widget};
use crate::event::{Key, KeyEvent, Mouse, MouseButton};
use crate::font::Font;
use crate::formspec::style::{self, Prop, Styles};
use crate::geom::IRect;
use crate::item;
use crate::paint::{Align, Env, Painter};
use crate::skin::{self, Icon, PaneColors};
use crate::text::EnrichedString;
use ruanti_types::{Color, IVec2, ItemStack};

/// How a button looks in its current state.
#[derive(Clone, Debug, PartialEq)]
struct Look {
    tint: Color,
    colors: PaneColors,
    text_color: Option<Color>,
    font: Option<Font>,
    border: bool,
    noclip: bool,
    bg: String,
    bg_middle: IRect,
    fg: String,
    fg_middle: IRect,
    /// Edges of the contents relative to those of the button.
    content: IRect,
}

/// A push button with text, an image or an item.
#[derive(Clone, Debug)]
pub struct Button {
    pub text: EnrichedString,
    /// An item shown on the button.
    pub item: Option<ItemStack>,
    pub icon: Option<Icon>,
    styles: Styles,
    pressed: bool,
    state: usize,
    look: Look,
}

impl Button {
    pub fn new(env: &Env, text: EnrichedString, styles: Styles) -> Self {
        let look = Look {
            tint: Color::WHITE,
            colors: PaneColors::default(),
            text_color: None,
            font: None,
            border: true,
            noclip: false,
            bg: String::new(),
            bg_middle: IRect::default(),
            fg: String::new(),
            fg_middle: IRect::default(),
            content: IRect::default(),
        };
        let mut b = Button { text, item: None, icon: None, styles, pressed: false, state: 0, look };
        b.restyle(env);
        b
    }

    pub fn styles(&self) -> &Styles {
        &self.styles
    }
    pub fn pressed(&self) -> bool {
        self.pressed
    }
    pub fn noclip(&self) -> bool {
        self.look.noclip
    }

    pub fn set_pressed(&mut self, env: &Env, pressed: bool) {
        self.pressed = pressed;
        self.set_state(env, self.state & style::HOVERED != 0, self.state & style::FOCUSED != 0);
    }

    /// Tell the button about the pointer and the keyboard focus. To be called whenever
    /// they may have changed.
    pub fn set_state(&mut self, env: &Env, hovered: bool, focused: bool) {
        let mut state = 0;
        for (on, bit) in
            [(self.pressed, style::PRESSED), (hovered, style::HOVERED), (focused, style::FOCUSED)]
        {
            if on {
                state |= bit;
            }
        }
        if state != self.state {
            self.state = state;
            self.restyle(env);
        }
    }

    fn restyle(&mut self, env: &Env) {
        let s = self.styles.resolve(self.state);
        let (hovered, pressed) =
            (self.state & style::HOVERED != 0, self.state & style::PRESSED != 0);
        let modify = |c| match (pressed, hovered) {
            (true, _) => skin::multiply(c, 0.85),
            (_, true) => skin::multiply(c, 1.25),
            _ => c,
        };
        let l = &mut self.look;
        if s.get(Prop::BgColor).is_some() {
            let color = s.color(Prop::BgColor).unwrap_or_default();
            l.tint = color;
            l.colors = PaneColors::default().map(|base| skin::mix(base, color, 0.65));
            // A colour given for this very state is used as it is.
            if self.styles.exact(self.state).get(Prop::BgColor).is_none() {
                l.tint = modify(l.tint);
                l.colors = l.colors.map(modify);
            }
        } else {
            l.tint = Color::WHITE;
            l.colors = PaneColors::default().map(modify);
        }
        l.text_color = s.get(Prop::TextColor).map(|_| s.color(Prop::TextColor).unwrap_or_default());
        l.noclip = s.bool(Prop::NoClip, false);
        l.border = s.bool(Prop::Border, true);
        l.font = s.font(env.fonts);
        l.bg_middle = s.rect(Prop::BgImgMiddle).unwrap_or(l.bg_middle);
        l.bg = s.str(Prop::BgImg).to_owned();
        let fg = s.str(Prop::FgImg);
        if fg != l.fg {
            l.fg = fg.to_owned();
            if !fg.is_empty() {
                l.fg_middle = s.rect(Prop::FgImgMiddle).unwrap_or(l.fg_middle);
            }
        }
        let default = if pressed { skin::PRESSED_OFFSET } else { IVec2::ZERO };
        let offset = s.ivec2(Prop::ContentOffset).unwrap_or(default);
        let padding = s.rect(Prop::Padding).unwrap_or_default();
        l.content = IRect {
            min: padding.min + l.bg_middle.min + offset,
            max: padding.max + l.bg_middle.max + offset,
        };
    }
}

impl Widget for Button {
    fn mouse(&mut self, env: &Env, at: Place, ev: Mouse, out: &mut Vec<Event>) -> bool {
        match ev {
            Mouse::Down { button: MouseButton::Left, pos, .. } => {
                if at.contains(pos) {
                    self.set_pressed(env, true);
                }
            }
            Mouse::Up { button: MouseButton::Left, pos } => {
                let was = self.pressed;
                self.set_pressed(env, false);
                if was && at.contains(pos) {
                    out.push(Event::Clicked);
                }
            }
            _ => return false,
        }
        true
    }

    fn key(&mut self, env: &Env, _: Place, ev: &KeyEvent, out: &mut Vec<Event>) -> bool {
        match (ev.pressed, self.pressed) {
            (true, _) if ev.activates() => self.set_pressed(env, true),
            (true, true) if ev.key == Key::Escape => self.set_pressed(env, false),
            (false, true) if ev.activates() => {
                self.set_pressed(env, false);
                out.push(Event::Clicked);
            }
            _ => return false,
        }
        true
    }

    fn draw(&self, p: &mut Painter, at: Place, _: bool) {
        let (l, clip) = (&self.look, Some(at.clip));
        if l.border {
            skin::button_pane(p, at.rect, self.pressed, &l.colors, clip);
        }
        p.nine_slice(&l.bg, at.rect, None, l.bg_middle, l.tint, clip);
        if let Some(icon) = self.icon {
            skin::icon(p, icon, at.rect.center(), p.env.skin.icon_scale(), skin::WINDOW_SYMBOL, clip);
        }
        let content = at.part(IRect {
            min: at.rect.min + l.content.min,
            max: at.rect.max + l.content.max,
        });
        p.nine_slice(&l.fg, content.rect, None, l.fg_middle, Color::WHITE, Some(content.clip));
        if let Some(stack) = &self.item {
            item::draw(p, stack, content.rect, Default::default(), Some(content.clip));
        }
        let font = l.font.unwrap_or_else(|| p.env.fonts.default_font());
        let label = super::Label {
            text: match l.text_color {
                Some(c) => {
                    let mut t = self.text.clone();
                    t.set_default_color(c);
                    t
                }
                None => self.text.clone(),
            },
            font: Some(font),
            align: (Align::Center, Align::Center),
            ..Default::default()
        };
        label.draw(p, content, false);
    }

    fn blur(&mut self) {
        self.pressed = false;
    }
}

/// A button that shows a key binding and takes a new one when pressed.
#[derive(Clone, Debug)]
pub struct KeyButton {
    /// Its text is up to the owner, who knows the names of keys.
    pub button: Button,
    symbol: String,
    capturing: bool,
}

impl KeyButton {
    pub fn new(button: Button, symbol: String) -> Self {
        KeyButton { button, symbol, capturing: false }
    }
    /// The key that is set, by its Luanti name.
    pub fn symbol(&self) -> &str {
        &self.symbol
    }
    /// Whether the next key is going to be taken. The focus must not leave meanwhile.
    pub fn capturing(&self) -> bool {
        self.capturing
    }

    fn set(&mut self, env: &Env, symbol: String) {
        self.button.set_pressed(env, true);
        self.symbol = symbol;
    }
}

impl Widget for KeyButton {
    fn mouse(&mut self, env: &Env, at: Place, ev: Mouse, out: &mut Vec<Event>) -> bool {
        match ev {
            Mouse::Down { button, .. } if self.capturing => self.set(env, button.symbol()),
            Mouse::Down { button: MouseButton::Left, pos, .. } if at.contains(pos) => {
                self.button.set_pressed(env, true);
            }
            Mouse::Up { button, pos } => {
                self.button.set_pressed(env, false);
                if self.capturing {
                    self.capturing = false;
                    out.push(Event::Clicked);
                } else if button == MouseButton::Left && at.contains(pos) {
                    self.capturing = true;
                } else {
                    return false;
                }
            }
            _ => return false,
        }
        true
    }

    fn key(&mut self, env: &Env, _: Place, ev: &KeyEvent, out: &mut Vec<Event>) -> bool {
        if ev.pressed {
            if self.capturing {
                if ev.key != Key::Escape {
                    self.set(env, ev.symbol.clone());
                }
            } else if ev.activates() {
                self.button.set_pressed(env, true);
            } else {
                return false;
            }
            return true;
        }
        let was_pressed = self.button.pressed();
        self.button.set_pressed(env, false);
        if self.capturing {
            self.capturing = false;
            if ev.key != Key::Escape {
                out.push(Event::Clicked);
            }
        } else if was_pressed && ev.activates() {
            self.capturing = true;
        } else {
            return false;
        }
        true
    }

    fn blur(&mut self) {
        self.button.blur();
    }

    fn draw(&self, p: &mut Painter, at: Place, focused: bool) {
        self.button.draw(p, at, focused);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formspec::style::Theme;
    use crate::widgets::testing::*;

    fn button(rules: &str) -> Button {
        let mut t = Theme::default();
        rules.split('|').filter(|r| !r.is_empty()).for_each(|r| t.add(r, false));
        Button::new(&env(0), EnrichedString::plain("x"), t.lookup("button", "b", ""))
    }

    #[test]
    fn state_colours() {
        let mut b = button("b;bgcolor=#64c8ff");
        assert_eq!(b.look.tint, Color(0xFF64_C8FF));
        b.set_state(&env(0), true, false);
        // Lightened by a quarter, limited to 255.
        assert_eq!(b.look.tint, Color(0xFF7D_FAFF));
        b.set_pressed(&env(0), true);
        assert_eq!(b.look.tint, Color(0xFF55_AAD8));
        let mut b = button("b;bgcolor=#64c8ff|b:hovered;bgcolor=#010203");
        b.set_state(&env(0), true, false);
        assert_eq!(b.look.tint, Color(0xFF01_0203));
        let mut b = button("");
        b.set_state(&env(0), true, false);
        assert_eq!((b.look.tint, b.look.colors.face), (Color::WHITE, Color(0xB96A_6A6A)));
    }

    #[test]
    fn contents_box() {
        let mut b = button("b;padding=4,5;bgimg=a.png;bgimg_middle=10|b:pressed;content_offset=3,-2");
        assert_eq!(b.look.content, IRect::new(14, 15, -14, -15));
        b.set_pressed(&env(0), true);
        assert_eq!(b.look.content, IRect::new(17, 13, -11, -17));
        let mut b = button("");
        b.set_pressed(&env(0), true);
        assert_eq!(b.look.content, IRect::new(1, 1, 1, 1));
    }

    #[test]
    fn clicks() {
        let mut b = button("");
        let at = Place { rect: IRect::new(0, 0, 100, 20), clip: IRect::new(0, 0, 50, 20) };
        let mut out = vec![];
        for (press, release, n) in [((5, 5), (6, 6), 1), ((60, 5), (6, 6), 1), ((5, 5), (60, 5), 1)] {
            b.mouse(&env(0), at, down(press.0, press.1), &mut out);
            b.mouse(&env(0), at, up(release.0, release.1), &mut out);
            assert_eq!(out.len(), n);
        }
        b.key(&env(0), at, &KeyEvent::press(Key::Enter), &mut out);
        b.key(&env(0), at, &KeyEvent::press(Key::Escape), &mut out);
        assert!(!b.key(&env(0), at, &KeyEvent::release(Key::Enter), &mut out));
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn key_capture() {
        let mut b = KeyButton::new(button(""), "SYSTEM_SCANCODE_26".into());
        let at = Place::free(IRect::new(0, 0, 100, 20));
        let mut out = vec![];
        let key = |pressed, key, symbol: &str| KeyEvent { key, pressed, symbol: symbol.into(), ..Default::default() };
        let click = |b: &mut KeyButton, out: &mut Vec<Event>| {
            b.mouse(&env(0), at, down(5, 5), out);
            b.mouse(&env(0), at, up(5, 5), out);
        };
        click(&mut b, &mut out);
        assert!(b.capturing() && out.is_empty());
        b.key(&env(0), at, &key(true, Key::Other, "SYSTEM_SCANCODE_4"), &mut out);
        b.key(&env(0), at, &key(false, Key::Other, "SYSTEM_SCANCODE_4"), &mut out);
        assert_eq!((b.symbol(), &out[..], b.capturing()), ("SYSTEM_SCANCODE_4", &[Event::Clicked][..], false));
        // Escape leaves everything as it was.
        click(&mut b, &mut out);
        b.key(&env(0), at, &key(true, Key::Escape, "x"), &mut out);
        b.key(&env(0), at, &key(false, Key::Escape, "x"), &mut out);
        assert_eq!((b.symbol(), out.len(), b.capturing()), ("SYSTEM_SCANCODE_4", 1, false));
        // A mouse button can be a key as well.
        click(&mut b, &mut out);
        click(&mut b, &mut out);
        assert_eq!((b.symbol(), out.len()), ("MOUSE_BUTTON_1", 2));
    }
}
