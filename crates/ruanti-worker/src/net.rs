//! The connection to the game server, which a Web Worker keeps for the page.
//!
//! [`Driver`] is the worker's part. It has no clock and does no I/O: the worker's script passes in
//! what the WebSocket and the page have to say, and carries out what comes back. [`NetEvent`] is
//! what the page gets to see.
//!
//! What crosses between the two is defined here as well, as bytes, so that both sides use the same
//! definition. The page sends a [`Login`] once and [`Requests`] after that. The worker sends
//! batches of events, which [`read_events`] takes apart. Their numbers are big endian like those
//! of Luanti's packets, because the same [`Reader`] reads them.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::hash::{DefaultHasher, Hasher};
use std::ops::{Deref, Range};
use std::sync::Arc;
use std::time::Duration;

use ruanti_net::command::to_client::BLOCKDATA;
use ruanti_net::session::End;
use ruanti_net::{Session, SessionConfig, SessionEvent};
use ruanti_proto::{Error, Reader, Result, parse_block};
use ruanti_types::{
    I16Vec3, Inventory, InventoryList, ItemStack, MapBlock, MapNode, NODES_PER_BLOCK, NodeMeta,
};

pub use ruanti_net::session::{DenyCode, EndKind, LoginInfo, LoginMode};
pub use ruanti_net::transport::Stats;

/// How long the WebSocket may take to open.
const OPEN_TIMEOUT: Duration = Duration::from_secs(20);
/// Longer than the gateway waits for a silent server, because it knows better what is wrong.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(20);
const STATS_INTERVAL: Duration = Duration::from_secs(1);

// ---- which server ----

/// The game server to join, named in one of the ways of `web/PROTOCOL.md`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A server that has a page of its own: the last part of that page's path.
    Preset(String),
    /// Any server. Only some gateways allow this.
    Address { host: String, port: u16 },
}

impl Target {
    /// Address of the WebSocket. `origin` is the page's own, such as `https://example.org`.
    pub fn url(&self, origin: &str) -> String {
        // `http` becomes `ws`, and `https` becomes `wss`.
        let origin = origin.replacen("http", "ws", 1);
        format!("{origin}/ruanti/connect?{}", self.query())
    }

    /// Address under which the gateway passes on a file of a media server that the game server
    /// has named. `file` is `index.mth` or a SHA-1 in hex.
    pub fn media_url(&self, origin: &str, base: &str, file: &str) -> String {
        let (base, file) = (percent_encoded(base), percent_encoded(file));
        format!("{origin}/ruanti/media?{}&base={base}&file={file}", self.query())
    }

    fn query(&self) -> String {
        match self {
            Target::Preset(slug) => format!("server={}", percent_encoded(slug)),
            Target::Address { host, port } => format!("host={}&port={port}", percent_encoded(host)),
        }
    }
}

fn percent_encoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte.into());
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

// ---- from the page to the worker ----

/// Who joins, and how. Has no `Debug`, so that the password cannot end up in a log.
pub struct Login {
    pub name: String,
    pub password: String,
    /// Language code for texts that the server translates, such as `de`. May be empty.
    pub language: String,
    pub mode: LoginMode,
}

impl Login {
    /// The form in which it goes to the worker, which should then be the only one that has the
    /// password.
    pub fn into_bytes(self) -> Vec<u8> {
        let size = 13 + self.name.len() + self.language.len() + self.password.len();
        let mut out = Vec::with_capacity(size);
        out.push(match self.mode {
            LoginMode::Any => 0,
            LoginMode::LoginOnly => 1,
            LoginMode::RegisterOnly => 2,
        });
        put_bytes(&mut out, self.name.as_bytes());
        put_bytes(&mut out, self.language.as_bytes());
        let mut password = self.password.into_bytes();
        put_bytes(&mut out, &password);
        wipe(&mut password);
        out
    }

    fn read(bytes: &[u8]) -> Result<Self> {
        let r = &mut Reader::new(bytes);
        let mode = match r.get::<u8>()? {
            0 => LoginMode::Any,
            1 => LoginMode::LoginOnly,
            2 => LoginMode::RegisterOnly,
            _ => return Err(Error::Invalid("unknown login mode")),
        };
        Ok(Login {
            mode,
            name: r.string32()?,
            language: r.string32()?,
            password: r.string32()?,
        })
    }
}

/// Overwrites something secret. The call at the end keeps the compiler from leaving that out.
pub fn wipe(secret: &mut [u8]) {
    secret.fill(0);
    std::hint::black_box(secret);
}

mod request {
    pub const COMMAND: u8 = 0;
    pub const CHANGE_PASSWORD: u8 = 1;
}

/// What the page wants to have done, collected into one message to the worker.
#[derive(Default)]
pub struct Requests(Vec<u8>);

impl Requests {
    /// A packet for the server. `payload` starts after the command number.
    pub fn command(&mut self, command: u16, payload: &[u8]) {
        self.0.push(request::COMMAND);
        self.0.extend(command.to_be_bytes());
        put_bytes(&mut self.0, payload);
    }

    pub fn change_password(&mut self, old: &str, new: &str) {
        self.0.push(request::CHANGE_PASSWORD);
        put_bytes(&mut self.0, old.as_bytes());
        put_bytes(&mut self.0, new.as_bytes());
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn clear(&mut self) {
        wipe(&mut self.0);
        self.0.clear();
    }
}

// ---- from the worker to the page ----

/// What the page learns about the connection.
#[derive(Clone, Debug)]
pub enum NetEvent {
    /// Comes before the first packet.
    LoggedIn(LoginInfo),
    /// A packet from the server. The payload starts after the command number.
    Packet { command: u16, payload: Bytes },
    /// A map block, already unpacked and checked. One that cannot be read comes as the packet
    /// that it was, for the game to deal with like with any other broken packet.
    Block(PackedBlock),
    /// Measurements, about once a second.
    Stats(Stats),
    /// The server has sent something new since the last of these. Also about once a second.
    Alive,
    /// The answer to a request to change the password. If the old one was right, the new one has
    /// been `sent`, and the server reports the outcome in a chat message.
    PasswordChange { sent: bool },
    /// Always the last event.
    Ended(Ended),
}

/// How a connection ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ended {
    /// For the player. If the server wrote it, it may contain colour and translation escapes.
    /// Empty if the player left.
    pub message: String,
    pub retry: Retry,
    pub cause: Cause,
}

/// Whether it makes sense to connect again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retry {
    /// It would only end the same way, or the player wanted it to end.
    No,
    /// With another name or password.
    OtherLogin,
    /// If the player asks for it.
    ByHand,
    /// The page may do it by itself after a few seconds.
    Soon,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cause {
    /// The session with the game server ended, or never began.
    Session(EndKind),
    /// The WebSocket was closed, with this code and reason: see `web/PROTOCOL.md`. The code is
    /// 1006 if there was no connection to the gateway in the first place, or if it broke.
    Gateway { code: u16, reason: String },
    /// Something in our own program went wrong.
    Worker,
}

/// The browser's code for a connection that was not closed properly.
const ABNORMAL_CLOSURE: u16 = 1006;

impl Ended {
    /// For the page, when the worker cannot say it itself any more.
    pub fn broken(what: &str) -> Self {
        Ended {
            message: format!("The connection stopped because of an internal error: {what}"),
            retry: Retry::ByHand,
            cause: Cause::Worker,
        }
    }

    /// For the page, when it could not even load the worker. The worker's files come from the
    /// gateway.
    pub fn unreachable() -> Self {
        Self::closed(ABNORMAL_CLOSURE, "", false)
    }

