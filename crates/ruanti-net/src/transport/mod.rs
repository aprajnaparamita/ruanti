//! Luanti's reliable transport over UDP, client side, without any I/O.
//!
//! The caller moves datagrams and tells the time; see [`Connection`]. Data travels in three
//! channels. Each keeps the order of its reliable packets, and there is no order between
//! channels or between reliable and unreliable packets.

mod channel;
mod split;
mod window;
mod wire;

use std::collections::VecDeque;
use std::time::Duration;

use channel::{Channel, Received};
use wire::Packet;

pub use wire::{
    CHANNEL_COUNT, DatagramError, MAX_DATAGRAM_SIZE, PEER_ID_SERVER, PEER_ID_UNASSIGNED,
    PROTOCOL_ID,
};

/// Silence from the server, or one packet left unacknowledged, for this long ends the connection.
pub const PEER_TIMEOUT: Duration = Duration::from_secs(30);

const PING_INTERVAL: Duration = Duration::from_secs(5);
const RESEND_TIMEOUT_START: Duration = Duration::from_millis(500);
const RESEND_TIMEOUT_MIN: Duration = Duration::from_millis(100);
const RESEND_TIMEOUT_MAX: Duration = Duration::from_secs(2);

/// Most datagrams produced by one call to [`Connection::poll`], not counting acknowledgements.
const MAX_DATAGRAMS_PER_POLL: usize = 1024;

/// The goodbye is never acknowledged. If it is lost, the server keeps the player online until its
/// own timeout and refuses to let them rejoin. The reference sends it once; servers ignore
/// further copies.
const GOODBYES: usize = 3;

/// How late a poll may be before the delay is blamed on the caller and not on the network.
const POLL_SLACK: Duration = Duration::from_millis(100);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The server gave this client its peer id. Purely informative.
    PeerIdAssigned(u16),
    /// A whole message, starting with its command number.
    Message(Vec<u8>),
    /// Always the last event of a connection.
    Closed(CloseReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    /// [`Connection::disconnect`] was called.
    Local,
    /// The server said goodbye.
    Remote,
    TimedOut,
    /// The server sent two different packets under one sequence number.
    Corrupted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SendError {
    #[error("the connection is closed")]
    Closed,
    #[error("channel {0} does not exist")]
    BadChannel(u8),
    #[error("empty messages cannot be sent")]
    Empty,
    #[error("message of {0} bytes is too large")]
    TooLarge(usize),
}

/// What the caller has to do after [`Connection::poll`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    pub events: Vec<Event>,
    /// To be sent to the server in this order, each as one UDP datagram.
    pub datagrams: Vec<Vec<u8>>,
    /// When to poll again if nothing arrives and nothing is sent before then. `None` once the
    /// connection is closed.
    pub next_deadline: Option<Duration>,
}

/// Measurements for status displays.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    /// Smoothed round trip time, once there has been an acknowledgement.
    pub rtt: Option<Duration>,
    pub resend_timeout: Duration,
    pub bytes_sent: u64,
    pub bytes_received: u64,
    pub datagrams_sent: u64,
    pub datagrams_received: u64,
    /// Reliable packets sent again because no acknowledgement came in time.
    pub resends: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Open,
    /// The next poll sends the goodbye.
    Closing(CloseReason),
    Closed,
}

/// The client's end of a connection to one server.
///
/// `now` is the time since any fixed moment and must not run backwards. Pass every datagram that
/// has arrived to [`receive_datagram`](Self::receive_datagram), then call [`poll`](Self::poll)
/// and act on its [`Output`]. Poll again after receiving or sending, or when the deadline has
/// come, whichever is first.
///
/// A caller that is suspended, such as a browser tab in the background, does not make the
/// connection time out: time beyond the announced deadline is not counted.
pub struct Connection {
    state: State,
    clock: Clock,
    peer_id: u16,
    channels: [Channel; CHANNEL_COUNT],
    acks: Vec<(usize, u16)>,
    unreliable: VecDeque<(usize, Vec<u8>)>,
    events: VecDeque<Event>,
    last_heard: Duration,
    last_ping: Duration,
    rtt: Option<Duration>,
    resend_timeout: Duration,
    stats: Stats,
}

