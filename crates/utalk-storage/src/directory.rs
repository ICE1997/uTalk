//! The address book is separate from chat history, profiles and trust.
//! A cached address can supply a display hint, never permission to send.
use super::{Error, History, Result, journal};
use serde::Serialize;
use std::time::{SystemTime, UNIX_EPOCH};
use utalk_domain::{Client, Peer};

const MAX_DIRECTORY: i64 = 16_384;

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct DirectoryEntry {
    pub key: String,
    pub peer: Peer,
    pub last_seen: Option<i64>,
}

// Metadata belongs to the local cache, never the wire Peer: the observation
// time is a column. Older rows and archives carried it inside the JSON; it is
// ignored when parsing the peer.

pub(crate) fn trackable(p: &Peer) -> bool {
    p.client == Client::Nwt && !p.changed && p.node.is_none() && p.fingerprint.is_none()
}

fn known_group(group: &str) -> bool {
    !matches!(group.trim(), "" | "内网通联系人" | "内网通" | "未分组")
}

fn stored(raw: &str) -> Result<Peer> {
    let p: Peer = serde_json::from_str(raw)?;
    if p.client != Client::Nwt || p.fingerprint.is_some() || p.node.is_some() {
        return Err(Error::InvalidDirectoryEntry);
    }
    Ok(p)
}
impl History {
    pub async fn nwt_contacts(&self) -> Result<Vec<DirectoryEntry>> {
        let rows: Vec<(String, Option<i64>)> =
            sqlx::query_as("SELECT peer_json,last_seen FROM nwt_contacts ORDER BY rowid DESC")
                .fetch_all(&self.0)
                .await?;
        rows.iter()
            .map(|(s, last_seen)| {
                let mut peer = stored(s)?;
                let last_seen = *last_seen;
                // An address book row is not an active session. Older versions
                // persisted the sender's ephemeral file port as part of the peer.
                peer.native_chat = false;
                peer.native_file_port = None;
                peer.native_info.status = None;
                Ok(DirectoryEntry {
                    key: journal::peer_key(&peer)?,
                    last_seen,
                    peer,
                })
            })
            .collect()
    }

    // A delayed disconnect cannot update a different occupant of a reused IP.
    pub(crate) async fn seen_until(&self, peer: &Peer, at: i64) -> Result<()> {
        sqlx::query(
            "UPDATE nwt_contacts SET last_seen=?
                     WHERE addr=? AND nwt_uid IS ?
                       AND json_extract(peer_json,'$.user')=? AND json_extract(peer_json,'$.host')=?
                       AND coalesce(last_seen,0) < ?",
        )
        .bind(at)
        .bind(peer.addr.to_string())
        .bind(&peer.nwt_uid)
        .bind(&peer.user)
        .bind(&peer.host)
        .bind(at)
        .execute(&self.0)
        .await?;
        Ok(())
    }

