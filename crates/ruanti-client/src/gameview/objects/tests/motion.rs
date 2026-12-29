//! Models that move, what hangs on them, and what is left out.
use super::*;
use glam::Quat;
use ruanti_model::{Animator, BoneOverrideUpdate, TrackAnim, TrackId};
use ruanti_sim::animation::{Animation, BoneTarget, Track};
use std::collections::BTreeMap;

/// A flag of two squares, one above the other corner to corner with it: "pole" holds the lower
/// corners and "tip" the upper ones. One corner follows both. The tip moves 40 units to the
/// right in ten frames.
fn flag() -> Vec<u8> {
    let tip = b3d::joint(
        "tip",
        Vec3::new(0.0, 10.0, 0.0),
        &[
            b3d::bone(&[(1, 1.0), (2, 1.0), (5, 0.5), (6, 1.0)]),
            b3d::moves(&[(0, Vec3::new(0.0, 10.0, 0.0)), (10, Vec3::new(40.0, 10.0, 0.0))]),
        ],
    );
    b3d::file(b3d::joint(
        "pole",
        Vec3::ZERO,
        &[
            b3d::squares(&[&[Vec3::ZERO], &[Vec3::X * 20.0]]),
            b3d::bone(&[(0, 1.0), (3, 1.0), (4, 1.0), (5, 0.5), (7, 1.0)]),
            tip,
        ],
    ))
}

fn model(name: &str) -> ObjectProperties {
    ObjectProperties { mesh: name.into(), ..looks(ObjectVisual::Mesh, &[RED, GREEN]) }
}

/// A flag ten nodes in front of the camera.
fn world_with_flag() -> World {
    let mut world = World::with(model("flag.b3d"));
    world.files.insert("flag.b3d".into(), flag());
    world
}

fn wave(world: &mut World, id: ObjectId, fps: f32) {
    let animation = Animation::new(Vec2::new(0.0, 10.0), fps, None);
    world.object(id).set_animation(Track::Number(0), animation);
}

/// What the model crate makes of an object's mesh without a GPU, in the world.
fn expected_corners(world: &World, id: ObjectId) -> Vec<Vec3> {
    let object = world.game.objects.get(id).unwrap();
    let poses = world.view.poses.lock();
    let animator = poses.animator(id).unwrap();
    let pose = object.visual_pose();
    let skinned = animator.skin();
    let buffers = animator.model().buffers.iter().zip(&skinned);
    buffers
        .flat_map(|(buffer, (positions, _))| {
            buffer.indices.iter().map(|i| pose.transform_point3(positions[usize::from(*i)]))
        })
        .collect()
}

/// Compares all draw calls of a single object with [`expected_corners`].
#[track_caller]
pub fn check_skinning(world: &World, frame: &ModelFrame, id: ObjectId, tolerance: f32) {
    let drawn: Vec<Vec3> = frame.draws.iter().flat_map(|draw| world.corners(frame, draw)).collect();
    let expected = expected_corners(world, id);
    assert_eq!(drawn.len(), expected.len());
    for (a, b) in drawn.iter().zip(&expected) {
        assert!(a.distance(*b) < tolerance, "{a} is not {b}");
    }
}

