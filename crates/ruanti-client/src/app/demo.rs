//! The page's demo modes: a world without a server, to look at and to measure.
//!
//! `?demo` shows the made-up world of [`crate::synth`], meshed by the page itself.
//! `?demo=mcl` replays recorded packets of a Mineclonia server through the meshing workers;
//! its data file exists only in development builds.
use super::hud::{HudLayer, Media};
use super::input::InputState;
use super::page::{Page, Stats};
use super::view::{MapView, Workers};
use crate::camera::CameraInput;
use crate::gpu::Gpu;
use crate::recording::{Bundle, MediaMeshes, Recording};
use crate::synth::{self, Synth};
use bevy::prelude::*;
use glam::{I16Vec3, IVec3, Vec2, Vec3};
use ruanti_mesh::{MeshProvider, MeshSettings, NodeVisuals, TextureSettings, sunlight_color};
use ruanti_types::{BS, CONTENT_AIR, CONTENT_IGNORE, Color, MapBlock, MapNode, NodeDefs, block_index};
use ruanti_worker::mesher::Mesher;
use std::collections::{HashMap, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemoKind {
    /// The made-up world.
    Synth,
    /// Recorded packets of a real server.
    Recorded,
}

/// What the page's address asks for:
/// `?demo&size=8&range=140&rate=400&memory=512&still&edit&cycle`.
#[derive(Clone, Debug)]
pub struct DemoOptions {
    pub kind: DemoKind,
    /// Blocks from the middle of the made-up world to its edge.
    pub radius: i16,
    /// Viewing range in nodes.
    pub range: f32,
    /// Blocks that arrive per second, as if a server sent them.
    pub rate: f32,
    /// The camera does not move by itself.
    pub still: bool,
    /// Nodes are dug and placed without anyone asking, to exercise that path.
    pub edit: bool,
    /// The sun goes round.
    pub cycle: bool,
    /// Bytes of GPU memory that the meshes of the map may take, 0 for no bound.
    pub mesh_memory: u64,
}

/// File with the recording, from the folder of the scripts.
const BUNDLE: (&str, &str) = ("demo:bundle", "../dev/mcl.bundle");
/// Viewing ranges that the R key goes through, in nodes; 0 means no limit.
const RANGES: [f32; 5] = [60.0, 100.0, 140.0, 240.0, 0.0];
/// Seconds for the sun to go round once.
const DAY_LENGTH: f64 = 120.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The renderer or the files are not there yet.
    Waiting,
    /// The next frame builds the world; this one lets the page say so.
    Building,
    Running,
    Failed,
}

#[derive(Resource)]
struct Demo {
    options: DemoOptions,
    stage: Stage,
    map: HashMap<I16Vec3, MapBlock>,
    /// Blocks that have not arrived yet, nearest first.
    arriving: VecDeque<(I16Vec3, MapBlock)>,
    total: usize,
    /// Blocks due to arrive; the fraction is carried to the next frame.
    due: f32,
    bundle: Option<Vec<u8>>,
    /// The camera: nodes, degrees.
    eye: Vec3,
    yaw: f32,
    pitch: f32,
    /// The camera flies by itself.
    auto: bool,
    /// Where it started, the middle of its round.
    home: Vec3,
    path_time: f32,
    speed: f32,
    time: f64,
    range: f32,
    fog: bool,
    occlusion: bool,
    edits: u32,
    edit_timer: f32,
    /// What the automatic edits put in place of air.
    filler: u16,
}

fn node_at(map: &HashMap<I16Vec3, MapBlock>, at: IVec3) -> Option<MapNode> {
    let block = I16Vec3::try_from(at.div_euclid(IVec3::splat(16))).ok()?;
    let inner = at.rem_euclid(IVec3::splat(16)).as_usizevec3();
    Some(map.get(&block)?.nodes[block_index(inner.x, inner.y, inner.z)])
}

fn set_node(map: &mut HashMap<I16Vec3, MapBlock>, at: IVec3, node: MapNode) -> bool {
    let Ok(block) = I16Vec3::try_from(at.div_euclid(IVec3::splat(16))) else { return false };
    let inner = at.rem_euclid(IVec3::splat(16)).as_usizevec3();
    match map.get_mut(&block) {
        Some(block) => {
            block.nodes[block_index(inner.x, inner.y, inner.z)] = node;
            true
        }
        None => false,
    }
}

