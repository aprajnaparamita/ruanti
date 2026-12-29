//! Items and objects. `reference.rs` compares item meshes with Luanti's; this is about what it
//! leaves out: outlines, colours from metadata, and objects.
mod common;
use common::*;
use ruanti_mesh::item::*;
use ruanti_mesh::object;
use ruanti_mesh::*;
use ruanti_types::*;

fn image(size: [u32; 2], solid: impl Fn(u32, u32) -> bool) -> Image {
    let pixel = |i| {
        if solid(i % size[0], i / size[0]) {
            Color::WHITE
        } else {
            Color(0)
        }
    };
    Image {
        size: size.into(),
        pixels: (0..size[0] * size[1]).map(pixel).collect(),
    }
}

fn quads_of(v: &[Vertex]) -> &[[Vertex; 4]] {
    v.as_chunks().0
}

#[test]
fn outline() {
    // An L of three pixels in the lower left corner of 4x4.
    let l = image([4, 4], |x, y| (x == 0 && y >= 2) || (x == 1 && y == 3));
    let (v, i) = extrude(l.size, Some(&l));
    assert_eq!(v.len() / 4 * 6, i.len());
    let q = quads_of(&v);
    // Front and back; left, bottom, two steps to the right and two up.
    assert_eq!(q.len(), 2 + 6);
    let left = q.iter().find(|q| q[0].normal == Vec3::NEG_X).unwrap();
    assert_near(
        &positions(left),
        &[
            [-0.5, -0.5, -0.05],
            [-0.5, -0.5, 0.05],
            [-0.5, 0.0, 0.05],
            [-0.5, 0.0, -0.05],
        ],
    );
    let expected = [[0.025, 1.0], [0.225, 1.0], [0.225, 0.5], [0.025, 0.5]].map(Vec2::from);
    assert!(
        uvs(left)
            .iter()
            .zip(expected)
            .all(|(a, b)| a.distance(b) < 1e-6)
    );
    // Triangles face the way of their normals, clockwise from outside.
    for t in i.as_chunks::<3>().0 {
        let [a, b, c] = t.map(|i| v[i as usize]);
        assert!((b.pos - a.pos).cross(c.pos - a.pos).dot(a.normal) > 0.0);
    }
}

#[test]
fn outline_never_costs_more() {
    // Every other pixel would give four faces each.
    let board = image([16, 16], |x, y| (x + y) % 2 == 0);
    let strips = 2 + 4 * 16;
    assert_eq!(quads_of(&extrude(board.size, Some(&board)).0).len(), strips);
    assert_eq!(quads_of(&extrude(board.size, None).0).len(), strips);
    // Small images get strips of 1/16, odd sizes their own.
    assert_eq!(quads_of(&extrude(UVec2::splat(8), None).0).len(), strips);
    assert_eq!(
        quads_of(&extrude(UVec2::new(20, 13), None).0).len(),
        2 + 2 * 33
    );
    // An image that does not match its size is not trusted.
    let short = Image {
        size: board.size,
        pixels: vec![Color::WHITE; 3],
    };
    assert_eq!(quads_of(&extrude(short.size, Some(&short)).0).len(), strips);
    assert_eq!(quads_of(&extrude(UVec2::ZERO, None).0).len(), strips);
}

fn stack(name: &str, meta: &[(&str, &str)]) -> ItemStack {
    let meta = meta
        .iter()
        .map(|(k, v)| (k.to_string(), v.as_bytes().to_vec()))
        .collect();
    ItemStack {
        name: name.into(),
        count: 1,
        wear: 0,
        meta,
    }
}

fn items() -> ItemDefs {
    let mut items = ItemDefs::default();
    let mut add = |name: &str, kind, inventory_image: &str| {
        let image = ItemImage {
            name: inventory_image.into(),
            ..Default::default()
        };
        let def = ItemDef {
            name: name.into(),
            kind,
            inventory_image: image,
            palette_image: "palette.png".into(),
            color: Color(0xFF10_2030),
            ..Default::default()
        };
        items.items.insert(name.into(), def);
    };
    add("unknown", ItemType::None, "");
    add("pick", ItemType::Tool, "pick.png");
    add("stone", ItemType::Node, "");
    items
}

