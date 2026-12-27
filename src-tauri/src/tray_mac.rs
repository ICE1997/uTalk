//! macOS counterpart of the Windows tray: a menu bar item, the Dock badge and
//! Notification Center. Keeps the same interface as `tray.rs` so callers only
//! differ by `cfg`. All AppKit calls run on the main thread.
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, Ordering};
use tauri::{
    AppHandle, Emitter, Manager, WindowEvent,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{TrayIcon, TrayIconBuilder},
};
use tauri_plugin_notification::NotificationExt;

const UNREAD: u8 = 0;
const REMINDER: u8 = 1;
const NONE: u8 = u8::MAX;
const TRAY_ID: &str = "main";

pub struct Tray {
    available: AtomicBool,
    close_to_tray: AtomicBool,
    unread: AtomicI64,
    refresh_lock: tokio::sync::Mutex<()>,
    notifications: AtomicBool,
    // The kind of the most recent notification not yet acted on.
    alert: AtomicU8,
    last_alert: std::sync::Mutex<Option<std::time::Instant>>,
}

impl Default for Tray {
    fn default() -> Self {
        Self {
            available: AtomicBool::new(false),
            close_to_tray: AtomicBool::new(true),
            unread: AtomicI64::new(0),
            refresh_lock: tokio::sync::Mutex::new(()),
            notifications: AtomicBool::new(true),
            alert: AtomicU8::new(NONE),
            last_alert: std::sync::Mutex::new(None),
        }
    }
}

impl Tray {
    pub fn available(&self) -> bool {
        self.available.load(Ordering::Relaxed)
    }

    pub fn configure(&self, close_to_tray: bool, notifications: bool) {
        self.close_to_tray.store(close_to_tray, Ordering::Relaxed);
        self.notifications.store(notifications, Ordering::Relaxed);
    }
}

/// Visible, not minimized and key: the user can see new messages arrive.
pub fn focused(window: &tauri::WebviewWindow) -> Result<bool, String> {
    let visible = window.is_visible().map_err(|e| e.to_string())?;
    let minimized = window.is_minimized().map_err(|e| e.to_string())?;
    let focused = window.is_focused().map_err(|e| e.to_string())?;
    Ok(visible && !minimized && focused)
}

fn should_alert(
    last: &mut Option<std::time::Instant>,
    now: std::time::Instant,
    count: i64,
    incoming: bool,
    enabled: bool,
    focused: bool,
) -> bool {
    if !incoming
        || count == 0
        || !enabled
        || focused
        || last.is_some_and(|time| now.duration_since(time).as_secs() < 3)
    {
        return false;
    }
    *last = Some(now);
    true
}

fn post(app: &AppHandle, kind: u8, title: &str, body: &str) {
    let tray = app.state::<Tray>();
    if app
        .notification()
        .builder()
        .title(title)
        .body(body)
        .show()
        .is_ok()
    {
        tray.alert.store(kind, Ordering::Relaxed);
    }
}

pub fn reminder(app: &AppHandle) {
    let tray = app.state::<Tray>();
    if !tray.notifications.load(Ordering::Relaxed) {
        return;
    }
    if let Some(main) = app.get_webview_window("main")
        && focused(&main).unwrap_or(false)
    {
        return;
    }
    post(
        app,
        REMINDER,
        "uTalk · 稍后提醒",
        "有消息到了提醒时间，请打开 uTalk 查看。",
    );
}

fn menu(app: &AppHandle, unread: i64) -> tauri::Result<Menu<tauri::Wry>> {
    let menu = Menu::new(app)?;
    menu.append(&MenuItem::with_id(
        app,
        "open",
        "打开 uTalk",
        true,
        None::<&str>,
    )?)?;
    if unread > 0 {
        let label = format!("查看未读消息 ({unread})");
        menu.append(&MenuItem::with_id(
            app,
            "unread",
            label,
            true,
            None::<&str>,
        )?)?;
    }
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(
        app,
        "quit",
        "退出 uTalk",
        true,
        None::<&str>,
    )?)?;
    Ok(menu)
}

fn icon(app: &AppHandle) -> Option<TrayIcon> {
    app.tray_by_id(TRAY_ID)
}

