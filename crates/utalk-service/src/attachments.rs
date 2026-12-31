//! Local attachment validation and delivery. Picker tokens and MCP grants
//! are resolved by their owners before passing a path into this module.
use crate::{
    Error, Result,
    compose::RoomTarget,
    outgoing::{Audience, Content, Share},
};
mod dispatch;
pub use dispatch::{Broadcast, Destination, Dispatch, ForwardPlan, ForwardReport, Report};
use std::{
    net::SocketAddrV4,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use utalk_core::{CheckedOffer, Folder, Handle, Peer, Stage};
use utalk_storage::{History, journal::ECHO_KEY};
use uuid::Uuid;

pub const IMAGE_LIMIT: usize = 16 * 1024 * 1024;

/// Staged files are retained only once an image is offered. Until then, the
/// durable queue owns its PNG bytes and cancellation needs no filesystem I/O.
pub async fn stage_png(dir: &Path, bytes: &[u8]) -> Result<PathBuf> {
    stage_image(dir, bytes, "png").await
}

pub(crate) async fn stage_picture(dir: &Path, original: &Path, bytes: &[u8]) -> Result<PathBuf> {
    let extension = original
        .extension()
        .and_then(|ext| ext.to_str())
        .ok_or(Error::FileChanged)?;
    if !supported_image_extension(extension.as_ref()) || bytes.len() > IMAGE_LIMIT {
        return Err(Error::FileChanged);
    }
    stage_image(dir, bytes, extension).await
}

async fn stage_image(dir: &Path, bytes: &[u8], extension: &str) -> Result<PathBuf> {
    use tokio::io::AsyncWriteExt;
    tokio::fs::create_dir_all(dir).await?;
    let path = dir.join(format!("图片-{}.{extension}", Uuid::new_v4().simple()));
    let mut file = tokio::fs::File::create_new(&path).await?;
    let write = async {
        file.write_all(bytes).await?;
        file.flush().await
    }
    .await;
    drop(file);
    if let Err(e) = write {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(e.into());
    }
    Ok(path)
}

/// A bridge file must use the reviewed engine path and its own progress ID.
pub enum Route<'a> {
    Direct(&'a Peer),
    Reviewed {
        peer: &'a Peer,
        uid: Uuid,
        text: &'a str,
    },
    Room(&'a RoomTarget),
}
impl<'a> Route<'a> {
    pub fn local(peer: &'a Peer, room: Option<&'a RoomTarget>) -> Self {
        room.map_or(Self::Direct(peer), Self::Room)
    }

    pub async fn send(self, handle: &Handle, path: PathBuf, image: bool) -> Result<()> {
        match self {
            Self::Direct(peer) => {
                handle.offer_for(peer, path, image).await?;
            }
            Self::Reviewed { peer, uid, text } => {
                let caption =
                    (image && peer.native_chat && !text.is_empty()).then(|| text.to_owned());
                handle
                    .offer_reviewed(peer, path, image, uid, caption)
                    .await?;
            }
            Self::Room(room) => {
                Audience::All
                    .publish(handle, room.clone().post(), Content::File { path, image })
                    .await?;
            }
        }
        Ok(())
    }
}

/// Metadata from a native selection. Never deserialize local paths from IPC.
#[derive(Clone, Copy)]
pub struct Selection<'a> {
    pub path: &'a Path,
    pub folder: Option<&'a Folder>,
    pub size: u64,
    pub modified: SystemTime,
}

impl Selection<'_> {
    pub async fn check(&self) -> Result<()> {
        let meta = tokio::fs::symlink_metadata(self.path).await?;
        if self.folder.is_some() {
            if !meta.is_dir() {
                return Err(Error::Invalid("文件夹已移动或变化，请重新选择"));
            }
        } else if !meta.is_file()
            || meta.len() != self.size
            || meta.modified().ok() != Some(self.modified)
        {
            return Err(Error::Invalid("文件已移动或变化，请重新选择"));
        }
        Ok(())
    }

    pub async fn send_group(
        &self,
        handle: &Handle,
        room: &RoomTarget,
        share: Share<'_>,
    ) -> Result<()> {
        self.check().await?;
        let checked = CheckedOffer::inspect(self.path).await?;
        if checked.folder() != self.folder {
            return Err(Error::Invalid("所选附件已变化，请重新选择"));
        }
        self.check().await?;
        share.submit(handle, room.clone().post(), checked).await
    }

    pub async fn send(
        &self,
        handle: &Handle,
        peer: &Peer,
        room: Option<&RoomTarget>,
        picture: bool,
    ) -> Result<()> {
        let Some(room) = room else {
            self.send_direct(handle, peer, picture).await?;
            return Ok(());
        };
        if let Some(tree) = self.content(picture).await? {
            handle
                .post_folder(room.clone().post(), tree.clone())
                .await?;
            return Ok(());
        }
        Route::Room(room)
            .send(handle, self.path.to_owned(), picture)
            .await
    }

    async fn content(&self, picture: bool) -> Result<Option<&Folder>> {
        if self.folder.is_some() && picture {
            return Err(Error::Invalid("文件夹不能作为图片发送"));
        }
        if self.folder.is_none() {
            self.check().await?;
        }
        Ok(self.folder)
    }

    async fn send_direct(&self, handle: &Handle, peer: &Peer, picture: bool) -> Result<String> {
        Ok(match self.content(picture).await? {
            Some(tree) => handle.offer_folder_for(peer, tree.clone()).await?,
            None => {
                handle
                    .offer_for(peer, self.path.to_owned(), picture)
                    .await?
            }
        })
    }
}

