//! Keep the user's LAN intent separate from the lifetime of a socket. The
//! connection mutex covers teardown, rebinding and manual disconnect together.
use super::{Connection, Session, start_session};
use serde::Serialize;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime},
};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::Notify;
use utalk_core::network::{Interface, Plan, Preferences, interfaces};
use utalk_storage::{History, Profile};

pub static WAKE: Notify = Notify::const_new();
static FIRST_LOAD: AtomicBool = AtomicBool::new(true);
const PERIOD: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct Link {
    pub session: Option<Session>,
    lan: Option<(String, Preferences)>,
    plan: Option<Plan>,
    waiting: String,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct Status {
    profiles: bool,
    nwt: bool,
    bound: String,
    tcp: bool,
    waiting: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    prefs: Preferences,
    interfaces: Vec<Interface>,
    status: Status,
    startup: bool,
}

async fn adapters() -> Result<Vec<Interface>, String> {
    tokio::task::spawn_blocking(interfaces)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("读取本机网卡失败。{e}"))
}

impl Link {
    pub fn active(&self) -> bool {
        self.session.is_some() || self.lan.is_some()
    }

    pub fn status(&self) -> Status {
        let Some(s) = &self.session else {
            return Status {
                waiting: self.waiting.clone(),
                ..Default::default()
            };
        };
        Status {
            bound: s.node.addr().to_string(),
            tcp: s.node.files_enabled(),
            nwt: s.node.nwt_enabled(),
            profiles: s.node.nwt_profiles(),
            waiting: String::new(),
        }
    }

    pub async fn disconnect(&mut self) -> Result<(), String> {
        self.lan = None;
        self.plan = None;
        self.waiting.clear();
        if let Some(session) = self.session.take() {
            session.close().await?;
        }
        Ok(())
    }

    pub async fn start_lan(&mut self, app: &AppHandle, nick: String, prefs: Preferences) {
        self.lan = Some((nick, prefs));
        self.check(app, false, false).await;
    }

    async fn check(&mut self, app: &AppHandle, wake: bool, manual: bool) {
        let Some((_, prefs)) = &self.lan else { return };
        let plan = match adapters().await {
            Ok(list) => prefs.plan(&list),
            Err(e) => Err(e),
        };
        self.reconcile(app, plan, wake, manual).await;
    }

    async fn reconcile(
        &mut self,
        app: &AppHandle,
        next: Result<Plan, String>,
        wake: bool,
        manual: bool,
    ) {
        let Some((nick, _)) = &self.lan else { return };
        let previous = self.status();
        if let (Ok(plan), Some(old), Some(session)) = (&next, &self.plan, &self.session)
            && !wake
            && !session.node.needs_rebind()
            && old.local == plan.local
            && old.nwt == plan.nwt
            && old.department == plan.department
            && old.bind == plan.bind
        {
            let result = if old.targets != plan.targets {
                session.node.set_targets(plan.targets.clone()).await
            } else if manual {
                session.node.discover().await
            } else {
                return;
            };
            if result.is_ok() {
                self.plan = next.ok();
                return;
            }
        }
        // The old journal is drained before accepting any new online event.
        if let Some(old) = self.session.take() {
            let _ = old.close().await;
        }
        self.plan = None;
        let result = match next {
            Ok(plan) => start_session(app, plan.config(nick.clone()), false)
                .await
                .map(|s| (s, plan)),
            Err(e) => Err(e),
        };
        match result {
            Ok((session, plan)) => {
                self.session = Some(session);
                self.plan = Some(plan);
                self.waiting.clear();
            }
            Err(e) => self.waiting = e,
        }
        let status = self.status();
        if status != previous || self.session.is_some() {
            let _ = app.emit("utalk-link", status);
        }
    }

    pub async fn refresh(&mut self, app: &AppHandle) -> Result<Status, String> {
        if self.lan.is_some() {
            self.check(app, false, true).await;
        } else {
            self.session
                .as_ref()
                .ok_or("未连接")?
                .node
                .discover()
                .await
                .map_err(|e| e.to_string())?;
        }
        Ok(self.status())
    }
}

pub async fn monitor(app: AppHandle) {
    let mut last = SystemTime::now();
    loop {
        let wake = tokio::select! {
            _=WAKE.notified()=>true,
            _=tokio::time::sleep(PERIOD)=>last.elapsed().map_or(true,|gap|gap>PERIOD*4),
        };
        last = SystemTime::now();
        app.state::<Connection>()
            .lock()
            .await
            .check(&app, wake, false)
            .await;
    }
}

