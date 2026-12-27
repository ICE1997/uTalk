//! History commands and foreground/read-state integration.
#[cfg(any(windows, target_os = "macos"))]
use crate::tray;
use tauri::{AppHandle, Manager, State};
use utalk_storage::{History, Page, Thread};

#[tauri::command]
pub(super) async fn threads(db: State<'_, History>) -> Result<Vec<Thread>, String> {
    db.threads().await.map_err(|e| e.to_string())
}
#[tauri::command]
pub(super) async fn history(
    db: State<'_, History>,
    key: String,
    before: Option<i64>,
    query: String,
) -> Result<Page, String> {
    db.page(&key, before, &query)
        .await
        .map_err(|e| e.to_string())
}
#[tauri::command]
pub(super) async fn mark_unread(
    app: AppHandle,
    db: State<'_, History>,
    key: String,
) -> Result<i64, String> {
    let id = db
        .mark_unread(&key)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("暂无收到的消息")?;
    #[cfg(any(windows, target_os = "macos"))]
    tray::refresh(&app, false).await;
    Ok(id)
}
#[tauri::command]
pub(super) async fn mark_read(
    window: tauri::WebviewWindow,
    db: State<'_, History>,
    key: String,
    through: i64,
) -> Result<i64, String> {
    // WebView focus events can lag a native hide/minimize operation.
    #[cfg(any(windows, target_os = "macos"))]
    if !tray::focused(&window)? {
        return Ok(0);
    }
    let changed = db
        .mark_read(&key, through)
        .await
        .map_err(|e| e.to_string())?;
    #[cfg(any(windows, target_os = "macos"))]
    if changed > 0 {
        tray::refresh(window.app_handle(), false).await;
    }
    Ok(changed)
}
