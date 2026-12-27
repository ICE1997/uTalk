//! A draft only keeps metadata. Each read walks and locks the local path again,
//! validates the file by handle, and hashes the exact bytes that will be used.
use super::{Digest, Path, PathBuf, Root, Sha256, SystemTime, identifier};
use crate::{
    dialogs,
    files::{IMAGE_LIMIT, preview_type},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    fs::File,
    io::{Read, Seek},
};
use tokio::sync::Semaphore;

#[cfg(all(test, windows))]
mod tests;

const FILE_LIMIT: u64 = 1024 * 1024 * 1024;
const INVALID: &str = "附件不可用，请检查授权目录、文件类型和大小";
const CHANGED: &str = "附件已变化或不可用，请重新创建草稿";
const DIRECTORY: &str = "请选择本机磁盘上的普通目录，不能包含链接或重解析点";

// Keep one client's large files from occupying every worker or delaying approval.
static REQUESTS: Semaphore = Semaphore::const_new(2);
static DESKTOP: Semaphore = Semaphore::const_new(2);

async fn worker<T: Send + 'static>(
    gate: &'static Semaphore,
    error: &'static str,
    f: impl FnOnce() -> Option<T> + Send + 'static,
) -> Result<T, String> {
    let permit = gate.acquire().await.map_err(|_| error)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        f()
    })
    .await
    .ok()
    .flatten()
    .ok_or_else(|| error.to_owned())
}

impl Root {
    pub(super) fn name(&self) -> String {
        self.path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("本机目录")
            .to_owned()
    }

    pub(super) fn new(path: PathBuf) -> Result<Self, String> {
        let dir = local::open(&path, None).ok_or(DIRECTORY)?;
        Ok(Self {
            id: identifier(),
            path: dir.path,
            identity: dir.chain,
        })
    }
}

#[tauri::command]
pub(crate) async fn mcp_pick_root(window: tauri::Window) -> Result<Option<String>, String> {
    let Some(path) = dialogs::pick(&window, dialogs::Picker::AttachmentRoot)
        .await?
        .pop()
    else {
        return Ok(None);
    };
    worker(&DESKTOP, DIRECTORY, move || {
        Root::new(path)
            .ok()?
            .path
            .into_os_string()
            .into_string()
            .ok()
    })
    .await
    .map(Some)
}

