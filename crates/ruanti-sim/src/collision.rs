//! Box movement against nodes and objects, a numeric port of `collisionMoveSimple`.

use crate::boxes;
use crate::map::{Block, Map};
use crate::math::{
    block_and_offset, block_of, boxes_touch, float_to_int, include_box, length, node_cube, rangelim,
};
use glam::{I16Vec3, Vec3};
use ruanti_types::{
    Aabb, BS, CONTENT_AIR, CONTENT_IGNORE, NodeBox, NodeDef, NodeDefs, StepUpMode, block_index,
};

/// Longest time a single simulation step may cover, in seconds.
pub const DTIME_LIMIT: f32 = 2.5;

/// More nodes than this in one sweep means a nonsensical velocity from the server; the
/// reference would hang on it.
const MAX_SWEPT_NODES: i64 = 4_000_000;

pub type ObjectId = u16;

/// Source of object boxes to collide with.
pub trait ObjectColliders {
    /// Append the boxes (world, BS space) of solid objects whose position is within
    /// `radius` of `center`, except `this` and the children of `this`. The local player
    /// is reported regardless of distance.
    fn collect(
        &self,
        center: Vec3,
        radius: f32,
        this: Option<ObjectId>,
        out: &mut Vec<(ObjectId, Aabb)>,
    );
}

/// A world without objects.
pub struct NoObjects;

impl ObjectColliders for NoObjects {
    fn collect(&self, _: Vec3, _: f32, _: Option<ObjectId>, _: &mut Vec<(ObjectId, Aabb)>) {}
}

/// Everything that movement can bump into.
#[derive(Clone, Copy)]
pub struct World<'a> {
    pub map: &'a Map,
    pub defs: &'a NodeDefs,
    pub objects: &'a dyn ObjectColliders,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Obstacle {
    Node(I16Vec3),
    Object(ObjectId),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Collision {
    pub obstacle: Obstacle,
    /// `None` when the player was caught by the node they sneak on.
    pub axis: Option<Axis>,
    pub new_pos: Vec3,
    pub old_speed: Vec3,
    pub new_speed: Vec3,
}

