//! Forms the client makes itself.
use super::FormSource;
use crate::text::formspec_escape;

/// The menu behind the escape key. The fields it sends are `btn_continue`,
/// `btn_change_password`, `btn_settings`, `btn_sound`, `btn_exit_menu` and
/// `btn_exit_os`; the buttons for the first and the last two close it.
#[derive(Clone, Debug, Default)]
pub struct PauseMenu<'a> {
    /// The game runs locally for one player, so it can really be paused.
    pub singleplayer: bool,
    /// Text on the left, such as the version and what is being played.
    pub info: &'a str,
    /// Whether to offer leaving the program and not just the game.
    pub exit_to_os: bool,
    pub prepend: &'a str,
}

/// Its name, which no server can use for this menu.
pub const PAUSE_MENU: &str = "MT_PAUSE_MENU";
pub const DEATH_SCREEN: &str = "MT_DEATH_SCREEN";

impl PauseMenu<'_> {
    pub fn source(&self) -> FormSource {
        let mut y = if self.singleplayer { 0.7 } else { 0.1 };
        let mut button = |kind: &str, name: &str, label: &str| {
            let s = format!("{kind}[4,{y};3,0.5;{name};{label}]");
            y += 1.0;
            s
        };
        let mut s = String::from("formspec_version[1]size[11,5.5,true]");
        s += &button("button_exit", "btn_continue", "Continue");
        if self.singleplayer {
            s += "field[4.95,0;5,1.5;;Game paused;]";
        } else {
            s += &button("button", "btn_change_password", "Change Password");
        }
        s += &button("button", "btn_settings", "Settings");
        s += &button("button", "btn_sound", "Sound Volume");
        s += &button("button_exit", "btn_exit_menu", "Exit to Menu");
        if self.exit_to_os {
            s += &button("button_exit", "btn_exit_os", "Exit to OS");
        }
        s += &format!("textarea[0.4,0.25;3.9,6.25;;{};]", formspec_escape(self.info));
        FormSource { name: PAUSE_MENU.into(), formspec: s, prepend: self.prepend.into(), location: None }
    }
}

/// For servers that do not send a death screen. A `quit` field asks for the respawn.
pub fn death_screen(prepend: &str) -> FormSource {
    let formspec = "formspec_version[1]size[11,5.5,true]bgcolor[#320000b4;true]\
                    label[4.85,1.35;You died]button_exit[4,3;3,0.5;btn_respawn;Respawn]";
    FormSource {
        name: DEATH_SCREEN.into(),
        formspec: formspec.into(),
        prepend: prepend.into(),
        location: None,
    }
}
