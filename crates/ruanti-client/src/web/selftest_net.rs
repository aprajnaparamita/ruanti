//! Joins a real server from a test page, without the game. It does just as much of a client's
//! work as makes the server send its map, and keeps count of what comes.
use super::{Login, LoginMode, NetEvent, NetLink, PackedBlock, Target};
use js_sys::JSON;
use ruanti_types::CONTENT_AIR;
use std::collections::BTreeMap;
use wasm_bindgen::prelude::*;
use web_sys::Performance;

mod command {
    // From the server.
    pub const MOVE_PLAYER: u16 = 0x34;
    pub const ANNOUNCE_MEDIA: u16 = 0x3C;
    // From us.
    pub const PLAYERPOS: u16 = 0x23;
    pub const GOTBLOCKS: u16 = 0x24;
    pub const CLIENT_READY: u16 = 0x43;
}

/// Milliseconds between two reports of the player's position.
const POSITION_INTERVAL: f64 = 100.0;

/// How long something took per frame, in milliseconds. Browsers round their clocks to 0.1 ms, so
/// only the sum over many frames says something about small times.
#[derive(Default)]
struct Times {
    count: u32,
    sum: f64,
    max: f64,
}

impl Times {
    fn add(&mut self, time: f64) {
        self.count += 1;
        self.sum += time;
        self.max = self.max.max(time);
    }

    fn json(&self) -> String {
        format!(
            r#"{{"count":{},"sum":{:.3},"max":{:.3}}}"#,
            self.count, self.sum, self.max
        )
    }
}

#[wasm_bindgen]
pub struct NetSelftest {
    link: NetLink,
    clock: Performance,
    events: Vec<NetEvent>,
    /// As the server last gave it, in its own bytes: three floats.
    position: Option<[u8; 12]>,
    /// In degrees.
    yaw: i32,
    position_due: f64,
    /// JSON values by name.
    facts: BTreeMap<&'static str, String>,
    kinds: BTreeMap<&'static str, u32>,
    packets: BTreeMap<u16, u32>,
    payload_bytes: usize,
    blocks: u32,
    blocks_with_meta: u32,
    solid_nodes: usize,
    bad_blocks: u32,
    most_blocks_per_frame: usize,
    drain: Times,
    unpack: Times,
}

#[wasm_bindgen]
impl NetSelftest {
    /// `server` is the slug of a server or `host:port`.
    #[wasm_bindgen(constructor)]
    pub fn new(
        base: &str,
        server: &str,
        name: &str,
        password: &str,
        language: &str,
    ) -> Result<NetSelftest, JsValue> {
        let target = match server.rsplit_once(':') {
            Some((host, port)) => Target::Address {
                host: host.into(),
                port: port.parse().map_err(|_| "the port is not a number")?,
            },
            None => Target::Preset(server.into()),
        };
        let login = Login {
            name: name.into(),
            password: password.into(),
            language: language.into(),
            mode: LoginMode::Any,
        };
        let clock = web_sys::window()
            .and_then(|w| w.performance())
            .ok_or("there is no clock")?;
        Ok(NetSelftest {
            link: NetLink::connect(base, &target, login)?,
            clock,
            events: Vec::new(),
            position: None,
            yaw: 0,
            position_due: 0.0,
            facts: BTreeMap::new(),
            kinds: BTreeMap::new(),
            packets: BTreeMap::new(),
            payload_bytes: 0,
            blocks: 0,
            blocks_with_meta: 0,
            solid_nodes: 0,
            bad_blocks: 0,
            most_blocks_per_frame: 0,
            drain: Times::default(),
            unpack: Times::default(),
        })
    }

    /// Call this once per frame.
    pub fn frame(&mut self) {
        let start = self.clock.now();
        let mut events = std::mem::take(&mut self.events);
        self.link.drain(&mut events);
        if !events.is_empty() {
            self.drain.add(self.clock.now() - start);
        }
        let mut blocks = Vec::new();
        for event in events.drain(..) {
            match event {
                NetEvent::Block(block) => blocks.push(block),
                event => self.take(event),
            }
        }
        self.events = events;
        if !blocks.is_empty() {
            self.take_blocks(&blocks);
        }

        if let Some(position) = self.position
            && start >= self.position_due
        {
            self.position_due = start + POSITION_INTERVAL;
            self.link
                .send(command::PLAYERPOS, &player_position(position, self.yaw));
        }
    }

    /// Turns the player. The server then sends what can be seen in that direction.
    pub fn look(&mut self, yaw: i32) {
        self.yaw = yaw;
    }

    pub fn send(&self, command: u16, payload: &[u8]) {
        self.link.send(command, payload);
    }

    pub fn change_password(&self, old: &str, new: &str) {
        self.link.change_password(old, new);
    }

    pub fn disconnect(&self) {
        self.link.disconnect();
    }

