//! Active objects: players and entities as the server describes them, moved smoothly
//! between its updates.
//!
//! Models are the renderer's business. It tells an object which animation tracks its
//! model has ([`Object::set_model`]) and answers where bones are ([`Bones`]).

use crate::animation::{
    Animation, BoneOverride, BoneTarget, Bones, LocalAnimations, LocalKind, ModelTrack, Smooth, Track,
};
use crate::collision::{Mover, ObjectColliders, ObjectId, World, move_simple};
use crate::dig::punch_damage;
use crate::light::{LightCurve, encode_light};
use crate::map::Map;
use crate::math::{
    Rotation, float_to_int, length, length_sq, modulo_360, normalized,
    wrap_degrees_0_360, wrap_degrees_180, wrapped_approach_shortest,
};
use crate::player::{Player, PlayerObject};
use crate::raycast::{
    Line, box_line_collision, match_object, match_player, rotated_box_line_collision,
};
use glam::{Affine3A, I16Vec2, Mat3, Vec2, Vec3};
use ruanti_types::{
    Aabb, BS, Color, Groups, Hit, ItemStack, LIGHT_SUN, NodeDefs, ObjectProperties, ObjectVisual,
    Pointabilities, PointabilityType, PointedThing, SoundSpec, ToolCapabilities,
};
use std::collections::{BTreeMap, HashMap};

/// Seconds between light updates of objects.
const LIGHT_INTERVAL: f32 = 0.21;
/// Longest chain of attached objects that is followed.
const MAX_CHAIN: usize = 64;
/// Animation commands kept for a model that is not loaded yet.
const MAX_DEFERRED: usize = 256;

// ---- one object ----

#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    /// The parent may be unknown (yet); then the object is not attached.
    pub parent: ObjectId,
    pub bone: String,
    pub position: Vec3,
    /// Degrees, Irrlicht's Euler order.
    pub rotation: Vec3,
}

/// What changed for the renderer since it last asked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ObjectChanges {
    /// Build the visual again from the properties.
    pub visual: bool,
    /// Properties' textures or the texture modifier.
    pub textures: bool,
    pub nametag: bool,
}

#[derive(Clone, Debug)]
struct Sprite {
    base: I16Vec2,
    base_set: bool,
    frames: u16,
    frame: u16,
    frame_length: f32,
    timer: f32,
    turns: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Nametag {
    pub text: String,
    pub color: Color,
    pub background: Option<Color>,
    pub font_size: Option<u32>,
    pub scale_z: bool,
    /// Height above the object's position in BS space.
    pub height: f32,
}

#[derive(Clone, Debug)]
pub struct Object {
    pub id: ObjectId,
    pub name: String,
    pub is_player: bool,
    pub is_local: bool,
    pub hp: u16,
    pub properties: ObjectProperties,
    pub armor_groups: Groups,
    /// Position by the server's data and physics; drawing uses the smooth one.
    pub raw_position: Vec3,
    pub velocity: Vec3,
    pub acceleration: Vec3,
    /// Degrees.
    pub rotation: Vec3,
    position: Smooth,
    smooth_rotation: Smooth,
    /// Turned by `automatic_rotate`, degrees.
    auto_yaw: f32,

    pub attachment: Option<Attachment>,
    force_visible: bool,
    visible: bool,

    /// Overrides by bone name.
    pub bones: HashMap<String, BoneOverride>,
    model: Option<Vec<ModelTrack>>,
    deferred: Vec<(Track, Animation)>,
    /// As set by the server, and as playing.
    server_animation: BTreeMap<u16, Animation>,
    playing: BTreeMap<u16, Animation>,
    local_animation: Option<Animation>,
    last_local: Option<(LocalKind, f32)>,
    /// Ranges of the client's own animations, if this is the local player.
    local_ranges: [Vec2; 4],

    sprite: Sprite,
    modifier: String,
    previous_modifier: String,
    /// Time left of the damage flash; negative if there is none.
    flash: f32,
    walked: f32,
    light: Color,
    light_due: bool,
    changes: ObjectChanges,
    /// World pose of the object, and of its visual including scale.
    pose: Affine3A,
    visual_pose: Affine3A,
}

/// First part of the packet that adds an object.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ObjectInit {
    pub id: ObjectId,
    pub name: String,
    pub is_player: bool,
    /// BS space.
    pub position: Vec3,
    pub rotation: Vec3,
    pub hp: u16,
}

/// Movement data from the server.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ObjectMotion {
    pub position: Vec3,
    pub velocity: Vec3,
    pub acceleration: Vec3,
    pub rotation: Vec3,
    pub interpolate: bool,
    pub is_end: bool,
    pub interval: f32,
}

fn wrapped(v: Vec3) -> Vec3 {
    Vec3::new(wrap_degrees_0_360(v.x), wrap_degrees_0_360(v.y), wrap_degrees_0_360(v.z))
}

fn scaled(b: &Aabb) -> Aabb {
    Aabb::new(b.min * BS, b.max * BS)
}

impl Object {
    fn new(init: ObjectInit, is_local: bool) -> Self {
        let third = Vec3::splat(1.0 / 3.0);
        let rotation = wrapped(init.rotation);
        Object {
            id: init.id,
            name: init.name,
            is_player: init.is_player,
            is_local,
            hp: init.hp,
            // The selection box before any properties arrive.
            properties: ObjectProperties {
                selectionbox: Aabb::new(-third, third),
                ..Default::default()
            },
            armor_groups: Groups::new(),
            raw_position: init.position,
            velocity: Vec3::ZERO,
            acceleration: Vec3::ZERO,
            rotation,
            position: Smooth::new(init.position),
            smooth_rotation: Smooth::new(rotation),
            auto_yaw: 0.0,
            attachment: None,
            force_visible: false,
            visible: false,
            bones: HashMap::new(),
            model: None,
            deferred: Vec::new(),
            server_animation: BTreeMap::new(),
            playing: BTreeMap::new(),
            local_animation: None,
            last_local: None,
            local_ranges: [Vec2::ZERO; 4],
            sprite: Sprite {
                base: I16Vec2::ZERO,
                base_set: false,
                frames: 1,
                frame: 0,
                frame_length: 0.2,
                timer: 0.0,
                turns: false,
            },
            modifier: String::new(),
            previous_modifier: String::new(),
            flash: -1.0,
            walked: 0.0,
            light: Color::WHITE,
            light_due: true,
            changes: ObjectChanges { visual: true, textures: true, nametag: true },
            pose: Affine3A::from_translation(init.position),
            visual_pose: Affine3A::from_translation(init.position),
        }
    }

    /// Smooth position in BS space, also while attached.
    pub fn position(&self) -> Vec3 {
        self.position.current
    }

    /// World pose of the object: name tags and sounds follow it.
    pub fn pose(&self) -> Affine3A {
        self.pose
    }

    /// World pose of the visual, including `visual_size` where that is a scale. Sprites
    /// have no rotation; they face the camera and their size is `visual_size` times BS.
    pub fn visual_pose(&self) -> Affine3A {
        self.visual_pose
    }