impl Demo {
    fn new(options: DemoOptions) -> Self {
        let (eye, yaw, pitch) = Synth::START;
        Demo {
            stage: Stage::Waiting,
            map: HashMap::new(),
            arriving: VecDeque::new(),
            total: 0,
            due: 0.0,
            bundle: None,
            eye,
            yaw,
            pitch,
            auto: !options.still,
            home: eye,
            path_time: 0.0,
            speed: 14.0,
            time: 0.0,
            range: options.range,
            fog: true,
            occlusion: true,
            edits: 0,
            edit_timer: 0.0,
            filler: synth::id::BRICK,
            options,
        }
    }

    /// Makes the node types drawable and queues the blocks, nearest to the camera first.
    #[allow(clippy::too_many_arguments)]
    fn open_world(
        &mut self,
        defs: NodeDefs,
        packet: Option<(&[u8], u16)>,
        meshes: &dyn MeshProvider,
        mut blocks: Vec<(I16Vec3, MapBlock)>,
        media: &mut Media,
        view: &mut MapView,
        workers: &mut Workers,
        gpu: &Gpu,
    ) -> bool {
        let Media { source, nodes, .. } = media;
        let Some(textures) = nodes.as_mut() else { return false };
        let visuals = NodeVisuals::build(
            &defs,
            &TextureSettings::default(),
            &mut textures.provider(source),
            meshes,
        );
        textures.flush(&mut gpu.lock().cmds);
        if !textures.failed().is_empty() {
            log::warn!("{} textures could not be made", textures.failed().len());
        }
        let settings = MeshSettings { waving_water: true, ..Default::default() };
        if let Some((packet, protocol)) = packet {
            workers.configure(&Mesher::config_bytes(packet, protocol, &visuals, &settings));
        }
        self.filler = defs.id("mcl_core:stone").unwrap_or(self.filler);
        view.set_mesher(Some(Mesher::new(defs, visuals, settings)));

        let camera = (self.eye / 16.0).floor();
        blocks.sort_by(|a, b| {
            let far = |at: I16Vec3| (at.as_vec3() + 0.5).distance_squared(camera);
            far(a.0).total_cmp(&far(b.0))
        });
        self.total = blocks.len();
        self.arriving = blocks.into();
        true
    }

    fn build_synth(
        &mut self,
        media: &mut Media,
        view: &mut MapView,
        workers: &mut Workers,
        gpu: &Gpu,
    ) -> Result<(), String> {
        let world = Synth::new(self.options.radius);
        let (defs, blocks) = world.into_blocks();
        let opened = self.open_world(defs, None, &(), blocks, media, view, workers, gpu);
        opened.then_some(()).ok_or_else(|| "the renderer is not ready".to_owned())
    }

    fn build_recorded(
        &mut self,
        data: &[u8],
        media: &mut Media,
        view: &mut MapView,
        workers: &mut Workers,
        gpu: &Gpu,
    ) -> Result<(), String> {
        let bundle = Bundle::parse(data).map_err(|e| e.to_string())?;
        let recording = Recording::parse(bundle.recording).map_err(|e| e.to_string())?;
        bundle.fill_textures(&mut media.source);
        media.base_loaded = true;
        if let Some(player) = recording.player {
            self.eye = player.position / BS + Vec3::new(0.0, 1.625, 0.0);
            (self.yaw, self.pitch) = (player.yaw, player.pitch);
            self.home = self.eye;
        }
        let models = MediaMeshes::new(&bundle.media);
        let packet = Some((&recording.node_defs_packet[..], recording.protocol));
        let blocks = recording.blocks.into_iter().collect();
        let opened =
            self.open_world(recording.node_defs, packet, &models, blocks, media, view, workers, gpu);
        opened.then_some(()).ok_or_else(|| "the renderer is not ready".to_owned())
    }

