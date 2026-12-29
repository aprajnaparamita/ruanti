//! What each packet from the server does (`clientpackethandler.cpp`).
use crate::events::GameEvent;
use crate::game::{Game, LateChange, PendingBlock, Phase};
use glam::I16Vec3;
use log::{debug, info, warn};
use ruanti_fx::EyeOffsets;
use ruanti_proto::{
    Error, HudParam, ObjectMessage, PlayerListKind, ToClient, TrackId, normalize_stack,
    parse_block,
};
use ruanti_sim::animation::{Animation, BoneTarget, LocalAnimations, Track};
use ruanti_sim::collision::ObjectId;
use ruanti_sim::defaults;
use ruanti_sim::light_update::update_lighting;
use ruanti_sim::map::block_pos;
use ruanti_sim::objects::{Attachment, ObjectInit, ObjectMotion};
use ruanti_types::{
    Inventory, InventoryLocation, ItemDefs, MapBlock, MapNode, hud_flags,
};
use std::sync::Arc;

/// The most slots a hotbar can have.
const MAX_HOTBAR: i32 = 32;

impl Game {
    /// Take in one packet from the server.
    pub fn packet(&mut self, command: u16, payload: &[u8]) {
        *self.stats.packets.entry(command).or_default() += 1;
        match ToClient::parse(command, payload, self.login.protocol_version) {
            Ok(packet) => self.handle(packet),
            Err(Error::UnknownCommand(_)) => {
                if self.stats.unknown_commands.insert(command) {
                    warn!("ignoring unknown packet {command:#x}");
                }
            }
            Err(e) => {
                self.stats.broken += 1;
                warn!("cannot read packet {command:#x} of {} bytes: {e}", payload.len());
            }
        }
    }

