use super::{Error, History, Message, Result, journal, message};
use std::time::{SystemTime, UNIX_EPOCH};
use utalk_domain::{
    DocumentId, Peer, Seat, Stage, Transfer,
    rooms::{Book, State, TransferSummary},
};

impl History {
    pub(super) async fn has_received_post(
        &self,
        thread: &str,
        author: &str,
        post: &str,
    ) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM received_posts WHERE thread=? AND author=? AND post=?)",
        )
        .bind(thread)
        .bind(author)
        .bind(post)
        .fetch_one(&self.0)
        .await?)
    }

    pub async fn book(&self) -> Result<Book> {
        let me = sqlx::query_scalar("SELECT device FROM installation WHERE singleton=1")
            .fetch_one(&self.0)
            .await?;
        let rows: Vec<String> = sqlx::query_scalar("SELECT data FROM rooms ORDER BY rowid DESC")
            .fetch_all(&self.0)
            .await?;
        let mut book = Book {
            me,
            ..Default::default()
        };
        for row in rows {
            let seat: Seat = serde_json::from_str(&row)?;
            book.seats.insert(seat.room.id.clone(), seat);
        }
        Ok(book)
    }

    pub(crate) async fn roster(&self, seat: &Seat) -> Result<()> {
        let mut tx = self.0.begin().await?;
        sqlx::query("INSERT INTO rooms(id,data) VALUES(?,?) ON CONFLICT(id) DO UPDATE SET data=excluded.data")
            .bind(&seat.room.id).bind(serde_json::to_string(seat)?).execute(&mut *tx).await?;
        sqlx::query("UPDATE conversations SET peer_json=? WHERE thread=?")
            .bind(serde_json::to_string(&seat.peer())?)
            .bind(seat.key())
            .execute(&mut *tx)
            .await?;
        super::room_text::revoke(&mut tx, seat).await?;
        if let Some(native) = &seat.native
            && (native.synced || seat.state != State::Active)
        {
            let allowed: Vec<&str> = seat
                .room
                .members
                .iter()
                .filter(|m| m.joined && seat.state == State::Active && seat.room.joined(&seat.me))
                .map(|m| m.id.as_str())
                .collect();
            // Removal permanently revokes even a later invitation to the same ID.
            let removed:Vec<(i64,i64,String)>=sqlx::query_as("DELETE FROM group_jobs WHERE message_id IN (SELECT id FROM messages WHERE thread=?) AND member NOT IN (SELECT value FROM json_each(?)) RETURNING message_id,position,state")
                .bind(seat.key()).bind(serde_json::to_string(&allowed)?).fetch_all(&mut *tx).await?;
            for (row, pos, state) in removed {
                if matches!(
                    state.as_str(),
                    "queued" | "claimed" | "pending" | "offline" | "interrupted" | "failed"
                ) {
                    sqlx::query("UPDATE message_context SET details=json_set(details,?,'cancelled') WHERE id=?")
                        .bind(format!("$.deliveries[{pos}].status")).bind(row).execute(&mut *tx).await?;
                    if pos == 0 {
                        sqlx::query("UPDATE attachments SET data=json_set(data,'$.stage','cancelled') WHERE message_id=? AND json_extract(data,'$.stage')='queued'")
                            .bind(row).execute(&mut *tx).await?;
                    }
                    sqlx::query("UPDATE messages SET status='timeout' WHERE id=? AND status='pending' AND NOT EXISTS
                        (SELECT 1 FROM group_jobs WHERE message_id=? AND state IN ('queued','pending','claimed'))")
                        .bind(row).bind(row).execute(&mut *tx).await?;
                }
            }
        }
        tx.commit().await?;
        Ok(())
    }

    pub(crate) async fn delivered_to(
        &self,
        key: &str,
        id: i64,
        index: usize,
        status: &str,
        item: Option<&Transfer>,
    ) -> Result<Message> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let row =
            sqlx::query("SELECT * FROM message_details WHERE thread=? AND id=? AND recalled=0")
                .bind(key)
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or(Error::Missing)?;
        let mut msg = message(&row)?;
        let details = msg.details.as_mut().ok_or(Error::Missing)?;
        let delivery = details.deliveries.get_mut(index).ok_or(Error::Missing)?;
        if delivery.uid.is_none() && delivery.status == "cancelled" {
            // Roster removal revokes this recipient. A late timeout from the
            // former session must not make it look retryable again.
            return Ok(msg);
        }
        delivery.status = status.into();
        if let Some(link) = item.and_then(|t| t.group_share.as_deref()) {
            delivery.individual = link.ticket.is_none();
        }
        // Store a local reason without copying raw OS paths or protocol data.
        let reason = match status {
            "interrupted" => Some("连接中断，等待重新邀请"),
            "failed" if item.is_some_and(|t| t.stage == Stage::Expired) => {
                Some("对方未在有效期内接收")
            }
            "failed"
                if item
                    .and_then(|t| t.detail.as_deref())
                    .is_some_and(|s| s.contains("已变化") || s.contains("已更改")) =>
            {
                Some("发送源已变化，请重新选择")
            }
            "failed" if item.is_none() => Some("上次发送结果未知，请先核对"),
            "failed" => Some("传输失败，请检查连接与源文件"),
            _ => None,
        };
        delivery.summary = item
            .filter(|t| t.elapsed_ms > 0 || reason.is_some())
            .map(|t| TransferSummary {
                reason: reason.map(str::to_owned),
                done: t.done,
                resumed: t.resumed,
                elapsed_ms: t.elapsed_ms,
                repeated: t.group_share.as_ref().is_some_and(|share| share.repeated),
            });
        if let Some(uid) = &delivery.uid {
            sqlx::query("UPDATE group_jobs SET state=?,individual=?,addr=coalesce(addr,?),generation=generation+1 WHERE uid=? AND message_id=?")
                .bind(status).bind(delivery.individual).bind(item.map(|t|t.addr.to_string())).bind(uid).bind(id).execute(&mut *tx).await?;
        } else if status == "delivered" {
            sqlx::query("DELETE FROM room_text_jobs WHERE message_id=? AND position=?")
                .bind(id)
                .bind(index as i64)
                .execute(&mut *tx)
                .await?;
        }
        if let Some(t) = item
            && msg
                .transfer
                .as_ref()
                .is_some_and(|first| first.uid == t.uid)
        {
            sqlx::query("UPDATE attachments SET data=? WHERE uid=?")
                .bind(serde_json::to_string(t)?)
                .bind(&t.uid)
                .execute(&mut *tx)
                .await?;
            msg.transfer = Some(Box::new(t.clone()));
        }
        let state = if details
            .deliveries
            .iter()
            .any(|d| matches!(d.status.as_str(), "pending" | "queued"))
        {
            "pending"
        } else if details.deliveries.iter().all(|d| d.status == "delivered") {
            "delivered"
        } else if details
            .deliveries
            .iter()
            .all(|d| matches!(d.status.as_str(), "sent" | "delivered"))
        {
            "sent"
        } else {
            "timeout"
        };
        msg.status = Some(state.into());
        sqlx::query("UPDATE message_context SET details=? WHERE id=?")
            .bind(serde_json::to_string(details)?)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        // As for initial native posts, the legacy column is restricted to
        // three values. Details carry the distinct sent / delivered states.
        sqlx::query("UPDATE messages SET status=? WHERE id=?")
            .bind(if state == "sent" { "delivered" } else { state })
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(msg)
    }

    pub async fn classic_endpoint(&self, key: &str, uid: &str) -> Result<std::net::SocketAddrV4> {
        let data: String = sqlx::query_scalar("SELECT peer_json FROM conversations WHERE thread=?")
            .bind(key)
            .fetch_one(&self.0)
            .await?;
        let peer: Peer = serde_json::from_str(&data)?;
        if peer.nwt_uid.as_deref() != Some(uid) || journal::peer_key(&peer)? != key {
            return Err(Error::NoPeer);
        }
        Ok(peer.addr)
    }

    pub(crate) async fn redact(
        &self,
        key: &str,
        author: &str,
        target: &str,
        outgoing: bool,
    ) -> Result<Vec<Message>> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let document = author
            .strip_prefix("nwt:")
            .and_then(|uid| DocumentId::from_parts(uid, target));
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let rows: Vec<(i64, Option<String>)> = sqlx::query_as(
            "SELECT id, CASE WHEN details IS NULL AND ?4 LIKE 'nwt:%'
                                THEN ?5 ELSE json_extract(details,'$.document') END
             FROM message_details WHERE thread=?1 AND (status IS NOT NULL)=?2
             AND sent_at>=?3 AND recalled=0 AND (
               (details IS NULL AND data IS NULL AND device=?4 AND packet=?5 AND ?4 NOT LIKE 'nwt:%')
               OR (details IS NULL AND ?4 LIKE 'nwt:%'
                   AND (device=?6 OR instr(device,?6||':t')=1)
                   AND (data IS NULL OR json_extract(data,'$.classic_document')=?5))
               OR (json_extract(details,'$.author.id')=?4
                   AND coalesce(json_extract(details,'$.document'),json_extract(details,'$.id'))=?5
                   AND (data IS NULL OR (thread LIKE 'room:nwt:%' AND json_extract(data,'$.classic_document')=?5)))
             ) ORDER BY id DESC LIMIT 256")
            .bind(key)
            .bind(outgoing)
            .bind(now - 120_000)
            .bind(author)
            .bind(target)
            .bind(document.as_ref().map(DocumentId::as_str))
            .fetch_all(&mut *tx)
            .await?;
        let mut ids = Vec::new();
        for (id, document) in rows {
            // Only explicit Classic document segments may share a withdrawal.
            // Older single messages can reuse packet numbers after a restart.
            if !ids.is_empty() && document.is_none() {
                break;
            }
            ids.push(id);
            // Only the card is retracted. Never unlink an already saved file.
            sqlx::query("DELETE FROM attachments WHERE message_id=?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM nwt_promotion WHERE id=?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE messages SET body='消息已撤回' WHERE id=?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE message_context SET recalled=1, details=CASE WHEN details IS NOT NULL THEN json_set(details,'$.reply',null,'$.mentions',json('[]')) END WHERE id=?").bind(id).execute(&mut *tx).await?;
            sqlx::query("DELETE FROM replies WHERE id=?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE replies SET target=NULL WHERE target=?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM bookmarks WHERE id=?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            if document.is_none() {
                break;
            }
        }
        tx.commit().await?;
        let mut messages = Vec::with_capacity(ids.len());
        for id in ids {
            messages.push(self.get_message(key, id).await?);
        }
        Ok(messages)
    }
}
