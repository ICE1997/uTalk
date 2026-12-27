use super::{History, Peer, Result, TransferRecord};
use serde::Deserialize;
use sqlx::Row;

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
    pub async fn own_card(&self) -> Result<(u8, String, Option<Vec<u8>>)> {
        Ok(
            sqlx::query_as("SELECT status,signature,png FROM own_card WHERE singleton=1")
                .fetch_optional(&self.0)
                .await?
                .unwrap_or_default(),
        )
    }
    pub async fn store_card(&self, status: u8, signature: &str, png: Option<&[u8]>) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO own_card VALUES(1,?,?,?)")
            .bind(status)
            .bind(signature)
            .bind(png)
            .execute(&self.0)
            .await?;
        Ok(())
    }
    pub async fn set_image_rule(&self, key: &str, scope: &str, mib: u8) -> Result<()> {
        if mib == 0 {
            sqlx::query("DELETE FROM image_rules WHERE thread=?")
                .bind(key)
                .execute(&self.0)
                .await?;
        } else {
            sqlx::query("INSERT OR REPLACE INTO image_rules(thread,scope,mib) VALUES(?,?,?)")
                .bind(key)
                .bind(scope)
                .bind(mib)
                .execute(&self.0)
                .await?;
        }
        Ok(())
    }
    pub async fn image_rule(&self, key: &str) -> Result<Option<(String, u8)>> {
        Ok(
            sqlx::query_as("SELECT scope,mib FROM image_rules WHERE thread=?")
                .bind(key)
                .fetch_optional(&self.0)
                .await?,
        )
    }
    // Bound the result even for a thread with years of pictures. Do not mix
    // conversations when navigating from the global transfer center.
    pub async fn adjacent_images(&self, uid: &str) -> Result<[Option<utalk_core::Transfer>; 2]> {
        let mut pair = [None, None];
        for (index, (op, order)) in [("<", "DESC"), (">", "ASC")].iter().enumerate() {
            let sql=format!("SELECT data FROM attachments JOIN messages ON message_id=id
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
        let sql=format!(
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

    pub async fn transfer_limits(&self) -> Result<utalk_core::TransferLimits> {
        let value: Option<String> =
            sqlx::query_scalar("SELECT data FROM transfer_limits WHERE id=1")
                .fetch_optional(&self.0)
                .await?;
        Ok(value
            .map(|json| serde_json::from_str(&json))
            .transpose()?
            .unwrap_or_default())
    }
    pub async fn store_transfer_limits(&self, limits: utalk_core::TransferLimits) -> Result<()> {
        limits.validate().map_err(|_| crate::Error::InvalidLimits)?;
        sqlx::query("INSERT INTO transfer_limits(id,data) VALUES(1,?) ON CONFLICT(id) DO UPDATE SET data=excluded.data")
            .bind(serde_json::to_string(&limits)?).execute(&self.0).await?;
        Ok(())
    }
    pub async fn download_dir(&self) -> Result<Option<String>> {
        Ok(
            sqlx::query_scalar("SELECT directory FROM downloads WHERE id=1")
                .fetch_optional(&self.0)
                .await?,
        )
    }
    pub async fn set_download_dir(&self, dir: Option<&str>) -> Result<()> {
        if let Some(path) = dir {
            sqlx::query("INSERT INTO downloads(id,directory) VALUES(1,?) ON CONFLICT(id) DO UPDATE SET directory=excluded.directory")
                .bind(path).execute(&self.0).await?;
        } else {
            sqlx::query("DELETE FROM downloads WHERE id=1")
                .execute(&self.0)
                .await?;
        }
        Ok(())
    }
}
