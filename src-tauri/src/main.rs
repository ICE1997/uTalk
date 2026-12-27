#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod archive;
mod protection;
mod security;
use utalk_core::secure::{self, Identity, Policy};
mod chat;
mod rooms;
use utalk_core::rooms::{self as room_core, Book, Edit, State as Membership, Update};
mod composition;
mod dialogs;
mod files;
mod group_jobs;
mod mcp;
mod network;
mod outbox;
mod personal;
#[cfg(windows)]
mod placement;
mod room_text;
mod selection;
mod settings;
#[cfg(windows)]
mod tray;
use std::net::SocketAddrV4;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::{
    sync::{Mutex, mpsc},
    task::JoinHandle,
};
use utalk_core::{Config, Event, Handle, Stage};
use utalk_storage::{
    History, Page, Thread,
    journal::{Journal, Notice},
};

struct Session {
    node: Handle,
    picked: Vec<selection::Picked>,
    echo: Option<Handle>,
    writer: JoinHandle<Result<(), String>>,
}
type Connection = Mutex<network::Link>;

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
    slot.disconnect().await
}

// Local tests exercise the real wire codec and sockets without a LAN broadcast.
async fn loopback(
    book: &Book,
    identity: Identity,
) -> Result<(Handle, tokio::sync::oneshot::Sender<SocketAddrV4>), utalk_core::Error> {
    let tmp = tempfile::tempdir()?;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (origin, ready) = tokio::sync::oneshot::channel();
    let mut robot = Book {
        me: rooms::BOT.into(),
        ..Default::default()
    };
    for (id, seat) in &book.seats {
        if seat.state == Membership::Active && seat.room.joined(rooms::BOT) {
            let mut s = seat.clone();
            s.me = rooms::BOT.into();
            robot.seats.insert(id.clone(), s);
        }
    }
    let bot = secure::start(
        Config::local("回声助手".into()),
        robot,
        identity,
        Policy::default(),
        move |event| {
            let _ = tx.send(event);
        },
    )
    .await?;
    let handle = bot.clone();
    tokio::spawn(async move {
        let Ok(allowed) = ready.await else { return };
        let mut peer = None;
        let mut group_files = std::collections::HashMap::new();
        while let Some(event) = rx.recv().await {
            match event {
                Event::Online { peer: p } if p.addr == allowed => peer = Some(p),
                Event::Space(update) => match *update {
                    Update::Roster(s) if s.state == Membership::Invited => {
                        let _ = handle.edit_room(Edit::Join { id: s.room.id }).await;
                    }
                    Update::Message {
                        seat,
                        text,
                        details,
                        file,
                        ..
                    } if details.author.id != rooms::BOT => {
                        if let Some(f) = file {
                            group_files.insert(f.uid.clone(), (seat.room.id, seat.room.version));
                            let _ = handle.accept(f.uid.clone(), tmp.path().join(&f.uid)).await;
                        } else {
                            let post = room_core::Post {
                                room: seat.room.id,
                                version: seat.room.version,
                                id: room_core::new_id(),
                                text,
                                reply: details.reply,
                                mentions: vec![],
                            };
                            let _ = handle.post(post, None).await;
                        }
                    }
                    _ => {}
                },
                Event::Reply {
                    addr,
                    text,
                    quote,
                    outgoing: false,
                    ..
                } if addr == allowed => {
                    if let Some(p) = &peer {
                        let _ = handle
                            .reply(addr, p.user.clone(), p.host.clone(), text, quote)
                            .await;
                    }
                }
                Event::Incoming { addr, text, .. } if addr == allowed => {
                    let _ = handle.send(addr, text).await;
                }
                Event::Transfer { item } if item.addr == allowed && !item.outgoing => {
                    match item.stage {
                        Stage::Waiting => {
                            let dir = tmp.path().join(&item.uid);
                            let _ = handle.accept(item.uid, dir).await;
                        }
                        Stage::Completed => {
                            if let Some((room, version)) = group_files.remove(&item.uid) {
                                if let Some(path) = item.path {
                                    let post = room_core::Post {
                                        room,
                                        version,
                                        id: room_core::new_id(),
                                        text: String::new(),
                                        reply: None,
                                        mentions: vec![],
                                    };
                                    let _ = handle.post(post, Some((path, item.file.image))).await;
                                }
                            } else if item.folder {
                                if let (Some(p), Some(path)) = (&peer, item.path)
                                    && let Ok(tree) = utalk_core::Folder::inspect(path).await
                                {
                                    let _ = handle.offer_folder_for(p, tree).await;
                                }
                            } else if let (Some(p), Some(path)) = (&peer, item.path) {
                                let _ = handle
                                    .offer(
                                        allowed,
                                        p.user.clone(),
                                        p.host.clone(),
                                        path,
                                        item.file.image,
                                    )
                                    .await;
                            }
                        }
                        _ => {}
                    }
                }
                Event::Transfer { item }
                    if item.outgoing
                        && !matches!(
                            item.stage,
                            Stage::Queued | Stage::Waiting | Stage::Transferring
                        ) =>
                {
                    if let Some(path) = item.path {
                        let _ = tokio::fs::remove_file(path).await;
                    }
                }
                _ => {}
            }
        }
    });
    Ok((bot, origin))
}

