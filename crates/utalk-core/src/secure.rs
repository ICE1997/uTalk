//! A fresh Noise XX transport for each request and its response. Presence is
//! public. No application data is accepted or sent during the handshake.
use crate::{
    Action, Addr, Body, Client, Config, Engine, Error, Event, ExpectedIdentity, Handle, MAX_PACKET,
    Peer, Result, Services, Stage, ipmsg::streams, launch, rooms,
};
use serde::Deserialize;
use serde::Serialize;
use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};
#[cfg(test)]
use tokio::net::TcpListener;
use tokio::time::Instant;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpSocket, TcpStream},
    time::timeout,
};
use zeroize::Zeroizing;

const MAGIC: &[u8; 4] = b"UT9\0";
const PATTERN: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
const WAIT: Duration = Duration::from_secs(10);
fn failed(_: snow::Error) -> io::Error {
    io::Error::other("安全通道验证失败")
}
fn invalid() -> io::Error {
    io::Error::other("设备密钥或加密报文不匹配")
}
fn builder() -> io::Result<snow::Builder<'static>> {
    snow::Builder::new(PATTERN.parse().map_err(failed)?)
        .prologue(MAGIC)
        .map_err(failed)
}

#[derive(Clone)]
pub struct Identity(Arc<Zeroizing<[u8; 64]>>);
impl Identity {
    pub fn generate() -> io::Result<Self> {
        let pair = builder()?.generate_keypair().map_err(failed)?;
        let private = Zeroizing::new(pair.private);
        let mut key = Zeroizing::new([0; 64]);
        key[..32].copy_from_slice(&private);
        key[32..].copy_from_slice(&pair.public);
        Ok(Self(Arc::new(key)))
    }
    /// Accept only bytes from authenticated local key storage.
    pub fn load(bytes: &[u8]) -> io::Result<Self> {
        let mut key = Zeroizing::new([0; 64]);
        if bytes.len() != key.len() {
            return Err(invalid());
        }
        key.copy_from_slice(bytes);
        Ok(Self(Arc::new(key)))
    }
    pub fn for_storage(&self) -> &[u8] {
        &self.0[..]
    }
    pub(super) fn public(&self) -> [u8; 32] {
        self.0[32..].try_into().unwrap()
    }
    pub fn fingerprint(&self) -> String {
        hex::encode(self.public())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Policy {
    #[serde(default)]
    pub require_secure: bool,
    pub trusted: Vec<Peer>,
    pub blocked: Vec<Peer>,
}
fn matches_device(old: &Peer, p: &Peer) -> bool {
    old.addr == p.addr
        || (old.node.is_some() && p.node == old.node)
        || (!old.host.is_empty()
            && old.host == p.host
            && old.user == p.user
            && (p.node.is_none() || old.node.is_none()))
}
impl Policy {
    pub fn blocked(&self, p: &Peer) -> bool {
        (self.require_secure && p.fingerprint.is_none())
            || self.blocked.iter().any(|b| {
                matches_device(b, p)
                    || (b.fingerprint.is_some() && b.fingerprint == p.fingerprint)
                    // A Classic UID is suitable for denying access after a
                    // move, never for granting trust at a new IP.
                    || (b.client == Client::Nwt && p.client == Client::Nwt
                        && b.nwt_uid.is_some() && p.nwt_uid == b.nwt_uid)
            })
    }
    pub fn changed(&self, p: &Peer) -> bool {
        self.trusted
            .iter()
            .any(|t| matches_device(t, p) && t.fingerprint != p.fingerprint)
    }
}
pub async fn start(
    cfg: Config,
    book: rooms::Book,
    identity: Identity,
    policy: Policy,
    emit: impl Fn(Event) + Send + Sync + 'static,
) -> Result<Handle> {
    if !utalk_protocol::valid_id(&book.me) {
        return Err(Error::Identity);
    }
    launch(
        cfg,
        None,
        Some(book),
        Services::Secure(identity, policy),
        emit,
    )
    .await
}

pub(super) async fn connect(bind: Ipv4Addr, addr: Addr) -> io::Result<TcpStream> {
    let socket = TcpSocket::new_v4()?;
    socket.bind(Addr::new(bind, 0).into())?;
    timeout(WAIT, socket.connect(addr.into())).await?
}
async fn write_frame(stream: &mut TcpStream, bytes: &[u8]) -> io::Result<()> {
    stream
        .write_u16(bytes.len().try_into().map_err(|_| invalid())?)
        .await?;
    stream.write_all(bytes).await
}
async fn read_frame(stream: &mut TcpStream, max: usize) -> io::Result<Vec<u8>> {
    let len = stream.read_u16().await? as usize;
    if len == 0 || len > max {
        return Err(invalid());
    }
    let mut buf = vec![0; len];
    stream.read_exact(&mut buf).await?;
    Ok(buf)
}

pub(super) struct Channel {
    pub stream: TcpStream,
    pub key: String,
    transport: snow::TransportState,
}
impl Channel {
    async fn open(
        mut stream: TcpStream,
        id: &Identity,
        expected: Option<&str>,
    ) -> io::Result<Box<Self>> {
        stream.set_nodelay(true)?;
        let params = builder()?.local_private_key(&id.0[..32]).map_err(failed)?;
        let mut noise = if expected.is_some() {
            stream.write_all(MAGIC).await?;
            params.build_initiator()
        } else {
            params.build_responder()
        }
        .map_err(failed)?;
        let mut out = [0; 256];
        while !noise.is_handshake_finished() {
            if noise.is_my_turn() {
                let len = noise.write_message(&[], &mut out).map_err(failed)?;
                write_frame(&mut stream, &out[..len]).await?;
            } else {
                let frame = read_frame(&mut stream, out.len()).await?;
                if noise.read_message(&frame, &mut out).map_err(failed)? != 0 {
                    return Err(invalid());
                }
                if let (Some(want), Some(got)) = (expected, noise.get_remote_static())
                    && hex::encode(got) != want
                {
                    return Err(invalid());
                }
            }
        }
        let key = hex::encode(noise.get_remote_static().ok_or_else(invalid)?);
        if expected.is_some_and(|want| want != key) {
            return Err(invalid());
        }
        Ok(Box::new(Self {
            stream,
            key,
            transport: noise.into_transport_mode().map_err(failed)?,
        }))
    }
    pub async fn send(&mut self, data: &[u8]) -> io::Result<()> {
        let mut out = vec![0; data.len() + 16];
        let n = self
            .transport
            .write_message(data, &mut out)
            .map_err(failed)?;
        write_frame(&mut self.stream, &out[..n]).await
    }
    pub async fn read(&mut self, max: usize) -> io::Result<Vec<u8>> {
        let frame = read_frame(&mut self.stream, max + 16).await?;
        let mut buf = vec![0; frame.len()];
        let n = self
            .transport
            .read_message(&frame, &mut buf)
            .map_err(failed)?;
        if n == 0 {
            return Err(invalid());
        }
        buf.truncate(n);
        Ok(buf)
    }
    pub async fn request(
        stream: TcpStream,
        id: &Identity,
        key: &str,
        data: &[u8],
    ) -> io::Result<Box<Self>> {
        let mut ch = Self::open(stream, id, Some(key)).await?;
        ch.send(data).await?;
        Ok(ch)
    }
}

pub(super) enum Link {
    Legacy(TcpStream),
    Secure(Box<Channel>),
}
impl Link {
    pub fn peer(&self) -> io::Result<(SocketAddr, Option<&str>)> {
        match self {
            Self::Legacy(t) => Ok((t.peer_addr()?, None)),
            Self::Secure(c) => Ok((c.stream.peer_addr()?, Some(&c.key))),
        }
    }
}

pub(super) enum Job {
    Received(io::Result<(Link, Vec<u8>)>),
    Sent(Addr, u64, bool),
    Done,
}
async fn accept(mut stream: TcpStream, id: Identity) -> io::Result<(Link, Vec<u8>)> {
    let mut buf = [0; 4];
    if stream.peek(&mut buf[..1]).await? == 1 && buf[0] == MAGIC[0] {
        stream.read_exact(&mut buf).await?;
        if &buf != MAGIC {
            return Err(invalid());
        }
        let mut channel = Channel::open(stream, &id, None).await?;
        let raw = channel.read(MAX_PACKET).await?;
        Ok((Link::Secure(channel), raw))
    } else {
        let (tcp, raw) = streams::handshake(stream).await?;
        Ok((Link::Legacy(tcp), raw))
    }
}
impl Handle {
    pub async fn set_policy(&self, policy: Policy) -> Result<()> {
        self.request(Action::Policy(policy)).await
    }
    /// Bind a UI action to the identity visible when the user initiated it.
    pub fn expecting(&self, key: Option<String>) -> Self {
        Self {
            expected: ExpectedIdentity::selected(key),
            ..self.clone()
        }
    }
}
impl Engine {
    /// The contact an authenticated connection speaks for: its key, source
    /// IP and names must all be that contact's, and its identity unchanged.
    pub(crate) fn channel_peer(&self, channel: &Channel, user: &str, host: &str) -> Option<&Peer> {
        let remote = channel.stream.peer_addr().ok()?;
        self.peers.values().map(|(peer, _)| peer).find(|peer| {
            peer.fingerprint.as_deref() == Some(channel.key.as_str())
                && remote.ip() == *peer.addr.ip()
                && peer.user == user
                && peer.host == host
                && !peer.changed
        })
    }

    pub(super) fn policy(&mut self, policy: Policy) {
        self.security.policy = policy;
        let peers: Vec<_> = self.peers.values().map(|(p, _)| p.clone()).collect();
        for mut p in peers {
            if self.security.policy.blocked(&p) {
                self.terminate(|t| t.addr == p.addr, Stage::Cancelled);
                self.offline(p.addr);
            } else {
                p.changed = self.security.policy.changed(&p);
                self.update(p);
            }
        }
    }
    pub(super) fn route(&self, to: Addr) -> Result<Option<(Identity, String)>> {
        let p = &self.peers.get(&to).ok_or(Error::Offline)?.0;
        self.security.route(p)
    }
    pub(super) fn accept(&mut self, stream: TcpStream) {
        if let Some(id) = self.security.identity.clone() {
            self.security.jobs.spawn(async move {
                Job::Received(
                    timeout(WAIT, accept(stream, id))
                        .await
                        .unwrap_or_else(|e| Err(e.into())),
                )
            });
        } else {
            self.pool.read_header(stream)
        }
    }
    pub(super) async fn transmit(
        &mut self,
        to: Addr,
        packet: Option<u64>,
        data: &[u8],
    ) -> Result<Option<tokio::task::AbortHandle>> {
        let Some((id, key)) = self.route(to)? else {
            self.ipmsg()?.send_to(data, to).await?;
            return Ok(None);
        };
        if self.security.jobs.len() >= 320 {
            return Err(Error::Full);
        }
        let bytes = data.to_vec();
        let bind = *self.cfg.bind.ip();
        Ok(Some(self.security.jobs.spawn(async move {
            let sent = timeout(WAIT, async {
                let stream = connect(bind, to).await?;
                let mut channel = Channel::request(stream, &id, &key, &bytes).await?;
                Ok::<_, io::Error>(channel.read(2).await? == b"OK")
            })
            .await;
            match packet {
                Some(n) => Job::Sent(to, n, matches!(sent, Ok(Ok(true)))),
                None => Job::Done,
            }
        })))
    }
    pub(super) async fn secure_job(&mut self, job: Job) {
        match job {
            Job::Sent(addr, id, ok) => {
                if !self.messaging.receipts.resolve_secure(addr, id, ok) {
                    return;
                }
                if ok {
                    if let Some((_, t)) = self.peers.get_mut(&addr) {
                        *t = Instant::now()
                    }
                    (self.emit)(Event::Delivered { addr, id });
                } else {
                    self.terminate(
                        |t| t.outgoing && t.addr == addr && t.packet == id,
                        Stage::Failed,
                    );
                    (self.emit)(Event::Timeout { addr, id });
                    (self.emit)(Event::Warning {
                        detail: "安全通道未确认送达，请核对指纹和 TCP 连接。未降级为明文。".into(),
                    });
                }
            }
            Job::Received(Ok((link, raw))) => {
                let Ok(p) = self.codec.decode(&raw) else {
                    return;
                };
                if matches!(p.body, Body::GetFile { .. }) {
                    self.serve(link, p);
                    return;
                }
                if let Body::Reverse { ticket, .. } = p.body {
                    if let Link::Secure(channel) = link {
                        self.dialed_back(channel, &p.user, &p.host, ticket);
                    }
                    return;
                }
                let Link::Secure(mut channel) = link else {
                    return;
                };
                if !matches!(
                    p.body,
                    Body::Text { .. }
                        | Body::Reply { .. }
                        | Body::Files { .. }
                        | Body::Space { .. }
                        | Body::Release(_)
                ) {
                    return;
                }
                let Some(addr) = self
                    .channel_peer(&channel, &p.user, &p.host)
                    .map(|p| p.addr)
                else {
                    return;
                };
                if self.receive(addr, p, true).await.is_ok() {
                    self.security.jobs.spawn(async move {
                        let _ = timeout(WAIT, channel.send(b"OK")).await;
                        Job::Done
                    });
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "resume_tests.rs"]
mod resume_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denied_classic_uid_stays_blocked_after_a_subnet_change() {
        let mut old = Peer::nwt_device("192.0.2.4:2425".parse().unwrap());
        old.nwt_uid = Some("a".repeat(32));
        let mut moved = old.clone();
        moved.addr = "198.51.100.5:2425".parse().unwrap();
        let policy = Policy {
            blocked: vec![old.clone()],
            ..Default::default()
        };
        assert!(policy.blocked(&moved));
        assert!(!matches_device(&old, &moved));
        moved.nwt_uid = Some("b".repeat(32));
        assert!(!policy.blocked(&moved));
    }

    #[tokio::test]
    async fn mismatched_responder_cannot_receive_an_application_frame() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let wrong = Identity::generate().unwrap().fingerprint();
        let peer = Identity::generate().unwrap();
        let local = Identity::generate().unwrap();
        let server = async {
            let (stream, _) = listener.accept().await.unwrap();
            assert!(accept(stream, peer).await.is_err());
        };
        let client = async {
            let stream = TcpStream::connect(addr).await.unwrap();
            assert!(
                Channel::request(stream, &local, &wrong, b"unreleased")
                    .await
                    .is_err()
            );
        };
        timeout(WAIT, async {
            tokio::join!(server, client);
        })
        .await
        .unwrap();
    }
}
