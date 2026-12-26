//! Only enum codes, relative times and counts can enter a support report.
//! Never accept arbitrary log strings or serialize peers, addresses or paths.
use super::*;
use std::{collections::VecDeque, sync::Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Signal {
    DiscoveryUnavailable,
    SessionUnavailable,
    ListenerRestored,
    AnnouncementFailed,
    SessionLost,
    HandshakeTimeout,
    InvalidFrame,
    Retry,
    Reconnected,
    IdentityConflict,
    NativeOnly,
    ProfileUpdated,
    ReceiptTimeout,
    DuplicateMessage,
    MessageDeferred,
    FileCompleted,
    FileFailed,
    FileCancelled,
    FileRejected,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub ago_seconds: u64,
    pub signal: Signal,
    pub count: u32,
}

#[derive(Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub enabled: bool,
    pub native_only: bool,
    pub secure_only: bool,
    pub has_targets: bool,
    pub discovery: bool,
    pub sessions: bool,
    pub files: bool,
    pub retry_seconds: Option<u64>,
    pub devices: usize,
    pub profiles: usize,
    pub chat: usize,
    pub file_peers: usize,
    pub events: Vec<Entry>,
}

const HISTORY: usize = 64;
#[derive(Clone, Default)]
pub(super) struct History(Arc<Mutex<VecDeque<(Instant, Signal, u32)>>>);

impl History {
    pub fn record(&self, signal: Signal) {
        let mut events = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, previous, count)) = events.front_mut()
            && *previous == signal
            && at.elapsed() < Duration::from_secs(5)
        {
            *count = count.saturating_add(1);
            *at = Instant::now();
            return;
        }
        if events.len() == HISTORY {
            events.pop_back();
        }
        events.push_front((Instant::now(), signal, 1));
    }
    pub(super) fn entries(&self) -> Vec<Entry> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(at, signal, count)| Entry {
                ago_seconds: at.elapsed().as_secs(),
                signal: *signal,
                count: *count,
            })
            .collect()
    }
}

impl Engine {
    pub(super) fn snapshot(&self) -> Snapshot {
        let mut s = Snapshot {
            enabled: self.cfg.nwt,
            native_only: self.socket.is_none(),
            secure_only: self.policy.require_secure,
            has_targets: !self.cfg.targets.is_empty(),
            discovery: self.native.is_some(),
            sessions: self.recovery.active.load(Ordering::Relaxed),
            files: self.native.as_ref().is_some_and(|n| n.listener.is_some()),
            retry_seconds: self.recovery.next.map(|deadline| {
                deadline
                    .saturating_duration_since(Instant::now())
                    .as_secs()
                    .max(1)
            }),
            events: self.diagnostics.entries(),
            ..Default::default()
        };
        for (peer, _) in self
            .peers
            .values()
            .filter(|(p, _)| p.client == Client::Nwt && p.nwt_uid.is_some() && !p.changed)
        {
            s.devices += 1;
            s.profiles += usize::from(peer.native_profile);
            s.chat += usize::from(peer.native_chat);
            s.file_peers += usize::from(peer.native_file_port.is_some());
        }
        s
    }
}
impl Handle {
    pub async fn diagnostics(&self) -> Result<Snapshot> {
        let (tx, rx) = oneshot::channel();
        self.request(Action::Inspect(tx)).await?;
        rx.await.map_err(|_| Error::Closed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_coalesced_and_no_free_text() {
        let h = History::default();
        for _ in 0..600 {
            h.record(Signal::SessionLost);
            h.record(Signal::Retry)
        }
        h.record(Signal::Retry);
        let entries = h.entries();
        assert_eq!(entries.len(), HISTORY);
        assert_eq!(entries[0].count, 2);
        let row = serde_json::to_value(&entries[0]).unwrap();
        assert_eq!(row.as_object().unwrap().len(), 3);
        assert_eq!(row["signal"], "retry");
        assert!(row["agoSeconds"].is_number());
    }
}
