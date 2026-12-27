use super::{Journal, Notice, Recipient};
use crate::{Error, Extra, Result};
use utalk_domain::Stage;
use utalk_domain::{GroupShare, Transfer};

fn member_status(item: &Transfer) -> Option<&'static str> {
    match item.stage {
        _ if item.interrupted && item.group_share.as_ref().is_some_and(|g| g.durable) => {
            Some("interrupted")
        }
        Stage::Completed => Some("delivered"),
        Stage::Expired | Stage::Cancelled if item.image_sent_without_download() => Some("sent"),
        Stage::Cancelled => Some("cancelled"),
        Stage::Rejected => Some("rejected"),
        Stage::Expired | Stage::Failed => Some("failed"),
        Stage::Queued | Stage::Waiting | Stage::Transferring => None,
    }
}

impl Journal {
    pub(super) async fn transfer(&mut self, item: Transfer) -> Result<Option<Notice>> {
        // A repeated offer refers to the original group card. Never let stale
        // group traffic fall through to direct-message creation.
        if let Some(link) = &item.group_share
            && item.stage == Stage::Waiting
        {
            return self.reopen_group(&item, link).await.map(Some);
        }
        if let Some(recipient) = self.uploads.get(&item.uid).cloned() {
            return self.member_transfer(item, recipient).await.map(Some);
        }
        if self.echo.is_some_and(|addr| addr != item.addr) {
            return Ok(None);
        }
        if let Some(key) = self.transfers.get(&item.uid).cloned() {
            return self.tracked_transfer(item, key).await.map(Some);
        }
        if item.group_share.is_some() {
            return Ok(None);
        }
        if matches!(item.stage, Stage::Queued | Stage::Waiting) {
            return self.new_offer(item).await.map(Some);
        }
        Err(Error::NoPeer)
    }

    async fn reopen_group(&mut self, item: &Transfer, link: &GroupShare) -> Result<Notice> {
        let key = format!("room:{}", link.room);
        let message = if item.outgoing {
            let (row, index) = self.db.group_recipient(&key, link, &item.uid).await?;
            let message = self
                .db
                .delivered_to(&key, row, index, "pending", Some(item))
                .await?;
            self.uploads
                .insert(item.uid.clone(), Recipient::new(&key, row, index));
            message
        } else {
            let row = self.db.group_download(&key, link, &item.uid).await?;
            self.db.finish_file(item).await?;
            self.transfers.insert(item.uid.clone(), key.clone());
            // The original row can be outside the recent-transfers window.
            self.db.get_message(&key, row).await?
        };
        Ok(Notice::Revised { key, message })
    }

    async fn member_transfer(&mut self, item: Transfer, recipient: Recipient) -> Result<Notice> {
        let Recipient { key, row, index } = recipient;
        let Some(status) = member_status(&item) else {
            return Ok(Notice::Transfer { key, item });
        };
        self.uploads.remove(&item.uid);
        let message = self
            .db
            .delivered_to(&key, row, index, status, Some(&item))
            .await?;
        Ok(Notice::Revised { key, message })
    }

    async fn new_offer(&mut self, item: Transfer) -> Result<Notice> {
        let (key, peer) = self.live.get(&item.addr).ok_or(Error::NoPeer)?;
        let uid = item.uid.clone();
        let kind = if item.folder {
            "文件夹"
        } else if item.file.image {
            "图片"
        } else {
            "文件"
        };
        let label = format!("[{kind}] {}", item.file.name);
        let message = self
            .db
            .append(
                key,
                peer,
                item.packet,
                label,
                item.outgoing,
                Some(Extra::File(Box::new(item))),
            )
            .await?;
        self.transfers.insert(uid, key.clone());
        Ok(Notice::Message {
            key: key.clone(),
            message,
        })
    }

    async fn tracked_transfer(&mut self, item: Transfer, key: String) -> Result<Notice> {
        // Byte progress is live only. A Classic image acknowledgement matters
        // even when a cached recipient never requests the bytes.
        match item.stage {
            Stage::Waiting if item.image_acknowledged => self.db.record_image_ack(&item).await?,
            Stage::Queued | Stage::Waiting | Stage::Transferring => {}
            _ => {
                self.transfers.remove(&item.uid);
                self.db.finish_file(&item).await?;
            }
        }
        Ok(Notice::Transfer { key, item })
    }
}
