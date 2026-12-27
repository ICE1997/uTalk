//! Optional parallel discovery channel. The UDP 2425 engine remains the only
//! owner of chat endpoints. A 9011 announcement cannot replace that identity.
use super::nwt_codec::Payload;
use super::nwt_directory::{NativeEvent, Settings, TTL, Worker};
use super::nwt_text::RecentMessages;
use super::*;
use tokio::sync::mpsc::error::TryRecvError;
use utalk_protocol::nwt::{self as wire, Presence as Beacon};
use uuid::Uuid;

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
    pub recent: RecentMessages,
    pub offers: RecentMessages,
}
impl Discovery {
    pub async fn bind(ip: Ipv4Addr, port: u16, node: Option<&str>, role: Role) -> io::Result<Self> {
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
            role,
            device,
            session,
            worker: None,
            listener: None,

            networks,
            seen: HashMap::new(),
            directed: HashMap::new(),
            recent: RecentMessages::default(),
            offers: RecentMessages::default(),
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

    async fn enable_profiles(
        &mut self,
        cfg: &Config,
        files: bool,
        active: Arc<AtomicBool>,
        diagnostics: diagnostics::History,
        card: &OwnCard,
    ) -> io::Result<()> {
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
            diagnostics,
            bind: *cfg.bind.ip(),
            device: self.device,
            instance: self.session,
            name: cfg.nick.clone(),
            department: cfg.department.clone(),
            port,
        })
        .await?;
        worker
            .profile(card.clone(), cfg.department.clone())
            .map_err(io::Error::other)?;
        self.listener = listener;
        worker.active = active.clone();
        for (&ip, seen) in &self.seen {
            if seen.transport && seen.when.elapsed() < TTL {
                worker.observe(ip, &seen.uid, self.network(ip));
            }
        }
        self.worker = Some(worker);
        active.store(true, Ordering::Relaxed);
        Ok(())
    }

    // A lost periodic announcement must not kill a quiet chat. A probe is
    // never proof of life. Only an actual beacon or session event renews it.
    fn due(&mut self, now: Instant, targets: &[Addr]) -> Vec<Ipv4Addr> {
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
    fn targeted(&self, ip: Ipv4Addr, targets: &[Addr]) -> bool {
        let subnet = self.network(ip);
        targets
            .iter()
            .any(|t| *t.ip() == ip || (!subnet.is_broadcast() && *t.ip() == subnet))
    }
    // The interface can be up before its route (especially after VPN resume).
    // Retry at 3, 9 and 21 seconds. Never derive new targets from a beacon,
    // repeat subnet broadcasts or extend presence on a successful send.
    fn schedule_directed(&mut self, targets: &[Addr], now: Instant) {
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
    fn retry_directed(&mut self, now: Instant, targets: &[Addr], limit: usize) -> Vec<Ipv4Addr> {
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
        let mut packet = wire::encode(kind, self.network(ip), &self.device, &self.session);
        match self.role {
            Role::Standalone => wire::mark_standalone(&mut packet),
            Role::GroupPeer if self.worker.is_some() => wire::mark_group_peer(&mut packet),
            #[cfg(test)]
            Role::ClassicFixture => packet[280..].fill(0),
            _ => {}
        }
        self.socket
            .send_to(&packet, Addr::new(ip, wire::PORT))
            .await?;
        Ok(())
    }
    pub async fn announce(&mut self, targets: &[Addr]) -> io::Result<()> {
        self.schedule_directed(targets, Instant::now());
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
    fn companion_id(&self) -> Option<&str> {
        if self.client != Client::IpMsg
            || self.fingerprint.is_none()
            || self.changed
            || self.discovery_only
            || self.native_chat
            || self.nwt_uid.is_some()
        {
            return None;
        }
        self.node.as_deref()
    }

    /// Installation identifier of a live Classic group endpoint. This does
    /// not grant direct messaging, file access, or permission to send.
    pub fn classic_group_uid(&self) -> Option<&str> {
        if self.changed || !self.native_info.groups {
            return None;
        }
        if self.client == Client::Nwt && self.native_chat && self.fingerprint.is_none() {
            return self.nwt_uid.as_deref();
        }
        self.companion_id()
    }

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
            folders: false,
            resume: false,
            node: None,
            fingerprint: None,
            changed: false,
            discovery_only: true,
            nwt_uid: None,
            native_profile: false,
            native_info: Default::default(),
            native_chat: false,
            native_file_port: None,
            nwt_thread: false,
        }
    }
}

