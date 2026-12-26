//! The portable Windows build uses one shell icon for the menu and notifications.
//! All Shell calls and the window subclass live on the Tauri UI thread.
use std::{
    cell::RefCell,
    ptr::null,
    sync::{
        LazyLock,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{AppHandle, Manager, WindowEvent};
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
                    WM_CONTEXTMENU | WM_RBUTTONUP => menu(hwnd, &app),
                    _ => {}
                }
            } else if !register(hwnd, &app.state::<Tray>()) {
                show(&app);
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
    tray.close_to_tray.store(true, Ordering::Relaxed);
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
                && state.available.load(Ordering::Relaxed)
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
            if !app.state::<Tray>().available.load(Ordering::Relaxed) {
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
