//! Create outgoing offers only after resolving the live endpoint.
use super::{Destination, Native, Prepared, packet_id};
use crate::{
    Action, Addr, Direct, Engine, Error, Event, Handle, Peer, Result, nwt_codec as codec,
    nwt_streams as tcp, nwt_text,
    transfer::{GroupFile, Source, Transfer, Upload},
};
use std::path::PathBuf;
use uuid::Uuid;

impl Handle {
    /// Fetch a waiting native image without asking. `scope`, when given, must
    /// match the sending device or group, so a rule granted to one source is
    /// not used by another; `None` is the default rule for any source.
    pub async fn receive_image(
        &self,
        uid: String,
        scope: Option<String>,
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
                    Direct::NativeRich {
                        device,
                        parts: vec![
                            Prepared::Text(text, None),
                            Prepared::Image(Box::new(source), digest.ok_or(Error::File)?),
                        ],
                    }
                } else {
                    Direct::NativeOffer {
                        device,
                        source: Box::new(source),
                        digest,
                    }
                }
            } else if peer.fingerprint.is_some() && caption.is_none() && self.files_enabled() {
                Direct::Offer {
                    user: peer.user.clone(),
                    host: peer.host.clone(),
                    source: Box::new(source),
                }
            } else {
                return Err(Error::Offline);
            };
        self.expecting(peer.fingerprint.clone())
            .direct(peer.addr, action)
            .await
    }

    pub async fn offer_for(&self, peer: &Peer, path: PathBuf, image: bool) -> Result<String> {
        let handle = self.expecting(peer.fingerprint.clone());
        if peer.native_file_port.is_some() {
            let device = peer.nwt_uid.clone().ok_or(Error::Offline)?;
            let mut source = Source::open(path, image).await?;
            let uid = source.uid;
            let digest = if image {
                Some(tcp::image_digest(&mut source.file, source.meta.size).await?)
            } else {
                None
            };
            handle
                .direct(
                    peer.addr,
                    Direct::NativeOffer {
                        device,
                        source: Box::new(source),
                        digest,
                    },
                )
                .await?;
            Ok(uid.to_string())
        } else if peer.discovery_only {
            Err(Error::Offline)
        } else {
            handle
                .offer(peer.addr, peer.user.clone(), peer.host.clone(), path, image)
                .await
        }
    }
}

impl Engine {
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
        let item = self.queue_native(addr, device, source, Destination::File)?;
        (self.emit)(Event::Transfer { item });
        Ok(())
    }
    pub(crate) fn group_image(
        &mut self,
        addr: Addr,
        device: String,
        file: &GroupFile,
        parts: &mut Vec<serde_json::Value>,
    ) -> Result<Transfer> {
        self.queue_native(
            addr,
            device,
            file.for_member(),
            Destination::GroupImage {
                digest: file.image_digest()?,
                parts,
            },
        )
    }
    pub(in crate::transfer) fn queue_native(
        &mut self,
        addr: Addr,
        device: String,
        source: Source<impl Into<Upload>>,
        destination: Destination<'_>,
    ) -> Result<Transfer> {
        if !self.pool.has_capacity(1) {
            return Err(Error::Capacity);
        }
        let ((service, port), task, image) = match destination {
            Destination::File => (self.native_route(addr, &device)?, packet_id(), None),
            Destination::DirectImage {
                receipt_id,
                digest,
                parts,
            } => {
                let route = self.native_route(addr, &device)?;
                if !self.peers[&addr].0.native_chat {
                    return Err(Error::Offline);
                }
                (route, receipt_id, Some((parts, digest)))
            }
            Destination::GroupImage { digest, parts } => (
                self.group_file_endpoint(addr, &device, false)?,
                packet_id(),
                Some((parts, digest)),
            ),
        };
        let digest = image.as_ref().map(|(_, digest)| *digest);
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
        if let Some((parts, digest)) = image {
            parts.push(serde_json::json!({"img":{"t":"feihu","v":format!("{}|{}",fid,hex::encode(digest))}}));
        } else {
            let offer = codec::Offer {
                task,
                fid,
                name: source.meta.name.clone(),
                size: source.meta.size,
                digest: None,
            };
            service.file(
                *addr.ip(),
                &device,
                Some(task),
                codec::offer(&offer, source.meta.modified),
            )?;
        }
        service.hold(*addr.ip(), true);
        let item = self.invite_with_id(
            source.uid,
            addr,
            task,
            source.meta,
            Some((source.file.into(), source.path)),
            None,
        );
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
}
