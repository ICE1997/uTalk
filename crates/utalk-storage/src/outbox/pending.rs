//! 自动投递先按设备身份取队首，再检查该任务的通道，避免已就绪的文字越过图片。
use super::recipient::text_identity;
use crate::{History, Result};
use utalk_domain::Peer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    Text,
    Rich { images: bool },
    File { folder: bool, attempts: i64 },
}

impl History {
    /// 在线编辑器也要排在已有桌面任务之后。等待下次重连的旧邀请不阻塞新消息。
    pub async fn has_pending(&self, key: &str) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM outbox o LEFT JOIN outbox_files f USING(id)
             WHERE thread=? AND state='waiting' AND identity NOT GLOB 'mcp:*'
               AND (expires IS NULL OR expires>unixepoch()) AND coalesce(f.attempts,0)=0)",
        )
        .bind(key)
        .fetch_one(&self.0)
        .await?)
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
        let row = sqlx::query_as::<_, (i64, Option<i64>, Option<i64>, bool)>(
            "SELECT o.id,c.images,f.attempts,json_extract(f.snapshot,'$.items') IS NOT NULL
             FROM outbox o LEFT JOIN outbox_files f USING(id) LEFT JOIN outbox_content c USING(id)
             WHERE thread=?1 AND state='waiting' AND (expires IS NULL OR expires>unixepoch())
               AND identity IN (?2,'content:'||?2,'file:'||?2)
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
        Ok(row.map(|(id, images, attempts, folder)| {
            let next = if let Some(attempts) = attempts {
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
