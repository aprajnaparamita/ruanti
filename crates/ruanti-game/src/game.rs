//! The game as the player sees it: state, time and input.
use crate::chat::Chat;
use crate::events::{FrameOutput, GameEvent, Progress};
use crate::forms::{FormChange, FormSource, Forms};
use crate::input::{Button, Display, Drop, Input, Settings};
use crate::media::{MediaCache, MediaLoader, NoCache};
use crate::minimap::Minimap;
use glam::{Affine3A, I16Vec3, Vec3};
use log::{error, info, warn};
use ruanti_fx::{
    Camera, CameraFrame, CameraInput, CameraMode, CameraSettings, EyeOffsets, WieldAnimation,
    WieldInput, tool_reload_ratio,
};
use ruanti_proto::{AccessDenied, InteractAction, InventoryAction, PlayerPos, ToServer};
use ruanti_sim::animation::{Bones, NoBones};
use ruanti_sim::boxes::SelectionReach;
use ruanti_sim::collision::{DTIME_LIMIT, World};
use ruanti_sim::dig::{DigContext, DigEvent, Digger, Interaction, node_infotext};
use ruanti_sim::feedback::{
    SoundMaker, SwingAnimation, ViewBobbing, damage_sound, falling_damage_sound,
};
use ruanti_sim::inventory::{self, PlayerInventory, tool_capabilities, tool_range};
use ruanti_sim::light::{DayClock, LightCurve};
use ruanti_sim::map::{
    Crack, MAX_BLOCKS_PER_REPORT, Map, MeshJob, MeshQueue, UNLOAD_INTERVAL, block_limit,
};
use ruanti_sim::math::Rotation;
use ruanti_sim::objects::{ObjectContext, ObjectEvent, Objects};
use ruanti_sim::player::{
    HurtEffect, MovePrivileges, Player, PlayerContext, PlayerEvent, PositionReporter,
};
use ruanti_sim::raycast::{Line, Pointing, point};
use ruanti_sim::{defaults, light};
use ruanti_types::{
    BS, CloudParams, HudElement, Inventory, InventoryLocation, ItemDefs, Lighting, MapNode,
    MoonParams, NodeDefs, PointedThing, SkyParams, StarParams, SunParams, hud_flags,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

/// Seconds after a change of the window before the server hears of it.
const DISPLAY_DELAY: f32 = 0.2;
/// Seconds between marking the blocks in view as used.
const TOUCH_INTERVAL: f32 = 4.0;

/// What the server and the session layer agreed on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Login {
    pub protocol_version: u16,
    /// Format of map blocks.
    pub serialization_version: u8,
    /// Seconds between position packets.
    pub send_interval: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Definitions and media are on their way.
    Loading,
    /// They are there, and the caller prepares its textures.
    Prepared,
    Playing,
}

/// Counters for finding problems.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Packets by command, known or not.
    pub packets: BTreeMap<u16, u64>,
    pub unknown_commands: BTreeSet<u16>,
    /// Packets and blocks that could not be read.
    pub broken: u64,
}

/// A change to a block that is still being decoded, to be done again afterwards.
pub(crate) enum LateChange {
    Node { at: I16Vec3, node: Option<MapNode>, keep_metadata: bool, before: MapNode },
    Meta(I16Vec3, ruanti_types::NodeMeta),
}

pub(crate) struct PendingBlock {
    pub ticket: u64,
    pub changes: Vec<LateChange>,
}

/// A client without graphics, sound or network.
///
/// Give it the server's packets with [`packet`](Self::packet), then call
/// [`frame`](Self::frame) once per frame and pass on what comes out. All state is there
/// to be read; [`GameEvent`]s tell what changed.
pub struct Game {
    pub player_name: String,
    pub settings: Settings,
    pub display: Display,
    pub phase: Phase,
    pub login: Login,

    pub map: Map,
    pub nodes: Arc<NodeDefs>,
    pub items: Arc<ItemDefs>,
    pub player: Player,
    pub objects: Objects,
    pub inventory: PlayerInventory,
    pub detached: HashMap<String, Inventory>,
    pub privileges: BTreeSet<String>,
    /// The player is spreading items over slots, so predictions must not be undone now.
    pub hold_inventory: bool,
    /// See `ruanti_proto::csm`; only meaningful for client-side mods.
    pub csm_restrictions: (u64, u32),

    pub camera_mode: CameraMode,
    /// The mode the server insists on, or `Any`.
    pub allowed_camera: ruanti_proto::CameraMode,
    pub eye_offsets: EyeOffsets,
    /// The camera of this frame.
    pub view: CameraFrame,
    /// Says which item to show in the hand, a moment behind the inventory.
    pub wield: WieldAnimation,
    /// Where the hand is; see `ruanti_fx::WieldAnimation::pose`.
    pub wield_pose: Affine3A,
    /// What the crosshair is on.
    pub pointed: PointedThing,
    /// Text to show for it, still with escapes; may be empty.
    pub infotext: String,
    pub crack: Crack,
    /// Red flash and tilt after damage.
    pub hurt: HurtEffect,
    /// Nodes: how far to draw. Smaller than the setting if the server wants fog, larger
    /// while zooming.
    pub view_range: f32,

    pub clock: DayClock,
    pub light_curve: LightCurve,
    pub sky: SkyParams,
    pub sun: SunParams,
    pub moon: MoonParams,
    pub stars: StarParams,
    pub clouds: CloudParams,
    pub lighting: Lighting,

