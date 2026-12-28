use super::{
    Connection, History,
    dialogs::{self, Picker},
    protection,
    security::Vault,
};
use crate::error::{CommandError, CommandResult};
use std::path::PathBuf;
use stream::Source;
use tauri::{Emitter, Manager, State};
mod space;
mod stream;
#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests;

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
) -> CommandResult<()> {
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
    .map_err(CommandError::from)?
    .map_err(CommandError::from)
}

#[tauri::command]
pub async fn history_archive(
    window: tauri::Window,
    state: State<'_, Connection>,
    db: State<'_, History>,
    vault: State<'_, Vault>,
    restore: bool,
) -> CommandResult<Option<String>> {
    if state.lock().await.active() {
        return Err(CommandError::busy("请先断开连接"));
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
        return Err(CommandError::invalid("请选择一个备份文件"));
    };
    let slot = state.lock().await;
    if slot.active() || vault.locked() {
        return Err(if vault.locked() {
            CommandError::new(crate::error::ErrorCode::Locked, "请解锁并断开连接")
        } else {
            CommandError::busy("请解锁并断开连接")
        });
    }
    if !restore {
        snapshot(&db, path.clone(), reporter(window, "backup")).await?;
        return Ok(Some(path.to_string_lossy().into_owned()));
    }
    let dir = window
        .app_handle()
        .path()
        .app_local_data_dir()
        .map_err(CommandError::from)?;
    let src = path.clone();
    let source = tokio::task::spawn_blocking(move || Source::open(&src))
        .await
        .map_err(CommandError::from)?
        .map_err(CommandError::from)?;
    let check_space = || {
        let free = space::available(&dir)?;
        space::restore(&dir, source.bytes(), free)
    };
    check_space().map_err(CommandError::from)?;
    let guard = path.with_file_name(format!(
        "uTalk-before-restore-{}.utbackup",
        uuid::Uuid::new_v4().simple()
    ));
    snapshot(&db, guard.clone(), reporter(window.clone(), "safety"))
        .await
        .map_err(|e| e.reword(|e| format!("无法另存当前数据，未恢复。{e}")))?;
    // The safety copy may be on the same volume. Recheck actual space after it
    // has been flushed, before changing either MCP grants or chat records.
    let with_guard =
        |e: CommandError| e.reword(|e| format!("{e}。当前数据的保护副本位于 {}", guard.display()));
    check_space()
        .map_err(CommandError::from)
        .map_err(with_guard)?;
    if vault.locked() {
        return Err(CommandError::new(
            crate::error::ErrorCode::Locked,
            "已锁定，恢复已取消",
        ));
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
        .map_err(CommandError::from)
        .map_err(with_guard)?;
    crate::tray::refresh(tauri::Manager::app_handle(&window), false).await;
    Ok(Some(guard.to_string_lossy().into_owned()))
}
#[tauri::command]
pub async fn expire_history(
    app: tauri::AppHandle,
    state: State<'_, Connection>,
    db: State<'_, History>,
    vault: State<'_, Vault>,
) -> CommandResult<u64> {
    let slot = state.lock().await;
    if slot.active() {
        return Err(CommandError::busy("请先断开连接再清理历史记录"));
    }
    let n = vault.cleanup(&db).await?;
    if n > 0 {
        // Cleanup runs disconnected and may span multiple conversations.
        tauri::Manager::state::<crate::mcp::Bridge>(&app).discard_sources(|_, _| true);
    }
    crate::tray::refresh(&app, false).await;
    Ok(n)
}
