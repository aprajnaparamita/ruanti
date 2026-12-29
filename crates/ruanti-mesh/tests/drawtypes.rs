//! Every drawtype with values worked out by hand from Luanti's `content_mapblock.cpp`.
//! `reference.rs` covers the combinations.
mod common;
use common::*;
use ruanti_mesh::*;
use ruanti_types::*;

/// Full daylight, unshaded, and on the sides of a node.
const LIT: [u8; 4] = [127, 127, 127, 255];
const LIT_X: [u8; 4] = [85, 85, 85, 255];
const LIT_Z: [u8; 4] = [106, 106, 106, 255];
const LIT_DOWN: [u8; 4] = [57, 57, 57, 255];

fn textures(w: &World, mesh: &BlockMesh) -> Vec<String> {
    quads(mesh)
        .iter()
        .map(|q| w.texture(&q[0]).to_string())
        .collect()
}

#[track_caller]
fn assert_uvs(q: &[Vertex; 4], expected: [[f32; 2]; 4]) {
    let near = uvs(q)
        .iter()
        .zip(expected)
        .all(|(a, b)| a.distance(b.into()) < 1e-5);
    assert!(near, "{:?}\nexpected {expected:?}", uvs(q));
}

#[test]
fn normal() {
    let w = &mut World::default();
    let id = w.add("a", DrawType::Normal, |_| {});
    let mesh = w.show(id, 0);
    let q = quads(&mesh);
    assert_eq!(
        textures(w, &mesh),
        [
            "a_0.png", "a_1.png", "a_2.png", "a_3.png", "a_4.png", "a_5.png"
        ]
    );
    let colors: Vec<_> = q.iter().map(|q| q[0].color).collect();
    assert_eq!(colors, [LIT, LIT_DOWN, LIT_X, LIT_X, LIT_Z, LIT_Z]);
    let normals: Vec<_> = q.iter().map(|q| q[0].normal).collect();
    assert_eq!(
        normals,
        [
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Z,
            Vec3::NEG_Z
        ]
    );
    assert_near(
        &positions(&q[0]),
        &[[-5., 5., 5.], [5., 5., 5.], [5., 5., -5.], [-5., 5., -5.]],
    );
    assert_uvs(&q[0], [[0., 0.], [1., 0.], [1., 1.], [0., 1.]]);
    assert_eq!(mesh.radius, 75f32.sqrt());
}

#[test]
fn facedir_turns_tiles() {
    let w = &mut World::default();
    let id = w.add("a", DrawType::Normal, |f| {
        f.param_type_2 = ParamType2::FaceDir
    });
    let mesh = w.show(id, 1);
    assert_eq!(
        textures(w, &mesh),
        [
            "a_0.png", "a_1.png", "a_4.png", "a_5.png", "a_3.png", "a_2.png"
        ]
    );
    // The top turns by 270 degrees, the bottom by 90.
    let q = quads(&mesh);
    assert_uvs(&q[0], [[0., 1.], [0., 0.], [1., 0.], [1., 1.]]);
    assert_eq!(uvs(&q[2]), uvs(&quads(&w.show(id, 0))[2]));
}

#[test]
fn airlike() {
    let w = &mut World::default();
    let id = w.add("a", DrawType::Airlike, |_| {});
    assert!(w.show(id, 0).buffers.is_empty());
}

fn liquid(w: &mut World, waving: u8) -> [u16; 2] {
    let ids = [DrawType::Liquid, DrawType::FlowingLiquid].map(|d| {
        w.add(&format!("water{}", d as u8), d, |f| {
            f.alpha = AlphaMode::Blend;
            f.waving = waving;
            f.liquid_range = 8;
            f.special_tiles[0].name = "top.png".into();
            f.special_tiles[1].name = "side.png".into();
        })
    });
    for id in ids {
        let f = w.defs.get_mut(id).unwrap();
        [
            f.liquid_alternative_source_id,
            f.liquid_alternative_flowing_id,
        ] = ids;
    }
    ids
}

