//! 扫描其他网段: probe a private range for 内网通 and uTalk, so the /24
//! networks that answer can be saved as 定向网段.
use crate::error::{CommandError, CommandResult};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tauri::{AppHandle, Emitter, State};
use utalk_core::scan::{self, Found, Range};
use utalk_storage::History;

/// The running scan's stop flag; one scan at a time.
#[derive(Default)]
pub struct Scans(std::sync::Mutex<Option<Arc<AtomicBool>>>);

#[derive(Clone, serde::Serialize)]
struct Progress {
    done: usize,
    total: usize,
}

#[tauri::command]
pub async fn scan_networks(
    app: AppHandle,
    scans: State<'_, Scans>,
    db: State<'_, History>,
    range: String,
) -> CommandResult<Vec<Found>> {
    let range = Range::parse(&range).map_err(CommandError::invalid)?;
    let prefs = db.network().await.map_err(CommandError::from)?;
    if !prefs.nwt {
        return Err(CommandError::invalid("请先开启内网通设备发现"));
    }
    let interfaces = crate::network::adapters()
        .await
        .map_err(CommandError::text)?;
    let bind = interfaces
        .iter()
        .find(|i| !prefs.adapter.is_empty() && i.id == prefs.adapter)
        .map_or(std::net::Ipv4Addr::UNSPECIFIED, |i| i.ip);
    let stop = Arc::new(AtomicBool::new(false));
    {
        let mut slot = scans.0.lock().unwrap();
        if slot.is_some() {
            return Err(CommandError::busy("正在扫描"));
        }
        *slot = Some(stop.clone());
    }
    // The local networks are found by broadcast already.
    let local = move |ip: std::net::Ipv4Addr| {
        interfaces.iter().any(|i| {
            i.prefix > 0 && (u32::from(ip) ^ u32::from(i.ip)) >> (32 - u32::from(i.prefix)) == 0
        })
    };
    let result = scan::scan(
        bind,
        range,
        local,
        |done, total| {
            let _ = app.emit("utalk-scan-progress", Progress { done, total });
        },
        &stop,
    )
    .await;
    scans.0.lock().unwrap().take();
    result.map_err(|e| CommandError::text(format!("扫描失败。{e}")))
}

#[tauri::command]
pub fn stop_scan(scans: State<'_, Scans>) {
    if let Some(stop) = scans.0.lock().unwrap().as_ref() {
        stop.store(true, Ordering::Relaxed);
    }
}
