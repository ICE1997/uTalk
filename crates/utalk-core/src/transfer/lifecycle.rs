//! 取消、撤回和设备下线处理。终态事件与可重试票据统一交给 completion。
use super::{Stage, Transfer};
use crate::{Addr, Body, Charset, Client, Engine, Error, Result};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
enum TerminationScope {
    All,
    LegacyOnly,
}

impl Engine {
    pub(crate) fn bind_classic_document(&mut self, item: &mut Transfer, document: &str) {
        item.classic_document = Some(document.to_owned());
        self.pool
            .active
            .get_mut(&item.uid)
            .unwrap()
            .item
            .classic_document = item.classic_document.clone();
    }

    /// 成员只能撤回同群内自己发的附件。撤销邀请和重试票据时保留已保存的文件。
    pub(crate) fn withdraw_classic(&mut self, room: &str, author: &str, target: &str, mine: bool) {
        if mine {
            self.pool
                .invalidate_shares(|share| share.room == room && share.post == target);
        }
        let ids: Vec<_> = self
            .pool
            .active
            .values()
            .filter(|active| {
                active.created.elapsed() < Duration::from_secs(120)
                    && active.item.outgoing == mine
                    && active.item.classic_document.as_deref() == Some(target)
                    && self
                        .groups
                        .files
                        .get(&active.item.uid)
                        .is_some_and(|(id, uid)| id == room && (mine || uid == author))
            })
            .map(|active| active.item.uid.clone())
            .collect();
        for uid in ids {
            self.end(&uid, Stage::Cancelled, None);
        }
    }

    pub(crate) fn terminate(&mut self, filter: impl Fn(&Transfer) -> bool, stage: Stage) {
        self.terminate_matching(filter, stage, TerminationScope::All)
    }

    pub(crate) fn terminate_legacy(&mut self, filter: impl Fn(&Transfer) -> bool, stage: Stage) {
        self.terminate_matching(filter, stage, TerminationScope::LegacyOnly)
    }

    fn terminate_matching(
        &mut self,
        filter: impl Fn(&Transfer) -> bool,
        stage: Stage,
        scope: TerminationScope,
    ) {
        if scope == TerminationScope::All {
            self.pool.replay.retain(|active| !filter(&active.item));
        }
        let keys: Vec<_> = self
            .pool
            .active
            .values()
            .filter(|active| {
                (scope == TerminationScope::All || active.native.is_none()) && filter(&active.item)
            })
            .map(|active| active.item.uid.clone())
            .collect();
        for uid in keys {
            self.end(&uid, stage, None)
        }
    }

    pub(crate) fn peer_left(&mut self, addr: Addr) {
        self.pool.replay.retain(|active| active.item.addr != addr);
        // 离线导致的中断和主动取消、远端拒绝对应不同的续传行为。
        for active in self.pool.active.values_mut().filter(|active| {
            active.item.addr == addr
                && active.item.outgoing
                && active.item.group_share.is_none()
                && !active.item.file.image
        }) {
            active.item.interrupted = true;
        }
        // UDP 下线包可能先于最后一段 TCP 数据到达。让下载自行结束或超时，
        // 标记 detached 后，后续通知不会发给复用此 IP 的新设备。
        self.terminate(
            |item| item.addr == addr && (item.outgoing || item.stage != Stage::Transferring),
            Stage::Cancelled,
        );
        for active in self
            .pool
            .active
            .values_mut()
            .filter(|active| active.item.addr == addr)
        {
            active.detached = true;
        }
    }

    pub(crate) async fn cancel_file(&mut self, uid: &str) -> Result<()> {
        if let Some(index) = self.pool.replay.iter().position(|active| {
            active.item.uid == uid
                && active
                    .item
                    .group_share
                    .as_ref()
                    .is_some_and(|share| share.durable)
        }) {
            self.pool.replay.remove(index);
            return Ok(());
        }
        self.cancel_with_detail(uid, None).await
    }

    pub(super) async fn cancel_with_detail(
        &mut self,
        uid: &str,
        detail: Option<String>,
    ) -> Result<()> {
        let active = self.pool.active.get(uid).ok_or(Error::Inactive)?;
        let item = &active.item;
        let addr = item.addr;
        let packet = item.packet;
        let file = item.file.id;
        let outgoing = item.outgoing;
        let rejecting = !outgoing && item.stage == Stage::Waiting;
        let outcome = if rejecting {
            Stage::Rejected
        } else {
            Stage::Cancelled
        };

        // 经典版原生通道的 1011 消息使用 OP=3 表示拒收，OP=1 表示取消。
        let notify_legacy = !active.detached && active.native.is_none();
        if let Some(native) = &active.native
            && !active.detached
        {
            self.signal_file(item, native, Some(if rejecting { 3 } else { 1 }));
        }
        self.end(uid, outcome, detail);
        if !notify_legacy || outgoing {
            return Ok(());
        }

        let is_classic = self
            .peers
            .get(&addr)
            .is_some_and(|(peer, _)| peer.client == Client::Nwt);
        let notice = if rejecting && is_classic {
            Body::RejectFile { packet, file }
        } else {
            // RELEASEFILES 释放整个包，只有其中最后一个下载结束后才能发出。
            if self.pool.active.values().any(|other| {
                !other.item.outgoing && other.item.addr == addr && other.item.packet == packet
            }) {
                return Ok(());
            }
            Body::Release(packet)
        };
        let (_, bytes) = self.packet(&notice, Charset::Gbk)?;
        self.transmit(addr, None, &bytes).await?;
        Ok(())
    }
}
