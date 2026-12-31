//! Tauri picker and journal notifications. All delivery lives in utalk-service.
use crate::error::{CommandError, CommandResult};
use crate::{
    Connection,
    dialogs::{Picker, pick},
    security::Vault,
};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::Mutex;
use utalk_core::{FileSnapshot, Peer, secure::Policy};
use utalk_service::{
    Delivery, Events,
    outbox::{prepare_choices, selected},
};
use utalk_storage::{
    History,
    journal::Notice,
    outbox::{Queued, Schedule},
};
use uuid::Uuid;

pub(crate) struct Desktop(pub(crate) AppHandle);

/// Recheck only threads whose deadline crossed while the application was
/// running. Use wall time so sleep/resume cannot leave later messages stuck.
pub(crate) async fn monitor(app: AppHandle) {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    let now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64
    };
    let mut since = now().saturating_sub(1);
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let through = now();
        if through > since {
            let Ok(keys) = app.state::<History>().expire_window(since, through).await else {
                continue;
            };
            for key in keys {
                queue_changed(&app, &key).await;
            }
        }
        since = through;
    }
}

pub(crate) fn publish(app: &AppHandle, notice: Notice) {
    if let Some(mcp) = app.try_state::<crate::mcp::Bridge>() {
        mcp.observe(&notice);
    }
    let _ = app.emit("utalk-event", &notice);
    if let Notice::Revised { key, message } = notice
        && message.transfer.is_none()
    {
        let _ = app.emit("utalk-outbox", key);
    }
}

impl Events for Desktop {
    fn image_directory(&self) -> Option<std::path::PathBuf> {
        self.0
            .path()
            .app_local_data_dir()
            .ok()
            .map(|p| p.join("images"))
    }

    fn policy(&self) -> Policy {
        self.0.state::<Vault>().policy()
    }

    fn notice(&self, notice: Notice) {
        publish(&self.0, notice);
    }

    fn changed(&self, key: &str) {
        let _ = self.0.emit("utalk-outbox", key);
    }

    fn wake_mcp(&self) {
        if let Some(bridge) = self.0.try_state::<crate::mcp::Bridge>() {
            bridge.wake_outbox();
        }
    }
}

pub(crate) async fn connected(state: &Connection) -> Option<Delivery> {
    state
        .lock()
        .await
        .session
        .as_ref()
        .map(|s| s.delivery().clone())
}

pub(crate) fn check_recipient(vault: &Vault, key: &str, p: &Peer) -> CommandResult<()> {
    utalk_service::outbox::check_recipient(&vault.policy(), &vault.bot.fingerprint(), key, p)
        .map_err(CommandError::from)
}

#[derive(Default)]
pub(crate) struct Choices(Mutex<Vec<(String, FileSnapshot)>>);

#[derive(serde::Serialize)]
pub(crate) struct Preview {
    token: String,
    name: String,
    size: u64,
    items: Option<usize>,
}

// This picker works even if the local network is disconnected. Its private pool
// cannot supply paths to online send/preview commands or survive a restart.
#[tauri::command]
pub(crate) async fn pick_pending(
    window: tauri::Window,
    pool: State<'_, Choices>,
    folder: bool,
) -> CommandResult<Vec<Preview>> {
    let paths = pick(
        &window,
        if folder {
            Picker::SendFolder
        } else {
            Picker::Files
        },
    )
    .await?;
    let files = prepare_choices(paths).await.map_err(CommandError::from)?;
    let mut choices = pool.0.lock().await;
    let mut previews = vec![];
    for entry in files {
        let token = Uuid::new_v4().to_string();
        previews.push(Preview {
            token: token.clone(),
            name: entry
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            size: entry.size,
            items: entry.items,
        });
        choices.push((token, entry));
    }
    let excess = choices.len().saturating_sub(128);
    choices.drain(..excess);
    Ok(previews)
}

