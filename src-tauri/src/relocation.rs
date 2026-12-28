//! A Classic device that reappears at a new address keeps its conversation.
//! Its ID is self-reported and 内网通 itself follows it, so the merge runs as
//! soon as the native handshake completes, unless the user has a choice to
//! make (a new name or conflicting labels): the window then keeps its banner.
use crate::error::{CommandError, CommandResult};
use std::{collections::HashMap, net::SocketAddrV4, sync::Mutex};
use tauri::{AppHandle, Emitter, Manager};
use utalk_core::{Handle, Peer};
use utalk_storage::{History, Relocated, Verdict, journal::Notice, movable};

#[derive(Default)]
pub(crate) struct Relocations {
    /// One merge at a time, automatic or manual.
    turn: tokio::sync::Mutex<()>,
    /// Old thread key → the device's live card, until unfinished work settles.
    waiting: Mutex<HashMap<String, Peer>>,
}

impl Relocations {
    fn waiting_for(&self, key: &str) -> Option<Peer> {
        self.waiting.lock().unwrap().get(key).cloned()
    }
}

/// Called after delivery has seen the notice. Never waits.
pub(crate) fn observe(app: &AppHandle, handle: &Handle, notice: &Notice) {
    let state = app.state::<Relocations>();
    let peer = match notice {
        Notice::Online { peer, .. } if movable(peer) => peer.clone(),
        Notice::Offline { key, .. } => {
            let mut waiting = state.waiting.lock().unwrap();
            waiting.retain(|_, p| utalk_storage::journal::peer_key(p).ok().as_ref() != Some(key));
            return;
        }
        Notice::Transfer { key, .. }
        | Notice::Receipt { key, .. }
        | Notice::Message { key, .. }
        | Notice::Revised { key, .. } => match state.waiting_for(key) {
            Some(peer) => peer,
            None => return,
        },
        _ => return,
    };
    tauri::async_runtime::spawn(attempt(app.clone(), handle.clone(), peer));
}

/// A queued row of a waiting thread finished or was cancelled.
pub(crate) fn outbox_changed(app: &AppHandle, handle: &Handle, key: &str) {
    if let Some(peer) = app.state::<Relocations>().waiting_for(key) {
        tauri::async_runtime::spawn(attempt(app.clone(), handle.clone(), peer));
    }
}

async fn attempt(app: AppHandle, handle: Handle, peer: Peer) {
    let state = app.state::<Relocations>();
    let _turn = state.turn.lock().await;
    let Some(uid) = peer.nwt_uid.clone() else {
        return;
    };
    let moves = match app.state::<History>().native_moves(&peer).await {
        Ok(moves) => moves,
        Err(e) => return eprintln!("查找换址会话失败 {e}"),
    };
    for m in moves {
        // Also fails while the old address is online or the device ID is live twice.
        let ready = handle
            .check_native_move(m.old, peer.addr, uid.clone())
            .await
            .is_ok();
        let verdict = m.verdict(ready);
        {
            let mut waiting = state.waiting.lock().unwrap();
            if verdict == Verdict::Wait {
                waiting.insert(m.from.clone(), peer.clone());
            } else {
                waiting.remove(&m.from);
            }
        }
        if verdict == Verdict::Merge
            && let Err(e) = merge(&app, m.old, peer.addr, &uid, m.last, false).await
        {
            eprintln!("自动合并换址会话失败 {}", e.message);
        }
    }
}

/// Merge, then hand queued rows to the new address and tell the window.
/// The caller has checked liveness and holds the relocation turn.
async fn merge(
    app: &AppHandle,
    old: SocketAddrV4,
    current: SocketAddrV4,
    uid: &str,
    last: Option<i64>,
    prefer_old: bool,
) -> CommandResult<Relocated> {
    let from = format!("nwt:{old}:{uid}");
    let to = format!("nwt:{current}:{uid}");
    let merged = {
        let handoffs = app.state::<utalk_service::Handoffs>();
        let _source = handoffs.direct(&from).await;
        let _target = handoffs.direct(&to).await;
        let db = app.state::<History>();
        app.state::<crate::mcp::Bridge>()
            .change_history(
                &[from.clone(), to.clone()],
                db.merge_native(old, current, uid, last, prefer_old),
            )
            .await?
    };
    let _ = app.emit("utalk-relocated", &merged);
    for key in [&from, &to] {
        let _ = app.emit("utalk-outbox", key);
    }
    if merged.queued > 0
        && let Some(delivery) = crate::outbox::connected(&app.state::<crate::Connection>()).await
    {
        delivery.text_committed(&to);
    }
    crate::tray::refresh(app, false).await;
    Ok(merged)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveRequest {
    old: SocketAddrV4,
    current: SocketAddrV4,
    uid: String,
    last: Option<i64>,
    prefer_old: bool,
}

/// The banner's merge, for cases the automatic one leaves to the user.
#[tauri::command]
pub async fn merge_native(app: AppHandle, request: MoveRequest) -> CommandResult<Relocated> {
    let MoveRequest {
        old,
        current,
        uid,
        last,
        prefer_old,
    } = request;
    let node = {
        let slot = app.state::<crate::Connection>();
        let slot = slot.lock().await;
        slot.session
            .as_ref()
            .filter(|s| s.echo().is_none())
            .map(|s| s.node().clone())
            .ok_or_else(|| CommandError::offline("请连接局域网"))?
    };
    let state = app.state::<Relocations>();
    let _turn = state.turn.lock().await;
    node.check_native_move(old, current, uid.clone())
        .await
        .map_err(|_| CommandError::conflict("新地址尚未就绪或设备已变化，请重新发现"))?;
    state
        .waiting
        .lock()
        .unwrap()
        .remove(&format!("nwt:{old}:{uid}"));
    merge(&app, old, current, &uid, last, prefer_old).await
}
