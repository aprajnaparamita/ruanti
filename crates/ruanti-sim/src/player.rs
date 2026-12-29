//! Movement of the local player.
//!
//! Servers check movement, so this follows the reference's `LocalPlayer` and the player
//! part of `ClientEnvironment::step` operation by operation, including their quirks.

use crate::boxes;
use crate::collision::{
    Axis, Collision, DTIME_LIMIT, MoveResult, Mover, ObjectId, Obstacle, World, intersects,
    move_simple,
};
use crate::map::Map;
use crate::math::{
    float_to_int, include_box, int_to_float, length, length_sq, normalized, rangelim, rotate_xz,
    rotate_yz,
};
use glam::{I16Vec3, Vec3};
use ruanti_types::{
    Aabb, BS, CONTENT_IGNORE, Groups, MapNode, Movement, NodeDef, NodeDefs, PhysicsOverride,
    StepUpMode,
};

const UP: I16Vec3 = I16Vec3::Y;

/// State of the movement keys, already combined with toggles and analog input.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Control {
    /// Analog strength of the direction keys, 0..=1.
    pub up: f32,
    pub down: f32,
    pub left: f32,
    pub right: f32,
    pub jump: bool,
    pub aux1: bool,
    pub sneak: bool,
    pub zoom: bool,
    pub dig: bool,
    pub place: bool,
    /// Degrees; looking down is positive.
    pub pitch: f32,
    /// Degrees; 0 looks along +Z, 90 along -X.
    pub yaw: f32,
    /// 0..=1.
    pub movement_speed: f32,
    /// Radians relative to the view; 0 is forward, positive is right.
    pub movement_direction: f32,
}

impl Control {
    /// Derive speed and direction from the keys, unless none is held: then values from
    /// a joystick stay as they are.
    pub fn set_movement_from_keys(&mut self) {
        let x = self.right - self.left;
        let y = self.up - self.down;
        if x != 0.0 || y != 0.0 {
            self.movement_direction = x.atan2(y);
            self.movement_speed = (x * x + y * y).sqrt().min(1.0);
        }
    }

    /// Walk forward at full speed, keeping only sideways input.
    pub fn continue_forward(&mut self) {
        self.movement_speed = 1.0;
        self.movement_direction = self.movement_direction.sin().atan2(1.0);
    }

    pub fn is_moving(&self) -> bool {
        self.movement_speed > 0.001
    }

    /// Key bits as sent to the server.
    pub fn key_bits(&self) -> u32 {
        [
            self.up > 0.0,
            self.down > 0.0,
            self.left > 0.0,
            self.right > 0.0,
            self.jump,
            self.aux1,
            self.sneak,
            self.dig,
            self.place,
            self.zoom,
        ]
        .iter()
        .enumerate()
        .fold(0, |bits, (i, on)| bits | (*on as u32) << i)
    }
}

/// The user's movement settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MoveSettings {
    pub free_move: bool,
    pub pitch_move: bool,
    pub fast_move: bool,
    pub continuous_forward: bool,
    pub always_fly_fast: bool,
    pub aux1_descends: bool,
    pub noclip: bool,
    pub autojump: bool,
}

impl Default for MoveSettings {
    fn default() -> Self {
        MoveSettings {
            free_move: false,
            pitch_move: false,
            fast_move: false,
            continuous_forward: false,
            always_fly_fast: true,
            aux1_descends: false,
            noclip: false,
            autojump: false,
        }
    }
}

/// Privileges that change movement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MovePrivileges {
    pub fly: bool,
    pub fast: bool,
    pub noclip: bool,
}

/// The player's own active object, as far as movement needs it.
#[derive(Clone, Copy, Debug)]
pub struct PlayerObject<'a> {
    pub id: ObjectId,
    /// From the object properties, in BS space.
    pub step_height: f32,
    pub step_up_mode: StepUpMode,
    pub armor_groups: &'a Groups,
    /// World position of the player's object while it is attached to another one.
    pub attached_at: Option<Vec3>,
}

/// Everything outside the player that a step depends on.
#[derive(Clone, Copy)]
pub struct PlayerContext<'a> {
    pub world: World<'a>,
    pub settings: MoveSettings,
    pub privileges: MovePrivileges,
    /// `None` until the server has sent the player's object.
    pub object: Option<PlayerObject<'a>>,
}

