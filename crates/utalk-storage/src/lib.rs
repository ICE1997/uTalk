//! SQLite history shared by the Tauri event writer and read commands.
//! IDs on the wire can repeat and need not fit a JS integer. Only local row
//! IDs are used as pagination cursors, read markers and delivery update keys.
use serde::Serialize;
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow},
};
use std::{
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use thiserror::Error;
use utalk_core::{Peer, Stage, Transfer};

mod archive;
mod directory;
mod mcp_peers;
pub use archive::MAX_ARCHIVE;
pub use directory::{AddressCard, DirectoryEntry};
mod chat;
use chat::Extra;
pub use chat::{Change, Hit, ReplyRef, Search};
mod files;
pub mod group_jobs;
pub mod mcp;
pub mod outbox;
pub mod personal;
pub mod room_text;
mod rooms;
pub use files::{FileFilter, FileStatus};
pub mod journal;
mod preferences;
mod relocation;
pub use relocation::Relocated;
mod promotion;
pub use preferences::Profile;
pub const PAGE_SIZE: i64 = 50;

#[derive(Debug, Error)]
pub enum Error {
    #[error("传输设置超出范围")]
    InvalidLimits,
    #[error("分类限 1–24 字，常用语限 1–1000 字，最多保存 200 条")]
    InvalidPhrase,
    #[error("请选择未来的提醒时间")]
    InvalidReminder,
    #[error("备份版本或设备不匹配，请使用本机本次安装生成的备份")]
    Archive,
    #[error("备份数据超过 128 MiB")]
    ArchiveSize,
    #[error("历史数据库错误：{0}")]
    Database(#[from] sqlx::Error),
    #[error("无法读写联系人信息：{0}")]
    Metadata(#[from] serde_json::Error),
    #[error("收到未知会话的消息")]
    NoPeer,
    #[error("备注和分组最多各 32 个字符，不能含控制字符")]
    InvalidProfile,
    #[error("地址、设备标识或原会话已变化，请重新核对两端名片")]
    Relocation,
    #[error(
        "名单须含有效且不重复的 IPv4、姓名和可选的三级部门。单次限 2048 人，通讯录限 16384 人。"
    )]
    InvalidCard,
    #[error("待发送消息过长、队列已满或设备标识无效")]
    InvalidPending,
    #[error("还有待发送消息或附件，请在待发送中心处理或等待传输完成")]
    PendingTexts,
    #[error("还有待发送的群附件，请先在群消息的成员回执中取消补发或等待传输完成")]
    PendingGroup,
    #[error("消息不存在或已删除")]
    Missing,
    #[error("请先处理待确认消息和未结束的文件传输")]
    Active,
}
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Serialize)]
pub struct Message {
    pub device: Option<String>,
    pub details: Option<Box<utalk_core::rooms::Details>>,
    pub recalled: bool,
    pub id: i64,
    pub packet: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_text: Option<String>,
    pub starred: bool,
    pub quote: Option<ReplyRef>,
    pub at: i64,
    pub status: Option<String>,
    pub transfer: Option<Box<Transfer>>,
}

#[derive(Debug, Serialize)]
pub struct TransferRecord {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<utalk_core::rooms::Details>,
    pub id: i64,
    pub key: String,
    pub at: i64,
    pub item: Transfer,
}

#[derive(Debug, Clone, Serialize)]
pub struct Thread {
    pub key: String,
    pub peer: Peer,
    pub last: Message,
    pub unread: i64,
    pub first_unread: Option<i64>,
    pub mentioned: bool,
    pub hidden: bool,
}

#[derive(Debug, Serialize)]
pub struct Page {
    pub messages: Vec<Message>,
    pub more: bool,
}

#[derive(Clone)]
pub struct History(SqlitePool, bool);

