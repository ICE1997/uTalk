//! 桌面 MCP 管道生命周期与在线会话。授权落盘由 registry 模块负责。
#[cfg(any(windows, target_os = "macos"))]
use super::pipe;
use super::{Bridge, Live, Seal, Store, UNAVAILABLE};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use utalk_core::{Peer, secure::Policy};
use utalk_storage::{History, journal::Notice};

impl Live {
    fn observe_online(&mut self, key: &str, peer: &Peer) {
        let changed_identity = self.online.get(key).is_some_and(|previous| {
            previous.fingerprint != peer.fingerprint || previous.nwt_uid != peer.nwt_uid
        });
        // 设备身份变化时，先前查询得到的路由不能再用于提交。
        if !self.registry.grants.is_empty() && (peer.changed || changed_identity) {
            self.version = self.version.wrapping_add(1);
        }
        self.online.retain(|_, previous| previous.addr != peer.addr);
        self.online.insert(key.to_owned(), peer.clone());
    }
}

impl Store {
    pub(super) fn observe(&self, notice: &Notice) {
        let mut live = self.live.lock().unwrap();
        live.publish(notice);
        if live.registry.enabled {
            live.track(notice);
            if let Notice::Message { key, message } = notice
                && let Some((epoch, _)) = (self.access)()
                && live.match_rule(key, message, epoch)
            {
                self.draft_signal.notify_one();
            }
        }
        if live.on_notice(notice) {
            self.draft_signal.notify_one();
        }
        match notice {
            Notice::Room { seat } => {
                let key = seat.key();
                if live.registry.grants.iter().any(|g| g.includes(&key)) {
                    live.version = live.version.wrapping_add(1);
                }
            }
            Notice::Online { key, peer } => {
                live.observe_online(key, peer);
                if live.has_queued_texts {
                    self.draft_signal.notify_one();
                }
            }
            Notice::Offline { key, .. } => {
                live.online.remove(key);
            }
            _ => {}
        }
    }
}

#[cfg(windows)]
const BUSY: &str = "无法独占本机 MCP 管道，请检查是否已有 uTalk 在运行";
#[cfg(not(windows))]
const BUSY: &str = "无法独占本机 MCP 套接字，请检查是否已有 uTalk 在运行";

#[cfg(windows)]
const MCP_EXE: &str = "utalk-mcp.exe";
#[cfg(not(windows))]
const MCP_EXE: &str = "utalk-mcp";

/// What the desktop provides when it opens the bridge.
pub struct Setup {
    pub db: History,
    /// The profile's handoff locks, shared with desktop sends and sessions.
    pub handoffs: utalk_service::Handoffs,
    /// The current lock epoch and effective policy, or `None` while locked.
    pub access: Box<dyn Fn() -> Option<(u64, Policy)> + Send + Sync>,
    /// Protects `mcp.dat` for the current OS user.
    pub seal: Box<dyn Seal>,
    /// Fingerprint of the local echo identity. Its texts never queue.
    pub bot: String,
    /// Why client configurations cannot be issued from this location, such
    /// as a macOS app still running from its disk image.
    pub relocate: Option<&'static str>,
}

impl Bridge {
    /// Open the registry in `dir`. The adapter executable sits next to this one.
    pub fn open(dir: &Path, setup: Setup) -> Self {
        let exe = std::env::current_exe()
            .map(|p| p.with_file_name(MCP_EXE))
            .unwrap_or_default();
        Self::with_adapter(dir, exe, setup)
    }

    #[cfg(test)]
    pub(super) fn load(
        dir: &Path,
        db: History,
        exe: PathBuf,
        access: impl Fn() -> Option<(u64, Policy)> + Send + Sync + 'static,
    ) -> Self {
        let setup = Setup {
            db,
            handoffs: Default::default(),
            access: Box::new(access),
            seal: Box::new(super::desktop::TestSeal),
            bot: String::new(),
            relocate: None,
        };
        Self::with_adapter(dir, exe, setup)
    }

