//! Resolve the known contacts of a grant without loading message bodies or paths.
use super::{History, Result};
use std::collections::HashMap;
use utalk_domain::Peer;

fn decode_peers(rows: Vec<(String, String)>) -> Result<HashMap<String, Peer>> {
    rows.into_iter()
        .map(|(key, raw)| Ok((key, serde_json::from_str(&raw)?)))
        .collect()
}

impl History {
    /// A local reference lookup candidate only. The caller must check the
    /// client's scope and message visibility before returning a location.
    pub async fn mcp_message_thread(&self, id: i64) -> Result<Option<String>> {
        Ok(sqlx::query_scalar("SELECT thread FROM messages WHERE id=?")
            .bind(id)
            .fetch_optional(&self.0)
            .await?)
    }

    /// Read the current single-chat directory for an explicit all-conversations
    /// grant. An empty selection passed to mcp_peers still grants nothing.
    pub async fn mcp_all_peers(&self) -> Result<HashMap<String, Peer>> {
        let rows = sqlx::query_as::<_, (String, String)>(
            "SELECT thread,peer_json FROM conversations WHERE thread NOT LIKE 'room:%'
             UNION ALL
             SELECT p.thread,json_extract(p.data,'$.peer') FROM contact_profiles p
             WHERE p.thread NOT LIKE 'room:%'
               AND NOT EXISTS (SELECT 1 FROM conversations c WHERE c.thread=p.thread)",
        )
        .fetch_all(&self.0)
        .await?;
        let mut peers = decode_peers(rows)?;
        // Keep the directory's key derivation and removal of stale capabilities.
        for c in self.nwt_contacts().await? {
            peers.entry(c.key).or_insert(c.peer);
        }
        Ok(peers)
    }

    pub async fn mcp_peers(&self, keys: &[String]) -> Result<HashMap<String, Peer>> {
        let requested = serde_json::to_string(keys)?;
        let rows = sqlx::query_as::<_, (String, String)>(
            "SELECT k.value,coalesce(c.peer_json,json_extract(p.data,'$.peer'))
             FROM json_each(?) k
             LEFT JOIN conversations c ON c.thread=k.value
             LEFT JOIN contact_profiles p ON p.thread=k.value
             WHERE (p.thread IS NOT NULL OR c.thread IS NOT NULL)
               AND k.value NOT LIKE 'room:%'",
        )
        .bind(&requested)
        .fetch_all(&self.0)
        .await?;
        let mut peers = decode_peers(rows)?;
        // A remembered Classic address may have no corresponding conversation.
        if keys
            .iter()
            .any(|k| !k.starts_with("room:") && !peers.contains_key(k))
        {
            let requested: std::collections::HashSet<_> = keys.iter().collect();
            for c in self.nwt_contacts().await? {
                if requested.contains(&c.key) {
                    peers.entry(c.key).or_insert(c.peer);
                }
            }
        }
        Ok(peers)
    }
}

#[cfg(test)]
mod tests {
    use crate::{History, Profile, Result, journal::peer_key};
    use utalk_domain::Peer;

    #[tokio::test]
    async fn reference_lookup_returns_only_the_matching_thread() -> Result<()> {
        let tmp = tempfile::tempdir().unwrap();
        let db = History::open(&tmp.path().join("refs.db")).await?;
        let p = Peer::nwt_device("192.0.2.1:2425".parse().unwrap());
        let key = peer_key(&p)?;
        let direct = db.append(&key, &p, 1, "text".into(), false, None).await?;
        let room = db
            .append("room:test", &p, 2, "room".into(), false, None)
            .await?;
        assert_eq!(db.mcp_message_thread(direct.id).await?, Some(key));
        assert_eq!(
            db.mcp_message_thread(room.id).await?.as_deref(),
            Some("room:test")
        );
        assert!(db.mcp_message_thread(room.id + 1).await?.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn all_peers_use_the_same_keys_and_precedence_as_selected_contacts() -> Result<()> {
        let tmp = tempfile::tempdir().unwrap();
        let db = History::open(&tmp.path().join("contacts.db")).await?;
        assert!(db.mcp_all_peers().await?.is_empty());

        let mut p = Peer::nwt_device("192.0.2.1:2425".parse().unwrap());
        p.nwt_uid = Some("a".repeat(32));
        p.native_chat = true;
        p.nick = "cache".into();
        let key = peer_key(&p)?;
        db.remember_nwt(&p).await?;
        let card = db.mcp_all_peers().await?;
        assert!(!card[&key].native_chat);
        assert_eq!(card[&key].nick, "cache");
        p.nick = "profile".into();
        db.save_profile(Profile {
            key: key.clone(),
            peer: p.clone(),
            alias: "alias".into(),
            category: String::new(),
            favorite: false,
            pinned: false,
        })
        .await?;
        assert_eq!(db.mcp_all_peers().await?[&key].nick, "profile");
        p.nick = "conversation".into();
        db.append(&key, &p, 1, "text".into(), false, None).await?;
        db.append("room:test", &p, 2, "room".into(), false, None)
            .await?;
        for i in 2..=150 {
            let mut device = Peer::nwt_device(format!("192.0.2.{i}:2425").parse().unwrap());
            device.nick = format!("contact {i}");
            db.remember_nwt(&device).await?;
        }
        let all = db.mcp_all_peers().await?;
        assert_eq!(all.len(), 150);
        assert!(!all.contains_key("room:test"));
        assert_eq!(all[&key].nick, "conversation");
        let keys: Vec<_> = all.keys().cloned().collect();
        assert_eq!(all, db.mcp_peers(&keys).await?);
        assert!(db.mcp_peers(&[]).await?.is_empty());
        Ok(())
    }
}
