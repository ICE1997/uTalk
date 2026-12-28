use super::{Connection, History, protection};
use crate::error::{CommandError, CommandResult};
use argon2::{
    Argon2, PasswordHasher, PasswordVerifier,
    password_hash::{PasswordHash, SaltString},
};
use rand_core::OsRng;
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::SeqCst},
    },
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
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "SecurityInfo"))]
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
    gate: Arc<Gate>,
}
/// A lock-free copy of the lock state for the IPC guard, which runs for every
/// command and must never wait behind PIN hashing or a settings write.
/// `StateData` stays authoritative and republishes after each change.
#[derive(Default)]
struct Gate {
    locked: AtomicBool,
    minutes: AtomicU32,
    last: AtomicU64,
}
pub struct Vault {
    pub device: Identity,
    pub bot: Identity,
    /// Seals this vault's records and, for the MCP host, the grant registry.
    pub protection: Arc<protection::Protection>,
    path: PathBuf,
    inner: Arc<Mutex<StateData>>,
    gate: Arc<Gate>,
    // Serializes settings writes without holding the state lock during I/O.
    writer: Mutex<()>,
}
const DOMAIN: &[u8] = b"uTalk/preferences/v1";
fn hash(pin: &str) -> CommandResult<String> {
    if !(6..=12).contains(&pin.len()) || !pin.bytes().all(|b| b.is_ascii_digit()) {
        return Err(CommandError::invalid("请输入 6 至 12 位数字 PIN"));
    }
    Argon2::default()
        .hash_password(pin.as_bytes(), &SaltString::generate(&mut OsRng))
        .map(|hash| hash.to_string())
        .map_err(CommandError::text)
}
fn millis(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}
fn timed_out(minutes: u32, last: SystemTime) -> bool {
    minutes != 0
        && last
            .elapsed()
            .ok()
            .is_none_or(|elapsed| elapsed >= Duration::from_secs(minutes as u64 * 60))
}
impl Gate {
    fn locked(&self) -> bool {
        if self.locked.load(SeqCst) {
            return true;
        }
        let minutes = self.minutes.load(SeqCst);
        let last = UNIX_EPOCH + Duration::from_millis(self.last.load(SeqCst));
        timed_out(minutes, last)
    }
}
const WRONG_PIN: &str = "PIN 不正确，请稍后重试";
const RETRY_DELAY: Duration = Duration::from_secs(2);
impl StateData {
    fn publish(&self) {
        self.gate.last.store(millis(self.last), SeqCst);
        self.gate.minutes.store(self.settings.minutes, SeqCst);
        self.gate.locked.store(self.locked, SeqCst);
    }
    fn expired(&mut self) -> bool {
        if !self.locked && timed_out(self.settings.minutes, self.last) {
            self.locked = true;
            self.publish();
        }
        self.locked
    }
}
impl Vault {
    pub fn open(dir: &Path, protection: Arc<protection::Protection>) -> io::Result<Self> {
        let path = dir.join("privacy.dat");
        let settings: Settings = if path.try_exists()? {
            serde_json::from_slice(&protection.crypt(&std::fs::read(&path)?, DOMAIN, false)?)?
        } else {
            Settings::default()
        };
        let locked = settings.verifier.is_some();
        let gate = Arc::new(Gate::default());
        let state = StateData {
            access_epoch: 0,
            settings,
            locked,
            last: SystemTime::now(),
            retry: None,
            gate: gate.clone(),
        };
        state.publish();
        Ok(Self {
            device: protection.identity(dir, "device.key")?,
            bot: protection.identity(dir, "echo.key")?,
            protection,
            path,
            inner: Arc::new(Mutex::new(state)),
            gate,
            writer: Mutex::new(()),
        })
    }
    /// Check a PIN without holding the state lock during Argon2. Only one
    /// attempt can start per delay: the delay is claimed before hashing and
    /// cleared only on success. `then` runs under the same lock as the final
    /// check, so the verifier cannot change in between.
    fn verify_pin<T>(&self, pin: &str, then: impl FnOnce(&mut StateData) -> T) -> CommandResult<T> {
        let hash = {
            let mut state = self.inner.lock().unwrap();
            match state.settings.verifier.clone() {
                None => return Ok(then(&mut state)),
                Some(_) if state.retry.is_some_and(|at| at > SystemTime::now()) => {
                    return Err(CommandError::busy("请稍后重试"));
                }
                Some(hash) => {
                    state.retry = Some(SystemTime::now() + RETRY_DELAY);
                    hash
                }
            }
        };
        let correct = pin.len() <= 12
            && PasswordHash::new(&hash).is_ok_and(|parsed| {
                Argon2::default()
                    .verify_password(pin.as_bytes(), &parsed)
                    .is_ok()
            });
        let mut state = self.inner.lock().unwrap();
        if !correct || state.settings.verifier.as_deref() != Some(hash.as_str()) {
            state.retry = Some(SystemTime::now() + RETRY_DELAY);
            return Err(CommandError::invalid(WRONG_PIN));
        }
        state.retry = None;
        Ok(then(&mut state))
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
    /// Settings change only here. The writer lock keeps changes ordered while
    /// encryption and the durable write run without the state lock.
    fn change(
        &self,
        apply: impl FnOnce(&mut Settings) -> CommandResult<()>,
    ) -> CommandResult<Info> {
        let _writer = self.writer.lock().unwrap();
        let mut settings = {
            let mut state = self.inner.lock().unwrap();
            if state.expired() {
                return Err(CommandError::locked());
            }
            state.settings.clone()
        };
        apply(&mut settings)?;
        let bytes = Zeroizing::new(serde_json::to_vec(&settings).map_err(CommandError::from)?);
        protection::save(
            &self.path,
            &self
                .protection
                .crypt(&bytes, DOMAIN, true)
                .map_err(CommandError::from)?,
            true,
        )
        .map_err(CommandError::from)?;
        let mut state = self.inner.lock().unwrap();
        state.access_epoch = state.access_epoch.wrapping_add(1);
        state.settings = settings;
        state.last = SystemTime::now();
        state.publish();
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
    pub async fn cleanup(&self, db: &History) -> CommandResult<u64> {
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
            .map_err(CommandError::from)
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
    /// The guard's view. Never waits for the state lock.
    fn is_locked(&self) -> bool {
        self.gate.locked()
    }
}

type Request = tauri::ipc::Invoke<tauri::Wry>;
pub fn guard(handle: impl Fn(Request) -> bool) -> impl Fn(Request) -> bool {
    move |invoke| {
        if !permitted(&invoke) {
            invoke.resolver.reject(CommandError::locked());
            return true;
        }
        handle(invoke)
    }
}
// Without a vault (startup failed) nothing is permitted.
fn permitted(invoke: &tauri::ipc::Invoke<tauri::Wry>) -> bool {
    let webview = invoke.message.webview();
    let Some(vault) = webview.try_state::<Vault>() else {
        return false;
    };
    matches!(invoke.message.command(), "lock_status" | "unlock") || !vault.is_locked()
}
#[tauri::command]
pub fn lock_status(vault: State<'_, Vault>, active: bool, lock: bool) -> bool {
    update_lock(&vault, active, lock)
}
fn update_lock(vault: &Vault, active: bool, lock: bool) -> bool {
    let mut state = vault.inner.lock().unwrap();
    if lock && state.settings.minutes > 0 {
        state.locked = true
    }
    if active && !state.expired() {
        state.last = SystemTime::now()
    }
    let locked = state.expired();
    state.publish();
    locked
}
#[tauri::command]
pub async fn unlock(app: tauri::AppHandle, pin: String) -> CommandResult<()> {
    tokio::task::spawn_blocking(move || {
        app.state::<Vault>()
            .verify_pin(&Zeroizing::new(pin), |state| {
                state.last = SystemTime::now();
                state.access_epoch = state.access_epoch.wrapping_add(1);
                state.locked = false;
                state.publish();
            })
    })
    .await
    .map_err(CommandError::from)?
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
) -> CommandResult<Info> {
    if ![0, 1, 5, 15, 30].contains(&minutes) || ![0, 7, 30, 90, 365].contains(&days) {
        return Err(CommandError::invalid("无效的隐私选项"));
    }
    tokio::task::spawn_blocking(move || {
        let current = Zeroizing::new(current);
        let pin = Zeroizing::new(pin);
        let vault = app.state::<Vault>();
        // Argon2 runs outside every lock; the change re-checks what it relied on.
        let (before, protected) = {
            let state = vault.inner.lock().unwrap();
            (state.settings.minutes, state.settings.verifier.is_some())
        };
        let needs_pin = minutes != before || !pin.is_empty();
        if needs_pin {
            vault.verify_pin(&current, |_| ())?;
        }
        let verifier = if needs_pin && minutes != 0 && (!protected || !pin.is_empty()) {
            Some(hash(&pin)?)
        } else {
            None
        };
        vault.change(|s| {
            if s.minutes != before || s.verifier.is_some() != protected {
                return Err(CommandError::conflict("隐私设置已变化，请重试"));
            }
            if needs_pin {
                if minutes == 0 {
                    s.verifier = None
                } else if let Some(verifier) = verifier {
                    s.verifier = Some(verifier)
                }
            }
            s.minutes = minutes;
            s.days = days;
            s.previews = previews && minutes == 0;
            Ok(())
        })
    })
    .await
    .map_err(CommandError::from)?
}
#[tauri::command]
pub async fn device_action(
    state: State<'_, Connection>,
    vault: State<'_, Vault>,
    peer: Peer,
    action: String,
    confirm: String,
) -> CommandResult<Info> {
    let slot = state.lock().await;
    let info = vault.change(|s| {
        let same = |p: &Peer| {
            if p.fingerprint.is_some() {
                p.fingerprint == peer.fingerprint
            } else {
                p.addr == peer.addr && p.user == peer.user && p.host == peer.host
            }
        };
        match action.as_str() {
            "trust" => {
                let k = peer
                    .fingerprint
                    .as_deref()
                    .ok_or_else(|| CommandError::invalid("对方没有设备指纹"))?;
                if k.len() != 64
                    || !k.bytes().all(|b| b.is_ascii_hexdigit())
                    || !k.ends_with(&confirm.trim().to_ascii_lowercase())
                    || confirm.trim().len() != 8
                {
                    return Err(CommandError::invalid("末 8 位不匹配，请重新核对完整指纹"));
                }
                if s.policy.changed(&peer) || s.policy.blocked(&peer) {
                    return Err(CommandError::conflict(
                        "请先核对原设备并在安全设置中解除旧记录",
                    ));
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
            _ => return Err(CommandError::invalid("无效操作")),
        }
        Ok(())
    })?;
    if let Some(session) = &slot.session {
        session
            .node()
            .set_policy(info.policy.clone())
            .await
            .map_err(CommandError::from)?;
        if action == "unblock" {
            session
                .node()
                .discover()
                .await
                .map_err(CommandError::from)?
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
        let v = Vault::open(
            dir.path(),
            protection::Protection::prepare(dir.path()).unwrap(),
        )
        .unwrap();
        assert!(hash("short").is_err());
        v.change(|s| {
            s.minutes = 1;
            s.verifier = Some(hash("482893")?);
            Ok(())
        })
        .unwrap();
        assert!(!v.locked());
        assert!(!v.is_locked());
        let read = v.mcp_access();
        let idle = v.inner.lock().unwrap().last;
        assert!(read().is_some());
        assert_eq!(v.inner.lock().unwrap().last, idle);
        {
            let mut state = v.inner.lock().unwrap();
            state.last -= Duration::from_secs(62);
            state.publish();
        }
        // The guard sees the idle timeout without anything taking the lock.
        assert!(v.is_locked());
        assert!(read().is_none());
        assert!(v.locked());
        let reopened = Vault::open(
            dir.path(),
            protection::Protection::prepare(dir.path()).unwrap(),
        )
        .unwrap();
        assert!(reopened.locked());
        assert!(reopened.is_locked());
        assert!(reopened.verify_pin("000000", |_| ()).is_err());
        assert!(reopened.verify_pin("482893", |_| ()).is_err());
        reopened.inner.lock().unwrap().retry = None;
        reopened.verify_pin("482893", |_| ()).unwrap();
    }

    #[test]
    fn guard_state_does_not_wait_for_the_vault_lock() {
        let dir = tempfile::tempdir().unwrap();
        let v = Vault::open(
            dir.path(),
            protection::Protection::prepare(dir.path()).unwrap(),
        )
        .unwrap();
        assert!(!v.is_locked());
        let held = v.inner.lock().unwrap();
        // A PIN check or settings write holding the lock must not block IPC.
        assert!(!v.is_locked());
        drop(held);
        update_lock(&v, false, true);
        assert!(!v.is_locked(), "lock without a timeout is ignored");
        v.change(|s| {
            s.minutes = 5;
            s.verifier = Some(hash("482893")?);
            Ok(())
        })
        .unwrap();
        assert!(!v.is_locked());
        update_lock(&v, false, true);
        assert!(v.is_locked());
        v.verify_pin("482893", |state| {
            state.locked = false;
            state.publish();
        })
        .unwrap();
        assert!(!v.is_locked());
    }
}
