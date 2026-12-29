//! Logging in to a server, and what the connection reports afterwards.

use std::collections::VecDeque;
use std::ops::RangeInclusive;
use std::time::Duration;

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::command::{self, to_client, to_server};
use crate::srp::{self, SrpClient};
use crate::transport::{CloseReason, Connection, DatagramError, Event, SendError, Stats};

/// Newest map format this client reads.
pub const SERIALIZATION_VERSION: u8 = 29;
pub const PROTOCOL_VERSION_MIN: u16 = 37;
pub const PROTOCOL_VERSION_MAX: u16 = 53;

pub const PLAYER_NAME_MAX: usize = 20;

/// Whether servers accept `name` as a player name.
pub fn is_valid_player_name(name: &str) -> bool {
    (1..=PLAYER_NAME_MAX).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The first `INIT` waits a moment, which usually lets the peer id arrive before it.
const INIT_DELAY: Duration = Duration::from_millis(100);
/// `INIT` is unreliable, so it is repeated until the login has succeeded.
const INIT_INTERVAL: Duration = Duration::from_millis(1500);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Which outcomes of the account lookup are acceptable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LoginMode {
    #[default]
    Any,
    /// Fail if the name is not registered yet.
    LoginOnly,
    /// Fail if the name is taken.
    RegisterOnly,
}

pub struct SessionConfig {
    pub player_name: String,
    pub password: Zeroizing<String>,
    /// Language code for server-side translations, such as `de`. Empty for none.
    pub language: String,
    pub login_mode: LoginMode,
    /// How long the login may take altogether.
    pub connect_timeout: Duration,
    /// Protocol versions offered to the server, which picks the highest one it knows itself.
    /// Narrower than [`PROTOCOL_VERSION_MIN`] to [`PROTOCOL_VERSION_MAX`] only to test how older
    /// versions are handled.
    pub protocol_versions: RangeInclusive<u16>,
    /// 32 bytes from a cryptographic random source, different for every session. All secrets of
    /// the session are derived from it.
    pub random_seed: Zeroizing<[u8; 32]>,
}

impl SessionConfig {
    pub fn new(player_name: &str, password: &str, random_seed: [u8; 32]) -> Self {
        Self {
            player_name: player_name.to_owned(),
            password: Zeroizing::new(password.to_owned()),
            language: String::new(),
            login_mode: LoginMode::Any,
            connect_timeout: CONNECT_TIMEOUT,
            protocol_versions: PROTOCOL_VERSION_MIN..=PROTOCOL_VERSION_MAX,
            random_seed: Zeroizing::new(random_seed),
        }
    }
}

/// Reasons a server gives for refusing or ending a session (`SERVER_ACCESSDENIED_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DenyCode {
    WrongPassword,
    UnexpectedData,
    Singleplayer,
    WrongVersion,
    WrongCharsInName,
    WrongName,
    TooManyUsers,
    EmptyPassword,
    AlreadyConnected,
    ServerFail,
    CustomString,
    Shutdown,
    Crash,
    Unknown(u8),
}

impl From<u8> for DenyCode {
    fn from(code: u8) -> Self {
        match code {
            0 => Self::WrongPassword,
            1 => Self::UnexpectedData,
            2 => Self::Singleplayer,
            3 => Self::WrongVersion,
            4 => Self::WrongCharsInName,
            5 => Self::WrongName,
            6 => Self::TooManyUsers,
            7 => Self::EmptyPassword,
            8 => Self::AlreadyConnected,
            9 => Self::ServerFail,
            10 => Self::CustomString,
            11 => Self::Shutdown,
            12 => Self::Crash,
            other => Self::Unknown(other),
        }
    }
}

