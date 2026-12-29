//! Takes what a real Luanti 5.14 server with Mineclonia sent all the way to block meshes.
//!
//! The data is not part of the source: `examples/demo_bundle.rs` makes `.run/demo-mcl/mcl.bundle`
//! from a recording and the game. Without that file the test does nothing. Other recordings of
//! the same server in `.run/rec-514/rec` are used too.
//!
//! The test also prints what the game asks of a renderer, and how long things take:
//!
//! ```text
//! cargo test --release -p ruanti-client --no-default-features --features recording \
//!     --test recording -- --nocapture
//! ```
#![cfg(feature = "recording")]

use glam::{I16Vec3, IVec3};
use ruanti_client::recording::{Bundle, LayerArray, LayerCounter, MediaMeshes, Recording};
use ruanti_mesh::{
    MeshInput, MeshProvider, MeshSettings, NodeVisuals, TextureSettings, animation_frames, generate,
};
use ruanti_tex::TextureSource;
use ruanti_types::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Keeps warnings: they say why a texture or a model could not be made.
struct Log(Mutex<Vec<String>>);

static LOG: Log = Log(Mutex::new(Vec::new()));

impl log::Log for Log {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Warn
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            self.0.lock().unwrap().push(r.args().to_string());
        }
    }
    fn flush(&self) {}
}

fn warnings() -> Vec<String> {
    std::mem::take(&mut LOG.0.lock().unwrap())
}

fn timed<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = f();
    println!("{what}: {:.1?}", start.elapsed());
    result
}

fn run_folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.run")
}

/// Recordings besides the one in the bundle, with their names.
fn more_recordings(known: &[u8]) -> Vec<(String, Vec<u8>)> {
    let Ok(folder) = std::fs::read_dir(run_folder().join("rec-514/rec")) else { return Vec::new() };
    let paths =
        folder.flatten().map(|e| e.path()).filter(|p| p.extension() == Some("bin".as_ref()));
    let read = |p: PathBuf| Some((p.display().to_string(), std::fs::read(&p).ok()?));
    paths.filter_map(read).filter(|(_, data)| data != known).collect()
}

fn print_some(what: &str, list: &[String]) {
    println!("{what}: {}", list.len());
    for line in list.iter().take(12) {
        println!("  {line}");
    }
}

#[derive(Default)]
struct Totals {
    snapshot: Duration,
    mesh: Duration,
    slowest: Duration,
    /// Blocks that hold more than air, and those of them with triangles.
    solid: usize,
    drawn: usize,
    vertices: usize,
    indices: usize,
    most_vertices: usize,
    /// Number of blocks by their number of buffers.
    buffers: BTreeMap<usize, usize>,
    /// Buffers and indices by material.
    materials: BTreeMap<u8, (usize, usize)>,
}

#[test]
fn from_packets_to_meshes() {
    let path = run_folder().join("demo-mcl/mcl.bundle");
    let Ok(data) = std::fs::read(&path) else {
        eprintln!("skipped: there is no {}", path.display());
        return;
    };
    log::set_logger(&LOG).unwrap();
    log::set_max_level(log::LevelFilter::Warn);

    println!("bundle: {} bytes", data.len());
    let bundle = timed("reading the bundle", || Bundle::parse(&data)).unwrap();
    println!("  {} media files, {} base textures", bundle.media.len(), bundle.base.len());
    let recording = timed("reading the recording", || Recording::parse(bundle.recording)).unwrap();
    print_some("warnings", &warnings());
    let defs = &recording.node_defs;

    let mut textures = TextureSource::default();
    timed("adding the images", || bundle.fill_textures(&mut textures));
    let settings = TextureSettings::default();
    describe_textures(defs, &settings, &mut textures);

    // From here on as in the browser: nothing is cached.
    textures.clear_cache();
    let mut layers = LayerCounter::new(&mut textures);
    let meshes = MediaMeshes::new(&bundle.media);
    let visuals =
        timed("building the visuals", || NodeVisuals::build(defs, &settings, &mut layers, &meshes));
    print_some("warnings", &warnings());
    assert_eq!(layers.failed(), &[] as &[String]);
    describe_layers(layers.textures(), layers.arrays());
    describe_models(defs, &meshes);

    describe_recording(&recording);
    check_meshes(&recording, &visuals, layers.arrays());
    for (name, data) in more_recordings(bundle.recording) {
        let other = Recording::parse(&data).unwrap();
        if other.node_defs == *defs {
            println!("\n{name}");
            describe_recording(&other);
            check_meshes(&other, &visuals, layers.arrays());
        }
    }
}

