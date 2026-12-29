//! Luanti's `test_content_mapblock.cpp` and `test_mesh_compare.cpp`.
mod common;
use common::*;
use ruanti_mesh::*;
use ruanti_types::*;

const H: f32 = BS / 2.0;

fn face(normal: [f32; 3], corners: [([f32; 3], [f32; 2]); 4]) -> Quad {
    corners.map(|(p, uv)| vertex(p, normal, 0, uv))
}

fn zp() -> Quad {
    face(
        [0., 0., 1.],
        [
            ([-H, -H, H], [1., 1.]),
            ([H, -H, H], [0., 1.]),
            ([H, H, H], [0., 0.]),
            ([-H, H, H], [1., 0.]),
        ],
    )
}
fn yp() -> Quad {
    face(
        [0., 1., 0.],
        [
            ([-H, H, -H], [0., 1.]),
            ([-H, H, H], [0., 0.]),
            ([H, H, H], [1., 0.]),
            ([H, H, -H], [1., 1.]),
        ],
    )
}
fn xp() -> Quad {
    face(
        [1., 0., 0.],
        [
            ([H, -H, -H], [0., 1.]),
            ([H, H, -H], [0., 0.]),
            ([H, H, H], [1., 0.]),
            ([H, -H, H], [1., 1.]),
        ],
    )
}
fn zn() -> Quad {
    face(
        [0., 0., -1.],
        [
            ([-H, -H, -H], [0., 1.]),
            ([-H, H, -H], [0., 0.]),
            ([H, H, -H], [1., 0.]),
            ([H, -H, -H], [1., 1.]),
        ],
    )
}
fn yn() -> Quad {
    face(
        [0., -1., 0.],
        [
            ([-H, -H, -H], [0., 0.]),
            ([H, -H, -H], [1., 0.]),
            ([H, -H, H], [1., 1.]),
            ([-H, -H, H], [0., 1.]),
        ],
    )
}
fn xn() -> Quad {
    face(
        [-1., 0., 0.],
        [
            ([-H, -H, -H], [1., 1.]),
            ([-H, -H, H], [0., 1.]),
            ([-H, H, H], [0., 0.]),
            ([-H, H, -H], [1., 0.]),
        ],
    )
}

fn world() -> World {
    World {
        settings: MeshSettings {
            light: LightTable(std::array::from_fn(|i| i as u8 * 0x11)),
            ..Default::default()
        },
        fill: MapNode::AIR,
        ..Default::default()
    }
}

fn simple(w: &mut World, name: &str) -> u16 {
    w.add(name, DrawType::Normal, |f| {
        f.param_type = ParamType::None;
        f.alpha = AlphaMode::Opaque;
        f.tiles
            .iter_mut()
            .for_each(|t| t.name = format!("{name}.png"));
    })
}

fn liquid_source(w: &mut World, name: &str) -> u16 {
    let id = w.add(&format!("{name}_source"), DrawType::Liquid, |f| {
        f.alpha = AlphaMode::Blend;
        f.tiles
            .iter_mut()
            .for_each(|t| t.name = format!("{name}.png"));
        f.liquid_alternative_flowing_id = CONTENT_IGNORE;
    });
    w.defs.get_mut(id).unwrap().liquid_alternative_source_id = id;
    id
}

fn put(w: &mut World, at: [i32; 3], content: u16) {
    w.nodes.insert(
        at.into(),
        MapNode {
            content,
            param1: 0,
            param2: 0,
        },
    );
}

#[track_caller]
fn expect(w: &mut World, texture: &str, faces: &[Quad]) {
    let mesh = w.mesh();
    let [b] = &mesh.buffers[..] else {
        panic!("{} buffers", mesh.buffers.len())
    };
    assert!(b.vertices.iter().all(|v| w.texture(v) == texture));
    assert!(same_quads(&b.vertices, &b.indices, faces));
}

#[test]
fn simple_node() {
    let w = &mut world();
    let stone = simple(w, "stone");
    put(w, [0, 0, 0], stone);
    expect(w, "stone.png", &[xn(), xp(), yn(), yp(), zn(), zp()]);
}

#[test]
fn surrounded_node() {
    let w = &mut world();
    let (stone, wood) = (simple(w, "stone"), simple(w, "wood"));
    put(w, [0, 0, 0], stone);
    put(w, [1, 0, 0], wood);
    expect(w, "stone.png", &[xn(), yn(), yp(), zn(), zp()]);
}

#[test]
fn interliquid_same() {
    let w = &mut world();
    let water = liquid_source(w, "water");
    put(w, [0, 0, 0], water);
    put(w, [1, 0, 0], water);
    expect(w, "water.png", &[xn(), yn(), yp(), zn(), zp()]);
}

#[test]
fn interliquid_different() {
    let w = &mut world();
    let (water, lava) = (liquid_source(w, "water"), liquid_source(w, "lava"));
    put(w, [0, 0, 0], water);
    put(w, [0, 0, 1], lava);
    expect(w, "water.png", &[xn(), xp(), yn(), yp(), zn(), zp()]);
}

const ZERO: [f32; 2] = [0.0; 2];

#[test]
fn compare_triangles() {
    let a = vertex([1., 0., 0.], [3., 0., 0.], 1, ZERO);
    let b = vertex([0., 1., 0.], [2., 0., 0.], 2, ZERO);
    let c = vertex([0., 0., 1.], [1., 0., 0.], 3, ZERO);
    assert!(same_triangles(&[a, b, c], &[0, 1, 2], &[[c, a, b]]));
    assert!(same_triangles(&[a, b, c], &[2, 0, 1], &[[c, a, b]]));
    assert!(!same_triangles(&[a, b, c], &[0, 2, 1], &[[c, a, b]]));
    assert!(same_triangles(&[c, b, a], &[0, 1, 2], &[[c, b, a]]));
    assert!(!same_triangles(&[a, b, c], &[0, 1, 2], &[[c, b, a]]));
}

#[test]
fn compare_quads() {
    let q = [
        vertex([1., 0., 0.], [3., 0., 0.], 1, ZERO),
        vertex([0., 1., 0.], [2., 0., 0.], 2, ZERO),
        vertex([0., 0., 1.], [1., 0., 0.], 3, ZERO),
        vertex([1., -1., 1.], [4., 0., 0.], 4, ZERO),
    ];
    for indices in [
        [0, 1, 2, 0, 2, 3],
        [2, 3, 0, 1, 2, 0],
        [2, 3, 1, 0, 1, 3],
        [3, 0, 1, 1, 2, 3],
    ] {
        assert!(same_quads(&q, &indices, &[q]), "{indices:?}");
    }
    assert!(!same_quads(&q, &[0, 1, 2, 1, 2, 3], &[q]));
}
