use crate::{Connection, node};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::path::PathBuf;
use tauri::{AppHandle, Manager, State};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use utalk_core::Stage;
use utalk_storage::{History, TransferRecord};
use uuid::Uuid;

pub(crate) const IMAGE_LIMIT: usize = 16 * 1024 * 1024;

fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

use crate::dialogs::{Picker, pick};

#[tauri::command]
pub(crate) async fn transfer_limits(
    db: State<'_, History>,
    state: State<'_, Connection>,
    limits: Option<utalk_core::TransferLimits>,
) -> Result<utalk_core::TransferLimits, String> {
    let Some(limits) = limits else {
        return db.transfer_limits().await.map_err(error);
    };
    limits.validate().map_err(error)?;
    let slot = state.lock().await;
    db.store_transfer_limits(limits).await.map_err(error)?;
    if let Some(session) = &slot.session {
        session
            .node
            .set_transfer_limits(limits)
            .await
            .map_err(error)?;
    }
    Ok(limits)
}

#[tauri::command]
pub(crate) async fn file_page(
    db: State<'_, History>,
    filter: utalk_storage::FileFilter,
) -> Result<Vec<TransferRecord>, String> {
    db.file_page(filter).await.map_err(error)
}

#[tauri::command]
pub(crate) async fn image_policy(
    db: State<'_, History>,
    key: String,
    scope: String,
    mib: Option<u8>,
) -> Result<u8, String> {
    if scope.is_empty() || scope.len() > 80 || key.len() > 512 {
        return Err("会话标识无效".into());
    }
    if let Some(mib) = mib {
        if !matches!(mib, 0 | 1 | 2 | 4 | 8 | 16) {
            return Err("图片大小限制无效".into());
        }
        db.set_image_rule(&key, &scope, mib).await.map_err(error)?;
        return Ok(mib);
    }
    Ok(db
        .image_rule(&key)
        .await
        .map_err(error)?
        .filter(|(s, _)| s == &scope)
        .map_or(0, |(_, n)| n))
}
pub(crate) async fn auto_image(app: &AppHandle, h: &utalk_core::Handle, key: &str, uid: String) {
    let db = app.state::<History>();
    if let Ok(Some((scope, mib))) = db.image_rule(key).await
        && let Ok(dir) = download_root(app, &db).await
    {
        let _ = h
            .receive_image(uid, scope, dir, u64::from(mib) * 1024 * 1024)
            .await;
    }
}
async fn download_root(app: &AppHandle, db: &History) -> Result<PathBuf, String> {
    match db.download_dir().await.map_err(error)? {
        Some(dir) => Ok(PathBuf::from(dir)),
        None => Ok(app.path().download_dir().map_err(error)?.join("uTalk")),
    }
}
#[derive(serde::Serialize)]
pub(crate) struct Inventory {
    directory: PathBuf,
    entries: Vec<utalk_core::checkpoints::Checkpoint>,
}
#[tauri::command]
pub(crate) async fn checkpoints(
    app: AppHandle,
    db: State<'_, History>,
) -> Result<Inventory, String> {
    let directory = download_root(&app, &db).await?;
    let entries = utalk_core::checkpoints::list(&directory)
        .await
        .map_err(error)?;
    Ok(Inventory { directory, entries })
}
#[tauri::command]
pub(crate) async fn clean_checkpoints(
    app: AppHandle,
    db: State<'_, History>,
    directory: PathBuf,
    entries: Vec<utalk_core::checkpoints::Checkpoint>,
) -> Result<usize, String> {
    let root = download_root(&app, &db).await?;
    if root != directory {
        return Err("接收目录已变化，请刷新后重试".into());
    }
    utalk_core::checkpoints::remove(&root, &entries)
        .await
        .map_err(error)
}