impl Collision {
    /// Position of the node hit. The reference uses the origin for objects, and looks
    /// up node properties there.
    pub fn node_or_origin(&self) -> I16Vec3 {
        match self.obstacle {
            Obstacle::Node(p) => p,
            Obstacle::Object(_) => I16Vec3::ZERO,
        }
    }
    pub fn is_node(&self) -> bool {
        matches!(self.obstacle, Obstacle::Node(_))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MoveResult {
    pub touching_ground: bool,
    pub standing_on_object: bool,
    pub collisions: Vec<Collision>,
}

impl MoveResult {
    pub fn collides(&self) -> bool {
        !self.collisions.is_empty()
    }
}

struct Candidate {
    obstacle: Obstacle,
    aabb: Aabb,
    /// Node content, to look up the bounce only for what is actually hit.
    content: u16,
    is_unloaded: bool,
    is_step_up: bool,
}

impl Candidate {
    fn node(p: I16Vec3, aabb: Aabb, content: u16, is_unloaded: bool) -> Self {
        Candidate { obstacle: Obstacle::Node(p), aabb, content, is_unloaded, is_step_up: false }
    }
    fn bouncy(&self, defs: &NodeDefs) -> u8 {
        if self.is_unloaded || self.is_object() {
            return 0;
        }
        defs.get(self.content).group("bouncy").unsigned_abs() as u8
    }
    fn is_object(&self) -> bool {
        matches!(self.obstacle, Obstacle::Object(_))
    }
}

/// Buffers for [`move_simple_with`] and the result of its last call.
///
/// Keeping one across calls saves allocations when many boxes move.
#[derive(Default)]
pub struct Scratch {
    buffers: Buffers,
    result: MoveResult,
}

#[derive(Default)]
struct Buffers {
    candidates: Vec<Candidate>,
    boxes: Vec<Aabb>,
    objects: Vec<(ObjectId, Aabb)>,
}

/// The space a moving box can touch within a time, generously rounded.
///
/// [`axis_aligned_collision`] cannot report a box that lies outside of it, so such boxes
/// need no closer look.
struct Reach {
    min: Vec3,
    max: Vec3,
}

impl Reach {
    fn new(moving: &Aabb, speed: Vec3, dtime: f32) -> Option<Reach> {
        let way = speed * dtime;
        let min = moving.min.min(moving.min + way);
        let max = moving.max.max(moving.max + way);
        // Odd numbers from the server are left to the full test.
        let ordered = dtime >= 0.0 && moving.min.cmple(moving.max).all();
        if !(ordered && way.is_finite() && min.is_finite() && max.is_finite()) {
            return None;
        }
        // Far more than the rounding error of the collision test at these coordinates.
        let margin = Vec3::splat(1.0 + 1e-6 * min.abs().max(max.abs()).max_element());
        Some(Reach { min: min - margin, max: max + margin })
    }

    fn misses(&self, b: &Aabb) -> bool {
        (b.min.cmpgt(self.max) | b.max.cmplt(self.min)).any() && b.min.cmple(b.max).all()
    }

    fn contains(&self, min: Vec3, max: Vec3) -> bool {
        min.cmpge(self.min).all() && max.cmple(self.max).all()
    }

    /// Room for the box to be pushed out of something it is already inside.
    fn widened(self) -> Reach {
        Reach { min: self.min - Vec3::splat(0.25 * BS), max: self.max + Vec3::splat(0.25 * BS) }
    }

    /// The nodes whose cubes it does not miss.
    fn nodes(&self) -> NodeRange {
        let half = 0.51 * BS;
        let low = ((self.min - Vec3::splat(half)) / BS).ceil();
        let high = ((self.max + Vec3::splat(half)) / BS).floor();
        NodeRange { min: low.as_i16vec3(), max: high.as_i16vec3() }
    }
}

#[derive(Clone, Copy)]
struct NodeRange {
    min: I16Vec3,
    max: I16Vec3,
}

impl NodeRange {
    const ALL: NodeRange = NodeRange { min: I16Vec3::MIN, max: I16Vec3::MAX };
}

/// Limit speed to avoid hangs, and cut it to four decimals so that rounding errors all
/// fall on the same side.
fn limit_speed(v: Vec3) -> Vec3 {
    let f = |x: f32| (rangelim(x, -5000.0, 5000.0) * 10000.0).trunc() / 10000.0;
    Vec3::new(f(v.x), f(v.y), f(v.z))
}

/// First axis on which a moving box hits a static one within `dtime_max`, and when.
///
/// The time can be negative when the boxes overlap a little already.
pub fn axis_aligned_collision(
    fixed: &Aabb,
    moving: &Aabb,
    speed: Vec3,
    dtime_max: f32,
) -> Option<(Axis, f32)> {
    let sum = (moving.max - moving.min) + (fixed.max - fixed.min);
    let outer = moving.max.max(fixed.max) - moving.min.min(fixed.min);

    // Whether the boxes overlap on axis `a` after `time`.
    let overlaps = |a: usize, time: f32| {
        (moving.max[a] + speed[a] * time).max(fixed.max[a])
            - (moving.min[a] + speed[a] * time).min(fixed.min[a])
            - sum[a]
            < 0.0
    };

    for (axis, others) in [(Axis::Y, [0, 2]), (Axis::X, [1, 2]), (Axis::Z, [0, 1])] {
        let a = axis.index();
        if speed[a] == 0.0 {
            continue;
        }
        let distance = outer[a] - sum[a];
        let dtime = distance / speed[a].abs();
        if dtime > dtime_max {
            return None;
        }
        // How deep a box may already be inside and still be pushed back out.
        let inner_margin = (-0.5 * (fixed.max[a] - fixed.min[a])).max(-2.0);
        let approaching = if speed[a] > 0.0 {
            fixed.min[a] - moving.max[a] > inner_margin
        } else {
            moving.min[a] - fixed.max[a] > inner_margin
        };
        let time = dtime.max(0.0);
        if approaching && overlaps(others[0], time) && overlaps(others[1], time) {
            return Some((axis, dtime));
        }
    }
    None
}

/// Whether raising the box by `y_increase` would push it into a ceiling.
fn would_hit_ceiling(candidates: &[Candidate], moving: &Aabb, y_increase: f32) -> bool {
    candidates.iter().any(|c| {
        let s = &c.aabb;
        moving.max.y <= s.min.y
            && moving.max.y + y_increase > s.min.y
            && moving.min.x < s.max.x
            && moving.max.x > s.min.x
            && moving.min.z < s.max.z
            && moving.max.z > s.min.z
    })
}

/// How a node takes part in collisions.
#[derive(Clone, Copy)]
enum Kind {
    Passable,
    /// The collision box is exactly the node's cube.
    Cube,
    Other,
}

impl Kind {
    fn of(def: &NodeDef) -> Kind {
        let own = match &def.collision_box {
            NodeBox::Fixed(b) | NodeBox::Leveled(b) => !b.is_empty(),
            NodeBox::Connected { fixed, .. } => !fixed.is_empty(),
            NodeBox::Regular | NodeBox::WallMounted { .. } => false,
        };
        if !def.walkable {
            Kind::Passable
        } else if !own && matches!(def.node_box, NodeBox::Regular) {
            Kind::Cube
        } else {
            Kind::Other
        }
    }
}

/// Whether the area is small, loaded, and holds nothing but air that nothing bumps into.
fn only_air(world: &World, min: I16Vec3, max: I16Vec3) -> bool {
    let (low, high) = (block_of(min), block_of(max));
    let wide = (high - low).max_element() > 1;
    if wide || min.cmpgt(max).any() || world.defs.get(CONTENT_AIR).walkable {
        return false;
    }
    (low.z..=high.z).all(|z| {
        (low.y..=high.y).all(|y| {
            (low.x..=high.x)
                .all(|x| world.map.block(I16Vec3::new(x, y, z)).is_some_and(Block::is_air))
        })
    })
}

/// Collect node boxes in an area of nodes. Returns false when no node in it is known.
///
/// `FAST` takes shortcuts that give the same boxes. Full cubes outside of `cubes` are left
/// out.
fn add_node_boxes<const FAST: bool>(
    world: &World,
    min: I16Vec3,
    max: I16Vec3,
    cubes: NodeRange,
    buffers: &mut Buffers,
) -> bool {
    let Buffers { candidates: out, boxes, .. } = buffers;
    let extent = |a: i16, b: i16| (b as i64 - a as i64 + 1).max(0);
    let volume = extent(min.x, max.x) * extent(min.y, max.y) * extent(min.z, max.z);
    if volume > MAX_SWEPT_NODES {
        log::warn!("movement sweeps {volume} nodes, ignoring it");
        return false;
    }

    let air_walkable = world.defs.get(CONTENT_AIR).walkable;
    let skip_air = FAST && !air_walkable;
    let mut any_valid = false;
    // A small box sweeps at most two blocks along each axis, met over and over.
    let mut blocks: [Option<(I16Vec3, Option<&Block>)>; 8] = [None; 8];
    // What contents seen before are, since few kinds make up most of the world.
    let mut kinds = [(CONTENT_IGNORE, Kind::Passable); 8];
    for z in min.z..=max.z {
        for y in min.y..=max.y {
            // The part of this row where full cubes are wanted.
            let wanted = (cubes.min.y..=cubes.max.y).contains(&y)
                && (cubes.min.z..=cubes.max.z).contains(&z);
            let cube_x = if wanted { (cubes.min.x, cubes.max.x) } else { (i16::MAX, i16::MIN) };
            let mut x = min.x as i32;
            while x <= max.x as i32 {
                let first = I16Vec3::new(x as i16, y, z);
                let (bp, rel) = block_and_offset(first);
                let slot = &mut blocks[(bp.x & 1 | (bp.y & 1) << 1 | (bp.z & 1) << 2) as usize];
                let block = match *slot {
                    Some((known, b)) if known == bp => b,
                    _ => {
                        let b = world.map.block(bp);
                        *slot = Some((bp, b));
                        b
                    }
                };
                // The part of the row inside this block.
                let row_end = x | 15;
                let len = (row_end.min(max.x as i32) - x + 1) as usize;
                let start = x;
                x = row_end + 1;
                let Some(block) = block else {
                    // One box for the rest of the row inside this unloaded block.
                    let mut aabb = node_cube(first);
                    include_box(&mut aabb, node_cube(I16Vec3::new(row_end as i16, y, z)));
                    out.push(Candidate::node(first, aabb, CONTENT_IGNORE, true));
                    continue;
                };
                if !air_walkable && block.is_air() {
                    any_valid = true;
                    continue;
                }
                let at = block_index(rel.x as usize, rel.y as usize, rel.z as usize);
                let mut nx = start as i16;
                for &n in &block.data().nodes[at..at + len] {
                    let px = nx;
                    nx = nx.wrapping_add(1);
                    if skip_air && n.content == CONTENT_AIR {
                        any_valid = true;
                        continue;
                    }
                    let p = I16Vec3::new(px, y, z);
                    if n.content == CONTENT_IGNORE {
                        if !FAST || (cube_x.0 <= px && px <= cube_x.1) {
                            out.push(Candidate::node(p, node_cube(p), CONTENT_IGNORE, true));
                        }
                        continue;
                    }
                    any_valid = true;
                    if FAST {
                        let slot = &mut kinds[(n.content & 7) as usize];
                        // `IGNORE` marks an empty slot, and was dealt with above.
                        if slot.0 != n.content {
                            *slot = (n.content, Kind::of(world.defs.get(n.content)));
                        }
                        match slot.1 {
                            Kind::Passable => continue,
                            Kind::Cube => {
                                if cube_x.0 <= px && px <= cube_x.1 {
                                    out.push(Candidate::node(p, node_cube(p), n.content, false));
                                }
                                continue;
                            }
                            Kind::Other => {}
                        }
                    }
                    let def = world.defs.get(n.content);
                    if !def.walkable {
                        continue;
                    }
                    let neighbors = boxes::neighbors(world.map, world.defs, p, n);
                    boxes.clear();
                    boxes::collision_boxes(n, def, neighbors, boxes);
                    let pf = p.as_vec3() * BS;
                    out.extend(
                        boxes
                            .iter()
                            .map(|b| Candidate::node(p, b.translated(pf), n.content, false)),
                    );
                }
            }
        }
    }
    any_valid
}

fn add_object_boxes(
    world: &World,
    box_0: &Aabb,
    dtime: f32,
    pos: Vec3,
    speed: Vec3,
    this: Option<ObjectId>,
    buffers: &mut Buffers,
) {
    const TOLERANCE: f32 = 1.5 * BS;
    let radius = length(speed) * dtime + length(box_0.max - box_0.min) + TOLERANCE;
    let Buffers { candidates, objects, .. } = buffers;
    objects.clear();
    world.objects.collect(pos, radius, this, objects);
    candidates.extend(objects.drain(..).map(|(id, aabb)| Candidate {
        obstacle: Obstacle::Object(id),
        aabb,
        content: CONTENT_IGNORE,
        is_unloaded: false,
        is_step_up: false,
    }));
}

/// A box that is about to move.
#[derive(Clone, Copy, Debug)]
pub struct Mover {
    /// Box relative to the position, in BS space.
    pub collision_box: Aabb,
    /// Highest obstacle to walk up onto, in BS space.
    pub step_height: f32,
    pub step_up_mode: StepUpMode,
    pub acceleration: Vec3,
    pub collide_with_objects: bool,
    /// Object that owns the box, which never collides with itself.
    pub this: Option<ObjectId>,
}

/// Move a box for `dtime` seconds, updating position and speed in place.
pub fn move_simple(
    world: &World,
    mover: &Mover,
    dtime: f32,
    pos: &mut Vec3,
    speed: &mut Vec3,
) -> MoveResult {
    let mut scratch = Scratch::default();
    move_simple_with(&mut scratch, world, mover, dtime, pos, speed);
    scratch.result
}

/// [`move_simple`] with buffers that are reused. The result is valid until the next call.
pub fn move_simple_with<'s>(
    scratch: &'s mut Scratch,
    world: &World,
    mover: &Mover,
    dtime: f32,
    pos: &mut Vec3,
    speed: &mut Vec3,
) -> &'s MoveResult {
    let Scratch { buffers, result } = scratch;
    result.touching_ground = false;
    result.standing_on_object = false;
    result.collisions.clear();
    movement::<true>(buffers, result, world, mover, dtime, pos, speed);
    result
}

