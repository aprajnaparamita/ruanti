//! How long the work of a frame takes.
//!
//! ```text
//! cargo run --release -p ruanti-fx --example bench
//! ```
//!
//! WebAssembly has no clock here, so there the caller measures `run(what, times)`:
//!
//! ```text
//! cargo rustc --profile wasm-release -p ruanti-fx --example bench \
//!     --target wasm32-unknown-unknown -- -C link-arg=--export=run
//! node crates/ruanti-fx/examples/bench.mjs target/wasm32-unknown-unknown/wasm-release/examples/bench.wasm
//! ```

#[path = "../tests/common/world.rs"]
mod world;

use glam::{Affine3A, I16Vec3, Vec2, Vec3};
use ruanti_fx::*;
use ruanti_sim::collision::ObjectColliders;
use ruanti_sim::light::LightCurve;
use ruanti_types::*;
use world::{World, texture_size};

struct NoObjects;

impl ObjectColliders for NoObjects {
    fn collect(&self, _: Vec3, _: f32, _: Option<u16>, _: &mut Vec<(u16, Aabb)>) {}
}
impl ParticleObjects for NoObjects {
    fn pose(&self, _: u16) -> Option<Affine3A> {
        None
    }
    fn position(&self, _: u16) -> Option<Vec3> {
        None
    }
}

/// Names in the order of the numbers that [`Bench::run`] takes.
const NAMES: [&str; 9] = [
    "5,000 particles",
    "5,000 particles, animated and fading",
    "5,000 particles, colliding, among scattered nodes",
    "5,000 particles, colliding, in open air",
    "cloud rebuild, 3D, radius 12",
    "cloud rebuild, flat, radius 62",
    "sky and fog, with the search for light",
    "minimap, surface, 256 nodes",
    "minimap, new map block",
];

struct Bench {
    world: World,
    curve: LightCurve,
    particles: [Particles; 4],
    clouds: [Clouds; 2],
    atmosphere: Atmosphere,
    minimap: Minimap,
    frame: u32,
    /// Keeps results from being optimised away.
    sum: f32,
}

fn many(kind: usize, world: &World, curve: &LightCurve) -> Particles {
    let mut particles = Particles::new(Rng::new(1));
    let mut rng = Rng::new(2);
    let mut p = Particle { expiration_time: 1e9, size: 1.0, ..Default::default() };
    let c = &mut p.common;
    c.texture.name = "16x128_a.png".into();
    match kind {
        1 => {
            c.texture.animation =
                TileAnimation::VerticalFrames { aspect_w: 16, aspect_h: 16, length: 1.0 };
            c.texture.alpha.end = 0.0;
            c.texture.scale.end = Vec2::splat(3.0);
            p.jitter = Range { min: Vec3::splat(-1.0), max: Vec3::ONE, bias: 0.0 };
        }
        2 | 3 => {
            c.collision_detection = true;
            p.bounce = Range { min: 0.9, max: 1.0, bias: 0.0 };
        }
        _ => {}
    }
    let (up, speed) = if kind == 3 { (96.0, 1.0) } else { (0.0, 5.0) };
    for _ in 0..5000 {
        let mut v = |r: f32| Vec3::from_array(std::array::from_fn(|_| (rng.unit() * 2.0 - 1.0) * r));
        (p.pos, p.vel) = (v(25.0) + Vec3::Y * up, v(speed));
        particles.add(&p, &context(world, curve));
    }
    particles
}

fn context<'a>(world: &'a World, curve: &'a LightCurve) -> ParticleContext<'a> {
    ParticleContext {
        map: &world.map,
        defs: &world.defs,
        visuals: &world.visuals,
        objects: &NoObjects,
        curve,
        daynight_ratio: 1000,
        player_position: Vec3::ZERO,
        yaw: 30.0,
        pitch: 10.0,
        camera_offset: I16Vec3::ZERO,
        gravity: 9.81,
        texture_size: &texture_size,
    }
}

