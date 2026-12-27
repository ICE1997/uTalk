//! An offline text belongs to both an outbox row and the originating MCP grant.
//! Only the broker may claim it, using the same identity check as desktop text.
//! Dropping either the grant or the local row cancels the intent.
use super::{PENDING, Status, recipient};
use crate::{
    mcp::{DENIED, Live, Store, now},
    security::Vault,
};
use std::{collections::HashSet, sync::Arc, time::Duration};
use tauri::{Emitter, Manager};
use utalk_core::Peer;
use utalk_service::outbox::sequence;

pub(super) const TTL: Duration = Duration::from_secs(24 * 60 * 60);

fn echo_matches(l: &Live, key: &str, peer: &Peer) -> bool {
    key != utalk_storage::journal::ECHO_KEY
        || (peer.addr.ip().is_loopback()
            && l.desktop.upgrade().is_some_and(|app| {
                peer.fingerprint.as_deref() == Some(app.state::<Vault>().bot.fingerprint().as_str())
            }))
}

impl Store {
    /// Serialize local handoff, not remote delivery. A grant-bound queued
    /// text is never converted to a desktop row, even for the same device.
    pub(super) async fn submit_new(
        self: &Arc<Self>,
        id: &str,
        epoch: u64,
        version: u64,
    ) -> Result<(), String> {
        let (key, deferred, text) = {
            let mut live = self.live.lock().unwrap();
            let draft = live.find_draft(id)?;
            (
                draft.scope.key.clone(),
                draft.deferred,
                draft.tool == "send_message",
            )
        };
        if key.starts_with("room:") {
            return self.submit(id, None, epoch, version).await;
        }
        let _turn = sequence(&key).await;
        if deferred
            || self
                .db
                .has_pending(&key)
                .await
                .map_err(|_| crate::mcp::STORAGE)?
        {
            if !text {
                return Err(PENDING.into());
            }
            return self.enqueue_offline(id, epoch, version).await;
        }
        self.submit(id, None, epoch, version).await
    }

    fn notify_outbox(&self, key: &str) {
        let app = self.live.lock().unwrap().desktop.upgrade();
        if let Some(app) = app {
            let _ = app.emit("utalk-outbox", key);
        }
        self.draft_signal.notify_one();
    }

    async fn advance_queue(&self, key: &str) {
        self.draft_signal.notify_one();
        let app = self.live.lock().unwrap().desktop.upgrade();
        if let Some(app) = app {
            crate::outbox::queue_changed(&app, key).await;
        }
    }

    async fn enqueue_offline(&self, id: &str, epoch: u64, version: u64) -> Result<(), String> {
        let d = {
            let mut l = self.live.lock().unwrap();
            let d = l.find_draft(id)?.clone();
            if l.version != version
                || !l.registry.enabled
                || d.status != Status::Preparing
                || d.tool != "send_message"
                || !echo_matches(&l, &d.scope.key, &d.peer)
                || (self.access)().map(|a| a.0) != Some(epoch)
            {
                return Err(DENIED.into());
            }
            l.find_draft(id)?.deferred = true;
            l.has_queued_texts = true;
            d
        };
        self.db
            .queue_mcp_text(&d.scope.key, &d.peer, &d.text, id, TTL.as_secs() as i64)
            .await
            .map_err(|_| "离线消息未入队，请检查设备身份和待发数量")?;
        let accepted = {
            let mut l = self.live.lock().unwrap();
            l.has_queued_texts = true;
            if l.version == version
                && l.registry.enabled
                && (self.access)().map(|a| a.0) == Some(epoch)
                && let Ok(record) = l.find_draft(id)
                && record.status == Status::Preparing
            {
                record.status = Status::Queued;
                record.record(if d.deferred {
                    "等待对方上线"
                } else {
                    "等待前面的消息提交"
                });
                true
            } else {
                false
            }
        };
        if !accepted {
            let _ = self.db.cancel_mcp_text(id).await;
        }
        self.notify_outbox(&d.scope.key);
        if accepted { Ok(()) } else { Err(DENIED.into()) }
    }

