mod checked;
mod durable;
pub use durable::{GroupPlan, GroupTarget};
mod folder;
pub use checked::{CheckedOffer, FileSnapshot};
pub(super) mod native;
mod share;
pub(super) const FOLDER_MARKER: &str = "uTalk/folder/1";
use super::*;
use serde::Deserialize;
use std::{collections::VecDeque, path::PathBuf, pin::Pin};
use tokio::{
    fs::File,
    net::{TcpListener, TcpStream},
    task::{AbortHandle, JoinSet},
};
use utalk_protocol::FileMeta;
use uuid::Uuid;

const INVITATIONS_PER_PEER: usize = 3;
const MAX_OFFERS: usize = 128;
const TTL: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    Queued,
    Waiting,
    Transferring,
    Completed,
    Cancelled,
    Rejected,
    Failed,
    Expired,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupShare {
    #[serde(default)]
    pub durable: bool,
    #[serde(default)]
    pub auto_until: i64,
    #[serde(skip)]
    pub plan: Option<Box<GroupPlan>>,
    #[serde(default)]
    pub repeated: bool,
    pub room: String,
    pub member: String,
    /// Classic 3011 share ID. A locally grouped 1009 invitation has no share ticket.
    pub ticket: Option<String>,
    pub post: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Transfer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_share: Option<Box<GroupShare>>,
    /// Document UUID for a single Classic group attachment (not a share ticket).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classic_document: Option<String>,
    pub uid: String,
    pub addr: Addr,
    pub packet: u64,
    pub file: FileMeta,
    #[serde(default)]
    pub folder: bool,
    pub outgoing: bool,
    /// 1005 confirms the inline message. A cached image may never be pulled.
    #[serde(default)]
    pub image_acknowledged: bool,
    pub done: u64,
    #[serde(default)]
    pub resumed: u64,
    #[serde(default)]
    pub retained: u64,
    #[serde(default)]
    pub bps: u64,
    #[serde(default)]
    pub rate_kib: u32,
    /// Time spent in a worker, excluding the queue and explicit pauses.
    #[serde(default)]
    pub elapsed_ms: u64,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub interrupted: bool,
    #[serde(default)]
    pub items: u64,
    #[serde(default)]
    pub items_done: u64,
    pub stage: Stage,
    pub detail: Option<String>,
    pub path: Option<PathBuf>,
}

impl Transfer {
    /// Classic clients may display a cached inline image without a TCP pull.
    /// Never infer transferred bytes or a read receipt from this state.
    pub fn image_sent_without_download(&self) -> bool {
        self.outgoing
            && self.file.image
            && self.done == 0
            && (self.image_acknowledged || self.classic_document.is_some())
            && (matches!(self.stage, Stage::Waiting | Stage::Expired)
                || (self.stage == Stage::Cancelled && self.interrupted))
    }
}

pub(super) struct Source {
    uid: Uuid,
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
        let source = Source::open(path, image).await?;
        self.request(Action::Offer(to, user, host, Box::new(source)))
            .await
    }
}
impl Source {
    pub(super) async fn open(path: PathBuf, image: bool) -> Result<Self> {
        Self::open_file(path, image, false).await
    }

    /// The desktop has already checked the entire path and holds it against
    /// replacement. Keep the contents immutable until this transfer completes.
    pub(crate) async fn open_reviewed(path: PathBuf, image: bool) -> Result<Self> {
        Self::open_file(path, image, true).await
    }

