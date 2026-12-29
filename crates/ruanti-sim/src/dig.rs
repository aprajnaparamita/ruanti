//! Digging, punching and placing: how long it takes, what to tell the server, and what
//! to change ahead of its answer.

use crate::boxes::{self, FACEDIR_DIRS, is_facedir, is_fourdir, is_wallmounted};
use crate::feedback::Swing;
use crate::inventory::{self, leading_int, meta_text};
use crate::map::Map;
use crate::math::node_at;
use crate::player::Player;
use crate::raycast::same_target;
use glam::{I16Vec3, IVec3, Vec3};
use ruanti_types::{
    BS, DrawType, Groups, ItemDef, ItemDefs, ItemStack, MapNode, NodeDef, NodeDefs, ParamType2,
    PointedThing, SoundSpec, ToolCapabilities,
};

/// Crack steps when the crack texture is missing; otherwise its height over its width.
pub const DEFAULT_CRACK_LENGTH: u16 = 5;
const OBJECT_HIT_DELAY: f32 = 0.2;
/// Dig time of nodes that cannot be dug.
const NEVER: f32 = 10_000_000.0;

fn group(groups: &Groups, name: &str) -> i32 {
    groups.get(name).copied().unwrap_or(0)
}

// ---- tools ----

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DigParams {
    pub diggable: bool,
    pub time: f32,
    pub wear: u32,
    /// The group that decided, for the default dig sound.
    pub main_group: String,
}

/// Wear added by one use, spread so that a tool lasts exactly `uses` uses.
pub fn wear_per_use(uses: u32, wear: u16) -> u32 {
    const FULL: u32 = 65536;
    if uses == 0 {
        return 0;
    }
    let normal = FULL / uses;
    // Sixteen bit arithmetic with overflow, as on the server.
    let oversized = (FULL % uses) as u16;
    let mut extra = 0;
    if oversized > 0 {
        let extra_at = (uses as u16).wrapping_sub(oversized).wrapping_mul(normal as u16);
        extra = (wear >= extra_at) as u32;
    }
    normal + extra
}

