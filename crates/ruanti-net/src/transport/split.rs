//! Joins split packets back into whole messages.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use super::wire::{Chunk, DatagramError};

/// Incomplete messages of one channel, by split sequence number.
#[derive(Default)]
pub(super) struct Reassembler {
    partial: HashMap<u16, Partial>,
}

struct Partial {
    count: u16,
    /// Reliable messages are certain to complete, so only the others may expire.
    reliable: bool,
    started: Duration,
    // Keyed instead of indexed: `count` comes from the network and must not size an allocation.
    chunks: BTreeMap<u16, Vec<u8>>,
}

impl Reassembler {
    /// Adds a chunk, and returns the message once its last chunk is there.
    pub fn insert(
        &mut self,
        now: Duration,
        chunk: &Chunk<'_>,
        reliable: bool,
    ) -> Result<Option<Vec<u8>>, DatagramError> {
        if chunk.index >= chunk.count {
            return Err(DatagramError::BadSplit);
        }
        let partial = self.partial.entry(chunk.seqnum).or_insert_with(|| Partial {
            count: chunk.count,
            reliable,
            started: now,
            chunks: BTreeMap::new(),
        });
        if partial.count != chunk.count {
            return Err(DatagramError::BadSplit);
        }
        partial
            .chunks
            .entry(chunk.index)
            .or_insert_with(|| chunk.data.to_vec());
        if partial.chunks.len() < usize::from(partial.count) {
            return Ok(None);
        }
        let message = self
            .partial
            .remove(&chunk.seqnum)
            .map(|done| done.chunks.into_values().collect::<Vec<_>>().concat());
        Ok(message.filter(|m| !m.is_empty()))
    }

    /// Drops unreliable messages that have been incomplete for longer than `timeout`.
    pub fn expire(&mut self, now: Duration, timeout: Duration) {
        self.partial
            .retain(|_, p| p.reliable || now.saturating_sub(p.started) < timeout);
    }

    #[cfg(test)]
    pub fn pending(&self) -> usize {
        self.partial.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: Duration = Duration::ZERO;

    fn chunk(seqnum: u16, count: u16, index: u16, data: &[u8]) -> Chunk<'_> {
        Chunk {
            seqnum,
            count,
            index,
            data,
        }
    }

    #[test]
    fn joins_out_of_order_and_duplicated_chunks() {
        let mut r = Reassembler::default();
        assert_eq!(r.insert(T0, &chunk(7, 3, 2, b"c"), false), Ok(None));
        assert_eq!(r.insert(T0, &chunk(7, 3, 0, b"a"), false), Ok(None));
        assert_eq!(r.insert(T0, &chunk(7, 3, 0, b"X"), false), Ok(None));
        assert_eq!(
            r.insert(T0, &chunk(8, 1, 0, b"z"), false),
            Ok(Some(b"z".to_vec()))
        );
        assert_eq!(
            r.insert(T0, &chunk(7, 3, 1, b"b"), false),
            Ok(Some(b"abc".to_vec()))
        );
        assert_eq!(r.pending(), 0);
    }

    #[test]
    fn refuses_chunks_that_contradict_the_message() {
        let mut r = Reassembler::default();
        assert_eq!(
            r.insert(T0, &chunk(1, 2, 2, b"a"), true),
            Err(DatagramError::BadSplit)
        );
        assert_eq!(
            r.insert(T0, &chunk(1, 0, 0, b"a"), true),
            Err(DatagramError::BadSplit)
        );
        assert_eq!(r.insert(T0, &chunk(1, 2, 0, b"a"), true), Ok(None));
        assert_eq!(
            r.insert(T0, &chunk(1, 3, 1, b"a"), true),
            Err(DatagramError::BadSplit)
        );
    }

    #[test]
    fn only_unreliable_messages_expire() {
        let mut r = Reassembler::default();
        let limit = Duration::from_secs(30);
        r.insert(T0, &chunk(1, 2, 0, b"a"), true).unwrap();
        r.insert(T0, &chunk(2, 2, 0, b"a"), false).unwrap();
        r.expire(limit - Duration::from_millis(1), limit);
        assert_eq!(r.pending(), 2);
        r.expire(limit, limit);
        assert_eq!(r.pending(), 1);
    }
}
