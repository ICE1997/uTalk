//! Local attachment validation and delivery. Picker tokens and MCP grants
//! are resolved by their owners before passing a path into this module.
use crate::{
    Error, Result,
    compose::RoomTarget,
    outgoing::{Audience, Content, Share},
    routing::DirectText,
};
use serde::Serialize;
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

#[derive(Serialize, Default)]
pub struct Report {
    /// One local text ID or transfer UID per successful handoff, in selection order.
    pub submitted: Vec<String>,
    pub failures: Vec<String>,
}

impl Report {
    fn record(&mut self, result: Result<String>) {
        match result {
            Ok(uid) => self.submitted.push(uid),
            Err(e) => self.failures.push(e.to_string()),
        }
    }
}

pub struct Broadcast {
    peers: Vec<Peer>,
    text: String,
}
impl Broadcast {
    /// Validate the entire list before consuming the desktop selection.
    pub fn new(peers: Vec<Peer>, text: String, has_files: bool) -> Result<Self> {
        if has_files
            && peers
                .iter()
                .any(|p| p.discovery_only && p.native_file_port.is_none())
        {
            return Err(Error::Invalid(
                "所选联系人中有人未提供文件传输，请移除文件或仅选择可传文件的联系人",
            ));
        }
        if peers.is_empty()
            || peers.len() > 32
            || (!has_files && text.trim().is_empty())
            || peers
                .iter()
                .enumerate()
                .any(|(i, p)| p.addr.port() == 0 || peers[..i].iter().any(|a| a.addr == p.addr))
        {
            return Err(Error::Invalid(
                "请选择 1 至 32 位不同的在线联系人并填写发送内容",
            ));
        }
        Ok(Self { peers, text })
    }

    pub async fn submit(
        self,
        db: &History,
        handle: &Handle,
        files: &[Selection<'_>],
    ) -> Vec<Report> {
        let mut reports = Vec::with_capacity(self.peers.len());
        let has_text = !self.text.trim().is_empty();
        for peer in self.peers {
            let h = handle.expecting(peer.fingerprint.clone());
            let mut report = Report::default();
            let _turn = match online_turn(db, &peer).await {
                Ok(turn) => turn,
                Err(e) => {
                    report.failures = vec![e.to_string(); files.len() + usize::from(has_text)];
                    reports.push(report);
                    continue;
                }
            };
            if has_text {
                report.record(
                    DirectText::batch(&peer, self.text.clone(), &h)
                        .await
                        .map_err(Error::from),
                );
            }
            for file in files {
                report.record(file.send_direct(&h, &peer, false).await);
            }
            reports.push(report);
        }
        reports
    }
}

// A broadcast or forward is authorized for online delivery only. Reserve
// just one destination at a time and never overtake its pending first offer.
async fn online_turn(db: &History, peer: &Peer) -> Result<tokio::sync::OwnedMutexGuard<()>> {
    let key = utalk_storage::journal::peer_key(peer)?;
    crate::outbox::immediate_turn(db, &key).await
}

pub fn previewable(name: &str, clipboard: bool, size: u64) -> bool {
    size <= IMAGE_LIMIT as u64
        && (clipboard
            || Path::new(name)
                .extension()
                .is_some_and(supported_image_extension))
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
    db: &History,
    handle: &Handle,
    key: &str,
    id: i64,
    peer: &Peer,
    room: Option<&RoomTarget>,
) -> Result<()> {
    let _turn = if room.is_none() {
        Some(online_turn(db, peer).await?)
    } else {
        None
    };
    let message = db.get_message(key, id).await?;
    if message.recalled {
        return Err(Error::Recalled);
    }
    let item = message.transfer.ok_or(Error::Invalid("没有可转发的文件"))?;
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

pub async fn retry(
    db: &History,
    handle: &Handle,
    key: &str,
    uid: &str,
    echo: Option<SocketAddrV4>,
) -> Result<()> {
    // Both single and batch retries arrive here. Echo uses its stable local
    // conversation key, not the temporary network identity of this session.
    let _turn = crate::outbox::immediate_turn(db, key).await?;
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
