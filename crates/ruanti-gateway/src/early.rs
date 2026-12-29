//! Acknowledges the server's packets on behalf of the page while a player is joining.
//!
//! Luanti's server takes one message from its queue whenever everything before it has been
//! acknowledged, or after 50 ms. A game with 600 parts of media so takes 600 round trips to join.
//! Here next to the server, the acknowledgement is there at once.
//!
//! This may only be done for a packet that the WebSocket has taken, since the server then forgets
//! it. From there on, TCP delivers it.
//!
//! The server hardly slows down for a slow line: it sends up to 2048 packets without an
//! acknowledgement, and then sends them again. If all that went into the WebSocket, the answers
//! that keep the page connected would wait behind it for longer than the page has patience. So
//! these packets are held here, and only as many are on their way as arrive within a moment.
//! Everything else overtakes them; the page puts reliable packets in order by their numbers.

use crate::relay::{HEADER, PROTOCOL_ID};
use axum::body::Bytes;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// The server's peer id.
const SERVER: [u8; 2] = [0, 1];
const CHANNELS: usize = 3;
const NUMBERS: usize = 1 << 16;

/// How many packets the page itself acknowledges first. Because of an integer division, Luanti
/// keeps the second round trip time that it measures as the player's average until the player
/// leaves (`Peer::RTTStatistics`), and derives from it when to send a packet again. If that were
/// our round trip time, it would send everything twice to a player far away. Two more, since
/// acknowledgements can get lost.
const MEASURED: usize = 4;

/// How many packets may be on their way to the page: at first, at least and at most.
const FIRST_WINDOW: usize = 64;
const LEAST_WINDOW: usize = 32;
pub const UNDER_WAY: usize = 2048;

/// While packets wait on their way for less than this, there may be more of them, and if it is
/// more than the second, there must be fewer.
const SHORT_WAIT: Duration = Duration::from_millis(250);
const LONG_WAIT: Duration = Duration::from_millis(750);

/// How many packets are held at most: what Luanti sends without an acknowledgement, on all
/// channels. What a server sends beyond that is dropped, and it has to send it again.
const HELD: usize = CHANNELS * 2048;
const HELD_BYTES: usize = 4 * 1024 * 1024;

/// A datagram with an acknowledgement.
pub type Ack = [u8; HEADER + 4];

/// Channel and number.
type Packet = (usize, u16);

/// One bit for each number of each channel.
#[derive(Debug)]
struct Marks(Vec<u64>);

impl Marks {
    fn new() -> Self {
        Self(vec![0; CHANNELS * NUMBERS / 64])
    }

    fn place((channel, number): Packet) -> (usize, u64) {
        let index = channel * NUMBERS + usize::from(number);
        (index / 64, 1 << (index % 64))
    }

    fn has(&self, packet: Packet) -> bool {
        let (word, bit) = Self::place(packet);
        self.0[word] & bit != 0
    }

    fn set(&mut self, packet: Packet, on: bool) {
        let (word, bit) = Self::place(packet);
        if on {
            self.0[word] |= bit;
        } else {
            self.0[word] &= !bit;
        }
    }
}

/// How many packets may be on their way. It follows from how long they take, so that a fast line
/// is used in full and a slow one gets no long queue.
#[derive(Debug)]
struct Window {
    size: usize,
    /// The shortest time that a packet and its acknowledgement have taken.
    round_trip: Duration,
    /// Packets from before this say nothing about the present size.
    reduced: Option<Instant>,
}

impl Window {
    /// Packets have arrived, the last of which was sent at `sent`. `full` tells whether there
    /// were as many on their way as allowed.
    fn arrived(&mut self, count: usize, sent: Instant, now: Instant, full: bool) {
        let took = now.saturating_duration_since(sent);
        self.round_trip = self.round_trip.min(took);
        let waited = took - self.round_trip;
        if waited < SHORT_WAIT {
            if full {
                self.size = (self.size + count).min(UNDER_WAY);
            }
        } else if waited > LONG_WAIT && self.reduced.is_none_or(|at| sent > at) {
            self.size = (self.size - self.size / 4).max(LEAST_WINDOW);
            self.reduced = Some(now);
        }
    }
}

