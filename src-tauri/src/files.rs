use crate::{Connection, node};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{net::SocketAddrV4, path::PathBuf};
use tauri::{AppHandle, Manager, State};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use utalk_core::Stage;
use utalk_storage::{History, TransferRecord};
use uuid::Uuid;

const IMAGE_LIMIT: usize = 16 * 1024 * 1024;

fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Clone, serde::Serialize)]
pub(crate) struct Picked {
    token: String,
    name: String,
    size: u64,
    #[serde(skip)]
    path: PathBuf,
}

#[cfg(windows)]
fn pick(owner: isize) -> Result<Option<PathBuf>, String> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    let mut buf = vec![0u16; 32768];
    let title: Vec<_> = "选择要发送的文件\0".encode_utf16().collect();
    let filter: Vec<_> = "所有文件\0*.*\0\0".encode_utf16().collect();
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner as _,
        lpstrTitle: title.as_ptr(),
        lpstrFilter: filter.as_ptr(),
        lpstrFile: buf.as_mut_ptr(),
        nMaxFile: buf.len() as u32,
        Flags: OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_EXPLORER
            | OFN_HIDEREADONLY
            | OFN_DONTADDTORECENT,
        ..Default::default()
    };
    // The dialog is synchronous. All pointers refer to live, terminated buffers.
    if unsafe { GetOpenFileNameW(&mut dialog) } == 0 {
        let code = unsafe { CommDlgExtendedError() };
        if code == 0 {
            return Ok(None);
        }
        return Err(format!("文件选择失败 ({code})"));
    }
    let end = buf.iter().position(|&c| c == 0).ok_or("文件名过长")?;
    Ok(Some(OsString::from_wide(&buf[..end]).into()))
}

#[tauri::command]
pub(crate) async fn choose_file(
    window: tauri::Window,
    state: State<'_, Connection>,
) -> Result<Option<Picked>, String> {
    #[cfg(not(windows))]
    {
        let _ = (window, state);
        Err("文件选择目前仅支持 Windows".into())
    }
    #[cfg(windows)]
    {
        let addr = node(&state).await?.addr();
        let hwnd = window.hwnd().map_err(error)?.0 as isize;
        let path = tokio::task::spawn_blocking(move || pick(hwnd))
            .await
            .map_err(error)??;
        let Some(path) = path else { return Ok(None) };
        let meta = tokio::fs::symlink_metadata(&path).await.map_err(error)?;
        if !meta.is_file() || meta.len() == 0 {
            return Err("请选择非空的普通文件".into());
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("无法读取文件名")?
            .to_owned();
        let mut slot = state.lock().await;
        let session = slot
            .session
            .as_mut()
            .filter(|s| s.node.addr() == addr)
            .ok_or("已断开连接")?;
        let token = Uuid::new_v4().to_string();
        let size = meta.len();
        let picked = Picked {
            token,
            name,
            size,
            path,
        };
        session.picked = Some(picked.clone());
        Ok(Some(picked))
    }
}

#[tauri::command]
pub(crate) async fn send_file(
    state: State<'_, Connection>,
    addr: SocketAddrV4,
    user: String,
    host: String,
    token: String,
) -> Result<(), String> {
    let (handle, picked) = {
        let slot = state.lock().await;
        let session = slot.session.as_ref().ok_or("已断开连接")?;
        let picked = session
            .picked
            .as_ref()
            .filter(|p| p.token == token)
            .ok_or("请重新选择文件")?;
        (session.node.clone(), (picked.path.clone(), picked.size))
    };
    if tokio::fs::metadata(&picked.0).await.map_err(error)?.len() != picked.1 {
        return Err("文件已变化，请重新选择".into());
    }
    handle
        .offer(addr, user, host, picked.0, false)
        .await
        .map_err(error)?;
    if let Some(s) = state.lock().await.session.as_mut() {
        s.picked.take_if(|p| p.token == token);
    }
    Ok(())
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

#[tauri::command]
pub(crate) async fn send_image(
    app: AppHandle,
    state: State<'_, Connection>,
    addr: SocketAddrV4,
    user: String,
    host: String,
    data: String,
) -> Result<(), String> {
    let handle = node(&state).await?;
    if data.len() > IMAGE_LIMIT.div_ceil(3) * 4 {
        return Err("图片不能超过 16 MB".into());
    }
    let bytes = STANDARD.decode(data).map_err(error)?;
    if !valid_png(&bytes) {
        return Err("请粘贴有效的 PNG 图片，最多 3200 万像素".into());
    }
    let dir = app
        .path()
        .app_local_data_dir()
        .map_err(error)?
        .join("images");
    tokio::fs::create_dir_all(&dir).await.map_err(error)?;
    let path = dir.join(format!("图片-{}.png", Uuid::new_v4().simple()));
    let mut file = tokio::fs::File::create_new(&path).await.map_err(error)?;
    let result = async {
        file.write_all(&bytes).await.map_err(error)?;
        file.flush().await.map_err(error)?;
        drop(file);
        handle
            .offer(addr, user, host, path.clone(), true)
            .await
            .map_err(error)
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(path).await;
    }
    result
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
#[tauri::command]
pub(crate) async fn accept_file(
    app: AppHandle,
    state: State<'_, Connection>,
    uid: String,
) -> Result<(), String> {
    let dir = app.path().download_dir().map_err(error)?.join("uTalk");
    node(&state).await?.accept(uid, dir).await.map_err(error)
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
            || std::path::Path::new(name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("png")))
}

// The renderer can only request paths from completed transfers by local UUID.
async fn saved(db: &History, uid: &str, image: bool) -> Result<PathBuf, String> {
    let item = db.transfer(uid).await.map_err(error)?;
    if item.stage != Stage::Completed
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
#[tauri::command]
pub(crate) async fn preview(db: State<'_, History>, uid: String) -> Result<String, String> {
    let path = saved(&db, &uid, true).await?;
    let mut data = Vec::new();
    tokio::fs::File::open(path)
        .await
        .map_err(error)?
        .take(IMAGE_LIMIT as u64 + 1)
        .read_to_end(&mut data)
        .await
        .map_err(error)?;
    if !valid_png(&data) {
        return Err("图片不支持预览".into());
    }
    Ok(format!("data:image/png;base64,{}", STANDARD.encode(data)))
}
#[tauri::command]
pub(crate) async fn reveal(db: State<'_, History>, uid: String) -> Result<(), String> {
    let path = saved(&db, &uid, false).await?;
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
        data[16..20].copy_from_slice(&40000_u32.to_be_bytes());
        assert!(!valid_png(&data));
        assert!(!valid_png(b"not a PNG"));
    }
}
