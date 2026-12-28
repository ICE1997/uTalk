//! 在提交命令前准备群文件。引擎只分配成员各自的传输标识和路由。
#[cfg(test)]
mod tests;
use super::{Source, Upload};
use crate::{Error, Result, classic::streams as tcp};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};
use utalk_protocol::FileMeta;
use uuid::Uuid;

#[derive(Clone)]
pub(crate) struct GroupFile(Arc<Prepared>);

struct Prepared {
    path: PathBuf,
    meta: FileMeta,
    file: Upload,
    digest: Option<[u8; 16]>,
}

impl GroupFile {
    pub(crate) fn path(&self) -> &Path {
        &self.0.path
    }

    pub(crate) fn image(&self) -> bool {
        self.0.meta.image
    }

    pub(super) fn image_digest(&self) -> Result<[u8; 16]> {
        self.0.digest.ok_or(Error::File)
    }

    pub(crate) fn for_member(&self) -> Source<Upload> {
        let mut meta = self.0.meta.clone();
        meta.id = Uuid::new_v4().as_fields().0 & 0x7fff_ffff;
        Source {
            uid: Uuid::new_v4(),
            file: self.0.file.clone(),
            meta,
            path: self.0.path.clone(),
        }
    }
}

/// 仅已完成路径校验的来源可以使用 Reviewed。Windows 上还要在打开后禁止其他写入。
#[derive(Clone, Copy)]
pub(crate) enum FileAccess {
    Local,
    Reviewed,
}

#[derive(Clone, Copy)]
enum GroupProtocol {
    Classic,
    Utalk,
}

/// 图片缓存只在本次提交中复用。重试或更换授权都必须重新验证文件。
pub(crate) struct GroupFiles {
    protocol: GroupProtocol,
    access: FileAccess,
    images: HashMap<PathBuf, GroupFile>,
}

impl GroupFiles {
    pub(crate) fn classic(access: FileAccess) -> Self {
        Self::new(GroupProtocol::Classic, access)
    }

    pub(crate) fn utalk(access: FileAccess) -> Self {
        Self::new(GroupProtocol::Utalk, access)
    }

    fn new(protocol: GroupProtocol, access: FileAccess) -> Self {
        Self {
            protocol,
            access,
            images: HashMap::new(),
        }
    }

    pub(crate) async fn prepare_image(&mut self, path: PathBuf) -> Result<GroupFile> {
        if let Some(held) = self.images.get(&path) {
            return Ok(held.clone());
        }
        let source = self.open(path, true).await?;
        let image = self.prepare(source).await?;
        self.images.insert(image.0.path.clone(), image.clone());
        Ok(image)
    }

    pub(crate) async fn prepare_file(&self, path: PathBuf) -> Result<GroupFile> {
        let source = self.open(path, false).await?;
        self.prepare(source).await
    }

    async fn open(&self, path: PathBuf, image: bool) -> Result<Source> {
        match self.access {
            FileAccess::Local => Source::open(path, image).await,
            FileAccess::Reviewed => Source::open_reviewed(path, image).await,
        }
    }

    async fn prepare(&self, mut source: Source) -> Result<GroupFile> {
        let modified = source.file.metadata().await?.modified()?;
        let size = source.meta.size;
        let (file, digest) = if matches!(self.protocol, GroupProtocol::Classic) && source.meta.image
        {
            // 经典版先发图片摘要，随后才按成员拉取。快照确保所有人拿到与摘要一致的内容。
            let (snapshot, digest) = tcp::snapshot_image(&mut source.file, size).await?;
            let current = source.file.metadata().await?;
            if current.len() != size || current.modified()? != modified {
                return Err(Error::File);
            }
            (Upload::from(snapshot), Some(digest))
        } else {
            (Upload::pinned(source.file, size, modified), None)
        };
        Ok(GroupFile(Arc::new(Prepared {
            path: source.path,
            meta: source.meta,
            file,
            digest,
        })))
    }
}
