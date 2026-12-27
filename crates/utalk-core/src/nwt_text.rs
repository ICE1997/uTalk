//! Native direct text uses ENet reliability and an application-level delivery
//! receipt. Never resend its frames via the IPMsg socket.
use super::*;
use std::hash::{DefaultHasher, Hash, Hasher};
use uuid::Uuid;

pub(super) const MAX_TEXT: usize = 4096;
pub(crate) const RECEIPT_WAIT: Duration = Duration::from_secs(8);

pub(super) fn valid_text(s: &str) -> bool {
    !s.trim().is_empty()
        && s.chars().count() <= MAX_TEXT
        && s.chars().all(|ch| {
            matches!(ch, '\t' | '\r' | '\n')
                || (ch >= ' ' && !matches!(ch, '\u{fffe}' | '\u{ffff}'))
        })
}

#[derive(Default)]
pub(super) struct RecentMessages {
    // Some Classic clients restart the counter after reconnecting. Distinguish
    // different bodies without retaining a second copy of the conversation.
    entries: HashMap<(String, u64, u64), Instant>,
}
impl RecentMessages {
    pub fn expire(&mut self, now: Instant) {
        self.entries
            .retain(|_, received| now.duration_since(*received) < Duration::from_secs(120));
    }

    pub(super) fn accept(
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
    pub(super) fn send_native(
        &mut self,
        addr: Addr,
        uid: &str,
        text: String,
        quote: Option<Quote>,
    ) -> Result<u64> {
        let peer = &self.peers.get(&addr).ok_or(Error::Offline)?.0;
        if !peer.native_chat || peer.client != Client::Nwt || peer.nwt_uid.as_deref() != Some(uid) {
            return Err(Error::Offline);
        }
        if peer.changed || self.policy.changed(peer) || self.policy.blocked(peer) {
            return Err(Error::Identity);
        }
        let service = self
            .native
            .as_ref()
            .and_then(|n| n.service(*addr.ip(), uid))
            .ok_or(Error::Offline)?;
        if self.pending.len() >= 256 {
            return Err(Error::Full);
        }
        let body = quote.as_ref().map(|q| q.plain(&text));
        let content = body.as_deref().unwrap_or(&text);
        if text.trim().is_empty() || !valid_text(content) {
            return Err(Error::Room(
                "原生文字须为 1 至 4096 个字符（含引用），不能包含无效控制字符",
            ));
        }
        // Reserve the upper range for native messages, apart from IPMsg's u31 sequence.
        let id = (Uuid::new_v4().as_u128() as u64 & ((1 << 61) - 1)) | (1 << 61);
        let document = Some(service.message(*addr.ip(), uid, id, content)?);
        self.pending.insert(
            (addr, id),
            Pending {
                receipt: None,
                native: true,
                task: None,
                room: None,
                bytes: vec![],
                next: Instant::now() + RECEIPT_WAIT,
                retries: 0,
            },
        );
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
                addr,
                id,
                text,
                document,
            }
        });
        Ok(id)
    }

    pub(super) fn native_receipt(&mut self, addr: Addr, id: u64, delivered: bool) {
        if self.pending.get(&(addr, id)).is_some_and(|p| p.native) {
            if delivered {
                self.acknowledge(addr, id);
            } else {
                self.pending.remove(&(addr, id));
            }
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

    pub(super) fn disable_native_chat(&mut self, target: Option<Addr>) {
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
        self.pending.retain(|&(addr, id), p| {
            if p.native && target.is_none_or(|a| a == addr) {
                (self.emit)(Event::Timeout { addr, id });
                false
            } else {
                true
            }
        });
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
