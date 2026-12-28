use super::*;
use std::time::Duration;
use tauri::{Builder, Listener, RunEvent, WebviewUrl};

#[test]
fn only_live_background_messages_trigger_rate_limited_alerts() {
    let now = std::time::Instant::now();
    let mut last = None;
    for (n, incoming, enabled, focused) in [
        (3, false, true, false),
        (0, true, true, false),
        (1, true, false, false),
        (1, true, true, true),
    ] {
        assert!(!should_alert(&mut last, now, n, incoming, enabled, focused));
    }
    assert!(should_alert(&mut last, now, 1, true, true, false));
    assert!(!should_alert(&mut last, now, 2, true, true, false));
    assert!(should_alert(
        &mut last,
        now + Duration::from_secs(3),
        3,
        true,
        true,
        false
    ));
}

// Run another copy of this test executable with an isolated instance ID. The
// plugin must deliver its event to us and exit before initializing a WebView.
fn launch_second() -> bool {
    use std::os::windows::process::CommandExt;
    let Ok(path) = std::env::current_exe() else {
        return false;
    };
    std::process::Command::new(path)
        .args([
            "--ignored",
            "--exact",
            "tray::tests::shell_icon_and_close_to_tray",
        ])
        .env("UTALK_TRAY_TEST_CHILD", "1")
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .status()
        .is_ok_and(|code| code.success())
}

