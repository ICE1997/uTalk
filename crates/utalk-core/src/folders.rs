//! A selection is a snapshot of names, sizes and modification times. Never walk
//! a directory again to decide what to send after the user has confirmed it.
use crate::{Error, Result};
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};
use tempfile::TempDir;
use utalk_protocol::FileMeta;

pub(crate) const LIMIT: usize = 10_000;
pub(crate) use utalk_domain::MAX_RELATIVE_PATH as PATH_LIMIT;
const DEPTH: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    pub(crate) root: PathBuf,
    pub(crate) entries: Arc<Vec<Entry>>,
    pub(crate) meta: FileMeta,
}
#[derive(Debug, PartialEq)]
pub(crate) struct Entry {
    pub path: String,
    pub directory: bool,
    pub size: u64,
    pub modified: SystemTime,
}

pub(crate) fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "文件夹传输数据无效或不完整")
}
fn component(name: &str) -> io::Result<()> {
    FileMeta {
        id: 0,
        name: name.into(),
        size: 0,
        image: false,
        modified: 0,
    }
    .validate()
    .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "目录中含有不支持的文件名"))
}
fn check_type(path: &Path) -> io::Result<fs::Metadata> {
    let m = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    let link = std::os::windows::fs::MetadataExt::file_attributes(&m) & 0x400 != 0;
    #[cfg(not(windows))]
    let link = m.is_symlink();
    if link || !(m.is_file() || m.is_dir()) {
        return Err(io::Error::other("不能传输链接、重解析点或特殊文件"));
    }
    Ok(m)
}
fn file_name(p: &Path) -> io::Result<String> {
    let name = p.file_name().and_then(|s| s.to_str()).ok_or_else(invalid)?;
    component(name)?;
    Ok(name.to_owned())
}
#[derive(Default)]
pub(crate) struct Names {
    entries: HashSet<String>,
    dirs: std::collections::HashMap<String, String>,
}
impl Names {
    /// Even implicit parent directories count towards the resource limit.
    pub fn add(&mut self, path: &str, directory: bool) -> io::Result<PathBuf> {
        if path.encode_utf16().count() > PATH_LIMIT {
            return Err(io::Error::other("相对路径超过 299 个字符"));
        }
        let mut parts = path.split('\\').peekable();
        let mut out = PathBuf::new();
        let mut name = String::new();
        let mut depth = 0;
        while let Some(p) = parts.next() {
            component(p)?;
            depth += 1;
            if depth > DEPTH {
                return Err(io::Error::other("文件夹层级超过 32 层"));
            }
            out.push(p);
            if !name.is_empty() {
                name.push('\\')
            }
            name.push_str(p);
            let key = name.to_uppercase();
            if parts.peek().is_some() || directory {
                if self.entries.contains(&key) && !self.dirs.contains_key(&key) {
                    return Err(invalid());
                }
                if self.dirs.entry(key.clone()).or_insert_with(|| name.clone()) != &name {
                    return Err(invalid());
                }
            } else if self.dirs.contains_key(&key) {
                return Err(invalid());
            }
            if parts.peek().is_none() && !self.entries.insert(key) {
                return Err(invalid());
            }
            if self.entries.len() > LIMIT || self.dirs.len() > LIMIT {
                return Err(io::Error::other("文件夹最多支持 10000 项"));
            }
        }
        Ok(out)
    }
}

