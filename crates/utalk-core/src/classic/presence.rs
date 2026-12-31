//! Engine transitions for probes, network changes and loss of a contact.
//! Native and IPMsg reachability have separate lifetimes.
use super::Role;
use crate::{Addr, Client, Engine, Event, Peer, Signal, Stage, classic::directory::TTL};
use tokio::time::Instant;
use utalk_protocol::nwt::Presence as Beacon;

impl Engine {
    pub(crate) async fn announce_native(&mut self) {
        if !self.security.policy.require_secure
            && let Some(n) = &mut self.discovery.native
            && n.announce(&self.cfg.targets).await.is_err()
        {
            self.diagnostics.record(Signal::AnnouncementFailed)
        }
    }

    // 9011 is normally announced before the IPMsg introduction. Once the
    // endpoint exists, ask for a fresh beacon instead of caching unbound IDs.
    pub(crate) async fn probe_group_peer(&mut self, addr: Addr) {
        let Some(n) = self.discovery.native.as_ref() else {
            return;
        };
        let Some((peer, _)) = self.peers.get(&addr) else {
            return;
        };
        if n.role == Role::GroupPeer
            && n.worker.is_some()
            && !self.security.policy.require_secure
            && !self.security.policy.blocked(peer)
            && !self.security.policy.changed(peer)
            && peer.companion_id().is_some()
            && !peer.native_info.groups
            && n.targeted(*addr.ip(), &self.cfg.targets)
        {
            let _ = n.send(*addr.ip(), Beacon::Entry).await;
        }
    }

    pub(crate) fn forget_group_peer(&mut self, addr: Addr) {
        let Some(n) = self.discovery.native.as_mut() else {
            return;
        };
        if n.seen
            .get(addr.ip())
            .is_some_and(|s| s.companion_key.is_some())
        {
            n.seen.remove(addr.ip());
            if let Some(worker) = &n.worker {
                let _ = worker.forget(vec![*addr.ip()]);
            }
        }
    }

    pub(crate) async fn check_native_presence(&mut self, now: Instant) {
        if self.security.policy.require_secure {
            return;
        }
        let Some(n) = &mut self.discovery.native else {
            return;
        };
        let mut probes = n.due(now, &self.cfg.targets);
        probes.extend(n.retry_directed(now, &self.cfg.targets, 32 - probes.len()));
        for ip in probes {
            let addr = Addr::new(ip, self.discovery.port);
            let candidate;
            let peer = match self.peers.get(&addr) {
                Some((p, _)) => p,
                None if !n.seen.contains_key(&ip) => {
                    candidate = Peer::nwt_device(addr);
                    &candidate
                }
                None => continue,
            };
            if peer.changed
                || self.security.policy.blocked(peer)
                || self.security.policy.changed(peer)
                || n.seen.get(&ip).is_some_and(|s| !s.matches(peer))
            {
                continue;
            }
            self.diagnostics.record(Signal::PresenceProbe);
            if n.send(ip, Beacon::Entry).await.is_err() {
                self.diagnostics.record(Signal::AnnouncementFailed);
            }
        }
    }

    pub(crate) fn replace_targets(&mut self, targets: Vec<Addr>) {
        self.cfg.targets = targets;
        let Some(n) = &mut self.discovery.native else {
            return;
        };
        let removed: Vec<_> = n
            .seen
            .keys()
            .copied()
            .filter(|ip| !n.targeted(*ip, &self.cfg.targets))
            .collect();
        if removed.is_empty() {
            return;
        }
        for ip in &removed {
            n.seen.remove(ip);
        }
        // A subnet can contain more contacts than the worker's queue slots.
        // Revoke them as one command before publishing any new department.
        if let Some(w) = &n.worker
            && w.forget(removed.clone()).is_err()
        {
            n.disable_profiles();
            self.disable_native_chat(None);
            self.discovery.recovery.failed();
            self.diagnostics.record(Signal::SessionUnavailable);
        }
        for ip in removed {
            let addr = Addr::new(ip, self.discovery.port);
            if self.peers.get(&addr).is_some_and(|(p, _)| p.discovery_only) {
                self.offline(addr)
            } else {
                self.disable_native_chat(Some(addr))
            }
        }
    }

    // Never let a stale IPMsg endpoint outlive its own lease. A live native
    // connection to the same device can continue using its own capabilities.
    pub(crate) fn legacy_departure(&mut self, addr: Addr) {
        let Some((p, _)) = self.peers.get(&addr) else {
            return;
        };
        let seen = self
            .discovery
            .native
            .as_ref()
            .and_then(|n| n.seen.get(addr.ip()));
        let Some(seen) = seen.filter(|s| {
            s.transport
                && s.when.elapsed() < TTL
                && p.nwt_uid.as_ref() == Some(&s.uid)
                && !p.discovery_only
                && p.native_profile
                && (p.native_chat || p.native_file_port.is_some())
                && p.fingerprint.is_none()
                && !p.changed
        }) else {
            self.offline(addr);
            return;
        };
        let mut peer = p.clone();
        let last = seen.when;
        peer.discovery_only = true;
        peer.clipboard = false;
        peer.replies = false;
        peer.folders = false;
        peer.resume = false;
        peer.reverse = false;
        peer.room_folders = false;
        peer.user.clear();
        peer.host.clear();
        self.terminate_legacy(|t| t.addr == addr, Stage::Cancelled);
        self.messaging.receipts.disable_ipmsg(addr, &self.emit);
        self.peers.observe(peer.clone(), last);
        self.diagnostics.record(Signal::NativeOnly);
        (self.emit)(Event::Online { peer });
    }

    pub(crate) fn merge_nwt(&self, peer: &mut Peer) {
        if let Some(node) = peer.companion_id()
            && let Some((old, _)) = self.peers.get(&peer.addr)
            && old.companion_id() == Some(node)
            && old.fingerprint == peer.fingerprint
            && old.user == peer.user
            && old.host == peer.host
            && !self.security.policy.changed(peer)
            && self.discovery.native.as_ref().is_some_and(|n| {
                n.seen.get(peer.addr.ip()).is_some_and(|s| s.matches(peer))
                    && n.service(*peer.addr.ip(), node).is_some()
            })
        {
            peer.native_info.groups = old.native_info.groups;
            peer.native_info.group_port = old.native_info.group_port;
            peer.native_info.group_folder_port = old.native_info.group_folder_port;
        }
        if peer.client != Client::Nwt {
            return;
        }
        if let Some((old, _)) = self.peers.get(&peer.addr)
            && old.client == Client::Nwt
            && !old.changed
        {
            if peer.nwt_uid.is_none()
                && !old.discovery_only
                && old.user == peer.user
                && old.host == peer.host
            {
                peer.nwt_uid.clone_from(&old.nwt_uid);
            }
            if old.native_profile && old.nwt_uid.is_some() && old.nwt_uid == peer.nwt_uid {
                peer.native_profile = true;
                peer.native_info.clone_from(&old.native_info);
                peer.native_chat = old.native_chat;
                peer.native_file_port = old.native_file_port;
                peer.nick.clone_from(&old.nick);
                peer.group.clone_from(&old.group);
            }
        }
    }
}
