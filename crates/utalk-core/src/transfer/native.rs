//! Bridge Classic control messages into the existing transfer queue.
//! Only the engine's current peer and port can route a transfer.
use super::*;
use crate::{nwt_codec as codec, nwt_streams as tcp};

fn packet_id() -> u64 {
    (Uuid::new_v4().as_u128() as u64 & ((1 << 61) - 1)) | (1 << 61)
}

pub(super) enum Destination {
    Direct(Option<u64>),
    GroupImage,
}

pub(crate) enum Prepared {
    Text(String, Option<Quote>),
    Image(Box<Source>, [u8; 16]),
}

impl Handle {
    /// Hash files before entering the engine. No invitations or text leave the
    /// machine until every image fits in one validated Classic 1004 document.
    pub async fn native_rich(
        &self,
        addr: Addr,
        device: String,
        parts: Vec<rooms::Inline>,
        mut quote: Option<Quote>,
    ) -> Result<()> {
        let images = parts
            .iter()
            .filter(|p| matches!(p, rooms::Inline::Image(_)))
            .count();
        if !(1..=16).contains(&images) || parts.len() > 33 {
            return Err(Error::Capacity);
        }
        let mut prepared = Vec::with_capacity(parts.len());
        let mut total = 0;
        for part in parts {
            prepared.push(match part {
                rooms::Inline::Image(path) => {
                    let mut source = Source::open(path, true).await?;
                    let digest = tcp::image_digest(&mut source.file, source.meta.size).await?;
                    Prepared::Image(Box::new(source), digest)
                }
                rooms::Inline::Text { text, mentions } => {
                    let reply = quote.take();
                    let body = reply.as_ref().map(|q| q.plain(&text));
                    let content = body.as_deref().unwrap_or(&text);
                    total += content.chars().count();
                    if !mentions.is_empty()
                        || text.trim().is_empty()
                        || !nwt_text::valid_text(content)
                        || total > nwt_text::MAX_TEXT
                    {
                        return Err(Error::Room(
                            "原生图文最多 4096 字（含引用），请检查文字内容",
                        ));
                    }
                    Prepared::Text(text, reply)
                }
            });
        }
        if quote.is_some() {
            return Err(Error::Room("请填写引用回复文字"));
        }
        self.expecting(None)
            .request(Action::NativeRich(addr, device, prepared))
            .await
    }
}
impl Engine {
    pub(crate) fn send_rich(
        &mut self,
        addr: Addr,
        device: String,
        parts: Vec<Prepared>,
    ) -> Result<()> {
        let images = parts
            .iter()
            .filter(|p| matches!(p, Prepared::Image(..)))
            .count();
        let has_text = images != parts.len();
        if !self.pool.has_capacity(images) || (has_text && self.pending.len() >= 256) {
            return Err(Error::Capacity);
        }
        let id = packet_id();
        let doc = rooms::new_id();
        let mut dt = Vec::with_capacity(parts.len());
        let mut items = Vec::with_capacity(images);
        // All image tasks share the receipt number. TCP uses independent FIDs.
        let mut events = Vec::with_capacity(parts.len());
        let result = (|| {
            for p in parts {
                let document = Some(doc.clone());
                match p {
                    Prepared::Text(text, reply) => {
                        let body = reply.as_ref().map(|q| q.plain(&text));
                        dt.push(serde_json::json!({"txt":{"t":"normal","v":body.as_ref().unwrap_or(&text)}}));
                        events.push(if let Some(quote) = reply {
                            Event::Reply {
                                addr,
                                id,
                                text,
                                quote,
                                outgoing: true,
                                document,
                            }
                        } else {
                            Event::Outgoing {
                                addr,
                                id,
                                text,
                                document,
                            }
                        });
                    }
                    Prepared::Image(src, digest) => {
                        let mut item = self.queue_native(
                            addr,
                            device.clone(),
                            *src,
                            Some(digest),
                            Some(&mut dt),
                            Destination::Direct(Some(id)),
                        )?;
                        self.bind_classic_document(&mut item, &doc);
                        items.push(item.clone());
                        events.push(Event::Transfer { item });
                    }
                }
            }
            let frame = codec::direct_document(id, serde_json::Value::Array(dt), &doc);
            self.native_route(addr, &device)?
                .0
                .file(*addr.ip(), &device, Some(id), frame)
        })();
        if let Err(e) = result {
            self.discard_unsent(items);
            return Err(e);
        }
        if has_text {
            self.pending.insert(
                (addr, id),
                Pending {
                    receipt: None,
                    native: true,
                    task: None,
                    room: None,
                    bytes: vec![],
                    next: Instant::now() + nwt_text::RECEIPT_WAIT,
                    retries: 0,
                },
            );
        }
        for event in events {
            (self.emit)(event)
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct Native {
    pub(super) device: String,
    pub(super) share: Option<String>,
    pub(super) port: u16,
    pub(super) folder: Option<String>,
    pub(super) fid: u64,
    pub(super) digest: Option<[u8; 16]>,
}
impl codec::Offer {
    fn meta(&self) -> FileMeta {
        FileMeta {
            id: self.fid as u32,
            name: self.name.clone(),
            size: self.size,
            image: self.digest.is_some(),
            modified: 0,
        }
    }
}
impl Handle {
    pub async fn receive_image(
        &self,
        uid: String,
        scope: String,
        dir: PathBuf,
        limit: u64,
    ) -> Result<()> {
        self.request(Action::ReceiveImage(uid, scope, dir, limit))
            .await
    }
    /// One approved attachment, with an optional native inline image caption.
    /// A chosen classic route must never downgrade to a plain IPMsg invitation.
    pub async fn offer_reviewed(
        &self,
        peer: &Peer,
        path: PathBuf,
        image: bool,
        uid: Uuid,
        caption: Option<String>,
    ) -> Result<()> {
        if peer.changed {
            return Err(Error::Identity);
        }
        let mut source = Source::open_reviewed(path, image).await?;
        source.uid = uid;
        let action =
            if peer.native_chat && peer.fingerprint.is_none() && peer.native_file_port.is_some() {
                let device = peer.nwt_uid.clone().ok_or(Error::Offline)?;
                let digest = if image {
                    Some(tcp::image_digest(&mut source.file, source.meta.size).await?)
                } else {
                    None
                };
                if let Some(text) = caption {
                    if !nwt_text::valid_text(&text) {
                        return Err(Error::File);
                    }
                    Action::NativeRich(
                        peer.addr,
                        device,
                        vec![
                            Prepared::Text(text, None),
                            Prepared::Image(Box::new(source), digest.ok_or(Error::File)?),
                        ],
                    )
                } else {
                    Action::NativeOffer(peer.addr, device, Box::new(source), digest)
                }
            } else if peer.fingerprint.is_some() && caption.is_none() && self.files_enabled() {
                Action::Offer(
                    peer.addr,
                    peer.user.clone(),
                    peer.host.clone(),
                    Box::new(source),
                )
            } else {
                return Err(Error::Offline);
            };
        self.expecting(peer.fingerprint.clone())
            .request(action)
            .await
    }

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
    pub(crate) fn native_header(&mut self, stream: TcpStream, ip: Ipv4Addr, avatar: bool) {
        if avatar
            || self.active.values().any(|a| {
                a.native.is_some()
                    && (a.source.is_some() || a.waiting_folder.is_some())
                    && *a.item.addr.ip() == ip
            })
        {
            self.jobs
                .spawn(async move { Job::NativeHeader(tcp::incoming(stream).await) });
        }
    }
}
impl Engine {
    pub(crate) fn native_route(
        &self,
        addr: Addr,
        uid: &str,
    ) -> Result<(&nwt_directory::Worker, u16)> {
        self.native_endpoint(addr, uid, false)
    }
    pub(crate) fn native_endpoint(
        &self,
        addr: Addr,
        uid: &str,
        folder: bool,
    ) -> Result<(&nwt_directory::Worker, u16)> {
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
        let port = if folder {
            peer.native_info.folder_port
        } else {
            peer.native_file_port
        }
        .ok_or(Error::Offline)?;
        let service = self
            .native
            .as_ref()
            .and_then(|n| n.service(*addr.ip(), uid))
            .ok_or(Error::Offline)?;
        Ok((service, port))
    }
    /// A dual-protocol peer advertises separate endpoints for classic groups.
    /// Never enable plaintext direct offers or chat based on group capability.
    pub(crate) fn group_file_endpoint(
        &self,
        addr: Addr,
        uid: &str,
        folder: bool,
    ) -> Result<(&nwt_directory::Worker, u16)> {
        let peer = self
            .group_peer(uid)
            .filter(|peer| peer.addr == addr)
            .ok_or(Error::Offline)?;
        if peer.fingerprint.is_none() {
            return self.native_endpoint(addr, uid, folder);
        }
        let port = if folder {
            peer.native_info.group_folder_port
        } else {
            peer.native_info.group_port
        }
        .ok_or(Error::Offline)?;
        let service = self
            .native
            .as_ref()
            .and_then(|n| n.service(*addr.ip(), uid))
            .ok_or(Error::Offline)?;
        Ok((service, port))
    }
    pub(super) fn transfer_endpoint(
        &self,
        item: &Transfer,
        device: &str,
    ) -> Result<(&nwt_directory::Worker, u16)> {
        if let Some((room, member)) = self.room_files.get(&item.uid) {
            if member != device || self.share_peer(room, member)? != item.addr {
                return Err(Error::Identity);
            }
            self.group_file_endpoint(item.addr, device, item.folder)
        } else {
            self.native_endpoint(item.addr, device, item.folder)
        }
    }

    pub(crate) fn offer_native(
        &mut self,
        addr: Addr,
        device: String,
        source: Source,
        digest: Option<[u8; 16]>,
    ) -> Result<()> {
        if let Some(digest) = digest {
            return self.send_rich(
                addr,
                device,
                vec![Prepared::Image(Box::new(source), digest)],
            );
        }
        let item =
            self.queue_native(addr, device, source, None, None, Destination::Direct(None))?;
        (self.emit)(Event::Transfer { item });
        Ok(())
    }
    pub(crate) async fn group_image(
        &mut self,
        addr: Addr,
        device: String,
        path: PathBuf,
        parts: &mut Vec<serde_json::Value>,
        reviewed: bool,
    ) -> Result<Transfer> {
        let mut source = if reviewed {
            Source::open_reviewed(path, true).await?
        } else {
            Source::open(path, true).await?
        };
        let digest = tcp::image_digest(&mut source.file, source.meta.size).await?;
        self.queue_native(
            addr,
            device,
            source,
            Some(digest),
            Some(parts),
            Destination::GroupImage,
        )
    }
    pub(super) fn queue_native(
        &mut self,
        addr: Addr,
        device: String,
        source: Source,
        digest: Option<[u8; 16]>,
        parts: Option<&mut Vec<serde_json::Value>>,
        destination: Destination,
    ) -> Result<Transfer> {
        if !self.pool.has_capacity(1) {
            return Err(Error::Capacity);
        }
        let ((service, port), task) = match destination {
            Destination::GroupImage => {
                (self.group_file_endpoint(addr, &device, false)?, packet_id())
            }
            Destination::Direct(packet) => {
                let route = self.native_route(addr, &device)?;
                if digest.is_some() && !self.peers[&addr].0.native_chat {
                    return Err(Error::Offline);
                }
                (route, packet.unwrap_or_else(packet_id))
            }
        };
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
        if let (Some(parts), Some(digest)) = (parts, digest) {
            parts.push(serde_json::json!({"img":{"t":"feihu","v":format!("{}|{}",fid,hex::encode(digest))}}));
        } else {
            service.file(
                *addr.ip(),
                &device,
                Some(task),
                codec::offer(&offer, source.meta.modified),
            )?;
        }
        let item = self.invite_with_id(
            source.uid,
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
            share: None,
            folder: None,
            device,
            port,
            fid,
            digest,
        });
        Ok(item)
    }
    pub(crate) fn active_native_id(&self, addr: Addr, offer: &codec::Offer) -> bool {
        self.pool.active.values().any(|a| {
            !a.item.outgoing
                && a.item.addr == addr
                && a.native.as_ref().is_some_and(|n| {
                    n.share.is_none()
                        && (n.fid == offer.fid
                            || (offer.digest.is_none()
                                && n.digest.is_none()
                                && a.item.packet == offer.task))
                })
        })
    }

    /// One 1004 document is one unit for admission, deduplication and delivery
    /// receipts. Keep the sender's fragment order when expanding it for the UI.
    pub(crate) fn receive_native(
        &mut self,
        addr: Addr,
        device: &str,
        id: u64,
        document: Option<String>,
        parts: Vec<codec::Part>,
    ) {
        use codec::Part;
        let mut images = 0;
        let mut conflict = false;
        for part in &parts {
            if let Part::Image(offer) = part {
                images += 1;
                conflict |= self.active_native_id(addr, offer);
            }
        }
        let port = if images > 0 {
            self.native_route(addr, device).ok().map(|(_, p)| p)
        } else {
            None
        };
        let admissible =
            images == 0 || (!conflict && port.is_some() && self.pool.has_capacity(images));
        let Some(native) = self.native.as_mut() else {
            return;
        };
        // Image retransmissions can regenerate the JSON UUID while reusing
        // the transfer IDs. Keep the existing whole-offer receipt identity.
        let admitted = if let Some(doc) = document.as_ref().filter(|_| images == 0) {
            native.recent.accept(device, 0, doc, admissible)
        } else {
            native.recent.accept(device, id, &parts, admissible)
        };
        let Some(first) = admitted else {
            self.diagnostics.record(Signal::MessageDeferred);
            return;
        };
        if first {
            for (index, part) in parts.into_iter().enumerate() {
                match part {
                    Part::Share(_) => return,
                    Part::Text(text) => (self.emit)(Event::Incoming {
                        addr,
                        id,
                        text,
                        segment: index as u16,
                        document: document.clone(),
                    }),
                    Part::Image(offer) => {
                        let mut item = self.native_item(
                            addr,
                            device.to_owned(),
                            port.expect("preflighted image"),
                            offer,
                        );
                        if let Some(doc) = &document {
                            self.bind_classic_document(&mut item, doc);
                        }
                        (self.emit)(Event::Transfer { item });
                    }
                }
            }
        } else {
            self.diagnostics.record(Signal::DuplicateMessage);
        }
        // A duplicate receives a fresh transport acknowledgement, even if the
        // transfer queue has filled since the original arrived.
        if let Some(w) = self
            .native
            .as_ref()
            .and_then(|n| n.service(*addr.ip(), device))
        {
            w.ack(*addr.ip(), device, id);
        }
    }

    // Ordinary files use a separate TASK_ID sequence and operation messages.
    pub(crate) fn invite_native(&mut self, addr: Addr, device: String, offer: codec::Offer) {
        let Ok((_, port)) = self.native_route(addr, &device) else {
            return;
        };
        if offer.size == 0
            || offer.meta().validate().is_err()
            || !self.pool.has_capacity(1)
            || self.active_native_id(addr, &offer)
        {
            return;
        }
        let Some(native) = self.native.as_mut() else {
            return;
        };
        if native.offers.accept(&device, offer.task, &offer.fid, true) == Some(true) {
            self.enqueue_offer(addr, device, port, offer);
        }
    }

    fn enqueue_offer(&mut self, addr: Addr, device: String, port: u16, offer: codec::Offer) {
        let item = self.native_item(addr, device, port, offer);
        (self.emit)(Event::Transfer { item });
    }
    pub(crate) fn native_item(
        &mut self,
        addr: Addr,
        device: String,
        port: u16,
        offer: codec::Offer,
    ) -> Transfer {
        let file = offer.meta();
        let codec::Offer {
            task, fid, digest, ..
        } = offer;
        let item = self.invite(addr, task, file, None, None);
        if let Some(w) = self
            .native
            .as_ref()
            .and_then(|n| n.service(*addr.ip(), &device))
        {
            w.hold(*addr.ip(), true);
        }
        self.pool.active.get_mut(&item.uid).unwrap().native = Some(Native {
            share: None,
            folder: None,
            device,
            port,
            fid,
            digest,
        });
        item
    }

    pub(crate) fn auto_image(
        &mut self,
        uid: String,
        scope: String,
        dir: PathBuf,
        limit: u64,
    ) -> Result<()> {
        let a = self.pool.active.get(&uid).ok_or(Error::Inactive)?;
        let n = a.native.clone().ok_or(Error::Inactive)?;
        let identity = self
            .room_files
            .get(&uid)
            .map(|(room, _)| room)
            .unwrap_or(&n.device);
        if &scope != identity
            || n.digest.is_none()
            || n.share.is_some()
            || a.item.outgoing
            || !a.item.file.image
            || a.item.stage != Stage::Waiting
            || !(1..=16 * 1024 * 1024).contains(&limit)
        {
            return Err(Error::Inactive);
        }
        self.accept_native(uid, dir, None, n, Some(limit))
    }
    pub(super) fn accept_native(
        &mut self,
        uid: String,
        dir: PathBuf,
        name: Option<String>,
        n: Native,
        image_limit: Option<u64>,
    ) -> Result<()> {
        let a = &self.pool.active[&uid];
        let addr = a.item.addr;
        let (service, port) = self.transfer_endpoint(&a.item, &n.device)?;
        if port != n.port {
            return Err(Error::Inactive);
        }
        let ticket = if let Some(id) = &n.share {
            service.file(
                *addr.ip(),
                &n.device,
                None,
                codec::share::request(a.item.packet, id, None),
            )?;
            Some(oneshot::channel())
        } else {
            if n.digest.is_none() {
                service.file(
                    *addr.ip(),
                    &n.device,
                    None,
                    codec::operation(a.item.packet, true, 2),
                )?
            }
            None
        };
        let a = self.pool.active.get_mut(&uid).unwrap();
        let reply = ticket.map(|(tx, rx)| {
            a.waiting_share = Some(tx);
            rx
        });
        a.save_as = name;
        // A rejected automatic request must not cap a later manual download.
        a.count.image_limit = image_limit;
        let size = a.item.file.size;
        let count = if n.digest.is_none() {
            a.count.with_source(resume::Source::Classic(format!(
                "{}/{}/{}\0{}",
                self.room_files
                    .get(&uid)
                    .map(|(room, _)| room.as_str())
                    .unwrap_or("file"),
                addr.ip(),
                n.device,
                a.item.file.name
            )))
        } else {
            a.count.clone()
        };
        let bind = *self.cfg.bind.ip();
        let tcp_addr = Addr::new(*addr.ip(), port);
        let cached = self
            .pool
            .image_cache
            .iter()
            .find(|(device, hash, path)| {
                device == &n.device
                    && Some(*hash) == n.digest
                    && path.parent() == Some(dir.as_path())
            })
            .map(|(_, _, p)| p.clone());
        self.enqueue(uid.clone(), async move {
            if let (Some(path), Some(limit)) = (cached, count.image_limit)
                && let Ok(meta) = tokio::fs::symlink_metadata(&path).await
                && meta.is_file()
                && meta.len() <= limit
                && let Ok(mut file) = File::open(&path).await
                && let Ok(hash) = tcp::image_digest(&mut file, meta.len()).await
                && Some(hash) == n.digest
            {
                return Job::CachedImage(uid, path, meta.len());
            }
            Job::NativeDownload(
                uid,
                async {
                    let fid = match reply {
                        Some(rx) => tokio::time::timeout(Duration::from_secs(30), rx)
                            .await?
                            .map_err(io::Error::other)?,
                        None => n.fid,
                    };
                    tcp::download(bind, tcp_addr, &dir, fid, size, n.digest, count).await
                }
                .await,
            )
        });
        Ok(())
    }

    pub(super) async fn serve_native(&mut self, stream: TcpStream, fid: u64) {
        if fid == 0 {
            return;
        }
        let Ok(SocketAddr::V4(remote)) = stream.peer_addr() else {
            return;
        };
        if let Some((id, _, bytes)) = &self.card.image
            && *id == fid
            && self
                .peers
                .values()
                .any(|(p, _)| p.native_chat && !p.changed && p.addr.ip() == remote.ip())
        {
            let bytes = bytes.clone();
            self.pool.jobs.spawn(async move {
                let _ = tcp::send_avatar(stream, fid, &bytes).await;
                Job::Avatar
            });
            return;
        }
        let Some(a) = self.pool.active.values().find(|a| {
            a.item.outgoing
                && !a.item.folder
                && a.item.stage == Stage::Waiting
                && a.item.addr.ip() == remote.ip()
                && a.native.as_ref().is_some_and(|n| n.fid == fid)
        }) else {
            return;
        };
        let n = a.native.as_ref().unwrap();
        if !matches!(self.transfer_endpoint(&a.item,&n.device),Ok((_,port)) if port==n.port) {
            return;
        }
        let uid = a.item.uid.clone();
        let a = self.pool.active.get_mut(&uid).unwrap();
        let source = if a.item.group_share.is_some() {
            let Some(file) = a.source.as_ref() else {
                return;
            };
            match file.try_clone().await {
                Ok(f) => f,
                Err(e) => return self.end(&uid, Stage::Failed, Some(e.to_string())),
            }
        } else {
            let Some(file) = a.source.take() else {
                return;
            };
            file
        };
        let size = a.item.file.size;
        let modified = a.item.file.modified;
        let count = a.count.clone();
        let expected = a.snapshot.clone();
        self.enqueue(uid.clone(), async move {
            let mut source = source;
            if let Some(snapshot) = expected
                && let Err(e) = snapshot.validate_file(&mut source).await
            {
                return Job::Done(uid, Err(e));
            }
            Job::Done(
                uid,
                tcp::upload(stream, source, fid, size, modified, count)
                    .await
                    .map(|_| None),
            )
        });
    }

    pub(crate) fn acknowledge_native_image(&mut self, addr: Addr, id: u64) {
        for active in self.pool.active.values_mut().filter(|a| {
            a.item.outgoing
                && a.item.addr == addr
                && a.item.packet == id
                && a.native.as_ref().is_some_and(|n| n.digest.is_some())
        }) {
            if !active.item.image_acknowledged {
                active.item.image_acknowledged = true;
                if active.item.stage == Stage::Waiting {
                    (self.emit)(Event::Transfer {
                        item: active.item.clone(),
                    });
                }
            }
        }
    }
    pub(crate) fn withdraw_direct(&mut self, addr: Addr, device: &str, document: &str, mine: bool) {
        let ids: Vec<_> = self
            .pool
            .active
            .values()
            .filter(|a| {
                a.item.addr == addr
                    && a.item.outgoing == mine
                    && a.created.elapsed() < Duration::from_secs(120)
                    && !self.room_files.contains_key(&a.item.uid)
                    && a.item.classic_document.as_deref() == Some(document)
                    && a.native
                        .as_ref()
                        .is_some_and(|n| n.device == device && n.digest.is_some())
            })
            .map(|a| a.item.uid.clone())
            .collect();
        for uid in ids {
            self.end(&uid, Stage::Cancelled, None);
        }
    }

    pub(crate) fn native_operation(&mut self, addr: Addr, task: u64, outgoing: bool, stage: Stage) {
        let ids: Vec<_> = self
            .pool
            .active
            .values()
            .filter(|a| {
                a.item.addr == addr
                    && a.item.outgoing == outgoing
                    && a.item.packet == task
                    && a.native.as_ref().is_some_and(|n| {
                        // Failed is a local enqueue error. Only direct transfers
                        // take remote cancel/reject controls from 1010/1011.
                        stage == Stage::Failed
                            || (n.share.is_none() && n.folder.is_none() && n.digest.is_none())
                    })
            })
            .map(|a| a.item.uid.clone())
            .collect();
        for uid in ids {
            self.end(&uid, stage, None)
        }
    }
    pub(crate) fn stop_native_files(&mut self, target: Option<Addr>) {
        self.pool
            .replay
            .retain(|a| target.is_some_and(|addr| addr != a.item.addr));
        let keys: Vec<_> = self
            .pool
            .active
            .values()
            .filter(|a| a.native.is_some() && target.is_none_or(|addr| a.item.addr == addr))
            .map(|a| a.item.uid.clone())
            .collect();
        for id in keys {
            if let Some(a) = self.pool.active.get_mut(&id)
                && a.item.outgoing
                && (a.item.group_share.as_ref().is_some_and(|s| s.durable)
                    || a.item.image_sent_without_download())
            {
                a.item.interrupted = true;
            }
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
        if item.outgoing
            && !item.folder
            && item.stage == Stage::Completed
            && item.group_share.as_ref().is_some_and(|s| s.repeated)
        {
            self.diagnostics.record(if item.resumed > 0 {
                Signal::ShareResumed
            } else {
                Signal::ShareRestarted
            });
        }
        self.diagnostics.record(match item.stage {
            Stage::Completed => Signal::FileCompleted,
            Stage::Rejected => Signal::FileRejected,
            Stage::Cancelled => Signal::FileCancelled,
            Stage::Expired => Signal::FileTimeout,
            _ => Signal::FileFailed,
        });
    }
    pub(super) fn signal_file(&self, item: &Transfer, n: &Native, op: Option<u8>) {
        if n.share.is_some() {
            return;
        }
        if let Some(task) = &n.folder {
            if let Some(op) = op
                && let Ok((service, _)) = self.native_endpoint(item.addr, &n.device, true)
            {
                let _ = service.file(
                    *item.addr.ip(),
                    &n.device,
                    None,
                    codec::folder_op(task, !item.outgoing, op),
                );
            }
            return;
        }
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
