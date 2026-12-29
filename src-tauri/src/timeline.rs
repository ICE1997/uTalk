//! History commands and foreground/read-state integration.
use crate::error::{CommandError, CommandResult};
use crate::{Connection, node, tray};
use std::net::SocketAddrV4;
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
/// The 振屏 shown in a thread's timeline, oldest first.
#[tauri::command]
pub(super) async fn shakes(
    db: State<'_, History>,
    key: String,
) -> CommandResult<Vec<utalk_storage::Shake>> {
    db.shakes(&key).await.map_err(CommandError::from)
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
/// The live address behind a direct thread key, for read receipts.
fn direct_addr(key: &str) -> Option<SocketAddrV4> {
    if let Some(rest) = key.strip_prefix("nwt:") {
        return rest.rsplit_once(':')?.0.parse().ok();
    }
    serde_json::from_str::<(SocketAddrV4, String, String)>(key)
        .ok()
        .map(|(addr, ..)| addr)
}
#[tauri::command]
pub(super) async fn mark_read(
    window: tauri::WebviewWindow,
    db: State<'_, History>,
    state: State<'_, Connection>,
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
        // 内网通 asked for a receipt (RECEIPT=1): the user has now seen it.
        if let Some(addr) = direct_addr(&key)
            && let Ok(handle) = node(&state).await
        {
            let _ = handle.native_seen(addr).await;
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::direct_addr;

    #[test]
    fn direct_keys_name_their_address() {
        let uid = "a".repeat(32);
        assert_eq!(
            direct_addr(&format!("nwt:192.0.2.13:2425:{uid}")),
            Some("192.0.2.13:2425".parse().unwrap())
        );
        assert_eq!(
            direct_addr(r#"["192.0.2.14:2425","li","pc-c"]"#),
            Some("192.0.2.14:2425".parse().unwrap())
        );
        for other in ["room:abc", "device:00", "local:echo", "nwt:bad"] {
            assert_eq!(direct_addr(other), None, "{other}");
        }
    }
}
