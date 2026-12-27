use super::{
    Connection, History,
    dialogs::{self, Picker},
    protection,
    security::Vault,
};
use std::path::PathBuf;
use stream::Source;
use tauri::{Emitter, Manager, State};
mod space;
mod stream;
#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Clone, serde::Serialize)]
struct Progress {
    stage: &'static str,
    percent: u64,
}

fn reporter(window: tauri::Window, stage: &'static str) -> impl FnMut(u64, u64) {
    let mut previous = None;
    move |done, total| {
        // 100% is reserved for a committed transaction or published file.
        let percent = (done.saturating_mul(100) / total.max(1)).min(99);
        if previous != Some(percent) {
            let _ = window.emit("utalk-archive-progress", Progress { stage, percent });
            previous = Some(percent);
        }
    }
}

// DPAPI and synchronous file I/O run on a blocking worker. Backpressure is
// deliberate: the next batch is read only after this one has been persisted.
async fn snapshot(
    db: &History,
    path: PathBuf,
    progress: impl FnMut(u64, u64) + Send + 'static,
) -> Result<(), String> {
    let db = db.clone();
    tokio::task::spawn_blocking(move || {
        tokio::runtime::Handle::current().block_on(stream::save(
            &db,
            &path,
            progress,
            space::available,
        ))
    })
    .await
    .map_err(err)?
    .map_err(err)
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
        snapshot(&db, path.clone(), reporter(window, "backup")).await?;
        return Ok(Some(path.to_string_lossy().into_owned()));
    }
    let dir = window
        .app_handle()
        .path()
        .app_local_data_dir()
        .map_err(err)?;
    let src = path.clone();
    let source = tokio::task::spawn_blocking(move || Source::open(&src))
        .await
        .map_err(err)?
        .map_err(err)?;
    let check_space = || {
        let free = space::available(&dir)?;
        space::restore(&dir, source.bytes(), free)
    };
    check_space().map_err(err)?;
    let guard = path.with_file_name(format!(
        "uTalk-before-restore-{}.utbackup",
        uuid::Uuid::new_v4().simple()
    ));
    snapshot(&db, guard.clone(), reporter(window.clone(), "safety"))
        .await
        .map_err(|e| format!("无法另存当前数据，未恢复。{e}"))?;
    // The safety copy may be on the same volume. Recheck actual space after it
    // has been flushed, before changing either MCP grants or chat records.
    let with_guard = |e: String| format!("{e}。当前数据的保护副本位于 {}", guard.display());
    check_space().map_err(err).map_err(with_guard)?;
    if vault.locked() {
        return Err("已锁定，恢复已取消".into());
    }
    let bridge = window.state::<crate::mcp::Bridge>();
    let db = db.inner().clone();
    let progress = reporter(window.clone(), "restore");
    bridge
        .change_history(&[], async move {
            tokio::task::spawn_blocking(move || {
                tokio::runtime::Handle::current().block_on(source.restore(&db, progress))
            })
            .await
            .map_err(|e| utalk_storage::Error::ArchiveIo(std::io::Error::other(e)))?
        })
        .await
        .map_err(with_guard)?;
    #[cfg(any(windows, target_os = "macos"))]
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
    #[cfg(any(windows, target_os = "macos"))]
    crate::tray::refresh(&app, false).await;
    Ok(n)
}
