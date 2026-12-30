//! The ENet host lives on one thread. Both queues are bounded, and shutdown
//! never waits for the engine to drain its event queue.
use crate::net_errors::datagram_dropped;
#[cfg(test)]
use crate::net_errors::transient;
use crate::nwt_codec::{self as codec, Payload, Session};
use crate::{Addr, Error, MAX_PEERS, OwnCard, Result, Signal, diagnostics};
#[cfg(test)]
use crate::{
    Body, Codec, Config, Event, Folder, Handle, IpMsg, NativeStatus, PORT, Peer, Quote, Stage,
    TcpListener, Transfer, UdpSocket, rooms, secure, start_native_only, start_with_files,
};
use rusty_enet::{EventNoRef, Host, HostSettings, Packet as Frame, PeerID};
#[cfg(test)]
use std::collections::HashSet;
use std::{
    collections::HashMap,
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use std::{net::UdpSocket as Socket, sync::mpsc as pipe, thread};
use tokio::{
    sync::{mpsc, oneshot},
    time::Instant,
};
use utalk_protocol::nwt::{self as wire, TRANSPORT};

const SLOTS: usize = 64;
pub(crate) const TTL: Duration = Duration::from_secs(110);
/// How often an established session sends X_HEARTBEAT and reports itself
/// alive to the engine. Well inside TTL and the engine's presence lease.
const BEAT: Duration = Duration::from_secs(30);

pub(crate) struct Settings {
    pub diagnostics: diagnostics::History,
    pub bind: Ipv4Addr,
    pub device: [u8; 32],
    pub instance: [u8; 16],
    pub name: String,
    pub department: String,
    pub port: u16,
}
pub(crate) struct NativeEvent {
    pub ip: Ipv4Addr,
    pub uid: String,
    pub payload: Payload,
}
enum Command {
    Profile(OwnCard, String),
    Group(Ipv4Addr, String, Vec<(Option<u64>, Vec<u8>)>),
    Observe {
        ip: Ipv4Addr,
        uid: String,
        subnet: Ipv4Addr,
        seen: Instant,
    },
    Send {
        ip: Ipv4Addr,
        uid: String,
        id: Option<u64>,
        file: bool,
        bytes: Vec<u8>,
    },
    Forget(Vec<Ipv4Addr>),
    Hold(Ipv4Addr, bool),
    Refresh,
    Reset,
}

pub(crate) struct Worker {
    requests: pipe::SyncSender<Command>,
    answers: mpsc::Receiver<NativeEvent>,
    pub active: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
    // Why the ENet thread stopped on its own. Read after the event queue closes.
    exit: Arc<Mutex<Option<String>>>,
}
impl Worker {
    pub async fn start(settings: Settings) -> io::Result<Self> {
        let socket = Socket::bind((settings.bind, TRANSPORT))?;
        let (requests, rx) = pipe::sync_channel(512);
        let (tx, answers) = mpsc::channel(256);
        let (ready, wait) = oneshot::channel::<io::Result<()>>();
        let exit = Arc::new(Mutex::new(None));
        let reason = exit.clone();
        let thread = thread::Builder::new()
            .name("nwt-enet".into())
            .spawn(move || {
                let mut host = match Host::new(
                    socket,
                    HostSettings {
                        peer_limit: SLOTS,
                        channel_limit: 1,
                        ..Default::default()
                    },
                ) {
                    Ok(host) => host,
                    Err(e) => {
                        let _ = ready.send(Err(io::Error::other(format!("ENet 初始化失败：{e}"))));
                        return;
                    }
                };
                if let Err(e) = host
                    .set_maximum_packet_size(codec::LIMIT)
                    .and_then(|()| host.set_maximum_waiting_data(4 * codec::LIMIT))
                {
                    let _ = ready.send(Err(io::Error::other(format!("ENet 参数无效：{e}"))));
                    return;
                }
                let Some(uid) = wire::device_id(&settings.device) else {
                    let _ = ready.send(Err(io::Error::other("设备标识无效")));
                    return;
                };
                let hello = codec::hello(&uid, &settings.name, &settings.department, settings.port);
                let mut directory = Directory {
                    next_sweep: Instant::now(),
                    host,
                    uid,
                    settings,
                    hello,
                    contacts: HashMap::new(),
                    sessions: HashMap::new(),
                    tx,
                };
                if ready.send(Ok(())).is_err() {
                    return;
                }
                while !directory.tx.is_closed() {
                    for command in rx.try_iter().take(64) {
                        directory.process(command)
                    }
                    if let Err(e) = directory.poll() {
                        // Record before the event queue closes so the engine sees it.
                        *reason.lock().unwrap_or_else(|p| p.into_inner()) =
                            Some(format!("UDP 9012 收发失败：{e}"));
                        break;
                    }
                    let delay = if directory.sessions.is_empty() {
                        250
                    } else {
                        16
                    };
                    thread::park_timeout(Duration::from_millis(delay));
                }
                for peer in directory.host.connected_peers_mut() {
                    peer.disconnect_now(0)
                }
            })?;
        match wait.await {
            Ok(result) => result?,
            Err(_) => return Err(io::Error::other("ENet 工作线程启动失败")),
        }
        Ok(Self {
            requests,
            answers,
            thread: Some(thread),
            active: Arc::new(AtomicBool::new(true)),
            exit,
        })
    }
    /// Why the worker stopped by itself, once its event queue has closed.
    /// A thread that ended without a reason panicked.
    pub fn exit_reason(&self) -> String {
        self.exit
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .unwrap_or_else(|| "工作线程异常终止".into())
    }
    fn signal_stop(&mut self) -> Option<thread::JoinHandle<()>> {
        self.active.store(false, Ordering::Relaxed);
        self.answers.close();
        let thread = self.thread.take()?;
        thread.thread().unpark();
        Some(thread)
    }
    /// Stop the thread and wait, without blocking the runtime, until it has
    /// released UDP 9012. Use before rebinding the same port.
    pub async fn shutdown(mut self) {
        let Some(thread) = self.signal_stop() else {
            return;
        };
        // Real time: a paused test clock must not cut the wait short.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !thread.is_finished() && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        if thread.is_finished() {
            let _ = thread.join();
        }
    }
    fn queue(&self, command: Command) -> Result<()> {
        self.requests.try_send(command).map_err(|_| Error::Full)?;
        if let Some(thread) = &self.thread {
            thread.thread().unpark()
        }
        Ok(())
    }
    pub fn profile(&self, card: OwnCard, department: String) -> Result<()> {
        self.queue(Command::Profile(card, department))
    }
    pub fn refresh(&self) {
        let _ = self.queue(Command::Refresh);
    }
    pub fn forget(&self, ips: Vec<Ipv4Addr>) -> Result<()> {
        self.queue(Command::Forget(ips))
    }
    pub fn hold(&self, ip: Ipv4Addr, active: bool) {
        let _ = self.queue(Command::Hold(ip, active));
    }
    pub fn observe(&self, ip: Ipv4Addr, uid: &str, subnet: Ipv4Addr) {
        self.observe_at(ip, uid, subnet, Instant::now());
    }
    pub fn observe_at(&self, ip: Ipv4Addr, uid: &str, subnet: Ipv4Addr, seen: Instant) {
        let _ = self.queue(Command::Observe {
            ip,
            uid: uid.into(),
            subnet,
            seen,
        });
    }
    pub(crate) fn send(
        &self,
        ip: Ipv4Addr,
        uid: &str,
        id: Option<u64>,
        file: bool,
        bytes: Vec<u8>,
    ) -> Result<()> {
        if bytes.len() > codec::LIMIT {
            return Err(Error::Full);
        }
        self.queue(Command::Send {
            ip,
            uid: uid.into(),
            id,
            file,
            bytes,
        })
    }
    pub fn group(
        &self,
        ip: Ipv4Addr,
        uid: &str,
        frames: Vec<(Option<u64>, Vec<u8>)>,
    ) -> Result<()> {
        if frames.len() > 33 || frames.iter().any(|(_, bytes)| bytes.len() > codec::LIMIT) {
            return Err(Error::Full);
        }
        self.queue(Command::Group(ip, uid.into(), frames))
    }
    pub fn message(
        &self,
        ip: Ipv4Addr,
        uid: &str,
        id: u64,
        text: &str,
        queued: Option<u64>,
    ) -> Result<String> {
        let doc = uuid::Uuid::new_v4().simple().to_string();
        self.send(
            ip,
            uid,
            Some(id),
            false,
            codec::direct_document(id, codec::text_parts(text), &doc, queued),
        )?;
        Ok(doc)
    }
    pub fn secret(&self, ip: Ipv4Addr, uid: &str, id: u64, text: &str) -> Result<()> {
        let doc = uuid::Uuid::new_v4().simple().to_string();
        self.send(
            ip,
            uid,
            Some(id),
            false,
            codec::secret_document(id, codec::text_parts(text), &doc),
        )
    }
    pub fn ack(&self, ip: Ipv4Addr, uid: &str, id: u64) {
        let _ = self.send(ip, uid, None, false, codec::receipt(id));
    }
    pub fn file(&self, ip: Ipv4Addr, uid: &str, id: Option<u64>, bytes: Vec<u8>) -> Result<()> {
        self.send(ip, uid, id, true, bytes)
    }
    /// A handle a stream task can use to queue one file command.
    pub fn sender(&self) -> Sender {
        Sender {
            requests: self.requests.clone(),
            thread: self.thread.as_ref().map(|t| t.thread().clone()),
        }
    }
    pub fn reset(&self) -> bool {
        self.queue(Command::Reset).is_ok()
    }
    pub fn next(&mut self) -> std::result::Result<NativeEvent, mpsc::error::TryRecvError> {
        self.answers.try_recv()
    }
}
/// Queues file commands for the ENet thread from outside the engine task.
/// The thread still checks the session before anything is sent.
#[derive(Clone)]
pub(crate) struct Sender {
    requests: pipe::SyncSender<Command>,
    thread: Option<thread::Thread>,
}
impl Sender {
    pub fn file(&self, ip: Ipv4Addr, uid: &str, bytes: Vec<u8>) -> Result<()> {
        if bytes.len() > codec::LIMIT {
            return Err(Error::Full);
        }
        self.requests
            .try_send(Command::Send {
                ip,
                uid: uid.into(),
                id: None,
                file: true,
                bytes,
            })
            .map_err(|_| Error::Full)?;
        if let Some(thread) = &self.thread {
            thread.unpark()
        }
        Ok(())
    }
}