impl Connection {
    /// Starts connecting. The first poll yields the datagram that makes the server answer.
    pub fn new(now: Duration) -> Self {
        let clock = Clock::new(now);
        let start = clock.time;
        let mut channels = [(); CHANNEL_COUNT].map(|()| Channel::new(start));
        // The reference opens with an empty packet of command 0. Its only purpose is to reach
        // the server with an unassigned peer id.
        channels[0].send(vec![0, 0]);
        Self {
            state: State::Open,
            clock,
            peer_id: PEER_ID_UNASSIGNED,
            channels,
            acks: Vec::new(),
            unreliable: VecDeque::new(),
            events: VecDeque::new(),
            last_heard: start,
            last_ping: start,
            rtt: None,
            resend_timeout: RESEND_TIMEOUT_START,
            stats: Stats::default(),
        }
    }

    /// The id the server knows this client by, once assigned.
    pub fn peer_id(&self) -> Option<u16> {
        (self.peer_id != PEER_ID_UNASSIGNED).then_some(self.peer_id)
    }

    /// True once the connection has ended and there is nothing left to transmit.
    pub fn is_closed(&self) -> bool {
        self.state == State::Closed
    }

    pub fn stats(&self) -> Stats {
        Stats {
            rtt: self.rtt,
            resend_timeout: self.resend_timeout,
            ..self.stats
        }
    }

    /// Queues a message. It leaves with the next [`poll`](Self::poll).
    pub fn send(
        &mut self,
        now: Duration,
        channel: u8,
        reliable: bool,
        message: Vec<u8>,
    ) -> Result<(), SendError> {
        self.clock.advance(now);
        if self.state != State::Open {
            return Err(SendError::Closed);
        }
        let index = usize::from(channel);
        let target = self
            .channels
            .get_mut(index)
            .ok_or(SendError::BadChannel(channel))?;
        if message.is_empty() {
            return Err(SendError::Empty);
        }
        if !channel::fits(message.len()) {
            return Err(SendError::TooLarge(message.len()));
        }
        if reliable {
            target.send(message);
        } else {
            let packets = target.split_unreliable(message);
            self.unreliable.extend(packets.map(|p| (index, p)));
        }
        Ok(())
    }

    /// Ends the connection. The next poll sends what the window still allows, then the goodbye.
    pub fn disconnect(&mut self, now: Duration) {
        self.clock.advance(now);
        if self.state == State::Open {
            self.state = State::Closing(CloseReason::Local);
        }
    }

    /// Takes in one datagram. An error means it was ignored, which is normal on the internet
    /// and needs no reaction.
    pub fn receive_datagram(&mut self, now: Duration, bytes: &[u8]) -> Result<(), DatagramError> {
        self.clock.advance(now);
        if self.state != State::Open {
            return Ok(());
        }
        let datagram = wire::parse_datagram(bytes)?;
        if datagram.sender != PEER_ID_SERVER {
            return Err(DatagramError::NotFromServer(datagram.sender));
        }
        self.last_heard = self.clock.time;
        self.stats.bytes_received += bytes.len() as u64;
        self.stats.datagrams_received += 1;

        let index = datagram.channel;
        match wire::parse_packet(datagram.body)? {
            Packet::Reliable { seqnum, inner } => {
                match self.channels[index].receive_reliable(seqnum, inner) {
                    Received::Next => {
                        self.acks.push((index, seqnum));
                        // The packet counts as received even if its content turns out to be bad.
                        // Later ones must not be held back by it.
                        let result = self.process(index, inner, true);
                        while let Some(inner) = self.channels[index].take_ready() {
                            if let Err(error) = self.process(index, &inner, true) {
                                log::debug!("ignoring buffered packet: {error}");
                            }
                        }
                        return result;
                    }
                    Received::Early | Received::Old => self.acks.push((index, seqnum)),
                    Received::Conflict => self.state = State::Closing(CloseReason::Corrupted),
                }
                Ok(())
            }
            _ => self.process(index, datagram.body, false),
        }
    }

