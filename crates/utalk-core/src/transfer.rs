//! 每个会话只有一个传输池，负责保存邀请、运行中的任务和可重试票据。
//! `invitation` 控制邀请名额，`scheduler` 分配 TCP 并发名额，两者互不占用。
//! `lifecycle` 处理撤回与中断，`completion` 统一结算任务并发出终态事件。
mod acceptance;
mod checked;
mod completion;
#[cfg(test)]
mod completion_tests;
mod durable;
mod folder;
mod group_file;
mod invitation;
mod jobs;
mod lifecycle;
pub(super) mod native;
mod peer_stream;
mod progress;
mod scheduler;
mod share;
mod source;
mod upload;

pub(crate) use acceptance::{Acceptance, PendingDestination};
pub use checked::{CheckedOffer, FileSnapshot};
pub use durable::{GroupPlan, GroupTarget};
pub(crate) use group_file::{FileAccess, GroupFile, GroupFiles};
use jobs::{Job, Jobs};
pub(crate) use upload::Upload;
pub use utalk_domain::{GroupShare, Stage, Transfer};

use crate::{
    Action, Error, Folder, Handle, Result, TransferLimits, bandwidth, nwt_folders, streams,
};
use std::{
    collections::{HashMap, VecDeque},
    io,
    path::PathBuf,
    pin::Pin,
    sync::Arc,
    time::Duration,
};
use tokio::{
    fs::File,
    net::{TcpListener, TcpStream},
    sync::oneshot,
    task::AbortHandle,
    time::Instant,
};
use utalk_protocol::FileMeta;
use uuid::Uuid;

pub(super) const FOLDER_MARKER: &str = "uTalk/folder/1";
const MAX_OFFERS: usize = 128;
const TTL: Duration = Duration::from_secs(600);

impl From<utalk_domain::InvalidFileName> for Error {
    fn from(_: utalk_domain::InvalidFileName) -> Self {
        Self::Wire(utalk_protocol::Error::FileName)
    }
}

pub(super) struct Source<F = File> {
    uid: Uuid,
    file: F,
    meta: FileMeta,
    path: PathBuf,
}

impl Handle {
    pub async fn set_transfer_limits(&self, limits: TransferLimits) -> Result<()> {
        self.request(Action::Limits(limits)).await
    }

    pub async fn tune_transfer(
        &self,
        uid: String,
        rate_kib: Option<u32>,
        move_to_front: bool,
    ) -> Result<()> {
        self.request(Action::Tune {
            uid,
            rate_kib,
            move_to_front,
        })
        .await
    }

    pub async fn pause(&self, uid: String, paused: bool) -> Result<()> {
        self.request(Action::Pause { uid, paused }).await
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

/// 会话内部的任务状态。`item` 供界面和日志使用，句柄和队列只在本次连接有效。
struct Active {
    accept_token: Option<Arc<()>>,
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
    source: Option<Upload>,
    snapshot: Option<FileSnapshot>,
    count: streams::Counter,
    task: Option<AbortHandle>,
}

type StreamJob = Pin<Box<dyn Future<Output = Job> + Send>>;
#[derive(Default)]
pub(super) struct Pool {
    limits: TransferLimits,
    bandwidth: bandwidth::Bandwidth,
    pub listener: Option<TcpListener>,
    pub jobs: Jobs,
    active: HashMap<String, Active>,
    replay: VecDeque<Active>,
    image_cache: VecDeque<(String, [u8; 16], PathBuf)>,
    // 尚未发出的邀请，按对端限制待处理数量。
    offers: VecDeque<(String, Vec<u8>)>,
    // 已确认的上传和下载，共享全局并发上限。
    ready: VecDeque<(String, StreamJob)>,
}

impl Pool {
    pub fn can_add(&self, additional: usize) -> bool {
        self.listener.is_some() && self.has_capacity(additional)
    }

    pub(crate) fn has_capacity(&self, additional: usize) -> bool {
        self.active.len() + additional <= MAX_OFFERS
    }

    pub fn listen(&self) -> bool {
        self.jobs.len() < MAX_OFFERS + 16
    }

    pub fn read_header(&mut self, stream: TcpStream) {
        if !self.active.values().any(|active| active.source.is_some()) {
            return;
        }
        self.jobs
            .spawn(async move { Job::Header(streams::handshake(stream).await) });
    }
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