fn movement<const FAST: bool>(
    buffers: &mut Buffers,
    result: &mut MoveResult,
    world: &World,
    mover: &Mover,
    dtime: f32,
    pos: &mut Vec3,
    speed: &mut Vec3,
) {
    // Stepping up looks above the box, so only boxes that cannot step are looked after
    // closely. The first try leaves out the cubes that are out of reach.
    let (start_pos, start_speed) = (*pos, *speed);
    let near = FAST && mover.step_height <= 0.0;
    if near && attempt::<FAST>(buffers, result, world, mover, dtime, pos, speed, true) {
        return;
    }
    (*pos, *speed) = (start_pos, start_speed);
    result.touching_ground = false;
    result.standing_on_object = false;
    result.collisions.clear();
    attempt::<FAST>(buffers, result, world, mover, dtime, pos, speed, false);
}

/// With `near`, returns false when the box got further than the collected cubes allow; the
/// outputs are then worthless.
#[allow(clippy::too_many_arguments)]
fn attempt<const FAST: bool>(
    buffers: &mut Buffers,
    result: &mut MoveResult,
    world: &World,
    mover: &Mover,
    mut dtime: f32,
    pos: &mut Vec3,
    speed: &mut Vec3,
    near: bool,
) -> bool {
    let box_0 = mover.collision_box;
    let mut accel = mover.acceleration;
    if *speed == Vec3::ZERO && accel == Vec3::ZERO {
        return true;
    }
    if dtime > DTIME_LIMIT {
        log::warn!("movement step of {dtime} s is too long, details are lost");
        dtime = DTIME_LIMIT;
    }

    let mut avg_speed = limit_speed(*speed + accel * 0.5 * dtime);

    buffers.candidates.clear();
    let new_pos = *pos + avg_speed * dtime;
    let mut min_pos = pos.min(new_pos);
    // The player often stands at exactly n.5; bias the rounding.
    min_pos.y += 0.01 * BS;
    let max_pos = pos.max(new_pos);
    let min = float_to_int(min_pos + box_0.min, BS).saturating_sub(I16Vec3::ONE);
    let max = float_to_int(max_pos + box_0.max, BS).saturating_add(I16Vec3::ONE);
    if FAST && !mover.collide_with_objects && only_air(world, min, max) {
        // Nothing to hit: the same as what the loop below does without candidates.
        *pos += avg_speed * dtime;
        *speed = limit_speed(*speed + accel * dtime);
        return true;
    }
    let region = if near {
        match Reach::new(&box_0.translated(*pos), avg_speed, dtime) {
            Some(r) => Some(r.widened()),
            None => return false,
        }
    } else {
        None
    };
    let cubes = region.as_ref().map_or(NodeRange::ALL, Reach::nodes);
    if !add_node_boxes::<FAST>(world, min, max, cubes, buffers) {
        // Nothing is loaded here yet, so nothing can be said about collisions.
        *speed = Vec3::ZERO;
        return true;
    }
    if mover.collide_with_objects {
        add_object_boxes(world, &box_0, dtime, *pos, avg_speed, mover.this, buffers);
    }
    let candidates = &mut buffers.candidates;

    for round in 0.. {
        if round >= 100 {
            log::warn!("too many collisions in one movement step");
            break;
        }
        let moving = box_0.translated(*pos);

        let mut nearest = None;
        let mut nearest_dtime = dtime;
        let reach = if FAST { Reach::new(&moving, avg_speed, dtime) } else { None };
        if let Some(region) = &region
            && !reach.as_ref().is_some_and(|r| region.contains(r.min, r.max))
        {
            return false;
        }
        for (i, c) in candidates.iter().enumerate() {
            if c.is_step_up || reach.as_ref().is_some_and(|r| r.misses(&c.aabb)) {
                continue;
            }
            if let Some((axis, t)) =
                axis_aligned_collision(&c.aabb, &moving, avg_speed, nearest_dtime)
                && t < nearest_dtime
            {
                nearest_dtime = t;
                nearest = Some((axis, i));
            }
        }

        let Some((axis, index)) = nearest else {
            *pos += avg_speed * dtime;
            *speed = limit_speed(*speed + accel * dtime);
            break;
        };
        let hit = &candidates[index];
        let (hit_box, bouncy, is_unloaded) = (hit.aabb, hit.bouncy(world.defs), hit.is_unloaded);
        let (obstacle, is_object) = (hit.obstacle, hit.is_object());

        let step_up = axis != Axis::Y && {
            // Look slightly ahead, so that the space above the obstacle is checked too.
            let ahead = nearest_dtime + 0.1 * (dtime - nearest_dtime).abs();
            let mut step_box = moving;
            for a in [0, 2] {
                step_box.min[a] += avg_speed[a] * ahead;
                step_box.max[a] += avg_speed[a] * ahead;
            }
            moving.min.y < hit_box.max.y
                && moving.min.y + mover.step_height > hit_box.max.y
                && !would_hit_ceiling(candidates, &step_box, hit_box.max.y - moving.min.y)
        };

        // A negative time means the boxes overlap already; the position is fixed below.
        if nearest_dtime > 0.0 {
            avg_speed = *speed + accel * 0.5 * nearest_dtime;
            *pos += avg_speed * nearest_dtime;
            *speed = limit_speed(*speed + accel * nearest_dtime);
            dtime -= nearest_dtime;
        }

        let old_speed = *speed;
        let may_step = match mover.step_up_mode {
            StepUpMode::Legacy => true,
            StepUpMode::Floaty => speed.y <= 0.0,
            StepUpMode::Rigid => speed.y == 0.0,
        };
        if step_up && may_step {
            candidates[index].is_step_up = true;
        } else {
            let a = axis.index();
            let v = avg_speed[a];
            if v != 0.0 {
                // Snap to the surface instead of trusting the computed time.
                pos[a] = if v < 0.0 {
                    hit_box.max[a] - box_0.min[a]
                } else {
                    hit_box.min[a] - box_0.max[a]
                };
            }
            let bounce = -(bouncy as f32) / 100.0;
            if bounce < -1e-4 && v.abs() > BS * 3.0 {
                speed[a] *= bounce;
            } else {
                speed[a] = 0.0;
                // Do not collide again in the next rounds.
                accel[a] = 0.0;
            }
            if axis == Axis::Y && accel.y == 0.0 && avg_speed.y < 0.0 {
                result.touching_ground = true;
                result.standing_on_object = is_object;
            }
        }

        if !is_unloaded && !step_up {
            result.collisions.push(Collision {
                obstacle,
                axis: Some(axis),
                new_pos: *pos,
                old_speed,
                new_speed: *speed,
            });
        }

        if dtime < BS * 1e-10 {
            break;
        }
        avg_speed = limit_speed(*speed + accel * 0.5 * dtime);
    }

    // Finish stepping up, and find out whether the box rests on something.
    let mut moved = box_0.translated(*pos);
    if let Some(region) = &region
        && !region.contains(moved.min - Vec3::splat(0.1), moved.max + Vec3::splat(0.1))
    {
        return false;
    }
    for c in candidates.iter() {
        let s = &c.aabb;
        if s.max.x > moved.min.x
            && s.min.x < moved.max.x
            && s.max.z > moved.min.z
            && s.min.z < moved.max.z
        {
            // Only ever up, in case there are several.
            if c.is_step_up && s.max.y > moved.min.y {
                pos.y = s.max.y - box_0.min.y;
                moved = box_0.translated(*pos);
            }
            if (s.max.y - moved.min.y).abs() < 0.05 {
                result.touching_ground = true;
                result.standing_on_object = c.is_object();
            }
        }
    }
    true
}