impl PlayerContext<'_> {
    fn attached_at(&self) -> Option<Vec3> {
        self.object.and_then(|o| o.attached_at)
    }
    fn free_move(&self) -> bool {
        self.settings.free_move && self.privileges.fly
    }
    fn mover(&self, collision_box: Aabb, step_height: f32, acceleration: Vec3) -> Mover {
        Mover {
            collision_box,
            step_height,
            step_up_mode: self.object.map_or(StepUpMode::Legacy, |o| o.step_up_mode),
            acceleration,
            collide_with_objects: true,
            this: self.object.map(|o| o.id),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PlayerEvent {
    Jumped,
    /// Landed on a node; `Player::camera_impact` holds the speed.
    RegainedGround,
    /// Took fall damage; it is subtracted from `hp` already and must be sent.
    FallDamage(u16),
}

/// The local player's physical state. Lengths and speeds are in BS space.
#[derive(Clone, Debug)]
pub struct Player {
    position: Vec3,
    pub speed: Vec3,
    /// Degrees.
    pub yaw: f32,
    pub pitch: f32,
    pub control: Control,
    movement: Movement,
    pub physics: PhysicsOverride,
    pub collision_box: Aabb,
    /// In nodes.
    pub eye_height: f32,
    pub zoom_fov: f32,
    /// 0 until the server sends health.
    pub hp: u16,
    pub breath: u16,

    pub touching_ground: bool,
    /// Flips while floating at the surface, so that the player bobs a little.
    pub in_liquid: bool,
    /// Steady version of `in_liquid`, which decides the maximum speed.
    pub in_liquid_stable: bool,
    pub move_resistance: u8,
    pub is_climbing: bool,
    pub swimming_vertical: bool,
    pub swimming_pitch: bool,
    /// Downward acceleration in effect.
    pub gravity: f32,
    /// Speed of the last landing, for view bobbing. The camera resets it.
    pub camera_impact: f32,

    added_velocity: Vec3,
    standing_node: I16Vec3,
    sneak_node: I16Vec3,
    sneak_node_top: Aabb,
    sneak_node_exists: bool,
    sneak_ladder_detected: bool,
    can_jump: bool,
    disable_jump: bool,
    disable_descend: bool,
    autojump: bool,
    autojump_time: f32,

    // Only used by the old movement code.
    old_sneak_node_ymax: f32,
    old_need_sneak_node: bool,
    old_node_below: I16Vec3,
    old_node_below_was_air: bool,
}

impl Default for Player {
    fn default() -> Self {
        let far = I16Vec3::splat(i16::MAX);
        Player {
            position: Vec3::ZERO,
            speed: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            control: Control::default(),
            movement: scaled(crate::defaults::movement()),
            physics: PhysicsOverride::default(),
            collision_box: Aabb::new(
                Vec3::new(-BS * 0.30, 0.0, -BS * 0.30),
                Vec3::new(BS * 0.30, BS * 1.75, BS * 0.30),
            ),
            eye_height: 1.625,
            zoom_fov: 0.0,
            hp: 0,
            breath: 10,
            touching_ground: false,
            in_liquid: false,
            in_liquid_stable: false,
            move_resistance: 0,
            is_climbing: false,
            swimming_vertical: false,
            swimming_pitch: false,
            gravity: 0.0,
            camera_impact: 0.0,
            added_velocity: Vec3::ZERO,
            standing_node: I16Vec3::ZERO,
            sneak_node: far,
            sneak_node_top: Aabb::default(),
            sneak_node_exists: false,
            sneak_ladder_detected: false,
            can_jump: false,
            disable_jump: false,
            disable_descend: false,
            autojump: false,
            autojump_time: 0.0,
            old_sneak_node_ymax: 0.0,
            old_need_sneak_node: true,
            old_node_below: far,
            old_node_below_was_air: true,
        }
    }
}

fn scaled(m: Movement) -> Movement {
    Movement {
        acceleration_default: m.acceleration_default * BS,
        acceleration_air: m.acceleration_air * BS,
        acceleration_fast: m.acceleration_fast * BS,
        speed_walk: m.speed_walk * BS,
        speed_crouch: m.speed_crouch * BS,
        speed_fast: m.speed_fast * BS,
        speed_climb: m.speed_climb * BS,
        speed_jump: m.speed_jump * BS,
        liquid_fluidity: m.liquid_fluidity * BS,
        liquid_fluidity_smooth: m.liquid_fluidity_smooth * BS,
        liquid_sink: m.liquid_sink * BS,
        gravity: m.gravity * BS,
    }
}

/// Box around all collision boxes of a node, relative to its centre. Connected sides
/// are not considered.
fn node_bounds(n: MapNode, defs: &NodeDefs) -> Aabb {
    let mut list = Vec::new();
    boxes::collision_boxes(n, defs.get(n.content), 0, &mut list);
    let mut it = list.into_iter();
    let mut bounds = it.next().unwrap_or_default();
    it.for_each(|b| include_box(&mut bounds, b));
    bounds
}

fn def_at<'a>(world: &World<'a>, p: I16Vec3) -> Option<&'a NodeDef> {
    Some(world.defs.get(world.map.try_node(p)?.content))
}

fn def_or_ignore<'a>(world: &World<'a>, p: I16Vec3) -> &'a NodeDef {
    world.defs.get(world.map.node(p).content)
}

fn is_walkable(world: &World, p: I16Vec3) -> Option<bool> {
    def_at(world, p).map(|d| d.walkable)
}

impl Player {
    pub fn position(&self) -> Vec3 {
        self.position
    }

    /// Teleport. Forgets the node the player sneaks on.
    pub fn set_position(&mut self, p: Vec3) {
        self.position = p;
        self.sneak_node_exists = false;
    }

    pub fn add_position(&mut self, d: Vec3) {
        self.set_position(self.position + d);
    }

    /// Push the player; takes effect in the next step.
    pub fn add_velocity(&mut self, v: Vec3) {
        self.added_velocity += v;
    }

    /// Set the server's movement constants, given in nodes as they arrive.
    pub fn set_movement(&mut self, m: Movement) {
        self.movement = scaled(m);
    }

    /// The game loop must hold the jump key while this is true.
    pub fn autojump(&self) -> bool {
        self.autojump
    }

    pub fn is_sneaking_on_node(&self) -> bool {
        self.sneak_node_exists
    }

    pub fn eye_offset(&self) -> Vec3 {
        Vec3::new(0.0, BS * self.eye_height, 0.0)
    }

    /// Eye position without camera effects.
    pub fn eye_position(&self) -> Vec3 {
        self.position + self.eye_offset()
    }

    /// Whether the player is dead, given whether their object is immortal.
    pub fn is_dead(&self, immortal: bool) -> bool {
        !immortal && self.hp == 0
    }

    pub fn standing_node(&self) -> I16Vec3 {
        if self.sneak_node_exists { self.sneak_node } else { self.standing_node }
    }

