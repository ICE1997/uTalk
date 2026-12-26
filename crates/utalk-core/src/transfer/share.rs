//! A Classic group share lives only as long as its member's transfer.
//! The wire request has no room ID. Never look up files by name or path.
use super::*;
use crate::nwt_codec::{
    group,
    share::{self, Attachment, Control},
};

fn ticket() -> u64 {
    (Uuid::new_v4().as_u128() as u64 & ((1 << 61) - 1)) | (1 << 61)
}

impl Engine {
    fn attach_share(&mut self, item: &Transfer, device: String, port: u16, id: String) {
        if let Some(service) = self
            .native
            .as_ref()
            .and_then(|w| w.service(*item.addr.ip(), &device))
        {
            service.hold(*item.addr.ip(), true);
        }
        self.pool.active.get_mut(&item.uid).unwrap().native = Some(native::Native {
            share: Some(id),
            device,
            port,
            digest: None,
            fid: 0,
            folder: (item.folder && !item.outgoing).then(|| Uuid::new_v4().simple().to_string()),
        });
    }
    pub(crate) async fn group_share(
        &mut self,
        addr: Addr,
        device: String,
        path: PathBuf,
        tree: Option<&Folder>,
        room: &str,
    ) -> Result<Transfer> {
        if !self.pool.has_capacity(1) {
            return Err(Error::Capacity);
        }
        let (meta, source) = if let Some(folder) = tree {
            (folder.meta.clone(), None)
        } else {
            let source = Source::open(path, false).await?;
            (source.meta, Some((source.file, source.path)))
        };
        let (service, port) = self.native_endpoint(addr, &device, tree.is_some())?;
        let offer = Attachment {
            id: Uuid::new_v4().simple().to_string(),
            name: meta.name.clone(),
            size: meta.size,
            folder: tree.is_some(),
        };
        let packet = ticket();
        service.file(
            *addr.ip(),
            &device,
            Some(packet),
            group::message(room, packet, offer.part()),
        )?;
        let mut item = self.invite(addr, packet, meta, source, None);
        if let Some(tree) = tree {
            item = self.mark_folder(item, Some(tree.clone()));
        }
        self.attach_share(&item, device, port, offer.id);
        Ok(item)
    }

    pub(crate) fn share_port(&self, addr: Addr, device: &str, offer: &Attachment) -> Option<u16> {
        if !self.pool.has_capacity(1)
            || self.pool.active.values().any(|a| {
                !a.item.outgoing
                    && a.item.addr == addr
                    && a.native.as_ref().and_then(|n| n.share.as_ref()) == Some(&offer.id)
            })
        {
            return None;
        }
        self.native_endpoint(addr, device, offer.folder)
            .ok()
            .map(|(_, port)| port)
    }
    pub(crate) fn incoming_share(
        &mut self,
        addr: Addr,
        device: String,
        port: u16,
        offer: Attachment,
    ) -> Transfer {
        // Classic echoes REQ_ID as a small positive integer.
        let request = loop {
            let id = u64::from(Uuid::new_v4().as_fields().0 & 0x7fff_ffff);
            if id != 0 && !self.pool.active.values().any(|a| a.item.packet == id) {
                break id;
            }
        };
        let mut item = self.invite(addr, request, offer.meta(), None, None);
        if offer.folder {
            item = self.mark_folder(item, None);
        }
        self.attach_share(&item, device, port, offer.id);
        item
    }

    pub(crate) fn share_control(&mut self, addr: Addr, device: &str, control: Control) {
        let folder = match &control {
            Control::Request { channel, .. } => channel.is_some(),
            Control::File { .. } => false,
            Control::Folder { .. } => true,
            Control::Failure { folder, .. } => *folder,
        };
        let Ok((service, port)) = self.native_endpoint(addr, device, folder) else {
            return;
        };
        let Some(a) = self.pool.active.values().find(|a| {
            if a.item.folder != folder
                || a.item.addr != addr
                || a.detached
                || !self.room_files.contains_key(&a.item.uid)
            {
                return false;
            }
            let Some(n) = &a.native else {
                return false;
            };
            let Some(share) = &n.share else {
                return false;
            };
            if n.device != device || n.port != port {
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
                request, channel, ..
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
            _ => self.end(
                &uid,
                Stage::Failed,
                Some("群附件已失效或下载信息不匹配".into()),
            ),
        }
    }
}