/// Whether a box at `pos` is inside something solid or not loaded.
pub fn intersects(
    world: &World,
    box_0: &Aabb,
    pos: Vec3,
    this: Option<ObjectId>,
    collide_with_objects: bool,
) -> bool {
    let mut buffers = Buffers::default();
    let min = float_to_int(pos + box_0.min, BS).saturating_sub(I16Vec3::ONE);
    let max = float_to_int(pos + box_0.max, BS).saturating_add(I16Vec3::ONE);
    if !add_node_boxes::<true>(world, min, max, NodeRange::ALL, &mut buffers) {
        return true;
    }
    if collide_with_objects {
        add_object_boxes(world, box_0, 0.0, pos, Vec3::ZERO, this, &mut buffers);
    }
    // Shrunk a little, since touching faces are no intersection.
    let tolerance = Vec3::splat(0.1 * BS);
    let check = Aabb::new(box_0.min + (pos + tolerance), box_0.max + (pos - tolerance));
    buffers.candidates.iter().any(|c| boxes_touch(&c.aabb, &check))
}

#[cfg(test)]
#[path = "collision_fast_tests.rs"]
mod fast_tests;

#[cfg(test)]
mod tests {
    //! The reference's own collision tests.
    use super::*;
    use crate::testing::{self, block_filled};
    use ruanti_types::MapNode;

