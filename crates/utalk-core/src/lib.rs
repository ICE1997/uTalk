//! Shared UDP state machine. One task owns the socket, sequence IDs and retries.
pub mod diagnostics;
mod engine;
use diagnostics::Signal;
#[cfg(test)]
use engine::start_classic_fixture;
use engine::{Action, Direct, ExpectedIdentity, Receipts, Request, Services, TextRoute, launch};
pub use engine::{device_nickname, start, start_native_only, start_with, start_with_files};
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

pub use utalk_domain::{NativeInfo, NativeStatus, Peer};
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
#[derive(Clone)]
pub struct Handle {
    nwt: Arc<AtomicBool>,
    profiles: Arc<AtomicBool>,
    expected: ExpectedIdentity,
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
        self.request(Action::Targets {
            targets,
            department: None,
        })
        .await
    }
    /// Apply both changes in order. Peers removed from the target set must no
    /// longer receive profile changes, even if the same save changed both.
    pub async fn set_discovery(&self, targets: Vec<Addr>, department: String) -> Result<()> {
        check_targets(self.addr, &targets)?;
        let department = network::department(&department).map_err(Error::Room)?;
        self.request(Action::Targets {
            targets,
            department: Some(department),
        })
        .await
    }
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

    async fn direct(&self, to: Addr, payload: Direct) -> Result<()> {
        self.request(Action::Direct {
            to,
            expected: self.expected.clone(),
            payload,
        })
        .await
    }

    async fn text(
        &self,
        to: Addr,
        route: TextRoute,
        text: String,
        quote: Option<Quote>,
        receipt: Option<oneshot::Sender<()>>,
    ) -> Result<()> {
        self.direct(
            to,
            Direct::Text {
                route,
                text,
                quote,
                receipt,
            },
        )
        .await
    }
    /// Check liveness and address ownership without sending any network data.
    /// A Classic UID is self-reported, so local confirmation is still required.
    pub async fn check_native_move(&self, old: Addr, current: Addr, uid: String) -> Result<()> {
        self.request(Action::CheckMove { old, current, uid }).await
    }
    pub async fn discover(&self) -> Result<()> {
        self.request(Action::Discover).await
    }
    pub async fn send(&self, to: Addr, text: String) -> Result<()> {
        self.text(to, TextRoute::Automatic, text, None, None).await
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
        let route = if peer.native_chat {
            TextRoute::Classic(peer.nwt_uid.clone().ok_or(Error::Offline)?)
        } else {
            TextRoute::Login {
                user: peer.user.clone(),
                host: peer.host.clone(),
            }
        };
        self.expecting(peer.fingerprint.clone())
            .text(peer.addr, route, text, quote, receipt)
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
        self.text(to, TextRoute::Classic(uid), text, quote, None)
            .await
    }

    pub async fn send_checked(
        &self,
        to: Addr,
        user: String,
        host: String,
        text: String,
    ) -> Result<()> {
        self.text(to, TextRoute::Login { user, host }, text, None, None)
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
        self.text(to, TextRoute::Login { user, host }, text, Some(quote), None)
            .await
    }
    pub async fn stop(&self) -> Result<()> {
        self.request(Action::Stop).await
    }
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
    receipts: Receipts,
    seen: HashMap<(Addr, u64), Instant>,
    seq: u32,
    emit: Box<dyn Fn(Event) + Send + Sync>,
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