    pub(crate) async fn remember_nwt(&self, peer: &Peer) -> Result<Peer> {
        if !trackable(peer) {
            return Ok(peer.clone());
        }
        let addr = peer.addr.to_string();
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let raw: Option<String> =
            sqlx::query_scalar("SELECT peer_json FROM nwt_contacts WHERE addr=?")
                .bind(&addr)
                .fetch_optional(&mut *tx)
                .await?;
        let mut previous = raw.as_deref().map(stored).transpose()?;
        // A different IPMsg login may occupy this slot before any Classic
        // announcement arrives. Preserve the known UID's offline card in
        // that case too. It can be recovered at either address on return.
        if let Some(old) = &previous
            && let Some(old_uid) = &old.nwt_uid
            && match &peer.nwt_uid {
                Some(uid) => uid != old_uid,
                None => old.user != peer.user || old.host != peer.host,
            }
        {
            // Upgraded history can seed one device at two addresses. The
            // newer card wins the single offline slot.
            sqlx::query("UPDATE OR REPLACE nwt_contacts SET addr=? WHERE addr=?")
                .bind(format!("offline:{old_uid}"))
                .bind(&addr)
                .execute(&mut *tx)
                .await?;
            previous = None;
        }
        if let Some(uid) = &peer.nwt_uid {
            let moved: Option<String> = sqlx::query_scalar(
                "DELETE FROM nwt_contacts WHERE addr<>? AND nwt_uid=? RETURNING peer_json",
            )
            .bind(&addr)
            .bind(uid)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(moved) = moved {
                previous = Some(stored(&moved)?);
            }
        }
        let mut saved = peer.clone();
        let mut has_cached_card = false;
        let mut legacy_thread = false;
        if let Some(old) = previous {
            let same_login =
                old.addr == peer.addr && old.user == peer.user && old.host == peer.host;
            if saved.nwt_uid.is_none() && same_login {
                saved.nwt_uid.clone_from(&old.nwt_uid);
            }
            let same_device = saved.nwt_uid.is_some() && saved.nwt_uid == old.nwt_uid;
            has_cached_card = same_device && old.native_profile && !peer.native_profile;
            if has_cached_card {
                saved.native_info = old.native_info;
                saved.native_info.status = None;
                // An explicit empty department also wins over older IPMsg data.
                saved.group.clone_from(&old.group);
            }
            legacy_thread = old.addr == peer.addr
                && !old.nwt_thread
                && (same_device || old.nwt_uid.is_none() || peer.nwt_uid.is_none())
                && (!old.user.is_empty() || !old.host.is_empty())
                && (same_login || (same_device && peer.discovery_only));
            saved.nwt_thread = same_device
                && old.addr == peer.addr
                && old.nwt_thread
                && (peer.discovery_only
                    || same_login
                    || (old.user.is_empty() && old.host.is_empty()));
            let legacy_hint = old.nwt_uid.is_none() && (old.user.is_empty() || same_login);
            if peer.discovery_only
                && old.addr == peer.addr
                && (same_device || peer.nwt_uid.is_none())
            {
                // Keep the previously known conversation key, never its capabilities.
                saved.user.clone_from(&old.user);
                saved.host.clone_from(&old.host);
            }
            if same_device
                || legacy_hint
                || same_login
                || (peer.discovery_only && peer.nwt_uid.is_none())
            {
                if !peer.native_profile
                    && (peer.discovery_only || (same_device && old.native_profile))
                {
                    saved.nick = old.nick;
                }
                // An explicit native department change (including removal) wins over cache.
                if !peer.native_profile
                    && known_group(&old.group)
                    && (!known_group(&saved.group) || (same_device && old.native_profile))
                {
                    saved.group = old.group;
                }
            }
        }
        // New Classic cards use the same address + UID key regardless of
        // which protocol announced first. Keep existing IPMsg conversations.
        if saved.nwt_uid.is_some()
            && !legacy_thread
            && (!saved.discovery_only || saved.native_chat || saved.native_file_port.is_some())
        {
            saved.nwt_thread = true;
        }
        let mut cached = saved.clone();
        cached.native_profile |= has_cached_card;
        cached.native_info.status = None;
        cached.native_chat = false;
        cached.native_file_port = None;
        cached.native_info.folder_port = None;
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let json = serde_json::to_string(&cached)?;
        sqlx::query(
            "INSERT INTO nwt_contacts(addr,peer_json,last_seen) SELECT ?1,?2,?4
             WHERE EXISTS(SELECT 1 FROM nwt_contacts WHERE addr=?1) OR (SELECT count(*) FROM nwt_contacts)<?3
             ON CONFLICT(addr) DO UPDATE SET last_seen=excluded.last_seen,
                 peer_json=CASE WHEN peer_json IS excluded.peer_json THEN peer_json ELSE excluded.peer_json END",
        )
        .bind(addr)
        .bind(json)
        .bind(MAX_DIRECTORY)
        .bind(at)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(saved)
    }

    pub async fn clear_nwt(&self) -> Result<u64> {
        Ok(sqlx::query("DELETE FROM nwt_contacts")
            .execute(&self.0)
            .await?
            .rows_affected())
    }
}

