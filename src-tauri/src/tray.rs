//! The background icon on Windows (notification area) and macOS (menu bar),
//! built on Tauri's tray icon. Alerts go through the notification plugin, which
//! reports a click so it can open the unread conversation or the reminders.
//! All icon and window calls run on the main thread.
use crate::error::{CommandError, CommandResult};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, Ordering};
use tauri::{
    AppHandle, Emitter, Manager, WindowEvent,
    image::Image,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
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
    // The kind of the most recent alert not yet acted on.
    alert: AtomicU8,
    last_alert: std::sync::Mutex<Option<std::time::Instant>>,
}

impl Default for Tray {
    fn default() -> Self {
        Self {
            available: AtomicBool::new(false),
            close_to_tray: AtomicBool::new(false),
            unread: AtomicI64::new(0),
            refresh_lock: tokio::sync::Mutex::new(()),
            notifications: AtomicBool::new(false),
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

/// Visible, not minimized and focused: the user can see new messages arrive.
/// WebView focus events can lag a native hide or minimize, so ask the window.
pub fn focused(window: &tauri::WebviewWindow) -> CommandResult<bool> {
    let visible = window.is_visible().map_err(CommandError::from)?;
    let minimized = window.is_minimized().map_err(CommandError::from)?;
    let focused = window.is_focused().map_err(CommandError::from)?;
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

/// The Windows notification area shows the colored application icon, with a
/// red dot for unread messages. The macOS menu bar expects a monochrome
/// template image that the system tints for light and dark menu bars.
fn icon(app: &AppHandle, unread: bool) -> Option<Image<'static>> {
    #[cfg(target_os = "macos")]
    {
        let _ = app;
        let bytes: &[u8] = if unread {
            include_bytes!("../icons/tray-unread.png")
        } else {
            include_bytes!("../icons/tray.png")
        };
        Image::from_bytes(bytes).ok()
    }
    #[cfg(not(target_os = "macos"))]
    app.default_window_icon().map(|image| {
        if unread {
            badged(image)
        } else {
            image.clone().to_owned()
        }
    })
}

/// A 32×32 copy of the application icon with an unread dot. The shared icon
/// itself is never modified.
#[cfg(any(not(target_os = "macos"), test))]
fn badged(icon: &Image<'_>) -> Image<'static> {
    const SIDE: usize = 32;
    let mut pixels = vec![0u8; SIDE * SIDE * 4];
    let width = icon.width() as usize;
    let height = icon.height() as usize;
    for y in 0..SIDE {
        for x in 0..SIDE {
            let offset = 4 * ((y * height / SIDE) * width + x * width / SIDE);
            let rgba = &icon.rgba()[offset..offset + 4];
            let d = x.abs_diff(24).pow(2) + y.abs_diff(7).pow(2);
            let color = match d {
                0..=36 => [235, 61, 60, 255],
                37..=60 => [255; 4],
                _ => [rgba[0], rgba[1], rgba[2], rgba[3]],
            };
            let i = 4 * (y * SIDE + x);
            pixels[i..i + 4].copy_from_slice(&color);
        }
    }
    Image::new_owned(pixels, SIDE as u32, SIDE as u32)
}

fn post(app: &AppHandle, kind: u8, title: &str, body: &str) {
    if app
        .notification()
        .builder()
        .title(title)
        .body(body)
        .show()
        .is_ok()
    {
        app.state::<Tray>().alert.store(kind, Ordering::Relaxed);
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
    // The Dock badge. Windows has no equivalent and ignores it.
    #[cfg(target_os = "macos")]
    let _ = main.set_badge_count((count > 0).then_some(count));
    if !tray.available() {
        return false;
    }
    let Some(item) = app.tray_by_id(TRAY_ID) else {
        return false;
    };
    let _ = item.set_tooltip(Some(&label));
    // Text beside the macOS menu bar icon. Windows ignores it.
    let _ = item.set_title((count > 0).then(|| count.to_string()));
    // Drawn as a template on macOS; a plain icon elsewhere.
    if let Some(image) = icon(app, count > 0) {
        let _ = item.set_icon_templated(Some(image));
    }
    if let Ok(menu) = menu(app, count) {
        let _ = item.set_menu(Some(menu));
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
    // Order snapshots even if a read command races the journal writer. Never
    // wait on the UI thread from the writer during shutdown.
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

/// Open what the most recent alert pointed at. Returns false when no alert
/// is outstanding.
fn act_on_alert(app: &AppHandle) -> bool {
    match app.state::<Tray>().alert.swap(NONE, Ordering::Relaxed) {
        REMINDER => {
            show(app);
            let _ = app.emit("utalk-open-reminders", ());
            true
        }
        UNREAD => {
            open_unread(app);
            true
        }
        _ => false,
    }
}

/// The app became active or its Dock icon was clicked (macOS only): act on an
/// outstanding alert, and never leave the user facing an app without a window.
#[cfg(target_os = "macos")]
pub fn reopen(app: &AppHandle) {
    if !act_on_alert(app)
        && let Some(main) = app.get_webview_window("main")
        && !main.is_visible().unwrap_or(true)
    {
        show(app);
    }
}

// Notification Center reports a click as app activation, possibly before or
// instead of the plugin's action callback.
#[cfg(target_os = "macos")]
fn observe_activation(app: &AppHandle) {
    use block2::RcBlock;
    use objc2_app_kit::NSApplicationDidBecomeActiveNotification;
    use objc2_foundation::{NSNotification, NSNotificationCenter, NSOperationQueue};
    use std::ptr::NonNull;

    let handle = app.clone();
    let block = RcBlock::new(move |_: NonNull<NSNotification>| reopen(&handle));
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
    // Windows: left click opens the window, right click the menu.
    // macOS: any click on a menu bar item opens its menu.
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("uTalk")
        .menu(&menu(app, 0)?)
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show(app),
            "unread" => open_unread(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|icon, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
                && !cfg!(target_os = "macos")
            {
                show(icon.app_handle());
            }
        });
    if let Some(image) = icon(app, false) {
        // Drawn as a template on macOS; a plain icon elsewhere.
        builder = builder.icon_templated(image);
    }
    let ok = builder.build(app).is_ok();
    app.state::<Tray>().available.store(ok, Ordering::Relaxed);

    let handle = app.clone();
    let _ = app.notification().on_action(move |_| {
        let app = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            act_on_alert(&app);
        });
    });
    #[cfg(target_os = "macos")]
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

// A menu exit can end the event loop before the main window is destroyed.
pub fn remove(app: &AppHandle) {
    if app.state::<Tray>().available.swap(false, Ordering::Relaxed) {
        drop(app.remove_tray_by_id(TRAY_ID));
    }
}

#[cfg(test)]
mod alerts {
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
        let soon = now + Duration::from_secs(1);
        assert!(!should_alert(&mut last, soon, 2, true, true, false));
        let later = now + Duration::from_secs(4);
        assert!(should_alert(&mut last, later, 2, true, true, false));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn menu_bar_icons_are_monochrome_templates() {
        for unread in [false, true] {
            let image = Image::from_bytes(if unread {
                include_bytes!("../icons/tray-unread.png")
            } else {
                include_bytes!("../icons/tray.png")
            })
            .unwrap();
            assert_eq!((image.width(), image.height()), (44, 44));
            // Only alpha carries the shape; every visible pixel is black.
            assert!(
                image
                    .rgba()
                    .chunks(4)
                    .all(|p| p[3] == 0 || p[..3] == [0, 0, 0])
            );
        }
    }

    #[test]
    fn badge_keeps_the_icon_and_adds_a_red_dot() {
        let icon = Image::new_owned([10, 20, 30, 255].repeat(64 * 64), 64, 64);
        let badge = badged(&icon);
        assert_eq!((badge.width(), badge.height()), (32, 32));
        let px = |x: usize, y: usize| &badge.rgba()[4 * (y * 32 + x)..4 * (y * 32 + x) + 4];
        assert_eq!(px(0, 31), [10, 20, 30, 255]);
        assert_eq!(px(24, 7), [235, 61, 60, 255]);
    }
}

// Needs an interactive Windows shell and WebView2.
#[cfg(all(test, windows))]
mod tests;
