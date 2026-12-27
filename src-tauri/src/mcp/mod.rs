//! 桌面端负责授权和本机管道。设置入口保留历史字段名，内部按实际权限命名。
#[cfg(all(test, any(windows, target_os = "macos")))]
use crate::{protection, security::Vault};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::State;
use utalk_core::{Peer, secure::Policy};
use utalk_storage::History;
#[cfg(all(test, any(windows, target_os = "macos")))]
use utalk_storage::journal::Notice;

#[cfg(all(test, any(windows, target_os = "macos")))]
mod assistant_tests;
pub(crate) mod attachments;
mod authorization;
mod bridge;
// Drives the Windows Codex app-server with a System32 sandbox.
#[cfg(all(test, windows))]
mod codex_tests;
pub(crate) mod drafts;
mod events;
mod history;
#[cfg(any(windows, target_os = "macos"))]
mod pipe;
mod query;
mod registry;
mod scopes;
#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests;
mod transfers;
mod workflow;

const DOMAIN: &[u8] = b"uTalk/local-mcp/v1";
const DENIED: &str = "连接未授权、已过期或应用已锁定";
const MISSING: &str = "找不到该 MCP 授权，请刷新后重试";
#[cfg(not(target_os = "macos"))]
const UNAVAILABLE: &str = "请将同版本的 utalk-mcp.exe 放在 uTalk.exe 旁边";
#[cfg(target_os = "macos")]
const UNAVAILABLE: &str = "未找到同版本的 utalk-mcp，请重新安装 uTalk";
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
    // 已有 mcp.dat 和设置界面沿用 can_draft，旧记录缺失此字段时默认不允许发送。
    #[serde(default, rename = "can_draft")]
    can_send_direct: bool,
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
    #[cfg(any(windows, target_os = "macos"))]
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
        #[cfg(any(windows, target_os = "macos"))]
        {
            self.registry.enabled
                && self
                    .clients
                    .get(id)
                    .is_some_and(|clients| clients.iter().any(pipe::Client::running))
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = id;
            false
        }
    }

    fn forget(&mut self, id: &str) {
        self.recent.remove(id);
        #[cfg(any(windows, target_os = "macos"))]
        self.clients.remove(id);
    }
}

impl Grant {
    /// 为设置页面列出授权范围，不返回凭据摘要和目录身份。
    fn public_status(&self, live: &Live) -> Value {
        let keys = self
            .scopes
            .iter()
            .map(|scope| &scope.key)
            .collect::<Vec<_>>();
        let roots = self
            .rights
            .roots
            .iter()
            .map(|root| json!({ "id": root.id, "path": root.path }))
            .collect::<Vec<_>>();
        json!({
            "id": self.id,
            "name": self.name,
            "days": self.days,
            "keys": keys,
            "can_draft": self.can_send_direct,
            "tools": self.rights.tools,
            "expires_at": self.rights.expires_at,
            "action_keyword": self.rights.action_keyword,
            "can_group": self.rights.can_group,
            "can_members": self.rights.can_members,
            "all_conversations": self.rights.all_conversations,
            "any_file": self.rights.any_file,
            "can_attach": self.rights.can_attach,
            "roots": roots,
            "last_used": live.recent.get(&self.id),
            "connected": self.active() && live.connected(&self.id)
        })
    }
}

impl Bridge {
    fn status(&self) -> Value {
        let live = self.store.live.lock().unwrap();
        let clients = live
            .registry
            .grants
            .iter()
            .map(|grant| grant.public_status(&live))
            .collect::<Vec<_>>();
        json!({
            "enabled": live.registry.enabled,
            "available": cfg!(any(windows, target_os = "macos")) && self.store.exe.is_file(),
            "clients": clients,
            "path": self.store.exe,
            "logs": live.logs,
            "warning": live.warning
        })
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
// Tauri 按参数名接收已发布的 canDraft 等字段。进入业务层后统一使用 Authorization。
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
        .save_grant(authorization::Authorization {
            id,
            name,
            keys,
            days,
            can_send_direct: can_draft.unwrap_or(false),
            rights,
        })
        .await
}
#[tauri::command]
pub fn mcp_reset(bridge: State<'_, Bridge>, id: String) -> Result<Value, String> {
    bridge.reset_credentials(&id)
}
#[tauri::command]
pub fn mcp_revoke(bridge: State<'_, Bridge>, id: String) -> Result<(), String> {
    bridge.revoke(&id)
}
#[tauri::command]
pub async fn mcp_locate(bridge: State<'_, Bridge>, reference: String) -> Result<Value, String> {
    bridge.store.locate(&reference).await
}
