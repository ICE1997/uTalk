//! Shared UDP state machine. One task owns the socket, sequence IDs and retries.
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use thiserror::Error;
use tokio::{
    net::UdpSocket,
    sync::{mpsc, oneshot},
    time::{Instant, interval},
};
use utalk_protocol::{Body, Codec, IpMsg, MAX_PACKET, Packet, Presence};
pub use utalk_protocol::{Charset, Client};

type Addr = SocketAddrV4;
pub const PORT: u16 = 2425;
const RETRY: Duration = Duration::from_millis(800);
const REFRESH: Duration = Duration::from_secs(90);
const MAX_PEERS: usize = 2048;

#[derive(Debug, Error)]
pub enum Error {
    #[error("UDP 端口已被占用。请关闭占用端口的程序，或使用本机测试。")]
    Busy,
    #[error("网络错误：{0}")]
    Io(#[from] io::Error),
    #[error(transparent)]
    Wire(#[from] utalk_protocol::Error),
    #[error("未连接")]
    Closed,
    #[error("联系人不在线，请先刷新联系人")]
    Offline,
    #[error("等待回执的消息过多，请稍后再试")]
    Full,
    #[error("请指定有效的 IPv4 地址和非零目标端口")]
    Address,
}
type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug, Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct Peer {
    pub addr: Addr,
    pub nick: String,
    pub host: String,
    pub user: String,
    pub group: String,
    pub client: Client,
    pub charset: Charset,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Event {
    Online { peer: Peer },
    Offline { addr: Addr },
    Incoming { addr: Addr, id: u64, text: String },
    Outgoing { addr: Addr, id: u64, text: String },
    Delivered { addr: Addr, id: u64 },
    Timeout { addr: Addr, id: u64 },
    Warning { detail: String },
}

enum Action {
    Discover,
    Send(Addr, String, Option<(String, String)>),
    Stop,
}
struct Request {
    action: Action,
    reply: oneshot::Sender<Result<()>>,
}

#[derive(Clone)]
pub struct Handle {
    addr: Addr,
    tx: mpsc::Sender<Request>,
}
impl Handle {
    pub fn addr(&self) -> Addr {
        self.addr
    }
    async fn request(&self, action: Action) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Request { action, reply })
            .await
            .map_err(|_| Error::Closed)?;
        rx.await.map_err(|_| Error::Closed)?
    }
    pub async fn discover(&self) -> Result<()> {
        self.request(Action::Discover).await
    }
    pub async fn send(&self, to: Addr, text: String) -> Result<()> {
        self.request(Action::Send(to, text, None)).await
    }
    pub async fn send_checked(
        &self,
        to: Addr,
        user: String,
        host: String,
        text: String,
    ) -> Result<()> {
        self.request(Action::Send(to, text, Some((user, host))))
            .await
    }
    pub async fn stop(&self) -> Result<()> {
        self.request(Action::Stop).await
    }
}

struct Pending {
    bytes: Vec<u8>,
    next: Instant,
    retries: u8,
}

pub struct Config {
    pub bind: Addr,
    pub targets: Vec<Addr>,
    pub nick: String,
}
impl Config {
    pub fn lan(nick: String) -> Self {
        Self {
            bind: Addr::new(Ipv4Addr::UNSPECIFIED, PORT),
            targets: vec![Addr::new(Ipv4Addr::BROADCAST, PORT)],
            nick,
        }
    }
    pub fn local(nick: String) -> Self {
        Self {
            bind: Addr::new(Ipv4Addr::LOCALHOST, 0),
            targets: vec![],
            nick,
        }
    }
}

struct Engine {
    socket: UdpSocket,
    codec: Box<dyn Codec>,
    cfg: Config,
    local: HashSet<Addr>,
    peers: HashMap<Addr, (Peer, Instant)>,
    pending: HashMap<(Addr, u64), Pending>,
    seen: HashMap<(Addr, u64), Instant>,
    seq: u32,
    emit: Box<dyn Fn(Event) + Send + Sync>,
}

/// Start listening. Call discover after the consumer is ready for events.
/// The callback should forward events immediately and never block the network task.
pub async fn start(cfg: Config, emit: impl Fn(Event) + Send + Sync + 'static) -> Result<Handle> {
    IpMsg::validate_nick(&cfg.nick)?;
    let name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_default();
    let host = if name.is_empty()
        || name.len() > 63
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        "utalk-pc"
    } else {
        &name
    };
    let codec = IpMsg::new("utalk", host)?;
    start_with(cfg, Box::new(codec), emit).await
}

