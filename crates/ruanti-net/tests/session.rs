mod common;

use std::time::Duration;

use common::{AWFUL, Client, LinkQuality, PERFECT, Server, World, ms};
use num_bigint::BigUint;
use ruanti_net::command::{to_client, to_server};
use ruanti_net::session::{
    DenyCode, End, EndKind, LoginInfo, LoginMode, PasswordChangeError, SessionSendError,
};
use ruanti_net::srp::{legacy_password_hash, verifier};
use ruanti_net::{Session, SessionConfig, SessionEvent};
use sha2::{Digest, Sha256};

impl Client for Session {
    type Event = SessionEvent;

    fn receive(&mut self, now: Duration, datagram: &[u8]) {
        self.receive_datagram(now, datagram)
            .expect("the server double sends nothing invalid");
    }

    fn poll(&mut self, now: Duration) -> (Vec<SessionEvent>, Vec<Vec<u8>>, Option<Duration>) {
        let output = Session::poll(self, now);
        (output.events, output.datagrams, output.next_deadline)
    }
}

const PRIME: &str = "AC6BDB41324A9A9BF166DE5E1389582FAF72B6651987EE07FC3192943DB56050\
    A37329CBB4A099ED8193E0757767A13DD52312AB4B03310DCD7F48A9DA04FD50E8083969EDB767B0CF609517\
    9A163AB3661A05FBD5FAAAE82918A9962F0B93B855F97993EC975EEAA80D740ADBF4FF747359D041D5C33EA7\
    1D281E446B14773BCA97B43A23FB801676BD207A436C6481F1D2B9078717461A5B9D32E688F87748544523B5\
    24B0D57D5EA77A2775D2ECFA032CFBDBF52FB3786160279004E57AE6AF874E7303CE53299CCC041C7BC308D8\
    2A5698F3A8D0C38271AE35F8E9DBFBB694B5C803D89F7AE435DE236D525F54759B65E372FCD68EF20FA7111F\
    9E4AFF73";

fn hash(parts: &[&[u8]]) -> Vec<u8> {
    Sha256::digest(parts.concat()).to_vec()
}

fn padded(n: &BigUint) -> Vec<u8> {
    let bytes = n.to_bytes_be();
    [vec![0; 256 - bytes.len()], bytes].concat()
}

/// The server's half of SRP, after `srp_verifier_new`. Returns `B` and the expected proof.
fn srp_server(name: &str, salt: &[u8], verifier: &[u8], a: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let n = BigUint::parse_bytes(PRIME.as_bytes(), 16).unwrap();
    let g = BigUint::from(2u8);
    let v = BigUint::from_bytes_be(verifier);
    let secret = BigUint::from_bytes_be(&[0x5a; 32]);
    let a_number = BigUint::from_bytes_be(a);
    let k = BigUint::from_bytes_be(&hash(&[&padded(&n), &padded(&g)]));
    let b_number = (k * &v + g.modpow(&secret, &n)) % &n;
    let b = b_number.to_bytes_be();
    let u = BigUint::from_bytes_be(&hash(&[&padded(&a_number), &padded(&b_number)]));
    let shared = (a_number * v.modpow(&u, &n)).modpow(&secret, &n);
    let key = hash(&[&shared.to_bytes_be()]);
    let group: Vec<u8> = hash(&[&n.to_bytes_be()])
        .iter()
        .zip(hash(&[&[2]]))
        .map(|(x, y)| x ^ y)
        .collect();
    let proof = hash(&[&group, &hash(&[name.as_bytes()]), salt, a, &b, &key]);
    (b, proof)
}

fn string(bytes: &[u8]) -> Vec<u8> {
    [&(bytes.len() as u16).to_be_bytes(), bytes].concat()
}

fn read_string<'a>(data: &mut &'a [u8]) -> &'a [u8] {
    let len = usize::from(u16::from_be_bytes([data[0], data[1]]));
    let (text, rest) = data[2..].split_at(len);
    *data = rest;
    text
}

