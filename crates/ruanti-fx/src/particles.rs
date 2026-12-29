//! Particles and their spawners.
//!
//! Vertices are relative to the camera offset: world position in BS units minus
//! `camera_offset * BS`. They already face the player; draw them without culling, with
//! nearest filtering, repeating textures and fog.

use crate::tween::{Pick, blend};
use crate::{FxVertex, Rng};
use glam::{Affine3A, I16Vec3, UVec2, Vec2, Vec3};
use ruanti_mesh::{NodeVisuals, animation_frames};
use ruanti_sim::collision::{Mover, ObjectColliders, Scratch, World, move_simple_with};
use ruanti_sim::dig::DigEvent;
use ruanti_sim::light::{LightCurve, LightingFlags, blend_light, node_light_blend};
use ruanti_sim::map::Map;
use ruanti_sim::math::{length, length_sq, node_at, normalized, rotate_xy, rotate_xz, rotate_yz};
use ruanti_sim::objects::{Objects, SmokePuff};
use ruanti_tex::{AnimationFrames, TileAnimationExt};
use ruanti_types::{
    Aabb, AlphaMode, AttractorKind, BS, Color, DrawType, LIGHT_SUN, MapNode,
    NodeDefs, Particle, ParticleBlend, ParticleCommon, ParticleSpawner, ParticleTexture, Range,
    StepUpMode, TileAnimation,
};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Particles with the same texture and blending that can be alive at once.
const BATCH_LIMIT: u32 = 16_000;
/// Seconds after which an empty batch is forgotten.
const BATCH_TIMEOUT: f32 = 5.0;
/// Spawn times that may be pending in all spawners together, so that a server cannot fill
/// the memory with them.
const PENDING_LIMIT: usize = 4_000_000;

/// Objects that spawners are attached to or that attract particles.
pub trait ParticleObjects: ObjectColliders {
    /// World transform in BS units.
    fn pose(&self, id: u16) -> Option<Affine3A>;
    /// World position in BS units.
    fn position(&self, id: u16) -> Option<Vec3>;
}

impl ParticleObjects for Objects {
    fn pose(&self, id: u16) -> Option<Affine3A> {
        self.get(id).map(|o| o.pose())
    }
    fn position(&self, id: u16) -> Option<Vec3> {
        self.get(id).map(|o| o.position())
    }
}

/// The world as particles see it.
#[derive(Clone, Copy)]
pub struct ParticleContext<'a> {
    pub map: &'a Map,
    pub defs: &'a NodeDefs,
    pub visuals: &'a NodeVisuals,
    pub objects: &'a dyn ParticleObjects,
    pub curve: &'a LightCurve,
    pub daynight_ratio: u32,
    /// Position in BS units and view of the player (not of the camera), in degrees.
    pub player_position: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    /// In nodes.
    pub camera_offset: I16Vec3,
    /// How fast crumbs fall, in nodes per second squared: `Movement::gravity` times
    /// `PhysicsOverride::gravity`.
    pub gravity: f32,
    /// Size of a texture; only asked for animated ones. Those of unknown size stand still.
    pub texture_size: &'a dyn Fn(&str) -> Option<UVec2>,
}

/// All particles that can be drawn at once.
///
/// How a pixel (texture times vertex colour, alpha included) is combined with the frame:
///
/// | blend    | source      | destination           | operation                    |
/// |----------|-------------|-----------------------|------------------------------|
/// | `Alpha`  | src alpha   | one minus src alpha   | add                          |
/// | `Add`    | src alpha   | dst alpha             | add                          |
/// | `Sub`    | src alpha   | dst alpha             | destination minus source     |
/// | `Screen` | one         | one minus src colour  | add                          |
///
/// These come after the transparent world, test depth and do not write it. `Clip` instead is
/// opaque where alpha is at least 0.5, writes depth and belongs in the solid pass.
#[derive(Clone, Copy, Debug)]
pub struct ParticleBatch<'a> {
    /// Stays the same as long as the batch lives. Numbers are used again later.
    pub slot: u32,
    /// A texture string; show `no_texture.png` if it cannot be made.
    pub texture: &'a str,
    pub blend: ParticleBlend,
    /// Four vertices per particle; see [`grow_quad_indices`](crate::grow_quad_indices).
    pub vertices: &'a [FxVertex],
}