    /// Node whose footstep sound applies.
    pub fn footstep_node(&self) -> I16Vec3 {
        let feet = self.position + Vec3::new(0.0, self.collision_box.min.y, 0.0);
        let down = |d: f32| float_to_int(feet - Vec3::new(0.0, d, 0.0), BS);
        if self.in_liquid_stable {
            float_to_int(feet, BS)
        } else if self.touching_ground {
            // Low enough to find a 1/16 high box instead of the node below it.
            down(BS * 0.05)
        } else {
            // Landing needs more, and gives water sounds when swimming in one node.
            down(BS * 0.5)
        }
    }

    /// Node whose light falls on the player's hand.
    pub fn light_node(&self) -> I16Vec3 {
        float_to_int(self.position + Vec3::new(0.0, BS * 1.5, 0.0), BS)
    }

    /// What the server's gravity and this player's override make of falling, in nodes per
    /// second squared. Particles of a dug node fall with it.
    pub fn fall_acceleration(&self) -> f32 {
        self.movement.gravity * self.physics.gravity / BS
    }

    /// Advance by a frame: control, gravity, movement, fall damage.
    pub fn step(&mut self, ctx: &PlayerContext, dtime: f32) -> Vec<PlayerEvent> {
        let mut events = Vec::new();
        let mut collisions = Vec::new();

        // Small steps: at most 10 ms, and about a tenth of a node of movement.
        let speed = length(self.speed);
        let mut dtime_max = 1.0;
        if speed as f64 > 0.001 {
            dtime_max = 1.0 / speed;
        }
        if dtime_max as f64 > 0.01 {
            dtime_max = 0.01;
        }
        let dtime = dtime.min(DTIME_LIMIT);
        // At the highest speed the collision code allows this is under 22 000; the cap
        // only guards against infinite values from the server.
        let steps = (dtime / dtime_max).ceil().min(25_000.0) as u32;
        let part = dtime / steps as f32;
        // Gravity goes by what the player held on to at the start of the frame, even if
        // they let go or grab a ladder in between.
        let was_climbing = self.is_climbing;
        for _ in 0..steps {
            self.apply_control(ctx, part, &mut events);
            self.apply_forces(ctx, was_climbing, part);
            self.move_step(ctx, part, &mut collisions, &mut events);
        }

        self.fall_damage(ctx, &collisions, &mut events);
        events
    }

    /// Gravity, sinking and the drag of nodes the player is in.
    fn apply_forces(&mut self, ctx: &PlayerContext, is_climbing: bool, dtime: f32) {
        self.gravity = 0.0;
        if ctx.free_move() {
            return;
        }
        // The factor two is arbitrary, but every client and server has it.
        if !is_climbing && !self.in_liquid {
            self.gravity = 2.0 * self.movement.gravity * self.physics.gravity;
        }
        if !is_climbing
            && self.in_liquid
            && !self.swimming_vertical
            && !self.swimming_pitch
        {
            self.gravity = 2.0 * self.movement.liquid_sink * self.physics.liquid_sink;
        }
        if self.move_resistance > 0 {
            const RESISTANCE_FACTOR: f32 = 0.3;
            let fluidity =
                (self.movement.liquid_fluidity * self.physics.liquid_fluidity.max(1.0)).max(0.001);
            let smooth =
                (self.movement.liquid_fluidity_smooth * self.physics.liquid_fluidity_smooth).max(0.0);
            let in_liquid = self.in_liquid_stable || self.in_liquid;
            let wanted = -self.speed / if in_liquid { fluidity } else { BS };
            let mut dl = length(wanted);
            if in_liquid {
                dl = dl.min(smooth);
            }
            dl *= (self.move_resistance as f32 * RESISTANCE_FACTOR) + (1.0 - RESISTANCE_FACTOR);
            self.speed += normalized(wanted) * (dl * dtime * 100.0);
        }
    }

    fn fall_damage(
        &mut self,
        ctx: &PlayerContext,
        collisions: &[Collision],
        events: &mut Vec<PlayerEvent>,
    ) {
        let group = |name: &str| {
            ctx.object.and_then(|o| o.armor_groups.get(name).copied()).unwrap_or(0)
        };
        let factor = |percent: i32| 1.0 + percent as f32 / 100.0;
        let immortal = group("immortal") != 0;
        let player_factor = factor(group("fall_damage_add_percent"));

        for c in collisions {
            // Only falling counts; otherwise running into a wall in fast mode would kill.
            let diff = c.new_speed.y - c.old_speed.y;
            if diff < 0.0 || c.old_speed.y >= 0.0 {
                continue;
            }
            const TOLERANCE: f32 = BS * 14.0;
            let pre_factor = match c.obstacle {
                Obstacle::Node(p) => {
                    let def = def_or_ignore(&ctx.world, p);
                    factor(def.group("fall_damage_add_percent")) * player_factor
                }
                Obstacle::Object(_) => 1.0,
            };
            let speed = pre_factor * length(Vec3::new(0.0, diff, 0.0));
            if speed > TOLERANCE && !immortal && pre_factor > 0.0 {
                let damage = ((speed - TOLERANCE) / BS) as f64 + 0.5;
                let damage = damage.min(u16::MAX as f64) as u16;
                if damage != 0 {
                    self.hp = self.hp.saturating_sub(damage);
                    events.push(PlayerEvent::FallDamage(damage));
                }
            }
        }
    }

