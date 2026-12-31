//! Folder offers are distinct from ordinary files and never silently fall back
//! to a file, a compressed archive, or an unauthenticated uTalk connection.
use super::{CheckedOffer, FOLDER_MARKER, Job, Stage, Transfer, classic};
use crate::{
    Addr, Body, Charset, ClassicRoute, Direct, Engine, Error, Event, Folder, Handle, Peer, Result,
    Route, resume,
};
use crate::{classic::folders as wire, nwt_codec as codec, secure::Link};
use std::{io, net::SocketAddr, path::PathBuf, time::Duration};
use tokio::{net::TcpStream, sync::oneshot};
use utalk_protocol::FileMeta;
use uuid::Uuid;

/// 3.4.3055 refuses to send a folder holding a file over 64 GiB
/// (IDS_FOLDERTRANS_MAX_ITEM_SIZE_TIP, FUN_005135e0). Its other limit,
/// 200,000 items (IDS_FOLDERTRANS_MAX_ITEM_LIMIT_TIP), is above uTalk's own.
const CLASSIC_MAX_ITEM: u64 = 64 << 30;

/// Whether a folder can be offered to this peer as last seen: a uTalk that
/// announced folders, or a 内网通 with a device ID. Checked before queuing;
/// the engine checks its live view again when sending.
pub fn takes_folders(peer: &Peer) -> bool {
    match Route::of(peer) {
        Route::Secure { .. } => peer.folders,
        Route::Classic(ClassicRoute { uid, .. }) => uid.is_some(),
        Route::IpMsg => false,
    }
}

impl Handle {
    pub async fn offer_folder_for(&self, peer: &Peer, folder: Folder) -> Result<String> {
        let uid = Uuid::new_v4();
        self.send_tree(peer, folder, uid).await?;
        Ok(uid.to_string())
    }
    pub(super) async fn send_tree(&self, peer: &Peer, folder: Folder, uid: Uuid) -> Result<()> {
        folder.verify().await?;
        let device = match Route::of(peer) {
            Route::Secure { .. } => None,
            Route::Classic(ClassicRoute { uid: Some(uid), .. }) => Some(uid),
            Route::Classic(_) | Route::IpMsg => return Err(Error::Folder("对方未启用文件夹传输")),
        };
        self.expecting(peer.fingerprint.clone())
            .direct(
                peer.addr,
                Direct::OfferFolder {
                    device,
                    folder: Box::new(folder),
                    uid,
                },
            )
            .await
    }
}
impl Engine {
    pub(crate) fn mark_folder(&mut self, mut item: Transfer, folder: Option<Folder>) -> Transfer {
        let a = self.pool.active.get_mut(&item.uid).unwrap();
        item.folder = true;
        if let Some(tree) = folder {
            item.path = Some(tree.root.clone());
            item.items = tree.items() as u64;
            a.count.set_items(tree.items());
            item.outgoing = true;
            a.count.budget = Some(self.pool.bandwidth.select(true));
            a.tree = Some(tree);
        }
        a.item = item.clone();
        item
    }

    fn track_folder(
        &mut self,
        item: Transfer,
        device: String,
        port: u16,
        task: String,
        folder: Option<Folder>,
    ) -> Transfer {
        let item = self.mark_folder(item, folder);
        if let Some(w) = self
            .discovery
            .native
            .as_ref()
            .and_then(|n| n.service(*item.addr.ip(), &device))
        {
            w.hold(*item.addr.ip(), true)
        }
        self.pool.active.get_mut(&item.uid).unwrap().native = Some(classic::Native {
            retry: false,
            share: None,
            device,
            port,
            fid: 0,
            digest: None,
            folder: Some(task),
        });
        item
    }

    pub(crate) async fn offer_folder(
        &mut self,
        addr: Addr,
        device: Option<String>,
        folder: Folder,
        uid: Uuid,
    ) -> Result<()> {
        if !self.pool.has_capacity(1) {
            return Err(Error::Capacity);
        }
        if let Some(device) = device {
            let item = self.queue_native_folder(addr, device, folder, uid)?;
            (self.emit)(Event::Transfer { item });
        } else {
            let mut meta = folder.meta.clone();
            meta.id = Uuid::new_v4().as_fields().0 & 0x7fff_ffff;
            if self.route(addr)?.is_none() || !self.peers[&addr].0.folders || !self.pool.can_add(1)
            {
                return Err(Error::Folder(
                    "对方不支持加密文件夹传输，请确认双方均已升级",
                ));
            }
            let msg = Body::Files {
                content: FOLDER_MARKER.into(),
                files: vec![meta.clone()],
                receipt: true,
            };
            let packet = self.send_packet(addr, &msg, Charset::Utf8).await?;
            let item = self.invite_with_id(uid, addr, packet, meta, None, None);
            let item = self.mark_folder(item, Some(folder));
            (self.emit)(Event::Transfer { item });
        }
        Ok(())
    }

