//! 自动投递先按设备身份取队首，再检查该任务的通道，避免已就绪的文字越过图片。
use super::recipient::text_identity;
use crate::{History, Result};
use utalk_domain::Peer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    Text,
    /// Only the live grant owner may claim this row. Desktop dispatch stops here.
    Mcp,
    Rich {
        images: bool,
    },
    File {
        folder: bool,
        attempts: i64,
    },
}

impl History {
    /// A list refresh may already have marked the row expired. Include it in
    /// this window so the dispatcher still re-evaluates the next waiting row.
    pub async fn expire_window(&self, since: i64, through: i64) -> Result<Vec<String>> {
        let keys = sqlx::query_scalar(
            "SELECT DISTINCT thread FROM outbox
             WHERE expires_ms>?*1000 AND expires_ms<=?*1000 AND state IN ('waiting','manual','failed','expired')",
        )
        .bind(since)
        .bind(through)
        .fetch_all(&self.0)
        .await?;
        if !keys.is_empty() {
            sqlx::query(
                "UPDATE outbox SET state='expired' WHERE expires_ms>?*1000 AND expires_ms<=?*1000
                 AND state IN ('waiting','manual','failed')",
            )
            .bind(since)
            .bind(through)
            .execute(&self.0)
            .await?;
        }
        Ok(keys)
    }

    /// 桌面和 MCP 的首次交接共用队列。等待下次重连的旧邀请不阻塞新消息。
    pub async fn has_pending(&self, key: &str) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM outbox o LEFT JOIN outbox_files f USING(id)
             WHERE thread=? AND state='waiting'
               AND (expires_ms IS NULL OR expires_ms>unixepoch()*1000) AND coalesce(f.attempts,0)=0)",
        )
        .bind(key)
        .fetch_one(&self.0)
        .await?)
    }

    /// Rows waiting now. Usually within the 32-entry capacity, but a
    /// relocation merge adds the old thread's rows to the new one.
    pub async fn waiting_count(&self, key: &str) -> Result<usize> {
        let n: i64 =
            sqlx::query_scalar("SELECT count(*) FROM outbox WHERE thread=? AND state='waiting'")
                .bind(key)
                .fetch_one(&self.0)
                .await?;
        Ok(n as usize)
    }

    /// 两个开关依次允许重邀普通文件、文件夹。只读摘要，不加载图片或完整快照。
    pub async fn next_pending(
        &self,
        key: &str,
        peer: &Peer,
        include_retries: (bool, bool),
    ) -> Result<Option<(i64, Next)>> {
        let Some(target) = text_identity(key, peer)? else {
            return Ok(None);
        };
        let (files, folders) = include_retries;
        let row = sqlx::query_as::<_, (i64, Option<i64>, Option<i64>, bool, bool)>(
            "SELECT o.id,c.images,f.attempts,json_extract(f.snapshot,'$.items') IS NOT NULL,
                    o.identity='mcp:'||?2
             FROM outbox o LEFT JOIN outbox_files f USING(id) LEFT JOIN outbox_content c USING(id)
             WHERE thread=?1 AND state='waiting' AND (expires_ms IS NULL OR expires_ms>unixepoch()*1000)
               AND identity IN (?2,'content:'||?2,'file:'||?2,'mcp:'||?2)
               AND (coalesce(f.attempts,0)=0 OR
                    CASE WHEN json_extract(f.snapshot,'$.items') IS NULL THEN ?3 ELSE ?4 END)
             ORDER BY o.id LIMIT 1",
        )
        .bind(key)
        .bind(target)
        .bind(files)
        .bind(folders)
        .fetch_optional(&self.0)
        .await?;
        Ok(row.map(|(id, images, attempts, folder, mcp)| {
            let next = if mcp {
                Next::Mcp
            } else if let Some(attempts) = attempts {
                Next::File { folder, attempts }
            } else if let Some(images) = images {
                Next::Rich { images: images > 0 }
            } else {
                Next::Text
            };
            (id, next)
        }))
    }
}

#[cfg(test)]
mod tests {
    use crate::{History, Result};

    #[tokio::test]
    async fn deadline_wakes_desktop_and_broker_threads_even_after_a_list_refresh() -> Result<()> {
        let tmp = tempfile::tempdir().unwrap();
        let db = History::open(&tmp.path().join("expiry.db")).await?;
        sqlx::query(
            "INSERT INTO outbox(thread,identity,body,state,expires_ms) VALUES
             ('d','secure:a','x','waiting',41000),('d','secure:a','z','expired',41000),
             ('p','secure:b','y','expired',41000),('m','mcp:x','a','waiting',41000)",
        )
        .execute(&db.0)
        .await?;
        let mut keys = db.expire_window(40, 41).await?;
        keys.sort();
        assert_eq!(keys, ["d", "m", "p"]);
        assert!(db.expire_window(41, 42).await?.is_empty());
        let waiting: Vec<String> =
            sqlx::query_scalar("SELECT thread FROM outbox WHERE state='waiting'")
                .fetch_all(&db.0)
                .await?;
        assert!(waiting.is_empty());
        Ok(())
    }
}
