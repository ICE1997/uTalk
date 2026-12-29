//! 振屏 with 内网通 contacts. 3.4.3055 allows one per conversation every
//! 30 s (FUN_004fb100); the window enforces the same limit, so does this.
use crate::{Connection, error::CommandError, error::CommandResult};
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{PhysicalPosition, State, UserAttentionType, WebviewWindow};
use utalk_core::{Client, Peer};
use utalk_storage::journal::peer_key;

pub const INTERVAL: Duration = Duration::from_secs(30);
pub const TOO_SOON: &str = "振屏太频繁，稍后再试";

/// The last successful shake per thread.
#[derive(Default)]
pub struct Shakes(Mutex<HashMap<String, Instant>>);

impl Shakes {
    /// Claim the thread's slot, unless a shake went out within INTERVAL.
    fn reserve(&self, key: &str, now: Instant) -> bool {
        let mut sent = self.0.lock().unwrap();
        sent.retain(|_, at| now.duration_since(*at) < INTERVAL);
        if sent.contains_key(key) {
            return false;
        }
        sent.insert(key.to_owned(), now);
        true
    }
    /// Give the slot back after a send that never left.
    fn release(&self, key: &str) {
        self.0.lock().unwrap().remove(key);
    }
}

#[tauri::command]
pub async fn send_shake(
    state: State<'_, Connection>,
    shakes: State<'_, Shakes>,
    db: State<'_, utalk_storage::History>,
    key: String,
    peer: Peer,
) -> CommandResult<()> {
    if peer.client != Client::Nwt || !peer.native_chat || peer.nwt_uid.is_none() {
        return Err(CommandError::invalid("对方不支持振屏"));
    }
    let node = {
        let slot = state.lock().await;
        let session = slot
            .session
            .as_ref()
            .ok_or_else(|| CommandError::offline("已断开连接"))?;
        if session.echo().is_some() || peer_key(&peer).map_err(CommandError::from)? != key {
            return Err(CommandError::invalid("联系人不匹配"));
        }
        session.node().clone()
    };
    if !shakes.reserve(&key, Instant::now()) {
        return Err(CommandError::busy(TOO_SOON));
    }
    node.shake_for(&peer).await.map_err(|e| {
        shakes.release(&key);
        CommandError::from(e)
    })?;
    // Sent is sent: a failure to keep the line only loses it after a restart.
    if let Err(e) = db.add_shake(&key, &peer, true).await {
        log::warn!("振屏 sent but not kept: {e}");
    }
    Ok(())
}

static SHAKING: AtomicBool = AtomicBool::new(false);

/// Shake the window for about half a second. With `raise` (a received
/// 振屏, as in 内网通) a hidden, minimized or background window is first
/// brought to the front. Returns false when the window cannot move
/// (maximized or full screen) so the page can shake itself instead.
#[tauri::command]
pub async fn shake_window(window: WebviewWindow, raise: Option<bool>) -> CommandResult<bool> {
    if raise.unwrap_or(false) {
        let restore = !window.is_visible()? || window.is_minimized()?;
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        if restore {
            // Let the restore animation finish so the shake is seen.
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
    }
    if !crate::tray::focused(&window)? {
        let _ = window.request_user_attention(Some(UserAttentionType::Informational));
    }
    let movable = window.is_visible()?
        && !window.is_minimized()?
        && !window.is_maximized()?
        && !window.is_fullscreen()?;
    if !movable {
        return Ok(false);
    }
    if SHAKING.swap(true, Ordering::AcqRel) {
        return Ok(true);
    }
    let result = wobble(&window).await;
    SHAKING.store(false, Ordering::Release);
    result.map(|()| true)
}

async fn wobble(window: &WebviewWindow) -> CommandResult<()> {
    let origin = window.outer_position()?;
    let scale = window.scale_factor().unwrap_or(1.0);
    let step = |dx: f64| PhysicalPosition::new(origin.x + (dx * scale) as i32, origin.y);
    let mut result = Ok(());
    for dx in [-10.0, 10.0, -8.0, 8.0, -6.0, 6.0, -3.0, 3.0, -1.0, 1.0] {
        if let Err(e) = window.set_position(step(dx)) {
            result = Err(e.into());
            break;
        }
        tokio::time::sleep(Duration::from_millis(45)).await;
    }
    let _ = window.set_position(origin);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_shake_per_thread_every_thirty_seconds() {
        let shakes = Shakes::default();
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        assert!(shakes.reserve("a", start));
        assert!(!shakes.reserve("a", at(29)));
        assert!(shakes.reserve("b", at(1)));
        // A failed send gives its slot back.
        shakes.release("b");
        assert!(shakes.reserve("b", at(2)));
        assert!(shakes.reserve("a", at(30)));
        // Expired entries are dropped on the way.
        assert!(shakes.reserve("c", at(40)));
        assert_eq!(shakes.0.lock().unwrap().len(), 2);
    }
}
