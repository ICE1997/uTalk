//! Only enum codes, relative times and counts can enter a support report.
//! Never accept arbitrary log strings or serialize peers, addresses or paths.
use crate::{Action, Client, Engine, Error, Handle, Result, nwt_codec};
use serde::Serialize;
use std::{collections::VecDeque, sync::Mutex};
use std::{
    io,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio::{sync::oneshot, time::Instant};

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
    PresenceProbe,
    RosterRetry,
    ShareResumeRequested,
    ShareStartRequested,
    ShareResumed,
    ShareRestarted,
    ProfileUpdated,
    ReceiptTimeout,
    DuplicateMessage,
    MessageDeferred,
    FileCompleted,
    FileFailed,
    FileTimeout,
    FileConnectionLost,
    FileAccessDenied,
    FileInvalid,
    FileCancelled,
    FileRejected,
    ReverseRequested,
    ReverseConnected,
    ReverseFailed,
    ReverseDialed,
    /// The direct connect succeeded after a reverse request had gone out.
    ReverseDirect,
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
    pub folder_peers: usize,
    pub group_peers: usize,
    pub tracing: bool,
    pub commands: Vec<CommandEntry>,
    pub events: Vec<Entry>,
}

const HISTORY: usize = 64;
#[derive(Clone, Debug, Serialize)]
pub struct CommandEntry {
    pub code: u32,
    pub outgoing: bool,
    pub known: bool,
    pub count: u32,
}

#[derive(Default)]
struct Trace {
    enabled: bool,
    rows: VecDeque<CommandEntry>,
}
#[derive(Clone, Default)]
pub(super) struct History(
    Arc<Mutex<VecDeque<(Instant, Signal, u32)>>>,
    Arc<Mutex<Trace>>,
);

impl History {
    pub(super) fn trace(&self, enabled: bool) {
        let mut trace = self.1.lock().unwrap_or_else(|e| e.into_inner());
        trace.enabled = enabled;
        if !enabled {
            trace.rows.clear();
        }
    }
    pub(super) fn observe(&self, outgoing: bool, code: Option<u32>) {
        let Some(code) = code else { return };
        let mut trace = self.1.lock().unwrap_or_else(|e| e.into_inner());
        if !trace.enabled {
            return;
        }
        if let Some(last) = trace.rows.front_mut()
            && last.code == code
            && last.outgoing == outgoing
        {
            last.count = last.count.saturating_add(1);
            return;
        }
        if trace.rows.len() == HISTORY {
            trace.rows.pop_back();
        }
        trace.rows.push_front(CommandEntry {
            code,
            outgoing,
            known: code == 4 || nwt_codec::tag(code).is_some(),
            count: 1,
        });
    }
    pub(super) fn file_error(&self, kind: io::ErrorKind) {
        use io::ErrorKind::*;
        let event = match kind {
            TimedOut => Signal::FileTimeout,
            UnexpectedEof | ConnectionRefused | ConnectionAborted | ConnectionReset
            | BrokenPipe => Signal::FileConnectionLost,
            PermissionDenied => Signal::FileAccessDenied,
            InvalidData | InvalidInput => Signal::FileInvalid,
            _ => return,
        };
        self.record(event);
    }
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
            secure_only: self.security.policy.require_secure,
            has_targets: !self.cfg.targets.is_empty(),
            discovery: self.discovery.native.is_some(),
            sessions: self.discovery.recovery.active.load(Ordering::Relaxed),
            files: self
                .discovery
                .native
                .as_ref()
                .is_some_and(|n| n.listener.is_some()),
            retry_seconds: self.discovery.recovery.next.map(|deadline| {
                deadline
                    .saturating_duration_since(Instant::now())
                    .as_secs()
                    .max(1)
            }),
            events: self.diagnostics.entries(),
            ..Default::default()
        };
        {
            let trace = self.diagnostics.1.lock().unwrap_or_else(|e| e.into_inner());
            s.tracing = trace.enabled;
            s.commands = trace.rows.iter().cloned().collect();
        }
        for (peer, _) in self
            .peers
            .values()
            .filter(|(p, _)| p.client == Client::Nwt && p.nwt_uid.is_some() && !p.changed)
        {
            s.devices += 1;
            s.folder_peers +=
                usize::from(peer.native_chat && peer.native_info.folder_port.is_some());
            s.group_peers += usize::from(peer.native_chat && peer.native_info.groups);
            s.profiles += usize::from(peer.native_profile);
            s.chat += usize::from(peer.native_chat);
            s.file_peers += usize::from(peer.native_file_port.is_some());
        }
        s
    }
}
impl Handle {
    pub async fn trace_native(&self, enabled: bool) -> Result<()> {
        self.request(Action::Trace(enabled)).await
    }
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
    fn commands_are_opt_in_bounded_and_cleared() {
        let h = History::default();
        h.observe(false, Some(1004));
        assert!(h.1.lock().unwrap().rows.is_empty());
        h.trace(true);
        for _ in 0..100 {
            h.observe(true, Some(3011));
            h.observe(false, Some(9876));
        }
        h.observe(false, Some(9876));
        h.observe(false, nwt_codec::command(b"short"));
        {
            let t = h.1.lock().unwrap();
            assert_eq!(t.rows.len(), HISTORY);
            assert!(t.rows[1].known && !t.rows[0].known);
            assert_eq!(
                serde_json::to_value(&t.rows[0]).unwrap(),
                serde_json::json!({"code":9876,"known":false,"outgoing":false,"count":2})
            );
        }
        h.trace(false);
        assert!(h.1.lock().unwrap().rows.is_empty());
    }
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