async fn write_events(
    app: AppHandle,
    handle: Handle,
    mut journal: Journal,
    mut rx: mpsc::UnboundedReceiver<Event>,
) -> Result<(), String> {
    #[cfg(windows)]
    let mut previous_document = None;
    if let Some(bridge) = app.try_state::<mcp::Bridge>() {
        bridge.bind_handle(handle.clone());
    }
    let mut ready = outbox::Ready::default();
    let mut groups = group_jobs::Ready::default();
    let mut texts = room_text::Ready::default();
    while let Some(event) = rx.recv().await {
        let notice = match journal.push(event).await {
            Ok(Some(notice)) => notice,
            Ok(None) => continue,
            Err(e) => Notice::Warning {
                detail: format!("本地记录写入失败，消息可能不完整。{e}"),
            },
        };
        if let Some(bridge) = app.try_state::<mcp::Bridge>() {
            bridge.observe(&notice);
        }
        if let Notice::Revisions { key, messages } = notice {
            for message in messages {
                let _ = app.emit(
                    "utalk-event",
                    &Notice::Revised {
                        key: key.clone(),
                        message,
                    },
                );
            }
            continue;
        }
        #[cfg(windows)]
        if let Notice::Message { key, message } = &notice
            && message.status.is_none()
        {
            // Each segment is stored separately, but only the first one
            // should play a sound and show a notification preview.
            let document = message
                .device
                .as_deref()
                .filter(|d| message.details.is_none() && d.starts_with("nwt:"))
                .and_then(|d| d.get(..69))
                .map(|d| (key.clone(), d.to_owned()));
            let continuation = document.is_some() && previous_document == document;
            previous_document = document;
            let muted = continuation || app.state::<History>().is_muted(key).await.unwrap_or(true);
            let preview =
                (!muted && app.state::<security::Vault>().preview() && !message.text.is_empty())
                    .then(|| {
                        message
                            .text
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ")
                            .chars()
                            .take(72)
                            .collect()
                    });
            tray::notify(&app, !muted, preview).await;
        }
        let _ = app.emit("utalk-event", &notice);
        groups.observe(&app, &handle, &notice);
        texts.observe(&app, &handle, &notice);
        if let Notice::Online { key, peer } = &notice {
            outbox::flush(&app, &handle, key, peer).await;
            let notify = app.clone();
            ready
                .online(
                    app.state::<History>().inner(),
                    &handle,
                    key,
                    peer,
                    move |key| {
                        let _ = notify.emit("utalk-outbox", key);
                    },
                )
                .await;
        } else if let Notice::Offline { key, .. } = &notice {
            ready.offline(key);
        }
        if let Notice::Transfer { key, item } = &notice
            && item.outgoing
            && !matches!(
                item.stage,
                Stage::Queued | Stage::Waiting | Stage::Transferring
            )
        {
            let _ = app.emit("utalk-outbox", key);
        }
        if let Notice::Message { key, message } = &notice
            && let Some(t) = &message.transfer
            && !t.outgoing
            && t.file.image
            && t.stage == utalk_core::Stage::Waiting
        {
            files::auto_image(&app, &handle, key, t.uid.clone()).await;
        }
    }
    if let Some(bridge) = app.try_state::<mcp::Bridge>() {
        bridge.offline();
    }
    journal.finish().await.map_err(|e| e.to_string())
}

#[tauri::command]
fn device_nickname() -> String {
    utalk_core::device_nickname()
}

