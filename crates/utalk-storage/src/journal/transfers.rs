use super::{Journal, Notice, Recipient};
use crate::{Error, Extra, Result, rooms::MemberStatus};
use tokio::time::{Duration, Instant, sleep};
use utalk_domain::{Stage, Transfer};

impl Journal {
    pub(super) async fn transfer(&mut self, item: Transfer) -> Result<Option<Notice>> {
        if item.stage == Stage::Transferring {
            return self.apply_transfer(item).await;
        }
        // The engine emits an offer or terminal event only once. Retry the
        // transaction in order, before a group can reuse the UID. Never send
        // another network invitation. Allow one retry after a long lock wait.
        let start = Instant::now();
        for delay_ms in [50, 200] {
            match self.apply_transfer(item.clone()).await {
                Err(Error::Database(sqlx::Error::Database(_))) => {
                    sleep(Duration::from_millis(delay_ms)).await;
                    if start.elapsed() >= Duration::from_secs(1) {
                        break;
                    }
                }
                result => return result,
            }
        }
        self.apply_transfer(item).await
    }

    async fn apply_transfer(&mut self, item: Transfer) -> Result<Option<Notice>> {
        // A repeated offer refers to the original group card. Never let stale
        // group traffic fall through to direct-message creation.
        if item.group_share.is_some() && item.stage == Stage::Waiting {
            return self.reopen_group(item).await.map(Some);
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
        // 重新接收 reuses the transfer UID of the original card.
        if !item.outgoing
            && item.native_image.is_some()
            && matches!(
                item.stage,
                Stage::Queued | Stage::Waiting | Stage::Transferring
            )
            && let Some((key, row, _)) = self.db.direct_download(&item.uid).await?
        {
            let mut item = item;
            self.db.finish_file(&mut item).await?;
            self.transfers.insert(item.uid.clone(), key.clone());
            let message = self.db.get_message(&key, row).await?;
            return Ok(Some(Notice::Revised { key, message }));
        }
        if matches!(item.stage, Stage::Queued | Stage::Waiting) {
            return self.new_offer(item).await.map(Some);
        }
        Err(Error::NoPeer)
    }

    async fn reopen_group(&mut self, mut item: Transfer) -> Result<Notice> {
        let link = item.group_share.as_deref().ok_or(Error::Missing)?;
        let key = format!("room:{}", link.room);
        let message = if item.outgoing {
            let (row, index) = self.db.group_recipient(&key, link, &item.uid).await?;
            let message = self
                .db
                .delivered_to(&key, row, index, MemberStatus::Pending, Some(&item))
                .await?;
            self.uploads
                .insert(item.uid.clone(), Recipient::new(&key, row, index));
            message
        } else {
            let row = self.db.group_download(&key, link, &item.uid).await?;
            self.db.finish_file(&mut item).await?;
            self.transfers.insert(item.uid.clone(), key.clone());
            // The original row can be outside the recent-transfers window.
            self.db.get_message(&key, row).await?
        };
        Ok(Notice::Revised { key, message })
    }

    async fn member_transfer(&mut self, item: Transfer, recipient: Recipient) -> Result<Notice> {
        let Recipient { key, row, index } = recipient;
        let Some(status) = MemberStatus::from_transfer(&item) else {
            return Ok(Notice::Transfer { key, item });
        };
        let message = self
            .db
            .delivered_to(&key, row, index, status, Some(&item))
            .await?;
        self.uploads.remove(&item.uid);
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

    async fn tracked_transfer(&mut self, mut item: Transfer, key: String) -> Result<Notice> {
        // Byte progress is live only. A Classic image acknowledgement matters
        // even when a cached recipient never requests the bytes.
        match item.stage {
            Stage::Waiting if item.image_acknowledged => self.db.record_image_ack(&item).await?,
            Stage::Queued | Stage::Waiting | Stage::Transferring => {}
            _ => {
                self.db.finish_file(&mut item).await?;
                self.transfers.remove(&item.uid);
            }
        }
        Ok(Notice::Transfer { key, item })
    }
}

#[cfg(test)]
mod tests;
