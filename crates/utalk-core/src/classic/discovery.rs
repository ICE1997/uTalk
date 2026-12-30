//! UDP announcements, target selection and bounded probe scheduling.
//! A sent probe never renews a remote device's lease.
use super::{Discovery, Role};
use crate::{
    Addr, REFRESH,
    classic::directory::{TTL, Worker},
    classic::text::RecentMessages,
    net_errors::transient,
    network,
};
use std::{collections::HashMap, io, net::Ipv4Addr, time::Duration};
use tokio::{net::UdpSocket, time::Instant};
use utalk_protocol::nwt::{self as wire, Presence as Beacon};
use uuid::Uuid;

impl Discovery {
    pub async fn bind(ip: Ipv4Addr, port: u16, node: Option<&str>, role: Role) -> io::Result<Self> {
        // Beacons are admitted only from targeted subnets (`targeted`), so a
        // shared listener stays on the selected adapter.
        let (listen, _) = network::listen(ip);
        let socket = UdpSocket::bind(Addr::new(listen, port)).await?;
        socket.set_broadcast(true)?;
        let networks = network::interfaces()?
            .iter()
            .filter(|i| ip.is_unspecified() || ip == i.ip)
            .filter_map(|i| Some((i.ip, i.prefix, i.broadcast()?)))
            .collect();
        let mut device = [0; 32];
        if let Some(id) = node.and_then(|s| wire::device_id(s.as_bytes())) {
            device.copy_from_slice(id.as_bytes());
        } else {
            Uuid::new_v4().simple().encode_lower(&mut device);
        }
        let mut session = [0; 16];
        session.copy_from_slice(&Uuid::new_v4().simple().to_string().as_bytes()[..16]);
        Ok(Self {
            socket,
            role,
            device,
            session,
            worker: None,
            listener: None,

            networks,
            seen: HashMap::new(),
            directed: HashMap::new(),
            scans: HashMap::new(),
            recent: RecentMessages::default(),
            offers: RecentMessages::default(),
            cues: Default::default(),
        })
    }
    pub fn service(&self, ip: Ipv4Addr, uid: &str) -> Option<&Worker> {
        let seen = self.seen.get(&ip)?;
        if seen.transport && seen.uid == uid && seen.when.elapsed() <= TTL {
            self.worker.as_ref()
        } else {
            None
        }
    }

    // A lost periodic announcement must not kill a quiet chat. A probe is
    // never proof of life. Only an actual beacon or session event renews it.
    pub(super) fn due(&mut self, now: Instant, targets: &[Addr]) -> Vec<Ipv4Addr> {
        self.seen.retain(|_, s| now.duration_since(s.when) < TTL);
        let pending: Vec<_> = self
            .seen
            .iter()
            .filter_map(|(&ip, s)| {
                let age = now.duration_since(s.when);
                (s.transport
                    && age >= REFRESH + Duration::from_secs(5)
                    && s.probed
                        .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(10))
                    && self.targeted(ip, targets))
                .then_some(ip)
            })
            .take(32)
            .collect();
        for ip in &pending {
            if let Some(s) = self.seen.get_mut(ip) {
                s.probed = Some(now);
            }
        }
        pending
    }
    pub(super) fn targeted(&self, ip: Ipv4Addr, targets: &[Addr]) -> bool {
        let subnet = self.network(ip);
        targets
            .iter()
            .any(|t| *t.ip() == ip || (!subnet.is_broadcast() && *t.ip() == subnet))
    }
    // The interface can be up before its route (especially after VPN resume).
    // Retry at 3, 9 and 21 seconds. Never derive new targets from a beacon,
    // repeat subnet broadcasts or extend presence on a successful send.
    pub(super) fn schedule_directed(&mut self, targets: &[Addr], now: Instant) {
        self.directed.clear();
        for ip in targets.iter().map(|a| *a.ip()) {
            if ip.is_broadcast()
                || self
                    .networks
                    .iter()
                    .any(|(local, _, broadcast)| ip == *local || ip == *broadcast)
                || self
                    .seen
                    .get(&ip)
                    .is_some_and(|s| now.duration_since(s.when) < TTL)
            {
                continue;
            }
            self.directed.insert(ip, (now + Duration::from_secs(3), 0));
            if self.directed.len() == 32 {
                break;
            }
        }
    }
    pub(super) fn retry_directed(
        &mut self,
        now: Instant,
        targets: &[Addr],
        limit: usize,
    ) -> Vec<Ipv4Addr> {
        let mut due = Vec::new();
        self.directed.retain(|&ip, (at, attempt)| {
            if self.seen.contains_key(&ip) || !targets.iter().any(|t| t.ip() == &ip) {
                return false;
            }
            if *at <= now && due.len() < limit {
                due.push(ip);
                if *attempt == 2 {
                    return false;
                }
                *at = now + Duration::from_secs(6 << *attempt);
                *attempt += 1;
            }
            true
        });
        due
    }
    pub(super) fn network(&self, ip: Ipv4Addr) -> Ipv4Addr {
        self.networks
            .iter()
            .filter(|(local, prefix, _)| {
                ((u32::from(ip) ^ u32::from(*local)) >> (32 - prefix)) == 0
            })
            .max_by_key(|(_, p, _)| p)
            .map(|(_, _, b)| *b)
            .unwrap_or(Ipv4Addr::BROADCAST)
    }
    pub(super) async fn send(&self, ip: Ipv4Addr, kind: Beacon) -> io::Result<()> {
        self.socket
            .send_to(&self.packet(ip, kind), Addr::new(ip, wire::PORT))
            .await?;
        Ok(())
    }
    /// Answer a type 5 scan probe at its temporary port, once a second per
    /// address. The answer is no larger than the probe.
    pub(super) async fn answer_scan(&mut self, from: Addr) {
        let now = Instant::now();
        if self
            .scans
            .get(from.ip())
            .is_some_and(|at| now.duration_since(*at) < Duration::from_secs(1))
        {
            return;
        }
        if self.scans.len() >= 256 {
            self.scans
                .retain(|_, at| now.duration_since(*at) < Duration::from_secs(1));
        }
        self.scans.insert(*from.ip(), now);
        let _ = self
            .socket
            .send_to(&self.packet(*from.ip(), Beacon::Found), from)
            .await;
    }
    fn packet(&self, ip: Ipv4Addr, kind: Beacon) -> [u8; wire::SIZE] {
        let mut packet = wire::encode(kind, self.network(ip), &self.device, &self.session);
        match self.role {
            Role::Standalone => wire::mark_standalone(&mut packet),
            Role::GroupPeer if self.worker.is_some() => wire::mark_group_peer(&mut packet),
            #[cfg(test)]
            Role::ClassicFixture => packet[280..].fill(0),
            _ => {}
        }
        packet
    }
    pub async fn announce(&mut self, targets: &[Addr]) -> io::Result<()> {
        self.schedule_directed(targets, Instant::now());
        let mut first = None;
        for target in targets {
            // An unreachable target only misses this round; it is retried.
            if let Err(e) = self.send(*target.ip(), Beacon::Entry).await
                && !transient(&e)
            {
                first.get_or_insert(e);
            }
        }
        if let Some(err) = first {
            Err(err)
        } else {
            Ok(())
        }
    }
}
