//! Optional parallel discovery channel. The UDP 2425 engine remains the only
//! owner of chat endpoints. A 9011 announcement cannot replace that identity.
use super::*;
use utalk_protocol::nwt::{self as wire, Presence as Beacon};
use uuid::Uuid;

pub(super) struct Discovery {
    pub socket: UdpSocket,
    device: [u8; 32],
    session: Uuid,
    networks: Vec<(Ipv4Addr, u8, Ipv4Addr)>,
    // Throttle replies and IPMsg introductions separately from online expiry.
    seen: HashMap<Ipv4Addr, Instant>,
}
impl Discovery {
    pub async fn bind(ip: Ipv4Addr, port: u16) -> io::Result<Self> {
        let socket = UdpSocket::bind(Addr::new(ip, port)).await?;
        socket.set_broadcast(true)?;
        let networks = network::interfaces()?
            .iter()
            .filter(|i| ip.is_unspecified() || ip == i.ip)
            .filter_map(|i| Some((i.ip, i.prefix, i.broadcast()?)))
            .collect();
        let mut device = [0; 32];
        Uuid::new_v4().simple().encode_lower(&mut device);
        Ok(Self {
            socket,
            device,
            session: Uuid::new_v4(),
            networks,
            seen: HashMap::new(),
        })
    }
    fn network(&self, ip: Ipv4Addr) -> Ipv4Addr {
        self.networks
            .iter()
            .filter(|(local, prefix, _)| {
                ((u32::from(ip) ^ u32::from(*local)) >> (32 - prefix)) == 0
            })
            .max_by_key(|(_, p, _)| p)
            .map(|(_, _, b)| *b)
            .unwrap_or(Ipv4Addr::BROADCAST)
    }
    async fn send(&self, ip: Ipv4Addr, kind: Beacon) -> io::Result<()> {
        let packet = wire::encode(
            kind,
            self.network(ip),
            &self.device,
            self.session.as_bytes(),
        );
        self.socket
            .send_to(&packet, Addr::new(ip, wire::PORT))
            .await?;
        Ok(())
    }
    pub async fn announce(&self, targets: &[Addr]) -> io::Result<()> {
        let mut first = None;
        for target in targets {
            if let Err(e) = self.send(*target.ip(), Beacon::Entry).await {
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
impl Peer {
    pub fn nwt_device(addr: Addr) -> Self {
        Self {
            addr,
            nick: addr.ip().to_string(),
            user: String::new(),
            host: String::new(),
            group: String::new(),
            client: Client::Nwt,
            charset: Charset::Gbk,
            clipboard: false,
            replies: false,
            node: None,
            fingerprint: None,
            changed: false,
            discovery_only: true,
        }
    }
}

impl Engine {
    pub(super) async fn observe_nwt(&mut self, from: Addr, data: &[u8]) {
        let ip = *from.ip();
        let Ok(local) = self.socket.local_addr() else {
            return;
        };
        let addr = Addr::new(ip, local.port());
        let Some(kind) = wire::parse(data) else {
            return;
        };
        if from.port() != wire::PORT
            || self.local.iter().any(|a| a.ip() == &ip)
            || ip.is_unspecified()
            || ip.is_multicast()
            || ip.is_broadcast()
            || ip.octets()[0] >= 224
            || ip.is_loopback() != self.cfg.bind.ip().is_loopback()
            || self.cfg.targets.is_empty()
            || !(self.cfg.targets.iter().any(|t| t.ip() == &ip)
                || self.native.as_ref().is_some_and(|n| {
                    self.cfg
                        .targets
                        .iter()
                        .any(|t| t.ip().is_broadcast() || *t.ip() == n.network(ip))
                }))
        {
            return;
        }
        let peer = Peer::nwt_device(addr);
        if self.policy.blocked(&peer) || self.policy.changed(&peer) {
            return;
        }
        let Some(n) = &mut self.native else { return };
        let now = Instant::now();
        if n.seen
            .get(&ip)
            .is_some_and(|last| now.duration_since(*last) < Duration::from_secs(3))
        {
            return;
        }
        if n.seen.len() >= MAX_PEERS {
            n.seen.retain(|_, t| now.duration_since(*t) < REFRESH);
            if n.seen.len() >= MAX_PEERS {
                return;
            }
        }
        n.seen.insert(ip, now);
        if kind == Beacon::Entry {
            let _ = n.send(ip, Beacon::Answer).await;
        }
        if let Some((known, last)) = self.peers.get_mut(&addr) {
            // Never let a native-only heartbeat keep an IPMsg conversation alive.
            if known.discovery_only {
                *last = now
            } else {
                return;
            }
        } else {
            if self.peers.len() >= MAX_PEERS {
                return;
            }
            self.update(peer);
        }
        // Only request a public IPMsg introduction from the actual sender.
        if let Ok((_, bytes)) = self.packet(&self.online(Presence::Entry), Charset::Gbk) {
            let _ = self.socket.send_to(&bytes, addr).await;
        }
    }
}