    fn closed(code: u16, reason: &str, was_open: bool) -> Self {
        let message = match (reason, code) {
            ("", ABNORMAL_CLOSURE) if was_open => "The connection to the gateway is lost.".into(),
            ("", ABNORMAL_CLOSURE) => "The gateway cannot be reached.".into(),
            ("", _) => format!("The gateway has closed the connection (code {code})."),
            _ => reason.to_owned(),
        };
        let retry = match code {
            // The gateway or the proxy in front of it restarts.
            1001 | 1012 => Retry::Soon,
            4400 | 4403 | 4404 | 4413 | 4415 => Retry::No,
            _ => Retry::ByHand,
        };
        Ended {
            message,
            retry,
            cause: Cause::Gateway {
                code,
                reason: reason.to_owned(),
            },
        }
    }
}

/// The words of the Luanti client for an end without a reason, which come from the session.
const ABORTED: &str = "Connection aborted";

/// Luanti announces a kick in two steps: the reason, which waits in line behind everything the
/// server is still sending, and the goodbye, which goes out at once and after which nothing more
/// is taken in. A player who has just joined is sent a lot, so the reason comes too late.
const NO_REASON: &str = "The server closed the connection without saying why. It may have kicked or banned you, \
    or it is shutting down.";

const NOT_UNDERSTOOD: &str =
    "The connection had to end: the server sent something that makes no sense to this client.";

/// Whether a server's message says that the player is banned. Luanti has no code for that; its
/// own text is "Your IP is banned. Banned name was ...", and mods have theirs.
fn tells_of_a_ban(message: &str) -> bool {
    message.split(|c: char| !c.is_alphanumeric()).any(|word| {
        word.eq_ignore_ascii_case("ban") || word.eq_ignore_ascii_case("banned")
    })
}

impl Ended {
    /// `was_in`: the server had let the player in, so the name and password were right.
    fn of_session(end: End, was_in: bool) -> Self {
        let retry = match end.kind {
            // The server says so itself.
            _ if end.reconnect => Retry::ByHand,
            EndKind::Local | EndKind::NoCommonLoginMethod => Retry::No,
            EndKind::NameNotRegistered | EndKind::NameTaken => Retry::OtherLogin,
            EndKind::TimedOut | EndKind::ClosedByServer | EndKind::ProtocolError => Retry::ByHand,
            EndKind::Denied(_) | EndKind::DeniedLegacy if tells_of_a_ban(&end.reason) => Retry::No,
            EndKind::Denied(code) => match code {
                DenyCode::Singleplayer | DenyCode::WrongVersion => Retry::No,
                DenyCode::WrongPassword
                | DenyCode::WrongCharsInName
                | DenyCode::WrongName
                | DenyCode::EmptyPassword => Retry::OtherLogin,
                DenyCode::TooManyUsers
                | DenyCode::AlreadyConnected
                | DenyCode::ServerFail
                | DenyCode::Shutdown
                | DenyCode::Crash => Retry::ByHand,
                // A kick, or a refusal by one of the server's own rules.
                _ if was_in => Retry::ByHand,
                _ => Retry::OtherLogin,
            },
            EndKind::DeniedLegacy if was_in => Retry::ByHand,
            EndKind::DeniedLegacy => Retry::OtherLogin,
        };
        let has_none = end.reason.starts_with(ABORTED);
        let message = match end.kind {
            EndKind::ProtocolError => NOT_UNDERSTOOD.into(),
            EndKind::ClosedByServer | EndKind::Denied(_) | EndKind::DeniedLegacy if has_none => NO_REASON.into(),
            _ => end.reason,
        };
        Ended {
            message,
            retry,
            cause: Cause::Session(end.kind),
        }
    }
}

/// A part of a batch. Copies are cheap, but each keeps the whole batch in memory.
#[derive(Clone)]
pub struct Bytes {
    batch: Arc<Vec<u8>>,
    range: Range<usize>,
}

impl Deref for Bytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.batch[self.range.clone()]
    }
}

impl fmt::Debug for Bytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} bytes", self.len())
    }
}

mod event {
    pub const LOGGED_IN: u8 = 0;
    pub const PACKET: u8 = 1;
    pub const BLOCK: u8 = 2;
    pub const STATS: u8 = 3;
    pub const PASSWORD_CHANGE: u8 = 4;
    pub const ENDED: u8 = 5;
    pub const ALIVE: u8 = 6;
}

/// Adds the events of a batch from the worker to `out`. They share its memory, so nothing is
/// copied or allocated per packet.
pub fn read_events(batch: Vec<u8>, out: &mut Vec<NetEvent>) -> Result<()> {
    let batch = Arc::new(batch);
    let r = &mut Reader::new(&batch);
    while r.has_more() {
        out.push(match r.get::<u8>()? {
            event::LOGGED_IN => NetEvent::LoggedIn(LoginInfo {
                serialization_version: r.get()?,
                protocol_version: r.get()?,
                map_seed: r.get()?,
                recommended_send_interval: r.get()?,
                registered: r.get()?,
            }),
            event::PACKET => NetEvent::Packet {
                command: r.get()?,
                payload: read_shared(&batch, r)?,
            },
            event::BLOCK => NetEvent::Block(PackedBlock {
                position: r.get()?,
                content: read_shared(&batch, r)?,
            }),
            event::STATS => NetEvent::Stats(read_stats(r)?),
            event::PASSWORD_CHANGE => NetEvent::PasswordChange { sent: r.get()? },
            event::ALIVE => NetEvent::Alive,
            event::ENDED => NetEvent::Ended(read_ended(r)?),
            _ => return Err(Error::Invalid("unknown event")),
        });
    }
    Ok(())
}

/// Bytes with their length in front.
fn read_shared(batch: &Arc<Vec<u8>>, r: &mut Reader) -> Result<Bytes> {
    let len = r.get::<u32>()? as usize;
    let start = batch.len() - r.remaining();
    r.take(len)?;
    Ok(Bytes {
        batch: batch.clone(),
        range: start..start + len,
    })
}

fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    // Nothing that a page or a server sends in one piece comes near 4 GiB.
    out.extend((bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
}

fn put_logged_in(out: &mut Vec<u8>, info: &LoginInfo) {
    out.extend([event::LOGGED_IN, info.serialization_version]);
    out.extend(info.protocol_version.to_be_bytes());
    out.extend(info.map_seed.to_be_bytes());
    out.extend(info.recommended_send_interval.to_be_bytes());
    out.push(info.registered.into());
}

fn put_packet(out: &mut Vec<u8>, command: u16, payload: &[u8]) {
    out.push(event::PACKET);
    out.extend(command.to_be_bytes());
    put_bytes(out, payload);
}

fn put_stats(out: &mut Vec<u8>, stats: &Stats) {
    out.push(event::STATS);
    for time in [stats.rtt.unwrap_or(Duration::MAX), stats.resend_timeout] {
        let micros = u64::try_from(time.as_micros()).unwrap_or(u64::MAX);
        out.extend(micros.to_be_bytes());
    }
    for count in [
        stats.bytes_sent,
        stats.bytes_received,
        stats.datagrams_sent,
        stats.datagrams_received,
        stats.resends,
    ] {
        out.extend(count.to_be_bytes());
    }
}

fn read_stats(r: &mut Reader) -> Result<Stats> {
    let rtt = r.get::<u64>()?;
    Ok(Stats {
        rtt: (rtt != u64::MAX).then_some(Duration::from_micros(rtt)),
        resend_timeout: Duration::from_micros(r.get()?),
        bytes_sent: r.get()?,
        bytes_received: r.get()?,
        datagrams_sent: r.get()?,
        datagrams_received: r.get()?,
        resends: r.get()?,
    })
}

fn put_ended(out: &mut Vec<u8>, ended: &Ended) {
    out.push(event::ENDED);
    match &ended.cause {
        Cause::Worker => out.push(0),
        Cause::Gateway { code, reason } => {
            out.push(1);
            out.extend(code.to_be_bytes());
            put_bytes(out, reason.as_bytes());
        }
        Cause::Session(kind) => match kind {
            EndKind::Denied(code) => {
                // `DenyCode` converts from its number, but not to it.
                let number = (0..=u8::MAX).find(|&n| DenyCode::from(n) == *code);
                out.extend([2, number.unwrap_or(u8::MAX)]);
            }
            EndKind::DeniedLegacy => out.push(3),
            EndKind::NameNotRegistered => out.push(4),
            EndKind::NameTaken => out.push(5),
            EndKind::NoCommonLoginMethod => out.push(6),
            EndKind::TimedOut => out.push(7),
            EndKind::ClosedByServer => out.push(8),
            EndKind::ProtocolError => out.push(9),
            EndKind::Local => out.push(10),
        },
    }
    out.push(match ended.retry {
        Retry::No => 0,
        Retry::ByHand => 1,
        Retry::Soon => 2,
        Retry::OtherLogin => 3,
    });
    put_bytes(out, ended.message.as_bytes());
}

fn read_ended(r: &mut Reader) -> Result<Ended> {
    let cause = match r.get::<u8>()? {
        0 => Cause::Worker,
        1 => Cause::Gateway {
            code: r.get()?,
            reason: r.string32()?,
        },
        2 => Cause::Session(EndKind::Denied(r.get::<u8>()?.into())),
        3 => Cause::Session(EndKind::DeniedLegacy),
        4 => Cause::Session(EndKind::NameNotRegistered),
        5 => Cause::Session(EndKind::NameTaken),
        6 => Cause::Session(EndKind::NoCommonLoginMethod),
        7 => Cause::Session(EndKind::TimedOut),
        8 => Cause::Session(EndKind::ClosedByServer),
        9 => Cause::Session(EndKind::ProtocolError),
        10 => Cause::Session(EndKind::Local),
        _ => return Err(Error::Invalid("unknown cause of an end")),
    };
    let retry = match r.get::<u8>()? {
        0 => Retry::No,
        1 => Retry::ByHand,
        2 => Retry::Soon,
        3 => Retry::OtherLogin,
        _ => return Err(Error::Invalid("unknown advice after the end")),
    };
    Ok(Ended {
        cause,
        retry,
        message: r.string32()?,
    })
}

// ---- map blocks ----

/// Bytes per node: content, `param1`, `param2`.
const NODE_SIZE: usize = 4;

mod block_flags {
    pub const UNDERGROUND: u8 = 1;
    pub const GENERATED: u8 = 2;
}

/// A map block without its compression. What the server sent is all in here, metadata included.
#[derive(Clone, Debug)]
pub struct PackedBlock {
    pub position: I16Vec3,
    content: Bytes,
}

impl PackedBlock {
    /// Goes through the bytes once. Nearly all of the time is for copying the nodes.
    pub fn unpack(&self) -> Result<MapBlock> {
        let r = &mut Reader::new(&self.content);
        let flags = r.get::<u8>()?;
        let lighting_complete = r.get()?;
        let nodes = r
            .take(NODES_PER_BLOCK * NODE_SIZE)?
            .as_chunks::<NODE_SIZE>()
            .0;
        let nodes: Box<[MapNode]> = nodes
            .iter()
            .map(|&[a, b, param1, param2]| MapNode {
                content: u16::from_le_bytes([a, b]),
                param1,
                param2,
            })
            .collect();
        let mut meta = HashMap::new();
        for _ in 0..r.get::<u16>()? {
            meta.insert(r.get()?, read_node_meta(r)?);
        }
        Ok(MapBlock {
            nodes: nodes.try_into().map_err(|_| Error::Truncated)?,
            is_underground: flags & block_flags::UNDERGROUND != 0,
            generated: flags & block_flags::GENERATED != 0,
            lighting_complete,
            meta,
        })
    }
}

/// Decodes the payload of a block packet. `format` is the serialization version of the login.
fn put_block(out: &mut Vec<u8>, payload: &[u8], format: u8) -> Result<()> {
    let r = &mut Reader::new(payload);
    let position = r.get::<I16Vec3>()?;
    let block = parse_block(r.rest(), format)?;

    out.push(event::BLOCK);
    for n in position.to_array() {
        out.extend(n.to_be_bytes());
    }
    let length_at = out.len();
    out.extend([0; 4]);
    let mut flags = 0;
    if block.is_underground {
        flags |= block_flags::UNDERGROUND;
    }
    if block.generated {
        flags |= block_flags::GENERATED;
    }
    out.push(flags);
    out.extend(block.lighting_complete.to_be_bytes());
    // Little endian, like the page's memory, which spares it a step per node.
    let nodes_at = out.len();
    out.resize(nodes_at + NODES_PER_BLOCK * NODE_SIZE, 0);
    let slots = out[nodes_at..].as_chunks_mut::<NODE_SIZE>().0;
    for (slot, node) in slots.iter_mut().zip(block.nodes.iter()) {
        let [a, b] = node.content.to_le_bytes();
        *slot = [a, b, node.param1, node.param2];
    }
    // One for each of 4096 nodes at most.
    out.extend((block.meta.len() as u16).to_be_bytes());
    for (at, meta) in &block.meta {
        for n in at.to_array() {
            out.extend(n.to_be_bytes());
        }
        put_node_meta(out, meta);
    }
    let length = (out.len() - length_at - 4) as u32;
    out[length_at..length_at + 4].copy_from_slice(&length.to_be_bytes());
    Ok(())
}

fn put_node_meta(out: &mut Vec<u8>, meta: &NodeMeta) {
    out.extend((meta.fields.len() as u32).to_be_bytes());
    for (name, value) in &meta.fields {
        put_bytes(out, name.as_bytes());
        put_bytes(out, value);
        out.push(meta.private.contains(name).into());
    }
    out.extend((meta.inventory.lists.len() as u32).to_be_bytes());
    for list in &meta.inventory.lists {
        put_bytes(out, list.name.as_bytes());
        out.extend(list.width.to_be_bytes());
        out.extend((list.items.len() as u32).to_be_bytes());
        for item in &list.items {
            // Most slots are empty, and a hostile server can ask for very many of them.
            out.push((!item.is_empty()).into());
            if item.is_empty() {
                continue;
            }
            put_bytes(out, item.name.as_bytes());
            out.extend(item.count.to_be_bytes());
            out.extend(item.wear.to_be_bytes());
            out.extend((item.meta.len() as u32).to_be_bytes());
            for (name, value) in &item.meta {
                put_bytes(out, name.as_bytes());
                put_bytes(out, value);
            }
        }
    }
}

fn read_node_meta(r: &mut Reader) -> Result<NodeMeta> {
    let mut meta = NodeMeta::default();
    for _ in 0..r.get::<u32>()? {
        let name = r.string32()?;
        let value = r.bytes32()?.to_vec();
        if r.get()? {
            meta.private.insert(name.clone());
        }
        meta.fields.insert(name, value);
    }
    let mut inventory = Inventory::default();
    for _ in 0..r.get::<u32>()? {
        let mut list = InventoryList {
            name: r.string32()?,
            width: r.get()?,
            items: Vec::new(),
        };
        for _ in 0..r.get::<u32>()? {
            let mut item = ItemStack::default();
            if r.get()? {
                item.name = r.string32()?;
                item.count = r.get()?;
                item.wear = r.get()?;
                for _ in 0..r.get::<u32>()? {
                    item.meta.insert(r.string32()?, r.bytes32()?.to_vec());
                }
            }
            list.items.push(item);
        }
        inventory.lists.push(list);
    }
    meta.inventory = inventory;
    Ok(meta)
}

// ---- the worker's part ----

enum State {
    /// The WebSocket is not open yet.
    Opening {
        config: Box<SessionConfig>,
        deadline: Duration,
    },
    Open(Box<Session>),
    Over,
}

/// What the caller has to do after [`Driver::poll`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    /// To be sent in this order, each as one binary message.
    pub datagrams: Vec<Vec<u8>>,
    /// When to poll again at the latest. `None` once the connection is over: then close the
    /// WebSocket.
    pub wake_at: Option<Duration>,
}

