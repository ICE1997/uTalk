//! Session membership and peer expiry. Only this module inserts or removes route keys.
use crate::{Addr, Engine, Event, Peer, REFRESH, classic::directory};
use std::{
    collections::HashMap,
    ops::Index,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::time::Instant;

type Entry = (Peer, Instant);

// A UID is self-reported and may appear on multiple interfaces. These
// candidate lists never confer trust. Callers check the current peer again.
#[derive(Default)]
struct Candidates(HashMap<String, Vec<Addr>>);

impl Candidates {
    fn replace(&mut self, addr: Addr, old: Option<&str>, new: Option<&str>) {
        if old == new {
            return;
        }
        if let Some(key) = old
            && let Some(addrs) = self.0.get_mut(key)
        {
            addrs.retain(|a| *a != addr);
            if addrs.is_empty() {
                self.0.remove(key);
            }
        }
        if let Some(key) = new {
            if let Some(addrs) = self.0.get_mut(key) {
                addrs.push(addr);
            } else {
                self.0.insert(key.to_owned(), vec![addr]);
            }
        }
    }

    fn others<'a>(
        &'a self,
        entries: &'a HashMap<Addr, Entry>,
        key: &str,
        addr: Addr,
    ) -> impl Iterator<Item = &'a Peer> {
        self.0
            .get(key)
            .into_iter()
            .flatten()
            .filter(move |&&candidate| candidate != addr)
            .filter_map(|candidate| entries.get(candidate).map(|(peer, _)| peer))
    }

    fn previous(
        &self,
        entries: &HashMap<Addr, Entry>,
        key: &str,
        addr: Addr,
        matches: impl Fn(&Peer) -> bool,
    ) -> Option<Addr> {
        let mut candidates = self.others(entries, key, addr).filter(|p| matches(p));
        let first = candidates.next()?.addr;
        if candidates.next().is_some() {
            // Preserve the original eviction order for ambiguous moves.
            return entries
                .values()
                .find_map(|(p, _)| (p.addr != addr && matches(p)).then_some(p.addr));
        }
        Some(first)
    }
}

#[derive(Default)]
struct Identities {
    native: Candidates,
    nodes: Candidates,
    fingerprints: Candidates,
}

impl Identities {
    fn replace(&mut self, addr: Addr, old: Option<&Peer>, new: Option<&Peer>) {
        self.native.replace(
            addr,
            old.and_then(|p| p.nwt_uid.as_deref()),
            new.and_then(|p| p.nwt_uid.as_deref()),
        );
        self.nodes.replace(
            addr,
            old.and_then(|p| p.node.as_deref()),
            new.and_then(|p| p.node.as_deref()),
        );
        self.fingerprints.replace(
            addr,
            old.and_then(|p| p.fingerprint.as_deref()),
            new.and_then(|p| p.fingerprint.as_deref()),
        );
    }
}

#[derive(Default)]
pub(crate) struct Peers {
    entries: HashMap<Addr, Entry>,
    identities: Identities,
}