/// The account part of a server, as in `serverpackethandler.cpp`.
struct Accounts {
    /// Bits offered in `HELLO`.
    offer: u32,
    /// Salt and verifier.
    account: Option<(Vec<u8>, Vec<u8>)>,
    expected_proof: Vec<u8>,
    active: bool,
    handled: usize,
    inits: usize,
    log: Vec<(u16, Vec<u8>)>,
}

const NAME: &str = "Some_Player";
const SALT: &[u8] = b"0123456789abcdef";
const LEGACY: u32 = 1;
const SRP: u32 = 2;
const FIRST_SRP: u32 = 4;

impl Accounts {
    fn empty() -> Self {
        Self {
            offer: FIRST_SRP,
            account: None,
            expected_proof: Vec::new(),
            active: false,
            handled: 0,
            inits: 0,
            log: Vec::new(),
        }
    }

    fn with(password: &str) -> Self {
        let verifier = verifier(NAME, password.as_bytes(), SALT);
        Self {
            offer: SRP,
            account: Some((SALT.to_vec(), verifier)),
            ..Self::empty()
        }
    }

    fn accept(&mut self, server: &mut Server) {
        let mut payload = vec![0; 12];
        payload.extend(0x1122_3344_5566_7788u64.to_be_bytes());
        payload.extend(0.09f32.to_be_bytes());
        payload.extend(self.offer.to_be_bytes());
        server.send_command(to_client::AUTH_ACCEPT, &payload);
    }

    fn serve(&mut self, server: &mut Server) {
        while let Some((channel, message)) = server.received.get(self.handled).cloned() {
            self.handled += 1;
            let command = u16::from_be_bytes([message[0], message[1]]);
            let mut data = &message[2..];
            if command == 0 {
                continue;
            }
            assert_eq!(
                channel,
                if !(0x23..0x43).contains(&command) {
                    1
                } else {
                    0
                }
            );
            self.log.push((command, data.to_vec()));
            match command {
                to_server::INIT => {
                    self.inits += 1;
                    let expected = [&[29, 0, 0, 0, 37, 0, 53][..], &string(NAME.as_bytes())];
                    assert_eq!(data, expected.concat());
                    if self.inits == 1 {
                        let mut payload = vec![29, 0, 0, 0, 53];
                        payload.extend(self.offer.to_be_bytes());
                        payload.extend(string(b""));
                        server.send_command(to_client::HELLO, &payload);
                    }
                }
                to_server::FIRST_SRP => {
                    let salt = read_string(&mut data).to_vec();
                    let verifier = read_string(&mut data).to_vec();
                    assert_eq!(salt.len(), 16);
                    self.account = Some((salt, verifier));
                    self.offer = SRP;
                    if !self.active {
                        self.accept(server);
                    }
                }
                to_server::SRP_BYTES_A => {
                    let a = read_string(&mut data);
                    assert_eq!(data, [u8::from(self.offer != LEGACY)]);
                    let (salt, verifier) = self.account.as_ref().unwrap();
                    let (b, proof) = srp_server(NAME, salt, verifier, a);
                    self.expected_proof = proof;
                    let payload = [string(salt), string(&b)].concat();
                    server.send_command(to_client::SRP_BYTES_S_B, &payload);
                }
                to_server::SRP_BYTES_M => {
                    let right = read_string(&mut data) == self.expected_proof;
                    match (right, self.active) {
                        (true, false) => self.accept(server),
                        (true, true) => {
                            server.send_command(to_client::ACCEPT_SUDO_MODE, &4u32.to_be_bytes());
                        }
                        (false, false) => {
                            server.send_command(to_client::ACCESS_DENIED, &[0, 0, 0, 0]);
                            server.goodbye();
                        }
                        (false, true) => server.send_command(to_client::DENY_SUDO_MODE, &[]),
                    }
                }
                to_server::INIT2 => self.active = true,
                _ => {}
            }
        }
    }
}

