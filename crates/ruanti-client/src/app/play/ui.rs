//! Everything over the picture: the HUD, forms, the chat and the client's own menus. While one
//! of them has the keyboard, the player in the world gets no input.
use super::controls::{COMMANDS, Command, command};
use super::sound::Sound;
use crate::app::input::{InputState, MenuEvent, MenuInput};
use crate::app::page::Page;
use crate::app::touch;
use crate::app::typing::{Field, Typed};
use crate::media::Media;
use crate::options::{self, Options};
use crate::pictures::Pictures;
use bevy::input::keyboard::Key as LogicalKey;
use bevy::input::mouse::MouseButton as Button;
use bevy::prelude::KeyCode;
use glam::Vec3;
use ruanti_fx::CameraMode;
use ruanti_game::{Display, FormSource as GameForm, Game, GameEvent};
use ruanti_gui::chat::{Chat, ChatAction, Console};
use ruanti_gui::ctx::{Fields, GuiAction, GuiContext, GuiSettings, View};
use ruanti_gui::event::{Binding, InputEvent, Key, KeyEvent, MouseButton};
use ruanti_gui::font::Fonts;
use ruanti_gui::formspec::{Cursor, FormMenu, FormSource};
use ruanti_gui::geom::IRect;
use ruanti_gui::hud::{ClipPoint, DebugInfo, Hud, HudState, Nametag};
use ruanti_gui::paint::TextureSizes;
use ruanti_gui::text::{EnrichedString, Translations};
use ruanti_proto::HudParam;
use ruanti_tex::TextureSource;
use ruanti_types::{
    BS, Color, DrawCmd, DrawList, I16Vec3, IVec2, Inventory, InventoryLocation, ItemDefs, PointedThing,
    Rect, UVec2, Vec2,
};
use std::cell::RefCell;
use std::collections::HashMap;

/// Where the browser keeps the settings.
const STORED: &str = "ruanti-settings";
/// Part of the screen that the chat history takes (`console_height`).
const CONSOLE_HEIGHT: f32 = 0.6;
/// The viewing range on phones and tablets until the player sets one.
const SMALL_RANGE: i32 = 120;
/// Nodes by which a key press changes the viewing range.
const RANGE_STEP: f32 = 10.0;

/// The keys that move the player, for the list in the menu.
const MOVEMENT_KEYS: [(&str, &str); 13] = [
    ("W A S D", "Walk"),
    ("Space", "Jump, climb, fly up"),
    ("Shift", "Sneak, climb or fly down"),
    ("E", "Special: faster"),
    ("Left button", "Dig, hit"),
    ("Right button", "Place, use"),
    ("Wheel, 1 to 0", "Choose an item"),
    ("B, N", "Previous, next item"),
    ("Q", "Drop the items"),
    ("Shift+Q", "Drop one item"),
    ("Z", "Zoom"),
    ("Ctrl+V", "Paste"),
    ("Tab", "Complete a name in the chat"),
];

/// The game as the GUI sees it.
struct Context<'a> {
    game: &'a Game,
    /// Making a texture changes the source's cache, but asking for its size should not need
    /// more than a shared reference.
    source: RefCell<&'a mut TextureSource>,
    /// Knows the models that forms show, and reads each file once.
    pictures: RefCell<&'a mut Pictures>,
    /// The model files of the server by name.
    models: &'a HashMap<String, Vec<u8>>,
    translations: &'a Translations,
}

impl TextureSizes for Context<'_> {
    fn texture_size(&self, texture: &str) -> Option<UVec2> {
        self.source.borrow_mut().dimensions(texture).map(UVec2::from)
    }

    fn is_known(&self, file: &str) -> bool {
        self.source.borrow().is_known_source_image(file)
    }
}

impl GuiContext for Context<'_> {
    fn inventory(&self, at: &InventoryLocation) -> Option<&Inventory> {
        self.game.inventory_at(at)
    }

    fn items(&self) -> &ItemDefs {
        &self.game.items
    }

    fn translations(&self) -> Option<&Translations> {
        Some(self.translations)
    }

    fn resolve_text(&self, node: I16Vec3, text: &str) -> Option<String> {
        let name = text.strip_prefix("${")?.strip_suffix('}')?;
        let value = self.game.map.meta(node)?.fields.get(name)?;
        Some(String::from_utf8_lossy(value).into_owned())
    }

    fn mesh_frames(&self, mesh: &str) -> Option<f32> {
        self.pictures.borrow_mut().mesh_frames(mesh, self.models)
    }
}