    fn aabb(v: [f32; 6]) -> Aabb {
        Aabb::new(Vec3::new(v[0], v[1], v[2]), Vec3::new(v[3], v[4], v[5]))
    }

    #[test]
    fn axis_aligned() {
        let third = Vec3::splat(-1.0 / 3.0);
        let seventh = Vec3::splat(1.0 / 7.0);
        let unit = [0., 0., 0., 1., 1., 1.];
        let double = [0., 0., 0., 2., 2., 2.];
        type Case = ([f32; 6], [f32; 6], Vec3, f32, Option<(Axis, f32)>);
        let v = Vec3::new;
        let cases: [Case; 15] = [
            (unit, [-2., 0., 0., -1., 1., 1.], v(1., 0., 0.), 1.0, Some((Axis::X, 1.0))),
            (unit, [-2., 0., 0., -1., 1., 1.], v(-1., 0., 0.), 1.0, None),
            (unit, [-2., 1.5, 0., -1., 2.5, 1.], v(1., 0., 0.), 1.0, None),
            (unit, [-2., -1.5, 0., -1.5, 0.5, 1.], v(0.5, 0.1, 0.), 3.0, Some((Axis::X, 3.0))),
            (unit, [2., 0., 0., 3., 1., 1.], v(-1., 0., 0.), 1.0, Some((Axis::X, 1.0))),
            (unit, [2., 0., 0., 3., 1., 1.], v(1., 0., 0.), 1.0, None),
            (unit, [2., 0., 1.5, 3., 1., 3.5], v(-1., 0., 0.), 1.0, None),
            (unit, [2., -1.5, 0., 2.5, -0.5, 1.], v(-0.5, 0.2, 0.), 2.51, Some((Axis::Y, 2.5))),
            (unit, [2., -1.5, 0., 2.5, -0.5, 1.], v(-0.5, 0.3, 0.), 2.1, Some((Axis::X, 2.0))),
            (double, [2.3, 2.29, 2.29, 4.2, 4.2, 4.2], third, 1.0, Some((Axis::X, 0.9))),
            (double, [2.29, 2.3, 2.29, 4.2, 4.2, 4.2], third, 1.0, Some((Axis::Y, 0.9))),
            (double, [2.29, 2.29, 2.3, 4.2, 4.2, 4.2], third, 1.0, Some((Axis::Z, 0.9))),
            (double, [-4.2, -4.2, -4.2, -2.3, -2.29, -2.29], seventh, 17.1, Some((Axis::X, 16.1))),
            (double, [-4.2, -4.2, -4.2, -2.29, -2.3, -2.29], seventh, 17.0, Some((Axis::Y, 16.1))),
            (double, [-4.2, -4.2, -4.2, -2.29, -2.29, -2.3], seventh, 17.0, Some((Axis::Z, 16.1))),
        ];
        for x in -3..=3 {
            for y in -3..=3 {
                for z in -3..=3 {
                    let at = Vec3::new(x as f32, y as f32, z as f32);
                    for (i, (s, m, speed, dtime, expected)) in cases.iter().enumerate() {
                        let (s, m) = (aabb(*s).translated(at), aabb(*m).translated(at));
                        let got = axis_aligned_collision(&s, &m, *speed, *dtime);
                        assert_eq!(got.map(|g| g.0), expected.map(|e| e.0), "case {i} at {at}");
                        if let (Some(g), Some(e)) = (got, expected) {
                            assert!((g.1 - e.1).abs() < 0.001, "case {i} at {at}");
                        }
                    }
                }
            }
        }
    }

