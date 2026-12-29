//! The reference's `SoundMaker`: which of the client's own sounds to play.

use ruanti_types::SoundSpec;

use crate::{Backend, SoundManager};

fn named(name: &str) -> SoundSpec {
    SoundSpec {
        name: name.into(),
        gain: 0.5,
        ..Default::default()
    }
}

/// The sound of punching a node while digging it. `sound_dig` is the node's
/// definition; `main_group` is the digging group that applies, possibly empty.
pub fn dig_punch_sound(sound_dig: &SoundSpec, main_group: &str) -> SoundSpec {
    if sound_dig.name != "__group" {
        sound_dig.clone()
    } else if main_group.is_empty() {
        SoundSpec::default()
    } else {
        named(&format!("default_dig_{main_group}"))
    }
}

/// Footsteps, jumps, punches and damage. Digging a node out and using an item
/// are plain [`SoundManager::play`] calls with the definition's sound.
#[derive(Default)]
pub struct SoundMaker {
    step_timer: f32,
    jump_timer: f32,
    makes_footstep_sound: bool,
    footstep: SoundSpec,
}

impl SoundMaker {
    pub fn new() -> Self {
        SoundMaker {
            makes_footstep_sound: true,
            ..Default::default()
        }
    }

    /// Call once per frame with the sound of the node being walked on.
    pub fn update(&mut self, dtime: f32, makes_footstep_sound: bool, footstep: &SoundSpec) {
        self.makes_footstep_sound = makes_footstep_sound;
        if makes_footstep_sound {
            self.step_timer -= dtime;
            self.jump_timer -= dtime;
        }
        self.footstep.clone_from(footstep);
    }

    /// A view bobbing step, or landing on the ground.
    pub fn step<B: Backend>(&mut self, sounds: &mut SoundManager<B>) {
        if self.step_timer <= 0.0 && !self.footstep.name.is_empty() {
            self.step_timer = 0.03;
            if self.makes_footstep_sound {
                sounds.play(&self.footstep);
            }
        }
    }

    pub fn jump<B: Backend>(&mut self, sounds: &mut SoundManager<B>) {
        if self.jump_timer <= 0.0 {
            self.jump_timer = 0.2;
            sounds.play(&named("player_jump"));
        }
    }

    pub fn damage<B: Backend>(&mut self, sounds: &mut SoundManager<B>) {
        sounds.play(&named("player_damage"));
    }

    pub fn falling_damage<B: Backend>(&mut self, sounds: &mut SoundManager<B>) {
        sounds.play(&named("player_falling_damage"));
    }
}