    /// Everything that was counted and measured, as JSON.
    pub fn report(&self) -> String {
        let number = |name, n: usize| format!(r#""{name}":{n}"#);
        let map = |name, entries: Vec<String>| format!(r#""{name}":{{{}}}"#, entries.join(","));
        let kinds = self
            .kinds
            .iter()
            .map(|(kind, n)| format!(r#""{kind}":{n}"#));
        let packets = self
            .packets
            .iter()
            .map(|(command, n)| format!(r#""{command:#04x}":{n}"#));
        let mut fields = vec![
            map("events", kinds.collect()),
            map("packets", packets.collect()),
            number("payload_bytes", self.payload_bytes),
            number("blocks", self.blocks as usize),
            number("blocks_with_meta", self.blocks_with_meta as usize),
            number("bad_blocks", self.bad_blocks as usize),
            number("most_blocks_per_frame", self.most_blocks_per_frame),
            number("solid_nodes", self.solid_nodes),
            format!(r#""drain_ms":{}"#, self.drain.json()),
            format!(r#""unpack_ms":{}"#, self.unpack.json()),
        ];
        fields.extend(
            self.facts
                .iter()
                .map(|(name, value)| format!(r#""{name}":{value}"#)),
        );
        format!("{{{}}}", fields.join(","))
    }
}

impl NetSelftest {
    fn take(&mut self, event: NetEvent) {
        let now = self.clock.now();
        let kind = match event {
            NetEvent::LoggedIn(info) => {
                self.facts.insert("logged_in_at", format!("{now:.1}"));
                self.facts.insert("login", json_text(&format!("{info:?}")));
                "logged_in"
            }
            NetEvent::Packet { command, payload } => {
                *self.packets.entry(command).or_default() += 1;
                self.payload_bytes += payload.len();
                match command {
                    // The definitions have come before this. A game would load the media now.
                    command::ANNOUNCE_MEDIA => {
                        self.link.send(command::CLIENT_READY, &client_ready());
                    }
                    command::MOVE_PLAYER => self.position = payload.first_chunk().copied(),
                    _ => {}
                }
                self.facts.insert("last_packet_at", format!("{now:.1}"));
                "packet"
            }
            // These go to `take_blocks`.
            NetEvent::Block(_) => return,
            NetEvent::Stats(stats) => {
                self.facts.insert("stats", json_text(&format!("{stats:?}")));
                "stats"
            }
            NetEvent::Alive => "alive",
            NetEvent::PasswordChange { sent } => {
                self.facts.insert("password_change_sent", sent.to_string());
                "password_change"
            }
            NetEvent::Ended(ended) => {
                self.facts.insert("ended_at", format!("{now:.1}"));
                self.facts.insert("ended", json_text(&format!("{ended:?}")));
                "ended"
            }
        };
        *self.kinds.entry(kind).or_default() += 1;
    }

    fn take_blocks(&mut self, packed: &[PackedBlock]) {
        let start = self.clock.now();
        let blocks: Vec<_> = packed.iter().map(PackedBlock::unpack).collect();
        self.unpack.add(self.clock.now() - start);
        self.most_blocks_per_frame = self.most_blocks_per_frame.max(blocks.len());

        for (packed, block) in packed.iter().zip(blocks) {
            match block {
                Ok(block) => {
                    self.blocks += 1;
                    let solid = block.nodes.iter().filter(|n| n.content != CONTENT_AIR);
                    self.solid_nodes += solid.count();
                    if !block.meta.is_empty() {
                        self.blocks_with_meta += 1;
                        self.facts
                            .insert("last_meta", json_text(&format!("{:?}", block.meta)));
                    }
                }
                Err(error) => {
                    log::error!("bad block at {}: {error}", packed.position);
                    self.bad_blocks += 1;
                }
            }
        }
        // The server only goes on when it knows that they have arrived.
        for some in packed.chunks(u8::MAX.into()) {
            let mut got = vec![some.len() as u8];
            for block in some {
                got.extend(
                    block
                        .position
                        .to_array()
                        .iter()
                        .flat_map(|n| n.to_be_bytes()),
                );
            }
            self.link.send(command::GOTBLOCKS, &got);
        }
        *self.kinds.entry("block").or_default() += packed.len() as u32;
    }
}

fn json_text(text: &str) -> String {
    JSON::stringify(&text.into())
        .map(String::from)
        .unwrap_or_default()
}

fn client_ready() -> Vec<u8> {
    let name = b"ruanti self test";
    let mut out = vec![0, 1, 0, 0]; // version
    out.extend((name.len() as u16).to_be_bytes());
    out.extend(name);
    out.extend([0, 11]); // formspec version
    out
}

/// Standing still. `position` is in the form of `MOVE_PLAYER`.
fn player_position(position: [u8; 12], yaw: i32) -> Vec<u8> {
    let mut out = Vec::new();
    for bytes in position.as_chunks().0 {
        out.extend(((f32::from_be_bytes(*bytes) * 100.0) as i32).to_be_bytes());
    }
    out.extend([0; 12]); // speed
    out.extend([0; 4]); // pitch
    out.extend((yaw * 100).to_be_bytes());
    out.extend([0; 4]); // keys
    out.push(100); // field of view, in 1/80 radians
    out.push(12); // wanted range, in blocks
    out.push(0); // camera not inverted
    out.extend([0; 8]); // movement speed and direction
    out
}
