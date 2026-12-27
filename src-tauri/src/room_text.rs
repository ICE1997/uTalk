//! Per-recipient retries for desktop-authored room text. The history row is
//! authoritative. Neither message content nor network endpoints cross retry IPC.
use crate::{Connection, node};
use std::collections::{HashMap, HashSet};
use tauri::{AppHandle, Emitter, Manager, State};
use utalk_core::{Error, Handle, rooms};
use utalk_storage::{History, journal::Notice, room_text::Task};

// Serialize the short actor handoff with local recalls. SQLite claims also
// exclude stale selections, cancellation, and concurrent reconnect events.
pub(super) static HANDOFF: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn revised(app: &AppHandle, notice: Notice) {
    if let Some(bridge) = app.try_state::<crate::mcp::Bridge>() {
        bridge.observe(&notice);
    }
    let _ = app.emit("utalk-event", &notice);
    if let Notice::Revised { key, .. } = notice {
        let _ = app.emit("utalk-outbox", key);
    }
}

async fn dispatch(app: &AppHandle, h: &Handle, task: &Task, auto: bool) -> Result<(), String> {
    let _guard = HANDOFF.lock().await;
    if h.needs_rebind() {
        return Err("网络正在恢复".into());
    }
    let db = app.state::<History>();
    let (post, retry) = db
        .claim_room_text(task, auto)
        .await
        .map_err(err)?
        .ok_or("任务已失效、引用不可用或群名单尚未同步")?;
    let claim = retry.claim.clone();
    if let Err(e) = h.retry_room_text(post, retry).await {
        let uncertain = !matches!(
            e,
            Error::Offline | Error::Identity | Error::Room(_) | Error::Inactive
        );
        if let Some((key, message)) = db.room_text_failed(&claim, uncertain).await.map_err(err)? {
            if uncertain {
                revised(app, Notice::Revised { key, message });
            } else {
                let _ = app.emit("utalk-outbox", key);
            }
        }
        return Err(err(e));
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Ready {
    live: HashMap<String, (String, std::net::SocketAddrV4, Option<String>, bool)>,
    rooms: HashMap<String, u32>,
    scans: std::sync::Arc<tokio::sync::Mutex<()>>,
}
impl Ready {
    pub(super) fn observe(&mut self, app: &AppHandle, h: &Handle, n: &Notice) {
        let (member, room) = match n {
            Notice::Online { key, peer } => {
                let classic = peer.classic_group_uid();
                let Some(id) = classic.or(peer.node.as_deref()).filter(|_| !peer.changed) else {
                    self.live.remove(key);
                    return;
                };
                // A uTalk contact can gain a group channel after direct discovery.
                let route = (
                    id.to_owned(),
                    peer.addr,
                    peer.fingerprint.clone(),
                    classic.is_some(),
                );
                if self.live.insert(key.clone(), route.clone()).as_ref() == Some(&route) {
                    return;
                }
                (Some(id.to_owned()), None)
            }
            Notice::Offline { key, .. } => {
                self.live.remove(key);
                return;
            }
            Notice::Room { seat } => {
                let key = seat.key();
                let _ = app.emit("utalk-outbox", &key);
                if seat.state != rooms::State::Active
                    || seat.native.as_ref().is_some_and(|n| !n.synced)
                {
                    self.rooms.remove(&key);
                    return;
                }
                if self.rooms.insert(key.clone(), seat.room.version) == Some(seat.room.version) {
                    return;
                }
                (None, Some(key))
            }
            Notice::Message { key, message } | Notice::Revised { key, message }
                if key.starts_with("room:")
                    && message.status.is_some()
                    && message.transfer.is_none() =>
            {
                let _ = app.emit("utalk-outbox", key);
                return;
            }
            _ => return,
        };
        let (app, h, scans) = (app.clone(), h.clone(), self.scans.clone());
        tauri::async_runtime::spawn(async move {
            // If online and roster sync arrive together, the second scan must
            // run after the first preflight releases any unsuccessful claim.
            let _scan = scans.lock().await;
            let db = app.state::<History>();
            let tasks = {
                let _guard = HANDOFF.lock().await;
                db.room_text_tasks(member.as_deref(), room.as_deref(), true)
                    .await
            };
            match tasks {
                Ok(tasks) => {
                    for task in tasks {
                        let _ = dispatch(&app, &h, &task, true).await;
                    }
                }
                Err(e) => {
                    let _ = app.emit("utalk-event", Notice::Warning { detail: err(e) });
                }
            }
        });
    }
}

#[tauri::command]
pub(super) async fn room_text_tasks(
    db: State<'_, History>,
    key: Option<String>,
    id: Option<i64>,
) -> Result<Vec<Task>, String> {
    db.room_text_query(None, key.as_deref(), false, id)
        .await
        .map_err(err)
}

fn selected(members: &[String]) -> Result<HashSet<&String>, String> {
    let selected: HashSet<_> = members.iter().collect();
    if selected.is_empty()
        || selected.len() != members.len()
        || members.iter().any(String::is_empty)
    {
        return Err("请选择原消息中不同的收件人".into());
    }
    Ok(selected)
}

#[tauri::command]
pub(super) async fn retry_room_text(
    app: AppHandle,
    state: State<'_, Connection>,
    db: State<'_, History>,
    key: String,
    id: i64,
    members: Vec<String>,
) -> Result<usize, String> {
    let selected = selected(&members)?;
    let h = node(&state).await?;
    let tasks = db
        .room_text_query(None, Some(&key), false, Some(id))
        .await
        .map_err(err)?;
    let mut last = "没有可重试的收件人".to_string();
    let mut sent = 0;
    for task in tasks
        .iter()
        .filter(|t| t.id == id && selected.contains(&t.member))
    {
        match dispatch(&app, &h, task, false).await {
            Ok(()) => sent += 1,
            Err(e) => last = e,
        }
    }
    if sent == 0 { Err(last) } else { Ok(sent) }
}

#[tauri::command]
pub(super) async fn cancel_room_text(
    app: AppHandle,
    db: State<'_, History>,
    key: String,
    id: i64,
    members: Vec<String>,
) -> Result<usize, String> {
    selected(&members)?;
    let (message, count) = db
        .cancel_room_text(&key, id, &members)
        .await
        .map_err(err)?
        .ok_or("没有可取消的收件人")?;
    revised(&app, Notice::Revised { key, message });
    Ok(count)
}
