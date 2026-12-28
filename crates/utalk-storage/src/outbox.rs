//! 待发队列的共用配置、列表和取消入口。各类任务分别负责自己的认领条件。
mod attachments;
mod composition;
#[cfg(test)]
mod composition_tests;
mod inline;
mod mcp;
mod pending;
#[cfg(test)]
mod quota_tests;
mod recipient;
#[cfg(test)]
mod tests;
mod text;

use crate::{Error, History, Result, room_text};
pub(super) use attachments::complete_attachment;
pub use attachments::{AttachmentFailure, SubmissionMode};
pub use composition::Entry;
pub use inline::QueuedInline;
pub use pending::Next;
use serde::Serialize;
use sqlx::{Row, Sqlite, Transaction, sqlite::SqliteRow};
pub use text::TextSubmission;

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "QueuedFile"))]
pub struct FileInfo {
    pub size: u64,
    pub items: Option<usize>,
    pub attempts: i64,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "QueuedItem"))]
pub struct Queued {
    pub id: i64,
    pub forwarded: bool,
    pub key: String,
    pub mcp: bool,
    pub file: Option<FileInfo>,
    pub reply: Option<i64>,
    /// 只给可编辑的内网通文字回复返回可用字数，不向界面附带被引用的原文。
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub body_limit: Option<usize>,
    pub images: i64,
    pub body: String,
    pub state: String,
    pub expires: Option<i64>,
}

pub(super) const EXPIRE: &str = "UPDATE outbox SET state='expired'
    WHERE state IN ('waiting','manual','failed') AND expires_ms<=unixepoch()*1000";
const MAX_PENDING: usize = 32;
const QUEUED: &str = "SELECT o.id,thread,body,state,expires_ms/1000 AS expires,attempts,identity GLOB 'mcp:*' AS mcp,
    EXISTS(SELECT 1 FROM outbox_forwards WHERE id=o.id) AS forwarded,
    c.reply, coalesce(c.images,0) AS images,
    CASE WHEN c.reply IS NOT NULL AND c.images=0 AND o.state IN ('waiting','manual')
              AND o.identity GLOB 'content:classic:*'
         THEN (SELECT m.body FROM message_details m
               WHERE m.thread=o.thread AND m.id=c.reply AND m.recalled=0)
    END AS quoted_body,
    json_extract(snapshot,'$.size') AS bytes,json_extract(snapshot,'$.items') AS items";

impl sqlx::FromRow<'_, SqliteRow> for Queued {
    fn from_row(row: &SqliteRow) -> std::result::Result<Self, sqlx::Error> {
        let file = if let Some(attempts) = row.try_get::<Option<i64>, _>("attempts")? {
            Some(FileInfo {
                size: row.try_get::<i64, _>("bytes")? as u64,
                items: row.try_get::<Option<i64>, _>("items")?.map(|n| n as usize),
                attempts,
            })
        } else {
            None
        };
        Ok(Self {
            id: row.try_get("id")?,
            forwarded: row.try_get("forwarded")?,
            key: row.try_get("thread")?,
            mcp: row.try_get("mcp")?,
            reply: row.try_get("reply")?,
            body_limit: row
                .try_get::<Option<&str>, _>("quoted_body")?
                .map(composition::native_reply_limit),
            images: row.try_get("images")?,
            file,
            body: row.try_get("body")?,
            state: row.try_get("state")?,
            expires: row.try_get("expires")?,
        })
    }
}

#[derive(Default, Clone, Copy, serde::Deserialize)]
#[serde(default)]
pub struct Schedule {
    pub id: Option<i64>,
    pub ttl: Option<i64>,
    pub manual: bool,
}

impl Schedule {
    fn validate_ttl(&self) -> Result<()> {
        match self.ttl {
            None | Some(0 | 3600 | 86400 | 604800) => Ok(()),
            _ => Err(Error::InvalidPending),
        }
    }

    fn initial_state(&self) -> &'static str {
        if self.manual { "manual" } else { "waiting" }
    }
}