struct Batch {
    texture: Arc<str>,
    blend: ParticleBlend,
    alive: u32,
    idle: f32,
    vertices: Vec<FxVertex>,
}

struct Animated {
    animation: TileAnimation,
    texture_size: UVec2,
    frames: AnimationFrames,
    time: f32,
    frame: u32,
}

struct Live {
    pos: Vec3,
    vel: Vec3,
    acc: Vec3,
    drag: Vec3,
    jitter: Range<Vec3>,
    bounce: Range<f32>,
    time: f32,
    expiration: f32,
    size: f32,
    color: Color,
    glow: u8,
    collision_detection: bool,
    collision_removal: bool,
    object_collision: bool,
    vertical: bool,
    uv: Vec2,
    uv_size: Vec2,
    batch: u32,
    /// Alpha and scale over time; `None` for pieces of nodes.
    look: Option<Arc<ParticleTexture>>,
    animated: Option<Box<Animated>>,
}

struct Puff {
    pos: Vec3,
    half: Vec2,
    color: Color,
    age: f32,
    batch: u32,
}

struct Spawner {
    params: ParticleSpawner,
    textures: Vec<Arc<ParticleTexture>>,
    time: f32,
    left: u16,
    times: Vec<f32>,
}

/// How a piece of a node looks.
struct NodeLook {
    texture: String,
    blend: ParticleBlend,
    size: f32,
    uv: Vec2,
    uv_size: Vec2,
    color: Color,
}

pub struct Particles {
    rng: Rng,
    live: Vec<Live>,
    puffs: Vec<Puff>,
    spawners: BTreeMap<u32, Spawner>,
    batches: Vec<Option<Batch>>,
    collision: Scratch,
    /// New particles are dropped when this many are alive. The reference has no such limit,
    /// but a browser has less to spare. 50,000 at first.
    pub limit: usize,
    /// Spawners only make particles this close to the player, in nodes. At first 192, for a
    /// `max_block_send_distance` of 12.
    pub radius: f32,
}

impl Particles {
    pub fn new(rng: Rng) -> Self {
        Particles {
            rng,
            live: Vec::new(),
            puffs: Vec::new(),
            spawners: BTreeMap::new(),
            batches: Vec::new(),
            collision: Scratch::default(),
            limit: 50_000,
            radius: 192.0,
        }
    }

    pub fn clear(&mut self) {
        self.live.clear();
        self.puffs.clear();
        self.spawners.clear();
        self.batches.clear();
    }

    /// Particles alive.
    pub fn len(&self) -> usize {
        self.live.len() + self.puffs.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn spawner_count(&self) -> usize {
        self.spawners.len()
    }

    /// Everything to draw after the last [`Particles::step`].
    pub fn batches(&self) -> impl Iterator<Item = ParticleBatch<'_>> {
        self.batches.iter().enumerate().filter_map(|(i, b)| {
            let b = b.as_ref().filter(|b| !b.vertices.is_empty())?;
            Some(ParticleBatch {
                slot: i as u32,
                texture: &b.texture,
                blend: b.blend,
                vertices: &b.vertices,
            })
        })
    }

    /// Adds one particle sent by the server. Like all particles it is first seen after the
    /// next step.
    pub fn add(&mut self, p: &Particle, ctx: &ParticleContext) {
        let mut live = Live {
            pos: p.pos,
            vel: p.vel,
            acc: p.acc,
            drag: p.drag,
            jitter: p.jitter,
            bounce: p.bounce,
            expiration: p.expiration_time,
            size: p.size,
            ..Live::new(&p.common)
        };
        if let Some((content, param2, tile)) = p.common.node {
            let node = MapNode { content, param1: 0, param2 };
            let Some(look) = node_look(ctx, node, tile, &mut self.rng) else { return };
            live.set_node_look(&look);
            if p.size > 0.0 {
                live.size = p.size;
            }
            self.push(live, &look.texture, look.blend);
        } else {
            let texture = &p.common.texture;
            live.animated = animated(texture, texture.animation, ctx);
            live.look = Some(Arc::new(texture.clone()));
            self.push(live, &texture.name, texture.blend);
        }
    }

