//! A Classic group share is scoped to one member and a bounded retry window.
//! The wire request has no room ID. Never look up files by name or path.
use super::{Active, GroupFile, GroupShare, Pool, Stage, TTL, Transfer, classic};
use crate::nwt_codec::{
    group,
    share::{self, Attachment, Control},
};
use crate::{Action, Addr, Engine, Error, Event, Handle, Result, Signal, rooms};
use tokio::time::Instant;
use uuid::Uuid;

pub(super) fn ticket() -> u64 {
    (Uuid::new_v4().as_u128() as u64 & ((1 << 61) - 1)) | (1 << 61)
}

impl Pool {
    pub(crate) fn invalidate_shares(&mut self, revoked: impl Fn(&GroupShare) -> bool) {
        self.replay
            .retain(|a| a.item.group_share.as_deref().is_some_and(|s| !revoked(s)));
    }
    // Keep the original open file or immutable tree, never reopen an arbitrary path.
    pub(super) fn remember_share(&mut self, mut a: Active) {
        if self.replay.len() >= 64 {
            self.replay.pop_front();
        }
        a.item.group_share.as_mut().unwrap().repeated = true;
        a.item.done = 0;
        a.item.bps = 0;
        a.item.rate_kib = 0;
        a.item.paused = false;
        a.item.items_done = 0;
        a.item.resumed = 0;
        a.running = None;
        a.item.elapsed_ms = 0;
        a.count = crate::transfer::Counter::limited(self.bandwidth.select(true));
        a.count.set_items(a.item.items as usize);
        a.since = Instant::now();
        a.native.as_mut().unwrap().fid = 0;
        self.replay.push_back(a);
    }
}
impl Handle {
    /// Retry an invitation previously stored by the local journal.
    pub async fn retry_group(&self, item: Transfer) -> Result<()> {
        self.request(Action::RetryGroup {
            item: Box::new(item),
            to_direct: false,
        })
        .await
    }

    /// Explicitly change just one interrupted group share to a direct offer.
    pub async fn retry_group_as_direct(&self, item: Transfer) -> Result<()> {
        self.request(Action::RetryGroup {
            item: Box::new(item),
            to_direct: true,
        })
        .await
    }
}
impl Engine {
    fn rearm(&mut self, index: usize, to_direct: bool) -> Result<Transfer> {
        let a = &self.pool.replay[index];
        let link = a.item.group_share.as_ref().ok_or(Error::Inactive)?;
        if to_direct && (a.item.stage != Stage::Failed || a.item.folder || link.ticket.is_none()) {
            return Err(Error::Room("仅能单聊补发传输中断的原生群文件"));
        }
        let session = self.share_session(&link.room, &link.member)?;
        let addr = session.addr();
        let direct = to_direct || link.ticket.is_none();
        let (service, port) = if direct {
            self.native_endpoint(addr, &link.member, a.item.folder)?
        } else {
            session.file_endpoint(a.item.folder)?
        };
        if addr != a.item.addr
            || port != a.native.as_ref().unwrap().port
            || a.since.elapsed() >= TTL
            || !self.pool.has_capacity(1)
        {
            return Err(Error::Inactive);
        }
        // A repeated direct invitation must get a fresh task and FID so a
        // delayed 1011 for the interrupted task cannot reject the new one.
        let task = if direct {
            let id = ticket();
            if id == a.item.packet
                || self.pool.active.values().any(|other| {
                    other.item.addr == addr
                        && (other.item.packet == id
                            || other.native.as_ref().is_some_and(|n| n.fid == id))
                })
            {
                return Err(Error::Capacity);
            }
            let offer = crate::nwt_codec::Offer {
                task: id,
                fid: id,
                name: a.item.file.name.clone(),
                size: a.item.file.size,
                digest: None,
            };
            service.file(
                *addr.ip(),
                &link.member,
                Some(id),
                crate::nwt_codec::offer(&offer, a.item.file.modified),
            )?;
            Some(id)
        } else {
            None
        };
        service.hold(*addr.ip(), true);
        let mut a = self.pool.replay.remove(index).unwrap();
        a.item.stage = Stage::Waiting;
        if let Some(task) = task {
            // Retire this member's pull ticket only after the 1009 was
            // enqueued. Their old 5004 must never start a second stream.
            a.item.group_share.as_mut().unwrap().ticket = None;
            a.native.as_mut().unwrap().share = None;
            a.item.packet = task;
            a.native.as_mut().unwrap().fid = task;
        }
        a.since = Instant::now();
        let item = a.item.clone();
        let link = item.group_share.as_ref().unwrap();
        self.groups
            .files
            .insert(item.uid.clone(), (link.room.clone(), link.member.clone()));
        self.pool.active.insert(item.uid.clone(), a);
        (self.emit)(Event::Transfer { item: item.clone() });
        Ok(item)
    }

