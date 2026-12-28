//! Local card updates, session-bound avatar retrieval and remote profile changes.
use crate::{
    Action, Addr, Engine, Error, Event, Handle, NativeInfo, OwnCard, Result, Signal,
    classic::streams as tcp,
};
use std::{net::Ipv4Addr, sync::Arc};
use tokio::sync::oneshot;
use uuid::Uuid;

#[derive(PartialEq)]
pub(crate) struct AvatarSource {
    bind: Ipv4Addr,
    address: Addr,
    fid: u64,
    digest: [u8; 16],
}

impl Handle {
    pub async fn update_card(
        &self,
        status: u8,
        signature: String,
        png: Option<Vec<u8>>,
    ) -> Result<()> {
        use md5::{Digest, Md5};
        if status > 3 || signature.chars().count() > 128 || signature.chars().any(char::is_control)
        {
            return Err(Error::File);
        }
        let image = if let Some(bytes) = png {
            if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.len() > 512 * 1024 {
                return Err(Error::File);
            }
            let fid = ((Uuid::new_v4().as_u128() as u64) & ((1 << 60) - 1)) | (1 << 60);
            Some((fid, Md5::digest(&bytes).into(), Arc::new(bytes)))
        } else {
            None
        };
        self.request(Action::Profile(OwnCard {
            signature,
            status,
            image,
            // The engine keeps the transfer setting; see `set_card`.
            active_send: false,
        }))
        .await
    }

    /// Only the live session supplies the image ID, digest and TCP port.
    pub async fn native_avatar(&self, addr: Addr, device: &str) -> Result<Vec<u8>> {
        let resolve = || async {
            let (tx, rx) = oneshot::channel();
            self.request(Action::NativeAvatar(addr, device.to_owned(), tx))
                .await?;
            rx.await.map_err(|_| Error::Closed)
        };
        let source = resolve().await?;
        let image = tcp::avatar(source.bind, source.address, source.fid, source.digest).await?;
        if resolve().await? != source {
            return Err(Error::Inactive);
        }
        Ok(image)
    }
}

impl Engine {
    pub(crate) fn set_card(&mut self, mut card: OwnCard) -> Result<()> {
        card.active_send = self.pool.active_send();
        if let Some(worker) = self
            .discovery
            .native
            .as_ref()
            .and_then(|n| n.worker.as_ref())
        {
            worker.profile(card.clone(), self.cfg.department.clone())?;
        }
        self.discovery.card = card;
        Ok(())
    }
    pub(crate) fn change_department(&mut self, department: Option<String>) -> Result<()> {
        if let Some(value) = department.filter(|s| *s != self.cfg.department) {
            if let Some(worker) = self
                .discovery
                .native
                .as_ref()
                .and_then(|n| n.worker.as_ref())
            {
                worker.profile(self.discovery.card.clone(), value.clone())?;
            }
            self.cfg.department = value;
        }
        Ok(())
    }

    pub(crate) fn avatar_source(&self, addr: Addr, device: &str) -> Result<AvatarSource> {
        let (_, port) = self.native_route(addr, device)?;
        let (fid, digest) = self.peers[&addr]
            .0
            .native_info
            .avatar
            .ok_or(Error::Inactive)?;
        Ok(AvatarSource {
            bind: *self.cfg.bind.ip(),
            address: Addr::new(*addr.ip(), port),
            fid,
            digest,
        })
    }
}

pub(super) struct RemoteProfile {
    pub(super) name: String,
    pub(super) department: String,
    pub(super) info: NativeInfo,
    pub(super) chat: bool,
    pub(super) port: Option<u16>,
}

impl Engine {
    // The session has already matched this peer to its live device. Companion
    // profiles may only update group endpoints on an encrypted conversation.
    pub(super) fn apply_profile(
        &mut self,
        addr: Addr,
        uid: &str,
        companion: bool,
        profile: RemoteProfile,
    ) {
        let RemoteProfile {
            name,
            department,
            mut info,
            chat,
            port,
        } = profile;
        if name.trim().is_empty()
            || name.chars().count() > 64
            || name.chars().any(char::is_control)
            || (!department.is_empty()
                && (department.split('/').count() > 3
                    || department.chars().any(char::is_control)
                    || department
                        .split('/')
                        .any(|s| s.trim().is_empty() || s.chars().count() > 32)))
        {
            return;
        }
        let Some((peer, _)) = self.peers.get_mut(&addr) else {
            return;
        };
        // A new endpoint invalidates any requests bound to the old one.
        let port = port.filter(|_| {
            self.discovery
                .native
                .as_ref()
                .is_some_and(|n| n.listener.is_some())
        });
        let group_change = (info.groups && chat) != peer.classic_group_uid().is_some();
        if self
            .discovery
            .native
            .as_ref()
            .is_none_or(|n| n.listener.is_none())
        {
            info.folder_port = None;
        }
        let changed_port;
        if companion {
            let groups = info.groups && chat;
            let group_port = port.filter(|_| groups);
            let group_folder_port = info.folder_port.filter(|_| groups);
            let current = &mut peer.native_info;
            changed_port = (current.group_port.is_some() && current.group_port != group_port)
                || (current.group_folder_port.is_some()
                    && current.group_folder_port != group_folder_port);
            if group_change
                || current.group_port != group_port
                || current.group_folder_port != group_folder_port
            {
                current.groups = groups;
                current.group_port = group_port;
                current.group_folder_port = group_folder_port;
                (self.emit)(Event::Online { peer: peer.clone() });
            }
        } else if !peer.native_profile
            || peer.nick != name
            || peer.native_info != info
            || peer.group != department
            || peer.native_chat != chat
            || peer.native_file_port != port
        {
            changed_port = (peer.native_file_port.is_some() && peer.native_file_port != port)
                || (peer.native_info.folder_port.is_some()
                    && peer.native_info.folder_port != info.folder_port);
            if peer.native_profile
                && (peer.nick != name || peer.group != department || peer.native_info != info)
            {
                self.diagnostics.record(Signal::ProfileUpdated)
            }
            peer.native_info = info;
            peer.nick = name;
            peer.group = department;
            peer.native_profile = true;
            peer.native_chat = chat;
            peer.native_file_port = port;
            (self.emit)(Event::Online { peer: peer.clone() });
        } else {
            return;
        }
        if group_change {
            if chat && peer.native_info.groups {
                self.classic_connected(uid)
            } else {
                self.classic_lost(Some(addr))
            }
        }
        if changed_port {
            self.stop_native_files(Some(addr))
        }
    }
}