    /// Offer `folder` to one uTalk group member: a Space post whose file is
    /// the folder. The member pulls it as it would a folder sent to it
    /// directly. `data` must hold a `Wire::Folder` envelope.
    pub(crate) async fn offer_room_folder(
        &mut self,
        addr: Addr,
        data: String,
        folder: &Folder,
    ) -> Result<Transfer> {
        let peer = &self.peers.get(&addr).ok_or(Error::Offline)?.0;
        if self.route(addr)?.is_none() || !peer.folders || !peer.room_folders {
            return Err(Error::Folder("对方的 uTalk 版本不能接收群文件夹"));
        }
        if !self.pool.has_capacity(1) || !self.pool.can_add(1) {
            return Err(Error::Capacity);
        }
        let mut meta = folder.meta.clone();
        meta.id = Uuid::new_v4().as_fields().0 & 0x7fff_ffff;
        let msg = Body::Space {
            data,
            file: Some(meta.clone()),
        };
        let packet = self.send_packet(addr, &msg, Charset::Utf8).await?;
        let item = self.invite_with_id(Uuid::new_v4(), addr, packet, meta, None, None);
        Ok(self.mark_folder(item, Some(folder.clone())))
    }

    pub(super) fn queue_native_folder(
        &mut self,
        addr: Addr,
        device: String,
        folder: Folder,
        uid: Uuid,
    ) -> Result<Transfer> {
        let mut meta = folder.meta.clone();
        meta.id = Uuid::new_v4().as_fields().0 & 0x7fff_ffff;
        let (service, port) = self.native_endpoint(addr, &device, true)?;
        let packet = super::share::ticket();
        let offer = codec::FolderOffer {
            task: Uuid::new_v4().simple().to_string(),
            name: meta.name.clone(),
            size: meta.size,
            max_path: folder
                .entries
                .iter()
                .map(|e| e.path.encode_utf16().count() as u64)
                .max()
                .unwrap(),
            max_file: folder.entries.iter().map(|e| e.size).max().unwrap(),
        };
        if offer.max_file > CLASSIC_MAX_ITEM {
            return Err(Error::Folder("单个文件超过 64 GB，内网通不支持"));
        }
        service.file(
            *addr.ip(),
            &device,
            Some(packet),
            codec::folder_offer(&offer),
        )?;
        let item = self.invite_with_id(uid, addr, packet, meta, None, None);
        Ok(self.track_folder(item, device, port, offer.task, Some(folder)))
    }

    pub(crate) fn receive_folder(&mut self, addr: Addr, device: String, offer: codec::FolderOffer) {
        let Ok((_, port)) = self.native_endpoint(addr, &device, true) else {
            return;
        };
        let meta = FileMeta {
            name: offer.name,
            size: offer.size,
            id: 0,
            image: false,
            modified: 0,
        };
        if meta.validate().is_err()
            || !self.pool.has_capacity(1)
            || self.pool.active.values().any(|a| {
                a.item.addr == addr
                    && a.native.as_ref().and_then(|n| n.folder.as_ref()) == Some(&offer.task)
            })
        {
            return;
        }
        if self
            .discovery
            .native
            .as_mut()
            .and_then(|n| n.offers.accept(&device, 0, &offer.task, true))
            != Some(true)
        {
            return;
        }
        let item = self.invite(
            addr,
            Uuid::new_v4().as_u128() as u64 & ((1 << 61) - 1),
            meta,
            None,
            None,
        );
        let item = self.track_folder(item, device, port, offer.task, None);
        (self.emit)(Event::Transfer { item })
    }

    pub(crate) fn folder_op(
        &mut self,
        addr: Addr,
        device: &str,
        task: &str,
        receiver: bool,
        op: u8,
    ) {
        let Ok((_, port)) = self.native_endpoint(addr, device, true) else {
            return;
        };
        let Some(a) = self.pool.active.values_mut().find(|a| {
            a.item.addr == addr
                && a.item.outgoing == receiver
                && a.native.as_ref().is_some_and(|n| {
                    n.share.is_none()
                        && n.folder.as_deref() == Some(task)
                        && n.device == device
                        && port == n.port
                })
        }) else {
            return;
        };
        let uid = a.item.uid.clone();
        match op {
            1 => self.end(&uid, Stage::Cancelled, None),
            3 if receiver && a.item.stage == Stage::Waiting => {
                self.end(&uid, Stage::Rejected, None)
            }
            2 if receiver && a.item.stage == Stage::Waiting => {
                self.send_folder_stream(uid, task.to_owned())
            }
            // 主动发送 (1014 OP 2), see `native_pushed`.
            2 if !receiver => self.mark_pushed(&uid),
            _ => {}
        }
    }
    pub(super) fn send_folder_stream(&mut self, uid: String, task: String) {
        let a = self.pool.active.get_mut(&uid).unwrap();
        let addr = a.item.addr;
        let port = a.native.as_ref().unwrap().port;
        let Some(folder) = a.tree.clone() else { return };
        let expected = a.snapshot.clone();
        let count = a.count.clone();
        let bind = *self.cfg.bind.ip();
        let target = Addr::new(*addr.ip(), port);
        let device = a.native.as_ref().unwrap().device.clone();
        let fallback = self.reverse_fallback(&uid, addr, &device, Some(&task));

        self.enqueue(uid.clone(), async move {
            let sent = async {
                if let Some(snapshot) = expected {
                    let offer = CheckedOffer::inspect(&snapshot.path)
                        .await
                        .map_err(|_| io::Error::other(super::SourceChange::Folder))?;
                    if offer.snapshot() != &snapshot || offer.folder() != Some(&folder) {
                        return Err(io::Error::other(super::SourceChange::Folder));
                    }
                }
                let stream = super::reverse::connect(bind, target, fallback).await?;
                wire::upload(Link::Legacy(stream), task, folder, count).await
            }
            .await;
            Job::Done(uid, sent.map(|_| None))
        })
    }

