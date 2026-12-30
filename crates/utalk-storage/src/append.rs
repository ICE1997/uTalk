//! Prepare an engine event, then commit its message and side records together.
mod quotes;

use super::{Error, History, Message, Result, group_jobs, native_sent, promotion, room_text};
use sqlx::SqliteConnection;
use std::time::{SystemTime, UNIX_EPOCH};
use utalk_domain::Transfer;
use utalk_domain::{Client, DocumentId, Peer, Quote, rooms::Details};

pub(super) enum Extra {
    File(Box<Transfer>),
    Quote(Quote),
    Classic(String, Option<Quote>),
    Room(Box<Details>, Option<Box<Transfer>>),
    RoomText(Box<Details>, room_text::Authorization),
}

/// Only the durable projection is retained after appending. A retry grant and
/// a direct reply's original wire packet are consumed within the transaction.
struct Content {
    text: String,
    device: Option<String>,
    details: Option<Box<Details>>,
    transfer: Option<Box<Transfer>>,
    reference: Option<Quote>,
    grant: Option<room_text::Authorization>,
}

impl Content {
    fn prepare(peer: &Peer, text: String, extra: Option<Extra>) -> Result<Self> {
        let mut content = Self {
            text,
            device: peer.node.clone(),
            details: None,
            transfer: None,
            reference: None,
            grant: None,
        };
        match extra {
            Some(Extra::RoomText(data, grant)) => {
                content.details = Some(data);
                content.grant = Some(grant);
            }
            Some(Extra::Room(data, file)) => {
                content.details = Some(data);
                content.transfer = file;
            }
            Some(Extra::File(file)) => {
                if file.file.image
                    && peer.native_chat
                    && peer.fingerprint.is_none()
                    && let (Some(uid), Some(doc)) = (&peer.nwt_uid, &file.classic_document)
                {
                    content.device = Some(
                        DocumentId::from_parts(uid, doc)
                            .ok_or(Error::InvalidDirectoryEntry)?
                            .segment(0),
                    );
                }
                content.transfer = Some(file);
            }
            Some(Extra::Classic(scope, quote)) => {
                content.device = Some(scope);
                content.reference = quote;
            }
            Some(Extra::Quote(quote)) => content.reference = Some(quote),
            None => {}
        }
        Ok(content)
    }

    fn status(&self, mine: bool) -> Option<&'static str> {
        if !mine {
            return None;
        }
        if native_sent(self.details.as_deref()) {
            return Some("sent");
        }
        if let Some(details) = &self.details {
            let durable = self
                .transfer
                .as_ref()
                .is_some_and(|t| t.group_share.as_ref().is_some_and(|g| g.durable));
            if (durable && details.deliveries.iter().all(|d| d.status == "offline"))
                || (self.grant.is_some()
                    && !details.deliveries.iter().any(|d| d.status == "pending"))
            {
                return Some("timeout");
            }
        }
        Some("pending")
    }

    async fn save_context(
        &mut self,
        tx: &mut SqliteConnection,
        key: &str,
        id: i64,
        at: i64,
    ) -> Result<()> {
        if let Some(d) = &self.details {
            // seen_at defaults to the local clock, not the sender's.
            sqlx::query("INSERT INTO received_posts(thread,author,post) VALUES(?,?,?)")
                .bind(key)
                .bind(&d.author.id)
                .bind(&d.id)
                .execute(&mut *tx)
                .await?;
        }
        if self.details.is_some() || self.device.is_some() {
            sqlx::query("INSERT INTO message_context_json(id,device,details) VALUES(?,?,?)")
                .bind(id)
                .bind(&self.device)
                .bind(
                    self.details
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()?,
                )
                .execute(&mut *tx)
                .await?;
        }
        if let Some(grant) = self.grant.take() {
            room_text::record(
                tx,
                id,
                at,
                key,
                self.details.as_deref().ok_or(Error::Missing)?,
                grant,
            )
            .await?;
        }
        Ok(())
    }

    async fn save_attachment(&self, tx: &mut SqliteConnection, id: i64, mine: bool) -> Result<()> {
        let Some(item) = &self.transfer else {
            return Ok(());
        };
        sqlx::query("INSERT INTO attachment_json(message_id,uid,data) VALUES(?,?,?)")
            .bind(id)
            .bind(&item.uid)
            .bind(serde_json::to_string(item)?)
            .execute(&mut *tx)
            .await?;
        if mine && let Some(d) = self.details.as_deref() {
            group_jobs::record(tx, id, item, d).await?;
        }
        Ok(())
    }
}