    /// Adds a spawner, replacing the one with the same id.
    pub fn add_spawner(&mut self, params: &ParticleSpawner) {
        self.spawners.remove(&params.id);
        let pending: usize = self.spawners.values().map(|s| s.times.len()).sum();
        if pending + params.amount as usize >= PENDING_LIMIT {
            log::warn!("too many particles to spawn, ignoring spawner {}", params.id);
            return;
        }
        // Picked even when not used, like all random numbers in the reference.
        let times = (0..=params.amount).map(|_| self.rng.unit() * params.time).collect();
        let mut params = params.clone();
        let pool = std::mem::take(&mut params.texpool);
        let textures = if pool.is_empty() {
            vec![Arc::new(params.common.texture.clone())]
        } else {
            pool.into_iter().map(Arc::new).collect()
        };
        let times = if params.time == 0.0 { Vec::new() } else { times };
        self.spawners
            .insert(params.id, Spawner { time: 0.0, left: params.amount, times, textures, params });
    }

    /// Particles that were already spawned live on.
    pub fn delete_spawner(&mut self, id: u32) {
        self.spawners.remove(&id);
    }

    /// One piece breaking off a node that is being dug.
    pub fn add_crumb(&mut self, p: I16Vec3, node: MapNode, ctx: &ParticleContext) {
        let Some(look) = node_look(ctx, node, 0, &mut self.rng) else { return };
        let rng = &mut self.rng;
        let expiration = rng.range(0, 100) as f32 / 100.0;
        let vel =
            Vec3::new(rng.range_f(-1.5, 1.5), rng.range_f(0.0, 3.0), rng.range_f(-1.5, 1.5));
        let mut near = |v: i16| v as f32 + rng.range_f(0.0, 0.5) - 0.25;
        let mut live = Live {
            pos: Vec3::new(near(p.x), near(p.y), near(p.z)),
            vel,
            acc: Vec3::new(0.0, -ctx.gravity, 0.0),
            expiration,
            ..Live::new(&ParticleCommon::default())
        };
        live.set_node_look(&look);
        self.push(live, &look.texture, look.blend);
    }

    /// The burst when a node is gone.
    pub fn add_dug(&mut self, p: I16Vec3, node: MapNode, ctx: &ParticleContext) {
        for _ in 0..16 {
            self.add_crumb(p, node, ctx);
        }
    }

    /// Crumbs for what the digger reports; other events are ignored.
    pub fn dig_event(&mut self, event: &DigEvent, ctx: &ParticleContext) {
        match event {
            DigEvent::Crumb(p, node) => self.add_crumb(*p, *node, ctx),
            DigEvent::Dug(p, node) => self.add_dug(*p, *node, ctx),
            _ => {}
        }
    }

    /// The cloud where an object died.
    pub fn add_smoke(&mut self, puff: &SmokePuff, ctx: &ParticleContext) {
        if self.len() >= self.limit {
            return;
        }
        let light = ctx.map.try_node(node_at(puff.position)).map_or(64, |n| {
            let flags = LightingFlags::of(ctx.defs.get(n.content));
            ctx.curve.decode(node_light_blend(ctx.daynight_ratio, n, flags))
        });
        let side = |v: f32| if v.abs() <= 1e-6 { 0.5 } else { v * 0.5 };
        let Some(batch) = self.attach("smoke_puff.png", ParticleBlend::Alpha) else { return };
        self.puffs.push(Puff {
            pos: puff.position,
            half: Vec2::new(side(puff.size.x), side(puff.size.y)),
            color: Color::argb(255, light, light, light),
            age: 0.0,
            batch,
        });
    }