/// Runs the connection of one player to one server.
///
/// `now` is the time since any fixed moment. After each call that passes something in, or after a
/// few of them in quick succession, call [`poll`](Self::poll): only that sends anything, and the
/// sooner it acknowledges what has arrived, the faster the server sends more.
pub struct Driver {
    state: State,
    /// Format of the map blocks.
    block_format: u8,
    /// The server has let the player in.
    was_in: bool,
    stats_due: Duration,
    // For the page. Kept as they are until asked for, because decoding blocks takes a while.
    events: Vec<SessionEvent>,
    stats: Option<Stats>,
    seen: Seen,
    /// Something new has come and the page does not know yet.
    has_news: bool,
    is_alive: bool,
    ended: Option<Ended>,
}

/// Remembers datagrams, to tell a server that is there from one that only seems to be.
///
/// A Luanti server that shuts down stops listening first. It goes on sending what it has in line,
/// the same again and again because it hears no acknowledgement, and a ping every five seconds,
/// for half a minute or longer. One that listens acknowledges the pings that we send as often.
#[derive(Default)]
struct Seen {
    hashes: HashSet<u64>,
    order: VecDeque<u64>,
}

impl Seen {
    /// More than a server usually has under way at once.
    const LIMIT: usize = 8192;

    /// Whether this one is no ping and has not come before, byte for byte.
    fn is_new(&mut self, datagram: &[u8]) -> bool {
        // After seven bytes of header: a reliable packet, its number, and in it a ping.
        if matches!(datagram.get(7..), Some([3, _, _, 0, 2])) {
            return false;
        }
        let mut hasher = DefaultHasher::new();
        hasher.write(datagram);
        let hash = hasher.finish();
        if !self.hashes.insert(hash) {
            return false;
        }
        self.order.push_back(hash);
        if self.order.len() > Self::LIMIT
            && let Some(oldest) = self.order.pop_front()
        {
            self.hashes.remove(&oldest);
        }
        true
    }
}

impl Driver {
    /// `login` is what [`Login::into_bytes`] made. `seed` must come from a cryptographic random
    /// source, and be another one for every connection.
    pub fn new(now: Duration, mut login: Vec<u8>, seed: [u8; 32]) -> Result<Self> {
        let who = Login::read(&login);
        wipe(&mut login);
        let Login {
            name,
            password,
            language,
            mode,
        } = who?;
        let mut config = SessionConfig::new(&name, &password, seed);
        wipe(&mut password.into_bytes());
        config.language = language;
        config.login_mode = mode;
        config.connect_timeout = LOGIN_TIMEOUT;
        Ok(Driver {
            state: State::Opening {
                config: Box::new(config),
                deadline: now + OPEN_TIMEOUT,
            },
            block_format: 0,
            was_in: false,
            stats_due: now,
            events: Vec::new(),
            stats: None,
            seen: Seen::default(),
            has_news: false,
            is_alive: false,
            ended: None,
        })
    }

    /// The WebSocket is open.
    pub fn opened(&mut self, now: Duration) {
        match std::mem::replace(&mut self.state, State::Over) {
            State::Opening { config, .. } => {
                self.state = State::Open(Box::new(Session::new(now, *config)));
            }
            other => self.state = other,
        }
    }

    /// The WebSocket is closed, by the gateway or because it could not be opened.
    pub fn closed(&mut self, code: u16, reason: &str) {
        let was_open = match self.state {
            State::Opening { .. } => false,
            State::Open(_) => true,
            State::Over => return,
        };
        self.end(Ended::closed(code, reason, was_open));
    }

    /// The player leaves.
    pub fn disconnect(&mut self, now: Duration) {
        match &mut self.state {
            // The next poll sends the goodbye and reports the end.
            State::Open(session) => session.disconnect(now),
            State::Opening { .. } => self.end(Ended {
                message: String::new(),
                retry: Retry::No,
                cause: Cause::Session(EndKind::Local),
            }),
            State::Over => {}
        }
    }

    /// A message has arrived on the WebSocket.
    pub fn receive(&mut self, now: Duration, datagram: &[u8]) {
        let State::Open(session) = &mut self.state else { return };
        match session.receive_datagram(now, datagram) {
            Ok(()) => self.has_news |= self.seen.is_new(datagram),
            Err(error) => log::debug!("ignoring a datagram: {error}"),
        }
    }

    /// Takes in what [`Requests`] collected.
    pub fn request(&mut self, now: Duration, requests: &[u8]) -> Result<()> {
        let r = &mut Reader::new(requests);
        while r.has_more() {
            let kind = r.get::<u8>()?;
            let State::Open(session) = &mut self.state else {
                log::warn!("there is no connection for what the page wants to send");
                return Ok(());
            };
            match kind {
                request::COMMAND => {
                    let command = r.get()?;
                    if let Err(error) = session.send(now, command, r.bytes32()?) {
                        log::warn!("command {command:#04x} is not sent: {error}");
                    }
                }
                request::CHANGE_PASSWORD => {
                    let (old, new) = (r.string32()?, r.string32()?);
                    if let Err(error) = session.change_password(now, &old, &new) {
                        log::warn!("the password stays the same: {error}");
                        self.events.push(SessionEvent::PasswordChangeDenied);
                    }
                    wipe(&mut old.into_bytes());
                    wipe(&mut new.into_bytes());
                }
                _ => return Err(Error::Invalid("unknown request")),
            }
        }
        Ok(())
    }

    /// Runs the timers and says what has to be sent now.
    pub fn poll(&mut self, now: Duration) -> Output {
        let session = match &mut self.state {
            State::Opening { deadline, .. } => {
                let deadline = *deadline;
                if now < deadline {
                    return Output {
                        wake_at: Some(deadline),
                        ..Output::default()
                    };
                }
                self.end(Ended::closed(ABNORMAL_CLOSURE, "", false));
                return Output::default();
            }
            State::Open(session) => session,
            State::Over => return Output::default(),
        };
        let mut output = session.poll(now);
        let mut end = None;
        for event in output.events {
            match event {
                SessionEvent::Ended(e) => end = Some(e),
                event => {
                    self.was_in |= matches!(event, SessionEvent::LoggedIn(_));
                    self.events.push(event);
                }
            }
        }
        if end.is_some() && !session.is_finished() {
            output.datagrams.extend(session.poll(now).datagrams);
        }
        if now >= self.stats_due || end.is_some() {
            self.stats_due = now + STATS_INTERVAL;
            self.stats = Some(session.stats());
            self.is_alive |= std::mem::take(&mut self.has_news);
        }
        // The page takes the time at which it hears of news for the time at which they came.
        if self.has_news {
            output.next_deadline = output.next_deadline.map(|at| at.min(self.stats_due));
        }
        if let Some(end) = end {
            self.end(Ended::of_session(end, self.was_in));
            output.next_deadline = None;
        }
        Output {
            datagrams: output.datagrams,
            wake_at: output.next_deadline,
        }
    }

