//! One game connection: a WebSocket on one side, a UDP socket on the other.

use crate::config::Config;
use crate::door::{Door, Doors};
use crate::early::{Early, Step};
use crate::limit::{Bucket, Flow};
use crate::target::{Route, TargetError};
use axum::body::Bytes;
use axum::extract::ws::{CloseFrame, Message, WebSocket};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use std::collections::VecDeque;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::sync::{Notify, watch};
use tokio::time::{Instant, MissedTickBehavior, interval, sleep, sleep_until, timeout};

pub(crate) const PROTOCOL_ID: [u8; 4] = [0x4f, 0x45, 0x74, 0x03];
/// Protocol id, sender's peer id, channel.
pub(crate) const HEADER: usize = 7;
/// Fits an Ethernet frame with IPv6 and some tunnels. Luanti's own limit is 512.
pub const MAX_DATAGRAM: usize = 1400;

const PING_EVERY: Duration = Duration::from_secs(20);
/// A browser answers pings even when the page itself sleeps, so silence means it is gone.
const PAGE_SILENCE: Duration = Duration::from_secs(60);
const CLOSE_WAIT: Duration = Duration::from_secs(3);
/// How many waiting datagrams are written to the WebSocket in one go.
const BATCH: usize = 32;

/// What may be sent to a server that has not answered yet, and so may not be one.
const UNANSWERED_DATAGRAMS: u32 = 64;
const UNANSWERED_BYTES: usize = 8 * 1024;

/// How many datagrams from the page are kept until the door opens.
const WAITING: usize = 64;

/// Datagrams and bytes per second.
const PAGE_RATE: (f64, f64) = (2000.0, 1024.0 * 1024.0);
/// A client acknowledges nearly every datagram of a download, which at full speed is far more than
/// anybody should be able to send unasked. So each one that the server sends allows a bit more
/// than one in return.
const REPLIES: f64 = 1.25;
/// A server on the same machine reaches 50000 a second and 25 MB/s with Luanti's own limits.
const SERVER_RATE: (f64, f64) = (50_000.0, 24.0 * 1024.0 * 1024.0);

/// Bytes per second of each connection that do not count towards the limit of all together, so that
/// somebody who downloads at full speed cannot take away what others need to go on playing.
const OWN_RATE: f64 = 64.0 * 1024.0;

/// Why the gateway ends a connection. The codes are part of `web/PROTOCOL.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The page closed it, or is gone.
    Page,
    /// The page has not said anything to the game server for so long that it would soon time out.
    PageAsleep,
    /// The server has not let the page in for a long time. Whoever does not even try would take
    /// away places from players.
    NoLogin,
    /// The game server has ended it, for example with a kick.
    Server,
    Shutdown,
    Malformed,
    NotAllowed,
    NotFound,
    NoAnswer,
    Silent,
    TooLarge,
    NotLuanti,
    ServerFull,
    TooMany,
    Unreachable,
    Full,
}

impl End {
    pub fn close(self) -> (u16, &'static str) {
        match self {
            Self::Page => (1000, ""),
            Self::PageAsleep => (4411, "The page was asleep for too long."),
            Self::NoLogin => (4412, "The login took too long."),
            Self::Server => (1000, "The server has ended the connection."),
            Self::Shutdown => (1001, "The gateway is restarting."),
            Self::Malformed => (4400, "The server address is not valid."),
            Self::NotAllowed => (4403, "This server cannot be joined from here."),
            Self::NotFound => (4404, "The server name was not found."),
            Self::NoAnswer => (4408, "The server does not answer."),
            Self::Silent => (4410, "The server stopped answering."),
            Self::ServerFull => (4409, "All places for web players on this server are taken."),
            Self::TooLarge => (4413, "A message was too large."),
            Self::NotLuanti => (4415, "A message was not a Luanti datagram."),
            Self::TooMany => (4429, "Too many connections from your address."),
            Self::Unreachable => (4502, "The server cannot be reached."),
            Self::Full => (4503, "The gateway is full."),
        }
    }
}

