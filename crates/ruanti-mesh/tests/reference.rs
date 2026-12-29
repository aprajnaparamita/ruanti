//! Compares with the output of Luanti's own code, recorded by `reference/harness.cpp`.
//!
//! The recorded file holds node types of every kind with random properties, random scenes, and
//! items. `RUANTI_MESH_REFERENCE` can name another, bigger file.
use glam::{I16Vec3, IVec3, UVec2, Vec2, Vec3};
use ruanti_mesh::item::{ItemContext, ItemLook, ItemMesh, inventory_mesh, wield_mesh};
use ruanti_mesh::*;
use ruanti_types::*;
use std::collections::HashMap;

struct Data<'a>(&'a [u8]);

impl<'a> Data<'a> {
    fn take(&mut self, n: usize) -> &'a [u8] {
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        head
    }
    fn u8(&mut self) -> u8 {
        self.take(1)[0]
    }
    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.take(2).try_into().unwrap())
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take(4).try_into().unwrap())
    }
    fn f32(&mut self) -> f32 {
        f32::from_bits(self.u32())
    }
    fn vec3(&mut self) -> Vec3 {
        Vec3::new(self.f32(), self.f32(), self.f32())
    }
    fn bytes(&mut self) -> &'a [u8] {
        let n = self.u32() as usize;
        self.take(n)
    }
    fn string(&mut self) -> String {
        String::from_utf8(self.bytes().to_vec()).unwrap()
    }
    /// Vertices and indices; `None` if they were too many to record.
    fn geometry(&mut self) -> Option<(Vec<Vertex>, Vec<u32>)> {
        let n = self.u32();
        if n == u32::MAX {
            return None;
        }
        let vertices = (0..n)
            .map(|_| Vertex {
                pos: self.vec3(),
                normal: self.vec3(),
                uv: Vec2::new(self.f32(), self.f32()),
                color: self.take(4).try_into().unwrap(),
                layer: 0,
            })
            .collect();
        Some((
            vertices,
            (0..self.u32()).map(|_| self.u16() as u32).collect(),
        ))
    }
}

fn hash(s: &str) -> u32 {
    s.bytes()
        .fold(2166136261, |h, c| (h ^ c as u32).wrapping_mul(16777619))
}

/// The same made-up textures as in the harness: the size is in the name.
#[derive(Default)]
struct Textures {
    names: Vec<String>,
    places: HashMap<Vec<String>, u16>,
}

impl TextureProvider for Textures {
    fn size(&mut self, name: &str) -> Option<UVec2> {
        let numbers = |s: &str| -> Vec<u32> {
            s.split(|c: char| !c.is_ascii_digit())
                .map_while(|n| n.parse().ok())
                .collect()
        };
        let mut size = match numbers(name.trim_start_matches('('))[..] {
            [w, h, ..] => UVec2::new(w, h),
            _ => UVec2::splat(16),
        };
        if let Some((_, m)) = name.split_once("^[verticalframe:") {
            size.y /= numbers(m)[0];
        }
        if let Some((_, m)) = name.split_once("^[sheet:") {
            size /= UVec2::new(numbers(m)[0], numbers(m)[1]);
        }
        Some(size)
    }
    fn load(&mut self, frames: &[String]) -> Option<TextureRef> {
        let layer = *self.places.entry(frames.to_vec()).or_insert_with(|| {
            self.names.extend_from_slice(frames);
            (self.names.len() - frames.len()) as u16
        });
        Some(TextureRef { array: 0, layer })
    }
    fn image(&mut self, name: &str) -> Option<Image> {
        // Without other images, item meshes come out like the reference makes them.
        name.contains("palette").then(|| {
            let mut h = hash(name);
            let mut next = || {
                h = h.wrapping_mul(1664525).wrapping_add(1013904223);
                Color(h | 0xFF00_0000)
            };
            Image {
                size: UVec2::splat(16),
                pixels: (0..256).map(|_| next()).collect(),
            }
        })
    }
    fn average_color(&mut self, name: &str) -> Option<Color> {
        Some(Color(hash(name) | 0xFF00_0000))
    }
}