#[test]
fn liquid_source() {
    let w = &mut World::default();
    let [source, flowing] = liquid(w, 3);
    let stone = w.add("stone", DrawType::Normal, |_| {});
    let mesh = w.show(source, 0);
    assert_eq!(quads(&mesh).len(), 6);
    let key = &mesh.buffers[0].key;
    assert_eq!(key.material, MaterialKind::WavingLiquidTransparent);
    // No face towards its own kind nor towards a solid node.
    w.put([1, 0, 0], flowing, 0);
    w.put([0, 1, 0], stone, 0);
    assert_eq!(quads(&w.mesh()).len(), 4);
    // Waves would show the missing top.
    w.settings.waving_water = true;
    assert_eq!(quads(&w.mesh()).len(), 5);
}

#[test]
fn flowing_liquid() {
    let w = &mut World::default();
    let [source, flowing] = liquid(w, 0);
    // Alone, it is as flat as it gets: 0.2 above the ground.
    let mesh = w.show(flowing, 7);
    assert_eq!(
        textures(w, &mesh),
        ["side.png"; 4]
            .into_iter()
            .chain(["top.png"; 2])
            .collect::<Vec<_>>()
    );
    assert_eq!(
        mesh.buffers[0].key.material,
        MaterialKind::LiquidTransparent
    );
    let q = quads(&mesh);
    assert_near(
        &positions(&q[0]),
        &[
            [5., -5., 5.],
            [5., -5., -5.],
            [5., -4.8, -5.],
            [5., -4.8, 5.],
        ],
    );
    assert_near(
        &positions(&q[4]),
        &[
            [-5., -4.8, 5.],
            [5., -4.8, 5.],
            [5., -4.8, -5.],
            [-5., -4.8, -5.],
        ],
    );
    assert_near(
        &positions(&q[5]),
        &[
            [-5., -5., -5.],
            [5., -5., -5.],
            [5., -5., 5.],
            [-5., -5., 5.],
        ],
    );
    // Next to a source, that side reaches the top.
    w.put([1, 0, 0], source, 0);
    let q = quads(&w.mesh());
    assert_eq!(q.len(), 5);
    assert_near(
        &positions(&q[3]),
        &[
            [-5., -4.8, 5.],
            [5., 5., 5.],
            [5., 5., -5.],
            [-5., -4.8, -5.],
        ],
    );
    // With more of it above there is no surface, and the sides go all the way up.
    w.put([0, 1, 0], flowing, 0);
    let q = quads(&w.mesh());
    assert_eq!(q.len(), 5);
    assert!(q[1].iter().any(|v| v.pos.y == 5.0));
}

#[test]
fn glasslike() {
    let w = &mut World::default();
    let id = w.add("glass", DrawType::Glasslike, |_| {});
    let mesh = w.show(id, 0);
    let q = quads(&mesh);
    // In the order +Z, +Y, +X, -Z, -Y, -X, and always the first tile.
    let normals: Vec<_> = q.iter().map(|q| q[0].normal).collect();
    assert_eq!(
        normals,
        [
            Vec3::Z,
            Vec3::Y,
            Vec3::X,
            Vec3::NEG_Z,
            Vec3::NEG_Y,
            Vec3::NEG_X
        ]
    );
    assert_eq!(textures(w, &mesh), ["glass_0.png"; 6]);
    assert_near(
        &positions(&q[3]),
        &[
            [-5., 5., -5.],
            [5., 5., -5.],
            [5., -5., -5.],
            [-5., -5., -5.],
        ],
    );
    w.put([1, 0, 0], id, 0);
    assert_eq!(quads(&w.mesh()).len(), 5);
}

