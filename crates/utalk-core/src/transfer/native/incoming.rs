//! Reconcile native invitations with active tasks and publish ordered events.
use super::Native;
use crate::{Addr, Engine, Error, Event, Result, Signal, Stage, Transfer, nwt_codec as codec};
use std::path::PathBuf;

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
        let Some(native) = self.discovery.native.as_mut() else {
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
            .discovery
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
        let file = offer.meta();
        let codec::Offer {
            task, fid, digest, ..
        } = offer;
        let item = self.invite(addr, task, file, None, None);
        if let Some(w) = self
            .discovery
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
        scope: Option<String>,
        dir: PathBuf,
        limit: u64,
    ) -> Result<()> {
        let a = self.pool.active.get(&uid).ok_or(Error::Inactive)?;
        let n = a.native.clone().ok_or(Error::Inactive)?;
        let identity = self
            .groups
            .files
            .get(&uid)
            .map(|(room, _)| room)
            .unwrap_or(&n.device);
        if scope.is_some_and(|scope| &scope != identity)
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
}