#[test]
fn a_model_follows_its_animation() {
    let mut world = world_with_flag();
    // The command comes before the model is there, as from a server.
    wave(&mut world, 1, 10.0);
    let frame = world.draw();
    let origin = Vec3::Z * 100.0;
    let square =
        |at: Vec3| [Vec3::ZERO, Vec3::Y, Vec3::ONE.with_z(0.0), Vec3::X].map(|c| at + c * 10.0);
    let triangles = |[a, b, c, d]: [Vec3; 4]| [a, b, c, a, c, d];
    let corners = world.corners(&frame, &frame.draws[0]);
    for (a, b) in corners.iter().zip(triangles(square(origin))) {
        assert_near(*a, b);
    }

    // Half way: the tip has moved by 20, and the corner that follows both joints by 10.
    world.step(0.5);
    let frame = world.draw();
    assert_eq!(frame.draws.len(), 2);
    assert_eq!(world.shown(&frame), [RED, GREEN].map(|t| world.image(t)));
    let [mut first, mut second] = [square(origin), square(origin + Vec3::X * 20.0)];
    first[1].x += 20.0;
    first[2].x += 20.0;
    second[1].x += 10.0;
    second[2].x += 20.0;
    for (draw, square) in frame.draws.iter().zip([first, second]) {
        for (a, b) in world.corners(&frame, draw).iter().zip(triangles(square)) {
            // Shares are kept in steps of 1/255.
            assert!(a.distance(b) < 0.1, "{a} is not {b}");
        }
    }
    check_skinning(&world, &frame, 1, 0.1);
    // Both draw calls use the same matrices, so that they need to be sent once only.
    assert_eq!(frame.draws[0].bones, Some(0..2));
    assert_eq!(frame.draws[1].bones, Some(0..2));
    assert_eq!(frame.bones.len(), 2);
}

#[test]
fn objects_share_a_model_but_not_its_pose() {
    let mut world = world_with_flag();
    world.add(
        2,
        Vec3::new(-3.0, 0.0, 12.0),
        ObjectProperties { visual_size: Vec3::new(2.0, 0.5, 1.0), ..model("flag.b3d") },
    );
    world.draw();
    wave(&mut world, 1, 10.0);
    wave(&mut world, 2, 20.0);
    world.step(0.25);
    let frame = world.draw();
    assert_eq!((world.sent, world.gpu.len()), (1, 1));
    let bones: Vec<_> = frame.draws.iter().map(|d| d.bones.clone().unwrap()).collect();
    assert_eq!(bones, [0..2, 0..2, 2..4, 2..4]);
    for (id, draws) in [(1, 0..2), (2, 2..4)] {
        let one = ModelFrame { draws: frame.draws[draws].to_vec(), bones: frame.bones.clone() };
        check_skinning(&world, &one, id, 0.1);
    }
}

#[test]
fn bones_can_be_asked_for() {
    let mut world = world_with_flag();
    let bones = world.view.bones();
    assert_eq!(bones.bone(1, "tip"), None);
    wave(&mut world, 1, 10.0);
    world.change(1, |p| p.visual_size = Vec3::splat(3.0));
    world.draw();
    world.step(0.5);
    world.draw();
    // In the space of the model: the size of the object is not in it.
    let tip = bones.bone(1, "tip").unwrap();
    assert_near(tip.translation.into(), Vec3::new(20.0, 10.0, 0.0));
    assert_eq!(bones.bone(1, "Tip"), None);
    assert_eq!(bones.bone(2, "tip"), None);
    world.change(1, |p| p.visual = ObjectVisual::Cube);
    world.draw();
    assert_eq!(bones.bone(1, "tip"), None);
}

#[test]
fn attached_objects_follow_bones_in_the_same_frame() {
    let mut world = world_with_flag();
    wave(&mut world, 1, 10.0);
    world.add(2, Vec3::ZERO, looks(ObjectVisual::Cube, &[BLUE]));
    world.attach(2, 1, "tip", false);
    world.draw();
    for _ in 0..3 {
        world.step(0.1);
        world.draw();
    }
    world.step(0.2);
    let frame = world.draw();
    // Half of the way is done.
    let place = Vec3::new(20.0, 10.0, 100.0);
    assert_near(world.object(2).pose().translation.into(), place);
    let cube = frame.draws.last().unwrap();
    assert_near(cube.world.w_axis.truncate(), place);

    // The same with a parent that is not drawn, and with one behind the camera.
    world.change(1, |p| p.is_visible = false);
    world.step(0.1);
    let frame = world.draw();
    assert_eq!(frame.draws.len(), 2, "a cube with two textures");
    assert_near(frame.draws[0].world.w_axis.truncate(), Vec3::new(24.0, 10.0, 100.0));

    world.change(1, |p| p.is_visible = true);
    let in_front = Attachment {
        parent: 1,
        bone: "tip".into(),
        position: Vec3::Z * 300.0,
        rotation: Vec3::ZERO,
    };
    world.game.objects.attach(2, in_front, false);
    let motion =
        ruanti_sim::objects::ObjectMotion { position: Vec3::Z * -200.0, ..Default::default() };
    world.game.objects.set_motion(1, &motion);
    world.step(0.1);
    let frame = world.draw();
    assert_eq!(frame.draws.len(), 2, "only the cube");
    assert_near(frame.draws[0].world.w_axis.truncate(), Vec3::new(28.0, 10.0, 100.0));
}

