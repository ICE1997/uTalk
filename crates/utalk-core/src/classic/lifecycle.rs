//! Start and recover native listeners independently from the primary socket.
use super::Discovery;
use crate::{
    Addr, Config, Engine, Event, OwnCard, PORT, Signal,
    classic::directory::{Settings, TTL, Worker},
    diagnostics,
};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::net::TcpListener;
use utalk_protocol::nwt as wire;

impl Discovery {
    // A dead session leaves its file endpoint unusable. Release both
    // resources while retaining the independent discovery socket.
    pub(super) fn disable_profiles(&mut self) {
        self.worker = None;
        self.listener = None;
    }

    /// Release both native ports before returning, so a restart can rebind them.
    pub(crate) async fn close(mut self) {
        self.listener = None;
        if let Some(worker) = self.worker.take() {
            worker.shutdown().await;
        }
    }

    async fn enable_profiles(
        &mut self,
        cfg: &Config,
        files: bool,
        active: Arc<AtomicBool>,
        diagnostics: diagnostics::History,
        card: &OwnCard,
    ) -> io::Result<()> {
        let listener = if files {
            Some(TcpListener::bind(Addr::new(*cfg.bind.ip(), 0)).await?)
        } else {
            None
        };
        let port = listener
            .as_ref()
            .map(|l| l.local_addr())
            .transpose()?
            .map(|a| a.port())
            .unwrap_or(0);
        let mut worker = Worker::start(Settings {
            diagnostics,
            bind: *cfg.bind.ip(),
            device: self.device,
            instance: self.session,
            name: cfg.nick.clone(),
            department: cfg.department.clone(),
            port,
        })
        .await?;
        worker
            .profile(card.clone(), cfg.department.clone())
            .map_err(io::Error::other)?;
        self.listener = listener;
        worker.active = active.clone();
        for (&ip, seen) in &self.seen {
            if seen.transport && seen.when.elapsed() < TTL {
                // 重建原生监听时沿用上次收到对方报文的时间，不能给旧地址续期。
                worker.observe_at(ip, &seen.uid, self.network(ip), seen.when);
            }
        }
        self.worker = Some(worker);
        active.store(true, Ordering::Relaxed);
        Ok(())
    }
}

impl Engine {
    /// A busy native port should never restart the main socket or unrelated transfers.
    pub(crate) async fn ensure_directory(&mut self) -> bool {
        if !self.cfg.nwt || !(self.cfg.bind.port() == PORT || self.cfg.bind.ip().is_loopback()) {
            return false;
        }
        let retry = self.discovery.recovery.next.take().is_some();
        if self.security.policy.require_secure {
            if let Some(native) = self.discovery.native.take() {
                native.close().await;
            }
            self.discovery
                .recovery
                .enabled
                .store(false, Ordering::Relaxed);
            self.discovery.recovery.attempts = 0;
            return false;
        }
        let mut restored = false;
        if self.discovery.native.is_none() {
            match Discovery::bind(
                *self.cfg.bind.ip(),
                wire::PORT,
                self.discovery.recovery.node.as_deref(),
                self.discovery.recovery.role,
            )
            .await
            {
                Ok(n) => {
                    self.discovery.native = Some(n);
                    self.discovery
                        .recovery
                        .enabled
                        .store(true, Ordering::Relaxed);
                    restored = true;
                }
                Err(e) => {
                    self.diagnostics.record(Signal::DiscoveryUnavailable);
                    if !retry {
                        self.port_warning("UDP 9011", &e);
                    }
                    self.discovery.recovery.failed();
                    return false;
                }
            }
        }
        let n = self.discovery.native.as_mut().unwrap();
        if n.worker.is_none() && (self.cfg.bind.port() == PORT || cfg!(test)) {
            if let Err(e) = n
                .enable_profiles(
                    &self.cfg,
                    self.pool.listener.is_some() || self.socket.is_none(),
                    self.discovery.recovery.active.clone(),
                    self.diagnostics.clone(),
                    &self.discovery.card,
                )
                .await
            {
                self.diagnostics.record(Signal::SessionUnavailable);
                if !retry {
                    self.port_warning("UDP 9012", &e);
                }
                self.discovery.recovery.failed();
                return restored;
            }
            restored = true;
        }
        if restored && retry {
            self.diagnostics.record(Signal::ListenerRestored);
        }
        if let Some(detail) = self.discovery.recovery.warned.take() {
            (self.emit)(Event::Resolved { detail });
        }
        self.discovery.recovery.attempts = 0;
        restored
    }

    fn port_warning(&mut self, port: &str, e: &io::Error) {
        let detail = port_warning(port, e);
        self.discovery.recovery.warned = Some(detail.clone());
        (self.emit)(Event::Warning { detail });
    }

    pub(crate) fn discovery_failed(&mut self) {
        self.discovery.native = None;
        self.discovery
            .recovery
            .enabled
            .store(false, Ordering::Relaxed);
        self.disable_native_chat(None);
        self.diagnostics.record(Signal::DiscoveryUnavailable);
        self.discovery.recovery.failed();
    }

    pub(crate) fn refresh_directory(&mut self) {
        if let Some(worker) = self
            .discovery
            .native
            .as_ref()
            .and_then(|n| n.worker.as_ref())
        {
            worker.refresh();
            self.refresh_rosters();
        }
    }

    pub(crate) fn reset_directory(&mut self) {
        self.disable_native_chat(None);
        if let Some(n) = &mut self.discovery.native {
            n.seen.clear();
            if n.worker.as_ref().is_some_and(|w| !w.reset()) {
                n.disable_profiles();
            }
        }
    }
}

/// The usual cause on one machine is 内网通 itself, which holds the same ports.
/// Windows reports a socket bound with SO_EXCLUSIVEADDRUSE as access denied.
fn port_warning(port: &str, e: &io::Error) -> String {
    let taken = e.kind() == io::ErrorKind::AddrInUse
        || (cfg!(windows) && e.kind() == io::ErrorKind::PermissionDenied);
    if taken {
        format!("{port} 已被占用，可能是本机的内网通在运行，退出它后自动恢复")
    } else {
        format!("内网通端口 {port} 不可用，将自动重试。{e}")
    }
}

#[cfg(test)]
#[test]
fn a_taken_port_names_the_likely_holder() {
    let taken = io::Error::from(io::ErrorKind::AddrInUse);
    assert_eq!(
        port_warning("UDP 9011", &taken),
        "UDP 9011 已被占用，可能是本机的内网通在运行，退出它后自动恢复"
    );
    let other = io::Error::other("网卡已禁用");
    assert_eq!(
        port_warning("UDP 9012", &other),
        "内网通端口 UDP 9012 不可用，将自动重试。网卡已禁用"
    );
}
