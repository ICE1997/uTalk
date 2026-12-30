//! Native direct text uses ENet reliability and an application-level delivery
//! receipt. Never resend its frames via the IPMsg socket.
use crate::{Addr, Client, Engine, Error, Event, Quote, Result};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::{collections::HashMap, time::Duration};
use tokio::time::Instant;
use uuid::Uuid;

pub(crate) use utalk_protocol::nwt::codec::{MAX_TEXT, valid_text};
pub(crate) const RECEIPT_WAIT: Duration = Duration::from_secs(8);

#[derive(Default)]
pub(crate) struct RecentMessages {
    // Some Classic clients restart the counter after reconnecting. Distinguish
    // different bodies without retaining a second copy of the conversation.
    entries: HashMap<(String, u64, u64), Instant>,
}
impl RecentMessages {
    pub fn expire(&mut self, now: Instant) {
        self.entries
            .retain(|_, received| now.duration_since(*received) < Duration::from_secs(120));
    }

    pub(crate) fn accept(
        &mut self,
        uid: &str,
        id: u64,
        body: &impl Hash,
        admissible: bool,
    ) -> Option<bool> {
        let mut hash = DefaultHasher::new();
        body.hash(&mut hash);
        let key = (uid.to_owned(), id, hash.finish());
        if self.entries.contains_key(&key) {
            return Some(false);
        }
        if !admissible || self.entries.len() >= 16384 {
            return None;
        }
        self.entries.insert(key, Instant::now());
        Some(true)
    }
}

impl Engine {
    pub(crate) fn send_native(
        &mut self,
        addr: Addr,
        uid: &str,
        text: String,
        quote: Option<Quote>,
        batch_item: Option<String>,
        queued: Option<u64>,
    ) -> Result<u64> {
        let service = self.chat_service(addr, uid)?;
        let body = quote.as_ref().map(|q| q.plain(&text));
        let content = body.as_deref().unwrap_or(&text);
        if text.trim().is_empty() || !valid_text(content) {
            return Err(Error::Room(
                "原生文字须为 1 至 4096 个字符（含引用），不能包含无效控制字符",
            ));
        }
        // Reserve the upper range for native messages, apart from IPMsg's u31 sequence.
        let id = (Uuid::new_v4().as_u128() as u64 & ((1 << 61) - 1)) | (1 << 61);
        let document = Some(service.message(*addr.ip(), uid, id, content, queued)?);
        self.messaging.receipts.native(addr, id);
        (self.emit)(if let Some(quote) = quote {
            Event::Reply {
                document,
                addr,
                id,
                text,
                quote,
                outgoing: true,
            }
        } else {
            Event::Outgoing {
                batch_item,
                addr,
                id,
                text,
                document,
            }
        });
        Ok(id)
    }

    /// The live session with this device, if uTalk may chat on it now.
    fn chat_service(&self, addr: Addr, uid: &str) -> Result<&crate::classic::directory::Worker> {
        let peer = &self.peers.get(&addr).ok_or(Error::Offline)?.0;
        if !peer.native_chat || peer.client != Client::Nwt || peer.nwt_uid.as_deref() != Some(uid) {
            return Err(Error::Offline);
        }
        if peer.changed || self.security.policy.changed(peer) || self.security.policy.blocked(peer)
        {
            return Err(Error::Identity);
        }
        let service = self
            .discovery
            .native
            .as_ref()
            .and_then(|n| n.service(*addr.ip(), uid))
            .ok_or(Error::Offline)?;
        if self.messaging.receipts.full() {
            return Err(Error::Full);
        }
        Ok(service)
    }

    /// A 密聊 message (HIDE_RECORD 1). Nothing the journal would store is
    /// emitted; only `receipt` learns that it arrived.
    pub(crate) fn send_secret(
        &mut self,
        addr: Addr,
        uid: &str,
        text: String,
        receipt: tokio::sync::oneshot::Sender<()>,
    ) -> Result<()> {
        if !self
            .peers
            .get(&addr)
            .is_some_and(|(p, _)| p.native_info.hide_record)
        {
            return Err(Error::Room("对方不支持密聊"));
        }
        let service = self.chat_service(addr, uid)?;
        if text.trim().is_empty() || !valid_text(&text) {
            return Err(Error::Room(
                "原生文字须为 1 至 4096 个字符，不能包含无效控制字符",
            ));
        }
        let id = (Uuid::new_v4().as_u128() as u64 & ((1 << 61) - 1)) | (1 << 61);
        service.secret(*addr.ip(), uid, id, &text)?;
        self.messaging.receipts.native(addr, id);
        self.messaging.receipts.track(addr, id, receipt);
        Ok(())
    }

    pub(crate) fn native_receipt(&mut self, addr: Addr, id: u64, delivered: bool) {
        if self.messaging.receipts.resolve_native(addr, id, delivered) {
            (self.emit)(if delivered {
                Event::Delivered { addr, id }
            } else {
                Event::Timeout { addr, id }
            });
        }
        if delivered {
            self.acknowledge_native_image(addr, id);
        }
    }

    pub(crate) fn disable_native_chat(&mut self, target: Option<Addr>) {
        self.classic_lost(target);
        self.stop_native_files(target);
        for (peer, _) in self.peers.values_mut() {
            if (peer.native_chat
                || peer.native_file_port.is_some()
                || peer.native_info.folder_port.is_some()
                || peer.classic_group_uid().is_some()
                || peer.native_info.status.is_some())
                && target.is_none_or(|addr| addr == peer.addr)
            {
                peer.native_chat = false;
                peer.native_info.status = None;
                peer.native_file_port = None;
                peer.native_info.folder_port = None;
                if peer.node.is_some() {
                    peer.native_info.groups = false;
                    peer.native_info.group_port = None;
                    peer.native_info.group_folder_port = None;
                }
                (self.emit)(Event::Online { peer: peer.clone() });
            }
        }
        self.messaging.receipts.disable_native(target, &self.emit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reordered_classic_messages_deduplicate_only_identical_documents_in_window() {
        let mut seen = RecentMessages::default();
        for id in [7, 4, 6, 5] {
            assert_eq!(seen.accept("a", id, &"正文", true), Some(true));
            assert_eq!(seen.accept("a", id, &"正文", false), Some(false));
        }
        assert_eq!(seen.accept("b", 4, &"正文", true), Some(true));
        assert_eq!(seen.accept("a", 4, &"新正文", true), Some(true));
        assert_eq!(seen.accept("a", 8, &"正文", false), None);
        assert_eq!(seen.accept("a", 8, &"正文", true), Some(true));
        seen.expire(Instant::now() + Duration::from_secs(121));
        assert!(seen.entries.is_empty());
        assert_eq!(seen.accept("a", 4, &"正文", true), Some(true));
    }
}