#[test]
fn bones_moved_by_the_server() {
    let mut world = world_with_flag();
    wave(&mut world, 1, 3.0);
    let update = BoneOverrideUpdate {
        position: Vec3::new(1.0, 2.0, 3.0),
        rotation: Vec3::new(40.0, -75.0, 110.0),
        scale: Vec3::new(1.0, 2.0, 0.5),
        durations: [0.0, 0.4, 1.0],
        absolute: [false, true, false],
    };
    let BoneOverrideUpdate { position, rotation, scale, durations, absolute } = update;
    let target = BoneTarget { position, rotation, scale, durations, absolute };
    world.object(1).set_bone("tip".into(), &target);
    // It does not matter that there is no such bone.
    world.object(1).set_bone("top".into(), &target);
    world.draw();

    // The model crate does the same by itself.
    let mut animator = Animator::new(world.view.poses.lock().animator(1).unwrap().model().clone());
    animator.play(&TrackId::Index(0), TrackAnim::new(0.0, 10.0, 3.0)).unwrap();
    animator.set_bone_override("tip", &update);
    for _ in 0..5 {
        world.step(0.2);
        animator.advance(0.2);
        let frame = world.draw();
        check_skinning(&world, &frame, 1, 0.2);
        let bone = world.view.bones().bone(1, "tip").unwrap();
        let expected = animator.bone_transform("tip").unwrap();
        assert!(Mat4::from(bone).abs_diff_eq(expected, 1e-3), "{bone} is not {expected}");
    }

    // Back to the animation.
    let target = BoneTarget {
        position: Vec3::ZERO,
        rotation: Vec3::ZERO,
        scale: Vec3::ONE,
        durations: [0.0; 3],
        absolute: [false; 3],
    };
    world.object(1).set_bone("tip".into(), &target);
    world.object(1).set_bone("top".into(), &target);
    world.step(0.2);
    world.draw();
    let bone = world.view.bones().bone(1, "tip").unwrap();
    let (_, rotation, _) = bone.to_scale_rotation_translation();
    assert!(rotation.angle_between(Quat::IDENTITY) < 1e-3);
}

#[test]
fn a_model_with_many_joints_is_split() {
    // A row of squares, each on a joint of its own that moves up at its own speed.
    let count = 150;
    let places: Vec<Vec3> = (0..count).map(|i| Vec3::X * i as f32 * 0.1).collect();
    let mut inside = vec![b3d::squares(&[&places[..40], &places[40..]])];
    inside.extend((0..count).map(|i| {
        let weights: Vec<_> = (4 * i..4 * i + 4).map(|v| (v, 1.0)).collect();
        let place = places[i as usize];
        let up = place + Vec3::Y * i as f32 * 0.1;
        let keys = b3d::moves(&[(0, place), (10, up)]);
        b3d::joint(&format!("joint {i}"), place, &[b3d::bone(&weights), keys])
    }));
    let mut world = World::with(model("row.b3d"));
    world.files.insert("row.b3d".into(), b3d::file(b3d::joint("root", Vec3::ZERO, &inside)));
    wave(&mut world, 1, 10.0);
    world.draw();
    world.step(0.73);
    let frame = world.draw();
    check_skinning(&world, &frame, 1, 0.02);
    let bones: Vec<_> = frame.draws.iter().map(|draw| draw.bones.clone().unwrap()).collect();
    // The first material, as much of the second as still fits, and the rest.
    assert_eq!(bones, [0..128, 0..128, 128..150]);
    let counts: Vec<_> = frame.draws.iter().map(|draw| draw.indices.len()).collect();
    assert_eq!(counts, [40 * 6, 88 * 6, 22 * 6]);
}

