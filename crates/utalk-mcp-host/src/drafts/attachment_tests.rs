//! Two ephemeral, secure loopback identities, a temporary history and no broadcast.
use super::*;
use crate::tests::{Events, call, config, launch, secret};
use std::fs;
use utalk_core::{Config, Event, Stage, Transfer};
use utalk_storage::journal::Journal;

async fn next_notice(b: &Bridge, j: &mut Journal, rx: &mut Events) -> Notice {
    loop {
        if let Some(n) = j.push(rx.recv().await.unwrap()).await.unwrap() {
            b.observe(&n);
            return n;
        }
    }
}

async fn incoming(rx: &mut Events, stage: Stage) -> Transfer {
    loop {
        if let Event::Transfer { item } = rx.recv().await.unwrap() {
            assert!(!item.outgoing);
            assert!(!matches!(
                item.stage,
                Stage::Failed | Stage::Cancelled | Stage::Rejected | Stage::Expired
            ));
            if item.stage == stage {
                return item;
            }
        }
    }
}

async fn status(b: &Bridge, token: &str, id: &str) -> Value {
    let result = call(b, token, "get_send_status", json!({"send_id":id}))
        .await
        .unwrap();
    assert!(!result.to_string().contains("private-"));
    assert!(result.get("attachment").is_none());
    result["status"].clone()
}

#[tokio::test]
async fn secure_attachment_submission_and_delivery() {
    tokio::time::timeout(Duration::from_secs(30), run())
        .await
        .expect("secure loopback timeout");
}