/// What drawing and input need from outside.
pub struct Around<'a> {
    pub game: &'a mut Game,
    pub media: &'a mut Media,
    pub fonts: &'a Fonts,
    pub sound: &'a mut Sound,
    pub page: &'a Page,
}

/// What the player asked for that is not the game's or the GUI's business.
#[derive(Clone, PartialEq, Eq)]
pub enum Wish {
    Leave,
    ChangePassword { old: String, new: String },
}

pub struct Ui {
    pub options: Options,
    hud: Hud,
    chat: Chat,
    console: Console,
    /// The form of the server or of the game.
    form: Option<FormMenu>,
    /// A menu of the client, over the form.
    menu: Option<FormMenu>,
    /// The address that a link menu is about.
    link: String,
    translations: Translations,
    settings: GuiSettings,
    screen: UVec2,
    /// Milliseconds.
    now: u64,
    /// Chat lines that the game has and [`Chat`] has not.
    new_lines: usize,
    /// The key that opened something and is still held: what it repeats is not meant as input.
    opener: Option<KeyCode>,
    /// Keys that went down in this frame while no menu had the keyboard.
    world_keys: Vec<KeyCode>,
    /// The server has not yet said whether the old password was right.
    awaits_password: bool,
    cursor: IVec2,
    /// Whether the settings still have to be kept.
    unsaved: bool,
    /// The browser had settings of an earlier visit.
    had_settings: bool,
    /// Frames per second, smoothed.
    fps: f32,
}

fn storage() -> Option<web_sys::Storage> {
    // Refused in some private windows and when the player has forbidden it.
    web_sys::window()?.local_storage().ok()?
}

impl Default for Ui {
    fn default() -> Self {
        let kept = storage().and_then(|s| s.get_item(STORED).ok().flatten());
        Ui {
            had_settings: kept.is_some(),
            options: Options::from_text(&kept.unwrap_or_default()),
            hud: Hud::default(),
            chat: Chat::new(),
            console: Console::default(),
            form: None,
            menu: None,
            link: String::new(),
            translations: Translations::default(),
            settings: GuiSettings::default(),
            screen: UVec2::ONE,
            now: 0,
            new_lines: 0,
            opener: None,
            world_keys: Vec::new(),
            awaits_password: false,
            cursor: IVec2::ZERO,
            unsaved: false,
            fps: 60.0,
        }
    }
}

// Macros, because methods would borrow all of `self`.
macro_rules! context {
    ($ui:ident, $around:expr) => {
        Context {
            game: &*$around.game,
            source: RefCell::new(&mut $around.media.source),
            pictures: RefCell::new(&mut $around.media.pictures),
            models: &$around.media.models,
            translations: &$ui.translations,
        }
    };
}

macro_rules! view {
    ($ui:ident, $context:expr, $fonts:expr) => {
        View { ctx: &$context, fonts: $fonts, settings: &$ui.settings, screen: $ui.screen, now: $ui.now }
    };
}

fn key(event: &crate::app::input::KeyEvent, ctrl: bool) -> Key {
    match &event.key {
        LogicalKey::Escape => Key::Escape,
        LogicalKey::Enter => Key::Enter,
        LogicalKey::Space => Key::Space,
        LogicalKey::Tab => Key::Tab,
        LogicalKey::ArrowUp => Key::Up,
        LogicalKey::ArrowDown => Key::Down,
        LogicalKey::ArrowLeft => Key::Left,
        LogicalKey::ArrowRight => Key::Right,
        LogicalKey::Home => Key::Home,
        LogicalKey::End => Key::End,
        LogicalKey::PageUp => Key::PageUp,
        LogicalKey::PageDown => Key::PageDown,
        LogicalKey::Backspace => Key::Backspace,
        LogicalKey::Delete => Key::Delete,
        LogicalKey::Insert => Key::Insert,
        LogicalKey::Character(c) if ctrl => match c.to_lowercase().as_str() {
            "a" => Key::A,
            "c" => Key::C,
            "v" => Key::V,
            "x" => Key::X,
            _ => Key::Other,
        },
        LogicalKey::Character(c) if c.as_str() == " " => Key::Space,
        _ => Key::Other,
    }
}

