//! What the comparison in `reference.rs` does not cover.
use glam::{Mat4, Vec3};
use ruanti_model::{
    Animator, BoneOverrideUpdate, Format, Model, Pose, TrackAnim, TrackError, TrackId, Wrap,
};
use std::path::PathBuf;
use std::sync::Arc;

fn load(name: &str) -> Model {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/reference/handmade")
        .join(name);
    Model::load(name, &std::fs::read(path).unwrap()).unwrap()
}

fn close(a: Vec3, b: Vec3) -> bool {
    a.abs_diff_eq(b, 1e-4)
}

/// `None` if there are no models to look at on this machine.
fn load_from(root: PathBuf, path: &str) -> Option<Model> {
    let bytes = std::fs::read(root.join(path)).ok()?;
    Some(Model::load(path, &bytes).unwrap())
}

fn mineclonia(path: &str) -> Option<Model> {
    let root = std::env::var_os("MINECLONIA").map_or_else(
        || PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("dev/mineclonia"),
        PathBuf::from,
    );
    load_from(root, path)
}

fn devtest(path: &str) -> Option<Model> {
    let root = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../.ref/luanti/games/devtest"
    );
    load_from(root.into(), path)
}

#[test]
fn player_model() {
    let Some(model) = mineclonia("mods/ITEMS/mcl_armor/models/mcl_armor_character.b3d") else {
        eprintln!("skipped: no Mineclonia");
        return;
    };
    assert_eq!(model.format, Format::B3d);
    assert!(model.has_skin() && model.is_animatable());
    let sizes: Vec<_> = model
        .buffers
        .iter()
        .map(|b| (b.positions.len(), b.indices.len()))
        .collect();
    assert_eq!(sizes, [(192, 288), (240, 360)]);
    assert_eq!(model.animations.len(), 1);
    assert_eq!(model.animations[0].end_frame, 695.0);
    assert_eq!(model.joints.len(), 16);
    for bone in ["Head_Control", "Arm_Right_Pitch_Control", "Body_Control"] {
        assert!(model.joint_index(bone).is_some(), "{bone}");
    }
    assert!(model.joint_index("head_control").is_none());
}

/// Clockwise from outside means that face normals point the same way as the normals in the file.
/// This holds for the model as drawn: `lava_flan.x` stores everything mirrored, and has a joint
/// that mirrors it back.
#[test]
fn winding_matches_the_normals_in_the_file() {
    let models = [
        mineclonia("mods/ITEMS/mcl_armor/models/mcl_armor_character.b3d"),
        mineclonia("mods/ITEMS/mcl_chests/models/mcl_chests_chest_double.b3d"),
        mineclonia("mods/ITEMS/mcl_torches/models/mcl_torches_torch_wall.obj"),
        devtest("mods/testentities/models/testentities_lava_flan.x"),
        devtest("mods/gltf/models/gltf_spider.gltf"),
        devtest("mods/gltf/models/gltf_multi_track_1.glb"),
    ];
    for model in models.into_iter().flatten() {
        let (mut agree, mut differ) = (0, 0);
        let model = Arc::new(model);
        let skinned = Animator::new(model.clone()).skin();
        for (b, (positions, normals)) in model.buffers.iter().zip(&skinned) {
            for t in b.indices.as_chunks::<3>().0 {
                let [p, q, r] = t.map(|i| positions[usize::from(i)]);
                let along = (q - p).cross(r - p).dot(normals[usize::from(t[0])]);
                agree += u32::from(along > 1e-6);
                differ += u32::from(along < -1e-6);
            }
        }
        // The armour has some inward faces on purpose.
        assert!(
            agree > 10 * differ,
            "{:?}: {agree} agree, {differ} differ",
            model.format
        );
    }
}

