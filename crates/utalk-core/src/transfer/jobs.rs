//! Every queued stream attempt has a unique Tokio task ID even when the
//! transfer keeps the same journal UID across retries.
use super::{Conflict, Pool, Stage, transfer_error};
use crate::{Engine, folders, nwt_folders, nwt_streams, secure, streams};
use std::{io, path::PathBuf, time::Duration};
use tokio::{
    net::TcpStream,
    task::{AbortHandle, Id, JoinError, JoinSet},
};

pub(crate) enum Job {
    Avatar,
    NativeHeader(io::Result<(TcpStream, nwt_streams::Request)>),
    FolderDownload(String, io::Result<nwt_folders::Download>),
    CachedImage(String, PathBuf, u64),
    NativeDownload(String, io::Result<nwt_streams::Download>),
    Header(io::Result<(TcpStream, Vec<u8>)>),
    Done(String, io::Result<Option<tempfile::TempPath>>),
}

impl Job {
    // A header establishes a transfer and has no previous stream to match.
    // Cached images, unlike avatars, still complete an existing transfer.
    fn is_current(&self, task: Id, pool: &Pool) -> bool {
        let uid = match self {
            Self::Avatar | Self::Header(_) | Self::NativeHeader(_) => return true,
            Self::Done(uid, _)
            | Self::NativeDownload(uid, _)
            | Self::FolderDownload(uid, _)
            | Self::CachedImage(uid, ..) => uid,
        };
        pool.active
            .get(uid)
            .and_then(|active| active.task.as_ref())
            .is_some_and(|running| running.id() == task)
    }
}

/// The actor and its shutdown drain must both receive the task ID. Keep
/// the raw JoinSet private so a completion cannot lose that association.
#[derive(Default)]
pub(crate) struct Jobs(JoinSet<Job>);

impl Jobs {
    pub(super) fn spawn(&mut self, job: impl Future<Output = Job> + Send + 'static) -> AbortHandle {
        self.0.spawn(job)
    }

    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) async fn join_next(&mut self) -> Option<Result<(Id, Job), JoinError>> {
        self.0.join_next_with_id().await
    }

    pub(crate) async fn shutdown(&mut self) {
        self.0.shutdown().await
    }
}

impl Engine {
    pub(crate) async fn job(&mut self, (task, job): (Id, Job)) {
        // Aborting a task cannot discard a result already in the JoinSet.
        // Check before publishing temporary files or changing any counters.
        if !job.is_current(task, &self.pool) {
            return;
        }
        match job {
            Job::Header(Ok((stream, raw))) => {
                if let Ok(packet) = self.codec.decode(&raw) {
                    self.serve(secure::Link::Legacy(stream), packet)
                }
            }
            Job::Avatar | Job::Header(Err(_)) | Job::NativeHeader(Err(_)) => {}
            Job::NativeHeader(Ok((stream, nwt_streams::Request::File(fid)))) => {
                self.serve_native(stream, fid)
            }
            Job::NativeHeader(Ok((stream, nwt_streams::Request::Folder(hello)))) => {
                self.folder_stream(stream, hello)
            }
            Job::FolderDownload(uid, result) => {
                let Some(active) = self.pool.active.get_mut(&uid) else {
                    return;
                };
                let result = result.and_then(|nwt_folders::Download(staging, link)| {
                    active.item.path = Some(folders::publish(
                        staging,
                        &active.item.file.name,
                        matches!(active.conflict, Conflict::Skip),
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
                    Err(error) => {
                        if active.native.is_some() {
                            self.diagnostics.file_error(error.kind());
                        }
                        self.end(&uid, Stage::Failed, Some(transfer_error(&error)))
                    }
                }
            }
            Job::CachedImage(uid, path, size) => {
                if let Some(active) = self.pool.active.get_mut(&uid) {
                    active.item.file.name =
                        path.file_name().unwrap().to_string_lossy().into_owned();
                    active.item.file.size = size;
                    active.item.path = Some(path);
                    active.count.advance(size);
                    self.end(&uid, Stage::Completed, None);
                }
            }
            Job::NativeDownload(uid, result) => {
                let Some(active) = self.pool.active.get_mut(&uid) else {
                    return;
                };
                let result = result.map(|download| {
                    active.item.file.size = download.size;
                    if let Some(ext) = download.extension {
                        active.item.file.name =
                            format!("图片-{}.{}", active.native.as_ref().unwrap().fid, ext);
                    }
                    Some(download.path)
                });
                self.file_done(uid, result)
            }
            Job::Done(uid, result) => self.file_done(uid, result),
        }
    }

    fn file_done(&mut self, uid: String, result: io::Result<Option<tempfile::TempPath>>) {
        let Some(active) = self.pool.active.get_mut(&uid) else {
            return;
        };
        let result = result.and_then(|tmp| {
            if let Some(tmp) = tmp {
                active.item.path = Some(streams::publish(
                    tmp,
                    active.save_as.as_deref().unwrap_or(&active.item.file.name),
                    active.conflict,
                )?)
            }
            Ok(())
        });
        match result {
            Ok(()) => self.end(&uid, Stage::Completed, None),
            Err(error) => {
                if active.item.outgoing
                    && active.item.group_share.as_ref().is_some_and(|s| s.durable)
                    && matches!(
                        error.kind(),
                        io::ErrorKind::ConnectionReset
                            | io::ErrorKind::ConnectionAborted
                            | io::ErrorKind::BrokenPipe
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::UnexpectedEof
                            | io::ErrorKind::NotConnected
                    )
                {
                    active.item.interrupted = true;
                }
                if active.native.is_some() {
                    self.diagnostics.file_error(error.kind());
                }
                self.end(&uid, Stage::Failed, Some(transfer_error(&error)))
            }
        }
    }

    /// 重连前先等下载任务校验并保存可续传的部分。用户主动取消时直接结束，丢弃新增数据。
    pub(crate) async fn interrupt_transfers(&mut self) {
        for active in self.pool.active.values_mut() {
            if active.item.outgoing
                && (active.item.group_share.as_ref().is_some_and(|s| s.durable)
                    || active.item.image_sent_without_download())
            {
                active.item.interrupted = true;
            }
            if active.item.stage != Stage::Transferring {
                continue;
            }
            active.item.interrupted = true;
            if !active.item.outgoing && !active.item.file.image {
                active.count.interrupt();
            }
        }
        let draining = async {
            while self.pool.active.values().any(|active| {
                active.item.interrupted && !active.item.outgoing && !active.item.file.image
            }) {
                let Some(done) = self.pool.jobs.join_next().await else {
                    break;
                };
                // No new connections during shutdown.
                if let Ok((
                    task,
                    job @ (Job::Done(..) | Job::NativeDownload(..) | Job::FolderDownload(..)),
                )) = done
                {
                    self.job((task, job)).await;
                }
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(1), draining).await;
    }
}