impl From<TargetError> for End {
    fn from(e: TargetError) -> Self {
        match e {
            TargetError::Malformed => Self::Malformed,
            TargetError::NotAllowed => Self::NotAllowed,
            TargetError::NotFound => Self::NotFound,
        }
    }
}

/// How often the goodbye is sent, since each may get lost, and the pause in between.
const GOODBYES: u32 = 3;
const GOODBYE_PAUSE: Duration = Duration::from_millis(60);

/// Luanti's packets inside of a datagram, as far as the gateway has to know them.
#[derive(Debug, PartialEq, Eq)]
enum Packet {
    SetPeerId(u16),
    Goodbye,
    /// The password was right.
    AuthAccept,
    /// The first thing that a server sends when it has put the player into the game.
    MovePlayer,
    Other,
}

fn packet(datagram: &[u8]) -> Packet {
    let mut packet = datagram.get(HEADER..).unwrap_or_default();
    // Any packet can be wrapped into a reliable one (3) with a sequence number.
    if let [3, _, _, inner @ ..] = packet {
        packet = inner;
    }
    match *packet {
        [0, 1, high, low, ..] => Packet::SetPeerId(u16::from_be_bytes([high, low])),
        [0, 3, ..] => Packet::Goodbye,
        [1, 0, 0x03, ..] => Packet::AuthAccept,
        [1, 0, 0x34, ..] => Packet::MovePlayer,
        _ => Packet::Other,
    }
}

/// The player's side of the game connection.
struct Game {
    udp: UdpSocket,
    door: Arc<Door>,
    /// The id that the server gave to this connection. 0 until then.
    peer: AtomicU16,
    /// Whether the server has let the player in. From then on, the door does not matter: the same
    /// connection cannot join twice.
    joined: AtomicBool,
    logged_in: AtomicBool,
    /// When the server was last sent something.
    sent: Mutex<Instant>,
    /// What this connection may transfer without asking all others.
    own: Mutex<Bucket>,
    /// Datagrams from the server.
    received: AtomicU64,
    early: Mutex<Early>,
    /// The page has received something, so there may be room for more.
    room: Notify,
}

impl Game {
    fn new(udp: UdpSocket, door: Arc<Door>, early: Early) -> Self {
        Self {
            udp,
            door,
            peer: AtomicU16::new(0),
            joined: AtomicBool::new(false),
            logged_in: AtomicBool::new(false),
            sent: Mutex::new(Instant::now()),
            own: Mutex::new(Bucket::new(OWN_RATE, OWN_RATE, std::time::Instant::now())),
            received: AtomicU64::new(0),
            early: Mutex::new(early),
            room: Notify::new(),
        }
    }

    fn peer(&self) -> u16 {
        self.peer.load(Ordering::Relaxed)
    }

