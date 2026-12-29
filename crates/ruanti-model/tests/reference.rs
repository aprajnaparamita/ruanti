//! Compares loading, posing and skinning with what Luanti's own code computed for the same
//! files. `reference/README.md` tells how the expected values were made.
//!
//! Besides the files in `reference/handmade` this needs models that are not part of this
//! repository, from Mineclonia and Luanti's devtest game. What is missing is left out.
use glam::{Mat4, Vec3};
use ruanti_model::{Animator, BoneOverrideUpdate, Model, TrackAnim, TrackId};
use ruanti_types::Aabb;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::PathBuf;
use std::sync::Arc;

/// Has to be the number the harness was run with.
const SAMPLES: usize = 2;

fn model_folder(game: &str) -> PathBuf {
    match game {
        "mineclonia" => std::env::var_os("MINECLONIA").map_or_else(
            || PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("dev/mineclonia"),
            PathBuf::from,
        ),
        "devtest" => {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.ref/luanti/games/devtest")
        }
        "handmade" => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/reference/handmade"),
        // For comparing other files, see README.md.
        _ => std::env::var_os("EXTRA_MODELS").unwrap_or_default().into(),
    }
}

/// Writes the same text as `harness.cpp`.
struct Dump {
    text: String,
    samples: usize,
}

impl Dump {
    fn sampled(&self, len: usize) -> impl Iterator<Item = usize> + use<> {
        (0..len).step_by(len.div_ceil(self.samples).max(1))
    }

    fn words(&mut self, first: &str, floats: impl IntoIterator<Item = f32>) {
        self.text += first;
        for f in floats {
            write!(self.text, " {f}").unwrap();
        }
        self.text.push('\n');
    }

    fn pose(&mut self, name: &str, a: &Animator) {
        writeln!(self.text, "pose {name}").unwrap();
        self.text += "frames";
        for (i, t) in a.tracks() {
            write!(self.text, " {i} {}", t.frame).unwrap();
        }
        self.text.push('\n');
        self.words("box", corners(a.bounds()));
        // Without joints the harness has nothing more to say about a pose.
        if a.model().format == ruanti_model::Format::Obj {
            return;
        }
        for i in self.sampled(a.joint_transforms().len()) {
            self.words(&format!("joint {i}"), matrix(a.joint_transforms()[i]));
        }
        for (b, (positions, normals)) in a.skin().into_iter().enumerate() {
            for i in self.sampled(positions.len()) {
                let values = positions[i]
                    .to_array()
                    .into_iter()
                    .chain(normals[i].to_array());
                self.words(&format!("skinned {b} {i}"), values);
            }
        }
    }

    fn model(&mut self, model: Model) {
        self.words("box", corners(model.bounds));
        for (b, buffer) in model.buffers.iter().enumerate() {
            let (vertices, indices) = (buffer.positions.len(), buffer.indices.len());
            let head = format!("buffer {b} {vertices} {indices} {}", buffer.texture_slot);
            self.words(&head, corners(buffer.bounds));
            for i in self.sampled(vertices) {
                write!(self.text, "vertex {b} {i}").unwrap();
                let (p, n, uv) = (buffer.positions[i], buffer.normals[i], buffer.uvs[i]);
                for f in [p.x, p.y, p.z, n.x, n.y, n.z, uv.x, uv.y] {
                    write!(self.text, " {f}").unwrap();
                }
                write!(self.text, " {}", buffer.colors[i].0).unwrap();
                if let Some(skin) = &buffer.skin {
                    for (joint, weight) in skin.joints[i].iter().zip(skin.weights[i]) {
                        write!(self.text, " {joint} {weight}").unwrap();
                    }
                }
                self.text.push('\n');
            }
            for i in self.sampled(indices) {
                writeln!(self.text, "index {b} {i} {}", buffer.indices[i]).unwrap();
            }
        }
        if model.format != ruanti_model::Format::Obj {
            let (animatable, skin) = (model.is_animatable(), model.has_skin());
            writeln!(
                self.text,
                "skinned_mesh {} {}",
                animatable as u8, skin as u8
            )
            .unwrap();
            for (i, joint) in model.joints.iter().enumerate() {
                let parent = joint.parent.map_or(-1, i32::from);
                let name = joint.name.as_deref().map_or("-".into(), escape);
                writeln!(self.text, "bone {i} {parent} {name}").unwrap();
            }
            for (i, track) in model.animations.iter().enumerate() {
                let keys: usize = track
                    .joints
                    .iter()
                    .map(|k| k.position.keys.len() + k.rotation.keys.len() + k.scale.keys.len())
                    .sum();
                let (end, joints, name) = (track.end_frame, track.joints.len(), &track.name);
                writeln!(
                    self.text,
                    "track {i} {end} {joints} {keys} {}",
                    escape(name)
                )
                .unwrap();
            }
        }
        self.poses(&Arc::new(model));
    }

