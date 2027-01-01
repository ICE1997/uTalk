//! New releases come from the GitHub release manifest, signed with the
//! updater key whose public half is in tauri.conf.json. Without a network
//! the check fails quietly; installing by hand keeps working.
use crate::error::{CommandError, CommandResult};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_opener::OpenerExt;
use tauri_plugin_updater::{Update, UpdaterExt};

const RELEASES: &str = "https://github.com/ICE1997/uTalk/releases/latest";

/// The Windows ZIP has no uninstaller beside it. It is replaced by hand: the
/// setup would install a second copy and leave this one old.
fn portable() -> bool {
    cfg!(windows)
        && std::env::current_exe().is_ok_and(|exe| !exe.with_file_name("uninstall.exe").exists())
}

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
    /// A portable copy: updating opens the download page.
    pub manual: bool,
}

#[derive(Clone, serde::Serialize)]
struct Progress {
    percent: u64,
}

#[tauri::command]
pub async fn check_update(app: AppHandle, pending: State<'_, Pending>) -> CommandResult<Available> {
    use tauri_plugin_updater::Error;
    let update = match app.updater().map_err(CommandError::text)?.check().await {
        Ok(update) => update,
        // GitHub answered, but the latest release offers nothing for this
        // system (no manifest, as before 1.10.0, or no entry for it).
        Err(Error::ReleaseNotFound | Error::TargetNotFound(_) | Error::TargetsNotFound(_)) => None,
        Err(Error::Reqwest(_)) => return Err(CommandError::text("检查更新失败，连不上 GitHub")),
        Err(e) => return Err(CommandError::text(format!("检查更新失败。{e}"))),
    };
    let found = Available {
        current: app.package_info().version.to_string(),
        version: update.as_ref().map(|u| u.version.clone()),
        manual: portable(),
    };
    *pending.0.lock().unwrap() = update;
    Ok(found)
}

/// Download and verify first. macOS swaps the app bundle in place, so it
/// installs before winding down and stays usable if that fails. Windows
/// hands over to an installer that needs this process gone: it winds down
/// first, and comes back up if the installer cannot start.
#[tauri::command]
pub async fn install_update(app: AppHandle, pending: State<'_, Pending>) -> CommandResult<()> {
    if portable() {
        return app
            .opener()
            .open_url(RELEASES, None::<&str>)
            .map_err(CommandError::text);
    }
    let exe = std::env::current_exe().map_err(CommandError::text)?;
    if crate::settings::temporary_location(&exe) {
        return Err(CommandError::invalid(
            "请先把 uTalk 移到「应用程序」文件夹再更新",
        ));
    }
    // Kept until the installer takes over, so a failed download can retry.
    let update = pending
        .0
        .lock()
        .unwrap()
        .clone()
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
    if cfg!(target_os = "macos") {
        update
            .install(bytes)
            .map_err(|e| CommandError::text(format!("安装更新失败。{e}")))?;
        crate::wind_down(&app).await;
    } else {
        crate::wind_down(&app).await;
        if let Err(e) = update.install(bytes) {
            eprintln!("安装更新失败，重新启动 uTalk。{e}");
        }
    }
    app.restart();
}
