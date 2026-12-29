//! What [`Game`](crate::Game) reports to the outside.
use crate::media::{HttpRequest, MediaItem};
use glam::{I16Vec3, Vec3};
use ruanti_proto::{AccessDenied, ModChannelSignal, PlaySound};
use ruanti_sim::collision::ObjectId;
use ruanti_sim::objects::SmokePuff;
use ruanti_types::{InventoryLocation, MapNode, Particle, ParticleSpawner, SoundSpec};

/// Everything that came out of a frame, in order.
#[derive(Debug, Default)]
pub struct FrameOutput {
    pub events: Vec<GameEvent>,
    /// Command and payload, to be sent in this order.
    pub packets: Vec<(u16, Vec<u8>)>,
    /// Files to download; answer with `Game::http_response`.
    pub http: Vec<HttpRequest>,
}

/// Something changed that a renderer or the GUI has to act on. The new state is in the
/// public fields of `Game`; events carry what is not kept there.
#[derive(Debug)]
pub enum GameEvent {
    /// A media file has arrived.
    Media(MediaItem),
    /// Definitions and all media are there. Unless `Settings::start_at_once` is set, prepare
    /// the textures and then call `Game::start`.
    ContentReceived,
    /// The client has reported itself ready; the world comes next.
    Started,

    /// Only with `Settings::decode_blocks_elsewhere`: a block to give to
    /// `ruanti_proto::parse_block` and then to `Game::block_decoded`.
    EncodedBlock { position: I16Vec3, ticket: u64, data: Vec<u8> },
    /// A block came in or was replaced.
    BlockLoaded(I16Vec3),
    /// Nodes or light in these blocks changed.
    BlocksChanged(Vec<I16Vec3>),
    BlocksUnloaded(Vec<I16Vec3>),

    ObjectAdded(ObjectId),
    ObjectRemoved(ObjectId),
    Smoke(SmokePuff),

    SpawnParticle(Box<Particle>),
    AddParticleSpawner(Box<ParticleSpawner>),
    RemoveParticleSpawner(u32),
    /// One crumb of a node being dug.
    NodeCrumb(I16Vec3, MapNode),
    /// A burst of crumbs of a node that was dug.
    NodeDug(I16Vec3, MapNode),

    PlaySound(Box<PlaySound>),
    StopSound(i32),
    FadeSound { id: i32, step: f32, gain: f32 },
    /// A sound of the client itself, at a position in BS space or at the listener.
    LocalSound { sound: SoundSpec, position: Option<Vec3> },

    /// Lost this much health. The flash is in `Game::hurt`.
    Damaged(u16),
    /// The server moved the player.
    Teleported,
    /// The item to show in the hand is another one: see `Game::wield`.
    WieldChanged,

    HudAdded(u32),
    HudChanged(u32),
    HudRemoved(u32),
    /// Flags or hotbar settings.
    HudSettingsChanged,
    SkyChanged,
    SunChanged,
    MoonChanged,
    StarsChanged,
    CloudsChanged,
    LightingChanged,
    MinimapChanged,

    InventoryChanged(InventoryLocation),
    DetachedInventoryRemoved(String),
    PrivilegesChanged,

    /// The form in `Forms::open` is new.
    FormOpened,
    /// It is the same form with another text.
    FormUpdated,
    FormClosed,
    /// The common beginning of all forms changed.
    FormPrependChanged,

    /// A line was added to `Chat::lines`.
    Chat,
    PlayerListChanged,
    /// A short message for the player, in English.
    Status(String),

    ModChannelMessage { channel: String, sender: String, message: Vec<u8> },
    ModChannelSignal { channel: String, signal: ModChannelSignal },
    /// The server ends the session.
    AccessDenied(AccessDenied),
}

/// How far joining has come, for a loading screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    /// In English.
    pub text: String,
    /// 0 to 1.
    pub fraction: f32,
    pub media: Option<crate::media::MediaProgress>,
}

