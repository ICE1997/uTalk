use super::{
    Error, History, Result,
    journal::{ECHO_KEY, peer_key},
};
use serde::{Deserialize, Serialize};
use utalk_core::{Peer, network::Preferences};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Profile {
    pub key: String,
    pub peer: Peer,
    pub alias: String,
    pub category: String,
    pub favorite: bool,
    pub pinned: bool,
}

impl History {
    pub async fn profiles(&self) -> Result<Vec<Profile>> {
        let rows = sqlx::query_scalar::<_, String>("SELECT data FROM contact_profiles")
            .fetch_all(&self.0)
            .await?;
        rows.into_iter()
            .map(|v| Ok(serde_json::from_str(&v)?))
            .collect()
    }

    pub async fn save_profile(&self, mut profile: Profile) -> Result<Option<Profile>> {
        if !(profile.key == ECHO_KEY && profile.peer.addr.ip().is_loopback())
            && peer_key(&profile.peer)? != profile.key
        {
            return Err(Error::NoPeer);
        }
        for value in [&mut profile.alias, &mut profile.category] {
            *value = value.trim().to_owned();
            if value.chars().count() > 32 || value.chars().any(char::is_control) {
                return Err(Error::InvalidProfile);
            }
        }
        if profile.alias.is_empty()
            && profile.category.is_empty()
            && !profile.favorite
            && !profile.pinned
        {
            sqlx::query("DELETE FROM contact_profiles WHERE thread=?")
                .bind(&profile.key)
                .execute(&self.0)
                .await?;
            return Ok(None);
        }
        sqlx::query(
            "INSERT INTO contact_profiles(thread,data) VALUES (?,?)
            ON CONFLICT(thread) DO UPDATE SET data=excluded.data",
        )
        .bind(&profile.key)
        .bind(serde_json::to_string(&profile)?)
        .execute(&self.0)
        .await?;
        Ok(Some(profile))
    }

    pub async fn network(&self) -> Result<Preferences> {
        let row =
            sqlx::query_scalar::<_, String>("SELECT data FROM network_preferences WHERE id=1")
                .fetch_optional(&self.0)
                .await?;
        Ok(row
            .map(|v| serde_json::from_str(&v))
            .transpose()?
            .unwrap_or_default())
    }
    pub async fn save_network(&self, prefs: &Preferences) -> Result<()> {
        sqlx::query(
            "INSERT INTO network_preferences(id,data) VALUES (1,?)
            ON CONFLICT(id) DO UPDATE SET data=excluded.data",
        )
        .bind(serde_json::to_string(prefs)?)
        .execute(&self.0)
        .await?;
        Ok(())
    }
}