#[tauri::command]
async fn connect(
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

enum SessionMode {
    Local,
    Lan,
    NativeOnly,
}

async fn start_session(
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
    let writer = tokio::spawn(write_events(app.clone(), node.clone(), journal, rx));
    let session = Session {
        node,
        echo,
        writer,
        picked: Vec::new(),
    };
    if let Err(e) = session.node.discover().await {
        let _ = session.close().await;
        return Err(e.to_string());
    }
    Ok(session)
}

async fn node(state: &Connection) -> Result<Handle, String> {
    state
        .lock()
        .await
        .session
        .as_ref()
        .map(|s| s.node.clone())
        .ok_or_else(|| "未连接".into())
}
#[tauri::command]
async fn refresh(app: AppHandle, state: State<'_, Connection>) -> Result<network::Status, String> {
    state.lock().await.refresh(&app).await
}
#[tauri::command]
async fn send_message(
    state: State<'_, Connection>,
    db: State<'_, History>,
    source: Option<chat::ForwardSource>,
    peer: utalk_core::Peer,
    text: String,
) -> Result<(), String> {
    if let Some(source) = source {
        source.check(&db).await?;
    }
    node(&state)
        .await?
        .text_for(&peer, text, None)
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
async fn mark_unread(app: AppHandle, db: State<'_, History>, key: String) -> Result<i64, String> {
    let id = db
        .mark_unread(&key)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("暂无收到的消息")?;
    #[cfg(windows)]
    tray::refresh(&app, false).await;
    Ok(id)
}
#[tauri::command]
async fn mark_read(
    window: tauri::WebviewWindow,
    db: State<'_, History>,
    key: String,
    through: i64,
) -> Result<i64, String> {
    // WebView focus events can lag a native hide/minimize operation.
    #[cfg(windows)]
    if !tray::foreground(window.hwnd().map_err(|e| e.to_string())?.0) {
        return Ok(0);
    }
    let changed = db
        .mark_read(&key, through)
        .await
        .map_err(|e| e.to_string())?;
    #[cfg(windows)]
    if changed > 0 {
        tray::refresh(window.app_handle(), false).await;
    }
    Ok(changed)
}

fn main() {
    let builder = tauri::Builder::default();
    #[cfg(windows)]
    let builder = builder
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            tray::show(app)
        }))
        .manage(tray::Tray::default());
    builder
        .manage(Connection::default())
        .manage(selection::DropSlot::default())
        .manage(outbox::Choices::default())
        .on_window_event(|window, event| {
            selection::drag(window, event);
            #[cfg(windows)]
            if window.label() == "main"
                && matches!(event, tauri::WindowEvent::CloseRequested { .. })
            {
                placement::save(window.app_handle());
            }
        })
        .setup(|app| {
            let dir = app.path().app_local_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let db = tauri::async_runtime::block_on(History::open(&dir.join("history.sqlite3")))?;
            let vault = security::Vault::open(&dir)?;
            tauri::async_runtime::block_on(vault.cleanup(&db)).map_err(std::io::Error::other)?;
            app.manage(tauri::async_runtime::block_on(async {
                mcp::Bridge::open(&dir, db.clone(), &vault)
            }));
            app.manage(vault);
            app.manage(db);
            tauri::async_runtime::spawn(network::monitor(app.handle().clone()));
            #[cfg(windows)]
            {
                let (close, notify) = settings::preferences().unwrap_or((true, false));
                app.state::<tray::Tray>().configure(close, notify);
                placement::restore(app.handle());
                tray::install(app.handle())?;
                tauri::async_runtime::block_on(tray::refresh(app.handle(), false));
            }
            tauri::async_runtime::spawn(mcp::drafts::monitor(app.handle().clone()));
            tauri::async_runtime::spawn(personal::monitor(app.handle().clone()));
            Ok(())
        })
        .invoke_handler(security::guard(tauri::generate_handler![
            mcp::attachments::mcp_pick_root,
            mcp::drafts::mcp_sends,
            mcp::drafts::mcp_retry_send,
            mcp::mcp_status,
            mcp::mcp_toggle,
            mcp::mcp_grant,
            mcp::mcp_reset,
            mcp::mcp_revoke,
            mcp::mcp_locate,
            personal::list_phrases,
            personal::save_phrase,
            personal::remove_phrase,
            personal::message_marks,
            personal::mark_message,
            security::lock_status,
            security::unlock,
            security::security_info,
            security::set_privacy,
            security::device_action,
            archive::history_archive,
            archive::expire_history,
            device_nickname,
            connect,
            disconnect,
            refresh,
            network::network_info,
            network::network_diagnostics,
            network::trace_native,
            network::export_diagnostics,
            network::configure_network,
            network::contact_profiles,
            network::nwt_contacts,
            network::import_nwt,
            network::clear_nwt,
            network::save_profile,
            network::merge_native,
            send_message,
            rooms::room_list,
            rooms::edit_room,
            rooms::post_room,
            rooms::recall_message,
            rooms::send_batch,
            chat::reply_message,
            chat::search_messages,
            chat::around_message,
            chat::history_day,
            chat::history_after,
            room_text::room_text_tasks,
            room_text::retry_room_text,
            room_text::cancel_room_text,
            chat::manage_messages,
            chat::muted_threads,
            chat::can_encode,
            chat::forward_file,
            chat::export_chat,
            threads,
            history,
            outbox::queued_texts,
            outbox::all_queued,
            outbox::pick_pending,
            outbox::enqueue_files,
            outbox::enqueue_text,
            outbox::cancel_queued,
            outbox::cancel_pending_texts,
            outbox::submit_queued,
            mark_unread,
            mark_read,
            settings::desktop_settings,
            settings::set_desktop_setting,
            selection::choose_files,
            composition::send_composition,
            selection::preview_selection,
            files::file_page,
            files::transfer_limits,
            files::checkpoints,
            files::clean_checkpoints,
            files::retry_file,
            files::retry_group_file,
            group_jobs::retry_group_batch,
            group_jobs::cancel_group_job,
            files::download_directory,
            files::save_copy,
            files::screen_clip,
            files::accept_file,
            files::own_card,
            files::image_policy,
            files::pause_file,
            files::tune_transfer,
            files::cancel_file,
            files::recent_transfers,
            files::preview,
            files::native_avatar,
            files::adjacent_images,
            files::reveal
        ]))
        .build(tauri::generate_context!())
        .expect("uTalk 启动失败")
        .run(|app, event| {
            #[cfg(windows)]
            if matches!(event, tauri::RunEvent::ExitRequested { .. }) {
                placement::save(app);
            }
            if matches!(event, tauri::RunEvent::Exit) {
                #[cfg(windows)]
                tray::remove(app);
                app.state::<mcp::Bridge>().shutdown();
                tauri::async_runtime::block_on(async {
                    let _ = shutdown(&app.state::<Connection>()).await;
                    app.state::<History>().close().await;
                });
            }
        });
}
#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::{Duration, timeout};

    #[tokio::test]
    async fn echo_round_trip_uses_real_files_and_waits_for_confirmation() {
        timeout(Duration::from_secs(10), async {
            let (bot, origin) = loopback(&Book::default(), Identity::generate().unwrap())
                .await
                .unwrap();
            let mut cfg = Config::local("测试".into());
            cfg.targets.push(bot.addr());
            let (tx, mut rx) = mpsc::unbounded_channel();
            let node = secure::start(
                cfg,
                Book {
                    me: room_core::new_id(),
                    ..Default::default()
                },
                Identity::generate().unwrap(),
                Policy::default(),
                move |e| {
                    let _ = tx.send(e);
                },
            )
            .await
            .unwrap();
            origin.send(node.addr()).unwrap();
            node.discover().await.unwrap();
            let Event::Online { peer } = rx.recv().await.unwrap() else {
                panic!()
            };
            let dir = tempfile::tempdir().unwrap();
            let source = dir.path().join("图片.png");
            let bytes = include_bytes!("../icons/icon.png");
            std::fs::write(&source, bytes).unwrap();
            node.offer(
                bot.addr(),
                peer.user.clone(),
                peer.host.clone(),
                source,
                true,
            )
            .await
            .unwrap();
            let dest = dir.path().join("download");
            let mut accepted = false;
            loop {
                let Event::Transfer { item } = rx.recv().await.unwrap() else {
                    continue;
                };
                if item.outgoing {
                    continue;
                }
                assert!(item.file.image);
                match item.stage {
                    Stage::Waiting => {
                        assert!(!dest.exists());
                        node.accept(item.uid, dest.clone()).await.unwrap();
                        accepted = true;
                    }
                    Stage::Completed => {
                        assert!(accepted);
                        assert_eq!(std::fs::read(item.path.unwrap()).unwrap(), bytes);
                        break;
                    }
                    Stage::Queued | Stage::Transferring => {}
                    other => panic!("{other:?}"),
                }
            }
            let tree = dir.path().join("项目");
            std::fs::create_dir_all(tree.join("空目录")).unwrap();
            std::fs::write(tree.join("sample.png"), bytes).unwrap();
            node.offer_folder_for(&peer, utalk_core::Folder::inspect(tree).await.unwrap())
                .await
                .unwrap();
            let inbox = dir.path().join("inbox");
            loop {
                let Event::Transfer { item } = rx.recv().await.unwrap() else {
                    continue;
                };
                if !item.folder || item.outgoing {
                    continue;
                }
                match item.stage {
                    Stage::Waiting => {
                        assert!(!inbox.exists());
                        node.accept(item.uid, inbox.clone()).await.unwrap();
                    }
                    Stage::Completed => {
                        let saved = item.path.unwrap();
                        assert!(saved.join("空目录").is_dir());
                        assert_eq!(std::fs::read(saved.join("sample.png")).unwrap(), bytes);
                        break;
                    }
                    Stage::Queued | Stage::Transferring => {}
                    other => panic!("{other:?}"),
                }
            }
            node.stop().await.unwrap();
            bot.stop().await.unwrap();
        })
        .await
        .unwrap()
    }
}
