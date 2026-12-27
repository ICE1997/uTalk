//! A transfer owns a logical offset, independent of the shared OS cursor.
//! The descriptor is never looked up by path after the user chooses it.
//! Only a seek/read pair holds the lock. A slow receiver cannot block another
//! receiver while it waits for its network, bandwidth, pause or resume handshake.
use std::{
    io,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt},
    sync::{Mutex, MutexGuard},
};

struct Reader {
    file: File,
    // None after interrupted I/O or a validation pass whose final position
    // isn't known. The next consumer must seek explicitly.
    position: Option<u64>,
}

#[derive(Clone)]
pub(crate) struct Upload {
    inner: Arc<Mutex<Reader>>,
    // File modification times on the wire have only second precision.
    // Also check the original precision on a shared group file.
    revision: Option<(u64, SystemTime)>,
}

impl From<File> for Upload {
    fn from(file: File) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Reader {
                file,
                position: None,
            })),
            revision: None,
        }
    }
}

impl Upload {
    pub(super) fn pinned(file: File, size: u64, modified: SystemTime) -> Self {
        Self {
            revision: Some((size, modified)),
            ..Self::from(file)
        }
    }

    /// The lock ends before the network response. Durable offers still
    /// validate the whole original file at pull time, including retries.
    pub(super) async fn for_validation(&self) -> impl std::ops::DerefMut<Target = File> + '_ {
        let mut reader = self.inner.lock().await;
        reader.position = None;
        MutexGuard::map(reader, |r| &mut r.file)
    }

    pub(crate) async fn verify(&self, size: u64, modified: Option<u64>) -> io::Result<()> {
        if self.revision.is_none() && modified.is_none() {
            return Ok(());
        }
        let stat = self.inner.lock().await.file.metadata().await?;
        let timestamp = stat.modified()?;
        let changed = self.revision.is_some_and(|v| v != (stat.len(), timestamp));
        if stat.len() != size
            || changed
            || modified.is_some_and(|expected| {
                timestamp
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs()
                    != expected
            })
        {
            return Err(io::Error::other(super::SourceChange::Revision));
        }
        Ok(())
    }

    pub(crate) async fn read_at(&self, offset: u64, bytes: &mut [u8]) -> io::Result<()> {
        let mut reader = self.inner.lock().await;
        if reader.position.take() != Some(offset) {
            reader.file.seek(io::SeekFrom::Start(offset)).await?;
        }
        reader.file.read_exact(bytes).await?;
        reader.position = Some(offset + bytes.len() as u64);
        Ok(())
    }
}