    /// Whether to draw it. The local player's own object is reported visible once the
    /// server attached or detached it, and must be hidden in first person by the caller.
    pub fn is_visible(&self) -> bool {
        self.visible && self.properties.is_visible
    }

    /// Light at the object for the shader, before day and night are mixed.
    pub fn light(&self) -> Color {
        self.light
    }

    pub fn take_changes(&mut self) -> ObjectChanges {
        std::mem::take(&mut self.changes)
    }

    /// `minimap_sent` is false for old servers, whose players are always on the minimap.
    pub fn set_properties(&mut self, mut new: ObjectProperties, minimap_sent: bool) {
        if !minimap_sent {
            new.show_on_minimap = self.is_player;
        }
        if self.is_local {
            new.show_on_minimap = false;
        } else if self.is_player && new.nametag.is_empty() {
            new.nametag.clone_from(&self.name);
        }
        let old = &self.properties;
        let legacy_texture = new.wield_item.is_empty()
            && matches!(new.visual, ObjectVisual::WieldItem | ObjectVisual::Item);
        let textures = old.textures != new.textures;
        let visual = old.backface_culling != new.backface_culling
            || old.is_visible != new.is_visible
            || old.shaded != new.shaded
            || old.use_texture_alpha != new.use_texture_alpha
            || old.node != new.node
            || old.mesh != new.mesh
            || old.visual != new.visual
            || old.visual_size != new.visual_size
            || old.wield_item != new.wield_item
            || old.colors != new.colors
            || (legacy_texture && textures);
        if visual && self.flash < 0.0 {
            self.previous_modifier.clone_from(&self.modifier);
        }
        self.changes.visual |= visual;
        self.changes.textures |= textures;
        self.changes.nametag = true;
        if !self.sprite.base_set {
            self.sprite.base_set = true;
            self.sprite.base = new.initial_sprite_basepos;
        }
        self.light_due |= old.glow != new.glow;
        self.properties = new;
    }

    pub fn nametag(&self) -> Option<Nametag> {
        let p = &self.properties;
        if self.is_local || p.nametag.is_empty() || p.nametag_color.a() == 0 {
            return None;
        }
        Some(Nametag {
            text: p.nametag.clone(),
            color: p.nametag_color,
            background: p.nametag_bgcolor,
            font_size: p.nametag_fontsize,
            scale_z: p.nametag_scale_z,
            height: (p.selectionbox.max.y + 0.3) * BS,
        })
    }

    // -- textures --

    /// To be appended to every texture of the object.
    pub fn texture_modifier(&self) -> &str {
        &self.modifier
    }

    fn change_modifier(&mut self, new: String) {
        self.previous_modifier = std::mem::replace(&mut self.modifier, new);
        self.changes.textures = true;
    }

    pub fn set_texture_modifier(&mut self, new: String) {
        if self.flash > 0.0 {
            self.flash = -1.0;
            self.change_modifier(self.previous_modifier.clone());
        }
        self.change_modifier(new);
    }

    /// Show the damage texture for a moment.
    fn start_flash(&mut self, damage: i32) {
        if self.flash >= 0.0 || self.properties.damage_texture_modifier.is_empty() {
            return;
        }
        let extra = if damage >= 2 { 0.05 * damage as f32 } else { 0.0 };
        self.flash = (0.05 + extra).min(1.0);
        self.change_modifier(format!(
            "{}{}",
            self.modifier, self.properties.damage_texture_modifier
        ));
    }

    /// Animate the sprite sheet. `turns` picks the column by the viewing direction.
    pub fn set_sprite(&mut self, base: I16Vec2, frames: u16, frame_length: f32, turns: bool) {
        self.sprite = Sprite {
            base,
            base_set: true,
            frames,
            frame: 0,
            frame_length,
            timer: self.sprite.timer,
            turns,
        };
    }

    /// Column and row in the sprite sheet, which has `spritediv` of them.
    pub fn sprite_cell(&self, camera: Vec3) -> (i32, i32) {
        let s = &self.sprite;
        let mut column = s.base.x as i32;
        let is_billboard =
            matches!(self.properties.visual, ObjectVisual::Sprite | ObjectVisual::Unknown);
        if s.turns && is_billboard {
            let d = normalized(self.position() - camera);
            column += if d.y > 0.75 {
                5
            } else if d.y < -0.75 {
                4
            } else {
                let mob_dir = (d.z as f64).atan2(d.x as f64) / std::f64::consts::PI * 180.0;
                let dir = wrap_degrees_180(mob_dir as f32 - self.rotation.y);
                let faces = |to: f32| wrap_degrees_180(dir - to).abs() <= 45.1;
                [(0.0, 2), (90.0, 3), (180.0, 0), (-90.0, 1)]
                    .into_iter()
                    .find(|(to, _)| faces(*to))
                    .map_or(4, |(_, column)| column)
            };
        }
        (column, s.base.y as i32 + s.frame as i32)
    }

    // -- animation --

    /// Tell which tracks the loaded model has, or `None` while there is no model.
    pub fn set_model(&mut self, tracks: Option<Vec<ModelTrack>>) {
        self.model = tracks;
        let Some(tracks) = &self.model else { return };
        // Keep playing where possible.
        for (nr, a) in &self.playing {
            if let Some(s) = self.server_animation.get_mut(nr) {
                s.frame = a.frame;
            }
        }
        self.server_animation.retain(|nr, a| match tracks.get(*nr as usize) {
            Some(t) => {
                a.limit(t.max_frame);
                true
            }
            None => false,
        });
        self.playing = self.server_animation.clone();
        for (track, animation) in std::mem::take(&mut self.deferred) {
            self.set_animation(track, animation);
        }
    }

    fn resolve(&self, track: &Track) -> Option<(u16, f32)> {
        let tracks = self.model.as_ref()?;
        let nr = match track {
            Track::Number(nr) => *nr as usize,
            Track::Name(name) => tracks.iter().position(|t| t.name == *name)?,
        };
        Some((u16::try_from(nr).ok()?, tracks.get(nr)?.max_frame))
    }

    pub fn set_animation(&mut self, track: Track, mut animation: Animation) {
        if self.model.is_none() {
            self.deferred.retain(|(t, _)| *t != track);
            if self.deferred.len() < MAX_DEFERRED {
                self.deferred.push((track, animation));
            }
            return;
        }
        let Some((nr, max_frame)) = self.resolve(&track) else { return };
        animation.limit(max_frame);
        self.server_animation.insert(nr, animation);
        // The server names the ranges it gave for walking and digging; those the client
        // starts itself.
        let range = Vec2::new(animation.min_frame, animation.max_frame);
        if self.is_local && nr == 0 && self.local_ranges.contains(&range) {
            return;
        }
        if self.local_animation.take().is_some() {
            self.playing = self.server_animation.clone();
        } else {
            self.playing.insert(nr, animation);
        }
    }

