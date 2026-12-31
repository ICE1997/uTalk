//! IPMsg 文件拉取及 uTalk 安全通道的文件、文件夹传输。
//! 原生内网通的下载交给 native 模块处理。
use super::{Active, Job, Stage};
use crate::{
    Body, Engine, Error, Packet, Result, classic::folders as classic_folders, ipmsg::streams,
    resume, secure,
};
use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
};

impl Active {
    fn matches_pull(&self, remote: Ipv4Addr, packet: u64, file: u32, offset: u64) -> bool {
        self.native.is_none()
            && self.item.outgoing
            && self.item.stage == Stage::Waiting
            && *self.item.addr.ip() == remote
            && self.item.packet == packet
            && self.item.file.id == file
            && offset < self.item.file.size
    }

    /// Still waiting for `remote` to pull `packet`/`file` from the start.
    pub(super) fn waits_for_pull(&self, remote: Ipv4Addr, packet: u64, file: u32) -> bool {
        self.matches_pull(remote, packet, file, 0)
    }
}

impl Engine {
    pub(super) fn start_download(
        &mut self,
        uid: String,
        dir: PathBuf,
        name: Option<String>,
    ) -> Result<()> {
        let active = &self.pool.active[&uid];
        if active.item.folder {
            if name.is_some() {
                return Err(Error::Folder("请为文件夹选择接收目录"));
            }
            return self.accept_folder(uid, dir);
        }
        if let Some(native) = active.native.clone() {
            return self.accept_native(uid, dir, name, native, None);
        }
        let addr = active.item.addr;
        let route = self.route(addr)?;
        let peer = &self.peers.get(&addr).ok_or(Error::Offline)?.0;
        let charset = peer.charset;
        let packet = active.item.packet;
        let meta = active.item.file.clone();
        let file = meta.id;
        let count = match &route {
            Some((_, key)) if peer.resume && !meta.image => active
                .count
                .with_source(resume::Source::Secure(format!("file/{key}\0{}", meta.name))),
            _ => active.count.clone(),
        };
        let codec = self.codec.clone();
        let request_id = self.messaging.next_packet_id();
        let request = move |offset| {
            codec
                .encode(
                    request_id,
                    &Body::GetFile {
                        packet,
                        file,
                        offset,
                    },
                    charset,
                )
                .map_err(io::Error::other)
        };
        let fallback = match route {
            Some(_) => self.secure_fallback(addr, packet, file),
            None => None,
        };
        self.pool.active.get_mut(&uid).unwrap().save_as = name;
        let bind = *self.cfg.bind.ip();
        self.enqueue(uid.clone(), async move {
            Job::Done(
                uid,
                streams::download(bind, addr, request, &dir, &meta, count, route, fallback)
                    .await
                    .map(Some),
            )
        });
        Ok(())
    }

    pub(crate) fn serve(&mut self, stream: secure::Link, request: Packet) {
        let Body::GetFile {
            packet,
            file,
            offset,
        } = request.body
        else {
            return;
        };
        let Ok((SocketAddr::V4(remote), key)) = stream.peer() else {
            return;
        };
        // 包号与文件号只能定位邀请，还需要确认请求方仍为该地址的当前设备。
        let Some(active) = self.pool.active.values_mut().find(|active| {
            active.matches_pull(*remote.ip(), packet, file, offset)
                && self.peers.get(&active.item.addr).is_some_and(|(peer, _)| {
                    !peer.changed
                        && peer.fingerprint.as_deref() == key
                        && peer.user == request.user
                        && peer.host == request.host
                })
        }) else {
            return;
        };
        if active.item.folder {
            if offset != 0 || !matches!(stream, secure::Link::Secure(_)) {
                return;
            }
            let Some(folder) = active.tree.take() else {
                return;
            };
            self.messaging.receipts.forget(active.item.addr, packet);
            let uid = active.item.uid.clone();
            let count = active.count.clone();
            self.enqueue(uid.clone(), async move {
                Job::Done(
                    uid,
                    classic_folders::upload(stream, packet.to_string(), folder, count)
                        .await
                        .map(|_| None),
                )
            });
            return;
        }
        let Some(source) = active.source.take() else {
            return;
        };
        let item = &mut active.item;
        self.messaging.receipts.forget(item.addr, packet);
        item.done = offset;
        let uid = item.uid.clone();
        let size = item.file.size;
        let count = active.count.clone();
        count.reused(offset);
        self.enqueue(uid.clone(), async move {
            Job::Done(
                uid,
                streams::upload(source, stream, offset, size, count)
                    .await
                    .map(|_| None),
            )
        });
    }
}
