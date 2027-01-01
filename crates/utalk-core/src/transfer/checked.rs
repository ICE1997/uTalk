//! Local commitments for deferred direct transfers. No protocol fields change.
use super::{GroupPlan, Source};
use crate::{ClassicRoute, Direct, Error, Folder, Handle, Peer, Result, Route};
use sha2::{Digest, Sha256};
use std::io;
use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use uuid::Uuid;

pub use utalk_domain::FileSnapshot;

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

// Classic may wait minutes before accepting an offer, or request another
// download on the same ticket. Verify the handle we are going to send.
pub(super) async fn validate_file(snapshot: &FileSnapshot, file: &mut File) -> io::Result<()> {
    file.rewind().await?;
    let mut h = Sha256::new();
    hash_file(
        file,
        snapshot.size,
        snapshot.modified,
        &mut h,
        &mut vec![0; 256 * 1024],
    )
    .await
    .map_err(|_| io::Error::other(super::SourceChange::File))?;
    if <[u8; 32]>::from(h.finalize()) != snapshot.digest {
        return Err(io::Error::other(super::SourceChange::File));
    }
    Ok(())
}

impl CheckedOffer {
    // Only used to issue a durable group invitation. Both native upload
    // workers recheck the full digest on acceptance, including card replays.
    pub(super) async fn for_invitation(plan: &GroupPlan) -> Result<Self> {
        let s = &plan.snapshot;
        let meta = tokio::fs::symlink_metadata(&s.path).await?;
        #[cfg(windows)]
        if std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0 {
            return Err(Error::File);
        }
        if !meta.is_dir() && meta.modified()? != s.modified {
            return Err(Error::File);
        }
        let content = match &plan.tree {
            Some(t)
                if meta.is_dir()
                    && t.selection().root == s.path
                    && t.selection().meta.size == s.size
                    && Some(t.selection().entries.len()) == s.items =>
            {
                Content::Folder(Folder(t.clone()))
            }
            None if meta.is_file() && meta.len() == s.size && s.items.is_none() => {
                let file = Source::open(s.path.clone(), false).await?;
                if file.meta.size != s.size || file.file.metadata().await?.modified()? != s.modified
                {
                    return Err(Error::File);
                }
                Content::File(file)
            }
            _ => return Err(Error::File),
        };
        Ok(Self {
            uid: Uuid::new_v4(),
            content,
            snapshot: s.clone(),
        })
    }

