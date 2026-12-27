//! Snapshot and verify without blocking revocation. The final locked check
//! binds this attempt to the original recipient, quote, membership and file.
use super::{
    Draft, INVALID, InFlight, RECIPIENT, ROOM_CHANGED, SOURCE, Status, progress::Batch, recipient,
    send, validate,
};
use crate::mcp::{DENIED, STORAGE, Store, attachments::Verified};
use std::sync::Arc;
use utalk_core::{CheckedOffer, Handle, Quote, rooms::Post};

struct Submission {
    proposal: Draft,
    selection: Option<Vec<String>>,
    days: u32,
    handle: Handle,
    epoch: u64,
    version: u64,
}

struct Files {
    needed: bool,
    verified: Option<Verified>,
    checked: Option<CheckedOffer>,
}

impl Draft {
    fn can_submit(&self, retry: bool) -> bool {
        !self.action
            && retry != (self.status == Status::Preparing)
            && !self.progress.busy
            && !self.progress.stale
    }

    fn checked_text(&self) -> Result<String, String> {
        if self.attachment.is_some() && self.text.trim().is_empty() {
            return Ok(String::new());
        }
        validate(&self.text)?;
        Ok(self.text.clone())
    }

    async fn compose_post(&self, store: &Store, text: &str) -> Result<Option<Post>, String> {
        let Some(group) = &self.group else {
            return Ok(None);
        };
        let room = &group.seat.room;
        let book = store.db.book().await.map_err(|_| STORAGE)?;
        if !book.seats.get(&room.id).is_some_and(|s| group.matches(s)) {
            return Err(ROOM_CHANGED.into());
        }
        let target = utalk_service::compose::RoomTarget {
            id: room.id.clone(),
            version: room.version,
        };
        target
            .compose(
                &store.db,
                group.text(text),
                self.source(),
                group.mentions.clone(),
            )
            .await
            .map(Some)
            .map_err(|e| e.to_string())
    }
}

impl Submission {
    fn snapshot(
        store: &Store,
        id: &str,
        selection: Option<Vec<String>>,
        epoch: u64,
        version: u64,
    ) -> Result<Self, String> {
        let mut live = store.live.lock().unwrap();
        store.draft_policy(&live, epoch, version)?;
        live.prune();
        let proposal = live.find_draft(id)?.clone();
        if !proposal.can_submit(selection.is_some()) {
            return Err(INVALID.into());
        }
        let grant = live
            .registry
            .grants
            .iter()
            .find(|g| g.id == proposal.owner && g.accepts(&proposal.scope))
            .ok_or(DENIED)?;
        Ok(Self {
            proposal,
            selection,
            days: grant.days,
            handle: live.handle.clone().ok_or(RECIPIENT)?,
            epoch,
            version,
        })
    }

    async fn files(&self, store: &Store) -> Result<Files, String> {
        let proposal = &self.proposal;
        let needed = proposal.progress.needs_file(self.selection.as_deref());
        let Some(attachment) = proposal.attachment.as_ref().filter(|_| needed) else {
            return Ok(Files {
                needed,
                verified: None,
                checked: None,
            });
        };
        let verified = match attachment.verified().await {
            Ok(file) => file,
            Err(error) => {
                let mut live = store.live.lock().unwrap();
                if let Ok(d) = live.find_draft(&proposal.id)
                    && d.status == Status::Preparing
                {
                    d.cancel("文件变化或不可用");
                    d.error = Some(error.clone());
                    store.draft_signal.notify_one();
                }
                return Err(error);
            }
        };
        let checked = if proposal
            .group
            .as_ref()
            .is_some_and(|g| g.seat.native.is_some())
            && attachment.kind == "file"
            && proposal.progress.card.is_none()
        {
            let offer = CheckedOffer::inspect(verified.path())
                .await
                .map_err(|_| "无法核实群附件")?;
            if offer.snapshot().digest != attachment.digest {
                return Err("附件内容已变更".into());
            }
            Some(offer)
        } else {
            None
        };
        Ok(Files {
            needed,
            verified: Some(verified),
            checked,
        })
    }

    fn begin(
        &self,
        store: &Store,
        text: &str,
        files: &Files,
        original: Result<Option<Quote>, String>,
    ) -> Result<(Batch, Option<String>), String> {
        let proposal = &self.proposal;
        let selection = self.selection.as_deref();
        let mut live = store.live.lock().unwrap();
        let policy = store.draft_policy(&live, self.epoch, self.version)?;
        live.prune();
        let matches = proposal.group.is_some()
            || recipient(&live, &policy, &proposal.scope).is_ok_and(|p| proposal.matches_peer(p));
        let d = live.find_draft(&proposal.id)?;
        if d.attempt != proposal.attempt || !d.can_submit(selection.is_some()) {
            return Err(INVALID.into());
        }
        if !matches || original.as_ref() != Ok(&proposal.quote) {
            if selection.is_none() {
                d.cancel("接收人或引用已变化");
            }
            store.draft_signal.notify_one();
            return Err(if matches { SOURCE } else { RECIPIENT }.into());
        }
        let inline = proposal.group.is_none()
            && proposal.peer.native_chat
            && proposal
                .attachment
                .as_ref()
                .is_some_and(|a| a.kind == "image");
        // Late receipts can change the failed parts during file verification.
        // Never turn a text-only retry into an attachment send.
        if files.needed != d.progress.needs_file(selection) {
            return Err(INVALID.into());
        }
        let mut batch = d.progress.begin(
            d.group.as_ref(),
            !text.is_empty() && !inline,
            files.verified.is_some(),
            selection,
        )?;
        if d.group.as_ref().is_some_and(|g| g.seat.native.is_some())
            && d.attachment.as_ref().is_some_and(|a| a.kind == "image")
        {
            d.progress.merge_inline(&mut batch);
        }

        d.attempt += 1;
        d.record(if selection.is_some() {
            "重试所选失败成员"
        } else {
            "已授权发送"
        });
        d.status = Status::Sending;
        text.clone_into(&mut d.text);
        d.error = None;
        store.draft_signal.notify_one();

        Ok((batch, d.progress.card.clone()))
    }
}

impl Store {
    pub(super) async fn submit(
        self: &Arc<Self>,
        id: &str,
        selection: Option<Vec<String>>,
        epoch: u64,
        version: u64,
    ) -> Result<(), String> {
        let submission = Submission::snapshot(self, id, selection, epoch, version)?;
        let proposal = &submission.proposal;
        let text = proposal.checked_text()?;
        let files = submission.files(self).await?;

        // Serialize reference checks and transport handoff with local deletion.
        let _guard = self.changes.lock().await;
        let original = self
            .draft_quote(&proposal.scope.key, proposal.source(), submission.days)
            .await;
        let post = proposal.compose_post(self, &text).await?;
        let (batch, card) = submission.begin(self, &text, &files, original)?;
        let dispatch = send::Dispatch {
            owner: self,
            handle: &submission.handle,
            proposal,
            batch,
            file: files.verified,
            checked: files.checked,
            card,
            post,
            text,
        };
        let mut active = InFlight {
            owner: self,
            id,
            armed: true,
        };
        let result = dispatch.run().await;
        active.armed = false;
        self.update(id, |d| {
            d.progress.busy = false;
            if let Err(e) = &result {
                d.error = Some(e.clone());
                d.record("部分或全部提交失败");
            }
            d.status = d.progress.status();
        });

        // Return the tracking ID even if the wire submission failed.
        // Detailed OS errors stay in the desktop record.
        Ok(())
    }
}
