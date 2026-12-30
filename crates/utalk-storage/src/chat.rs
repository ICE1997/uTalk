use super::{Error, History, Message, PAGE_SIZE, Page, Result, message};
use serde::{Deserialize, Serialize};
use sqlx::Row;

mod calendar;

pub use utalk_domain::ReplyRef;
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "SearchHit"))]
pub struct Hit {
    pub key: String,
    pub message: Message,
}

#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "SearchFilter", optional_fields = nullable))]
#[serde(default)]
pub struct Search {
    pub query: String,
    pub before: Option<i64>,
    pub files: Option<bool>,
    pub starred: bool,
}

/// Messages one unindexed search call looks at.
pub const SCAN_WINDOW: i64 = 5000;

#[derive(Debug, Default, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SearchPage {
    pub hits: Vec<Hit>,
    /// Pass as `before` to continue; `None` when nothing older remains.
    pub next: Option<i64>,
}

#[derive(Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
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

    /// The hits of [`Self::search_page`] alone.
    ///
    /// A query the trigram index cannot serve (fewer than three characters,
    /// or no index) only looks at the [`SCAN_WINDOW`] messages before
    /// `before`, so fewer than 50 hits does not mean there are no older ones.
    /// Use [`Self::search_page`] to learn where to continue.
    pub async fn search(&self, filter: Search) -> Result<Vec<Hit>> {
        Ok(self.search_page(filter).await?.hits)
    }

    /// Up to 50 hits, newest first, and the `before` cursor of the next call
    /// when older messages remain to be searched.
    pub async fn search_page(&self, filter: Search) -> Result<SearchPage> {
        const HITS: usize = 50;
        let q = filter.query.trim();
        if q.is_empty() && !filter.starred {
            return Ok(SearchPage::default());
        }
        let before = filter.before.unwrap_or(i64::MAX);
        // Trigrams need three characters. Quote FTS operators and always
        // recheck with instr to keep literal substring semantics.
        let indexed = self.1 && q.chars().count() >= 3 && !q.contains('\0') && q.len() <= 512;
        // Without the index every row is a substring test: bound one call to
        // the newest SCAN_WINDOW messages. A starred listing is small already.
        let floor: Option<i64> = if indexed || q.is_empty() {
            None
        } else {
            sqlx::query_scalar(
                "SELECT id FROM messages WHERE id<? ORDER BY id DESC LIMIT 1 OFFSET ?",
            )
            .bind(before)
            .bind(SCAN_WINDOW - 1)
            .fetch_optional(&self.0)
            .await?
        };
        let mut sql = String::from(
            "SELECT * FROM message_details WHERE id<?1 AND id>=?5
        AND (?2 IS NULL OR (data IS NOT NULL)=?2)
        AND (?3=0 OR starred=1)
        AND instr(lower(body),lower(?4))>0 ",
        );
        if indexed {
            sql.push_str("AND id IN (SELECT rowid FROM message_fts WHERE message_fts MATCH ?6) ");
        }
        sql.push_str("ORDER BY id DESC LIMIT 50");
        let mut query = sqlx::query(&sql)
            .bind(before)
            .bind(filter.files)
            .bind(filter.starred)
            .bind(q)
            .bind(floor.unwrap_or(i64::MIN));
        if indexed {
            query = query.bind(format!("\"{}\"", q.replace('"', "\"\"")));
        }
        let hits = query
            .fetch_all(&self.0)
            .await?
            .iter()
            .map(|row| {
                Ok(Hit {
                    key: row.try_get("thread")?,
                    message: message(row)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let next = if hits.len() == HITS {
            hits.last().map(|h| h.message.id)
        } else if let Some(floor) = floor {
            // The window ended before the oldest message.
            sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM messages WHERE id<?)")
                .bind(floor)
                .fetch_one(&self.0)
                .await?
                .then_some(floor)
        } else {
            None
        };
        Ok(SearchPage { hits, next })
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
                "SELECT EXISTS(SELECT 1 FROM outbox WHERE thread=? AND (state='sending' OR (state IN ('waiting','manual') AND (expires_ms IS NULL OR expires_ms>unixepoch()*1000))))"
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
                    AND (status='pending' OR stage IN ('queued','waiting','transferring')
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
                // Clearing the history also clears the address changes, 振屏 and MCP send records in it.
                if through.is_some() {
                    sqlx::query("DELETE FROM relocations WHERE thread=?")
                        .bind(key)
                        .execute(&mut *tx)
                        .await?;
                    sqlx::query("DELETE FROM shakes WHERE thread=?")
                        .bind(key)
                        .execute(&mut *tx)
                        .await?;
                    sqlx::query("DELETE FROM mcp_sends WHERE thread=?")
                        .bind(key)
                        .execute(&mut *tx)
                        .await?;
                }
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

#[cfg(test)]
mod window_tests {
    use crate::{History, Result, SCAN_WINDOW, Search};

    #[tokio::test]
    async fn short_queries_scan_a_bounded_window_and_say_where_to_continue() -> Result<()> {
        let tmp = tempfile::tempdir().unwrap();
        let db = History::open(&tmp.path().join("window.db")).await?;
        sqlx::raw_sql(
            "INSERT INTO conversations(thread,peer_json) VALUES('a','{}');
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<12000)
             INSERT INTO messages(id,thread,packet,body,sent_at)
             SELECT i,'a',i,iif(i IN (3,7000),'hit 好','miss'),i FROM n;",
        )
        .execute(&db.0)
        .await?;
        let search = |before| Search {
            query: "好".into(),
            before,
            ..Default::default()
        };
        let first = db.search_page(search(None)).await?;
        assert!(first.hits.is_empty());
        assert_eq!(first.next, Some(12_001 - SCAN_WINDOW));
        let second = db.search_page(search(first.next)).await?;
        assert_eq!(second.hits.len(), 1);
        assert_eq!(second.hits[0].message.id, 7000);
        assert_eq!(second.next, Some(12_001 - 2 * SCAN_WINDOW));
        let third = db.search_page(search(second.next)).await?;
        assert_eq!(third.hits[0].message.id, 3);
        assert_eq!(third.next, None, "the window reached the oldest message");
        assert!(db.search(search(None)).await?.is_empty());
        db.close().await;
        Ok(())
    }
}
