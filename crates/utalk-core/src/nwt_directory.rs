//! The ENet host lives on one thread. Both queues are bounded, and shutdown
//! never waits for the engine to drain its event queue.
use super::nwt_codec::{self as codec, Payload, Session};
use super::*;
use rusty_enet::{EventNoRef, Host, HostSettings, Packet as Frame, PeerID};
use std::{net::UdpSocket as Socket, sync::mpsc as pipe, thread};
use utalk_protocol::nwt::{self as wire, TRANSPORT};

const SLOTS: usize = 64;
const TTL: Duration = Duration::from_secs(110);

pub(super) struct Settings {
    pub bind: Ipv4Addr,
    pub device: [u8; 32],
    pub instance: [u8; 16],
    pub name: String,
    pub department: String,
    pub port: u16,
}
pub(super) struct NativeEvent {
    pub ip: Ipv4Addr,
    pub uid: String,
    pub payload: Payload,
}
enum Command {
    Observe(Ipv4Addr, String, Ipv4Addr),
    Send {
        ip: Ipv4Addr,
        uid: String,
        id: Option<u64>,
        file: bool,
        bytes: Vec<u8>,
    },
    Reset,
}

pub(super) struct Worker {
    requests: pipe::SyncSender<Command>,
    answers: mpsc::Receiver<NativeEvent>,
    pub active: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Worker {
    pub async fn start(settings: Settings) -> io::Result<Self> {
        let socket = Socket::bind((settings.bind, TRANSPORT))?;
        let (requests, rx) = pipe::sync_channel(512);
        let (tx, answers) = mpsc::channel(256);
        let (ready, wait) = oneshot::channel();
        let thread = thread::Builder::new()
            .name("nwt-enet".into())
            .spawn(move || {
                let Ok(mut host) = Host::new(
                    socket,
                    HostSettings {
                        peer_limit: SLOTS,
                        channel_limit: 1,
                        ..Default::default()
                    },
                ) else {
                    return;
                };
                if host.set_maximum_packet_size(codec::LIMIT).is_err()
                    || host.set_maximum_waiting_data(4 * codec::LIMIT).is_err()
                {
                    return;
                }
                let Some(uid) = wire::device_id(&settings.device) else {
                    return;
                };
                let hello = codec::hello(&uid, &settings.name, &settings.department, settings.port);
                let mut directory = Directory {
                    host,
                    uid,
                    settings,
                    hello,
                    contacts: HashMap::new(),
                    sessions: HashMap::new(),
                    tx,
                };
                if ready.send(()).is_err() {
                    return;
                }
                while !directory.tx.is_closed() {
                    for command in rx.try_iter().take(64) {
                        directory.process(command)
                    }
                    if directory.poll().is_err() {
                        break;
                    }
                    thread::park_timeout(Duration::from_millis(12));
                }
                for peer in directory.host.connected_peers_mut() {
                    peer.disconnect_now(0)
                }
            })?;
        wait.await.map_err(io::Error::other)?;
        Ok(Self {
            requests,
            answers,
            thread: Some(thread),
            active: Arc::new(AtomicBool::new(true)),
        })
    }
    pub fn observe(&self, ip: Ipv4Addr, uid: &str, subnet: Ipv4Addr) {
        let _ = self
            .requests
            .try_send(Command::Observe(ip, uid.into(), subnet));
    }
    fn send(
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
        self.requests
            .try_send(Command::Send {
                ip,
                uid: uid.into(),
                id,
                file,
                bytes,
            })
            .map_err(|_| Error::Full)
    }
    pub fn message(&self, ip: Ipv4Addr, uid: &str, id: u64, text: &str) -> Result<()> {
        self.send(
            ip,
            uid,
            Some(id),
            false,
            codec::message(id, serde_json::json!({"txt":{"t":"normal","v":text}})),
        )
    }
    pub fn ack(&self, ip: Ipv4Addr, uid: &str, id: u64) {
        let _ = self.send(ip, uid, None, false, codec::receipt(id));
    }
    pub fn file(&self, ip: Ipv4Addr, uid: &str, id: Option<u64>, bytes: Vec<u8>) -> Result<()> {
        self.send(ip, uid, id, true, bytes)
    }
    pub fn reset(&self) -> bool {
        self.requests.try_send(Command::Reset).is_ok()
    }
    pub fn next(&mut self) -> std::result::Result<NativeEvent, mpsc::error::TryRecvError> {
        self.answers.try_recv()
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Relaxed);
        self.answers.close();
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

struct Contact {
    uid: String,
    subnet: Ipv4Addr,
    seen: Instant,
    pending: bool,
}
struct Connection {
    peer: PeerID,
    state: Session,
    last: Instant,
}
struct Directory {
    host: Host<Socket>,
    uid: String,
    settings: Settings,
    hello: [Vec<u8>; 2],
    contacts: HashMap<Ipv4Addr, Contact>,
    sessions: HashMap<Ipv4Addr, Connection>,
    tx: mpsc::Sender<NativeEvent>,
}
impl Directory {
    fn close(&mut self, ip: Ipv4Addr, notify: bool) {
        if let Some(conn) = self.sessions.remove(&ip) {
            self.host.peer_mut(conn.peer).disconnect_now(0);
            if notify
                && conn.state.sent
                && let Some(contact) = self.contacts.get(&ip)
            {
                self.emit(ip, &contact.uid, Payload::Lost);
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
            Command::Reset => {
                for conn in self.sessions.drain().map(|(_, v)| v) {
                    self.host.peer_mut(conn.peer).reset()
                }
                self.contacts.clear();
            }
            Command::Observe(ip, uid, subnet) => {
                if ip == self.settings.bind
                    || ip.is_unspecified()
                    || ip.is_multicast()
                    || ip.is_loopback() != self.settings.bind.is_loopback()
                    || uid == self.uid
                    || wire::device_id(uid.as_bytes()).as_deref() != Some(&uid)
                {
                    return;
                }
                if let Some(old) = self.contacts.get(&ip) {
                    if old.uid != uid {
                        self.close(ip, true)
                    }
                } else if self.contacts.len() >= MAX_PEERS {
                    return;
                }
                self.contacts.insert(
                    ip,
                    Contact {
                        uid,
                        subnet,
                        seen: Instant::now(),
                        pending: !self.sessions.contains_key(&ip),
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
                if self
                    .contacts
                    .get(&ip)
                    .is_some_and(|c| c.uid == uid && c.seen.elapsed() <= TTL)
                    && let Some(conn) = self.sessions.get_mut(&ip)
                    && conn.state.sent
                    && if file {
                        conn.state.port.is_some()
                    } else {
                        conn.state.chat
                    }
                    && self
                        .host
                        .peer_mut(conn.peer)
                        .send(0, &Frame::reliable(bytes))
                        .is_ok()
                {
                    conn.last = Instant::now();
                } else if let Some(failed) = id {
                    self.emit(ip, &uid, Payload::Failed { failed })
                }
            }
        }
    }

    fn poll(&mut self) -> io::Result<()> {
        let mut waiting = false;
        for (&ip, contact) in self.contacts.iter_mut().filter(|(_, c)| c.pending) {
            if self.sessions.len() >= SLOTS {
                waiting = true;
                break;
            }
            if let Ok(peer) = self.host.connect(Addr::new(ip, TRANSPORT).into(), 1, 0) {
                self.sessions.insert(
                    ip,
                    Connection {
                        peer: peer.id(),
                        state: Session::default(),
                        last: Instant::now(),
                    },
                );
                contact.pending = false;
            }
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
                Err(e) if e.kind() == io::ErrorKind::ConnectionReset => continue,
                Err(e) => return Err(e),
            }
        }
        let expired: Vec<_> = self
            .contacts
            .iter()
            .filter_map(|(&ip, c)| {
                let stale = c.seen.elapsed() > TTL;
                let rotate = self.sessions.get(&ip).is_some_and(|conn| {
                    if !conn.state.sent {
                        conn.last.elapsed() > Duration::from_secs(6)
                    } else {
                        waiting && conn.last.elapsed() > Duration::from_secs(30)
                    }
                });
                (stale || rotate).then_some((ip, stale))
            })
            .collect();
        for (ip, stale) in expired {
            self.close(ip, true);
            if stale {
                self.contacts.remove(&ip);
            }
        }
        self.host.flush();
        Ok(())
    }

    fn event(&mut self, event: EventNoRef) {
        let id = match &event {
            EventNoRef::Connect { peer, .. } | EventNoRef::Receive { peer, .. } => *peer,
            EventNoRef::Disconnect { peer, .. } => {
                if let Some(ip) = self
                    .sessions
                    .iter()
                    .find_map(|(&ip, c)| (c.peer == *peer).then_some(ip))
                {
                    self.close(ip, true)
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
                // Deterministic tie-break if both endpoints dialed simultaneously.
                if let Some(conn) = self.sessions.get(&ip)
                    && conn.peer != id
                {
                    if conn.state.ready || self.uid < uid {
                        self.host.peer_mut(id).reset();
                        return;
                    }
                    self.host.peer_mut(conn.peer).reset();
                }
                contact.pending = false;
                self.sessions.insert(
                    ip,
                    Connection {
                        peer: id,
                        state: Session::default(),
                        last: Instant::now(),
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
                    if self
                        .host
                        .peer_mut(id)
                        .send(0, &Frame::reliable(frame))
                        .is_err()
                    {
                        self.close(ip, true);
                        break;
                    }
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
                let Ok(events) = conn.state.receive(&uid, packet.data().to_vec()) else {
                    self.close(ip, true);
                    return;
                };
                if !events.is_empty() {
                    conn.last = Instant::now()
                }
                for payload in events {
                    if payload == Payload::Quit {
                        self.close(ip, false);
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
mod tests;
