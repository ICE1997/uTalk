//! The address book is separate from chat history, profiles and trust.
//! A cached address can supply a display hint, never permission to send.
use super::*;
use serde::Deserialize;
use std::net::{Ipv4Addr, SocketAddrV4};
use utalk_core::{Client, PORT};

#[derive(Serialize)]
pub struct DirectoryEntry {
    pub key: String,
    pub peer: Peer,
}
#[derive(Deserialize)]
pub struct AddressCard {
    pub ip: Ipv4Addr,
    pub name: String,
    pub department: String,
}
fn known_group(group: &str) -> bool {
    !matches!(group.trim(), "" | "内网通联系人" | "内网通" | "未分组")
}

fn stored(raw: &str) -> Result<Peer> {
    let p: Peer = serde_json::from_str(raw)?;
    if p.client != Client::Nwt || p.fingerprint.is_some() || p.node.is_some() {
        return Err(Error::InvalidCard);
    }
    Ok(p)
}
impl History {
    pub async fn nwt_contacts(&self) -> Result<Vec<DirectoryEntry>> {
        let rows: Vec<String> =
            sqlx::query_scalar("SELECT peer_json FROM nwt_contacts ORDER BY rowid DESC")
                .fetch_all(&self.0)
                .await?;
        rows.iter()
            .map(|s| {
                let mut peer = stored(s)?;
                // An address book row is not an active session. Older versions
                // persisted the sender's ephemeral file port as part of the peer.
                peer.native_chat = false;
                peer.native_file_port = None;
                peer.native_info.status = None;
                Ok(DirectoryEntry {
                    key: journal::peer_key(&peer)?,
                    peer,
                })
            })
            .collect()
    }

