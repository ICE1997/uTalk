//! 振屏 lines kept in a conversation. Not messages: no unread count, search
//! or export.
use crate::{History, Result};
use serde::Serialize;
use std::time::{SystemTime, UNIX_EPOCH};
use utalk_domain::Peer;

/// One 振屏 shown in a thread's timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Shake {
    /// Milliseconds since the Unix epoch, like a message's time.
    pub at: i64,
    /// Sent by this device.
    pub mine: bool,
}

impl History {
    /// Keep a 振屏 in the thread, opening the thread if it has no history yet.
    pub async fn add_shake(&self, key: &str, peer: &Peer, mine: bool) -> Result<Shake> {
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let mut tx = self.0.begin().await?;
        sqlx::query("INSERT OR IGNORE INTO conversations(thread,peer_json) VALUES(?,?)")
            .bind(key)
            .bind(serde_json::to_string(peer)?)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO shakes(thread,mine,at) VALUES(?,?,?)")
            .bind(key)
            .bind(mine)
            .bind(at)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Shake { at, mine })
    }

    /// Every 振屏 of a thread, oldest first.
    pub async fn shakes(&self, key: &str) -> Result<Vec<Shake>> {
        let rows: Vec<(i64, bool)> =
            sqlx::query_as("SELECT at,mine FROM shakes WHERE thread=? ORDER BY at,rowid")
                .bind(key)
                .fetch_all(&self.0)
                .await?;
        Ok(rows
            .into_iter()
            .map(|(at, mine)| Shake { at, mine })
            .collect())
    }
}