    async fn open_file(path: PathBuf, image: bool, _reviewed: bool) -> Result<Self> {
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or(Error::File)?
            .to_owned();
        if !tokio::fs::symlink_metadata(&path).await?.is_file() {
            return Err(Error::File);
        }
        let mut options = tokio::fs::OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        if _reviewed {
            options.share_mode(1); // FILE_SHARE_READ
        }
        let file = options.open(&path).await?;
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
        Ok(Source {
            uid: Uuid::new_v4(),
            file,
            meta,
            path,
        })
    }
}
impl Handle {
    pub async fn accept(&self, uid: String, dir: PathBuf) -> Result<()> {
        self.request(Action::Accept(uid, dir, None, Conflict::Rename))
            .await
    }
    pub async fn accept_unless_exists(&self, uid: String, dir: PathBuf) -> Result<()> {
        self.request(Action::Accept(uid, dir, None, Conflict::Skip))
            .await
    }
    pub async fn accept_as_unless_exists(&self, uid: String, destination: PathBuf) -> Result<()> {
        self.accept_named(uid, destination, Conflict::Skip).await
    }
    pub async fn accept_as(&self, uid: String, destination: PathBuf) -> Result<()> {
        self.accept_named(uid, destination, Conflict::Rename).await
    }
    /// Destination must come from the native overwrite confirmation dialog.
    pub async fn accept_confirmed(&self, uid: String, destination: PathBuf) -> Result<()> {
        let policy = match tokio::fs::symlink_metadata(&destination).await {
            Ok(m) if m.is_file() => Conflict::Replace {
                len: m.len(),
                modified: m.modified()?,
            },
            Ok(_) => return Err(Error::File),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Conflict::Skip,
            Err(e) => return Err(e.into()),
        };
        self.accept_named(uid, destination, policy).await
    }
    async fn accept_named(
        &self,
        uid: String,
        destination: PathBuf,
        policy: Conflict,
    ) -> Result<()> {
        let name = destination
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(Error::File)?
            .to_owned();
        let dir = destination.parent().ok_or(Error::File)?.to_owned();
        if !dir.is_absolute() || name.contains(['/', '\\', ':']) {
            return Err(Error::File);
        }
        self.request(Action::Accept(uid, dir, Some(name), policy))
            .await
    }
    pub async fn set_transfer_limits(&self, limits: TransferLimits) -> Result<()> {
        self.request(Action::Limits(limits)).await
    }
    pub async fn tune_transfer(&self, uid: String, rate: Option<u32>, first: bool) -> Result<()> {
        self.request(Action::Tune(uid, rate, first)).await
    }
    pub async fn pause(&self, uid: String, paused: bool) -> Result<()> {
        self.request(Action::Pause(uid, paused)).await
    }
    pub async fn cancel(&self, uid: String) -> Result<()> {
        self.request(Action::Cancel(uid)).await
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) enum Conflict {
    #[default]
    Rename,
    Skip,
    Replace {
        len: u64,
        modified: std::time::SystemTime,
    },
}

struct Active {
    conflict: Conflict,
    native: Option<native::Native>,
    tree: Option<Folder>,
    waiting_share: Option<oneshot::Sender<u64>>,
    waiting_folder: Option<oneshot::Sender<(TcpStream, nwt_folders::Hello)>>,
    item: Transfer,
    detached: bool,
    since: Instant,
    created: Instant,
    running: Option<Instant>,
    sample: u64,
    save_as: Option<String>,
    source: Option<File>,
    snapshot: Option<FileSnapshot>,
    count: streams::Counter,
    task: Option<AbortHandle>,
}

impl Active {
    fn update_duration(&mut self) {
        if let Some(start) = &mut self.running {
            let now = Instant::now();
            let elapsed = now.duration_since(*start).as_millis() as u64;
            self.item.elapsed_ms = self.item.elapsed_ms.saturating_add(elapsed);
            *start += Duration::from_millis(elapsed);
        }
    }
}

pub(super) enum Job {
    Avatar,
    NativeHeader(io::Result<(TcpStream, nwt_streams::Request)>),
    FolderDownload(String, io::Result<nwt_folders::Download>),
    CachedImage(String, PathBuf, u64),
    NativeDownload(String, io::Result<nwt_streams::Download>),
    Header(io::Result<(TcpStream, Vec<u8>)>),
    Done(String, io::Result<Option<tempfile::TempPath>>),
}
type StreamJob = Pin<Box<dyn Future<Output = Job> + Send>>;
#[derive(Default)]
pub(super) struct Pool {
    limits: TransferLimits,
    bandwidth: bandwidth::Bandwidth,
    pub listener: Option<TcpListener>,
    pub jobs: JoinSet<Job>,
    active: HashMap<String, Active>,
    replay: VecDeque<Active>,
    image_cache: VecDeque<(String, [u8; 16], PathBuf)>,
    // Hold back further invitations until the recipient handles a previous one.
    offers: VecDeque<(String, Vec<u8>)>,
    // Uploads and accepted downloads share a single bounded set of TCP workers.
    ready: VecDeque<(String, StreamJob)>,
}
fn transfer_error(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::StorageFull => "磁盘空间不足，请释放空间或更换接收目录后重试".into(),
        io::ErrorKind::PermissionDenied => "无法读写文件，请检查权限或文件占用".into(),
        io::ErrorKind::NotFound => "文件或目录不存在，请核对原路径".into(),
        io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::BrokenPipe => "连接已中断，请等待对方上线后重试".into(),
        io::ErrorKind::TimedOut => "传输超时，请检查网络和限速设置".into(),
        _ => e.to_string(),
    }
}
#[test]
fn report_local_storage_failures() {
    assert!(transfer_error(&io::ErrorKind::StorageFull.into()).contains("磁盘空间不足"));
    assert!(transfer_error(&io::ErrorKind::PermissionDenied.into()).contains("权限"));
}
fn promote_uid<T>(queue: &mut VecDeque<(String, T)>, uid: &str) -> bool {
    let Some(index) = queue.iter().position(|(key, _)| key == uid) else {
        return false;
    };
    queue.make_contiguous()[..=index].rotate_right(1);
    true
}

