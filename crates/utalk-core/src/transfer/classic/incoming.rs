//! Reconcile native invitations with active tasks and publish ordered events.
use super::Native;
use crate::{Addr, Engine, Error, Event, Result, Signal, Stage, Transfer, nwt_codec as codec};
use std::path::PathBuf;
use utalk_domain::NativeImage;
use uuid::Uuid;

impl Engine {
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
        at: Option<i64>,
    ) {
        use codec::Part;
        let mut images = 0;
        let mut conflict = false;
        let mut shares = vec![];
        for part in &parts {
            match part {
                Part::Image(offer) => {
                    images += 1;
                    conflict |= self.active_native_id(addr, offer);
                }
                // A 离线文件 is pulled from the file or folder endpoint.
                // 内网通 replays its queue on every new session: a card still
                // pending here is acknowledged again, not offered twice.
                Part::Share(offer) if !self.pending_share(addr, offer) => {
                    shares.push(
                        self.native_endpoint(addr, device, offer.folder)
                            .ok()
                            .map(|(_, p)| p),
                    );
                }
                Part::Share(_) => {}
                Part::Text(_) => {}
            }
        }
        let port = if images > 0 {
            self.native_route(addr, device).ok().map(|(_, p)| p)
        } else {
            None
        };
        let files = images + shares.len();
        let admissible = files == 0
            || (!conflict
                && (images == 0 || port.is_some())
                && shares.iter().all(Option::is_some)
                && self.pool.has_capacity(files));
        let mut shares = shares.into_iter().flatten();
        let Some(native) = self.discovery.native.as_mut() else {
            return;
        };
        // Image retransmissions can regenerate the JSON UUID while reusing
        // the transfer IDs. Keep the existing whole-offer receipt identity.
        let admitted = if let Some(doc) = document.as_ref().filter(|_| files == 0) {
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
                    Part::Share(offer) if self.pending_share(addr, &offer) => {}
                    Part::Share(offer) => {
                        let port = shares.next().expect("preflighted share");
                        let mut item = self.incoming_offline(addr, device.to_owned(), port, offer);
                        if let Some(doc) = &document {
                            self.bind_classic_document(&mut item, doc);
                        }
                        (self.emit)(Event::Transfer { item });
                    }
                    Part::Text(text) => (self.emit)(match at {
                        Some(at) => Event::Replayed {
                            addr,
                            id,
                            text,
                            segment: index as u16,
                            document: document.clone(),
                            at,
                        },
                        None => Event::Incoming {
                            addr,
                            id,
                            text,
                            segment: index as u16,
                            document: document.clone(),
                        },
                    }),
                    Part::Image(offer) => {
                        let image = offer.digest.map(|d| NativeImage::new(device, offer.fid, d));
                        let mut item = self.native_item(
                            addr,
                            device.to_owned(),
                            port.expect("preflighted image"),
                            offer,
                        );
                        if let Some(doc) = &document {
                            self.bind_classic_document(&mut item, doc);
                        }
                        // Only a direct image keeps what 重新接收 needs.
                        item.native_image = image;
                        self.pool
                            .active
                            .get_mut(&item.uid)
                            .unwrap()
                            .item
                            .native_image = item.native_image.clone();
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
            .discovery
            .native
            .as_ref()
            .and_then(|n| n.service(*addr.ip(), device))
        {
            w.ack(*addr.ip(), device, id);
        }
    }

    /// A 密聊 message is shown once and never stored, so its pictures are
    /// not fetched: each shows as [图片].
    pub(crate) fn receive_secret(
        &mut self,
        addr: Addr,
        device: &str,
        id: u64,
        parts: Vec<codec::Part>,
    ) {
        use codec::Part;
        let Some(native) = self.discovery.native.as_mut() else {
            return;
        };
        let first = native.recent.accept(device, id, &parts, true) == Some(true);
        let text: String = parts
            .iter()
            .filter_map(|part| match part {
                Part::Text(text) => Some(text.as_str()),
                Part::Image(_) => Some("[图片]"),
                _ => None,
            })
            .collect();
        if first && !text.trim().is_empty() {
            (self.emit)(Event::Secret { addr, text });
        }
        if let Some(w) = native.service(*addr.ip(), device) {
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
        let Some(native) = self.discovery.native.as_mut() else {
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
        self.native_item_with_id(Uuid::new_v4(), addr, device, port, offer)
    }

    fn native_item_with_id(
        &mut self,
        uid: Uuid,
        addr: Addr,
        device: String,
        port: u16,
        offer: codec::Offer,
    ) -> Transfer {
        let file = offer.meta();
        let codec::Offer {
            task, fid, digest, ..
        } = offer;
        let item = self.invite_with_id(uid, addr, task, file, None, None);
        if let Some(w) = self
            .discovery
            .native
            .as_ref()
            .and_then(|n| n.service(*addr.ip(), &device))
        {
            w.hold(*addr.ip(), true);
        }
        self.pool.active.get_mut(&item.uid).unwrap().native = Some(Native {
            retry: false,
            share: None,
            folder: None,
            device,
            port,
            fid,
            digest,
        });
        item
    }

    pub(crate) async fn auto_image(
        &mut self,
        uid: String,
        scope: Option<String>,
        dir: PathBuf,
        limit: u64,
    ) -> Result<()> {
        let a = self.pool.active.get(&uid).ok_or(Error::Inactive)?;
        if a.item.outgoing
            || !a.item.file.image
            || a.item.stage != Stage::Waiting
            || !(1..=16 * 1024 * 1024).contains(&limit)
        {
            return Err(Error::Inactive);
        }
        let Some(n) = a.native.clone() else {
            // An IPMsg clipboard image, as uTalk and IPMsg send a pasted
            // picture: rules are kept per 内网通 device or group only.
            if scope.is_some()
                || a.item.group_share.is_some()
                || a.item.file.size > limit
                || !picture_name(&a.item.file.name)
            {
                return Err(Error::Inactive);
            }
            return self
                .accept_file(crate::transfer::Acceptance {
                    uid,
                    dir,
                    name: None,
                    policy: crate::transfer::Conflict::Rename,
                    checked: None,
                })
                .await;
        };
        let identity = self
            .groups
            .files
            .get(&uid)
            .map(|(room, _)| room)
            .unwrap_or(&n.device);
        if scope.is_some_and(|scope| &scope != identity) || n.digest.is_none() || n.share.is_some()
        {
            return Err(Error::Inactive);
        }
        self.accept_native(uid, dir, None, n, Some(limit))
    }

    /// 重新接收: pull a failed direct 内网通 image again by its original
    /// file ID from the sender's current file port. 内网通 keeps serving the
    /// images it sent until its process restarts.
    pub(crate) fn retry_native_image(&mut self, old: Transfer, dir: PathBuf) -> Result<()> {
        let device = retryable(&old)?.device.clone();
        let (_, port) = self.native_route(old.addr, &device)?;
        self.receive_again(old, port, dir)
    }

    /// Reuse the transfer UID so the journal updates the original card.
    pub(in crate::transfer) fn receive_again(
        &mut self,
        mut old: Transfer,
        port: u16,
        dir: PathBuf,
    ) -> Result<()> {
        let image = retryable(&old)?.clone();
        let (fid, digest) = image.parts().ok_or(NOT_RETRYABLE)?;
        let uid = Uuid::parse_str(&old.uid).map_err(|_| NOT_RETRYABLE)?;
        if self.pool.active.contains_key(&old.uid) || self.groups.files.contains_key(&old.uid) {
            return Err(Error::Inactive);
        }
        let offer = codec::Offer {
            task: old.packet,
            fid,
            name: format!("图片-{fid}.png"),
            size: 0,
            digest: Some(digest),
        };
        if self.active_native_id(old.addr, &offer) {
            return Err(Error::Room("该图片正在接收"));
        }
        if !self.pool.has_capacity(1) {
            return Err(Error::Capacity);
        }
        let item = self.native_item_with_id(uid, old.addr, image.device.clone(), port, offer);
        let a = self.pool.active.get_mut(&item.uid).unwrap();
        a.item.classic_document = old.classic_document.take();
        a.item.native_image = Some(image);
        let native = a.native.as_mut().unwrap();
        native.retry = true;
        let native = native.clone();
        self.pull_native(item.uid, dir, None, native, None, None);
        Ok(())
    }
}

const NOT_RETRYABLE: Error = Error::Room("该图片无法重新接收");

/// An incoming direct 内网通 image that ended without its bytes.
fn retryable(item: &Transfer) -> Result<&NativeImage> {
    item.native_image
        .as_ref()
        .filter(|_| {
            !item.outgoing
                && !item.folder
                && item.file.image
                && item.group_share.is_none()
                && matches!(item.stage, Stage::Failed | Stage::Cancelled)
        })
        .ok_or(NOT_RETRYABLE)
}

/// Extensions a clipboard image may carry to be received unasked.
fn picture_name(name: &str) -> bool {
    std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            ["png", "jpg", "jpeg", "gif", "bmp", "webp"]
                .iter()
                .any(|x| e.eq_ignore_ascii_case(x))
        })
}