    /// Handles a packet that is not itself reliable. `reliable` tells whether it came in one.
    fn process(&mut self, index: usize, body: &[u8], reliable: bool) -> Result<(), DatagramError> {
        if self.state != State::Open {
            return Ok(());
        }
        let now = self.clock.time;
        match wire::parse_packet(body)? {
            Packet::Original(data) => self.events.push_back(Event::Message(data.to_vec())),
            Packet::Split(chunk) => {
                let whole = self.channels[index].splits.insert(now, &chunk, reliable)?;
                self.events.extend(whole.map(Event::Message));
            }
            Packet::Ack(seqnum) => {
                if let Some(packet) = self.channels[index].acknowledge(seqnum) {
                    self.update_rtt(now.saturating_sub(packet.last_sent), packet.resent);
                } else {
                    // Most likely the second copy of a packet that was resent too early. Be more
                    // patient until an unambiguous acknowledgement gives a new estimate.
                    self.resend_timeout = self.resend_timeout.mul_f32(1.1).min(RESEND_TIMEOUT_MAX);
                }
            }
            Packet::SetPeerId(id) => {
                if self.peer_id == PEER_ID_UNASSIGNED && id != PEER_ID_UNASSIGNED {
                    self.peer_id = id;
                    self.events.push_back(Event::PeerIdAssigned(id));
                }
            }
            // Having arrived is all a ping is for.
            Packet::Ping => {}
            Packet::Disconnect => self.close(CloseReason::Remote),
            Packet::Reliable { .. } => return Err(DatagramError::NestedReliable),
        }
        Ok(())
    }

    /// The reference means to average the round trip time, but integer division makes it keep
    /// its second sample for good. Averaging for real changes nothing the server can see except
    /// that resends adapt when the link does.
    ///
    /// It does need care that the reference gets away without. The acknowledgement of a resent
    /// packet may belong to any of its copies. Counting from the first copy, as the reference
    /// does, inflates the average under loss, which delays resends, which inflates it further.
    /// Counting from the last copy never gives too much, so it is safe to learn from if it shows
    /// that the link has become slower than thought.
    fn update_rtt(&mut self, sample: Duration, resent: bool) {
        let rtt = match self.rtt {
            Some(rtt) if resent && sample <= rtt => return,
            Some(rtt) => (rtt * 7 + sample) / 8,
            None => sample,
        };
        self.rtt = Some(rtt);
        self.resend_timeout = (rtt * 2).clamp(RESEND_TIMEOUT_MIN, RESEND_TIMEOUT_MAX);
    }

    fn close(&mut self, reason: CloseReason) {
        self.state = State::Closed;
        self.events.push_back(Event::Closed(reason));
        self.acks.clear();
        self.unreliable.clear();
    }

    /// Time on the connection's own clock, which stands still while the caller is suspended.
    pub(crate) fn elapsed(&self) -> Duration {
        self.clock.time
    }

    /// Moves the clock and returns the time on it.
    pub(crate) fn advance(&mut self, now: Duration) -> Duration {
        self.clock.advance(now);
        self.clock.time
    }

