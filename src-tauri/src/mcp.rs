//! Tauri adapter of `utalk-mcp-host`: settings commands, the folder picker,
//! window events and the per-user protection of the grant registry.
use crate::error::CommandResult;
use crate::{dialogs, protection, security::Vault, settings};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Weak},
};
use tauri::{AppHandle, Emitter, Manager, State};
use utalk_mcp_host::{Desktop, GrantSettings, Pending, Seal, Setup};
use utalk_storage::{History, journal::Notice};

pub use utalk_mcp_host::Bridge;

struct Sealer(Arc<protection::Protection>);

impl Seal for Sealer {
    fn seal(&self, data: &[u8], purpose: &[u8]) -> std::io::Result<zeroize::Zeroizing<Vec<u8>>> {
        self.0.crypt(data, purpose, true)
    }

    fn open(&self, data: &[u8], purpose: &[u8]) -> std::io::Result<zeroize::Zeroizing<Vec<u8>>> {
        self.0.crypt(data, purpose, false)
    }
}

pub fn open(dir: &Path, db: History, vault: &Vault, handoffs: utalk_service::Handoffs) -> Bridge {
    let relocate = std::env::current_exe()
        .is_ok_and(|exe| settings::temporary_location(&exe))
        .then_some(settings::MOVE_FIRST);
    Bridge::open(
        dir,
        Setup {
            db,
            handoffs,
            access: Box::new(vault.mcp_access()),
            seal: Box::new(Sealer(vault.protection.clone())),
            bot: vault.bot.fingerprint(),
            relocate,
        },
    )
}

/// Holds the application weakly: the application owns the bridge.
struct Window(Weak<AppHandle>);

impl Desktop for Window {
    fn notice(&self, notice: &Notice) {
        if let Some(app) = self.0.upgrade() {
            let _ = app.emit("utalk-event", notice);
        }
    }

    fn outbox_changed(&self, key: &str) {
        if let Some(app) = self.0.upgrade() {
            let _ = app.emit("utalk-outbox", key);
        }
    }

    fn queue_changed(&self, key: &str) -> Pending {
        let app = self.0.upgrade();
        let key = key.to_owned();
        Box::pin(async move {
            if let Some(app) = app {
                crate::outbox::queue_changed(&app, &key).await;
            }
        })
    }

    fn sends_changed(&self) {
        if let Some(app) = self.0.upgrade() {
            let _ = app.emit("mcp-sends", ());
        }
    }

    fn reminders_changed(&self) {
        if let Some(app) = self.0.upgrade() {
            let _ = app.emit("utalk-reminder", ());
        }
    }
}

/// Runs for the life of the application, which this task keeps alive.
pub async fn monitor(app: AppHandle) {
    let app = Arc::new(app);
    let bridge = app.state::<Bridge>();
    bridge.monitor(Arc::new(Window(Arc::downgrade(&app)))).await;
}

#[tauri::command]
pub async fn mcp_pick_root(window: tauri::Window) -> CommandResult<Option<String>> {
    let Some(path) = dialogs::pick(&window, dialogs::Picker::AttachmentRoot)
        .await?
        .pop()
    else {
        return Ok(None);
    };
    Ok(utalk_mcp_host::checked_root(path).await.map(Some)?)
}

#[tauri::command]
pub fn mcp_status(bridge: State<'_, Bridge>) -> Value {
    bridge.status()
}

#[tauri::command]
pub async fn mcp_toggle(bridge: State<'_, Bridge>, enabled: bool) -> CommandResult<()> {
    Ok(bridge.toggle(enabled).await?)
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
) -> CommandResult<Value> {
    Ok(bridge
        .save_settings(GrantSettings {
            id,
            name,
            keys,
            days,
            can_draft,
            can_group,
            can_members,
            can_attach,
            all_conversations,
            any_file,
            roots,
            tools,
            expires_at,
            action_keyword,
        })
        .await?)
}

#[tauri::command]
pub fn mcp_reset(bridge: State<'_, Bridge>, id: String) -> CommandResult<Value> {
    Ok(bridge.reset_credentials(&id)?)
}

#[tauri::command]
pub fn mcp_revoke(bridge: State<'_, Bridge>, id: String) -> CommandResult<()> {
    Ok(bridge.revoke(&id)?)
}

#[tauri::command]
pub async fn mcp_locate(bridge: State<'_, Bridge>, reference: String) -> CommandResult<Value> {
    Ok(bridge.locate(&reference).await?)
}

#[tauri::command]
pub async fn mcp_retry_send(
    bridge: State<'_, Bridge>,
    send_id: String,
    members: Vec<String>,
) -> CommandResult<()> {
    Ok(bridge.retry_send(&send_id, members).await?)
}

#[tauri::command]
pub fn mcp_sends(bridge: State<'_, Bridge>) -> CommandResult<Vec<Value>> {
    Ok(bridge.desktop_drafts()?)
}