pub fn dig_params(groups: &Groups, tool: &ToolCapabilities, wear: u16) -> DigParams {
    if !tool.group_caps.contains_key("dig_immediate") {
        let time = match group(groups, "dig_immediate") {
            2 => Some(0.5),
            3 => Some(0.0),
            _ => None,
        };
        if let Some(time) = time {
            return DigParams { diggable: true, time, wear: 0, main_group: "dig_immediate".into() };
        }
    }
    let level = group(groups, "level");
    let mut best = DigParams::default();
    for (name, cap) in &tool.group_caps {
        let above = cap.maxlevel.saturating_sub(level);
        if above < 0 {
            continue;
        }
        let rating = group(groups, name);
        let Some((_, time)) = cap.times.iter().find(|(r, _)| *r == rating) else { continue };
        let time = if above > 1 { time / above as f32 } else { *time };
        if !best.diggable || time < best.time {
            let uses = (cap.uses as f64 * 3f64.powi(above)).min(65535.0) as u32;
            best = DigParams {
                diggable: true,
                time,
                wear: wear_per_use(uses, wear),
                main_group: name.clone(),
            };
        }
    }
    best
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HitParams {
    pub hp: i32,
    pub wear: u32,
}

pub fn hit_params(
    armor: &Groups,
    tool: &ToolCapabilities,
    time_from_last_punch: f32,
    wear: u16,
) -> HitParams {
    let multiplier = (time_from_last_punch / tool.full_punch_interval).clamp(0.0, 1.0);
    let mut damage = 0i32;
    for (name, amount) in &tool.damage_groups {
        let armor = group(armor, name) as i16;
        // Rounded towards zero after each group.
        let part = *amount as f32 * multiplier * armor as f32;
        damage = (damage as f64 + part as f64 / 100.0) as i32;
    }
    let wear = match u32::try_from(tool.punch_attack_uses) {
        Ok(uses) => (wear_per_use(uses, wear) as f32 * multiplier) as u32,
        Err(_) => 0,
    };
    HitParams { hp: damage.clamp(-65535, 65535), wear }
}

/// Result of punching an object, or `None` if punching does nothing to it.
pub fn punch_damage(
    armor: &Groups,
    tool: &ToolCapabilities,
    item: &ItemStack,
    time_from_last_punch: f32,
) -> Option<HitParams> {
    let needs_tool = group(armor, "punch_operable") != 0 && item.name.is_empty();
    if needs_tool || group(armor, "immortal") != 0 {
        return None;
    }
    Some(hit_params(armor, tool, time_from_last_punch, item.wear))
}

// ---- interaction ----

/// Same numbers as on the wire.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interaction {
    StartDigging = 0,
    StopDigging = 1,
    DiggingCompleted = 2,
    Place = 3,
    Use = 4,
    Activate = 5,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Button {
    pub down: bool,
    /// Went down since the last step.
    pub pressed: bool,
    pub released: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct DigSettings {
    /// Shortest time between two dug nodes, 0 to 2.
    pub repeat_dig_time: f32,
    /// 0.16 to 2.
    pub repeat_place_time: f32,
    /// One node per click.
    pub safe_dig_and_place: bool,
    pub build_where_you_stand: bool,
    pub crack_length: u16,
}

impl Default for DigSettings {
    fn default() -> Self {
        DigSettings {
            repeat_dig_time: 0.0,
            repeat_place_time: 0.25,
            safe_dig_and_place: false,
            build_where_you_stand: false,
            crack_length: DEFAULT_CRACK_LENGTH,
        }
    }
}

pub struct DigContext<'a> {
    pub map: &'a mut Map,
    pub nodes: &'a NodeDefs,
    pub items: &'a ItemDefs,
    pub player: &'a Player,
    /// The selected item and the hand, from `PlayerInventory::wielded`.
    pub wielded: &'a ItemStack,
    pub hand: &'a ItemStack,
    pub settings: &'a DigSettings,
    /// The `interact` privilege.
    pub can_interact: bool,
    /// Privilege and setting are both on.
    pub noclip: bool,
}

/// What the client has to do, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum DigEvent {
    /// Send to the server.
    Interact(Interaction, PointedThing),
    /// Hit an object; hand it to `Objects::punch`.
    PunchObject { id: u16, time_from_last_punch: f32 },
    /// Show a crack, or hide it.
    Crack(Option<(u16, I16Vec3)>),
    /// Nodes changed ahead of the server: rebuild these blocks, urgently and with their
    /// neighbours.
    Changed(Vec<I16Vec3>),
    /// Swing the wielded item.
    Swing(Swing),
    /// Emit one crumb of a node being dug.
    Crumb(I16Vec3, MapNode),
    /// A node was dug: emit a burst of crumbs and play its `sound_dug`.
    Dug(I16Vec3, MapNode),
    /// A node was placed.
    Placed(I16Vec3, MapNode),
    /// Open the formspec stored in a node.
    OpenNodeFormspec { position: I16Vec3, formspec: String },
}

/// Sounds for the next hits of the hand, for `feedback::SoundMaker`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HandSounds {
    pub dig: SoundSpec,
    pub item_use: SoundSpec,
    pub place: SoundSpec,
}

/// Everything the dig and place buttons do.
#[derive(Clone, Debug, Default)]
pub struct Digger {
    pointed_old: PointedThing,
    digging: bool,
    held_on_node: bool,
    instant: bool,
    blocked: bool,
    dig_delay: f32,
    dig_time: f32,
    complete_time: f32,
    place_timer: f32,
    hit_delay: f32,
    time_from_last_punch: f32,
    pub sounds: HandSounds,
}

impl Digger {
    /// While the dig button is held on a node, objects in the way are not pointed at.
    pub fn points_at_objects(&self) -> bool {
        !self.held_on_node
    }

    /// Seconds since the last punch, for the reload animation of the wielded item.
    pub fn time_from_last_punch(&self) -> f32 {
        self.time_from_last_punch
    }

    /// Call every frame, also while a menu is open.
    pub fn update_timers(&mut self, dtime: f32) {
        if self.dig_delay >= 0.0 {
            self.dig_delay -= dtime;
        }
        if self.hit_delay >= 0.0 {
            self.hit_delay -= dtime;
        }
        self.time_from_last_punch += dtime;
    }

