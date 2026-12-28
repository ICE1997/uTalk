//! MCP 请求必须携带原 send_id，桌面自动投递路径不能代为认领。
use super::{
    Next,
    recipient::{ready_text_target, text_target},
};
use crate::{Error, History, Result};
use utalk_domain::Peer;

impl History {
    pub async fn queue_mcp_text(
        &self,
        key: &str,
        peer: &Peer,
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
        let target = format!("mcp:{}", text_target(key, peer, text)?);
        let mut tx = self.reserve_outbox(key, 1).await?;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO outbox(thread,identity,body,state,expires_ms)
             SELECT ?1,?2,?3,'waiting',(unixepoch()+?4)*1000
             WHERE NOT EXISTS(SELECT 1 FROM outbox_mcp WHERE send_id=?5)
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
             WHERE state='waiting' AND expires_ms>unixepoch()*1000 ORDER BY id",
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
        peer: &Peer,
        send_id: &str,
    ) -> Result<Option<(i64, String)>> {
        let Some(target) = ready_text_target(key, peer)? else {
            return Ok(None);
        };
        // The caller holds the same conversation turn as desktop dispatch.
        // Pin the exact row we inspected so a concurrent cancellation cannot
        // advance this claim to a different send, even for identical bodies.
        let Some((id, Next::Mcp)) = self.next_pending(key, peer, (false, false)).await? else {
            return Ok(None);
        };
        Ok(sqlx::query_as(
            "UPDATE outbox SET state='sending'
             WHERE id=? AND id=(SELECT id FROM outbox_mcp WHERE send_id=?)
               AND identity=? AND thread=? AND state='waiting' AND expires_ms>unixepoch()*1000
             RETURNING id,body",
        )
        .bind(id)
        .bind(send_id)
        .bind(format!("mcp:{target}"))
        .bind(key)
        .fetch_optional(&self.0)
        .await?)
    }
}
