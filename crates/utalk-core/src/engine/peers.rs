//! Session membership and peer expiry. Only this module inserts or removes route keys.
use crate::{Addr, Engine, Event, Peer, REFRESH, nwt_directory};
use std::{
    collections::HashMap,
    ops::Index,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::time::Instant;

type Entry = (Peer, Instant);

#[derive(Default)]
pub(crate) struct Peers {
    entries: HashMap<Addr, Entry>,
}

impl Peers {
    pub(crate) fn get(&self, addr: &Addr) -> Option<&Entry> {
        self.entries.get(addr)
    }
    pub(crate) fn get_mut(&mut self, addr: &Addr) -> Option<&mut Entry> {
        self.entries.get_mut(addr)
    }
    pub(crate) fn contains_key(&self, addr: &Addr) -> bool {
        self.entries.contains_key(addr)
    }
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
    pub(crate) fn values(&self) -> std::collections::hash_map::Values<'_, Addr, Entry> {
        self.entries.values()
    }
    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut Entry> {
        self.entries.values_mut()
    }
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&Addr, &Entry)> {
        self.entries.iter()
    }
    pub(super) fn keys(&self) -> impl Iterator<Item = &Addr> {
        self.entries.keys()
    }

    pub(crate) fn observe(&mut self, peer: Peer, when: Instant) {
        self.entries.insert(peer.addr, (peer, when));
    }

    pub(crate) fn touch(&mut self, addr: Addr) {
        if let Some((_, last)) = self.entries.get_mut(&addr) {
            *last = Instant::now()
        }
    }

    fn replaced(&self, peer: &Peer) -> bool {
        self.entries.get(&peer.addr).is_some_and(|(old, _)| {
            // An IPMsg introduction can add files to an existing ENet chat.
            // Do not terminate pending native receipts on this same-device upgrade.
            let upgrade = old.discovery_only
                && old.native_chat
                && peer.native_chat
                && old.nwt_uid.is_some()
                && old.nwt_uid == peer.nwt_uid;
            (!upgrade && (old.user != peer.user || old.host != peer.host))
                || (old.nwt_uid.is_some() && peer.nwt_uid.is_some() && old.nwt_uid != peer.nwt_uid)
                || old.node != peer.node
                || old.fingerprint != peer.fingerprint
                || old.changed != peer.changed
        })
    }

    pub(super) fn expired(&self, now: Instant) -> Vec<Addr> {
        self.entries
            .iter()
            .filter_map(|(&addr, (peer, last))| {
                let expiry = if peer.discovery_only {
                    nwt_directory::TTL + Duration::from_secs(10)
                } else {
                    REFRESH * 3 + Duration::from_secs(10)
                };
                (now.duration_since(*last) > expiry).then_some(addr)
            })
            .collect()
    }
}

impl Index<&Addr> for Peers {
    type Output = Entry;
    fn index(&self, addr: &Addr) -> &Self::Output {
        &self.entries[addr]
    }
}

impl Engine {
    pub(crate) fn update(&mut self, peer: Peer) {
        if let Some(uid) = &peer.nwt_uid
            && let Some(addr) = self.peers.values().find_map(|(p, _)| {
                (p.addr != peer.addr
                    && p.nwt_uid.as_ref() == Some(uid)
                    && (p.discovery_only || !peer.discovery_only))
                    .then_some(p.addr)
            })
        {
            self.offline(addr);
        }
        if peer.fingerprint.is_some()
            && let Some(addr) = self.peers.values().find_map(|(p, _)| {
                (p.addr != peer.addr && p.fingerprint == peer.fingerprint).then_some(p.addr)
            })
        {
            self.offline(addr);
        }
        if self.peers.replaced(&peer) {
            self.offline(peer.addr);
            self.messaging.forget(peer.addr);
        }
        let changed = self.peers.get(&peer.addr).is_none_or(|(p, _)| p != &peer);
        self.peers.observe(peer.clone(), Instant::now());
        if changed {
            if peer.changed {
                (self.emit)(Event::Warning {
                    detail: format!("{} 的身份已变化，已暂停收发，请核对设备指纹。", peer.nick),
                });
            }
            (self.emit)(Event::Online { peer })
        }
    }
    pub(crate) fn offline(&mut self, addr: Addr) {
        self.classic_lost(Some(addr));
        self.stop_native_files(Some(addr));
        self.forget_group_peer(addr);
        self.peer_left(addr);
        if let Some((_, last)) = self.peers.entries.remove(&addr) {
            let last_seen = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .saturating_sub(last.elapsed())
                .as_millis() as i64;
            (self.emit)(Event::Offline { addr, last_seen })
        }
        self.messaging.receipts.offline(addr, &self.emit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_upgrade_is_continuous_but_a_device_swap_replaces_the_session() {
        let mut peers = Peers::default();
        let mut peer = Peer::nwt_device("127.0.0.1:2425".parse().unwrap());
        peer.nwt_uid = Some("a".repeat(32));
        peer.native_chat = true;
        peers.observe(peer.clone(), Instant::now());
        peer.discovery_only = false;
        peer.user = "login".into();
        assert!(!peers.replaced(&peer));
        peer.nwt_uid = Some("b".repeat(32));
        assert!(peers.replaced(&peer));
    }
}
