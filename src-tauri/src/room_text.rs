use crate::error::{CommandError, CommandResult};
use crate::{Connection, node, outbox::publish};
use tauri::{AppHandle, Emitter, State};
use utalk_service::room_text;
use utalk_storage::{History, room_text::Task};

#[tauri::command]
pub(super) async fn room_text_tasks(
    db: State<'_, History>,
    key: Option<String>,
    id: Option<i64>,
) -> CommandResult<Vec<Task>> {
    db.room_text_query(None, key.as_deref(), false, id)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub(super) async fn retry_room_text(
    app: AppHandle,
    state: State<'_, Connection>,
    db: State<'_, History>,
    key: String,
    id: i64,
    members: Vec<String>,
) -> CommandResult<usize> {
    let h = node(&state).await?;
    room_text::retry(
        &tauri::Manager::state::<utalk_service::Handoffs>(&app),
        &db,
        &h,
        &key,
        id,
        &members,
        &|n| publish(&app, n),
        &|key| {
            let _ = app.emit("utalk-outbox", key);
        },
    )
    .await
    .map_err(CommandError::from)
}

#[tauri::command]
pub(super) async fn cancel_room_text(
    app: AppHandle,
    db: State<'_, History>,
    key: String,
    id: i64,
    members: Vec<String>,
) -> CommandResult<usize> {
    room_text::cancel(&db, key, id, &members, &|n| publish(&app, n))
        .await
        .map_err(CommandError::from)
}