pub async fn start_with(
    cfg: Config,
    codec: Box<dyn Codec>,
    emit: impl Fn(Event) + Send + Sync + 'static,
) -> Result<Handle> {
    if cfg.targets.iter().any(|a| {
        a.port() == 0
            || a.ip().is_unspecified()
            || a.ip().is_multicast()
            || (cfg.bind.ip().is_loopback() && !a.ip().is_loopback())
    }) {
        return Err(Error::Address);
    }
    let socket = UdpSocket::bind(cfg.bind)
        .await
        .map_err(|e| match e.kind() {
            io::ErrorKind::AddrInUse => Error::Busy,
            _ => Error::Io(e),
        })?;
    socket.set_broadcast(true)?;
    let SocketAddr::V4(addr) = socket.local_addr()? else {
        return Err(Error::Address);
    };
    let mut local = HashSet::from([addr]);
    if addr.ip().is_unspecified() {
        for iface in if_addrs::get_if_addrs()? {
            if let std::net::IpAddr::V4(ip) = iface.ip() {
                local.insert(Addr::new(ip, addr.port()));
            }
        }
    }
    let (tx, rx) = mpsc::channel(64);
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u32;
    let engine = Engine {
        socket,
        codec,
        cfg,
        local,
        peers: HashMap::new(),
        pending: HashMap::new(),
        seen: HashMap::new(),
        seq: seed & 0x7fff_ffff,
        emit: Box::new(emit),
    };
    tokio::spawn(engine.run(rx));
    Ok(Handle { addr, tx })
}