    fn early(&self) -> MutexGuard<'_, Early> {
        lock(&self.early)
    }

    /// Sends a datagram, unless the door is shut.
    async fn send(&self, datagram: &[u8]) -> Option<io::Result<usize>> {
        let result = if self.joined.load(Ordering::Relaxed) {
            self.udp.send(datagram).await
        } else if let Err(e) = self.udp.writable().await {
            Err(e)
        } else {
            self.door.enter(|| self.udp.try_send(datagram))?
        };
        self.note(&result);
        Some(result)
    }

    fn note(&self, sent: &io::Result<usize>) {
        if sent.is_ok() {
            *lock(&self.sent) = Instant::now();
        }
    }

    /// Waits until the server has heard nothing for `silence`, or the page, which was last heard
    /// at `heard`, has said nothing for so long.
    async fn silent(&self, heard: Instant, silence: Duration) {
        loop {
            let until = heard.min(*lock(&self.sent)) + silence;
            if Instant::now() >= until {
                return;
            }
            sleep_until(until).await;
        }
    }

    /// Takes the share of a datagram from this connection's own allowance or from that of all.
    fn may_pass(&self, total: &Mutex<Bucket>, len: usize, now: std::time::Instant) -> bool {
        lock(&self.own).take(len as f64, now) || lock(total).take(len as f64, now)
    }

    /// Sends the acknowledgements that are due. If one gets lost, the server sends its packet
    /// again. The door does not matter, as nobody can join with them. Returns whether the server
    /// can still be reached.
    async fn acknowledge(&self) -> bool {
        loop {
            let ack = self.early().next_ack(self.peer());
            match ack {
                None => return true,
                Some(ack) => {
                    let result = self.udp.send(&ack).await;
                    self.note(&result);
                    if result.is_err_and(|e| is_fatal(&e)) {
                        return false;
                    }
                }
            }
        }
    }

    /// Without this, the server would keep the player for half a minute if the page cannot say
    /// goodbye itself, and refuse a new login. It is also sent if the page or the server has said
    /// goodbye: that may get lost, and the server must have heard one when the door opens again.
    async fn leave(&self) {
        // Only ever for the peer that the server knows at this socket.
        let peer = self.peer();
        if peer == 0 {
            return;
        }
        let mut datagram = [0; HEADER + 2];
        datagram[..4].copy_from_slice(&PROTOCOL_ID);
        datagram[4..6].copy_from_slice(&peer.to_be_bytes());
        datagram[HEADER + 1] = 3;
        for i in 0..GOODBYES {
            if i > 0 {
                sleep(GOODBYE_PAUSE).await;
            }
            if self.udp.writable().await.is_err() {
                return;
            }
            let _ = self.door.leave(|| self.udp.try_send(&datagram));
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn is_luanti(datagram: &[u8]) -> bool {
    datagram.len() >= HEADER && datagram.starts_with(&PROTOCOL_ID)
}

/// Opens a socket that only talks to one of `addrs`; the system drops what others send to it.
/// It sends from `source` if there is one.
async fn open(addrs: &[SocketAddr], source: Option<Ipv4Addr>) -> io::Result<UdpSocket> {
    let mut last = io::ErrorKind::NotFound.into();
    for addr in addrs {
        let any: SocketAddr = match addr {
            SocketAddr::V4(_) => (source.unwrap_or(Ipv4Addr::UNSPECIFIED), 0).into(),
            SocketAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
        };
        let socket = async {
            let socket = UdpSocket::bind(any).await?;
            socket.connect(addr).await?;
            Ok(socket)
        };
        match socket.await {
            Ok(socket) => return Ok(socket),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Who wants to play where.
#[derive(Debug)]
pub struct Visit {
    pub route: Route,
    /// The visitor's address, or that of the whole home with IPv6.
    pub visitor: IpAddr,
    /// The visitor's address on this machine, for a server that runs here.
    pub source: Option<Ipv4Addr>,
}

/// Runs a connection until one side ends it, and tells the page why.
pub async fn run(
    mut ws: WebSocket,
    visit: Visit,
    config: &Config,
    doors: &Doors,
    total: &Mutex<Bucket>,
    shutdown: watch::Receiver<bool>,
) {
    let Visit {
        route,
        visitor,
        source,
    } = visit;
    let opened = async {
        let addrs = route.resolve(&config.dns, config.allow_private).await?;
        let udp = open(&addrs, source).await.map_err(|e| {
            if let Some(source) = source {
                log::error!("cannot connect from {source}: {e}");
            }
            End::Unreachable
        })?;
        let server = udp.peer_addr().map_err(|_| End::Unreachable)?;
        Ok(Game::new(
            udp,
            doors.door(visitor, server),
            Early::new(config.fast_join),
        ))
    };
    let game = match opened.await {
        Ok(game) => game,
        Err(end) => return close(&mut ws, end).await,
    };
    // This is what the game server sees and bans. It does not tell the visitor's real address.
    let from = source.map(|ip| format!(" from {ip}")).unwrap_or_default();
    log::info!("connection opened{from}");
    let started = Instant::now();
    let mut shutdown = shutdown;
    let no_login = async {
        sleep(config.login_time).await;
        if game.logged_in.load(Ordering::Relaxed) {
            std::future::pending::<()>().await;
        }
    };
    let end = {
        let (mut tx, mut rx) = (&mut ws).split();
        tokio::select! {
            end = from_page(&mut rx, &game, config, total) => end,
            end = from_server(&mut tx, &game, config, total) => end,
            () = no_login => End::NoLogin,
            _ = shutdown.wait_for(|down| *down) => End::Shutdown,
        }
    };
    // Nothing here that tells who played, or where.
    log::info!(
        "connection ended{from}: {end:?}, {} s, {} datagrams from the server",
        started.elapsed().as_secs(),
        game.received.load(Ordering::Relaxed),
    );
    tokio::join!(game.leave(), close(&mut ws, end));
}

/// Says goodbye, or answers the page's goodbye, and waits a moment for it to arrive.
pub async fn close(ws: &mut WebSocket, end: End) {
    let goodbye = async {
        if end != End::Page {
            let (code, reason) = end.close();
            let frame = CloseFrame {
                code,
                reason: reason.into(),
            };
            if ws.send(Message::Close(Some(frame))).await.is_err() {
                return;
            }
        }
        while let Some(Ok(_)) = ws.next().await {}
    };
    // Late or not, the connection is over.
    let _ = timeout(CLOSE_WAIT, goodbye).await;
}

fn is_fatal(e: &io::Error) -> bool {
    use io::ErrorKind as K;
    matches!(
        e.kind(),
        K::ConnectionRefused | K::HostUnreachable | K::NetworkUnreachable | K::PermissionDenied
    )
}

async fn from_page(
    rx: &mut (impl Stream<Item = Result<Message, axum::Error>> + Unpin),
    game: &Game,
    config: &Config,
    total: &Mutex<Bucket>,
) -> End {
    let mut flow = Flow::new(PAGE_RATE.0, PAGE_RATE.1, Instant::now().into_std());
    let mut unanswered = (UNANSWERED_DATAGRAMS, UNANSWERED_BYTES);
    let mut credited = 0;
    // When the page last said something that belongs to this game.
    let mut heard = Instant::now();
    let mut waiting: VecDeque<Bytes> = VecDeque::new();
    loop {
        while let Some(data) = waiting.front() {
            match game.send(data).await {
                None => break,
                Some(Err(e)) if is_fatal(&e) => return End::Unreachable,
                // Other errors, such as a full buffer, lose the datagram, as UDP may.
                Some(_) => {
                    waiting.pop_front();
                }
            }
        }
        let peer = game.peer();
        let asleep = async {
            if peer == 0 {
                return std::future::pending().await;
            }
            game.silent(heard, config.page_silence).await;
        };
        let message = tokio::select! {
            message = timeout(PAGE_SILENCE, rx.next()) => message,
            () = asleep => return End::PageAsleep,
            () = game.door.wait(), if !waiting.is_empty() => continue,
        };
        let data = match message {
            Ok(Some(Ok(Message::Binary(data)))) => data,
            Ok(Some(Ok(Message::Text(_)))) => return End::NotLuanti,
            Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => continue,
            Ok(Some(Ok(Message::Close(_)) | Err(_)) | None) | Err(_) => return End::Page,
        };
        if data.len() > MAX_DATAGRAM {
            return End::TooLarge;
        }
        if !is_luanti(&data) {
            return End::NotLuanti;
        }
        if packet(&data) == Packet::Goodbye {
            return End::Page;
        }
        let answers = game.received.load(Ordering::Relaxed);
        if answers == 0 {
            if unanswered.0 == 0 || unanswered.1 < data.len() {
                continue;
            }
            unanswered = (unanswered.0 - 1, unanswered.1 - data.len());
        }
        flow.count.add((answers - credited) as f64 * REPLIES);
        credited = answers;
        // The page has one peer, the server's. Another one on the same socket could join, leave
        // and join again without waiting. (The id may have come while this waited to be read.)
        let own = u16::from_be_bytes([data[4], data[5]]) == game.peer();
        let now = Instant::now().into_std();
        let is_too_much = !flow.take(data.len(), now);
        // This one counts in any case: it goes no further, and nobody would send it again.
        let is_ours = own && game.early().is_ours(&data, now);
        if is_ours {
            game.room.notify_one();
        }
        if is_too_much {
            continue;
        }
        if own {
            heard = Instant::now();
        }
        if is_ours {
            continue;
        }
        if !game.may_pass(total, data.len(), now) {
            continue;
        }
        if own && waiting.len() < WAITING {
            waiting.push_back(data);
        }
    }
}

async fn from_server(
    tx: &mut (impl Sink<Message, Error = axum::Error> + Unpin),
    game: &Game,
    config: &Config,
    total: &Mutex<Bucket>,
) -> End {
    let mut flow = Flow::new(SERVER_RATE.0, SERVER_RATE.1, Instant::now().into_std());
    // One byte more than allowed, to notice what is too long instead of cutting it.
    let mut buf = [0u8; MAX_DATAGRAM + 1];
    // Nothing was sent before that, so there is nothing to answer.
    game.door.wait().await;
    let mut deadline = Instant::now() + config.first_answer;
    let mut ping = interval(PING_EVERY);
    ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        let has_more = game.early().can_release();
        let incoming = tokio::select! {
            incoming = game.udp.recv(&mut buf) => Some(incoming),
            () = game.room.notified() => None,
            // Not all at once, or what the server sends meanwhile would get lost.
            () = std::future::ready(()), if has_more => None,
            _ = ping.tick() => {
                if tx.send(Message::Ping(Bytes::new())).await.is_err() {
                    return End::Page;
                }
                continue;
            }
            () = sleep_until(deadline) => {
                let answered = game.received.load(Ordering::Relaxed) > 0;
                return if answered { End::Silent } else { End::NoAnswer };
            }
        };
        let now = Instant::now();
        let mut ended = false;
        let mut next = incoming;
        let mut left = BATCH;
        while let Some(incoming) = next.take() {
            match incoming {
                Ok(len) if len <= MAX_DATAGRAM && is_luanti(&buf[..len]) => {
                    game.received.fetch_add(1, Ordering::Relaxed);
                    match packet(&buf[..len]) {
                        Packet::SetPeerId(id) if game.peer() == 0 => {
                            game.peer.store(id, Ordering::Relaxed);
                        }
                        Packet::AuthAccept => game.logged_in.store(true, Ordering::Relaxed),
                        Packet::MovePlayer => game.joined.store(true, Ordering::Relaxed),
                        Packet::Goodbye => ended = true,
                        _ => {}
                    }
                    deadline = now + config.silence;
                    if flow.take(len, now.into_std())
                        && !game.early().is_copy(&buf[..len])
                        && game.may_pass(total, len, now.into_std())
                    {
                        let data = Bytes::copy_from_slice(&buf[..len]);
                        let joining = !game.joined.load(Ordering::Relaxed);
                        let step = game.early().pass_on(&data, joining);
                        // Its last words may be among what is held, and the page stops listening
                        // when it hears the goodbye.
                        if ended && !pass_all(tx, game).await {
                            return End::Page;
                        }
                        if step == Step::PassOn && tx.feed(Message::Binary(data)).await.is_err() {
                            return End::Page;
                        }
                    }
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(_) => return End::Unreachable,
            }
            // Whatever is read has to be passed on, so the last turn must not read any more.
            left -= 1;
            if ended || left == 0 {
                break;
            }
            next = Some(game.udp.try_recv(&mut buf));
        }
        for _ in 0..BATCH {
            let Some(data) = game.early().release(now.into_std(), false) else {
                break;
            };
            if tx.feed(Message::Binary(data)).await.is_err() {
                return End::Page;
            }
        }
        if tx.flush().await.is_err() {
            return End::Page;
        }
        if ended {
            return End::Server;
        }
        game.early().taken();
        if !game.acknowledge().await {
            return End::Unreachable;
        }
    }
}

/// Passes on everything that is held. Returns whether the page is still there.
async fn pass_all(tx: &mut (impl Sink<Message, Error = axum::Error> + Unpin), game: &Game) -> bool {
    loop {
        let next = game.early().release(std::time::Instant::now(), true);
        let Some(data) = next else { return true };
        if tx.feed(Message::Binary(data)).await.is_err() {
            return false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_address_that_cannot_be_used_is_an_error() {
        let addrs = [(Ipv4Addr::LOCALHOST, 30000).into()];
        // From a block for documentation, which no machine has.
        let foreign = Ipv4Addr::new(192, 0, 2, 1);
        assert!(open(&addrs, Some(foreign)).await.is_err());
        assert!(open(&addrs, None).await.is_ok());
    }
}
