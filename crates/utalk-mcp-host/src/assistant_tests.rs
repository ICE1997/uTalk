//! Isolated tests for authorized event cursors and personal task creation.
use super::tests::{call, config, secret, seed};
use super::*;
async fn fixture() -> (tempfile::TempDir, Bridge, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("history")).await.unwrap();
    let bridge = Bridge::load(dir.path(), db, std::env::current_exe().unwrap(), || {
        Some((0, Policy::default()))
    });
    bridge.toggle(true).await.unwrap();
    let key = seed(&bridge, 4071, "测试员", "周五提交计划").await;
    let grant = bridge
        .grant(None, "本机".into(), vec![key.clone()], 7, false)
        .await
        .unwrap();
    (dir, bridge, key, secret(&config(&grant)))
}

async fn enable(
    b: &Bridge,
    key: &str,
    tools: &[&str],
    expires_at: Option<i64>,
) -> Result<Value, String> {
    let id = b.status()["clients"][0]["id"].as_str().unwrap().to_owned();
    let rights = Rights {
        tools: Some(tools.iter().map(|t| t.to_string()).collect()),
        expires_at,
        ..Default::default()
    };
    b.authorize(Some(id), "本机".into(), vec![key.into()], 7, false, rights)
        .await
}

#[tokio::test]
async fn subscription_ignores_an_active_room_after_membership_is_lost() {
    use utalk_core::{Event, rooms::Update};
    use utalk_storage::journal::Journal;

    let (_dir, b, _, t) = fixture().await;
    let mut seat = super::tests::room(&b).await;
    let key = seat.key();
    let wait = "wait_for_events";
    enable(&b, &key, &[wait, "create_action", "get_new_messages"], None)
        .await
        .unwrap();
    let mut journal = Journal::new(b.store.db.clone(), None);
    let incoming = Update::Message {
        seat: seat.clone(),
        packet: 1,
        text: "周五跟进".into(),
        file: None,
        details: Box::new(utalk_core::rooms::Details {
            document: None,
            id: identifier(),
            author: seat.room.members[1].clone(),
            mentions: vec![],
            reply: None,
            deliveries: vec![],
        }),
    };
    let notice = journal
        .push(Event::Space(Box::new(incoming)))
        .await
        .unwrap()
        .unwrap();
    b.observe(&notice);
    let row = call(&b, &t, "get_new_messages", json!({})).await.unwrap();
    let draft = json!({"text":"核对项目进展","reference":row["items"][0]["reference"]});
    call(&b, &t, "create_action", draft.clone()).await.unwrap();
    assert_eq!(b.desktop_drafts().unwrap().len(), 1);
    let first = call(&b, &t, wait, json!({"timeout_ms":100})).await.unwrap();
    // A roster update can arrive before the room state changes.
    seat.room.members.retain(|member| member.id != seat.me);
    let change = journal
        .push(Event::Space(Box::new(Update::Roster(seat))))
        .await
        .unwrap()
        .unwrap();
    b.observe(&change);
    assert!(b.desktop_drafts().unwrap().is_empty());
    assert!(call(&b, &t, "create_action", draft).await.is_err());
    b.store.live.lock().unwrap().changed(&key, 0);
    let next = call(
        &b,
        &t,
        wait,
        json!({"after":first["cursor"],"timeout_ms":100}),
    )
    .await
    .unwrap();
    assert_eq!(next["timed_out"], true);
    assert_eq!(next["events"], json!([]));
    assert!(b.store.directory(&[key]).await.unwrap().is_empty());
}

#[tokio::test]
async fn subscription_cursors_are_scoped_replayable_and_revocable() {
    let (_dir, b, key, t) = fixture().await;
    let wait = "wait_for_events";
    assert!(call(&b, &t, wait, json!({})).await.is_err());
    for bad in [&[][..], &["unknown"][..], &[wait, wait][..]] {
        assert!(enable(&b, &key, bad, None).await.is_err());
    }
    enable(&b, &key, &[wait, "get_new_messages"], None)
        .await
        .unwrap();
    assert!(call(&b, &t, "get_messages", json!({})).await.is_err());
    assert!(
        call(&b, &t, wait, json!({"timeout_ms":20001}))
            .await
            .is_err()
    );
    let first = call(&b, &t, wait, json!({"timeout_ms":100})).await.unwrap();
    assert_eq!(first["timed_out"], true);
    let args = json!({"after":first["cursor"],"timeout_ms":120});
    b.store.live.lock().unwrap().changed("unknown", 0);
    b.action_changed(&key);
    assert_eq!(
        call(&b, &t, wait, args.clone()).await.unwrap()["timed_out"],
        true
    );
    let (w, _) = tokio::join!(call(&b, &t, wait, args.clone()), async {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        b.store.live.lock().unwrap().changed(&key, 0);
    });
    let w = w.unwrap();
    assert_eq!(w["events"], json!(["messages"]));
    assert!(!w.to_string().contains("周五"));
    assert_eq!(call(&b, &t, wait, args.clone()).await.unwrap(), w);
    let (old, _) = tokio::join!(call(&b, &t, wait, json!({"timeout_ms":5000})), async {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        enable(&b, &key, &[wait], None).await.unwrap();
    });
    assert!(old.is_err());
    assert_eq!(call(&b, &t, wait, args).await.unwrap()["reset"], true);
    assert_eq!(b.status()["logs"][0]["error"], Value::Null);
    b.shutdown();
    b.store.db.close().await;
}

