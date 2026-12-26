use super::*;
use utalk_core::rooms::{Book, Seat};

impl History {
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
        let mut msg = self.get_message(key, id).await?;
        let details = msg.details.as_mut().ok_or(Error::Missing)?;
        let delivery = details.deliveries.get_mut(index).ok_or(Error::Missing)?;
        delivery.status = status.into();
        if let Some(link) = item.and_then(|t| t.group_share.as_deref()) {
            delivery.individual = link.ticket.is_none();
        }
        // Only keep counters here. Tickets, source paths and peer addresses stay
        // out of per-recipient delivery metadata.
        delivery.summary =
            item.filter(|t| t.elapsed_ms > 0)
                .map(|t| utalk_core::rooms::TransferSummary {
                    done: t.done,
                    resumed: t.resumed,
                    elapsed_ms: t.elapsed_ms,
                    repeated: t.group_share.as_ref().is_some_and(|share| share.repeated),
                });
        let mut tx = self.0.begin().await?;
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
        let state = if details.deliveries.iter().any(|d| d.status == "pending") {
            "pending"
        } else if details.deliveries.iter().all(|d| d.status == "delivered") {
            "delivered"
        } else {
            "timeout"
        };
        msg.status = Some(state.into());
        sqlx::query("UPDATE message_context SET details=? WHERE id=?")
            .bind(serde_json::to_string(details)?)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE messages SET status=? WHERE id=?")
            .bind(state)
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
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let rows: Vec<(i64, Option<String>)> = sqlx::query_as(
            "SELECT id, CASE WHEN details IS NULL AND ?4 LIKE 'nwt:%'
                                THEN ?5 ELSE json_extract(details,'$.document') END
             FROM message_details WHERE thread=?1 AND (status IS NOT NULL)=?2
             AND sent_at>=?3 AND recalled=0 AND (
               (details IS NULL AND data IS NULL AND device=?4 AND packet=?5 AND ?4 NOT LIKE 'nwt:%')
               OR (details IS NULL AND ?4 LIKE 'nwt:%'
                   AND (device=(?4||':'||?5) OR instr(device,?4||':'||?5||':t')=1)
                   AND (data IS NULL OR json_extract(data,'$.classic_document')=?5))
               OR (json_extract(details,'$.author.id')=?4
                   AND coalesce(json_extract(details,'$.document'),json_extract(details,'$.id'))=?5
                   AND (data IS NULL OR (thread LIKE 'room:nwt:%' AND json_extract(data,'$.classic_document')=?5)))
             ) ORDER BY id DESC LIMIT 256")
            .bind(key).bind(outgoing).bind(now-120_000).bind(author).bind(target).fetch_all(&mut *tx).await?;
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