    pub fn set_animation_speed(&mut self, track: Track, fps: f32) {
        if self.model.is_none() {
            self.deferred.iter_mut().filter(|(t, _)| *t == track).for_each(|(_, a)| a.fps = fps);
            return;
        }
        let Some((nr, _)) = self.resolve(&track) else { return };
        for list in [&mut self.server_animation, &mut self.playing] {
            if let Some(a) = list.get_mut(&nr) {
                a.fps = fps;
            }
        }
    }

    pub fn stop_animation(&mut self, track: Track) {
        self.deferred.retain(|(t, _)| *t != track);
        if let Some((nr, _)) = self.resolve(&track) {
            self.server_animation.remove(&nr);
            self.playing.remove(&nr);
        }
    }

    /// Animations to show by track number.
    pub fn animations(&self) -> impl Iterator<Item = (u16, &Animation)> {
        let own = self.local_animation.as_ref();
        let server = self.playing.iter().filter(move |_| own.is_none()).map(|(nr, a)| (*nr, a));
        own.map(|a| (0, a)).into_iter().chain(server)
    }

    fn play_local(&mut self, kind: LocalKind, speed: f32) {
        let has_tracks = self.model.as_ref().is_some_and(|m| !m.is_empty());
        if !has_tracks || self.last_local == Some((kind, speed)) {
            return;
        }
        let range = self.local_ranges[kind as usize];
        if range == Vec2::ZERO {
            if self.local_animation.take().is_some() {
                self.playing = self.server_animation.clone();
            }
            return;
        }
        self.local_animation = Some(Animation::new(range, speed, None));
        self.last_local = Some((kind, speed));
    }

    pub fn set_bone(&mut self, bone: String, target: &BoneTarget) {
        let new = BoneOverride::new(self.bones.get(&bone), target);
        self.bones.insert(bone, new);
    }

    // -- shape --

    /// Collision box in the world, if other things bump into this object.
    fn collision_box(&self) -> Option<Aabb> {
        let p = &self.properties;
        (p.physical && p.collide_with_objects)
            .then(|| scaled(&p.collisionbox).translated(self.raw_position))
    }

    /// Selection box around the position, if the object can be pointed at.
    pub fn selection_box(&self) -> Option<Aabb> {
        (self.is_visible() && !self.is_local).then(|| scaled(&self.properties.selectionbox))
    }

    /// Orientation of the selection box.
    pub fn selection_rotation(&self) -> Rotation {
        if !self.properties.rotate_selectionbox {
            return Rotation::IDENTITY;
        }
        let m = self.visual_pose.matrix3;
        let axis = |a: glam::Vec3A, or: Vec3| Vec3::from(a).try_normalize().unwrap_or(or);
        Rotation {
            x: axis(m.x_axis, Vec3::X),
            y: axis(m.y_axis, Vec3::Y),
            z: axis(m.z_axis, Vec3::Z),
        }
    }

    /// Pose of the visual inside the object: turning and scale.
    fn visual_in_object(&self) -> Affine3A {
        let size = self.properties.visual_size;
        let scale = match self.properties.visual {
            ObjectVisual::Cube | ObjectVisual::Mesh | ObjectVisual::Node => size,
            ObjectVisual::Item | ObjectVisual::WieldItem => size / 2.0,
            _ => Vec3::ONE,
        };
        let turn = Rotation::from_euler(Vec3::new(0.0, self.auto_yaw, 0.0));
        Affine3A::from_mat3(turn.matrix() * Mat3::from_diagonal(scale))
    }

    fn free_pose(&self) -> Affine3A {
        let is_sprite =
            matches!(self.properties.visual, ObjectVisual::Sprite | ObjectVisual::Unknown);
        let turn = if is_sprite {
            Rotation::IDENTITY
        } else if self.is_local {
            Rotation::from_pitch_yaw_roll(-self.rotation)
        } else {
            Rotation::from_pitch_yaw_roll(-self.smooth_rotation.current)
        };
        Affine3A::from_mat3_translation(turn.matrix(), self.position.current)
    }

    fn update_light(&mut self, map: &Map, defs: &NodeDefs, curve: &LightCurve) {
        self.light_due = false;
        let glow = self.properties.glow;
        if glow < 0 {
            return;
        }
        let b = &self.properties.collisionbox;
        let mut places = vec![b.min, b.max];
        if length_sq(b.max - b.min) >= 3.0 {
            places.push(b.center());
        }
        let mut best = None;
        for offset in places {
            let p = float_to_int(self.raw_position + offset * BS, BS);
            let Some(n) = map.try_node(p) else { continue };
            let light = curve.interior(n, defs, glow as i32);
            let is_brighter = |b: (u8, u8)| light.0.max(light.1) > b.0.max(b.1);
            if is_brighter(best.unwrap_or((0, 0))) {
                best = Some(light);
            } else {
                best = best.or(Some((0, 0)));
            }
        }
        let (day, night) = best.unwrap_or((LIGHT_SUN, 0));
        self.light = encode_light(day, night, glow as u8);
    }
}

// ---- all objects ----

/// Something to show or play because of an object.
#[derive(Clone, Debug, PartialEq)]
pub enum ObjectEvent {
    /// Position in nodes.
    Footstep { sound: SoundSpec, position: Vec3 },
}

/// A cloud to show where an object died. BS space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SmokePuff {
    pub position: Vec3,
    pub size: Vec2,
}

/// What a step of all objects depends on.
#[derive(Clone, Copy)]
pub struct ObjectContext<'a> {
    pub map: &'a Map,
    pub defs: &'a NodeDefs,
    pub curve: &'a LightCurve,
    pub bones: &'a dyn Bones,
    pub player: &'a Player,
    /// Setting and privilege are both on.
    pub fast: bool,
    pub free_move: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Objects {
    list: BTreeMap<ObjectId, Object>,
    player_name: String,
    local: Option<ObjectId>,
    /// The player's collision box in the world.
    player_box: Option<Aabb>,
    first_person: bool,
    animations: LocalAnimations,
    light_timer: f32,
}

impl Objects {
    pub fn new(player_name: &str) -> Self {
        Objects { player_name: player_name.into(), first_person: true, ..Default::default() }
    }

    /// Add an object, then apply the messages that came with it. Returns `None` if the
    /// number is taken or zero.
    pub fn add(&mut self, init: ObjectInit) -> Option<&mut Object> {
        let id = init.id;
        if id == 0 || self.list.contains_key(&id) {
            log::info!("object {id} cannot be added");
            return None;
        }
        let is_local = init.is_player && init.name == self.player_name;
        if is_local {
            self.local = Some(id);
        }
        let mut object = Object::new(init, is_local);
        object.local_ranges = self.animations.ranges;
        Some(self.list.entry(id).or_insert(object))
    }

    /// Remove an object. The local player's own one stays, and objects attached to the
    /// removed one wait for it to come back.
    pub fn remove(&mut self, id: ObjectId) -> bool {
        self.local != Some(id) && self.list.remove(&id).is_some()
    }

