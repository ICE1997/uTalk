//! Shared by the initial submission and subsequent explicit member retries.
use super::*;
use utalk_core::{
    CheckedOffer,
    rooms::{Inline, Post},
};
use utalk_service::routing::DirectText;
use utalk_storage::group_jobs::Trigger;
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
        let db = &self.owner.db;
        let jobs = db
            .group_jobs(Trigger::Batch, Some(card), None, None)
            .await
            .map_err(|_| STORAGE)?;
        let mut prepared = None;
        let mut started = HashSet::new();
        let notify = |notice: Notice| self.owner.retry_notice(notice);
        for job in jobs {
            let uid = job.target.uid.clone();
            if self.batch.retries.contains(&uid)
                && self.batch.files.contains(&job.target.member)
                && crate::group_jobs::dispatch(
                    db,
                    self.handle,
                    job,
                    &mut prepared,
                    Trigger::Batch,
                    &notify,
                )
                .await
                .is_ok()
            {
                started.insert(uid);
            }
        }
        for uid in &self.batch.retries {
            if !started.contains(uid) {
                self.owner.update(&self.proposal.id, |d| {
                    d.progress.retry_failed(uid, "failed")
                });
            }
        }
        if started.len() == self.batch.files.len() {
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
            let caption =
                (image && peer.native_chat && !self.text.is_empty()).then(|| self.text.clone());
            let uid = Uuid::parse_str(&batch.file_id).map_err(|_| INVALID)?;
            if let Err(e) = self
                .handle
                .offer_reviewed(peer, file.path().to_owned(), image, uid, caption)
                .await
            {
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
            return self
                .handle
                .post_rich_selected(post, parts, batch.files.clone())
                .await
                .map_err(|e| {
                    self.fail(&batch.body_id);
                    e.to_string()
                });
        }
        let mut result = Ok(());
        if !batch.texts.is_empty() {
            post.id = batch.body_id.clone();
            if let Err(e) = self
                .handle
                .post_selected(post.clone(), None, batch.texts.clone())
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
            // Planning creates one job per recipient. A new plan is safe only
            // before a card exists and when every original recipient was selected.
            if self.card.is_some()
                || self
                    .proposal
                    .group
                    .as_ref()
                    .is_none_or(|g| g.recipients.len() != batch.files.len())
            {
                self.fail(&batch.file_id);
                return Err("未创建群文件任务，请核对会话后选择全部失败成员".into());
            }
            checked
                .plan_group(self.handle, post, false, false)
                .await
                .map_err(|e| e.to_string())
        } else if let Some(card) = &self.card {
            self.retry_files(card).await
        } else {
            let path = self.file.as_ref().ok_or(INVALID)?.path().to_owned();
            self.handle
                .post_selected(post, Some((path, image)), batch.files.clone())
                .await
                .map_err(|e| e.to_string())
        };
        if let Err(e) = file_result {
            self.fail(&batch.file_id);
            for uid in &batch.retries {
                if self.card.is_some() && e == STORAGE {
                    self.owner.update(&self.proposal.id, |d| {
                        d.progress.retry_failed(uid, "failed")
                    });
                }
            }
            result = Err(e);
        }
        result
    }
}