    pub(crate) fn handle(&mut self, packet: ToClient) {
        match packet {
            // The session layer deals with these.
            ToClient::Hello { .. }
            | ToClient::AuthAccept { .. }
            | ToClient::AcceptSudoMode
            | ToClient::DenySudoMode
            | ToClient::SrpBytesSB { .. } => {
                debug!("a packet for the session layer reached the game");
            }
            ToClient::AccessDenied(denied) => self.denied(denied),

            ToClient::ItemDefs(defs) => {
                info!("{} item definitions", defs.items.len());
                self.items = Arc::from(defs);
                self.has_items = true;
                self.check_content();
            }
            ToClient::NodeDefs(defs) => {
                info!("{} node definitions", defs.iter().count());
                self.nodes = Arc::from(defs);
                self.has_nodes = true;
                self.check_content();
            }
            ToClient::AnnounceMedia { files, remote_servers } => {
                let web = self.settings.enable_remote_media;
                let servers = if web { remote_servers } else { Vec::new() };
                self.media.announce(files, servers, &mut *self.cache);
                self.collect_media();
            }
            ToClient::Media { num_bunches, bunch, files } => {
                debug!("media bunch {bunch} of {num_bunches}: {} files", files.len());
                self.media.receive(files, &mut *self.cache);
                self.collect_media();
            }
            ToClient::MediaPush(push) => {
                self.media.push(push, &mut *self.cache);
                self.collect_media();
            }

            ToClient::BlockData { pos, data } => self.encoded_block(pos, data),
            ToClient::AddNode { pos, node, keep_metadata } => {
                self.change_node(pos, Some(node), keep_metadata);
            }
            ToClient::RemoveNode { pos } => self.change_node(pos, None, false),
            ToClient::NodeMetaChanged(metas) => {
                for (at, mut meta) in metas {
                    normalize(&mut meta.inventory, &self.items);
                    if let Some(pending) = self.pending_blocks.get_mut(&block_pos(at)) {
                        pending.changes.push(LateChange::Meta(at, meta.clone()));
                    }
                    if self.map.set_meta(at, meta) {
                        let at = InventoryLocation::NodeMeta(at);
                        self.event(GameEvent::InventoryChanged(at));
                    }
                }
            }

            ToClient::Objects { removed, added } => {
                for id in removed {
                    if self.objects.remove(id) {
                        self.event(GameEvent::ObjectRemoved(id));
                    }
                }
                for object in added {
                    self.add_object(object);
                }
                self.objects_received = true;
            }
            ToClient::ObjectMessages(messages) => {
                for (id, message) in messages {
                    self.object_message(id, message);
                }
            }

            ToClient::Hp { hp, damage_effect } => {
                let old = std::mem::replace(&mut self.player.hp, hp);
                if hp < old {
                    self.damaged(old - hp, damage_effect);
                }
            }
            ToClient::Breath(breath) => self.player.breath = breath,
            ToClient::MovePlayer { position, pitch, yaw } => {
                self.player.set_position(position);
                self.look(yaw, pitch);
                self.event(GameEvent::Teleported);
            }
            ToClient::MovePlayerRel { added } => self.player.add_position(added),
            ToClient::PlayerSpeed { added } => self.player.add_velocity(added),
            ToClient::Movement(movement) => self.player.set_movement(movement),
            ToClient::Fov { fov, is_multiplier, transition_time } => {
                self.camera.set_fov(fov, is_multiplier, transition_time);
            }
            ToClient::Camera(mode) => {
                self.allowed_camera = mode;
                self.obey_camera();
            }
            ToClient::EyeOffset { first, third, third_front } => {
                self.eye_offsets = EyeOffsets { first, third, third_front };
            }
            ToClient::LocalPlayerAnimations { ranges, speed } => {
                self.objects.set_local_animations(LocalAnimations { ranges, speed });
            }
            ToClient::DeathScreen => {
                let change = self.forms.show_death_screen();
                self.form_changed(change);
            }

            ToClient::Inventory { update, skip_wield_animation } => {
                let mut inventory = self.inventory.current.clone();
                update.apply(&mut inventory, Some(&self.items));
                self.inventory.set_from_server(inventory);
                self.skip_wield_animation |= skip_wield_animation;
                self.wield_dirty = true;
                let at = InventoryLocation::CurrentPlayer;
                self.event(GameEvent::InventoryChanged(at));
            }
            ToClient::DetachedInventory { name, update: Some(update) } => {
                let inventory = self.detached.entry(name.clone()).or_default();
                update.apply(inventory, Some(&self.items));
                self.event(GameEvent::InventoryChanged(InventoryLocation::Detached(name)));
            }
            ToClient::DetachedInventory { name, update: None } => {
                if self.detached.remove(&name).is_some() {
                    self.event(GameEvent::DetachedInventoryRemoved(name));
                }
            }
            ToClient::Privileges(names) => {
                self.privileges = names.into_iter().collect();
                self.event(GameEvent::PrivilegesChanged);
            }
            ToClient::CsmRestrictions { flags, node_range } => {
                self.csm_restrictions = (flags, node_range);
            }

            ToClient::InventoryFormspec(formspec) => self.forms.set_inventory(formspec),
            ToClient::FormspecPrepend(formspec) => {
                self.forms.prepend = formspec;
                self.event(GameEvent::FormPrependChanged);
            }
            ToClient::ShowFormspec { formspec, name } => {
                // The player's own inventory needs the player to be there.
                if name.is_empty() && !formspec.is_empty() && self.objects.local().is_none() {
                    return;
                }
                if let Some(change) = self.forms.show_from_server(name, formspec) {
                    self.form_changed(change);
                }
            }

            ToClient::PlaySound(sound) => self.event(GameEvent::PlaySound(Box::new(sound))),
            ToClient::StopSound { id } => self.event(GameEvent::StopSound(id)),
            ToClient::FadeSound { id, step, gain } => {
                self.event(GameEvent::FadeSound { id, step, gain });
            }
            ToClient::SpawnParticles(particles) => {
                let events = particles.into_iter().map(Box::new).map(GameEvent::SpawnParticle);
                self.out.events.extend(events);
            }
            ToClient::AddParticleSpawner(spawner) => {
                self.event(GameEvent::AddParticleSpawner(spawner));
            }
            ToClient::DeleteParticleSpawner { id } => {
                self.event(GameEvent::RemoveParticleSpawner(id));
            }

            ToClient::HudAdd { id, element } => {
                if let std::collections::btree_map::Entry::Vacant(e) = self.hud.entry(id) {
                    e.insert(*element);
                    self.event(GameEvent::HudAdded(id));
                }
            }
            ToClient::HudRemove { id } => {
                if self.hud.remove(&id).is_some() {
                    self.event(GameEvent::HudRemoved(id));
                }
            }
            ToClient::HudChange { id, change } => {
                if let Some(element) = self.hud.get_mut(&id) {
                    change.apply(element);
                    self.event(GameEvent::HudChanged(id));
                }
            }
            ToClient::HudSetFlags { flags, mask } => {
                let radar = self.hud_flags & hud_flags::MINIMAP_RADAR != 0;
                self.hud_flags = (self.hud_flags & !mask) | flags;
                if radar {
                    self.minimap.leave_radar(self.hud_flags);
                }
                self.event(GameEvent::HudSettingsChanged);
            }
            ToClient::HudSetParam(param) => {
                match param {
                    HudParam::HotbarItemCount(count @ 1..=MAX_HOTBAR) => {
                        self.inventory.hotbar_size = count as u16;
                    }
                    HudParam::HotbarImage(name) => self.hotbar_image = name,
                    HudParam::HotbarSelectedImage(name) => self.hotbar_selected_image = name,
                    HudParam::HotbarItemCount(_) | HudParam::Unknown(_) => return,
                }
                self.event(GameEvent::HudSettingsChanged);
            }
            ToClient::MinimapModes { selected, modes } => {
                self.minimap.set_modes(modes, selected);
                self.event(GameEvent::MinimapChanged);
            }

            ToClient::TimeOfDay { time, speed } => self.clock.set(time, speed),
            ToClient::OverrideDayNightRatio(ratio) => {
                let ratio = ratio.map(|r| (r.clamp(0.0, 1.0) * 1000.0) as u32);
                self.clock.set_ratio_override(ratio);
            }
            ToClient::SetSky { sky, legacy_show_bodies } => {
                self.sky = *sky;
                self.event(GameEvent::SkyChanged);
                if let Some(visible) = legacy_show_bodies {
                    self.sun = defaults::sun();
                    self.sun.visible = visible;
                    self.sun.sunrise_visible = visible;
                    self.moon = defaults::moon();
                    self.moon.visible = visible;
                    self.stars = defaults::stars();
                    self.stars.visible = visible;
                    self.event(GameEvent::SunChanged);
                    self.event(GameEvent::MoonChanged);
                    self.event(GameEvent::StarsChanged);
                }
            }
            ToClient::SetSun(sun) => {
                self.sun = sun;
                self.event(GameEvent::SunChanged);
            }
            ToClient::SetMoon(moon) => {
                self.moon = moon;
                self.event(GameEvent::MoonChanged);
            }
            ToClient::SetStars(stars) => {
                self.stars = stars;
                self.event(GameEvent::StarsChanged);
            }
            ToClient::CloudParams(clouds) => {
                self.clouds = clouds;
                self.event(GameEvent::CloudsChanged);
            }
            ToClient::SetLighting(lighting) => {
                self.lighting = lighting;
                self.event(GameEvent::LightingChanged);
            }

            ToClient::Chat(message) => {
                self.chat.receive(message);
                self.event(GameEvent::Chat);
            }
            ToClient::PlayerList { kind, names } => {
                match kind {
                    PlayerListKind::Init | PlayerListKind::Add => self.players.extend(names),
                    PlayerListKind::Remove => {
                        names.iter().for_each(|n| {
                            self.players.remove(n);
                        });
                    }
                }
                self.event(GameEvent::PlayerListChanged);
            }
            ToClient::ModChannelMessage { channel, sender, message } => {
                self.event(GameEvent::ModChannelMessage { channel, sender, message });
            }
            ToClient::ModChannelSignal { channel, signal } => {
                self.event(GameEvent::ModChannelSignal { channel, signal });
            }
        }
    }

