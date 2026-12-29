//! One of the three streams: ordering and resending of reliable packets, and splitting.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use super::split::Reassembler;
use super::window::Window;
use super::wire::{
    self, BASE_HEADER_SIZE, Chunk, MAX_DATAGRAM_SIZE, ORIGINAL_HEADER_SIZE, RELIABLE_HEADER_SIZE,
    SPLIT_HEADER_SIZE,
};

/// Both counters start close to the wraparound, so that it is exercised on every connection.
pub(super) const SEQNUM_INITIAL: u16 = 65500;

/// How far ahead of the next expected packet one may be and still be accepted.
const RECEIVE_WINDOW: u16 = 0x8000;
/// Each further resend of a packet waits longer by this factor.
const RESEND_BACKOFF: f32 = 1.5;

const MAX_UNRELIABLE_BODY: usize = MAX_DATAGRAM_SIZE - BASE_HEADER_SIZE;
const MAX_RELIABLE_BODY: usize = MAX_UNRELIABLE_BODY - RELIABLE_HEADER_SIZE;
/// The reference refuses to split into as many chunks as the receive window has room for.
const MAX_CHUNKS: usize = RECEIVE_WINDOW as usize - 1;

/// Whether a message can be sent at all, by either method.
pub(super) fn fits(len: usize) -> bool {
    len <= (MAX_RELIABLE_BODY - SPLIT_HEADER_SIZE) * MAX_CHUNKS
}

/// What a received reliable packet is, relative to those before it.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Received {
    /// The one that was waited for. Must be processed now.
    Next,
    /// Stored until the ones before it arrive.
    Early,
    /// Seen before.
    Old,
    /// Differs from a stored packet with the same number.
    Conflict,
}

pub(super) struct Channel {
    // Sequence numbers are kept unwrapped, so that they sort. Only the low 16 bits travel.
    next_incoming: u64,
    early: BTreeMap<u64, Vec<u8>>,
    pub splits: Reassembler,

    next_outgoing: u64,
    next_split: u16,
    queued: VecDeque<Outgoing>,
    in_flight: BTreeMap<u64, InFlight>,
    pub window: Window,
}

/// A reliable message waiting to be sent, cut into packets only as the window opens.
enum Outgoing {
    Whole(Vec<u8>),
    Split {
        data: Vec<u8>,
        seqnum: u16,
        count: u16,
        next: u16,
    },
}

struct InFlight {
    body: Vec<u8>,
    first_sent: Duration,
    last_sent: Duration,
    resends: u16,
}

pub(super) struct Acknowledged {
    pub last_sent: Duration,
    pub resent: bool,
}

impl InFlight {
    fn resend_at(&self, timeout: Duration) -> Duration {
        // Far more resends than fit into the peer timeout; keeps the power finite.
        let backoff = RESEND_BACKOFF.powi(self.resends.min(32).into());
        self.last_sent + timeout.mul_f32(backoff)
    }
}

impl Channel {
    pub fn new(now: Duration) -> Self {
        Self {
            next_incoming: SEQNUM_INITIAL.into(),
            early: BTreeMap::new(),
            splits: Reassembler::default(),
            next_outgoing: SEQNUM_INITIAL.into(),
            next_split: SEQNUM_INITIAL,
            queued: VecDeque::new(),
            in_flight: BTreeMap::new(),
            window: Window::new(now),
        }
    }

    // Receiving

    /// Sorts in a reliable packet. After [`Received::Next`], [`take_ready`](Self::take_ready)
    /// yields the stored packets that can now be processed.
    pub fn receive_reliable(&mut self, seqnum: u16, inner: &[u8]) -> Received {
        let ahead = seqnum.wrapping_sub(self.next_incoming as u16);
        match ahead {
            0 => {
                self.next_incoming += 1;
                Received::Next
            }
            1..RECEIVE_WINDOW => {
                let stored = self
                    .early
                    .entry(self.next_incoming + u64::from(ahead))
                    .or_insert_with(|| inner.to_vec());
                // The reference compares only sizes, and so tells apart less than it could.
                if stored.len() == inner.len() {
                    Received::Early
                } else {
                    Received::Conflict
                }
            }
            _ => Received::Old,
        }
    }

    pub fn take_ready(&mut self) -> Option<Vec<u8>> {
        let inner = self.early.remove(&self.next_incoming)?;
        self.next_incoming += 1;
        Some(inner)
    }