    pub hud: BTreeMap<u32, HudElement>,
    /// See `ruanti_types::hud_flags`.
    pub hud_flags: u32,
    /// Texture of the whole hotbar and of the selected slot; empty for the standard look.
    pub hotbar_image: String,
    pub hotbar_selected_image: String,
    pub minimap: Minimap,
    pub forms: Forms,
    pub chat: Chat,
    /// Names of everyone online.
    pub players: BTreeSet<String>,

    /// Meshes to build, if `Settings::build_meshes` is on.
    pub mesh_queue: MeshQueue,
    pub stats: Stats,

    pub(crate) out: FrameOutput,
    pub(crate) media: MediaLoader,
    pub(crate) cache: Box<dyn MediaCache + Send + Sync>,
    pub(crate) has_nodes: bool,
    pub(crate) has_items: bool,
    pub(crate) objects_received: bool,
    pub(crate) skip_wield_animation: bool,
    pub(crate) wield_dirty: bool,
    pub(crate) pending_blocks: HashMap<I16Vec3, PendingBlock>,
    pub(crate) next_ticket: u64,
    pub(crate) got_blocks: Vec<I16Vec3>,

    pub(crate) camera: Camera,
    bobbing: ViewBobbing,
    swing: SwingAnimation,
    bones: Box<dyn Bones + Send + Sync>,
    reach: SelectionReach,
    digger: Digger,
    sounds: SoundMaker,
    reporter: PositionReporter,
    old_input: Input,
    old_dig: bool,
    old_place: bool,
    jump_taps: JumpTaps,
    sent_display: Option<Display>,
    display_timer: f32,
    position_timer: f32,
    unload_timer: f32,
    touch_timer: f32,
}

/// Recognizes a double tap on jump.
struct JumpTaps {
    since_down: f32,
    since_down_before: f32,
    since_up: f32,
}

impl JumpTaps {
    fn step(&mut self, was_down: bool, down: bool, dtime: f32) -> bool {
        self.since_up += dtime;
        self.since_down += dtime;
        if down && !was_down {
            self.since_down_before = self.since_down;
            self.since_down = 0.0;
            return self.since_up < 0.2 && self.since_down_before < 0.4;
        }
        if was_down && !down {
            self.since_up = 0.0;
        }
        false
    }
}

impl Game {
    /// A game for a session that has just logged in.
    pub fn new(player_name: &str, login: Login, settings: Settings, display: Display) -> Self {
        let mut camera = Camera::new(CameraSettings::default());
        let input = CameraInput {
            map: &Map::new(),
            defs: &NodeDefs::default(),
            player: &Player::default(),
            parent_position: None,
            step_height: f32::INFINITY,
            eye_offsets: EyeOffsets::default(),
            mode: CameraMode::First,
            hurt_tilt: 0.0,
            bobbing: 0.0,
            dtime: 0.0,
            aspect: display.aspect(),
            unlimited_range: false,
        };
        Game {
            view: camera.update(&input),
            light_curve: LightCurve::new(&settings.light_curve),
            view_range: settings.viewing_range,
            player_name: player_name.to_owned(),
            settings,
            display,
            phase: Phase::Loading,
            login,
            map: Map::new(),
            nodes: Arc::default(),
            items: Arc::default(),
            player: Player::default(),
            objects: Objects::new(player_name),
            inventory: PlayerInventory::default(),
            detached: HashMap::new(),
            privileges: BTreeSet::new(),
            hold_inventory: false,
            csm_restrictions: (0, 0),
            camera_mode: CameraMode::First,
            allowed_camera: ruanti_proto::CameraMode::Any,
            eye_offsets: EyeOffsets::default(),
            wield: WieldAnimation::default(),
            wield_pose: Affine3A::IDENTITY,
            camera,
            bobbing: ViewBobbing::default(),
            swing: SwingAnimation::default(),
            pointed: PointedThing::Nothing,
            infotext: String::new(),
            crack: Crack::default(),
            hurt: HurtEffect::default(),
            clock: DayClock::default(),
            sky: defaults::sky(),
            sun: defaults::sun(),
            moon: defaults::moon(),
            stars: defaults::stars(),
            clouds: defaults::clouds(),
            lighting: defaults::lighting(),
            hud: BTreeMap::new(),
            hud_flags: defaults::HUD_FLAGS,
            hotbar_image: String::new(),
            hotbar_selected_image: String::new(),
            minimap: Minimap::default(),
            forms: Forms::default(),
            chat: Chat::default(),
            players: BTreeSet::new(),
            mesh_queue: MeshQueue::default(),
            stats: Stats::default(),
            out: FrameOutput::default(),
            media: MediaLoader::new(),
            cache: Box::new(NoCache::default()),
            has_nodes: false,
            has_items: false,
            objects_received: false,
            skip_wield_animation: false,
            wield_dirty: true,
            pending_blocks: HashMap::new(),
            next_ticket: 0,
            got_blocks: Vec::new(),
            bones: Box::new(NoBones),
            reach: SelectionReach::default(),
            digger: Digger::default(),
            sounds: SoundMaker::default(),
            reporter: PositionReporter::default(),
            old_input: Input::default(),
            old_dig: false,
            old_place: false,
            jump_taps: JumpTaps { since_down: 1.0, since_down_before: 1.0, since_up: 1.0 },
            sent_display: None,
            display_timer: 0.0,
            position_timer: 0.0,
            unload_timer: 0.0,
            touch_timer: 0.0,
        }
    }