#[test]
fn framed_glass() {
    let w = &mut World::default();
    w.look.connected_glass = true;
    let id = w.add("glass", DrawType::GlasslikeFramedOptional, |f| {
        f.param_type_2 = ParamType2::GlasslikeLiquidLevel;
        f.special_tiles[0].name = "liquid.png".into();
    });
    // Twelve edges of six faces each, and six panes.
    let mesh = w.show(id, 0);
    let q = quads(&mesh);
    assert_eq!(q.len(), 12 * 6 + 6);
    assert_near(
        &positions(&q[0]),
        &[[4.38, 5., 5.], [5., 5., 5.], [5., 5., -5.], [4.38, 5., -5.]],
    );
    assert!(positions(&q[72]).iter().all(|p| (p.z - 4.97).abs() < 1e-5));
    assert_eq!(
        [w.texture(&q[0][0]), w.texture(&q[72][0])],
        ["glass_0.png", "glass_1.png"]
    );
    // A neighbour takes away the four edges and the pane between the two.
    w.put([1, 0, 0], id, 0);
    assert_eq!(quads(&w.mesh()).len(), 8 * 6 + 5);
    // Unless param2 says not to merge sideways.
    assert_eq!(quads(&w.show(id, 128)).len(), 78);
    // Half full of liquid.
    w.nodes.clear();
    let mesh = w.show(id, 21);
    let q = quads(&mesh);
    assert_eq!(q.len(), 84);
    assert_eq!(w.texture(&q[83][0]), "liquid.png");
    let top = 4.38 * (21.0 / 63.0 * 2.0 - 1.0);
    assert_near(
        &positions(&q[78]),
        &[
            [-4.38, top, 4.38],
            [4.38, top, 4.38],
            [4.38, top, -4.38],
            [-4.38, top, -4.38],
        ],
    );
    // The setting is off by default.
    w.look.connected_glass = false;
    assert_eq!(quads(&w.show(id, 0)).len(), 6);
}

#[test]
fn leaves() {
    let w = &mut World::default();
    let id = w.add("leaf", DrawType::AllFacesOptional, |f| {
        f.waving = 1;
        f.special_tiles[0].name = "simple.png".into();
    });
    w.put([0, 1, 0], id, 0);
    // All faces, even between leaves.
    let mesh = w.show(id, 0);
    assert_eq!(quads(&mesh).len(), 6);
    assert_eq!(mesh.buffers[0].key.material, MaterialKind::WavingLeaves);
    w.look.leaves_style = LeavesStyle::Simple;
    let mesh = w.mesh();
    assert_eq!(textures(w, &mesh), ["simple.png"; 5]);
    // Waving leaves stay whole when opaque, others become solid.
    w.look.leaves_style = LeavesStyle::Opaque;
    let mesh = w.mesh();
    assert_eq!(quads(&mesh).len(), 6);
    assert_eq!(textures(w, &mesh)[0], "leaf_0.png^[noalpha");
    w.defs.get_mut(id).unwrap().waving = 0;
    assert_eq!(quads(&w.mesh()).len(), 5);
}

#[test]
fn torchlike() {
    let w = &mut World::default();
    let id = w.add("torch", DrawType::Torchlike, |f| {
        f.param_type_2 = ParamType2::WallMounted
    });
    let d = 5.0 * 0.5f32.sqrt();
    // On the floor, on the ceiling, on the wall at +X.
    let floor = w.show(id, 1);
    assert_eq!(textures(w, &floor), ["torch_0.png"]);
    let q = &quads(&floor)[0];
    assert_near(
        &positions(q),
        &[[-d, 5., -d], [d, 5., d], [d, -5., d], [-d, -5., -d]],
    );
    // Not shaded by direction, and seen from both sides.
    assert_eq!((q[0].normal, q[0].color), (Vec3::ZERO, LIT));
    assert!(!floor.buffers[0].key.backface_culling);
    let ceiling = w.show(id, 0);
    assert_eq!(textures(w, &ceiling), ["torch_1.png"]);
    assert_near(
        &positions(&quads(&ceiling)[0]),
        &[[-d, 5., d], [d, 5., -d], [d, -5., -d], [-d, -5., d]],
    );
    let wall = w.show(id, 2);
    assert_eq!(textures(w, &wall), ["torch_2.png"]);
    assert_near(
        &positions(&quads(&wall)[0]),
        &[[-5., 5., 0.], [5., 5., 0.], [5., -5., 0.], [-5., -5., 0.]],
    );
}

