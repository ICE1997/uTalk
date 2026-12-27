use super::{Error, History, Message, PAGE_SIZE, Page, Result, message};
use serde::{Deserialize, Serialize};
use sqlx::Row;

mod calendar;

pub use utalk_domain::ReplyRef;
#[derive(Debug, Serialize)]
pub struct Hit {
    pub key: String,
    pub message: Message,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Search {
    pub query: String,
    pub before: Option<i64>,
    pub files: Option<bool>,
    pub starred: bool,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum Change {
    Star { ids: Vec<i64>, value: bool },
    Delete { ids: Vec<i64> },
    Clear { through: i64 },
    Hide { through: i64 },
    Mute { value: bool },
}

impl History {
    pub fn indexed(&self) -> bool {
        self.1
    }

    pub async fn search(&self, filter: Search) -> Result<Vec<Hit>> {
        let q = filter.query.trim();
        if q.is_empty() && !filter.starred {
            return Ok(vec![]);
        }
        // Trigrams need three characters. Quote FTS operators and always
        // recheck with instr to keep literal substring semantics.
        let indexed = self.1 && q.chars().count() >= 3 && !q.contains('\0') && q.len() <= 512;
        let mut sql = String::from(
            "SELECT * FROM message_details WHERE id<?1
        AND (?2 IS NULL OR (data IS NOT NULL)=?2)
        AND (?3=0 OR starred=1)
        AND instr(lower(body),lower(?4))>0 ",
        );
        if indexed {
            sql.push_str("AND id IN (SELECT rowid FROM message_fts WHERE message_fts MATCH ?5) ");
        }
        sql.push_str("ORDER BY id DESC LIMIT 50");
        let mut query = sqlx::query(&sql)
            .bind(filter.before.unwrap_or(i64::MAX))
            .bind(filter.files)
            .bind(filter.starred)
            .bind(q);
        if indexed {
            query = query.bind(format!("\"{}\"", q.replace('"', "\"\"")));
        }
        query
            .fetch_all(&self.0)
            .await?
            .iter()
            .map(|row| {
                Ok(Hit {
                    key: row.try_get("thread")?,
                    message: message(row)?,
                })
            })
            .collect()
    }

    pub async fn get_message(&self, key: &str, id: i64) -> Result<Message> {
        let row = sqlx::query("SELECT * FROM message_details WHERE thread=? AND id=?")
            .bind(key)
            .bind(id)
            .fetch_optional(&self.0)
            .await?
            .ok_or(Error::Missing)?;
        message(&row)
    }

    pub async fn around(&self, key: &str, id: i64) -> Result<Page> {
        let rows=sqlx::query("SELECT * FROM (SELECT * FROM message_details WHERE thread=?1 AND id<=?2 ORDER BY id DESC LIMIT 26)
            UNION ALL SELECT * FROM (SELECT * FROM message_details WHERE thread=?1 AND id>?2 ORDER BY id LIMIT 25) ORDER BY id")
            .bind(key).bind(id).fetch_all(&self.0).await?;
        let mut messages = rows.iter().map(message).collect::<Result<Vec<_>>>()?;
        let position = messages
            .iter()
            .position(|m| m.id == id)
            .ok_or(Error::Missing)?;
        let more = position == 25;
        if more {
            messages.remove(0);
        }
        Ok(Page { messages, more })
    }

    pub async fn muted(&self) -> Result<Vec<String>> {
        Ok(
            sqlx::query_scalar("SELECT thread FROM thread_flags WHERE muted=1")
                .fetch_all(&self.0)
                .await?,
        )
    }
    pub async fn is_muted(&self, key: &str) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM thread_flags WHERE thread=? AND muted=1)",
        )
        .bind(key)
        .fetch_one(&self.0)
        .await?)
    }

    pub async fn change(&self, key: &str, change: Change) -> Result<()> {
        self.change_with_destinations(key, change).await.map(drop)
    }

    /// Resolve affected recipients in the deletion transaction, before
    /// message IDs lose their thread association. Return only after commit.
    pub async fn change_with_destinations(&self, key: &str, change: Change) -> Result<Vec<String>> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let mut destinations = vec![];
        if matches!(change, Change::Hide { .. } | Change::Clear { .. })
            && sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM outbox WHERE thread=? AND (state='sending' OR (state IN ('waiting','manual') AND (expires IS NULL OR expires>unixepoch()))))"
            ).bind(key).fetch_one(&mut *tx).await?
        {
            return Err(Error::PendingTexts);
        }
        match change {
            Change::Mute { value } => {
                sqlx::query("INSERT INTO thread_flags(thread,muted) VALUES(?,?) ON CONFLICT(thread) DO UPDATE SET muted=excluded.muted").bind(key).bind(value).execute(&mut *tx).await?;
            }
            Change::Hide { through } => {
                // Do not hide a message received after the confirmation opened.
                sqlx::query(
                    "INSERT INTO thread_flags(thread,hidden) VALUES(?1,1)
                ON CONFLICT(thread) DO UPDATE SET hidden=1",
                )
                .bind(key)
                .execute(&mut *tx)
                .await?;
                sqlx::query("UPDATE thread_flags SET hidden=0 WHERE thread=?1 AND EXISTS(SELECT 1 FROM messages WHERE thread=?1 AND id>?2)")
                .bind(key).bind(through).execute(&mut *tx).await?;
                sqlx::query("UPDATE conversations SET read_through=max(read_through,?2) WHERE thread=?1 AND EXISTS(SELECT 1 FROM messages WHERE thread=?1 AND id=?2)")
                .bind(key).bind(through).execute(&mut *tx).await?;
            }
            Change::Star { ids, value } => {
                if ids.is_empty() || ids.len() > 100 {
                    return Err(Error::Missing);
                }
                for id in ids {
                    let sql = if value {
                        "INSERT OR IGNORE INTO bookmarks(id) SELECT id FROM messages WHERE thread=?1 AND id=?2"
                    } else {
                        "DELETE FROM bookmarks WHERE id IN (SELECT id FROM messages WHERE thread=?1 AND id=?2)"
                    };
                    sqlx::query(sql)
                        .bind(key)
                        .bind(id)
                        .execute(&mut *tx)
                        .await?;
                }
            }
            change @ (Change::Delete { .. } | Change::Clear { .. }) => {
                let (ids, through) = match change {
                    Change::Delete { ids } if !ids.is_empty() && ids.len() <= 100 => {
                        (Some(serde_json::to_string(&ids)?), None)
                    }
                    Change::Clear { through } => (None, Some(through)),
                    _ => return Err(Error::Missing),
                };
                let predicate = "thread=?1 AND (id<=?2 OR id IN (SELECT value FROM json_each(?3)))";
                let blocked:bool=sqlx::query_scalar(&format!("SELECT EXISTS(SELECT 1 FROM message_details WHERE {predicate}
                    AND (status='pending' OR json_extract(data,'$.stage') IN ('queued','waiting','transferring')
                    OR EXISTS(SELECT 1 FROM room_text_jobs j WHERE j.message_id=message_details.id AND j.claim IS NOT NULL)))"))
                    .bind(key).bind(through).bind(&ids).fetch_one(&mut *tx).await?;
                if blocked {
                    return Err(Error::Active);
                }
                destinations = sqlx::query_scalar(&format!(
                    "SELECT DISTINCT o.thread FROM outbox_forwards f JOIN outbox o ON o.id=f.id
                     WHERE f.source IN (SELECT id FROM messages WHERE {predicate})
                       AND o.state IN ('waiting','manual','failed')"
                ))
                .bind(key)
                .bind(through)
                .bind(&ids)
                .fetch_all(&mut *tx)
                .await?;
                sqlx::query(&format!("DELETE FROM messages WHERE {predicate}"))
                    .bind(key)
                    .bind(through)
                    .bind(ids)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        Ok(destinations)
    }

    /// A recall keeps the original local ID and can span several segments.
    pub async fn recalled_destinations(&self, ids: &[i64]) -> Result<Vec<String>> {
        Ok(sqlx::query_scalar(
            "SELECT DISTINCT o.thread FROM outbox_forwards f JOIN outbox o ON o.id=f.id
             WHERE f.source IN (SELECT value FROM json_each(?)) AND o.state='changed'",
        )
        .bind(serde_json::to_string(ids)?)
        .fetch_all(&self.0)
        .await?)
    }

    pub async fn export_page(
        &self,
        key: &str,
        from: i64,
        until: i64,
        after: i64,
        through: i64,
    ) -> Result<Vec<Message>> {
        let rows=sqlx::query("SELECT * FROM message_details WHERE thread=? AND sent_at>=? AND sent_at<? AND id>? AND id<=? ORDER BY id LIMIT ?")
            .bind(key).bind(from).bind(until).bind(after).bind(through).bind(PAGE_SIZE).fetch_all(&self.0).await?;
        rows.iter().map(message).collect()
    }
}