impl Folder {
    pub fn size(&self) -> u64 {
        self.meta.size
    }
    pub fn items(&self) -> usize {
        self.entries.len()
    }
    pub async fn inspect(root: PathBuf) -> Result<Self> {
        tokio::task::spawn_blocking(move || Self::scan(root))
            .await
            .map_err(io::Error::other)?
    }
    fn scan(root: PathBuf) -> Result<Self> {
        let name = file_name(&root)?;
        if !check_type(&root)?.is_dir() {
            return Err(Error::File);
        }
        let mut entries = vec![];
        let mut names = Names::default();
        let mut stack = vec![(root.clone(), String::new())];
        let mut size = 0u64;
        while let Some((parent, prefix)) = stack.pop() {
            if !check_type(&parent)?.is_dir() {
                return Err(invalid().into());
            }
            for child in fs::read_dir(&parent)? {
                let child = child?.path();
                let name = file_name(&child)?;
                let stat = check_type(&child)?;
                if stat.is_file() && crate::resume::checkpoint_name(&name).is_some() {
                    continue;
                }
                let path = format!("{prefix}{name}");
                let directory = stat.is_dir();
                names.add(&path, directory)?;
                if directory {
                    stack.push((child, format!("{path}\\")))
                }
                let bytes = if directory { 0 } else { stat.len() };
                size = size.checked_add(bytes).ok_or_else(invalid)?;
                entries.push(Entry {
                    path,
                    directory,
                    size: bytes,
                    modified: stat.modified()?,
                });
            }
        }
        if size == 0 {
            return Err(Error::Folder("文件夹中至少需要一个非空文件"));
        }
        entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        let meta = FileMeta {
            id: 0,
            name,
            size,
            image: false,
            modified: 0,
        };
        meta.validate()?;
        Ok(Self {
            root,
            entries: Arc::new(entries),
            meta,
        })
    }
    pub(crate) async fn verify(&self) -> Result<()> {
        if self != &Self::inspect(self.root.clone()).await? {
            return Err(Error::Folder("文件夹内容已变化，请重新选择"));
        }
        Ok(())
    }
    pub(crate) async fn open(&self, idx: usize) -> io::Result<tokio::fs::File> {
        let copy = self.clone();
        tokio::task::spawn_blocking(move || {
            let entry = &copy.entries[idx];
            let mut p = copy.root.clone();
            for part in entry.path.split('\\') {
                if !check_type(&p)?.is_dir() {
                    return Err(invalid());
                }
                p.push(part)
            }
            let metadata = check_type(&p)?;
            if !metadata.is_file() {
                return Err(invalid());
            }
            let file = fs::File::open(p)?;
            let m = file.metadata()?;
            if !m.is_file() || m.len() != entry.size || m.modified()? != entry.modified {
                return Err(io::Error::other("发送文件已变化"));
            }
            Ok(tokio::fs::File::from_std(file))
        })
        .await
        .map_err(io::Error::other)?
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn publish_to(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    Ok(renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)?)
}
#[cfg(windows)]
fn publish_to(from: &Path, to: &Path) -> io::Result<()> {
    // MoveFileExW cannot replace a directory.
    fs::rename(from, to)
}
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn publish_to(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
pub(crate) fn publish(staging: TempDir, name: &str, skip: bool) -> io::Result<PathBuf> {
    component(name)?;
    for index in 0..1000 {
        if skip && index > 0 {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let target = staging.path().with_file_name(if index == 0 {
            name.to_owned()
        } else {
            format!("{name} ({index})")
        });
        if target.try_exists()? {
            continue;
        }
        match publish_to(staging.path(), &target) {
            Ok(()) => {
                let _ = staging.keep();
                return Ok(target);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("同名文件夹过多"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_escape_collisions_and_device_names() {
        for path in [
            r"..\evil",
            r"a\.\b",
            r"\share",
            r"\\host\x",
            r"C:\a",
            "a/b",
            "x:ads",
            "CON",
            "com4.doc",
            "bad.",
            r"a\\b",
            "a ",
            "x\u{202e}p",
        ] {
            assert!(Names::default().add(path, false).is_err(), "{path}");
        }
        let mut names = Names::default();
        names.add(r"a\b", false).unwrap();
        assert!(names.add(r"a\B", false).is_err());
        assert!(names.add("a", false).is_err());
        assert!(names.add(r"a\b\c", false).is_err());
        assert!(names.add(r"A\d", false).is_err());
        assert!(names.add(&"a\\".repeat(33), true).is_err());
    }

    #[tokio::test]
    async fn selection_excludes_empty_trees_links_and_late_additions() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_owned();
        fs::write(root.join("zero"), []).unwrap();
        let checkpoint = format!(".utalk-{}-{}.part", "a".repeat(32), "0".repeat(64));
        fs::write(root.join(checkpoint), b"unrelated private attachment").unwrap();
        assert!(Folder::inspect(root.clone()).await.is_err());
        fs::write(root.join("file"), "x").unwrap();
        let tree = Folder::inspect(root.clone()).await.unwrap();
        fs::write(root.join("late"), "x").unwrap();
        assert!(tree.verify().await.is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&root, root.join("cycle")).unwrap();
            assert!(Folder::inspect(root).await.is_err());
        }
    }
}