#[test]
fn stack_overrides() {
    let items = items();
    let textures = &mut Textures::default();
    let palette = Image {
        size: UVec2::new(2, 1),
        pixels: vec![Color(0xFF00_0001), Color(0xFF00_0002)],
    };
    textures.images.insert("palette.png".into(), palette);
    let mut look =
        |meta: &[(&str, &str)]| ItemLook::new(&stack("pick", meta), &items, textures).unwrap();
    assert_eq!(look(&[]).color, Color(0xFF10_2030));
    assert_eq!(look(&[("palette_index", "128")]).color, Color(0xFF00_0002));
    assert_eq!(look(&[("palette_index", "-7x")]).color, Color(0xFF00_0001));
    let both = look(&[("palette_index", "128"), ("color", "#f00")]);
    assert_eq!(both.color, Color(0xFFFF_0000));
    assert_eq!(look(&[("color", "no colour")]).color, Color(0xFF10_2030));
    assert_eq!(
        look(&[("inventory_image", "${a}"), ("a", "b.png")])
            .inventory_image
            .name,
        "b.png"
    );
    for (text, scale) in [
        ("(1,2,3)", Vec3::new(1., 2., 3.)),
        (" 1.5 2 -3e0 ", Vec3::new(1.5, 2., -3.)),
        ("1,2", Vec3::ONE),
        ("1,2,3,4", Vec3::ONE),
        ("1,inf,3", Vec3::ONE),
        ("(", Vec3::ONE),
    ] {
        assert_eq!(look(&[("wield_scale", text)]).wield_scale, scale, "{text}");
    }
    assert!(ItemLook::new(&stack("pick", &[]), &ItemDefs::default(), textures).is_none());
}

#[test]
fn node_in_inventory() {
    let w = &mut World::default();
    w.add("stone", DrawType::Normal, |f| {
        f.tiles[0].color = Some(Color::WHITE)
    });
    let visuals = w.visuals();
    let items = items();
    let look = ItemLook::new(&stack("stone", &[]), &items, &mut w.textures).unwrap();
    let ctx = &mut ItemContext {
        nodes: &w.defs,
        visuals: &visuals,
        textures: &mut w.textures,
    };
    let mesh = inventory_mesh(&look, ctx);
    assert!(mesh.shaded);
    let q: Vec<_> = mesh
        .buffers
        .iter()
        .flat_map(|b| quads_of(&b.mesh.vertices))
        .collect();
    assert_eq!(q.len(), 6);
    // A cube of 1.2, turned by 45 degrees and tilted by 30: its corners stay in the slot, with
    // the top in view.
    let all = || q.iter().flat_map(|q| q.iter());
    let half = |axis: usize| all().map(|v| v.pos[axis]).fold(0.0, f32::max);
    assert!((half(0) - 0.6 * 2f32.sqrt()).abs() < 1e-5);
    assert!((half(1) - (0.6 * 0.75f32.sqrt() + 0.6 * 0.5f32.sqrt())).abs() < 1e-5);
    let top = q.iter().find(|q| q[0].normal.y > 0.8).unwrap();
    assert!(top[0].normal.z < 0.0);
    // Light: 0.5 + 0.7 * |n.d|, at most 1. The top tile is white, the rest has the item's colour.
    let d = Vec3::new(-0.6, -1.2, 0.4).normalize();
    for q in &q {
        let n = q[0].normal;
        let factor = (0.5 + 0.7 * n.dot(d).abs()).min(1.0);
        let base = if n.y > 0.8 {
            [255., 255., 255.]
        } else {
            [16., 32., 48.]
        };
        for (c, b) in q[0].color.iter().zip(base) {
            assert!(
                (*c as f32 - b * factor).abs() <= 0.51,
                "{n} {:?}",
                q[0].color
            );
        }
    }
}