    struct Run {
        pos: Vec3,
        speed: Vec3,
        result: MoveResult,
    }

    /// Move a small box over a stone floor at y = 0. Everything in nodes.
    fn run(pos: [f32; 3], speed: [f32; 3], accel_y: f32, dtime: f32) -> Run {
        let (defs, ids) = testing::defs();
        let mut map = Map::new();
        for z in -1..=1 {
            for y in -1..=1 {
                for x in -1..=1 {
                    map.insert_block(I16Vec3::new(x, y, z), block_filled(MapNode::AIR));
                }
            }
        }
        for x in 0..16 {
            for z in 0..16 {
                map.set_node_raw(I16Vec3::new(x, 0, z), MapNode::new(ids.stone));
            }
        }
        let world = World { map: &map, defs: &defs, objects: &NoObjects };
        let mover = Mover {
            collision_box: aabb([-1., 0., -1., 1., 14., 1.]),
            step_height: 0.0,
            step_up_mode: StepUpMode::Legacy,
            acceleration: Vec3::new(0.0, accel_y * BS, 0.0),
            collide_with_objects: true,
            this: None,
        };
        let mut pos = Vec3::from_array(pos) * BS;
        let mut speed = Vec3::from_array(speed) * BS;
        let result = move_simple(&world, &mover, dtime, &mut pos, &mut speed);
        Run { pos: pos / BS, speed: speed / BS, result }
    }