/// The address that a link leads to, as the browser understands it, and the name of the host in
/// it. In this form nothing is hidden: strange letters are written in plain ones, and line breaks
/// are gone. Like Luanti's own client, this takes nothing but web pages: `javascript:` would run
/// in our page, and other programs have addresses of their own.
fn web_address(link: &str) -> Option<(String, String)> {
    let is_web = |link: &str| link.starts_with("http://") || link.starts_with("https://");
    let url = is_web(link).then(|| web_sys::Url::new(link).ok())??;
    Some((url.href(), url.host())).filter(|(address, _)| is_web(address))
}

fn mouse_button(button: Button) -> MouseButton {
    match button {
        Button::Left => MouseButton::Left,
        Button::Middle => MouseButton::Middle,
        Button::Right => MouseButton::Right,
        Button::Back => MouseButton::Other(4),
        Button::Forward => MouseButton::Other(5),
        Button::Other(n) => MouseButton::Other(n.min(250) as u8),
    }
}

/// One thing the player did, in the GUI's form.
struct Happened {
    event: InputEvent,
    /// Where the key is on the keyboard, for keys.
    code: Option<KeyCode>,
    repeat: bool,
}

impl From<InputEvent> for Happened {
    fn from(event: InputEvent) -> Self {
        Happened { event, code: None, repeat: false }
    }
}

/// Adds what a key does, as the GUI understands it.
fn key_event(event: &crate::app::input::KeyEvent, shift: bool, ctrl: bool, out: &mut Vec<Happened>) {
    let binding = command(event.code).map(|c| match c {
        Command::Inventory => Binding::Inventory,
        Command::Menu => Binding::Pause,
        _ => Binding::Other,
    });
    let typed = event.text.as_deref().filter(|_| event.pressed && !ctrl).unwrap_or("");
    let mut letters = typed.chars().filter(|c| !c.is_control());
    let first = letters.next();
    let rest: String = letters.collect();
    // With control held the letter still counts, for shortcuts.
    let shortcut = match &event.key {
        LogicalKey::Character(c) if ctrl => c.chars().next(),
        _ => None,
    };
    let key = KeyEvent {
        key: key(event, ctrl),
        pressed: event.pressed,
        shift,
        ctrl,
        ch: first.or(shortcut),
        binding,
        symbol: String::new(),
    };
    out.push(Happened { event: InputEvent::Key(key), code: Some(event.code), repeat: event.repeat });
    if !rest.is_empty() {
        out.push(InputEvent::Text(rest).into());
    }
}

