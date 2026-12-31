//! IPMsg packet handling. A packet is admitted to a session before its
//! application payload can change presence, files or the conversation.
use crate::{Addr, Engine, Error, Event, MAX_PEERS, Peer, Result, Stage, transfer};
use tokio::time::Instant;
use utalk_protocol::{Body, Charset, Client, Packet, Presence};

impl Engine {
    pub(crate) async fn receive(
        &mut self,
        addr: Addr,
        p: Packet,
        authenticated: bool,
    ) -> Result<()> {
        if !authenticated
            && self
                .security
                .rejects_plaintext(addr, self.peers.get(&addr).map(|e| &e.0), &p)
        {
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
            Body::Reverse {
                packet,
                file,
                ticket,
            } if !authenticated => self.dial_back(addr, &p.user, &p.host, packet, file, ticket),
            Body::Reverse { .. } => {}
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
                if self.messaging.receipts.acknowledge_udp(addr, acked) {
                    self.peers.touch(addr);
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
            folders: self.security.identity.is_some() && p.folders,
            resume: self.security.identity.is_some() && p.resume,
            reverse: self.security.identity.is_some() && p.reverse,
            room_folders: self.security.identity.is_some() && p.room_folders,
            node: p.node,
            fingerprint: if self.security.identity.is_some() {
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
        if self.security.policy.blocked(&peer) {
            self.offline(addr);
            return Ok(());
        }
        peer.changed = self.security.policy.changed(&peer);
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
                reverse: false,
                room_folders: false,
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
        if self.messaging.is_new(addr, id) {
            if self.messaging.full() {
                return Err(Error::Full);
            }
            if !files.is_empty()
                && (!self.pool.can_add(files.len()) || files.iter().any(|f| f.size == 0))
            {
                let (_, bytes) = self.packet(&Body::Release(id), Charset::Gbk)?;
                self.transmit(addr, None, &bytes).await?;
                return Ok(());
            }
            self.messaging.remember(addr, id);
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