#[test]
fn signlike() {
    let w = &mut World::default();
    let id = w.add("sign", DrawType::Signlike, |f| {
        f.param_type_2 = ParamType2::WallMounted
    });
    // One sixteenth from what it hangs on.
    let wall = quads(&w.show(id, 2));
    assert_near(
        &positions(&wall[0]),
        &[
            [4.375, 5., 5.],
            [4.375, 5., -5.],
            [4.375, -5., -5.],
            [4.375, -5., 5.],
        ],
    );
    let floor = quads(&w.show(id, 1));
    assert_near(
        &positions(&floor[0]),
        &[
            [5., -4.375, 5.],
            [5., -4.375, -5.],
            [-5., -4.375, -5.],
            [-5., -4.375, 5.],
        ],
    );
}

#[test]
fn plantlike() {
    let w = &mut World::default();
    let id = w.add("plant", DrawType::Plantlike, |f| {
        f.param_type_2 = ParamType2::MeshOptions;
        f.waving = 1;
    });
    let mesh = w.show(id, 0);
    assert_eq!(mesh.buffers[0].key.material, MaterialKind::WavingPlants);
    let q = quads(&mesh);
    let (sin, cos) = 46f32.to_radians().sin_cos();
    let (x, z) = (5.0 * cos, 5.0 * sin);
    assert_near(
        &positions(&q[0]),
        &[[-x, 5., -z], [x, 5., z], [x, -5., z], [-x, -5., -z]],
    );
    // The styles: X, +, star, #, and # that leans outwards.
    let count = [0, 1, 2, 3, 4].map(|style| quads(&w.show(id, style)).len());
    assert_eq!(count, [2, 2, 3, 4, 4]);
    // Larger by the square root of 2, upwards.
    assert_eq!(quads(&w.show(id, 16))[0][0].pos.y, 9.1421);
    // Random offsets stay the same, and small.
    let moved = quads(&w.show(id, 8 + 32));
    assert_eq!(moved, quads(&w.show(id, 8 + 32)));
    let shift = moved[0][0].pos - q[0][0].pos;
    assert!(shift.x.abs() < 1.451 && shift.z.abs() < 1.451 && (-1.25..=0.0).contains(&shift.y));
}

#[test]
fn leveled_plant() {
    let w = &mut World::default();
    let id = w.add("kelp", DrawType::Plantlike, |f| {
        f.param_type_2 = ParamType2::Leveled
    });
    let q = &quads(&w.show(id, 32))[0];
    assert_eq!((q[0].pos.y, q[3].pos.y), (15.0, -5.0));
    assert_uvs(q, [[0., 0.], [1., 0.], [1., 2.], [0., 2.]]);
}

#[test]
fn rooted_plant() {
    let w = &mut World::default();
    let id = w.add("coral", DrawType::PlantlikeRooted, |f| {
        f.special_tiles[0].name = "top.png".into()
    });
    let mesh = w.show(id, 0);
    let names = textures(w, &mesh);
    assert_eq!(names.len(), 8);
    assert_eq!(names[6..], ["top.png"; 2]);
    let q = quads(&mesh);
    assert_eq!((q[6][0].pos.y, q[6][3].pos.y), (15.0, 5.0));
    // The light is that of the node above.
    w.nodes.insert(
        IVec3::Y,
        MapNode {
            param1: 0,
            ..MapNode::AIR
        },
    );
    assert_eq!(quads(&w.mesh())[6][0].color, [0; 4]);
}

#[test]
fn firelike() {
    let w = &mut World::default();
    let id = w.add("fire", DrawType::Firelike, |_| {});
    let stone = w.add("stone", DrawType::Normal, |_| {});
    // Nothing around: four leaning flames and a cross.
    let q = quads(&w.show(id, 0));
    assert_eq!(q.len(), 6);
    let (sin, cos) = 10f32.to_radians().sin_cos();
    let (y, z) = (5.0 * cos, 4.0 - 5.0 * sin);
    assert_near(&positions(&q[0])[..2], &[[-5., y, z], [5., y, z]]);
    // Only at the wall that it burns on.
    w.put([1, 0, 0], stone, 0);
    assert_eq!(quads(&w.mesh()).len(), 1);
    w.nodes.remove(&IVec3::X);
    w.put([0, 1, 0], stone, 0);
    assert_eq!(quads(&w.mesh()).len(), 4);
}

