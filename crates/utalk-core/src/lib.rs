//! Shared UDP state machine. One task owns the socket, sequence IDs and retries.
pub mod diagnostics;
use diagnostics::Signal;
mod bandwidth;
pub use bandwidth::TransferLimits;
mod folders;
pub mod network;
mod nwt_folders;
mod resume;
pub use folders::Folder;
mod nwt;
mod nwt_codec;
mod nwt_directory;
mod nwt_streams;
mod nwt_text;
pub mod rooms;
pub mod secure;
mod streams;
pub fn publish_download(
    tmp: tempfile::TempPath,
    name: &str,
) -> std::io::Result<std::path::PathBuf> {
    streams::publish(tmp, name, transfer::Conflict::Rename)
}
mod transfer;
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use thiserror::Error;
use tokio::{
    net::{TcpListener, UdpSocket},
    sync::{mpsc, oneshot},
    time::{Instant, interval},
};
pub use transfer::{
    CheckedOffer, FileSnapshot, GroupPlan, GroupShare, GroupTarget, Stage, Transfer,
};
use utalk_protocol::{Body, Codec, IpMsg, MAX_PACKET, Packet, Presence};
pub use utalk_protocol::{Charset, Client, Quote, encodable};

type Addr = SocketAddrV4;
pub const PORT: u16 = 2425;
const RETRY: Duration = Duration::from_millis(800);
const REFRESH: Duration = Duration::from_secs(90);
const MAX_PEERS: usize = 2048;

#[derive(Debug, Error)]
pub enum Error {
    #[error("UDP 端口已被占用。请关闭占用端口的程序，或使用本机测试。")]
    Busy,
    #[error("设备身份已变化，请重新核对指纹")]
    Identity,
    #[error("{0}")]
    Room(&'static str),
    #[error("请选择非空的普通文件")]
    File,
    #[error("{0}")]
    Folder(&'static str),
    #[error("文件服务未启用或传输任务过多")]
    Capacity,
    #[error("此传输已处理或失效")]
    Inactive,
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

/// Self-reported Classic metadata. It never grants online or sending capabilities.
#[derive(Clone, Debug, Default, Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct NativeInfo {
    pub signature: String,
    #[serde(skip_deserializing)]
    pub folder_port: Option<u16>,
    // A dual-stack peer keeps encrypted direct messaging. Its Classic
    // transfer endpoints are usable only within a validated group.
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub group_port: Option<u16>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub group_folder_port: Option<u16>,
    pub groups: bool,
    pub status: Option<NativeStatus>,
    pub custom_avatar: bool,
    #[serde(skip)]
    pub(crate) avatar: Option<(u64, [u8; 16])>,
}

#[derive(Clone, Copy, Debug, Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum NativeStatus {
    Available,
    Busy,
    Meeting,
    Away,
}

#[derive(Clone, Debug, Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct Peer {
    #[serde(default)]
    pub discovery_only: bool,
    /// Unverified, for the local address book only. Never a trust or routing key.
    #[serde(default)]
    pub nwt_uid: Option<String>,
    #[serde(default)]
    pub native_profile: bool,
    #[serde(default)]
    pub native_info: NativeInfo,
    /// The live ENet session advertised direct text. Do not infer file support.
    #[serde(default)]
    pub native_chat: bool,
    /// Live Classic TCP capability. The engine always resolves this from its own session.
    #[serde(default)]
    pub native_file_port: Option<u16>,
    /// The journal selected the native thread key before IPMsg was available.
    #[serde(default)]
    pub nwt_thread: bool,
    pub addr: Addr,
    pub nick: String,
    pub host: String,
    pub user: String,
    pub group: String,
    pub client: Client,
    pub charset: Charset,
    #[serde(default)]
    pub clipboard: bool,
    #[serde(default)]
    pub replies: bool,
    #[serde(default)]
    pub folders: bool,
    #[serde(default)]
    pub resume: bool,
    #[serde(default)]
    pub node: Option<String>,
    #[serde(default)]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub changed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Event {
    Space(Box<rooms::Update>),
    Online {
        peer: Peer,
    },
    Offline {
        addr: Addr,
        /// Last observation (Unix milliseconds), excluding the expiry grace period.
        last_seen: i64,
    },
    Incoming {
        /// Position in the source document, including image slots.
        #[serde(skip)]
        segment: u16,
        /// Classic direct document UUID, independent of the receipt counter.
        document: Option<String>,
        addr: Addr,
        id: u64,
        text: String,
    },
    Reply {
        /// Classic direct document UUID, independent of the receipt counter.
        document: Option<String>,
        addr: Addr,
        id: u64,
        text: String,
        quote: Quote,
        outgoing: bool,
    },
    Outgoing {
        /// Classic direct document UUID, independent of the receipt counter.
        document: Option<String>,
        addr: Addr,
        id: u64,
        text: String,
    },
    Delivered {
        addr: Addr,
        id: u64,
    },
    Timeout {
        addr: Addr,
        id: u64,
    },
    Transfer {
        item: Transfer,
    },
    Warning {
        detail: String,
    },
}

#[derive(Clone, Default)]
struct OwnCard {
    signature: String,
    status: u8,
    image: Option<(u64, [u8; 16], Arc<Vec<u8>>)>,
}
enum Action {
    CheckMove(Addr, Addr, String),
    Profile(OwnCard),
    Trace(bool),
    Inspect(oneshot::Sender<diagnostics::Snapshot>),
    NativeAvatar(Addr, String, oneshot::Sender<nwt::AvatarSource>),
    Policy(secure::Policy),
    Space(Box<rooms::Command>),
    Discover,
    Targets(Vec<Addr>, Option<String>),
    NativeRich(Addr, String, Vec<transfer::native::Prepared>),
    NativeText(Addr, String, String, Option<Quote>),
    Send(Addr, String, Option<(String, String)>, Option<Quote>),
    Offer(Addr, String, String, Box<transfer::Source>),
    OfferFolder(Addr, Option<String>, Box<Folder>, uuid::Uuid),
    NativeOffer(Addr, String, Box<transfer::Source>, Option<[u8; 16]>),
    ReceiveImage(String, String, std::path::PathBuf, u64),
    Limits(TransferLimits),
    Pause(String, bool),
    Tune(String, Option<u32>, bool),
    Accept(
        String,
        std::path::PathBuf,
        Option<String>,
        transfer::Conflict,
    ),
    Cancel(String),
    PlanGroup(Box<(rooms::Post, CheckedOffer)>, bool, bool),
    SendGroup(Box<(GroupTarget, CheckedOffer)>),
    GroupEndpoint(String, String, bool, oneshot::Sender<Addr>),
    RetryGroup(Box<Transfer>, bool),
    Stop,
}
struct Request {
    expected: Option<Option<String>>,
    action: Action,
    reply: oneshot::Sender<Result<()>>,
    receipt: Option<oneshot::Sender<()>>,
}

