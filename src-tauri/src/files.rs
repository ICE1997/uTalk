use crate::error::{CommandError, CommandResult};
use crate::{Connection, node};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::path::PathBuf;
use tauri::{AppHandle, Manager, State};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use utalk_core::Stage;
use utalk_storage::{History, TransferRecord};

use utalk_service::attachments;
#[cfg(test)]
use utalk_service::attachments::previewable;
pub(crate) use utalk_service::attachments::{IMAGE_LIMIT, preview_type, valid_png};

use crate::dialogs::{Picker, pick};

#[tauri::command]
pub(crate) async fn transfer_limits(
    db: State<'_, History>,
    state: State<'_, Connection>,
    limits: Option<utalk_core::TransferLimits>,
) -> CommandResult<utalk_core::TransferLimits> {
    let Some(limits) = limits else {
        return db.transfer_limits().await.map_err(CommandError::from);
    };
    limits.validate().map_err(CommandError::from)?;
    let slot = state.lock().await;
    db.store_transfer_limits(limits)
        .await
        .map_err(CommandError::from)?;
    if let Some(session) = &slot.session {
        session
            .node()
            .set_transfer_limits(limits)
            .await
            .map_err(CommandError::from)?;
    }
    Ok(limits)
}

#[tauri::command]
pub(crate) async fn file_page(
    db: State<'_, History>,
    filter: utalk_storage::FileFilter,
) -> CommandResult<Vec<TransferRecord>> {
    db.file_page(filter).await.map_err(CommandError::from)
}

#[tauri::command]
pub(crate) async fn image_policy(
    db: State<'_, History>,
    key: String,
    scope: String,
    mib: Option<u8>,
) -> CommandResult<u8> {
    if scope.is_empty() || scope.len() > 80 || key.len() > 512 {
        return Err(CommandError::invalid("会话标识无效"));
    }
    if let Some(mib) = mib {
        if !matches!(mib, 0 | 1 | 2 | 4 | 8 | 16) {
            return Err(CommandError::invalid("图片大小限制无效"));
        }
        db.set_image_rule(&key, &scope, mib)
            .await
            .map_err(CommandError::from)?;
        return Ok(mib);
    }
    // A rule set for another device or group falls back to the default.
    Ok(db
        .image_rule(&key)
        .await
        .map_err(CommandError::from)?
        .filter(|(s, _)| s == &scope)
        .map_or(DEFAULT_IMAGE_MIB, |(_, n)| n))
}

/// Images up to this size arrive without asking unless the thread says
/// otherwise.
const DEFAULT_IMAGE_MIB: u8 = 8;

pub(crate) async fn auto_image(app: &AppHandle, h: &utalk_core::Handle, key: &str, uid: String) {
    let db = app.state::<History>();
    let Ok(rule) = db.image_rule(key).await else {
        return;
    };
    if matches!(rule, Some((_, 0))) {
        return;
    }
    let Ok(dir) = download_root(app, &db).await else {
        return;
    };
    let bytes = |mib: u8| u64::from(mib) * 1024 * 1024;
    // A rule granted to one device or group applies only to it; anything else
    // falls back to the default.
    if let Some((scope, mib)) = rule
        && h.receive_image(uid.clone(), Some(scope), dir.clone(), bytes(mib))
            .await
            .is_ok()
    {
        return;
    }
    if let Err(e) = h
        .receive_image(uid.clone(), None, dir, bytes(DEFAULT_IMAGE_MIB))
        .await
    {
        log::info!("image {uid} not received automatically: {e}");
    }
}
/// A pushed 内网通 file or folder goes to the receive directory, renamed on
/// a name clash, as if the user had clicked 接收.
pub(crate) async fn accept_pushed(app: &AppHandle, h: &utalk_core::Handle, uid: String) {
    let db = app.state::<History>();
    match download_root(app, &db).await {
        Ok(dir) => {
            if let Err(e) = h.accept(uid.clone(), dir).await {
                log::warn!("pushed transfer {uid} not accepted: {e}");
            }
        }
        Err(e) => log::warn!("pushed transfer {uid}: no receive directory: {e:?}"),
    }
}
async fn download_root(app: &AppHandle, db: &History) -> CommandResult<PathBuf> {
    match db.download_dir().await.map_err(CommandError::from)? {
        Some(dir) => Ok(PathBuf::from(dir)),
        None => Ok(app
            .path()
            .download_dir()
            .map_err(CommandError::from)?
            .join("uTalk")),
    }
}

