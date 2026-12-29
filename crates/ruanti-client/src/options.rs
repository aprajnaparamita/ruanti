//! What the player can set, how it is kept between visits, and the forms of the client's own
//! menus.
use ruanti_gui::formspec::FormSource;
use ruanti_gui::text::formspec_escape;
use std::collections::BTreeMap;
use std::fmt::Write;

/// The player's settings, with the defaults of the reference.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// Percent.
    pub volume: i32,
    pub muted: bool,
    /// Nodes.
    pub viewing_range: i32,
    /// In hundredths of the reference's `mouse_sensitivity`, so 20 is 0.2.
    pub mouse_sensitivity: i32,
    pub invert_mouse: bool,
    /// Degrees.
    pub fov: i32,
    /// Percent, for forms and texts.
    pub gui_scale: i32,
    /// Percent, for the hotbar and what else the server puts on the screen.
    pub hud_scale: i32,
    pub view_bobbing: bool,
    /// Where the player is, at the top of the screen.
    pub coordinates: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            volume: 80,
            muted: false,
            viewing_range: 190,
            mouse_sensitivity: 20,
            invert_mouse: false,
            fov: 72,
            gui_scale: 100,
            hud_scale: 100,
            view_bobbing: true,
            coordinates: false,
        }
    }
}

/// A setting that is a number: name, what the menu calls it, unit, range and step.
struct Number {
    name: &'static str,
    label: &'static str,
    unit: &'static str,
    min: i32,
    max: i32,
    step: i32,
    of: fn(&mut Options) -> &mut i32,
}

const NUMBERS: [Number; 6] = [
    Number { name: "volume", label: "Volume", unit: " %", min: 0, max: 100, step: 5, of: |o| &mut o.volume },
    Number {
        name: "viewing_range",
        label: "Viewing range",
        unit: " nodes",
        min: 20,
        max: 500,
        step: 10,
        of: |o| &mut o.viewing_range,
    },
    Number {
        name: "mouse_sensitivity",
        label: "Mouse sensitivity",
        unit: " %",
        min: 1,
        max: 100,
        step: 1,
        of: |o| &mut o.mouse_sensitivity,
    },
    Number { name: "fov", label: "Field of view", unit: "°", min: 45, max: 120, step: 1, of: |o| &mut o.fov },
    Number {
        name: "gui_scale",
        label: "Size of menus",
        unit: " %",
        min: 50,
        max: 200,
        step: 10,
        of: |o| &mut o.gui_scale,
    },
    Number {
        name: "hud_scale",
        label: "Size of the hotbar",
        unit: " %",
        min: 50,
        max: 200,
        step: 10,
        of: |o| &mut o.hud_scale,
    },
];

/// The same for those that are on or off.
type Switch = (&'static str, &'static str, fn(&mut Options) -> &mut bool);

const SWITCHES: [Switch; 4] = [
    ("muted", "Sound off", |o| &mut o.muted),
    ("invert_mouse", "Invert the mouse", |o| &mut o.invert_mouse),
    ("view_bobbing", "Sway while walking", |o| &mut o.view_bobbing),
    ("coordinates", "Show coordinates", |o| &mut o.coordinates),
];

impl Options {
    /// Reads what [`Options::to_text`] wrote. Lines that make no sense are left out, because
    /// anything may be in a browser's storage.
    pub fn from_text(text: &str) -> Self {
        let mut options = Options::default();
        for line in text.lines() {
            let Some((name, value)) = line.split_once('=') else { continue };
            options.set(name.trim(), value.trim());
        }
        options
    }

    pub fn to_text(&self) -> String {
        let mut copy = self.clone();
        let mut out = String::new();
        for number in &NUMBERS {
            let _ = writeln!(out, "{}={}", number.name, (number.of)(&mut copy));
        }
        for (name, _, of) in &SWITCHES {
            let _ = writeln!(out, "{name}={}", of(&mut copy));
        }
        out
    }

    fn set(&mut self, name: &str, value: &str) -> bool {
        if let Some(number) = NUMBERS.iter().find(|n| n.name == name) {
            let Ok(value) = value.parse::<i32>() else { return false };
            let value = value.clamp(number.min, number.max);
            return std::mem::replace((number.of)(self), value) != value;
        }
        if let Some((_, _, of)) = SWITCHES.iter().find(|s| s.0 == name)
            && let Ok(value) = value.parse::<bool>()
        {
            return std::mem::replace(of(self), value) != value;
        }
        false
    }

