//! Packets to the server.
use glam::{I16Vec3, IVec3, UVec2, Vec2, Vec3};
use ruanti_types::*;

/// Bits of [`PlayerPos::keys`].
pub mod keys {
    pub const UP: u32 = 1 << 0;
    pub const DOWN: u32 = 1 << 1;
    pub const LEFT: u32 = 1 << 2;
    pub const RIGHT: u32 = 1 << 3;
    pub const JUMP: u32 = 1 << 4;
    pub const AUX1: u32 = 1 << 5;
    pub const SNEAK: u32 = 1 << 6;
    pub const DIG: u32 = 1 << 7;
    pub const PLACE: u32 = 1 << 8;
    pub const ZOOM: u32 = 1 << 9;
}

wire_enum! { pub enum InteractAction {
    /// Also uses the item when it is pointed at an object: that is a punch.
    StartDigging = 0,
    StopDigging = 1,
    DiggingCompleted = 2,
    Place = 3,
    Use = 4,
    /// Right click into the air.
    Activate = 5,
} }

#[derive(Clone, Debug, PartialEq)]
pub enum ToServer {
    Init {
        max_ser_version: u8,
        min_protocol: u16,
        max_protocol: u16,
        player_name: String,
    },
    Init2 {
        /// Language code for translations, such as `de`; may be empty.
        language: String,
    },
    ModChannelJoin {
        channel: String,
    },
    ModChannelLeave {
        channel: String,
    },
    ModChannelMessage {
        channel: String,
        message: Vec<u8>,
    },
    PlayerPos(PlayerPos),
    /// At most 255 blocks fit; use several packets for more.
    GotBlocks(Vec<I16Vec3>),
    /// At most 255 blocks fit; use several packets for more.
    DeletedBlocks(Vec<I16Vec3>),
    InventoryAction(InventoryAction),
    Chat {
        message: String,
    },
    /// Damage the client works out itself, such as from falling.
    Damage {
        hp: u16,
    },
    /// Selects a slot of the hotbar.
    WieldIndex(u16),
    /// For servers that sent `ToClient::DeathScreen`.
    RespawnLegacy,
    Interact {
        action: InteractAction,
        wield_index: u16,
        pointed: PointedThing,
        pos: PlayerPos,
    },
    RemovedSounds(Vec<i32>),
    NodeMetaFields {
        pos: I16Vec3,
        form_name: String,
        fields: Vec<(String, Vec<u8>)>,
    },
    InventoryFields {
        form_name: String,
        fields: Vec<(String, Vec<u8>)>,
    },
    RequestMedia(Vec<String>),
    /// Confirms pushed media by token. Only for protocol 40 and later.
    HaveMedia(Vec<u32>),
    ClientReady {
        version: [u8; 3],
        version_string: String,
    },
    FirstSrp {
        salt: Vec<u8>,
        verifier: Vec<u8>,
        is_empty: bool,
    },
    SrpBytesA {
        a: Vec<u8>,
        /// 0 for a verifier made from a legacy password hash, 1 for the password itself.
        based_on: u8,
    },
    SrpBytesM {
        m: Vec<u8>,
    },
    UpdateClientInfo {
        render_size: UVec2,
        gui_scaling: f32,
        hud_scaling: f32,
        /// Largest formspec that fits, in formspec units.
        max_formspec_size: Vec2,
        touch_controls: bool,
    },
}

/// Where the player is and what they do.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PlayerPos {
    /// BS space.
    pub position: Vec3,
    /// BS space per second.
    pub speed: Vec3,
    /// Degrees.
    pub pitch: f32,
    pub yaw: f32,
    /// See [`keys`].
    pub keys: u32,
    /// Radians.
    pub fov: f32,
    /// Nodes. How far the client wants to see.
    pub wanted_range: f32,
    pub camera_inverted: bool,
    /// 0 to 1.
    pub movement_speed: f32,
    /// Radians, relative to where the player looks.
    pub movement_direction: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InventoryAction {
    Move {
        /// 0 for the whole stack.
        count: u16,
        from: InventoryLocation,
        from_list: String,
        from_index: i16,
        to: InventoryLocation,
        to_list: String,
        /// `None` lets the server pick slots, as when shift-clicking.
        to_index: Option<i16>,
    },
    Drop {
        /// 0 for the whole stack.
        count: u16,
        from: InventoryLocation,
        from_list: String,
        from_index: i16,
    },
    Craft {
        /// 0 for as many as possible.
        count: u16,
        inventory: InventoryLocation,
    },
}

