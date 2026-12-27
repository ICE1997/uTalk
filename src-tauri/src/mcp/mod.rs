//! The desktop controls local access. Only clients with direct execution grants can write.
use crate::{protection, security::Vault};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use tauri::State;
use utalk_core::{Peer, secure::Policy};
use utalk_storage::{History, journal::Notice};
use zeroize::Zeroizing;

#[cfg(all(test, windows))]
mod assistant_tests;
pub(crate) mod attachments;
#[cfg(all(test, windows))]
mod codex_tests;
pub(crate) mod drafts;
mod events;
#[cfg(windows)]
mod pipe;
mod query;
mod scopes;
#[cfg(all(test, windows))]
mod tests;
mod transfers;
mod workflow;

const DOMAIN: &[u8] = b"uTalk/local-mcp/v1";
const DENIED: &str = "连接未授权、已过期或应用已锁定";
const MISSING: &str = "找不到该 MCP 授权，请刷新后重试";
const UNAVAILABLE: &str = "请将同版本的 utalk-mcp.exe 放在 uTalk.exe 旁边";
const BAD_QUERY: &str = "查询参数无效或超出授权范围";
const STORAGE: &str = "无法读取本机记录";
const DAY: i64 = 86_400_000;
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
fn identifier() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Scope {
    key: String,
    id: String,
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Root {
    identity: [u8; 32],
    id: String,
    path: PathBuf,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Rights {
    action_keyword: Option<String>,
    tools: Option<Vec<String>>,
    expires_at: Option<i64>,
    can_group: bool,
    can_members: bool,
    can_attach: bool,
    all_conversations: bool,
    any_file: bool,
    roots: Vec<Root>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Grant {
    #[serde(default)]
    rights: Rights,
    id: String,
    name: String,
    days: u32,
    scopes: Vec<Scope>,
    #[serde(default)]
    scope_generation: u64,
    #[serde(default)]
    can_draft: bool,
    digest: [u8; 32],
}
#[derive(Clone, Serialize, Deserialize)]
struct Registry {
    #[serde(default)]
    direct: bool,
    endpoint: String,
    enabled: bool,
    grants: Vec<Grant>,
}
impl Default for Registry {
    fn default() -> Self {
        Self {
            direct: true,
            endpoint: identifier(),
            enabled: false,
            grants: vec![],
        }
    }
}

#[derive(Serialize, Clone)]
struct Log {
    at: i64,
    name: String,
    tool: String,
    count: usize,
    ok: bool,
    elapsed_ms: u64,
    error: Option<&'static str>,
}
#[derive(Default)]
struct Live {
    rules: VecDeque<workflow::Candidate>,
    active_transfers: HashMap<String, transfers::Snapshot>,
    feeds: HashMap<String, events::Feed>,
    drafts: VecDeque<drafts::Draft>,
    handle: Option<utalk_core::Handle>,
    actions_changed: bool,
    has_queued_texts: bool,
    desktop: std::sync::Weak<tauri::AppHandle>,
    registry: Registry,
    version: u64,
    logs: VecDeque<Log>,
    recent: HashMap<String, i64>,
    #[cfg(windows)]
    clients: HashMap<String, Vec<pipe::Client>>,
    online: HashMap<String, Peer>,
    warning: Option<String>,
}

struct Store {
    db: History,
    access: Box<dyn Fn() -> Option<(u64, Policy)> + Send + Sync>,
    file: PathBuf,
    exe: PathBuf,
    live: Mutex<Live>,
    draft_signal: tokio::sync::Notify,
    changes: tokio::sync::Mutex<()>,
}
pub struct Bridge {
    store: Arc<Store>,
    listener: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Live {
    fn connected(&self, id: &str) -> bool {
        #[cfg(windows)]
        {
            self.registry.enabled
                && self
                    .clients
                    .get(id)
                    .is_some_and(|clients| clients.iter().any(pipe::Client::running))
        }
        #[cfg(not(windows))]
        {
            let _ = id;
            false
        }
    }
    fn forget(&mut self, id: &str) {
        self.recent.remove(id);
        #[cfg(windows)]
        self.clients.remove(id);
    }
}
impl Store {
    fn observe(&self, notice: &Notice) {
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
                let l = &mut *live;
                if !l.registry.grants.is_empty()
                    && (peer.changed
                        || l.online.get(key).is_some_and(|old| {
                            old.fingerprint != peer.fingerprint || old.nwt_uid != peer.nwt_uid
                        }))
                {
                    l.version = l.version.wrapping_add(1);
                }
                l.online.retain(|_, p| p.addr != peer.addr);
                l.online.insert(key.clone(), peer.clone());
                if l.has_queued_texts {
                    self.draft_signal.notify_one();
                }
            }
            Notice::Offline { key, .. } => {
                live.online.remove(key);
            }
            _ => {}
        }
    }
    fn failed(&self, live: &mut Live, reason: String) {
        let mut saved = live.registry.clone();
        saved.enabled = false;
        if self.persist(live, saved).is_err() {
            live.registry.enabled = false;
            live.drafts.clear();
            self.draft_signal.notify_one();
            live.version = live.version.wrapping_add(1);
            live.warning = Some(format!(
                "{reason}。本次已停用，但未能保存关闭状态，请检查本地存储。"
            ));
        } else {
            live.warning = Some(reason);
        }
    }
    fn persist(&self, live: &mut Live, registry: Registry) -> Result<(), String> {
        let bytes = Zeroizing::new(serde_json::to_vec(&registry).map_err(|_| "无法保存授权")?);
        let sealed = protection::crypt(&bytes, DOMAIN, true).map_err(|_| "无法保护授权")?;
        protection::save(&self.file, &sealed, true).map_err(|_| "无法写入本机授权设置")?;
        live.version = live.version.wrapping_add(1);
        // A newly edited or reset credential must never inherit pending requests.
        if live.invalidate_drafts(&registry) {
            self.draft_signal.notify_one();
        }
        live.feeds.clear();
        live.rules.clear();
        live.active_transfers.clear();
        live.registry = registry;
        live.warning = None;
        Ok(())
    }
    fn config(&self, endpoint: &str, client: &mut Grant) -> Result<String, String> {
        if !self.exe.is_file() {
            return Err(UNAVAILABLE.into());
        }
        let mut random = Zeroizing::new([0u8; 32]);
        OsRng
            .try_fill_bytes(random.as_mut_slice())
            .map_err(|_| "无法生成凭据")?;
        let secret = Zeroizing::new(
            random
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
        );
        client.digest = Sha256::digest(secret.as_bytes()).into();
        let key = format!("utalk-{}", &client.id[..8]);
        Ok(serde_json::to_string_pretty(&json!({"mcpServers":{(key):{
            "command":self.exe,"args":["--endpoint",endpoint],"env":{"UTALK_MCP_TOKEN":secret.as_str()}
        }}})).map_err(|_|"无法生成配置")?)
    }
}

impl Bridge {
    pub fn open(dir: &Path, db: History, vault: &Vault) -> Self {
        let exe = std::env::current_exe()
            .map(|p| p.with_file_name("utalk-mcp.exe"))
            .unwrap_or_default();
        Self::load(dir, db, exe, vault.mcp_access())
    }
    fn load(
        dir: &Path,
        db: History,
        exe: PathBuf,
        access: impl Fn() -> Option<(u64, Policy)> + Send + Sync + 'static,
    ) -> Self {
        let file = dir.join("mcp.dat");
        let mut live = Live::default();
        let mut migrated = false;
        if file.exists() {
            let loaded = std::fs::read(&file)
                .and_then(|bytes| protection::crypt(&bytes, DOMAIN, false))
                .and_then(|bytes| {
                    serde_json::from_slice::<Registry>(&bytes).map_err(std::io::Error::other)
                });
            match loaded {
                Ok(mut saved) => {
                    if !saved.direct {
                        migrated = true;
                        // Draft access was never authorization to submit. Keep
                        // credentials, scope aliases and read-only permissions.
                        for client in &mut saved.grants {
                            client.can_draft = false;
                            let r = &mut client.rights;
                            r.can_group = false;
                            r.can_attach = false;
                            r.any_file = false;
                            r.all_conversations = false;
                            r.roots.clear();
                            r.action_keyword = None;
                            if let Some(tools) = &mut r.tools {
                                tools.retain(|tool| query::read_tool(tool));
                            }
                        }
                        saved.direct = true;
                    }
                    live.registry = saved;
                }
                Err(_) => {
                    live.warning =
                        Some("本机授权无法解密，已关闭 MCP。重新启用会重置旧授权。".into())
                }
            }
        }
        let bridge = Self {
            store: Arc::new(Store {
                db,
                access: Box::new(access),
                file,
                exe,
                live: Mutex::new(live),
                draft_signal: Default::default(),
                changes: Default::default(),
            }),
            listener: Mutex::default(),
        };
        let mut live = bridge.store.live.lock().unwrap();
        if migrated {
            let registry = live.registry.clone();
            if let Err(e) = bridge.store.persist(&mut live, registry) {
                // The same restrictive migration will run again at next launch.
                live.warning = Some(format!("{e}。旧授权已限制为只读。"));
            }
        }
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
        #[cfg(windows)]
        {
            let handle = pipe::start(endpoint, self.store.clone())
                .map_err(|_| "无法独占本机 MCP 管道，请检查是否已有 uTalk 在运行")?;
            *self.listener.lock().unwrap() = Some(handle);
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = endpoint;
            Err("此版本仅支持 Windows".into())
        }
    }
    fn stop(&self) {
        if let Some(task) = self.listener.lock().unwrap().take() {
            task.abort();
        }
    }
    pub fn shutdown(&self) {
        let mut l = self.store.live.lock().unwrap();
        l.registry.enabled = false;
        l.drafts.clear();
        l.feeds.clear();
        l.rules.clear();
        l.active_transfers.clear();
        l.version = l.version.wrapping_add(1);
        self.stop();
    }
    async fn toggle(&self, enabled: bool) -> Result<(), String> {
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
            #[cfg(windows)]
            live.clients.clear();
        }
        Ok(())
    }
    pub fn observe(&self, notice: &Notice) {
        self.store.observe(notice);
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
    fn status(&self) -> Value {
        let l = self.store.live.lock().unwrap();
        let clients: Vec<_> = l
            .registry
            .grants
            .iter()
            .map(|client| {
                let keys = client.scopes.iter().map(|s| &s.key).collect::<Vec<_>>();
                json!({
                    "id":client.id, "name":client.name, "days":client.days, "keys":keys,
                    "can_draft":client.can_draft, "tools":client.rights.tools, "expires_at":client.rights.expires_at,"action_keyword":client.rights.action_keyword,
                    "can_group":client.rights.can_group, "can_members":client.rights.can_members,
                    "all_conversations":client.rights.all_conversations, "any_file":client.rights.any_file,
                    "can_attach":client.rights.can_attach, "roots":client.rights.roots.iter().map(|r|json!({"id":r.id,"path":r.path})).collect::<Vec<_>>(),
                    "last_used":l.recent.get(&client.id), "connected":client.active() && l.connected(&client.id)
                })
            })
            .collect();
        json!({
            "enabled":l.registry.enabled, "available":cfg!(windows)&&self.store.exe.is_file(),
            "clients":clients, "path":self.store.exe, "logs":l.logs, "warning":l.warning
        })
    }
    #[cfg(test)]
    async fn grant(
        &self,
        id: Option<String>,
        name: String,
        keys: Vec<String>,
        days: u32,
        can_draft: bool,
    ) -> Result<Value, String> {
        self.authorize(id, name, keys, days, can_draft, Rights::default())
            .await
    }
    async fn authorize(
        &self,
        id: Option<String>,
        name: String,
        keys: Vec<String>,
        days: u32,
        can_draft: bool,
        mut rights: Rights,
    ) -> Result<Value, String> {
        let _guard = self.store.changes.lock().await;
        let name = name.trim();
        if name.is_empty()
            || name.chars().count() > 32
            || name.chars().any(char::is_control)
            || !(1..=90).contains(&days)
            || keys.is_empty() != rights.all_conversations
            || keys.len() > 128
            || keys.iter().collect::<HashSet<_>>().len() != keys.len()
            || keys.iter().any(|k| k.is_empty() || k.len() > 2048)
        {
            return Err(
                "请设置 1–32 字的名称、1–90 天时间范围，并选择全部会话或 1–128 个不同的会话".into(),
            );
        }
        if rights
            .expires_at
            .is_some_and(|t| t <= now() || t > 253402300799999)
        {
            return Err("授权到期时间必须在未来".into());
        }
        if let Some(tools) = &mut rights.tools {
            tools.sort_unstable();
            if tools.is_empty()
                || tools.windows(2).any(|w| w[0] == w[1])
                || tools.iter().any(|t| !query::known(t))
            {
                return Err("请至少选择一个有效工具，且不可重复".into());
            }
        }
        workflow::validate(&mut rights)?;
        if !rights.all_conversations && can_draft && keys.iter().all(|k| k.starts_with("room:")) {
            return Err("单聊发送权限需要至少选择一个单聊会话".into());
        }
        if !rights.all_conversations
            && (rights.can_group || rights.can_members)
            && !keys.iter().any(|k| k.starts_with("room:"))
        {
            return Err("请至少选择一个群聊".into());
        }
        if rights.can_attach {
            if !(can_draft || rights.can_group) {
                return Err("请先开启单聊或群聊发送权限".into());
            }
            if rights.any_file {
                rights.roots.clear();
            } else if !(1..=8).contains(&rights.roots.len()) {
                return Err("请选择 1–8 个目录或允许直接指定本机文件".into());
            }
        } else {
            rights.any_file = false;
            rights.roots.clear();
        }
        if !rights.all_conversations {
            let known = self.store.directory(&keys).await?;
            if keys.iter().any(|k| !known.contains_key(k)) {
                return Err("授权对象不可用、未加入群聊或身份有变，请刷新后选择".into());
            }
        }
        let mut l = self.store.live.lock().unwrap();
        if !l.registry.enabled || (self.store.access)().is_none() {
            return Err(DENIED.into());
        }
        let mut data = l.registry.clone();
        if data
            .grants
            .iter()
            .any(|g| Some(&g.id) != id.as_ref() && g.name.to_lowercase() == name.to_lowercase())
        {
            return Err("已有同名连接".into());
        }
        let mut client = if let Some(ref id) = id {
            let pos = data
                .grants
                .iter()
                .position(|c| c.id == *id)
                .ok_or(MISSING)?;
            data.grants.remove(pos)
        } else {
            if data.grants.len() >= 16 {
                return Err("最多允许 16 个客户端".into());
            }
            Grant {
                id: identifier(),
                name: String::new(),
                days,
                scopes: vec![],
                scope_generation: 0,
                can_draft,
                rights: Rights::default(),
                digest: [0; 32],
            }
        };
        client.name = name.into();
        client.days = days;
        client.can_draft = can_draft;
        for root in &mut rights.roots {
            if let Some(old) = client
                .rights
                .roots
                .iter()
                .find(|r| r.path == root.path && r.identity == root.identity)
            {
                root.id.clone_from(&old.id);
            }
        }
        if client.rights.all_conversations != rights.all_conversations {
            client.scope_generation = client.scope_generation.wrapping_add(1);
        }
        client.rights = rights;
        client.scopes = keys
            .into_iter()
            .map(|key| {
                let id = client
                    .scopes
                    .iter()
                    .find(|s| s.key == key)
                    .map(|s| s.id.clone())
                    .unwrap_or_else(identifier);
                Scope { key, id }
            })
            .collect();
        let config = if id.is_none() {
            Some(self.store.config(&data.endpoint, &mut client)?)
        } else {
            None
        };
        data.grants.push(client);
        self.store.persist(&mut l, data)?;
        Ok(json!({"config":config}))
    }
    fn change(&self, id: &str, reset: bool) -> Result<Value, String> {
        let mut l = self.store.live.lock().unwrap();
        let mut data = l.registry.clone();
        let index = data.grants.iter().position(|g| g.id == id).ok_or(MISSING)?;
        let result = if reset {
            if !data.enabled {
                return Err(DENIED.into());
            }
            let config = self.store.config(&data.endpoint, &mut data.grants[index])?;
            json!({"config":config})
        } else {
            data.grants.remove(index);
            Value::Null
        };
        self.store.persist(&mut l, data)?;
        l.forget(id);
        Ok(result)
    }
    // Invalidate before changing the identity/content of a thread, including
    // while the bridge is off. A crash must never expand a persisted grant.
    pub async fn change_history<T>(
        &self,
        keys: &[String],
        operation: impl Future<Output = Result<T, utalk_storage::Error>>,
    ) -> Result<T, String> {
        let _guard = self.store.changes.lock().await;
        let previous = {
            let mut l = self.store.live.lock().unwrap();
            let old = l.registry.clone();
            let mut data = old.clone();
            if keys.is_empty() {
                // Restoring a backup must revoke even an empty dynamic grant.
                data.grants.clear();
            } else {
                data.grants.retain_mut(|grant| {
                    if grant.rights.all_conversations {
                        // Merging two endpoints changes the identity of historical
                        // references. Resolve all aliases again after the merge.
                        grant.scope_generation = grant.scope_generation.wrapping_add(1);
                        true
                    } else {
                        grant.scopes.retain(|s| !keys.contains(&s.key));
                        !grant.scopes.is_empty()
                    }
                });
            }
            if data.grants != old.grants {
                self.store.persist(&mut l, data)?;
                Some((old, l.version))
            } else {
                None
            }
        };
        let outcome = operation.await;
        if let Some((old, revision)) = previous {
            let mut l = self.store.live.lock().unwrap();
            // Failed database transactions retain their old grants unless
            // the user has changed access in the meantime.
            if outcome.is_err() && revision == l.version {
                self.store.persist(&mut l, old)?;
            } else {
                for grant in old.grants {
                    if !l.registry.grants.iter().any(|g| g.id == grant.id) {
                        l.forget(&grant.id);
                    }
                }
            }
        }
        outcome.map_err(|e| e.to_string())
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        self.stop();
    }
}

#[tauri::command]
pub fn mcp_status(bridge: State<'_, Bridge>) -> Value {
    bridge.status()
}
#[tauri::command]
pub async fn mcp_toggle(bridge: State<'_, Bridge>, enabled: bool) -> Result<(), String> {
    bridge.toggle(enabled).await
}
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn mcp_grant(
    bridge: State<'_, Bridge>,
    id: Option<String>,
    name: String,
    keys: Vec<String>,
    days: u32,
    can_draft: Option<bool>,
    can_group: Option<bool>,
    can_members: Option<bool>,
    can_attach: Option<bool>,
    all_conversations: Option<bool>,
    any_file: Option<bool>,
    roots: Option<Vec<PathBuf>>,
    tools: Option<Vec<String>>,
    expires_at: Option<i64>,
    action_keyword: Option<String>,
) -> Result<Value, String> {
    let mut rights = Rights {
        action_keyword,
        tools,
        expires_at,
        can_group: can_group.unwrap_or(false),
        can_members: can_members.unwrap_or(false),
        can_attach: can_attach.unwrap_or(false),
        all_conversations: all_conversations.unwrap_or(false),
        any_file: any_file.unwrap_or(false),
        roots: vec![],
    };
    if rights.can_attach && !rights.any_file {
        let paths = roots.unwrap_or_default();
        if paths.len() > 8 {
            return Err("最多允许 8 个目录".into());
        }
        rights.roots = tokio::task::spawn_blocking(move || {
            let mut seen = HashSet::new();
            paths
                .into_iter()
                .map(|path| {
                    let root = Root::new(path)?;
                    if !seen.insert(root.path.to_string_lossy().to_lowercase()) {
                        return Err("目录重复".into());
                    }
                    Ok(root)
                })
                .collect::<Result<Vec<Root>, String>>()
        })
        .await
        .map_err(|_| "目录校验失败")??;
    }
    bridge
        .authorize(id, name, keys, days, can_draft.unwrap_or(false), rights)
        .await
}
#[tauri::command]
pub fn mcp_reset(bridge: State<'_, Bridge>, id: String) -> Result<Value, String> {
    bridge.change(&id, true)
}
#[tauri::command]
pub fn mcp_revoke(bridge: State<'_, Bridge>, id: String) -> Result<(), String> {
    bridge.change(&id, false).map(|_| ())
}
#[tauri::command]
pub async fn mcp_locate(bridge: State<'_, Bridge>, reference: String) -> Result<Value, String> {
    bridge.store.locate(&reference).await
}