fn native_sent(details: Option<&utalk_core::rooms::Details>) -> bool {
    details.is_some_and(|d| d.deliveries.iter().any(|r| r.status == "sent"))
}
fn message(row: &SqliteRow) -> Result<Message> {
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
    Ok(Message {
        device: row.try_get("device")?,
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
    pub async fn open(path: &Path) -> Result<Self> {
        let opts = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(Duration::from_secs(5));
        let db = SqlitePoolOptions::new()
            .max_connections(3)
            .connect_with(opts)
            .await?;
        let mut tx = db.begin().await?;
        let existing_directory: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='nwt_contacts')",
        )
        .fetch_one(&mut *tx)
        .await?;
        let existing_promotions: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='nwt_promotion')"
        ).fetch_one(&mut *tx).await?;
        sqlx::raw_sql(include_str!("schema.sql"))
            .execute(&mut *tx)
            .await?;
        if !existing_promotions {
            promotion::rebuild(&mut tx).await?;
        }
        if !existing_directory {
            directory::from_old_chats(&mut tx).await?;
        }
        let fts: bool = sqlx::query_scalar("SELECT sqlite_compileoption_used('ENABLE_FTS5')")
            .fetch_one(&mut *tx)
            .await?;
        if fts
            && !sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='message_fts')",
            )
            .fetch_one(&mut *tx)
            .await?
        {
            sqlx::raw_sql(include_str!("search.sql"))
                .execute(&mut *tx)
                .await?;
        }
        if fts {
            sqlx::raw_sql(
                "CREATE TRIGGER IF NOT EXISTS search_edit AFTER UPDATE OF body ON messages BEGIN
                INSERT INTO message_fts(message_fts,rowid,body) VALUES('delete',old.id,old.body);
                INSERT INTO message_fts(rowid,body) VALUES(new.id,new.body);
            END;",
            )
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query("INSERT OR IGNORE INTO installation VALUES(1,?)")
            .bind(utalk_core::rooms::new_id())
            .execute(&mut *tx)
            .await?;
        group_jobs::recover(&mut tx).await?;
        room_text::recover(&mut tx).await?;
        sqlx::query("UPDATE message_context SET details=replace(details,'\"status\":\"pending\"','\"status\":\"failed\"') WHERE id IN (SELECT id FROM messages WHERE status='pending')").execute(&mut *tx).await?;
        if !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('outbox') WHERE name='expires')",
        )
        .fetch_one(&mut *tx)
        .await?
        {
            sqlx::query("ALTER TABLE outbox ADD COLUMN expires INTEGER")
                .execute(&mut *tx)
                .await?;
        }
        // An MCP send's authorization lives only in the originating run.
        // Preserve desktop intent and never replay an ambiguous handoff.
        sqlx::query(
            "DELETE FROM outbox WHERE state='waiting' AND id IN (SELECT id FROM outbox_mcp)",
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE outbox SET state='unknown' WHERE state='sending'")
            .execute(&mut *tx)
            .await?;
        // No outstanding UDP requests survive an application restart.
        sqlx::query("UPDATE messages SET status='timeout' WHERE status='pending'")
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE attachments SET data=json_set(data,'$.stage','cancelled','$.interrupted',json('true'),'$.paused',json('false'),'$.bps',0)
            WHERE json_extract(data,'$.stage') IN ('queued','waiting','transferring')",
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Self(db, fts))
    }
    pub async fn close(&self) {
        self.0.close().await;
    }

    pub async fn threads(&self) -> Result<Vec<Thread>> {
        let rows = sqlx::query(
            "SELECT m.*, c.peer_json,coalesce(f.hidden,0) AS hidden,
            (SELECT count(DISTINCT u.unit) FROM incoming_units u WHERE u.thread=c.thread
               AND u.id>c.read_through) AS unread,
            (SELECT min(u.id) FROM messages u WHERE u.thread=c.thread AND u.status IS NULL AND u.id>c.read_through) AS first_unread,
            EXISTS(SELECT 1 FROM messages u JOIN message_context x ON x.id=u.id JOIN json_each(x.details,'$.mentions') j
                WHERE u.thread=c.thread AND u.status IS NULL AND u.id>c.read_through AND x.recalled=0
                AND j.type='text' AND j.value=coalesce(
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

    async fn append(
        &self,
        key: &str,
        peer: &Peer,
        packet: u64,
        text: String,
        mine: bool,
        extra: Option<Extra>,
    ) -> Result<Message> {
        let mut details = None;
        let mut text_grant = None;
        let mut device = peer.node.clone();
        let mut text = text;
        let (transfer, mut reference) = match extra {
            Some(Extra::RoomText(data, grant)) => {
                details = Some(data);
                text_grant = Some(grant);
                (None, None)
            }
            Some(Extra::Room(data, file)) => {
                details = Some(data);
                (file, None)
            }
            Some(Extra::File(file)) => {
                if file.file.image
                    && peer.native_chat
                    && peer.fingerprint.is_none()
                    && let (Some(uid), Some(doc)) = (&peer.nwt_uid, &file.classic_document)
                {
                    device = Some(format!("nwt:{uid}:{doc}"));
                }
                (Some(file), None)
            }
            Some(Extra::Classic(scope, quote)) => {
                device = Some(scope);
                (None, quote)
            }
            Some(Extra::Quote(quote)) => (None, Some(quote)),
            None => (None, None),
        };
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        // Infer a readable Classic quote only when its prefix resolves uniquely
        // to local history. Ambiguous and unfamiliar formats stay verbatim.
        if !mine
            && transfer.is_none()
            && reference.is_none()
            && let Some((line, body)) = text.split_once('\n')
            && !body.trim().is_empty()
        {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if let Some(d) = details.as_mut()
                && key.starts_with("room:nwt:")
                && let Some((name, snippet)) = line
                    .strip_prefix('「')
                    .and_then(|l| l.strip_suffix('」'))
                    .and_then(|s| s.split_once('：'))
                && (1..=120).contains(&snippet.chars().count())
            {
                let rows:Vec<(String,String)>=sqlx::query_as("SELECT json_extract(x.details,'$.id'),json_extract(x.details,'$.author.id') FROM messages m JOIN message_context x ON x.id=m.id WHERE m.thread=? AND x.recalled=0 AND json_extract(x.details,'$.author.nick')=? AND substr(replace(replace(m.body,char(13),' '),char(10),' '),1,120)=? LIMIT 2")
                     .bind(key).bind(name).bind(snippet).fetch_all(&self.0).await?;
                if let [(id, author)] = rows.as_slice() {
                    d.reply = Some(utalk_core::rooms::Snippet {
                        id: id.clone(),
                        author: author.clone(),
                        name: name.into(),
                        excerpt: snippet.into(),
                    });
                    text = body.into();
                }
            } else if peer.native_chat
                && details.is_none()
                && let Some(snippet) = line.strip_prefix("> ")
                && (1..=120).contains(&snippet.chars().count())
            {
                let rows:Vec<(i64,String,bool)>=sqlx::query_as("SELECT id,packet,status IS NOT NULL FROM message_details WHERE thread=? AND recalled=0 AND substr(replace(replace(body,char(13),' '),char(10),' '),1,120)=? LIMIT 2")
                    .bind(key).bind(snippet).fetch_all(&self.0).await?;
                if let [(id, n, mine)] = rows.as_slice()
                    && let Ok(packet) = n.parse()
                {
                    reference = Some(utalk_core::Quote {
                        local: Some(*id),
                        packet,
                        mine: *mine,
                        excerpt: snippet.into(),
                    });
                    text = body.into();
                }
            }
        }
        let packet = packet.to_string();
        // Keep the legacy SQLite direction/terminal-state constraint. The public
        // status is always derived from the per-recipient data for Classic text.
        let sent = native_sent(details.as_deref());
        let deferred = transfer
            .as_ref()
            .is_some_and(|t| t.group_share.as_ref().is_some_and(|g| g.durable))
            && details
                .as_ref()
                .is_some_and(|d| d.deliveries.iter().all(|p| p.status == "offline"));
        let status = mine.then_some(
            if sent {
                "sent"
            } else if deferred
                || (text_grant.is_some()
                    && details
                        .as_ref()
                        .is_some_and(|d| !d.deliveries.iter().any(|p| p.status == "pending")))
            {
                "timeout"
            } else {
                "pending"
            }
            .to_owned(),
        );
        let mut tx = self.0.begin().await?;
        sqlx::query(
            "INSERT INTO conversations(thread,peer_json) VALUES(?1,?2)
            ON CONFLICT(thread) DO UPDATE SET peer_json=excluded.peer_json",
        )
        .bind(key)
        .bind(serde_json::to_string(peer)?)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE thread_flags SET hidden=0 WHERE thread=? AND hidden=1")
            .bind(key)
            .execute(&mut *tx)
            .await?;
        let next: i64 =
            sqlx::query_scalar("UPDATE message_sequence SET value=value+1 RETURNING value")
                .fetch_one(&mut *tx)
                .await?;
        let id = sqlx::query(
            "INSERT INTO messages(id,thread,packet,body,sent_at,status) VALUES(?,?,?,?,?,?)",
        )
        .bind(next)
        .bind(key)
        .bind(&packet)
        .bind(&text)
        .bind(at)
        .bind(if sent {
            Some("delivered")
        } else {
            status.as_deref()
        })
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();
        let visible = if !mine
            && peer.client == utalk_core::Client::Nwt
            && peer.node.is_none()
            && transfer.is_none()
            && details.is_none()
        {
            promotion::record(&mut tx, id, &text).await?
        } else {
            None
        };
        let (text, original_text) = match visible {
            Some(body) => (body, Some(text)),
            None => (text, None),
        };
        if let Some(d) = &details {
            sqlx::query("INSERT INTO received_posts VALUES(?,?,?)")
                .bind(key)
                .bind(&d.author.id)
                .bind(&d.id)
                .execute(&mut *tx)
                .await?;
        }
        if details.is_some() || device.is_some() {
            sqlx::query("INSERT INTO message_context(id,device,details) VALUES(?,?,?)")
                .bind(id)
                .bind(&device)
                .bind(details.as_ref().map(serde_json::to_string).transpose()?)
                .execute(&mut *tx)
                .await?;
        }
        if let Some(grant) = text_grant {
            room_text::record(
                &mut tx,
                id,
                at,
                key,
                details.as_deref().ok_or(Error::Missing)?,
                grant,
            )
            .await?;
        }
        if let Some(item) = &transfer {
            sqlx::query("INSERT INTO attachments(message_id,uid,data) VALUES(?,?,?)")
                .bind(id)
                .bind(&item.uid)
                .bind(serde_json::to_string(item)?)
                .execute(&mut *tx)
                .await?;
            if mine && let Some(d) = details.as_deref() {
                group_jobs::record(&mut tx, id, item, d).await?;
            }
        }
        let quote = if let Some(q) = details.as_ref().and_then(|d| d.reply.as_ref()) {
            let target:Option<i64>=sqlx::query_scalar("SELECT id FROM message_details WHERE thread=? AND id<? AND json_extract(details,'$.id')=? AND json_extract(details,'$.author.id')=? AND recalled=0 AND substr(replace(replace(body,char(13),' '),char(10),' '),1,120)=?")
            .bind(key).bind(id).bind(&q.id).bind(&q.author).bind(&q.excerpt).fetch_optional(&mut *tx).await?;
            let me: String = sqlx::query_scalar("SELECT device FROM installation")
                .fetch_one(&mut *tx)
                .await?;
            let mine = q.author == me;
            sqlx::query("INSERT INTO replies VALUES(?,?,?,?)")
                .bind(id)
                .bind(target)
                .bind(mine)
                .bind(&q.excerpt)
                .execute(&mut *tx)
                .await?;
            Some(ReplyRef {
                target,
                mine,
                excerpt: q.excerpt.clone(),
            })
        } else if let Some(q) = reference {
            let target:Option<i64>=sqlx::query_scalar("SELECT id FROM message_details WHERE thread=? AND packet=? AND (status IS NOT NULL)=? AND id<? AND (?5 IS NULL OR id=?5)
                AND substr(replace(replace(body,char(13),' '),char(10),' '),1,120)=?6 ORDER BY id DESC LIMIT 1")
                .bind(key).bind(q.packet.to_string()).bind(q.mine).bind(id).bind(q.local).bind(&q.excerpt)
                .fetch_optional(&mut *tx).await?;
            sqlx::query("INSERT INTO replies(id,target,mine,excerpt) VALUES(?,?,?,?)")
                .bind(id)
                .bind(target)
                .bind(q.mine)
                .bind(&q.excerpt)
                .execute(&mut *tx)
                .await?;
            Some(ReplyRef {
                target,
                mine: q.mine,
                excerpt: q.excerpt,
            })
        } else {
            None
        };
        tx.commit().await?;
        Ok(Message {
            device,
            details,
            recalled: false,
            quote,
            starred: false,
            id,
            packet,
            text,
            original_text,
            at,
            status,
            transfer,
        })
    }

    async fn finish_file(&self, item: &Transfer) -> Result<()> {
        let mut tx = self.0.begin().await?;
        sqlx::query("UPDATE attachments SET data=? WHERE uid=?")
            .bind(serde_json::to_string(item)?)
            .bind(&item.uid)
            .execute(&mut *tx)
            .await?;
        if item.outgoing {
            outbox::complete_attachment(&mut tx, item).await?;
            sqlx::query("UPDATE messages SET status=? WHERE id=(SELECT message_id FROM attachments WHERE uid=?)")
                .bind(if item.stage==Stage::Completed || item.image_sent_without_download(){"delivered"}else{"timeout"}).bind(&item.uid)
                .execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }
    pub async fn recent_transfers(&self) -> Result<Vec<TransferRecord>> {
        let mut rows = self.file_page(FileFilter::default()).await?;
        // A long-running transfer can be older than the latest page.
        if rows.len() == 100 {
            let mut before = rows.last().map(|r| r.id);
            loop {
                let active = self
                    .file_page(FileFilter {
                        before,
                        status: FileStatus::Active,
                        ..Default::default()
                    })
                    .await?;
                let more = active.len() == 100;
                before = active.last().map(|r| r.id);
                rows.extend(active);
                if !more {
                    break;
                }
            }
        }
        Ok(rows)
    }
    pub async fn transfer(&self, uid: &str) -> Result<Transfer> {
        let row = sqlx::query("SELECT data FROM attachments WHERE uid=?")
            .bind(uid)
            .fetch_one(&self.0)
            .await?;
        Ok(serde_json::from_str(row.try_get("data")?)?)
    }

    async fn finish(&self, id: i64, delivered: bool) -> Result<()> {
        sqlx::query("UPDATE messages SET status=? WHERE id=? AND status='pending'")
            .bind(if delivered { "delivered" } else { "timeout" })
            .bind(id)
            .execute(&self.0)
            .await?;
        Ok(())
    }
}