    pub(crate) fn retry_group(&mut self, old: Transfer, to_direct: bool) -> Result<()> {
        let link = old.group_share.as_ref().ok_or(Error::Inactive)?;
        if (to_direct && !old.outgoing)
            || (old.outgoing && link.durable)
            || self.pool.active.contains_key(&old.uid)
        {
            return Err(Error::Inactive);
        }
        if old.outgoing {
            // The journal card belongs to the first recipient. Resolve the requested
            // member from that UID's own retained source in rearm().
            let index = self
                .pool
                .replay
                .iter()
                .position(|a| {
                    a.item.uid == old.uid
                        && a.item.group_share.as_ref().is_some_and(|actual| {
                            actual.room == link.room && actual.post == link.post
                        })
                })
                .ok_or(Error::Room("原附件已失效，请重新选择发送"))?;
            let item = self.rearm(index, to_direct)?;
            let actual = item.group_share.as_ref().unwrap();
            let Some(id) = &actual.ticket else {
                return Ok(());
            };
            let offer = Attachment {
                id: id.clone(),
                name: item.file.name.clone(),
                size: item.file.size,
                folder: item.folder,
            };
            if let Err(e) = self
                .group_file_endpoint(item.addr, &actual.member, item.folder)?
                .0
                .file(
                    *item.addr.ip(),
                    &actual.member,
                    Some(item.packet),
                    group::message(&actual.room, item.packet, offer.part()),
                )
            {
                self.end(&item.uid, Stage::Failed, Some(e.to_string()));
                return Err(e);
            }
            return Ok(());
        }
        let session = self.share_session(&link.room, &link.member)?;
        let addr = session.addr();
        let ticket = link.ticket.as_ref().ok_or(Error::Inactive)?;
        let id = utalk_protocol::nwt::device_id(ticket.as_bytes()).ok_or(Error::Inactive)?;
        old.file.validate()?;
        let offer = Attachment {
            id,
            name: old.file.name,
            size: old.file.size,
            folder: old.folder,
        };
        if !self.can_receive_share(addr, &offer) {
            return Err(Error::Inactive);
        }
        let (_, port) = session
            .file_endpoint(offer.folder)
            .map_err(|_| Error::Inactive)?;
        let mut item = self.incoming_share(
            addr,
            link.member.clone(),
            port,
            offer,
            &link.room,
            &link.post,
        );
        let mut a = self.pool.active.remove(&item.uid).unwrap();
        item.uid = old.uid;
        item.group_share.as_mut().unwrap().repeated = true;
        item.classic_document = old.classic_document;
        a.item = item.clone();
        self.pool.active.insert(item.uid.clone(), a);
        self.groups
            .files
            .insert(item.uid.clone(), (link.room.clone(), link.member.clone()));
        (self.emit)(Event::Transfer { item });
        Ok(())
    }