// Never join here: a drop can run on the engine task. The thread notices the
// closed queue within one park interval and releases the port by itself.
impl Drop for Worker {
    fn drop(&mut self) {
        drop(self.signal_stop());
    }
}

struct Contact {
    uid: String,
    subnet: Ipv4Addr,
    seen: Instant,
    dial_at: Option<Instant>,
    failures: u32,
    held: bool,
}
struct Connection {
    peer: PeerID,
    state: Session,
    last: Instant,
    /// When we last sent X_HEARTBEAT on this session.
    beat: Instant,
    /// When the session was dialed, for the closing log line.
    since: Instant,
    /// When anything last arrived on the session.
    heard: Instant,
    /// Round-trip time and loss while alive: ENet resets both before it
    /// reports a disconnect.
    rtt: u128,
    loss: u32,
}
impl Connection {
    fn handshake_expired(&self, now: Instant) -> bool {
        !self.state.sent && now.duration_since(self.last) > Duration::from_secs(6)
    }
}
struct Directory {
    next_sweep: Instant,
    host: Host<Socket>,
    uid: String,
    settings: Settings,
    hello: [Vec<u8>; 2],
    contacts: HashMap<Ipv4Addr, Contact>,
    sessions: HashMap<Ipv4Addr, Connection>,
    tx: mpsc::Sender<NativeEvent>,
}
impl Directory {
    fn close(&mut self, ip: Ipv4Addr, notify: bool, why: &str) {
        if let Some(conn) = self.sessions.remove(&ip) {
            // Only established sessions: a failed dial retries quietly.
            if conn.state.sent {
                log::info!(
                    "native session {ip} closed: {why}, after {}s, last heard {}s ago, rtt {}ms, loss {}",
                    conn.since.elapsed().as_secs(),
                    conn.heard.elapsed().as_secs(),
                    conn.rtt,
                    conn.loss,
                );
            }
            self.host.peer_mut(conn.peer).disconnect_now(0);
            if notify && let Some(contact) = self.contacts.get_mut(&ip) {
                // Retry the session, never replay text or attachment commands.
                let delay = Duration::from_secs((2u64 << contact.failures.min(4)).min(30));
                contact.dial_at = Some(Instant::now() + delay);
                contact.failures = contact.failures.saturating_add(1);
                contact.held = false;
                if conn.state.sent {
                    self.settings.diagnostics.record(Signal::SessionLost);
                    let uid = contact.uid.clone();
                    self.emit(ip, &uid, Payload::Lost);
                }
            }
        }
    }
    /// Older Classic peers may never send 1018 READY. 3.4.3055 itself
    /// accepts a peer on its handshake alone, so once the grace period
    /// ends a session with a valid handshake is completed instead of
    /// dropped. See docs/compatibility.md.
    fn complete_without_ready(&mut self, now: Instant) {
        let waiting: Vec<_> = self
            .sessions
            .iter()
            .filter(|(_, c)| c.handshake_expired(now) && c.state.handshake_received())
            .map(|(&ip, _)| ip)
            .collect();
        for ip in waiting {
            let (Some(contact), Some(conn)) =
                (self.contacts.get_mut(&ip), self.sessions.get_mut(&ip))
            else {
                continue;
            };
            let events = conn.state.assume_ready();
            conn.last = now;
            contact.seen = now;
            let uid = contact.uid.clone();
            for payload in events {
                self.emit(ip, &uid, payload);
            }
        }
    }
    fn emit(&self, ip: Ipv4Addr, uid: &str, payload: Payload) {
        let _ = self.tx.try_send(NativeEvent {
            ip,
            uid: uid.into(),
            payload,
        });
    }
    fn process(&mut self, command: Command) {
        match command {
            Command::Profile(card, department) => {
                self.settings.department = department;
                let cfg = &self.settings;
                self.hello =
                    codec::hello_card(&self.uid, &cfg.name, &cfg.department, cfg.port, &card);
                let bytes = codec::changed_card(&cfg.name, &cfg.department, &card);
                for conn in self.sessions.values().filter(|c| c.state.sent) {
                    if self
                        .host
                        .peer_mut(conn.peer)
                        .send(0, &Frame::reliable(bytes.clone()))
                        .is_ok()
                    {
                        cfg.diagnostics.observe(true, Some(1003));
                    }
                }
            }
            Command::Forget(ips) => {
                for ip in ips {
                    self.close(ip, false, "forgotten");
                    self.contacts.remove(&ip);
                }
            }
            Command::Group(ip, uid, frames) => {
                for (id, bytes) in frames {
                    self.process(Command::Send {
                        ip,
                        uid: uid.clone(),
                        id,
                        file: id.is_some(),
                        bytes,
                    });
                }
            }
            Command::Hold(ip, held) => {
                if let Some(c) = self.contacts.get_mut(&ip) {
                    c.held = held;
                }
            }
            Command::Refresh => self.refresh(),
            Command::Reset => {
                for conn in self.sessions.drain().map(|(_, v)| v) {
                    self.host.peer_mut(conn.peer).reset()
                }
                self.contacts.clear();
            }
            Command::Observe {
                ip,
                uid,
                subnet,
                seen,
            } => {
                if seen.elapsed() >= TTL
                    || ip == self.settings.bind
                    || ip.is_unspecified()
                    || ip.is_multicast()
                    || ip.is_loopback() != self.settings.bind.is_loopback()
                    || uid == self.uid
                    || wire::device_id(uid.as_bytes()).as_deref() != Some(&uid)
                {
                    return;
                }
                if let Some(old) = self.contacts.get_mut(&ip) {
                    if old.uid == uid {
                        old.seen = old.seen.max(seen);
                        old.subnet = subnet;
                        if !self.sessions.contains_key(&ip) && old.dial_at.is_none() {
                            old.dial_at = Some(Instant::now())
                        }
                        return;
                    }
                    self.settings.diagnostics.record(Signal::IdentityConflict);
                    self.close(ip, true, "identity changed")
                } else if self.contacts.len() >= MAX_PEERS {
                    return;
                }
                self.contacts.insert(
                    ip,
                    Contact {
                        uid,
                        subnet,
                        seen,
                        dial_at: Some(Instant::now()),
                        failures: 0,
                        held: false,
                    },
                );
            }
            Command::Send {
                ip,
                uid,
                id,
                file,
                bytes,
            } => {
                let code = codec::command(&bytes);
                if self
                    .contacts
                    .get(&ip)
                    .is_some_and(|c| c.uid == uid && c.seen.elapsed() <= TTL)
                    && let Some(conn) = self.sessions.get_mut(&ip)
                    && conn.state.sent
                    && conn.state.supports(&bytes, file)
                    && self
                        .host
                        .peer_mut(conn.peer)
                        .send(0, &Frame::reliable(bytes))
                        .is_ok()
                {
                    self.settings.diagnostics.observe(true, code);
                    conn.last = Instant::now();
                } else if let Some(failed) = id {
                    self.emit(ip, &uid, Payload::Failed { failed })
                }
            }
        }
    }

