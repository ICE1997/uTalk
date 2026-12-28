//! This transaction only moves local, non-secure Classic history. A destination
//! address never inherits the old route, file consent or outgoing queue.
use super::{Error, History, Profile, Result, directory, journal};
use serde::Serialize;
use std::net::SocketAddrV4;
use utalk_domain::Peer;

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Relocated {
    pub profile: Option<Profile>,
    pub muted: bool,
    pub unread: i64,
    pub first_unread: Option<i64>,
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
        if sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM outbox WHERE thread=?)")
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
            profile,
            muted,
            unread,
            first_unread: first,
        })
    }
}