#[test]
fn priority_is_stable_within_the_runnable_queue() {
    let mut q = VecDeque::from([("a".into(), 1), ("b".into(), 2), ("c".into(), 3)]);
    assert!(!promote_uid(&mut q, "missing"));
    assert!(promote_uid(&mut q, "c"));
    assert_eq!(q.into_iter().map(|p| p.1).collect::<Vec<_>>(), [3, 1, 2]);
}

impl Pool {
    fn can_advertise(&self, addr: Addr) -> bool {
        // Waiting for a person to click Accept must not block other contacts.
        // A queued upload with an open TCP request already used an invitation.
        self.active
            .values()
            .filter(|a| {
                a.item.addr == addr
                    && a.item.outgoing
                    && (a.item.stage != Stage::Queued || a.source.is_none())
            })
            .take(INVITATIONS_PER_PEER)
            .count()
            < INVITATIONS_PER_PEER
    }
    pub fn can_add(&self, n: usize) -> bool {
        self.listener.is_some() && self.has_capacity(n)
    }
    pub(crate) fn has_capacity(&self, n: usize) -> bool {
        self.active.len() + n <= MAX_OFFERS
    }
    pub fn listen(&self) -> bool {
        self.jobs.len() < MAX_OFFERS + 16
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
        space: Option<String>,
    ) -> Result<Transfer> {
        self.route(addr)?;
        let peer = &self.peers.get(&addr).ok_or(Error::Offline)?.0;
        if peer.user != user || peer.host != host {
            return Err(Error::Offline);
        }
        if !self.pool.can_add(1) {
            return Err(Error::Capacity);
        }
        let mut meta = source.meta.clone();
        meta.image &= peer.clipboard;
        let msg = if let Some(data) = space {
            Body::Space {
                data,
                file: Some(meta),
            }
        } else {
            Body::Files {
                content: String::new(),
                files: vec![meta],
                receipt: true,
            }
        };
        let (id, deferred) = if self.pool.can_advertise(addr)
            && !self
                .pool
                .offers
                .iter()
                .any(|(id, _)| self.pool.active[id].item.addr == addr)
        {
            (self.send_packet(addr, &msg, peer.charset).await?, None)
        } else {
            let (id, bytes) = self.packet(&msg, peer.charset)?;
            (id, Some(bytes))
        };
        Ok(self.invite_with_id(
            source.uid,
            addr,
            id,
            source.meta,
            Some((source.file, source.path)),
            deferred,
        ))
    }

    pub(super) fn invite(
        &mut self,
        addr: Addr,
        packet: u64,
        file: FileMeta,
        source: Option<(File, PathBuf)>,
        deferred: Option<Vec<u8>>,
    ) -> Transfer {
        self.invite_with_id(Uuid::new_v4(), addr, packet, file, source, deferred)
    }

    fn invite_with_id(
        &mut self,
        uid: Uuid,
        addr: Addr,
        packet: u64,
        file: FileMeta,
        source: Option<(File, PathBuf)>,
        deferred: Option<Vec<u8>>,
    ) -> Transfer {
        let (source, path) = source.unzip();
        let item = Transfer {
            uid: uid.to_string(),
            addr,
            packet,
            file,
            outgoing: source.is_some(),
            folder: false,
            group_share: None,
            classic_document: None,
            image_acknowledged: false,
            done: 0,
            resumed: 0,
            retained: 0,
            bps: 0,
            rate_kib: 0,
            elapsed_ms: 0,
            paused: false,
            interrupted: false,
            items: 0,
            items_done: 0,
            stage: if deferred.is_some() {
                Stage::Queued
            } else {
                Stage::Waiting
            },
            detail: None,
            path,
        };
        if let Some(bytes) = deferred {
            self.pool.offers.push_back((item.uid.clone(), bytes));
        }
        self.pool.active.insert(
            item.uid.clone(),
            Active {
                conflict: Conflict::Rename,
                native: None,
                tree: None,
                waiting_folder: None,
                waiting_share: None,
                item: item.clone(),
                detached: false,
                snapshot: None,
                source,
                since: Instant::now(),
                sample: 0,
                created: Instant::now(),
                running: None,
                save_as: None,
                count: streams::Counter::limited(self.pool.bandwidth.select(item.outgoing)),
                task: None,
            },
        );
        item
    }