    /// Where to look for media before asking anyone. Set it before the first packet.
    pub fn set_media_cache(&mut self, cache: Box<dyn MediaCache + Send + Sync>) {
        self.cache = cache;
    }

    /// Who knows where the bones of models are, for things attached to them.
    pub fn set_bones(&mut self, bones: Box<dyn Bones + Send + Sync>) {
        self.bones = bones;
    }

    /// The answer to an `HttpRequest`; `None` if it failed.
    pub fn http_response(&mut self, id: u64, data: Option<Vec<u8>>) {
        self.media.http_response(id, data, &mut *self.cache);
        self.collect_media();
    }

    pub(crate) fn send(&mut self, packet: &ToServer) {
        self.out.packets.push(packet.build(self.login.protocol_version));
    }

    pub(crate) fn event(&mut self, event: GameEvent) {
        self.out.events.push(event);
    }

    pub(crate) fn has_privilege(&self, name: &str) -> bool {
        self.privileges.contains(name)
    }

    // -- joining --

    /// Pass on what the media loader did.
    pub(crate) fn collect_media(&mut self) {
        let done = std::mem::take(&mut self.media.out);
        self.out.http.extend(done.http);
        self.out.events.extend(done.loaded.into_iter().map(GameEvent::Media));
        for names in done.request {
            self.send(&ToServer::RequestMedia(names));
        }
        if self.login.protocol_version >= 40 {
            for tokens in done.have.chunks(255) {
                self.send(&ToServer::HaveMedia(tokens.to_vec()));
            }
        }
        self.check_content();
    }

    /// Go on once nothing is missing.
    pub(crate) fn check_content(&mut self) {
        if self.phase != Phase::Loading
            || !(self.has_items && self.has_nodes && self.media.is_done())
        {
            return;
        }
        let nodes = Arc::make_mut(&mut self.nodes);
        for (alias, name) in &self.items.aliases {
            if let Some(id) = nodes.id(name) {
                nodes.add_alias(alias, id);
            }
        }
        // Liquids may name each other by alias.
        let ids: Vec<u16> = nodes.iter().map(|(id, _)| id).collect();
        for id in ids {
            let def = nodes.get(id);
            let flowing = nodes.id(&def.liquid_alternative_flowing);
            let source = nodes.id(&def.liquid_alternative_source);
            if let Some(def) = nodes.get_mut(id) {
                if let Some(flowing) = flowing {
                    def.liquid_alternative_flowing_id = flowing;
                }
                if let Some(source) = source {
                    def.liquid_alternative_source_id = source;
                }
            }
        }
        self.reach = SelectionReach::of(&self.nodes);
        self.phase = Phase::Prepared;
        self.event(GameEvent::ContentReceived);
        if self.settings.start_at_once {
            self.start();
        }
    }

    /// Report the client as ready, after `GameEvent::ContentReceived`.
    pub fn start(&mut self) {
        if self.phase != Phase::Prepared {
            error!("the game cannot start yet, or has started already");
            return;
        }
        self.phase = Phase::Playing;
        let part = |s: &str| s.parse().unwrap_or(0);
        let version = [
            part(env!("CARGO_PKG_VERSION_MAJOR")),
            part(env!("CARGO_PKG_VERSION_MINOR")),
            part(env!("CARGO_PKG_VERSION_PATCH")),
        ];
        let version_string = concat!("ruanti ", env!("CARGO_PKG_VERSION")).to_owned();
        self.send(&ToServer::ClientReady { version, version_string });
        self.event(GameEvent::Started);
    }

    pub fn progress(&self) -> Progress {
        let progress = |text: &str, percent: f32, media| Progress {
            text: text.to_owned(),
            fraction: percent / 100.0,
            media,
        };
        match self.phase {
            Phase::Loading if !self.has_items => progress("Item definitions...", 25.0, None),
            Phase::Loading if !self.has_nodes => progress("Node definitions...", 30.0, None),
            Phase::Loading => {
                let media = self.media.progress();
                let share = media
                    .filter(|m| m.total > 0)
                    .map_or(0.0, |m| m.received as f32 / m.total as f32);
                let text = match media {
                    Some(_) => format!("Media... {:.0}%", share * 100.0),
                    None => "Media...".to_owned(),
                };
                progress(&text, 30.0 + (share * 35.0 + 0.5).ceil(), media)
            }
            Phase::Prepared => progress("Initializing nodes...", 70.0, None),
            Phase::Playing => progress("Done!", 100.0, None),
        }
    }

    // -- things the player does --

    /// Look somewhere. Degrees, as in `Control`.
    pub fn look(&mut self, yaw: f32, pitch: f32) {
        self.player.yaw = yaw;
        self.player.pitch = pitch.clamp(-90.0, 90.0);
    }

    /// Say something. Lines starting with `/` are commands, which the server handles.
    pub fn send_chat(&mut self, message: &str) {
        if !message.is_empty() && !self.chat.send(message, self.settings.max_waiting_chat) {
            info!("too many chat messages are waiting");
        }
    }

    /// Do something with items: tell the server and predict the result.
    pub fn inventory_action(&mut self, action: InventoryAction) {
        let predicted = predictable(&action);
        self.send(&ToServer::InventoryAction(action));
        let name = self.player_name.clone();
        if let Some(action) = predicted
            && inventory::predict(&action, &name, &mut self.inventory.current, &self.items)
        {
            self.wield_dirty = true;
            self.event(GameEvent::InventoryChanged(InventoryLocation::CurrentPlayer));
        }
    }

