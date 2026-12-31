//! 每个会话只有一个传输池，负责保存邀请、运行中的任务和可重试票据。
//! `invitation` 控制邀请名额，`scheduler` 分配 TCP 并发名额，两者互不占用。
//! `lifecycle` 处理撤回与中断，`completion` 统一结算任务并发出终态事件。
mod acceptance;
mod checked;
pub(super) mod classic;
mod completion;
#[cfg(test)]
pub(crate) mod completion_tests;
mod copy;
mod counter;
mod durable;
mod failure;
mod folder;
pub use folder::takes_folders;
mod group_file;
mod invitation;
mod jobs;
mod lifecycle;
mod peer_stream;
mod progress;
mod publish;
#[cfg(test)]
mod push_tests;
pub(crate) mod reverse;
#[cfg(test)]
mod reverse_tests;
mod scheduler;
pub(crate) mod secure_reverse;
mod share;
mod source;
mod upload;

pub(crate) use acceptance::{Acceptance, PendingDestination};
pub use checked::{CheckedOffer, FileSnapshot};
pub(crate) use copy::{Blocks, CHUNK, IDLE};
pub(crate) use counter::Counter;
pub use durable::{GroupPlan, GroupTarget};
pub(crate) use failure::SourceChange;
pub(crate) use group_file::{FileAccess, GroupFile, GroupFiles};
use jobs::{Job, Jobs};
pub(crate) use publish::publish;
pub(crate) use upload::Upload;
pub use utalk_domain::{GroupShare, Stage, Transfer};

use crate::{
    Action, Error, Folder, Handle, Result, TransferLimits, bandwidth,
    classic::folders as classic_folders, ipmsg::streams,
};
use std::{
    collections::{HashMap, VecDeque},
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

    /// 主动发送 a pending 内网通 file or folder; see `Engine::push_native`.
    pub async fn push(&self, uid: String) -> Result<()> {
        self.request(Action::Push(uid)).await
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
    native: Option<classic::Native>,
    tree: Option<Folder>,
    waiting_share: Option<oneshot::Sender<u64>>,
    waiting_folder: Option<oneshot::Sender<(TcpStream, classic_folders::Hello)>>,
    item: Transfer,
    detached: bool,
    since: Instant,
    created: Instant,
    running: Option<Instant>,
    sample: u64,
    save_as: Option<String>,
    /// Where an accepted download writes, so an interrupted group card can
    /// continue into the same checkpoint.
    save_dir: Option<std::path::PathBuf>,
    source: Option<Upload>,
    snapshot: Option<FileSnapshot>,
    count: Counter,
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
    // Direct 内网通 images already sent, served again to the same IP.
    served: VecDeque<classic::Served>,
    // 尚未发出的邀请，按对端限制待处理数量。
    offers: VecDeque<(String, Vec<u8>)>,
    // 已确认的上传和下载，共享全局并发上限。
    ready: VecDeque<(String, StreamJob)>,
    // 内网通反向连接：等待对方回拨的任务号与正在回拨的连接。
    reverse: reverse::Reverse,
}

impl Pool {
    pub fn can_add(&self, additional: usize) -> bool {
        self.listener.is_some() && self.has_capacity(additional)
    }

    pub(crate) fn has_capacity(&self, additional: usize) -> bool {
        self.active.len() + additional <= MAX_OFFERS
    }

    /// 「允许对方主动发送」 from the transfer settings.
    pub(crate) fn active_send(&self) -> bool {
        self.limits.active_send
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