    /// React to the buttons with what the player points at now.
    pub fn step(
        &mut self,
        ctx: &mut DigContext,
        pointed: PointedThing,
        dig: Button,
        place: Button,
        sneak: bool,
        dtime: f32,
    ) -> Vec<DigEvent> {
        let mut events = Vec::new();
        let tool = if ctx.wielded.name.is_empty() { ctx.hand } else { ctx.wielded };
        let tool_def = inventory::definition(tool, ctx.items);

        if !dig.down {
            self.blocked = false;
        }
        if self.digging {
            // Another face of the same node is fine.
            let same_node = match (&pointed, &self.pointed_old) {
                (PointedThing::Node { under: a, .. }, PointedThing::Node { under: b, .. }) => a == b,
                (a, b) => same_target(a, b),
            };
            if dig.released || !same_node {
                self.digging = false;
                self.dig_time = 0.0;
                let old = self.pointed_old.clone();
                events.push(DigEvent::Interact(Interaction::StopDigging, old));
                events.push(DigEvent::Crack(None));
            }
        } else if self.instant && dig.released {
            // Clicking digs torches faster than holding the button.
            self.dig_delay = 0.0;
            self.instant = false;
        }
        if !self.digging && !dig.down {
            self.held_on_node = false;
        }

        let mut punching = false;
        self.sounds.dig = SoundSpec::default();
        self.sounds.item_use = match pointed {
            PointedThing::Nothing => tool_def.sound_use_air.clone(),
            _ => tool_def.sound_use.clone(),
        };

        if place.down && !ctx.settings.safe_dig_and_place {
            self.place_timer += dtime;
        } else {
            self.place_timer = 0.0;
        }

        if tool_def.usable && dig.down {
            if dig.pressed {
                events.push(DigEvent::Interact(Interaction::Use, pointed.clone()));
            }
        } else {
            match pointed {
                PointedThing::Node { under, above, .. } => {
                    if self.dig_delay <= 0.0 && dig.down && !self.blocked && ctx.can_interact {
                        self.dig(ctx, tool, &pointed, under, dtime, &mut events);
                    }
                    let place_now =
                        place.pressed || self.place_timer >= ctx.settings.repeat_place_time;
                    if place_now && ctx.can_interact {
                        self.place_timer = 0.0;
                        events.push(DigEvent::Swing(Swing::Place));
                        self.sounds.place =
                            self.place(ctx, &pointed, under, above, sneak, &mut events);
                    }
                }
                PointedThing::Object { id, .. } => {
                    if dig.down {
                        let hit = self.hit_delay <= 0.0;
                        if hit || dig.pressed {
                            punching = true;
                            self.dig_delay = ctx.settings.repeat_dig_time.max(0.15);
                        }
                        if hit {
                            self.hit_delay = OBJECT_HIT_DELAY;
                            events.push(DigEvent::PunchObject {
                                id,
                                time_from_last_punch: self.time_from_last_punch,
                            });
                            self.time_from_last_punch = 0.0;
                            events.push(DigEvent::Interact(
                                Interaction::StartDigging,
                                pointed.clone(),
                            ));
                        }
                    } else if place.pressed {
                        events.push(DigEvent::Interact(Interaction::Place, pointed.clone()));
                    }
                }
                PointedThing::Nothing => {
                    if dig.down {
                        punching = true;
                    } else if place.pressed {
                        events
                            .push(DigEvent::Interact(Interaction::Activate, PointedThing::Nothing));
                    }
                }
            }
        }

        self.pointed_old = pointed;
        if punching || dig.pressed {
            events.push(DigEvent::Swing(Swing::Dig));
        }
        events
    }