#[test]
fn fencelike() {
    let w = &mut World::default();
    let id = w.add("fence", DrawType::Fencelike, |_| {});
    let q = quads(&w.show(id, 0));
    assert_eq!(q.len(), 6);
    assert_near(
        &positions(&q[0]),
        &[
            [-1.25, 5., 1.25],
            [1.25, 5., 1.25],
            [1.25, 5., -1.25],
            [-1.25, 5., -1.25],
        ],
    );
    // The post's texture is turned: u is 1 - v of the table.
    assert_uvs(&q[2], [[1., 0.], [1., 0.25], [0., 0.25], [0., 0.]]);
    // Two bars towards +X; those towards -X belong to the other fence.
    w.put([1, 0, 0], id, 0);
    let q = quads(&w.mesh());
    assert_eq!(q.len(), 18);
    assert_near(
        &positions(&q[6]),
        &[
            [1.25, 3.125, 0.625],
            [8.75, 3.125, 0.625],
            [8.75, 3.125, -0.625],
            [1.25, 3.125, -0.625],
        ],
    );
    w.nodes.remove(&IVec3::X);
    w.put([-1, 0, 0], id, 0);
    assert_eq!(quads(&w.mesh()).len(), 6);
}

#[test]
fn raillike() {
    let w = &mut World::default();
    let id = w.add("rail", DrawType::Raillike, |_| {});
    let show = |w: &mut World, around: &[[i32; 3]]| {
        w.nodes.clear();
        around.iter().for_each(|&p| w.put(p, id, 0));
        let mesh = w.show(id, 0);
        (
            w.texture(&mesh.buffers[0].vertices[0]).to_string(),
            positions(&quads(&mesh)[0]),
        )
    };
    let y = -5.0 + 10.0 / 64.0;
    let (name, p) = show(w, &[]);
    assert_eq!(name, "rail_0.png");
    assert_near(
        &p,
        &[[-5., y, 5.], [5., y, 5.], [5., y, -5.], [-5., y, -5.]],
    );
    // Along X, turned by 90 degrees.
    let (name, p) = show(w, &[[1, 0, 0], [-1, 0, 0]]);
    assert_eq!(name, "rail_0.png");
    assert_near(&p[..1], &[[-5., y, -5.]]);
    assert_eq!(show(w, &[[1, 0, 0], [0, 0, 1]]).0, "rail_1.png");
    assert_eq!(show(w, &[[1, 0, 0], [0, 0, 1], [-1, 0, 0]]).0, "rail_2.png");
    assert_eq!(
        show(w, &[[1, 0, 0], [0, 0, 1], [-1, 0, 0], [0, 0, -1]]).0,
        "rail_3.png"
    );
    // Up a slope towards +Z.
    let (name, p) = show(w, &[[0, 1, 1]]);
    assert_eq!(name, "rail_0.png");
    assert_near(
        &p,
        &[
            [-5., y + 10., 5.],
            [5., y + 10., 5.],
            [5., y, -5.],
            [-5., y, -5.],
        ],
    );
}

fn slab() -> NodeBox {
    NodeBox::Fixed(vec![Aabb::new(Vec3::splat(-5.0), Vec3::new(5.0, 0.0, 5.0))])
}

#[test]
fn nodebox() {
    let w = &mut World::default();
    let id = w.add("slab", DrawType::NodeBox, |f| {
        f.node_box = slab();
        f.alpha = AlphaMode::Opaque;
    });
    let q = quads(&w.show(id, 0));
    assert_eq!(q.len(), 6);
    assert_near(
        &positions(&q[0]),
        &[[-5., 0., 5.], [5., 0., 5.], [5., 0., -5.], [-5., 0., -5.]],
    );
    // The side shows the lower half of the texture.
    assert_uvs(
        &q[2],
        [[1., 0.5], [0., 0.5], [0., 1.], [1., 1.]].map(|[u, v]| [1.0 - u, v]),
    );
    // Faces to the same kind of node go away where the box spans the node, and all faces to a
    // solid node that touch it.
    let stone = w.add("stone", DrawType::Normal, |_| {});
    w.put([1, 0, 0], id, 0);
    w.put([0, -1, 0], stone, 0);
    assert_eq!(quads(&w.mesh()).len(), 4);
}