    /// All events since the last call, as one batch for [`read_events`]. Ask for it after sending
    /// the datagrams, not before.
    pub fn take_batch(&mut self) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        for event in self.events.drain(..) {
            match event {
                SessionEvent::LoggedIn(info) => {
                    self.block_format = info.serialization_version;
                    put_logged_in(&mut out, &info);
                }
                SessionEvent::Packet { command, payload } => {
                    if command == BLOCKDATA {
                        match put_block(&mut out, &payload, self.block_format) {
                            Ok(()) => continue,
                            Err(error) => log::warn!("cannot read a map block: {error}"),
                        }
                    }
                    put_packet(&mut out, command, &payload);
                }
                SessionEvent::PasswordChangeSent => out.extend([event::PASSWORD_CHANGE, 1]),
                SessionEvent::PasswordChangeDenied => out.extend([event::PASSWORD_CHANGE, 0]),
                // Never put into the list: see `poll`.
                SessionEvent::Ended(_) => {}
            }
        }
        if let Some(stats) = self.stats.take() {
            put_stats(&mut out, &stats);
        }
        if std::mem::take(&mut self.is_alive) {
            out.push(event::ALIVE);
        }
        if let Some(ended) = self.ended.take() {
            put_ended(&mut out, &ended);
        }
        (!out.is_empty()).then_some(out)
    }

    fn end(&mut self, ended: Ended) {
        self.state = State::Over;
        self.ended = Some(ended);
    }
}

// A server's end of the transport and a simulated network.
#[cfg(test)]
#[path = "../../ruanti-net/tests/common/mod.rs"]
mod common;

#[cfg(test)]
mod tests {
    use super::common::{AWFUL, Client, LinkQuality, PERFECT, World, ms};
    use super::*;
    use ruanti_net::command::{to_client, to_server};

    const START: Duration = ms(7000);

    fn login() -> Login {
        Login {
            name: "Some_Player".into(),
            password: "pässword".into(),
            language: "de".into(),
            mode: LoginMode::Any,
        }
    }

    fn driver() -> Driver {
        Driver::new(START, login().into_bytes(), [5; 32]).unwrap()
    }

    fn events(driver: &mut Driver) -> Vec<NetEvent> {
        let mut events = Vec::new();
        if let Some(batch) = driver.take_batch() {
            read_events(batch, &mut events).unwrap();
        }
        events
    }

    fn ended(events: &[NetEvent]) -> &Ended {
        match events {
            [.., NetEvent::Ended(ended)] => ended,
            other => panic!("expected the end, got {other:?}"),
        }
    }

    /// The driver as the worker's script uses it, with timers that may be as slow as those of a
    /// hidden tab.
    struct Worker {
        driver: Driver,
        /// Time between two moments at which timers fire.
        timers: Option<Duration>,
        has_received: bool,
        sent_at: Vec<Duration>,
    }

    impl Client for Worker {
        type Event = NetEvent;

        fn receive(&mut self, now: Duration, datagram: &[u8]) {
            self.has_received = true;
            self.driver.receive(now, datagram);
        }

        fn poll(&mut self, now: Duration) -> (Vec<NetEvent>, Vec<Vec<u8>>, Option<Duration>) {
            if let Some(every) = self.timers
                && !std::mem::take(&mut self.has_received)
                && !now.as_nanos().is_multiple_of(every.as_nanos())
            {
                return (Vec::new(), Vec::new(), None);
            }
            let output = self.driver.poll(now);
            self.sent_at.extend(output.datagrams.iter().map(|_| now));
            (events(&mut self.driver), output.datagrams, output.wake_at)
        }
    }

    /// A game server that lets everybody in.
    struct Game {
        world: World<Worker>,
        handled: usize,
        received: Vec<(u16, Vec<u8>)>,
    }

    impl Game {
        fn new(quality: LinkQuality) -> Self {
            let mut driver = driver();
            driver.opened(START);
            let worker = Worker {
                driver,
                timers: None,
                has_received: false,
                sent_at: Vec::new(),
            };
            Game {
                world: World::new(worker, START, quality, 1),
                handled: 0,
                received: Vec::new(),
            }
        }

        /// After the login, with nothing reported but that.
        fn joined(quality: LinkQuality) -> Self {
            let mut game = Game::new(quality);
            game.run_until(|w| w.events.iter().any(|e| matches!(e, NetEvent::LoggedIn(_))));
            game.run_for(ms(1500));
            game.world.events.clear();
            game
        }

        fn run_until(&mut self, mut done: impl FnMut(&World<Worker>) -> bool) {
            let Game {
                world,
                handled,
                received,
            } = self;
            world.run_until(ms(3_600_000), |world| {
                while let Some((_, message)) = world.server.received.get(*handled).cloned() {
                    *handled += 1;
                    let command = u16::from_be_bytes([message[0], message[1]]);
                    match command {
                        to_server::INIT if world.server.received.len() < 4 => {
                            // Versions, and that this name has to register.
                            let hello = [29, 0, 0, 0, 50, 0, 0, 0, 4, 0, 0];
                            world.server.send_command(to_client::HELLO, &hello);
                        }
                        to_server::FIRST_SRP => {
                            let mut accept = vec![0; 12];
                            accept.extend(0x1122_3344_5566_7788_u64.to_be_bytes());
                            accept.extend(0.09_f32.to_be_bytes());
                            accept.extend([0, 0, 0, 4]);
                            world.server.send_command(to_client::AUTH_ACCEPT, &accept);
                        }
                        _ => {}
                    }
                    received.push((command, message[2..].to_vec()));
                }
                done(world)
            });
        }

        fn run_for(&mut self, time: Duration) {
            let end = self.world.now + time;
            self.run_until(|w| w.now >= end);
        }

        fn request(&mut self, fill: impl FnOnce(&mut Requests)) {
            let mut requests = Requests::default();
            fill(&mut requests);
            let now = self.world.now;
            self.world
                .client
                .driver
                .request(now, requests.as_bytes())
                .unwrap();
        }
    }

    /// The same data as a zstd frame that does not compress.
    fn zstd_frame(data: &[u8]) -> Vec<u8> {
        // Magic, no options, a window of 1 MiB. Then one raw block, which is also the last.
        let block = (data.len() as u32) << 3 | 1;
        [
            &[0x28, 0xB5, 0x2F, 0xFD, 0, 0x50],
            &block.to_le_bytes()[..3],
            data,
        ]
        .concat()
    }

    const POSITION: I16Vec3 = I16Vec3::new(-3, 0, 2047);

    /// A block packet of format 29 in which no two nodes are the same.
    fn block_packet(flags: u8, meta: &[u8]) -> Vec<u8> {
        let mut data = vec![flags, 0xAB, 0xCD, 2, 2];
        data.extend((0..4096u16).flat_map(|i| (i * 16 + 1).to_be_bytes()));
        data.extend((0..4096u16).map(|i| i as u8));
        data.extend((0..4096u16).map(|i| (i >> 5) as u8));
        data.extend(meta);
        let position: Vec<u8> = POSITION
            .to_array()
            .iter()
            .flat_map(|n| n.to_be_bytes())
            .collect();
        [&position[..], &zstd_frame(&data), &[1]].concat()
    }

    /// Metadata of a chest at (15, 0, 1) and of a sign at (0, 2, 0).
    fn metadata() -> Vec<u8> {
        let mut out = vec![2, 0, 2];
        out.extend((256u16 + 15).to_be_bytes());
        out.extend([0, 0, 0, 2]);
        out.extend(b"\0\x08infotext\0\0\0\x05Chest\0");
        out.extend(b"\0\x05owner\0\0\0\x02\xFF\0\x01");
        out.extend(b"List main 5\nWidth 3\nItem default:dirt 42\nEmpty\n");
        out.extend(
            b"Item default:sword 1 1234 \"\\u0001k\\u0002v \xC3\xA4\\u0003\"\nEmpty\nEmpty\n",
        );
        out.extend(b"EndInventoryList\nList empty 0\nEndInventoryList\nEndInventory\n");
        out.extend(32u16.to_be_bytes());
        out.extend([0, 0, 0, 1]);
        out.extend(b"\0\x04text\0\0\0\0\0");
        out.extend(b"EndInventory\n");
        out
    }

    fn assert_same(ours: &MapBlock, theirs: &MapBlock) {
        assert!(ours.nodes == theirs.nodes);
        assert_eq!(ours.is_underground, theirs.is_underground);
        assert_eq!(ours.generated, theirs.generated);
        assert_eq!(ours.lighting_complete, theirs.lighting_complete);
        assert_eq!(ours.meta, theirs.meta);
    }

