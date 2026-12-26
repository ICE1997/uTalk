use super::*;
use utalk_core::Peer;
use utalk_storage::outbox::Queued;

#[tauri::command]
pub(crate) async fn queued_texts(
    db: State<'_, History>,
    key: String,
) -> Result<Vec<Queued>, String> {
    db.queued_texts(&key).await.map_err(|e| e.to_string())
}
#[tauri::command]
pub(crate) async fn enqueue_text(
    db: State<'_, History>,
    key: String,
    peer: Peer,
    text: String,
    schedule: Option<utalk_storage::outbox::Schedule>,
) -> Result<(), String> {
    db.schedule_text(&key, &peer, &text, schedule.unwrap_or_default())
        .await
        .map_err(|e| e.to_string())
}
#[tauri::command]
pub(crate) async fn cancel_queued(
    db: State<'_, History>,
    key: String,
    id: i64,
) -> Result<(), String> {
    db.cancel_text(&key, id)
        .await
        .map_err(|_| "这条消息已开始发送或已被移除".to_string())
}

#[tauri::command]
pub(crate) async fn cancel_pending_texts(
    db: State<'_, History>,
    key: String,
    ids: Vec<i64>,
) -> Result<u64, String> {
    db.cancel_pending_texts(&key, &ids)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn submit_queued(
    app: AppHandle,
    state: State<'_, Connection>,
    db: State<'_, History>,
    key: String,
    peer: Peer,
    id: i64,
) -> Result<(), String> {
    let handle = node(&state).await?;
    let (_, body) = db
        .claim_scheduled(&key, &peer, Some(id))
        .await
        .map_err(|e| e.to_string())?
        .ok_or("消息已过期、已提交或设备不匹配")?;
    let result = handle.text_for(&peer, body, None).await;
    db.finish_queued(id, result.is_ok())
        .await
        .map_err(|e| e.to_string())?;
    let _ = app.emit("utalk-outbox", key);
    result.map_err(|e| e.to_string())
}

// Called by the ordered journal writer only, once the peer's live capabilities
// have been resolved. A lost receipt never re-enqueues a sent message.
pub(super) async fn flush(app: &AppHandle, handle: &Handle, key: &str, peer: &Peer) {
    if peer.changed || key == "local:echo" || (!peer.native_chat && peer.fingerprint.is_none()) {
        return;
    }
    let db = app.state::<History>();
    for _ in 0..32 {
        let Ok(Some((id, body))) = db.claim_text(key, peer).await else {
            break;
        };
        let ok = handle.text_for(peer, body, None).await.is_ok();
        if db.finish_queued(id, ok).await.is_err() {
            break;
        }
        let _ = app.emit("utalk-outbox", key);
        if !ok {
            break;
        }
    }
}