    /// Counts a new particle in the batch for its texture, `None` if that is full.
    fn attach(&mut self, texture: &str, blend: ParticleBlend) -> Option<u32> {
        let fits = |b: &Option<Batch>| {
            b.as_ref().is_some_and(|b| b.blend == blend && *b.texture == *texture)
        };
        // Particles often come in groups of the same kind.
        let last = self.live.last().map(|l| l.batch as usize);
        let found = last
            .filter(|&i| fits(&self.batches[i]))
            .or_else(|| self.batches.iter().position(fits));
        let index = found.unwrap_or_else(|| {
            let batch =
                Batch { texture: texture.into(), blend, alive: 0, idle: 0.0, vertices: Vec::new() };
            let free = self.batches.iter().position(|b| b.is_none());
            let i = free.unwrap_or(self.batches.len());
            if free.is_none() {
                self.batches.push(None);
            }
            self.batches[i] = Some(batch);
            i
        });
        let batch = self.batches[index].as_mut()?;
        batch.idle = 0.0;
        if batch.alive >= BATCH_LIMIT {
            return None;
        }
        batch.alive += 1;
        Some(index as u32)
    }

    fn release(batches: &mut [Option<Batch>], index: u32) {
        if let Some(b) = &mut batches[index as usize] {
            b.alive -= 1;
        }
    }

    fn push(&mut self, mut live: Live, texture: &str, blend: ParticleBlend) {
        if self.len() >= self.limit {
            return;
        }
        if let Some(batch) = self.attach(texture, blend) {
            live.batch = batch;
            self.live.push(live);
        }
    }

    /// Moves everything on by one frame and writes the vertices.
    pub fn step(&mut self, dtime: f32, ctx: &ParticleContext) {
        for b in self.batches.iter_mut().flatten() {
            b.vertices.clear();
        }
        let view = View::new(ctx);

        let mut i = 0;
        while i < self.live.len() {
            let p = &mut self.live[i];
            if p.expiration < p.time {
                Self::release(&mut self.batches, p.batch);
                self.live.swap_remove(i);
                continue;
            }
            i += 1;
            p.step(dtime, ctx, &mut self.rng, &mut self.collision);
            let quad = p.quad(ctx, &view, &mut self.rng);
            if let Some(b) = &mut self.batches[p.batch as usize] {
                b.vertices.extend_from_slice(&quad);
            }
        }

        self.puffs.retain_mut(|p| {
            p.age += dtime;
            if p.age > 1.0 {
                Self::release(&mut self.batches, p.batch);
                return false;
            }
            if let Some(b) = &mut self.batches[p.batch as usize] {
                let corners = view.facing(p.half);
                let uv = [Vec2::ZERO, Vec2::ONE];
                b.vertices.extend_from_slice(&view.quad(p.pos, corners, uv, p.color));
            }
            true
        });

        // Taken out while they add particles.
        let mut spawners = std::mem::take(&mut self.spawners);
        spawners.retain(|_, s| {
            let expired = s.left == 0 && s.params.time != 0.0;
            if !expired {
                self.step_spawner(s, dtime, ctx);
            }
            !expired
        });
        self.spawners = spawners;

        for slot in &mut self.batches {
            if let Some(b) = slot
                && b.alive == 0
            {
                b.idle += dtime;
                if b.idle > BATCH_TIMEOUT {
                    *slot = None;
                }
            }
        }
    }

    fn step_spawner(&mut self, s: &mut Spawner, dtime: f32, ctx: &ParticleContext) {
        s.time += dtime;
        let id = s.params.attached_id;
        let pose = if id != 0 { ctx.objects.pose(id) } else { None };
        // Attached to an object that is not here: time goes on, but nothing appears.
        let missing = id != 0 && pose.is_none();

        if s.params.time != 0.0 {
            let mut due = 0;
            let (time, left) = (s.time, &mut s.left);
            s.times.retain(|&t| {
                let now = t <= time && *left > 0;
                if now {
                    *left -= 1;
                    due += 1;
                }
                !now
            });
            if !missing {
                for _ in 0..due {
                    self.spawn(s, pose.as_ref(), ctx);
                }
            }
        } else if !missing {
            // Without an end, the amount is one per second.
            for _ in 0..=s.params.amount {
                if self.rng.unit() < dtime {
                    self.spawn(s, pose.as_ref(), ctx);
                }
            }
        }
    }

