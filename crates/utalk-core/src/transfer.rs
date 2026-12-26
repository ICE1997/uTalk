use super::*;
use serde::Deserialize;
use std::{path::PathBuf, sync::atomic::Ordering};
use tokio::{
    fs::File,
    net::{TcpListener, TcpStream},
    task::{AbortHandle, JoinSet},
};
use utalk_protocol::FileMeta;
use uuid::Uuid;

const MAX_OFFERS: usize = 128;
const TTL: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    Waiting,
    Transferring,
    Completed,
    Cancelled,
    Rejected,
    Failed,
    Expired,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Transfer {
    pub uid: String,
    pub addr: Addr,
    pub packet: u64,
    pub file: FileMeta,
    pub outgoing: bool,
    pub done: u64,
    pub stage: Stage,
    pub detail: Option<String>,
    pub path: Option<PathBuf>,
}

pub(super) struct Source {
    file: File,
    meta: FileMeta,
    path: PathBuf,
}

impl Handle {
    pub async fn offer(
        &self,
        to: Addr,
        user: String,
        host: String,
        path: PathBuf,
        image: bool,
    ) -> Result<()> {
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or(Error::File)?
            .to_owned();
        if !tokio::fs::symlink_metadata(&path).await?.is_file() {
            return Err(Error::File);
        }
        let file = File::open(&path).await?;
        let stat = file.metadata().await?;
        if !stat.is_file() || stat.len() == 0 {
            return Err(Error::File);
        }
        let meta = FileMeta {
            id: Uuid::new_v4().as_fields().0 & 0x7fff_ffff,
            name,
            size: stat.len(),
            image,
            modified: stat
                .modified()?
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
        };
        meta.validate()?;
        self.request(Action::Offer(
            to,
            user,
            host,
            Box::new(Source { file, meta, path }),
        ))
        .await
    }

    pub async fn accept(&self, uid: String, dir: PathBuf) -> Result<()> {
        self.request(Action::Accept(uid, dir)).await
    }
    pub async fn cancel(&self, uid: String) -> Result<()> {
        self.request(Action::Cancel(uid)).await
    }
}

struct Active {
    item: Transfer,
    detached: bool,
    since: Instant,
    source: Option<File>,
    count: streams::Counter,
    task: Option<AbortHandle>,
}

pub(super) enum Job {
    Header(io::Result<(TcpStream, Vec<u8>)>),
    Done(String, io::Result<Option<tempfile::TempPath>>),
}
#[derive(Default)]
pub(super) struct Pool {
    pub listener: Option<TcpListener>,
    pub jobs: JoinSet<Job>,
    active: HashMap<String, Active>,
}
impl Pool {
    pub fn can_add(&self, n: usize) -> bool {
        self.listener.is_some() && self.active.len() + n <= MAX_OFFERS
    }
    pub fn listen(&self) -> bool {
        self.listener.is_some() && self.jobs.len() < MAX_OFFERS + 16
    }
    pub fn read_header(&mut self, stream: TcpStream) {
        if !self.active.values().any(|a| a.source.is_some()) {
            return;
        }
        self.jobs
            .spawn(async move { Job::Header(streams::handshake(stream).await) });
    }
}

impl Engine {
    pub(super) async fn offer(
        &mut self,
        addr: Addr,
        user: String,
        host: String,
        source: Source,
    ) -> Result<()> {
        let peer = &self.peers.get(&addr).ok_or(Error::Offline)?.0;
        if peer.user != user || peer.host != host {
            return Err(Error::Offline);
        }
        if !self.pool.can_add(1) {
            return Err(Error::Capacity);
        }
        let mut meta = source.meta.clone();
        meta.image &= peer.clipboard;
        let msg = Body::Files {
            content: String::new(),
            files: vec![meta],
            receipt: true,
        };
        let id = self.send_packet(addr, &msg, peer.charset).await?;
        self.invite(addr, id, source.meta, Some((source.file, source.path)));
        Ok(())
    }

    pub(super) fn invite(
        &mut self,
        addr: Addr,
        packet: u64,
        file: FileMeta,
        source: Option<(File, PathBuf)>,
    ) {
        let (source, path) = source.unzip();
        let item = Transfer {
            uid: Uuid::new_v4().to_string(),
            addr,
            packet,
            file,
            outgoing: source.is_some(),
            done: 0,
            stage: Stage::Waiting,
            detail: None,
            path,
        };
        self.pool.active.insert(
            item.uid.clone(),
            Active {
                item: item.clone(),
                detached: false,
                source,
                since: Instant::now(),
                count: Default::default(),
                task: None,
            },
        );
        (self.emit)(Event::Transfer { item });
    }

    pub(super) fn accept_file(&mut self, uid: String, dir: PathBuf) -> Result<()> {
        let a = self.pool.active.get(&uid).ok_or(Error::Inactive)?;
        if a.item.outgoing || a.task.is_some() {
            return Err(Error::Inactive);
        }
        let addr = a.item.addr;
        let charset = self.peers.get(&addr).ok_or(Error::Offline)?.0.charset;
        let (_, req) = self.packet(
            &Body::GetFile {
                packet: a.item.packet,
                file: a.item.file.id,
                offset: 0,
            },
            charset,
        )?;
        let a = self.pool.active.get_mut(&uid).unwrap();
        a.item.stage = Stage::Transferring;
        let size = a.item.file.size;
        let bind = *self.cfg.bind.ip();
        let count = a.count.clone();
        a.task = Some(self.pool.jobs.spawn(async move {
            Job::Done(
                uid,
                streams::download(bind, addr, req, &dir, size, count)
                    .await
                    .map(Some),
            )
        }));
        (self.emit)(Event::Transfer {
            item: a.item.clone(),
        });
        Ok(())
    }