    pub(super) fn attach_share(
        &mut self,
        item: &mut Transfer,
        device: String,
        port: u16,
        id: String,
        room: &str,
        post: &str,
    ) {
        if let Some(service) = self
            .discovery
            .native
            .as_ref()
            .and_then(|w| w.service(*item.addr.ip(), &device))
        {
            service.hold(*item.addr.ip(), true);
        }
        item.group_share = Some(Box::new(GroupShare {
            durable: false,
            auto_until: 0,
            plan: None,
            repeated: false,
            ticket: Some(id.clone()),
            room: room.into(),
            post: post.into(),
            member: device.clone(),
            resume_dir: None,
        }));
        let a = self.pool.active.get_mut(&item.uid).unwrap();
        a.item = item.clone();
        a.native = Some(classic::Native {
            retry: false,
            share: Some(id),
            device,
            port,
            digest: None,
            fid: 0,
            folder: (item.folder && !item.outgoing).then(|| Uuid::new_v4().simple().to_string()),
        });
    }
    pub(crate) fn member_file(
        &mut self,
        addr: Addr,
        device: String,
        file: &GroupFile,
        post: &rooms::Post,
    ) -> Result<Transfer> {
        let source = file.for_member();
        let mut item =
            self.queue_native(addr, device.clone(), source, classic::Destination::File)?;
        item.group_share = Some(Box::new(GroupShare {
            durable: false,
            auto_until: 0,
            plan: None,
            repeated: false,
            ticket: None,
            room: post.room.clone(),
            post: post.id.clone(),
            member: device,
            resume_dir: None,
        }));
        self.pool.active.get_mut(&item.uid).unwrap().item = item.clone();
        Ok(item)
    }
    pub(crate) fn group_share(
        &mut self,
        addr: Addr,
        device: String,
        attachment: &rooms::Attachment<GroupFile>,
        post: &rooms::Post,
        parts: &mut Vec<serde_json::Value>,
    ) -> Result<Transfer> {
        if !self.pool.has_capacity(1) {
            return Err(Error::Capacity);
        }
        let (meta, source, tree) = match attachment {
            rooms::Attachment::File(file) => {
                let source = file.for_member();
                (source.meta, Some((source.file, source.path)), None)
            }
            rooms::Attachment::Folder(folder) => (folder.meta.clone(), None, Some(folder)),
            _ => return Err(Error::File),
        };
        let (_, port) = self.group_file_endpoint(addr, &device, tree.is_some())?;
        let offer = Attachment {
            id: Uuid::new_v4().simple().to_string(),
            name: meta.name.clone(),
            size: meta.size,
            folder: tree.is_some(),
        };
        let packet = ticket();
        parts.push(offer.part());
        let mut item = self.invite(addr, packet, meta, source, None);
        if let Some(tree) = tree {
            item = self.mark_folder(item, Some(tree.clone()));
        }
        self.attach_share(&mut item, device, port, offer.id, &post.room, &post.id);
        Ok(item)
    }

    pub(crate) fn discard_unsent(&mut self, items: Vec<Transfer>) {
        for t in items {
            self.pool.active.remove(&t.uid);
            if !self
                .pool
                .active
                .values()
                .any(|a| a.item.addr == t.addr && a.native.is_some())
                && let Some(peer) = self.peers.get(&t.addr)
                && let Some(id) = peer
                    .0
                    .nwt_uid
                    .as_deref()
                    .or_else(|| peer.0.classic_group_uid())
                && let Some(service) = self
                    .discovery
                    .native
                    .as_ref()
                    .and_then(|n| n.service(*t.addr.ip(), id))
            {
                service.hold(*t.addr.ip(), false);
            }
        }
    }
    pub(crate) fn can_receive_share(&self, addr: Addr, offer: &Attachment) -> bool {
        self.pool.has_capacity(1) && !self.pending_share(addr, offer)
    }

    /// The offer is already waiting or downloading from this sender.
    pub(crate) fn pending_share(&self, addr: Addr, offer: &Attachment) -> bool {
        self.pool.active.values().any(|a| {
            !a.item.outgoing
                && a.item.addr == addr
                && a.native.as_ref().and_then(|n| n.share.as_ref()) == Some(&offer.id)
        })
    }
    pub(crate) fn incoming_share(
        &mut self,
        addr: Addr,
        device: String,
        port: u16,
        offer: Attachment,
        room: &str,
        post: &str,
    ) -> Transfer {
        let mut item = self.share_invitation(addr, &offer);
        self.attach_share(&mut item, device, port, offer.id, room, post);
        item
    }

    /// A 内网通 离线文件: the group attachment card, sent in a direct chat.
    /// It is pulled with 5004/5006 like one, over the direct endpoint.
    pub(crate) fn incoming_offline(
        &mut self,
        addr: Addr,
        device: String,
        port: u16,
        offer: Attachment,
    ) -> Transfer {
        let item = self.share_invitation(addr, &offer);
        if let Some(service) = self
            .discovery
            .native
            .as_ref()
            .and_then(|w| w.service(*addr.ip(), &device))
        {
            service.hold(*addr.ip(), true);
        }
        let a = self.pool.active.get_mut(&item.uid).unwrap();
        a.native = Some(classic::Native {
            retry: false,
            share: Some(offer.id),
            device,
            port,
            digest: None,
            fid: 0,
            folder: item.folder.then(|| Uuid::new_v4().simple().to_string()),
        });
        item
    }