    // -- blocks --

    fn encoded_block(&mut self, position: I16Vec3, data: Vec<u8>) {
        if !self.settings.decode_blocks_elsewhere {
            let block = parse_block(&data, self.login.serialization_version);
            self.block(position, block);
            return;
        }
        self.next_ticket += 1;
        let ticket = self.next_ticket;
        // A newer version makes the one being decoded worthless.
        self.pending_blocks.insert(position, PendingBlock { ticket, changes: Vec::new() });
        self.event(GameEvent::EncodedBlock { position, ticket, data });
    }

    /// Take in a block that the caller got and decoded in place of its packet, for example in the
    /// worker that holds the session. It must come in order with the packets around it.
    pub fn decoded_block(&mut self, position: I16Vec3, block: MapBlock) {
        // Whatever is still being decoded for this place is older.
        self.pending_blocks.remove(&position);
        self.block(position, Ok(block));
    }

    /// A block from `GameEvent::EncodedBlock` is decoded. Order does not matter.
    pub fn block_decoded(
        &mut self,
        position: I16Vec3,
        ticket: u64,
        block: Result<MapBlock, Error>,
    ) {
        if self.pending_blocks.get(&position).is_none_or(|p| p.ticket != ticket) {
            return;
        }
        let Some(pending) = self.pending_blocks.remove(&position) else { return };
        if !self.block(position, block) {
            return;
        }
        for change in pending.changes {
            match change {
                LateChange::Node { at, node, keep_metadata, .. } if block_pos(at) == position => {
                    self.set_node(at, node, keep_metadata);
                }
                // The neighbour has it already, but its light has to reach this block.
                LateChange::Node { at, before, .. } => {
                    let blocks = update_lighting(&mut self.map, &self.nodes, &[(at, before)]);
                    self.nodes_changed(blocks);
                }
                LateChange::Meta(at, meta) => {
                    self.map.set_meta(at, meta);
                }
            }
        }
    }

