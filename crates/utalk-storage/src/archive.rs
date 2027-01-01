//! Archives contain data only. Names and SQL always come from this build.
//! Restore uses normal inserts so SQLite maintains the search index and triggers.
use super::{Error, History, Result, directory, promotion};
use serde::{Deserialize, Serialize};
mod blocks;
pub use blocks::{ArchiveBlock, ArchiveManifest, MAX_BLOCK};

#[cfg(test)]
mod tests;

/// One archived table. The archive keeps the logical row of the original
/// format: `columns` are read from and written to `view`, which may be a view
/// whose triggers split the row into the current tables.
pub(super) struct Table {
    /// The table cleared before a restore.
    pub name: &'static str,
    pub columns: &'static str,
    pub view: &'static str,
    /// Integer key used to cut the export into batches.
    pub key: &'static str,
}

const fn table(name: &'static str, columns: &'static str) -> Table {
    Table {
        name,
        columns,
        view: name,
        key: "rowid",
    }
}

// Append only. Old archives use a prefix of the current table list.
const VERSION: u32 = 5;
/// The chat history tables. A restore always replaces them; the settings
/// tables after them only when the archive contains them.
const HISTORY: usize = 13;
/// Through the settings tables: legacy version 4 and stream version 5.
const SETTINGS: usize = 20;
pub(super) const TABLES: &[Table] = &[
    table("conversations", "thread,peer_json,read_through"),
    Table {
        name: "messages",
        columns: "id,thread,packet,body,sent_at,status",
        view: "message_rows",
        key: "id",
    },
    Table {
        name: "attachments",
        columns: "message_id,uid,data",
        view: "attachment_json",
        key: "message_id",
    },
    table("contact_profiles", "thread,data"),
    table("thread_flags", "thread,muted,hidden"),
    table("bookmarks", "id"),
    table("replies", "id,target,mine,excerpt"),
    table("rooms", "id,data"),
    Table {
        name: "message_context",
        columns: "id,device,details,recalled",
        view: "message_context_json",
        key: "id",
    },
    table("received_posts", "thread,author,post"),
    Table {
        name: "nwt_contacts",
        columns: "addr,peer_json",
        view: "nwt_contact_json",
        key: "seq",
    },
    table("message_marks", "id,pinned,due,notified"),
    table("message_actions", "id,title,due,notified"),
    // Settings, archived since legacy version 4 and stream version 5.
    table("quick_replies", "id,category,body"),
    Table {
        name: "own_card",
        columns: "singleton,status,signature,png_hex",
        view: "own_card_rows",
        key: "singleton",
    },
    table("image_rules", "thread,scope,mib"),
    table("transfer_limits", "id,data"),
    table("network_preferences", "id,data"),
    table("downloads", "id,directory"),
    // History lines, archived since legacy version 5 and stream version 6.
    // Older archives lose them with their conversations, as before.
    table("relocations", "thread,from_ip,to_ip,at"),
    table("shakes", "thread,mine,at"),
];

/// Tables in an archive of the given format, by version.
pub(super) fn tables_in(version: u32, stream: bool) -> Option<usize> {
    match (stream, version) {
        (false, 1) => Some(10), // before the address book
        (false, 2) => Some(11), // before personal marks and tasks
        (false, 3) | (true, 4) => Some(HISTORY),
        (false, 4) | (true, 5) => Some(SETTINGS),
        (false, VERSION) | (true, blocks::STREAM_VERSION) => Some(TABLES.len()),
        _ => None,
    }
}

#[derive(Serialize, Deserialize)]
struct Archive {
    version: u32,
    device: String,
    sequence: i64,
    rows: Vec<String>,
}

