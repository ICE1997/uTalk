//! Invalidate pending work on grant, roster, peer or source changes.
use super::{Draft, INVALID, ROOM_CHANGED, Status, queued};
use crate::mcp::{Live, Registry};
use std::time::Duration;
use utalk_storage::journal::Notice;

impl Live {
    pub(in crate::mcp) fn invalidate_drafts(&mut self, new: &Registry) -> bool {
        let count = self.drafts.len();
        self.drafts.retain(|d| {
            new.enabled
                && new
                    .grants
                    .iter()
                    .any(|g| g.id == d.owner && self.registry.grants.contains(g))
        });
        self.drafts.len() != count
    }
    pub(in crate::mcp) fn cancel_pending(&mut self) -> bool {
        let mut cancelled = false;
        for d in &mut self.drafts {
            if d.status == Status::Preparing && !d.action {
                d.cancel("网络已断开");
                cancelled = true;
            } else if d.progress.interrupt() {
                d.status = d.progress.status();
                d.record("网络已断开，未完成的发送已中断");
                cancelled = true;
            }
        }
        cancelled
    }
    pub(in crate::mcp) fn prune(&mut self) -> bool {
        let n = self.drafts.len();
        let valid = |id: &str| {
            self.registry
                .grants
                .iter()
                .any(|g| g.id == id && g.active())
        };
        self.drafts.retain(|d| valid(&d.owner));
        self.feeds.retain(|id, _| valid(id));
        let mut changed = n != self.drafts.len();
        for d in &mut self.drafts {
            if d.status == Status::Preparing && d.timed_out() {
                d.status = Status::Expired;
                d.record("提交超时");
                changed = true;
            }
        }
        let n = self.drafts.len();
        self.drafts.retain(|d| {
            let grace = Duration::from_secs(3600);
            let retention = if d.deferred {
                queued::TTL + grace
            } else {
                grace
            };
            d.active() || d.created.elapsed() < retention
        });
        changed || n != self.drafts.len()
    }
    // Invalidate incomplete submissions even if the same address comes online again.
    pub(in crate::mcp) fn on_notice(&mut self, notice: &Notice) -> bool {
        // Even a request that has not yet created its record must not restore a
        // just-recalled excerpt after awaiting SQLite.
        if match notice {
            Notice::Revised { message, .. } => message.recalled,
            Notice::Revisions { messages, .. } => messages.iter().any(|m| m.recalled),
            _ => false,
        } {
            self.version = self.version.wrapping_add(1);
        }

        let mut changed = false;
        self.drafts.retain_mut(|draft| {
            if draft.source_removed(notice) {
                changed = true;
                return false;
            }
            changed |= draft.observe(notice);
            true
        });
        changed
    }

    pub(in crate::mcp) fn note_rule(&mut self, id: &str) {
        if let Ok(d) = self.find_draft(id)
            && d.action
            && d.status == Status::Accepted
            && !d
                .actions
                .iter()
                .any(|a| a["action"] == "本机关键词规则匹配")
        {
            d.record("本机关键词规则匹配");
        }
    }
    pub(super) fn find_draft(&mut self, id: &str) -> Result<&mut Draft, String> {
        self.drafts
            .iter_mut()
            .find(|d| d.id == id)
            .ok_or_else(|| INVALID.into())
    }
}

impl Draft {
    fn source_removed(&self, notice: &Notice) -> bool {
        match notice {
            Notice::Room { seat } if self.action && self.scope.key == seat.key() => {
                seat.state != utalk_core::rooms::State::Active || !seat.room.joined(&seat.me)
            }
            Notice::Revised { key, message } if key == &self.scope.key => {
                message.recalled && Some(message.id) == self.source()
            }
            Notice::Revisions { key, messages } if key == &self.scope.key => messages
                .iter()
                .any(|m| m.recalled && Some(m.id) == self.source()),
            _ => false,
        }
    }

    fn observe(&mut self, notice: &Notice) -> bool {
        let mut changed = false;
        if let Notice::Room { seat } = notice
            && let Some(g) = &self.group
            && seat.room.id == g.seat.room.id
            && !g.matches(seat)
        {
            if self.status == Status::Preparing {
                self.cancel(ROOM_CHANGED);
            } else if self.progress.interrupt() {
                self.status = self.progress.status();
                self.record(ROOM_CHANGED);
            }
            self.progress.stale = true;
            changed = true;
        }
        let group_author = self.group.as_ref().map(|g| g.seat.me.as_str());
        if self.progress.observe(notice, &self.scope.key, group_author) {
            let next = self.progress.status();
            if next != self.status && !self.progress.busy && !self.progress.active() {
                self.record(match next {
                    Status::Delivered => "已送达",
                    Status::Partial => "部分失败",
                    Status::Failed => "发送失败",
                    Status::Cancelled => "已撤回，停止补发",
                    _ => "已发出",
                });
            }
            self.status = next;
            changed = true;
        }
        if self.status == Status::Preparing
            && !self.action
            && self.group.is_none()
            && match notice {
                Notice::Online { key, peer }
                    if key == &self.scope.key || peer.addr == self.peer.addr =>
                {
                    key != &self.scope.key || !self.matches_peer(peer)
                }
                Notice::Offline { key, .. } => key == &self.scope.key,
                _ => false,
            }
        {
            self.cancel("接收人已下线或身份有变");
            changed = true;
        }

        changed
    }
}
