//! Broken files give an error or a harmless model: no panic, no hang, no huge allocation.
use ruanti_model::{Animator, Error, Model, TrackAnim, TrackId};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn handmade() -> Vec<(String, Vec<u8>)> {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/reference/handmade");
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap())
        .map(|e| {
            (
                e.file_name().into_string().unwrap(),
                std::fs::read(e.path()).unwrap(),
            )
        })
        .collect();
    files.sort();
    assert!(files.len() > 25);
    files
}

/// Loads and, if that works, uses everything the model offers.
fn exercise(name: &str, bytes: &[u8]) {
    let Ok(mut model) = Model::load(name, bytes) else {
        return;
    };
    for b in &model.buffers {
        let vertices = b.positions.len();
        assert!(
            b.indices.iter().all(|&i| usize::from(i) < vertices),
            "{name}"
        );
        assert_eq!(b.indices.len() % 3, 0, "{name}");
        assert_eq!(
            [b.normals.len(), b.uvs.len(), b.colors.len()],
            [vertices; 3],
            "{name}"
        );
        if let Some(skin) = &b.skin {
            assert_eq!(
                [skin.joints.len(), skin.weights.len()],
                [vertices; 2],
                "{name}"
            );
            let mut joints = skin.joints.iter().flatten();
            assert!(
                joints.all(|&j| usize::from(j) < model.joints.len()),
                "{name}"
            );
        }
    }
    for (i, joint) in model.joints.iter().enumerate() {
        assert!(joint.parent.is_none_or(|p| usize::from(p) < i), "{name}");
    }
    model.fix_normals();
    model.node_mesh(1.0);
    let tracks = model.animations.len() as u16;
    let mut a = Animator::new(Arc::new(model));
    for t in 0..tracks {
        a.play(&TrackId::Index(t), TrackAnim::new(0.0, 100.0, -7.0))
            .unwrap();
    }
    a.advance(0.0);
    a.advance(0.3);
    a.skin();
}

/// Small and repeatable, so that a failure can be looked at again.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n.max(1)
    }
}

#[test]
fn truncated_files() {
    for (name, bytes) in handmade() {
        for len in 0..bytes.len() {
            exercise(&name, &bytes[..len]);
        }
    }
}

#[test]
fn corrupted_files() {
    let interesting = [
        0u32,
        1,
        3,
        0xFFFF,
        0x10000,
        0x7FFF_FFFF,
        0x8000_0000,
        u32::MAX,
        0x7FC0_0000,
    ];
    let words = [
        "",
        "0",
        "-1",
        "3",
        "99999999999",
        "1e39",
        "nan",
        "{",
        "}",
        ";",
        "\"",
        "[",
        "null",
    ];
    let mut random = Random(1);
    for (name, bytes) in handmade() {
        for _ in 0..1500 {
            let mut broken = bytes.clone();
            for _ in 0..=random.below(3) {
                let at = random.below(broken.len());
                match random.below(5) {
                    0 => broken[at] = random.below(256) as u8,
                    1 => broken[at] ^= 1 << random.below(8),
                    2 => {
                        let value = interesting[random.below(interesting.len())].to_le_bytes();
                        let end = (at + 4).min(broken.len());
                        broken[at..end].copy_from_slice(&value[..end - at]);
                    }
                    3 => {
                        let word = words[random.below(words.len())];
                        let is_word = |c: &u8| c.is_ascii_alphanumeric();
                        let len = broken[at..].iter().take_while(|c| is_word(c)).count();
                        broken.splice(at..at + len, word.bytes());
                    }
                    _ => {
                        let end = (at + 1 + random.below(20)).min(broken.len());
                        broken.drain(at..end);
                    }
                }
                if broken.is_empty() {
                    break;
                }
            }
            exercise(&name, &broken);
        }
    }
}

#[test]
fn unknown_extensions() {
    for name in ["model.md2", "b3d", "", "model.b3d.png"] {
        assert_eq!(
            Model::load(name, b"BB3D"),
            Err(Error::UnknownFormat(name.into()))
        );
    }
    // The extension decides, in any case, and only the last one counts.
    let obj = b"v 0 0 0\nv 0 1 0\nv 1 1 0\nf 1 2 3\n";
    assert!(Model::load("a.b3d.OBJ", obj).is_ok());
    assert!(matches!(
        Model::load("a.b3d", obj),
        Err(Error::Invalid { format: "b3d", .. })
    ));
}

/// Files that ask for far more work than their size justifies.
#[test]
fn small_files_cannot_demand_much() {
    let start = Instant::now();

    let nodes = 60_000;
    let mut b3d = Vec::new();
    for i in (0..nodes).rev() {
        let size = 41 + 49 * (nodes - 1 - i);
        let mut node = b"NODE".to_vec();
        node.extend((size as u32).to_le_bytes());
        node.push(0);
        node.extend([0; 40]);
        b3d.push(node);
    }
    b3d.reverse();
    let body = b3d.concat();
    let mut deep = b"BB3D".to_vec();
    deep.extend((body.len() as u32 + 4).to_le_bytes());
    deep.extend([0; 4]);
    deep.extend(body);
    let model = Model::load("deep.b3d", &deep).unwrap();
    assert_eq!(model.joints.len(), nodes);

    let deep_x = format!("xof 0303txt 0032\n{}", "Frame {".repeat(60_000));
    assert!(Model::load("deep.x", deep_x.as_bytes()).is_err());
    for text in [
        "Mesh { 4294967295; 0;0;0;, }",
        "Mesh { 3; 0;0;0;, 0;0;0;, 0;0;0;; 268435456; 3;0,1,2;; }",
        "Mesh { 1; 0;0;0;; 1; 4294967295;0,",
        "Mesh { 1; 0;0;0;; 0; MeshNormals { 4294967295; 0;0;0; }",
    ] {
        let file = format!("xof 0303txt 0032\n{text}");
        exercise("count.x", file.as_bytes());
    }

    assert!(Model::load("deep.gltf", "[".repeat(1 << 20).as_bytes()).is_err());
    let gltf = |count: u64, meshes: &str| {
        format!(
            r#"{{"asset":{{"version":"2.0"}},
            "buffers":[{{"byteLength":1,"uri":"data:application/octet-stream;base64,AA=="}}],
            "bufferViews":[{{"buffer":0,"byteLength":1}}],
            "accessors":[{{"count":{count},"type":"VEC3","componentType":5126}}],
            "meshes":[{{"primitives":[{meshes}]}}],"nodes":[{{"mesh":0}}]}}"#
        )
    };
    let one = r#"{"attributes":{"POSITION":0}}"#;
    assert!(Model::load("a.gltf", gltf(3, one).as_bytes()).is_ok());
    assert!(Model::load("a.gltf", gltf(u64::MAX, one).as_bytes()).is_err());
    let many = vec![one; 5000].join(",");
    let error = Model::load("a.gltf", gltf(65532, &many).as_bytes()).unwrap_err();
    assert!(error.to_string().contains("too large"), "{error}");

    assert!(
        start.elapsed() < Duration::from_secs(20),
        "{:?}",
        start.elapsed()
    );
}