#[tauri::command]
pub(crate) async fn download_directory(
    window: tauri::Window,
    db: State<'_, History>,
    action: Option<String>,
) -> CommandResult<PathBuf> {
    match action.as_deref() {
        Some("reset") => db
            .set_download_dir(None)
            .await
            .map_err(CommandError::from)?,
        Some("choose") => {
            if let Some(path) = pick(&window, Picker::DownloadDir).await?.pop() {
                if !path.is_absolute() || !path.is_dir() {
                    return Err(CommandError::invalid("请选择可用的目录"));
                }
                db.set_download_dir(Some(
                    path.to_str()
                        .ok_or_else(|| CommandError::invalid("目录名称无效"))?,
                ))
                .await
                .map_err(CommandError::from)?;
            }
        }
        _ => {}
    }
    download_root(window.app_handle(), &db).await
}

#[tauri::command]
pub(crate) async fn retry_file(
    state: State<'_, Connection>,
    db: State<'_, History>,
    key: String,
    uid: String,
    handoffs: State<'_, utalk_service::Handoffs>,
) -> CommandResult<()> {
    let (handle, echo) = {
        let slot = state.lock().await;
        let s = slot
            .session
            .as_ref()
            .ok_or_else(|| CommandError::offline("未连接"))?;
        (s.node().clone(), s.echo().map(utalk_core::Handle::addr))
    };
    attachments::retry(&handoffs, &db, &handle, &key, &uid, echo)
        .await
        .map_err(CommandError::from)
}

/// 重新接收 a failed incoming 内网通 image into the download directory.
#[tauri::command]
pub(crate) async fn receive_again(
    app: AppHandle,
    state: State<'_, Connection>,
    db: State<'_, History>,
    uid: String,
) -> CommandResult<()> {
    let handle = node(&state).await?;
    let dir = download_root(&app, &db).await?;
    attachments::receive_again(&db, &handle, &uid, dir)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub(crate) async fn save_copy(
    window: tauri::Window,
    db: State<'_, History>,
    uid: String,
) -> CommandResult<Option<PathBuf>> {
    let source = attachments::saved(&db, &uid, false)
        .await
        .map_err(CommandError::from)?;
    let name = source
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| CommandError::invalid("文件名无效"))?
        .to_owned();
    let Some(path) = pick(&window, Picker::Save(name)).await?.pop() else {
        return Ok(None);
    };
    copy_to(source, path).await.map(Some)
}

async fn copy_to(source: PathBuf, path: PathBuf) -> CommandResult<PathBuf> {
    let parent = path
        .parent()
        .ok_or_else(|| CommandError::invalid("目录无效"))?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| CommandError::invalid("文件名无效"))?;
    let mut input = tokio::fs::File::open(&source)
        .await
        .map_err(CommandError::from)?;
    let (file, tmp) = tempfile::NamedTempFile::new_in(parent)
        .map_err(CommandError::from)?
        .into_parts();
    let mut output = tokio::fs::File::from_std(file);
    tokio::io::copy(&mut input, &mut output)
        .await
        .map_err(CommandError::from)?;
    output.flush().await.map_err(CommandError::from)?;
    output.sync_all().await.map_err(CommandError::from)?;
    drop(output);
    utalk_core::publish_download(tmp, name).map_err(CommandError::from)
}