/// The frame's input in the order it happened. Only of the wheel nobody knows when.
fn events(state: &InputState, cursor: &mut IVec2) -> Vec<Happened> {
    // Which of these are down at each event: a whole shortcut may lie within one slow frame.
    let mut shifts = [KeyCode::ShiftLeft, KeyCode::ShiftRight].map(|k| (k, state.was_pressed(k)));
    let mut ctrls = [KeyCode::ControlLeft, KeyCode::ControlRight, KeyCode::SuperLeft, KeyCode::SuperRight]
        .map(|k| (k, state.was_pressed(k)));
    let any = |keys: &[(KeyCode, bool)]| keys.iter().any(|(_, down)| *down);
    let mut out: Vec<Happened> = Vec::new();
    let mut keys = state.key_events.iter();
    let mut keys_done = 0;
    let mut take_key = |out: &mut Vec<Happened>, shifts: &mut [(KeyCode, bool); 2], ctrls: &mut [(KeyCode, bool); 4]| {
        let Some(event) = keys.next() else { return false };
        for (key, down) in shifts.iter_mut().chain(ctrls.iter_mut()) {
            if *key == event.code {
                *down = event.pressed;
            }
        }
        key_event(event, any(shifts), any(ctrls), out);
        true
    };
    for MenuEvent { what, keys_before } in &state.menu_events {
        while keys_done < *keys_before && take_key(&mut out, &mut shifts, &mut ctrls) {
            keys_done += 1;
        }
        let (position, button) = match what {
            MenuInput::Pointer { position, button } => (position, button),
            MenuInput::Pasted(text) => {
                out.push(InputEvent::Paste(text.clone()).into());
                continue;
            }
            MenuInput::Typed(Typed::Composing(text)) => {
                out.push(InputEvent::Compose(text.clone()).into());
                continue;
            }
            MenuInput::Typed(Typed::Text { delete, text }) => {
                let back = || InputEvent::Key(KeyEvent::press(Key::Backspace)).into();
                out.extend(std::iter::repeat_with(back).take(*delete));
                if !text.is_empty() {
                    out.push(InputEvent::Text(text.clone()).into());
                }
                continue;
            }
        };
        let (shift, ctrl) = (any(&shifts), any(&ctrls));
        let pos = position.as_ivec2();
        if pos != *cursor {
            *cursor = pos;
            out.push(InputEvent::MouseMove { pos, shift }.into());
        }
        match button.map(|(button, pressed)| (mouse_button(button), pressed)) {
            Some((button, true)) => out.push(InputEvent::MouseDown { pos, button, shift, ctrl }.into()),
            Some((button, false)) => out.push(InputEvent::MouseUp { pos, button, shift, ctrl }.into()),
            None => {}
        }
    }
    while take_key(&mut out, &mut shifts, &mut ctrls) {}
    let pos = *cursor;
    if state.wheel.y != 0.0 {
        out.push(InputEvent::Wheel { pos, up: state.wheel.y, shift: any(&shifts) }.into());
    }
    out
}

impl Ui {
    /// Something other than the player in the world gets the keys and the mouse.
    pub fn has_keyboard(&self) -> bool {
        self.form.is_some() || self.menu.is_some() || self.console.is_open()
    }

    /// Degrees per unit of mouse movement, before the correction for zoom.
    pub fn mouse_sensitivity(&self) -> f32 {
        self.options.mouse_sensitivity as f32 / 100.0
    }

    /// What is open, for tests: 1 a form, 2 a menu, 4 the chat, or a sum of these.
    pub fn open(&self) -> u8 {
        u8::from(self.form.is_some())
            | u8::from(self.menu.is_some()) << 1
            | u8::from(self.console.is_open()) << 2
    }

    /// The player has not switched the HUD off.
    pub fn shows_hud(&self) -> bool {
        self.hud.visible()
    }

    /// Where the slots of the hotbar were last drawn, in physical pixels.
    pub fn hotbar_places(&self) -> Vec<(u16, IRect)> {
        if self.has_keyboard() { Vec::new() } else { self.hud.hotbar_places() }
    }

    /// Phones and tablets have less memory and power than a computer. Whoever has chosen a range
    /// keeps it.
    pub fn suit_small_devices(&mut self) {
        if !self.had_settings {
            self.options.viewing_range = SMALL_RANGE;
        }
    }

    pub fn add_translation(&mut self, name: &str, data: &[u8]) {
        self.translations.load(name, data);
    }

    /// Hands the settings to those they concern. Call it when a game begins too.
    pub fn apply_options(&mut self, game: &mut Game, sound: &mut Sound) {
        let o = &self.options;
        sound.volume.volume = o.volume as f32 / 100.0;
        sound.volume.muted = o.muted;
        game.settings.viewing_range = o.viewing_range as f32;
        game.settings.fov = o.fov as f32;
        game.settings.view_bobbing = if o.view_bobbing { 1.0 } else { 0.0 };
    }

    /// Keeps the settings in the browser, unless it does not want to.
    fn save(&mut self) {
        self.unsaved = false;
        if let Some(storage) = storage() {
            let _ = storage.set_item(STORED, &self.options.to_text());
        }
    }

