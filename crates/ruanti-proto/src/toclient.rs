//! Packets from the server.
use crate::block::parse_node_metas;
use crate::compress::{self, MAX_LARGE, MAX_SMALL};
use crate::item::{InventoryUpdate, parse_item_defs};
use crate::nodedef::parse_node_defs;
use crate::object::{OBJECT_TYPE_GENERIC, ObjectInit, ObjectMessage};
use crate::particle::{parse_particle, parse_particle_spawner};
use crate::read::lossy;
use crate::{Error, Reader, Result};
use glam::IVec2;
use ruanti_types::*;
use std::collections::HashMap;

/// Authentication methods, as bits of the masks in `Hello` and `AuthAccept`.
pub mod auth {
    pub const LEGACY_PASSWORD: u32 = 1 << 0;
    pub const SRP: u32 = 1 << 1;
    pub const FIRST_SRP: u32 = 1 << 2;
}

/// Bits of `ToClient::CsmRestrictions::flags`.
pub mod csm {
    pub const LOAD_CLIENT_MODS: u64 = 1 << 0;
    pub const CHAT_MESSAGES: u64 = 1 << 1;
    pub const READ_ITEMDEFS: u64 = 1 << 2;
    pub const READ_NODEDEFS: u64 = 1 << 3;
    pub const LOOKUP_NODES: u64 = 1 << 4;
    pub const READ_PLAYERINFO: u64 = 1 << 5;
}

wire_enum! { pub enum ChatKind { Raw = 0, Normal = 1, Announce = 2, System = 3 } }
wire_enum! { pub enum SoundLocation { Local = 0, Position = 1, Object = 2 } }
wire_enum! { pub enum CameraMode { Any = 0, First = 1, Third = 2, ThirdFront = 3 } }
wire_enum! { pub enum PlayerListKind { Init = 0, Add = 1, Remove = 2 } }

