//! Meshes for the simple object visuals, in BS units. The visuals `item` and `wielditem` are in
//! [`crate::item`], and `mesh` needs a model.
//!
//! The parts name the object's texture they show. Vertices are white; light is up to the shader.
use crate::generate::single_node;
use crate::visuals::{MeshPart, NodeVisuals, still_material};
use glam::{Vec2, Vec3};
use ruanti_types::{BS, MapNode, MeshBuffer, NodeDefs};

const QUAD: [u32; 6] = [0, 1, 2, 2, 3, 0];

fn part(slot: u32, positions: [Vec3; 4], normal: Vec3, uvs: [(f32, f32); 4]) -> MeshPart {
    MeshPart {
        texture_slot: slot,
        positions: positions.to_vec(),
        normals: vec![normal; 4],
        uvs: uvs.map(Vec2::from).to_vec(),
        indices: QUAD.to_vec(),
    }
}

/// Visual `cube`: one node in size, to be scaled by the visual size. The textures are for +Y, -Y,
/// +X, -X, +Z and -Z.
pub fn cube() -> [MeshPart; 6] {
    /// Signs of the corners' coordinates, normal and uvs.
    type Face = ([[i8; 3]; 4], [i8; 3], [(f32, f32); 4]);
    #[rustfmt::skip]
    const FACES: [Face; 6] = [
        ([[-1, 1, -1], [-1, 1, 1], [1, 1, 1], [1, 1, -1]], [0, 1, 0],
            [(0., 1.), (0., 0.), (1., 0.), (1., 1.)]),
        ([[-1, -1, -1], [1, -1, -1], [1, -1, 1], [-1, -1, 1]], [0, -1, 0],
            [(0., 0.), (1., 0.), (1., 1.), (0., 1.)]),
        ([[1, -1, -1], [1, 1, -1], [1, 1, 1], [1, -1, 1]], [1, 0, 0],
            [(0., 1.), (0., 0.), (1., 0.), (1., 1.)]),
        ([[-1, -1, -1], [-1, -1, 1], [-1, 1, 1], [-1, 1, -1]], [-1, 0, 0],
            [(1., 1.), (0., 1.), (0., 0.), (1., 0.)]),
        ([[-1, -1, 1], [1, -1, 1], [1, 1, 1], [-1, 1, 1]], [0, 0, 1],
            [(1., 1.), (0., 1.), (0., 0.), (1., 0.)]),
        ([[-1, -1, -1], [-1, 1, -1], [1, 1, -1], [1, -1, -1]], [0, 0, -1],
            [(0., 1.), (0., 0.), (1., 0.), (1., 1.)]),
    ];
    let v = |c: [i8; 3]| Vec3::from_array(c.map(f32::from));
    std::array::from_fn(|i| {
        let (corners, normal, uvs) = FACES[i];
        part(i as u32, corners.map(|c| v(c) * (BS / 2.0)), v(normal), uvs)
    })
}

/// Visual `upright_sprite`: front (+Z) and back. Slot 1 falls back to the first texture if the
/// object has only one. Players stand on their origin, other objects are centred on it.
pub fn upright_sprite(size: Vec2, is_player: bool) -> [MeshPart; 2] {
    let (dx, dy) = (BS * size.x / 2.0, BS * size.y / 2.0);
    let up = if is_player { dy } else { 0.0 };
    let v = |x: f32, y: f32| Vec3::new(x, y + up, 0.0);
    let uvs = [(1., 1.), (0., 1.), (0., 0.), (1., 0.)];
    [
        part(
            0,
            [v(-dx, -dy), v(dx, -dy), v(dx, dy), v(-dx, dy)],
            Vec3::Z,
            uvs,
        ),
        part(
            1,
            [v(dx, -dy), v(-dx, -dy), v(-dx, dy), v(dx, dy)],
            Vec3::NEG_Z,
            uvs,
        ),
    ]
}

/// Visual `sprite`: facing -Z. The renderer has to turn it the way the camera looks, every frame.
pub fn sprite(size: Vec2) -> MeshPart {
    let (x, y) = (BS * size.x / 2.0, BS * size.y / 2.0);
    let corners = [(x, -y), (x, y), (-x, y), (-x, -y)].map(|(x, y)| Vec3::new(x, y, 0.0));
    MeshPart {
        indices: vec![0, 2, 1, 0, 3, 2],
        ..part(
            0,
            corners,
            Vec3::NEG_Z,
            [(1., 1.), (1., 0.), (0., 0.), (0., 1.)],
        )
    }
}

/// Visual `node`, to be scaled by the visual size. Vertices carry the tile and node colours.
pub fn node(node: MapNode, defs: &NodeDefs, visuals: &NodeVisuals) -> Vec<MeshBuffer> {
    let v = visuals.get(node.content);
    let mut out = Vec::new();
    for (layer, list) in single_node(node, defs, visuals, false)
        .layers
        .into_iter()
        .enumerate()
    {
        for mut b in list {
            b.mesh.key.material = still_material(v.alpha, layer == 1);
            let color = b
                .own_color
                .unwrap_or(v.node_color(node.param2))
                .with_alpha(255)
                .rgba();
            b.mesh.vertices.iter_mut().for_each(|v| v.color = color);
            out.push(b.mesh);
        }
    }
    out
}
