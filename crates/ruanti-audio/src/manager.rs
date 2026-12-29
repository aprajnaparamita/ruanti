//! The reference's `OpenALSoundManager` together with the sound handling of its
//! `Client`.

use std::collections::{BTreeMap, HashMap, HashSet};

use ruanti_proto::{PlaySound, SoundLocation};
use ruanti_types::{BS, SoundSpec, Vec3};

/// Identifies one playing sound between the manager and the backend. Never reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VoiceId(pub u64);

/// Voices beyond this are refused. The reference is limited by OpenAL's source
/// count in the same way, at 256.
pub const MAX_VOICES: usize = 128;

const REMOVE_DEAD_INTERVAL: f32 = 2.0;
const REPORT_INTERVAL: f32 = 2.32;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoiceStart {
    pub looped: bool,
    pub pitch: f32,
    /// As sent by the server; see [`crate::start_offset`].
    pub start_time: f32,
    pub gain: f32,
    /// Nodes, left-handed. `None` for a sound without a position.
    pub position: Option<Vec3>,
}

/// Where the ears are, in Luanti's coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Listener {
    pub position: Vec3,
    /// Unused while the Doppler effect is off, as it is in the reference.
    pub velocity: Vec3,
    pub forward: Vec3,
    pub up: Vec3,
}

impl Default for Listener {
    fn default() -> Self {
        Listener {
            position: Vec3::ZERO,
            velocity: Vec3::ZERO,
            forward: Vec3::Z,
            up: Vec3::Y,
        }
    }
}

/// The volume settings, combined as `sound_volume_control` does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Volume {
    pub volume: f32,
    pub unfocused: f32,
    pub muted: bool,
}

impl Default for Volume {
    fn default() -> Self {
        Volume {
            volume: 0.8,
            unfocused: 0.3,
            muted: false,
        }
    }
}

impl Volume {
    pub fn gain(&self, window_active: bool) -> f32 {
        if self.muted {
            return 0.0;
        }
        let volume = unit(self.volume);
        if window_active {
            volume
        } else {
            unit(volume * self.unfocused)
        }
    }
}

/// Makes the noise. All calls are cheap; decoding may finish later.
pub trait Backend {
    /// A sound file that may be played from now on.
    fn add(&mut self, name: &str, data: Vec<u8>);
    fn start(&mut self, voice: VoiceId, name: &str, start: &VoiceStart);
    /// Stop all voices and drop every file.
    fn clear(&mut self);
    /// The gain or position of a voice changed. Also called after the listener moved.
    fn update(&mut self, voice: VoiceId, gain: f32, position: Option<Vec3>);
    fn stop(&mut self, voice: VoiceId);
    /// Append the voices that ended by themselves or never could start, and the
    /// names of files that turned out to be undecodable. `now` is in seconds.
    fn poll(&mut self, now: f64, ended: &mut Vec<VoiceId>, broken: &mut Vec<String>);
    /// Position and `forward`/`up` in nodes, left-handed.
    fn set_listener(&mut self, listener: &Listener);
    fn set_master_gain(&mut self, gain: f32);
    fn set_paused(&mut self, paused: bool);
}

struct Fade {
    step: f32,
    target: f32,
}

struct Sound {
    gain: f32,
    fade: Option<Fade>,
    position: Option<Vec3>,
    object: Option<u16>,
    server_id: Option<i32>,
    dead: bool,
}

pub struct SoundManager<B> {
    backend: B,
    files: HashSet<String>,
    groups: HashMap<String, Vec<String>>,
    sounds: BTreeMap<VoiceId, Sound>,
    by_server_id: HashMap<i32, VoiceId>,
    /// Server ids of sounds that are gone, not yet reported.
    removed: Vec<i32>,
    next_voice: u64,
    now: f64,
    until_dead_removal: f32,
    since_report: f32,
    paused: bool,
    random: u64,
}

