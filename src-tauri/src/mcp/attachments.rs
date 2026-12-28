//! A send record only keeps metadata. Each read walks and locks the local path again,
//! validates the file by handle, and hashes the exact bytes that will be used.
use super::{Digest, Path, PathBuf, Root, Sha256, SystemTime, identifier};
use crate::{
    dialogs,
    files::{IMAGE_LIMIT, preview_type},
};
use std::{
    fs::File,
    io::{Read, Seek},
};
use tokio::sync::Semaphore;

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests;

const FILE_LIMIT: u64 = 1024 * 1024 * 1024;
const INVALID: &str = "附件不可用，请检查授权目录、文件类型和大小";
const CHANGED: &str = "附件已变化或不可用，请核实后重新提交";
const DIRECTORY: &str = "请选择本机磁盘上的普通目录，不能包含链接或重解析点";

// Keep one client's large files from occupying every worker or delaying submission.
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
        let dir = local::open(&path, Target::Directory).ok_or(DIRECTORY)?;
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
// traversal, shell aliases and misleading display characters.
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

// Never offer application data or common credential stores. Check the canonical
// path from the open handle too, before reading any bytes. Users remain
// responsible for limiting which clients may send arbitrary local files.
fn protected(path: &Path) -> bool {
    let Some(path) = path.to_str() else {
        return true;
    };
    let path = path.replace('/', "\\").to_lowercase();
    let mut parts = path.rsplit('\\');
    let name = parts.next().unwrap_or_default();
    if path.contains(r"\microsoft\credentials\")
        || path.contains(r"\library\keychains\")
        || parts.any(|part| {
            matches!(
                part,
                "local.utalk.desktop"
                    // MCP clients keep uTalk access keys, logs and their own credentials here.
                    | ".codex"
                    | ".claude"
                    | ".cursor"
                    | ".codeium"
                    | ".ssh"
                    | ".gnupg"
                    | ".aws"
                    | ".azure"
                    | ".kube"
                    | ".docker"
                    | ".password-store"
            )
        })
    {
        return true;
    }
    if matches!(
        name,
        "mcp.dat"
            | "privacy.dat"
            | "history.sqlite3"
            | ".env"
            | ".npmrc"
            | ".pypirc"
            | ".netrc"
            | "_netrc"
            | ".git-credentials"
            | "id_rsa"
            | "id_ecdsa"
            | "id_ed25519"
            | "id_dsa"
            | "auth.json"
            | "claude_desktop_config.json"
            | ".mcp.json"
            | "mcp_config.json"
    ) || name.starts_with("history.sqlite3-")
        || name.starts_with(".claude.json")
        || name.starts_with(".env.")
        || name.rsplit_once('.').is_some_and(|(_, ext)| {
            matches!(ext, "key" | "pem" | "ppk" | "p12" | "pfx" | "kdbx" | "jks")
        })
    {
        return true;
    }
    let parent = path.rsplit_once('\\').map_or("", |(p, _)| p);
    // Editor-level MCP configuration (VS Code, its forks and workspaces) can
    // contain a live uTalk access key.
    if name == "mcp.json" || name.starts_with("mcp.json.") {
        return parent.ends_with(r"\.vscode") || parent.ends_with(r"\user");
    }
    // Codex configuration can contain a live uTalk access key.
    if name == "config.toml" || name.starts_with("config.toml.") {
        return parent.ends_with(r"\.codex")
            || std::env::var("CODEX_HOME").is_ok_and(|home| {
                home.replace('/', "\\")
                    .trim_end_matches('\\')
                    .to_lowercase()
                    == parent
            });
    }
    false
}

/// The environment variable that carries a uTalk access key in every client
/// configuration the desktop generates.
const TOKEN_VAR: &str = "UTALK_MCP_TOKEN";

/// Finds the access-key variable name, in UTF-8 or UTF-16LE, across chunk
/// boundaries. A file that names it may hold a live key and is never sent.
#[derive(Default)]
struct TokenScan {
    tail: Vec<u8>,
    found: bool,
}
impl TokenScan {
    fn needles() -> [Vec<u8>; 2] {
        [
            TOKEN_VAR.as_bytes().to_vec(),
            TOKEN_VAR
                .encode_utf16()
                .flat_map(|u| u.to_le_bytes())
                .collect(),
        ]
    }

    fn feed(&mut self, chunk: &[u8]) {
        if self.found {
            return;
        }
        let needles = Self::needles();
        let longest = needles.iter().map(Vec::len).max().unwrap_or(0);
        let mut joined = std::mem::take(&mut self.tail);
        joined.extend_from_slice(chunk);
        self.found = joined
            .iter()
            .enumerate()
            .any(|(i, &b)| b == b'U' && needles.iter().any(|n| joined[i..].starts_with(n)));
        let keep = joined.len().min(longest - 1);
        self.tail = joined.split_off(joined.len() - keep);
    }
}

enum Target<'a> {
    Directory,
    File(Option<(&'a Path, [u8; 32])>),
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
    // For scoped files and rechecks, validate the pinned ancestor before
    // opening anything under it, including the leaf itself.
    pub(super) fn open(path: &Path, target: Target<'_>) -> Option<Verified> {
        let (directory, mut ancestor) = match target {
            Target::Directory => (true, None),
            Target::File(base) => (false, base),
        };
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
            // Checking before descending also covers a file at a drive root.
            if let Some((base, id)) = ancestor
                && base == p
            {
                if <[u8; 32]>::from(chain.clone().finalize()) != id {
                    return None;
                }
                ancestor = None;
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
            }
            handles.push(f);
        }
        let file = handles.pop()?;
        let actual = canonical(&file)?;
        if !actual.to_str()?.eq_ignore_ascii_case(p.to_str()?) || (!directory && protected(&actual))
        {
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

// Resolve one component at a time with openat(O_NOFOLLOW) from the held
// parent descriptor, so a renamed parent or a swapped symlink cannot redirect
// the walk. F_GETPATH then confirms the final location. Local volumes only.
#[cfg(target_os = "macos")]
mod local {
    use super::*;
    use std::{
        ffi::CString,
        fs::Metadata,
        os::{
            fd::{AsRawFd, FromRawFd, OwnedFd},
            unix::{ffi::OsStrExt, fs::MetadataExt},
        },
    };

    pub(super) fn stamp(file: &File) -> Option<Stamp> {
        let m = file.metadata().ok()?;
        if m.nlink() != 1 || !m.is_file() {
            return None;
        }
        let ino = m.ino();
        Some(Stamp {
            identity: (m.dev() as u32, (ino >> 32) as u32, ino as u32),
            created: m.created().ok()?,
            modified: m.modified().ok()?,
            size: m.len(),
        })
    }

    // Do not bind directory modification times. A sibling may change.
    fn record(hash: &mut Sha256, m: &Metadata) {
        hash.update(m.dev().to_le_bytes());
        hash.update(m.ino().to_le_bytes());
        if let Ok(created) = m.created()
            && let Ok(since) = created.duration_since(SystemTime::UNIX_EPOCH)
        {
            hash.update(since.as_nanos().to_le_bytes());
        }
    }

    fn local_volume(file: &File) -> bool {
        let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
        // SAFETY: a live descriptor and writable storage for one statfs.
        if unsafe { libc::fstatfs(file.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
            return false;
        }
        // SAFETY: fstatfs succeeded and initialized the structure.
        let stat = unsafe { stat.assume_init() };
        stat.f_flags & libc::MNT_LOCAL as u32 != 0
    }

    fn canonical(file: &File) -> Option<PathBuf> {
        let mut buf = vec![0u8; libc::PATH_MAX as usize];
        // SAFETY: F_GETPATH writes at most MAXPATHLEN bytes into the buffer.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) } == -1 {
            return None;
        }
        let end = buf.iter().position(|&b| b == 0)?;
        Some(PathBuf::from(std::str::from_utf8(&buf[..end]).ok()?))
    }

    // /var, /tmp and /etc are root-owned, SIP-protected links into /private.
    // Resolve only such a top-level link; every other link is still refused.
    fn system_prefix(text: &str) -> Option<String> {
        let rest = text.strip_prefix('/')?;
        let (first, tail) = rest.split_once('/').unwrap_or((rest, ""));
        let top = Path::new("/").join(first);
        match std::fs::symlink_metadata(&top) {
            Ok(m) if m.file_type().is_symlink() && m.uid() == 0 => {
                let target = std::fs::canonicalize(&top).ok()?;
                let target = target.to_str()?;
                Some(if tail.is_empty() {
                    target.to_owned()
                } else {
                    format!("{target}/{tail}")
                })
            }
            _ => Some(text.to_owned()),
        }
    }

    fn open_at(parent: Option<&File>, name: &str, dir: bool) -> Option<File> {
        let name = CString::new(name).ok()?;
        let flags = libc::O_RDONLY
            | libc::O_NOFOLLOW
            | libc::O_CLOEXEC
            | if dir { libc::O_DIRECTORY } else { 0 };
        let base = parent.map_or(libc::AT_FDCWD, |p| p.as_raw_fd());
        // SAFETY: a NUL-terminated name and either a live directory descriptor
        // or AT_FDCWD with the absolute root. The result is owned exactly once.
        let fd = unsafe { libc::openat(base, name.as_ptr(), flags) };
        (fd >= 0).then(|| File::from(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    pub(super) fn open(path: &Path, target: Target<'_>) -> Option<Verified> {
        let (directory, mut ancestor) = match target {
            Target::Directory => (true, None),
            Target::File(base) => (false, base),
        };
        let mut chain = Sha256::new();
        // Clients may use either separator, as on Windows. `component` rejects
        // a backslash inside a name, so this cannot merge two names.
        let text = system_prefix(&path.to_str()?.replace('\\', "/"))?;
        let relative = text.strip_prefix('/')?;
        let relative = if directory {
            relative.strip_suffix('/').unwrap_or(relative)
        } else {
            relative
        };
        if relative.is_empty() || path.as_os_str().as_bytes().contains(&0) {
            return None;
        }
        let mut parts = relative.split('/').peekable();
        let mut handles = vec![open_at(None, "/", true)?];
        let mut p = PathBuf::from("/");
        while let Some(part) = parts.next() {
            if !component(part) {
                return None;
            }
            if let Some((base, id)) = ancestor
                && base == p
            {
                if <[u8; 32]>::from(chain.clone().finalize()) != id {
                    return None;
                }
                ancestor = None;
            }
            p.push(part);
            let dir = directory || parts.peek().is_some();
            if let Some((base, _)) = ancestor
                && (!dir || !base.starts_with(&p))
            {
                return None;
            }
            let f = open_at(handles.last(), part, dir)?;
            let stat = f.metadata().ok()?;
            if dir != stat.is_dir() || (!dir && !stat.is_file()) {
                return None;
            }
            if dir {
                record(&mut chain, &stat);
            }
            handles.push(f);
        }
        let file = handles.pop()?;
        let actual = canonical(&file)?;
        // APFS and HFS+ are case-insensitive by default.
        if !local_volume(&file)
            || !actual.to_str()?.eq_ignore_ascii_case(p.to_str()?)
            || (!directory && protected(&actual))
        {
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

#[cfg(not(any(windows, target_os = "macos")))]
mod local {
    use super::*;
    pub(super) fn stamp(_: &File) -> Option<Stamp> {
        None
    }
    pub(super) fn open(_: &Path, _: Target<'_>) -> Option<Verified> {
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

    fn hash(&mut self, image: bool, expected: Option<&Stamp>) -> Option<(Stamp, [u8; 32])> {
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
        let mut scan = TokenScan::default();
        if image {
            let mut data = vec![0; stamp.size as usize];
            self.file.read_exact(&mut data).ok()?;
            hasher.update(&data);
            scan.feed(&data);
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
                scan.feed(&buf[..n]);
                left -= n as u64;
            }
        }
        if scan.found {
            return None;
        }
        if self.file.read(&mut [0]).ok()? != 0 || local::stamp(&self.file)? != stamp {
            return None;
        }
        self.file.rewind().ok()?;
        Some((stamp, hasher.finalize().into()))
    }
}

impl Attachment {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) async fn inspect(
        root: Option<&Root>,
        path: &str,
        kind: &str,
    ) -> Result<Self, String> {
        if !matches!(kind, "image" | "file") || path.chars().count() > 512 {
            return Err(INVALID.into());
        }
        let path = match root {
            Some(r) if path.split(['/', '\\']).all(component) => r.path.join(path),
            None if Path::new(path).is_absolute() => PathBuf::from(path),
            _ => return Err(INVALID.into()),
        };
        if protected(&path) {
            return Err(INVALID.into());
        }
        let root = root.cloned();
        let kind = kind.to_owned();
        worker(&REQUESTS, INVALID, move || {
            let base = root.as_ref().map(|r| (r.path.as_path(), r.identity));
            let mut file = local::open(&path, Target::File(base))?;
            let name = file.path.file_name()?.to_str()?.to_owned();
            if name.encode_utf16().count() > 240 {
                return None;
            }
            let (stamp, digest) = file.hash(kind == "image", None)?;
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

    fn check(&self) -> Option<Verified> {
        let mut file = local::open(
            &self.path,
            Target::File(Some((self.path.parent()?, self.parents))),
        )?;
        if file.path != self.path {
            return None;
        }
        let (_, digest) = file.hash(self.kind == "image", Some(&self.stamp))?;
        (digest == self.digest).then_some(file)
    }

    pub(super) async fn verified(&self) -> Result<Verified, String> {
        let a = self.clone();
        worker(&DESKTOP, CHANGED, move || a.check()).await
    }
}
