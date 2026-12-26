//! The portable Windows build uses one shell icon for the menu and notifications.
//! All Shell calls and the window subclass live on the Tauri UI thread.
use std::{
    cell::RefCell,
    ptr::null,
    sync::{
        LazyLock,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
};
use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

const CALLBACK: u32 = WM_APP + 146;
const ICON_ID: u32 = 1;
const KEY_SELECT: u32 = NIN_SELECT | 1;
static TASKBAR_CREATED: LazyLock<u32> =
    LazyLock::new(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });

thread_local! {
    // The application has a single main HWND. Never keep a borrow across a
    // Win32 call, which may pump messages and re-enter the subclass.
    static OWNER: RefCell<Option<AppHandle>> = const { RefCell::new(None) };
}

#[derive(Default)]
pub struct Tray {
    available: AtomicBool,
    close_to_tray: AtomicBool,
    unread: AtomicI64,
    refresh_lock: tokio::sync::Mutex<()>,
    notifications: AtomicBool,
    last_alert: std::sync::Mutex<Option<std::time::Instant>>,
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

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        ..Default::default()
    }
}

fn wide<const N: usize>(s: &str) -> [u16; N] {
    let mut data = [0; N];
    for (out, unit) in data.iter_mut().take(N - 1).zip(s.encode_utf16()) {
        *out = unit;
    }
    data
}

fn register(hwnd: HWND, tray: &Tray) -> bool {
    let mut data = icon_data(hwnd);
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
    data.uCallbackMessage = CALLBACK;
    data.szTip = wide("uTalk");
    // Tauri embeds the icon as a shared resource in this executable.
    unsafe {
        let id = tauri::utils::platform::WINDOWS_APP_ICON_RESOURCE_ID;
        data.hIcon = LoadIconW(GetModuleHandleW(null()), id as usize as _);
        let ok = !data.hIcon.is_null() && Shell_NotifyIconW(NIM_ADD, &data) != 0;
        if ok {
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
        tray.available.store(ok, Ordering::Relaxed);
        ok
    }
}

pub fn foreground(hwnd: HWND) -> bool {
    unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 && GetForegroundWindow() == hwnd }
}

fn open_unread(app: &AppHandle) {
    let _ = app.emit("utalk-unread", ());
    show(app);
}

// Shell copies the HICON. Render the unread dot onto an independent 32-bit
// BGRA buffer so neither the window nor the shared resource is modified.
fn badged_icon(icon: &tauri::image::Image<'_>) -> HICON {
    const SIDE: usize = 32;
    let mut pixels = [0u8; SIDE * SIDE * 4];
    let mask = [0u8; SIDE * SIDE / 8];
    let width = icon.width() as usize;
    let height = icon.height() as usize;
    for y in 0..SIDE {
        for x in 0..SIDE {
            let offset = 4 * ((y * height / SIDE) * width + x * width / SIDE);
            let rgba = &icon.rgba()[offset..offset + 4];
            let d = x.abs_diff(24).pow(2) + y.abs_diff(7).pow(2);
            let color = match d {
                0..=36 => [60, 61, 235, 255],
                37..=60 => [255; 4],
                _ => [rgba[2], rgba[1], rgba[0], rgba[3]],
            };
            let i = 4 * (y * SIDE + x);
            pixels[i..i + 4].copy_from_slice(&color);
        }
    }
    unsafe {
        CreateIcon(
            GetModuleHandleW(null()),
            SIDE as i32,
            SIDE as i32,
            1,
            32,
            mask.as_ptr(),
            pixels.as_ptr(),
        )
    }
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

fn update(app: &AppHandle, count: i64, incoming: bool) -> bool {
    let Some(main) = app.get_webview_window("main") else {
        return false;
    };
    let Ok(raw) = main.hwnd() else { return false };
    let hwnd = raw.0;
    let tray = app.state::<Tray>();
    tray.unread.store(count, Ordering::Relaxed);
    let title = format!("uTalk {}", app.package_info().version);
    let label = if count == 0 {
        title
    } else {
        format!("({count}) {title}")
    };
    let _ = main.set_title(&label);
    if !tray.available.load(Ordering::Relaxed) {
        return false;
    }
    let mut data = icon_data(hwnd);
    data.uFlags = NIF_TIP | NIF_SHOWTIP;
    data.szTip = wide(&label);
    let enabled = tray.notifications.load(Ordering::Relaxed);
    if should_alert(
        &mut tray.last_alert.lock().unwrap_or_else(|e| e.into_inner()),
        std::time::Instant::now(),
        count,
        incoming,
        enabled,
        foreground(hwnd),
    ) {
        data.uFlags |= NIF_INFO | NIF_REALTIME;
        data.dwInfoFlags = NIIF_INFO | NIIF_RESPECT_QUIET_TIME;
        data.szInfoTitle = wide("uTalk · 新消息");
        data.szInfo = wide(&format!("你有 {count} 条未读消息，点击查看。"));
    } else if count == 0 || !enabled {
        data.uFlags |= NIF_INFO; // empty text dismisses any outstanding alert
    }
    unsafe {
        data.hIcon = if count > 0 {
            app.default_window_icon()
                .map(badged_icon)
                .unwrap_or_default()
        } else {
            let id = tauri::utils::platform::WINDOWS_APP_ICON_RESOURCE_ID;
            LoadIconW(GetModuleHandleW(null()), id as usize as _)
        };
        if !data.hIcon.is_null() {
            data.uFlags |= NIF_ICON;
        }
        let ok = Shell_NotifyIconW(NIM_MODIFY, &data) != 0;
        if count > 0 && !data.hIcon.is_null() {
            DestroyIcon(data.hIcon);
        }
        ok
    }
}

pub async fn refresh(app: &AppHandle, incoming: bool) {
    // Order snapshots even if a read command races the journal writer. Never
    // wait on the UI thread from the writer during shutdown.
    let tray = app.state::<Tray>();
    let _guard = tray.refresh_lock.lock().await;
    let Ok(count) = app.state::<utalk_storage::History>().unread_total().await else {
        return;
    };
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        update(&handle, count, incoming);
    });
}

