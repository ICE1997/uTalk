//! Keep the user's LAN intent separate from the lifetime of a socket. The
//! connection mutex covers teardown, rebinding and manual disconnect together.
use super::{Connection, Session, SessionMode, start_session};
use crate::error::{CommandError, CommandResult};
use serde::Serialize;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime},
};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::Notify;
use utalk_core::network::{Interface, Plan, Preferences, PreferencesExt, interfaces};
use utalk_storage::{History, Profile};

pub static WAKE: Notify = Notify::const_new();
static FIRST_LOAD: AtomicBool = AtomicBool::new(true);
const PERIOD: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct Link {
    // Picker tokens belong to editor drafts and survive a socket replacement.
    pub(super) picked: Vec<crate::selection::Picked>,
    pub session: Option<Session>,
    lan: Option<(String, Preferences)>,
    plan: Option<Plan>,
    waiting: String,
    last_status: Option<Status>,
    recovery: Recovery,
    pending_change: Option<AdapterChange>,
}

#[derive(Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Recovery {
    wakes: u32,
    adapter_changes: u32,
    interruptions: u32,
    restored: u32,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "LinkStatus"))]
pub struct Status {
    profiles: bool,
    nwt: bool,
    bound: String,
    tcp: bool,
    waiting: String,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "NetworkInfo"))]
#[serde(rename_all = "camelCase")]
pub struct Info {
    prefs: Preferences,
    interfaces: Vec<Interface>,
    status: Status,
    startup: bool,
}

#[derive(PartialEq, Eq)]
enum AdapterChange {
    Unavailable,
    Replacement(Plan),
}

// DHCP/VPN 切换时可能依次读到空列表、临时地址、原地址。
// 只有连续两次看到同一种变化，后台检查才会拆掉仍健康的监听。
fn defer_change(
    pending: &mut Option<AdapterChange>,
    old: Option<&Plan>,
    next: &Result<Plan, String>,
) -> bool {
    let Some(old) = old else { return false };
    let change = match next {
        Ok(plan) if plan.local == old.local && plan.bind == old.bind => return false,
        Ok(plan) => AdapterChange::Replacement(plan.clone()),
        Err(_) => AdapterChange::Unavailable,
    };
    if pending.as_ref() == Some(&change) {
        false
    } else {
        *pending = Some(change);
        true
    }
}
async fn adapters() -> Result<Vec<Interface>, String> {
    tokio::task::spawn_blocking(interfaces)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("读取本机网卡失败。{e}"))
}