    pub(super) async fn promote(&mut self) {
        while !self.pool.offers.is_empty() && self.pending.len() < 256 {
            let Some(index) = self
                .pool
                .offers
                .iter()
                .position(|(uid, _)| self.pool.can_advertise(self.pool.active[uid].item.addr))
            else {
                break;
            };
            let (uid, bytes) = self.pool.offers.remove(index).unwrap();
            let t = &self.pool.active[&uid].item;
            if let Err(e) = self.dispatch(t.addr, t.packet, bytes).await {
                self.end(&uid, Stage::Failed, Some(e.to_string()));
                continue;
            }
            let a = self.pool.active.get_mut(&uid).unwrap();
            a.since = Instant::now();
            a.item.stage = Stage::Waiting;
            (self.emit)(Event::Transfer {
                item: a.item.clone(),
            });
        }
        self.schedule();
    }

    fn enqueue(&mut self, uid: String, job: impl Future<Output = Job> + Send + 'static) {
        self.pool.ready.push_back((uid.clone(), Box::pin(job)));
        self.schedule();
        let a = self.pool.active.get_mut(&uid).unwrap();
        if a.task.is_none() {
            a.item.stage = Stage::Queued;
            (self.emit)(Event::Transfer {
                item: a.item.clone(),
            });
        }
    }
    pub(super) fn configure_transfers(&mut self, limits: TransferLimits) -> Result<()> {
        limits.validate()?;
        self.pool.bandwidth.upload.set(limits.upload_kib);
        self.pool.bandwidth.download.set(limits.download_kib);
        self.pool.limits = limits;
        self.schedule();
        Ok(())
    }
    fn schedule(&mut self) {
        let parallel = usize::from(self.pool.limits.parallel);
        if self.pool.ready.is_empty() {
            return;
        }
        let mut running = self
            .pool
            .active
            .values()
            .filter(|a| a.task.is_some())
            .count();
        while running < parallel && !self.pool.ready.is_empty() {
            // Give opened TCP requests priority. Reserve one worker for them
            // when both peers have offers, so two full download queues cannot deadlock.
            let upload = self
                .pool
                .ready
                .iter()
                .position(|(id, _)| self.pool.active[id].item.outgoing);
            if upload.is_none()
                && running == parallel - 1
                && self
                    .pool
                    .active
                    .values()
                    .any(|a| a.item.outgoing && a.item.stage == Stage::Waiting)
                && !self
                    .pool
                    .active
                    .values()
                    .any(|a| a.item.outgoing && a.task.is_some())
            {
                break;
            }
            let (uid, job) = self.pool.ready.remove(upload.unwrap_or(0)).unwrap();
            let a = self.pool.active.get_mut(&uid).unwrap();
            a.item.stage = Stage::Transferring;
            a.sample = a.item.done.saturating_sub(a.count.resumed());
            a.since = Instant::now();
            a.running = Some(a.since);
            a.task = Some(self.pool.jobs.spawn(job));
            (self.emit)(Event::Transfer {
                item: a.item.clone(),
            });
            running += 1;
        }
    }
    pub(super) fn tune(&mut self, uid: &str, rate: Option<u32>, first: bool) -> Result<()> {
        if rate.is_some_and(|k| !matches!(k, 0 | 64..=1048576)) {
            return Err(Error::Room("单项限速须为 0 或 64 至 1048576 KiB/s"));
        }
        let a = self.pool.active.get_mut(uid).ok_or(Error::Inactive)?;
        if first
            && !(promote_uid(&mut self.pool.ready, uid) || promote_uid(&mut self.pool.offers, uid))
        {
            return Err(Error::Room("该任务已离开排队列表"));
        }
        if let Some(rate) = rate {
            a.count.limit(rate);
            a.item.rate_kib = rate;
            (self.emit)(Event::Transfer {
                item: a.item.clone(),
            });
        }
        Ok(())
    }
    pub(super) fn pause_file(&mut self, uid: &str, paused: bool) -> Result<()> {
        let a = self.pool.active.get_mut(uid).ok_or(Error::Inactive)?;
        if a.item.stage != Stage::Transferring || a.task.is_none() {
            return Err(Error::Inactive);
        }
        if a.item.paused == paused {
            return Ok(());
        }
        a.update_duration();
        a.running = (!paused).then(Instant::now);
        a.count.pause(paused);
        a.item.paused = paused;
        a.item.bps = 0;
        a.item.done = a.count.done();
        a.sample = a.item.done.saturating_sub(a.count.resumed());
        a.since = Instant::now();
        (self.emit)(Event::Transfer {
            item: a.item.clone(),
        });
        Ok(())
    }
    pub(super) async fn accept_file(
        &mut self,
        uid: String,
        dir: PathBuf,
        name: Option<String>,
        conflict: Conflict,
    ) -> Result<()> {
        let a = self.pool.active.get_mut(&uid).ok_or(Error::Inactive)?;
        if a.item.outgoing || a.item.stage != Stage::Waiting {
            return Err(Error::Inactive);
        }
        let target = dir.join(name.as_deref().unwrap_or(&a.item.file.name));
        if matches!(conflict, Conflict::Skip) && tokio::fs::try_exists(&target).await? {
            return self
                .cancel_with_detail(&uid, Some("已跳过同名项目".into()))
                .await;
        }
        a.conflict = conflict;
        let a = &self.pool.active[&uid];
        if a.item.folder {
            if name.is_some() {
                return Err(Error::Folder("请为文件夹选择接收目录"));
            }
            return self.accept_folder(uid, dir);
        }
        if let Some(n) = a.native.clone() {
            return self.accept_native(uid, dir, name, n, None);
        }
        let addr = a.item.addr;
        let route = self.route(addr)?;
        let peer = &self.peers.get(&addr).ok_or(Error::Offline)?.0;
        let charset = peer.charset;
        let packet = a.item.packet;
        let meta = a.item.file.clone();
        let file = meta.id;
        let count = match &route {
            Some((_, key)) if peer.resume && !meta.image => a
                .count
                .with_source(resume::Source::Secure(format!("file/{key}\0{}", meta.name))),
            _ => a.count.clone(),
        };
        let codec = self.codec.clone();
        let id = self.next_packet_id();
        let req = move |offset| {
            codec
                .encode(
                    id,
                    &Body::GetFile {
                        packet,
                        file,
                        offset,
                    },
                    charset,
                )
                .map_err(io::Error::other)
        };
        self.pool.active.get_mut(&uid).unwrap().save_as = name;
        let bind = *self.cfg.bind.ip();
        self.enqueue(uid.clone(), async move {
            Job::Done(
                uid,
                streams::download(bind, addr, req, &dir, &meta, count, route)
                    .await
                    .map(Some),
            )
        });
        Ok(())
    }