struct Meshes(HashMap<String, NodeMesh>);

impl MeshProvider for Meshes {
    fn mesh(&self, name: &str) -> Option<NodeMesh> {
        self.0.get(name).cloned()
    }
}

/// A triangle with its material: comparable, and equal however vertices and buffers are ordered.
type Triangle = (String, [[u32; 9]; 3]);

fn triangle(material: String, vertices: &[Vertex], indices: &[u32]) -> Triangle {
    let corner = |i: u32| {
        let v = &vertices[i as usize];
        // Adding zero turns -0 into 0.
        let f = |v: f32| (v + 0.0).to_bits();
        let (p, n, uv) = (v.pos, v.normal, v.uv);
        let c = u32::from_le_bytes(v.color);
        [
            f(p.x),
            f(p.y),
            f(p.z),
            f(n.x),
            f(n.y),
            f(n.z),
            f(uv.x),
            f(uv.y),
            c,
        ]
    };
    let c = [corner(indices[0]), corner(indices[1]), corner(indices[2])];
    let first = (0..3).min_by_key(|&i| c[i]).unwrap();
    (material, [c[first], c[(first + 1) % 3], c[(first + 2) % 3]])
}

fn triangles<'a>(
    vertices: &'a [Vertex],
    indices: &'a [u32],
    material: impl Fn(&Vertex) -> String + 'a,
) -> impl Iterator<Item = Triangle> + 'a {
    indices.as_chunks::<3>().0.iter().map(move |t| {
        assert_eq!(vertices[t[0] as usize].layer, vertices[t[2] as usize].layer);
        triangle(material(&vertices[t[0] as usize]), vertices, t)
    })
}

/// Bits of a colour or number may differ a little on processors that round differently.
fn close(a: &Triangle, b: &Triangle) -> bool {
    a.0 == b.0
        && (0..3).any(|turn| {
            (0..3).all(|i| {
                let (a, b) = (&a.1[i], &b.1[(i + turn) % 3]);
                (0..8).all(|k| (f32::from_bits(a[k]) - f32::from_bits(b[k])).abs() < 2e-3)
                    && (a[8].to_le_bytes().iter().zip(b[8].to_le_bytes()))
                        .all(|(a, b)| a.abs_diff(b) <= 1)
            })
        })
}

#[track_caller]
fn assert_same(mut ours: Vec<Triangle>, mut theirs: Vec<Triangle>, what: &str) {
    ours.sort();
    theirs.sort();
    if ours == theirs {
        return;
    }
    // Take out what is equal, then pair up the rest.
    let mut extra: Vec<Triangle> = Vec::new();
    let mut i = 0;
    let mut missing = Vec::new();
    for t in &theirs {
        while i < ours.len() && ours[i] < *t {
            extra.push(ours[i].clone());
            i += 1;
        }
        if i < ours.len() && ours[i] == *t {
            i += 1;
        } else {
            missing.push(t.clone());
        }
    }
    extra.extend_from_slice(&ours[i..]);
    if cfg!(not(target_arch = "aarch64")) {
        missing.retain(|m| match extra.iter().position(|e| close(m, e)) {
            Some(at) => {
                extra.swap_remove(at);
                false
            }
            None => true,
        });
    }
    if missing.is_empty() && extra.is_empty() {
        return;
    }
    let show = |t: &Triangle| {
        let v = t.1.map(|c| {
            let f: Vec<f32> = c[..8].iter().map(|&b| f32::from_bits(b)).collect();
            format!("\n    {f:?} {:?}", c[8].to_le_bytes())
        });
        format!("{}{}", t.0, v.concat())
    };
    panic!(
        "{what}: {} triangles, reference has {}; {} missing, {} extra\nmissing: {}\nextra: {}",
        ours.len(),
        theirs.len(),
        missing.len(),
        extra.len(),
        missing.first().map_or(String::new(), show),
        extra.first().map_or(String::new(), show),
    );
}