    pub(super) fn folder_stream(&mut self, stream: TcpStream, hello: wire::Hello) {
        let Ok(SocketAddr::V4(remote)) = stream.peer_addr() else {
            return;
        };
        let Some(a) = self.pool.active.values().find(|a| {
            a.waiting_folder.is_some()
                && a.item.addr.ip() == remote.ip()
                && (a.item.file.size == hello.total
                    || (a.item.file.size == 0
                        && hello.total <= 9_007_199_254_740_991
                        && a.native.as_ref().is_some_and(|n| n.share.is_some())))
                && a.native.as_ref().and_then(|n| n.folder.as_ref()) == Some(&hello.task)
        }) else {
            return;
        };
        let n = a.native.as_ref().unwrap();
        if !matches!(self.transfer_endpoint(&a.item,&n.device),Ok((_,port)) if port==n.port) {
            return;
        }
        let uid = a.item.uid.clone();
        let a = self.pool.active.get_mut(&uid).unwrap();
        a.item.file.size = hello.total;
        if let Some(tx) = a.waiting_folder.take() {
            let _ = tx.send((stream, hello));
        }
    }

    pub(super) fn accept_folder(&mut self, uid: String, dir: PathBuf) -> Result<()> {
        let a = &self.pool.active[&uid];
        let addr = a.item.addr;
        let total = a.item.file.size;
        let count = a.count.clone();
        let root = &a.item.file.name;
        let packet = a.item.packet;
        if let Some(n) = &a.native {
            let task = n.folder.clone().ok_or(Error::Inactive)?;
            let prefix = self
                .groups
                .files
                .get(&uid)
                .map(|(room, _)| format!("{room}/"))
                .unwrap_or_default();
            let sender = format!("{prefix}folder/{}/{}\0{root}", addr.ip(), n.device);
            let (service, port) = self.transfer_endpoint(&a.item, &n.device)?;
            if n.port != port {
                return Err(Error::Inactive);
            }
            let (tx, rx) = oneshot::channel();
            service.file(
                *addr.ip(),
                &n.device,
                None,
                match &n.share {
                    Some(id) => codec::share::request(packet, id, Some(&task)),
                    None => codec::folder_op(&task, true, 2),
                },
            )?;
            let a = self.pool.active.get_mut(&uid).unwrap();
            a.waiting_folder = Some(tx);
            a.save_dir = Some(dir.clone());
            self.enqueue(uid.clone(), async move {
                let result = async {
                    let (tcp, hello) = tokio::time::timeout(Duration::from_secs(45), rx)
                        .await?
                        .map_err(io::Error::other)?;
                    let total = hello.total;
                    // Group cards can have a zero placeholder. Scope checkpoints
                    // to the actual tree size supplied by the matched TCP hello.
                    let count =
                        count.with_source(resume::Source::Classic(format!("{sender}\0{total}")));
                    wire::download(Link::Legacy(tcp), Some(hello), &task, &dir, total, count).await
                }
                .await;
                Job::FolderDownload(uid, result)
            });
        } else {
            let (identity, key) = self.route(addr)?.ok_or(Error::Identity)?;
            let count = if self.peers[&addr].0.resume {
                count.with_source(resume::Source::Secure(format!(
                    "folder/{key}\0{root}\0{total}"
                )))
            } else {
                count
            };
            let file = a.item.file.id;
            let (_, req) = self.packet(
                &Body::GetFile {
                    packet,
                    file,
                    offset: 0,
                },
                Charset::Utf8,
            )?;
            let fallback = self.secure_fallback(addr, packet, file);
            let bind = *self.cfg.bind.ip();
            self.enqueue(uid.clone(), async move {
                let result = async {
                    let ch = tokio::time::timeout(
                        Duration::from_secs(30),
                        super::secure_reverse::pull(bind, addr, &identity, &key, &req, fallback),
                    )
                    .await??;
                    wire::download(
                        Link::Secure(ch),
                        None,
                        &packet.to_string(),
                        &dir,
                        total,
                        count,
                    )
                    .await
                }
                .await;
                Job::FolderDownload(uid, result)
            })
        }
        Ok(())
    }
}
