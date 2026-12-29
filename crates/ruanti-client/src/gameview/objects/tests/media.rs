//! The models and packets of a real game. The files are not part of the source code; without
//! them there is nothing to test here.
use super::motion::check_skinning;
use super::*;
use crate::recording::{Bundle, MediaKind as BundleKind};
use ruanti_game::{Input, Phase};
use ruanti_proto::Reader;
use ruanti_sim::animation::{Animation, Track};
use std::time::{Duration, Instant};

const BUNDLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.run/demo-mcl/mcl.bundle");

fn read_bundle() -> Option<Vec<u8>> {
    let bytes = std::fs::read(BUNDLE).ok();
    if bytes.is_none() {
        eprintln!("skipped, there is no {BUNDLE}");
    }
    bytes
}

impl World {
    /// An empty world with the media of a game.
    fn with_media(bundle: &Bundle) -> Self {
        let mut world = World::new();
        bundle.fill_textures(&mut world.source);
        world.files = models(bundle).map(|(name, data)| (name.into(), data.into())).collect();
        world
    }
}

fn models<'a>(bundle: &'a Bundle) -> impl Iterator<Item = (&'a str, &'a [u8])> {
    let files = bundle.media.iter().map(|(name, data)| (*name, *data));
    files.filter(|(name, _)| BundleKind::of(name) == Some(BundleKind::Model))
}

#[test]
fn every_model_is_drawn_where_it_belongs() {
    let Some(bytes) = read_bundle() else { return };
    let bundle = Bundle::parse(&bytes).unwrap();
    let mut world = World::with_media(&bundle);
    let mut count = 0;
    for (name, data) in models(&bundle) {
        let Ok(model) = ruanti_model::Model::load(name, data) else {
            panic!("{name} cannot be read");
        };
        let end = model.animations.first().map_or(0.0, |a| a.end_frame);
        let properties =
            ObjectProperties { mesh: name.into(), ..looks(ObjectVisual::Mesh, &[RED]) };
        world.add(1, Vec3::Z * 10.0, properties);
        let animation = Animation::new(Vec2::new(0.0, end), end, None);
        world.object(1).set_animation(Track::Number(0), animation);
        world.draw();
        for _ in 0..4 {
            world.step(0.23);
            let frame = world.draw();
            assert!(!frame.draws.is_empty(), "{name}");
            // Shares are kept in steps of 1/255, which shows where joints are far apart.
            let radius = world.view.looks[&1].radius(world.game.objects.get(1).unwrap(), 1.0);
            let radius = radius.unwrap();
            check_skinning(&world, &frame, 1, 1e-2 + radius / 100.0);
            for corner in frame.draws.iter().flat_map(|draw| world.corners(&frame, draw)) {
                let distance = corner.distance(Vec3::Z * 100.0);
                assert!(distance <= radius * 1.001, "{name}: {distance} is over {radius}");
            }
        }
        world.game.objects.remove(1);
        count += 1;
    }
    eprintln!("{count} models");
    assert!(count > 50);
}

/// Feeds a recorded session to the game, lets it go on for a while and looks at everything.
#[test]
fn a_recorded_session_can_be_watched() {
    let Some(bytes) = read_bundle() else { return };
    let bundle = Bundle::parse(&bytes).unwrap();
    let mut world = World::with_media(&bundle);
    let r = &mut Reader::new(bundle.recording);
    let protocol_version: u16 = r.get().unwrap();
    let serialization_version: u8 = r.get().unwrap();
    let login = Login { protocol_version, serialization_version, send_interval: 0.09 };
    world.game = Game::new(ME, login, Settings::default(), Display::default());
    world.game.set_bones(world.view.bones());
    while let (Ok(command), Ok(payload)) = (r.get(), r.bytes32()) {
        world.game.packet(command, payload);
    }
    // The media are there already, but the game would wait for them.
    world.game.phase = Phase::Playing;
    world.visuals = NodeVisuals::build(
        &world.game.nodes,
        &TextureSettings::default(),
        &mut world.node_textures.provider(&mut world.source),
        &(),
    );

    let ids: Vec<ObjectId> = world.game.objects.iter().map(|object| object.id).collect();
    let mut seen = HashMap::<ObjectVisual, usize>::new();
    for (round, id) in ids.iter().cycle().take(4 * ids.len()).enumerate() {
        let now = Duration::from_millis(50) * round as u32;
        for event in &world.game.frame(now, 0.05, &Input::default()).events {
            world.view.event(event, &world.game);
        }
        world.time += 0.05;
        let Some(object) = world.game.objects.get(*id) else { continue };
        let (visual, is_visible) = (object.properties.visual, object.is_visible());
        let place = object.position() / BS;
        world.camera = camera(place + Vec3::new(2.0, 1.5, -3.0), Vec3::new(-2.0, -1.0, 3.0));
        let frame = world.draw();
        if is_visible {
            let origin = world.camera.offset.as_vec3();
            let is_there = |draw: &ModelDraw| {
                (draw.world.w_axis.truncate() / BS + origin).distance(place) < 1.0
            };
            assert!(frame.draws.iter().any(is_there), "object {id} is not drawn");
            *seen.entry(visual).or_default() += 1;
        }
    }
    eprintln!("looked at {seen:?}");
    assert!(seen.contains_key(&ObjectVisual::Mesh) && seen.contains_key(&ObjectVisual::WieldItem));
}

/// Says how long the view takes for a hundred mobs. Only means something in a release build:
/// `cargo test --release .. -- --ignored --nocapture`
#[test]
#[ignore = "measures time"]
fn time_for_a_hundred_mobs() {
    let Some(bytes) = read_bundle() else { return };
    let bundle = Bundle::parse(&bytes).unwrap();
    let mut world = World::with_media(&bundle);
    let mobs: Vec<&str> = models(&bundle)
        .filter(|(name, data)| name.contains("mobs_mc") && data.len() > 20_000)
        .map(|(name, _)| name)
        .collect();
    let mut joints = 0;
    for id in 0..100 {
        let name = mobs[usize::from(id) % mobs.len()];
        let place = Vec3::new(f32::from(id % 10) * 2.0 - 9.0, 0.0, 15.0 + f32::from(id / 10));
        let properties =
            ObjectProperties { mesh: name.into(), ..looks(ObjectVisual::Mesh, &[RED]) };
        world.add(id + 1, place, properties);
        let model = ruanti_model::Model::load(name, &world.files[name]).unwrap();
        joints += model.joints.len();
        let end = model.animations.first().map_or(0.0, |a| a.end_frame);
        let animation = Animation::new(Vec2::new(0.0, end), 25.0, None);
        world.object(id + 1).set_animation(Track::Number(0), animation);
    }
    let mut out = ModelFrame::default();
    world.draw_into(&mut out);
    let (mut view, mut simulation) = (Duration::ZERO, Duration::ZERO);
    let frames = 600;
    for _ in 0..frames {
        let start = Instant::now();
        world.step(1.0 / 60.0);
        simulation += start.elapsed();
        out.clear();
        let start = Instant::now();
        world.draw_into(&mut out);
        view += start.elapsed();
    }
    eprintln!(
        "{} kinds, {joints} joints, {} draw calls, {} matrices; per frame: view {:?}, simulation {:?}",
        mobs.len(),
        out.draws.len(),
        out.bones.len(),
        view / frames,
        simulation / frames,
    );
}