/// Flags of the reference's materials.
const CULLING: u8 = 1;
const CRACK: u8 = 2;
const TILEABLE: [u8; 2] = [0x20, 0x40];

fn our_material(k: &BufferKey, v: &Vertex, textures: &Textures) -> String {
    format!(
        "{} frames {} {} {:?} cull {} clamp {} {} crack {} overlay {}",
        textures.names[v.layer as usize & 0xFFFF],
        v.layer >> 16 & 0xFF,
        v.layer >> 24,
        k.material,
        k.backface_culling,
        k.clamp_u,
        k.clamp_v,
        k.crack,
        k.polygon_offset,
    )
}

fn sets(data: &mut Data) -> TextureSettings {
    TextureSettings {
        leaves_style: [LeavesStyle::Fancy, LeavesStyle::Simple, LeavesStyle::Opaque]
            [data.u8() as usize],
        world_aligned_mode: [
            WorldAlignMode::Disable,
            WorldAlignMode::Enable,
            WorldAlignMode::ForceSolid,
            WorldAlignMode::ForceNodebox,
        ][data.u8() as usize],
        autoscale_mode: [
            AutoscaleMode::Disable,
            AutoscaleMode::Enable,
            AutoscaleMode::Force,
        ][data.u8() as usize],
        node_texture_size: data.u16(),
        translucent_liquids: data.u8() != 0,
        connected_glass: data.u8() != 0,
        enable_minimap: true,
    }
}

#[test]
fn same_as_luanti() {
    let file = std::env::var("RUANTI_MESH_REFERENCE").unwrap_or_else(|_| {
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/reference.bin").to_string()
    });
    let file = std::fs::read(&file).unwrap_or_else(|e| panic!("{file}: {e}"));
    let data = &mut Data(&file);
    assert_eq!(data.take(8), b"MESHREF1");
    let defs = ruanti_proto::parse_node_defs(data.bytes()).unwrap();
    let meshes = (0..data.u32()).map(|_| {
        let name = data.string();
        let part = |data: &mut Data| {
            let texture_slot = data.u32();
            let (v, indices) = data.geometry().unwrap();
            MeshPart {
                texture_slot,
                positions: v.iter().map(|v| v.pos).collect(),
                normals: v.iter().map(|v| v.normal).collect(),
                uvs: v.iter().map(|v| v.uv).collect(),
                indices,
            }
        };
        let parts = (0..data.u32()).map(|_| part(data)).collect();
        (
            name,
            NodeMesh {
                parts,
                scale_by_bs: true,
            },
        )
    });
    let meshes = Meshes(meshes.collect());

    let mut count = (0, 0);
    let mut seen = std::collections::BTreeSet::new();
    for variant in 0..data.u32() {
        let settings = sets(data);
        let mut textures = Textures::default();
        let visuals = NodeVisuals::build(&defs, &settings, &mut textures, &meshes);
        // What a worker gets must do as well as the original.
        let visuals = {
            let copy = NodeVisuals::from_bytes(&visuals.to_bytes()).unwrap();
            assert!(copy == visuals);
            copy
        };
        for id in 0..data.u32() {
            let (drawtype, alpha) = (data.u8(), data.u8());
            let (solidness, visual_solidness, minimap) = (data.u8(), data.u8(), data.u32());
            let Some(def) = defs.try_get(id as u16) else {
                continue;
            };
            let v = visuals.get(id as u16);
            assert_eq!(v.drawtype as u8, drawtype, "{}", def.name);
            assert_eq!(v.alpha as u8, alpha, "{}", def.name);
            assert_eq!(v.solidness, solidness, "{}", def.name);
            assert_eq!(v.visual_solidness, visual_solidness, "{}", def.name);
            if v.drawtype != DrawType::Airlike {
                assert_eq!(v.minimap_color.0, minimap, "{}", def.name);
            }
        }
        let light = LightCurve {
            alpha: data.f32(),
            beta: data.f32(),
            boost: data.f32(),
            center: data.f32(),
            spread: data.f32(),
            gamma: data.f32(),
        }
        .table();
        for i in 0..data.u32() {
            let what = format!("variant {variant}, scene {i}");
            count.0 += scene(data, &defs, &visuals, &textures, light, &mut seen, &what);
        }
        count.1 += items(data, &defs, &visuals, &mut textures);
    }
    assert!(data.0.is_empty());
    let kinds = (0..).map_while(DrawType::from_u8).filter(|d| {
        !matches!(
            d,
            DrawType::AllFacesOptional | DrawType::GlasslikeFramedOptional
        )
    });
    for d in kinds {
        assert!(seen.contains(&(d as u8)), "no {d:?} in the scenes");
    }
    println!("{} triangles in scenes, {} in items", count.0, count.1);
}

