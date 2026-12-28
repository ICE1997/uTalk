//! History commands and foreground/read-state integration.
use crate::error::{CommandError, CommandResult};
use crate::tray;
use tauri::{AppHandle, Manager, State};
use utalk_storage::{History, Page, Relocation, Thread};

#[tauri::command]
pub(super) async fn threads(db: State<'_, History>) -> CommandResult<Vec<Thread>> {
    db.threads().await.map_err(CommandError::from)
}
#[tauri::command]
pub(super) async fn history(
    db: State<'_, History>,
    key: String,
    before: Option<i64>,
    query: String,
) -> CommandResult<Page> {
    db.page(&key, before, &query)
        .await
        .map_err(CommandError::from)
}
/// The address changes shown in a thread's timeline, oldest first.
#[tauri::command]
pub(super) async fn relocations(
    db: State<'_, History>,
    key: String,
) -> CommandResult<Vec<Relocation>> {
    db.relocations(&key).await.map_err(CommandError::from)
}
#[tauri::command]
pub(super) async fn mark_unread(
    app: AppHandle,
    db: State<'_, History>,
    key: String,
) -> CommandResult<i64> {
    let id = db
        .mark_unread(&key)
        .await
        .map_err(CommandError::from)?
        .ok_or_else(|| CommandError::not_found("暂无收到的消息"))?;
    tray::refresh(&app, false).await;
    Ok(id)
}
#[tauri::command]
pub(super) async fn mark_read(
    window: tauri::WebviewWindow,
    db: State<'_, History>,
    key: String,
    through: i64,
) -> CommandResult<i64> {
    // WebView focus events can lag a native hide/minimize operation.
    if !tray::focused(&window)? {
        return Ok(0);
    }
    let changed = db
        .mark_read(&key, through)
        .await
        .map_err(CommandError::from)?;
    if changed > 0 {
        tray::refresh(window.app_handle(), false).await;
    }
    Ok(changed)
}
