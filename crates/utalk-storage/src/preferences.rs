use super::{
    Error, History, Result,
    journal::{ECHO_KEY, peer_key},
};
use serde::{Deserialize, Serialize};
use utalk_core::{TransferLimits, network::Preferences};
use utalk_domain::Peer;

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

    pub async fn own_card(&self) -> Result<(u8, String, Option<Vec<u8>>)> {
        Ok(
            sqlx::query_as("SELECT status,signature,png FROM own_card WHERE singleton=1")
                .fetch_optional(&self.0)
                .await?
                .unwrap_or_default(),
        )
    }

    pub async fn store_card(&self, status: u8, signature: &str, png: Option<&[u8]>) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO own_card VALUES(1,?,?,?)")
            .bind(status)
            .bind(signature)
            .bind(png)
            .execute(&self.0)
            .await?;
        Ok(())
    }

    pub async fn set_image_rule(&self, key: &str, scope: &str, mib: u8) -> Result<()> {
        if mib == 0 {
            sqlx::query("DELETE FROM image_rules WHERE thread=?")
                .bind(key)
                .execute(&self.0)
                .await?;
        } else {
            sqlx::query("INSERT OR REPLACE INTO image_rules(thread,scope,mib) VALUES(?,?,?)")
                .bind(key)
                .bind(scope)
                .bind(mib)
                .execute(&self.0)
                .await?;
        }
        Ok(())
    }

    pub async fn image_rule(&self, key: &str) -> Result<Option<(String, u8)>> {
        Ok(
            sqlx::query_as("SELECT scope,mib FROM image_rules WHERE thread=?")
                .bind(key)
                .fetch_optional(&self.0)
                .await?,
        )
    }

    pub async fn transfer_limits(&self) -> Result<TransferLimits> {
        let value: Option<String> =
            sqlx::query_scalar("SELECT data FROM transfer_limits WHERE id=1")
                .fetch_optional(&self.0)
                .await?;
        Ok(value
            .map(|json| serde_json::from_str(&json))
            .transpose()?
            .unwrap_or_default())
    }

    pub async fn store_transfer_limits(&self, limits: TransferLimits) -> Result<()> {
        limits.validate().map_err(|_| Error::InvalidLimits)?;
        sqlx::query("INSERT INTO transfer_limits(id,data) VALUES(1,?) ON CONFLICT(id) DO UPDATE SET data=excluded.data")
            .bind(serde_json::to_string(&limits)?).execute(&self.0).await?;
        Ok(())
    }

    pub async fn download_dir(&self) -> Result<Option<String>> {
        Ok(
            sqlx::query_scalar("SELECT directory FROM downloads WHERE id=1")
                .fetch_optional(&self.0)
                .await?,
        )
    }

    pub async fn set_download_dir(&self, dir: Option<&str>) -> Result<()> {
        if let Some(path) = dir {
            sqlx::query("INSERT INTO downloads(id,directory) VALUES(1,?) ON CONFLICT(id) DO UPDATE SET directory=excluded.directory")
                .bind(path).execute(&self.0).await?;
        } else {
            sqlx::query("DELETE FROM downloads WHERE id=1")
                .execute(&self.0)
                .await?;
        }
        Ok(())
    }
}
