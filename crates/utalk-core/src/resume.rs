//! A checkpoint only becomes visible after an interrupted network read. Its
//! contents are never appended to in place, or published as the finished file.
use crate::{
    secure::{Channel, Link},
    transfer::Counter,
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    fs::{self, File},
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    time::timeout,
};

const OVERLAP: u64 = 4096;
const VERIFY: Duration = Duration::from_secs(300);
/// A checkpoint nobody resumed within a week is removed by the next download
/// into the same folder. It is hidden and may be gigabytes.
const STALE: Duration = Duration::from_secs(7 * 24 * 3600);
const PREFIX: &str = ".utalk-";
const SUFFIX: &str = ".part";

pub(crate) fn checkpoint_name(name: &str) -> Option<(&str, &str)> {
    let (id, digest) = name
        .strip_prefix(PREFIX)?
        .strip_suffix(SUFFIX)?
        .split_once('-')?;
    (id.len() == 32
        && digest.len() == 64
        && id
            .bytes()
            .chain(digest.bytes())
            .all(|b| b.is_ascii_hexdigit()))
    .then_some((id, digest))
}

fn mismatch() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "续传内容不一致，已放弃断点，请重新发送",
    )
}

#[derive(Clone)]
pub(crate) enum Source {
    Secure(String),
    Classic(String),
}

pub(crate) struct Cache {
    dir: PathBuf,
    // Only names and hashes are read from disk. Paths to open are reconstructed
    // in the user-selected parent, never taken from a sidecar or remote path.
    candidates: HashMap<String, String>,
    parts: Vec<Part>,
    count: Counter,
}

impl Cache {
    pub async fn new(dir: &Path, count: Counter) -> Self {
        let mut candidates = HashMap::new();
        if count.source.is_some()
            && let Ok(mut files) = fs::read_dir(dir).await
        {
            while let Ok(Some(entry)) = files.next_entry().await {
                let name = entry.file_name();
                if let Some((id, digest)) = name.to_str().and_then(checkpoint_name) {
                    if let Ok(meta) = entry.metadata().await
                        && regular(&meta)
                        && meta
                            .modified()
                            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > STALE))
                    {
                        let _ = fs::remove_file(entry.path()).await;
                        continue;
                    }
                    candidates.insert(id.to_owned(), digest.to_owned());
                    if candidates.len() >= crate::folders::LIMIT {
                        break;
                    }
                }
            }
        }
        Self {
            dir: dir.into(),
            candidates,
            parts: Vec::new(),
            count,
        }
    }

    pub async fn prepare(
        &mut self,
        path: &Path,
        file: &mut File,
        relative: &str,
        size: u64,
        modified: u64,
    ) -> io::Result<usize> {
        let secure = matches!(self.count.source, Some(Source::Secure(_)));
        let minimum = if secure { 0 } else { OVERLAP };
        let mut part = Part {
            path: path.into(),
            previous: None,
            id: None,
            hash: Sha256::new(),
            len: 0,
            overlap: vec![],
            minimum,
        };
        if let Some(source) = &self.count.source
            && modified != 0
            && size > minimum
        {
            let (kind, sender) = match source {
                Source::Secure(key) => ("secure", key),
                Source::Classic(key) => ("classic", key),
            };
            let key = format!("{kind}\0{sender}\0{relative}\0{size}\0{modified}");
            let id = hex::encode(&Sha256::digest(key.as_bytes())[..16]);
            if let Some(digest) = self.candidates.remove(&id) {
                let old = self.dir.join(format!("{PREFIX}{id}-{digest}{SUFFIX}"));
                // A full entry can be skipped only after proving its contents
                // over the authenticated folder channel.
                let max = if relative.is_empty() { size - 1 } else { size };
                match restore(&old, file, minimum, max, &digest).await {
                    Ok((hash, offset, overlap)) => {
                        part.hash = hash;
                        part.len = offset;
                        part.overlap = overlap;
                        part.previous = Some((old, offset + minimum));
                    }
                    Err(e) => {
                        // Contents that do not match their name never will.
                        if e.kind() == io::ErrorKind::InvalidData {
                            let _ = fs::remove_file(&old).await;
                        }
                        file.set_len(0).await?;
                        file.rewind().await?;
                    }
                }
            }
            part.id = Some(id);
        }
        self.parts.push(part);
        Ok(self.parts.len() - 1)
    }

    pub fn part(&mut self, index: usize) -> &mut Part {
        &mut self.parts[index]
    }

    // The temporary tree still owns every path. Hard links preserve only the
    // validated payloads without a second full disk copy on interruption.
    pub async fn finish<T>(self, result: io::Result<T>) -> io::Result<T> {
        let interrupted = result
            .as_ref()
            .is_err_and(|e| crate::net_errors::is_disconnect(e) || local_pause(e));
        for p in self.parts {
            if interrupted {
                // A second disconnect may occur before the overlap arrives.
                // Keep the old checkpoint until a longer one is safely linked.
                let previous = p.previous.as_ref().map_or(0, |(_, len)| *len);
                if p.len > previous.max(p.minimum)
                    && p.overlap.is_empty()
                    && let Some(id) = &p.id
                    && let Ok(meta) = fs::symlink_metadata(&p.path).await
                    && regular(&meta)
                    && meta.len() == p.len
                    && fs::hard_link(
                        &p.path,
                        self.dir.join(format!(
                            "{PREFIX}{id}-{}{SUFFIX}",
                            hex::encode(p.hash.finalize())
                        )),
                    )
                    .await
                    .is_ok()
                {
                    self.count.saved(p.len);
                } else {
                    self.count.saved(previous);
                    continue;
                }
            }
            if let Some((old, _)) = p.previous {
                let _ = fs::remove_file(old).await;
            }
        }
        result
    }
}

