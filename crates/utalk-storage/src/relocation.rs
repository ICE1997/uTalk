//! This transaction only moves local, non-secure Classic history. A destination
//! address never inherits the old route or file consent. Queued work moves with
//! the thread and is re-addressed to the new endpoint; only rows already handed
//! to the network block a merge.
mod auto;
#[cfg(test)]
mod tests;

use super::{Error, History, Profile, Result, directory, journal};
pub use auto::{Move, Verdict, movable};
use serde::Serialize;
use std::net::SocketAddrV4;
use std::time::{SystemTime, UNIX_EPOCH};
use utalk_domain::Peer;

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Relocated {
    /// The removed thread key and the one that now holds its history.
    pub from: String,
    pub to: String,
    pub profile: Option<Profile>,
    pub muted: bool,
    pub unread: i64,
    pub first_unread: Option<i64>,
    /// Outbox rows re-addressed to the new endpoint.
    pub queued: i64,
}

/// A thread's move from one address to another, shown in its timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Relocation {
    /// IP addresses without ports.
    pub from: String,
    pub to: String,
    /// Milliseconds since the Unix epoch, like a message's time.
    pub at: i64,
}

fn valid(peer: &Peer, key: &str) -> bool {
    directory::trackable(peer) && journal::peer_key(peer).is_ok_and(|k| k == key)
}
impl History {
    pub async fn merge_native(
        &self,
        old: SocketAddrV4,
        current: SocketAddrV4,
        uid: &str,
        last: Option<i64>,
        prefer_old: bool,
    ) -> Result<Relocated> {
        if old.ip() == current.ip()
            || old.port() != current.port()
            || uid.len() != 32
            || !uid.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Err(Error::Relocation);
        }
        let from = format!("nwt:{old}:{uid}");
        let to = format!("nwt:{current}:{uid}");
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let raw: String = sqlx::query_scalar("SELECT peer_json FROM nwt_contacts WHERE addr=?")
            .bind(current.to_string())
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(Error::Relocation)?;
        let peer: Peer = serde_json::from_str(&raw)?;
        if !valid(&peer, &to) || !peer.native_profile {
            return Err(Error::Relocation);
        }
        let previous: Option<String> =
            sqlx::query_scalar("SELECT peer_json FROM conversations WHERE thread=?")
                .bind(&from)
                .fetch_optional(&mut *tx)
                .await?;
        if let Some(s) = previous
            && !valid(&serde_json::from_str(&s)?, &from)
        {
            return Err(Error::Relocation);
        }
        let latest: Option<i64> = sqlx::query_scalar("SELECT max(id) FROM messages WHERE thread=?")
            .bind(&from)
            .fetch_one(&mut *tx)
            .await?;
        if latest != last {
            return Err(Error::Relocation);
        }
        // A claimed row may already be on the wire to the old address.
        if sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM outbox WHERE thread=? AND state='sending')",
        )
        .bind(&from)
        .fetch_one(&mut *tx)
        .await?
        {
            return Err(Error::PendingTexts);
        }
        if sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM message_details WHERE thread=? AND
            (status='pending' OR stage IN ('queued','waiting','transferring')))",
        )
        .bind(&from)
        .fetch_one(&mut *tx)
        .await?
        {
            return Err(Error::Active);
        }
        let mut profiles = Vec::new();
        for k in [&from, &to] {
            let raw: Option<String> =
                sqlx::query_scalar("SELECT data FROM contact_profiles WHERE thread=?")
                    .bind(k)
                    .fetch_optional(&mut *tx)
                    .await?;
            let p: Option<Profile> = raw.map(|s| serde_json::from_str(&s)).transpose()?;
            if let Some(p) = &p
                && (p.key != *k || !valid(&p.peer, k))
            {
                return Err(Error::Relocation);
            }
            profiles.push(p);
        }
        let mut profile = profiles.pop().unwrap();
        if let Some(old) = profiles.pop().unwrap() {
            let p = profile.get_or_insert_with(|| old.clone());
            if p.alias.is_empty() || prefer_old && !old.alias.is_empty() {
                p.alias = old.alias;
            }
            if p.category.is_empty() || prefer_old && !old.category.is_empty() {
                p.category = old.category;
            }
            p.favorite |= old.favorite;
            p.pinned |= old.pinned;
            p.key = to.clone();
            p.peer = peer.clone();
            sqlx::query("INSERT INTO contact_profiles(thread,data) VALUES (?,?) ON CONFLICT(thread) DO UPDATE SET data=excluded.data")
                .bind(&to).bind(serde_json::to_string(p)?).execute(&mut *tx).await?;
            sqlx::query("DELETE FROM contact_profiles WHERE thread=?")
                .bind(&from)
                .execute(&mut *tx)
                .await?;
        }
        // Retain every original message ID (including bookmarks, attachments and
        // reply targets). Never advance the read cursor past an unread message.
        let first: Option<i64> = sqlx::query_scalar(
            "SELECT min(m.id) FROM messages m JOIN conversations c ON c.thread=m.thread
            WHERE m.thread IN (?,?) AND m.outgoing=0 AND m.id>c.read_through",
        )
        .bind(&from)
        .bind(&to)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("INSERT OR IGNORE INTO conversations(thread,peer_json) VALUES(?,?)")
            .bind(&to)
            .bind(serde_json::to_string(&peer)?)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE messages SET thread=? WHERE thread=?")
            .bind(&to)
            .bind(&from)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE conversations SET read_through=coalesce(?2,(SELECT coalesce(max(id),0) FROM messages WHERE thread=?1)) WHERE thread=?1")
            .bind(&to).bind(first.map(|id|id-1)).execute(&mut *tx).await?;
        let unread: i64 = sqlx::query_scalar(
            "SELECT count(distinct unit) FROM incoming_units WHERE thread=? AND id>=?",
        )
        .bind(&to)
        .bind(first)
        .fetch_one(&mut *tx)
        .await?;
        let muted: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM thread_flags WHERE thread IN (?,?) AND muted=1)",
        )
        .bind(&from)
        .bind(&to)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("INSERT INTO thread_flags(thread,muted,hidden) VALUES (?,?,0) ON CONFLICT(thread) DO UPDATE SET muted=excluded.muted,hidden=0").bind(&to).bind(muted).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM thread_flags WHERE thread=?")
            .bind(&from)
            .execute(&mut *tx)
            .await?;
        // Earlier moves follow the history; this one is never placed before
        // a message already in either thread.
        sqlx::query("UPDATE relocations SET thread=? WHERE thread=?")
            .bind(&to)
            .bind(&from)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE shakes SET thread=? WHERE thread=?")
            .bind(&to)
            .bind(&from)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE mcp_sends SET thread=? WHERE thread=?")
            .bind(&to)
            .bind(&from)
            .execute(&mut *tx)
            .await?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        sqlx::query(
            "INSERT INTO relocations(thread,from_ip,to_ip,at)
             VALUES(?1,?2,?3,max(?4,coalesce((SELECT max(sent_at) FROM messages WHERE thread=?1),0)))",
        )
        .bind(&to)
        .bind(old.ip().to_string())
        .bind(current.ip().to_string())
        .bind(now)
        .execute(&mut *tx)
        .await?;
        let queued = move_outbox(&mut tx, (&from, &to), (old, current), uid).await?;
        sqlx::query("DELETE FROM image_rules WHERE thread=?")
            .bind(&from)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM conversations WHERE thread=?")
            .bind(&from)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Relocated {
            from,
            to,
            profile,
            muted,
            unread,
            first_unread: first,
            queued,
        })
    }
}