impl History {
    /// 过期、检查整批容量、写入共用一个事务。即使从未打开过列表，也能释放到期任务。
    /// 正在发送、失败和结果未知等仍占位，避免把未核对的任务当作历史清理。
    async fn reserve_outbox(
        &self,
        key: &str,
        count: usize,
    ) -> Result<Transaction<'static, Sqlite>> {
        if !(1..=MAX_PENDING).contains(&count) {
            return Err(Error::InvalidPending);
        }
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::QueryBuilder::new(EXPIRE)
            .push(" AND thread=")
            .push_bind(key)
            .build()
            .execute(&mut *tx)
            .await?;
        let used: i64 =
            sqlx::query_scalar("SELECT count(*) FROM outbox WHERE thread=? AND state!='expired'")
                .bind(key)
                .fetch_one(&mut *tx)
                .await?;
        if used > (MAX_PENDING - count) as i64 {
            return Err(Error::InvalidPending);
        }
        Ok(tx)
    }

    /// Direct entries stay visible in every state, even after their contact
    /// disappears. No need to expire or load their contents for this filter.
    pub async fn queued_thread_keys(&self) -> Result<Vec<String>> {
        let mut query = sqlx::QueryBuilder::new("SELECT thread FROM outbox UNION SELECT m.thread");
        Ok(query
            .push(room_text::REVIEWABLE_JOBS)
            .push(" ORDER BY 1")
            .build_query_scalar()
            .fetch_all(&self.0)
            .await?)
    }

    pub async fn queued_texts(&self, key: &str) -> Result<Vec<Queued>> {
        self.outbox_rows(Some(key)).await
    }

    pub async fn outbox_rows(&self, key: Option<&str>) -> Result<Vec<Queued>> {
        let mut expire = sqlx::QueryBuilder::new(EXPIRE);
        let mut rows = sqlx::QueryBuilder::new(QUEUED);
        rows.push(" FROM outbox o LEFT JOIN outbox_files f ON o.id=f.id LEFT JOIN outbox_content c ON o.id=c.id");
        // A nullable OR predicate prevents SQLite from seeking queued_for.
        if let Some(key) = key {
            expire.push(" AND thread=").push_bind(key);
            rows.push(" WHERE o.thread=").push_bind(key);
        }
        expire.build().execute(&self.0).await?;
        Ok(rows
            .push(" ORDER BY o.id")
            .build_query_as()
            .fetch_all(&self.0)
            .await?)
    }

    /// Files already submitted have a live transfer card in the timeline.
    pub async fn queued_files(&self) -> Result<Vec<Queued>> {
        sqlx::QueryBuilder::new(EXPIRE)
            .push(" AND id IN (SELECT id FROM outbox_files)")
            .build()
            .execute(&self.0)
            .await?;
        Ok(sqlx::QueryBuilder::new(QUEUED)
            .push(" FROM outbox_files f JOIN outbox o ON o.id=f.id")
            .push(" LEFT JOIN outbox_content c ON o.id=c.id")
            .push(" WHERE o.state!='sending' ORDER BY f.id")
            .build_query_as()
            .fetch_all(&self.0)
            .await?)
    }
    pub async fn cancel_text(&self, key: &str, id: i64) -> Result<()> {
        if sqlx::query("DELETE FROM outbox WHERE thread=? AND id=? AND state!='sending'")
            .bind(key)
            .bind(id)
            .execute(&self.0)
            .await?
            .rows_affected()
            == 0
        {
            return Err(Error::Missing);
        }
        Ok(())
    }

    pub async fn cancel_pending_texts(&self, key: &str, ids: &[i64]) -> Result<u64> {
        if ids.is_empty() || ids.len() > MAX_PENDING {
            return Err(Error::InvalidPending);
        }
        Ok(sqlx::query(
            "DELETE FROM outbox WHERE thread=? AND state IN ('waiting','manual')
             AND id IN (SELECT value FROM json_each(?))",
        )
        .bind(key)
        .bind(serde_json::to_string(ids)?)
        .execute(&self.0)
        .await?
        .rows_affected())
    }
}