#[derive(Debug)]
struct State {
    /// Channels and numbers of the first packets that the page has acknowledged.
    measured: Vec<Packet>,
    /// The latest number of each channel.
    latest: [Option<u16>; CHANNELS],
    /// Packets that are ours to acknowledge, and those of them that we have acknowledged. Numbers
    /// come again after 65536 packets, so both are cleared as `latest` moves on.
    ours: Marks,
    done: Marks,
    /// Packets of ours that wait for their turn.
    held: VecDeque<(Packet, Bytes)>,
    held_bytes: usize,
    /// Packets of ours that the WebSocket may not have taken yet.
    fed: Vec<Packet>,
    /// Packets of ours that the server has to hear about.
    acks: VecDeque<Packet>,
    /// Packets of ours that the page may not have yet, in the order in which they were passed on,
    /// and when that was.
    under_way: VecDeque<(Packet, Instant)>,
    window: Window,
}

#[derive(Debug)]
pub struct Early(Option<Box<State>>);

/// What to do with a datagram from the server.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// It goes to the page at once.
    PassOn,
    /// [`Early::release`] returns it when it is its turn.
    Held,
    /// There is no room for it.
    Dropped,
}

/// The number of a reliable packet that every client acknowledges, and its channel.
fn reliable(datagram: &[u8]) -> Option<Packet> {
    let (header, packet) = datagram.split_at_checked(HEADER)?;
    let channel = usize::from(header[6]);
    // With anything else inside, it is up to the page what to do.
    let [3, high, low, 0..=2, _, ..] = *packet else {
        return None;
    };
    (header[4..6] == SERVER && channel < CHANNELS)
        .then(|| (channel, u16::from_be_bytes([high, low])))
}

/// What the page acknowledges with this datagram.
fn acknowledged(datagram: &[u8]) -> Option<Packet> {
    let (header, packet) = datagram.split_at_checked(HEADER)?;
    let channel = usize::from(header[6]);
    match *packet {
        [0, 0, high, low, ..] if channel < CHANNELS => {
            Some((channel, u16::from_be_bytes([high, low])))
        }
        _ => None,
    }
}

impl State {
    /// Forgets what the numbers up to this one have meant the last time.
    fn move_on(&mut self, (channel, number): Packet) {
        let Some(latest) = self.latest[channel] else {
            self.latest[channel] = Some(number);
            return;
        };
        let ahead = number.wrapping_sub(latest);
        if ahead < 0x8000 {
            for step in 1..=ahead {
                let packet = (channel, latest.wrapping_add(step));
                self.ours.set(packet, false);
                self.done.set(packet, false);
            }
            self.latest[channel] = Some(number);
        }
    }
}

impl Early {
    pub fn new(enabled: bool) -> Self {
        Self(enabled.then(|| {
            Box::new(State {
                measured: Vec::new(),
                latest: [None; CHANNELS],
                ours: Marks::new(),
                done: Marks::new(),
                held: VecDeque::new(),
                held_bytes: 0,
                fed: Vec::new(),
                acks: VecDeque::new(),
                under_way: VecDeque::new(),
                window: Window {
                    size: FIRST_WINDOW,
                    round_trip: Duration::MAX,
                    reduced: None,
                },
            })
        }))
    }

    /// Whether this is another copy of a packet that is here or on its way to the page already.
    /// The page does not need it, but the server may need another acknowledgement.
    pub fn is_copy(&mut self, datagram: &[u8]) -> bool {
        let (Some(state), Some(packet)) = (&mut self.0, reliable(datagram)) else {
            return false;
        };
        state.move_on(packet);
        if !state.ours.has(packet) {
            return false;
        }
        if state.done.has(packet) {
            // Marked again when it is sent.
            state.done.set(packet, false);
            state.acks.push_back(packet);
        }
        true
    }

    /// Must be called for each datagram from the server that is no copy, before the WebSocket
    /// gets it, or the page's own acknowledgement might be here before we know that it is not
    /// needed.
    ///
    /// `joining` is false from the packet on with which the server puts the player into the game.
    pub fn pass_on(&mut self, datagram: &Bytes, joining: bool) -> Step {
        let (Some(state), Some(packet)) = (&mut self.0, reliable(datagram)) else {
            return Step::PassOn;
        };
        state.move_on(packet);
        if !joining || state.measured.len() < MEASURED {
            return Step::PassOn;
        }
        if state.held.len() >= HELD || state.held_bytes + datagram.len() > HELD_BYTES {
            return Step::Dropped;
        }
        state.ours.set(packet, true);
        state.held_bytes += datagram.len();
        state.held.push_back((packet, datagram.clone()));
        Step::Held
    }

    pub fn can_release(&self) -> bool {
        let Some(state) = &self.0 else { return false };
        !state.held.is_empty() && state.under_way.len() < state.window.size
    }