async fn open_thread(tx: &mut SqliteConnection, key: &str, peer: &Peer) -> Result<()> {
    sqlx::query(
        "INSERT INTO conversations(thread,peer_json) VALUES(?1,?2)
        ON CONFLICT(thread) DO UPDATE SET peer_json=excluded.peer_json
        WHERE peer_json IS NOT excluded.peer_json",
    )
    .bind(key)
    .bind(serde_json::to_string(peer)?)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE thread_flags SET hidden=0 WHERE thread=? AND hidden=1")
        .bind(key)
        .execute(&mut *tx)
        .await?;
    Ok(())
}

impl History {
    pub(super) async fn has_received_segment(&self, key: &str, scope: &str) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(
               SELECT 1 FROM message_context c JOIN messages m ON m.id=c.id
               WHERE c.device=? AND m.thread=? AND m.outgoing=0
            )",
        )
        .bind(scope)
        .bind(key)
        .fetch_one(&self.0)
        .await?)
    }

    pub(super) async fn append(
        &self,
        key: &str,
        peer: &Peer,
        packet: u64,
        text: String,
        mine: bool,
        extra: Option<Extra>,
    ) -> Result<Message> {
        self.append_at(key, peer, packet, text, mine, extra, None)
            .await
    }

    /// `at` keeps an offline message's original time (Unix ms).
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn append_at(
        &self,
        key: &str,
        peer: &Peer,
        packet: u64,
        text: String,
        mine: bool,
        extra: Option<Extra>,
        at: Option<i64>,
    ) -> Result<Message> {
        let mut content = Content::prepare(peer, text, extra)?;
        let at = at.unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64
        });
        if !mine && content.transfer.is_none() && content.reference.is_none() {
            content.infer_quote(self, key, peer.native_chat).await?;
        }
        let packet = packet.to_string();
        let status = content.status(mine);
        let mut tx = self.0.begin().await?;
        open_thread(&mut tx, key, peer).await?;
        let id: i64 =
            sqlx::query_scalar("UPDATE message_sequence SET value=value+1 RETURNING value")
                .fetch_one(&mut *tx)
                .await?;
        sqlx::query(
            "INSERT INTO messages(id,thread,packet,body,sent_at,status,outgoing)
             VALUES(?,?,?,?,?,?,?)",
        )
        .bind(id)
        .bind(key)
        .bind(&packet)
        .bind(&content.text)
        .bind(at)
        .bind(status)
        .bind(mine)
        .execute(&mut *tx)
        .await?;

        let visible = if !mine
            && peer.client == Client::Nwt
            && peer.node.is_none()
            && content.transfer.is_none()
            && content.details.is_none()
        {
            promotion::record(&mut tx, id, &content.text).await?
        } else {
            None
        };
        content.save_context(&mut tx, key, id, at).await?;
        content.save_attachment(&mut tx, id, mine).await?;
        let quote = content.save_quote(&mut tx, key, id).await?;
        tx.commit().await?;
        let (text, original_text) = match visible {
            Some(body) => (body, Some(content.text)),
            None => (content.text, None),
        };
        Ok(Message {
            document_id: content.device.as_deref().and_then(DocumentId::parse),
            device: content.device,
            details: content.details,
            recalled: false,
            quote,
            starred: false,
            id,
            packet,
            text,
            original_text,
            at,
            status: status.map(str::to_owned),
            transfer: content.transfer,
        })
    }

    pub(super) async fn finish(&self, id: i64, delivered: bool) -> Result<()> {
        sqlx::query("UPDATE messages SET status=? WHERE id=? AND status='pending'")
            .bind(if delivered { "delivered" } else { "timeout" })
            .bind(id)
            .execute(&self.0)
            .await?;
        Ok(())
    }
}