    pub fn drop_item(&mut self, what: Drop) {
        self.inventory_action(InventoryAction::Drop {
            count: if what == Drop::One { 1 } else { 0 },
            from: InventoryLocation::CurrentPlayer,
            from_list: "main".into(),
            from_index: self.inventory.wield_index() as i16,
        });
    }

    /// An inventory by its place, for the GUI.
    pub fn inventory_at(&self, at: &InventoryLocation) -> Option<&Inventory> {
        match at {
            InventoryLocation::Undefined => None,
            InventoryLocation::CurrentPlayer => Some(&self.inventory.current),
            InventoryLocation::Player(name) => {
                (*name == self.player_name).then_some(&self.inventory.current)
            }
            InventoryLocation::NodeMeta(p) => self.map.meta(*p).map(|m| &m.inventory),
            InventoryLocation::Detached(name) => self.detached.get(name),
        }
    }

    /// Open the player's inventory. Does nothing if there is none.
    pub fn open_inventory(&mut self) {
        if self.objects.local().is_some()
            && let Some(change) = self.forms.show_inventory(None)
        {
            self.form_changed(change);
        }
    }

    /// Input from the open form. Close it with [`close_form`](Self::close_form) as well if
    /// the fields contain `quit`.
    pub fn send_fields(&mut self, fields: impl IntoIterator<Item = (String, String)>) {
        let Some(form) = &self.forms.open else {
            warn!("no form is open");
            return;
        };
        let fields: Vec<_> = fields.into_iter().map(|(k, v)| (k, v.into_bytes())).collect();
        let packet = match &form.source {
            FormSource::DeathScreen => {
                if !fields.iter().any(|(k, _)| k == "quit") {
                    return;
                }
                ToServer::RespawnLegacy
            }
            FormSource::Node(pos) => {
                ToServer::NodeMetaFields { pos: *pos, form_name: String::new(), fields }
            }
            source => ToServer::InventoryFields { form_name: source.name().to_owned(), fields },
        };
        self.send(&packet);
    }

    pub fn close_form(&mut self) {
        if self.forms.open.is_some() {
            let change = self.forms.close();
            self.form_changed(change);
        }
    }

    pub(crate) fn form_changed(&mut self, change: FormChange) {
        self.event(match change {
            FormChange::Opened => GameEvent::FormOpened,
            FormChange::Updated => GameEvent::FormUpdated,
            FormChange::Closed => GameEvent::FormClosed,
        });
    }

    /// Next camera mode, unless the server has fixed it.
    pub fn next_camera_mode(&mut self) {
        self.camera_mode = self.camera_mode.next();
        self.obey_camera();
    }

    pub(crate) fn obey_camera(&mut self) {
        self.camera_mode = match self.allowed_camera {
            ruanti_proto::CameraMode::Any => self.camera_mode,
            ruanti_proto::CameraMode::First => CameraMode::First,
            ruanti_proto::CameraMode::Third => CameraMode::Third,
            ruanti_proto::CameraMode::ThirdFront => CameraMode::ThirdFront,
        };
    }

    /// Factor for the sensitivity that makes turning feel the same when zoomed in.
    pub fn sensitivity(&self) -> f32 {
        (self.view.fov_y / 2.0).tan() * 1.376_381_9
    }

    pub fn next_minimap_mode(&mut self) {
        if self.hud_flags & hud_flags::MINIMAP == 0 {
            self.status("Minimap currently disabled by game or mod".into());
            return;
        }
        self.minimap.next(self.hud_flags);
        let label = self.minimap.modes.get(self.minimap.selected).map(|m| m.label.clone());
        self.event(GameEvent::MinimapChanged);
        self.status(label.unwrap_or_default());
    }

    fn status(&mut self, text: String) {
        self.event(GameEvent::Status(text));
    }

    fn report_toggle(&mut self, what: &str, on: bool, privilege: Option<&str>) {
        let state = if on { "enabled" } else { "disabled" };
        let note = match privilege {
            Some(p) if on && !self.has_privilege(p) => format!(" (note: no '{p}' privilege)"),
            _ => String::new(),
        };
        self.status(format!("{what} {state}{note}"));
    }

    pub fn toggle_fly(&mut self) {
        let on = !self.settings.movement.free_move;
        self.settings.movement.free_move = on;
        self.report_toggle("Fly mode", on, Some("fly"));
    }

    pub fn toggle_fast(&mut self) {
        let on = !self.settings.movement.fast_move;
        self.settings.movement.fast_move = on;
        self.report_toggle("Fast mode", on, Some("fast"));
    }

    pub fn toggle_noclip(&mut self) {
        let on = !self.settings.movement.noclip;
        self.settings.movement.noclip = on;
        self.report_toggle("Noclip mode", on, Some("noclip"));
    }

    pub fn toggle_pitch_move(&mut self) {
        let on = !self.settings.movement.pitch_move;
        self.settings.movement.pitch_move = on;
        self.report_toggle("Pitch move mode", on, None);
    }

    pub fn toggle_auto_forward(&mut self) {
        let on = !self.settings.movement.continuous_forward;
        self.settings.movement.continuous_forward = on;
        self.report_toggle("Automatic forward", on, None);
    }

