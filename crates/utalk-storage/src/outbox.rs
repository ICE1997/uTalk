use super::*;
use sqlx::Row;
use utalk_core::FileSnapshot;

#[derive(Debug, Serialize)]
pub struct FileInfo {
    pub size: u64,
    pub items: Option<usize>,
    pub attempts: i64,
}

#[derive(Debug, Serialize)]
pub struct Queued {
    pub id: i64,
    pub key: String,
    pub file: Option<FileInfo>,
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
        self.outbox_rows(Some(key)).await
    }

    pub async fn outbox_rows(&self, key: Option<&str>) -> Result<Vec<Queued>> {
        sqlx::query("UPDATE outbox SET state='expired' WHERE (?1 IS NULL OR thread=?1) AND state IN ('waiting','manual','failed') AND expires<=unixepoch()").bind(key).execute(&self.0).await?;
        let rows = sqlx::query(
            "SELECT o.id,thread,body,state,expires,attempts,
            json_extract(snapshot,'$.size') AS bytes,json_extract(snapshot,'$.items') AS items
            FROM outbox o LEFT JOIN outbox_files f ON o.id=f.id
            WHERE (?1 IS NULL OR thread=?1) ORDER BY o.id",
        )
        .bind(key)
        .fetch_all(&self.0)
        .await?;
        rows.into_iter()
            .map(|r| {
                let file = if let Some(attempts) = r.try_get::<Option<i64>, _>("attempts")? {
                    Some(FileInfo {
                        size: r.try_get::<i64, _>("bytes")? as u64,
                        items: r.try_get::<Option<i64>, _>("items")?.map(|n| n as usize),
                        attempts,
                    })
                } else {
                    None
                };
                Ok(Queued {
                    id: r.try_get("id")?,
                    key: r.try_get("thread")?,
                    file,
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
    /// A separate identity namespace also keeps older clients from submitting a
    /// filename as a text message. Enqueue the complete selection or nothing.
    pub async fn schedule_files(
        &self,
        key: &str,
        p: &Peer,
        files: &[FileSnapshot],
        opts: Schedule,
    ) -> Result<()> {
        let target = file_identity(key, p)?;
        if files.is_empty()
            || files.len() > 32
            || opts.id.is_some()
            || !matches!(opts.ttl, None | Some(0 | 3600 | 86400 | 604800))
        {
            return Err(Error::InvalidPending);
        }
        let mut tx = self.0.begin().await?;
        for f in files {
            let name = f
                .path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or(Error::InvalidPending)?;
            if f.size == 0
                || !f.path.is_absolute()
                || f.items.is_some_and(|n| !(1..=10000).contains(&n))
            {
                return Err(Error::InvalidPending);
            }
            let id: i64 = sqlx::query_scalar(
                "INSERT INTO outbox(thread,identity,body,state,expires)
                SELECT ?1,?2,?3,?4,CASE WHEN ?5>0 THEN unixepoch()+?5 END
                WHERE (SELECT count(*) FROM outbox WHERE thread=?1)<32 RETURNING id",
            )
            .bind(key)
            .bind(&target)
            .bind(name)
            .bind(if opts.manual { "manual" } else { "waiting" })
            .bind(opts.ttl)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(Error::InvalidPending)?;
            sqlx::query("INSERT INTO outbox_files(id,snapshot,recover) VALUES(?,?,?)")
                .bind(id)
                .bind(serde_json::to_string(f)?)
                .bind(!opts.manual)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    // Do not claim during disk I/O. Expiry, cancellation and a concurrent submit
    // are rechecked in one write immediately before the network operation.
    pub async fn pending_files(
        &self,
        key: &str,
        p: &Peer,
        selected: Option<i64>,
    ) -> Result<Vec<(i64, FileSnapshot)>> {
        let target = file_identity(key, p)?;
        let rows=sqlx::query_as::<_,(i64,String)>("SELECT o.id,snapshot FROM outbox o JOIN outbox_files USING(id)
            WHERE thread=?1 AND identity=?2 AND (expires IS NULL OR expires>unixepoch())
            AND ((?3 IS NULL AND state='waiting') OR (o.id=?3 AND state IN ('waiting','manual','failed')))
            ORDER BY o.id")
            .bind(key).bind(target).bind(selected).fetch_all(&self.0).await?;
        rows.into_iter()
            .map(|(id, s)| Ok((id, serde_json::from_str(&s)?)))
            .collect()
    }

    pub async fn source_changed(&self, id: i64) -> Result<()> {
        sqlx::query("UPDATE outbox SET state='changed' WHERE id=? AND state IN ('waiting','manual','failed') AND id IN (SELECT id FROM outbox_files)")
            .bind(id).execute(&self.0).await?;
        Ok(())
    }

    pub async fn claim_attachment(
        &self,
        key: &str,
        p: &Peer,
        id: i64,
        uid: &str,
        manual: bool,
    ) -> Result<bool> {
        let target = file_identity(key, p)?;
        let mut tx = self.0.begin().await?;
        let changed=sqlx::query("UPDATE outbox SET state='sending' WHERE id=?1 AND thread=?2 AND identity=?3
            AND (expires IS NULL OR expires>unixepoch()) AND (state='waiting' OR (?4 AND state IN ('manual','failed')))
            AND EXISTS (SELECT 1 FROM outbox_files WHERE id=?1 AND transfer_uid IS NULL)")
            .bind(id).bind(key).bind(target).bind(manual).execute(&mut *tx).await?.rows_affected();
        if changed == 0 {
            return Ok(false);
        }
        sqlx::query("UPDATE outbox_files SET transfer_uid=?,attempts=attempts+1 WHERE id=?")
            .bind(uid)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(true)
    }

    pub async fn attachment_rejected(&self, uid: &str, uncertain: bool) -> Result<()> {
        let mut tx = self.0.begin().await?;
        sqlx::query("UPDATE outbox SET state=? WHERE state='sending' AND id=(SELECT id FROM outbox_files WHERE transfer_uid=?)")
            .bind(if uncertain{"unknown"}else{"failed"}).bind(uid).execute(&mut *tx).await?;
        sqlx::query("UPDATE outbox_files SET transfer_uid=NULL WHERE transfer_uid=?")
            .bind(uid)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

fn file_identity(key: &str, p: &Peer) -> Result<String> {
    if key.starts_with("room:")
        || key == "local:echo"
        || key.len() > 512
        || journal::peer_key(p)? != key
    {
        return Err(Error::InvalidPending);
    }
    Ok(format!(
        "file:{}",
        identity(p).ok_or(Error::InvalidPending)?
    ))
}

// Only a known session interruption re-arms an automatic offer. A refusal,
// explicit cancel, expired invitation, crash or missing receipt is never retried.
pub(super) async fn complete_attachment(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    item: &Transfer,
) -> Result<()> {
    let Some((id,recover,attempts))=sqlx::query_as::<_,(i64,bool,i64)>("SELECT f.id,recover,attempts FROM outbox_files f JOIN outbox USING(id) WHERE transfer_uid=? AND state='sending'")
        .bind(&item.uid).fetch_optional(&mut **tx).await? else{return Ok(())};
    if item.interrupted && item.stage == Stage::Cancelled && recover {
        sqlx::query("UPDATE outbox SET state=CASE WHEN expires<=unixepoch() THEN 'expired' WHEN ? >= 3 THEN 'failed' ELSE 'waiting' END WHERE id=?")
            .bind(attempts).bind(id).execute(&mut **tx).await?;
        sqlx::query("UPDATE outbox_files SET transfer_uid=NULL WHERE id=?")
            .bind(id)
            .execute(&mut **tx)
            .await?;
    } else {
        sqlx::query("DELETE FROM outbox WHERE id=?")
            .bind(id)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}
