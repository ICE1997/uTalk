//! 桌面待发文字。认领与过期校验在同一条 SQL 内完成。
use super::{
    Schedule,
    recipient::{ready_text_target, text_target},
};
use crate::{Error, History, Result};
use utalk_domain::Peer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextSubmission {
    Accepted,
    Failed,
}

impl History {
    pub async fn enqueue_text(&self, key: &str, peer: &Peer, text: &str) -> Result<()> {
        self.schedule_text(key, peer, text, Schedule::default())
            .await
    }

    pub async fn schedule_text(
        &self,
        key: &str,
        peer: &Peer,
        text: &str,
        schedule: Schedule,
    ) -> Result<()> {
        schedule.validate_ttl()?;
        let target = text_target(key, peer, text)?;
        let state = schedule.initial_state();
        let result = if let Some(id) = schedule.id {
            // Missing TTL keeps the existing deadline, including when editing near expiry.
            sqlx::query(
                "UPDATE outbox SET body=?1,state=?2,expires=CASE WHEN ?3 IS NULL THEN expires
                    WHEN ?3>0 THEN unixepoch()+?3 ELSE NULL END
                WHERE id=?4 AND thread=?5 AND identity=?6 AND state IN ('waiting','manual')
                AND (expires IS NULL OR expires>unixepoch())",
            )
            .bind(text)
            .bind(state)
            .bind(schedule.ttl)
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
            .bind(schedule.ttl)
            .execute(&self.0)
            .await?
        };
        if result.rows_affected() != 1 {
            return Err(Error::InvalidPending);
        }
        Ok(())
    }

    pub async fn claim_text(&self, key: &str, peer: &Peer) -> Result<Option<(i64, String)>> {
        self.claim_scheduled(key, peer, None).await
    }

    pub async fn claim_scheduled(
        &self,
        key: &str,
        peer: &Peer,
        selected: Option<i64>,
    ) -> Result<Option<(i64, String)>> {
        let Some(target) = ready_text_target(key, peer)? else {
            return Ok(None);
        };
        Ok(sqlx::query_as(
            "UPDATE outbox SET state='sending' WHERE id=(
            SELECT id FROM outbox WHERE thread=?1 AND identity=?2 AND (expires IS NULL OR expires>unixepoch())
            AND ((?3 IS NULL AND state='waiting') OR (id=?3 AND state IN ('waiting','manual','failed')))
            ORDER BY id LIMIT 1) RETURNING id,body",
        )
        .bind(key)
        .bind(target)
        .bind(selected)
        .fetch_optional(&self.0)
        .await?)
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

    pub async fn finish_queued(&self, id: i64, result: TextSubmission) -> Result<()> {
        let statement = match result {
            TextSubmission::Accepted => "DELETE FROM outbox WHERE id=? AND state='sending'",
            TextSubmission::Failed => {
                "UPDATE outbox SET state='failed' WHERE id=? AND state='sending'"
            }
        };
        sqlx::query(statement).bind(id).execute(&self.0).await?;
        Ok(())
    }
}
