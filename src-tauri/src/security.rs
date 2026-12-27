use super::{Connection, History, protection};
use argon2::{
    Argon2, PasswordHasher, PasswordVerifier,
    password_hash::{PasswordHash, SaltString},
};
use rand_core::OsRng;
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::{Manager, State};
use utalk_core::{
    Peer,
    secure::{Identity, Policy},
};
use zeroize::Zeroizing;

#[derive(Default, Serialize, Deserialize, Clone)]
struct Settings {
    policy: Policy,
    previews: bool,
    minutes: u32,
    days: u32,
    verifier: Option<String>,
}
#[derive(Serialize)]
pub struct Info {
    fingerprint: String,
    policy: Policy,
    previews: bool,
    minutes: u32,
    days: u32,
}
struct StateData {
    access_epoch: u64,
    settings: Settings,
    locked: bool,
    last: SystemTime,
    retry: Option<SystemTime>,
}
pub struct Vault {
    pub device: Identity,
    pub bot: Identity,
    path: PathBuf,
    inner: Arc<Mutex<StateData>>,
}
const DOMAIN: &[u8] = b"uTalk/preferences/v1";
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn hash(pin: &str) -> Result<String, String> {
    if !(6..=12).contains(&pin.len()) || !pin.bytes().all(|b| b.is_ascii_digit()) {
        return Err("请输入 6 至 12 位数字 PIN".into());
    }
    Argon2::default()
        .hash_password(pin.as_bytes(), &SaltString::generate(&mut OsRng))
        .map(|hash| hash.to_string())
        .map_err(err)
}
impl StateData {
    fn expired(&mut self) -> bool {
        if self.settings.minutes != 0
            && self.last.elapsed().ok().is_none_or(|elapsed| {
                elapsed >= Duration::from_secs(self.settings.minutes as u64 * 60)
            })
        {
            self.locked = true
        }
        self.locked
    }
    fn verify(&mut self, pin: &str) -> Result<(), String> {
        let Some(hash) = &self.settings.verifier else {
            return Ok(());
        };
        if self.retry.is_some_and(|at| at > SystemTime::now()) {
            return Err("请稍后重试".into());
        }
        if pin.len() > 12
            || Argon2::default()
                .verify_password(pin.as_bytes(), &PasswordHash::new(hash).map_err(err)?)
                .is_err()
        {
            self.retry = Some(SystemTime::now() + Duration::from_secs(2));
            return Err("PIN 不正确，请稍后重试".into());
        }
        self.retry = None;
        Ok(())
    }
}
impl Vault {
    pub fn open(dir: &Path) -> io::Result<Self> {
        let path = dir.join("privacy.dat");
        let settings: Settings = if path.try_exists()? {
            serde_json::from_slice(&protection::crypt(&std::fs::read(&path)?, DOMAIN, false)?)?
        } else {
            Settings::default()
        };
        let locked = settings.verifier.is_some();
        Ok(Self {
            device: protection::identity(dir, "device.key")?,
            bot: protection::identity(dir, "echo.key")?,
            path,
            inner: Arc::new(Mutex::new(StateData {
                access_epoch: 0,
                settings,
                locked,
                last: SystemTime::now(),
                retry: None,
            })),
        })
    }
    fn info(&self) -> Info {
        let state = self.inner.lock().unwrap();
        let s = &state.settings;
        Info {
            fingerprint: self.device.fingerprint(),
            policy: s.policy.clone(),
            previews: s.previews,
            minutes: s.minutes,
            days: s.days,
        }
    }
    fn change(
        &self,
        apply: impl FnOnce(&mut StateData, &mut Settings) -> Result<(), String>,
    ) -> Result<Info, String> {
        let mut state = self.inner.lock().unwrap();
        if state.expired() {
            return Err("应用已锁定".into());
        }
        let mut settings = state.settings.clone();
        apply(&mut state, &mut settings)?;
        let bytes = Zeroizing::new(serde_json::to_vec(&settings).map_err(err)?);
        protection::save(
            &self.path,
            &protection::crypt(&bytes, DOMAIN, true).map_err(err)?,
            true,
        )
        .map_err(err)?;
        state.access_epoch = state.access_epoch.wrapping_add(1);
        state.settings = settings;
        state.last = SystemTime::now();
        drop(state);
        Ok(self.info())
    }
    pub fn policy(&self) -> Policy {
        self.info().policy
    }
    pub fn preview(&self) -> bool {
        let state = self.inner.lock().unwrap();
        state.settings.previews && state.settings.minutes == 0 && !state.locked
    }
    pub async fn cleanup(&self, db: &History) -> Result<u64, String> {
        let days = self.info().days;
        if days == 0 {
            return Ok(0);
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        db.expire_before(now - days as i64 * 86_400_000)
            .await
            .map_err(err)
    }
    // Background queries must not count as user activity or unlock the vault.
    pub fn mcp_access(&self) -> impl Fn() -> Option<(u64, Policy)> + Send + Sync + 'static {
        let inner = self.inner.clone();
        move || {
            let mut state = inner.lock().ok()?;
            (!state.expired()).then(|| (state.access_epoch, state.settings.policy.clone()))
        }
    }
    pub fn locked(&self) -> bool {
        self.inner.lock().unwrap().expired()
    }
}