impl Engine {
    fn online(&self, kind: Presence) -> Body {
        Body::Online {
            kind,
            nick: self.cfg.nick.clone(),
            group: "uTalk".into(),
        }
    }
    fn packet(&mut self, body: &Body, charset: Charset) -> Result<(u64, Vec<u8>)> {
        self.seq = (self.seq % 0x7fff_ffff) + 1;
        let id = u64::from(self.seq);
        Ok((id, self.codec.encode(id, body, charset)?))
    }
    async fn announce(&mut self, body: Body) -> Result<()> {
        let (_, bytes) = self.packet(&body, Charset::Gbk)?;
        for addr in &self.cfg.targets {
            self.socket.send_to(&bytes, addr).await?;
        }
        Ok(())
    }
    async fn send(
        &mut self,
        to: Addr,
        text: String,
        expected: Option<(String, String)>,
    ) -> Result<()> {
        let peer = &self.peers.get(&to).ok_or(Error::Offline)?.0;
        if expected.is_some_and(|(user, host)| peer.user != user || peer.host != host) {
            return Err(Error::Offline);
        }
        let charset = peer.charset;
        if self.pending.len() >= 256 {
            return Err(Error::Full);
        }
        let msg = Body::Text {
            content: text.clone(),
            receipt: true,
        };
        let (id, bytes) = self.packet(&msg, charset)?;
        self.socket.send_to(&bytes, to).await?;
        self.pending.insert(
            (to, id),
            Pending {
                bytes,
                next: Instant::now() + RETRY,
                retries: 2,
            },
        );
        (self.emit)(Event::Outgoing { addr: to, id, text });
        Ok(())
    }
    fn update(&mut self, peer: Peer) {
        if self
            .peers
            .get(&peer.addr)
            .is_some_and(|(old, _)| old.user != peer.user || old.host != peer.host)
        {
            self.offline(peer.addr);
            self.seen.retain(|(a, _), _| *a != peer.addr);
        }
        let changed = self.peers.get(&peer.addr).is_none_or(|(p, _)| p != &peer);
        self.peers.insert(peer.addr, (peer.clone(), Instant::now()));
        if changed {
            (self.emit)(Event::Online { peer })
        }
    }
    fn offline(&mut self, addr: Addr) {
        if self.peers.remove(&addr).is_some() {
            (self.emit)(Event::Offline { addr })
        }
        self.pending.retain(|&(to, id), _| {
            if to == addr {
                (self.emit)(Event::Timeout { addr, id });
                false
            } else {
                true
            }
        });
    }
    async fn receive(&mut self, addr: Addr, p: Packet) -> Result<()> {
        if !self.peers.contains_key(&addr) && self.peers.len() >= MAX_PEERS {
            return Ok(());
        }
        let id = p.id;
        match p.body {
            Body::Online { kind, nick, group } => {
                self.update(Peer {
                    addr,
                    nick,
                    user: p.user,
                    host: p.host,
                    group,
                    client: p.client,
                    charset: p.charset,
                });
                if kind == Presence::Entry {
                    let (_, bytes) = self.packet(&self.online(Presence::Answer), Charset::Gbk)?;
                    self.socket.send_to(&bytes, addr).await?;
                }
            }
            Body::GetFile { .. } | Body::Release(_) | Body::Files { .. } => {}
            Body::Exit => self.offline(addr),
            Body::Text { content, receipt } => {
                if let Some((known, last)) = self.peers.get_mut(&addr)
                    && known.user == p.user
                    && known.host == p.host
                {
                    *last = Instant::now()
                } else {
                    self.update(Peer {
                        addr,
                        nick: p.user.clone(),
                        user: p.user,
                        host: p.host,
                        group: String::new(),
                        client: p.client,
                        charset: p.charset,
                    });
                }
                if !self.seen.contains_key(&(addr, id)) {
                    if self.seen.len() >= 16_384 {
                        return Ok(());
                    }
                    self.seen.insert((addr, id), Instant::now());
                    (self.emit)(Event::Incoming {
                        addr,
                        id,
                        text: content,
                    });
                }
                // A lost receipt causes retransmission. ACK every copy, display only once.
                if receipt {
                    let (_, bytes) = self.packet(&Body::Ack(id), Charset::Gbk)?;
                    self.socket.send_to(&bytes, addr).await?;
                }
            }
            Body::Ack(acked) => {
                if self.pending.remove(&(addr, acked)).is_some() {
                    if let Some((_, last)) = self.peers.get_mut(&addr) {
                        *last = Instant::now()
                    }
                    (self.emit)(Event::Delivered { addr, id: acked });
                }
            }
        }
        Ok(())
    }
    async fn maintain(&mut self) {
        let now = Instant::now();
        self.seen
            .retain(|_, t| now.duration_since(*t) < Duration::from_secs(120));
        let stale: Vec<_> = self
            .peers
            .iter()
            .filter_map(|(&addr, (_, last))| {
                (now.duration_since(*last) > REFRESH * 3 + Duration::from_secs(10)).then_some(addr)
            })
            .collect();
        for addr in stale {
            self.offline(addr)
        }
        let mut failed = vec![];
        for (&key, p) in &mut self.pending {
            if p.next > now {
                continue;
            }
            if p.retries == 0 || self.socket.send_to(&p.bytes, key.0).await.is_err() {
                failed.push(key);
            } else {
                p.retries -= 1;
                p.next = now + RETRY;
            }
        }
        for (addr, id) in failed {
            self.pending.remove(&(addr, id));
            (self.emit)(Event::Timeout { addr, id });
        }
    }
    async fn run(mut self, mut rx: mpsc::Receiver<Request>) {
        let mut ticker = interval(Duration::from_millis(100));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut next_refresh = Instant::now() + REFRESH;
        let mut buf = [0u8; MAX_PACKET + 1];
        let stop = loop {
            tokio::select! {
                req=rx.recv()=>{
                    let Some(Request{action,reply})=req else{break None};
                    let result=match action {
                        Action::Discover=>self.announce(self.online(Presence::Entry)).await,
                        Action::Send(to,text,expected)=>self.send(to,text,expected).await,
                        Action::Stop=>break Some(reply)
                    };
                    let _=reply.send(result);
                }
                result=self.socket.recv_from(&mut buf)=>{
                    match result{
                        Ok((n,SocketAddr::V4(addr))) if !self.local.contains(&addr) && addr.port()!=0 && !addr.ip().is_unspecified() && !addr.ip().is_multicast() && !addr.ip().is_broadcast()=>{
                            if let Ok(p)=self.codec.decode(&buf[..n]) && let Err(e)=self.receive(addr,p).await {
                                (self.emit)(Event::Warning{detail:e.to_string()})
                            }
                        }
                        Err(e) if e.kind()!=io::ErrorKind::ConnectionReset=>{
                            (self.emit)(Event::Warning{detail:e.to_string()});
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                        _=>{}
                    }
                }
                _=ticker.tick()=>{
                    self.maintain().await;
                    if Instant::now()>=next_refresh{
                        next_refresh=Instant::now()+REFRESH;
                        if let Err(e)=self.announce(self.online(Presence::Entry)).await{
                            (self.emit)(Event::Warning{detail:e.to_string()})
                        }
                    }
                }
            }
        };
        let result = self.announce(Body::Exit).await;
        drop(self);
        if let Some(reply) = stop {
            let _ = reply.send(result);
        }
    }
}