impl Bench {
    fn new() -> Self {
        let mut world = world::world();
        for i in 0..8 * 8 * 5i16 {
            let bp = I16Vec3::new(i % 8 - 4, i / 64 + 4, i / 8 % 8 - 4);
            world.map.insert_block(bp, MapBlock {
                nodes: Box::new([MapNode { param1: 15, ..MapNode::AIR }; 4096]),
                is_underground: false,
                generated: true,
                lighting_complete: 0xFFFF,
                meta: Default::default(),
            });
        }
        let curve = LightCurve::default();
        let mut minimap = Minimap::new(true, false);
        for (bp, block) in world.map.iter() {
            minimap.update_block(bp, block.data(), &world.defs);
        }
        let mode = MinimapMode { kind: MinimapKind::Surface, size: 256, ..Default::default() };
        minimap.set_modes([mode], 0);
        let flat = CloudSettings { enable_3d_clouds: false, cloud_radius: 62, soft_clouds: false };
        Bench {
            particles: std::array::from_fn(|kind| many(kind, &world, &curve)),
            clouds: [CloudSettings::default(), flat].map(|s| Clouds::new(s, 7)),
            atmosphere: Atmosphere::new(
                SkySettings::default(),
                CloudSettings::default(),
                &mut Rng::new(3),
            ),
            minimap,
            world,
            curve,
            frame: 0,
            sum: 0.0,
        }
    }

    fn run(&mut self, what: usize) {
        self.frame += 1;
        let t = self.frame as f32;
        match what {
            0..=3 => {
                let particles = &mut self.particles[what];
                particles.step(1.0 / 60.0, &context(&self.world, &self.curve));
                assert_eq!(particles.len(), 5000);
                self.sum += particles.batches().map(|b| b.vertices[0].pos[0]).sum::<f32>();
            }
            4 | 5 => {
                let clouds = &mut self.clouds[what - 4];
                // One cloud further, so that all are made anew.
                clouds.update(Vec3::new(t * 640.0, 0.0, 0.0), ColorF::WHITE);
                assert!(clouds.build_mesh());
                self.sum += clouds.vertices().len() as f32;
            }
            6 => {
                let frame = self.atmosphere.update(&AtmosphereInput {
                    map: &self.world.map,
                    defs: &self.world.defs,
                    curve: &self.curve,
                    dtime: 1.0 / 60.0,
                    time_of_day: 0.3,
                    daynight_ratio: 700,
                    camera_position: Vec3::Y * 20.0,
                    camera_direction: Vec3::Z,
                    yaw: 0.0,
                    pitch: 0.0,
                    front_view: false,
                    view_range: 190.0,
                    unlimited_range: false,
                    fog_enabled: true,
                    may_disable_fog: false,
                    noclip_fly: false,
                });
                self.sum += frame.range;
            }
            7 => {
                self.minimap.set_player(Vec3::X * BS * (self.frame % 9) as f32, 10.0);
                self.minimap.update(&self.world.defs, &self.world.visuals, &mut world::image);
                self.sum += self.minimap.image()[0] as f32;
            }
            _ => {
                let bp = I16Vec3::new(0, -2, 1);
                if let Some(block) = self.world.map.block(bp) {
                    self.minimap.update_block(bp, block.data(), &self.world.defs);
                }
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn run(what: u32, times: u32) -> f32 {
    use std::cell::RefCell;
    thread_local!(static BENCH: RefCell<Option<Bench>> = const { RefCell::new(None) });
    BENCH.with_borrow_mut(|b| {
        let b = b.get_or_insert_with(Bench::new);
        (0..times).for_each(|_| b.run(what as usize));
        b.sum
    })
}

fn main() {
    let mut bench = Bench::new();
    for (what, name) in NAMES.iter().enumerate() {
        (0..50).for_each(|_| bench.run(what));
        let start = std::time::Instant::now();
        (0..500).for_each(|_| bench.run(what));
        println!("{name}: {:.0} µs", start.elapsed().as_secs_f64() * 1e6 / 500.0);
    }
    println!("vertices of the clouds: {:?}", bench.clouds.each_ref().map(|c| c.vertices().len()));
    println!("(checksum {})", bench.sum);
}