    pub fn clear(&mut self) {
        self.list.clear();
        self.local = None;
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
    pub fn get(&self, id: ObjectId) -> Option<&Object> {
        self.list.get(&id)
    }
    pub fn get_mut(&mut self, id: ObjectId) -> Option<&mut Object> {
        self.list.get_mut(&id)
    }
    pub fn iter(&self) -> impl Iterator<Item = &Object> {
        self.list.values()
    }
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Object> {
        self.list.values_mut()
    }

    /// The local player's own object.
    pub fn local(&self) -> Option<&Object> {
        self.list.get(&self.local?)
    }

    /// Whether the player's steps can be heard.
    pub fn player_makes_footsteps(&self) -> bool {
        self.local().is_none_or(|o| o.properties.makes_footstep_sound)
    }

    pub fn set_local_animations(&mut self, animations: LocalAnimations) {
        self.animations = animations;
        if let Some(o) = self.local.and_then(|id| self.list.get_mut(&id)) {
            o.local_ranges = animations.ranges;
        }
    }

    /// The object this one is attached to, if it is known.
    pub fn parent(&self, id: ObjectId) -> Option<&Object> {
        self.list.get(&self.list.get(&id)?.attachment.as_ref()?.parent)
    }

    /// For `PlayerContext::object`.
    pub fn player_object(&self) -> Option<PlayerObject<'_>> {
        let o = self.local()?;
        Some(PlayerObject {
            id: o.id,
            step_height: o.properties.stepheight,
            step_up_mode: o.properties.step_up_mode,
            armor_groups: &o.armor_groups,
            attached_at: self.parent(o.id).map(|_| o.position()),
        })
    }

    /// Copy the parts of the object's properties that decide the player's movement. Call
    /// it when the properties of the local player's object change.
    pub fn apply_to_player(&self, player: &mut Player) {
        if let Some(o) = self.local() {
            player.collision_box = scaled(&o.properties.collisionbox);
            player.eye_height = o.properties.eye_height;
            player.zoom_fov = o.properties.zoom_fov;
        }
    }

    // -- messages --

    /// Take over movement data. Attached objects ignore it, apart from remembering it.
    pub fn set_motion(&mut self, id: ObjectId, m: &ObjectMotion) {
        let attached = self.parent(id).is_some();
        let Some(o) = self.list.get_mut(&id) else { return };
        o.raw_position = m.position;
        o.velocity = m.velocity;
        o.acceleration = m.acceleration;
        o.rotation = wrapped(m.rotation);
        if attached {
            return;
        }
        if !m.interpolate {
            o.position = Smooth::new(m.position);
        } else if !o.properties.physical {
            o.position.update(m.position, m.is_end, m.interval);
        }
        o.smooth_rotation.update(o.rotation, false, m.interval);
    }

    /// Attach an object, or detach it with a parent of zero.
    pub fn attach(&mut self, id: ObjectId, attachment: Attachment, force_visible: bool) {
        let parent = attachment.parent;
        if parent == id || self.is_ancestor(id, parent) {
            log::warn!("object {id} cannot be attached to its own child {parent}");
            return;
        }
        let hidden = self.first_person && parent != 0 && self.local == Some(parent);
        let Some(o) = self.list.get_mut(&id) else { return };
        o.attachment = (parent != 0).then_some(attachment);
        o.force_visible = force_visible;
        o.visible = force_visible || o.is_local || !hidden;
    }

    /// Whether `id` is above `of` in a chain of attachments.
    fn is_ancestor(&self, id: ObjectId, of: ObjectId) -> bool {
        let mut at = of;
        for _ in 0..=self.list.len() {
            match self.parent(at) {
                Some(p) if p.id == id => return true,
                Some(p) => at = p.id,
                None => return false,
            }
        }
        true
    }

    fn detach(&mut self, id: ObjectId) {
        if let Some(o) = self.list.get_mut(&id) {
            o.attachment = None;
            o.force_visible = false;
            o.visible = true;
        }
    }

    /// The server's word on an object's health after a punch. For the local player's
    /// object, `Player::hp` is to be set as well.
    pub fn set_hp(&mut self, id: ObjectId, hp: u16) -> Option<SmokePuff> {
        let o = self.list.get_mut(&id)?;
        let damage = o.hp as i32 - hp as i32;
        o.hp = hp;
        let mut puff = None;
        if damage > 0 {
            if hp == 0 {
                puff = Some(o.puff());
            } else {
                o.start_flash(damage);
            }
        }
        if hp == 0 {
            let is_player = o.is_player;
            self.detach(id);
            if !is_player {
                let is_child =
                    |o: &&Object| o.attachment.as_ref().is_some_and(|a| a.parent == id);
                let children: Vec<_> =
                    self.list.values().filter(is_child).map(|o| o.id).collect();
                children.into_iter().for_each(|c| self.detach(c));
            }
        }
        puff
    }

    /// Show the effect of the player's own punch before the server answers.
    pub fn punch(
        &mut self,
        id: ObjectId,
        tool: &ToolCapabilities,
        item: &ItemStack,
        time_from_last_punch: f32,
    ) -> Option<SmokePuff> {
        let o = self.list.get_mut(&id)?;
        let hit = punch_damage(&o.armor_groups, tool, item, time_from_last_punch)?;
        if hit.hp == 0 {
            return None;
        }
        let mut puff = None;
        if hit.hp < o.hp as i32 {
            o.hp = (o.hp as i32 - hit.hp).min(u16::MAX as i32) as u16;
        } else {
            o.hp = 0;
            puff = Some(o.puff());
        }
        o.start_flash(hit.hp);
        puff
    }

    // -- time --

    /// Children of the local player are hidden in first person unless forced.
    pub fn set_first_person(&mut self, on: bool) {
        self.first_person = on;
        let Some(local) = self.local else { return };
        for o in self.list.values_mut() {
            if o.attachment.as_ref().is_some_and(|a| a.parent == local) {
                o.visible = o.force_visible || !on;
            }
        }
    }

    /// Where the player is, for objects that bump into them. Before stepping either.
    pub fn set_player_box(&mut self, player: &Player) {
        self.player_box = Some(player.collision_box.translated(player.position()));
    }

    pub fn step(&mut self, ctx: &ObjectContext, dtime: f32) -> Vec<ObjectEvent> {
        self.set_player_box(ctx.player);
        self.light_timer += dtime;
        let light_due = self.light_timer >= LIGHT_INTERVAL;
        if light_due {
            self.light_timer = (self.light_timer - LIGHT_INTERVAL).min(LIGHT_INTERVAL);
        }
        let mut events = Vec::new();
        let ids: Vec<_> = self.list.keys().copied().collect();
        for id in ids {
            let attached = self.parent(id).is_some();
            let is_local = self.local == Some(id);
            if is_local {
                self.step_local(id, ctx, attached);
            }
            if attached {
                // The position follows in `update_poses`.
                if let Some(o) = self.list.get_mut(&id) {
                    o.velocity = Vec3::ZERO;
                    o.acceleration = Vec3::ZERO;
                }
            } else if !is_local {
                self.step_free(id, ctx, dtime, &mut events);
            }
            let Some(o) = self.list.get_mut(&id) else { continue };
            o.step_looks(dtime, attached);
            if light_due || o.light_due {
                o.update_light(ctx.map, ctx.defs, ctx.curve);
            }
        }
        self.update_poses(ctx.bones);
        events
    }