fn location(l: &InventoryLocation) -> String {
    match l {
        InventoryLocation::Undefined => "undefined".into(),
        InventoryLocation::CurrentPlayer => "current_player".into(),
        InventoryLocation::Player(name) => format!("player:{name}"),
        InventoryLocation::NodeMeta(p) => format!("nodemeta:{},{},{}", p.x, p.y, p.z),
        InventoryLocation::Detached(name) => format!("detached:{name}"),
    }
}

impl InventoryAction {
    fn text(&self) -> String {
        match self {
            InventoryAction::Move { count, from, from_list, from_index, to, to_list, to_index } => {
                let (from, to) = (location(from), location(to));
                match to_index {
                    Some(i) => {
                        format!("Move {count} {from} {from_list} {from_index} {to} {to_list} {i}")
                    }
                    None => format!(
                        "MoveSomewhere {count} {from} {from_list} {from_index} {to} {to_list}"
                    ),
                }
            }
            InventoryAction::Drop { count, from, from_list, from_index } => {
                format!("Drop {count} {} {from_list} {from_index}", location(from))
            }
            // The trailing space is what the reference sends.
            InventoryAction::Craft { count, inventory } => {
                format!("Craft {count} {} ", location(inventory))
            }
        }
    }
}

/// Builds a payload. Whatever does not fit the length field in front of it is cut off:
/// a packet that says one length and has another would lose everything after it too.
#[derive(Default)]
struct Writer(Vec<u8>);

/// The part of `len` that a length field with this maximum can express.
fn fitting(len: usize, max: usize, what: &str) -> usize {
    if len > max {
        log::warn!("cutting {what} from {len} to {max} entries to fit in a packet");
    }
    len.min(max)
}

impl Writer {
    fn u8(&mut self, v: u8) -> &mut Self {
        self.raw(&[v])
    }
    fn u16(&mut self, v: u16) -> &mut Self {
        self.raw(&v.to_be_bytes())
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.raw(&v.to_be_bytes())
    }
    fn i32(&mut self, v: i32) -> &mut Self {
        self.raw(&v.to_be_bytes())
    }
    fn f32(&mut self, v: f32) -> &mut Self {
        self.raw(&v.to_be_bytes())
    }
    fn i16vec3(&mut self, v: I16Vec3) -> &mut Self {
        v.to_array().iter().for_each(|n| {
            self.raw(&n.to_be_bytes());
        });
        self
    }
    fn ivec3(&mut self, v: IVec3) -> &mut Self {
        self.i32(v.x).i32(v.y).i32(v.z)
    }
    fn raw(&mut self, b: &[u8]) -> &mut Self {
        self.0.extend(b);
        self
    }
    fn bytes16(&mut self, b: &[u8]) -> &mut Self {
        let b = &b[..fitting(b.len(), u16::MAX.into(), "string")];
        self.u16(b.len() as u16).raw(b)
    }
    fn bytes32(&mut self, b: &[u8]) -> &mut Self {
        let b = &b[..fitting(b.len(), crate::read::LONG_STRING_MAX_LEN, "long string")];
        self.u32(b.len() as u32).raw(b)
    }
    fn str16(&mut self, s: &str) -> &mut Self {
        self.bytes16(s.as_bytes())
    }
    fn wide(&mut self, s: &str) -> &mut Self {
        let units: Vec<u16> = s.encode_utf16().collect();
        let n = fitting(units.len(), u16::MAX.into(), "chat message");
        self.u16(n as u16);
        for u in &units[..n] {
            self.u16(*u);
        }
        self
    }
    fn blocks(&mut self, blocks: &[I16Vec3]) {
        let n = fitting(blocks.len(), u8::MAX.into(), "block list");
        self.u8(n as u8);
        for p in &blocks[..n] {
            self.i16vec3(*p);
        }
    }
    fn fields(&mut self, form_name: &str, fields: &[(String, Vec<u8>)]) {
        let n = fitting(fields.len(), u16::MAX.into(), "form fields");
        self.str16(form_name).u16(n as u16);
        for (name, value) in &fields[..n] {
            self.str16(name).bytes32(value);
        }
    }
    fn player_pos(&mut self, p: &PlayerPos) {
        // `as` rounds toward zero and saturates, as the reference's conversions do.
        self.ivec3((p.position * 100.0).as_ivec3()).ivec3((p.speed * 100.0).as_ivec3());
        self.i32((p.pitch * 100.0) as i32).i32((p.yaw * 100.0) as i32).u32(p.keys);
        self.u8((p.fov * 80.0) as u8).u8((p.wanted_range / 16.0).ceil() as u8);
        self.u8(p.camera_inverted.into()).f32(p.movement_speed).f32(p.movement_direction);
    }
    fn pointed(&mut self, p: &PointedThing) {
        self.u8(0); // version
        match p {
            PointedThing::Nothing => self.u8(0),
            PointedThing::Node { under, above, .. } => self.u8(1).i16vec3(*under).i16vec3(*above),
            PointedThing::Object { id, .. } => self.u8(2).u16(*id),
        };
    }
}