fn scene(
    data: &mut Data,
    defs: &NodeDefs,
    visuals: &NodeVisuals,
    textures: &Textures,
    light: LightTable,
    seen: &mut std::collections::BTreeSet<u8>,
    what: &str,
) -> usize {
    let block = I16Vec3::from_array([0; 3].map(|_| data.u16() as i16));
    let (side, flags) = (data.u8(), data.u8());
    let crack = I16Vec3::from_array([0; 3].map(|_| data.u8() as i16));
    let mut input = MeshInput::from_fn(block, side, |_| {
        let (content, param1, param2) = (data.u16(), data.u8(), data.u8());
        seen.insert(visuals.get(content).drawtype as u8);
        MapNode {
            content,
            param1,
            param2,
        }
    });
    input.crack = (flags & 8 != 0).then_some(crack);
    let input = MeshInput::from_bytes(&input.to_bytes()).unwrap();
    let settings = MeshSettings {
        smooth_lighting: flags & 1 != 0,
        water_reflections: flags & 2 != 0,
        waving_water: flags & 4 != 0,
        light,
        ..Default::default()
    };
    let mesh = generate(&input, defs, visuals, &settings);

    let solid_sides = data.u8();
    for (side, theirs) in [3, 2, 1, 0, 5, 4].into_iter().enumerate() {
        let solid = visibility::is_solid_side(mesh.visibility, side);
        assert_eq!(solid, solid_sides >> theirs & 1 != 0, "{what}: side {side}");
    }
    let radius = data.f32();
    assert!(
        (mesh.radius - radius).abs() <= radius * 1e-6,
        "{what}: radius {} {radius}",
        mesh.radius
    );

    let mut theirs = Vec::new();
    let mut transparent = BlockMesh {
        center: mesh.center,
        ..Default::default()
    };
    for overlay in [false, true] {
        for _ in 0..data.u32() {
            let name = data.string();
            let (frames, ms) = (data.u16(), data.u16());
            let material = MaterialKind::from_u8(data.u8()).unwrap();
            let (flags, scale, sorted) = (data.u8(), data.u8(), data.u8() != 0);
            assert_eq!(sorted, material.is_transparent());
            let (vertices, indices) = data.geometry().unwrap();
            let length = if frames > 1 {
                (ms as u32 * 32 + 500) / 1000
            } else {
                0
            };
            let key = format!(
                "{name} frames {frames} {length} {material:?} cull {} clamp {} {} crack {} overlay {overlay}",
                flags & CULLING != 0,
                flags & TILEABLE[0] == 0,
                flags & TILEABLE[1] == 0,
                if flags & CRACK != 0 { scale } else { 0 },
            );
            theirs.extend(triangles(&vertices, &indices, |_| key.clone()));
            if sorted {
                let key = BufferKey {
                    material,
                    ..Default::default()
                };
                transparent.buffers.push(MeshBuffer {
                    key,
                    vertices,
                    indices,
                });
            }
        }
    }
    let ours = mesh.buffers.iter().flat_map(|b| {
        triangles(&b.vertices, &b.indices, |v| {
            our_material(&b.key, v, textures)
        })
    });
    let count = theirs.len();
    assert_same(ours.collect(), theirs, what);

    // Order of blended triangles, for two camera positions.
    let mut sorter = TransparentSorter::new(&transparent);
    for _ in 0..2 {
        let camera = data.vec3();
        let order: Vec<u32> = (0..data.u32()).map(|_| data.u32()).collect();
        let Some(sorter) = &mut sorter else {
            assert!(order.is_empty());
            continue;
        };
        let mut sorted = SortedTriangles::default();
        sorter.sort_transparent(camera, false, &mut sorted);
        let ours: Vec<(u32, &[u32; 3])> = (sorted.runs.iter())
            .flat_map(|r| {
                sorted.indices[r.start as usize..][..r.count as usize]
                    .as_chunks()
                    .0
                    .iter()
                    .map(|t| (r.buffer, t))
            })
            .collect();
        let all: Vec<(u32, &[u32; 3])> = (transparent.buffers.iter().enumerate())
            .flat_map(|(b, m)| m.indices.as_chunks().0.iter().map(move |t| (b as u32, t)))
            .collect();
        let theirs: Vec<_> = order.iter().map(|&i| all[i as usize]).collect();
        assert!(ours == theirs, "{what}: order from {camera}");
    }
    count
}

