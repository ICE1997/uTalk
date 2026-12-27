//! A selection is a snapshot of names, sizes and modification times. Never walk
//! a directory again to decide what to send after the user has confirmed it.
use crate::{Error, Result};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use tempfile::TempDir;
use utalk_domain::folder::{Entry, FolderManifest, ManifestBuilder, Selection, component};
pub(crate) use utalk_domain::folder::{LIMIT, Names, invalid};

/// Only the transport can open the files in a validated selection.
#[derive(Clone, Debug, PartialEq)]
pub struct Folder(pub(crate) FolderManifest);

impl std::ops::Deref for Folder {
    type Target = Selection;
    fn deref(&self) -> &Selection {
        self.0.selection()
    }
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
        file_name(&root)?;
        if !check_type(&root)?.is_dir() {
            return Err(Error::File);
        }
        let mut builder = ManifestBuilder::default();
        let mut stack = vec![(root.clone(), String::new())];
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
                if directory {
                    stack.push((child, format!("{path}\\")))
                }
                let bytes = if directory { 0 } else { stat.len() };
                builder.push(Entry {
                    path,
                    directory,
                    size: bytes,
                    modified: stat.modified()?,
                })?;
            }
        }
        let manifest = builder.finish(root)?;
        if manifest.selection().meta.size == 0 {
            return Err(Error::Folder("文件夹中至少需要一个非空文件"));
        }
        Ok(Self(manifest))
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
                return Err(io::Error::other(crate::transfer::SourceChange::File));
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