    pub fn with_adapter(dir: &Path, exe: PathBuf, setup: Setup) -> Self {
        let Setup {
            db,
            handoffs,
            access,
            seal,
            bot,
            relocate,
        } = setup;
        let bridge = Self {
            store: Arc::new(Store {
                db,
                handoffs,
                access,
                seal,
                bot,
                relocate,
                file: dir.join("mcp.dat"),
                exe,
                live: Mutex::default(),
                draft_signal: Default::default(),
                sends_settled: Default::default(),
                changes: Default::default(),
            }),
            listener: Mutex::default(),
        };
        let mut live = bridge.store.live.lock().unwrap();
        bridge.store.restore_registry(&mut live);
        if live.registry.enabled
            && let Err(e) = bridge.listen(&live.registry.endpoint)
        {
            bridge.store.failed(&mut live, e);
        }
        drop(live);
        bridge
    }

    fn listen(&self, endpoint: &str) -> Result<(), String> {
        if !self.store.exe.is_file() {
            return Err(UNAVAILABLE.into());
        }
        #[cfg(any(windows, target_os = "macos"))]
        {
            let handle = pipe::start(endpoint, self.store.clone()).map_err(|_| BUSY)?;
            *self.listener.lock().unwrap() = Some(handle);
            Ok(())
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = endpoint;
            Err("此版本仅支持 Windows 和 macOS".into())
        }
    }

    fn stop(&self) {
        if let Some(task) = self.listener.lock().unwrap().take() {
            task.abort();
        }
    }

    pub fn shutdown(&self) {
        let mut live = self.store.live.lock().unwrap();
        live.registry.enabled = false;
        live.drafts.clear();
        live.feeds.clear();
        live.rules.clear();
        live.active_transfers.clear();
        live.version = live.version.wrapping_add(1);
        self.stop();
    }

    pub async fn toggle(&self, enabled: bool) -> Result<(), String> {
        // 开关和授权变更串行执行。等待管道退出之前必须释放同步锁。
        let _guard = self.store.changes.lock().await;
        self.set_enabled(enabled)?;
        if !enabled {
            let waiting = self.listener.lock().unwrap().take();
            if let Some(task) = waiting {
                task.abort();
                let _ = task.await;
            }
        }
        Ok(())
    }

    fn set_enabled(&self, enabled: bool) -> Result<(), String> {
        let mut live = self.store.live.lock().unwrap();
        if live.registry.enabled == enabled {
            return Ok(());
        }
        let mut registry = live.registry.clone();
        registry.enabled = enabled;
        if enabled {
            self.listen(&registry.endpoint)?;
        }
        if let Err(e) = self.store.persist(&mut live, registry) {
            if enabled {
                self.stop();
            }
            return Err(e);
        }
        if !enabled {
            live.recent.clear();
            #[cfg(any(windows, target_os = "macos"))]
            live.clients.clear();
        }
        Ok(())
    }

    pub fn observe(&self, notice: &Notice) {
        self.store.observe(notice);
    }

    pub fn wake_outbox(&self) {
        self.store.draft_signal.notify_one();
    }

    #[cfg(test)]
    pub(crate) fn online_peer(&self, key: &str) -> Option<Peer> {
        self.store.live.lock().unwrap().online.get(key).cloned()
    }

    pub fn bind_handle(&self, handle: utalk_core::Handle) {
        let mut live = self.store.live.lock().unwrap();
        live.handle = Some(handle);
        live.version = live.version.wrapping_add(1);
    }

    pub fn offline(&self) {
        let mut live = self.store.live.lock().unwrap();
        live.handle = None;
        live.version = live.version.wrapping_add(1);
        live.online.clear();
        live.active_transfers.clear();
        if live.cancel_pending() {
            self.store.draft_signal.notify_one();
        }
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.stop();
    }
}