    fn spawn(&mut self, s: &Spawner, pose: Option<&Affine3A>, ctx: &ParticleContext) {
        let p = &s.params;
        let rng = &mut self.rng;
        let f = if p.time != 0.0 { s.time / (p.time + 0.1) } else { 0.0 };

        let r_pos = blend(&p.pos, f, rng);
        let r_vel = blend(&p.vel, f, rng);
        let r_acc = blend(&p.acc, f, rng);
        let r_drag = blend(&p.drag, f, rng);
        let r_radius = blend(&p.radius, f, rng);
        let jitter = blend(&p.jitter, f, rng);
        let bounce = blend(&p.bounce, f, rng);
        let mut attractor_origin = blend(&p.attractor_origin, f, rng);
        let mut attractor_direction = blend(&p.attractor_direction, f, rng);
        let r_expiration = blend(&p.exptime, f, rng);
        let r_size = blend(&p.size, f, rng);
        let attract = blend(&p.attract, f, rng).pick(rng);

        let mut pos = r_pos.pick(rng);
        let sphere_radius = r_radius.pick(rng);
        if let Some(pose) = pose {
            pos = pose.transform_point3(pos * BS) / BS;
        }
        if length_sq(pos - ctx.player_position / BS) > self.radius * self.radius {
            return;
        }

        let mut vel = r_vel.pick(rng);
        let mut acc = r_acc.pick(rng);
        let drag = r_drag.pick(rng);
        if let Some(pose) = pose {
            vel = pose.transform_vector3(vel);
            acc = pose.transform_vector3(acc);
        }
        let object = |id: u16| if id != 0 { ctx.objects.pose(id) } else { None };
        if p.attractor_origin_object != 0
            && let Some(at) = ctx.objects.position(p.attractor_origin_object)
        {
            attractor_origin += at / BS;
        }
        if let Some(pose) = object(p.attractor_direction_object) {
            attractor_direction = pose.transform_vector3(attractor_direction);
        }

        let mut expiration = r_expiration.pick(rng);
        if sphere_radius != Vec3::ZERO {
            let mut around = || rng.range_f(0.0, 360.0) as f64;
            let v = Vec3::new(length(sphere_radius), 0.0, 0.0);
            let v = rotate_xz(v, around());
            let v = rotate_yz(v, around());
            let v = rotate_xy(v, around());
            pos += v * normalized(sphere_radius);
        }

        if p.attractor != AttractorKind::None && attract != 0.0 {
            let (away, distance) =
                from_attractor(p.attractor, pos, attractor_origin, attractor_direction);
            let speed = attract.abs() * distance;
            let mut pull = away * speed;
            if attract > 0.0 && speed > 0.0 {
                pull = -pull;
                if p.attractor_kill {
                    // Gone when it arrives.
                    expiration = (distance / speed).min(expiration);
                }
            }
            vel += pull;
        }

        let mut live = Live {
            pos,
            vel,
            acc,
            drag,
            jitter,
            bounce,
            expiration,
            size: 1.0,
            ..Live::new(&p.common)
        };
        let node_texture;
        let (texture, blend) = if let Some((content, param2, tile)) = p.common.node {
            let node = MapNode { content, param1: 0, param2 };
            let Some(look) = node_look(ctx, node, tile, rng) else { return };
            live.set_node_look(&look);
            node_texture = look.texture;
            (&node_texture, look.blend)
        } else {
            let look = &s.textures[rng.range(0, s.textures.len() as i32 - 1) as usize];
            live.animated = animated(look, fit_to_life(look.animation, expiration), ctx);
            live.look = Some(look.clone());
            (&look.name, look.blend)
        };
        if p.size.start.max > 0.0 || p.size.end.max > 0.0 {
            live.size = r_size.pick(rng);
        }
        self.push(live, texture, blend);
    }
}

