mod delivery;
mod roster;
mod status;
pub use status::MemberStatus;

use super::{Error, History, Message, Result, journal};
use std::time::{SystemTime, UNIX_EPOCH};
use utalk_domain::{DocumentId, Peer};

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
                   AND (data IS NULL OR classic_document=?5))
               OR (json_extract(details,'$.author.id')=?4
                   AND coalesce(json_extract(details,'$.document'),json_extract(details,'$.id'))=?5
                   AND (data IS NULL OR (thread LIKE 'room:nwt:%' AND classic_document=?5)))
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
            sqlx::query("UPDATE message_context SET recalled=1, details=CASE WHEN details IS NOT NULL THEN json_set(details,'$.reply',null) END WHERE id=?").bind(id).execute(&mut *tx).await?;
            sqlx::query("DELETE FROM message_mentions WHERE message_id=?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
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
