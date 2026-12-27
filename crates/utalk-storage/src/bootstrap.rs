//! Called inside one startup transaction, before the connection is visible.
use crate::{Result, directory, group_jobs, promotion, room_text};
use sqlx::SqliteConnection;

/// Return whether this SQLite installation supports full text indexing.
pub(super) async fn initialize(db: &mut SqliteConnection) -> Result<bool> {
    let existing_directory: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='nwt_contacts')",
    )
    .fetch_one(&mut *db)
    .await?;
    let existing_promotions: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='nwt_promotion')",
    )
    .fetch_one(&mut *db)
    .await?;
    sqlx::raw_sql(include_str!("schema.sql"))
        .execute(&mut *db)
        .await?;
    if !existing_promotions {
        promotion::rebuild(db).await?;
    }
    if !existing_directory {
        directory::from_old_chats(db).await?;
    }
    let fts: bool = sqlx::query_scalar("SELECT sqlite_compileoption_used('ENABLE_FTS5')")
        .fetch_one(&mut *db)
        .await?;
    if fts
        && !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='message_fts')",
        )
        .fetch_one(&mut *db)
        .await?
    {
        sqlx::raw_sql(include_str!("search.sql"))
            .execute(&mut *db)
            .await?;
    }
    if fts {
        sqlx::raw_sql(
            "CREATE TRIGGER IF NOT EXISTS search_edit AFTER UPDATE OF body ON messages BEGIN
                INSERT INTO message_fts(message_fts,rowid,body) VALUES('delete',old.id,old.body);
                INSERT INTO message_fts(rowid,body) VALUES(new.id,new.body);
            END;",
        )
        .execute(&mut *db)
        .await?;
    }
    sqlx::query("INSERT OR IGNORE INTO installation VALUES(1,?)")
        .bind(crate::new_id())
        .execute(&mut *db)
        .await?;
    Ok(fts)
}

/// Restore durable jobs before clearing the delivery states of the old session.
pub(super) async fn recover(db: &mut SqliteConnection) -> Result<()> {
    group_jobs::recover(db).await?;
    room_text::recover(db).await?;
    sqlx::query(
        r#"UPDATE message_context SET details=replace(details,'"status":"pending"','"status":"failed"')
           WHERE id IN (SELECT id FROM messages WHERE status='pending')"#,
    )
    .execute(&mut *db)
    .await?;
    if !sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('outbox') WHERE name='expires')",
    )
    .fetch_one(&mut *db)
    .await?
    {
        sqlx::query("ALTER TABLE outbox ADD COLUMN expires INTEGER")
            .execute(&mut *db)
            .await?;
    }
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS outbox_deadlines ON outbox(expires) WHERE expires IS NOT NULL",
    )
    .execute(&mut *db)
    .await?;
    // An MCP send's authorization lives only in the originating run.
    // Preserve desktop intent and never replay an ambiguous handoff.
    sqlx::query(
        "DELETE FROM outbox WHERE state IN ('waiting','expired')
         AND id IN (SELECT id FROM outbox_mcp)",
    )
    .execute(&mut *db)
    .await?;
    // 崩溃前已交接的待发文件只有待发任务能报告结果未知。不要再把同一次
    // 邀请显示为可手动续传的中断。关联严格使用这次认领的传输 UID。
    sqlx::query(
        "UPDATE attachments SET data=json_set(data,'$.outbox_managed',json('true'))
         WHERE uid IN (SELECT transfer_uid FROM outbox_files JOIN outbox USING(id)
                       WHERE state='sending' AND transfer_uid IS NOT NULL)
           AND json_extract(data,'$.stage') IN ('queued','waiting','transferring')",
    )
    .execute(&mut *db)
    .await?;
    sqlx::query("UPDATE outbox SET state='unknown' WHERE state='sending'")
        .execute(&mut *db)
        .await?;
    // 离线期间过期的图文也需要释放图片，不能等用户下次打开对应会话。
    sqlx::query(crate::outbox::EXPIRE).execute(&mut *db).await?;
    // No outstanding UDP requests survive an application restart.
    sqlx::query("UPDATE messages SET status='timeout' WHERE status='pending'")
        .execute(&mut *db)
        .await?;
    sqlx::query(
        "UPDATE attachments SET data=json_set(data,
             '$.stage','cancelled','$.interrupted',json('true'),'$.paused',json('false'),'$.bps',0)
         WHERE json_extract(data,'$.stage') IN ('queued','waiting','transferring')",
    )
    .execute(&mut *db)
    .await?;
    Ok(())
}