#[derive(Clone)]
pub struct Handle {
    nwt: Arc<AtomicBool>,
    profiles: Arc<AtomicBool>,
    expected: Option<Option<String>>,
    addr: Addr,
    files: bool,
    faulty: Arc<AtomicBool>,
    tx: mpsc::Sender<Request>,
}
impl Handle {
    pub fn same_session(&self, other: &Self) -> bool {
        self.tx.same_channel(&other.tx)
    }
    pub fn nwt_profiles(&self) -> bool {
        !self.tx.is_closed() && self.profiles.load(Ordering::Relaxed)
    }
    pub fn nwt_enabled(&self) -> bool {
        !self.tx.is_closed() && self.nwt.load(Ordering::Relaxed)
    }
    pub fn files_enabled(&self) -> bool {
        self.files
    }
    pub fn needs_rebind(&self) -> bool {
        self.tx.is_closed() || self.faulty.load(Ordering::Relaxed)
    }
    pub async fn set_targets(&self, targets: Vec<Addr>) -> Result<()> {
        check_targets(self.addr, &targets)?;
        self.request(Action::Targets(targets, None)).await
    }
    /// Apply both changes in order. Peers removed from the target set must no
    /// longer receive profile changes, even if the same save changed both.
    pub async fn set_discovery(&self, targets: Vec<Addr>, department: String) -> Result<()> {
        check_targets(self.addr, &targets)?;
        let department = network::department(&department).map_err(Error::Room)?;
        self.request(Action::Targets(targets, Some(department)))
            .await
    }
    pub fn addr(&self) -> Addr {
        self.addr
    }
    async fn request(&self, action: Action) -> Result<()> {
        self.submit(action, None).await
    }
    async fn submit(&self, action: Action, receipt: Option<oneshot::Sender<()>>) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Request {
                action,
                reply,
                receipt,
                expected: self.expected.clone(),
            })
            .await
            .map_err(|_| Error::Closed)?;
        rx.await.map_err(|_| Error::Closed)?
    }
    /// Check liveness and address ownership without sending any network data.
    /// A Classic UID is self-reported, so local confirmation is still required.
    pub async fn check_native_move(&self, old: Addr, current: Addr, uid: String) -> Result<()> {
        self.request(Action::CheckMove(old, current, uid)).await
    }
    pub async fn discover(&self) -> Result<()> {
        self.request(Action::Discover).await
    }
    pub async fn send(&self, to: Addr, text: String) -> Result<()> {
        self.request(Action::Send(to, text, None, None)).await
    }
    /// Use the same live route and identity checks for typing, quoting and forwarding.
    pub async fn text_for(&self, peer: &Peer, text: String, quote: Option<Quote>) -> Result<()> {
        self.send_text(peer, text, quote, None).await
    }

    /// Observe this specific packet, even when identical texts are sent concurrently.
    /// The channel closes without a value on timeout, disconnection or shutdown.
    pub async fn tracked_text_for(
        &self,
        peer: &Peer,
        text: String,
        quote: Option<Quote>,
    ) -> Result<oneshot::Receiver<()>> {
        let (tx, rx) = oneshot::channel();
        self.send_text(peer, text, quote, Some(tx)).await?;
        Ok(rx)
    }

    async fn send_text(
        &self,
        peer: &Peer,
        text: String,
        quote: Option<Quote>,
        receipt: Option<oneshot::Sender<()>>,
    ) -> Result<()> {
        let action = if peer.native_chat {
            let uid = peer.nwt_uid.clone().ok_or(Error::Offline)?;
            Action::NativeText(peer.addr, uid, text, quote)
        } else {
            Action::Send(
                peer.addr,
                text,
                Some((peer.user.clone(), peer.host.clone())),
                quote,
            )
        };
        self.expecting(peer.fingerprint.clone())
            .submit(action, receipt)
            .await
    }

    /// Bind native sends to the device selected by the user, even on a reused IP.
    pub async fn native_text(
        &self,
        to: Addr,
        uid: String,
        text: String,
        quote: Option<Quote>,
    ) -> Result<()> {
        self.request(Action::NativeText(to, uid, text, quote)).await
    }

    pub async fn send_checked(
        &self,
        to: Addr,
        user: String,
        host: String,
        text: String,
    ) -> Result<()> {
        self.request(Action::Send(to, text, Some((user, host)), None))
            .await
    }
    pub async fn reply(
        &self,
        to: Addr,
        user: String,
        host: String,
        text: String,
        quote: Quote,
    ) -> Result<()> {
        self.request(Action::Send(to, text, Some((user, host)), Some(quote)))
            .await
    }
    pub async fn stop(&self) -> Result<()> {
        self.request(Action::Stop).await
    }
}

struct Pending {
    receipt: Option<oneshot::Sender<()>>,
    native: bool,
    task: Option<tokio::task::AbortHandle>,
    room: Option<(String, String)>,
    bytes: Vec<u8>,
    next: Instant,
    retries: u8,
}