    fn step_local(&mut self, id: ObjectId, ctx: &ObjectContext, attached: bool) {
        let mut speed = self.animations.speed;
        let Some(o) = self.list.get_mut(&id) else { return };
        let player = ctx.player;
        o.rotation.y = wrap_degrees_0_360(player.yaw);
        o.smooth_rotation.current = o.rotation;
        if !attached {
            o.raw_position = player.position();
            o.position.current = o.raw_position;
        }
        if !o.visible {
            return;
        }
        o.velocity = Vec3::ZERO;
        o.acceleration = Vec3::ZERO;
        let control = &player.control;
        let walking = control.is_moving();
        let working = control.dig || control.place;
        let kind = match (walking && !attached, working && !attached) {
            (true, true) => LocalKind::WalkAndDig,
            (true, false) => LocalKind::Walk,
            (false, true) => LocalKind::Dig,
            (false, false) => LocalKind::Idle,
        };
        if kind != LocalKind::Idle {
            if walking {
                speed *= control.movement_speed;
            }
            if ctx.fast && (control.aux1 || (!player.touching_ground && ctx.free_move)) {
                speed *= 1.5;
            }
            if control.sneak && walking {
                speed /= 2.0;
            }
        }
        o.play_local(kind, speed);
    }

    fn step_free(
        &mut self,
        id: ObjectId,
        ctx: &ObjectContext,
        dtime: f32,
        events: &mut Vec<ObjectEvent>,
    ) {
        let Some(o) = self.list.get(&id) else { return };
        let (mut position, mut velocity) = (o.raw_position, o.velocity);
        let mut collided = None;
        if o.properties.physical {
            let mover = Mover {
                collision_box: scaled(&o.properties.collisionbox),
                step_height: o.properties.stepheight,
                step_up_mode: o.properties.step_up_mode,
                acceleration: o.acceleration,
                collide_with_objects: o.properties.collide_with_objects,
                this: Some(id),
            };
            let world = World { map: ctx.map, defs: ctx.defs, objects: self };
            let result = move_simple(&world, &mover, dtime, &mut position, &mut velocity);
            collided = Some(result.collides());
        } else {
            position += velocity * dtime + o.acceleration * (0.5 * dtime * dtime);
            velocity += o.acceleration * dtime;
        }

        let Some(o) = self.list.get_mut(&id) else { return };
        o.smooth_rotation.step_angles(dtime);
        let last = o.position.current;
        o.raw_position = position;
        o.velocity = velocity;
        match collided {
            Some(collided) => o.position.update(position, collided, dtime),
            None => o.position.retarget(position),
        }
        o.position.step(dtime);

        o.walked += length(last - o.position.current);
        if o.walked > 1.5 * BS {
            o.walked = 0.0;
            if o.properties.makes_footstep_sound {
                let foot = o.position.current * (1.0 / BS)
                    + Vec3::new(0.0, o.properties.collisionbox.min.y, 0.0);
                let below = float_to_int(foot - Vec3::new(0.0, 0.5, 0.0), 1.0);
                let mut sound = ctx.defs.get(ctx.map.node(below).content).sound_footstep.clone();
                if !sound.name.is_empty() {
                    sound.gain *= 0.6;
                    events.push(ObjectEvent::Footstep { sound, position: foot });
                }
            }
        }
    }

    /// Compute where everything is drawn, and where attached objects are. `step` does
    /// this; call it again if bones moved since.
    pub fn update_poses(&mut self, bones: &dyn Bones) {
        let mut done: HashMap<ObjectId, (Affine3A, Affine3A)> = HashMap::new();
        for id in self.list.keys() {
            // Up to the first object whose pose is known, then back down.
            let mut chain = Vec::new();
            let mut at = Some(*id);
            while let Some(id) = at.filter(|id| !done.contains_key(id)) {
                chain.push(id);
                at = self.parent(id).map(|p| p.id).filter(|_| chain.len() < MAX_CHAIN);
            }
            for id in chain.into_iter().rev() {
                let Some(o) = self.list.get(&id) else { continue };
                let parent = o.attachment.as_ref().and_then(|a| Some((a, done.get(&a.parent)?)));
                let pose = match parent {
                    None => o.free_pose(),
                    Some((a, (_, parent_visual))) => {
                        let bone = Some(&a.bone)
                            .filter(|b| !b.is_empty())
                            .and_then(|b| bones.bone(a.parent, b))
                            .unwrap_or(Affine3A::IDENTITY);
                        let own = Affine3A::from_mat3_translation(
                            Rotation::from_euler(a.rotation).matrix(),
                            a.position,
                        );
                        *parent_visual * bone * own
                    }
                };
                done.insert(id, (pose, pose * o.visual_in_object()));
            }
        }
        let attached: Vec<_> =
            self.list.keys().copied().filter(|id| self.parent(*id).is_some()).collect();
        for (id, (pose, visual)) in done {
            if let Some(o) = self.list.get_mut(&id) {
                o.pose = pose;
                o.visual_pose = visual;
            }
        }
        for id in attached {
            if let Some(o) = self.list.get_mut(&id) {
                o.raw_position = o.pose.translation.into();
                o.position.current = o.raw_position;
                o.position.target = o.raw_position;
            }
        }
    }

    // -- pointing --

    /// Objects on a line, for `raycast::point`.
    pub fn pointed(
        &self,
        line: &Line,
        pointabilities: Option<&Pointabilities>,
    ) -> Vec<PointedThing> {
        let vector = line.vector();
        let mut found = Vec::new();
        for (o, selection) in self.near_line(line) {
            let rel_start = line.start - o.position();
            let hit = if o.properties.rotate_selectionbox {
                rotated_box_line_collision(&selection, &o.selection_rotation(), rel_start, vector)
            } else {
                box_line_collision(&selection, rel_start, vector).map(|(p, n)| (p, n, n))
            };
            let Some((point, normal, raw_normal)) = hit else { continue };
            let rule = pointabilities.and_then(|p| {
                if o.is_player {
                    match_player(p, &o.armor_groups)
                } else {
                    match_object(p, &o.name, &o.armor_groups)
                }
            });
            let pointability = rule.unwrap_or(o.properties.pointable);
            if pointability == PointabilityType::Not {
                continue;
            }
            let point = point + o.position();
            let distance_sq = length_sq(point - line.start);
            found.push(PointedThing::Object {
                id: o.id,
                box_id: 0,
                raw_normal,
                hit: Hit { point, normal, distance_sq, pointability },
            });
        }
        found
    }

