//! The native picker is the only source of save destinations. Only filesystem
//! paths come back; a non-local location (such as a URL) is refused.
//!
//! The system panels confirm replacing an existing name in a save dialog.
//! Callers still apply their own rule afterwards: numbering, skipping or
//! replacing. A picked shortcut or alias resolves to its target, which then
//! goes through the same link and reparse checks as any other path.
use crate::error::{CommandError, CommandResult};
use std::path::PathBuf;
use tauri_plugin_dialog::{DialogExt, FilePath};

pub enum Picker {
    Files,
    /// A folder to send.
    SendFolder,
    /// Where a received folder goes.
    SaveFolder,
    DownloadDir,
    AttachmentRoot,
    Save(String),
    ConfirmSave(String),
    SkipSave(String),
    Backup,
    Restore,
    Faces,
}

pub async fn pick(window: &tauri::Window, kind: Picker) -> CommandResult<Vec<PathBuf>> {
    let window = window.clone();
    // The blocking calls hand the panel to the main thread and wait here.
    tokio::task::spawn_blocking(move || show(&window, kind))
        .await
        .map_err(CommandError::from)?
        .map_err(|e| e.reword(|e| format!("无法选择文件或目录。{e}")))
}

fn local(path: FilePath) -> CommandResult<PathBuf> {
    path.into_path()
        .map_err(|_| CommandError::invalid("只能选择本机文件或目录"))
}

fn show(window: &tauri::Window, kind: Picker) -> CommandResult<Vec<PathBuf>> {
    let (title, name) = match &kind {
        Picker::SkipSave(name) => ("另存为（同名时跳过）", Some(name.clone())),
        Picker::ConfirmSave(name) => ("选择接收位置（确认后覆盖同名文件）", Some(name.clone())),
        Picker::Save(name) => ("另存为（同名时自动编号）", Some(name.clone())),
        Picker::Backup => ("创建备份（使用新文件名）", Some("uTalk.utbackup".into())),
        Picker::SendFolder => ("选择要发送的文件夹", None),
        Picker::SaveFolder => ("选择接收位置", None),
        Picker::DownloadDir => ("选择默认接收目录", None),
        Picker::AttachmentRoot => ("选择 MCP 授权目录", None),
        Picker::Restore => ("选择本机的 uTalk 备份", None),
        Picker::Files => ("选择要发送的文件", None),
        Picker::Faces => ("选择内网通安装目录或 Emotion 文件夹", None),
    };
    let dialog = window.dialog().file().set_parent(window).set_title(title);
    let one = |path: Option<FilePath>| path.map(local).transpose().map(Vec::from_iter);
    match kind {
        _ if name.is_some() => one(dialog
            .set_file_name(name.unwrap_or_default())
            .blocking_save_file()),
        Picker::SendFolder
        | Picker::SaveFolder
        | Picker::DownloadDir
        | Picker::AttachmentRoot
        | Picker::Faces => one(dialog.blocking_pick_folder()),
        Picker::Restore => one(dialog.blocking_pick_file()),
        _ => dialog
            .blocking_pick_files()
            .unwrap_or_default()
            .into_iter()
            .map(local)
            .collect(),
    }
}