    /// The next packet that the WebSocket may have now; with `all`, however long that takes.
    pub fn release(&mut self, now: Instant, all: bool) -> Option<Bytes> {
        if !all && !self.can_release() {
            return None;
        }
        let state = self.0.as_mut()?;
        let (packet, datagram) = state.held.pop_front()?;
        state.held_bytes -= datagram.len();
        state.under_way.push_back((packet, now));
        state.fed.push(packet);
        Some(datagram)
    }

    /// Must be called when the WebSocket has taken all datagrams so far.
    pub fn taken(&mut self) {
        if let Some(state) = &mut self.0 {
            state.acks.extend(state.fed.drain(..));
        }
    }

    /// The next acknowledgement that the server may have now. `peer` is the player's id.
    pub fn next_ack(&mut self, peer: u16) -> Option<Ack> {
        let state = self.0.as_mut()?;
        let packet = state.acks.pop_front()?;
        state.done.set(packet, true);
        let (channel, number) = packet;
        let mut ack = [0; HEADER + 4];
        ack[..4].copy_from_slice(&PROTOCOL_ID);
        ack[4..6].copy_from_slice(&peer.to_be_bytes());
        ack[6] = channel as u8;
        ack[HEADER + 2..].copy_from_slice(&number.to_be_bytes());
        Some(ack)
    }

