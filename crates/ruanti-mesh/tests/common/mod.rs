//! A small world to mesh: node types made on the spot, textures without pixels.
#![allow(dead_code)]
use ruanti_mesh::*;
use ruanti_types::*;
use std::collections::HashMap;

/// Every texture is 16x16 unless listed, and layers count up from 0 in `names`.
#[derive(Default)]
pub struct Textures {
    pub names: Vec<String>,
    pub images: HashMap<String, Image>,
}

impl TextureProvider for Textures {
    fn size(&mut self, name: &str) -> Option<UVec2> {
        Some(self.images.get(name).map_or(UVec2::splat(16), |i| i.size))
    }
    fn load(&mut self, frames: &[String]) -> Option<TextureRef> {
        let n = frames.len();
        let i = self
            .names
            .windows(n)
            .position(|w| w == frames)
            .unwrap_or_else(|| {
                self.names.extend_from_slice(frames);
                self.names.len() - n
            });
        Some(TextureRef {
            array: 0,
            layer: i as u16,
        })
    }
    fn image(&mut self, name: &str) -> Option<Image> {
        self.images.get(name).cloned()
    }
    fn average_color(&mut self, _: &str) -> Option<Color> {
        None
    }
}

pub struct World {
    pub defs: NodeDefs,
    pub textures: Textures,
    pub meshes: HashMap<String, NodeMesh>,
    pub settings: MeshSettings,
    pub look: TextureSettings,
    pub nodes: HashMap<IVec3, MapNode>,
    /// Everywhere else.
    pub fill: MapNode,
    pub side: u8,
    pub crack: Option<I16Vec3>,
}

struct Meshes<'a>(&'a HashMap<String, NodeMesh>);

impl MeshProvider for Meshes<'_> {
    fn mesh(&self, name: &str) -> Option<NodeMesh> {
        self.0.get(name).cloned()
    }
}

impl Default for World {
    /// A single node in air with flat, full daylight.
    fn default() -> Self {
        World {
            defs: NodeDefs::default(),
            textures: Textures::default(),
            meshes: HashMap::new(),
            settings: MeshSettings {
                smooth_lighting: false,
                ..Default::default()
            },
            look: TextureSettings::default(),
            nodes: HashMap::new(),
            fill: MapNode {
                param1: 0x0F,
                ..MapNode::AIR
            },
            side: 1,
            crack: None,
        }
    }
}

impl World {
    /// Registers a node type with the textures `name_0.png` to `name_5.png`. It lets light pass
    /// unless it is a full cube.
    pub fn add(
        &mut self,
        name: &str,
        drawtype: DrawType,
        change: impl FnOnce(&mut NodeDef),
    ) -> u16 {
        let id = (0..).find(|&i| self.defs.try_get(i).is_none()).unwrap();
        let mut def = NodeDef {
            name: name.into(),
            drawtype,
            param_type: ParamType::Light,
            light_propagates: drawtype != DrawType::Normal,
            alpha: AlphaMode::Clip,
            ..Default::default()
        };
        for (i, t) in def.tiles.iter_mut().enumerate() {
            t.name = format!("{name}_{i}.png");
        }
        change(&mut def);
        self.defs.insert(id, def);
        id
    }

    pub fn put(&mut self, at: [i32; 3], content: u16, param2: u8) {
        self.nodes.insert(
            at.into(),
            MapNode {
                content,
                param1: 0x0F,
                param2,
            },
        );
    }

    pub fn visuals(&mut self) -> NodeVisuals {
        NodeVisuals::build(
            &self.defs,
            &self.look,
            &mut self.textures,
            &Meshes(&self.meshes),
        )
    }

    pub fn input(&self) -> MeshInput {
        let mut input = MeshInput::from_fn(I16Vec3::ZERO, self.side, |p| {
            self.nodes.get(&p).copied().unwrap_or(self.fill)
        });
        input.crack = self.crack;
        input
    }

    pub fn mesh(&mut self) -> BlockMesh {
        let visuals = self.visuals();
        generate(&self.input(), &self.defs, &visuals, &self.settings)
    }

