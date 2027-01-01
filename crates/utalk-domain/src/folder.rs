//! Validated, immutable folder selections shared by delivery attempts.
//! The caller supplies observations; this module never reads the filesystem.
use crate::{FileMeta, MAX_RELATIVE_PATH as PATH_LIMIT};
use std::{collections::HashSet, io, path::PathBuf, sync::Arc, time::SystemTime};

pub const LIMIT: usize = 10_000;
const DEPTH: usize = 32;

#[derive(Debug, PartialEq)]
pub struct Selection {
    pub root: PathBuf,
    pub entries: Vec<Entry>,
    pub meta: FileMeta,
}
#[derive(Debug)]
pub struct Entry {
    pub path: String,
    pub directory: bool,
    pub size: u64,
    /// Sent to the peer, but a directory's time never decides whether the
    /// selection changed: Finder and indexers touch it with nothing to send.
    pub modified: SystemTime,
}
impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
            && self.directory == other.directory
            && self.size == other.size
            && (self.directory || self.modified == other.modified)
    }
}

pub fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "文件夹传输数据无效或不完整")
}
pub fn component(name: &str) -> io::Result<()> {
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
#[derive(Default)]
pub struct Names {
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

#[derive(Clone, Debug, PartialEq)]
pub struct FolderManifest(Arc<Selection>);

impl FolderManifest {
    pub fn selection(&self) -> &Selection {
        &self.0
    }
}

#[derive(Default)]
pub struct ManifestBuilder {
    names: Names,
    entries: Vec<Entry>,
    size: u64,
}

impl ManifestBuilder {
    pub fn push(&mut self, entry: Entry) -> io::Result<()> {
        self.names.add(&entry.path, entry.directory)?;
        if entry.directory && entry.size != 0 {
            return Err(invalid());
        }
        self.size = self.size.checked_add(entry.size).ok_or_else(invalid)?;
        self.entries.push(entry);
        Ok(())
    }

    pub fn finish(mut self, root: PathBuf) -> io::Result<FolderManifest> {
        let name = root
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(invalid)?;
        let meta = FileMeta {
            id: 0,
            name: name.into(),
            size: self.size,
            image: false,
            modified: 0,
        };
        meta.validate().map_err(|_| invalid())?;
        self.entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        Ok(FolderManifest(Arc::new(Selection {
            root,
            entries: self.entries,
            meta,
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, size: u64) -> Entry {
        Entry {
            path: path.into(),
            directory: false,
            size,
            modified: SystemTime::UNIX_EPOCH,
        }
    }

    #[test]
    fn one_sorted_manifest_is_shared_across_invitations() {
        let mut builder = ManifestBuilder::default();
        builder.push(file("z.txt", 3)).unwrap();
        builder.push(file(r"a\one.txt", 2)).unwrap();
        let manifest = builder.finish("sample".into()).unwrap();
        let other_member = manifest.clone();
        let selection = manifest.selection();
        assert!(std::ptr::eq(selection, other_member.selection()));
        assert_eq!(selection.meta.size, 5);
        assert_eq!(selection.entries[0].path, r"a\one.txt");
    }

    #[test]
    fn cannot_add_colliding_or_escaping_entries() {
        let mut builder = ManifestBuilder::default();
        builder.push(file(r"logs\a", 1)).unwrap();
        assert!(builder.push(file(r"logs\A", 1)).is_err());
        assert!(builder.push(file(r"..\other", 1)).is_err());
        assert!(builder.push(file("overflow", u64::MAX)).is_err());
    }
}