/// Unit vector away from the attractor, and the distance to it.
fn from_attractor(kind: AttractorKind, pos: Vec3, origin: Vec3, direction: Vec3) -> (Vec3, f32) {
    let dot = |a: Vec3, b: Vec3| a.x * b.x + a.y * b.y + a.z * b.z;
    match kind {
        AttractorKind::None => (Vec3::ZERO, 0.0),
        AttractorKind::Point => (normalized(pos - origin), length(pos - origin)),
        AttractorKind::Line => {
            let along = normalized(direction);
            let nearest = origin + along * dot(pos - origin, along);
            (-normalized(nearest - pos), length(pos - nearest))
        }
        AttractorKind::Plane => {
            let normal = normalized(direction);
            let side = dot(normal, origin - pos);
            let toward = if side < 0.0 { -normal } else { normal };
            (-toward, dot(normal, pos - origin).abs())
        }
    }
}

/// A negative length means: so many times during the life of the particle.
fn fit_to_life(animation: TileAnimation, life: f32) -> TileAnimation {
    // A bit longer, so that the first frame does not come back at the very end.
    let runtime = |length: f32| (life / -length) as f64 + 0.1;
    match animation {
        TileAnimation::VerticalFrames { aspect_w, aspect_h, length } if length < 0.0 => {
            let length = runtime(length) as f32;
            TileAnimation::VerticalFrames { aspect_w, aspect_h, length }
        }
        TileAnimation::Sheet2d { frames_w, frames_h, frame_length } if frame_length < 0.0 => {
            let frames = frames_w as f64 * frames_h as f64;
            let frame_length = (frames / runtime(frame_length)) as f32;
            TileAnimation::Sheet2d { frames_w, frames_h, frame_length }
        }
        other => other,
    }
}

fn animated(
    texture: &ParticleTexture,
    animation: TileAnimation,
    ctx: &ParticleContext,
) -> Option<Box<Animated>> {
    if animation == TileAnimation::None {
        return None;
    }
    let texture_size = (ctx.texture_size)(&texture.name)?;
    let frames = animation.frames(texture_size)?;
    Some(Box::new(Animated { animation, texture_size, frames, time: 0.0, frame: 0 }))
}

/// A random small piece of a tile. `tile` is 1 to 6, or 0 for any.
fn node_look(ctx: &ParticleContext, n: MapNode, tile: u8, rng: &mut Rng) -> Option<NodeLook> {
    let def = ctx.defs.get(n.content);
    if def.drawtype == DrawType::Airlike {
        return None;
    }
    let visual = ctx.visuals.get(n.content);
    let i = if (1..=6).contains(&tile) { tile as usize - 1 } else { rng.range(0, 5) as usize };
    let layer = visual.tiles[i].layers[0].as_ref();
    let tile = def.tiles.get(i)?;

    // Only the first frame of an animated tile.
    let mut texture = tile.name.clone();
    if layer.is_some_and(|l| l.frame_count > 1)
        && let Some(size) = (ctx.texture_size)(&texture)
        && let Some(first) = animation_frames(&texture, &tile.animation, size).0.into_iter().next()
    {
        texture = first;
    }

    let mut size = rng.range(0, 8) as f32 / 64.0;
    let world_size = BS * size;
    if let Some(l) = layer.filter(|l| l.scale != 0) {
        size /= l.scale as f32;
    }
    let uv_size = Vec2::splat(size * 2.0);
    // May be negative, the texture repeats.
    let mut corner = || rng.range(0, 64) as f32 / 64.0 - uv_size.x;
    let uv = Vec2::new(corner(), corner());
    if texture.is_empty() {
        return None;
    }
    let color = match layer {
        Some(l) if l.has_color => l.color,
        _ => visual.node_color(n.param2),
    };
    let blend = match visual.alpha {
        AlphaMode::Blend => ParticleBlend::Alpha,
        _ => ParticleBlend::Clip,
    };
    Some(NodeLook { texture, blend, size: world_size, uv, uv_size, color })
}

