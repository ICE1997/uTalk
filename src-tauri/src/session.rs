//! Desktop session lifetime. A connection owns one engine, event writer and dispatcher.
use crate::{
    events::write_events, loopback::loopback, network, outbox, rooms, security, selection,
};
use tauri::{AppHandle, Manager, State};
use tokio::{
    sync::{Mutex, mpsc},
    task::JoinHandle,
};
use utalk_core::{Config, Handle, secure};
use utalk_service::Delivery;
use utalk_storage::{History, journal::Journal};

pub(super) struct Session {
    pub(super) node: Handle,
    pub(super) picked: Vec<selection::Picked>,
    pub(super) echo: Option<Handle>,
    pub(super) delivery: Delivery,
    writer: JoinHandle<Result<(), String>>,
}
pub(super) type Connection = Mutex<network::Link>;

impl Session {
    pub(super) async fn close(self) -> Result<(), String> {
        self.delivery.stop();
        let result = self.node.stop().await;
        if let Some(bot) = self.echo {
            let _ = bot.stop().await;
        }
        // Stopping the network drops the last sender. Drain all queued messages
        // before another session opens or the runtime exits.
        self.writer.await.map_err(|e| e.to_string())??;
        result.map_err(|e| e.to_string())
    }
}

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
) -> Result<network::Status, String> {
    let mut slot = state.lock().await;
    if slot.active() {
        return Err("请先断开当前连接".into());
    }
    Config::validate_nick(&nick).map_err(|e| e.to_string())?;
    if local {
        slot.session = Some(start_session(&app, Config::local(nick), SessionMode::Local).await?);
    } else {
        let prefs = db.network().await.map_err(|e| e.to_string())?;
        slot.start_lan(&app, nick, prefs).await;
    }
    Ok(slot.status())
}

pub(super) enum SessionMode {
    Local,
    Lan,
    NativeOnly,
}

pub(super) async fn start_session(
    app: &AppHandle,
    mut cfg: Config,
    mode: SessionMode,
) -> Result<Session, String> {
    let local = matches!(mode, SessionMode::Local);
    let mut book = app
        .state::<History>()
        .book()
        .await
        .map_err(|e| e.to_string())?;
    book.seats
        .retain(|_, s| (s.native.is_none() && s.room.member(rooms::BOT).is_some()) == local);
    let roster = utalk_service::Roster::from(&book);
    let vault = app.state::<security::Vault>();
    let (echo, origin) = if local {
        let (bot, origin) = loopback(&book, vault.bot.clone())
            .await
            .map_err(|e| e.to_string())?;
        cfg.targets.push(bot.addr());
        (Some(bot), Some(origin))
    } else {
        (None, None)
    };
    let (tx, rx) = mpsc::unbounded_channel();
    let emit = move |event| {
        let _ = tx.send(event);
    };
    let result = if matches!(mode, SessionMode::NativeOnly) {
        utalk_core::start_native_only(cfg, book, vault.policy(), emit).await
    } else {
        secure::start(cfg, book, vault.device.clone(), vault.policy(), emit).await
    };
    let node = match result {
        Ok(node) => node,
        Err(e) => {
            if let Some(bot) = echo {
                let _ = bot.stop().await;
            }
            return Err(e.to_string());
        }
    };
    if let Ok(limits) = app.state::<History>().transfer_limits().await {
        let _ = node.set_transfer_limits(limits).await;
    }
    if !local && let Ok((status, sign, photo)) = app.state::<History>().own_card().await {
        let _ = node.update_card(status, sign, photo).await;
    }
    let addr = node.addr();
    if let Some(origin) = origin {
        let _ = origin.send(addr);
    }
    let journal = Journal::new(
        app.state::<History>().inner().clone(),
        echo.as_ref().map(Handle::addr),
    );
    let delivery = outbox::start(app, &node, roster);
    let writer = tokio::spawn(write_events(
        app.clone(),
        node.clone(),
        journal,
        rx,
        delivery.clone(),
    ));
    let session = Session {
        node,
        echo,
        writer,
        delivery,
        picked: Vec::new(),
    };
    if let Err(e) = session.node.discover().await {
        let _ = session.close().await;
        return Err(e.to_string());
    }
    Ok(session)
}

pub(super) async fn node(state: &Connection) -> Result<Handle, String> {
    state
        .lock()
        .await
        .session
        .as_ref()
        .map(|s| s.node.clone())
        .ok_or_else(|| "未连接".into())
}
#[tauri::command]
pub(super) async fn refresh(
    app: AppHandle,
    state: State<'_, Connection>,
) -> Result<network::Status, String> {
    state.lock().await.refresh(&app).await
}
#[tauri::command]
pub(super) async fn disconnect(state: State<'_, Connection>) -> Result<(), String> {
    shutdown(&state).await
}
