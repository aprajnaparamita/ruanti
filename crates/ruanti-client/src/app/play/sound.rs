//! Sound: what the game's events ask for, heard from where the camera is.
use ruanti_audio::{Listener, SoundManager, Volume, WebAudio};
use ruanti_game::{Game, GameEvent, MediaKind};

/// Silent if the browser has no audio.
pub struct Sound {
    manager: Option<SoundManager<WebAudio>>,
    pub volume: Volume,
    /// What was told to the manager last.
    gain: f32,
}

impl Default for Sound {
    fn default() -> Self {
        let manager = match WebAudio::new() {
            Ok(output) => {
                let mut manager = SoundManager::new(output);
                manager.set_seed(js_sys::Date::now().to_bits());
                Some(manager)
            }
            Err(e) => {
                log::warn!("there will be no sound: {e:?}");
                None
            }
        };
        Sound { manager, volume: Volume::default(), gain: -1.0 }
    }
}

impl Sound {
    /// Plays what the events from `first` on ask for, and takes those out of the list. Other
    /// events stay for the frame. `is_active`: the player is looking at the game.
    pub fn step(
        &mut self,
        dtime: f32,
        is_active: bool,
        events: &mut Vec<GameEvent>,
        first: usize,
        game: &mut Game,
    ) {
        let Some(manager) = &mut self.manager else {
            // The server waits to hear that its sounds have ended.
            let ended = events[first..].iter().filter_map(|e| match e {
                GameEvent::PlaySound(sound) if !sound.ephemeral => Some(sound.id),
                _ => None,
            });
            let ended = ended.collect();
            game.sounds_removed(ended);
            return;
        };
        let gain = self.volume.gain(is_active);
        if gain != self.gain {
            self.gain = gain;
            manager.set_volume(gain);
        }
        manager.set_listener(Listener {
            position: game.view.position,
            velocity: game.listener_velocity(),
            forward: game.view.direction,
            up: game.view.up,
        });
        let objects = &game.objects;
        let place = |id: u16| objects.get(id).map(|o| o.position());
        let mut at = 0;
        events.retain_mut(|event| {
            at += 1;
            if at <= first {
                return true;
            }
            match event {
                GameEvent::Media(item) if item.kind == MediaKind::Sound => {
                    manager.add_file(&item.name, std::mem::take(&mut item.data));
                }
                GameEvent::PlaySound(sound) => manager.server_play(sound, place(sound.object)),
                GameEvent::StopSound(id) => manager.server_stop(*id),
                GameEvent::FadeSound { id, step, gain } => manager.server_fade(*id, *step, *gain),
                GameEvent::LocalSound { sound, position: None } => manager.play(sound),
                GameEvent::LocalSound { sound, position: Some(at) } => manager.play_at(sound, *at),
                _ => return true,
            }
            false
        });
        if let Some(ended) = manager.step(dtime, place) {
            game.sounds_removed(ended);
        }
    }

    /// Stops everything for good.
    pub fn end(&mut self) {
        if let Some(mut manager) = self.manager.take() {
            manager.clear();
        }
    }

    /// Plays a sound of the menus.
    pub fn click(&mut self, sound: &ruanti_types::SoundSpec) {
        if let Some(manager) = &mut self.manager {
            manager.play(sound);
        }
    }

    /// Sounds that are being played, and those among them that can be heard.
    pub fn counts(&self) -> (usize, usize) {
        self.manager.as_ref().map_or((0, 0), |m| (m.playing(), m.backend().sounding()))
    }
}