    fn serve(&mut self, stream: TcpStream, req: Packet) {
        let Body::GetFile {
            packet,
            file,
            offset,
        } = req.body
        else {
            return;
        };
        let Ok(SocketAddr::V4(remote)) = stream.peer_addr() else {
            return;
        };
        let Some(a) = self.pool.active.values_mut().find(|a| {
            let t = &a.item;
            t.outgoing
                && t.addr.ip() == remote.ip()
                && t.packet == packet
                && t.file.id == file
                && offset < t.file.size
                && self
                    .peers
                    .get(&t.addr)
                    .is_some_and(|(p, _)| p.user == req.user && p.host == req.host)
        }) else {
            return;
        };
        let Some(source) = a.source.take() else {
            return;
        };
        let t = &mut a.item;
        self.pending.remove(&(t.addr, packet));
        t.stage = Stage::Transferring;
        t.done = offset;
        let uid = t.uid.clone();
        let size = t.file.size;
        let count = a.count.clone();
        count.store(offset, Ordering::Relaxed);
        a.task = Some(self.pool.jobs.spawn(async move {
            Job::Done(
                uid,
                streams::upload(source, stream, offset, size, count)
                    .await
                    .map(|_| None),
            )
        }));
        (self.emit)(Event::Transfer { item: t.clone() });
    }

    pub(super) fn job(&mut self, job: Job) {
        match job {
            Job::Header(Ok((stream, raw))) => {
                if let Ok(packet) = self.codec.decode(&raw) {
                    self.serve(stream, packet)
                }
            }
            Job::Header(Err(_)) => {}
            Job::Done(uid, result) => {
                let Some(a) = self.pool.active.get_mut(&uid) else {
                    return;
                };
                let result = result.and_then(|tmp| {
                    if let Some(tmp) = tmp {
                        a.item.path = Some(streams::publish(tmp, &a.item.file.name)?)
                    }
                    Ok(())
                });
                match result {
                    Ok(()) => self.end(&uid, Stage::Completed, None),
                    Err(e) => self.end(&uid, Stage::Failed, Some(e.to_string())),
                }
            }
        }
    }

    fn end(&mut self, uid: &str, stage: Stage, detail: Option<String>) {
        let Some(a) = self.pool.active.remove(uid) else {
            return;
        };
        if let Some(task) = a.task {
            task.abort()
        }
        let mut item = a.item;
        item.done = a.count.load(Ordering::Relaxed);
        item.stage = stage;
        item.detail = detail;
        if item.outgoing {
            self.pending.remove(&(item.addr, item.packet));
        }
        (self.emit)(Event::Transfer { item });
    }

    pub(super) fn terminate(&mut self, filter: impl Fn(&Transfer) -> bool, stage: Stage) {
        let keys: Vec<_> = self
            .pool
            .active
            .values()
            .filter(|a| filter(&a.item))
            .map(|a| a.item.uid.clone())
            .collect();
        for uid in keys {
            self.end(&uid, stage, None)
        }
    }
    pub(super) fn peer_left(&mut self, addr: Addr) {
        // UDP EXIT can overtake the tail of an accepted TCP download. Let the
        // existing stream finish or time out; never signal a new owner of this IP.
        self.terminate(
            |t| t.addr == addr && (t.outgoing || t.stage == Stage::Waiting),
            Stage::Cancelled,
        );
        for a in self
            .pool
            .active
            .values_mut()
            .filter(|a| a.item.addr == addr)
        {
            a.detached = true;
        }
    }
    pub(super) async fn cancel_file(&mut self, uid: &str) -> Result<()> {
        let a = self.pool.active.get(uid).ok_or(Error::Inactive)?;
        let (addr, packet, outgoing) = (a.item.addr, a.item.packet, a.item.outgoing);
        let file = a.item.file.id;
        let rejecting = !outgoing && a.task.is_none();
        let detached = a.detached;
        self.end(
            uid,
            if rejecting {
                Stage::Rejected
            } else {
                Stage::Cancelled
            },
            None,
        );
        if detached {
            return Ok(());
        }
        if rejecting
            && self
                .peers
                .get(&addr)
                .is_some_and(|(peer, _)| peer.client == Client::Nwt)
        {
            let (_, bytes) = self.packet(&Body::RejectFile { packet, file }, Charset::Gbk)?;
            self.socket.send_to(&bytes, addr).await?;
            return Ok(());
        }
        // RELEASEFILES affects the whole packet. Other entries may still be wanted.
        if !outgoing
            && !self
                .pool
                .active
                .values()
                .any(|a| !a.item.outgoing && a.item.addr == addr && a.item.packet == packet)
        {
            let (_, bytes) = self.packet(&Body::Release(packet), Charset::Gbk)?;
            self.socket.send_to(&bytes, addr).await?;
        }
        Ok(())
    }
    pub(super) fn progress(&mut self) {
        let mut expired = vec![];
        for a in self.pool.active.values_mut() {
            let done = a.count.load(Ordering::Relaxed);
            if a.item.done != done {
                a.item.done = done;
                (self.emit)(Event::Transfer {
                    item: a.item.clone(),
                });
            }
            if a.task.is_none() && a.since.elapsed() >= TTL {
                expired.push(a.item.uid.clone())
            }
        }
        for uid in expired {
            self.end(&uid, Stage::Expired, None)
        }
    }
}