    /// Change the viewing range by some nodes, within 20 to 4000.
    pub fn change_viewing_range(&mut self, by: f32) {
        let range = (self.settings.viewing_range + by).clamp(20.0, 4000.0);
        self.settings.viewing_range = range;
        let limit = self.sky.fog_distance;
        let edge = match range {
            4000.0 => " (the maximum)",
            20.0 => " (the minimum)",
            _ => "",
        };
        let but = if limit >= 0 && range > f32::from(limit) {
            format!(", but limited to {limit} by game or mod")
        } else {
            String::new()
        };
        self.status(format!("Viewing range changed to {range:.0}{edge}{but}"));
    }

    pub fn join_mod_channel(&mut self, channel: &str) {
        self.send(&ToServer::ModChannelJoin { channel: channel.to_owned() });
    }

    pub fn leave_mod_channel(&mut self, channel: &str) {
        self.send(&ToServer::ModChannelLeave { channel: channel.to_owned() });
    }

    pub fn send_mod_channel(&mut self, channel: &str, message: Vec<u8>) {
        self.send(&ToServer::ModChannelMessage { channel: channel.to_owned(), message });
    }

    /// Sounds started by the server that have ended here.
    pub fn sounds_removed(&mut self, ids: Vec<i32>) {
        if !ids.is_empty() {
            self.send(&ToServer::RemovedSounds(ids));
        }
    }

    /// A mesh from [`mesh_queue`](Self::mesh_queue) is finished, or was not needed.
    pub fn mesh_built(&mut self, job: &MeshJob) {
        if job.ack {
            self.got_blocks.push(job.block);
        }
    }

    // -- time --

    /// Advance by a frame. `now` is a clock that never goes back, `dtime` the seconds since
    /// the last call.
    pub fn frame(&mut self, now: Duration, dtime: f32, input: &Input) -> FrameOutput {
        let dtime = dtime.clamp(0.0, DTIME_LIMIT);
        self.media.poll_cache(&mut *self.cache);
        self.collect_media();
        self.chat.step(dtime);
        if self.phase == Phase::Playing {
            if let Some(message) = self.chat.take_due(now) {
                self.send(&ToServer::Chat { message });
            }
            self.play(dtime, input);
        }
        self.flush()
    }

    /// What has come out since the last frame. Only needed when no frames are drawn, such as
    /// after the connection has ended.
    pub fn flush(&mut self) -> FrameOutput {
        let blocks = std::mem::take(&mut self.got_blocks);
        for part in blocks.chunks(MAX_BLOCKS_PER_REPORT) {
            self.send(&ToServer::GotBlocks(part.to_vec()));
        }
        std::mem::take(&mut self.out)
    }

    fn play(&mut self, dtime: f32, input: &Input) {
        self.report_display(dtime);
        self.digger.update_timers(dtime);
        let wield_index = self.control(input, dtime);

        self.unload(dtime);
        self.clock.step(dtime);
        self.move_player(dtime);
        self.move_objects(dtime);
        self.position_timer += dtime;
        if self.position_timer >= self.login.send_interval {
            self.position_timer = 0.0;
            self.report_position();
        }
        if self.inventory.step(dtime, self.hold_inventory) {
            self.wield_dirty = true;
            self.event(GameEvent::InventoryChanged(InventoryLocation::CurrentPlayer));
        }

        self.update_camera(dtime);
        self.interact(input, dtime);
        self.hurt.step(dtime);

        if wield_index != self.inventory.wield_index() {
            self.inventory.set_wield_index(wield_index);
            self.wield_dirty = true;
            self.send(&ToServer::WieldIndex(wield_index));
        }
        if std::mem::take(&mut self.wield_dirty) {
            let animate = !std::mem::take(&mut self.skip_wield_animation);
            let (item, hand) = self.inventory.wielded();
            let shown = if item.is_empty() { hand } else { item };
            if self.wield.wield(&shown, animate) {
                self.event(GameEvent::WieldChanged);
            }
        }
        if let Some(change) = self.forms.refresh(&self.map) {
            self.form_changed(change);
        }
        self.touch_timer += dtime;
        if self.touch_timer > TOUCH_INTERVAL {
            self.touch_timer = 0.0;
            self.map.touch_in_range(self.view.position, self.view_range);
        }
        if !self.settings.build_meshes {
            self.mesh_queue.clear();
        }
        self.old_input = *input;
    }

    fn report_display(&mut self, dtime: f32) {
        if self.sent_display != Some(self.display) {
            self.sent_display = Some(self.display);
            self.display_timer = DISPLAY_DELAY;
        }
        if self.display_timer > 0.0 {
            self.display_timer -= dtime;
            if self.display_timer <= 0.0 {
                let d = self.display;
                self.send(&ToServer::UpdateClientInfo {
                    render_size: d.size,
                    gui_scaling: d.gui_scaling,
                    hud_scaling: d.hud_scaling,
                    max_formspec_size: d.max_formspec_size(),
                    touch_controls: d.touch,
                });
            }
        }
    }