    fn block(&mut self, position: I16Vec3, block: Result<MapBlock, Error>) -> bool {
        let mut block = match block {
            Ok(block) => block,
            Err(e) => {
                self.stats.broken += 1;
                warn!("cannot read the block at {position}: {e}");
                return false;
            }
        };
        for meta in block.meta.values_mut() {
            normalize(&mut meta.inventory, &self.items);
        }
        self.map.insert_block(position, block);
        if self.settings.build_meshes {
            let smooth = self.settings.smooth_lighting;
            self.mesh_queue.add_with_neighbors(&self.map, position, true, false, smooth);
        } else {
            self.got_blocks.push(position);
        }
        self.event(GameEvent::BlockLoaded(position));
        true
    }

    #[cfg(test)]
    pub(crate) fn block_loaded_for_test(&mut self, position: I16Vec3) {
        self.block(position, Ok(crate::tests::block_of(MapNode::new(1))));
    }

    fn change_node(&mut self, at: I16Vec3, node: Option<MapNode>, keep_metadata: bool) {
        let before = self.map.node(at);
        if !self.pending_blocks.is_empty() {
            let block = block_pos(at);
            for x in -1..=1 {
                for y in -1..=1 {
                    for z in -1..=1 {
                        let near = block.wrapping_add(I16Vec3::new(x, y, z));
                        if let Some(pending) = self.pending_blocks.get_mut(&near) {
                            let change = LateChange::Node { at, node, keep_metadata, before };
                            pending.changes.push(change);
                        }
                    }
                }
            }
        }
        self.set_node(at, node, keep_metadata);
    }

    fn set_node(&mut self, at: I16Vec3, node: Option<MapNode>, keep_metadata: bool) {
        let blocks = match node {
            Some(node) => self.map.add_node(&self.nodes, at, node, keep_metadata),
            None => self.map.remove_node(&self.nodes, at),
        };
        self.nodes_changed(blocks);
    }

    // -- objects --

    fn add_object(&mut self, init: ruanti_proto::ObjectInit) {
        let ruanti_proto::ObjectInit { name, is_player, id, position, rotation, hp, messages } =
            init;
        let init = ObjectInit { id, name, is_player, position, rotation, hp };
        if self.objects.add(init).is_none() {
            warn!("the server added object {id}, which cannot be or exists");
            return;
        }
        for message in messages {
            self.object_message(id, message);
        }
        self.event(GameEvent::ObjectAdded(id));
    }