async fn check_hidden_echo(app: &AppHandle) -> Result<(), String> {
    use crate::Connection;
    use utalk_storage::History;
    let main = app.get_webview_window("main").ok_or("missing main")?;
    main.close().map_err(|e| e.to_string())?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    if !matches!(main.is_visible(), Ok(false)) {
        return Err("did not hide".into());
    }
    let db = app.state::<History>();
    let (tx, mut events) = tokio::sync::mpsc::channel(1);
    let listener = app.listen("utalk-event", move |event| {
        if event.payload().contains(r#""type":"online""#) {
            let _ = tx.try_send(());
        }
    });
    crate::session::connect(
        app.clone(),
        app.state::<Connection>(),
        db.clone(),
        "托盘测试".into(),
        true,
    )
    .await?;
    tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .map_err(|_| "discovery timeout")?
        .ok_or("no discovery event")?;
    app.unlisten(listener);
    let (node, addr) = {
        let state = app.state::<Connection>();
        let slot = state.lock().await;
        let session = slot.session.as_ref().ok_or("missing session")?;
        (
            session.node().clone(),
            session.echo().ok_or("missing echo")?.addr(),
        )
    };
    node.send(addr, "后台测试".into())
        .await
        .map_err(|e| e.to_string())?;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !main.title().unwrap_or_default().starts_with("(1)") {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .map_err(|_| "no incoming badge")?;
    let thread = db
        .threads()
        .await
        .map_err(|e| e.to_string())?
        .pop()
        .ok_or("no thread")?;
    if thread.unread != 1
        || thread.last.text != "后台测试"
        || crate::timeline::mark_read(
            main,
            db.clone(),
            app.state::<Connection>(),
            thread.key.clone(),
            thread.last.id,
        )
        .await?
            != 0
    {
        return Err("hidden chat lost its unread marker".into());
    }
    // Exercise the real command handlers against the isolated DPAPI store.
    let key = thread
        .peer
        .fingerprint
        .as_deref()
        .ok_or("unencrypted loopback")?;
    if crate::security::device_action(
        app.state(),
        app.state(),
        thread.peer.clone(),
        "trust".into(),
        "invalid!".into(),
    )
    .await
    .is_ok()
    {
        return Err("invalid fingerprint accepted".into());
    }
    crate::security::device_action(
        app.state(),
        app.state(),
        thread.peer.clone(),
        "trust".into(),
        key[56..].to_owned(),
    )
    .await?;
    if app.state::<crate::security::Vault>().policy().trusted.len() != 1 {
        return Err("missing verified device".into());
    }
    crate::chat::reply_message(
        app.state(),
        thread.key.clone(),
        thread.peer.clone(),
        thread.last.id,
        "引用回复".into(),
    )
    .await?;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let page = db
                .page(&thread.key, None, "")
                .await
                .map_err(|e| e.to_string())?;
            if page.messages.len() >= 4 {
                let replies = page
                    .messages
                    .iter()
                    .filter(|m| {
                        m.text == "引用回复"
                            && m.quote.as_ref().and_then(|q| q.target) == Some(thread.last.id)
                    })
                    .count();
                return if replies == 2 {
                    Ok(())
                } else {
                    Err("reply targets did not round trip".to_owned())
                };
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .map_err(|_| "reply timeout")??;
    // Keep the original downloads available when forwarding into a room.
    let _downloads = tokio::time::timeout(
        Duration::from_secs(12),
        crate::selection::verify_batch(app, thread.peer),
    )
    .await
    .map_err(|_| "batch echo timed out")??;
    tokio::time::timeout(Duration::from_secs(8), check_room(app))
        .await
        .map_err(|_| "group echo timed out")??;
    crate::security::set_privacy(app.clone(), true, 1, 0, String::new(), "781364".into()).await?;
    if !crate::security::lock_status(app.state(), false, true)
        || app.state::<crate::security::Vault>().preview()
    {
        return Err("application lock did not hide previews".into());
    }
    crate::security::unlock(app.clone(), "781364".into()).await?;
    crate::security::set_privacy(app.clone(), false, 0, 0, "781364".into(), String::new()).await?;
    crate::shutdown(&app.state::<Connection>()).await?;
    crate::network::verify_recovery(app).await
}

#[test]
#[ignore = "requires an interactive Windows shell and WebView2"]
fn shell_icon_and_close_to_tray() {
    use std::sync::Arc;
    use utalk_storage::History;
    let child = std::env::var_os("UTALK_TRAY_TEST_CHILD").is_some();
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("history.sqlite3");
    let path = db_path.clone();
    let mut context = tauri::generate_context!();
    let config = context.config_mut();
    config.identifier = "local.utalk.tray-test".into();
    let main = &mut config.app.windows[0];
    main.visible = false;
    main.url = WebviewUrl::External("about:blank".parse().unwrap());
    let received = Arc::new(AtomicBool::new(false));
    let callback = received.clone();
    let app = Builder::default()
        .any_thread()
        .plugin(tauri_plugin_single_instance::init(move |_, _, _| {
            callback.store(true, Ordering::SeqCst);
        }))
        .manage(Tray::default())
        .manage(crate::Connection::default())
        .manage(crate::selection::DropSlot::default())
        .setup(move |app| {
            if child {
                return Err("single instance did not intercept child".into());
            }
            let db = tauri::async_runtime::block_on(History::open(&path))?;
            let dir = path.parent().unwrap();
            let protection = crate::protection::Protection::prepare(dir)?;
            app.manage(crate::security::Vault::open(dir, protection)?);
            app.manage(db);
            app.state::<Tray>().configure(true, false);
            install(app.handle())?;
            tauri::async_runtime::block_on(refresh(app.handle(), false));
            Ok(())
        })
        .build(context)
        .unwrap();
    let code = app.run_return(move |app, event| {
        if matches!(event, RunEvent::Exit) {
            remove(app);
            tauri::async_runtime::block_on(app.state::<History>().close());
        }
        if !matches!(event, RunEvent::Ready) {
            return;
        }
        let main = app.get_webview_window("main").unwrap();
        if !app.state::<Tray>().available()
            || !update(app, 7, false, None)
            || !main.title().unwrap_or_default().starts_with("(7)")
            || !update(app, 0, false, None)
            || !main.title().unwrap_or_default().starts_with("uTalk")
        {
            app.exit(2);
            return;
        }
        let handle = app.clone();
        let forwarded = received.clone();
        std::thread::spawn(move || {
            if !launch_second() || !forwarded.load(Ordering::SeqCst) {
                handle.exit(3);
                return;
            }
            match tauri::async_runtime::block_on(check_hidden_echo(&handle)) {
                Ok(()) => handle.exit(31),
                Err(e) => {
                    eprintln!("{e}");
                    handle.exit(4);
                }
            }
        });
    });
    assert_eq!(code, 31);
    tauri::async_runtime::block_on(async {
        let db = History::open(&db_path).await.unwrap();
        // Direct text, reply, eight file returns, one batch text, a group reply and a returned group file.
        assert_eq!(db.unread_total().await.unwrap(), 13);
        db.close().await;
    });
}

async fn check_room(app: &AppHandle) -> Result<(), String> {
    use utalk_core::rooms::{Edit, new_id};
    let db = app.state::<utalk_storage::History>();
    let peer = db
        .threads()
        .await
        .map_err(|e| e.to_string())?
        .remove(0)
        .peer;
    let report = crate::rooms::send_batch(
        app.clone(),
        app.state(),
        app.state(),
        vec![peer.clone()],
        "群发测试".into(),
        vec![],
        crate::rooms::BatchOptions {
            routes: vec![None],
            pictures: vec![],
        },
    )
    .await?;
    if report[0].submitted.len() != 1 {
        return Err("batch failed".into());
    }
    let id = new_id();
    let key = format!("room:{id}");
    crate::rooms::edit_room(
        app.state(),
        Edit::Save {
            id: id.clone(),
            version: 0,
            name: "本机小组".into(),
            members: vec![crate::rooms::BOT.into()],
            announcement: String::new(),
        },
    )
    .await?;
    loop {
        let seats = crate::rooms::room_list(db.clone()).await?;
        if seats
            .iter()
            .any(|s| s.room.id == id && s.room.joined(crate::rooms::BOT))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let received = db
        .recent_transfers()
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|r| !r.item.outgoing && r.item.stage == utalk_core::Stage::Completed)
        .ok_or("missing completed download")?;
    let transcript = format!(
        "【uTalk 聊天记录 · 1/1】\n托盘测试　2026-12-26 12:00:00\n│ [文件] {}",
        received.item.file.name
    );
    let room = crate::rooms::Target { id, version: 2 };
    let source = |thread: &str, id: i64| {
        serde_json::from_value::<crate::chat::ForwardSource>(
            serde_json::json!({"key":thread,"ids":[id]}),
        )
        .unwrap()
    };
    crate::rooms::post_room(
        app.state(),
        db.clone(),
        room.clone(),
        transcript.clone(),
        None,
        vec![],
        Some(source(&received.key, received.id)),
        None,
    )
    .await?;
    loop {
        let page = db.page(&key, None, "").await.map_err(|e| e.to_string())?;
        if page.messages.len() == 2 && page.messages[0].status.as_deref() == Some("delivered") {
            if page.messages[1].text != transcript {
                return Err("transcript changed in room".into());
            }
            if page.messages[1]
                .details
                .as_ref()
                .is_none_or(|m| m.author.id != crate::rooms::BOT)
            {
                return Err("wrong author".into());
            }
            crate::rooms::recall_message(
                app.state(),
                app.state(),
                db.clone(),
                key.clone(),
                page.messages[0].id,
            )
            .await?;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    while !db
        .page(&key, None, "")
        .await
        .map_err(|e| e.to_string())?
        .messages[0]
        .recalled
    {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let recalled = db
        .page(&key, None, "")
        .await
        .map_err(|e| e.to_string())?
        .messages[0]
        .id;
    if source(&key, recalled).check(&db).await.is_ok() {
        return Err("recalled source accepted".into());
    }
    crate::chat::forward_file(
        app.state(),
        app.state(),
        db.clone(),
        received.key,
        received.id,
        peer,
        Some(room),
    )
    .await?;
    loop {
        let page = db.page(&key, None, "").await.map_err(|e| e.to_string())?;
        if let Some(item) = page
            .messages
            .iter()
            .filter_map(|m| m.transfer.as_ref())
            .find(|t| !t.outgoing && t.stage == utalk_core::Stage::Waiting)
        {
            if item.file.name != received.item.file.name
                || item.file.size != received.item.file.size
            {
                return Err("wrong forwarded group file".into());
            }
            crate::files::cancel_file(app.state(), item.uid.clone()).await?;
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}