    #[test]
    fn names_the_server_like_the_gateway_expects() {
        let preset = Target::Preset("play".into());
        assert_eq!(
            preset.url("https://example.org"),
            "wss://example.org/ruanti/connect?server=play"
        );
        let address = |host: &str| Target::Address {
            host: host.into(),
            port: 30000,
        };
        assert_eq!(
            address("[2a01::1]").url("http://127.0.0.1:8080"),
            "ws://127.0.0.1:8080/ruanti/connect?host=%5B2a01%3A%3A1%5D&port=30000"
        );
        assert_eq!(percent_encoded("a-Z_0.~&=ü/"), "a-Z_0.~%26%3D%C3%BC%2F");
        let media = Target::Preset("play".into());
        assert_eq!(
            media.media_url("https://example.org", "http://m.example.net/a b/", "index.mth"),
            "https://example.org/ruanti/media?server=play\
             &base=http%3A%2F%2Fm.example.net%2Fa%20b%2F&file=index.mth"
        );
    }

    #[test]
    fn logs_in() {
        let mut game = Game::new(PERFECT);
        game.run_until(|w| w.events.iter().any(|e| matches!(e, NetEvent::LoggedIn(_))));
        let Some(NetEvent::LoggedIn(info)) = game.world.events.last() else {
            panic!()
        };
        let expected = LoginInfo {
            serialization_version: 29,
            protocol_version: 50,
            map_seed: 0x1122_3344_5566_7788,
            recommended_send_interval: 0.09,
            registered: true,
        };
        assert_eq!(*info, expected);
        game.run_for(ms(200));
        // Name and language have reached the server, the password has not.
        let sent = |command| {
            let mut all = game.received.iter().filter(move |(c, _)| *c == command);
            &all.next().unwrap().1[..]
        };
        assert_eq!(sent(to_server::INIT)[9..], *b"Some_Player");
        assert_eq!(sent(to_server::INIT2), b"\0\x02de");
        assert!(
            !game
                .received
                .iter()
                .any(|(_, p)| p.windows(4).any(|w| w == b"word"))
        );
    }

    #[test]
    fn passes_packets_in_order_over_an_awful_link() {
        let mut game = Game::joined(AWFUL);
        let block = block_packet(8, &metadata());
        let packets = [
            (to_client::NODEDEF, vec![7; 70_000]),
            (to_client::BLOCKDATA, block.clone()),
            (to_client::DEATHSCREEN_LEGACY, vec![]),
            (to_client::CHAT_MESSAGE, b"hi".to_vec()),
        ];
        for (command, payload) in &packets {
            game.world.server.send_command(*command, payload);
        }
        game.run_until(|w| {
            w.events
                .iter()
                .any(|e| matches!(e, NetEvent::Packet { command: 0x2F, .. }))
        });
        let events: Vec<_> = game
            .world
            .events
            .iter()
            .filter(|e| !matches!(e, NetEvent::Stats(_) | NetEvent::Alive))
            .collect();
        let [
            NetEvent::Packet {
                command: to_client::NODEDEF,
                payload: nodes,
            },
            NetEvent::Block(packed),
            NetEvent::Packet {
                command: to_client::DEATHSCREEN_LEGACY,
                payload: nothing,
            },
            NetEvent::Packet {
                command: to_client::CHAT_MESSAGE,
                payload: chat,
            },
        ] = events[..]
        else {
            panic!("{events:?}");
        };
        assert_eq!(
            (&nodes[..], &nothing[..], &chat[..]),
            (&packets[0].1[..], &[][..], &b"hi"[..])
        );
        assert_eq!(packed.position, POSITION);
        assert_same(
            &packed.unpack().unwrap(),
            &parse_block(&block[6..], 29).unwrap(),
        );

        game.request(|r| {
            r.command(to_server::CHAT_MESSAGE, b"one");
            r.command(0x7777, b"no such command");
            r.command(to_server::GOTBLOCKS, &[1; 700]);
            r.command(to_server::RESPAWN_LEGACY, b"");
        });
        game.run_for(ms(10_000));
        let received = |command| game.received.iter().filter(move |(c, _)| *c == command);
        assert!(
            received(to_server::CHAT_MESSAGE)
                .map(|(_, p)| &p[..])
                .eq([b"one"])
        );
        assert!(
            received(to_server::GOTBLOCKS)
                .map(|(_, p)| &p[..])
                .eq([[1; 700]])
        );
        assert_eq!(received(to_server::RESPAWN_LEGACY).count(), 1);
    }

    fn block_event(payload: &[u8], format: u8) -> NetEvent {
        let mut driver = driver();
        driver.block_format = format;
        let payload = payload.to_vec();
        driver.events.push(SessionEvent::Packet {
            command: BLOCKDATA,
            payload,
        });
        let mut events = events(&mut driver);
        assert_eq!(events.len(), 1);
        events.remove(0)
    }

    #[test]
    fn unpacked_blocks_have_everything() {
        for (flags, meta) in [(0, vec![0]), (9, metadata()), (1, vec![0]), (8, metadata())] {
            let packet = block_packet(flags, &meta);
            let NetEvent::Block(packed) = block_event(&packet, 29) else {
                panic!()
            };
            let block = packed.unpack().unwrap();
            assert_eq!(packed.position, POSITION);
            assert_eq!(
                (block.is_underground, block.generated),
                (flags & 1 != 0, flags & 8 == 0)
            );
            assert_eq!(block.lighting_complete, 0xABCD);
            let last = MapNode {
                content: 0xFFF1,
                param1: 0xFF,
                param2: 0x7F,
            };
            assert_eq!((block.nodes[4095], block.nodes[1].content), (last, 17));
            assert_eq!(block.meta.len(), if meta.len() > 1 { 2 } else { 0 });
            assert_same(&block, &parse_block(&packet[6..], 29).unwrap());
        }
        let NetEvent::Block(packed) = block_event(&block_packet(0, &metadata()), 29) else {
            panic!()
        };
        let block = packed.unpack().unwrap();
        let chest = &block.meta[&I16Vec3::new(15, 0, 1)];
        assert_eq!(
            (&chest.fields["owner"][..], chest.private.len()),
            (&[0xFF, 0][..], 1)
        );
        let main = chest.inventory.list("main").unwrap();
        assert_eq!(
            (main.width, main.items.len(), main.items[0].count),
            (3, 5, 42)
        );
        assert_eq!(
            (main.items[2].wear, main.items[2].meta_str("k")),
            (1234, Some("v ä"))
        );
        assert!(main.items[1].is_empty() && chest.inventory.list("empty").is_some());
    }

    #[test]
    fn blocks_that_cannot_be_read_stay_packets() {
        let good = block_packet(0, &[0]);
        for (packet, format) in [(&good[..good.len() / 2], 29), (&good[..3], 29), (&good, 99)] {
            let NetEvent::Packet {
                command: BLOCKDATA,
                payload,
            } = block_event(packet, format)
            else {
                panic!()
            };
            assert_eq!(&payload[..], packet);
        }
    }

    /// Browsers let a hidden tab's timers fire once a second, some only once a minute. What
    /// arrives on the WebSocket still wakes the worker.
    #[test]
    fn a_hidden_tab_stays_connected() {
        let mut game = Game::joined(PERFECT);
        game.world.client.timers = Some(ms(60_000));
        let first = game.world.client.sent_at.len();
        for _ in 0..200 {
            // Servers send a ping after five seconds without anything else.
            game.world
                .server
                .send_command(to_client::TIME_OF_DAY, &[0; 6]);
            game.run_for(ms(5000));
        }
        let packets = |e: &&NetEvent| matches!(e, NetEvent::Packet { .. });
        assert_eq!(game.world.events.iter().filter(packets).count(), 200);
        assert!(!game.world.server.said_goodbye);
        // A server gives up after half a minute without a sign of life.
        let sent_at = &game.world.client.sent_at[first..];
        assert!(sent_at.windows(2).all(|w| w[1] - w[0] < ms(10_000)));
    }

