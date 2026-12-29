//! The player's own sounds, the swing of the hand and the walking bob that times
//! footsteps.

use crate::math::length;
use crate::player::Player;
use ruanti_types::{BS, SoundSpec};

fn sound(name: &str, gain: f32) -> SoundSpec {
    SoundSpec { name: name.into(), gain, ..Default::default() }
}

/// Chooses the player's own sounds. All methods return what to play now, if anything.
#[derive(Clone, Debug, Default)]
pub struct SoundMaker {
    /// Played when the left swing hits: the node's dig sound and the item's use sound.
    pub dig: SoundSpec,
    pub item_use: SoundSpec,
    /// Played when the right swing hits.
    pub place: SoundSpec,
    footstep: SoundSpec,
    makes_footsteps: bool,
    step_timer: f32,
    jump_timer: f32,
}

impl SoundMaker {
    /// Once per frame. `footstep` belongs to the node at `Player::footstep_node`;
    /// `makes_footsteps` comes from the player's object properties.
    pub fn update(&mut self, dtime: f32, makes_footsteps: bool, footstep: SoundSpec) {
        self.makes_footsteps = makes_footsteps;
        if makes_footsteps {
            self.step_timer -= dtime;
            self.jump_timer -= dtime;
        }
        self.footstep = footstep;
    }

    /// On a step of the walking bob and on `PlayerEvent::RegainedGround`.
    pub fn footstep(&mut self) -> Option<SoundSpec> {
        if self.step_timer > 0.0 || self.footstep.name.is_empty() {
            return None;
        }
        self.step_timer = 0.03;
        self.makes_footsteps.then(|| self.footstep.clone())
    }

    /// On `PlayerEvent::Jumped`.
    pub fn jump(&mut self) -> Option<SoundSpec> {
        if self.jump_timer > 0.0 {
            return None;
        }
        self.jump_timer = 0.2;
        Some(sound("player_jump", 0.5))
    }

    /// When the hand reaches its target.
    pub fn swing(&self, hand: Swing) -> Vec<SoundSpec> {
        let list: &[&SoundSpec] = match hand {
            Swing::Dig => &[&self.dig, &self.item_use],
            Swing::Place => &[&self.place],
        };
        list.iter().filter(|s| !s.name.is_empty()).map(|s| (*s).clone()).collect()
    }
}

/// On any damage to the player.
pub fn damage_sound() -> SoundSpec {
    sound("player_damage", 0.5)
}

/// In addition, on damage from falling.
pub fn falling_damage_sound() -> SoundSpec {
    sound("player_falling_damage", 0.5)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Swing {
    Dig,
    Place,
}

/// The swing of the wielded item.
#[derive(Clone, Copy, Debug, Default)]
pub struct SwingAnimation {
    pub active: Option<Swing>,
    /// 0 to 1.
    pub progress: f32,
}

impl SwingAnimation {
    /// Placing restarts the swing so that it matches its sound; digging lets it finish.
    pub fn start(&mut self, swing: Swing) {
        if swing == Swing::Place {
            *self = SwingAnimation { active: Some(swing), progress: 0.0 };
        } else if self.active.is_none() {
            self.active = Some(swing);
        }
    }

    /// Returns the swing at the moment it hits, for its sound.
    pub fn step(&mut self, dtime: f32) -> Option<Swing> {
        const HIT: f32 = 0.15;
        let swing = self.active?;
        let before = self.progress;
        self.progress += dtime * 3.5;
        if self.progress >= 1.0 {
            *self = SwingAnimation::default();
        }
        (before < HIT && self.progress >= HIT).then_some(swing)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Bob {
    #[default]
    Still,
    Moving,
    /// Running to the nearest rest position.
    Stopping,
}

/// The bob of the camera while walking, swimming or climbing. It also times footsteps.
#[derive(Clone, Copy, Debug, Default)]
pub struct ViewBobbing {
    /// 0 to 1; both feet step once in that time.
    pub phase: f32,
    state: Bob,
    speed: f32,
}

impl ViewBobbing {
    /// Follow the player's movement. `flying` means free movement is on and allowed.
    pub fn follow(&mut self, player: &Player, flying: bool) {
        let v = player.speed;
        let horizontal = v.x.hypot(v.z) > BS;
        let walking = horizontal && player.touching_ground;
        let swimming = (horizontal || player.swimming_vertical) && player.in_liquid;
        let climbing = v.y.abs() > BS && player.is_climbing;
        if (walking || swimming || climbing) && !flying {
            self.state = Bob::Moving;
            self.speed = length(v).min(70.0);
        } else if self.state == Bob::Moving {
            self.state = Bob::Stopping;
            self.speed = 60.0;
        }
    }

    /// Returns whether a foot touches the ground.
    pub fn step(&mut self, dtime: f32) -> bool {
        let offset = ((dtime * self.speed) as f64 * 0.030) as f32;
        let was = self.phase;
        match self.state {
            Bob::Still => false,
            Bob::Moving => {
                self.phase = (was + offset).fract();
                was == 0.0
                    || (was < 0.5 && self.phase >= 0.5)
                    || (was > 0.5 && self.phase <= 0.5)
            }
            Bob::Stopping => {
                self.phase = if was < 0.25 {
                    was - offset
                } else if was > 0.75 {
                    was + offset
                } else if was < 0.5 {
                    (was + offset).min(0.5)
                } else {
                    (was - offset).max(0.5)
                };
                if self.phase <= 0.0 || self.phase >= 1.0 || (self.phase - 0.5).abs() < 0.01 {
                    *self = ViewBobbing::default();
                }
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    #[test]
    fn walking_steps_twice_per_bob() {
        let mut player = Player::default();
        player.speed = Vec3::new(40.0, 0.0, 0.0);
        player.touching_ground = true;
        let mut bob = ViewBobbing::default();
        // 40 * 0.03 = 1.2 bobs per second: one step at the start and one at every half.
        let mut steps = 0;
        for _ in 0..1000 {
            bob.follow(&player, false);
            steps += bob.step(0.01) as u32;
        }
        assert!((24..=25).contains(&steps), "{steps}");
        player.speed = Vec3::ZERO;
        for _ in 0..100 {
            bob.follow(&player, false);
            assert!(!bob.step(0.01));
        }
        assert_eq!(bob.phase, 0.0);
    }

    #[test]
    fn swing_hits_once() {
        let mut swing = SwingAnimation::default();
        swing.start(Swing::Dig);
        let mut hits = 0;
        for _ in 0..40 {
            hits += swing.step(0.01).is_some() as u32;
        }
        assert_eq!((hits, swing.active), (1, None));
    }

    #[test]
    fn sounds_are_limited() {
        let mut s = SoundMaker::default();
        s.update(0.1, true, sound("grass", 1.0));
        assert_eq!(s.footstep().unwrap().name, "grass");
        assert_eq!(s.footstep(), None);
        assert!(s.jump().is_some() && s.jump().is_none());
        s.update(0.1, false, sound("grass", 1.0));
        // Timers stand still for silent players.
        assert_eq!(s.footstep(), None);
        assert!(s.swing(Swing::Dig).is_empty());
    }
}
