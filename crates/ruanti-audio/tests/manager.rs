use std::collections::HashMap;

use ruanti_audio::*;
use ruanti_proto::{PlaySound, SoundLocation};
use ruanti_types::{SoundSpec, Vec3};

#[derive(Default)]
struct Fake {
    voices: HashMap<VoiceId, (String, VoiceStart, f32, Option<Vec3>)>,
    started: Vec<(VoiceId, String, VoiceStart)>,
    stopped: Vec<VoiceId>,
    end_next: Vec<VoiceId>,
    broken_next: Vec<String>,
    listener: Listener,
    master: f32,
}

impl Backend for Fake {
    fn add(&mut self, _: &str, _: Vec<u8>) {}
    fn start(&mut self, v: VoiceId, name: &str, s: &VoiceStart) {
        self.started.push((v, name.into(), *s));
        self.voices.insert(v, (name.into(), *s, s.gain, s.position));
    }
    fn update(&mut self, v: VoiceId, gain: f32, position: Option<Vec3>) {
        if let Some(e) = self.voices.get_mut(&v) {
            (e.2, e.3) = (gain, position);
        }
    }
    fn stop(&mut self, v: VoiceId) {
        self.voices.remove(&v);
        self.stopped.push(v);
    }
    fn poll(&mut self, _: f64, ended: &mut Vec<VoiceId>, broken: &mut Vec<String>) {
        ended.append(&mut self.end_next);
        broken.append(&mut self.broken_next);
    }
    fn clear(&mut self) {
        self.voices.clear();
    }
    fn set_listener(&mut self, l: &Listener) {
        self.listener = *l;
    }
    fn set_master_gain(&mut self, g: f32) {
        self.master = g;
    }
    fn set_paused(&mut self, _: bool) {}
}

fn manager() -> SoundManager<Fake> {
    let mut m = SoundManager::new(Fake::default());
    assert!(m.add_file("a.ogg", vec![]));
    m
}

fn spec(name: &str) -> SoundSpec {
    SoundSpec {
        name: name.into(),
        ..Default::default()
    }
}

fn packet(id: i32, location: SoundLocation) -> PlaySound {
    PlaySound {
        id,
        spec: spec("a"),
        location,
        position: Vec3::new(10.0, 20.0, 30.0),
        object: 0,
        ephemeral: false,
    }
}

const NO_OBJECTS: fn(u16) -> Option<Vec3> = |_| None;

/// Step in quarter seconds and collect what would be sent to the server.
fn run(m: &mut SoundManager<Fake>, seconds: f32) -> Vec<i32> {
    let mut sent = Vec::new();
    for _ in 0..(seconds * 4.0) as u32 {
        sent.extend(m.step(0.25, NO_OBJECTS).unwrap_or_default());
    }
    sent
}

fn only_gain(m: &SoundManager<Fake>) -> f32 {
    assert_eq!(m.backend().voices.len(), 1);
    m.backend().voices.values().next().unwrap().2
}

#[test]
fn groups_follow_the_file_names() {
    let mut m = SoundManager::new(Fake::default());
    for name in ["s.ogg", "s.0.ogg", "s.9.ogg", "s.10.ogg", "s_2.ogg"] {
        assert!(m.add_file(name, vec![]), "{name}");
    }
    assert!(!m.add_file("s.ogg", vec![]), "no file twice");
    assert!(!m.add_file("s.png", vec![]));
    assert!(!m.add_file(".ogg", vec![]));
    assert_eq!(m.group("s"), ["s.ogg", "s.0.ogg", "s.9.ogg"]);
    assert_eq!(m.group("s.10"), ["s.10.ogg"]);
    for _ in 0..100 {
        m.play(&spec("s"));
    }
    let chosen: std::collections::HashSet<_> =
        m.backend().started.iter().map(|s| s.1.clone()).collect();
    assert_eq!(chosen.len(), 3, "all members get picked");
}

#[test]
fn positions_are_converted_to_nodes_and_follow_objects() {
    let mut m = manager();
    let mut p = packet(1, SoundLocation::Object);
    p.object = 7;
    m.server_play(&p, None);
    assert_eq!(
        m.backend().started[0].2.position,
        Some(Vec3::new(1.0, 2.0, 3.0))
    );
    m.step(0.1, |id| (id == 7).then_some(Vec3::new(50.0, 0.0, -10.0)));
    let now = m.backend().voices.values().next().unwrap().3;
    assert_eq!(now, Some(Vec3::new(5.0, 0.0, -1.0)));
    // The object vanishing leaves the sound where it was.
    m.step(0.1, NO_OBJECTS);
    assert_eq!(m.backend().voices.values().next().unwrap().3, now);

    m.server_play(&packet(2, SoundLocation::Local), None);
    assert_eq!(m.backend().started[1].2.position, None);

    m.set_listener(Listener {
        position: Vec3::new(100.0, 0.0, f32::NAN),
        ..Default::default()
    });
    assert_eq!(m.backend().listener.position, Vec3::ZERO);
}