#[derive(PartialEq)]
pub(super) struct AvatarSource {
    bind: Ipv4Addr,
    address: Addr,
    fid: u64,
    digest: [u8; 16],
}

impl Handle {
    /// Only the live session supplies the image ID, digest and TCP port.
    pub async fn update_card(
        &self,
        status: u8,
        signature: String,
        png: Option<Vec<u8>>,
    ) -> Result<()> {
        use md5::{Digest, Md5};
        if status > 3 || signature.chars().count() > 128 || signature.chars().any(char::is_control)
        {
            return Err(Error::File);
        }
        let image = if let Some(bytes) = png {
            if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.len() > 512 * 1024 {
                return Err(Error::File);
            }
            let fid = ((Uuid::new_v4().as_u128() as u64) & ((1 << 60) - 1)) | (1 << 60);
            Some((fid, Md5::digest(&bytes).into(), Arc::new(bytes)))
        } else {
            None
        };
        self.request(Action::Profile(OwnCard {
            signature,
            status,
            image,
        }))
        .await
    }
    pub async fn native_avatar(&self, addr: Addr, device: &str) -> Result<Vec<u8>> {
        let resolve = || async {
            let (tx, rx) = oneshot::channel();
            self.request(Action::NativeAvatar(addr, device.to_owned(), tx))
                .await?;
            rx.await.map_err(|_| Error::Closed)
        };
        let source = resolve().await?;
        let image =
            nwt_streams::avatar(source.bind, source.address, source.fid, source.digest).await?;
        if resolve().await? != source {
            return Err(Error::Inactive);
        }
        Ok(image)
    }
}
impl Engine {
    pub(super) fn set_card(&mut self, card: OwnCard) -> Result<()> {
        if let Some(worker) = self.native.as_ref().and_then(|n| n.worker.as_ref()) {
            worker.profile(card.clone(), self.cfg.department.clone())?;
        }
        self.card = card;
        Ok(())
    }
    pub(super) fn change_department(&mut self, department: Option<String>) -> Result<()> {
        if let Some(value) = department.filter(|s| *s != self.cfg.department) {
            if let Some(worker) = self.native.as_ref().and_then(|n| n.worker.as_ref()) {
                worker.profile(self.card.clone(), value.clone())?;
            }
            self.cfg.department = value;
        }
        Ok(())
    }
    pub(super) fn refresh_directory(&mut self) {
        if let Some(worker) = self.native.as_ref().and_then(|n| n.worker.as_ref()) {
            worker.refresh();
            self.refresh_rosters();
        }
    }
    pub(super) fn avatar_source(&self, addr: Addr, device: &str) -> Result<AvatarSource> {
        let (_, port) = self.native_route(addr, device)?;
        let (fid, digest) = self.peers[&addr]
            .0
            .native_info
            .avatar
            .ok_or(Error::Inactive)?;
        Ok(AvatarSource {
            bind: *self.cfg.bind.ip(),
            address: Addr::new(*addr.ip(), port),
            fid,
            digest,
        })
    }

