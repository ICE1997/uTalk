//! Admit a discovery datagram before mutating routing or presence state.
use super::{Observation, Role};
use crate::{Addr, Charset, Client, Engine, MAX_PEERS, Peer, Presence, REFRESH};
use std::time::Duration;
use tokio::time::Instant;
use utalk_protocol::nwt::{self as wire, Presence as Beacon};

struct Candidate {
    peer: Peer,
    beacon: wire::Announcement,
    companion: bool,
    companion_key: Option<String>,
}

impl Engine {
    /// A 内网通 in another network scans private ranges for type 6 answers.
    /// Answer from a private address only; the probe proves nothing else.
    async fn answer_scan(&mut self, from: Addr) {
        let ip = *from.ip();
        if self.security.policy.require_secure
            || !ip.is_private()
            || from.port() == 0
            || self.discovery.local_addresses().any(|a| a.ip() == &ip)
        {
            return;
        }
        if let Some(n) = &mut self.discovery.native {
            n.answer_scan(from).await;
        }
    }

    fn beacon_candidate(&self, from: Addr, data: &[u8]) -> Option<Candidate> {
        if self.security.policy.require_secure {
            return None;
        }
        let ip = *from.ip();
        let addr = Addr::new(ip, self.discovery.port);
        let (beacon, companion) = match wire::parse_for(data, self.socket.is_none()) {
            Some(beacon) => (beacon, false),
            None => {
                let beacon = wire::parse_group_peer(data)?;
                match self.discovery.recovery.role {
                    Role::GroupPeer => (beacon, true),
                    #[cfg(test)]
                    Role::ClassicFixture => (beacon, false),
                    _ => return None,
                }
            }
        };
        if from.port() != wire::PORT
            || self.discovery.local_addresses().any(|a| a.ip() == &ip)
            || ip.is_unspecified()
            || ip.is_multicast()
            || ip.is_broadcast()
            || ip.octets()[0] >= 224
            || ip.is_loopback() != self.cfg.bind.ip().is_loopback()
            || !self
                .discovery
                .native
                .as_ref()
                .is_some_and(|n| n.targeted(ip, &self.cfg.targets))
        {
            return None;
        }
        let mut peer = Peer::nwt_device(addr);
        peer.nwt_uid = Some(beacon.uid.clone());
        let companion_key = if companion {
            // Require an existing matching 2425 endpoint. Do not create,
            // replace, or refresh that endpoint from an unauthenticated UID.
            let (known, _) = self.peers.get(&addr)?;
            if known.companion_id() != Some(&beacon.uid)
                || self.security.policy.blocked(known)
                || self.security.policy.changed(known)
            {
                return None;
            }
            known.fingerprint.clone()
        } else {
            if self.security.policy.blocked(&peer) || self.security.policy.changed(&peer) {
                return None;
            }
            None
        };
        Some(Candidate {
            peer,
            beacon,
            companion,
            companion_key,
        })
    }

    pub(crate) async fn observe_nwt(&mut self, from: Addr, data: &[u8]) {
        if wire::probe(data) {
            self.answer_scan(from).await;
            return;
        }
        let Some(Candidate {
            peer,
            beacon,
            companion,
            companion_key,
        }) = self.beacon_candidate(from, data)
        else {
            return;
        };
        let addr = peer.addr;
        let ip = *addr.ip();
        let Some(n) = &mut self.discovery.native else {
            return;
        };
        let now = Instant::now();
        if n.device == beacon.uid.as_bytes()
            || n.seen.get(&ip).is_some_and(|last| {
                last.uid == beacon.uid
                    && last.companion_key == companion_key
                    && last.transport == (beacon.transport == wire::TRANSPORT)
                    && now.duration_since(last.when) < Duration::from_secs(3)
            })
        {
            return;
        }
        // A secondary interface announcing the same UID cannot displace a live chat.
        if self.peers.blocks_beacon(addr, &beacon.uid) {
            return;
        }
        if companion {
            // Don't let a recycled IP adopt a previous device's ENet session.
            if n.seen
                .get(&ip)
                .is_some_and(|old| old.companion_key != companion_key)
                && let Some(w) = &n.worker
                && w.forget(vec![ip]).is_err()
            {
                return;
            }
        } else if let Some((known, _)) = self.peers.get(&addr) {
            if known.client != Client::Nwt
                || known.changed
                || self.security.policy.blocked(known)
                || (!known.discovery_only
                    && known.nwt_uid.as_ref().is_some_and(|id| id != &beacon.uid))
            {
                return;
            }
        } else if self.peers.len() >= MAX_PEERS {
            return;
        }
        if !companion && let Some(previous) = self.peers.previous_native(addr, &beacon.uid, true) {
            n.seen.remove(previous.ip());
            if let Some(w) = &n.worker {
                let _ = w.forget(vec![*previous.ip()]);
            }
        }
        if n.seen.len() >= MAX_PEERS && !n.seen.contains_key(&ip) {
            n.seen.retain(|_, t| now.duration_since(t.when) < REFRESH);
            if n.seen.len() >= MAX_PEERS {
                return;
            }
        }
        n.seen.insert(
            ip,
            Observation {
                transport: beacon.transport == wire::TRANSPORT,
                uid: beacon.uid.clone(),
                companion_key,
                when: now,
                probed: None,
            },
        );
        n.directed.remove(&ip);
        if beacon.presence == Beacon::Entry {
            let _ = n.send(ip, Beacon::Answer).await;
        }
        if let Some(worker) = &n.worker {
            if beacon.transport == wire::TRANSPORT {
                worker.observe(ip, &beacon.uid, n.network(ip));
            } else {
                let _ = worker.forget(vec![ip]);
                self.disable_native_chat(Some(addr));
            }
        }
        if companion {
            return;
        }
        if let Some((known, last)) = self.peers.get_mut(&addr) {
            // A native heartbeat cannot refresh IPMsg reachability.
            if !known.discovery_only {
                return;
            }
            if known.nwt_uid == peer.nwt_uid {
                *last = now;
            } else {
                self.update(peer);
            }
        } else {
            self.update(peer);
        }
        // Only request a public IPMsg introduction from the actual sender.
        if self.socket.is_none() {
            return;
        }
        if let Ok((_, bytes)) = self.packet(&self.online(Presence::Entry), Charset::Gbk)
            && let Some(socket) = &self.socket
        {
            let _ = socket.send_to(&bytes, addr).await;
        }
    }
}