// A single OS enumeration error during a background refresh should not
// interrupt ongoing transfers. A successful empty list is still a real loss.
async fn poll_adapters(
    retry: bool,
    mut read: impl AsyncFnMut() -> Result<Vec<Interface>, String>,
) -> Result<Vec<Interface>, String> {
    let first = read().await;
    if first.is_ok() || !retry {
        return first;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    read().await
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
        let mut bound = s.node().addr();
        if self.lan.as_ref().is_some_and(|(_, p)| p.native_only) {
            bound.set_port(9011);
        }
        Status {
            bound: bound.to_string(),
            tcp: s.node().files_enabled(),
            nwt: s.node().nwt_enabled(),
            profiles: s.node().nwt_profiles(),
            waiting: String::new(),
        }
    }

    pub async fn disconnect(&mut self) -> Result<(), String> {
        self.last_status = None;
        self.pending_change = None;
        self.recovery = Recovery::default();
        self.lan = None;
        self.plan = None;
        self.waiting.clear();
        if let Some(mut session) = self.session.take() {
            session.close().await.map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub async fn start_lan(&mut self, app: &AppHandle, nick: String, prefs: Preferences) {
        self.lan = Some((nick, prefs));
        self.check(app, false, false).await;
    }

    async fn check(&mut self, app: &AppHandle, wake: bool, manual: bool) {
        let Some((_, prefs)) = &self.lan else { return };
        let retry = self.session.is_some() && !manual;
        let plan = match poll_adapters(retry, adapters).await {
            Ok(list) => prefs.plan(&list),
            Err(e) => Err(e),
        };
        if retry
            && (!wake || plan.is_err())
            && !self
                .session
                .as_ref()
                .is_some_and(|s| s.node().needs_rebind())
            && defer_change(&mut self.pending_change, self.plan.as_ref(), &plan)
        {
            if wake {
                self.recovery.wakes = self.recovery.wakes.saturating_add(1);
            }
            return;
        }
        // DHCP or a VPN may briefly drop the interface then return on exactly
        // the same IP. Keep live transfers but refresh stale discovery state.
        let resumed = self.pending_change.is_some() && plan.is_ok();
        self.reconcile(app, plan, wake, manual || resumed).await;
    }

    fn publish_status(&mut self, app: &AppHandle, rebound: bool) {
        let status = self.status();
        if rebound || self.last_status.as_ref() != Some(&status) {
            let _ = app.emit("utalk-link", &status);
            self.last_status = Some(status);
        }
    }

    async fn reconcile(
        &mut self,
        app: &AppHandle,
        next: Result<Plan, String>,
        wake: bool,
        manual: bool,
    ) {
        let Some((nick, prefs)) = &self.lan else {
            return;
        };
        self.pending_change = None;
        let mode = if prefs.native_only {
            SessionMode::NativeOnly
        } else {
            SessionMode::Lan
        };
        if wake {
            self.recovery.wakes = self.recovery.wakes.saturating_add(1);
        }
        if let (Ok(plan), Some(old)) = (&next, &self.plan)
            && (plan.local != old.local || plan.bind != old.bind)
        {
            self.recovery.adapter_changes = self.recovery.adapter_changes.saturating_add(1);
        }
        if let (Ok(plan), Some(old), Some(session)) = (&next, &self.plan, &self.session)
            && !session.node().needs_rebind()
            && old.local == plan.local
            && old.nwt == plan.nwt
            && old.bind == plan.bind
        {
            let result = if old.targets != plan.targets || old.department != plan.department {
                session
                    .node()
                    .set_discovery(plan.targets.clone(), plan.department.clone())
                    .await
            } else if manual || wake {
                // Healthy sockets on the same network can retain live transfers.
                session.node().discover().await
            } else {
                // A native listener can recover without replacing the main socket.
                self.publish_status(app, false);
                return;
            };
            if result.is_ok() {
                self.plan = next.ok();
                self.publish_status(app, false);
                return;
            }
        }
        let replacing = self.session.is_some();
        // The old journal is drained before accepting any new online event.
        if let Some(mut old) = self.session.take() {
            let _ = old.close().await;
        }
        self.plan = None;
        let result = match next {
            Ok(plan) => start_session(app, plan.config(nick.clone()), mode)
                .await
                .map(|s| (s, plan))
                .map_err(String::from),
            Err(e) => Err(e),
        };
        match result {
            Ok((session, plan)) => {
                if replacing || !self.waiting.is_empty() {
                    self.recovery.restored = self.recovery.restored.saturating_add(1);
                }
                self.session = Some(session);
                self.plan = Some(plan);
                self.waiting.clear();
            }
            Err(e) => {
                if replacing {
                    self.recovery.interruptions = self.recovery.interruptions.saturating_add(1);
                }
                self.waiting = e;
            }
        }
        self.publish_status(app, self.session.is_some());
    }

    pub async fn refresh(&mut self, app: &AppHandle) -> CommandResult<Status> {
        if self.lan.is_some() {
            self.check(app, false, true).await;
        } else {
            self.session
                .as_ref()
                .ok_or_else(|| CommandError::offline("未连接"))?
                .node()
                .discover()
                .await?;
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
) -> CommandResult<Info> {
    let interfaces = adapters().await?;
    let slot = state.lock().await;
    let prefs = db.network().await.map_err(CommandError::from)?;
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
) -> CommandResult<Info> {
    let interfaces = adapters().await?;
    prefs.validate(&interfaces).map_err(CommandError::invalid)?;
    let mut slot = state.lock().await;
    let old = db.network().await.map_err(CommandError::from)?;
    if slot.lan.is_some() && (prefs.native_only != old.native_only || prefs.nwt != old.nwt) {
        return Err(CommandError::busy("修改连接模式或内网通发现前请断开局域网"));
    }
    if prefs.adapter != old.adapter {
        if slot.lan.is_some() {
            return Err(CommandError::busy("切换网卡前请先断开局域网连接"));
        }
        if !prefs.adapter.is_empty() && !interfaces.iter().any(|i| i.id == prefs.adapter) {
            return Err(CommandError::conflict("网卡已不可用，请重新选择"));
        }
    }
    db.save_network(&prefs).await.map_err(CommandError::from)?;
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

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveRequest {
    old: std::net::SocketAddrV4,
    current: std::net::SocketAddrV4,
    uid: String,
    last: Option<i64>,
    prefer_old: bool,
}
#[tauri::command]
pub async fn merge_native(
    app: AppHandle,
    state: State<'_, Connection>,
    db: State<'_, History>,
    request: MoveRequest,
) -> CommandResult<utalk_storage::Relocated> {
    let MoveRequest {
        old,
        current,
        uid,
        last,
        prefer_old,
    } = request;
    let slot = state.lock().await;
    let session = slot
        .session
        .as_ref()
        .filter(|s| s.echo().is_none())
        .ok_or_else(|| CommandError::offline("请连接局域网"))?;
    session
        .node()
        .check_native_move(old, current, uid.clone())
        .await
        .map_err(|_| CommandError::conflict("新地址尚未就绪或设备已变化，请重新发现"))?;
    let bridge = tauri::Manager::state::<crate::mcp::Bridge>(&app);
    let merged = bridge
        .change_history(
            &[format!("nwt:{old}:{uid}"), format!("nwt:{current}:{uid}")],
            db.merge_native(old, current, &uid, last, prefer_old),
        )
        .await?;
    drop(slot);
    crate::tray::refresh(&app, false).await;
    Ok(merged)
}

#[tauri::command]
pub async fn contact_profiles(db: State<'_, History>) -> CommandResult<Vec<Profile>> {
    db.profiles().await.map_err(CommandError::from)
}

#[tauri::command]
pub async fn save_profile(
    db: State<'_, History>,
    profile: Profile,
) -> CommandResult<Option<Profile>> {
    db.save_profile(profile).await.map_err(CommandError::from)
}

// Driven by the Windows tray integration tests.
#[cfg(all(test, windows))]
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
        local: vec![("loopback".into(), ip, 8)],
    };
    let mut link = Link {
        lan: Some(("测试".into(), Preferences::default())),
        ..Default::default()
    };
    let mut original = None;
    for wake in [false, true, false] {
        link.reconcile(app, Ok(plan.clone()), wake, false).await;
        let session = link
            .session
            .as_ref()
            .ok_or_else(|| format!("没有恢复连接（唤醒标记 {wake}）。{}", link.waiting))?;
        if !session.node().files_enabled() {
            return Err("文件服务没有恢复".into());
        }
        if wake && !session.node().same_session(original.as_ref().unwrap()) {
            return Err("唤醒时重复创建了正常的监听".into());
        }
        original = Some(session.node().clone());
        let expected = session.node().addr();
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
    let mut changed = plan.clone();
    changed.local[0].2 = 24;
    link.reconcile(app, Ok(changed.clone()), false, false).await;
    changed.local[0].0 = "loopback-b".into();
    link.reconcile(app, Ok(changed), false, false).await;
    if link.recovery.wakes != 1
        || link.recovery.adapter_changes != 2
        || link.recovery.interruptions != 1
        || link.recovery.restored != 3
        || !link.status().tcp
    {
        return Err("唤醒、断网或更换网卡未恢复".into());
    }
    link.disconnect().await?;
    link.reconcile(app, Ok(plan), true, false).await;
    if link.active() {
        return Err("手动断开后不应重连".into());
    }

    // Exercise the desktop retry path without advertising to any real adapter.
    let discovery = UdpSocket::bind((ip, 9011))
        .await
        .map_err(|e| e.to_string())?;
    let sessions = UdpSocket::bind((ip, 9012))
        .await
        .map_err(|e| e.to_string())?;
    let standalone = Plan {
        nwt: true,
        department: String::new(),
        bind: SocketAddrV4::new(ip, utalk_core::PORT),
        targets: vec![],
        local: vec![("loopback".into(), ip, 8)],
    };
    link.lan = Some((
        "原生恢复测试".into(),
        Preferences {
            native_only: true,
            ..Default::default()
        },
    ));
    link.reconcile(app, Ok(standalone.clone()), false, false)
        .await;
    if !link.waiting.contains("9011") {
        return Err("发现端口冲突未提示".into());
    }
    drop(discovery);
    link.reconcile(app, Ok(standalone.clone()), false, false)
        .await;
    if !link.waiting.contains("9012") {
        return Err("会话端口冲突未提示".into());
    }
    drop(sessions);
    for wake in [false, true, true] {
        link.reconcile(app, Ok(standalone.clone()), wake, false)
            .await;
        let status = link.status();
        if status.bound != "127.0.0.1:9011" || !status.profiles || !status.nwt || status.tcp {
            return Err(format!("原生监听未恢复 {status:?}"));
        }
    }
    link.disconnect().await?;
    Ok(())
}

#[tauri::command]
pub async fn nwt_contacts(
    db: State<'_, History>,
) -> CommandResult<Vec<utalk_storage::DirectoryEntry>> {
    db.nwt_contacts().await.map_err(CommandError::from)
}
#[tauri::command]
pub async fn clear_nwt(state: State<'_, Connection>, db: State<'_, History>) -> CommandResult<u64> {
    let slot = state.lock().await;
    if slot.active() {
        return Err(CommandError::busy("断开连接后可清空内网通通讯录"));
    }
    db.clear_nwt().await.map_err(CommandError::from)
}

// The export is built entirely from typed, local counters. It never contains
// raw log messages, OS errors, the interface list or user-supplied fields.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    version: &'static str,
    state: LinkState,
    recovery: Recovery,
    native: Option<utalk_core::diagnostics::Snapshot>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum LinkState {
    Disconnected,
    Waiting,
    Local,
    Lan,
}

#[tauri::command]
pub async fn trace_native(state: State<'_, Connection>, enabled: bool) -> CommandResult<()> {
    super::node(&state)
        .await?
        .trace_native(enabled)
        .await
        .map_err(|_| CommandError::conflict("连接已变化，请刷新诊断"))
}

#[tauri::command]
pub async fn network_diagnostics(state: State<'_, Connection>) -> CommandResult<Report> {
    let (status, recovery, node) = {
        let slot = state.lock().await;
        let link = match (slot.lan.is_some(), slot.session.is_some()) {
            (true, true) => LinkState::Lan,
            (true, false) => LinkState::Waiting,
            (false, true) => LinkState::Local,
            (false, false) => LinkState::Disconnected,
        };
        (
            link,
            slot.recovery.clone(),
            slot.session.as_ref().map(|s| s.node().clone()),
        )
    };
    let native = if let Some(h) = node {
        Some(
            tokio::time::timeout(Duration::from_secs(2), h.diagnostics())
                .await
                .map_err(|_| CommandError::busy("诊断请求超时，请稍后重试"))?
                .map_err(|_| CommandError::conflict("连接已变化，请刷新诊断"))?,
        )
    } else {
        None
    };
    Ok(Report {
        version: env!("CARGO_PKG_VERSION"),
        state: status,
        recovery,
        native,
    })
}

fn write_report(
    report: &Report,
    mut path: std::path::PathBuf,
) -> CommandResult<std::path::PathBuf> {
    use std::io::Write;
    if !path.is_absolute() || path.file_name().is_none() {
        return Err(CommandError::invalid("请选择本机文件"));
    }
    if path.extension().is_none() {
        path.set_extension("json");
    }
    if !path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("json"))
    {
        return Err(CommandError::invalid("诊断报告请保存为 .json 文件"));
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| CommandError::invalid("文件名无效"))?;
    let mut temp = tempfile::NamedTempFile::new_in(
        path.parent()
            .ok_or_else(|| CommandError::invalid("目录无效"))?,
    )?;
    serde_json::to_writer_pretty(&mut temp, report)?;
    temp.flush().and_then(|_| temp.as_file().sync_all())?;
    Ok(utalk_core::publish_download(temp.into_temp_path(), name)?)
}

#[tauri::command]
pub async fn export_diagnostics(
    window: tauri::Window,
    state: State<'_, Connection>,
) -> CommandResult<bool> {
    use crate::dialogs::{Picker, pick};
    let report = network_diagnostics(state).await?;
    let Some(path) = pick(&window, Picker::Save("uTalk-网络诊断.json".into()))
        .await?
        .pop()
    else {
        return Ok(false);
    };
    tokio::task::spawn_blocking(move || write_report(&report, path))
        .await
        .map_err(CommandError::from)??;
    Ok(true)
}

#[cfg(test)]
mod diagnostics_tests {
    use super::*;

    #[test]
    fn transient_adapter_loss_gets_one_poll_to_recover() {
        let mut pending = None;
        let first = Plan {
            nwt: true,
            bind: "192.0.2.1:2425".parse().unwrap(),
            department: String::new(),
            local: vec![],
            targets: vec![],
        };
        let mut other = first.clone();
        other.bind = "192.0.2.2:2425".parse().unwrap();
        assert!(defer_change(
            &mut pending,
            Some(&first),
            &Err("DHCP".into())
        ));
        assert!(!defer_change(
            &mut pending,
            Some(&first),
            &Ok(first.clone())
        ));
        pending = None;
        assert!(defer_change(&mut pending, Some(&first), &Ok(other.clone())));
        assert!(!defer_change(&mut pending, Some(&first), &Ok(other)));
    }

    #[test]
    fn a_missing_adapter_does_not_confirm_an_unrelated_address_or_prefix() {
        let old = Plan {
            nwt: true,
            bind: "192.0.2.1:2425".parse().unwrap(),
            department: String::new(),
            local: vec![("ethernet".into(), "192.0.2.1".parse().unwrap(), 24)],
            targets: vec![],
        };
        let mut pending = None;
        let missing = Err("DHCP".to_string());
        let mut next = old.clone();
        next.local[0].0 = "vpn".into();
        assert!(defer_change(&mut pending, Some(&old), &missing));
        assert!(defer_change(&mut pending, Some(&old), &Ok(next.clone())));
        next.local[0].2 = 16;
        assert!(defer_change(&mut pending, Some(&old), &Ok(next.clone())));
        assert!(!defer_change(&mut pending, Some(&old), &Ok(next)));

        // 初次上线及已断网后的恢复无需额外等待。持续不可用也只等一次。
        assert!(!defer_change(&mut pending, None, &Ok(old.clone())));
        assert!(defer_change(&mut pending, Some(&old), &missing));
        assert!(!defer_change(&mut pending, Some(&old), &missing));
    }
    #[tokio::test]
    async fn only_transient_background_read_failures_get_one_retry() {
        let mut values = [
            Err("busy".to_string()),
            Ok(vec![]),
            Ok(vec![]),
            Err("manual".to_string()),
        ]
        .into_iter();
        let mut read = async || values.next().unwrap();
        assert!(poll_adapters(true, &mut read).await.unwrap().is_empty());
        assert!(poll_adapters(true, &mut read).await.unwrap().is_empty());
        assert_eq!(poll_adapters(false, &mut read).await.unwrap_err(), "manual");
    }

    #[test]
    fn export_uses_only_safe_fields_and_preserves_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("私人设备-192.0.2.17.json");
        let r = Report {
            version: env!("CARGO_PKG_VERSION"),
            state: LinkState::Lan,
            recovery: Recovery::default(),
            native: Some(Default::default()),
        };
        std::fs::write(&path, "unchanged").unwrap();
        let copy = write_report(&r, path.clone()).unwrap();
        assert_ne!(copy, path);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "unchanged");
        let body = std::fs::read_to_string(copy).unwrap();
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert!(
            !body.contains("私人设备") && !body.contains("192.0.2.17") && !body.contains("path")
        );
        assert_eq!(json["state"], "lan");
        assert_eq!(json.as_object().unwrap().len(), 4);
        assert!(json["native"]["events"].as_array().unwrap().is_empty());
        assert!(write_report(&r, path.with_extension("txt")).is_err());
    }
}