    /// Takes over what was moved or ticked in the form of [`settings_menu`]. Returns what to
    /// tell the player about it, or `None` if nothing changed.
    pub fn take_fields(&mut self, fields: &BTreeMap<String, String>) -> Option<String> {
        let mut note = None;
        for (name, value) in fields {
            let value = match value.split_once(':') {
                Some(("CHG", position)) => position,
                // Where a slider has been all along.
                Some(_) => continue,
                None => value,
            };
            if self.set(name, value) {
                note = Some(self.describe(name));
            }
        }
        note
    }

    fn describe(&self, name: &str) -> String {
        let mut copy = self.clone();
        if let Some(n) = NUMBERS.iter().find(|n| n.name == name) {
            return format!("{}: {}{}", n.label, (n.of)(&mut copy), n.unit);
        }
        let Some((_, label, of)) = SWITCHES.iter().find(|s| s.0 == name) else { return String::new() };
        format!("{label}: {}", if *of(&mut copy) { "yes" } else { "no" })
    }
}

fn form(name: &str, formspec: String) -> FormSource {
    // The look that the server gives its forms does not belong on ours.
    FormSource { name: name.into(), formspec, prepend: String::new(), location: None }
}

pub const PAUSE: &str = "ruanti:pause";
pub const SETTINGS: &str = "ruanti:settings";
pub const KEYS: &str = "ruanti:keys";
pub const PASSWORD: &str = "ruanti:password";
pub const LINK: &str = "ruanti:link";

/// The menu behind the escape key. Its buttons are `continue` (which closes it), `settings`,
/// `keys`, `password` and `leave`.
pub fn pause_menu() -> FormSource {
    let mut s = String::from("formspec_version[6]size[6,7.4]");
    s += "button_exit[1,0.8;4,0.9;continue;Continue]";
    for (i, (name, label)) in [
        ("settings", "Settings"),
        ("keys", "Keys"),
        ("password", "Change password"),
        ("leave", "Leave the game"),
    ]
    .iter()
    .enumerate()
    {
        let _ = write!(s, "button[1,{:.1};4,0.9;{name};{label}]", 2.0 + 1.2 * i as f32);
    }
    form(PAUSE, s)
}

/// Sliders and check boxes named like the settings, and the button `back`.
pub fn settings_menu(options: &Options) -> FormSource {
    let mut now = options.clone();
    let rows = NUMBERS.len() as f32 * 0.9 + SWITCHES.len() as f32 * 0.7;
    let mut s = format!("formspec_version[6]size[11,{:.1}]", rows + 2.4);
    let mut y = 0.9;
    for n in &NUMBERS {
        let (thumb, value) = (((n.max - n.min) / 10).max(1), *(n.of)(&mut now));
        let _ = write!(
            s,
            "label[0.6,{y:.2};{}]scrollbaroptions[min={};max={};smallstep={};largestep={};thumbsize={thumb}]\
             scrollbar[4.6,{:.2};5.8,0.5;horizontal;{};{value}]",
            n.label,
            n.min,
            n.max,
            n.step,
            n.step * 2,
            y - 0.25,
            n.name,
        );
        y += 0.9;
    }
    for (name, label, of) in &SWITCHES {
        let _ = write!(s, "checkbox[0.6,{y:.2};{name};{};{}]", formspec_escape(label), of(&mut now));
        y += 0.7;
    }
    let _ = write!(s, "button[3.5,{:.2};4,0.8;back;Back]", y + 0.1);
    form(SETTINGS, s)
}

/// A list of keys and what they do, and the button `back`.
pub fn key_list<'a>(keys: impl IntoIterator<Item = (&'a str, &'a str)>) -> FormSource {
    let keys: Vec<_> = keys.into_iter().collect();
    let rows = keys.len().div_ceil(2);
    let mut s = format!("formspec_version[6]size[13,{:.1}]", rows as f32 * 0.55 + 2.4);
    for (i, (key, what)) in keys.iter().enumerate() {
        let (x, y) = (0.6 + (i / rows) as f32 * 6.2, 0.8 + (i % rows) as f32 * 0.55);
        let _ = write!(
            s,
            "label[{x:.1},{y:.2};{}]label[{:.1},{y:.2};{}]",
            formspec_escape(key),
            x + 2.4,
            formspec_escape(what)
        );
    }
    let _ = write!(s, "button[4.5,{:.1};4,0.8;back;Back]", rows as f32 * 0.55 + 1.1);
    form(KEYS, s)
}

/// Fields `old`, `new` and `again`, and the buttons `change` and `back`. `problem` says what
/// was wrong with the last attempt.
pub fn password_menu(problem: &str) -> FormSource {
    let mut s = String::from("formspec_version[6]size[7,6.7]");
    for (i, (name, label)) in
        [("old", "Old password"), ("new", "New password"), ("again", "New password again")].iter().enumerate()
    {
        let _ = write!(s, "pwdfield[0.7,{:.1};5.6,0.8;{name};{label}]", 0.9 + 1.3 * i as f32);
    }
    let _ = write!(s, "label[0.7,4.9;{}]", formspec_escape(problem));
    s += "button[0.7,5.4;2.7,0.8;change;Change]button[3.6,5.4;2.7,0.8;back;Back]";
    form(PASSWORD, s)
}

