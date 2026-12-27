//! Local commitments for deferred direct transfers. No protocol fields change.
use super::*;
use sha2::{Digest, Sha256};
use std::{path::Path, time::SystemTime};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSnapshot {
    pub path: PathBuf,
    pub size: u64,
    pub items: Option<usize>,
    pub modified: SystemTime,
    pub digest: [u8; 32],
}

pub(super) enum Content {
    File(Source),
    Folder(Folder),
}
/// Keep the checked file descriptor or the exact verified directory manifest
/// through submission. The local UID links a terminal event to one attempt.
pub struct CheckedOffer {
    pub(super) content: Content,
    uid: Uuid,
    pub(super) snapshot: FileSnapshot,
}

async fn hash_file(
    file: &mut File,
    size: u64,
    modified: SystemTime,
    h: &mut Sha256,
    buf: &mut [u8],
) -> Result<()> {
    let mut left = size;
    while left > 0 {
        let count = left.min(buf.len() as u64) as usize;
        file.read_exact(&mut buf[..count]).await?;
        h.update(&buf[..count]);
        left -= count as u64;
    }
    let stat = file.metadata().await?;
    if stat.len() != size || stat.modified()? != modified {
        return Err(Error::File);
    }
    file.rewind().await?;
    Ok(())
}

impl FileSnapshot {
    // Classic may wait minutes before accepting an offer, or request another
    // download on the same ticket. Verify the handle we are going to send.
    pub(super) async fn validate_file(&self, file: &mut File) -> io::Result<()> {
        file.rewind().await?;
        let mut h = Sha256::new();
        hash_file(
            file,
            self.size,
            self.modified,
            &mut h,
            &mut vec![0; 256 * 1024],
        )
        .await
        .map_err(|_| io::Error::other("发送文件已变化"))?;
        if <[u8; 32]>::from(h.finalize()) != self.digest {
            return Err(io::Error::other("发送文件已变化"));
        }
        Ok(())
    }
}

impl CheckedOffer {
    pub async fn inspect(path: &Path) -> Result<Self> {
        let meta = tokio::fs::symlink_metadata(path).await?;
        #[cfg(windows)]
        if std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0 {
            return Err(Error::File);
        }
        let modified = meta.modified()?;
        let mut h = Sha256::new();
        let mut buf = vec![0; 256 * 1024];
        let (content, uid, size, items) = if meta.is_dir() {
            let tree = Folder::inspect(path.into()).await?;
            for (i, entry) in tree.entries.iter().enumerate() {
                // Length-prefix the manifest so a filename cannot change field boundaries.
                let description =
                    serde_json::to_vec(&(&entry.path, entry.directory, entry.size, entry.modified))
                        .map_err(io::Error::other)?;
                h.update((description.len() as u64).to_be_bytes());
                h.update(description);
                if !entry.directory {
                    let mut file = tree.open(i).await?;
                    hash_file(&mut file, entry.size, entry.modified, &mut h, &mut buf).await?;
                }
            }
            tree.verify().await?;
            let (size, items) = (tree.size(), tree.items());
            (Content::Folder(tree), Uuid::new_v4(), size, Some(items))
        } else {
            if !meta.is_file() {
                return Err(Error::File);
            }
            let mut source = Source::open(path.into(), false).await?;
            hash_file(&mut source.file, meta.len(), modified, &mut h, &mut buf).await?;
            let uid = source.uid;
            (Content::File(source), uid, meta.len(), None)
        };
        Ok(Self {
            content,
            uid,
            snapshot: FileSnapshot {
                path: path.into(),
                size,
                items,
                modified,
                digest: h.finalize().into(),
            },
        })
    }
    pub fn snapshot(&self) -> &FileSnapshot {
        &self.snapshot
    }
    pub fn folder(&self) -> Option<&Folder> {
        if let Content::Folder(tree) = &self.content {
            Some(tree)
        } else {
            None
        }
    }
    pub fn uid(&self) -> String {
        self.uid.to_string()
    }

    pub async fn submit(self, handle: &Handle, peer: &Peer) -> Result<()> {
        if peer.changed || (peer.fingerprint.is_some() && !handle.files_enabled()) {
            return Err(Error::Offline);
        }
        match self.content {
            Content::Folder(tree) => handle.send_tree(peer, tree, self.uid).await,
            Content::File(source) => {
                let sender = handle.expecting(peer.fingerprint.clone());
                let action = if peer.fingerprint.is_some() {
                    Action::Offer(
                        peer.addr,
                        peer.user.clone(),
                        peer.host.clone(),
                        Box::new(source),
                    )
                } else {
                    // A queued Classic attachment must never fall back to IPMsg.
                    Action::NativeOffer(
                        peer.addr,
                        peer.nwt_uid.clone().ok_or(Error::Offline)?,
                        Box::new(source),
                        None,
                    )
                };
                sender.request(action).await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn checks_contents_even_when_size_and_mtime_match() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("目录");
        std::fs::create_dir(&root).unwrap();
        let p = root.join("甲.bin");
        std::fs::write(&p, b"abc").unwrap();
        let file = CheckedOffer::inspect(&p).await.unwrap().snapshot().clone();
        let folder = CheckedOffer::inspect(&root)
            .await
            .unwrap()
            .snapshot()
            .clone();
        assert_eq!(
            &folder,
            CheckedOffer::inspect(&root).await.unwrap().snapshot()
        );
        let mut handle = File::open(&p).await.unwrap();
        file.validate_file(&mut handle).await.unwrap();
        assert_eq!(handle.stream_position().await.unwrap(), 0);
        std::fs::write(&p, b"xyz").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(file.modified)
            .unwrap();
        assert!(file.validate_file(&mut handle).await.is_err());
        assert_ne!(
            file.digest,
            CheckedOffer::inspect(&p).await.unwrap().snapshot().digest
        );
        assert_ne!(
            folder.digest,
            CheckedOffer::inspect(&root)
                .await
                .unwrap()
                .snapshot()
                .digest
        );
        std::fs::create_dir(root.join("empty")).unwrap();
        assert_eq!(
            Some(2),
            CheckedOffer::inspect(&root).await.unwrap().snapshot().items
        );
        std::fs::remove_file(&p).unwrap();
        assert!(CheckedOffer::inspect(&p).await.is_err());
    }
}
