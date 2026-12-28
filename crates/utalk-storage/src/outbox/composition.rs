//! 一次提交的分段按原顺序一起入队。只有新版能认领包含引用或图片的任务。
use super::{
    QueuedInline, SubmissionMode,
    attachments::{snapshot_name, store_snapshot},
    inline,
    recipient::{file_identity, ready_text_target, text_identity, validate_text},
};
use crate::{Error, History, Result};
use sqlx::SqliteConnection;
use utalk_domain::{FileSnapshot, Peer, Quote};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Text {
        text: String,
        reply: Option<i64>,
    },
    Rich {
        parts: Vec<QueuedInline>,
        reply: Option<i64>,
    },
    File(FileSnapshot),
}

struct Preview {
    body: String,
    reply: Option<i64>,
    images: i64,
    text_chars: usize,
}

fn prepare(entries: &[Entry]) -> Result<Vec<Preview>> {
    if entries.is_empty() || entries.len() > super::MAX_PENDING {
        return Err(Error::InvalidPending);
    }
    let mut previews = Vec::with_capacity(entries.len());
    let (mut segments, mut attachments, mut pasted) = (0, 0, 0);
    for entry in entries {
        let (body, reply, images, text_chars) = match entry {
            Entry::Text { text, reply } => {
                validate_text(text)?;
                segments += 1;
                (text.clone(), *reply, 0, text.chars().count())
            }
            Entry::Rich { parts, reply } => {
                let (body, images, text_chars) =
                    inline::preview(parts, reply.is_some(), &mut pasted)?;
                segments += parts.len();
                attachments += images;
                (body, *reply, images, text_chars)
            }
            Entry::File(file) => {
                segments += 1;
                attachments += 1;
                (snapshot_name(file)?.to_owned(), None, 0, 0)
            }
        };
        if segments > 65 || attachments > 32 {
            return Err(Error::InvalidPending);
        }
        previews.push(Preview {
            body,
            reply,
            images,
            text_chars,
        });
    }
    Ok(previews)
}

// 原生单聊引用按 Quote::plain 的 “> 摘要\n” 计入正文。编辑器使用相同的上限。
pub(super) fn native_reply_limit(original: &str) -> usize {
    4096 - Quote::excerpt(original).chars().count() - 3
}

/// 内网通把引用写到第一段文字前，整条图文共享字数上限。
pub(super) async fn validate_native_body(
    db: &mut SqliteConnection,
    key: &str,
    reply: Option<i64>,
    text_chars: usize,
) -> Result<()> {
    let limit = if let Some(id) = reply {
        let original: String = sqlx::query_scalar(
            "SELECT body FROM message_details WHERE thread=? AND id=? AND recalled=0",
        )
        .bind(key)
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or(Error::Missing)?;
        native_reply_limit(&original)
    } else {
        4096
    };
    if text_chars > limit {
        return Err(Error::InvalidPending);
    }
    Ok(())
}

async fn valid_reply(db: &mut SqliteConnection, key: &str, reply: Option<i64>) -> Result<bool> {
    let Some(id) = reply else { return Ok(true) };
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM message_details WHERE thread=? AND id=? AND recalled=0)",
    )
    .bind(key)
    .bind(id)
    .fetch_one(db)
    .await?)
}

impl History {
    pub async fn schedule_composition(
        &self,
        key: &str,
        peer: &Peer,
        entries: &[Entry],
    ) -> Result<Vec<i64>> {
        self.insert_composition(key, peer, entries, None).await
    }

    /// Each forwarded item refers to one source message or to all messages
    /// in a merged transcript. Validate them under the same lock as insertion.
    pub async fn schedule_forward(
        &self,
        key: &str,
        peer: &Peer,
        entries: &[Entry],
        source: &str,
        origins: &[Vec<i64>],
    ) -> Result<Vec<i64>> {
        if key == source
            || origins.len() != entries.len()
            || origins.iter().any(|ids| !(1..=20).contains(&ids.len()))
        {
            return Err(Error::InvalidPending);
        }
        self.insert_composition(key, peer, entries, Some((source, origins)))
            .await
    }

