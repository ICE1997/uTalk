//! End-to-end event ordering and storage boundaries for the per-connection journal.
use utalk_domain::{DocumentId, Event, Peer, Stage, Transfer};
use utalk_storage::{
    History,
    journal::{Journal, Notice, peer_key},
};

fn peer(last_octet: u8, uid: &str) -> Peer {
    let addr = format!("192.0.2.{last_octet}:2425").parse().unwrap();
    let mut peer = Peer::nwt_device(addr);
    peer.nwt_uid = Some(uid.into());
    peer.native_profile = true;
    peer.native_chat = true;
    peer.nwt_thread = true;
    peer
}

fn image(peer: &Peer, doc: &str, uid: &str) -> Transfer {
    serde_json::from_value(serde_json::json!({
        "uid":uid, "classic_document":doc, "addr":peer.addr, "packet":7,
        "file":{"id":301,"name":"示例.png","size":7,"modified":0,"image":true},
        "stage":"waiting","done":0,"outgoing":false
    }))
    .unwrap()
}

#[tokio::test]
async fn interleaved_documents_keep_legacy_segment_ids_and_replay_scope() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.db");
    let db = History::open(&path).await.unwrap();
    let mut journal = Journal::new(db.clone(), None);
    let uid = "a".repeat(32);
    let a = peer(1, &uid);
    let b = peer(2, &"b".repeat(32));
    for peer in [a.clone(), b.clone()] {
        journal.push(Event::Online { peer }).await.unwrap();
    }
    let document = "Ab".repeat(16);
    let scope = DocumentId::from_parts(&uid, &document).unwrap();
    let second = DocumentId::from_parts(b.nwt_uid.as_deref().unwrap(), &document).unwrap();
    let segment = |peer: &Peer, position| Event::Incoming {
        addr: peer.addr,
        id: 7,
        document: Some(document.clone()),
        text: "片段".into(),
        segment: position,
    };
    let events = [
        segment(&a, 0),
        segment(&b, 0),
        Event::Transfer {
            item: image(&a, &document, "image"),
        },
        segment(&a, u16::MAX),
    ];
    for (event, expected) in events.into_iter().zip([&scope, &second, &scope, &scope]) {
        let Some(Notice::Message { message, .. }) = journal.push(event).await.unwrap() else {
            panic!("missing live segment");
        };
        assert_eq!(message.document_id.as_ref(), Some(expected));
        assert_eq!(
            serde_json::to_value(message).unwrap()["document_id"],
            expected.as_str()
        );
    }
    drop(journal);
    db.close().await;
    let db = History::open(&path).await.unwrap();
    assert_eq!(db.unread_total().await.unwrap(), 2);
    let key = peer_key(&a).unwrap();
    let messages = db.page(&key, None, "").await.unwrap().messages;
    assert_eq!(messages.len(), 3);
    assert!(messages[1].transfer.is_some());
    for (message, n) in messages.iter().zip([0, 0, u16::MAX]) {
        let device = message.device.as_deref().unwrap();
        assert_eq!(device, scope.segment(n));
        assert_eq!(message.document_id.as_ref(), Some(&scope));
        assert_eq!(
            serde_json::to_value(message).unwrap()["document_id"],
            scope.as_str()
        );
    }
    let mut journal = Journal::new(db.clone(), None);
    journal
        .push(Event::Online { peer: a.clone() })
        .await
        .unwrap();
    assert!(journal.push(segment(&a, u16::MAX)).await.unwrap().is_none());
    assert_eq!(db.mark_read(&key, messages[1].id).await.unwrap(), 0);
    assert_eq!(db.mark_read(&key, messages[2].id).await.unwrap(), 1);
    assert_eq!(db.unread_total().await.unwrap(), 1);
}

