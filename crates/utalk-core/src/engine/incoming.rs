//! IPMsg packet handling. A packet is admitted to a session before its
//! application payload can change presence, files or the conversation.
use super::*;

impl Engine {
    pub(crate) fn update(&mut self, peer: Peer) {
        if let Some(uid) = &peer.nwt_uid
            && let Some(addr) = self.peers.values().find_map(|(p, _)| {
                (p.addr != peer.addr
                    && p.nwt_uid.as_ref() == Some(uid)
                    && (p.discovery_only || !peer.discovery_only))
                    .then_some(p.addr)
            })
        {
            self.offline(addr);
        }
        if peer.fingerprint.is_some()
            && let Some(addr) = self.peers.values().find_map(|(p, _)| {
                (p.addr != peer.addr && p.fingerprint == peer.fingerprint).then_some(p.addr)
            })
        {
            self.offline(addr);
        }
        if self.peers.get(&peer.addr).is_some_and(|(old, _)| {
            // An IPMsg introduction can add files to an existing ENet chat.
            // Do not terminate pending native receipts on this same-device upgrade.
            let upgrade = old.discovery_only
                && old.native_chat
                && peer.native_chat
                && old.nwt_uid.is_some()
                && old.nwt_uid == peer.nwt_uid;
            (!upgrade && (old.user != peer.user || old.host != peer.host))
                || (old.nwt_uid.is_some() && peer.nwt_uid.is_some() && old.nwt_uid != peer.nwt_uid)
                || old.node != peer.node
                || old.fingerprint != peer.fingerprint
                || old.changed != peer.changed
        }) {
            self.offline(peer.addr);
            self.seen.retain(|(a, _), _| *a != peer.addr);
        }
        let changed = self.peers.get(&peer.addr).is_none_or(|(p, _)| p != &peer);
        self.peers.insert(peer.addr, (peer.clone(), Instant::now()));
        if changed {
            if peer.changed {
                (self.emit)(Event::Warning {
                    detail: format!("{} 的身份已变化，已暂停收发，请核对设备指纹。", peer.nick),
                });
            }
            (self.emit)(Event::Online { peer })
        }
    }
    pub(crate) fn offline(&mut self, addr: Addr) {
        self.classic_lost(Some(addr));
        self.stop_native_files(Some(addr));
        self.forget_group_peer(addr);
        self.peer_left(addr);
        if let Some((_, last)) = self.peers.remove(&addr) {
            let last_seen = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .saturating_sub(last.elapsed())
                .as_millis() as i64;
            (self.emit)(Event::Offline { addr, last_seen })
        }
        self.receipts.offline(addr, &self.emit);
    }

    fn rejects_plaintext(&self, addr: Addr, p: &Packet) -> bool {
        !matches!(p.body, Body::Online { .. } | Body::Exit)
            && (self.policy.require_secure
                || self
                    .peers
                    .get(&addr)
                    .is_some_and(|(peer, _)| peer.changed || peer.fingerprint.is_some())
                || self
                    .policy
                    .blocked
                    .iter()
                    .chain(&self.policy.trusted)
                    .any(|b| b.addr == addr || (b.user == p.user && b.host == p.host)))
    }

    pub(crate) async fn receive(
        &mut self,
        addr: Addr,
        p: Packet,
        authenticated: bool,
    ) -> Result<()> {
        if !authenticated && self.rejects_plaintext(addr, &p) {
            return Ok(());
        }
        if !self.peers.contains_key(&addr) && self.peers.len() >= MAX_PEERS {
            return Ok(());
        }
        let id = p.id;
        match p.body {
            Body::Space { data, file } => {
                if self.peers.get(&addr).is_some_and(|(peer, _)| {
                    peer.user == p.user && peer.host == p.host && peer.node.is_some()
                }) {
                    self.receive_space(addr, id, data, file).await?;
                }
            }
            Body::Online { .. } => self.introduction(addr, p).await?,
            Body::GetFile { .. } => {}
            Body::RejectFile { packet, file } => {
                if self.peers.get(&addr).is_some_and(|(peer, _)| {
                    peer.client == Client::Nwt && peer.user == p.user && peer.host == p.host
                }) {
                    self.reject_offer(addr, packet, Some(file));
                }
            }
            Body::Release(packet) => {
                if self
                    .peers
                    .get(&addr)
                    .is_some_and(|(peer, _)| peer.user == p.user && peer.host == p.host)
                {
                    self.reject_offer(addr, packet, None);
                }
            }
            Body::Exit => {
                if let Some((known, last)) = self.peers.get_mut(&addr)
                    && !known.discovery_only
                    && known.user == p.user
                    && known.host == p.host
                {
                    *last = Instant::now();
                    self.legacy_departure(addr);
                }
            }
            Body::Text { .. } | Body::Reply { .. } | Body::Files { .. } => {
                self.incoming_message(addr, p, authenticated).await?;
            }
            Body::Ack(acked) => {
                if self.receipts.acknowledge_udp(addr, acked) {
                    if let Some((_, last)) = self.peers.get_mut(&addr) {
                        *last = Instant::now()
                    }
                    (self.emit)(Event::Delivered { addr, id: acked });
                }
            }
        }
        Ok(())
    }