    /// Whether this datagram from the page acknowledges a packet of ours, so that the server must
    /// not get it: it takes a second acknowledgement for a sign of a congested line. Then there
    /// may be something to [`release`](Self::release).
    pub fn is_ours(&mut self, datagram: &[u8], now: Instant) -> bool {
        let (Some(state), Some(packet)) = (&mut self.0, acknowledged(datagram)) else {
            return false;
        };
        if state.ours.has(packet) {
            // TCP keeps the order, so the page also has everything before this packet, even if it
            // could not tell us so.
            if let Some(at) = state.under_way.iter().position(|(p, _)| *p == packet) {
                let full = !state.held.is_empty() || state.under_way.len() >= state.window.size;
                let sent = state.under_way[at].1;
                state.under_way.drain(..=at);
                state.window.arrived(at + 1, sent, now, full);
            }
            return true;
        }
        if state.measured.len() < MEASURED && !state.measured.contains(&packet) {
            state.measured.push(packet);
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PEER: u16 = 0x0203;

    fn datagram(peer: u16, channel: u8, packet: &[u8]) -> Bytes {
        let [high, low] = peer.to_be_bytes();
        [&PROTOCOL_ID[..], &[high, low, channel], packet]
            .concat()
            .into()
    }

    fn packet(channel: u8, number: u16) -> Bytes {
        let [high, low] = number.to_be_bytes();
        datagram(1, channel, &[3, high, low, 1, 0, 0x32])
    }

    fn ack(channel: u8, number: u16) -> Bytes {
        let [high, low] = number.to_be_bytes();
        datagram(PEER, channel, &[0, 0, high, low])
    }

    /// What the server gets now.
    fn acks(early: &mut Early) -> Vec<Vec<u8>> {
        std::iter::from_fn(|| early.next_ack(PEER).map(Vec::from)).collect()
    }

    /// One packet that goes to the page and is acknowledged by us, at once.
    fn pass(early: &mut Early, datagram: &Bytes, now: Instant) {
        assert!(!early.is_copy(datagram));
        assert_eq!(early.pass_on(datagram, true), Step::Held);
        assert_eq!(early.release(now, false).as_ref(), Some(datagram));
        assert_eq!(early.release(now, false), None);
        assert_eq!(early.next_ack(PEER), None);
        early.taken();
        let [3, high, low, ..] = datagram[HEADER..] else {
            unreachable!()
        };
        let number = u16::from_be_bytes([high, low]);
        assert_eq!(acks(early), [ack(datagram[6], number)]);
    }

    /// One that is left to the page.
    fn leave(early: &mut Early, datagram: &Bytes, joining: bool) {
        assert!(!early.is_copy(datagram));
        assert_eq!(early.pass_on(datagram, joining), Step::PassOn);
        early.taken();
        assert_eq!(early.next_ack(PEER), None);
    }

    /// The page has acknowledged enough packets for the server to know the round trip time.
    fn measured() -> Early {
        let mut early = Early::new(true);
        for number in 65500..65504 {
            leave(&mut early, &packet(0, number), true);
            assert!(!early.is_ours(&ack(0, number), Instant::now()));
        }
        early
    }

    fn state(early: &Early) -> &State {
        early.0.as_ref().unwrap()
    }

    #[test]
    fn the_page_is_measured_first() {
        let mut early = Early::new(true);
        let now = Instant::now();
        for number in 65500..65503 {
            // The same packet again says nothing new.
            for _ in 0..3 {
                leave(&mut early, &packet(0, number), true);
                assert!(!early.is_ours(&ack(0, number), now));
            }
        }
        leave(&mut early, &packet(1, 65500), true);
        assert!(!early.is_ours(&ack(1, 65500), now));
        pass(&mut early, &packet(1, 65501), now);
    }

    #[test]
    fn acknowledges_each_number_of_each_channel_once() {
        let mut early = measured();
        let now = Instant::now();
        for channel in 0..3 {
            // Past the end of the numbers, and all of them, more than once.
            for step in 0..150_000u32 {
                let number = 65504u16.wrapping_add(step as u16);
                pass(&mut early, &packet(channel, number), now);
                assert!(early.is_ours(&ack(channel, number), now));
            }
        }
        assert!(state(&early).under_way.is_empty());
    }

    #[test]
    fn channels_are_told_apart() {
        let mut early = measured();
        let now = Instant::now();
        pass(&mut early, &packet(1, 7), now);
        assert!(!early.is_ours(&ack(0, 7), now) && !early.is_ours(&ack(2, 7), now));
        assert!(early.is_ours(&ack(1, 7), now));
    }

    #[test]
    fn a_copy_is_not_sent_twice() {
        let mut early = measured();
        let now = Instant::now();
        assert_eq!(early.pass_on(&packet(1, 7), true), Step::Held);
        // Still here, so there is nothing to say yet.
        for _ in 0..3 {
            assert!(early.is_copy(&packet(1, 7)));
            assert_eq!(early.next_ack(PEER), None);
        }
        assert!(early.release(now, false).is_some());
        early.taken();
        assert_eq!(acks(&mut early), [ack(1, 7)]);
        // Our acknowledgement has got lost. That stays ours, also when the player has joined.
        for _ in 0..3 {
            assert!(early.is_copy(&packet(1, 7)));
            assert_eq!(acks(&mut early), [ack(1, 7)]);
        }
        assert_eq!(early.release(now, false), None);
        assert!(early.is_ours(&ack(1, 7), now) && early.is_ours(&ack(1, 7), now));
        assert!(state(&early).under_way.is_empty());
    }

    #[test]
    fn stops_when_the_player_joins() {
        let mut early = measured();
        let now = Instant::now();
        pass(&mut early, &packet(0, 1), now);
        leave(&mut early, &packet(0, 3), false);
        // Still on the way at that moment.
        assert!(early.is_ours(&ack(0, 1), now));
        assert!(!early.is_ours(&ack(0, 3), now));
        // The same numbers again, much later.
        for number in 4..=u16::MAX {
            leave(&mut early, &packet(0, number), false);
        }
        for number in 0..4 {
            leave(&mut early, &packet(0, number), false);
            assert!(!early.is_ours(&ack(0, number), now));
        }
    }

    /// A line that takes so long for a packet, and as long again before it gets there. Returns
    /// how long each packet was on its way, and how many could have been.
    fn line(early: &mut Early, per_packet: Duration, delay: Duration, count: u32) -> Vec<Duration> {
        let mut now = Instant::now();
        let mut free = now;
        let mut took = Vec::new();
        let mut arriving = VecDeque::new();
        let mut next = 0;
        while took.len() < count as usize {
            // The server always has more.
            while state(early).held.len() < 200 {
                assert_eq!(early.pass_on(&packet(1, next), true), Step::Held);
                next = next.wrapping_add(1);
            }
            while let Some(datagram) = early.release(now, false) {
                free = free.max(now) + per_packet;
                let number = u16::from_be_bytes([datagram[HEADER + 1], datagram[HEADER + 2]]);
                arriving.push_back((free + delay, number, now));
            }
            let (at, number, sent) = arriving.pop_front().unwrap();
            now = at;
            took.push(now - sent);
            assert!(early.is_ours(&ack(1, number), now));
        }
        took
    }

    #[test]
    fn a_slow_line_gets_no_long_queue() {
        for kilobytes in [20, 50, 200] {
            let mut early = measured();
            let per_packet = Duration::from_secs(1) / (kilobytes * 2);
            let took = line(&mut early, per_packet, Duration::from_millis(240), 5000);
            let most = took.iter().max().unwrap();
            assert!(*most < Duration::from_secs(2), "{kilobytes} KB/s: {most:?}");
            // It is used all the time.
            let size = state(&early).window.size as u32;
            assert!(per_packet * size > Duration::from_millis(240), "{size}");
        }
    }

    #[test]
    fn a_fast_line_is_used() {
        let mut early = measured();
        let per_packet = Duration::from_micros(50);
        line(&mut early, per_packet, Duration::from_millis(200), 20000);
        assert_eq!(state(&early).window.size, UNDER_WAY);
    }

    #[test]
    fn a_line_that_becomes_slow_is_noticed() {
        let mut early = measured();
        line(
            &mut early,
            Duration::from_micros(50),
            Duration::from_millis(100),
            20000,
        );
        let mut slower = State {
            window: Window {
                size: UNDER_WAY,
                round_trip: Duration::from_millis(100),
                reduced: None,
            },
            ..*Early::new(true).0.unwrap()
        };
        slower.measured = state(&early).measured.clone();
        let mut early = Early(Some(Box::new(slower)));
        let took = line(
            &mut early,
            Duration::from_millis(5),
            Duration::from_millis(100),
            20000,
        );
        assert!(*took.last().unwrap() < Duration::from_secs(1));
    }

    #[test]
    fn a_page_that_is_faster_changes_nothing() {
        let mut early = measured();
        let now = Instant::now();
        early.pass_on(&packet(1, 7), true);
        early.release(now, false).unwrap();
        assert!(early.is_ours(&ack(1, 7), now));
        assert_eq!(early.next_ack(PEER), None);
        early.taken();
        assert_eq!(acks(&mut early), [ack(1, 7)]);
    }

    /// The page drops acknowledgements if its own line is jammed.
    #[test]
    fn a_lost_acknowledgement_does_not_block_the_way() {
        let mut early = measured();
        let now = Instant::now();
        for number in 0..60000 {
            pass(&mut early, &packet(1, number), now);
            if number % 30 == 29 {
                assert!(early.is_ours(&ack(1, number), now));
                assert!(state(&early).under_way.is_empty());
                // Too late to say anything new.
                assert!(early.is_ours(&ack(1, number - 1), now));
            }
        }
    }

    #[test]
    fn holds_only_so_much() {
        let mut early = measured();
        for number in 0..60000 {
            let step = early.pass_on(&packet(1, number), true);
            let is_held = usize::from(number) < HELD;
            assert_eq!(step, if is_held { Step::Held } else { Step::Dropped });
            assert_eq!(early.is_copy(&packet(1, number)), is_held);
        }
        assert!(!early.is_ours(&ack(1, 59999), Instant::now()));
        // When the server ends the connection, the page gets all of it.
        let now = Instant::now();
        for number in 0..HELD {
            assert_eq!(early.release(now, true), Some(packet(1, number as u16)));
        }
        assert_eq!(early.release(now, true), None);
        assert_eq!(state(&early).held_bytes, 0);

        let mut early = measured();
        let mut large = packet(1, 0).to_vec();
        large.resize(1400, 0);
        let mut count = 0;
        while early.pass_on(&large.clone().into(), true) == Step::Held {
            count += 1;
            large[HEADER + 1..HEADER + 3].copy_from_slice(&u16::to_be_bytes(count));
        }
        assert_eq!(usize::from(count), HELD_BYTES / 1400);
    }

    #[test]
    fn leaves_everything_else_to_the_page() {
        let mut early = measured();
        let now = Instant::now();
        let good = packet(0, 9);
        for len in 0..HEADER + 5 {
            leave(&mut early, &good.slice(..len), true);
            assert!(!early.is_ours(&ack(0, 9)[..len.min(HEADER + 3)], now));
        }
        for bad in [
            packet(3, 9),
            packet(255, 9),
            datagram(0, 0, &[3, 0, 9, 1, 0, 0x32]),
            datagram(2, 0, &[3, 0, 9, 1, 0, 0x32]),
            // Not reliable, a reliable packet in another one, and a type that does not exist.
            datagram(1, 0, &[1, 0, 9, 1, 0, 0x32]),
            datagram(1, 0, &[3, 0, 9, 3, 0, 10, 1, 0]),
            datagram(1, 0, &[3, 0, 9, 4, 0, 0]),
        ] {
            leave(&mut early, &bad, true);
        }
        assert!(!early.is_ours(&ack(0, 9), now));
        assert!(!early.is_ours(&ack(3, 9), now) && !early.is_ours(&ack(255, 9), now));
        assert!(state(&early).under_way.is_empty());
    }

    #[test]
    fn can_be_turned_off() {
        let mut early = Early::new(false);
        for number in 0..100 {
            leave(&mut early, &packet(0, number), true);
            assert!(!early.is_ours(&ack(0, number), Instant::now()));
        }
        assert!(!early.can_release());
    }
}
