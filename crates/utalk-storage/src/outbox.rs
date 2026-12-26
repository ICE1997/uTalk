use super::*;
use sqlx::Row;

#[derive(Debug, Serialize)]
pub struct Queued {
    pub id: i64,
    pub body: String,
    pub state: String,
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
impl History {
    pub async fn enqueue_text(&self, key: &str, p: &Peer, text: &str) -> Result<()> {
        if key.starts_with("room:")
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
        let result=sqlx::query("INSERT INTO outbox(thread,identity,body) SELECT ?,?,? WHERE (SELECT count(*) FROM outbox WHERE thread=?)<32")
      .bind(key).bind(target).bind(text).bind(key).execute(&self.0).await?;
        if result.rows_affected() != 1 {
            return Err(Error::InvalidPending);
        }
        Ok(())
    }
    pub async fn queued_texts(&self, key: &str) -> Result<Vec<Queued>> {
        let rows = sqlx::query("SELECT id,body,state FROM outbox WHERE thread=? ORDER BY id")
            .bind(key)
            .fetch_all(&self.0)
            .await?;
        rows.into_iter()
            .map(|r| {
                Ok(Queued {
                    id: r.try_get("id")?,
                    body: r.try_get("body")?,
                    state: r.try_get("state")?,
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
        let Some(target) = identity(p) else {
            return Ok(None);
        };
        if p.fingerprint.is_none() != p.native_chat || journal::peer_key(p)? != key {
            return Ok(None);
        }
        Ok(sqlx::query_as("UPDATE outbox SET state='sending' WHERE id=(SELECT id FROM outbox WHERE thread=? AND identity=? AND state='waiting' ORDER BY id LIMIT 1) RETURNING id,body").bind(key).bind(target).fetch_optional(&self.0).await?)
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