#[tokio::test]
async fn expired_client_cannot_query_or_create() {
    let (_dir, b, key, t) = fixture().await;
    assert!(
        enable(&b, &key, &["get_messages"], Some(now() - 1))
            .await
            .is_err()
    );
    enable(
        &b,
        &key,
        &["get_new_messages", "create_action"],
        Some(now() + 60000),
    )
    .await
    .unwrap();
    let r =
        call(&b, &t, "get_new_messages", json!({})).await.unwrap()["items"][0]["reference"].clone();
    let draft = call(
        &b,
        &t,
        "create_action",
        json!({"reference":r,"text":"待办"}),
    )
    .await
    .unwrap();
    b.store.live.lock().unwrap().registry.grants[0]
        .rights
        .expires_at = Some(now() - 1);
    assert!(call(&b, &t, "get_new_messages", json!({})).await.is_err());
    assert_eq!(draft["status"], "accepted");
    assert!(
        call(
            &b,
            &t,
            "create_action",
            json!({"reference":r,"text":"测试"})
        )
        .await
        .is_err()
    );
    assert!(b.desktop_drafts().unwrap().is_empty());
    b.shutdown();
    b.store.db.close().await;
}
#[tokio::test]
async fn task_remains_local_when_offline_and_independent_of_the_reminder() {
    use utalk_storage::personal::Marker;
    let (_dir, b, key, t) = fixture().await;
    let messages = call(&b, &t, "get_new_messages", json!({"after":"0"}))
        .await
        .unwrap();
    let row = &messages["items"][0];
    let id = row["message_id"].as_str().unwrap().parse().unwrap();
    let reference = &row["reference"];
    let due = now() + 60_000;
    let request =
        json!({"reference":reference,"text":"提交计划","request_id":"action1","due_at":due});
    assert!(
        call(&b, &t, "create_action", request.clone())
            .await
            .is_err()
    );
    assert!(
        call(&b, &t, "list_pending_actions", json!({}))
            .await
            .is_err()
    );
    enable(
        &b,
        &key,
        &[
            "create_action",
            "list_pending_actions",
            "get_send_status",
            "get_conversation_context",
            "wait_for_events",
        ],
        None,
    )
    .await
    .unwrap();
    let ctx = call(
        &b,
        &t,
        "get_conversation_context",
        json!({"reference":reference}),
    )
    .await
    .unwrap();
    assert_eq!(ctx["items"][0]["is_center"], true);
    assert!(
        call(
            &b,
            &t,
            "create_action",
            json!({"reference":reference,"text":"过期","due_at":1})
        )
        .await
        .is_err()
    );
    b.offline();
    assert!(b.store.db.marks().await.unwrap().is_empty());
    b.store
        .db
        .set_mark(&key, id, Marker::Remind { due: Some(due + 1) })
        .await
        .unwrap();
    let cursor = call(&b, &t, "wait_for_events", json!({"timeout_ms":100}))
        .await
        .unwrap();
    let first = call(&b, &t, "create_action", request.clone())
        .await
        .unwrap();
    assert_eq!(first["status"], "accepted");
    assert_eq!(call(&b, &t, "create_action", request).await.unwrap(), first);
    let draft = first["send_id"].as_str().unwrap();
    assert_eq!(b.desktop_drafts().unwrap()[0]["kind"], "action");
    let response = call(
        &b,
        &t,
        "wait_for_events",
        json!({"after":cursor["cursor"],"timeout_ms":100}),
    )
    .await
    .unwrap();
    assert_eq!(response["events"], json!(["actions"]));
    assert_eq!(
        call(&b, &t, "get_send_status", json!({"send_id":draft}))
            .await
            .unwrap()["status"],
        "accepted"
    );
    let list = call(&b, &t, "list_pending_actions", json!({}))
        .await
        .unwrap();
    assert_eq!(list["items"][0]["title"], "提交计划");
    assert_eq!(list["items"][0]["due_at"], due);
    assert_eq!(list["items"][0]["reference"], *reference);
    assert!(b.store.db.take_due(due).await.unwrap());
    assert!(!b.store.db.take_due(due).await.unwrap());
    assert_eq!(b.store.db.marks().await.unwrap().len(), 2);
    b.store
        .db
        .set_mark(&key, id, Marker::FinishAction)
        .await
        .unwrap();
    assert_eq!(b.store.db.marks().await.unwrap()[0].due, Some(due + 1));
    assert_eq!(
        call(&b, &t, "list_pending_actions", json!({}))
            .await
            .unwrap()["items"],
        json!([])
    );
    assert!(b.store.db.take_due(due + 1).await.unwrap());
    b.shutdown();
    b.store.db.close().await;
}

