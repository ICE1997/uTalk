//! New releases come from the GitHub release manifest, signed with the
//! updater key whose public half is in tauri.conf.json. Without a network
//! the check fails quietly; installing by hand keeps working.
use crate::error::{CommandError, CommandResult};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_updater::{Update, UpdaterExt};

/// The update the last check found, installed only by an explicit request.
#[derive(Default)]
pub struct Pending(Mutex<Option<Update>>);

#[derive(serde::Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "UpdateCheck"))]
pub struct Available {
    /// The running version.
    pub current: String,
    /// The newer release, if any.
    pub version: Option<String>,
}

#[derive(Clone, serde::Serialize)]
struct Progress {
    percent: u64,
}

#[tauri::command]
pub async fn check_update(app: AppHandle, pending: State<'_, Pending>) -> CommandResult<Available> {
    let update = app
        .updater()
        .map_err(CommandError::text)?
        .check()
        .await
        .map_err(|e| CommandError::text(format!("检查更新失败。{e}")))?;
    let found = Available {
        current: app.package_info().version.to_string(),
        version: update.as_ref().map(|u| u.version.clone()),
    };
    *pending.0.lock().unwrap() = update;
    Ok(found)
}

/// Download and verify first, then wind down like a quit, then hand over to
/// the installer. On Windows the installer ends this process itself.
#[tauri::command]
pub async fn install_update(app: AppHandle, pending: State<'_, Pending>) -> CommandResult<()> {
    let update = pending
        .0
        .lock()
        .unwrap()
        .take()
        .ok_or_else(|| CommandError::invalid("请先检查更新"))?;
    let mut done = 0u64;
    let mut last = None;
    let bytes = update
        .download(
            |chunk, total| {
                done += chunk as u64;
                // 100% is reserved for the installer having taken over.
                let percent = total.map_or(0, |t| (done * 100 / t.max(1)).min(99));
                if last != Some(percent) {
                    last = Some(percent);
                    let _ = app.emit("utalk-update-progress", Progress { percent });
                }
            },
            || {},
        )
        .await
        .map_err(|e| CommandError::text(format!("下载更新失败。{e}")))?;
    crate::wind_down(&app).await;
    update
        .install(bytes)
        .map_err(|e| CommandError::text(format!("安装更新失败，请重启 uTalk 后重试。{e}")))?;
    app.restart();
}