/// Lists the textures that are not what the server meant, with the reasons.
fn describe_textures(defs: &NodeDefs, settings: &TextureSettings, textures: &mut TextureSource) {
    println!("node definitions: {}", defs.iter().count());
    let required = NodeVisuals::required_textures(defs, settings);
    println!(
        "required textures: {} tiles, {} palettes, {} for average colours",
        required.tiles.len(),
        required.palettes.len(),
        required.averages.len()
    );
    // The reasons below come from the log, so make sure that they get there.
    textures.dimensions("no such file.png");
    assert_eq!(warnings().len(), 1);

    let mut failed = Vec::new();
    let mut incomplete = Vec::new();
    let tiles = required.tiles.iter().map(|(name, _)| name);
    for name in tiles.chain(&required.palettes).chain(&required.averages) {
        let size = textures.dimensions(name);
        let why = warnings().join("; ");
        if size.is_none() {
            failed.push(format!("{name}: {why}"));
        } else if !why.is_empty() {
            incomplete.push(format!("{name}: {why}"));
        }
    }
    print_some("textures without an image", &failed);
    print_some("textures with parts missing", &incomplete);

    let mut moving = BTreeMap::<usize, usize>::new();
    for (name, animation) in &required.tiles {
        if *animation != TileAnimation::None {
            let size = textures.dimensions(name).unwrap_or_default();
            let (frames, _) = animation_frames(name, animation, size.into());
            *moving.entry(frames.len()).or_default() += 1;
        }
    }
    println!("animated tiles: {}, by number of frames: {moving:?}", moving.values().sum::<usize>());
    // The server has every file its nodes use.
    assert!(failed.is_empty() && incomplete.is_empty());
}

fn describe_layers(textures: usize, arrays: &[LayerArray]) {
    let mut arrays = arrays.to_vec();
    arrays.sort_by_key(|a| std::cmp::Reverse(a.layers));
    let layers: usize = arrays.iter().map(|a| a.layers).sum();
    let bytes: usize =
        arrays.iter().map(|a| a.size.element_product() as usize * 4 * a.layers).sum();
    println!(
        "loaded textures: {textures}, on {layers} layers of {} sizes, {bytes} bytes as RGBA",
        arrays.len()
    );
    for a in &arrays {
        println!("  {}x{}: {} layers", a.size.x, a.size.y, a.layers);
    }
}

fn describe_models(defs: &NodeDefs, meshes: &MediaMeshes) {
    let nodes = defs.iter().filter(|(_, d)| d.drawtype == DrawType::Mesh);
    let nodes: Vec<_> = nodes.map(|(_, d)| d).collect();
    let names: BTreeSet<&str> = nodes.iter().map(|d| &*d.mesh).collect();
    println!("mesh nodes: {}, with {} models", nodes.len(), names.len());
    let mut largest = (0, "");
    for name in names {
        let mesh = meshes.mesh(name).unwrap_or_else(|| panic!("{name:?} did not load"));
        largest = largest.max((mesh.parts.iter().map(|p| p.positions.len()).sum(), name));
        // In BS units, half a node is 5. All of them reach at least that far, and the largest,
        // the player's hand, not three nodes. A model in the wrong unit would be ten times off.
        let points = mesh.parts.iter().flat_map(|p| &p.positions);
        let reach = points.fold(0f32, |m, p| m.max(p.abs().max_element()));
        assert!((4.9..30.0).contains(&reach), "{name} reaches {reach}");
    }
    println!("  largest: {} vertices in {}", largest.0, largest.1);
}

fn describe_recording(r: &Recording) {
    println!("protocol {}, serialization version {}", r.protocol, r.ser_version);
    println!("{} announced files, {} blocks", r.media.len(), r.blocks.len());
    println!("{:?}, {:?}", r.player, r.time);
    println!("{:?}", r.environment);
    println!("ignored packets: {:x?}", r.ignored);
    println!("damaged packets: {:x?}, cut off: {}", r.damaged, r.cut_off);
    assert!(r.damaged.is_empty() && !r.cut_off);

    let player = r.player.expect("the server places the player");
    let feet = (player.position / BS).round().as_i16vec3();
    assert!(r.node(feet).is_some(), "the map around the player was sent");
    let environment = &r.environment;
    assert!(environment.sky.is_some() && environment.clouds.is_some());
    assert!(r.time.is_some() && r.item_defs_packet.is_some());
}