pub fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn menu(hwnd: HWND, app: &AppHandle) {
    // TrackPopupMenu returns a command ID synchronously. The menu and all
    // string buffers are valid until it returns.
    let choice = unsafe {
        let popup = CreatePopupMenu();
        if popup.is_null() {
            return;
        }
        AppendMenuW(popup, MF_STRING, 1, w!("打开 uTalk"));
        let unread = app.state::<Tray>().unread.load(Ordering::Relaxed);
        if unread > 0 {
            let label = wide::<64>(&format!("查看未读消息 ({unread})"));
            AppendMenuW(popup, MF_STRING, 3, label.as_ptr());
        }
        AppendMenuW(popup, MF_SEPARATOR, 0, null());
        AppendMenuW(popup, MF_STRING, 2, w!("退出 uTalk"));
        let mut pos = POINT::default();
        GetCursorPos(&mut pos);
        SetForegroundWindow(hwnd);
        let selected = TrackPopupMenu(
            popup,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            pos.x,
            pos.y,
            0,
            hwnd,
            null(),
        );
        DestroyMenu(popup);
        PostMessageW(hwnd, WM_NULL, 0, 0);
        selected
    };
    match choice {
        1 => show(app),
        2 => app.exit(0),
        3 => open_unread(app),
        _ => {}
    }
}

unsafe extern "system" fn subclass(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if msg == WM_NCDESTROY {
        OWNER.with(|slot| slot.take());
        unsafe {
            RemoveWindowSubclass(hwnd, Some(subclass), id);
            Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd));
        }
    } else if msg == CALLBACK || (msg != 0 && msg == *TASKBAR_CREATED) {
        if let Some(app) = OWNER.with(|slot| slot.borrow().clone()) {
            if msg == CALLBACK {
                match l as u32 & 0xffff {
                    // NIN_KEYSELECT = NIN_SELECT | NINF_KEY.
                    NIN_SELECT | KEY_SELECT | WM_LBUTTONUP => show(&app),
                    NIN_BALLOONUSERCLICK => open_unread(&app),
                    WM_CONTEXTMENU | WM_RBUTTONUP => menu(hwnd, &app),
                    _ => {}
                }
            } else if !register(hwnd, &app.state::<Tray>()) {
                show(&app);
            } else {
                let count = app.state::<Tray>().unread.load(Ordering::Relaxed);
                update(&app, count, false);
            }
        }
        return 0;
    }
    unsafe { DefSubclassProc(hwnd, msg, w, l) }
}

pub fn install(app: &AppHandle) -> tauri::Result<()> {
    let Some(window) = app.get_webview_window("main") else {
        return Ok(());
    };
    let hwnd = window.hwnd()?.0;
    let tray = app.state::<Tray>();
    if unsafe { SetWindowSubclass(hwnd, Some(subclass), ICON_ID as usize, 0) } == 0 {
        return Ok(());
    }
    OWNER.with(|slot| slot.replace(Some(app.clone())));
    register(hwnd, &tray);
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tauri::{Builder, RunEvent, WebviewUrl};

    #[test]
    fn only_live_background_messages_trigger_rate_limited_alerts() {
        let now = std::time::Instant::now();
        let mut last = None;
        for (n, incoming, enabled, focused) in [
            (3, false, true, false),
            (0, true, true, false),
            (1, true, false, false),
            (1, true, true, true),
        ] {
            assert!(!should_alert(&mut last, now, n, incoming, enabled, focused));
        }
        assert!(should_alert(&mut last, now, 1, true, true, false));
        assert!(!should_alert(&mut last, now, 2, true, true, false));
        assert!(should_alert(
            &mut last,
            now + Duration::from_secs(3),
            3,
            true,
            true,
            false
        ));
    }

    // Uses an isolated, blank WebView. No user data, LAN discovery or Run key.
    #[test]
    #[ignore = "requires an interactive Windows shell and WebView2"]
    fn shell_icon_and_close_to_tray() {
        let mut context = tauri::generate_context!();
        let config = context.config_mut();
        config.identifier = "local.utalk.tray-test".into();
        let main = &mut config.app.windows[0];
        main.visible = false;
        main.url = WebviewUrl::External("about:blank".parse().unwrap());
        let app = Builder::default()
            .any_thread()
            .manage(Tray::default())
            .setup(|app| {
                app.state::<Tray>().configure(true, false);
                install(app.handle())?;
                Ok(())
            })
            .build(context)
            .unwrap();
        let code = app.run_return(|app, event| {
            if !matches!(event, RunEvent::Ready) {
                return;
            }
            let main = app.get_webview_window("main").unwrap();
            if !app.state::<Tray>().available.load(Ordering::Relaxed)
                || !update(app, 7, false)
                || !main.title().unwrap_or_default().starts_with("(7)")
                || !update(app, 0, false)
                || !main.title().unwrap_or_default().starts_with("uTalk")
            {
                app.exit(2);
                return;
            }
            let handle = app.clone();
            std::thread::spawn(move || {
                let _ = main.close();
                std::thread::sleep(Duration::from_millis(350));
                let hidden = handle.get_webview_window("main").is_some()
                    && matches!(main.is_visible(), Ok(false));
                handle.exit(if hidden { 31 } else { 3 });
            });
        });
        // A normal close would return zero instead of our deliberate exit code.
        assert_eq!(code, 31);
    }
}