#[tauri::command]
pub(crate) async fn enqueue_files(
    app: AppHandle,
    pool: State<'_, Choices>,
    db: State<'_, History>,
    key: String,
    peer: Peer,
    tokens: Vec<String>,
    schedule: Schedule,
) -> CommandResult<()> {
    check_recipient(&app.state::<Vault>(), &key, &peer)?;
    let _turn = app.state::<utalk_service::Handoffs>().direct(&key).await;
    let mut choices = pool.0.lock().await;
    let files = selected(&choices, &tokens).map_err(CommandError::from)?;
    let ids = db
        .schedule_files(&key, &peer, &files, schedule)
        .await
        .map_err(CommandError::from)?;
    choices.retain(|(t, _)| !tokens.contains(t));
    drop(choices);
    let _ = app.emit("utalk-outbox", &key);
    if !schedule.manual
        && let Some(delivery) = connected(&app.state::<Connection>()).await
    {
        delivery.files_committed(&key, &ids);
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn queued_thread_keys(db: State<'_, History>) -> CommandResult<Vec<String>> {
    db.queued_thread_keys().await.map_err(CommandError::from)
}

#[tauri::command]
pub(crate) async fn queued_files(db: State<'_, History>) -> CommandResult<Vec<Queued>> {
    db.queued_files().await.map_err(CommandError::from)
}

#[tauri::command]
pub(crate) async fn queued_texts(
    db: State<'_, History>,
    key: String,
) -> CommandResult<Vec<Queued>> {
    db.queued_texts(&key).await.map_err(CommandError::from)
}

#[tauri::command]
pub(crate) async fn enqueue_text(
    app: AppHandle,
    db: State<'_, History>,
    key: String,
    peer: Peer,
    text: String,
    schedule: Option<Schedule>,
) -> CommandResult<()> {
    check_recipient(&app.state::<Vault>(), &key, &peer)?;
    let _turn = app.state::<utalk_service::Handoffs>().direct(&key).await;
    let schedule = schedule.unwrap_or_default();
    db.schedule_text(&key, &peer, &text, schedule)
        .await
        .map_err(CommandError::from)?;
    let _ = app.emit("utalk-outbox", &key);
    if !schedule.manual
        && let Some(delivery) = connected(&app.state::<Connection>()).await
    {
        delivery.text_committed(&key);
    }
    Ok(())
}

// Removing a waiting item can unblock a different channel at the head.
pub(crate) async fn queue_changed(app: &AppHandle, key: &str) {
    let _ = app.emit("utalk-outbox", key);
    if let Some(delivery) = connected(&app.state::<Connection>()).await {
        delivery.text_committed(key);
    }
}

#[tauri::command]
pub(crate) async fn cancel_queued(
    app: AppHandle,
    db: State<'_, History>,
    key: String,
    id: i64,
) -> CommandResult<()> {
    db.cancel_text(&key, id)
        .await
        .map_err(|_| CommandError::conflict("这条消息已开始发送或已被移除"))?;
    queue_changed(&app, &key).await;
    Ok(())
}

#[tauri::command]
pub(crate) async fn cancel_pending_texts(
    app: AppHandle,
    db: State<'_, History>,
    key: String,
    ids: Vec<i64>,
) -> CommandResult<u64> {
    let count = db
        .cancel_pending_texts(&key, &ids)
        .await
        .map_err(CommandError::from)?;
    queue_changed(&app, &key).await;
    Ok(count)
}

#[tauri::command]
pub(crate) async fn submit_queued(
    app: AppHandle,
    state: State<'_, Connection>,
    key: String,
    peer: Peer,
    id: i64,
) -> CommandResult<()> {
    let delivery = connected(&state)
        .await
        .ok_or_else(|| CommandError::offline("未连接"))?;
    let result = delivery
        .submit(&key, &peer, id)
        .await
        .map_err(CommandError::from);
    let _ = app.emit("utalk-outbox", key);
    result
}
