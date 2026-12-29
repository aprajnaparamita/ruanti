//! Times the mesher on made-up terrain: `cargo run --release -p ruanti-mesh --example bench`.
//!
//! The hills are the same as in `tests/reference/harness.cpp`, which times Luanti's own code
//! (`harness bench`).
//!
//! On an Apple M1 Pro with one thread: hills with smooth light 125 µs (Luanti: 341 µs), garden
//! 226 µs, a chunk of 2x2x2 blocks 0.9 ms.
use ruanti_mesh::*;
use ruanti_types::*;
use std::hint::black_box;
use std::time::{Duration, Instant};

#[derive(Default)]
struct Textures(Vec<String>);

impl TextureProvider for Textures {
    fn size(&mut self, _: &str) -> Option<UVec2> {
        Some(UVec2::splat(16))
    }
    fn load(&mut self, frames: &[String]) -> Option<TextureRef> {
        let i = self
            .0
            .iter()
            .position(|n| *n == frames[0])
            .unwrap_or(self.0.len());
        if i == self.0.len() {
            self.0.extend_from_slice(frames);
        }
        Some(TextureRef {
            array: 0,
            layer: i as u16,
        })
    }
    fn image(&mut self, _: &str) -> Option<Image> {
        None
    }
    fn average_color(&mut self, _: &str) -> Option<Color> {
        None
    }
}

const KINDS: [(&str, DrawType); 6] = [
    ("stone", DrawType::Normal),
    ("dirt", DrawType::Normal),
    ("grass", DrawType::Normal),
    ("water", DrawType::Liquid),
    ("leaves", DrawType::AllFacesOptional),
    ("flower", DrawType::Plantlike),
];
const FIRST: u16 = 200;

fn node(kind: u16) -> MapNode {
    MapNode {
        content: FIRST + kind,
        param1: if kind < 3 { 0 } else { 0x0F },
        param2: 0,
    }
}

fn height(p: IVec3) -> i32 {
    (8.0 + 3.0 * (p.x as f64 * 0.4).sin() + 3.0 * (p.z as f64 * 0.3).cos()).floor() as i32
}

fn hills(p: IVec3) -> MapNode {
    let h = height(p);
    match p.y {
        y if y == h => node(2),
        y if y > h => MapNode {
            param1: 0x0F,
            ..MapNode::AIR
        },
        y if y > h - 3 => node(1),
        _ => node(0),
    }
}

/// Hills with water in the valleys, flowers, and a tree crown.
fn garden(p: IVec3) -> MapNode {
    let h = height(p);
    let flower = (p.x * 7 + p.z * 13) % 5 == 0;
    let crown = (p - IVec3::new(8, 13, 8)).abs().max_element() <= 2;
    match p.y {
        y if y > h && y <= 6 => node(3),
        y if y == h + 1 && flower => node(5),
        y if y > h && crown => node(4),
        _ => hills(p),
    }
}

fn best(mut f: impl FnMut()) -> Duration {
    (0..300)
        .map(|_| {
            let start = Instant::now();
            f();
            start.elapsed()
        })
        .min()
        .unwrap_or_default()
}

fn main() {
    let mut defs = NodeDefs::default();
    for (i, (name, drawtype)) in KINDS.into_iter().enumerate() {
        let solid = drawtype == DrawType::Normal;
        let mut def = NodeDef {
            name: name.into(),
            drawtype,
            param_type: if solid {
                ParamType::None
            } else {
                ParamType::Light
            },
            light_propagates: !solid,
            alpha: match drawtype {
                DrawType::Normal => AlphaMode::Opaque,
                DrawType::Liquid => AlphaMode::Blend,
                _ => AlphaMode::Clip,
            },
            ..Default::default()
        };
        for t in &mut def.tiles {
            t.name = format!("{name}.png");
        }
        defs.insert(FIRST + i as u16, def);
    }
    let visuals = NodeVisuals::build(
        &defs,
        &TextureSettings::default(),
        &mut Textures::default(),
        &(),
    );

    type Scene = fn(IVec3) -> MapNode;
    let scenes: [(&str, u8, Scene); 5] = [
        ("hills, 1 block", 16, hills),
        ("garden, 1 block", 16, garden),
        ("garden, 2x2x2 blocks", 32, garden),
        ("air", 16, |_| MapNode {
            param1: 0x0F,
            ..MapNode::AIR
        }),
        ("stone", 16, |_| node(0)),
    ];
    for (name, side, scene) in scenes {
        let input = MeshInput::from_fn(I16Vec3::ZERO, side, scene);
        for smooth_lighting in [true, false] {
            let settings = MeshSettings {
                smooth_lighting,
                ..Default::default()
            };
            let mesh = generate(&input, &defs, &visuals, &settings);
            let vertices: usize = mesh.buffers.iter().map(|b| b.vertices.len()).sum();
            let time = best(|| {
                black_box(generate(black_box(&input), &defs, &visuals, &settings));
            });
            println!("{name}, smooth light {smooth_lighting}: {vertices} vertices, {time:.1?}");
        }
    }

    let block = MapBlock {
        nodes: Box::new([node(0); NODES_PER_BLOCK]),
        is_underground: false,
        generated: true,
        lighting_complete: 0xFFFF,
        meta: Default::default(),
    };
    let copy = best(|| {
        black_box(MeshInput::from_blocks(I16Vec3::ZERO, 1, |_| Some(&block)));
    });
    let input = MeshInput::from_fn(I16Vec3::ZERO, 16, garden);
    let bytes = input.to_bytes();
    let mesh = generate(&input, &defs, &visuals, &MeshSettings::default());
    let out = mesh_to_bytes(&mesh);
    println!("snapshot of a block from the map: {copy:.1?}");
    println!(
        "snapshot to bytes: {:.1?}",
        best(|| drop(black_box(input.to_bytes())))
    );
    println!(
        "snapshot from bytes: {:.1?}",
        best(|| drop(black_box(MeshInput::from_bytes(&bytes))))
    );
    println!(
        "mesh to bytes: {:.1?}",
        best(|| drop(black_box(mesh_to_bytes(&mesh))))
    );
    println!(
        "mesh view: {:.1?}",
        best(|| drop(black_box(BlockMeshView::new(&out))))
    );

    let sorting = TransparentSorter::new(&mesh);
    println!(
        "building the sorter: {:.1?}",
        best(|| drop(black_box(TransparentSorter::new(&mesh))))
    );
    if let Some(mut s) = sorting {
        let mut out = SortedTriangles::default();
        let time = best(|| s.sort_transparent(Vec3::new(3.0, 160.0, -20.0), true, &mut out));
        println!("sorting {} triangles: {time:.1?}", s.triangle_count());
    }
}
