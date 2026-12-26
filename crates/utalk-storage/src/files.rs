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
    Completed,
    Failed,
    Cancelled,
    Rejected,
}

impl History {
    pub async fn file_page(&self, filter: FileFilter) -> Result<Vec<TransferRecord>> {
        // The message id is a stable pagination cursor even when a batch
        // contains many files sent in the same millisecond.
        let status = match filter.status {
            FileStatus::All => "",
            FileStatus::Completed => "completed",
            FileStatus::Failed => "failed",
            FileStatus::Cancelled => "cancelled",
            FileStatus::Rejected => "rejected",
        };
        let rows=sqlx::query(
            "SELECT id,thread,sent_at,data FROM attachments JOIN messages ON message_id=id
             WHERE id < ?1 AND (?2 IS NULL OR thread=?2)
             AND (?3='' OR instr(lower(json_extract(data,'$.file.name')),lower(?3))>0)
             AND (?4 IS NULL OR (status IS NOT NULL)=?4)
             AND (?5=0 OR json_extract(data,'$.file.image') OR lower(json_extract(data,'$.file.name')) LIKE '%.png')
             AND (?6='' OR json_extract(data,'$.stage')=?6 OR (?6='failed' AND json_extract(data,'$.stage')='expired'))
             ORDER BY message_id DESC LIMIT 100"
        ).bind(filter.before.unwrap_or(i64::MAX)).bind(filter.key).bind(filter.query.trim()).bind(filter.outgoing).bind(filter.images).bind(status)
        .fetch_all(&self.0).await?;
        rows.iter()
            .map(|r| {
                Ok(TransferRecord {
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