fn config(password: &str) -> SessionConfig {
    SessionConfig::new(NAME, password, [3; 32])
}

struct Game {
    world: World<Session>,
    accounts: Accounts,
}

impl Game {
    fn new(config: SessionConfig, accounts: Accounts, quality: LinkQuality, seed: u64) -> Self {
        let start = ms(5000);
        let world = World::new(Session::new(start, config), start, quality, seed);
        Self { world, accounts }
    }

    /// Runs until the client has reported something, and returns it.
    fn next(&mut self) -> SessionEvent {
        let accounts = &mut self.accounts;
        self.world.run_until(ms(60_000), |w| {
            accounts.serve(&mut w.server);
            !w.events.is_empty()
        });
        self.world.events.remove(0)
    }

    fn run_for(&mut self, time: Duration) {
        let end = self.world.now + time;
        let accounts = &mut self.accounts;
        self.world.run_until(time * 2, |w| {
            accounts.serve(&mut w.server);
            w.now >= end
        });
    }

    fn verifier_matches(&self, password: &str) -> bool {
        let (salt, stored) = self.accounts.account.as_ref().unwrap();
        *stored == verifier(NAME, password.as_bytes(), salt)
    }
}

fn logged_in(registered: bool) -> SessionEvent {
    SessionEvent::LoggedIn(LoginInfo {
        serialization_version: 29,
        protocol_version: 53,
        map_seed: 0x1122_3344_5566_7788,
        recommended_send_interval: 0.09,
        registered,
    })
}

fn ended(event: SessionEvent) -> End {
    match event {
        SessionEvent::Ended(end) => end,
        other => panic!("expected the end, got {other:?}"),
    }
}

fn commands(game: &Game) -> Vec<u16> {
    game.accounts
        .log
        .iter()
        .map(|(c, _)| *c)
        .filter(|&c| c != to_server::INIT)
        .collect()
}

#[test]
fn registers_a_new_player() {
    let mut config = config("pass");
    config.language = "de".to_owned();
    let mut game = Game::new(config, Accounts::empty(), PERFECT, 0);
    assert_eq!(game.next(), logged_in(true));
    game.run_for(ms(100));
    assert!(game.verifier_matches("pass"));
    assert_eq!(commands(&game), [to_server::FIRST_SRP, to_server::INIT2]);
    let (_, first_srp) = &game.accounts.log[1];
    assert_eq!(first_srp.last(), Some(&0));
    assert_eq!(game.accounts.log[2].1, string(b"de"));
}

#[test]
fn marks_an_empty_password() {
    let mut game = Game::new(config(""), Accounts::empty(), PERFECT, 0);
    assert_eq!(game.next(), logged_in(true));
    assert!(game.verifier_matches(""));
    assert_eq!(game.accounts.log[1].1.last(), Some(&1));
}

#[test]
fn logs_in_and_exchanges_packets_over_an_awful_link() {
    for seed in 0..10 {
        let mut config = config("pass");
        config.connect_timeout = ms(60_000);
        let mut game = Game::new(config, Accounts::with("pass"), AWFUL, seed);
        let early = game
            .world
            .client
            .send(ms(5000), to_server::CHAT_MESSAGE, &[]);
        assert_eq!(early, Err(SessionSendError::NotLoggedIn));
        assert_eq!(game.next(), logged_in(false));

        game.world
            .server
            .send_command(to_client::ITEMDEF, &[7; 100_000]);
        let itemdef = SessionEvent::Packet {
            command: to_client::ITEMDEF,
            payload: vec![7; 100_000],
        };
        assert_eq!(game.next(), itemdef);

        let now = game.world.now;
        game.world
            .client
            .send(now, to_server::CHAT_MESSAGE, b"hi")
            .unwrap();
        game.run_for(ms(5000));
        assert_eq!(
            game.accounts.log.last(),
            Some(&(to_server::CHAT_MESSAGE, b"hi".to_vec()))
        );
        assert_eq!(
            game.world.client.send(now, 0x54, &[]),
            Err(SessionSendError::UnknownCommand(0x54))
        );
    }
}