/// Faces between opaque cubes and air. Each must be drawn, whatever else is.
fn open_faces(r: &Recording, visuals: &NodeVisuals, block: I16Vec3) -> usize {
    let cube = |n: MapNode| visuals.get(n.content).drawtype == DrawType::Normal;
    let is_air = |p: I16Vec3| r.node(p).is_some_and(|n| n.content == CONTENT_AIR);
    let sides = I16Vec3::AXES.into_iter().flat_map(|a| [a, -a]);
    let nodes = (0..NODES_PER_BLOCK as i16)
        .map(|i| block * MAP_BLOCKSIZE + I16Vec3::new(i & 15, i >> 4 & 15, i >> 8));
    let cubes = nodes.filter(|p| r.node(*p).is_some_and(cube));
    cubes.map(|p| sides.clone().filter(|d| is_air(p + *d)).count()).sum()
}

fn check_meshes(r: &Recording, visuals: &NodeVisuals, arrays: &[LayerArray]) {
    let defs = &r.node_defs;
    let settings = MeshSettings::default();
    let mut t = Totals::default();
    let mut kinds = BTreeSet::new();
    let mut positions: Vec<I16Vec3> = r.blocks.keys().copied().collect();
    positions.sort_by_key(|p| p.to_array());
    for &at in &positions {
        let start = Instant::now();
        let input = MeshInput::from_blocks(at, 1, |p| r.blocks.get(&p));
        t.snapshot += start.elapsed();
        assert_eq!(input.node(IVec3::new(1, 2, 3)), r.node(at * 16 + I16Vec3::new(1, 2, 3)));

        let start = Instant::now();
        let mesh = generate(&input, defs, visuals, &settings);
        let took = start.elapsed();
        t.mesh += took;
        t.slowest = t.slowest.max(took);

        let mut vertices = 0;
        let mut indices = 0;
        for b in &mesh.buffers {
            vertices += b.vertices.len();
            indices += b.indices.len();
            assert!(!b.indices.is_empty() && b.indices.len().is_multiple_of(3));
            assert!(b.indices.iter().all(|&i| (i as usize) < b.vertices.len()));
            let array = &arrays[b.key.array as usize];
            for v in &b.vertices {
                let (first, frames) = (v.layer & 0xFFFF, (v.layer >> 16 & 0xFF).max(1));
                assert!((first + frames) as usize <= array.layers);
                assert!(v.pos.is_finite() && v.normal.is_finite() && v.uv.is_finite());
                // Some nodes are larger than their place, but none by more than a few nodes.
                assert!((v.pos - 75.0).abs().max_element() < 160.0, "{at}: {v:?}");
            }
            let m = t.materials.entry(b.key.material as u8).or_default();
            *m = (m.0 + 1, m.1 + b.indices.len());
        }
        let faces = open_faces(r, visuals, at);
        assert!(indices >= faces * 6, "{at}: {faces} faces, but only {indices} indices");

        let nodes = r.blocks[&at].nodes.iter().map(|n| n.content);
        kinds.extend(nodes.clone());
        if nodes.clone().any(|c| visuals.get(c).drawtype != DrawType::Airlike) {
            t.solid += 1;
            t.drawn += (indices > 0) as usize;
        } else {
            assert_eq!(indices, 0, "{at} is made of air");
        }
        t.vertices += vertices;
        t.indices += indices;
        t.most_vertices = t.most_vertices.max(vertices);
        *t.buffers.entry(mesh.buffers.len()).or_default() += 1;
    }

    let blocks = positions.len();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    println!("blocks: {blocks}, {} with more than air, {} of them drawn", t.solid, t.drawn);
    println!("node types in them: {}", kinds.len());
    println!("vertices: {}, indices: {}", t.vertices, t.indices);
    println!("most vertices in one block: {}", t.most_vertices);
    println!("blocks by number of buffers: {:?}", t.buffers);
    for (kind, (buffers, indices)) in &t.materials {
        let kind = MaterialKind::from_u8(*kind).unwrap();
        println!("  {kind:?}: {buffers} buffers, {} triangles", indices / 3);
    }
    println!(
        "per block: snapshot {:.4} ms, mesh {:.3} ms, the slowest mesh {:.2} ms",
        ms(t.snapshot) / blocks as f64,
        ms(t.mesh) / blocks as f64,
        ms(t.slowest)
    );
    assert!(blocks > 100 && t.drawn * 10 > t.solid * 7);
}