#[tauri::command]
pub(crate) async fn download_directory(
    window: tauri::Window,
    db: State<'_, History>,
    action: Option<String>,
) -> Result<PathBuf, String> {
    match action.as_deref() {
        Some("reset") => db.set_download_dir(None).await.map_err(error)?,
        Some("choose") => {
            if let Some(path) = pick(&window, Picker::Folder).await?.pop() {
                if !path.is_absolute() || !path.is_dir() {
                    return Err("请选择可用的目录".into());
                }
                db.set_download_dir(Some(path.to_str().ok_or("目录名称无效")?))
                    .await
                    .map_err(error)?;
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
) -> Result<(), String> {
    let item = db.transfer(&uid).await.map_err(error)?;
    let (original, mut peer) = db.transfer_peer(&uid).await.map_err(error)?;
    if key.starts_with("nwt:") && item.addr != peer.addr {
        return Err("文件来自旧地址，请核对收件人后重新选择文件".into());
    }
    if key.starts_with("room:")
        || item.folder
        || !item.outgoing
        || !matches!(
            item.stage,
            Stage::Failed | Stage::Cancelled | Stage::Expired | Stage::Rejected
        )
        || key != original
    {
        return Err("该文件无法重发".into());
    }
    let (handle, addr) = {
        let slot = state.lock().await;
        let s = slot.session.as_ref().ok_or("未连接")?;
        let addr = match (&s.echo, key == utalk_storage::journal::ECHO_KEY) {
            (Some(bot), true) => bot.addr(),
            (None, false) => peer.addr,
            _ => return Err("原联系人不在线".into()),
        };
        (s.node.clone(), addr)
    };
    let path = item.path.ok_or("没有原文件路径")?;
    let meta = tokio::fs::symlink_metadata(&path).await.map_err(error)?;
    if !meta.is_file()
        || meta.len() != item.file.size
        || meta
            .modified()
            .map_err(error)?
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            != item.file.modified
    {
        return Err("原文件已变化，请重新选择并发送".into());
    }
    peer.addr = addr;
    handle
        .offer_for(&peer, path, item.file.image)
        .await
        .map_err(error)
}

#[tauri::command]
pub(crate) async fn save_copy(
    window: tauri::Window,
    db: State<'_, History>,
    uid: String,
) -> Result<Option<PathBuf>, String> {
    let source = saved(&db, &uid, false).await?;
    let name = source
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("文件名无效")?
        .to_owned();
    let Some(path) = pick(&window, Picker::Save(name)).await?.pop() else {
        return Ok(None);
    };
    copy_to(source, path).await.map(Some)
}

async fn copy_to(source: PathBuf, path: PathBuf) -> Result<PathBuf, String> {
    let parent = path.parent().ok_or("目录无效")?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("文件名无效")?;
    let mut input = tokio::fs::File::open(&source).await.map_err(error)?;
    let (file, tmp) = tempfile::NamedTempFile::new_in(parent)
        .map_err(error)?
        .into_parts();
    let mut output = tokio::fs::File::from_std(file);
    tokio::io::copy(&mut input, &mut output)
        .await
        .map_err(error)?;
    output.flush().await.map_err(error)?;
    output.sync_all().await.map_err(error)?;
    drop(output);
    utalk_core::publish_download(tmp, name).map_err(error)
}

fn valid_png(data: &[u8]) -> bool {
    if data.len() < 33
        || data.len() > IMAGE_LIMIT
        || !data.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
    {
        return false;
    }
    let w = u32::from_be_bytes(data[16..20].try_into().unwrap());
    let h = u32::from_be_bytes(data[20..24].try_into().unwrap());
    w > 0 && h > 0 && w <= 16384 && h <= 16384 && w * h <= 32_000_000
}

pub(crate) fn decode_image(data: &str) -> Result<Vec<u8>, String> {
    if data.len() > IMAGE_LIMIT.div_ceil(3) * 4 {
        return Err("图片不能超过 16 MB".into());
    }
    let bytes = STANDARD.decode(data).map_err(error)?;
    if !valid_png(&bytes) {
        return Err("请粘贴有效的 PNG 图片，最多 3200 万像素".into());
    }
    Ok(bytes)
}
pub(crate) async fn send_image(
    app: &AppHandle,
    handle: &utalk_core::Handle,
    peer: &utalk_core::Peer,
    bytes: &[u8],
    room: Option<crate::rooms::Target>,
) -> Result<(), String> {
    let path = stage_png(app, bytes).await?;
    let result = async {
        if let Some(room) = room {
            handle.post(room.post(), Some((path.clone(), true))).await
        } else {
            handle.offer_for(peer, path.clone(), true).await
        }
        .map_err(error)
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(path).await;
    }
    result
}

pub(crate) async fn stage_png(app: &AppHandle, bytes: &[u8]) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_local_data_dir()
        .map_err(error)?
        .join("images");
    tokio::fs::create_dir_all(&dir).await.map_err(error)?;
    let path = dir.join(format!("图片-{}.png", Uuid::new_v4().simple()));
    let mut file = tokio::fs::File::create_new(&path).await.map_err(error)?;
    let write = async {
        file.write_all(bytes).await?;
        file.flush().await
    }
    .await;
    drop(file);
    if let Err(e) = write {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(error(e));
    }
    Ok(path)
}

#[tauri::command]
pub(crate) async fn screen_clip() -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        let uri: Vec<_> = "ms-screenclip:\0".encode_utf16().collect();
        // Only launch the fixed system URI. Reading the clipboard requires a user paste.
        let null = std::ptr::null();
        let result =
            unsafe { ShellExecuteW(std::ptr::null_mut(), null, uri.as_ptr(), null, null, 1) }
                as isize;
        if result > 32 {
            return Ok(());
        }
    }
    Err("无法启动截图工具，请按 Win + Shift + S 截图后粘贴".into())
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
) -> Result<(), String> {
    let handle = node(&state).await?;
    let policy = collision.unwrap_or(Collision::Rename);
    let dir = if save_as == Some(true) || matches!(policy, Collision::Replace) {
        let item = db.transfer(&uid).await.map_err(error)?;
        if item.outgoing || item.stage != Stage::Waiting {
            return Err("邀请已失效".into());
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
                handle.accept_confirmed(uid, to).await.map_err(error)
            } else if matches!(policy, Collision::Skip) {
                handle.accept_as_unless_exists(uid, to).await.map_err(error)
            } else {
                handle.accept_as(uid, to).await.map_err(error)
            };
        }
        if matches!(policy, Collision::Replace) {
            return Err("不支持覆盖整个文件夹".into());
        }
        let Some(parent) = pick(&window, Picker::Folder).await?.pop() else {
            return Ok(());
        };
        parent
    } else {
        download_root(window.app_handle(), &db).await?
    };
    if matches!(policy, Collision::Skip) {
        handle.accept_unless_exists(uid, dir).await.map_err(error)
    } else {
        handle.accept(uid, dir).await.map_err(error)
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
) -> Result<(), String> {
    // Only history IDs cross IPC. Paths, tickets and original room come from SQLite.
    let mut t = db.transfer(&uid).await.map_err(error)?;
    let link = t.group_share.as_ref().ok_or("此附件没有原生群下载信息")?;
    if db.transfer_peer(&uid).await.map_err(error)?.0 != format!("room:{}", link.room) {
        return Err("原群消息已失效".into());
    }
    if t.outgoing {
        let recipient = recipient.ok_or("请选择原收件人")?;
        if link.durable {
            use tauri::Emitter;
            use utalk_storage::group_jobs::Trigger;
            let trigger = if to_direct.unwrap_or(false) {
                Trigger::Direct
            } else {
                Trigger::Manual
            };
            let job = db
                .group_jobs(trigger, Some(&uid), Some(&recipient), None)
                .await
                .map_err(error)?
                .pop()
                .ok_or("原任务已失效或正在处理，请核对群成员")?;
            let h = node(&state).await?;
            return crate::group_jobs::dispatch(&db, &h, job, &mut None, trigger, &|n| {
                let _ = app.emit("utalk-event", &n);
            })
            .await;
        }
        t.uid = recipient;
    } else if recipient.is_some() {
        return Err("接收任务不支持转发".into());
    }
    let handle = node(&state).await?;
    if to_direct.unwrap_or_default() {
        handle.retry_group_as_direct(t).await.map_err(error)
    } else {
        handle.retry_group(t).await.map_err(error)
    }
}