    fn refresh(&mut self) {
        let now = Instant::now();
        self.complete_without_ready(now);
        // 休眠时未完成的握手可能已超时。先回收，再唤醒重试，避免刚恢复网络就进入退避。
        // 保留已建立的文字会话、传输和主动让出的空闲名额。
        let stalled: Vec<_> = self
            .sessions
            .iter()
            .filter_map(|(&ip, conn)| conn.handshake_expired(now).then_some(ip))
            .collect();
        for ip in stalled {
            self.settings.diagnostics.record(Signal::HandshakeTimeout);
            self.close(ip, true, "handshake timeout");
        }
        for contact in self.contacts.values_mut() {
            if contact.dial_at.is_some() && now.duration_since(contact.seen) < TTL {
                contact.dial_at = Some(now);
            }
        }
        self.next_sweep = now;
    }

    fn poll(&mut self) -> io::Result<()> {
        if Instant::now() >= self.next_sweep {
            self.sweep();
            self.next_sweep = Instant::now() + Duration::from_millis(250);
        }
        for _ in 0..128 {
            if self.tx.capacity() < 20 {
                break;
            }
            match self.host.service() {
                Ok(Some(evt)) => {
                    let event = evt.no_ref();
                    self.event(event)
                }
                Ok(None) => break,
                Err(e) if datagram_dropped(&e) => continue,
                Err(e) => return Err(e),
            }
        }
        if !self.sessions.is_empty() {
            self.host.flush();
        }
        Ok(())
    }

