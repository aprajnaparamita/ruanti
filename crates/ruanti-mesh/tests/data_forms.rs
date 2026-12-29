//! Snapshots, byte forms, visibility and sorting.
mod common;
use common::*;
use ruanti_mesh::*;
use ruanti_types::*;

fn block(mut f: impl FnMut(usize) -> MapNode) -> MapBlock {
    MapBlock {
        nodes: Box::new(std::array::from_fn(&mut f)),
        is_underground: false,
        generated: true,
        lighting_complete: 0xFFFF,
        meta: Default::default(),
    }
}

#[test]
fn snapshot_of_blocks() {
    // Each node tells where it comes from.
    let node = |p: IVec3| MapNode {
        content: ((p.x + 100) * 200 + p.y + 100) as u16,
        param1: (p.z + 100) as u8,
        param2: 0,
    };
    let at = I16Vec3::new(-2, 0, 2);
    let blocks: std::collections::HashMap<I16Vec3, MapBlock> = (0..64)
        .map(|i| {
            let p = at + I16Vec3::new(i % 4 - 1, i / 4 % 4 - 1, i / 16 - 1);
            let first = p.as_ivec3() * 16;
            (
                p,
                block(|i| {
                    let i = i as i32;
                    node(first + IVec3::new(i % 16, i / 16 % 16, i / 256))
                }),
            )
        })
        .collect();
    let gone = I16Vec3::new(-2, 2, 2);
    let input = MeshInput::from_blocks(at, 2, |p| blocks.get(&p).filter(|_| p != gone));
    assert_eq!(
        (input.side(), input.first_node()),
        (32, IVec3::new(-32, 0, 32))
    );
    for z in -1..=32 {
        for y in -1..=33 {
            for x in -1..=32 {
                let p = IVec3::new(x, y, z);
                let w = input.first_node() + p;
                let missing = w.div_euclid(IVec3::splat(16)) == gone.as_ivec3();
                let expected = if missing { MapNode::IGNORE } else { node(w) };
                assert_eq!(input.node(p), Some(expected), "{p}");
            }
        }
    }
    assert_eq!(input.node(IVec3::new(0, 34, 0)), None);
    assert_eq!(chunk_of(I16Vec3::new(-1, 3, 4), 4), I16Vec3::new(-4, 0, 4));
    // At the end of the world there is nothing to ask for.
    let end = MeshInput::from_blocks(I16Vec3::MAX, 1, |_| None);
    assert_eq!(end.node(IVec3::ZERO), Some(MapNode::IGNORE));
}

#[test]
fn snapshot_bytes() {
    let mut input = MeshInput::from_fn(I16Vec3::new(-3, 0, 2000), 16, |p| MapNode {
        content: (p.x * 7 + p.y) as u16,
        param1: p.y as u8,
        param2: p.z as u8,
    });
    input.crack = Some(I16Vec3::new(15, 0, 3));
    let bytes = input.to_bytes();
    assert_eq!(bytes.len(), 12 + 18 * 19 * 18 * 4);
    assert_eq!(MeshInput::from_bytes(&bytes).unwrap(), input);
    for n in [0, 11, 12, bytes.len() - 1] {
        assert_eq!(
            MeshInput::from_bytes(&bytes[..n]),
            Err(BytesError::TooShort)
        );
    }
    let mut bad = bytes;
    bad[10] = 255;
    assert_eq!(
        MeshInput::from_bytes(&bad),
        Err(BytesError::Invalid("side"))
    );
}

fn scene() -> (World, BlockMesh) {
    let mut w = World {
        side: 16,
        ..Default::default()
    };
    let stone = w.add("stone", DrawType::Normal, |_| {});
    let glass = w.add("glass", DrawType::Glasslike, |f| f.alpha = AlphaMode::Blend);
    let ice = w.add("ice", DrawType::AllFaces, |f| {
        f.alpha = AlphaMode::Blend;
        f.tiles.iter_mut().for_each(|t| t.backface_culling = false);
    });
    for i in 0..8 {
        w.put([i, 3, 2 * i], stone, 0);
        w.put([15 - i, 5, i], glass, 0);
        w.put([i, i, i], ice, 0);
    }
    let mesh = w.mesh();
    (w, mesh)
}

#[test]
fn mesh_bytes() {
    let (_, mesh) = scene();
    let bytes = mesh_to_bytes(&mesh);
    let view = BlockMeshView::new(&bytes).unwrap();
    let copy = view.to_mesh();
    assert_eq!(
        (copy.block, copy.center, copy.radius),
        (mesh.block, mesh.center, mesh.radius)
    );
    assert_eq!(copy.visibility, mesh.visibility);
    assert_eq!(copy.buffers.len(), mesh.buffers.len());
    for (a, b) in copy.buffers.iter().zip(&mesh.buffers) {
        assert_eq!(
            (a.key, &a.vertices, &a.indices),
            (b.key, &b.vertices, &b.indices)
        );
    }
    let b = &view.buffers[0];
    assert_eq!(
        (b.vertex_count(), b.index_count()),
        (
            mesh.buffers[0].vertices.len(),
            mesh.buffers[0].indices.len()
        )
    );
    // Unaligned data is copied, with the same result.
    for shift in 0..4 {
        let moved = [&vec![0; shift][..], &bytes].concat();
        let view = BlockMeshView::new(&moved[shift..]).unwrap();
        assert_eq!(*view.buffers[0].vertices(), mesh.buffers[0].vertices);
        assert_eq!(*view.buffers[0].indices(), mesh.buffers[0].indices);
    }
    for n in 0..200.min(bytes.len()) {
        assert!(BlockMeshView::new(&bytes[..n]).is_err());
    }
    assert!(BlockMeshView::new(&bytes[..bytes.len() - 1]).is_err());
    let mut bad = bytes;
    bad[32..36].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(BlockMeshView::new(&bad).is_err());
}

