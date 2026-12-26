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
                let peer = stored(s)?;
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
        let mut saved = peer.clone();
        if let Some(previous) = raw.as_deref() {
            let old = stored(previous)?;
            if peer.discovery_only {
                // Keep the previous contact offline in storage. Its old name
                // is only a hint until the actual IPMsg introduction arrives.
                tx.commit().await?;
                return Ok(Peer {
                    discovery_only: true,
                    ..old
                });
            }
            if (old.user.is_empty() || (old.user == peer.user && old.host == peer.host))
                && !known_group(&saved.group)
                && known_group(&old.group)
            {
                saved.group = old.group;
            }
        }
        let json = serde_json::to_string(&saved)?;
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
            if peer.discovery_only {
                peer.nick = name.into()
            }
            if !department.is_empty() && (peer.discovery_only || !known_group(&peer.group)) {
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
