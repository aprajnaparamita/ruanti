//! A server's end of the transport and a bad network, written independently of the crate from
//! the packet layouts in the reference.
#![allow(dead_code)] // each test binary uses its own part

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::time::Duration;

pub const fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

/// Small deterministic generator (splitmix64).
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, limit: u64) -> u64 {
        self.next() % limit
    }

    pub fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.next() as u8).collect()
    }
}

/// Chances are in percent. Different delays for different datagrams reorder them.
#[derive(Clone, Copy)]
pub struct LinkQuality {
    pub loss: u64,
    pub duplication: u64,
    pub min_delay: u64,
    pub max_delay: u64,
}

pub const PERFECT: LinkQuality = LinkQuality {
    loss: 0,
    duplication: 0,
    min_delay: 10,
    max_delay: 10,
};
pub const AWFUL: LinkQuality = LinkQuality {
    loss: 20,
    duplication: 10,
    min_delay: 10,
    max_delay: 90,
};

/// One direction of the network.
pub struct Link {
    quality: LinkQuality,
    rng: Rng,
    sent: u64,
    in_transit: BTreeMap<(Duration, u64), Vec<u8>>,
}

impl Link {
    pub fn new(quality: LinkQuality, seed: u64) -> Self {
        Self {
            quality,
            rng: Rng(seed),
            sent: 0,
            in_transit: BTreeMap::new(),
        }
    }

    pub fn send(&mut self, now: Duration, datagram: Vec<u8>) {
        assert!(
            datagram.len() <= 512,
            "datagram of {} bytes",
            datagram.len()
        );
        let copies = if self.rng.below(100) < self.quality.duplication {
            2
        } else {
            1
        };
        for _ in 0..copies {
            self.sent += 1;
            if self.rng.below(100) < self.quality.loss {
                continue;
            }
            let spread = self.quality.max_delay - self.quality.min_delay + 1;
            let delay = ms(self.quality.min_delay + self.rng.below(spread));
            self.in_transit
                .insert((now + delay, self.sent), datagram.clone());
        }
    }

    pub fn next_arrival(&self) -> Option<Duration> {
        self.in_transit.first_key_value().map(|(&(at, _), _)| at)
    }

    pub fn receive(&mut self, now: Duration) -> Option<Vec<u8>> {
        (self.next_arrival()? <= now).then(|| self.in_transit.pop_first().unwrap().1)
    }
}

const WINDOW: usize = 400;
const RESEND: Duration = ms(300);
pub const CLIENT_ID: u16 = 0x2a17;

#[derive(Default)]
struct ServerChannel {
    expected: Option<u16>,
    early: HashMap<u16, Vec<u8>>,
    next_seqnum: Option<u16>,
    next_split: Option<u16>,
    queue: VecDeque<Vec<u8>>,
    unacknowledged: VecDeque<(u16, Vec<u8>, Duration)>,
    splits: HashMap<u16, Vec<Option<Vec<u8>>>>,
}

/// Talks to one client. Knows nothing of adaptive windows or timeouts.
#[derive(Default)]
pub struct Server {
    channels: [ServerChannel; 3],
    outbox: Vec<Vec<u8>>,
    greeted: bool,
    /// The client has used the peer id it was given.
    pub fully_open: bool,
    pub said_goodbye: bool,
    pub received: Vec<(u8, Vec<u8>)>,
    pub pings: usize,
}

fn header(channel: u8) -> Vec<u8> {
    let mut out = vec![0x4f, 0x45, 0x74, 0x03, 0, 1, channel];
    out.reserve(505);
    out
}

fn be16(bytes: &[u8]) -> u16 {
    u16::from(bytes[0]) * 256 + u16::from(bytes[1])
}

impl Server {
    fn queue_reliable(&mut self, channel: u8, inner: Vec<u8>) {
        let ch = &mut self.channels[usize::from(channel)];
        let seqnum = ch.next_seqnum.unwrap_or(65500);
        ch.next_seqnum = Some(seqnum.wrapping_add(1));
        let mut packet = header(channel);
        packet.push(3);
        packet.extend(seqnum.to_be_bytes());
        packet.extend(inner);
        ch.queue.push_back(packet);
    }

    fn cut(&mut self, channel: u8, message: &[u8], room: usize) -> Vec<Vec<u8>> {
        if message.len() < room {
            return vec![[&[1], message].concat()];
        }
        let ch = &mut self.channels[usize::from(channel)];
        let split = ch.next_split.unwrap_or(65500);
        ch.next_split = Some(split.wrapping_add(1));
        let chunks: Vec<_> = message.chunks(room - 7).collect();
        let count = u16::try_from(chunks.len()).unwrap();
        let cut = |(i, chunk): (usize, &&[u8])| {
            let i = i as u16;
            let mut out = vec![2];
            [split, count, i]
                .iter()
                .for_each(|n| out.extend(n.to_be_bytes()));
            out.extend(*chunk);
            out
        };
        chunks.iter().enumerate().map(cut).collect()
    }

    pub fn send(&mut self, channel: u8, reliable: bool, message: &[u8]) {
        if reliable {
            for inner in self.cut(channel, message, 502) {
                self.queue_reliable(channel, inner);
            }
        } else {
            for inner in self.cut(channel, message, 505) {
                self.outbox.push([header(channel), inner].concat());
            }
        }
    }

    pub fn send_command(&mut self, command: u16, payload: &[u8]) {
        self.send(0, true, &[&command.to_be_bytes(), payload].concat());
    }

    pub fn goodbye(&mut self) {
        self.outbox.push([header(0), vec![0, 3]].concat());
    }

    pub fn is_idle(&self) -> bool {
        self.channels
            .iter()
            .all(|c| c.queue.is_empty() && c.unacknowledged.is_empty())
    }