    /// A busy native port should never restart the main socket or unrelated transfers.
    pub(super) async fn ensure_directory(&mut self) -> bool {
        if !self.cfg.nwt || !(self.cfg.bind.port() == PORT || self.cfg.bind.ip().is_loopback()) {
            return false;
        }
        let retry = self.recovery.next.take().is_some();
        if self.policy.require_secure {
            self.native = None;
            self.recovery.enabled.store(false, Ordering::Relaxed);
            self.recovery.attempts = 0;
            return false;
        }
        let mut restored = false;
        if self.native.is_none() {
            match Discovery::bind(
                *self.cfg.bind.ip(),
                wire::PORT,
                self.recovery.node.as_deref(),
                self.recovery.role,
            )
            .await
            {
                Ok(n) => {
                    self.native = Some(n);
                    self.recovery.enabled.store(true, Ordering::Relaxed);
                    restored = true;
                }
                Err(e) => {
                    self.diagnostics.record(Signal::DiscoveryUnavailable);
                    if !retry {
                        (self.emit)(Event::Warning {
                            detail: format!("内网通发现端口 UDP 9011 不可用，将自动重试。{e}"),
                        })
                    }
                    self.recovery.failed();
                    return false;
                }
            }
        }
        let n = self.native.as_mut().unwrap();
        if n.worker.is_none() && (self.cfg.bind.port() == PORT || cfg!(test)) {
            if let Err(e) = n
                .enable_profiles(
                    &self.cfg,
                    self.pool.listener.is_some() || self.socket.is_none(),
                    self.recovery.active.clone(),
                    self.diagnostics.clone(),
                    &self.card,
                )
                .await
            {
                self.diagnostics.record(Signal::SessionUnavailable);
                if !retry {
                    (self.emit)(Event::Warning {
                        detail: format!(
                            "内网通原生服务不可用，请检查 UDP 9012 端口，将自动重试。{e}"
                        ),
                    })
                }
                self.recovery.failed();
                return restored;
            }
            restored = true;
        }
        if restored && retry {
            self.diagnostics.record(Signal::ListenerRestored);
        }
        self.recovery.attempts = 0;
        restored
    }

    pub(super) async fn announce_native(&mut self) {
        if !self.policy.require_secure
            && let Some(n) = &mut self.native
            && n.announce(&self.cfg.targets).await.is_err()
        {
            self.diagnostics.record(Signal::AnnouncementFailed)
        }
    }

    // 9011 is normally announced before the IPMsg introduction. Once the
    // endpoint exists, ask for a fresh beacon instead of caching unbound IDs.
    pub(super) async fn probe_group_peer(&mut self, addr: Addr) {
        let Some(n) = self.native.as_ref() else {
            return;
        };
        let Some((peer, _)) = self.peers.get(&addr) else {
            return;
        };
        if n.role == Role::GroupPeer
            && n.worker.is_some()
            && !self.policy.require_secure
            && !self.policy.blocked(peer)
            && !self.policy.changed(peer)
            && peer.companion_id().is_some()
            && !peer.native_info.groups
            && n.targeted(*addr.ip(), &self.cfg.targets)
        {
            let _ = n.send(*addr.ip(), Beacon::Entry).await;
        }
    }