fn items(
    data: &mut Data,
    nodes: &NodeDefs,
    visuals: &NodeVisuals,
    textures: &mut Textures,
) -> usize {
    let defs = data.bytes();
    let items = ruanti_proto::parse_item_defs(defs, 53).unwrap();
    let mut count = 0;
    for _ in 0..data.u32() {
        let text = data.bytes();
        let stack = ruanti_proto::parse_item_string(text).unwrap();
        let what = String::from_utf8_lossy(text).into_owned();
        let look = ItemLook::new(&stack, &items, textures).unwrap();
        let mut compare = |ours: ItemMesh, data: &mut Data, what: String, textures: &Textures| {
            let mut theirs = Vec::new();
            let mut complete = true;
            for _ in 0..data.u32() {
                let name = data.string();
                let material = MaterialKind::from_u8(data.u8()).unwrap();
                let culling = data.u8() != 0;
                let Some((v, i)) = data.geometry() else {
                    complete = false;
                    continue;
                };
                theirs.extend(triangles(&v, &i, |_| {
                    format!("{name} {material:?} {culling}")
                }));
            }
            if !complete {
                return;
            }
            count += theirs.len();
            let ours = ours.buffers.iter().flat_map(|b| {
                let (k, m) = (&b.mesh.key, &b.mesh);
                triangles(&m.vertices, &m.indices, |v| {
                    let name = &textures.names[v.layer as usize & 0xFFFF];
                    format!("{name} {:?} {}", k.material, k.backface_culling)
                })
            });
            assert_same(ours.collect(), theirs, &what);
        };
        let ours = inventory_mesh(
            &look,
            &mut ItemContext {
                nodes,
                visuals,
                textures,
            },
        );
        compare(ours, data, format!("{what} in inventory"), textures);
        for use_wield_image in [true, false] {
            let context = &mut ItemContext {
                nodes,
                visuals,
                textures,
            };
            let ours = wield_mesh(&look, use_wield_image, context);
            let what = format!("{what} wielded, image {use_wield_image}");
            assert_eq!(ours.scale, data.vec3(), "{what}");
            compare(ours, data, what, textures);
        }
    }
    count
}

/// Positions relative to the first node, as the reference numbers them.
#[test]
fn snapshot_order() {
    let mut last = None;
    MeshInput::from_fn(I16Vec3::ZERO, 2, |p| {
        assert!(last.is_none_or(|l: IVec3| (l.z, l.y, l.x) < (p.z, p.y, p.x)));
        last = Some(p);
        MapNode::AIR
    });
    assert_eq!(last, Some(IVec3::new(2, 3, 2)));
}
