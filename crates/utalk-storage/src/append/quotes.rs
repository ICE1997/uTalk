//! Resolve quoted text conservatively. Ambiguous snippets stay visible.
use super::Content;
use crate::{History, ReplyRef, Result};
use sqlx::SqliteConnection;
use utalk_domain::{Quote, rooms::Snippet};

impl Content {
    pub(super) async fn infer_quote(
        &mut self,
        db: &History,
        thread: &str,
        native_chat: bool,
    ) -> Result<()> {
        let Some((line, body)) = self.text.split_once('\n') else {
            return Ok(());
        };
        if body.trim().is_empty() {
            return Ok(());
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(details) = &mut self.details
            && thread.starts_with("room:nwt:")
            && let Some((name, snippet)) = line
                .strip_prefix('「')
                .and_then(|l| l.strip_suffix('」'))
                .and_then(|s| s.split_once('：'))
            && (1..=120).contains(&snippet.chars().count())
        {
            let rows: Vec<(String, String)> = sqlx::query_as(
                "SELECT json_extract(x.details,'$.id'),json_extract(x.details,'$.author.id')
                 FROM messages m JOIN message_context x ON x.id=m.id
                 WHERE m.thread=? AND x.recalled=0 AND json_extract(x.details,'$.author.nick')=?
                   AND substr(replace(replace(m.body,char(13),' '),char(10),' '),1,120)=?
                 LIMIT 2",
            )
            .bind(thread)
            .bind(name)
            .bind(snippet)
            .fetch_all(&db.0)
            .await?;
            if let [(id, author)] = rows.as_slice() {
                details.reply = Some(Snippet {
                    id: id.clone(),
                    author: author.clone(),
                    name: name.into(),
                    excerpt: snippet.into(),
                });
                self.text = body.into();
            }
        } else if native_chat
            && self.details.is_none()
            && let Some(snippet) = line.strip_prefix("> ")
            && (1..=120).contains(&snippet.chars().count())
        {
            let rows: Vec<(i64, String, bool)> = sqlx::query_as(
                "SELECT id,packet,outgoing FROM message_details
                 WHERE thread=? AND recalled=0
                   AND substr(replace(replace(body,char(13),' '),char(10),' '),1,120)=?
                 LIMIT 2",
            )
            .bind(thread)
            .bind(snippet)
            .fetch_all(&db.0)
            .await?;
            if let [(id, n, mine)] = rows.as_slice()
                && let Ok(packet) = n.parse()
            {
                self.reference = Some(Quote {
                    local: Some(*id),
                    packet,
                    mine: *mine,
                    excerpt: snippet.into(),
                });
                self.text = body.into();
            }
        }
        Ok(())
    }

    pub(super) async fn save_quote(
        &mut self,
        tx: &mut SqliteConnection,
        key: &str,
        id: i64,
    ) -> Result<Option<ReplyRef>> {
        let reply = if let Some(q) = self.details.as_ref().and_then(|d| d.reply.as_ref()) {
            let target = sqlx::query_scalar(
                "SELECT id FROM message_details
                 WHERE thread=? AND id<? AND json_extract(details,'$.id')=?
                   AND json_extract(details,'$.author.id')=? AND recalled=0
                   AND substr(replace(replace(body,char(13),' '),char(10),' '),1,120)=?",
            )
            .bind(key)
            .bind(id)
            .bind(&q.id)
            .bind(&q.author)
            .bind(&q.excerpt)
            .fetch_optional(&mut *tx)
            .await?;
            let me: String = sqlx::query_scalar("SELECT device FROM installation")
                .fetch_one(&mut *tx)
                .await?;
            ReplyRef {
                target,
                mine: q.author == me,
                excerpt: q.excerpt.clone(),
            }
        } else if let Some(q) = self.reference.take() {
            let target = sqlx::query_scalar(
                "SELECT id FROM message_details
                 WHERE thread=? AND packet=? AND outgoing=? AND id<? AND (?5 IS NULL OR id=?5)
                   AND substr(replace(replace(body,char(13),' '),char(10),' '),1,120)=?6
                 ORDER BY id DESC LIMIT 1",
            )
            .bind(key)
            .bind(q.packet.to_string())
            .bind(q.mine)
            .bind(id)
            .bind(q.local)
            .bind(&q.excerpt)
            .fetch_optional(&mut *tx)
            .await?;
            ReplyRef {
                target,
                mine: q.mine,
                excerpt: q.excerpt,
            }
        } else {
            return Ok(None);
        };
        sqlx::query("INSERT INTO replies(id,target,mine,excerpt) VALUES(?,?,?,?)")
            .bind(id)
            .bind(reply.target)
            .bind(reply.mine)
            .bind(&reply.excerpt)
            .execute(&mut *tx)
            .await?;
        Ok(Some(reply))
    }
}