    fn share_invitation(&mut self, addr: Addr, offer: &Attachment) -> Transfer {
        // Classic echoes REQ_ID as a small positive integer.
        let request = loop {
            let id = u64::from(Uuid::new_v4().as_fields().0 & 0x7fff_ffff);
            if id != 0 && !self.pool.active.values().any(|a| a.item.packet == id) {
                break id;
            }
        };
        let item = self.invite(addr, request, offer.meta(), None, None);
        if offer.folder {
            self.mark_folder(item, None)
        } else {
            item
        }
    }

    pub(crate) fn share_control(&mut self, addr: Addr, device: &str, control: Control) {
        let folder = match &control {
            Control::Request { channel, .. } => channel.is_some(),
            Control::File { .. } => false,
            Control::Folder { .. } => true,
            Control::Failure { folder, .. } => *folder,
        };
        if let Control::Request { id, .. } = &control
            && let Some(index) = self.pool.replay.iter().position(|a| {
                a.item.addr == addr
                    && a.item.folder == folder
                    && a.item
                        .group_share
                        .as_ref()
                        .is_some_and(|s| s.member == device && s.ticket.as_ref() == Some(id))
            })
            && self.rearm(index, false).is_err()
        {
            return;
        }
        let group = self.group_file_endpoint(addr, device, folder).ok();
        // Only a 离线文件 download has no room; uTalk never offers one.
        let direct = (!matches!(control, Control::Request { .. }))
            .then(|| self.native_endpoint(addr, device, folder).ok())
            .flatten();
        let Some(a) = self.pool.active.values().find(|a| {
            if a.item.folder != folder || a.item.addr != addr || a.detached {
                return false;
            }
            let endpoint = if self.groups.files.contains_key(&a.item.uid) {
                &group
            } else {
                &direct
            };
            let Some(n) = &a.native else {
                return false;
            };
            let Some(share) = &n.share else {
                return false;
            };
            if n.device != device || endpoint.as_ref().is_none_or(|(_, port)| n.port != *port) {
                return false;
            }
            match &control {
                Control::Request { id, .. } => {
                    a.item.outgoing && a.item.stage == Stage::Waiting && share == id && n.fid == 0
                }
                Control::File { request, .. }
                | Control::Folder { request, .. }
                | Control::Failure { request, .. } => {
                    !a.item.outgoing
                        && a.item.packet == *request
                        && (a.waiting_share.is_some() || a.waiting_folder.is_some())
                }
            }
        }) else {
            return;
        };
        let uid = a.item.uid.clone();
        match control {
            Control::Request {
                request,
                channel,
                resume,
                ..
            } => {
                let fid = ticket();
                if self
                    .pool
                    .active
                    .values()
                    .any(|a| a.native.as_ref().is_some_and(|n| n.fid == fid))
                {
                    return;
                }
                let response = match &channel {
                    Some(task) => share::folder_reply(request, task),
                    None => share::file_reply(request, fid, &a.item.file),
                };
                let Some((service, _)) = &group else {
                    return;
                };
                if service.file(*addr.ip(), device, None, response).is_err() {
                    return;
                }
                let n = self
                    .pool
                    .active
                    .get_mut(&uid)
                    .unwrap()
                    .native
                    .as_mut()
                    .unwrap();
                if let Some(task) = channel {
                    self.send_folder_stream(uid, task);
                } else {
                    n.fid = fid;
                    self.diagnostics.record(if resume {
                        Signal::ShareResumeRequested
                    } else {
                        Signal::ShareStartRequested
                    });
                }
            }
            Control::File {
                fid,
                size,
                modified,
                ..
            } if size == a.item.file.size => {
                let a = self.pool.active.get_mut(&uid).unwrap();
                a.item.file.modified = modified;
                if let Some(tx) = a.waiting_share.take() {
                    let _ = tx.send(fid);
                }
            }
            // The sender can open the data channel before its 5007 arrives.
            Control::Folder { channel, .. }
                if a.native.as_ref().unwrap().folder.as_ref() == Some(&channel) => {}
            _ => {
                let why = if self.groups.files.contains_key(&uid) {
                    "群附件已失效或下载信息不匹配"
                } else {
                    "离线文件已失效，或对方已取消"
                };
                self.end(&uid, Stage::Failed, Some(why.into()))
            }
        }
    }
}