pub(crate) fn decode_image(data: &str) -> CommandResult<Vec<u8>> {
    if data.len() > IMAGE_LIMIT.div_ceil(3) * 4 {
        return Err(CommandError::invalid("图片不能超过 16 MB"));
    }
    let bytes = STANDARD.decode(data).map_err(CommandError::text)?;
    if !valid_png(&bytes) {
        return Err(CommandError::invalid(
            "请粘贴有效的 PNG 图片，最多 3200 万像素",
        ));
    }
    Ok(bytes)
}
pub(crate) async fn send_image(
    app: &AppHandle,
    handle: &utalk_core::Handle,
    peer: &utalk_core::Peer,
    bytes: &[u8],
    room: Option<crate::rooms::Target>,
) -> CommandResult<()> {
    let path = stage_png(app, bytes).await?;
    let result = attachments::Route::local(peer, room.as_ref())
        .send(handle, path.clone(), true)
        .await
        .map_err(CommandError::from);
    if result.is_err() {
        let _ = tokio::fs::remove_file(path).await;
    }
    result
}

pub(crate) async fn stage_png(app: &AppHandle, bytes: &[u8]) -> CommandResult<PathBuf> {
    let dir = app
        .path()
        .app_local_data_dir()
        .map_err(CommandError::from)?
        .join("images");
    attachments::stage_png(&dir, bytes)
        .await
        .map_err(CommandError::from)
}

// Start the system's interactive snip, which copies to the clipboard. Only a
// fixed system tool is launched; reading the image still needs a user paste.
#[tauri::command]
pub(crate) async fn screen_clip(app: tauri::AppHandle) -> CommandResult<()> {
    #[cfg(target_os = "macos")]
    {
        let _ = app;
        std::process::Command::new("/usr/sbin/screencapture")
            .args(["-i", "-c"])
            .spawn()
            .map(drop)
            .map_err(|_| "无法启动截图工具，请按 ⌘ + Ctrl + Shift + 4 截图后粘贴".into())
    }
    #[cfg(not(target_os = "macos"))]
    {
        use tauri_plugin_opener::OpenerExt;
        app.opener()
            .open_url("ms-screenclip:", None::<&str>)
            .map_err(|_| "无法启动截图工具，请按 Win + Shift + S 截图后粘贴".into())
    }
}
#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Collision {
    Rename,
    Skip,
    Replace,
}

#[tauri::command]
pub(crate) async fn accept_file(
    window: tauri::Window,
    db: State<'_, History>,
    state: State<'_, Connection>,
    uid: String,
    save_as: Option<bool>,
    collision: Option<Collision>,
) -> CommandResult<()> {
    let handle = node(&state).await?;
    let policy = collision.unwrap_or(Collision::Rename);
    let dir = if save_as == Some(true) || matches!(policy, Collision::Replace) {
        let item = db.transfer(&uid).await.map_err(CommandError::from)?;
        if item.outgoing || item.stage != Stage::Waiting {
            return Err(CommandError::not_found("邀请已失效"));
        }
        if !item.folder {
            let picker = if matches!(policy, Collision::Replace) {
                Picker::ConfirmSave(item.file.name)
            } else if matches!(policy, Collision::Skip) {
                Picker::SkipSave(item.file.name)
            } else {
                Picker::Save(item.file.name)
            };
            let Some(to) = pick(&window, picker).await?.pop() else {
                return Ok(());
            };
            return if matches!(policy, Collision::Replace) {
                handle
                    .accept_confirmed(uid, to)
                    .await
                    .map_err(CommandError::from)
            } else if matches!(policy, Collision::Skip) {
                handle
                    .accept_as_unless_exists(uid, to)
                    .await
                    .map_err(CommandError::from)
            } else {
                handle.accept_as(uid, to).await.map_err(CommandError::from)
            };
        }
        if matches!(policy, Collision::Replace) {
            return Err(CommandError::invalid("不支持覆盖整个文件夹"));
        }
        let Some(parent) = pick(&window, Picker::SaveFolder).await?.pop() else {
            return Ok(());
        };
        parent
    } else {
        download_root(window.app_handle(), &db).await?
    };
    if matches!(policy, Collision::Skip) {
        handle
            .accept_unless_exists(uid, dir)
            .await
            .map_err(CommandError::from)
    } else {
        handle.accept(uid, dir).await.map_err(CommandError::from)
    }
}
#[tauri::command]
pub(crate) async fn retry_group_file(
    app: AppHandle,
    state: State<'_, Connection>,
    db: State<'_, History>,
    uid: String,
    recipient: Option<String>,
    to_direct: Option<bool>,
) -> CommandResult<()> {
    let handle = node(&state).await?;
    utalk_service::group_jobs::retry_file(
        &app.state::<utalk_service::Handoffs>(),
        &db,
        &handle,
        &uid,
        recipient,
        to_direct.unwrap_or_default(),
        &|notice| crate::outbox::publish(&app, notice),
    )
    .await
    .map_err(CommandError::from)
}