#[test]
fn damaged_visuals_do_no_harm() {
    let (mut w, _) = scene();
    let visuals = w.visuals();
    let input = w.input();
    let bytes = visuals.to_bytes();
    assert!(NodeVisuals::from_bytes(&[]).is_err());
    for i in 0..bytes.len().min(4000) {
        assert!(NodeVisuals::from_bytes(&bytes[..i]).is_err());
        for value in [0, 0x7F, 0xFF] {
            let mut bad = bytes.clone();
            bad[i] = value;
            if let Ok(v) = NodeVisuals::from_bytes(&bad)
                && i % 7 == 0
            {
                generate(&input, &w.defs, &v, &w.settings);
            }
        }
    }
}

#[test]
fn visibility_through_a_block() {
    use visibility::*;
    let mut w = World {
        side: 16,
        ..Default::default()
    };
    let stone = w.add("stone", DrawType::Normal, |_| {});
    assert_eq!(w.mesh().visibility, OPEN);
    w.fill = MapNode {
        content: stone,
        param1: 0,
        param2: 0,
    };
    assert_eq!(w.mesh().visibility, 0);
    // A tunnel from -X to +Y, a pit in -Z, and a cave that nothing leads to.
    let air = |w: &mut World, p: [i32; 3]| w.put(p, CONTENT_AIR, 0);
    for x in 0..=5 {
        air(&mut w, [x, 7, 7]);
    }
    for y in 7..16 {
        air(&mut w, [5, y, 7]);
    }
    air(&mut w, [3, 3, 0]);
    air(&mut w, [10, 3, 10]);
    let v = w.mesh().visibility;
    let (up, west, south) = (0, 3, 5);
    for a in 0..6 {
        for b in 0..6 {
            let expected =
                [a, b].iter().all(|s| [up, west].contains(s)) || (a == south && b == south);
            assert_eq!(connects(v, a, b), expected, "{a} {b}");
        }
        assert_eq!(is_solid_side(v, a), ![up, west, south].contains(&a));
    }
}

#[test]
fn sorting() {
    let (_, mesh) = scene();
    let mut sorter = TransparentSorter::new(&mesh).unwrap();
    // Eight of glass and eight of ice, one glass node next to nothing.
    assert_eq!(sorter.triangle_count(), 16 * 12);
    let camera = Vec3::new(-300.0, 40.0, 33.0);
    let mut out = SortedTriangles::default();
    sorter.sort_transparent(camera, false, &mut out);
    let centre = |run: &DrawRun, t: &[u32; 3]| {
        let v = &mesh.buffers[run.buffer as usize].vertices;
        t.map(|i| v[i as usize].pos).iter().sum::<Vec3>() / 3.0
    };
    let order = |out: &SortedTriangles| -> Vec<Vec3> {
        let run = |r: &DrawRun| {
            let t = &out.indices[r.start as usize..(r.start + r.count) as usize];
            t.as_chunks()
                .0
                .iter()
                .map(|t| centre(r, t))
                .collect::<Vec<_>>()
        };
        out.runs.iter().flat_map(run).collect()
    };
    let c = order(&out);
    assert_eq!(c.len(), sorter.triangle_count());
    // From far away along X, columns of nodes come strictly from far to near.
    let columns: Vec<i32> = c.iter().map(|c| (c.x / BS).round() as i32).collect();
    assert!(
        columns.windows(2).filter(|w| w[0] < w[1]).count() <= columns.len() / 8,
        "{columns:?}"
    );
    // Grouped, each buffer comes once and the order inside stays.
    let mut grouped = SortedTriangles::default();
    sorter.sort_transparent(camera, true, &mut grouped);
    let buffers = mesh
        .buffers
        .iter()
        .filter(|b| b.key.material.is_transparent())
        .count();
    assert_eq!((buffers, grouped.runs.len()), (2, 2));
    for run in &grouped.runs {
        let of_buffer: Vec<u32> = (out.runs.iter().filter(|r| r.buffer == run.buffer))
            .flat_map(|r| &out.indices[r.start as usize..(r.start + r.count) as usize])
            .copied()
            .collect();
        assert_eq!(out.indices.len(), grouped.indices.len());
        assert_eq!(
            of_buffer,
            grouped.indices[run.start as usize..(run.start + run.count) as usize]
        );
    }
    // The nearest triangle of all is drawn last.
    assert_eq!(order(&grouped).last(), c.last());
    assert!(TransparentSorter::new(&BlockMesh::default()).is_none());
}
