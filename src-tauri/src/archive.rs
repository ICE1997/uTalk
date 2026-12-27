use super::{
    Connection, History,
    dialogs::{self, Picker},
    protection,
    security::Vault,
};
use std::{
    io::Read,
    path::{Path, PathBuf},
};
use tauri::State;
use utalk_storage::MAX_ARCHIVE;
use zeroize::Zeroizing;
const PURPOSE: &[u8] = b"uTalk/archive/v1";
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

async fn snapshot(db: &History, path: PathBuf) -> Result<(), String> {
    let data = Zeroizing::new(db.backup().await.map_err(err)?);
    tokio::task::spawn_blocking(move || {
        let sealed = protection::crypt(&data, PURPOSE, true).map_err(err)?;
        protection::save(&path, &sealed, false)
            .map_err(|e| format!("无法保存备份，请选择新文件。{e}"))
    })
    .await
    .map_err(err)?
}
fn read(path: &Path) -> Result<Zeroizing<Vec<u8>>, String> {
    let file = std::fs::File::open(path).map_err(err)?;
    if !file.metadata().map_err(err)?.is_file() {
        return Err("请选择备份文件".into());
    }
    let max = MAX_ARCHIVE + 1024 * 1024;
    let mut bytes = vec![];
    file.take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(err)?;
    if bytes.len() > max {
        return Err("备份文件过大".into());
    }
    protection::crypt(&bytes, PURPOSE, false)
        .map_err(|_| "无法打开备份，请检查文件完整性及 Windows 账户".into())
}

#[tauri::command]
pub async fn history_archive(
    window: tauri::Window,
    state: State<'_, Connection>,
    db: State<'_, History>,
    vault: State<'_, Vault>,
    restore: bool,
) -> Result<Option<String>, String> {
    if state.lock().await.active() {
        return Err("请先断开连接".into());
    }
    let kind = if restore {
        Picker::Restore
    } else {
        Picker::Backup
    };
    let paths = dialogs::pick(&window, kind).await?;
    let [path] = paths.as_slice() else {
        if paths.is_empty() {
            return Ok(None);
        }
        return Err("请选择一个备份文件".into());
    };
    let slot = state.lock().await;
    if slot.active() || vault.locked() {
        return Err("请解锁并断开连接".into());
    }
    if !restore {
        snapshot(&db, path.clone()).await?;
        return Ok(Some(path.to_string_lossy().into_owned()));
    }
    let src = path.clone();
    let data = tokio::task::spawn_blocking(move || read(&src))
        .await
        .map_err(err)??;
    let guard = path.with_file_name(format!(
        "uTalk-before-restore-{}.utbackup",
        uuid::Uuid::new_v4().simple()
    ));
    snapshot(&db, guard.clone()).await?;
    if vault.locked() {
        return Err("已锁定，恢复已取消".into());
    }
    let bridge = tauri::Manager::state::<crate::mcp::Bridge>(&window);
    bridge.change_history(&[], db.restore(&data)).await?;
    #[cfg(windows)]
    crate::tray::refresh(tauri::Manager::app_handle(&window), false).await;
    Ok(Some(guard.to_string_lossy().into_owned()))
}
#[tauri::command]
pub async fn expire_history(
    app: tauri::AppHandle,
    state: State<'_, Connection>,
    db: State<'_, History>,
    vault: State<'_, Vault>,
) -> Result<u64, String> {
    let slot = state.lock().await;
    if slot.active() {
        return Err("请先断开连接再清理历史记录".into());
    }
    let n = vault.cleanup(&db).await?;
    if n > 0 {
        // Cleanup runs disconnected and may span multiple conversations.
        tauri::Manager::state::<crate::mcp::Bridge>(&app).discard_sources(|_, _| true);
    }
    #[cfg(windows)]
    crate::tray::refresh(&app, false).await;
    Ok(n)
}
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[tokio::test]
    async fn encrypted_snapshot_refuses_overwrite_and_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let db = History::open(&dir.path().join("a.db")).await.unwrap();
        let path = dir.path().join("a.utbackup");
        snapshot(&db, path.clone()).await.unwrap();
        assert!(snapshot(&db, path.clone()).await.is_err());
        db.restore(&read(&path).unwrap()).await.unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.truncate(bytes.len() / 2);
        std::fs::write(&path, bytes).unwrap();
        assert!(read(&path).is_err());
        db.close().await;
    }
}
