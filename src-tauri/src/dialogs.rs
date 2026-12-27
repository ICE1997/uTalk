//! The native picker is the only source of save destinations. Keep COM objects
//! on the blocking thread, returning just filesystem paths to the async caller.
use std::path::PathBuf;

pub enum Picker {
    Files,
    Folder,
    AttachmentRoot,
    Save(String),
    ConfirmSave(String),
    SkipSave(String),
    Backup,
    Restore,
}
pub async fn pick(window: &tauri::Window, kind: Picker) -> Result<Vec<PathBuf>, String> {
    #[cfg(windows)]
    {
        let owner = window.hwnd().map_err(|e| e.to_string())?.0 as isize;
        tokio::task::spawn_blocking(move || native(owner, kind))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("无法选择文件或目录。{e}"))
    }
    #[cfg(not(windows))]
    {
        let _ = (window, kind);
        Err("文件选择目前仅支持 Windows".into())
    }
}

#[cfg(windows)]
fn native(owner: isize, kind: Picker) -> windows::core::Result<Vec<PathBuf>> {
    use windows::{
        Win32::{
            Foundation::{ERROR_CANCELLED, HWND},
            System::Com::*,
            UI::Shell::*,
        },
        core::{HSTRING, Result},
    };
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    fn path(item: IShellItem) -> Result<PathBuf> {
        unsafe {
            let name = item.GetDisplayName(SIGDN_FILESYSPATH)?;
            let value = name.to_string();
            CoTaskMemFree(Some(name.0.cast()));
            Ok(PathBuf::from(value?))
        }
    }
    fn show(d: &IFileDialog, owner: isize) -> Result<bool> {
        match unsafe { d.Show(Some(HWND(owner as _))) } {
            Ok(()) => Ok(true),
            Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => Ok(false),
            Err(e) => Err(e),
        }
    }
    // Every successfully initialized apartment is balanced after its dialog
    // and result objects drop, including the cancel and error paths.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _guard = Apartment;
        let common =
            FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR | FOS_PATHMUSTEXIST | FOS_DONTADDTORECENT;
        let overwrite = matches!(kind, Picker::ConfirmSave(_));
        if matches!(
            kind,
            Picker::Save(_) | Picker::ConfirmSave(_) | Picker::SkipSave(_) | Picker::Backup
        ) {
            let (name, title) = match kind {
                Picker::SkipSave(name) => (name, "另存为（同名时跳过）"),
                Picker::ConfirmSave(name) => (name, "选择接收位置（确认后覆盖同名文件）"),
                Picker::Save(name) => (name, "另存为（同名时自动编号）"),
                _ => ("uTalk.utbackup".into(), "创建备份（请使用新文件名）"),
            };
            let d: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
            d.SetTitle(&HSTRING::from(title))?;
            let flags = d.GetOptions()? | common;
            d.SetOptions(if overwrite {
                flags | FOS_OVERWRITEPROMPT | FOS_NODEREFERENCELINKS
            } else {
                flags & !FOS_OVERWRITEPROMPT
            })?;
            d.SetFileName(&HSTRING::from(name))?;
            if !show(&d, owner)? {
                return Ok(vec![]);
            }
            return Ok(vec![path(d.GetResult()?)?]);
        }
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let (title, flags) = match kind {
            Picker::Folder => ("选择默认接收目录", FOS_PICKFOLDERS),
            Picker::AttachmentRoot => (
                "选择允许 MCP 创建附件草稿的目录",
                FOS_PICKFOLDERS | FOS_NODEREFERENCELINKS,
            ),
            Picker::Restore => (
                "选择本机的 uTalk 备份",
                FOS_FILEMUSTEXIST | FOS_NODEREFERENCELINKS,
            ),
            _ => (
                "选择要发送的文件",
                FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST | FOS_NODEREFERENCELINKS,
            ),
        };
        d.SetTitle(&HSTRING::from(title))?;
        d.SetOptions(d.GetOptions()? | common | flags)?;
        if !show(&d, owner)? {
            return Ok(vec![]);
        }
        let items = d.GetResults()?;
        (0..items.GetCount()?)
            .map(|i| path(items.GetItemAt(i)?))
            .collect()
    }
}