// Reject Win32 device names (including names with extensions), NTFS streams,
// absolute paths, traversal, shell aliases and misleading display characters.
fn component(s: &str) -> bool {
    let stem = s
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !s.is_empty()
        && !s.ends_with([' ', '.'])
        && !s.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !s.chars().any(|c| {
            c.is_control() || matches!(c,'\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        && !matches!(
            stem.as_str(),
            "CON" | "PRN" | "NUL" | "AUX" | "CONIN$" | "CONOUT$" | "CLOCK$"
        )
        && !["COM", "LPT"].iter().any(|p| {
            stem.strip_prefix(p)
                .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
        })
}

#[derive(Clone, PartialEq)]
struct Stamp {
    identity: (u32, u32, u32),
    modified: SystemTime,
    created: SystemTime,
    size: u64,
}

#[cfg(windows)]
mod local {
    use super::*;
    use std::{
        fs::OpenOptions,
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    };
    use windows_sys::Win32::{
        Storage::FileSystem::*,
        System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE},
    };

    fn info(file: &File) -> Option<BY_HANDLE_FILE_INFORMATION> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: file owns a live handle and info is writable for the entire call.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
            || info.dwFileAttributes
                & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DEVICE | FILE_ATTRIBUTE_OFFLINE)
                != 0
        {
            return None;
        }
        Some(info)
    }

    pub(super) fn stamp(file: &File) -> Option<Stamp> {
        let info = info(file)?;
        let m = file.metadata().ok()?;
        if info.nNumberOfLinks != 1 || !m.is_file() {
            return None;
        }
        Some(Stamp {
            identity: (
                info.dwVolumeSerialNumber,
                info.nFileIndexHigh,
                info.nFileIndexLow,
            ),
            created: m.created().ok()?,
            modified: m.modified().ok()?,
            size: m.len(),
        })
    }

    // Do not bind directory write times. A sibling file may legitimately change.
    fn record(hash: &mut Sha256, info: &BY_HANDLE_FILE_INFORMATION) {
        for v in [
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
            info.ftCreationTime.dwHighDateTime,
            info.ftCreationTime.dwLowDateTime,
        ] {
            hash.update(v.to_le_bytes());
        }
    }

    fn canonical(file: &File) -> Option<PathBuf> {
        let mut buf = vec![0u16; 32768];
        // SAFETY: a live handle and writable UTF-16 storage of the advertised length.
        let n = unsafe {
            GetFinalPathNameByHandleW(file.as_raw_handle(), buf.as_mut_ptr(), buf.len() as u32, 0)
        } as usize;
        if n == 0 || n >= buf.len() {
            return None;
        }
        let full = String::from_utf16(&buf[..n]).ok()?;
        Some(PathBuf::from(full.strip_prefix(r"\\?\")?))
    }

    // Resolve one component at a time. Keeping all prior handles open prevents
    // renames, junction swaps and writes across validation, hashing and handoff.
    // None is a directory selected locally. For a file, validate the registered
    // ancestor before opening anything under it, including the leaf itself.
    pub(super) fn open(path: &Path, mut ancestor: Option<(&Path, [u8; 32])>) -> Option<Verified> {
        let directory = ancestor.is_none();
        let mut chain = Sha256::new();
        let path = path.to_str()?.replace('/', "\\");
        let drive = path.get(..3)?;
        if !drive.as_bytes()[0].is_ascii_alphabetic() || !drive.ends_with(":\\") {
            return None;
        }
        let wide = [drive.as_bytes()[0] as u16, b':' as u16, b'\\' as u16, 0];
        // SAFETY: wide is a NUL-terminated UTF-16 local drive root.
        if !matches!(
            unsafe { GetDriveTypeW(wide.as_ptr()) },
            DRIVE_FIXED | DRIVE_REMOVABLE
        ) {
            return None;
        }
        let relative = &path[3..];
        let relative = if directory {
            relative.strip_suffix('\\').unwrap_or(relative)
        } else {
            relative
        };
        let mut parts = relative.split('\\').peekable();
        let mut handles = Vec::new();
        let mut p = PathBuf::from(drive);
        while let Some(part) = parts.next() {
            if !component(part) {
                return None;
            }
            p.push(part);
            let dir = directory || parts.peek().is_some();
            if let Some((base, _)) = ancestor
                && (!dir || !base.starts_with(&p))
            {
                return None;
            }
            let flags = FILE_FLAG_OPEN_REPARSE_POINT
                | if dir {
                    FILE_FLAG_BACKUP_SEMANTICS
                } else {
                    FILE_FLAG_SEQUENTIAL_SCAN
                };
            let f = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(flags)
                .open(&p)
                .ok()?;
            let stat = info(&f)?;
            if dir != (stat.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) {
                return None;
            }
            if dir {
                record(&mut chain, &stat);
                if let Some((base, id)) = ancestor
                    && base == p
                {
                    if <[u8; 32]>::from(chain.clone().finalize()) != id {
                        return None;
                    }
                    ancestor = None;
                }
            }
            handles.push(f);
        }
        let file = handles.pop()?;
        let actual = canonical(&file)?;
        if !actual.to_str()?.eq_ignore_ascii_case(p.to_str()?) {
            return None;
        }
        Some(Verified {
            path: actual,
            file,
            _parents: handles,
            chain: chain.finalize().into(),
        })
    }
}

// The desktop bridge and its handle protections are Windows-only.
#[cfg(not(windows))]
mod local {
    use super::*;
    pub(super) fn stamp(_: &File) -> Option<Stamp> {
        None
    }
    pub(super) fn open(_: &Path, _: Option<(&Path, [u8; 32])>) -> Option<Verified> {
        None
    }
}

#[derive(Clone)]
pub(super) struct Attachment {
    pub(super) name: String,
    pub(super) kind: String,
    pub(super) size: u64,
    pub(super) digest: [u8; 32],
    path: PathBuf,
    stamp: Stamp,
    parents: [u8; 32],
}

pub(super) struct Verified {
    path: PathBuf,
    file: File,
    _parents: Vec<File>,
    chain: [u8; 32],
}

impl Verified {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    fn hash(
        &mut self,
        image: bool,
        expected: Option<&Stamp>,
    ) -> Option<(Stamp, [u8; 32], Vec<u8>)> {
        let stamp = local::stamp(&self.file)?;
        let max = if image {
            IMAGE_LIMIT as u64
        } else {
            FILE_LIMIT
        };
        if !(1..=max).contains(&stamp.size) || expected.is_some_and(|s| *s != stamp) {
            return None;
        }
        let mut hasher = Sha256::new();
        let mut data = Vec::new();
        if image {
            data.resize(stamp.size as usize, 0);
            self.file.read_exact(&mut data).ok()?;
            hasher.update(&data);
            let ext = self.path.extension()?.to_str()?.to_ascii_lowercase();
            if !matches!(
                (preview_type(&data)?, ext.as_str()),
                ("png", "png") | ("jpeg", "jpeg" | "jpg") | ("webp", "webp")
            ) {
                return None;
            }
        } else {
            let mut buf = vec![0u8; stamp.size.min(256 * 1024) as usize];
            let mut left = stamp.size;
            while left > 0 {
                let n = left.min(buf.len() as u64) as usize;
                self.file.read_exact(&mut buf[..n]).ok()?;
                hasher.update(&buf[..n]);
                left -= n as u64;
            }
        }
        if self.file.read(&mut [0]).ok()? != 0 || local::stamp(&self.file)? != stamp {
            return None;
        }
        self.file.rewind().ok()?;
        Some((stamp, hasher.finalize().into(), data))
    }
}

impl Attachment {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) async fn inspect(root: &Root, path: &str, kind: &str) -> Result<Self, String> {
        if !matches!(kind, "image" | "file")
            || path.chars().count() > 512
            || !path.split(['/', '\\']).all(component)
        {
            return Err(INVALID.into());
        }
        let path = root.path.join(path);
        let root = root.clone();
        let kind = kind.to_owned();
        worker(&REQUESTS, INVALID, move || {
            let mut file = local::open(&path, Some((&root.path, root.identity)))?;
            let name = file.path.file_name()?.to_str()?.to_owned();
            if name.encode_utf16().count() > 240 {
                return None;
            }
            let (stamp, digest, _) = file.hash(kind == "image", None)?;
            Some(Self {
                name,
                kind,
                size: stamp.size,
                digest,
                path: file.path,
                stamp,
                parents: file.chain,
            })
        })
        .await
    }

    fn check(&self) -> Option<(Verified, Vec<u8>)> {
        let mut file = local::open(&self.path, Some((self.path.parent()?, self.parents)))?;
        if file.path != self.path {
            return None;
        }
        let (_, digest, data) = file.hash(self.kind == "image", Some(&self.stamp))?;
        (digest == self.digest).then_some((file, data))
    }

    pub(super) async fn verified(&self) -> Result<Verified, String> {
        let a = self.clone();
        worker(&DESKTOP, CHANGED, move || Some(a.check()?.0)).await
    }

    pub(super) async fn preview(&self) -> Result<String, String> {
        if self.kind != "image" {
            return Err(INVALID.into());
        }
        let a = self.clone();
        worker(&DESKTOP, CHANGED, move || {
            let (_, data) = a.check()?;
            let mime = preview_type(&data)?;
            Some(format!(
                "data:image/{mime};base64,{}",
                STANDARD.encode(data)
            ))
        })
        .await
    }
}