#[test]
fn wielded_items() {
    let w = &mut World::default();
    w.add("stone", DrawType::Normal, |f| f.visual_scale = 2.0);
    let visuals = w.visuals();
    let pick = image([16, 16], |x, y| x == y);
    w.textures.images.insert("pick.png".into(), pick);
    let items = items();
    let mut wield = |name: &str| {
        let look = ItemLook::new(&stack(name, &[]), &items, &mut w.textures).unwrap();
        let ctx = &mut ItemContext {
            nodes: &w.defs,
            visuals: &visuals,
            textures: &mut w.textures,
        };
        wield_mesh(&look, true, ctx)
    };
    let pick = wield("pick");
    assert_eq!(pick.scale, Vec3::splat(40.0));
    // Four sides for each pixel of the diagonal.
    let b = &pick.buffers[0].mesh;
    assert_eq!(b.vertices.len() / 4, 2 + 4 * 16);
    assert!(b.key.clamp_u && b.key.clamp_v && b.key.backface_culling);
    assert_eq!(b.vertices[0].color, [0x10, 0x20, 0x30, 255]);
    let stone = wield("stone");
    assert_eq!(stone.scale, Vec3::splat(1.5));
    assert_eq!(stone.buffers[0].mesh.vertices.len(), 24);
}

#[test]
fn objects() {
    let cube = object::cube();
    let normals = [
        Vec3::Y,
        Vec3::NEG_Y,
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Z,
        Vec3::NEG_Z,
    ];
    let sprite = object::upright_sprite(Vec2::new(1.0, 2.0), false);
    let billboard = object::sprite(Vec2::new(1.0, 2.0));
    for (i, p) in cube.iter().enumerate() {
        assert_eq!((p.texture_slot, p.normals[0]), (i as u32, normals[i]));
        assert!(p.positions.iter().all(|v| v.dot(p.normals[0]) == 5.0));
    }
    for p in cube.iter().chain(&sprite).chain([&billboard]) {
        for t in p.indices.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| p.positions[i as usize]);
            assert!((b - a).cross(c - a).dot(p.normals[0]) > 0.0);
        }
    }
    // Seen from either side, the texture is upright and not mirrored.
    assert_near(
        &sprite[0].positions,
        &[
            [-5., -10., 0.],
            [5., -10., 0.],
            [5., 10., 0.],
            [-5., 10., 0.],
        ],
    );
    assert_eq!(sprite[0].uvs[2], Vec2::ZERO);
    assert_eq!(
        (sprite[1].positions[2], sprite[1].uvs[2]),
        (Vec3::new(-5., 10., 0.), Vec2::ZERO)
    );
    let feet = object::upright_sprite(Vec2::new(1.0, 2.0), true)[0].positions[0].y;
    assert_eq!(feet, 0.0);
}

#[test]
fn node_object() {
    let w = &mut World::default();
    let id = w.add("wool", DrawType::Normal, |f| {
        f.color = Color(0xFF20_4060);
        f.tiles[1].color = Some(Color(0xFF01_0203));
        f.alpha = AlphaMode::Opaque;
    });
    let visuals = w.visuals();
    let node = MapNode {
        content: id,
        param1: 0,
        param2: 0,
    };
    let buffers = object::node(node, &w.defs, &visuals);
    let color = |n: Vec3| {
        let mut all = buffers.iter().flat_map(|b| &b.vertices);
        all.find(|v| v.normal == n).unwrap().color
    };
    assert_eq!(color(Vec3::Y), [0x20, 0x40, 0x60, 255]);
    assert_eq!(color(Vec3::NEG_Y), [1, 2, 3, 255]);
    assert_eq!(buffers[0].key.material, MaterialKind::Opaque);
}
