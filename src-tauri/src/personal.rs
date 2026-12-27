use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, State};
use utalk_storage::{
    History,
    personal::{Mark, Marker, Phrase},
};

#[tauri::command]
pub async fn list_phrases(db: State<'_, History>) -> Result<Vec<Phrase>, String> {
    db.phrases().await.map_err(|e| e.to_string())
}
#[tauri::command]
pub async fn save_phrase(
    db: State<'_, History>,
    id: Option<i64>,
    category: String,
    body: String,
) -> Result<(), String> {
    db.save_phrase(id, &category, &body)
        .await
        .map_err(|e| e.to_string())
}
#[tauri::command]
pub async fn remove_phrase(db: State<'_, History>, id: i64) -> Result<(), String> {
    db.remove_phrase(id).await.map_err(|e| e.to_string())
}
#[tauri::command]
pub async fn message_marks(db: State<'_, History>) -> Result<Vec<Mark>, String> {
    db.marks().await.map_err(|e| e.to_string())
}
#[tauri::command]
pub async fn mark_message(
    bridge: State<'_, crate::mcp::Bridge>,
    db: State<'_, History>,
    key: String,
    id: i64,
    change: Marker,
) -> Result<(), String> {
    let task = matches!(change, Marker::FinishAction);
    db.set_mark(&key, id, change)
        .await
        .map_err(|e| e.to_string())?;
    if task {
        bridge.action_changed(&key);
    }
    Ok(())
}

// Use wall time after resume. The WebView can be suspended or locked in the tray.
pub async fn monitor(app: AppHandle) {
    loop {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        if let Ok(true) = app.state::<History>().take_due(now).await {
            let _ = app.emit("utalk-reminder", ());
            #[cfg(any(windows, target_os = "macos"))]
            {
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || crate::tray::reminder(&handle));
            }
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}