    fn object_message(&mut self, id: ObjectId, message: ObjectMessage) {
        let Some(object) = self.objects.get_mut(id) else {
            debug!("message for unknown object {id}");
            return;
        };
        let is_local = object.is_local;
        match message {
            ObjectMessage::SetProperties { properties, minimap_sent } => {
                object.set_properties(*properties, minimap_sent);
                if is_local {
                    self.objects.apply_to_player(&mut self.player);
                }
            }
            ObjectMessage::UpdatePosition {
                position,
                velocity,
                acceleration,
                rotation,
                interpolate,
                is_end_position,
                update_interval,
            } => {
                let motion = ObjectMotion {
                    position,
                    velocity,
                    acceleration,
                    rotation,
                    interpolate,
                    is_end: is_end_position,
                    interval: update_interval,
                };
                self.objects.set_motion(id, &motion);
            }
            ObjectMessage::SetTextureMod(modifier) => object.set_texture_modifier(modifier),
            ObjectMessage::SetSprite {
                base,
                num_frames,
                frame_length,
                select_horiz_by_yaw_pitch,
            } => object.set_sprite(base, num_frames, frame_length, select_horiz_by_yaw_pitch),
            ObjectMessage::Punched { hp } => {
                let smoke = self.objects.set_hp(id, hp);
                if is_local {
                    self.player.hp = hp;
                }
                self.out.events.extend(smoke.map(GameEvent::Smoke));
            }
            ObjectMessage::ArmorGroups(groups) => object.armor_groups = groups,
            ObjectMessage::SetAnimation {
                range,
                fps,
                blend,
                looped,
                track: number,
                priority,
                cur_frame,
            } => {
                let mut animation = Animation::new(range, fps, cur_frame);
                animation.looped = looped;
                animation.priority = priority;
                animation.blend_duration = blend;
                object.set_animation(track(number), animation);
            }
            ObjectMessage::SetAnimationSpeed { fps, track: number } => {
                object.set_animation_speed(track(number), fps);
            }
            ObjectMessage::StopAnimation { track: number } => {
                object.stop_animation(track(number));
            }
            ObjectMessage::SetBone {
                bone,
                position,
                rotation,
                scale,
                position_interp,
                rotation_interp,
                scale_interp,
                position_absolute,
                rotation_absolute,
                scale_absolute,
            } => {
                let target = BoneTarget {
                    position,
                    rotation,
                    scale,
                    durations: [position_interp, rotation_interp, scale_interp],
                    absolute: [position_absolute, rotation_absolute, scale_absolute],
                };
                object.set_bone(bone, &target);
            }
            ObjectMessage::AttachTo { parent, bone, position, rotation, force_visible } => {
                let attachment = Attachment { parent, bone, position, rotation };
                self.objects.attach(id, attachment, force_visible);
            }
            ObjectMessage::PhysicsOverride(physics) => {
                if is_local {
                    self.player.physics = physics;
                }
            }
            // The child brings its own attachment message.
            ObjectMessage::SpawnInfant { .. } | ObjectMessage::Obsolete => {}
            ObjectMessage::Unknown(kind) => {
                debug!("ignoring object message of unknown kind {kind}");
            }
        }
    }

    /// Whether the world is there: the player's object, and the ground around them.
    pub fn is_in_world(&self) -> bool {
        self.phase == Phase::Playing
            && self.objects.local().is_some()
            && ruanti_sim::player::is_loaded_at(&self.map, self.player.position())
    }
}

fn track(id: TrackId) -> Track {
    match id {
        TrackId::Number(n) => Track::Number(n),
        TrackId::Name(name) => Track::Name(name),
    }
}

/// Items in nodes come with old names now and then.
fn normalize(inventory: &mut Inventory, defs: &ItemDefs) {
    for list in &mut inventory.lists {
        list.items.iter_mut().for_each(|stack| normalize_stack(stack, defs));
    }
}