#[test]
fn legacy_accounts_use_the_old_hash() {
    let mut accounts = Accounts::with(&legacy_password_hash(NAME, "pass"));
    accounts.offer = LEGACY;
    let mut game = Game::new(config("pass"), accounts, PERFECT, 0);
    assert_eq!(game.next(), logged_in(false));

    // Changing the password turns the account into a modern one.
    let now = game.world.now;
    game.world
        .client
        .change_password(now, "pass", "new")
        .unwrap();
    assert_eq!(game.next(), SessionEvent::PasswordChangeSent);
    game.run_for(ms(100));
    assert!(game.verifier_matches("new"));
}

#[test]
fn wrong_password_is_denied() {
    let mut game = Game::new(config("wrong"), Accounts::with("pass"), PERFECT, 0);
    let end = ended(game.next());
    assert_eq!(end.kind, EndKind::Denied(DenyCode::WrongPassword));
    assert_eq!(end.reason, "Invalid password");
    assert!(!end.reconnect);
    assert!(game.world.client.is_finished());
    game.run_for(ms(500));
    assert!(game.world.events.is_empty(), "the end is reported once");
}

#[test]
fn changes_the_password() {
    let mut game = Game::new(config("old"), Accounts::with("old"), PERFECT, 0);
    let now = game.world.now;
    let too_early = game.world.client.change_password(now, "old", "new");
    assert_eq!(too_early, Err(PasswordChangeError::NotLoggedIn));
    assert_eq!(game.next(), logged_in(false));
    game.run_for(ms(100));

    let now = game.world.now;
    game.world
        .client
        .change_password(now, "mistyped", "new")
        .unwrap();
    let again = game.world.client.change_password(now, "old", "new");
    assert_eq!(again, Err(PasswordChangeError::InProgress));
    assert_eq!(game.next(), SessionEvent::PasswordChangeDenied);
    assert!(game.verifier_matches("old"));

    let now = game.world.now;
    game.world
        .client
        .change_password(now, "old", "new")
        .unwrap();
    assert_eq!(game.next(), SessionEvent::PasswordChangeSent);
    game.run_for(ms(100));
    assert!(game.verifier_matches("new"));
    // No two salts or secrets may be the same.
    let mut sent: Vec<_> = game
        .accounts
        .log
        .iter()
        .filter(|(c, _)| *c >= 0x50)
        .collect();
    let count = sent.len();
    sent.sort();
    sent.dedup();
    assert_eq!((count, sent.len()), (7, 7));
}

#[test]
fn respects_the_login_mode() {
    let mut only_login = config("pass");
    only_login.login_mode = LoginMode::LoginOnly;
    let mut game = Game::new(only_login, Accounts::empty(), PERFECT, 0);
    assert_eq!(ended(game.next()).kind, EndKind::NameNotRegistered);
    assert!(game.accounts.account.is_none());

    let mut only_register = config("pass");
    only_register.login_mode = LoginMode::RegisterOnly;
    let mut game = Game::new(only_register, Accounts::with("pass"), PERFECT, 0);
    assert_eq!(ended(game.next()).kind, EndKind::NameTaken);
    game.run_for(ms(100));
    assert!(game.world.server.said_goodbye);
}

#[test]
fn offers_the_configured_protocol_versions() {
    let mut config = config("pass");
    config.protocol_versions = 40..=50;
    let mut session = Session::new(ms(0), config);
    session.poll(ms(0));
    let init = session.poll(ms(100)).datagrams.pop().unwrap();
    assert_eq!(init[7..17], [1, 0, 2, 29, 0, 0, 0, 40, 0, 50]);
}

