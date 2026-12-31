//! Only fixed, typed preferences cross IPC. Startup never accepts a path or
//! command-line argument from the WebView.
//!
//! Three preferences live in `desktop.json` in the app config directory.
//! Launch at login goes through the autostart plugin: the current user's Run
//! key on Windows, a LaunchAgent on macOS.
use crate::error::{CommandError, CommandResult};
use serde::{Deserialize, Serialize};
use std::{io, path::PathBuf};
use tauri::{AppHandle, Manager};
use tauri_plugin_autostart::ManagerExt;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    close_to_tray: bool,
    notifications: bool,
    tray_available: bool,
    autostart: bool,
    accept_shake: bool,
    check_updates: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Setting {
    CloseToTray,
    Notifications,
    Autostart,
    AcceptShake,
    CheckUpdates,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
struct Prefs {
    close_to_tray: bool,
    notifications: bool,
    /// 接受振屏: shake the window when a 内网通 contact sends one.
    accept_shake: bool,
    /// Look for a new release on GitHub after startup.
    check_updates: bool,
}
impl Default for Prefs {
    fn default() -> Self {
        Self {
            close_to_tray: true,
            notifications: true,
            accept_shake: true,
            check_updates: true,
        }
    }
}

fn prefs_path(app: &AppHandle) -> io::Result<PathBuf> {
    Ok(app
        .path()
        .app_config_dir()
        .map_err(io::Error::other)?
        .join("desktop.json"))
}

fn load(app: &AppHandle) -> io::Result<Option<Prefs>> {
    match std::fs::read(prefs_path(app)?) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes).unwrap_or_default())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn store(app: &AppHandle, prefs: Prefs) -> io::Result<()> {
    let path = prefs_path(app)?;
    std::fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    crate::protection::save(&path, &serde_json::to_vec_pretty(&prefs)?, true)
}

pub fn preferences(app: &AppHandle) -> io::Result<(bool, bool)> {
    let prefs = load(app)?.unwrap_or_default();
    Ok((prefs.close_to_tray, prefs.notifications))
}

/// Before 1.8 the Windows build kept both preferences and its own Run entry
/// in the registry. Carry them over once; the old values stay for a downgrade
/// except the Run entry, which would otherwise start a second copy.
#[cfg(windows)]
mod legacy {
    use super::Prefs;
    use std::io;
    use winreg::{RegKey, enums::*};

    const PREFS: &str = r"Software\local.utalk.desktop";
    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const ENTRY: &str = "local.utalk.desktop";

