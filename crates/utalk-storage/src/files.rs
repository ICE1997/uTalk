use super::{Error, History, Peer, Result, TransferRecord, outbox};
use serde::Deserialize;
use sqlx::Row;
use utalk_domain::Stage;
use utalk_domain::{GroupShare, Transfer};

#[derive(Debug, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct FileFilter {
    pub key: Option<String>,
    pub before: Option<i64>,
    pub query: String,
    pub outgoing: Option<bool>,
    pub images: bool,
    pub status: FileStatus,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum FileStatus {
    #[default]
    All,
    Active,
    Waiting,
    Offline,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
    Rejected,
}

const IMAGE_SQL: &str = "(NOT coalesce(json_extract(data,'$.folder'),0) AND (json_extract(data,'$.file.image') OR lower(substr(json_extract(data,'$.file.name'),-4)) IN ('.png','.jpg') OR lower(substr(json_extract(data,'$.file.name'),-5)) IN ('.jpeg','.webp')))";

impl History {
    pub(super) async fn group_recipient(
        &self,
        key: &str,
        link: &GroupShare,
        uid: &str,
    ) -> Result<(i64, usize)> {
        let row: i64 = sqlx::query_scalar(
            "SELECT m.id FROM messages m JOIN message_context x ON m.id=x.id
             WHERE m.thread=? AND m.status IS NOT NULL
               AND json_extract(x.details,'$.id')=? AND x.recalled=0",
        )
        .bind(key)
        .bind(&link.post)
        .fetch_one(&self.0)
        .await?;
        let original = self.get_message(key, row).await?;
        let index = original
            .details
            .as_ref()
            .and_then(|d| {
                d.deliveries
                    .iter()
                    .position(|d| d.uid.as_deref() == Some(uid) && d.member.id == link.member)
            })
            .ok_or(Error::Missing)?;
        Ok((row, index))
    }

    pub(super) async fn group_download(
        &self,
        key: &str,
        link: &GroupShare,
        uid: &str,
    ) -> Result<i64> {
        Ok(sqlx::query_scalar(
            "SELECT m.id FROM messages m
             JOIN attachments a ON a.message_id=m.id
             JOIN message_context x ON x.id=m.id
             WHERE a.uid=? AND m.thread=? AND m.status IS NULL
               AND json_extract(x.details,'$.id')=?
               AND json_extract(x.details,'$.author.id')=? AND x.recalled=0",
        )
        .bind(uid)
        .bind(key)
        .bind(&link.post)
        .bind(&link.member)
        .fetch_one(&self.0)
        .await?)
    }

    pub(super) async fn record_image_ack(&self, item: &Transfer) -> Result<()> {
        sqlx::query("UPDATE attachments SET data=? WHERE uid=?")
            .bind(serde_json::to_string(item)?)
            .bind(&item.uid)
            .execute(&self.0)
            .await?;
        Ok(())
    }