    pub(super) fn forget_group_peer(&mut self, addr: Addr) {
        let Some(n) = self.native.as_mut() else {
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

    pub(super) async fn check_native_presence(&mut self, now: Instant) {
        if self.policy.require_secure {
            return;
        }
        let Some(n) = &mut self.native else { return };
        let mut probes = n.due(now, &self.cfg.targets);
        probes.extend(n.retry_directed(now, &self.cfg.targets, 32 - probes.len()));
        for ip in probes {
            let addr = Addr::new(ip, self.port);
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
                || self.policy.blocked(peer)
                || self.policy.changed(peer)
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
    pub(super) fn discovery_failed(&mut self) {
        self.native = None;
        self.recovery.enabled.store(false, Ordering::Relaxed);
        self.disable_native_chat(None);
        self.diagnostics.record(Signal::DiscoveryUnavailable);
        self.recovery.failed();
    }

    pub(super) fn replace_targets(&mut self, targets: Vec<Addr>) {
        self.cfg.targets = targets;
        let Some(n) = &mut self.native else { return };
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
            n.worker = None;
            n.listener = None;
            self.disable_native_chat(None);
            self.recovery.failed();
            self.diagnostics.record(Signal::SessionUnavailable);
        }
        for ip in removed {
            let addr = Addr::new(ip, self.port);
            if self.peers.get(&addr).is_some_and(|(p, _)| p.discovery_only) {
                self.offline(addr)
            } else {
                self.disable_native_chat(Some(addr))
            }
        }
    }

    // Never let a stale IPMsg endpoint outlive its own lease. A live native
    // connection to the same device can continue using its own capabilities.
    pub(super) fn legacy_departure(&mut self, addr: Addr) {
        let Some((p, _)) = self.peers.get(&addr) else {
            return;
        };
        let seen = self.native.as_ref().and_then(|n| n.seen.get(addr.ip()));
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
        peer.user.clear();
        peer.host.clear();
        self.terminate_legacy(|t| t.addr == addr, Stage::Cancelled);
        self.pending.retain(|&(to, id), pending| {
            if to != addr || pending.native {
                return true;
            }
            if let Some(task) = &pending.task {
                task.abort()
            }
            (self.emit)(Event::Timeout { addr, id });
            false
        });
        self.peers.insert(addr, (peer.clone(), last));
        self.diagnostics.record(Signal::NativeOnly);
        (self.emit)(Event::Online { peer });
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
        if let Some(node) = peer.companion_id()
            && let Some((old, _)) = self.peers.get(&peer.addr)
            && old.companion_id() == Some(node)
            && old.fingerprint == peer.fingerprint
            && old.user == peer.user
            && old.host == peer.host
            && !self.policy.changed(peer)
            && self.native.as_ref().is_some_and(|n| {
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

    pub(super) fn poll_directory(&mut self) {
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
                    self.diagnostics.record(Signal::SessionUnavailable);
                    self.recovery.failed();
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
        let addr = Addr::new(ip, self.port);
        let Some((peer, last)) = self.peers.get_mut(&addr) else {
            return;
        };
        let companion = peer.companion_id() == Some(uid.as_str());
        if self.policy.require_secure
            || (!companion && (peer.client != Client::Nwt || peer.nwt_uid.as_ref() != Some(&uid)))
            || peer.changed
            || self.policy.blocked(peer)
            || self.policy.changed(peer)
        {
            return;
        }
        // Losing the ENet connection only revokes its own capability. An IPMsg
        // chat may still be active at the same address.
        if matches!(payload, Payload::Lost | Payload::Quit) {
            if matches!(payload, Payload::Quit)
                && let Some(n) = self.native.as_mut()
            {
                n.seen.remove(&ip);
            }
            if peer.discovery_only && matches!(payload, Payload::Quit) {
                *last = Instant::now();
                self.offline(addr);
            } else {
                self.disable_native_chat(Some(addr));
            }
            return;
        }
        if self
            .native
            .as_ref()
            .filter(|n| n.seen.get(&ip).is_some_and(|o| o.matches(peer)))
            .and_then(|n| n.service(ip, &uid))
            .is_none()
        {
            return;
        }
        // Failed is generated by the local ENet queue, never decoded from
        // the wire. A rejected group attachment must not hang or renew a lease.
        if let Payload::Failed { failed } = payload {
            if !companion {
                self.native_receipt(addr, failed, false);
            }
            self.native_operation(addr, failed, true, Stage::Failed);
            return;
        }
        // Companion channels cannot introduce a second direct conversation or
        // turn unauthenticated traffic into a receipt for an encrypted message.
        if companion
            && !matches!(
                payload,
                Payload::Profile { .. } | Payload::Group(_) | Payload::Share(_)
            )
        {
            return;
        }
        // Confirmed activity can outlive a missed discovery broadcast. Only
        // renew the current device after checking its route, policy and TTL.
        if let Some(seen) = self.native.as_mut().and_then(|n| n.seen.get_mut(&ip)) {
            seen.when = Instant::now();
            seen.probed = None;
        }
        // Native traffic must not extend the IPMsg lease of a dual-protocol peer.
        if peer.discovery_only {
            *last = Instant::now();
        }
        match payload {
            Payload::Profile {
                name,
                department,
                mut info,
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
                let group_change = (info.groups && chat) != peer.classic_group_uid().is_some();
                if self.native.as_ref().is_none_or(|n| n.listener.is_none()) {
                    info.folder_port = None;
                }
                let changed_port;
                if companion {
                    let groups = info.groups && chat;
                    let group_port = port.filter(|_| groups);
                    let group_folder_port = info.folder_port.filter(|_| groups);
                    let current = &mut peer.native_info;
                    changed_port = (current.group_port.is_some()
                        && current.group_port != group_port)
                        || (current.group_folder_port.is_some()
                            && current.group_folder_port != group_folder_port);
                    if group_change
                        || current.group_port != group_port
                        || current.group_folder_port != group_folder_port
                    {
                        current.groups = groups;
                        current.group_port = group_port;
                        current.group_folder_port = group_folder_port;
                        (self.emit)(Event::Online { peer: peer.clone() });
                    }
                } else if !peer.native_profile
                    || peer.nick != name
                    || peer.native_info != info
                    || peer.group != department
                    || peer.native_chat != chat
                    || peer.native_file_port != port
                {
                    changed_port = (peer.native_file_port.is_some()
                        && peer.native_file_port != port)
                        || (peer.native_info.folder_port.is_some()
                            && peer.native_info.folder_port != info.folder_port);
                    if peer.native_profile
                        && (peer.nick != name
                            || peer.group != department
                            || peer.native_info != info)
                    {
                        self.diagnostics.record(Signal::ProfileUpdated)
                    }
                    peer.native_info = info;
                    peer.nick = name;
                    peer.group = department;
                    peer.native_profile = true;
                    peer.native_chat = chat;
                    peer.native_file_port = port;
                    (self.emit)(Event::Online { peer: peer.clone() });
                } else {
                    return;
                }
                if group_change {
                    if chat && peer.native_info.groups {
                        self.classic_connected(&uid)
                    } else {
                        self.classic_lost(Some(addr))
                    }
                }
                if changed_port {
                    self.stop_native_files(Some(addr))
                }
            }
            Payload::Share(control) if peer.classic_group_uid().is_some() => {
                self.share_control(addr, &uid, control)
            }
            Payload::Group(frame) if peer.classic_group_uid().is_some() => {
                self.classic_receive(&uid, *frame)
            }
            Payload::Message {
                message,
                parts,
                document,
            } if peer.native_chat => self.receive_native(addr, &uid, message, document, parts),
            Payload::Retrieve { message, target }
                if peer.native_chat && !peer.changed && peer.fingerprint.is_none() =>
            {
                if let Some(service) = self
                    .native
                    .as_ref()
                    .and_then(|n| n.service(*addr.ip(), &uid))
                {
                    service.ack(*addr.ip(), &uid, message);
                    self.withdraw_direct(addr, &uid, &target, false);
                    (self.emit)(Event::Space(Box::new(rooms::Update::Recall {
                        addr,
                        room: None,
                        author: format!("nwt:{uid}"),
                        target,
                        outgoing: false,
                    })));
                }
            }
            Payload::Ack { ack } if peer.native_chat => self.native_receipt(addr, ack, true),
            Payload::Folder(offer) => self.receive_folder(addr, uid, offer),
            Payload::FolderOp {
                task,
                from_receiver,
                op,
            } => self.folder_op(addr, &uid, &task, from_receiver, op),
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
        if self.policy.require_secure {
            return;
        }
        let ip = *from.ip();
        let addr = Addr::new(ip, self.port);
        let (beacon, companion) = match wire::parse_for(data, self.socket.is_none()) {
            Some(beacon) => (beacon, false),
            None => {
                let Some(beacon) = wire::parse_group_peer(data) else {
                    return;
                };
                match self.recovery.role {
                    Role::GroupPeer => (beacon, true),
                    #[cfg(test)]
                    Role::ClassicFixture => (beacon, false),
                    _ => return,
                }
            }
        };
        if from.port() != wire::PORT
            || self.local.iter().any(|a| a.ip() == &ip)
            || ip.is_unspecified()
            || ip.is_multicast()
            || ip.is_broadcast()
            || ip.octets()[0] >= 224
            || ip.is_loopback() != self.cfg.bind.ip().is_loopback()
            || !self
                .native
                .as_ref()
                .is_some_and(|n| n.targeted(ip, &self.cfg.targets))
        {
            return;
        }
        let mut peer = Peer::nwt_device(addr);
        peer.nwt_uid = Some(beacon.uid.clone());
        let companion_key = if companion {
            // Require an existing matching 2425 endpoint. Do not create,
            // replace, or refresh that endpoint from an unauthenticated UID.
            let Some((known, _)) = self.peers.get(&addr) else {
                return;
            };
            if known.companion_id() != Some(&beacon.uid)
                || self.policy.blocked(known)
                || self.policy.changed(known)
            {
                return;
            }
            known.fingerprint.clone()
        } else {
            if self.policy.blocked(&peer) || self.policy.changed(&peer) {
                return;
            }
            None
        };
        let Some(n) = &mut self.native else { return };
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
        if self.peers.values().any(|(known, _)| {
            known.addr != addr
                && (!known.discovery_only || known.native_chat || known.native_file_port.is_some())
                && (known.nwt_uid == peer.nwt_uid || known.companion_id() == Some(&beacon.uid))
        }) {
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
                || self.policy.blocked(known)
                || (!known.discovery_only
                    && known.nwt_uid.as_ref().is_some_and(|id| id != &beacon.uid))
            {
                return;
            }
        } else if self.peers.len() >= MAX_PEERS {
            return;
        }
        if !companion
            && let Some((known, _)) = self
                .peers
                .values()
                .find(|(p, _)| p.addr != addr && p.discovery_only && p.nwt_uid == peer.nwt_uid)
        {
            n.seen.remove(known.addr.ip());
            if let Some(w) = &n.worker {
                let _ = w.forget(vec![*known.addr.ip()]);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn companion_transport_is_bound_to_both_installation_and_fingerprint() {
        let uid = "a".repeat(32);
        let mut peer = Peer::nwt_device(Addr::new(Ipv4Addr::LOCALHOST, PORT));
        peer.client = Client::IpMsg;
        peer.discovery_only = false;
        peer.node = Some(uid.clone());
        peer.fingerprint = Some("1".repeat(64));
        let seen = Observation {
            transport: true,
            uid: uid.clone(),
            companion_key: peer.fingerprint.clone(),
            when: Instant::now(),
            probed: None,
        };
        assert!(seen.matches(&peer));
        assert_eq!(peer.classic_group_uid(), None);
        peer.native_info.groups = true;
        assert_eq!(peer.classic_group_uid(), Some(uid.as_str()));
        peer.changed = true;
        assert!(!seen.matches(&peer));
        assert_eq!(peer.classic_group_uid(), None);
        peer.changed = false;
        peer.node = Some("b".repeat(32));
        assert!(!seen.matches(&peer));
        peer.node = Some(uid.clone());
        peer.fingerprint = Some("2".repeat(64));
        assert!(!seen.matches(&peer));
        peer.fingerprint = None;
        assert!(!seen.matches(&peer));
        assert_eq!(peer.classic_group_uid(), None);

        let mut classic = Peer::nwt_device(peer.addr);
        classic.nwt_uid = Some(uid.clone());
        classic.native_info.groups = true;
        assert_eq!(classic.classic_group_uid(), None);
        classic.native_chat = true;
        assert!(!seen.matches(&classic));
        assert_eq!(classic.classic_group_uid(), Some(uid.as_str()));
        classic.fingerprint = seen.companion_key;
        assert_eq!(classic.classic_group_uid(), None);
    }

    #[tokio::test]
    async fn silent_peers_are_rechecked_without_extending_their_lease() {
        let mut d = Discovery::bind(Ipv4Addr::LOCALHOST, 0, None, Role::Standalone)
            .await
            .unwrap();
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let targets: Vec<_> = (1..=33)
            .map(|i| Addr::new(Ipv4Addr::new(192, 0, 2, i), 9011))
            .collect();
        for i in 1..=34 {
            d.seen.insert(
                Ipv4Addr::new(192, 0, 2, i),
                Observation {
                    transport: true,
                    companion_key: None,
                    uid: i.to_string(),
                    when: start,
                    probed: None,
                },
            );
        }
        assert!(d.due(at(94), &targets).is_empty());
        let first = d.due(at(95), &targets);
        assert_eq!(first.len(), 32);
        let rest = d.due(at(96), &targets);
        assert_eq!(rest.len(), 1);
        assert!(!first.contains(&rest[0]));
        assert!(d.due(at(104), &targets).is_empty());
        assert!(d.due(at(105), &[]).is_empty());
        assert_eq!(d.due(at(105), &targets).len(), 32);
        assert!(d.due(at(110), &targets).is_empty());
        assert!(d.seen.is_empty());
    }

    #[tokio::test]
    async fn directed_retry_is_bounded_and_drops_removed_or_answered_addresses() {
        let mut d = Discovery::bind(Ipv4Addr::LOCALHOST, 0, None, Role::Standalone)
            .await
            .unwrap();
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let local = Ipv4Addr::new(10, 1, 2, 1);
        let broadcast = Ipv4Addr::new(10, 1, 2, 255);
        d.networks = vec![(local, 24, broadcast)];
        let remote = Ipv4Addr::new(192, 0, 2, 1);
        let answered = Ipv4Addr::new(192, 0, 2, 2);
        let removed = Ipv4Addr::new(192, 0, 2, 3);
        let targets = [Ipv4Addr::BROADCAST, broadcast, remote, answered, removed]
            .map(|ip| Addr::new(ip, PORT));
        d.schedule_directed(&targets, start);
        assert_eq!(d.directed.len(), 3);
        assert!(d.retry_directed(at(2), &targets, 32).is_empty());
        d.seen.insert(
            answered,
            Observation {
                uid: "a".repeat(32),
                companion_key: None,
                transport: true,
                when: at(2),
                probed: None,
            },
        );
        assert!(d.retry_directed(at(3), &targets[..4], 0).is_empty());
        assert_eq!(d.retry_directed(at(3), &targets[..4], 32), vec![remote]);
        for t in [9, 21] {
            assert!(d.retry_directed(at(t - 1), &targets, 32).is_empty());
            assert_eq!(d.retry_directed(at(t), &targets, 32), vec![remote]);
        }
        assert!(d.directed.is_empty());
        assert!(!d.seen.contains_key(&remote));
    }

    #[tokio::test]
    async fn directed_peers_across_subnets_do_not_expand_to_unrelated_hosts() {
        let mut d = Discovery::bind(Ipv4Addr::LOCALHOST, 0, None, Role::Standalone)
            .await
            .unwrap();
        let broad = Ipv4Addr::new(10, 3, 255, 255);
        let narrow = Ipv4Addr::new(10, 3, 7, 255);
        let peer = Ipv4Addr::new(192, 0, 2, 64);
        d.networks = vec![
            (Ipv4Addr::new(10, 3, 6, 5), 16, broad),
            (Ipv4Addr::new(10, 3, 7, 5), 24, narrow),
        ];
        let nearby = Ipv4Addr::new(10, 3, 7, 6);
        assert_eq!(d.network(nearby), narrow);
        assert!(d.targeted(nearby, &[Addr::new(narrow, 9011)]));
        assert!(!d.targeted(nearby, &[Addr::new(broad, 9011)]));
        let targets = [Addr::new(Ipv4Addr::BROADCAST, 9011), Addr::new(peer, 9011)];
        assert!(d.targeted(peer, &targets));
        assert!(!d.targeted(Ipv4Addr::new(192, 0, 2, 65), &targets));
    }
}