    async fn insert_composition(
        &self,
        key: &str,
        peer: &Peer,
        entries: &[Entry],
        forward: Option<(&str, &[Vec<i64>])>,
    ) -> Result<Vec<i64>> {
        let target = text_identity(key, peer)?.ok_or(Error::InvalidPending)?;
        let content = format!("content:{target}");
        let previews = prepare(entries)?;
        let media = entries
            .iter()
            .any(|entry| !matches!(entry, Entry::Text { .. }));
        let files = if media {
            Some(file_identity(key, peer)?)
        } else {
            None
        };

        let mut tx = self.reserve_outbox(key, entries.len()).await?;
        let expires: Option<i64> = if media {
            Some(
                sqlx::query_scalar("SELECT (unixepoch()+86400)*1000")
                    .fetch_one(&mut *tx)
                    .await?,
            )
        } else {
            None
        };
        let mut ids = Vec::with_capacity(entries.len());
        for (entry, preview) in entries.iter().zip(previews) {
            let Preview {
                body,
                reply,
                images,
                text_chars,
            } = preview;
            // 离线时 native_chat 可能为 false，按已验证的设备身份区分内网通与签名消息。
            if peer.fingerprint.is_none() {
                validate_native_body(&mut tx, key, reply, text_chars).await?;
            } else if !valid_reply(&mut tx, key, reply).await? {
                return Err(Error::Missing);
            }
            let identity = match entry {
                Entry::File(_) => files.as_deref().ok_or(Error::InvalidPending)?,
                Entry::Text { reply: None, .. } => &target,
                _ => &content,
            };
            let id: i64 = sqlx::query_scalar(
                "INSERT INTO outbox(thread,identity,body,state,expires_ms) VALUES(?,?,?,'waiting',?) RETURNING id",
            )
            .bind(key).bind(identity).bind(body).bind(expires)
            .fetch_one(&mut *tx).await?;
            if let Some((source, origins)) = forward {
                for original in &origins[ids.len()] {
                    let linked = sqlx::query(
                        "INSERT OR IGNORE INTO outbox_forwards(id,source)
                         SELECT ?,id FROM message_details WHERE thread=? AND id=? AND recalled=0",
                    )
                    .bind(id)
                    .bind(source)
                    .bind(original)
                    .execute(&mut *tx)
                    .await?;
                    if linked.rows_affected() != 1 {
                        return Err(Error::Missing);
                    }
                }
            }
            if let Entry::File(file) = entry {
                store_snapshot(&mut tx, id, file, true).await?;
            } else if reply.is_some() || images > 0 {
                sqlx::query("INSERT INTO outbox_content(id,reply,images) VALUES(?,?,?)")
                    .bind(id)
                    .bind(reply)
                    .bind(images)
                    .execute(&mut *tx)
                    .await?;
                if let Entry::Rich { parts, .. } = entry {
                    inline::store(&mut tx, id, parts).await?;
                }
            }
            ids.push(id);
        }
        tx.commit().await?;
        Ok(ids)
    }

    pub async fn claim_content(
        &self,
        key: &str,
        peer: &Peer,
        id: i64,
        mode: SubmissionMode,
    ) -> Result<Option<Entry>> {
        let Some(target) = ready_text_target(key, peer)? else {
            return Ok(None);
        };
        let images_ready = peer.fingerprint.is_some() || peer.native_file_port.is_some();
        let mut tx = self.0.begin().await?;
        let body = sqlx::query_scalar::<_, String>(
            "UPDATE outbox SET state='sending' WHERE id=?1 AND thread=?2 AND identity=?3
             AND (expires_ms IS NULL OR expires_ms>unixepoch()*1000)
             AND (state='waiting' OR (?4 AND state IN ('manual','failed')))
             AND EXISTS(SELECT 1 FROM outbox_content WHERE id=?1 AND (images=0 OR ?5))
             RETURNING body",
        )
        .bind(id)
        .bind(key)
        .bind(format!("content:{target}"))
        .bind(mode == SubmissionMode::Manual)
        .bind(images_ready)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(text) = body else { return Ok(None) };
        let (reply, images): (Option<i64>, i64) =
            sqlx::query_as("SELECT reply,images FROM outbox_content WHERE id=?")
                .bind(id)
                .fetch_one(&mut *tx)
                .await?;

        // 认领仍要复核同一会话中的原消息，不依赖此前的列表和状态快照。
        if !valid_reply(&mut tx, key, reply).await? {
            sqlx::query("UPDATE outbox SET state='changed' WHERE id=?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return Ok(None);
        }
        let entry = if images == 0 {
            Entry::Text { text, reply }
        } else {
            let parts = inline::load(&mut tx, id).await?;
            if parts.is_empty() {
                return Err(Error::InvalidPending);
            }
            Entry::Rich { parts, reply }
        };
        tx.commit().await?;
        Ok(Some(entry))
    }
}