#[test]
fn rigid_joints_carry_buffers() {
    let model = load("rigid.x");
    assert!(!model.has_skin() && model.is_animatable());
    let root = model.joint_index("Root").unwrap();
    assert_eq!(model.buffers[0].joint, Some(root));
    assert_eq!(model.buffers[0].transform, Mat4::from_translation(Vec3::Y));
    assert_eq!(
        model.joints[usize::from(root)].pose,
        Pose::Matrix(Mat4::from_translation(Vec3::Y))
    );
    let a = Animator::new(Arc::new(model));
    assert_eq!(a.buffer_transform(0), Mat4::from_translation(Vec3::Y));
    assert_eq!(a.buffer_transform(99), Mat4::IDENTITY);
}

#[test]
fn gltf_texture_settings() {
    let model = load("tracks.glb");
    assert_eq!(model.buffers[0].texture_slot, 1);
    assert_eq!(model.buffers[0].wrap, [Wrap::ClampToEdge, Wrap::Mirror]);
    assert_eq!(model.buffers[1].wrap, [Wrap::Repeat; 2]);
    assert_eq!(load("tracks.gltf"), model);
}

#[test]
fn tracks_by_name_and_number() {
    let mut a = Animator::new(Arc::new(load("tracks.gltf")));
    assert_eq!(a.resolve(&TrackId::Name("grow".into())), Ok(1));
    let error = TrackError::NoSuchName("jump".into());
    assert_eq!(
        a.play(&TrackId::Name("jump".into()), TrackAnim::new(0.0, 1.0, 1.0)),
        Err(error)
    );
    // Tracks without a name cannot be asked for by the empty name.
    assert!(a.resolve(&TrackId::Name(String::new())).is_err());
    let error = TrackError::NoSuchIndex { index: 3, count: 3 };
    assert_eq!(a.stop(&TrackId::Index(3)), Err(error));

    // Not playing: the speed has nothing to apply to.
    a.set_speed(&TrackId::Index(1), 5.0).unwrap();
    assert!(a.tracks().is_empty());

    let rest = a.bone_transform("wing").unwrap();
    a.play(
        &TrackId::Name("grow".into()),
        TrackAnim::new(0.0, 99.0, 1.0),
    )
    .unwrap();
    assert_eq!(a.tracks()[&1].max_frame, 2.0);
    a.advance(1.0);
    assert!(!a.bone_transform("wing").unwrap().abs_diff_eq(rest, 1e-3));
    a.stop(&TrackId::Index(1)).unwrap();
    a.advance(0.0);
    assert!(a.bone_transform("wing").unwrap().abs_diff_eq(rest, 1e-6));
    assert!(a.bone_transform("nothing").is_none());

    // Carrying on with a mesh that has fewer tracks.
    a.play(&TrackId::Index(0), TrackAnim::new(0.0, 2.0, 1.0))
        .unwrap();
    a.play(&TrackId::Index(2), TrackAnim::new(0.0, 2.0, 1.0))
        .unwrap();
    let mut b = Animator::new(Arc::new(load("odd_keys.b3d")));
    b.set_tracks(a.tracks());
    assert_eq!(b.tracks().keys().collect::<Vec<_>>(), [&0]);
}

#[test]
fn time_runs_in_both_directions() {
    let mut t = TrackAnim::new(20.0, 10.0, -4.0);
    assert_eq!((t.min_frame, t.max_frame, t.frame), (10.0, 20.0, 20.0));
    t.advance(1.0);
    assert_eq!(t.frame, 16.0);
    t.advance(2.0);
    assert_eq!(t.frame, 18.0);
    t.looped = false;
    t.advance(100.0);
    assert_eq!(t.frame, 10.0);

    let mut empty = TrackAnim::new(5.0, 5.0, 30.0);
    empty.advance(0.1);
    assert_eq!(empty.frame, 5.0);
    assert_eq!(TrackAnim::new(-3.0, -1.0, 1.0).max_frame, 0.0);
}

