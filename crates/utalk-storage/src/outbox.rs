use super::*;
use sqlx::Row;
use utalk_core::FileSnapshot;
use utalk_domain::{Client, Stage};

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
    pub mcp: bool,
    pub file: Option<FileInfo>,
    pub body: String,
    pub state: String,
    pub expires: Option<i64>,
}

const EXPIRE: &str = "UPDATE outbox SET state='expired'
    WHERE state IN ('waiting','manual','failed') AND expires<=unixepoch()";
const QUEUED: &str = "SELECT o.id,thread,body,state,expires,attempts,identity GLOB 'mcp:*' AS mcp,
    json_extract(snapshot,'$.size') AS bytes,json_extract(snapshot,'$.items') AS items";

impl sqlx::FromRow<'_, SqliteRow> for Queued {
    fn from_row(r: &SqliteRow) -> std::result::Result<Self, sqlx::Error> {
        let file = if let Some(attempts) = r.try_get::<Option<i64>, _>("attempts")? {
            Some(FileInfo {
                size: r.try_get::<i64, _>("bytes")? as u64,
                items: r.try_get::<Option<i64>, _>("items")?.map(|n| n as usize),
                attempts,
            })
        } else {
            None
        };
        Ok(Self {
            id: r.try_get("id")?,
            key: r.try_get("thread")?,
            mcp: r.try_get("mcp")?,
            file,
            body: r.try_get("body")?,
            state: r.try_get("state")?,
            expires: r.try_get("expires")?,
        })
    }
}

fn identity(p: &Peer) -> Option<String> {
    if p.changed {
        return None;
    }
    if let Some(fp) = p.fingerprint.as_deref().filter(|s| !s.is_empty()) {
        return Some(format!("secure:{fp}"));
    }
    let uid = p.nwt_uid.as_deref()?;
    if p.client != Client::Nwt || uid.len() != 32 || !uid.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("classic:{}:{uid}", p.addr))
}

fn text_identity(key: &str, p: &Peer) -> Result<Option<String>> {
    if key == journal::ECHO_KEY {
        // The local echo service gets a new port on each connection.
        // The desktop additionally checks the installation's own bot key.
        if !p.addr.ip().is_loopback() || p.fingerprint.is_none() || p.native_chat {
            return Ok(None);
        }
    } else if key.starts_with("room:") || key.len() > 512 || journal::peer_key(p)? != key {
        return Ok(None);
    }
    Ok(identity(p))
}