    fn sweep(&mut self) {
        let now = Instant::now();
        self.complete_without_ready(now);
        let mut expired = Vec::new();
        let mut waiting = false;
        for (&ip, contact) in &mut self.contacts {
            let mut conn = self.sessions.get_mut(&ip);
            let alive = conn
                .as_ref()
                .is_some_and(|c| c.state.sent && self.host.peer(c.peer).connected());
            if alive && let Some(c) = conn.as_mut() {
                let peer = self.host.peer(c.peer);
                c.rtt = peer.round_trip_time().as_millis();
                c.loss = peer.packet_loss();
            }
            if alive {
                // ENet acknowledges its own pings and drops a silent peer
                // within 30 s. A live session outlasts missed discovery
                // packets, e.g. across a NAT that passes ENet but not
                // broadcasts.
                contact.seen = contact.seen.max(now);
            }
            if now.duration_since(contact.seen) > TTL {
                expired.push((ip, true));
                continue;
            }
            if let Some(conn) = conn {
                if conn.handshake_expired(now) {
                    self.settings.diagnostics.record(Signal::HandshakeTimeout);
                    expired.push((ip, false));
                } else if alive && now.duration_since(conn.beat) >= BEAT {
                    conn.beat = now;
                    let peer = self.host.peer_mut(conn.peer);
                    if peer.send(0, &Frame::reliable(codec::heartbeat())).is_ok() {
                        self.settings.diagnostics.observe(true, Some(1016));
                    }
                    let _ = self.tx.try_send(NativeEvent {
                        ip,
                        uid: contact.uid.clone(),
                        payload: Payload::Heartbeat,
                    });
                }
                continue;
            }
            if contact.dial_at.is_none_or(|when| when > now) {
                continue;
            }
            if self.sessions.len() >= SLOTS {
                waiting = true;
                continue;
            }
            if let Ok(peer) = self.host.connect(Addr::new(ip, TRANSPORT).into(), 1, 0) {
                self.sessions.insert(
                    ip,
                    Connection {
                        peer: peer.id(),
                        state: Session::default(),
                        last: now,
                        beat: now,
                        since: now,
                        heard: now,
                        rtt: 0,
                        loss: 0,
                    },
                );
                contact.dial_at = None;
                if contact.failures > 0 {
                    self.settings.diagnostics.record(Signal::Retry)
                }
            }
        }
        for (ip, stale) in expired {
            let why = if stale {
                "not seen for 110 s"
            } else {
                "handshake timeout"
            };
            self.close(ip, true, why);
            if stale {
                self.contacts.remove(&ip);
            }
        }
        // Rotate one idle session at a time. Never rotate a transfer while
        // waiting for acceptance or streaming over a separate TCP connection.
        if waiting
            && self.sessions.len() >= SLOTS
            && let Some((&ip, _)) = self
                .sessions
                .iter()
                .filter(|(ip, c)| {
                    c.state.sent
                        && now.duration_since(c.last) > Duration::from_secs(30)
                        && !self.contacts[*ip].held
                })
                .min_by_key(|(_, c)| c.last)
        {
            self.close(ip, true, "rotated out for a waiting contact");
            if let Some(c) = self.contacts.get_mut(&ip) {
                c.dial_at = None;
                c.failures = 0;
            }
        }
    }
    fn event(&mut self, event: EventNoRef) {
        let id = match &event {
            EventNoRef::Connect { peer, .. } | EventNoRef::Receive { peer, .. } => *peer,
            EventNoRef::Disconnect { peer, data } => {
                if let Some(ip) = self
                    .sessions
                    .iter()
                    .find_map(|(&ip, c)| (c.peer == *peer).then_some(ip))
                {
                    let why = format!("ENet disconnect or timeout (data {data})");
                    self.close(ip, true, &why)
                }
                return;
            }
        };
        let Some(SocketAddr::V4(addr)) = self.host.peer(id).address() else {
            return;
        };
        let ip = *addr.ip();
        let Some(contact) = self
            .contacts
            .get_mut(&ip)
            .filter(|c| addr.port() == TRANSPORT && c.seen.elapsed() <= TTL)
        else {
            self.host.peer_mut(id).reset();
            return;
        };
        let uid = contact.uid.clone();
        match event {
            EventNoRef::Connect { .. } => {
                if let Some(conn) = self.sessions.get(&ip)
                    && conn.peer != id
                {
                    if conn.state.sent {
                        // A peer that dials after the handshake has lost its
                        // end, e.g. in a network drop. Ours is stale: waiting
                        // for it to time out would refuse every redial
                        // meanwhile. Swap without reporting a loss; sends fail
                        // until the new handshake.
                        log::info!(
                            "native session {ip}: the peer dialed again, replaced the established one ({}s, last heard {}s ago)",
                            conn.since.elapsed().as_secs(),
                            conn.heard.elapsed().as_secs(),
                        );
                    } else if self.uid < uid {
                        // Deterministic tie-break if both endpoints dialed
                        // simultaneously.
                        self.host.peer_mut(id).reset();
                        return;
                    }
                    self.host.peer_mut(conn.peer).reset();
                }
                contact.dial_at = None;
                let now = Instant::now();
                self.sessions.insert(
                    ip,
                    Connection {
                        peer: id,
                        state: Session::default(),
                        last: now,
                        beat: now,
                        since: now,
                        heard: now,
                        rtt: 0,
                        loss: 0,
                    },
                );
                let mut card = wire::encode(
                    wire::Presence::Entry,
                    contact.subnet,
                    &self.settings.device,
                    &self.settings.instance,
                );
                card[7] = 4;
                card[280..].fill(0);
                for frame in std::iter::once(card.to_vec()).chain(self.hello.clone()) {
                    let code = codec::command(&frame);
                    if self
                        .host
                        .peer_mut(id)
                        .send(0, &Frame::reliable(frame))
                        .is_err()
                    {
                        self.close(ip, true, "send failed");
                        break;
                    }
                    self.settings.diagnostics.observe(true, code);
                }
            }
            EventNoRef::Receive {
                packet,
                channel_id: 0,
                ..
            } => {
                let Some(conn) = self.sessions.get_mut(&ip).filter(|c| c.peer == id) else {
                    return;
                };
                conn.heard = Instant::now();
                self.settings
                    .diagnostics
                    .observe(false, codec::command(packet.data()));
                let Ok(events) = conn.state.receive(&uid, packet.data().to_vec()) else {
                    self.settings.diagnostics.record(Signal::InvalidFrame);
                    self.close(ip, true, "invalid frame");
                    return;
                };
                if conn.state.sent && contact.failures > 0 {
                    contact.failures = 0;
                    self.settings.diagnostics.record(Signal::Reconnected)
                }
                if !events.is_empty() {
                    let now = Instant::now();
                    // A heartbeat proves the session alive but is not use:
                    // it must not keep an idle session from rotating out.
                    if events.iter().any(|e| *e != Payload::Heartbeat) {
                        conn.last = now;
                    }
                    if conn.state.sent {
                        contact.seen = now;
                    }
                }
                for payload in events {
                    if payload == Payload::Quit {
                        self.close(ip, false, "peer quit");
                        self.contacts.remove(&ip);
                    }
                    self.emit(ip, &uid, payload);
                }
            }
            _ => {}
        }
    }
}
#[cfg(test)]
mod groups;
#[cfg(test)]
mod tests;