    pub async fn inspect(path: &Path) -> Result<Self> {
        let meta = tokio::fs::symlink_metadata(path).await?;
        #[cfg(windows)]
        if std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0 {
            return Err(Error::File);
        }
        // Only file times describe a folder; see `Entry`.
        let modified = if meta.is_dir() {
            UNIX_EPOCH
        } else {
            meta.modified()?
        };
        let mut h = Sha256::new();
        let mut buf = vec![0; 256 * 1024];
        let (content, uid, size, items) = if meta.is_dir() {
            let tree = Folder::inspect(path.into()).await?;
            for (i, entry) in tree.entries.iter().enumerate() {
                // Length-prefix the manifest so a filename cannot change field boundaries.
                let time = if entry.directory {
                    UNIX_EPOCH
                } else {
                    entry.modified
                };
                let description =
                    serde_json::to_vec(&(&entry.path, entry.directory, entry.size, time))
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
    /// The image encoder accepts paths. Return only the exact bytes covered by
    /// the saved snapshot, so a later reopen of the original path is unnecessary.
    pub async fn read_image(snapshot: &FileSnapshot, limit: usize) -> Result<Vec<u8>> {
        if snapshot.items.is_some() || snapshot.size == 0 || snapshot.size > limit as u64 {
            return Err(Error::File);
        }
        let mut source = Source::open_reviewed(snapshot.path.clone(), true).await?;
        if source.meta.size != snapshot.size {
            return Err(Error::File);
        }
        let mut bytes = vec![0; snapshot.size as usize];
        source.file.read_exact(&mut bytes).await?;
        let stat = source.file.metadata().await?;
        if stat.len() != snapshot.size
            || stat.modified()? != snapshot.modified
            || <[u8; 32]>::from(Sha256::digest(&bytes)) != snapshot.digest
        {
            return Err(Error::File);
        }
        Ok(bytes)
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
        let route = Route::of(peer);
        if peer.changed || (matches!(route, Route::Secure { .. }) && !handle.files_enabled()) {
            return Err(Error::Offline);
        }
        match self.content {
            Content::Folder(tree) => handle.send_tree(peer, tree, self.uid).await,
            Content::File(source) => {
                let sender = handle.expecting(peer.fingerprint.clone());
                let action = match route {
                    Route::Secure { .. } => Direct::Offer {
                        user: peer.user.clone(),
                        host: peer.host.clone(),
                        source: Box::new(source),
                    },
                    // A queued Classic attachment must never fall back to IPMsg.
                    Route::Classic(ClassicRoute {
                        uid: Some(device), ..
                    }) => Direct::NativeOffer {
                        device,
                        source: Box::new(source),
                        digest: None,
                    },
                    Route::Classic(_) | Route::IpMsg => return Err(Error::Offline),
                };
                sender.direct(peer.addr, action).await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn finder_touching_folders_is_not_a_change() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("send");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/a.txt"), "x").unwrap();
        let offer = CheckedOffer::inspect(&root).await.unwrap();
        let tree = offer.folder().unwrap().clone();
        let plan = offer.snapshot().clone();
        // Finder drops its metadata in browsed folders, which moves their times.
        std::fs::write(root.join(".DS_Store"), "meta").unwrap();
        std::fs::write(root.join("sub/.DS_Store"), "meta").unwrap();
        let day = UNIX_EPOCH + std::time::Duration::from_secs(86_400);
        #[cfg(unix)]
        for dir in [root.clone(), root.join("sub")] {
            File::open(&dir)
                .await
                .unwrap()
                .into_std()
                .await
                .set_modified(day)
                .unwrap();
        }
        tree.verify().await.unwrap();
        let again = CheckedOffer::inspect(&root).await.unwrap();
        assert_eq!(again.snapshot(), &plan);
        assert_eq!(again.folder(), Some(&tree));
        assert!(
            CheckedOffer::for_invitation(&offer.into_plan())
                .await
                .is_ok()
        );
        // A file's own time still counts.
        std::fs::File::options()
            .write(true)
            .open(root.join("sub/a.txt"))
            .unwrap()
            .set_modified(day)
            .unwrap();
        assert!(tree.verify().await.is_err());
        assert_ne!(
            CheckedOffer::inspect(&root).await.unwrap().snapshot(),
            &plan
        );
    }

    #[tokio::test]
    async fn queued_image_verifies_bytes_even_when_size_and_timestamp_are_unchanged() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("photo.jpg");
        let original = b"original";
        std::fs::write(&path, original).unwrap();
        let snapshot = CheckedOffer::inspect(&path).await.unwrap().snapshot;
        assert_eq!(
            CheckedOffer::read_image(&snapshot, 8).await.unwrap(),
            original
        );
        assert!(CheckedOffer::read_image(&snapshot, 7).await.is_err());
        std::fs::write(&path, b"replaced").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(snapshot.modified)
            .unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            snapshot.modified
        );
        assert!(CheckedOffer::read_image(&snapshot, 8).await.is_err());
    }

    #[tokio::test]
    async fn group_batch_uses_independent_streams_and_rechecks_on_pull() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("plan.bin");
        std::fs::write(&path, b"abcdef").unwrap();
        let batch = CheckedOffer::inspect(&path).await.unwrap().into_plan();
        let Content::File(mut a) = CheckedOffer::for_invitation(&batch).await.unwrap().content
        else {
            panic!()
        };
        let Content::File(mut b) = CheckedOffer::for_invitation(&batch).await.unwrap().content
        else {
            panic!()
        };
        assert_eq!(a.file.read_u8().await.unwrap(), b'a');
        assert_eq!(b.file.read_u8().await.unwrap(), b'a');
        std::fs::write(&path, b"ABCDEF").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(batch.snapshot.modified)
            .unwrap();
        let error = validate_file(&batch.snapshot, &mut b.file)
            .await
            .unwrap_err();
        assert_eq!(
            crate::transfer::failure::classify(&error),
            utalk_domain::TransferFailure::SourceChanged
        );
        std::fs::write(&path, b"short").unwrap();
        assert!(CheckedOffer::for_invitation(&batch).await.is_err());
    }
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
        validate_file(&file, &mut handle).await.unwrap();
        assert_eq!(handle.stream_position().await.unwrap(), 0);
        std::fs::write(&p, b"xyz").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(file.modified)
            .unwrap();
        assert!(validate_file(&file, &mut handle).await.is_err());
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