    fn apply_control(&mut self, ctx: &PlayerContext, dtime: f32, events: &mut Vec<PlayerEvent>) {
        self.swimming_vertical = false;
        self.swimming_pitch = false;
        self.pitch = self.control.pitch;
        self.yaw = self.control.yaw;

        if ctx.attached_at().is_some() {
            self.speed = Vec3::ZERO;
            return;
        }

        let c = self.control;
        let (set, phys, mv) = (ctx.settings, self.physics, self.movement);
        let free_move = ctx.free_move();
        let fast_move = ctx.privileges.fast && set.fast_move;
        let pitch_move = (free_move || self.in_liquid) && set.pitch_move;
        // With aux1 as the descend key it cannot also mean "fast".
        let fast_climb = fast_move && c.aux1 && !set.aux1_descends;
        let any_liquid = self.in_liquid || self.in_liquid_stable;

        let speed_walk = mv.speed_walk * phys.speed_walk;
        let speed_fast = mv.speed_fast * phys.speed_fast;
        let speed_climb = mv.speed_climb * phys.speed_climb;

        let mut superspeed = set.always_fly_fast && free_move && fast_move;
        // Relative to the view until `accelerate` rotates it.
        let mut speed_v = 0.0;

        if set.aux1_descends {
            if free_move && fast_move {
                superspeed = true;
            }
            if c.aux1 {
                if free_move {
                    speed_v = if fast_move { -speed_fast } else { -speed_walk };
                } else if any_liquid && !self.disable_descend {
                    speed_v = -speed_walk;
                    self.swimming_vertical = true;
                } else if self.is_climbing && !self.disable_descend {
                    speed_v = -speed_climb;
                } else if fast_move {
                    superspeed = true;
                }
            }
        } else {
            if c.aux1 && !self.is_climbing && fast_move {
                superspeed = true;
            }
            if c.sneak && !c.jump {
                if free_move {
                    let fast = fast_move && (c.aux1 || set.always_fly_fast);
                    speed_v = if fast { -speed_fast } else { -speed_walk };
                } else if any_liquid && !self.disable_descend {
                    speed_v = if fast_climb { -speed_fast } else { -speed_walk };
                    self.swimming_vertical = true;
                } else if self.is_climbing && !self.disable_descend {
                    speed_v = if fast_climb { -speed_fast } else { -speed_climb };
                }
            }
        }

        let direction = Vec3::new(c.movement_direction.sin(), 0.0, c.movement_direction.cos());

        if self.autojump {
            self.autojump_time -= dtime;
            if self.autojump_time <= 0.0 {
                self.autojump = false;
            }
        }

        if c.jump {
            if free_move {
                if !c.sneak {
                    let fast =
                        fast_move && (set.aux1_descends || set.always_fly_fast || c.aux1);
                    speed_v = if fast { speed_fast } else { speed_walk };
                }
            } else if self.can_jump {
                if self.speed.y >= -0.5 * BS {
                    self.speed.y = mv.speed_jump * phys.jump;
                    events.push(PlayerEvent::Jumped);
                }
            } else if self.in_liquid && !self.disable_jump && !c.sneak {
                speed_v = if fast_climb { speed_fast } else { speed_walk };
                self.swimming_vertical = true;
            } else if self.is_climbing && !self.disable_jump && !c.sneak {
                speed_v = if fast_climb { speed_fast } else { speed_climb };
            }
        }

        let fast_vertical = (self.is_climbing || any_liquid) && fast_climb;
        let mut speed_h = normalized(direction);
        if superspeed || fast_vertical {
            speed_h *= speed_fast;
        } else if c.sneak && !free_move && !any_liquid {
            speed_h = speed_h * mv.speed_crouch * phys.speed_crouch;
        } else {
            speed_h *= speed_walk;
        }
        speed_h *= c.movement_speed;

        let accel_fast = mv.acceleration_fast * phys.acceleration_fast * BS * dtime;
        let (inc_h, inc_v);
        if (!self.touching_ground && !free_move && !self.is_climbing && !self.in_liquid)
            || (!free_move && self.can_jump && c.jump)
        {
            // Jumping and falling: no vertical control.
            inc_v = 0.0;
            inc_h = if superspeed || (fast_move && c.aux1) {
                accel_fast
            } else {
                mv.acceleration_air * phys.acceleration_air * BS * dtime
            };
        } else if superspeed || fast_vertical {
            (inc_h, inc_v) = (accel_fast, accel_fast);
        } else {
            inc_h = mv.acceleration_default * phys.acceleration_default * BS * dtime;
            inc_v = inc_h;
        }

        let slip = if free_move || any_liquid {
            1.0
        } else {
            self.slip_factor(&ctx.world, speed_h == Vec3::ZERO)
        };

        let wanted = speed_h + Vec3::new(0.0, speed_v, 0.0);
        // Do not sink while swimming towards where the player looks.
        if pitch_move && self.in_liquid && length(wanted) > 0.01 {
            self.swimming_pitch = true;
        }
        self.accelerate(
            wanted * phys.speed,
            inc_h * phys.speed * slip,
            inc_v * phys.speed,
            pitch_move,
        );
    }

    fn slip_factor(&self, world: &World, stopping: bool) -> f32 {
        let def = def_or_ignore(world, self.standing_node());
        let slippery = if def.walkable { def.group("slippery") } else { 0 };
        if slippery < 1 {
            return 1.0;
        }
        let slippery = if stopping { slippery.saturating_mul(2) } else { slippery };
        (1.0 / slippery.saturating_add(1) as f32).clamp(0.001, 1.0)
    }

    /// Change speed towards `target`, which is relative to the view direction.
    fn accelerate(&mut self, target: Vec3, max_h: f32, max_v: f32, use_pitch: bool) {
        let (yaw, pitch) = (self.yaw as f64, self.pitch as f64);
        let mut flat = rotate_xz(self.speed, -yaw);
        if use_pitch {
            flat = rotate_yz(flat, -pitch);
        }
        let wanted = target - flat;
        let mut d = Vec3::ZERO;
        if max_h > 0.0 {
            let h = Vec3::new(wanted.x, 0.0, wanted.z);
            d = if length(h) > max_h { normalized(h) * max_h } else { h };
        }
        if max_v > 0.0 {
            d.y += if wanted.y > max_v {
                max_v
            } else if wanted.y < -max_v {
                -max_v
            } else {
                wanted.y
            };
        }
        if use_pitch {
            d = rotate_yz(d, pitch);
        }
        self.speed += rotate_xz(d, yaw);
    }