#[test]
fn a_joint_can_carry_a_part_without_skin() {
    let text = "xof 0303txt 0032
Frame Root {
 FrameTransformMatrix { 1,0,0,0, 0,1,0,0, 0,0,1,0, 0,5,0,1;; }
 Mesh { 3; 0;0;0;, 0;10;0;, 10;10;0;; 1; 3;0,1,2;; }
}
AnimationSet Walk { Animation { { Root }
 AnimationKey { 2; 2; 0;3;0,5,0;;, 10;3;20,5,0;;; }
} }";
    let mut world = World::with(model("sign.x"));
    world.files.insert("sign.x".into(), text.into());
    wave(&mut world, 1, 10.0);
    world.draw();
    world.step(0.5);
    let frame = world.draw();
    let [draw] = &frame.draws[..] else { panic!("one triangle is one draw call") };
    assert_eq!(draw.bones, None);
    let corners = world.corners(&frame, draw);
    let expected = [[10.0, 5.0], [10.0, 15.0], [20.0, 15.0]];
    for (corner, [x, y]) in corners.iter().zip(expected) {
        assert_near(*corner, Vec3::new(x, y, 100.0));
    }
}

#[test]
fn a_model_can_come_late_or_be_broken() {
    let mut world = World::with(model("flag.b3d"));
    wave(&mut world, 1, 10.0);
    assert!(world.draw().draws.is_empty());
    let arrive = |world: &mut World, bytes: Vec<u8>| {
        world.arrive("flag.b3d", MediaKind::Model, bytes);
        world.draw().draws.len()
    };
    let half = flag()[..200].to_vec();
    assert_eq!(arrive(&mut world, half), 0);
    assert_eq!(world.draw().draws.len(), 0);
    assert_eq!(arrive(&mut world, flag()), 2);
    // The animation that was asked for meanwhile plays.
    world.step(0.5);
    world.draw();
    let tip = world.view.bones().bone(1, "tip").unwrap();
    assert_near(tip.translation.into(), Vec3::new(20.0, 10.0, 0.0));
    // A new version replaces the old one, on the GPU too.
    let square = b3d::squares(&[&[Vec3::ZERO]]);
    assert_eq!(arrive(&mut world, b3d::file(b3d::joint("x", Vec3::ZERO, &[square]))), 1);
    assert_eq!(world.gpu.len(), 1);
    assert_eq!(arrive(&mut world, Vec::new()), 0);
    assert_eq!(world.gpu.len(), 0);
}

#[test]
fn what_is_gone_is_freed() {
    let mut world = world_with_flag();
    world.add(2, Vec3::Z * 10.0, model("flag.b3d"));
    world.draw();
    assert_eq!((world.view.looks.len(), world.view.poses.lock().len()), (2, 2));
    assert!(world.game.objects.remove(1));
    world.view.event(&GameEvent::ObjectRemoved(1), &world.game);
    assert_eq!((world.view.looks.len(), world.view.poses.lock().len()), (1, 1));
    // Without an event it is noticed in the next frame.
    world.game.objects.clear();
    world.draw();
    assert_eq!((world.view.looks.len(), world.view.poses.lock().len()), (0, 0));

    // The model stays for a while, in case another object of the kind comes along.
    world.step(50.0);
    world.draw();
    assert_eq!((world.gpu.len(), world.view.models.len()), (1, 1));
    world.step(15.0);
    world.draw();
    assert_eq!((world.gpu.len(), world.view.models.len(), world.meshes.live()), (0, 0, 0));
}

