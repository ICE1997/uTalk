//! Optional parallel discovery channel. The UDP 2425 engine remains the only
//! owner of chat endpoints. A 9011 announcement cannot replace that identity.
mod beacons;
pub(crate) mod cues;
pub(crate) mod directory;
mod discovery;
pub(crate) mod folders;
mod lifecycle;
mod presence;
mod profile;
mod session;
mod shake;
pub(crate) mod streams;
pub(crate) mod text;

#[cfg(test)]
mod tests;

use crate::{Client, Peer, classic::directory::Worker, classic::text::RecentMessages};
pub(crate) use profile::AvatarSource;
use std::{
    collections::HashMap,
    net::Ipv4Addr,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};
use tokio::{
    net::{TcpListener, UdpSocket},
    time::Instant,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    Legacy,
    Standalone,
    GroupPeer,
    #[cfg(test)]
    ClassicFixture,
}
impl Role {
    pub(super) fn native_only(self) -> bool {
        match self {
            Self::Standalone => true,
            Self::Legacy | Self::GroupPeer => false,
            #[cfg(test)]
            Self::ClassicFixture => true,
        }
    }
}

pub(super) struct Recovery {
    pub enabled: Arc<AtomicBool>,
    pub active: Arc<AtomicBool>,
    pub next: Option<Instant>,
    attempts: u32,
    node: Option<String>,
    role: Role,
    /// The port warning shown, withdrawn once the ports are back.
    warned: Option<String>,
}
impl Recovery {
    pub fn new(node: Option<String>, role: Role) -> Self {
        Self {
            role,
            enabled: Default::default(),
            active: Default::default(),
            next: None,
            attempts: 0,
            node,
            warned: None,
        }
    }
    fn failed(&mut self) {
        let seconds = (5u64 << self.attempts.min(4)).min(60);
        self.next = Some(Instant::now() + Duration::from_secs(seconds));
        self.attempts = self.attempts.saturating_add(1);
    }
}

struct Observation {
    transport: bool,
    uid: String,
    // For dual-stack devices the announcement is valid only for this
    // specific IPMsg identity. It never establishes trust in that identity.
    companion_key: Option<String>,
    when: Instant,
    probed: Option<Instant>,
}
impl Observation {
    fn matches(&self, peer: &Peer) -> bool {
        match &self.companion_key {
            Some(key) => {
                peer.companion_id() == Some(&self.uid) && peer.fingerprint.as_ref() == Some(key)
            }
            None => peer.client == Client::Nwt && peer.nwt_uid.as_ref() == Some(&self.uid),
        }
    }
}

pub(super) struct Discovery {
    pub socket: UdpSocket,
    role: Role,
    device: [u8; 32],
    session: [u8; 16],
    worker: Option<Worker>,
    pub listener: Option<TcpListener>,

    networks: Vec<(Ipv4Addr, u8, Ipv4Addr)>,
    // Throttle replies and IPMsg introductions separately from online expiry.
    seen: HashMap<Ipv4Addr, Observation>,
    // Only explicit addresses that have yet to answer this discovery cycle.
    directed: HashMap<Ipv4Addr, (Instant, u8)>,
    // When each scanning address was last answered.
    scans: HashMap<Ipv4Addr, Instant>,
    pub recent: RecentMessages,
    pub offers: RecentMessages,
    pub(crate) cues: cues::Cues,
}