    /// Find out whether the player is in liquid or on a climbable node.
    fn update_surroundings(&mut self, world: &World, position: Vec3, free_move: bool) {
        let at = |dy: f32| def_at(world, float_to_int(position + Vec3::new(0.0, dy, 0.0), BS));

        // Leaving a liquid happens higher up than entering it.
        match at(if self.in_liquid { BS * 0.1 } else { BS * 0.5 }) {
            Some(def) => {
                self.in_liquid = def.liquid_move_physics;
                self.move_resistance = def.move_resistance;
            }
            None => self.in_liquid = false,
        }
        self.in_liquid_stable = at(0.0).is_some_and(|d| d.liquid_move_physics);
        self.is_climbing = match (at(0.5 * BS), at(-0.2 * BS)) {
            (Some(a), Some(b)) => (a.climbable || b.climbable) && !free_move,
            _ => false,
        };
    }

    fn move_step(
        &mut self,
        ctx: &PlayerContext,
        dtime: f32,
        collisions: &mut Vec<Collision>,
        events: &mut Vec<PlayerEvent>,
    ) {
        if collisions.is_empty() {
            self.standing_node = float_to_int(self.position, BS);
        }
        if !self.physics.new_move {
            self.old_move(ctx, dtime, collisions, events);
            return;
        }
        if self.move_without_collision(ctx, dtime) {
            return;
        }
        let world = &ctx.world;
        let free_move = ctx.free_move();
        let mut position = self.position;

        self.speed += self.added_velocity;
        self.added_velocity = Vec3::ZERO;
        self.update_surroundings(world, position, free_move);

        let step_height = match ctx.object {
            None => 0.0,
            Some(o) if self.touching_ground => o.step_height,
            Some(_) => 0.2 * BS,
        };
        let (initial_position, initial_speed) = (position, self.speed);
        let mover =
            ctx.mover(self.collision_box, step_height, Vec3::new(0.0, -self.gravity, 0.0));
        let result = move_simple(world, &mover, dtime, &mut position, &mut self.speed);

        let could_sneak = self.control.sneak
            && !free_move
            && !self.in_liquid
            && !self.is_climbing
            && self.physics.sneak;

        if !free_move {
            self.note_collisions(&result, position, could_sneak, collisions);
        }

        let was_touching_ground = self.touching_ground;
        self.touching_ground = result.touching_ground;
        let mut sneak_can_jump = false;

        // How far the centre may leave the node: just under half the player's width.
        let mut sneak_max = (self.collision_box.max - self.collision_box.min) * 0.49;
        if self.sneak_ladder_detected {
            sneak_max = Vec3::new(0.4 * BS, 0.0, 0.4 * BS);
        }

        if could_sneak && self.sneak_node_exists {
            sneak_can_jump =
                self.hold_on_sneak_node(ctx, dtime, sneak_max, &mut position, collisions);
        }

        let sneak_node_exists =
            could_sneak && self.update_sneak_node(world, position, sneak_max);
        self.position = position;
        self.sneak_node_exists = sneak_node_exists;

        if !result.standing_on_object && !was_touching_ground && self.touching_ground {
            events.push(PlayerEvent::RegainedGround);
            self.camera_impact = -self.speed.y;
        }

        let below = def_or_ignore(world, self.standing_node);
        let above = def_or_ignore(world, self.standing_node.saturating_add(UP));
        let bouncy = self.bouncy_of_hit(world, &result);

        self.disable_jump = below.group("disable_jump") != 0 || above.group("disable_jump") != 0;
        self.disable_descend =
            below.group("disable_descend") != 0 || above.group("disable_descend") != 0;
        self.can_jump = ((self.touching_ground && !self.is_climbing)
            || sneak_can_jump
            || bouncy != 0)
            && !self.disable_jump;

        let jump_speed = self.bounce_control(bouncy);
        // Without this the player slides on the ground when jumping is turned off.
        self.can_jump = self.can_jump && jump_speed != 0.0;

        self.handle_autojump(ctx, dtime, &result, initial_position, initial_speed);
    }

    /// Movement while attached or in noclip flight. Returns false when neither applies.
    fn move_without_collision(&mut self, ctx: &PlayerContext, dtime: f32) -> bool {
        if let Some(p) = ctx.attached_at() {
            self.set_position(p);
        } else if ctx.privileges.noclip && ctx.settings.noclip && ctx.free_move() {
            self.set_position(self.position + self.speed * dtime);
            self.touching_ground = false;
        } else {
            return false;
        }
        self.added_velocity = Vec3::ZERO;
        true
    }

    /// Record collisions and pick the nearest node hit from above as the standing node.
    fn note_collisions(
        &mut self,
        result: &MoveResult,
        position: Vec3,
        could_sneak: bool,
        collisions: &mut Vec<Collision>,
    ) {
        let distance = |p: I16Vec3| length_sq(int_to_float(p, BS) - position);
        let mut nearest = distance(self.standing_node);
        let mut is_first = collisions.is_empty();
        for c in &result.collisions {
            collisions.push(*c);
            let Obstacle::Node(p) = c.obstacle else { continue };
            if c.axis != Some(Axis::Y) || (could_sneak && self.sneak_node_exists) {
                continue;
            }
            let d = distance(p);
            if is_first || d < nearest {
                self.standing_node = p;
                nearest = d;
                is_first = false;
            }
        }
    }

