//! Classic device IDs are self-reported and 内网通 follows them without
//! confirmation, so a manual check adds nothing. Merge automatically unless the
//! user would need to choose something: a different name or conflicting labels.
use super::super::{History, Profile, Result, directory, journal};
use std::net::SocketAddrV4;
use utalk_domain::Peer;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Merge,
    /// Unfinished work at the old address. Retry once it settles.
    Wait,
    /// Leave it to the manual banner.
    Manual,
}

/// A stored thread of the same device at another address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    pub old: SocketAddrV4,
    pub from: String,
    /// The newest message ID, the expected state for `merge_native`.
    pub last: Option<i64>,
    pub renamed: bool,
    pub labels_conflict: bool,
    pub busy: bool,
}

impl Move {
    /// `ready`: the engine confirmed the new peer is the only live owner of
    /// the device ID, so the old address is offline.
    pub fn verdict(&self, ready: bool) -> Verdict {
        if !ready || self.renamed || self.labels_conflict {
            Verdict::Manual
        } else if self.busy {
            Verdict::Wait
        } else {
            Verdict::Merge
        }
    }
}

fn valid_uid(uid: &str) -> bool {
    uid.len() == 32 && uid.bytes().all(|c| c.is_ascii_hexdigit())
}

/// A finished native handshake of a plain Classic device. Secure uTalk peers
/// and replaced identities never qualify.
pub fn movable(peer: &Peer) -> bool {
    directory::trackable(peer)
        && peer.native_chat
        && peer.native_profile
        && peer.nwt_uid.as_deref().is_some_and(valid_uid)
        && journal::peer_key(peer)
            .is_ok_and(|k| k == format!("nwt:{}:{}", peer.addr, peer.nwt_uid.as_deref().unwrap()))
}

fn labels_conflict(a: Option<&Profile>, b: Option<&Profile>) -> bool {
    let (Some(a), Some(b)) = (a, b) else {
        return false;
    };
    [(&a.alias, &b.alias), (&a.category, &b.category)]
        .iter()
        .any(|(x, y)| !x.is_empty() && !y.is_empty() && x != y)
}

impl History {
    async fn profile_of(&self, key: &str) -> Result<Option<Profile>> {
        let raw: Option<String> =
            sqlx::query_scalar("SELECT data FROM contact_profiles WHERE thread=?")
                .bind(key)
                .fetch_optional(&self.0)
                .await?;
        Ok(raw.map(|s| serde_json::from_str(&s)).transpose()?)
    }

    /// Stored threads (history or a profile) of `current`'s device at other
    /// addresses, oldest key first. Empty unless `current` is [`movable`].
    pub async fn native_moves(&self, current: &Peer) -> Result<Vec<Move>> {
        if !movable(current) {
            return Ok(vec![]);
        }
        let uid = current.nwt_uid.as_deref().unwrap();
        let to = format!("nwt:{}:{uid}", current.addr);
        let suffix = format!(":{uid}");
        let keys: Vec<String> = sqlx::query_scalar(
            "SELECT thread FROM conversations WHERE thread GLOB 'nwt:*' AND substr(thread,-33)=?1
             UNION SELECT thread FROM contact_profiles WHERE thread GLOB 'nwt:*' AND substr(thread,-33)=?1
             ORDER BY 1",
        )
        .bind(&suffix)
        .fetch_all(&self.0)
        .await?;
        let target = self.profile_of(&to).await?;
        let mut moves = vec![];
        for from in keys {
            if from == to {
                continue;
            }
            let Some(old) = from
                .strip_prefix("nwt:")
                .and_then(|s| s.strip_suffix(&suffix))
                .and_then(|a| a.parse::<SocketAddrV4>().ok())
            else {
                continue;
            };
            let profile = self.profile_of(&from).await?;
            let stored: Option<String> =
                sqlx::query_scalar("SELECT peer_json FROM conversations WHERE thread=?")
                    .bind(&from)
                    .fetch_optional(&self.0)
                    .await?;
            let stored: Option<Peer> = stored.and_then(|s| serde_json::from_str(&s).ok());
            let name = stored
                .as_ref()
                .or(profile.as_ref().map(|p| &p.peer))
                .map(|p| p.nick.trim().to_owned());
            let (last, busy): (Option<i64>, bool) = sqlx::query_as(
                "SELECT (SELECT max(id) FROM messages WHERE thread=?1),
                   EXISTS(SELECT 1 FROM message_details WHERE thread=?1 AND
                     (status='pending' OR stage IN ('queued','waiting','transferring')))
                   OR EXISTS(SELECT 1 FROM outbox WHERE thread=?1 AND state='sending')",
            )
            .bind(&from)
            .fetch_one(&self.0)
            .await?;
            moves.push(Move {
                old,
                renamed: name.as_deref() != Some(current.nick.trim()),
                labels_conflict: labels_conflict(profile.as_ref(), target.as_ref()),
                from,
                last,
                busy,
            });
        }
        Ok(moves)
    }
}