type Request = tauri::ipc::Invoke<tauri::Wry>;
pub fn guard(handle: impl Fn(Request) -> bool) -> impl Fn(Request) -> bool {
    move |invoke| {
        if !permitted(&invoke) {
            invoke.resolver.reject("应用已锁定");
            return true;
        }
        handle(invoke)
    }
}
fn permitted(invoke: &tauri::ipc::Invoke<tauri::Wry>) -> bool {
    matches!(invoke.message.command(), "lock_status" | "unlock")
        || !invoke.message.webview().state::<Vault>().locked()
}
#[tauri::command]
pub fn lock_status(vault: State<'_, Vault>, active: bool, lock: bool) -> bool {
    let mut state = vault.inner.lock().unwrap();
    if lock && state.settings.minutes > 0 {
        state.locked = true
    }
    if active && !state.expired() {
        state.last = SystemTime::now()
    }
    state.expired()
}
#[tauri::command]
pub async fn unlock(app: tauri::AppHandle, pin: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let vault = app.state::<Vault>();
        let mut state = vault.inner.lock().unwrap();
        state.verify(&Zeroizing::new(pin))?;
        state.last = SystemTime::now();
        state.access_epoch = state.access_epoch.wrapping_add(1);
        state.locked = false;
        Ok(())
    })
    .await
    .map_err(err)?
}
#[tauri::command]
pub fn security_info(vault: State<'_, Vault>) -> Info {
    vault.info()
}
#[tauri::command]
pub async fn set_privacy(
    app: tauri::AppHandle,
    previews: bool,
    minutes: u32,
    days: u32,
    current: String,
    pin: String,
) -> Result<Info, String> {
    if ![0, 1, 5, 15, 30].contains(&minutes) || ![0, 7, 30, 90, 365].contains(&days) {
        return Err("无效的隐私选项".into());
    }
    tokio::task::spawn_blocking(move || {
        let current = Zeroizing::new(current);
        let pin = Zeroizing::new(pin);
        app.state::<Vault>().change(|state, s| {
            if minutes != s.minutes || !pin.is_empty() {
                state.verify(&current)?;
                if minutes == 0 {
                    s.verifier = None
                } else if s.verifier.is_none() || !pin.is_empty() {
                    s.verifier = Some(hash(&pin)?)
                }
            }
            s.minutes = minutes;
            s.days = days;
            s.previews = previews && minutes == 0;
            Ok(())
        })
    })
    .await
    .map_err(err)?
}
#[tauri::command]
pub async fn device_action(
    state: State<'_, Connection>,
    vault: State<'_, Vault>,
    peer: Peer,
    action: String,
    confirm: String,
) -> Result<Info, String> {
    let slot = state.lock().await;
    let info = vault.change(|_, s| {
        let same = |p: &Peer| {
            if p.fingerprint.is_some() {
                p.fingerprint == peer.fingerprint
            } else {
                p.addr == peer.addr && p.user == peer.user && p.host == peer.host
            }
        };
        match action.as_str() {
            "trust" => {
                let k = peer.fingerprint.as_deref().ok_or("对方没有设备指纹")?;
                if k.len() != 64
                    || !k.bytes().all(|b| b.is_ascii_hexdigit())
                    || !k.ends_with(&confirm.trim().to_ascii_lowercase())
                    || confirm.trim().len() != 8
                {
                    return Err("末 8 位不匹配，请重新核对完整指纹".into());
                }
                if s.policy.changed(&peer) || s.policy.blocked(&peer) {
                    return Err("请先核对原设备并在安全设置中解除旧记录".into());
                }
                if !s.policy.trusted.iter().any(same) {
                    s.policy.trusted.push(peer)
                }
            }
            "forget" => s.policy.trusted.retain(|p| !same(p)),
            "block" => {
                if !s.policy.blocked(&peer) {
                    s.policy.blocked.push(peer)
                }
            }
            "unblock" => s.policy.blocked.retain(|p| !same(p)),
            _ => return Err("无效操作".into()),
        }
        Ok(())
    })?;
    if let Some(session) = &slot.session {
        session
            .node
            .set_policy(info.policy.clone())
            .await
            .map_err(err)?;
        if action == "unblock" {
            session.node.discover().await.map_err(err)?
        }
    }
    Ok(info)
}
#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests {
    use super::*;
    #[test]
    fn pin_locks_on_timeout_and_restart_and_limits_failed_attempts() {
        let dir = tempfile::tempdir().unwrap();
        let v = Vault::open(dir.path()).unwrap();
        assert!(hash("short").is_err());
        v.change(|_, s| {
            s.minutes = 1;
            s.verifier = Some(hash("482893")?);
            Ok(())
        })
        .unwrap();
        assert!(!v.locked());
        let read = v.mcp_access();
        let idle = v.inner.lock().unwrap().last;
        assert!(read().is_some());
        assert_eq!(v.inner.lock().unwrap().last, idle);
        v.inner.lock().unwrap().last -= Duration::from_secs(62);
        assert!(read().is_none());
        assert!(v.locked());
        let reopened = Vault::open(dir.path()).unwrap();
        assert!(reopened.locked());
        let mut s = reopened.inner.lock().unwrap();
        assert!(s.verify("000000").is_err());
        assert!(s.verify("482893").is_err());
        s.retry = None;
        s.verify("482893").unwrap()
    }
}