    /// The window as it is in this frame, and the time.
    pub fn begin(&mut self, display: &Display, now_ms: f64, dtime: f32) {
        self.now = now_ms as u64;
        self.screen = display.size;
        self.settings.density = display.density;
        self.settings.scaling = display.gui_scaling;
        self.settings.touch = display.touch;
        self.hud.settings.scaling = display.hud_scaling;
        let bar = if display.touch { touch::TOP_BAR * display.density } else { 0.0 };
        self.hud.settings.top_margin = bar as i32;
        // The keyboard on the screen takes half of the window.
        self.console.settings.prompt_height = if display.touch { 0.5 } else { 0.2 };
        if dtime > 0.0 {
            self.fps += (1.0 / dtime - self.fps) * 0.05;
        }
        self.chat.expire(self.now);
    }

    /// Text size that fits the window and the settings, for [`Fonts`].
    pub fn font_scale(&self) -> f32 {
        self.settings.density * self.settings.scaling
    }

    /// Call for every event of the game.
    pub fn event(&mut self, event: &GameEvent, game: &Game) {
        match event {
            GameEvent::HudAdded(id) => {
                if let Some(element) = game.hud.get(id) {
                    self.hud.add(*id, element.clone());
                }
            }
            GameEvent::HudChanged(id) => {
                if let Some(element) = game.hud.get(id) {
                    self.hud.replace(*id, element.clone());
                }
            }
            GameEvent::HudRemoved(id) => self.hud.remove(*id),
            GameEvent::HudSettingsChanged | GameEvent::Started => {
                self.hud.set_flags(game.hud_flags, u32::MAX);
                self.hud.set_param(HudParam::HotbarItemCount(i32::from(game.inventory.hotbar_size)));
                self.hud.set_param(HudParam::HotbarImage(game.hotbar_image.clone()));
                self.hud.set_param(HudParam::HotbarSelectedImage(game.hotbar_selected_image.clone()));
            }
            GameEvent::Chat => self.new_lines += 1,
            GameEvent::Status(text) => self.hud.show_status(text.clone(), self.now),
            GameEvent::FormOpened => {
                let Some(open) = &game.forms.open else { return };
                let source = FormSource {
                    name: open.source.name().to_owned(),
                    formspec: open.formspec.clone(),
                    prepend: game.forms.prepend.clone(),
                    location: match &open.source {
                        GameForm::Inventory | GameForm::Node(_) => Some(open.source.context()),
                        _ => None,
                    },
                };
                match &mut self.form {
                    Some(form) => form.show(source),
                    None => self.form = Some(FormMenu::new(source)),
                }
            }
            GameEvent::FormUpdated => {
                if let (Some(form), Some(open)) = (&mut self.form, &game.forms.open) {
                    form.update(&open.formspec);
                }
            }
            GameEvent::FormClosed => self.form = None,
            _ => {}
        }
    }

    /// Call after the events of a frame: takes over the new chat lines.
    pub fn take_chat(&mut self, game: &Game) {
        let count = std::mem::take(&mut self.new_lines);
        let skip = game.chat.lines.len().saturating_sub(count);
        for line in game.chat.lines.iter().skip(skip) {
            self.chat.add_message(&line.text, Some(&self.translations), self.now);
        }
    }

    fn show_status(&mut self, text: &str) {
        self.hud.show_status(text, self.now);
    }

    fn open_menu(&mut self, source: FormSource) {
        match &mut self.menu {
            Some(menu) => menu.show(source),
            None => self.menu = Some(FormMenu::new(source)),
        }
    }

    /// The answer to a change of the password.
    pub fn password_answer(&mut self, sent: bool) {
        self.awaits_password = false;
        if sent {
            self.menu = None;
            self.show_status("The new password has been sent");
        } else {
            self.open_menu(options::password_menu("The old password is wrong."));
        }
    }