#[test]
fn finished_sounds_are_reported_like_the_reference() {
    let mut m = manager();
    m.server_play(&packet(5, SoundLocation::Local), None);
    let mut ephemeral = packet(6, SoundLocation::Local);
    ephemeral.ephemeral = true;
    m.server_play(&ephemeral, None);
    let ids: Vec<VoiceId> = m.backend().started.iter().map(|s| s.0).collect();
    m.backend_mut().end_next = ids;
    // Dead sounds are collected at 2 s and reported at 2.32 s.
    assert_eq!(run(&mut m, 2.25), Vec::<i32>::new());
    assert_eq!(run(&mut m, 0.25), [5]);
    assert_eq!(m.playing(), 0);
    assert_eq!(run(&mut m, 10.0), Vec::<i32>::new());
}

#[test]
fn stop_and_unplayable_sounds_are_reported() {
    let mut m = manager();
    m.server_play(&packet(1, SoundLocation::Local), None);
    let mut unknown = packet(2, SoundLocation::Local);
    unknown.spec = spec("nope");
    m.server_play(&unknown, None);
    let mut empty = packet(3, SoundLocation::Local);
    empty.spec = spec("");
    m.server_play(&empty, None);
    m.server_stop(1);
    m.server_stop(99);
    assert!(m.backend().voices.is_empty());
    assert_eq!(run(&mut m, 2.5), [2, 3, 1]);
}

#[test]
fn a_broken_file_leaves_its_group() {
    let mut m = manager();
    m.server_play(&packet(1, SoundLocation::Local), None);
    let v = m.backend().started[0].0;
    m.backend_mut().end_next = vec![v];
    m.backend_mut().broken_next = vec!["a.ogg".into()];
    m.step(0.1, NO_OBJECTS);
    assert!(m.group("a").is_empty());
}

#[test]
fn fades() {
    let mut m = manager();
    let mut p = packet(1, SoundLocation::Local);
    p.spec.gain = 1.0;
    p.spec.fade = 0.5;
    m.server_play(&p, None);
    assert_eq!(only_gain(&m), 0.0);
    run(&mut m, 1.0);
    assert_eq!(only_gain(&m), 0.5);
    run(&mut m, 2.0);
    assert_eq!(only_gain(&m), 1.0);

    // The sign of the step is taken from the direction to the target.
    m.server_fade(1, 1.0, 0.25);
    run(&mut m, 0.5);
    assert_eq!(only_gain(&m), 0.5);
    run(&mut m, 1.0);
    assert_eq!(only_gain(&m), 0.25);
    m.server_fade(1, 0.0, 1.0);
    run(&mut m, 1.0);
    assert_eq!(only_gain(&m), 0.25, "a zero step is ignored");

    m.server_fade(1, -0.25, -3.0);
    let mut sent = run(&mut m, 1.0);
    assert!(m.backend().voices.is_empty(), "silent means stopped");
    sent.extend(run(&mut m, 4.0));
    assert_eq!(sent, [1]);
}

#[test]
fn voices_are_capped_and_bad_numbers_tamed() {
    let mut m = manager();
    let mut s = spec("a");
    s.pitch = -1.0;
    s.gain = -2.0;
    m.play(&s);
    assert_eq!(m.backend().started[0].2.pitch, 1.0);
    assert_eq!(m.backend().started[0].2.gain, 0.0);
    for _ in 0..MAX_VOICES + 10 {
        m.play(&spec("a"));
    }
    assert_eq!(m.playing(), MAX_VOICES);
    m.server_play(&packet(4, SoundLocation::Local), None);
    assert_eq!(run(&mut m, 2.5), [4]);
    m.clear();
    assert_eq!(m.playing(), 0);
    assert!(m.group("a").is_empty());
}

#[test]
fn volume_and_pause() {
    let mut v = Volume::default();
    assert_eq!(v.gain(true), 0.8);
    assert_eq!(v.gain(false), 0.8 * 0.3);
    v.volume = 7.0;
    assert_eq!(v.gain(true), 1.0);
    v.muted = true;
    assert_eq!(v.gain(true), 0.0);

    let mut m = manager();
    let mut p = packet(1, SoundLocation::Local);
    p.spec.fade = 1.0;
    m.server_play(&p, None);
    m.set_paused(true);
    run(&mut m, 3.0);
    assert_eq!(only_gain(&m), 0.0);
    m.set_paused(false);
    run(&mut m, 0.5);
    assert_eq!(only_gain(&m), 0.5);
}

#[test]
fn footsteps_are_rate_limited() {
    let mut m = manager();
    for name in ["player_jump.ogg", "default_dig_cracky.ogg"] {
        m.add_file(name, vec![]);
    }
    let mut maker = SoundMaker::new();
    maker.update(0.1, true, &spec("a"));
    maker.step(&mut m);
    maker.step(&mut m);
    assert_eq!(m.playing(), 1);
    maker.update(0.05, true, &spec("a"));
    maker.step(&mut m);
    assert_eq!(m.playing(), 2);
    maker.jump(&mut m);
    maker.jump(&mut m);
    assert_eq!(m.playing(), 3);
    assert_eq!(m.backend().started[2].2.gain, 0.5);
    maker.update(0.05, false, &spec("a"));
    maker.step(&mut m);
    assert_eq!(m.playing(), 3, "an object may make no footstep sound");

    let dig = dig_punch_sound(&spec("__group"), "cracky");
    assert_eq!((dig.name.as_str(), dig.gain), ("default_dig_cracky", 0.5));
    assert!(dig_punch_sound(&spec("__group"), "").name.is_empty());
    assert_eq!(dig_punch_sound(&spec("x"), "cracky"), spec("x"));
}
