//! Discovery state outlives individual native listeners and reconnect attempts.
use crate::{Addr, OwnCard, classic};
use std::collections::HashSet;

pub(crate) struct Discovery {
    pub(crate) card: OwnCard,
    pub(crate) recovery: classic::Recovery,
    pub(crate) native: Option<classic::Discovery>,
    pub(crate) port: u16,
    local: HashSet<Addr>,
}

impl Discovery {
    pub(crate) fn new(port: u16, local: HashSet<Addr>, recovery: classic::Recovery) -> Self {
        Self {
            port,
            local,
            recovery,
            card: OwnCard::default(),
            native: None,
        }
    }
    pub(crate) fn valid_sender(&self, addr: Addr) -> bool {
        !self.local.contains(&addr)
            && addr.port() != 0
            && !addr.ip().is_unspecified()
            && !addr.ip().is_multicast()
            && !addr.ip().is_broadcast()
    }
    pub(crate) fn local_addresses(&self) -> impl Iterator<Item = &Addr> {
        self.local.iter()
    }
}