    /// Acts on the player's input. The world gets none while [`Ui::has_keyboard`] says so.
    pub fn input(&mut self, state: &InputState, around: &mut Around) -> Vec<Wish> {
        let mut wishes = Vec::new();
        self.world_keys.clear();
        if state.pointer_lost && !self.has_keyboard() {
            // This is how browsers tell of the escape key while the pointer is caught.
            self.open_menu(options::pause_menu());
        }
        if self.opener.is_some_and(|key| !state.pressed(key)) {
            self.opener = None;
        }
        let mut cursor = self.cursor;
        let all = events(state, &mut cursor);
        self.cursor = cursor;
        for Happened { event, code, repeat } in all {
            let is_release = matches!(&event, InputEvent::Key(k) if !k.pressed);
            if code.is_some() && code == self.opener {
                if !is_release {
                    continue;
                }
                // It may come again in the same frame if the computer is slow, and then it is typed.
                self.opener = None;
            }
            if self.menu.is_some() || self.form.is_some() {
                self.form_input(&event, around, &mut wishes);
            } else if self.console.is_open() {
                self.console_input(code, &event, around);
            } else if let Some(code) = code.filter(|_| !is_release) {
                if !repeat {
                    self.world_keys.push(code);
                }
                self.command(code, repeat, around);
            }
        }
        let field = self.text_field(around);
        around.page.text_field(field);
        wishes
    }

    /// The cursor of the text field that has the keyboard, if one does.
    fn text_field(&self, around: &mut Around) -> Option<Field> {
        let context = context!(self, around);
        let view = view!(self, context, around.fonts);
        let caret = match self.menu.as_ref().or(self.form.as_ref()) {
            Some(form) => form.caret(&view),
            None => self.console.caret(&view, &self.chat),
        }?;
        let density = self.settings.density.max(0.1);
        Some(Field {
            position: caret.min.as_vec2() / density,
            height: caret.height as f32 / density,
            password: caret.password,
            before: caret.before,
        })
    }

    /// Keys that went down in this frame and that no menu took.
    pub fn world_keys(&self) -> &[KeyCode] {
        &self.world_keys
    }

    /// A key that went down while the player was in the world.
    fn command(&mut self, code: KeyCode, repeat: bool, around: &mut Around) {
        let Some(command) = command(code) else { return };
        if repeat && !matches!(command, Command::RangeUp | Command::RangeDown) {
            return;
        }
        match command {
            Command::Menu => self.open_menu(options::pause_menu()),
            Command::Inventory => around.game.open_inventory(),
            Command::Chat | Command::Slash | Command::Console => {
                let context = context!(self, around);
                let view = view!(self, context, around.fonts);
                match command {
                    Command::Console => self.console.open(&view, &mut self.chat, CONSOLE_HEIGHT),
                    Command::Chat => self.console.open_prompt(&view, &mut self.chat, ""),
                    _ => self.console.open_prompt(&view, &mut self.chat, "/"),
                }
            }
            Command::Fly => around.game.toggle_fly(),
            Command::Fast => around.game.toggle_fast(),
            Command::Noclip => around.game.toggle_noclip(),
            Command::Minimap => around.game.next_minimap_mode(),
            Command::Camera => around.game.next_camera_mode(),
            Command::Mute => {
                self.options.muted = !self.options.muted;
                self.apply_options(around.game, around.sound);
                self.save();
                self.show_status(if self.options.muted { "Sound off" } else { "Sound on" });
            }
            Command::Coordinates => {
                self.options.coordinates = !self.options.coordinates;
                self.save();
            }
            Command::ToggleHud => self.hud.toggle_hud(self.now),
            Command::ToggleChat => self.hud.toggle_chat(self.now),
            Command::ToggleDebug => {
                self.hud.toggle_debug(around.game.privileges.contains("debug"), self.now);
            }
            Command::RangeUp | Command::RangeDown => {
                let up = command == Command::RangeUp;
                around.game.change_viewing_range(if up { RANGE_STEP } else { -RANGE_STEP });
                self.options.viewing_range = around.game.settings.viewing_range as i32;
                self.save();
            }
        }
        if self.has_keyboard() {
            self.opener = Some(code);
        }
    }

    fn form_input(&mut self, event: &InputEvent, around: &mut Around, wishes: &mut Vec<Wish>) {
        let is_menu = self.menu.is_some();
        let actions = {
            let context = context!(self, around);
            let view = view!(self, context, around.fonts);
            let open = if is_menu { &mut self.menu } else { &mut self.form };
            let Some(open) = open else { return };
            open.handle(&view, event)
        };
        self.carry_out(actions, is_menu, around, wishes);
    }