    /// Keep a sneaking player on their node. Returns whether they may jump from it.
    fn hold_on_sneak_node(
        &mut self,
        ctx: &PlayerContext,
        dtime: f32,
        sneak_max: Vec3,
        position: &mut Vec3,
        collisions: &mut Vec<Collision>,
    ) -> bool {
        const STEP_HEIGHT: f32 = 0.6 * BS;
        let node = int_to_float(self.sneak_node, BS);
        let min = node + self.sneak_node_top.min;
        let max = node + self.sneak_node_top.max;
        let (old_pos, old_speed) = (*position, self.speed);
        let y_diff = max.y - position.y;
        self.standing_node = self.sneak_node;

        if y_diff < STEP_HEIGHT {
            position.x = rangelim(position.x, min.x - sneak_max.x, max.x + sneak_max.x);
            position.z = rangelim(position.z, min.z - sneak_max.z, max.z + sneak_max.z);
            if position.x != old_pos.x {
                self.speed.x = 0.0;
            }
            if position.z != old_pos.z {
                self.speed.z = 0.0;
            }
        }

        if y_diff > 0.0 && self.speed.y <= 0.0 {
            // Lift the player onto the node when falling, or when climbing a ledge.
            let mut check = *position;
            check.y += y_diff * dtime * 22.0 + BS * 0.01;
            // Until the player's object exists, the reference finds the player in their
            // own way here.
            let is_free = |o: PlayerObject| {
                !intersects(&ctx.world, &self.collision_box, check, Some(o.id), true)
            };
            if y_diff < STEP_HEIGHT
                || (self.physics.sneak_glitch && ctx.object.is_some_and(is_free))
            {
                position.y = check.y.min(max.y);
                self.speed.y = 0.0;
            }
        }

        if self.speed.y - old_speed.y > BS {
            // Being caught by the node counts as a landing.
            collisions.push(Collision {
                obstacle: Obstacle::Node(self.sneak_node),
                axis: None,
                new_pos: Vec3::ZERO,
                old_speed,
                new_speed: self.speed,
            });
        }
        (self.touching_ground && self.speed.y == 0.0) || self.sneak_ladder_detected
    }

    /// Choose the node to sneak on. Returns whether there is one.
    fn update_sneak_node(&mut self, world: &World, position: Vec3, sneak_max: Vec3) -> bool {
        // More than half a node is needed for sneak ladders; the rest must stay small
        // to not slip through thin walls.
        const ALLOWED_RANGE: f32 = (0.5 + 0.05) * BS;
        const CENTER_FIRST: [[i16; 2]; 9] =
            [[0, 0], [1, 0], [-1, 0], [0, 1], [0, -1], [1, 1], [-1, 1], [1, -1], [-1, -1]];

        let mut y_mod = 0.02 * BS;
        if self.sneak_node_exists {
            y_mod = self.sneak_node_top.max.y - y_mod;
        }
        let current = float_to_int(position - Vec3::new(0.0, y_mod, 0.0), BS);
        if self.sneak_node_exists
            && current == self.sneak_node
            && is_walkable(world, current) == Some(true)
        {
            return true;
        }

        self.sneak_ladder_detected = false;
        let mut found = None;
        let mut min_distance_sq = f32::INFINITY;
        for [dx, dz] in CENTER_FIRST {
            let p = current.saturating_add(I16Vec3::new(dx, 0, dz));
            let Some(n) = world.map.try_node(p) else { continue };
            if !world.defs.get(n.content).walkable {
                continue;
            }
            let bounds = node_bounds(n, world.defs);
            let pf = int_to_float(p, BS) + (bounds.min + bounds.max) / 2.0;
            let (dx, dz) = (position.x - pf.x, position.z - pf.z);
            let distance_sq = dx * dx + dz * dz;
            if distance_sq > min_distance_sq
                || dx.abs() > ALLOWED_RANGE + sneak_max.x
                || dz.abs() > ALLOWED_RANGE + sneak_max.z
            {
                continue;
            }
            // The player must fit above it. The glitchy variant checks one node only.
            let height = if self.physics.sneak_glitch {
                1
            } else {
                ((self.collision_box.max.y - self.collision_box.min.y) / BS).ceil() as u16 as i32
            };
            let free = (1..=height).all(|y| {
                let y = (p.y as i32 + y).min(i16::MAX as i32) as i16;
                is_walkable(world, I16Vec3::new(p.x, y, p.z)) == Some(false)
            });
            if free {
                min_distance_sq = distance_sq;
                found = Some(p);
            }
        }
        let Some(p) = found else { return false };
        self.sneak_node = p;
        self.sneak_node_top = node_bounds(world.map.node(p), world.defs);

        if self.physics.sneak_glitch {
            // A solid node two above with space over it makes a ladder.
            let at = |y| is_walkable(world, p.saturating_add(I16Vec3::new(0, y, 0)));
            self.sneak_ladder_detected = at(2) == Some(true) && at(3) == Some(false);
        }
        true
    }

    /// Bounciness of the node hit vertically in this step, if the player moves up.
    fn bouncy_of_hit(&self, world: &World, result: &MoveResult) -> i32 {
        if self.speed.y <= 0.0 {
            return 0;
        }
        result
            .collisions
            .iter()
            .filter(|c| c.axis == Some(Axis::Y))
            .map(|c| def_or_ignore(world, c.node_or_origin()).group("bouncy"))
            .find(|b| *b != 0)
            .unwrap_or(0)
    }

