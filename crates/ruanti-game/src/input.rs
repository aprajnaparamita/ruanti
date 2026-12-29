//! What the player does, without saying which device it came from, and the settings.
use glam::{UVec2, Vec2};
use ruanti_sim::light::LightCurveSettings;
use ruanti_sim::map::{DEFAULT_BLOCK_LIMIT, DEFAULT_UNLOAD_TIMEOUT};
use ruanti_sim::player::MoveSettings;

pub use ruanti_sim::dig::{Button, DigSettings};

/// Everything the player did since the last frame.
///
/// Leave it at its default while a menu or the chat console has the keyboard.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Input {
    /// Strength of the direction keys, 0 to 1.
    pub up: f32,
    pub down: f32,
    pub left: f32,
    pub right: f32,
    /// Speed (0 to 1) and direction (radians, 0 forward, positive right) of a stick. Used
    /// while no direction key is held.
    pub stick: Option<(f32, f32)>,
    pub jump: bool,
    pub sneak: bool,
    pub aux1: bool,
    pub zoom: bool,
    pub dig: Button,
    pub place: Button,
    /// Degrees to turn: `x` to the left, `y` down. Sensitivity is already applied; see
    /// `Game::sensitivity` for the part that depends on zoom.
    pub turn: Vec2,
    /// Hotbar slots to move by, as with the mouse wheel. Goes round at the ends.
    pub hotbar_step: i32,
    /// Hotbar slot to select.
    pub hotbar_slot: Option<u16>,
    pub drop: Option<Drop>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drop {
    One,
    Stack,
}

/// The window the game is shown in, which the server wants to know.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Display {
    /// Physical pixels.
    pub size: UVec2,
    /// Physical pixels per logical one.
    pub density: f32,
    pub gui_scaling: f32,
    pub hud_scaling: f32,
    pub touch: bool,
}

impl Default for Display {
    fn default() -> Self {
        Display {
            size: UVec2::new(1280, 720),
            density: 1.0,
            gui_scaling: 1.0,
            hud_scaling: 1.0,
            touch: false,
        }
    }
}

impl Display {
    pub fn aspect(&self) -> f32 {
        self.size.x.max(1) as f32 / self.size.y.max(1) as f32
    }

    /// Size of the largest formspec that fits, in its own units (`calculateMaxFSSize`).
    pub fn max_formspec_size(&self) -> Vec2 {
        let scaling = f64::from(self.gui_scaling);
        let fixed = 0.5555 * f64::from(self.density) * 96.0 * scaling;
        // A whole number: the reference divides integers here.
        let share = f64::from(self.size.min_element() / 15) * scaling;
        let unit = share.max(fixed).max(1.0);
        (self.size.as_dvec2() / unit).as_vec2()
    }
}

/// The user's settings, with the defaults of the reference.
#[derive(Clone, Debug)]
pub struct Settings {
    pub movement: MoveSettings,
    pub dig: DigSettings,
    /// Holding still is enough: one press turns the key on, the next one off.
    pub toggle_sneak: bool,
    pub toggle_aux1: bool,
    /// Pressing jump twice toggles flying.
    pub doubletap_jump: bool,

    /// Nodes.
    pub viewing_range: f32,
    /// Degrees, 45 to 160.
    pub fov: f32,
    /// 0 to 7.9.
    pub view_bobbing: f32,
    pub arm_inertia: bool,
    pub smooth_lighting: bool,
    pub light_curve: LightCurveSettings,

    pub enable_remote_media: bool,
    /// Chat messages that may wait for their turn.
    pub max_waiting_chat: usize,
    /// Seconds after which unused blocks are dropped.
    pub unload_timeout: f32,
    /// Blocks to keep, or negative for no limit.
    pub block_limit: i32,

    /// The caller decodes map blocks, for example in a worker: see `GameEvent::EncodedBlock`.
    pub decode_blocks_elsewhere: bool,
    /// The caller builds meshes from `Game::mesh_queue` and reports them with
    /// `Game::mesh_built`, which paces the server. Otherwise the queue stays empty.
    pub build_meshes: bool,
    /// Tell the server that the client is ready as soon as everything has arrived. Otherwise
    /// the caller prepares its textures first and then calls `Game::start`.
    pub start_at_once: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            movement: MoveSettings::default(),
            dig: DigSettings::default(),
            toggle_sneak: false,
            toggle_aux1: false,
            doubletap_jump: false,
            viewing_range: 190.0,
            fov: 72.0,
            view_bobbing: 1.0,
            arm_inertia: true,
            smooth_lighting: true,
            light_curve: LightCurveSettings::default(),
            enable_remote_media: true,
            max_waiting_chat: 20,
            unload_timeout: DEFAULT_UNLOAD_TIMEOUT,
            block_limit: DEFAULT_BLOCK_LIMIT,
            decode_blocks_elsewhere: false,
            build_meshes: false,
            start_at_once: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formspec_size() {
        let mut d = Display::default();
        // 720 / 15 = 48 is less than 0.5555 * 96 = 53.328.
        assert!(d.max_formspec_size().distance(Vec2::new(24.0024, 13.5014)) < 0.001);
        d.size = UVec2::new(1920, 1080);
        // 1080 / 15 = 72.
        assert!(d.max_formspec_size().distance(Vec2::new(26.6667, 15.0)) < 0.001);
        d.size = UVec2::ZERO;
        assert!(d.max_formspec_size().is_finite() && d.aspect().is_finite());
    }
}