    fn reject_offer(&mut self, addr: Addr, packet: u64, file: Option<u32>) {
        self.terminate_legacy(
            |t| {
                t.outgoing
                    && t.stage != Stage::Queued
                    && t.addr == addr
                    && t.packet == packet
                    && file.is_none_or(|id| id == t.file.id)
            },
            Stage::Rejected,
        );
    }

    async fn introduction(&mut self, addr: Addr, p: Packet) -> Result<()> {
        let Body::Online { kind, nick, group } = p.body else {
            return Err(Error::Inactive);
        };
        let sync = p.node.is_some()
            && (kind == Presence::Entry
                || self
                    .peers
                    .get(&addr)
                    .is_none_or(|(old, _)| old.node != p.node));
        let mut peer = Peer {
            addr,
            nick,
            user: p.user,
            host: p.host,
            group,
            client: p.client,
            charset: p.charset,
            clipboard: p.clipboard,
            replies: p.replies,
            folders: self.identity.is_some() && p.folders,
            resume: self.identity.is_some() && p.resume,
            node: p.node,
            fingerprint: if self.identity.is_some() {
                p.fingerprint
            } else {
                None
            },
            changed: false,
            discovery_only: false,
            nwt_uid: p.nwt_uid,
            native_profile: false,
            native_info: Default::default(),
            native_chat: false,
            native_file_port: None,
            nwt_thread: false,
        };
        self.merge_nwt(&mut peer);
        if self.policy.blocked(&peer) {
            self.offline(addr);
            return Ok(());
        }
        peer.changed = self.policy.changed(&peer);
        let sync = sync && !peer.changed;
        self.update(peer);
        if kind == Presence::Entry {
            let (_, bytes) = self.packet(&self.online(Presence::Answer), Charset::Gbk)?;
            self.ipmsg()?.send_to(&bytes, addr).await?;
        }
        if sync {
            self.probe_group_peer(addr).await;
            self.sync_rooms(addr).await;
        }
        Ok(())
    }

    fn observe_sender(
        &mut self,
        addr: Addr,
        user: String,
        host: String,
        client: Client,
        charset: Charset,
    ) {
        if let Some((known, last)) = self.peers.get_mut(&addr)
            && known.user == user
            && known.host == host
        {
            *last = Instant::now()
        } else {
            self.update(Peer {
                addr,
                nick: user.clone(),
                user,
                host,
                group: String::new(),
                client,
                charset,
                clipboard: false,
                replies: false,
                folders: false,
                resume: false,
                node: None,
                fingerprint: None,
                changed: false,
                discovery_only: false,
                nwt_uid: None,
                native_profile: false,
                native_info: Default::default(),
                native_chat: false,
                native_file_port: None,
                nwt_thread: false,
            });
        }
    }

    async fn incoming_message(&mut self, addr: Addr, p: Packet, authenticated: bool) -> Result<()> {
        let id = p.id;
        let mut reply = None;
        let (content, receipt, files) = match p.body {
            Body::Reply {
                content,
                receipt,
                quote,
            } => {
                let text = if self.peers.get(&addr).is_some_and(|(peer, _)| {
                    peer.replies && peer.user == p.user && peer.host == p.host
                }) {
                    reply = Some(quote);
                    content
                } else {
                    quote.plain(&content)
                };
                (text, receipt, vec![])
            }
            Body::Text { content, receipt } => (content, receipt, vec![]),
            Body::Files {
                content,
                receipt,
                files,
            } => (content, receipt, files),
            _ => return Err(Error::Inactive),
        };
        self.observe_sender(addr, p.user, p.host, p.client, p.charset);
        if !self.seen.contains_key(&(addr, id)) {
            if self.seen.len() >= 16_384 {
                return Err(Error::Full);
            }
            if !files.is_empty()
                && (!self.pool.can_add(files.len()) || files.iter().any(|f| f.size == 0))
            {
                let (_, bytes) = self.packet(&Body::Release(id), Charset::Gbk)?;
                self.transmit(addr, None, &bytes).await?;
                return Ok(());
            }
            self.seen.insert((addr, id), Instant::now());
            let folder = authenticated
                && files.len() == 1
                && !files[0].image
                && content == transfer::FOLDER_MARKER
                && self.peers[&addr].0.folders;
            if let Some(quote) = reply {
                (self.emit)(Event::Reply {
                    document: None,
                    addr,
                    id,
                    text: content,
                    quote,
                    outgoing: false,
                });
            } else if !folder && !content.is_empty() {
                (self.emit)(Event::Incoming {
                    segment: 0,
                    document: None,
                    addr,
                    id,
                    text: content,
                });
            }
            for file in files {
                let mut item = self.invite(addr, id, file, None, None);
                if folder {
                    item = self.mark_folder(item, None)
                }
                (self.emit)(Event::Transfer { item });
            }
        }
        // A lost receipt causes retransmission. ACK every copy, display only once.
        if receipt && !authenticated {
            let (_, bytes) = self.packet(&Body::Ack(id), Charset::Gbk)?;
            self.ipmsg()?.send_to(&bytes, addr).await?;
        }
        Ok(())
    }
}
