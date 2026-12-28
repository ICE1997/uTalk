//! Project stored message rows and advance read markers by logical message.
use crate::{History, Message, PAGE_SIZE, Page, ReplyRef, Result, Thread};
use sqlx::{Row, sqlite::SqliteRow};
use utalk_domain::Transfer;
use utalk_domain::{DocumentId, rooms::Details};

pub(super) fn native_sent(details: Option<&Details>) -> bool {
    details.is_some_and(|d| d.deliveries.iter().any(|r| r.status == "sent"))
}

pub(super) fn message(row: &SqliteRow) -> Result<Message> {
    let details = row
        .try_get::<Option<&str>, _>("details")?
        .map(serde_json::from_str)
        .transpose()?;
    let transfer: Option<Box<Transfer>> = row
        .try_get::<Option<&str>, _>("data")?
        .map(serde_json::from_str)
        .transpose()?;
    let status = if native_sent(details.as_deref())
        || (details.is_none()
            && transfer
                .as_deref()
                .is_some_and(Transfer::image_sent_without_download))
    {
        Some("sent".into())
    } else {
        row.try_get("status")?
    };
    let device: Option<String> = row.try_get("device")?;
    Ok(Message {
        document_id: device.as_deref().and_then(DocumentId::parse),
        device,
        recalled: row.try_get("recalled")?,
        details,
        id: row.try_get("id")?,
        packet: row.try_get("packet")?,
        text: row.try_get("body")?,
        original_text: row.try_get("original_text")?,
        starred: row.try_get("starred")?,
        quote: if let Some(excerpt) = row.try_get("excerpt")? {
            Some(ReplyRef {
                target: row.try_get("target")?,
                mine: row.try_get("mine")?,
                excerpt,
            })
        } else {
            None
        },
        at: row.try_get("sent_at")?,
        status,
        transfer,
    })
}

impl History {
    pub async fn threads(&self) -> Result<Vec<Thread>> {
        let rows = sqlx::query(
            "SELECT m.*, c.peer_json,coalesce(f.hidden,0) AS hidden,
            (SELECT count(DISTINCT u.unit) FROM incoming_units u WHERE u.thread=c.thread
               AND u.id>c.read_through) AS unread,
            (SELECT min(u.id) FROM messages u WHERE u.thread=c.thread AND u.status IS NULL AND u.id>c.read_through) AS first_unread,
            EXISTS(SELECT 1 FROM messages u JOIN message_context x ON x.id=u.id
                JOIN message_mentions j ON j.message_id=u.id
                WHERE u.thread=c.thread AND u.status IS NULL AND u.id>c.read_through AND x.recalled=0
                AND j.member=coalesce(
                    (SELECT json_extract(r.data,'$.me') FROM rooms r WHERE r.id=substr(u.thread,6)),
                    (SELECT device FROM installation WHERE singleton=1))) AS mentioned
            FROM conversations c JOIN message_details m ON m.id=(
                SELECT max(id) FROM messages t WHERE t.thread=c.thread
            ) LEFT JOIN thread_flags f ON f.thread=c.thread ORDER BY m.id DESC",
        )
        .fetch_all(&self.0)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(Thread {
                    key: row.try_get("thread")?,
                    peer: serde_json::from_str(row.try_get("peer_json")?)?,
                    last: message(row)?,
                    unread: row.try_get("unread")?,
                    first_unread: row.try_get("first_unread")?,
                    mentioned: row.try_get("mentioned")?,
                    hidden: row.try_get("hidden")?,
                })
            })
            .collect()
    }

    pub async fn page(&self, key: &str, before: Option<i64>, query: &str) -> Result<Page> {
        // instr treats %, _ and quotes literally, including in Chinese text.
        let rows = sqlx::query(
            "SELECT * FROM message_details
            WHERE thread=?1 AND id<?2 AND (?3='' OR instr(lower(body),lower(?3))>0)
            ORDER BY id DESC LIMIT ?4",
        )
        .bind(key)
        .bind(before.unwrap_or(i64::MAX))
        .bind(query.trim())
        .bind(PAGE_SIZE + 1)
        .fetch_all(&self.0)
        .await?;
        let messages = rows
            .iter()
            .take(PAGE_SIZE as usize)
            .rev()
            .map(message)
            .collect::<Result<_>>()?;
        Ok(Page {
            messages,
            more: rows.len() > PAGE_SIZE as usize,
        })
    }

    pub async fn unread_total(&self) -> Result<i64> {
        Ok(sqlx::query_scalar(
            "SELECT coalesce(sum((SELECT count(DISTINCT m.unit) FROM incoming_units m WHERE m.thread=c.thread
             AND m.id>c.read_through)),0) FROM conversations c",
        )
        .fetch_one(&self.0)
        .await?)
    }

    pub async fn mark_unread(&self, key: &str) -> Result<Option<i64>> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let id: Option<i64> = sqlx::query_scalar(
            "SELECT min(id) FROM incoming_units WHERE thread=?1 AND unit=(
                SELECT unit FROM incoming_units WHERE thread=?1 ORDER BY id DESC LIMIT 1)",
        )
        .bind(key)
        .fetch_one(&mut *tx)
        .await?;
        if let Some(id) = id {
            sqlx::query("UPDATE conversations SET read_through=min(read_through,?) WHERE thread=?")
                .bind(id - 1)
                .bind(key)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(id)
    }

    // Do not decrement the badge until the last segment is visible.
    pub async fn mark_read(&self, key: &str, through: i64) -> Result<i64> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM (
               SELECT m.unit FROM incoming_units m JOIN conversations c ON c.thread=m.thread
               WHERE m.thread=?1 AND m.id>c.read_through GROUP BY m.unit HAVING max(m.id)<=?2
             )",
        )
        .bind(key)
        .bind(through)
        .fetch_one(&mut *tx)
        .await?;
        let result = sqlx::query(
            "UPDATE conversations SET read_through=?2
            WHERE thread=?1 AND read_through<?2 AND EXISTS (SELECT 1 FROM messages WHERE id=?2 AND thread=?1)",
        )
        .bind(key)
        .bind(through)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(if result.rows_affected() == 0 {
            0
        } else {
            count
        })
    }
}