    /// Notes that a packet has arrived. Returns `None` if it was not waiting for an
    /// acknowledgement.
    pub fn acknowledge(&mut self, seqnum: u16) -> Option<Acknowledged> {
        let behind = (self.next_outgoing as u16).wrapping_sub(seqnum);
        let packet = self
            .next_outgoing
            .checked_sub(behind.into())
            .and_then(|key| self.in_flight.remove(&key));
        match packet {
            Some(packet) => {
                self.window
                    .on_delivered(BASE_HEADER_SIZE + packet.body.len());
                Some(Acknowledged {
                    last_sent: packet.last_sent,
                    resent: packet.resends > 0,
                })
            }
            None => {
                self.window.on_late_ack();
                None
            }
        }
    }

    // Sending

    fn take_split_seqnum(&mut self) -> u16 {
        let seqnum = self.next_split;
        self.next_split = seqnum.wrapping_add(1);
        seqnum
    }

    /// Queues a reliable message, which must not be larger than [`fits`] allows.
    pub fn send(&mut self, data: Vec<u8>) {
        let outgoing = if data.len() + ORIGINAL_HEADER_SIZE <= MAX_RELIABLE_BODY {
            Outgoing::Whole(wire::original(&data))
        } else {
            let count = data.len().div_ceil(MAX_RELIABLE_BODY - SPLIT_HEADER_SIZE) as u16;
            Outgoing::Split {
                data,
                seqnum: self.take_split_seqnum(),
                count,
                next: 0,
            }
        };
        self.queued.push_back(outgoing);
    }

    pub fn send_ping(&mut self) {
        self.queued.push_back(Outgoing::Whole(wire::PING.to_vec()));
    }

    pub fn has_queued(&self) -> bool {
        !self.queued.is_empty()
    }

    /// Cuts an unreliable message into packets.
    pub fn split_unreliable(&mut self, data: Vec<u8>) -> impl Iterator<Item = Vec<u8>> + use<> {
        let packets = if data.len() + ORIGINAL_HEADER_SIZE <= MAX_UNRELIABLE_BODY {
            vec![wire::original(&data)]
        } else {
            let seqnum = self.take_split_seqnum();
            let chunks = data.chunks(MAX_UNRELIABLE_BODY - SPLIT_HEADER_SIZE);
            let count = chunks.len() as u16;
            (0..count)
                .zip(chunks)
                .map(|(index, data)| {
                    wire::split(&Chunk {
                        seqnum,
                        count,
                        index,
                        data,
                    })
                })
                .collect()
        };
        packets.into_iter()
    }

    /// Next new packet, if there is one and the window has room for it.
    pub fn transmit_next(&mut self, now: Duration) -> Option<&[u8]> {
        if let Some((&oldest, _)) = self.in_flight.first_key_value()
            && (self.in_flight.len() >= self.window.size()
                || self.next_outgoing - oldest > self.window.size() as u64)
        {
            return None;
        }
        let inner = match self.queued.front_mut()? {
            Outgoing::Whole(packet) => std::mem::take(packet),
            Outgoing::Split {
                data,
                seqnum,
                count,
                next,
            } => {
                let size = MAX_RELIABLE_BODY - SPLIT_HEADER_SIZE;
                let index = *next;
                let start = usize::from(index) * size;
                let end = data.len().min(start + size);
                *next += 1;
                let chunk = Chunk {
                    seqnum: *seqnum,
                    count: *count,
                    index,
                    data: &data[start..end],
                };
                wire::split(&chunk)
            }
        };
        if !matches!(self.queued.front(), Some(Outgoing::Split { count, next, .. }) if next < count)
        {
            self.queued.pop_front();
        }
        let key = self.next_outgoing;
        self.next_outgoing += 1;
        let packet = InFlight {
            body: wire::reliable(key as u16, &inner),
            first_sent: now,
            last_sent: now,
            resends: 0,
        };
        Some(&self.in_flight.entry(key).or_insert(packet).body)
    }

    /// Packets whose acknowledgement is overdue, oldest first, up to `quota`.
    pub fn resend_due(
        &mut self,
        now: Duration,
        timeout: Duration,
        quota: &mut usize,
    ) -> impl Iterator<Item = &[u8]> {
        let window = &mut self.window;
        self.in_flight
            .values_mut()
            .filter(move |p| p.resend_at(timeout) <= now)
            .take(*quota)
            .map(move |packet| {
                *quota -= 1;
                window.on_resend();
                packet.last_sent = now;
                packet.resends += 1;
                &*packet.body
            })
    }

    pub fn next_resend(&self, timeout: Duration) -> Option<Duration> {
        self.in_flight.values().map(|p| p.resend_at(timeout)).min()
    }

    /// When the packet that has waited longest for its acknowledgement was first sent.
    pub fn oldest_unacknowledged(&self) -> Option<Duration> {
        self.in_flight.values().map(|p| p.first_sent).min()
    }
}