    fn dig(
        &mut self,
        ctx: &mut DigContext,
        tool: &ItemStack,
        pointed: &PointedThing,
        p: I16Vec3,
        dtime: f32,
        events: &mut Vec<DigEvent>,
    ) {
        let n = ctx.map.node(p);
        let def = ctx.nodes.get(n.content);
        let caps = inventory::tool_capabilities(tool, Some(ctx.hand), ctx.items);
        let mut params = dig_params(&def.groups, &caps, tool.wear);
        if !params.diggable {
            let caps = inventory::tool_capabilities(ctx.hand, None, ctx.items);
            params = dig_params(&def.groups, &caps, 0);
        }
        self.complete_time = if params.diggable { params.time } else { NEVER };
        if params.diggable {
            events.push(DigEvent::Crumb(p, n));
        }

        if !self.digging {
            self.instant = self.complete_time == 0.0;
            events.push(DigEvent::Interact(Interaction::StartDigging, pointed.clone()));
            self.digging = true;
            self.held_on_node = true;
        }

        let length = ctx.settings.crack_length;
        let level = if self.instant {
            length
        } else {
            (length as f32 * self.dig_time / self.complete_time) as u16
        };

        if params.diggable && !def.sound_dig.name.is_empty() {
            if def.sound_dig.name != "__group" {
                self.sounds.dig = def.sound_dig.clone();
            } else if !params.main_group.is_empty() {
                self.sounds.dig = SoundSpec {
                    name: format!("default_dig_{}", params.main_group),
                    gain: 0.5,
                    ..Default::default()
                };
            }
        }

        if self.complete_time >= 100_000.0 {
            self.dig_time = 0.0;
            events.push(DigEvent::Crack(None));
        } else if level < length {
            events.push(DigEvent::Crack(Some((level, p))));
            self.dig_time += dtime;
        } else {
            events.push(DigEvent::Crack(None));
            // The reference counts this frame towards the next node.
            self.dig_time = dtime;
            self.digging = false;
            self.blocked = ctx.settings.safe_dig_and_place;

            // Slow nodes get no matching delay, and instant ones a fixed one.
            let mut delay = self.complete_time / length as f32;
            if delay > 0.3 {
                delay = 0.3;
            } else if self.instant {
                delay = 0.15;
            }
            self.dig_delay = delay.max(ctx.settings.repeat_dig_time - self.complete_time);

            let prediction = &def.node_dig_prediction;
            let changed = if prediction == "air" {
                ctx.map.remove_node(ctx.nodes, p)
            } else if let Some(id) = ctx.nodes.id(prediction).filter(|_| !prediction.is_empty()) {
                ctx.map.add_node(ctx.nodes, p, MapNode::new(id), false)
            } else {
                Vec::new()
            };
            if !changed.is_empty() {
                events.push(DigEvent::Changed(changed));
            }
            events.push(DigEvent::Interact(Interaction::DiggingCompleted, pointed.clone()));
            events.push(DigEvent::Dug(p, n));
        }
        events.push(DigEvent::Swing(Swing::Dig));
    }

    /// Returns the sound of the swing.
    fn place(
        &mut self,
        ctx: &mut DigContext,
        pointed: &PointedThing,
        under: I16Vec3,
        above: I16Vec3,
        sneak: bool,
        events: &mut Vec<DigEvent>,
    ) -> SoundSpec {
        // Unlike for digging, the hand does not stand in for an empty slot.
        let item = inventory::definition(ctx.wielded, ctx.items);
        let send = DigEvent::Interact(Interaction::Place, pointed.clone());
        let Some(node_under) = ctx.map.try_node(under) else {
            return item.sound_place_failed.clone();
        };
        let under_def = ctx.nodes.get(node_under.content);

        if let Some(meta) = ctx.map.meta(under).filter(|_| !sneak) {
            let formspec = meta_text(&meta.fields, "formspec");
            if !formspec.is_empty() {
                if under_def.rightclickable {
                    events.push(send);
                }
                events.push(DigEvent::OpenNodeFormspec {
                    position: under,
                    formspec: formspec.into_owned(),
                });
                return SoundSpec::default();
            }
        }

        if item.node_placement_prediction.is_empty() || (under_def.rightclickable && !sneak) {
            events.push(send);
            return SoundSpec::default();
        }

        let p = if under_def.buildable_to {
            under
        } else {
            let blocked =
                ctx.map.try_node(above).is_some_and(|n| !ctx.nodes.get(n.content).buildable_to);
            if blocked {
                events.push(send);
                return item.sound_place_failed.clone();
            }
            above
        };

        let Some(id) = ctx.nodes.id(&item.node_placement_prediction) else {
            log::warn!(
                "{} places {}, which does not exist",
                item.name,
                item.node_placement_prediction
            );
            events.push(send);
            return SoundSpec::default();
        };
        let def = ctx.nodes.get(id);
        let param2 = predict_param2(item, ctx.wielded, def, under, above, ctx.player.position());
        let n = MapNode { content: id, param1: 0, param2 };

        if let Some(support) = attachment(n, def, p)
            && !ctx.nodes.get(ctx.map.node(support).content).walkable
        {
            events.push(send);
            return item.sound_place_failed.clone();
        }

        let standing = ctx.player.standing_node();
        let in_the_way = [1, 2].iter().any(|h| above == standing.saturating_add(I16Vec3::Y * *h));
        if def.walkable && in_the_way && !ctx.settings.build_where_you_stand && !ctx.noclip {
            // The reference does not even tell the server.
            return item.sound_place_failed.clone();
        }
        let changed = ctx.map.add_node(ctx.nodes, p, n, false);
        if !changed.is_empty() {
            events.push(DigEvent::Changed(changed));
        }
        events.push(send);
        events.push(DigEvent::Placed(p, n));
        item.sound_place.clone()
    }
}