#[test]
fn a_model_in_use_stays_however_far_away_it_is() {
    let mut world = world_with_flag();
    world.camera = camera(Vec3::ZERO, Vec3::NEG_Z);
    for _ in 0..5 {
        world.step(30.0);
        assert!(world.draw().draws.is_empty());
    }
    world.camera = camera(Vec3::ZERO, Vec3::Z);
    assert_eq!(world.draw().draws.len(), 2);
    assert_eq!(world.sent, 1);
}

#[test]
fn a_new_graphics_context_gets_everything_again() {
    let mut world = world_with_flag();
    world.add(2, Vec3::Z * 10.0, looks(ObjectVisual::Cube, &[RED]));
    world.add(3, Vec3::Z * 10.0, looks(ObjectVisual::Sprite, &[RED]));
    let before = world.draw();
    assert_eq!(world.sent, 3);
    world.gpu.clear();
    world.images.forget_gpu();
    world.meshes.forget_gpu();
    world.view.forget_gpu();
    // Something else takes the first number, so the old ones would show wrong things.
    world.with_assets(|assets| {
        assets.meshes.add(MeshLayout::Fx, Vec::new(), Vec::new(), assets.cmds)
    });
    let after = world.draw();
    assert_eq!(world.sent, 7);
    assert_eq!(before.draws.len(), after.draws.len());
    check_skinning(&world, &ModelFrame { draws: after.draws[..2].to_vec(), ..after }, 1, 0.1);
}

#[test]
fn the_player_does_not_see_the_own_head() {
    let mut world = World::new();
    world.files.insert("flag.b3d".into(), flag());
    world.add_named(1, ME, Vec3::Z * 10.0, model("flag.b3d"));
    world.add(2, Vec3::ZERO, looks(ObjectVisual::Sprite, &[RED]));
    world.add(3, Vec3::ZERO, looks(ObjectVisual::Sprite, &[GREEN]));
    world.add(4, Vec3::ZERO, looks(ObjectVisual::Sprite, &[BLUE]));
    // The second is meant to be seen in first person too. The fourth hangs on the third.
    world.attach(2, 1, "tip", true);
    world.attach(3, 1, "tip", false);
    world.attach(4, 3, "", false);
    // The own object is where the player is.
    world.game.player.set_position(Vec3::Z * 100.0);
    world.step(0.0);
    let frame = world.draw();
    assert_eq!(world.shown(&frame), [world.image(RED)]);
    assert_near(frame.draws[0].world.w_axis.truncate(), Vec3::new(0.0, 10.0, 100.0));

    for mode in [CameraMode::Third, CameraMode::ThirdFront] {
        world.game.camera_mode = mode;
        world.game.objects.set_first_person(false);
        let frame = world.draw();
        assert_eq!(world.shown(&frame), [RED, GREEN, RED, GREEN, BLUE].map(|t| world.image(t)));
    }
}

#[test]
fn an_object_waits_for_the_word_of_the_server() {
    let mut world = World::new();
    let init = ObjectInit { id: 1, position: Vec3::Z * 100.0, ..Default::default() };
    world.game.objects.add(init);
    world.object(1).set_properties(looks(ObjectVisual::Cube, &[RED]), true);
    world.pose();
    assert!(world.draw().draws.is_empty());
    world.attach(1, 0, "", false);
    assert!(!world.draw().draws.is_empty());
}

/// A simple source of numbers that is the same every time.
struct Random(u32);

impl Random {
    /// From -1 to 1.
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 8) as f32 / (1 << 23) as f32 - 1.0
    }

    fn vector(&mut self) -> Vec3 {
        Vec3::new(self.next(), self.next(), self.next())
    }
}

