//! Directory-scoped maintenance for uTalk's own verified partial files.
//! Callers supply an observed file name and metadata, never a destination path.
use super::resume::{checkpoint_name, regular};
use serde::{Deserialize, Serialize};
use std::{io, path::Path, time::UNIX_EPOCH};
use tokio::{fs, sync::RwLock};

pub(crate) static DOWNLOADS: RwLock<()> = RwLock::const_new(());
const MAX: usize = 10000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Checkpoint {
    pub name: String,
    pub bytes: u64,
    pub modified: u64,
}

async fn inspect(root: &Path, name: &str) -> io::Result<Option<Checkpoint>> {
    if checkpoint_name(name).is_none() {
        return Ok(None);
    }
    let meta = match fs::symlink_metadata(root.join(name)).await {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    if !regular(&meta) {
        return Ok(None);
    }
    let modified = meta
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    Ok(Some(Checkpoint {
        name: name.to_owned(),
        bytes: meta.len(),
        modified,
    }))
}

async fn directory(root: &Path) -> io::Result<bool> {
    let meta = match fs::symlink_metadata(root).await {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        other => other?,
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("不能在重解析点清理断点"));
        }
    }
    if !meta.is_dir() {
        return Err(io::Error::other("请先选择普通接收目录"));
    }
    Ok(true)
}

pub async fn list(root: &Path) -> io::Result<Vec<Checkpoint>> {
    let mut rows = Vec::new();
    if !directory(root).await? {
        return Ok(rows);
    }
    let mut iter = fs::read_dir(root).await?;
    while let Some(entry) = iter.next_entry().await? {
        if let Some(name) = entry.file_name().to_str()
            && let Some(row) = inspect(root, name).await?
        {
            rows.push(row);
            if rows.len() == MAX {
                break;
            }
        }
    }
    rows.sort_by_key(|v| v.modified);
    Ok(rows)
}

pub async fn remove(root: &Path, rows: &[Checkpoint]) -> io::Result<usize> {
    let _guard = DOWNLOADS
        .try_write()
        .map_err(|_| io::Error::other("正在接收文件，请在接收结束后再清理"))?;
    if rows.len() > MAX || !directory(root).await? {
        return Err(io::Error::other("接收目录或清理范围已变化"));
    }
    let mut count = 0;
    for expected in rows {
        if inspect(root, &expected.name).await?.as_ref() == Some(expected) {
            fs::remove_file(root.join(&expected.name)).await?;
            count += 1;
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn cleanup_is_confined_rechecks_metadata_and_refuses_live_downloads() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let name = format!(".utalk-{}-{}.part", "b".repeat(32), "c".repeat(64));
        let path = root.join(&name);
        fs::write(&path, b"partial").await.unwrap();
        fs::write(root.join("data.part"), b"ordinary")
            .await
            .unwrap();
        let rows = list(root).await.unwrap();
        assert_eq!(rows.len(), 1);
        let guard = DOWNLOADS.read().await;
        assert!(remove(root, &rows).await.is_err());
        drop(guard);
        let mut unsafe_rows = rows.clone();
        unsafe_rows[0].name = format!("../{name}");
        assert!(inspect(root, &unsafe_rows[0].name).await.unwrap().is_none());
        fs::write(&path, b"changed payload").await.unwrap();
        assert_ne!(list(root).await.unwrap(), rows);
        // A separate unit test may hold a cache while the suite runs in parallel.
        for _ in 0..100 {
            if matches!(remove(root, &rows).await, Ok(0)) {
                assert!(path.exists());
                if matches!(remove(root, &list(root).await.unwrap()).await, Ok(1)) {
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(!path.exists());
        assert!(root.join("data.part").exists());
    }
}
