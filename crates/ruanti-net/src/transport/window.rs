//! Limit on how many reliable packets may be unacknowledged at once.

use std::time::Duration;

const START: usize = 64;
const MIN: usize = 32;
const MAX: usize = 2048;

const ADJUST_INTERVAL: Duration = Duration::from_secs(1);
const TRAFFIC_INTERVAL: Duration = Duration::from_secs(10);

/// Grows while the window is well used and packets arrive, shrinks when most are lost.
///
/// The reference computes the ratio of lost to delivered packets with integer division, so of
/// its four thresholds only "nothing lost to speak of" and "at least as many lost as delivered"
/// can ever apply. That is what servers have been tuned against, and it keeps the window open on
/// links with moderate loss, so it is kept.
pub(super) struct Window {
    size: usize,
    next_adjust: Duration,
    next_traffic_reset: Duration,
    lost: u32,
    late_acks: u32,
    delivered: u32,
    delivered_bytes: usize,
}

impl Window {
    pub fn new(now: Duration) -> Self {
        Self {
            size: START,
            next_adjust: now + ADJUST_INTERVAL,
            next_traffic_reset: now + TRAFFIC_INTERVAL,
            lost: 0,
            late_acks: 0,
            delivered: 0,
            delivered_bytes: 0,
        }
    }

    pub fn size(&self) -> usize {
        self.size
    }

    pub fn on_delivered(&mut self, bytes: usize) {
        self.delivered += 1;
        self.delivered_bytes += bytes;
    }

    pub fn on_resend(&mut self) {
        self.lost += 1;
    }

    /// An acknowledgement came for a packet that is no longer waiting for one, which means it
    /// was resent too early or duplicated on the way. Counts as congestion like a loss.
    pub fn on_late_ack(&mut self) {
        self.late_acks += 1;
    }

    pub fn update(&mut self, now: Duration) {
        if now > self.next_adjust {
            self.next_adjust = now + ADJUST_INTERVAL;
            self.adjust();
        }
        if now > self.next_traffic_reset {
            self.next_traffic_reset = now + TRAFFIC_INTERVAL;
            self.delivered_bytes = 0;
        }
    }

    fn adjust(&mut self) {
        let well_used = self.delivered_bytes > self.size * 512 / 2;
        // A second without any delivery does not shrink the window: the reference caps losses by
        // deliveries first, which leaves no losses to react to.
        let congested = self.delivered > 0 && self.lost + self.late_acks >= self.delivered;
        let size = match (congested, well_used) {
            (true, _) => self.size.saturating_sub(100),
            (false, true) => self.size + 100,
            (false, false) => self.size,
        };
        self.size = size.clamp(MIN, MAX);
        self.lost = 0;
        self.late_acks = 0;
        self.delivered = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(tenths: u64) -> Duration {
        Duration::from_millis(tenths * 100)
    }

    #[test]
    fn grows_only_when_used() {
        let mut w = Window::new(at(0));
        w.on_delivered(64 * 256);
        w.update(at(11));
        assert_eq!(w.size(), 64, "exactly half the window is not enough");
        w.on_delivered(1);
        w.update(at(22));
        assert_eq!(w.size(), 164);
    }

    #[test]
    fn shrinks_when_losses_reach_deliveries() {
        let mut w = Window::new(at(0));
        w.size = 500;
        w.on_delivered(100);
        w.on_delivered(100);
        w.on_resend();
        w.update(at(11));
        assert_eq!(w.size(), 500, "half lost rounds down to nothing lost");
        w.on_delivered(100);
        w.on_late_ack();
        w.update(at(22));
        assert_eq!(w.size(), 400);
        w.size = 40;
        w.on_delivered(100);
        w.on_resend();
        w.update(at(33));
        assert_eq!(w.size(), MIN);
    }

    #[test]
    fn stays_within_the_reference_limit() {
        let mut w = Window::new(at(0));
        for i in 1..60 {
            w.on_delivered(10_000_000);
            w.update(at(11 * i));
        }
        assert_eq!(w.size(), MAX);
    }
}