/// Whatever is left out must not have a corner on the screen.
#[test]
fn only_what_is_out_of_view_is_left_out() {
    let mut random = Random(7);
    let visuals =
        [ObjectVisual::Mesh, ObjectVisual::Cube, ObjectVisual::Sprite, ObjectVisual::UprightSprite];
    let (mut drawn, mut left_out) = (0, 0);
    for round in 0..600 {
        let place = random.vector() * 8.0;
        let properties = ObjectProperties {
            mesh: "flag.b3d".into(),
            visual_size: random.vector() * 3.0,
            ..looks(visuals[round % visuals.len()], &[RED, GREEN])
        };
        let mut world = World::new();
        world.files.insert("flag.b3d".into(), flag());
        let name = if round % 3 == 0 { "someone" } else { "" };
        world.add_named(1, name, place, properties);
        wave(&mut world, 1, 10.0);
        if round % 2 == 0 {
            let target = BoneTarget {
                position: random.vector() * 30.0,
                rotation: random.vector() * 180.0,
                scale: random.vector() * 3.0,
                durations: [0.5; 3],
                absolute: [round % 4 == 0; 3],
            };
            world.object(1).set_bone("tip".into(), &target);
        }
        world.draw();
        world.object(1).rotation = random.vector() * 180.0;
        world.step(random.next().abs());

        let here = camera(Vec3::ZERO, random.vector());
        world.camera = here;
        if !world.draw().draws.is_empty() {
            drawn += 1;
            continue;
        }
        left_out += 1;
        // Step back to get its corners. Sprites turn with the camera, so it must not turn.
        world.camera = camera(place - here.direction * 200.0, here.direction);
        let frame = world.draw();
        assert!(!frame.draws.is_empty());
        for corner in frame.draws.iter().flat_map(|draw| world.corners(&frame, draw)) {
            let clip = clip_matrix(&here) * (corner - here.offset.as_vec3() * BS).extend(1.0);
            let is_seen = clip.w > 0.0 && clip.x.abs() < clip.w && clip.y.abs() < clip.w;
            assert!(!is_seen, "round {round}: {corner} is on the screen");
        }
    }
    assert!(drawn > 100 && left_out > 100, "{drawn} {left_out}");
}

#[test]
fn a_track_that_stops_or_starts_changes_the_pose() {
    let mut world = world_with_flag();
    world.draw();
    let tip = |world: &World| world.view.bones().bone(1, "tip").unwrap().translation.x;
    assert_eq!(tip(&world), 0.0);
    wave(&mut world, 1, 10.0);
    world.step(0.5);
    world.draw();
    assert!((tip(&world) - 20.0).abs() < 0.01);
    // A pose does not change by being drawn again.
    world.draw();
    assert!((tip(&world) - 20.0).abs() < 0.01);
    world.object(1).stop_animation(Track::Number(0));
    world.step(0.1);
    world.draw();
    assert_eq!(tip(&world), 0.0);

    // From one pose to another in a second.
    wave(&mut world, 1, 10.0);
    world.step(0.5);
    world.draw();
    let blended =
        Animation { blend_duration: 1.0, ..Animation::new(Vec2::new(10.0, 10.0), 0.0, None) };
    world.object(1).set_animation(Track::Number(0), blended);
    world.step(0.25);
    world.draw();
    let mut animator = Animator::new(world.view.poses.lock().animator(1).unwrap().model().clone());
    animator.set_tracks(&BTreeMap::from([(0, TrackAnim::new(0.0, 10.0, 10.0))]));
    animator.advance(0.5);
    let blended = TrackAnim { blend: 1.0, ..TrackAnim::new(10.0, 10.0, 0.0) };
    animator.play(&TrackId::Index(0), blended).unwrap();
    animator.advance(0.25);
    let expected = animator.bone_transform("tip").unwrap().w_axis.x;
    assert!((tip(&world) - expected).abs() < 0.01 && expected > 20.0 && expected < 40.0);
}
