//! Runtime recovery after an unclean exit. Called in one startup transaction,
//! after migrations and before the connection is visible.
use crate::{Result, group_jobs, room_text};
use sqlx::SqliteConnection;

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
