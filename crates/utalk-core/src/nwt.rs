//! Optional parallel discovery channel. The UDP 2425 engine remains the only
//! owner of chat endpoints. A 9011 announcement cannot replace that identity.
use super::nwt_codec::Payload;
use super::nwt_directory::{NativeEvent, Settings, Worker};
use super::nwt_text::RecentText;
use super::*;
use tokio::sync::mpsc::error::TryRecvError;
use utalk_protocol::nwt::{self as wire, Presence as Beacon};
use uuid::Uuid;

struct Observation {
    uid: String,
    when: Instant,
}

pub(super) struct Discovery {
    pub socket: UdpSocket,
    device: [u8; 32],
    session: [u8; 16],
    worker: Option<Worker>,
    pub listener: Option<TcpListener>,
    pub active: Arc<AtomicBool>,
    networks: Vec<(Ipv4Addr, u8, Ipv4Addr)>,
    // Throttle replies and IPMsg introductions separately from online expiry.
    seen: HashMap<Ipv4Addr, Observation>,
    pub recent: RecentText,
    pub offers: RecentText,
}
impl Discovery {
    pub async fn bind(ip: Ipv4Addr, port: u16, node: Option<&str>) -> io::Result<Self> {
        let socket = UdpSocket::bind(Addr::new(ip, port)).await?;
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
            device,
            session,
            worker: None,
            listener: None,
            active: Arc::new(AtomicBool::new(false)),
            networks,
            seen: HashMap::new(),
            recent: RecentText::default(),
            offers: RecentText::default(),
        })
    }
    pub fn service(&self, ip: Ipv4Addr, uid: &str) -> Option<&Worker> {
        let seen = self.seen.get(&ip)?;
        if seen.uid == uid && seen.when.elapsed() <= Duration::from_secs(110) {
            self.worker.as_ref()
        } else {
            None
        }
    }

    pub async fn enable_profiles(&mut self, cfg: &Config, files: bool) -> io::Result<()> {
        let listener = if files {
            Some(TcpListener::bind(Addr::new(*cfg.bind.ip(), 0)).await?)
        } else {
            None
        };
        let port = listener
            .as_ref()
            .map(|l| l.local_addr())
            .transpose()?
            .map(|a| a.port())
            .unwrap_or(0);
        let mut worker = Worker::start(Settings {
            bind: *cfg.bind.ip(),
            device: self.device,
            instance: self.session,
            name: cfg.nick.clone(),
            department: cfg.department.clone(),
            port,
        })
        .await?;
        self.listener = listener;
        worker.active = self.active.clone();
        self.worker = Some(worker);
        self.active.store(true, Ordering::Relaxed);
        Ok(())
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
        let packet = wire::encode(kind, self.network(ip), &self.device, &self.session);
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
            nwt_uid: None,
            native_profile: false,
            native_chat: false,
            native_file_port: None,
            nwt_thread: false,
        }
    }
}

impl Engine {
    pub(super) async fn directory_policy(&mut self, secure: bool) {
        self.reset_directory();
        if let Some(n) = &mut self.native {
            if secure {
                n.worker = None;
                n.listener = None;
            } else if self.policy.require_secure
                && (self.cfg.bind.port() == PORT || cfg!(test))
                && let Err(err) = n
                    .enable_profiles(&self.cfg, self.pool.listener.is_some())
                    .await
            {
                (self.emit)(Event::Warning {
                    detail: format!("无法重新启用内网通原生服务。{err}"),
                });
            }
        }
    }

    pub(super) fn reset_directory(&mut self) {
        self.disable_native_chat(None);
        if let Some(n) = &mut self.native {
            n.seen.clear();
            if n.worker.as_ref().is_some_and(|w| !w.reset()) {
                n.worker = None;
                n.listener = None;
            }
        }
    }