    pub(super) fn serve(&mut self, stream: secure::Link, req: Packet) {
        let Body::GetFile {
            packet,
            file,
            offset,
        } = req.body
        else {
            return;
        };
        let Ok((SocketAddr::V4(remote), key)) = stream.peer() else {
            return;
        };
        let Some(a) = self.pool.active.values_mut().find(|a| {
            let t = &a.item;
            a.native.is_none()
                && t.outgoing
                && t.stage == Stage::Waiting
                && t.addr.ip() == remote.ip()
                && t.packet == packet
                && t.file.id == file
                && offset < t.file.size
                && self.peers.get(&t.addr).is_some_and(|(p, _)| {
                    !p.changed
                        && p.fingerprint.as_deref() == key
                        && p.user == req.user
                        && p.host == req.host
                })
        }) else {
            return;
        };
        if a.item.folder {
            if offset != 0 || !matches!(stream, secure::Link::Secure(_)) {
                return;
            }
            let Some(folder) = a.tree.take() else { return };
            self.pending.remove(&(a.item.addr, packet));
            let uid = a.item.uid.clone();
            let count = a.count.clone();
            self.enqueue(uid.clone(), async move {
                Job::Done(
                    uid,
                    nwt_folders::upload(stream, packet.to_string(), folder, count)
                        .await
                        .map(|_| None),
                )
            });
            return;
        }
        let Some(source) = a.source.take() else {
            return;
        };
        let t = &mut a.item;
        self.pending.remove(&(t.addr, packet));
        t.done = offset;
        let uid = t.uid.clone();
        let size = t.file.size;
        let count = a.count.clone();
        count.reused(offset);
        self.enqueue(uid.clone(), async move {
            Job::Done(
                uid,
                streams::upload(source, stream, offset, size, count)
                    .await
                    .map(|_| None),
            )
        });
    }