/// `param2` of a node about to be placed, as `core.item_place_node` will choose it.
pub fn predict_param2(
    item: &ItemDef,
    stack: &ItemStack,
    node: &NodeDef,
    under: I16Vec3,
    above: I16Vec3,
    player: Vec3,
) -> u8 {
    if let Some(p) = item.place_param2 {
        return p;
    }
    let kind = node.param_type_2;
    let mut param2 = 0;
    if is_wallmounted(kind) {
        let dir = under.as_ivec3() - above.as_ivec3();
        let a = dir.abs();
        param2 = if a.y > a.x.max(a.z) {
            let turned =
                item.wallmounted_rotate_vertical && is_turned(node.drawtype, dir, above, player);
            (dir.y < 0) as u8 + if turned { 6 } else { 0 }
        } else if a.x > a.z {
            if dir.x < 0 { 3 } else { 2 }
        } else if dir.z < 0 {
            5
        } else {
            4
        };
    } else if is_facedir(kind) || is_fourdir(kind) {
        let dir = under.as_ivec3() - node_at(player).as_ivec3();
        param2 = if dir.x.abs() > dir.z.abs() {
            if dir.x < 0 { 3 } else { 1 }
        } else if dir.z < 0 {
            2
        } else {
            0
        };
    }

    // Bits that hold the colour.
    let color_mask = match kind {
        ParamType2::Color => 0xff,
        ParamType2::ColoredWallMounted => 0xf8,
        ParamType2::ColoredFaceDir => 0xe0,
        ParamType2::ColoredFourDir => 0xfc,
        _ => 0,
    };
    let index = meta_text(&stack.meta, "palette_index");
    if color_mask != 0 && !index.is_empty() {
        param2 = (leading_int(&index) as u8 & color_mask) | (param2 & !color_mask);
    }
    param2
}

/// Whether something on a floor or ceiling is turned a quarter to face the player.
fn is_turned(drawtype: DrawType, dir: IVec3, above: I16Vec3, player: Vec3) -> bool {
    let d = above.as_vec3() - player / BS;
    match drawtype {
        DrawType::Torchlike => {
            let turned = !((d.x < 0.0 && d.z > 0.0) || (d.x > 0.0 && d.z < 0.0));
            turned != (dir.y > 0)
        }
        DrawType::Signlike => d.x.abs() < d.z.abs(),
        _ => d.x.abs() > d.z.abs(),
    }
}

/// Where an `attached_node` needs a walkable node.
fn attachment(n: MapNode, def: &NodeDef, p: I16Vec3) -> Option<I16Vec3> {
    let kind = def.param_type_2;
    let dir = match group(&def.groups, "attached_node") {
        0 => return None,
        3 => I16Vec3::NEG_Y,
        4 => I16Vec3::Y,
        2 if is_facedir(kind) || is_fourdir(kind) => {
            FACEDIR_DIRS[boxes::face_dir(n, def, false) as usize % FACEDIR_DIRS.len()]
        }
        2 => I16Vec3::ZERO,
        _ if is_wallmounted(kind) => boxes::wall_mounted_dir(n, def),
        _ => I16Vec3::NEG_Y,
    };
    Some(p.saturating_add(dir))
}