/// The disk failed, not the data: keep what was saved for 继续 after the
/// user frees space or fixes the folder.
fn local_pause(e: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(
        e.kind(),
        StorageFull | QuotaExceeded | FileTooLarge | ReadOnlyFilesystem | PermissionDenied
    )
}

fn regular(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    meta.is_file()
}

async fn restore(
    old: &Path,
    file: &mut File,
    tail: u64,
    max: u64,
    digest: &str,
) -> io::Result<(Sha256, u64, Vec<u8>)> {
    let meta = fs::symlink_metadata(old).await?;
    if !regular(&meta) || meta.len() <= tail || meta.len() > max {
        return Err(mismatch());
    }
    let mut source = File::open(old).await?;
    let offset = meta.len() - tail;
    let mut left = offset;
    let mut buf = vec![0; 128 * 1024];
    let mut hash = Sha256::new();
    while left > 0 {
        let n = left.min(buf.len() as u64) as usize;
        source.read_exact(&mut buf[..n]).await?;
        hash.update(&buf[..n]);
        file.write_all(&buf[..n]).await?;
        left -= n as u64;
    }
    let mut overlap = vec![0; tail as usize];
    source.read_exact(&mut overlap).await?;
    let actual = hash.clone().chain_update(&overlap).finalize();
    if hex::encode(actual) != digest {
        return Err(mismatch());
    }
    Ok((hash, offset, overlap))
}

pub(crate) struct Part {
    path: PathBuf,
    previous: Option<(PathBuf, u64)>,
    id: Option<String>,
    hash: Sha256,
    len: u64,
    overlap: Vec<u8>,
    minimum: u64,
}
impl Part {
    pub fn offset(&self) -> u64 {
        self.len
    }
    pub async fn verify(&self, ch: &mut Channel) -> io::Result<()> {
        if self.len > 0
            && timeout(VERIFY, ch.read(32)).await??.as_slice()
                != self.hash.clone().finalize().as_slice()
        {
            return Err(mismatch());
        }
        Ok(())
    }
    pub async fn write(&mut self, file: &mut File, data: &[u8]) -> io::Result<()> {
        // Classic has no prefix digest. Re-request and compare a 4 KiB
        // overlap, including when the peer splits it over multiple frames.
        if !self.overlap.is_empty() {
            let n = data.len().min(self.overlap.len());
            if data[..n] != self.overlap[..n] {
                return Err(mismatch());
            }
            self.overlap.drain(..n);
        }
        file.write_all(data).await?;
        if self.id.is_some() {
            self.hash.update(data)
        }
        self.len += data.len() as u64;
        Ok(())
    }
}

// Both sides negotiated resume/1. The sender proves the exact prefix before
// the receiver accepts the first byte of the suffix.
pub(crate) async fn prove_prefix(
    file: &crate::transfer::Upload,
    link: &mut Link,
    offset: u64,
) -> io::Result<()> {
    if offset > 0
        && let Link::Secure(ch) = link
    {
        let mut at = 0;
        let mut hash = Sha256::new();
        let mut buf = vec![0; 128 * 1024];
        while at < offset {
            let n = (offset - at).min(buf.len() as u64) as usize;
            file.read_at(at, &mut buf[..n]).await?;
            hash.update(&buf[..n]);
            at += n as u64;
        }
        timeout(VERIFY, ch.send(&hash.finalize())).await??;
    }
    Ok(())
}
