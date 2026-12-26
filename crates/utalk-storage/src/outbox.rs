use super::*;
use sqlx::Row;

#[derive(Debug, Serialize)]
pub struct Queued {
    pub id: i64,
    pub body: String,
    pub state: String,
    pub expires: Option<i64>,
}

fn identity(p: &Peer) -> Option<String> {
    if p.changed {
        return None;
    }
    if let Some(fp) = p.fingerprint.as_deref().filter(|s| !s.is_empty()) {
        return Some(format!("secure:{fp}"));
    }
    let uid = p.nwt_uid.as_deref()?;
    if p.client != utalk_core::Client::Nwt
        || uid.len() != 32
        || !uid.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return None;
    }
    Some(format!("classic:{}:{uid}", p.addr))
}
#[derive(Default, Clone, Copy, serde::Deserialize)]
#[serde(default)]
pub struct Schedule {
    pub id: Option<i64>,
    pub ttl: Option<i64>,
    pub manual: bool,
}
impl History {
    pub async fn enqueue_text(&self, key: &str, p: &Peer, text: &str) -> Result<()> {
        self.schedule_text(key, p, text, Schedule::default()).await
    }
    pub async fn schedule_text(
        &self,
        key: &str,
        p: &Peer,
        text: &str,
        opts: Schedule,
    ) -> Result<()> {
        if !matches!(opts.ttl, None | Some(0 | 3600 | 86400 | 604800))
            || key.starts_with("room:")
            || key == "local:echo"
            || key.len() > 512
            || text.trim().is_empty()
            || text.chars().count() > 4096
            || text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
        {
            return Err(Error::InvalidPending);
        }
        let target = identity(p).ok_or(Error::InvalidPending)?;
        if journal::peer_key(p)? != key {
            return Err(Error::InvalidPending);
        }
        let state = if opts.manual { "manual" } else { "waiting" };
        let result = if let Some(id) = opts.id {
            // Missing TTL keeps the existing deadline, including when editing near expiry.
            sqlx::query(
                "UPDATE outbox SET body=?1,state=?2,expires=CASE WHEN ?3 IS NULL THEN expires
                    WHEN ?3>0 THEN unixepoch()+?3 ELSE NULL END
                WHERE id=?4 AND thread=?5 AND identity=?6 AND state IN ('waiting','manual')
                AND (expires IS NULL OR expires>unixepoch())",
            )
            .bind(text)
            .bind(state)
            .bind(opts.ttl)
            .bind(id)
            .bind(key)
            .bind(target)
            .execute(&self.0)
            .await?
        } else {
            sqlx::query(
                "INSERT INTO outbox(thread,identity,body,state,expires)
                SELECT ?1,?2,?3,?4,CASE WHEN ?5>0 THEN unixepoch()+?5 END
                WHERE (SELECT count(*) FROM outbox WHERE thread=?1)<32",
            )
            .bind(key)
            .bind(target)
            .bind(text)
            .bind(state)
            .bind(opts.ttl)
            .execute(&self.0)
            .await?
        };
        if result.rows_affected() != 1 {
            return Err(Error::InvalidPending);
        }
        Ok(())
    }
    pub async fn queued_texts(&self, key: &str) -> Result<Vec<Queued>> {
        sqlx::query("UPDATE outbox SET state='expired' WHERE thread=? AND state IN ('waiting','manual') AND expires<=unixepoch()").bind(key).execute(&self.0).await?;
        let rows =
            sqlx::query("SELECT id,body,state,expires FROM outbox WHERE thread=? ORDER BY id")
                .bind(key)
                .fetch_all(&self.0)
                .await?;
        rows.into_iter()
            .map(|r| {
                Ok(Queued {
                    id: r.try_get("id")?,
                    body: r.try_get("body")?,
                    state: r.try_get("state")?,
                    expires: r.try_get("expires")?,
                })
            })
            .collect()
    }
    pub async fn cancel_text(&self, key: &str, id: i64) -> Result<()> {
        if sqlx::query("DELETE FROM outbox WHERE thread=? AND id=? AND state!='sending'")
            .bind(key)
            .bind(id)
            .execute(&self.0)
            .await?
            .rows_affected()
            == 0
        {
            return Err(Error::Missing);
        }
        Ok(())
    }
    pub async fn claim_text(&self, key: &str, p: &Peer) -> Result<Option<(i64, String)>> {
        self.claim_scheduled(key, p, None).await
    }
    pub async fn cancel_pending_texts(&self, key: &str, ids: &[i64]) -> Result<u64> {
        if ids.is_empty() || ids.len() > 32 {
            return Err(Error::InvalidPending);
        }
        Ok(sqlx::query("DELETE FROM outbox WHERE thread=? AND state IN ('waiting','manual') AND id IN (SELECT value FROM json_each(?))")
            .bind(key).bind(serde_json::to_string(ids)?).execute(&self.0).await?.rows_affected())
    }
    pub async fn claim_scheduled(
        &self,
        key: &str,
        p: &Peer,
        selected: Option<i64>,
    ) -> Result<Option<(i64, String)>> {
        let Some(target) = identity(p) else {
            return Ok(None);
        };
        if p.fingerprint.is_none() != p.native_chat || journal::peer_key(p)? != key {
            return Ok(None);
        }
        Ok(sqlx::query_as("UPDATE outbox SET state='sending' WHERE id=(
            SELECT id FROM outbox WHERE thread=?1 AND identity=?2 AND (expires IS NULL OR expires>unixepoch())
            AND ((?3 IS NULL AND state='waiting') OR (id=?3 AND state IN ('waiting','manual','failed')))
            ORDER BY id LIMIT 1) RETURNING id,body")
            .bind(key).bind(target).bind(selected).fetch_optional(&self.0).await?)
    }
    pub async fn finish_queued(&self, id: i64, accepted: bool) -> Result<()> {
        sqlx::query(if accepted {
            "DELETE FROM outbox WHERE id=? AND state='sending'"
        } else {
            "UPDATE outbox SET state='failed' WHERE id=? AND state='sending'"
        })
        .bind(id)
        .execute(&self.0)
        .await?;
        Ok(())
    }
}
