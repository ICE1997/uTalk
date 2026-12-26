//! Bridge Classic control messages into the existing transfer queue.
//! Only the engine's current peer and port can route a transfer.
use super::*;
use crate::{nwt_codec as codec, nwt_streams as tcp};

#[derive(Clone)]
pub(super) struct Native {
    device: String,
    port: u16,
    pub(super) fid: u64,
    digest: Option<[u8; 16]>,
}
impl Handle {
    pub async fn offer_for(&self, peer: &Peer, path: PathBuf, image: bool) -> Result<()> {
        let handle = self.expecting(peer.fingerprint.clone());
        if peer.native_file_port.is_some() {
            let device = peer.nwt_uid.clone().ok_or(Error::Offline)?;
            let mut source = Source::open(path, image).await?;
            let digest = if image {
                Some(tcp::image_digest(&mut source.file, source.meta.size).await?)
            } else {
                None
            };
            handle
                .request(Action::NativeOffer(
                    peer.addr,
                    device,
                    Box::new(source),
                    digest,
                ))
                .await
        } else if peer.discovery_only {
            Err(Error::Offline)
        } else {
            handle
                .offer(peer.addr, peer.user.clone(), peer.host.clone(), path, image)
                .await
        }
    }
}
impl Pool {
    pub(crate) fn native_header(&mut self, stream: TcpStream, ip: Ipv4Addr) {
        if self
            .active
            .values()
            .any(|a| a.native.is_some() && a.source.is_some() && *a.item.addr.ip() == ip)
        {
            self.jobs
                .spawn(async move { Job::NativeHeader(tcp::request(stream).await) });
        }
    }
}
impl Engine {
    fn native_route(&self, addr: Addr, uid: &str) -> Result<(&nwt_directory::Worker, u16)> {
        let peer = &self.peers.get(&addr).ok_or(Error::Offline)?.0;
        if self.policy.require_secure
            || peer.fingerprint.is_some()
            || peer.changed
            || self.policy.blocked(peer)
            || self.policy.changed(peer)
        {
            return Err(Error::Identity);
        }
        if peer.client != Client::Nwt || peer.nwt_uid.as_deref() != Some(uid) {
            return Err(Error::Offline);
        }
        let port = peer.native_file_port.ok_or(Error::Offline)?;
        let service = self
            .native
            .as_ref()
            .and_then(|n| n.service(*addr.ip(), uid))
            .ok_or(Error::Offline)?;
        Ok((service, port))
    }
    pub(crate) fn offer_native(
        &mut self,
        addr: Addr,
        device: String,
        source: Source,
        digest: Option<[u8; 16]>,
    ) -> Result<()> {
        if !self.pool.can_add(1) {
            return Err(Error::Capacity);
        }
        let (service, port) = self.native_route(addr, &device)?;
        if digest.is_some() && !self.peers[&addr].0.native_chat {
            return Err(Error::Offline);
        }
        let task = (Uuid::new_v4().as_u128() as u64 & ((1 << 61) - 1)) | (1 << 61);
        let fid = if digest.is_some() {
            u64::from(source.meta.id.max(1))
        } else {
            task
        };
        if self.pool.active.values().any(|a| {
            a.item.outgoing
                && a.item.addr == addr
                && a.native.as_ref().is_some_and(|n| n.fid == fid)
        }) {
            return Err(Error::Capacity);
        }
        let offer = codec::Offer {
            task,
            fid,
            name: source.meta.name.clone(),
            size: source.meta.size,
            digest,
        };
        service.file(
            *addr.ip(),
            &device,
            Some(task),
            codec::offer(&offer, source.meta.modified),
        )?;
        let item = self.invite(
            addr,
            task,
            source.meta,
            Some((source.file, source.path)),
            None,
        );
        if let Some(w) = self
            .native
            .as_ref()
            .and_then(|n| n.service(*addr.ip(), &device))
        {
            w.hold(*addr.ip(), true);
        }
        self.pool.active.get_mut(&item.uid).unwrap().native = Some(Native {
            device,
            port,
            fid,
            digest,
        });
        (self.emit)(Event::Transfer { item });
        Ok(())
    }
    pub(crate) fn invite_native(&mut self, addr: Addr, device: String, offer: codec::Offer) {
        let Ok((_, port)) = self.native_route(addr, &device) else {
            return;
        };
        let codec::Offer {
            task,
            fid,
            name,
            size,
            digest,
        } = offer;
        let image = digest.is_some();
        let file = FileMeta {
            id: fid as u32,
            name,
            size,
            image,
            modified: 0,
        };
        if file.validate().is_err() || !self.pool.can_add(1) || (!image && size == 0) {
            return;
        }
        let Some(native) = self.native.as_mut() else {
            return;
        };
        let Some(fresh) = native.offers.accept(&device, task, &fid.to_string()) else {
            return;
        };
        if image && let Some(w) = native.service(*addr.ip(), &device) {
            w.ack(*addr.ip(), &device, task);
        }
        if !fresh
            || self.pool.active.values().any(|a| {
                !a.item.outgoing
                    && a.item.addr == addr
                    && a.native
                        .as_ref()
                        .is_some_and(|n| n.fid == fid || (!image && a.item.packet == task))
            })
        {
            return;
        }
        let item = self.invite(addr, task, file, None, None);
        if let Some(w) = self
            .native
            .as_ref()
            .and_then(|n| n.service(*addr.ip(), &device))
        {
            w.hold(*addr.ip(), true);
        }
        self.pool.active.get_mut(&item.uid).unwrap().native = Some(Native {
            device,
            port,
            fid,
            digest,
        });
        (self.emit)(Event::Transfer { item });
    }