    fn poses(&mut self, model: &Arc<Model>) {
        let mut a = Animator::new(model.clone());
        a.advance(0.0);
        self.pose("rest", &a);

        for t in 0..model.animations.len().min(2) as u16 {
            let id = TrackId::Index(t);
            let end = model.animations[t as usize].end_frame;
            for at in [0.0, 0.13, 0.5, 0.77, 1.0] {
                let mut a = Animator::new(model.clone());
                let anim = TrackAnim {
                    frame: at * end,
                    ..TrackAnim::new(0.0, end, 0.0)
                };
                a.play(&id, anim).unwrap();
                a.advance(0.0);
                self.pose(&format!("at {t} {at}"), &a);
            }
            let mut a = Animator::new(model.clone());
            a.play(&id, TrackAnim::new(end * 0.2, end * 0.6, end * -0.7))
                .unwrap();
            a.advance(0.0);
            (0..4).for_each(|_| a.advance(0.23));
            self.pose(&format!("reverse {t}"), &a);
            let once = TrackAnim {
                looped: false,
                blend: 0.4,
                ..TrackAnim::new(end * 0.7, end * 9.0, end * 0.5)
            };
            a.play(&id, once).unwrap();
            (0..3).for_each(|_| a.advance(0.09));
            self.pose(&format!("blend {t}"), &a);
            a.advance(0.7);
            self.pose(&format!("finished {t}"), &a);
        }
        if model.animations.len() > 1 {
            let mut a = Animator::new(model.clone());
            for t in 0..2u16 {
                let end = model.animations[t as usize].end_frame;
                let anim = TrackAnim {
                    priority: 1 - i32::from(t),
                    ..TrackAnim::new(0.0, end, end * 0.3)
                };
                a.play(&TrackId::Index(t), anim).unwrap();
            }
            a.advance(0.0);
            a.advance(1.234);
            self.pose("two", &a);
        }
        if !model.joints.is_empty() && model.is_animatable() {
            let mut a = Animator::new(model.clone());
            for name in model.joints.iter().filter_map(|j| j.name.as_deref()) {
                let n = a.bone_overrides().len();
                if n == 3 {
                    break;
                }
                if a.bone_overrides().contains_key(name) {
                    continue;
                }
                let update = BoneOverrideUpdate {
                    position: Vec3::new(0.5, -1.0, 2.0),
                    rotation: Vec3::new(20.0, 50.0, -35.0),
                    scale: Vec3::new(1.5, 0.5, 1.0),
                    durations: [if n == 2 { 1.0 } else { 0.0 }, 0.8, 0.3],
                    absolute: [n == 1, n == 2, n == 0],
                };
                a.set_bone_override(name, &update);
            }
            if let Some(track) = model.animations.first() {
                let end = track.end_frame;
                a.play(&TrackId::Index(0), TrackAnim::new(0.0, end, end * 0.31))
                    .unwrap();
            }
            a.advance(0.0);
            a.advance(0.4);
            self.pose("override", &a);
            a.advance(0.6);
            self.pose("overridden", &a);
        }
    }
}