#[tauri::command]
pub async fn network_info(
    state: State<'_, Connection>,
    db: State<'_, History>,
    initialize: Option<bool>,
) -> Result<Info, String> {
    let interfaces = adapters().await?;
    let slot = state.lock().await;
    let prefs = db.network().await.map_err(|e| e.to_string())?;
    let startup =
        initialize == Some(true) && FIRST_LOAD.swap(false, Ordering::Relaxed) && prefs.auto_connect;
    Ok(Info {
        prefs,
        interfaces,
        status: slot.status(),
        startup,
    })
}

#[tauri::command]
pub async fn configure_network(
    app: AppHandle,
    state: State<'_, Connection>,
    db: State<'_, History>,
    prefs: Preferences,
) -> Result<Info, String> {
    let interfaces = adapters().await?;
    prefs.validate(&interfaces)?;
    let mut slot = state.lock().await;
    let old = db.network().await.map_err(|e| e.to_string())?;
    if slot.lan.is_some() && (prefs.nwt != old.nwt || prefs.department != old.department) {
        return Err("修改内网通发现或部门前请断开局域网".into());
    }
    if prefs.adapter != old.adapter {
        if slot.lan.is_some() {
            return Err("切换网卡前请先断开局域网连接".into());
        }
        if !prefs.adapter.is_empty() && !interfaces.iter().any(|i| i.id == prefs.adapter) {
            return Err("网卡已不可用，请重新选择".into());
        }
    }
    db.save_network(&prefs).await.map_err(|e| e.to_string())?;
    if let Some((_, current)) = slot.lan.as_mut() {
        *current = prefs.clone();
        slot.reconcile(&app, prefs.plan(&interfaces), false, false)
            .await;
    }
    Ok(Info {
        prefs,
        interfaces,
        status: slot.status(),
        startup: false,
    })
}

#[tauri::command]
pub async fn contact_profiles(db: State<'_, History>) -> Result<Vec<Profile>, String> {
    db.profiles().await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn save_profile(
    db: State<'_, History>,
    profile: Profile,
) -> Result<Option<Profile>, String> {
    db.save_profile(profile).await.map_err(|e| e.to_string())
}

#[cfg(test)]
pub async fn verify_recovery(app: &AppHandle) -> Result<(), String> {
    use std::net::{Ipv4Addr, SocketAddrV4};
    use tokio::net::UdpSocket;
    let ip = Ipv4Addr::LOCALHOST;
    let socket = UdpSocket::bind((ip, 0)).await.map_err(|e| e.to_string())?;
    let target = SocketAddrV4::new(ip, socket.local_addr().unwrap().port());
    let plan = Plan {
        nwt: false,
        department: String::new(),
        bind: SocketAddrV4::new(ip, 0),
        targets: vec![target],
        local: vec![ip],
    };
    let mut link = Link {
        lan: Some(("测试".into(), Preferences::default())),
        ..Default::default()
    };
    for wake in [false, true, false] {
        link.reconcile(app, Ok(plan.clone()), wake, false).await;
        let session = link
            .session
            .as_ref()
            .ok_or_else(|| format!("没有恢复连接（唤醒标记 {wake}）。{}", link.waiting))?;
        if !session.node.files_enabled() {
            return Err("文件服务没有恢复".into());
        }
        let expected = session.node.addr();
        tokio::time::timeout(Duration::from_secs(3), async {
            let mut buf = [0; 1024];
            loop {
                let (n, sender) = socket.recv_from(&mut buf).await.unwrap();
                if sender == expected.into() && n > 0 {
                    break;
                }
            }
        })
        .await
        .map_err(|_| "未收到定向发现报文")?;
        if wake {
            link.reconcile(app, Err("断网".into()), false, false).await;
            if link.session.is_some() || link.status().waiting != "断网" {
                return Err("掉线状态错误".into());
            }
        }
    }
    link.disconnect().await?;
    link.reconcile(app, Ok(plan), true, false).await;
    if link.active() {
        return Err("手动断开后不应重连".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn nwt_contacts(
    db: State<'_, History>,
) -> Result<Vec<utalk_storage::DirectoryEntry>, String> {
    db.nwt_contacts().await.map_err(|e| e.to_string())
}
#[tauri::command]
pub async fn import_nwt(
    db: State<'_, History>,
    cards: Vec<utalk_storage::AddressCard>,
) -> Result<usize, String> {
    db.import_nwt(cards).await.map_err(|e| e.to_string())
}
#[tauri::command]
pub async fn clear_nwt(
    state: State<'_, Connection>,
    db: State<'_, History>,
) -> Result<u64, String> {
    let slot = state.lock().await;
    if slot.active() {
        return Err("断开连接后可清空内网通通讯录".into());
    }
    db.clear_nwt().await.map_err(|e| e.to_string())
}