/// Letters in a line of an address: as many of the widest one as fit.
const ADDRESS_LINE: usize = 38;

/// Asks before a page of the internet is opened: `open` or `quit`.
/// `host` is the part of it that says whose page that is; what comes before it in the address may
/// be made to look like another one. `url` is as the browser writes it, in plain letters.
pub fn link_menu(url: &str, host: &str) -> FormSource {
    // An address has no spaces, and a line without them would run out of the box.
    let mut lines = String::with_capacity(url.len() + url.len() / ADDRESS_LINE);
    for (i, letter) in url.chars().enumerate() {
        if i > 0 && i % ADDRESS_LINE == 0 {
            lines.push('\n');
        }
        lines.push(letter);
    }
    // Who owns a host is written at the end of its name.
    let host = match host.char_indices().rev().nth(ADDRESS_LINE - 2) {
        Some((start, _)) if start > 0 => format!("...{}", &host[start..]),
        _ => host.to_owned(),
    };
    // Nothing of the server's form behind it may show through.
    let s = format!(
        "formspec_version[6]size[12,7]bgcolor[#202020;false]\
         label[0.6,0.6;Open a page of this site in a new tab?]label[0.6,1.2;{}]\
         textarea[0.6,1.7;10.8,3.6;;;{}]\
         button_exit[1.6,5.7;4,0.8;open;Open]button_exit[6.4,5.7;4,0.8;cancel;Cancel]",
        formspec_escape(&host),
        formspec_escape(&lines)
    );
    form(LINK, s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruanti_gui::ctx::{GuiContext, GuiSettings, View};
    use ruanti_gui::font::Fonts;
    use ruanti_gui::formspec::FormMenu;
    use ruanti_gui::paint::TextureSizes;
    use ruanti_types::{Inventory, InventoryLocation, ItemDefs, UVec2};

    struct Nothing(ItemDefs);

    impl TextureSizes for Nothing {
        fn texture_size(&self, _: &str) -> Option<UVec2> {
            None
        }
    }

    impl GuiContext for Nothing {
        fn inventory(&self, _: &InventoryLocation) -> Option<&Inventory> {
            None
        }
        fn items(&self) -> &ItemDefs {
            &self.0
        }
    }

    #[test]
    fn text_there_and_back() {
        let options =
            Options { volume: 35, muted: true, viewing_range: 240, invert_mouse: true, ..Default::default() };
        assert_eq!(Options::from_text(&options.to_text()), options);
    }

    #[test]
    fn odd_text() {
        let text = "volume=900\nfov=wide\nmuted=1\n\u{0}=\n=\nviewing_range=-5\nother=3";
        let expected = Options { volume: 100, viewing_range: 20, ..Default::default() };
        assert_eq!(Options::from_text(text), expected);
    }

    #[test]
    fn fields() {
        let mut options = Options::default();
        let fields = |list: &[(&str, &str)]| -> BTreeMap<String, String> {
            list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
        };
        let moved = fields(&[("volume", "CHG:50"), ("fov", "VAL:100"), ("quit", "true")]);
        assert_eq!(options.take_fields(&moved).as_deref(), Some("Volume: 50 %"));
        assert_eq!(options, Options { volume: 50, ..Default::default() });
        assert_eq!(options.take_fields(&moved), None);
        assert!(options.take_fields(&fields(&[("muted", "true")])).is_some());
        assert!(options.muted);
    }

    #[test]
    fn menus_have_no_mistakes() {
        let (ctx, fonts, settings) = (Nothing(ItemDefs::default()), Fonts::default(), GuiSettings::default());
        let view =
            View { ctx: &ctx, fonts: &fonts, settings: &settings, screen: UVec2::new(1280, 720), now: 0 };
        for source in [
            pause_menu(),
            settings_menu(&Options::default()),
            key_list([("W", "Forward"), ("[", "Odd; key"), ("I", "Inventory")]),
            password_menu("Those two [differ];"),
            link_menu("https://example.org/?a=[1];b,c", "example.org"),
            link_menu(&format!("https://{}/", "ab.".repeat(80)), &"ab.".repeat(80)),
        ] {
            let mut menu = FormMenu::new(source);
            menu.tick(&view);
            assert_eq!(menu.problems(), &[] as &[String], "{}", menu.source().name);
            assert!(menu.rect().max.x - menu.rect().min.x > 100.0);
        }
    }
}