#[tauri::command]
pub(crate) async fn tune_transfer(
    state: State<'_, Connection>,
    uid: String,
    rate: Option<u32>,
    first: bool,
) -> CommandResult<()> {
    // 前端命令沿用 first 字段，内部明确表示将任务移到队首。
    let move_to_front = first;
    node(&state)
        .await?
        .tune_transfer(uid, rate, move_to_front)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub(crate) async fn pause_file(
    state: State<'_, Connection>,
    uid: String,
    paused: bool,
) -> CommandResult<()> {
    node(&state)
        .await?
        .pause(uid, paused)
        .await
        .map_err(CommandError::from)
}

/// 主动发送 a pending 内网通 file or folder.
#[tauri::command]
pub(crate) async fn push_file(state: State<'_, Connection>, uid: String) -> CommandResult<()> {
    node(&state)
        .await?
        .push(uid)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub(crate) async fn cancel_file(state: State<'_, Connection>, uid: String) -> CommandResult<()> {
    node(&state)
        .await?
        .cancel(uid)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub(crate) async fn recent_transfers(db: State<'_, History>) -> CommandResult<Vec<TransferRecord>> {
    db.recent_transfers().await.map_err(CommandError::from)
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Card {
    status: u8,
    signature: String,
    avatar: Option<String>,
}
#[tauri::command]
pub(crate) async fn own_card(
    state: State<'_, Connection>,
    db: State<'_, History>,
    card: Option<Card>,
) -> CommandResult<Card> {
    if let Some(card) = card {
        if card.status > 3
            || card.signature.chars().count() > 128
            || card.signature.chars().any(char::is_control)
        {
            return Err(CommandError::invalid("名片内容无效"));
        }
        let png = card
            .avatar
            .as_deref()
            .map(|s| -> CommandResult<_> {
                if s.len() > 512 * 1024 {
                    return Err(CommandError::invalid("头像过大"));
                }
                let bytes = STANDARD.decode(s).map_err(CommandError::text)?;
                let size = imagesize::blob_size(&bytes).map_err(CommandError::text)?;
                if size.width > 256 || size.height > 256 || preview_type(&bytes) != Some("png") {
                    return Err(CommandError::invalid("请选择有效头像"));
                }
                Ok(bytes)
            })
            .transpose()?;
        db.store_card(card.status, &card.signature, png.as_deref())
            .await
            .map_err(CommandError::from)?;
        if let Ok(h) = node(&state).await {
            h.update_card(card.status, card.signature.clone(), png)
                .await
                .map_err(CommandError::from)?;
        }
        return Ok(card);
    }
    let (status, signature, png) = db.own_card().await.map_err(CommandError::from)?;
    Ok(Card {
        status,
        signature,
        avatar: png.map(|p| STANDARD.encode(p)),
    })
}
#[tauri::command]
pub(crate) async fn native_avatar(
    state: State<'_, Connection>,
    addr: std::net::SocketAddrV4,
    device: String,
) -> CommandResult<String> {
    let bytes = node(&state)
        .await?
        .native_avatar(addr, &device)
        .await
        .map_err(|_| "头像暂时不可用，请刷新联系人后重试")?;
    let mime = preview_type(&bytes).ok_or_else(|| CommandError::invalid("头像格式无效"))?;
    let size = imagesize::blob_size(&bytes).map_err(|_| "头像尺寸无效")?;
    if size.width > 1024 || size.height > 1024 {
        return Err(CommandError::invalid("头像尺寸超过限制"));
    }
    Ok(format!(
        "data:image/{mime};base64,{}",
        STANDARD.encode(bytes)
    ))
}

#[tauri::command]
pub(crate) async fn preview(db: State<'_, History>, uid: String) -> CommandResult<String> {
    let path = attachments::saved(&db, &uid, true)
        .await
        .map_err(CommandError::from)?;
    preview_path(path).await
}
pub(crate) async fn preview_path(path: PathBuf) -> CommandResult<String> {
    let mut data = Vec::new();
    tokio::fs::File::open(path)
        .await
        .map_err(CommandError::from)?
        .take(IMAGE_LIMIT as u64 + 1)
        .read_to_end(&mut data)
        .await
        .map_err(CommandError::from)?;
    let mime =
        preview_type(&data).ok_or_else(|| CommandError::invalid("图片格式或尺寸不支持预览"))?;
    Ok(format!(
        "data:image/{mime};base64,{}",
        STANDARD.encode(data)
    ))
}

#[tauri::command]
pub(crate) async fn adjacent_images(
    db: State<'_, History>,
    uid: String,
) -> CommandResult<[Option<utalk_core::Transfer>; 2]> {
    db.adjacent_images(&uid).await.map_err(CommandError::from)
}
#[tauri::command]
pub(crate) async fn reveal(
    app: tauri::AppHandle,
    db: State<'_, History>,
    uid: String,
) -> CommandResult<()> {
    let item = db.transfer(&uid).await.map_err(CommandError::from)?;
    let path = if item.folder {
        let path = item
            .path
            .filter(|_| item.stage == Stage::Completed)
            .ok_or_else(|| CommandError::busy("文件夹未完成"))?;
        if !tokio::fs::symlink_metadata(&path)
            .await
            .map_err(CommandError::from)?
            .is_dir()
        {
            return Err(CommandError::not_found("文件夹已移动或删除"));
        }
        path
    } else {
        attachments::saved(&db, &uid, false)
            .await
            .map_err(CommandError::from)?
    };
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .reveal_item_in_dir(path)
        .map_err(CommandError::text)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn save_copy_does_not_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("原件.txt");
        std::fs::write(&file, b"hello").unwrap();
        let copy = copy_to(file.clone(), file.clone()).await.unwrap();
        assert_eq!(copy, dir.path().join("原件 (1).txt"));
        assert_eq!(std::fs::read(copy).unwrap(), std::fs::read(file).unwrap());
    }
    #[test]
    fn plain_png_attachments_can_be_previewed_after_transfer() {
        assert!(previewable("中文 截图.PNG", false, 100));
        assert!(!previewable("name.png.exe", false, 100));
        assert!(!previewable("file.png", false, IMAGE_LIMIT as u64 + 1));
        assert!(!valid_png(b"not an actual png, regardless of the filename"));
    }
    #[test]
    fn png_bounds_and_private_selection() {
        let mut data = include_bytes!("../icons/icon.png").to_vec();
        assert!(valid_png(&data));
        assert_eq!(preview_type(&data), Some("png"));
        data[16..20].copy_from_slice(&40000_u32.to_be_bytes());
        assert!(!valid_png(&data));
        assert!(preview_type(&data).is_none());
        assert!(!valid_png(b"not a PNG"));
    }
}