    pub(super) fn merge_nwt(&self, peer: &mut Peer) {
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
                peer.native_chat = old.native_chat;
                peer.native_file_port = old.native_file_port;
                peer.nick.clone_from(&old.nick);
                if !old.group.is_empty() {
                    peer.group.clone_from(&old.group);
                }
            }
        }
    }

    pub(super) fn poll_directory(&mut self) {
        if let Some(n) = self.native.as_mut() {
            n.recent.expire(Instant::now());
            n.offers.expire(Instant::now());
        }
        for _ in 0..64 {
            let Some(n) = self.native.as_mut() else {
                return;
            };
            let Some(worker) = &mut n.worker else { return };
            match worker.next() {
                Ok(event) => self.native_event(event),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    n.worker = None;
                    n.listener = None;
                    self.disable_native_chat(None);
                    (self.emit)(Event::Warning {
                        detail: "内网通原生服务已退出，仍可使用设备发现和 IPMsg。".into(),
                    });
                    return;
                }
            }
        }
    }

    fn native_event(&mut self, event: NativeEvent) {
        let NativeEvent { ip, uid, payload } = event;
        let Ok(local) = self.socket.local_addr() else {
            return;
        };
        let addr = Addr::new(ip, local.port());
        let Some((peer, _)) = self.peers.get_mut(&addr) else {
            return;
        };
        if peer.client != Client::Nwt
            || peer.nwt_uid.as_ref() != Some(&uid)
            || peer.changed
            || self.policy.blocked(peer)
            || self.policy.changed(peer)
        {
            return;
        }
        // Losing the ENet connection only revokes its own capability. An IPMsg
        // chat may still be active at the same address.
        if matches!(payload, Payload::Lost | Payload::Quit) {
            if peer.discovery_only && matches!(payload, Payload::Quit) {
                self.offline(addr);
            } else {
                self.disable_native_chat(Some(addr));
            }
            return;
        }
        if self
            .native
            .as_ref()
            .and_then(|n| n.service(ip, &uid))
            .is_none()
        {
            return;
        }
        match payload {
            Payload::Profile {
                name,
                department,
                chat,
                port,
            } => {
                if name.trim().is_empty()
                    || name.chars().count() > 64
                    || name.chars().any(char::is_control)
                    || (!department.is_empty()
                        && (department.split('/').count() > 3
                            || department.chars().any(char::is_control)
                            || department
                                .split('/')
                                .any(|s| s.trim().is_empty() || s.chars().count() > 32)))
                {
                    return;
                }
                // A new endpoint invalidates any requests bound to the old one.
                let port =
                    port.filter(|_| self.native.as_ref().is_some_and(|n| n.listener.is_some()));
                let changed_port = peer.native_file_port.is_some() && peer.native_file_port != port;
                if !peer.native_profile
                    || peer.nick != name
                    || peer.group != department
                    || peer.native_chat != chat
                    || peer.native_file_port != port
                {
                    peer.nick = name;
                    peer.group = department;
                    peer.native_profile = true;
                    peer.native_chat = chat;
                    peer.native_file_port = port;
                    (self.emit)(Event::Online { peer: peer.clone() });
                }
                if changed_port {
                    self.stop_native_files(Some(addr))
                }
            }
            Payload::Message { message, text } if peer.native_chat => {
                self.receive_native(addr, &uid, message, text)
            }
            Payload::Ack { ack } if peer.native_chat => self.native_receipt(addr, ack, true),
            Payload::Failed { failed } => {
                self.native_receipt(addr, failed, false);
                self.native_operation(addr, failed, true, Stage::Failed)
            }
            Payload::Offer(offer) => self.invite_native(addr, uid, offer),
            Payload::Operation {
                task,
                from_receiver,
                op: op @ (1 | 3),
            } => self.native_operation(
                addr,
                task,
                from_receiver,
                if from_receiver && op == 3 {
                    Stage::Rejected
                } else {
                    Stage::Cancelled
                },
            ),
            _ => {}
        }
    }

    pub(super) async fn observe_nwt(&mut self, from: Addr, data: &[u8]) {
        let ip = *from.ip();
        let Ok(local) = self.socket.local_addr() else {
            return;
        };
        let addr = Addr::new(ip, local.port());
        let Some(beacon) = wire::parse(data) else {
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
                    let subnet = n.network(ip);
                    !subnet.is_broadcast() && self.cfg.targets.iter().any(|t| *t.ip() == subnet)
                }))
        {
            return;
        }
        let mut peer = Peer::nwt_device(addr);
        peer.nwt_uid = Some(beacon.uid.clone());
        if self.policy.blocked(&peer) || self.policy.changed(&peer) {
            return;
        }
        let Some(n) = &mut self.native else { return };
        let now = Instant::now();
        if n.device == beacon.uid.as_bytes()
            || n.seen.get(&ip).is_some_and(|last| {
                last.uid == beacon.uid && now.duration_since(last.when) < Duration::from_secs(3)
            })
        {
            return;
        }
        // A secondary interface announcing the same UID cannot displace a live chat.
        if self.peers.values().any(|(known, _)| {
            known.addr != addr && !known.discovery_only && known.nwt_uid == peer.nwt_uid
        }) {
            return;
        }
        if let Some((known, _)) = self.peers.get(&addr) {
            if known.client != Client::Nwt
                || known.changed
                || self.policy.blocked(known)
                || (!known.discovery_only
                    && known.nwt_uid.as_ref().is_some_and(|id| id != &beacon.uid))
            {
                return;
            }
        } else if self.peers.len() >= MAX_PEERS {
            return;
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
                uid: beacon.uid.clone(),
                when: now,
            },
        );
        if beacon.presence == Beacon::Entry {
            let _ = n.send(ip, Beacon::Answer).await;
        }
        if beacon.transport == wire::TRANSPORT
            && let Some(worker) = &n.worker
        {
            worker.observe(ip, &beacon.uid, n.network(ip));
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
        if let Ok((_, bytes)) = self.packet(&self.online(Presence::Entry), Charset::Gbk) {
            let _ = self.socket.send_to(&bytes, addr).await;
        }
    }
}