impl<B: Backend> SoundManager<B> {
    pub fn new(backend: B) -> Self {
        SoundManager {
            backend,
            files: HashSet::new(),
            groups: HashMap::new(),
            sounds: BTreeMap::new(),
            by_server_id: HashMap::new(),
            removed: Vec::new(),
            next_voice: 1,
            now: 0.0,
            until_dead_removal: REMOVE_DEAD_INTERVAL,
            since_report: 0.0,
            paused: false,
            random: 0x9E37_79B9_7F4A_7C15,
        }
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    /// Seed for the choice within sound groups.
    pub fn set_seed(&mut self, seed: u64) {
        self.random = seed.max(1);
    }

    /// Take a media file. Returns false if the name is not that of a sound
    /// (`group.ogg` or `group.<digit>.ogg`) or is already loaded.
    pub fn add_file(&mut self, filename: &str, data: Vec<u8>) -> bool {
        let Some(group) = group_name(filename) else {
            return false;
        };
        if !self.files.insert(filename.to_owned()) {
            return false;
        }
        self.backend.add(filename, data);
        self.groups
            .entry(group.to_owned())
            .or_default()
            .push(filename.to_owned());
        true
    }

    /// The files a sound group chooses from.
    pub fn group(&self, name: &str) -> &[String] {
        self.groups.get(name).map_or(&[], Vec::as_slice)
    }

    pub fn playing(&self) -> usize {
        self.sounds.len()
    }

    /// Play a sound of the client's own (footstep, digging, ...), without a position.
    pub fn play(&mut self, spec: &SoundSpec) {
        self.start(spec, None, None, None);
    }

    /// Play a sound of the client's own at `position` (BS space).
    pub fn play_at(&mut self, spec: &SoundSpec, position: Vec3) {
        self.start(spec, Some(to_nodes(position)), None, None);
    }

    /// `TOCLIENT_PLAY_SOUND`. `object_position` is the current position (BS space)
    /// of the object the sound is attached to, if the client knows the object.
    pub fn server_play(&mut self, packet: &PlaySound, object_position: Option<Vec3>) {
        let position = match packet.location {
            SoundLocation::Local => None,
            SoundLocation::Position => Some(to_nodes(packet.position)),
            SoundLocation::Object => Some(to_nodes(object_position.unwrap_or(packet.position))),
        };
        let object = (packet.location == SoundLocation::Object && packet.object != 0)
            .then_some(packet.object);
        let server_id = (!packet.ephemeral).then_some(packet.id);
        self.start(&packet.spec, position, object, server_id);
    }

    /// `TOCLIENT_STOP_SOUND`.
    pub fn server_stop(&mut self, id: i32) {
        let Some(&voice) = self.by_server_id.get(&id) else {
            return;
        };
        if self.sounds.contains_key(&voice) {
            self.backend.stop(voice);
            self.remove(voice);
        }
    }

    /// `TOCLIENT_FADE_SOUND`: move the gain to `target` by `step` per second.
    pub fn server_fade(&mut self, id: i32, step: f32, target: f32) {
        if let Some(sound) = self
            .by_server_id
            .get(&id)
            .and_then(|v| self.sounds.get_mut(v))
        {
            fade(sound, step, target);
        }
    }

    /// Position and velocity are in BS space (per second), directions are unit
    /// vectors, all left-handed.
    pub fn set_listener(&mut self, listener: Listener) {
        let listener = Listener {
            position: to_nodes(listener.position),
            velocity: to_nodes(listener.velocity),
            forward: finite(listener.forward, Vec3::Z),
            up: finite(listener.up, Vec3::Y),
        };
        self.backend.set_listener(&listener);
    }

    /// The overall gain; see [`Volume::gain`].
    pub fn set_volume(&mut self, gain: f32) {
        self.backend.set_master_gain(unit(gain));
    }

    pub fn set_paused(&mut self, paused: bool) {
        if paused != self.paused {
            self.paused = paused;
            self.backend.set_paused(paused);
        }
    }

    /// Stop everything and forget the loaded files, for leaving a server.
    pub fn clear(&mut self) {
        self.backend.clear();
        self.sounds.clear();
        self.by_server_id.clear();
        self.removed.clear();
        self.files.clear();
        self.groups.clear();
    }

    /// Call once per frame. `object_position` gives the position of an active
    /// object in BS space. A returned list is to be sent to the server as
    /// `TOSERVER_REMOVED_SOUNDS`.
    pub fn step(
        &mut self,
        dtime: f32,
        object_position: impl Fn(u16) -> Option<Vec3>,
    ) -> Option<Vec<i32>> {
        if self.paused {
            return None;
        }
        let dtime = dtime.max(0.0);
        self.now += f64::from(dtime);

        let (mut ended, mut broken) = (Vec::new(), Vec::new());
        self.backend.poll(self.now, &mut ended, &mut broken);
        for voice in ended {
            if let Some(sound) = self.sounds.get_mut(&voice) {
                sound.dead = true;
            }
        }
        for name in broken {
            for members in self.groups.values_mut() {
                members.retain(|m| *m != name);
            }
        }

        self.until_dead_removal -= dtime;
        if self.until_dead_removal <= 0.0 {
            self.until_dead_removal = REMOVE_DEAD_INTERVAL;
            let dead: Vec<VoiceId> = self
                .sounds
                .iter()
                .filter(|(_, s)| s.dead)
                .map(|(&v, _)| v)
                .collect();
            for voice in dead {
                self.backend.stop(voice);
                self.remove(voice);
            }
        }

        for (&voice, sound) in &mut self.sounds {
            if sound.dead {
                continue;
            }
            if let Some(p) = sound.object.and_then(&object_position) {
                sound.position = Some(to_nodes(p));
            }
            if let Some(f) = &sound.fade {
                let next = sound.gain + f.step * dtime;
                let next = if f.step < 0.0 {
                    next.max(f.target)
                } else {
                    next.min(f.target)
                };
                if next <= 0.0 {
                    sound.fade = None;
                    sound.dead = true;
                    self.backend.stop(voice);
                    continue;
                }
                sound.gain = next;
                if next == f.target {
                    sound.fade = None;
                }
            }
            self.backend.update(voice, sound.gain, sound.position);
        }

        self.since_report += dtime;
        if self.since_report < REPORT_INTERVAL {
            return None;
        }
        self.since_report = 0.0;
        (!self.removed.is_empty()).then(|| std::mem::take(&mut self.removed))
    }

    fn start(
        &mut self,
        spec: &SoundSpec,
        position: Option<Vec3>,
        object: Option<u16>,
        server_id: Option<i32>,
    ) {
        let voice = VoiceId(self.next_voice);
        self.next_voice += 1;
        let name = if self.sounds.len() < MAX_VOICES {
            self.choose(&spec.name)
        } else {
            log::warn!("too many sounds, not playing {:?}", spec.name);
            None
        };
        let Some(name) = name else {
            // The server still wants to hear that the sound is over.
            self.removed.extend(server_id);
            return;
        };
        let target = spec.gain.max(0.0);
        let mut sound = Sound {
            gain: target,
            fade: None,
            position,
            object,
            server_id,
            dead: false,
        };
        if spec.fade > 0.0 {
            sound.gain = 0.0;
            fade(&mut sound, spec.fade, target);
        }
        let pitch = if spec.pitch > 0.0 && spec.pitch.is_finite() {
            spec.pitch
        } else {
            1.0
        };
        self.backend.start(
            voice,
            &name,
            &VoiceStart {
                looped: spec.looped,
                pitch,
                start_time: spec.start_time,
                gain: sound.gain,
                position,
            },
        );
        if let Some(id) = server_id {
            self.by_server_id.insert(id, voice);
        }
        self.sounds.insert(voice, sound);
    }

    fn remove(&mut self, voice: VoiceId) {
        if let Some(id) = self.sounds.remove(&voice).and_then(|s| s.server_id) {
            self.by_server_id.remove(&id);
            self.removed.push(id);
        }
    }

    fn choose(&mut self, group: &str) -> Option<String> {
        let members = self.groups.get(group).filter(|m| !m.is_empty())?;
        // xorshift64
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        Some(members[(self.random % members.len() as u64) as usize].clone())
    }
}

fn fade(sound: &mut Sound, step: f32, target: f32) {
    if step == 0.0 || step.is_nan() {
        return;
    }
    let target = target.max(0.0);
    let step = if target - sound.gain > 0.0 {
        step.abs()
    } else {
        -step.abs()
    };
    sound.fade = Some(Fade { step, target });
}

/// "name[.digit].ogg" is in group "name".
fn group_name(filename: &str) -> Option<&str> {
    let stem = filename.strip_suffix(".ogg")?;
    let stem = match stem.as_bytes() {
        [.., b'.', d] if d.is_ascii_digit() => &stem[..stem.len() - 2],
        _ => stem,
    };
    (!stem.is_empty()).then_some(stem)
}

/// Into 0 to 1; a NaN is 0.
fn unit(v: f32) -> f32 {
    if v > 0.0 { v.min(1.0) } else { 0.0 }
}

fn finite(v: Vec3, otherwise: Vec3) -> Vec3 {
    if v.is_finite() { v } else { otherwise }
}

fn to_nodes(position: Vec3) -> Vec3 {
    finite(position / BS, Vec3::ZERO)
}