    // One monitor serializes arrival, cancellation and timeout. SQLite claims
    // guard against a concurrent desktop cancellation or a second wake-up.
    pub(in crate::mcp) async fn flush_offline(self: &Arc<Self>) {
        let pending = {
            let mut l = self.live.lock().unwrap();
            if !l.has_queued_texts {
                return;
            }
            l.prune();
            l.drafts
                .iter()
                .filter(|d| d.status == Status::Queued)
                .map(|d| d.id.clone())
                .collect::<HashSet<_>>()
        };
        let Ok(rows) = self.db.mcp_waiting().await else {
            return;
        };
        let mut missing = pending;
        for (id, key) in rows {
            missing.remove(&id);
            let disposition = {
                let mut l = self.live.lock().unwrap();
                let found = l.find_draft(&id).ok();
                if found
                    .as_ref()
                    .is_some_and(|d| d.status == Status::Preparing)
                {
                    continue;
                }
                if let Some(d) = found
                    && d.status == Status::Queued
                    && !d.timed_out()
                    && d.scope.key == key
                {
                    let Some((epoch, policy)) = (self.access)() else {
                        continue;
                    };
                    let scope = d.scope.clone();
                    if policy.blocked(&d.peer) || policy.changed(&d.peer) {
                        d.cancel("设备已被禁止或身份已变化");
                        None
                    } else if !l.online.contains_key(&key) || l.handle.is_none() {
                        continue;
                    } else if let Some(p) = l.online.get(&key)
                        && !p.native_chat
                        && p.fingerprint.is_none()
                        && p.nwt_uid.is_some()
                        && !p.changed
                        && !policy.blocked(p)
                        && !policy.changed(p)
                    {
                        // Native discovery may arrive before the text channel.
                        // Keep the original identity and wait for its next notice.
                        continue;
                    } else {
                        recipient(&l, &policy, &scope)
                            .ok()
                            .filter(|peer| echo_matches(&l, &key, peer))
                            .map(|p| (p.clone(), epoch, l.version))
                    }
                } else {
                    None
                }
            };
            let Some((p, epoch, version)) = disposition else {
                let _ = self.db.cancel_mcp_text(&id).await;
                self.update(&id, |d| {
                    if d.status == Status::Queued {
                        if d.timed_out() {
                            d.status = Status::Expired;
                        } else {
                            d.cancel("等待已取消");
                        }
                    }
                });
                self.advance_queue(&key).await;
                continue;
            };
            let turn = sequence(&key).await;
            let Ok(Some((row, text))) = self.db.claim_mcp_text(&key, &p, &id).await else {
                continue;
            };
            let dispatch = {
                let mut l = self.live.lock().unwrap();
                if let Ok(d) = l.find_draft(&id)
                    && d.status == Status::Queued
                    && d.text == text
                {
                    d.peer = p;
                    d.status = Status::Preparing;
                    true
                } else {
                    false
                }
            };
            let sent = dispatch && self.submit(&id, None, epoch, version).await.is_ok();
            if !sent {
                self.update(&id, |d| {
                    if d.status == Status::Preparing {
                        if d.timed_out() {
                            d.status = Status::Expired;
                        } else {
                            d.cancel("授权或接收人已变化");
                        }
                    }
                });
            }
            // A submitted message must never be re-armed merely because no
            // receipt arrived. The send record tracks its eventual receipt.
            let _ = self
                .db
                .finish_queued(row, utalk_storage::outbox::TextSubmission::Accepted)
                .await;
            drop(turn);
            self.advance_queue(&key).await;
        }
        let mut l = self.live.lock().unwrap();
        for d in &mut l.drafts {
            if missing.contains(&d.id) && d.status == Status::Queued {
                if d.timed_out() || d.expires() - now() < 1000 {
                    d.status = Status::Expired;
                } else {
                    d.cancel("已取消等待");
                }
                self.draft_signal.notify_one();
            }
        }
        l.has_queued_texts = l
            .drafts
            .iter()
            .any(|d| d.deferred && matches!(d.status, Status::Preparing | Status::Queued));
    }
}