fn corners(b: Aabb) -> impl Iterator<Item = f32> {
    b.min.to_array().into_iter().chain(b.max.to_array())
}

fn matrix(m: Mat4) -> [f32; 16] {
    m.to_cols_array()
}

fn escape(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.bytes() {
        if c <= b' ' || c == b'"' || c == b'%' || c >= 127 {
            write!(out, "%{c:02x}").unwrap();
        } else {
            out.push(c as char);
        }
    }
    out + "\""
}

/// Largest difference that counts as equal, for a model of the given size. Matrices are
/// multiplied in another order than in Luanti, which costs a few of the last digits.
fn tolerance(line: &str, size: f32) -> f32 {
    match line.split(' ').next() {
        Some("box" | "buffer" | "vertex" | "joint" | "skinned") => 2e-5 * size.max(1.0),
        _ => 1e-4,
    }
}

fn same(ours: &str, theirs: &str, size: f32) -> bool {
    let tolerance = tolerance(theirs, size);
    let (mut a, mut b) = (ours.split(' '), theirs.split(' '));
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) if x == y => {}
            (Some(x), Some(y)) => match (x.parse::<f32>(), y.parse::<f32>()) {
                (Ok(x), Ok(y)) if (x - y).abs() <= tolerance.max(y.abs() * 1e-6) => {}
                (Ok(x), Ok(y)) if x.is_nan() && y.is_nan() => {}
                _ => return false,
            },
            _ => return false,
        }
    }
}

#[test]
fn matches_luanti() {
    // A run with more samples per buffer can be compared as well.
    let (expected, samples) = match std::env::var("RUANTI_MODEL_REFERENCE") {
        Ok(path) => (std::fs::read_to_string(path).unwrap(), 100_000),
        Err(_) => (include_str!("reference/expected.txt").to_owned(), SAMPLES),
    };
    let mut models: BTreeMap<&str, (bool, &str)> = BTreeMap::new();
    for part in expected.split("model \"").skip(1) {
        let (head, body) = part.split_once('\n').unwrap();
        let (label, state) = head.split_once("\" ").unwrap();
        models.insert(label, (state == "ok", body));
    }
    assert!(!models.is_empty());

    let (mut compared, mut lines, mut wrong) = (0, 0, Vec::new());
    for (label, (loads, expected)) in models {
        let (game, path) = label.split_once('/').unwrap();
        let folder = model_folder(game);
        if !folder.exists() {
            eprintln!("skipped, not found: {label}");
            continue;
        }
        let bytes = std::fs::read(folder.join(path)).unwrap();
        compared += 1;
        let model = match Model::load(path, &bytes) {
            Ok(model) if loads => model,
            Err(_) if !loads => continue,
            other => {
                wrong.push(format!("{label}: {:?}", other.map(|_| "should not load")));
                continue;
            }
        };
        let size = corners(model.bounds).fold(0.0, |a, b| b.abs().max(a));
        let mut dump = Dump {
            text: String::new(),
            samples,
        };
        dump.model(model);
        let (ours, theirs): (Vec<&str>, Vec<&str>) =
            (dump.text.lines().collect(), expected.lines().collect());
        lines += ours.len();
        let mut pose = "";
        for (a, b) in ours.iter().zip(&theirs) {
            if b.starts_with("pose") {
                pose = b;
            }
            if !same(a, b, size) {
                wrong.push(format!("{label} ({pose}):\n  ours   {a}\n  luanti {b}"));
                break;
            }
        }
        if ours.len() != theirs.len() {
            wrong.push(format!(
                "{label}: {} lines, luanti {}",
                ours.len(),
                theirs.len()
            ));
        }
    }
    eprintln!("compared {compared} models, {lines} lines");
    assert!(
        wrong.is_empty(),
        "{} differences\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
