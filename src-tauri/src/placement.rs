//! Keep Windows' normal rectangle even when closing from the tray, maximized
//! or minimized. Get/SetWindowPlacement both use workspace coordinates.
use serde::{Deserialize, Serialize};
use std::{io::Write, mem::size_of};
use tauri::{AppHandle, Manager};
use windows_sys::Win32::{
    Foundation::RECT,
    UI::WindowsAndMessaging::{
        GetWindowPlacement, SW_SHOWMAXIMIZED, SW_SHOWNORMAL, SetWindowPlacement, WINDOWPLACEMENT,
        WPF_RESTORETOMAXIMIZED,
    },
};

const FILE: &str = "window.json";

#[derive(Serialize, Deserialize)]
struct Placement {
    monitor: Option<String>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    maximized: bool,
}

impl Placement {
    fn fit(&self, origin: (i32, i32), area: (u32, u32), scale: f64) -> Option<RECT> {
        if !self.x.is_finite()
            || !self.y.is_finite()
            || !(100.0..=32768.0).contains(&self.width)
            || !(100.0..=32768.0).contains(&self.height)
            || area.0 == 0
            || area.1 == 0
        {
            return None;
        }
        let axis = |offset: f64, len: f64, min: f64, extent: u32, screen: i32| {
            let size = ((len.max(min) * scale).round() as i32).min(extent as i32);
            let start = ((offset * scale).round() as i32).clamp(0, extent as i32 - size);
            (screen + start, screen + start + size)
        };
        let (left, right) = axis(self.x, self.width, 760., area.0, origin.0);
        let (top, bottom) = axis(self.y, self.height, 510., area.1, origin.1);
        Some(RECT {
            left,
            top,
            right,
            bottom,
        })
    }
}

pub fn save(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let (Ok(dir), Ok(handle), Ok(Some(monitor))) = (
        app.path().app_local_data_dir(),
        window.hwnd(),
        window.current_monitor(),
    ) else {
        return;
    };
    let mut data = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // The main window owns the live HWND during close/exit notification.
    if unsafe { GetWindowPlacement(handle.0, &mut data) } == 0 {
        return;
    }
    let rect = data.rcNormalPosition;
    let scale = monitor.scale_factor();
    let pos = monitor.position();
    let saved = Placement {
        monitor: monitor.name().cloned(),
        x: f64::from(rect.left - pos.x) / scale,
        y: f64::from(rect.top - pos.y) / scale,
        width: f64::from(rect.right - rect.left) / scale,
        height: f64::from(rect.bottom - rect.top) / scale,
        maximized: data.showCmd == SW_SHOWMAXIMIZED as u32
            || (data.flags & WPF_RESTORETOMAXIMIZED) != 0,
    };
    let Ok(mut out) = tempfile::NamedTempFile::new_in(&dir) else {
        return;
    };
    if serde_json::to_writer(&mut out, &saved).is_ok() && out.flush().is_ok() {
        let _ = out.persist(dir.join(FILE));
    }
}

pub fn restore(app: &AppHandle) {
    let (Some(window), Ok(dir)) = (
        app.get_webview_window("main"),
        app.path().app_local_data_dir(),
    ) else {
        return;
    };
    let Ok(file) = std::fs::File::open(dir.join(FILE)) else {
        return;
    };
    let Ok(saved) = serde_json::from_reader::<_, Placement>(file) else {
        return;
    };
    let (Ok(handle), Ok(monitors)) = (window.hwnd(), window.available_monitors()) else {
        return;
    };
    let Some(screen) = monitors
        .into_iter()
        .find(|m| m.name().is_some() && m.name() == saved.monitor.as_ref())
        .or_else(|| window.primary_monitor().ok().flatten())
    else {
        return;
    };
    let pos = screen.position();
    let size = screen.work_area().size;
    let Some(rect) = saved.fit(
        (pos.x, pos.y),
        (size.width, size.height),
        screen.scale_factor(),
    ) else {
        return;
    };
    let data = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        showCmd: if saved.maximized {
            SW_SHOWMAXIMIZED
        } else {
            SW_SHOWNORMAL
        } as u32,
        rcNormalPosition: rect,
        ..Default::default()
    };
    // Only the bounded rectangle and normal/maximized state come from disk.
    unsafe {
        SetWindowPlacement(handle.0, &data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restore_handles_scaled_negative_origin_and_missing_display() {
        let mut p = Placement {
            monitor: None,
            x: 100.,
            y: 50.,
            width: 900.,
            height: 600.,
            maximized: false,
        };
        let r = p.fit((-1920, 0), (1920, 1040), 1.5).unwrap();
        assert_eq!((r.left, r.top, r.right, r.bottom), (-1770, 75, -420, 975));
        p.x = 3200.;
        p.y = -500.;
        let r = p.fit((0, 0), (1280, 720), 1.).unwrap();
        assert_eq!((r.left, r.top, r.right, r.bottom), (380, 0, 1280, 600));
        let r = p.fit((0, 0), (1280, 720), 2.).unwrap();
        assert_eq!((r.left, r.top, r.right, r.bottom), (0, 0, 1280, 720));
        p.width = -50.;
        assert!(p.fit((0, 0), (1280, 720), 1.).is_none());
    }
}