    #[track_caller]
    fn near(a: Vec3, b: [f32; 3]) {
        assert!((a - Vec3::from_array(b)).abs().max_element() < 1e-5, "{a} is not {b:?}");
    }

    #[test]
    fn move_with_acceleration() {
        let r = run([4., 1., 4.], [0.; 3], 1.0, 1.0);
        assert_eq!(r.result, MoveResult::default());
        near(r.pos, [4., 1.5, 4.]);
        near(r.speed, [0., 1., 0.]);
    }

    #[test]
    fn land_on_ground() {
        // Standing, slightly inside the ground, and falling.
        for (y, vy, dtime) in [(0.5, 0., 0.05), (0.499, 0., 0.05), (1.2345, -3., 0.5)] {
            let r = run([0., y, 0.], [0., vy, 0.], -9.81, dtime);
            assert!(r.result.touching_ground && !r.result.standing_on_object);
            near(r.speed, [0.; 3]);
            if vy == 0.0 {
                near(r.pos, [0., 0.5, 0.]);
            }
            let [c] = r.result.collisions[..] else { panic!("one collision expected") };
            assert_eq!(c.obstacle, Obstacle::Node(I16Vec3::ZERO));
            assert_eq!(c.axis, Some(Axis::Y));
        }
    }

    #[test]
    fn jump_leaves_ground() {
        let r = run([0., 0.5, 0.], [0., 2., 0.], -9.81, 0.2);
        assert_eq!(r.result, MoveResult::default());
        let r = run(r.pos.to_array(), r.speed.to_array(), -9.81, 0.5);
        assert!(r.result.touching_ground);
        near(r.speed, [0.; 3]);
    }

    #[test]
    fn slide_over_ground() {
        let r = run([0., 0.5, 0.], [-1.6, 0., -1.7], 0.0, 1.0);
        assert!(!r.result.collides());
        near(r.pos, [-1.6, 0.5, -1.7]);
        near(r.speed, [-1.6, 0., -1.7]);

        let r = run([5.5, 0.5, 5.5], [-1., 0., -0.1], -9.81, 1.0);
        assert!(r.result.touching_ground);
        near(r.pos, [4.5, 0.5, 5.4]);
        near(r.speed, [-1., 0., -0.1]);
        let [c] = r.result.collisions[..] else { panic!("one collision expected") };
        assert_eq!(c.obstacle, Obstacle::Node(I16Vec3::new(5, 0, 5)));
    }

    #[test]
    fn unloaded_world_stops_movement() {
        let r = run([500., 500., 500.], [1., 2., 3.], -9.81, 0.1);
        assert_eq!((r.pos, r.speed), (Vec3::splat(500.0), Vec3::ZERO));
    }
}
