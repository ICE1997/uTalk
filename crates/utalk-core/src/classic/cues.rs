//! Typing, read receipts and offline replay on direct Classic sessions.
//! Timings follow 3.4.3055; see docs/compatibility.md (2026-12-29).
use crate::{
    Action, Addr, Client, Engine, Error, Event, Handle, Result,
    nwt_codec::cues::{self as wire, Cue},
};
use std::collections::{HashMap, VecDeque};
use tokio::time::{Duration, Instant};

/// 3.4.3055 sends at most one X_SEND_WRITTING per 3 s while the user types
/// (FUN_00514480 rearms a timer for the rest of the 3 s).
const TYPING_GAP: Duration = Duration::from_secs(3);
/// Unread messages per peer that asked for a receipt.
const WANTED: usize = 64;

#[derive(Default)]
pub(crate) struct Cues {
    typed: HashMap<Addr, Instant>,
    wanted: HashMap<Addr, VecDeque<u64>>,
}
impl Cues {
    /// Whether a typing cue to `to` may go out now. Records it if so.
    fn typing_due(&mut self, to: Addr, now: Instant) -> bool {
        if self
            .typed
            .get(&to)
            .is_some_and(|at| now.duration_since(*at) < TYPING_GAP)
        {
            return false;
        }
        self.typed.insert(to, now);
        true
    }
    fn want(&mut self, from: Addr, message: u64) {
        let queue = self.wanted.entry(from).or_default();
        if !queue.contains(&message) {
            if queue.len() >= WANTED {
                queue.pop_front();
            }
            queue.push_back(message);
        }
    }
    fn take(&mut self, from: Addr) -> Vec<u64> {
        self.wanted.remove(&from).map(Vec::from).unwrap_or_default()
    }
}

/// Something the local user did in a direct Classic chat.
pub(crate) enum Local {
    /// Typing in the conversation with this device UID.
    Typing(String),
    /// The conversation was read with the window focused.
    Seen,
}

impl Handle {
    /// The user is typing to this Classic device. The engine sends at most one
    /// X_SEND_WRITTING per 3 s.
    pub async fn native_typing(&self, to: Addr, uid: String) -> Result<()> {
        self.request(Action::NativeCue(to, Local::Typing(uid)))
            .await
    }
    /// The user read the conversation. Answers every message from this
    /// address that asked for a receipt (RECEIPT=1) with X_SEND_RECEIPT.
    pub async fn native_seen(&self, to: Addr) -> Result<()> {
        self.request(Action::NativeCue(to, Local::Seen)).await
    }
}

impl Engine {
    pub(crate) fn native_cue(&mut self, to: Addr, local: Local) -> Result<()> {
        let (peer, _) = self.peers.get(&to).ok_or(Error::Offline)?;
        let uid = peer
            .nwt_uid
            .clone()
            .filter(|_| {
                peer.client == Client::Nwt
                    && peer.native_chat
                    && !peer.changed
                    && peer.fingerprint.is_none()
                    && !self.security.policy.blocked(peer)
            })
            .ok_or(Error::Offline)?;
        let native = self.discovery.native.as_mut().ok_or(Error::Offline)?;
        let frames: Vec<_> = match local {
            Local::Typing(expected) => {
                if expected != uid {
                    return Err(Error::Identity);
                }
                if !native.cues.typing_due(to, Instant::now()) {
                    return Ok(());
                }
                vec![wire::typing()]
            }
            Local::Seen => native
                .cues
                .take(to)
                .into_iter()
                .map(wire::read_receipt)
                .collect(),
        };
        if frames.is_empty() {
            return Ok(());
        }
        let service = native.service(*to.ip(), &uid).ok_or(Error::Offline)?;
        for bytes in frames {
            service.send(*to.ip(), &uid, None, false, bytes)?;
        }
        Ok(())
    }

    pub(crate) fn native_cue_received(&mut self, addr: Addr, uid: &str, cue: Cue) {
        let Some(native) = self.discovery.native.as_mut() else {
            return;
        };
        match cue {
            // 3.4.3055 shows its indicator for 5 s and ignores TYPE.
            Cue::Typing { .. } => (self.emit)(Event::Typing { addr }),
            Cue::ReceiptWanted { message } => native.cues.want(addr, message),
            // FUN_0060c170: answer the end of an offline replay with the same
            // TYPE so the sender drops its queue instead of replaying it again.
            Cue::OfflineSent { kind } => {
                if let Some(service) = native.service(*addr.ip(), uid) {
                    let _ = service.send(*addr.ip(), uid, None, false, wire::offline_deleted(kind));
                }
            }
            // uTalk sends RECEIPT=0, keeps no Classic offline queue and tracks
            // its own transfers, so these need no action.
            Cue::Read { .. } | Cue::OfflineDeleted { .. } | Cue::RemindFile(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn typing_is_throttled_per_peer_like_classic() {
        let mut cues = Cues::default();
        let (a, b) = (
            Addr::new(Ipv4Addr::new(192, 0, 2, 10), 2425),
            Addr::new(Ipv4Addr::new(192, 0, 2, 20), 2425),
        );
        let start = Instant::now();
        assert!(cues.typing_due(a, start));
        assert!(!cues.typing_due(a, start + Duration::from_millis(2999)));
        assert!(cues.typing_due(b, start + Duration::from_millis(10)));
        assert!(cues.typing_due(a, start + TYPING_GAP));
    }

    #[test]
    fn receipts_wait_for_reading_and_go_once() {
        let mut cues = Cues::default();
        let a = Addr::new(Ipv4Addr::new(192, 0, 2, 10), 2425);
        assert!(cues.take(a).is_empty());
        for id in [5, 6, 5] {
            cues.want(a, id);
        }
        assert_eq!(cues.take(a), [5, 6]);
        assert!(cues.take(a).is_empty());
        for id in 0..(WANTED as u64 + 3) {
            cues.want(a, id + 1);
        }
        let kept = cues.take(a);
        assert_eq!(kept.len(), WANTED);
        assert_eq!(kept[0], 4);
    }
}