pub const MAX_ARCHIVE: usize = 128 * 1024 * 1024;
impl History {
    /// In-memory compatibility for callers using the legacy JSON envelope.
    /// Desktop backups use backup_blocks directly and have no 128 MiB total cap.
    pub async fn backup(&self) -> Result<Vec<u8>> {
        let mut archive = Archive {
            version: VERSION,
            device: String::new(),
            sequence: 0,
            rows: vec![String::from("["); TABLES.len()],
        };
        self.backup_blocks(|block| {
            match block {
                ArchiveBlock::Manifest(header) => {
                    if header.bytes() > MAX_ARCHIVE as u64 {
                        return Err(Error::ArchiveSize);
                    }
                    archive.device.clone_from(&header.device);
                    archive.sequence = header.sequence;
                }
                ArchiveBlock::Rows { table, json } => {
                    let rows = &mut archive.rows[table];
                    if rows.len() > 1 {
                        rows.push(',');
                    }
                    rows.push_str(&json[1..json.len() - 1]);
                }
            }
            Ok(())
        })
        .await?;
        for rows in &mut archive.rows {
            rows.push(']');
        }
        let data = serde_json::to_vec(&archive)?;
        if data.len() > MAX_ARCHIVE {
            return Err(Error::ArchiveSize);
        }
        Ok(data)
    }

    pub async fn restore(&self, data: &[u8]) -> Result<()> {
        if data.len() > MAX_ARCHIVE {
            return Err(Error::ArchiveSize);
        }
        let archive: Archive = serde_json::from_slice(data).map_err(|_| Error::Archive)?;
        if tables_in(archive.version, false) != Some(archive.rows.len()) {
            return Err(Error::Archive);
        }
        let index = ArchiveManifest {
            version: archive.version,
            device: archive.device,
            sequence: archive.sequence,
            blocks: vec![1; archive.rows.len()],
            bytes: archive.rows.iter().map(|s| s.len() as u64).sum(),
        };
        let mut tables = archive.rows.into_iter();
        self.import(&index, false, || tables.next().ok_or(Error::Archive))
            .await
    }

    /// Read exactly the declared batches in table order. Source failure or
    /// malformed data rolls back every change, including triggered deletes.
    pub async fn restore_blocks<B: AsRef<[u8]>>(
        &self,
        header: &ArchiveManifest,
        read: impl FnMut() -> Result<B>,
    ) -> Result<()> {
        header.validate()?;
        self.import(header, true, read).await
    }