    /// Turn input into movement. Returns the hotbar slot that is wanted now.
    fn control(&mut self, input: &Input, dtime: f32) -> u16 {
        if input.turn != glam::Vec2::ZERO {
            let front = self.camera_mode == CameraMode::ThirdFront;
            let down = if front { -input.turn.y } else { input.turn.y };
            self.look(self.player.yaw + input.turn.x, self.player.pitch + down);
        }

        if self.jump_taps.step(self.old_input.jump, input.jump, dtime)
            && self.settings.doubletap_jump
        {
            self.toggle_fly();
        }
        if let Some(what) = input.drop {
            self.drop_item(what);
        }

        let flying = self.is_flying();
        let old = self.player.control;
        let toggled = |on: bool, was: bool, key: bool, state: bool| match on {
            true => (key && !was) ^ state,
            false => key,
        };
        let (speed, direction) = input.stick.unwrap_or_default();
        let c = &mut self.player.control;
        c.up = input.up;
        c.down = input.down;
        c.left = input.left;
        c.right = input.right;
        c.aux1 =
            toggled(self.settings.toggle_aux1, self.old_input.aux1, input.aux1, old.aux1);
        let toggle_sneak = self.settings.toggle_sneak && !flying;
        c.sneak = toggled(toggle_sneak, self.old_input.sneak, input.sneak, old.sneak);
        c.zoom = input.zoom;
        c.dig = input.dig.down;
        c.place = input.place.down;
        c.movement_speed = speed.clamp(0.0, 1.0);
        c.movement_direction = direction;
        c.set_movement_from_keys();
        if self.settings.movement.continuous_forward && self.objects_received && !self.is_dead()
        {
            self.player.control.continue_forward();
        }
        self.player.control.jump = input.jump || self.player.autojump();
        self.player.control.yaw = self.player.yaw;
        self.player.control.pitch = self.player.pitch;

        let count = self.inventory.hotbar_count();
        let now = self.inventory.wield_index();
        if count == 0 {
            return now;
        }
        let slot = match input.hotbar_slot {
            Some(slot) if slot < count => slot,
            _ => (i32::from(now) + input.hotbar_step).rem_euclid(i32::from(count)) as u16,
        };
        // The hotbar may have become shorter.
        if input.hotbar_step == 0 && input.hotbar_slot.is_none() { now.min(count - 1) } else { slot }
    }

    /// Free movement is on and allowed.
    pub fn is_flying(&self) -> bool {
        self.settings.movement.free_move && self.has_privilege("fly")
    }

    /// Moving through walls is on and allowed.
    pub fn is_noclip(&self) -> bool {
        self.settings.movement.noclip && self.has_privilege("noclip")
    }

    pub fn is_dead(&self) -> bool {
        let immortal = |o: &ruanti_sim::objects::Object| {
            o.armor_groups.get("immortal").is_some_and(|&v| v != 0)
        };
        self.player.is_dead(self.objects.local().is_some_and(immortal))
    }

    fn unload(&mut self, dtime: f32) {
        self.unload_timer += dtime;
        if self.unload_timer < UNLOAD_INTERVAL {
            return;
        }
        self.unload_timer -= UNLOAD_INTERVAL;
        let limit = block_limit(self.settings.block_limit, self.settings.viewing_range);
        let timeout = self.settings.unload_timeout.max(0.0);
        let gone = self.map.unload(UNLOAD_INTERVAL, timeout, limit);
        for part in gone.chunks(MAX_BLOCKS_PER_REPORT) {
            self.send(&ToServer::DeletedBlocks(part.to_vec()));
        }
        if !gone.is_empty() {
            self.event(GameEvent::BlocksUnloaded(gone));
        }
    }

    fn move_player(&mut self, dtime: f32) {
        self.objects.set_player_box(&self.player);
        let ctx = PlayerContext {
            world: World { map: &self.map, defs: &self.nodes, objects: &self.objects },
            settings: self.settings.movement,
            privileges: MovePrivileges {
                fly: self.privileges.contains("fly"),
                fast: self.privileges.contains("fast"),
                noclip: self.privileges.contains("noclip"),
            },
            object: self.objects.player_object(),
        };
        for event in self.player.step(&ctx, dtime) {
            match event {
                PlayerEvent::Jumped => {
                    let sound = self.sounds.jump();
                    self.own_sound(sound);
                }
                PlayerEvent::RegainedGround => {
                    let sound = self.sounds.footstep();
                    self.own_sound(sound);
                }
                PlayerEvent::FallDamage(hp) => {
                    self.own_sound(Some(falling_damage_sound()));
                    self.send(&ToServer::Damage { hp });
                    self.damaged(hp, true);
                }
            }
        }
    }

    pub(crate) fn damaged(&mut self, amount: u16, effect: bool) {
        if effect {
            let max =
                self.objects.local().map_or(defaults::PLAYER_MAX_HP, |o| o.properties.hp_max);
            self.hurt.hurt(amount, self.player.hp, max);
            self.own_sound(Some(damage_sound()));
        }
        self.event(GameEvent::Damaged(amount));
    }

    fn own_sound(&mut self, sound: Option<ruanti_types::SoundSpec>) {
        if let Some(sound) = sound.filter(|s| !s.name.is_empty()) {
            self.event(GameEvent::LocalSound { sound, position: None });
        }
    }

    fn move_objects(&mut self, dtime: f32) {
        self.objects.set_first_person(self.camera_mode == CameraMode::First);
        let ctx = ObjectContext {
            map: &self.map,
            defs: &self.nodes,
            curve: &self.light_curve,
            bones: &*self.bones,
            player: &self.player,
            fast: self.settings.movement.fast_move && self.privileges.contains("fast"),
            free_move: self.settings.movement.free_move && self.privileges.contains("fly"),
        };
        for ObjectEvent::Footstep { sound, position } in self.objects.step(&ctx, dtime) {
            self.event(GameEvent::LocalSound { sound, position: Some(position * BS) });
        }
    }