    pub(super) async fn job(&mut self, job: Job) {
        match job {
            Job::Header(Ok((stream, raw))) => {
                if let Ok(packet) = self.codec.decode(&raw) {
                    self.serve(secure::Link::Legacy(stream), packet)
                }
            }
            Job::Avatar | Job::Header(Err(_)) | Job::NativeHeader(Err(_)) => {}
            Job::NativeHeader(Ok((stream, nwt_streams::Request::File(fid)))) => {
                self.serve_native(stream, fid).await
            }
            Job::NativeHeader(Ok((stream, nwt_streams::Request::Folder(hello)))) => {
                self.folder_stream(stream, hello)
            }
            Job::FolderDownload(uid, result) => {
                let Some(a) = self.pool.active.get_mut(&uid) else {
                    return;
                };
                let result = result.and_then(|nwt_folders::Download(staging, link)| {
                    a.item.path = Some(folders::publish(
                        staging,
                        &a.item.file.name,
                        matches!(a.conflict, Conflict::Skip),
                    )?);
                    Ok(link)
                });
                match result {
                    Ok(link) => {
                        // Flush the final receipt before Completed can trigger shutdown.
                        // Publication is irreversible, even if the sender disconnected.
                        let _ = tokio::time::timeout(
                            Duration::from_millis(500),
                            nwt_folders::finish(link),
                        )
                        .await;
                        self.end(&uid, Stage::Completed, None)
                    }
                    Err(e) => {
                        if a.native.is_some() {
                            self.diagnostics.file_error(e.kind());
                        }
                        self.end(&uid, Stage::Failed, Some(transfer_error(&e)))
                    }
                }
            }
            Job::CachedImage(uid, path, size) => {
                if let Some(a) = self.pool.active.get_mut(&uid) {
                    a.item.file.name = path.file_name().unwrap().to_string_lossy().into_owned();
                    a.item.file.size = size;
                    a.item.path = Some(path);
                    a.count.advance(size);
                    self.end(&uid, Stage::Completed, None);
                }
            }
            Job::NativeDownload(uid, result) => {
                let Some(a) = self.pool.active.get_mut(&uid) else {
                    return;
                };
                let result = result.map(|download| {
                    a.item.file.size = download.size;
                    if let Some(ext) = download.extension {
                        a.item.file.name =
                            format!("图片-{}.{}", a.native.as_ref().unwrap().fid, ext);
                    }
                    Some(download.path)
                });
                self.file_done(uid, result)
            }
            Job::Done(uid, result) => self.file_done(uid, result),
        }
    }

