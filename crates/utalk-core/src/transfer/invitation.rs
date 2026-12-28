//! IPMsg 邀请先按联系人限流，接收方实际拉取后才进入 TCP 调度队列。
use super::{Active, Conflict, Pool, Source, Stage, Transfer, Upload};
use crate::{Addr, Body, Engine, Error, Event, Result};
use std::path::PathBuf;
use tokio::time::Instant;
use utalk_protocol::FileMeta;
use uuid::Uuid;

const INVITATIONS_PER_PEER: usize = 3;

impl Pool {
    /// 已发出的邀请占用名额，尚未发出的同一联系人邀请保持提交顺序。
    fn can_send_immediately(&self, addr: Addr) -> bool {
        self.can_advertise(addr)
            && !self
                .offers
                .iter()
                .any(|(uid, _)| self.active[uid].item.addr == addr)
    }

    fn can_advertise(&self, addr: Addr) -> bool {
        // 排队发送邀请时仍持有 source。已接入 TCP 的排队上传已取走 source，仍占一个名额。
        self.active
            .values()
            .filter(|active| {
                active.item.addr == addr
                    && active.item.outgoing
                    && (active.item.stage != Stage::Queued || active.source.is_none())
            })
            .take(INVITATIONS_PER_PEER)
            .count()
            < INVITATIONS_PER_PEER
    }

    pub(super) fn register_invitation(
        &mut self,
        uid: Uuid,
        addr: Addr,
        packet: u64,
        file: FileMeta,
        source: Option<(Upload, PathBuf)>,
        deferred: Option<Vec<u8>>,
    ) -> Transfer {
        let (source, path) = source.unzip();
        let item = Transfer {
            uid: uid.to_string(),
            addr,
            packet,
            file,
            outgoing: source.is_some(),
            folder: false,
            group_share: None,
            classic_document: None,
            native_image: None,
            image_acknowledged: false,
            done: 0,
            resumed: 0,
            retained: 0,
            bps: 0,
            rate_kib: 0,
            elapsed_ms: 0,
            paused: false,
            interrupted: false,
            outbox_managed: false,
            pushed: false,
            items: 0,
            items_done: 0,
            stage: if deferred.is_some() {
                Stage::Queued
            } else {
                Stage::Waiting
            },
            failure: None,
            detail: None,
            path,
        };
        if let Some(bytes) = deferred {
            self.offers.push_back((item.uid.clone(), bytes));
        }
        self.active.insert(
            item.uid.clone(),
            Active {
                accept_token: None,
                conflict: Conflict::Rename,
                native: None,
                tree: None,
                waiting_folder: None,
                waiting_share: None,
                item: item.clone(),
                detached: false,
                snapshot: None,
                source,
                since: Instant::now(),
                sample: 0,
                created: Instant::now(),
                running: None,
                save_as: None,
                save_dir: None,
                count: crate::transfer::Counter::limited(self.bandwidth.select(item.outgoing)),
                task: None,
            },
        );
        item
    }
}

impl Engine {
    pub(crate) async fn offer(
        &mut self,
        addr: Addr,
        user: String,
        host: String,
        source: Source<impl Into<Upload>>,
        space: Option<String>,
    ) -> Result<Transfer> {
        self.route(addr)?;
        let peer = &self.peers.get(&addr).ok_or(Error::Offline)?.0;
        if peer.user != user || peer.host != host {
            return Err(Error::Offline);
        }
        if !self.pool.can_add(1) {
            return Err(Error::Capacity);
        }
        let mut meta = source.meta.clone();
        meta.image &= peer.clipboard;
        let message = if let Some(data) = space {
            Body::Space {
                data,
                file: Some(meta),
            }
        } else {
            Body::Files {
                content: String::new(),
                files: vec![meta],
                receipt: true,
            }
        };
        let (id, deferred) = if self.pool.can_send_immediately(addr) {
            (self.send_packet(addr, &message, peer.charset).await?, None)
        } else {
            let (id, bytes) = self.packet(&message, peer.charset)?;
            (id, Some(bytes))
        };
        Ok(self.invite_with_id(
            source.uid,
            addr,
            id,
            source.meta,
            Some((source.file.into(), source.path)),
            deferred,
        ))
    }

    pub(crate) fn invite(
        &mut self,
        addr: Addr,
        packet: u64,
        file: FileMeta,
        source: Option<(Upload, PathBuf)>,
        deferred: Option<Vec<u8>>,
    ) -> Transfer {
        self.invite_with_id(Uuid::new_v4(), addr, packet, file, source, deferred)
    }

    pub(super) fn invite_with_id(
        &mut self,
        uid: Uuid,
        addr: Addr,
        packet: u64,
        file: FileMeta,
        source: Option<(Upload, PathBuf)>,
        deferred: Option<Vec<u8>>,
    ) -> Transfer {
        self.pool
            .register_invitation(uid, addr, packet, file, source, deferred)
    }

    pub(crate) async fn promote(&mut self) {
        while !self.pool.offers.is_empty() && !self.messaging.receipts.full() {
            let Some(index) = self
                .pool
                .offers
                .iter()
                .position(|(uid, _)| self.pool.can_advertise(self.pool.active[uid].item.addr))
            else {
                break;
            };
            let (uid, bytes) = self.pool.offers.remove(index).unwrap();
            let item = &self.pool.active[&uid].item;
            if let Err(error) = self.dispatch(item.addr, item.packet, bytes).await {
                self.end(&uid, Stage::Failed, Some(error.to_string()));
                continue;
            }
            let active = self.pool.active.get_mut(&uid).unwrap();
            active.since = Instant::now();
            active.item.stage = Stage::Waiting;
            (self.emit)(Event::Transfer {
                item: active.item.clone(),
            });
        }
        self.schedule();
    }
}
