use super::{Error, History, Peer, Result, TransferRecord, outbox};
use serde::Deserialize;
use sqlx::Row;
use utalk_domain::Stage;
use utalk_domain::{GroupShare, Transfer};

#[cfg(test)]
mod benchmark;
mod scope;
#[cfg(test)]
mod tests;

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
    Attention,
    Waiting,
    Offline,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
    Rejected,
}

const IMAGE_SQL: &str = "(NOT a.folder AND (a.image OR lower(substr(a.name,-4)) IN ('.png','.jpg') OR lower(substr(a.name,-5)) IN ('.jpeg','.webp')))";

impl History {
    pub(super) async fn group_recipient(
        &self,
        key: &str,
        link: &GroupShare,
        uid: &str,
    ) -> Result<(i64, usize)> {
        let row: i64 = sqlx::query_scalar(
            "SELECT m.id FROM messages m JOIN message_context x ON m.id=x.id
             WHERE m.thread=? AND m.outgoing=1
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
             WHERE a.uid=? AND m.thread=? AND m.outgoing=0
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

    /// The direct conversation, message row and recall flag of a received
    /// attachment. Group rows and uploads have none.
    pub async fn direct_download(&self, uid: &str) -> Result<Option<(String, i64, bool)>> {
        let row = sqlx::query(
            "SELECT m.thread,m.id,coalesce(x.recalled,0) AS recalled FROM attachments a
             JOIN messages m ON a.message_id=m.id LEFT JOIN message_context x ON x.id=m.id
             WHERE a.uid=? AND a.outgoing=0 AND m.thread NOT LIKE 'room:%'",
        )
        .bind(uid)
        .fetch_optional(&self.0)
        .await?;
        row.map(|r| {
            Ok((
                r.try_get("thread")?,
                r.try_get("id")?,
                r.try_get("recalled")?,
            ))
        })
        .transpose()
    }

    pub(super) async fn record_image_ack(&self, item: &Transfer) -> Result<()> {
        sqlx::query("UPDATE attachment_json SET data=? WHERE uid=?")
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
            let sql = format!("SELECT a.data FROM attachment_json a JOIN messages m ON a.message_id=m.id
                WHERE m.thread=(SELECT thread FROM messages JOIN attachments ON id=message_id WHERE uid=?1)
                AND m.id {op} (SELECT message_id FROM attachments WHERE uid=?1)
                AND a.stage='completed' AND a.size<=16777216
                AND {IMAGE_SQL} ORDER BY m.id {order} LIMIT 1");
            let json: Option<String> = sqlx::query_scalar(&sql)
                .bind(uid)
                .fetch_optional(&self.0)
                .await?;
            pair[index] = json.as_deref().map(serde_json::from_str).transpose()?;
        }
        Ok(pair)
    }

    pub async fn file_page(&self, filter: FileFilter) -> Result<Vec<TransferRecord>> {
        let status = match filter.status {
            FileStatus::All => "",
            FileStatus::Active => "active",
            FileStatus::Attention => "attention",
            FileStatus::Waiting => "waiting",
            FileStatus::Offline => "offline",
            FileStatus::Completed => "completed",
            FileStatus::Failed => "failed",
            FileStatus::Interrupted => "interrupted",
            FileStatus::Cancelled => "cancelled",
            FileStatus::Rejected => "rejected",
        };
        self.file_records(filter, status).await
    }

    async fn file_records(&self, filter: FileFilter, status: &str) -> Result<Vec<TransferRecord>> {
        // The message id is a stable pagination cursor even when a batch
        // contains many files sent in the same millisecond.
        let predicate = match status {
            "active" | "attention" | "completed" => scope::TAB,
            _ => scope::RAW,
        };
        let sql = format!(
            "SELECT m.id,thread,sent_at,a.data,x.details FROM attachment_json a JOIN messages m ON message_id=m.id
             LEFT JOIN message_context_json x ON x.id=m.id AND m.outgoing=1
             WHERE m.id < ?1 AND (?2 IS NULL OR thread=?2)
             AND (?3='' OR instr(lower(a.name),lower(?3))>0)
             AND (?4 IS NULL OR m.outgoing=?4)
             AND (?5=0 OR {IMAGE_SQL})
             AND (?6='' OR {predicate})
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

    pub(super) async fn finish_file(&self, item: &mut Transfer) -> Result<()> {
        // Take the writer slot before reading the claim. Upgrading a stale
        // WAL snapshot can fail immediately, even with a busy timeout.
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        if item.outgoing {
            outbox::complete_attachment(&mut tx, item).await?;
            let status = if item.stage == Stage::Completed {
                "delivered"
            } else if item.image_sent_without_download() {
                "sent"
            } else {
                "timeout"
            };
            sqlx::query("UPDATE messages SET status=? WHERE id=(SELECT message_id FROM attachments WHERE uid=?)")
                .bind(status).bind(&item.uid)
                .execute(&mut *tx).await?;
        }
        sqlx::query("UPDATE attachment_json SET data=? WHERE uid=?")
            .bind(serde_json::to_string(item)?)
            .bind(&item.uid)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn recent_transfers(&self) -> Result<Vec<TransferRecord>> {
        let mut rows = self.file_page(FileFilter::default()).await?;
        // 启动时跟踪所有仍会更新的任务，包括“待处理”中的接收邀请和部分失败的群卡。
        if rows.len() == 100 {
            let mut before = rows.last().map(|r| r.id);
            loop {
                let active = self
                    .file_records(
                        FileFilter {
                            before,
                            ..Default::default()
                        },
                        "live",
                    )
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
        let row = sqlx::query("SELECT data FROM attachment_json WHERE uid=?")
            .bind(uid)
            .fetch_one(&self.0)
            .await?;
        Ok(serde_json::from_str(row.try_get("data")?)?)
    }

    /// The message row of an outgoing transfer in this conversation.
    pub async fn outgoing_transfer_message(&self, thread: &str, uid: &str) -> Result<Option<i64>> {
        Ok(sqlx::query_scalar(
            "SELECT a.message_id FROM attachments a JOIN messages m ON m.id=a.message_id
             WHERE a.uid=? AND a.outgoing=1 AND m.thread=?",
        )
        .bind(uid)
        .bind(thread)
        .fetch_optional(&self.0)
        .await?)
    }
}
