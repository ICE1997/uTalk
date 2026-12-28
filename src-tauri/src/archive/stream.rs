//! Desktop archives use sequential, individually DPAPI-protected blocks.
//! The protected manifest fixes the table order and block counts. A random
//! file ID and the expected ordinal bind every block to this snapshot.
use super::{protection, space};
use std::{
    fs::File,
    io::{self, Read, Seek, Write},
    path::Path,
};
use tempfile::NamedTempFile;
use utalk_storage::{ArchiveBlock, ArchiveManifest, Error, History, MAX_ARCHIVE, MAX_BLOCK};
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"uTalkB04";
const LEGACY_PURPOSE: &[u8] = b"uTalk/archive/v1";
const MAX_SEALED: usize = MAX_BLOCK + 64 * 1024;

fn invalid() -> io::Error {
    #[cfg(windows)]
    const ACCOUNT: &str = "Windows 账户";
    #[cfg(not(windows))]
    const ACCOUNT: &str = "macOS 账户";
    io::Error::other(format!("无法打开备份，请检查文件完整性及{ACCOUNT}"))
}

fn purpose(id: &[u8; 16], index: u64) -> Vec<u8> {
    [b"uTalk/archive/v4".as_slice(), id, &index.to_le_bytes()].concat()
}

fn write_block(output: &mut File, id: &[u8; 16], index: u64, data: &[u8]) -> io::Result<()> {
    let sealed = protection::crypt(data, &purpose(id, index), true)?;
    if sealed.len() > MAX_SEALED {
        return Err(invalid());
    }
    output.write_all(&(sealed.len() as u32).to_le_bytes())?;
    output.write_all(&sealed)
}

fn read_block(file: &mut File, id: &[u8; 16], index: u64) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut length = [0; 4];
    file.read_exact(&mut length).map_err(|_| invalid())?;
    let length = u32::from_le_bytes(length) as usize;
    if length == 0 || length > MAX_SEALED {
        return Err(invalid());
    }
    let mut sealed = vec![0; length];
    file.read_exact(&mut sealed).map_err(|_| invalid())?;
    protection::crypt(&sealed, &purpose(id, index), false).map_err(|_| invalid())
}

pub(super) async fn save(
    db: &History,
    path: &Path,
    mut progress: impl FnMut(u64, u64),
    available: impl FnOnce(&Path) -> io::Result<u64>,
) -> Result<(), Error> {
    use Error::ArchiveIo;
    // The native save panel has already confirmed replacing an existing file.
    // Never replace anything but a regular file, and only once the new archive
    // is complete, so a failed backup leaves the old one intact.
    match std::fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() => {
            return Err(ArchiveIo(io::Error::other(
                "无法覆盖该位置，请选择新文件名",
            )));
        }
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(ArchiveIo(e)),
    }
    let dir = path.parent().ok_or_else(|| ArchiveIo(invalid()))?;
    let mut file = NamedTempFile::new_in(dir).map_err(ArchiveIo)?;
    let id = *uuid::Uuid::new_v4().as_bytes();
    let mut total = 0;
    let mut done = 0;
    let mut index = 0;
    let free = available(dir).map_err(ArchiveIo)?;
    progress(0, 0);
    db.backup_blocks(|block| {
        let output = file.as_file_mut();
        match block {
            ArchiveBlock::Manifest(manifest) => {
                space::output(manifest, free).map_err(ArchiveIo)?;
                total = manifest.bytes();
                let data = Zeroizing::new(serde_json::to_vec(manifest)?);
                output.write_all(MAGIC).map_err(ArchiveIo)?;
                output.write_all(&id).map_err(ArchiveIo)?;
                write_block(output, &id, 0, &data).map_err(ArchiveIo)?;
            }
            ArchiveBlock::Rows { json, .. } => {
                index += 1;
                write_block(output, &id, index, json.as_bytes()).map_err(ArchiveIo)?;
                done += json.len() as u64;
                progress(done, total);
            }
        }
        Ok(())
    })
    .await?;
    file.as_file().sync_all().map_err(ArchiveIo)?;
    file.persist(path).map_err(|e| ArchiveIo(e.error))?;
    Ok(())
}

pub(super) enum Source {
    Legacy(Zeroizing<Vec<u8>>),
    Stream {
        file: File,
        id: [u8; 16],
        header: ArchiveManifest,
    },
}

impl Source {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::other("请选择备份文件"));
        }
        let mut magic = [0; 8];
        file.read_exact(&mut magic).map_err(|_| invalid())?;
        if &magic != MAGIC {
            // Old backups are a single DPAPI record. Never buffer an
            // unbounded file just because its magic does not match.
            file.rewind()?;
            let max = MAX_ARCHIVE + 1024 * 1024;
            if metadata.len() > max as u64 {
                return Err(invalid());
            }
            let mut data = Vec::new();
            file.take(max as u64 + 1).read_to_end(&mut data)?;
            if data.len() > max {
                return Err(invalid());
            }
            return protection::crypt(&data, LEGACY_PURPOSE, false)
                .map(Self::Legacy)
                .map_err(|_| invalid());
        }
        let mut id = [0; 16];
        file.read_exact(&mut id).map_err(|_| invalid())?;
        let data = read_block(&mut file, &id, 0)?;
        let header: ArchiveManifest = serde_json::from_slice(&data).map_err(|_| invalid())?;
        header.validate().map_err(|_| invalid())?;
        let remaining = metadata
            .len()
            .checked_sub(file.stream_position()?)
            .ok_or_else(invalid)?;
        if header.bytes() > remaining || (header.block_count() == 0 && remaining != 0) {
            return Err(invalid());
        }
        Ok(Self::Stream { file, id, header })
    }

    pub(super) fn bytes(&self) -> u64 {
        match self {
            Self::Legacy(data) => data.len() as u64,
            Self::Stream { header, .. } => header.bytes(),
        }
    }

    pub(super) async fn restore(
        self,
        db: &History,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<(), Error> {
        let total = self.bytes();
        progress(0, total);
        match self {
            Self::Legacy(data) => db.restore(&data).await,
            Self::Stream {
                mut file,
                id,
                header,
            } => {
                let mut done = 0;
                let mut index = 0;
                db.restore_blocks(&header, || {
                    index += 1;
                    let data = read_block(&mut file, &id, index).map_err(Error::ArchiveIo)?;
                    if index == header.block_count()
                        && file.read(&mut [0]).map_err(Error::ArchiveIo)? != 0
                    {
                        return Err(Error::ArchiveIo(invalid()));
                    }
                    done += data.len() as u64;
                    progress(done, total);
                    Ok(data)
                })
                .await
            }
        }
    }
}