impl DenyCode {
    /// The text to show if the server sent none.
    pub fn message(self) -> &'static str {
        match self {
            Self::WrongPassword => "Invalid password",
            Self::UnexpectedData => {
                "Your client sent something the server didn't expect.  \
                 Try reconnecting or updating your client."
            }
            Self::Singleplayer => {
                "The server is running in singleplayer mode.  You cannot connect."
            }
            Self::WrongVersion => {
                "Your client's version is not supported.\n\
                 Please contact the server administrator."
            }
            Self::WrongCharsInName => "Player name contains disallowed characters",
            Self::WrongName => "Player name not allowed",
            Self::TooManyUsers => "Too many users",
            Self::EmptyPassword => "Empty passwords are disallowed.  Set a password and try again.",
            Self::AlreadyConnected => {
                "Another client is connected with this name.  \
                 If your client closed unexpectedly, try again in a minute."
            }
            Self::ServerFail => "Internal server error",
            Self::CustomString => "",
            Self::Shutdown => "Server shutting down",
            Self::Crash => {
                "The server has experienced an internal error.  You will now be disconnected."
            }
            Self::Unknown(_) => "Unknown disconnect reason.",
        }
    }
}

const TIMED_OUT: &str = "Connection timed out.";
const ABORTED: &str = "Connection aborted (protocol error?).";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndKind {
    /// The server refused the login or kicked the player.
    Denied(DenyCode),
    /// The same from a server too old to send a code.
    DeniedLegacy,
    /// [`LoginMode::LoginOnly`] was asked for, but there is no such account.
    NameNotRegistered,
    /// [`LoginMode::RegisterOnly`] was asked for, but there is such an account.
    NameTaken,
    /// The server offers no login method known to this client.
    NoCommonLoginMethod,
    TimedOut,
    /// The server closed the connection without giving a reason.
    ClosedByServer,
    /// The server sent something that makes no sense.
    ProtocolError,
    /// [`Session::disconnect`] was called.
    Local,
}

/// How a session ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct End {
    pub kind: EndKind,
    /// Message for the player. If the server wrote it, it may contain colour and translation
    /// escapes. Empty if the player ended the session.
    pub reason: String,
    /// The server suggests to offer reconnecting.
    pub reconnect: bool,
}

impl End {
    fn new(kind: EndKind, reason: &str) -> Self {
        Self {
            kind,
            reason: reason.to_owned(),
            reconnect: false,
        }
    }
}