impl History {
    /// Every move of a thread, oldest first.
    pub async fn relocations(&self, key: &str) -> Result<Vec<Relocation>> {
        let rows: Vec<(String, String, i64)> = sqlx::query_as(
            "SELECT from_ip,to_ip,at FROM relocations WHERE thread=? ORDER BY at,rowid",
        )
        .bind(key)
        .fetch_all(&self.0)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(from, to, at)| Relocation { from, to, at })
            .collect())
    }
}

/// MCP rows belong to a grant scoped to the old thread, which the caller
/// revokes for both keys, so they are dropped like any revoked intent. Every
/// other row keeps its ID, order, state and deadline; its recipient identity
/// (`[content:|file:]classic:<addr>:<uid>`) follows the device to the new address.
async fn move_outbox(
    tx: &mut sqlx::SqliteConnection,
    (from, to): (&str, &str),
    (old, current): (SocketAddrV4, SocketAddrV4),
    uid: &str,
) -> Result<i64> {
    let before = format!("classic:{old}:{uid}");
    let after = format!("classic:{current}:{uid}");
    sqlx::query("DELETE FROM outbox WHERE thread=? AND identity GLOB 'mcp:*'")
        .bind(from)
        .execute(&mut *tx)
        .await?;
    Ok(sqlx::query(
        "UPDATE outbox SET thread=?1,
           identity=CASE WHEN identity=?3 OR substr(identity,-length(?3)-1)=':'||?3
                    THEN substr(identity,1,length(identity)-length(?3))||?4 ELSE identity END
         WHERE thread=?2",
    )
    .bind(to)
    .bind(from)
    .bind(before)
    .bind(after)
    .execute(&mut *tx)
    .await?
    .rows_affected() as i64)
}