    fn console_input(&mut self, code: Option<KeyCode>, event: &InputEvent, around: &mut Around) {
        if code.and_then(command) == Some(Command::Console) {
            if matches!(event, InputEvent::Key(k) if k.pressed) {
                self.console.close();
            }
            return;
        }
        let actions = {
            let context = context!(self, around);
            let view = view!(self, context, around.fonts);
            self.console.handle(&view, &mut self.chat, event, &around.game.players)
        };
        for action in actions {
            match action {
                ChatAction::Send(line) => around.game.send_chat(&line),
                ChatAction::Gui(action) => self.gui_action(action, around),
            }
        }
    }

    fn carry_out(
        &mut self,
        actions: Vec<GuiAction>,
        is_menu: bool,
        around: &mut Around,
        wishes: &mut Vec<Wish>,
    ) {
        for action in actions {
            match action {
                GuiAction::Fields(fields) if is_menu => self.menu_fields(&fields, around, wishes),
                GuiAction::Fields(fields) => around.game.send_fields(fields),
                GuiAction::Close if is_menu => {
                    self.menu = None;
                    if self.unsaved {
                        self.save();
                    }
                }
                GuiAction::Close => {
                    around.game.close_form();
                    // The game reports it in the next frame; until then nobody may use it.
                    self.form = None;
                }
                action => self.gui_action(action, around),
            }
        }
    }

    fn gui_action(&mut self, action: GuiAction, around: &mut Around) {
        match action {
            GuiAction::Inventory(action) => around.game.inventory_action(action),
            GuiAction::OpenUrl(url) => match web_address(&url) {
                Some((address, host)) => {
                    self.open_menu(options::link_menu(&address, &host));
                    self.link = address;
                }
                None => self.show_status("Only links to web pages can be opened"),
            },
            GuiAction::Copy(text) => around.page.copy(&text),
            GuiAction::Sound(sound) => around.sound.click(&sound),
            // The browser pastes when the keys for it are pressed, whether asked or not, and it
            // can take pictures itself.
            GuiAction::RequestPaste | GuiAction::Screenshot => {}
            GuiAction::Fields(_) | GuiAction::Close => {}
        }
    }

    /// Input from one of the client's own menus.
    fn menu_fields(&mut self, fields: &Fields, around: &mut Around, wishes: &mut Vec<Wish>) {
        let Some(menu) = &self.menu else { return };
        let name = menu.source().name.clone();
        let has = |field: &str| fields.contains_key(field);
        if has("back") {
            if self.unsaved {
                self.save();
            }
            self.open_menu(options::pause_menu());
            return;
        }
        match name.as_str() {
            options::PAUSE => {
                if has("settings") {
                    self.open_menu(options::settings_menu(&self.options));
                } else if has("keys") {
                    let commands = COMMANDS.iter().map(|c| (c.2, c.3));
                    self.open_menu(options::key_list(MOVEMENT_KEYS.into_iter().chain(commands)));
                } else if has("password") {
                    self.open_menu(options::password_menu(""));
                } else if has("leave") {
                    wishes.push(Wish::Leave);
                }
            }
            options::SETTINGS => {
                if let Some(note) = self.options.take_fields(fields) {
                    self.unsaved = true;
                    self.apply_options(around.game, around.sound);
                    self.show_status(&note);
                }
            }
            options::PASSWORD if has("change") && !self.awaits_password => {
                let field = |name: &str| fields.get(name).cloned().unwrap_or_default();
                if field("new") == field("again") {
                    wishes.push(Wish::ChangePassword { old: field("old"), new: field("new") });
                    // Servers can take seconds, and an older message must not look like the answer.
                    self.awaits_password = true;
                    self.open_menu(options::password_menu("Waiting for the server..."));
                } else {
                    self.open_menu(options::password_menu("The new passwords differ."));
                }
            }
            options::LINK if has("open") => {
                if let Some(window) = web_sys::window() {
                    // The other page must not get a hold of this one, nor learn where it is.
                    let _ = window.open_with_url_and_target_and_features(&self.link, "_blank", "noopener,noreferrer");
                }
            }
            _ => {}
        }
    }

