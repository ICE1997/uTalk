//! Resolve the known contacts of a grant without loading message bodies or paths.
use super::*;
use std::collections::HashMap;

impl History {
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
        let mut peers = HashMap::new();
        for (key, raw) in rows {
            peers.insert(key, serde_json::from_str::<Peer>(&raw)?);
        }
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