#[tauri::command]
pub(crate) async fn tune_transfer(
    state: State<'_, Connection>,
    uid: String,
    rate: Option<u32>,
    first: bool,
) -> Result<(), String> {
    node(&state)
        .await?
        .tune_transfer(uid, rate, first)
        .await
        .map_err(error)
}

#[tauri::command]
pub(crate) async fn pause_file(
    state: State<'_, Connection>,
    uid: String,
    paused: bool,
) -> Result<(), String> {
    node(&state).await?.pause(uid, paused).await.map_err(error)
}

#[tauri::command]
pub(crate) async fn cancel_file(state: State<'_, Connection>, uid: String) -> Result<(), String> {
    node(&state).await?.cancel(uid).await.map_err(error)
}

#[tauri::command]
pub(crate) async fn recent_transfers(
    db: State<'_, History>,
) -> Result<Vec<TransferRecord>, String> {
    db.recent_transfers().await.map_err(error)
}

fn previewable(name: &str, clipboard: bool, size: u64) -> bool {
    size <= IMAGE_LIMIT as u64
        && (clipboard
            || std::path::Path::new(name).extension().is_some_and(|ext| {
                ["png", "jpg", "jpeg", "webp"]
                    .iter()
                    .any(|suffix| ext.eq_ignore_ascii_case(suffix))
            }))
}