/// Setting an override twice moves on from the first target, and an override that no longer does
/// anything is forgotten once it has arrived.
#[test]
fn override_life() {
    let mut a = Animator::new(Arc::new(load("odd_keys.b3d")));
    let at = |a: &Animator| a.bone_transform("b").unwrap().w_axis.truncate();
    a.advance(0.0);
    let rest = at(&a);
    let mut update = BoneOverrideUpdate {
        position: Vec3::new(4.0, 0.0, 0.0),
        rotation: Vec3::ZERO,
        scale: Vec3::ONE,
        durations: [1.0; 3],
        absolute: [false; 3],
    };
    a.set_bone_override("b", &update);
    a.advance(0.5);
    assert!(close(at(&a), rest + Vec3::X * 2.0));
    a.advance(0.0);
    assert!(
        close(at(&a), rest + Vec3::X * 2.0),
        "relative overrides must not add up"
    );

    update.position = Vec3::ZERO;
    a.set_bone_override("b", &update);
    a.advance(0.25);
    assert!(close(at(&a), rest + Vec3::X * 3.0));
    a.advance(5.0);
    assert!(close(at(&a), rest));
    assert!(a.bone_overrides().is_empty());
}

#[test]
fn gpu_matrices_agree_with_cpu_skinning() {
    let mut a = Animator::new(Arc::new(load("tracks.gltf")));
    a.play(&TrackId::Index(0), TrackAnim::new(0.0, 2.0, 1.0))
        .unwrap();
    a.advance(0.8);
    let (matrices, skinned) = (a.skin_matrices(), a.skin());
    let buffer = &a.model().buffers[0];
    let skin = buffer.skin.as_ref().unwrap();
    for (i, p) in buffer.positions.iter().enumerate() {
        let weights: f32 = skin.weights[i].iter().sum();
        assert!((weights - 1.0).abs() < 1e-5);
        let expected: Vec3 = (0..4)
            .map(|k| {
                let m = matrices[usize::from(skin.joints[i][k])];
                m.transform_point3(*p) * skin.weights[i][k]
            })
            .sum();
        assert!(close(expected, skinned[0].0[i]));
    }
    let bounds = a.bounds();
    for p in skinned.iter().flat_map(|(positions, _)| positions) {
        assert!(p.cmpge(bounds.min - 1e-4).all() && p.cmple(bounds.max + 1e-4).all());
    }
}

/// Weights for vertices that no face uses are dropped.
#[test]
fn x_weight_for_an_unused_vertex() {
    let text = "xof 0303txt 0032\nFrame A { Mesh { 4; 0;0;0;, 0;1;0;, 1;1;0;, 9;9;9;; 1; 3;0,1,2;;
        SkinWeights { \"A\"; 2; 0, 3; 1, 1; 1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1;; } } }\n";
    let model = Model::load("a.x", text.as_bytes()).unwrap();
    assert_eq!(model.buffers[0].positions.len(), 3);
    let weights = &model.buffers[0].skin.as_ref().unwrap().weights;
    assert_eq!(weights.iter().filter(|w| **w != [0.0; 4]).count(), 1);
}

#[test]
fn missing_normals_are_added_on_request() {
    let mut model = load("odd_keys.b3d");
    let original = model.clone();
    model.fix_normals();
    assert_eq!(model, original);

    let mut model = load("sparse.gltf");
    assert!(model.buffers[0].normals.iter().all(|n| *n == Vec3::ZERO));
    model.fix_normals();
    assert!(
        model.buffers[0]
            .normals
            .iter()
            .all(|n| (n.length() - 1.0).abs() < 1e-5)
    );
}

/// Unanimated b3d, x and obj models count in nodes, others in tenths of a node.
#[test]
fn node_scale() {
    let width = |name| {
        let b = &load(name).node_mesh(0.5)[0];
        (b.bounds.max.x - b.bounds.min.x, b.joint, b.transform)
    };
    assert_eq!(width("plain.x"), (15.0, None, Mat4::IDENTITY));
    assert_eq!(width("rigid.x"), (1.5, None, Mat4::IDENTITY));
    assert_eq!(width("carriage_returns.obj").0, 5.0);
    assert_eq!(width("sparse.gltf").0, 3.5);
}
