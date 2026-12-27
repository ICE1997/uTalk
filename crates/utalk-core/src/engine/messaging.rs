//! Packet numbers, acknowledgements and the bounded duplicate window.
use super::receipts::Receipts;
use crate::Addr;
use std::{collections::HashMap, time::Duration};
use tokio::time::Instant;

const MAX_SEEN: usize = 16_384;
pub(super) const DUPLICATE_TTL: Duration = Duration::from_secs(120);

#[derive(Default)]
pub(crate) struct Messaging {
    pub(crate) receipts: Receipts,
    seen: HashMap<(Addr, u64), Instant>,
    sequence: u32,
}

impl Messaging {
    pub(super) fn new(seed: u32) -> Self {
        Self {
            sequence: seed & 0x7fff_ffff,
            ..Default::default()
        }
    }

    pub(crate) fn next_packet_id(&mut self) -> u64 {
        self.sequence = (self.sequence % 0x7fff_ffff) + 1;
        u64::from(self.sequence)
    }

    // A duplicate still needs its ACK even when the window is full.
    pub(crate) fn is_new(&self, addr: Addr, id: u64) -> bool {
        !self.seen.contains_key(&(addr, id))
    }
    pub(crate) fn full(&self) -> bool {
        self.seen.len() >= MAX_SEEN
    }

    // Call only once the payload was admitted. A rejected offer can be retried.
    pub(crate) fn remember(&mut self, addr: Addr, id: u64) {
        self.seen.insert((addr, id), Instant::now());
    }
    pub(super) fn forget(&mut self, addr: Addr) {
        self.seen.retain(|(a, _), _| *a != addr);
    }
    pub(super) fn expire(&mut self, now: Instant) {
        self.seen
            .retain(|_, t| now.duration_since(*t) < DUPLICATE_TTL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequence_wraps_without_zero_and_duplicates_are_scoped_to_peer() {
        let mut state = Messaging::new(u32::MAX);
        let a = "127.0.0.1:1".parse().unwrap();
        let b = "127.0.0.1:2".parse().unwrap();
        assert_eq!(state.next_packet_id(), 1);
        state.remember(a, 1);
        assert!(!state.is_new(a, 1));
        assert!(state.is_new(b, 1));
        state.remember(b, 1);
        state.forget(a);
        assert!(state.is_new(a, 1));
        assert!(!state.is_new(b, 1));
        state.expire(Instant::now() + DUPLICATE_TTL);
        assert!(state.is_new(b, 1));
    }
}