// The renderer can only request paths from completed transfers by local UUID.
pub(crate) async fn saved(db: &History, uid: &str, image: bool) -> Result<PathBuf, String> {
    let item = db.transfer(uid).await.map_err(error)?;
    if item.folder
        || item.stage != Stage::Completed
        || (image && !previewable(&item.file.name, item.file.image, item.file.size))
    {
        return Err("文件不可用".into());
    }
    let path = item.path.ok_or("没有保存路径")?;
    let meta = tokio::fs::symlink_metadata(&path).await.map_err(error)?;
    if !meta.is_file() || meta.len() != item.file.size {
        return Err("文件已移动或内容已变化".into());
    }
    Ok(path)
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
) -> Result<Card, String> {
    if let Some(card) = card {
        if card.status > 3
            || card.signature.chars().count() > 128
            || card.signature.chars().any(char::is_control)
        {
            return Err("名片内容无效".into());
        }
        let png = card
            .avatar
            .as_deref()
            .map(|s| -> Result<_, String> {
                if s.len() > 512 * 1024 {
                    return Err("头像过大".into());
                }
                let bytes = STANDARD.decode(s).map_err(error)?;
                let size = imagesize::blob_size(&bytes).map_err(error)?;
                if size.width > 256 || size.height > 256 || preview_type(&bytes) != Some("png") {
                    return Err("请选择有效头像".into());
                }
                Ok(bytes)
            })
            .transpose()?;
        db.store_card(card.status, &card.signature, png.as_deref())
            .await
            .map_err(error)?;
        if let Ok(h) = node(&state).await {
            h.update_card(card.status, card.signature.clone(), png)
                .await
                .map_err(error)?;
        }
        return Ok(card);
    }
    let (status, signature, png) = db.own_card().await.map_err(error)?;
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
) -> Result<String, String> {
    let bytes = node(&state)
        .await?
        .native_avatar(addr, &device)
        .await
        .map_err(|_| "头像暂时不可用，请刷新联系人后重试")?;
    let mime = preview_type(&bytes).ok_or("头像格式无效")?;
    let size = imagesize::blob_size(&bytes).map_err(|_| "头像尺寸无效")?;
    if size.width > 1024 || size.height > 1024 {
        return Err("头像尺寸超过限制".into());
    }
    Ok(format!(
        "data:image/{mime};base64,{}",
        STANDARD.encode(bytes)
    ))
}

#[tauri::command]
pub(crate) async fn preview(db: State<'_, History>, uid: String) -> Result<String, String> {
    let path = saved(&db, &uid, true).await?;
    preview_path(path).await
}
pub(crate) async fn preview_path(path: PathBuf) -> Result<String, String> {
    let mut data = Vec::new();
    tokio::fs::File::open(path)
        .await
        .map_err(error)?
        .take(IMAGE_LIMIT as u64 + 1)
        .read_to_end(&mut data)
        .await
        .map_err(error)?;
    let mime = preview_type(&data).ok_or("图片格式或尺寸不支持预览")?;
    Ok(format!(
        "data:image/{mime};base64,{}",
        STANDARD.encode(data)
    ))
}

pub(crate) fn preview_type(data: &[u8]) -> Option<&'static str> {
    use imagesize::ImageType;
    if data.len() > IMAGE_LIMIT {
        return None;
    }
    let kind = imagesize::image_type(data).ok()?;
    let size = imagesize::blob_size(data).ok()?;
    if size.width == 0
        || size.height == 0
        || size.width > 16384
        || size.height > 16384
        || size.width * size.height > 32_000_000
    {
        return None;
    }
    match kind {
        ImageType::Png if valid_png(data) => Some("png"),
        ImageType::Jpeg => Some("jpeg"),
        ImageType::Webp => Some("webp"),
        _ => None,
    }
}
#[tauri::command]
pub(crate) async fn adjacent_images(
    db: State<'_, History>,
    uid: String,
) -> Result<[Option<utalk_core::Transfer>; 2], String> {
    db.adjacent_images(&uid).await.map_err(error)
}
#[tauri::command]
pub(crate) async fn reveal(db: State<'_, History>, uid: String) -> Result<(), String> {
    let item = db.transfer(&uid).await.map_err(error)?;
    let path = if item.folder {
        let path = item
            .path
            .filter(|_| item.stage == Stage::Completed)
            .ok_or("文件夹未完成")?;
        if !tokio::fs::symlink_metadata(&path)
            .await
            .map_err(error)?
            .is_dir()
        {
            return Err("文件夹已移动或删除".into());
        }
        path
    } else {
        saved(&db, &uid, false).await?
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer.exe")
            .arg("/select,")
            .arg(path)
            .creation_flags(0x08000000)
            .spawn()
            .map_err(error)?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("显示位置目前仅支持 Windows".into())
    }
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