    pub(crate) async fn remember_nwt(&self, peer: &Peer) -> Result<Peer> {
        if peer.client != Client::Nwt
            || peer.changed
            || peer.node.is_some()
            || peer.fingerprint.is_some()
        {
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
        if let Some(uid) = &peer.nwt_uid {
            // The address column is a cache slot, never an authenticated identity.
            // Move a displaced device aside so it remains visible while offline.
            if let Some(old_uid) = previous.as_ref().and_then(|p| p.nwt_uid.as_ref())
                && old_uid != uid
            {
                sqlx::query("UPDATE nwt_contacts SET addr=? WHERE addr=?")
                    .bind(format!("offline:{old_uid}"))
                    .bind(&addr)
                    .execute(&mut *tx)
                    .await?;
                previous = None;
            }
            let moved: Option<String> = sqlx::query_scalar(
                "DELETE FROM nwt_contacts WHERE addr<>? AND json_extract(peer_json,'$.nwt_uid')=? RETURNING peer_json",
            ).bind(&addr).bind(uid).fetch_optional(&mut *tx).await?;
            if let Some(moved) = moved {
                previous = Some(stored(&moved)?);
            }
        }
        let mut saved = peer.clone();
        let mut has_cached_card = false;
        if let Some(old) = previous {
            let same_device = peer.nwt_uid.is_some() && peer.nwt_uid == old.nwt_uid;
            has_cached_card = same_device && old.native_profile && !peer.native_profile;
            if has_cached_card {
                saved.native_info = old.native_info;
                saved.native_info.status = None;
                // An explicit empty department also wins over older IPMsg data.
                saved.group.clone_from(&old.group);
            }
            let same_login =
                old.addr == peer.addr && old.user == peer.user && old.host == peer.host;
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
                if saved.nwt_uid.is_none() && same_login {
                    saved.nwt_uid.clone_from(&old.nwt_uid);
                }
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
        // An existing IPMsg conversation keeps its original login-based key.
        // A native-first conversation keeps its key if IPMsg becomes available later.
        if (saved.native_chat || saved.native_file_port.is_some())
            && saved.discovery_only
            && saved.user.is_empty()
            && saved.host.is_empty()
        {
            saved.nwt_thread = true;
        }
        let mut cached = saved.clone();
        cached.native_profile |= has_cached_card;
        cached.native_info.status = None;
        cached.native_chat = false;
        cached.native_file_port = None;
        let json = serde_json::to_string(&cached)?;
        if raw.as_ref() != Some(&json) {
            sqlx::query("INSERT INTO nwt_contacts(addr,peer_json) SELECT ?1,?2 WHERE EXISTS(SELECT 1 FROM nwt_contacts WHERE addr=?1) OR (SELECT count(*) FROM nwt_contacts)<4096 ON CONFLICT(addr) DO UPDATE SET peer_json=excluded.peer_json")
                .bind(addr).bind(json).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(saved)
    }

    pub async fn import_nwt(&self, cards: Vec<AddressCard>) -> Result<usize> {
        if cards.is_empty() || cards.len() > 2048 {
            return Err(Error::InvalidCard);
        }
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let mut addresses = std::collections::HashSet::new();
        let mut count = 0;
        for card in cards {
            let ip = card.ip;
            let name = card.name.trim();
            let department = card.department.trim();
            if !addresses.insert(ip)
                || ip.is_loopback()
                || ip.octets()[0] == 0
                || ip.octets()[0] >= 224
                || name.is_empty()
                || name.chars().count() > 64
                || name.chars().any(char::is_control)
                || (!department.is_empty()
                    && (department.split('/').count() > 3
                        || department.chars().any(char::is_control)
                        || department
                            .split('/')
                            .any(|s| s.trim().is_empty() || s.chars().count() > 32)))
            {
                return Err(Error::InvalidCard);
            }
            let addr = SocketAddrV4::new(ip, PORT);
            let raw: Option<String> =
                sqlx::query_scalar("SELECT peer_json FROM nwt_contacts WHERE addr=?")
                    .bind(addr.to_string())
                    .fetch_optional(&mut *tx)
                    .await?;
            let mut peer = if let Some(raw) = raw.as_deref() {
                stored(raw)?
            } else {
                Peer::nwt_device(addr)
            };
            if peer.discovery_only && !peer.native_profile {
                peer.nick = name.into()
            }
            if !department.is_empty()
                && !peer.native_profile
                && (peer.discovery_only || !known_group(&peer.group))
            {
                peer.group = department
                    .split('/')
                    .map(str::trim)
                    .collect::<Vec<_>>()
                    .join("/");
            }
            let json = serde_json::to_string(&peer)?;
            if raw.as_ref() != Some(&json) {
                sqlx::query("INSERT INTO nwt_contacts VALUES(?,?) ON CONFLICT(addr) DO UPDATE SET peer_json=excluded.peer_json")
                    .bind(addr.to_string()).bind(json).execute(&mut *tx).await?;
                count += 1;
            }
        }
        let total: i64 = sqlx::query_scalar("SELECT count(*) FROM nwt_contacts")
            .fetch_one(&mut *tx)
            .await?;
        if total > 4096 {
            return Err(Error::InvalidCard);
        }
        tx.commit().await?;
        Ok(count)
    }

    pub async fn clear_nwt(&self) -> Result<u64> {
        Ok(sqlx::query("DELETE FROM nwt_contacts")
            .execute(&self.0)
            .await?
            .rows_affected())
    }
}

/// Seed once on upgrade or v1 restore. Clearing the directory stays effective
/// across restarts, even when older conversations are retained.
pub(super) async fn from_old_chats(db: &mut sqlx::SqliteConnection) -> Result<()> {
    let peers: Vec<String> = sqlx::query_scalar(
        "SELECT c.peer_json FROM conversations c
         JOIN messages m ON m.thread=c.thread
         WHERE json_extract(c.peer_json,'$.client')='内网通'
         GROUP BY c.thread ORDER BY MAX(m.id) DESC LIMIT 4096",
    )
    .fetch_all(&mut *db)
    .await?;
    for raw in peers {
        let Ok(peer) = stored(&raw) else { continue };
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