    /// Everything over the world, back to front. `notice` is shown in the middle while nothing
    /// else is open.
    pub fn draw(
        &mut self,
        around: &mut Around,
        dtime: f32,
        notice: Option<&str>,
        wishes: &mut Vec<Wish>,
    ) -> DrawList {
        let mut list = DrawList::new();
        for is_menu in [false, true] {
            let actions = {
                let context = context!(self, around);
                let view = view!(self, context, around.fonts);
                let open = if is_menu { &mut self.menu } else { &mut self.form };
                open.as_mut().map(|m| m.tick(&view)).unwrap_or_default()
            };
            self.carry_out(actions, is_menu, around, wishes);
        }
        around.game.hold_inventory = self.form.as_ref().is_some_and(FormMenu::holds_inventory);

        let recent = self.chat.recent_text();
        let context = context!(self, around);
        let view = view!(self, context, around.fonts);
        self.console.tick(&view, &mut self.chat);
        let game = context.game;
        let camera = game.view;
        let to_screen = camera.view_projection();
        let offset = camera.offset.as_vec3() * BS;
        let project = |at: Vec3| {
            let p = to_screen * (at - offset).extend(1.0);
            ClipPoint { x: p.x, y: p.y, w: p.w }
        };
        let nametags: Vec<Nametag> = game
            .objects
            .iter()
            .filter(|object| object.properties.is_visible && object.nametag().is_some())
            .filter_map(|object| Nametag::of(&object.properties, object.position()))
            .collect();
        let pointed_node = match game.pointed {
            PointedThing::Node { under, .. } => {
                let node = game.map.node(under);
                Some((game.nodes.get(node.content).name.as_str(), node.param2))
            }
            _ => None,
        };
        let state = HudState {
            protocol: game.login.protocol_version,
            wield_index: game.inventory.wield_index(),
            player_pos: game.player.position(),
            camera_yaw: game.player.yaw,
            camera_pitch: game.player.pitch,
            projection: &project,
            nametags: &nametags,
            info_text: &game.infotext,
            recent_chat: Some(&recent),
            console_open: self.console.is_visible(),
            menu_open: self.form.is_some() || self.menu.is_some(),
            crosshair: game.camera_mode != CameraMode::ThirdFront,
            pointing_at_object: matches!(game.pointed, PointedThing::Object { .. }),
            coordinates: self.options.coordinates,
            minimap: game.minimap.current().is_some(),
            debug_privilege: game.privileges.contains("debug"),
            debug: DebugInfo {
                version: concat!("ruanti ", env!("CARGO_PKG_VERSION")),
                fps: self.fps as u16,
                drawtime_ms: dtime * 1000.0,
                view_range: Some(game.settings.viewing_range as i32),
                pointed_node,
                ..Default::default()
            },
        };
        self.hud.draw(&view, &state, &mut list);
        for open in [&mut self.form, &mut self.menu].into_iter().flatten() {
            open.draw(&view, &mut list);
        }
        if self.console.is_visible() {
            self.console.draw(&view, &self.chat, &mut list);
        }
        if let Some(notice) = notice.filter(|_| !self.has_keyboard()) {
            hint(around.fonts, self.screen, notice, &mut list);
        }
        let shape = match self.menu.as_ref().or(self.form.as_ref()).map(FormMenu::cursor) {
            Some(Cursor::Text) => "text",
            Some(Cursor::Hand) => "pointer",
            _ => "default",
        };
        around.page.set_cursor(shape);
        list
    }
}

/// A line in the middle of the screen, on a dark band.
fn hint(fonts: &Fonts, screen: UVec2, text: &str, list: &mut DrawList) {
    let font = fonts.default_font();
    let text = EnrichedString::plain(text);
    let size = fonts.dimension(font, text.chars().iter().copied());
    let pos = IVec2::new((screen.x as i32 - size.x) / 2, screen.y as i32 * 2 / 5 - size.y / 2);
    let margin = Vec2::new(size.y as f32, size.y as f32 * 0.5);
    let rect = Rect { min: pos.as_vec2() - margin, max: (pos + size).as_vec2() + margin };
    list.push(DrawCmd::Clip(None));
    list.push(DrawCmd::Fill { rect, colors: [Color::argb(170, 0, 0, 0); 4] });
    fonts.draw(list, font, &text, pos);
}