    async fn import<B: AsRef<[u8]>>(
        &self,
        archive: &ArchiveManifest,
        stream: bool,
        mut read: impl FnMut() -> Result<B>,
    ) -> Result<()> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let me: String = sqlx::query_scalar("SELECT device FROM installation")
            .fetch_one(&mut *tx)
            .await?;
        if archive.device != me {
            // Another installation's history may only replace an empty one,
            // which then continues as that installation (its own messages and
            // group seats are keyed by the device ID). Never merge two.
            if sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM messages)")
                .fetch_one(&mut *tx)
                .await?
            {
                return Err(Error::ArchiveOtherInstall);
            }
            sqlx::query("UPDATE installation SET device=?")
                .bind(&archive.device)
                .execute(&mut *tx)
                .await?;
        }
        // A pending send must stay visible and cancellable after a restore.
        if sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM outbox WHERE state='sending' OR (state IN ('waiting','manual') AND (expires_ms IS NULL OR expires_ms>unixepoch()*1000)))
                OR EXISTS(SELECT 1 FROM room_text_jobs j JOIN messages m ON j.message_id=m.id
                    WHERE j.claim IS NOT NULL OR j.auto_until>unixepoch()*1000 OR m.status='pending')",
        )
        .fetch_one(&mut *tx)
        .await?
        {
            return Err(Error::PendingTexts);
        }
        if sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(
            SELECT 1 FROM group_jobs j JOIN group_sources s USING(message_id)
            WHERE j.state IN ('queued','claimed','pending')
               OR (j.state IN ('offline','interrupted') AND s.auto_until_ms>unixepoch()*1000))",
        )
        .fetch_one(&mut *tx)
        .await?
        {
            return Err(Error::PendingGroup);
        }
        // One trigram delete and insert per row costs far more time, WAL and
        // memory than clearing the search index once and rebuilding it at the
        // end. The triggers come back from their own SQL in this transaction.
        let search: Vec<String> = sqlx::query_scalar(
            "SELECT sql FROM sqlite_master WHERE type='trigger'
             AND name IN ('search_insert','search_delete') ORDER BY name",
        )
        .fetch_all(&mut *tx)
        .await?;
        if !search.is_empty() {
            sqlx::query("DROP TRIGGER IF EXISTS search_insert")
                .execute(&mut *tx)
                .await?;
            sqlx::query("DROP TRIGGER IF EXISTS search_delete")
                .execute(&mut *tx)
                .await?;
            sqlx::query("INSERT INTO message_fts(message_fts) VALUES('delete-all')")
                .execute(&mut *tx)
                .await?;
        }
        let included = archive.blocks.len();
        for Table { name, .. } in TABLES[..included.max(HISTORY)].iter().rev() {
            if *name == "messages" {
                // Its delete triggers and cascades make SQLite delete row by
                // row and keep every row of one statement in memory, about
                // 350 MiB for 250k messages. Batches keep that flat.
                while sqlx::query(
                    "DELETE FROM messages WHERE id IN (SELECT id FROM messages ORDER BY id LIMIT 5000)",
                )
                .execute(&mut *tx)
                .await?
                .rows_affected()
                    > 0
                {}
            }
            sqlx::query(&format!("DELETE FROM {name}"))
                .execute(&mut *tx)
                .await?;
        }
        let mut remaining = archive.bytes();
        for (
            Table {
                view,
                columns: cols,
                ..
            },
            batches,
        ) in TABLES.iter().zip(archive.blocks.iter().copied())
        {
            let count = cols.split(',').count();
            let values = (0..count)
                .map(|i| format!("json_extract(value,'$[{i}]')"))
                .collect::<Vec<_>>()
                .join(",");
            let insert = format!("INSERT INTO {view}({cols}) SELECT {values} FROM json_each(?)");
            for _ in 0..batches {
                let bytes = read()?;
                let rows = std::str::from_utf8(bytes.as_ref()).map_err(|_| Error::Archive)?;
                remaining = remaining
                    .checked_sub(rows.len() as u64)
                    .ok_or(Error::Archive)?;
                if stream && rows.len() > MAX_BLOCK {
                    return Err(Error::ArchiveRow);
                }
                let ok: bool = sqlx::query_scalar(
                    "SELECT json_type(?1)='array' AND NOT EXISTS(
                      SELECT 1 FROM json_each(?1) WHERE type!='array' OR json_array_length(value)!=?2)"
                ).bind(rows).bind(count as i64).fetch_one(&mut *tx).await?;
                if !ok {
                    return Err(Error::Archive);
                }
                sqlx::query(&insert).bind(rows).execute(&mut *tx).await?;
            }
        }
        if remaining != 0 {
            return Err(Error::Archive);
        }
        if !search.is_empty() {
            sqlx::query("INSERT INTO message_fts(message_fts) VALUES('rebuild')")
                .execute(&mut *tx)
                .await?;
            for sql in &search {
                sqlx::query(sql).execute(&mut *tx).await?;
            }
        }
        // Keep overdue reminders visible, but never dispatch a historical
        // notification a second time. Future reminders keep their saved state.
        if included > 11 {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64;
            for table in ["message_marks", "message_actions"] {
                sqlx::query(&format!(
                    "UPDATE {table} SET notified=1 WHERE notified=0 AND due<=?"
                ))
                .bind(now)
                .execute(&mut *tx)
                .await?;
            }
        }
        // A backup contains only the historical receipt. No archive can
        // authorize opening local paths or silently scheduling new sends.
        // A group can have an already completed primary transfer and other
        // pending recipients. None of those invitations survive a restore.
        sqlx::query(
            "UPDATE message_deliveries SET status='cancelled'
             WHERE status IN ('queued','pending','offline','interrupted')
               AND message_id IN (SELECT message_id FROM attachments WHERE durable=1)",
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE messages SET status='timeout' WHERE status='pending' AND id IN
            (SELECT message_id FROM attachments WHERE durable=1)",
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE attachments SET durable=NULL,extra=json_remove(extra,'$.group_share'),
                stage=CASE WHEN stage IN ('waiting','queued','transferring') THEN 'cancelled' ELSE stage END
            WHERE durable=1",
        )
        .execute(&mut *tx)
        .await?;
        promotion::rebuild(&mut tx).await?;
        if included == 10 {
            directory::from_old_chats(&mut tx).await?;
        }
        sqlx::query("UPDATE message_sequence SET value=max(value,?,coalesce((SELECT max(id) FROM messages),0))")
            .bind(archive.sequence).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Delete finished history older than the cutoff in batches of 5000
    /// messages, each in its own write transaction, then give the freed
    /// pages back to the file system. Originals that a queued forward or
    /// quote still needs stay until that row is settled.
    pub async fn expire_before(&self, cutoff_ms: i64) -> Result<u64> {
        const BATCH: usize = 5000;
        let mut total = 0;
        let mut after = i64::MIN;
        loop {
            let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
            let ids: Vec<i64> = sqlx::query_scalar(
                "SELECT m.id FROM messages m LEFT JOIN attachments a ON a.message_id=m.id
                 WHERE m.id>?2 AND m.sent_at<?1 AND m.status IS NOT 'pending'
                 AND (a.stage IS NULL OR a.stage NOT IN ('waiting','transferring','queued'))
                 AND NOT EXISTS(SELECT 1 FROM room_text_jobs j WHERE j.message_id=m.id
                     AND (j.claim IS NOT NULL OR j.auto_until>unixepoch()*1000))
                 AND NOT EXISTS(SELECT 1 FROM group_jobs j JOIN group_sources s USING(message_id)
                     WHERE j.message_id=m.id AND (j.state IN ('queued','claimed','pending')
                     OR (j.state IN ('offline','interrupted') AND s.auto_until_ms>unixepoch()*1000)))
                 AND NOT EXISTS(SELECT 1 FROM message_deliveries d
                     WHERE d.message_id=m.id AND d.status='pending')
                 AND NOT EXISTS(SELECT 1 FROM outbox_forwards f JOIN outbox o USING(id)
                     WHERE f.source=m.id AND o.state IN ('waiting','manual','failed','sending','unknown'))
                 AND NOT EXISTS(SELECT 1 FROM outbox_content c JOIN outbox o USING(id)
                     WHERE c.reply=m.id AND o.state IN ('waiting','manual','failed','sending','unknown'))
                 ORDER BY m.id LIMIT ?3",
            )
            .bind(cutoff_ms)
            .bind(after)
            .bind(BATCH as i64)
            .fetch_all(&mut *tx)
            .await?;
            let Some(&last) = ids.last() else {
                tx.commit().await?;
                break;
            };
            total +=
                sqlx::query("DELETE FROM messages WHERE id IN (SELECT value FROM json_each(?))")
                    .bind(serde_json::to_string(&ids)?)
                    .execute(&mut *tx)
                    .await?
                    .rows_affected();
            tx.commit().await?;
            after = last;
            if ids.len() < BATCH {
                break;
            }
        }
        // The replay guard of group posts follows the same retention.
        sqlx::query("DELETE FROM received_posts WHERE seen_at<?")
            .bind(cutoff_ms)
            .execute(&self.0)
            .await?;
        sqlx::query("DELETE FROM relocations WHERE at<?")
            .bind(cutoff_ms)
            .execute(&self.0)
            .await?;
        sqlx::query("DELETE FROM shakes WHERE at<?")
            .bind(cutoff_ms)
            .execute(&self.0)
            .await?;
        crate::schema::reclaim(&self.0).await?;
        Ok(total)
    }
}