    /// Next event that is already waiting, for callers that must react before polling.
    pub(crate) fn next_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    /// Runs the timers and collects everything that has to happen now.
    pub fn poll(&mut self, now: Duration) -> Output {
        self.clock.advance(now);
        let mut datagrams = Vec::new();
        let mut next_deadline = None;
        if self.state == State::Open && self.has_timed_out() {
            self.close(CloseReason::TimedOut);
        }
        if self.state != State::Closed {
            let exhausted = self.transmit(&mut datagrams);
            if let State::Closing(reason) = self.state {
                let goodbye = wire::datagram(self.peer_id, 0, &wire::DISCONNECT);
                datagrams.extend(std::iter::repeat_n(goodbye, GOODBYES));
                self.close(reason);
            } else {
                let deadline = if exhausted {
                    self.clock.time
                } else {
                    self.deadline()
                };
                next_deadline = Some(self.clock.announce(deadline));
            }
        }
        self.stats.datagrams_sent += datagrams.len() as u64;
        self.stats.bytes_sent += datagrams.iter().map(|d| d.len() as u64).sum::<u64>();
        Output {
            events: self.events.drain(..).collect(),
            datagrams,
            next_deadline,
        }
    }

    fn has_timed_out(&self) -> bool {
        self.clock.time >= self.timeout_at()
    }

    fn timeout_at(&self) -> Duration {
        let oldest = self
            .channels
            .iter()
            .filter_map(Channel::oldest_unacknowledged)
            .min();
        oldest.map_or(self.last_heard, |t| t.min(self.last_heard)) + PEER_TIMEOUT
    }

    fn deadline(&self) -> Duration {
        self.channels
            .iter()
            .filter_map(|c| c.next_resend(self.resend_timeout))
            .chain([self.timeout_at(), self.last_ping + PING_INTERVAL])
            .fold(Duration::MAX, Duration::min)
    }

    /// Appends all datagrams that are due. Returns true if the limit per poll cut it short.
    fn transmit(&mut self, out: &mut Vec<Vec<u8>>) -> bool {
        let now = self.clock.time;
        let peer_id = self.peer_id;
        let mut quota = MAX_DATAGRAMS_PER_POLL;

        // Acknowledgements are exempt from the limit: holding them back causes resends.
        for (index, seqnum) in self.acks.drain(..) {
            out.push(wire::datagram(peer_id, index, &wire::ack(seqnum)));
        }

        for (index, channel) in self.channels.iter_mut().enumerate() {
            channel.splits.expire(now, PEER_TIMEOUT);
            let before = quota;
            for body in channel.resend_due(now, self.resend_timeout, &mut quota) {
                out.push(wire::datagram(peer_id, index, body));
            }
            self.stats.resends += (before - quota) as u64;
            channel.window.update(now);
        }

        if now >= self.last_ping + PING_INTERVAL {
            self.last_ping = now;
            // Data that is waiting for its turn will provoke an acknowledgement just as well.
            if !self.channels[0].has_queued() {
                self.channels[0].send_ping();
            }
        }

        for (index, channel) in self.channels.iter_mut().enumerate() {
            while quota > 0
                && let Some(body) = channel.transmit_next(now)
            {
                quota -= 1;
                out.push(wire::datagram(peer_id, index, body));
            }
        }
        while quota > 0
            && let Some((index, body)) = self.unreliable.pop_front()
        {
            quota -= 1;
            out.push(wire::datagram(peer_id, index, &body));
        }
        quota == 0
    }
}

/// The caller's time with its own hang-ups cut out.
struct Clock {
    time: Duration,
    last_now: Duration,
    /// Latest `now` up to which waiting was agreed.
    trusted_until: Duration,
}

impl Clock {
    fn new(now: Duration) -> Self {
        Self {
            time: Duration::ZERO,
            last_now: now,
            trusted_until: now + POLL_SLACK,
        }
    }

    fn advance(&mut self, now: Duration) {
        let now = now.max(self.last_now);
        self.time += now.min(self.trusted_until).saturating_sub(self.last_now);
        self.last_now = now;
    }

    /// Converts a deadline to the caller's time and trusts the caller to wait that long.
    fn announce(&mut self, deadline: Duration) -> Duration {
        let deadline = self.last_now + deadline.saturating_sub(self.time);
        self.trusted_until = deadline + POLL_SLACK;
        deadline
    }
}