impl Live {
    fn new(common: &ParticleCommon) -> Self {
        Live {
            pos: Vec3::ZERO,
            vel: Vec3::ZERO,
            acc: Vec3::ZERO,
            drag: Vec3::ZERO,
            jitter: Range::default(),
            bounce: Range::default(),
            time: 0.0,
            expiration: 1.0,
            size: 1.0,
            color: Color::WHITE,
            glow: common.glow,
            collision_detection: common.collision_detection,
            collision_removal: common.collision_removal,
            object_collision: common.object_collision,
            vertical: common.vertical,
            uv: Vec2::ZERO,
            uv_size: Vec2::ONE,
            batch: 0,
            look: None,
            animated: None,
        }
    }

    fn set_node_look(&mut self, look: &NodeLook) {
        self.size = look.size;
        self.uv = look.uv;
        self.uv_size = look.uv_size;
        self.color = look.color;
    }

    fn step(&mut self, dtime: f32, ctx: &ParticleContext, rng: &mut Rng, scratch: &mut Scratch) {
        self.time += dtime;

        let sign = |v: f32| if v < 0.0 { -1.0 } else if v == 0.0 { 0.0 } else { 1.0 };
        let mut speed = self.vel.abs();
        speed -= speed * (self.drag * dtime);
        self.vel = speed * self.vel.map(sign) + self.jitter.pick(rng) * dtime;

        if self.collision_detection {
            self.collide(dtime, speed, ctx, rng, scratch);
        } else {
            self.pos += (self.vel + self.acc * 0.5 * dtime) * dtime;
            self.vel += self.acc * dtime;
        }

        if let Some(a) = &mut self.animated {
            a.time += dtime;
            let length = (a.frames.length_ms as f64 / 1000.0) as f32;
            if length > 0.0 {
                // Usually zero or one round; skip ahead after a long pause.
                let skip = (a.time / length - 1000.0).max(0.0).floor();
                a.frame = a.frame.wrapping_add(skip as u32);
                a.time -= skip * length;
                while a.time > length {
                    a.frame = a.frame.wrapping_add(1);
                    a.time -= length;
                }
            }
        }
    }

    fn collide(
        &mut self,
        dtime: f32,
        speed: Vec3,
        ctx: &ParticleContext,
        rng: &mut Rng,
        scratch: &mut Scratch,
    ) {
        let world = World { map: ctx.map, defs: ctx.defs, objects: ctx.objects };
        let half = Vec3::splat(self.size / 2.0);
        let mover = Mover {
            collision_box: Aabb::new(-half, half),
            step_height: 0.0,
            step_up_mode: StepUpMode::Legacy,
            acceleration: self.acc * BS,
            collide_with_objects: self.object_collision,
            this: None,
        };
        let mut pos = self.pos * BS;
        let mut vel = self.vel * BS;
        let hit =
            move_simple_with(scratch, &world, &mover, dtime, &mut pos, &mut vel).collides();

        let bounce = self.bounce.pick(rng);
        if hit && self.collision_removal {
            self.expiration = -1.0;
        } else if hit && bounce > 0.0 {
            // Only the greatest component turns round, so that a particle can skip over
            // water instead of coming back.
            let (v, s) = (&mut self.vel, speed);
            if s.y > s.x && s.y > s.z {
                v.y = -(v.y * bounce);
            } else if s.x > s.y && s.x > s.z {
                v.x = -(v.x * bounce);
            } else if s.z > s.y && s.z > s.x {
                v.z = -(v.z * bounce);
            } else {
                *v = -(*v * bounce);
            }
        } else {
            self.vel = vel / BS;
        }
        self.pos = pos / BS;
    }