    #[test]
    fn leaving_says_goodbye() {
        let mut game = Game::joined(PERFECT);
        let now = game.world.now;
        game.world.client.driver.disconnect(now);
        let (events, datagrams, wake_at) = game.world.client.poll(now);
        assert_eq!(wake_at, None);
        assert!(datagrams.last().unwrap().ends_with(&[0, 0, 3]));
        let expected = Ended {
            message: String::new(),
            retry: Retry::No,
            cause: Cause::Session(EndKind::Local),
        };
        assert_eq!(*ended(&events), expected);
        // Whatever comes after that has no effect.
        let driver = &mut game.world.client.driver;
        driver.closed(1000, "");
        driver.receive(now, &datagrams[0]);
        driver.disconnect(now);
        assert_eq!(driver.poll(now + ms(100_000)), Output::default());
        assert_eq!(driver.take_batch(), None);
    }

    #[test]
    fn a_kick_is_passed_on() {
        for reconnect in [0, 1] {
            let mut game = Game::joined(PERFECT);
            let reason = [&[11, 0, 4][..], b"Bye!", &[reconnect]].concat();
            game.world
                .server
                .send_command(to_client::ACCESS_DENIED, &reason);
            game.run_until(|w| w.server.said_goodbye);
            let expected = Ended {
                message: "Bye!".into(),
                retry: Retry::ByHand,
                cause: Cause::Session(EndKind::Denied(DenyCode::Shutdown)),
            };
            assert_eq!(*ended(&game.world.events), expected);
        }
    }

    #[test]
    fn an_end_without_a_reason() {
        let message = |kind, reason: &str| {
            let end = End { kind, reason: reason.into(), reconnect: false };
            Ended::of_session(end, true).message
        };
        // What the session says is in its private constant; this fails if that changes.
        let mut game = Game::joined(PERFECT);
        game.world.server.send_command(to_client::ACCESS_DENIED, &[]);
        game.run_until(|w| w.server.said_goodbye);
        assert_eq!(ended(&game.world.events).message, NO_REASON);
        let aborted = "Connection aborted (protocol error?).";
        for kind in [EndKind::ClosedByServer, EndKind::Denied(DenyCode::CustomString), EndKind::DeniedLegacy] {
            assert_eq!(message(kind, aborted), NO_REASON);
        }
        assert_eq!(message(EndKind::ProtocolError, aborted), NOT_UNDERSTOOD);
        assert_eq!(message(EndKind::Denied(DenyCode::CustomString), "Out!"), "Out!");
        assert_eq!(message(EndKind::TimedOut, "Connection timed out."), "Connection timed out.");
    }

    #[test]
    fn repetitions_are_no_sign_of_life() {
        let mut game = Game::joined(PERFECT);
        game.run_for(ms(20_000));
        let alive = game.world.events.iter().filter(|e| matches!(e, NetEvent::Alive)).count();
        // An idle server still says something every five seconds.
        assert!((3..=20).contains(&alive), "{alive}");

        let mut seen = Seen::default();
        assert!(seen.is_new(b"one") && seen.is_new(b"two"));
        assert!(!seen.is_new(b"one") && !seen.is_new(b"two"));
        let header = [0x4f, 0x45, 0x74, 0x03, 0, 1, 0];
        assert!(!seen.is_new(&[&header[..], &[3, 0xff, 0xdc, 0, 2]].concat()));
        // An acknowledgement.
        assert!(seen.is_new(&[&header[..], &[0, 0, 0xff, 0xdc]].concat()));
        for n in 0..Seen::LIMIT as u32 {
            assert!(seen.is_new(&n.to_be_bytes()));
        }
        assert_eq!(seen.hashes.len(), Seen::LIMIT);
        assert!(seen.is_new(b"one"));
    }

    #[test]
    fn what_to_do_after_the_end() {
        let retry = |kind, reason: &str, was_in| {
            let end = End { kind, reason: reason.into(), reconnect: false };
            Ended::of_session(end, was_in).retry
        };
        let custom = EndKind::Denied(DenyCode::CustomString);
        assert_eq!(retry(custom, "Kicked: out you go", true), Retry::ByHand);
        assert_eq!(retry(custom, "Members only", false), Retry::OtherLogin);
        for was_in in [true, false] {
            assert_eq!(retry(custom, "Your IP is banned. Banned name was sam", was_in), Retry::No);
            assert_eq!(retry(custom, "Kicked: Ban: griefing", was_in), Retry::No);
            assert_eq!(retry(EndKind::Denied(DenyCode::Shutdown), "", was_in), Retry::ByHand);
            assert_eq!(retry(EndKind::TimedOut, "", was_in), Retry::ByHand);
        }
        assert_eq!(retry(custom, "Kicked: no more bananas, urban sam", true), Retry::ByHand);
        assert_eq!(retry(EndKind::Denied(DenyCode::WrongPassword), "", false), Retry::OtherLogin);
        assert_eq!(retry(EndKind::Denied(DenyCode::AlreadyConnected), "", false), Retry::ByHand);
    }

    #[test]
    fn a_closed_socket_ends_everything() {
        for (code, reason, message, retry) in [
            (
                4404,
                "The server name was not found.",
                "The server name was not found.",
                Retry::No,
            ),
            (4502, "Unreachable.", "Unreachable.", Retry::ByHand),
            (4409, "Full.", "Full.", Retry::ByHand),
            (
                1001,
                "",
                "The gateway has closed the connection (code 1001).",
                Retry::Soon,
            ),
            (
                1006,
                "",
                "The connection to the gateway is lost.",
                Retry::ByHand,
            ),
        ] {
            let mut game = Game::joined(PERFECT);
            let driver = &mut game.world.client.driver;
            driver.closed(code, reason);
            let cause = Cause::Gateway {
                code,
                reason: reason.into(),
            };
            assert_eq!(
                *ended(&events(driver)),
                Ended {
                    message: message.into(),
                    retry,
                    cause
                }
            );
            assert_eq!(driver.poll(game.world.now), Output::default());
        }
    }

    #[test]
    fn waits_for_the_socket() {
        let mut waiting = driver();
        let patient = waiting.poll(START + ms(15_000));
        assert_eq!(
            patient,
            Output {
                datagrams: vec![],
                wake_at: Some(START + OPEN_TIMEOUT)
            }
        );
        assert!(waiting.take_batch().is_none());
        // Nothing can be sent yet.
        let mut requests = Requests::default();
        requests.command(to_server::CHAT_MESSAGE, b"early");
        waiting.request(START, requests.as_bytes()).unwrap();
        assert_eq!(waiting.poll(START + OPEN_TIMEOUT), Output::default());
        let unreachable = "The gateway cannot be reached.";
        assert_eq!(ended(&events(&mut waiting)).message, unreachable);

        let mut refused = driver();
        refused.closed(1006, "");
        assert_eq!(ended(&events(&mut refused)).message, unreachable);

        let mut left = driver();
        left.disconnect(START);
        assert_eq!(
            ended(&events(&mut left)).cause,
            Cause::Session(EndKind::Local)
        );
        assert_eq!(left.poll(START).wake_at, None);
        left.opened(START);
        assert_eq!(left.poll(START), Output::default());

        // The time for the login only starts when the socket is open.
        let mut late = driver();
        late.opened(START + ms(18_000));
        assert!(!late.poll(START + ms(18_100)).datagrams.is_empty());
        let mut now = START + ms(18_100);
        while let Some(at) = late.poll(now).wake_at {
            now = at.max(now + ms(1));
        }
        assert_eq!(now, START + ms(18_000) + LOGIN_TIMEOUT);
        let timed_out = events(&mut late);
        assert_eq!(ended(&timed_out).cause, Cause::Session(EndKind::TimedOut));
        assert_eq!(ended(&timed_out).retry, Retry::ByHand);
    }

