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

#[cfg(target_os = "macos")]
mod macos {
    //! Preferences live next to the history. Launch at login uses a per-user
    //! LaunchAgent that names the current executable, like the Windows Run key.
    use super::*;
    use std::{
        io,
        path::{Path, PathBuf},
    };
    use tauri::Manager;

    const ENTRY: &str = "local.utalk.desktop";

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Prefs {
        close_to_tray: bool,
        notifications: bool,
    }
    impl Default for Prefs {
        fn default() -> Self {
            Self {
                close_to_tray: true,
                notifications: true,
            }
        }
    }

    fn home() -> io::Result<PathBuf> {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| io::Error::other("无法确定用户目录"))
    }
    fn prefs_path() -> io::Result<PathBuf> {
        Ok(home()?
            .join("Library/Application Support")
            .join(ENTRY)
            .join("desktop.json"))
    }
    fn agent_path() -> io::Result<PathBuf> {
        Ok(home()?
            .join("Library/LaunchAgents")
            .join(format!("{ENTRY}.plist")))
    }

    fn load() -> io::Result<Prefs> {
        match std::fs::read(prefs_path()?) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes).unwrap_or_default()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Prefs::default()),
            Err(e) => Err(e),
        }
    }

    pub fn preferences() -> io::Result<(bool, bool)> {
        let p = load()?;
        Ok((p.close_to_tray, p.notifications))
    }

    fn escape(s: &str) -> String {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }

    pub(super) fn agent(path: &Path) -> io::Result<String> {
        let path = path
            .to_str()
            .ok_or_else(|| io::Error::other("启动路径编码无效"))?;
        Ok(format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{ENTRY}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{}</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>ProcessType</key>
	<string>Interactive</string>
</dict>
</plist>
"#,
            escape(path)
        ))
    }

    // Read back only the program this agent launches.
    pub(super) fn program(plist: &str) -> Option<String> {
        let args = plist.split("<key>ProgramArguments</key>").nth(1)?;
        let value = args.split("<string>").nth(1)?.split("</string>").next()?;
        Some(
            value
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&amp;", "&"),
        )
    }

    pub fn read(app: &AppHandle) -> io::Result<Settings> {
        let (close_to_tray, notifications) = preferences()?;
        let entry = match std::fs::read_to_string(agent_path()?) {
            Ok(text) => Some(program(&text).unwrap_or_default()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let current = std::env::current_exe()?;
        let moved = entry
            .as_ref()
            .is_some_and(|value| Path::new(value) != current);
        Ok(Settings {
            close_to_tray,
            notifications,
            tray_available: app.state::<crate::tray::Tray>().available(),
            autostart: entry.is_some(),
            moved,
        })
    }

    pub fn apply(app: &AppHandle, setting: Setting, enabled: bool) -> io::Result<Settings> {
        match setting {
            Setting::Autostart => {
                let path = agent_path()?;
                if enabled {
                    std::fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
                    crate::protection::save(
                        &path,
                        agent(&std::env::current_exe()?)?.as_bytes(),
                        true,
                    )?;
                } else {
                    match std::fs::remove_file(&path) {
                        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                        _ => {}
                    }
                }
            }
            Setting::Notifications | Setting::CloseToTray => {
                let mut prefs = load()?;
                if matches!(setting, Setting::Notifications) {
                    prefs.notifications = enabled;
                } else {
                    prefs.close_to_tray = enabled;
                }
                let path = prefs_path()?;
                std::fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
                crate::protection::save(&path, &serde_json::to_vec_pretty(&prefs)?, true)?;
                app.state::<crate::tray::Tray>()
                    .configure(prefs.close_to_tray, prefs.notifications);
            }
        }
        read(app)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn launch_agent_round_trips_paths_with_markup_and_spaces() {
            let path = Path::new("/Applications/办公 & <测试>/uTalk.app/Contents/MacOS/uTalk");
            let plist = agent(path).unwrap();
            assert!(plist.contains("&amp; &lt;测试&gt;"));
            assert_eq!(program(&plist).as_deref(), path.to_str());
        }
    }
}

#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(windows)]
use windows as platform;

#[cfg(any(windows, target_os = "macos"))]
pub use platform::preferences;

#[tauri::command]
pub fn desktop_settings(app: AppHandle) -> Result<Settings, String> {
    #[cfg(any(windows, target_os = "macos"))]
    return platform::read(&app).map_err(|e| format!("读取桌面设置失败。{e}"));
    #[cfg(not(any(windows, target_os = "macos")))]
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
    #[cfg(any(windows, target_os = "macos"))]
    {
        let result = platform::apply(&app, setting, enabled)
            .map_err(|e| format!("保存桌面设置失败。{e}"))?;
        crate::tray::refresh(&app, false).await;
        Ok(result)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (app, setting, enabled);
        Err("桌面设置目前仅支持 Windows".into())
    }
}