async fn run() {
    let temp = tempfile::tempdir().unwrap();
    // Desktop paths are canonical; macOS reaches the temp folder via /var.
    #[cfg(target_os = "macos")]
    let base = std::fs::canonicalize(temp.path()).unwrap();
    #[cfg(windows)]
    let base = temp.path().to_path_buf();
    let src = base.join("private-parent").join("已授权");
    let dst = base.join("received");
    fs::create_dir_all(&src).unwrap();
    fs::create_dir(&dst).unwrap();
    let root = Root::new(src.clone()).unwrap();
    let db = History::open(&base.join("history")).await.unwrap();
    let b = Bridge::load(&base, db.clone(), std::env::current_exe().unwrap(), || {
        Some((0, Policy::default()))
    });
    b.toggle(true).await.unwrap();
    let (peer, mut receiver) = launch(Config::local("接收测试".into())).await;
    let mut cfg = Config::local("发送测试".into());
    cfg.targets.push(peer.addr());
    let (host, mut sender) = launch(cfg).await;
    assert!(host.addr().ip().is_loopback() && peer.addr().ip().is_loopback());
    b.bind_handle(host.clone());
    host.discover().await.unwrap();
    while !matches!(receiver.recv().await.unwrap(), Event::Online { .. }) {}
    let mut journal = Journal::new(db.clone(), None);
    let key = loop {
        if let Notice::Online { key, peer: online } =
            next_notice(&b, &mut journal, &mut sender).await
        {
            assert!(online.fingerprint.is_some());
            assert_eq!(online.addr, peer.addr());
            break key;
        }
    };

    // Permission to send text does not grant access to local files.
    let read = b
        .grant(None, "仅文字".into(), vec![key.clone()], 7, true)
        .await
        .unwrap();
    let read = secret(&config(&read));
    let restricted = b.store.authenticate(&read).unwrap().0.scopes[0].id.clone();
    assert!(
        call(&b, &read, "list_attachment_roots", json!({}))
            .await
            .is_err()
    );
    let rights = Rights {
        can_attach: true,
        roots: vec![root.clone()],
        ..Default::default()
    };
    let grant = b
        .authorize(None, "附件".into(), vec![key.clone()], 7, true, rights)
        .await
        .unwrap();
    let token = secret(&config(&grant));
    let scope = b.store.authenticate(&token).unwrap().0.scopes[0].id.clone();
    let roots = call(&b, &token, "list_attachment_roots", json!({}))
        .await
        .unwrap();
    assert_eq!(
        roots,
        json!({"any_file":false,"items":[{"root_id":root.id,"name":"已授权"}]})
    );
    let args = |path: &str, kind: &str| json!({"conversation_id":scope,"root_id":root.id,"path":path,"kind":kind});
    let original = src.join("private-change.bin");
    fs::write(&original, b"first").unwrap();
    let mut denied = args("private-change.bin", "file");
    denied["conversation_id"] = json!(restricted);
    assert!(call(&b, &read, "send_attachment", denied).await.is_err());
    let absolute = json!({"conversation_id":scope,"path":original,"kind":"file"});
    assert!(
        call(&b, &token, "send_attachment", absolute.clone())
            .await
            .is_err()
    );
    let mut denied = absolute.clone();
    denied["conversation_id"] = json!(restricted);
    assert!(call(&b, &read, "send_attachment", denied).await.is_err());
    let mut wrong = args("private-change.bin", "file");
    wrong["root_id"] = json!(identifier());
    for request in [
        wrong,
        args(original.to_str().unwrap(), "file"),
        args("../private-change.bin", "file"),
    ] {
        let err = call(&b, &token, "send_attachment", request)
            .await
            .unwrap_err();
        assert!(!err.contains("private-"));
    }

    for (name, expire) in [("private-change.bin", false), ("private-expire.bin", true)] {
        let file = src.join(name);
        fs::write(&file, b"first").unwrap();
        let draft = stage(&b, &token, "send_attachment", args(name, "file"))
            .await
            .unwrap();
        let id = draft["send_id"].as_str().unwrap();
        if expire {
            b.store
                .live
                .lock()
                .unwrap()
                .find_draft(id)
                .unwrap()
                .created_at -= TTL.as_millis() as i64 + 1;
        } else {
            let mtime = fs::metadata(&file).unwrap().modified().unwrap();
            fs::write(&file, b"other").unwrap();
            fs::OpenOptions::new()
                .write(true)
                .open(&file)
                .unwrap()
                .set_modified(mtime)
                .unwrap();
        }
        let (_, version) = b.store.authenticate(&token).unwrap();
        assert!(b.store.submit(id, None, 0, version).await.is_err());
        assert_eq!(
            status(&b, &token, id).await,
            if expire { "expired" } else { "cancelled" }
        );
    }

    let direct = b
        .authorize(
            None,
            "本机文件".into(),
            vec![key.clone()],
            7,
            true,
            Rights {
                can_attach: true,
                any_file: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let direct_token = secret(&config(&direct));
    let direct_grant = b.store.authenticate(&direct_token).unwrap().0;
    let direct_id = &direct_grant.scopes[0].id;
    let mode = call(&b, &direct_token, "list_attachment_roots", json!({}))
        .await
        .unwrap();
    assert_eq!(mode, json!({"any_file":true,"items":[]}));
    for request in [
        absolute,
        json!({"conversation_id":direct_id,"path":"private-change.bin","kind":"file"}),
        json!({"conversation_id":direct_id,"path":original,"root_id":root.id,"kind":"file"}),
        json!({"conversation_id":direct_id,"path":original,"root_id":null,"kind":"file"}),
    ] {
        assert!(
            call(&b, &direct_token, "send_attachment", request)
                .await
                .is_err()
        );
    }
    let mut references = std::collections::HashSet::new();
    for (name, kind, bytes, any) in [
        ("private-sample.bin", "file", vec![0x6d; 300_123], false),
        (
            "private-image.png",
            "image",
            include_bytes!("../../../../src-tauri/icons/icon.png").to_vec(),
            false,
        ),
        ("private-direct.bin", "file", vec![0x23; 4137], true),
        (
            "private-direct.png",
            "image",
            include_bytes!("../../../../src-tauri/icons/icon.png").to_vec(),
            true,
        ),
    ] {
        let source = if any { base.join(name) } else { src.join(name) };
        fs::write(&source, &bytes).unwrap();
        let (token, request_args) = if any {
            (
                &direct_token,
                json!({"conversation_id":direct_id,"path":source,"kind":kind}),
            )
        } else {
            (&token, args(name, kind))
        };
        let draft = call(&b, token, "send_attachment", request_args.clone())
            .await
            .unwrap();
        assert_eq!(draft["status"], "sent");
        assert!(!draft.to_string().contains("private-"));
        let id = draft["send_id"].as_str().unwrap();
        let pending = b
            .desktop_drafts()
            .unwrap()
            .into_iter()
            .find(|d| d["id"] == id)
            .unwrap();
        assert_eq!(pending["attachment"]["path"], json!(source));
        assert_eq!(pending["attachment"]["size"], bytes.len());
        let request = json!({"send_id":id});
        for tool in ["mcp_approve", "mcp_preview", "send_file"] {
            assert!(call(&b, token, tool, request.clone()).await.is_err());
        }

        assert_eq!(status(&b, token, id).await, "sent");
        let item = incoming(&mut receiver, Stage::Waiting).await;
        loop {
            if let Notice::Message { message, .. } =
                next_notice(&b, &mut journal, &mut sender).await
                && message.transfer.is_some()
            {
                break;
            }
        }
        let waiting = call(&b, token, "get_send_status", json!({"send_id":id}))
            .await
            .unwrap();
        assert_eq!(waiting["kind"], kind);
        assert_eq!(waiting["transfer"]["stage"], "waiting");
        assert_eq!(waiting["transfer"]["size"], bytes.len());
        let reference = waiting["message_reference"].as_str().unwrap().to_owned();
        assert_eq!(waiting["transfer"]["reference"], reference);
        assert!(
            references.insert(reference.clone()),
            "each send has its own message"
        );
        let started = std::time::Instant::now();
        let pending = call(
            &b,
            token,
            "wait_for_send",
            json!({"send_id":id,"timeout_ms":600}),
        )
        .await
        .unwrap();
        assert_eq!(pending["settled"], false, "{pending}");
        assert!(started.elapsed() >= Duration::from_millis(600));
        assert_eq!(pending["transfer"]["stage"], "waiting");
        assert_eq!(item.file.name, name);
        assert_eq!(item.file.image, kind == "image");
        // The transfer queue must still own a read-only handle after submission.
        // Windows share modes enforce it; macOS has no mandatory file locks.
        #[cfg(windows)]
        assert!(fs::OpenOptions::new().write(true).open(&source).is_err());
        peer.accept(item.uid, dst.clone()).await.unwrap();
        let saved = incoming(&mut receiver, Stage::Completed).await;
        assert_eq!(fs::read(saved.path.unwrap()).unwrap(), bytes);
        loop {
            if let Notice::Transfer { key: thread, item } =
                next_notice(&b, &mut journal, &mut sender).await
                && item.stage == Stage::Completed
            {
                assert_eq!(key, thread);
                assert!(item.outgoing);
                assert_eq!(item.file.name, name);
                break;
            }
        }
        assert_eq!(status(&b, token, id).await, "delivered");
        let done = call(&b, token, "get_send_status", json!({"send_id":id}))
            .await
            .unwrap();
        assert_eq!(done["message_reference"], reference);
        assert_eq!(done["transfer"]["status"], "completed");
        assert_eq!(done["transfer"]["done"], bytes.len());
        assert_eq!(done["transfer"]["progress"], 100);
        let started = std::time::Instant::now();
        let settled = call(
            &b,
            token,
            "wait_for_send",
            json!({"send_id":id,"timeout_ms":20000}),
        )
        .await
        .unwrap();
        assert_eq!(settled["settled"], true, "{settled}");
        assert_eq!(settled["status"], "delivered");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "returns at once when settled"
        );
        let lookup = call(
            &b,
            token,
            "get_transfer_status",
            json!({"reference":reference}),
        )
        .await
        .unwrap();
        assert_eq!(lookup["items"][0]["message_id"], done["message_id"]);
        assert_eq!(
            call(&b, token, "send_attachment", request_args)
                .await
                .unwrap()["send_id"],
            id
        );
    }
    for token in [&token, &direct_token] {
        let list = call(&b, token, "list_sends", json!({})).await.unwrap();
        assert!(!list.to_string().contains("private-"));
    }
    // A downgrade must invalidate pending absolute sends, even with the same token.
    let staged = stage(
        &b,
        &direct_token,
        "send_attachment",
        json!({"conversation_id":direct_id,"path":original,"kind":"file"}),
    )
    .await
    .unwrap();
    b.authorize(
        Some(direct_grant.id),
        "本机文件".into(),
        vec![key],
        7,
        true,
        Rights {
            can_attach: true,
            roots: vec![root.clone()],
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let id = staged["send_id"].as_str().unwrap();
    let (_, version) = b.store.authenticate(&direct_token).unwrap();
    assert!(b.store.submit(id, None, 0, version).await.is_err());
    assert!(
        call(
            &b,
            &direct_token,
            "send_attachment",
            json!({"conversation_id":direct_id,"path":original,"kind":"file"})
        )
        .await
        .is_err()
    );
    host.stop().await.unwrap();
    peer.stop().await.unwrap();
    b.shutdown();
    db.close().await;
}