#[test]
fn leveled_box() {
    let w = &mut World::default();
    let snow = w.add("snow", DrawType::NodeBox, |f| {
        f.node_box = NodeBox::Leveled(vec![Aabb::new(Vec3::splat(-5.0), Vec3::splat(5.0))]);
        f.param_type_2 = ParamType2::Leveled;
        f.leveled_max = 127;
    });
    // Sixteen out of 64.
    assert_near(
        &positions(&quads(&w.show(snow, 16))[0])[..1],
        &[[-5., -2.5, 5.]],
    );
}

#[test]
fn blended_boxes_are_split() {
    let w = &mut World::default();
    let id = w.add("pane", DrawType::NodeBox, |f| {
        f.node_box = NodeBox::Fixed(vec![
            Aabb::new(Vec3::splat(-5.0), Vec3::new(5.0, 0.0, 5.0)),
            Aabb::new(Vec3::new(-5.0, 0.0, -5.0), Vec3::new(0.0, 5.0, 5.0)),
        ]);
        f.alpha = AlphaMode::Blend;
    });
    // The lower box is cut in two at x = 0, where the upper one ends, and neither half gets a
    // face there.
    assert_eq!(quads(&w.show(id, 0)).len(), 6 + 2 * 5);
}

#[test]
fn mesh_node() {
    let w = &mut World::default();
    let part = MeshPart {
        texture_slot: 1,
        positions: vec![Vec3::new(0.5, 0.0, 0.25), Vec3::Y, Vec3::Z],
        normals: vec![Vec3::X; 3],
        uvs: vec![Vec2::ZERO, Vec2::X, Vec2::Y],
        indices: vec![0, 1, 2],
    };
    w.meshes.insert(
        "a.obj".into(),
        NodeMesh {
            parts: vec![part],
            scale_by_bs: true,
        },
    );
    let id = w.add("model", DrawType::Mesh, |f| {
        f.mesh = "a.obj".into();
        f.visual_scale = 2.0;
        f.param_type_2 = ParamType2::FaceDir;
    });
    let mesh = w.show(id, 0);
    let v = &mesh.buffers[0].vertices;
    assert_eq!(w.texture(&v[0]), "model_1.png");
    assert_near(&[v[0].pos, v[1].pos], &[[10., 0., 5.], [0., 20., 0.]]);
    assert_eq!((v[0].color, v[1].uv), (LIT_X, Vec2::X));
    // A quarter turn brings +X to -Z.
    let v = &w.show(id, 1).buffers[0].vertices;
    assert_near(&[v[0].pos, v[0].normal], &[[5., 0., -10.], [0., 0., -1.]]);
}

#[test]
fn colours() {
    let w = &mut World::default();
    let palette = Image {
        size: UVec2::new(2, 1),
        pixels: vec![Color::argb(255, 255, 0, 0), Color::argb(255, 0, 100, 0)],
    };
    w.textures.images.insert("palette.png".into(), palette);
    let id = w.add("wool", DrawType::Normal, |f| {
        f.param_type_2 = ParamType2::Color;
        f.palette_name = "palette.png".into();
        f.tiles[1].color = Some(Color::argb(255, 0, 0, 200));
    });
    // Two colours stretched over 256 values, except for the tile with its own: 57 * 200 / 255.
    let q = quads(&w.show(id, 127));
    assert_eq!(
        (q[0][0].color, q[1][0].color),
        ([127, 0, 0, 255], [0, 0, 44, 255])
    );
    let q = quads(&w.show(id, 128));
    assert_eq!(q[0][0].color, [0, 49, 0, 255]);
}

