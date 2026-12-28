//! Apply remote operations, withdrawals and local completion signals.
use super::Native;
use crate::{Addr, Engine, Error, Event, Result, Signal, Stage, Transfer, nwt_codec as codec};
use std::time::Duration;

impl Engine {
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
                    && !self.groups.files.contains_key(&a.item.uid)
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
    /// 主动发送 from the sender: 1010 OP 2 for a pending direct file.
    /// 3.4.3055 takes it into the default directory without asking
    /// (FUN_004d6530 → FUN_00502eb0 → FUN_00503fb0); uTalk only marks the
    /// card when 「允许对方主动发送」 is on and leaves acceptance to the app.
    pub(crate) fn native_pushed(&mut self, addr: Addr, task: u64) {
        let uid = self
            .pool
            .active
            .values()
            .find(|a| {
                a.item.addr == addr
                    && !a.item.outgoing
                    && a.item.packet == task
                    && !self.groups.files.contains_key(&a.item.uid)
                    && a.native.as_ref().is_some_and(|n| {
                        n.share.is_none() && n.folder.is_none() && n.digest.is_none()
                    })
            })
            .map(|a| a.item.uid.clone());
        if let Some(uid) = uid {
            self.mark_pushed(&uid);
        }
    }

    /// Flag a waiting incoming card the sender pushed, once.
    pub(crate) fn mark_pushed(&mut self, uid: &str) {
        if !self.pool.active_send() {
            return;
        }
        if let Some(a) = self.pool.active.get_mut(uid)
            && !a.item.outgoing
            && !a.item.pushed
            && a.item.stage == Stage::Waiting
        {
            a.item.pushed = true;
            (self.emit)(Event::Transfer {
                item: a.item.clone(),
            });
        }
    }

    /// 主动发送: ask a 内网通 receiver that allows it (ACTIVE_SEND) to take
    /// a pending file (1010 OP 2) or folder (1014 OP 2) without confirming.
    /// The receiver answers like a manual accept (1011/1015 OP 2) and pulls.
    pub(crate) fn push_native(&mut self, uid: &str) -> Result<()> {
        let a = self.pool.active.get(uid).ok_or(Error::Inactive)?;
        let n = a.native.as_ref().ok_or(Error::Inactive)?;
        if a.item.outgoing && a.item.stage == Stage::Waiting && a.item.pushed {
            // Already asked: refresh a card that lost the flag, never resend.
            (self.emit)(Event::Transfer {
                item: a.item.clone(),
            });
            return Ok(());
        }
        if !a.item.outgoing
            || a.item.stage != Stage::Waiting
            || n.share.is_some()
            || n.digest.is_some()
            || self.groups.files.contains_key(uid)
        {
            return Err(Error::Inactive);
        }
        if !self
            .peers
            .get(&a.item.addr)
            .is_some_and(|(p, _)| p.native_chat && p.native_info.active_send)
        {
            return Err(Error::Room("对方未允许主动发送"));
        }
        let (addr, device) = (a.item.addr, n.device.clone());
        let packet = match &n.folder {
            Some(task) => codec::folder_op(task, false, 2),
            None => codec::operation(a.item.packet, false, 2),
        };
        let (service, _) = self.native_endpoint(addr, &device, n.folder.is_some())?;
        service.file(*addr.ip(), &device, None, packet)?;
        let a = self.pool.active.get_mut(uid).ok_or(Error::Inactive)?;
        a.item.pushed = true;
        (self.emit)(Event::Transfer {
            item: a.item.clone(),
        });
        Ok(())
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
    pub(in crate::transfer) fn native_finished(&self, item: &Transfer, n: &Native) {
        if !self
            .pool
            .active
            .values()
            .any(|a| a.native.is_some() && a.item.addr == item.addr)
            && let Some(w) = self
                .discovery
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
    pub(in crate::transfer) fn signal_file(&self, item: &Transfer, n: &Native, op: Option<u8>) {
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
