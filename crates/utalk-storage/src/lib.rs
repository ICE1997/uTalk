//! SQLite history shared by the Tauri event writer and read commands.
//! IDs on the wire can repeat and need not fit a JS integer. Only local row
//! IDs are used as pagination cursors, read markers and delivery update keys.
use serde::Serialize;
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow},
};
use std::{
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use thiserror::Error;
use utalk_core::Peer;

pub mod journal;
pub const PAGE_SIZE: i64 = 50;

#[derive(Debug, Error)]
pub enum Error {
    #[error("历史数据库错误：{0}")]
    Database(#[from] sqlx::Error),
    #[error("无法读写联系人信息：{0}")]
    Metadata(#[from] serde_json::Error),
    #[error("收到未知会话的消息")]
    NoPeer,
}
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Serialize)]
pub struct Message {
    pub id: i64,
    pub packet: String,
    pub text: String,
    pub at: i64,
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Thread {
    pub key: String,
    pub peer: Peer,
    pub last: Message,
    pub unread: i64,
}

#[derive(Debug, Serialize)]
pub struct Page {
    pub messages: Vec<Message>,
    pub more: bool,
}

#[derive(Clone)]
pub struct History(SqlitePool);

fn message(row: &SqliteRow) -> Result<Message> {
    Ok(Message {
        id: row.try_get("id")?,
        packet: row.try_get("packet")?,
        text: row.try_get("body")?,
        at: row.try_get("sent_at")?,
        status: row.try_get("status")?,
    })
}

impl History {
    pub async fn open(path: &Path) -> Result<Self> {
        let opts = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(Duration::from_secs(5));
        let db = SqlitePoolOptions::new()
            .max_connections(3)
            .connect_with(opts)
            .await?;
        let mut tx = db.begin().await?;
        sqlx::raw_sql(include_str!("schema.sql"))
            .execute(&mut *tx)
            .await?;
        // No outstanding UDP requests survive an application restart.
        sqlx::query("UPDATE messages SET status='timeout' WHERE status='pending'")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Self(db))
    }
    pub async fn close(&self) {
        self.0.close().await;
    }

    pub async fn threads(&self) -> Result<Vec<Thread>> {
        let rows = sqlx::query(
            "SELECT c.thread, c.peer_json, m.id, m.packet, m.body, m.sent_at, m.status,
            (SELECT count(*) FROM messages u WHERE u.thread=c.thread
               AND u.status IS NULL AND u.id>c.read_through) AS unread
            FROM conversations c JOIN messages m ON m.id=(
                SELECT max(id) FROM messages t WHERE t.thread=c.thread
            ) ORDER BY m.id DESC",
        )
        .fetch_all(&self.0)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(Thread {
                    key: row.try_get("thread")?,
                    peer: serde_json::from_str(row.try_get("peer_json")?)?,
                    last: message(row)?,
                    unread: row.try_get("unread")?,
                })
            })
            .collect()
    }

    pub async fn page(&self, key: &str, before: Option<i64>, query: &str) -> Result<Page> {
        // instr treats %, _ and quotes literally, including in Chinese text.
        let rows = sqlx::query(
            "SELECT id, packet, body, sent_at, status FROM messages
            WHERE thread=?1 AND id<?2 AND (?3='' OR instr(lower(body),lower(?3))>0)
            ORDER BY id DESC LIMIT ?4",
        )
        .bind(key)
        .bind(before.unwrap_or(i64::MAX))
        .bind(query.trim())
        .bind(PAGE_SIZE + 1)
        .fetch_all(&self.0)
        .await?;
        let messages = rows
            .iter()
            .take(PAGE_SIZE as usize)
            .rev()
            .map(message)
            .collect::<Result<_>>()?;
        Ok(Page {
            messages,
            more: rows.len() > PAGE_SIZE as usize,
        })
    }

    pub async fn mark_read(&self, key: &str, through: i64) -> Result<()> {
        sqlx::query(
            "UPDATE conversations SET read_through=max(read_through,?2)
            WHERE thread=?1 AND EXISTS (SELECT 1 FROM messages WHERE id=?2 AND thread=?1)",
        )
        .bind(key)
        .bind(through)
        .execute(&self.0)
        .await?;
        Ok(())
    }

    async fn append(
        &self,
        key: &str,
        peer: &Peer,
        packet: u64,
        text: String,
        mine: bool,
    ) -> Result<Message> {
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let packet = packet.to_string();
        let status = mine.then_some("pending".to_owned());
        let mut tx = self.0.begin().await?;
        sqlx::query(
            "INSERT INTO conversations(thread,peer_json) VALUES(?1,?2)
            ON CONFLICT(thread) DO UPDATE SET peer_json=excluded.peer_json",
        )
        .bind(key)
        .bind(serde_json::to_string(peer)?)
        .execute(&mut *tx)
        .await?;
        let id = sqlx::query(
            "INSERT INTO messages(thread,packet,body,sent_at,status) VALUES(?,?,?,?,?)",
        )
        .bind(key)
        .bind(&packet)
        .bind(&text)
        .bind(at)
        .bind(&status)
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();
        tx.commit().await?;
        Ok(Message {
            id,
            packet,
            text,
            at,
            status,
        })
    }

    async fn finish(&self, id: i64, delivered: bool) -> Result<()> {
        sqlx::query("UPDATE messages SET status=? WHERE id=? AND status='pending'")
            .bind(if delivered { "delivered" } else { "timeout" })
            .bind(id)
            .execute(&self.0)
            .await?;
        Ok(())
    }
}