    /// Moves the camera: by itself on a round over the land, or as the player steers it.
    fn steer(&mut self, input: &InputState, page: &Page, dtime: f32) {
        use KeyCode::{ControlLeft, KeyA, KeyD, KeyP, KeyS, KeyW, ShiftLeft, Space};
        let moves = [KeyW, KeyA, KeyS, KeyD, Space, ShiftLeft];
        if input.just_pressed(KeyP) {
            self.auto = !self.auto;
        } else if moves.iter().any(|k| input.just_pressed(*k)) || input.pointer_locked {
            self.auto = false;
        }
        page.want_pointer(!self.auto);
        if self.auto {
            self.path_time += dtime;
            if self.options.kind == DemoKind::Recorded {
                // The recorded piece of world is small: look around in it.
                self.yaw = (self.yaw - 10.0 * dtime).rem_euclid(360.0);
                return;
            }
            let reach = f32::from(self.options.radius) * 16.0;
            let radius = (reach - 30.0).clamp(20.0, 110.0);
            let turn = self.path_time * self.speed / radius;
            let (sin, cos) = turn.sin_cos();
            let place = Vec2::new(cos, sin) * radius;
            let ahead = Vec2::new(-sin, cos);
            // High enough for what lies ahead, and no jumps when that changes.
            let ground = |at: Vec2| synth::height(at.x.round() as i32, at.y.round() as i32).max(1);
            let floor = ground(place).max(ground(place + ahead * 10.0)).max(ground(place + ahead * 20.0));
            let wanted = floor as f32 + 9.0;
            self.eye.y += (wanted - self.eye.y) * (dtime * 1.5).min(1.0);
            (self.eye.x, self.eye.z) = (place.x, place.y);
            // Look along the way, a little inwards and down.
            self.yaw = (-ahead.x).atan2(ahead.y).to_degrees() + 18.0;
            self.pitch = 14.0;
            return;
        }
        if input.pointer_locked {
            self.yaw = (self.yaw - input.motion.x * 0.12).rem_euclid(360.0);
            self.pitch = (self.pitch + input.motion.y * 0.12).clamp(-89.5, 89.5);
        }
        self.speed = (self.speed * 1.15f32.powf(input.wheel.y)).clamp(2.0, 200.0);
        let (sin, cos) = self.yaw.to_radians().sin_cos();
        let (forward, right) = (Vec3::new(-sin, 0.0, cos), Vec3::new(cos, 0.0, sin));
        let axis = |plus: KeyCode, minus: KeyCode| {
            f32::from(u8::from(input.pressed(plus))) - f32::from(u8::from(input.pressed(minus)))
        };
        let way = forward * axis(KeyW, KeyS) + right * axis(KeyD, KeyA) + Vec3::Y * axis(Space, ShiftLeft);
        let fast = if input.pressed(ControlLeft) { 4.0 } else { 1.0 };
        self.eye += way.normalize_or_zero() * self.speed * fast * dtime;
    }

    /// The first node that is not air along the camera's line of sight, and the place in
    /// front of it.
    fn pointed(&self, direction: Vec3) -> Option<(IVec3, IVec3)> {
        let mut before = self.eye.round().as_ivec3();
        for step in 1..=120 {
            let at = (self.eye + direction * (step as f32 * 0.05)).round().as_ivec3();
            if at == before {
                continue;
            }
            let node = node_at(&self.map, at)?;
            if node.content != CONTENT_AIR && node.content != CONTENT_IGNORE {
                return Some((at, before));
            }
            before = at;
        }
        None
    }

    /// Takes a node away or puts one down, the way a player would, and has it meshed in
    /// this same frame.
    fn edit(&mut self, dig: bool, direction: Vec3, view: &mut MapView) {
        let Some((hit, front)) = self.pointed(direction) else { return };
        let lit = node_at(&self.map, front).map_or(0, |n| n.param1);
        let (at, node) = if dig {
            (hit, MapNode { content: CONTENT_AIR, param1: lit, param2: 0 })
        } else {
            (front, MapNode::new(self.filler))
        };
        if set_node(&mut self.map, at, node) {
            self.edits += 1;
            view.node_changed(at, true);
        }
    }
}

/// How bright the day is at a moment, as Luanti counts it: 1000 at noon, 175 at night.
fn day_night_ratio(time: f64) -> u32 {
    let height = ((time / DAY_LENGTH).fract() * std::f64::consts::TAU).cos();
    (175.0 + 825.0 * ((height + 0.25) / 0.6).clamp(0.0, 1.0)) as u32
}