#[test]
fn unknown_login_methods_end_the_session() {
    let accounts = Accounts {
        offer: 8,
        ..Accounts::empty()
    };
    let mut game = Game::new(config("pass"), accounts, PERFECT, 0);
    assert_eq!(ended(game.next()).kind, EndKind::NoCommonLoginMethod);
}

fn denial(command: u16, payload: &[u8]) -> End {
    let mut game = Game::new(config("pass"), Accounts::with("pass"), PERFECT, 0);
    assert_eq!(game.next(), logged_in(false));
    game.world.server.send_command(command, payload);
    ended(game.next())
}

#[test]
fn understands_every_form_of_denial() {
    let codes = [
        (0, "Invalid password"),
        (5, "Player name not allowed"),
        (9, "Internal server error"),
        (11, "Server shutting down"),
        (77, "Unknown disconnect reason."),
    ];
    for (code, text) in codes {
        let end = denial(to_client::ACCESS_DENIED, &[code, 0, 0, 0]);
        assert_eq!(
            (end.kind, &*end.reason),
            (EndKind::Denied(code.into()), text)
        );
        assert!(!end.reconnect);
        // Before 5.10 the code could be all there was.
        assert_eq!(denial(to_client::ACCESS_DENIED, &[code]).reason, text);
    }

    let restart = [&[11][..], &string(b"Back in a minute"), &[1]].concat();
    let end = denial(to_client::ACCESS_DENIED, &restart);
    assert_eq!((&*end.reason, end.reconnect), ("Back in a minute", true));
    assert!(
        denial(to_client::ACCESS_DENIED, &[6, 0, 0, 0]).reconnect,
        "too many users"
    );

    // u16 count, then UTF-16 with a surrogate pair
    let legacy = [0, 4, 0, b'N', 0xd8, 0x3d, 0xde, 0x00, 0, b'!'];
    let end = denial(to_client::ACCESS_DENIED_LEGACY, &legacy);
    assert_eq!(
        (end.kind, &*end.reason),
        (EndKind::DeniedLegacy, "N\u{1f600}!")
    );
    let aborted = "Connection aborted (protocol error?).";
    assert_eq!(denial(to_client::ACCESS_DENIED_LEGACY, &[]).reason, aborted);
    assert_eq!(denial(to_client::ACCESS_DENIED, &[]).reason, aborted);
}

#[test]
fn a_malformed_login_packet_ends_the_session() {
    let mut game = Game::new(config("pass"), Accounts::with("pass"), PERFECT, 0);
    game.world.server.send_command(to_client::HELLO, &[29, 0]);
    assert_eq!(ended(game.next()).kind, EndKind::ProtocolError);
}

#[test]
fn init_is_repeated_until_the_connection_attempt_is_given_up() {
    let start = ms(5000);
    let mut session = Session::new(start, config("pass"));
    let mut now = start;
    let mut inits = Vec::new();
    let end = loop {
        let output = session.poll(now);
        // unreliable, on channel 1
        if output
            .datagrams
            .iter()
            .any(|d| d[6..].starts_with(&[1, 1, 0, 2]))
        {
            inits.push((now - start).as_millis());
        }
        if let Some(event) = output.events.into_iter().next() {
            break ended(event);
        }
        now = output.next_deadline.unwrap();
    };
    assert_eq!(inits, [100, 1600, 3100, 4600, 6100, 7600, 9100]);
    assert_eq!(
        (end.kind, &*end.reason),
        (EndKind::TimedOut, "Connection timed out.")
    );
    assert_eq!(now - start, ms(10_000));
}

#[test]
fn leaving_is_reported_and_told_to_the_server() {
    let mut game = Game::new(config("pass"), Accounts::with("pass"), PERFECT, 0);
    assert_eq!(game.next(), logged_in(false));
    let now = game.world.now;
    game.world.client.disconnect(now);
    assert_eq!(ended(game.next()).kind, EndKind::Local);
    game.run_for(ms(100));
    assert!(game.world.server.said_goodbye);
}
