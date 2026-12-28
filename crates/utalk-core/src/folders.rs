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

/// Finder and AppleDouble metadata, never part of what the user meant to send.
fn metadata_entry(name: &str) -> bool {
    matches!(
        name,
        ".DS_Store"
            | "Icon\r"
            | ".localized"
            | ".Trashes"
            | ".fseventsd"
            | ".Spotlight-V100"
            | ".TemporaryItems"
            | ".DocumentRevisions-V100"
    ) || name.starts_with("._")
}

/// The name a peer (often on Windows) can store. Characters Windows rejects
/// become their full-width forms, a trailing dot or space and a reserved
/// device name get an underscore. The result is still checked by the strict
/// validator, so this only widens what can be sent, never what is accepted.
fn peer_name(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| match c {
            ':' => '：',
            '?' => '？',
            '*' => '＊',
            '|' => '｜',
            '"' => '＂',
            '<' => '＜',
            '>' => '＞',
            '\\' => '＼',
            '/' => '／',
            c if c.is_control()
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') =>
            {
                '_'
            }
            c => c,
        })
        .collect();
    let kept = out.trim_end_matches([' ', '.']).len();
    let trailing = out.len() - kept;
    out.truncate(kept);
    out.extend(std::iter::repeat_n('_', trailing));
    if component(&out).is_err() && component(&format!("_{out}")).is_ok() {
        // Reserved device names such as CON or COM1.txt.
        out.insert(0, '_');
    }
    out
}

/// A child to send: `None` for metadata, otherwise its local path and the
/// name the peer will see.
fn child_name(p: &Path) -> io::Result<Option<String>> {
    let name = p.file_name().and_then(|s| s.to_str()).ok_or_else(invalid)?;
    if metadata_entry(name) {
        return Ok(None);
    }
    let mapped = peer_name(name);
    component(&mapped)?;
    Ok(Some(mapped))
}

/// Find the local entry sent as `part`. A name is usually sent unchanged;
/// otherwise exactly one child maps to it, because the manifest rejected
/// case-folded collisions between mapped names.
fn local_child(parent: &Path, part: &str) -> io::Result<PathBuf> {
    let direct = parent.join(part);
    if fs::symlink_metadata(&direct).is_ok() {
        return Ok(direct);
    }
    for child in fs::read_dir(parent)? {
        let path = child?.path();
        if let Some(name) = path.file_name().and_then(|s| s.to_str())
            && !metadata_entry(name)
            && peer_name(name) == part
        {
            return Ok(path);
        }
    }
    Err(io::Error::other(crate::transfer::SourceChange::File))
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
                let Some(name) = child_name(&child)? else {
                    continue;
                };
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
                p = local_child(&p, part)?;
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
    use rustix::{
        fs::{CWD, RenameFlags, renameat_with},
        io::Errno,
    };
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        // Some file systems (SMB, FAT, older kernels) cannot rename without
        // replacing: macOS reports ENOTSUP, Linux EINVAL. Check, then rename.
        Err(e) if e == Errno::NOTSUP || e == Errno::INVAL => plain_rename(from, to),
        Err(e) => Err(e.into()),
    }
}
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn plain_rename(from: &Path, to: &Path) -> io::Result<()> {
    if fs::symlink_metadata(to).is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    fs::rename(from, to)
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
fn publish_in(staging: &Path, name: &str, skip: bool) -> io::Result<PathBuf> {
    component(name)?;
    for index in 0..1000 {
        if skip && index > 0 {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let target = staging.with_file_name(if index == 0 {
            name.to_owned()
        } else {
            format!("{name} ({index})")
        });
        if target.try_exists()? {
            continue;
        }
        match publish_to(staging, &target) {
            Ok(()) => return Ok(target),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("同名文件夹过多"))
}
/// Move a completed download into place. A skipped duplicate is discarded as
/// the user chose; any other failure keeps the received tree and names it.
pub(crate) fn publish(staging: TempDir, name: &str, skip: bool) -> io::Result<PathBuf> {
    match publish_in(staging.path(), name, skip) {
        Ok(target) => {
            let _ = staging.keep();
            Ok(target)
        }
        Err(e) if skip && e.kind() == io::ErrorKind::AlreadyExists => Err(e),
        Err(e) => {
            let kept = staging.keep();
            Err(io::Error::other(format!(
                "{e}。已接收的内容保留在 {}",
                kept.display()
            )))
        }
    }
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

    // Windows cannot create most of these names.
    #[cfg(unix)]
    #[tokio::test]
    async fn macos_names_are_skipped_or_mapped_for_the_peer() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("send");
        fs::create_dir_all(root.join("sub")).unwrap();
        for junk in [".DS_Store", "._a.txt", "Icon\r", "sub/.DS_Store"] {
            fs::write(root.join(junk), "meta").unwrap();
        }
        fs::write(root.join("a.txt"), "x").unwrap();
        fs::write(root.join("会议: 第1版?.txt"), "colon").unwrap();
        fs::write(root.join("sub/notes."), "dot").unwrap();
        fs::write(root.join("CON.txt"), "device").unwrap();
        let tree = Folder::inspect(root.clone()).await.unwrap();
        let paths: Vec<_> = tree.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "_CON.txt",
                "a.txt",
                "sub",
                r"sub\notes_",
                "会议： 第1版？.txt"
            ]
        );
        for (index, expected) in [(0, "device"), (3, "dot"), (4, "colon")] {
            let mut file = tree.open(index).await.unwrap();
            let mut text = String::new();
            tokio::io::AsyncReadExt::read_to_string(&mut file, &mut text)
                .await
                .unwrap();
            assert_eq!(text, expected);
        }
        tree.verify().await.unwrap();
        // Two local names that map to one peer name are still a collision.
        fs::write(root.join("会议： 第1版？.txt"), "twin").unwrap();
        assert!(Folder::inspect(root).await.is_err());
        // Received names stay strict.
        for name in ["a:b", "notes.", "._x\\..\\y"] {
            assert!(Names::default().add(name, false).is_err(), "{name}");
        }
    }

    #[test]
    fn failed_publish_keeps_the_received_tree() {
        let parent = tempfile::tempdir().unwrap();
        let staging = tempfile::tempdir_in(parent.path()).unwrap();
        fs::write(staging.path().join("data"), "payload").unwrap();
        let path = staging.path().to_owned();
        let error = publish(staging, "bad:name", false).unwrap_err();
        assert!(error.to_string().contains(&path.display().to_string()));
        assert_eq!(fs::read(path.join("data")).unwrap(), b"payload");
        // A skipped duplicate is discarded as chosen.
        let staging = tempfile::tempdir_in(parent.path()).unwrap();
        let path = staging.path().to_owned();
        fs::create_dir(parent.path().join("taken")).unwrap();
        let error = publish(staging, "taken", true).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert!(!path.exists());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn fallback_rename_never_replaces() {
        let parent = tempfile::tempdir().unwrap();
        let from = parent.path().join("from");
        let to = parent.path().join("to");
        fs::create_dir(&from).unwrap();
        fs::create_dir(&to).unwrap();
        assert_eq!(
            plain_rename(&from, &to).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        fs::remove_dir(&to).unwrap();
        plain_rename(&from, &to).unwrap();
        assert!(to.is_dir() && !from.exists());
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