#[tokio::test]
async fn keyword_rule_ignores_backlog_self_and_unauthorized_threads() {
    let (_dir, b, key, t) = fixture().await;
    let cid = b.status()["clients"][0]["id"].as_str().unwrap().to_owned();
    let mut rights = Rights {
        action_keyword: Some("周五".into()),
        ..Default::default()
    };
    assert!(
        b.authorize(
            Some(cid.clone()),
            "本机".into(),
            vec![key.clone()],
            7,
            false,
            rights.clone()
        )
        .await
        .is_err()
    );
    rights.tools = Some(vec![
        "wait_for_events".into(),
        "create_action".into(),
        "get_new_messages".into(),
    ]);
    b.authorize(
        Some(cid),
        "本机".into(),
        vec![key.clone()],
        7,
        false,
        rights,
    )
    .await
    .unwrap();
    let row = call(&b, &t, "get_new_messages", json!({"after":"0"}))
        .await
        .unwrap();
    let id = row["items"][0]["message_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let mut message = b.store.db.get_message(&key, id).await.unwrap();
    assert!(b.desktop_drafts().unwrap().is_empty());
    b.observe(&Notice::Message {
        key: "other".into(),
        message: message.clone(),
    });
    message.status = Some("sent".into());
    b.observe(&Notice::Message {
        key: key.clone(),
        message: message.clone(),
    });
    b.store.run_rules().await;
    assert!(b.desktop_drafts().unwrap().is_empty());
    message.status = None;
    let notice = Notice::Message { key, message };
    for _ in 0..2 {
        b.observe(&notice);
        b.store.run_rules().await;
    }
    let drafts = b.desktop_drafts().unwrap();
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0]["kind"], "action");
    assert_eq!(drafts[0]["status"], "accepted");
    assert_eq!(b.store.db.marks().await.unwrap().len(), 1);
    b.shutdown();
    b.store.db.close().await;
}
#[tokio::test]
async fn live_transfer_status_does_not_equate_cached_images_with_downloads() {
    use utalk_core::{Event, Stage, Transfer};
    use utalk_storage::journal::Journal;
    let (_dir, b, key, t) = fixture().await;
    let peer = b.store.live.lock().unwrap().online[&key].clone();
    let mut j = Journal::new(b.store.db.clone(), None);
    let mut item: Transfer = serde_json::from_value(json!({
        "uid":"sample-image","addr":peer.addr,"packet":201,
        "file":{"id":201,"name":"private-image.png","size":200,"modified":0,"image":true},
        "stage":"waiting","done":0,"outgoing":true
    }))
    .unwrap();
    j.push(Event::Online { peer }).await.unwrap();
    for pull in [false, true] {
        if pull {
            item.packet += 1;
            item.uid = "sample-image-2".into();
        }
        item.stage = Stage::Waiting;
        item.image_acknowledged = false;
        let initial = j
            .push(Event::Transfer { item: item.clone() })
            .await
            .unwrap()
            .unwrap();
        b.observe(&initial);
        let list = call(&b, &t, "list_transfers", json!({})).await.unwrap();
        let reference = list["items"][0]["reference"].clone();
        let args = json!({"reference":reference});
        item.image_acknowledged = true;
        let waiting = j
            .push(Event::Transfer { item: item.clone() })
            .await
            .unwrap()
            .unwrap();
        b.observe(&waiting);
        let result = call(&b, &t, "get_transfer_status", args.clone())
            .await
            .unwrap();
        let row = &result["items"][0];
        assert_eq!(row["status"], "sent", "{row}");
        assert_eq!(row["image_acknowledged"], true);
        assert_eq!(row["download_confirmed"], false);
        assert!(!result.to_string().contains("private-image"));
        if pull {
            item.done = 12;
            item.bps = 12345;
            item.stage = Stage::Transferring;
            let live = j
                .push(Event::Transfer { item: item.clone() })
                .await
                .unwrap()
                .unwrap();
            b.observe(&live);
            let result = call(&b, &t, "get_transfer_status", args.clone())
                .await
                .unwrap();
            let row = &result["items"][0];
            assert_eq!(row["done"], 12);
            assert_eq!(row["bps"], 12345);
            assert_eq!(row["status"], "active");
            item.done = 200;
            item.stage = Stage::Completed;
        } else {
            item.stage = Stage::Expired;
        }
        let finished = j
            .push(Event::Transfer { item: item.clone() })
            .await
            .unwrap()
            .unwrap();
        b.observe(&finished);
        let result = call(&b, &t, "get_transfer_status", args).await.unwrap();
        let row = &result["items"][0];
        assert_eq!(row["status"], if pull { "completed" } else { "sent" });
        assert_eq!(row["download_confirmed"], pull);
        assert!(b.store.live.lock().unwrap().active_transfers.is_empty());
    }
    b.shutdown();
    b.store.db.close().await;
}