/// The text shown for the node pointed at, still with colour and translation escapes.
pub fn node_infotext(map: &Map, defs: &NodeDefs, p: I16Vec3) -> String {
    match map.meta(p) {
        Some(meta) => meta_text(&meta.fields, "infotext").into_owned(),
        None if defs.get(map.node(p).content).name == "unknown" => "Unknown node".into(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, block_filled};
    use ruanti_types::{Hit, ItemType, NodeMeta, PointabilityType, ToolGroupCap};

    fn groups(list: &[(&str, i32)]) -> Groups {
        list.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    fn pick(times: &[(i32, f32)], maxlevel: i32, uses: i32) -> ToolCapabilities {
        let cap = ToolGroupCap { times: times.to_vec(), maxlevel, uses };
        ToolCapabilities { group_caps: [("cracky".into(), cap)].into(), ..Default::default() }
    }

    #[test]
    fn tools_last_exactly_their_uses() {
        for uses in [1, 2, 3, 20, 128, 130, 1000, 1561, 65535] {
            let mut wear = 0u32;
            let mut n = 0;
            while wear < 65536 {
                wear += wear_per_use(uses, wear as u16);
                n += 1;
            }
            assert_eq!(n, uses);
        }
        // The example in the reference: 114 uses of 504, then 16 of 505.
        assert_eq!(wear_per_use(130, 114 * 504 - 1), 504);
        assert_eq!(wear_per_use(130, 114 * 504), 505);
        assert_eq!(wear_per_use(0, 0), 0);
    }

    #[test]
    fn dig_times() {
        let tool = pick(&[(1, 4.0), (3, 1.0)], 2, 20);
        let p = dig_params(&groups(&[("cracky", 1)]), &tool, 0);
        // Two levels above: twice as fast and 3^2 times the uses.
        assert_eq!((p.diggable, p.time, p.wear), (true, 2.0, 65536 / 180));
        let p = dig_params(&groups(&[("cracky", 1), ("level", 1)]), &tool, 0);
        assert_eq!((p.time, p.wear), (4.0, 65536 / 60));
        assert!(!dig_params(&groups(&[("cracky", 1), ("level", 3)]), &tool, 0).diggable);
        assert!(!dig_params(&groups(&[("cracky", 2)]), &tool, 0).diggable);
        let p = dig_params(&groups(&[("dig_immediate", 2)]), &tool, 0);
        assert_eq!((p.time, p.main_group.as_str()), (0.5, "dig_immediate"));
    }

    #[test]
    fn hits() {
        let mut tool = ToolCapabilities {
            full_punch_interval: 1.0,
            punch_attack_uses: 128,
            damage_groups: [("fleshy".into(), 5), ("other".into(), 3)].into(),
            ..Default::default()
        };
        let armor = groups(&[("fleshy", 50), ("other", 50)]);
        // 2.5 is cut to 2, then 3.5 to 3.
        assert_eq!(hit_params(&armor, &tool, 9.0, 0), HitParams { hp: 3, wear: 512 });
        assert_eq!(hit_params(&armor, &tool, 0.5, 0), HitParams { hp: 1, wear: 256 });
        tool.punch_attack_uses = 0;
        assert_eq!(hit_params(&armor, &tool, 9.0, 0).wear, 0);
        let bare = ItemStack::default();
        assert_eq!(punch_damage(&groups(&[("immortal", 1)]), &tool, &bare, 9.0), None);
        assert_eq!(punch_damage(&groups(&[("punch_operable", 1)]), &tool, &bare, 9.0), None);
    }

    struct Scene {
        map: Map,
        nodes: NodeDefs,
        items: ItemDefs,
        ids: testing::Ids,
        player: Player,
        wielded: ItemStack,
        settings: DigSettings,
        digger: Digger,
    }

    const DT: f32 = 0.05;
    const UP: Button = Button { down: false, pressed: false, released: false };
    const HELD: Button = Button { down: true, pressed: false, released: false };
    const PRESS: Button = Button { down: true, pressed: true, released: false };
    const RELEASE: Button = Button { down: false, pressed: false, released: true };

    impl Scene {
        fn new() -> Self {
            let (nodes, ids) = testing::defs();
            let mut map = Map::new();
            map.insert_block(I16Vec3::ZERO, block_filled(MapNode::AIR));
            map.set_node_raw(I16Vec3::new(5, 5, 5), MapNode::new(ids.stone));
            let mut items = ItemDefs::default();
            let hand =
                ItemDef { tool_capabilities: Some(pick(&[(3, 1.0)], 1, 0)), ..Default::default() };
            items.items.insert(String::new(), hand);
            let mut player = Player::default();
            player.set_position(Vec3::new(50.0, 45.0, 20.0));
            Scene {
                map,
                nodes,
                items,
                ids,
                player,
                wielded: ItemStack::default(),
                settings: DigSettings::default(),
                digger: Digger::default(),
            }
        }

        fn wield(&mut self, def: ItemDef) {
            self.wielded = ItemStack { name: def.name.clone(), count: 1, ..Default::default() };
            self.items.items.insert(def.name.clone(), def);
        }

        fn step(&mut self, at: PointedThing, dig: Button, place: Button) -> Vec<DigEvent> {
            let mut ctx = DigContext {
                map: &mut self.map,
                nodes: &self.nodes,
                items: &self.items,
                player: &self.player,
                wielded: &self.wielded,
                hand: &ItemStack::default(),
                settings: &self.settings,
                can_interact: true,
                noclip: false,
            };
            self.digger.update_timers(DT);
            self.digger.step(&mut ctx, at, dig, place, false, DT)
        }
    }

    fn at(under: [i16; 3], above: [i16; 3]) -> PointedThing {
        let under = I16Vec3::from_array(under);
        PointedThing::Node {
            under,
            above: I16Vec3::from_array(above),
            real_under: under,
            box_id: 0,
            hit: hit(),
        }
    }

    fn hit() -> Hit {
        Hit {
            point: Vec3::ZERO,
            normal: Vec3::ZERO,
            distance_sq: 0.0,
            pointability: PointabilityType::Pointable,
        }
    }

    fn sent(events: &[DigEvent]) -> Vec<Interaction> {
        events
            .iter()
            .filter_map(|e| match e {
                DigEvent::Interact(i, _) => Some(*i),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn dig_a_node() {
        use Interaction::*;
        let mut s = Scene::new();
        let stone = at([5, 5, 5], [5, 5, 4]);
        let events = s.step(stone.clone(), PRESS, UP);
        assert_eq!(sent(&events), [StartDigging]);
        assert!(!s.digger.points_at_objects());
        assert_eq!(s.digger.sounds.dig.name, "default_dig_cracky");
        // One second at 0.05 per frame, and the crack grows through five stages.
        let mut stages = vec![0];
        let mut frames = 1;
        loop {
            let events = s.step(stone.clone(), HELD, UP);
            frames += 1;
            for e in &events {
                if let DigEvent::Crack(Some((level, _))) = e
                    && stages.last() != Some(level)
                {
                    stages.push(*level);
                }
            }
            if sent(&events) == [DiggingCompleted] {
                assert!(events.iter().any(|e| matches!(e, DigEvent::Changed(_))));
                break;
            }
            assert!(sent(&events).is_empty() && frames < 30);
        }
        assert_eq!(stages, [0, 1, 2, 3, 4]);
        assert!((21..=22).contains(&frames), "{frames}");
        assert_eq!(s.map.node(I16Vec3::new(5, 5, 5)), MapNode::new(CONTENT_AIR));

        // The next node waits a fifth of the dig time.
        s.map.set_node_raw(I16Vec3::new(5, 5, 6), MapNode::new(s.ids.stone));
        let next = at([5, 5, 6], [5, 5, 5]);
        let mut wait = 0;
        while sent(&s.step(next.clone(), HELD, UP)).is_empty() {
            wait += 1;
        }
        assert!((3..=4).contains(&wait), "{wait}");
        // Looking away stops.
        let events = s.step(PointedThing::Nothing, HELD, UP);
        assert_eq!(sent(&events), [StopDigging]);
        assert!(events.contains(&DigEvent::Crack(None)));
        s.step(PointedThing::Nothing, RELEASE, UP);
        assert!(s.digger.points_at_objects());
    }

    use ruanti_types::CONTENT_AIR;

    #[test]
    fn punch_objects_in_rhythm() {
        let mut s = Scene::new();
        let mob = PointedThing::Object { id: 9, box_id: 0, raw_normal: Vec3::ZERO, hit: hit() };
        let mut punches = Vec::new();
        for i in 0..20 {
            for e in s.step(mob.clone(), if i == 0 { PRESS } else { HELD }, UP) {
                if let DigEvent::PunchObject { id: 9, time_from_last_punch } = e {
                    punches.push((i, time_from_last_punch));
                }
            }
        }
        assert!((4..=5).contains(&punches.len()), "{punches:?}");
        assert_eq!(sent(&s.step(mob, UP, PRESS)), [Interaction::Place]);
        assert_eq!(sent(&s.step(PointedThing::Nothing, UP, PRESS)), [Interaction::Activate]);
    }

    #[test]
    fn place_and_repeat() {
        let mut s = Scene::new();
        s.wield(ItemDef {
            name: "default:brick".into(),
            kind: ItemType::Node,
            node_placement_prediction: "default:brick".into(),
            sound_place: SoundSpec { name: "put".into(), ..Default::default() },
            sound_place_failed: SoundSpec { name: "no".into(), ..Default::default() },
            ..Default::default()
        });
        // Every test node opens on right click unless told otherwise.
        let stone = at([5, 5, 5], [5, 6, 5]);
        assert_eq!(sent(&s.step(stone.clone(), UP, PRESS)), [Interaction::Place]);
        assert_eq!(s.map.node(I16Vec3::new(5, 6, 5)).content, CONTENT_AIR);
        s.nodes.get_mut(s.ids.stone).unwrap().rightclickable = false;

        let events = s.step(stone.clone(), UP, PRESS);
        assert!(events.contains(&DigEvent::Placed(
            I16Vec3::new(5, 6, 5),
            MapNode::new(s.ids.brick)
        )));
        assert_eq!(s.digger.sounds.place.name, "put");
        // The target is taken now: the server is told, nothing changes.
        let mut wait = 1;
        while sent(&s.step(stone.clone(), UP, HELD)).is_empty() {
            wait += 1;
        }
        assert!((5..=6).contains(&wait), "{wait}");
        assert_eq!(s.digger.sounds.place.name, "no");

        // Not where the player stands (standing on 0,0,0 by default).
        s.map.set_node_raw(I16Vec3::new(0, 1, 1), MapNode::new(s.ids.stone));
        assert!(sent(&s.step(at([0, 1, 1], [0, 1, 0]), UP, PRESS)).is_empty());
    }

    #[test]
    fn formspec_opens_unless_sneaking() {
        let mut s = Scene::new();
        let mut meta = NodeMeta::default();
        meta.fields.insert("formspec".into(), b"size[8,9]".to_vec());
        meta.fields.insert("infotext".into(), b"Chest".to_vec());
        let p = I16Vec3::new(5, 5, 5);
        s.map.set_meta(p, meta);
        let events = s.step(at([5, 5, 5], [5, 5, 4]), UP, PRESS);
        assert!(events.contains(&DigEvent::OpenNodeFormspec {
            position: p,
            formspec: "size[8,9]".into()
        }));
        assert_eq!(node_infotext(&s.map, &s.nodes, p), "Chest");
    }

    #[test]
    fn param2_rules() {
        let item = ItemDef::default();
        let mut stack = ItemStack::default();
        let node = |kind| NodeDef { param_type_2: kind, ..Default::default() };
        let v = I16Vec3::new;
        let p2 = |item: &ItemDef, stack: &ItemStack, def: &NodeDef, above, player| {
            predict_param2(item, stack, def, I16Vec3::ZERO, above, player)
        };
        let wall = node(ParamType2::WallMounted);
        for (above, want) in [
            (v(0, 1, 0), 1),
            (v(0, -1, 0), 0),
            (v(1, 0, 0), 3),
            (v(-1, 0, 0), 2),
            (v(0, 0, 1), 5),
            (v(0, 0, -1), 4),
        ] {
            assert_eq!(p2(&item, &stack, &wall, above, Vec3::ZERO), want);
        }
        let rotated = ItemDef { wallmounted_rotate_vertical: true, ..Default::default() };
        let sign = NodeDef { drawtype: DrawType::Signlike, ..wall.clone() };
        assert_eq!(p2(&rotated, &stack, &sign, v(0, 1, 0), Vec3::new(0., 10., 50.)), 7);
        assert_eq!(p2(&rotated, &stack, &wall, v(0, 1, 0), Vec3::new(0., 10., 50.)), 1);

        let face = node(ParamType2::ColoredFaceDir);
        for (player, want) in [
            (Vec3::new(30., 0., 0.), 3),
            (Vec3::new(-30., 0., 0.), 1),
            (Vec3::new(0., 0., 30.), 2),
            (Vec3::new(0., 0., -30.), 0),
        ] {
            assert_eq!(p2(&item, &stack, &face, v(0, 1, 0), player), want);
        }
        stack.meta.insert("palette_index".into(), b"69".to_vec());
        assert_eq!(p2(&item, &stack, &face, v(0, 1, 0), Vec3::new(30., 0., 0.)), 64 | 3);
        let fixed = ItemDef { place_param2: Some(9), ..Default::default() };
        assert_eq!(p2(&fixed, &stack, &face, v(0, 1, 0), Vec3::ZERO), 9);
    }

    #[test]
    fn attached_nodes_need_support() {
        let mut s = Scene::new();
        s.nodes.get_mut(s.ids.stone).unwrap().rightclickable = false;
        let torch = s.nodes.get_mut(s.ids.torch).unwrap();
        torch.param_type_2 = ParamType2::WallMounted;
        torch.groups.insert("attached_node".into(), 1);
        torch.walkable = false;
        s.wield(ItemDef {
            name: "default:torch".into(),
            node_placement_prediction: "default:torch".into(),
            ..Default::default()
        });
        s.step(at([5, 5, 5], [5, 5, 4]), UP, PRESS);
        assert_eq!(s.map.node(I16Vec3::new(5, 5, 4)).param2, 4);
        s.nodes.get_mut(s.ids.stone).unwrap().walkable = false;
        s.step(at([5, 5, 5], [5, 5, 6]), UP, PRESS);
        assert_eq!(s.map.node(I16Vec3::new(5, 5, 6)).content, CONTENT_AIR);
    }
}
