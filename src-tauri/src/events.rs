//! Journal is the single source of ordered, persisted changes for the desktop.
//! Wakeups schedule service work without waiting on a remote recipient here.
use crate::{files, mcp};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc;
use utalk_core::{Event, Handle, Stage};
use utalk_service::Delivery;
use utalk_storage::journal::{Journal, Notice};

pub(super) async fn write_events(
    app: AppHandle,
    handle: Handle,
    mut journal: Journal,
    mut rx: mpsc::UnboundedReceiver<Event>,
    delivery: Delivery,
) -> Result<(), String> {
    #[cfg(any(windows, target_os = "macos"))]
    let mut documents = notifications::Documents::default();
    if let Some(bridge) = app.try_state::<mcp::Bridge>() {
        bridge.bind_handle(handle.clone());
    }
    while let Some(event) = rx.recv().await {
        let mut notice = match journal.push(event).await {
            Ok(Some(notice)) => notice,
            Ok(None) => continue,
            Err(e) => Notice::Warning {
                detail: format!("本地记录写入失败，消息可能不完整。{e}"),
            },
        };
        if let Some(bridge) = app.try_state::<mcp::Bridge>() {
            bridge.observe(&notice);
        }
        delivery.wake_recalled_forwards(&notice).await;
        if let Notice::Revisions { key, messages } = notice {
            if !key.starts_with("room:") && messages.iter().any(|m| m.recalled) {
                delivery.text_committed(&key);
                let _ = app.emit("utalk-outbox", &key);
            }
            for message in messages {
                let _ = app.emit(
                    "utalk-event",
                    &Notice::Revised {
                        key: key.clone(),
                        message,
                    },
                );
            }
            continue;
        }
        #[cfg(any(windows, target_os = "macos"))]
        notifications::incoming(&app, &notice, &mut documents).await;
        let _ = app.emit("utalk-event", &notice);
        delivery.observe_mut(&mut notice);
        if let Notice::Transfer { key, item } = &notice
            && item.outgoing
            && !matches!(
                item.stage,
                Stage::Queued | Stage::Waiting | Stage::Transferring
            )
        {
            let _ = app.emit("utalk-outbox", key);
        }
        if let Notice::Message { key, message } = &notice
            && let Some(t) = &message.transfer
            && !t.outgoing
            && t.file.image
            && t.stage == utalk_core::Stage::Waiting
        {
            files::auto_image(&app, &handle, key, t.uid.clone()).await;
        }
    }
    if let Some(bridge) = app.try_state::<mcp::Bridge>() {
        bridge.offline();
    }
    delivery.shutdown().await;
    journal.finish().await.map_err(|e| e.to_string())
}

#[cfg(any(windows, target_os = "macos", test))]
mod notifications;
