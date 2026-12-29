//! Desktop session lifetime. A connection owns one engine, event writer and dispatcher.
use crate::error::{CommandError, CommandResult};
use crate::{events, loopback::loopback, network, outbox, rooms, security};
use tauri::{AppHandle, Manager, State};
use tokio::sync::Mutex;
use utalk_core::{Config, Handle};
use utalk_service::session::{Echo, Options, Transport};
use utalk_storage::History;

pub(super) use utalk_service::Session;
pub(super) type Connection = Mutex<network::Link>;

pub(super) async fn shutdown(state: &Connection) -> Result<(), String> {
    let mut slot = state.lock().await;
    slot.disconnect().await
}

#[tauri::command]
pub(super) fn device_nickname() -> String {
    utalk_core::device_nickname()
}

#[tauri::command]
pub(super) async fn connect(
    app: AppHandle,
    state: State<'_, Connection>,
    db: State<'_, History>,
    nick: String,
    local: bool,
) -> CommandResult<network::Status> {
    let mut slot = state.lock().await;
    if slot.active() {
        return Err(CommandError::busy("请先断开当前连接"));
    }
    Config::validate_nick(&nick).map_err(CommandError::from)?;
    if local {
        slot.session = Some(start_session(&app, Config::local(nick), SessionMode::Local).await?);
    } else {
        let prefs = db.network().await.map_err(CommandError::from)?;
        slot.start_lan(&app, nick, prefs).await;
    }
    Ok(slot.status())
}

pub(super) enum SessionMode {
    Local,
    Lan,
    NativeOnly,
}

/// Adapts the desktop state to a service session: the room book for this
/// mode, the vault's identities and policy, and the window and MCP sinks.
pub(super) async fn start_session(
    app: &AppHandle,
    config: Config,
    mode: SessionMode,
) -> CommandResult<Session> {
    let local = matches!(mode, SessionMode::Local);
    let history = app.state::<History>().inner().clone();
    let mut book = history.book().await.map_err(CommandError::from)?;
    book.seats
        .retain(|_, s| (s.native.is_none() && s.room.member(rooms::BOT).is_some()) == local);
    let vault = app.state::<security::Vault>();
    let echo = if local {
        let (handle, ready) = loopback(&book, vault.bot.clone())
            .await
            .map_err(CommandError::from)?;
        Some(Echo { handle, ready })
    } else {
        None
    };
    let transport = if matches!(mode, SessionMode::NativeOnly) {
        Transport::NativeOnly
    } else {
        Transport::Secure(vault.device.clone())
    };
    let options = Options {
        config,
        transport,
        book,
        policy: vault.policy(),
        bot: vault.bot.fingerprint(),
        echo,
        publish_card: !local,
        handoffs: app.state::<utalk_service::Handoffs>().inner().clone(),
    };
    let sink = (
        (events::Ui::new(app.clone()), events::Mcp(app.clone())),
        crate::logging::Log::default(),
    );
    Session::start(options, history, outbox::Desktop(app.clone()), sink)
        .await
        .map_err(CommandError::from)
}

pub(super) async fn node(state: &Connection) -> CommandResult<Handle> {
    state
        .lock()
        .await
        .session
        .as_ref()
        .map(|s| s.node().clone())
        .ok_or_else(|| CommandError::offline("未连接"))
}
#[tauri::command]
pub(super) async fn refresh(
    app: AppHandle,
    state: State<'_, Connection>,
) -> CommandResult<network::Status> {
    state.lock().await.refresh(&app).await
}
#[tauri::command]
pub(super) async fn disconnect(state: State<'_, Connection>) -> CommandResult<()> {
    Ok(shutdown(&state).await?)
}
