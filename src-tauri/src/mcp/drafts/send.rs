//! Shared by the initial submission and subsequent explicit member retries.
use super::{Draft, INVALID, progress};
use crate::mcp::{STORAGE, Store, attachments};
use std::sync::Arc;
use tauri::Emitter;
use utalk_core::{
    CheckedOffer, Handle,
    rooms::{Inline, Post},
};
use utalk_service::{
    attachments::Route,
    group_jobs,
    outgoing::{Audience, Content, Share},
    routing::DirectText,
};
use utalk_storage::journal::Notice;
use uuid::Uuid;

pub(super) struct Dispatch<'a> {
    pub owner: &'a Arc<Store>,
    pub handle: &'a Handle,
    pub proposal: &'a Draft,
    pub batch: progress::Batch,
    pub file: Option<attachments::Verified>,
    pub checked: Option<CheckedOffer>,
    pub card: Option<String>,
    pub post: Option<Post>,
    pub text: String,
}

impl Store {
    pub(super) fn retry_notice(&self, notice: Notice) {
        self.observe(&notice);
        let desktop = self.live.lock().unwrap().desktop.upgrade();
        if let Some(app) = desktop {
            let _ = app.emit("utalk-event", &notice);
        }
    }
}

impl Dispatch<'_> {
    fn fail(&self, post: &str) {
        self.owner
            .update(&self.proposal.id, |d| d.progress.complete(post, false));
    }
    async fn retry_files(&self, card: &str) -> Result<(), String> {
        let result = group_jobs::retry_batch(
            &self.owner.db,
            self.handle,
            card,
            group_jobs::Selection::Approved(&self.batch.retries),
            &|n| self.owner.retry_notice(n),
        )
        .await;
        for retry in &self.batch.retries {
            if !result
                .as_ref()
                .is_ok_and(|report| report.started.contains(&retry.uid))
            {
                self.owner.update(&self.proposal.id, |d| {
                    d.progress.retry_failed(&retry.uid, "failed")
                });
            }
        }
        let report = result.map_err(|_| STORAGE)?;
        if report.started.len() == self.batch.files.len() {
            Ok(())
        } else {
            Err("部分成员不可重试，请检查传输中心".into())
        }
    }

    async fn direct(&self) -> Result<(), String> {
        let peer = &self.proposal.peer;
        let batch = &self.batch;
        let mut failed = false;
        if !batch.texts.is_empty() {
            match DirectText::new(peer, self.text.clone(), self.proposal.quote.clone())
                .track(self.handle)
                .await
            {
                Ok(receipt) => {
                    let weak = Arc::downgrade(self.owner);
                    let id = self.proposal.id.clone();
                    let post = batch.body_id.clone();
                    tokio::spawn(async move {
                        let delivered = receipt.await.is_ok();
                        if let Some(owner) = weak.upgrade() {
                            owner.update(&id, |d| {
                                d.progress.complete(&post, delivered);
                                d.status = d.progress.status();
                                d.record(if delivered {
                                    "文字已送达"
                                } else {
                                    "文字未确认送达"
                                });
                            });
                        }
                    });
                }
                Err(e) => {
                    self.fail(&batch.body_id);
                    if self.file.is_none() {
                        return Err(e.to_string());
                    }
                    failed = true;
                }
            }
        }
        if let Some(file) = &self.file {
            let image = self
                .proposal
                .attachment
                .as_ref()
                .is_some_and(|a| a.kind == "image");
            let uid = Uuid::parse_str(&batch.file_id).map_err(|_| INVALID)?;
            let route = Route::Reviewed {
                peer,
                uid,
                text: &self.text,
            };
            if let Err(e) = route.send(self.handle, file.path().to_owned(), image).await {
                self.fail(&batch.file_id);
                return Err(format!("附件提交失败，请检查会话中的发送记录。{e}"));
            }
        }
        if failed {
            Err("文字未提交，附件已提交，请检查会话".into())
        } else {
            Ok(())
        }
    }
    pub(super) async fn run(mut self) -> Result<(), String> {
        let Some(mut post) = self.post.take() else {
            return self.direct().await;
        };
        let batch = &self.batch;
        let image = self
            .proposal
            .attachment
            .as_ref()
            .is_some_and(|a| a.kind == "image");
        if batch.body_id == batch.file_id {
            post.id = batch.body_id.clone();
            let parts = vec![
                Inline::Text {
                    text: std::mem::take(&mut post.text),
                    mentions: std::mem::take(&mut post.mentions),
                },
                Inline::Image(self.file.as_ref().ok_or(INVALID)?.path().to_owned()),
            ];
            return Audience::Selected(&batch.files)
                .publish(self.handle, post, Content::Rich(parts))
                .await
                .map_err(|e| {
                    self.fail(&batch.body_id);
                    e.to_string()
                });
        }
        let mut result = Ok(());
        if !batch.texts.is_empty() {
            post.id = batch.body_id.clone();
            if let Err(e) = Audience::Selected(&batch.texts)
                .publish(self.handle, post.clone(), Content::Text)
                .await
            {
                self.fail(&batch.body_id);
                result = Err(e.to_string());
            }
        }
        if batch.files.is_empty() {
            return result;
        }
        post.id = batch.file_id.clone();
        post.text.clear();
        post.mentions.clear();
        post.reply = None;
        let file_result = if let Some(checked) = self.checked.take() {
            let group = self.proposal.group.as_ref().ok_or(INVALID)?;
            Share::Approved {
                seat: &group.seat,
                selected: &batch.files,
                existing_card: self.card.is_some(),
            }
            .submit(self.handle, post, checked)
            .await
            .map_err(|e| e.to_string())
        } else if let Some(card) = &self.card {
            self.retry_files(card).await
        } else {
            let path = self.file.as_ref().ok_or(INVALID)?.path().to_owned();
            Audience::Selected(&batch.files)
                .publish(self.handle, post, Content::File { path, image })
                .await
                .map_err(|e| e.to_string())
        };
        if let Err(e) = file_result {
            self.fail(&batch.file_id);
            result = Err(e);
        }
        result
    }
}