fn text_target(key: &str, p: &Peer, text: &str) -> Result<String> {
    if text.trim().is_empty()
        || text.chars().count() > 4096
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
    {
        return Err(Error::InvalidPending);
    }
    text_identity(key, p)?.ok_or(Error::InvalidPending)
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
        if !matches!(opts.ttl, None | Some(0 | 3600 | 86400 | 604800)) {
            return Err(Error::InvalidPending);
        }
        let target = text_target(key, p, text)?;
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
    /// Keep the MCP namespace distinct even for older desktop versions, which
    /// cannot validate the client's send permission. Only the broker may claim it.
    pub async fn queue_mcp_text(
        &self,
        key: &str,
        p: &Peer,
        text: &str,
        send_id: &str,
        ttl: i64,
    ) -> Result<i64> {
        if send_id.len() != 32
            || !send_id
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            || !(1..=i64::from(i32::MAX)).contains(&ttl)
        {
            return Err(Error::InvalidPending);
        }
        let target = format!("mcp:{}", text_target(key, p, text)?);
        let mut tx = self.0.begin().await?;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO outbox(thread,identity,body,state,expires)
             SELECT ?1,?2,?3,'waiting',unixepoch()+?4
             WHERE (SELECT count(*) FROM outbox WHERE thread=?1)<32
               AND NOT EXISTS(SELECT 1 FROM outbox_mcp WHERE send_id=?5)
             RETURNING id",
        )
        .bind(key)
        .bind(target)
        .bind(text)
        .bind(ttl)
        .bind(send_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(Error::InvalidPending)?;
        sqlx::query("INSERT INTO outbox_mcp(id,send_id) VALUES (?,?)")
            .bind(id)
            .bind(send_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(id)
    }
    pub async fn mcp_waiting(&self) -> Result<Vec<(String, String)>> {
        Ok(sqlx::query_as(
            "SELECT send_id,thread FROM outbox_mcp JOIN outbox USING(id)
             WHERE state='waiting' AND expires>unixepoch() ORDER BY id",
        )
        .fetch_all(&self.0)
        .await?)
    }
    pub async fn cancel_mcp_text(&self, send_id: &str) -> Result<bool> {
        Ok(sqlx::query(
            "DELETE FROM outbox WHERE state='waiting' AND id=(SELECT id FROM outbox_mcp WHERE send_id=?)",
        )
        .bind(send_id)
        .execute(&self.0)
        .await?
        .rows_affected() == 1)
    }
    pub async fn claim_mcp_text(
        &self,
        key: &str,
        p: &Peer,
        send_id: &str,
    ) -> Result<Option<(i64, String)>> {
        let Some(target) = text_identity(key, p)? else {
            return Ok(None);
        };
        if p.fingerprint.is_none() != p.native_chat {
            return Ok(None);
        }
        Ok(sqlx::query_as(
            "UPDATE outbox SET state='sending'
             WHERE id=(SELECT id FROM outbox_mcp WHERE send_id=?)
               AND identity=? AND thread=? AND state='waiting' AND expires>unixepoch()
             RETURNING id,body",
        )
        .bind(send_id)
        .bind(format!("mcp:{target}"))
        .bind(key)
        .fetch_optional(&self.0)
        .await?)
    }
    /// Direct entries stay visible in every state, even after their contact
    /// disappears. No need to expire or load their contents for this filter.
    pub async fn queued_thread_keys(&self) -> Result<Vec<String>> {
        let mut query = sqlx::QueryBuilder::new("SELECT thread FROM outbox UNION SELECT m.thread");
        Ok(query
            .push(room_text::REVIEWABLE_JOBS)
            .push(" ORDER BY 1")
            .build_query_scalar()
            .fetch_all(&self.0)
            .await?)
    }

    pub async fn queued_texts(&self, key: &str) -> Result<Vec<Queued>> {
        self.outbox_rows(Some(key)).await
    }

    pub async fn outbox_rows(&self, key: Option<&str>) -> Result<Vec<Queued>> {
        let mut expire = sqlx::QueryBuilder::new(EXPIRE);
        let mut rows = sqlx::QueryBuilder::new(QUEUED);
        rows.push(" FROM outbox o LEFT JOIN outbox_files f ON o.id=f.id");
        // A nullable OR predicate prevents SQLite from seeking queued_for.
        if let Some(key) = key {
            expire.push(" AND thread=").push_bind(key);
            rows.push(" WHERE o.thread=").push_bind(key);
        }
        expire.build().execute(&self.0).await?;
        Ok(rows
            .push(" ORDER BY o.id")
            .build_query_as()
            .fetch_all(&self.0)
            .await?)
    }

    /// Files already submitted have a live transfer card in the timeline.
    pub async fn queued_files(&self) -> Result<Vec<Queued>> {
        sqlx::QueryBuilder::new(EXPIRE)
            .push(" AND id IN (SELECT id FROM outbox_files)")
            .build()
            .execute(&self.0)
            .await?;
        Ok(sqlx::QueryBuilder::new(QUEUED)
            .push(" FROM outbox_files f JOIN outbox o ON o.id=f.id")
            .push(" WHERE o.state!='sending' ORDER BY f.id")
            .build_query_as()
            .fetch_all(&self.0)
            .await?)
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
        let Some(target) = text_identity(key, p)? else {
            return Ok(None);
        };
        if p.fingerprint.is_none() != p.native_chat {
            return Ok(None);
        }
        Ok(sqlx::query_as("UPDATE outbox SET state='sending' WHERE id=(
            SELECT id FROM outbox WHERE thread=?1 AND identity=?2 AND (expires IS NULL OR expires>unixepoch())
            AND ((?3 IS NULL AND state='waiting') OR (id=?3 AND state IN ('waiting','manual','failed')))
            ORDER BY id LIMIT 1) RETURNING id,body")
            .bind(key).bind(target).bind(selected).fetch_optional(&self.0).await?)
    }
    /// Only for a proven pre-dispatch refusal. A lost receipt or a closed
    /// request channel may follow a successful send and must never be retried.
    pub async fn release_unsubmitted_text(&self, id: i64) -> Result<()> {
        sqlx::query(
            "UPDATE outbox SET state=CASE WHEN expires<=unixepoch() THEN 'expired' ELSE 'waiting' END
             WHERE id=? AND state='sending' AND NOT EXISTS (SELECT 1 FROM outbox_files WHERE id=outbox.id)",
        )
        .bind(id)
        .execute(&self.0)
        .await?;
        Ok(())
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
    ) -> Result<Vec<i64>> {
        let target = file_identity(key, p)?;
        if files.is_empty()
            || files.len() > 32
            || opts.id.is_some()
            || !matches!(opts.ttl, None | Some(0 | 3600 | 86400 | 604800))
        {
            return Err(Error::InvalidPending);
        }
        let mut tx = self.0.begin().await?;
        let mut ids = Vec::with_capacity(files.len());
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
            ids.push(id);
        }
        tx.commit().await?;
        Ok(ids)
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

    /// Undo only an automatic claim known to have stopped before handoff.
    /// The transfer UID is the claim token, so a late release can never
    /// reset a new attempt. Once submitted, the engine/journal owns it.
    pub async fn release_unsubmitted_attachment(&self, uid: &str) -> Result<()> {
        let mut tx = self.0.begin().await?;
        let updated = sqlx::query(
            "UPDATE outbox SET state=CASE WHEN expires<=unixepoch() THEN 'expired' ELSE 'waiting' END
             WHERE state='sending' AND id=(
                 SELECT id FROM outbox_files WHERE transfer_uid=? AND recover=1 AND attempts>0
             )",
        )
        .bind(uid)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() == 1 {
            sqlx::query(
                "UPDATE outbox_files SET transfer_uid=NULL,attempts=attempts-1 WHERE transfer_uid=?",
            )
            .bind(uid)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_the_current_unsubmitted_automatic_attachment_can_be_rearmed() -> Result<()> {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("file.bin");
        std::fs::write(&path, b"data").unwrap();
        let file = utalk_core::CheckedOffer::inspect(&path).await.unwrap();
        let db = History::open(&tmp.path().join("released.db")).await?;
        let mut p = Peer::nwt_device("192.0.2.9:2425".parse().unwrap());
        p.nwt_uid = Some("a".repeat(32));
        let key = journal::peer_key(&p)?;
        for manual in [false, true] {
            let id = db
                .schedule_files(
                    &key,
                    &p,
                    std::slice::from_ref(file.snapshot()),
                    Schedule {
                        manual,
                        ..Default::default()
                    },
                )
                .await?[0];
            assert!(db.claim_attachment(&key, &p, id, "first", manual).await?);
            db.release_unsubmitted_attachment("first").await?;
            let row = db.queued_texts(&key).await?.pop().unwrap();
            if manual {
                assert_eq!(row.state, "sending");
                assert_eq!(row.file.unwrap().attempts, 1);
                continue;
            }
            assert_eq!(row.state, "waiting");
            assert_eq!(row.file.unwrap().attempts, 0);
            assert!(db.claim_attachment(&key, &p, id, "next", false).await?);
            db.release_unsubmitted_attachment("first").await?;
            assert_eq!(db.queued_texts(&key).await?[0].state, "sending");
            db.attachment_rejected("next", true).await?;
            db.release_unsubmitted_attachment("next").await?;
            assert_eq!(db.queued_texts(&key).await?[0].state, "unknown");
        }
        Ok(())
    }

    #[tokio::test]
    async fn file_projection_excludes_text_and_submitted_offers_and_expires_only_files()
    -> Result<()> {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("file.bin");
        std::fs::write(&path, b"data").unwrap();
        let file = utalk_core::CheckedOffer::inspect(&path).await.unwrap();
        let db = History::open(&tmp.path().join("queue.db")).await?;
        let mut p = Peer::nwt_device("192.0.2.9:2425".parse().unwrap());
        p.nwt_uid = Some("a".repeat(32));
        let key = journal::peer_key(&p)?;
        db.enqueue_text(&key, &p, "text").await?;
        let ids = db
            .schedule_files(
                &key,
                &p,
                &[file.snapshot().clone(), file.snapshot().clone()],
                Schedule::default(),
            )
            .await?;
        assert!(
            db.claim_attachment(&key, &p, ids[0], "first", false)
                .await?
        );
        sqlx::query("UPDATE outbox SET expires=1 WHERE state='waiting'")
            .execute(&db.0)
            .await?;
        assert_eq!(db.queued_thread_keys().await?, [key.as_str()]);
        let files = db.queued_files().await?;
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].id, ids[1]);
        assert_eq!(files[0].state, "expired");
        assert_eq!(files[0].file.as_ref().unwrap().size, 4);
        let state: String = sqlx::query_scalar("SELECT state FROM outbox WHERE body='text'")
            .fetch_one(&db.0)
            .await?;
        assert_eq!(state, "waiting");
        let rows = db.queued_texts(&key).await?;
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].state, "expired");
        assert_eq!(rows[1].state, "sending");
        Ok(())
    }

    #[tokio::test]
    async fn mcp_text_requires_its_own_claim_and_cannot_be_edited_into_a_desktop_send() -> Result<()>
    {
        let tmp = tempfile::tempdir().unwrap();
        let db = History::open(&tmp.path().join("queue.db")).await?;
        let mut p = Peer::nwt_device("192.0.2.9:2425".parse().unwrap());
        p.nwt_uid = Some("a".repeat(32));
        let key = journal::peer_key(&p)?;
        let send_id = "b".repeat(32);
        let id = db.queue_mcp_text(&key, &p, "MCP", &send_id, 900).await?;
        assert!(
            db.queue_mcp_text(&key, &p, "again", &send_id, 900)
                .await
                .is_err()
        );
        assert_eq!(db.mcp_waiting().await?, [(send_id.clone(), key.clone())]);
        assert!(db.claim_mcp_text(&key, &p, &send_id).await?.is_none());
        p.native_chat = true;
        let mut moved = p.clone();
        moved.addr.set_port(2426);
        assert!(db.claim_mcp_text(&key, &moved, &send_id).await?.is_none());
        assert!(
            db.claim_mcp_text(&key, &p, &"c".repeat(32))
                .await?
                .is_none()
        );
        assert!(db.claim_scheduled(&key, &p, Some(id)).await?.is_none());
        let edit = Schedule {
            id: Some(id),
            ..Default::default()
        };
        assert!(db.schedule_text(&key, &p, "desktop", edit).await.is_err());

        db.enqueue_text(&key, &p, "desktop").await?;
        let rows = db.queued_texts(&key).await?;
        assert!(rows[0].mcp && !rows[1].mcp);
        let (desktop, body) = db.claim_text(&key, &p).await?.unwrap();
        assert_eq!(body, "desktop");
        db.finish_queued(desktop, true).await?;
        assert!(db.claim_text(&key, &p).await?.is_none());
        let (a, b) = tokio::join!(
            db.claim_mcp_text(&key, &p, &send_id),
            db.claim_mcp_text(&key, &p, &send_id)
        );
        let claims: Vec<_> = [a?, b?].into_iter().flatten().collect();
        assert_eq!(claims, [(id, "MCP".to_string())]);
        assert!(!db.cancel_mcp_text(&send_id).await?);
        assert!(db.mcp_waiting().await?.is_empty());
        db.release_unsubmitted_text(id).await?;
        assert!(db.cancel_mcp_text(&send_id).await?);
        assert!(!db.cancel_mcp_text(&send_id).await?);
        assert!(db.queued_texts(&key).await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn only_desktop_intent_survives_a_restart_and_expired_mcp_rows_never_dispatch()
    -> Result<()> {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("restart.db");
        let db = History::open(&path).await?;
        let mut p = Peer::nwt_device("127.0.0.1:65123".parse().unwrap());
        let key = journal::ECHO_KEY;
        assert!(db.enqueue_text(key, &p, "unverified").await.is_err());
        p.fingerprint = Some("e".repeat(64));
        let mut external = p.clone();
        external.addr = "192.0.2.2:2450".parse().unwrap();
        assert!(db.enqueue_text(key, &external, "wrong").await.is_err());
        let first = "1".repeat(32);
        let second = "2".repeat(32);
        let third = "3".repeat(32);
        assert!(
            db.queue_mcp_text(key, &p, "no ttl", &first, 0)
                .await
                .is_err()
        );
        db.enqueue_text(key, &p, "desktop").await?;
        let id = db.queue_mcp_text(key, &p, "cancelled", &first, 60).await?;
        db.cancel_text(key, id).await?;
        assert!(db.mcp_waiting().await?.is_empty());
        db.queue_mcp_text(key, &p, "expired", &first, 60).await?;
        sqlx::query("UPDATE outbox SET expires=unixepoch()-1 WHERE expires IS NOT NULL")
            .execute(&db.0)
            .await?;
        assert!(db.mcp_waiting().await?.is_empty());
        assert!(db.claim_mcp_text(key, &p, &first).await?.is_none());
        db.queue_mcp_text(key, &p, "ambiguous", &second, 60).await?;
        assert!(db.claim_mcp_text(key, &p, &second).await?.is_some());
        db.queue_mcp_text(key, &p, "waiting", &third, 60).await?;
        db.close().await;

        let db = History::open(&path).await?;
        let rows = db.queued_texts(key).await?;
        assert_eq!(rows.len(), 2);
        assert!(rows[1].mcp);
        assert_eq!(rows[1].state, "unknown");
        assert!(db.mcp_waiting().await?.is_empty());
        p.addr.set_port(65124);
        assert_eq!(db.claim_text(key, &p).await?.unwrap().1, "desktop");
        Ok(())
    }
}