    // Bound the result even for a thread with years of pictures. Do not mix
    // conversations when navigating from the global transfer center.
    pub async fn adjacent_images(&self, uid: &str) -> Result<[Option<Transfer>; 2]> {
        let mut pair = [None, None];
        for (index, (op, order)) in [("<", "DESC"), (">", "ASC")].iter().enumerate() {
            let sql = format!("SELECT data FROM attachments JOIN messages ON message_id=id
                WHERE thread=(SELECT thread FROM messages JOIN attachments ON id=message_id WHERE uid=?1)
                AND id {op} (SELECT message_id FROM attachments WHERE uid=?1)
                AND json_extract(data,'$.stage')='completed' AND json_extract(data,'$.file.size')<=16777216
                AND {IMAGE_SQL} ORDER BY id {order} LIMIT 1");
            let json: Option<String> = sqlx::query_scalar(&sql)
                .bind(uid)
                .fetch_optional(&self.0)
                .await?;
            pair[index] = json.as_deref().map(serde_json::from_str).transpose()?;
        }
        Ok(pair)
    }

    pub async fn file_page(&self, filter: FileFilter) -> Result<Vec<TransferRecord>> {
        // The message id is a stable pagination cursor even when a batch
        // contains many files sent in the same millisecond.
        let status = match filter.status {
            FileStatus::All => "",
            FileStatus::Active => "active",
            FileStatus::Waiting => "waiting",
            FileStatus::Offline => "offline",
            FileStatus::Completed => "completed",
            FileStatus::Failed => "failed",
            FileStatus::Interrupted => "interrupted",
            FileStatus::Cancelled => "cancelled",
            FileStatus::Rejected => "rejected",
        };
        let sql = format!(
            "SELECT m.id,thread,sent_at,data,x.details FROM attachments a JOIN messages m ON message_id=m.id
             LEFT JOIN message_context x ON x.id=m.id AND m.status IS NOT NULL
             WHERE m.id < ?1 AND (?2 IS NULL OR thread=?2)
             AND (?3='' OR instr(lower(json_extract(data,'$.file.name')),lower(?3))>0)
             AND (?4 IS NULL OR (status IS NOT NULL)=?4)
             AND (?5=0 OR {IMAGE_SQL})
             AND (?6='' OR CASE WHEN json_array_length(x.details,'$.deliveries')>0 THEN
                 CASE WHEN ?6='completed' THEN NOT EXISTS (
                     SELECT 1 FROM json_each(x.details,'$.deliveries') d
                     WHERE json_extract(d.value,'$.status') NOT IN ('delivered','sent'))
                 ELSE EXISTS (
                     SELECT 1 FROM json_each(x.details,'$.deliveries') d
                     WHERE json_extract(d.value,'$.status')=?6
                       OR (?6='failed' AND json_extract(d.value,'$.status')='changed')
                       OR (?6='active' AND json_extract(d.value,'$.status') IN ('queued','pending'))
                       OR (?6='waiting' AND json_extract(d.value,'$.status')='pending'))
                 END
             ELSE
                 (?6='active' AND json_extract(data,'$.stage') IN ('queued','waiting','transferring'))
                 OR (?6='interrupted' AND (json_extract(data,'$.interrupted')=1 OR
                     (json_extract(data,'$.stage')='failed' AND json_extract(data,'$.retained')>0)))
                 OR json_extract(data,'$.stage')=?6 OR (?6='failed' AND json_extract(data,'$.stage')='expired')
             END)
             ORDER BY message_id DESC LIMIT 100"
        );
        let rows = sqlx::query(&sql)
            .bind(filter.before.unwrap_or(i64::MAX))
            .bind(filter.key)
            .bind(filter.query.trim())
            .bind(filter.outgoing)
            .bind(filter.images)
            .bind(status)
            .fetch_all(&self.0)
            .await?;
        rows.iter()
            .map(|r| {
                Ok(TransferRecord {
                    details: r
                        .try_get::<Option<&str>, _>("details")?
                        .map(serde_json::from_str)
                        .transpose()?,
                    id: r.try_get("id")?,
                    key: r.try_get("thread")?,
                    at: r.try_get("sent_at")?,
                    item: serde_json::from_str(r.try_get("data")?)?,
                })
            })
            .collect()
    }

    pub async fn transfer_peer(&self, uid: &str) -> Result<(String, Peer)> {
        let row = sqlx::query(
            "SELECT c.thread,c.peer_json FROM attachments a JOIN messages m ON a.message_id=m.id
        JOIN conversations c ON m.thread=c.thread WHERE a.uid=?",
        )
        .bind(uid)
        .fetch_one(&self.0)
        .await?;
        Ok((
            row.try_get("thread")?,
            serde_json::from_str(row.try_get("peer_json")?)?,
        ))
    }

    pub(super) async fn finish_file(&self, item: &Transfer) -> Result<()> {
        let mut tx = self.0.begin().await?;
        sqlx::query("UPDATE attachments SET data=? WHERE uid=?")
            .bind(serde_json::to_string(item)?)
            .bind(&item.uid)
            .execute(&mut *tx)
            .await?;
        if item.outgoing {
            outbox::complete_attachment(&mut tx, item).await?;
            let status = if item.stage == Stage::Completed || item.image_sent_without_download() {
                "delivered"
            } else {
                "timeout"
            };
            sqlx::query("UPDATE messages SET status=? WHERE id=(SELECT message_id FROM attachments WHERE uid=?)")
                .bind(status).bind(&item.uid)
                .execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn recent_transfers(&self) -> Result<Vec<TransferRecord>> {
        let mut rows = self.file_page(FileFilter::default()).await?;
        // A long-running transfer can be older than the latest page.
        if rows.len() == 100 {
            let mut before = rows.last().map(|r| r.id);
            loop {
                let active = self
                    .file_page(FileFilter {
                        before,
                        status: FileStatus::Active,
                        ..Default::default()
                    })
                    .await?;
                let more = active.len() == 100;
                before = active.last().map(|r| r.id);
                rows.extend(active);
                if !more {
                    break;
                }
            }
        }
        Ok(rows)
    }

    pub async fn transfer(&self, uid: &str) -> Result<Transfer> {
        let row = sqlx::query("SELECT data FROM attachments WHERE uid=?")
            .bind(uid)
            .fetch_one(&self.0)
            .await?;
        Ok(serde_json::from_str(row.try_get("data")?)?)
    }
}