    /// Objects whose selection box may meet a line.
    fn near_line<'a>(&'a self, line: &Line) -> impl Iterator<Item = (&'a Object, Aabb)> {
        let max = length(line.vector());
        let dir = normalized(line.vector());
        let start = line.start;
        self.list.values().filter_map(move |o| {
            let b = o.selection_box()?;
            let c = o.position() + b.center() - start;
            let radius_sq = length_sq(b.extent()) / 4.0;
            let along = dir.dot(c);
            if length_sq(c) - along * along > radius_sq {
                return None;
            }
            let radius = radius_sq.sqrt();
            (along >= -radius && along <= max + radius).then_some((o, b))
        })
    }
}

impl Object {
    fn puff(&self) -> SmokePuff {
        let size = self.properties.visual_size;
        SmokePuff { position: self.raw_position, size: Vec2::new(size.x, size.y) * BS }
    }

    fn step_looks(&mut self, dtime: f32, attached: bool) {
        let s = &mut self.sprite;
        s.timer += dtime;
        if s.timer >= s.frame_length {
            s.timer -= s.frame_length;
            s.frame = if s.frame.saturating_add(1) >= s.frames { 0 } else { s.frame + 1 };
        }
        if self.flash >= 0.0 {
            self.flash -= dtime;
            if self.flash <= 0.0 {
                self.flash = -1.0;
                self.change_modifier(self.previous_modifier.clone());
            }
        }

        let p = &self.properties;
        if p.automatic_rotate.abs() > 0.001 {
            let turn = dtime * crate::math::RAD_TO_DEG * p.automatic_rotate;
            self.auto_yaw = modulo_360(self.auto_yaw - turn);
        }
        let v = self.velocity;
        if !attached && p.automatic_face_movement_dir && (v.z.abs() > 0.001 || v.x.abs() > 0.001) {
            let yaw = (v.z as f64).atan2(v.x as f64) * 180.0 / std::f64::consts::PI
                + p.automatic_face_movement_dir_offset as f64;
            let limit = p.automatic_face_movement_max_rotation_per_sec;
            self.rotation.y = if limit > 0.0 {
                wrapped_approach_shortest(self.rotation.y, yaw as f32, dtime * limit, 360.0)
            } else {
                yaw as f32
            };
            self.smooth_rotation.current = self.rotation;
        }

        self.playing.values_mut().chain(&mut self.local_animation).for_each(|a| a.step(dtime));
        self.bones.values_mut().for_each(|b| b.time += dtime);
        self.bones.retain(|_, b| !b.is_identity());
    }
}