#[derive(Clone)]
pub struct Config {
    pub nwt: bool,
    pub department: String,
    pub bind: Addr,
    pub targets: Vec<Addr>,
    pub nick: String,
}
impl Config {
    pub fn validate_nick(nick: &str) -> Result<()> {
        IpMsg::validate_nick(nick)?;
        Ok(())
    }
    pub fn lan(nick: String) -> Self {
        Self {
            nwt: false,
            department: String::new(),
            bind: Addr::new(Ipv4Addr::UNSPECIFIED, PORT),
            targets: vec![Addr::new(Ipv4Addr::BROADCAST, PORT)],
            nick,
        }
    }
    pub fn local(nick: String) -> Self {
        Self {
            nwt: false,
            department: String::new(),
            bind: Addr::new(Ipv4Addr::LOCALHOST, 0),
            targets: vec![],
            nick,
        }
    }
}

struct Engine {
    card: OwnCard,
    recovery: nwt::Recovery,
    diagnostics: diagnostics::History,
    next_cleanup: Instant,
    native: Option<nwt::Discovery>,
    identity: Option<secure::Identity>,
    policy: secure::Policy,
    secure_jobs: tokio::task::JoinSet<secure::Job>,
    rooms: rooms::Book,
    roster_retry: HashMap<String, (Instant, u8)>,
    room_files: HashMap<String, (String, String)>,
    posts: HashMap<(String, String, String), Instant>,
    // The native directory uses a logical peer address even without IPMsg.
    port: u16,
    socket: Option<UdpSocket>,
    faulty: Arc<AtomicBool>,
    pool: transfer::Pool,
    codec: Arc<dyn Codec>,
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
    start_with(cfg, Box::new(identity()?), emit).await
}
pub async fn start_with_files(
    cfg: Config,
    emit: impl Fn(Event) + Send + Sync + 'static,
) -> Result<Handle> {
    launch(cfg, None, None, Services::Standard, emit).await
}
// Use the same machine name for the IPMsg login and host. Never substitute
// the Windows account name. A personal nickname only affects display fields.
fn machine_name() -> Option<String> {
    let name = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME"));
    #[cfg(target_os = "linux")]
    let name = name.or_else(|_| std::fs::read_to_string("/proc/sys/kernel/hostname"));
    valid_machine_name(name.ok()?.trim()).map(str::to_owned)
}

fn valid_machine_name(name: &str) -> Option<&str> {
    (!name.is_empty()
        && name.chars().count() <= 63
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || "-_.".contains(c))
        && encodable(name, Charset::Gbk))
    .then_some(name)
}

fn nickname_for(device: Option<&str>) -> String {
    device.unwrap_or("uTalk").chars().take(24).collect()
}

/// Default display name for both the desktop app and the CLI.
pub fn device_nickname() -> String {
    nickname_for(machine_name().as_deref())
}

fn identity() -> Result<IpMsg> {
    let name = machine_name();
    Ok(match name.as_deref() {
        Some(device) => IpMsg::new(device, device)?,
        None => IpMsg::new("utalk", "utalk-pc")?,
    })
}
// Windows can reserve different ranges of more than 100 ports for UDP and
// TCP. Its ephemeral TCP allocator often walks that range sequentially.
// Alternate which socket gets an OS-selected port after a collision.
async fn reserve_pair(
    bind: Addr,
    mut bind_udp: impl AsyncFnMut(SocketAddr) -> io::Result<UdpSocket>,
) -> io::Result<(UdpSocket, TcpListener)> {
    debug_assert_eq!(bind.port(), 0);
    // On Windows, several adjacent reservations can exceed 800 ports
    // in one protocol alone. Only spend the extra attempts on collisions
    // with an already bound socket, never when port 0 itself is denied.
    let mut tries = if cfg!(windows) { 2048 } else { 32 };
    let mut allocation_failures = 0;
    loop {
        let mut allocated = false;
        let attempt: io::Result<_> = async {
            if tries % 2 == 0 {
                let tcp = TcpListener::bind(bind).await?;
                allocated = true;
                let udp = bind_udp(tcp.local_addr()?).await?;
                Ok((udp, tcp))
            } else {
                let udp = bind_udp(bind.into()).await?;
                allocated = true;
                let tcp = TcpListener::bind(udp.local_addr()?).await?;
                Ok((udp, tcp))
            }
        }
        .await;
        let error = match attempt {
            Ok(pair) => return Ok(pair),
            Err(e) => e,
        };
        if !allocated {
            allocation_failures += 1;
        }
        tries -= 1;
        if tries == 0
            || allocation_failures >= 32
            || !matches!(
                error.kind(),
                io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
            )
        {
            return Err(error);
        }
        if tries % 32 == 0 {
            tokio::task::yield_now().await;
        }
    }
}

enum Services {
    Standard,
    Secure(secure::Identity, secure::Policy),
    NativeOnly(secure::Policy),
    #[cfg(test)]
    ClassicFixture,
}

// A loopback-only fixture that speaks the Classic wire format without
// advertising any uTalk extension or binding an IPMsg endpoint.
#[cfg(test)]
async fn start_classic_fixture(
    cfg: Config,
    book: rooms::Book,
    emit: impl Fn(Event) + Send + Sync + 'static,
) -> Result<Handle> {
    assert!(cfg.bind.ip().is_loopback() && cfg.targets.iter().all(|t| t.ip().is_loopback()));
    launch(cfg, None, Some(book), Services::ClassicFixture, emit).await
}

/// Classic discovery and direct sessions without binding or sending to IPMsg.
/// The logical port is still part of the local conversation key.
pub async fn start_native_only(
    cfg: Config,
    book: rooms::Book,
    policy: secure::Policy,
    emit: impl Fn(Event) + Send + Sync + 'static,
) -> Result<Handle> {
    if !cfg.nwt
        || !utalk_protocol::valid_id(&book.me)
        || cfg.bind.port() == 0
        || (cfg.bind.port() != PORT && !cfg.bind.ip().is_loopback())
    {
        return Err(Error::Address);
    }
    if policy.require_secure {
        return Err(Error::Room("仅加密模式不允许内网通原生连接"));
    }
    launch(cfg, None, Some(book), Services::NativeOnly(policy), emit).await
}

