//! Discovery state outlives individual native listeners and reconnect attempts.
use crate::{Addr, OwnCard, network::Subnet, nwt};
use std::collections::HashSet;

pub(crate) struct Discovery {
    pub(crate) card: OwnCard,
    pub(crate) recovery: nwt::Recovery,
    pub(crate) native: Option<nwt::Discovery>,
    pub(crate) port: u16,
    local: HashSet<Addr>,
    // Set when the IPMsg socket listens on 0.0.0.0 for one selected adapter.
    pub(crate) subnet: Option<Subnet>,
}

impl Discovery {
    pub(crate) fn new(port: u16, local: HashSet<Addr>, recovery: nwt::Recovery) -> Self {
        Self {
            port,
            local,
            recovery,
            card: OwnCard::default(),
            native: None,
            subnet: None,
        }
    }
    pub(crate) fn valid_sender(&self, addr: Addr) -> bool {
        !self.local.contains(&addr)
            && addr.port() != 0
            && !addr.ip().is_unspecified()
            && !addr.ip().is_multicast()
            && !addr.ip().is_broadcast()
    }
    /// Keep a shared listener on the selected adapter: its subnet and explicit targets.
    pub(crate) fn admits(&self, addr: Addr, targets: &[Addr]) -> bool {
        self.subnet.is_none_or(|s| s.admits(*addr.ip(), targets))
    }
    pub(crate) fn local_addresses(&self) -> impl Iterator<Item = &Addr> {
        self.local.iter()
    }
}
