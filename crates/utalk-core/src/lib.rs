//! Public API for the communication engine. The actor owns each live session.
mod bandwidth;
mod classic;
pub mod diagnostics;
mod engine;
mod folders;
mod ipmsg;
mod net_errors;
pub mod network;
mod resume;
pub mod rooms;
pub mod scan;
pub mod secure;
mod transfer;

pub use bandwidth::TransferLimits;
pub use engine::{device_nickname, start, start_native_only, start_with, start_with_files};
pub use folders::Folder;
pub use transfer::{
    CheckedOffer, FileSnapshot, GroupPlan, GroupShare, GroupTarget, Stage, Transfer, takes_folders,
};
pub use utalk_domain::{Charset, Client, NativeInfo, NativeStatus, Peer, Quote};
pub use utalk_protocol::encodable;

use diagnostics::Signal;
#[cfg(test)]
use engine::start_classic_fixture;
use engine::{
    Action, ClassicRoute, Direct, Engine, ExpectedIdentity, Request, Route, Services, TextRoute,
    TextTracking, launch,
};
use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use thiserror::Error;
#[cfg(test)]
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::{mpsc, oneshot};
use utalk_domain::OwnCard;
#[cfg(test)]
use utalk_protocol::Codec;
use utalk_protocol::{Body, IpMsg, MAX_PACKET, Packet, Presence, nwt::codec as nwt_codec};

pub fn publish_download(
    tmp: tempfile::TempPath,
    name: &str,
) -> std::io::Result<std::path::PathBuf> {
    transfer::publish(tmp, name, transfer::Conflict::Rename)
}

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

pub use utalk_domain::Event;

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
        tracking: Option<TextTracking>,
        queued: Option<u64>,
    ) -> Result<()> {
        self.direct(
            to,
            Direct::Text {
                route,
                text,
                quote,
                tracking,
                queued,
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
        self.text(to, TextRoute::Automatic, text, None, None, None)
            .await
    }
    /// Use the same live route and identity checks for typing, quoting and forwarding.
    pub async fn text_for(&self, peer: &Peer, text: String, quote: Option<Quote>) -> Result<()> {
        self.send_text(peer, text, quote, None, None).await
    }

    /// A text that waited for its recipient since `queued` (Unix seconds).
    /// A 内网通 contact shows it at that time; other clients ignore it.
    pub async fn queued_text_for(
        &self,
        peer: &Peer,
        text: String,
        quote: Option<Quote>,
        queued: u64,
    ) -> Result<()> {
        self.send_text(peer, text, quote, None, Some(queued)).await
    }

    /// The local ID follows this one committed message through the journal.
    /// It is independent of the remote client's receipt counter.
    pub async fn batch_text_for(&self, peer: &Peer, text: String) -> Result<String> {
        let uid = uuid::Uuid::new_v4().to_string();
        self.send_text(
            peer,
            text,
            None,
            Some(TextTracking::BatchItem(uid.clone())),
            None,
        )
        .await?;
        Ok(uid)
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
        self.send_text(peer, text, quote, Some(TextTracking::Receipt(tx)), None)
            .await?;
        Ok(rx)
    }

    async fn send_text(
        &self,
        peer: &Peer,
        text: String,
        quote: Option<Quote>,
        tracking: Option<TextTracking>,
        queued: Option<u64>,
    ) -> Result<()> {
        let route = match Route::of(peer).classic().and_then(ClassicRoute::chat_uid) {
            Some(uid) => TextRoute::Classic(uid?.to_owned()),
            None => TextRoute::Login {
                user: peer.user.clone(),
                host: peer.host.clone(),
            },
        };
        self.expecting(peer.fingerprint.clone())
            .text(peer.addr, route, text, quote, tracking, queued)
            .await
    }
    /// Send a 密聊 message to a connected 内网通 contact. The channel gets a
    /// value once it arrives and closes without one on timeout.
    pub async fn secret_text_for(
        &self,
        peer: &Peer,
        text: String,
    ) -> Result<oneshot::Receiver<()>> {
        let device = Route::of(peer)
            .classic()
            .and_then(ClassicRoute::chat_uid)
            .ok_or(Error::Offline)??
            .to_owned();
        let (receipt, rx) = oneshot::channel();
        self.expecting(peer.fingerprint.clone())
            .direct(
                peer.addr,
                Direct::Secret {
                    device,
                    text,
                    receipt,
                },
            )
            .await?;
        Ok(rx)
    }
    /// 振屏 a connected 内网通 contact. Other clients have no such command.
    pub async fn shake_for(&self, peer: &Peer) -> Result<()> {
        let device = Route::of(peer)
            .classic()
            .and_then(ClassicRoute::chat_uid)
            .ok_or(Error::Offline)??
            .to_owned();
        self.expecting(peer.fingerprint.clone())
            .direct(peer.addr, Direct::Shake { device })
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
        self.text(to, TextRoute::Classic(uid), text, quote, None, None)
            .await
    }

    pub async fn send_checked(
        &self,
        to: Addr,
        user: String,
        host: String,
        text: String,
    ) -> Result<()> {
        self.text(to, TextRoute::Login { user, host }, text, None, None, None)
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
        self.text(
            to,
            TextRoute::Login { user, host },
            text,
            Some(quote),
            None,
            None,
        )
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