    pub fn receive(&mut self, datagram: &[u8]) {
        assert_eq!(datagram[..4], [0x4f, 0x45, 0x74, 0x03]);
        let sender = be16(&datagram[4..]);
        let channel = datagram[6];
        if sender == 0 {
            assert!(
                !self.fully_open || self.greeted,
                "id 0 from a client that has one"
            );
            if self.fully_open {
                return;
            }
            if !self.greeted {
                self.greeted = true;
                let id = CLIENT_ID.to_be_bytes();
                self.queue_reliable(0, vec![0, 1, id[0], id[1]]);
            }
        } else {
            assert_eq!(sender, CLIENT_ID);
            self.fully_open = true;
        }
        let body = &datagram[7..];
        if body[0] != 3 {
            return self.process(channel, body);
        }
        let seqnum = be16(&body[1..]);
        let ack = [header(channel), vec![0, 0, body[1], body[2]]].concat();
        self.outbox.push(ack);
        let ch = &mut self.channels[usize::from(channel)];
        let expected = ch.expected.get_or_insert(65500);
        if seqnum.wrapping_sub(*expected) < 0x8000 {
            ch.early.insert(seqnum, body[3..].to_vec());
        }
        loop {
            let ch = &mut self.channels[usize::from(channel)];
            let expected = ch.expected.as_mut().unwrap();
            let Some(inner) = ch.early.remove(expected) else {
                break;
            };
            *expected = expected.wrapping_add(1);
            self.process(channel, &inner);
        }
    }

    fn process(&mut self, channel: u8, body: &[u8]) {
        let ch = &mut self.channels[usize::from(channel)];
        match body {
            [0, 0, a, b] => {
                let seqnum = be16(&[*a, *b]);
                ch.unacknowledged.retain(|(s, ..)| *s != seqnum);
            }
            [0, 2] => self.pings += 1,
            [0, 3] => self.said_goodbye = true,
            [1, message @ ..] => self.received.push((channel, message.to_vec())),
            [2, rest @ ..] => {
                let (split, count, i) = (be16(rest), be16(&rest[2..]), be16(&rest[4..]));
                let chunks = ch.splits.entry(split).or_insert(vec![None; count.into()]);
                chunks[usize::from(i)] = Some(rest[6..].to_vec());
                if chunks.iter().all(Option::is_some) {
                    let chunks = ch.splits.remove(&split).unwrap();
                    let message = chunks.into_iter().flatten().collect::<Vec<_>>().concat();
                    self.received.push((channel, message));
                }
            }
            other => panic!("client sent {other:?}"),
        }
    }

    pub fn transmit(&mut self, now: Duration) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for ch in &mut self.channels {
            for (_, packet, sent) in &mut ch.unacknowledged {
                if now >= *sent + RESEND {
                    *sent = now;
                    out.push(packet.clone());
                }
            }
            while ch.unacknowledged.len() < WINDOW
                && let Some(packet) = ch.queue.pop_front()
            {
                ch.unacknowledged
                    .push_back((be16(&packet[8..]), packet.clone(), now));
                out.push(packet);
            }
        }
        // Like the reference, which relies on a goodbye not overtaking the reason for it.
        out.append(&mut self.outbox);
        out
    }
}

/// What a simulation needs from the client under test.
pub trait Client {
    type Event;
    fn receive(&mut self, now: Duration, datagram: &[u8]);
    /// Returns events, datagrams and the next deadline.
    fn poll(&mut self, now: Duration) -> (Vec<Self::Event>, Vec<Vec<u8>>, Option<Duration>);
}

/// A client and a server joined by two links, on a simulated clock.
pub struct World<C: Client> {
    pub now: Duration,
    pub client: C,
    pub server: Server,
    pub events: Vec<C::Event>,
    pub datagrams_from_client: usize,
    up: Link,
    down: Link,
}

const SERVER_TICK: Duration = ms(20);

impl<C: Client> World<C> {
    pub fn new(client: C, now: Duration, quality: LinkQuality, seed: u64) -> Self {
        Self {
            now,
            client,
            server: Server::default(),
            events: Vec::new(),
            datagrams_from_client: 0,
            up: Link::new(quality, seed),
            down: Link::new(quality, !seed),
        }
    }

    pub fn set_quality(&mut self, quality: LinkQuality) {
        self.up.quality = quality;
        self.down.quality = quality;
    }

    /// Runs until `done`, which is asked after every step. Panics after `limit`.
    pub fn run_until(&mut self, limit: Duration, mut done: impl FnMut(&mut Self) -> bool) {
        let end = self.now + limit;
        loop {
            while let Some(datagram) = self.up.receive(self.now) {
                self.server.receive(&datagram);
            }
            while let Some(datagram) = self.down.receive(self.now) {
                self.client.receive(self.now, &datagram);
            }
            for datagram in self.server.transmit(self.now) {
                self.down.send(self.now, datagram);
            }
            let (events, datagrams, deadline) = self.client.poll(self.now);
            self.events.extend(events);
            self.datagrams_from_client += datagrams.len();
            for datagram in datagrams {
                self.up.send(self.now, datagram);
            }
            if done(self) {
                return;
            }
            let next = [deadline, self.up.next_arrival(), self.down.next_arrival()]
                .into_iter()
                .flatten()
                .fold(self.now + SERVER_TICK, Duration::min);
            self.now = next.max(self.now + Duration::from_micros(1));
            assert!(self.now < end, "nothing came of it within {limit:?}");
        }
    }

    pub fn run_for(&mut self, time: Duration) {
        let end = self.now + time;
        self.run_until(time + SERVER_TICK * 2, |w| w.now >= end);
    }
}