impl ToServer {
    /// The command number and payload. Strings and lists that are too long for the protocol
    /// are cut off with a warning in the log. No packet of this direction is compressed.
    ///
    /// The protocol version is that of the hello packet. All versions from 37 to 53 happen to
    /// use the same layouts, so it has no effect yet.
    pub fn build(&self, _protocol: u16) -> (u16, Vec<u8>) {
        let mut out = Writer::default();
        let w = &mut out;
        let command = match self {
            ToServer::Init { max_ser_version, min_protocol, max_protocol, player_name } => {
                w.u8(*max_ser_version).u16(0); // compression modes, never used
                w.u16(*min_protocol).u16(*max_protocol).str16(player_name);
                0x02
            }
            ToServer::Init2 { language } => {
                w.str16(language);
                0x11
            }
            ToServer::ModChannelJoin { channel } => {
                w.str16(channel);
                0x17
            }
            ToServer::ModChannelLeave { channel } => {
                w.str16(channel);
                0x18
            }
            ToServer::ModChannelMessage { channel, message } => {
                w.str16(channel).bytes16(message);
                0x19
            }
            ToServer::PlayerPos(pos) => {
                w.player_pos(pos);
                0x23
            }
            ToServer::GotBlocks(blocks) => {
                w.blocks(blocks);
                0x24
            }
            ToServer::DeletedBlocks(blocks) => {
                w.blocks(blocks);
                0x25
            }
            ToServer::InventoryAction(action) => {
                w.raw(action.text().as_bytes());
                0x31
            }
            ToServer::Chat { message } => {
                w.wide(message);
                0x32
            }
            ToServer::Damage { hp } => {
                w.u16(*hp);
                0x35
            }
            ToServer::WieldIndex(index) => {
                w.u16(*index);
                0x37
            }
            ToServer::RespawnLegacy => 0x38,
            ToServer::Interact { action, wield_index, pointed, pos } => {
                let mut p = Writer::default();
                p.pointed(pointed);
                w.u8(*action as u8).u16(*wield_index).bytes32(&p.0).player_pos(pos);
                0x39
            }
            ToServer::RemovedSounds(ids) => {
                let n = fitting(ids.len(), u16::MAX.into(), "sound list");
                w.u16(n as u16);
                for id in &ids[..n] {
                    w.i32(*id);
                }
                0x3A
            }
            ToServer::NodeMetaFields { pos, form_name, fields } => {
                w.i16vec3(*pos).fields(form_name, fields);
                0x3B
            }
            ToServer::InventoryFields { form_name, fields } => {
                w.fields(form_name, fields);
                0x3C
            }
            ToServer::RequestMedia(names) => {
                let n = fitting(names.len(), u16::MAX.into(), "media list");
                w.u16(n as u16);
                for name in &names[..n] {
                    w.str16(name);
                }
                0x40
            }
            ToServer::HaveMedia(tokens) => {
                let n = fitting(tokens.len(), u8::MAX.into(), "media tokens");
                w.u8(n as u8);
                for token in &tokens[..n] {
                    w.u32(*token);
                }
                0x41
            }
            ToServer::ClientReady { version, version_string } => {
                const FORMSPEC_API_VERSION: u16 = 11;
                w.raw(version).u8(0).str16(version_string).u16(FORMSPEC_API_VERSION);
                0x43
            }
            ToServer::FirstSrp { salt, verifier, is_empty } => {
                w.bytes16(salt).bytes16(verifier).u8((*is_empty).into());
                0x50
            }
            ToServer::SrpBytesA { a, based_on } => {
                w.bytes16(a).u8(*based_on);
                0x51
            }
            ToServer::SrpBytesM { m } => {
                w.bytes16(m);
                0x52
            }
            ToServer::UpdateClientInfo {
                render_size,
                gui_scaling,
                hud_scaling,
                max_formspec_size,
                touch_controls,
            } => {
                w.u32(render_size.x).u32(render_size.y).f32(*gui_scaling).f32(*hud_scaling);
                w.f32(max_formspec_size.x).f32(max_formspec_size.y);
                w.u8((*touch_controls).into());
                0x53
            }
        };
        (command, out.0)
    }
}