/// What the server told at login.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoginInfo {
    /// Format of the map blocks and nodes the server will send.
    pub serialization_version: u8,
    pub protocol_version: u16,
    pub map_seed: u64,
    /// Seconds between two `PLAYERPOS` packets.
    pub recommended_send_interval: f32,
    /// True if this login created the account.
    pub registered: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SessionEvent {
    /// Always comes before the first packet. `INIT2` has been sent; the server goes on with the
    /// definitions.
    LoggedIn(LoginInfo),
    /// A packet for the layer above. `payload` does not include the command number.
    Packet { command: u16, payload: Vec<u8> },
    /// The old password was accepted and the new one sent. The server reports the outcome in a
    /// chat message.
    PasswordChangeSent,
    /// The old password was wrong. The password has not been changed.
    PasswordChangeDenied,
    /// Always the last event.
    Ended(End),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SessionSendError {
    #[error("not logged in")]
    NotLoggedIn,
    #[error("unknown client command {0:#04x}")]
    UnknownCommand(u16),
    #[error(transparent)]
    Transport(#[from] SendError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PasswordChangeError {
    #[error("not logged in")]
    NotLoggedIn,
    #[error("a password change is already going on")]
    InProgress,
    #[error("the server offers no way to confirm the old password")]
    Unsupported,
}

/// What the caller has to do after [`Session::poll`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionOutput {
    pub events: Vec<SessionEvent>,
    /// To be sent to the server in this order, each as one UDP datagram.
    pub datagrams: Vec<Vec<u8>>,
    /// When to poll again at the latest. `None` once the session has ended.
    pub next_deadline: Option<Duration>,
}

/// Login methods, as bits.
mod mechanism {
    pub const LEGACY_PASSWORD: u32 = 1 << 0;
    pub const SRP: u32 = 1 << 1;
    pub const FIRST_SRP: u32 = 1 << 2;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mechanism {
    LegacyPassword,
    Srp,
    FirstSrp,
}

impl Mechanism {
    fn choose(offered: u32) -> Option<Self> {
        if offered & mechanism::SRP != 0 {
            Some(Self::Srp)
        } else if offered & mechanism::FIRST_SRP != 0 {
            Some(Self::FirstSrp)
        } else if offered & mechanism::LEGACY_PASSWORD != 0 {
            Some(Self::LegacyPassword)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Connecting,
    LoggedIn,
    Ended,
}

enum Auth {
    Idle,
    /// The verifier for a new account is on its way.
    Registering,
    /// `A` is on its way, `B` is expected.
    Opened(Box<SrpClient>),
    /// The proof is on its way.
    Proved,
}

/// A client session: connects, logs in, then carries packets both ways.
///
/// Used like [`Connection`]: pass in every datagram that has arrived, then poll.
pub struct Session {
    connection: Connection,
    config: SessionConfig,
    secrets_made: u64,
    phase: Phase,
    /// Agreed serialization and protocol versions.
    versions: Option<(u8, u16)>,
    auth: Auth,
    sudo_methods: u32,
    new_password: Option<Zeroizing<String>>,
    next_init: Duration,
    events: VecDeque<SessionEvent>,
}

impl Session {
    pub fn new(now: Duration, config: SessionConfig) -> Self {
        let connection = Connection::new(now);
        Self {
            next_init: connection.elapsed() + INIT_DELAY,
            connection,
            config,
            secrets_made: 0,
            phase: Phase::Connecting,
            versions: None,
            auth: Auth::Idle,
            sudo_methods: 0,
            new_password: None,
            events: VecDeque::new(),
        }
    }

    pub fn is_logged_in(&self) -> bool {
        self.phase == Phase::LoggedIn
    }

    /// True once the session has ended and there is nothing left to transmit.
    pub fn is_finished(&self) -> bool {
        self.phase == Phase::Ended && self.connection.is_closed()
    }

    pub fn player_name(&self) -> &str {
        &self.config.player_name
    }

    pub fn stats(&self) -> Stats {
        self.connection.stats()
    }

    /// Takes in one datagram. An error means it was ignored, which needs no reaction.
    pub fn receive_datagram(&mut self, now: Duration, bytes: &[u8]) -> Result<(), DatagramError> {
        let result = self.connection.receive_datagram(now, bytes);
        while let Some(event) = self.connection.next_event() {
            self.handle_event(now, event);
        }
        result
    }

    /// Runs the timers and collects everything that has to happen now.
    pub fn poll(&mut self, now: Duration) -> SessionOutput {
        let mut deadline = None;
        if self.phase == Phase::Connecting {
            let elapsed = self.connection.advance(now);
            if elapsed >= self.config.connect_timeout {
                self.end(now, End::new(EndKind::TimedOut, TIMED_OUT));
            } else {
                if elapsed >= self.next_init {
                    self.next_init = elapsed + INIT_INTERVAL;
                    self.send_init(now);
                }
                let due = self.next_init.min(self.config.connect_timeout);
                deadline = Some(now + due.saturating_sub(elapsed));
            }
        }
        let output = self.connection.poll(now);
        for event in output.events {
            self.handle_event(now, event);
        }
        let next_deadline = match (output.next_deadline, deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, _) => a,
        };
        SessionOutput {
            events: self.events.drain(..).collect(),
            datagrams: output.datagrams,
            next_deadline,
        }
    }

    /// Queues a packet on the channel its command belongs to. `payload` does not include the
    /// command number.
    pub fn send(
        &mut self,
        now: Duration,
        command: u16,
        payload: &[u8],
    ) -> Result<(), SessionSendError> {
        if self.phase != Phase::LoggedIn {
            return Err(SessionSendError::NotLoggedIn);
        }
        self.transmit(now, command, payload)
    }

    /// Leaves the server.
    pub fn disconnect(&mut self, now: Duration) {
        self.end(now, End::new(EndKind::Local, ""));
    }

    /// Starts changing the password. The outcome is reported by an event.
    pub fn change_password(
        &mut self,
        now: Duration,
        old: &str,
        new: &str,
    ) -> Result<(), PasswordChangeError> {
        if self.phase != Phase::LoggedIn {
            return Err(PasswordChangeError::NotLoggedIn);
        }
        if self.new_password.is_some() {
            return Err(PasswordChangeError::InProgress);
        }
        match Mechanism::choose(self.sudo_methods) {
            Some(method @ (Mechanism::Srp | Mechanism::LegacyPassword)) => {
                self.new_password = Some(Zeroizing::new(new.to_owned()));
                self.open_srp(now, method, old);
                Ok(())
            }
            Some(Mechanism::FirstSrp) | None => Err(PasswordChangeError::Unsupported),
        }
    }

    fn transmit(
        &mut self,
        now: Duration,
        command: u16,
        payload: &[u8],
    ) -> Result<(), SessionSendError> {
        let delivery =
            command::delivery(command).ok_or(SessionSendError::UnknownCommand(command))?;
        let message = [&command.to_be_bytes(), payload].concat();
        self.connection
            .send(now, delivery.channel, delivery.reliable, message)?;
        Ok(())
    }

    /// Sends a packet of the login, which only fails if the connection has just closed. That is
    /// reported by an event of its own.
    fn transmit_login(&mut self, now: Duration, command: u16, payload: &[u8]) {
        if let Err(error) = self.transmit(now, command, payload) {
            log::debug!("login packet not sent: {error}");
        }
    }

    fn send_init(&mut self, now: Duration) {
        let mut payload = vec![SERIALIZATION_VERSION];
        payload.extend(0u16.to_be_bytes()); // formerly compression modes
        payload.extend(self.config.protocol_versions.start().to_be_bytes());
        payload.extend(self.config.protocol_versions.end().to_be_bytes());
        put_string(&mut payload, self.config.player_name.as_bytes());
        self.transmit_login(now, to_server::INIT, &payload);
    }

    /// Fresh secret bytes, derived from the seed.
    fn make_secret(&mut self) -> Zeroizing<[u8; 32]> {
        self.secrets_made += 1;
        let hasher = Sha256::new()
            .chain_update(*self.config.random_seed)
            .chain_update(self.secrets_made.to_be_bytes());
        Zeroizing::new(hasher.finalize().into())
    }

    /// Sends a verifier for `password`, for a new account or as the second half of a change.
    fn send_verifier(&mut self, now: Duration, password: &str) {
        let secret = self.make_secret();
        let salt = &secret[..16];
        let verifier = srp::verifier(&self.config.player_name, password.as_bytes(), salt);
        let mut payload = Vec::new();
        put_string(&mut payload, salt);
        put_string(&mut payload, &verifier);
        payload.push(password.is_empty().into());
        self.transmit_login(now, to_server::FIRST_SRP, &payload);
    }

    fn open_srp(&mut self, now: Duration, method: Mechanism, password: &str) {
        let legacy = method == Mechanism::LegacyPassword;
        let name = self.config.player_name.clone();
        let password = Zeroizing::new(if legacy {
            srp::legacy_password_hash(&name, password)
        } else {
            password.to_owned()
        });
        let client = SrpClient::new(&name, password.as_bytes(), &self.make_secret());
        let mut payload = Vec::new();
        put_string(&mut payload, &client.public_value());
        payload.push(if legacy { 0 } else { 1 });
        self.auth = Auth::Opened(Box::new(client));
        self.transmit_login(now, to_server::SRP_BYTES_A, &payload);
    }

    fn end(&mut self, now: Duration, end: End) {
        if self.phase == Phase::Ended {
            return;
        }
        self.phase = Phase::Ended;
        self.auth = Auth::Idle;
        self.new_password = None;
        self.connection.disconnect(now);
        self.events.push_back(SessionEvent::Ended(end));
    }

    fn handle_event(&mut self, now: Duration, event: Event) {
        match event {
            Event::PeerIdAssigned(_) => {}
            Event::Closed(reason) => {
                let end = match reason {
                    CloseReason::TimedOut => End::new(EndKind::TimedOut, TIMED_OUT),
                    CloseReason::Remote => End::new(EndKind::ClosedByServer, ABORTED),
                    CloseReason::Corrupted => End::new(EndKind::ProtocolError, ABORTED),
                    CloseReason::Local => End::new(EndKind::Local, ""),
                };
                self.end(now, end);
            }
            Event::Message(mut message) => {
                let Some(&command) = message.first_chunk::<2>() else {
                    return;
                };
                message.drain(..2);
                self.handle_packet(now, u16::from_be_bytes(command), message);
            }
        }
    }

    fn handle_packet(&mut self, now: Duration, command: u16, payload: Vec<u8>) {
        if self.phase == Phase::Ended {
            return;
        }
        let logged_in = self.phase == Phase::LoggedIn;
        let handled = match command {
            to_client::ACCESS_DENIED => {
                self.end(now, parse_access_denied(&payload));
                Some(())
            }
            to_client::ACCESS_DENIED_LEGACY => {
                self.end(now, parse_access_denied_legacy(&payload));
                Some(())
            }
            to_client::HELLO if !logged_in => self.handle_hello(now, &payload),
            to_client::AUTH_ACCEPT if !logged_in => self.handle_auth_accept(now, &payload),
            to_client::SRP_BYTES_S_B => self.handle_challenge(now, &payload),
            to_client::ACCEPT_SUDO_MODE if logged_in => {
                self.auth = Auth::Idle;
                if let Some(password) = self.new_password.take() {
                    self.send_verifier(now, &password);
                    self.events.push_back(SessionEvent::PasswordChangeSent);
                }
                Some(())
            }
            to_client::DENY_SUDO_MODE if logged_in => {
                self.auth = Auth::Idle;
                if self.new_password.take().is_some() {
                    self.events.push_back(SessionEvent::PasswordChangeDenied);
                }
                Some(())
            }
            _ if to_client::name(command).is_none() => {
                log::info!("ignoring unknown command {command:#04x}");
                Some(())
            }
            to_client::HELLO | to_client::AUTH_ACCEPT => Some(()),
            _ if logged_in => {
                self.events
                    .push_back(SessionEvent::Packet { command, payload });
                Some(())
            }
            _ => {
                log::info!("ignoring command {command:#04x} before login");
                Some(())
            }
        };
        if handled.is_none() {
            log::warn!("bad login packet {:?}", to_client::name(command));
            self.end(now, End::new(EndKind::ProtocolError, ABORTED));
        }
    }

    // The handlers below return `None` if the packet is malformed.

    fn handle_hello(&mut self, now: Duration, payload: &[u8]) -> Option<()> {
        let mut reader = Reader(payload);
        let serialization_version = reader.u8()?;
        let _compression_modes = reader.u16()?;
        let protocol_version = reader.u16()?;
        let offered = reader.u32()?;
        let _user_name = reader.string()?;

        if serialization_version > SERIALIZATION_VERSION {
            log::warn!("server wants unsupported serialization version {serialization_version}");
            return Some(());
        }
        self.versions = Some((serialization_version, protocol_version));

        let Some(method) = Mechanism::choose(offered) else {
            self.end(now, End::new(EndKind::NoCommonLoginMethod, "Unknown"));
            return Some(());
        };
        match (self.config.login_mode, method) {
            (LoginMode::LoginOnly, Mechanism::FirstSrp) => {
                let reason = "Name is not registered. \
                              To create an account on this server, click 'Register'";
                self.end(now, End::new(EndKind::NameNotRegistered, reason));
            }
            (LoginMode::RegisterOnly, Mechanism::Srp | Mechanism::LegacyPassword) => {
                let reason = "Name is taken. Please choose another name";
                self.end(now, End::new(EndKind::NameTaken, reason));
            }
            (_, Mechanism::FirstSrp) => {
                let password = self.config.password.clone();
                self.send_verifier(now, &password);
                self.auth = Auth::Registering;
            }
            (_, Mechanism::Srp | Mechanism::LegacyPassword) => {
                let password = self.config.password.clone();
                self.open_srp(now, method, &password);
            }
        }
        Some(())
    }

    fn handle_challenge(&mut self, now: Duration, payload: &[u8]) -> Option<()> {
        let Auth::Opened(client) = &self.auth else {
            log::warn!("ignoring an SRP challenge that was not asked for");
            return Some(());
        };
        let mut reader = Reader(payload);
        let salt = reader.string()?;
        let server_public = reader.string()?;
        let proof = client
            .prove(salt, server_public)
            .inspect_err(|error| log::warn!("{error}"))
            .ok()?;
        self.auth = Auth::Proved;
        let mut payload = Vec::new();
        put_string(&mut payload, &proof);
        self.transmit_login(now, to_server::SRP_BYTES_M, &payload);
        Some(())
    }

    fn handle_auth_accept(&mut self, now: Duration, payload: &[u8]) -> Option<()> {
        // Without a HELLO there is no telling how to read anything that follows.
        let (serialization_version, protocol_version) = self.versions?;
        let mut reader = Reader(payload);
        let _position = reader.take(12)?;
        let map_seed = reader.u64()?;
        let recommended_send_interval = f32::from_bits(reader.u32()?);
        self.sudo_methods = reader.u32()?;

        let registered = matches!(self.auth, Auth::Registering);
        self.auth = Auth::Idle;
        self.config.password = Zeroizing::default();
        self.phase = Phase::LoggedIn;

        let mut payload = Vec::new();
        put_string(&mut payload, self.config.language.as_bytes());
        self.transmit_login(now, to_server::INIT2, &payload);
        self.events.push_back(SessionEvent::LoggedIn(LoginInfo {
            serialization_version,
            protocol_version,
            map_seed,
            recommended_send_interval,
            registered,
        }));
        Some(())
    }
}

/// Later servers always send all three fields, older ones may leave out the last two.
fn parse_access_denied(payload: &[u8]) -> End {
    let mut reader = Reader(payload);
    let Some(code) = reader.u8().map(DenyCode::from) else {
        return End::new(EndKind::ClosedByServer, ABORTED);
    };
    let custom = reader.string().unwrap_or_default();
    let reconnect = reader.u8().unwrap_or_default() & 1 != 0;
    let reason = match custom {
        [] => code.message().to_owned(),
        text => String::from_utf8_lossy(text).into_owned(),
    };
    End {
        kind: EndKind::Denied(code),
        // The reference falls back to this text when the connection closes without a reason.
        reason: if reason.is_empty() {
            ABORTED.to_owned()
        } else {
            reason
        },
        reconnect: reconnect || code == DenyCode::TooManyUsers,
    }
}

fn parse_access_denied_legacy(payload: &[u8]) -> End {
    let mut reader = Reader(payload);
    let units: Vec<u16> = reader
        .u16()
        .and_then(|len| reader.take(usize::from(len) * 2))
        .unwrap_or_default()
        .as_chunks()
        .0
        .iter()
        .map(|&unit| u16::from_be_bytes(unit))
        .collect();
    let reason = String::from_utf16_lossy(&units);
    End::new(
        EndKind::DeniedLegacy,
        if reason.is_empty() { ABORTED } else { &reason },
    )
}

/// Appends a string with its length in front. Everything sent during login is far shorter than
/// the limit; a language code or name beyond it is cut off.
fn put_string(out: &mut Vec<u8>, bytes: &[u8]) {
    let len = u16::try_from(bytes.len()).unwrap_or(u16::MAX);
    out.extend(len.to_be_bytes());
    out.extend_from_slice(&bytes[..len.into()]);
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(head)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (&head, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(head)
    }

    fn u8(&mut self) -> Option<u8> {
        self.array().map(u8::from_be_bytes)
    }

    fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_be_bytes)
    }

    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_be_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_be_bytes)
    }

    fn string(&mut self) -> Option<&'a [u8]> {
        let len = self.u16()?;
        self.take(len.into())
    }
}
