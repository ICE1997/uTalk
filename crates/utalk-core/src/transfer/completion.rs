//! Terminal transitions are applied once. A transfer can report interruption
//! to its caller while still retaining a failed Classic card for a later pull.
use super::{Active, Pool, Stage, Transfer, native::Native};
use crate::{Engine, Event};

impl Active {
    fn terminal_snapshot(&self, outcome: Stage, detail: Option<String>) -> Transfer {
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

impl Engine {
    pub(super) fn end(&mut self, uid: &str, outcome: Stage, detail: Option<String>) {
        let Some(mut active) = self.pool.take_active(uid) else {
            return;
        };
        self.groups.files.remove(uid);
        let item = active.terminal_snapshot(outcome, detail);
        if let Some(native) = &active.native {
            if active.count.image_limit.is_some() {
                self.pool.cache_image(&item, native);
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
