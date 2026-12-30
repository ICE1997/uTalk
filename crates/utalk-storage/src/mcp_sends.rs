//! MCP send records that outlive a restart: links and status only, never the
//! text or a file path. The MCP host owns their meaning.
use crate::{History, Result};
use sqlx::Row;

/// How long a record stays queryable, like an offline text at most.
pub const RETENTION_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendRecord {
    pub send_id: String,
    pub owner: String,
    pub request_id: Option<String>,
    pub digest: [u8; 32],
    pub thread: String,
    pub conversation: String,
    pub kind: String,
    pub tool: String,
    pub status: String,
    pub transfer_uid: Option<String>,
    pub message_id: Option<i64>,
    pub created_at: i64,
    pub expires_at: i64,
}

const COLUMNS: &str = "send_id,owner,request_id,digest,thread,conversation,kind,tool,status,\
                       transfer_uid,message_id,created_at,expires_at";

fn record(row: &sqlx::sqlite::SqliteRow) -> Result<SendRecord> {
    let digest: Vec<u8> = row.try_get("digest")?;
    Ok(SendRecord {
        send_id: row.try_get("send_id")?,
        owner: row.try_get("owner")?,
        request_id: row.try_get("request_id")?,
        digest: digest.try_into().unwrap_or([0; 32]),
        thread: row.try_get("thread")?,
        conversation: row.try_get("conversation")?,
        kind: row.try_get("kind")?,
        tool: row.try_get("tool")?,
        status: row.try_get("status")?,
        transfer_uid: row.try_get("transfer_uid")?,
        message_id: row.try_get("message_id")?,
        created_at: row.try_get("created_at")?,
        expires_at: row.try_get("expires_at")?,
    })
}

impl History {
    /// Insert a record, or update the status and links of an existing one.
    /// The owner, request and content of a send never change.
    pub async fn save_mcp_send(&self, r: &SendRecord, now: i64) -> Result<()> {
        let mut tx = self.0.begin().await?;
        // An expired record no longer reserves its request_id.
        sqlx::query("DELETE FROM mcp_sends WHERE owner=? AND request_id=? AND created_at<=?")
            .bind(&r.owner)
            .bind(&r.request_id)
            .bind(now - RETENTION_MS)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO mcp_sends(send_id,owner,request_id,digest,thread,conversation,kind,tool,
                 status,transfer_uid,message_id,created_at,expires_at,updated_at)
             VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)
             ON CONFLICT(send_id) DO UPDATE SET status=excluded.status,
                 transfer_uid=coalesce(excluded.transfer_uid,transfer_uid),
                 message_id=coalesce(excluded.message_id,message_id),
                 updated_at=excluded.updated_at",
        )
        .bind(&r.send_id)
        .bind(&r.owner)
        .bind(&r.request_id)
        .bind(&r.digest[..])
        .bind(&r.thread)
        .bind(&r.conversation)
        .bind(&r.kind)
        .bind(&r.tool)
        .bind(&r.status)
        .bind(&r.transfer_uid)
        .bind(r.message_id)
        .bind(r.created_at)
        .bind(r.expires_at)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn mcp_send(
        &self,
        owner: &str,
        send_id: &str,
        now: i64,
    ) -> Result<Option<SendRecord>> {
        let sql =
            format!("SELECT {COLUMNS} FROM mcp_sends WHERE owner=? AND send_id=? AND created_at>?");
        let row = sqlx::query(&sql)
            .bind(owner)
            .bind(send_id)
            .bind(now - RETENTION_MS)
            .fetch_optional(&self.0)
            .await?;
        row.as_ref().map(record).transpose()
    }

    pub async fn mcp_send_by_request(
        &self,
        owner: &str,
        request_id: &str,
        now: i64,
    ) -> Result<Option<SendRecord>> {
        let sql = format!(
            "SELECT {COLUMNS} FROM mcp_sends WHERE owner=? AND request_id=? AND created_at>?"
        );
        let row = sqlx::query(&sql)
            .bind(owner)
            .bind(request_id)
            .bind(now - RETENTION_MS)
            .fetch_optional(&self.0)
            .await?;
        row.as_ref().map(record).transpose()
    }

    /// The newest records of a client.
    pub async fn mcp_sends(&self, owner: &str, limit: i64, now: i64) -> Result<Vec<SendRecord>> {
        let sql = format!(
            "SELECT {COLUMNS} FROM mcp_sends WHERE owner=? AND created_at>?
             ORDER BY created_at DESC, rowid DESC LIMIT ?"
        );
        let rows = sqlx::query(&sql)
            .bind(owner)
            .bind(now - RETENTION_MS)
            .bind(limit)
            .fetch_all(&self.0)
            .await?;
        rows.iter().map(record).collect()
    }

    /// Once per run, before any use: drop old records and those of clients
    /// that no longer exist, and settle what the previous run left open.
    /// A text still waiting for its contact was cancelled when uTalk exited.
    /// Anything still being submitted has an unknown outcome: never resend it.
    pub async fn settle_mcp_sends(&self, owners: &[String], now: i64) -> Result<()> {
        self.prune_mcp_sends(owners, now).await?;
        sqlx::query(
            "UPDATE mcp_sends SET updated_at=?, status=CASE status
                 WHEN 'queued' THEN 'cancelled' ELSE 'unknown' END
             WHERE status IN ('queued','sending')",
        )
        .bind(now)
        .execute(&self.0)
        .await?;
        Ok(())
    }

    /// Drop expired records and those of clients that no longer exist.
    pub async fn prune_mcp_sends(&self, owners: &[String], now: i64) -> Result<()> {
        sqlx::query(
            "DELETE FROM mcp_sends WHERE created_at<=?
             OR owner NOT IN (SELECT value FROM json_each(?))",
        )
        .bind(now - RETENTION_MS)
        .bind(serde_json::to_string(owners)?)
        .execute(&self.0)
        .await?;
        Ok(())
    }

    /// Records of a client that was revoked or replaced.
    pub async fn forget_mcp_sends(&self, owner: &str) -> Result<()> {
        sqlx::query("DELETE FROM mcp_sends WHERE owner=?")
            .bind(owner)
            .execute(&self.0)
            .await?;
        Ok(())
    }
}