    /// Puts a single node in the middle and returns its mesh.
    pub fn show(&mut self, content: u16, param2: u8) -> BlockMesh {
        self.put([0, 0, 0], content, param2);
        self.mesh()
    }

    /// Name of the first texture of a vertex.
    pub fn texture(&self, v: &Vertex) -> &str {
        &self.textures.names[v.layer as usize & 0xFFFF]
    }
}

/// All faces as `(vertices, texture layer)`, in drawing order. Everything but meshes is quads.
pub fn quads(mesh: &BlockMesh) -> Vec<[Vertex; 4]> {
    let quads = |b: &MeshBuffer| {
        assert_eq!(b.vertices.len() / 4 * 6, b.indices.len());
        b.vertices.as_chunks().0.to_vec()
    };
    mesh.buffers.iter().flat_map(quads).collect()
}

pub fn positions(q: &[Vertex; 4]) -> [Vec3; 4] {
    q.map(|v| v.pos)
}

pub fn uvs(q: &[Vertex; 4]) -> [Vec2; 4] {
    q.map(|v| v.uv)
}

#[track_caller]
pub fn assert_near(ours: &[Vec3], expected: &[[f32; 3]]) {
    assert_eq!(ours.len(), expected.len());
    for (a, b) in ours.iter().zip(expected) {
        assert!(
            a.distance(Vec3::from_array(*b)) < 1e-4,
            "{ours:?}\nexpected {expected:?}"
        );
    }
}

/// A vertex as Luanti's tests write it: position, normal, colour, texture coordinates.
pub fn vertex(pos: [f32; 3], normal: [f32; 3], color: u32, uv: [f32; 2]) -> Vertex {
    let color = color.to_le_bytes();
    Vertex {
        pos: pos.into(),
        normal: normal.into(),
        uv: uv.into(),
        color,
        layer: 0,
    }
}

pub type Triangle = [Vertex; 3];
pub type Quad = [Vertex; 4];

fn order(v: &Vertex) -> [f32; 9] {
    let (p, n, uv) = (v.pos, v.normal, v.uv);
    // Adding zero turns -0 into 0.
    [
        p.x,
        p.y,
        p.z,
        n.x,
        n.y,
        n.z,
        uv.x,
        uv.y,
        u32::from_le_bytes(v.color) as f32,
    ]
    .map(|v| v + 0.0)
}

type Key = [[u32; 9]; 3];

/// Starts with the smallest vertex but keeps the winding.
fn canonical(t: &Triangle) -> Key {
    let k = t.map(|v| order(&v).map(f32::to_bits));
    let first = (0..3).min_by_key(|&i| k[i]).unwrap();
    [k[first], k[(first + 1) % 3], k[(first + 2) % 3]]
}

fn expand(vertices: &[Vertex], indices: &[u32]) -> Vec<Key> {
    let (triangles, rest) = indices.as_chunks::<3>();
    assert!(rest.is_empty());
    let mut out: Vec<Key> = triangles
        .iter()
        .map(|t| canonical(&t.map(|i| vertices[i as usize])))
        .collect();
    out.sort();
    out
}

pub fn same_triangles(vertices: &[Vertex], indices: &[u32], expected: &[Triangle]) -> bool {
    let mut expected: Vec<Key> = expected.iter().map(canonical).collect();
    expected.sort();
    expand(vertices, indices) == expected
}

/// Quads can be split along either diagonal.
pub fn same_quads(vertices: &[Vertex], indices: &[u32], expected: &[Quad]) -> bool {
    let mut parts = HashMap::new();
    for (i, q) in expected.iter().enumerate() {
        for (part, [a, b, c]) in [[0, 1, 2], [0, 2, 3], [0, 1, 3], [1, 2, 3]]
            .iter()
            .enumerate()
        {
            parts.insert(canonical(&[q[*a], q[*b], q[*c]]), (i, part));
        }
    }
    let mut seen = vec![[0; 4]; expected.len()];
    for t in expand(vertices, indices) {
        let Some(&(quad, part)) = parts.get(&t) else {
            return false;
        };
        seen[quad][part] += 1;
    }
    seen.iter()
        .all(|s| *s == [1, 1, 0, 0] || *s == [0, 0, 1, 1])
}