impl ObjectColliders for Objects {
    fn collect(
        &self,
        center: Vec3,
        radius: f32,
        this: Option<ObjectId>,
        out: &mut Vec<(ObjectId, Aabb)>,
    ) {
        // Everything but the object itself and what is attached to it.
        let counts = |o: ObjectId| {
            this.is_none_or(|this| o != this && self.parent(o).is_none_or(|p| p.id != this))
        };
        for o in self.list.values() {
            if length_sq(o.position() - center) <= radius * radius
                && counts(o.id)
                && let Some(b) = o.collision_box()
            {
                out.push((o.id, b));
            }
        }
        if let (Some(id), Some(b)) = (self.local, self.player_box)
            && counts(id)
        {
            out.push((id, b));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animation::NoBones;
    use crate::light::LightCurveSettings;
    use crate::raycast;
    use crate::testing::{self, block_filled};
    use glam::Quat;
    use ruanti_types::{I16Vec3, MapNode};

    /// Poses computed by Irrlicht's matrices and quaternions. Per line: position,
    /// rotation, visual size, attachment position and rotation, a point, two bone
    /// rotations and `automatic_rotate`'s angle; then the point moved by the object, by
    /// an attached object, by the selection box rotation of both (the second only
    /// without scale), by a half blended bone, and by one bone rotation.
    #[test]
    fn poses_match_irrlicht() {
        for (i, line) in include_str!("../tests/data/transform_reference.txt").lines().enumerate() {
            let n: Vec<f32> = line.split_whitespace().map(|w| w.parse().unwrap()).collect();
            let v = |i: usize| Vec3::from_slice(&n[i * 3..]);
            let out = |i: usize| Vec3::from_slice(&n[25 + i * 3..]);
            let near = |got: Vec3, want: Vec3, what: &str| {
                assert!((got - want).length() < 0.01, "line {i}, {what}: {got} is not {want}");
            };
            let mut objects = Objects::new("me");
            for id in [1, 2] {
                let init =
                    ObjectInit { id, position: v(0), rotation: v(1), ..Default::default() };
                let o = objects.add(init).unwrap();
                let p = ObjectProperties {
                    visual: ObjectVisual::Mesh,
                    rotate_selectionbox: true,
                    visual_size: if id == 1 { v(2) } else { Vec3::ONE },
                    ..Default::default()
                };
                o.set_properties(p, true);
            }
            objects.get_mut(1).unwrap().auto_yaw = n[24];
            let a =
                Attachment { parent: 1, bone: String::new(), position: v(3), rotation: v(4) };
            objects.attach(2, a, false);
            objects.update_poses(&NoBones);
            let (parent, child) = (objects.get(1).unwrap(), objects.get(2).unwrap());
            let point = v(5);
            near(parent.visual_pose().transform_point3(point), out(0), "object");
            near(child.visual_pose().transform_point3(point), out(1), "child");
            near(parent.selection_rotation().rotate(point), out(2), "selection");
            if v(2) == Vec3::ONE {
                near(child.selection_rotation().rotate(point), out(3), "child selection");
            }

            let target = |rotation, durations| BoneTarget {
                position: Vec3::ZERO,
                rotation,
                scale: Vec3::ONE,
                durations,
                absolute: [false; 3],
            };
            let first = BoneOverride::new(None, &target(v(4), [0.0; 3]));
            let mut second = BoneOverride::new(Some(&first), &target(v(6), [23.0; 3]));
            second.time = i as f32;
            let animated = Quat::from_mat3(&Rotation::from_euler(v(7)).matrix());
            // Nearly equal rotations are blended linearly there.
            assert!((second.rotation(animated) * point - out(4)).length() < 0.05, "line {i}, bone");
            near(Rotation::from_euler(v(6)).rotate(point), out(5), "euler");
        }
    }

    fn object(id: u16, position: Vec3) -> ObjectInit {
        ObjectInit { id, name: "mob".into(), position, hp: 10, ..Default::default() }
    }

    fn show(objects: &mut Objects, id: u16) {
        let none = Attachment {
            parent: 0,
            bone: String::new(),
            position: Vec3::ZERO,
            rotation: Vec3::ZERO,
        };
        objects.attach(id, none, false);
    }

    fn attached_to(parent: u16) -> Attachment {
        Attachment { parent, bone: String::new(), position: Vec3::Y * 5.0, rotation: Vec3::ZERO }
    }

    /// The reference's own test of the object manager.
    #[test]
    fn selectable_objects() {
        let mut objects = Objects::new("me");
        let (x, y, z) = (12.0f32, 3.0f32, 6.0f32);
        let o = objects.add(object(1, Vec3::new(x, y, z))).unwrap();
        o.properties.selectionbox = Aabb::new(Vec3::splat(-0.1), Vec3::splat(0.1));
        let count = |objects: &Objects, a: [f32; 3], b: [f32; 3]| {
            let line = Line { start: Vec3::from_array(a), end: Vec3::from_array(b) };
            objects.near_line(&line).count()
        };
        // Not shown before the server said whether it is attached.
        assert_eq!(count(&objects, [0.; 3], [x, y, z]), 0);
        show(&mut objects, 1);
        let (o, b, c) = ([0.; 3], [30., -12., 17.], [-21., 6., -13.]);
        for (from, to) in [
            (o, [x - 1., y - 1., z - 1.]),
            (o, [2. * (x - 1.), 2. * (y - 1.), 2. * (z - 1.)]),
            (o, [2. * (x + 1.), 2. * (y - 1.), 2. * (z + 1.)]),
            (o, [20., 5., 10.]),
            (b, [x + 1., y + 1., z - 1.]),
            (b, [x, y + 1., z]),
            (b, [-6., 20., -5.]),
            (b, [-8., 20., -7.]),
            (c, [x + 1.4, y, z]),
            (c, [x - 1.4, y, z]),
            (c, [x, y - 1.4, z]),
            (c, [x, y + 1.4, z]),
            (c, [x, y, z + 1.4]),
            (c, [x, y, z - 1.4]),
        ] {
            assert_eq!(count(&objects, from, to), 1, "{from:?} {to:?}");
        }
        for to in [[x - 3., y, z], [x, y + 3., z], [x, y, z - 3.]] {
            assert_eq!(count(&objects, c, to), 0, "{to:?}");
        }
        assert!(objects.add(object(1, Vec3::ZERO)).is_none());
        assert!(objects.remove(1) && objects.get(1).is_none());
    }

    struct Scene {
        map: Map,
        defs: NodeDefs,
        curve: LightCurve,
        player: Player,
        objects: Objects,
    }

    impl Scene {
        fn new() -> Self {
            let (mut defs, ids) = testing::defs();
            defs.get_mut(ids.stone).unwrap().sound_footstep.name = "stone".into();
            let mut map = Map::new();
            map.insert_block(I16Vec3::ZERO, block_filled(MapNode { param1: 0x0f, ..MapNode::AIR }));
            for x in 0..16 {
                for z in 0..16 {
                    map.set_node_raw(I16Vec3::new(x, 0, z), MapNode::new(ids.stone));
                }
            }
            let mut player = Player::default();
            player.set_position(Vec3::new(140.0, 5.0, 140.0));
            Scene {
                map,
                defs,
                curve: LightCurve::new(&LightCurveSettings::default()),
                player,
                objects: Objects::new("me"),
            }
        }

        fn step(&mut self, dtime: f32) -> Vec<ObjectEvent> {
            let ctx = ObjectContext {
                map: &self.map,
                defs: &self.defs,
                curve: &self.curve,
                bones: &NoBones,
                player: &self.player,
                fast: false,
                free_move: false,
            };
            self.objects.step(&ctx, dtime)
        }
    }

    #[test]
    fn physical_objects_fall_walk_and_bump() {
        let mut s = Scene::new();
        let o = s.objects.add(object(5, Vec3::new(20.0, 40.0, 20.0))).unwrap();
        let p = ObjectProperties {
            physical: true,
            makes_footstep_sound: true,
            ..Default::default()
        };
        o.set_properties(p.clone(), true);
        o.acceleration = Vec3::Y * -98.1;
        o.velocity = Vec3::X * 20.0;
        let wall = s.objects.add(object(6, Vec3::new(120.0, 10.0, 20.0))).unwrap();
        wall.set_properties(p, true);
        let mut steps = 0;
        for _ in 0..600 {
            for ObjectEvent::Footstep { sound, .. } in s.step(1.0 / 60.0) {
                // Falling counts as distance too, but there is no ground to hear.
                assert_eq!((sound.name.as_str(), sound.gain), ("stone", 0.6));
                steps += 1;
            }
        }
        let o = s.objects.get(5).unwrap();
        assert!((o.position().y - 10.0).abs() < 0.01, "{}", o.position());
        assert!((o.position().x - 110.0).abs() < 0.01, "{}", o.position());
        assert!((4..=7).contains(&steps), "{steps}");
        // Full daylight in the air above the floor.
        assert_ne!(o.light(), Color::WHITE);
    }

    #[test]
    fn attachments_follow_and_wait() {
        let mut s = Scene::new();
        s.objects.add(object(2, Vec3::ZERO)).unwrap();
        // The parent is not known yet.
        s.objects.attach(2, attached_to(1), false);
        s.step(0.1);
        assert_eq!(s.objects.get(2).unwrap().position(), Vec3::ZERO);
        s.objects.add(object(1, Vec3::new(50.0, 50.0, 50.0))).unwrap();
        s.step(0.1);
        assert_eq!(s.objects.get(2).unwrap().position(), Vec3::new(50.0, 55.0, 50.0));
        // No circles.
        s.objects.attach(1, attached_to(2), false);
        assert!(s.objects.get(1).unwrap().attachment.is_none());
        s.objects.attach(1, attached_to(1), false);
        assert!(s.objects.get(1).unwrap().attachment.is_none());
        // It stays in place when the parent goes, and dying parents let go.
        s.objects.remove(1);
        s.step(0.1);
        assert_eq!(s.objects.get(2).unwrap().position(), Vec3::new(50.0, 55.0, 50.0));
        s.objects.add(object(1, Vec3::ZERO)).unwrap();
        assert!(s.objects.set_hp(1, 0).is_some());
        assert!(s.objects.get(2).unwrap().attachment.is_none());
    }

    #[test]
    fn local_player() {
        let mut s = Scene::new();
        let init = ObjectInit { name: "me".into(), is_player: true, ..object(3, Vec3::ZERO) };
        s.objects.add(init).unwrap().set_properties(
            ObjectProperties { physical: true, stepheight: 6.0, ..Default::default() },
            false,
        );
        s.step(0.1);
        let o = s.objects.local().unwrap();
        assert_eq!(o.position(), s.player.position());
        assert!(o.nametag().is_none() && !o.properties.show_on_minimap);
        assert!(!s.objects.remove(3));
        assert_eq!(s.objects.player_object().unwrap().step_height, 6.0);

        // Hats are hidden in first person.
        s.objects.add(object(4, Vec3::ZERO)).unwrap();
        s.objects.attach(4, attached_to(3), false);
        assert!(!s.objects.get(4).unwrap().is_visible());
        s.objects.set_first_person(false);
        assert!(s.objects.get(4).unwrap().is_visible());


        // Riding.
        s.objects.add(object(9, Vec3::ZERO)).unwrap();
        s.objects.attach(3, attached_to(9), false);
        s.step(0.1);
        assert_eq!(s.objects.player_object().unwrap().attached_at, Some(Vec3::Y * 5.0));

        // Others bump into the player; the player and what they ride do not.
        for (this, count) in [(None, 1), (Some(4), 1), (Some(3), 0), (Some(9), 0)] {
            let mut found = Vec::new();
            s.objects.collect(Vec3::ZERO, 1.0, this, &mut found);
            assert_eq!(found.len(), count, "{this:?}");
        }
    }

    #[test]
    fn local_animations_override_the_servers() {
        let mut s = Scene::new();
        s.objects.set_local_animations(LocalAnimations {
            ranges: [(0., 79.), (168., 187.), (189., 198.), (200., 219.)].map(Vec2::from),
            speed: 30.0,
        });
        let init = ObjectInit { name: "me".into(), is_player: true, ..object(3, Vec3::ZERO) };
        s.objects.add(init).unwrap();
        show(&mut s.objects, 3);
        let model = vec![ModelTrack { name: "a".into(), max_frame: 219.0 }];
        s.objects.get_mut(3).unwrap().set_model(Some(model));
        s.player.control.movement_speed = 1.0;
        s.player.control.sneak = true;
        s.step(0.1);
        let playing = |s: &Scene| {
            let (nr, a) = s.objects.get(3).unwrap().animations().next().unwrap();
            assert_eq!(nr, 0);
            (a.min_frame, a.fps)
        };
        assert_eq!(playing(&s), (168.0, 15.0));
        // The server repeats a known range: nothing changes. Sitting is new.
        let o = s.objects.get_mut(3).unwrap();
        o.set_animation(Track::Number(0), Animation::new(Vec2::new(0., 79.), 30.0, None));
        assert_eq!(playing(&s), (168.0, 15.0));
        let o = s.objects.get_mut(3).unwrap();
        o.set_animation(Track::Name("a".into()), Animation::new(Vec2::new(81., 160.), 30.0, None));
        s.step(0.1);
        assert_eq!(playing(&s), (81.0, 30.0));
    }

    #[test]
    fn animation_frames() {
        let mut a = Animation::new(Vec2::new(20.0, 10.0), 30.0, None);
        assert_eq!((a.min_frame, a.max_frame, a.frame), (10.0, 20.0, 10.0));
        a.step(0.5);
        assert_eq!(a.frame, 15.0);
        let mut a = Animation::new(Vec2::new(10.0, 20.0), -30.0, None);
        a.step(0.5);
        assert_eq!(a.frame, 15.0);
        a.looped = false;
        a.step(9.0);
        assert_eq!(a.frame, 10.0);
        a.limit(5.0);
        assert_eq!((a.min_frame, a.max_frame, a.frame), (5.0, 5.0, 5.0));

        // Commands wait for the model.
        let mut objects = Objects::new("me");
        let o = objects.add(object(1, Vec3::ZERO)).unwrap();
        o.set_animation(Track::Name("walk".into()), Animation::new(Vec2::new(0., 9.), 1., None));
        o.set_animation_speed(Track::Name("walk".into()), 2.0);
        assert_eq!(o.animations().count(), 0);
        let track = |n: &str| ModelTrack { name: n.into(), max_frame: 5.0 };
        o.set_model(Some(vec![track("idle"), track("walk")]));
        let (nr, a) = o.animations().next().unwrap();
        assert_eq!((nr, a.max_frame, a.fps), (1, 5.0, 2.0));
        o.stop_animation(Track::Number(1));
        assert_eq!(o.animations().count(), 0);
    }

    #[test]
    fn damage_flashes_and_kills() {
        let mut s = Scene::new();
        let o = s.objects.add(object(1, Vec3::ZERO)).unwrap();
        o.set_texture_modifier("^a".into());
        o.armor_groups.insert("fleshy".into(), 100);
        let tool = ToolCapabilities {
            damage_groups: [("fleshy".into(), 4)].into(),
            ..Default::default()
        };
        let hand = ItemStack::default();
        assert_eq!(s.objects.punch(1, &tool, &hand, 5.0), None);
        let o = s.objects.get(1).unwrap();
        assert_eq!((o.hp, o.texture_modifier()), (6, "^a^[brighten"));
        // 0.05 + 4 * 0.05 seconds.
        s.step(0.2);
        assert_eq!(s.objects.get(1).unwrap().texture_modifier(), "^a^[brighten");
        s.step(0.1);
        assert_eq!(s.objects.get(1).unwrap().texture_modifier(), "^a");
        s.objects.punch(1, &tool, &hand, 5.0);
        assert!(s.objects.punch(1, &tool, &hand, 5.0).is_some());
    }

    #[test]
    fn sprites_turn_with_the_view() {
        let mut objects = Objects::new("me");
        let o = objects.add(object(1, Vec3::ZERO)).unwrap();
        o.set_sprite(I16Vec2::new(1, 2), 4, 0.1, true);
        // Looking along +X at something facing +X: its back.
        for (camera, column) in [
            (Vec3::NEG_X, 2),
            (Vec3::X, 0),
            (Vec3::NEG_Z, 3),
            (Vec3::Z, 1),
            (Vec3::NEG_Y, 5),
            (Vec3::Y, 4),
        ] {
            assert_eq!(o.sprite_cell(camera), (1 + column, 2), "{camera}");
        }
        for _ in 0..3 {
            o.step_looks(0.11, false);
        }
        assert_eq!(o.sprite_cell(Vec3::X).1, 5);
        o.step_looks(0.11, false);
        assert_eq!(o.sprite_cell(Vec3::X).1, 2);
    }

    #[test]
    fn pointing_at_objects() {
        let mut s = Scene::new();
        s.objects.add(object(1, Vec3::new(50.0, 50.0, 50.0))).unwrap();
        show(&mut s.objects, 1);
        let o = s.objects.get_mut(1).unwrap();
        let long = Aabb::new(Vec3::new(-0.1, -0.1, -2.0), Vec3::new(0.1, 0.1, 2.0));
        o.set_properties(ObjectProperties { selectionbox: long, ..Default::default() }, true);
        let line = Line { start: Vec3::new(65., 50., 0.), end: Vec3::new(65., 50., 100.) };
        assert!(s.objects.pointed(&line, None).is_empty());
        // Turned by a quarter the long box crosses the line.
        let o = s.objects.get_mut(1).unwrap();
        o.properties.rotate_selectionbox = true;
        o.properties.visual = ObjectVisual::Cube;
        o.smooth_rotation = Smooth::new(Vec3::Y * 90.0);
        s.objects.update_poses(&NoBones);
        let found = s.objects.pointed(&line, None);
        let [PointedThing::Object { id: 1, hit, .. }] = &found[..] else { panic!("{found:?}") };
        assert!((hit.point.z - 49.0).abs() < 1e-3 && (hit.normal - Vec3::NEG_Z).length() < 1e-3);
        let rules = Pointabilities {
            objects: [("mob".to_string(), PointabilityType::Not)].into(),
            ..Default::default()
        };
        assert!(s.objects.pointed(&line, Some(&rules)).is_empty());
        let reach = crate::boxes::SelectionReach::of(&s.defs);
        let pointing = raycast::Pointing {
            map: &s.map,
            defs: &s.defs,
            reach: &reach,
            liquids_pointable: false,
            pointabilities: None,
        };
        assert_eq!(raycast::point(&pointing, &line, found.clone()), found[0]);
    }
}