    fn player_pos(&self) -> PlayerPos {
        let (p, c) = (&self.player, &self.player.control);
        PlayerPos {
            position: p.position(),
            speed: p.speed,
            pitch: p.pitch,
            yaw: p.yaw,
            keys: c.key_bits(),
            fov: self.view.fov_x.max(self.view.fov_y),
            wanted_range: self.view_range,
            camera_inverted: self.camera_mode == CameraMode::ThirdFront,
            movement_speed: c.movement_speed,
            movement_direction: c.movement_direction,
        }
    }

    fn report_position(&mut self) {
        if self.objects_received && self.is_dead() {
            return;
        }
        let pos = self.player_pos();
        let report = self.reporter.report(
            &self.player,
            pos.fov,
            pos.wanted_range,
            pos.camera_inverted,
        );
        if report.is_some() {
            self.send(&ToServer::PlayerPos(pos));
        }
    }

    fn update_camera(&mut self, dtime: f32) {
        self.camera.set_settings(CameraSettings {
            fov: self.settings.fov,
            view_bobbing_amount: self.settings.view_bobbing,
            viewing_range: self.settings.viewing_range,
        });
        let object = self.objects.player_object();
        self.view = self.camera.update(&CameraInput {
            map: &self.map,
            defs: &self.nodes,
            player: &self.player,
            parent_position: object.and_then(|o| o.attached_at),
            step_height: object.map_or(f32::INFINITY, |o| o.step_height),
            eye_offsets: self.eye_offsets,
            mode: self.camera_mode,
            hurt_tilt: self.hurt.camera_tilt(),
            bobbing: self.bobbing.phase,
            dtime,
            aspect: self.display.aspect(),
            unlimited_range: false,
        });
        self.view_range = self.view.view_range;
        if self.sky.fog_distance >= 0 {
            self.view_range = self.view_range.min(f32::from(self.sky.fog_distance));
        }

        let (item, hand) = self.inventory.wielded();
        let interval =
            tool_capabilities(&item, Some(&hand), &self.items).full_punch_interval;
        self.wield.arm_inertia = self.settings.arm_inertia;
        self.wield_pose = self.wield.pose(&WieldInput {
            yaw: self.player.yaw,
            camera_direction: self.view.direction,
            bobbing: self.bobbing.phase,
            swing: &self.swing,
            reload_ratio: tool_reload_ratio(self.digger.time_from_last_punch(), interval),
        });
        self.bobbing.follow(&self.player, self.is_flying());

        let ground = self.nodes.get(self.map.node(self.player.footstep_node()).content);
        let steps = self.objects.player_makes_footsteps();
        self.sounds.update(dtime, steps, ground.sound_footstep.clone());

        if self.wield.step(dtime) {
            self.event(GameEvent::WieldChanged);
        }
        if self.bobbing.step(dtime) {
            let sound = self.sounds.footstep();
            self.own_sound(sound);
        }
        if let Some(swing) = self.swing.step(dtime) {
            for sound in self.sounds.swing(swing) {
                self.own_sound(Some(sound));
            }
        }
    }

    /// Where the player's head is in the views from outside. The eyes in the head are what
    /// points at things there, not the camera.
    fn head_position(&self) -> Vec3 {
        let offset = match self.camera_mode {
            CameraMode::First => self.eye_offsets.first,
            CameraMode::Third => self.eye_offsets.third,
            CameraMode::ThirdFront => self.eye_offsets.third_front * Vec3::new(1.0, 1.0, -1.0),
        };
        let attached = self.objects.player_object().and_then(|o| o.attached_at);
        let body = Rotation::from_euler(Vec3::new(0.0, -self.player.yaw, 0.0));
        let eye = self.player.eye_offset() + offset - Vec3::Y * self.hurt.camera_tilt();
        attached.unwrap_or(self.player.position()) + body.rotate(eye)
    }

    // -- digging and placing --

    fn point(&self) -> PointedThing {
        let (item, hand) = self.inventory.wielded();
        let tool = if item.is_empty() { &hand } else { &item };
        let def = inventory::definition(tool, &self.items);
        let (start, range) = match self.camera_mode {
            CameraMode::Third => {
                (self.head_position(), tool_range(tool, &hand, &self.items))
            }
            // Nothing in front of the player can be reached backwards.
            CameraMode::ThirdFront => (self.head_position(), 0.0),
            _ => (self.view.position, tool_range(tool, &hand, &self.items)),
        };
        let line = Line { start, end: start + self.view.direction * BS * range };
        let pointabilities = def.pointabilities.as_ref();
        let objects = if self.digger.points_at_objects() {
            self.objects.pointed(&line, pointabilities)
        } else {
            Vec::new()
        };
        let pointing = Pointing {
            map: &self.map,
            defs: &self.nodes,
            reach: &self.reach,
            liquids_pointable: def.liquids_pointable,
            pointabilities,
        };
        point(&pointing, &line, objects)
    }