#[test]
fn overlay_and_animation() {
    let w = &mut World::default();
    let size = UVec2::new(16, 64);
    w.textures.images.insert(
        "over.png".into(),
        Image {
            size,
            pixels: Vec::new(),
        },
    );
    let id = w.add("a", DrawType::Normal, |f| {
        f.tiles[2].backface_culling = false;
        f.overlay_tiles[2] = TileDef {
            name: "over.png".into(),
            animation: TileAnimation::VerticalFrames {
                aspect_w: 16,
                aspect_h: 16,
                length: 2.0,
            },
            ..Default::default()
        };
    });
    let mesh = w.show(id, 0);
    let (last, rest) = mesh.buffers.split_last().unwrap();
    assert!(rest.iter().all(|b| !b.key.polygon_offset));
    assert!(last.key.polygon_offset);
    let v = last.vertices[0];
    assert_eq!(w.texture(&v), "over.png^[verticalframe:4:0");
    // Four frames of half a second.
    assert_eq!(v.layer >> 16, 16 << 8 | 4);
}

#[test]
fn world_aligned_texture() {
    let w = &mut World::default();
    w.side = 3;
    let id = w.add("brick", DrawType::Normal, |f| {
        for t in &mut f.tiles {
            t.align_style = AlignStyle::World;
            t.scale = 4;
        }
    });
    w.put([1, 2, 0], id, 0);
    let q = quads(&w.mesh());
    // -Z: u follows x, v runs down from the top of each group of four nodes.
    assert_uvs(&q[5], [[0.25, 0.25], [0.5, 0.25], [0.5, 0.5], [0.25, 0.5]]);
    // +Z: u runs against x.
    assert_uvs(&q[4], [[0.5, 0.25], [0.75, 0.25], [0.75, 0.5], [0.5, 0.5]]);
}

#[test]
fn crack() {
    let w = &mut World::default();
    let id = w.add("stone", DrawType::Normal, |_| {});
    let fence = w.add("fence", DrawType::Fencelike, |_| {});
    w.crack = Some(I16Vec3::ZERO);
    assert!(w.show(id, 0).buffers.iter().all(|b| b.key.crack == 1));
    assert!(w.show(fence, 0).buffers.iter().all(|b| b.key.crack == 0));
}

#[test]
fn glowing_nodes_are_not_shaded() {
    let w = &mut World::default();
    let id = w.add("lamp", DrawType::Normal, |f| f.light_source = 14);
    let q = quads(&w.show(id, 0));
    assert!(q.iter().flatten().all(|v| v.color == q[0][0].color));
    // In the dark the light is as strong, and none of it is daylight.
    w.fill.param1 = 0;
    assert_eq!(quads(&w.mesh())[1][0].color, [127, 127, 127, 0]);
}

#[test]
fn smooth_light_and_occlusion() {
    let w = &mut World::default();
    w.settings.smooth_lighting = true;
    let id = w.add("stone", DrawType::Normal, |_| {});
    w.show(id, 0);
    // In the open all corners are in full sunlight.
    assert!(quads(&w.mesh())[0].iter().all(|v| v.color == LIT));
    // Three nodes around a corner of the top face; daylight below the sun's level, or occlusion
    // would not show.
    w.fill.param1 = 0x0E;
    let open = quads(&w.mesh())[0][0].color;
    for p in [[1, 1, 0], [0, 1, 1], [1, 1, 1]] {
        w.put(p, id, 0);
    }
    let top = quads(&w.mesh())[0];
    // Seven of the eight nodes at (+X, +Z) are in the way: three beside, four below.
    let day = LightTable::default().decode(14) as f32;
    let dark = (day * 0.25f32.powf(1.0 / 1.8)).round() as u8 / 2;
    assert_eq!(top[1].color[0], dark);
    assert_eq!(top[3].color, open);
    // The split runs between the corners that are alike.
    assert_eq!(w.mesh().buffers[0].indices[..6], [0, 1, 2, 2, 3, 0]);
    w.nodes.retain(|&p, _| p == IVec3::ZERO);
    for p in [[-1, 1, 0], [0, 1, 1], [-1, 1, 1]] {
        w.put(p, id, 0);
    }
    assert_eq!(w.mesh().buffers[0].indices[..6], [0, 1, 3, 3, 1, 2]);
}