impl Peers {
    pub(crate) fn get(&self, addr: &Addr) -> Option<&Entry> {
        self.entries.get(addr)
    }
    // Mutate liveness and capabilities in place. Address, UID, node or
    // fingerprint changes must go through observe to replace index entries.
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
        let old = self.entries.get(&peer.addr).map(|(p, _)| p);
        self.identities.replace(peer.addr, old, Some(&peer));
        self.entries.insert(peer.addr, (peer, when));
    }

    fn remove(&mut self, addr: Addr) -> Option<Entry> {
        let entry = self.entries.remove(&addr)?;
        self.identities.replace(addr, Some(&entry.0), None);
        Some(entry)
    }

    // A beacon may only supersede another discovery-only endpoint. An
    // actual IPMsg introduction follows the existing full endpoint rules.
    pub(crate) fn previous_native(
        &self,
        addr: Addr,
        uid: &str,
        discovery_only: bool,
    ) -> Option<Addr> {
        self.identities
            .native
            .previous(&self.entries, uid, addr, |p| {
                p.nwt_uid.as_deref() == Some(uid) && (p.discovery_only || !discovery_only)
            })
    }

    fn previous_fingerprint(&self, addr: Addr, fingerprint: &str) -> Option<Addr> {
        self.identities
            .fingerprints
            .previous(&self.entries, fingerprint, addr, |p| {
                p.fingerprint.as_deref() == Some(fingerprint)
            })
    }

    pub(crate) fn blocks_beacon(&self, addr: Addr, uid: &str) -> bool {
        self.identities
            .native
            .others(&self.entries, uid, addr)
            .any(|p| {
                p.nwt_uid.as_deref() == Some(uid)
                    && (!p.discovery_only || p.native_chat || p.native_file_port.is_some())
            })
            || self
                .identities
                .nodes
                .others(&self.entries, uid, addr)
                .any(|p| p.companion_id() == Some(uid))
    }

    pub(crate) fn touch(&mut self, addr: Addr) {
        if let Some((_, last)) = self.entries.get_mut(&addr) {
            *last = Instant::now()
        }
    }

    fn replaced(&self, peer: &Peer) -> bool {
        self.entries.get(&peer.addr).is_some_and(|(old, _)| {
            // An IPMsg introduction names the device found on 9011, before
            // or after its ENet chat is up. Replacing it would end pending
            // native receipts and flash the contact offline at every start.
            let upgrade =
                old.discovery_only && old.nwt_uid.is_some() && old.nwt_uid == peer.nwt_uid;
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
                    directory::TTL + Duration::from_secs(10)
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
            && let Some(addr) = self
                .peers
                .previous_native(peer.addr, uid, peer.discovery_only)
        {
            self.offline(addr);
        }
        if let Some(key) = &peer.fingerprint
            && let Some(addr) = self.peers.previous_fingerprint(peer.addr, key)
        {
            self.offline(addr);
        }
        if self.peers.replaced(&peer) {
            self.offline(peer.addr);
            self.messaging.forget(peer.addr);
        }
        if self.peers.get(&peer.addr).is_some_and(|(p, _)| p == &peer) {
            self.peers.touch(peer.addr);
            return;
        }
        self.peers.observe(peer.clone(), Instant::now());
        if peer.changed {
            (self.emit)(Event::Warning {
                detail: format!("{} 的身份已变化，已暂停收发，请核对设备指纹。", peer.nick),
            });
        }
        (self.emit)(Event::Online { peer })
    }
    pub(crate) fn offline(&mut self, addr: Addr) {
        self.classic_lost(Some(addr));
        self.stop_native_files(Some(addr));
        self.forget_group_peer(addr);
        self.peer_left(addr);
        if let Some((_, last)) = self.peers.remove(addr) {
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
        // Before the ENet handshake, as at start, and after it.
        for chat in [false, true] {
            let mut peers = Peers::default();
            let mut peer = Peer::nwt_device("127.0.0.1:2425".parse().unwrap());
            peer.nwt_uid = Some("a".repeat(32));
            peer.native_chat = chat;
            peers.observe(peer.clone(), Instant::now());
            peer.discovery_only = false;
            peer.user = "login".into();
            peer.host = "pc".into();
            assert!(!peers.replaced(&peer), "chat {chat}");
            peer.nwt_uid = Some("b".repeat(32));
            assert!(peers.replaced(&peer), "chat {chat}");
        }
    }

    fn endpoint(n: u16) -> Addr {
        Addr::new(std::net::Ipv4Addr::from(0x0a00_0001 + u32::from(n)), 2425)
    }

    fn native(n: u16) -> Peer {
        let mut peer = Peer::nwt_device(endpoint(n));
        peer.nwt_uid = Some(format!("{n:032x}"));
        peer
    }

    fn companion(n: u16) -> Peer {
        let mut peer = native(n);
        peer.client = crate::Client::IpMsg;
        peer.discovery_only = false;
        peer.fingerprint = Some(format!("{n:064x}"));
        peer.node = peer.nwt_uid.take();
        peer
    }

    #[test]
    fn discovery_does_not_displace_an_active_endpoint_with_the_same_uid() {
        let mut peers = Peers::default();
        let discovery = native(1);
        let uid = discovery.nwt_uid.as_deref().unwrap();
        let mut active = discovery.clone();
        active.addr = endpoint(2);
        active.discovery_only = false;
        peers.observe(active.clone(), Instant::now());
        assert_eq!(peers.previous_native(discovery.addr, uid, true), None);
        peers.observe(discovery.clone(), Instant::now());
        assert_eq!(
            peers.previous_native(active.addr, uid, false),
            Some(discovery.addr)
        );
        let other = endpoint(3);
        assert_eq!(
            peers.previous_native(other, uid, true),
            Some(discovery.addr)
        );
        assert!(peers.blocks_beacon(other, uid));
        peers.remove(active.addr);
        assert!(!peers.blocks_beacon(other, uid));
        peers.get_mut(&discovery.addr).unwrap().0.native_file_port = Some(2425);
        assert!(peers.blocks_beacon(other, uid));
        assert!(!peers.blocks_beacon(discovery.addr, uid));
    }

    #[test]
    fn replacement_and_rejoin_revoke_old_keys_and_recheck_companion_identity() {
        let mut peers = Peers::default();
        let mut peer = companion(1);
        let uid = peer.node.clone().unwrap();
        let key = peer.fingerprint.clone().unwrap();
        let other = endpoint(2);
        peers.observe(native(1), Instant::now());
        peers.observe(peer.clone(), Instant::now());
        peers.observe(peer.clone(), Instant::now());
        assert!(peers.identities.native.0.is_empty());
        assert_eq!(peers.identities.nodes.0[&uid], [peer.addr]);
        assert_eq!(peers.previous_native(other, &uid, false), None);
        assert_eq!(peers.previous_fingerprint(other, &key), Some(peer.addr));
        assert_eq!(peers.previous_fingerprint(peer.addr, &key), None);
        assert!(peers.blocks_beacon(other, &uid));
        peer.changed = true;
        peers.observe(peer.clone(), Instant::now());
        assert!(!peers.blocks_beacon(other, &uid));
        peer.changed = false;
        peer.fingerprint = None;
        peers.observe(peer.clone(), Instant::now());
        assert!(!peers.blocks_beacon(other, &uid));
        assert_eq!(peers.previous_fingerprint(other, &key), None);

        let mut rotated = companion(3);
        rotated.addr = peer.addr;
        peers.observe(rotated.clone(), Instant::now());
        assert!(!peers.blocks_beacon(other, &uid));
        assert!(!peers.identities.nodes.0.contains_key(&uid));
        peers.remove(peer.addr);
        assert!(peers.remove(peer.addr).is_none());
        assert!(peers.identities.nodes.0.is_empty());
        assert!(peers.identities.fingerprints.0.is_empty());
        peers.observe(companion(1), Instant::now());
        assert!(peers.blocks_beacon(other, &uid));
        assert_eq!(peers.previous_fingerprint(other, &key), Some(peer.addr));
    }

    struct Probe {
        addr: Addr,
        uid: String,
        fingerprint: String,
        discovery_only: bool,
    }

    type Lookup = (bool, Option<Addr>, Option<Addr>);

    fn scan(peers: &Peers, q: &Probe) -> Lookup {
        let blocked = peers.values().any(|(p, _)| {
            p.addr != q.addr
                && (!p.discovery_only || p.native_chat || p.native_file_port.is_some())
                && (p.nwt_uid.as_deref() == Some(&q.uid) || p.companion_id() == Some(&q.uid))
        });
        let native = peers.values().find_map(|(p, _)| {
            (p.addr != q.addr
                && p.nwt_uid.as_deref() == Some(&q.uid)
                && (p.discovery_only || !q.discovery_only))
                .then_some(p.addr)
        });
        let fingerprint = peers.values().find_map(|(p, _)| {
            (p.addr != q.addr && p.fingerprint.as_deref() == Some(&q.fingerprint)).then_some(p.addr)
        });
        (blocked, native, fingerprint)
    }

    fn indexed(peers: &Peers, q: &Probe) -> Lookup {
        (
            peers.blocks_beacon(q.addr, &q.uid),
            peers.previous_native(q.addr, &q.uid, q.discovery_only),
            peers.previous_fingerprint(q.addr, &q.fingerprint),
        )
    }

    fn fixture(count: u16) -> (Peers, Vec<Probe>) {
        let mut peers = Peers::default();
        let mut probes = Vec::new();
        for i in 0..count {
            let mut p = if i % 4 < 2 { native(i) } else { companion(i) };
            p.native_chat = i % 4 == 1;
            p.changed = i % 4 == 3;
            peers.observe(p, Instant::now());
            probes.push(Probe {
                addr: if i % 3 == 0 {
                    endpoint(i)
                } else {
                    endpoint(count)
                },
                uid: format!("{i:032x}"),
                fingerprint: format!("{i:064x}"),
                discovery_only: i % 5 != 0,
            });
        }
        (peers, probes)
    }

    #[test]
    fn indexed_matches_scans_even_for_ambiguous_moves() {
        let (mut peers, probes) = fixture(32);
        for (n, mut peer) in [native(1), companion(2)].into_iter().enumerate() {
            peer.addr = endpoint(100 + n as u16);
            peers.observe(peer, Instant::now());
        }
        for probe in probes {
            assert_eq!(indexed(&peers, &probe), scan(&peers, &probe));
        }
    }

    #[test]
    #[ignore = "run with --ignored --nocapture to compare lookup times"]
    fn peer_identity_lookups_2048_benchmark() {
        let (peers, probes) = fixture(2048);
        let measure = |lookup: fn(&Peers, &Probe) -> Lookup| {
            let start = std::time::Instant::now();
            let results = probes.iter().map(|q| lookup(&peers, q)).collect::<Vec<_>>();
            (start.elapsed(), results)
        };
        let (before, expected) = measure(scan);
        let (after, actual) = measure(indexed);
        assert_eq!(actual, expected);
        println!(
            "peer_lookup peers={} probes={} before_us={} after_us={}",
            peers.len(),
            probes.len(),
            before.as_micros(),
            after.as_micros()
        );
    }
}