#[tokio::test]
async fn ordinary_devices_do_not_export_document_keys() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("events.db")).await.unwrap();
    let mut journal = Journal::new(db.clone(), None);
    let mut sender = peer(1, &"a".repeat(32));
    for node in [
        None,
        Some("b".repeat(32)),
        Some("nwt:invalid:device".into()),
    ] {
        sender.node.clone_from(&node);
        journal
            .push(Event::Online {
                peer: sender.clone(),
            })
            .await
            .unwrap();
        let event = Event::Incoming {
            addr: sender.addr,
            id: 7,
            text: "无图文标识".into(),
            document: None,
            segment: 0,
        };
        let Some(Notice::Message { key, message }) = journal.push(event).await.unwrap() else {
            panic!("missing ordinary message");
        };
        let stored = db.get_message(&key, message.id).await.unwrap();
        for item in [message, stored] {
            assert_eq!(item.device, node);
            assert!(item.document_id.is_none());
            assert!(
                serde_json::to_value(item)
                    .unwrap()
                    .get("document_id")
                    .is_none()
            );
        }
    }
}

#[tokio::test]
async fn attachment_constraint_failure_leaves_no_thread_or_pending_route() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("events.db")).await.unwrap();
    let mut journal = Journal::new(db.clone(), None);
    let a = peer(1, &"a".repeat(32));
    let b = peer(2, &"b".repeat(32));
    for peer in [a.clone(), b.clone()] {
        journal.push(Event::Online { peer }).await.unwrap();
    }
    let doc = "c".repeat(32);
    let mut first = image(&a, &doc, "collision");
    let Some(Notice::Message { message, .. }) = journal
        .push(Event::Transfer {
            item: first.clone(),
        })
        .await
        .unwrap()
    else {
        panic!("first transfer was not recorded");
    };
    first.stage = Stage::Completed;
    first.done = first.file.size;
    journal.push(Event::Transfer { item: first }).await.unwrap();

    // Reusing a completed transfer ID should fail inside the transaction,
    // after allocating the candidate conversation, row ID and device scope.
    let duplicate = image(&b, &doc, "collision");
    assert!(
        journal
            .push(Event::Transfer {
                item: duplicate.clone()
            })
            .await
            .is_err()
    );
    assert_eq!(db.threads().await.unwrap().len(), 1);
    let stale = Transfer {
        stage: Stage::Transferring,
        ..duplicate
    };
    assert!(matches!(
        journal.push(Event::Transfer { item: stale }).await,
        Err(utalk_storage::Error::NoPeer)
    ));
    let Some(Notice::Message { key, message: next }) = journal
        .push(Event::Transfer {
            item: image(&b, &doc, "fresh"),
        })
        .await
        .unwrap()
    else {
        panic!("next transfer was not recorded");
    };
    assert_eq!(key, peer_key(&b).unwrap());
    assert_eq!(next.id, message.id + 1);
    assert_eq!(db.unread_total().await.unwrap(), 2);
}

/// 重新接收 reuses the UID of a failed 内网通 image, so the original card
/// changes in place instead of a second message appearing.
#[tokio::test]
async fn receiving_an_image_again_revises_the_original_card() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("events.db")).await.unwrap();
    let mut journal = Journal::new(db.clone(), None);
    let a = peer(1, &"a".repeat(32));
    journal
        .push(Event::Online { peer: a.clone() })
        .await
        .unwrap();
    let mut item = image(&a, &"Ab".repeat(16), "first");
    item.native_image = Some(utalk_domain::NativeImage::new(
        a.nwt_uid.as_deref().unwrap(),
        301,
        [1; 16],
    ));
    let Some(Notice::Message { message, key }) = journal
        .push(Event::Transfer { item: item.clone() })
        .await
        .unwrap()
    else {
        panic!("a new image is a new message");
    };
    item.stage = Stage::Failed;
    item.detail = Some("连接已中断".into());
    journal
        .push(Event::Transfer { item: item.clone() })
        .await
        .unwrap();
    assert_eq!(
        db.transfer("first").await.unwrap().native_image,
        item.native_image
    );

    for stage in [Stage::Transferring, Stage::Completed] {
        item.stage = stage;
        item.detail = None;
        let notice = journal
            .push(Event::Transfer { item: item.clone() })
            .await
            .unwrap();
        match (stage, notice) {
            (Stage::Transferring, Some(Notice::Revised { key: k, message: m })) => {
                assert_eq!((k.as_str(), m.id), (key.as_str(), message.id));
                assert_eq!(m.transfer.unwrap().stage, Stage::Transferring);
            }
            (Stage::Completed, Some(Notice::Transfer { key: k, item: t })) => {
                assert_eq!((k.as_str(), t.uid.as_str()), (key.as_str(), "first"));
            }
            (_, other) => panic!("{stage:?}: {other:?}"),
        }
    }
    let messages = db.page(&key, None, "").await.unwrap().messages;
    assert_eq!(messages.len(), 1);
    let stored = messages[0].transfer.as_ref().unwrap();
    assert_eq!(stored.stage, Stage::Completed);
    assert!(stored.native_image.is_some());
    db.close().await;
}

