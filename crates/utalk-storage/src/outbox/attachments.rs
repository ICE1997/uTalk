//! 附件在磁盘检查结束后再认领。传输 UID 只属于本次尝试，旧回执不能释放新任务。
use super::{Schedule, recipient::file_identity};
use crate::{Error, History, Result};
use sqlx::SqliteConnection;
use utalk_domain::{FileSnapshot, Peer, Stage, Transfer};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SubmissionMode {
    Automatic,
    Manual,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttachmentFailure {
    Rejected,
    /// 连接关闭前对方可能已收到邀请，不可直接重发。
    Unknown,
}

pub(super) fn snapshot_name(snapshot: &FileSnapshot) -> Result<&str> {
    if snapshot.size == 0
        || !snapshot.path.is_absolute()
        || snapshot.items.is_some_and(|n| !(1..=10000).contains(&n))
    {
        return Err(Error::InvalidPending);
    }
    snapshot
        .path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(Error::InvalidPending)
}

pub(super) async fn store_snapshot(
    db: &mut SqliteConnection,
    id: i64,
    snapshot: &FileSnapshot,
    recover: bool,
) -> Result<()> {
    sqlx::query("INSERT INTO outbox_files(id,snapshot,recover) VALUES(?,?,?)")
        .bind(id)
        .bind(serde_json::to_string(snapshot)?)
        .bind(recover)
        .execute(db)
        .await?;
    Ok(())
}

impl History {
    pub async fn schedule_files(
        &self,
        key: &str,
        peer: &Peer,
        files: &[FileSnapshot],
        schedule: Schedule,
    ) -> Result<Vec<i64>> {
        let target = file_identity(key, peer)?;
        if files.is_empty() || files.len() > 32 || schedule.id.is_some() {
            return Err(Error::InvalidPending);
        }
        schedule.validate_ttl()?;
        let mut tx = self.0.begin().await?;
        let mut ids = Vec::with_capacity(files.len());
        for snapshot in files {
            let name = snapshot_name(snapshot)?;
            let id: i64 = sqlx::query_scalar(
                "INSERT INTO outbox(thread,identity,body,state,expires)
                SELECT ?1,?2,?3,?4,CASE WHEN ?5>0 THEN unixepoch()+?5 END
                WHERE (SELECT count(*) FROM outbox WHERE thread=?1)<32 RETURNING id",
            )
            .bind(key)
            .bind(&target)
            .bind(name)
            .bind(schedule.initial_state())
            .bind(schedule.ttl)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(Error::InvalidPending)?;
            store_snapshot(&mut tx, id, snapshot, !schedule.manual).await?;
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
        peer: &Peer,
        selected: Option<i64>,
    ) -> Result<Vec<(i64, FileSnapshot)>> {
        let target = file_identity(key, peer)?;
        let rows = sqlx::query_as::<_, (i64, String)>(
            "SELECT o.id,snapshot FROM outbox o JOIN outbox_files USING(id)
            WHERE thread=?1 AND identity=?2 AND (expires IS NULL OR expires>unixepoch())
            AND ((?3 IS NULL AND state='waiting') OR (o.id=?3 AND state IN ('waiting','manual','failed')))
            ORDER BY o.id",
        )
        .bind(key)
        .bind(target)
        .bind(selected)
        .fetch_all(&self.0)
        .await?;
        rows.into_iter()
            .map(|(id, s)| Ok((id, serde_json::from_str(&s)?)))
            .collect()
    }

    pub async fn source_changed(&self, id: i64) -> Result<()> {
        sqlx::query(
            "UPDATE outbox SET state='changed' WHERE id=? AND state IN ('waiting','manual','failed')
             AND id IN (SELECT id FROM outbox_files)",
        )
        .bind(id)
        .execute(&self.0)
        .await?;
        Ok(())
    }

    pub async fn claim_attachment(
        &self,
        key: &str,
        peer: &Peer,
        id: i64,
        uid: &str,
        mode: SubmissionMode,
    ) -> Result<bool> {
        let target = file_identity(key, peer)?;
        let mut tx = self.0.begin().await?;
        let changed = sqlx::query(
            "UPDATE outbox SET state='sending' WHERE id=?1 AND thread=?2 AND identity=?3
            AND (expires IS NULL OR expires>unixepoch()) AND (state='waiting' OR (?4 AND state IN ('manual','failed')))
            AND EXISTS (SELECT 1 FROM outbox_files WHERE id=?1 AND transfer_uid IS NULL)",
        )
        .bind(id)
        .bind(key)
        .bind(target)
        .bind(mode == SubmissionMode::Manual)
        .execute(&mut *tx)
        .await?
        .rows_affected();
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

    pub async fn attachment_rejected(&self, uid: &str, failure: AttachmentFailure) -> Result<()> {
        let mut tx = self.0.begin().await?;
        let state = match failure {
            AttachmentFailure::Rejected => "failed",
            AttachmentFailure::Unknown => "unknown",
        };
        sqlx::query(
            "UPDATE outbox SET state=? WHERE state='sending'
             AND id=(SELECT id FROM outbox_files WHERE transfer_uid=?)",
        )
        .bind(state)
        .bind(uid)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE outbox_files SET transfer_uid=NULL WHERE transfer_uid=?")
            .bind(uid)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

// Only a known session interruption re-arms an automatic offer. A refusal,
// explicit cancel, expired invitation, crash or missing receipt is never retried.
pub(crate) async fn complete_attachment(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    item: &mut Transfer,
) -> Result<()> {
    let claim = sqlx::query_as::<_, (i64, bool, i64)>(
        "SELECT f.id,recover,attempts FROM outbox_files f JOIN outbox USING(id)
         WHERE transfer_uid=? AND state='sending'",
    )
    .bind(&item.uid)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((id, recover, attempts)) = claim else {
        return Ok(());
    };
    if item.interrupted && item.stage == Stage::Cancelled && recover {
        sqlx::query(
            "UPDATE outbox SET state=CASE WHEN expires<=unixepoch() THEN 'expired'
             WHEN ? >= 3 THEN 'failed' ELSE 'waiting' END WHERE id=?",
        )
        .bind(attempts)
        .bind(id)
        .execute(&mut **tx)
        .await?;
        sqlx::query("UPDATE outbox_files SET transfer_uid=NULL WHERE id=?")
            .bind(id)
            .execute(&mut **tx)
            .await?;
        // 只有此处知道准确的认领关系。待发记录负责之后的重邀、失败或过期。
        item.outbox_managed = true;
    } else {
        sqlx::query("DELETE FROM outbox WHERE id=?")
            .bind(id)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}
