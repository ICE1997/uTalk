//! Terminal transitions are applied once. A transfer can report interruption
//! to its caller while still retaining a failed Classic card for a later pull.
use super::{Active, Pool, Stage, Transfer, classic::Native, failure};
use crate::{Engine, Event, Signal};
use std::io;
use utalk_domain::TransferFailure;

impl Active {
    /// 持久群上传因连接中断而结束时，保留可重试状态。源文件变化仍按失败处理。
    fn interrupted_upload(&self, error: &io::Error) -> bool {
        self.item.outgoing
            && self
                .item
                .group_share
                .as_ref()
                .is_some_and(|share| share.durable)
            && crate::net_errors::is_disconnect(error)
    }

    pub(super) fn terminal_snapshot(&self, outcome: Stage, detail: Option<String>) -> Transfer {
        let mut item = self.item.clone();
        if outcome == Stage::Completed {
            item.interrupted = false;
        }
        if item.interrupted {
            item.stage = Stage::Cancelled;
            item.detail = None;
        } else {
            item.stage = outcome;
            item.detail = detail;
        }
        item.done = self.count.done();
        item.resumed = self.count.resumed();
        item.retained = self.count.retained();
        if !item.outgoing
            && item.retained > 0
            && outcome != Stage::Completed
            && let (Some(share), Some(dir)) = (item.group_share.as_mut(), &self.save_dir)
        {
            share.resume_dir = Some(dir.clone());
        }
        item.paused = false;
        (item.items, item.items_done) = self.count.items();
        item.bps = 0;
        item.rate_kib = 0;
        item
    }

    // Only a started stream with a retained source can be replayed.
    // Explicit cancellation and roster invalidation must retire the ticket.
    fn can_replay(&self, outcome: Stage) -> bool {
        self.item.outgoing
            && self
                .item
                .group_share
                .as_ref()
                .is_some_and(|s| !s.durable || s.ticket.is_some())
            && !self.detached
            && matches!(outcome, Stage::Completed | Stage::Failed)
            && self.item.stage == Stage::Transferring
    }
}

impl Pool {
    fn take_active(&mut self, uid: &str) -> Option<Active> {
        let mut active = self.active.remove(uid)?;
        self.offers.retain(|(key, _)| key != uid);
        self.ready.retain(|(key, _)| key != uid);
        if let Some(task) = active.task.take() {
            task.abort();
        }
        active.update_duration();
        Some(active)
    }

    fn cache_image(&mut self, item: &Transfer, native: &Native) {
        if item.stage == Stage::Completed
            && !item.outgoing
            && let Some(hash) = native.digest
            && let Some(path) = &item.path
        {
            self.image_cache
                .retain(|(id, d, _)| id != &native.device || *d != hash);
            self.image_cache
                .push_front((native.device.clone(), hash, path.clone()));
            self.image_cache.truncate(128);
        }
    }
}

impl Pool {
    fn keep_served(&mut self, item: &Transfer, native: &Native) {
        if item.outgoing
            && item.file.image
            && !item.folder
            && item.group_share.is_none()
            && native.share.is_none()
            && matches!(item.stage, Stage::Completed | Stage::Expired)
            && let Some(digest) = native.digest
            && let Some(path) = &item.path
        {
            let ip = *item.addr.ip();
            self.served.retain(|s| s.ip != ip || s.fid != native.fid);
            self.served.push_front(super::classic::Served {
                ip,
                fid: native.fid,
                path: path.clone(),
                size: item.file.size,
                modified: item.file.modified,
                digest,
            });
            self.served.truncate(128);
        }
    }
}

impl Engine {
    pub(super) fn end(&mut self, uid: &str, outcome: Stage, detail: Option<String>) {
        self.finish_transfer(uid, outcome, detail, None);
    }

    pub(super) fn fail_io(&mut self, uid: &str, error: io::Error) {
        let Some(active) = self.pool.active.get_mut(uid) else {
            return;
        };
        if active.interrupted_upload(&error) {
            active.item.interrupted = true;
        }
        if active.native.is_some() {
            if failure::refused(&error) {
                self.diagnostics.record(Signal::FileRejected);
            } else {
                self.diagnostics.file_error(error.kind());
            }
        }
        // A retried image the sender closes without metadata is gone for good.
        let kind = if active.native.as_ref().is_some_and(|n| n.retry) && failure::refused(&error) {
            active.item.native_image = None;
            TransferFailure::Unavailable
        } else {
            failure::classify(&error)
        };
        // Only the sender (or a group share's retry) can start it again,
        // unless the card can receive a 内网通 image again by itself.
        let recovery = if active.item.outgoing || active.item.group_share.is_some() {
            failure::Recovery::Wait
        } else if active.item.native_image.is_some() {
            failure::Recovery::Receive
        } else {
            failure::Recovery::Resend
        };
        let message = failure::display_message(kind, &error, recovery);
        self.finish_transfer(uid, Stage::Failed, Some(message), Some(kind));
    }

    fn finish_transfer(
        &mut self,
        uid: &str,
        outcome: Stage,
        detail: Option<String>,
        failure: Option<TransferFailure>,
    ) {
        let Some(mut active) = self.pool.take_active(uid) else {
            return;
        };
        let room = self.groups.files.remove(uid).is_some();
        // 仅在本次失败事件上附加原因。中断会转换成取消，重放票据也不继承旧错误。
        let mut item = active.terminal_snapshot(outcome, detail);
        if item.stage == Stage::Failed {
            item.failure = failure;
        }
        if let Some(native) = &active.native {
            if active.count.image_limit.is_some() {
                self.pool.cache_image(&item, native);
            }
            if !room {
                self.pool.keep_served(&item, native);
            }
            self.finish_native_transfer(&item, native, active.detached);
        } else if item.outgoing {
            self.messaging.receipts.forget(item.addr, item.packet);
        }
        if active.can_replay(outcome) {
            // The original outcome controls whether a direct retry is allowed.
            active.item.stage = outcome;
            active.item.interrupted = false;
            self.pool.remember_share(active);
        }
        (self.emit)(Event::Transfer { item });
    }

    fn finish_native_transfer(&self, item: &Transfer, native: &Native, detached: bool) {
        self.native_finished(item, native);
        // A TCP disconnect alone can leave Classic's sender waiting.
        // Close the failed receive task with 1011 (OP=1) so it can retry.
        let failed_download =
            item.stage == Stage::Failed && !item.outgoing && !detached && native.digest.is_none();
        if failed_download || (item.folder && matches!(item.stage, Stage::Failed | Stage::Expired))
        {
            self.signal_file(item, native, Some(1));
        } else if item.stage == Stage::Completed && !item.outgoing {
            self.signal_file(item, native, None);
        }
    }
}