#[tokio::test]
async fn shakes_name_the_live_thread_and_count_no_unread() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("events.db")).await.unwrap();
    let mut journal = Journal::new(db.clone(), None);
    let a = peer(3, &"c".repeat(32));
    let key = peer_key(&a).unwrap();
    // Nobody is online at that address yet.
    let shake = Event::Shake { addr: a.addr };
    assert!(journal.push(shake.clone()).await.unwrap().is_none());
    journal.push(Event::Online { peer: a }).await.unwrap();
    let notice = journal.push(shake).await.unwrap();
    assert!(matches!(notice, Some(Notice::Shake { key: ref k }) if *k == key));
    assert_eq!(
        serde_json::to_value(notice.unwrap()).unwrap(),
        serde_json::json!({"type":"shake","key":key})
    );
    assert_eq!(db.unread_total().await.unwrap(), 0);
}

#[tokio::test]
async fn typing_names_the_live_thread_and_stores_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("typing.db")).await.unwrap();
    let mut journal = Journal::new(db.clone(), None);
    let a = peer(1, &"a".repeat(32));
    let addr = a.addr;
    let key = peer_key(&a).unwrap();
    assert!(
        journal
            .push(Event::Typing { addr })
            .await
            .unwrap()
            .is_none()
    );
    journal.push(Event::Online { peer: a }).await.unwrap();
    let notice = journal.push(Event::Typing { addr }).await.unwrap();
    assert!(matches!(notice, Some(Notice::Typing { key: k }) if k == key));
    assert!(db.page(&key, None, "").await.unwrap().messages.is_empty());
}

#[tokio::test]
async fn a_secret_is_announced_but_never_stored() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("secret.db")).await.unwrap();
    let mut journal = Journal::new(db.clone(), None);
    let a = peer(4, &"d".repeat(32));
    let (addr, key) = (a.addr, peer_key(&a).unwrap());
    let secret = || Event::Secret {
        addr,
        text: "密".into(),
    };
    assert!(journal.push(secret()).await.unwrap().is_none());
    journal.push(Event::Online { peer: a }).await.unwrap();
    let notice = journal.push(secret()).await.unwrap();
    assert!(
        matches!(notice, Some(Notice::Secret { key: ref k, ref text, at }) if *k == key && text == "密" && at > 0)
    );
    assert!(db.page(&key, None, "").await.unwrap().messages.is_empty());
    assert_eq!(db.unread_total().await.unwrap(), 0);
}

#[tokio::test]
async fn a_replayed_message_keeps_its_time_and_is_stored_once() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("replay.db")).await.unwrap();
    let mut journal = Journal::new(db.clone(), None);
    let a = peer(5, &"e".repeat(32));
    let (addr, key) = (a.addr, peer_key(&a).unwrap());
    journal.push(Event::Online { peer: a }).await.unwrap();
    let at = 1_767_000_000_000;
    let replay = |id| Event::Replayed {
        addr,
        id,
        text: "离线".into(),
        document: Some("f".repeat(32)),
        segment: 0,
        at,
    };
    let Some(Notice::Message { message, .. }) = journal.push(replay(3)).await.unwrap() else {
        panic!()
    };
    assert_eq!((message.at, message.status), (at, None));
    // An unconfirmed queue is sent again with new MSG_IDs.
    assert!(journal.push(replay(9)).await.unwrap().is_none());
    let messages = db.page(&key, None, "").await.unwrap().messages;
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].at, at);
    assert_eq!(db.unread_total().await.unwrap(), 1);
}