/// Seed once on upgrade or v1 restore. Clearing the directory stays effective
/// across restarts, even when older conversations are retained. Also run by
/// the baseline migration, so only use SQL valid for every schema version.
pub(super) async fn from_old_chats(db: &mut sqlx::SqliteConnection) -> Result<()> {
    let peers: Vec<String> = sqlx::query_scalar(
        "SELECT c.peer_json FROM conversations c
         JOIN messages m ON m.thread=c.thread
         WHERE json_extract(c.peer_json,'$.client')='内网通'
         GROUP BY c.thread ORDER BY MAX(m.id) DESC LIMIT ?",
    )
    .bind(MAX_DIRECTORY)
    .fetch_all(&mut *db)
    .await?;
    for raw in peers {
        let Ok(peer) = stored(&raw) else {
            continue;
        };
        if peer.changed || peer.addr.ip().is_loopback() {
            continue;
        }
        sqlx::query("INSERT OR IGNORE INTO nwt_contacts(addr,peer_json) VALUES (?,?)")
            .bind(peer.addr.to_string())
            .bind(raw)
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{History, MAX_DIRECTORY, Peer, Result, stored};

    #[tokio::test]
    async fn plain_ipmsg_login_cannot_replace_a_displaced_native_card() {
        let dir = tempfile::tempdir().unwrap();
        let db = History::open(&dir.path().join("cards.db")).await.unwrap();
        let mut old = Peer::nwt_device("192.0.2.8:2425".parse().unwrap());
        old.nwt_uid = Some("b".repeat(32));
        old.user = "desk".into();
        old.host = "one".into();
        old.discovery_only = false;
        old.native_chat = true;
        old.native_profile = true;
        old.nick = "甲".into();
        old.group = "总部/研发/一组".into();
        old.native_info.signature = "测试".into();
        db.remember_nwt(&old).await.unwrap();

        let mut legacy = Peer::nwt_device(old.addr);
        legacy.user.clone_from(&old.user);
        legacy.host.clone_from(&old.host);
        legacy.discovery_only = false;
        legacy.group = "未分组".into();
        let partial = db.remember_nwt(&legacy).await.unwrap();
        assert_eq!(partial.group, old.group);
        assert!(!partial.native_chat && !partial.native_profile);
        legacy.host = "two".into();
        legacy.nick = "乙".into();
        let replacement = db.remember_nwt(&legacy).await.unwrap();
        assert_eq!(replacement, legacy);
        assert_eq!(db.nwt_contacts().await.unwrap().len(), 2);

        let mut moved = Peer::nwt_device("198.51.100.4:2425".parse().unwrap());
        moved.nwt_uid = old.nwt_uid;
        let seen = db.remember_nwt(&moved).await.unwrap();
        assert_eq!(seen.group, old.group);
        assert_eq!(seen.nick, old.nick);
        assert_eq!(seen.native_info.signature, "测试");
        assert!(!seen.native_profile && !seen.native_chat);
        let directory = db.nwt_contacts().await.unwrap();
        assert_eq!(directory.len(), 2);
        assert!(directory.iter().any(|c| c.peer == legacy));
        assert!(
            directory
                .iter()
                .any(|c| c.peer.addr == moved.addr && c.peer.native_profile)
        );
        db.close().await;
    }

    #[tokio::test]
    async fn one_device_seeded_at_two_addresses_can_be_displaced_from_both() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let db = History::open(&dir.path().join("seeded.db")).await?;
        let mut old = Peer::nwt_device("192.0.2.8:2425".parse().unwrap());
        old.nwt_uid = Some("b".repeat(32));
        // What `from_old_chats` inserts for chats with one device at two IPs.
        for addr in ["192.0.2.8:2425", "192.0.2.9:2425"] {
            old.addr = addr.parse().unwrap();
            sqlx::query("INSERT INTO nwt_contacts(addr,peer_json) VALUES(?,?)")
                .bind(addr)
                .bind(serde_json::to_string(&old)?)
                .execute(&db.0)
                .await?;
        }
        for (addr, uid) in [("192.0.2.8:2425", 'c'), ("192.0.2.9:2425", 'd')] {
            let mut other = Peer::nwt_device(addr.parse().unwrap());
            other.nwt_uid = Some(uid.to_string().repeat(32));
            db.remember_nwt(&other).await?;
        }
        let offline: Vec<String> = sqlx::query_scalar(
            "SELECT json_extract(peer_json,'$.addr') FROM nwt_contacts WHERE addr LIKE 'offline:%'",
        )
        .fetch_all(&db.0)
        .await?;
        assert_eq!(offline, ["192.0.2.9:2425"]);
        db.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn full_directory_updates_existing_devices_without_caching_new_addresses() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let db = History::open(&dir.path().join("large.db")).await?;
        let mut peer = Peer::nwt_device("192.0.2.8:2425".parse().unwrap());
        sqlx::query(
            "WITH RECURSIVE slots(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM slots WHERE i<?),
            peers(addr) AS (SELECT printf('10.0.%d.%d:2425',i/250,i%250+1) FROM slots)
            INSERT INTO nwt_contacts(addr,peer_json) SELECT addr,json_set(?,'$.addr',addr) FROM peers",
        )
        .bind(MAX_DIRECTORY - 1)
        .bind(serde_json::to_string(&peer)?)
        .execute(&db.0)
        .await?;
        db.remember_nwt(&peer).await?;
        let extra = Peer::nwt_device("192.0.2.9:2425".parse().unwrap());
        assert_eq!(db.remember_nwt(&extra).await?, extra);
        peer.native_profile = true;
        peer.group = "研发".into();
        db.remember_nwt(&peer).await?;
        let cached: Vec<String> =
            sqlx::query_scalar("SELECT peer_json FROM nwt_contacts WHERE addr IN (?,?)")
                .bind(peer.addr.to_string())
                .bind(extra.addr.to_string())
                .fetch_all(&db.0)
                .await?;
        assert_eq!(cached.len(), 1);
        assert_eq!(stored(&cached[0])?, peer);
        assert_eq!(db.clear_nwt().await?, MAX_DIRECTORY as u64);
        db.close().await;
        Ok(())
    }
}
