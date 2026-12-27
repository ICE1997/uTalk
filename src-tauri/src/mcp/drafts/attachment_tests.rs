//! Two ephemeral, secure loopback identities, a temporary history and no broadcast.
use super::*;
use crate::mcp::tests::{Events, call, config, launch, secret};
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
    let result = call(b, token, "get_draft_status", json!({"draft_id":id}))
        .await
        .unwrap();
    assert!(!result.to_string().contains("private-"));
    assert!(result.get("attachment").is_none());
    result["status"].clone()
}

#[tokio::test]
async fn secure_attachment_approval_and_delivery() {
    tokio::time::timeout(Duration::from_secs(30), run())
        .await
        .expect("secure loopback timeout");
}

async fn run() {
    let temp = tempfile::tempdir().unwrap();
    let src = temp.path().join("private-parent").join("已授权");
    let dst = temp.path().join("received");
    fs::create_dir_all(&src).unwrap();
    fs::create_dir(&dst).unwrap();
    let root = Root::new(src.clone()).unwrap();
    let db = History::open(&temp.path().join("history")).await.unwrap();
    let b = Bridge::load(
        temp.path(),
        db.clone(),
        std::env::current_exe().unwrap(),
        || Some((0, Policy::default())),
    );
    b.toggle(true).await.unwrap();
    let (peer, mut receiver) = launch(Config::local("接收测试".into())).await;
    let mut cfg = Config::local("审批测试".into());
    cfg.targets.push(peer.addr());
    let (host, mut sender) = launch(cfg).await;
    assert!(host.addr().ip().is_loopback() && peer.addr().ip().is_loopback());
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

    // Permission to draft text does not grant access to local files.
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
        json!({"items":[{"root_id":root.id,"name":"已授权"}]})
    );
    let args = |path: &str, kind: &str| json!({"conversation_id":scope,"root_id":root.id,"path":path,"kind":kind});
    let original = src.join("private-change.bin");
    fs::write(&original, b"first").unwrap();
    let mut denied = args("private-change.bin", "file");
    denied["conversation_id"] = json!(restricted);
    assert!(call(&b, &read, "draft_attachment", denied).await.is_err());
    let mut wrong = args("private-change.bin", "file");
    wrong["root_id"] = json!(identifier());
    for request in [
        wrong,
        args(original.to_str().unwrap(), "file"),
        args("../private-change.bin", "file"),
    ] {
        let err = call(&b, &token, "draft_attachment", request)
            .await
            .unwrap_err();
        assert!(!err.contains("private-"));
    }

    for (name, expire) in [("private-change.bin", false), ("private-expire.bin", true)] {
        let file = src.join(name);
        fs::write(&file, b"first").unwrap();
        let draft = call(&b, &token, "draft_attachment", args(name, "file"))
            .await
            .unwrap();
        let id = draft["draft_id"].as_str().unwrap();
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
        assert!(b.approve(&host, id.into(), String::new()).await.is_err());
        assert_eq!(
            status(&b, &token, id).await,
            if expire { "expired" } else { "cancelled" }
        );
    }

    for (name, kind, bytes) in [
        ("private-sample.bin", "file", vec![0x6d; 300_123]),
        (
            "private-image.png",
            "image",
            include_bytes!("../../../icons/icon.png").to_vec(),
        ),
    ] {
        let source = src.join(name);
        fs::write(&source, &bytes).unwrap();
        let draft = call(&b, &token, "draft_attachment", args(name, kind))
            .await
            .unwrap();
        assert_eq!(draft["status"], "pending");
        assert!(!draft.to_string().contains("private-"));
        let id = draft["draft_id"].as_str().unwrap();
        let pending = b
            .desktop_drafts()
            .unwrap()
            .into_iter()
            .find(|d| d["id"] == id)
            .unwrap();
        assert_eq!(pending["attachment"]["path"], json!(source));
        assert_eq!(pending["attachment"]["size"], bytes.len());
        let request = json!({"draft_id":id});
        for tool in ["mcp_approve", "mcp_preview", "send_file"] {
            assert!(call(&b, &token, tool, request.clone()).await.is_err());
        }
        assert!(
            tokio::time::timeout(
                Duration::from_millis(75),
                incoming(&mut receiver, Stage::Waiting),
            )
            .await
            .is_err()
        );
        b.approve(&host, id.into(), String::new()).await.unwrap();
        assert_eq!(status(&b, &token, id).await, "sent");
        let item = incoming(&mut receiver, Stage::Waiting).await;
        assert_eq!(item.file.name, name);
        assert_eq!(item.file.image, kind == "image");
        // The transfer queue must still own a read-only handle after approval.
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
        assert_eq!(status(&b, &token, id).await, "delivered");
        assert!(b.approve(&host, id.into(), String::new()).await.is_err());
    }
    let list = call(&b, &token, "list_drafts", json!({})).await.unwrap();
    assert!(!list.to_string().contains("private-"));
    host.stop().await.unwrap();
    peer.stop().await.unwrap();
    b.shutdown();
    db.close().await;
}
