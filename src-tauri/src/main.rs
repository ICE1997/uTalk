#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::net::SocketAddrV4;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::{
    sync::{Mutex, mpsc},
    task::JoinHandle,
};
use utalk_core::{Config, Event, Handle, start};
use utalk_storage::{
    History, Page, Thread,
    journal::{Journal, Notice},
};

struct Session {
    node: Handle,
    echo: Option<Handle>,
    writer: JoinHandle<Result<(), String>>,
}
type Connection = Mutex<Option<Session>>;

impl Session {
    async fn close(self) -> Result<(), String> {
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

async fn shutdown(state: &Connection) -> Result<(), String> {
    let mut slot = state.lock().await;
    if let Some(session) = slot.take() {
        session.close().await?;
    }
    Ok(())
}

// Local tests exercise the real wire codec and sockets without a LAN broadcast.
async fn loopback() -> Result<Handle, utalk_core::Error> {
    let (tx, mut rx) = mpsc::channel(32);
    let bot = start(Config::local("回声助手".into()), move |event| {
        if let Event::Incoming { addr, text, .. } = event {
            let _ = tx.try_send((addr, text));
        }
    })
    .await?;
    let handle = bot.clone();
    tokio::spawn(async move {
        while let Some((addr, text)) = rx.recv().await {
            let _ = handle.send(addr, text).await;
        }
    });
    Ok(bot)
}

async fn write_events(
    app: AppHandle,
    mut journal: Journal,
    mut rx: mpsc::UnboundedReceiver<Event>,
) -> Result<(), String> {
    while let Some(event) = rx.recv().await {
        let notice = match journal.push(event).await {
            Ok(Some(notice)) => notice,
            Ok(None) => continue,
            Err(e) => Notice::Warning {
                detail: format!("本地记录写入失败，消息可能不完整。{e}"),
            },
        };
        let _ = app.emit("utalk-event", notice);
    }
    journal.finish().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn connect(
    app: AppHandle,
    state: State<'_, Connection>,
    db: State<'_, History>,
    nick: String,
    local: bool,
) -> Result<SocketAddrV4, String> {
    let mut slot = state.lock().await;
    if slot.is_some() {
        return Err("请先断开当前连接".into());
    }
    let (cfg, echo) = if local {
        let bot = loopback().await.map_err(|e| e.to_string())?;
        let mut cfg = Config::local(nick);
        cfg.targets.push(bot.addr());
        (cfg, Some(bot))
    } else {
        (Config::lan(nick), None)
    };
    let (tx, rx) = mpsc::unbounded_channel();
    let node = match start(cfg, move |event| {
        let _ = tx.send(event);
    })
    .await
    {
        Ok(node) => node,
        Err(e) => {
            if let Some(bot) = echo {
                let _ = bot.stop().await;
            }
            return Err(e.to_string());
        }
    };
    let addr = node.addr();
    let journal = Journal::new(db.inner().clone(), echo.as_ref().map(Handle::addr));
    let writer = tokio::spawn(write_events(app, journal, rx));
    let session = Session { node, echo, writer };
    if let Err(e) = session.node.discover().await {
        let _ = session.close().await;
        return Err(e.to_string());
    }
    *slot = Some(session);
    Ok(addr)
}

async fn node(state: &Connection) -> Result<Handle, String> {
    state
        .lock()
        .await
        .as_ref()
        .map(|s| s.node.clone())
        .ok_or_else(|| "未连接".into())
}
#[tauri::command]
async fn refresh(state: State<'_, Connection>) -> Result<(), String> {
    node(&state)
        .await?
        .discover()
        .await
        .map_err(|e| e.to_string())
}
#[tauri::command]
async fn send_message(
    state: State<'_, Connection>,
    addr: SocketAddrV4,
    user: String,
    host: String,
    text: String,
) -> Result<(), String> {
    node(&state)
        .await?
        .send_checked(addr, user, host, text)
        .await
        .map_err(|e| e.to_string())
}
#[tauri::command]
async fn disconnect(state: State<'_, Connection>) -> Result<(), String> {
    shutdown(&state).await
}

#[tauri::command]
async fn threads(db: State<'_, History>) -> Result<Vec<Thread>, String> {
    db.threads().await.map_err(|e| e.to_string())
}
#[tauri::command]
async fn history(
    db: State<'_, History>,
    key: String,
    before: Option<i64>,
    query: String,
) -> Result<Page, String> {
    db.page(&key, before, &query)
        .await
        .map_err(|e| e.to_string())
}
#[tauri::command]
async fn mark_read(db: State<'_, History>, key: String, through: i64) -> Result<(), String> {
    db.mark_read(&key, through).await.map_err(|e| e.to_string())
}

fn main() {
    tauri::Builder::default()
        .manage(Connection::default())
        .setup(|app| {
            let dir = app.path().app_local_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let db = tauri::async_runtime::block_on(History::open(&dir.join("history.sqlite3")))?;
            app.manage(db);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            connect,
            disconnect,
            refresh,
            send_message,
            threads,
            history,
            mark_read
        ])
        .build(tauri::generate_context!())
        .expect("uTalk 启动失败")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                tauri::async_runtime::block_on(async {
                    let _ = shutdown(&app.state::<Connection>()).await;
                    app.state::<History>().close().await;
                });
            }
        });
}