    fn file_done(&mut self, uid: String, result: io::Result<Option<tempfile::TempPath>>) {
        let Some(a) = self.pool.active.get_mut(&uid) else {
            return;
        };
        let result = result.and_then(|tmp| {
            if let Some(tmp) = tmp {
                a.item.path = Some(streams::publish(
                    tmp,
                    a.save_as.as_deref().unwrap_or(&a.item.file.name),
                    a.conflict,
                )?)
            }
            Ok(())
        });
        match result {
            Ok(()) => self.end(&uid, Stage::Completed, None),
            Err(e) => {
                if a.item.outgoing
                    && a.item.group_share.as_ref().is_some_and(|s| s.durable)
                    && matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionReset
                            | io::ErrorKind::ConnectionAborted
                            | io::ErrorKind::BrokenPipe
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::UnexpectedEof
                            | io::ErrorKind::NotConnected
                    )
                {
                    a.item.interrupted = true;
                }
                if a.native.is_some() {
                    self.diagnostics.file_error(e.kind());
                }
                self.end(&uid, Stage::Failed, Some(transfer_error(&e)))
            }
        }
    }

    fn end(&mut self, uid: &str, stage: Stage, detail: Option<String>) {
        let Some(mut a) = self.pool.active.remove(uid) else {
            return;
        };
        self.room_files.remove(uid);
        self.pool.offers.retain(|(key, _)| key != uid);
        self.pool.ready.retain(|(key, _)| key != uid);
        if let Some(task) = a.task.take() {
            task.abort()
        }
        a.update_duration();
        let mut item = a.item.clone();
        // A failed stream can still be pulled from the original Classic card.
        // Explicit cancellation and roster invalidation must retire the ticket.
        let replay_stage = stage;
        let (stage, detail) = if stage == Stage::Completed {
            item.interrupted = false;
            (stage, detail)
        } else if item.interrupted {
            (Stage::Cancelled, None)
        } else {
            (stage, detail)
        };
        item.done = a.count.done();
        item.resumed = a.count.resumed();
        item.retained = a.count.retained();
        item.paused = false;
        (item.items, item.items_done) = a.count.items();
        item.bps = 0;
        item.rate_kib = 0;
        item.stage = stage;
        item.detail = detail;
        if let Some(n) = &a.native {
            if stage == Stage::Completed
                && !item.outgoing
                && a.count.image_limit.is_some()
                && let Some(hash) = n.digest
                && let Some(path) = &item.path
            {
                self.pool
                    .image_cache
                    .retain(|(id, d, _)| id != &n.device || *d != hash);
                self.pool
                    .image_cache
                    .push_front((n.device.clone(), hash, path.clone()));
                self.pool.image_cache.truncate(128);
            }
            self.native_finished(&item, n);
            // A TCP disconnect alone can leave Classic's sender waiting.
            // Close the failed receive task with 1011 (OP=1) so it can retry.
            let failed_download =
                stage == Stage::Failed && !item.outgoing && !a.detached && n.digest.is_none();
            if failed_download || (item.folder && matches!(stage, Stage::Failed | Stage::Expired)) {
                self.signal_file(&item, n, Some(1))
            } else if stage == Stage::Completed && !item.outgoing {
                self.signal_file(&item, n, None)
            }
        } else if item.outgoing {
            self.pending.remove(&(item.addr, item.packet));
        }
        if item.outgoing
            && item
                .group_share
                .as_ref()
                .is_some_and(|s| !s.durable || s.ticket.is_some())
            && !a.detached
            && matches!(replay_stage, Stage::Completed | Stage::Failed)
            && a.item.stage == Stage::Transferring
        {
            // Retain the outcome so a completed or rejected offer cannot be
            // converted to a direct invitation by a stale receipt.
            a.item.stage = replay_stage;
            a.item.interrupted = false;
            self.pool.remember_share(a);
        }
        (self.emit)(Event::Transfer { item });
    }

    // A session replacement would otherwise abort all file workers before
    // Cache::finish can validate and retain their partial downloads. Explicit
    // user cancellation still goes straight to end() and discards new data.
    pub(super) async fn interrupt_transfers(&mut self) {
        for a in self.pool.active.values_mut() {
            if a.item.outgoing
                && (a.item.group_share.as_ref().is_some_and(|s| s.durable)
                    || a.item.image_sent_without_download())
            {
                a.item.interrupted = true;
            }
            if a.item.stage != Stage::Transferring {
                continue;
            }
            a.item.interrupted = true;
            if !a.item.outgoing && !a.item.file.image {
                a.count.interrupt();
            }
        }
        let draining = async {
            while self
                .pool
                .active
                .values()
                .any(|a| a.item.interrupted && !a.item.outgoing && !a.item.file.image)
            {
                let Some(done) = self.pool.jobs.join_next().await else {
                    break;
                };
                // No new connections during shutdown.
                if let Ok(
                    job @ (Job::Done(..) | Job::NativeDownload(..) | Job::FolderDownload(..)),
                ) = done
                {
                    self.job(job).await;
                }
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(1), draining).await;
    }

    pub(crate) fn bind_classic_document(&mut self, item: &mut Transfer, document: &str) {
        item.classic_document = Some(document.to_owned());
        self.pool
            .active
            .get_mut(&item.uid)
            .unwrap()
            .item
            .classic_document = item.classic_document.clone();
    }

    // A peer can only withdraw its own attachment in this room. Invalidate
    // outstanding offers and the sender's retry tickets, never a saved path.
    pub(crate) fn withdraw_classic(&mut self, room: &str, author: &str, target: &str, mine: bool) {
        if mine {
            self.pool
                .invalidate_shares(|s| s.room == room && s.post == target);
        }
        let ids: Vec<_> = self
            .pool
            .active
            .values()
            .filter(|a| {
                a.created.elapsed() < Duration::from_secs(120)
                    && a.item.outgoing == mine
                    && a.item.classic_document.as_deref() == Some(target)
                    && self
                        .room_files
                        .get(&a.item.uid)
                        .is_some_and(|(id, uid)| id == room && (mine || uid == author))
            })
            .map(|a| a.item.uid.clone())
            .collect();
        for uid in ids {
            self.end(&uid, Stage::Cancelled, None);
        }
    }

    pub(super) fn terminate(&mut self, filter: impl Fn(&Transfer) -> bool, stage: Stage) {
        self.terminate_matching(filter, stage, false)
    }
    pub(super) fn terminate_legacy(&mut self, filter: impl Fn(&Transfer) -> bool, stage: Stage) {
        self.terminate_matching(filter, stage, true)
    }
    fn terminate_matching(
        &mut self,
        filter: impl Fn(&Transfer) -> bool,
        stage: Stage,
        legacy: bool,
    ) {
        if !legacy {
            self.pool.replay.retain(|a| !filter(&a.item));
        }
        let keys: Vec<_> = self
            .pool
            .active
            .values()
            .filter(|a| (!legacy || a.native.is_none()) && filter(&a.item))
            .map(|a| a.item.uid.clone())
            .collect();
        for uid in keys {
            self.end(&uid, stage, None)
        }
    }
    pub(super) fn peer_left(&mut self, addr: Addr) {
        self.pool.replay.retain(|a| a.item.addr != addr);
        // Peer disappearance is distinct from a remote refusal or a local cancel.
        for a in self.pool.active.values_mut().filter(|a| {
            a.item.addr == addr
                && a.item.outgoing
                && a.item.group_share.is_none()
                && !a.item.file.image
        }) {
            a.item.interrupted = true;
        }
        // UDP EXIT can overtake the tail of an accepted TCP download. Let the
        // existing stream finish or time out; never signal a new owner of this IP.
        self.terminate(
            |t| t.addr == addr && (t.outgoing || t.stage != Stage::Transferring),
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
        if let Some(index) = self.pool.replay.iter().position(|a| {
            a.item.uid == uid && a.item.group_share.as_ref().is_some_and(|s| s.durable)
        }) {
            self.pool.replay.remove(index);
            return Ok(());
        }
        self.cancel_with_detail(uid, None).await
    }
    async fn cancel_with_detail(&mut self, uid: &str, detail: Option<String>) -> Result<()> {
        let a = self.pool.active.get(uid).ok_or(Error::Inactive)?;
        let (addr, packet, outgoing) = (a.item.addr, a.item.packet, a.item.outgoing);
        let file = a.item.file.id;
        let rejecting = !outgoing && a.item.stage == Stage::Waiting;
        let detached = a.detached || a.native.is_some();
        if let Some(n) = &a.native
            && !a.detached
        {
            self.signal_file(&a.item, n, Some(if rejecting { 3 } else { 1 }))
        }
        self.end(
            uid,
            if rejecting {
                Stage::Rejected
            } else {
                Stage::Cancelled
            },
            detail,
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
            self.transmit(addr, None, &bytes).await?;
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
            self.transmit(addr, None, &bytes).await?;
        }
        Ok(())
    }
    pub(super) fn progress(&mut self) {
        self.pool.replay.retain(|a| a.since.elapsed() < TTL);
        let mut expired = vec![];
        for a in self.pool.active.values_mut() {
            a.update_duration();
            let done = a.count.done();
            a.item.resumed = a.count.resumed().min(done);
            let sent = done - a.item.resumed;
            let previous = a.item.bps;
            let elapsed = a.since.elapsed();
            if !a.item.paused && a.task.is_some() && elapsed >= Duration::from_millis(500) {
                a.item.bps = (sent.saturating_sub(a.sample) as f64 / elapsed.as_secs_f64()) as u64;
                a.sample = sent;
                a.since = Instant::now();
            }
            let items = a.count.items();
            if a.item.done != done
                || previous != a.item.bps
                || items != (a.item.items, a.item.items_done)
            {
                (a.item.items, a.item.items_done) = items;
                a.item.done = done;
                (self.emit)(Event::Transfer {
                    item: a.item.clone(),
                });
            }
            if a.item.stage == Stage::Waiting && elapsed >= TTL {
                expired.push(a.item.uid.clone())
            }
        }
        for uid in expired {
            self.end(&uid, Stage::Expired, None)
        }
    }
}
