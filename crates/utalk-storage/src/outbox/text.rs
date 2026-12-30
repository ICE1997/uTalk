//! 桌面待发文字。认领与过期校验在同一条 SQL 内完成。
use super::{
    Schedule, SubmissionMode,
    composition::validate_native_body,
    recipient::{ready_text_target, text_target},
};
use crate::{Error, History, Result};
use utalk_domain::Peer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextSubmission {
    Accepted,
    Failed,
    /// 可能已经发出，不能再次投递。
    Unknown,
    /// 原消息已失效或图片源文件发生变化。
    Changed,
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
        if let Some(id) = schedule.id {
            // 不指定 TTL 时保留原截止时间。更新与引用校验一起提交，失败时整条回滚。
            let mut tx = self.0.begin().await?;
            let reply: Option<i64> = sqlx::query_scalar(
                "UPDATE outbox SET body=?1,state=?2,expires_ms=CASE WHEN ?3 IS NULL THEN expires_ms
                    WHEN ?3>0 THEN (unixepoch()+?3)*1000 ELSE NULL END
                WHERE id=?4 AND thread=?5 AND state IN ('waiting','manual')
                AND (identity=?6 OR (identity='content:'||?6 AND EXISTS (
                    SELECT 1 FROM outbox_content WHERE id=?4 AND images=0 AND reply IS NOT NULL)))
                AND (expires_ms IS NULL OR expires_ms>unixepoch()*1000)
                RETURNING (SELECT reply FROM outbox_content WHERE id=?4)",
            )
            .bind(text)
            .bind(state)
            .bind(schedule.ttl)
            .bind(id)
            .bind(key)
            .bind(target)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(Error::InvalidPending)?;
            if reply.is_some() && peer.fingerprint.is_none() {
                validate_native_body(&mut tx, key, reply, text.chars().count()).await?;
            }
            tx.commit().await?;
            return Ok(());
        }
        let mut tx = self.reserve_outbox(key, 1).await?;
        sqlx::query(
            "INSERT INTO outbox(thread,identity,body,state,expires_ms)
            VALUES(?1,?2,?3,?4,CASE WHEN ?5>0 THEN (unixepoch()+?5)*1000 END)",
        )
        .bind(key)
        .bind(target)
        .bind(text)
        .bind(state)
        .bind(schedule.ttl)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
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
        let mode = if selected.is_some() {
            SubmissionMode::Manual
        } else {
            SubmissionMode::Automatic
        };
        self.claim_text_row(key, peer, selected, mode).await
    }

    /// When a row was queued (Unix milliseconds); older rows have none.
    pub async fn queued_ms(&self, id: i64) -> Result<Option<i64>> {
        Ok(
            sqlx::query_scalar::<_, Option<i64>>("SELECT queued_ms FROM outbox WHERE id=?")
                .bind(id)
                .fetch_optional(&self.0)
                .await?
                .flatten(),
        )
    }

    /// 自动投递只能认领刚检查过的任务。期间取消、改为手动或进入失败状态都要停下。
    pub async fn claim_waiting_text(
        &self,
        key: &str,
        peer: &Peer,
        id: i64,
    ) -> Result<Option<(i64, String)>> {
        self.claim_text_row(key, peer, Some(id), SubmissionMode::Automatic)
            .await
    }

    async fn claim_text_row(
        &self,
        key: &str,
        peer: &Peer,
        selected: Option<i64>,
        mode: SubmissionMode,
    ) -> Result<Option<(i64, String)>> {
        let Some(target) = ready_text_target(key, peer)? else {
            return Ok(None);
        };
        Ok(sqlx::query_as(
            "UPDATE outbox SET state='sending' WHERE id=(
            SELECT id FROM outbox WHERE thread=?1 AND identity=?2 AND (expires_ms IS NULL OR expires_ms>unixepoch()*1000)
            AND (?3 IS NULL OR id=?3)
            AND (state='waiting' OR (?4 AND state IN ('manual','failed')))
            ORDER BY id LIMIT 1) RETURNING id,body",
        )
        .bind(key)
        .bind(target)
        .bind(selected)
        .bind(mode == SubmissionMode::Manual)
        .fetch_optional(&self.0)
        .await?)
    }

    /// Only for a proven pre-dispatch refusal. A lost receipt or a closed
    /// request channel may follow a successful send and must never be retried.
    pub async fn release_unsubmitted_text(&self, id: i64) -> Result<()> {
        sqlx::query(
            "UPDATE outbox SET state=CASE WHEN expires_ms<=unixepoch()*1000 THEN 'expired' ELSE 'waiting' END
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
            TextSubmission::Unknown => {
                "UPDATE outbox SET state='unknown' WHERE id=? AND state='sending'"
            }
            TextSubmission::Changed => {
                "UPDATE outbox SET state='changed' WHERE id=? AND state='sending'"
            }
        };
        sqlx::query(statement).bind(id).execute(&self.0).await?;
        Ok(())
    }
}