    pub(super) fn accept_native(
        &mut self,
        uid: String,
        dir: PathBuf,
        name: Option<String>,
        n: Native,
    ) -> Result<()> {
        let a = &self.pool.active[&uid];
        let addr = a.item.addr;
        let (service, port) = self.native_route(addr, &n.device)?;
        if port != n.port {
            return Err(Error::Inactive);
        }
        if n.digest.is_none() {
            service.file(
                *addr.ip(),
                &n.device,
                None,
                codec::operation(a.item.packet, true, 2),
            )?
        }
        let a = self.pool.active.get_mut(&uid).unwrap();
        a.save_as = name;
        let size = a.item.file.size;
        let count = a.count.clone();
        let bind = *self.cfg.bind.ip();
        let tcp_addr = Addr::new(*addr.ip(), port);
        self.enqueue(uid.clone(), async move {
            Job::NativeDownload(
                uid,
                tcp::download(bind, tcp_addr, &dir, n.fid, size, n.digest, count).await,
            )
        });
        Ok(())
    }

    pub(super) fn serve_native(&mut self, stream: TcpStream, fid: u64) {
        let Ok(SocketAddr::V4(remote)) = stream.peer_addr() else {
            return;
        };
        let Some(a) = self.pool.active.values().find(|a| {
            a.item.outgoing
                && a.item.stage == Stage::Waiting
                && a.item.addr.ip() == remote.ip()
                && a.native.as_ref().is_some_and(|n| n.fid == fid)
        }) else {
            return;
        };
        let n = a.native.as_ref().unwrap();
        if !matches!(self.native_route(a.item.addr,&n.device),Ok((_,port)) if port==n.port) {
            return;
        }
        let uid = a.item.uid.clone();
        let a = self.pool.active.get_mut(&uid).unwrap();
        let Some(source) = a.source.take() else {
            return;
        };
        let size = a.item.file.size;
        let modified = a.item.file.modified;
        let count = a.count.clone();
        self.enqueue(uid.clone(), async move {
            Job::Done(
                uid,
                tcp::upload(stream, source, fid, size, modified, count)
                    .await
                    .map(|_| None),
            )
        });
    }

    pub(crate) fn native_operation(&mut self, addr: Addr, task: u64, outgoing: bool, stage: Stage) {
        if let Some(uid) = self
            .pool
            .active
            .values()
            .find(|a| {
                a.item.addr == addr
                    && a.item.outgoing == outgoing
                    && a.item.packet == task
                    && a.native
                        .as_ref()
                        .is_some_and(|n| stage == Stage::Failed || n.digest.is_none())
            })
            .map(|a| a.item.uid.clone())
        {
            self.end(&uid, stage, None)
        }
    }
    pub(crate) fn stop_native_files(&mut self, target: Option<Addr>) {
        let keys: Vec<_> = self
            .pool
            .active
            .values()
            .filter(|a| a.native.is_some() && target.is_none_or(|addr| a.item.addr == addr))
            .map(|a| a.item.uid.clone())
            .collect();
        for id in keys {
            self.end(&id, Stage::Cancelled, None)
        }
    }
    pub(super) fn native_finished(&self, item: &Transfer, n: &Native) {
        if !self
            .pool
            .active
            .values()
            .any(|a| a.native.is_some() && a.item.addr == item.addr)
            && let Some(w) = self
                .native
                .as_ref()
                .and_then(|state| state.service(*item.addr.ip(), &n.device))
        {
            w.hold(*item.addr.ip(), false);
        }
        self.diagnostics.record(match item.stage {
            Stage::Completed => Signal::FileCompleted,
            Stage::Rejected => Signal::FileRejected,
            Stage::Cancelled => Signal::FileCancelled,
            _ => Signal::FileFailed,
        });
    }
    pub(super) fn signal_file(&self, item: &Transfer, n: &Native, op: Option<u8>) {
        // Inline images use message ACKs, never the file task operation namespace.
        if n.digest.is_some() {
            return;
        }
        if let Ok((service, _)) = self.native_route(item.addr, &n.device) {
            let packet = match op {
                Some(op) => codec::operation(item.packet, !item.outgoing, op),
                None => codec::complete(item.packet, item.file.size),
            };
            let _ = service.file(*item.addr.ip(), &n.device, None, packet);
        }
    }
}