async fn launch(
    cfg: Config,
    codec: Option<Box<dyn Codec>>,
    seed: Option<rooms::Book>,
    services: Services,
    emit: impl Fn(Event) + Send + Sync + 'static,
) -> Result<Handle> {
    Config::validate_nick(&cfg.nick)?;
    check_targets(cfg.bind, &cfg.targets)?;
    let (key, policy, role) = match services {
        Services::Standard => (None, secure::Policy::default(), nwt::Role::Legacy),
        Services::Secure(id, policy) => (Some(id), policy, nwt::Role::GroupPeer),
        Services::NativeOnly(policy) => (None, policy, nwt::Role::Standalone),
        #[cfg(test)]
        Services::ClassicFixture => (None, secure::Policy::default(), nwt::Role::ClassicFixture),
    };
    let native_only = role.native_only();
    let (socket, reserved) = if native_only {
        (None, None)
    } else if codec.is_none() && cfg.bind.port() == 0 {
        let (udp, tcp) = reserve_pair(cfg.bind, UdpSocket::bind).await?;
        (Some(udp), Some(tcp))
    } else {
        let udp = UdpSocket::bind(cfg.bind)
            .await
            .map_err(|e| match e.kind() {
                io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
                    if cfg.bind.port() == PORT && key.is_some() =>
                {
                    Error::Room("无法监听 UDP 2425，请检查端口占用或使用仅内网通原生模式")
                }
                io::ErrorKind::AddrInUse => Error::Busy,
                _ => Error::Io(e),
            })?;
        (Some(udp), None)
    };
    let addr = if let Some(s) = &socket {
        s.set_broadcast(true)?;
        let SocketAddr::V4(local) = s.local_addr()? else {
            return Err(Error::Address);
        };
        local
    } else {
        cfg.bind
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
    let sequence = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u32;
    let mut pool = transfer::Pool::default();
    let codec: Box<dyn Codec> = if native_only {
        Box::new(identity()?)
    } else if let Some(codec) = codec {
        codec
    } else {
        let codec = identity()?.with_node(seed.as_ref().map(|s| s.me.clone()))?;
        let codec = if let Some(id) = &key {
            codec.with_key(id.public())
        } else {
            codec
        };
        let listener = match reserved {
            Some(l) => Ok(l),
            None => tokio::net::TcpListener::bind(addr).await,
        };
        match listener {
            Ok(listener) => {
                pool.listener = Some(listener);
                Box::new(codec.enable_transfers())
            }
            Err(e)
                if key.is_some()
                    && addr.port() == PORT
                    && matches!(
                        e.kind(),
                        io::ErrorKind::PermissionDenied | io::ErrorKind::AddrInUse
                    ) =>
            {
                return Err(Error::Room(
                    "无法监听 TCP 2425，请检查端口占用或使用仅内网通原生模式",
                ));
            }
            Err(e) if key.is_some() => return Err(e.into()),
            Err(e) => {
                emit(Event::Warning {
                    detail: format!("TCP 文件端口不可用，仅支持文字。{e}"),
                });
                Box::new(codec)
            }
        }
    };
    let files = pool.listener.is_some();
    let faulty = Arc::new(AtomicBool::new(false));

    let recovery = nwt::Recovery::new(seed.as_ref().map(|s| s.me.clone()), role);
    let nwt = recovery.enabled.clone();
    let profiles = recovery.active.clone();
    let mut engine = Engine {
        card: OwnCard::default(),
        native: None,
        recovery,
        diagnostics: Default::default(),
        next_cleanup: Instant::now(),
        identity: key,
        policy,
        port: addr.port(),
        secure_jobs: Default::default(),
        rooms: seed.unwrap_or_default().reset_native(),
        roster_retry: HashMap::new(),
        posts: HashMap::new(),
        room_files: HashMap::new(),
        faulty: faulty.clone(),
        pool,
        socket,
        codec: codec.into(),
        cfg,
        local,
        peers: HashMap::new(),
        pending: HashMap::new(),
        seen: HashMap::new(),
        seq: sequence & 0x7fff_ffff,
        emit: Box::new(emit),
    };
    engine.ensure_directory().await;
    if native_only && !profiles.load(Ordering::Relaxed) {
        return Err(Error::Room(if engine.native.is_none() {
            "无法监听 UDP 9011，请检查内网通是否占用此端口或切换网卡"
        } else {
            "内网通原生会话未就绪，请检查 UDP 9012 和文件 TCP 端口"
        }));
    }
    tokio::spawn(engine.run(rx));
    Ok(Handle {
        nwt,
        profiles,
        expected: None,
        addr,
        files,
        tx,
        faulty,
    })
}

fn check_targets(bind: Addr, targets: &[Addr]) -> Result<()> {
    if targets.iter().any(|a| {
        a.port() == 0
            || a.ip().is_unspecified()
            || a.ip().is_multicast()
            || (bind.ip().is_loopback() && !a.ip().is_loopback())
    }) {
        return Err(Error::Address);
    }
    Ok(())
}

pub async fn start_with(
    cfg: Config,
    codec: Box<dyn Codec>,
    emit: impl Fn(Event) + Send + Sync + 'static,
) -> Result<Handle> {
    launch(cfg, Some(codec), None, Services::Standard, emit).await
}

impl Engine {
    fn online(&self, kind: Presence) -> Body {
        Body::Online {
            kind,
            nick: self.cfg.nick.clone(),
            group: if self.cfg.department.is_empty() {
                "uTalk".into()
            } else {
                self.cfg.department.clone()
            },
        }
    }
    fn next_packet_id(&mut self) -> u64 {
        self.seq = (self.seq % 0x7fff_ffff) + 1;
        u64::from(self.seq)
    }
    fn packet(&mut self, body: &Body, charset: Charset) -> Result<(u64, Vec<u8>)> {
        let id = self.next_packet_id();
        Ok((id, self.codec.encode(id, body, charset)?))
    }
    fn ipmsg(&self) -> Result<&UdpSocket> {
        self.socket.as_ref().ok_or(Error::Inactive)
    }
    async fn announce(&mut self, body: Body) -> Result<()> {
        if matches!(
            body,
            Body::Online {
                kind: Presence::Entry,
                ..
            }
        ) && !self.policy.require_secure
            && let Some(native) = &mut self.native
            && let Err(e) = native.announce(&self.cfg.targets).await
        {
            self.diagnostics.record(Signal::AnnouncementFailed);
            (self.emit)(Event::Warning {
                detail: format!("内网通发现发送失败。{e}"),
            });
        }
        if self.socket.is_none() {
            return Ok(());
        }
        let (_, bytes) = self.packet(&body, Charset::Gbk)?;
        let mut failed = Vec::new();
        for addr in &self.cfg.targets {
            if let Err(error) = self.ipmsg()?.send_to(&bytes, addr).await {
                failed.push((*addr, error));
            }
        }
        if let Some((addr, error)) = failed.first() {
            let detail = format!(
                "{} 个发现地址发送失败，首个为 {addr}。{error}",
                failed.len()
            );
            if failed.len() == self.cfg.targets.len() {
                self.faulty.store(true, Ordering::Relaxed);
                return Err(io::Error::new(error.kind(), detail).into());
            }
            (self.emit)(Event::Warning { detail });
        }
        Ok(())
    }
    fn track(&mut self, addr: Addr, id: u64, receipt: Option<oneshot::Sender<()>>) {
        if receipt.is_some()
            && let Some(pending) = self.pending.get_mut(&(addr, id))
        {
            pending.receipt = receipt;
        }
    }
    fn acknowledge(&mut self, addr: Addr, id: u64) {
        if let Some(tx) = self.pending.remove(&(addr, id)).and_then(|p| p.receipt) {
            let _ = tx.send(());
        }
    }

    async fn send(
        &mut self,
        to: Addr,
        text: String,
        expected: Option<(String, String)>,
        quote: Option<Quote>,
    ) -> Result<u64> {
        let peer = &self.peers.get(&to).ok_or(Error::Offline)?.0;
        if expected.is_none()
            && peer.native_chat
            && let Some(uid) = peer.nwt_uid.clone()
        {
            return self.send_native(to, &uid, text, quote);
        }
        if expected.is_some_and(|(user, host)| peer.user != user || peer.host != host) {
            return Err(Error::Offline);
        }
        let charset = peer.charset;
        if let Some(quote) = quote {
            if text.trim().is_empty() {
                return Err(utalk_protocol::Error::Invalid.into());
            }
            let msg = if peer.replies && charset == Charset::Utf8 {
                Body::Reply {
                    content: text.clone(),
                    quote: quote.clone(),
                    receipt: true,
                }
            } else {
                Body::Text {
                    content: quote.plain(&text),
                    receipt: true,
                }
            };
            let id = self.send_packet(to, &msg, charset).await?;
            (self.emit)(Event::Reply {
                document: None,
                addr: to,
                id,
                text,
                quote,
                outgoing: true,
            });
            return Ok(id);
        }
        let msg = Body::Text {
            content: text.clone(),
            receipt: true,
        };
        let id = self.send_packet(to, &msg, charset).await?;
        (self.emit)(Event::Outgoing {
            document: None,
            addr: to,
            id,
            text,
        });
        Ok(id)
    }
    async fn send_packet(&mut self, to: Addr, msg: &Body, charset: Charset) -> Result<u64> {
        if self.pending.len() >= 256 {
            return Err(Error::Full);
        }
        let (id, bytes) = self.packet(msg, charset)?;
        self.dispatch(to, id, bytes).await?;
        Ok(id)
    }
    async fn dispatch(&mut self, to: Addr, id: u64, bytes: Vec<u8>) -> Result<()> {
        let task = self.transmit(to, Some(id), &bytes).await?;
        self.pending.insert(
            (to, id),
            Pending {
                receipt: None,
                native: false,
                task,
                bytes,
                next: Instant::now() + RETRY,
                retries: 2,
                room: None,
            },
        );
        Ok(())
    }
    fn update(&mut self, peer: Peer) {
        if let Some(uid) = &peer.nwt_uid
            && let Some(addr) = self.peers.values().find_map(|(p, _)| {
                (p.addr != peer.addr
                    && p.nwt_uid.as_ref() == Some(uid)
                    && (p.discovery_only || !peer.discovery_only))
                    .then_some(p.addr)
            })
        {
            self.offline(addr);
        }
        if peer.fingerprint.is_some()
            && let Some(addr) = self.peers.values().find_map(|(p, _)| {
                (p.addr != peer.addr && p.fingerprint == peer.fingerprint).then_some(p.addr)
            })
        {
            self.offline(addr);
        }
        if self.peers.get(&peer.addr).is_some_and(|(old, _)| {
            // An IPMsg introduction can add files to an existing ENet chat.
            // Do not terminate pending native receipts on this same-device upgrade.
            let upgrade = old.discovery_only
                && old.native_chat
                && peer.native_chat
                && old.nwt_uid.is_some()
                && old.nwt_uid == peer.nwt_uid;
            (!upgrade && (old.user != peer.user || old.host != peer.host))
                || (old.nwt_uid.is_some() && peer.nwt_uid.is_some() && old.nwt_uid != peer.nwt_uid)
                || old.node != peer.node
                || old.fingerprint != peer.fingerprint
                || old.changed != peer.changed
        }) {
            self.offline(peer.addr);
            self.seen.retain(|(a, _), _| *a != peer.addr);
        }
        let changed = self.peers.get(&peer.addr).is_none_or(|(p, _)| p != &peer);
        self.peers.insert(peer.addr, (peer.clone(), Instant::now()));
        if changed {
            if peer.changed {
                (self.emit)(Event::Warning {
                    detail: format!("{} 的身份已变化，已暂停收发，请核对设备指纹。", peer.nick),
                });
            }
            (self.emit)(Event::Online { peer })
        }
    }
    fn offline(&mut self, addr: Addr) {
        self.classic_lost(Some(addr));
        self.stop_native_files(Some(addr));
        self.forget_group_peer(addr);
        self.peer_left(addr);
        if let Some((_, last)) = self.peers.remove(&addr) {
            let last_seen = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .saturating_sub(last.elapsed())
                .as_millis() as i64;
            (self.emit)(Event::Offline { addr, last_seen })
        }
        self.pending.retain(|&(to, id), pending| {
            if to == addr {
                if let Some(t) = &pending.task {
                    t.abort()
                }
                (self.emit)(Event::Timeout { addr, id });
                false
            } else {
                true
            }
        });
    }
    async fn receive(&mut self, addr: Addr, p: Packet, authenticated: bool) -> Result<()> {
        if !authenticated
            && !matches!(p.body, Body::Online { .. } | Body::Exit)
            && (self.policy.require_secure
                || self
                    .peers
                    .get(&addr)
                    .is_some_and(|(peer, _)| peer.changed || peer.fingerprint.is_some())
                || self
                    .policy
                    .blocked
                    .iter()
                    .chain(&self.policy.trusted)
                    .any(|b| b.addr == addr || (b.user == p.user && b.host == p.host)))
        {
            return Ok(());
        }
        if !self.peers.contains_key(&addr) && self.peers.len() >= MAX_PEERS {
            return Ok(());
        }
        let id = p.id;
        match p.body {
            Body::Space { data, file } => {
                if self.peers.get(&addr).is_some_and(|(peer, _)| {
                    peer.user == p.user && peer.host == p.host && peer.node.is_some()
                }) {
                    self.receive_space(addr, id, data, file).await?;
                }
            }
            Body::Online { kind, nick, group } => {
                let sync = p.node.is_some()
                    && (kind == Presence::Entry
                        || self
                            .peers
                            .get(&addr)
                            .is_none_or(|(old, _)| old.node != p.node));
                let mut peer = Peer {
                    addr,
                    nick,
                    user: p.user,
                    host: p.host,
                    group,
                    client: p.client,
                    charset: p.charset,
                    clipboard: p.clipboard,
                    replies: p.replies,
                    folders: self.identity.is_some() && p.folders,
                    resume: self.identity.is_some() && p.resume,
                    node: p.node,
                    fingerprint: if self.identity.is_some() {
                        p.fingerprint
                    } else {
                        None
                    },
                    changed: false,
                    discovery_only: false,
                    nwt_uid: p.nwt_uid,
                    native_profile: false,
                    native_info: Default::default(),
                    native_chat: false,
                    native_file_port: None,
                    nwt_thread: false,
                };
                self.merge_nwt(&mut peer);
                if self.policy.blocked(&peer) {
                    self.offline(addr);
                    return Ok(());
                }
                peer.changed = self.policy.changed(&peer);
                let sync = sync && !peer.changed;
                self.update(peer);
                if kind == Presence::Entry {
                    let (_, bytes) = self.packet(&self.online(Presence::Answer), Charset::Gbk)?;
                    self.ipmsg()?.send_to(&bytes, addr).await?;
                }
                if sync {
                    self.probe_group_peer(addr).await;
                    self.sync_rooms(addr).await;
                }
            }
            Body::GetFile { .. } => {}
            Body::RejectFile { packet, file } => {
                if self.peers.get(&addr).is_some_and(|(peer, _)| {
                    peer.client == Client::Nwt && peer.user == p.user && peer.host == p.host
                }) {
                    self.terminate_legacy(
                        |t| {
                            t.outgoing
                                && t.stage != Stage::Queued
                                && t.addr == addr
                                && t.packet == packet
                                && t.file.id == file
                        },
                        Stage::Rejected,
                    );
                }
            }
            Body::Release(packet) => {
                if self
                    .peers
                    .get(&addr)
                    .is_some_and(|(peer, _)| peer.user == p.user && peer.host == p.host)
                {
                    self.terminate_legacy(
                        |t| {
                            t.outgoing
                                && t.stage != Stage::Queued
                                && t.addr == addr
                                && t.packet == packet
                        },
                        Stage::Rejected,
                    );
                }
            }
            Body::Exit => {
                if let Some((known, last)) = self.peers.get_mut(&addr)
                    && !known.discovery_only
                    && known.user == p.user
                    && known.host == p.host
                {
                    *last = Instant::now();
                    self.legacy_departure(addr);
                }
            }
            body @ (Body::Text { .. } | Body::Reply { .. } | Body::Files { .. }) => {
                let mut reply = None;
                let (content, receipt, files) = match body {
                    Body::Reply {
                        content,
                        receipt,
                        quote,
                    } => {
                        let text = if self.peers.get(&addr).is_some_and(|(peer, _)| {
                            peer.replies && peer.user == p.user && peer.host == p.host
                        }) {
                            reply = Some(quote);
                            content
                        } else {
                            quote.plain(&content)
                        };
                        (text, receipt, vec![])
                    }
                    Body::Text { content, receipt } => (content, receipt, vec![]),
                    Body::Files {
                        content,
                        receipt,
                        files,
                    } => (content, receipt, files),
                    _ => unreachable!(),
                };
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
                        clipboard: false,
                        replies: false,
                        folders: false,
                        resume: false,
                        node: None,
                        fingerprint: None,
                        changed: false,
                        discovery_only: false,
                        nwt_uid: None,
                        native_profile: false,
                        native_info: Default::default(),
                        native_chat: false,
                        native_file_port: None,
                        nwt_thread: false,
                    });
                }
                if !self.seen.contains_key(&(addr, id)) {
                    if self.seen.len() >= 16_384 {
                        return Err(Error::Full);
                    }
                    if !files.is_empty()
                        && (!self.pool.can_add(files.len()) || files.iter().any(|f| f.size == 0))
                    {
                        let (_, bytes) = self.packet(&Body::Release(id), Charset::Gbk)?;
                        self.transmit(addr, None, &bytes).await?;
                        return Ok(());
                    }
                    self.seen.insert((addr, id), Instant::now());
                    let folder = authenticated
                        && files.len() == 1
                        && !files[0].image
                        && content == transfer::FOLDER_MARKER
                        && self.peers[&addr].0.folders;
                    if let Some(quote) = reply {
                        (self.emit)(Event::Reply {
                            document: None,
                            addr,
                            id,
                            text: content,
                            quote,
                            outgoing: false,
                        });
                    } else if !folder && !content.is_empty() {
                        (self.emit)(Event::Incoming {
                            segment: 0,
                            document: None,
                            addr,
                            id,
                            text: content,
                        });
                    }
                    for file in files {
                        let mut item = self.invite(addr, id, file, None, None);
                        if folder {
                            item = self.mark_folder(item, None)
                        }
                        (self.emit)(Event::Transfer { item });
                    }
                }
                // A lost receipt causes retransmission. ACK every copy, display only once.
                if receipt && !authenticated {
                    let (_, bytes) = self.packet(&Body::Ack(id), Charset::Gbk)?;
                    self.ipmsg()?.send_to(&bytes, addr).await?;
                }
            }
            Body::Ack(acked) => {
                if self.pending.get(&(addr, acked)).is_some_and(|p| !p.native) {
                    self.acknowledge(addr, acked);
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
        self.poll_directory();
        if self.recovery.next.is_some_and(|t| Instant::now() >= t) && self.ensure_directory().await
        {
            self.announce_native().await;
        }
        self.progress();
        self.promote().await;
        let now = Instant::now();
        if now >= self.next_cleanup {
            self.next_cleanup = now + Duration::from_secs(1);
            if let Some(n) = self.native.as_mut() {
                n.recent.expire(now);
                n.offers.expire(now)
            }
            self.seen
                .retain(|_, t| now.duration_since(*t) < Duration::from_secs(120));
            self.posts
                .retain(|_, t| now.duration_since(*t) < Duration::from_secs(120));
            self.check_native_presence(now).await;
            self.retry_rosters(now);
            let stale: Vec<_> = self
                .peers
                .iter()
                .filter_map(|(&addr, (peer, last))| {
                    let expiry = if peer.discovery_only {
                        nwt_directory::TTL + Duration::from_secs(10)
                    } else {
                        REFRESH * 3 + Duration::from_secs(10)
                    };
                    (now.duration_since(*last) > expiry).then_some(addr)
                })
                .collect();
            for addr in stale {
                self.legacy_departure(addr)
            }
        }
        let mut failed = vec![];
        for (&key, p) in &mut self.pending {
            if p.task.is_some() || p.next > now {
                continue;
            }
            if p.native {
                self.diagnostics.record(Signal::ReceiptTimeout)
            }
            if p.native
                || p.retries == 0
                || match &self.socket {
                    Some(socket) => socket.send_to(&p.bytes, key.0).await.is_err(),
                    None => true,
                }
            {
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
        let mut native_buf = [0; utalk_protocol::nwt::SIZE + 1];
        let stop = loop {
            tokio::select! {
                req=rx.recv()=>{
                    let Some(Request{action,reply,expected,receipt})=req else{break None};
                    if let (Some(key),Action::Send(to,..)|Action::NativeRich(to,..)|Action::NativeText(to,..)|Action::Offer(to,..)|Action::NativeOffer(to,..)|Action::OfferFolder(to,..))=(expected,&action)
                        && self.peers.get(to).is_none_or(|(p,_)|p.fingerprint!=key){
                        let _=reply.send(Err(Error::Identity));continue;
                    }
                    let result=match action {
                        Action::CheckMove(old,current,uid)=>{
                            if self.peers.get(&current).is_some_and(|(p,_)|
                                p.client==Client::Nwt && p.native_chat && p.native_profile && !p.changed &&
                                p.nwt_uid.as_ref()==Some(&uid) && p.fingerprint.is_none() && p.node.is_none()
                                && !self.policy.blocked(p) && !self.policy.changed(p))
                                && self.peers.iter().all(|(a,(p,_))|*a==current || p.nwt_uid.as_ref()!=Some(&uid))
                                && old.ip()!=current.ip() {
                                Ok(())
                            } else {Err(Error::Identity)}
                        }
                        Action::Profile(card)=>self.set_card(card),
                        Action::NativeAvatar(addr,uid,tx)=>self.avatar_source(addr,&uid).map(|source|{let _=tx.send(source);}),
                        Action::Trace(enabled)=>{self.diagnostics.trace(enabled);Ok(())},
                        Action::Inspect(tx)=>{let _=tx.send(self.snapshot());Ok(())},
                        Action::Policy(p)=>{
                            self.reset_directory();
                            self.policy(p);
                            self.ensure_directory().await;
                            self.announce_native().await;
                            Ok(())
                        },
                        Action::Discover=>{
                           if self.recovery.next.is_some(){self.ensure_directory().await;}
                           self.refresh_directory();
                           self.announce(self.online(Presence::Entry)).await
                        },
                        Action::Targets(targets,department)=>{
                            self.replace_targets(targets);
                            match self.change_department(department) {
                                Ok(()) => self.announce(self.online(Presence::Entry)).await,
                                Err(e) => Err(e),
                            }
                        },
                        Action::NativeRich(addr,uid,parts)=>self.send_rich(addr,uid,parts),
                        Action::NativeText(to,uid,text,quote)=>self.send_native(to,&uid,text,quote).map(|id|self.track(to,id,receipt)),
                        Action::Send(to,text,expected,quote)=>self.send(to,text,expected,quote).await.map(|id|self.track(to,id,receipt)),
                        Action::Space(cmd)=>self.room_command(*cmd).await,
                        Action::OfferFolder(addr,device,folder,uid)=>self.offer_folder(addr,device,*folder,uid).await,
                        Action::NativeOffer(addr,uid,source,digest)=>self.offer_native(addr,uid,*source,digest),
                        Action::Offer(addr,user,host,source)=>self.offer(addr,user,host,*source,None).await.map(|item|(self.emit)(Event::Transfer{item})),
                        Action::ReceiveImage(uid,scope,dir,limit)=>self.auto_image(uid,scope,dir,limit),
                        Action::Limits(limits)=>self.configure_transfers(limits),
                        Action::Pause(uid,paused)=>self.pause_file(&uid,paused),
                        Action::Tune(uid,rate,first)=>self.tune(&uid,rate,first),
                        Action::Accept(uid,dir,name,policy)=>self.accept_file(uid,dir,name,policy).await,
                        Action::GroupEndpoint(room,member,folder,tx)=>self.share_peer(&room,&member).and_then(|addr| {
                            self.group_file_endpoint(addr,&member,folder)?;
                            tx.send(addr).map_err(|_|Error::Closed)
                        }),
                        Action::PlanGroup(data,member,auto)=>self.plan_group(data.0,data.1,member,auto),
                        Action::SendGroup(data)=>self.send_group(data.0,data.1),
                        Action::RetryGroup(item, to_direct)=>self.retry_group(*item, to_direct),
                        Action::Cancel(uid)=>self.cancel_file(&uid).await,
                        Action::Stop=>break Some(reply)
                    };
                    let _=reply.send(result);
                }
                Ok((stream,SocketAddr::V4(remote)))=async { self.native.as_ref().unwrap().listener.as_ref().unwrap().accept().await }, if self.pool.listen()&&self.native.as_ref().is_some_and(|n|n.listener.is_some())=>{
                    let avatar=self.card.image.is_some() && self.peers.values().any(|(p,_)|p.native_chat && !p.changed && p.addr.ip()==remote.ip());
                    self.pool.native_header(stream,*remote.ip(),avatar)
                }
                Ok((stream,_))=async { self.pool.listener.as_ref().unwrap().accept().await }, if self.pool.listener.is_some() && self.pool.listen() && self.secure_jobs.len()<128=>{
                    self.accept(stream)
                }
                Some(Ok(job))=self.secure_jobs.join_next(),if !self.secure_jobs.is_empty()=>self.secure_job(job).await,
                Some(Ok(job))=self.pool.jobs.join_next(), if !self.pool.jobs.is_empty()=>self.job(job).await,
                received=async {self.native.as_ref().unwrap().socket.recv_from(&mut native_buf).await},if self.native.is_some()=>match received{
                    Ok((n,SocketAddr::V4(from)))=>self.observe_nwt(from,&native_buf[..n]).await,
                    Err(e) if e.kind()!=io::ErrorKind::ConnectionReset=>self.discovery_failed(),
                    _=>{}
                },
                result=async {self.socket.as_ref().unwrap().recv_from(&mut buf).await}, if self.socket.is_some()=>{
                    match result{
                        Ok((n,SocketAddr::V4(addr))) if !self.local.contains(&addr) && addr.port()!=0 && !addr.ip().is_unspecified() && !addr.ip().is_multicast() && !addr.ip().is_broadcast()=>{
                            if let Ok(p)=self.codec.decode(&buf[..n]) && let Err(e)=self.receive(addr,p,false).await {
                                (self.emit)(Event::Warning{detail:e.to_string()})
                            }
                        }
                        Err(e) if e.kind()!=io::ErrorKind::ConnectionReset=>{
                            if !self.faulty.swap(true,Ordering::Relaxed) {
                                (self.emit)(Event::Warning{detail:e.to_string()});
                            }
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
        // Drain pending receipts and file states before the next bind starts.
        self.interrupt_transfers().await;
        for addr in self.peers.keys().copied().collect::<Vec<_>>() {
            self.offline(addr);
        }
        self.terminate(|_| true, Stage::Cancelled);
        self.secure_jobs.shutdown().await;
        self.pool.jobs.shutdown().await;
        let result = self.announce(Body::Exit).await;
        drop(self);
        if let Some(reply) = stop {
            let _ = reply.send(result);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machine_names_are_safe_for_both_login_and_display() {
        for bad in ["", "a:b", "bad\nname", "🖥", &"x".repeat(64)] {
            assert_eq!(valid_machine_name(bad), None);
            assert_eq!(nickname_for(valid_machine_name(bad)), "uTalk");
        }
        for name in ["DESKTOP-09", "前台_电脑", "lab.pc"] {
            assert_eq!(nickname_for(valid_machine_name(name)), name);
        }
        let long = "电".repeat(32);
        let nick = nickname_for(valid_machine_name(&long));
        assert_eq!(nick, "电".repeat(24));
        Config::validate_nick(&nick).unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn transient_collisions_span_multiple_windows_reservations() {
        let mut collisions = 0;
        let mut blocker = None;
        let (udp, tcp) = reserve_pair(Addr::new(Ipv4Addr::LOCALHOST, 0), async |addr| {
            if collisions < 200 {
                collisions += 1;
                if addr.port() != 0 {
                    return Err(io::ErrorKind::AddrInUse.into());
                }
                // Also prevent a successful TCP bind on UDP-first attempts.
                let udp = UdpSocket::bind(addr).await?;
                blocker = TcpListener::bind(udp.local_addr()?).await.ok();
                return Ok(udp);
            }
            UdpSocket::bind(addr).await
        })
        .await
        .unwrap();
        assert_eq!(collisions, 200);
        drop(blocker);
        assert_eq!(udp.local_addr().unwrap(), tcp.local_addr().unwrap());
    }

    #[tokio::test]
    async fn udp_can_choose_the_port_when_tcp_picks_a_udp_exclusion() {
        let mut denied = 0;
        let (udp, tcp) = reserve_pair(Addr::new(Ipv4Addr::LOCALHOST, 0), async |addr| {
            if addr.port() != 0 || denied == 1 {
                denied += 1;
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            UdpSocket::bind(addr).await
        })
        .await
        .unwrap();
        assert!(denied >= 2);
        assert_eq!(udp.local_addr().unwrap(), tcp.local_addr().unwrap());
    }
}