#[allow(clippy::too_many_arguments)]
fn run(
    mut demo: ResMut<Demo>,
    mut page: NonSendMut<Page>,
    mut workers: NonSendMut<Workers>,
    mut view: ResMut<MapView>,
    mut media: ResMut<Media>,
    mut layer: ResMut<HudLayer>,
    mut stats: ResMut<Stats>,
    input: Res<InputState>,
    gpu: Res<Gpu>,
    time: Res<Time<Real>>,
) {
    let demo = &mut *demo;
    let dtime = time.delta_secs().min(0.25);
    match demo.stage {
        Stage::Failed => return,
        Stage::Waiting => {
            for file in page.take_downloads(|tag| tag == BUNDLE.0) {
                match file.result {
                    Ok(data) => demo.bundle = Some(data),
                    Err(e) => {
                        demo.stage = Stage::Failed;
                        page.hooks.error(&format!("The recorded demo cannot be loaded. {e}"));
                        return;
                    }
                }
            }
            let files = match demo.options.kind {
                DemoKind::Synth => media.base_loaded,
                DemoKind::Recorded => demo.bundle.is_some(),
            };
            if files && media.node_textures(&gpu).is_some() {
                demo.stage = Stage::Building;
                page.hooks.status("Building the world", None);
            }
            return;
        }
        Stage::Building => {
            // The made-up images: the textures of the made-up world, and the sample screen
            // of both worlds.
            for (name, data) in synth::media() {
                media.source.insert_media(name, data);
            }
            let built = match demo.options.kind {
                DemoKind::Synth => demo.build_synth(&mut media, &mut view, &mut workers, &gpu),
                DemoKind::Recorded => {
                    let data = demo.bundle.take().unwrap_or_default();
                    demo.build_recorded(&data, &mut media, &mut view, &mut workers, &gpu)
                }
            };
            if let Err(e) = built {
                demo.stage = Stage::Failed;
                page.hooks.error(&format!("The demo world cannot be built: {e}"));
                return;
            }
            layer.invalidate_all(&gpu);
            demo.stage = Stage::Running;
        }
        Stage::Running => {}
    }

    // Blocks arrive as if a server sent them.
    demo.due += demo.options.rate * dtime;
    while demo.due >= 1.0 {
        demo.due -= 1.0;
        let Some((at, block)) = demo.arriving.pop_front() else { break };
        demo.map.insert(at, block);
        view.block_changed(at, false, &demo.map);
    }

    // Keys.
    if input.just_pressed(KeyCode::KeyR) {
        let next = RANGES.iter().position(|r| *r == demo.range).map_or(0, |i| (i + 1) % RANGES.len());
        demo.range = RANGES[next];
    }
    if input.just_pressed(KeyCode::KeyF) {
        demo.fog = !demo.fog;
    }
    if input.just_pressed(KeyCode::KeyO) {
        demo.occlusion = !demo.occlusion;
    }
    if input.just_pressed(KeyCode::KeyT) {
        demo.options.cycle = !demo.options.cycle;
    }
    demo.steer(&input, &page, dtime);
    demo.time += f64::from(dtime);

    // The camera.
    let size = input.size.max(glam::UVec2::ONE).as_vec2();
    let all = demo.range == 0.0;
    let range = if all { 1000.0 } else { demo.range };
    view.camera = CameraInput {
        player_position: demo.eye * BS,
        eye_offset: Vec3::ZERO,
        yaw: demo.yaw,
        pitch: demo.pitch,
        aspect: size.x / size.y,
        wanted_range: range,
        range_all: all,
        ..Default::default()
    };
    view.settings.wanted_range = range;
    view.settings.range_all = all;
    view.settings.occlusion_culling = demo.occlusion;
    view.settings.mesh_memory = demo.options.mesh_memory;

    // Digging and building: by hand with the mouse, or by itself twice a second.
    let direction = view.camera_state().map_or(Vec3::Z, |c| c.direction);
    if input.pointer_locked {
        if input.button_just_pressed(MouseButton::Left) {
            demo.edit(true, direction, &mut view);
        }
        if input.button_just_pressed(MouseButton::Right) {
            demo.edit(false, direction, &mut view);
        }
    }
    if demo.options.edit {
        demo.edit_timer += dtime;
        if demo.edit_timer >= 0.5 {
            demo.edit_timer = 0.0;
            // A pillar in front of the start that grows to four nodes and goes again.
            let step = demo.edits % 8;
            let base = demo.home.round().as_ivec3() + IVec3::new(2, -2, 9);
            let (at, node) = if step < 4 {
                (base + IVec3::Y * step as i32, MapNode::new(demo.filler))
            } else {
                (base + IVec3::Y * (7 - step as i32), MapNode { param1: 15, ..MapNode::AIR })
            };
            if set_node(&mut demo.map, at, node) {
                view.node_changed(at, true);
            }
            demo.edits += 1;
        }
    }

    // Sky and light.
    let ratio = if demo.options.cycle { day_night_ratio(demo.time) } else { 1000 };
    let day = (ratio as f32 - 175.0) / 825.0;
    let mix = |night: f32, noon: f32| (night + (noon - night) * day) as u8;
    let sky = Color::argb(255, mix(6.0, 140.0), mix(9.0, 186.0), mix(22.0, 250.0));
    let env = &mut view.environment;
    env.sky_color = sky;
    env.fog_color = sky;
    env.fog_enabled = demo.fog && !all;
    env.fog_range = range;
    env.day_light = sunlight_color(ratio);
    env.time = demo.time;
    (env.waving_water, env.waving_leaves, env.waving_plants) = (true, true, true);

    view.frame(dtime, &demo.map, workers.usable(), &gpu);

    // The numbers, for the panel on the screen and for whoever measures.
    let render = gpu.stats();
    let map = view.map_stats();
    let (waiting, flying) = view.pipeline().waiting();
    let pipeline = view.pipeline().stats();
    let lines = [
        format!(
            "{:.0} fps   {:.1} ms, worst {:.1}",
            stats.fps, stats.frame_avg_ms, stats.frame_max_ms
        ),
        format!("{} draw calls   {} triangles", render.draw_calls, render.triangles),
        format!("{} of {} blocks drawn, {} have a mesh", map.listed, map.blocks, map.meshes),
        format!(
            "{} blocks to mesh, {} done ({} here)",
            waiting + flying + demo.arriving.len(),
            pipeline.built,
            pipeline.local
        ),
        format!(
            "range {}   fog {}   culling {}",
            if all { "all".to_owned() } else { format!("{range:.0}") },
            if demo.fog { "on" } else { "off" },
            if demo.occlusion { "on" } else { "off" },
        ),
        "P fly  R range  F fog  O culling  T time".to_owned(),
    ];
    let scale = input.scale_factor.max(1.0);
    layer.list = synth::sample_draw_list(size, scale, demo.time as f32, &lines);

    stats.set("blocks", f64::from(map.blocks));
    stats.set("meshes", f64::from(map.meshes));
    stats.set("listed", f64::from(map.listed));
    stats.set("runs", f64::from(map.runs));
    stats.set("vertices", map.vertices as f64);
    stats.set("mesh_bytes", map.buffer_bytes as f64);
    stats.set("given_up", f64::from(map.given_up));
    stats.set("sorted", f64::from(map.sorted));
    stats.set("visited", f64::from(map.cull.visited));
    stats.set("frustum_culled", f64::from(map.cull.frustum_culled));
    stats.set("occlusion_culled", f64::from(map.cull.occlusion_culled));
    stats.set("mesh_waiting", (waiting + flying) as f64);
    stats.set("arriving", demo.arriving.len() as f64);
    stats.set("built", pipeline.built as f64);
    stats.set("built_here", pipeline.local as f64);
    stats.set("stale", pipeline.stale as f64);
    stats.set("failed", pipeline.failed as f64);
    stats.set("edits", f64::from(demo.edits));
    stats.set("total_blocks", demo.total as f64);
    let skipped = layer.skipped;
    stats.set("skipped_2d", f64::from(skipped.items + skipped.models + skipped.minimaps));

    // The loading screen goes when there is something to see.
    if !page.is_ready() && render.draw_calls > 0 && render.waiting_pipelines == 0 {
        page.ready();
    }
}

fn start(demo: Res<Demo>, page: NonSend<Page>, mut workers: NonSendMut<Workers>) {
    if demo.options.kind == DemoKind::Recorded {
        page.fetch(BUNDLE.0, BUNDLE.1);
        workers.start(&page.base);
        page.hooks.status("Loading the recorded world", None);
    }
}

pub struct DemoPlugin(pub DemoOptions);

impl Plugin for DemoPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(Demo::new(self.0.clone()))
            .add_systems(Startup, start)
            .add_systems(Update, run);
    }
}