async fn online_turn(
    handoffs: &crate::Handoffs,
    db: &History,
    peer: &Peer,
) -> Result<tokio::sync::OwnedMutexGuard<()>> {
    let key = utalk_storage::journal::peer_key(peer)?;
    crate::outbox::immediate_turn(handoffs, db, &key).await
}

pub fn previewable(name: &str, clipboard: bool, size: u64) -> bool {
    size <= IMAGE_LIMIT as u64
        && (clipboard
            || Path::new(name)
                .extension()
                .is_some_and(supported_image_extension))
}

/// A PNG header within the preview bounds.
pub fn valid_png(data: &[u8]) -> bool {
    if data.len() < 33
        || data.len() > IMAGE_LIMIT
        || !data.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
    {
        return false;
    }
    let w = u32::from_be_bytes(data[16..20].try_into().unwrap());
    let h = u32::from_be_bytes(data[20..24].try_into().unwrap());
    w > 0 && h > 0 && w <= 16384 && h <= 16384 && w * h <= 32_000_000
}

/// The MIME subtype of a supported, bounded image.
pub fn preview_type(data: &[u8]) -> Option<&'static str> {
    use imagesize::ImageType;
    if data.len() > IMAGE_LIMIT {
        return None;
    }
    let kind = imagesize::image_type(data).ok()?;
    let size = imagesize::blob_size(data).ok()?;
    if size.width == 0
        || size.height == 0
        || size.width > 16384
        || size.height > 16384
        || size.width * size.height > 32_000_000
    {
        return None;
    }
    match kind {
        ImageType::Png if valid_png(data) => Some("png"),
        ImageType::Jpeg => Some("jpeg"),
        ImageType::Webp => Some("webp"),
        _ => None,
    }
}
fn supported_image_extension(ext: &std::ffi::OsStr) -> bool {
    ["png", "jpg", "jpeg", "webp"]
        .iter()
        .any(|suffix| ext.eq_ignore_ascii_case(suffix))
}

async fn completed(db: &History, uid: &str, image: bool) -> Result<(PathBuf, std::fs::Metadata)> {
    let item = db.transfer(uid).await?;
    if item.folder
        || item.stage != Stage::Completed
        || (image && !previewable(&item.file.name, item.file.image, item.file.size))
    {
        return Err(Error::Invalid("文件不可用"));
    }
    let path = item.path.ok_or(Error::Invalid("没有保存路径"))?;
    let meta = tokio::fs::symlink_metadata(&path).await?;
    if !meta.is_file() || meta.len() != item.file.size {
        return Err(Error::Invalid("文件已移动或内容已变化"));
    }
    Ok((path, meta))
}

/// A folder this device received or sent in full, read again for a send,
/// which checks it once more before offering it.
async fn saved_folder(db: &History, uid: &str) -> Result<Folder> {
    Ok(Folder::inspect(completed_folder(db, uid).await?).await?)
}

/// A folder this device received or sent in full, still a folder on disk.
async fn completed_folder(db: &History, uid: &str) -> Result<PathBuf> {
    let item = db.transfer(uid).await?;
    if !item.folder || item.stage != Stage::Completed {
        return Err(Error::Invalid("文件夹不可用"));
    }
    let path = item.path.ok_or(Error::Invalid("没有保存路径"))?;
    if !tokio::fs::symlink_metadata(&path).await?.is_dir() {
        return Err(Error::Invalid("文件夹已移动或删除"));
    }
    Ok(path)
}

