//! Only fixed, typed preferences cross IPC. Startup never accepts a path or
//! command-line argument from the WebView.
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    close_to_tray: bool,
    notifications: bool,
    tray_available: bool,
    autostart: bool,
    moved: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Setting {
    CloseToTray,
    Notifications,
    Autostart,
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{io, path::Path};
    use tauri::Manager;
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

    fn read_flag(key: &RegKey, name: &str) -> io::Result<bool> {
        Ok(optional(key.get_value::<u32, _>(name))?.unwrap_or(1) != 0)
    }

    pub fn preferences() -> io::Result<(bool, bool)> {
        let root = RegKey::predef(HKEY_CURRENT_USER);
        let Some(key) = optional(root.open_subkey_with_flags(PREFS, KEY_QUERY_VALUE))? else {
            return Ok((true, true));
        };
        Ok((
            read_flag(&key, "CloseToTray")?,
            read_flag(&key, "Notifications")?,
        ))
    }

    fn command(path: &Path) -> io::Result<String> {
        let path = path
            .to_str()
            .ok_or_else(|| io::Error::other("启动路径编码无效"))?;
        let line = format!("\"{path}\"");
        if line.encode_utf16().count() > 260 {
            return Err(io::Error::other(
                "启动路径过长，请将 uTalk 放在较短的路径下",
            ));
        }
        Ok(line)
    }

    fn update_entry(key: &RegKey, enabled: bool, path: &Path) -> io::Result<()> {
        if enabled {
            key.set_value(ENTRY, &command(path)?)
        } else {
            optional(key.delete_value(ENTRY))?;
            Ok(())
        }
    }

    pub fn read(app: &AppHandle) -> io::Result<Settings> {
        let (close_to_tray, notifications) = preferences()?;
        let root = RegKey::predef(HKEY_CURRENT_USER);
        let entry = match optional(root.open_subkey_with_flags(RUN, KEY_QUERY_VALUE))? {
            Some(key) => optional(key.get_value::<String, _>(ENTRY))?,
            None => None,
        };
        let current = std::env::current_exe()?;
        let moved = entry.as_ref().is_some_and(|value| {
            !value.eq_ignore_ascii_case(&format!("\"{}\"", current.display()))
        });
        Ok(Settings {
            close_to_tray,
            notifications,
            tray_available: app.state::<crate::tray::Tray>().available(),
            autostart: entry.is_some(),
            moved,
        })
    }

    pub fn apply(app: &AppHandle, setting: Setting, enabled: bool) -> io::Result<Settings> {
        let root = RegKey::predef(HKEY_CURRENT_USER);
        match setting {
            Setting::Autostart => {
                let (key, _) = root.create_subkey_with_flags(RUN, KEY_SET_VALUE)?;
                update_entry(&key, enabled, &std::env::current_exe()?)?;
            }
            Setting::Notifications | Setting::CloseToTray => {
                let name = if matches!(setting, Setting::Notifications) {
                    "Notifications"
                } else {
                    "CloseToTray"
                };
                let (key, _) = root.create_subkey_with_flags(PREFS, KEY_SET_VALUE)?;
                key.set_value(name, &u32::from(enabled))?;
                let (close, notify) = preferences()?;
                app.state::<crate::tray::Tray>().configure(close, notify);
            }
        }
        read(app)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn login_path_is_quoted_and_limited_in_utf16_units() {
            assert_eq!(
                command(Path::new(r"C:\办公 软件\uTalk.exe")).unwrap(),
                r#""C:\办公 软件\uTalk.exe""#
            );
            assert!(command(Path::new(&"😀".repeat(130))).is_err());
        }

        #[test]
        #[ignore = "uses a disposable, non-startup HKCU key on Windows"]
        fn temporary_settings_key_round_trip() {
            let root = RegKey::predef(HKEY_CURRENT_USER);
            let test_path = format!(r"Software\utalk-test-{}", uuid::Uuid::new_v4());
            let (key, disposition) = root
                .create_subkey_with_options_flags(
                    &test_path,
                    REG_OPTION_VOLATILE,
                    KEY_QUERY_VALUE | KEY_SET_VALUE,
                )
                .unwrap();
            assert_eq!(disposition, REG_CREATED_NEW_KEY);
            let path = Path::new(r"C:\测试 目录\uTalk.exe");
            let result = std::panic::catch_unwind(|| {
                assert!(read_flag(&key, "Notifications").unwrap());
                key.set_value("Notifications", &0u32).unwrap();
                assert!(!read_flag(&key, "Notifications").unwrap());
                assert!(read_flag(&key, "CloseToTray").unwrap());
                update_entry(&key, true, path).unwrap();
                assert_eq!(
                    key.get_value::<String, _>(ENTRY).unwrap(),
                    command(path).unwrap()
                );
                update_entry(&key, false, path).unwrap();
                update_entry(&key, false, path).unwrap();
                assert!(
                    optional(key.get_value::<String, _>(ENTRY))
                        .unwrap()
                        .is_none()
                );
                assert!(!read_flag(&key, "Notifications").unwrap());
            });
            drop(key);
            root.delete_subkey(&test_path).unwrap();
            result.unwrap();
        }
    }
}

#[cfg(windows)]
pub use windows::preferences;

#[tauri::command]
pub fn desktop_settings(app: AppHandle) -> Result<Settings, String> {
    #[cfg(windows)]
    return windows::read(&app).map_err(|e| format!("读取桌面设置失败。{e}"));
    #[cfg(not(windows))]
    {
        let _ = app;
        Err("桌面设置目前仅支持 Windows".into())
    }
}

#[tauri::command]
pub async fn set_desktop_setting(
    app: AppHandle,
    setting: Setting,
    enabled: bool,
) -> Result<Settings, String> {
    #[cfg(windows)]
    {
        let result =
            windows::apply(&app, setting, enabled).map_err(|e| format!("保存桌面设置失败。{e}"))?;
        crate::tray::refresh(&app, false).await;
        Ok(result)
    }
    #[cfg(not(windows))]
    {
        let _ = (app, setting, enabled);
        Err("桌面设置目前仅支持 Windows".into())
    }
}