    /// Jump and sneak keys while bouncing. Returns the jump speed in effect.
    fn bounce_control(&mut self, bouncy: i32) -> f32 {
        let mut jump_speed = self.movement.speed_jump * self.physics.jump;
        if self.can_jump && (self.control.jump || self.control.sneak) && bouncy > 0 {
            jump_speed = if self.control.jump {
                // Less boost the faster the player already is.
                jump_speed / (1.0 + (self.speed.y * 2.8 / jump_speed))
            } else {
                -self.speed.y / 3.0
            };
            self.speed.y += jump_speed;
            self.can_jump = false;
        } else if self.speed.y > jump_speed && bouncy < 0 {
            // Negative bounciness cannot be combined with jumping.
            self.can_jump = false;
        }
        jump_speed
    }

    /// Start a jump when running against something that a jump would clear.
    fn handle_autojump(
        &mut self,
        ctx: &PlayerContext,
        dtime: f32,
        result: &MoveResult,
        initial_position: Vec3,
        initial_speed: Vec3,
    ) {
        if !ctx.settings.autojump
            || self.autojump
            || !self.can_jump
            || self.control.jump
            || self.control.sneak
            || !self.control.is_moving()
            || !result.collisions.iter().any(|c| c.is_node() && c.axis != Some(Axis::Y))
        {
            return;
        }
        let world = &ctx.world;

        // Room above the head.
        let top = self.position + self.collision_box.max * 0.99;
        let mut low = self.position + self.collision_box.min * 0.99;
        low.y = top.y;
        let low = float_to_int(low, BS).saturating_add(UP);
        let high = float_to_int(top, BS).saturating_add(UP);
        for z in low.z..=high.z {
            for x in low.x..=high.x {
                let Some(n) = world.map.try_node(I16Vec3::new(x, high.y, z)) else { break };
                if n.content == CONTENT_IGNORE || world.defs.get(n.content).walkable {
                    return;
                }
            }
        }

        // Try the same step again from the peak of a jump.
        let jump_speed = self.movement.speed_jump * self.physics.jump;
        let peak = jump_speed / self.gravity;
        let height = (jump_speed - 0.5 * self.gravity * peak) * peak;
        let mut jump_pos = initial_position + Vec3::new(0.0, height, 0.0);
        let mut speed = initial_speed;
        let mover = ctx.mover(self.collision_box, 0.0, Vec3::ZERO);
        move_simple(world, &mover, dtime, &mut jump_pos, &mut speed);

        let flat_sq = |d: Vec3| length_sq(Vec3::new(d.x, 0.0, d.z));
        let run = flat_sq(self.position - initial_position);
        if flat_sq(jump_pos - initial_position) > run * 1.01 {
            self.autojump = true;
            self.autojump_time = 0.1;
        }
    }

    /// Movement as in old versions, used when the server turns `new_move` off.
    fn old_move(
        &mut self,
        ctx: &PlayerContext,
        dtime: f32,
        collisions: &mut Vec<Collision>,
        events: &mut Vec<PlayerEvent>,
    ) {
        if self.move_without_collision(ctx, dtime) {
            return;
        }
        let world = &ctx.world;
        let flying = ctx.free_move();
        let mut position = self.position;

        self.speed += self.added_velocity;
        self.added_velocity = Vec3::ZERO;
        // Not how acceleration works, but how it was.
        self.speed.y -= self.gravity * dtime;

        // Climbing is possible while flying here: only noclip flight turned it off.
        self.update_surroundings(world, position, false);

        const SNEAK_MAX: f32 = BS * 0.4;
        if self.control.sneak
            && self.sneak_node_exists
            && !flying
            && !self.in_liquid
            && self.physics.sneak
        {
            const MAX_D: f32 = 0.5 * BS + SNEAK_MAX;
            let node = int_to_float(self.sneak_node, BS);
            position.x = rangelim(position.x, node.x - MAX_D, node.x + MAX_D);
            position.z = rangelim(position.z, node.z - MAX_D, node.z + MAX_D);
            if !self.is_climbing {
                let new_y = (node.y - 0.5 * BS) + self.old_sneak_node_ymax;
                if position.y < new_y {
                    position.y = new_y;
                }
                if self.speed.y < 0.0 {
                    self.speed.y = 0.0;
                }
            }
        }

        let step_height = if self.touching_ground { BS * 0.6 } else { BS * 0.2 };
        let (initial_position, initial_speed) = (position, self.speed);
        let mover = ctx.mover(self.collision_box, step_height, Vec3::ZERO);
        let result = move_simple(world, &mover, dtime, &mut position, &mut self.speed);

        // Based on the position before this step, as in the original.
        self.standing_node = if self.touching_ground {
            float_to_int(self.position - Vec3::new(0.0, 0.1 * BS, 0.0), BS)
        } else {
            float_to_int(self.position, BS)
        };

        let was_touching_ground = self.touching_ground;
        self.touching_ground = result.touching_ground;

        self.old_update_sneak_node(world, position, SNEAK_MAX);
        self.position = position;

        if !flying {
            collisions.extend_from_slice(&result.collisions);
        }
        if !result.standing_on_object && !was_touching_ground && self.touching_ground {
            events.push(PlayerEvent::RegainedGround);
            self.camera_impact = -self.speed.y;
        }

        self.old_node_below = float_to_int(position - Vec3::new(0.0, BS / 2.0, 0.0), BS);
        self.old_node_below_was_air = is_air(world, self.old_node_below);

        let below = def_or_ignore(world, self.standing_node());
        let bouncy = self.bouncy_of_hit(world, &result);
        self.disable_jump = below.group("disable_jump") != 0;
        self.can_jump = (self.touching_ground || bouncy != 0) && !self.disable_jump;
        self.disable_descend = below.group("disable_descend") != 0;
        self.bounce_control(bouncy);

        self.handle_autojump(ctx, dtime, &result, initial_position, initial_speed);
    }

