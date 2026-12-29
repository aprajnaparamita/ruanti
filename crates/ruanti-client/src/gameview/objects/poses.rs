//! How every animated object stands: its joints at this moment.
use glam::{Affine3A, Quat, Vec3};
use ruanti_model::{Animator, BoneProperty, Model, TrackAnim, TrackId};
use ruanti_sim::animation::{Animation, BoneOverride, Bones};
use ruanti_sim::collision::ObjectId;
use ruanti_sim::objects::Object;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

struct Posed {
    animator: Animator,
    /// The frame that the pose belongs to. `None` until the model was posed once.
    frame: Option<u32>,
}

/// The animators of all objects with a model.
#[derive(Default)]
pub struct Poses {
    objects: HashMap<ObjectId, Posed>,
}

impl Poses {
    /// Gives an object another model, or none.
    pub fn set_model(&mut self, object: ObjectId, model: Option<&Arc<Model>>) {
        match model {
            Some(model) => {
                let animator = Animator::new(model.clone());
                self.objects.insert(object, Posed { animator, frame: None });
            }
            None => {
                self.objects.remove(&object);
            }
        }
    }

    /// Poses an object as the simulation has it now, once per frame at most. Says whether its
    /// bones may have moved.
    pub fn update(&mut self, object: &Object, frame: u32) -> bool {
        let Some(posed) = self.objects.get_mut(&object.id) else { return false };
        let last = posed.frame.replace(frame);
        if last == Some(frame) {
            return false;
        }
        let is_played = play(&mut posed.animator, object);
        let is_bent = bend(&mut posed.animator, object);
        let moves = is_played || is_bent || last.is_none();
        if moves {
            // The simulation has moved time on already.
            posed.animator.advance(0.0);
        }
        moves
    }

    pub fn animator(&self, object: ObjectId) -> Option<&Animator> {
        self.objects.get(&object).map(|posed| &posed.animator)
    }

    /// Forgets objects that are gone.
    pub fn retain(&mut self, keep: impl Fn(ObjectId) -> bool) {
        self.objects.retain(|id, _| keep(*id));
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.objects.len()
    }
}

/// Brings the tracks to where the simulation has them. Says whether any was elsewhere.
fn play(animator: &mut Animator, object: &Object) -> bool {
    let track = |a: &Animation| TrackAnim {
        min_frame: a.min_frame,
        max_frame: a.max_frame,
        fps: a.fps,
        looped: a.looped,
        blend: a.blend_duration,
        priority: a.priority,
        frame: a.frame,
        blend_progress: a.blend_progress,
    };
    let (mut count, mut is_known, mut is_same) = (0, true, true);
    for (number, animation) in object.animations() {
        let known = animator.tracks().get(&number);
        count += 1;
        is_known &= known.is_some();
        is_same &= known == Some(&track(animation));
    }
    let is_known = is_known && count == animator.tracks().len();
    if is_known && is_same {
        return false;
    }
    if !is_known {
        animator.set_tracks(&BTreeMap::new());
    }
    for (number, animation) in object.animations() {
        // A track that the model does not have has nothing to show.
        let _ = animator.play(&TrackId::Index(number), track(animation));
    }
    true
}

/// Brings the bones that the server moves to where the simulation has them. Says whether any
/// was elsewhere.
fn bend(animator: &mut Animator, object: &Object) -> bool {
    let wanted = || object.bones.iter().filter_map(|(name, bone)| Some((name, still(bone)?)));
    let given = animator.bone_overrides();
    let mut count = 0;
    let is_same = wanted().all(|(name, bone)| {
        count += 1;
        given.get(name) == Some(&bone)
    });
    if is_same && count == given.len() {
        return false;
    }
    animator.set_bone_overrides(wanted().map(|(name, bone)| (name.clone(), bone)).collect());
    true
}

/// A bone moved by the server the way it is at this moment: the simulation knows how far it
/// has got, so the animator must not start on the way again. `None` if it has no effect.
fn still(bone: &BoneOverride) -> Option<ruanti_model::BoneOverride> {
    fn at<T: Copy>(value: T, absolute: bool) -> BoneProperty<T> {
        BoneProperty { previous: value, next: value, absolute, duration: 0.0 }
    }
    let position = at(bone.position(Vec3::ZERO), bone.position.absolute);
    let rotation = at(bone.rotation(Quat::IDENTITY), bone.rotation.absolute);
    let scale = at(bone.scale(Vec3::ONE), bone.scale.absolute);
    let has_effect = position.absolute
        || rotation.absolute
        || scale.absolute
        || position.next != Vec3::ZERO
        || rotation.next != Quat::IDENTITY
        || scale.next != Vec3::ONE;
    has_effect.then_some(ruanti_model::BoneOverride { position, rotation, scale, elapsed: 0.0 })
}

impl Bones for Poses {
    fn bone(&self, object: ObjectId, name: &str) -> Option<Affine3A> {
        self.animator(object)?.bone_transform(name).map(Affine3A::from_mat4)
    }
}

/// The poses, for the view that makes them and the game that asks for bones in between.
#[derive(Clone, Default)]
pub struct SharedPoses(Arc<Mutex<Poses>>);

impl SharedPoses {
    pub fn lock(&self) -> MutexGuard<'_, Poses> {
        // After a panic elsewhere the poses are at worst those of an earlier frame.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Bones for SharedPoses {
    fn bone(&self, object: ObjectId, name: &str) -> Option<Affine3A> {
        self.lock().bone(object, name)
    }
}
