//! Desktop commands use the same checked invitation path as the MCP bridge.
use crate::{Connection, node, outbox::publish};
use tauri::{AppHandle, State};
use utalk_service::group_jobs;
pub(crate) use utalk_service::group_jobs::dispatch;
use utalk_storage::History;

#[tauri::command]
pub(super) async fn retry_group_batch(
    app: AppHandle,
    db: State<'_, History>,
    state: State<'_, Connection>,
    uid: String,
    recipients: Option<Vec<String>>,
    interrupted_only: Option<bool>,
) -> Result<usize, String> {
    let h = node(&state).await?;
    group_jobs::retry_group_batch(
        &db,
        &h,
        &uid,
        recipients.as_deref(),
        interrupted_only.unwrap_or(false),
        &|n| publish(&app, n),
    )
    .await
}

#[tauri::command]
pub(super) async fn cancel_group_job(
    app: AppHandle,
    state: State<'_, Connection>,
    db: State<'_, History>,
    uid: String,
    recipient: String,
) -> Result<(), String> {
    let h = node(&state).await.ok();
    group_jobs::cancel_group_job(&db, h.as_ref(), &uid, &recipient, &|n| publish(&app, n)).await
}