    fn interact(&mut self, input: &Input, dtime: f32) {
        self.pointed = self.point();
        self.infotext = match &self.pointed {
            PointedThing::Nothing => String::new(),
            PointedThing::Node { under, .. } => node_infotext(&self.map, &self.nodes, *under),
            PointedThing::Object { id, .. } => {
                self.objects.get(*id).map_or(String::new(), |o| o.properties.infotext.clone())
            }
        };

        // A key may be let go while a menu hides that from us.
        let button = |b: Button, was: bool| Button {
            down: b.down,
            pressed: b.pressed || (b.down && !was),
            released: b.released || (!b.down && was),
        };
        let dig = button(input.dig, self.old_dig);
        let place = button(input.place, self.old_place);
        (self.old_dig, self.old_place) = (dig.down, place.down);

        let (item, hand) = self.inventory.wielded();
        let noclip = self.is_noclip();
        let mut ctx = DigContext {
            map: &mut self.map,
            nodes: &self.nodes,
            items: &self.items,
            player: &self.player,
            wielded: &item,
            hand: &hand,
            settings: &self.settings.dig,
            can_interact: self.privileges.contains("interact"),
            noclip,
        };
        let sneak = self.player.control.sneak;
        let events = self.digger.step(&mut ctx, self.pointed.clone(), dig, place, sneak, dtime);
        self.sounds.dig = self.digger.sounds.dig.clone();
        self.sounds.item_use = self.digger.sounds.item_use.clone();
        self.sounds.place = self.digger.sounds.place.clone();
        for event in events {
            self.dig_event(event, &item, &hand);
        }
    }

    fn dig_event(
        &mut self,
        event: DigEvent,
        item: &ruanti_types::ItemStack,
        hand: &ruanti_types::ItemStack,
    ) {
        match event {
            DigEvent::Interact(action, pointed) => {
                let action = match action {
                    Interaction::StartDigging => InteractAction::StartDigging,
                    Interaction::StopDigging => InteractAction::StopDigging,
                    Interaction::DiggingCompleted => InteractAction::DiggingCompleted,
                    Interaction::Place => InteractAction::Place,
                    Interaction::Use => InteractAction::Use,
                    Interaction::Activate => InteractAction::Activate,
                };
                let wield_index = self.inventory.wield_index();
                let pos = self.player_pos();
                self.send(&ToServer::Interact { action, wield_index, pointed, pos });
            }
            DigEvent::PunchObject { id, time_from_last_punch } => {
                let tool = tool_capabilities(item, Some(hand), &self.items);
                let wielded = if item.is_empty() { hand } else { item };
                let smoke = self.objects.punch(id, &tool, wielded, time_from_last_punch);
                self.out.events.extend(smoke.map(GameEvent::Smoke));
            }
            DigEvent::Crack(crack) => {
                let (level, at) = match crack {
                    Some((level, at)) => (i32::from(level), at),
                    None => (-1, I16Vec3::ZERO),
                };
                self.crack.set(&self.map, &mut self.mesh_queue, level, at);
            }
            DigEvent::Changed(blocks) => self.nodes_changed(blocks),
            DigEvent::Swing(swing) => self.swing.start(swing),
            DigEvent::Crumb(at, node) => self.event(GameEvent::NodeCrumb(at, node)),
            DigEvent::Dug(at, node) => {
                self.own_sound(Some(self.nodes.get(node.content).sound_dug.clone()));
                self.event(GameEvent::NodeDug(at, node));
            }
            DigEvent::Placed(..) => {}
            DigEvent::OpenNodeFormspec { position, formspec } => {
                let change = self.forms.show_node(position, formspec);
                self.form_changed(change);
            }
        }
    }

    /// Nodes in these blocks are different now, and it should be seen at once.
    pub(crate) fn nodes_changed(&mut self, blocks: Vec<I16Vec3>) {
        if blocks.is_empty() {
            return;
        }
        let smooth = self.settings.smooth_lighting;
        for &block in &blocks {
            self.mesh_queue.add_with_neighbors(&self.map, block, false, true, smooth);
        }
        self.event(GameEvent::BlocksChanged(blocks));
    }

    /// Light on the wielded item: day and night brightness, to be mixed by
    /// `light::final_color_blend`.
    pub fn hand_light(&self) -> ruanti_types::Color {
        let node = self.map.node(self.player.light_node());
        let (day, night) = self.light_curve.interior(node, &self.nodes, 0);
        light::encode_light(day, night, 0)
    }

    pub(crate) fn denied(&mut self, denied: AccessDenied) {
        self.event(GameEvent::AccessDenied(denied));
    }

    /// Velocity of the listener for sounds, in BS space.
    pub fn listener_velocity(&self) -> Vec3 {
        let parent = self.objects.local().and_then(|o| self.objects.parent(o.id));
        parent.map_or(self.player.speed, |p| p.velocity)
    }
}

/// The action in the terms of the prediction, unless a slot number makes no sense.
fn predictable(action: &InventoryAction) -> Option<inventory::InventoryAction> {
    use inventory::InventoryAction as Predicted;
    let slot = |i: i16| usize::try_from(i).ok();
    Some(match action.clone() {
        InventoryAction::Move { count, from, from_list, from_index, to, to_list, to_index } => {
            let from_slot = slot(from_index)?;
            let to_slot = match to_index {
                Some(i) => Some(slot(i)?),
                None => None,
            };
            Predicted::Move { count, from, from_list, from_slot, to, to_list, to_slot }
        }
        InventoryAction::Drop { count, from, from_list, from_index } => {
            Predicted::Drop { count, from, from_list, from_slot: slot(from_index)? }
        }
        InventoryAction::Craft { count, inventory } => Predicted::Craft { count, at: inventory },
    })
}