    fn quad(&self, ctx: &ParticleContext, view: &View, rng: &mut Rng) -> [FxVertex; 4] {
        let life = self.time / (self.expiration + 0.1);
        let (alpha, scale) = match &self.look {
            Some(l) => (blend(&l.alpha, life, rng), blend(&l.scale, life, rng)),
            None => (1.0, Vec2::ONE),
        };

        let coord = |v: f32| (v as f64 + 0.5).floor() as i32 as i16;
        let node = I16Vec3::new(coord(self.pos.x), coord(self.pos.y), coord(self.pos.z));
        let light = match ctx.map.try_node(node) {
            Some(n) => {
                let flags = LightingFlags::of(ctx.defs.get(n.content));
                node_light_blend(ctx.daynight_ratio, n, flags)
            }
            None => blend_light(ctx.daynight_ratio, LIGHT_SUN, 0),
        };
        let light = ctx.curve.decode(light.wrapping_add(self.glow)) as u32;
        let lit = |c: u8| (light * c as u32 / 255) as u8;
        let c = self.color;
        let color = Color::argb((255.0 * alpha) as u32 as u8, lit(c.r()), lit(c.g()), lit(c.b()));

        let (uv, uv_size) = match &self.animated {
            Some(a) => {
                let corner = a.animation.texture_coords(a.texture_size, a.frame);
                let frame = a.frames.size.as_vec2() / a.texture_size.as_vec2();
                (self.uv + corner, frame * self.uv_size)
            }
            None => (self.uv, self.uv_size),
        };

        let half = scale * (self.size * 0.5);
        let corners = if self.vertical { view.upright(half, self.pos) } else { view.facing(half) };
        view.quad(self.pos * BS, corners, [uv, uv + uv_size], color)
    }
}

/// Where the player looks, prepared for many particles.
struct View {
    pitch: (f64, f64),
    yaw: (f64, f64),
    player: Vec3,
    offset: Vec3,
}

impl View {
    fn new(ctx: &ParticleContext) -> Self {
        View {
            pitch: (ctx.pitch as f64).to_radians().sin_cos(),
            yaw: (ctx.yaw as f64).to_radians().sin_cos(),
            player: ctx.player_position / BS,
            offset: ctx.camera_offset.as_vec3() * BS,
        }
    }

    /// Lower right and upper right corner of a rectangle parallel to the screen.
    fn facing(&self, half: Vec2) -> [Vec3; 2] {
        let ((sp, cp), (sy, cy)) = (self.pitch, self.yaw);
        let corner = |y: f32| {
            let (x, y) = (half.x as f64, y as f64);
            let (y, z) = ((y * cp) as f32, (y * sp) as f32 as f64);
            Vec3::new((x * cy - z * sy) as f32, y, (x * sy + z * cy) as f32)
        };
        [corner(-half.y), corner(half.y)]
    }

    /// The same for one that stands upright and turns towards the player.
    fn upright(&self, half: Vec2, pos: Vec3) -> [Vec3; 2] {
        let to = self.player - pos;
        let angle = to.z.atan2(to.x) / (std::f32::consts::PI / 180.0) + 90.0;
        let (s, c) = (angle as f64).to_radians().sin_cos();
        let x = half.x as f64;
        let (x, z) = ((x * c) as f32, (x * s) as f32);
        [Vec3::new(x, -half.y, z), Vec3::new(x, half.y, z)]
    }

    /// `pos` is in BS units.
    fn quad(
        &self,
        pos: Vec3,
        [low, high]: [Vec3; 2],
        [uv0, uv1]: [Vec2; 2],
        color: Color,
    ) -> [FxVertex; 4] {
        let base = pos - self.offset;
        let v = |p: Vec3, u: f32, v: f32| FxVertex::new(p + base, [u, v], color);
        [
            v(-high, uv0.x, uv1.y),
            v(low, uv1.x, uv1.y),
            v(high, uv1.x, uv0.y),
            v(-low, uv0.x, uv0.y),
        ]
    }
}
