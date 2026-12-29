//! Which minimap the player has chosen.
use ruanti_proto::MinimapMode;
use ruanti_types::hud_flags;

/// Values of [`MinimapMode::kind`].
pub mod kind {
    pub const OFF: u16 = 0;
    pub const SURFACE: u16 = 1;
    pub const RADAR: u16 = 2;
    pub const TEXTURE: u16 = 3;
}

#[derive(Clone, Debug, PartialEq)]
pub struct Minimap {
    pub modes: Vec<MinimapMode>,
    /// Index into `modes`.
    pub selected: usize,
    pub round: bool,
}

fn mode(kind: u16, size: u16) -> MinimapMode {
    named(MinimapMode { kind, label: String::new(), size, texture: String::new(), scale: 1 })
}

/// Gives a mode without a label the standard one.
fn named(mut mode: MinimapMode) -> MinimapMode {
    if mode.label.is_empty() {
        let zoom = |full: u16| full.checked_div(mode.size).unwrap_or(0);
        mode.label = match mode.kind {
            kind::OFF => "Minimap hidden".into(),
            kind::SURFACE => format!("Minimap in surface mode, Zoom x{}", zoom(256)),
            kind::RADAR => format!("Minimap in radar mode, Zoom x{}", zoom(512)),
            kind::TEXTURE => "Minimap in texture mode".into(),
            _ => String::new(),
        };
    }
    mode
}

impl Default for Minimap {
    fn default() -> Self {
        let modes = [(0, 0), (1, 256), (1, 128), (1, 64), (2, 512), (2, 256), (2, 128)];
        let modes = modes.map(|(kind, size)| mode(kind, size)).into();
        Minimap { modes, selected: 0, round: true }
    }
}

impl Minimap {
    /// The mode in use; `None` means the map is hidden.
    pub fn current(&self) -> Option<&MinimapMode> {
        self.modes.get(self.selected).filter(|m| m.kind != kind::OFF)
    }

    pub(crate) fn set_modes(&mut self, modes: Vec<MinimapMode>, selected: u16) {
        let usable = |m: &MinimapMode| m.kind != kind::TEXTURE || !m.texture.is_empty();
        self.modes = modes.into_iter().filter(usable).map(named).collect();
        for m in &mut self.modes {
            m.scale = m.scale.max(1);
        }
        self.selected = usize::from(selected);
        if self.selected >= self.modes.len() {
            self.selected = 0;
        }
    }

    /// Switch to the next mode the HUD flags allow.
    pub(crate) fn next(&mut self, flags: u32) {
        if self.modes.is_empty() {
            return;
        }
        self.selected = (self.selected + 1) % self.modes.len();
        self.leave_radar(flags);
    }

    /// Leave a radar mode when the server does not allow radar.
    pub(crate) fn leave_radar(&mut self, flags: u32) {
        if flags & hud_flags::MINIMAP_RADAR == 0 {
            while self.selected > 0 && self.modes[self.selected].kind == kind::RADAR {
                self.selected = (self.selected + 1) % self.modes.len();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycling() {
        let mut m = Minimap::default();
        assert!(m.current().is_none());
        m.next(0);
        assert_eq!(m.current().unwrap().label, "Minimap in surface mode, Zoom x1");
        m.next(0);
        m.next(0);
        assert_eq!(m.current().unwrap().label, "Minimap in surface mode, Zoom x4");
        // Radar is not allowed: past it, back to hidden.
        m.next(0);
        assert_eq!(m.selected, 0);
        (0..4).for_each(|_| m.next(hud_flags::MINIMAP_RADAR));
        assert_eq!(m.current().unwrap().label, "Minimap in radar mode, Zoom x1");
        m.leave_radar(0);
        assert_eq!(m.selected, 0);
    }

    #[test]
    fn modes_from_the_server() {
        let mut m = Minimap::default();
        m.set_modes(vec![mode(0, 0), mode(3, 10), mode(1, 128)], 1);
        assert_eq!(m.modes.len(), 2);
        assert_eq!(m.current().unwrap().size, 128);
        m.set_modes(vec![], 4);
        m.next(0);
        assert!(m.current().is_none());
    }
}