    #[test]
    fn reports_a_password_change() {
        let mut game = Game::joined(PERFECT);
        // This server offers no way to prove the old password.
        game.request(|r| r.change_password("pässword", "new"));
        let reported = events(&mut game.world.client.driver);
        assert!(matches!(
            reported[..],
            [NetEvent::PasswordChange { sent: false }]
        ));
        let mut out = vec![];
        read_events(vec![event::PASSWORD_CHANGE, 1], &mut out).unwrap();
        assert!(matches!(out[..], [NetEvent::PasswordChange { sent: true }]));
    }

    #[test]
    fn measures() {
        let mut game = Game::joined(PERFECT);
        game.run_for(ms(20_000));
        let stats: Vec<&Stats> = game
            .world
            .events
            .iter()
            .filter_map(|e| {
                if let NetEvent::Stats(s) = e {
                    Some(s)
                } else {
                    None
                }
            })
            .collect();
        // Only as often as there is something else to do: here, a ping every five seconds.
        assert!((3..=20).contains(&stats.len()), "{}", stats.len());
        // Two ways of 10 ms each, and up to one tick of the server.
        let rtt = stats.last().unwrap().rtt.unwrap();
        assert!((ms(20)..=ms(40)).contains(&rtt), "{rtt:?}");
        assert!(stats.is_sorted_by_key(|s| s.bytes_sent));
        for expected in [
            Stats::default(),
            Stats {
                rtt: Some(Duration::from_micros(123_456)),
                resend_timeout: ms(500),
                bytes_sent: 1,
                bytes_received: 1 << 40,
                datagrams_sent: 3,
                datagrams_received: 4,
                resends: 5,
            },
        ] {
            let (mut batch, mut out) = (vec![], vec![]);
            put_stats(&mut batch, &expected);
            read_events(batch, &mut out).unwrap();
            assert!(matches!(&out[..], [NetEvent::Stats(s)] if *s == expected));
        }
    }

    #[test]
    fn every_end_survives_the_way_to_the_page() {
        let denied = (0..=u8::MAX).map(|n| EndKind::Denied(n.into()));
        let kinds = denied.chain([
            EndKind::DeniedLegacy,
            EndKind::NameNotRegistered,
            EndKind::NameTaken,
            EndKind::NoCommonLoginMethod,
            EndKind::TimedOut,
            EndKind::ClosedByServer,
            EndKind::ProtocolError,
            EndKind::Local,
        ]);
        let causes = kinds.map(Cause::Session).chain([
            Cause::Worker,
            Cause::Gateway {
                code: 4404,
                reason: "ü".into(),
            },
        ]);
        for cause in causes {
            for retry in [Retry::No, Retry::OtherLogin, Retry::ByHand, Retry::Soon] {
                let expected = Ended {
                    message: "Ende".into(),
                    retry,
                    cause: cause.clone(),
                };
                let (mut batch, mut out) = (vec![], vec![]);
                put_ended(&mut batch, &expected);
                read_events(batch, &mut out).unwrap();
                assert_eq!(*ended(&out), expected);
            }
        }
    }

    #[test]
    fn login_survives_the_way_to_the_worker() {
        for mode in [
            LoginMode::Any,
            LoginMode::LoginOnly,
            LoginMode::RegisterOnly,
        ] {
            let read = Login::read(&Login { mode, ..login() }.into_bytes()).unwrap();
            assert_eq!((&*read.name, &*read.password), ("Some_Player", "pässword"));
            assert_eq!((&*read.language, read.mode), ("de", mode));
        }
        let bytes = login().into_bytes();
        for n in 0..bytes.len() {
            assert!(Driver::new(START, bytes[..n].to_vec(), [0; 32]).is_err());
        }
    }

    /// Both sides come from one build, so this never happens. If it does, it must be an error.
    #[test]
    fn damaged_batches_do_not_panic() {
        let mut driver = driver();
        driver.block_format = 29;
        let payload = block_packet(0, &metadata());
        driver.events.push(SessionEvent::Packet {
            command: BLOCKDATA,
            payload,
        });
        driver.events.push(SessionEvent::Packet {
            command: 1,
            payload: vec![1, 2, 3],
        });
        driver.closed(4404, "gone");
        let batch = driver.take_batch().unwrap();
        let try_it = |batch: Vec<u8>| {
            let mut out = Vec::new();
            let result = read_events(batch, &mut out);
            for event in out {
                if let NetEvent::Block(block) = event {
                    let _ = block.unpack();
                }
            }
            result
        };
        assert!(try_it(batch.clone()).is_ok());
        let edges = (0..40).chain(batch.len() - 300..batch.len());
        for n in edges.clone() {
            // A cut between two events leaves a shorter but good batch.
            let _ = try_it(batch[..n].to_vec());
            for value in [0, 1, 0x7F, 0xFF] {
                let mut damaged = batch.clone();
                damaged[n] = value;
                let _ = try_it(damaged);
            }
        }
        assert!(try_it(batch[..batch.len() - 1].to_vec()).is_err());

        let mut requests = Requests::default();
        requests.command(to_server::CHAT_MESSAGE, b"hi");
        requests.change_password("a", "b");
        for n in 1..requests.as_bytes().len() {
            let mut game = Game::joined(PERFECT);
            let now = game.world.now;
            let result = game
                .world
                .client
                .driver
                .request(now, &requests.as_bytes()[..n]);
            assert_eq!(result.is_err(), n != 9, "{n}");
        }
    }

    /// Runs what a real server with Mineclonia sent through the whole way to the page. The
    /// recordings are not part of the source, see `crates/ruanti-proto/examples/capture.rs`.
    #[test]
    fn replays_a_real_server() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.run/rec-514/rec");
        let Ok(files) = std::fs::read_dir(folder) else {
            println!("skipped: there are no recordings in {folder}");
            return;
        };
        for file in files {
            let data = std::fs::read(file.unwrap().path()).unwrap();
            let r = &mut Reader::new(&data);
            assert_eq!((r.get::<u16>().unwrap(), r.get::<u8>().unwrap()), (50, 29));
            let mut game = Game::joined(LinkQuality { loss: 2, ..PERFECT });
            let mut packets = Vec::new();
            while r.has_more() {
                packets.push((r.get::<u16>().unwrap(), r.bytes32().unwrap()));
            }
            for (command, payload) in &packets {
                game.world.server.send_command(*command, payload);
            }
            game.run_until(|w| w.server.is_idle());
            let mut events = std::mem::take(&mut game.world.events);
            events.retain(|e| !matches!(e, NetEvent::Stats(_) | NetEvent::Alive));
            assert_eq!(events.len(), packets.len());
            let (mut blocks, mut with_meta) = (0, 0);
            for (event, (sent, bytes)) in events.iter().zip(&packets) {
                match event {
                    NetEvent::Packet { command, payload } => {
                        assert_eq!((command, &payload[..]), (sent, *bytes));
                    }
                    NetEvent::Block(packed) => {
                        assert_eq!(*sent, BLOCKDATA);
                        let position = Reader::new(bytes).get::<I16Vec3>().unwrap();
                        assert_eq!(packed.position, position);
                        let block = packed.unpack().unwrap();
                        assert_same(&block, &parse_block(&bytes[6..], 29).unwrap());
                        blocks += 1;
                        with_meta += usize::from(!block.meta.is_empty());
                    }
                    other => panic!("{other:?}"),
                }
            }
            println!(
                "{} packets, {blocks} blocks, {with_meta} with metadata",
                packets.len()
            );
            assert!(blocks > 100);
        }
    }
}