#[derive(Clone, Debug, PartialEq)]
pub enum ToClient {
    Hello {
        /// Serialization version to use for map blocks.
        ser_version: u8,
        protocol: u16,
        /// See [`auth`].
        auth_methods: u32,
    },
    AuthAccept {
        map_seed: u64,
        /// Seconds between position updates.
        send_interval: f32,
        sudo_auth_methods: u32,
    },
    AcceptSudoMode,
    DenySudoMode,
    AccessDenied(AccessDenied),
    /// Still packed, so that decoding can be delayed or done elsewhere: see
    /// [`parse_block`](crate::parse_block).
    BlockData {
        pos: I16Vec3,
        data: Vec<u8>,
    },
    AddNode {
        pos: I16Vec3,
        node: MapNode,
        keep_metadata: bool,
    },
    RemoveNode {
        pos: I16Vec3,
    },
    Inventory {
        update: InventoryUpdate,
        skip_wield_animation: bool,
    },
    TimeOfDay {
        /// 0 to 23999.
        time: u16,
        speed: f32,
    },
    CsmRestrictions {
        /// See [`csm`].
        flags: u64,
        node_range: u32,
    },
    PlayerSpeed {
        added: Vec3,
    },
    MediaPush(MediaPush),
    Chat(ChatMessage),
    Objects {
        removed: Vec<u16>,
        added: Vec<ObjectInit>,
    },
    ObjectMessages(Vec<(u16, ObjectMessage)>),
    Hp {
        hp: u16,
        damage_effect: bool,
    },
    Breath(u16),
    MovePlayer {
        /// BS space.
        position: Vec3,
        /// Degrees.
        pitch: f32,
        yaw: f32,
    },
    MovePlayerRel {
        added: Vec3,
    },
    Fov {
        /// Degrees, or a factor if `is_multiplier`. Zero removes the override.
        fov: f32,
        is_multiplier: bool,
        transition_time: f32,
    },
    /// Only from servers before 5.10; newer ones send a formspec.
    DeathScreen,
    Media {
        num_bunches: u16,
        bunch: u16,
        files: Vec<MediaFile>,
    },
    AnnounceMedia {
        files: Vec<MediaAnnounce>,
        remote_servers: Vec<String>,
    },
    NodeDefs(Box<NodeDefs>),
    ItemDefs(Box<ItemDefs>),
    PlaySound(PlaySound),
    StopSound {
        id: i32,
    },
    FadeSound {
        id: i32,
        step: f32,
        gain: f32,
    },
    Privileges(Vec<String>),
    InventoryFormspec(String),
    FormspecPrepend(String),
    /// An empty formspec closes the form.
    ShowFormspec {
        formspec: String,
        name: String,
    },
    DetachedInventory {
        name: String,
        /// `None` removes the inventory.
        update: Option<InventoryUpdate>,
    },
    Movement(Movement),
    SpawnParticles(Vec<Particle>),
    AddParticleSpawner(Box<ParticleSpawner>),
    DeleteParticleSpawner {
        id: u32,
    },
    Camera(CameraMode),
    HudAdd {
        id: u32,
        element: Box<HudElement>,
    },
    HudRemove {
        id: u32,
    },
    HudChange {
        id: u32,
        change: HudChange,
    },
    HudSetFlags {
        flags: u32,
        mask: u32,
    },
    HudSetParam(HudParam),
    SetSky {
        sky: Box<SkyParams>,
        /// Servers before protocol 39 have no packets for sun, moon and stars. This says
        /// whether to show them, with their default looks. `None` means leave them alone.
        legacy_show_bodies: Option<bool>,
    },
    SetSun(SunParams),
    SetMoon(MoonParams),
    SetStars(StarParams),
    CloudParams(CloudParams),
    /// `None` ends the override.
    OverrideDayNightRatio(Option<f32>),
    LocalPlayerAnimations {
        /// First and last frame of: stand, walk, dig, walk and dig.
        ranges: [Vec2; 4],
        speed: f32,
    },
    EyeOffset {
        first: Vec3,
        third: Vec3,
        third_front: Vec3,
    },
    PlayerList {
        kind: PlayerListKind,
        names: Vec<String>,
    },
    ModChannelMessage {
        channel: String,
        sender: String,
        message: Vec<u8>,
    },
    ModChannelSignal {
        channel: String,
        signal: ModChannelSignal,
    },
    /// By world position.
    NodeMetaChanged(HashMap<I16Vec3, NodeMeta>),
    SrpBytesSB {
        salt: Vec<u8>,
        b: Vec<u8>,
    },
    MinimapModes {
        /// Index of the mode to switch to.
        selected: u16,
        modes: Vec<MinimapMode>,
    },
    SetLighting(Lighting),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccessDenied {
    /// `None` in the legacy packet, which only has text.
    pub code: Option<u8>,
    /// The server's own words; may be empty.
    pub reason: String,
    pub reconnect: bool,
}

impl AccessDenied {
    /// Text for the player: the given reason, or the standard one for the code.
    pub fn message(&self) -> &str {
        if !self.reason.is_empty() {
            return &self.reason;
        }
        match self.code {
            Some(0) => "Invalid password",
            Some(1) => {
                "Your client sent something the server didn't expect.  Try reconnecting or \
                 updating your client."
            }
            Some(2) => "The server is running in singleplayer mode.  You cannot connect.",
            Some(3) => {
                "Your client's version is not supported.\nPlease contact the server administrator."
            }
            Some(4) => "Player name contains disallowed characters",
            Some(5) => "Player name not allowed",
            Some(6) => "Too many users",
            Some(7) => "Empty passwords are disallowed.  Set a password and try again.",
            Some(8) => {
                "Another client is connected with this name.  If your client closed \
                 unexpectedly, try again in a minute."
            }
            Some(9) => "Internal server error",
            Some(11) => "Server shutting down",
            Some(12) => {
                "The server has experienced an internal error.  You will now be disconnected."
            }
            Some(10) | None => "",
            Some(_) => "Unknown disconnect reason.",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChatMessage {
    pub kind: ChatKind,
    pub sender: String,
    pub message: String,
    /// Unix time.
    pub timestamp: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaFile {
    pub name: String,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaAnnounce {
    pub name: String,
    pub sha1: [u8; 20],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaPush {
    pub name: String,
    pub sha1: [u8; 20],
    /// Whether the file may be stored for later sessions.
    pub cached: bool,
    pub source: MediaPushSource,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MediaPushSource {
    /// Fetch the file, then confirm with `ToServer::HaveMedia`.
    Token(u32),
    /// Before protocol 40 the file was in the packet. Its hash is not checked here.
    Data(Vec<u8>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlaySound {
    pub id: i32,
    pub spec: SoundSpec,
    pub location: SoundLocation,
    /// BS space. Also set for sounds attached to an object.
    pub position: Vec3,
    pub object: u16,
    /// The server does not track this sound: `id` is meaningless.
    pub ephemeral: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum HudChange {
    Pos(Vec2),
    Name(String),
    Scale(Vec2),
    Text(String),
    Number(u32),
    Item(u32),
    Dir(u32),
    Align(Vec2),
    Offset(Vec2),
    WorldPos(Vec3),
    Size(Vec2),
    ZIndex(i16),
    Text2(String),
    Style(u32),
    Hideable(bool),
    /// From a newer server. Has no effect.
    Unknown(u8),
}

impl HudChange {
    pub fn apply(self, e: &mut HudElement) {
        match self {
            HudChange::Pos(v) => e.pos = v,
            HudChange::Name(v) => e.name = v,
            HudChange::Scale(v) => e.scale = v,
            HudChange::Text(v) => e.text = v,
            HudChange::Number(v) => e.number = v,
            HudChange::Item(v) => e.item = v,
            HudChange::Dir(v) => e.dir = v,
            HudChange::Align(v) => e.align = v,
            HudChange::Offset(v) => e.offset = v,
            HudChange::WorldPos(v) => e.world_pos = v,
            HudChange::Size(v) => e.size = v,
            HudChange::ZIndex(v) => e.z_index = v,
            HudChange::Text2(v) => e.text2 = v,
            HudChange::Style(v) => e.style = v,
            HudChange::Hideable(v) => e.hideable = v,
            HudChange::Unknown(_) => {}
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HudParam {
    /// 1 to 32; other values are to be ignored.
    HotbarItemCount(i32),
    HotbarImage(String),
    HotbarSelectedImage(String),
    Unknown(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModChannelSignal {
    JoinOk,
    JoinFailure,
    LeaveOk,
    LeaveFailure,
    NotRegistered,
    SetState { read_only: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MinimapMode {
    /// 0 off, 1 surface, 2 radar, 3 texture.
    pub kind: u16,
    pub label: String,
    pub size: u16,
    pub texture: String,
    pub scale: u16,
}

/// Names a server may use for media files.
fn is_media_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

impl ToClient {
    /// Parses one packet. `protocol` is the version from the hello packet; before that it does
    /// not matter. Bytes a newer server adds at the end are ignored.
    pub fn parse(command: u16, payload: &[u8], protocol: u16) -> Result<ToClient> {
        let r = &mut Reader::new(payload);
        let packet = Self::read(command, r, protocol)?;
        r.finish("packet");
        Ok(packet)
    }

    fn read(command: u16, r: &mut Reader, protocol: u16) -> Result<ToClient> {
        Ok(match command {
            0x02 => {
                let ser_version = r.get()?;
                r.get::<u16>()?; // compression mode, never used
                let packet =
                    ToClient::Hello { ser_version, protocol: r.get()?, auth_methods: r.get()? };
                r.bytes16()?; // was the player name
                packet
            }
            0x03 => {
                r.get::<Vec3>()?; // was the position
                ToClient::AuthAccept {
                    map_seed: r.get()?,
                    send_interval: r.get()?,
                    sudo_auth_methods: r.get()?,
                }
            }
            0x04 => ToClient::AcceptSudoMode,
            0x05 => ToClient::DenySudoMode,
            0x0A => {
                const TOO_MANY_USERS: u8 = 6;
                let code = r.get()?;
                let reason = if r.has_more() { r.get()? } else { String::new() };
                let reconnect = r.has_more() && r.get::<u8>()? & 1 != 0;
                ToClient::AccessDenied(AccessDenied {
                    code: Some(code),
                    reason,
                    reconnect: reconnect || code == TOO_MANY_USERS,
                })
            }
            0x35 => {
                let reason = if r.has_more() { r.wide_string()? } else { String::new() };
                ToClient::AccessDenied(AccessDenied { reason, ..Default::default() })
            }
            0x20 => ToClient::BlockData { pos: r.get()?, data: r.rest().to_vec() },
            0x21 => ToClient::AddNode {
                pos: r.get()?,
                // The same four bytes in every serialization version a server can use.
                node: MapNode { content: r.get()?, param1: r.get()?, param2: r.get()? },
                keep_metadata: r.get()?,
            },
            0x22 => ToClient::RemoveNode { pos: r.get()? },
            0x27 => {
                let long = protocol >= 52;
                let data = if long { r.bytes32()? } else { r.rest() };
                ToClient::Inventory {
                    update: InventoryUpdate::parse(data)?,
                    skip_wield_animation: long && r.get()?,
                }
            }
            0x29 => ToClient::TimeOfDay { time: r.get::<u16>()? % 24000, speed: r.get()? },
            0x2A => ToClient::CsmRestrictions { flags: r.get()?, node_range: r.get()? },
            0x2B => ToClient::PlayerSpeed { added: r.get()? },
            0x2C => ToClient::MediaPush(media_push(r, protocol)?),
            0x2F => {
                if r.get::<u8>()? != 1 {
                    return Err(Error::Invalid("unsupported chat message version"));
                }
                let kind = ChatKind::from_u8(r.get()?);
                ToClient::Chat(ChatMessage {
                    kind: kind.ok_or(Error::Invalid("unknown chat message type"))?,
                    sender: r.wide_string()?,
                    message: r.wide_string()?,
                    timestamp: r.get()?,
                })
            }
            0x31 => objects(r)?,
            0x32 => {
                let mut messages = Vec::new();
                while r.has_more() {
                    let id = r.get()?;
                    match ObjectMessage::parse(r.bytes16()?) {
                        Ok(m) => messages.push((id, m)),
                        Err(e) => log::warn!("object {id}: broken message: {e}"),
                    }
                }
                ToClient::ObjectMessages(messages)
            }
            0x33 => ToClient::Hp {
                hp: r.get()?,
                damage_effect: if r.has_more() { r.get()? } else { true }, // 5.6
            },
            0x34 => ToClient::MovePlayer { position: r.get()?, pitch: r.get()?, yaw: r.get()? },
            0x36 => ToClient::Fov {
                fov: r.get()?,
                is_multiplier: r.get()?,
                transition_time: if r.has_more() { r.get()? } else { 0.0 }, // 5.3
            },
            0x37 => {
                r.rest();
                ToClient::DeathScreen
            }
            0x38 => media(r, protocol)?,
            0x3A => {
                let data = compress::for_protocol(r.bytes32()?, protocol)?;
                ToClient::NodeDefs(Box::new(parse_node_defs(&data)?))
            }
            0x3C => announce_media(r, protocol)?,
            0x3D => {
                let data = compress::for_protocol(r.bytes32()?, protocol)?;
                ToClient::ItemDefs(Box::new(parse_item_defs(&data, protocol)?))
            }
            0x3F => play_sound(r)?,
            0x40 => ToClient::StopSound { id: r.get()? },
            0x41 => ToClient::Privileges(strings(r)?),
            0x42 => ToClient::InventoryFormspec(r.string32()?),
            0x43 => {
                let name = r.get()?;
                let update = if r.get()? {
                    // Was the length of the rest, which overflows for large inventories.
                    r.take(2)?;
                    Some(InventoryUpdate::parse(r.rest())?)
                } else {
                    None
                };
                ToClient::DetachedInventory { name, update }
            }
            0x44 => ToClient::ShowFormspec { formspec: r.string32()?, name: r.get()? },
            0x45 => ToClient::Movement(Movement {
                acceleration_default: r.get()?,
                acceleration_air: r.get()?,
                acceleration_fast: r.get()?,
                speed_walk: r.get()?,
                speed_crouch: r.get()?,
                speed_fast: r.get()?,
                speed_climb: r.get()?,
                speed_jump: r.get()?,
                liquid_fluidity: r.get()?,
                liquid_fluidity_smooth: r.get()?,
                liquid_sink: r.get()?,
                gravity: r.get()?,
            }),
            0x46 => ToClient::SpawnParticles(vec![parse_particle(r.rest())?]),
            0x64 => {
                let (data, _) = compress::zstd(r.bytes32()?, MAX_SMALL)?;
                let mut batch = Reader::new(&data);
                let mut particles = Vec::new();
                while batch.has_more() {
                    particles.push(parse_particle(batch.bytes32()?)?);
                }
                ToClient::SpawnParticles(particles)
            }
            0x47 => {
                ToClient::AddParticleSpawner(Box::new(parse_particle_spawner(r.rest(), protocol)?))
            }
            0x48 => ToClient::Camera(CameraMode::from_u8(r.get()?).unwrap_or(CameraMode::Any)),
            0x49 => hud_add(r, protocol)?,
            0x4A => ToClient::HudRemove { id: r.get()? },
            0x4B => ToClient::HudChange { id: r.get()?, change: hud_change(r, protocol)? },
            0x4C => ToClient::HudSetFlags { flags: r.get()?, mask: r.get()? },
            0x4D => {
                let param = r.get::<u16>()?;
                let value = r.bytes16()?;
                ToClient::HudSetParam(match param {
                    1 => HudParam::HotbarItemCount(Reader::new(value).get()?),
                    2 => HudParam::HotbarImage(lossy(value)),
                    3 => HudParam::HotbarSelectedImage(lossy(value)),
                    n => HudParam::Unknown(n),
                })
            }
            0x4E => ToClient::Breath(r.get()?),
            0x4F if protocol < 39 => legacy_sky(r)?,
            0x4F => ToClient::SetSky { sky: Box::new(sky(r)?), legacy_show_bodies: None },
            0x50 => {
                let on = r.get::<bool>()?;
                let ratio = f32::from(r.get::<u16>()?) / 65536.0;
                ToClient::OverrideDayNightRatio(on.then_some(ratio))
            }
            0x51 => {
                let mut ranges = [Vec2::ZERO; 4];
                for range in &mut ranges {
                    *range = vec2_since(r, protocol >= 46)?;
                }
                ToClient::LocalPlayerAnimations { ranges, speed: r.get()? }
            }
            0x52 => {
                let (first, third) = (r.get()?, r.get()?);
                let third_front = if r.has_more() { r.get()? } else { third }; // 5.8
                ToClient::EyeOffset { first, third, third_front }
            }
            0x53 => ToClient::DeleteParticleSpawner { id: r.get()? },
            0x54 => {
                let (density, color_bright, color_ambient) = (r.get()?, r.get()?, r.get()?);
                let (height, thickness, speed) = (r.get()?, r.get()?, r.get()?);
                let color_shadow =
                    if r.has_more() { r.get()? } else { Color::argb(255, 204, 204, 204) }; // 5.10
                ToClient::CloudParams(CloudParams {
                    density,
                    color_bright,
                    color_ambient,
                    color_shadow,
                    height,
                    thickness,
                    speed,
                })
            }
            0x55 => ToClient::FadeSound { id: r.get()?, step: r.get()?, gain: r.get()? },
            0x56 => {
                let kind = PlayerListKind::from_u8(r.get()?);
                ToClient::PlayerList {
                    kind: kind.ok_or(Error::Invalid("unknown player list change"))?,
                    names: strings(r)?,
                }
            }
            0x57 => ToClient::ModChannelMessage {
                channel: r.get()?,
                sender: r.get()?,
                message: r.bytes16()?.to_vec(),
            },
            0x58 => mod_channel_signal(r)?,
            0x59 => {
                // Always zlib, whatever the versions.
                let (data, _) = compress::zlib(r.bytes32()?, MAX_SMALL)?;
                ToClient::NodeMetaChanged(parse_node_metas(&data, true)?)
            }
            0x5A => ToClient::SetSun(SunParams {
                visible: r.get()?,
                texture: r.get()?,
                tonemap: r.get()?,
                sunrise: r.get()?,
                sunrise_visible: r.get()?,
                scale: r.get()?,
            }),
            0x5B => ToClient::SetMoon(MoonParams {
                visible: r.get()?,
                texture: r.get()?,
                tonemap: r.get()?,
                scale: r.get()?,
            }),
            0x5C => ToClient::SetStars(StarParams {
                visible: r.get()?,
                count: r.get()?,
                color: r.get()?,
                scale: r.get()?,
                day_opacity: if r.has_more() { r.get()? } else { 0.0 }, // 5.6
                seed: if r.has_more() { r.get()? } else { 0 },          // 5.15
            }),
            0x5D => ToClient::MovePlayerRel { added: r.get()? },
            0x60 => ToClient::SrpBytesSB { salt: r.bytes16()?.to_vec(), b: r.bytes16()?.to_vec() },
            0x61 => ToClient::FormspecPrepend(r.get()?),
            0x62 => {
                let count = r.get::<u16>()?;
                let selected = r.get()?;
                let mode = |r: &mut Reader| -> Result<MinimapMode> {
                    Ok(MinimapMode {
                        kind: r.get()?,
                        label: r.get()?,
                        size: r.get()?,
                        texture: r.get()?,
                        scale: r.get()?,
                    })
                };
                let modes = (0..count).map(|_| mode(r)).collect::<Result<_>>()?;
                ToClient::MinimapModes { selected, modes }
            }
            0x63 => ToClient::SetLighting(lighting(r)?),
            _ => return Err(Error::UnknownCommand(command)),
        })
    }
}

fn strings(r: &mut Reader) -> Result<Vec<String>> {
    let n = r.get::<u16>()?;
    (0..n).map(|_| r.get()).collect()
}

/// Some pairs of whole numbers became floats at some protocol version.
fn vec2_since(r: &mut Reader, float: bool) -> Result<Vec2> {
    if float { r.get() } else { Ok(r.get::<IVec2>()?.as_vec2()) }
}

fn objects(r: &mut Reader) -> Result<ToClient> {
    let n = r.get::<u16>()?;
    let removed = (0..n).map(|_| r.get()).collect::<Result<_>>()?;
    let mut added = Vec::new();
    for _ in 0..r.get::<u16>()? {
        let id = r.get::<u16>()?;
        let kind = r.get::<u8>()?;
        let data = r.bytes32()?;
        if kind != OBJECT_TYPE_GENERIC {
            log::info!("object {id} has unknown type {kind}");
            continue;
        }
        match ObjectInit::parse(data) {
            // This id is the one that counts; the copy inside the data should be the same.
            Ok(init) => added.push(ObjectInit { id, ..init }),
            Err(e) => log::warn!("object {id}: broken initial data: {e}"),
        }
    }
    Ok(ToClient::Objects { removed, added })
}

fn media_push(r: &mut Reader, protocol: u16) -> Result<MediaPush> {
    let hash = r.bytes16()?;
    let name = r.get::<String>()?;
    let cached = r.get()?;
    let source = if protocol >= 40 {
        MediaPushSource::Token(r.get()?)
    } else {
        MediaPushSource::Data(r.bytes32()?.to_vec())
    };
    let sha1 = hash.try_into().map_err(|_| Error::Invalid("bad hash in media push"))?;
    if !is_media_name(&name) || source == MediaPushSource::Data(Vec::new()) {
        return Err(Error::Invalid("bad file name or data in media push"));
    }
    Ok(MediaPush { name, sha1, cached, source })
}

fn media(r: &mut Reader, protocol: u16) -> Result<ToClient> {
    let num_bunches = r.get()?;
    let bunch = r.get()?;
    let mut files = Vec::new();
    // Shared by all files, so that many tiny ones cannot unpack to gigabytes together.
    let mut limit = MAX_LARGE;
    for _ in 0..r.get::<u32>()? {
        let name = r.get()?;
        let data = r.bytes32()?;
        let data = if protocol >= 48 { compress::zstd(data, limit)?.0 } else { data.to_vec() };
        limit = limit.saturating_sub(data.len());
        files.push(MediaFile { name, data });
    }
    Ok(ToClient::Media { num_bunches, bunch, files })
}

fn announce_media(r: &mut Reader, protocol: u16) -> Result<ToClient> {
    let mut files = Vec::new();
    if protocol >= 48 {
        let (table, _) = compress::zstd(r.bytes32()?, MAX_LARGE)?;
        // All lengths first, then all names.
        let mut lengths = Reader::new(&table);
        let count = lengths.get::<u32>()? as usize;
        // Each name has a hash in the uncompressed part, which bounds the count.
        r.count(count, 20)?;
        let mut names = lengths;
        names.take(count * 2)?;
        for _ in 0..count {
            let name = lossy(names.take(lengths.get::<u16>()?.into())?);
            files.push(MediaAnnounce { name, sha1: r.array()? });
        }
        names.finish("media names");
    } else {
        for _ in 0..r.get::<u16>()? {
            let name = r.get()?;
            match <[u8; 20]>::try_from(base64(r.bytes16()?)) {
                Ok(sha1) => files.push(MediaAnnounce { name, sha1 }),
                Err(_) => log::warn!("media file {name:?} has a bad hash"),
            }
        }
    }
    let servers = r.get::<String>()?;
    let remote_servers =
        servers.split(',').map(str::trim).filter(|s| !s.is_empty()).map(Into::into).collect();
    Ok(ToClient::AnnounceMedia { files, remote_servers })
}

/// Stops at padding or at the first byte that does not belong.
fn base64(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3 + 2);
    let (mut acc, mut bits) = (0u32, 0);
    for &b in s {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => break,
        };
        acc = acc << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

fn play_sound(r: &mut Reader) -> Result<ToClient> {
    let id = r.get()?;
    let mut spec = SoundSpec { name: r.get()?, gain: r.get()?, ..Default::default() };
    let location = SoundLocation::from_u8(r.get()?);
    let position = r.get()?;
    let object = r.get()?;
    spec.looped = r.get()?;
    spec.fade = r.get()?;
    spec.pitch = r.get()?;
    let ephemeral = r.has_more() && r.get()?; // 5.2
    if r.has_more() {
        spec.start_time = r.get()?; // 5.8
    }
    let location = location.ok_or(Error::Invalid("unknown sound location"))?;
    Ok(ToClient::PlaySound(PlaySound { id, spec, location, position, object, ephemeral }))
}

fn hud_add(r: &mut Reader, protocol: u16) -> Result<ToClient> {
    let id = r.get()?;
    let kind = r.get()?;
    let mut e = HudElement {
        kind: HudKind::from_u8(kind).ok_or(Error::Invalid("unknown HUD element type"))?,
        pos: r.get()?,
        name: r.get()?,
        scale: r.get()?,
        text: r.get()?,
        number: r.get()?,
        item: r.get()?,
        dir: r.get()?,
        align: r.get()?,
        offset: r.get()?,
        world_pos: r.get()?,
        size: vec2_since(r, protocol >= 52)?,
        z_index: 0,
        text2: String::new(),
        style: 0,
        hideable: true,
    };
    if r.has_more() {
        e.z_index = r.get()?; // 5.2
    }
    if r.has_more() {
        e.text2 = r.get()?; // 5.3
    }
    if r.has_more() {
        e.style = r.get()?; // 5.5
    }
    if r.has_more() {
        e.hideable = r.get::<u8>()? & 1 != 0; // 5.17
    }
    Ok(ToClient::HudAdd { id, element: Box::new(e) })
}

fn hud_change(r: &mut Reader, protocol: u16) -> Result<HudChange> {
    Ok(match r.get::<u8>()? {
        0 => HudChange::Pos(r.get()?),
        1 => HudChange::Name(r.get()?),
        2 => HudChange::Scale(r.get()?),
        3 => HudChange::Text(r.get()?),
        4 => HudChange::Number(r.get()?),
        5 => HudChange::Item(r.get()?),
        6 => HudChange::Dir(r.get()?),
        7 => HudChange::Align(r.get()?),
        8 => HudChange::Offset(r.get()?),
        9 => HudChange::WorldPos(r.get()?),
        10 => HudChange::Size(vec2_since(r, protocol >= 52)?),
        11 => HudChange::ZIndex(r.get::<u32>()? as i16),
        12 => HudChange::Text2(r.get()?),
        13 => HudChange::Style(r.get()?),
        14 => HudChange::Hideable(r.get::<u32>()? != 0),
        n => {
            r.rest();
            HudChange::Unknown(n)
        }
    })
}

/// Sky colours of the reference client, for sky types that do not send any.
const DEFAULT_SKY_COLORS: SkyColors = SkyColors {
    day_sky: Color::argb(255, 97, 181, 245),
    day_horizon: Color::argb(255, 144, 211, 246),
    dawn_sky: Color::argb(255, 180, 186, 250),
    dawn_horizon: Color::argb(255, 186, 193, 240),
    night_sky: Color::argb(255, 0, 107, 255),
    night_horizon: Color::argb(255, 64, 144, 255),
    indoors: Color::argb(255, 100, 100, 100),
};

fn legacy_sky(r: &mut Reader) -> Result<ToClient> {
    let bgcolor = r.get()?;
    let kind = r.get::<String>()?;
    let textures = strings(r)?;
    let regular = kind == "regular";
    let sky = SkyParams {
        bgcolor,
        kind,
        textures,
        clouds: r.get()?,
        colors: DEFAULT_SKY_COLORS,
        fog_sun_tint: Color::WHITE,
        fog_moon_tint: Color::WHITE,
        fog_tint_type: "default".into(),
        body_orbit_tilt: None,
        fog_distance: -1,
        fog_start: -1.0,
        fog_color: Color::TRANSPARENT,
        auto_dim_skybox: true,
    };
    Ok(ToClient::SetSky { sky: Box::new(sky), legacy_show_bodies: Some(regular) })
}

fn sky(r: &mut Reader) -> Result<SkyParams> {
    let mut s = SkyParams {
        bgcolor: r.get()?,
        kind: r.get()?,
        clouds: r.get()?,
        fog_sun_tint: r.get()?,
        fog_moon_tint: r.get()?,
        fog_tint_type: r.get()?,
        textures: Vec::new(),
        colors: DEFAULT_SKY_COLORS,
        body_orbit_tilt: None,
        fog_distance: -1,
        fog_start: -1.0,
        fog_color: Color::TRANSPARENT,
        auto_dim_skybox: true,
    };
    if s.kind == "skybox" {
        s.textures = strings(r)?;
    } else if s.kind == "regular" {
        s.colors = SkyColors {
            day_sky: r.get()?,
            day_horizon: r.get()?,
            dawn_sky: r.get()?,
            dawn_horizon: r.get()?,
            night_sky: r.get()?,
            night_horizon: r.get()?,
            indoors: r.get()?,
        };
    }
    if r.has_more() {
        const NOT_SET: f32 = -1024.0;
        s.body_orbit_tilt = Some(r.get()?).filter(|&t| t != NOT_SET); // 5.7
    }
    if r.has_more() {
        s.fog_distance = r.get()?; // 5.8
        s.fog_start = r.get()?;
    }
    if r.has_more() {
        s.fog_color = r.get()?; // 5.9
    }
    if r.has_more() {
        s.auto_dim_skybox = r.get()?; // 5.16
    }
    Ok(s)
}

fn mod_channel_signal(r: &mut Reader) -> Result<ToClient> {
    let signal = r.get::<u8>()?;
    let channel = r.get()?;
    let signal = match signal {
        0 => ModChannelSignal::JoinOk,
        1 => ModChannelSignal::JoinFailure,
        2 => ModChannelSignal::LeaveOk,
        3 => ModChannelSignal::LeaveFailure,
        4 => ModChannelSignal::NotRegistered,
        5 => match r.get::<u8>()? {
            1 => ModChannelSignal::SetState { read_only: false },
            2 => ModChannelSignal::SetState { read_only: true },
            _ => return Err(Error::Invalid("bad mod channel state")),
        },
        _ => return Err(Error::Invalid("unknown mod channel signal")),
    };
    Ok(ToClient::ModChannelSignal { channel, signal })
}

fn lighting(r: &mut Reader) -> Result<Lighting> {
    let mut l = Lighting {
        shadow_intensity: r.get()?,
        saturation: 1.0,
        luminance_min: -3.0,
        luminance_max: -3.0,
        exposure_correction: 0.0,
        speed_dark_bright: 1000.0,
        speed_bright_dark: 1000.0,
        center_weight_power: 1.0,
        volumetric_light_strength: 0.0,
        shadow_tint: Color::BLACK,
        bloom_intensity: 0.05,
        bloom_strength_factor: 1.0,
        bloom_radius: 1.0,
        shadow_direction: Vec3::ZERO,
    };
    if r.has_more() {
        l.saturation = r.get()?; // 5.7
        l.luminance_min = r.get()?;
        l.luminance_max = r.get()?;
        l.exposure_correction = r.get()?;
        l.speed_dark_bright = r.get()?;
        l.speed_bright_dark = r.get()?;
        l.center_weight_power = r.get()?;
    }
    if r.has_more() {
        l.volumetric_light_strength = r.get()?; // 5.9
    }
    if r.has_more() {
        l.shadow_tint = r.get()?; // 5.10
        l.bloom_intensity = r.get()?;
        l.bloom_strength_factor = r.get()?;
        l.bloom_radius = r.get()?;
    }
    if r.has_more() {
        l.shadow_direction = r.get()?; // 5.16
    }
    Ok(l)
}