    fn old_update_sneak_node(&mut self, world: &World, position: Vec3, sneak_max: f32) {
        let mut y_mod = 0.05 * BS;
        if self.old_sneak_node_ymax > 0.0 {
            y_mod = self.old_sneak_node_ymax - y_mod;
        }
        let current = float_to_int(position - Vec3::new(0.0, y_mod, 0.0), BS);
        if self.sneak_node_exists
            && is_air(world, self.old_node_below)
            && !self.old_node_below_was_air
        {
            // The node was dug away under the player: let them fall.
            self.old_need_sneak_node = false;
            self.sneak_node_exists = false;
        } else if !is_air(world, current) {
            self.old_need_sneak_node = true;
        }
        if !self.old_need_sneak_node || !self.physics.sneak {
            return;
        }

        self.old_sneak_node_ymax = 0.0;
        const FAR: f32 = 100000.0 * BS;
        let mut min_distance = FAR;
        let mut new_node = self.sneak_node;
        for dx in -1..=1 {
            for dz in -1..=1 {
                let p = current.saturating_add(I16Vec3::new(dx, 0, dz));
                let pf = int_to_float(p, BS);
                let (x, z) = (position.x - pf.x, position.z - pf.z);
                let distance = (x * x + z * z).sqrt();
                if distance > min_distance
                    || x.abs().max(z.abs()) > 0.5 * BS + sneak_max + 0.1 * BS
                {
                    continue;
                }
                let at = |y| is_walkable(world, p.saturating_add(I16Vec3::new(0, y, 0)));
                if at(0) != Some(true)
                    || at(1) != Some(false)
                    || (!self.physics.sneak_glitch && at(2) != Some(false))
                {
                    continue;
                }
                min_distance = distance;
                new_node = p;
            }
        }
        self.sneak_node = new_node;
        self.sneak_node_exists = min_distance < FAR * 0.9;
        if self.sneak_node_exists {
            let n = world.map.node(self.sneak_node);
            let mut list = Vec::new();
            boxes::collision_boxes(n, world.defs.get(n.content), 0, &mut list);
            self.old_sneak_node_ymax = list.iter().fold(0.0, |m, b| b.max.y.max(m));
            // The collision box may hang in the air while sneaking.
            if self.control.sneak {
                self.touching_ground = true;
            }
        }
    }
}

fn is_air(world: &World, p: I16Vec3) -> bool {
    def_or_ignore(world, p).name == "air"
}

/// The hurt effects of the camera and screen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HurtEffect {
    tilt_timer: f32,
    tilt_strength: f32,
    flash: f32,
}

impl HurtEffect {
    /// Start the effect for damage taken. Does nothing at death.
    pub fn hurt(&mut self, damage: u16, hp: u16, hp_max: u16) {
        if hp == 0 {
            return;
        }
        let ratio = damage as f32 / hp_max.max(1) as f32;
        self.flash = (self.flash + 95.0 + 64.0 * ratio).min(127.0);
        self.tilt_timer = 1.5;
        self.tilt_strength = (ratio * 5.0).clamp(1.0, 4.0);
    }

    pub fn step(&mut self, dtime: f32) {
        if self.flash > 0.0 {
            self.flash -= 384.0 * dtime;
        }
        if self.tilt_timer > 0.0 {
            self.tilt_timer -= dtime * 6.0;
            if self.tilt_timer < 0.0 {
                self.tilt_strength = 0.0;
            }
        }
    }

    /// Alpha 0..=127 of the red (180, 0, 0) overlay.
    pub fn flash_alpha(&self) -> u8 {
        self.flash.max(0.0) as u8
    }

    /// Roll of the camera in degrees; it also sinks by as many BS units.
    pub fn camera_tilt(&self) -> f32 {
        ((self.tilt_timer - 0.75).abs() - 0.75).abs() * self.tilt_strength
    }
}

/// Player state for one position packet. Lengths are in BS space, angles in degrees;
/// the wire format multiplies them by 100.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionReport {
    pub position: Vec3,
    pub speed: Vec3,
    pub pitch: f32,
    pub yaw: f32,
    pub key_bits: u32,
    /// Vertical field of view in radians times 80.
    pub fov: u8,
    /// View range in blocks, rounded up.
    pub wanted_range: u8,
    pub camera_inverted: bool,
    pub movement_speed: f32,
    pub movement_direction: f32,
}

/// Decides when a position packet is worth sending.
#[derive(Clone, Debug, Default)]
pub struct PositionReporter {
    last: Option<PositionReport>,
    repeats: u8,
}

impl PositionReporter {
    /// Call at the send interval the server recommends, unless the player is dead.
    ///
    /// `fov` is in radians and `view_range` in nodes. Unchanged reports are repeated
    /// a few times, since position packets may get lost.
    pub fn report(
        &mut self,
        player: &Player,
        fov: f32,
        view_range: f32,
        camera_inverted: bool,
    ) -> Option<PositionReport> {
        let report = PositionReport {
            position: player.position,
            speed: player.speed,
            pitch: player.pitch,
            yaw: player.yaw,
            key_bits: player.control.key_bits(),
            fov: (fov * 80.0).min(255.0) as u8,
            wanted_range: (view_range * (1.0 / 16.0)).ceil().min(255.0) as u8,
            camera_inverted,
            movement_speed: player.control.movement_speed,
            movement_direction: player.control.movement_direction,
        };
        if self.last == Some(report) {
            self.repeats = self.repeats.saturating_add(1);
            if self.repeats >= 5 {
                return None;
            }
        } else {
            self.repeats = 0;
        }
        self.last = Some(report);
        Some(report)
    }
}

/// Convenience for callers that only have a map: whether a block around the player is
/// loaded, so that movement means anything.
pub fn is_loaded_at(map: &Map, position: Vec3) -> bool {
    map.try_node(float_to_int(position, BS)).is_some()
}
