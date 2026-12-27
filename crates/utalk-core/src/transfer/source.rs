//! 打开并核对实际发送的文件。路径检查和打开文件之间可能发生替换。
use super::{FileAccess, Source};
use crate::{Addr, Direct, Error, Handle, Result};
use std::{path::PathBuf, time::UNIX_EPOCH};
use utalk_protocol::FileMeta;
use uuid::Uuid;

impl Handle {
    pub async fn offer(
        &self,
        to: Addr,
        user: String,
        host: String,
        path: PathBuf,
        image: bool,
    ) -> Result<String> {
        let source = Source::open(path, image).await?;
        let uid = source.uid;
        self.direct(
            to,
            Direct::Offer {
                user,
                host,
                source: Box::new(source),
            },
        )
        .await?;
        Ok(uid.to_string())
    }
}

impl Source {
    pub(crate) async fn open(path: PathBuf, image: bool) -> Result<Self> {
        Self::open_file(path, image, FileAccess::Local).await
    }

    /// 桌面端持有经授权的父目录。Windows 上仅允许共享读取，避免在传输期间被改写。
    pub(crate) async fn open_reviewed(path: PathBuf, image: bool) -> Result<Self> {
        Self::open_file(path, image, FileAccess::Reviewed).await
    }

    async fn open_file(path: PathBuf, image: bool, _access: FileAccess) -> Result<Self> {
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or(Error::File)?
            .to_owned();
        if !tokio::fs::symlink_metadata(&path).await?.is_file() {
            return Err(Error::File);
        }
        let mut options = tokio::fs::OpenOptions::new();
        options.read(true);
        // 最后的路径分量也按不跟随链接的方式打开，防止被换成符号链接。
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        options.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
        #[cfg(windows)]
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
        #[cfg(windows)]
        if matches!(_access, FileAccess::Reviewed) {
            options.share_mode(1); // FILE_SHARE_READ
        }
        let file = options.open(&path).await?;
        let stat = file.metadata().await?;
        #[cfg(windows)]
        if std::os::windows::fs::MetadataExt::file_attributes(&stat) & 0x400 != 0 {
            return Err(Error::File);
        }
        if !stat.is_file() || stat.len() == 0 {
            return Err(Error::File);
        }
        let meta = FileMeta {
            id: Uuid::new_v4().as_fields().0 & 0x7fff_ffff,
            name,
            size: stat.len(),
            image,
            modified: stat
                .modified()?
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
        };
        meta.validate()?;
        Ok(Source {
            uid: Uuid::new_v4(),
            file,
            meta,
            path,
        })
    }
}