pub async fn saved(db: &History, uid: &str, image: bool) -> Result<PathBuf> {
    completed(db, uid, image).await.map(|(path, _)| path)
}

fn modified(meta: &std::fs::Metadata) -> Result<u64> {
    Ok(meta
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs())
}

pub async fn forward(
    handoffs: &crate::Handoffs,
    db: &History,
    handle: &Handle,
    key: &str,
    id: i64,
    peer: &Peer,
    room: Option<&RoomTarget>,
) -> Result<()> {
    let _turn = if room.is_none() {
        Some(online_turn(handoffs, db, peer).await?)
    } else {
        None
    };
    let message = db.get_message(key, id).await?;
    if message.recalled {
        return Err(Error::Recalled);
    }
    let item = message.transfer.ok_or(Error::Invalid("没有可转发的文件"))?;
    if item.folder {
        let tree = saved_folder(db, &item.uid).await?;
        match room {
            Some(room) => handle.post_folder(room.clone().post(), tree).await?,
            None => _ = handle.offer_folder_for(peer, tree).await?,
        }
        return Ok(());
    }
    let (path, meta) = completed(db, &item.uid, false).await?;
    if item.outgoing && modified(&meta)? != item.file.modified {
        return Err(Error::FileChanged);
    }
    if let Some(room) = room
        && !item.file.image
        && room.id.starts_with("nwt:")
    {
        let checked = CheckedOffer::inspect(&path).await?;
        if checked.folder().is_some() {
            return Err(Error::FileChanged);
        }
        return Share::Card
            .submit(handle, room.clone().post(), checked)
            .await;
    }
    Route::local(peer, room)
        .send(handle, path, item.file.image)
        .await
}

/// 重新接收 a failed incoming 内网通 image on its original card. The engine
/// resolves the sender's current route; `dir` is the download directory.
pub async fn receive_again(db: &History, handle: &Handle, uid: &str, dir: PathBuf) -> Result<()> {
    let item = db.transfer(uid).await?;
    let recalled = db
        .direct_download(uid)
        .await?
        .map(|(_, _, recalled)| recalled);
    if recalled != Some(false)
        || item.native_image.is_none()
        || item.outgoing
        || item.folder
        || !item.file.image
        || item.group_share.is_some()
        || !matches!(item.stage, Stage::Failed | Stage::Cancelled)
    {
        return Err(Error::Invalid("该图片无法重新接收"));
    }
    Ok(handle.retry_native_image(item, dir).await?)
}

pub async fn retry(
    handoffs: &crate::Handoffs,
    db: &History,
    handle: &Handle,
    key: &str,
    uid: &str,
    echo: Option<SocketAddrV4>,
) -> Result<()> {
    // Both single and batch retries arrive here. Echo uses its stable local
    // conversation key, not the temporary network identity of this session.
    let _turn = crate::outbox::immediate_turn(handoffs, db, key).await?;
    let item = db.transfer(uid).await?;
    let (original, mut peer) = db.transfer_peer(uid).await?;
    if key.starts_with("nwt:") && item.addr != peer.addr {
        return Err(Error::Invalid("文件来自旧地址，请核对收件人后重新选择文件"));
    }
    if key.starts_with("room:")
        || item.outbox_managed
        || item.folder
        || !item.outgoing
        || !matches!(
            item.stage,
            Stage::Failed | Stage::Cancelled | Stage::Expired | Stage::Rejected
        )
        || key != original
    {
        return Err(Error::Invalid("该文件无法重发"));
    }
    peer.addr = match (echo, key == ECHO_KEY) {
        (Some(addr), true) => addr,
        (None, false) => peer.addr,
        _ => return Err(Error::Invalid("原联系人不在线")),
    };
    let path = item.path.ok_or(Error::Invalid("没有原文件路径"))?;
    let meta = tokio::fs::symlink_metadata(&path).await?;
    if !meta.is_file() || meta.len() != item.file.size || modified(&meta)? != item.file.modified {
        return Err(Error::Invalid("原文件已变化，请重新选择并发送"));
    }
    Route::Direct(&peer)
        .send(handle, path, item.file.image)
        .await
}