fn update(app: &AppHandle, count: i64, incoming: bool, preview: Option<String>) -> bool {
    let Some(main) = app.get_webview_window("main") else {
        return false;
    };
    let tray = app.state::<Tray>();
    tray.unread.store(count, Ordering::Relaxed);
    let title = format!("uTalk {}", app.package_info().version);
    let label = if count == 0 {
        title
    } else {
        format!("({count}) {title}")
    };
    let _ = main.set_title(&label);
    let _ = main.set_badge_count((count > 0).then_some(count));
    if let Some(item) = icon(app) {
        let _ = item.set_tooltip(Some(&label));
        let _ = item.set_title((count > 0).then(|| count.to_string()));
        if let Ok(menu) = menu(app, count) {
            let _ = item.set_menu(Some(menu));
        }
    }
    let enabled = tray.notifications.load(Ordering::Relaxed);
    if should_alert(
        &mut tray.last_alert.lock().unwrap_or_else(|e| e.into_inner()),
        std::time::Instant::now(),
        count,
        incoming,
        enabled,
        focused(&main).unwrap_or(false),
    ) {
        let body = preview
            .filter(|_| app.state::<crate::security::Vault>().preview())
            .unwrap_or_else(|| format!("你有 {count} 条未读消息，点击查看。"));
        post(app, UNREAD, "uTalk · 新消息", &body);
    } else if count == 0 && tray.alert.load(Ordering::Relaxed) == UNREAD {
        tray.alert.store(NONE, Ordering::Relaxed);
    }
    true
}

pub async fn refresh(app: &AppHandle, incoming: bool) {
    notify(app, incoming, None).await;
}

pub async fn notify(app: &AppHandle, incoming: bool, preview: Option<String>) {
    let tray = app.state::<Tray>();
    let _guard = tray.refresh_lock.lock().await;
    let Ok(count) = app.state::<utalk_storage::History>().unread_total().await else {
        return;
    };
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        update(&handle, count, incoming, preview);
    });
}

pub fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn open_unread(app: &AppHandle) {
    let _ = app.emit("utalk-unread", ());
    show(app);
}

/// The app became active: a notification click, the Dock or the app switcher.
/// Act on an outstanding notification first, and never leave the user facing
/// an active app without a window.
fn activated(app: &AppHandle) {
    match app.state::<Tray>().alert.swap(NONE, Ordering::Relaxed) {
        REMINDER => {
            show(app);
            let _ = app.emit("utalk-open-reminders", ());
        }
        UNREAD => open_unread(app),
        _ => {
            if let Some(main) = app.get_webview_window("main")
                && !main.is_visible().unwrap_or(true)
            {
                show(app);
            }
        }
    }
}

/// Dock icon clicked while the app was already running.
pub fn reopen(app: &AppHandle) {
    activated(app);
}

fn observe_activation(app: &AppHandle) {
    use block2::RcBlock;
    use objc2_app_kit::NSApplicationDidBecomeActiveNotification;
    use objc2_foundation::{NSNotification, NSNotificationCenter, NSOperationQueue};
    use std::ptr::NonNull;

    let handle = app.clone();
    let block = RcBlock::new(move |_: NonNull<NSNotification>| activated(&handle));
    // SAFETY: called on the main thread during setup. The observer and its
    // block intentionally live for the remainder of the process.
    unsafe {
        let center = NSNotificationCenter::defaultCenter();
        let token = center.addObserverForName_object_queue_usingBlock(
            Some(NSApplicationDidBecomeActiveNotification),
            None,
            Some(&NSOperationQueue::mainQueue()),
            &block,
        );
        std::mem::forget(token);
    }
}

pub fn install(app: &AppHandle) -> tauri::Result<()> {
    let Some(window) = app.get_webview_window("main") else {
        return Ok(());
    };
    let tray = app.state::<Tray>();
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("uTalk")
        .menu(&menu(app, 0)?)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show(app),
            "unread" => open_unread(app),
            "quit" => app.exit(0),
            _ => {}
        });
    if let Some(image) = app.default_window_icon() {
        builder = builder.icon(image.clone());
    }
    tray.available
        .store(builder.build(app).is_ok(), Ordering::Relaxed);
    observe_activation(app);
    let handle = app.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event {
            let state = handle.state::<Tray>();
            if state.close_to_tray.load(Ordering::Relaxed)
                && state.available()
                && let Some(main) = handle.get_webview_window("main")
                && main.hide().is_ok()
            {
                api.prevent_close();
            }
        }
    });
    Ok(())
}

pub fn remove(app: &AppHandle) {
    if let Some(item) = app.remove_tray_by_id(TRAY_ID) {
        drop(item);
    }
    app.state::<Tray>()
        .available
        .store(false, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn alerts_are_rate_limited_and_skipped_when_focused_or_disabled() {
        let now = Instant::now();
        let mut last = None;
        assert!(!should_alert(&mut last, now, 1, true, true, true));
        assert!(!should_alert(&mut last, now, 1, true, false, false));
        assert!(!should_alert(&mut last, now, 0, true, true, false));
        assert!(!should_alert(&mut last, now, 1, false, true, false));
        assert!(should_alert(&mut last, now, 1, true, true, false));
        assert!(!should_alert(
            &mut last,
            now + Duration::from_secs(1),
            2,
            true,
            true,
            false
        ));
        assert!(should_alert(
            &mut last,
            now + Duration::from_secs(4),
            2,
            true,
            true,
            false
        ));
    }
}