    fn optional<T>(res: io::Result<T>) -> io::Result<Option<T>> {
        match res {
            Ok(value) => Ok(Some(value)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn flag(key: &RegKey, name: &str) -> io::Result<bool> {
        Ok(optional(key.get_value::<u32, _>(name))?.unwrap_or(1) != 0)
    }

    pub fn preferences() -> io::Result<Option<Prefs>> {
        let root = RegKey::predef(HKEY_CURRENT_USER);
        let Some(key) = optional(root.open_subkey_with_flags(PREFS, KEY_QUERY_VALUE))? else {
            return Ok(None);
        };
        Ok(Some(Prefs {
            close_to_tray: flag(&key, "CloseToTray")?,
            notifications: flag(&key, "Notifications")?,
            ..Prefs::default()
        }))
    }

    /// Remove the old Run entry and report whether it existed.
    pub fn take_run_entry() -> io::Result<bool> {
        let root = RegKey::predef(HKEY_CURRENT_USER);
        let Some(key) =
            optional(root.open_subkey_with_flags(RUN, KEY_QUERY_VALUE | KEY_SET_VALUE))?
        else {
            return Ok(false);
        };
        if optional(key.get_raw_value(ENTRY))?.is_none() {
            return Ok(false);
        }
        key.delete_value(ENTRY)?;
        Ok(true)
    }

    /// A portable copy has no Start menu shortcut carrying its identity, and
    /// Windows drops toasts from an unregistered AppUserModelID. Registering
    /// the ID for the current user is enough; the installer's shortcut uses
    /// the same ID.
    pub fn register_toasts(identifier: &str, name: &str) -> io::Result<()> {
        let root = RegKey::predef(HKEY_CURRENT_USER);
        let path = format!(r"Software\Classes\AppUserModelId\{identifier}");
        let (key, _) = root.create_subkey_with_flags(path, KEY_SET_VALUE)?;
        key.set_value("DisplayName", &name)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        #[ignore = "uses a disposable, non-startup HKCU key on Windows"]
        fn missing_flags_default_to_enabled() {
            let root = RegKey::predef(HKEY_CURRENT_USER);
            let test_path = format!(r"Software\utalk-test-{}", uuid::Uuid::new_v4());
            let (key, _) = root
                .create_subkey_with_options_flags(
                    &test_path,
                    REG_OPTION_VOLATILE,
                    KEY_QUERY_VALUE | KEY_SET_VALUE,
                )
                .unwrap();
            let result = std::panic::catch_unwind(|| {
                assert!(flag(&key, "Notifications").unwrap());
                key.set_value("Notifications", &0u32).unwrap();
                assert!(!flag(&key, "Notifications").unwrap());
            });
            drop(key);
            root.delete_subkey(&test_path).unwrap();
            result.unwrap();
        }
    }
}

/// Shown when uTalk runs from a location macOS will not keep.
pub const MOVE_FIRST: &str = "请先把 uTalk 拖到“应用程序”文件夹再启用";

/// macOS runs an app opened from a disk image, or a quarantined download that
/// was never moved, from a mounted volume or a randomized read-only copy.
/// Launch at login or an MCP client configuration registered with that path
/// stops working once the image is ejected or the copy is discarded.
pub fn temporary_location(path: &std::path::Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        let path = path.to_string_lossy();
        path.starts_with("/Volumes/") || path.contains("/AppTranslocation/")
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        false
    }
}

fn running_from_temporary_location() -> bool {
    std::env::current_exe().is_ok_and(|exe| temporary_location(&exe))
}

/// Called once during setup, before the tray reads the preferences.
pub fn startup(app: &AppHandle) {
    #[cfg(windows)]
    {
        if matches!(load(app), Ok(None))
            && let Ok(Some(old)) = legacy::preferences()
        {
            let _ = store(app, old);
        }
        if matches!(legacy::take_run_entry(), Ok(true)) {
            let _ = app.autolaunch().enable();
        }
        let _ = legacy::register_toasts(&app.config().identifier, &app.package_info().name);
    }
    // Re-register at the current location, so moving the program keeps
    // launch at login working instead of pointing at the old path.
    // Never replace a working entry with a temporary path.
    let launcher = app.autolaunch();
    if !running_from_temporary_location() && launcher.is_enabled().unwrap_or(false) {
        let _ = launcher.enable();
    }
}

fn read(app: &AppHandle) -> CommandResult<Settings> {
    let prefs = load(app).map_err(CommandError::from)?.unwrap_or_default();
    Ok(Settings {
        close_to_tray: prefs.close_to_tray,
        notifications: prefs.notifications,
        accept_shake: prefs.accept_shake,
        check_updates: prefs.check_updates,
        tray_available: app.state::<crate::tray::Tray>().available(),
        autostart: app.autolaunch().is_enabled().map_err(CommandError::text)?,
    })
}

fn apply(app: &AppHandle, setting: Setting, enabled: bool) -> CommandResult<Settings> {
    match setting {
        Setting::Autostart => {
            let launcher = app.autolaunch();
            if enabled && running_from_temporary_location() {
                return Err(MOVE_FIRST.into());
            }
            if enabled {
                launcher.enable()
            } else {
                launcher.disable()
            }
            .map_err(CommandError::text)?;
        }
        Setting::Notifications
        | Setting::CloseToTray
        | Setting::AcceptShake
        | Setting::CheckUpdates => {
            let mut prefs = load(app).map_err(CommandError::from)?.unwrap_or_default();
            match setting {
                Setting::Notifications => prefs.notifications = enabled,
                Setting::CloseToTray => prefs.close_to_tray = enabled,
                Setting::CheckUpdates => prefs.check_updates = enabled,
                _ => prefs.accept_shake = enabled,
            }
            store(app, prefs).map_err(CommandError::from)?;
            app.state::<crate::tray::Tray>()
                .configure(prefs.close_to_tray, prefs.notifications);
        }
    }
    read(app)
}

#[tauri::command]
pub fn desktop_settings(app: AppHandle) -> CommandResult<Settings> {
    read(&app).map_err(|e| e.reword(|e| format!("读取桌面设置失败。{e}")))
}

#[tauri::command]
pub async fn set_desktop_setting(
    app: AppHandle,
    setting: Setting,
    enabled: bool,
) -> CommandResult<Settings> {
    let result = apply(&app, setting, enabled)
        .map_err(|e| e.reword(|e| format!("保存桌面设置失败。{e}")))?;
    crate::tray::refresh(&app, false).await;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_partial_preferences_default_to_enabled() {
        let partial: Prefs = serde_json::from_str(r#"{"notifications":false}"#).unwrap();
        assert_eq!(
            partial,
            Prefs {
                close_to_tray: true,
                notifications: false,
                accept_shake: true,
                check_updates: true,
            }
        );
        assert_eq!(
            serde_json::from_str::<Prefs>("{}").unwrap(),
            Prefs::default()
        );
    }

    #[test]
    fn disk_images_and_translocated_copies_are_temporary_on_macos() {
        use std::path::Path;
        let temporary = [
            "/Volumes/uTalk/uTalk.app/Contents/MacOS/uTalk",
            "/private/var/folders/x/AppTranslocation/1234/d/uTalk.app/Contents/MacOS/uTalk",
        ];
        for path in temporary {
            assert_eq!(
                temporary_location(Path::new(path)),
                cfg!(target_os = "macos")
            );
        }
        assert!(!temporary_location(Path::new(
            "/Applications/uTalk.app/Contents/MacOS/uTalk"
        )));
    }
}
